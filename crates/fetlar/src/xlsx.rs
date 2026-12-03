//! Excel (XLSX): visible sheets; cells as Excel displays them (number formats, dates) from cached values;
//! tables split at blank rows; title rows split off; right-to-left sheets; text boxes on the sheet.
//!
//! Sheets are read with a streaming parser (no tree): a sheet can hold millions of cells.

use crate::chart::{chart, parse_float};
use crate::error::{invalid, timeout, too_large, Result};
use crate::model::{table_full, Block, CellMark, CellMore, Comment, Extra, Kind, Page, Rgb, Span};
use crate::numfmt::{builtin, general, Format};
use crate::pkg::{group, parse_xml, Package, Rels, A, C, R, S, XDR};
use crate::util::{has_text, int_or, rtl_text, strip};
use crate::xml::{attr, child, children, find_desc, is, iter, join_text, kids, text};
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::{NamespaceResolver, ResolveResult};
use quick_xml::reader::NsReader;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::sync::Mutex;

/// Workbooks whose sheets (and drawings) expand to at least this much are read a sheet per thread.
#[cfg(feature = "parallel")]
const PARALLEL_MIN_BYTES: u64 = 256 * 1024;

/// Merged ranges kept per sheet (the .xls reader keeps as many).
const MAX_MERGES: usize = 65_536;

mod grid;
mod marks;
#[cfg(test)]
pub(crate) use grid::Formula;
pub(crate) use grid::MAX_FORMULA_CHARS;
use grid::{to_a1, to_relative, TeeCell, TeeOut};
pub(crate) use grid::{CellOut, Cells, GridCell, GridReader, SheetGrid, SheetState};

pub struct Xlsx<'p> {
    pkg: &'p Package,
    main: String,
    rels: Arc<Rels>,
    shared: Vec<String>,
    /// Number format per cell style index.
    xf_fmt: Vec<Format>,
    date1904: bool,
    /// Read large workbooks a sheet per thread.
    #[cfg_attr(not(feature = "parallel"), allow(dead_code))]
    parallel: bool,
    /// Keep hidden sheets, rows and columns (`--hidden`).
    hidden: bool,
    /// Read formatting and annotations (`--marks`).
    marks: bool,
    /// Keep each cell's formula (`Options::formulas`).
    formulas: bool,
    /// Formula bytes kept so far in the workbook (all sheets), and whether any formula was left out.
    /// Cells of the sheets that dropdown lists point to, each sheet read once for the whole workbook (by lower
    /// case name; None: not a sheet of this workbook), the cells that reading may still take, the lists looked
    /// up so far and whether a sheet was cut short.
    list_cache: Mutex<HashMap<String, Option<Arc<ListCells>>>>,
    list_cells_left: AtomicI64,
    lists_looked: AtomicUsize,
    lists_cut: AtomicBool,
    formula_bytes: AtomicU64,
    formulas_cut: AtomicBool,
    looks: marks::Styles,
    people: HashMap<String, String>,
    /// Every sheet's name and part (hidden ones too), and the defined names (lower case): to expand the
    /// dropdown lists that point to another sheet (`--marks`).
    sheet_parts: Vec<(String, String)>,
    defined: HashMap<String, String>,
    /// Read connector diagrams in sheet drawings (`Options::diagrams`).
    diagrams: crate::DiagramMode,
    /// The cells of every sheet read, for callers that need their addresses too (`with_cell_tee`).
    tee: Option<Mutex<TeeOut>>,
}

/// The pages of a workbook, its warnings and, when they could be kept, its cells.
type PagesAndCells = (
    Vec<Page>,
    Vec<String>,
    Option<Vec<crate::cells::SheetCells>>,
);

/// The displayed values of a sheet's non-empty cells by (row, column), 0-based.
type ListCells = BTreeMap<(i64, i64), String>;

/// How a sheet's non-empty cells are counted against the workbook's cell limit.
#[cfg_attr(not(feature = "parallel"), allow(dead_code))]
enum Budget<'a> {
    /// Sheets one after another: the cells left. Cells past the limit are cut off.
    Left(&'a mut i64),
    /// Sheets at once: cells taken by all sheets so far. Going over the limit raises `over`: no further
    /// sheets are started, and the sheets being read stop (`stopped`) once twice the limit is taken. From the
    /// first sheet that did not fit, the workbook is then read again one sheet after another, so that exactly
    /// the cells after the limit are cut off.
    Shared {
        taken: &'a AtomicI64,
        max: i64,
        over: &'a AtomicBool,
        /// Cells this sheet took.
        mine: i64,
        /// Cells taken but not yet added to `taken` (added every [`BUDGET_BATCH`] cells and when the sheet
        /// ends, so that the threads do not contend for one counter on every cell).
        pending: i64,
        stopped: bool,
    },
}

/// Cells a sheet read at once with others counts before it adds them to the shared count.
#[cfg_attr(not(feature = "parallel"), allow(dead_code))]
const BUDGET_BATCH: i64 = 1024;

impl Budget<'_> {
    /// Take one cell; false when it is over the limit.
    fn take(&mut self) -> bool {
        match self {
            Budget::Left(left) => {
                if **left <= 0 {
                    return false;
                }
                **left -= 1;
                true
            }
            Budget::Shared { mine, pending, .. } => {
                // Never cut here: the sheet stops instead (see `stop`) and is read again in order.
                *mine += 1;
                *pending += 1;
                if *pending >= BUDGET_BATCH {
                    self.settle();
                }
                true
            }
        }
    }

    /// Adds the cells counted locally to the shared count, raising `over` when the sheets together are past
    /// the limit (as counting each cell would: the count only grows).
    fn settle(&mut self) {
        if let Budget::Shared {
            taken,
            max,
            over,
            pending,
            ..
        } = self
        {
            if *pending > 0 {
                if taken.fetch_add(*pending, Ordering::Relaxed) + *pending > *max {
                    over.store(true, Ordering::Relaxed);
                }
                *pending = 0;
            }
        }
    }

    /// Take `n` cells at once (the empty slots a sparse sheet is padded with); false when over the limit.
    fn take_n(&mut self, n: i64) -> bool {
        match self {
            Budget::Left(left) => {
                if **left < n {
                    return false;
                }
                **left -= n;
                true
            }
            Budget::Shared {
                taken,
                max,
                over,
                mine,
                pending,
                ..
            } => {
                *mine += n;
                let n = n + std::mem::take(pending);
                if taken.fetch_add(n, Ordering::Relaxed) + n > *max {
                    over.store(true, Ordering::Relaxed);
                }
                true
            }
        }
    }

    /// Where the count stands, for [`Budget::rewind`].
    fn mark(&self) -> i64 {
        match self {
            Budget::Left(left) => **left,
            Budget::Shared { mine, .. } => *mine,
        }
    }

    /// Gives back what was taken since `mark` (a sheet that is read again). A spurious `over` or `stopped`
    /// only means that sheets are read again in order, which counts exactly.
    fn rewind(&mut self, mark: i64) {
        self.settle();
        match self {
            Budget::Left(left) => **left = mark,
            Budget::Shared { taken, mine, .. } => {
                taken.fetch_sub(*mine - mark, Ordering::Relaxed);
                *mine = mark;
            }
        }
    }

    /// Whether the sheet should stop because the sheets together took twice the limit (it is then marked
    /// as stopped and its partial result is not used). This bounds the memory of reading sheets at once.
    fn stop(&mut self) -> bool {
        match self {
            Budget::Left(_) => false,
            Budget::Shared {
                taken,
                max,
                stopped,
                ..
            } => {
                *stopped = *stopped || taken.load(Ordering::Relaxed) > max.saturating_mul(2);
                *stopped
            }
        }
    }
}

/// A sheet's XML events, from text in memory or from a stream, with the namespace bindings in effect.
trait Events {
    fn next_event(
        &mut self,
    ) -> std::result::Result<(&NamespaceResolver, Event<'_>), quick_xml::Error>;
}

/// Events borrowed from text in memory.
struct SliceEvents<'a>(NsReader<&'a [u8]>);

impl Events for SliceEvents<'_> {
    fn next_event(
        &mut self,
    ) -> std::result::Result<(&NamespaceResolver, Event<'_>), quick_xml::Error> {
        let ev = self.0.read_event()?;
        Ok((self.0.resolver(), ev))
    }
}

/// Events read from a stream, each copied into `buf`.
struct BufEvents<R> {
    reader: NsReader<R>,
    buf: Vec<u8>,
}

impl<R: std::io::BufRead> Events for BufEvents<R> {
    fn next_event(
        &mut self,
    ) -> std::result::Result<(&NamespaceResolver, Event<'_>), quick_xml::Error> {
        self.buf.clear();
        let ev = self.reader.read_event_into(&mut self.buf)?;
        Ok((self.reader.resolver(), ev))
    }
}

/// Whether elements are in the SpreadsheetML namespace, remembered for unprefixed names while no namespace
/// declaration comes or goes (they are rare inside a sheet; looking the default namespace up for every
/// element is not free).
#[derive(Default)]
struct NsCache {
    /// Stack depths of the open elements that carry an `xmlns` attribute.
    decl_depths: Vec<usize>,
    /// The answer for unprefixed names, valid until a declaration comes or goes.
    unprefixed: Option<bool>,
}

impl NsCache {
    /// For a start or empty tag at stack depth `depth` (before it is pushed).
    fn in_s(
        &mut self,
        resolver: &NamespaceResolver,
        e: &BytesStart,
        depth: usize,
        empty: bool,
    ) -> bool {
        let declares = memchr::memmem::find(e.attributes_raw().as_bytes(), b"xmlns").is_some();
        if declares {
            self.unprefixed = None;
            if !empty {
                self.decl_depths.push(depth);
            }
        }
        let name = e.name();
        let prefixed = name.prefix().is_some();
        if !prefixed && !declares {
            if let Some(known) = self.unprefixed {
                return known;
            }
        }
        let (ns, _) = resolver.resolve_element(name);
        let known = matches!(ns, ResolveResult::Bound(n) if n.as_ref() == S);
        if !prefixed && !declares {
            self.unprefixed = Some(known);
        }
        known
    }

    /// For an end tag, with the stack depth after its element is popped.
    fn end(&mut self, depth: usize) {
        if self.decl_depths.last() == Some(&depth) {
            self.decl_depths.pop();
            self.unprefixed = None;
        }
    }
}

/// What reading a sheet's XML collects.
struct Scan {
    grid: FxHashMap<i64, Vec<(i64, String)>>,
    hidden_rows: FxHashSet<i64>,
    hidden_cols: FxHashSet<i64>,
    rtl: bool,
    next_row: i64,
    stack: Vec<El>,
    /// (index, hidden, next column)
    row: Option<(i64, bool, i64)>,
    cell: Cell,
    merges: Vec<(i64, i64, i64, i64)>,
    cut: bool,
    raw_formulas: Vec<RawFormula>,
    msink: Option<MarkSink>,
    /// The cells with their addresses, kept when the workbook asks for them (`with_cell_tee`).
    tee_cells: Option<Vec<TeeCell>>,
}

