//! Sheet extras written after the rows: hyperlinks, comments, data validation, conditional formatting,
//! tables and page setup.

use super::style::{hex_color, Color};
use super::xml::{attr, cell_ref, num, plain, xstring};
use super::Range;
use crate::error::{invalid, Result};

/// Where a hyperlink goes.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LinkTarget {
    /// A web address, a `mailto:` address or a file; at most 2,079 characters.
    Url(String),
    /// A cell in this or another sheet of the workbook: sheet name and cell, such as `A1`.
    Cell { sheet: String, cell: String },
}

/// What a data-validation rule allows.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ValidationKind {
    /// A drop-down list of fixed choices (together at most 255 characters, no commas inside a choice).
    List(Vec<String>),
    /// A drop-down list from a range or defined name, such as `$A$1:$A$5` or `Statuses`.
    ListRef(String),
    /// A whole number between `min` and `max`.
    Whole { min: i64, max: i64 },
    /// A number between `min` and `max`.
    Decimal { min: f64, max: f64 },
}

/// A data-validation rule on a range.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Validation {
    /// First row, first column, last row, last column (0-based).
    pub range: Range,
    pub kind: ValidationKind,
    /// Message shown when the input is refused. Without it Excel shows its own.
    pub error: Option<String>,
    /// Let the cell stay empty. Default true.
    pub allow_blank: bool,
}

impl Validation {
    pub fn new(range: Range, kind: ValidationKind) -> Self {
        Validation {
            range,
            kind,
            error: None,
            allow_blank: true,
        }
    }
    #[must_use]
    pub fn error(mut self, message: &str) -> Self {
        self.error = Some(message.into());
        self
    }
}

/// How a cell value is compared in a conditional format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Compare {
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
    Equal,
    NotEqual,
    Between,
    NotBetween,
}

/// The look a conditional format gives (a differential format).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct Highlight {
    pub font_color: Option<Color>,
    pub fill: Option<Color>,
    pub bold: bool,
}

impl Highlight {
    pub fn new() -> Self {
        Self::default()
    }
    #[must_use]
    pub fn font_color(mut self, c: Color) -> Self {
        self.font_color = Some(c);
        self
    }
    #[must_use]
    pub fn fill(mut self, c: Color) -> Self {
        self.fill = Some(c);
        self
    }
    #[must_use]
    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }
}

/// A conditional format rule.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CondRule {
    /// Cells whose value compares to `value` (a number, or text in quotes, or a formula; `value2` too for
    /// between).
    Cell {
        compare: Compare,
        value: String,
        value2: Option<String>,
        highlight: Highlight,
    },
    /// A color scale from the lowest value to the highest (two colors), or through the middle (three).
    ColorScale(Vec<Color>),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CondFormat {
    pub range: Range,
    pub rule: CondRule,
}

/// An Excel table (list object) with filter buttons and banded rows.
///
/// The first row of the range must hold the column names as text cells, exactly as given in `columns`
/// (Excel repairs the file otherwise); the writer does not see the cells, so this is the caller's job.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Table {
    pub range: Range,
    /// Unique in the workbook, case-insensitively: letters, digits, `_` and `.`, starting with a letter or
    /// `_`, not looking like a cell reference.
    pub name: String,
    /// Built-in style such as `TableStyleMedium9` or `Table Style Medium 9`; `None` for no style.
    pub style: Option<String>,
    /// The column names: one per column of the range, unique ignoring case.
    pub columns: Vec<String>,
    /// Banded rows. Default true.
    pub banded_rows: bool,
}

