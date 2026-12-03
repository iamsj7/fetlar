//! Compare two Office files by what people see: paragraphs, table cells and the values Excel shows, not the
//! zip or the XML. The result is a structured, serializable [`DiffReport`] that renderers (text, markdown,
//! JSON today; side-by-side views and redlines later) are built on.
//!
//! ```no_run
//! let report = fetlar::diff::diff_paths("v1.docx", "v2.docx", &fetlar::diff::DiffOptions::default())?;
//! if !report.is_identical() {
//!     print!("{}", report.to_text());
//! }
//! # Ok::<(), fetlar::Error>(())
//! ```
//!
//! Word: paragraphs are aligned with a longest-common-subsequence diff; paragraphs left over are paired as
//! edits (with word-level spans) or, when the same text turns up elsewhere, reported as moved. Tables are
//! compared cell by cell, rows aligned the same way. Headers, footers and footnotes are compared separately.
//! Every change carries the heading it falls under.
//!
//! Excel: sheets are matched by name (a sheet with another name but mostly the same cells is a rename); rows
//! are aligned by content, so an inserted row does not make every row below it look changed; cells are
//! compared by the text Excel displays and by their formulas.
//!
//! CSV, TSV and old Excel (.xls) files compare through the same cell grid: .xls with .xls or .xlsx, CSV with
//! CSV or TSV (a delimited file is one sheet, so there are no sheet names to line up, which is why it is not
//! compared with a workbook). Encodings and Arabic text are read as the file reader reads them. Any other
//! pair is refused with a message that lists what compares. PowerPoint files are refused for now
//! ([`Error::Invalid`]).
//!
//! Text is compared as it is stored: Arabic and other right-to-left text is never reordered or normalized.
//! The document model carries no run formatting, so "ignore formatting" (the default) means paragraph text
//! only; with [`DiffOptions::ignore_formatting`] off, a paragraph that became a heading, a list item or
//! changed heading level is reported too ([`ChangeKind::FormatChanged`]).

mod align;
mod highlight;
mod lazy;
mod render;
mod report;
mod sheet;
mod word;

use crate::error::{invalid, Result};
use crate::model::{DocKind, Document};
use crate::pkg::{parse_xml, Package, P, S, W};
use crate::{read_bytes, InputFormat, Options};
use align::Ctx;

pub use highlight::{highlight_bytes_as, highlight_paths, CopyMode, HighlightedCopy};
pub use report::{ReportInfo, ReportLang};

/// The sheet that lists the changes in a highlighted copy.
pub(crate) const DEFAULT_CHANGES_NAME: &str = "Changes";
use serde::Serialize;

/// What to compare and how.
#[derive(Clone, Copy, Debug)]
pub struct DiffOptions {
    /// Leave out changes that are only formatting (a paragraph that became a heading, a changed heading
    /// level). On by default.
    pub ignore_formatting: bool,
    /// How the files are read (limits, hidden content, time limit).
    pub read: Options,
}

impl Default for DiffOptions {
    fn default() -> Self {
        DiffOptions {
            ignore_formatting: true,
            read: Options::default(),
        }
    }
}

/// What kind of change this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    /// A paragraph, list item, table or note that is only in the new file.
    Added,
    /// One that is only in the old file.
    Removed,
    /// A paragraph or table cell whose text changed (`spans` has the word-level detail).
    Edited,
    /// The same text at another place (`from` is where it was).
    Moved,
    /// Same text, different style (only reported when formatting is not ignored).
    FormatChanged,
    /// An Excel cell whose displayed value or formula changed.
    CellChanged,
    /// A table row or worksheet row that is only in the new file.
    RowAdded,
    /// A table row or worksheet row that is only in the old file.
    RowRemoved,
    SheetAdded,
    SheetRemoved,
    /// `old` and `new` are the names.
    SheetRenamed,
    /// `old` and `new` are "visible", "hidden" or "very hidden".
    SheetVisibilityChanged,
}

/// The part of a Word document a change is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Body,
    Header,
    Footer,
    Footnote,
}

/// Where a change is. Word: the heading it falls under and, for table cells, the table, row and column
/// (1-based, as the reader shows the table). Excel: the sheet and cell.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Location {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<Part>,
    /// The nearest heading above, with its number when the document numbers it ("4.2 Payment terms").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    /// Excel: the cell address ("C14"); rows: the row's number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell: Option<String>,
    /// Word: which table of the document (1-based, in order).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
}

