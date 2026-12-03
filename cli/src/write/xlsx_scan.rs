//! A read of the rows before they are written, for what the sheet needs to know first.
//!
//! Streaming writes a sheet's column widths before its first row, and a chart caches the values of the cells
//! it plots; both are only known after the cells are read. When a column is sized `"auto"` (or a sheet has
//! `auto_width`) or a sheet has a chart, the rows are read once more here. Nothing is kept except one number
//! per column and the cells of the chart ranges, so memory stays flat however many rows there are, and the
//! pass is skipped altogether for workbooks that need neither.

use super::{scalar, string_of, Cv, Head, Val};
use fetlar::write::xlsx::{parse_chart_ref, ChartPoint, Range, WidthTracker};
use fetlar::write::DateTime;
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;
use serde_json::Value;
use std::borrow::Cow;

/// Whether a column of a sheet is measured.
#[derive(Default)]
struct Measure {
    all: bool,
    cols: Vec<bool>,
}

impl Measure {
    fn wants(&self, col: usize) -> bool {
        self.all || self.cols.get(col).copied().unwrap_or(false)
    }
    fn any(&self) -> bool {
        self.all || self.cols.iter().any(|c| *c)
    }
}

/// A chart range whose cells are cached: which series of which chart, and what it holds.
struct Want {
    sheet: usize,
    range: Range,
    chart: (usize, usize),
    series: usize,
    role: Role,
    cells: Vec<Point>,
    format: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Categories,
    Values,
    Name,
}

#[derive(Clone)]
enum Point {
    Empty,
    Number(f64),
    Text(String),
}

struct SheetScan {
    measure: Measure,
    tracker: WidthTracker,
    /// Merged ranges that span columns: their text does not decide a column's width.
    merged: MergeSweep,
    /// Indexes into `Scan::wants`.
    wants: Vec<usize>,
    /// Rows that hold wanted cells (first, last), 0-based.
    rows: Option<(u32, u32)>,
}

/// The merged ranges that cover a row, found by sweeping down the sheet: sorted by first row, with the ones
/// that cover the current row kept in an active set, so a row costs what it covers and not every merge.
struct MergeSweep {
    sorted: Vec<Range>,
    next: usize,
    active: Vec<Range>,
    last_row: u32,
}

impl MergeSweep {
    fn new(mut sorted: Vec<Range>) -> MergeSweep {
        sorted.sort_by_key(|m| m.first_row);
        MergeSweep {
            sorted,
            next: 0,
            active: Vec::new(),
            last_row: 0,
        }
    }

    /// The merges that cover `row`. Rows normally come in order; going back starts the sweep again.
    fn at(&mut self, row: u32) -> &[Range] {
        if row < self.last_row {
            self.next = 0;
            self.active.clear();
        }
        self.last_row = row;
        while let Some(m) = self.sorted.get(self.next).filter(|m| m.first_row <= row) {
            self.active.push(*m);
            self.next += 1;
        }
        self.active.retain(|m| m.last_row >= row);
        &self.active
    }
}

struct Scan {
    sheets: Vec<SheetScan>,
    wants: Vec<Want>,
    date1904: bool,
}

/// Whether the workbook needs the pass at all.
pub(super) fn needed(head: &Head) -> bool {
    head.sheets
        .iter()
        .any(|s| s.auto_width || s.cols.iter().flatten().any(|c| c.auto) || !s.charts.is_empty())
}

