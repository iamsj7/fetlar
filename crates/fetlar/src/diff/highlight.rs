//! A copy of the new workbook with the differences marked: changed cells filled blue, added rows green, and
//! a "Changes" sheet that lists every change (sheet, cell, old and new value, formulas).
//!
//! An .xlsx is patched in place: only the cells' style numbers, the styles part and the workbook's sheet
//! list change, and one worksheet is added. Every other part is copied byte for byte, so values, number
//! formats, formulas, column widths, merged cells, charts, pictures, defined names and the like come
//! through exactly as they were. A workbook the patch cannot handle (unusual styles or rows without
//! addresses) and files that are not .xlsx (.xls, CSV, TSV) are written anew with the Excel writer
//! instead: the cell values (numbers stay numbers), formulas and sheet names, with the marks and the
//! Changes sheet, but not number formats, column widths, merged cells, charts or pictures. The result says
//! which way it was made.

use super::sheet::address;
use super::{
    compare, load, Change, ChangeKind, DiffOptions, DiffReport, Loaded, Source,
    DEFAULT_CHANGES_NAME,
};
use crate::error::{invalid, Error, Result};
use crate::pkg::{parse_xml, Package, S};
use crate::write::xlsx::{
    Column, SheetOptions, SheetState as WState, Style, XlsxOptions, XlsxWriter,
};
use crate::write::{Cached, Cell};
use crate::xlsx::{SheetGrid, SheetState};
use crate::InputFormat;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Write};

/// Blue: a cell whose value or formula changed.
const BLUE: &str = "FFBDD7EE";
/// Green: a row that is new.
const GREEN: &str = "FFC6EFCE";
/// Grey: the header of the Changes sheet.
const GREY: &str = "FFD9D9D9";
/// The most characters a cell holds.
const MAX_CELL_CHARS: usize = 32_767;

/// How a copy with the changes marked was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyMode {
    /// The new .xlsx itself, patched: everything but the marks and the Changes sheet is untouched.
    Patched,
    /// Written anew from the cells (values, formulas, sheet names): formats, widths, merges, charts and
    /// pictures are not carried.
    Rebuilt,
}

/// A copy of the new workbook with the changes marked.
#[derive(Debug)]
pub struct HighlightedCopy {
    /// The .xlsx file.
    pub bytes: Vec<u8>,
    /// The differences, as [`diff_bytes`](super::diff_bytes) reports them.
    pub report: DiffReport,
    /// Cells filled blue (changed) or green (in an added row).
    pub marked_cells: usize,
    pub mode: CopyMode,
    /// The name of the sheet that lists the changes.
    pub changes_sheet: String,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
enum Mark {
    Changed,
    Added,
}

type Marks = BTreeMap<String, BTreeMap<(u32, u32), Mark>>;

/// Compare two spreadsheet files on disk and write a copy of the new one with the changes marked.
pub fn highlight_paths(
    old: impl AsRef<std::path::Path>,
    new: impl AsRef<std::path::Path>,
    opts: &DiffOptions,
) -> Result<HighlightedCopy> {
    let read =
        |p: &std::path::Path| std::fs::read(p).map_err(|e| crate::error::io_error(p.display(), &e));
    highlight_bytes_as(
        read(old.as_ref())?,
        InputFormat::from_path(old.as_ref()),
        read(new.as_ref())?,
        InputFormat::from_path(new.as_ref()),
        opts,
    )
}

/// Like [`highlight_paths`], from bytes and the formats where known.
pub fn highlight_bytes_as(
    old: Vec<u8>,
    old_format: Option<InputFormat>,
    new: Vec<u8>,
    new_format: Option<InputFormat>,
    opts: &DiffOptions,
) -> Result<HighlightedCopy> {
    let (a, b) = (load(old, old_format, opts)?, load(new, new_format, opts)?);
    if b.source == Source::Docx || b.source == Source::Pptx {
        return Err(invalid(
            "A copy with the changes highlighted needs spreadsheets: two Excel, CSV or TSV files",
        ));
    }
    let report = compare(&a, &b, opts)?;
    let marks = marks_of(&report, &b.grids);
    let marked_cells = marks.values().map(BTreeMap::len).sum();
    let rows = change_rows(&report);
    if b.source == Source::Xlsx {
        match patch(&b, &marks, &rows, opts) {
            Ok((bytes, name)) => {
                return Ok(HighlightedCopy {
                    bytes,
                    report,
                    marked_cells,
                    mode: CopyMode::Patched,
                    changes_sheet: name,
                })
            }
            // The workbook has something the patch does not handle: write it anew.
            Err(Error::Invalid(_)) => {}
            Err(e) => return Err(e),
        }
    }
    let (bytes, name) = rebuild(&b.grids, &marks, &rows)?;
    Ok(HighlightedCopy {
        bytes,
        report,
        marked_cells,
        mode: CopyMode::Rebuilt,
        changes_sheet: name,
    })
}

/// The cells to fill, by sheet (the new file's names).
fn marks_of(report: &DiffReport, grids: &[SheetGrid]) -> Marks {
    let mut out: Marks = BTreeMap::new();
    for c in &report.changes {
        let Some(sheet) = c.location.sheet.as_deref() else {
            continue;
        };
        match c.kind {
            ChangeKind::CellChanged => {
                if let (Some(r), Some(col)) = (c.location.row, c.location.column) {
                    if let (Ok(r), Ok(col)) = (u32::try_from(r), u32::try_from(col)) {
                        out.entry(sheet.to_string())
                            .or_default()
                            .entry((r, col))
                            .or_insert(Mark::Changed);
                    }
                }
            }
            ChangeKind::RowAdded => {
                let (Some(r), Some(g)) = (
                    c.location.row.and_then(|r| u32::try_from(r).ok()),
                    grids.iter().find(|g| g.name == sheet),
                ) else {
                    continue;
                };
                let m = out.entry(sheet.to_string()).or_default();
                for (&(row, col), _) in g.cells.range((r, 0)..=(r, u32::MAX)) {
                    m.insert((row, col), Mark::Added);
                }
            }
            _ => {}
        }
    }
    out.retain(|_, m| !m.is_empty());
    out
}

/// What a change is called on the Changes sheet.
fn label(k: ChangeKind) -> &'static str {
    match k {
        ChangeKind::CellChanged => "Changed cell",
        ChangeKind::RowAdded => "Added row",
        ChangeKind::RowRemoved => "Removed row",
        ChangeKind::SheetAdded => "Added sheet",
        ChangeKind::SheetRemoved => "Removed sheet",
        ChangeKind::SheetRenamed => "Renamed sheet",
        ChangeKind::SheetVisibilityChanged => "Sheet visibility",
        ChangeKind::Added => "Added",
        ChangeKind::Removed => "Removed",
        ChangeKind::Edited => "Edited",
        ChangeKind::Moved => "Moved",
        ChangeKind::FormatChanged => "Format",
    }
}

