//! Excel templates: cells with placeholders, row loops that move everything below them, typed values.
//!
//! A sheet is read once into a plan: its rows (cells already split into static bytes, formulas as parsed
//! references and text with placeholders), the blocks (loops and conditionals, found by the rows that hold
//! their opening and closing placeholders) and the XML around the rows. A fill first walks the blocks of
//! every sheet without writing (to know how many rows each block produces: that is what moves the rows
//! below), then writes the sheets row by row, rewriting every reference to a moved row: formulas, merged
//! cells, conditional formats, validations, hyperlinks, filters, defined names, tables, charts, drawings.

use super::data::{eval_cond, eval_expr, text_of, Found, Frame, Scope};
use super::refs::Pos;
use super::refs::{self, FSeg};
use super::syntax::{parse_tag, split_text, Cond, Expr, Path, Piece, Tag};
use super::{Action, Archive, Entry, Missing, Run, WarningKind, Zip};
use crate::error::{invalid, Error, Result};
use crate::write::DateTime;
use quick_xml::events::Event;
use quick_xml::reader::Reader;
use serde_json::Value;
use std::collections::HashMap;
use std::io::Write;
use std::rc::Rc;
use std::sync::Arc;

const NONE: u32 = u32::MAX;

#[derive(Clone, Copy)]
enum BKind {
    Loop(u32),
    If { cond: u32, neg: bool },
}

enum Node {
    Lit(String),
    Var(u32),
    Block {
        kind: BKind,
        body: Vec<Node>,
        els: Vec<Node>,
    },
}

struct XVar {
    expr: Expr,
    source: String,
    loc: Arc<str>,
}

enum CK {
    Static(Vec<u8>),
    Formula {
        segs: Vec<FSeg>,
        attrs: String,
        array_ref: Option<String>,
    },
    Text {
        nodes: Vec<Node>,
        single: Option<u32>,
        attrs: String,
        /// The properties of the run that held the placeholder (`<rPr>...</rPr>`), for rich text.
        rpr: String,
    },
}

struct CellPlan {
    col: u32,
    s: String,
    kind: CK,
}

struct RowPlan {
    r: u32,
    rest: String,
    cells: Vec<CellPlan>,
}

enum Item {
    Row(usize),
    Block(usize),
}

struct Region {
    kind: BKind,
    a: u32,
    b: u32,
    body: Vec<Item>,
}

struct Ctl {
    row: u32,
    kind: CtlKind,
    loc: String,
}

enum CtlKind {
    Open(BKind, String),
    Close(Option<String>),
}

struct SheetPlan {
    head: Vec<u8>,
    dim: Option<(usize, usize)>,
    rows: Vec<RowPlan>,
    regions: Vec<Region>,
    items: Vec<Item>,
    tail: Vec<u8>,
    min_col: u32,
    max_col: u32,
    vars: Vec<XVar>,
    conds: Vec<Cond>,
    paths: Vec<Path>,
    needs_copies: bool,
    names: Vec<String>,
}

struct Sheet {
    name: String,
    entry: usize,
    plan: Option<SheetPlan>,
}

enum XPart {
    Workbook,
    Shared,
    Sheet(usize),
    Styles,
    Table(usize),
    Chart,
    Drawing(usize),
    Comments(usize),
    Vml(usize),
    Threaded(usize),
}

/// The bytes of the shared strings part and the byte ranges of the strings that hold placeholders.
type Shared = (Vec<u8>, Vec<(usize, usize)>);
/// The strings with placeholders (by index) and the ranges they occupy.
type SharedTags = (HashMap<u32, (String, String)>, Vec<(usize, usize)>);

struct Styles {
    bytes: Vec<u8>,
    xfs: Vec<(usize, usize)>,
    date_like: Vec<bool>,
    max_fmt: u32,
    has_numfmts: bool,
}

pub(super) struct Workbook {
    sheets: Vec<Sheet>,
    parts: HashMap<usize, XPart>,
    shared: Option<Shared>,
    date1904: bool,
    wb_xml: Vec<u8>,
    styles: Option<Styles>,
    raw_xml: HashMap<usize, Vec<u8>>,
}

fn g(b: &[u8], a: usize, c: usize) -> &[u8] {
    b.get(a..c).unwrap_or_default()
}

fn u(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(NONE - 1)
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '\u{9}'
            | '\u{A}'
            | '\u{D}'
            | '\u{20}'..='\u{D7FF}'
            | '\u{E000}'..='\u{FFFD}'
            | '\u{10000}'..='\u{10FFFF}' => o.push(c),
            _ => {}
        }
    }
    o
}

use super::docx::unescape;

/// The `<is>` of an inline string, in the run formatting of the placeholder's run when there was one.
fn is_xml(rpr: &str, text: &str) -> String {
    if rpr.is_empty() {
        format!("<is><t xml:space=\"preserve\">{}</t></is>", esc_str(text))
    } else {
        format!(
            "<is><r>{rpr}<t xml:space=\"preserve\">{}</t></r></is>",
            esc_str(text)
        )
    }
}

/// Text for a string cell: escaped for XML, and the literal `_xHHHH_` (which Excel would read as a character
/// code) written the way Excel writes it, `_x005F_xHHHH_`.
fn esc_str(s: &str) -> String {
    let e = esc(s);
    if !e.contains("_x") {
        return e;
    }
    let b = e.as_bytes();
    let mut out = String::with_capacity(e.len() + 8);
    let mut i = 0;
    while i < b.len() {
        let hit = b.get(i..i + 7).is_some_and(|w| {
            w.first() == Some(&b'_')
                && w.get(1) == Some(&b'x')
                && w.get(2..6)
                    .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit))
                && w.get(6) == Some(&b'_')
        });
        if hit {
            out.push_str("_x005F_");
            i += 1;
        } else {
            let ch = e.get(i..).and_then(|t| t.chars().next()).unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// The attributes of a start tag as (name, raw value), in order.
fn attrs_of(tag: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let body = tag.trim_start_matches('<');
    let mut rest = body
        .get(body.find(|c: char| c.is_whitespace()).unwrap_or(body.len())..)
        .unwrap_or("");
    loop {
        let t = rest.trim_start();
        let Some(eq) = t.find('=') else { break };
        let key = t.get(..eq).unwrap_or("").trim();
        let after = t.get(eq + 1..).unwrap_or("").trim_start();
        let q = after.chars().next().unwrap_or('"');
        if q != '"' && q != '\'' {
            break;
        }
        let Some(close) = after.get(1..).and_then(|a| a.find(q)) else {
            break;
        };
        out.push((key, after.get(1..1 + close).unwrap_or("")));
        rest = after.get(close + 2..).unwrap_or("");
    }
    out
}

/// The tag without the attribute `name` (and its value).
fn strip_attr(tag: &str, name: &str) -> String {
    let needle = format!(" {name}=");
    let Some(i) = tag.find(&needle) else {
        return tag.to_string();
    };
    let after = tag.get(i + needle.len()..).unwrap_or("");
    let q = after.chars().next().unwrap_or('"');
    let Some(close) = after.get(1..).and_then(|a| a.find(q)) else {
        return tag.to_string();
    };
    format!(
        "{}{}",
        tag.get(..i).unwrap_or(""),
        after.get(close + 2..).unwrap_or("")
    )
}

fn set_attr(tag: &str, name: &str, value: &str) -> String {
    let needle = format!(" {name}=");
    let Some(i) = tag.find(&needle) else {
        return tag.to_string();
    };
    let after = tag.get(i + needle.len()..).unwrap_or("");
    let q = after.chars().next().unwrap_or('"');
    let Some(close) = after.get(1..).and_then(|a| a.find(q)) else {
        return tag.to_string();
    };
    format!(
        "{}{needle}\"{value}\"{}",
        tag.get(..i).unwrap_or(""),
        after.get(close + 2..).unwrap_or("")
    )
}

fn attr_val<'a>(attrs: &[(&'a str, &'a str)], name: &str) -> Option<&'a str> {
    attrs.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
}

fn is_date_format_code(code: &str) -> bool {
    let mut quoted = false;
    let mut bracket = false;
    for c in code.chars() {
        match c {
            '"' if !bracket => quoted = !quoted,
            '[' if !quoted => bracket = true,
            ']' if !quoted => bracket = false,
            'y' | 'Y' | 'd' | 'D' | 'h' | 'H' | 's' | 'S' | 'm' | 'M' if !quoted && !bracket => {
                return true
            }
            _ => {}
        }
    }
    false
}

fn builtin_date(id: u32) -> bool {
    matches!(id, 14..=22 | 27..=36 | 45..=47 | 50..=58)
}

struct SheetCompiler<'a> {
    name: &'a str,
    shared: &'a HashMap<u32, (String, String)>,
    vars: Vec<XVar>,
    conds: Vec<Cond>,
    paths: Vec<Path>,
    ctls: Vec<Ctl>,
    names: Vec<String>,
    shared_f: HashMap<String, (Vec<FSeg>, u32, u32)>,
    min_col: u32,
    max_col: u32,
}

