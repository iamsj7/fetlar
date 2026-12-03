//! Word (DOCX): body in document order, real list numbering, headings, tables, notes, headers and footers.

use crate::chart::{chart, smartart_blocks};
use crate::error::{invalid, Result};
use crate::html::html_blocks;
use crate::images::Images;
use crate::lists::fmt_num;
use crate::marks::rgb;
use crate::model::{
    table_full, Block, CellMark, Change, ChangeKind, Comment, Extra, Kind, Page, Seg, Span,
    TextMark,
};
use crate::pkg::{parse_xml, Package, Rels, A, C, DGM, M, MC, R, V, W, W14, WP};
use crate::util::{has_text, int_or, rtl_text, safe_url, strip};
use crate::xml::{
    attr, child, children, is, iter, iter_outside, join_text, kids, math_text, on, text, Node,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// Runs smaller than 2 pt are invisible in practice (a hidden-text trick); skipped.
const MIN_RUN_HALF_PT: i64 = 4;
/// Inline nesting deeper than this is not followed (malicious files).
pub(crate) const MAX_INLINE_DEPTH: usize = 256;
/// Comment ranges open at once, and marks kept in a whole document (a hostile file can open any number).
const MAX_OPEN_COMMENTS: usize = 256;
const MAX_MARKS: usize = 200_000;

#[derive(Default, Clone)]
struct Style {
    name: String,
    typ: Option<String>,
    based: Option<String>,
    outline: Option<i64>,
    num: Option<(String, i64)>,
    vanish: Option<bool>,
    bidi: Option<bool>,
    /// Run formatting of a character style (`Options::marks`).
    rpr: RunProps,
}

/// Run formatting that carries meaning: highlight, colour, shading, bold, italic.
#[derive(Default, Clone, PartialEq, Eq)]
struct RunProps {
    highlight: Option<String>,
    color: Option<String>,
    shading: Option<String>,
    bold: Option<bool>,
    italic: Option<bool>,
}

#[derive(Clone)]
struct Lvl {
    fmt: Option<String>,
    text: Option<String>,
    start: i64,
    lgl: bool,
}

struct Abstract {
    lvls: HashMap<i64, Lvl>,
    link: Option<String>,
}

struct Num {
    abstract_id: Option<String>,
    start: BTreeMap<i64, i64>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum CounterKey {
    Num(String),
    Abs(Option<String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fld {
    Instr,
    Result,
}

struct InlineState {
    fld: Vec<Fld>,
    breaks: i64,
    // Only used with `Options::marks`.
    marks: Vec<TextMark>,
    /// Characters of text pushed so far (up to the segment `seen`).
    chars: usize,
    seen: usize,
    change: Option<Change>,
    /// Comment ranges open here: (comment id, start offset).
    open: Vec<(String, usize)>,
}

impl InlineState {
    fn new() -> InlineState {
        InlineState {
            fld: Vec::new(),
            breaks: 0,
            marks: Vec::new(),
            chars: 0,
            seen: 0,
            change: None,
            open: Vec::new(),
        }
    }

    /// Count the text pushed since the last call; the offset where the next text starts.
    fn sync(&mut self, out: &[Seg]) -> usize {
        while let Some((t, _)) = out.get(self.seen) {
            self.chars += t.chars().count();
            self.seen += 1;
        }
        self.chars
    }
}

pub struct Docx<'p> {
    pkg: &'p Package,
    main: String,
    rels: Arc<Rels>,
    images: &'p mut Images,
    styles: HashMap<String, Style>,
    default_para_style: Option<String>,
    nums: HashMap<String, Num>,
    abstracts: HashMap<Option<String>, Abstract>,
    counters: HashMap<CounterKey, BTreeMap<i64, i64>>,
    note_order: Vec<(&'static str, String)>,
    page: i64,
    depth: usize,
    /// Keep hidden text (`--hidden`).
    hidden: bool,
    /// Read formatting and annotations (`--marks`).
    marks: bool,
    /// A header part is being read (its watermarks are annotations with `--marks`, not text).
    in_header: bool,
    diagrams: crate::DiagramMode,
    /// Comment ids in the order they are met, with their labels ("c1").
    comment_ids: Vec<String>,
    /// Position of each comment id in `comment_ids`.
    comment_index: HashMap<String, usize>,
    /// Marks made so far in the document (bounded).
    mark_total: usize,
    /// Text each comment covers.
    comment_anchor: HashMap<String, String>,
    /// Comment ranges still open at the end of a paragraph.
    open_comments: Vec<String>,
}

/// The marks a run's properties carry: highlight, colour (not automatic or black), shading, bold, italic.
fn parse_rpr(rpr: Node) -> RunProps {
    let fill = |name: &str, key: &str| -> Option<String> {
        child(rpr, W, name)
            .and_then(|e| attr(e, W, key))
            .and_then(rgb)
            .filter(|c| c != "000000" || key == "fill")
    };
    RunProps {
        highlight: child(rpr, W, "highlight")
            .and_then(|e| attr(e, W, "val"))
            .filter(|v| !v.is_empty() && *v != "none")
            .map(str::to_string),
        color: fill("color", "val"),
        shading: fill("shd", "fill").filter(|c| c != "FFFFFF"),
        bold: child(rpr, W, "b").map(|e| on(Some(e), W, "val")),
        italic: child(rpr, W, "i").map(|e| on(Some(e), W, "val")),
    }
}

/// Properties of `from` replace those of `into` where `from` sets them.
fn merge_props(into: &mut RunProps, from: &RunProps) {
    if from.highlight.is_some() {
        into.highlight.clone_from(&from.highlight);
    }
    if from.color.is_some() {
        into.color.clone_from(&from.color);
    }
    if from.shading.is_some() {
        into.shading.clone_from(&from.shading);
    }
    if from.bold.is_some() {
        into.bold = from.bold;
    }
    if from.italic.is_some() {
        into.italic = from.italic;
    }
}

/// A legacy form check box (`w:ffData`): checked, or unchecked.
fn form_checkbox(ff: Node) -> Option<bool> {
    let cb = child(ff, W, "checkBox")?;
    Some(match child(cb, W, "checked") {
        Some(c) => on(Some(c), W, "val"),
        None => on(child(cb, W, "default"), W, "val"),
    })
}

/// Add a mark, merging it into the one before when it is the same formatting right next to it.
fn push_mark(marks: &mut Vec<TextMark>, m: TextMark) {
    if let Some(last) = marks.last_mut() {
        let same = last.end == m.start
            && last.start < last.end
            && m.start < m.end
            && last.comment.is_none()
            && m.comment.is_none()
            && last.highlight == m.highlight
            && last.color == m.color
            && last.shading == m.shading
            && last.bold == m.bold
            && last.italic == m.italic
            && last.change == m.change
            && last.link == m.link;
        if same {
            last.end = m.end;
            return;
        }
    }
    marks.push(m);
}

/// A tracked change's author and date.
fn change_of(n: Node, kind: ChangeKind) -> Change {
    let get = |k: &str| attr(n, W, k).filter(|v| !v.is_empty()).map(str::to_string);
    Change {
        kind,
        author: get("author"),
        date: get("date"),
    }
}

/// A picture's alternative text: the description of its drawing, else its title.
fn drawing_alt<'a>(blip: Node<'a, '_>) -> Option<&'a str> {
    for a in blip.ancestors().skip(1) {
        if is(a, WP, "inline") || is(a, WP, "anchor") {
            let d = child(a, WP, "docPr")?;
            return d
                .attribute("descr")
                .filter(|v| !v.trim().is_empty())
                .or_else(|| d.attribute("title").filter(|v| !v.trim().is_empty()));
        }
        if is(a, W, "p") {
            break;
        }
    }
    None
}

fn numpr(n: Option<Node>) -> Option<(String, i64)> {
    let n = n?;
    let num_id = child(n, W, "numId").and_then(|e| attr(e, W, "val"));
    let lvl = child(n, W, "ilvl")
        .map(|e| int_or(attr(e, W, "val"), 0))
        .unwrap_or(0);
    Some((num_id.unwrap_or("").to_string(), lvl))
}

impl<'p> Docx<'p> {
    pub fn new(
        pkg: &'p Package,
        main: &str,
        images: &'p mut Images,
        hidden: bool,
        marks: bool,
    ) -> Result<Docx<'p>> {
        let rels = pkg.rels(main)?;
        let mut d = Docx {
            pkg,
            main: main.to_string(),
            rels,
            images,
            styles: HashMap::new(),
            default_para_style: None,
            nums: HashMap::new(),
            abstracts: HashMap::new(),
            counters: HashMap::new(),
            note_order: Vec::new(),
            page: 1,
            depth: 0,
            hidden,
            marks,
            in_header: false,
            diagrams: crate::DiagramMode::Off,
            comment_ids: Vec::new(),
            comment_index: HashMap::new(),
            mark_total: 0,
            comment_anchor: HashMap::new(),
            open_comments: Vec::new(),
        };
        d.load_styles()?;
        d.load_numbering()?;
        Ok(d)
    }

    /// Read connector diagrams too (`Options::diagrams`).
    pub fn with_diagrams(mut self, mode: crate::DiagramMode) -> Docx<'p> {
        self.diagrams = mode;
        self
    }

    // ---- styles / numbering ----

    fn load_styles(&mut self) -> Result<()> {
        let Some(part) = self.pkg.rel_of_type(&self.main, "styles")? else {
            return Ok(());
        };
        if !self.pkg.has(&part) {
            return Ok(());
        }
        let text = self.pkg.text(&part)?;
        let doc = parse_xml(&text)?;
        for st in iter(doc.root(), W, "style") {
            let Some(sid) = attr(st, W, "styleId").filter(|s| !s.is_empty()) else {
                continue;
            };
            let name = match child(st, W, "name") {
                Some(n) => attr(n, W, "val").unwrap_or(""),
                None => sid,
            };
            let mut info = Style {
                name: name.to_lowercase(),
                typ: attr(st, W, "type").map(str::to_string),
                based: child(st, W, "basedOn")
                    .and_then(|b| attr(b, W, "val"))
                    .map(str::to_string),
                ..Default::default()
            };
            if let Some(ppr) = child(st, W, "pPr") {
                if let Some(ol) = child(ppr, W, "outlineLvl") {
                    info.outline = Some(int_or(attr(ol, W, "val"), 9));
                }
                info.num = numpr(child(ppr, W, "numPr"));
                if let Some(b) = child(ppr, W, "bidi") {
                    info.bidi = Some(on(Some(b), W, "val"));
                }
            }
            if let Some(rpr) = child(st, W, "rPr") {
                if let Some(v) = child(rpr, W, "vanish") {
                    info.vanish = Some(on(Some(v), W, "val"));
                }
                // The Hyperlink character style colours every link: not a mark.
                if self.marks && !info.name.starts_with("hyperlink") {
                    info.rpr = parse_rpr(rpr);
                }
            }
            let is_default = matches!(attr(st, W, "default"), Some("1" | "true"));
            if is_default && info.typ.as_deref() == Some("paragraph") {
                self.default_para_style = Some(sid.to_string());
            }
            self.styles.insert(sid.to_string(), info);
        }
        Ok(())
    }

    fn style_chain(&self, sid: Option<&str>) -> Vec<&Style> {
        let mut out = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        let mut cur = sid;
        while let Some(s) = cur.filter(|s| !s.is_empty()) {
            if seen.contains(&s) {
                break;
            }
            let Some(st) = self.styles.get(s) else { break };
            seen.push(s);
            out.push(st);
            cur = st.based.as_deref();
        }
        out
    }

    fn style_num(&self, sid: Option<&str>) -> Option<(String, i64)> {
        self.style_chain(sid)
            .into_iter()
            .find_map(|s| s.num.clone())
    }
    fn style_bidi(&self, sid: Option<&str>) -> Option<bool> {
        self.style_chain(sid).into_iter().find_map(|s| s.bidi)
    }
    fn style_outline(&self, sid: Option<&str>) -> Option<i64> {
        self.style_chain(sid).into_iter().find_map(|s| s.outline)
    }
    fn style_vanish(&self, sid: Option<&str>) -> bool {
        self.style_chain(sid)
            .into_iter()
            .find_map(|s| s.vanish)
            .unwrap_or(false)
    }

    fn load_numbering(&mut self) -> Result<()> {
        let Some(part) = self.pkg.rel_of_type(&self.main, "numbering")? else {
            return Ok(());
        };
        if !self.pkg.has(&part) {
            return Ok(());
        }
        let text = self.pkg.text(&part)?;
        let doc = parse_xml(&text)?;
        for an in iter(doc.root(), W, "abstractNum") {
            let mut lvls = HashMap::new();
            for lvl in iter(an, W, "lvl") {
                let il = int_or(attr(lvl, W, "ilvl"), 0);
                let fmt = match child(lvl, W, "numFmt") {
                    Some(f) => attr(f, W, "val").map(str::to_string),
                    None => Some("decimal".to_string()),
                };
                let txt = match child(lvl, W, "lvlText") {
                    Some(t) => attr(t, W, "val").map(str::to_string),
                    None => Some(String::new()),
                };
                let start = child(lvl, W, "start")
                    .map(|s| int_or(attr(s, W, "val"), 1))
                    .unwrap_or(1);
                lvls.insert(
                    il,
                    Lvl {
                        fmt,
                        text: txt,
                        start,
                        lgl: child(lvl, W, "isLgl").is_some(),
                    },
                );
            }
            let link = child(an, W, "numStyleLink")
                .and_then(|l| attr(l, W, "val"))
                .map(str::to_string);
            self.abstracts.insert(
                attr(an, W, "abstractNumId").map(str::to_string),
                Abstract { lvls, link },
            );
        }
        for num in iter(doc.root(), W, "num") {
            let aid = child(num, W, "abstractNumId")
                .and_then(|a| attr(a, W, "val"))
                .map(str::to_string);
            let mut start = BTreeMap::new();
            for ov in iter(num, W, "lvlOverride") {
                if let Some(so) = child(ov, W, "startOverride") {
                    start.insert(
                        int_or(attr(ov, W, "ilvl"), 0),
                        int_or(attr(so, W, "val"), 1),
                    );
                }
            }
            if let Some(id) = attr(num, W, "numId") {
                self.nums.insert(
                    id.to_string(),
                    Num {
                        abstract_id: aid,
                        start,
                    },
                );
            }
        }
        Ok(())
    }

    /// (label, ordered) for the next item of this list level, advancing the counters.
    fn list_label(&mut self, num_id: &str, ilvl: i64) -> Option<(String, bool)> {
        let num = self.nums.get(num_id)?;
        let mut abs_key = Some(num.abstract_id.clone().unwrap_or_default());
        let mut absn = self.abstracts.get(&abs_key);
        if let Some(a) = absn {
            if a.lvls.is_empty() {
                if let Some(link) = &a.link {
                    // Numbering defined through a numbering style.
                    if self.styles.contains_key(link) {
                        if let Some((lid, _)) = self.style_num(Some(link)) {
                            if let Some(ln) = self.nums.get(&lid) {
                                abs_key = Some(ln.abstract_id.clone().unwrap_or_default());
                                absn = self.abstracts.get(&abs_key);
                            }
                        }
                    }
                }
            }
        }
        let absn = absn?;
        let default_lvl = Lvl {
            fmt: Some("decimal".into()),
            text: Some(format!("%{}.", ilvl + 1)),
            start: 1,
            lgl: false,
        };
        let lvl = absn.lvls.get(&ilvl).cloned().unwrap_or(default_lvl);
        let fmt = lvl
            .fmt
            .clone()
            .filter(|f| !f.is_empty())
            .unwrap_or_else(|| "decimal".into())
            .to_lowercase();
        if fmt == "none" {
            return Some((String::new(), false));
        }
        let key = if num.start.is_empty() {
            CounterKey::Abs(num.abstract_id.clone())
        } else {
            CounterKey::Num(num_id.to_string())
        };
        let start = *num.start.get(&ilvl).unwrap_or(&lvl.start);
        let num_start = num.start.clone();
        let lvls: HashMap<i64, Lvl> = absn.lvls.clone();
        let counts = self.counters.entry(key).or_default();
        counts.retain(|k, _| *k <= ilvl); // a higher level restarts the levels below it
        let c = counts
            .get(&ilvl)
            .copied()
            .unwrap_or(start.saturating_sub(1))
            .saturating_add(1);
        counts.insert(ilvl, c);
        if fmt == "bullet" {
            return Some((String::new(), false));
        }
        let pattern = lvl
            .text
            .clone()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| format!("%{}.", ilvl + 1));
        let mut out = String::new();
        let mut chars = pattern.chars().peekable();
        while let Some(ch) = chars.next() {
            let digit = if ch == '%' {
                chars.peek().and_then(|c| c.to_digit(10))
            } else {
                None
            };
            if let Some(digit) = digit {
                chars.next();
                let k = digit as i64 - 1;
                let (lv_fmt, lv_start) = match lvls.get(&k) {
                    Some(l) => (l.fmt.clone(), l.start),
                    None => (Some("decimal".into()), 1),
                };
                let n = counts
                    .get(&k)
                    .copied()
                    .unwrap_or_else(|| *num_start.get(&k).unwrap_or(&lv_start));
                let f = if lvl.lgl {
                    "decimal".to_string()
                } else {
                    lv_fmt
                        .filter(|f| !f.is_empty())
                        .unwrap_or_else(|| "decimal".into())
                };
                out.push_str(&fmt_num(n, &f));
            } else {
                out.push(ch);
            }
        }
        Some((strip(&out).to_string(), true))
    }

    // ---- inline content ----

    fn run_hidden(&self, r: Node) -> bool {
        if self.hidden {
            return false;
        }
        if let Some(rpr) = child(r, W, "rPr") {
            if let Some(v) = child(rpr, W, "vanish") {
                return on(Some(v), W, "val");
            }
            if let Some(sz) = child(rpr, W, "sz") {
                let v = attr(sz, W, "val").filter(|v| !v.is_empty()).unwrap_or("99");
                if let Ok(n) = strip(v).parse::<i64>() {
                    if n < MIN_RUN_HALF_PT {
                        return true;
                    }
                }
            }
            if let Some(rs) = child(rpr, W, "rStyle") {
                if self.style_vanish(attr(rs, W, "val")) {
                    return true;
                }
            }
        }
        false
    }

    /// The label ("c1") of a comment id, assigned in the order comments are met.
    fn comment_label(&mut self, id: &str) -> String {
        let pos = match self.comment_index.get(id) {
            Some(&p) => p,
            None => {
                self.comment_ids.push(id.to_string());
                let p = self.comment_ids.len() - 1;
                self.comment_index.insert(id.to_string(), p);
                p
            }
        };
        format!("c{}", pos + 1)
    }

    /// A finished run: its marks (formatting, tracked insertion, link) over the text it added.
    fn run_mark(
        &self,
        r: Node,
        st: &mut InlineState,
        out: &[Seg],
        url: Option<&str>,
        start: usize,
    ) {
        let end = st.sync(out);
        if end <= start {
            return;
        }
        let mut props = RunProps::default();
        if let Some(rpr) = child(r, W, "rPr") {
            if let Some(rs) = child(rpr, W, "rStyle").and_then(|s| attr(s, W, "val")) {
                for s in self.style_chain(Some(rs)).into_iter().rev() {
                    merge_props(&mut props, &s.rpr);
                }
            }
            merge_props(&mut props, &parse_rpr(rpr));
        }
        let (bold, italic) = (props.bold.unwrap_or(false), props.italic.unwrap_or(false));
        let m = TextMark {
            start,
            end,
            highlight: props.highlight,
            color: props.color,
            shading: props.shading,
            bold,
            italic,
            change: st.change.clone(),
            link: url.map(str::to_string),
            ..TextMark::default()
        };
        if !m.is_plain() {
            push_mark(&mut st.marks, m);
        }
    }

    /// The marks of a finished paragraph: comment ranges still open run on into the next paragraph, and each
    /// mark gets the text it covers.
    fn finish_marks(&mut self, st: &mut InlineState, segs: &[Seg], txt: &str) -> Vec<TextMark> {
        let total = st.sync(segs);
        for (id, start) in std::mem::take(&mut st.open) {
            let label = self.comment_label(&id);
            st.marks.push(TextMark {
                start,
                end: total,
                comment: Some(label),
                ..TextMark::default()
            });
            if self.open_comments.len() < MAX_OPEN_COMMENTS {
                self.open_comments.push(id);
            }
        }
        let mut marks = std::mem::take(&mut st.marks);
        let room = MAX_MARKS.saturating_sub(self.mark_total);
        marks.truncate(room);
        self.mark_total += marks.len();
        if marks.is_empty() {
            return marks;
        }
        marks.sort_by_key(|m| (m.start, m.end));
        let chars: Vec<char> = txt.chars().collect();
        for m in marks.iter_mut() {
            if m.change.as_ref().is_some_and(|c| c.kind == ChangeKind::Del) {
                continue; // the deleted text is the mark's own
            }
            let s = m.start.min(chars.len());
            let e = m.end.min(chars.len()).max(s);
            m.text = chars.get(s..e).unwrap_or_default().iter().collect();
            if let Some(label) = &m.comment {
                let a = self.comment_anchor.entry(label.clone()).or_default();
                if has_text(&m.text) {
                    if !a.is_empty() {
                        a.push(' ');
                    }
                    a.push_str(strip(&m.text));
                }
            }
        }
        marks
    }

    fn inline(
        &mut self,
        el: Node,
        st: &mut InlineState,
        out: &mut Vec<Seg>,
        extras: &mut Vec<Block>,
        url: Option<&str>,
        depth: usize,
    ) {
        if depth > MAX_INLINE_DEPTH {
            // Pathologically deep inline nesting: keep the visible text, read without recursion.
            for r in iter(el, W, "r") {
                if !self.run_hidden(r) {
                    for t in children(r, W, "t") {
                        out.push((text(t).to_string(), url.map(str::to_string)));
                    }
                }
            }
            return;
        }
        for ch in kids(el) {
            if self.pkg.over_time() {
                break;
            }
            let tn = ch.tag_name();
            let (ns, name) = (tn.namespace().unwrap_or(""), tn.name());
            if ns == W && name == "r" {
                let hidden = self.run_hidden(ch);
                let run_start = if self.marks { st.sync(out) } else { 0 };
                for rc in kids(ch) {
                    let rt = rc.tag_name();
                    let (rns, rn) = (rt.namespace().unwrap_or(""), rt.name());
                    if rns == W && rn == "fldChar" {
                        match attr(rc, W, "fldCharType") {
                            Some("begin") => {
                                st.fld.push(Fld::Instr);
                                // A legacy form check box shows its state, not its field code.
                                if !hidden {
                                    if let Some(checked) =
                                        child(rc, W, "ffData").and_then(form_checkbox)
                                    {
                                        out.push((
                                            if checked { "\u{2611}" } else { "\u{2610}" }.into(),
                                            url.map(str::to_string),
                                        ));
                                    }
                                }
                            }
                            Some("separate") => {
                                if let Some(last) = st.fld.last_mut() {
                                    *last = Fld::Result;
                                }
                            }
                            Some("end") => {
                                st.fld.pop();
                            }
                            _ => {}
                        }
                        continue;
                    }
                    if st.fld.contains(&Fld::Instr) {
                        continue;
                    }
                    if rns == W && rn == "lastRenderedPageBreak" {
                        st.breaks += 1;
                        continue;
                    }
                    if rns == W && rn == "br" && attr(rc, W, "type") == Some("page") {
                        st.breaks += 1;
                        continue;
                    }
                    if hidden {
                        continue; // pictures in hidden runs are hidden too
                    }
                    let u = || url.map(str::to_string);
                    if rns == W {
                        match rn {
                            "t" => out.push((text(rc).to_string(), u())),
                            "tab" | "ptab" => out.push(("\t".into(), u())),
                            "br" | "cr" => out.push(("\n".into(), u())),
                            "noBreakHyphen" => out.push(("-".into(), u())),
                            "sym" => {
                                if let Some(c) = symbol_char(
                                    attr(rc, W, "font").unwrap_or(""),
                                    attr(rc, W, "char").unwrap_or(""),
                                ) {
                                    out.push((c.to_string(), u()));
                                }
                            }
                            "footnoteReference" | "endnoteReference" => {
                                let kind = if rn == "footnoteReference" {
                                    "footnote"
                                } else {
                                    "endnote"
                                };
                                let nid = attr(rc, W, "id").unwrap_or("").to_string();
                                let pos = match self
                                    .note_order
                                    .iter()
                                    .position(|(k, i)| *k == kind && *i == nid)
                                {
                                    Some(p) => p,
                                    None => {
                                        self.note_order.push((kind, nid));
                                        self.note_order.len() - 1
                                    }
                                };
                                out.push((format!("[^{}]", pos + 1), None));
                            }
                            "drawing" | "pict" | "object" => self.drawing(rc, extras),
                            "ruby" => {
                                if let Some(base) = child(rc, W, "rubyBase") {
                                    self.inline(base, st, out, extras, url, depth + 1);
                                }
                            }
                            _ => {}
                        }
                    } else if rns == MC && rn == "AlternateContent" {
                        if let Some(choice) = child(rc, MC, "Choice") {
                            for d in kids(choice) {
                                self.drawing(d, extras);
                            }
                        }
                    }
                }
                if self.marks {
                    self.run_mark(ch, st, out, url, run_start);
                }
            } else if ns == W && name == "hyperlink" {
                let mut link: Option<String> = None;
                if let Some(rid) = attr(ch, R, "id") {
                    if let Some(rel) = self.rels.get(rid) {
                        if rel.external {
                            link = safe_url(&rel.target);
                        }
                    }
                }
                let next = link.as_deref().or(url);
                self.inline(ch, st, out, extras, next, depth + 1);
            } else if ns == W && matches!(name, "del" | "moveFrom") {
                if self.marks {
                    // A tracked deletion: its text is not in the paragraph; the mark says where it was.
                    let mut gone = String::new();
                    for t in ch
                        .descendants()
                        .filter(|d| is(*d, W, "delText") || (is(*d, W, "t") && !is(ch, W, "del")))
                    {
                        gone.push_str(text(t));
                    }
                    if has_text(&gone) {
                        let at = st.sync(out);
                        st.marks.push(TextMark {
                            start: at,
                            end: at,
                            text: gone,
                            change: Some(change_of(ch, ChangeKind::Del)),
                            ..TextMark::default()
                        });
                    }
                }
                continue;
            } else if ns == W && matches!(name, "pPr" | "rPr") {
                continue;
            } else if ns == M && matches!(name, "oMath" | "oMathPara") {
                let t = if self.marks {
                    crate::math::linear(ch)
                } else {
                    math_text(ch)
                };
                out.push((t, url.map(str::to_string)));
            } else if self.marks && ns == W && name == "commentRangeStart" {
                if let Some(id) = attr(ch, W, "id") {
                    let at = st.sync(out);
                    if st.open.len() >= MAX_OPEN_COMMENTS {
                        continue;
                    }
                    st.open.push((id.to_string(), at));
                }
            } else if self.marks && ns == W && name == "commentRangeEnd" {
                if let Some(id) = attr(ch, W, "id") {
                    let at = st.sync(out);
                    if let Some(i) = st.open.iter().rposition(|(o, _)| o == id) {
                        let (_, start) = st.open.remove(i);
                        let label = self.comment_label(id);
                        st.marks.push(TextMark {
                            start,
                            end: at,
                            comment: Some(label),
                            ..TextMark::default()
                        });
                    }
                }
            } else if ns == MC && name == "AlternateContent" {
                if let Some(choice) = child(ch, MC, "Choice") {
                    self.inline(choice, st, out, extras, url, depth + 1);
                }
            } else if ns == W && name == "sdt" {
                if let Some(content) = child(ch, W, "sdtContent") {
                    let before = out.len();
                    self.inline(content, st, out, extras, url, depth + 1);
                    // A check box content control with no glyph in it: show its state.
                    let checked = child(ch, W, "sdtPr")
                        .and_then(|p| child(p, W14, "checkbox"))
                        .map(|c| {
                            child(c, W14, "checked")
                                .and_then(|v| attr(v, W14, "val"))
                                .is_some_and(|v| matches!(v, "1" | "true"))
                        });
                    if let Some(checked) = checked {
                        if !out
                            .get(before..)
                            .unwrap_or_default()
                            .iter()
                            .any(|(t, _)| has_text(t))
                        {
                            out.push((
                                if checked { "\u{2611}" } else { "\u{2610}" }.into(),
                                url.map(str::to_string),
                            ));
                        }
                    }
                }
            } else if self.marks && ns == W && matches!(name, "ins" | "moveTo") {
                // Inserted text: its runs carry the change.
                let saved = st.change.replace(change_of(ch, ChangeKind::Ins));
                self.inline(ch, st, out, extras, url, depth + 1);
                st.change = saved;
            } else {
                // w:ins, w:moveTo, w:smartTag, w:customXml, w:fldSimple, w:dir, w:bdo, ...
                self.inline(ch, st, out, extras, url, depth + 1);
            }
        }
    }

    /// Text boxes, charts, SmartArt and pictures inside a drawing, as extra blocks after the paragraph.
    fn drawing(&mut self, el: Node, extras: &mut Vec<Block>) {
        let stop = (W, "txbxContent");
        // Connector diagrams (groups and canvases of shapes): the diagram takes its shapes' text. Node text is
        // read with the document's own rules (hidden text stays hidden), once per text box.
        let mut taken: HashSet<usize> = HashSet::new();
        let mut cached: HashMap<usize, Vec<Block>> = HashMap::new();
        if self.diagrams != crate::DiagramMode::Off {
            let (mut shapes, lines, bodies) =
                crate::diagram::docx::collect(el, &|| self.pkg.over_time());
            if !lines.is_empty() {
                for (i, tx) in bodies {
                    let blocks = self.blocks(tx);
                    let text = blocks
                        .iter()
                        .map(|b| b.text.as_str())
                        .filter(|t| crate::util::has_text(t))
                        .collect::<Vec<_>>()
                        .join("\n");
                    if let Some(sh) = shapes.get_mut(i) {
                        sh.rtl = rtl_text(&text);
                        sh.text = text;
                    }
                    cached.insert(tx.id().get_usize(), blocks);
                }
                crate::diagram::docx::finish(&mut shapes);
                let page = crate::diagram::docx::page_of(&shapes);
                let built =
                    crate::diagram::resolve::build(&shapes, &lines, page, self.diagrams, false);
                for b in built {
                    let rtl = b.diagram.nodes.iter().filter(|n| n.rtl).count() * 2
                        > b.diagram.nodes.len();
                    let text = crate::diagram::render::lines(&b.diagram, rtl).join("\n");
                    extras.push(Block::diagram(text, rtl, b.diagram));
                    taken.extend(b.consumed);
                }
            }
        }
        // A text box belongs to its `wps:wsp`: skipped only when the diagram took that shape.
        let owner_key = |tx: Node| {
            tx.ancestors()
                .find(|a| crate::diagram::docx::is_wsp(*a))
                .map(|a| a.id().get_usize())
        };
        for txbx in iter_outside(el, W, "txbxContent", stop) {
            // A WordArt watermark in a header is reported as a watermark (`--marks`), not as text.
            if self.marks && self.in_header && txbx.ancestors().any(is_watermark_shape) {
                continue;
            }
            if owner_key(txbx).is_some_and(|k| taken.contains(&k)) {
                continue;
            }
            if let Some(b) = cached.remove(&txbx.id().get_usize()) {
                extras.extend(b);
                continue;
            }
            let b = self.blocks(txbx);
            extras.extend(b);
        }
        for gd in iter_outside(el, A, "graphicData", stop) {
            if let Some(c) = child(gd, C, "chart") {
                if let Some(rel) = attr(c, R, "id").and_then(|rid| self.rels.get(rid)) {
                    if let Ok(Some(b)) = chart(self.pkg, &rel.target) {
                        extras.push(b);
                    }
                }
                continue;
            }
            if let Some(ri) = child(gd, DGM, "relIds") {
                if let Some(rel) = attr(ri, R, "dm").and_then(|rid| self.rels.get(rid)) {
                    let layout = attr(ri, R, "lo")
                        .and_then(|rid| self.rels.get(rid))
                        .map(|r| r.target.as_str());
                    if let Ok(b) = smartart_blocks(self.pkg, &rel.target, layout, self.diagrams) {
                        extras.extend(b);
                    }
                }
                continue;
            }
        }
        let mut seen: Vec<&str> = Vec::new();
        for blip in iter_outside(el, A, "blip", stop) {
            if let Some(rid) = attr(blip, R, "embed").filter(|r| !r.is_empty()) {
                if !seen.contains(&rid) {
                    seen.push(rid);
                    let alt = drawing_alt(blip);
                    if let Some(b) = self.images.block_alt(self.pkg, &self.rels, rid, alt) {
                        extras.push(b);
                    }
                }
            }
        }
        for im in iter_outside(el, V, "imagedata", stop) {
            if let Some(rid) = attr(im, R, "id").filter(|r| !r.is_empty()) {
                if !seen.contains(&rid) {
                    seen.push(rid);
                    let alt = im.parent_element().and_then(|s| s.attribute("alt"));
                    if let Some(b) = self.images.block_alt(self.pkg, &self.rels, rid, alt) {
                        extras.push(b);
                    }
                }
            }
        }
    }

    // ---- blocks ----

    fn paragraph(&mut self, p: Node) -> Vec<Block> {
        let ppr = child(p, W, "pPr");
        let (mut sid, mut np, mut bidi, mut outline) = (None, None, None, None);
        if let Some(ppr) = ppr {
            sid = child(ppr, W, "pStyle")
                .and_then(|s| attr(s, W, "val"))
                .map(str::to_string);
            np = numpr(child(ppr, W, "numPr"));
            bidi = child(ppr, W, "bidi").map(|b| on(Some(b), W, "val"));
            outline = child(ppr, W, "outlineLvl").map(|o| int_or(attr(o, W, "val"), 9));
        }
        let sid = sid
            .filter(|s| !s.is_empty())
            .or_else(|| self.default_para_style.clone());
        let sid_ref = sid.as_deref();
        if np.is_none() {
            np = self.style_num(sid_ref);
        }
        if bidi.is_none() {
            bidi = self.style_bidi(sid_ref);
        }
        if outline.is_none() {
            outline = self.style_outline(sid_ref);
        }
        let name = sid_ref
            .and_then(|s| self.styles.get(s))
            .map(|s| s.name.clone())
            .unwrap_or_default();

        let mut st = InlineState::new();
        if self.marks {
            st.open = self.open_comments.drain(..).map(|id| (id, 0)).collect();
        }
        let mut segs: Vec<Seg> = Vec::new();
        let mut extras: Vec<Block> = Vec::new();
        self.inline(p, &mut st, &mut segs, &mut extras, None, 0);
        let page = self.page;
        self.page += st.breaks;
        let txt: String = segs.iter().map(|(t, _)| t.as_str()).collect();
        let marks = if self.marks {
            self.finish_marks(&mut st, &segs, &txt)
        } else {
            Vec::new()
        };
        let mut blocks = Vec::new();
        if has_text(&txt) || marks.iter().any(|m| m.change.is_some() && m.start == m.end) {
            let rtl = bidi.unwrap_or_else(|| rtl_text(&txt));
            let is_list = np
                .as_ref()
                .is_some_and(|(id, _)| !id.is_empty() && id != "0");
            let (mut label, mut ordered) = (None, false);
            if let Some((id, lvl)) = np.clone().filter(|_| is_list) {
                if let Some((l, o)) = self.list_label(&id, lvl) {
                    ordered = o;
                    label = Some(l).filter(|l| !l.is_empty());
                }
            }
            let level = if name == "title" {
                Some(1)
            } else if let Some(n) = heading_level(&name) {
                Some(n)
            } else {
                outline.filter(|o| *o < 9).map(|o| o + 1)
            };
            let mut marks = marks;
            let mut b = if let Some(level) = level {
                if let Some(l) = &label {
                    let lead = format!("{l} ");
                    for m in marks.iter_mut() {
                        m.start += lead.chars().count();
                        m.end += lead.chars().count();
                    }
                    segs.insert(0, (lead, None));
                }
                Block::from_segs(Kind::Heading, segs, Some(rtl)).with_level(level.min(6))
            } else if is_list {
                let lvl = np.as_ref().map(|n| n.1).unwrap_or_default();
                Block::from_segs(Kind::ListItem, segs, Some(rtl)).list(lvl, ordered, label)
            } else {
                Block::from_segs(Kind::Paragraph, segs, Some(rtl))
            };
            b.page = Some(page);
            b.marks = marks;
            blocks.push(b);
        }
        for e in extras.iter_mut() {
            if e.page.is_none() {
                e.page = Some(page);
            }
        }
        blocks.extend(extras);
        blocks
    }

    fn cell_text(inner: &[Block]) -> (String, Vec<Block>, Vec<TextMark>) {
        // Text of each block, its marks and how many characters of a list label come before them.
        let mut parts: Vec<(String, &[TextMark], usize)> = Vec::new();
        let mut extras = Vec::new();
        for b in inner {
            if matches!(b.kind, Kind::Table | Kind::Image | Kind::Chart) {
                extras.push(b.clone()); // nested tables follow the parent table as their own blocks
            } else {
                let label = b
                    .label
                    .as_deref()
                    .filter(|l| !l.is_empty())
                    .map(|l| format!("{l} "))
                    .unwrap_or_default();
                parts.push((
                    format!("{label}{}", b.text),
                    &b.marks,
                    label.chars().count(),
                ));
            }
        }
        let mut text = String::new();
        let mut marks = Vec::new();
        let mut at = 0usize;
        let mut first = true;
        for (p, ms, lead) in parts {
            let gone = ms
                .iter()
                .any(|m| m.change.as_ref().is_some_and(|c| c.kind == ChangeKind::Del));
            if !has_text(&p) && !gone {
                continue;
            }
            if !first {
                text.push('\n');
                at += 1;
            }
            first = false;
            for m in ms {
                let mut m = m.clone();
                m.start += at + lead;
                m.end += at + lead;
                marks.push(m);
            }
            at += p.chars().count();
            text.push_str(&p);
        }
        (text, extras, marks)
    }

    fn table(&mut self, tbl: Node) -> Vec<Block> {
        fn wrapper(n: Node) -> bool {
            is(n, W, "sdt")
                || is(n, W, "customXml")
                || is(n, W, "ins")
                || is(n, W, "moveTo")
                || is(n, W, "sdtContent")
        }
        fn collect<'a, 'i>(
            container: Node<'a, 'i>,
            tag: &str,
            out: &mut Vec<Node<'a, 'i>>,
            depth: usize,
        ) {
            for ch in kids(container) {
                if is(ch, W, tag) {
                    out.push(ch);
                } else if wrapper(ch) && depth < MAX_INLINE_DEPTH {
                    collect(ch, tag, out, depth + 1);
                }
            }
        }
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut header_rows = 0usize;
        let mut extras: Vec<Block> = Vec::new();
        let mut cell_blocks: Vec<Vec<Block>> = Vec::new();
        let mut cell_marks: Vec<CellMark> = Vec::new();
        // Merged cells: every cell that starts a merge, and the open vertical merge of each column.
        let mut merged: Vec<Span> = Vec::new();
        let mut open: HashMap<usize, (usize, usize)> = HashMap::new();
        let page = self.page;
        let mut trs = Vec::new();
        collect(tbl, "tr", &mut trs, 0);
        for (i, tr) in trs.into_iter().enumerate() {
            if self.pkg.over_time() {
                break;
            }
            let trpr = child(tr, W, "trPr");
            if trpr.is_some_and(|t| child(t, W, "del").is_some()) {
                continue;
            }
            let mut row: Vec<String> = Vec::new();
            if let Some(trpr) = trpr {
                if let Some(gb) = child(trpr, W, "gridBefore") {
                    let n = int_or(attr(gb, W, "val"), 0).clamp(0, 1000) as usize;
                    row.extend(std::iter::repeat_n(String::new(), n));
                }
                if child(trpr, W, "tblHeader").is_some() && header_rows == i {
                    header_rows += 1;
                }
            }
            let mut tcs = Vec::new();
            collect(tr, "tc", &mut tcs, 0);
            for tc in tcs {
                if self.pkg.over_time() {
                    break;
                }
                let (mut span, mut cont, mut restart) = (1usize, false, false);
                let mut fill: Option<String> = None;
                if let Some(tcpr) = child(tc, W, "tcPr") {
                    if self.marks {
                        fill = child(tcpr, W, "shd")
                            .and_then(|s| attr(s, W, "fill"))
                            .and_then(rgb)
                            .filter(|c| c != "FFFFFF");
                    }
                    if let Some(gs) = child(tcpr, W, "gridSpan") {
                        span = int_or(attr(gs, W, "val"), 1).clamp(1, 1000) as usize;
                    }
                    if let Some(vm) = child(tcpr, W, "vMerge") {
                        let v = attr(vm, W, "val")
                            .filter(|v| !v.is_empty())
                            .unwrap_or("continue");
                        cont = v == "continue";
                        restart = !cont;
                    }
                }
                let inner = self.blocks(tc);
                let (txt, ex, tmarks) = Self::cell_text(&inner);
                cell_blocks.push(inner);
                extras.extend(ex);
                let (r, c) = (rows.len(), row.len());
                if !cont && (fill.is_some() || !tmarks.is_empty()) {
                    cell_marks.push(CellMark {
                        row: r,
                        col: c,
                        fill: fill.as_deref().and_then(crate::model::Rgb::parse),
                        more: (!tmarks.is_empty()).then(|| {
                            Box::new(crate::model::CellMore {
                                marks: tmarks,
                                ..Default::default()
                            })
                        }),
                        ..CellMark::default()
                    });
                }
                if cont {
                    match open.get_mut(&c) {
                        Some((at, last))
                            if *last + 1 == r
                                && merged.get(*at).is_some_and(|m| m.colspan == span) =>
                        {
                            if let Some(m) = merged.get_mut(*at) {
                                m.rowspan += 1;
                            }
                            *last = r;
                        }
                        _ => {
                            open.remove(&c);
                        }
                    }
                } else if restart || span > 1 {
                    if restart {
                        open.insert(c, (merged.len(), r));
                    } else {
                        open.remove(&c);
                    }
                    merged.push(Span {
                        row: r,
                        col: c,
                        rowspan: 1,
                        colspan: span,
                    });
                } else {
                    open.remove(&c);
                }
                row.push(if cont { String::new() } else { txt });
                row.extend(std::iter::repeat_n(String::new(), span - 1));
            }
            rows.push(row);
        }
        if rows.len() == 1
            && rows
                .first()
                .is_some_and(|r| r.iter().filter(|c| has_text(c)).count() <= 1)
        {
            // A one-cell table is a layout box (very common in forms): emit its content as normal blocks.
            return cell_blocks.into_iter().flatten().collect();
        }
        let rtl = child(tbl, W, "tblPr")
            .and_then(|p| child(p, W, "bidiVisual"))
            .map(|b| on(Some(b), W, "val"));
        let mut out = Vec::new();
        merged.retain(|m| m.rowspan * m.colspan > 1);
        if let Some(mut t) = table_full(rows, merged, rtl, header_rows.max(1), cell_marks) {
            t.page = Some(page);
            out.push(t);
        }
        out.extend(extras);
        out
    }

    fn blocks(&mut self, container: Node) -> Vec<Block> {
        self.depth += 1;
        let out = if self.depth > self.pkg.limits.max_nesting {
            self.flat_text(container)
        } else {
            self.blocks_inner(container)
        };
        self.depth -= 1;
        out
    }

    /// Content nested deeper than the limit: its visible text as plain paragraphs, read without recursion.
    fn flat_text(&self, container: Node) -> Vec<Block> {
        let mut out = Vec::new();
        for p in iter(container, W, "p") {
            if self.pkg.over_time() {
                break;
            }
            let mut runs: Vec<Node> = Vec::new();
            for ch in kids(p) {
                if is(ch, W, "r") {
                    runs.push(ch);
                } else if ["hyperlink", "ins", "moveTo", "smartTag", "sdt", "fldSimple"]
                    .iter()
                    .any(|t| is(ch, W, t))
                {
                    for r in iter(ch, W, "r") {
                        if !r.descendants().skip(1).any(|d| is(d, W, "p")) {
                            runs.push(r);
                        }
                    }
                }
            }
            let mut t = String::new();
            for r in runs {
                if self.run_hidden(r) {
                    continue;
                }
                for x in children(r, W, "t") {
                    t.push_str(text(x));
                }
            }
            if has_text(&t) {
                out.push(Block::text(Kind::Paragraph, t, None));
            }
        }
        out
    }

    fn blocks_inner(&mut self, container: Node) -> Vec<Block> {
        let mut out = Vec::new();
        for ch in kids(container) {
            if self.pkg.over_time() {
                break;
            }
            let tn = ch.tag_name();
            let (ns, name) = (tn.namespace().unwrap_or(""), tn.name());
            if ns == W && name == "p" {
                out.extend(self.paragraph(ch));
            } else if ns == W && name == "tbl" {
                out.extend(self.table(ch));
            } else if ns == W && name == "sdt" {
                if let Some(c) = child(ch, W, "sdtContent") {
                    out.extend(self.blocks(c));
                }
            } else if ns == MC && name == "AlternateContent" {
                if let Some(c) = child(ch, MC, "Choice") {
                    out.extend(self.blocks(c));
                }
            } else if ns == W
                && matches!(
                    name,
                    "customXml" | "ins" | "moveTo" | "sdtContent" | "txbxContent"
                )
            {
                out.extend(self.blocks(ch));
            } else if ns == W && name == "altChunk" {
                // Imported content (HTML or text) that Word shows inline.
                let Some(rel) = attr(ch, R, "id")
                    .and_then(|rid| self.rels.get(rid))
                    .cloned()
                else {
                    continue;
                };
                if rel.external || !self.pkg.has(&rel.target) {
                    continue;
                }
                let Ok(data) = self.pkg.read(&rel.target) else {
                    continue;
                };
                let lower = rel.target.to_lowercase();
                let first = data.iter().find(|b| !b.is_ascii_whitespace());
                if lower.ends_with(".htm")
                    || lower.ends_with(".html")
                    || lower.ends_with(".xhtml")
                    || first == Some(&b'<')
                {
                    out.extend(html_blocks(&String::from_utf8_lossy(&data)));
                } else if lower.ends_with(".txt") {
                    for t in String::from_utf8_lossy(&data).split("\n\n") {
                        if has_text(t) {
                            out.push(Block::text(Kind::Paragraph, strip(t), None));
                        }
                    }
                }
            }
        }
        out
    }

    fn notes(&mut self, kind: &str) -> Result<HashMap<String, Vec<Block>>> {
        let mut out = HashMap::new();
        let Some(part) = self.pkg.rel_of_type(&self.main, &format!("{kind}s"))? else {
            return Ok(out);
        };
        if !self.pkg.has(&part) {
            return Ok(out);
        }
        let text = self.pkg.text(&part)?;
        let doc = parse_xml(&text)?;
        for n in iter(doc.root(), W, kind) {
            if matches!(
                attr(n, W, "type"),
                Some("separator" | "continuationSeparator" | "continuationNotice")
            ) {
                continue;
            }
            let b = self.blocks(n);
            out.insert(attr(n, W, "id").unwrap_or("").to_string(), b);
        }
        Ok(out)
    }

    /// Comments as blocks (footnote-like), in the order their ranges come in the document; comments that cover
    /// nothing follow.
    fn comment_blocks(&mut self) -> Result<Vec<Block>> {
        if !self.marks {
            return Ok(Vec::new());
        }
        type Entry = (Option<String>, Option<String>, String);
        let mut by_id: HashMap<String, Entry> = HashMap::new();
        let mut file_order: Vec<String> = Vec::new();
        if let Some(part) = self.pkg.rel_of_type(&self.main, "comments")? {
            if self.pkg.has(&part) {
                let src = self.pkg.text(&part)?;
                let doc = parse_xml(&src)?;
                for c in iter(doc.root(), W, "comment") {
                    let Some(id) = attr(c, W, "id") else { continue };
                    let get = |k: &str| {
                        attr(c, W, k)
                            .filter(|v| !v.trim().is_empty())
                            .map(str::to_string)
                    };
                    let paras: Vec<String> = iter(c, W, "p")
                        .map(|p| strip(&join_text(p, W, "t")).to_string())
                        .filter(|t| !t.is_empty())
                        .collect();
                    file_order.push(id.to_string());
                    by_id.insert(
                        id.to_string(),
                        (get("author"), get("date"), paras.join("\n")),
                    );
                }
            }
        }
        for id in file_order {
            self.comment_label(&id);
        }
        let mut out = Vec::new();
        for (i, id) in self.comment_ids.clone().iter().enumerate() {
            let Some((author, date, text)) = by_id.get(id) else {
                continue;
            };
            let label = format!("c{}", i + 1);
            let anchor = self
                .comment_anchor
                .get(&label)
                .filter(|a| has_text(a))
                .cloned();
            let mut shown = String::new();
            if let Some(a) = author {
                shown.push_str(a);
            }
            if let Some(d) = date {
                let day = d.split('T').next().unwrap_or(d);
                shown.push_str(&format!(" ({day})"));
            }
            if !shown.is_empty() {
                shown.push_str(": ");
            }
            shown.push_str(&text.replace('\n', " "));
            if let Some(a) = &anchor {
                shown.push_str(&format!(" (on: \u{201c}{a}\u{201d})"));
            }
            let mut b = Block::annotation(
                Kind::Footnote,
                shown,
                Extra::Comment(Comment {
                    label: label.clone(),
                    author: author.clone(),
                    date: date.clone(),
                    text: text.clone(),
                    anchor,
                    ..Comment::default()
                }),
            );
            b.label = Some(label);
            out.push(b);
        }
        Ok(out)
    }

    /// Default header or footer of every section, once each (deduplicated by content).
    fn header_footer(&mut self, kind: &str) -> Result<Vec<Block>> {
        let mut blocks = Vec::new();
        let mut seen: Vec<(Kind, String)> = Vec::new();
        let targets: Vec<String> = self
            .rels
            .iter()
            .filter(|r| r.typ == kind && !r.external && self.pkg.has(&r.target))
            .map(|r| r.target.clone())
            .collect();
        for target in targets {
            let text = self.pkg.text(&target)?;
            let doc = parse_xml(&text)?;
            let in_header = kind == "header";
            self.in_header = in_header;
            let mut found = self.blocks(doc.root_element());
            self.in_header = false;
            if self.marks && in_header {
                found.extend(watermarks(
                    doc.root_element(),
                    self.pkg.limits.max_nesting.saturating_mul(4),
                    &|r| self.run_hidden(r),
                ));
            }
            for mut b in found {
                let key_text = if b.text.is_empty() {
                    format!("{:?}", b.rows)
                } else {
                    b.text.clone()
                };
                let key = (b.kind, key_text);
                let keep = has_text(&b.text) || matches!(b.kind, Kind::Table | Kind::Image);
                if !keep || seen.contains(&key) {
                    continue;
                }
                seen.push(key);
                if b.kind == Kind::Paragraph {
                    b.kind = if kind == "header" {
                        Kind::Header
                    } else {
                        Kind::Footer
                    };
                }
                blocks.push(b);
            }
        }
        Ok(blocks)
    }

    /// `doc` is the parsed main part.
    pub fn pages(self, doc: &roxmltree::Document) -> Result<Vec<Page>> {
        let body = child(doc.root_element(), W, "body")
            .ok_or_else(|| invalid("DOCX has no document body"))?;
        self.pages_with(|d, all| {
            all.append(&mut d.blocks(body));
            Ok(())
        })
    }

    /// [`pages`](Self::pages) from the main part's text `src` cut into pieces (the messages of
    /// [`crate::docx_body::scan`], which may still be coming): each piece is parsed and read in turn, so only
    /// one piece's DOM is in memory. An error (malformed XML among them, or the cutting stopped) means the
    /// caller should read the whole part instead, which says what is wrong.
    pub(crate) fn pages_cut(
        self,
        src: &str,
        msgs: &mut dyn Iterator<Item = crate::docx_body::Msg>,
    ) -> Result<Vec<Page>> {
        use crate::docx_body::Msg;
        let uncut = || invalid("DOCX body could not be cut");
        let Some(Msg::Head { head, tail }) = msgs.next() else {
            return Err(uncut());
        };
        let wrap = crate::docx_body::Wrap::new(&head, &tail);
        self.pages_with(|d, out| {
            let mut buf = String::new();
            loop {
                match msgs.next() {
                    Some(Msg::Piece(r)) => {
                        if d.pkg.over_time() {
                            // The read fails on time; the rest is not read.
                            return Ok(());
                        }
                        let piece = src.get(r).ok_or_else(uncut)?;
                        buf.clear();
                        buf.reserve(head.len() + piece.len() + tail.len());
                        wrap.head_for(piece, &mut buf, &|| d.pkg.over_time());
                        buf.push_str(piece);
                        buf.push_str(&tail);
                        let doc = parse_xml(&buf)?;
                        let body = child(doc.root_element(), W, "body").ok_or_else(uncut)?;
                        out.extend(d.blocks(body));
                    }
                    Some(Msg::End { body_tag, body }) => {
                        // What the pieces do not cover is checked as the whole part would be, and the element
                        // cut as the body must be the document's one w:body.
                        let skeleton = crate::docx_body::skeleton(src, &body).ok_or_else(uncut)?;
                        let sk = parse_xml(&skeleton)?;
                        let root = sk.root_element();
                        let mut bodies = children(root, W, "body");
                        let first = bodies.next().map(|b| b.range().start);
                        if !is(root, W, "document")
                            || first != Some(body_tag)
                            || bodies.next().is_some()
                        {
                            return Err(uncut());
                        }
                        return Ok(());
                    }
                    _ => return Err(uncut()),
                }
            }
        })
    }

    /// The document's page: headers, the body (`body` reads it, onto the blocks it is given), notes, comments
    /// and footers.
    fn pages_with(
        mut self,
        body: impl FnOnce(&mut Self, &mut Vec<Block>) -> Result<()>,
    ) -> Result<Vec<Page>> {
        // The body's blocks go straight after the header's.
        let mut all = self.header_footer("header")?;
        body(&mut self, &mut all)?;
        self.pkg.check_time()?;
        let footer = self.header_footer("footer")?;
        let comment_blocks = self.comment_blocks()?;
        let mut notes_blocks = Vec::new();
        if !self.note_order.is_empty() {
            let fnotes = self.notes("footnote")?;
            let enotes = self.notes("endnote")?;
            let order = self.note_order.clone();
            for (n, (kind, nid)) in order.iter().enumerate() {
                let content = if *kind == "footnote" {
                    fnotes.get(nid)
                } else {
                    enotes.get(nid)
                };
                let parts: Vec<&str> = content
                    .into_iter()
                    .flatten()
                    .filter(|b| !b.text.is_empty())
                    .map(|b| b.text.as_str())
                    .collect();
                let t = parts.join(" ");
                if has_text(&t) {
                    let mut b = Block::text(Kind::Footnote, strip(&t), None);
                    b.label = Some((n + 1).to_string());
                    notes_blocks.push(b);
                }
            }
        }
        all.extend(notes_blocks);
        all.extend(comment_blocks);
        all.extend(footer);
        Ok(vec![Page {
            number: 1,
            title: None,
            blocks: all,
        }])
    }
}

/// Whether a DrawingML shape (or its anchor) is a text watermark: Word names it `PowerPlusWaterMarkObject...`
/// and gives it a WordArt geometry.
fn is_watermark_shape(n: Node) -> bool {
    if n.tag_name().name() == "wsp" {
        let art = iter(n, A, "prstGeom").any(|g| {
            g.attribute("prst")
                .is_some_and(|p| p.starts_with("textPlain"))
        });
        if art {
            return true;
        }
    }
    (is(n, WP, "anchor") || is(n, WP, "inline"))
        && child(n, WP, "docPr")
            .and_then(|d| d.attribute("name"))
            .is_some_and(|name| name.to_lowercase().contains("watermark"))
}

/// Most watermarks reported for one header part, nodes walked and nesting followed.
const MAX_WATERMARKS: usize = 16;
const MAX_WATERMARK_NODES: usize = 200_000;

/// The watermarks of a header part, one annotation block each: the words of a text watermark (VML
/// `v:textpath`, or a DrawingML WordArt shape) and the alt text of a picture watermark. One walk over the
/// part, bounded in depth, nodes and results. `hidden` tells a run Word does not show (as in the body).
fn watermarks(root: Node, max_depth: usize, hidden: &dyn Fn(Node) -> bool) -> Vec<Block> {
    let mut found: Vec<(String, bool)> = Vec::new();
    // Anchors (and inline drawings) met, with whether they hold or are named as a watermark.
    let mut anchors: Vec<(Node, bool, Vec<String>)> = Vec::new();
    // (node, depth, nearest enclosing anchor)
    let mut stack: Vec<(Node, usize, Option<usize>)> = vec![(root, 0, None)];
    let mut nodes = 0usize;
    while let Some((n, depth, anchor)) = stack.pop() {
        nodes += 1;
        if nodes > MAX_WATERMARK_NODES {
            break;
        }
        let mut here = anchor;
        if is(n, V, "shape") {
            if let Some(t) = child(n, V, "textpath").and_then(|t| t.attribute("string")) {
                found.push((t.to_string(), false));
            } else if child(n, V, "imagedata").is_some() {
                let named = n
                    .attribute("id")
                    .is_some_and(|i| i.to_lowercase().contains("watermark"));
                if let (true, Some(alt)) = (named, n.attribute("alt").filter(|a| has_text(a))) {
                    found.push((alt.to_string(), true));
                }
            }
        } else if is(n, WP, "anchor") || is(n, WP, "inline") {
            let named = child(n, WP, "docPr")
                .and_then(|d| d.attribute("name"))
                .is_some_and(|name| name.to_lowercase().contains("watermark"));
            anchors.push((n, named, Vec::new()));
            here = Some(anchors.len() - 1);
        } else if let (true, Some(i)) = (is(n, W, "p") || is(n, W, "t"), anchor) {
            // The words of the anchor's own paragraphs, collected in this walk (bounded in size).
            if let Some(words) = anchors.get_mut(i).map(|a| &mut a.2) {
                let shown = || !n.parent().is_some_and(|r| is(r, W, "r") && hidden(r));
                if is(n, W, "p") {
                    words.push(String::new());
                } else if let Some(last) = words
                    .last_mut()
                    .filter(|l| l.len() < 4096)
                    .filter(|_| shown())
                {
                    last.push_str(text(n));
                }
            }
        } else if is(n, A, "prstGeom")
            && n.attribute("prst")
                .is_some_and(|p| p.starts_with("textPlain"))
        {
            if let Some(i) = anchor {
                if let Some(a) = anchors.get_mut(i) {
                    a.1 = true;
                }
            }
        }
        if depth < max_depth {
            // Reversed, so that the walk is in document order.
            let at = stack.len();
            stack.extend(kids(n).map(|k| (k, depth + 1, here)));
            if let Some(added) = stack.get_mut(at..) {
                added.reverse();
            }
        }
    }
    // Every flagged anchor counts towards the cap, whether or not it gives a result.
    let mut processed = 0usize;
    for (anchor, flagged, words) in anchors {
        if found.len() >= MAX_WATERMARKS || processed >= MAX_WATERMARKS {
            break;
        }
        if !flagged {
            continue;
        }
        processed += 1;
        let words: Vec<String> = words.into_iter().filter(|t| has_text(t)).collect();
        if !words.is_empty() {
            found.push((words.join(" "), false));
        } else if let Some(alt) = child(anchor, WP, "docPr")
            .and_then(|d| d.attribute("descr"))
            .filter(|a| has_text(a))
        {
            found.push((alt.to_string(), true));
        }
    }
    found.truncate(MAX_WATERMARKS);
    found
        .into_iter()
        .map(|(text, picture)| {
            let text = strip(&text).to_string();
            Block::annotation(
                Kind::Header,
                format!("[watermark: {text}]"),
                Extra::Watermark { text, picture },
            )
        })
        .collect()
}

/// "heading 2" -> 2 (style names are lowercased).
fn heading_level(name: &str) -> Option<i64> {
    let rest = name.strip_prefix("heading")?;
    let rest = rest.trim_start_matches(crate::util::is_space);
    rest.chars()
        .next()
        .and_then(|c| c.to_digit(10))
        .map(|d| d as i64)
}

/// w:sym glyphs from symbol fonts are private-use code points (F000 + the font's byte). The common ones are
/// mapped to Unicode; unknown ones are dropped (they have no reliable meaning as text).
fn symbol_char(font: &str, code: &str) -> Option<char> {
    let cp = u32::from_str_radix(strip(code), 16).ok()?;
    if !(0xF000..=0xF0FF).contains(&cp) {
        return char::from_u32(cp);
    }
    let b = (cp - 0xF000) as u8;
    let f = font.to_lowercase();
    if f.starts_with("wingdings 2") {
        return match b {
            0xA3 => Some('☐'),
            0x52 => Some('☑'),
            0x54 => Some('☒'),
            0x50 => Some('✓'),
            0x4F => Some('✗'),
            0x53 => Some('☒'),
            _ => None,
        };
    }
    if f.starts_with("wingdings") {
        return match b {
            0xA8 => Some('☐'),
            0xFE => Some('☒'),
            0xFD => Some('☒'),
            0xFC => Some('✓'),
            0xFB => Some('✗'),
            0x6F => Some('☐'),
            0x78 => Some('☒'),
            0x9F => Some('•'),
            0xA7 => Some('▪'),
            0x6C => Some('●'),
            0x6E => Some('■'),
            0xD8 => Some('➢'),
            0xE0 => Some('→'),
            0xF0 => Some('⇨'),
            0x4A => Some('☺'),
            0x4C => Some('☹'),
            _ => None,
        };
    }
    if f == "symbol" {
        const UPPER: &str = "ΑΒΧΔΕΦΓΗΙϑΚΛΜΝΟΠΘΡΣΤΥςΩΞΨΖ";
        const LOWER: &str = "αβχδεφγηιϕκλμνοπθρστυϖωξψζ";
        if (0x41..0x41 + 26).contains(&b) {
            return UPPER.chars().nth((b - 0x41) as usize);
        }
        if (0x61..0x61 + 26).contains(&b) {
            return LOWER.chars().nth((b - 0x61) as usize);
        }
        return match b {
            0xB0 => Some('°'),
            0xB1 => Some('±'),
            0xB4 => Some('×'),
            0xB8 => Some('÷'),
            0xA3 => Some('≤'),
            0xB3 => Some('≥'),
            0xB9 => Some('≠'),
            0xBB => Some('≈'),
            0xA5 => Some('∞'),
            0xD6 => Some('√'),
            0xE5 => Some('∑'),
            0xD5 => Some('∏'),
            0xB7 => Some('•'),
            0xAE => Some('→'),
            0xAC => Some('←'),
            0xAD => Some('↑'),
            0xAF => Some('↓'),
            0xAB => Some('↔'),
            0xD2 => Some('®'),
            0xD3 => Some('©'),
            0xD4 => Some('™'),
            0xE2 => Some('®'),
            0xE3 => Some('©'),
            0xE4 => Some('™'),
            0xA2 => Some('′'),
            0xB2 => Some('″'),
            0xBC => Some('…'),
            0xB5 => Some('∝'),
            0xB6 => Some('∂'),
            0xC6 => Some('∅'),
            0xCE => Some('∈'),
            0xCF => Some('∉'),
            0xC7 => Some('∩'),
            0xC8 => Some('∪'),
            0xD9 => Some('∧'),
            0xDA => Some('∨'),
            0xF2 => Some('∫'),
            0xA7 => Some('♣'),
            0xA8 => Some('♦'),
            0xA9 => Some('♥'),
            0xAA => Some('♠'),
            0x2D => Some('−'),
            0x22 => Some('∀'),
            0x24 => Some('∃'),
            0x27 => Some('∋'),
            0x40 => Some('≅'),
            0x5C => Some('∴'),
            0x5E => Some('⊥'),
            0x60 => Some('‾'),
            _ => None,
        };
    }
    None
}