const HEADER: [&str; 6] = ["Change", "Sheet", "Cell", "Old", "New", "Formula"];

/// The rows of the Changes sheet (after the header): change, sheet, cell, old, new, formula.
fn change_rows(report: &DiffReport) -> Vec<[String; 6]> {
    report.changes.iter().map(row_of).collect()
}

fn row_of(c: &Change) -> [String; 6] {
    let sheet = c.location.sheet.clone().unwrap_or_default();
    let cell = match c.kind {
        ChangeKind::CellChanged => {
            let at = c.location.cell.clone().unwrap_or_default();
            match c.from.as_ref().and_then(|f| f.cell.as_deref()) {
                Some(was) => format!("{at} (was {was})"),
                None => at,
            }
        }
        ChangeKind::RowAdded => c
            .location
            .row
            .map(|r| format!("Row {r}"))
            .unwrap_or_default(),
        // The row number of a removed row is in the old file.
        ChangeKind::RowRemoved => c
            .location
            .row
            .map(|r| format!("Row {r} (old file)"))
            .unwrap_or_default(),
        _ => String::new(),
    };
    let formula = match (&c.old_formula, &c.new_formula) {
        (None, None) => String::new(),
        (o, n) => format!(
            "{} → {}",
            o.as_deref().unwrap_or("(none)"),
            n.as_deref().unwrap_or("(none)")
        ),
    };
    [
        label(c.kind).to_string(),
        sheet,
        cell,
        c.old.clone().unwrap_or_default(),
        c.new.clone().unwrap_or_default(),
        formula,
    ]
}

/// A sheet name not in `taken` (Excel compares names without regard to case): "Changes", "Changes 2", ...
fn free_name<'a>(taken: impl Iterator<Item = &'a str> + Clone) -> String {
    let used = |n: &str| taken.clone().any(|t| t.eq_ignore_ascii_case(n));
    if !used(DEFAULT_CHANGES_NAME) {
        return DEFAULT_CHANGES_NAME.to_string();
    }
    (2..)
        .map(|i| format!("{DEFAULT_CHANGES_NAME} {i}"))
        .find(|n| !used(n))
        .unwrap_or_else(|| DEFAULT_CHANGES_NAME.to_string())
}

/// Text that is allowed in a cell: control characters XML cannot hold are dropped, the length is capped.
fn clean(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}')
        })
        .take(MAX_CELL_CHARS)
        .collect()
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in clean(s).chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c => o.push(c),
        }
    }
    o
}

// ---------------------------------------------------------------------------------------------------
// Rebuilding with the writer

fn plain_number(s: &str) -> bool {
    let t = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = t.split_once('.').map_or((t, None), |(a, b)| (a, Some(b)));
    !int.is_empty()
        && int.len() + frac.map_or(0, str::len) <= 15
        && int.bytes().all(|b| b.is_ascii_digit())
        && (int == "0" || !int.starts_with('0'))
        && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
}

fn rebuild(grids: &[SheetGrid], marks: &Marks, rows: &[[String; 6]]) -> Result<(Vec<u8>, String)> {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default())?;
    let blue = w.add_style(&Style::new().fill_rgb(0x00BD_D7EE))?;
    let green = w.add_style(&Style::new().fill_rgb(0x00C6_EFCE))?;
    let head = w.add_style(&Style::new().bold().fill_rgb(0x00D9_D9D9))?;
    let wrap = w.add_style(&Style::new().wrap().valign(crate::write::xlsx::VAlign::Top))?;
    for g in grids {
        let state = match g.state {
            SheetState::Visible => WState::Visible,
            SheetState::Hidden => WState::Hidden,
            SheetState::VeryHidden => WState::VeryHidden,
        };
        w.add_sheet(&g.name, SheetOptions::new().state(state))?;
        let sheet_marks = marks.get(&g.name);
        for (&(r, c), cell) in &g.cells {
            let style = match sheet_marks.and_then(|m| m.get(&(r, c))) {
                Some(Mark::Changed) => blue,
                Some(Mark::Added) => green,
                None => crate::write::xlsx::StyleId::DEFAULT,
            };
            let value = clean(&cell.value);
            let formula = cell.formula.as_ref().map(|f| f.a1(r, c));
            let out = match &formula {
                Some(f) => {
                    let body = f.strip_prefix('=').unwrap_or(f);
                    Cell::Formula {
                        formula: body,
                        cached: if plain_number(&value) {
                            Cached::Number(&value)
                        } else {
                            Cached::Text(&value)
                        },
                    }
                }
                None if plain_number(&value) => Cell::Number(&value),
                None => Cell::Text(&value),
            };
            w.write_cell(r.saturating_sub(1), c.saturating_sub(1), out, style)?;
        }
    }
    let name = free_name(grids.iter().map(|g| g.name.as_str()));
    let widths = [16.0, 18.0, 16.0, 40.0, 40.0, 36.0];
    let mut so = SheetOptions::new().freeze(1, 0);
    for (i, wd) in widths.iter().enumerate() {
        so = so.column(Column::at(i as u32).width(*wd));
    }
    w.add_sheet(&name, so)?;
    for (i, h) in HEADER.iter().enumerate() {
        w.write_cell(0, i as u32, Cell::Text(h), head)?;
    }
    for (r, row) in rows.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            let t = clean(v);
            if !t.is_empty() {
                w.write_cell(r as u32 + 1, c as u32, Cell::Text(&t), wrap)?;
            }
        }
    }
    Ok((w.finish()?, name))
}

// ---------------------------------------------------------------------------------------------------
// Patching an .xlsx

/// Index of `pat` in `s` at or after `from`.
fn find_from(s: &str, pat: &str, from: usize) -> Option<usize> {
    s.get(from..)?.find(pat).map(|i| i + from)
}

/// The index of the `>` that ends the tag starting at `from` (quotes are skipped).
fn tag_end(s: &str, from: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (i, &b) in s.as_bytes().iter().enumerate().skip(from) {
        match (quote, b) {
            (Some(q), b) if b == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'>') => return Some(i),
            _ => {}
        }
    }
    None
}

