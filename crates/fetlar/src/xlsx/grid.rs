//! Cell grids for comparing workbooks: every sheet (hidden ones too) with each cell's row and column, the
//! value as Excel displays it, and its formula. The reader proper drops blank rows and columns; a
//! comparison needs the addresses. Cells come from the streaming sheet parser (`Xlsx::sheet_with`), so
//! memory follows the non-empty cells, never the size of the XML.

use super::{Budget, Xlsx};
use crate::error::{too_large, Result};
use crate::pkg::{group, Package, R, S};
use crate::util::has_text;
use crate::xml::{attr, child, kids};
use rustc_hash::FxHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Longest formula Excel accepts, in characters.
pub(crate) const MAX_FORMULA_CHARS: usize = 8192;

/// Whether a sheet is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetState {
    Visible,
    Hidden,
    VeryHidden,
}

/// A cell as the streaming parser reports it (row and column 0-based).
pub struct CellOut {
    pub row: i64,
    pub col: i64,
    pub value: String,
    /// Formula text without `=` and the shared-formula id: a shared formula's master has both, the cells
    /// that share it only the id.
    pub formula: Option<(String, Option<String>)>,
}

/// A formula with its references relative to the cell it is in: equal for formulas that do the same thing
/// in different places, so inserting a row does not change every formula below it. Shared formulas are
/// stored once; every cell that shares one holds a pointer to it.
#[derive(Clone, Debug)]
pub struct Formula {
    pub rel: Arc<str>,
    /// Hash of `rel`, so rows can be compared without reading long formulas.
    pub hash: u64,
}

impl PartialEq for Formula {
    fn eq(&self, o: &Formula) -> bool {
        self.hash == o.hash && self.rel == o.rel
    }
}

impl Eq for Formula {}

impl Formula {
    fn new(rel: String) -> Formula {
        let mut h = FxHasher::default();
        rel.hash(&mut h);
        Formula {
            hash: h.finish(),
            rel: rel.into(),
        }
    }

    /// The formula as Excel shows it (`=SUM(B1:B3)`) in the cell at `row`, `col` (1-based).
    pub fn a1(&self, row: u32, col: u32) -> String {
        format!("={}", to_a1(&self.rel, row, col))
    }
}

/// One cell: the text Excel shows and the formula behind it, when there is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridCell {
    pub value: String,
    pub formula: Option<Formula>,
}

/// The cells of a sheet, ordered by (row, column), both 1-based. A flat `Vec`: the sheet parser delivers
/// cells in row order, so an insert is a push. A cell out of order is pushed too and the whole list is
/// sorted once by [`Cells::finish`] (a sort per cell would make a sheet written bottom to top quadratic);
/// a later cell at an address replaces an earlier one (as a map would). Whoever inserts calls `finish`
/// before the cells are read.
#[derive(Clone, Debug, Default)]
pub struct Cells {
    items: Vec<((u32, u32), GridCell)>,
    /// A cell was pushed out of order: `finish` has to sort.
    unsorted: bool,
}

