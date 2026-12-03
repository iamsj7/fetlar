//! A streaming Word (.docx) writer: right-to-left and Arabic text, styles, lists, tables, sections, headers
//! and footers, notes, comments, pictures, fields. The output opens in Word without repair.
//!
//! ```
//! use fetlar::write::docx::{DocxOptions, DocxWriter, Inline, ParaFormat, RunFormat};
//!
//! let mut w = DocxWriter::new(Vec::new(), DocxOptions::default()).unwrap();
//! w.paragraph(&ParaFormat::new().style("Heading1").rtl(), &[
//!     Inline::Text("خطة الطوارئ", RunFormat::new().rtl(true)),
//! ]).unwrap();
//! w.paragraph(&ParaFormat::new(), &[
//!     Inline::Text("Plain, ", RunFormat::new()),
//!     Inline::Text("bold", RunFormat::new().bold(true)),
//! ]).unwrap();
//! let bytes = w.finish().unwrap();
//! assert!(bytes.starts_with(b"PK"));
//! ```
//!
//! # Streaming
//!
//! The body goes straight into the zip as you write it: memory stays flat however long the document is. The
//! parts that must be known first (styles, list definitions) are collected and written when you call
//! [`finish`](DocxWriter::finish), so they can be added at any time before it. The same goes for headers,
//! footers, notes and comments: build them with [`define_header`](DocxWriter::define_header) and friends,
//! which run a closure against a fresh part. Only the last paragraph of the body is held back, so a section
//! break can still attach to it. Pictures are kept in memory until `finish` (a zip holds one part at a
//! time).
//!
//! Content that is wrong (a table row longer than the grid, a bookmark twice) fails with
//! [`Error::Invalid`](crate::Error::Invalid) before it is written, and the writer stays usable. An I/O error
//! poisons the writer.

mod emit;
mod export;
mod fonts;
mod format;
mod image;
mod numbering;
mod section;
mod shape;
mod styles;
mod table;
mod types;
mod xml;

pub use emit::{BreakKind, Field, Link, LinkTarget, TocEntry, TocOptions};
pub use export::{from_document, write_document};
pub use fonts::{
    is_missing as font_is_missing, obfuscate as obfuscate_font, EmbeddedFont, FontSlot, MAX_FONTS,
    MAX_FONTS_TOTAL_BYTES, MAX_FONT_BYTES,
};
pub use format::{LineSpacing, Numbering, ParaBorders, ParaFormat, RunFormat, TabStop};
pub use image::{Image, ImageFormat, InlinePicture};
pub use numbering::{ListDef, ListLevel, Suffix};
pub use shape::{TextBox, TextBoxAlign, Watermark};

pub use section::{
    Columns, HeaderFooterId, HeaderFooterRefs, LineNumberRestart, LineNumbers, PageBorders,
    PageMargins, PaperSize, SectionProps, SectionStart,
};
pub use styles::{builtin_name, Defaults, StyleDef, StyleKind, TableStyleDef};
pub use table::{
    CellFormat, Margins, RowFormat, TableBorders, TableCondition, TableConditionFormat,
    TableFormat, TableLook, VMerge, Width,
};
pub use types::{
    has_rtl, Align, Border, BorderStyle, Color, Fonts, Highlight, Lang, Length, NumberFormat,
    Shading, ShadingPattern, TabKind, TabLeader, TextDirection, Underline, VAlign, VertAlign,
};

use super::DateTime;
use crate::error::{invalid, Error, Result};
use emit::{Emitter, Names, PartKind, PartRel};
use numbering::NumInstance;
use rustc_hash::FxHashSet;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use xml::{attr, num_i, plain, DECL};
use zip::write::{SimpleFileOptions, StreamWriter};
use zip::{CompressionMethod, ZipWriter};

const FLUSH_AT: usize = 256 * 1024;
const NS_W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
/// Namespaces for watermarks (VML) and text boxes (DrawingML shapes), declared on the body and on headers and footers.
const NS_EXTRA: &str = " xmlns:v=\"urn:schemas-microsoft-com:vml\" xmlns:o=\"urn:schemas-microsoft-com:office:office\" xmlns:w10=\"urn:schemas-microsoft-com:office:word\" xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" xmlns:wps=\"http://schemas.microsoft.com/office/word/2010/wordprocessingShape\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MAX_PARTS: usize = 800;
const MAX_ENTRIES: usize = 100_000;

/// A custom document property value.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CustomValue {
    Text(String),
    Int(i32),
    Float(f64),
    Bool(bool),
    Date(DateTime),
}

/// Properties shown under File > Info in Word.
#[derive(Clone, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct DocProperties {
    pub title: Option<String>,
    pub subject: Option<String>,
    pub author: Option<String>,
    pub keywords: Option<String>,
    pub comments: Option<String>,
    pub category: Option<String>,
    pub last_modified_by: Option<String>,
    pub company: Option<String>,
    /// The document's language, such as `ar-SA`.
    pub language: Option<String>,
    /// When the document was created. Left out when `None`, so the same input gives the same file.
    pub created: Option<DateTime>,
    pub modified: Option<DateTime>,
    /// Your own properties (File > Info > Properties > Advanced > Custom).
    pub custom: Vec<(String, CustomValue)>,
}

macro_rules! prop_setters {
    ($($name:ident),+ $(,)?) => {
        $(
            #[must_use]
            pub fn $name(mut self, v: &str) -> Self {
                self.$name = Some(v.into());
                self
            }
        )+
    };
}

impl DocProperties {
    prop_setters!(
        title,
        subject,
        author,
        keywords,
        comments,
        category,
        last_modified_by,
        company,
        language,
    );
    #[must_use]
    pub fn created(mut self, v: DateTime) -> Self {
        self.created = Some(v);
        self
    }
    #[must_use]
    pub fn modified(mut self, v: DateTime) -> Self {
        self.modified = Some(v);
        self
    }
    #[must_use]
    pub fn custom(mut self, name: &str, v: CustomValue) -> Self {
        self.custom.push((name.into(), v));
        self
    }
}

/// What the document looks like.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct DocxOptions {
    /// Deflate level, 0 (stored) to 9. Default 4.
    pub compression: u8,
    pub properties: DocProperties,
    /// What a run and a paragraph are before any style applies.
    pub defaults: Defaults,
    /// Ask Word to update every field when it opens the file (it asks the reader to confirm).
    pub update_fields_on_open: bool,
    /// Mirror the margins of facing pages (for books).
    pub mirror_margins: bool,
    /// Distance between default tab stops. Default half an inch.
    pub default_tab_stop: Length,
    /// The author of comments that do not name one.
    pub comment_author: Option<String>,
    /// Allow the document body to grow past 4 GB (writes a ZIP64 entry, which some readers cannot open:
    /// pandoc, older tools). Default `false`: a body over 4 GB is an error.
    pub large_file: bool,
    /// Safe mode, for documents built from input you do not trust (a service, an MCP tool): only fields that
    /// compute from the document itself are allowed (page numbers, dates, sequences, cross-references, tables
    /// of contents, document properties; not `DDE`, `DDEAUTO`, `INCLUDEPICTURE`, `INCLUDETEXT`, `LINK`,
    /// `MACROBUTTON`, ...), links must start with `http://`, `https://` or `mailto:` (no `file:`,
    /// `javascript:` or relative paths), and `update_fields_on_open` is refused. Default `false`; see
    /// [`DocxOptions::safe`].
    pub safe: bool,
    /// TrueType fonts to embed in the file, so Word shows them on machines that do not have them. See
    /// [`EmbeddedFont`].
    pub embedded_fonts: Vec<EmbeddedFont>,
}

impl Default for DocxOptions {
    fn default() -> Self {
        DocxOptions {
            compression: 4,
            properties: DocProperties::default(),
            defaults: Defaults::default(),
            update_fields_on_open: false,
            mirror_margins: false,
            default_tab_stop: Length(720),
            comment_author: None,
            large_file: false,
            safe: false,
            embedded_fonts: Vec::new(),
        }
    }
}