/// What a word-level span did to the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanOp {
    Equal,
    Delete,
    Insert,
}

/// A piece of an edited text: unchanged, only in the old text, or only in the new one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WordSpan {
    pub op: SpanOp,
    pub text: String,
}

/// One difference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Change {
    pub kind: ChangeKind,
    /// Where it is in the new file (in the old file for removals).
    pub location: Location,
    /// Moves, and cells or rows that changed position: where it was before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<Location>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new: Option<String>,
    /// Moves and format changes: the text of the paragraph.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Word-level detail of an edited paragraph or cell.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub spans: Vec<WordSpan>,
    /// Excel: the formulas, when the cell has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_formula: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_formula: Option<String>,
}

impl Change {
    pub(crate) fn new(kind: ChangeKind, location: Location) -> Change {
        Change {
            kind,
            location,
            from: None,
            old: None,
            new: None,
            text: None,
            spans: Vec::new(),
            old_formula: None,
            new_formula: None,
        }
    }

    pub(crate) fn old(mut self, v: impl Into<String>) -> Self {
        self.old = Some(v.into());
        self
    }

    pub(crate) fn new_text(mut self, v: impl Into<String>) -> Self {
        self.new = Some(v.into());
        self
    }
}

/// The differences between two files.
#[derive(Clone, Debug, Serialize)]
pub struct DiffReport {
    pub kind: DocKind,
    pub changes: Vec<Change>,
}

impl DiffReport {
    /// No differences.
    pub fn is_identical(&self) -> bool {
        self.changes.is_empty()
    }

    /// Counts by kind of change (the same grouping the Word report and `summary` use).
    pub fn counts(&self) -> Counts {
        use ChangeKind::*;
        let n = |ks: &[ChangeKind]| self.changes.iter().filter(|c| ks.contains(&c.kind)).count();
        Counts {
            total: self.changes.len(),
            edited: n(&[Edited, CellChanged]),
            added: n(&[Added, RowAdded, SheetAdded]),
            removed: n(&[Removed, RowRemoved, SheetRemoved]),
            moved: n(&[Moved]),
            formatting_changed: n(&[FormatChanged]),
            sheets_renamed_or_hidden: n(&[SheetRenamed, SheetVisibilityChanged]),
        }
    }

    /// One line, "12 changes: 5 edited, 3 added, 2 removed, 2 moved" (no final full stop); "No changes" when
    /// the files are identical.
    pub fn summary(&self) -> String {
        let c = self.counts();
        if c.total == 0 {
            return "No changes".into();
        }
        let parts: Vec<String> = [
            ("edited", c.edited),
            ("added", c.added),
            ("removed", c.removed),
            ("moved", c.moved),
            ("formatting changed", c.formatting_changed),
            ("sheets renamed or hidden", c.sheets_renamed_or_hidden),
        ]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(l, n)| format!("{n} {l}"))
        .collect();
        format!(
            "{} change{}: {}",
            c.total,
            if c.total == 1 { "" } else { "s" },
            parts.join(", ")
        )
    }

    /// Plain text: changes grouped under their section, `-` old and `+` new.
    pub fn to_text(&self) -> String {
        render::text(self)
    }

    /// Markdown: a heading per section, edited words struck through and inserted words in bold.
    pub fn to_markdown(&self) -> String {
        render::markdown(self)
    }

    /// JSON like `to_json`, with a `summary` object (counts by kind) after `changes`. `summary` is passed in so
    /// a page of a long report can carry the counts of the whole report.
    pub fn to_json_with_summary(&self, pretty: bool, summary: Counts) -> String {
        #[derive(Serialize)]
        struct Out<'a> {
            kind: DocKind,
            changes: &'a [Change],
            summary: Counts,
        }
        let o = Out {
            kind: self.kind,
            changes: &self.changes,
            summary,
        };
        let r = if pretty {
            serde_json::to_string_pretty(&o)
        } else {
            serde_json::to_string(&o)
        };
        r.unwrap_or_default()
    }

    /// JSON: `{"kind": ..., "changes": [...]}`.
    pub fn to_json(&self, pretty: bool) -> String {
        let r = if pretty {
            serde_json::to_string_pretty(self)
        } else {
            serde_json::to_string(self)
        };
        r.unwrap_or_default()
    }
}

