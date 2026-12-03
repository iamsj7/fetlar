//! Excel: sheets matched by name, rows aligned by content, cells compared as displayed.

use super::align::{align, pair_in_gap, Ctx, Pair, Pairing, Step};
use super::{Change, ChangeKind, Location};
use crate::xlsx::{GridCell, SheetGrid, SheetState};
use std::borrow::Cow;

/// A sheet whose cells are at least this much the same as a sheet of another name is that sheet renamed.
const RENAME_SIMILARITY: f64 = 0.5;
/// Rows at least this alike (cells in common) are one row edited.
const ROW_SIMILARITY: f64 = 0.5;
/// Blank rows between used rows are kept as rows (so inserting one is seen) up to this many rows.
const MAX_FILLED_ROWS: u32 = 100_000;

/// "C14" from 1-based row and column.
pub fn address(row: u32, col: u32) -> String {
    let mut letters = Vec::new();
    let mut c = col;
    while c > 0 {
        let rem = (c - 1) % 26;
        letters.push(char::from(b'A' + rem as u8));
        c = (c - 1) / 26;
    }
    letters.reverse();
    format!("{}{row}", letters.into_iter().collect::<String>())
}

fn state_name(s: SheetState) -> &'static str {
    match s {
        SheetState::Visible => "visible",
        SheetState::Hidden => "hidden",
        SheetState::VeryHidden => "very hidden",
    }
}

fn same_cells(a: &SheetGrid, b: &SheetGrid) -> f64 {
    let total = a.cells.len().max(b.cells.len());
    if total == 0 {
        return 0.0;
    }
    let same = a
        .cells
        .iter()
        .filter(|(k, v)| b.cells.get(k).is_some_and(|w| w.value == v.value))
        .count();
    same as f64 / total as f64
}

/// Where the sheets of the two workbooks come from. In memory they are all there; read from the files, each
/// sheet is read when it is needed and dropped after use, and sheets that are provably the same are not read.
pub(crate) trait SheetSource<'a> {
    fn read_old(&mut self, i: usize) -> crate::error::Result<Cow<'a, SheetGrid>>;
    fn read_new(&mut self, j: usize) -> crate::error::Result<Cow<'a, SheetGrid>>;
    /// Whether old sheet `i` and new sheet `j` have the same cells, shown without reading them as grids.
    fn identical(&mut self, _i: usize, _j: usize) -> crate::error::Result<bool> {
        Ok(false)
    }
}

/// Both workbooks already read.
struct InMemory<'a> {
    old: &'a [SheetGrid],
    new: &'a [SheetGrid],
}

impl<'a> SheetSource<'a> for InMemory<'a> {
    fn read_old(&mut self, i: usize) -> crate::error::Result<Cow<'a, SheetGrid>> {
        self.old
            .get(i)
            .map(Cow::Borrowed)
            .ok_or_else(|| crate::error::invalid("No such sheet"))
    }
    fn read_new(&mut self, j: usize) -> crate::error::Result<Cow<'a, SheetGrid>> {
        self.new
            .get(j)
            .map(Cow::Borrowed)
            .ok_or_else(|| crate::error::invalid("No such sheet"))
    }
}

pub fn diff_workbooks(old: &[SheetGrid], new: &[SheetGrid], ctx: &Ctx) -> Vec<Change> {
    let meta = |g: &[SheetGrid]| -> Vec<(String, SheetState)> {
        g.iter().map(|s| (s.name.clone(), s.state)).collect()
    };
    diff_sheets(&meta(old), &meta(new), &mut InMemory { old, new }, ctx).unwrap_or_default()
}