impl Scan {
    fn new(msink: Option<MarkSink>, tee: bool) -> Scan {
        let mut cell = Cell::default();
        cell.reset();
        Scan {
            grid: FxHashMap::default(),
            hidden_rows: FxHashSet::default(),
            hidden_cols: FxHashSet::default(),
            rtl: false,
            next_row: 0,
            stack: Vec::with_capacity(16),
            row: None,
            cell,
            merges: Vec::new(),
            cut: false,
            raw_formulas: Vec::new(),
            msink,
            tee_cells: tee.then(Vec::new),
        }
    }
}

/// What `close` needs besides the cell: hidden columns, the cell sink (workbook comparison) and the cut flag.
type CloseExtras<'a, 'b> = (
    &'a FxHashSet<i64>,
    Option<&'a mut Vec<TeeCell>>,
    &'a mut Option<&'b mut dyn FnMut(CellOut)>,
    &'a mut bool,
    &'a mut Option<MarkSink>,
    &'a mut Vec<RawFormula>,
);

/// A cell's formula as written, before shared formulas are expanded (row and column 0-based).
struct RawFormula {
    row: i64,
    col: i64,
    text: String,
    /// Shared-formula id.
    si: Option<String>,
    /// `t="array"`.
    array: bool,
    /// The cell has `cm` set: a dynamic array formula, shown without braces.
    dynamic: bool,
}

/// A cell mark while the sheet is read, without its position (the key of the map it is in): 16 bytes, so that a
/// sheet with a fill on every cell stays small.
#[derive(Clone, Debug, Default)]
pub(crate) struct Mk {
    fill: Option<Rgb>,
    color: Option<Rgb>,
    more: Option<Box<CellMore>>,
}

impl Mk {
    fn more_mut(&mut self) -> &mut CellMore {
        self.more.get_or_insert_with(Box::default)
    }

    fn at(self, row: usize, col: usize) -> CellMark {
        CellMark {
            row,
            col,
            fill: self.fill,
            color: self.color,
            more: self.more,
        }
    }
}

/// What a sheet read with `Options::marks` collects besides its rows.
struct MarkSink {
    /// Cell marks by sheet row and column (0-based).
    cells: FxHashMap<(i64, i64), Mk>,
    /// Cached values, for conditional formatting and lists (only when the sheet has either).
    raw: FxHashMap<(i64, i64), marks::Raw>,
    want_raw: bool,
    raw_full: bool,
    links: Vec<marks::LinkRaw>,
    dvs: Vec<marks::DvRaw>,
    cfs: Vec<marks::CfRaw>,
    cf_sqref: String,
}

impl MarkSink {
    fn cell(&mut self, looks: &marks::Styles, r: i64, c: i64, cell: &Cell, val: &str) {
        if let Some(look) = cell
            .s
            .and_then(|i| looks.xf.get(i))
            .filter(|l| !l.is_empty())
        {
            self.cells.insert(
                (r, c),
                Mk {
                    fill: look.fill,
                    color: look.color,
                    more: None,
                },
            );
        }
        if self.want_raw {
            if self.raw.len() >= marks::MAX_RAW {
                self.raw_full = true;
                return;
            }
            let num = (cell.t == CellType::Number)
                .then(|| parse_float(&cell.v))
                .flatten();
            self.raw.insert(
                (r, c),
                marks::Raw {
                    num,
                    text: val.to_string(),
                },
            );
        }
    }
}

/// Marks of a sheet: cell marks by position in the sheet's rows (blank-row separators count) and the note blocks
/// (comments, data validation, formatting rules that could not be applied).
#[derive(Default)]
pub(crate) struct SheetExtra {
    cells: FxHashMap<(usize, usize), Mk>,
    blocks: Vec<Block>,
}

/// A sheet read: its blocks (None when the sheet is skipped or empty) and the cell-limit warning.
type SheetOut = (Option<Vec<Block>>, Option<String>);

/// A sheet's rows (None: a blank row), its merged cells (rows counted in those, blank rows included), whether it
/// is right-to-left, and whether cells were cut off.
type SheetRows = (Vec<Option<Vec<String>>>, Vec<Span>, bool, bool, SheetExtra);

/// A sheet read at once with others: the result, the cells it took, and whether it stopped early.
#[cfg(feature = "parallel")]
type SheetRun = (Result<SheetOut>, i64, bool);

/// Text of a validation or conditional formatting formula goes to the rule being read.
fn sink_text(msink: &mut Option<MarkSink>, kind: El, s: &str) {
    let Some(ms) = msink.as_mut() else { return };
    match kind {
        El::DvF1 => {
            if let Some(d) = ms.dvs.last_mut() {
                d.f1.push_str(s);
            }
        }
        El::DvF2 => {
            if let Some(d) = ms.dvs.last_mut() {
                d.f2.push_str(s);
            }
        }
        El::CfF => {
            if let Some(f) = ms.cfs.last_mut().and_then(|r| r.formulas.last_mut()) {
                f.push_str(s);
            }
        }
        _ => {}
    }
}

/// The formula without the `_xlfn.` and `_xlws.` prefixes Excel stores new functions with (not inside text in
/// quotes, nor inside a longer name).
fn strip_prefixes(f: &str) -> String {
    if !f.contains("_xl") {
        return f.to_string();
    }
    let mut out = String::with_capacity(f.len());
    let mut rest = f;
    let mut quote: Option<char> = None;
    let mut prev: Option<char> = None;
    while let Some(ch) = rest.chars().next() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if !prev.is_some_and(|p| p.is_alphanumeric() || matches!(p, '_' | '.')) {
            if let Some(tail) = rest
                .strip_prefix("_xlfn.")
                .or_else(|| rest.strip_prefix("_xlws."))
            {
                rest = tail;
                continue;
            }
        }
        out.push(ch);
        prev = Some(ch);
        rest = rest.get(ch.len_utf8()..).unwrap_or_default();
    }
    out
}

/// "BC12" -> column 54 (0-based); -1 when not a cell reference.
fn cell_col(r: &[u8]) -> i64 {
    let letters = r.iter().take_while(|c| c.is_ascii_alphabetic()).count();
    let digits = r
        .get(letters..)
        .unwrap_or_default()
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .count();
    if letters == 0 || digits == 0 || letters > 12 {
        return -1;
    }
    let mut col: i64 = 0;
    for &c in r.iter().take(letters) {
        col = col * 26 + (c.to_ascii_uppercase() - b'A' + 1) as i64;
    }
    col - 1
}

/// Attribute value: raw when plain, entity-decoded and normalized otherwise.
fn attr_value<'a>(a: &quick_xml::events::attributes::Attribute<'a>) -> Cow<'a, str> {
    if a.value
        .bytes()
        .any(|b| b == b'&' || b == b'\t' || b == b'\n' || b == b'\r')
    {
        a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .unwrap_or_else(|_| a.value.clone())
    } else {
        a.value.clone()
    }
}

/// Up to [`PlainAttrs::MAX`] attributes of a start tag, each `key="value"` or `key='value'` with a value that
/// needs no decoding (no `&`, tab or line break), read without quick-xml's attribute iterator. For such tags the
/// pairs are exactly what that iterator gives (keys and raw values, in order); anything else (more attributes,
/// a value to decode, a key without a value) is left to the iterator.
struct PlainAttrs<'a> {
    pairs: [(&'a str, &'a str); PlainAttrs::MAX],
    len: usize,
}

impl<'a> PlainAttrs<'a> {
    const MAX: usize = 8;

    fn of(e: &'a BytesStart) -> Option<PlainAttrs<'a>> {
        let raw = e.attributes_raw();
        let b = raw.as_bytes();
        let ws = |c: u8| matches!(c, b' ' | b'\r' | b'\n' | b'\t');
        let mut out = PlainAttrs {
            pairs: [("", ""); PlainAttrs::MAX],
            len: 0,
        };
        let mut i = 0;
        loop {
            while b.get(i).is_some_and(|&c| ws(c)) {
                i += 1;
            }
            if i >= b.len() {
                return Some(out);
            }
            let k0 = i;
            while b.get(i).is_some_and(|&c| c != b'=' && !ws(c)) {
                i += 1;
            }
            let k1 = i;
            while b.get(i).is_some_and(|&c| ws(c)) {
                i += 1;
            }
            if b.get(i) != Some(&b'=') {
                return None;
            }
            i += 1;
            while b.get(i).is_some_and(|&c| ws(c)) {
                i += 1;
            }
            let q = *b.get(i).filter(|&&c| c == b'"' || c == b'\'')?;
            let v0 = i + 1;
            let v1 = v0 + memchr::memchr(q, b.get(v0..)?)?;
            let value = raw.get(v0..v1)?;
            if value
                .bytes()
                .any(|c| c == b'&' || c == b'\t' || c == b'\n' || c == b'\r')
            {
                return None;
            }
            let slot = out.pairs.get_mut(out.len)?;
            *slot = (raw.get(k0..k1)?, value);
            out.len += 1;
            i = v1 + 1;
        }
    }

    fn iter(&self) -> impl Iterator<Item = (&'a str, &'a str)> + '_ {
        self.pairs.iter().take(self.len).copied()
    }
}

/// Unprefixed attribute value.
fn attr_of<'a>(e: &'a BytesStart, name: &str) -> Option<Cow<'a, str>> {
    if let Some(plain) = PlainAttrs::of(e) {
        return plain
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| Cow::Borrowed(v));
    }
    for a in e.attributes().with_checks(false).flatten() {
        if a.key.as_ref() == name {
            return Some(attr_value(&a));
        }
    }
    None
}

fn truthy(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum El {
    Row,
    Cell,
    V,
    F,
    Is,
    T,
    Dv,
    DvF1,
    DvF2,
    CfRule,
    CfF,
    Other,
}

/// Cell type (the `t` attribute).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum CellType {
    #[default]
    Number,
    Shared,
    Bool,
    /// str, e, d: the value as written
    Raw,
    Inline,
}

/// The cell being read (buffers are reused from cell to cell).
#[derive(Default)]
struct Cell {
    col: i64,
    t: CellType,
    /// Style index, when it is a plain number.
    s: Option<usize>,
    has_v: bool,
    v: String,
    v_done: bool,
    has_is: bool,
    is: String,
    is_done: bool,
    // Formula text and shared-formula id; only read when a cell sink is given (workbook comparison).
    has_f: bool,
    f: String,
    f_si: Option<String>,
    f_array: bool,
    /// The cell's `cm` attribute is set (dynamic array).
    cm: bool,
    f_done: bool,
    /// Cells kept in the last row read: the room a new row starts with (rows are mostly alike).
    row_hint: usize,
}

