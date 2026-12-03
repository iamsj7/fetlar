//! A read document cut into locations: the unit the index stores and a search result points to.
//!
//! - Word and HTML: one location per section, named after the nearest heading (`4.2 Payment terms`); text
//!   before the first heading is "Start of document".
//! - Excel: one location per sheet (`Sheet: Budget`); a very large sheet is split in parts.
//! - PowerPoint: one location per slide (`Slide 3: Title`), speaker notes included.
//! - CSV and TSV: `Table`.
//!
//! Every location's text is one line per paragraph or table row (cells joined by ` | `).
//!
//! Spreadsheet places also keep the address of every cell of every line (`cells`, see [`CELLS_HELP`]), read
//! with [`fetlar::cells`], so a hit can say `Budget!C14`.

use fetlar::cells::SheetCells;
use fetlar::{Block, DocKind, Document, Kind, Page};
use std::collections::HashSet;
use std::time::Instant;

/// A location text longer than this is split, so a snippet stays quick and a hit stays specific.
const MAX_CHARS: usize = 20_000;

/// How the `cells` of a [`Location`] are written: the first line is the sheet name, then one line per line
/// of the text: `ROW:COL,COL,...@BLOCK.ROW` with a column's letters for each ` | `-separated cell (`-` for a
/// cell whose address is not known) and, after the `@`, where the row is in the read sheet: the number of the
/// table block on the page and the row in it (0 is the first row). The `@` part is missing in places indexed
/// before it was added. A line that is not a table row has nothing.
pub const CELLS_HELP: &str = "sheet name, then ROW:COLS@BLOCK.ROW per line";

/// One searchable place in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// Human label: sheet name, slide, or section heading.
    pub label: String,
    pub text: String,
    /// Spreadsheets only: the cell addresses of the text, when they could be matched up.
    pub cells: Option<String>,
}

/// One line of a location with the addresses of its cells.
struct Line {
    text: String,
    cells: Option<String>,
}

impl Line {
    fn plain(text: String) -> Line {
        Line { text, cells: None }
    }
}

/// The file kind name stored in the index and used by `--type`.
pub fn kind_of_extension(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "docx" | "docm" | "dotx" | "dotm" => "docx",
        "xlsx" | "xlsm" | "xltx" | "xltm" => "xlsx",
        "xls" | "xlt" => "xls",
        "pptx" | "pptm" | "potx" | "potm" | "ppsx" | "ppsm" => "pptx",
        "csv" => "csv",
        "tsv" => "tsv",
        "html" | "htm" => "html",
        // Old binary Word and PowerPoint files cannot be read yet; they are listed as unsupported.
        "doc" | "dot" => "doc",
        "ppt" | "pps" => "ppt",
        _ => return None,
    })
}

/// Every kind name a user may give to `--types` or `--type`.
pub const KINDS: [&str; 9] = [
    "docx", "xlsx", "xls", "pptx", "csv", "tsv", "html", "doc", "ppt",
];

/// The locations of a document. Empty locations are left out.
pub fn locations(doc: &Document) -> Vec<Location> {
    locations_with_cells(doc, None, None)
}

/// Like [`locations`], and for a workbook with the cell addresses read from `sheets`.
pub fn locations_with_cells(
    doc: &Document,
    sheets: Option<&[SheetCells]>,
    deadline: Option<Instant>,
) -> Vec<Location> {
    let mut out = Vec::new();
    match doc.kind {
        DocKind::Xlsx => {
            for p in &doc.pages {
                let name = sheet_name(p);
                let grid = sheets.and_then(|s| s.iter().find(|g| g.name == name));
                sheet_into(&mut out, p, &name, grid, deadline);
            }
        }
        DocKind::Pptx => {
            for p in &doc.pages {
                let title = p
                    .blocks
                    .iter()
                    .find(|b| b.kind == Kind::Heading && !b.text.trim().is_empty())
                    .map(|b| b.text.trim().to_string());
                let label = match title {
                    Some(t) => format!("Slide {}: {}", p.number, one_line(&t, 80)),
                    None => format!("Slide {}", p.number),
                };
                push_split(&mut out, &label, lines_of(&p.blocks), None);
            }
        }
        DocKind::Csv | DocKind::Tsv => {
            for p in &doc.pages {
                push_split(&mut out, "Table", lines_of(&p.blocks), None);
            }
        }
        _ => {
            let mut seen_edges = HashSet::new();
            for p in &doc.pages {
                sections(&mut out, &p.blocks, &mut seen_edges);
            }
        }
    }
    out
}

