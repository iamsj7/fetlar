//! Editing Excel files: a cell is found (or made, in order) in the sheet's XML and replaced; its style and
//! everything else in the workbook stay as they were.

use super::xmlx::{close_tag, esc_attr, esc_text, is, open_tag, prefix_of, raw, slice, splice};
use super::{Applied, CellValue, Ctx, Edit};
use crate::error::{invalid, Result};
use crate::pkg::{parse_xml, Package, R, S};
use crate::template::refs::{self, CellRef};
use roxmltree::Node;
use std::ops::Range;

struct SheetInfo {
    name: String,
    sheet_id: String,
    part: String,
}

/// `Sheet!B3`, `'My sheet'!B3` or `B3`: the sheet (if named), the row and the column.
fn parse_address(s: &str) -> Result<(Option<String>, u32, u32)> {
    let s = s.trim();
    let (sheet, cell) = match s.rfind('!') {
        Some(i) => {
            let name = s.get(..i).unwrap_or("");
            let name = match name.strip_prefix('\'').and_then(|n| n.strip_suffix('\'')) {
                Some(q) => q.replace("''", "'"),
                None => name.to_string(),
            };
            (Some(name), s.get(i + 1..).unwrap_or(""))
        }
        None => (None, s),
    };
    let c: CellRef = refs::parse_cell(cell).ok_or_else(|| {
        invalid(format!(
            "\"{s}\" is not a cell address (use B3 or Sheet!B3)"
        ))
    })?;
    Ok((sheet, c.row, c.col))
}

fn sheets(pkg: &Package, main: &str) -> Result<Vec<SheetInfo>> {
    let text = String::from_utf8_lossy(&pkg.read(main)?).into_owned();
    let doc = parse_xml(&text)?;
    let rels = pkg.rels(main)?;
    let mut out = Vec::new();
    for sh in doc.descendants().filter(|n| is(n, S, "sheet")) {
        let name = sh.attribute("name").unwrap_or("").to_string();
        let rid = sh.attribute((R, "id")).unwrap_or("");
        let sheet_id = sh.attribute("sheetId").unwrap_or("").to_string();
        if let Some(r) = rels.get(rid).filter(|r| !r.external) {
            out.push(SheetInfo {
                name,
                sheet_id,
                part: r.target.clone(),
            });
        }
    }
    Ok(out)
}

pub(super) fn apply(ctx: &mut Ctx, edits: &[Edit]) -> Result<()> {
    let main = ctx
        .pkg
        .rel_of_type("", "officeDocument")?
        .ok_or_else(|| invalid("Not an Excel file (no workbook part)"))?;
    let list = sheets(&ctx.pkg, &main)?;
    let mut recalc = false;
    for (i, e) in edits.iter().enumerate() {
        ctx.tick()?;
        let n = i + 1;
        let Edit::Set { cell, value } = e else {
            return Err(invalid(format!(
                "Edit {n}: only \"set\" edits apply to Excel"
            )));
        };
        let (sheet, row, col) =
            parse_address(cell).map_err(|e| invalid(format!("Edit {n}: {e}")))?;
        let info = match &sheet {
            None => list.first(),
            Some(name) => list.iter().find(|s| s.name.eq_ignore_ascii_case(name)),
        }
        .ok_or_else(|| {
            let names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
            invalid(format!(
                "Edit {n}: there is no sheet \"{}\" (sheets: {})",
                sheet.as_deref().unwrap_or(""),
                names.join(", ")
            ))
        })?;
        let had_formula = set_cell(ctx, info, row, col, value, n)?;
        if had_formula {
            drop_calc_entry(ctx, &main, &info.sheet_id, row, col)?;
        }
        recalc = true;
        ctx.applied.push(Applied {
            edit: n,
            location: format!("{}!{}{}", info.name, refs::col_name(col), row),
            count: 1,
        });
    }
    if recalc {
        full_calc_on_load(ctx, &main)?;
    }
    Ok(())
}

