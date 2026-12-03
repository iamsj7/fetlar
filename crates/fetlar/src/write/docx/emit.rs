//! The block emitter: paragraphs, runs, tables, fields, links and pictures written as WordprocessingML into
//! a buffer. The body of the document, headers, footers, notes and comments all use it.

use super::format::{attr_str, ParaFormat, RunFormat};
use super::image::{Image, InlinePicture};
use super::styles::StyleKind;
use super::table::{CellFormat, RowFormat, TableFormat, VMerge};
use super::types::{Length, TabKind, TabLeader};
use super::xml::{attr, num_i, plain};
use crate::error::{invalid, Result};
use rustc_hash::FxHashSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// Where a link goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkTarget<'a> {
    /// A web address, e-mail address (`mailto:`) or file.
    External(&'a str),
    /// A bookmark in this document.
    Anchor(&'a str),
}

/// A hyperlink around the runs written until [`end_link`](super::DocxWriter::end_link).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Link<'a> {
    pub target: LinkTarget<'a>,
    pub tooltip: Option<&'a str>,
    /// Give runs without a character style the Hyperlink style (blue, underlined). Default `true`.
    pub style_runs: bool,
}

impl<'a> Link<'a> {
    pub fn external(url: &'a str) -> Link<'a> {
        Link {
            target: LinkTarget::External(url),
            tooltip: None,
            style_runs: true,
        }
    }
    pub fn anchor(bookmark: &'a str) -> Link<'a> {
        Link {
            target: LinkTarget::Anchor(bookmark),
            tooltip: None,
            style_runs: true,
        }
    }
    #[must_use]
    pub fn tooltip(mut self, t: &'a str) -> Self {
        self.tooltip = Some(t);
        self
    }
}

/// A field: text Word computes (page numbers, dates, cross-references, a table of contents). The `result`
/// is what is shown until Word updates the field; page numbers and dates update by themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Field {
    /// The instruction, such as `PAGE` or `DATE \@ "dd/MM/yyyy"`.
    pub instruction: String,
    /// The text shown before the field is updated.
    pub result: String,
    /// Ask Word to update the field when it opens the document.
    pub dirty: bool,
}

impl Field {
    pub fn new(instruction: &str, result: &str) -> Field {
        Field {
            instruction: instruction.into(),
            result: result.into(),
            dirty: false,
        }
    }
    /// The current page number.
    pub fn page() -> Field {
        Field::new("PAGE", "1")
    }
    /// The number of pages.
    pub fn num_pages() -> Field {
        Field::new("NUMPAGES", "1")
    }
    /// The number of pages in the section.
    pub fn section_pages() -> Field {
        Field::new("SECTIONPAGES", "1")
    }
    /// The date, in Word's date picture (`dd/MM/yyyy`, `d MMMM yyyy`).
    pub fn date(picture: &str, shown: &str) -> Field {
        Field::new(
            &format!("DATE \\@ \"{}\"", picture.replace('"', "'")),
            shown,
        )
    }
    pub fn time(picture: &str, shown: &str) -> Field {
        Field::new(
            &format!("TIME \\@ \"{}\"", picture.replace('"', "'")),
            shown,
        )
    }
    /// A sequence number: `SEQ Figure`, for captions.
    pub fn seq(name: &str, shown: &str) -> Field {
        Field::new(&format!("SEQ {name} \\* ARABIC"), shown)
    }
    /// The text of a bookmark, as a link.
    pub fn reference(bookmark: &str, shown: &str) -> Field {
        Field::new(&format!("REF {bookmark} \\h"), shown)
    }
    /// A link written as a field, with the text it shows.
    pub fn hyperlink(url: &str, shown: &str) -> Field {
        Field::new(
            &format!(
                "HYPERLINK \"{}\"",
                url.replace('"', "%22")
                    .replace(' ', "%20")
                    .replace('\\', "%5C")
            ),
            shown,
        )
    }
    /// The page number a bookmark is on.
    pub fn page_ref(bookmark: &str, shown: &str) -> Field {
        Field::new(&format!("PAGEREF {bookmark} \\h"), shown)
    }
    #[must_use]
    pub fn dirty(mut self) -> Self {
        self.dirty = true;
        self
    }
    /// The extra checks of [`DocxOptions::safe`](super::DocxOptions::safe): only fields that compute
    /// something from the document itself, and links with a web or mail scheme.
    pub(super) fn check_safe(&self) -> Result<()> {
        const ALLOWED: &[&str] = &[
            "PAGE",
            "NUMPAGES",
            "SECTIONPAGES",
            "SECTION",
            "DATE",
            "TIME",
            "CREATEDATE",
            "SAVEDATE",
            "SEQ",
            "REF",
            "PAGEREF",
            "NOTEREF",
            "STYLEREF",
            "TOC",
            "HYPERLINK",
            "TITLE",
            "AUTHOR",
            "SUBJECT",
            "KEYWORDS",
            "NUMWORDS",
            "NUMCHARS",
        ];
        let t = self.instruction.trim();
        // The field type is the first word. Anything that does not start with letters (a backslash, a
        // quote, a brace) is not a field type this mode knows.
        let end = t
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(t.len());
        let name = t.get(..end).unwrap_or_default().to_ascii_uppercase();
        let after = t.get(end..).unwrap_or_default();
        if !ALLOWED.contains(&name.as_str())
            || !(after.is_empty() || after.starts_with(' ') || after.starts_with('\\'))
        {
            return Err(invalid(format!(
                "Safe mode: the field \"{}\" is not allowed (it could run programs, read files or fetch content)",
                t.chars().take(30).collect::<String>()
            )));
        }
        if name == "HYPERLINK" {
            // Only what Field::hyperlink writes: `HYPERLINK "url"` (a web or mail address) or
            // `HYPERLINK \l "bookmark"`. Word reads other spellings (unquoted targets, switches, other
            // case) as links to anything, so they are refused whole.
            let quoted = |rest: &str| -> Option<String> {
                let inner = rest.strip_prefix('"')?.strip_suffix('"')?;
                (!inner.contains(['"', '\\']) && !inner.chars().any(char::is_whitespace))
                    .then(|| inner.to_string())
            };
            let ok = if let Some(rest) = t.strip_prefix("HYPERLINK \\l ") {
                quoted(rest).is_some_and(|b| check_bookmark(&b).is_ok())
            } else if let Some(rest) = t.strip_prefix("HYPERLINK ") {
                quoted(rest).is_some_and(|u| check_scheme(&u).is_ok())
            } else {
                false
            };
            if !ok {
                return Err(invalid(
                    "Safe mode: a HYPERLINK field must be exactly HYPERLINK \"url\" with an http, https or mailto address (use Field::hyperlink)",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn check(&self) -> Result<()> {
        let t = self.instruction.trim();
        if t.is_empty() || t.len() > 4000 || self.instruction.chars().any(|c| c.is_control()) {
            return Err(invalid(
                "A field needs an instruction without control characters",
            ));
        }
        Ok(())
    }
}

/// A table of contents field.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct TocOptions {
    /// First and last heading level to list (1 to 9).
    pub levels: (u8, u8),
    /// Entries are links.
    pub hyperlinks: bool,
    /// Also list paragraphs that have an outline level.
    pub use_outline_levels: bool,
    /// Width of the text area, for the page-number tab. `None`: the text width of the section being written.
    pub text_width: Option<Length>,
    /// Ask Word to build it on opening (Word asks the reader to confirm).
    pub dirty: bool,
}

impl Default for TocOptions {
    fn default() -> Self {
        TocOptions {
            levels: (1, 3),
            hyperlinks: true,
            use_outline_levels: true,
            text_width: None,
            dirty: false,
        }
    }
}

/// A line of a table of contents you already know (headings and their page numbers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TocEntry<'a> {
    pub level: u8,
    pub text: &'a str,
    /// The page number shown.
    pub page: &'a str,
    /// The bookmark that heading carries: the entry becomes a link and its page number a `PAGEREF` field.
    pub bookmark: Option<&'a str>,
}

/// A line break, page break or column break.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreakKind {
    Line,
    Page,
    Column,
    /// Continue after the floating objects (text wrapping).
    ClearAll,
}

/// Bookmark names of the whole document (body, headers, notes and comments share one namespace; Word
/// compares them without regard to case).
#[derive(Default)]
pub(super) struct Names {
    bookmarks: Mutex<FxHashSet<String>>,
}

impl Names {
    fn with<T>(&self, f: impl FnOnce(&mut FxHashSet<String>) -> T) -> T {
        match self.bookmarks.lock() {
            Ok(mut g) => f(&mut g),
            Err(p) => f(&mut p.into_inner()),
        }
    }
    /// `false` when the name is taken.
    pub fn insert(&self, name: &str) -> bool {
        self.with(|s| s.insert(name.to_lowercase()))
    }
    pub fn remove(&self, name: &str) {
        self.with(|s| s.remove(&name.to_lowercase()));
    }
    pub fn contains(&self, name: &str) -> bool {
        self.with(|s| s.contains(&name.to_lowercase()))
    }
}

pub(super) enum PartRel {
    Hyperlink { id: String, url: String },
    Image { id: String, image: Image },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PartKind {
    Body,
    Header,
    Footer,
    Footnote,
    Endnote,
    Comment,
}

enum Level {
    Table {
        grid: Vec<Length>,
        rtl: bool,
        rows: u32,
        /// The cells of the last finished row: (first column, span, takes part in a vertical merge).
        prev: Vec<(usize, u16, bool)>,
    },
    Row {
        col: usize,
        cells: u32,
        cur: Vec<(usize, u16, bool)>,
    },
    Cell {
        rtl_table: bool,
        /// A continued vertical merge: it must stay empty.
        continued: bool,
    },
    /// The content of a text box.
    TextBox,
}

#[derive(Clone, Copy)]
struct LastPara {
    start: usize,
    ppr_at: usize,
    had_ppr: bool,
}

struct OpenPara {
    start: usize,
    all_bookmarks: Vec<String>,
    link: Option<bool>,
    bookmarks: Vec<(String, u32)>,
    comments: Vec<u32>,
    /// What the paragraph added elsewhere, to take back if it is abandoned.
    anchors_len: usize,
    rels_len: usize,
    rid: u32,
    notes: Vec<(bool, u32)>,
    comment_refs: Vec<u32>,
}

pub(super) struct Emitter {
    pub buf: Vec<u8>,
    pub kind: PartKind,
    stack: Vec<Level>,
    para: Option<OpenPara>,
    pub rels: Vec<PartRel>,
    next_rid: u32,
    ids: Arc<AtomicU32>,
    names: Arc<Names>,
    safe: bool,
    /// Notes and comments already referenced (a second reference makes Word refuse the file).
    notes_used: FxHashSet<(bool, u32)>,
    comments_used: FxHashSet<u32>,
    last_table: bool,
    last_para: Option<LastPara>,
    /// The note or comment mark the first paragraph starts with.
    mark_pending: bool,
    pub bookmarks: FxHashSet<String>,
    pub anchors: Vec<String>,
    pub uses_fields: bool,
    /// Style ids the content refers to, checked against the defined styles at the end.
    pub styles_used: FxHashSet<(StyleKind, String)>,
}

impl Emitter {
    pub fn new(
        kind: PartKind,
        ids: Arc<AtomicU32>,
        rid_base: u32,
        names: Arc<Names>,
        safe: bool,
    ) -> Emitter {
        Emitter {
            buf: Vec::with_capacity(if kind == PartKind::Body {
                300 * 1024
            } else {
                1024
            }),
            kind,
            stack: Vec::new(),
            para: None,
            rels: Vec::new(),
            next_rid: rid_base,
            ids,
            names,
            safe,
            notes_used: FxHashSet::default(),
            comments_used: FxHashSet::default(),
            last_table: false,
            last_para: None,
            mark_pending: matches!(
                kind,
                PartKind::Footnote | PartKind::Endnote | PartKind::Comment
            ),
            bookmarks: FxHashSet::default(),
            anchors: Vec::new(),
            uses_fields: false,
            styles_used: FxHashSet::default(),
        }
    }

    fn use_style(&mut self, kind: StyleKind, s: &str) {
        self.styles_used.insert((kind, s.to_string()));
    }

    pub fn next_rid(&self) -> u32 {
        self.next_rid
    }

    pub fn next_id(&self) -> u32 {
        self.ids.fetch_add(1, Ordering::Relaxed)
    }

    /// Bytes at the front of the buffer that no later call will change.
    pub fn flushable(&self) -> usize {
        match self.last_para {
            Some(p) => p.start,
            None => self.buf.len(),
        }
    }

    /// Forget the first `n` bytes of the buffer (written elsewhere).
    pub fn consumed(&mut self, n: usize) {
        self.buf.drain(..n.min(self.buf.len()));
        if let Some(p) = &mut self.last_para {
            p.start = p.start.saturating_sub(n);
            p.ppr_at = p.ppr_at.saturating_sub(n);
        }
    }

    fn no_para(&self, what: &str) -> Result<()> {
        if self.para.is_some() {
            Err(invalid(format!("{what}: finish the open paragraph first")))
        } else {
            Ok(())
        }
    }

    fn in_para(&mut self, what: &str) -> Result<&mut OpenPara> {
        self.para
            .as_mut()
            .ok_or_else(|| invalid(format!("{what}: start a paragraph first")))
    }

    fn container_ok(&self, what: &str) -> Result<()> {
        match self.stack.last() {
            None
            | Some(Level::TextBox)
            | Some(Level::Cell {
                continued: false, ..
            }) => Ok(()),
            Some(Level::Cell { .. }) => Err(invalid(format!(
                "{what}: a cell that continues a vertical merge must stay empty"
            ))),
            Some(Level::Table { .. }) => Err(invalid(format!(
                "{what}: a table holds rows; start a row first"
            ))),
            Some(Level::Row { .. }) => Err(invalid(format!(
                "{what}: a row holds cells; start a cell first"
            ))),
        }
    }

    // ----------------------------------------------------------------------------------- paragraphs

    pub fn begin_paragraph(&mut self, f: &ParaFormat) -> Result<()> {
        self.no_para("begin_paragraph")?;
        self.container_ok("A paragraph")?;
        f.check()?;
        if let Some(s) = &f.style {
            self.use_style(StyleKind::Paragraph, s);
        }
        let top = self.stack.is_empty();
        let start = self.buf.len();
        let b = &mut self.buf;
        b.extend_from_slice(b"<w:p>");
        let mut style = f.style.clone();
        let mut effective = std::borrow::Cow::Borrowed(f);
        if style.is_none() {
            let def = match self.kind {
                PartKind::Footnote => Some("FootnoteText"),
                PartKind::Endnote => Some("EndnoteText"),
                PartKind::Comment => Some("CommentText"),
                PartKind::Header => Some("Header"),
                PartKind::Footer => Some("Footer"),
                _ => None,
            };
            if let Some(d) = def {
                effective.to_mut().style = Some(d.into());
                style = Some(d.into());
            }
        }
        let _ = style;
        let had_ppr = !effective.is_empty();
        let mut ppr_at = start + 5;
        if had_ppr {
            b.extend_from_slice(b"<w:pPr>");
            effective.write_props(b);
            ppr_at = b.len();
            b.extend_from_slice(b"</w:pPr>");
        }
        self.last_para = if top && self.kind == PartKind::Body {
            Some(LastPara {
                start,
                ppr_at,
                had_ppr,
            })
        } else {
            None
        };
        self.last_table = false;
        self.para = Some(OpenPara {
            start,
            all_bookmarks: Vec::new(),
            link: None,
            bookmarks: Vec::new(),
            comments: Vec::new(),
            anchors_len: self.anchors.len(),
            rels_len: self.rels.len(),
            rid: self.next_rid,
            notes: Vec::new(),
            comment_refs: Vec::new(),
        });
        if self.mark_pending {
            self.mark_pending = false;
            let b = &mut self.buf;
            match self.kind {
                PartKind::Footnote => b.extend_from_slice(b"<w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteRef/></w:r><w:r><w:t xml:space=\"preserve\"> </w:t></w:r>"),
                PartKind::Endnote => b.extend_from_slice(b"<w:r><w:rPr><w:rStyle w:val=\"EndnoteReference\"/></w:rPr><w:endnoteRef/></w:r><w:r><w:t xml:space=\"preserve\"> </w:t></w:r>"),
                PartKind::Comment => b.extend_from_slice(b"<w:r><w:rPr><w:rStyle w:val=\"CommentReference\"/></w:rPr><w:annotationRef/></w:r>"),
                _ => {}
            }
        }
        Ok(())
    }

    pub fn end_paragraph(&mut self) -> Result<()> {
        let p = self
            .para
            .as_ref()
            .ok_or_else(|| invalid("end_paragraph: no paragraph is open"))?;
        if p.link.is_some() {
            return Err(invalid(
                "The paragraph ends inside a hyperlink; call end_link first",
            ));
        }
        if let Some((n, _)) = p.bookmarks.first() {
            return Err(invalid(format!(
                "The paragraph ends before bookmark \"{n}\" was ended"
            )));
        }
        if !p.comments.is_empty() {
            return Err(invalid("The paragraph ends inside a comment range"));
        }
        self.para = None;
        self.buf.extend_from_slice(b"</w:p>");
        Ok(())
    }

    fn open_run(&mut self, f: &RunFormat) {
        if let Some(s) = &f.style {
            self.use_style(StyleKind::Character, s);
        }
        self.buf.extend_from_slice(b"<w:r>");
        f.write_rpr(&mut self.buf);
    }

    /// The format of a run inside a hyperlink: Hyperlink style unless it has one.
    fn link_format<'a>(&self, f: &'a RunFormat) -> std::borrow::Cow<'a, RunFormat> {
        match self.para.as_ref().and_then(|p| p.link) {
            Some(true) if f.style.is_none() => {
                let mut g = f.clone();
                g.style = Some("Hyperlink".into());
                std::borrow::Cow::Owned(g)
            }
            _ => std::borrow::Cow::Borrowed(f),
        }
    }

    pub fn text(&mut self, s: &str, f: &RunFormat) -> Result<()> {
        self.in_para("text")?;
        if s.is_empty() {
            return Ok(());
        }
        f.check()?;
        let f = self.link_format(f);
        self.open_run(&f);
        let b = s.as_bytes();
        let mut seg = 0;
        let mut i = 0;
        while i < b.len() {
            let c = b.get(i).copied().unwrap_or(0);
            if c != b'\t' && c != b'\n' && c != b'\r' {
                i += 1;
                continue;
            }
            self.segment(s.get(seg..i).unwrap_or_default());
            match c {
                b'\t' => self.buf.extend_from_slice(b"<w:tab/>"),
                _ => {
                    self.buf.extend_from_slice(b"<w:br/>");
                    if c == b'\r' && b.get(i + 1) == Some(&b'\n') {
                        i += 1;
                    }
                }
            }
            i += 1;
            seg = i;
        }
        self.segment(s.get(seg..).unwrap_or_default());
        self.buf.extend_from_slice(b"</w:r>");
        Ok(())
    }

    fn segment(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let keep = s.starts_with(' ') || s.ends_with(' ');
        self.buf.extend_from_slice(if keep {
            b"<w:t xml:space=\"preserve\">"
        } else {
            b"<w:t>"
        });
        plain(&mut self.buf, s);
        self.buf.extend_from_slice(b"</w:t>");
    }

    /// A tab character.
    pub fn tab(&mut self, f: &RunFormat) -> Result<()> {
        self.in_para("tab")?;
        let f = self.link_format(f);
        self.open_run(&f);
        self.buf.extend_from_slice(b"<w:tab/></w:r>");
        Ok(())
    }

    pub fn line_break(&mut self, kind: BreakKind, f: &RunFormat) -> Result<()> {
        self.in_para("break")?;
        self.open_run(f);
        self.buf.extend_from_slice(match kind {
            BreakKind::Line => b"<w:br/></w:r>" as &[u8],
            BreakKind::Page => b"<w:br w:type=\"page\"/></w:r>",
            BreakKind::Column => b"<w:br w:type=\"column\"/></w:r>",
            BreakKind::ClearAll => b"<w:br w:type=\"textWrapping\" w:clear=\"all\"/></w:r>",
        });
        Ok(())
    }

    /// A character of a symbol font (Wingdings, Symbol): `code` is the character's code in that font.
    pub fn symbol(&mut self, font: &str, code: u16, f: &RunFormat) -> Result<()> {
        self.in_para("symbol")?;
        self.open_run(f);
        self.buf.extend_from_slice(b"<w:sym w:font=\"");
        attr(&mut self.buf, font);
        self.buf.extend_from_slice(b"\" w:char=\"");
        for shift in [12, 8, 4, 0] {
            self.buf
                .push(super::xml::hex_digit(u32::from(code) >> shift));
        }
        self.buf.extend_from_slice(b"\"/></w:r>");
        Ok(())
    }

    pub fn no_break_hyphen(&mut self, f: &RunFormat) -> Result<()> {
        self.in_para("hyphen")?;
        self.open_run(f);
        self.buf.extend_from_slice(b"<w:noBreakHyphen/></w:r>");
        Ok(())
    }

    pub fn field(&mut self, fld: &Field, f: &RunFormat) -> Result<()> {
        self.in_para("field")?;
        fld.check()?;
        if self.safe {
            fld.check_safe()?;
        }
        f.check()?;
        self.uses_fields = true;
        let f = self.link_format(f);
        self.open_run(&f);
        self.buf.extend_from_slice(if fld.dirty {
            b"<w:fldChar w:fldCharType=\"begin\" w:dirty=\"true\"/></w:r>" as &[u8]
        } else {
            b"<w:fldChar w:fldCharType=\"begin\"/></w:r>"
        });
        self.open_run(&f);
        self.buf
            .extend_from_slice(b"<w:instrText xml:space=\"preserve\"> ");
        plain(&mut self.buf, fld.instruction.trim());
        self.buf.extend_from_slice(b" </w:instrText></w:r>");
        self.open_run(&f);
        self.buf
            .extend_from_slice(b"<w:fldChar w:fldCharType=\"separate\"/></w:r>");
        if !fld.result.is_empty() {
            self.text(&fld.result, &f)?;
        }
        self.open_run(&f);
        self.buf
            .extend_from_slice(b"<w:fldChar w:fldCharType=\"end\"/></w:r>");
        Ok(())
    }

    pub fn note_reference(&mut self, footnote: bool, id: u32, f: &RunFormat) -> Result<()> {
        self.in_para("note reference")?;
        if self.kind != PartKind::Body {
            return Err(invalid(
                "A note reference goes in the body (not in a header, footer, note or comment)",
            ));
        }
        if !self.notes_used.insert((footnote, id)) {
            return Err(invalid(
                "A footnote or endnote can be referenced once; make another note for the second mark",
            ));
        }
        if let Some(p) = self.para.as_mut() {
            p.notes.push((footnote, id));
        }
        let mut g = f.clone();
        if g.style.is_none() {
            g.style = Some(
                if footnote {
                    "FootnoteReference"
                } else {
                    "EndnoteReference"
                }
                .into(),
            );
        }
        self.open_run(&g);
        self.buf.extend_from_slice(if footnote {
            b"<w:footnoteReference w:id=\"" as &[u8]
        } else {
            b"<w:endnoteReference w:id=\""
        });
        num_i(&mut self.buf, i64::from(id));
        self.buf.extend_from_slice(b"\"/></w:r>");
        Ok(())
    }

    pub fn begin_link(&mut self, l: &Link<'_>) -> Result<()> {
        let p = self.in_para("begin_link")?;
        if p.link.is_some() {
            return Err(invalid("Hyperlinks do not nest; call end_link first"));
        }
        // Check the target before touching any state: a refused link leaves nothing behind.
        match l.target {
            LinkTarget::External(url) => {
                if url.is_empty() || url.len() > 4096 || url.chars().any(char::is_control) {
                    return Err(invalid(
                        "A hyperlink address is 1 to 4096 characters without control characters",
                    ));
                }
                if self.safe {
                    check_scheme(url)?;
                }
            }
            LinkTarget::Anchor(name) => check_bookmark(name)?,
        }
        if let Some(p) = self.para.as_mut() {
            p.link = Some(l.style_runs);
        }
        let tip = l.tooltip;
        match l.target {
            LinkTarget::External(url) => {
                if url.is_empty() || url.len() > 4096 || url.chars().any(char::is_control) {
                    return Err(invalid(
                        "A hyperlink address is 1 to 4096 characters without control characters",
                    ));
                }
                if self.safe {
                    check_scheme(url)?;
                }
                let id = self.rel_for_url(url);
                self.buf.extend_from_slice(b"<w:hyperlink r:id=\"");
                self.buf.extend_from_slice(id.as_bytes());
                self.buf.extend_from_slice(b"\"");
            }
            LinkTarget::Anchor(name) => {
                check_bookmark(name)?;
                self.anchors.push(name.to_string());
                self.buf.extend_from_slice(b"<w:hyperlink");
                attr_str(&mut self.buf, "w:anchor", name);
            }
        }
        if let Some(t) = tip {
            attr_str(&mut self.buf, "w:tooltip", t);
        }
        self.buf.extend_from_slice(b" w:history=\"1\">");
        Ok(())
    }

    pub fn end_link(&mut self) -> Result<()> {
        let p = self.in_para("end_link")?;
        if p.link.take().is_none() {
            return Err(invalid("end_link without begin_link"));
        }
        self.buf.extend_from_slice(b"</w:hyperlink>");
        Ok(())
    }

    fn rel_for_url(&mut self, url: &str) -> String {
        for r in &self.rels {
            if let PartRel::Hyperlink { id, url: u } = r {
                if u == url {
                    return id.clone();
                }
            }
        }
        let id = format!("rId{}", self.next_rid);
        self.next_rid += 1;
        self.rels.push(PartRel::Hyperlink {
            id: id.clone(),
            url: url.to_string(),
        });
        id
    }

    fn rel_for_image(&mut self, image: &Image, fallback: bool) -> String {
        let want: &Arc<[u8]> = match (&image.fallback, fallback) {
            (Some(f), true) => f,
            _ => &image.data,
        };
        for r in &self.rels {
            if let PartRel::Image { id, image: i } = r {
                let have = match (&i.fallback, fallback) {
                    (Some(f), true) => f,
                    _ => &i.data,
                };
                if Arc::ptr_eq(have, want) {
                    return id.clone();
                }
            }
        }
        let id = format!("rId{}", self.next_rid);
        self.next_rid += 1;
        // For the fallback, store the PNG as the image to write.
        let stored = if fallback {
            match &image.fallback {
                Some(f) => Image {
                    data: Arc::clone(f),
                    format: super::image::ImageFormat::Png,
                    fallback: Some(Arc::clone(f)),
                    width_px: image.width_px,
                    height_px: image.height_px,
                    dpi: image.dpi,
                },
                None => image.clone(),
            }
        } else {
            image.clone()
        };
        self.rels.push(PartRel::Image {
            id: id.clone(),
            image: stored,
        });
        id
    }

    pub fn picture(
        &mut self,
        p: &InlinePicture,
        f: &RunFormat,
        max_width: Option<Length>,
    ) -> Result<()> {
        self.in_para("picture")?;
        f.check()?;
        let (cx, cy) = p.extent(max_width)?;
        let svg = p.image.format == super::image::ImageFormat::Svg;
        let (embed, svg_embed) = if svg {
            (
                self.rel_for_image(&p.image, true),
                Some(self.rel_for_image(&p.image, false)),
            )
        } else {
            (self.rel_for_image(&p.image, false), None)
        };
        let id = self.next_id();
        self.open_run(f);
        p.write(&mut self.buf, &embed, svg_embed.as_deref(), id, cx, cy);
        self.buf.extend_from_slice(b"</w:r>");
        Ok(())
    }

    /// A text watermark, in a header paragraph.
    pub fn watermark(&mut self, w: &super::shape::Watermark) -> Result<()> {
        self.in_para("watermark")?;
        if self.kind != PartKind::Header {
            return Err(invalid("A watermark goes in a header"));
        }
        w.check()?;
        let id = self.next_id();
        w.write(&mut self.buf, id);
        Ok(())
    }

    pub fn begin_text_box(&mut self, t: &super::shape::TextBox) -> Result<()> {
        self.no_para("begin_text_box")?;
        self.container_ok("A text box")?;
        if !matches!(
            self.kind,
            PartKind::Body | PartKind::Header | PartKind::Footer
        ) {
            return Err(invalid(
                "A text box goes in the body, a header or a footer, not in a note or comment",
            ));
        }
        if self.stack.iter().any(|l| matches!(l, Level::TextBox)) {
            return Err(invalid("A text box cannot hold another text box"));
        }
        t.check()?;
        if self.last_table {
            self.buf.extend_from_slice(b"<w:p/>");
        }
        let id = self.next_id();
        self.last_para = None;
        t.write_open(&mut self.buf, id);
        self.stack.push(Level::TextBox);
        self.last_table = false;
        Ok(())
    }

    pub fn end_text_box(&mut self, t: &super::shape::TextBox) -> Result<()> {
        self.no_para("end_text_box")?;
        match self.stack.last() {
            Some(Level::TextBox) => {}
            Some(_) => return Err(invalid("end_text_box: finish the open table first")),
            None => return Err(invalid("end_text_box: no text box is open")),
        }
        // A text box ends with a paragraph (and has at least one).
        if self.buf.ends_with(b"<w:txbxContent>") || self.last_table {
            self.buf.extend_from_slice(b"<w:p/>");
        }
        t.write_close(&mut self.buf);
        self.stack.pop();
        self.last_table = false;
        Ok(())
    }

    pub fn bookmark_start(&mut self, name: &str) -> Result<()> {
        self.in_para("bookmark")?;
        check_bookmark(name)?;
        if !self.names.insert(name) {
            return Err(invalid(format!("Bookmark \"{name}\" is defined twice")));
        }
        self.bookmarks.insert(name.to_string());
        let id = self.next_id();
        self.buf.extend_from_slice(b"<w:bookmarkStart w:id=\"");
        num_i(&mut self.buf, i64::from(id));
        self.buf.extend_from_slice(b"\" w:name=\"");
        attr(&mut self.buf, name);
        self.buf.extend_from_slice(b"\"/>");
        if let Some(p) = self.para.as_mut() {
            p.bookmarks.push((name.to_string(), id));
            p.all_bookmarks.push(name.to_string());
        }
        Ok(())
    }

    pub fn bookmark_end(&mut self, name: &str) -> Result<()> {
        let p = self.in_para("bookmark")?;
        let Some(i) = p.bookmarks.iter().rposition(|(n, _)| n == name) else {
            return Err(invalid(format!(
                "Bookmark \"{name}\" was not started in this paragraph"
            )));
        };
        let (_, id) = p.bookmarks.remove(i);
        self.buf.extend_from_slice(b"<w:bookmarkEnd w:id=\"");
        num_i(&mut self.buf, i64::from(id));
        self.buf.extend_from_slice(b"\"/>");
        Ok(())
    }

    fn comment_part_ok(&self) -> Result<()> {
        if self.kind != PartKind::Body {
            return Err(invalid(
                "A comment is anchored in the body (not in a header, footer, note or comment)",
            ));
        }
        Ok(())
    }

    pub fn comment_start(&mut self, id: u32) -> Result<()> {
        self.in_para("comment")?;
        self.comment_part_ok()?;
        if !self.comments_used.insert(id) {
            return Err(invalid("A comment can mark one range"));
        }
        let p = self.in_para("comment")?;
        p.comment_refs.push(id);
        p.comments.push(id);
        self.buf.extend_from_slice(b"<w:commentRangeStart w:id=\"");
        num_i(&mut self.buf, i64::from(id));
        self.buf.extend_from_slice(b"\"/>");
        Ok(())
    }

    pub fn comment_end(&mut self, id: u32) -> Result<()> {
        self.comment_part_ok()?;
        let p = self.in_para("comment")?;
        let Some(i) = p.comments.iter().rposition(|c| *c == id) else {
            return Err(invalid(
                "The comment range was not started in this paragraph",
            ));
        };
        p.comments.remove(i);
        self.buf.extend_from_slice(b"<w:commentRangeEnd w:id=\"");
        num_i(&mut self.buf, i64::from(id));
        self.buf.extend_from_slice(b"\"/><w:r><w:rPr><w:rStyle w:val=\"CommentReference\"/></w:rPr><w:commentReference w:id=\"");
        num_i(&mut self.buf, i64::from(id));
        self.buf.extend_from_slice(b"\"/></w:r>");
        Ok(())
    }

    // --------------------------------------------------------------------------------------- tables

    pub fn begin_table(&mut self, t: &TableFormat, text_width: Length) -> Result<()> {
        self.no_para("begin_table")?;
        self.container_ok("A table")?;
        t.check()?;
        if let Some(s) = &t.style {
            self.use_style(StyleKind::Table, s);
        }
        if self.last_table {
            // Two tables with nothing between them would merge into one in Word.
            self.buf.extend_from_slice(b"<w:p/>");
        }
        self.last_para = None;
        t.write_open(&mut self.buf, text_width);
        let n = t.grid_len();
        let grid: Vec<Length> = (0..n)
            .map(|i| {
                t.columns
                    .get(i)
                    .copied()
                    .unwrap_or(Length(text_width.0.max(1) / n.max(1) as i32))
            })
            .collect();
        self.stack.push(Level::Table {
            grid,
            rtl: t.rtl,
            rows: 0,
            prev: Vec::new(),
        });
        Ok(())
    }

    pub fn begin_row(&mut self, r: &RowFormat) -> Result<()> {
        self.no_para("begin_row")?;
        match self.stack.last_mut() {
            Some(Level::Table { rows, .. }) => *rows += 1,
            _ => return Err(invalid("begin_row: a row goes in a table; start one first")),
        }
        self.buf.extend_from_slice(b"<w:tr>");
        r.write(&mut self.buf);
        self.stack.push(Level::Row {
            col: 0,
            cells: 0,
            cur: Vec::new(),
        });
        Ok(())
    }

    pub fn begin_cell(&mut self, c: &CellFormat) -> Result<()> {
        self.no_para("begin_cell")?;
        c.check()?;
        let (col, grid_w, rtl_table) = {
            let n = self.stack.len();
            let table = n.checked_sub(2).and_then(|i| self.stack.get(i));
            let (grid, rtl, prev) = match table {
                Some(Level::Table {
                    grid, rtl, prev, ..
                }) => (grid, *rtl, prev),
                _ => return Err(invalid("begin_cell: a cell goes in a row; start one first")),
            };
            let col = match self.stack.last() {
                Some(Level::Row { col, .. }) => *col,
                _ => return Err(invalid("begin_cell: a cell goes in a row; start one first")),
            };
            let end = col + usize::from(c.span);
            if end > grid.len() {
                return Err(invalid(format!(
                    "A cell spans columns {} to {}, but the table has {} columns",
                    col + 1,
                    end,
                    grid.len()
                )));
            }
            if c.v_merge == VMerge::Continue {
                match prev.iter().find(|(pc, _, _)| *pc == col) {
                    None => {
                        return Err(invalid(
                            "A cell continues a vertical merge, but no cell is above it (the first row cannot continue one)",
                        ))
                    }
                    Some((_, span, merged)) => {
                        if !*merged {
                            return Err(invalid(
                                "A cell continues a vertical merge, but the cell above does not start or continue one",
                            ));
                        }
                        if *span != c.span {
                            return Err(invalid(
                                "A cell that continues a vertical merge spans the same columns as the cell above",
                            ));
                        }
                    }
                }
            }
            let w: i32 = grid
                .get(col..end)
                .unwrap_or_default()
                .iter()
                .map(|l| l.0)
                .sum();
            (col, Length(w), rtl)
        };
        let _ = col;
        if let Some(Level::Row { col, cells, cur }) = self.stack.last_mut() {
            cur.push((*col, c.span, c.v_merge != VMerge::None));
            *col += usize::from(c.span);
            *cells += 1;
        }
        self.buf.extend_from_slice(b"<w:tc>");
        c.write(&mut self.buf, Some(grid_w));
        self.stack.push(Level::Cell {
            rtl_table,
            continued: c.v_merge == VMerge::Continue,
        });
        self.last_table = false;
        Ok(())
    }

    /// Whether the innermost table is right to left (its cells' paragraphs usually are too).
    pub fn in_rtl_table(&self) -> bool {
        matches!(
            self.stack.last(),
            Some(Level::Cell {
                rtl_table: true,
                ..
            })
        )
    }

    pub fn end_cell(&mut self) -> Result<()> {
        self.no_para("end_cell")?;
        match self.stack.last() {
            Some(Level::Cell { .. }) => {}
            _ => return Err(invalid("end_cell: no cell is open")),
        }
        // A cell must end with a paragraph (it also needs at least one).
        let empty_cell = self.buf.ends_with(b"</w:tcPr>") || self.buf.ends_with(b"</w:tbl>");
        if empty_cell || self.last_table {
            self.buf.extend_from_slice(b"<w:p/>");
        }
        self.buf.extend_from_slice(b"</w:tc>");
        self.stack.pop();
        self.last_table = false;
        Ok(())
    }

    pub fn end_row(&mut self) -> Result<()> {
        self.no_para("end_row")?;
        let grid_len = match self
            .stack
            .len()
            .checked_sub(2)
            .and_then(|i| self.stack.get(i))
        {
            Some(Level::Table { grid, .. }) => grid.len(),
            _ => return Err(invalid("end_row: no row is open")),
        };
        let (col, cells) = match self.stack.last() {
            Some(Level::Row { col, cells, .. }) => (*col, *cells),
            Some(Level::Cell { .. }) => return Err(invalid("end_row: finish the open cell first")),
            _ => return Err(invalid("end_row: no row is open")),
        };
        if cells == 0 {
            return Err(invalid("A row needs at least one cell"));
        }
        // Rows shorter than the grid are padded with empty cells.
        for _ in col..grid_len {
            self.begin_cell(&CellFormat::default())?;
            self.end_cell()?;
        }
        self.buf.extend_from_slice(b"</w:tr>");
        if let Some(Level::Row { cur, .. }) = self.stack.pop() {
            if let Some(Level::Table { prev, .. }) = self.stack.last_mut() {
                *prev = cur;
            }
        }
        Ok(())
    }

    pub fn end_table(&mut self) -> Result<()> {
        self.no_para("end_table")?;
        match self.stack.last() {
            Some(Level::Table { rows, .. }) => {
                if *rows == 0 {
                    return Err(invalid("A table needs at least one row"));
                }
            }
            Some(Level::Row { .. }) => return Err(invalid("end_table: finish the open row first")),
            Some(Level::Cell { .. }) => {
                return Err(invalid("end_table: finish the open cell first"))
            }
            Some(Level::TextBox) | None => return Err(invalid("end_table: no table is open")),
        }
        self.stack.pop();
        self.buf.extend_from_slice(b"</w:tbl>");
        self.last_table = true;
        Ok(())
    }

    /// Whether the last thing at the top level is a table (then a paragraph must follow).
    pub fn ends_with_table(&self) -> bool {
        self.stack.is_empty() && self.last_table
    }

    /// Put a section's properties into the last paragraph, or into a new empty one when the last thing is
    /// not a paragraph. `sect` is a complete `<w:sectPr>`.
    pub fn attach_section(&mut self, sect: &[u8]) -> Result<()> {
        self.no_para("A section break")?;
        if !self.stack.is_empty() {
            return Err(invalid("A section cannot end inside a table"));
        }
        match self.last_para.take() {
            Some(lp) => {
                let mut ins = Vec::with_capacity(sect.len() + 16);
                if !lp.had_ppr {
                    ins.extend_from_slice(b"<w:pPr>");
                }
                ins.extend_from_slice(sect);
                if !lp.had_ppr {
                    ins.extend_from_slice(b"</w:pPr>");
                }
                let at = lp.ppr_at.min(self.buf.len());
                self.buf.splice(at..at, ins);
            }
            None => {
                self.buf.extend_from_slice(b"<w:p><w:pPr>");
                self.buf.extend_from_slice(sect);
                self.buf.extend_from_slice(b"</w:pPr></w:p>");
            }
        }
        self.last_table = false;
        Ok(())
    }

    // ------------------------------------------------------------------------------ table of contents

    pub fn toc(
        &mut self,
        o: &TocOptions,
        entries: &[TocEntry<'_>],
        section_width: Length,
    ) -> Result<()> {
        let tab_at = o.text_width.unwrap_or(section_width);
        self.no_para("toc")?;
        self.container_ok("A table of contents")?;
        let (lo, hi) = o.levels;
        if lo == 0 || hi > 9 || lo > hi {
            return Err(invalid("The levels of a table of contents are 1 to 9"));
        }
        // Everything is checked before the first byte is written: a failure must leave nothing behind.
        for e in entries {
            if e.level == 0 || e.level > 9 {
                return Err(invalid("A table of contents entry has a level of 1 to 9"));
            }
            if let Some(b) = e.bookmark {
                check_bookmark(b)?;
            }
        }
        self.uses_fields = true;
        let mut instr = format!("TOC \\o \"{lo}-{hi}\"");
        if o.hyperlinks {
            instr.push_str(" \\h");
        }
        instr.push_str(" \\z");
        if o.use_outline_levels {
            instr.push_str(" \\u");
        }
        let begin = |s: &mut Self, dirty: bool| {
            s.buf
                .extend_from_slice(b"<w:r><w:fldChar w:fldCharType=\"begin\"");
            if dirty {
                s.buf.extend_from_slice(b" w:dirty=\"true\"");
            }
            s.buf
                .extend_from_slice(b"/></w:r><w:r><w:instrText xml:space=\"preserve\"> ");
            s.buf.extend_from_slice(instr.as_bytes());
            s.buf.extend_from_slice(
                b" </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>",
            );
        };
        let end = b"<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>";
        if entries.is_empty() {
            self.last_para = None;
            self.buf.extend_from_slice(b"<w:p>");
            begin(self, o.dirty);
            self.buf.extend_from_slice(end);
            self.buf.extend_from_slice(b"</w:p>");
            self.last_table = false;
            return Ok(());
        }
        let n = entries.len();
        for (i, e) in entries.iter().enumerate() {
            let pf = ParaFormat::default()
                .style(&format!("TOC{}", e.level))
                .tab(super::format::TabStop::new(tab_at, TabKind::Right).leader(TabLeader::Dot));
            self.begin_paragraph(&pf)?;
            if i == 0 {
                begin(self, o.dirty);
            }
            let rf = RunFormat::default();
            if let Some(b) = e.bookmark.filter(|_| o.hyperlinks) {
                self.begin_link(&Link {
                    target: LinkTarget::Anchor(b),
                    tooltip: None,
                    style_runs: false,
                })?;
            }
            self.text(e.text, &rf)?;
            self.tab(&rf)?;
            match e.bookmark.filter(|_| o.hyperlinks) {
                // As Word writes a table of contents: the page number is a PAGEREF field to the heading's
                // bookmark, so it follows the heading when the fields are updated.
                Some(b) => {
                    self.field(&Field::page_ref(b, e.page), &rf)?;
                    self.end_link()?;
                }
                None => self.text(e.page, &rf)?,
            }
            if i + 1 == n {
                self.buf.extend_from_slice(end);
            }
            self.end_paragraph()?;
        }
        Ok(())
    }

    /// Everything that must be closed has been.
    pub fn check_closed(&self, what: &str) -> Result<()> {
        if self.para.is_some() {
            return Err(invalid(format!("{what}: a paragraph is still open")));
        }
        if !self.stack.is_empty() {
            return Err(invalid(format!("{what}: a table is still open")));
        }
        Ok(())
    }

    /// The part ends here: a paragraph must be last (a table cannot end a body, header or note).
    pub fn close_part(&mut self) {
        if self.ends_with_table() || self.buf.is_empty() {
            self.buf.extend_from_slice(b"<w:p/>");
            self.last_table = false;
            self.last_para = None;
        }
    }
}

/// Safe mode: a link goes to a web page or an e-mail address, not to a file, a program or a script.
pub(super) fn check_scheme(url: &str) -> Result<()> {
    let u = url.trim_start().to_ascii_lowercase();
    if u.starts_with("http://") || u.starts_with("https://") || u.starts_with("mailto:") {
        Ok(())
    } else {
        Err(invalid(
            "Safe mode: a link must start with http://, https:// or mailto:",
        ))
    }
}

/// Bookmark names: up to 40 characters, starting with a letter or underscore, then letters, digits and
/// underscores.
pub(super) fn check_bookmark(name: &str) -> Result<()> {
    let mut chars = name.chars();
    let ok = match chars.next() {
        Some(c) => {
            (c.is_alphabetic() || c == '_') && chars.all(|c| c.is_alphanumeric() || c == '_')
        }
        None => false,
    };
    if !ok || name.encode_utf16().count() > 40 {
        return Err(invalid(format!(
            "Bookmark \"{name}\": a name is up to 40 letters, digits and underscores, starting with a letter"
        )));
    }
    Ok(())
}

impl Emitter {
    /// Throw the open paragraph away (after an error while writing it).
    pub fn abort_paragraph(&mut self) {
        if let Some(p) = self.para.take() {
            self.buf.truncate(p.start);
            for n in &p.all_bookmarks {
                self.bookmarks.remove(n);
                self.names.remove(n);
            }
            self.anchors.truncate(p.anchors_len);
            self.rels.truncate(p.rels_len);
            self.next_rid = p.rid;
            for n in &p.notes {
                self.notes_used.remove(n);
            }
            for c in &p.comment_refs {
                self.comments_used.remove(c);
            }
            self.last_para = None;
        }
    }
}
