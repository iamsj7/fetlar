//! Column widths from the text the cells will show.
//!
//! A streamed sheet writes its column widths before its first row, so widths have to be known before the
//! rows are written. [`WidthTracker`] keeps one number per column (the widest text so far), so a caller can
//! read the rows once to measure them (nothing but those numbers is kept), then write the sheet with the
//! widths in [`Column::width`](super::Column::width). The text is what Excel would show: numbers through
//! their format code, dates as dates, formulas by their stored result.

use crate::numfmt::format_number;
use crate::write::{Cached, Cell};

/// The narrowest an automatic width gets: Excel's default column.
pub const AUTO_MIN: f64 = 8.43;
/// The widest an automatic width gets, in characters.
pub const AUTO_MAX: f64 = 80.0;
/// Room beyond the text, for the filter button of a header and for the estimate being rough. (The writer
/// adds the 5 pixels of cell padding Excel stores on top of a width.)
const PADDING: f64 = 1.0;
/// Bold text is a little wider.
const BOLD: f64 = 1.1;

/// The widest text in each column.
#[derive(Clone, Debug, Default)]
pub struct WidthTracker {
    /// Widths in characters of the digit `0`, without padding; column by position.
    widest: Vec<f64>,
    date1904: bool,
}

impl WidthTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Dates are measured with the 1904 date system.
    #[must_use]
    pub fn date1904(mut self, on: bool) -> Self {
        self.date1904 = on;
        self
    }

    /// A cell's text as given.
    pub fn add_text(&mut self, col: u32, text: &str, bold: bool) {
        self.add_width(col, text_width(text, bold));
    }

    /// A cell: its text is what Excel shows for the value with the number format `fmt` (`None`: General).
    /// Empty cells and formulas without a stored result add nothing.
    pub fn add_cell(&mut self, col: u32, cell: &Cell<'_>, fmt: Option<&str>, bold: bool) {
        if let Some(t) = display_text(cell, fmt, self.date1904) {
            self.add_text(col, &t, bold);
        }
    }

    fn add_width(&mut self, col: u32, w: f64) {
        let i = col as usize;
        if i >= super::MAX_COLUMNS as usize {
            return;
        }
        if self.widest.len() <= i {
            self.widest.resize(i + 1, 0.0);
        }
        if let Some(slot) = self.widest.get_mut(i).filter(|slot| w > **slot) {
            *slot = w;
        }
    }

    /// The width for a column, in characters, between [`AUTO_MIN`] and [`AUTO_MAX`]; `None` for a column
    /// nothing was added to.
    pub fn width(&self, col: u32) -> Option<f64> {
        let w = *self.widest.get(col as usize)?;
        (w > 0.0)
            .then(|| ((w + PADDING) * 100.0).round() / 100.0)
            .map(|w| w.clamp(AUTO_MIN, AUTO_MAX))
    }

    /// How many columns have been seen (the highest column added, plus one).
    pub fn columns(&self) -> u32 {
        self.widest.len() as u32
    }
}

/// What Excel shows for a cell, when that can be told from the value (`None`: nothing to show or unknown).
pub fn display_text(cell: &Cell<'_>, fmt: Option<&str>, date1904: bool) -> Option<String> {
    let code = fmt.unwrap_or("General");
    let number = |v: f64| format_number(v, code, date1904);
    Some(match cell {
        Cell::Empty => return None,
        Cell::Text(t) => (*t).to_string(),
        Cell::Number(n) => number(n.trim().parse::<f64>().ok()?),
        Cell::Int(n) => number(*n as f64),
        Cell::Float(f) => number(*f),
        Cell::Bool(b) => (if *b { "TRUE" } else { "FALSE" }).to_string(),
        Cell::DateTime(d) => {
            let serial = d.to_serial(date1904).ok()?;
            match fmt {
                Some(c) => format_number(serial, c, date1904),
                None if d.is_date_only() => format_number(serial, "yyyy-mm-dd", date1904),
                None => format_number(serial, "yyyy-mm-dd hh:mm:ss", date1904),
            }
        }
        Cell::Formula { cached, .. } => match cached {
            Cached::None => return None,
            Cached::Number(n) => number(n.trim().parse::<f64>().ok()?),
            Cached::Int(n) => number(*n as f64),
            Cached::Float(f) => number(*f),
            Cached::Text(t) => (*t).to_string(),
            Cached::Bool(b) => (if *b { "TRUE" } else { "FALSE" }).to_string(),
            Cached::Error(e) => (*e).to_string(),
            #[allow(unreachable_patterns)]
            _ => return None,
        },
        #[allow(unreachable_patterns)]
        _ => return None,
    })
}