/// Read the rows of `data` and fill the measured widths and the chart caches of `head`. Cells that do not
/// parse are skipped here; the write itself reports them.
pub(super) fn run(data: &[u8], head: &mut Head) {
    let mut scan = Scan {
        sheets: Vec::new(),
        wants: Vec::new(),
        date1904: head.date1904,
    };
    let names: Vec<String> = head.sheets.iter().map(|s| s.name.to_lowercase()).collect();
    for (si, s) in head.sheets.iter().enumerate() {
        let measure = Measure {
            all: s.auto_width,
            cols: s.cols.iter().map(|c| c.is_some_and(|c| c.auto)).collect(),
        };
        // Only cells that Excel shows over several columns are left out; a merge inside one column counts.
        let merged = s
            .merges
            .iter()
            .filter_map(|m| Range::parse(m).ok())
            .filter(|r| r.first_col != r.last_col)
            .collect();
        let merged = MergeSweep::new(merged);
        scan.sheets.push(SheetScan {
            measure,
            tracker: WidthTracker::new().date1904(head.date1904),
            merged,
            wants: Vec::new(),
            rows: None,
        });
        let own = &s.name;
        for (ci, c) in s.charts.iter().enumerate() {
            for (k, series) in c.series.iter().enumerate() {
                let name = series.name.clone().filter(|n| n.contains('!'));
                let refs = [
                    (series.categories.clone(), Role::Categories),
                    (Some(series.values.clone()), Role::Values),
                    (name, Role::Name),
                ];
                for (r, role) in refs {
                    let Some(r) = r else { continue };
                    let Ok((sheet, range)) = parse_chart_ref(&r, own) else {
                        continue;
                    };
                    let Some(target) = names.iter().position(|n| *n == sheet.to_lowercase()) else {
                        continue;
                    };
                    let n = (range.last_row - range.first_row + 1) as usize
                        * (range.last_col - range.first_col + 1) as usize;
                    scan.wants.push(Want {
                        sheet: target,
                        range,
                        chart: (si, ci),
                        series: k,
                        role,
                        cells: vec![Point::Empty; n],
                        format: None,
                    });
                }
            }
        }
    }
    for (wi, w) in scan.wants.iter().enumerate() {
        let sh = &mut scan.sheets[w.sheet];
        sh.wants.push(wi);
        sh.rows = Some(match sh.rows {
            Some((a, b)) => (a.min(w.range.first_row), b.max(w.range.last_row)),
            None => (w.range.first_row, w.range.last_row),
        });
    }
    let mut de = serde_json::Deserializer::from_slice(data);
    let _ = de.deserialize_map(Doc(&mut scan));
    for (si, s) in head.sheets.iter_mut().enumerate() {
        let sh = &scan.sheets[si];
        if sh.measure.any() {
            s.auto_widths = (0..sh.tracker.columns())
                .map(|c| sh.tracker.width(c))
                .collect();
        }
    }
    for w in scan.wants {
        let Some(chart) = head
            .sheets
            .get_mut(w.chart.0)
            .and_then(|s| s.charts.get_mut(w.chart.1))
        else {
            continue;
        };
        let Some(series) = chart.series.get_mut(w.series) else {
            continue;
        };
        if w.role == Role::Name {
            series.name_cache = match w.cells.first() {
                Some(Point::Text(t)) => Some(t.clone()),
                Some(Point::Number(n)) => Some(n.to_string()),
                _ => None,
            };
        } else if w.role == Role::Categories {
            series.categories_cache = Some(
                w.cells
                    .iter()
                    .map(|p| match p {
                        Point::Empty => ChartPoint::Empty,
                        Point::Number(n) => ChartPoint::Number(*n),
                        Point::Text(t) => ChartPoint::Text(t.clone()),
                    })
                    .collect(),
            );
            series.categories_format = w.format;
        } else {
            series.values_cache = Some(
                w.cells
                    .iter()
                    .map(|p| match p {
                        Point::Number(n) => Some(*n),
                        _ => None,
                    })
                    .collect(),
            );
            series.values_format = w.format;
        }
    }
}

struct Doc<'a>(&'a mut Scan);

impl<'de> Visitor<'de> for Doc<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if key == "sheets" {
                map.next_value_seed(Sheets(&mut *self.0))?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

struct Sheets<'a>(&'a mut Scan);

impl<'de> DeserializeSeed<'de> for Sheets<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Sheets<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a list of sheets")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let mut i = 0;
        while seq
            .next_element_seed(Sheet {
                scan: &mut *self.0,
                index: i,
            })?
            .is_some()
        {
            i += 1;
        }
        Ok(())
    }
}