impl Cell {
    fn reset(&mut self) {
        self.col = -1;
        self.t = CellType::Number;
        self.s = None;
        self.has_v = false;
        self.v.clear();
        self.v_done = false;
        self.has_is = false;
        self.is.clear();
        self.is_done = false;
        self.has_f = false;
        self.f.clear();
        self.f_si = None;
        self.f_array = false;
        self.cm = false;
        self.f_done = false;
    }
}

impl<'p> Xlsx<'p> {
    pub fn new(pkg: &'p Package, main: &str, parallel: bool, hidden: bool) -> Result<Xlsx<'p>> {
        Ok(Xlsx {
            pkg,
            main: main.to_string(),
            rels: pkg.rels(main)?,
            shared: Vec::new(),
            xf_fmt: Vec::new(),
            date1904: false,
            parallel,
            hidden,
            marks: false,
            formulas: false,
            list_cache: Mutex::new(HashMap::new()),
            list_cells_left: AtomicI64::new(
                i64::try_from(pkg.limits.max_cells).unwrap_or(i64::MAX),
            ),
            lists_looked: AtomicUsize::new(0),
            lists_cut: AtomicBool::new(false),
            formula_bytes: AtomicU64::new(0),
            formulas_cut: AtomicBool::new(false),
            looks: marks::Styles::default(),
            people: HashMap::new(),
            sheet_parts: Vec::new(),
            defined: HashMap::new(),
            diagrams: crate::DiagramMode::Off,
            tee: None,
        })
    }

    /// Keep each cell's address and value while the sheets are read for their text, so that
    /// [`Xlsx::pages_with_cells`] gives what `read_cells` would, without reading the workbook again. Only for
    /// sheets read one after another: with `parallel` set it does nothing.
    pub fn with_cell_tee(mut self) -> Xlsx<'p> {
        if !self.parallel {
            self.tee = Some(Mutex::new(TeeOut::default()));
        }
        self
    }

