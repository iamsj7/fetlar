//! Editing Word files: the text of a paragraph is the visible text of its runs; edits cut the runs at the
//! match boundaries and write the paragraph again with everything else copied as it was.

use super::runs::{self, Piece, RunText};
use super::xmlx::{
    check_text, close_tag, esc_attr, esc_text, is, open_tag, prefix_of, raw, slice, splice, text_of,
};
use super::{places, Applied, Ctx, Edit};
use crate::error::{invalid, Result};
use crate::pkg::{parse_xml, MC, W};
use roxmltree::{Document, Node, NodeId};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// Containers of runs that a match can cross and that stay as they are around the new text.
const CONTAINERS: [&str; 8] = [
    "ins",
    "moveTo",
    "hyperlink",
    "smartTag",
    "fldSimple",
    "customXml",
    "dir",
    "bdo",
];

/// What the paragraph rewriter puts where a run was.
#[derive(Clone, Debug)]
enum Out {
    /// In place, inside whatever the run was in.
    In(String),
    /// A tracked insertion: it cannot sit inside another insertion, so those are closed around it.
    Break(String),
}

/// A run of plain text we can cut.
struct Leaf<'a, 'i> {
    node: Node<'a, 'i>,
    text: String,
    rpr: Option<&'a str>,
}

enum Item<'a, 'i> {
    Leaf(Leaf<'a, 'i>),
    Barrier,
}

fn local<'a>(n: &Node<'a, '_>) -> &'a str {
    n.tag_name().name()
}

fn off(n: &Node) -> bool {
    // A property that is switched off: val="0", "false" or "off".
    matches!(
        n.attribute((W, "val")),
        Some("0" | "false" | "off" | "none")
    )
}

/// A run is a leaf when it holds one `w:t` and nothing but properties; hidden text and anything with a
/// picture, tab, break or field code is a barrier; a run with no content is nothing.
fn classify<'a, 'i>(src: &'a str, r: Node<'a, 'i>) -> Option<Item<'a, 'i>> {
    let mut t: Option<Node> = None;
    let mut rpr: Option<Node> = None;
    let mut other = false;
    for c in r.children().filter(Node::is_element) {
        if c.tag_name().namespace() != Some(W) {
            other = true;
            continue;
        }
        match local(&c) {
            "rPr" => rpr = Some(c),
            "lastRenderedPageBreak" => {}
            "t" => {
                if t.is_some() {
                    other = true;
                } else {
                    t = Some(c);
                }
            }
            _ => other = true,
        }
    }
    if other {
        return Some(Item::Barrier);
    }
    let t = t?;
    if let Some(p) = rpr {
        let hidden = p
            .children()
            .any(|c| (is(&c, W, "vanish") || is(&c, W, "specVanish")) && !off(&c));
        if hidden {
            return Some(Item::Barrier);
        }
    }
    Some(Item::Leaf(Leaf {
        node: r,
        text: text_of(&t),
        rpr: rpr.map(|n| raw(src, &n)),
    }))
}

fn collect<'a, 'i>(src: &'a str, n: Node<'a, 'i>, out: &mut Vec<Item<'a, 'i>>) {
    for c in n.children().filter(Node::is_element) {
        if c.tag_name().namespace() != Some(W) {
            continue;
        }
        let name = local(&c);
        if name == "r" {
            if let Some(i) = classify(src, c) {
                out.push(i);
            }
        } else if CONTAINERS.contains(&name) {
            collect(src, c, out);
        } else if name == "sdt" {
            for s in c.children().filter(|s| is(s, W, "sdtContent")) {
                collect(src, s, out);
            }
        } else if matches!(name, "oMath" | "oMathPara" | "pict" | "object" | "ruby") {
            out.push(Item::Barrier);
        }
        // Deleted text (`del`, `moveFrom`), bookmarks, proofing marks and the like are not text.
    }
}