struct Sheet<'a> {
    scan: &'a mut Scan,
    index: usize,
}

impl<'de> DeserializeSeed<'de> for Sheet<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Sheet<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a sheet")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if key == "rows" {
                map.next_value_seed(Rows {
                    scan: &mut *self.scan,
                    index: self.index,
                })?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

struct Rows<'a> {
    scan: &'a mut Scan,
    index: usize,
}

impl<'de> DeserializeSeed<'de> for Rows<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Rows<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a list of rows")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let mut row = 0u32;
        let measured = self.scan.sheets[self.index].measure.any();
        let wanted = self.scan.sheets[self.index].rows;
        while let Some(raw) = seq.next_element::<&'de RawValue>()? {
            let in_range = wanted.is_some_and(|(a, b)| (a..=b).contains(&row));
            if measured || in_range {
                row_cells(self.scan, self.index, row, raw.get());
            }
            row += 1;
        }
        Ok(())
    }
}

/// The cells of one row, as raw JSON.
fn row_cells(scan: &mut Scan, sheet: usize, row: u32, raw: &str) {
    let cells: Vec<&RawValue> = match raw.as_bytes().first() {
        Some(b'[') => serde_json::from_str(raw).unwrap_or_default(),
        Some(b'{') => match super::parse_object(raw) {
            Ok(o) => o
                .into_iter()
                .find(|(k, _)| k == "cells")
                .and_then(|(_, v)| serde_json::from_str(v.get()).ok())
                .unwrap_or_default(),
            Err(_) => return,
        },
        _ => return,
    };
    // The wants whose rows include this row, found once per row.
    let active: Vec<usize> = scan.sheets[sheet]
        .wants
        .iter()
        .copied()
        .filter(|wi| {
            let r = &scan.wants[*wi].range;
            (r.first_row..=r.last_row).contains(&row)
        })
        .collect();
    let merged_here: Vec<Range> = scan.sheets[sheet].merged.at(row).to_vec();
    for (col, c) in cells.into_iter().enumerate() {
        let col = col as u32;
        let measure = scan.sheets[sheet].measure.wants(col as usize)
            && !merged_here
                .iter()
                .any(|m| (m.first_col..=m.last_col).contains(&col));
        let wanted = active.iter().any(|wi| {
            let r = &scan.wants[*wi].range;
            (r.first_col..=r.last_col).contains(&col)
        });
        if !measure && !wanted {
            continue;
        }
        let Some((val, fmt, bold)) = scan_cell(c.get()) else {
            continue;
        };
        if measure {
            scan.sheets[sheet]
                .tracker
                .add_cell(col, &val.cell(), fmt.as_deref(), bold);
        }
        if wanted {
            let point = point_of(&val, scan.date1904);
            for wi in &active {
                let w = &mut scan.wants[*wi];
                let r = w.range;
                if !(r.first_col..=r.last_col).contains(&col) {
                    continue;
                }
                let at = (row - r.first_row) as usize * (r.last_col - r.first_col + 1) as usize
                    + (col - r.first_col) as usize;
                if let Some(slot) = w.cells.get_mut(at) {
                    *slot = point.clone();
                }
                if w.format.is_none() && matches!(point, Point::Number(_)) {
                    w.format = fmt.clone().or_else(|| default_date_format(&val));
                }
            }
        }
    }
}

fn default_date_format(v: &Val<'_>) -> Option<String> {
    match v {
        Val::Date(d) => Some(
            if d.is_date_only() {
                "yyyy-mm-dd"
            } else {
                "yyyy-mm-dd hh:mm:ss"
            }
            .to_string(),
        ),
        _ => None,
    }
}