fn check_cell_text(s: &str, n: usize) -> Result<()> {
    if s.chars().any(|c| c.is_control() && c != '\t' && c != '\n') {
        return Err(invalid(format!(
            "Edit {n}: the cell text has a control character (only tab and line feed are allowed)"
        )));
    }
    if let Some(c) = super::xmlx::bad_xml_char(s) {
        return Err(invalid(format!(
            "Edit {n}: the cell text has the character {c}, which Excel files cannot hold"
        )));
    }
    if s.chars().count() > 32_767 {
        return Err(invalid(format!(
            "Edit {n}: Excel holds at most 32,767 characters in a cell"
        )));
    }
    Ok(())
}

fn number_text(f: f64) -> String {
    if f == 0.0 {
        "0".into()
    } else {
        format!("{f}")
    }
}

/// The inside of a `c` element and its `t` attribute for a value.
fn cell_body(px: &str, v: &CellValue, n: usize) -> Result<(Option<&'static str>, String)> {
    Ok(match v {
        CellValue::Number(f) => {
            if !f.is_finite() {
                return Err(invalid(format!("Edit {n}: the number is not finite")));
            }
            (None, format!("<{px}v>{}</{px}v>", number_text(*f)))
        }
        CellValue::Bool(b) => (Some("b"), format!("<{px}v>{}</{px}v>", u8::from(*b))),
        CellValue::Text(t) => {
            check_cell_text(t, n)?;
            (
                Some("inlineStr"),
                format!(
                    "<{px}is><{px}t xml:space=\"preserve\">{}</{px}t></{px}is>",
                    esc_text(t)
                ),
            )
        }
        CellValue::Formula(f) => {
            check_cell_text(f, n)?;
            if f.trim().is_empty() {
                return Err(invalid(format!("Edit {n}: the formula is empty")));
            }
            if f.chars().count() > 8_192 {
                return Err(invalid(format!(
                    "Edit {n}: Excel formulas are at most 8,192 characters"
                )));
            }
            (
                None,
                format!("<{px}f>{}</{px}f><{px}v></{px}v>", esc_text(f)),
            )
        }
    })
}

struct CellAt<'a, 'i> {
    node: Node<'a, 'i>,
    col: u32,
}

/// The cells of a row with their columns (a cell without `r` follows the one before it).
fn row_cells<'a, 'i>(row: Node<'a, 'i>) -> Vec<CellAt<'a, 'i>> {
    let mut out = Vec::new();
    let mut cur = 0u32;
    for c in row.children().filter(|c| is(c, S, "c")) {
        let col = c
            .attribute("r")
            .and_then(refs::parse_cell)
            .map_or(cur + 1, |r| r.col);
        cur = col;
        out.push(CellAt { node: c, col });
    }
    out
}

fn set_attr_value(raw_tag: &str, name: &str, value: &str) -> String {
    let pat = format!(" {name}=\"");
    match raw_tag.find(&pat) {
        Some(i) => {
            let from = i + pat.len();
            let rest = raw_tag.get(from..).unwrap_or("");
            let end = rest.find('"').unwrap_or(0);
            format!(
                "{}{value}{}",
                slice(raw_tag, 0..from),
                rest.get(end..).unwrap_or("")
            )
        }
        None => raw_tag.to_string(),
    }
}

/// Add an attribute to the start tag of `raw_el` (an element of attributes in plain quotes).
fn add_attr(raw_el: &str, attr: &str) -> String {
    let gt = raw_el.find('>').unwrap_or(raw_el.len());
    let end = if raw_el.get(..gt).is_some_and(|h| h.ends_with('/')) {
        gt - 1
    } else {
        gt
    };
    format!(
        "{}{attr}{}",
        slice(raw_el, 0..end),
        raw_el.get(end..).unwrap_or("")
    )
}