fn scan<'a, 'i>(src: &'a str, p: Node<'a, 'i>) -> Vec<Item<'a, 'i>> {
    let mut v = Vec::new();
    collect(src, p, &mut v);
    v
}

fn run_texts<'a>(items: &'a [Item]) -> Vec<RunText<'a>> {
    items
        .iter()
        .map(|i| match i {
            Item::Leaf(l) => RunText::Text(l.text.as_str()),
            Item::Barrier => RunText::Barrier,
        })
        .collect()
}

/// Every paragraph of a part in document order, not counting the second copy of a text box that Word keeps
/// for older readers.
fn paragraphs<'a, 'i>(doc: &'a Document<'i>) -> Vec<Node<'a, 'i>> {
    doc.descendants()
        .filter(|n| is(n, W, "p"))
        .filter(|n| !n.ancestors().any(|a| is(&a, MC, "Fallback")))
        .collect()
}

fn paragraph_has(src: &str, p: Node, find: &str) -> bool {
    let items = scan(src, p);
    !runs::find_in_runs(&run_texts(&items), find).is_empty()
}

// ---- XML for new text ----

struct Marks<'a> {
    px: &'a str,
    author: &'a str,
    date: &'a str,
}

impl Marks<'_> {
    fn attrs(&self, id: u32) -> String {
        format!(
            " {px}id=\"{id}\" {px}author=\"{}\" {px}date=\"{}\"",
            esc_attr(self.author),
            esc_attr(self.date),
            px = self.px
        )
    }
    fn tag(&self, name: &str, id: u32) -> String {
        format!("<{px}{name}{}/>", self.attrs(id), px = self.px)
    }
    fn wrap(&self, name: &str, id: u32, inner: &str) -> String {
        format!(
            "<{px}{name}{}>{inner}</{px}{name}>",
            self.attrs(id),
            px = self.px
        )
    }
}

/// `<w:t>` (or `<w:delText>`) for text, with a `<w:tab/>` where the text has a tab.
fn text_xml(px: &str, tag: &str, text: &str) -> String {
    let mut o = String::new();
    for (i, seg) in text.split('\t').enumerate() {
        if i > 0 {
            o.push_str(&format!("<{px}tab/>"));
        }
        if !seg.is_empty() {
            o.push_str(&format!(
                "<{px}{tag} xml:space=\"preserve\">{}</{px}{tag}>",
                esc_text(seg)
            ));
        }
    }
    o
}

/// A copy of a run's start and end tag around new content.
fn run_with(src: &str, leaf: &Leaf, px: &str, tag: &str, text: &str) -> String {
    format!(
        "{}{}{}{}",
        open_tag(src, &leaf.node),
        leaf.rpr.unwrap_or(""),
        text_xml(px, tag, text),
        close_tag(src, &leaf.node)
    )
}

fn new_run(px: &str, rpr: Option<&str>, text: &str) -> String {
    format!(
        "<{px}r>{}{}</{px}r>",
        rpr.unwrap_or(""),
        text_xml(px, "t", text)
    )
}

// ---- Writing a paragraph again ----

struct Frame {
    open: String,
    close: String,
    ins: bool,
    live: bool,
    opened: bool,
}

struct Writer<'s> {
    out: String,
    frames: Vec<Frame>,
    src: &'s str,
    /// Ids for the insertions that have to be opened again.
    next_id: u32,
    id_attr: String,
}

