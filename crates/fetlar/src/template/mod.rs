//! Filling Word and Excel templates with data.
//!
//! A template is an ordinary `.docx` or `.xlsx` file with `{{placeholders}}` typed where the data goes. The
//! data is a [`serde_json::Value`]. Everything the placeholders do not touch is copied from the template
//! byte for byte (compressed parts are not even inflated).
//!
//! ```no_run
//! use fetlar::template::{fill_docx, FillOptions};
//! let template = std::fs::read("letter.docx").unwrap();
//! let data = serde_json::json!({"name": "علي", "items": [{"n": 1}, {"n": 2}]});
//! let letter = fill_docx(&template, &data, &FillOptions::default()).unwrap();
//! std::fs::write("out.docx", letter).unwrap();
//! ```
//!
//! For a mail merge, open the template once and fill it many times: [`Template::open`] reads and compiles
//! the template, [`Template::fill`] only writes.
//!
//! The syntax is documented in the README ("Templates") and in [`syntax`]'s module comment. Data is never
//! executed: placeholders can read values, format them and repeat or skip blocks, nothing else.

mod data;
pub(crate) mod docx;
mod external;
mod formulas;
mod images;
pub(crate) mod refs;
pub(crate) mod syntax;
mod xlsx;

use crate::error::{invalid, Error, Result};
use serde_json::Value;
use std::io::{Cursor, Read, Write};
use std::sync::Arc;
use std::time::Instant;
use zip::write::{SimpleFileOptions, StreamWriter};
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub use formulas::{FormulaScope, FormulaScreen};
pub use images::ImageAccess;

/// What to do with a placeholder the data has no value for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Missing {
    /// Fail, naming every missing name at once (the default).
    #[default]
    Error,
    /// Keep the placeholder text as it is in the template.
    Leave,
    /// Replace it with nothing.
    Empty,
}

/// How a fill behaves.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct FillOptions {
    /// A placeholder without data. Default: [`Missing::Error`].
    pub missing: Missing,
    /// The date `{{@today}}` stands for. Without it `{{@today}}` counts as missing: the library never reads
    /// the clock, so a fill is a pure function of the template and the data.
    pub today: Option<crate::write::DateTime>,
    /// Pictures a template may use (`{{%logo}}`). Nothing by default.
    pub images: ImageAccess,
    /// Stop with an error after this many loop iterations in all (default 20 million).
    pub max_iterations: u64,
    /// Stop with an error when the compressed output grows beyond this many MB (default 2048).
    pub max_output_mb: u64,
    /// Stop with an error when the output holds more than this many MB uncompressed, all parts together
    /// (default 512). A zip of repeated text is a thousand times smaller than its parts: this is the limit
    /// of what the file expands to.
    pub max_uncompressed_mb: u64,
    /// Stop with an error when a single value is longer than this many characters (default 1 million).
    pub max_value_chars: usize,
    /// Give up with [`Error::Timeout`] after this instant.
    pub deadline: Option<Instant>,
    /// Deflate level 0 to 9 for the parts that are rewritten (default 4).
    pub compression: u8,
    /// Do not keep references to anything outside the file: an attached template is removed, and a template
    /// with remote pictures, embedded objects, ActiveX controls, fields that read other files (DDE,
    /// INCLUDETEXT ...) or links to other workbooks is refused. Either way the findings are warnings in the
    /// [`FillReport`]. Default: false (they are reported and kept).
    pub strip_external: bool,
    /// Called with every formula of an Excel template before anything is written; a reason it returns
    /// refuses the fill (see [`FormulaScreen`]). Default: none. The fill asks Excel to recalculate the
    /// workbook when it opens, so a service that fills templates it does not trust should set this.
    pub screen_formulas: Option<FormulaScreen>,
}

impl Default for FillOptions {
    fn default() -> Self {
        FillOptions {
            missing: Missing::Error,
            today: None,
            images: ImageAccess::default(),
            max_iterations: 20_000_000,
            max_output_mb: 2048,
            max_uncompressed_mb: 512,
            max_value_chars: 1_000_000,
            deadline: None,
            compression: 4,
            strip_external: false,
            screen_formulas: None,
        }
    }
}

