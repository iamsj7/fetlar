//! Charts (as a data table from their cached values) and SmartArt (as list items), shared by Word and PowerPoint.

use crate::error::Result;
use crate::model::{table, Block, ChartInfo, GanttTask, Kind};
use crate::numfmt::{format_number, is_date_format};
use crate::pkg::{parse_xml, Package, A, C, DGM};
use crate::util::{int_or, strip};
use crate::xml::{attr, child, children, find_desc, iter, join_text, kids, path, text};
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
    // Per series: raw numbers by point and the format code they are shown with; whether it is invisible.
    let mut raws: Vec<Raw> = Vec::new();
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
        let mut raw_vals: BTreeMap<i64, f64> = BTreeMap::new();
        let mut raw_code: Option<String> = None;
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
                if let Some(v) = parse_float(raw) {
                    raw_vals.insert(int_or(pt.attribute("idx"), 0), v);
                    if raw_code.is_none() {
                        raw_code = code.map(str::to_string);
                    }
                }
                vals.insert(
                    int_or(pt.attribute("idx"), 0),
                    format_cached(raw, code, date1904),
                );
            }
        }
        series.push((name, cats, vals));
        raws.push(Raw {
            vals: raw_vals,
            code: raw_code,
            helper: invisible(ser),
        });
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
    let mut info = chart_info(root, &raws);
    let gantt = gantt(root, &series, &raws, date1904);
    if let Some(g) = gantt {
        info.timeline = g;
    }
    // A Gantt chart's invisible start column is not printed: the timeline says it in dates.
    let hidden: Vec<usize> = if info.timeline.is_empty() {
        Vec::new()
    } else {
        info.helper_series.clone()
    };
    let mut rows = vec![std::iter::once(String::new())
        .chain(
            series
                .iter()
                .enumerate()
                .filter(|(k, _)| !hidden.contains(k))
                .map(|(k, s)| {
                    if s.0.is_empty() {
                        format!("Series {}", k + 1)
                    } else {
                        s.0.clone()
                    }
                }),
        )
        .collect::<Vec<_>>()];
    for i in idxs {
        let mut row = vec![cats.get(&i).cloned().unwrap_or_else(|| (i + 1).to_string())];
        row.extend(
            series
                .iter()
                .enumerate()
                .filter(|(k, _)| !hidden.contains(k))
                .map(|(_, s)| s.2.get(&i).cloned().unwrap_or_default()),
        );
        rows.push(row);
    }
    Ok(table(rows, None, 1).map(|mut t| {
        t.kind = Kind::Chart;
        t.title = Some(title);
        t.with_chart(info)
    }))
}

/// A series' raw numbers, the format code they are shown with, and whether it is an invisible helper.
struct Raw {
    vals: BTreeMap<i64, f64>,
    code: Option<String>,
    helper: bool,
}

/// A series with no fill and no line: drawn invisibly (the start offset of a Gantt chart, for instance).
fn invisible(ser: roxmltree::Node) -> bool {
    let Some(sp) = child(ser, C, "spPr") else {
        return false;
    };
    child(sp, A, "noFill").is_some()
        && child(sp, A, "ln").is_some_and(|ln| child(ln, A, "noFill").is_some())
}

/// The plot elements of a chart (`c:barChart` and the like), in order.
fn plots<'a>(root: roxmltree::Node<'a, 'a>) -> Vec<roxmltree::Node<'a, 'a>> {
    path(root, &[(C, "chart"), (C, "plotArea")])
        .map(|pa| {
            kids(pa)
                .filter(|k| {
                    k.tag_name().namespace() == Some(C) && k.tag_name().name().ends_with("Chart")
                })
                .collect()
        })
        .unwrap_or_default()
}

fn plot_type(p: roxmltree::Node) -> String {
    let name = p.tag_name().name();
    let base = name.trim_end_matches("Chart").trim_end_matches("3D");
    match base {
        "bar" => match child(p, C, "barDir").and_then(|d| d.attribute("val")) {
            Some("bar") => "bar".into(),
            _ => "column".into(),
        },
        "ofPie" => "pie".into(),
        other => other.into(),
    }
}