fn sheet_name(p: &Page) -> String {
    p.title.clone().unwrap_or_else(|| format!("{}", p.number))
}

fn sheet_into(
    out: &mut Vec<Location>,
    p: &Page,
    name: &str,
    grid: Option<&SheetCells>,
    deadline: Option<Instant>,
) {
    let lines = sheet_lines(&p.blocks, grid, deadline);
    push_split(out, &format!("Sheet: {name}"), lines, grid.map(|_| name));
}

/// The locations of one sheet of a workbook read a sheet at a time ([`fetlar::cells::read_by_sheet`]): with
/// `grid` (the sheet's own cells) what [`locations_with_cells`] gives for this page, and, when the cells may
/// still have to be dropped, the locations without them (`None` when they are the same ones with `cells`
/// left out).
fn sheet_locations(
    p: &Page,
    grid: Option<&SheetCells>,
    deadline: Option<Instant>,
) -> (Vec<Location>, Option<Vec<Location>>) {
    let name = sheet_name(p);
    let mut with = Vec::new();
    sheet_into(&mut with, p, &name, grid, deadline);
    // With cells a table title's line breaks become spaces; without them they stay.
    let differs = grid.is_some()
        && p.blocks
            .iter()
            .any(|b| b.is_table() && b.title.as_deref().is_some_and(|t| t.contains('\n')));
    let without = differs.then(|| {
        let mut v = Vec::new();
        sheet_into(&mut v, p, &name, None, deadline);
        v
    });
    (with, without)
}

/// The locations of an `.xlsx` workbook, cut a sheet at a time while it is read
/// ([`fetlar::cells::read_by_sheet`]): the ones [`locations_with_cells`] gives for the document of
/// [`fetlar::cells::read_with_cells`] with its cells (or, when it gives none, those of
/// [`fetlar::cells::read_cells`]), without the whole document, its cells and its locations in memory at once.
/// A sheet's cells are matched to its text with `align_for` of time from when the sheet was read. `Ok(None)`
/// when the workbook cannot be read this way (see [`fetlar::cells::BySheet::NotRead`]).
pub fn workbook_locations(
    data: Vec<u8>,
    opts: &fetlar::Options,
    align_for: std::time::Duration,
) -> fetlar::Result<Option<Vec<Location>>> {
    let mut parts: Vec<(Vec<Location>, Option<Vec<Location>>)> = Vec::new();
    let read = fetlar::cells::read_by_sheet(data, opts, &mut |page, grid| {
        let deadline = Instant::now() + align_for;
        parts.push(sheet_locations(&page, grid.as_ref(), Some(deadline)));
    })?;
    let fetlar::cells::BySheet::Read { cells } = read else {
        return Ok(None);
    };
    Ok(Some(
        parts
            .into_iter()
            .flat_map(|(with, without)| match (cells, without) {
                (true, _) => with,
                (false, Some(without)) => without,
                (false, None) => with
                    .into_iter()
                    .map(|l| Location { cells: None, ..l })
                    .collect(),
            })
            .collect(),
    ))
}

/// Word and HTML: split at headings.
fn sections(out: &mut Vec<Location>, blocks: &[Block], seen_edges: &mut HashSet<String>) {
    let mut label = String::from("Start of document");
    let mut lines: Vec<Line> = Vec::new();
    for b in blocks {
        // Headers and footers repeat on every page: index each distinct one once.
        if matches!(b.kind, Kind::Header | Kind::Footer) && !seen_edges.insert(b.text.clone()) {
            continue;
        }
        if b.kind == Kind::Heading {
            push_split(out, &label, std::mem::take(&mut lines), None);
            let text = b.text.trim();
            label = match b.label.as_deref().filter(|l| !l.is_empty()) {
                Some(l) if !text.starts_with(l) => format!("{l} {}", one_line(text, 100)),
                _ => one_line(text, 100),
            };
            if label.is_empty() {
                label = "Untitled section".into();
            }
        }
        lines.extend(b.lines().into_iter().map(Line::plain));
    }
    push_split(out, &label, lines, None);
}

fn lines_of(blocks: &[Block]) -> Vec<Line> {
    blocks
        .iter()
        .flat_map(Block::lines)
        .map(Line::plain)
        .collect()
}