impl FillOptions {
    pub fn missing(mut self, m: Missing) -> Self {
        self.missing = m;
        self
    }
    pub fn today(mut self, d: crate::write::DateTime) -> Self {
        self.today = Some(d);
        self
    }
    pub fn images(mut self, a: ImageAccess) -> Self {
        self.images = a;
        self
    }
    pub fn strip_external(mut self, on: bool) -> Self {
        self.strip_external = on;
        self
    }
    pub fn screen_formulas(mut self, screen: FormulaScreen) -> Self {
        self.screen_formulas = Some(screen);
        self
    }
    pub fn max_uncompressed_mb(mut self, mb: u64) -> Self {
        self.max_uncompressed_mb = mb;
        self
    }
}

/// What kind of thing a [`Warning`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WarningKind {
    /// A `{{` in a place the filler does not fill (a header or footer in Excel, a note, a sheet name, a
    /// chart title, a comment in Word): it stays in the file as written.
    Unfilled,
    /// A link to something outside the file (an attached template, a remote picture, an embedded object, a
    /// field that reads another file, an external workbook).
    External,
}

/// Something the filler noticed and did not stop for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Warning {
    pub kind: WarningKind,
    /// The part of the file (`word/comments.xml`, `xl/worksheets/sheet1.xml`) the warning is about.
    pub part: String,
    pub message: String,
}

impl std::fmt::Display for Warning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.part)
    }
}

/// What a fill reports besides the file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FillReport {
    pub warnings: Vec<Warning>,
}

/// Which kind of file a template is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TemplateKind {
    Docx,
    Xlsx,
}

/// Limits for reading a template.
const MAX_PARTS: usize = 20_000;
const MAX_TEMPLATE_MB: u64 = 256;
/// Tags nested deeper than this are refused.
pub(crate) const MAX_TAG_DEPTH: usize = 64;

type Archive = ZipArchive<Cursor<Arc<[u8]>>>;

/// What the filler does with one entry of the template's zip.
enum Action {
    /// Copy the compressed bytes as they are.
    Copy,
    /// Render a compiled part.
    Docx(Box<docx::Plan>),
    /// Write these bytes instead.
    Bytes(Vec<u8>),
    /// Written by the Excel filler (workbook, sheets, shared strings, styles, tables, charts, drawings).
    Xlsx,
    /// Left out of the output (an Excel part the filler writes itself).
    Skip,
}

struct Entry {
    name: String,
    action: Action,
}

/// A template, read and compiled once, to be filled many times (also from several threads).
pub struct Template {
    external: external::External,
    /// Placeholders found in parts the filler does not fill: reported with every fill.
    unfilled: Vec<Warning>,
    kind: TemplateKind,
    archive: Archive,
    entries: Vec<Entry>,
    docx: Option<docx::Package>,
    xlsx: Option<xlsx::Workbook>,
    formulas: Option<formulas::Found>,
}

impl std::fmt::Debug for Template {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Template")
            .field("kind", &self.kind)
            .field("parts", &self.entries.len())
            .finish()
    }
}

pub(crate) fn zip_err(e: zip::result::ZipError) -> Error {
    match e {
        zip::result::ZipError::Io(e) => Error::Io {
            kind: e.kind(),
            message: e.to_string(),
        },
        other => Error::Io {
            kind: std::io::ErrorKind::Other,
            message: format!("Could not copy or write a part of the file ({other})"),
        },
    }
}

pub(crate) fn io_err(e: &std::io::Error) -> Error {
    Error::Io {
        kind: e.kind(),
        message: e.to_string(),
    }
}

/// Read one part completely, within the declared size.
pub(crate) fn read_part(ar: &mut Archive, name: &str) -> Result<Vec<u8>> {
    let f = ar
        .by_name(name)
        .map_err(|e| invalid(format!("The template has no part {name} ({e})")))?;
    let size = f.size();
    let mut out = Vec::with_capacity(size.min(64 * 1024 * 1024) as usize);
    f.take(size + 1)
        .read_to_end(&mut out)
        .map_err(|e| invalid(format!("Could not read {name} ({e})")))?;
    if out.len() as u64 > size {
        return Err(invalid(format!("Could not read {name} (size mismatch)")));
    }
    Ok(out)
}