impl Table {
    pub fn new(range: Range, name: &str, columns: &[&str]) -> Self {
        Table {
            range,
            name: name.into(),
            style: Some("TableStyleMedium2".into()),
            columns: columns.iter().map(|c| (*c).into()).collect(),
            banded_rows: true,
        }
    }
    #[must_use]
    pub fn style(mut self, name: &str) -> Self {
        self.style = Some(name.into());
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Orientation {
    #[default]
    Portrait,
    Landscape,
}

/// Printing.
#[derive(Clone, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct PrintSetup {
    pub orientation: Orientation,
    /// Excel's paper size number (1 Letter, 9 A4, ...).
    pub paper: Option<u16>,
    /// Scale to one page wide and as many tall as needed.
    pub fit_width: bool,
    /// Rows repeated on every page: first and last row, 0-based.
    pub repeat_rows: Option<(u32, u32)>,
    /// Left, right, top, bottom margins in inches.
    pub margins: Option<[f64; 4]>,
    /// Header and footer in Excel's codes, such as `&CPage &P of &N`.
    pub header: Option<String>,
    pub footer: Option<String>,
    /// Print area (first row, first column, last row, last column).
    pub area: Option<Range>,
    /// A page break after each of these rows (0-based: `5` breaks between the sixth and seventh row).
    pub row_breaks: Vec<u32>,
    /// A page break after each of these columns (0-based: `1` breaks between columns B and C).
    pub col_breaks: Vec<u32>,
}

impl PrintSetup {
    pub fn new() -> Self {
        Self::default()
    }
    #[must_use]
    pub fn landscape(mut self) -> Self {
        self.orientation = Orientation::Landscape;
        self
    }
    #[must_use]
    pub fn paper(mut self, size: u16) -> Self {
        self.paper = Some(size);
        self
    }
    #[must_use]
    pub fn fit_width(mut self) -> Self {
        self.fit_width = true;
        self
    }
    #[must_use]
    pub fn repeat_rows(mut self, first: u32, last: u32) -> Self {
        self.repeat_rows = Some((first, last));
        self
    }
    #[must_use]
    pub fn margins(mut self, left: f64, right: f64, top: f64, bottom: f64) -> Self {
        self.margins = Some([left, right, top, bottom]);
        self
    }
    #[must_use]
    pub fn header(mut self, h: &str) -> Self {
        self.header = Some(h.into());
        self
    }
    #[must_use]
    pub fn footer(mut self, f: &str) -> Self {
        self.footer = Some(f.into());
        self
    }
    #[must_use]
    pub fn area(mut self, r: Range) -> Self {
        self.area = Some(r);
        self
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if let Some(a) = self.area {
            a.check()?;
        }
        if let Some((a, b)) = self.repeat_rows {
            if a > b || b >= super::MAX_ROWS {
                return Err(invalid(
                    "The repeated rows must go from the first to the last row",
                ));
            }
        }
        if let Some(m) = self.margins {
            if m.iter().any(|v| !v.is_finite() || *v < 0.0 || *v > 49.0) {
                return Err(invalid("Margins must be 0 to 49 inches"));
            }
        }
        for t in [&self.header, &self.footer].into_iter().flatten() {
            if t.encode_utf16().count() > 255 {
                return Err(invalid("A header or footer is at most 255 characters"));
            }
        }
        if self
            .row_breaks
            .iter()
            .any(|b| *b == 0 || *b >= super::MAX_ROWS)
            || self
                .col_breaks
                .iter()
                .any(|b| *b == 0 || *b >= super::MAX_COLUMNS)
        {
            return Err(invalid("A page break is outside the sheet"));
        }
        Ok(())
    }
}

pub(crate) fn is_cell_like(name: &str) -> bool {
    // "A1", "XFD1048576", "R1C1", "R", "C" are not allowed as names.
    let l = name.to_ascii_uppercase();
    if matches!(l.as_str(), "R" | "C") {
        return true;
    }
    let letters = l.bytes().take_while(u8::is_ascii_alphabetic).count();
    let rest = l.get(letters..).unwrap_or_default();
    if (1..=3).contains(&letters) && !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    // R1C1 style
    let b = l.as_bytes();
    if b.first() == Some(&b'R') {
        let rest = l.get(1..).unwrap_or_default();
        let d = rest.bytes().take_while(u8::is_ascii_digit).count();
        if let Some(r2) = rest.get(d..) {
            if let Some(c) = r2.strip_prefix('C') {
                return c.bytes().all(|b| b.is_ascii_digit());
            }
        }
    }
    false
}

/// Whether `name` is allowed as a table or defined name.
pub(crate) fn check_name(name: &str, what: &str) -> Result<()> {
    if name.eq_ignore_ascii_case("true") || name.eq_ignore_ascii_case("false") {
        return Err(invalid(format!(
            "{what} name \"{name}\" is a reserved word"
        )));
    }
    let ok_first = |c: char| c.is_alphabetic() || c == '_' || c == '\\';
    let ok = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '\\');
    let mut ch = name.chars();
    if name.is_empty()
        || name.encode_utf16().count() > 255
        || !ch.next().is_some_and(ok_first)
        || !ch.all(ok)
        || is_cell_like(name)
    {
        return Err(invalid(format!(
            "{what} name \"{name}\": use letters, digits, _ and . only, start with a letter or _, and don't look like a cell reference"
        )));
    }
    Ok(())
}