    /// Read connector diagrams in sheet drawings too (`Options::diagrams`).
    pub fn with_diagrams(mut self, mode: crate::DiagramMode) -> Xlsx<'p> {
        self.diagrams = mode;
        self
    }

    /// Read formatting and annotations too (`Options::marks`).
    pub fn with_marks(mut self, marks: bool) -> Xlsx<'p> {
        self.marks = marks;
        self
    }

    /// Keep the formulas of the cells too (`Options::formulas`).
    pub fn with_formulas(mut self, formulas: bool) -> Xlsx<'p> {
        self.formulas = formulas;
        self
    }

    fn load(&mut self) -> Result<()> {
        if let Some(part) = self.pkg.rel_of_type(&self.main, "sharedStrings")? {
            if self.pkg.has(&part) {
                let src = self.pkg.text(&part)?;
                let doc = parse_xml(&src)?;
                for si in iter(doc.root(), S, "si") {
                    // Phonetic guides (rPh) are reading aids, not the cell text.
                    let mut s = String::new();
                    for t in iter(si, S, "t") {
                        if !t
                            .ancestors()
                            .skip(1)
                            .take_while(|a| *a != si)
                            .any(|a| is(a, S, "rPh"))
                        {
                            s.push_str(text(t));
                        }
                    }
                    self.shared
                        .push(crate::util::excel_unescape(&s).into_owned());
                }
            }
        }
        if let Some(part) = self.pkg.rel_of_type(&self.main, "styles")? {
            if self.pkg.has(&part) {
                let src = self.pkg.text(&part)?;
                let doc = parse_xml(&src)?;
                let root = doc.root_element();
                let mut custom: HashMap<i64, String> = HashMap::new();
                if let Some(nf) = child(root, S, "numFmts") {
                    for f in children(nf, S, "numFmt") {
                        custom.insert(
                            int_or(f.attribute("numFmtId"), 0),
                            f.attribute("formatCode")
                                .filter(|c| !c.is_empty())
                                .unwrap_or("General")
                                .to_string(),
                        );
                    }
                }
                if self.marks {
                    let pal = marks::Palette::load(self.pkg, &self.main, Some(root))?;
                    self.looks = marks::styles(root, &pal);
                }
                let mut compiled: HashMap<String, Format> = HashMap::new();
                if let Some(xfs) = child(root, S, "cellXfs") {
                    for xf in children(xfs, S, "xf") {
                        let fid = int_or(xf.attribute("numFmtId"), 0);
                        let code = custom
                            .get(&fid)
                            .cloned()
                            .unwrap_or_else(|| builtin(fid).unwrap_or("General").to_string());
                        let f = compiled
                            .entry(code.clone())
                            .or_insert_with(|| Format::new(&code))
                            .clone();
                        self.xf_fmt.push(f);
                    }
                }
            }
        }
        if self.marks {
            self.people = marks::persons(self.pkg, &self.main)?;
        }
        Ok(())
    }

    fn value(&self, c: &Cell) -> String {
        if c.t == CellType::Inline {
            return if c.has_is {
                crate::util::excel_unescape(&c.is).into_owned()
            } else {
                String::new()
            };
        }
        if !c.has_v || c.v.is_empty() {
            return String::new();
        }
        let raw = c.v.as_str();
        match c.t {
            CellType::Shared => strip(raw)
                .parse::<usize>()
                .ok()
                .and_then(|i| self.shared.get(i).cloned())
                .unwrap_or_default(),
            CellType::Bool => {
                if strip(raw) == "1" {
                    "TRUE".into()
                } else {
                    "FALSE".into()
                }
            }
            CellType::Raw => crate::util::excel_unescape(raw).into_owned(),
            _ => {
                let Some(num) = parse_float(raw) else {
                    return raw.to_string();
                };
                match c.s.and_then(|i| self.xf_fmt.get(i)) {
                    // Excel's `_)` and `?` padding is layout: the cell text is trimmed.
                    Some(f) => strip(&f.apply(num, self.date1904)).to_string(),
                    None => general(num),
                }
            }
        }
    }

    fn sheet(&self, part: &str, name: &str, budget: &mut Budget) -> Result<SheetRows> {
        self.sheet_with(part, name, budget, None)
    }

    /// Reads a sheet's XML into `st`; true when the sheet stopped early (`Budget::stop`).
    fn scan<E: Events>(
        &self,
        events: &mut E,
        st: &mut Scan,
        budget: &mut Budget,
        sink: &mut Option<&mut dyn FnMut(CellOut)>,
    ) -> Result<bool> {
        let bad = |e: quick_xml::Error| invalid(format!("Malformed XML in the Office file ({e})"));
        let mut ns_cache = NsCache::default();
        loop {
            if self.pkg.over_time() {
                return Err(timeout());
            }
            if budget.stop() {
                return Ok(true);
            }
            let (resolver, ev) = events.next_event().map_err(bad)?;
            match ev {
                Event::Start(ref e) | Event::Empty(ref e) => {
                    let empty = matches!(ev, Event::Empty(_));
                    let in_s = ns_cache.in_s(resolver, e, st.stack.len(), empty);
                    let parent = st.stack.last().copied();
                    let local = e.local_name();
                    let kind = if !in_s {
                        El::Other
                    } else {
                        match local.as_ref() {
                            "row" => {
                                let r = attr_of(e, "r")
                                    .filter(|v| !v.is_empty())
                                    .map(|v| int_or(Some(&v), st.next_row + 1))
                                    .unwrap_or(st.next_row + 1)
                                    - 1;
                                st.next_row = r + 1;
                                let hidden =
                                    !self.hidden && truthy(attr_of(e, "hidden").as_deref());
                                if hidden {
                                    st.hidden_rows.insert(r);
                                }
                                st.row = Some((r, hidden, 0));
                                El::Row
                            }
                            "c" if parent == Some(El::Row) => {
                                st.cell.reset();
                                let cell = &mut st.cell;
                                let mut set = |key: &str, v: &str| match key {
                                    "r" => cell.col = cell_col(v.as_bytes()),
                                    "t" => {
                                        cell.t = match v {
                                            "s" => CellType::Shared,
                                            "b" => CellType::Bool,
                                            "str" | "e" | "d" => CellType::Raw,
                                            "inlineStr" => CellType::Inline,
                                            _ => CellType::Number,
                                        }
                                    }
                                    "cm" => cell.cm = true,
                                    "s" => {
                                        cell.s = if !v.is_empty()
                                            && v.bytes().all(|b| b.is_ascii_digit())
                                        {
                                            v.parse().ok()
                                        } else {
                                            None
                                        };
                                    }
                                    _ => {}
                                };
                                match PlainAttrs::of(e) {
                                    Some(plain) => {
                                        for (k, v) in plain.iter() {
                                            set(k, v);
                                        }
                                    }
                                    None => {
                                        for a in e.attributes().with_checks(false).flatten() {
                                            set(a.key.as_ref(), &attr_value(&a));
                                        }
                                    }
                                }
                                El::Cell
                            }
                            "f" if (sink.is_some() || self.formulas || st.tee_cells.is_some())
                                && parent == Some(El::Cell)
                                && !st.cell.f_done =>
                            {
                                st.cell.has_f = true;
                                st.cell.f_si = if attr_of(e, "t").as_deref() == Some("shared") {
                                    attr_of(e, "si").map(|v| v.into_owned())
                                } else {
                                    None
                                };
                                st.cell.f_array = attr_of(e, "t").as_deref() == Some("array");
                                El::F
                            }
                            "v" if parent == Some(El::Cell) && !st.cell.v_done => {
                                st.cell.has_v = true;
                                El::V
                            }
                            "is" if parent == Some(El::Cell) && !st.cell.is_done => {
                                st.cell.has_is = true;
                                El::Is
                            }
                            "t" if st.stack.contains(&El::Is) => El::T,
                            "col" => {
                                if !self.hidden && truthy(attr_of(e, "hidden").as_deref()) {
                                    // Excel has 16,384 columns; anything outside is clamped.
                                    let lo =
                                        int_or(attr_of(e, "min").as_deref(), 1).clamp(1, 16384);
                                    let hi =
                                        int_or(attr_of(e, "max").as_deref(), 1).clamp(1, 16384);
                                    if lo <= hi {
                                        st.hidden_cols.extend(lo - 1..hi);
                                    }
                                }
                                El::Other
                            }
                            "mergeCell" => {
                                if let Some(m) = attr_of(e, "ref").as_deref().and_then(merge_ref) {
                                    if st.merges.len() < MAX_MERGES {
                                        st.merges.push(m);
                                    }
                                }
                                El::Other
                            }
                            "sheetView" => {
                                st.rtl = truthy(attr_of(e, "rightToLeft").as_deref());
                                El::Other
                            }
                            "hyperlink" if st.msink.is_some() => {
                                if let (Some(ms), Some(range)) =
                                    (st.msink.as_mut(), attr_of(e, "ref"))
                                {
                                    let mut rid = None;
                                    for a in e.attributes().with_checks(false).flatten() {
                                        if a.key.local_name().as_ref() == "id"
                                            && a.key.prefix().is_some()
                                        {
                                            rid = Some(attr_value(&a).into_owned());
                                        }
                                    }
                                    if ms.links.len() < MAX_MERGES {
                                        ms.links.push(marks::LinkRaw {
                                            range: range.into_owned(),
                                            rid,
                                            location: attr_of(e, "location").map(Cow::into_owned),
                                        });
                                    }
                                }
                                El::Other
                            }
                            "dataValidation" if st.msink.is_some() => {
                                if let Some(ms) = st.msink.as_mut() {
                                    let get = |k: &str| {
                                        attr_of(e, k).map(Cow::into_owned).unwrap_or_default()
                                    };
                                    if ms.dvs.len() < 4096 {
                                        ms.dvs.push(marks::DvRaw {
                                            typ: get("type"),
                                            op: get("operator"),
                                            sqref: get("sqref"),
                                            f1: String::new(),
                                            f2: String::new(),
                                        });
                                    }
                                }
                                El::Dv
                            }
                            "formula1" if parent == Some(El::Dv) => El::DvF1,
                            "formula2" if parent == Some(El::Dv) => El::DvF2,
                            "conditionalFormatting" if st.msink.is_some() => {
                                if let Some(ms) = st.msink.as_mut() {
                                    ms.cf_sqref = attr_of(e, "sqref")
                                        .map(Cow::into_owned)
                                        .unwrap_or_default();
                                }
                                El::Other
                            }
                            "cfRule" if st.msink.is_some() => {
                                if let Some(ms) = st.msink.as_mut() {
                                    let get = |k: &str| {
                                        attr_of(e, k).map(Cow::into_owned).unwrap_or_default()
                                    };
                                    if ms.cfs.len() < 256 {
                                        ms.cfs.push(marks::CfRaw {
                                            sqref: ms.cf_sqref.clone(),
                                            typ: get("type"),
                                            op: get("operator"),
                                            text: get("text"),
                                            priority: int_or(attr_of(e, "priority").as_deref(), 0),
                                            dxf: attr_of(e, "dxfId").and_then(|v| v.parse().ok()),
                                            formulas: Vec::new(),
                                        });
                                    }
                                }
                                El::CfRule
                            }
                            "formula" if parent == Some(El::CfRule) => {
                                if let Some(r) = st.msink.as_mut().and_then(|m| m.cfs.last_mut()) {
                                    r.formulas.push(String::new());
                                }
                                El::CfF
                            }
                            _ => El::Other,
                        }
                    };
                    if empty {
                        self.close(
                            kind,
                            &mut st.row,
                            &mut st.cell,
                            &mut st.grid,
                            budget,
                            (
                                &st.hidden_cols,
                                st.tee_cells.as_mut(),
                                &mut *sink,
                                &mut st.cut,
                                &mut st.msink,
                                &mut st.raw_formulas,
                            ),
                        );
                    } else {
                        st.stack.push(kind);
                    }
                }
                Event::End(_) => {
                    let popped = st.stack.pop();
                    ns_cache.end(st.stack.len());
                    if let Some(kind) = popped {
                        self.close(
                            kind,
                            &mut st.row,
                            &mut st.cell,
                            &mut st.grid,
                            budget,
                            (
                                &st.hidden_cols,
                                st.tee_cells.as_mut(),
                                &mut *sink,
                                &mut st.cut,
                                &mut st.msink,
                                &mut st.raw_formulas,
                            ),
                        );
                    }
                }
                Event::Text(t) => match st.stack.last() {
                    Some(El::V) => st.cell.v.push_str(&t.xml10_content()),
                    Some(El::T) => st.cell.is.push_str(&t.xml10_content()),
                    Some(El::F) => st.cell.f.push_str(&t.xml10_content()),
                    Some(k @ (El::DvF1 | El::DvF2 | El::CfF)) => {
                        sink_text(&mut st.msink, *k, &t.xml10_content());
                    }
                    _ => {}
                },
                Event::CData(t) => match st.stack.last() {
                    Some(El::V) => st.cell.v.push_str(&t.xml10_content()),
                    Some(El::T) => st.cell.is.push_str(&t.xml10_content()),
                    Some(El::F) => st.cell.f.push_str(&t.xml10_content()),
                    Some(k @ (El::DvF1 | El::DvF2 | El::CfF)) => {
                        sink_text(&mut st.msink, *k, &t.xml10_content());
                    }
                    _ => {}
                },
                Event::GeneralRef(r) => {
                    let ch: String = match r.resolve_char_ref() {
                        Ok(Some(c)) => c.to_string(),
                        Ok(None) => match r.xml10_content().as_ref() {
                            "amp" => "&".into(),
                            "lt" => "<".into(),
                            "gt" => ">".into(),
                            "quot" => "\"".into(),
                            "apos" => "'".into(),
                            other => {
                                return Err(invalid(format!(
                                    "Malformed XML in the Office file (unknown entity &{other};)"
                                )))
                            }
                        },
                        Err(e) => {
                            return Err(invalid(format!("Malformed XML in the Office file ({e})")))
                        }
                    };
                    match st.stack.last() {
                        Some(El::V) => st.cell.v.push_str(&ch),
                        Some(El::T) => st.cell.is.push_str(&ch),
                        Some(El::F) => st.cell.f.push_str(&ch),
                        Some(k @ (El::DvF1 | El::DvF2 | El::CfF)) => {
                            sink_text(&mut st.msink, *k, &ch)
                        }
                        _ => {}
                    }
                }
                Event::DocType(_) => {
                    return Err(invalid(
                        "Malformed XML in the Office file (DTDs are not allowed)",
                    ))
                }
                Event::Eof => break,
                _ => {}
            }
        }
        if !st.stack.is_empty() {
            return Err(invalid(
                "Malformed XML in the Office file (unclosed element)",
            ));
        }
        Ok(false)
    }

    /// Like `sheet`; with a sink, each cell (with its formula) goes to it instead of the rows, which stay empty.
    fn sheet_with(
        &self,
        part: &str,
        sheet_name: &str,
        budget: &mut Budget,
        mut sink: Option<&mut dyn FnMut(CellOut)>,
    ) -> Result<SheetRows> {
        // A plain read streams the sheet's XML from the zip in chunks; the expanded part is never held whole.
        // Marks look at the whole text, and with formulas or a sink the read has effects that a second read
        // (when the part turns out to need the whole-text path) would repeat: those read the text whole.
        let tee = sink.is_none() && self.tee.is_some();
        let mut scanned = None;
        if sink.is_none() && !self.marks && !self.formulas {
            let mark = budget.mark();
            let got = self.pkg.stream_xml(part, |r| {
                let mut st = Scan::new(None, tee);
                let mut events = BufEvents {
                    reader: NsReader::from_reader(r),
                    buf: Vec::with_capacity(1024),
                };
                let stopped = self.scan(&mut events, &mut st, budget, &mut sink)?;
                Ok((st, stopped))
            })?;
            match got {
                Some(done) => scanned = Some(done),
                // Read again whole: what the streamed read took is given back.
                None => budget.rewind(mark),
            }
        }
        let (st, stopped) = match scanned {
            Some(done) => done,
            None => {
                let src = self.pkg.text(part)?;
                let msink: Option<MarkSink> = (self.marks && sink.is_none()).then(|| MarkSink {
                    cells: FxHashMap::default(),
                    raw: FxHashMap::default(),
                    want_raw: src.contains("<conditionalFormatting")
                        || src.contains("<dataValidation"),
                    raw_full: false,
                    links: Vec::new(),
                    dvs: Vec::new(),
                    cfs: Vec::new(),
                    cf_sqref: String::new(),
                });
                let mut st = Scan::new(msink, tee);
                let stopped = self.scan(
                    &mut SliceEvents(NsReader::from_str(&src)),
                    &mut st,
                    budget,
                    &mut sink,
                )?;
                // Every cell is in the grid now: the sheet's XML goes before the table is built from it, which
                // keeps the memory of a large sheet (one per thread when sheets are read at once) to the cells.
                drop(src);
                (st, stopped)
            }
        };
        if stopped {
            return Ok((Vec::new(), Vec::new(), false, false, SheetExtra::default()));
        }
        let Scan {
            mut grid,
            hidden_rows,
            hidden_cols,
            rtl,
            merges,
            cut,
            raw_formulas,
            msink,
            tee_cells,
            ..
        } = st;
        self.pkg.check_time()?;
        for r in &hidden_rows {
            grid.remove(r);
        }
        // Later cells in the same position win (like a dict); keep column order.
        for cells in grid.values_mut() {
            // Most rows are written in column order with no column twice: nothing to do then.
            if cells.windows(2).all(|w| matches!(w, [a, b] if a.0 < b.0))
                && (hidden_cols.is_empty() || !cells.iter().any(|(c, _)| hidden_cols.contains(c)))
            {
                continue;
            }
            cells.sort_by_key(|(c, _)| *c); // stable: equal columns keep document order
            let mut out: Vec<(i64, String)> = Vec::with_capacity(cells.len());
            for (c, v) in cells.drain(..) {
                if hidden_cols.contains(&c) {
                    continue;
                }
                match out.last_mut() {
                    Some(last) if last.0 == c => last.1 = v,
                    _ => out.push((c, v)),
                }
            }
            *cells = out;
        }
        let mut rows_idx: Vec<i64> = grid
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(r, _)| *r)
            .collect();
        if rows_idx.is_empty() {
            return Ok((Vec::new(), Vec::new(), rtl, cut, SheetExtra::default()));
        }
        rows_idx.sort_unstable();
        // Only columns that hold a value anywhere on the sheet (sparse sheets stay small), and never a grid bigger
        // than the cell budget: a few cells scattered over XFD1048576 must not become a huge table.
        let mut used: Vec<i64> = rows_idx
            .iter()
            .flat_map(|r| grid.get(r).into_iter().flatten().map(|(c, _)| *c))
            .collect();
        used.sort_unstable();
        used.dedup();
        if (rows_idx.len() as u128) * (used.len() as u128) > 4 * self.pkg.limits.max_cells as u128 {
            return Err(too_large(format!(
                "Sheet is too sparse to tabulate ({} rows x {} columns)",
                group(rows_idx.len() as u64),
                group(used.len() as u64)
            )));
        }
        // The padded table is memory too: its empty slots are charged to the workbook's cell limit, so many
        // small sheets cannot add up to a huge allocation.
        let real: i64 = rows_idx
            .iter()
            .map(|r| grid.get(r).map_or(0, |c| c.len() as i64))
            .sum();
        let padded = (rows_idx.len() as i64).saturating_mul(used.len() as i64);
        // Up to four slots per cell is ordinary layout and costs nothing extra: those cells were charged.
        if padded > real.saturating_mul(4) && !budget.take_n(padded - real) {
            return Err(too_large(format!(
                "Sheet is too sparse to tabulate ({} rows x {} columns)",
                group(rows_idx.len() as u64),
                group(used.len() as u64)
            )));
        }
        let pos: FxHashMap<i64, usize> = used.iter().enumerate().map(|(i, c)| (*c, i)).collect();
        let mut out: Vec<Option<Vec<String>>> = Vec::with_capacity(rows_idx.len());
        // Walk only the rows that hold values (row numbers come from the file and can be huge). A gap
        // between two of them is a blank row (a table separator) unless every row in it is hidden.
        let mut hidden_sorted: Vec<i64> = hidden_rows.iter().copied().collect();
        hidden_sorted.sort_unstable();
        let hidden_between = |a: i64, b: i64| -> u64 {
            // hidden rows strictly between a and b
            let lo = hidden_sorted.partition_point(|&h| h <= a);
            let hi = hidden_sorted.partition_point(|&h| h < b);
            hi.saturating_sub(lo) as u64
        };
        let mut out_of: Vec<usize> = Vec::with_capacity(rows_idx.len());
        let mut prev_row: Option<i64> = None;
        for &r in &rows_idx {
            if let Some(p) = prev_row {
                let gap = (r as i128 - p as i128 - 1).max(0) as u128;
                if gap > hidden_between(p, r) as u128 {
                    out.push(None); // blank row: table separator
                }
            }
            let mut line = vec![String::new(); used.len()];
            // The row leaves the grid as it goes into the table: its memory is freed as the table grows.
            if let Some(cells) = grid.remove(&r) {
                for (c, v) in cells {
                    if let Some(slot) = pos.get(&c).and_then(|&j| line.get_mut(j)) {
                        *slot = v;
                    }
                }
            }
            out_of.push(out.len());
            out.push(Some(line));
            prev_row = Some(r);
        }
        let spans = merged_spans(&merges, &rows_idx, &out_of, &used);
        let extra = match msink {
            Some(ms) => self.sheet_extra(part, sheet_name, ms, (&rows_idx, &out_of, &used))?,
            None => SheetExtra::default(),
        };
        let mut extra = extra;
        if !raw_formulas.is_empty() {
            let at = |r: i64, c: i64| -> Option<(usize, usize)> {
                let ri = rows_idx.binary_search(&r).ok()?;
                Some((*out_of.get(ri)?, used.binary_search(&c).ok()?))
            };
            for (pos, text) in self.expand_formulas(&raw_formulas, &|r, c| at(r, c).is_some())? {
                if let Some(pos) = at(pos.0, pos.1) {
                    extra.cells.entry(pos).or_default().more_mut().formula = Some(text);
                }
            }
        }
        if let (Some(cells), Some(tee)) = (tee_cells, &self.tee) {
            if let Ok(mut t) = tee.lock() {
                // Past the cell limit the addresses are read the long way anyway: keep nothing.
                let seen: u64 =
                    t.handed + t.sheets.iter().map(|(_, c)| c.len() as u64).sum::<u64>();
                if t.unsure || seen + cells.len() as u64 > self.pkg.limits.max_cells {
                    t.unsure = true;
                    t.sheets.clear();
                } else {
                    t.sheets.push((sheet_name.to_string(), cells));
                }
            }
        }
        Ok((out, spans, rtl, cut, extra))
    }

    /// Count a formula's text against the workbook's formula limit; false (and the cut flag) when it is longer
    /// than Excel allows or the limit is used up.
    fn keep_formula_bytes(&self, text: &str) -> bool {
        // Excel's longest formula is 8,192 characters; a byte is at most 4 of them.
        if text.len() > 4 * MAX_FORMULA_CHARS || text.chars().count() > MAX_FORMULA_CHARS {
            self.formulas_cut.store(true, Ordering::Relaxed);
            return false;
        }
        let max = self.pkg.limits.max_formula_mb.saturating_mul(1024 * 1024);
        let used = self
            .formula_bytes
            .fetch_add(text.len() as u64 + 1, Ordering::Relaxed);
        if used.saturating_add(text.len() as u64) > max {
            self.formulas_cut.store(true, Ordering::Relaxed);
            return false;
        }
        true
    }

    /// The formulas as the formula bar shows them, by cell: shared formulas expanded to each cell (references
    /// shifted), array formulas in braces (dynamic arrays bare), `_xlfn.` and `_xlws.` prefixes removed. Only
    /// the cells `wanted` (those in the output) are expanded, and what is expanded counts against the limit.
    fn expand_formulas(
        &self,
        raw: &[RawFormula],
        wanted: &dyn Fn(i64, i64) -> bool,
    ) -> Result<Vec<((i64, i64), String)>> {
        let mut shared: HashMap<&str, String> = HashMap::new();
        let mut out = Vec::new();
        for (n, f) in raw.iter().enumerate() {
            if n % 256 == 0 && self.pkg.over_time() {
                return Err(timeout());
            }
            let (Ok(r), Ok(c)) = (u32::try_from(f.row + 1), u32::try_from(f.col + 1)) else {
                continue;
            };
            if !f.text.is_empty() {
                if let Some(si) = f.si.as_deref() {
                    shared.insert(si, to_relative(&f.text, r, c));
                }
            }
            if !wanted(f.row, f.col) {
                continue;
            }
            let text = if f.text.is_empty() {
                // A cell that shares the master's formula.
                let Some(rel) = f.si.as_deref().and_then(|si| shared.get(si)) else {
                    continue;
                };
                to_a1(rel, r, c)
            } else {
                f.text.clone()
            };
            let text = strip_prefixes(text.trim_start_matches('='));
            let text = if f.array && !f.dynamic {
                format!("{{={text}}}")
            } else {
                format!("={text}")
            };
            if f.text.is_empty() && !self.keep_formula_bytes(&text) {
                // An expanded copy; the first cell's own text was counted when it was read.
                break;
            }
            out.push(((f.row, f.col), text));
        }
        Ok(out)
    }

    /// The cells of a sheet that a dropdown list points to, read at most once per workbook. The read is charged to
    /// a cell allowance of its own (the workbook's cell limit) and stops at the deadline; running out of cells
    /// keeps what was read and says so (`lists_cut`). None when the workbook has no such sheet.
    fn list_sheet(&self, sheet: &str) -> Option<Arc<ListCells>> {
        let mut cache = self.list_cache.lock().ok()?;
        if let Some(c) = cache.get(&sheet.to_lowercase()) {
            return c.clone();
        }
        let found = (|| {
            let part = &self
                .sheet_parts
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(sheet))?
                .1;
            if !self.pkg.has(part) || part.ends_with(".bin") {
                return None;
            }
            let mut cells = ListCells::new();
            let mut sink = |o: CellOut| {
                if has_text(&o.value) {
                    cells.insert((o.row, o.col), o.value);
                }
            };
            let mut left = self.list_cells_left.load(Ordering::Relaxed);
            let res = self.sheet_with(part, sheet, &mut Budget::Left(&mut left), Some(&mut sink));
            self.list_cells_left.store(left, Ordering::Relaxed);
            match res {
                Ok((_, _, _, cut, _)) => {
                    if cut {
                        self.lists_cut.store(true, Ordering::Relaxed);
                    }
                }
                Err(_) => return None,
            }
            Some(Arc::new(cells))
        })();
        cache.insert(sheet.to_lowercase(), found.clone());
        found
    }

    /// The displayed values of a range on another sheet, row by row: the first 100 and how many more there are.
    /// None when the workbook has no such sheet.
    fn range_values(&self, sheet: &str, (r0, c0, r1, c1): (i64, i64, i64, i64)) -> marks::Listed {
        let cells = self.list_sheet(sheet)?;
        let mut values = Vec::new();
        let mut more = 0usize;
        // Only the rows of the range are walked; the first values are kept and the rest only counted.
        for (&(_, c), v) in cells.range((r0, i64::MIN)..=(r1, i64::MAX)) {
            if c < c0 || c > c1 {
                continue;
            }
            if values.len() < marks::MAX_OTHER_OPTIONS {
                values.push(v.clone());
            } else {
                more += 1;
            }
        }
        Some((values, more))
    }

    /// What the sheet's formatting and annotations add (`Options::marks`): cell marks at their place in the rows,
    /// and the note blocks that follow the sheet.
    fn sheet_extra(
        &self,
        part: &str,
        sheet_name: &str,
        mut ms: MarkSink,
        (rows_idx, out_of, used): (&[i64], &[usize], &[i64]),
    ) -> Result<SheetExtra> {
        let mut blocks = Vec::new();
        if !ms.links.is_empty() {
            let rels = self.pkg.rels(part)?;
            let external = |rid: &str| {
                rels.get(rid)
                    .filter(|r| r.external)
                    .and_then(|r| crate::util::safe_url(&r.target))
            };
            for (cell, url) in marks::link_cells(&ms.links, external) {
                ms.cells.entry(cell).or_default().more_mut().link = Some(url);
            }
        }
        if !ms.cfs.is_empty() {
            let done = marks::conditional(
                std::mem::take(&mut ms.cfs),
                &ms.raw,
                &self.looks.dxf,
                !ms.raw_full,
                &|| self.pkg.over_time(),
            );
            for (cell, (look, rule)) in done.cells {
                let m = ms.cells.entry(cell).or_default();
                if look.fill.is_some() {
                    m.fill = look.fill;
                }
                if look.color.is_some() {
                    m.color = look.color;
                }
                m.more_mut().rule = Some(rule);
            }
            for (range, rule) in done.listed {
                blocks.push(Block::annotation(
                    Kind::Note,
                    format!("Conditional formatting {range}: {rule}"),
                    Extra::Format { range, rule },
                ));
            }
        }
        let found = std::cell::RefCell::new(HashMap::new());
        let name = |n: &str| self.defined.get(&n.to_lowercase()).cloned();
        let mut range = |sheet: &str, r: (i64, i64, i64, i64)| {
            found
                .borrow_mut()
                .entry((sheet.to_lowercase(), r))
                .or_insert_with(|| {
                    // The cap is for the whole workbook, not for one sheet's lists.
                    (self.lists_looked.fetch_add(1, Ordering::Relaxed) < marks::MAX_OTHER_LISTS)
                        .then(|| self.range_values(sheet, r))
                        .flatten()
                })
                .clone()
        };
        let mut lookup = marks::Lookup {
            name: &name,
            range: &mut range,
        };
        blocks.extend(marks::validations(
            self.pkg,
            &ms.dvs,
            &ms.raw,
            sheet_name,
            &mut lookup,
        ));
        let notes = marks::comments(self.pkg, part, &self.people)?;
        let label_of = |id: &Option<String>| -> Option<String> {
            let id = id.as_ref()?;
            notes
                .iter()
                .position(|n| n.id.as_ref() == Some(id))
                .map(|i| format!("c{}", i + 1))
        };
        for (i, n) in notes.iter().enumerate() {
            let label = format!("c{}", i + 1);
            if let Some((r, c, _, _)) = merge_ref(&n.cell) {
                ms.cells
                    .entry((r, c))
                    .or_default()
                    .more_mut()
                    .comments
                    .push(label.clone());
            }
            let mut shown = n.cell.clone();
            if let Some(a) = &n.author {
                shown.push_str(&format!(" {a}"));
            }
            if let Some(d) = &n.date {
                shown.push_str(&format!(" ({})", d.split('T').next().unwrap_or(d)));
            }
            shown.push_str(&format!(": {}", n.text.replace('\n', " ")));
            let mut b = Block::annotation(
                Kind::Footnote,
                shown,
                Extra::Comment(Comment {
                    label: label.clone(),
                    author: n.author.clone(),
                    date: n.date.clone(),
                    text: n.text.clone(),
                    anchor: None,
                    cell: Some(n.cell.clone()),
                    reply_to: label_of(&n.parent),
                }),
            );
            b.label = Some(label);
            blocks.push(b);
        }
        let mut cells = FxHashMap::with_capacity_and_hasher(ms.cells.len(), Default::default());
        for ((r, c), m) in ms.cells {
            let (Ok(ri), Ok(ci)) = (rows_idx.binary_search(&r), used.binary_search(&c)) else {
                continue;
            };
            if let Some(&orow) = out_of.get(ri) {
                cells.insert((orow, ci), m);
            }
        }
        Ok(SheetExtra { cells, blocks })
    }

    /// An element ended: finish a cell (value into the grid) or a row.
    fn close(
        &self,
        kind: El,
        row: &mut Option<(i64, bool, i64)>,
        cell: &mut Cell,
        grid: &mut FxHashMap<i64, Vec<(i64, String)>>,
        budget: &mut Budget,
        (hidden_cols, tee, sink, cut, msink, formulas): CloseExtras<'_, '_>,
    ) {
        match kind {
            El::F => cell.f_done = true,
            El::V => cell.v_done = true,
            El::Is => cell.is_done = true,
            El::Cell => {
                let Some((r, hidden, next_col)) = row.as_mut() else {
                    return;
                };
                let cc = if cell.col >= 0 { cell.col } else { *next_col };
                *next_col = cc + 1;
                if *hidden {
                    return;
                }
                let val = self.value(cell);
                if let Some(tee) = tee {
                    if (cell.has_f || !val.is_empty()) && !hidden_cols.contains(&cc) {
                        tee.push(TeeCell {
                            at: u32::try_from(*r + 1).ok().zip(u32::try_from(cc + 1).ok()),
                            value: val.clone(),
                            formula: cell.has_f.then(|| strip(&cell.f).into()),
                            shared: cell.f_si.is_some(),
                        });
                    }
                }
                if let Some(sink) = sink {
                    let formula = cell
                        .has_f
                        .then(|| (strip(&cell.f).to_string(), cell.f_si.take()));
                    if (val.is_empty() && formula.is_none()) || hidden_cols.contains(&cc) {
                        return;
                    }
                    if !budget.take() {
                        *cut = true;
                        return;
                    }
                    sink(CellOut {
                        row: *r,
                        col: cc,
                        value: val,
                        formula,
                    });
                    return;
                }
                let formula_cell = self.formulas && cell.has_f && !hidden_cols.contains(&cc);
                if !val.is_empty() || formula_cell {
                    // Formula-only cells count against the cell limit too.
                    if !budget.take() {
                        // Over the cell limit: the rest of the workbook is cut off (and said so).
                        *cut = true;
                        return;
                    }
                    if formula_cell && !*cut {
                        let text = strip(&cell.f);
                        if self.keep_formula_bytes(text) {
                            formulas.push(RawFormula {
                                row: *r,
                                col: cc,
                                text: text.to_string(),
                                si: cell.f_si.take(),
                                array: cell.f_array,
                                dynamic: cell.cm,
                            });
                        }
                    }
                }
                if !val.is_empty() || (formula_cell && !*cut) {
                    if let Some(ms) = msink.as_mut().filter(|_| !val.is_empty()) {
                        ms.cell(&self.looks, *r, cc, cell, &val);
                    }
                    let hint = cell.row_hint;
                    grid.entry(*r)
                        .or_insert_with(|| Vec::with_capacity(hint))
                        .push((cc, val));
                }
            }
            El::Row => {
                if let Some(cells) = row.take().and_then(|(r, _, _)| grid.get(&r)) {
                    cell.row_hint = cells.len();
                }
            }
            _ => {}
        }
    }

    /// Pages, and warnings (cells cut off at the limit). `wb` is the parsed main part.
    pub fn pages(mut self, wb: &roxmltree::Document) -> Result<(Vec<Page>, Vec<String>)> {
        Ok(self.pages_mut(wb, None)?.unwrap_or_default())
    }

    /// Like [`Xlsx::pages_with_cells`], but each page is handed to `each` with its sheet's cells as soon as the
    /// sheet is read, and not kept: the whole workbook is never in memory at once. Needs the cell tee and
    /// sheets read one after another. `Ok(None)` before any sheet is read when the cells could not be told
    /// apart by sheet (a hidden sheet left out, two sheets with one name); otherwise the warnings, and whether
    /// the cells handed over are what `read_cells` gives (false: it would refuse the workbook, which is over
    /// the cell or formula limit, and every sheet's cells are to be dropped).
    pub fn pages_each(
        mut self,
        wb: &roxmltree::Document,
        each: &mut dyn FnMut(Page, Option<crate::cells::SheetCells>),
    ) -> Result<Option<(Vec<String>, bool)>> {
        if self.parallel || self.marks || self.tee.is_none() {
            return Ok(None);
        }
        let Some((_, warnings)) = self.pages_mut(wb, Some(each))? else {
            return Ok(None);
        };
        let cells = self
            .tee
            .take()
            .and_then(|t| t.into_inner().ok())
            .is_some_and(|t| !t.unsure);
        Ok(Some((warnings, cells)))
    }

    /// Like [`Xlsx::pages`], and the cells of the sheets as `read_cells` gives them when the read could
    /// keep them (see [`Xlsx::with_cell_tee`]; `None` when it could not, or asked not to).
    pub fn pages_with_cells(mut self, wb: &roxmltree::Document) -> Result<PagesAndCells> {
        let (pages, warnings) = self.pages_mut(wb, None)?.unwrap_or_default();
        let cells = self
            .tee
            .take()
            .and_then(|t| t.into_inner().ok())
            .and_then(|t| t.finish(&self.pkg.limits));
        Ok((pages, warnings, cells))
    }

    /// The pages and warnings; with `each`, every page goes to it instead (see [`Xlsx::pages_each`]), and
    /// `None` when that cannot be done.
    fn pages_mut(
        &mut self,
        wb: &roxmltree::Document,
        mut each: Option<&mut dyn FnMut(Page, Option<crate::cells::SheetCells>)>,
    ) -> Result<Option<(Vec<Page>, Vec<String>)>> {
        self.load()?;
        let root = wb.root_element();
        self.date1904 = child(root, S, "workbookPr")
            .is_some_and(|p| matches!(p.attribute("date1904"), Some("1" | "true")));
        let mut entries: Vec<(String, String)> = Vec::new();
        if let Some(sheets) = child(root, S, "sheets") {
            for sh in kids(sheets) {
                if self.marks {
                    if let Some(rel) = attr(sh, R, "id").and_then(|rid| self.rels.get(rid)) {
                        if !rel.external {
                            self.sheet_parts.push((
                                sh.attribute("name").unwrap_or("").to_string(),
                                rel.target.clone(),
                            ));
                        }
                    }
                }
                if !self.hidden
                    && sh
                        .attribute("state")
                        .filter(|s| !s.is_empty())
                        .unwrap_or("visible")
                        != "visible"
                {
                    if let Some(Ok(mut t)) = self.tee.as_ref().map(|t| t.lock()) {
                        t.unsure = true;
                    }
                    continue;
                }
                if let Some(rel) = attr(sh, R, "id").and_then(|rid| self.rels.get(rid)) {
                    if !rel.external {
                        if let Some(Ok(mut t)) = self.tee.as_ref().map(|t| t.lock()) {
                            let hidden =
                                matches!(sh.attribute("state"), Some("hidden" | "veryHidden"));
                            t.states
                                .push((sh.attribute("name").unwrap_or("").to_string(), hidden));
                        }
                        entries.push((
                            sh.attribute("name").unwrap_or("").to_string(),
                            rel.target.clone(),
                        ));
                    }
                }
            }
        }
        if self.marks {
            // Names that stand for a list on a sheet; a name for the whole workbook wins over one for a sheet.
            if let Some(names) = child(root, S, "definedNames") {
                for local in [false, true] {
                    for n in kids(names).filter(|n| n.attribute("localSheetId").is_some() == local)
                    {
                        if let Some(name) = n.attribute("name") {
                            self.defined.entry(name.to_lowercase()).or_insert_with(|| {
                                strip(text(n)).trim_start_matches('=').to_string()
                            });
                        }
                    }
                }
            }
        }
        if entries.len() as u64 > self.pkg.limits.max_pages {
            return Err(too_large(format!(
                "Workbook has {} sheets; limit is {}",
                entries.len(),
                self.pkg.limits.max_pages
            )));
        }
        if each.is_some() {
            let unsure = self
                .tee
                .as_ref()
                .and_then(|t| t.lock().ok().map(|t| t.unsure))
                .unwrap_or(true);
            let mut names = std::collections::HashSet::new();
            if unsure || !entries.iter().all(|(n, _)| names.insert(n.as_str())) {
                return Ok(None);
            }
        }
        let max = self.pkg.limits.max_cells as i64;
        // Sheets read at once that can be used as they are, then the rest one sheet after another.
        let mut outs = if each.is_some() {
            Vec::new()
        } else {
            self.sheets_at_once(&entries)?
        };
        let mut cells_left = max - outs.iter().map(|(_, used)| used).sum::<i64>();
        let mut cut_before = false;
        let mut handed = 0usize;
        let mut sheet_warnings = Vec::new();
        for (i, (name, part)) in entries.iter().enumerate().skip(outs.len()) {
            let out =
                self.sheet_blocks(name, part, &mut Budget::Left(&mut cells_left), cut_before)?;
            // Only the first sheet that reaches the cell limit says so.
            cut_before |= out.1.is_some();
            if let Some(f) = each.as_mut() {
                let (blocks, warning) = out;
                sheet_warnings.extend(warning);
                let cells = self
                    .tee
                    .as_ref()
                    .and_then(|t| t.lock().ok())
                    .and_then(|mut t| t.take_sheet(i, name, &self.pkg.limits));
                if let Some(blocks) = blocks {
                    handed += 1;
                    f(
                        Page {
                            number: handed,
                            title: Some(name.clone()),
                            blocks,
                        },
                        cells,
                    );
                }
                continue;
            }
            outs.push((out, 0));
        }
        let mut pages = Vec::new();
        let mut warnings = Vec::new();
        if self.lists_cut.load(Ordering::Relaxed) {
            warnings.push(
                "Some dropdown lists on other sheets were not read in full: the cell limit was reached."
                    .to_string(),
            );
        }
        if self.formulas_cut.load(Ordering::Relaxed) {
            warnings.push(
                "Some formulas are not shown: the formula size limit was reached or a formula is longer than 8,192 characters."
                    .to_string(),
            );
        }
        let mut comments = 0usize;
        for ((name, _), ((blocks, warning), _)) in entries.into_iter().zip(outs) {
            warnings.extend(warning);
            if let Some(mut blocks) = blocks {
                if self.marks {
                    renumber_comments(&mut blocks, &mut comments);
                }
                pages.push(Page {
                    number: pages.len() + 1,
                    title: Some(name),
                    blocks,
                });
            }
        }
        warnings.extend(sheet_warnings);
        Ok(Some((pages, warnings)))
    }

    /// The first sheets of a large workbook, read at once (a sheet per thread), with the cells each took:
    /// exactly what reading them one after another gives. That is every sheet unless the workbook has more
    /// cells than the limit (where cells are cut off depends on the order) or a sheet fails; the caller reads
    /// the remaining sheets in order. Small workbooks, or parallel reading turned off: no sheets.
    #[cfg(feature = "parallel")]
    fn sheets_at_once(&self, entries: &[(String, String)]) -> Result<Vec<(SheetOut, i64)>> {
        use rayon::prelude::*;
        use std::sync::atomic::AtomicUsize;
        let max = self.pkg.limits.max_cells as i64;
        if !self.parallel || entries.len() < 2 || max <= 0 || rayon::current_num_threads() < 2 {
            return Ok(Vec::new());
        }
        // The parts the sheets read: their sheet XML and drawing. Errors are left for the sheet-by-sheet
        // read, which reports them in order.
        let mut parts = std::collections::HashSet::new();
        let mut bytes: u64 = 0;
        for (_, part) in entries {
            let drawing = self.pkg.rel_of_type(part, "drawing").ok().flatten();
            for p in std::iter::once(part.as_str()).chain(drawing.as_deref()) {
                // A part listed twice (several sheets on one part, a hostile file) would be expanded by
                // several threads at once, beyond what the limit on the expanded package allows: such
                // workbooks are read one sheet after another.
                if !parts.insert(p.to_lowercase()) {
                    return Ok(Vec::new());
                }
                bytes = bytes.saturating_add(self.pkg.size(p));
            }
        }
        // Distinct parts expand to at most the package's checked total; this keeps the bytes being read at
        // once within the limit even if that check ever changes.
        let cap = self
            .pkg
            .limits
            .max_uncompressed_mb
            .saturating_mul(1024 * 1024);
        if bytes < PARALLEL_MIN_BYTES || bytes > cap {
            return Ok(Vec::new());
        }
        let taken = AtomicI64::new(0);
        let over = AtomicBool::new(false);
        // Sheets are handed out in order, so that when the cells run out the sheets before the cut-off
        // point are the ones already read.
        let next = AtomicUsize::new(0);
        let workers = rayon::current_num_threads().min(entries.len());
        let done: Vec<Vec<(usize, SheetRun)>> = (0..workers)
            .into_par_iter()
            .map(|_| {
                let mut done = Vec::new();
                while !over.load(Ordering::Relaxed) {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((name, part)) = entries.get(i) else {
                        break;
                    };
                    let mut budget = Budget::Shared {
                        taken: &taken,
                        max,
                        over: &over,
                        mine: 0,
                        pending: 0,
                        stopped: false,
                    };
                    let out = self.sheet_blocks(name, part, &mut budget, false);
                    budget.settle();
                    if let Budget::Shared { mine, stopped, .. } = budget {
                        done.push((i, (out, mine, stopped)));
                    }
                }
                done
            })
            .collect();
        let mut results: Vec<Option<SheetRun>> = entries.iter().map(|_| None).collect();
        for (i, r) in done.into_iter().flatten() {
            if let Some(slot) = results.get_mut(i) {
                *slot = Some(r);
            }
        }
        let over = over.load(Ordering::Relaxed);
        let mut outs = Vec::with_capacity(results.len());
        let mut used = 0i64;
        // Sheets never started end the run.
        for (out, mine, stopped) in results.into_iter().map_while(|r| r) {
            match out {
                // Read in full and within the limit counting the sheets before it: as in order.
                Ok(out) if !stopped && used + mine <= max => {
                    used += mine;
                    outs.push((out, mine));
                }
                // Nothing was cut off, so the error is the one reading in order meets first.
                Err(e) if !over => return Err(e),
                _ => break,
            }
        }
        Ok(outs)
    }

    #[cfg(not(feature = "parallel"))]
    fn sheets_at_once(&self, _entries: &[(String, String)]) -> Result<Vec<(SheetOut, i64)>> {
        Ok(Vec::new())
    }

    /// One sheet's blocks (None for a skipped or empty sheet) and, when its cells reach the limit first
    /// (`cut_before`: an earlier sheet did), the warning that says so.
    fn sheet_blocks(
        &self,
        name: &str,
        part: &str,
        budget: &mut Budget,
        cut_before: bool,
    ) -> Result<SheetOut> {
        self.pkg.check_time()?;
        if !self.pkg.has(part) || part.ends_with(".bin") {
            return Ok((None, None));
        }
        let (rows, spans, rtl, cut, extra) = self.sheet(part, name, budget)?;
        if matches!(budget, Budget::Shared { stopped: true, .. }) {
            return Ok((None, None)); // not used
        }
        let mut blocks =
            vec![Block::text(Kind::Heading, name, Some(rtl_text(name) || rtl)).with_level(2)];
        blocks.extend(rows_blocks_marked(rows, &spans, rtl, extra.cells));
        let mut warning = None;
        if cut && !cut_before {
            let msg = format!(
                "This workbook has more than {} non-empty cells; the cells after that are not shown.",
                group(self.pkg.limits.max_cells)
            );
            blocks.push(Block::text(
                Kind::Paragraph,
                format!("Note: {msg}"),
                Some(false),
            ));
            warning = Some(format!(
                "Sheet \"{name}\": {msg} Raise the cell limit to read them."
            ));
        }
        if let Some(drawing) = self.pkg.rel_of_type(part, "drawing")? {
            if self.pkg.has(&drawing) {
                // Text boxes and shapes drawn over the sheet.
                let dsrc = self.pkg.text(&drawing)?;
                let ddoc = parse_xml(&dsrc)?;
                // Connector diagrams: the shapes they take are not read again as text boxes.
                let mut taken: std::collections::HashSet<usize> = std::collections::HashSet::new();
                if self.diagrams != crate::DiagramMode::Off {
                    let (shapes, lines) =
                        crate::diagram::xlsx::collect(ddoc.root_element(), &|| {
                            self.pkg.over_time()
                        });
                    let page = crate::diagram::docx::page_of(&shapes);
                    for b in
                        crate::diagram::resolve::build(&shapes, &lines, page, self.diagrams, rtl)
                    {
                        let r = b.diagram.nodes.iter().filter(|n| n.rtl).count() * 2
                            > b.diagram.nodes.len();
                        let text = crate::diagram::render::lines(&b.diagram, r).join("\n");
                        blocks.push(Block::diagram(text, r, b.diagram));
                        taken.extend(b.consumed);
                    }
                }
                for sp in iter(ddoc.root(), XDR, "sp") {
                    if taken.contains(&sp.id().get_usize()) {
                        continue;
                    }
                    if let Some(tb) = child(sp, XDR, "txBody") {
                        for para in iter(tb, A, "p") {
                            let t = join_text(para, A, "t");
                            let t = strip(&t);
                            if !t.is_empty() {
                                blocks.push(Block::text(Kind::Paragraph, t, None));
                            }
                        }
                    }
                }
                if self.marks {
                    for pic in iter(ddoc.root(), XDR, "pic") {
                        let alt = child(pic, XDR, "nvPicPr")
                            .and_then(|n| child(n, XDR, "cNvPr"))
                            .and_then(|c| c.attribute("descr"))
                            .map(str::trim)
                            .filter(|a| !a.is_empty());
                        if let Some(alt) = alt {
                            blocks.push(Block::picture_alt(alt.to_string()));
                        }
                    }
                }
                // Charts drawn over the sheet, as their cached data.
                let drels = self.pkg.rels(&drawing)?;
                // Many frames can point at one chart part: it is read once.
                let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
                for gf in iter(ddoc.root(), XDR, "graphicFrame") {
                    let Some(c) = find_desc(gf, C, "chart") else {
                        continue;
                    };
                    if let Some(rel) = attr(c, R, "id").and_then(|rid| drels.get(rid)) {
                        if !seen.insert(rel.target.clone()) {
                            continue;
                        }
                        if let Ok(Some(b)) = chart(self.pkg, &rel.target) {
                            blocks.push(b);
                        }
                    }
                }
            }
        }
        blocks.extend(extra.blocks);
        // Empty sheets are skipped.
        Ok((Some(blocks).filter(|b| b.len() > 1), warning))
    }
}