impl Template {
    /// Read and compile a template (`.docx` or `.xlsx`).
    ///
    /// Fails with [`Error::Invalid`] when the file is not a Word or Excel file, is macro-enabled or Strict
    /// Open XML, or when a placeholder is wrong: the message says where.
    pub fn open(bytes: Vec<u8>) -> Result<Template> {
        if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
            return Err(invalid(
                "Legacy (.doc, .xls) or password-protected Office file; save it as .docx or .xlsx",
            ));
        }
        let arc: Arc<[u8]> = bytes.into();
        let mut ar: Archive = ZipArchive::new(Cursor::new(arc))
            .map_err(|e| invalid(format!("Not a valid Office file ({e})")))?;
        if ar.len() > MAX_PARTS {
            return Err(Error::TooLarge(format!(
                "The template has {} parts; the limit is {MAX_PARTS}",
                ar.len()
            )));
        }
        let mut names = Vec::with_capacity(ar.len());
        let mut total = 0u64;
        for i in 0..ar.len() {
            let f = ar
                .by_index_raw(i)
                .map_err(|e| invalid(format!("Not a valid Office file ({e})")))?;
            total = total.saturating_add(f.size());
            names.push(f.name().map(|c| c.into_owned()).unwrap_or_default());
        }
        if total > MAX_TEMPLATE_MB * 1024 * 1024 {
            return Err(Error::TooLarge(format!(
                "The template expands to {} MB; the limit is {MAX_TEMPLATE_MB} MB",
                total / 1048576
            )));
        }
        external::check_names(&names)?;
        let ct_bytes = read_part(&mut ar, "[Content_Types].xml")?;
        let cts = external::ContentTypes::parse(&ct_bytes)?;
        cts.check_macros(&names)?;
        let kind = external::main_part(&mut ar, &names)?;
        let mut entries: Vec<Entry> = names
            .into_iter()
            .map(|name| Entry {
                name,
                action: Action::Copy,
            })
            .collect();
        // Templates (.dotx, .xltx) and Word files saved as .docm without macros become ordinary documents and
        // workbooks (Office refuses a document whose main part still says it is a template); anything that
        // can run macros was refused above.
        let main = match kind {
            TemplateKind::Docx => "/word/document.xml",
            TemplateKind::Xlsx => "/xl/workbook.xml",
        };
        let wanted = match kind {
            TemplateKind::Docx => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"
            }
            TemplateKind::Xlsx => {
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"
            }
        };
        let ct_fixed = external::retarget_main(&ct_bytes, main, wanted);
        let ct_changed = ct_fixed.is_some();
        let ct = ct_fixed.unwrap_or_default();
        let (docx_pkg, xlsx_wb) = match kind {
            TemplateKind::Docx => (Some(docx::Package::compile(&mut ar, &mut entries)?), None),
            TemplateKind::Xlsx => (None, Some(xlsx::Workbook::compile(&mut ar, &mut entries)?)),
        };
        let mut unfilled: Vec<Warning> = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            if matches!(e.action, Action::Docx(_) | Action::Skip) {
                continue;
            }
            let n = e.name.as_str();
            let what = match kind {
                TemplateKind::Docx => match () {
                    () if n.starts_with("word/comments") => "a comment",
                    () if n.starts_with("docProps/") => "a document property",
                    () if n.starts_with("word/charts/") => "a chart",
                    () if n.starts_with("word/diagrams/") => "a diagram",
                    () if n.starts_with("word/glossary/") => "a glossary entry",
                    () => continue,
                },
                TemplateKind::Xlsx => match () {
                    () if n.starts_with("xl/charts/") => "a chart",
                    () if n.starts_with("docProps/") => "a document property",
                    () if n.starts_with("xl/drawings/") => "a text box or shape",
                    () if n.starts_with("xl/threadedComments/") => "a comment",
                    () => continue,
                },
            };
            if !n.ends_with(".xml") {
                continue;
            }
            if read_part(&mut ar, n).is_ok_and(|b| b.windows(2).any(|w| w == b"{{")) {
                unfilled.push(Warning {
                    kind: WarningKind::Unfilled,
                    part: n.to_string(),
                    message: format!(
                        "{what} holds a placeholder; it is not filled and stays as written"
                    ),
                });
                let _ = i;
            }
        }
        if let Some(x) = &xlsx_wb {
            for (part, message) in x.unfilled() {
                unfilled.push(Warning {
                    kind: WarningKind::Unfilled,
                    part,
                    message,
                });
            }
        }
        if ct_changed {
            let cur = entries.iter().position(|e| e.name == "[Content_Types].xml");
            if let Some(e) = cur.and_then(|i| entries.get_mut(i)) {
                // Keep what the compile step added (picture types) when it already wrote this part.
                if let Action::Bytes(b) = &e.action {
                    let mut t = String::from_utf8_lossy(b).into_owned();
                    t = t
                        .replace(
                            "wordprocessingml.template.main+xml",
                            "wordprocessingml.document.main+xml",
                        )
                        .replace(
                            "spreadsheetml.template.main+xml",
                            "spreadsheetml.sheet.main+xml",
                        );
                    e.action = Action::Bytes(t.into_bytes());
                } else {
                    e.action = Action::Bytes(ct);
                }
            }
        }
        let mut external = external::scan(&mut ar, &entries, kind, &cts);
        if let Some(m) = external.hard.take() {
            return Err(Error::Invalid(m));
        }
        external.finish(&mut ar, &entries);
        let formulas = (kind == TemplateKind::Xlsx)
            .then(|| formulas::collect(&mut ar, &entries, &external.binary));
        Ok(Template {
            formulas,
            external,
            unfilled,
            kind,
            archive: ar,
            entries,
            docx: docx_pkg,
            xlsx: xlsx_wb,
        })
    }

    pub fn kind(&self) -> TemplateKind {
        self.kind
    }

    /// The names the template reads from the data, sorted (loop items appear with the loop's name in front,
    /// such as `items.name`).
    pub fn names(&self) -> Vec<String> {
        let mut v = match (&self.docx, &self.xlsx) {
            (Some(d), _) => d.names(&self.entries),
            (_, Some(x)) => x.names(),
            _ => Vec::new(),
        };
        v.sort();
        v.dedup();
        v
    }

    /// Fill the template and write the result to `out`. On an error `out` may have received a partial
    /// file; discard it.
    pub fn fill_to<W: Write>(&self, data: &Value, opts: &FillOptions, out: W) -> Result<W> {
        self.fill_to_report(data, opts, out).map(|(w, _)| w)
    }

    /// Like [`Template::fill_to`], with what the filler noticed on the way.
    pub fn fill_to_report<W: Write>(
        &self,
        data: &Value,
        opts: &FillOptions,
        out: W,
    ) -> Result<(W, FillReport)> {
        if opts.compression > 9 {
            return Err(invalid("The compression level is 0 to 9"));
        }
        if let (Some(screen), Some(f)) = (&opts.screen_formulas, &self.formulas) {
            let empty = std::collections::HashSet::new();
            f.screen(
                screen,
                if opts.strip_external {
                    &self.external.dropped
                } else {
                    &empty
                },
            )?;
        }
        let mut zip = Zip::new(out, opts);
        let mut ar = self.archive.clone();
        let today = opts.today.map(|d| {
            let iso = d.to_iso();
            iso.get(..10).unwrap_or(&iso).to_string()
        });
        let mut run = Run::new(opts, today);
        for w in &self.unfilled {
            run.warn(w.kind, &w.part, &w.message);
        }
        if opts.strip_external {
            if let Some(m) = self.external.refusal() {
                return Err(Error::Invalid(format!("External references: {m}")));
            }
        }
        for w in self.external.warnings(opts.strip_external) {
            run.warn(w.kind, &w.part, &w.message);
        }
        let plan = self.external.plan(opts.strip_external);
        match self.kind {
            TemplateKind::Docx => {
                let pkg = self
                    .docx
                    .as_ref()
                    .ok_or_else(|| invalid("internal: no Word package"))?;
                pkg.fill(&self.entries, &mut ar, &mut zip, data, &mut run, &plan)
                    .map_err(limit_error)?;
            }
            TemplateKind::Xlsx => {
                let wb = self
                    .xlsx
                    .as_ref()
                    .ok_or_else(|| invalid("internal: no Excel workbook"))?;
                wb.fill(&self.entries, &mut ar, &mut zip, data, &mut run, &plan)
                    .map_err(limit_error)?;
            }
        }
        run.problems.finish()?;
        let sw = zip.finish().map_err(zip_err)?;
        let mut c = sw.into_inner();
        c.inner.flush().map_err(|e| io_err(&e))?;
        Ok((
            c.inner,
            FillReport {
                warnings: run.warnings,
            },
        ))
    }

    /// Fill the template and return the file.
    pub fn fill(&self, data: &Value, opts: &FillOptions) -> Result<Vec<u8>> {
        self.fill_to(data, opts, Vec::new())
    }

    /// Fill the template and return the file with the warnings.
    pub fn fill_report(&self, data: &Value, opts: &FillOptions) -> Result<(Vec<u8>, FillReport)> {
        self.fill_to_report(data, opts, Vec::new())
    }
}