fn stacked_plot(p: roxmltree::Node) -> bool {
    matches!(
        child(p, C, "grouping").and_then(|g| g.attribute("val")),
        Some("stacked" | "percentStacked")
    )
}

/// Type, stacking, axis titles and helper series of a chart.
fn chart_info(root: roxmltree::Node, raws: &[Raw]) -> ChartInfo {
    let ps = plots(root);
    let mut types: Vec<String> = ps.iter().map(|p| plot_type(*p)).collect();
    types.dedup();
    let chart_type = match types.len() {
        0 => String::new(),
        1 => types.first().cloned().unwrap_or_default(),
        _ => "combo".to_string(),
    };
    let axes = path(root, &[(C, "chart"), (C, "plotArea")])
        .map(|pa| {
            kids(pa)
                .filter(|k| {
                    k.tag_name().namespace() == Some(C)
                        && matches!(k.tag_name().name(), "catAx" | "valAx" | "dateAx" | "serAx")
                })
                .filter_map(|ax| child(ax, C, "title"))
                .map(|t| strip(&join_text(t, A, "t")).to_string())
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default();
    ChartInfo {
        chart_type,
        stacked: ps.iter().any(|p| stacked_plot(*p)),
        axes,
        helper_series: raws
            .iter()
            .enumerate()
            .filter(|(_, r)| r.helper)
            .map(|(i, _)| i)
            .collect(),
        timeline: Vec::new(),
    }
}

/// The Gantt rule (spec 6.3): a stacked horizontal bar chart whose first series is an invisible helper holding
/// dates; the next series is the duration. Dates are shown in the file's own date format.
fn gantt(
    root: roxmltree::Node,
    series: &[Series],
    raws: &[Raw],
    date1904: bool,
) -> Option<Vec<GanttTask>> {
    let ps = plots(root);
    let [plot] = ps.as_slice() else { return None };
    if plot.tag_name().name() != "barChart"
        || plot_type(*plot) != "bar"
        || !stacked_plot(*plot)
        || !raws.first()?.helper
    {
        return None;
    }
    let (start, dur) = (raws.first()?, raws.get(1)?);
    // The format: the start series' own, else the value axis's.
    let axis_code = path(root, &[(C, "chart"), (C, "plotArea")])
        .and_then(|pa| children(pa, C, "valAx").next())
        .and_then(|ax| child(ax, C, "numFmt"))
        .and_then(|n| n.attribute("formatCode"));
    let code = [start.code.as_deref(), axis_code]
        .into_iter()
        .flatten()
        .find(|c| is_date_format(c))?;
    let cats = &series.first()?.1;
    let cats = if cats.is_empty() {
        series
            .iter()
            .map(|s| &s.1)
            .find(|c| !c.is_empty())
            .unwrap_or(cats)
    } else {
        cats
    };
    let mut out = Vec::new();
    for (i, s) in &start.vals {
        let Some(d) = dur.vals.get(i) else { continue };
        let dur_code = dur.code.as_deref().unwrap_or("General");
        out.push(GanttTask {
            task: cats.get(i).cloned().unwrap_or_else(|| (i + 1).to_string()),
            start: strip(&format_number(*s, code, date1904)).to_string(),
            end: strip(&format_number(*s + *d, code, date1904)).to_string(),
            duration: strip(&format_number(*d, dur_code, date1904)).to_string(),
        });
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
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

/// SmartArt as its structure (a diagram block) when its layout is a hierarchy, process or cycle and diagrams
/// are on; otherwise as the flat list of its text.
pub fn smartart_blocks(
    pkg: &Package,
    data: &str,
    layout: Option<&str>,
    mode: crate::DiagramMode,
) -> Result<Vec<Block>> {
    if mode != crate::DiagramMode::Off {
        if let Some(d) = crate::diagram::smartart::smartart(pkg, data, layout)? {
            let rtl = d.nodes.iter().filter(|n| n.rtl).count() * 2 > d.nodes.len();
            let text = crate::diagram::render::lines(&d, rtl).join("\n");
            return Ok(vec![Block::diagram(text, rtl, d)]);
        }
    }
    smartart(pkg, data)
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
