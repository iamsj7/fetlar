//! A streaming Excel (.xlsx) writer: right-to-left sheets, Arabic text, number formats, dates, formulas
//! with stored results, fonts, fills, borders, alignment, merged cells, frozen panes, filters. The output
//! opens in Excel without repair.
//!
//! ```
//! use fetlar::write::xlsx::{SheetOptions, Style, XlsxOptions, XlsxWriter};
//! use fetlar::write::{Cell, DateTime};
//!
//! let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
//! let head = w.add_style(&Style::new().bold().fill_rgb(0xDDEBF7)).unwrap();
//! let money = w.add_style(&Style::new().num_format("#,##0.00")).unwrap();
//! w.add_sheet("الميزانية", SheetOptions::new().rtl().freeze(1, 0)).unwrap();
//! w.write_styled_cells([("البند", head), ("المبلغ", head)].map(|(t, s)| (Cell::Text(t), s))).unwrap();
//! w.write_styled_cells([(Cell::Text("الإيجار"), Default::default()), (Cell::Float(1250.5), money)]).unwrap();
//! w.write_cells([Cell::DateTime(DateTime::date(2026, 3, 1).unwrap()), Cell::Bool(true)]).unwrap();
//! let bytes = w.finish().unwrap();
//! assert!(bytes.starts_with(b"PK"));
//! ```
//!
//! # Streaming
//!
//! Sheets are written one after another straight into the zip: when the next sheet starts (or on
//! [`finish`](XlsxWriter::finish)) the previous one is complete. Rows go out as they are written, so memory
//! stays flat however many rows there are. What is kept until the end is small: styles, sheet names, merged
//! ranges, and, only with [`StringMode::Shared`], every distinct string. Everything before a sheet's rows
//! (right-to-left, frozen panes, column widths) is given in [`SheetOptions`] when the sheet starts; merges
//! and the filter can be added any time before the sheet ends.
//!
//! # Order
//!
//! Rows must be written in increasing order and the cells of a row in increasing column order; a cell out
//! of order is an error ([`Error::Invalid`]), not silently reordered, because reordering would need the
//! whole sheet in memory. Row options ([`XlsxWriter::set_row`]) must come before the row's first cell.

mod autowidth;
mod drawing;
mod export;
mod extras;
mod formula;
mod range;
mod style;
mod xml;

pub use style::{
    Alignment, Border, BorderSide, BorderStyle, Color, Font, HAlign, NamedStyleId, NumFormat,
    ReadingOrder, Style, StyleId, Underline, VAlign, VerticalAlign,
};

pub use export::{from_document, write_document};
pub use extras::{
    Compare, CondRule, Highlight, LinkTarget, Orientation, PrintSetup, Table, Validation,
    ValidationKind,
};
pub use range::Range;

pub use autowidth::{display_text, text_width, WidthTracker, AUTO_MAX, AUTO_MIN};
pub use drawing::{
    parse_chart_ref, Chart, ChartKind, ChartPoint, ChartSeries, Legend, Picture, Placement,
    Stacking, MAX_DRAWINGS_PER_SHEET, MAX_SERIES_POINTS,
};

use super::{Cached, Cell, DateTime};
use crate::error::{invalid, Error, Result};
use crate::numfmt;
use rustc_hash::FxHashMap;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use style::{hex_color, Styles};
use xml::{attr, cell_ref, cell_ref_string, col_letters, num, plain, xstring};
use zip::write::{SimpleFileOptions, StreamWriter};
use zip::{CompressionMethod, ZipWriter};

/// Excel's limits.
pub const MAX_ROWS: u32 = 1_048_576;
pub const MAX_COLUMNS: u32 = 16_384;
/// Longest text in a cell, in UTF-16 units, as Excel counts.
pub const MAX_CELL_CHARS: usize = 32_767;
const MAX_FORMULA_CHARS: usize = 8_192;
const MAX_SHEETS: usize = 65_000;

/// Bytes are handed to the zip once this many are buffered.
/// Shape ids of one `o:idmap` block: a block is 1,024 ids and the first is not used for shapes.
pub(crate) const VML_SHAPES_PER_BLOCK: u32 = 1023;
const FLUSH_AT: usize = 256 * 1024;

/// How text cells are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum StringMode {
    /// Each text cell holds its own text (`t="inlineStr"`). No table to keep: memory stays flat whatever
    /// the number of distinct strings, and writing is faster. Excel and every reader open it; Excel turns
    /// it into a shared table when you save. The file is a little larger when strings repeat. The default.
    #[default]
    Inline,
    /// One shared table of distinct strings (`sharedStrings.xml`), cells hold an index. Smaller files when
    /// text repeats a lot (status columns, categories), but all distinct strings stay in memory until the
    /// end and each cell costs a hash lookup.
    Shared,
}

/// Properties shown under File > Info in Excel.
#[derive(Clone, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct DocProperties {
    pub title: Option<String>,
    pub subject: Option<String>,
    pub author: Option<String>,
    pub keywords: Option<String>,
    pub comments: Option<String>,
    pub company: Option<String>,
    /// When the workbook was created. Left out when `None`, so the same input gives the same file.
    pub created: Option<DateTime>,
}

impl DocProperties {
    #[must_use]
    pub fn title(mut self, v: &str) -> Self {
        self.title = Some(v.into());
        self
    }
    #[must_use]
    pub fn subject(mut self, v: &str) -> Self {
        self.subject = Some(v.into());
        self
    }
    #[must_use]
    pub fn author(mut self, v: &str) -> Self {
        self.author = Some(v.into());
        self
    }
    #[must_use]
    pub fn keywords(mut self, v: &str) -> Self {
        self.keywords = Some(v.into());
        self
    }
    #[must_use]
    pub fn comments(mut self, v: &str) -> Self {
        self.comments = Some(v.into());
        self
    }
    #[must_use]
    pub fn company(mut self, v: &str) -> Self {
        self.company = Some(v.into());
        self
    }
    #[must_use]
    pub fn created(mut self, v: DateTime) -> Self {
        self.created = Some(v);
        self
    }
}

/// What the workbook looks like.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct XlsxOptions {
    /// How text is stored. Default [`StringMode::Inline`].
    pub strings: StringMode,
    /// Use the 1904 date system (Excel for Mac before 2011) instead of 1900. Default `false`.
    pub date1904: bool,
    /// Deflate level, 0 (stored) to 9. Default 4. Measured on 300,000 rows of mixed text, numbers and dates
    /// (seconds, file size): level 1 0.18 s 17.0 MB, 2 0.19 s 11.9 MB, 3 0.20 s 11.1 MB, 4 0.22 s 10.5 MB,
    /// 6 0.41 s 10.4 MB, 9 1.21 s 10.3 MB. From level 4 on the file hardly shrinks, but the time doubles.
    pub compression: u8,
    /// Document properties.
    pub properties: DocProperties,
    /// Add the `_xlfn.` prefix Excel needs to formulas that use functions newer than Excel 2007
    /// (`XLOOKUP`, `TEXTJOIN`, `CONCAT`, `IFS`, `FILTER`, ...). Without it Excel shows `#NAME?`. Default
    /// `true`. Turn it off when your formulas already carry the prefixes. Parameter names of `LET` and
    /// `LAMBDA` need `_xlpm.` and are not touched.
    pub future_functions: bool,
    /// The author of comments (notes). Default: the document author, or `Author`.
    pub comment_author: Option<String>,
    /// Allow a sheet or the shared strings to grow past 4 GB (writes ZIP64 entries, which some readers cannot
    /// open: pandoc, older tools). Default `false`: a part over 4 GB is an error.
    pub large_file: bool,
}

impl Default for XlsxOptions {
    fn default() -> Self {
        XlsxOptions {
            strings: StringMode::Inline,
            date1904: false,
            compression: 4,
            properties: DocProperties::default(),
            future_functions: true,
            comment_author: None,
            large_file: false,
        }
    }
}

impl XlsxOptions {
    /// Check the options. Fails with [`Error::Invalid`].
    pub fn validate(&self) -> Result<()> {
        if self.compression > 9 {
            return Err(invalid("The compression level must be 0 to 9"));
        }
        Ok(())
    }
    #[must_use]
    pub fn strings(mut self, v: StringMode) -> Self {
        self.strings = v;
        self
    }
    #[must_use]
    pub fn date1904(mut self, v: bool) -> Self {
        self.date1904 = v;
        self
    }
    #[must_use]
    pub fn compression(mut self, v: u8) -> Self {
        self.compression = v;
        self
    }
    #[must_use]
    pub fn large_file(mut self, v: bool) -> Self {
        self.large_file = v;
        self
    }
    #[must_use]
    pub fn properties(mut self, v: DocProperties) -> Self {
        self.properties = v;
        self
    }
    #[must_use]
    pub fn future_functions(mut self, v: bool) -> Self {
        self.future_functions = v;
        self
    }
    #[must_use]
    pub fn comment_author(mut self, v: &str) -> Self {
        self.comment_author = Some(v.into());
        self
    }
}

/// Whether a sheet shows in the tab bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum SheetState {
    #[default]
    Visible,
    /// Hidden; the user can unhide it.
    Hidden,
    /// Hidden; only code can unhide it.
    VeryHidden,
}

/// Settings of a column or a run of columns.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Column {
    /// First column, 0-based.
    pub first: u32,
    /// Last column, 0-based, at least `first`.
    pub last: u32,
    /// Width in characters of the default font, as Excel's column width dialog shows it.
    pub width: Option<f64>,
    pub hidden: bool,
    /// Format of the empty cells of the column.
    pub style: StyleId,
}

impl Column {
    /// One column.
    pub fn at(col: u32) -> Column {
        Column::range(col, col)
    }
    /// A run of columns, `first` to `last` included.
    pub fn range(first: u32, last: u32) -> Column {
        Column {
            first,
            last,
            width: None,
            hidden: false,
            style: StyleId::DEFAULT,
        }
    }
    #[must_use]
    pub fn width(mut self, w: f64) -> Self {
        self.width = Some(w);
        self
    }
    #[must_use]
    pub fn hidden(mut self) -> Self {
        self.hidden = true;
        self
    }
    #[must_use]
    pub fn style(mut self, s: StyleId) -> Self {
        self.style = s;
        self
    }
}