/// A write that stopped at an output limit is a [`Error::TooLarge`], not an I/O error.
fn limit_error(e: Error) -> Error {
    match e {
        Error::Io { message, .. } if message.contains("over the limit of") => {
            Error::TooLarge(format!("The filled file is too large: {message}"))
        }
        other => other,
    }
}

/// Fill a `.docx` template.
pub fn fill_docx(template: &[u8], data: &Value, opts: &FillOptions) -> Result<Vec<u8>> {
    let t = Template::open(template.to_vec())?;
    if t.kind != TemplateKind::Docx {
        return Err(invalid("The template is not a Word file"));
    }
    t.fill(data, opts)
}

/// Fill a `.xlsx` template.
pub fn fill_xlsx(template: &[u8], data: &Value, opts: &FillOptions) -> Result<Vec<u8>> {
    let t = Template::open(template.to_vec())?;
    if t.kind != TemplateKind::Xlsx {
        return Err(invalid("The template is not an Excel file"));
    }
    t.fill(data, opts)
}

/// Fill a template of either kind.
pub fn fill(template: &[u8], data: &Value, opts: &FillOptions) -> Result<Vec<u8>> {
    Template::open(template.to_vec())?.fill(data, opts)
}

/// Counts the bytes written and stops at the output limit.
pub(crate) struct Counting<W: Write> {
    pub inner: W,
    written: u64,
    limit: u64,
}