/// Comment labels are numbered per sheet while the sheet is read; make them run on through the workbook, so that a
/// Markdown footnote label means one comment.
fn renumber_comments(blocks: &mut [Block], next: &mut usize) {
    let mut map: HashMap<String, String> = HashMap::new();
    for b in blocks.iter() {
        if let Some(c) = b.comment() {
            *next += 1;
            map.insert(c.label.clone(), format!("c{next}"));
        }
    }
    if map.is_empty() {
        return;
    }
    let new = |l: &String| map.get(l).cloned().unwrap_or_else(|| l.clone());
    for b in blocks.iter_mut() {
        for c in &mut b.cell_marks {
            if let Some(m) = c.more.as_mut() {
                m.comments = m.comments.iter().map(&new).collect();
            }
        }
        if let Some(l) = &mut b.label {
            if b.extra.is_some() {
                *l = new(l);
            }
        }
        if let Some(Extra::Comment(c)) = b.extra.as_deref_mut() {
            c.label = new(&c.label);
            c.reply_to = c.reply_to.as_ref().map(&new);
        }
    }
}

/// The blocks of a sheet's rows (None: a blank row): runs of non-blank rows become paragraphs and tables, and a
/// header row that a blank row separates from its data is put back. `spans` are the merged cells, in positions
/// of `rows`. The .xlsx and .xls readers share this.
pub(crate) fn rows_blocks(rows: Vec<Option<Vec<String>>>, spans: &[Span], rtl: bool) -> Vec<Block> {
    rows_blocks_marked(rows, spans, rtl, FxHashMap::default())
}