impl SheetCompiler<'_> {
    fn loc(&self, row: u32, col: u32) -> String {
        format!("{}!{}{}", self.name, refs::col_name(col), row)
    }

    /// Parse the text of a cell into nodes; the unmatched block tags go to the sheet's list.
    fn nodes(&mut self, text: &str, row: u32, col: u32) -> Result<(Vec<Node>, Option<u32>)> {
        let loc = self.loc(row, col);
        let pieces = split_text(text).map_err(|m| invalid(format!("{loc}: {m}")))?;
        // Tags first, then match the blocks that open and close inside this cell.
        enum P<'a> {
            Lit(&'a str),
            Tag(Tag, &'a str),
        }
        let mut ps = Vec::new();
        for p in pieces {
            match p {
                Piece::Lit(l) => ps.push(P::Lit(l)),
                Piece::Tag { inner, whole } => {
                    let t =
                        parse_tag(inner).map_err(|m| invalid(format!("{whole} in {loc}: {m}")))?;
                    if matches!(t, Tag::Image(_)) {
                        return Err(invalid(format!(
                            "{whole} in {loc}: pictures work in Word templates only"
                        )));
                    }
                    ps.push(P::Tag(t, whole));
                }
            }
        }
        // Which opens are closed in this cell.
        let mut stack: Vec<usize> = Vec::new();
        let mut paired: HashMap<usize, usize> = HashMap::new();
        for (i, p) in ps.iter().enumerate() {
            if let P::Tag(t, _) = p {
                match t {
                    Tag::OpenLoop(_) | Tag::OpenIf(_) | Tag::OpenNot(_) => stack.push(i),
                    Tag::Close(name) => {
                        if let Some(&o) = stack.last() {
                            let oname = match ps.get(o) {
                                Some(P::Tag(t, _)) => t.block_name().map(str::to_string),
                                _ => None,
                            };
                            if name.is_none() || *name == oname {
                                stack.pop();
                                paired.insert(o, i);
                                paired.insert(i, o);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // Build nodes with a stack of open inline blocks.
        struct F {
            kind: BKind,
            body: Vec<Node>,
            els: Vec<Node>,
            in_else: bool,
        }
        let mut top: Vec<Node> = Vec::new();
        let mut frames: Vec<F> = Vec::new();
        let mut single: Option<u32> = None;
        let mut count_non_ws = 0;
        let mut row_ctl: Vec<CtlKind> = Vec::new();
        for (i, p) in ps.iter().enumerate() {
            let push = |frames: &mut Vec<F>, top: &mut Vec<Node>, n: Node| match frames.last_mut() {
                Some(f) => {
                    if f.in_else {
                        f.els.push(n)
                    } else {
                        f.body.push(n)
                    }
                }
                None => top.push(n),
            };
            match p {
                P::Lit(l) => {
                    if !l.trim().is_empty() {
                        count_non_ws += 1;
                    }
                    push(&mut frames, &mut top, Node::Lit((*l).to_string()));
                }
                P::Tag(t, whole) => match t {
                    Tag::Comment => {}
                    Tag::Var(e) => {
                        self.vars.push(XVar {
                            expr: e.clone(),
                            source: (*whole).to_string(),
                            loc: loc.clone().into(),
                        });
                        let vi = u(self.vars.len() - 1);
                        self.names.push(e.path.text.clone());
                        if frames.is_empty() {
                            single = Some(vi);
                        }
                        count_non_ws += 1;
                        push(&mut frames, &mut top, Node::Var(vi));
                    }
                    Tag::OpenLoop(_) | Tag::OpenIf(_) | Tag::OpenNot(_) => {
                        let (kind, name) = match t {
                            Tag::OpenLoop(p) => {
                                self.paths.push(p.clone());
                                self.names.push(p.text.clone());
                                (BKind::Loop(u(self.paths.len() - 1)), p.text.clone())
                            }
                            Tag::OpenIf(c) | Tag::OpenNot(c) => {
                                self.conds.push(c.clone());
                                self.names.push(c.path.text.clone());
                                (
                                    BKind::If {
                                        cond: u(self.conds.len() - 1),
                                        neg: matches!(t, Tag::OpenNot(_)),
                                    },
                                    c.path.text.clone(),
                                )
                            }
                            _ => continue,
                        };
                        if paired.contains_key(&i) {
                            frames.push(F {
                                kind,
                                body: Vec::new(),
                                els: Vec::new(),
                                in_else: false,
                            });
                        } else {
                            row_ctl.push(CtlKind::Open(kind, name));
                        }
                    }
                    Tag::Else => match frames.last_mut() {
                        Some(f) if !f.in_else => f.in_else = true,
                        _ => {
                            return Err(invalid(format!(
                                "{whole} in {loc}: {{{{else}}}} works inside one cell only (a block of rows has no else)"
                            )))
                        }
                    },
                    Tag::Close(name) => {
                        if paired.contains_key(&i) {
                            if let Some(f) = frames.pop() {
                                push(
                                    &mut frames,
                                    &mut top,
                                    Node::Block {
                                        kind: f.kind,
                                        body: f.body,
                                        els: f.els,
                                    },
                                );
                            }
                        } else {
                            row_ctl.push(CtlKind::Close(name.clone()));
                        }
                    }
                    Tag::Image(_) => {}
                },
            }
        }
        for k in row_ctl {
            self.ctls.push(Ctl {
                row,
                kind: k,
                loc: loc.clone(),
            });
        }
        let single = if count_non_ws == 1 && frames.is_empty() {
            single
        } else {
            None
        };
        // A cell with only row-level tags and spaces keeps no text.
        if top
            .iter()
            .all(|n| matches!(n, Node::Lit(l) if l.trim().is_empty()))
        {
            return Ok((Vec::new(), None));
        }
        Ok((top, single))
    }
}

struct CellB {
    start: usize,
    tag: String,
    row: u32,
    col: u32,
    t: String,
    f: Option<(String, String)>,
    f_open: bool,
    v: String,
    in_v: bool,
    is: String,
    in_is_t: bool,
    in_rph: bool,
    has_is: bool,
}

/// Compile a sheet. `None` when nothing in it needs the filler.
fn compile_sheet(
    src: &[u8],
    name: &str,
    shared: &HashMap<u32, (String, String)>,
    cross: bool,
) -> Result<Option<SheetPlan>> {
    let has_brace = src.contains(&b'{');
    if !has_brace && !cross && shared.is_empty() {
        return Ok(None);
    }
    let text =
        std::str::from_utf8(src).map_err(|_| invalid(format!("{name}: the sheet is not UTF-8")))?;
    let mut c = SheetCompiler {
        name,
        shared,
        vars: Vec::new(),
        conds: Vec::new(),
        paths: Vec::new(),
        ctls: Vec::new(),
        names: Vec::new(),
        shared_f: HashMap::new(),
        min_col: u32::MAX,
        max_col: 0,
    };
    let mut rd = Reader::from_reader(src);
    let mut rows: Vec<RowPlan> = Vec::new();
    let mut head_end = None;
    let mut sheet_data_end = None;
    let mut cur_row: Option<(u32, String, Vec<CellPlan>)> = None;
    let mut cell: Option<CellB> = None;
    let mut prev_row = 0u32;
    let mut prev_col = 0u32;
    let mut in_data = false;
    let mut empty_data = false;
    let mut dim: Option<(usize, usize)> = None;
    let mut needs_copies = false;
    loop {
        let before = rd.buffer_position() as usize;
        let ev = rd
            .read_event()
            .map_err(|e| invalid(format!("{name}: malformed XML ({e})")))?;
        let after = rd.buffer_position() as usize;
        let tagtext = || text.get(before..after).unwrap_or("").to_string();
        match ev {
            Event::Eof => break,
            Event::DocType(_) => return Err(invalid(format!("{name}: a DOCTYPE is not allowed"))),
            Event::Start(ref e) | Event::Empty(ref e) => {
                let empty = matches!(ev, Event::Empty(_));
                let q = e.name().into_inner();
                let local = q.rsplit(':').next().unwrap_or(q);
                match local {
                    "sheetData" if head_end.is_none() => {
                        if empty {
                            empty_data = true;
                        } else {
                            head_end = Some(after);
                            in_data = true;
                        }
                    }
                    "dimension" if !in_data && dim.is_none() => dim = Some((before, after)),
                    "row" if in_data => {
                        let tag = tagtext();
                        let attrs = attrs_of(&tag);
                        let r = attr_val(&attrs, "r")
                            .and_then(|v| v.parse::<u32>().ok())
                            .unwrap_or(prev_row.saturating_add(1));
                        if r == 0 || r > refs::MAX_ROW {
                            return Err(invalid(format!(
                                "{}: a row number outside 1 to {}",
                                c.name,
                                refs::MAX_ROW
                            )));
                        }
                        prev_row = r;
                        prev_col = 0;
                        let rest = strip_attr(&tag, "r").get(4..).unwrap_or("").to_string();
                        if empty {
                            rows.push(RowPlan {
                                r,
                                rest,
                                cells: Vec::new(),
                            });
                        } else {
                            cur_row = Some((r, rest, Vec::new()));
                        }
                    }
                    "c" if in_data && cur_row.is_some() => {
                        let tag = tagtext();
                        let attrs = attrs_of(&tag);
                        let (row, col) = match attr_val(&attrs, "r").and_then(|r| {
                            let k = r.find(|ch: char| ch.is_ascii_digit())?;
                            Some((
                                r.get(k..)?.parse::<u32>().ok()?,
                                refs::col_num(r.get(..k)?)?,
                            ))
                        }) {
                            Some(rc) => rc,
                            None => (prev_row, prev_col.saturating_add(1)),
                        };
                        if row == 0 || row > refs::MAX_ROW || col > refs::MAX_COL {
                            return Err(invalid(format!(
                                "{}: a cell outside the worksheet",
                                c.name
                            )));
                        }
                        prev_col = col;
                        c.min_col = c.min_col.min(col);
                        c.max_col = c.max_col.max(col);
                        let tval = attr_val(&attrs, "t").unwrap_or("").to_string();
                        cell = Some(CellB {
                            start: before,
                            tag,
                            row,
                            col,
                            t: tval,
                            f: None,
                            f_open: false,
                            v: String::new(),
                            in_v: false,
                            is: String::new(),
                            in_is_t: false,
                            in_rph: false,
                            has_is: false,
                        });
                        if empty {
                            finish_cell(
                                &mut c,
                                &mut cur_row,
                                cell.take(),
                                src,
                                after,
                                &mut needs_copies,
                            )?;
                        }
                    }
                    "f" if cell.is_some() => {
                        if let Some(cb) = cell.as_mut() {
                            cb.f = Some((tagtext(), String::new()));
                            cb.f_open = !empty;
                        }
                    }
                    "v" if cell.is_some() && !empty => {
                        if let Some(cb) = cell.as_mut() {
                            cb.in_v = true;
                        }
                    }
                    "is" if cell.is_some() => {
                        if let Some(cb) = cell.as_mut() {
                            cb.has_is = true;
                        }
                    }
                    "rPh" if cell.is_some() && !empty => {
                        if let Some(cb) = cell.as_mut() {
                            cb.in_rph = true;
                        }
                    }
                    "t" if cell.as_ref().is_some_and(|cb| cb.has_is) && !empty => {
                        if let Some(cb) = cell.as_mut() {
                            cb.in_is_t = !cb.in_rph;
                        }
                    }
                    "mergeCell" | "hyperlink" => needs_copies = true,
                    _ => {}
                }
            }
            Event::Text(ref t) => {
                if let Some(cb) = cell.as_mut() {
                    let s = unescape(t.as_ref());
                    if cb.f_open {
                        if let Some(f) = cb.f.as_mut() {
                            f.1.push_str(&s);
                        }
                    } else if cb.in_v {
                        cb.v.push_str(&s);
                    } else if cb.in_is_t {
                        cb.is.push_str(&s);
                    }
                }
            }
            Event::GeneralRef(ref r) => {
                if let Some(cb) = cell.as_mut() {
                    let s = unescape(&format!("&{};", r.as_ref()));
                    if cb.f_open {
                        if let Some(f) = cb.f.as_mut() {
                            f.1.push_str(&s);
                        }
                    } else if cb.in_v {
                        cb.v.push_str(&s);
                    } else if cb.in_is_t {
                        cb.is.push_str(&s);
                    }
                }
            }
            Event::End(ref e) => {
                let q = e.name().into_inner();
                let local = q.rsplit(':').next().unwrap_or(q);
                match local {
                    "f" => {
                        if let Some(cb) = cell.as_mut() {
                            cb.f_open = false;
                        }
                    }
                    "v" => {
                        if let Some(cb) = cell.as_mut() {
                            cb.in_v = false;
                        }
                    }
                    "rPh" => {
                        if let Some(cb) = cell.as_mut() {
                            cb.in_rph = false;
                        }
                    }
                    "t" => {
                        if let Some(cb) = cell.as_mut() {
                            cb.in_is_t = false;
                        }
                    }
                    "c" if cell.is_some() => finish_cell(
                        &mut c,
                        &mut cur_row,
                        cell.take(),
                        src,
                        after,
                        &mut needs_copies,
                    )?,
                    "row" if in_data => {
                        if let Some((r, rest, cells)) = cur_row.take() {
                            rows.push(RowPlan { r, rest, cells });
                        }
                    }
                    "sheetData" if in_data => {
                        in_data = false;
                        sheet_data_end = Some(before);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let _ = empty_data;
    let (Some(he), Some(se)) = (head_end, sheet_data_end) else {
        return Ok(None);
    };
    // Blocks from the row-level tags.
    let mut open: Vec<(usize, BKind, String, u32, String)> = Vec::new();
    let mut regions: Vec<(u32, u32, BKind, usize)> = Vec::new();
    let mut order = 0usize;
    for ctl in std::mem::take(&mut c.ctls) {
        match ctl.kind {
            CtlKind::Open(k, n) => {
                open.push((order, k, n, ctl.row, ctl.loc));
                order += 1;
            }
            CtlKind::Close(n) => {
                let Some((o, k, on, orow, oloc)) = open.pop() else {
                    return Err(invalid(format!(
                        "{} closes nothing: there is no open block before it",
                        ctl.loc
                    )));
                };
                if let Some(n) = n {
                    if n != on {
                        return Err(invalid(format!(
                            "{{{{/{n}}}}} at {} does not match {{{{#{on}}}}} opened at {oloc}: close the inner block first",
                            ctl.loc
                        )));
                    }
                }
                let _ = oloc;
                regions.push((orow, ctl.row, k, o));
            }
        }
    }
    if let Some((_, _, n, _, l)) = open.last() {
        return Err(invalid(format!("the block {n} opened at {l} is never closed (add {{{{/{n}}}}} in a cell of the last row it should repeat)")));
    }
    regions.sort_by_key(|r| (r.0, r.3));
    let mut plan_regions: Vec<Region> = regions
        .iter()
        .map(|(a, b, k, _)| Region {
            kind: *k,
            a: *a,
            b: *b,
            body: Vec::new(),
        })
        .collect();
    // Build the tree of items.
    let mut top: Vec<Item> = Vec::new();
    let mut stack: Vec<(usize, Vec<Item>)> = Vec::new();
    let mut next_region = 0usize;
    for (i, row) in rows.iter().enumerate() {
        while let Some(rg) = plan_regions.get(next_region) {
            if rg.a <= row.r {
                stack.push((next_region, Vec::new()));
                next_region += 1;
            } else {
                break;
            }
        }
        match stack.last_mut() {
            Some((_, v)) => v.push(Item::Row(i)),
            None => top.push(Item::Row(i)),
        }
        while let Some(&(ri, _)) = stack.last() {
            let b = plan_regions.get(ri).map_or(0, |r| r.b);
            if b <= row.r {
                let Some((ri, body)) = stack.pop() else { break };
                if let Some(rg) = plan_regions.get_mut(ri) {
                    rg.body = body;
                }
                match stack.last_mut() {
                    Some((_, v)) => v.push(Item::Block(ri)),
                    None => top.push(Item::Block(ri)),
                }
            } else {
                break;
            }
        }
    }
    if !stack.is_empty() {
        return Err(invalid(format!(
            "{name}: a block ends below the last row of the sheet"
        )));
    }
    let has_work = !c.vars.is_empty()
        || !plan_regions.is_empty()
        || cross
        || rows
            .iter()
            .any(|r| r.cells.iter().any(|c| matches!(c.kind, CK::Formula { .. })));
    if !has_work {
        return Ok(None);
    }
    Ok(Some(SheetPlan {
        head: g(src, 0, he).to_vec(),
        dim,
        rows,
        regions: plan_regions,
        items: top,
        tail: g(src, src.len().min(se + "</sheetData>".len()), src.len()).to_vec(),
        min_col: if c.min_col == u32::MAX { 1 } else { c.min_col },
        max_col: c.max_col.max(1),
        vars: c.vars,
        conds: c.conds,
        paths: c.paths,
        needs_copies,
        names: c.names,
    }))
}

fn finish_cell(
    c: &mut SheetCompiler,
    cur_row: &mut Option<(u32, String, Vec<CellPlan>)>,
    cell: Option<CellB>,
    src: &[u8],
    after: usize,
    _needs: &mut bool,
) -> Result<()> {
    let Some(cb) = cell else { return Ok(()) };
    let Some((_, _, cells)) = cur_row.as_mut() else {
        return Ok(());
    };
    let loc = c.loc(cb.row, cb.col);
    let attrs = attrs_of(&cb.tag);
    let s = attr_val(&attrs, "s")
        .map(|s| format!(" s=\"{s}\""))
        .unwrap_or_default();
    let other_attrs: String = attrs
        .iter()
        .filter(|(k, _)| !matches!(*k, "r" | "t" | "s" | "ph"))
        .map(|(k, v)| format!(" {k}=\"{v}\""))
        .collect();
    let kind = if let Some((ftag, ftext)) = cb.f {
        if ftext.contains("{{") {
            return Err(invalid(format!(
                "{loc}: a formula cannot contain a placeholder (formulas are never built from data)"
            )));
        }
        let fa = attrs_of(&ftag);
        let ft = attr_val(&fa, "t").unwrap_or("");
        let si = attr_val(&fa, "si").unwrap_or("").to_string();
        let segs = match (ft, ftext.is_empty()) {
            ("shared", false) => {
                let segs = refs::parse_formula(&ftext);
                c.shared_f.insert(si, (segs.clone(), cb.row, cb.col));
                Some(segs)
            }
            ("shared", true) => c.shared_f.get(&si).map(|(m, mr, mc)| {
                refs::shift(
                    m,
                    i64::from(cb.row) - i64::from(*mr),
                    i64::from(cb.col) - i64::from(*mc),
                )
            }),
            ("dataTable", _) => None,
            _ => Some(refs::parse_formula(&ftext)),
        };
        match segs {
            Some(segs) => {
                let extra: String = fa
                    .iter()
                    .filter(|(k, _)| !matches!(*k, "t" | "si" | "ref"))
                    .map(|(k, v)| format!(" {k}=\"{v}\""))
                    .collect();
                let array_ref = if ft == "array" {
                    attr_val(&fa, "ref").map(str::to_string)
                } else {
                    None
                };
                let attrs = if ft == "array" {
                    format!(" t=\"array\"{extra}")
                } else {
                    extra
                };
                CK::Formula {
                    segs,
                    attrs,
                    array_ref,
                }
            }
            None => CK::Static(static_rest(src, cb.start, after)),
        }
    } else {
        let (text, rpr): (Option<String>, String) = match cb.t.as_str() {
            "s" => match cb
                .v
                .trim()
                .parse::<u32>()
                .ok()
                .and_then(|i| c.shared.get(&i).cloned())
            {
                Some((t, r)) => (Some(t), r),
                None => (None, String::new()),
            },
            "inlineStr" => (Some(cb.is.clone()), String::new()),
            _ => (None, String::new()),
        };
        match text {
            Some(t) if t.contains("{{") => {
                let (nodes, single) = c.nodes(&t, cb.row, cb.col)?;
                CK::Text {
                    nodes,
                    single,
                    attrs: other_attrs,
                    rpr,
                }
            }
            _ => CK::Static(static_rest(src, cb.start, after)),
        }
    };
    cells.push(CellPlan {
        col: cb.col,
        s,
        kind,
    });
    Ok(())
}

/// The bytes of a cell after `<c` with its `r` attribute removed.
fn static_rest(src: &[u8], start: usize, end: usize) -> Vec<u8> {
    let cell = String::from_utf8_lossy(g(src, start, end)).into_owned();
    // Only the start tag has the attribute.
    let tag_end = cell.find('>').map_or(cell.len(), |i| i + 1);
    let (tag, body) = cell.split_at(tag_end);
    let stripped = strip_attr(tag, "r");
    let mut out = stripped.get(2..).unwrap_or("").as_bytes().to_vec();
    out.extend_from_slice(body.as_bytes());
    out
}

// ------------------------------------------------------------------------------------------ layout and rows

/// What one block (a loop or a conditional) made of its template rows: where its output starts, how many rows
/// it has, and the blocks inside it (as laid out by its first copy).
#[derive(Clone, Debug)]
struct RegOut {
    a: u32,
    b: u32,
    start: u32,
    p: u32,
    looped: bool,
    kids: Vec<RegOut>,
}

/// Where the template row `r` goes, given the blocks at one level and the shift that applies before them.
/// `None` when the row is gone (a conditional that was false) and `pos` is a single cell.
fn map_in(regs: &[RegOut], base: i64, r: u32, pos: Pos) -> Option<i64> {
    let mut shift = base;
    for g in regs {
        if r > g.b {
            shift += i64::from(g.p) - i64::from(g.b - g.a + 1);
        } else if r >= g.a {
            if g.p == 0 {
                return match pos {
                    Pos::Single => None,
                    Pos::Start => Some(i64::from(g.start)),
                    Pos::End => Some(i64::from(g.start) - 1),
                };
            }
            return match pos {
                Pos::Start if g.looped => Some(i64::from(g.start)),
                Pos::End if g.looped => Some(i64::from(g.start) + i64::from(g.p) - 1),
                _ => map_in(&g.kids, i64::from(g.start) - i64::from(g.a), r, pos),
            };
        } else {
            break;
        }
    }
    Some(i64::from(r) + shift)
}

#[derive(Default)]
struct RowMap {
    regs: Vec<RegOut>,
}

impl RowMap {
    /// The row a range's first (`end` false) or last row moves to, never dropped (for anchors and breaks).
    fn map(&self, r: u32, end: bool) -> u32 {
        let v = map_in(&self.regs, 0, r, if end { Pos::End } else { Pos::Start })
            .unwrap_or_else(|| i64::from(r));
        v.clamp(1, i64::from(refs::MAX_ROW)) as u32
    }
    /// A range as (first, last) rows after the move, `None` when nothing of it is left.
    fn range(&self, r1: u32, r2: u32) -> Option<(u32, u32)> {
        let a = map_in(&self.regs, 0, r1, Pos::Start)?;
        let b = map_in(&self.regs, 0, r2, Pos::End)?;
        (a >= 1 && a <= b).then(|| {
            (
                a.min(i64::from(refs::MAX_ROW)) as u32,
                b.clamp(1, i64::from(refs::MAX_ROW)) as u32,
            )
        })
    }
    /// A single cell's row: the first copy when it is in a repeated block, `None` when its rows are gone.
    fn cell(&self, r: u32) -> Option<u32> {
        let v = map_in(&self.regs, 0, r, Pos::Single)?;
        (v >= 1).then(|| v.min(i64::from(refs::MAX_ROW)) as u32)
    }
    fn is_empty(&self) -> bool {
        self.regs.is_empty()
    }
}

/// One copy of a loop body being written: the rows it covers in the template, where it starts (`shift`), how
/// far it is from the first copy (`delta`, for relative references) and the blocks inside it.
#[derive(Clone)]
struct RFrame {
    a: u32,
    b: u32,
    shift: i64,
    delta: i64,
    kids: Rc<Vec<RegOut>>,
}

/// The row a reference in a formula points to after the fill. Inside a repeated block a reference to a row
/// of the same block goes to the same copy (relative) or the first copy (absolute); any other relative row
/// moves down with the copy, as Excel does when a formula is filled down; absolute rows stay where they are.
fn map_row(
    maps: &HashMap<String, RowMap>,
    frames: &[RFrame],
    cur: &str,
    sheet: &str,
    r: u32,
    pos: Pos,
    abs: bool,
) -> Option<i64> {
    let mut acc = 0i64;
    if sheet.eq_ignore_ascii_case(cur) {
        for f in frames.iter().rev() {
            if r >= f.a && r <= f.b {
                let v = map_in(&f.kids, f.shift, r, pos)?;
                return Some(if abs { v - f.delta } else { v } + acc);
            }
            if !abs {
                acc += f.delta;
            }
        }
    } else if !abs {
        acc = frames.iter().map(|f| f.delta).sum();
    }
    let base = match maps.get(&sheet.to_lowercase()) {
        Some(m) => map_in(&m.regs, 0, r, pos)?,
        None => i64::from(r),
    };
    Some(base + acc)
}

trait Sink {
    #[allow(clippy::too_many_arguments)]
    fn row(
        &mut self,
        plan: &SheetPlan,
        idx: usize,
        out: u32,
        blank: bool,
        scope: &mut Scope,
        run: &mut Run<'_>,
        frames: &[RFrame],
    ) -> Result<()>;
}

struct Layout;

impl Sink for Layout {
    fn row(
        &mut self,
        _: &SheetPlan,
        _: usize,
        _: u32,
        _: bool,
        _: &mut Scope,
        _: &mut Run<'_>,
        _: &[RFrame],
    ) -> Result<()> {
        Ok(())
    }
}

struct Walker<'a, 'v, 'o, S: Sink> {
    plan: &'a SheetPlan,
    scope: &'a mut Scope<'v>,
    run: &'a mut Run<'o>,
    sink: &'a mut S,
    frames: Vec<RFrame>,
    regs: Vec<RegOut>,
    /// Measure the blocks inside each copy before writing it (the write pass of a sheet).
    want_inner: bool,
    layout: bool,
    sheet: &'a str,
}

fn items_of<'v>(found: Found<'v>) -> Option<(&'v [Value], Option<&'v Value>)> {
    match found {
        Found::Ref(Value::Array(a)) => Some((a.as_slice(), None)),
        Found::Ref(Value::Null | Value::Bool(false)) => None,
        Found::Ref(Value::String(s)) if s.is_empty() => None,
        Found::Ref(Value::Number(n)) if n.as_f64() == Some(0.0) => None,
        Found::Ref(Value::Object(o)) if o.is_empty() => None,
        Found::Ref(v) => Some((&[], Some(v))),
        _ => None,
    }
}

impl<'v, S: Sink> Walker<'_, 'v, '_, S> {
    fn blank(&mut self, items: &[Item], shift: i64) -> Result<()> {
        for it in items {
            match it {
                Item::Row(i) => {
                    let r = self.plan.rows.get(*i).map_or(1, |r| r.r);
                    self.sink.row(
                        self.plan,
                        *i,
                        (i64::from(r) + shift) as u32,
                        true,
                        self.scope,
                        self.run,
                        &self.frames,
                    )?;
                }
                Item::Block(ri) => {
                    if let Some(rg) = self.plan.regions.get(*ri) {
                        self.blank(&rg.body, shift)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// The blocks a copy of a loop body makes, laid out without writing anything.
    fn measure(&mut self, body: &[Item], s: i64) -> Result<Vec<RegOut>> {
        let mut sink = Layout;
        let mut w = Walker {
            plan: self.plan,
            scope: &mut *self.scope,
            run: &mut *self.run,
            sink: &mut sink,
            frames: Vec::new(),
            regs: Vec::new(),
            want_inner: false,
            layout: false,
            sheet: self.sheet,
        };
        w.walk(body, s)?;
        Ok(w.regs)
    }

    /// Walk a block's body; the blocks inside it are returned.
    fn body(&mut self, items: &[Item], shift: i64) -> Result<(i64, Vec<RegOut>)> {
        let saved = std::mem::take(&mut self.regs);
        let r = self.walk(items, shift);
        let got = std::mem::replace(&mut self.regs, saved);
        Ok((r?, got))
    }

    fn walk(&mut self, items: &[Item], mut shift: i64) -> Result<i64> {
        for it in items {
            self.run.tick()?;
            match it {
                Item::Row(i) => {
                    let r = self.plan.rows.get(*i).map_or(1, |r| r.r);
                    let out = (i64::from(r) + shift).clamp(1, i64::from(refs::MAX_ROW)) as u32;
                    self.sink.row(
                        self.plan,
                        *i,
                        out,
                        false,
                        self.scope,
                        self.run,
                        &self.frames,
                    )?;
                }
                Item::Block(ri) => {
                    let Some(rg) = self.plan.regions.get(*ri) else {
                        continue;
                    };
                    let len = i64::from(rg.b - rg.a + 1);
                    let entry = shift;
                    let mut kids: Vec<RegOut> = Vec::new();
                    let mut looped = false;
                    match rg.kind {
                        BKind::If { cond, neg } => {
                            let c = self.plan.conds.get(cond as usize);
                            let val = c.and_then(|c| eval_cond(self.scope, c));
                            let yes = match (val, c) {
                                (Some(v), _) => v != neg,
                                (None, Some(c)) => {
                                    if self.layout && self.run.opts.missing == Missing::Error {
                                        self.run.problems.missing(
                                            &format!(
                                                "{{{{{}{}}}}}",
                                                if neg { '^' } else { '?' },
                                                c.path.text
                                            ),
                                            &format!("{}, row {}", self.sheet, rg.a),
                                        );
                                    }
                                    neg
                                }
                                _ => false,
                            };
                            if yes {
                                let (s2, k) = self.body(&rg.body, shift)?;
                                shift = s2;
                                kids = k;
                            } else {
                                shift -= len;
                            }
                        }
                        BKind::Loop(pi) => {
                            looped = true;
                            let Some(p) = self.plan.paths.get(pi as usize) else {
                                continue;
                            };
                            let found = self.scope.lookup(p);
                            if matches!(found, Found::Missing)
                                && self.layout
                                && self.run.opts.missing == Missing::Error
                            {
                                self.run.problems.missing(
                                    &format!("{{{{#{}}}}}", p.text),
                                    &format!("{}, row {}", self.sheet, rg.a),
                                );
                            }
                            let (slice, one) = items_of(found).unwrap_or((&[], None));
                            let n = if one.is_some() { 1 } else { slice.len() };
                            if n == 0 {
                                self.blank(&rg.body, shift)?;
                            } else {
                                let flat = rg.body.iter().all(|x| matches!(x, Item::Row(_)));
                                if self.layout && flat {
                                    self.run.iterations += n as u64;
                                    if self.run.iterations > self.run.opts.max_iterations {
                                        return Err(Error::TooLarge(format!(
                                            "The template repeats more than {} times in all (FillOptions::max_iterations)",
                                            self.run.opts.max_iterations
                                        )));
                                    }
                                    shift += len * n as i64 - len;
                                } else {
                                    let mut s = shift;
                                    for i in 0..n {
                                        let item: &'v Value = match one {
                                            Some(v) => v,
                                            None => match slice.get(i) {
                                                Some(v) => v,
                                                None => break,
                                            },
                                        };
                                        if self.layout {
                                            self.run.count_iteration()?;
                                        }
                                        self.scope.frames.push(Frame {
                                            item,
                                            index: i,
                                            len: n,
                                        });
                                        let inner = if self.want_inner && !flat {
                                            self.measure(&rg.body, s)
                                        } else {
                                            Ok(Vec::new())
                                        };
                                        let inner = match inner {
                                            Ok(v) => v,
                                            Err(e) => {
                                                self.scope.frames.pop();
                                                return Err(e);
                                            }
                                        };
                                        self.frames.push(RFrame {
                                            a: rg.a,
                                            b: rg.b,
                                            shift: s,
                                            delta: s - shift,
                                            kids: Rc::new(inner),
                                        });
                                        let after = self.body(&rg.body, s);
                                        self.frames.pop();
                                        self.scope.frames.pop();
                                        let (after, got) = after?;
                                        if i == 0 {
                                            kids = got;
                                        }
                                        s = s + len + (after - s);
                                    }
                                    shift = s - len;
                                }
                            }
                        }
                    }
                    let mut p = len + (shift - entry);
                    if looped {
                        p = p.max(0);
                    }
                    self.regs.push(RegOut {
                        a: rg.a,
                        b: rg.b,
                        start: (i64::from(rg.a) + entry).max(0) as u32,
                        p: p.max(0) as u32,
                        looped,
                        kids,
                    });
                }
            }
        }
        Ok(shift)
    }
}

/// The output state of one sheet's rows.
struct Rows<'s, 'm, W: Write> {
    out: &'s mut Zip<W>,
    buf: Vec<u8>,
    sheet: &'s str,
    maps: &'m HashMap<String, RowMap>,
    date1904: bool,
    styles: &'s Styles,
    new_styles: &'s mut StyleState,
    copies: HashMap<u32, Vec<u32>>,
    caps: Vec<CapSpec>,
    captured: HashMap<(u32, u32), String>,
}

#[derive(Default)]
struct StyleState {
    map: HashMap<(u32, u8), u32>,
    list: Vec<(u32, u8)>,
}

impl<W: Write> Rows<'_, '_, W> {
    fn style_for(&mut self, s: u32, kind: u8) -> u32 {
        if let Some(i) = self.new_styles.map.get(&(s, kind)) {
            return *i;
        }
        let idx = u(self.styles.xfs.len() + self.new_styles.list.len());
        self.new_styles.map.insert((s, kind), idx);
        self.new_styles.list.push((s, kind));
        idx
    }

    /// The text of a table header cell, made unique among the table's columns and never empty; other cells
    /// pass through untouched (`None`).
    fn header_name(&mut self, out: u32, col: u32, text: &str) -> Option<String> {
        if self.caps.is_empty() {
            return None;
        }
        let spec = self
            .caps
            .iter_mut()
            .find(|c| c.row == out && col >= c.c1 && col <= c.c2)?;
        let base = if text.is_empty() {
            format!("Column{}", col - spec.c1 + 1)
        } else {
            text.to_string()
        };
        let mut name = base.clone();
        let mut n = 2;
        while !spec.seen.insert(name.to_lowercase()) {
            name = format!("{base}{n}");
            n += 1;
        }
        self.captured.insert((out, col), name.clone());
        Some(name)
    }

    fn is_date_style(&self, s: u32) -> bool {
        self.styles
            .date_like
            .get(s as usize)
            .copied()
            .unwrap_or(false)
    }
}

/// Text of an expression for a cell, `None` for missing.
fn var_text(
    spec: &XVar,
    scope: &Scope,
    run: &mut Run<'_>,
) -> Option<std::result::Result<String, ()>> {
    match eval_expr(scope, &spec.expr) {
        Ok(None) => None,
        Ok(Some(v)) => match text_of(&v) {
            Ok(t) => {
                if t.chars().count() > run.opts.max_value_chars.min(32_767) {
                    run.problems.other(format!(
                        "{} ({}): the text is longer than a cell can hold",
                        spec.source, spec.loc
                    ));
                    return Some(Err(()));
                }
                Some(Ok(t.into_owned()))
            }
            Err(m) => {
                run.problems
                    .other(format!("{} ({}) {m}", spec.source, spec.loc));
                Some(Err(()))
            }
        },
        Err(m) => {
            run.problems
                .other(format!("{} ({}): {m}", spec.source, spec.loc));
            Some(Err(()))
        }
    }
}

/// A cell of the template, named only when an error needs it.
struct CellLoc<'a> {
    sheet: &'a str,
    col: u32,
    row: u32,
}

impl CellLoc<'_> {
    fn text(&self) -> String {
        format!("{}!{}{}", self.sheet, refs::col_name(self.col), self.row)
    }
}

fn interp<'v>(
    nodes: &[Node],
    plan: &SheetPlan,
    scope: &mut Scope<'v>,
    run: &mut Run<'_>,
    out: &mut String,
    loc: &CellLoc<'_>,
) -> Result<()> {
    for n in nodes {
        match n {
            Node::Lit(l) => out.push_str(l),
            Node::Var(v) => {
                let Some(spec) = plan.vars.get(*v as usize) else {
                    continue;
                };
                match var_text(spec, scope, run) {
                    Some(Ok(t)) => out.push_str(&t),
                    Some(Err(())) => {}
                    None => match run.opts.missing {
                        Missing::Leave => out.push_str(&spec.source),
                        Missing::Empty => {}
                        Missing::Error => run.problems.missing(&spec.source, &spec.loc),
                    },
                }
            }
            Node::Block { kind, body, els } => match *kind {
                BKind::If { cond, neg } => {
                    let c = plan.conds.get(cond as usize);
                    let val = c.and_then(|c| eval_cond(scope, c));
                    let yes = match (val, c) {
                        (Some(v), _) => v != neg,
                        (None, Some(c)) => {
                            if run.opts.missing == Missing::Error {
                                run.problems
                                    .missing(&format!("{{{{?{}}}}}", c.path.text), &loc.text());
                            }
                            neg
                        }
                        _ => false,
                    };
                    interp(if yes { body } else { els }, plan, scope, run, out, loc)?;
                }
                BKind::Loop(pi) => {
                    let Some(p) = plan.paths.get(pi as usize) else {
                        continue;
                    };
                    let found = scope.lookup(p);
                    if matches!(found, Found::Missing) && run.opts.missing == Missing::Error {
                        run.problems
                            .missing(&format!("{{{{#{}}}}}", p.text), &loc.text());
                    }
                    let (slice, one) = items_of(found).unwrap_or((&[], None));
                    let n = if one.is_some() { 1 } else { slice.len() };
                    if n == 0 {
                        interp(els, plan, scope, run, out, loc)?;
                    }
                    for i in 0..n {
                        let Some(item) = one.or_else(|| slice.get(i)) else {
                            break;
                        };
                        run.count_iteration()?;
                        // The frame borrows data that outlives the call; re-borrow through a raw lookup.
                        scope.frames.push(Frame {
                            item,
                            index: i,
                            len: n,
                        });
                        let r = interp(body, plan, scope, run, out, loc);
                        scope.frames.pop();
                        r?;
                    }
                }
            },
        }
    }
    Ok(())
}

impl<W: Write> Sink for Rows<'_, '_, W> {
    fn row(
        &mut self,
        plan: &SheetPlan,
        idx: usize,
        out: u32,
        blank: bool,
        scope: &mut Scope,
        run: &mut Run<'_>,
        frames: &[RFrame],
    ) -> Result<()> {
        let Some(row) = plan.rows.get(idx) else {
            return Ok(());
        };
        if !frames.is_empty() && plan.needs_copies {
            self.copies.entry(row.r).or_default().push(out);
        }
        if self.buf.len() > 256 * 1024 {
            self.out
                .write_all(&self.buf)
                .map_err(|e| super::io_err(&e))?;
            self.buf.clear();
        }
        let b = &mut self.buf;
        b.extend_from_slice(format!("<row r=\"{out}\"").as_bytes());
        b.extend_from_slice(row.rest.as_bytes());
        if row.rest.ends_with("/>") {
            return Ok(());
        }
        for cell in &row.cells {
            let cref = format!("{}{}", refs::col_name(cell.col), out);
            if blank {
                let b = &mut self.buf;
                b.extend_from_slice(format!("<c r=\"{cref}\"{}/>", cell.s).as_bytes());
                continue;
            }
            match &cell.kind {
                CK::Static(rest) => {
                    let b = &mut self.buf;
                    b.extend_from_slice(b"<c r=\"");
                    b.extend_from_slice(cref.as_bytes());
                    b.push(b'"');
                    b.extend_from_slice(rest);
                }
                CK::Formula {
                    segs,
                    attrs,
                    array_ref,
                } => {
                    let maps = self.maps;
                    let cur = self.sheet;
                    let text = refs::render(segs, cur, &mut |sh, r, p, abs| {
                        map_row(maps, frames, cur, sh, r, p, abs)
                    });
                    let aref = array_ref.as_ref().map(|a| {
                        a.split_whitespace()
                            .filter_map(|tok| {
                                let (r1, r2, c1, c2) = refs::parse_range(tok)?;
                                let x = map_row(maps, frames, cur, cur, r1, Pos::Start, false)?;
                                let y = map_row(maps, frames, cur, cur, r2, Pos::End, false)?;
                                (x >= 1 && x <= y)
                                    .then(|| refs::range_text(x as u32, y as u32, c1, c2))
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                    });
                    let extra = match aref {
                        Some(a) => format!("{attrs} ref=\"{a}\""),
                        None => attrs.clone(),
                    };
                    let b = &mut self.buf;
                    b.extend_from_slice(
                        format!("<c r=\"{cref}\"{}><f{extra}>{}</f></c>", cell.s, esc(&text))
                            .as_bytes(),
                    );
                }
                CK::Text {
                    nodes,
                    single,
                    attrs,
                    rpr,
                } => {
                    let mut s_attr = cell.s.clone();
                    let mut t_attr = String::new();
                    let mut inner: String;
                    let single_var = single.and_then(|v| plan.vars.get(v as usize));
                    let typed = match single_var {
                        Some(spec) => eval_expr(scope, &spec.expr)
                            .map(|o| o.map(|v| (v, spec.expr.filters.is_empty()))),
                        None => Ok(None),
                    };
                    match (single_var, typed) {
                        (Some(spec), Err(m)) => {
                            run.problems
                                .other(format!("{} ({}): {m}", spec.source, spec.loc));
                            inner = String::new();
                        }
                        (Some(spec), Ok(None)) => {
                            match run.opts.missing {
                                Missing::Error => run.problems.missing(&spec.source, &spec.loc),
                                Missing::Leave => {
                                    t_attr = " t=\"inlineStr\"".into();
                                    inner = is_xml(rpr, &spec.source);
                                    let b = &mut self.buf;
                                    b.extend_from_slice(
                                        format!(
                                            "<c r=\"{cref}\"{s_attr}{attrs}{t_attr}>{inner}</c>"
                                        )
                                        .as_bytes(),
                                    );
                                    continue;
                                }
                                Missing::Empty => {}
                            }
                            inner = String::new();
                        }
                        (Some(spec), Ok(Some((v, plain)))) => {
                            let mut text_result: Option<String> = None;
                            let mut num: Option<String> = None;
                            let mut bool_v: Option<bool> = None;
                            match &*v {
                                Value::Null => {}
                                Value::Bool(bv) => bool_v = Some(*bv),
                                Value::Number(n) => {
                                    let t = n.to_string();
                                    let big = (n.is_i64() || n.is_u64())
                                        && t.trim_start_matches('-').len() > 15;
                                    if big {
                                        text_result = Some(t);
                                    } else {
                                        num = Some(t);
                                    }
                                }
                                Value::String(st) => {
                                    if st.chars().count() > 32_767 {
                                        run.problems.other(format!(
                                            "{} ({}): the text is longer than a cell can hold",
                                            spec.source, spec.loc
                                        ));
                                    } else if let Some((serial, has_time)) =
                                        plain.then(|| iso_date(st, self.date1904)).flatten()
                                    {
                                        let s_idx: u32 = attr_s(&cell.s);
                                        let ns = if self.is_date_style(s_idx) {
                                            s_idx
                                        } else {
                                            self.style_for(s_idx, u8::from(has_time))
                                        };
                                        s_attr = format!(" s=\"{ns}\"");
                                        num = Some(fmt_serial(serial));
                                    } else {
                                        text_result = Some(st.clone());
                                    }
                                }
                                other => {
                                    let m = text_of(other).err().unwrap_or("is not a single value");
                                    run.problems
                                        .other(format!("{} ({}) {m}", spec.source, spec.loc));
                                }
                            }
                            if let Some(t) = text_result.take() {
                                text_result =
                                    Some(self.header_name(out, cell.col, &t).unwrap_or(t));
                            }
                            inner = if let Some(n) = num {
                                format!("<v>{n}</v>")
                            } else if let Some(bv) = bool_v {
                                t_attr = " t=\"b\"".into();
                                format!("<v>{}</v>", u8::from(bv))
                            } else if let Some(t) = text_result {
                                // Text, whatever it starts with: a value that begins with `=` is never a formula.
                                t_attr = " t=\"inlineStr\"".into();
                                is_xml(rpr, &t)
                            } else {
                                String::new()
                            };
                        }
                        (None, _) => {
                            let mut s = String::new();
                            let tloc = CellLoc {
                                sheet: self.sheet,
                                col: cell.col,
                                row: row.r,
                            };
                            interp(nodes, plan, scope, run, &mut s, &tloc)?;
                            if s.chars().count() > 32_767 {
                                run.problems.other(format!(
                                    "{}: the text is longer than a cell can hold",
                                    tloc.text()
                                ));
                                s.clear();
                            }
                            if let Some(h) = self.header_name(out, cell.col, &s) {
                                s = h;
                            }
                            if s.is_empty() {
                                inner = String::new();
                            } else {
                                t_attr = " t=\"inlineStr\"".into();
                                inner = is_xml(rpr, &s);
                            }
                        }
                    }
                    if inner.is_empty() && t_attr.is_empty() {
                        if let Some(h) = self.header_name(out, cell.col, "") {
                            t_attr = " t=\"inlineStr\"".into();
                            inner = is_xml(rpr, &h);
                        }
                    }
                    let b = &mut self.buf;
                    if inner.is_empty() {
                        b.extend_from_slice(format!("<c r=\"{cref}\"{s_attr}{attrs}/>").as_bytes());
                    } else {
                        b.extend_from_slice(
                            format!("<c r=\"{cref}\"{s_attr}{attrs}{t_attr}>{inner}</c>")
                                .as_bytes(),
                        );
                    }
                }
            }
        }
        self.buf.extend_from_slice(b"</row>");
        Ok(())
    }
}

fn attr_s(s: &str) -> u32 {
    s.split('"')
        .nth(1)
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn fmt_serial(x: f64) -> String {
    let mut s = format!("{x:.10}");
    while s.contains('.') && (s.ends_with('0') || s.ends_with('.')) {
        s.pop();
    }
    s
}

/// An ISO date or date and time as an Excel serial, and whether it has a time. Dates before 1900 stay text.
fn iso_date(s: &str, date1904: bool) -> Option<(f64, bool)> {
    let b = s.as_bytes();
    if !(b.len() == 10 || (b.len() >= 16 && b.len() <= 29))
        || b.get(4) != Some(&b'-')
        || b.get(7) != Some(&b'-')
    {
        return None;
    }
    let d = DateTime::parse(s).ok()?;
    Some((d.to_serial(date1904).ok()?, !d.is_date_only()))
}

/// A list of ranges (`A1:B2 C3`) with the rows moved. A range with nothing left of it (every row of it was in
/// a conditional that was false) is dropped, so the result may be empty.
fn remap_ranges(list: &str, map: Option<&RowMap>) -> String {
    let Some(map) = map else {
        return list.to_string();
    };
    list.split_whitespace()
        .filter_map(|tok| match refs::parse_range(tok) {
            Some((r1, r2, c1, c2)) => {
                let (a, b) = map.range(r1, r2)?;
                Some(refs::range_text(a, b, c1, c2))
            }
            None => Some(tok.to_string()),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// ------------------------------------------------------------------------------------------ the rest of the sheet

/// Rewrite the parts of a sheet after its rows: merged cells, formats, validations, links, filters, breaks.
fn remap_tail(
    tail: &[u8],
    cur: &str,
    maps: &HashMap<String, RowMap>,
    copies: &HashMap<u32, Vec<u32>>,
) -> Result<Vec<u8>> {
    let map = maps.get(&cur.to_lowercase());
    // The tail is the end of the worksheet element: give it its start tag back so it is well formed.
    let text = format!("<worksheet>{}", String::from_utf8_lossy(tail));
    let mut rd = Reader::from_reader(text.as_bytes());
    let _ = rd.read_event();
    let mut out = String::with_capacity(text.len() + 64);
    let mut merge: Option<(String, Vec<String>)> = None;
    let mut links: Option<(String, Vec<String>)> = None;
    let mut in_formula = false;
    // Extension lists (x14): ranges in `xm:sqref`, formulas in `xm:f`, and the elements that go when the
    // rows they cover are gone, with where they start in the output and how deep they are.
    let mut depth = 0usize;
    let mut anc: Vec<(String, usize, usize)> = Vec::new();
    let mut in_xm_sqref = false;
    // An element whose ranges are all gone is dropped with what is inside it: (name, open elements).
    let mut skip: Option<(String, usize)> = None;
    let replicate = |range: &str| -> Vec<String> {
        let Some((r1, r2, c1, c2)) = refs::parse_range(range) else {
            return vec![range.to_string()];
        };
        if let Some(m) = map {
            if let Some(g) = m.regs.iter().find(|g| r1 >= g.a && r2 <= g.b) {
                let firsts = copies.get(&r1);
                let lasts = copies.get(&r2);
                if let Some(f) = firsts {
                    return f
                        .iter()
                        .enumerate()
                        .map(|(i, a)| {
                            let b = lasts
                                .and_then(|l| l.get(i))
                                .copied()
                                .unwrap_or(a + (r2 - r1));
                            refs::range_text(*a, b, c1, c2)
                        })
                        .collect();
                }
                let _ = g;
            }
            return match m.range(r1, r2) {
                Some((a, b)) => vec![refs::range_text(a, b, c1, c2)],
                None => Vec::new(),
            };
        }
        vec![range.to_string()]
    };
    loop {
        let before = rd.buffer_position() as usize;
        let ev = rd
            .read_event()
            .map_err(|e| invalid(format!("{cur}: malformed XML ({e})")))?;
        let after = rd.buffer_position() as usize;
        let raw = text.get(before..after).unwrap_or("");
        if let Some((name, depth)) = skip.as_mut() {
            match ev {
                Event::Start(_) => *depth += 1,
                Event::End(ref e) => {
                    let q = e.name().into_inner();
                    if *depth <= 1 && q.rsplit(':').next().unwrap_or(q) == name.as_str() {
                        skip = None;
                    } else {
                        *depth = depth.saturating_sub(1);
                    }
                }
                Event::Eof => break,
                _ => {}
            }
            continue;
        }
        match ev {
            Event::Eof => break,
            Event::Start(ref e) | Event::Empty(ref e) => {
                let empty = matches!(ev, Event::Empty(_));
                let q = e.name().into_inner();
                let local = q.rsplit(':').next().unwrap_or(q);
                match local {
                    "mergeCells" if !empty => {
                        merge = Some((raw.to_string(), Vec::new()));
                        continue;
                    }
                    "hyperlinks" if !empty => {
                        links = Some((raw.to_string(), Vec::new()));
                        continue;
                    }
                    "mergeCell" if merge.is_some() => {
                        if let (Some(m), Some(r)) =
                            (merge.as_mut(), attr_val(&attrs_of(raw), "ref"))
                        {
                            m.1.push(r.to_string());
                        }
                        continue;
                    }
                    "hyperlink" if links.is_some() => {
                        if let Some(l) = links.as_mut() {
                            l.1.push(raw.to_string());
                        }
                        continue;
                    }
                    "formula" | "formula1" | "formula2" if !empty => in_formula = true,
                    "f" if !empty && q.starts_with("xm:") => in_formula = true,
                    "sqref" if !empty && q.starts_with("xm:") => in_xm_sqref = true,
                    _ => {}
                }
                if !empty {
                    depth += 1;
                    if q.starts_with("x14:")
                        && matches!(
                            local,
                            "conditionalFormatting" | "dataValidation" | "sparkline"
                        )
                    {
                        anc.push((local.to_string(), out.len(), depth));
                    }
                }
                let mut tag = raw.to_string();
                if map.is_some() {
                    let attrs = attrs_of(raw);
                    if let Some(v) = attr_val(&attrs, "sqref") {
                        let new = remap_ranges(v, map);
                        if new.is_empty() {
                            if !empty {
                                skip = Some((local.to_string(), 1));
                            }
                            continue;
                        }
                        tag = set_attr(&tag, "sqref", &new);
                    }
                    if matches!(local, "autoFilter" | "sortState" | "sortCondition") {
                        if let Some(v) = attr_val(&attrs, "ref") {
                            let new = remap_ranges(v, map);
                            if !new.is_empty() {
                                tag = set_attr(&tag, "ref", &new);
                            }
                        }
                    }
                    if local == "brk" {
                        if let Some(id) = attr_val(&attrs, "id").and_then(|v| v.parse::<u32>().ok())
                        {
                            let new = map.map_or(id, |m| m.map(id, true));
                            tag = set_attr(&tag, "id", &new.to_string());
                        }
                    }
                }
                out.push_str(&tag);
            }
            Event::End(ref e) => {
                let q = e.name().into_inner();
                let local = q.rsplit(':').next().unwrap_or(q);
                match local {
                    "mergeCells" if merge.is_some() => {
                        if let Some((start, refs)) = merge.take() {
                            let all: Vec<String> = refs.iter().flat_map(|r| replicate(r)).collect();
                            if !all.is_empty() {
                                out.push_str(&set_attr(&start, "count", &all.len().to_string()));
                                for r in all {
                                    out.push_str(&format!("<mergeCell ref=\"{r}\"/>"));
                                }
                                out.push_str(raw);
                            }
                        }
                        continue;
                    }
                    "hyperlinks" if links.is_some() => {
                        if let Some((start, tags)) = links.take() {
                            out.push_str(&start);
                            for t in tags {
                                let attrs = attrs_of(&t);
                                match attr_val(&attrs, "ref") {
                                    Some(r) => {
                                        for nr in replicate(r) {
                                            out.push_str(&set_attr(&t, "ref", &nr));
                                        }
                                    }
                                    None => out.push_str(&t),
                                }
                            }
                            out.push_str(raw);
                        }
                        continue;
                    }
                    "formula" | "formula1" | "formula2" => in_formula = false,
                    "f" if q.starts_with("xm:") => in_formula = false,
                    "sqref" if q.starts_with("xm:") => in_xm_sqref = false,
                    _ => {}
                }
                if anc.last().is_some_and(|a| a.2 == depth) {
                    anc.pop();
                }
                depth = depth.saturating_sub(1);
                out.push_str(raw);
            }
            Event::Text(_) if in_xm_sqref && map.is_some() => {
                let new = remap_ranges(&unescape(raw), map);
                if new.is_empty() {
                    if let Some((name, at, d0)) = anc.pop() {
                        out.truncate(at);
                        skip = Some((name, depth + 1 - d0));
                        depth = d0 - 1;
                        in_xm_sqref = false;
                        in_formula = false;
                        continue;
                    }
                }
                out.push_str(&esc(&new));
            }
            Event::Text(_) if in_formula && map.is_some() => {
                let f = unescape(raw);
                let segs = refs::parse_formula(&f);
                let r = refs::render(&segs, cur, &mut |sh, r, p, abs| {
                    map_row(maps, &[], cur, sh, r, p, abs)
                });
                out.push_str(&esc(&r));
            }
            _ => out.push_str(raw),
        }
    }
    // The last element is the closing `</worksheet>`: it was copied with the rest.
    Ok(out.into_bytes())
}

/// `<definedName>` formulas, chart formulas and drawing anchors: rewritten when rows moved.
fn remap_names(xml: &str, maps: &HashMap<String, RowMap>) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(i) = rest.find("<definedName ") {
        let Some(gt) = rest.get(i..).and_then(|r| r.find('>')).map(|g| i + g + 1) else {
            break;
        };
        out.push_str(rest.get(..gt).unwrap_or(""));
        let after = rest.get(gt..).unwrap_or("");
        let Some(end) = after.find("</definedName>") else {
            rest = after;
            break;
        };
        let f = unescape(after.get(..end).unwrap_or(""));
        let segs = refs::parse_formula(&f);
        out.push_str(&esc(&refs::render(&segs, "", &mut |sh, r, p, abs| {
            map_row(maps, &[], "", sh, r, p, abs)
        })));
        rest = after.get(end..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

/// Cached values in a chart are the template's: drop the cache of every series whose range moved (or whose
/// cache holds a placeholder) so Excel reads the cells again, and move the ranges.
fn remap_charts(xml: &str, maps: &HashMap<String, RowMap>) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(i) = rest.find("<c:f>") {
        out.push_str(rest.get(..i + 5).unwrap_or(""));
        let after = rest.get(i + 5..).unwrap_or("");
        let Some(end) = after.find("</c:f>") else {
            rest = after;
            break;
        };
        let f = unescape(after.get(..end).unwrap_or(""));
        let segs = refs::parse_formula(&f);
        let new = refs::render(&segs, "", &mut |sh, r, p, abs| {
            map_row(maps, &[], "", sh, r, p, abs)
        });
        out.push_str(&esc(&new));
        out.push_str("</c:f>");
        let tail = after.get(end + 6..).unwrap_or("");
        let close = ["</c:numRef>", "</c:strRef>", "</c:multiLvlStrRef>"]
            .iter()
            .filter_map(|c| tail.find(c))
            .min();
        match close {
            Some(c) if !tail.get(..c).unwrap_or("").contains("<c:f>") => {
                let cache = tail.get(..c).unwrap_or("");
                if new == f && !cache.contains("{{") {
                    out.push_str(cache);
                }
                rest = tail.get(c..).unwrap_or("");
            }
            _ => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

/// The number between `open` and `close` in `s` (first occurrence), with where it starts and ends.
fn number_between(s: &str, open: &str, close: &str) -> Option<(usize, usize, u32)> {
    let a = s.find(open)? + open.len();
    let b = a + s.get(a..)?.find(close)?;
    let n: u32 = s.get(a..b)?.trim().parse().ok()?;
    // A row is 0-based in drawings; anything past the last row is not a row.
    (n < refs::MAX_ROW).then_some((a, b, n))
}

/// Pictures and charts keep their size when the rows move: an anchor inside one block of rows moves with its
/// first row (on the first copy of a repeated block), any other anchor has its two corners moved. An anchor
/// in rows that are gone is dropped.
fn remap_drawing(xml: &str, map: &RowMap) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    loop {
        let next = ["<xdr:twoCellAnchor", "<xdr:oneCellAnchor"]
            .iter()
            .filter_map(|t| rest.find(t).map(|i| (i, *t)))
            .min_by_key(|x| x.0);
        let Some((i, tag)) = next else { break };
        let close = format!("</{}>", tag.trim_start_matches('<'));
        let Some(end) = rest
            .get(i..)
            .and_then(|r| r.find(&close))
            .map(|e| i + e + close.len())
        else {
            break;
        };
        out.push_str(rest.get(..i).unwrap_or(""));
        let block = rest.get(i..end).unwrap_or("");
        rest = rest.get(end..).unwrap_or("");
        let from = block
            .find("<xdr:from>")
            .and_then(|f| block.get(f..))
            .and_then(|f| number_between(f, "<xdr:row>", "</xdr:row>"))
            .map(|(a, b, n)| {
                (
                    block.find("<xdr:from>").unwrap_or(0) + a,
                    block.find("<xdr:from>").unwrap_or(0) + b,
                    n,
                )
            });
        let to = block
            .find("<xdr:to>")
            .and_then(|f| block.get(f..))
            .and_then(|f| number_between(f, "<xdr:row>", "</xdr:row>"))
            .map(|(a, b, n)| {
                (
                    block.find("<xdr:to>").unwrap_or(0) + a,
                    block.find("<xdr:to>").unwrap_or(0) + b,
                    n,
                )
            });
        let Some((fa, fb, f0)) = from else {
            out.push_str(block);
            continue;
        };
        let (f1, t1) = (f0 + 1, to.map_or(f0 + 1, |t| t.2 + 1));
        if t1 < f1 {
            // Corners the wrong way round: leave the anchor as it is.
            out.push_str(block);
            continue;
        }
        let inside = map
            .regs
            .iter()
            .any(|g| f1 >= g.a && f1 <= g.b && t1 >= g.a && t1 <= g.b);
        let (nf, nt) = if inside {
            let Some(nf) = map.cell(f1) else { continue };
            (nf, nf.saturating_add(t1 - f1).min(refs::MAX_ROW))
        } else {
            (map.map(f1, false), map.map(t1, true))
        };
        let mut b2 = String::with_capacity(block.len());
        match to {
            Some((ta, tb, _)) => {
                b2.push_str(block.get(..fa).unwrap_or(""));
                b2.push_str(&nf.saturating_sub(1).to_string());
                b2.push_str(block.get(fb..ta).unwrap_or(""));
                b2.push_str(&nt.saturating_sub(1).to_string());
                b2.push_str(block.get(tb..).unwrap_or(""));
            }
            None => {
                b2.push_str(block.get(..fa).unwrap_or(""));
                b2.push_str(&nf.saturating_sub(1).to_string());
                b2.push_str(block.get(fb..).unwrap_or(""));
            }
        }
        out.push_str(&b2);
    }
    out.push_str(rest);
    out
}

/// Every element that starts with `open` (such as `<comment `) and ends with `close`, passed to `f`; what it
/// returns replaces the element (`None` removes it).
fn rewrite_elements(
    xml: &str,
    open: &str,
    close: &str,
    mut f: impl FnMut(&str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(i) = rest.find(open) {
        let tail = rest.get(i..).unwrap_or("");
        let tag_end = tail.find('>').map_or(tail.len(), |e| e + 1);
        let len = if tail.get(..tag_end).is_some_and(|t| t.ends_with("/>")) {
            tag_end
        } else {
            match tail.find(close) {
                Some(e) => e + close.len(),
                None => break,
            }
        };
        out.push_str(rest.get(..i).unwrap_or(""));
        if let Some(r) = f(tail.get(..len).unwrap_or("")) {
            out.push_str(&r);
        }
        rest = tail.get(len..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

/// A single cell reference like `B7` with its row moved (`None`: the row is gone).
fn move_cell(r: &str, map: &RowMap) -> Option<String> {
    let c = refs::parse_cell(r)?;
    let row = map.cell(c.row)?;
    let mut o = String::new();
    o.push_str(&refs::col_name(c.col));
    o.push_str(&row.to_string());
    Some(o)
}

/// Notes (comments) follow their cell; on a repeated block only the first copy keeps its note.
fn remap_comments(xml: &str, map: &RowMap) -> String {
    rewrite_elements(xml, "<comment ", "</comment>", |el| {
        let tag_end = el.find('>').map_or(el.len(), |e| e + 1);
        let tag = el.get(..tag_end).unwrap_or("");
        let attrs = attrs_of(tag);
        let r = attr_val(&attrs, "ref")?;
        let new = move_cell(r, map)?;
        Some(format!(
            "{}{}",
            set_attr(tag, "ref", &new),
            el.get(tag_end..).unwrap_or("")
        ))
    })
}

fn remap_threaded(xml: &str, map: &RowMap) -> String {
    rewrite_elements(xml, "<threadedComment ", "</threadedComment>", |el| {
        let tag_end = el.find('>').map_or(el.len(), |e| e + 1);
        let tag = el.get(..tag_end).unwrap_or("");
        let attrs = attrs_of(tag);
        let r = attr_val(&attrs, "ref")?;
        let new = move_cell(r, map)?;
        Some(format!(
            "{}{}",
            set_attr(tag, "ref", &new),
            el.get(tag_end..).unwrap_or("")
        ))
    })
}

/// The shapes of notes in a legacy drawing: their row, column and anchor follow the cell.
fn remap_vml(xml: &str, map: &RowMap) -> String {
    rewrite_elements(xml, "<v:shape ", "</v:shape>", |el| {
        if !el.contains("ObjectType=\"Note\"") {
            return Some(el.to_string());
        }
        let Some((_, _, row)) = number_between(el, "<x:Row>", "</x:Row>") else {
            return Some(el.to_string());
        };
        let new = map.cell(row.saturating_add(1))?.saturating_sub(1);
        let delta = i64::from(new) - i64::from(row);
        let mut s = el.to_string();
        // The anchor holds: left column, offset, top row, offset, right column, offset, bottom row, offset.
        let anchor_at = s.find("<x:Anchor>").and_then(|i| {
            let a = i + 10;
            let b = a + s.get(a..)?.find("</x:Anchor>")?;
            Some((a, b))
        });
        if let Some((aa, ab)) = anchor_at {
            let anchor = s.get(aa..ab).unwrap_or("").to_string();
            let mut parts: Vec<String> = anchor.split(',').map(|x| x.trim().to_string()).collect();
            for k in [2usize, 6] {
                if let Some(v) = parts.get(k).and_then(|v| v.parse::<i64>().ok()) {
                    if let Some(slot) = parts.get_mut(k) {
                        *slot = v
                            .saturating_add(delta)
                            .clamp(0, i64::from(refs::MAX_ROW))
                            .to_string();
                    }
                }
            }
            s.replace_range(aa..ab, &format!(" {} ", parts.join(", ")));
        }
        if let Some((ra, rb, _)) = number_between(&s, "<x:Row>", "</x:Row>") {
            s.replace_range(ra..rb, &new.to_string());
        }
        Some(s)
    })
}

/// A table's header row in the filled sheet: the cells whose text becomes the column names.
struct CapSpec {
    row: u32,
    c1: u32,
    c2: u32,
    /// Names already taken (lower case): the columns whose names are not placeholders.
    seen: std::collections::HashSet<String>,
}

fn esc_attr(s: &str) -> String {
    esc_str(s)
        .replace('"', "&quot;")
        .replace('\n', "_x000a_")
        .replace('\r', "_x000d_")
        .replace('\t', "_x0009_")
}

/// What a table needs before the sheets are written: its header row in the output, where its columns are, and
/// the names that are not placeholders.
fn table_cap(xml: &str, map: &RowMap) -> Option<CapSpec> {
    let i = xml.find("<table ")?;
    let tag = xml.get(i..i + xml.get(i..)?.find('>')? + 1)?;
    let attrs = attrs_of(tag);
    if attr_val(&attrs, "headerRowCount") == Some("0") {
        return None;
    }
    let (r1, _, c1, c2) = refs::parse_range(attr_val(&attrs, "ref")?)?;
    let mut seen = std::collections::HashSet::new();
    let mut any = false;
    for t in xml.split("<tableColumn ").skip(1) {
        let t = t.split('>').next().unwrap_or("");
        let full = format!("<tableColumn {t}");
        let a = attrs_of(&full);
        let n = unescape(attr_val(&a, "name").unwrap_or(""));
        if n.contains("{{") {
            any = true;
        } else {
            seen.insert(n.to_lowercase());
        }
    }
    any.then(|| CapSpec {
        row: map.map(r1, false),
        c1,
        c2,
        seen,
    })
}

/// A table with its range moved and its column names taken from the header cells as filled.
fn remap_table(xml: &str, map: &RowMap, names: Option<&HashMap<(u32, u32), String>>) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    let mut col: Option<(u32, u32)> = None; // (header row in the output, first column)
    let mut k = 0u32;
    while let Some(i) = ["<table ", "<autoFilter ", "<sortState ", "<tableColumn "]
        .iter()
        .filter_map(|n| rest.find(n))
        .min()
    {
        let Some(gt) = rest.get(i..).and_then(|r| r.find('>')).map(|g| i + g + 1) else {
            break;
        };
        out.push_str(rest.get(..i).unwrap_or(""));
        let tag = rest.get(i..gt).unwrap_or("");
        let attrs = attrs_of(tag);
        let new = if tag.starts_with("<tableColumn ") {
            let name = col.and_then(|(row, c1)| names?.get(&(row, c1 + k)));
            k += 1;
            match name {
                Some(n) => set_attr(tag, "name", &esc_attr(n)),
                None => tag.to_string(),
            }
        } else {
            match attr_val(&attrs, "ref") {
                Some(r) => {
                    if tag.starts_with("<table ") && attr_val(&attrs, "headerRowCount") != Some("0")
                    {
                        if let Some((r1, _, c1, _)) = refs::parse_range(r) {
                            col = Some((map.map(r1, false), c1));
                        }
                    }
                    let new = remap_ranges(r, Some(map));
                    if new.is_empty() {
                        tag.to_string()
                    } else {
                        set_attr(tag, "ref", &new)
                    }
                }
                None => tag.to_string(),
            }
        };
        out.push_str(&new);
        rest = rest.get(gt..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

// ------------------------------------------------------------------------------------------ the workbook

fn rels_targets(rels: &str, base: &str) -> Vec<(String, String, String)> {
    // (Id, Type suffix, resolved target)
    let mut out = Vec::new();
    for rel in rels.split("<Relationship ").skip(1) {
        let tag = format!("<Relationship {}", rel.split('>').next().unwrap_or(""));
        let a = attrs_of(&tag);
        let (Some(id), Some(t), Some(target)) = (
            attr_val(&a, "Id"),
            attr_val(&a, "Type"),
            attr_val(&a, "Target"),
        ) else {
            continue;
        };
        if attr_val(&a, "TargetMode") == Some("External") {
            continue;
        }
        let target = unescape(target);
        let full = match target.strip_prefix('/') {
            Some(t) => t.to_string(),
            None => crate::util::normpath(&format!("{base}/{target}")),
        };
        out.push((
            id.to_string(),
            t.rsplit('/').next().unwrap_or("").to_string(),
            full,
        ));
    }
    out
}

fn parse_shared(bytes: &[u8]) -> Result<SharedTags> {
    let mut rd = Reader::from_reader(bytes);
    let mut tagged = HashMap::new();
    let mut ranges = Vec::new();
    let (mut idx, mut start) = (0u32, 0usize);
    let (mut in_si, mut in_t, mut in_rph) = (false, false, false);
    let mut text = String::new();
    // The runs of a rich string: where their text starts in `text` and their properties.
    let mut runs: Vec<(usize, String)> = Vec::new();
    let mut rpr_at = 0usize;
    loop {
        let before = rd.buffer_position() as usize;
        let ev = rd
            .read_event()
            .map_err(|e| invalid(format!("xl/sharedStrings.xml: malformed XML ({e})")))?;
        let after = rd.buffer_position() as usize;
        match ev {
            Event::Eof => break,
            Event::Start(ref e) => {
                let q = e.name().into_inner();
                match q {
                    "si" => {
                        in_si = true;
                        start = before;
                        text.clear();
                        runs.clear();
                    }
                    "r" if in_si => runs.push((text.len(), String::new())),
                    "rPr" if in_si => rpr_at = before,
                    "rPh" => in_rph = true,
                    "t" if in_si && !in_rph => in_t = true,
                    _ => {}
                }
            }
            Event::Empty(ref e) if e.name().into_inner() == "si" => {
                idx += 1;
            }
            Event::Text(ref t) if in_t => text.push_str(&unescape(t.as_ref())),
            Event::GeneralRef(ref r) if in_t => {
                text.push_str(&unescape(&format!("&{};", r.as_ref())));
            }
            Event::End(ref e) => match e.name().into_inner() {
                "t" => in_t = false,
                "rPh" => in_rph = false,
                "rPr" if in_si && !in_rph => {
                    if let Some(r) = runs.last_mut() {
                        r.1 = String::from_utf8_lossy(g(bytes, rpr_at, after)).into_owned();
                    }
                }
                "si" => {
                    in_si = false;
                    if let Some(first) = text.find("{{") {
                        let rpr = runs
                            .iter()
                            .rev()
                            .find(|(at, _)| *at <= first)
                            .map(|r| r.1.clone())
                            .unwrap_or_default();
                        tagged.insert(idx, (std::mem::take(&mut text), rpr));
                        ranges.push((start, after));
                    }
                    idx += 1;
                }
                _ => {}
            },
            _ => {}
        }
    }
    Ok((tagged, ranges))
}

fn parse_styles(bytes: Vec<u8>) -> Result<Styles> {
    let mut rd = Reader::from_reader(bytes.as_slice());
    let mut xfs = Vec::new();
    let mut ids: Vec<u32> = Vec::new();
    let mut custom: HashMap<u32, bool> = HashMap::new();
    let mut max_fmt = 163u32;
    let (mut in_xfs, mut depth, mut xstart) = (false, 0usize, 0usize);
    let mut has_numfmts = false;
    loop {
        let before = rd.buffer_position() as usize;
        let ev = rd
            .read_event()
            .map_err(|e| invalid(format!("xl/styles.xml: malformed XML ({e})")))?;
        let after = rd.buffer_position() as usize;
        let txt = |b: usize, a: usize| String::from_utf8_lossy(g(&bytes, b, a)).into_owned();
        match ev {
            Event::Eof => break,
            Event::Start(ref e) | Event::Empty(ref e) => {
                let empty = matches!(ev, Event::Empty(_));
                let name = e.name().into_inner();
                match name {
                    "numFmts" => has_numfmts = true,
                    "numFmt" => {
                        let t = txt(before, after);
                        let a = attrs_of(&t);
                        if let (Some(id), Some(code)) = (
                            attr_val(&a, "numFmtId").and_then(|v| v.parse::<u32>().ok()),
                            attr_val(&a, "formatCode"),
                        ) {
                            max_fmt = max_fmt.max(id);
                            custom.insert(id, is_date_format_code(&unescape(code)));
                        }
                    }
                    "cellXfs" if !empty => in_xfs = true,
                    "xf" if in_xfs && depth == 0 => {
                        let t = txt(before, after);
                        let a = attrs_of(&t);
                        ids.push(
                            attr_val(&a, "numFmtId")
                                .and_then(|v| v.parse().ok())
                                .unwrap_or(0),
                        );
                        if empty {
                            xfs.push((before, after));
                        } else {
                            xstart = before;
                            depth = 1;
                        }
                    }
                    _ if in_xfs && depth > 0 && !empty => depth += 1,
                    _ => {}
                }
            }
            Event::End(ref e) => {
                if in_xfs && depth > 0 {
                    depth -= 1;
                    if depth == 0 {
                        xfs.push((xstart, after));
                    }
                } else if e.name().into_inner() == "cellXfs" {
                    in_xfs = false;
                }
            }
            _ => {}
        }
    }
    let date_like = ids
        .iter()
        .map(|id| custom.get(id).copied().unwrap_or_else(|| builtin_date(*id)))
        .collect();
    Ok(Styles {
        bytes,
        xfs,
        date_like,
        max_fmt,
        has_numfmts,
    })
}

fn rewrite_styles(st: &Styles, new: &[(u32, u8)]) -> Vec<u8> {
    let text = String::from_utf8_lossy(&st.bytes).into_owned();
    let (mut need_date, mut need_dt) = (false, false);
    for (_, k) in new {
        if *k == 0 {
            need_date = true;
        } else {
            need_dt = true;
        }
    }
    let date_id = st.max_fmt + 1;
    let dt_id = st.max_fmt + 1 + u32::from(need_date);
    let mut fmts = String::new();
    if need_date {
        fmts.push_str(&format!(
            "<numFmt numFmtId=\"{date_id}\" formatCode=\"yyyy\\-mm\\-dd\"/>"
        ));
    }
    if need_dt {
        fmts.push_str(&format!(
            "<numFmt numFmtId=\"{dt_id}\" formatCode=\"yyyy\\-mm\\-dd\\ hh:mm:ss\"/>"
        ));
    }
    let mut xfs = String::new();
    for (s, k) in new {
        let base = st
            .xfs
            .get(*s as usize)
            .or_else(|| st.xfs.first())
            .map(|(a, b)| String::from_utf8_lossy(g(&st.bytes, *a, *b)).into_owned())
            .unwrap_or_else(|| {
                "<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>".into()
            });
        let id = if *k == 0 { date_id } else { dt_id };
        let mut x = if base.contains("numFmtId=\"") {
            base.clone()
        } else {
            base.replacen("<xf", "<xf numFmtId=\"0\"", 1)
        };
        if let Some(i) = x.find("numFmtId=\"") {
            let after = x.get(i + 10..).unwrap_or("");
            let end = after.find('"').unwrap_or(0);
            x = format!(
                "{}numFmtId=\"{id}{}",
                x.get(..i).unwrap_or(""),
                after.get(end..).unwrap_or("")
            );
        }
        x = if x.contains("applyNumberFormat=\"") {
            let i = x.find("applyNumberFormat=\"").unwrap_or(0);
            let after = x.get(i + 19..).unwrap_or("");
            let end = after.find('"').unwrap_or(0);
            format!(
                "{}applyNumberFormat=\"1{}",
                x.get(..i).unwrap_or(""),
                after.get(end..).unwrap_or("")
            )
        } else {
            x.replacen("<xf", "<xf applyNumberFormat=\"1\"", 1)
        };
        xfs.push_str(&x);
    }
    let mut out = text;
    if let Some(i) = out.find("</cellXfs>") {
        out.insert_str(i, &xfs);
    }
    let total = st.xfs.len() + new.len();
    if let Some(i) = out.find("<cellXfs") {
        let tag_end = out.get(i..).and_then(|t| t.find('>')).map_or(i, |e| i + e);
        let tag = out.get(i..tag_end).unwrap_or("").to_string();
        let new_tag = set_attr(&tag, "count", &total.to_string());
        out.replace_range(i..tag_end, &new_tag);
    }
    if !fmts.is_empty() {
        if st.has_numfmts {
            if let Some(i) = out.find("</numFmts>") {
                out.insert_str(i, &fmts);
            }
            if let Some(i) = out.find("<numFmts") {
                let tag_end = out.get(i..).and_then(|t| t.find('>')).map_or(i, |e| i + e);
                let tag = out.get(i..tag_end).unwrap_or("").to_string();
                let c: usize = attr_val(&attrs_of(&tag), "count")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                let new_tag = set_attr(
                    &tag,
                    "count",
                    &(c + u32::from(need_date) as usize + u32::from(need_dt) as usize).to_string(),
                );
                out.replace_range(i..tag_end, &new_tag);
            }
        } else if let Some(i) = out.find("<styleSheet") {
            if let Some(e) = out.get(i..).and_then(|t| t.find('>')) {
                let n = u32::from(need_date) + u32::from(need_dt);
                out.insert_str(
                    i + e + 1,
                    &format!("<numFmts count=\"{n}\">{fmts}</numFmts>"),
                );
            }
        }
    }
    out.into_bytes()
}

impl Workbook {
    pub fn compile(ar: &mut Archive, entries: &mut [Entry]) -> Result<Workbook> {
        let wb = super::read_part(ar, "xl/workbook.xml")?;
        let wbt = String::from_utf8_lossy(&wb).into_owned();
        if wbt.contains("http://purl.oclc.org/ooxml/") {
            return Err(invalid("Strict Open XML is not supported for templates (save the file as a regular Excel workbook)"));
        }
        let date1904 = wbt
            .find("<workbookPr")
            .and_then(|i| {
                wbt.get(i..)
                    .and_then(|t| t.find('>'))
                    .map(|e| wbt.get(i..i + e + 1).unwrap_or(""))
            })
            .is_some_and(|tag| matches!(attr_val(&attrs_of(tag), "date1904"), Some("1" | "true")));
        let rels_raw = super::read_part(ar, "xl/_rels/workbook.xml.rels")?;
        let rels = rels_targets(&String::from_utf8_lossy(&rels_raw), "xl");
        let idx_of = |entries: &[Entry], name: &str| entries.iter().position(|e| e.name == name);
        // Shared strings.
        let mut parts: HashMap<usize, XPart> = HashMap::new();
        let mut tagged = HashMap::new();
        let mut shared = None;
        if let Some((_, _, t)) = rels.iter().find(|r| r.1 == "sharedStrings") {
            if let Some(i) = idx_of(entries, t) {
                let bytes = super::read_part(ar, t)?;
                if bytes.contains(&b'{') {
                    let (tg, ranges) = parse_shared(&bytes)?;
                    if !tg.is_empty() {
                        tagged = tg;
                        shared = Some((bytes, ranges));
                        parts.insert(i, XPart::Shared);
                    }
                }
            }
        }
        // Sheets.
        let mut sheets: Vec<Sheet> = Vec::new();
        let mut raw_xml: HashMap<usize, Vec<u8>> = HashMap::new();
        for chunk in wbt.split("<sheet ").skip(1) {
            let tag = format!("<sheet {}", chunk.split('>').next().unwrap_or(""));
            let a = attrs_of(&tag);
            let (Some(name), Some(rid)) = (
                attr_val(&a, "name"),
                a.iter()
                    .find(|(k, _)| k.ends_with("id") && k.contains(':'))
                    .map(|x| x.1),
            ) else {
                continue;
            };
            let Some((_, _, target)) = rels.iter().find(|r| r.0 == rid) else {
                continue;
            };
            let Some(entry) = idx_of(entries, target) else {
                continue;
            };
            sheets.push(Sheet {
                name: unescape(name),
                entry,
                plan: None,
            });
        }
        for s in &mut sheets {
            let bytes = super::read_part(
                ar,
                &entries
                    .get(s.entry)
                    .map(|e| e.name.clone())
                    .unwrap_or_default(),
            )?;
            s.plan = compile_sheet(&bytes, &s.name, &tagged, false)?;
            if s.plan.is_none() {
                raw_xml.insert(s.entry, bytes);
            }
        }
        let any_regions = sheets
            .iter()
            .any(|s| s.plan.as_ref().is_some_and(|p| !p.regions.is_empty()));
        if any_regions {
            let looping: Vec<String> = sheets
                .iter()
                .filter(|s| s.plan.as_ref().is_some_and(|p| !p.regions.is_empty()))
                .map(|s| s.name.clone())
                .collect();
            for s in &mut sheets {
                if s.plan.is_some() {
                    continue;
                }
                let Some(bytes) = raw_xml.get(&s.entry) else {
                    continue;
                };
                let t = String::from_utf8_lossy(bytes);
                if looping.iter().any(|n| {
                    t.contains(&format!("{n}!"))
                        || t.contains(&format!("'{}'!", n.replace('\'', "''")))
                }) {
                    s.plan = compile_sheet(bytes, &s.name, &tagged, true)?;
                }
            }
        }
        for (i, s) in sheets.iter().enumerate() {
            if s.plan.is_some() {
                parts.insert(s.entry, XPart::Sheet(i));
            }
        }
        let any_plan = sheets.iter().any(|s| s.plan.is_some());
        let mut styles = None;
        if any_plan {
            if let Some((_, _, t)) = rels.iter().find(|r| r.1 == "styles") {
                if let Some(i) = idx_of(entries, t) {
                    styles = Some(parse_styles(super::read_part(ar, t)?)?);
                    parts.insert(i, XPart::Styles);
                }
            }
            if let Some(i) = idx_of(entries, "xl/workbook.xml") {
                parts.insert(i, XPart::Workbook);
            }
        }
        for (si, s) in sheets.iter().enumerate() {
            let Some(plan) = s.plan.as_ref() else {
                continue;
            };
            let looped = !plan.regions.is_empty();
            let name = entries
                .get(s.entry)
                .map(|e| e.name.clone())
                .unwrap_or_default();
            let (dir, file) = name.rsplit_once('/').unwrap_or(("", &name));
            let rels_name = format!("{dir}/_rels/{file}.rels");
            if let Ok(b) = super::read_part(ar, &rels_name) {
                for (_, kind, target) in rels_targets(&String::from_utf8_lossy(&b), dir) {
                    if let Some(i) = idx_of(entries, &target) {
                        match kind.as_str() {
                            "table" => {
                                parts.insert(i, XPart::Table(si));
                            }
                            "drawing" if looped => {
                                parts.insert(i, XPart::Drawing(si));
                            }
                            "comments" => {
                                let marked = super::read_part(ar, &target)
                                    .is_ok_and(|b| b.windows(2).any(|w| w == b"{{"));
                                if looped || marked {
                                    parts.insert(i, XPart::Comments(si));
                                }
                            }
                            "vmlDrawing" if looped => {
                                parts.insert(i, XPart::Vml(si));
                            }
                            "threadedComment" if looped => {
                                parts.insert(i, XPart::Threaded(si));
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        if any_plan {
            for (i, e) in entries.iter().enumerate() {
                if e.name.starts_with("xl/charts/chart") && e.name.ends_with(".xml") {
                    parts.insert(i, XPart::Chart);
                }
            }
        }
        for (i, role) in &parts {
            let _ = role;
            if let Some(e) = entries.get_mut(*i) {
                e.action = Action::Xlsx;
            }
        }
        Ok(Workbook {
            sheets,
            parts,
            shared,
            date1904,
            wb_xml: wb,
            styles,
            raw_xml: HashMap::new(),
        })
    }

    /// Placeholders in places the filler does not fill: (part or sheet, what).
    pub fn unfilled(&self) -> Vec<(String, String)> {
        let mut v = Vec::new();
        for s in &self.sheets {
            if s.name.contains("{{") {
                v.push((
                    "xl/workbook.xml".to_string(),
                    format!(
                        "the sheet name \"{}\" holds a placeholder; sheet names are not filled",
                        s.name
                    ),
                ));
            }
            if let Some(p) = &s.plan {
                if p.tail.windows(2).any(|w| w == b"{{") {
                    v.push((
                        s.name.clone(),
                        "a placeholder sits outside the cells (header or footer, link, validation list, conditional format); it is not filled".to_string(),
                    ));
                }
            }
        }
        v
    }

    pub fn names(&self) -> Vec<String> {
        self.sheets
            .iter()
            .filter_map(|s| s.plan.as_ref())
            .flat_map(|p| p.names.iter().cloned())
            .collect()
    }

    pub fn fill<W: Write>(
        &self,
        entries: &[Entry],
        ar: &mut Archive,
        zip: &mut Zip<W>,
        data: &Value,
        run: &mut Run<'_>,
        plan_strip: &super::external::StripPlan<'_>,
    ) -> Result<()> {
        let level = run.opts.compression;
        let _ = &self.raw_xml;
        // 1. How many rows does each block make? (All sheets first: formulas point across sheets.)
        let mut maps: HashMap<String, RowMap> = HashMap::new();
        for s in &self.sheets {
            let Some(plan) = &s.plan else { continue };
            let mut scope = Scope::new(data, run.today.clone());
            let mut sink = Layout;
            let mut w = Walker {
                plan,
                scope: &mut scope,
                run: &mut *run,
                sink: &mut sink,
                frames: Vec::new(),
                regs: Vec::new(),
                want_inner: false,
                layout: true,
                sheet: &s.name,
            };
            let end_shift = w.walk(&plan.items, 0)?;
            let regs = std::mem::take(&mut w.regs);
            let last = plan.rows.last().map_or(1, |r| r.r);
            if i64::from(last) + end_shift > i64::from(refs::MAX_ROW) {
                return Err(Error::TooLarge(format!(
                    "{}: the filled sheet would have more than {} rows, the most a worksheet can hold",
                    s.name,
                    refs::MAX_ROW
                )));
            }
            maps.insert(s.name.to_lowercase(), RowMap { regs });
        }
        let mut new_styles = StyleState::default();
        let default_styles = Styles {
            bytes: Vec::new(),
            xfs: Vec::new(),
            date_like: Vec::new(),
            max_fmt: 163,
            has_numfmts: false,
        };
        let any_maps = maps.values().any(|m| !m.is_empty());
        let mut deferred_styles: Option<usize> = None;
        // Tables: the header cells decide the column names, so the tables are written after the sheets.
        let mut caps: HashMap<usize, Vec<CapSpec>> = HashMap::new();
        let mut deferred_tables: Vec<(usize, usize)> = Vec::new();
        for (i, role) in &self.parts {
            if let XPart::Table(si) = role {
                let Some(e) = entries.get(*i) else { continue };
                let b = super::read_part(ar, &e.name)?;
                let name = self
                    .sheets
                    .get(*si)
                    .map(|s| s.name.to_lowercase())
                    .unwrap_or_default();
                let empty = RowMap::default();
                let m = maps.get(&name).unwrap_or(&empty);
                if let Some(c) = table_cap(&String::from_utf8_lossy(&b), m) {
                    caps.entry(*si).or_default().push(c);
                }
            }
        }
        let mut captured: HashMap<usize, HashMap<(u32, u32), String>> = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            run.tick()?;
            if plan_strip.dropped.contains(&e.name) {
                continue;
            }
            match &e.action {
                Action::Copy => {
                    if let Some(b) = plan_strip.over.get(&e.name) {
                        zip.start_file(&e.name, super::part_options(level))
                            .map_err(super::zip_err)?;
                        zip.write_all(b).map_err(|e| super::io_err(&e))?;
                    } else {
                        let f = ar.by_index_raw(i).map_err(super::zip_err)?;
                        zip.raw_copy_file(f).map_err(super::zip_err)?;
                    }
                }
                Action::Bytes(b) => {
                    let b = plan_strip.over.get(&e.name).unwrap_or(b);
                    zip.start_file(&e.name, super::part_options(level))
                        .map_err(super::zip_err)?;
                    zip.write_all(b).map_err(|e| super::io_err(&e))?;
                }
                Action::Skip | Action::Docx(_) => {}
                Action::Xlsx => match self.parts.get(&i) {
                    Some(XPart::Styles) => deferred_styles = Some(i),
                    Some(XPart::Workbook) => {
                        let mut s = String::from_utf8_lossy(&self.wb_xml).into_owned();
                        if any_maps {
                            s = remap_names(&s, &maps);
                        }
                        s = set_full_calc(s);
                        zip.start_file(&e.name, super::part_options(level))
                            .map_err(super::zip_err)?;
                        zip.write_all(s.as_bytes()).map_err(|e| super::io_err(&e))?;
                    }
                    Some(XPart::Shared) => {
                        if let Some((bytes, ranges)) = &self.shared {
                            zip.start_file(&e.name, super::part_options(level))
                                .map_err(super::zip_err)?;
                            let mut at = 0;
                            let mut out = Vec::with_capacity(bytes.len());
                            for (a, b) in ranges {
                                out.extend_from_slice(g(bytes, at, *a));
                                out.extend_from_slice(b"<si><t></t></si>");
                                at = *b;
                            }
                            out.extend_from_slice(g(bytes, at, bytes.len()));
                            zip.write_all(&out).map_err(|e| super::io_err(&e))?;
                        }
                    }
                    Some(XPart::Table(si)) => deferred_tables.push((i, *si)),
                    Some(XPart::Drawing(si)) => {
                        let b = super::read_part(ar, &e.name)?;
                        let name = self
                            .sheets
                            .get(*si)
                            .map(|s| s.name.to_lowercase())
                            .unwrap_or_default();
                        let out = match maps.get(&name) {
                            Some(m) => remap_drawing(&String::from_utf8_lossy(&b), m).into_bytes(),
                            None => b,
                        };
                        zip.start_file(&e.name, super::part_options(level))
                            .map_err(super::zip_err)?;
                        zip.write_all(&out).map_err(|e| super::io_err(&e))?;
                    }
                    Some(XPart::Chart) => {
                        let b = super::read_part(ar, &e.name)?;
                        let out = remap_charts(&String::from_utf8_lossy(&b), &maps).into_bytes();
                        zip.start_file(&e.name, super::part_options(level))
                            .map_err(super::zip_err)?;
                        zip.write_all(&out).map_err(|e| super::io_err(&e))?;
                    }
                    Some(XPart::Comments(si) | XPart::Vml(si) | XPart::Threaded(si)) => {
                        let role = self.parts.get(&i);
                        let b = super::read_part(ar, &e.name)?;
                        let text = String::from_utf8_lossy(&b);
                        let name = self
                            .sheets
                            .get(*si)
                            .map(|s| s.name.to_lowercase())
                            .unwrap_or_default();
                        let empty = RowMap::default();
                        let m = maps.get(&name).unwrap_or(&empty);
                        let out = match role {
                            Some(XPart::Comments(_)) => {
                                if text.contains("{{") {
                                    run.warn(
                                        WarningKind::Unfilled,
                                        &e.name,
                                        "a note holds a placeholder; placeholders in notes are not filled",
                                    );
                                }
                                remap_comments(&text, m)
                            }
                            Some(XPart::Threaded(_)) => remap_threaded(&text, m),
                            _ => remap_vml(&text, m),
                        };
                        zip.start_file(&e.name, super::part_options(level))
                            .map_err(super::zip_err)?;
                        zip.write_all(out.as_bytes())
                            .map_err(|e| super::io_err(&e))?;
                    }
                    Some(XPart::Sheet(si)) => {
                        let Some(sheet) = self.sheets.get(*si) else {
                            continue;
                        };
                        let Some(plan) = &sheet.plan else { continue };
                        zip.start_file(&e.name, super::part_options(level))
                            .map_err(super::zip_err)?;
                        let styles = self.styles.as_ref().unwrap_or(&default_styles);
                        let got = self.write_sheet(
                            zip,
                            sheet,
                            plan,
                            data,
                            run,
                            &maps,
                            styles,
                            &mut new_styles,
                            caps.remove(si).unwrap_or_default(),
                        )?;
                        captured.insert(*si, got);
                    }
                    None => {}
                },
            }
        }
        for (i, si) in deferred_tables {
            let Some(e) = entries.get(i) else { continue };
            let b = super::read_part(ar, &e.name)?;
            let name = self
                .sheets
                .get(si)
                .map(|s| s.name.to_lowercase())
                .unwrap_or_default();
            let empty = RowMap::default();
            let m = maps.get(&name).unwrap_or(&empty);
            let out = remap_table(&String::from_utf8_lossy(&b), m, captured.get(&si));
            zip.start_file(&e.name, super::part_options(level))
                .map_err(super::zip_err)?;
            zip.write_all(out.as_bytes())
                .map_err(|e| super::io_err(&e))?;
        }
        if let Some(i) = deferred_styles {
            if let (Some(e), Some(st)) = (entries.get(i), &self.styles) {
                zip.start_file(&e.name, super::part_options(level))
                    .map_err(super::zip_err)?;
                let bytes = if new_styles.list.is_empty() {
                    st.bytes.clone()
                } else {
                    rewrite_styles(st, &new_styles.list)
                };
                zip.write_all(&bytes).map_err(|e| super::io_err(&e))?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn write_sheet<W: Write>(
        &self,
        zip: &mut Zip<W>,
        sheet: &Sheet,
        plan: &SheetPlan,
        data: &Value,
        run: &mut Run<'_>,
        maps: &HashMap<String, RowMap>,
        styles: &Styles,
        new_styles: &mut StyleState,
        caps: Vec<CapSpec>,
    ) -> Result<HashMap<(u32, u32), String>> {
        let map = maps.get(&sheet.name.to_lowercase());
        // The dimension: the bounding box of the template, moved.
        let mut head = plan.head.clone();
        if let Some((a, b)) = plan.dim {
            let (first, last) = (
                plan.rows.first().map_or(1, |r| r.r),
                plan.rows.last().map_or(1, |r| r.r),
            );
            let (f, l) = match map {
                Some(m) => (m.map(first, false), m.map(last, true)),
                None => (first, last),
            };
            let d = format!(
                "<dimension ref=\"{}{}:{}{}\"/>",
                refs::col_name(plan.min_col),
                f.min(1).max(f),
                refs::col_name(plan.max_col),
                l
            );
            let mut v = Vec::with_capacity(head.len() + 16);
            v.extend_from_slice(g(&head, 0, a));
            v.extend_from_slice(d.as_bytes());
            v.extend_from_slice(g(&head, b, head.len()));
            head = v;
        }
        let mut scope = Scope::new(data, run.today.clone());
        let mut sink = Rows {
            out: zip,
            buf: head,
            sheet: &sheet.name,
            maps,
            date1904: self.date1904,
            styles,
            new_styles,
            copies: HashMap::new(),
            caps,
            captured: HashMap::new(),
        };
        {
            let mut w = Walker {
                plan,
                scope: &mut scope,
                run: &mut *run,
                sink: &mut sink,
                frames: Vec::new(),
                regs: Vec::new(),
                want_inner: true,
                layout: false,
                sheet: &sheet.name,
            };
            w.walk(&plan.items, 0)?;
        }
        let Rows {
            out,
            mut buf,
            copies,
            captured,
            ..
        } = sink;
        buf.extend_from_slice(b"</sheetData>");
        let tail = if plan.tail.is_empty() {
            Vec::new()
        } else {
            remap_tail(&plan.tail, &sheet.name, maps, &copies)?
        };
        buf.extend_from_slice(&tail);
        out.write_all(&buf).map_err(|e| super::io_err(&e))?;
        Ok(captured)
    }
}

/// Ask Excel to calculate everything when it opens the file (the stored results are those of the template).
fn set_full_calc(s: String) -> String {
    if let Some(i) = s.find("<calcPr") {
        let end = s.get(i..).and_then(|t| t.find('>')).map_or(i, |e| i + e);
        let tag = s.get(i..end).unwrap_or("");
        if tag.contains("fullCalcOnLoad") {
            return s;
        }
        let self_close = tag.ends_with('/');
        let base = tag.trim_end_matches('/');
        return format!(
            "{}{base} fullCalcOnLoad=\"1\"{}{}",
            s.get(..i).unwrap_or(""),
            if self_close { "/" } else { "" },
            s.get(end..).unwrap_or("")
        );
    }
    let ins = "<calcPr fullCalcOnLoad=\"1\"/>";
    for anchor in ["</definedNames>", "</externalReferences>", "</sheets>"] {
        if let Some(i) = s.find(anchor) {
            let at = i + anchor.len();
            return format!(
                "{}{ins}{}",
                s.get(..at).unwrap_or(""),
                s.get(at..).unwrap_or("")
            );
        }
    }
    s
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    fn maps_with(name: &str, a: u32, b: u32, start: u32, p: u32) -> HashMap<String, RowMap> {
        let mut m = HashMap::new();
        m.insert(
            name.to_lowercase(),
            RowMap {
                regs: vec![RegOut {
                    a,
                    b,
                    start,
                    p,
                    looped: true,
                    kids: Vec::new(),
                }],
            },
        );
        m
    }

    #[test]
    fn charts_drawings_names_tables_and_breaks_follow_the_rows() {
        // Rows 3 to 3 became 3 to 12 (ten copies).
        let maps = maps_with("Data", 3, 3, 3, 10);
        let map = &maps["data"];
        let chart = "<c:val><c:numRef><c:f>Data!$B$3:$B$3</c:f></c:numRef></c:val><c:cat><c:f>Data!$A$2:$A$3</c:f></c:cat>";
        assert_eq!(
            remap_charts(chart, &maps),
            "<c:val><c:numRef><c:f>Data!$B$3:$B$12</c:f></c:numRef></c:val><c:cat><c:f>Data!$A$2:$A$12</c:f></c:cat>"
        );
        let names =
            "<definedName name=\"Print_Area\" localSheetId=\"0\">Data!$A$1:$D$5</definedName>";
        assert!(remap_names(names, &maps).contains("Data!$A$1:$D$14"));
        // 0-based anchors: a picture under the block moves, one above stays.
        let drawing = "<xdr:twoCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:row>5</xdr:row></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:row>9</xdr:row></xdr:to></xdr:twoCellAnchor>";
        assert_eq!(
            remap_drawing(drawing, map),
            "<xdr:twoCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:row>14</xdr:row></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:row>18</xdr:row></xdr:to></xdr:twoCellAnchor>"
        );
        // A picture inside the repeated row keeps its size and stays on the first copy.
        let inside = "<xdr:twoCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:row>2</xdr:row></xdr:from><xdr:to><xdr:col>1</xdr:col><xdr:row>2</xdr:row></xdr:to></xdr:twoCellAnchor>";
        assert_eq!(remap_drawing(inside, map), inside);
        let table = "<table ref=\"A2:D3\"><autoFilter ref=\"A2:D3\"/></table>";
        assert_eq!(
            remap_table(table, map, None),
            "<table ref=\"A2:D12\"><autoFilter ref=\"A2:D12\"/></table>"
        );
        let tail = b"<rowBreaks count=\"1\"><brk id=\"6\" max=\"16383\" man=\"1\"/></rowBreaks></worksheet>";
        let out = remap_tail(tail, "Data", &maps, &HashMap::new()).unwrap();
        assert!(String::from_utf8(out).unwrap().contains("<brk id=\"15\""));
    }

    #[test]
    fn notes_follow_their_cell_and_a_repeated_row_keeps_the_first() {
        // Row 3 became rows 3 to 12; row 5 is now row 14; a conditional that was false took row 2 away.
        let maps = maps_with("Data", 3, 3, 3, 10);
        let map = &maps["data"];
        let xml = "<comments><commentList><comment ref=\"B3\" authorId=\"0\"><text>x</text></comment><comment ref=\"A5\" authorId=\"0\"><text>y</text></comment></commentList></comments>";
        let out = remap_comments(xml, map);
        assert!(
            out.contains("ref=\"B3\"") && out.contains("ref=\"A14\""),
            "{out}"
        );
        let gone = RowMap {
            regs: vec![RegOut {
                a: 2,
                b: 2,
                start: 2,
                p: 0,
                looped: false,
                kids: Vec::new(),
            }],
        };
        let out = remap_comments(xml, &gone);
        assert!(
            out.contains("ref=\"B2\"") && out.contains("ref=\"A4\""),
            "{out}"
        );
        let xml = "<comment ref=\"C2\" authorId=\"0\"><text>z</text></comment>";
        assert_eq!(remap_comments(xml, &gone), "");
        let vml = "<v:shape id=\"s1\"><x:ClientData ObjectType=\"Note\"><x:Anchor> 2, 15, 4, 2, 4, 15, 8, 16 </x:Anchor><x:Row>4</x:Row><x:Column>0</x:Column></x:ClientData></v:shape>";
        let out = remap_vml(vml, map);
        assert!(
            out.contains("<x:Row>13</x:Row>") && out.contains("2, 15, 13, 2, 4, 15, 17, 16"),
            "{out}"
        );
    }

    #[test]
    fn deleted_rows_give_ref_errors_and_clipped_ranges() {
        let mut maps = HashMap::new();
        maps.insert(
            "s".to_string(),
            RowMap {
                regs: vec![RegOut {
                    a: 2,
                    b: 2,
                    start: 2,
                    p: 0,
                    looped: false,
                    kids: Vec::new(),
                }],
            },
        );
        let f = |t: &str| {
            refs::render(&refs::parse_formula(t), "S", &mut |sh, r, p, abs| {
                map_row(&maps, &[], "S", sh, r, p, abs)
            })
        };
        assert_eq!(f("B2+B4"), "#REF!+B3");
        assert_eq!(f("SUM(B2:B2)"), "SUM(#REF!)");
        assert_eq!(f("SUM(B1:B2)"), "SUM(B1:B1)");
        assert_eq!(f("SUM(B2:B4)"), "SUM(B2:B3)");
        assert_eq!(f("SUM(B1:B4)"), "SUM(B1:B3)");
    }

    #[test]
    fn relative_references_move_with_each_copy_and_absolute_ones_do_not() {
        // One body row (row 3) repeated three times: output rows 3, 4, 5.
        let maps = maps_with("S", 3, 3, 3, 3);
        let f = |t: &str, k: i64| {
            let frames = [RFrame {
                a: 3,
                b: 3,
                shift: k,
                delta: k,
                kids: Rc::new(Vec::new()),
            }];
            refs::render(&refs::parse_formula(t), "S", &mut |sh, r, p, abs| {
                map_row(&maps, &frames, "S", sh, r, p, abs)
            })
        };
        assert_eq!(f("C2+B3", 0), "C2+B3");
        assert_eq!(f("C2+B3", 1), "C3+B4");
        assert_eq!(f("C2+B3", 2), "C4+B5");
        assert_eq!(f("$C$2+B3+C$2", 2), "$C$2+B5+C$2");
        // An absolute row inside the block stays on the first copy.
        assert_eq!(f("B$3", 2), "B$3");
    }

    #[test]
    fn table_names_come_from_the_header_cells() {
        let table = "<table ref=\"A1:B2\"><tableColumns count=\"2\"><tableColumn id=\"1\" name=\"{{h1}}\"/><tableColumn id=\"2\" name=\"Val\"/></tableColumns></table>";
        let mut names = HashMap::new();
        names.insert((1u32, 1u32), "Name & \"x\"\nline".to_string());
        let out = remap_table(table, &RowMap::default(), Some(&names));
        assert!(
            out.contains("name=\"Name &amp; &quot;x&quot;_x000a_line\""),
            "{out}"
        );
        assert!(out.contains("name=\"Val\""));
        let spec = table_cap(table, &RowMap::default()).unwrap();
        assert_eq!((spec.row, spec.c1, spec.c2), (1, 1, 2));
        assert!(spec.seen.contains("val") && !spec.seen.contains("{{h1}}"));
    }

    #[test]
    fn charts_lose_the_caches_of_moved_ranges() {
        let maps = maps_with("Data", 3, 3, 3, 10);
        let chart = "<c:numRef><c:f>Data!$B$3:$B$3</c:f><c:numCache><c:pt idx=\"0\"><c:v>1</c:v></c:pt></c:numCache></c:numRef><c:strRef><c:f>Data!$A$1</c:f><c:strCache><c:pt idx=\"0\"><c:v>{{t}}</c:v></c:pt></c:strCache></c:strRef><c:strRef><c:f>Data!$A$2</c:f><c:strCache><c:pt idx=\"0\"><c:v>keep</c:v></c:pt></c:strCache></c:strRef>";
        let out = remap_charts(chart, &maps);
        assert!(!out.contains("numCache") && !out.contains("{{"), "{out}");
        assert!(out.contains("<c:v>keep</c:v>"));
    }

    #[test]
    fn literal_character_codes_are_escaped_the_way_excel_writes_them() {
        assert_eq!(esc_str("a_x0041_b"), "a_x005F_x0041_b");
        assert_eq!(esc_str("_x005F_x0041_"), "_x005F_x005F_x005F_x0041_");
        assert_eq!(
            esc_str("snake_case_x1 & <b>"),
            "snake_case_x1 &amp; &lt;b&gt;"
        );
    }

    #[test]
    fn full_calculation_is_asked_for_once() {
        let a = set_full_calc("<workbook><sheets/><calcPr calcId=\"1\"/></workbook>".into());
        assert!(
            a.contains("<calcPr calcId=\"1\" fullCalcOnLoad=\"1\"/>"),
            "{a}"
        );
        assert_eq!(set_full_calc(a.clone()), a);
        let b = set_full_calc(
            "<workbook><sheets></sheets><definedNames></definedNames></workbook>".into(),
        );
        assert!(
            b.contains("</definedNames><calcPr fullCalcOnLoad=\"1\"/>"),
            "{b}"
        );
    }
}