/// The attributes of `el`'s start tag as written, with their prefixes and the namespace declarations
/// (`xr:uid`, `xmlns:x14ac`), less the un-prefixed attributes named in `drop`. Starts with a space when not
/// empty.
fn kept_attrs(src: &str, el: &Node, drop: &[&str]) -> String {
    let start = el.range().start;
    let head = open_tag(src, el);
    let name_end = head
        .char_indices()
        .skip(1)
        .find(|(_, c)| c.is_whitespace() || *c == '/' || *c == '>')
        .map_or(head.len(), |(i, _)| i);
    let tail = head
        .trim_end_matches('>')
        .trim_end_matches('/')
        .trim_end()
        .len();
    let mut cut: Vec<Range<usize>> = el
        .attributes()
        .filter(|a| a.namespace().is_none() && drop.contains(&a.name()))
        .map(|a| {
            let r = a.range();
            let from = r.start.saturating_sub(start);
            // The space before the attribute goes with it.
            let lead = slice(head, 0..from).len()
                - slice(head, 0..from)
                    .trim_end_matches(char::is_whitespace)
                    .len();
            (from - lead)..r.end.saturating_sub(start)
        })
        .collect();
    cut.sort_by_key(|r| r.start);
    let mut out = String::new();
    let mut at = name_end;
    for r in cut {
        if r.start > at {
            out.push_str(slice(head, at..r.start.min(tail)));
        }
        at = at.max(r.end);
    }
    if at < tail {
        out.push_str(slice(head, at..tail));
    }
    out
}