/// [`rows_blocks`] with cell marks, by position in `rows` and column of the row.
pub(crate) fn rows_blocks_marked(
    rows: Vec<Option<Vec<String>>>,
    spans: &[Span],
    rtl: bool,
    cells: FxHashMap<(usize, usize), Mk>,
) -> Vec<Block> {
    // Runs of non-blank rows with the position of each row in `rows`.
    type Run = (Vec<Vec<String>>, Vec<usize>);
    let mut runs: Vec<Run> = Vec::new();
    let mut run: Run = (Vec::new(), Vec::new());
    for (i, row) in rows
        .into_iter()
        .map(Some)
        .chain(std::iter::once(None))
        .enumerate()
    {
        match row.flatten() {
            Some(r) => {
                run.0.push(r);
                run.1.push(i);
            }
            None => {
                if !run.0.is_empty() {
                    runs.push(std::mem::take(&mut run));
                }
            }
        }
    }
    let mut header: Option<(Vec<String>, usize)> = None;
    let mut groups: Vec<Run> = Vec::new();
    let mut runs = runs.into_iter().peekable();
    while let Some(mut seg) = runs.next() {
        if let Some((h, at)) = header.take() {
            seg.0.insert(0, h);
            seg.1.insert(0, at);
        }
        if runs
            .peek()
            .is_some_and(|next| is_detached_header(&seg.0, &next.0))
        {
            // A detached header is a one-row segment: move that row onto the next segment.
            if let (Some(h), Some(at)) = (seg.0.pop(), seg.1.pop()) {
                header = Some((h, at));
            }
            continue;
        }
        groups.push(seg);
    }
    // Each span goes to the group that holds its first row.
    let mut group_of: FxHashMap<usize, usize> = FxHashMap::default();
    if !spans.is_empty() || !cells.is_empty() {
        for (g, (_, at)) in groups.iter().enumerate() {
            for &i in at {
                group_of.insert(i, g);
            }
        }
    }
    let mut local: Vec<Vec<Span>> = vec![Vec::new(); groups.len()];
    for s in spans {
        let Some(&g) = group_of.get(&s.row) else {
            continue;
        };
        let Some(at) = groups.get(g).map(|(_, at)| at) else {
            continue;
        };
        let Ok(pos) = at.binary_search(&s.row) else {
            continue;
        };
        // The rows of the group the span covers, as long as they follow each other.
        let rowspan = at
            .get(pos..)
            .unwrap_or_default()
            .partition_point(|&i| i < s.row.saturating_add(s.rowspan));
        if let Some(l) = local.get_mut(g) {
            l.push(Span {
                row: pos,
                rowspan,
                ..*s
            });
        }
    }
    let mut local_cells: Vec<Vec<CellMark>> = vec![Vec::new(); groups.len()];
    for ((r, c), m) in cells {
        let Some(&g) = group_of.get(&r) else { continue };
        let Some(at) = groups.get(g).map(|(_, at)| at) else {
            continue;
        };
        let Ok(pos) = at.binary_search(&r) else {
            continue;
        };
        if let Some(l) = local_cells.get_mut(g) {
            l.push(m.at(pos, c));
        }
    }
    let mut blocks = Vec::new();
    for (((seg, _), spans), cells) in groups.into_iter().zip(local).zip(local_cells) {
        blocks.extend(segment_blocks(seg, spans, rtl, cells));
    }
    blocks
}