pub(crate) fn diff_sheets<'a>(
    old: &[(String, SheetState)],
    new: &[(String, SheetState)],
    src: &mut dyn SheetSource<'a>,
    ctx: &Ctx,
) -> crate::error::Result<Vec<Change>> {
    // For each new sheet: the old sheet it is, and whether it was renamed.
    let mut matched: Vec<Option<(usize, bool)>> = vec![None; new.len()];
    let mut used = vec![false; old.len()];
    for (j, n) in new.iter().enumerate() {
        if let Some(i) = old
            .iter()
            .enumerate()
            .position(|(i, o)| !used.get(i).copied().unwrap_or(true) && o.0 == n.0)
        {
            if let Some(u) = used.get_mut(i) {
                *u = true;
            }
            if let Some(m) = matched.get_mut(j) {
                *m = Some((i, false));
            }
        }
    }
    // Sheets with no namesake may be renamed ones: those are read and compared by their cells.
    let mut og: Vec<Option<Cow<'a, SheetGrid>>> = vec![None; old.len()];
    let mut ng: Vec<Option<Cow<'a, SheetGrid>>> = vec![None; new.len()];
    let any_old = used.iter().any(|u| !u);
    let any_new = matched.iter().any(Option::is_none);
    if any_old && any_new {
        for (i, u) in used.iter().enumerate() {
            if !u {
                if let Some(slot) = og.get_mut(i) {
                    *slot = Some(src.read_old(i)?);
                }
            }
        }
        for (j, m) in matched.iter().enumerate() {
            if m.is_none() {
                if let Some(slot) = ng.get_mut(j) {
                    *slot = Some(src.read_new(j)?);
                }
            }
        }
    }
    for i in 0..old.len() {
        if used.get(i).copied().unwrap_or(true) {
            continue;
        }
        let Some(o) = og.get(i).and_then(Option::as_ref) else {
            continue;
        };
        let mut best: Option<(usize, f64)> = None;
        for (j, n) in ng.iter().enumerate() {
            if matched.get(j).is_some_and(Option::is_some) {
                continue;
            }
            let Some(n) = n else { continue };
            let mut s = same_cells(o, n);
            if o.cells.is_empty() && n.cells.is_empty() && i == j {
                s = 1.0;
            }
            if s >= RENAME_SIMILARITY && best.is_none_or(|(_, b)| s > b) {
                best = Some((j, s));
            }
        }
        if let Some((j, _)) = best {
            if let Some(u) = used.get_mut(i) {
                *u = true;
            }
            if let Some(m) = matched.get_mut(j) {
                *m = Some((i, true));
            }
        }
    }

    let sheet_loc = |name: &str| Location {
        sheet: Some(name.to_string()),
        ..Location::default()
    };
    let mut out = Vec::new();
    for (j, (n, m)) in new.iter().zip(&matched).enumerate() {
        match m.and_then(|(i, renamed)| old.get(i).map(|o| (i, o, renamed))) {
            None => out.push(Change::new(ChangeKind::SheetAdded, sheet_loc(&n.0)).new_text(&n.0)),
            Some((i, o, renamed)) => {
                if renamed {
                    out.push(
                        Change::new(ChangeKind::SheetRenamed, sheet_loc(&n.0))
                            .old(&o.0)
                            .new_text(&n.0),
                    );
                }
                if o.1 != n.1 {
                    out.push(
                        Change::new(ChangeKind::SheetVisibilityChanged, sheet_loc(&n.0))
                            .old(state_name(o.1))
                            .new_text(state_name(n.1)),
                    );
                }
                if ctx.expired() {
                    continue;
                }
                if !renamed && src.identical(i, j)? {
                    continue;
                }
                let (cached_o, cached_n) = (
                    og.get_mut(i).and_then(Option::take),
                    ng.get_mut(j).and_then(Option::take),
                );
                let (go, gn) = match (cached_o, cached_n) {
                    (Some(go), Some(gn)) => (go, gn),
                    (Some(go), None) => (go, src.read_new(j)?),
                    (None, Some(gn)) => (src.read_old(i)?, gn),
                    (None, None) => (src.read_old(i)?, src.read_new(j)?),
                };
                diff_sheet(&go, &gn, ctx, &mut out);
            }
        }
    }
    for (o, u) in old.iter().zip(&used) {
        if !u {
            out.push(Change::new(ChangeKind::SheetRemoved, sheet_loc(&o.0)).old(&o.0));
        }
    }
    Ok(out)
}

/// One row of a sheet.
struct Row<'a> {
    number: u32,
    cells: Vec<(u32, &'a GridCell)>,
    /// Everything that makes the row what it is: columns, displayed values and formulas.
    sig: String,
    /// Whether formulas are part of what makes two rows equal.
    formulas: bool,
}

/// A row as the alignment sees it. The signature (with formula hashes) is only a quick test: rows are
/// equal when their formulas are equal in full as well, so a hash collision cannot hide a change.
struct RowKey<'a>(&'a Row<'a>);

impl PartialEq for RowKey<'_> {
    fn eq(&self, o: &Self) -> bool {
        self.0.sig == o.0.sig
            && self.0.cells.len() == o.0.cells.len()
            && (!self.0.formulas
                || self
                    .0
                    .cells
                    .iter()
                    .zip(&o.0.cells)
                    .all(|((_, a), (_, b))| a.formula == b.formula))
    }
}