pub(crate) fn table_xml(t: &Table, id: u32, out: &mut Vec<u8>) {
    out.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<table xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" id=\"");
    num(out, u64::from(id));
    out.extend_from_slice(b"\" name=\"");
    attr(out, &t.name);
    out.extend_from_slice(b"\" displayName=\"");
    attr(out, &t.name);
    out.extend_from_slice(b"\" ref=\"");
    t.range.write(out);
    out.extend_from_slice(b"\" totalsRowShown=\"0\"><autoFilter ref=\"");
    t.range.write(out);
    out.extend_from_slice(b"\"/><tableColumns count=\"");
    num(out, t.columns.len() as u64);
    out.extend_from_slice(b"\">");
    for (i, c) in t.columns.iter().enumerate() {
        out.extend_from_slice(b"<tableColumn id=\"");
        num(out, i as u64 + 1);
        out.extend_from_slice(b"\" name=\"");
        attr(out, c);
        out.extend_from_slice(b"\"/>");
    }
    out.extend_from_slice(b"</tableColumns>");
    if let Some(s) = &t.style {
        out.extend_from_slice(b"<tableStyleInfo name=\"");
        attr(out, &s.replace(' ', ""));
        out.extend_from_slice(b"\" showFirstColumn=\"0\" showLastColumn=\"0\" showRowStripes=\"");
        out.push(if t.banded_rows { b'1' } else { b'0' });
        out.extend_from_slice(b"\" showColumnStripes=\"0\"/>");
    }
    out.extend_from_slice(b"</table>");
}

pub(crate) fn comments_xml(author: &str, list: &[(u32, u32, String)], out: &mut Vec<u8>) {
    out.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<comments xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><authors><author>");
    plain(out, author);
    out.extend_from_slice(b"</author></authors><commentList>");
    for (r, c, text) in list {
        out.extend_from_slice(b"<comment ref=\"");
        cell_ref(out, *r, *c);
        out.extend_from_slice(b"\" authorId=\"0\"><text><r><t xml:space=\"preserve\">");
        xstring(out, text);
        out.extend_from_slice(b"</t></r></text></comment>");
    }
    out.extend_from_slice(b"</commentList></comments>");
}