/// A run of non-blank rows: single cells become paragraphs; a title row above a grid is split off.
pub(crate) fn segment_blocks(
    mut seg: Vec<Vec<String>>,
    spans: Vec<Span>,
    rtl: bool,
    cells: Vec<CellMark>,
) -> Vec<Block> {
    let filled = |r: &Vec<String>| r.iter().filter(|c| has_text(c)).count();
    let mut blocks = Vec::new();
    let counts: Vec<usize> = seg.iter().map(filled).collect();
    // suffix_max[i] = widest row from i on
    let mut suffix_max = counts.clone();
    let mut widest = 0;
    for m in suffix_max.iter_mut().rev() {
        widest = widest.max(*m);
        *m = widest;
    }
    let mut start = 0;
    while let (Some(&width), Some(&count), Some(row)) =
        (suffix_max.get(start), counts.get(start), seg.get(start))
    {
        if count == 1 && (seg.len() - start == 1 || width > 1) {
            // count == 1: the row has exactly one cell with text.
            let Some(cell) = row.iter().find(|c| has_text(c)).cloned() else {
                break;
            };
            let r = rtl || rtl_text(&cell);
            blocks.push(Block::text(Kind::Paragraph, cell, Some(r)));
            start += 1;
            continue;
        }
        break;
    }
    let seg: Vec<Vec<String>> = seg.drain(start..).collect();
    // Merged cells of the rows that became paragraphs go; the rest move up.
    let spans: Vec<Span> = spans
        .into_iter()
        .filter(|s| s.row >= start)
        .map(|s| Span {
            row: s.row - start,
            ..s
        })
        .collect();
    let cells: Vec<CellMark> = cells
        .into_iter()
        .filter(|c| c.row >= start)
        .map(|c| CellMark {
            row: c.row - start,
            ..c
        })
        .collect();
    if !seg.is_empty() {
        if counts
            .get(start..)
            .unwrap_or_default()
            .iter()
            .copied()
            .max()
            .unwrap_or(0)
            == 1
        {
            for r in &seg {
                for c in r {
                    if has_text(c) {
                        blocks.push(Block::text(
                            Kind::Paragraph,
                            c.clone(),
                            Some(rtl || rtl_text(c)),
                        ));
                    }
                }
            }
        } else {
            let head = header_rows(&seg, &spans);
            if let Some(t) =
                table_full(seg, spans, if rtl { Some(true) } else { None }, head, cells)
            {
                blocks.push(t);
            }
        }
    }
    blocks
}

