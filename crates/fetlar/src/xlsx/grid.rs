//! Cell grids for comparing workbooks: every sheet (hidden ones too) with each cell's row and column, the
//! value as Excel displays it, and its formula. The reader proper drops blank rows and columns; a
//! comparison needs the addresses. Cells come from the streaming sheet parser (`Xlsx::sheet_with`), so
//! memory follows the non-empty cells, never the size of the XML.

use super::{Budget, Xlsx};
use crate::error::{too_large, Result};
use crate::pkg::{group, R, S};
use crate::util::has_text;
use crate::xml::{attr, child, kids};
use rustc_hash::FxHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Longest formula Excel accepts, in characters.
pub(super) const MAX_FORMULA_CHARS: usize = 8192;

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

/// One sheet: cells by (row, column), both 1-based.
#[derive(Clone, Debug)]
pub struct SheetGrid {
    pub name: String,
    pub state: SheetState,
    pub cells: BTreeMap<(u32, u32), GridCell>,
}

/// A cell seen while a workbook is read for its text, with what `grids` would have made of it
/// (`Xlsx::with_cell_tee`).
pub(super) struct TeeCell {
    pub row: i64,
    pub col: i64,
    pub value: String,
    /// Formula text without `=`, and whether it is a shared formula; `None`: the cell has no formula element.
    pub formula: Option<(String, bool)>,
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
            let mut by_pos: BTreeMap<(u32, u32), String> = BTreeMap::new();
            for c in cells {
                let (Ok(r), Ok(col)) = (u32::try_from(c.row + 1), u32::try_from(c.col + 1)) else {
                    continue;
                };
                let has_formula = match &c.formula {
                    Some((text, _)) if !text.is_empty() => {
                        if text.len() > 4 * MAX_FORMULA_CHARS
                            || text.chars().count() > MAX_FORMULA_CHARS
                        {
                            return None;
                        }
                        let rel = to_relative(text, r, col);
                        formula_bytes = formula_bytes.checked_sub(rel.len() as u64)?;
                        true
                    }
                    Some((_, true)) => true,
                    _ => false,
                };
                if has_formula || has_text(&c.value) {
                    by_pos.insert((r, col), c.value);
                }
            }
            done.insert(
                name,
                by_pos
                    .into_iter()
                    .map(|((row, col), value)| crate::cells::CellValue { row, col, value })
                    .collect(),
            );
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
}

impl Xlsx<'_> {
    /// Every sheet as a grid, in workbook order. `wb` is the parsed workbook part.
    pub(crate) fn grids(mut self, wb: &roxmltree::Document) -> Result<Vec<SheetGrid>> {
        self.load()?;
        let root = wb.root_element();
        self.date1904 = child(root, S, "workbookPr")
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
                    .and_then(|rid| self.rels.get(rid))
                    .filter(|rel| !rel.external)
                    .map(|rel| rel.target.clone());
                entries.push((sh.attribute("name").unwrap_or("").to_string(), state, part));
            }
        }
        if entries.len() as u64 > self.pkg.limits.max_pages {
            return Err(too_large(format!(
                "Workbook has {} sheets; limit is {}",
                entries.len(),
                self.pkg.limits.max_pages
            )));
        }
        let mut left = i64::try_from(self.pkg.limits.max_cells).unwrap_or(i64::MAX);
        // Formula text is stored once per distinct formula; its bytes count against the expanded-size limit.
        let mut formula_bytes = self
            .pkg
            .limits
            .max_uncompressed_mb
            .saturating_mul(1024 * 1024);
        let mut out = Vec::with_capacity(entries.len());
        for (name, state, part) in entries {
            self.pkg.check_time()?;
            let mut cells = BTreeMap::new();
            if let Some(part) = part.filter(|p| self.pkg.has(p) && !p.ends_with(".bin")) {
                let mut shared: HashMap<String, Formula> = HashMap::new();
                let mut failed: Option<crate::Error> = None;
                let mut sink = |o: CellOut| {
                    let (Ok(r), Ok(c)) = (u32::try_from(o.row + 1), u32::try_from(o.col + 1))
                    else {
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
                                Some(left) => formula_bytes = left,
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
                let (_, _, _, cut, _) =
                    self.sheet_with(&part, &name, &mut Budget::Left(&mut left), Some(&mut sink))?;
                if let Some(e) = failed {
                    return Err(e);
                }
                if cut {
                    return Err(too_large(format!(
                        "Workbook has more than {} non-empty cells",
                        group(self.pkg.limits.max_cells)
                    )));
                }
            }
            out.push(SheetGrid { name, state, cells });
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

/// Rewrite the cell references of a formula with `sub`, leaving string literals and quoted sheet names alone.
fn map_refs(f: &str, mut sub: impl FnMut(CellRef) -> String) -> String {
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
        } else if c == '$' || c.is_ascii_alphabetic() {
            let after_ident = i > 0 && chars.get(i - 1).is_some_and(|p| is_ident(*p));
            match parse_ref(&chars, i).filter(|_| !after_ident) {
                Some((r, end)) => {
                    out.push_str(&sub(r));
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
    map_refs(f, |r| {
        format!(
            "\u{1}{},{}\u{2}",
            part(r.row_abs, r.row, row),
            part(r.col_abs, r.col, col)
        )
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
}