impl Writer<'_> {
    fn open_to(&mut self, upto: usize) {
        for i in 0..upto.min(self.frames.len()) {
            let again_id = self.next_id + 1;
            let mut used = false;
            if let Some(f) = self.frames.get_mut(i) {
                if !f.live {
                    if f.opened && f.ins {
                        self.out.push_str(&set_id(&f.open, &self.id_attr, again_id));
                        used = true;
                    } else {
                        self.out.push_str(&f.open);
                    }
                    f.live = true;
                    f.opened = true;
                }
            }
            if used {
                self.next_id = again_id;
            }
        }
    }

    fn emit(&mut self, s: &str) {
        self.open_to(self.frames.len());
        self.out.push_str(s);
    }

    fn gap(&mut self, s: &str) {
        if s.trim().is_empty() && self.frames.iter().any(|f| !f.live) {
            return;
        }
        self.emit(s);
    }

    /// Put `s` where no insertion is open: the insertions around the cursor are closed first and opened
    /// again when more content follows.
    fn break_ins(&mut self, s: &str) {
        match self.frames.iter().position(|f| f.ins) {
            None => self.emit(s),
            Some(k) => {
                self.open_to(k);
                for i in (k..self.frames.len()).rev() {
                    if let Some(f) = self.frames.get_mut(i) {
                        if f.live {
                            self.out.push_str(&f.close);
                            f.live = false;
                        }
                    }
                }
                self.out.push_str(s);
            }
        }
    }

    fn put(&mut self, o: &Out) {
        match o {
            Out::In(s) => self.emit(s),
            Out::Break(s) => self.break_ins(s),
        }
    }

    fn walk(&mut self, node: Node, plans: &HashMap<NodeId, Vec<Out>>, has: &HashSet<NodeId>) {
        for c in node.children() {
            if !c.is_element() {
                let r = raw(self.src, &c).to_string();
                self.gap(&r);
            } else if let Some(outs) = plans.get(&c.id()) {
                for o in outs {
                    self.put(o);
                }
            } else if has.contains(&c.id()) {
                let ins =
                    c.tag_name().namespace() == Some(W) && matches!(local(&c), "ins" | "moveTo");
                self.frames.push(Frame {
                    open: open_tag(self.src, &c).to_string(),
                    close: close_tag(self.src, &c).to_string(),
                    ins,
                    live: false,
                    opened: false,
                });
                self.walk(c, plans, has);
                if let Some(f) = self.frames.pop() {
                    if f.live {
                        self.out.push_str(&f.close);
                    }
                }
            } else {
                let r = raw(self.src, &c).to_string();
                self.emit(&r);
            }
        }
    }
}

/// A start tag with a new `w:id`.
fn set_id(open: &str, id_attr: &str, id: u32) -> String {
    let pat = format!("{id_attr}=\"");
    match open.find(&pat) {
        Some(i) => {
            let from = i + pat.len();
            let rest = open.get(from..).unwrap_or("");
            let end = rest.find('"').unwrap_or(0);
            format!(
                "{}{id}{}",
                slice(open, 0..from),
                rest.get(end..).unwrap_or("")
            )
        }
        None => open.to_string(),
    }
}

/// The paragraph as written again, with the runs in `plans` replaced.
fn rewrite(
    ctx: &mut Ctx,
    src: &str,
    p: Node,
    px: &str,
    plans: &HashMap<NodeId, Vec<Out>>,
) -> String {
    let mut has: HashSet<NodeId> = HashSet::new();
    for id in plans.keys() {
        if let Some(n) = p.document().get_node(*id) {
            for a in n.ancestors().skip(1) {
                if a == p {
                    break;
                }
                has.insert(a.id());
            }
        }
    }
    let mut w = Writer {
        out: String::new(),
        frames: Vec::new(),
        src,
        next_id: ctx.last_id,
        id_attr: format!("{px}id"),
    };
    w.out.push_str(open_tag(src, &p));
    w.walk(p, plans, &has);
    w.out.push_str(close_tag(src, &p));
    ctx.last_id = ctx.last_id.max(w.next_id);
    w.out
}

// ---- The parts of a Word file ----

struct WPart {
    name: String,
    label: &'static str,
}

