//! A document that was read ([`Document`]) written as an Excel workbook.
//!
//! Every page (a sheet, a slide, a Word document) becomes a sheet. Tables go in as rows; the text blocks
//! around them (headings, paragraphs, list items) go in as one cell each, in column A. A cell whose text
//! is a plain number (`1250.5`, `-3`) is written as a number, so it sums; anything else stays text exactly
//! as the reader showed it: `1,250.50`, `12%`, a date, a code with a leading zero. The model has no number
//! formats, so there are none to write. Merged cells of a table are written as merged ranges. Header rows are bold and shaded, right-to-left sheets are
//! right to left, and the columns are as wide as their text (up to 60). The same document always gives
//! the same bytes.

use super::{Column, Range, SheetOptions, Style, StyleId, XlsxOptions, XlsxWriter, MAX_CELL_CHARS};
use crate::error::Result;
use crate::model::{Block, Document, Kind, Page};
use crate::util::has_text;
use crate::write::Cell;
use std::collections::HashSet;
use std::io::Write;

/// Write `doc` as an .xlsx file into `out` and give `out` back.
pub fn write_document<W: Write>(doc: &Document, out: W, opts: &XlsxOptions) -> Result<W> {
    let mut w = XlsxWriter::new(out, opts.clone())?;
    match export(doc, &mut w) {
        Ok(()) => w.finish(),
        Err(e) => {
            w.abandon();
            Err(e)
        }
    }
}

/// `doc` as the bytes of an .xlsx file.
///
/// ```
/// use fetlar::write::xlsx::{from_document, XlsxOptions};
///
/// let csv = b"a,b\n1,2\n".to_vec();
/// let doc = fetlar::read_bytes_as(csv, fetlar::InputFormat::Csv, &fetlar::Options::default()).unwrap();
/// let bytes = from_document(&doc, &XlsxOptions::default()).unwrap();
/// assert!(bytes.starts_with(b"PK"));
/// ```
pub fn from_document(doc: &Document, opts: &XlsxOptions) -> Result<Vec<u8>> {
    write_document(doc, Vec::new(), opts)
}

struct Row {
    cells: Vec<String>,
    head: bool,
}

/// A plain decimal number Excel would read back as the same text: no leading zero or plus sign, no
/// thousands separator, at most 11 digits. Longer ones (phone and ID numbers such as 966501234567) stay text:
/// Excel would show them as 9.66501E+11.
fn plain_number(s: &str) -> bool {
    let body = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = body
        .split_once('.')
        .map_or((body, None), |(i, f)| (i, Some(f)));
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit());
    digits(int)
        && frac.is_none_or(digits)
        && (int == "0" || !int.starts_with('0'))
        && int.len() + frac.map_or(0, str::len) <= 11
        && !(s.starts_with('-') && body.bytes().all(|c| matches!(c, b'0' | b'.')))
        && !frac.is_some_and(|f| f.ends_with('0'))
}

fn clip(s: &str) -> &str {
    if s.encode_utf16().count() <= MAX_CELL_CHARS {
        return s;
    }
    let mut n = 0;
    for (i, c) in s.char_indices() {
        n += c.len_utf16();
        if n > MAX_CELL_CHARS {
            return s.get(..i).unwrap_or_default();
        }
    }
    s
}

/// A merged block of cells: first row, first column, last row, last column (0-based).
type Merge = (u32, u32, u32, u32);

/// The sheet's rows, and the merged cells of its tables.
fn rows_of(page: &Page) -> (Vec<Row>, Vec<Merge>) {
    let mut rows: Vec<Row> = Vec::new();
    let mut merges: Vec<Merge> = Vec::new();
    let plain = |text: String, head: bool| Row {
        cells: vec![text],
        head,
    };
    for (i, b) in page.blocks.iter().enumerate() {
        let gap = |rows: &mut Vec<Row>| {
            if !rows.is_empty() {
                rows.push(Row {
                    cells: Vec::new(),
                    head: false,
                });
            }
        };
        match b.kind {
            Kind::Table | Kind::Chart => {
                gap(&mut rows);
                if let Some(t) = b
                    .title
                    .as_deref()
                    .filter(|t| b.kind == Kind::Chart && has_text(t))
                {
                    rows.push(plain(t.to_string(), true));
                }
                let base = rows.len();
                let height = b.rows.as_ref().map_or(0, Vec::len);
                for s in &b.spans {
                    let width = b
                        .rows
                        .as_ref()
                        .and_then(|r| r.get(s.row))
                        .map_or(0, Vec::len);
                    let last_row = (s.row + s.rowspan).min(height);
                    let last_col = (s.col + s.colspan).min(width);
                    if s.row < last_row
                        && s.col < last_col
                        && (last_row - s.row) * (last_col - s.col) > 1
                    {
                        merges.push((
                            (base + s.row) as u32,
                            s.col as u32,
                            (base + last_row - 1) as u32,
                            (last_col - 1) as u32,
                        ));
                    }
                }
                for (ri, r) in b.rows.iter().flatten().enumerate() {
                    rows.push(Row {
                        cells: r.clone(),
                        head: ri < b.header_rows,
                    });
                }
            }
            Kind::Image | Kind::Header | Kind::Footer => {}
            _ => {
                // The sheet's own name shows as its first heading: it is the sheet's name here.
                if i == 0 && b.kind == Kind::Heading && page.title.as_deref() == Some(&b.text) {
                    continue;
                }
                if !has_text(&b.text) {
                    continue;
                }
                let lines = b.lines();
                if matches!(b.kind, Kind::Heading) {
                    gap(&mut rows);
                }
                for l in lines {
                    let indent = if b.kind == Kind::ListItem {
                        "  ".repeat(b.level.unwrap_or(0).clamp(0, 8) as usize)
                    } else {
                        String::new()
                    };
                    rows.push(plain(format!("{indent}{l}"), b.kind == Kind::Heading));
                }
            }
        }
    }
    (rows, merges)
}