impl Cells {
    pub fn new() -> Cells {
        Cells::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn insert(&mut self, key: (u32, u32), cell: GridCell) {
        match self.items.last_mut() {
            Some((last, slot)) if *last == key => *slot = cell,
            Some((last, _)) if *last > key => {
                self.unsorted = true;
                self.items.push((key, cell));
            }
            _ => self.items.push((key, cell)),
        }
    }

    /// Puts cells inserted out of order in place, once, keeping the last cell given for each address.
    pub fn finish(&mut self) {
        if !self.unsorted {
            return;
        }
        self.unsorted = false;
        // Stable: cells at one address stay in the order they came, and the last one is kept.
        self.items.sort_by_key(|(k, _)| *k);
        self.items.dedup_by(|later, kept| {
            if later.0 == kept.0 {
                std::mem::swap(&mut later.1, &mut kept.1);
                true
            } else {
                false
            }
        });
    }

    pub fn get(&self, key: &(u32, u32)) -> Option<&GridCell> {
        debug_assert!(!self.unsorted, "Cells read before finish");
        self.items
            .binary_search_by(|(k, _)| k.cmp(key))
            .ok()
            .and_then(|i| self.items.get(i))
            .map(|(_, v)| v)
    }

    /// Every cell, in row then column order.
    pub fn iter(&self) -> impl Iterator<Item = (&(u32, u32), &GridCell)> {
        debug_assert!(!self.unsorted, "Cells read before finish");
        self.items.iter().map(|(k, v)| (k, v))
    }

    /// The cells of one row.
    pub fn row(&self, row: u32) -> impl Iterator<Item = (&(u32, u32), &GridCell)> {
        debug_assert!(!self.unsorted, "Cells read before finish");
        let from = self.items.partition_point(|(k, _)| k.0 < row);
        let to = self.items.partition_point(|(k, _)| k.0 <= row);
        self.items
            .get(from..to)
            .unwrap_or_default()
            .iter()
            .map(|(k, v)| (k, v))
    }

    /// The last row that has a cell (0 when empty).
    pub fn last_row(&self) -> u32 {
        debug_assert!(!self.unsorted, "Cells read before finish");
        self.items.last().map_or(0, |(k, _)| k.0)
    }
}

impl IntoIterator for Cells {
    type Item = ((u32, u32), GridCell);
    type IntoIter = std::vec::IntoIter<((u32, u32), GridCell)>;
    fn into_iter(self) -> Self::IntoIter {
        debug_assert!(!self.unsorted, "Cells read before finish");
        self.items.into_iter()
    }
}

impl<'a> IntoIterator for &'a Cells {
    type Item = (&'a (u32, u32), &'a GridCell);
    type IntoIter = std::iter::Map<
        std::slice::Iter<'a, ((u32, u32), GridCell)>,
        fn(&'a ((u32, u32), GridCell)) -> (&'a (u32, u32), &'a GridCell),
    >;
    fn into_iter(self) -> Self::IntoIter {
        debug_assert!(!self.unsorted, "Cells read before finish");
        self.items.iter().map(|(k, v)| (k, v))
    }
}

/// One sheet: cells by (row, column), both 1-based.
#[derive(Clone, Debug)]
pub struct SheetGrid {
    pub name: String,
    pub state: SheetState,
    pub cells: Cells,
}

/// A cell seen while a workbook is read for its text, with what `grids` would have made of it
/// (`Xlsx::with_cell_tee`).
pub(super) struct TeeCell {
    /// 1-based row and column; None when they do not fit a u32 (the cell is left out). 56 bytes a cell:
    /// a workbook read for the index keeps every cell here until the read ends.
    pub at: Option<(u32, u32)>,
    pub value: String,
    /// Formula text without `=`; `None`: the cell has no formula element.
    pub formula: Option<Box<str>>,
    /// The formula is a shared one.
    pub shared: bool,
}

/// The cells of the sheets read so far, in order, and what is needed to tell whether they are what `grids`
/// would have given.
#[derive(Default)]
pub(super) struct TeeOut {
    pub sheets: Vec<(String, Vec<TeeCell>)>,
    /// Name and "not shown" for each sheet that was read.
    pub states: Vec<(String, bool)>,
    /// A sheet was left out (hidden): `grids` counts its cells against the cell limit, so this read cannot
    /// say whether `grids` would have succeeded.
    pub unsure: bool,
    /// Cells of sheets already handed over one at a time ([`TeeOut::take_sheet`]), still counted against the
    /// cell limit.
    pub handed: u64,
    /// Formula bytes left for the sheets not handed over yet (`None`: none handed over so far).
    pub formula_left: Option<u64>,
}

impl TeeOut {
    /// The cells as `read_cells` gives them, or `None` when that cannot be known from this read (the caller
    /// then reads the cells the long way): a hidden sheet was left out, the cell limit or a formula limit
    /// would have stopped `grids`.
    pub(super) fn finish(self, limits: &crate::Limits) -> Option<Vec<crate::cells::SheetCells>> {
        if self.unsure {
            return None;
        }
        let total: u64 = self.sheets.iter().map(|(_, c)| c.len() as u64).sum();
        if total > limits.max_cells {
            return None;
        }
        let mut formula_bytes = limits.max_uncompressed_mb.saturating_mul(1024 * 1024);
        let mut done: HashMap<String, Vec<crate::cells::CellValue>> = HashMap::new();
        for (name, cells) in self.sheets {
            done.insert(name, sheet_values(cells, &mut formula_bytes)?);
        }
        Some(
            self.states
                .into_iter()
                .map(|(name, hidden)| crate::cells::SheetCells {
                    cells: done.remove(&name).unwrap_or_default(),
                    name,
                    hidden,
                })
                .collect(),
        )
    }

