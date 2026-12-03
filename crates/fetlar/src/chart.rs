//! Charts (as a data table from their cached values) and SmartArt (as list items), shared by Word and PowerPoint.

use crate::error::Result;
use crate::model::{table, Block, Kind};
use crate::numfmt::format_number;
use crate::pkg::{parse_xml, Package, A, C, DGM};
use crate::util::{int_or, strip};
use crate::xml::{attr, child, find_desc, iter, join_text, path, text};
use std::collections::{BTreeMap, BTreeSet};

/// A chart as a table: one row per category, one column per series.
/// A chart series: its name, then category labels and values by point index.
type Series = (String, BTreeMap<i64, String>, BTreeMap<i64, String>);

pub fn chart(pkg: &Package, part: &str) -> Result<Option<Block>> {
    if !pkg.has(part) {
        return Ok(None);
    }
    let src = pkg.text(part)?;
    let doc = parse_xml(&src)?;
    let root = doc.root_element();
    // `<c:date1904/>` without a value means true.
    let date1904 = child(root, C, "date1904")
        .is_some_and(|d| !matches!(d.attribute("val"), Some("0" | "false")));
    let title = path(root, &[(C, "chart"), (C, "title")])
        .map(|t| strip(&join_text(t, A, "t")).to_string())
        .unwrap_or_default();
    let mut series: Vec<Series> = Vec::new();
    for ser in iter(root, C, "ser") {
        let name = child(ser, C, "tx")
            .map(|tx| strip(&iter(tx, C, "v").map(text).collect::<Vec<_>>().join(" ")).to_string())
            .unwrap_or_default();
        let mut cats = BTreeMap::new();
        if let Some(cat) = child(ser, C, "cat").or_else(|| child(ser, C, "xVal")) {
            for pt in iter(cat, C, "pt") {
                let v = child(pt, C, "v").map(text).unwrap_or("");
                cats.insert(int_or(pt.attribute("idx"), 0), v.to_string());
            }
        }
        let mut vals = BTreeMap::new();
        if let Some(val) = child(ser, C, "val").or_else(|| child(ser, C, "yVal")) {
            // The cache's format code; when it says General (or nothing), the number format the series' data
            // labels show, as long as it is not linked back to the source.
            let fmt = find_desc(val, C, "formatCode")
                .map(text)
                .filter(|f| !f.is_empty() && !f.eq_ignore_ascii_case("general"))
                .or_else(|| label_format(ser));
            for pt in iter(val, C, "pt") {
                let raw = child(pt, C, "v").map(text).unwrap_or("");
                let code = pt.attribute("formatCode").filter(|c| !c.is_empty()).or(fmt);
                vals.insert(
                    int_or(pt.attribute("idx"), 0),
                    format_cached(raw, code, date1904),
                );
            }
        }
        series.push((name, cats, vals));
    }
    if series.is_empty() {
        return Ok(None);
    }
    let idxs: BTreeSet<i64> = series
        .iter()
        .flat_map(|(_, c, v)| c.keys().chain(v.keys()).copied())
        .collect();
    let empty = BTreeMap::new();
    let cats = series
        .iter()
        .map(|(_, c, _)| c)
        .find(|c| !c.is_empty())
        .unwrap_or(&empty);
    let mut rows = vec![std::iter::once(String::new())
        .chain(series.iter().enumerate().map(|(k, s)| {
            if s.0.is_empty() {
                format!("Series {}", k + 1)
            } else {
                s.0.clone()
            }
        }))
        .collect::<Vec<_>>()];
    for i in idxs {
        let mut row = vec![cats.get(&i).cloned().unwrap_or_else(|| (i + 1).to_string())];
        row.extend(
            series
                .iter()
                .map(|s| s.2.get(&i).cloned().unwrap_or_default()),
        );
        rows.push(row);
    }
    Ok(table(rows, None, 1).map(|mut t| {
        t.kind = Kind::Chart;
        t.title = Some(title);
        t
    }))
}

/// The number format of a series' data labels, when it is its own (not `sourceLinked`).
fn label_format<'a>(ser: roxmltree::Node<'a, 'a>) -> Option<&'a str> {
    let nf = child(ser, C, "dLbls").and_then(|d| child(d, C, "numFmt"))?;
    if matches!(nf.attribute("sourceLinked"), Some("1" | "true")) {
        return None;
    }
    nf.attribute("formatCode")
        .filter(|f| !f.is_empty() && !f.eq_ignore_ascii_case("general"))
}

fn format_cached(raw: &str, code: Option<&str>, date1904: bool) -> String {
    match parse_float(raw) {
        Some(v) => strip(&format_number(
            v,
            code.filter(|c| !c.is_empty()).unwrap_or("General"),
            date1904,
        ))
        .to_string(),
        None => raw.to_string(),
    }
}

/// Python's `float(str)`: surrounding whitespace allowed, also "inf"/"nan" spellings.
pub fn parse_float(raw: &str) -> Option<f64> {
    let s = strip(raw);
    if s.is_empty() {
        return None;
    }
    let s = if s.contains('_') {
        // Python allows single underscores between digits.
        if s.starts_with('_') || s.ends_with('_') || s.contains("__") {
            return None;
        }
        std::borrow::Cow::Owned(s.replace('_', ""))
    } else {
        std::borrow::Cow::Borrowed(s)
    };
    s.parse::<f64>().ok()
}

/// SmartArt text as list items.
pub fn smartart(pkg: &Package, part: &str) -> Result<Vec<Block>> {
    if !pkg.has(part) {
        return Ok(Vec::new());
    }
    let src = pkg.text(part)?;
    let doc = parse_xml(&src)?;
    let mut out = Vec::new();
    for pt in iter(doc.root(), DGM, "pt") {
        if matches!(pt.attribute("type"), Some("parTrans" | "sibTrans" | "pres")) {
            continue;
        }
        let Some(tb) = child(pt, DGM, "t") else {
            continue;
        };
        for p in iter(tb, A, "p") {
            let t = join_text(p, A, "t");
            let t = strip(&t);
            if !t.is_empty() {
                out.push(Block::text(Kind::ListItem, t, None).list(0, false, None));
            }
        }
    }
    let _ = attr; // (namespaced attributes are not needed here)
    Ok(out)
}