/// The legacy drawing Excel needs to show notes. `sheet` is the 1-based sheet number (it keeps shape ids
/// apart between sheets).
pub(crate) fn vml_xml(
    first_block: u32,
    blocks: u32,
    list: &[(u32, u32, String)],
    out: &mut Vec<u8>,
) {
    out.extend_from_slice(b"<xml xmlns:v=\"urn:schemas-microsoft-com:vml\" xmlns:o=\"urn:schemas-microsoft-com:office:office\" xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><o:shapelayout v:ext=\"edit\"><o:idmap v:ext=\"edit\" data=\"");
    for b in 0..blocks {
        if b > 0 {
            out.push(b',');
        }
        num(out, u64::from(first_block + b));
    }
    out.extend_from_slice(b"\"/></o:shapelayout><v:shapetype id=\"_x0000_t202\" coordsize=\"21600,21600\" o:spt=\"202\" path=\"m,l,21600r21600,l21600,xe\"><v:stroke joinstyle=\"miter\"/><v:path gradientshapeok=\"t\" o:connecttype=\"rect\"/></v:shapetype>");
    for (i, (r, c, _)) in list.iter().enumerate() {
        let per = super::VML_SHAPES_PER_BLOCK as usize;
        let id = u64::from(first_block + (i / per) as u32) * 1024 + 1 + (i % per) as u64;
        out.extend_from_slice(b"<v:shape id=\"_x0000_s");
        num(out, id);
        out.extend_from_slice(b"\" type=\"#_x0000_t202\" style=\"position:absolute;margin-left:80pt;margin-top:2pt;width:140pt;height:60pt;z-index:");
        num(out, i as u64 + 1);
        out.extend_from_slice(b";visibility:hidden\" fillcolor=\"#ffffe1\" o:insetmode=\"auto\"><v:fill color2=\"#ffffe1\"/><v:shadow on=\"t\" color=\"black\" obscured=\"t\"/><v:path o:connecttype=\"none\"/><v:textbox style=\"mso-direction-alt:auto\"><div style=\"text-align:left\"></div></v:textbox><x:ClientData ObjectType=\"Note\"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>");
        let a = format!(
            "{}, 15, {}, 2, {}, 15, {}, 16",
            c + 1,
            r.saturating_sub(1),
            c + 3,
            r + 3
        );
        out.extend_from_slice(a.as_bytes());
        out.extend_from_slice(b"</x:Anchor><x:AutoFill>False</x:AutoFill><x:Row>");
        num(out, u64::from(*r));
        out.extend_from_slice(b"</x:Row><x:Column>");
        num(out, u64::from(*c));
        out.extend_from_slice(b"</x:Column></x:ClientData></v:shape>");
    }
    out.extend_from_slice(b"</xml>");
}

pub(crate) fn push_color(out: &mut Vec<u8>, tag: &str, c: Color) {
    out.push(b'<');
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(b" rgb=\"");
    hex_color(out, c);
    out.extend_from_slice(b"\"/>");
}

pub(crate) fn validations_xml(list: &[Validation], out: &mut Vec<u8>) {
    out.extend_from_slice(b"<dataValidations count=\"");
    num(out, list.len() as u64);
    out.extend_from_slice(b"\">");
    for v in list {
        let kind = match &v.kind {
            ValidationKind::List(_) | ValidationKind::ListRef(_) => "list",
            ValidationKind::Whole { .. } => "whole",
            ValidationKind::Decimal { .. } => "decimal",
        };
        out.extend_from_slice(b"<dataValidation type=\"");
        out.extend_from_slice(kind.as_bytes());
        out.extend_from_slice(b"\" ");
        if v.allow_blank {
            out.extend_from_slice(b"allowBlank=\"1\" ");
        }
        out.extend_from_slice(b"showInputMessage=\"1\" showErrorMessage=\"1\"");
        if let Some(e) = &v.error {
            out.extend_from_slice(b" error=\"");
            attr(out, e);
            out.push(b'"');
        }
        out.extend_from_slice(b" sqref=\"");
        v.range.write(out);
        out.extend_from_slice(b"\"><formula1>");
        match &v.kind {
            ValidationKind::List(items) => {
                out.extend_from_slice(b"\"");
                plain(out, &items.join(","));
                out.extend_from_slice(b"\"");
            }
            ValidationKind::ListRef(r) => plain(out, r),
            ValidationKind::Whole { min, .. } => out.extend_from_slice(min.to_string().as_bytes()),
            ValidationKind::Decimal { min, .. } => crate::write::num::push_f64(out, *min),
        }
        out.extend_from_slice(b"</formula1>");
        match &v.kind {
            ValidationKind::Whole { max, .. } => {
                out.extend_from_slice(b"<formula2>");
                out.extend_from_slice(max.to_string().as_bytes());
                out.extend_from_slice(b"</formula2>");
            }
            ValidationKind::Decimal { max, .. } => {
                out.extend_from_slice(b"<formula2>");
                crate::write::num::push_f64(out, *max);
                out.extend_from_slice(b"</formula2>");
            }
            _ => {}
        }
        out.extend_from_slice(b"</dataValidation>");
    }
    out.extend_from_slice(b"</dataValidations>");
}