    /// The cells of the sheet just read (number `index` of the sheets read, named `name`), as [`TeeOut::finish`]
    /// would give them, for a workbook handed over a sheet at a time; its cells are then dropped here and only
    /// counted. `None` when they cannot be known (see [`TeeOut::finish`]); from then on every sheet's are `None`.
    /// The caller makes sure that no two sheets have one name.
    pub(super) fn take_sheet(
        &mut self,
        index: usize,
        name: &str,
        limits: &crate::Limits,
    ) -> Option<crate::cells::SheetCells> {
        if self.unsure {
            return None;
        }
        let cells = match self.sheets.pop() {
            Some((n, cells)) if n == name => cells,
            Some(other) => {
                self.sheets.push(other);
                Vec::new()
            }
            None => Vec::new(),
        };
        self.handed += cells.len() as u64;
        let mut left = self
            .formula_left
            .unwrap_or_else(|| limits.max_uncompressed_mb.saturating_mul(1024 * 1024));
        let values = if self.handed > limits.max_cells {
            None
        } else {
            sheet_values(cells, &mut left)
        };
        self.formula_left = Some(left);
        let Some(values) = values else {
            self.unsure = true;
            return None;
        };
        let hidden = self.states.get(index).is_some_and(|s| s.1);
        Some(crate::cells::SheetCells {
            name: name.to_string(),
            hidden,
            cells: values,
        })
    }
}

/// One sheet's tee cells as `grids` gives them, charging their formulas to `formula_bytes`; `None` when a formula
/// is too long or the formulas are over the limit.
fn sheet_values(
    cells: Vec<TeeCell>,
    formula_bytes: &mut u64,
) -> Option<Vec<crate::cells::CellValue>> {
    let mut by_pos: std::collections::BTreeMap<(u32, u32), String> = Default::default();
    for c in cells {
        let Some((r, col)) = c.at else {
            continue;
        };
        let has_formula = match &c.formula {
            Some(text) if !text.is_empty() => {
                if text.len() > 4 * MAX_FORMULA_CHARS || text.chars().count() > MAX_FORMULA_CHARS {
                    return None;
                }
                let rel = to_relative(text, r, col);
                *formula_bytes = formula_bytes.checked_sub(rel.len() as u64)?;
                true
            }
            Some(_) if c.shared => true,
            _ => false,
        };
        if has_formula || has_text(&c.value) {
            by_pos.insert((r, col), c.value);
        }
    }
    Some(
        by_pos
            .into_iter()
            .map(|((row, col), value)| crate::cells::CellValue { row, col, value })
            .collect(),
    )
}

/// One sheet of the workbook list: name, state and the part that holds its cells.
pub(crate) struct SheetEntry {
    pub name: String,
    pub state: SheetState,
    pub part: Option<String>,
}

/// Reads the sheets of a workbook one at a time, with the limits kept across them, so a caller that
/// compares sheet by sheet holds one sheet's grid, not the whole workbook's.
pub(crate) struct GridReader<'p> {
    x: Xlsx<'p>,
    pub entries: Vec<SheetEntry>,
    pub date1904: bool,
    loaded: bool,
    left: i64,
    formula_bytes: u64,
}

impl<'p> GridReader<'p> {
    /// `wb` is the parsed workbook part.
    pub(crate) fn new(mut x: Xlsx<'p>, wb: &roxmltree::Document) -> Result<GridReader<'p>> {
        let root = wb.root_element();
        x.date1904 = child(root, S, "workbookPr")
            .is_some_and(|p| matches!(p.attribute("date1904"), Some("1" | "true")));
        let mut entries = Vec::new();
        if let Some(sheets) = child(root, S, "sheets") {
            for sh in kids(sheets) {
                let state = match sh.attribute("state").unwrap_or("visible") {
                    "hidden" => SheetState::Hidden,
                    "veryHidden" => SheetState::VeryHidden,
                    _ => SheetState::Visible,
                };
                let part = attr(sh, R, "id")
                    .and_then(|rid| x.rels.get(rid))
                    .filter(|rel| !rel.external)
                    .map(|rel| rel.target.clone());
                entries.push(SheetEntry {
                    name: sh.attribute("name").unwrap_or("").to_string(),
                    state,
                    part,
                });
            }
        }
        if entries.len() as u64 > x.pkg.limits.max_pages {
            return Err(too_large(format!(
                "Workbook has {} sheets; limit is {}",
                entries.len(),
                x.pkg.limits.max_pages
            )));
        }
        let left = i64::try_from(x.pkg.limits.max_cells).unwrap_or(i64::MAX);
        // Formula text is stored once per distinct formula; its bytes count against the expanded-size limit.
        let formula_bytes = x.pkg.limits.max_uncompressed_mb.saturating_mul(1024 * 1024);
        let date1904 = x.date1904;
        Ok(GridReader {
            x,
            entries,
            date1904,
            loaded: false,
            left,
            formula_bytes,
        })
    }

    /// The part of sheet `i` that exists and is readable as cells.
    pub(crate) fn sheet_part(&self, i: usize) -> Option<&str> {
        self.entries
            .get(i)
            .and_then(|e| e.part.as_deref())
            .filter(|p| self.x.pkg.has(p) && !p.ends_with(".bin"))
    }

    /// Charge a sheet that is not going to be read against the limits, as an upper bound of what reading it
    /// would use: `cells` non-empty cells and `formula_bytes` of formula text. False (and nothing charged)
    /// when the sheet might not fit, so it is read, and the limit is met as it always was.
    pub(crate) fn can_skip(&self, cells: u64, formula_bytes: u64) -> bool {
        i64::try_from(cells).is_ok_and(|c| c <= self.left) && formula_bytes <= self.formula_bytes
    }

    pub(crate) fn skip(&mut self, cells: u64, formula_bytes: u64) {
        self.left = self
            .left
            .saturating_sub(i64::try_from(cells).unwrap_or(i64::MAX));
        self.formula_bytes = self.formula_bytes.saturating_sub(formula_bytes);
    }

    /// The package, for reading the parts the cell values depend on.
    pub(crate) fn package(&self) -> &Package {
        self.x.pkg
    }

    /// The part names of the shared strings and the styles (what a cell's displayed value depends on, besides
    /// the sheet and the workbook's date system).
    pub(crate) fn context_parts(&self) -> Result<[Option<String>; 2]> {
        Ok([
            self.x.pkg.rel_of_type(&self.x.main, "sharedStrings")?,
            self.x.pkg.rel_of_type(&self.x.main, "styles")?,
        ])
    }

    /// Sheet `i` as a grid. Sheets are read in order or not at all: the cell and formula limits run over the
    /// sheets that are read.
    pub(crate) fn read(&mut self, i: usize) -> Result<SheetGrid> {
        if !self.loaded {
            self.x.load()?;
            self.loaded = true;
        }
        self.x.pkg.check_time()?;
        let (name, state) = match self.entries.get(i) {
            Some(e) => (e.name.clone(), e.state),
            None => return Err(too_large("No such sheet")),
        };
        let mut cells = Cells::new();
        if let Some(part) = self.sheet_part(i).map(str::to_string) {
            let mut shared: HashMap<String, Formula> = HashMap::new();
            let mut failed: Option<crate::Error> = None;
            let formula_bytes = &mut self.formula_bytes;
            let mut sink = |o: CellOut| {
                let (Ok(r), Ok(c)) = (u32::try_from(o.row + 1), u32::try_from(o.col + 1)) else {
                    return;
                };
                let formula = match o.formula {
                    Some((text, si)) if !text.is_empty() => {
                        if text.len() > 4 * MAX_FORMULA_CHARS
                            || text.chars().count() > MAX_FORMULA_CHARS
                        {
                            failed.get_or_insert_with(|| {
                                too_large(format!(
                                    "A formula is longer than {MAX_FORMULA_CHARS} characters"
                                ))
                            });
                            return;
                        }
                        let f = Formula::new(to_relative(&text, r, c));
                        match formula_bytes.checked_sub(f.rel.len() as u64) {
                            Some(left) => *formula_bytes = left,
                            None => {
                                failed.get_or_insert_with(|| {
                                    too_large("The formulas of the workbook are too large")
                                });
                                return;
                            }
                        }
                        if let Some(si) = si {
                            shared.insert(si, f.clone());
                        }
                        Some(f)
                    }
                    Some((_, Some(si))) => Some(
                        shared
                            .get(&si)
                            .cloned()
                            .unwrap_or_else(|| Formula::new("?".into())),
                    ),
                    _ => None,
                };
                if formula.is_some() || has_text(&o.value) {
                    cells.insert(
                        (r, c),
                        GridCell {
                            value: o.value,
                            formula,
                        },
                    );
                }
            };
            let (_, _, _, cut, _) = self.x.sheet_with(
                &part,
                &name,
                &mut Budget::Left(&mut self.left),
                Some(&mut sink),
            )?;
            if let Some(e) = failed {
                return Err(e);
            }
            if cut {
                return Err(too_large(format!(
                    "Workbook has more than {} non-empty cells",
                    group(self.x.pkg.limits.max_cells)
                )));
            }
        }
        cells.finish();
        Ok(SheetGrid { name, state, cells })
    }
}

impl Xlsx<'_> {
    /// Every sheet as a grid, in workbook order. `wb` is the parsed workbook part.
    pub(crate) fn grids(self, wb: &roxmltree::Document) -> Result<Vec<SheetGrid>> {
        let mut r = GridReader::new(self, wb)?;
        let mut out = Vec::with_capacity(r.entries.len());
        for i in 0..r.entries.len() {
            out.push(r.read(i)?);
        }
        Ok(out)
    }
}

/// A cell reference found in a formula.
struct CellRef {
    col_abs: bool,
    col: u32,
    row_abs: bool,
    row: u32,
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '\\')
}