fn word_parts(ctx: &Ctx) -> Result<(String, Vec<WPart>)> {
    let main = ctx
        .pkg
        .rel_of_type("", "officeDocument")?
        .ok_or_else(|| invalid("Not a Word file (no main part)"))?;
    let mut parts = vec![WPart {
        name: main.clone(),
        label: "paragraph",
    }];
    let rels = ctx.pkg.rels(&main)?;
    for (typ, label) in [
        ("header", "header paragraph"),
        ("footer", "footer paragraph"),
        ("footnotes", "footnote paragraph"),
        ("endnotes", "endnote paragraph"),
    ] {
        for r in rels.iter().filter(|r| r.typ == typ && !r.external) {
            if ctx.pkg.has(&r.target) && !parts.iter().any(|p| p.name == r.target) {
                parts.push(WPart {
                    name: r.target.clone(),
                    label,
                });
            }
        }
    }
    Ok((main, parts))
}

pub(super) fn apply(ctx: &mut Ctx, edits: &[Edit]) -> Result<()> {
    let (main, parts) = word_parts(ctx)?;
    let mut names: Vec<String> = parts.iter().map(|p| p.name.clone()).collect();
    if let Some(c) = ctx.pkg.rel_of_type(&main, "comments")? {
        names.push(c);
    }
    ctx.last_id = ctx.max_id(&names)?;
    for (i, e) in edits.iter().enumerate() {
        ctx.tick()?;
        let n = i + 1;
        match e {
            Edit::Replace {
                find,
                with,
                expect,
                slide,
                notes,
            } => {
                if slide.is_some() || *notes {
                    return Err(invalid(format!(
                        "Edit {n}: \"slide\" and \"notes\" are for PowerPoint files"
                    )));
                }
                replace(ctx, &parts, n, find, with, *expect)?;
            }
            _ => return Err(invalid(format!("Edit {n}: not supported yet"))),
        }
    }
    Ok(())
}

fn sorted_ranges(c: &[(usize, Range<usize>, String, usize)]) -> bool {
    c.windows(2).all(|w| {
        w.first()
            .zip(w.get(1))
            .is_none_or(|(a, b)| a.1.start <= b.1.start)
    })
}

/// What `replace_part` found: the paragraphs (0-based) and how many matches in each.
type Hits = Vec<(usize, usize)>;

fn replace_para(
    ctx: &mut Ctx,
    src: &str,
    p: Node,
    px: &str,
    find: &str,
    with: &str,
    dry: bool,
) -> Result<Option<(String, usize)>> {
    let items = scan(src, p);
    let spans = runs::find_in_runs(&run_texts(&items), find);
    if spans.is_empty() {
        return Ok(None);
    }
    if dry {
        return Ok(Some((String::new(), spans.len())));
    }
    let author = ctx.opts.author.clone();
    let date = ctx.date.clone();
    let m = Marks {
        px,
        author: &author,
        date: &date,
    };
    let mut plans: HashMap<NodeId, Vec<Out>> = HashMap::new();
    for (idx, item) in items.iter().enumerate() {
        let Item::Leaf(leaf) = item else { continue };
        if ctx.opts.track {
            let Some(ps) = runs::pieces(&leaf.text, idx, &spans) else {
                continue;
            };
            let mut outs = Vec::new();
            for piece in ps {
                match piece {
                    Piece::Keep(t) => outs.push(Out::In(run_with(src, leaf, px, "t", &t))),
                    Piece::Hit {
                        text, span, last, ..
                    } => {
                        let id = ctx.fresh_id();
                        outs.push(Out::In(m.wrap(
                            "del",
                            id,
                            &run_with(src, leaf, px, "delText", &text),
                        )));
                        if last && !with.is_empty() {
                            let rpr = spans.get(span).and_then(|s| match items.get(s.start_run) {
                                Some(Item::Leaf(l)) => l.rpr,
                                _ => None,
                            });
                            let id = ctx.fresh_id();
                            outs.push(Out::Break(m.wrap("ins", id, &new_run(px, rpr, with))));
                        }
                    }
                }
            }
            plans.insert(leaf.node.id(), outs);
        } else if let Some(t) = runs::plain(&leaf.text, idx, &spans, with) {
            let outs = if t.is_empty() {
                Vec::new()
            } else {
                vec![Out::In(run_with(src, leaf, px, "t", &t))]
            };
            plans.insert(leaf.node.id(), outs);
        }
    }
    let xml = rewrite(ctx, src, p, px, &plans);
    Ok(Some((xml, spans.len())))
}