/// Set one cell. Returns whether the cell held a formula before.
fn set_cell(
    ctx: &mut Ctx,
    info: &SheetInfo,
    row: u32,
    col: u32,
    value: &CellValue,
    n: usize,
) -> Result<bool> {
    let src = ctx.text(&info.part)?;
    let doc = parse_xml(&src)?;
    let root = doc.root_element();
    let px = prefix_of(&root, S);
    let target = format!("{}{row}", refs::col_name(col));
    let sheet_data = root
        .children()
        .find(|c| is(c, S, "sheetData"))
        .ok_or_else(|| invalid(format!("Edit {n}: the sheet has no data section")))?;
    let (t_attr, body) = cell_body(&px, value, n)?;

    // Rows with their numbers.
    let mut rows: Vec<(u32, Node)> = Vec::new();
    let mut cur = 0u32;
    for r in sheet_data.children().filter(|c| is(c, S, "row")) {
        let num = r
            .attribute("r")
            .and_then(|v| v.parse().ok())
            .unwrap_or(cur + 1);
        cur = num;
        rows.push((num, r));
    }
    ctx.tick()?;

    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut had_formula = false;

    // Array formulas and data tables cannot be cut up; shared ones are written out.
    let mut shared_master: Option<(String, (u32, u32), String)> = None;
    for (rnum, r) in &rows {
        for c in row_cells(*r) {
            let Some(f) = c.node.children().find(|k| is(k, S, "f")) else {
                continue;
            };
            let ftype = f.attribute("t").unwrap_or("");
            if matches!(ftype, "array" | "dataTable") {
                if let Some((r1, r2, c1, c2)) = f.attribute("ref").and_then(refs::parse_range) {
                    if (r1..=r2).contains(&row) && (c1..=c2).contains(&col) {
                        return Err(invalid(format!(
                            "Edit {n}: {target} is part of {} formula in {}; change or remove that formula in Excel first",
                            if ftype == "array" { "an array" } else { "a data table" },
                            f.attribute("ref").unwrap_or("")
                        )));
                    }
                }
            }
            if *rnum == row && c.col == col {
                had_formula = true;
                if ftype == "shared" {
                    let text = super::xmlx::text_of(&f);
                    if !text.is_empty() {
                        shared_master = f
                            .attribute("si")
                            .map(|si| (si.to_string(), (row, col), text));
                    }
                }
            }
        }
    }
    // The cell that held the formula others share: each of them gets its own formula.
    if let Some((si, (mr, mc), text)) = &shared_master {
        for (rnum, r) in &rows {
            for c in row_cells(*r) {
                if *rnum == row && c.col == col {
                    continue;
                }
                let Some(f) = c.node.children().find(|k| is(k, S, "f")) else {
                    continue;
                };
                if f.attribute("t") != Some("shared")
                    || f.attribute("si") != Some(si.as_str())
                    || !super::xmlx::text_of(&f).is_empty()
                {
                    continue;
                }
                let segs = refs::parse_formula(text);
                let moved = refs::shift(
                    &segs,
                    i64::from(*rnum) - i64::from(*mr),
                    i64::from(c.col) - i64::from(*mc),
                );
                let expanded = refs::render(&moved, "", &mut |_, r, _, _| Some(i64::from(r)));
                let extra = kept_attrs(&src, &f, &["t", "si", "ref"]);
                edits.push((
                    f.range(),
                    format!("<{px}f{extra}>{}</{px}f>", esc_text(&expanded)),
                ));
            }
        }
    }

    // The new cell, keeping the style of the old one.
    let make = |old: Option<Node>| -> String {
        let mut attrs = format!(" r=\"{target}\"");
        if let Some(o) = old {
            // Cell metadata (dynamic arrays, rich values) belongs to a formula's result.
            let drop: &[&str] = if matches!(value, CellValue::Formula(_)) {
                &["r", "t"]
            } else {
                &["r", "t", "cm", "vm"]
            };
            attrs.push_str(&kept_attrs(&src, &o, drop));
        }
        if let Some(t) = t_attr {
            attrs.push_str(&format!(" t=\"{t}\""));
        }
        format!("<{px}c{attrs}>{body}</{px}c>")
    };

    match rows.iter().find(|(num, _)| *num == row) {
        Some((_, r)) => {
            let cells = row_cells(*r);
            match cells.iter().find(|c| c.col == col) {
                Some(c) => edits.push((c.node.range(), make(Some(c.node)))),
                None => {
                    let new = make(None);
                    if r.has_children() {
                        let at = match cells.iter().find(|c| c.col > col) {
                            Some(next) => next.node.range().start,
                            None => r.range().end - close_tag(&src, r).len(),
                        };
                        edits.push((at..at, new));
                    } else {
                        // `<row r="5"/>` becomes a row with the cell.
                        let rawr = raw(&src, r);
                        let open = rawr.strip_suffix("/>").unwrap_or(rawr).trim_end();
                        edits.push((r.range(), format!("{open}>{new}</{px}row>")));
                    }
                }
            }
        }
        None => {
            let new = format!("<{px}row r=\"{row}\">{}</{px}row>", make(None));
            if sheet_data.has_children() {
                let at = match rows.iter().find(|(num, _)| *num > row) {
                    Some((_, next)) => next.range().start,
                    None => sheet_data.range().end - close_tag(&src, &sheet_data).len(),
                };
                edits.push((at..at, new));
            } else {
                let rawd = raw(&src, &sheet_data);
                let open = rawd.strip_suffix("/>").unwrap_or(rawd).trim_end();
                edits.push((sheet_data.range(), format!("{open}>{new}</{px}sheetData>")));
            }
        }
    }

    // The used range grows to hold the cell.
    if let Some(dim) = root.children().find(|c| is(c, S, "dimension")) {
        if let Some((r1, r2, c1, c2)) = dim.attribute("ref").and_then(refs::parse_range) {
            let (nr1, nr2, nc1, nc2) = (r1.min(row), r2.max(row), c1.min(col), c2.max(col));
            if (nr1, nr2, nc1, nc2) != (r1, r2, c1, c2) {
                edits.push((
                    dim.range(),
                    set_attr_value(
                        raw(&src, &dim),
                        "ref",
                        &refs::range_text(nr1, nr2, nc1, nc2),
                    ),
                ));
            }
        }
    }
    let out = splice(&src, edits);
    ctx.put(&info.part, out)?;
    Ok(had_formula)
}