/// "XFD" -> 16384.
fn col_number(letters: &[char]) -> Option<u32> {
    let mut n = 0u32;
    for c in letters {
        n = n * 26 + (c.to_ascii_uppercase() as u32 - 'A' as u32 + 1);
    }
    (1..=16384).contains(&n).then_some(n)
}

/// 55 -> "BC".
fn col_letters(mut n: u32) -> String {
    let mut s = Vec::new();
    while n > 0 {
        s.push(char::from(b'A' + ((n - 1) % 26) as u8));
        n = (n - 1) / 26;
    }
    s.iter().rev().collect()
}

/// The cell reference starting at `i`, and where it ends.
fn parse_ref(chars: &[char], i: usize) -> Option<(CellRef, usize)> {
    let mut j = i;
    let col_abs = chars.get(j) == Some(&'$');
    if col_abs {
        j += 1;
    }
    let l0 = j;
    while chars.get(j).is_some_and(char::is_ascii_alphabetic) {
        j += 1;
    }
    let letters = chars.get(l0..j)?;
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let row_abs = chars.get(j) == Some(&'$');
    if row_abs {
        j += 1;
    }
    let d0 = j;
    while chars.get(j).is_some_and(char::is_ascii_digit) {
        j += 1;
    }
    let digits: String = chars.get(d0..j)?.iter().collect();
    if digits.is_empty() || digits.len() > 7 {
        return None;
    }
    // A name or a function (LOG10(), A1.B) is not a reference.
    if chars
        .get(j)
        .is_some_and(|c| is_ident(*c) || *c == '(' || *c == '!')
    {
        return None;
    }
    let row: u32 = digits
        .parse()
        .ok()
        .filter(|r| (1..=1_048_576).contains(r))?;
    Some((
        CellRef {
            col_abs,
            col: col_number(letters)?,
            row_abs,
            row,
        },
        j,
    ))
}