impl Eq for RowKey<'_> {}

impl std::hash::Hash for RowKey<'_> {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.0.sig.hash(h);
    }
}

/// Put a change in the report, charging its text to the budget.
fn emit(ctx: &Ctx, out: &mut Vec<Change>, c: Change) {
    let size = [&c.old, &c.new, &c.old_formula, &c.new_formula]
        .into_iter()
        .flatten()
        .map(String::len)
        .sum::<usize>()
        + 64;
    if ctx.charge(size) {
        out.push(c);
    }
}

fn rows<'a>(g: &'a SheetGrid, ctx: &Ctx) -> Vec<Row<'a>> {
    fn make(number: u32, cells: Vec<(u32, &GridCell)>, formulas: bool) -> Row<'_> {
        // Formulas by their relative form, so a formula that only moved with its row is unchanged.
        let sig = cells
            .iter()
            .map(|(c, v)| {
                format!(
                    "{c}\u{1}{}\u{1}{}",
                    v.value,
                    if formulas {
                        v.formula.as_ref().map_or(0, |f| f.hash)
                    } else {
                        0
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\u{1e}");
        Row {
            number,
            cells,
            sig,
            formulas,
        }
    }
    let formulas = ctx.formulas();
    // The cells arrive ordered by row, so rows are cut from the sequence as it runs.
    let mut by_row: Vec<(u32, Vec<(u32, &GridCell)>)> = Vec::new();
    for (&(r, c), cell) in &g.cells {
        match by_row.last_mut() {
            Some((lr, cells)) if *lr == r => cells.push((c, cell)),
            _ => by_row.push((r, vec![(c, cell)])),
        }
    }
    let last = by_row.last().map_or(0, |(r, _)| *r);
    if last <= MAX_FILLED_ROWS {
        let mut out = Vec::with_capacity(last as usize);
        let mut it = by_row.into_iter().peekable();
        for r in 1..=last {
            if r % 4096 == 0 && ctx.expired() {
                break;
            }
            let cells = match it.peek() {
                Some((n, _)) if *n == r => it.next().map(|(_, c)| c).unwrap_or_default(),
                _ => Vec::new(),
            };
            out.push(make(r, cells, formulas));
        }
        out
    } else {
        by_row
            .into_iter()
            .map(|(r, c)| make(r, c, formulas))
            .collect()
    }
}

fn row_text(r: &Row) -> String {
    r.cells
        .iter()
        .filter(|(_, c)| !c.value.is_empty())
        .map(|(_, c)| c.value.replace('\n', " "))
        .collect::<Vec<_>>()
        .join(" | ")
}

/// How many cells two rows share (same column, same displayed value), over the wider row.
fn row_similarity(a: &Row, b: &Row) -> f64 {
    let width = a.cells.len().max(b.cells.len()).max(1);
    let (mut i, mut j, mut same) = (0, 0, 0usize);
    while let (Some((c, v)), Some((d, w))) = (a.cells.get(i), b.cells.get(j)) {
        match c.cmp(d) {
            std::cmp::Ordering::Equal => {
                same += usize::from(v.value == w.value);
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
        }
    }
    same as f64 / width as f64
}

fn diff_sheet(o: &SheetGrid, n: &SheetGrid, ctx: &Ctx, out: &mut Vec<Change>) {
    let (ro, rn) = (rows(o, ctx), rows(n, ctx));
    let (so, sn): (Vec<RowKey>, Vec<RowKey>) = (
        ro.iter().map(RowKey).collect(),
        rn.iter().map(RowKey).collect(),
    );
    let loc = |row: u32, cell: Option<String>| Location {
        sheet: Some(n.name.clone()),
        row: Some(row as usize),
        cell,
        ..Location::default()
    };
    for step in align(&so, &sn, ctx) {
        if ctx.expired() || ctx.over_budget() {
            return;
        }
        let Step::Gap(go, gn) = step else { continue };
        let (go, gn): (Vec<usize>, Vec<usize>) = (go.collect(), gn.collect());
        let sim = |i: usize, j: usize| match (ro.get(i), rn.get(j)) {
            (Some(a), Some(b)) => row_similarity(a, b),
            _ => 0.0,
        };
        let width = go
            .iter()
            .filter_map(|&i| ro.get(i))
            .chain(gn.iter().filter_map(|&j| rn.get(j)))
            .map(|r| r.cells.len())
            .max()
            .unwrap_or(1);
        let pairing = Pairing {
            compatible: &|_, _| true,
            similarity: &sim,
            threshold: ROW_SIMILARITY,
            equal_min: 0.0,
            cost: go
                .len()
                .saturating_mul(gn.len())
                .saturating_mul(width.max(1)),
        };
        for p in pair_in_gap(&go, &gn, &pairing, ctx) {
            match p {
                Pair::Both(i, j) => {
                    if let (Some(a), Some(b)) = (ro.get(i), rn.get(j)) {
                        diff_row(ctx, &n.name, a, b, out);
                    }
                }
                Pair::Old(i) => {
                    if let Some(a) = ro.get(i) {
                        let mut c = Change::new(ChangeKind::RowRemoved, loc(a.number, None));
                        c.old = Some(row_text(a));
                        emit(ctx, out, c);
                    }
                }
                Pair::New(j) => {
                    if let Some(b) = rn.get(j) {
                        let mut c = Change::new(ChangeKind::RowAdded, loc(b.number, None));
                        c.new = Some(row_text(b));
                        emit(ctx, out, c);
                    }
                }
            }
        }
    }
}

fn diff_row(ctx: &Ctx, sheet: &str, a: &Row, b: &Row, out: &mut Vec<Change>) {
    let mut cols: Vec<u32> = a.cells.iter().chain(&b.cells).map(|(c, _)| *c).collect();
    cols.sort_unstable();
    cols.dedup();
    fn find<'a>(r: &Row<'a>, c: u32) -> Option<&'a GridCell> {
        r.cells.iter().find(|(d, _)| *d == c).map(|(_, v)| *v)
    }
    for c in cols {
        let (x, y) = (find(a, c), find(b, c));
        let (xv, yv) = (
            x.map(|v| v.value.as_str()).unwrap_or_default(),
            y.map(|v| v.value.as_str()).unwrap_or_default(),
        );
        let (xr, yr) = (
            x.and_then(|v| v.formula.as_ref()),
            y.and_then(|v| v.formula.as_ref()),
        );
        let (xr, yr) = if ctx.formulas() {
            (xr, yr)
        } else {
            (None, None)
        };
        if xv == yv && xr == yr {
            continue;
        }
        let mut ch = Change::new(
            ChangeKind::CellChanged,
            Location {
                sheet: Some(sheet.to_string()),
                cell: Some(address(b.number, c)),
                row: Some(b.number as usize),
                column: Some(c as usize),
                ..Location::default()
            },
        )
        .old(xv)
        .new_text(yv);
        if a.number != b.number {
            ch.from = Some(Location {
                sheet: Some(sheet.to_string()),
                cell: Some(address(a.number, c)),
                row: Some(a.number as usize),
                column: Some(c as usize),
                ..Location::default()
            });
        }
        if xr != yr {
            ch.old_formula = x
                .and_then(|v| v.formula.as_ref())
                .map(|f| f.a1(a.number, c));
            ch.new_formula = y
                .and_then(|v| v.formula.as_ref())
                .map(|f| f.a1(b.number, c));
        }
        emit(ctx, out, ch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xlsx::{Cells, Formula};

    fn grid(rel: &str) -> SheetGrid {
        let mut cells = Cells::new();
        for r in 1..=3u32 {
            let formula = (r == 2).then(|| Formula {
                rel: rel.into(),
                // The same hash for every formula: a collision.
                hash: 7,
            });
            cells.insert(
                (r, 1),
                GridCell {
                    value: "1".into(),
                    formula,
                },
            );
        }
        cells.finish();
        SheetGrid {
            name: "S".into(),
            state: SheetState::Visible,
            cells,
        }
    }

    #[test]
    fn colliding_formula_hashes_do_not_hide_a_change() {
        let r = diff_workbooks(&[grid("A1+1")], &[grid("A1+2")], &Ctx::new(None));
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!(r[0].kind, ChangeKind::CellChanged);
        let same = diff_workbooks(&[grid("A1+1")], &[grid("A1+1")], &Ctx::new(None));
        assert!(same.is_empty());
    }

    #[test]
    fn the_report_text_budget_is_enforced() {
        let (a, b) = (grid("A1+1"), grid("A1+2"));
        let ctx = Ctx::with_budget(None, 10);
        let r = diff_workbooks(&[a], &[b], &ctx);
        assert!(r.is_empty() && ctx.over_budget());
    }
}