/// The value of attribute `name` in the tag text (double-quoted).
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let i = tag.find(&key)? + key.len();
    let rest = tag.get(i..)?;
    rest.get(..rest.find('"')?)
}

/// The tag with attribute `name` set to `value` (added when missing).
fn set_attr(tag: &str, name: &str, value: &str) -> String {
    let key = format!(" {name}=\"");
    if let Some(i) = tag.find(&key) {
        let from = i + key.len();
        if let Some(len) = tag.get(from..).and_then(|r| r.find('"')) {
            return format!(
                "{}{}{}",
                tag.get(..from).unwrap_or(""),
                value,
                tag.get(from + len..).unwrap_or("")
            );
        }
    }
    // At the end of the tag, before `>` or `/>`.
    let body = tag.trim_end_matches('>');
    let (body, close) = match body.strip_suffix('/') {
        Some(b) => (b, "/>"),
        None => (body, ">"),
    };
    format!("{} {name}=\"{value}\"{close}", body.trim_end())
}

/// "C" -> 3
fn col_number(letters: &str) -> Option<u32> {
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    letters.bytes().try_fold(0u32, |n, b| {
        b.is_ascii_uppercase()
            .then(|| n * 26 + u32::from(b - b'A') + 1)
    })
}

/// "C14" -> (14, 3)
fn split_address(a: &str) -> Option<(u32, u32)> {
    let digits = a.find(|c: char| c.is_ascii_digit())?;
    let col = col_number(a.get(..digits)?)?;
    let row: u32 = a.get(digits..)?.parse().ok()?;
    (row > 0).then_some((row, col))
}

fn unsupported(why: &str) -> Error {
    invalid(format!("not patched: {why}"))
}

/// The prefix, with its colon ("x:"), the part's root element is written with; empty for an unprefixed
/// root. The root of a worksheet, styles or workbook part is a SpreadsheetML element, so this is how the
/// part spells every element of that namespace (the OpenXML SDK writes `<x:sheetData>`, `<x:row>`).
fn root_prefix(xml: &str) -> Result<String> {
    let mut at = 0;
    while let Some(p) = find_from(xml, "<", at) {
        match xml.as_bytes().get(p + 1) {
            Some(b'?' | b'!') => at = p + 1,
            _ => {
                let rest = xml.get(p + 1..).unwrap_or("");
                let end = rest
                    .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
                    .unwrap_or(rest.len());
                let name = rest.get(..end).unwrap_or("");
                return Ok(match name.split_once(':') {
                    Some((p, _)) if !p.is_empty() => format!("{p}:"),
                    _ => String::new(),
                });
            }
        }
    }
    Err(unsupported("no root element"))
}

/// The elements the patch reads or writes by name. A part that spells any of them with another prefix than
/// its root's (two prefixes for one namespace, or a foreign element with such a name) is refused.
const PATCHED: [&str; 11] = [
    "sheetData",
    "row",
    "c",
    "cellXfs",
    "xf",
    "fills",
    "fill",
    "fonts",
    "font",
    "sheets",
    "sheet",
];

fn check_prefix(xml: &str, px: &str) -> Result<()> {
    let mut at = 0;
    while let Some(p) = find_from(xml, "<", at) {
        at = p + 1;
        let rest = xml.get(p + 1..).unwrap_or("");
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        let end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
            .unwrap_or(rest.len());
        let name = rest.get(..end).unwrap_or("");
        let (prefix, local) = match name.split_once(':') {
            Some((p, l)) => (format!("{p}:"), l),
            None => (String::new(), name),
        };
        if PATCHED.contains(&local) && prefix != px {
            return Err(unsupported("elements spelled with more than one prefix"));
        }
    }
    Ok(())
}

/// A fragment of unprefixed SpreadsheetML (tags only, no text) with every element written with `px`.
fn prefixed(fragment: &str, px: &str) -> String {
    if px.is_empty() {
        return fragment.to_string();
    }
    let mut out = String::with_capacity(fragment.len() + 16);
    let mut rest = fragment;
    while let Some(i) = rest.find('<') {
        let (a, b) = rest.split_at(i + 1);
        out.push_str(a);
        let b = match b.strip_prefix('/') {
            Some(b) => {
                out.push('/');
                b
            }
            None => b,
        };
        out.push_str(px);
        rest = b;
    }
    out.push_str(rest);
    out
}

/// Every top-level element called `name` inside `body`, with its text.
fn elements<'a>(body: &'a str, name: &str) -> Result<Vec<&'a str>> {
    let open = format!("<{name}");
    let close = format!("</{name}>");
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(start) = find_from(body, &open, at) {
        let after = body.as_bytes().get(start + open.len()).copied();
        if !matches!(after, Some(b' ' | b'>' | b'/' | b'\n' | b'\r' | b'\t')) {
            at = start + open.len();
            continue;
        }
        let te = tag_end(body, start).ok_or_else(|| unsupported("a cut-off tag"))?;
        let end = if body.as_bytes().get(te.wrapping_sub(1)) == Some(&b'/') {
            te + 1
        } else {
            find_from(body, &close, te).ok_or_else(|| unsupported("an unclosed element"))?
                + close.len()
        };
        out.push(
            body.get(start..end)
                .ok_or_else(|| unsupported("bad offsets"))?,
        );
        at = end;
    }
    Ok(out)
}

/// The content type of a plain workbook's main part.
const MAIN_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
/// The most cell formats Excel opens.
const MAX_XFS: usize = 64_000;

/// Say no unless the part is XML the text patch can handle without breaking it: no comments, CDATA or
/// doctype (their text could hold what looks like a tag), and inside every tag only double-quoted
/// attributes, separated by plain spaces, with nothing around the `=`.
fn check_plain(xml: &str) -> Result<()> {
    if xml.contains("<!") {
        return Err(unsupported("a comment, CDATA section or doctype"));
    }
    let mut at = 0;
    while let Some(p) = find_from(xml, "<", at) {
        if xml.as_bytes().get(p + 1) == Some(&b'?') {
            let end = find_from(xml, "?>", p).ok_or_else(|| unsupported("a cut-off tag"))?;
            at = end + 2;
            continue;
        }
        let te = tag_end(xml, p).ok_or_else(|| unsupported("a cut-off tag"))?;
        let tag = xml.get(p..=te).unwrap_or("").as_bytes();
        let mut quoted = false;
        for (i, &b) in tag.iter().enumerate() {
            if quoted {
                quoted = b != b'"';
                continue;
            }
            let near = |j: Option<usize>| j.and_then(|j| tag.get(j)).copied();
            match b {
                b'"' => quoted = true,
                b'\'' | b'\t' | b'\n' | b'\r' => {
                    return Err(unsupported("single quotes or odd spacing inside a tag"))
                }
                b'=' if near(i.checked_sub(1)) == Some(b' ') || near(Some(i + 1)) == Some(b' ') => {
                    return Err(unsupported("spaces around an equals sign"))
                }
                _ => {}
            }
        }
        at = te + 1;
    }
    Ok(())
}