/// One reference found in a formula: a cell, or one side of a whole-column (`A:B`) or whole-row (`1:3`) range.
enum Ref {
    Cell(CellRef),
    /// A column of a whole-column range: absolute, column number.
    Col(bool, u32),
    /// A row of a whole-row range: absolute, row number.
    Row(bool, u32),
}

/// One side of a whole-column or whole-row range at `i`: `$`, then letters (`column`) or digits, and where it ends.
fn parse_axis(chars: &[char], i: usize, column: bool) -> Option<(Ref, usize)> {
    let mut j = i;
    let abs = chars.get(j) == Some(&'$');
    if abs {
        j += 1;
    }
    let s = j;
    while chars.get(j).is_some_and(|c| {
        if column {
            c.is_ascii_alphabetic()
        } else {
            c.is_ascii_digit()
        }
    }) {
        j += 1;
    }
    let run = chars.get(s..j)?;
    if column {
        (!run.is_empty() && run.len() <= 3)
            .then(|| col_number(run))
            .flatten()
            .map(|n| (Ref::Col(abs, n), j))
    } else {
        let n: u32 = run.iter().collect::<String>().parse().ok()?;
        (run.len() <= 7 && (1..=1_048_576).contains(&n)).then_some((Ref::Row(abs, n), j))
    }
}