/// Settings of a row.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct RowOptions {
    /// Height in points (0 to 409.5).
    pub height: Option<f64>,
    pub hidden: bool,
    /// Format of the empty cells of the row.
    pub style: StyleId,
    /// Outline (grouping) level, 0 to 7.
    pub outline_level: u8,
    /// The group below this row is collapsed.
    pub collapsed: bool,
}

impl RowOptions {
    pub fn new() -> Self {
        Self::default()
    }
    #[must_use]
    pub fn height(mut self, pt: f64) -> Self {
        self.height = Some(pt);
        self
    }
    #[must_use]
    pub fn hidden(mut self) -> Self {
        self.hidden = true;
        self
    }
    #[must_use]
    pub fn style(mut self, s: StyleId) -> Self {
        self.style = s;
        self
    }
    #[must_use]
    pub fn outline_level(mut self, level: u8) -> Self {
        self.outline_level = level;
        self
    }
    #[must_use]
    pub fn collapsed(mut self) -> Self {
        self.collapsed = true;
        self
    }
}

/// What a sheet looks like. Everything here is written before the first row, so it is given when the sheet
/// starts.
#[derive(Clone, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct SheetOptions {
    /// Right to left: column A is on the right, as for Arabic and Hebrew.
    pub rtl: bool,
    pub state: SheetState,
    /// Rows and columns kept in view when scrolling: `(rows, columns)`.
    pub freeze: Option<(u32, u32)>,
    /// Column settings, in any order; they must not overlap.
    pub columns: Vec<Column>,
    /// Tab color.
    pub tab_color: Option<Color>,
    /// Hide the grid lines.
    pub hide_gridlines: bool,
    /// The deepest outline level rows will use (0 for none); needed for Excel to show the group buttons.
    pub outline_levels: u8,
    /// Printing: page setup, titles, area, header and footer, breaks.
    pub print: Option<PrintSetup>,
}

impl SheetOptions {
    pub fn new() -> Self {
        Self::default()
    }
    #[must_use]
    pub fn rtl(mut self) -> Self {
        self.rtl = true;
        self
    }
    #[must_use]
    pub fn state(mut self, s: SheetState) -> Self {
        self.state = s;
        self
    }
    /// Freeze the first `rows` rows and `cols` columns.
    #[must_use]
    pub fn freeze(mut self, rows: u32, cols: u32) -> Self {
        self.freeze = Some((rows, cols));
        self
    }
    #[must_use]
    pub fn column(mut self, c: Column) -> Self {
        self.columns.push(c);
        self
    }
    #[must_use]
    pub fn tab_color(mut self, c: Color) -> Self {
        self.tab_color = Some(c);
        self
    }
    #[must_use]
    pub fn hide_gridlines(mut self) -> Self {
        self.hide_gridlines = true;
        self
    }
    /// Declare the deepest row outline level (1 to 7) that [`RowOptions::outline_level`] will use.
    #[must_use]
    pub fn outline_levels(mut self, n: u8) -> Self {
        self.outline_levels = n;
        self
    }
    #[must_use]
    pub fn print(mut self, p: PrintSetup) -> Self {
        self.print = Some(p);
        self
    }
}

/// Check a sheet name as Excel does: 1 to 31 characters (UTF-16 units), none of `[ ] : * ? / \`, not
/// starting or ending with `'`, not `History`. Uniqueness (case-insensitive) is checked by the writer.
pub fn validate_sheet_name(name: &str) -> Result<()> {
    let bad = |m: &str| Err(invalid(format!("Sheet name \"{name}\": {m}")));
    if name.is_empty() {
        return bad("it is empty");
    }
    if name.encode_utf16().count() > 31 {
        return bad("it is longer than 31 characters");
    }
    if let Some(c) = name.chars().find(|c| {
        matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\')
            || c.is_control()
            || matches!(c, '\u{FFFE}' | '\u{FFFF}')
    }) {
        return bad(&format!(
            "it has the character {c:?}, which Excel does not allow"
        ));
    }
    if name.starts_with('\'') || name.ends_with('\'') {
        return bad("it starts or ends with an apostrophe");
    }
    if name.eq_ignore_ascii_case("history") {
        return bad("Excel reserves the name History");
    }
    Ok(())
}

struct SheetMeta {
    name: String,
    state: SheetState,
    autofilter: Option<Range>,
    print: Option<PrintSetup>,
}

/// The sheet being written.
struct Open {
    /// Rows below this are done or open.
    floor: u32,
    /// Where `write_cells` puts the next row.
    cursor: u32,
    /// The row element in progress.
    row: Option<u32>,
    /// The last column written in it.
    last_col: Option<u32>,
    pending: Option<(u32, RowOptions)>,
    merges: Vec<Range>,
    links: Vec<(u32, u32, LinkTarget)>,
    comments: Vec<(u32, u32, String)>,
    validations: Vec<Validation>,
    conds: Vec<extras::CondFormat>,
    tables: Vec<Table>,
    /// For each table, which header cells have been written.
    headers: Vec<Vec<bool>>,
    print: Option<PrintSetup>,
    pictures: Vec<Picture>,
    charts: Vec<Chart>,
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
            // The zip writer tries to finish the archive when it is dropped, and prints when that fails
            // too: after an error nothing more goes out, and nothing is printed.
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

/// Writes an Excel workbook to any [`Write`] (no seeking needed).
///
/// Call [`finish`](Self::finish) to get a complete file. Dropping the writer without it leaves an
/// incomplete file: discard it.
pub struct XlsxWriter<W: Write> {
    zip: Option<Zip<W>>,
    closed: Arc<AtomicBool>,
    opts: XlsxOptions,
    buf: Vec<u8>,
    scratch: Vec<u8>,
    /// The formula being written, escaped.
    fscratch: Vec<u8>,
    vml_blocks: u32,
    styles: Styles,
    sheets: Vec<SheetMeta>,
    names: Vec<String>,
    sheet: Option<Open>,
    /// Index of the sheet shown first, once there is a visible one.
    active: Option<usize>,
    shared: FxHashMap<Box<str>, u32>,
    shared_xml: Vec<u8>,
    shared_refs: u64,
    date_style: [Option<StyleId>; 2],
    defined: Vec<(String, String)>,
    table_names: Vec<String>,
    tables: u32,
    comment_parts: u32,
    drawing_parts: u32,
    chart_parts: u32,
    media_parts: u32,
    /// Sheets named by charts, to be found among the workbook's sheets when it is finished.
    chart_sheets: Vec<String>,
    vml: bool,
    overrides: Vec<(String, &'static str)>,
    /// A formula without a stored result was written: Excel must calculate on opening.
    needs_calc: bool,
    poisoned: bool,
}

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

impl<W: Write> XlsxWriter<W> {
    /// Start a workbook. Fails with [`Error::Invalid`] if the options are not valid.
    pub fn new(inner: W, opts: XlsxOptions) -> Result<Self> {
        opts.validate()?;
        let closed = Arc::new(AtomicBool::new(false));
        let zip = ZipWriter::new_stream(Gate {
            inner,
            closed: Arc::clone(&closed),
        });
        Ok(XlsxWriter {
            zip: Some(zip),
            closed,
            opts,
            buf: Vec::with_capacity(FLUSH_AT + 8192),
            scratch: Vec::new(),
            fscratch: Vec::new(),
            vml_blocks: 0,
            styles: Styles::new(),
            sheets: Vec::new(),
            names: Vec::new(),
            sheet: None,
            active: None,
            shared: FxHashMap::default(),
            shared_xml: Vec::new(),
            shared_refs: 0,
            date_style: [None; 2],
            defined: Vec::new(),
            table_names: Vec::new(),
            tables: 0,
            comment_parts: 0,
            drawing_parts: 0,
            chart_parts: 0,
            media_parts: 0,
            chart_sheets: Vec::new(),
            vml: false,
            overrides: Vec::new(),
            needs_calc: false,
            poisoned: false,
        })
    }

    fn check(&self) -> Result<()> {
        if self.poisoned {
            Err(Error::Io {
                kind: std::io::ErrorKind::Other,
                message: "An earlier write failed; the XLSX writer can't continue".into(),
            })
        } else {
            Ok(())
        }
    }

    /// Register a cell format. Equal styles give equal ids.
    pub fn add_style(&mut self, style: &Style) -> Result<StyleId> {
        self.check()?;
        self.styles.add(style)
    }

    /// Register a named cell style (what Excel lists under Cell Styles). Cells use it through a [`Style`]
    /// that is [`based_on`](Style::based_on) it: whatever that style leaves at its default comes from the
    /// named style.
    pub fn add_named_style(&mut self, name: &str, style: &Style) -> Result<NamedStyleId> {
        self.check()?;
        self.styles.add_named(name, style)
    }