/// The part that holds the relationships of `part`.
fn rels_part_of(part: &str) -> String {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    if dir.is_empty() {
        format!("_rels/{file}.rels")
    } else {
        format!("{dir}/_rels/{file}.rels")
    }
}

/// The macro parts of a workbook (lower case names): the VBA project, what it relates to (its signature)
/// and its relationships. A marked copy is saved as a plain .xlsx, which cannot hold macros.
fn macro_parts(pkg: &Package, rels: &crate::pkg::Rels) -> Result<HashSet<String>> {
    let mut out = HashSet::new();
    for r in rels.iter().filter(|r| r.typ == "vbaProject" && !r.external) {
        out.insert(r.target.to_ascii_lowercase());
        out.insert(rels_part_of(&r.target).to_ascii_lowercase());
        for s in pkg.rels(&r.target)?.iter().filter(|s| !s.external) {
            out.insert(s.target.to_ascii_lowercase());
        }
    }
    Ok(out)
}

/// The workbook's relationships without the one to the VBA project.
fn without_macro_rels(text: &str) -> Result<String> {
    let mut out = text.to_string();
    for el in elements(text, "Relationship")? {
        if attr(el, "Type").is_some_and(|t| t.ends_with("/vbaProject")) {
            out = out.replacen(el, "", 1);
        }
    }
    Ok(out)
}

fn is_macro_type(t: &str) -> bool {
    t.contains("vbaProject") || t.contains("vbaData")
}

/// The content types of a plain workbook: the main part is an ordinary workbook (not a macro-enabled or
/// template one) and the dropped macro parts have no entries.
fn plain_content_types(
    ct: &str,
    main: &str,
    dropped: &HashSet<String>,
    kept_ext: &HashSet<String>,
) -> Result<String> {
    let mut out = ct.to_string();
    let mut found = false;
    for el in elements(ct, "Override")? {
        let part = attr(el, "PartName")
            .unwrap_or("")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        if part == main.to_ascii_lowercase() {
            found = true;
            out = out.replacen(el, &set_attr(el, "ContentType", MAIN_TYPE), 1);
        } else if dropped.contains(&part) || is_macro_type(attr(el, "ContentType").unwrap_or("")) {
            out = out.replacen(el, "", 1);
        }
    }
    for el in elements(ct, "Default")? {
        let ext = attr(el, "Extension").unwrap_or("").to_ascii_lowercase();
        if is_macro_type(attr(el, "ContentType").unwrap_or("")) && !kept_ext.contains(&ext) {
            out = out.replacen(el, "", 1);
        }
    }
    if !found {
        return Err(unsupported("no content type for the workbook"));
    }
    Ok(out)
}

/// The styles part with what the marks need added to it.
struct StyleBook {
    xml: String,
    /// How the part spells SpreadsheetML elements: "" or a prefix with its colon ("x:").
    px: String,
    xfs: Vec<String>,
    fills: usize,
    fonts: usize,
    added: Vec<String>,
    map: HashMap<(u32, Mark), u32>,
    header: Option<u32>,
    body: Option<u32>,
}

impl StyleBook {
    fn new(xml: String) -> Result<StyleBook> {
        check_plain(&xml)?;
        let px = root_prefix(&xml)?;
        check_prefix(&xml, &px)?;
        let section = |name: &str| -> Result<(usize, usize)> {
            let name = format!("{px}{name}");
            let start = xml
                .find(&format!("<{name} "))
                .or_else(|| xml.find(&format!("<{name}>")))
                .ok_or_else(|| unsupported("styles without them"))?;
            let te = tag_end(&xml, start).ok_or_else(|| unsupported("styles cut off"))?;
            if xml.as_bytes().get(te.wrapping_sub(1)) == Some(&b'/') {
                return Err(unsupported("an empty styles section"));
            }
            let end = find_from(&xml, &format!("</{name}>"), te)
                .ok_or_else(|| unsupported("styles cut off"))?;
            Ok((te + 1, end))
        };
        let (xs, xe) = section("cellXfs")?;
        let xfs: Vec<String> = elements(xml.get(xs..xe).unwrap_or(""), &format!("{px}xf"))?
            .into_iter()
            .map(str::to_string)
            .collect();
        if xfs.is_empty() {
            return Err(unsupported("no cell styles"));
        }
        let (fs, fe) = section("fills")?;
        let fills = elements(xml.get(fs..fe).unwrap_or(""), &format!("{px}fill"))?.len();
        let (ns, ne) = section("fonts")?;
        let fonts = elements(xml.get(ns..ne).unwrap_or(""), &format!("{px}font"))?.len();
        Ok(StyleBook {
            xml,
            px,
            xfs,
            fills,
            fonts,
            added: Vec::new(),
            map: HashMap::new(),
            header: None,
            body: None,
        })
    }

    fn fill_id(&self, mark: Mark) -> usize {
        match mark {
            Mark::Changed => self.fills,
            Mark::Added => self.fills + 1,
        }
    }

    fn push(&mut self, xf: String) -> u32 {
        self.added.push(xf);
        u32::try_from(self.xfs.len() + self.added.len() - 1).unwrap_or(0)
    }

    /// The style that is `orig` with the mark's fill.
    fn marked(&mut self, orig: u32, mark: Mark) -> u32 {
        if let Some(&id) = self.map.get(&(orig, mark)) {
            return id;
        }
        let base = self
            .xfs
            .get(orig as usize)
            .or_else(|| self.xfs.first())
            .cloned()
            .unwrap_or_default();
        let te = tag_end(&base, 0).unwrap_or(0);
        let (open, rest) = base.split_at(te + 1);
        let open = set_attr(open, "fillId", &self.fill_id(mark).to_string());
        let open = set_attr(&open, "applyFill", "1");
        let id = self.push(format!("{open}{rest}"));
        self.map.insert((orig, mark), id);
        id
    }