/// How many changes of each kind a report has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub total: usize,
    pub edited: usize,
    pub added: usize,
    pub removed: usize,
    pub moved: usize,
    pub formatting_changed: usize,
    pub sheets_renamed_or_hidden: usize,
}

/// What a file is, for deciding which pairs compare.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Docx,
    Xlsx,
    /// Excel 97-2003.
    Xls,
    Csv,
    Tsv,
    Pptx,
}

impl Source {
    /// How the format is named in messages.
    fn label(self) -> &'static str {
        match self {
            Source::Docx => "Word (.docx)",
            Source::Xlsx => "Excel (.xlsx)",
            Source::Xls => "Excel 97-2003 (.xls)",
            Source::Csv => "CSV",
            Source::Tsv => "TSV",
            Source::Pptx => "PowerPoint (.pptx)",
        }
    }

    /// The kind the report is labelled with.
    fn doc_kind(self) -> DocKind {
        match self {
            Source::Docx => DocKind::Docx,
            Source::Xlsx | Source::Xls => DocKind::Xlsx,
            Source::Csv => DocKind::Csv,
            Source::Tsv => DocKind::Tsv,
            Source::Pptx => DocKind::Pptx,
        }
    }
}

/// What can be compared with what, said the same way in every message.
const COMPARABLE: &str = "Word with Word (.docx), Excel with Excel (.xlsx or .xls), \
and CSV or TSV with CSV or TSV (.csv, .tsv)";

/// Whether two files can be compared: the same kind, an .xlsx with an .xls (both read into the same cell
/// grid), or a CSV with a TSV (delimited text is a one-sheet grid whatever the delimiter). A CSV or TSV is
/// not compared with a workbook: it has no sheet names, formulas or number formats to line up.
fn comparable(a: Source, b: Source) -> bool {
    use Source::{Csv, Tsv, Xls, Xlsx};
    a == b || matches!((a, b), (Xlsx, Xls) | (Xls, Xlsx) | (Csv, Tsv) | (Tsv, Csv))
}

/// A file loaded for comparison: its kind, its bytes (for Word and .xlsx files) and the cell grids of a
/// spreadsheet-like file.
pub(crate) struct Loaded {
    pub(crate) source: Source,
    pub(crate) data: Vec<u8>,
    pub(crate) grids: Vec<crate::xlsx::SheetGrid>,
    /// An .xlsx whose grids were not read: they are read sheet by sheet during the comparison.
    pub(crate) lazy: bool,
}

fn not_comparable(a: Source, b: Source) -> crate::Error {
    if a == Source::Pptx || b == Source::Pptx {
        return invalid(format!(
            "Comparing PowerPoint files is not supported yet. Files that compare: {COMPARABLE}"
        ));
    }
    invalid(format!(
        "Can't compare a {} file with a {} file. Files that compare: {COMPARABLE}",
        a.label(),
        b.label()
    ))
}

fn not_a_comparable_file() -> crate::Error {
    invalid(format!(
        "This is not a file Fetlar can compare. Files that compare: {COMPARABLE}"
    ))
}

/// Compare two Office files on disk. The file extensions help to tell CSV from TSV.
pub fn diff_paths(
    old: impl AsRef<std::path::Path>,
    new: impl AsRef<std::path::Path>,
    opts: &DiffOptions,
) -> Result<DiffReport> {
    let read =
        |p: &std::path::Path| std::fs::read(p).map_err(|e| crate::error::io_error(p.display(), &e));
    let (ho, hn) = (
        InputFormat::from_path(old.as_ref()),
        InputFormat::from_path(new.as_ref()),
    );
    diff_bytes_as(read(old.as_ref())?, ho, read(new.as_ref())?, hn, opts)
}

/// Compare two files in memory. They must be the same kind (two Word files, two workbooks, two delimited
/// text files), except that an .xlsx and an .xls, or a CSV and a TSV, compare too.
pub fn diff_bytes(old: Vec<u8>, new: Vec<u8>, opts: &DiffOptions) -> Result<DiffReport> {
    diff_bytes_as(old, None, new, None, opts)
}

/// Like [`diff_bytes`], with the format of each file when it is known (from a file name), which settles
/// whether a text file is CSV or TSV.
pub fn diff_bytes_as(
    old: Vec<u8>,
    old_format: Option<InputFormat>,
    new: Vec<u8>,
    new_format: Option<InputFormat>,
    opts: &DiffOptions,
) -> Result<DiffReport> {
    let (a, b) = (
        load_with(old, old_format, opts, true)?,
        load_with(new, new_format, opts, true)?,
    );
    compare(&a, &b, opts)
}