impl<W: Write> Counting<W> {
    fn new(inner: W, mb: u64) -> Self {
        Counting {
            inner,
            written: 0,
            limit: mb.saturating_mul(1024 * 1024),
        }
    }
}

impl<W: Write> Write for Counting<W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.written = self.written.saturating_add(b.len() as u64);
        if self.written > self.limit {
            return Err(std::io::Error::other(format!(
                "the output is over the limit of {} MB",
                self.limit / (1024 * 1024)
            )));
        }
        self.inner.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// The zip being written. It counts what is written before compression (and what is copied from the
/// template) against [`FillOptions::max_uncompressed_mb`]; the sink below counts the compressed bytes.
pub(crate) struct Zip<W: Write> {
    z: ZipWriter<StreamWriter<Counting<W>>>,
    written: u64,
    limit: u64,
}

impl<W: Write> Zip<W> {
    fn new(out: W, opts: &FillOptions) -> Self {
        Zip {
            z: ZipWriter::new_stream(Counting::new(out, opts.max_output_mb)),
            written: 0,
            limit: opts.max_uncompressed_mb.saturating_mul(1024 * 1024),
        }
    }

    fn account(&mut self, n: u64) -> std::io::Result<()> {
        self.written = self.written.saturating_add(n);
        if self.written > self.limit {
            return Err(std::io::Error::other(format!(
                "the output is over the limit of {} MB uncompressed",
                self.limit / (1024 * 1024)
            )));
        }
        Ok(())
    }

    pub fn start_file<S: ToString>(
        &mut self,
        name: S,
        options: SimpleFileOptions,
    ) -> zip::result::ZipResult<()> {
        self.z.start_file(name, options)
    }