pub(crate) fn check_validation(v: &Validation) -> Result<()> {
    v.range.check()?;
    match &v.kind {
        ValidationKind::List(items) => {
            let total: usize = items.iter().map(|s| s.encode_utf16().count() + 1).sum();
            if items.is_empty()
                || total > 256
                || items
                    .iter()
                    .any(|s| s.contains(',') || s.contains('"') || s.chars().any(char::is_control))
            {
                return Err(invalid(
                    "A validation list needs choices of at most 255 characters together, without commas, quotes or control characters; use a range for longer lists",
                ));
            }
        }
        ValidationKind::ListRef(r) => {
            if r.is_empty() || r.chars().any(char::is_control) {
                return Err(invalid("A validation list range is empty"));
            }
        }
        ValidationKind::Whole { min, max } if min > max => {
            return Err(invalid("A validation minimum is above its maximum"));
        }
        ValidationKind::Decimal { min, max }
            if !(min.is_finite() && max.is_finite() && min <= max) =>
        {
            return Err(invalid("A validation minimum is above its maximum"));
        }
        _ => {}
    }
    if let Some(e) = &v.error {
        if e.encode_utf16().count() > 255 {
            return Err(invalid(
                "A validation error message is at most 255 characters",
            ));
        }
    }
    Ok(())
}

pub(crate) fn check_cond(c: &CondFormat) -> Result<()> {
    c.range.check()?;
    match &c.rule {
        CondRule::Cell {
            compare,
            value,
            value2,
            ..
        } => {
            let two = matches!(compare, Compare::Between | Compare::NotBetween);
            if value.is_empty() || value.chars().any(char::is_control) || two != value2.is_some() {
                return Err(invalid(
                    "A conditional format compares to a value (and a second one for between)",
                ));
            }
        }
        CondRule::ColorScale(colors) if !(2..=3).contains(&colors.len()) => {
            return Err(invalid("A color scale has two or three colors"));
        }
        _ => {}
    }
    Ok(())
}

/// `dxf` ids are given by the caller (from the styles registry).
pub(crate) fn cond_xml(list: &[(CondFormat, Option<u32>)], out: &mut Vec<u8>) {
    for (i, (c, dxf)) in list.iter().enumerate() {
        out.extend_from_slice(b"<conditionalFormatting sqref=\"");
        c.range.write(out);
        out.extend_from_slice(b"\">");
        match &c.rule {
            CondRule::Cell {
                compare,
                value,
                value2,
                ..
            } => {
                let op = match compare {
                    Compare::Greater => "greaterThan",
                    Compare::GreaterOrEqual => "greaterThanOrEqual",
                    Compare::Less => "lessThan",
                    Compare::LessOrEqual => "lessThanOrEqual",
                    Compare::Equal => "equal",
                    Compare::NotEqual => "notEqual",
                    Compare::Between => "between",
                    Compare::NotBetween => "notBetween",
                };
                out.extend_from_slice(b"<cfRule type=\"cellIs\" dxfId=\"");
                num(out, u64::from(dxf.unwrap_or(0)));
                out.extend_from_slice(b"\" priority=\"");
                num(out, i as u64 + 1);
                out.extend_from_slice(b"\" operator=\"");
                out.extend_from_slice(op.as_bytes());
                out.extend_from_slice(b"\"><formula>");
                plain(out, value);
                out.extend_from_slice(b"</formula>");
                if let Some(v2) = value2 {
                    out.extend_from_slice(b"<formula>");
                    plain(out, v2);
                    out.extend_from_slice(b"</formula>");
                }
                out.extend_from_slice(b"</cfRule>");
            }
            CondRule::ColorScale(colors) => {
                out.extend_from_slice(b"<cfRule type=\"colorScale\" priority=\"");
                num(out, i as u64 + 1);
                out.extend_from_slice(b"\"><colorScale><cfvo type=\"min\"/>");
                if colors.len() == 3 {
                    out.extend_from_slice(b"<cfvo type=\"percentile\" val=\"50\"/>");
                }
                out.extend_from_slice(b"<cfvo type=\"max\"/>");
                for c in colors {
                    push_color(out, "color", *c);
                }
                out.extend_from_slice(b"</colorScale></cfRule>");
            }
        }
        out.extend_from_slice(b"</conditionalFormatting>");
    }
}
