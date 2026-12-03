//! Word templates: finding placeholders in the XML (also when Word split them over runs), compiling each part
//! into a list of operations, and running them with the data.
//!
//! A part with no `{` in it is never touched. Otherwise one pass over the XML records the elements with
//! their byte ranges (an arena of 28 bytes per element) and the text of each paragraph; the placeholders
//! found in the paragraphs become edits of the original bytes (delete this text, run this operation here).
//! The edits are applied to the original bytes once, giving a list of `Raw` spans and operations. A fill
//! only walks that list, so a mail merge of a thousand letters never parses the XML again.

use super::data::{eval_cond, eval_expr, has_rtl, text_of, Frame, Scope};
use super::syntax::{parse_tag, snippet, Base, Cond, Expr, FilterKind, Path, Tag};
use super::{Action, Archive, Entry, Run, Zip};
use crate::error::{invalid, Error, Result};
use crate::write::docx::{InlinePicture, Length};
use quick_xml::events::Event;
use quick_xml::reader::Reader;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::Arc;

const NONE: u32 = u32::MAX;
const W_URI: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const MAX_DEPTH: usize = 2000;
/// Placeholders in one part, and blocks (`{{#...}}`) in one part.
const MAX_TAGS: usize = 400_000;
/// What all the parts of one template together may use: placeholders, XML elements and bytes of compiled
/// output. A template of many small parts must not cost more than one big part.
const MAX_ELEMS_TOTAL: usize = 12_000_000;
const MAX_COMPILED_BYTES: usize = 384 * 1024 * 1024;

/// What is left of the limits while a template is compiled.
pub(super) struct Budget {
    tags: usize,
    elems: usize,
    bytes: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Budget {
            tags: MAX_TAGS,
            elems: MAX_ELEMS_TOTAL,
            bytes: MAX_COMPILED_BYTES,
        }
    }
}

fn too_big(part: &str, what: &str) -> Error {
    Error::TooLarge(format!(
        "{part}: the template is too large to fill ({what}); templates are limited to {MAX_TAGS} placeholders and {MAX_ELEMS_TOTAL} XML elements in all"
    ))
}
const MAX_BLOCKS: usize = 200_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum N {
    Body,
    P,
    R,
    T,
    Tbl,
    Tr,
    Tc,
    SdtContent,
    Txbx,
    Hyperlink,
    Ins,
    SmartTag,
    FldSimple,
    CustomXml,
    Hdr,
    Ftr,
    Footnote,
    Endnote,
    Footnotes,
    Endnotes,
    Comment,
    RPr,
    Other,
}

struct Elem {
    parent: u32,
    name: N,
    start: u32,
    end: u32,
    /// For a run: the byte range of its `rPr`.
    rpr: (u32, u32),
}

/// A text node of a paragraph (`w:t`), or a barrier (a tab, picture, field mark ... between texts).
struct TNode {
    src: (u32, u32),
    tstart: (u32, u32),
    elem: u32,
    barrier: bool,
}

struct ParaCtx {
    elem: u32,
    ordinal: u32,
    nodes: Vec<TNode>,
    brace: bool,
}

/// A placeholder found in a paragraph.
struct Occ {
    tag: Tag,
    whole: String,
    pos: u32,
    t_elem: u32,
    loc: Arc<str>,
}

#[derive(Default)]
struct ParaInfo {
    other_text: bool,
    tags: u32,
    hoisted: u32,
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Raw(u32, u32),
    RawIds(u32, u32),
    Text(u32),
    /// A value that is right to left gets a run of its own: `before` closes the run it is in and opens one
    /// with right-to-left properties, `after` closes that and reopens the original.
    TextRtl {
        var: u32,
        before: (u32, u32),
        after: (u32, u32),
    },
    Image(u32),
    If {
        cond: u32,
        neg: bool,
        no: u32,
    },
    Else {
        end: u32,
        loop_start: u32,
    },
    EndIf,
    Loop {
        path: u32,
        end: u32,
        else_at: u32,
    },
    EndLoop {
        start: u32,
    },
}

struct VarSpec {
    expr: Expr,
    source: String,
    loc: Arc<str>,
}

/// A block that was opened and closed: (open tag, else tag, close tag, kind, block id, depth).
type Matched = (usize, Option<usize>, usize, BKind, usize, i64);

#[derive(Clone, Copy)]
enum BKind {
    Loop(u32),
    If { cond: u32, neg: bool },
}

struct Block {
    kind: BKind,
    open_idx: u32,
    else_idx: u32,
    close_idx: u32,
}

#[derive(Clone, Copy)]
enum Role {
    Open,
    Else,
    Close,
}

enum Ek {
    Delete,
    Lit(u32, u32),
    Ctl(Role, u32),
    Var(u32),
    Image(u32),
    VarRtl {
        var: u32,
        before: (u32, u32),
        after: (u32, u32),
    },
}

struct Edit {
    pos: u32,
    end: u32,
    grp: u8,
    ord: i64,
    ek: Ek,
}

pub(super) struct Plan {
    arena: Vec<u8>,
    ops: Vec<Op>,
    vars: Vec<VarSpec>,
    conds: Vec<Cond>,
    paths: Vec<Path>,
    t_open: Vec<u8>,
    br: Vec<u8>,
    tab: Vec<u8>,
    img_open: Vec<u8>,
    pfx: String,
    pub has_images: bool,
    names: Vec<String>,
}

/// A footnotes or endnotes part, kept as its notes so each can be written once, or once per copy of the
/// loop that refers to it.
struct NotesPart {
    entry: usize,
    endnote: bool,
    head: String,
    tail: String,
    pieces: Vec<NotePiece>,
}

enum NotePiece {
    Text(String),
    Note {
        id: String,
        raw: String,
        plan: Option<Box<Plan>>,
    },
}

pub(super) struct Package {
    notes: Vec<NotesPart>,
    base_id: u32,
    /// Rels parts that may get picture relationships, as they were (None: no such part in the template).
    rels: Vec<(usize, String, Option<Vec<u8>>)>,
    images: bool,
}

fn g(b: &[u8], a: u32, c: u32) -> &[u8] {
    b.get(a as usize..c as usize).unwrap_or_default()
}

fn u(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(NONE - 1)
}

/// The XML escape of text (and the character references XML needs): `&`, `<`, `>`, CR.
fn esc_into(out: &mut Vec<u8>, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.extend_from_slice(b"&amp;"),
            '<' => out.extend_from_slice(b"&lt;"),
            '>' => out.extend_from_slice(b"&gt;"),
            '\u{9}'
            | '\u{A}'
            | '\u{D}'
            | '\u{20}'..='\u{D7FF}'
            | '\u{E000}'..='\u{FFFD}'
            | '\u{10000}'..='\u{10FFFF}' => {
                let mut b = [0u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut b).as_bytes());
            }
            _ => {}
        }
    }
}

/// Text of a value as run content: line breaks and tabs become `br` and `tab` elements.
fn push_text(out: &mut Vec<u8>, text: &str, br: &[u8], tab: &[u8]) {
    if !text.bytes().any(|b| b == b'\n' || b == b'\r' || b == b'\t') {
        esc_into(out, text);
        return;
    }
    let mut prev_cr = false;
    let mut start = 0;
    for (i, ch) in text.char_indices() {
        let special = matches!(ch, '\n' | '\r' | '\t');
        if !special {
            prev_cr = false;
            continue;
        }
        if !(ch == '\n' && prev_cr) {
            esc_into(out, text.get(start..i).unwrap_or(""));
        }
        match ch {
            '\t' => out.extend_from_slice(tab),
            '\r' => out.extend_from_slice(br),
            _ if !prev_cr => out.extend_from_slice(br),
            _ => {}
        }
        prev_cr = ch == '\r';
        start = i + 1;
    }
    esc_into(out, text.get(start..).unwrap_or(""));
}

pub(crate) fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(rest.get(..i).unwrap_or(""));
        let tail = rest.get(i..).unwrap_or("");
        if let Some(semi) = tail.find(';').filter(|s| *s <= 10) {
            let ent = tail.get(1..semi).unwrap_or("");
            let rep = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                e => e
                    .strip_prefix("#x")
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| e.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32),
            };
            if let Some(c) = rep {
                out.push(c);
                rest = tail.get(semi + 1..).unwrap_or("");
                continue;
            }
        }
        out.push('&');
        rest = tail.get(1..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

/// What a part needs compiled: where `{` appears at all.
fn classify(local: &[u8]) -> N {
    match local {
        b"body" => N::Body,
        b"p" => N::P,
        b"r" => N::R,
        b"t" => N::T,
        b"tbl" => N::Tbl,
        b"tr" => N::Tr,
        b"tc" => N::Tc,
        b"sdtContent" => N::SdtContent,
        b"txbxContent" => N::Txbx,
        b"hyperlink" => N::Hyperlink,
        b"ins" | b"moveTo" => N::Ins,
        b"smartTag" => N::SmartTag,
        b"fldSimple" => N::FldSimple,
        b"customXml" => N::CustomXml,
        b"hdr" => N::Hdr,
        b"ftr" => N::Ftr,
        b"footnote" => N::Footnote,
        b"endnote" => N::Endnote,
        b"footnotes" => N::Footnotes,
        b"endnotes" => N::Endnotes,
        b"comment" => N::Comment,
        b"rPr" => N::RPr,
        _ => N::Other,
    }
}

struct Compiler<'a> {
    budget: &'a mut Budget,
    src: &'a [u8],
    part: &'a str,
    pfx: String,
    elems: Vec<Elem>,
    occs: Vec<Occ>,
    edits: Vec<Edit>,
    infos: HashMap<u32, ParaInfo>,
    arena: Vec<u8>,
    vars: Vec<VarSpec>,
    conds: Vec<Cond>,
    paths: Vec<Path>,
    blocks: Vec<Block>,
    preserve_done: HashSet<u32>,
    names: Vec<String>,
    has_images: bool,
}