    pub fn raw_copy_file<R: Read>(
        &mut self,
        file: zip::read::ZipFile<'_, R>,
    ) -> zip::result::ZipResult<()> {
        self.account(file.size())
            .map_err(zip::result::ZipError::Io)?;
        self.z.raw_copy_file(file)
    }

    fn finish(self) -> zip::result::ZipResult<StreamWriter<Counting<W>>> {
        self.z.finish()
    }
}

impl<W: Write> Write for Zip<W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.account(b.len() as u64)?;
        self.z.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.z.flush()
    }
}

/// The zip options for a rewritten part.
pub(crate) fn part_options(level: u8) -> SimpleFileOptions {
    let o = SimpleFileOptions::default().large_file(false);
    if level == 0 {
        o.compression_method(CompressionMethod::Stored)
    } else {
        o.compression_method(CompressionMethod::Deflated)
            .compression_level(Some(i64::from(level)))
    }
}

/// Problems found while filling, all reported together.
#[derive(Default)]
pub(crate) struct Problems {
    missing: Vec<String>,
    other: Vec<String>,
    seen: std::collections::HashSet<String>,
}

impl Problems {
    pub fn missing(&mut self, tag: &str, loc: &str) {
        let line = format!("no value for {tag} ({loc})");
        if self.seen.insert(line.clone()) {
            self.missing.push(line);
        }
    }
    pub fn other(&mut self, msg: String) {
        if self.seen.insert(msg.clone()) {
            self.other.push(msg);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.other.is_empty()
    }
    pub fn finish(&self) -> Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        let all: Vec<&String> = self.missing.iter().chain(self.other.iter()).collect();
        let mut msg = format!(
            "The template could not be filled ({} problem{}):",
            all.len(),
            if all.len() == 1 { "" } else { "s" }
        );
        for l in all.iter().take(100) {
            msg.push_str("\n  - ");
            msg.push_str(l);
        }
        if all.len() > 100 {
            msg.push_str(&format!("\n  ... and {} more", all.len() - 100));
        }
        Err(Error::Invalid(msg))
    }
}

/// State of one fill, shared by all the parts.
pub(crate) struct Run<'o> {
    pub opts: &'o FillOptions,
    pub today: Option<String>,
    pub problems: Problems,
    pub iterations: u64,
    /// Next unused id for drawings, bookmarks and revisions.
    pub next_id: u32,
    pub images: images::Store,
    pub warnings: Vec<Warning>,
    /// Footnote and endnote references written inside repeated content (Word: one note per copy).
    pub note_clones: Vec<NoteClone>,
    ticks: u32,
}

/// A reference to a footnote or endnote written in a repeated block: the id it had, the id it got, and the
/// loop items it was written under (the note is filled with them).
pub(crate) struct NoteClone {
    pub endnote: bool,
    pub old: String,
    pub new: u32,
    pub frames: Vec<(Value, usize, usize)>,
}

impl<'o> Run<'o> {
    fn new(opts: &'o FillOptions, today: Option<String>) -> Self {
        Run {
            opts,
            today,
            problems: Problems::default(),
            iterations: 0,
            next_id: 1,
            images: images::Store::default(),
            warnings: Vec::new(),
            note_clones: Vec::new(),
            ticks: 0,
        }
    }

    /// Note a warning (the same one is kept once).
    pub fn warn(&mut self, kind: WarningKind, part: &str, message: &str) {
        let w = Warning {
            kind,
            part: part.to_string(),
            message: message.to_string(),
        };
        if self.warnings.len() < 1000 && !self.warnings.contains(&w) {
            self.warnings.push(w);
        }
    }

    pub fn tick(&mut self) -> Result<()> {
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks.is_multiple_of(512) {
            if let Some(d) = self.opts.deadline {
                if Instant::now() >= d {
                    return Err(Error::Timeout(
                        "Filling the template took longer than the time limit".into(),
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn count_iteration(&mut self) -> Result<()> {
        self.iterations += 1;
        if self.iterations > self.opts.max_iterations {
            return Err(Error::TooLarge(format!(
                "The template repeats more than {} times in all (FillOptions::max_iterations)",
                self.opts.max_iterations
            )));
        }
        self.tick()
    }

    pub fn fresh_id(&mut self) -> u32 {
        let i = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        i
    }
}