fn one_line(s: &str, max: usize) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let cut: String = flat.chars().take(max).collect();
    format!("{cut}…")
}

/// How far ahead in the sheet's cells a table cell is looked for (rows the reader left out, such as hidden
/// ones, are skipped over).
const ALIGN_WINDOW: usize = 4096;
/// The most comparison work spent matching cells to addresses on one sheet (one unit per cell looked at,
/// plus one per 32 characters compared). Past it the rest of the sheet is indexed without addresses.
const ALIGN_BUDGET: u64 = 4_000_000;
/// The clock is read this often (in table cells), not on every one.
const CLOCK_EVERY: u32 = 256;

/// Matching a sheet's table rows to its cell addresses, with a work budget and the read's deadline.
struct Aligner<'a> {
    cells: &'a [fetlar::cells::CellValue],
    at: usize,
    /// The sheet row of the last table row that was matched: the next one is not above it.
    last_row: u32,
    work: u64,
    budget: u64,
    deadline: Option<Instant>,
    ticks: u32,
    stopped: bool,
}

impl<'a> Aligner<'a> {
    fn new(grid: &'a SheetCells, budget: u64, deadline: Option<Instant>) -> Aligner<'a> {
        Aligner {
            cells: &grid.cells,
            at: 0,
            last_row: 0,
            work: 0,
            budget,
            deadline,
            ticks: 0,
            stopped: false,
        }
    }

    /// Whether to go on: false once the budget or the deadline is spent (and for good).
    fn alive(&mut self) -> bool {
        if self.stopped {
            return false;
        }
        self.ticks = self.ticks.wrapping_add(1);
        let late = self.ticks.is_multiple_of(CLOCK_EVERY)
            && self.deadline.is_some_and(|d| Instant::now() >= d);
        if late || self.work >= self.budget {
            self.stopped = true;
        }
        !self.stopped
    }

    /// `ROW:COLS` for a table row, or `None` when none of its cells could be found in the sheet.
    fn row(&mut self, pieces: &[String]) -> Option<String> {
        let mut row: Option<u32> = None;
        let mut cols: Vec<String> = Vec::with_capacity(pieces.len());
        for piece in pieces {
            if piece.trim().is_empty() || !self.alive() {
                cols.push("-".into());
                continue;
            }
            let window = self.cells.get(self.at..).unwrap_or_default();
            let mut found = None;
            for (i, c) in window.iter().take(ALIGN_WINDOW).enumerate() {
                // Cells are in sheet order. Once the row is known its cells are the ones on its row, and
                // a cell of a later row is not this row's (a missing piece must not take the next row's
                // cell); a first piece is never above the row of the last match.
                match row {
                    Some(r) if c.row > r => break,
                    Some(r) if c.row < r => continue,
                    None if c.row < self.last_row => continue,
                    _ => {}
                }
                // Equal text has equal length in bytes (a line break and a space are both one byte), so
                // most cells are passed over without comparing a character.
                self.work += 1;
                if c.value.len() == piece.len() {
                    self.work += piece.len() as u64 / 32;
                    if same_text(&c.value, piece) {
                        found = Some(i);
                        break;
                    }
                }
                if self.work >= self.budget {
                    break;
                }
            }
            let Some(i) = found else {
                cols.push("-".into());
                continue;
            };
            let Some(cell) = self.cells.get(self.at + i) else {
                cols.push("-".into());
                continue;
            };
            self.at += i + 1;
            row = Some(cell.row);
            cols.push(fetlar::cells::column_letters(cell.col));
        }
        if let Some(r) = row {
            self.last_row = r;
        }
        row.map(|r| format!("{r}:{}", cols.join(",")))
    }
}

/// `cell` equals `piece` once the line breaks of `cell` are read as spaces (no allocation).
fn same_text(cell: &str, piece: &str) -> bool {
    cell.chars()
        .map(|c| if c == '\n' { ' ' } else { c })
        .eq(piece.chars())
}

/// The lines of a sheet; the cells of each table row are matched with the sheet's cells in order.
fn sheet_lines(
    blocks: &[Block],
    grid: Option<&SheetCells>,
    deadline: Option<Instant>,
) -> Vec<Line> {
    sheet_lines_budgeted(blocks, grid, deadline, ALIGN_BUDGET).0
}

/// [`sheet_lines`] with the work budget given; also returns the work spent.
fn sheet_lines_budgeted(
    blocks: &[Block],
    grid: Option<&SheetCells>,
    deadline: Option<Instant>,
    budget: u64,
) -> (Vec<Line>, u64) {
    let Some(grid) = grid else {
        return (lines_of(blocks), 0);
    };
    let mut aligner = Aligner::new(grid, budget, deadline);
    let mut out = Vec::new();
    for (bi, b) in blocks.iter().enumerate() {
        if !b.is_table() {
            out.extend(b.lines().into_iter().map(Line::plain));
            continue;
        }
        if let Some(t) = b.title.as_deref().filter(|t| !t.is_empty()) {
            out.push(Line::plain(t.replace('\n', " ")));
        }
        for (ri, row) in b.rows.iter().flatten().enumerate() {
            let pieces: Vec<String> = row.iter().map(|c| c.replace('\n', " ")).collect();
            // Where the row is in the read sheet (block, row in it) goes after the address.
            let cells = aligner.row(&pieces).map(|c| format!("{c}@{bi}.{ri}"));
            out.push(Line {
                text: pieces.join(" | "),
                cells,
            });
        }
    }
    (out, aligner.work)
}

/// Add the lines as one location, or several parts when they are long. `sheet` is the sheet name when the
/// lines carry cell addresses.
fn push_split(out: &mut Vec<Location>, label: &str, lines: Vec<Line>, sheet: Option<&str>) {
    if lines.iter().all(|l| l.text.trim().is_empty()) {
        return;
    }
    let mut part = 1;
    let mut text = String::new();
    let mut cells = String::new();
    let mut chars = 0;
    let mut parts: Vec<(String, String)> = Vec::new();
    for line in lines {
        let n = line.text.chars().count();
        if chars > 0 && chars + n > MAX_CHARS {
            parts.push((std::mem::take(&mut text), std::mem::take(&mut cells)));
            chars = 0;
        }
        if !text.is_empty() {
            text.push('\n');
            cells.push('\n');
        }
        text.push_str(&line.text);
        if let Some(c) = &line.cells {
            cells.push_str(c);
        }
        chars += n + 1;
    }
    if !text.is_empty() {
        parts.push((text, cells));
    }
    let many = parts.len() > 1;
    for (t, c) in parts {
        let label = if many {
            format!("{label} (part {part})")
        } else {
            label.to_string()
        };
        let cells = sheet
            .filter(|_| c.chars().any(|ch| ch != '\n'))
            .map(|name| format!("{name}\n{c}"));
        out.push(Location {
            label,
            text: t,
            cells,
        });
        part += 1;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    fn doc(kind: DocKind, pages: Vec<Page>) -> Document {
        Document {
            kind,
            pages,
            warnings: Vec::new(),
        }
    }

    fn para(t: &str) -> Block {
        Block::text(Kind::Paragraph, t, None)
    }

    fn heading(t: &str) -> Block {
        Block::text(Kind::Heading, t, None).with_level(1)
    }

    #[test]
    fn word_splits_at_headings() {
        let d = doc(
            DocKind::Docx,
            vec![Page {
                number: 1,
                title: None,
                blocks: vec![
                    para("intro"),
                    heading("4.2 Payment terms"),
                    para("net 30"),
                    heading("5 Notes"),
                    para("later"),
                ],
            }],
        );
        let l = locations(&d);
        let labels: Vec<_> = l.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(
            labels,
            ["Start of document", "4.2 Payment terms", "5 Notes"]
        );
        assert_eq!(l[1].text, "4.2 Payment terms\nnet 30");
    }

    #[test]
    fn sheets_and_slides_are_named() {
        let d = doc(
            DocKind::Xlsx,
            vec![Page {
                number: 1,
                title: Some("Budget".into()),
                blocks: vec![para("x")],
            }],
        );
        assert_eq!(locations(&d)[0].label, "Sheet: Budget");
        let d = doc(
            DocKind::Pptx,
            vec![Page {
                number: 3,
                title: None,
                blocks: vec![heading("Plan"), para("a")],
            }],
        );
        assert_eq!(locations(&d)[0].label, "Slide 3: Plan");
    }

    #[test]
    fn empty_pages_and_long_text() {
        let d = doc(
            DocKind::Csv,
            vec![Page {
                number: 1,
                title: None,
                blocks: vec![para("  ")],
            }],
        );
        assert!(locations(&d).is_empty());
        let big: Vec<Block> = (0..300).map(|_| para(&"x ".repeat(500))).collect();
        let d = doc(
            DocKind::Xlsx,
            vec![Page {
                number: 1,
                title: Some("S".into()),
                blocks: big,
            }],
        );
        let l = locations(&d);
        assert!(l.len() > 1);
        assert_eq!(l[0].label, "Sheet: S (part 1)");
    }

    fn cell(row: u32, col: u32, v: &str) -> fetlar::cells::CellValue {
        fetlar::cells::CellValue {
            row,
            col,
            value: v.into(),
        }
    }

    /// A wide, tall sheet whose table rows never match its cells: the work stays within the budget, the
    /// text is still indexed, and an expired deadline stops the addresses at once.
    #[test]
    fn address_matching_is_bounded_on_a_crafted_sheet() {
        let grid = SheetCells {
            name: "S".into(),
            hidden: false,
            // Every cell has the same length as the pieces below, so each one is compared.
            cells: (0..20_000u32)
                .map(|i| cell(i / 20 + 1, i % 20 + 1, "xxxx"))
                .collect(),
        };
        let rows: Vec<Vec<String>> = (0..5_000).map(|_| vec!["yyyy".to_string(); 40]).collect();
        let mut table = Block::text(Kind::Table, "", None);
        table.rows = Some(rows);
        let blocks = vec![table];
        let t0 = Instant::now();
        let (lines, work) = sheet_lines_budgeted(&blocks, Some(&grid), None, 100_000);
        assert!(t0.elapsed() < std::time::Duration::from_secs(5));
        // Within the budget (one more row may finish its last piece).
        assert!(work <= 100_000 + ALIGN_WINDOW as u64, "{work}");
        assert_eq!(lines.len(), 5_000, "every row is still indexed");
        assert!(lines.iter().all(|l| l.cells.is_none()));
        assert_eq!(lines.first().map(|l| l.text.len()), Some(40 * 4 + 39 * 3));
        // The default budget bounds the same input too.
        let (_, work) = sheet_lines_budgeted(&blocks, Some(&grid), None, ALIGN_BUDGET);
        assert!(work <= ALIGN_BUDGET + ALIGN_WINDOW as u64, "{work}");
        // A deadline that has passed: no addresses are computed for the rest of the sheet.
        let past = Instant::now();
        let (lines, work) = sheet_lines_budgeted(&blocks, Some(&grid), Some(past), ALIGN_BUDGET);
        assert!(
            lines.len() == 5_000 && work <= 256 * ALIGN_WINDOW as u64,
            "{work}"
        );
    }

    #[test]
    fn matching_cells_compares_line_breaks_as_spaces_without_copying() {
        assert!(same_text("a\nb", "a b"));
        assert!(!same_text("a\nb", "a  b"));
        let grid = SheetCells {
            name: "S".into(),
            hidden: false,
            cells: vec![cell(2, 1, "one\ntwo"), cell(2, 2, "x")],
        };
        let mut a = Aligner::new(&grid, ALIGN_BUDGET, None);
        assert_eq!(
            a.row(&["one two".to_string(), "x".to_string()]).as_deref(),
            Some("2:A,B")
        );
    }

    #[test]
    fn a_missing_piece_does_not_take_the_next_rows_cell() {
        // The table row `x | gone | x` has no third cell in the sheet, and the next row also starts with
        // `x`: that cell is the next row's, not the first row's.
        let grid = SheetCells {
            name: "S".into(),
            hidden: false,
            cells: vec![cell(1, 1, "x"), cell(2, 1, "x"), cell(2, 2, "y")],
        };
        let mut a = Aligner::new(&grid, ALIGN_BUDGET, None);
        let first = a.row(&["x".into(), "gone".into(), "x".into()]);
        assert_eq!(first.as_deref(), Some("1:A,-,-"));
        let second = a.row(&["x".into(), "y".into()]);
        assert_eq!(second.as_deref(), Some("2:A,B"));
        // Rows only go forward: a piece that equals a cell above the last matched row is not matched.
        let mut a = Aligner::new(&grid, ALIGN_BUDGET, None);
        assert_eq!(a.row(&["y".into()]).as_deref(), Some("2:B"));
        assert_eq!(a.row(&["x".into()]), None);
    }

    #[test]
    fn extension_kinds() {
        assert_eq!(kind_of_extension("DOCM"), Some("docx"));
        assert_eq!(kind_of_extension("htm"), Some("html"));
        assert_eq!(kind_of_extension("txt"), None);
    }
}