/// Take the cell out of the calculation chain: Excel repairs a file whose chain names a cell that no
/// longer has a formula.
fn drop_calc_entry(ctx: &mut Ctx, main: &str, sheet_id: &str, row: u32, col: u32) -> Result<()> {
    let Some(part) = ctx.pkg.rel_of_type(main, "calcChain")? else {
        return Ok(());
    };
    if !ctx.has(&part) {
        return Ok(());
    }
    let src = ctx.text(&part)?;
    let doc = parse_xml(&src)?;
    let entries: Vec<Node> = doc.descendants().filter(|n| is(n, S, "c")).collect();
    let mut cur = String::new();
    let target = format!("{}{row}", refs::col_name(col));
    for (k, c) in entries.iter().enumerate() {
        if let Some(i) = c.attribute("i") {
            cur = i.to_string();
        }
        if cur == sheet_id
            && c.attribute("r")
                .is_some_and(|r| r.eq_ignore_ascii_case(&target))
        {
            let mut edits = vec![(c.range(), String::new())];
            // The entries after it that name no sheet follow this one's sheet: keep that true.
            if c.attribute("i").is_some() {
                if let Some(next) = entries.get(k + 1).filter(|x| x.attribute("i").is_none()) {
                    edits.push((
                        next.range(),
                        add_attr(raw(&src, next), &format!(" i=\"{}\"", esc_attr(&cur))),
                    ));
                }
            }
            let out = splice(&src, edits);
            return ctx.put(&part, out);
        }
    }
    Ok(())
}

/// Ask Excel to calculate everything when it opens the file: the cached results of other formulas may
/// depend on what was set.
fn full_calc_on_load(ctx: &mut Ctx, main: &str) -> Result<()> {
    let src = ctx.text(main)?;
    let doc = parse_xml(&src)?;
    let root = doc.root_element();
    let px = prefix_of(&root, S);
    let edit = match root.children().find(|c| is(c, S, "calcPr")) {
        Some(c) => {
            if c.attribute("fullCalcOnLoad") == Some("1") {
                return Ok(());
            }
            let r = raw(&src, &c);
            let new = if c.attribute("fullCalcOnLoad").is_some() {
                set_attr_value(r, "fullCalcOnLoad", "1")
            } else {
                add_attr(r, " fullCalcOnLoad=\"1\"")
            };
            (c.range(), new)
        }
        None => {
            let after = [
                "oleSize",
                "customWorkbookViews",
                "pivotCaches",
                "smartTagPr",
                "smartTagTypes",
                "webPublishing",
                "fileRecoveryPr",
                "webPublishObjects",
                "extLst",
            ];
            let new = format!("<{px}calcPr fullCalcOnLoad=\"1\"/>");
            let at = match root
                .children()
                .find(|c| c.is_element() && after.contains(&c.tag_name().name()))
            {
                Some(n) => n.range().start,
                None => root.range().end - close_tag(&src, &root).len(),
            };
            (at..at, new)
        }
    };
    let out = splice(&src, vec![edit]);
    ctx.put(main, out)
}

/// The sheet, defined and table names of a workbook, which a formula can refer to.
pub(super) fn names(pkg: &Package) -> Result<super::WorkbookNames> {
    let main = pkg
        .rel_of_type("", "officeDocument")?
        .ok_or_else(|| invalid("Not an Excel file (no workbook part)"))?;
    let list = sheets(pkg, &main)?;
    let text = String::from_utf8_lossy(&pkg.read(&main)?).into_owned();
    let doc = parse_xml(&text)?;
    let defined_names = doc
        .descendants()
        .filter(|n| is(n, S, "definedName"))
        .filter_map(|n| n.attribute("name").map(str::to_string))
        .collect();
    let mut tables = Vec::new();
    for sh in &list {
        pkg.check_time()?;
        for r in pkg.rels(&sh.part)?.iter().filter(|r| r.typ == "table") {
            if !r.external && pkg.has(&r.target) {
                let t = String::from_utf8_lossy(&pkg.read(&r.target)?).into_owned();
                let d = parse_xml(&t)?;
                let root = d.root_element();
                if let Some(n) = root
                    .attribute("displayName")
                    .or_else(|| root.attribute("name"))
                {
                    tables.push(n.to_string());
                }
            }
        }
    }
    Ok(super::WorkbookNames {
        sheets: list.into_iter().map(|s| s.name).collect(),
        defined_names,
        tables,
    })
}