    /// Start a sheet; the sheet before it (if any) is finished. Fails with [`Error::Invalid`] for a bad or
    /// repeated name (see [`validate_sheet_name`]; names are unique ignoring case) or bad options.
    pub fn add_sheet(&mut self, name: &str, opts: SheetOptions) -> Result<()> {
        self.check()?;
        validate_sheet_name(name)?;
        let lower = fold(name);
        if self.names.contains(&lower) {
            return Err(invalid(format!(
                "There is already a sheet named \"{name}\""
            )));
        }
        if self.sheets.len() >= MAX_SHEETS {
            return Err(invalid("Too many sheets"));
        }
        let mut cols = opts.columns.clone();
        cols.sort_by_key(|c| c.first);
        let mut prev_last: Option<u32> = None;
        for c in &cols {
            if c.first > c.last || c.last >= MAX_COLUMNS {
                return Err(invalid(format!(
                    "Column settings for columns {} to {} are outside the sheet",
                    c.first, c.last
                )));
            }
            if prev_last.is_some_and(|p| c.first <= p) {
                return Err(invalid("Column settings overlap"));
            }
            if let Some(w) = c.width {
                if !(0.0..=255.0).contains(&w) {
                    return Err(invalid("A column width must be 0 to 255 characters"));
                }
            }
            if !self.styles.contains(c.style) {
                return Err(invalid("Unknown style"));
            }
            prev_last = Some(c.last);
        }
        if let Some((r, c)) = opts.freeze {
            if (r == 0 && c == 0) || r >= MAX_ROWS || c >= MAX_COLUMNS {
                return Err(invalid(
                    "Frozen rows and columns must be inside the sheet, and not both 0",
                ));
            }
        }
        if opts.outline_levels > 7 {
            return Err(invalid("Outline levels are 0 to 7"));
        }
        if let Some(p) = &opts.print {
            p.validate()?;
        }
        self.end_sheet()?;
        let first_visible = opts.state == SheetState::Visible && self.active.is_none();
        if first_visible {
            self.active = Some(self.sheets.len());
        }
        let n = self.sheets.len() + 1;
        self.start_part(&format!("xl/worksheets/sheet{n}.xml"), true)?;
        let b = &mut self.buf;
        b.extend_from_slice(
            b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">",
        );
        let fit = opts.print.as_ref().is_some_and(|p| p.fit_width);
        if opts.tab_color.is_some() || fit {
            b.extend_from_slice(b"<sheetPr>");
            if let Some(c) = opts.tab_color {
                b.extend_from_slice(b"<tabColor rgb=\"");
                hex_color(b, c);
                b.extend_from_slice(b"\"/>");
            }
            if fit {
                b.extend_from_slice(b"<pageSetUpPr fitToPage=\"1\"/>");
            }
            b.extend_from_slice(b"</sheetPr>");
        }
        b.extend_from_slice(b"<sheetViews><sheetView");
        if opts.hide_gridlines {
            b.extend_from_slice(b" showGridLines=\"0\"");
        }
        if opts.rtl {
            b.extend_from_slice(b" rightToLeft=\"1\"");
        }
        if first_visible {
            b.extend_from_slice(b" tabSelected=\"1\"");
        }
        b.extend_from_slice(b" workbookViewId=\"0\">");
        if let Some((r, c)) = opts.freeze {
            let mut tl = Vec::new();
            cell_ref(&mut tl, r, c);
            let tl = String::from_utf8_lossy(&tl).into_owned();
            b.extend_from_slice(b"<pane");
            if c > 0 {
                b.extend_from_slice(b" xSplit=\"");
                num(b, u64::from(c));
                b.push(b'"');
            }
            if r > 0 {
                b.extend_from_slice(b" ySplit=\"");
                num(b, u64::from(r));
                b.push(b'"');
            }
            let pane = match (r > 0, c > 0) {
                (true, true) => "bottomRight",
                (true, false) => "bottomLeft",
                _ => "topRight",
            };
            b.extend_from_slice(
                format!(" topLeftCell=\"{tl}\" activePane=\"{pane}\" state=\"frozen\"/>")
                    .as_bytes(),
            );
            if r > 0 && c > 0 {
                b.extend_from_slice(
                    b"<selection pane=\"topRight\"/><selection pane=\"bottomLeft\"/>",
                );
            }
            b.extend_from_slice(
                format!("<selection pane=\"{pane}\" activeCell=\"{tl}\" sqref=\"{tl}\"/>")
                    .as_bytes(),
            );
        }
        b.extend_from_slice(b"</sheetView></sheetViews><sheetFormatPr defaultRowHeight=\"15\"");
        if opts.outline_levels > 0 {
            b.extend_from_slice(b" outlineLevelRow=\"");
            num(b, u64::from(opts.outline_levels));
            b.push(b'"');
        }
        b.extend_from_slice(b"/>");
        if !cols.is_empty() {
            b.extend_from_slice(b"<cols>");
            for c in &cols {
                b.extend_from_slice(b"<col min=\"");
                num(b, u64::from(c.first) + 1);
                b.extend_from_slice(b"\" max=\"");
                num(b, u64::from(c.last) + 1);
                b.extend_from_slice(b"\" width=\"");
                // A hidden column without a width keeps Excel's default width.
                let w = c.width.unwrap_or(8.43);
                push_width(b, w);
                b.push(b'"');
                if c.style != StyleId::DEFAULT {
                    b.extend_from_slice(b" style=\"");
                    num(b, u64::from(c.style.index()));
                    b.push(b'"');
                }
                if c.hidden {
                    b.extend_from_slice(b" hidden=\"1\"");
                }
                if c.width.is_some() {
                    b.extend_from_slice(b" customWidth=\"1\"");
                }
                b.extend_from_slice(b"/>");
            }
            b.extend_from_slice(b"</cols>");
        }
        b.extend_from_slice(b"<sheetData>");
        self.names.push(lower);
        self.sheets.push(SheetMeta {
            name: name.to_string(),
            state: opts.state,
            autofilter: None,
            print: opts.print.clone(),
        });
        self.sheet = Some(Open {
            floor: 0,
            cursor: 0,
            row: None,
            last_col: None,
            pending: None,
            merges: Vec::new(),
            links: Vec::new(),
            comments: Vec::new(),
            validations: Vec::new(),
            conds: Vec::new(),
            tables: Vec::new(),
            headers: Vec::new(),
            print: opts.print.clone(),
            pictures: Vec::new(),
            charts: Vec::new(),
        });
        self.maybe_flush()
    }

    /// Merge a block of cells. It must have more than one cell, and must not overlap (or repeat) another
    /// merged block of the sheet or a table; those are errors you can recover from. (With thousands of
    /// merges on one sheet the overlap check among merges is left to the end of the sheet.)
    pub fn merge(&mut self, range: Range) -> Result<()> {
        self.check()?;
        range.check()?;
        if range.is_cell() {
            return Err(invalid("A merged range needs more than one cell"));
        }
        let s = self.sheet.as_mut().ok_or_else(no_sheet)?;
        if let Some(t) = s.tables.iter().find(|t| t.range.intersects(&range)) {
            return Err(invalid(format!(
                "Merged range {range} overlaps table \"{}\"; Excel refuses such a file",
                t.name
            )));
        }
        if s.merges.len() < 4096 {
            if let Some(o) = s.merges.iter().find(|m| m.intersects(&range)) {
                return Err(invalid(format!("Merged range {range} overlaps {o}")));
            }
        }
        s.merges.push(range);
        Ok(())
    }

    /// Put a filter (drop-down buttons) on the header row of a range. One per sheet; a second call
    /// replaces the first. It must not overlap a table (a table has its own filter).
    pub fn autofilter(&mut self, range: Range) -> Result<()> {
        self.check()?;
        range.check()?;
        let s = self.sheet.as_ref().ok_or_else(no_sheet)?;
        if let Some(t) = s.tables.iter().find(|t| t.range.intersects(&range)) {
            return Err(invalid(format!(
                "The filter {range} overlaps table \"{}\"; Excel refuses such a file",
                t.name
            )));
        }
        if let Some(m) = self.sheets.last_mut() {
            m.autofilter = Some(range);
        }
        Ok(())
    }

    /// Put a hyperlink on a cell (the cell's own text and style are written separately; Excel's usual look
    /// is blue and underlined). Any time before the sheet ends.
    pub fn add_hyperlink(&mut self, row: u32, col: u32, target: LinkTarget) -> Result<()> {
        self.check()?;
        if row >= MAX_ROWS || col >= MAX_COLUMNS {
            return Err(invalid("A hyperlink is outside the sheet"));
        }
        match &target {
            LinkTarget::Url(u) => {
                if u.is_empty()
                    || u.encode_utf16().count() > 2079
                    || u.chars().any(char::is_control)
                {
                    return Err(invalid("A hyperlink address is 1 to 2,079 characters"));
                }
            }
            LinkTarget::Cell { sheet, cell } => {
                validate_sheet_name(sheet)?;
                if !Range::parse(cell).is_ok_and(|r| r.is_cell()) {
                    return Err(invalid(format!("\"{cell}\" is not a cell reference")));
                }
            }
            #[allow(unreachable_patterns)]
            _ => {}
        }
        let s = self.sheet.as_mut().ok_or_else(no_sheet)?;
        if s.links.len() >= 65_000 {
            return Err(invalid("Too many hyperlinks on a sheet"));
        }
        s.links.push((row, col, target));
        Ok(())
    }

    /// Put a note (comment) on a cell. At most one per cell; 32,767 characters.
    pub fn add_comment(&mut self, row: u32, col: u32, text: &str) -> Result<()> {
        self.check()?;
        if row >= MAX_ROWS || col >= MAX_COLUMNS {
            return Err(invalid("A comment is outside the sheet"));
        }
        check_text(text).map_err(|n| {
            invalid(format!(
                "A comment holds at most {MAX_CELL_CHARS} characters; this one has {n}"
            ))
        })?;
        let s = self.sheet.as_mut().ok_or_else(no_sheet)?;
        if s.comments.iter().any(|c| (c.0, c.1) == (row, col)) {
            return Err(invalid("A cell has at most one comment"));
        }
        s.comments.push((row, col, text.to_string()));
        Ok(())
    }

    /// Put a picture on the sheet (PNG, JPEG or GIF). Any time before the sheet ends.
    pub fn add_picture(&mut self, p: Picture) -> Result<()> {
        self.check()?;
        p.check()?;
        let s = self.sheet.as_mut().ok_or_else(no_sheet)?;
        if s.pictures.len() + s.charts.len() >= MAX_DRAWINGS_PER_SHEET {
            return Err(invalid(format!(
                "A sheet holds at most {MAX_DRAWINGS_PER_SHEET} pictures and charts"
            )));
        }
        s.pictures.push(p);
        Ok(())
    }