/// Compare two loaded files.
pub(crate) fn compare(a: &Loaded, b: &Loaded, opts: &DiffOptions) -> Result<DiffReport> {
    if !comparable(a.source, b.source) {
        return Err(not_comparable(a.source, b.source));
    }
    let ctx = Ctx::with_budget(opts.read.deadline, text_budget(opts));
    // A file that keeps no formulas (.xls here, CSV, TSV) cannot be said to differ in them.
    let has_formulas = |s: Source| matches!(s, Source::Xlsx);
    ctx.set_formulas(has_formulas(a.source) && has_formulas(b.source));
    let changes = match b.source {
        Source::Docx => {
            let (x, y) = (
                read_bytes(a.data.clone(), &opts.read)?,
                read_bytes(b.data.clone(), &opts.read)?,
            );
            word::diff_documents(&x, &y, opts, &ctx)
        }
        Source::Pptx => return Err(not_comparable(a.source, b.source)),
        _ if a.lazy && b.lazy => lazy::diff_workbooks(a, b, opts, &ctx)?,
        _ => {
            // A pair that is not two lazily read workbooks (an .xlsx with an .xls): read what was left unread.
            let read = |l: &Loaded| -> Result<Vec<crate::xlsx::SheetGrid>> {
                if l.lazy {
                    grids(l.data.clone(), opts)
                } else {
                    Ok(Vec::new())
                }
            };
            let (ra, rb) = (read(a)?, read(b)?);
            let ga = if a.lazy { &ra } else { &a.grids };
            let gb = if b.lazy { &rb } else { &b.grids };
            sheet::diff_workbooks(ga, gb, &ctx)
        }
    };
    if ctx.expired() {
        return Err(crate::error::timeout());
    }
    over_budget(&ctx)?;
    Ok(DiffReport {
        kind: b.source.doc_kind(),
        changes,
    })
}

/// Read a file and say what it is. Office files are told by their zip parts, an old Excel file by its
/// container, and anything else is tried as CSV or TSV text.
pub(crate) fn load(data: Vec<u8>, hint: Option<InputFormat>, opts: &DiffOptions) -> Result<Loaded> {
    load_with(data, hint, opts, false)
}

/// [`load`]; with `lazy`, the grids of an .xlsx are left unread (see [`Loaded::lazy`]).
fn load_with(
    data: Vec<u8>,
    hint: Option<InputFormat>,
    opts: &DiffOptions,
    lazy: bool,
) -> Result<Loaded> {
    if data.starts_with(&crate::xls::CFB_MAGIC) {
        return match crate::xls::open(data, &opts.read)? {
            crate::xls::Container::Workbook(stream) => Ok(Loaded {
                source: Source::Xls,
                data: Vec::new(),
                grids: crate::xls::grids(&stream, &opts.read)?,
                lazy: false,
            }),
            crate::xls::Container::Refused(why) => Err(invalid(why)),
        };
    }
    let zip_error = if data.starts_with(b"PK") || crate::input::has_zip_signature(&data) {
        match sniff_zip(&data, opts) {
            Ok(source) => return finish_zip(data, source, opts, lazy),
            // A text file that merely contains a zip signature falls through to the text readers.
            Err(e) if data.starts_with(b"PK") => return Err(e),
            Err(e) => Some(e),
        }
    } else {
        None
    };
    match crate::input::read_grid(&data, hint, &opts.read)? {
        Some((kind, grid)) => Ok(Loaded {
            source: if kind == DocKind::Tsv {
                Source::Tsv
            } else {
                Source::Csv
            },
            data: Vec::new(),
            grids: vec![grid],
            lazy: false,
        }),
        None => Err(zip_error.unwrap_or_else(not_a_comparable_file)),
    }
}

fn finish_zip(data: Vec<u8>, source: Source, opts: &DiffOptions, lazy: bool) -> Result<Loaded> {
    let lazy = lazy && source == Source::Xlsx;
    let grids = if source == Source::Xlsx && !lazy {
        grids(data.clone(), opts)?
    } else {
        Vec::new()
    };
    Ok(Loaded {
        source,
        data,
        grids,
        lazy,
    })
}