impl Compiler<'_> {
    fn lit(&mut self, s: &[u8]) -> (u32, u32) {
        let a = u(self.arena.len());
        self.arena.extend_from_slice(s);
        (a, u(self.arena.len()))
    }

    fn el(&self, i: u32) -> Option<&Elem> {
        self.elems.get(i as usize)
    }

    fn chain(&self, mut i: u32) -> Vec<u32> {
        let mut v = Vec::new();
        while let Some(e) = self.el(i) {
            v.push(i);
            i = e.parent;
        }
        v.reverse();
        v
    }

    /// Pass 1: the elements and the paragraphs' text nodes; tags found at the end of each paragraph.
    fn scan(&mut self) -> Result<()> {
        let src = self.src;
        let mut rd = Reader::from_reader(src);
        let mut stack: Vec<u32> = Vec::new();
        let mut paras: Vec<ParaCtx> = Vec::new();
        let mut para_n = 0u32;
        let mut t_start = (0u32, 0u32);
        let mut first = true;
        let bad = |e: quick_xml::Error, at: usize| {
            invalid(format!("{}: malformed XML near byte {at} ({e})", ""))
        };
        loop {
            let before = rd.buffer_position() as usize;
            let ev = rd.read_event().map_err(|e| bad(e, before))?;
            let after = rd.buffer_position() as usize;
            match ev {
                Event::Eof => break,
                Event::DocType(_) => {
                    return Err(invalid(format!("{}: a DOCTYPE is not allowed", self.part)))
                }
                Event::Start(ref e) | Event::Empty(ref e) => {
                    let empty = matches!(ev, Event::Empty(_));
                    if first {
                        first = false;
                        self.find_prefix(e)?;
                    }
                    let q = e.name();
                    let qn = q.into_inner().as_bytes();
                    let (prefix, local) = match qn.iter().position(|b| *b == b':') {
                        Some(i) => (
                            qn.get(..i).unwrap_or_default(),
                            qn.get(i + 1..).unwrap_or_default(),
                        ),
                        None => (&b""[..], qn),
                    };
                    let name = if prefix == self.pfx.as_bytes() {
                        classify(local)
                    } else {
                        N::Other
                    };
                    let parent = stack.last().copied().unwrap_or(NONE);
                    let parent_name = self.el(parent).map(|p| p.name);
                    if self.budget.elems == 0 {
                        return Err(too_big(self.part, "too many XML elements"));
                    }
                    self.budget.elems -= 1;
                    let id = u(self.elems.len());
                    self.elems.push(Elem {
                        parent,
                        name,
                        start: u(before),
                        end: if empty { u(after) } else { NONE },
                        rpr: (NONE, NONE),
                    });
                    // Barriers: what a run holds besides its properties and text.
                    if parent_name == Some(N::R) && name != N::RPr && name != N::T {
                        if let Some(pc) = paras.last_mut() {
                            pc.nodes.push(TNode {
                                src: (0, 0),
                                tstart: (0, 0),
                                elem: id,
                                barrier: true,
                            });
                        }
                    }
                    if name == N::RPr && parent_name == Some(N::R) && empty {
                        if let Some(p) = self.elems.get_mut(parent as usize) {
                            p.rpr = (u(before), u(after));
                        }
                    }
                    if !empty {
                        if stack.len() >= MAX_DEPTH {
                            return Err(invalid(format!(
                                "{}: elements nested more than {MAX_DEPTH} deep",
                                self.part
                            )));
                        }
                        stack.push(id);
                        match name {
                            N::T => t_start = (u(before), u(after)),
                            N::P => {
                                para_n += 1;
                                paras.push(ParaCtx {
                                    elem: id,
                                    ordinal: para_n,
                                    nodes: Vec::new(),
                                    brace: false,
                                });
                            }
                            _ => {}
                        }
                    } else if name == N::P {
                        para_n += 1;
                    }
                }
                Event::End(_) => {
                    let Some(id) = stack.pop() else {
                        return Err(invalid(format!("{}: unbalanced XML", self.part)));
                    };
                    let (name, parent, start) = match self.el(id) {
                        Some(e) => (e.name, e.parent, e.start),
                        None => continue,
                    };
                    if let Some(e) = self.elems.get_mut(id as usize) {
                        e.end = u(after);
                    }
                    match name {
                        N::T => {
                            let text = (t_start.1, u(before));
                            if let Some(pc) = paras.last_mut() {
                                if g(src, text.0, text.1)
                                    .iter()
                                    .any(|b| *b == b'{' || *b == b'}')
                                {
                                    pc.brace = true;
                                }
                                pc.nodes.push(TNode {
                                    src: text,
                                    tstart: t_start,
                                    elem: id,
                                    barrier: false,
                                });
                            }
                        }
                        N::RPr => {
                            if self.el(parent).map(|p| p.name) == Some(N::R) {
                                if let Some(p) = self.elems.get_mut(parent as usize) {
                                    p.rpr = (start, u(after));
                                }
                            }
                        }
                        N::P => {
                            if let Some(pc) = paras.pop() {
                                if pc.brace {
                                    self.analyze(pc)?;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        if !stack.is_empty() {
            return Err(invalid(format!(
                "{}: the XML ends inside an element",
                self.part
            )));
        }
        Ok(())
    }

    fn find_prefix(&mut self, e: &quick_xml::events::BytesStart) -> Result<()> {
        let mut found = None;
        for a in e.attributes().flatten() {
            let key = a.key.into_inner();
            let val = a.value.to_string();
            if val.starts_with("http://purl.oclc.org/ooxml/") {
                return Err(Error::Invalid(format!(
                    "{}: Strict Open XML is not supported for templates (save the file as a regular Word document)",
                    self.part
                )));
            }
            if val == W_URI {
                if key == "xmlns" {
                    found = Some(String::new());
                } else if let Some(p) = key.strip_prefix("xmlns:") {
                    found = Some(p.to_string());
                }
            }
        }
        self.pfx = found.unwrap_or_else(|| "w".into());
        Ok(())
    }

    /// Placeholders of one paragraph.
    fn analyze(&mut self, pc: ParaCtx) -> Result<()> {
        let src = self.src;
        let mut cat: Vec<u8> = Vec::new();
        // (offset in cat, offset in the source, length)
        let mut segs: Vec<(usize, u32, usize, usize)> = Vec::new();
        for (i, n) in pc.nodes.iter().enumerate() {
            if n.barrier {
                cat.push(1);
            } else {
                let off = cat.len();
                let t = g(src, n.src.0, n.src.1);
                cat.extend_from_slice(t);
                segs.push((off, n.src.0, t.len(), i));
            }
        }
        if !cat.windows(2).any(|w| w == b"{{") {
            // A lone brace is plain text; only a pair can start a placeholder.
            return Ok(());
        }
        let plain_text =
            String::from_utf8_lossy(&cat.iter().copied().filter(|b| *b != 1).collect::<Vec<u8>>())
                .into_owned();
        let loc: Arc<str> = format!(
            "{}, paragraph {}: \"{}\"",
            self.part,
            pc.ordinal,
            snippet(&unescape(&plain_text))
        )
        .into();
        // `segs` is sorted by offset: look up with a binary search.
        let at = |cat_i: usize| -> Option<(usize, u32)> {
            let k = segs.partition_point(|(o, _, l, _)| o + l <= cat_i);
            segs.get(k)
                .filter(|(o, _, l, _)| cat_i >= *o && cat_i < o + l)
                .map(|(o, s, _, ni)| (*ni, s + u(cat_i - o)))
        };
        let mut covered = vec![false; cat.len()];
        let mut i = 0;
        let mut ntags = 0u32;
        let mut touched: Vec<usize> = Vec::new();
        while i + 1 < cat.len() {
            if cat.get(i) != Some(&b'{') || cat.get(i + 1) != Some(&b'{') {
                i += 1;
                continue;
            }
            if i > 0 && cat.get(i - 1) == Some(&b'\\') {
                if let Some((ni, sp)) = at(i - 1) {
                    self.edits.push(Edit {
                        pos: sp,
                        end: sp + 1,
                        grp: 1,
                        ord: 0,
                        ek: Ek::Delete,
                    });
                    touched.push(ni);
                    if let Some(c) = covered.get_mut(i - 1) {
                        *c = true;
                    }
                }
                i += 2;
                continue;
            }
            let mut j = i + 2;
            let close = loop {
                match (cat.get(j), cat.get(j + 1)) {
                    (Some(b'}'), Some(b'}')) => break Some(j),
                    (Some(1), _) => break None,
                    (Some(_), _) => j += 1,
                    (None, _) => break None,
                }
            };
            let Some(j) = close else {
                return Err(invalid(format!(
                    "{}: a `{{{{` is never closed, or a tab, picture or field mark interrupts the placeholder",
                    loc
                )));
            };
            let whole_raw = cat.get(i..j + 2).unwrap_or_default();
            let inner = unescape(&String::from_utf8_lossy(
                cat.get(i + 2..j).unwrap_or_default(),
            ));
            let whole = unescape(&String::from_utf8_lossy(whole_raw));
            let tag = parse_tag(&inner)
                .map_err(|m| invalid(format!("{{{{{}}}}} in {loc}: {m}", inner.trim())))?;
            let mut pieces = Vec::new();
            let first_seg = segs.partition_point(|(o, _, l, _)| o + l <= i);
            for (o, s, l, ni) in segs.iter().skip(first_seg) {
                if *o >= j + 2 {
                    break;
                }
                let a = i.max(*o);
                let b = (j + 2).min(o + l);
                if a < b {
                    pieces.push((s + u(a - o), s + u(b - o)));
                    touched.push(*ni);
                }
            }
            for c in covered.iter_mut().take(j + 2).skip(i) {
                *c = true;
            }
            let (first_node, pos) =
                at(i).ok_or_else(|| invalid("internal: placeholder outside text"))?;
            let t_elem = pc.nodes.get(first_node).map_or(NONE, |n| n.elem);
            for p in &pieces {
                self.edits.push(Edit {
                    pos: p.0,
                    end: p.1,
                    grp: 1,
                    ord: 0,
                    ek: Ek::Delete,
                });
            }
            if self.budget.tags == 0 {
                return Err(too_big(self.part, "too many placeholders"));
            }
            self.budget.tags -= 1;
            self.occs.push(Occ {
                tag,
                whole,
                pos,
                t_elem,
                loc: Arc::clone(&loc),
            });
            ntags += 1;
            i = j + 2;
        }
        // Text nodes that lose or gain text need `xml:space="preserve"`.
        touched.sort_unstable();
        touched.dedup();
        for ni in touched {
            if let Some(n) = pc.nodes.get(ni) {
                if !self.preserve_done.insert(n.elem) {
                    continue;
                }
                let tag = g(src, n.tstart.0, n.tstart.1);
                if !String::from_utf8_lossy(tag).contains("preserve") {
                    let l = self.lit(format!("<{}:t xml:space=\"preserve\">", self.pfx).as_bytes());
                    self.edits.push(Edit {
                        pos: n.tstart.0,
                        end: n.tstart.1,
                        grp: 1,
                        ord: 1,
                        ek: Ek::Lit(l.0, l.1),
                    });
                }
            }
        }
        let other = cat
            .iter()
            .zip(covered.iter())
            .any(|(b, c)| !*c && !matches!(b, b' ' | b'\t' | b'\r' | b'\n'));
        let info = self.infos.entry(pc.elem).or_default();
        info.other_text = other;
        info.tags = ntags;
        Ok(())
    }

    fn ops_len_hint(&self, ops: &[Op]) -> usize {
        std::mem::size_of_val(ops)
    }

    fn name(&self, i: u32) -> N {
        self.el(i).map_or(N::Other, |e| e.name)
    }

    fn path_idx(&mut self, p: &Path) -> u32 {
        self.paths.push(p.clone());
        u(self.paths.len() - 1)
    }

    fn cond_idx(&mut self, c: &Cond) -> u32 {
        self.conds.push(c.clone());
        u(self.conds.len() - 1)
    }

    /// Pass 2: match the block tags, decide where each operation goes, and build the edits.
    fn plan(&mut self) -> Result<()> {
        self.occs.sort_by_key(|o| o.pos);
        struct Open {
            occ: usize,
            block: usize,
            else_occ: Option<usize>,
            name: String,
            depth: usize,
        }
        let mut stack: Vec<Open> = Vec::new();
        // (open, else, close) occurrence indices per matched block, with its kind.
        let mut matched: Vec<Matched> = Vec::new();
        let mut var_ops: Vec<(usize, u32)> = Vec::new();
        let occs = std::mem::take(&mut self.occs);
        for (idx, o) in occs.iter().enumerate() {
            match &o.tag {
                Tag::Var(e) | Tag::Image(e) => {
                    let is_img = matches!(o.tag, Tag::Image(_));
                    if is_img {
                        self.has_images = true;
                    }
                    self.vars.push(VarSpec {
                        expr: e.clone(),
                        source: o.whole.clone(),
                        loc: Arc::clone(&o.loc),
                    });
                    self.note_name(
                        &e.path,
                        &stack.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
                    );
                    var_ops.push((idx, u(self.vars.len() - 1)));
                }
                Tag::Comment => {}
                Tag::OpenLoop(_) | Tag::OpenIf(_) | Tag::OpenNot(_) => {
                    let (kind, name) = match &o.tag {
                        Tag::OpenLoop(p) => {
                            let pi = self.path_idx(p);
                            (BKind::Loop(pi), p.text.clone())
                        }
                        Tag::OpenIf(c) => {
                            let ci = self.cond_idx(c);
                            (
                                BKind::If {
                                    cond: ci,
                                    neg: false,
                                },
                                c.path.text.clone(),
                            )
                        }
                        Tag::OpenNot(c) => {
                            let ci = self.cond_idx(c);
                            (
                                BKind::If {
                                    cond: ci,
                                    neg: true,
                                },
                                c.path.text.clone(),
                            )
                        }
                        _ => continue,
                    };
                    let outer: Vec<String> = stack.iter().map(|s| s.name.clone()).collect();
                    match &o.tag {
                        Tag::OpenLoop(p) => self.note_name(p, &outer),
                        Tag::OpenIf(c) | Tag::OpenNot(c) => self.note_name(&c.path, &outer),
                        _ => {}
                    }
                    if self.blocks.len() >= MAX_BLOCKS {
                        return Err(invalid(format!(
                            "{}: more than {MAX_BLOCKS} blocks in one part",
                            self.part
                        )));
                    }
                    if stack.len() >= super::MAX_TAG_DEPTH {
                        return Err(invalid(format!(
                            "{{{{{}}}}} in {}: blocks nested more than {} deep",
                            o.whole.trim_matches(|c| c == '{' || c == '}'),
                            o.loc,
                            super::MAX_TAG_DEPTH
                        )));
                    }
                    self.blocks.push(Block {
                        kind,
                        open_idx: 0,
                        else_idx: NONE,
                        close_idx: 0,
                    });
                    stack.push(Open {
                        occ: idx,
                        block: self.blocks.len() - 1,
                        else_occ: None,
                        name,
                        depth: stack.len() + 1,
                    });
                }
                Tag::Else => {
                    let Some(top) = stack.last_mut() else {
                        return Err(invalid(format!(
                            "{} outside any block, in {}",
                            o.whole, o.loc
                        )));
                    };
                    if top.else_occ.is_some() {
                        return Err(invalid(format!(
                            "a second {} in the block opened at {}",
                            o.whole,
                            occs.get(top.occ).map_or("?".into(), |x| x.loc.to_string())
                        )));
                    }
                    top.else_occ = Some(idx);
                }
                Tag::Close(name) => {
                    let Some(top) = stack.pop() else {
                        return Err(invalid(format!(
                            "{} closes nothing: there is no open block before it, in {}",
                            o.whole, o.loc
                        )));
                    };
                    if let Some(n) = name {
                        if *n != top.name {
                            let oloc = occs
                                .get(top.occ)
                                .map_or(String::new(), |x| x.loc.to_string());
                            return Err(invalid(format!(
                                "{} in {} does not match the open block {} ({}): close the inner block first",
                                o.whole,
                                o.loc,
                                occs.get(top.occ).map_or("", |x| x.whole.as_str()),
                                oloc
                            )));
                        }
                    }
                    let kind = self.blocks.get(top.block).map(|b| b.kind);
                    if let Some(kind) = kind {
                        matched.push((
                            top.occ,
                            top.else_occ,
                            idx,
                            kind,
                            top.block,
                            top.depth as i64,
                        ));
                    }
                }
            }
        }
        if let Some(top) = stack.last() {
            let x = occs.get(top.occ);
            return Err(invalid(format!(
                "{} in {} is never closed (add {{{{/{}}}}} after it)",
                x.map_or("", |x| x.whole.as_str()),
                x.map_or(String::new(), |x| x.loc.to_string()),
                top.name
            )));
        }
        self.anchor(&occs, &matched)?;
        // Variables.
        for (idx, vi) in var_ops {
            let Some(o) = occs.get(idx) else { continue };
            let is_img = matches!(o.tag, Tag::Image(_));
            let split = if is_img { None } else { self.rtl_variant(o) };
            self.edits.push(Edit {
                pos: o.pos,
                end: o.pos,
                grp: 0,
                ord: idx as i64,
                ek: match (is_img, split) {
                    (true, _) => Ek::Image(vi),
                    (false, Some((before, after))) => Ek::VarRtl {
                        var: vi,
                        before,
                        after,
                    },
                    (false, None) => Ek::Var(vi),
                },
            });
        }
        self.occs = occs;
        Ok(())
    }

    fn note_name(&mut self, p: &Path, outer: &[String]) {
        if !matches!(p.base, Base::Scope | Base::Root) {
            return;
        }
        let name = match (outer.last(), &p.base) {
            (Some(l), Base::Scope) => format!("{l}[].{}", p.text),
            _ => p.text.clone(),
        };
        self.names.push(name);
    }

    /// For a variable in a run without `rtl`: what closes the run and opens one with right-to-left properties
    /// (and what closes that and goes back), used when the value is right to left. The literal text around
    /// the placeholder keeps the properties it had.
    fn rtl_variant(&mut self, o: &Occ) -> Option<((u32, u32), (u32, u32))> {
        let t = self.el(o.t_elem)?;
        let run = t.parent;
        if self.name(run) != N::R {
            return None;
        }
        let r = self.el(run)?;
        let rpr = r.rpr;
        let p = self.pfx.clone();
        let (plain_rpr, rtl_rpr) = if rpr.0 == NONE {
            (String::new(), format!("<{p}:rPr><{p}:rtl/></{p}:rPr>"))
        } else {
            let s = String::from_utf8_lossy(g(self.src, rpr.0, rpr.1)).into_owned();
            if s.contains(&format!("<{p}:rtl")) {
                return None;
            }
            // `<w:b/>` and `<w:b w:val="1"/>` are on, `<w:b w:val="0"/>` is off.
            let on = |n: &str| -> Option<String> {
                for pat in [format!("<{p}:{n}/>"), format!("<{p}:{n} ")] {
                    if let Some(i) = s.find(&pat) {
                        let tag = s
                            .get(i..)
                            .and_then(|t| t.find('>').and_then(|e| t.get(..=e)))?;
                        let val = tag.split("val=\"").nth(1).and_then(|v| v.split('"').next());
                        return match val {
                            None => Some(String::new()),
                            Some("0" | "false" | "off") => None,
                            Some(v) => Some(format!(" {p}:val=\"{v}\"")),
                        };
                    }
                }
                None
            };
            let has =
                |n: &str| s.contains(&format!("<{p}:{n}/>")) || s.contains(&format!("<{p}:{n} "));
            // What the run needs to be right to left: the complex-script twins of bold, italic and size.
            let mut add: Vec<(&str, String)> = vec![("rtl", format!("<{p}:rtl/>"))];
            if !has("bCs") {
                if let Some(v) = on("b") {
                    add.push(("bCs", format!("<{p}:bCs{v}/>")));
                }
            }
            if !has("iCs") {
                if let Some(v) = on("i") {
                    add.push(("iCs", format!("<{p}:iCs{v}/>")));
                }
            }
            if !has("szCs") {
                if let Some(i) = s.find(&format!("<{p}:sz ")) {
                    let tail = s.get(i..).unwrap_or("");
                    if let Some(v) = tail.find("val=\"").and_then(|k| {
                        let rest = tail.get(k + 5..).unwrap_or("");
                        rest.find('"').map(|e| rest.get(..e).unwrap_or(""))
                    }) {
                        add.push(("szCs", format!("<{p}:szCs {p}:val=\"{v}\"/>")));
                    }
                }
            }
            (s.clone(), add_to_rpr(&s, &p, &add)?)
        };
        let before = self.lit(
            format!("</{p}:t></{p}:r><{p}:r>{rtl_rpr}<{p}:t xml:space=\"preserve\">").as_bytes(),
        );
        let after = self.lit(
            format!("</{p}:t></{p}:r><{p}:r>{plain_rpr}<{p}:t xml:space=\"preserve\">").as_bytes(),
        );
        Some((before, after))
    }

    /// Where the operations of each block go.
    fn anchor(&mut self, occs: &[Occ], matched: &[Matched]) -> Result<()> {
        struct A {
            block: usize,
            // (position, element hoisted at) for open, else, close
            open: (u32, u32),
            els: Option<(u32, u32)>,
            close: (u32, u32),
            guard: Option<(u32, u32)>,
            occ: (i64, i64, i64),
        }
        let mut anchors: Vec<(A, [u32; 3])> = Vec::new();
        // Rows of each table, for the guard.
        let mut tbl_rows: HashMap<u32, (u32, u32)> = HashMap::new();
        if !matched.is_empty() {
            for (i, e) in self.elems.iter().enumerate() {
                if e.name == N::Tr {
                    let ent = tbl_rows.entry(e.parent).or_insert((u(i), u(i)));
                    ent.1 = u(i);
                }
            }
        }
        for (oi, ei, ci, kind, block, _depth) in matched.iter() {
            let (Some(o), Some(c)) = (occs.get(*oi), occs.get(*ci)) else {
                continue;
            };
            let chain_o = self.chain(o.t_elem);
            let chain_c = self.chain(c.t_elem);
            let mut k = 0;
            while let (Some(a), Some(b)) = (chain_o.get(k), chain_c.get(k)) {
                if a != b {
                    break;
                }
                k += 1;
            }
            if k == 0 {
                return Err(invalid(format!(
                    "{} in {} and {} in {} are not in the same part of the document",
                    o.whole, o.loc, c.whole, c.loc
                )));
            }
            let lca = chain_o.get(k - 1).copied().unwrap_or(NONE);
            let lname = self.name(lca);
            let ao = chain_o.get(k).copied();
            let ac = chain_c.get(k).copied();
            let else_occ = ei.and_then(|e| occs.get(e));
            let sdt_blocky =
                |me: &Self, a: Option<u32>| a.is_some_and(|a| matches!(me.name(a), N::P | N::Tbl));
            let block_level = matches!(
                lname,
                N::Body
                    | N::Tc
                    | N::Hdr
                    | N::Ftr
                    | N::Footnote
                    | N::Endnote
                    | N::Footnotes
                    | N::Endnotes
                    | N::Comment
                    | N::Txbx
            ) || (lname == N::SdtContent && sdt_blocky(self, ao));
            let inline_ok = matches!(
                lname,
                N::P | N::R
                    | N::T
                    | N::Hyperlink
                    | N::Ins
                    | N::SmartTag
                    | N::FldSimple
                    | N::CustomXml
                    | N::SdtContent
            );
            let a;
            let mut ids = [NONE; 3];
            if block_level {
                let (Some(ao), Some(ac)) = (ao, ac) else {
                    return Err(invalid(format!(
                        "{} in {}: cannot place the block",
                        o.whole, o.loc
                    )));
                };
                ids = [
                    ao,
                    else_occ.map_or(NONE, |e| {
                        self.chain(e.t_elem).get(k).copied().unwrap_or(NONE)
                    }),
                    ac,
                ];
                a = A {
                    block: *block,
                    open: (0, ao),
                    els: if else_occ.is_some() {
                        Some((0, ids[1]))
                    } else {
                        None
                    },
                    close: (0, ac),
                    occ: (*oi as i64, ei.map_or(0, |e| e as i64), *ci as i64),
                    guard: None,
                };
            } else if lname == N::Tbl {
                let (Some(ao), Some(ac)) = (ao, ac) else {
                    return Err(invalid(format!(
                        "{} in {}: cannot place the block",
                        o.whole, o.loc
                    )));
                };
                if self.name(ao) != N::Tr || self.name(ac) != N::Tr {
                    return Err(invalid(format!(
                        "{} in {}: a block in a table must start and end in a row",
                        o.whole, o.loc
                    )));
                }
                let ae = else_occ.map(|e| self.chain(e.t_elem).get(k).copied().unwrap_or(NONE));
                ids = [ao, ae.unwrap_or(NONE), ac];
                let whole = tbl_rows
                    .get(&lca)
                    .is_some_and(|(f, l)| *f == ao && *l == ac);
                a = A {
                    block: *block,
                    open: (self.el(ao).map_or(0, |e| e.start), ao),
                    els: ae.map(|e| (self.el(e).map_or(0, |x| x.start), e)),
                    close: (self.el(ac).map_or(0, |e| e.end), ac),
                    occ: (*oi as i64, ei.map_or(0, |e| e as i64), *ci as i64),
                    guard: if whole && else_occ.is_none() {
                        self.el(lca).map(|t| (t.start, t.end))
                    } else {
                        None
                    },
                };
            } else if lname == N::Tr {
                if else_occ.is_some() {
                    return Err(invalid(format!(
                        "{} in {}: {{{{else}}}} is not supported in a block that sits in one table row",
                        else_occ.map_or("", |e| e.whole.as_str()),
                        o.loc
                    )));
                }
                let Some(row) = self.el(lca) else { continue };
                let tbl = row.parent;
                // A table with no other row has nothing left when the block shows nothing.
                let only_row = tbl_rows
                    .get(&tbl)
                    .is_some_and(|(f, l)| *f == lca && *l == lca);
                a = A {
                    block: *block,
                    open: (row.start, lca),
                    els: None,
                    close: (row.end, lca),
                    guard: if only_row {
                        self.el(tbl).map(|t| (t.start, t.end))
                    } else {
                        None
                    },
                    occ: (*oi as i64, ei.map_or(0, |e| e as i64), *ci as i64),
                };
                ids = [lca, NONE, lca];
            } else if inline_ok {
                // Both ends must sit in the same kind of element chain, or repeating the text between them
                // would produce broken XML.
                let sig = |me: &Self, ch: &[u32]| -> Vec<N> {
                    ch.iter().skip(k).map(|i| me.name(*i)).collect()
                };
                let so = sig(self, &chain_o);
                if so != sig(self, &chain_c) {
                    return Err(invalid(format!(
                        "{} in {} and {} in {} are not at the same level: one is inside a link, field, revision or other element the other is not in; move them next to each other",
                        o.whole, o.loc, c.whole, c.loc
                    )));
                }
                if let Some(e) = else_occ {
                    let ce = self.chain(e.t_elem);
                    if sig(self, &ce) != so {
                        return Err(invalid(format!(
                            "{} in {} is not at the same level as its block",
                            e.whole, e.loc
                        )));
                    }
                }
                a = A {
                    block: *block,
                    open: (o.pos, NONE),
                    els: else_occ.map(|e| (e.pos, NONE)),
                    close: (c.pos, NONE),
                    occ: (*oi as i64, ei.map_or(0, |e| e as i64), *ci as i64),
                    guard: None,
                };
            } else {
                return Err(invalid(format!(
                    "{} in {} and {} in {} are in different places the block cannot span (for example two text boxes or a picture); put both tags in the same paragraph, or in paragraphs of the same body, cell or text box",
                    o.whole, o.loc, c.whole, c.loc
                )));
            }
            let _ = kind;
            anchors.push((a, ids));
        }
        // Paragraphs that only hold control tags and are hoisted over disappear.
        for (a, ids) in &anchors {
            for id in ids {
                if *id != NONE && self.name(*id) == N::P && a.open.1 != NONE {
                    self.infos.entry(*id).or_default().hoisted += 1;
                }
            }
        }
        // Last block child of each cell: the cell must end with a paragraph.
        let mut tc_last: HashMap<u32, u32> = HashMap::new();
        for (i, e) in self.elems.iter().enumerate() {
            if matches!(e.name, N::P | N::Tbl)
                && self.elems.get(e.parent as usize).map(|p| p.name) == Some(N::Tc)
            {
                tc_last.insert(e.parent, u(i));
            }
        }
        let mut standalone: HashSet<u32> = HashSet::new();
        let ids: Vec<u32> = self.infos.keys().copied().collect();
        for id in ids {
            let Some(info) = self.infos.get(&id) else {
                continue;
            };
            let parent = self.el(id).map_or(NONE, |e| e.parent);
            let in_tc_last = self.name(parent) == N::Tc && tc_last.get(&parent) == Some(&id);
            if info.hoisted > 0 && info.hoisted == info.tags && !info.other_text && !in_tc_last {
                standalone.insert(id);
            }
        }
        for id in &standalone {
            if let Some(e) = self.el(*id) {
                let (s, en) = (e.start, e.end);
                self.edits.push(Edit {
                    pos: s,
                    end: en,
                    grp: 1,
                    ord: 0,
                    ek: Ek::Delete,
                });
            }
        }
        for (a, _) in anchors {
            let sa = |i: u32| standalone.contains(&i);
            let pos_of = |me: &Self, which: usize, (p, el): (u32, u32)| -> u32 {
                if el == NONE || p != 0 {
                    return p;
                }
                let Some(e) = me.el(el) else { return p };
                match (which, sa(el)) {
                    (0, true) => e.end,
                    (0, false) => e.start,
                    (2, true) => e.start,
                    (2, false) => e.end,
                    _ => e.start,
                }
            };
            let open_pos = pos_of(self, 0, a.open);
            let close_pos = pos_of(self, 2, a.close);
            let else_pos = a.els.map(|x| pos_of(self, 1, x));
            self.edits.push(Edit {
                pos: open_pos,
                end: open_pos,
                grp: 0,
                ord: a.occ.0,
                ek: Ek::Ctl(Role::Open, u(a.block)),
            });
            self.edits.push(Edit {
                pos: close_pos,
                end: close_pos,
                grp: 0,
                ord: a.occ.2,
                ek: Ek::Ctl(Role::Close, u(a.block)),
            });
            if let Some(ep) = else_pos {
                if let Some(b) = self.blocks.get_mut(a.block) {
                    b.else_idx = 0;
                }
                self.edits.push(Edit {
                    pos: ep,
                    end: ep,
                    grp: 0,
                    ord: a.occ.1,
                    ek: Ek::Ctl(Role::Else, u(a.block)),
                });
            }
            if let Some((ts, te)) = a.guard {
                // A table with no row left is not a table: show it only when the block shows anything.
                if let Some(b) = self.blocks.get(a.block) {
                    let kind = match b.kind {
                        BKind::Loop(p) => {
                            let path = self.paths.get(p as usize).cloned();
                            path.map(|path| BKind::If {
                                cond: {
                                    self.conds.push(Cond { path, test: None });
                                    u(self.conds.len() - 1)
                                },
                                neg: false,
                            })
                        }
                        k @ BKind::If { .. } => Some(k),
                    };
                    if let Some(kind) = kind {
                        self.blocks.push(Block {
                            kind,
                            open_idx: 0,
                            else_idx: NONE,
                            close_idx: 0,
                        });
                        let gb = u(self.blocks.len() - 1);
                        self.edits.push(Edit {
                            pos: ts,
                            end: ts,
                            grp: 0,
                            ord: a.occ.0,
                            ek: Ek::Ctl(Role::Open, gb),
                        });
                        self.edits.push(Edit {
                            pos: te,
                            end: te,
                            grp: 0,
                            ord: a.occ.2,
                            ek: Ek::Ctl(Role::Close, gb),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    /// Apply the edits to the original bytes.
    fn flatten(&mut self) -> Result<Vec<Op>> {
        let mut edits = std::mem::take(&mut self.edits);
        edits.sort_by_key(|e| (e.pos, e.grp, e.ord));
        let mut ops: Vec<Op> = Vec::new();
        let mut cursor = 0u32;
        let mut loop_depth = 0i32;
        let src = self.src;
        let flush_raw = |me: &Self, ops: &mut Vec<Op>, a: u32, b: u32, in_loop: bool| {
            if a >= b {
                return;
            }
            let bytes = g(src, a, b);
            let ids = in_loop && needs_ids(bytes);
            // Merge into the previous raw span when they touch.
            ops.push(if ids { Op::RawIds(a, b) } else { Op::Raw(a, b) });
            let _ = me;
        };
        // Source spans become arena spans: the arena starts with the source.
        let lits_base = u(src.len());
        let mut arena_src = std::mem::take(&mut self.arena);
        let mut full = Vec::with_capacity(src.len() + arena_src.len());
        full.extend_from_slice(src);
        full.append(&mut arena_src);
        let shift = |x: (u32, u32)| (x.0 + lits_base, x.1 + lits_base);
        for e in edits {
            if e.pos < cursor {
                if matches!(e.ek, Ek::Delete | Ek::Lit(..)) {
                    cursor = cursor.max(e.end);
                    continue;
                }
                return Err(invalid(format!(
                    "{}: a placeholder sits inside text that is removed with its block",
                    self.part
                )));
            }
            flush_raw(self, &mut ops, cursor, e.pos, loop_depth > 0);
            cursor = e.pos;
            match e.ek {
                Ek::Delete => {}
                Ek::Lit(a, b) => {
                    let (a, b) = shift((a, b));
                    ops.push(Op::Raw(a, b));
                }
                Ek::Var(v) => ops.push(Op::Text(v)),
                Ek::VarRtl { var, before, after } => ops.push(Op::TextRtl {
                    var,
                    before: shift(before),
                    after: shift(after),
                }),
                Ek::Image(v) => ops.push(Op::Image(v)),
                Ek::Ctl(role, bi) => {
                    let Some(b) = self.blocks.get_mut(bi as usize) else {
                        continue;
                    };
                    let at = u(ops.len());
                    match (role, b.kind) {
                        (Role::Open, BKind::Loop(path)) => {
                            b.open_idx = at;
                            loop_depth += 1;
                            ops.push(Op::Loop {
                                path,
                                end: 0,
                                else_at: NONE,
                            });
                        }
                        (Role::Open, BKind::If { cond, neg }) => {
                            b.open_idx = at;
                            ops.push(Op::If { cond, neg, no: 0 });
                        }
                        (Role::Else, _) => {
                            b.else_idx = at;
                            ops.push(Op::Else {
                                end: 0,
                                loop_start: NONE,
                            });
                        }
                        (Role::Close, BKind::Loop(_)) => {
                            b.close_idx = at;
                            loop_depth -= 1;
                            ops.push(Op::EndLoop { start: 0 });
                        }
                        (Role::Close, BKind::If { .. }) => {
                            b.close_idx = at;
                            ops.push(Op::EndIf);
                        }
                    }
                }
            }
            cursor = cursor.max(e.end);
        }
        flush_raw(self, &mut ops, cursor, u(src.len()), loop_depth > 0);
        for b in &self.blocks {
            let (o, el, c) = (b.open_idx as usize, b.else_idx, b.close_idx);
            match b.kind {
                BKind::Loop(_) => {
                    if let Some(Op::Loop { end, else_at, .. }) = ops.get_mut(o) {
                        *end = c;
                        *else_at = el;
                    }
                    if let Some(Op::EndLoop { start }) = ops.get_mut(c as usize) {
                        *start = u(o);
                    }
                    if el != NONE {
                        if let Some(Op::Else { end, loop_start }) = ops.get_mut(el as usize) {
                            *end = c;
                            *loop_start = u(o);
                        }
                    }
                }
                BKind::If { .. } => {
                    if let Some(Op::If { no, .. }) = ops.get_mut(o) {
                        *no = if el != NONE { el + 1 } else { c };
                    }
                    if el != NONE {
                        if let Some(Op::Else { end, .. }) = ops.get_mut(el as usize) {
                            *end = c;
                        }
                    }
                }
            }
        }
        self.arena = full;
        Ok(ops)
    }
}

/// The order of the children of `rPr` in the schema (a validator and Word's strict readers care).
const RPR_ORDER: [&str; 38] = [
    "rStyle",
    "rFonts",
    "b",
    "bCs",
    "i",
    "iCs",
    "caps",
    "smallCaps",
    "strike",
    "dstrike",
    "outline",
    "shadow",
    "emboss",
    "imprint",
    "noProof",
    "snapToGrid",
    "vanish",
    "webHidden",
    "color",
    "spacing",
    "w",
    "kern",
    "position",
    "sz",
    "szCs",
    "highlight",
    "u",
    "effect",
    "bdr",
    "shd",
    "fitText",
    "vertAlign",
    "rtl",
    "cs",
    "em",
    "lang",
    "eastAsianLayout",
    "specVanish",
];

/// `rPr` with the elements added, each in its place. `None` when its children cannot be read.
fn add_to_rpr(rpr: &str, p: &str, add: &[(&str, String)]) -> Option<String> {
    let rank = |n: &str| RPR_ORDER.iter().position(|x| *x == n).unwrap_or(usize::MAX);
    let (open, inner) = if let Some(head) = rpr.strip_suffix("/>") {
        (head.trim_end().to_string() + ">", String::new())
    } else {
        let gt = rpr.find('>')?;
        let close = rpr.rfind(&format!("</{p}:rPr>"))?;
        (
            rpr.get(..=gt)?.to_string(),
            rpr.get(gt + 1..close)?.to_string(),
        )
    };
    // Top-level children.
    let mut kids: Vec<(usize, String)> = Vec::new();
    let b = inner.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b.get(i) != Some(&b'<') {
            i += 1;
            continue;
        }
        let start = i;
        let mut depth = 0i32;
        loop {
            let gt = inner.get(i..)?.find('>')? + i;
            let tag = inner.get(i..=gt)?;
            if tag.starts_with("</") {
                depth -= 1;
            } else if !tag.ends_with("/>") {
                depth += 1;
            }
            i = gt + 1;
            if depth <= 0 {
                break;
            }
            i = inner.get(i..)?.find('<')? + i;
        }
        let text = inner.get(start..i)?.to_string();
        let name = text.trim_start_matches('<').split([' ', '/', '>']).next()?;
        let local = name.strip_prefix(&format!("{p}:")).unwrap_or(name);
        kids.push((rank(local), text));
    }
    for (name, xml) in add {
        let r = rank(name);
        let at = kids.iter().position(|(k, _)| *k > r).unwrap_or(kids.len());
        kids.insert(at, (r, xml.clone()));
    }
    let body: String = kids.into_iter().map(|(_, t)| t).collect();
    Some(format!("{open}{body}</{p}:rPr>"))
}

fn needs_ids(b: &[u8]) -> bool {
    let Ok(s) = std::str::from_utf8(b) else {
        return false;
    };
    [
        "bookmarkStart",
        "bookmarkEnd",
        "footnoteReference",
        "endnoteReference",
        "docPr",
        "comment",
        "paraId",
        "textId",
        "anchorId",
        "editId",
        ":ins ",
        ":del ",
        "moveFrom",
        "moveTo",
    ]
    .iter()
    .any(|n| s.contains(n))
}

/// Compile one part. `None` when it has no placeholder.
pub(super) fn compile_part(src: &[u8], part: &str, budget: &mut Budget) -> Result<Option<Plan>> {
    if !src.contains(&b'{') {
        return Ok(None);
    }
    let mut c = Compiler {
        budget,
        src,
        part,
        pfx: "w".into(),
        elems: Vec::new(),
        occs: Vec::new(),
        edits: Vec::new(),
        infos: HashMap::new(),
        arena: Vec::new(),
        vars: Vec::new(),
        conds: Vec::new(),
        paths: Vec::new(),
        blocks: Vec::new(),
        preserve_done: HashSet::new(),
        names: Vec::new(),
        has_images: false,
    };
    c.scan()?;
    if c.occs.is_empty() && c.edits.is_empty() {
        return Ok(None);
    }
    c.plan()?;
    let ops = c.flatten()?;
    let used = src.len() + c.ops_len_hint(&ops) + c.arena.len();
    if c.budget.bytes < used {
        return Err(too_big(
            part,
            "the compiled template would use too much memory",
        ));
    }
    c.budget.bytes -= used;
    let p = c.pfx.clone();
    if c.has_images {
        let head = String::from_utf8_lossy(src.get(..src.len().min(4096)).unwrap_or_default())
            .into_owned();
        if p != "w" || !head.contains("xmlns:wp=") || !head.contains("xmlns:r=") {
            return Err(invalid(format!(
                "{part}: pictures need the namespaces w, wp and r declared on the root element (save the template from Word once)"
            )));
        }
    }
    Ok(Some(Plan {
        arena: c.arena,
        ops,
        vars: c.vars,
        conds: c.conds,
        paths: c.paths,
        t_open: format!("<{p}:t xml:space=\"preserve\">").into_bytes(),
        br: format!("</{p}:t><{p}:br/><{p}:t xml:space=\"preserve\">").into_bytes(),
        tab: format!("</{p}:t><{p}:tab/><{p}:t xml:space=\"preserve\">").into_bytes(),
        img_open: format!("</{p}:t>").into_bytes(),
        pfx: p,
        has_images: c.has_images,
        names: c.names,
    }))
}

/// Split a footnotes or endnotes part into its notes. `None` when it has no notes (nothing to do).
fn compile_notes(
    src: &[u8],
    part: &str,
    entry: usize,
    endnote: bool,
    budget: &mut Budget,
) -> Result<Option<NotesPart>> {
    let Ok(text) = std::str::from_utf8(src) else {
        return Ok(None);
    };
    let root = if endnote { "endnotes" } else { "footnotes" };
    let item = if endnote { "endnote" } else { "footnote" };
    let Some(ro) = text
        .find(&format!(":{root}"))
        .and_then(|i| text.get(..i)?.rfind('<'))
    else {
        return Ok(None);
    };
    let Some(pfx) = text.get(ro + 1..).and_then(|t| t.split(':').next()) else {
        return Ok(None);
    };
    let pfx = pfx.to_string();
    let Some(head_end) = text.get(ro..).and_then(|t| t.find('>')).map(|e| ro + e + 1) else {
        return Ok(None);
    };
    let close = format!("</{pfx}:{root}>");
    let Some(rc) = text.rfind(&close) else {
        return Ok(None);
    };
    if text.get(ro..head_end).is_some_and(|h| h.ends_with("/>")) || head_end > rc {
        return Ok(None);
    }
    let head = text.get(..head_end).unwrap_or("").to_string();
    let tail = text.get(rc..).unwrap_or("").to_string();
    let open = format!("<{pfx}:{item}");
    let end_tag = format!("</{pfx}:{item}>");
    let mut pieces = Vec::new();
    let mut at = head_end;
    while at < rc {
        let rest = text.get(at..rc).unwrap_or("");
        let Some(i) = rest.find(&open).filter(|i| {
            rest.get(i + open.len()..)
                .is_some_and(|r| r.starts_with(' ') || r.starts_with('>'))
        }) else {
            break;
        };
        let Some(e) = rest.get(i..).and_then(|r| r.find(&end_tag)) else {
            break;
        };
        let el_end = i + e + end_tag.len();
        if i > 0 {
            pieces.push(NotePiece::Text(rest.get(..i).unwrap_or("").to_string()));
        }
        let raw = rest.get(i..el_end).unwrap_or("").to_string();
        let tag = raw.get(..raw.find('>').unwrap_or(0)).unwrap_or("");
        let id = tag
            .split(&format!("{pfx}:id=\""))
            .nth(1)
            .and_then(|r| r.split('"').next())
            .unwrap_or("")
            .to_string();
        let plan = if raw.contains("{{") {
            let mini = format!("{head}{raw}{close}");
            let p = compile_part(mini.as_bytes(), part, budget)?;
            if p.as_ref().is_some_and(|p| p.has_images) {
                return Err(invalid(format!(
                    "{part}: pictures inside footnotes and endnotes are not supported"
                )));
            }
            p
        } else {
            None
        };
        pieces.push(NotePiece::Note {
            id,
            raw,
            plan: plan.map(Box::new),
        });
        at += el_end;
    }
    if let Some(r) = text.get(at..rc).filter(|r| !r.is_empty()) {
        pieces.push(NotePiece::Text(r.to_string()));
    }
    Ok(Some(NotesPart {
        entry,
        endnote,
        head,
        tail,
        pieces,
    }))
}

/// One note, filled: `plan` rendered under `scope`, or the note as it was.
fn note_text<'v>(
    np: &NotesPart,
    part: &str,
    raw: &str,
    plan: Option<&Plan>,
    scope: &mut Scope<'v>,
    run: &mut Run<'_>,
) -> Result<String> {
    let Some(plan) = plan else {
        return Ok(raw.to_string());
    };
    let mut buf: Vec<u8> = Vec::new();
    render(plan, part, "", scope, run, &mut buf)?;
    let s = String::from_utf8_lossy(&buf).into_owned();
    Ok(s.strip_prefix(np.head.as_str())
        .and_then(|r| r.strip_suffix(np.tail.as_str()))
        .unwrap_or(&s)
        .to_string())
}

/// The id attribute of the first tag of an element set to `new`.
fn with_note_id(el: &str, old: &str, new: &str) -> String {
    let Some(gt) = el.find('>') else {
        return el.to_string();
    };
    let tag = el.get(..gt).unwrap_or("");
    let key = ":id=\"";
    let Some(k) = tag.find(key) else {
        return el.to_string();
    };
    let vs = k + key.len();
    let Some(ve) = tag.get(vs..).and_then(|t| t.find('"')) else {
        return el.to_string();
    };
    let _ = old;
    format!(
        "{}{new}{}",
        el.get(..vs).unwrap_or(""),
        el.get(vs + ve..).unwrap_or("")
    )
}

fn write_notes(np: &NotesPart, part: &str, data: &Value, run: &mut Run<'_>) -> Result<Vec<u8>> {
    let mut out = String::new();
    out.push_str(&np.head);
    let mut base = Scope::new(data, run.today.clone());
    for piece in &np.pieces {
        match piece {
            NotePiece::Text(t) => out.push_str(t),
            NotePiece::Note { id, raw, plan } => {
                let idxs: Vec<usize> = run
                    .note_clones
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.endnote == np.endnote && &c.old == id)
                    .map(|(i, _)| i)
                    .collect();
                if idxs.is_empty() {
                    out.push_str(&note_text(np, part, raw, plan.as_deref(), &mut base, run)?);
                    continue;
                }
                for i in idxs {
                    run.tick()?;
                    let Some(c) = run.note_clones.get(i) else {
                        continue;
                    };
                    let (frames, new) = (c.frames.clone(), c.new);
                    let mut scope = Scope::new(data, run.today.clone());
                    for (v, index, len) in &frames {
                        scope.frames.push(Frame {
                            item: v,
                            index: *index,
                            len: *len,
                        });
                    }
                    let el = note_text(np, part, raw, plan.as_deref(), &mut scope, run)?;
                    out.push_str(&with_note_id(&el, id, &new.to_string()));
                }
            }
        }
    }
    out.push_str(&np.tail);
    Ok(out.into_bytes())
}

/// The largest number in an `id="N"` attribute.
pub(crate) fn max_numeric_id(b: &[u8]) -> u32 {
    let mut max = 0u32;
    let mut i = 0;
    while i + 4 < b.len() {
        if b.get(i..i + 4) == Some(b"id=\"")
            && matches!(i.checked_sub(1).and_then(|k| b.get(k)), Some(b' ' | b':'))
        {
            let mut j = i + 4;
            let mut n = 0u32;
            while let Some(d) = b.get(j).filter(|d| d.is_ascii_digit()) {
                n = n.saturating_mul(10).saturating_add(u32::from(d - b'0'));
                j += 1;
            }
            if j > i + 4 {
                max = max.max(n);
            }
            i = j;
        } else {
            i += 1;
        }
    }
    max
}

impl Package {
    pub fn compile(ar: &mut Archive, entries: &mut [Entry]) -> Result<Package> {
        // The parts that hold text: the body, headers, footers, footnotes and endnotes.
        let rels = super::read_part(ar, "word/_rels/document.xml.rels").unwrap_or_default();
        let mut parts: Vec<String> = vec!["word/document.xml".into()];
        let mut note_parts: HashMap<String, bool> = HashMap::new();
        let text = String::from_utf8_lossy(&rels).into_owned();
        for rel in text.split("<Relationship ").skip(1) {
            let attr = |name: &str| -> Option<String> {
                let k = rel.find(&format!("{name}=\""))?;
                let rest = rel.get(k + name.len() + 2..)?;
                rest.find('"').and_then(|e| rest.get(..e)).map(unescape)
            };
            let (Some(t), Some(target)) = (attr("Type"), attr("Target")) else {
                continue;
            };
            if rel.contains("TargetMode=\"External\"") {
                continue;
            }
            let kind = t.rsplit('/').next().unwrap_or("");
            if matches!(kind, "header" | "footer" | "footnotes" | "endnotes") {
                let full = match target.strip_prefix('/') {
                    Some(t) => t.to_string(),
                    None => crate::util::normpath(&format!("word/{target}")),
                };
                if matches!(kind, "footnotes" | "endnotes") {
                    note_parts.insert(full.clone(), kind == "endnotes");
                }
                if !parts.contains(&full) {
                    parts.push(full);
                }
            }
        }
        let mut budget = Budget::default();
        let mut base_id = 0u32;
        let mut any_images = false;
        let mut want_ids = false;
        let mut compiled: Vec<(usize, Plan)> = Vec::new();
        let mut notes: Vec<NotesPart> = Vec::new();
        let mut scanned: Vec<(usize, u32)> = Vec::new();
        for part in &parts {
            let Some(idx) = entries.iter().position(|e| &e.name == part) else {
                continue;
            };
            let bytes = super::read_part(ar, part)?;
            base_id = base_id.max(max_numeric_id(&bytes));
            scanned.push((idx, 0));
            if let Some(end) = note_parts.get(part) {
                if let Some(np) = compile_notes(&bytes, part, idx, *end, &mut budget)? {
                    if let Some(e) = entries.get_mut(idx) {
                        e.action = Action::Skip;
                    }
                    notes.push(np);
                }
                continue;
            }
            if let Some(plan) = compile_part(&bytes, part, &mut budget)? {
                any_images |= plan.has_images;
                want_ids |= plan.ops.iter().any(|o| matches!(o, Op::RawIds(..)));
                compiled.push((idx, plan));
            }
        }
        let _ = want_ids;
        let mut rels_list = Vec::new();
        for (idx, plan) in compiled {
            if plan.has_images {
                let name = entries.get(idx).map(|e| e.name.clone()).unwrap_or_default();
                let (dir, file) = name.rsplit_once('/').unwrap_or(("", &name));
                let rels_name = if dir.is_empty() {
                    format!("_rels/{file}.rels")
                } else {
                    format!("{dir}/_rels/{file}.rels")
                };
                if !rels_list
                    .iter()
                    .any(|(_, n, _): &(usize, String, Option<Vec<u8>>)| *n == rels_name)
                {
                    let pos = entries.iter().position(|e| e.name == rels_name);
                    let orig = match pos {
                        Some(_) => Some(super::read_part(ar, &rels_name)?),
                        None => None,
                    };
                    rels_list.push((pos.unwrap_or(usize::MAX), rels_name, orig));
                }
            }
            if let Some(e) = entries.get_mut(idx) {
                e.action = Action::Docx(Box::new(plan));
            }
        }
        for (pos, _, _) in &rels_list {
            if let Some(e) = entries.get_mut(*pos) {
                e.action = Action::Skip;
            }
        }
        if any_images {
            let ct = super::read_part(ar, "[Content_Types].xml")?;
            let mut s = String::from_utf8_lossy(&ct).into_owned();
            for (ext, mime) in [
                ("png", "image/png"),
                ("jpeg", "image/jpeg"),
                ("jpg", "image/jpeg"),
                ("gif", "image/gif"),
                ("bmp", "image/bmp"),
            ] {
                let lower = s.to_ascii_lowercase();
                if !lower.contains(&format!("extension=\"{ext}\"")) {
                    if let Some(i) = s.rfind("</Types>") {
                        s.insert_str(
                            i,
                            &format!("<Default Extension=\"{ext}\" ContentType=\"{mime}\"/>"),
                        );
                    }
                }
            }
            if let Some(e) = entries.iter_mut().find(|e| e.name == "[Content_Types].xml") {
                e.action = Action::Bytes(s.into_bytes());
            }
        }
        Ok(Package {
            notes,
            base_id,
            rels: rels_list,
            images: any_images,
        })
    }

    pub fn names(&self, entries: &[Entry]) -> Vec<String> {
        let mut v = Vec::new();
        for e in entries {
            if let Action::Docx(p) = &e.action {
                v.extend(p.names.iter().cloned());
            }
        }
        for n in &self.notes {
            for p in &n.pieces {
                if let NotePiece::Note { plan: Some(pl), .. } = p {
                    v.extend(pl.names.iter().cloned());
                }
            }
        }
        v
    }

    pub fn fill<W: Write>(
        &self,
        entries: &[Entry],
        ar: &mut Archive,
        zip: &mut Zip<W>,
        data: &Value,
        run: &mut Run<'_>,
        plan: &super::external::StripPlan<'_>,
    ) -> Result<()> {
        run.next_id = self.base_id.saturating_add(1);
        if self.images {
            run.images.reserve(
                entries.iter().map(|e| e.name.clone()),
                &self
                    .rels
                    .iter()
                    .filter_map(|(_, n, o)| o.clone().map(|b| (n.clone(), b)))
                    .collect::<Vec<_>>(),
            );
        }
        let mut scope = Scope::new(data, run.today.clone());
        let level = run.opts.compression;
        for (i, e) in entries.iter().enumerate() {
            run.tick()?;
            if plan.dropped.contains(&e.name) {
                continue;
            }
            match &e.action {
                Action::Copy => {
                    if let Some(b) = plan.over.get(&e.name) {
                        zip.start_file(&e.name, super::part_options(level))
                            .map_err(super::zip_err)?;
                        zip.write_all(b).map_err(|e| super::io_err(&e))?;
                    } else {
                        let f = ar.by_index_raw(i).map_err(super::zip_err)?;
                        zip.raw_copy_file(f).map_err(super::zip_err)?;
                    }
                }
                Action::Bytes(b) => {
                    let b = plan.over.get(&e.name).unwrap_or(b);
                    zip.start_file(&e.name, super::part_options(level))
                        .map_err(super::zip_err)?;
                    zip.write_all(b).map_err(|e| super::io_err(&e))?;
                }
                Action::Skip | Action::Xlsx => {}
                Action::Docx(part) => {
                    zip.start_file(&e.name, super::part_options(level))
                        .map_err(super::zip_err)?;
                    let rels_name = {
                        let (dir, file) = e.name.rsplit_once('/').unwrap_or(("", &e.name));
                        if dir.is_empty() {
                            format!("_rels/{file}.rels")
                        } else {
                            format!("{dir}/_rels/{file}.rels")
                        }
                    };
                    if plan.dirty.contains(&e.name) {
                        // Rendered into memory so that w:dirty can be taken out of the result.
                        let mut buf: Vec<u8> = Vec::new();
                        render(part, &e.name, &rels_name, &mut scope, run, &mut buf)?;
                        let clean = super::external::strip_dirty(&buf)
                            .ok_or_else(|| invalid("Could not clean the fields of a part"))?;
                        zip.write_all(&clean).map_err(|e| super::io_err(&e))?;
                    } else {
                        render(part, &e.name, &rels_name, &mut scope, run, zip)?;
                    }
                }
            }
        }
        for np in &self.notes {
            let name = entries
                .get(np.entry)
                .map(|e| e.name.clone())
                .unwrap_or_default();
            let mut bytes = write_notes(np, &name, data, run)?;
            if plan.dirty.contains(&name) {
                bytes = super::external::strip_dirty(&bytes)
                    .ok_or_else(|| invalid("Could not clean the fields of a part"))?;
            }
            zip.start_file(&name, super::part_options(level))
                .map_err(super::zip_err)?;
            zip.write_all(&bytes).map_err(|e| super::io_err(&e))?;
        }
        if self.images {
            for (_, name, orig) in &self.rels {
                let adds = run.images.rels.get(name).cloned().unwrap_or_default();
                if adds.is_empty() && orig.is_none() {
                    continue;
                }
                let mut s = match orig {
                    Some(b) => String::from_utf8_lossy(b).into_owned(),
                    None => String::from(
                        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"></Relationships>",
                    ),
                };
                let mut add = String::new();
                for (rid, target) in &adds {
                    add.push_str(&format!(
                        "<Relationship Id=\"{rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"{target}\"/>"
                    ));
                }
                if let Some(k) = s.rfind("</Relationships>") {
                    s.insert_str(k, &add);
                } else if let Some(k) = s.rfind("/>") {
                    // `<Relationships .../>` with no children.
                    let head = s.get(..k).unwrap_or("").to_string();
                    s = format!("{head}>{add}</Relationships>");
                }
                zip.start_file(name, super::part_options(level))
                    .map_err(super::zip_err)?;
                zip.write_all(s.as_bytes()).map_err(|e| super::io_err(&e))?;
            }
            for m in &run.images.media {
                zip.start_file(&m.name, super::part_options(0))
                    .map_err(super::zip_err)?;
                zip.write_all(&m.data).map_err(|e| super::io_err(&e))?;
            }
        }
        Ok(())
    }
}

enum Items<'v> {
    Slice(&'v [Value]),
    One(&'v Value),
}

impl<'v> Items<'v> {
    fn len(&self) -> usize {
        match self {
            Items::Slice(s) => s.len(),
            Items::One(_) => 1,
        }
    }
    fn get(&self, i: usize) -> Option<&'v Value> {
        match self {
            Items::Slice(s) => s.get(i),
            Items::One(v) => (i == 0).then_some(*v),
        }
    }
}

struct LoopState<'v> {
    start: u32,
    items: Items<'v>,
    pos: usize,
}

fn render<'v, O: Write>(
    plan: &Plan,
    part: &str,
    rels_part: &str,
    scope: &mut Scope<'v>,
    run: &mut Run<'_>,
    out: &mut O,
) -> Result<()> {
    let arena = &plan.arena;
    let mut buf: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut loops: Vec<LoopState> = Vec::new();
    let mut bm_map: HashMap<String, u32> = HashMap::new();
    let mut pc = 0usize;
    let policy = run.opts.missing;
    // Frames can borrow from the data, which outlives this function.
    let ops = &plan.ops;
    while let Some(op) = ops.get(pc) {
        if buf.len() > 256 * 1024 {
            out.write_all(&buf).map_err(|e| super::io_err(&e))?;
            buf.clear();
        }
        match *op {
            Op::Raw(a, b) => {
                buf.extend_from_slice(g(arena, a, b));
                pc += 1;
            }
            Op::RawIds(a, b) => {
                let first = scope.frames.iter().all(|f| f.index == 0);
                let before = run.note_clones.len();
                rewrite_ids(g(arena, a, b), first, &plan.pfx, run, &mut bm_map, &mut buf);
                for c in run.note_clones.iter_mut().skip(before) {
                    c.frames = scope
                        .frames
                        .iter()
                        .map(|f| (f.item.clone(), f.index, f.len))
                        .collect();
                }
                pc += 1;
            }
            Op::Text(v) => {
                let Some(spec) = plan.vars.get(v as usize) else {
                    pc += 1;
                    continue;
                };
                match eval_text(scope, spec, run) {
                    Some(Ok(t)) => push_text(&mut buf, &t, &plan.br, &plan.tab),
                    Some(Err(())) => {}
                    None => match policy {
                        super::Missing::Leave => esc_into(&mut buf, &spec.source),
                        super::Missing::Empty => {}
                        super::Missing::Error => run.problems.missing(&spec.source, &spec.loc),
                    },
                }
                pc += 1;
            }
            Op::TextRtl { var, before, after } => {
                let Some(spec) = plan.vars.get(var as usize) else {
                    pc += 1;
                    continue;
                };
                match eval_text(scope, spec, run) {
                    Some(Ok(t)) => {
                        let rtl = has_rtl(&t);
                        if rtl {
                            buf.extend_from_slice(g(arena, before.0, before.1));
                        }
                        push_text(&mut buf, &t, &plan.br, &plan.tab);
                        if rtl {
                            buf.extend_from_slice(g(arena, after.0, after.1));
                        }
                    }
                    Some(Err(())) => {}
                    None => match policy {
                        super::Missing::Leave => esc_into(&mut buf, &spec.source),
                        super::Missing::Empty => {}
                        super::Missing::Error => run.problems.missing(&spec.source, &spec.loc),
                    },
                }
                pc += 1;
            }
            Op::Image(v) => {
                let Some(spec) = plan.vars.get(v as usize) else {
                    pc += 1;
                    continue;
                };
                match eval_text(scope, spec, run) {
                    Some(Ok(t)) => {
                        image(plan, spec, &t, rels_part, run, &mut buf)?;
                    }
                    Some(Err(())) => {}
                    None => match policy {
                        super::Missing::Leave => esc_into(&mut buf, &spec.source),
                        super::Missing::Empty => {}
                        super::Missing::Error => run.problems.missing(&spec.source, &spec.loc),
                    },
                }
                pc += 1;
            }
            Op::If { cond, neg, no } => {
                let c = plan.conds.get(cond as usize);
                let val = c.and_then(|c| eval_cond(scope, c));
                let yes = match (val, c) {
                    (Some(v), _) => v != neg,
                    (None, Some(c)) => {
                        if policy == super::Missing::Error {
                            run.problems.missing(
                                &format!("{{{{{}{}}}}}", if neg { '^' } else { '?' }, c.path.text),
                                part,
                            );
                        }
                        neg
                    }
                    (None, None) => false,
                };
                pc = if yes { pc + 1 } else { no as usize };
            }
            Op::Else { end, loop_start } => {
                let in_body =
                    loop_start != NONE && loops.last().is_some_and(|l| l.start == loop_start);
                if in_body {
                    pc = step_loop(&mut loops, scope, run, ops, end as usize, true)?;
                } else {
                    pc = end as usize;
                }
            }
            Op::EndIf => pc += 1,
            Op::Loop { path, end, else_at } => {
                let Some(p) = plan.paths.get(path as usize) else {
                    pc = end as usize + 1;
                    continue;
                };
                let items = match scope.lookup(p) {
                    super::data::Found::Ref(v) => match v {
                        Value::Array(a) => Some(Items::Slice(a)),
                        Value::Null | Value::Bool(false) => None,
                        Value::String(s) if s.is_empty() => None,
                        Value::Number(n) if n.as_f64() == Some(0.0) => None,
                        Value::Object(o) if o.is_empty() => None,
                        other => Some(Items::One(other)),
                    },
                    super::data::Found::Own(_) => {
                        run.problems.other(format!(
                            "{{{{#{}}}}} cannot repeat a built-in value ({part})",
                            p.text
                        ));
                        None
                    }
                    super::data::Found::Missing => {
                        if policy == super::Missing::Error {
                            run.problems.missing(&format!("{{{{#{}}}}}", p.text), part);
                        }
                        None
                    }
                };
                match items {
                    Some(items) if items.len() > 0 => {
                        run.count_iteration()?;
                        if let Some(first) = items.get(0) {
                            scope.frames.push(Frame {
                                item: first,
                                index: 0,
                                len: items.len(),
                            });
                        }
                        loops.push(LoopState {
                            start: u(pc),
                            items,
                            pos: 0,
                        });
                        pc += 1;
                    }
                    _ => {
                        pc = if else_at != NONE {
                            else_at as usize + 1
                        } else {
                            end as usize
                        };
                    }
                }
            }
            Op::EndLoop { start } => {
                if loops.last().is_some_and(|l| l.start == start) {
                    pc = step_loop(&mut loops, scope, run, ops, pc, false)?;
                } else {
                    pc += 1;
                }
            }
        }
    }
    out.write_all(&buf).map_err(|e| super::io_err(&e))?;
    Ok(())
}

/// Move to the next item of the innermost loop, or leave it. Returns the next op.
fn step_loop<'v>(
    loops: &mut Vec<LoopState<'v>>,
    scope: &mut Scope<'v>,
    run: &mut Run<'_>,
    _ops: &[Op],
    end_idx: usize,
    from_else: bool,
) -> Result<usize> {
    let _ = from_else;
    let Some(l) = loops.last_mut() else {
        return Ok(end_idx + 1);
    };
    l.pos += 1;
    if let Some(item) = l.items.get(l.pos) {
        run.count_iteration()?;
        if let Some(f) = scope.frames.last_mut() {
            f.item = item;
            f.index = l.pos;
        }
        return Ok(l.start as usize + 1);
    }
    loops.pop();
    scope.frames.pop();
    Ok(end_idx + 1)
}

/// The text of a value, `None` when it is missing, `Some(Err)` when it could not be shown (the problem is
/// recorded).
fn eval_text(
    scope: &Scope,
    spec: &VarSpec,
    run: &mut Run<'_>,
) -> Option<std::result::Result<String, ()>> {
    match eval_expr(scope, &spec.expr) {
        Ok(None) => None,
        Ok(Some(v)) => match text_of(&v) {
            Ok(t) => {
                if t.chars().count() > run.opts.max_value_chars {
                    run.problems.other(format!(
                        "{} ({}): the value is longer than {} characters",
                        spec.source, spec.loc, run.opts.max_value_chars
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

fn parse_length(s: &str) -> Option<Length> {
    let t = s.trim().to_ascii_lowercase();
    let (num, unit) = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .map_or((t.as_str(), "px"), |i| t.split_at(i));
    let n: f64 = num.parse().ok()?;
    if !(n > 0.0 && n < 1000.0) {
        return None;
    }
    Some(match unit.trim() {
        "cm" => Length::cm(n),
        "mm" => Length::mm(n),
        "in" | "inch" => Length::inches(n),
        "pt" => Length::pt(n),
        "px" | "" => Length::inches(n / 96.0),
        _ => return None,
    })
}

fn image(
    plan: &Plan,
    spec: &VarSpec,
    value: &str,
    rels_part: &str,
    run: &mut Run<'_>,
    buf: &mut Vec<u8>,
) -> Result<()> {
    let (img, media) = run
        .images
        .get(&run.opts.images, value)
        .map_err(|e| Error::Invalid(format!("{} ({}): {e}", spec.source, spec.loc)))?;
    let mut pic = InlinePicture::new(img);
    for f in &spec.expr.filters {
        let a = f.args.first().map(String::as_str).unwrap_or("");
        match f.kind {
            FilterKind::Width | FilterKind::Height => {
                let l = parse_length(a).ok_or_else(|| {
                    Error::Invalid(format!(
                        "{} ({}): \"{a}\" is not a size (write 4cm, 40mm, 2in, 100pt or 200px)",
                        spec.source, spec.loc
                    ))
                })?;
                pic = if f.kind == FilterKind::Width {
                    pic.width(l)
                } else {
                    pic.height(l)
                };
            }
            FilterKind::Alt => pic = pic.alt(a),
            _ => {}
        }
    }
    let (cx, cy) = pic
        .extent(Some(Length::cm(16.0)))
        .map_err(|e| Error::Invalid(format!("{} ({}): {e}", spec.source, spec.loc)))?;
    let rid = run.images.rel_id(rels_part, media);
    let id = run.fresh_id();
    buf.extend_from_slice(&plan.img_open);
    pic.write(buf, &rid, None, id, cx, cy);
    buf.extend_from_slice(&plan.t_open);
    Ok(())
}

/// Rewrite the ids of repeated content so that each copy has its own.
fn rewrite_ids(
    span: &[u8],
    first: bool,
    pfx: &str,
    run: &mut Run<'_>,
    bm: &mut HashMap<String, u32>,
    out: &mut Vec<u8>,
) {
    let mut i = 0;
    let mut last = 0;
    while let Some(rel) = span
        .get(i..)
        .and_then(|s| s.iter().position(|b| *b == b'<'))
    {
        let s = i + rel;
        let Some(e) = span
            .get(s..)
            .and_then(|x| x.iter().position(|b| *b == b'>'))
            .map(|e| s + e)
        else {
            break;
        };
        let tag = g(span, u(s), u(e + 1));
        let inner = tag.get(1..).unwrap_or_default();
        let nm_end = inner
            .iter()
            .position(|b| matches!(b, b' ' | b'/' | b'>' | b'\t' | b'\n' | b'\r'))
            .unwrap_or(inner.len());
        let name = String::from_utf8_lossy(inner.get(..nm_end).unwrap_or_default()).into_owned();
        let local = name.strip_prefix(&format!("{pfx}:")).map(str::to_string);
        let is = |n: &str| local.as_deref() == Some(n);
        let mut handled = false;
        let (id_attr, drop_el) = if is("bookmarkStart") || is("bookmarkEnd") {
            (Some(format!("{pfx}:id")), false)
        } else if is("commentRangeStart") || is("commentRangeEnd") || is("commentReference") {
            (None, !first)
        } else if is("ins")
            || is("del")
            || is("moveFrom")
            || is("moveTo")
            || is("footnoteReference")
            || is("endnoteReference")
        {
            (Some(format!("{pfx}:id")), false)
        } else if name == "wp:docPr" {
            (Some("id".to_string()), false)
        } else {
            (None, false)
        };
        let has_opt = tag
            .windows(8)
            .any(|w| w == b"paraId=\"" || w == b"textId=\"")
            || tag
                .windows(10)
                .any(|w| w == b"anchorId=\"" || w == b"editId=\"")
            || tag.windows(8).any(|w| w == b"editId=\"");
        if drop_el && tag.ends_with(b"/>") {
            out.extend_from_slice(g(span, u(last), u(s)));
            last = e + 1;
            i = e + 1;
            continue;
        }
        if id_attr.is_some() || has_opt {
            out.extend_from_slice(g(span, u(last), u(s)));
            let t = String::from_utf8_lossy(tag).into_owned();
            let mut o = String::with_capacity(t.len() + 8);
            // Walk the attributes.
            let mut rest = t.as_str();
            let head_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            o.push_str(rest.get(..head_end).unwrap_or(""));
            rest = rest.get(head_end..).unwrap_or("");
            loop {
                let trimmed = rest.trim_start();
                let ws = rest.get(..rest.len() - trimmed.len()).unwrap_or("");
                let Some(eq) = trimmed.find('=') else {
                    o.push_str(rest);
                    break;
                };
                let key = trimmed.get(..eq).unwrap_or("").trim_end();
                let after = trimmed.get(eq + 1..).unwrap_or("");
                let q = after.chars().next().unwrap_or('"');
                let Some(close) = after.get(1..).and_then(|a| a.find(q)) else {
                    o.push_str(rest);
                    break;
                };
                let val = after.get(1..1 + close).unwrap_or("");
                let tail = after.get(close + 2..).unwrap_or("");
                let key_local = key.rsplit(':').next().unwrap_or(key);
                if matches!(key_local, "paraId" | "textId" | "anchorId" | "editId")
                    && key.contains(':')
                    && key != format!("{pfx}:id")
                {
                    // dropped: optional, and must be unique
                } else if id_attr.as_deref() == Some(key) {
                    let new = if is("footnoteReference") || is("endnoteReference") {
                        // The first copy keeps its note; every other copy gets a note of its own.
                        let n = if first {
                            val.parse().unwrap_or(0)
                        } else {
                            run.fresh_id()
                        };
                        run.note_clones.push(super::NoteClone {
                            endnote: is("endnoteReference"),
                            old: val.to_string(),
                            new: n,
                            frames: Vec::new(),
                        });
                        n
                    } else if is("bookmarkEnd") {
                        bm.get(val)
                            .copied()
                            .unwrap_or_else(|| val.parse().unwrap_or(0))
                    } else {
                        let n = run.fresh_id();
                        if is("bookmarkStart") {
                            bm.insert(val.to_string(), n);
                        }
                        n
                    };
                    o.push_str(&format!("{ws}{key}={q}{new}{q}"));
                } else if is("bookmarkStart") && key == format!("{pfx}:name") && !first {
                    let base: String = val.chars().take(30).collect();
                    let n = bm.values().copied().max().unwrap_or(0);
                    o.push_str(&format!("{ws}{key}={q}{base}_{n}{q}"));
                } else {
                    o.push_str(&format!("{ws}{key}={q}{val}{q}"));
                }
                rest = tail;
            }
            out.extend_from_slice(o.as_bytes());
            handled = true;
            last = e + 1;
        }
        let _ = handled;
        i = e + 1;
    }
    out.extend_from_slice(g(span, u(last), u(span.len())));
}