    /// Put a chart on the sheet. Its ranges must be on sheets of the workbook: the sheets that are already
    /// started are checked now, the others (a chart may read from a sheet that comes later) when the
    /// workbook is finished. Any time before the sheet ends.
    pub fn add_chart(&mut self, c: Chart) -> Result<()> {
        self.check()?;
        let own = self
            .sheets
            .last()
            .map(|m| m.name.clone())
            .ok_or_else(no_sheet)?;
        let refs = c.check(&own)?;
        for r in &refs {
            if self.sheets.iter().any(|m| fold(&m.name) == fold(r)) {
                continue;
            }
            self.chart_sheets.push(r.clone());
        }
        let s = self.sheet.as_mut().ok_or_else(no_sheet)?;
        if s.pictures.len() + s.charts.len() >= MAX_DRAWINGS_PER_SHEET {
            return Err(invalid(format!(
                "A sheet holds at most {MAX_DRAWINGS_PER_SHEET} pictures and charts"
            )));
        }
        s.charts.push(c);
        Ok(())
    }

    /// Add a data-validation rule to the sheet.
    pub fn add_validation(&mut self, v: Validation) -> Result<()> {
        self.check()?;
        extras::check_validation(&v)?;
        let s = self.sheet.as_mut().ok_or_else(no_sheet)?;
        if s.validations.len() >= 65_000 {
            return Err(invalid("Too many validation rules on a sheet"));
        }
        s.validations.push(v);
        Ok(())
    }

    /// Add a conditional format to a range (0-based first row, first column, last row, last column).
    pub fn add_conditional_format(&mut self, range: Range, rule: CondRule) -> Result<()> {
        self.check()?;
        let c = extras::CondFormat { range, rule };
        extras::check_cond(&c)?;
        let s = self.sheet.as_mut().ok_or_else(no_sheet)?;
        s.conds.push(c);
        Ok(())
    }

    /// Add a table. See [`Table`] about its header cells.
    pub fn add_table(&mut self, t: Table) -> Result<()> {
        self.check()?;
        extras::check_name(&t.name, "Table")?;
        t.range.check()?;
        let width = (t.range.last_col - t.range.first_col + 1) as usize;
        if t.range.last_row <= t.range.first_row {
            return Err(invalid(
                "A table needs a header row and at least one row of data",
            ));
        }
        if t.columns.len() != width {
            return Err(invalid(format!(
                "Table \"{}\" has {} column names for {width} columns",
                t.name,
                t.columns.len()
            )));
        }
        let mut seen: Vec<String> = Vec::new();
        for c in &t.columns {
            let l = fold(c);
            if c.is_empty()
                || c.chars().any(char::is_control)
                || c.encode_utf16().count() > 255
                || seen.contains(&l)
            {
                return Err(invalid(format!(
                    "Table \"{}\": column names must be 1 to 255 characters and unique",
                    t.name
                )));
            }
            seen.push(l);
        }
        let lower = fold(&t.name);
        if self.table_names.contains(&lower) || self.defined.iter().any(|d| fold(&d.0) == lower) {
            return Err(invalid(format!("The name \"{}\" is already used", t.name)));
        }
        let s = self.sheet.as_mut().ok_or_else(no_sheet)?;
        if t.range.first_row < s.floor {
            return Err(invalid(format!(
                "Table \"{}\": add a table before writing its header row (row {} has already started)",
                t.name,
                t.range.first_row + 1
            )));
        }
        for o in &s.tables {
            if t.range.intersects(&o.range) {
                return Err(invalid("Tables overlap"));
            }
        }
        if let Some(m) = s.merges.iter().find(|m| m.intersects(&t.range)) {
            return Err(invalid(format!(
                "Table \"{}\" overlaps the merged range {m}; Excel refuses such a file",
                t.name
            )));
        }
        if let Some(f) = self.sheets.last().and_then(|m| m.autofilter) {
            if f.intersects(&t.range) {
                return Err(invalid(format!(
                    "Table \"{}\" overlaps the sheet filter {f}; Excel refuses such a file",
                    t.name
                )));
            }
        }
        let s = self.sheet.as_mut().ok_or_else(no_sheet)?;
        s.headers.push(vec![false; t.columns.len()]);
        s.tables.push(t);
        self.table_names.push(lower);
        Ok(())
    }

    /// Define a workbook-level name for a reference or formula, such as `TaxRate` for `Notes!$B$1`
    /// (without a leading `=`).
    pub fn define_name(&mut self, name: &str, refers_to: &str) -> Result<()> {
        self.check()?;
        extras::check_name(name, "Defined")?;
        let r = refers_to.strip_prefix('=').unwrap_or(refers_to);
        if r.is_empty() || r.chars().any(|c| c.is_control() && c != '\n') {
            return Err(invalid("A defined name needs something to refer to"));
        }
        let lower = fold(name);
        if self.defined.iter().any(|d| fold(&d.0) == lower) || self.table_names.contains(&lower) {
            return Err(invalid(format!("The name \"{name}\" is already used")));
        }
        self.defined.push((name.to_string(), r.to_string()));
        Ok(())
    }

    /// Settings for `row`, which must not have started and must come after every row written so far.
    pub fn set_row(&mut self, row: u32, opts: RowOptions) -> Result<()> {
        self.check()?;
        if row >= MAX_ROWS {
            return Err(row_limit());
        }
        if !self.styles.contains(opts.style) {
            return Err(invalid("Unknown style"));
        }
        if let Some(h) = opts.height {
            if !(0.0..=409.5).contains(&h) {
                return Err(invalid("A row height must be 0 to 409.5 points"));
            }
        }
        if opts.outline_level > 7 {
            return Err(invalid("Outline levels are 0 to 7"));
        }
        let s = self.sheet.as_mut().ok_or_else(no_sheet)?;
        if s.row == Some(row) {
            return Err(invalid(format!(
                "Row {} has already started; set its options before its first cell",
                row + 1
            )));
        }
        if row < s.floor {
            return Err(order_err(row));
        }
        match s.pending {
            Some((r, _)) if r == row => {}
            Some((r, o)) => {
                // The earlier pending row has no cells: write it as an empty row.
                self.flush_pending(r, o)?;
            }
            None => {}
        }
        let s = self.sheet.as_mut().ok_or_else(no_sheet)?;
        if row < s.floor {
            return Err(order_err(row));
        }
        s.pending = Some((row, opts));
        Ok(())
    }

    /// Leave `n` rows empty before the next row of [`write_cells`](Self::write_cells).
    pub fn skip_rows(&mut self, n: u32) -> Result<()> {
        self.check()?;
        let s = self.sheet.as_mut().ok_or_else(no_sheet)?;
        s.cursor = s.cursor.max(s.floor).saturating_add(n);
        if s.cursor > MAX_ROWS {
            return Err(row_limit());
        }
        Ok(())
    }

    /// Write one row of cells, in the next row, from column A, with no formatting. An empty cell leaves a
    /// gap. No cells leaves the row empty.
    ///
    /// If a cell is refused (a number that is not a number, text over the limit, a table header cell that
    /// does not match), the writer stays usable. Cells of the row before the refused one stay written, and
    /// the next call goes on with the next row; when the very first cell is refused nothing was written
    /// and the same row is tried again.
    pub fn write_cells<'a, I>(&mut self, cells: I) -> Result<()>
    where
        I: IntoIterator<Item = Cell<'a>>,
    {
        self.styled_row(cells.into_iter().map(|c| (c, StyleId::DEFAULT)))
    }