    fn header_style(&mut self) -> u32 {
        if let Some(h) = self.header {
            return h;
        }
        let xf = format!(
            "<xf numFmtId=\"0\" fontId=\"{}\" fillId=\"{}\" borderId=\"0\" xfId=\"0\" applyFont=\"1\" applyFill=\"1\" applyAlignment=\"1\"><alignment vertical=\"top\"/></xf>",
            self.fonts,
            self.fills + 2
        );
        let xf = prefixed(&xf, &self.px);
        let id = self.push(xf);
        self.header = Some(id);
        id
    }

    fn body_style(&mut self) -> u32 {
        if let Some(b) = self.body {
            return b;
        }
        let xf = prefixed(
            "<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyAlignment=\"1\"><alignment vertical=\"top\" wrapText=\"1\"/></xf>",
            &self.px,
        );
        let id = self.push(xf);
        self.body = Some(id);
        id
    }

    fn finish(self) -> Result<String> {
        if self.xfs.len() + self.added.len() > MAX_XFS {
            return Err(unsupported("more cell styles than Excel opens"));
        }
        let px = self.px;
        let mut xml = self.xml;
        let fill = |rgb: &str| {
            format!("<fill><patternFill patternType=\"solid\"><fgColor rgb=\"{rgb}\"/><bgColor indexed=\"64\"/></patternFill></fill>")
        };
        let fills = prefixed(&format!("{}{}{}", fill(BLUE), fill(GREEN), fill(GREY)), &px);
        let font = "<font><b/><sz val=\"11\"/><name val=\"Calibri\"/><family val=\"2\"/></font>";
        let edits = [
            ("fills", fills, self.fills + 3),
            ("fonts", prefixed(font, &px), self.fonts + 1),
            (
                "cellXfs",
                self.added.concat(),
                self.xfs.len() + self.added.len(),
            ),
        ];
        for (name, insert, count) in edits {
            let name = format!("{px}{name}");
            let close = format!("</{name}>");
            let at = xml
                .find(&close)
                .ok_or_else(|| unsupported("styles cut off"))?;
            xml.insert_str(at, &insert);
            let start = xml
                .find(&format!("<{name} "))
                .or_else(|| xml.find(&format!("<{name}>")))
                .ok_or_else(|| unsupported("styles cut off"))?;
            let te = tag_end(&xml, start).ok_or_else(|| unsupported("styles cut off"))?;
            let tag = xml.get(start..=te).unwrap_or("").to_string();
            let fixed = set_attr(&tag, "count", &count.to_string());
            xml.replace_range(start..=te, &fixed);
        }
        Ok(xml)
    }
}

/// A sheet's XML with the marked cells given their style.
fn patch_sheet(
    xml: &str,
    marks: &BTreeMap<(u32, u32), Mark>,
    book: &mut StyleBook,
) -> Result<String> {
    check_plain(xml)?;
    let px = root_prefix(xml)?;
    check_prefix(xml, &px)?;
    let (sheet_data, row_name, cell_name) = (
        format!("{px}sheetData"),
        format!("{px}row"),
        format!("{px}c"),
    );
    let start =
        find_from(xml, &format!("<{sheet_data}"), 0).ok_or_else(|| unsupported("no sheetData"))?;
    let te = tag_end(xml, start).ok_or_else(|| unsupported("a cut-off tag"))?;
    let (head, body, tail) = if xml.as_bytes().get(te.wrapping_sub(1)) == Some(&b'/') {
        (
            xml.get(..start).unwrap_or(""),
            "",
            xml.get(te + 1..).unwrap_or(""),
        )
    } else {
        let close = format!("</{sheet_data}>");
        let end = find_from(xml, &close, te).ok_or_else(|| unsupported("unclosed"))?;
        (
            xml.get(..start).unwrap_or(""),
            xml.get(te + 1..end).unwrap_or(""),
            xml.get(end + close.len()..).unwrap_or(""),
        )
    };
    let mut by_row: BTreeMap<u32, BTreeMap<u32, Mark>> = BTreeMap::new();
    for (&(r, c), &m) in marks {
        by_row.entry(r).or_default().insert(c, m);
    }
    let mut out = String::with_capacity(xml.len() + marks.len() * 24);
    out.push_str(head);
    out.push_str(&format!("<{sheet_data}>"));
    let mut pending = by_row.into_iter().peekable();
    let new_row = |r: u32, cols: &BTreeMap<u32, Mark>, book: &mut StyleBook| {
        let mut s = format!("<{row_name} r=\"{r}\">");
        for (&c, &m) in cols {
            s.push_str(&format!(
                "<{cell_name} r=\"{}\" s=\"{}\"/>",
                address(r, c),
                book.marked(0, m)
            ));
        }
        s.push_str(&format!("</{row_name}>"));
        s
    };
    for row in elements(body, &row_name)? {
        let te = tag_end(row, 0).ok_or_else(|| unsupported("a cut-off tag"))?;
        let open = row.get(..=te).unwrap_or("");
        let n: u32 = attr(open, "r")
            .and_then(|r| r.parse().ok())
            .ok_or_else(|| unsupported("a row without a number"))?;
        while let Some((r, _)) = pending.peek() {
            if *r >= n {
                break;
            }
            if let Some((r, cols)) = pending.next() {
                out.push_str(&new_row(r, &cols, book));
            }
        }
        match pending.peek() {
            Some((r, _)) if *r == n => {
                if let Some((_, cols)) = pending.next() {
                    out.push_str(&patch_row(row, n, &cols, book, &px)?);
                }
            }
            _ => out.push_str(row),
        }
    }
    for (r, cols) in pending {
        out.push_str(&new_row(r, &cols, book));
    }
    out.push_str(&format!("</{sheet_data}>"));
    out.push_str(tail);
    Ok(out)
}

