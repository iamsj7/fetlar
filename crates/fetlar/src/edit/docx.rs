//! Editing Word files: the text of a paragraph is the visible text of its runs; edits cut the runs at the
//! match boundaries and write the paragraph again with everything else copied as it was.

use super::runs::{self, Piece, RunText};
use super::xmlx::{
    check_text, child, close_tag, esc_attr, esc_text, is, open_tag, prefix_of, raw, slice, splice,
    text_of,
};
use super::{places, Applied, Ctx, Edit};
use crate::error::{invalid, Result};
use crate::pkg::{MC, W};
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
fn classify<'a, 'i>(src: &'a str, r: Node<'a, 'i>, hs: &HashSet<String>) -> Option<Item<'a, 'i>> {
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
        let spec = p.children().any(|c| is(&c, W, "specVanish") && !off(&c));
        // The run's own `vanish` decides; without one, its character style does (as the reader reads it).
        let vanish = match p.children().find(|c| is(c, W, "vanish")) {
            Some(v) => !off(&v),
            None => child(&p, W, "rStyle")
                .and_then(|s| s.attribute((W, "val")))
                .is_some_and(|s| hs.contains(s)),
        };
        if spec || vanish {
            return Some(Item::Barrier);
        }
    }
    Some(Item::Leaf(Leaf {
        node: r,
        text: text_of(&t),
        rpr: rpr.map(|n| raw(src, &n)),
    }))
}

fn collect<'a, 'i>(
    src: &'a str,
    n: Node<'a, 'i>,
    hs: &HashSet<String>,
    out: &mut Vec<Item<'a, 'i>>,
) {
    for c in n.children().filter(Node::is_element) {
        if c.tag_name().namespace() != Some(W) {
            continue;
        }
        let name = local(&c);
        if name == "r" {
            if let Some(i) = classify(src, c, hs) {
                out.push(i);
            }
        } else if CONTAINERS.contains(&name) {
            collect(src, c, hs, out);
        } else if name == "sdt" {
            for s in c.children().filter(|s| is(s, W, "sdtContent")) {
                collect(src, s, hs, out);
            }
        } else if matches!(name, "oMath" | "oMathPara" | "pict" | "object" | "ruby") {
            out.push(Item::Barrier);
        }
        // Deleted text (`del`, `moveFrom`), bookmarks, proofing marks and the like are not text.
    }
}