    /// Like [`write_cells`](Self::write_cells), each cell with a style.
    pub fn write_styled_cells<'a, I>(&mut self, cells: I) -> Result<()>
    where
        I: IntoIterator<Item = (Cell<'a>, StyleId)>,
    {
        self.styled_row(cells)
    }

    fn styled_row<'a, I>(&mut self, cells: I) -> Result<()>
    where
        I: IntoIterator<Item = (Cell<'a>, StyleId)>,
    {
        self.check()?;
        let s = self.sheet.as_ref().ok_or_else(no_sheet)?;
        let row = s.cursor.max(s.floor);
        if row >= MAX_ROWS {
            return Err(row_limit());
        }
        for (col, (cell, style)) in cells.into_iter().enumerate() {
            let col = u32::try_from(col).unwrap_or(u32::MAX);
            self.put_cell(row, col, &cell, style)?;
        }
        if let Some(s) = self.sheet.as_mut() {
            s.cursor = row + 1;
        }
        // Make sure options set for this row are written even when it has no cells.
        let pending = self.sheet.as_ref().and_then(|s| s.pending);
        if let Some((r, o)) = pending {
            if r == row {
                self.flush_pending(r, o)?;
            }
        }
        self.maybe_flush()
    }

    /// Write one cell at `row` and `col` (0-based). Rows must not go backwards and, within a row, columns
    /// must increase.
    pub fn write_cell(&mut self, row: u32, col: u32, cell: Cell<'_>, style: StyleId) -> Result<()> {
        self.check()?;
        self.put_cell(row, col, &cell, style)?;
        if let Some(s) = self.sheet.as_mut() {
            s.cursor = s.cursor.max(row + 1);
        }
        self.maybe_flush()
    }

    fn flush_pending(&mut self, row: u32, o: RowOptions) -> Result<()> {
        self.close_row();
        let s = self.sheet.as_mut().ok_or_else(no_sheet)?;
        if row < s.floor {
            return Err(order_err(row));
        }
        s.pending = None;
        s.floor = row + 1;
        self.row_start(row, &o, true);
        Ok(())
    }

    fn close_row(&mut self) {
        if let Some(s) = self.sheet.as_mut() {
            if s.row.take().is_some() {
                self.buf.extend_from_slice(b"</row>");
            }
            s.last_col = None;
        }
    }

    fn row_start(&mut self, row: u32, o: &RowOptions, empty: bool) {
        let b = &mut self.buf;
        b.extend_from_slice(b"<row r=\"");
        num(b, u64::from(row) + 1);
        b.push(b'"');
        if o.style != StyleId::DEFAULT {
            b.extend_from_slice(b" s=\"");
            num(b, u64::from(o.style.index()));
            b.extend_from_slice(b"\" customFormat=\"1\"");
        }
        if let Some(h) = o.height {
            b.extend_from_slice(b" ht=\"");
            crate::write::num::push_f64(b, h);
            b.extend_from_slice(b"\" customHeight=\"1\"");
        }
        if o.hidden {
            b.extend_from_slice(b" hidden=\"1\"");
        }
        if o.outline_level > 0 {
            b.extend_from_slice(b" outlineLevel=\"");
            num(b, u64::from(o.outline_level));
            b.push(b'"');
        }
        if o.collapsed {
            b.extend_from_slice(b" collapsed=\"1\"");
        }
        b.extend_from_slice(if empty { b"/>" } else { b">" });
    }

    /// The style a date cell gets: the cell's own, with a date format added when it has none.
    fn date_style(&mut self, style: StyleId, with_time: bool) -> Result<StyleId> {
        if style == StyleId::DEFAULT {
            let slot = usize::from(with_time);
            if let Some(Some(id)) = self.date_style.get(slot) {
                return Ok(*id);
            }
            let code = if with_time {
                "yyyy\\-mm\\-dd\\ hh:mm:ss"
            } else {
                "yyyy\\-mm\\-dd"
            };
            let id = self.styles.with_format(StyleId::DEFAULT, code)?;
            if let Some(s) = self.date_style.get_mut(slot) {
                *s = Some(id);
            }
            return Ok(id);
        }
        if self.styles.has_num_format(style) {
            return Ok(style);
        }
        self.styles.with_format(
            style,
            if with_time {
                "yyyy\\-mm\\-dd\\ hh:mm:ss"
            } else {
                "yyyy\\-mm\\-dd"
            },
        )
    }

    /// A cell in the header row of a table must be the text of its column name: Excel refuses the file
    /// otherwise.
    fn table_header(&mut self, row: u32, col: u32, cell: &Cell<'_>) -> Result<()> {
        let Some(s) = self.sheet.as_mut() else {
            return Ok(());
        };
        for (t, seen) in s.tables.iter().zip(s.headers.iter_mut()) {
            let r = t.range;
            if r.first_row == row && col >= r.first_col && col <= r.last_col {
                let i = (col - r.first_col) as usize;
                let want = t.columns.get(i).map(String::as_str).unwrap_or_default();
                match cell {
                    Cell::Text(x) if *x == want => {
                        if let Some(f) = seen.get_mut(i) {
                            *f = true;
                        }
                    }
                    _ => {
                        return Err(invalid(format!(
                            "Cell {} is in the header row of table \"{}\": it must be the text \"{want}\" (a table's header cells are text equal to its column names)",
                            cell_ref_string(row, col, false),
                            t.name
                        )))
                    }
                }
            }
        }
        Ok(())
    }

    fn put_cell(&mut self, row: u32, col: u32, cell: &Cell<'_>, style: StyleId) -> Result<()> {
        if row >= MAX_ROWS {
            return Err(row_limit());
        }
        if col >= MAX_COLUMNS {
            return Err(invalid(format!(
                "Column {} is past the last column of a sheet (XFD)",
                col + 1
            )));
        }
        let s = self.sheet.as_ref().ok_or_else(no_sheet)?;
        if row < s.floor && s.row != Some(row) {
            return Err(order_err(row));
        }
        if s.row == Some(row) && s.last_col.is_some_and(|l| col <= l) {
            return Err(invalid(format!(
                "Cell {} is not after the cell before it in the row; write the cells of a row in column order",
                cell_ref_string(row, col, false)
            )));
        }
        if !self.styles.contains(style) {
            return Err(invalid("Unknown style"));
        }
        self.table_header(row, col, cell)?;
        // Everything that can fail comes before the first byte.
        enum Val {
            None,
            Str(u32),
            Num,
            Int(i64),
            Float(f64),
            Bool(bool),
            Text(bool),
            Formula,
        }
        let date1904 = self.opts.date1904;
        let mut style = style;
        let mut cached_kind = 0u8; // 0 none, 1 number, 2 text, 3 bool, 4 error
        let mut cached_bool = false;
        let val = match cell {
            Cell::Empty => {
                if style == StyleId::DEFAULT {
                    return Ok(());
                }
                Val::None
            }
            Cell::Text(t) => {
                check_text(t).map_err(|n| text_err(row, col, n))?;
                if self.opts.strings == StringMode::Shared {
                    Val::Str(self.intern(t))
                } else {
                    Val::Text(needs_preserve(t))
                }
            }
            Cell::Number(n) => {
                self.scratch.clear();
                if !crate::write::num::push_number_text(&mut self.scratch, n) {
                    return Err(invalid(format!("Not a number: \"{}\"", clip(n))));
                }
                Val::Num
            }
            Cell::Int(n) => Val::Int(*n),
            Cell::Float(f) => {
                if !f.is_finite() {
                    return Err(invalid("A number must be finite"));
                }
                Val::Float(*f)
            }
            Cell::Bool(b) => Val::Bool(*b),
            Cell::DateTime(d) => {
                let serial = d.to_serial(date1904)?;
                style = self.date_style(style, !d.is_date_only())?;
                Val::Float(serial)
            }
            Cell::Formula { formula, cached } => {
                let f = formula.strip_prefix('=').unwrap_or(formula);
                if f.is_empty() {
                    return Err(invalid(format!(
                        "Cell {}: the formula is empty",
                        cell_ref_string(row, col, false)
                    )));
                }
                if f.encode_utf16().count() > MAX_FORMULA_CHARS {
                    return Err(invalid("A formula is longer than 8,192 characters"));
                }
                if f.chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
                {
                    return Err(invalid("A formula has a control character"));
                }
                if let Some(why) = formula::unbalanced(f) {
                    return Err(invalid(format!(
                        "Cell {}: the formula is not well formed: {why}",
                        cell_ref_string(row, col, false)
                    )));
                }
                let f = f.to_string();
                self.fscratch.clear();
                formula::write(&f, self.opts.future_functions, &mut self.fscratch);
                self.scratch.clear();
                match cached {
                    Cached::None => {
                        self.needs_calc = true;
                    }
                    Cached::Number(n) => {
                        if !crate::write::num::push_number_text(&mut self.scratch, n) {
                            return Err(invalid(format!("Not a number: \"{}\"", clip(n))));
                        }
                        cached_kind = 1;
                    }
                    Cached::Int(n) => {
                        crate::write::num::push_i64(&mut self.scratch, *n);
                        cached_kind = 1;
                    }
                    Cached::Float(x) => {
                        if !x.is_finite() {
                            return Err(invalid("A number must be finite"));
                        }
                        crate::write::num::push_f64(&mut self.scratch, *x);
                        cached_kind = 1;
                    }
                    Cached::Text(t) => {
                        check_text(t).map_err(|n| text_err(row, col, n))?;
                        cached_kind = 2;
                    }
                    Cached::Bool(b) => {
                        cached_kind = 3;
                        cached_bool = *b;
                    }
                    Cached::Error(e) => {
                        if !ERRORS.contains(e) {
                            return Err(invalid(format!(
                                "\"{}\" is not an Excel error value (#NULL!, #DIV/0!, #VALUE!, #REF!, #NAME?, #NUM!, #N/A)",
                                clip(e)
                            )));
                        }
                        cached_kind = 4;
                    }
                    #[allow(unreachable_patterns)]
                    _ => {}
                }
                Val::Formula
            }
        };
        // Row.
        self.begin_row(row)?;
        if let Some(s) = self.sheet.as_mut() {
            s.last_col = Some(col);
        }
        let b = &mut self.buf;
        b.extend_from_slice(b"<c r=\"");
        col_letters(b, col);
        num(b, u64::from(row) + 1);
        b.push(b'"');
        if style != StyleId::DEFAULT {
            b.extend_from_slice(b" s=\"");
            num(b, u64::from(style.index()));
            b.push(b'"');
        }
        match val {
            Val::None => b.extend_from_slice(b"/>"),
            Val::Str(i) => {
                b.extend_from_slice(b" t=\"s\"><v>");
                num(b, u64::from(i));
                b.extend_from_slice(b"</v></c>");
            }
            Val::Text(preserve) => {
                b.extend_from_slice(b" t=\"inlineStr\"><is><t");
                if preserve {
                    b.extend_from_slice(b" xml:space=\"preserve\"");
                }
                b.push(b'>');
                if let Cell::Text(t) = cell {
                    xstring(b, t);
                }
                b.extend_from_slice(b"</t></is></c>");
            }
            Val::Num => {
                b.extend_from_slice(b"><v>");
                b.extend_from_slice(&self.scratch);
                b.extend_from_slice(b"</v></c>");
            }
            Val::Int(n) => {
                b.extend_from_slice(b"><v>");
                crate::write::num::push_i64(b, n);
                b.extend_from_slice(b"</v></c>");
            }
            Val::Float(f) => {
                b.extend_from_slice(b"><v>");
                crate::write::num::push_f64(b, f);
                b.extend_from_slice(b"</v></c>");
            }
            Val::Bool(v) => {
                b.extend_from_slice(if v {
                    b" t=\"b\"><v>1</v></c>"
                } else {
                    b" t=\"b\"><v>0</v></c>"
                });
            }
            Val::Formula => {
                if let Cell::Formula { formula, cached } = cell {
                    match cached_kind {
                        2 => b.extend_from_slice(b" t=\"str\""),
                        3 => b.extend_from_slice(b" t=\"b\""),
                        4 => b.extend_from_slice(b" t=\"e\""),
                        _ => {}
                    }
                    let _ = formula;
                    b.extend_from_slice(b"><f>");
                    b.extend_from_slice(&self.fscratch);
                    b.extend_from_slice(b"</f>");
                    match (cached_kind, cached) {
                        (1, _) => {
                            b.extend_from_slice(b"<v>");
                            b.extend_from_slice(&self.scratch);
                            b.extend_from_slice(b"</v>");
                        }
                        (2, Cached::Text(t)) => {
                            b.extend_from_slice(b"<v>");
                            xstring(b, t);
                            b.extend_from_slice(b"</v>");
                        }
                        (4, Cached::Error(e)) => {
                            b.extend_from_slice(b"<v>");
                            plain(b, e);
                            b.extend_from_slice(b"</v>");
                        }
                        (3, _) => {
                            b.extend_from_slice(if cached_bool {
                                b"<v>1</v>"
                            } else {
                                b"<v>0</v>"
                            });
                        }
                        _ => {}
                    }
                    b.extend_from_slice(b"</c>");
                }
            }
        }
        Ok(())
    }

    /// Open the element of `row`, closing the one before it.
    fn begin_row(&mut self, row: u32) -> Result<()> {
        let Some(s) = self.sheet.as_mut() else {
            return Err(no_sheet());
        };
        if s.row == Some(row) {
            return Ok(());
        }
        // A pending row before this one has no cells.
        let mut opts = RowOptions::default();
        let mut pend = s.pending;
        if let Some((r, o)) = pend {
            if r < row {
                self.flush_pending(r, o)?;
                pend = None;
            } else if r == row {
                opts = o;
                pend = None;
            }
        }
        self.close_row();
        let Some(s) = self.sheet.as_mut() else {
            return Err(no_sheet());
        };
        if row < s.floor {
            return Err(order_err(row));
        }
        if pend.is_none() {
            s.pending = None;
        }
        s.floor = row + 1;
        s.row = Some(row);
        self.row_start(row, &opts, false);
        Ok(())
    }

    fn intern(&mut self, t: &str) -> u32 {
        self.shared_refs += 1;
        if let Some(&i) = self.shared.get(t) {
            return i;
        }
        let i = self.shared.len() as u32;
        self.shared.insert(t.into(), i);
        let x = &mut self.shared_xml;
        x.extend_from_slice(if needs_preserve(t) {
            b"<si><t xml:space=\"preserve\">"
        } else {
            b"<si><t>"
        });
        xstring(x, t);
        x.extend_from_slice(b"</t></si>");
        i
    }

    fn maybe_flush(&mut self) -> Result<()> {
        if self.buf.len() >= FLUSH_AT {
            self.flush_buf()?;
        }
        Ok(())
    }

    fn flush_buf(&mut self) -> Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let Some(z) = self.zip.as_mut() else {
            return Ok(());
        };
        let r = z.write_all(&self.buf);
        self.buf.clear();
        r.map_err(|e| {
            self.poisoned = true;
            io_err(&e)
        })
    }

    fn start_part(&mut self, name: &str, large: bool) -> Result<()> {
        self.flush_buf()?;
        let level = i64::from(self.opts.compression);
        let mut o = SimpleFileOptions::default().large_file(large && self.opts.large_file);
        o = if level == 0 {
            o.compression_method(CompressionMethod::Stored)
        } else {
            o.compression_method(CompressionMethod::Deflated)
                .compression_level(Some(level))
        };
        let Some(z) = self.zip.as_mut() else {
            return Err(finished());
        };
        z.start_file(name, o).map_err(|e| {
            self.poisoned = true;
            zip_err(e)
        })
    }

    /// Write a small part.
    fn part(&mut self, name: &str, build: impl FnOnce(&Self, &mut Vec<u8>)) -> Result<()> {
        self.start_part(name, false)?;
        let mut v = std::mem::take(&mut self.buf);
        build(self, &mut v);
        self.buf = v;
        self.flush_buf()
    }

    /// Finish the open sheet.
    fn end_sheet(&mut self) -> Result<()> {
        if self.sheet.is_none() {
            return Ok(());
        }
        // Options of a last row that got no cells.
        let pending = self.sheet.as_ref().and_then(|s| s.pending);
        if let Some((r, o)) = pending {
            self.flush_pending(r, o)?;
        }
        self.close_row();
        let Some(open) = self.sheet.take() else {
            return Ok(());
        };
        for (t, seen) in open.tables.iter().zip(&open.headers) {
            if let Some(i) = seen.iter().position(|x| !x) {
                self.poisoned = true;
                return Err(invalid(format!(
                    "Table \"{}\": the header cell for column \"{}\" ({}) was not written; write the column names as text in the first row of the table",
                    t.name,
                    t.columns.get(i).map(String::as_str).unwrap_or_default(),
                    cell_ref_string(t.range.first_row, t.range.first_col + i as u32, false)
                )));
            }
        }
        let meta = self.sheets.last().map(|m| m.autofilter);
        let n = self.sheets.len();
        let b = &mut self.buf;
        b.extend_from_slice(b"</sheetData>");
        if let Some(Some(r)) = meta {
            b.extend_from_slice(b"<autoFilter ref=\"");
            r.write(b);
            b.extend_from_slice(b"\"/>");
        }
        if !open.merges.is_empty() {
            let mut m = open.merges;
            m.sort_unstable();
            if let Some((a, b2)) = overlap(&m) {
                self.poisoned = true;
                return Err(invalid(format!("Merged ranges overlap: {} and {}", a, b2)));
            }
            let b = &mut self.buf;
            b.extend_from_slice(b"<mergeCells count=\"");
            num(b, m.len() as u64);
            b.extend_from_slice(b"\">");
            for r in m {
                b.extend_from_slice(b"<mergeCell ref=\"");
                r.write(b);
                b.extend_from_slice(b"\"/>");
            }
            b.extend_from_slice(b"</mergeCells>");
        }
        // Conditional formats.
        let conds: Vec<(extras::CondFormat, Option<u32>)> = open
            .conds
            .into_iter()
            .map(|c| {
                let dxf = match &c.rule {
                    CondRule::Cell { highlight, .. } => Some(self.styles.add_dxf(highlight)),
                    _ => None,
                };
                (c, dxf)
            })
            .collect();
        extras::cond_xml(&conds, &mut self.buf);
        if !open.validations.is_empty() {
            extras::validations_xml(&open.validations, &mut self.buf);
        }
        // Relationships of the sheet: (type, target, external).
        let mut rels: Vec<(&'static str, String, bool)> = Vec::new();
        let mut links = open.links;
        links.sort_by_key(|l| (l.0, l.1));
        if !links.is_empty() {
            self.buf.extend_from_slice(b"<hyperlinks>");
            for (r, c, t) in &links {
                let b = &mut self.buf;
                b.extend_from_slice(b"<hyperlink ref=\"");
                cell_ref(b, *r, *c);
                match t {
                    LinkTarget::Url(u) => {
                        rels.push(("hyperlink", encode_url(u), true));
                        b.extend_from_slice(b"\" r:id=\"rId");
                        num(b, rels.len() as u64);
                        b.extend_from_slice(b"\"/>");
                    }
                    LinkTarget::Cell { sheet, cell } => {
                        b.extend_from_slice(b"\" location=\"'");
                        attr(b, &sheet.replace('\'', "''"));
                        b.extend_from_slice(b"'!");
                        attr(b, cell);
                        b.extend_from_slice(b"\" display=\"");
                        attr(b, &format!("{sheet}!{cell}"));
                        b.extend_from_slice(b"\"/>");
                    }
                }
            }
            self.buf.extend_from_slice(b"</hyperlinks>");
        }
        let p = open.print.as_ref();
        let m = p.and_then(|p| p.margins).unwrap_or([0.7, 0.7, 0.75, 0.75]);
        {
            let b = &mut self.buf;
            b.extend_from_slice(b"<pageMargins");
            for (k, v) in ["left", "right", "top", "bottom"].iter().zip(m) {
                b.extend_from_slice(format!(" {k}=\"").as_bytes());
                crate::write::num::push_f64(b, v);
                b.push(b'"');
            }
            b.extend_from_slice(b" header=\"0.3\" footer=\"0.3\"/>");
        }
        if let Some(p) = p {
            let b = &mut self.buf;
            if p.paper.is_some() || p.orientation == Orientation::Landscape || p.fit_width {
                b.extend_from_slice(b"<pageSetup");
                if let Some(ps) = p.paper {
                    b.extend_from_slice(b" paperSize=\"");
                    num(b, u64::from(ps));
                    b.push(b'"');
                }
                if p.fit_width {
                    b.extend_from_slice(b" fitToHeight=\"0\"");
                }
                if p.orientation == Orientation::Landscape {
                    b.extend_from_slice(b" orientation=\"landscape\"");
                }
                b.extend_from_slice(b"/>");
            }
            if p.header.is_some() || p.footer.is_some() {
                b.extend_from_slice(b"<headerFooter>");
                if let Some(h) = &p.header {
                    b.extend_from_slice(b"<oddHeader>");
                    plain(b, h);
                    b.extend_from_slice(b"</oddHeader>");
                }
                if let Some(f) = &p.footer {
                    b.extend_from_slice(b"<oddFooter>");
                    plain(b, f);
                    b.extend_from_slice(b"</oddFooter>");
                }
                b.extend_from_slice(b"</headerFooter>");
            }
            for (tag, list, max) in [
                ("rowBreaks", &p.row_breaks, 16383u32),
                ("colBreaks", &p.col_breaks, 1_048_575u32),
            ] {
                if list.is_empty() {
                    continue;
                }
                let mut l = list.clone();
                l.sort_unstable();
                l.dedup();
                // 0-based index of the row (column) before the break; the file counts from 1.
                for x in &mut l {
                    *x += 1;
                }
                b.extend_from_slice(
                    format!("<{tag} count=\"{0}\" manualBreakCount=\"{0}\">", l.len()).as_bytes(),
                );
                for id in l {
                    b.extend_from_slice(
                        format!("<brk id=\"{id}\" max=\"{max}\" man=\"1\"/>").as_bytes(),
                    );
                }
                b.extend_from_slice(format!("</{tag}>").as_bytes());
            }
        }
        let mut drawing_files: Option<(u32, Vec<Picture>, Vec<Chart>)> = None;
        if !open.pictures.is_empty() || !open.charts.is_empty() {
            self.drawing_parts += 1;
            rels.push((
                "drawing",
                format!("../drawings/drawing{}.xml", self.drawing_parts),
                false,
            ));
            self.buf
                .extend_from_slice(format!("<drawing r:id=\"rId{}\"/>", rels.len()).as_bytes());
            drawing_files = Some((self.drawing_parts, open.pictures, open.charts));
        }
        let mut comments = open.comments;
        comments.sort_by_key(|c| (c.0, c.1));
        let comment_no = if comments.is_empty() {
            None
        } else {
            self.comment_parts += 1;
            self.vml = true;
            Some(self.comment_parts)
        };
        if let Some(k) = comment_no {
            rels.push((
                "vmlDrawing",
                format!("../drawings/vmlDrawing{k}.vml"),
                false,
            ));
            let id = rels.len();
            rels.push(("comments", format!("../comments{k}.xml"), false));
            self.buf
                .extend_from_slice(format!("<legacyDrawing r:id=\"rId{id}\"/>").as_bytes());
        }
        let mut table_files = Vec::new();
        if !open.tables.is_empty() {
            self.buf.extend_from_slice(
                format!("<tableParts count=\"{}\">", open.tables.len()).as_bytes(),
            );
            for t in open.tables {
                self.tables += 1;
                rels.push((
                    "table",
                    format!("../tables/table{}.xml", self.tables),
                    false,
                ));
                self.buf.extend_from_slice(
                    format!("<tablePart r:id=\"rId{}\"/>", rels.len()).as_bytes(),
                );
                table_files.push((self.tables, t));
            }
            self.buf.extend_from_slice(b"</tableParts>");
        }
        self.buf.extend_from_slice(b"</worksheet>");
        self.flush_buf()?;
        if rels.is_empty() {
            return Ok(());
        }
        self.part(&format!("xl/worksheets/_rels/sheet{n}.xml.rels"), |_, v| {
            v.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
            for (i, (ty, target, ext)) in rels.iter().enumerate() {
                v.extend_from_slice(format!("<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/{ty}\" Target=\"", i + 1).as_bytes());
                attr(v, target);
                v.push(b'"');
                if *ext {
                    v.extend_from_slice(b" TargetMode=\"External\"");
                }
                v.extend_from_slice(b"/>");
            }
            v.extend_from_slice(b"</Relationships>");
        })?;
        if let Some((d, pictures, charts)) = drawing_files {
            let name = self
                .sheets
                .get(n - 1)
                .map(|m| m.name.clone())
                .unwrap_or_default();
            self.write_drawing(d, &name, &pictures, &charts)?;
        }
        if let Some(k) = comment_no {
            let author = self
                .opts
                .comment_author
                .clone()
                .or_else(|| self.opts.properties.author.clone())
                .unwrap_or_else(|| "Author".into());
            let first_block = self.vml_blocks + 1;
            let blocks = (comments.len() as u32).div_ceil(VML_SHAPES_PER_BLOCK);
            self.vml_blocks += blocks;
            self.part(&format!("xl/comments{k}.xml"), |_, v| {
                extras::comments_xml(&author, &comments, v)
            })?;
            self.part(&format!("xl/drawings/vmlDrawing{k}.vml"), |_, v| {
                extras::vml_xml(first_block, blocks, &comments, v)
            })?;
            self.overrides.push((
                format!("/xl/comments{k}.xml"),
                "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml",
            ));
        }
        for (id, t) in table_files {
            self.part(&format!("xl/tables/table{id}.xml"), |_, v| {
                extras::table_xml(&t, id, v)
            })?;
            self.overrides.push((
                format!("/xl/tables/table{id}.xml"),
                "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml",
            ));
        }
        Ok(())
    }

    /// The drawing part of a sheet, its relationships, its pictures and its charts.
    fn write_drawing(
        &mut self,
        d: u32,
        sheet: &str,
        pictures: &[Picture],
        charts: &[Chart],
    ) -> Result<()> {
        // (type, target) of the drawing's relationships, in order.
        let mut rels: Vec<(&'static str, String)> = Vec::new();
        let mut items = Vec::new();
        // Pictures that are the very same bytes share one media part.
        let mut media: Vec<(*const u8, usize, String)> = Vec::new();
        let mut new_media: Vec<(String, &Picture)> = Vec::new();
        for p in pictures {
            let key = (p.image.bytes().as_ptr(), p.image.bytes().len());
            let target = match media.iter().find(|m| (m.0, m.1) == key) {
                Some(m) => m.2.clone(),
                None => {
                    self.media_parts += 1;
                    let ext = p.image.format().ext();
                    let name = format!("image{}.{ext}", self.media_parts);
                    media.push((key.0, key.1, name.clone()));
                    new_media.push((name.clone(), p));
                    name
                }
            };
            rels.push(("image", format!("../media/{target}")));
            items.push(drawing::Item::Picture(p, rels.len() as u32));
        }
        let mut chart_files = Vec::new();
        for c in charts {
            self.chart_parts += 1;
            rels.push(("chart", format!("../charts/chart{}.xml", self.chart_parts)));
            items.push(drawing::Item::Chart(c, rels.len() as u32));
            chart_files.push((self.chart_parts, c));
        }
        self.part(&format!("xl/drawings/drawing{d}.xml"), |_, v| {
            drawing::drawing_xml(&items, v)
        })?;
        self.part(&format!("xl/drawings/_rels/drawing{d}.xml.rels"), |_, v| {
            v.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
            for (i, (ty, target)) in rels.iter().enumerate() {
                v.extend_from_slice(format!("<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/{ty}\" Target=\"", i + 1).as_bytes());
                attr(v, target);
                v.extend_from_slice(b"\"/>");
            }
            v.extend_from_slice(b"</Relationships>");
        })?;
        self.overrides.push((
            format!("/xl/drawings/drawing{d}.xml"),
            "application/vnd.openxmlformats-officedocument.drawing+xml",
        ));
        for (name, p) in new_media {
            self.start_part(&format!("xl/media/{name}"), false)?;
            self.flush_buf()?;
            if let Some(z) = self.zip.as_mut() {
                z.write_all(p.image.bytes()).map_err(|e| io_err(&e))?;
            }
            self.overrides
                .push((format!("/xl/media/{name}"), p.image.format().content_type()));
        }
        for (k, c) in chart_files {
            self.part(&format!("xl/charts/chart{k}.xml"), |_, v| {
                drawing::chart_xml(c, sheet, v)
            })?;
            self.overrides.push((
                format!("/xl/charts/chart{k}.xml"),
                "application/vnd.openxmlformats-officedocument.drawingml.chart+xml",
            ));
        }
        Ok(())
    }

    /// Finish the last sheet, write the workbook's parts and give back the underlying writer.
    ///
    /// Fails with [`Error::Invalid`] when there is no sheet, or none of them is visible.
    pub fn finish(mut self) -> Result<W> {
        self.check()?;
        if self.sheets.is_empty() {
            return Err(invalid("A workbook needs at least one sheet"));
        }
        if self.active.is_none() {
            return Err(invalid("A workbook needs at least one visible sheet"));
        }
        self.end_sheet()?;
        for r in &self.chart_sheets {
            if !self.names.contains(&fold(r)) {
                return Err(invalid(format!(
                    "A chart reads from the sheet \"{r}\", which is not a sheet of this workbook"
                )));
            }
        }
        let n = self.sheets.len();
        if self.opts.strings == StringMode::Shared {
            self.start_part("xl/sharedStrings.xml", true)?;
            let mut v = std::mem::take(&mut self.buf);
            v.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<sst xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" count=\"");
            num(&mut v, self.shared_refs);
            v.extend_from_slice(b"\" uniqueCount=\"");
            num(&mut v, self.shared.len() as u64);
            v.extend_from_slice(b"\">");
            self.buf = v;
            self.flush_buf()?;
            let x = std::mem::take(&mut self.shared_xml);
            if let Some(z) = self.zip.as_mut() {
                z.write_all(&x).map_err(|e| io_err(&e))?;
            }
            self.buf.extend_from_slice(b"</sst>");
            self.flush_buf()?;
        }
        self.part("xl/styles.xml", |s, v| s.styles.write_xml(v))?;
        self.part("xl/workbook.xml", |s, v| s.workbook_xml(v))?;
        let shared = self.opts.strings == StringMode::Shared;
        self.part("xl/_rels/workbook.xml.rels", |_, v| {
            v.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
            for i in 1..=n {
                v.extend_from_slice(b"<Relationship Id=\"rId");
                num(v, i as u64);
                v.extend_from_slice(b"\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet");
                num(v, i as u64);
                v.extend_from_slice(b".xml\"/>");
            }
            v.extend_from_slice(b"<Relationship Id=\"rId");
            num(v, n as u64 + 1);
            v.extend_from_slice(b"\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>");
            if shared {
                v.extend_from_slice(b"<Relationship Id=\"rId");
                num(v, n as u64 + 2);
                v.extend_from_slice(b"\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings\" Target=\"sharedStrings.xml\"/>");
            }
            v.extend_from_slice(b"</Relationships>");
        })?;
        self.part("docProps/core.xml", |s, v| s.core_xml(v))?;
        self.part("docProps/app.xml", |s, v| s.app_xml(v))?;
        self.part("_rels/.rels", |_, v| {
            v.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/><Relationship Id=\"rId3\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties\" Target=\"docProps/app.xml\"/></Relationships>");
        })?;
        // Last, because it lists the sheets, which are only known now.
        self.part("[Content_Types].xml", |s, v| {
            v.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/>");
            if s.vml {
                v.extend_from_slice(b"<Default Extension=\"vml\" ContentType=\"application/vnd.openxmlformats-officedocument.vmlDrawing\"/>")
            }
            v.extend_from_slice(b"<Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>");
            for i in 1..=s.sheets.len() {
                v.extend_from_slice(b"<Override PartName=\"/xl/worksheets/sheet");
                num(v, i as u64);
                v.extend_from_slice(b".xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>");
            }
            v.extend_from_slice(b"<Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>");
            if shared {
                v.extend_from_slice(b"<Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml\"/>");
            }
            for (p, t) in &s.overrides {
                v.extend_from_slice(format!("<Override PartName=\"{p}\" ContentType=\"{t}\"/>").as_bytes());
            }
            v.extend_from_slice(b"<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/><Override PartName=\"/docProps/app.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.extended-properties+xml\"/></Types>");
        })?;
        let z = self.zip.take().ok_or_else(finished)?;
        let sw = z.finish().map_err(zip_err)?;
        let mut gate = sw.into_inner();
        gate.inner.flush().map_err(|e| io_err(&e))?;
        // Nothing left to discard on drop.
        self.closed.store(true, Ordering::Relaxed);
        Ok(gate.inner)
    }

    /// Drop the workbook without finishing it. What was already handed to the underlying writer stays
    /// there, incomplete; the writer is not flushed and nothing more is written to it.
    pub fn abandon(mut self) {
        self.closed.store(true, Ordering::Relaxed);
        self.buf.clear();
        self.zip = None;
    }

    fn workbook_xml(&self, v: &mut Vec<u8>) {
        v.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><workbookPr");
        if self.opts.date1904 {
            v.extend_from_slice(b" date1904=\"1\"");
        }
        v.extend_from_slice(b"/><bookViews><workbookView");
        let active = self.active.unwrap_or(0);
        if active > 0 {
            v.extend_from_slice(b" activeTab=\"");
            num(v, active as u64);
            v.push(b'"');
        }
        v.extend_from_slice(b"/></bookViews><sheets>");
        for (i, s) in self.sheets.iter().enumerate() {
            v.extend_from_slice(b"<sheet name=\"");
            attr(v, &s.name);
            v.extend_from_slice(b"\" sheetId=\"");
            num(v, i as u64 + 1);
            v.push(b'"');
            match s.state {
                SheetState::Visible => {}
                SheetState::Hidden => v.extend_from_slice(b" state=\"hidden\""),
                SheetState::VeryHidden => v.extend_from_slice(b" state=\"veryHidden\""),
            }
            v.extend_from_slice(b" r:id=\"rId");
            num(v, i as u64 + 1);
            v.extend_from_slice(b"\"/>");
        }
        v.extend_from_slice(b"</sheets>");
        let has_names = !self.defined.is_empty()
            || self.sheets.iter().any(|s| {
                s.autofilter.is_some()
                    || s.print
                        .as_ref()
                        .is_some_and(|p| p.repeat_rows.is_some() || p.area.is_some())
            });
        if has_names {
            v.extend_from_slice(b"<definedNames>");
            let q = |name: &str| format!("'{}'", name.replace('\'', "''"));
            for (i, s) in self.sheets.iter().enumerate() {
                let mut one = |n: &str, hidden: bool, text: String| {
                    v.extend_from_slice(b"<definedName name=\"");
                    v.extend_from_slice(n.as_bytes());
                    v.extend_from_slice(b"\" localSheetId=\"");
                    num(v, i as u64);
                    v.push(b'"');
                    if hidden {
                        v.extend_from_slice(b" hidden=\"1\"");
                    }
                    v.push(b'>');
                    plain(v, &text);
                    v.extend_from_slice(b"</definedName>");
                };
                if let Some(r) = s.autofilter {
                    one(
                        "_xlnm._FilterDatabase",
                        true,
                        format!("{}!{}", q(&s.name), r.absolute()),
                    );
                }
                if let Some(p) = &s.print {
                    if let Some(r) = p.area {
                        one(
                            "_xlnm.Print_Area",
                            false,
                            format!("{}!{}", q(&s.name), r.absolute()),
                        );
                    }
                    if let Some((a, z)) = p.repeat_rows {
                        one(
                            "_xlnm.Print_Titles",
                            false,
                            format!("{}!${}:${}", q(&s.name), a + 1, z + 1),
                        );
                    }
                }
            }
            for (n, r) in &self.defined {
                v.extend_from_slice(b"<definedName name=\"");
                v.extend_from_slice(n.as_bytes());
                v.extend_from_slice(b"\">");
                plain(v, r);
                v.extend_from_slice(b"</definedName>");
            }
            v.extend_from_slice(b"</definedNames>");
        }
        v.extend_from_slice(b"<calcPr calcId=\"191029\"");
        if self.needs_calc {
            v.extend_from_slice(b" fullCalcOnLoad=\"1\"");
        }
        v.extend_from_slice(b"/></workbook>");
    }

    fn core_xml(&self, v: &mut Vec<u8>) {
        let p = &self.opts.properties;
        v.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" xmlns:dcmitype=\"http://purl.org/dc/dcmitype/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">");
        let mut el = |tag: &str, val: &Option<String>| {
            if let Some(t) = val {
                v.push(b'<');
                v.extend_from_slice(tag.as_bytes());
                v.push(b'>');
                plain(v, t);
                v.extend_from_slice(b"</");
                v.extend_from_slice(tag.as_bytes());
                v.push(b'>');
            }
        };
        el("dc:title", &p.title);
        el("dc:subject", &p.subject);
        el("dc:creator", &p.author);
        el("cp:keywords", &p.keywords);
        el("dc:description", &p.comments);
        if let Some(d) = &p.created {
            let t = format!(
                "{}T{}Z",
                d.to_iso().get(..10).unwrap_or_default(),
                d.to_iso().get(11..19).unwrap_or("00:00:00")
            );
            for tag in ["dcterms:created", "dcterms:modified"] {
                v.extend_from_slice(
                    format!("<{tag} xsi:type=\"dcterms:W3CDTF\">{t}</{tag}>").as_bytes(),
                );
            }
        }
        v.extend_from_slice(b"</cp:coreProperties>");
    }

    fn app_xml(&self, v: &mut Vec<u8>) {
        v.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\"><Application>Fetlar</Application>");
        if let Some(c) = &self.opts.properties.company {
            v.extend_from_slice(b"<Company>");
            plain(v, c);
            v.extend_from_slice(b"</Company>");
        }
        v.extend_from_slice(b"</Properties>");
    }
}

impl<W: Write> Drop for XlsxWriter<W> {
    fn drop(&mut self) {
        // The zip would write a central directory when dropped, which would make an unfinished workbook
        // look like a file. Keep it quiet.
        self.closed.store(true, Ordering::Relaxed);
    }
}

/// Excel's built-in format code for `id`.
pub(crate) fn builtin_code(id: u8) -> Option<&'static str> {
    numfmt::builtin(i64::from(id))
}

/// The built-in id whose code is exactly `code` (ids that are the same in every locale only).
pub(crate) fn builtin_id(code: &str) -> Option<u8> {
    match code {
        "0" => Some(1),
        "0.00" => Some(2),
        "#,##0" => Some(3),
        "#,##0.00" => Some(4),
        "0%" => Some(9),
        "0.00%" => Some(10),
        "0.00E+00" => Some(11),
        "# ?/?" => Some(12),
        "# ??/??" => Some(13),
        "@" => Some(49),
        _ => None,
    }
}

fn push_width(b: &mut Vec<u8>, w: f64) {
    // Excel stores the width of the digits plus 5 pixels of padding, in 1/256 character steps.
    let stored = if w >= 1.0 {
        ((w * 7.0 + 5.0) / 7.0 * 256.0).trunc() / 256.0
    } else {
        (w * 12.0 / 7.0 * 256.0).trunc() / 256.0
    };
    crate::write::num::push_f64(b, stored);
}

/// Percent-encode what a link address can't hold (spaces, quotes, non-ASCII), as Excel does when you type
/// an address; existing `%XX` and reserved characters stay.
fn encode_url(u: &str) -> String {
    let mut out = String::with_capacity(u.len());
    for b in u.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(xml::hex_digit(u32::from(b >> 4))));
            out.push(char::from(xml::hex_digit(u32::from(b))));
        }
    }
    out
}