fn patch_row(
    row: &str,
    n: u32,
    cols: &BTreeMap<u32, Mark>,
    book: &mut StyleBook,
    px: &str,
) -> Result<String> {
    let te = tag_end(row, 0).ok_or_else(|| unsupported("a cut-off tag"))?;
    let self_closing = row.as_bytes().get(te.wrapping_sub(1)) == Some(&b'/');
    let open = row.get(..=te).unwrap_or("");
    let open = if self_closing {
        format!(
            "{}>",
            open.get(..open.len().saturating_sub(2)).unwrap_or(open)
        )
    } else {
        open.to_string()
    };
    let inner = if self_closing {
        ""
    } else {
        row.get(te + 1..row.len().saturating_sub(format!("</{px}row>").len()))
            .unwrap_or("")
    };
    let mut out = open;
    let mut todo = cols.iter().peekable();
    for cell in elements(inner, &format!("{px}c"))? {
        let cte = tag_end(cell, 0).ok_or_else(|| unsupported("a cut-off tag"))?;
        let ctag = cell.get(..=cte).unwrap_or("");
        let (_, col) = attr(ctag, "r")
            .and_then(split_address)
            .ok_or_else(|| unsupported("a cell without an address"))?;
        put_missing_before(&mut todo, n, col, &mut out, book, px);
        match todo.peek() {
            Some((&c, &m)) if c == col => {
                todo.next();
                let orig: u32 = attr(ctag, "s").and_then(|s| s.parse().ok()).unwrap_or(0);
                let id = book.marked(orig, m);
                out.push_str(&set_attr(ctag, "s", &id.to_string()));
                out.push_str(cell.get(cte + 1..).unwrap_or(""));
            }
            _ => out.push_str(cell),
        }
    }
    put_missing_before(&mut todo, n, u32::MAX, &mut out, book, px);
    out.push_str(&format!("</{px}row>"));
    Ok(out)
}

/// Cells of the row that are marked but not in the file, up to column `limit`.
fn put_missing_before(
    todo: &mut std::iter::Peekable<std::collections::btree_map::Iter<'_, u32, Mark>>,
    n: u32,
    limit: u32,
    out: &mut String,
    book: &mut StyleBook,
    px: &str,
) {
    while let Some((&c, &m)) = todo.peek() {
        if c >= limit {
            break;
        }
        out.push_str(&format!(
            "<{px}c r=\"{}\" s=\"{}\"/>",
            address(n, c),
            book.marked(0, m)
        ));
        todo.next();
    }
}

/// The Changes sheet as a worksheet part (text in inline strings).
fn changes_sheet_xml(rows: &[[String; 6]], head: u32, body: u32) -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetViews><sheetView workbookViewId=\"0\"><pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/></sheetView></sheetViews><sheetFormatPr defaultRowHeight=\"15\"/><cols>",
    );
    for (i, w) in [16.0, 18.0, 16.0, 40.0, 40.0, 36.0].iter().enumerate() {
        s.push_str(&format!(
            "<col min=\"{0}\" max=\"{0}\" width=\"{w}\" customWidth=\"1\"/>",
            i + 1
        ));
    }
    s.push_str("</cols><sheetData>");
    let cell = |r: u32, c: u32, text: &str, style: u32| {
        format!(
            "<c r=\"{}\" s=\"{style}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
            address(r, c),
            esc(text)
        )
    };
    s.push_str("<row r=\"1\">");
    for (i, h) in HEADER.iter().enumerate() {
        s.push_str(&cell(1, i as u32 + 1, h, head));
    }
    s.push_str("</row>");
    for (i, row) in rows.iter().enumerate() {
        let r = i as u32 + 2;
        s.push_str(&format!("<row r=\"{r}\">"));
        for (c, v) in row.iter().enumerate() {
            if !v.is_empty() {
                s.push_str(&cell(r, c as u32 + 1, v, body));
            }
        }
        s.push_str("</row>");
    }
    s.push_str("</sheetData><pageMargins left=\"0.7\" right=\"0.7\" top=\"0.75\" bottom=\"0.75\" header=\"0.3\" footer=\"0.3\"/></worksheet>");
    s
}