/// Compare two parsed Word documents. Excel files need their cell addresses, which the document model does
/// not keep: use [`diff_bytes`] or [`diff_paths`] for them.
pub fn diff_documents(old: &Document, new: &Document, opts: &DiffOptions) -> Result<DiffReport> {
    if old.kind != new.kind {
        return Err(mixed(old.kind, new.kind));
    }
    match new.kind {
        DocKind::Docx => {
            let ctx = Ctx::with_budget(opts.read.deadline, text_budget(opts));
            let changes = word::diff_documents(old, new, opts, &ctx);
            if ctx.expired() {
                return Err(crate::error::timeout());
            }
            Ok(DiffReport {
                kind: DocKind::Docx,
                changes,
            })
        }
        DocKind::Xlsx => Err(invalid(
            "Excel files are compared from their bytes (diff_bytes or diff_paths), not from parsed documents",
        )),
        other => Err(unsupported(other)),
    }
}

/// Bytes of formula and value text a report may hold: the expanded-size limit of the read.
fn text_budget(opts: &DiffOptions) -> u64 {
    opts.read
        .limits
        .max_uncompressed_mb
        .saturating_mul(1024 * 1024)
}

fn over_budget(ctx: &Ctx) -> Result<()> {
    if ctx.over_budget() {
        return Err(crate::error::too_large(
            "The differences hold more text than the size limit allows; compare smaller files",
        ));
    }
    Ok(())
}

fn mixed(a: DocKind, b: DocKind) -> crate::Error {
    invalid(format!(
        "Can't compare a {} file with a {} file; both must be the same kind",
        a.as_str(),
        b.as_str()
    ))
}

fn unsupported(kind: DocKind) -> crate::Error {
    invalid(format!(
        "Comparing {} files is not supported yet; compare Word or Excel files",
        kind.as_str()
    ))
}

/// What kind of Office file this zip is. The zip's part names say so without reading anything; a file they
/// do not settle (an unusual layout, a zip behind junk) is opened and its main part looked at, which also
/// gives the reader's own errors.
fn sniff_zip(data: &[u8], opts: &DiffOptions) -> Result<Source> {
    if let Ok(zip) = zip::ZipArchive::new(std::io::Cursor::new(data)) {
        let has = |n: &str| {
            zip.file_names()
                .any(|f| f.as_ref().is_ok_and(|f| f.eq_ignore_ascii_case(n)))
        };
        for (name, source) in [
            ("word/document.xml", Source::Docx),
            ("xl/workbook.xml", Source::Xlsx),
            ("ppt/presentation.xml", Source::Pptx),
        ] {
            if has(name) {
                return Ok(source);
            }
        }
    }
    open(data.to_vec(), opts).map(|(_, _, k)| match k {
        DocKind::Docx => Source::Docx,
        DocKind::Pptx => Source::Pptx,
        _ => Source::Xlsx,
    })
}

/// Open the package and say what kind of Office file it is.
fn open(data: Vec<u8>, opts: &DiffOptions) -> Result<(Package, String, DocKind)> {
    let pkg = Package::open(data, opts.read.limits, opts.read.deadline)?;
    let main = pkg
        .rel_of_type("", "officeDocument")?
        .ok_or_else(|| invalid("Not an Office document (no main part)"))?;
    if !pkg.has(&main) {
        return Err(invalid(
            "The Office file is damaged: its main document part is missing",
        ));
    }
    let src = pkg.text(&main)?;
    let doc = parse_xml(&src)?;
    let tn = doc.root_element().tag_name();
    let kind = match (tn.namespace().unwrap_or(""), tn.name()) {
        (W, "document") => DocKind::Docx,
        (P, "presentation") => DocKind::Pptx,
        (S, "workbook") => DocKind::Xlsx,
        _ => return Err(invalid("Unsupported Office document type")),
    };
    Ok((pkg, main, kind))
}

fn grids(data: Vec<u8>, opts: &DiffOptions) -> Result<Vec<crate::xlsx::SheetGrid>> {
    let (pkg, main, _) = open(data, opts)?;
    let src = pkg.text(&main)?;
    let doc = parse_xml(&src)?;
    let grids = crate::xlsx::Xlsx::new(&pkg, &main, false, opts.read.hidden)?.grids(&doc)?;
    if pkg.expired() {
        return Err(crate::error::timeout());
    }
    Ok(grids)
}