fn needs_preserve(t: &str) -> bool {
    let b = t.as_bytes();
    matches!(b.first(), Some(b' ' | b'\t' | b'\n' | b'\r'))
        || matches!(b.last(), Some(b' ' | b'\t' | b'\n' | b'\r'))
}

/// The text's length in UTF-16 units when it is over the limit.
fn check_text(t: &str) -> std::result::Result<(), usize> {
    if t.len() > MAX_CELL_CHARS {
        let n = t.encode_utf16().count();
        if n > MAX_CELL_CHARS {
            return Err(n);
        }
    }
    Ok(())
}

fn text_err(row: u32, col: u32, n: usize) -> Error {
    invalid(format!(
        "Cell {} holds at most {MAX_CELL_CHARS} characters; its text has {n}",
        cell_ref_string(row, col, false)
    ))
}

/// The error values a formula can have as its stored result.
const ERRORS: [&str; 7] = [
    "#NULL!", "#DIV/0!", "#VALUE!", "#REF!", "#NAME?", "#NUM!", "#N/A",
];

/// What Excel compares when it decides two names are the same: case folded the way its sort does, so
/// `Straße` and `STRASSE` clash.
fn fold(name: &str) -> String {
    name.to_lowercase().to_uppercase().to_lowercase()
}

fn clip(s: &str) -> String {
    s.chars().take(40).collect()
}

fn no_sheet() -> Error {
    invalid("Start a sheet with add_sheet before writing cells")
}

fn finished() -> Error {
    invalid("The XLSX writer was already finished")
}

fn row_limit() -> Error {
    invalid("A sheet has at most 1,048,576 rows")
}

fn order_err(row: u32) -> Error {
    invalid(format!(
        "Row {} is before a row already written; write rows in order",
        row + 1
    ))
}

/// Two overlapping ranges of `m`, which is sorted by first row.
fn overlap(m: &[Range]) -> Option<(Range, Range)> {
    let mut active: Vec<Range> = Vec::new();
    for &r in m {
        active.retain(|a| a.last_row >= r.first_row);
        if let Some(&a) = active.iter().find(|a| a.intersects(&r)) {
            return Some((a, r));
        }
        active.push(r);
    }
    None
}