fn point_of(v: &Val<'_>, date1904: bool) -> Point {
    let num = |n: &str| n.trim().parse::<f64>().ok().map(Point::Number);
    match v {
        Val::Empty => Point::Empty,
        Val::Text(t) => Point::Text(t.to_string()),
        Val::Number(n) => num(n).unwrap_or(Point::Empty),
        Val::Bool(b) => Point::Text((if *b { "TRUE" } else { "FALSE" }).into()),
        Val::Date(d) => d.to_serial(date1904).map_or(Point::Empty, Point::Number),
        Val::Formula(_, cv) => match cv {
            Cv::None => Point::Empty,
            Cv::Number(n) => num(n).unwrap_or(Point::Empty),
            Cv::Text(t) | Cv::Error(t) => Point::Text(t.to_string()),
            Cv::Bool(b) => Point::Text((if *b { "TRUE" } else { "FALSE" }).into()),
        },
    }
}

/// The value, number format and boldness of a cell, as far as measuring and caching need them.
fn scan_cell(raw: &str) -> Option<(Val<'_>, Option<String>, bool)> {
    if raw.as_bytes().first() != Some(&b'{') {
        return scalar(raw).ok().map(|v| (v, None, false));
    }
    let obj = super::parse_object(raw).ok()?;
    let mut v: Option<&RawValue> = None;
    let mut t: Option<String> = None;
    let mut formula = false;
    let mut fmt: Option<String> = None;
    let mut bold = false;
    for (k, val) in obj {
        let s = val.get();
        match &*k {
            "v" => v = Some(val),
            "t" => t = string_of(s).ok().map(Cow::into_owned),
            "f" => formula = s != "null",
            "fmt" => fmt = string_of(s).ok().map(Cow::into_owned),
            "bold" => bold |= s == "true",
            "style" => {
                if let Ok(sv) = serde_json::from_str::<Value>(s) {
                    bold |= sv
                        .get("font")
                        .and_then(|f| f.get("bold"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                }
            }
            _ => {}
        }
    }
    let value = scalar(v.map_or("null", RawValue::get)).ok()?;
    let val = if formula {
        let cached = match value {
            Val::Text(x) if t.as_deref() == Some("error") => Cv::Error(x),
            Val::Text(x) => Cv::Text(x),
            Val::Number(n) => Cv::Number(n),
            Val::Bool(b) => Cv::Bool(b),
            _ => Cv::None,
        };
        Val::Formula(Cow::Borrowed(""), cached)
    } else {
        match (t.as_deref(), value) {
            (Some("date"), Val::Text(s)) => Val::Date(DateTime::parse(&s).ok()?),
            (Some("text"), Val::Number(n)) => Val::Text(Cow::Borrowed(n)),
            (Some("text"), Val::Bool(b)) => {
                Val::Text(Cow::Borrowed(if b { "TRUE" } else { "FALSE" }))
            }
            (_, other) => other,
        }
    };
    Some((val, fmt, bold))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_merge_sweep_finds_the_merges_over_a_row() {
        let r = |a: &str| Range::parse(a).unwrap();
        let mut s = MergeSweep::new(vec![r("A5:B6"), r("A1:B2"), r("C2:D9")]);
        let rows = |s: &mut MergeSweep, row: u32| s.at(row).len();
        assert_eq!(rows(&mut s, 0), 1);
        assert_eq!(rows(&mut s, 1), 2);
        assert_eq!(rows(&mut s, 2), 1);
        assert_eq!(rows(&mut s, 4), 2);
        assert_eq!(rows(&mut s, 6), 1);
        assert_eq!(rows(&mut s, 9), 0);
        // Going back starts again.
        assert_eq!(rows(&mut s, 1), 2);
    }

    #[test]
    fn sixty_thousand_rows_and_merges_are_fast() {
        let merges: Vec<Range> = (0..60_000u32)
            .rev()
            .map(|i| Range::parse(&format!("A{}:B{}", i + 1, i + 1)).unwrap())
            .collect();
        let mut s = MergeSweep::new(merges);
        let t0 = std::time::Instant::now();
        let mut found = 0;
        for row in 0..60_000u32 {
            found += s.at(row).len();
        }
        assert_eq!(found, 60_000);
        assert!(
            t0.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            t0.elapsed()
        );
    }
}