impl DocxOptions {
    /// The options for untrusted input: [`safe`](Self::safe) mode on. A service or MCP tool that writes
    /// documents from what a model or a user sent should start from these (and see `DESIGN.md` for what else
    /// it must restrict: where pictures come from, how large the input may be).
    pub fn safe() -> DocxOptions {
        DocxOptions {
            safe: true,
            ..DocxOptions::default()
        }
    }
    /// Check the options. Fails with [`Error::Invalid`].
    pub fn validate(&self) -> Result<()> {
        if self.compression > 9 {
            return Err(invalid("The compression level must be 0 to 9"));
        }
        if self.safe && self.update_fields_on_open {
            return Err(invalid(
                "Safe mode does not allow update_fields_on_open (Word would ask the reader to run field updates)",
            ));
        }
        if self.default_tab_stop.0 <= 0 || self.default_tab_stop.0 > 31_680 {
            return Err(invalid("The default tab stop is 1 twip to 22 inches"));
        }
        fonts::check_set(&self.embedded_fonts)?;
        self.defaults.check()
    }
    /// Embed a font (see [`EmbeddedFont::from_bytes`]).
    #[must_use]
    pub fn embed_font(mut self, f: EmbeddedFont) -> Self {
        self.embedded_fonts.push(f);
        self
    }
    #[must_use]
    pub fn compression(mut self, v: u8) -> Self {
        self.compression = v;
        self
    }
    #[must_use]
    pub fn properties(mut self, v: DocProperties) -> Self {
        self.properties = v;
        self
    }
    #[must_use]
    pub fn defaults(mut self, v: Defaults) -> Self {
        self.defaults = v;
        self
    }
    #[must_use]
    pub fn update_fields_on_open(mut self, v: bool) -> Self {
        self.update_fields_on_open = v;
        self
    }
    #[must_use]
    pub fn large_file(mut self, v: bool) -> Self {
        self.large_file = v;
        self
    }
    #[must_use]
    pub fn mirror_margins(mut self, v: bool) -> Self {
        self.mirror_margins = v;
        self
    }
}

/// A list definition added with [`DocxWriter::add_list`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ListId(u32);

/// One use of a list definition, from [`DocxWriter::list_instance`] or [`restart_list`](DocxWriter::restart_list):
/// the value for [`ParaFormat::numbering`]. Paragraphs of one instance count together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ListInstance(u32);

impl ListInstance {
    pub(super) fn num_id(self) -> u32 {
        self.0
    }
}

/// A footnote or endnote made with [`DocxWriter::footnote`] or [`endnote`](DocxWriter::endnote).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NoteId {
    id: u32,
    footnote: bool,
}

/// A comment made with [`DocxWriter::comment`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CommentId(u32);