/// Patch the workbook: (the new file's bytes, the name of the Changes sheet).
fn patch(
    b: &Loaded,
    marks: &Marks,
    rows: &[[String; 6]],
    opts: &DiffOptions,
) -> Result<(Vec<u8>, String)> {
    let pkg = Package::open(b.data.clone(), opts.read.limits, opts.read.deadline)?;
    let main = pkg
        .rel_of_type("", "officeDocument")?
        .ok_or_else(|| unsupported("no workbook part"))?;
    let wb_text = pkg.text(&main)?;
    let doc = parse_xml(&wb_text)?;
    check_plain(&wb_text)?;
    let wb_px = root_prefix(&wb_text)?;
    check_prefix(&wb_text, &wb_px)?;
    let rels = pkg.rels(&main)?;
    let dropped = macro_parts(&pkg, &rels)?;
    let mut sheets: Vec<(String, Option<String>)> = Vec::new();
    let mut sheet_ids: Vec<u32> = Vec::new();
    let mut rid_attr = String::new();
    if let Some(list) = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name((S, "sheets")))
    {
        for sh in list.children().filter(|n| n.has_tag_name((S, "sheet"))) {
            let rid = sh.attributes().find(|a| {
                a.name() == "id" && a.namespace().is_some_and(|n| n.ends_with("/relationships"))
            });
            if let Some(a) = rid {
                if let Some(p) = sh.lookup_prefix(a.namespace().unwrap_or("")) {
                    rid_attr = format!("{p}:id");
                }
            }
            sheet_ids.push(
                sh.attribute("sheetId")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
            );
            sheets.push((
                sh.attribute("name").unwrap_or("").to_string(),
                rid.and_then(|a| rels.get(a.value()))
                    .filter(|r| !r.external)
                    .map(|r| r.target.clone()),
            ));
        }
    }
    if rid_attr.is_empty() {
        return Err(unsupported("no relationship prefix"));
    }
    let name = free_name(sheets.iter().map(|(n, _)| n.as_str()));
    let styles_path = pkg
        .rel_of_type(&main, "styles")?
        .ok_or_else(|| unsupported("no styles part"))?;
    let mut book = StyleBook::new(pkg.text(&styles_path)?)?;

    let mut replaced: HashMap<String, Vec<u8>> = HashMap::new();
    for (sname, part) in &sheets {
        let (Some(m), Some(part)) = (marks.get(sname), part) else {
            continue;
        };
        let xml = pkg.text(part)?;
        replaced.insert(
            part.to_ascii_lowercase(),
            patch_sheet(&xml, m, &mut book)?.into_bytes(),
        );
    }
    let (head, body) = (book.header_style(), book.body_style());
    replaced.insert(
        styles_path.to_ascii_lowercase(),
        book.finish()?.into_bytes(),
    );

    // The new part's name and the entries of the package.
    let mut zip = zip::ZipArchive::new(Cursor::new(b.data.as_slice()))
        .map_err(|e| invalid(format!("Not a valid Office file ({e})")))?;
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|n| n.ok().map(std::borrow::Cow::into_owned))
        .collect();
    let mut n = 1;
    let part_name = loop {
        let candidate = format!("xl/worksheets/sheet{n}.xml");
        if !names.iter().any(|x| x.eq_ignore_ascii_case(&candidate)) {
            break candidate;
        }
        n += 1;
    };

    // workbook.xml: the new sheet at the end of the list.
    let rid = {
        let mut i = 1;
        loop {
            let id = format!("rIdChanges{i}");
            if rels.get(&id).is_none() {
                break id;
            }
            i += 1;
        }
    };
    let sheet_id = sheet_ids.iter().max().copied().unwrap_or(0) + 1;
    let at = wb_text
        .find(&format!("</{wb_px}sheets>"))
        .ok_or_else(|| unsupported("an empty sheet list"))?;
    let mut wb_new = wb_text.clone();
    wb_new.insert_str(
        at,
        &format!(
            "<{wb_px}sheet name=\"{}\" sheetId=\"{sheet_id}\" {rid_attr}=\"{rid}\"/>",
            esc(&name)
        ),
    );
    replaced.insert(main.to_ascii_lowercase(), wb_new.into_bytes());

    // The relationship and the content type.
    let rels_name = rels_part_of(&main);
    let rels_text = pkg.text(&rels_name)?;
    check_plain(&rels_text)?;
    let mut rels_new = without_macro_rels(&rels_text)?;
    let at = rels_new
        .rfind("</Relationships>")
        .ok_or_else(|| unsupported("relationships cut off"))?;
    let rel_target = {
        // Relative to the workbook's folder.
        let dir = main.rsplit_once('/').map_or("", |(d, _)| d);
        if dir.is_empty() {
            part_name.clone()
        } else {
            part_name
                .strip_prefix(&format!("{dir}/"))
                .map_or_else(|| format!("/{part_name}"), str::to_string)
        }
    };
    rels_new.insert_str(
        at,
        &format!(
            "<Relationship Id=\"{rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"{rel_target}\"/>"
        ),
    );
    replaced.insert(rels_name.to_ascii_lowercase(), rels_new.into_bytes());
    let ct = pkg.text("[Content_Types].xml")?;
    check_plain(&ct)?;
    let kept_ext: HashSet<String> = names
        .iter()
        .filter(|n| !dropped.contains(&n.to_ascii_lowercase()))
        .filter_map(|n| n.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()))
        .collect();
    let mut ct_new = plain_content_types(&ct, &main, &dropped, &kept_ext)?;
    let at = ct_new
        .rfind("</Types>")
        .ok_or_else(|| unsupported("content types cut off"))?;
    ct_new.insert_str(
        at,
        &format!(
            "<Override PartName=\"/{part_name}\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        ),
    );
    replaced.insert("[content_types].xml".to_string(), ct_new.into_bytes());

    // Write the package: untouched parts are copied as they are.
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let fopts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let limit = opts
        .read
        .limits
        .max_uncompressed_mb
        .saturating_mul(1024 * 1024);
    let mut written: u64 = 0;
    for i in 0..zip.len() {
        let f = zip
            .by_index_raw(i)
            .map_err(|e| invalid(format!("Not a valid Office file ({e})")))?;
        let fname = f
            .name()
            .map(std::borrow::Cow::into_owned)
            .map_err(zip_err)?;
        let key = fname.to_ascii_lowercase();
        if dropped.contains(&key) {
            continue;
        }
        written = written.saturating_add(f.size());
        if written > limit {
            return Err(crate::error::too_large(
                "The workbook expands past the size limit",
            ));
        }
        match replaced.remove(&key) {
            Some(bytes) => {
                drop(f);
                out.start_file(fname, fopts).map_err(zip_err)?;
                out.write_all(&bytes).map_err(|e| invalid(e.to_string()))?;
            }
            None => out.raw_copy_file(f).map_err(zip_err)?,
        }
    }
    // Anything meant to replace a part the package does not have (an unlisted sheet part) means the
    // package is not what it said it was.
    let expected: Vec<&String> = replaced.keys().collect();
    if !expected.is_empty() {
        return Err(unsupported("a part named in the workbook is missing"));
    }
    out.start_file(part_name, fopts).map_err(zip_err)?;
    out.write_all(changes_sheet_xml(rows, head, body).as_bytes())
        .map_err(|e| invalid(e.to_string()))?;
    let bytes = out.finish().map_err(zip_err)?.into_inner();
    Ok((bytes, name))
}

