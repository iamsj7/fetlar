//! A block of cells.

use super::xml::{cell_ref, col_letters, num};
use super::{MAX_COLUMNS, MAX_ROWS};
use crate::error::{invalid, Error, Result};
use std::fmt;
use std::str::FromStr;

/// A block of cells: first row, first column, last row and last column, all 0-based and included.
///
/// ```
/// use fetlar::write::xlsx::Range;
/// let r: Range = "B2:D10".parse().unwrap();
/// assert_eq!((r.first_row, r.first_col, r.last_row, r.last_col), (1, 1, 9, 3));
/// assert_eq!(r.to_string(), "B2:D10");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Range {
    pub first_row: u32,
    pub first_col: u32,
    pub last_row: u32,
    pub last_col: u32,
}

impl Range {
    /// A range from its top left to its bottom right cell. Fails with [`Error::Invalid`] when the corners
    /// are the wrong way round or outside the sheet.
    pub fn new(first_row: u32, first_col: u32, last_row: u32, last_col: u32) -> Result<Range> {
        let r = Range {
            first_row,
            first_col,
            last_row,
            last_col,
        };
        r.check()?;
        Ok(r)
    }

    /// One cell.
    pub fn cell(row: u32, col: u32) -> Range {
        Range {
            first_row: row,
            first_col: col,
            last_row: row,
            last_col: col,
        }
    }

    /// Read `A1` or `A1:C3` (`$` signs are allowed).
    pub fn parse(s: &str) -> Result<Range> {
        fn cell(s: &str) -> Option<(u32, u32)> {
            let letters = s
                .bytes()
                .take_while(|b| b.is_ascii_alphabetic() || *b == b'$')
                .count();
            let (l, d) = s.split_at(letters);
            let l = l.replace('$', "");
            let d = d.replace('$', "");
            if l.is_empty() || l.len() > 3 || d.is_empty() || !d.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let col = l.bytes().fold(0u32, |a, b| {
                a * 26 + u32::from(b.to_ascii_uppercase().saturating_sub(b'A')) + 1
            });
            let row: u32 = d.parse().ok()?;
            ((1..=MAX_ROWS).contains(&row) && col <= MAX_COLUMNS).then(|| (row - 1, col - 1))
        }
        let bad = || invalid(format!("\"{s}\" is not a cell range such as A1 or A1:C3"));
        let (a, b) = match s.split_once(':') {
            Some((a, b)) => (cell(a).ok_or_else(bad)?, cell(b).ok_or_else(bad)?),
            None => {
                let c = cell(s).ok_or_else(bad)?;
                (c, c)
            }
        };
        Range::new(a.0, a.1, b.0, b.1).map_err(|_| bad())
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.first_row > self.last_row || self.first_col > self.last_col {
            return Err(invalid(
                "A range must go from its top left cell to its bottom right cell",
            ));
        }
        if self.last_row >= MAX_ROWS || self.last_col >= MAX_COLUMNS {
            return Err(invalid("A range is outside the sheet"));
        }
        Ok(())
    }

    /// Whether the two ranges share a cell.
    pub fn intersects(&self, o: &Range) -> bool {
        self.first_row <= o.last_row
            && o.first_row <= self.last_row
            && self.first_col <= o.last_col
            && o.first_col <= self.last_col
    }

    /// Whether the range is a single cell.
    pub fn is_cell(&self) -> bool {
        self.first_row == self.last_row && self.first_col == self.last_col
    }

    pub(crate) fn write(&self, b: &mut Vec<u8>) {
        cell_ref(b, self.first_row, self.first_col);
        if !self.is_cell() {
            b.push(b':');
            cell_ref(b, self.last_row, self.last_col);
        }
    }

    /// `$A$1:$C$3` for defined names.
    pub(crate) fn absolute(&self) -> String {
        let mut b = Vec::new();
        for (i, (r, c)) in [
            (self.first_row, self.first_col),
            (self.last_row, self.last_col),
        ]
        .into_iter()
        .enumerate()
        {
            if i == 1 {
                b.push(b':');
            }
            b.push(b'$');
            col_letters(&mut b, c);
            b.push(b'$');
            num(&mut b, u64::from(r) + 1);
        }
        String::from_utf8(b).unwrap_or_default()
    }
}

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut b = Vec::new();
        self.write(&mut b);
        f.write_str(&String::from_utf8_lossy(&b))
    }
}

impl FromStr for Range {
    type Err = Error;
    fn from_str(s: &str) -> Result<Range> {
        Range::parse(s)
    }
}