/// A whole-column (`A:A`, `$A:B`) or whole-row (`1:1`, `2:$5`) range at `i`: both sides and the end.
fn parse_axis_range(chars: &[char], i: usize, column: bool) -> Option<(Ref, Ref, usize)> {
    let (a, j) = parse_axis(chars, i, column)?;
    if chars.get(j) != Some(&':') {
        return None;
    }
    let (b, end) = parse_axis(chars, j + 1, column)?;
    // Not part of a longer name, a function or a cell reference (A:A1).
    if chars
        .get(end)
        .is_some_and(|c| is_ident(*c) || *c == '(' || *c == '!')
    {
        return None;
    }
    Some((a, b, end))
}

/// Rewrite the references of a formula with `sub`, leaving string literals and quoted sheet names alone.
fn map_refs(f: &str, mut sub: impl FnMut(Ref) -> String) -> String {
    let chars: Vec<char> = f.chars().collect();
    let mut out = String::with_capacity(f.len());
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        if c == '"' || c == '\'' {
            let mut j = i + 1;
            while chars.get(j).is_some_and(|d| *d != c) {
                j += 1;
            }
            let end = (j + 1).min(chars.len());
            out.extend(chars.get(i..end).unwrap_or_default());
            i = end;
        } else if c == '$' || c.is_ascii_alphanumeric() {
            let after_ident = i > 0 && chars.get(i - 1).is_some_and(|p| is_ident(*p));
            let axis = if after_ident {
                None
            } else {
                let column = !c.is_ascii_digit()
                    && (c != '$' || chars.get(i + 1).is_some_and(char::is_ascii_alphabetic));
                parse_axis_range(&chars, i, column)
            };
            if let Some((a, b, end)) = axis {
                out.push_str(&sub(a));
                out.push(':');
                out.push_str(&sub(b));
                i = end;
                continue;
            }
            if c.is_ascii_digit() {
                out.push(c);
                i += 1;
                continue;
            }
            match parse_ref(&chars, i).filter(|_| !after_ident) {
                Some((r, end)) => {
                    out.push_str(&sub(Ref::Cell(r)));
                    i = end;
                }
                None => {
                    // Skip the whole name so its tail is not mistaken for a reference.
                    let mut j = i + 1;
                    while chars.get(j).is_some_and(|d| is_ident(*d)) {
                        j += 1;
                    }
                    out.extend(chars.get(i..j).unwrap_or_default());
                    i = j;
                }
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// The formula with every reference written relative to the cell it is in (`\u{1}~1,=3\u{2}`: one row down,
/// absolute column 3).
pub(crate) fn to_relative(f: &str, row: u32, col: u32) -> String {
    let part = |abs: bool, n: u32, base: u32| {
        if abs {
            format!("={n}")
        } else {
            format!("~{}", i64::from(n) - i64::from(base))
        }
    };
    map_refs(f, |r| match r {
        Ref::Cell(r) => format!(
            "\u{1}{},{}\u{2}",
            part(r.row_abs, r.row, row),
            part(r.col_abs, r.col, col)
        ),
        Ref::Col(abs, n) => format!("\u{1}c{}\u{2}", part(abs, n, col)),
        Ref::Row(abs, n) => format!("\u{1}r{}\u{2}", part(abs, n, row)),
    })
}

/// A relative formula as A1 text for the cell at `row`, `col`.
pub(crate) fn to_a1(rel: &str, row: u32, col: u32) -> String {
    let mut out = String::new();
    let mut rest = rel;
    while let Some(start) = rest.find('\u{1}') {
        out.push_str(rest.get(..start).unwrap_or_default());
        let tail = rest.get(start + 1..).unwrap_or_default();
        let Some(end) = tail.find('\u{2}') else {
            rest = "";
            break;
        };
        let spec = tail.get(..end).unwrap_or_default();
        rest = tail.get(end + 1..).unwrap_or_default();
        let resolve = |p: &str, base: u32| -> Option<(bool, u32)> {
            if let Some(n) = p.strip_prefix('=') {
                n.parse().ok().map(|n| (true, n))
            } else {
                let d: i64 = p.strip_prefix('~')?.parse().ok()?;
                u32::try_from(i64::from(base) + d).ok().map(|n| (false, n))
            }
        };
        if let Some((axis, p)) = spec
            .split_at_checked(1)
            .filter(|(a, _)| *a == "c" || *a == "r")
        {
            let column = axis == "c";
            match resolve(p, if column { col } else { row }) {
                Some((abs, n)) if n >= 1 => out.push_str(&format!(
                    "{}{}",
                    if abs { "$" } else { "" },
                    if column {
                        col_letters(n)
                    } else {
                        n.to_string()
                    }
                )),
                _ => out.push_str("#REF!"),
            }
            continue;
        }
        let (rp, cp) = spec.split_once(',').unwrap_or_default();
        match (resolve(rp, row), resolve(cp, col)) {
            (Some((ra, r)), Some((ca, c))) if r >= 1 && c >= 1 => {
                out.push_str(&format!(
                    "{}{}{}{r}",
                    if ca { "$" } else { "" },
                    col_letters(c),
                    if ra { "$" } else { "" }
                ));
            }
            _ => out.push_str("#REF!"),
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_forms_ignore_position() {
        assert_eq!(to_relative("B5*2", 5, 3), to_relative("B6*2", 6, 3));
        assert_ne!(to_relative("B5*2", 5, 3), to_relative("B6*2", 5, 3));
        let rel = to_relative("SUM($A$1:B2)+\"B5\"+'My Sheet'!C3+LOG10(A1)", 4, 2);
        assert_eq!(
            to_a1(&rel, 4, 2),
            "SUM($A$1:B2)+\"B5\"+'My Sheet'!C3+LOG10(A1)"
        );
        assert_eq!(
            to_a1(&rel, 6, 2),
            "SUM($A$1:B4)+\"B5\"+'My Sheet'!C5+LOG10(A3)"
        );
    }

    /// A formula entered at `(r0, c0)` and shared down or across to `(r, c)`, as A1 text.
    fn moved(f: &str, r0: u32, c0: u32, r: u32, c: u32) -> String {
        to_a1(&to_relative(f, r0, c0), r, c)
    }

    #[test]
    fn whole_column_references_shift_like_excel() {
        // Filled one column right (Excel: A:A becomes B:B, $A:B becomes $A:C).
        assert_eq!(moved("SUM(A:A)", 1, 1, 1, 2), "SUM(B:B)");
        assert_eq!(moved("SUM($A:B)", 1, 3, 1, 4), "SUM($A:C)");
        assert_eq!(moved("SUM($A:$B)", 1, 3, 5, 9), "SUM($A:$B)");
        // Down: columns stay.
        assert_eq!(moved("SUM(A:A)", 1, 2, 4, 2), "SUM(A:A)");
        assert_eq!(
            moved("COUNTA(Sheet1!A:A)", 1, 2, 1, 3),
            "COUNTA(Sheet1!B:B)"
        );
        assert_eq!(
            moved("SUM('My Sheet'!A:C)", 1, 4, 1, 5),
            "SUM('My Sheet'!B:D)"
        );
        assert_eq!(moved("SUM(AA:AB)", 1, 1, 1, 2), "SUM(AB:AC)");
    }

    #[test]
    fn whole_row_references_shift_like_excel() {
        assert_eq!(moved("SUM(1:1)", 2, 1, 3, 1), "SUM(2:2)");
        assert_eq!(moved("SUM(2:$5)", 1, 1, 3, 1), "SUM(4:$5)");
        assert_eq!(moved("SUM($1:$3)", 1, 1, 9, 1), "SUM($1:$3)");
        assert_eq!(moved("SUM(1:1)", 2, 1, 2, 7), "SUM(1:1)");
        assert_eq!(
            moved("SUM('My Sheet'!1:3)", 5, 1, 6, 1),
            "SUM('My Sheet'!2:4)"
        );
        assert_eq!(moved("SUM(Sheet1!1:3)", 5, 1, 6, 1), "SUM(Sheet1!2:4)");
        // Moved above the first row: Excel gives #REF!.
        assert_eq!(moved("SUM(1:1)", 2, 1, 1, 1), "SUM(#REF!:#REF!)");
    }

    #[test]
    fn axis_lookalikes_are_not_shifted() {
        for f in [
            "\"A:A\"&\"1:3\"",
            "LOG10(A1)+LOG10(B:B)*0",
            "Total:Other",
            "SUM(MyName)",
            "1.5+2",
            "IF(A1>1,\"1:1\",0)",
            "'1:3'!A1",
        ] {
            let at = moved(f, 1, 1, 1, 1);
            assert_eq!(at, f);
        }
        // Names, functions and strings stay while real references move.
        assert_eq!(
            moved("LOG10(A:A)+Rate+\"A:A\"", 1, 1, 1, 2),
            "LOG10(B:B)+Rate+\"A:A\""
        );
        assert_eq!(moved("SUM(A1:B2)+A:A", 1, 1, 2, 1), "SUM(A2:B3)+A:A");
    }

    fn cell(v: &str) -> GridCell {
        GridCell {
            value: v.into(),
            formula: None,
        }
    }

    #[test]
    fn cells_written_bottom_to_top_are_not_quadratic() {
        // A sheet whose rows run from the last to the first, with interleaved columns: each cell arrives
        // before every cell already held. One insert at a time into place was O(n^2) (minutes here).
        let n = 200_000u32;
        let start = std::time::Instant::now();
        let mut c = Cells::new();
        for r in (1..=n).rev() {
            c.insert((r, 2), cell("b"));
            c.insert((r, 1), cell("a"));
        }
        c.insert((5, 1), cell("A"));
        c.finish();
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(c.len(), 2 * n as usize);
        assert_eq!(c.last_row(), n);
        assert_eq!(c.get(&(5, 1)).map(|g| g.value.as_str()), Some("A"));
        let keys: Vec<_> = c.iter().take(3).map(|(k, _)| *k).collect();
        assert_eq!(keys, [(1, 1), (1, 2), (2, 1)]);
    }

    #[test]
    fn cells_out_of_order_are_sorted_and_a_repeat_replaces() {
        let mut c = Cells::new();
        for (k, v) in [
            ((2, 1), "c"),
            ((1, 2), "b"),
            ((1, 1), "a"),
            ((2, 1), "C"),
            ((3, 5), "d"),
        ] {
            c.insert(k, cell(v));
        }
        c.finish();
        let all: Vec<_> = c.iter().map(|(k, v)| (*k, v.value.as_str())).collect();
        assert_eq!(
            all,
            [((1, 1), "a"), ((1, 2), "b"), ((2, 1), "C"), ((3, 5), "d")]
        );
        assert_eq!(c.len(), 4);
        assert_eq!(c.get(&(2, 1)).map(|g| g.value.as_str()), Some("C"));
        assert!(c.get(&(2, 2)).is_none());
        assert_eq!(c.row(1).count(), 2);
        assert_eq!(c.row(4).count(), 0);
        assert_eq!(c.last_row(), 3);
    }
}
