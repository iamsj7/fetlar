//! Writing files: CSV, XLSX and DOCX. CSV and XLSX take the same [`Cell`]s.
//!
//! Every writer has a `finish` method. For formats that are a package of parts (XLSX, DOCX), `finish` is the
//! only way to get a complete, valid file. CSV is forgiving: dropping a [`CsvWriter`] without `finish` still
//! flushes what was written, on a best-effort basis, but only `finish` reports a final error.

pub mod csv;
mod date;
pub mod docx;
mod num;
pub mod xlsx;

pub use csv::{CsvOptions, CsvWriter};
pub use date::DateTime;
pub use docx::{DocxOptions, DocxWriter};
pub use xlsx::{XlsxOptions, XlsxWriter};

use std::borrow::Cow;

/// One cell of a table, as a writer gets it.
///
/// Text is written as given. A number is its text exactly as the caller spells it (`1250.50`, `1e5`), so
/// nothing is reformatted or rounded; a text format that has numbers (XLSX) can parse it. A boolean shows as
/// Excel shows it (`TRUE` or `FALSE` in CSV).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Cell<'a> {
    /// Nothing.
    Empty,
    /// Text.
    Text(&'a str),
    /// A number, as its decimal text.
    Number(&'a str),
    /// A boolean.
    Bool(bool),
    /// A whole number.
    Int(i64),
    /// A floating point number; it must be finite. XLSX writes its shortest round-trip spelling; CSV the
    /// same, in plain decimal.
    Float(f64),
    /// A date and time. XLSX writes an Excel serial number and, unless the style has a number format,
    /// shows it as `yyyy-mm-dd` (or `yyyy-mm-dd hh:mm:ss` when it has a time). CSV writes ISO 8601 text.
    DateTime(DateTime),
    /// A formula (without the leading `=`) and the value it had when the file was written, so viewers that
    /// do not calculate still show it. CSV writes the cached value.
    Formula {
        /// The formula, such as `SUM(B2:B3)`.
        formula: &'a str,
        /// Its value.
        cached: Cached<'a>,
    },
}

/// The stored result of a formula cell.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Cached<'a> {
    /// No result stored: the spreadsheet program calculates it when it opens the file.
    None,
    /// A number, as its decimal text (as for [`Cell::Number`]).
    Number(&'a str),
    /// Text.
    Text(&'a str),
    /// A boolean.
    Bool(bool),
    /// A whole number.
    Int(i64),
    /// A number (finite).
    Float(f64),
    /// An error value: `#NULL!`, `#DIV/0!`, `#VALUE!`, `#REF!`, `#NAME?`, `#NUM!` or `#N/A`.
    Error(&'a str),
}

impl<'a> From<&'a str> for Cell<'a> {
    fn from(s: &'a str) -> Self {
        Cell::Text(s)
    }
}

impl From<bool> for Cell<'_> {
    fn from(b: bool) -> Self {
        Cell::Bool(b)
    }
}

impl From<i64> for Cell<'_> {
    fn from(n: i64) -> Self {
        Cell::Int(n)
    }
}

impl From<f64> for Cell<'_> {
    fn from(n: f64) -> Self {
        Cell::Float(n)
    }
}

impl From<DateTime> for Cell<'_> {
    fn from(d: DateTime) -> Self {
        Cell::DateTime(d)
    }
}

impl Cell<'_> {
    /// The text a CSV shows for this cell. Fails for a number that is not finite.
    pub(crate) fn as_text(&self) -> crate::Result<Cow<'_, str>> {
        Ok(match self {
            Cell::Text(s) | Cell::Number(s) => Cow::Borrowed(s),
            Cell::Bool(true) => Cow::Borrowed("TRUE"),
            Cell::Bool(false) => Cow::Borrowed("FALSE"),
            Cell::Int(n) => Cow::Owned(n.to_string()),
            Cell::Float(f) => {
                if !f.is_finite() {
                    return Err(crate::error::invalid("A number must be finite"));
                }
                Cow::Owned(format!("{}", if *f == 0.0 { 0.0 } else { *f }))
            }
            Cell::DateTime(d) => Cow::Owned(d.to_iso()),
            Cell::Formula { cached, .. } => match cached {
                Cached::Number(s) | Cached::Text(s) | Cached::Error(s) => Cow::Borrowed(s),
                Cached::Bool(true) => Cow::Borrowed("TRUE"),
                Cached::Bool(false) => Cow::Borrowed("FALSE"),
                Cached::Int(n) => Cow::Owned(n.to_string()),
                Cached::Float(f) if f.is_finite() => {
                    Cow::Owned(format!("{}", if *f == 0.0 { 0.0 } else { *f }))
                }
                Cached::Float(_) => return Err(crate::error::invalid("A number must be finite")),
                _ => Cow::Borrowed(""),
            },
            _ => Cow::Borrowed(""),
        })
    }
}