/// The width of some text in characters of the digit `0` (Calibri 11, Excel's default font): narrow letters
/// count less, capitals and `m`/`w` more, CJK and emoji two, combining marks and Arabic vowel signs none.
/// A text with line breaks is as wide as its longest line.
pub fn text_width(text: &str, bold: bool) -> f64 {
    let widest = text.lines().map(line_width).fold(0.0, f64::max);
    if bold {
        widest * BOLD
    } else {
        widest
    }
}

fn line_width(line: &str) -> f64 {
    line.chars().map(char_width).sum()
}

fn char_width(c: char) -> f64 {
    let u = c as u32;
    if u < 0x80 {
        return match c {
            ' ' | 'i' | 'l' | 'j' | '|' | '!' | '.' | ',' | ':' | ';' | '\'' | '`' => 0.45,
            'f' | 't' | 'r' | 'I' | '(' | ')' | '[' | ']' | '/' | '\\' | '-' => 0.62,
            'm' | 'w' => 1.4,
            'M' | 'W' | '@' | '%' => 1.55,
            '0'..='9' => 1.0,
            'A'..='Z' => 1.17,
            'a'..='z' => 0.95,
            _ => 0.9,
        };
    }
    match u {
        // Combining marks, Arabic vowel signs, zero-width characters.
        0x0300..=0x036F | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06ED => 0.0,
        0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0xFE00..=0xFE0F | 0xFEFF => 0.0,
        // CJK, Hangul, kana, fullwidth forms, emoji.
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1FAFF
        | 0x20000..=0x3FFFD => 2.0,
        // Arabic, Hebrew and everything else: about as wide as a digit.
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write::DateTime;

    fn w(t: &str) -> f64 {
        text_width(t, false)
    }

    #[test]
    fn text_widths() {
        assert!(w("iiii") < w("0000"));
        assert!(w("WWWW") > w("0000"));
        assert!((w("日本語") - 6.0).abs() < 1e-9);
        // An Arabic vowel sign adds nothing.
        assert!((w("كَ") - w("ك")).abs() < 1e-9);
        // The longest line counts.
        assert!((w("ab\nabcd") - w("abcd")).abs() < 1e-9);
        assert!(text_width("Total", true) > w("Total"));
    }

    #[test]
    fn widths_follow_the_displayed_text() {
        let mut t = WidthTracker::new();
        // 1234567.891 with a currency format shows as 1,234,567.89 SAR (16 characters).
        t.add_cell(
            0,
            &Cell::Number("1234567.891"),
            Some("#,##0.00 \"SAR\""),
            false,
        );
        // Without a format General shows fewer.
        t.add_cell(1, &Cell::Number("1234567.891"), None, false);
        assert!(t.width(0).unwrap() > t.width(1).unwrap());
        // Dates show as dates: dd/mm/yyyy is 10 characters, not a 5 digit serial.
        t.add_cell(
            2,
            &Cell::DateTime(DateTime::date(2026, 3, 1).unwrap()),
            Some("dd/mm/yyyy"),
            false,
        );
        assert!(t.width(2).unwrap() > 10.0);
        // A stored formula result counts, a missing one does not.
        t.add_cell(
            3,
            &Cell::Formula {
                formula: "A1",
                cached: Cached::Text("a long stored result here"),
            },
            None,
            false,
        );
        t.add_cell(
            4,
            &Cell::Formula {
                formula: "A1",
                cached: Cached::None,
            },
            None,
            false,
        );
        assert!(t.width(3).unwrap() > 20.0);
        assert_eq!(t.width(4), None);
        assert_eq!(t.width(9), None);
    }

    #[test]
    fn widths_are_capped() {
        let mut t = WidthTracker::new();
        t.add_text(0, "a", false);
        t.add_text(1, &"W".repeat(500), false);
        assert_eq!(t.width(0), Some(AUTO_MIN));
        assert_eq!(t.width(1), Some(AUTO_MAX));
        assert_eq!(t.columns(), 2);
    }
}
