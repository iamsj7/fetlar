//! Cell addresses of a workbook: every non-empty cell of every sheet with its row and column, for callers
//! that must point at a place in a spreadsheet (a search hit says `Budget!C14`).

use crate::error::{invalid, timeout, Result};
use crate::pkg::{parse_xml, Package, S};
use crate::Options;

/// One non-empty cell, as Excel shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellValue {
    /// 1-based row.
    pub row: u32,
    /// 1-based column (A = 1).
    pub col: u32,
    /// The displayed value.
    pub value: String,
}

impl CellValue {
    /// The A1 address without the sheet (`C14`).
    pub fn address(&self) -> String {
        format!("{}{}", column_letters(self.col), self.row)
    }
}

/// The non-empty cells of one sheet, row by row, left to right.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetCells {
    pub name: String,
    pub hidden: bool,
    pub cells: Vec<CellValue>,
}

/// Column number to letters: 1 -> `A`, 28 -> `AB`.
pub fn column_letters(mut n: u32) -> String {
    let mut s = Vec::new();
    while n > 0 {
        s.push(char::from(b'A' + ((n - 1) % 26) as u8));
        n = (n - 1) / 26;
    }
    s.iter().rev().collect()
}

/// Read a file as [`crate::read_bytes`] (or [`crate::read_bytes_as`] with a format) does and, for an
/// `.xlsx` workbook, its cells as [`read_cells`] gives them from the same pass over the sheets. The cells are
/// `None` for other files, and for a workbook where this pass cannot tell what `read_cells` would give (a
/// hidden sheet left out, or the cell or formula limit near); the caller then calls [`read_cells`].
pub fn read_with_cells(
    data: Vec<u8>,
    format: Option<crate::InputFormat>,
    opts: &Options,
) -> Result<(crate::Document, Option<Vec<SheetCells>>)> {
    crate::read_with_cells_inner(data, format, opts)
}

/// Read the cells of an `.xlsx` or old `.xls` workbook (every sheet, hidden ones flagged). Other files are
/// refused.
pub fn read_cells(data: Vec<u8>, opts: &Options) -> Result<Vec<SheetCells>> {
    if data.starts_with(b"\xD0\xCF\x11\xE0") {
        let grids = match crate::xls::open(data, opts)? {
            crate::xls::Container::Workbook(stream) => crate::xls::grids(&stream, opts)?,
            crate::xls::Container::Refused(why) => return Err(invalid(why)),
        };
        return Ok(sheet_cells(grids));
    }
    let pkg = Package::open(data, opts.limits, opts.deadline)?;
    let main = pkg
        .rel_of_type("", "officeDocument")?
        .ok_or_else(|| invalid("Not an Office document (no main part)"))?;
    if !pkg.has(&main) {
        return Err(invalid(
            "The Office file is damaged: its main document part is missing",
        ));
    }
    let src = pkg.text(&main)?;
    let doc = parse_xml(&src)?;
    let tn = doc.root_element().tag_name();
    if (tn.namespace().unwrap_or(""), tn.name()) != (S, "workbook") {
        return Err(invalid("Not an Excel workbook"));
    }
    let grids = crate::xlsx::Xlsx::new(&pkg, &main, false, opts.hidden)?.grids(&doc)?;
    if pkg.expired() {
        return Err(timeout());
    }
    Ok(sheet_cells(grids))
}

fn sheet_cells(grids: Vec<crate::xlsx::SheetGrid>) -> Vec<SheetCells> {
    grids
        .into_iter()
        .map(|g| SheetCells {
            hidden: g.state != crate::xlsx::SheetState::Visible,
            name: g.name,
            cells: g
                .cells
                .into_iter()
                .map(|((row, col), c)| CellValue {
                    row,
                    col,
                    value: c.value,
                })
                .collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters() {
        assert_eq!(column_letters(1), "A");
        assert_eq!(column_letters(26), "Z");
        assert_eq!(column_letters(28), "AB");
        assert_eq!(column_letters(16384), "XFD");
        assert_eq!(
            CellValue {
                row: 14,
                col: 3,
                value: String::new()
            }
            .address(),
            "C14"
        );
    }
}