fn scan<'a, 'i>(src: &'a str, p: Node<'a, 'i>, hs: &HashSet<String>) -> Vec<Item<'a, 'i>> {
    let mut v = Vec::new();
    collect(src, p, hs, &mut v);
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

/// The paragraphs of a part in document order, split by whether they are in `mc:Fallback`, in one pass.
fn split_paragraphs<'a, 'i>(doc: &'a Document<'i>) -> (Vec<Node<'a, 'i>>, Vec<Node<'a, 'i>>) {
    let (mut main, mut fallback) = (Vec::new(), Vec::new());
    // Ids are given in document order, a parent's before its children's: whether each node is inside a
    // Fallback, from its parent's answer.
    let mut inside: Vec<bool> = Vec::new();
    for n in doc.descendants() {
        let here = n.parent().is_some_and(|p| {
            is(&p, MC, "Fallback") || inside.get(p.id().get_usize()).copied().unwrap_or(false)
        });
        let at = n.id().get_usize();
        if inside.len() <= at {
            inside.resize(at + 1, false);
        }
        if let Some(slot) = inside.get_mut(at) {
            *slot = here;
        }
        if is(&n, W, "p") {
            if here {
                fallback.push(n);
            } else {
                main.push(n);
            }
        }
    }
    (main, fallback)
}

/// Every paragraph of a part in document order, not counting the second copy of a text box that Word keeps
/// for older readers.
fn paragraphs<'a, 'i>(doc: &'a Document<'i>) -> Vec<Node<'a, 'i>> {
    split_paragraphs(doc).0
}

fn paragraph_has(src: &str, p: Node, find: &str, hs: &HashSet<String>) -> bool {
    let items = scan(src, p, hs);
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

/// The styles that hide their text (`w:vanish` in the style or the styles it is based on, the nearest
/// one deciding), as the reader resolves a run's character style.
fn hidden_styles(ctx: &mut Ctx, main: &str) -> Result<HashSet<String>> {
    let Some(part) = ctx.pkg.rel_of_type(main, "styles")? else {
        return Ok(HashSet::new());
    };
    if !ctx.has(&part) {
        return Ok(HashSet::new());
    }
    let text = ctx.text(&part)?;
    let doc = crate::pkg::parse_xml(&text)?;
    // Each style's own vanish and the style it is based on.
    let mut own: HashMap<&str, (Option<bool>, Option<&str>)> = HashMap::new();
    for st in doc.descendants().filter(|n| is(n, W, "style")) {
        let Some(sid) = st.attribute((W, "styleId")).filter(|s| !s.is_empty()) else {
            continue;
        };
        let vanish = child(&st, W, "rPr")
            .and_then(|r| child(&r, W, "vanish"))
            .map(|v| !off(&v));
        let based = child(&st, W, "basedOn").and_then(|b| b.attribute((W, "val")));
        own.entry(sid).or_insert((vanish, based));
    }
    // Resolved once per style: a chain is walked until a style already known, so the work is linear.
    let mut known: HashMap<&str, bool> = HashMap::new();
    for (k, start) in own.keys().copied().enumerate() {
        if k % 1024 == 0 {
            ctx.tick()?;
        }
        let mut chain: Vec<&str> = Vec::new();
        let mut on_chain: HashSet<&str> = HashSet::new();
        let mut cur = Some(start);
        let mut answer = false;
        while let Some(s) = cur {
            if let Some(v) = known.get(s) {
                answer = *v;
                break;
            }
            // A style based on itself, directly or not: the chain ends.
            if !on_chain.insert(s) {
                break;
            }
            let Some((vanish, based)) = own.get(s) else {
                break;
            };
            chain.push(s);
            if let Some(v) = vanish {
                answer = *v;
                break;
            }
            cur = *based;
        }
        // Styles below the one that decided take its answer (none of them has a vanish of its own).
        for s in chain {
            known.insert(s, answer);
        }
    }
    Ok(known
        .into_iter()
        .filter(|(_, v)| *v)
        .map(|(k, _)| k.to_string())
        .collect())
}

pub(super) fn apply(ctx: &mut Ctx, edits: &[Edit]) -> Result<()> {
    let (main, parts) = word_parts(ctx)?;
    let mut names: Vec<String> = parts.iter().map(|p| p.name.clone()).collect();
    if let Some(c) = ctx.pkg.rel_of_type(&main, "comments")? {
        names.push(c);
    }
    ctx.last_id = ctx.max_id(&names)?;
    ctx.hidden_styles = hidden_styles(ctx, &main)?;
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
            Edit::InsertParagraphAfter { find, text } => {
                insert_paragraph(ctx, &parts, n, find, text)?;
            }
            Edit::DeleteParagraph { find } => delete_paragraph(ctx, &parts, n, find)?,
            Edit::InsertRowAfter { find, cells } => insert_row(ctx, &parts, n, find, cells)?,
            Edit::Comment { find, text } => comment(ctx, &parts, &main, n, find, text)?,
            Edit::AcceptChanges | Edit::RejectChanges => {
                let accept = matches!(e, Edit::AcceptChanges);
                let count = resolve(ctx, &parts, accept)?;
                ctx.applied.push(Applied {
                    edit: n,
                    location: "the whole document".into(),
                    count,
                });
            }
            Edit::Set { .. } => return Err(invalid(format!("Edit {n}: not a Word edit"))),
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
) -> Result<Option<(String, usize)>> {
    let items = scan(src, p, &ctx.hidden_styles);
    let spans = runs::find_in_runs(&run_texts(&items), find);
    if spans.is_empty() {
        return Ok(None);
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

/// Replace in one part. Returns the matches and the new text of the part (`None` when nothing matched);
/// the caller puts it in place once every edit of the batch is known to apply.
fn replace_part(
    ctx: &mut Ctx,
    part: &str,
    find: &str,
    with: &str,
) -> Result<(Hits, Option<String>)> {
    let mut text = ctx.text(part)?;
    let mut todo: Option<HashSet<usize>> = None;
    let mut hits: Hits = Vec::new();
    for _pass in 0..64 {
        let doc = ctx.parse(part, &text)?;
        let px = prefix_of(&doc.root_element(), W);
        let (paras, fallback) = split_paragraphs(&doc);
        let real = paras.len();
        // The Fallback copy of a text box is edited with the Choice copy, so both read the same; its
        // matches are not counted, and it gets indexes after the real paragraphs.
        let mut all = paras;
        all.extend(fallback);
        let mut cands: Vec<(usize, Range<usize>, String, usize)> = Vec::new();
        for (idx, p) in all.iter().enumerate() {
            if idx % 64 == 0 {
                ctx.tick()?;
            }
            if todo.as_ref().is_some_and(|t| !t.contains(&idx)) {
                continue;
            }
            if let Some((xml, n)) = replace_para(ctx, &text, *p, &px, find, with)? {
                cands.push((idx, p.range(), xml, n));
            }
        }
        if cands.is_empty() {
            break;
        }
        cands.sort_by_key(|c| c.1.start);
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
            if idx < real {
                hits.push((idx, n));
            }
            edits.push((r, xml));
        }
        text = splice(&text, edits);
        if deferred.is_empty() {
            break;
        }
        todo = Some(deferred);
    }
    hits.sort_unstable();
    let changed = (!hits.is_empty()).then_some(text);
    Ok((hits, changed))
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
    let mut found: Vec<(&WPart, Hits, String)> = Vec::new();
    for p in parts {
        let (h, text) = replace_part(ctx, &p.name, find, with)?;
        total += h.iter().map(|x| x.1).sum::<usize>();
        if let Some(t) = text {
            found.push((p, h, t));
        }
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
    for (p, h, text) in found {
        let nums: Vec<usize> = h.iter().map(|x| x.0 + 1).collect();
        where_.push(places(p.label, &nums));
        ctx.put(&p.name, text)?;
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

// ---- Paragraphs, rows, comments ----

/// Where `find` is: every paragraph of every part that holds it, as (part index, paragraph index).
fn paragraph_hits(ctx: &mut Ctx, parts: &[WPart], find: &str) -> Result<Vec<(usize, usize)>> {
    let mut hits = Vec::new();
    for (pi, part) in parts.iter().enumerate() {
        let text = ctx.text(&part.name)?;
        let doc = ctx.parse(&part.name, &text)?;
        for (idx, p) in paragraphs(&doc).iter().enumerate() {
            if idx % 64 == 0 {
                ctx.tick()?;
            }
            if paragraph_has(&text, *p, find, &ctx.hidden_styles) {
                hits.push((pi, idx));
            }
        }
    }
    Ok(hits)
}

fn describe(parts: &[WPart], hits: &[(usize, usize)]) -> String {
    let mut v = Vec::new();
    for (pi, idx) in hits.iter().take(5) {
        if let Some(p) = parts.get(*pi) {
            v.push(format!("{} {}", p.label, idx + 1));
        }
    }
    let more = hits.len().saturating_sub(5);
    if more > 0 {
        format!("{} and {more} more", v.join(", "))
    } else {
        v.join(", ")
    }
}

/// The one paragraph that holds `find`.
fn unique_paragraph(
    ctx: &mut Ctx,
    parts: &[WPart],
    n: usize,
    find: &str,
) -> Result<(usize, usize)> {
    let hits = paragraph_hits(ctx, parts, find)?;
    match hits.as_slice() {
        [] => Err(invalid(format!(
            "Edit {n}: no paragraph contains \"{}\"",
            short(find)
        ))),
        [one] => Ok(*one),
        many => Err(invalid(format!(
            "Edit {n}: \"{}\" is in {} paragraphs ({}); use more of the sentence so that it names one",
            short(find),
            many.len(),
            describe(parts, many)
        ))),
    }
}

const MARK_NAMES: [&str; 4] = ["ins", "del", "moveFrom", "moveTo"];

/// A paragraph's properties for a new or deleted paragraph: its own, with `mark` (a tracked insertion or
/// deletion of the paragraph mark) added. For a new paragraph (`fresh`) what belongs to the old place (a
/// section break, a property change, an old mark) is left out.
fn para_props(src: &str, ppr: Option<Node>, px: &str, mark: Option<&str>, fresh: bool) -> String {
    let mark = mark.unwrap_or("");
    let Some(ppr) = ppr.filter(|p| p.has_children()) else {
        return if mark.is_empty() {
            String::new()
        } else {
            format!("<{px}pPr><{px}rPr>{mark}</{px}rPr></{px}pPr>")
        };
    };
    let mut out = String::from(open_tag(src, &ppr));
    let mut had_rpr = false;
    for c in ppr.children() {
        if !c.is_element() {
            out.push_str(raw(src, &c));
            continue;
        }
        let name = local(&c);
        let ours = c.tag_name().namespace() == Some(W);
        if ours && fresh && matches!(name, "sectPr" | "pPrChange") {
            continue;
        }
        if ours && name == "rPr" {
            had_rpr = true;
            let mut r = String::from(open_tag(src, &c));
            if !c.has_children() {
                out.push_str(&format!("<{px}rPr>{mark}</{px}rPr>"));
                continue;
            }
            let mut put = mark.is_empty();
            for k in c.children() {
                let kname = local(&k);
                let is_mark = k.is_element()
                    && k.tag_name().namespace() == Some(W)
                    && (MARK_NAMES.contains(&kname) || kname == "rPrChange");
                if fresh && is_mark {
                    continue;
                }
                if !put && !(is_mark && kname == "ins") {
                    r.push_str(mark);
                    put = true;
                }
                r.push_str(raw(src, &k));
            }
            if !put {
                r.push_str(mark);
            }
            r.push_str(close_tag(src, &c));
            out.push_str(&r);
        } else {
            out.push_str(raw(src, &c));
        }
    }
    if !had_rpr && !mark.is_empty() {
        out.push_str(&format!("<{px}rPr>{mark}</{px}rPr>"));
    }
    out.push_str(close_tag(src, &ppr));
    out
}

fn insert_paragraph(
    ctx: &mut Ctx,
    parts: &[WPart],
    n: usize,
    find: &str,
    text: &str,
) -> Result<()> {
    check_text(text, &format!("Edit {n}: the new paragraph"))?;
    let (pi, idx) = unique_paragraph(ctx, parts, n, find)?;
    let Some(part) = parts.get(pi) else {
        return Ok(());
    };
    let src = ctx.text(&part.name)?;
    let doc = ctx.parse(&part.name, &src)?;
    let px = prefix_of(&doc.root_element(), W);
    let paras = paragraphs(&doc);
    let p = *paras
        .get(idx)
        .ok_or_else(|| invalid("The paragraph moved while editing"))?;
    let items = scan(&src, p, &ctx.hidden_styles);
    let rpr = items.iter().find_map(|i| match i {
        Item::Leaf(l) => Some(l.rpr),
        Item::Barrier => None,
    });
    let rpr = rpr.flatten();
    let author = ctx.opts.author.clone();
    let date = ctx.date.clone();
    let m = Marks {
        px: &px,
        author: &author,
        date: &date,
    };
    let ppr = child(&p, W, "pPr");
    let mut run = if text.is_empty() {
        String::new()
    } else {
        new_run(&px, rpr, text)
    };
    let props;
    if ctx.opts.track {
        let id = ctx.fresh_id();
        props = para_props(&src, ppr, &px, Some(&m.tag("ins", id)), true);
        if !run.is_empty() {
            let id = ctx.fresh_id();
            run = m.wrap("ins", id, &run);
        }
    } else {
        props = para_props(&src, ppr, &px, None, true);
    }
    let xml = format!("<{px}p>{props}{run}</{px}p>");
    let at = p.range().end;
    let out = splice(&src, vec![(at..at, xml)]);
    ctx.put(&part.name, out)?;
    ctx.applied.push(Applied {
        edit: n,
        location: format!("after {} {}", part.label, idx + 1),
        count: 1,
    });
    Ok(())
}

fn rename_el(raw_el: &str, px: &str, from: &str, to: &str) -> String {
    let open = format!("<{px}{from}");
    let close = format!("</{px}{from}>");
    let mut s = match raw_el.strip_prefix(&open) {
        Some(rest) => format!("<{px}{to}{rest}"),
        None => return raw_el.to_string(),
    };
    if let Some(stripped) = s.strip_suffix(&close) {
        s = format!("{stripped}</{px}{to}>");
    }
    s
}

/// A run as a tracked deletion: its text becomes deleted text.
fn deleted_run(src: &str, r: Node, px: &str, m: &Marks, id: u32) -> String {
    if !r.has_children() {
        return m.wrap("del", id, raw(src, &r));
    }
    let mut inner = String::from(open_tag(src, &r));
    for c in r.children() {
        let s = raw(src, &c);
        if is(&c, W, "t") {
            inner.push_str(&rename_el(s, px, "t", "delText"));
        } else if is(&c, W, "instrText") {
            inner.push_str(&rename_el(s, px, "instrText", "delInstrText"));
        } else {
            inner.push_str(s);
        }
    }
    inner.push_str(close_tag(src, &r));
    m.wrap("del", id, &inner)
}

/// The content of a paragraph (or a container in it) with every run a tracked deletion; `skip` is left out.
fn delete_content(
    ctx: &mut Ctx,
    src: &str,
    n: Node,
    px: &str,
    m: &Marks,
    skip: Option<NodeId>,
) -> String {
    let mut o = String::new();
    for c in n.children() {
        if skip == Some(c.id()) {
            continue;
        }
        if !c.is_element() || c.tag_name().namespace() != Some(W) {
            o.push_str(raw(src, &c));
            continue;
        }
        let name = local(&c);
        if name == "r" {
            let id = ctx.fresh_id();
            o.push_str(&deleted_run(src, c, px, m, id));
        } else if (CONTAINERS.contains(&name) || name == "sdt" || name == "sdtContent")
            && c.has_children()
        {
            o.push_str(open_tag(src, &c));
            o.push_str(&delete_content(ctx, src, c, px, m, None));
            o.push_str(close_tag(src, &c));
        } else {
            o.push_str(raw(src, &c));
        }
    }
    o
}

fn delete_paragraph(ctx: &mut Ctx, parts: &[WPart], n: usize, find: &str) -> Result<()> {
    let (pi, idx) = unique_paragraph(ctx, parts, n, find)?;
    let Some(part) = parts.get(pi) else {
        return Ok(());
    };
    let src = ctx.text(&part.name)?;
    let doc = ctx.parse(&part.name, &src)?;
    let px = prefix_of(&doc.root_element(), W);
    let paras = paragraphs(&doc);
    let p = *paras
        .get(idx)
        .ok_or_else(|| invalid("The paragraph moved while editing"))?;
    let range = p.range();
    let xml = if ctx.opts.track {
        let author = ctx.opts.author.clone();
        let date = ctx.date.clone();
        let m = Marks {
            px: &px,
            author: &author,
            date: &date,
        };
        let id = ctx.fresh_id();
        let ppr = child(&p, W, "pPr");
        let mut x = String::from(open_tag(&src, &p));
        x.push_str(&para_props(&src, ppr, &px, Some(&m.tag("del", id)), false));
        x.push_str(&delete_content(ctx, &src, p, &px, &m, ppr.map(|q| q.id())));
        x.push_str(close_tag(&src, &p));
        x
    } else {
        if let Some(parent) = p.parent() {
            let siblings = parent.children().filter(|c| is(c, W, "p")).count();
            if is(&parent, W, "tc") && siblings == 1 {
                return Err(invalid(format!(
                    "Edit {n}: the paragraph is the only one in its table cell, and a cell needs a paragraph; edit its text instead"
                )));
            }
        }
        String::new()
    };
    let out = splice(&src, vec![(range, xml)]);
    ctx.put(&part.name, out)?;
    ctx.applied.push(Applied {
        edit: n,
        location: format!("{} {}", part.label, idx + 1),
        count: 1,
    });
    Ok(())
}

/// The one table row that holds `find`: (part index, the row's index among the part's rows).
fn unique_row(ctx: &mut Ctx, parts: &[WPart], n: usize, find: &str) -> Result<(usize, usize)> {
    let mut found: Vec<(usize, usize)> = Vec::new();
    for (pi, part) in parts.iter().enumerate() {
        let text = ctx.text(&part.name)?;
        let doc = ctx.parse(&part.name, &text)?;
        let rows: Vec<Node> = doc
            .descendants()
            .filter(|r| is(r, W, "tr"))
            .filter(|r| !r.ancestors().any(|a| is(&a, MC, "Fallback")))
            .collect();
        let mut seen: HashSet<NodeId> = HashSet::new();
        for (k, p) in paragraphs(&doc).iter().enumerate() {
            if k % 64 == 0 {
                ctx.tick()?;
            }
            if let Some(tr) = p.ancestors().find(|a| is(a, W, "tr")) {
                if !seen.contains(&tr.id()) && paragraph_has(&text, *p, find, &ctx.hidden_styles) {
                    seen.insert(tr.id());
                }
            }
        }
        for (ri, r) in rows.iter().enumerate() {
            if seen.contains(&r.id()) {
                found.push((pi, ri));
            }
        }
    }
    match found.as_slice() {
        [] => Err(invalid(format!(
            "Edit {n}: no table row contains \"{}\"",
            short(find)
        ))),
        [one] => Ok(*one),
        many => Err(invalid(format!(
            "Edit {n}: \"{}\" is in {} table rows; use more of the text so that it names one row",
            short(find),
            many.len()
        ))),
    }
}

fn insert_row(
    ctx: &mut Ctx,
    parts: &[WPart],
    n: usize,
    find: &str,
    cells: &[String],
) -> Result<()> {
    for c in cells {
        check_text(c, &format!("Edit {n}: a cell"))?;
    }
    let (pi, ri) = unique_row(ctx, parts, n, find)?;
    let Some(part) = parts.get(pi) else {
        return Ok(());
    };
    let src = ctx.text(&part.name)?;
    let doc = ctx.parse(&part.name, &src)?;
    let px = prefix_of(&doc.root_element(), W);
    let tr = doc
        .descendants()
        .filter(|r| is(r, W, "tr"))
        .filter(|r| !r.ancestors().any(|a| is(&a, MC, "Fallback")))
        .nth(ri)
        .ok_or_else(|| invalid("The row moved while editing"))?;
    let tcs: Vec<Node> = tr.children().filter(|c| is(c, W, "tc")).collect();
    if tcs.len() != cells.len() {
        return Err(invalid(format!(
            "Edit {n}: the row has {} cells but {} were given",
            tcs.len(),
            cells.len()
        )));
    }
    let author = ctx.opts.author.clone();
    let date = ctx.date.clone();
    let m = Marks {
        px: &px,
        author: &author,
        date: &date,
    };
    let track = ctx.opts.track;
    let mut x = format!("<{px}tr>");
    if let Some(ex) = child(&tr, W, "tblPrEx") {
        x.push_str(raw(&src, &ex));
    }
    // The row's properties, with the tracked insertion of the row added.
    let row_mark = if track {
        let id = ctx.fresh_id();
        m.tag("ins", id)
    } else {
        String::new()
    };
    match child(&tr, W, "trPr") {
        Some(pr) if pr.has_children() => {
            x.push_str(open_tag(&src, &pr));
            for k in pr.children() {
                let drop = k.is_element()
                    && k.tag_name().namespace() == Some(W)
                    && matches!(local(&k), "ins" | "del" | "trPrChange");
                if !drop {
                    x.push_str(raw(&src, &k));
                }
            }
            x.push_str(&row_mark);
            x.push_str(close_tag(&src, &pr));
        }
        _ => {
            if !row_mark.is_empty() {
                x.push_str(&format!("<{px}trPr>{row_mark}</{px}trPr>"));
            }
        }
    }
    for (tc, text) in tcs.iter().zip(cells) {
        x.push_str(&format!("<{px}tc>"));
        if let Some(pr) = child(tc, W, "tcPr") {
            if pr.has_children() {
                x.push_str(open_tag(&src, &pr));
                for k in pr.children() {
                    let drop = k.is_element()
                        && k.tag_name().namespace() == Some(W)
                        && matches!(
                            local(&k),
                            "vMerge" | "cellIns" | "cellDel" | "cellMerge" | "tcPrChange"
                        );
                    if !drop {
                        x.push_str(raw(&src, &k));
                    }
                }
                x.push_str(close_tag(&src, &pr));
            } else {
                x.push_str(raw(&src, &pr));
            }
        }
        let first_p = child(tc, W, "p");
        let ppr = first_p.and_then(|p| child(&p, W, "pPr"));
        let rpr = first_p.and_then(|p| {
            scan(&src, p, &ctx.hidden_styles)
                .into_iter()
                .find_map(|i| match i {
                    Item::Leaf(l) => Some(l.rpr),
                    Item::Barrier => None,
                })
        });
        let rpr = rpr.flatten();
        let mark = if track {
            let id = ctx.fresh_id();
            Some(m.tag("ins", id))
        } else {
            None
        };
        x.push_str(&format!(
            "<{px}p>{}",
            para_props(&src, ppr, &px, mark.as_deref(), true)
        ));
        if !text.is_empty() {
            let run = new_run(&px, rpr, text);
            if track {
                let id = ctx.fresh_id();
                x.push_str(&m.wrap("ins", id, &run));
            } else {
                x.push_str(&run);
            }
        }
        x.push_str(&format!("</{px}p></{px}tc>"));
    }
    x.push_str(&format!("</{px}tr>"));
    let at = tr.range().end;
    let out = splice(&src, vec![(at..at, x)]);
    ctx.put(&part.name, out)?;
    ctx.applied.push(Applied {
        edit: n,
        location: format!("after table row {}", ri + 1),
        count: 1,
    });
    Ok(())
}

// ---- Comments ----

fn initials(author: &str) -> String {
    let s: String = author
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(3)
        .collect();
    if s.is_empty() {
        "F".into()
    } else {
        s
    }
}

fn rels_name(part: &str) -> String {
    match part.rsplit_once('/') {
        Some((d, f)) => format!("{d}/_rels/{f}.rels"),
        None => format!("_rels/{part}.rels"),
    }
}

fn insert_before_close(src: &str, close: &str, add: &str) -> Result<String> {
    if let Some(at) = src.rfind(close) {
        return Ok(format!(
            "{}{add}{}",
            slice(src, 0..at),
            slice(src, at..src.len())
        ));
    }
    // An empty root element written as `<Types .../>`.
    let t = src.trim_end();
    match t.strip_suffix("/>") {
        Some(head) => Ok(format!("{head}>{add}{close}")),
        None => Err(invalid("A part of the file is cut off")),
    }
}

/// Add the comment's text to `comments.xml`, which is made (with its relationship and content type) when
/// the file has none.
fn add_comment_part(ctx: &mut Ctx, main: &str, id: u32, text: &str) -> Result<()> {
    let author = ctx.opts.author.clone();
    let date = ctx.date.clone();
    let existing = ctx.pkg.rel_of_type(main, "comments")?;
    let body_of = |px: &str| {
        format!(
            "<{px}comment {px}id=\"{id}\" {px}author=\"{}\" {px}date=\"{}\" {px}initials=\"{}\"><{px}p><{px}r><{px}annotationRef/></{px}r><{px}r>{}</{px}r></{px}p></{px}comment>",
            esc_attr(&author),
            esc_attr(&date),
            esc_attr(&initials(&author)),
            text_xml(px, "t", text)
        )
    };
    match existing.filter(|c| ctx.has(c)) {
        Some(name) => {
            let src = ctx.text(&name)?;
            let doc = ctx.parse(&name, &src)?;
            let root = doc.root_element();
            let px = prefix_of(&root, W);
            let comment = body_of(&px);
            let out = if root.has_children() {
                let at = root.range().end - close_tag(&src, &root).len();
                splice(&src, vec![(at..at, comment)])
            } else {
                let r = raw(&src, &root);
                let open = r.strip_suffix("/>").unwrap_or(r);
                let close = format!("</{}comments>", px);
                splice(
                    &src,
                    vec![(root.range(), format!("{open}>{comment}{close}"))],
                )
            };
            ctx.put(&name, out)
        }
        None => {
            let dir = main.rsplit_once('/').map_or("", |(d, _)| d);
            let mut name = if dir.is_empty() {
                "comments.xml".to_string()
            } else {
                format!("{dir}/comments.xml")
            };
            let mut k = 1;
            while ctx.has(&name) {
                k += 1;
                name = if dir.is_empty() {
                    format!("comments{k}.xml")
                } else {
                    format!("{dir}/comments{k}.xml")
                };
            }
            let part = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:comments xmlns:w=\"{W}\">{}</w:comments>",
                body_of("w:")
            );
            ctx.put(&name, part)?;
            // The relationship, from the main part.
            let rname = rels_name(main);
            let target = name
                .rsplit('/')
                .next()
                .unwrap_or("comments.xml")
                .to_string();
            let rel_id = {
                let rels_text = if ctx.has(&rname) {
                    ctx.text(&rname)?
                } else {
                    String::new()
                };
                let mut i = 1;
                loop {
                    let c = format!("rIdFetlarComments{i}");
                    if !rels_text.contains(&format!("\"{c}\"")) {
                        break c;
                    }
                    i += 1;
                }
            };
            let rel = format!(
                "<Relationship Id=\"{rel_id}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments\" Target=\"{target}\"/>"
            );
            let new_rels = if ctx.has(&rname) {
                let t = ctx.text(&rname)?;
                insert_before_close(&t, "</Relationships>", &rel)?
            } else {
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{rel}</Relationships>"
                )
            };
            ctx.put(&rname, new_rels)?;
            // The content type.
            let ct = ctx.text("[Content_Types].xml")?;
            let over = format!(
                "<Override PartName=\"/{name}\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml\"/>"
            );
            let new_ct = insert_before_close(&ct, "</Types>", &over)?;
            ctx.put("[Content_Types].xml", new_ct)
        }
    }
}

fn comment(
    ctx: &mut Ctx,
    parts: &[WPart],
    main: &str,
    n: usize,
    find: &str,
    text: &str,
) -> Result<()> {
    check_text(text, &format!("Edit {n}: the comment"))?;
    if text.is_empty() {
        return Err(invalid(format!("Edit {n}: the comment is empty")));
    }
    let part = parts
        .first()
        .ok_or_else(|| invalid("Not a Word file (no main part)"))?;
    let src = ctx.text(&part.name)?;
    let doc = ctx.parse(&part.name, &src)?;
    let px = prefix_of(&doc.root_element(), W);
    let paras = paragraphs(&doc);
    let mut target = None;
    for (idx, p) in paras.iter().enumerate() {
        if idx % 64 == 0 {
            ctx.tick()?;
        }
        let items = scan(&src, *p, &ctx.hidden_styles);
        let spans = runs::find_in_runs(&run_texts(&items), find);
        if let Some(first) = spans.first() {
            target = Some((idx, *p, items, *first));
            break;
        }
    }
    let Some((idx, p, items, span)) = target else {
        return Err(invalid(format!(
            "Edit {n}: no match for \"{}\" in the text of the document (comments go on text in the body)",
            short(find)
        )));
    };
    let id = ctx.fresh_id();
    let spans = [span];
    let mut plans: HashMap<NodeId, Vec<Out>> = HashMap::new();
    for (i, item) in items.iter().enumerate() {
        let Item::Leaf(leaf) = item else { continue };
        let Some(ps) = runs::pieces(&leaf.text, i, &spans) else {
            continue;
        };
        let mut outs = Vec::new();
        for piece in ps {
            match piece {
                Piece::Keep(t) => outs.push(Out::In(run_with(&src, leaf, &px, "t", &t))),
                Piece::Hit {
                    text, first, last, ..
                } => {
                    if first {
                        outs.push(Out::In(format!("<{px}commentRangeStart {px}id=\"{id}\"/>")));
                    }
                    outs.push(Out::In(run_with(&src, leaf, &px, "t", &text)));
                    if last {
                        outs.push(Out::In(format!(
                            "<{px}commentRangeEnd {px}id=\"{id}\"/><{px}r><{px}commentReference {px}id=\"{id}\"/></{px}r>"
                        )));
                    }
                }
            }
        }
        plans.insert(leaf.node.id(), outs);
    }
    let xml = rewrite(ctx, &src, p, &px, &plans);
    let out = splice(&src, vec![(p.range(), xml)]);
    ctx.put(&part.name, out)?;
    add_comment_part(ctx, main, id, text)?;
    ctx.applied.push(Applied {
        edit: n,
        location: format!("{} {}", part.label, idx + 1),
        count: 1,
    });
    Ok(())
}

// ---- Accept and reject ----

/// Markers of a move's ends: dropped on accept and on reject, never counted as changes.
const RANGE_MARKS: [&str; 4] = [
    "moveFromRangeStart",
    "moveFromRangeEnd",
    "moveToRangeStart",
    "moveToRangeEnd",
];

const TRACKED: [&str; 20] = [
    "moveFromRangeStart",
    "moveFromRangeEnd",
    "moveToRangeStart",
    "moveToRangeEnd",
    "cellIns",
    "cellDel",
    "cellMerge",
    "ins",
    "del",
    "moveFrom",
    "moveTo",
    "rPrChange",
    "pPrChange",
    "sectPrChange",
    "tblPrChange",
    "tblPrExChange",
    "trPrChange",
    "tcPrChange",
    "tblGridChange",
    "numberingChange",
];

struct Resolver<'s> {
    src: &'s str,
    accept: bool,
    px: String,
    has: HashSet<NodeId>,
}

impl Resolver<'_> {
    fn name<'a>(n: &Node<'a, '_>) -> Option<&'a str> {
        (n.is_element() && n.tag_name().namespace() == Some(W)).then(|| n.tag_name().name())
    }

    fn deleted_to_text(&self, s: String) -> String {
        let px = &self.px;
        s.replace(&format!("<{px}delText"), &format!("<{px}t"))
            .replace(&format!("</{px}delText>"), &format!("</{px}t>"))
            .replace(&format!("<{px}delInstrText"), &format!("<{px}instrText"))
            .replace(
                &format!("</{px}delInstrText>"),
                &format!("</{px}instrText>"),
            )
    }

    fn tx(&self, n: Node) -> String {
        if !self.has.contains(&n.id()) {
            return raw(self.src, &n).to_string();
        }
        let Some(name) = Self::name(&n) else {
            return self.generic(n);
        };
        let parent = n.parent().and_then(|p| Self::name(&p));
        match name {
            "ins" | "moveTo" | "del" | "moveFrom" => {
                if matches!(parent, Some("rPr" | "trPr")) {
                    return String::new();
                }
                let keeps = matches!(name, "ins" | "moveTo") == self.accept;
                if !keeps {
                    return String::new();
                }
                let inner = self.children(n, None);
                if matches!(name, "del" | "moveFrom") {
                    self.deleted_to_text(inner)
                } else {
                    inner
                }
            }
            x if TRACKED.contains(&x) => String::new(),
            "tr" => {
                let mark = child(&n, W, "trPr").and_then(|pr| {
                    pr.children()
                        .find(|c| matches!(Self::name(c), Some("ins" | "del")))
                });
                let drop = mark.is_some_and(|m| {
                    let is_ins = Self::name(&m) == Some("ins");
                    is_ins != self.accept
                });
                if drop {
                    String::new()
                } else {
                    self.generic(n)
                }
            }
            "tc" => {
                let mark = child(&n, W, "tcPr").and_then(|pr| {
                    pr.children()
                        .find(|c| matches!(Self::name(c), Some("cellIns" | "cellDel")))
                });
                // An inserted cell goes when the insertion is rejected, a deleted one when it is accepted.
                let drop = mark.is_some_and(|m| (Self::name(&m) == Some("cellIns")) != self.accept);
                if drop {
                    String::new()
                } else {
                    self.generic(n)
                }
            }
            // Numbering added while tracking is taken away again on reject.
            "numPr" if !self.accept && child(&n, W, "ins").is_some() => String::new(),
            "rPr" | "pPr" | "tblPr" | "tcPr" | "trPr" | "sectPr" | "tblPrEx" | "tblGrid"
                if !self.accept =>
            {
                self.restore(n, name).unwrap_or_else(|| self.generic(n))
            }
            _ => self.generic(n),
        }
    }

    fn generic(&self, n: Node) -> String {
        if !n.has_children() {
            return raw(self.src, &n).to_string();
        }
        format!(
            "{}{}{}",
            open_tag(self.src, &n),
            self.children(n, None),
            close_tag(self.src, &n)
        )
    }

    /// Reject a change of properties: the old ones come back.
    fn restore(&self, n: Node, name: &str) -> Option<String> {
        let chg_name = format!("{name}Change");
        let chg = n
            .children()
            .find(|c| Self::name(c) == Some(chg_name.as_str()))?;
        let old = chg.children().find(|c| Self::name(c) == Some(name))?;
        let mut o = String::from(open_tag(self.src, &n));
        o.push_str(if old.has_children() {
            super::xmlx::inner(self.src, &old)
        } else {
            ""
        });
        if name == "pPr" {
            for c in n.children() {
                if matches!(Self::name(&c), Some("rPr" | "sectPr")) {
                    o.push_str(&self.tx(c));
                }
            }
        }
        if name == "sectPr" {
            // Header and footer links are not part of the tracked properties: they stay.
            let at = open_tag(self.src, &n).len();
            let links: String = n
                .children()
                .filter(|c| matches!(Self::name(c), Some("headerReference" | "footerReference")))
                .map(|c| raw(self.src, &c))
                .collect();
            o.insert_str(at, &links);
        }
        o.push_str(close_tag(self.src, &n));
        Some(o)
    }

    /// A paragraph that merges into the next when its mark is accepted as deleted or rejected as inserted.
    fn merges(&self, p: Node) -> bool {
        let mark = child(&p, W, "pPr")
            .and_then(|pp| child(&pp, W, "rPr"))
            .and_then(|r| {
                r.children()
                    .find(|c| Self::name(c).is_some_and(|x| MARK_NAMES.contains(&x)))
            });
        match mark.and_then(|m| Self::name(&m)) {
            Some("del" | "moveFrom") => self.accept,
            Some("ins" | "moveTo") => !self.accept,
            _ => false,
        }
    }

    fn children(&self, n: Node, skip: Option<NodeId>) -> String {
        let mut out = String::new();
        let mut carry = String::new();
        let kids: Vec<Node> = n.children().filter(|c| skip != Some(c.id())).collect();
        for (i, c) in kids.iter().enumerate() {
            if Self::name(c) == Some("p") {
                if carry.is_empty() && !self.has.contains(&c.id()) {
                    out.push_str(raw(self.src, c));
                    continue;
                }
                let next_is_p = kids
                    .iter()
                    .skip(i + 1)
                    .find(|k| k.is_element())
                    .is_some_and(|k| Self::name(k) == Some("p"));
                let merge = self.has.contains(&c.id()) && self.merges(*c) && next_is_p;
                let ppr = child(c, W, "pPr");
                let inner = self.children(*c, ppr.map(|q| q.id()));
                if merge {
                    carry.push_str(&inner);
                    continue;
                }
                let head = if self.has.contains(&c.id()) {
                    ppr.map(|q| self.tx(q)).unwrap_or_default()
                } else {
                    ppr.map(|q| raw(self.src, &q).to_string())
                        .unwrap_or_default()
                };
                if c.has_children() {
                    out.push_str(open_tag(self.src, c));
                    out.push_str(&head);
                    out.push_str(&carry);
                    out.push_str(&inner);
                    out.push_str(close_tag(self.src, c));
                } else {
                    out.push_str(raw(self.src, c));
                }
                carry.clear();
            } else {
                out.push_str(&self.tx(*c));
            }
        }
        out
    }
}

/// Accept or reject every tracked change in the parts that hold text. Returns how many changes there were.
fn resolve(ctx: &mut Ctx, parts: &[WPart], accept: bool) -> Result<usize> {
    let mut total = 0;
    for part in parts {
        ctx.tick()?;
        let src = ctx.text(&part.name)?;
        let doc = ctx.parse(&part.name, &src)?;
        let root = doc.root_element();
        let mut has: HashSet<NodeId> = HashSet::new();
        let mut count = 0;
        for n in doc.descendants().filter(|n| {
            n.is_element()
                && n.tag_name().namespace() == Some(W)
                && TRACKED.contains(&n.tag_name().name())
        }) {
            let parent_is_mark = n
                .parent()
                .is_some_and(|p| matches!(Resolver::name(&p), Some("rPr" | "trPr")))
                && MARK_NAMES.contains(&n.tag_name().name());
            if !parent_is_mark && !RANGE_MARKS.contains(&n.tag_name().name()) {
                count += 1;
            }
            for a in n.ancestors() {
                if !has.insert(a.id()) {
                    break;
                }
            }
        }
        if has.is_empty() {
            continue;
        }
        // The `has` set marks everything above a tracked element; a paragraph's mark counts as one.
        let r = Resolver {
            src: &src,
            accept,
            px: prefix_of(&root, W),
            has,
        };
        let body = r.tx(root);
        let out = format!(
            "{}{}{}",
            slice(&src, 0..root.range().start),
            body,
            slice(&src, root.range().end..src.len())
        );
        ctx.put(&part.name, out)?;
        total += count;
    }
    Ok(total)
}