/// A sheet name Excel takes: no `[]:*?/\`, at most 31 characters, not used before.
fn sheet_name(want: &str, fallback: &str, used: &mut HashSet<String>) -> String {
    let clean: String = want
        .chars()
        .map(|c| {
            if matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\') || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let mut base: String = clean.trim().trim_matches('\'').trim().to_string();
    if base.is_empty() || base.eq_ignore_ascii_case("history") {
        base = fallback.to_string();
    }
    let cut = |s: &str, max: usize| -> String {
        let mut n = 0;
        s.chars()
            .take_while(|c| {
                n += c.len_utf16();
                n <= max
            })
            .collect()
    };
    let mut name = cut(&base, 31);
    let mut k = 2;
    while !used.insert(name.to_lowercase()) {
        let tail = format!(" ({k})");
        name = format!("{}{tail}", cut(&base, 31 - tail.chars().count()));
        k += 1;
    }
    name
}

fn export<W: Write>(doc: &Document, w: &mut XlsxWriter<W>) -> Result<()> {
    let head: StyleId = w.add_style(&Style::new().bold().fill_rgb(0x00F2_F2F2))?;
    let mut used = HashSet::new();
    let word = |p: &Page| -> String {
        match doc.kind {
            crate::model::DocKind::Pptx => format!("Slide {}", p.number),
            crate::model::DocKind::Docx => "Document".to_string(),
            _ => format!("Sheet{}", p.number),
        }
    };
    let mut any = false;
    for page in &doc.pages {
        let (rows, merges) = rows_of(page);
        if rows.is_empty() && page.title.is_none() && doc.pages.len() > 1 {
            continue;
        }
        any = true;
        let fallback = word(page);
        let name = sheet_name(
            page.title.as_deref().unwrap_or(&fallback),
            &fallback,
            &mut used,
        );
        let texts = page
            .blocks
            .iter()
            .filter(|b| has_text(&b.text) || b.is_table());
        let (rtl, ltr) = texts.fold((0usize, 0usize), |(r, l), b: &Block| {
            if b.rtl {
                (r + 1, l)
            } else {
                (r, l + 1)
            }
        });
        let mut opts = SheetOptions::new();
        if rtl > ltr {
            opts = opts.rtl();
        }
        let ncols = rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
        for j in 0..ncols {
            // A text row (one cell) does not make column A wide: it can run over the empty cells.
            let widest = rows
                .iter()
                .filter(|r| r.cells.len() > 1 || ncols == 1)
                .filter_map(|r| r.cells.get(j))
                .flat_map(|c| c.lines())
                .map(|l| l.chars().count())
                .max()
                .unwrap_or(0);
            let width = (widest as f64 + 2.0).clamp(8.0, 60.0);
            opts = opts.column(Column::at(j as u32).width(width));
        }
        w.add_sheet(&name, opts)?;
        for (r0, c0, r1, c1) in merges {
            w.merge(Range::new(r0, c0, r1, c1)?)?;
        }
        for r in &rows {
            let style = if r.head { head } else { StyleId::DEFAULT };
            w.write_styled_cells(r.cells.iter().map(|c| {
                let c = clip(c);
                let cell = if c.is_empty() {
                    Cell::Empty
                } else if !r.head && plain_number(c) {
                    Cell::Number(c)
                } else {
                    Cell::Text(c)
                };
                (cell, style)
            }))?;
        }
    }
    if !any {
        w.add_sheet("Sheet1", SheetOptions::new())?;
    }
    Ok(())
}