/// Header rows of a sheet table (blank rows, which the table drops, are not counted): the first row, and, when
/// it has merged group labels ("Generation at Utility Scale Facilities" over twelve columns), the label rows
/// below it: rows with two or more labels and no numbers, up to the first row that is a section title.
fn header_rows(seg: &[Vec<String>], spans: &[Span]) -> usize {
    let mut rows = seg
        .iter()
        .enumerate()
        .filter(|(_, r)| r.iter().any(|c| has_text(c)));
    let Some((first, _)) = rows.next() else {
        return 1;
    };
    if !spans.iter().any(|s| s.row == first && s.colspan > 1) {
        return 1;
    }
    let mut h = 1;
    for (_, row) in rows.take(4) {
        let labels = row.iter().filter(|c| has_text(c)).count();
        let numeric = row.iter().any(|c| has_text(c) && number_like(c));
        // Labels under merged group labels leave blanks (a group over columns, a label above); a row of
        // labels with no blank is taken as a header only right under the group row, never as a second one.
        let blank = row.iter().any(|c| !has_text(c));
        if labels < 2 || numeric || (!blank && h > 1) {
            break;
        }
        h += 1;
    }
    h
}

/// A cell that shows a number the way a spreadsheet does: `1,781,060`, `393 594`, `12%`, `$5.00`, `(1,200)`,
/// or the marks that stand in for one (`(X)`, `NA`, `-`).
fn number_like(c: &str) -> bool {
    let t = strip(c);
    // A bare year is a column label ("2024"), not data.
    if t.len() == 4 && t.parse::<u32>().is_ok_and(|y| (1800..=2200).contains(&y)) {
        return false;
    }
    if matches!(
        t,
        "(X)" | "X" | "NA" | "N/A" | "NM" | "-" | "\u{2013}" | "\u{2014}" | "..." | "(NA)"
    ) {
        return true;
    }
    let mut digits = 0;
    for ch in t.chars() {
        match ch {
            '0'..='9' => digits += 1,
            ',' | '.' | '%' | '(' | ')' | '+' | '-' | '$' | '\u{20ac}' | '\u{a3}' | '\u{a5}'
            | ' ' | '\u{a0}' | '\u{2009}' | '\u{202f}' => {}
            _ => return false,
        }
    }
    digits > 0
}

/// A lone header row (two or more text labels, no numbers) followed, after blank rows, by a block of data
/// that uses only its columns: one table whose blank row was layout.
pub(crate) fn is_detached_header(head: &[Vec<String>], next: &[Vec<String>]) -> bool {
    let [h] = head else {
        return false;
    };
    if next.is_empty() {
        return false;
    }
    // One pass over the columns: every column the data uses must carry a text label.
    let (mut labels, mut used) = (0usize, 0usize);
    for (j, cell) in h.iter().enumerate() {
        let label = has_text(cell);
        if label {
            if parse_float(cell).is_some() {
                return false;
            }
            labels += 1;
        }
        if next.iter().any(|r| r.get(j).is_some_and(|c| has_text(c))) {
            if !label {
                return false;
            }
            used += 1;
        }
    }
    labels >= 2 && used >= 2
}

/// "A1:C2" or "B3" -> (first row, first column, last row, last column), 0-based; None for a bad reference.
fn merge_ref(r: &str) -> Option<(i64, i64, i64, i64)> {
    let cell = |s: &str| -> Option<(i64, i64)> {
        let col = cell_col(s.as_bytes());
        let digits = s.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        let row: i64 = digits.parse().ok().filter(|r| *r >= 1)?;
        (col >= 0).then_some((row - 1, col))
    };
    let r = r.replace('$', "");
    let (a, b) = r.split_once(':').unwrap_or((r.as_str(), r.as_str()));
    let ((r0, c0), (r1, c1)) = (cell(a)?, cell(b)?);
    Some((r0.min(r1), c0.min(c1), r0.max(r1), c0.max(c1)))
}

/// Merged ranges of a sheet as spans over the table made of its non-empty rows and columns. `rows_idx` are the
/// sheet rows that hold values, `out_of` the position of each in the table (blank-row separators take
/// positions too), `used` the sheet columns of the table. A range keeps the rows and columns of it that are in
/// the table: it starts at the first and ends at the last.
pub(crate) fn merged_spans(
    merges: &[(i64, i64, i64, i64)],
    rows_idx: &[i64],
    out_of: &[usize],
    used: &[i64],
) -> Vec<Span> {
    // Repeated ranges (hostile files list the same one hundreds of thousands of times) count once.
    let mut merges = merges.to_vec();
    merges.sort_unstable();
    merges.dedup();
    let mut spans = Vec::new();
    for &(r0, c0, r1, c1) in &merges {
        let (ra, rb) = (
            rows_idx.partition_point(|&r| r < r0),
            rows_idx.partition_point(|&r| r <= r1),
        );
        let (ca, cb) = (
            used.partition_point(|&c| c < c0),
            used.partition_point(|&c| c <= c1),
        );
        if ra >= rb || ca >= cb {
            continue;
        }
        let (Some(&first), Some(&last)) = (out_of.get(ra), out_of.get(rb - 1)) else {
            continue;
        };
        let (rowspan, colspan) = (last - first + 1, cb - ca);
        if rowspan * colspan > 1 {
            spans.push(Span {
                row: first,
                col: ca,
                rowspan,
                colspan,
            });
        }
    }
    spans
}