fn zip_err(e: zip::result::ZipError) -> Error {
    invalid(format!("Could not write the workbook ({e})"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const STYLES: &str = "<styleSheet><fonts count=\"1\"><font><sz val=\"11\"/></font></fonts><fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills><borders count=\"1\"><border/></borders><cellXfs count=\"2\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/><xf numFmtId=\"3\" fontId=\"0\" fillId=\"0\" borderId=\"0\" applyNumberFormat=\"1\"><alignment horizontal=\"right\"/></xf></cellXfs></styleSheet>";

    fn marks(list: &[(u32, u32, Mark)]) -> BTreeMap<(u32, u32), Mark> {
        list.iter().map(|&(r, c, m)| ((r, c), m)).collect()
    }

    #[test]
    fn a_marked_cell_keeps_its_own_format_and_gains_the_fill() {
        let mut book = StyleBook::new(STYLES.into()).unwrap();
        let xml = "<worksheet><sheetData><row r=\"1\"><c r=\"A1\" s=\"1\"><v>5</v></c></row></sheetData></worksheet>";
        let out = patch_sheet(xml, &marks(&[(1, 1, Mark::Changed)]), &mut book).unwrap();
        assert!(out.contains("<c r=\"A1\" s=\"2\"><v>5</v></c>"), "{out}");
        let styles = book.finish().unwrap();
        // The new style is the old one (number format 3, alignment) with the first new fill.
        assert!(
            styles.contains("<xf numFmtId=\"3\" fontId=\"0\" fillId=\"2\" borderId=\"0\" applyNumberFormat=\"1\" applyFill=\"1\"><alignment horizontal=\"right\"/></xf>"),
            "{styles}"
        );
        assert!(styles.contains("<fills count=\"5\">") && styles.contains("<cellXfs count=\"3\">"));
    }

    #[test]
    fn missing_cells_and_rows_are_added_in_order() {
        let mut book = StyleBook::new(STYLES.into()).unwrap();
        let xml = "<worksheet><sheetData><row r=\"2\"><c r=\"B2\"><v>1</v></c></row><row r=\"4\"/></sheetData></worksheet>";
        let m = marks(&[
            (1, 1, Mark::Added),
            (2, 1, Mark::Changed),
            (2, 3, Mark::Changed),
            (4, 2, Mark::Added),
            (6, 1, Mark::Added),
        ]);
        let out = patch_sheet(xml, &m, &mut book).unwrap();
        let order: Vec<&str> = out
            .match_indices("r=\"")
            .map(|(i, _)| out[i + 3..].split('"').next().unwrap())
            .collect();
        assert_eq!(
            order,
            ["1", "A1", "2", "A2", "B2", "C2", "4", "B4", "6", "A6"],
            "{out}"
        );
        assert!(out.contains("<row r=\"4\"><c r=\"B4\""), "{out}");
    }

    #[test]
    fn an_empty_sheet_data_gets_rows_and_unnumbered_rows_are_refused() {
        let mut book = StyleBook::new(STYLES.into()).unwrap();
        let out = patch_sheet(
            "<worksheet><sheetData/><pageMargins/></worksheet>",
            &marks(&[(2, 2, Mark::Added)]),
            &mut book,
        )
        .unwrap();
        assert!(
            out.contains("<sheetData><row r=\"2\"><c r=\"B2\"")
                && out.ends_with("<pageMargins/></worksheet>"),
            "{out}"
        );
        let e = patch_sheet(
            "<worksheet><sheetData><row><c><v>1</v></c></row></sheetData></worksheet>",
            &marks(&[(1, 1, Mark::Changed)]),
            &mut book,
        )
        .unwrap_err();
        assert!(matches!(e, Error::Invalid(_)));
    }

    #[test]
    fn styles_without_the_sections_are_refused_so_the_copy_is_written_anew() {
        assert!(StyleBook::new("<styleSheet><cellXfs count=\"0\"/></styleSheet>".into()).is_err());
    }

    #[test]
    fn text_in_the_changes_sheet_is_escaped_and_cleaned() {
        assert_eq!(esc("a<b & \"c\"\u{1}\u{7}"), "a&lt;b &amp; &quot;c&quot;");
        assert!(clean(&"x".repeat(40_000)).len() <= MAX_CELL_CHARS);
    }

    #[test]
    fn tags_the_text_patch_could_break_are_refused() {
        for bad in [
            "<worksheet><sheetData><row r='1'><c r='A1'/></row></sheetData></worksheet>",
            "<worksheet><sheetData><row\tr=\"1\"/></sheetData></worksheet>",
            "<worksheet><sheetData><row r=\"1\"\n s=\"1\"/></sheetData></worksheet>",
            "<worksheet><sheetData><row r = \"1\"/></sheetData></worksheet>",
            "<worksheet><!-- <row r=\"1\"/> --><sheetData/></worksheet>",
            "<worksheet><sheetData><row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t><![CDATA[<c r=\"A1\"/>]]></t></is></c></row></sheetData></worksheet>",
        ] {
            assert!(check_plain(bad).is_err(), "{bad}");
            let mut book = StyleBook::new(STYLES.into()).unwrap();
            assert!(
                patch_sheet(bad, &marks(&[(1, 1, Mark::Changed)]), &mut book).is_err(),
                "{bad}"
            );
        }
        // Quotes and odd characters in text or inside a value, and the prolog, are fine.
        let ok = "<?xml version='1.0' encoding=\"UTF-8\"?>\r\n<worksheet><sheetData><row r=\"1\"><c r=\"A1\" t=\"str\"><f>IF(A2='x',1,2)</f><v>it's</v></c></row></sheetData></worksheet>";
        assert!(check_plain(ok).is_ok());
        assert!(check_plain("<a x=\"p'q\tr\"/>").is_ok());
    }

    #[test]
    fn more_styles_than_excel_opens_are_refused() {
        let xfs =
            "<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/>".repeat(MAX_XFS - 2);
        let styles = STYLES.replace(
            "<cellXfs count=\"2\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/><xf numFmtId=\"3\" fontId=\"0\" fillId=\"0\" borderId=\"0\" applyNumberFormat=\"1\"><alignment horizontal=\"right\"/></xf></cellXfs>",
            &format!("<cellXfs count=\"{}\">{xfs}</cellXfs>", MAX_XFS - 2),
        );
        let mut book = StyleBook::new(styles).unwrap();
        // The Changes sheet's two styles still fit, one more does not.
        book.header_style();
        book.body_style();
        assert!(book.finish().is_ok());
        let mut book = StyleBook::new(STYLES.into()).unwrap();
        book.xfs = vec![String::from("<xf/>"); MAX_XFS];
        let xml = "<worksheet><sheetData><row r=\"1\"><c r=\"A1\"/></row></sheetData></worksheet>";
        patch_sheet(xml, &marks(&[(1, 1, Mark::Changed)]), &mut book).unwrap();
        assert!(book.finish().is_err());
    }

    #[test]
    fn macro_and_template_types_become_a_plain_workbook() {
        let ct = "<Types><Default Extension=\"bin\" ContentType=\"application/vnd.ms-office.vbaProject\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.ms-excel.sheet.macroEnabled.main+xml\"/><Override PartName=\"/xl/vbaProjectSignature.bin\" ContentType=\"application/vnd.ms-office.vbaProjectSignature\"/></Types>";
        let kept = HashSet::new();
        let out = plain_content_types(ct, "xl/workbook.xml", &HashSet::new(), &kept).unwrap();
        assert!(out.contains(MAIN_TYPE), "{out}");
        assert!(
            !out.contains("macroEnabled") && !out.contains("vbaProject"),
            "{out}"
        );
        assert!(out.contains("Extension=\"xml\""));
        assert!(plain_content_types(ct, "xl/other.xml", &HashSet::new(), &kept).is_err());
        let rels = "<Relationships><Relationship Id=\"rId1\" Type=\"http://x/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.microsoft.com/office/2006/relationships/vbaProject\" Target=\"vbaProject.bin\"/></Relationships>";
        let out = without_macro_rels(rels).unwrap();
        assert!(out.contains("rId1") && !out.contains("vbaProject"), "{out}");
    }

    #[test]
    fn numbers_are_typed_only_when_they_are_plain() {
        for s in ["5", "-3", "0.25", "123456789012345"] {
            assert!(plain_number(s), "{s}");
        }
        for s in [
            "007",
            "1,000",
            "1e5",
            "",
            "-",
            ".5",
            "5.",
            "1234567890123456",
            "+1",
        ] {
            assert!(!plain_number(s), "{s}");
        }
    }
}