/// Replace in one part. With `dry` nothing is changed and only the matches are counted.
fn replace_part(ctx: &mut Ctx, part: &str, find: &str, with: &str, dry: bool) -> Result<Hits> {
    let mut text = ctx.text(part)?;
    let mut todo: Option<HashSet<usize>> = None;
    let mut hits: Hits = Vec::new();
    for _pass in 0..64 {
        let doc = parse_xml(&text)?;
        let px = prefix_of(&doc.root_element(), W);
        let paras = paragraphs(&doc);
        let mut cands: Vec<(usize, Range<usize>, String, usize)> = Vec::new();
        for (idx, p) in paras.iter().enumerate() {
            if idx % 64 == 0 {
                ctx.tick()?;
            }
            if todo.as_ref().is_some_and(|t| !t.contains(&idx)) {
                continue;
            }
            if let Some((xml, n)) = replace_para(ctx, &text, *p, &px, find, with, dry)? {
                cands.push((idx, p.range(), xml, n));
            }
        }
        if dry {
            return Ok(cands.iter().map(|c| (c.0, c.3)).collect());
        }
        debug_assert!(sorted_ranges(&cands));
        // A paragraph that holds a text box with matches of its own waits for the next round: the inner
        // paragraphs are written first, so the outer one is not written over them.
        let mut deferred: HashSet<usize> = HashSet::new();
        for (k, c) in cands.iter().enumerate() {
            if cands.get(k + 1).is_some_and(|n| n.1.start < c.1.end) {
                deferred.insert(c.0);
            }
        }
        let mut edits = Vec::new();
        for (idx, r, xml, n) in cands {
            if deferred.contains(&idx) {
                continue;
            }
            hits.push((idx, n));
            edits.push((r, xml));
        }
        text = splice(&text, edits);
        if deferred.is_empty() {
            break;
        }
        todo = Some(deferred);
    }
    ctx.put(part, text)?;
    hits.sort_unstable();
    Ok(hits)
}

fn replace(
    ctx: &mut Ctx,
    parts: &[WPart],
    n: usize,
    find: &str,
    with: &str,
    expect: Option<usize>,
) -> Result<()> {
    check_text(with, &format!("Edit {n}: the new text"))?;
    if find.contains('\0') {
        return Err(invalid(format!(
            "Edit {n}: the text to find has a NUL character"
        )));
    }
    let mut total = 0;
    for p in parts {
        let h = replace_part(ctx, &p.name, find, with, true)?;
        total += h.iter().map(|x| x.1).sum::<usize>();
    }
    if total == 0 {
        return Err(invalid(format!(
            "Edit {n}: no match for \"{}\" (matching is exact, case-sensitive, within one paragraph, on the visible text)",
            short(find)
        )));
    }
    if let Some(e) = expect {
        if e != total {
            return Err(invalid(format!(
                "Edit {n}: expected {e} matches of \"{}\" but found {total}; nothing was changed",
                short(find)
            )));
        }
    }
    let mut where_: Vec<String> = Vec::new();
    for p in parts {
        let h = replace_part(ctx, &p.name, find, with, false)?;
        if !h.is_empty() {
            let nums: Vec<usize> = h.iter().map(|x| x.0 + 1).collect();
            where_.push(places(p.label, &nums));
        }
    }
    ctx.applied.push(Applied {
        edit: n,
        location: where_.join("; "),
        count: total,
    });
    Ok(())
}

fn short(s: &str) -> String {
    let t: String = s.chars().take(60).collect();
    if s.chars().count() > 60 {
        format!("{t}...")
    } else {
        t
    }
}