/// One piece of a paragraph, for [`DocxWriter::paragraph`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Inline<'a> {
    Text(&'a str, RunFormat),
    Tab(RunFormat),
    Break(BreakKind),
    Symbol {
        font: &'a str,
        code: u16,
        format: RunFormat,
    },
    Field(Field, RunFormat),
    Note(NoteId, RunFormat),
    Picture(&'a InlinePicture, RunFormat),
    LinkStart(Link<'a>),
    LinkEnd,
    BookmarkStart(&'a str),
    BookmarkEnd(&'a str),
    CommentStart(CommentId),
    CommentEnd(CommentId),
    /// A text watermark; only in a header.
    Watermark(Box<Watermark>),
}

struct HfPart {
    header: bool,
    xml: Vec<u8>,
    rels: Vec<PartRel>,
}

struct NotePart {
    xml: Vec<u8>,
    rels: Vec<PartRel>,
}

struct CommentPart {
    author: String,
    initials: String,
    date: Option<DateTime>,
    xml: Vec<u8>,
    rels: Vec<PartRel>,
}

/// Forwards bytes until closed; a closed gate swallows them. Lets an abandoned writer drop without the zip
/// writing a central directory behind its back.
struct Gate<W: Write> {
    inner: W,
    closed: Arc<AtomicBool>,
}

impl<W: Write> Write for Gate<W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.closed.load(Ordering::Relaxed) {
            return Ok(b.len());
        }
        let r = self.inner.write(b);
        if r.is_err() {
            self.closed.store(true, Ordering::Relaxed);
        }
        r
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if self.closed.load(Ordering::Relaxed) {
            return Ok(());
        }
        let r = self.inner.flush();
        if r.is_err() {
            self.closed.store(true, Ordering::Relaxed);
        }
        r
    }
}

type Zip<W> = ZipWriter<StreamWriter<Gate<W>>>;

fn io_err(e: &std::io::Error) -> Error {
    let message = if e.to_string().contains("Large file option") {
        "A part of the file is over 4 GB. Turn on `large_file` to write it (ZIP64: some readers, such as pandoc, cannot open such files)".to_string()
    } else {
        e.to_string()
    };
    Error::Io {
        kind: e.kind(),
        message,
    }
}

fn zip_err(e: zip::result::ZipError) -> Error {
    match e {
        zip::result::ZipError::Io(e) => io_err(&e),
        other => Error::Io {
            kind: std::io::ErrorKind::Other,
            message: other.to_string(),
        },
    }
}

/// Writes a Word document to any [`Write`] (no seeking needed).
///
/// Call [`finish`](Self::finish) to get a complete file. Dropping the writer without it leaves an
/// incomplete file: discard it.
pub struct DocxWriter<W: Write> {
    zip: Option<Zip<W>>,
    closed: Arc<AtomicBool>,
    opts: DocxOptions,
    body: Emitter,
    /// Parts being built by a closure (innermost last).
    parts: Vec<Emitter>,
    doc_started: bool,
    styles: Vec<StyleDef>,
    lists: Vec<ListDef>,
    nums: Vec<NumInstance>,
    /// The list instance Heading 1 to 9 are numbered with (the styles carry it).
    heading_num: Option<u32>,
    /// The text boxes being written (innermost last).
    boxes: Vec<TextBox>,
    hf: Vec<HfPart>,
    footnotes: Vec<NotePart>,
    endnotes: Vec<NotePart>,
    comments: Vec<CommentPart>,
    section: SectionProps,
    even_odd: bool,
    names: Arc<Names>,
    anchors: Vec<String>,
    uses_fields: bool,
    styles_used: FxHashSet<(StyleKind, String)>,
    ids: Arc<AtomicU32>,
    /// The next relationship id of the footnotes, endnotes and comments parts (each part has one list).
    note_rid: [u32; 3],
    poisoned: bool,
}

impl<W: Write> DocxWriter<W> {
    /// Start a document. Fails with [`Error::Invalid`] if the options are not valid.
    pub fn new(inner: W, opts: DocxOptions) -> Result<Self> {
        opts.validate()?;
        let closed = Arc::new(AtomicBool::new(false));
        let zip = ZipWriter::new_stream(Gate {
            inner,
            closed: Arc::clone(&closed),
        });
        let ids = Arc::new(AtomicU32::new(1));
        let names = Arc::new(Names::default());
        Ok(DocxWriter {
            zip: Some(zip),
            closed,
            body: Emitter::new(
                PartKind::Body,
                Arc::clone(&ids),
                1000,
                Arc::clone(&names),
                opts.safe,
            ),
            parts: Vec::new(),
            opts,
            doc_started: false,
            styles: Vec::new(),
            lists: Vec::new(),
            nums: Vec::new(),
            heading_num: None,
            boxes: Vec::new(),
            hf: Vec::new(),
            footnotes: Vec::new(),
            endnotes: Vec::new(),
            comments: Vec::new(),
            section: SectionProps::default(),
            even_odd: false,
            names: Arc::clone(&names),
            anchors: Vec::new(),
            uses_fields: false,
            styles_used: FxHashSet::default(),
            ids,
            note_rid: [1; 3],
            poisoned: false,
        })
    }

    fn check(&self) -> Result<()> {
        if self.poisoned {
            Err(Error::Io {
                kind: std::io::ErrorKind::Other,
                message: "An earlier write failed; the DOCX writer can't continue".into(),
            })
        } else if self.zip.is_none() {
            Err(invalid("The DOCX writer was already finished"))
        } else {
            Ok(())
        }
    }

    fn em(&mut self) -> &mut Emitter {
        match self.parts.last_mut() {
            Some(e) => e,
            None => &mut self.body,
        }
    }

    // ------------------------------------------------------------------------ zip plumbing

    fn start_part(&mut self, name: &str) -> Result<()> {
        let level = i64::from(self.opts.compression);
        let mut o = SimpleFileOptions::default()
            .large_file(self.opts.large_file && name == "word/document.xml");
        o = if level == 0 {
            o.compression_method(CompressionMethod::Stored)
        } else {
            o.compression_method(CompressionMethod::Deflated)
                .compression_level(Some(level))
        };
        let Some(z) = self.zip.as_mut() else {
            return Err(invalid("The DOCX writer was already finished"));
        };
        z.start_file(name, o).map_err(|e| {
            self.poisoned = true;
            zip_err(e)
        })
    }

    fn put(&mut self, name: &str, data: &[u8]) -> Result<()> {
        self.start_part(name)?;
        self.write_raw(data)
    }

    fn write_raw(&mut self, data: &[u8]) -> Result<()> {
        let Some(z) = self.zip.as_mut() else {
            return Err(invalid("The DOCX writer was already finished"));
        };
        z.write_all(data).map_err(|e| {
            self.poisoned = true;
            io_err(&e)
        })
    }

    fn ensure_document(&mut self) -> Result<()> {
        if self.doc_started {
            return Ok(());
        }
        self.start_part("word/document.xml")?;
        self.doc_started = true;
        let mut h = Vec::with_capacity(512);
        h.extend_from_slice(DECL);
        h.extend_from_slice(
            format!(
                "<w:document xmlns:w=\"{NS_W}\" xmlns:r=\"{NS_R}\" xmlns:wp=\"{NS_WP}\"{NS_EXTRA}><w:body>"
            )
            .as_bytes(),
        );
        self.write_raw(&h)
    }

    /// Hand finished bytes of the body to the zip once enough have piled up.
    fn after(&mut self) -> Result<()> {
        if !self.parts.is_empty() || self.body.buf.len() < FLUSH_AT {
            return Ok(());
        }
        self.flush_body()
    }

    fn flush_body(&mut self) -> Result<()> {
        let n = self.body.flushable();
        if n == 0 {
            return Ok(());
        }
        self.ensure_document()?;
        let chunk = self.body.buf.get(..n).unwrap_or_default().to_vec();
        self.write_raw(&chunk)?;
        self.body.consumed(n);
        Ok(())
    }

    // ------------------------------------------------------------------------------ paragraphs

    /// Start a paragraph. Write its runs with [`text`](Self::text) and friends, then
    /// [`end_paragraph`](Self::end_paragraph).
    pub fn begin_paragraph(&mut self, f: &ParaFormat) -> Result<()> {
        self.check()?;
        self.check_numbering(f)?;
        self.em().begin_paragraph(f)
    }

    /// The list instance of a paragraph must exist, and so must its level.
    fn check_numbering(&self, f: &ParaFormat) -> Result<()> {
        let Some(n) = f.numbering else {
            return Ok(());
        };
        if n.num_id == 0 {
            return Ok(());
        }
        let def = (n.num_id as usize)
            .checked_sub(1)
            .and_then(|i| self.nums.get(i))
            .and_then(|inst| self.lists.get(inst.abstract_id as usize));
        match def {
            None => Err(invalid(
                "The paragraph is numbered with a list instance this writer did not make (use list_instance)",
            )),
            Some(d) if usize::from(n.level) >= d.levels.len() => Err(invalid(format!(
                "The list has {} levels; the paragraph asks for level {}",
                d.levels.len(),
                n.level
            ))),
            Some(_) => Ok(()),
        }
    }

    pub fn end_paragraph(&mut self) -> Result<()> {
        self.check()?;
        self.em().end_paragraph()?;
        self.after()
    }

    /// A run of text. Tabs, line feeds and carriage returns in it become tabs and line breaks; characters
    /// XML cannot hold are dropped.
    pub fn text(&mut self, s: &str, f: &RunFormat) -> Result<()> {
        self.check()?;
        self.em().text(s, f)
    }

    pub fn tab(&mut self, f: &RunFormat) -> Result<()> {
        self.check()?;
        self.em().tab(f)
    }

    /// A hyphen that never breaks the line.
    pub fn no_break_hyphen(&mut self, f: &RunFormat) -> Result<()> {
        self.check()?;
        self.em().no_break_hyphen(f)
    }

    pub fn line_break(&mut self, kind: BreakKind, f: &RunFormat) -> Result<()> {
        self.check()?;
        self.em().line_break(kind, f)
    }

    /// A character of a symbol font such as Wingdings: `code` is its code in that font.
    pub fn symbol(&mut self, font: &str, code: u16, f: &RunFormat) -> Result<()> {
        self.check()?;
        self.em().symbol(font, code, f)
    }

    pub fn field(&mut self, fld: &Field, f: &RunFormat) -> Result<()> {
        self.check()?;
        self.em().field(fld, f)
    }

    /// The mark of a footnote or endnote made earlier.
    pub fn note_reference(&mut self, n: NoteId, f: &RunFormat) -> Result<()> {
        self.check()?;
        let count = if n.footnote {
            self.footnotes.len()
        } else {
            self.endnotes.len()
        };
        if n.id == 0 || n.id as usize > count {
            return Err(invalid("The note does not belong to this writer"));
        }
        self.em().note_reference(n.footnote, n.id, f)
    }

    /// A text watermark: write it in a paragraph of a header (see [`define_header`](Self::define_header)).
    pub fn watermark(&mut self, w: &Watermark) -> Result<()> {
        self.check()?;
        self.em().watermark(w)
    }

    /// Start a text box (an anchored frame with paragraphs and tables in it); write its content like a
    /// table cell's, then [`end_text_box`](Self::end_text_box). Not in a note or comment, and not in
    /// another text box.
    pub fn begin_text_box(&mut self, t: &TextBox) -> Result<()> {
        self.check()?;
        self.em().begin_text_box(t)?;
        self.boxes.push(t.clone());
        Ok(())
    }

    pub fn end_text_box(&mut self) -> Result<()> {
        self.check()?;
        let t = self
            .boxes
            .last()
            .cloned()
            .ok_or_else(|| invalid("end_text_box: no text box is open"))?;
        self.em().end_text_box(&t)?;
        self.boxes.pop();
        self.after()
    }

    pub fn picture(&mut self, p: &InlinePicture, f: &RunFormat) -> Result<()> {
        self.check()?;
        let w = self.section.text_width();
        self.em().picture(p, f, Some(w))
    }

    pub fn begin_link(&mut self, l: &Link<'_>) -> Result<()> {
        self.check()?;
        self.em().begin_link(l)
    }

    pub fn end_link(&mut self) -> Result<()> {
        self.check()?;
        self.em().end_link()
    }

    /// Start a bookmark at this point of the paragraph; end it in the same paragraph. Names are 40 letters,
    /// digits or underscores at most, starting with a letter.
    pub fn bookmark_start(&mut self, name: &str) -> Result<()> {
        self.check()?;
        self.em().bookmark_start(name)
    }

    pub fn bookmark_end(&mut self, name: &str) -> Result<()> {
        self.check()?;
        self.em().bookmark_end(name)
    }

    pub fn comment_start(&mut self, c: CommentId) -> Result<()> {
        self.check()?;
        self.known_comment(c)?;
        self.em().comment_start(c.0)
    }

    fn known_comment(&self, c: CommentId) -> Result<()> {
        if c.0 as usize >= self.comments.len() {
            return Err(invalid("The comment does not belong to this writer"));
        }
        Ok(())
    }

    pub fn comment_end(&mut self, c: CommentId) -> Result<()> {
        self.check()?;
        self.known_comment(c)?;
        self.em().comment_end(c.0)
    }

    /// A whole paragraph from its pieces.
    pub fn paragraph(&mut self, f: &ParaFormat, parts: &[Inline<'_>]) -> Result<()> {
        self.begin_paragraph(f)?;
        let r = self.inlines(parts);
        if r.is_err() {
            // Leave the writer usable: close what is open.
            self.abort_paragraph();
            return r;
        }
        let r = self.end_paragraph();
        if r.is_err() {
            self.abort_paragraph();
        }
        r
    }

    fn inlines(&mut self, parts: &[Inline<'_>]) -> Result<()> {
        for p in parts {
            match p {
                Inline::Text(t, f) => self.text(t, f)?,
                Inline::Tab(f) => self.tab(f)?,
                Inline::Break(k) => self.line_break(*k, &RunFormat::default())?,
                Inline::Symbol { font, code, format } => self.symbol(font, *code, format)?,
                Inline::Field(fl, f) => self.field(fl, f)?,
                Inline::Note(n, f) => self.note_reference(*n, f)?,
                Inline::Picture(pic, f) => self.picture(pic, f)?,
                Inline::LinkStart(l) => self.begin_link(l)?,
                Inline::LinkEnd => self.end_link()?,
                Inline::BookmarkStart(n) => self.bookmark_start(n)?,
                Inline::BookmarkEnd(n) => self.bookmark_end(n)?,
                Inline::CommentStart(c) => self.comment_start(*c)?,
                Inline::CommentEnd(c) => self.comment_end(*c)?,
                Inline::Watermark(w) => self.watermark(w)?,
            }
        }
        Ok(())
    }

    /// Drop the paragraph being built after an error, back to the state before it started.
    fn abort_paragraph(&mut self) {
        let e = self.em();
        e.abort_paragraph();
    }

    /// One paragraph with a single run of text.
    pub fn text_paragraph(&mut self, f: &ParaFormat, text: &str, r: &RunFormat) -> Result<()> {
        self.begin_paragraph(f)?;
        if let Err(e) = self.text(text, r) {
            self.abort_paragraph();
            return Err(e);
        }
        let r = self.end_paragraph();
        if r.is_err() {
            self.abort_paragraph();
        }
        r
    }

    /// A heading of `level` 1 to 9 (style `Heading1` and so on).
    pub fn heading(&mut self, level: u8, text: &str) -> Result<()> {
        if !(1..=9).contains(&level) {
            return Err(invalid("A heading has a level of 1 to 9"));
        }
        let f = ParaFormat::new().style(&format!("Heading{level}"));
        self.text_paragraph(&f, text, &RunFormat::default())
    }

    /// A page break in a paragraph of its own.
    pub fn page_break(&mut self) -> Result<()> {
        self.begin_paragraph(&ParaFormat::default())?;
        self.line_break(BreakKind::Page, &RunFormat::default())?;
        self.end_paragraph()
    }

    /// A table of contents field, optionally with entries you know (headings and pages).
    pub fn toc(&mut self, o: &TocOptions, entries: &[TocEntry<'_>]) -> Result<()> {
        self.check()?;
        let tw = self.section.text_width();
        self.em().toc(o, entries, tw)?;
        self.after()
    }

    // --------------------------------------------------------------------------------- tables

    pub fn begin_table(&mut self, t: &TableFormat) -> Result<()> {
        self.check()?;
        let tw = self.section.text_width();
        self.em().begin_table(t, tw)
    }
    pub fn begin_row(&mut self, r: &RowFormat) -> Result<()> {
        self.check()?;
        self.em().begin_row(r)
    }
    /// Start a cell; fill it with paragraphs (or a nested table), then [`end_cell`](Self::end_cell). A cell
    /// left empty gets an empty paragraph, as Word requires.
    pub fn begin_cell(&mut self, c: &CellFormat) -> Result<()> {
        self.check()?;
        self.em().begin_cell(c)
    }
    pub fn end_cell(&mut self) -> Result<()> {
        self.check()?;
        self.em().end_cell()
    }
    /// End a row. A row with fewer cells than the grid has columns is padded with empty cells.
    pub fn end_row(&mut self) -> Result<()> {
        self.check()?;
        self.em().end_row()
    }
    pub fn end_table(&mut self) -> Result<()> {
        self.check()?;
        self.em().end_table()?;
        self.after()
    }

    /// Whether the writer is inside a table cell of a right-to-left table.
    pub fn in_rtl_table(&mut self) -> bool {
        self.em().in_rtl_table()
    }

    // -------------------------------------------------------------------------------- sections

    /// The properties of the section being written. Set them before ending it; the last section's are
    /// written at [`finish`](Self::finish).
    pub fn set_section(&mut self, s: SectionProps) -> Result<()> {
        self.check()?;
        s.check()?;
        self.section = s;
        Ok(())
    }

    /// The properties of the section being written.
    pub fn section(&self) -> &SectionProps {
        &self.section
    }

    /// End the section being written (a section break). The next section starts with the same page setup
    /// and none of the headers and footers (they carry over, as Word's "link to previous"), unless you set
    /// it again with [`set_section`](Self::set_section).
    pub fn end_section(&mut self) -> Result<()> {
        self.check()?;
        if !self.parts.is_empty() {
            return Err(invalid(
                "A section break goes in the body, not in a header or note",
            ));
        }
        let props = self.section.clone();
        self.check_section(&props)?;
        let mut x = Vec::with_capacity(512);
        props.write(&mut x, &|id, _| format!("rId{}", 100 + id.0));
        self.body.attach_section(&x)?;
        let mut next = props;
        next.start = SectionStart::NextPage;
        next.headers = HeaderFooterRefs::default();
        next.footers = HeaderFooterRefs::default();
        next.title_page = false;
        next.page_number_start = None;
        self.section = next;
        self.after()
    }

    /// The built-in styles with the caller's replacing those of the same id.
    fn merged_styles(&self) -> Vec<StyleDef> {
        let mut all = styles::builtin_styles(&self.opts.defaults);
        for u in &self.styles {
            let mut u = u.clone();
            match all.iter_mut().find(|s| s.id == u.id) {
                Some(slot) => {
                    // Replacing Normal (or another default style) keeps it the default of its kind.
                    u.default |= slot.default;
                    *slot = u;
                }
                None => all.push(u),
            }
        }
        if let Some(num_id) = self.heading_num {
            let levels = self
                .nums
                .get(num_id as usize - 1)
                .and_then(|n| self.lists.get(n.abstract_id as usize))
                .map_or(0, |d| d.levels.len());
            for slot in all.iter_mut() {
                let Some(n) = slot
                    .id
                    .strip_prefix("Heading")
                    .and_then(|d| d.parse::<usize>().ok())
                    .filter(|n| (1..=levels).contains(n))
                else {
                    continue;
                };
                if slot.kind == StyleKind::Paragraph && slot.para.numbering.is_none() {
                    slot.para.numbering = Some(Numbering {
                        num_id,
                        level: (n - 1) as u8,
                    });
                }
            }
        }
        all
    }

    /// Every style the content uses, and every style a style refers to, must exist and be of the right kind
    /// (Word would quietly fall back to Normal), and `basedOn` chains must end.
    fn check_styles(&self) -> Result<()> {
        let all = self.merged_styles();
        let kind_of: rustc_hash::FxHashMap<&str, StyleKind> =
            all.iter().map(|s| (s.id.as_str(), s.kind)).collect();
        let mut missing: Vec<&str> = Vec::new();
        for (_, id) in &self.styles_used {
            if !kind_of.contains_key(id.as_str()) {
                missing.push(id);
            }
        }
        for s in &self.styles {
            for r in [&s.based_on, &s.next, &s.link].into_iter().flatten() {
                if !kind_of.contains_key(r.as_str()) {
                    missing.push(r);
                }
            }
        }
        missing.sort_unstable();
        missing.dedup();
        if !missing.is_empty() {
            return Err(invalid(format!(
                "Style{} {} used but not defined (add them with add_style)",
                if missing.len() > 1 { "s" } else { "" },
                missing
                    .iter()
                    .map(|s| format!("\"{s}\""))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let kind_name = |k: StyleKind| match k {
            StyleKind::Paragraph => "paragraph",
            StyleKind::Character => "character",
            StyleKind::Table => "table",
            StyleKind::Numbering => "numbering",
        };
        for s in &self.styles {
            self.check_numbering(&s.para)
                .map_err(|e| invalid(format!("Style \"{}\": {e}", s.id)))?;
        }
        let mut used: Vec<&(StyleKind, String)> = self.styles_used.iter().collect();
        used.sort();
        for (want, id) in used {
            if let Some(have) = kind_of.get(id.as_str()) {
                if have != want {
                    return Err(invalid(format!(
                        "Style \"{id}\" is a {} style but is used as a {} style",
                        kind_name(*have),
                        kind_name(*want)
                    )));
                }
            }
        }
        for s in &self.styles {
            if let Some(b) = &s.based_on {
                let have = kind_of.get(b.as_str()).copied();
                if have != Some(s.kind) {
                    return Err(invalid(format!(
                        "Style \"{}\" ({}) is based on \"{b}\", which is a {} style",
                        s.id,
                        kind_name(s.kind),
                        have.map_or("missing", kind_name)
                    )));
                }
            }
            if let Some(n) = &s.next {
                if s.kind != StyleKind::Paragraph
                    || kind_of.get(n.as_str()) != Some(&StyleKind::Paragraph)
                {
                    return Err(invalid(format!(
                        "Style \"{}\": the next style must be a paragraph style, and only a paragraph style has one",
                        s.id
                    )));
                }
            }
            if let Some(l) = &s.link {
                let ok = matches!(
                    (s.kind, kind_of.get(l.as_str())),
                    (StyleKind::Paragraph, Some(StyleKind::Character))
                        | (StyleKind::Character, Some(StyleKind::Paragraph))
                );
                if !ok {
                    return Err(invalid(format!(
                        "Style \"{}\" links to \"{l}\": a paragraph style links to a character style and the reverse",
                        s.id
                    )));
                }
            }
        }
        // A basedOn chain that never ends makes Word refuse the file.
        let based: rustc_hash::FxHashMap<&str, &str> = all
            .iter()
            .filter_map(|s| s.based_on.as_deref().map(|b| (s.id.as_str(), b)))
            .collect();
        for s in &all {
            let mut cur = s.id.as_str();
            let mut steps = 0;
            while let Some(next) = based.get(cur) {
                steps += 1;
                if steps > all.len() {
                    return Err(invalid(format!(
                        "Style \"{}\" is based on itself through a chain of styles",
                        s.id
                    )));
                }
                cur = next;
            }
        }
        Ok(())
    }

    fn check_section(&mut self, s: &SectionProps) -> Result<()> {
        s.check()?;
        for (refs, header) in [(&s.headers, true), (&s.footers, false)] {
            for id in [refs.default, refs.first, refs.even].into_iter().flatten() {
                match self.hf.get(id.0 as usize) {
                    Some(p) if p.header == header => {}
                    Some(_) => {
                        return Err(invalid(
                            "A header was used as a footer, or the other way round",
                        ))
                    }
                    None => {
                        return Err(invalid(
                            "A header or footer id does not belong to this writer",
                        ))
                    }
                }
            }
            if refs.even.is_some() {
                self.even_odd = true;
            }
        }
        Ok(())
    }

    // ---------------------------------------------------------------------------------- styles

    /// Add a style, or replace the built-in one with the same id (`Heading1`, `Normal`).
    pub fn add_style(&mut self, s: StyleDef) -> Result<()> {
        self.check()?;
        s.check()?;
        if self.styles.iter().any(|x| x.id == s.id) {
            return Err(invalid(format!("Style \"{}\" is defined twice", s.id)));
        }
        // Word identifies styles by name, without regard to case: two ids with one name merge or break.
        let name = s.name.to_lowercase();
        if let Some(x) = self.styles.iter().find(|x| x.name.to_lowercase() == name) {
            return Err(invalid(format!(
                "Style \"{}\" has the name \"{}\", which style \"{}\" already has",
                s.id, s.name, x.id
            )));
        }
        let builtin = styles::builtin_styles(&self.opts.defaults);
        if let Some(x) = builtin
            .iter()
            .find(|x| x.name.to_lowercase() == name && x.id != s.id)
        {
            return Err(invalid(format!(
                "Style \"{}\" has the name \"{}\" of the built-in style \"{}\"",
                s.id, s.name, x.id
            )));
        }
        if let Some(x) = builtin.iter().find(|x| x.id == s.id) {
            if x.name.to_lowercase() != name {
                return Err(invalid(format!(
                    "The built-in style \"{}\" is named \"{}\"; replacing it under another name would make two styles of it",
                    x.id, x.name
                )));
            }
        }
        if s.default {
            let other_default = self
                .styles
                .iter()
                .chain(builtin.iter().filter(|x| x.id != s.id))
                .any(|x| x.default && x.kind == s.kind && x.id != s.id);
            if other_default {
                return Err(invalid(format!(
                    "Style \"{}\" cannot be the default of its kind: another style is",
                    s.id
                )));
            }
        }
        self.styles.push(s);
        Ok(())
    }

    // ---------------------------------------------------------------------------------- lists

    /// Define a list: bullets, numbers, outline numbering, Arabic letters or digits.
    pub fn add_list(&mut self, def: ListDef) -> Result<ListId> {
        self.check()?;
        def.check()?;
        for l in &def.levels {
            if let Some(st) = &l.style {
                self.styles_used.insert((StyleKind::Paragraph, st.clone()));
            }
        }
        if self.lists.len() >= 4000 {
            return Err(invalid("A document has at most 4000 list definitions"));
        }
        self.lists.push(def);
        Ok(ListId(self.lists.len() as u32 - 1))
    }

    /// Number the headings: the levels of `def` become Heading 1, Heading 2 and so on (1, 1.1, 1.1.1), and
    /// the heading styles carry the numbering, so every heading paragraph is numbered, in the table of
    /// contents too. A heading that must stay unnumbered uses [`ParaFormat::no_numbering`].
    pub fn number_headings(&mut self, mut def: ListDef) -> Result<()> {
        self.check()?;
        if self.heading_num.is_some() {
            return Err(invalid("The headings are already numbered"));
        }
        for (i, l) in def.levels.iter_mut().enumerate() {
            l.style = Some(format!("Heading{}", i + 1));
        }
        let id = self.add_list(def)?;
        let inst = self.list_instance(id)?;
        self.heading_num = Some(inst.num_id());
        Ok(())
    }

    /// A list to put paragraphs in: its number goes into [`ParaFormat::numbering`]. The first instance of a
    /// definition continues wherever its paragraphs are; each further instance of the same definition
    /// counts separately and starts again at the level's start (Word continues the count across instances
    /// unless they say otherwise, so the writer says so).
    pub fn list_instance(&mut self, l: ListId) -> Result<ListInstance> {
        self.restart_list(l, &[])
    }

    /// Like [`list_instance`](Self::list_instance), starting levels at the given numbers: `(level, start)`.
    pub fn restart_list(&mut self, l: ListId, starts: &[(u8, u32)]) -> Result<ListInstance> {
        self.check()?;
        if self.lists.get(l.0 as usize).is_none() {
            return Err(invalid("The list does not belong to this writer"));
        }
        if starts.iter().any(|(lvl, _)| *lvl > 8) {
            return Err(invalid("A list has levels 0 to 8"));
        }
        let again = self.nums.iter().any(|n| n.abstract_id == l.0);
        let mut overrides: Vec<(u8, u32)> = starts.to_vec();
        if again || !starts.is_empty() {
            if let Some(def) = self.lists.get(l.0 as usize) {
                for (i, lv) in def.levels.iter().enumerate() {
                    let i = i as u8;
                    if lv.format != NumberFormat::Bullet && !overrides.iter().any(|(x, _)| *x == i)
                    {
                        overrides.push((i, lv.start));
                    }
                }
            }
            overrides.sort_unstable();
        }
        self.nums.push(NumInstance {
            abstract_id: l.0,
            overrides,
        });
        Ok(ListInstance(self.nums.len() as u32))
    }

    // ------------------------------------------------------------- headers, footers, notes

    fn build_part(
        &mut self,
        kind: PartKind,
        f: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<Emitter> {
        self.check()?;
        // Headers and footers are parts of their own (the cap keeps relationship ids below the body's);
        // notes and comments are entries of one part each.
        if matches!(kind, PartKind::Header | PartKind::Footer) && self.hf.len() >= MAX_PARTS {
            return Err(invalid("A document has at most 800 headers and footers"));
        }
        if self
            .footnotes
            .len()
            .max(self.endnotes.len())
            .max(self.comments.len())
            >= MAX_ENTRIES
        {
            return Err(invalid(
                "A document has at most 100,000 footnotes, endnotes or comments",
            ));
        }
        if matches!(
            kind,
            PartKind::Header | PartKind::Footer | PartKind::Comment
        ) && !self.parts.is_empty()
            && self.parts.iter().any(|p| p.kind != PartKind::Body)
            && matches!(kind, PartKind::Header | PartKind::Footer)
        {
            return Err(invalid(
                "A header or footer cannot be built inside another part",
            ));
        }
        let slot = match kind {
            PartKind::Footnote => Some(0),
            PartKind::Endnote => Some(1),
            PartKind::Comment => Some(2),
            _ => None,
        };
        let base = slot
            .and_then(|i| self.note_rid.get(i).copied())
            .unwrap_or(1);
        self.parts.push(Emitter::new(
            kind,
            Arc::clone(&self.ids),
            base,
            Arc::clone(&self.names),
            self.opts.safe,
        ));
        let r = f(self);
        let mut e = match self.parts.pop() {
            Some(e) => e,
            None => return Err(invalid("internal: part stack is empty")),
        };
        let r = r.and_then(|()| e.check_closed("A header, footer, note or comment"));
        if let Err(err) = r {
            // Take back what the failed part claimed.
            for n in &e.bookmarks {
                self.names.remove(n);
            }
            return Err(err);
        }
        e.close_part();
        if let Some(r) = slot.and_then(|i| self.note_rid.get_mut(i)) {
            *r = e.next_rid();
        }
        self.anchors.append(&mut e.anchors);
        self.uses_fields |= e.uses_fields;
        self.styles_used.extend(e.styles_used.drain());
        Ok(e)
    }

    /// Build a header: the closure writes its paragraphs and tables with this writer's methods. Use the
    /// returned id in [`SectionProps::headers`].
    pub fn define_header(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<HeaderFooterId> {
        let e = self.build_part(PartKind::Header, f)?;
        self.hf.push(HfPart {
            header: true,
            xml: e.buf,
            rels: e.rels,
        });
        Ok(HeaderFooterId(self.hf.len() as u32 - 1))
    }

    /// Build a footer (see [`define_header`](Self::define_header)).
    pub fn define_footer(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<HeaderFooterId> {
        let e = self.build_part(PartKind::Footer, f)?;
        self.hf.push(HfPart {
            header: false,
            xml: e.buf,
            rels: e.rels,
        });
        Ok(HeaderFooterId(self.hf.len() as u32 - 1))
    }

    /// A footnote whose text the closure writes. Put its mark in a paragraph with
    /// [`note_reference`](Self::note_reference).
    pub fn footnote(&mut self, f: impl FnOnce(&mut Self) -> Result<()>) -> Result<NoteId> {
        let e = self.build_part(PartKind::Footnote, f)?;
        self.footnotes.push(NotePart {
            xml: e.buf,
            rels: e.rels,
        });
        Ok(NoteId {
            id: self.footnotes.len() as u32,
            footnote: true,
        })
    }

    /// An endnote whose text the closure writes.
    pub fn endnote(&mut self, f: impl FnOnce(&mut Self) -> Result<()>) -> Result<NoteId> {
        let e = self.build_part(PartKind::Endnote, f)?;
        self.endnotes.push(NotePart {
            xml: e.buf,
            rels: e.rels,
        });
        Ok(NoteId {
            id: self.endnotes.len() as u32,
            footnote: false,
        })
    }

    /// A footnote of plain text.
    pub fn footnote_text(&mut self, text: &str) -> Result<NoteId> {
        self.footnote(|w| w.text_paragraph(&ParaFormat::default(), text, &RunFormat::default()))
    }

    /// An endnote of plain text.
    pub fn endnote_text(&mut self, text: &str) -> Result<NoteId> {
        self.endnote(|w| w.text_paragraph(&ParaFormat::default(), text, &RunFormat::default()))
    }

    /// A comment (a review note) by `author`; the closure writes its text. Mark what it is about with
    /// [`comment_start`](Self::comment_start) and [`comment_end`](Self::comment_end).
    pub fn comment(
        &mut self,
        author: &str,
        initials: &str,
        date: Option<DateTime>,
        f: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<CommentId> {
        let e = self.build_part(PartKind::Comment, f)?;
        self.comments.push(CommentPart {
            author: author.into(),
            initials: initials.into(),
            date,
            xml: e.buf,
            rels: e.rels,
        });
        Ok(CommentId(self.comments.len() as u32 - 1))
    }

    // -------------------------------------------------------------------------------- finishing

    /// Finish the last section, write the document's other parts and give back the underlying writer.
    pub fn finish(mut self) -> Result<W> {
        self.check()?;
        if !self.parts.is_empty() {
            return Err(invalid("finish was called inside a header, footer or note"));
        }
        self.body.check_closed("finish")?;
        self.body.close_part();
        let last = self.section.clone();
        self.check_section(&last)?;
        // Links to bookmarks that do not exist.
        let mut anchors = std::mem::take(&mut self.anchors);
        anchors.append(&mut self.body.anchors);
        if let Some(a) = anchors.iter().find(|a| !self.names.contains(a)) {
            return Err(invalid(format!(
                "A link points to bookmark \"{a}\", which does not exist"
            )));
        }
        self.uses_fields |= self.body.uses_fields;
        self.styles_used.extend(self.body.styles_used.drain());
        self.check_styles()?;
        // Styles used are checked loosely: the writer does not track them.
        self.ensure_document()?;
        let mut tail = std::mem::take(&mut self.body.buf);
        last.write(&mut tail, &|id, _| format!("rId{}", 100 + id.0));
        tail.extend_from_slice(b"</w:body></w:document>");
        self.write_raw(&tail)?;
        self.write_parts()?;
        let z = self
            .zip
            .take()
            .ok_or_else(|| invalid("The DOCX writer was already finished"))?;
        let sw = z.finish().map_err(zip_err)?;
        let mut gate = sw.into_inner();
        gate.inner.flush().map_err(|e| io_err(&e))?;
        self.closed.store(true, Ordering::Relaxed);
        Ok(gate.inner)
    }

    /// Drop the document without finishing it. What was already handed to the underlying writer stays
    /// there, incomplete; nothing more is written.
    pub fn abandon(mut self) {
        self.closed.store(true, Ordering::Relaxed);
        self.body.buf.clear();
        self.zip = None;
    }

    fn write_parts(&mut self) -> Result<()> {
        // Styles: built-ins, replaced by the ones the caller added.
        let all = self.merged_styles();
        self.styles.clear();
        let styles_xml = styles::write_styles(&self.opts.defaults, &all);
        self.put("word/styles.xml", &styles_xml)?;
        let has_numbering = !self.lists.is_empty();
        if has_numbering {
            let n = numbering::write_numbering(&self.lists, &self.nums);
            self.put("word/numbering.xml", &n)?;
        }
        let settings = self.settings_xml();
        self.put("word/settings.xml", &settings)?;

        // Media and relationships.
        let mut media: Vec<(Arc<[u8]>, &'static str, &'static str)> = Vec::new();
        let mut media_names: Vec<String> = Vec::new();
        let register = |img: &image::Image,
                        media: &mut Vec<(Arc<[u8]>, &'static str, &'static str)>|
         -> String {
            let idx = media
                .iter()
                .position(|(d, ..)| Arc::ptr_eq(d, &img.data) || **d == *img.data)
                .unwrap_or_else(|| {
                    media.push((
                        Arc::clone(&img.data),
                        img.format.ext(),
                        img.format.content_type(),
                    ));
                    media.len() - 1
                });
            let ext = media.get(idx).map_or("png", |m| m.1);
            format!("media/image{}.{ext}", idx + 1)
        };
        let _ = &mut media_names;

        // Document relationships.
        let mut doc_rels = String::new();
        let mut rel = |id: &str, ty: &str, target: &str| {
            doc_rels.push_str(&format!(
                "<Relationship Id=\"{id}\" Type=\"{REL}/{ty}\" Target=\"{target}\"/>"
            ));
        };
        rel("rId1", "styles", "styles.xml");
        if has_numbering {
            rel("rId2", "numbering", "numbering.xml");
        }
        rel("rId3", "settings", "settings.xml");
        if !self.footnotes.is_empty() {
            rel("rId4", "footnotes", "footnotes.xml");
        }
        if !self.endnotes.is_empty() {
            rel("rId5", "endnotes", "endnotes.xml");
        }
        if !self.comments.is_empty() {
            rel("rId6", "comments", "comments.xml");
        }
        let font_parts = (!self.opts.embedded_fonts.is_empty())
            .then(|| fonts::build_parts(&self.opts.embedded_fonts));
        if font_parts.is_some() {
            rel("rId7", "fontTable", "fontTable.xml");
        }
        let mut hdr_n = 0;
        let mut ftr_n = 0;
        let mut hf_names = Vec::new();
        for (i, p) in self.hf.iter().enumerate() {
            let (ty, name) = if p.header {
                hdr_n += 1;
                ("header", format!("header{hdr_n}.xml"))
            } else {
                ftr_n += 1;
                ("footer", format!("footer{ftr_n}.xml"))
            };
            rel(&format!("rId{}", 100 + i), ty, &name);
            hf_names.push(name);
        }
        let body_rels = std::mem::take(&mut self.body.rels);
        let part_rels = |rels: &[PartRel],
                         register: &mut dyn FnMut(&image::Image) -> String|
         -> String {
            let mut s = String::new();
            for r in rels {
                match r {
                    PartRel::Hyperlink { id, url } => {
                        let mut u = Vec::new();
                        attr(&mut u, url);
                        s.push_str(&format!(
                            "<Relationship Id=\"{id}\" Type=\"{REL}/hyperlink\" Target=\"{}\" TargetMode=\"External\"/>",
                            String::from_utf8_lossy(&u)
                        ));
                    }
                    PartRel::Image { id, image } => {
                        let t = register(image);
                        s.push_str(&format!(
                            "<Relationship Id=\"{id}\" Type=\"{REL}/image\" Target=\"{t}\"/>"
                        ));
                    }
                }
            }
            s
        };
        let mut reg = |i: &image::Image| register(i, &mut media);
        let extra = part_rels(&body_rels, &mut reg);
        let doc_rels_xml = rels_file(&format!("{doc_rels}{extra}"));
        self.put("word/_rels/document.xml.rels", &doc_rels_xml)?;

        // Headers and footers.
        let hfs = std::mem::take(&mut self.hf);
        for (p, name) in hfs.iter().zip(&hf_names) {
            let root = if p.header { "hdr" } else { "ftr" };
            let x = part_xml(root, &p.xml);
            self.put(&format!("word/{name}"), &x)?;
            if !p.rels.is_empty() {
                let r = rels_file(&part_rels(&p.rels, &mut reg));
                self.put(&format!("word/_rels/{name}.rels"), &r)?;
            }
        }
        // Notes.
        for (is_foot, list) in [
            (true, std::mem::take(&mut self.footnotes)),
            (false, std::mem::take(&mut self.endnotes)),
        ] {
            if list.is_empty() {
                continue;
            }
            let (root, item, file) = if is_foot {
                ("footnotes", "footnote", "footnotes.xml")
            } else {
                ("endnotes", "endnote", "endnotes.xml")
            };
            let mut o = Vec::new();
            o.extend_from_slice(DECL);
            o.extend_from_slice(
                format!("<w:{root} xmlns:w=\"{NS_W}\" xmlns:r=\"{NS_R}\" xmlns:wp=\"{NS_WP}\">")
                    .as_bytes(),
            );
            for (kind, id) in [("separator", -1), ("continuationSeparator", 0)] {
                o.extend_from_slice(
                    format!("<w:{item} w:type=\"{kind}\" w:id=\"{id}\"><w:p><w:pPr><w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:r><w:{kind}/></w:r></w:p></w:{item}>").as_bytes(),
                );
            }
            let mut rels = Vec::new();
            for (i, n) in list.into_iter().enumerate() {
                o.extend_from_slice(format!("<w:{item} w:id=\"{}\">", i + 1).as_bytes());
                o.extend_from_slice(&n.xml);
                o.extend_from_slice(format!("</w:{item}>").as_bytes());
                rels.extend(n.rels);
            }
            o.extend_from_slice(format!("</w:{root}>").as_bytes());
            self.put(&format!("word/{file}"), &o)?;
            if !rels.is_empty() {
                let r = rels_file(&part_rels(&rels, &mut reg));
                self.put(&format!("word/_rels/{file}.rels"), &r)?;
            }
        }
        // Comments.
        let comments = std::mem::take(&mut self.comments);
        if !comments.is_empty() {
            let mut o = Vec::new();
            o.extend_from_slice(DECL);
            o.extend_from_slice(
                format!("<w:comments xmlns:w=\"{NS_W}\" xmlns:r=\"{NS_R}\" xmlns:wp=\"{NS_WP}\">")
                    .as_bytes(),
            );
            let mut rels = Vec::new();
            for (i, c) in comments.into_iter().enumerate() {
                o.extend_from_slice(format!("<w:comment w:id=\"{i}\" w:author=\"").as_bytes());
                let author = if c.author.is_empty() {
                    self.opts
                        .comment_author
                        .clone()
                        .unwrap_or_else(|| "Author".into())
                } else {
                    c.author
                };
                attr(&mut o, &author);
                if let Some(d) = c.date {
                    o.extend_from_slice(b"\" w:date=\"");
                    o.extend_from_slice(d.w3cdtf().as_bytes());
                }
                o.extend_from_slice(b"\" w:initials=\"");
                attr(&mut o, &c.initials);
                o.extend_from_slice(b"\">");
                o.extend_from_slice(&c.xml);
                o.extend_from_slice(b"</w:comment>");
                rels.extend(c.rels);
            }
            o.extend_from_slice(b"</w:comments>");
            self.put("word/comments.xml", &o)?;
            if !rels.is_empty() {
                let r = rels_file(&part_rels(&rels, &mut reg));
                self.put("word/_rels/comments.xml.rels", &r)?;
            }
        }
        // Media: after every relationship has been registered.
        for (i, (data, ext, _)) in media.iter().enumerate() {
            let name = format!("word/media/image{}.{ext}", i + 1);
            self.put(&name, data)?;
        }

        if let Some(fp) = &font_parts {
            self.put("word/fontTable.xml", &fp.font_table)?;
            self.put("word/_rels/fontTable.xml.rels", &fp.font_table_rels)?;
            for (name, bytes) in &fp.files {
                self.put(name, bytes)?;
            }
        }

        self.write_doc_props()?;
        self.put(
            "_rels/.rels",
            &rels_file(&format!(
                "<Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"word/document.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/><Relationship Id=\"rId3\" Type=\"{REL}/extended-properties\" Target=\"docProps/app.xml\"/>{}",
                if self.opts.properties.custom.is_empty() {
                    String::new()
                } else {
                    format!("<Relationship Id=\"rId4\" Type=\"{REL}/custom-properties\" Target=\"docProps/custom.xml\"/>")
                }
            )),
        )?;
        // Last, because it lists everything.
        let mut ct = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/>");
        if font_parts.is_some() {
            ct.push_str("<Default Extension=\"odttf\" ContentType=\"application/vnd.openxmlformats-officedocument.obfuscatedFont\"/>");
        }
        let mut seen: Vec<&str> = Vec::new();
        for (_, ext, mime) in &media {
            if !seen.contains(ext) {
                seen.push(ext);
                ct.push_str(&format!(
                    "<Default Extension=\"{ext}\" ContentType=\"{mime}\"/>"
                ));
            }
        }
        let w = "application/vnd.openxmlformats-officedocument.wordprocessingml";
        let mut ov = |part: &str, ty: &str| {
            ct.push_str(&format!(
                "<Override PartName=\"{part}\" ContentType=\"{ty}\"/>"
            ));
        };
        ov("/word/document.xml", &format!("{w}.document.main+xml"));
        ov("/word/styles.xml", &format!("{w}.styles+xml"));
        if has_numbering {
            ov("/word/numbering.xml", &format!("{w}.numbering+xml"));
        }
        ov("/word/settings.xml", &format!("{w}.settings+xml"));
        if font_parts.is_some() {
            ov("/word/fontTable.xml", &format!("{w}.fontTable+xml"));
        }
        if hf_names.iter().any(|_| true) {
            for (p, name) in hfs.iter().zip(&hf_names) {
                ov(
                    &format!("/word/{name}"),
                    &format!("{w}.{}+xml", if p.header { "header" } else { "footer" }),
                );
            }
        }
        // Whether notes and comments exist is known by their relationships in the document rels.
        if doc_rels.contains("footnotes.xml") {
            ov("/word/footnotes.xml", &format!("{w}.footnotes+xml"));
        }
        if doc_rels.contains("endnotes.xml") {
            ov("/word/endnotes.xml", &format!("{w}.endnotes+xml"));
        }
        if doc_rels.contains("comments.xml") {
            ov("/word/comments.xml", &format!("{w}.comments+xml"));
        }
        ov(
            "/docProps/core.xml",
            "application/vnd.openxmlformats-package.core-properties+xml",
        );
        ov(
            "/docProps/app.xml",
            "application/vnd.openxmlformats-officedocument.extended-properties+xml",
        );
        if !self.opts.properties.custom.is_empty() {
            ov(
                "/docProps/custom.xml",
                "application/vnd.openxmlformats-officedocument.custom-properties+xml",
            );
        }
        ct.push_str("</Types>");
        self.put("[Content_Types].xml", ct.as_bytes())
    }

    fn settings_xml(&self) -> Vec<u8> {
        let mut o = Vec::new();
        o.extend_from_slice(DECL);
        o.extend_from_slice(format!("<w:settings xmlns:w=\"{NS_W}\">").as_bytes());
        o.extend_from_slice(b"<w:zoom w:percent=\"100\"/>");
        if !self.opts.embedded_fonts.is_empty() {
            // Subsetting stays off (the default): the whole font travels with the file.
            o.extend_from_slice(b"<w:embedTrueTypeFonts/>");
        }
        if self.opts.mirror_margins {
            o.extend_from_slice(b"<w:mirrorMargins/>");
        }
        o.extend_from_slice(b"<w:defaultTabStop w:val=\"");
        num_i(&mut o, i64::from(self.opts.default_tab_stop.0));
        o.extend_from_slice(b"\"/>");
        if self.even_odd {
            o.extend_from_slice(b"<w:evenAndOddHeaders/>");
        }
        o.extend_from_slice(b"<w:characterSpacingControl w:val=\"doNotCompress\"/>");
        if self.opts.update_fields_on_open {
            o.extend_from_slice(b"<w:updateFields w:val=\"true\"/>");
        }
        if !self.footnotes.is_empty() {
            o.extend_from_slice(
                b"<w:footnotePr><w:footnote w:id=\"-1\"/><w:footnote w:id=\"0\"/></w:footnotePr>",
            );
        }
        if !self.endnotes.is_empty() {
            o.extend_from_slice(
                b"<w:endnotePr><w:endnote w:id=\"-1\"/><w:endnote w:id=\"0\"/></w:endnotePr>",
            );
        }
        o.extend_from_slice(b"<w:compat>");
        for (name, v) in [
            ("compatibilityMode", 15),
            ("overrideTableStyleFontSizeAndJustification", 1),
            ("enableOpenTypeFeatures", 1),
            ("doNotFlipMirrorIndents", 1),
            ("differentiateMultirowTableHeaders", 1),
            ("useWord2013TrackBottomHyphenation", 1),
        ] {
            o.extend_from_slice(
                format!("<w:compatSetting w:name=\"{name}\" w:uri=\"http://schemas.microsoft.com/office/word\" w:val=\"{v}\"/>").as_bytes(),
            );
        }
        o.extend_from_slice(b"</w:compat>");
        let d = &self.opts.defaults;
        o.extend_from_slice(b"<w:themeFontLang");
        for (k, v) in [
            ("val", &d.lang.val),
            ("eastAsia", &d.lang.east_asia),
            ("bidi", &d.lang.bidi),
        ] {
            if let Some(v) = v {
                o.extend_from_slice(format!(" w:{k}=\"").as_bytes());
                attr(&mut o, v);
                o.push(b'"');
            }
        }
        o.extend_from_slice(b"/>");
        o.extend_from_slice(b"<w:decimalSymbol w:val=\".\"/><w:listSeparator w:val=\",\"/>");
        o.extend_from_slice(b"</w:settings>");
        o
    }

    fn write_doc_props(&mut self) -> Result<()> {
        let p = self.opts.properties.clone();
        let mut o = Vec::new();
        o.extend_from_slice(DECL);
        o.extend_from_slice(b"<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" xmlns:dcmitype=\"http://purl.org/dc/dcmitype/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">");
        let el = |o: &mut Vec<u8>, tag: &str, v: &Option<String>| {
            if let Some(v) = v {
                o.extend_from_slice(format!("<{tag}>").as_bytes());
                plain(o, v);
                o.extend_from_slice(format!("</{tag}>").as_bytes());
            }
        };
        el(&mut o, "dc:title", &p.title);
        el(&mut o, "dc:subject", &p.subject);
        el(&mut o, "dc:creator", &p.author);
        el(&mut o, "cp:keywords", &p.keywords);
        el(&mut o, "dc:description", &p.comments);
        el(&mut o, "cp:lastModifiedBy", &p.last_modified_by);
        el(&mut o, "cp:category", &p.category);
        el(&mut o, "dc:language", &p.language);
        for (tag, d) in [
            ("dcterms:created", p.created),
            ("dcterms:modified", p.modified),
        ] {
            if let Some(d) = d {
                o.extend_from_slice(
                    format!("<{tag} xsi:type=\"dcterms:W3CDTF\">{}</{tag}>", d.w3cdtf()).as_bytes(),
                );
            }
        }
        o.extend_from_slice(b"</cp:coreProperties>");
        self.put("docProps/core.xml", &o)?;
        let mut a = Vec::new();
        a.extend_from_slice(DECL);
        a.extend_from_slice(b"<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\" xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\"><Application>Fetlar</Application><DocSecurity>0</DocSecurity>");
        if let Some(c) = &p.company {
            a.extend_from_slice(b"<Company>");
            plain(&mut a, c);
            a.extend_from_slice(b"</Company>");
        }
        a.extend_from_slice(b"</Properties>");
        self.put("docProps/app.xml", &a)?;
        if !p.custom.is_empty() {
            let mut c = Vec::new();
            c.extend_from_slice(DECL);
            c.extend_from_slice(b"<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/custom-properties\" xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\">");
            let mut seen: Vec<&str> = Vec::new();
            for (i, (name, v)) in p.custom.iter().enumerate() {
                if name.is_empty()
                    || name.encode_utf16().count() > 255
                    || seen.contains(&name.as_str())
                {
                    return Err(invalid(format!(
                        "Custom property \"{name}\" has no name, is too long or is repeated"
                    )));
                }
                seen.push(name);
                c.extend_from_slice(
                    format!("<property fmtid=\"{{D5CDD505-2E9C-101B-9397-08002B2CF9AE}}\" pid=\"{}\" name=\"", i + 2).as_bytes(),
                );
                attr(&mut c, name);
                c.extend_from_slice(b"\">");
                match v {
                    CustomValue::Text(t) => {
                        c.extend_from_slice(b"<vt:lpwstr>");
                        plain(&mut c, t);
                        c.extend_from_slice(b"</vt:lpwstr>");
                    }
                    CustomValue::Int(n) => {
                        c.extend_from_slice(format!("<vt:i4>{n}</vt:i4>").as_bytes())
                    }
                    CustomValue::Float(f) => {
                        if !f.is_finite() {
                            return Err(invalid("A custom property number must be finite"));
                        }
                        // xsd:double. Word refuses a long run of digits (10000000000000000000000), so
                        // large and small numbers get an exponent (shortest round trip either way).
                        let a = f.abs();
                        let text = if a != 0.0 && !(1e-4..1e15).contains(&a) {
                            format!("{f:e}")
                        } else {
                            format!("{f}")
                        };
                        c.extend_from_slice(format!("<vt:r8>{text}</vt:r8>").as_bytes());
                    }
                    CustomValue::Bool(b) => c.extend_from_slice(
                        format!("<vt:bool>{}</vt:bool>", if *b { "true" } else { "false" })
                            .as_bytes(),
                    ),
                    CustomValue::Date(d) => c.extend_from_slice(
                        format!("<vt:filetime>{}</vt:filetime>", d.w3cdtf()).as_bytes(),
                    ),
                }
                c.extend_from_slice(b"</property>");
            }
            c.extend_from_slice(b"</Properties>");
            self.put("docProps/custom.xml", &c)?;
        }
        Ok(())
    }
}

fn rels_file(inner: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(DECL);
    v.extend_from_slice(
        b"<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    v.extend_from_slice(inner.as_bytes());
    v.extend_from_slice(b"</Relationships>");
    v
}

fn part_xml(root: &str, content: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(content.len() + 300);
    v.extend_from_slice(DECL);
    v.extend_from_slice(
        format!("<w:{root} xmlns:w=\"{NS_W}\" xmlns:r=\"{NS_R}\" xmlns:wp=\"{NS_WP}\"{NS_EXTRA}>")
            .as_bytes(),
    );
    v.extend_from_slice(content);
    v.extend_from_slice(format!("</w:{root}>").as_bytes());
    v
}
