//! Cell formats: number format, font, fill, border and alignment, deduplicated into `styles.xml`.

use super::xml::{attr, hex_digit, num};
use crate::error::{invalid, Result};
use rustc_hash::FxHashMap;

/// A cell format registered with [`XlsxWriter::add_style`](super::XlsxWriter::add_style). Cells that share a
/// format share a `StyleId`. An id belongs to the writer that made it; another writer refuses it
/// (except [`StyleId::DEFAULT`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct StyleId(pub(crate) u64);

impl StyleId {
    /// No formatting: Excel's "Normal" style. Works with every writer.
    pub const DEFAULT: StyleId = StyleId(0);

    /// The index of the cell format in the file.
    pub(crate) fn index(self) -> u32 {
        (self.0 & 0xFFFF_FFFF) as u32
    }
}

/// A named cell style (shown in Excel's style gallery), from
/// [`XlsxWriter::add_named_style`](super::XlsxWriter::add_named_style).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NamedStyleId(pub(crate) u32);

/// An RGB color.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color(u32);

impl Color {
    /// From `0xRRGGBB`.
    pub const fn rgb(rgb: u32) -> Color {
        Color(rgb & 0xFF_FFFF)
    }
    /// The value as `0xRRGGBB`.
    pub const fn to_rgb(self) -> u32 {
        self.0
    }
    /// From `#RRGGBB` or `RRGGBB`.
    pub fn parse(s: &str) -> Result<Color> {
        let h = s.strip_prefix('#').unwrap_or(s);
        if h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
            if let Ok(v) = u32::from_str_radix(h, 16) {
                return Ok(Color(v));
            }
        }
        Err(invalid(format!("Not a color (use RRGGBB): \"{s}\"")))
    }
    pub const BLACK: Color = Color(0);
    pub const WHITE: Color = Color(0xFF_FFFF);
    pub const RED: Color = Color(0xFF_0000);
    pub const BLUE: Color = Color(0x00_00FF);
    pub const GREEN: Color = Color(0x00_8000);
    pub const YELLOW: Color = Color(0xFF_FF00);
    pub const GRAY: Color = Color(0x80_8080);
}

/// A number format.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum NumFormat {
    /// `General`.
    #[default]
    General,
    /// One of Excel's built-in formats by id (0 to 49 except the unassigned ones). Ids from 14 to 22 and
    /// 27 to 36, 50 to 58 show differently by locale; prefer [`Code`](Self::Code) for those.
    Builtin(u8),
    /// A format code such as `#,##0.00` or `dd/mm/yyyy`. A code that is a built-in format is written as
    /// that built-in id.
    Code(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    SingleAccounting,
    DoubleAccounting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum VerticalAlign {
    #[default]
    Baseline,
    Superscript,
    Subscript,
}

/// A font. The default is Calibri 11, as in a new Excel workbook.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Font {
    pub bold: bool,
    pub italic: bool,
    pub underline: Underline,
    pub strike: bool,
    pub script: VerticalAlign,
    /// Size in hundredths of a point (1100 is 11 pt); set with [`Style::font_size`].
    pub size_centipoints: u32,
    pub color: Option<Color>,
    pub name: String,
}

impl Default for Font {
    fn default() -> Self {
        Font {
            bold: false,
            italic: false,
            underline: Underline::None,
            strike: false,
            script: VerticalAlign::Baseline,
            size_centipoints: 1100,
            color: None,
            name: "Calibri".into(),
        }
    }
}

/// A border line style.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum BorderStyle {
    #[default]
    None,
    Thin,
    Medium,
    Thick,
    Dashed,
    Dotted,
    Double,
    Hair,
    MediumDashed,
    DashDot,
    MediumDashDot,
    DashDotDot,
    MediumDashDotDot,
    SlantDashDot,
}

impl BorderStyle {
    fn name(self) -> &'static str {
        match self {
            BorderStyle::None => "",
            BorderStyle::Thin => "thin",
            BorderStyle::Medium => "medium",
            BorderStyle::Thick => "thick",
            BorderStyle::Dashed => "dashed",
            BorderStyle::Dotted => "dotted",
            BorderStyle::Double => "double",
            BorderStyle::Hair => "hair",
            BorderStyle::MediumDashed => "mediumDashed",
            BorderStyle::DashDot => "dashDot",
            BorderStyle::MediumDashDot => "mediumDashDot",
            BorderStyle::DashDotDot => "dashDotDot",
            BorderStyle::MediumDashDotDot => "mediumDashDotDot",
            BorderStyle::SlantDashDot => "slantDashDot",
        }
    }
}

/// One side of a border.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct BorderSide {
    pub style: BorderStyle,
    pub color: Option<Color>,
}

/// Borders. `left` and `right` follow the page, not the reading direction.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct Border {
    pub left: BorderSide,
    pub right: BorderSide,
    pub top: BorderSide,
    pub bottom: BorderSide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum HAlign {
    #[default]
    General,
    Left,
    Center,
    Right,
    Fill,
    Justify,
    CenterContinuous,
    Distributed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum VAlign {
    Top,
    Center,
    /// Excel's default.
    #[default]
    Bottom,
    Justify,
    Distributed,
}

/// The direction text reads in a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum ReadingOrder {
    /// From the first strong character of the text.
    #[default]
    Context,
    LeftToRight,
    RightToLeft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct Alignment {
    pub horizontal: HAlign,
    pub vertical: VAlign,
    pub wrap: bool,
    /// Indent in character widths (0 to 250).
    pub indent: u8,
    /// Text rotation in degrees, -90 to 90 (counterclockwise positive), or 255 for stacked vertical text.
    pub rotation: i16,
    pub reading_order: ReadingOrder,
    pub shrink_to_fit: bool,
}

/// Everything about how a cell looks. Build one with the setters and register it with
/// [`XlsxWriter::add_style`](super::XlsxWriter::add_style).
///
/// ```
/// use fetlar::write::xlsx::Style;
/// let header = Style::new().bold().fill_rgb(0xDDEBF7).align_center().wrap();
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Style {
    pub num_format: NumFormat,
    pub font: Font,
    /// Solid background color.
    pub fill: Option<Color>,
    pub border: Border,
    pub alignment: Alignment,
    /// Cells locked when the sheet is protected (Excel's default is locked: `true`).
    pub locked: bool,
    /// Built on a named style: what this style leaves at its default comes from the named style.
    pub named: Option<NamedStyleId>,
}

impl Default for Style {
    fn default() -> Self {
        Style::new()
    }
}

impl Style {
    /// Normal: Calibri 11, no number format, no fill, no border, locked.
    pub fn new() -> Style {
        Style {
            num_format: NumFormat::General,
            font: Font::default(),
            fill: None,
            border: Border::default(),
            alignment: Alignment::default(),
            locked: true,
            named: None,
        }
    }
    #[must_use]
    pub fn num_format(mut self, code: &str) -> Style {
        self.num_format = if code == "General" {
            NumFormat::General
        } else {
            NumFormat::Code(code.into())
        };
        self
    }
    #[must_use]
    pub fn num_format_id(mut self, id: u8) -> Style {
        self.num_format = NumFormat::Builtin(id);
        self
    }
    #[must_use]
    pub fn bold(mut self) -> Style {
        self.font.bold = true;
        self
    }
    #[must_use]
    pub fn italic(mut self) -> Style {
        self.font.italic = true;
        self
    }
    #[must_use]
    pub fn underline(mut self, u: Underline) -> Style {
        self.font.underline = u;
        self
    }
    #[must_use]
    pub fn strike(mut self) -> Style {
        self.font.strike = true;
        self
    }
    #[must_use]
    pub fn script(mut self, s: VerticalAlign) -> Style {
        self.font.script = s;
        self
    }
    /// Font size in points (1 to 409).
    #[must_use]
    pub fn font_size(mut self, pt: f64) -> Style {
        self.font.size_centipoints = if pt.is_finite() {
            (pt * 100.0).round().clamp(0.0, 1e9) as u32
        } else {
            0
        };
        self
    }
    #[must_use]
    pub fn font_name(mut self, name: &str) -> Style {
        self.font.name = name.into();
        self
    }
    #[must_use]
    pub fn font_color(mut self, c: Color) -> Style {
        self.font.color = Some(c);
        self
    }
    #[must_use]
    pub fn font_rgb(self, rgb: u32) -> Style {
        self.font_color(Color::rgb(rgb))
    }
    #[must_use]
    pub fn fill(mut self, c: Color) -> Style {
        self.fill = Some(c);
        self
    }
    #[must_use]
    pub fn fill_rgb(self, rgb: u32) -> Style {
        self.fill(Color::rgb(rgb))
    }
    /// The same border on all four sides.
    #[must_use]
    pub fn border(mut self, style: BorderStyle, color: Option<Color>) -> Style {
        let s = BorderSide { style, color };
        self.border = Border {
            left: s,
            right: s,
            top: s,
            bottom: s,
        };
        self
    }
    #[must_use]
    pub fn align(mut self, h: HAlign) -> Style {
        self.alignment.horizontal = h;
        self
    }
    #[must_use]
    pub fn align_center(self) -> Style {
        self.align(HAlign::Center).valign(VAlign::Center)
    }
    #[must_use]
    pub fn valign(mut self, v: VAlign) -> Style {
        self.alignment.vertical = v;
        self
    }
    #[must_use]
    pub fn wrap(mut self) -> Style {
        self.alignment.wrap = true;
        self
    }
    #[must_use]
    pub fn indent(mut self, n: u8) -> Style {
        self.alignment.indent = n;
        self
    }
    #[must_use]
    pub fn rotation(mut self, degrees: i16) -> Style {
        self.alignment.rotation = degrees;
        self
    }
    #[must_use]
    pub fn reading_order(mut self, r: ReadingOrder) -> Style {
        self.alignment.reading_order = r;
        self
    }
    /// Right-to-left reading order, for Arabic and Hebrew cells.
    #[must_use]
    pub fn rtl(self) -> Style {
        self.reading_order(ReadingOrder::RightToLeft)
    }
    #[must_use]
    pub fn shrink_to_fit(mut self) -> Style {
        self.alignment.shrink_to_fit = true;
        self
    }
    #[must_use]
    pub fn locked(mut self, locked: bool) -> Style {
        self.locked = locked;
        self
    }
    #[must_use]
    pub fn based_on(mut self, named: NamedStyleId) -> Style {
        self.named = Some(named);
        self
    }

    /// Check the values. Fails with [`Error::Invalid`](crate::Error::Invalid).
    pub fn validate(&self) -> Result<()> {
        let a = &self.alignment;
        if !((-90..=90).contains(&a.rotation) || a.rotation == 255) {
            return Err(invalid("Text rotation must be -90 to 90, or 255 (stacked)"));
        }
        if a.indent > 250 {
            return Err(invalid("Indent must be 0 to 250"));
        }
        if !(100..=40900).contains(&self.font.size_centipoints) {
            return Err(invalid("Font size must be 1 to 409 points"));
        }
        let name = &self.font.name;
        if name.is_empty() || name.encode_utf16().count() > 31 || name.chars().any(is_ctrl) {
            return Err(invalid(
                "A font name must be 1 to 31 characters without control characters",
            ));
        }
        match &self.num_format {
            NumFormat::Builtin(id) if super::builtin_code(*id).is_none() => {
                return Err(invalid(format!("{id} is not a built-in number format id")))
            }
            NumFormat::Code(c)
                if c.is_empty() || c.chars().any(is_ctrl) || c.encode_utf16().count() > 255 =>
            {
                return Err(invalid(
                    "A number format code must be 1 to 255 characters without control characters",
                ))
            }
            _ => {}
        }
        Ok(())
    }

    /// This style with each part that is still at its default taken from `base`.
    fn over(&self, base: &Style) -> Style {
        let d = Style::new();
        Style {
            num_format: if self.num_format == d.num_format {
                base.num_format.clone()
            } else {
                self.num_format.clone()
            },
            font: if self.font == d.font {
                base.font.clone()
            } else {
                self.font.clone()
            },
            fill: self.fill.or(base.fill),
            border: if self.border == d.border {
                base.border.clone()
            } else {
                self.border.clone()
            },
            alignment: if self.alignment == d.alignment {
                base.alignment
            } else {
                self.alignment
            },
            locked: self.locked && base.locked,
            named: self.named,
        }
    }
}

fn is_ctrl(c: char) -> bool {
    c.is_control() || matches!(c, '\u{FFFE}' | '\u{FFFF}')
}

/// A cell format as `styles.xml` stores it: parts by index.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Xf {
    num_fmt: u32,
    font: u32,
    fill: u32,
    border: u32,
    align: Alignment,
    locked: bool,
    /// Index into the cell style xfs.
    parent: u32,
}

/// Interns the parts of styles and writes `styles.xml`.
pub(crate) struct Styles {
    by_style: FxHashMap<Style, StyleId>,
    fonts: Table<Font>,
    fills: Table<Option<Color>>,
    borders: Table<Border>,
    codes: Vec<String>,
    code_ids: FxHashMap<String, u32>,
    xfs: Table<Xf>,
    /// The cell style xfs: [0] is Normal.
    named: Vec<(String, Xf, Style)>,
    /// A style with a number format added: (style id, number format code) -> style id.
    derived: FxHashMap<(u64, String), StyleId>,
    /// The first style id of a style the user registered after the defaults.
    styles: Vec<Style>,
    dxfs: Table<super::Highlight>,
    /// Which writer these styles belong to.
    owner: u32,
}

/// An interning list.
struct Table<T> {
    items: Vec<T>,
    index: FxHashMap<T, u32>,
}

impl<T: Clone + Eq + std::hash::Hash> Table<T> {
    fn new() -> Self {
        Table {
            items: Vec::new(),
            index: FxHashMap::default(),
        }
    }
    fn intern(&mut self, v: &T) -> u32 {
        if let Some(&i) = self.index.get(v) {
            return i;
        }
        let i = self.items.len() as u32;
        self.items.push(v.clone());
        self.index.insert(v.clone(), i);
        i
    }
}

static NEXT_OWNER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// Excel allows 64,000 cell formats.
const MAX_XFS: usize = 64_000;
const MAX_NAMED: usize = 3_000;
/// Custom number formats Excel accepts (measured with Excel for Mac: 206 open, 207 are refused).
const MAX_CUSTOM_FORMATS: usize = 206;

impl Styles {
    pub(crate) fn new() -> Styles {
        let mut s = Styles {
            by_style: FxHashMap::default(),
            fonts: Table::new(),
            fills: Table::new(),
            borders: Table::new(),
            codes: Vec::new(),
            code_ids: FxHashMap::default(),
            xfs: Table::new(),
            named: Vec::new(),
            derived: FxHashMap::default(),
            styles: Vec::new(),
            dxfs: Table::new(),
            owner: NEXT_OWNER.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        };
        // Excel's defaults: font 0, fills 0 (none) and 1 (gray125, reserved), border 0, xf 0.
        let normal = Style::new();
        s.fonts.intern(&normal.font);
        s.fills.intern(&None);
        s.fills.items.push(None); // index 1 is written as gray125
        s.borders.intern(&normal.border);
        let xf = Xf {
            num_fmt: 0,
            font: 0,
            fill: 0,
            border: 0,
            align: Alignment::default(),
            locked: true,
            parent: 0,
        };
        s.named.push(("Normal".into(), xf.clone(), normal.clone()));
        s.xfs.intern(&xf);
        s.by_style.insert(normal.clone(), StyleId(0));
        s.styles.push(normal);
        s
    }

    fn xf_of(&mut self, st: &Style, parent: u32) -> Result<Xf> {
        let num_fmt = match &st.num_format {
            NumFormat::General => 0,
            NumFormat::Builtin(id) => u32::from(*id),
            NumFormat::Code(c) => match super::builtin_id(c) {
                Some(id) => u32::from(id),
                None => match self.code_ids.get(c) {
                    Some(&id) => id,
                    None => {
                        if self.codes.len() >= MAX_CUSTOM_FORMATS {
                            return Err(invalid(format!(
                                "Excel for Mac refuses a workbook with more than {MAX_CUSTOM_FORMATS} custom number formats (dates written without a format count too)"
                            )));
                        }
                        let id = 164 + self.codes.len() as u32;
                        self.codes.push(c.clone());
                        self.code_ids.insert(c.clone(), id);
                        id
                    }
                },
            },
        };
        Ok(Xf {
            num_fmt,
            font: self.fonts.intern(&st.font),
            fill: match st.fill {
                None => 0,
                Some(c) => {
                    // Index 1 is the reserved gray125 pattern; real fills start at 2.
                    let key = Some(c);
                    match self.fills.index.get(&key) {
                        Some(&i) => i,
                        None => {
                            let i = self.fills.items.len() as u32;
                            self.fills.items.push(key);
                            self.fills.index.insert(key, i);
                            i
                        }
                    }
                }
            },
            border: self.borders.intern(&st.border),
            align: st.alignment,
            locked: st.locked,
            parent,
        })
    }

    /// Register a style; the same style gives the same id.
    pub(crate) fn add(&mut self, st: &Style) -> Result<StyleId> {
        if let Some(&id) = self.by_style.get(st) {
            return Ok(id);
        }
        st.validate()?;
        let resolved;
        let (use_st, parent) = match st.named {
            Some(n) => {
                let Some((_, _, base)) = self.named.get(n.0 as usize) else {
                    return Err(invalid("Unknown named style"));
                };
                resolved = st.over(base);
                (&resolved, n.0)
            }
            None => (st, 0),
        };
        let xf = self.xf_of(use_st, parent)?;
        if !self.xfs.index.contains_key(&xf) && self.xfs.items.len() >= MAX_XFS {
            return Err(invalid("Excel allows at most 64,000 cell formats"));
        }
        let i = self.xfs.intern(&xf);
        let id = self.mk(i);
        self.by_style.insert(st.clone(), id);
        // `styles` is indexed by xf id so derived styles can start from the registered style.
        while self.styles.len() <= id.index() as usize {
            self.styles.push(Style::new());
        }
        if let Some(slot) = self.styles.get_mut(id.index() as usize) {
            *slot = use_st.clone();
        }
        Ok(id)
    }

    pub(crate) fn add_named(&mut self, name: &str, st: &Style) -> Result<NamedStyleId> {
        st.validate()?;
        if name.is_empty() || name.encode_utf16().count() > 255 || name.chars().any(is_ctrl) {
            return Err(invalid(
                "A style name must be 1 to 255 characters without control characters",
            ));
        }
        if self
            .named
            .iter()
            .any(|(n, _, _)| super::fold(n) == super::fold(name))
        {
            return Err(invalid(format!(
                "There is already a style named \"{name}\""
            )));
        }
        if self.named.len() >= MAX_NAMED {
            return Err(invalid("Too many named styles"));
        }
        let full = match st.named {
            Some(b) => match self.named.get(b.0 as usize) {
                Some((_, _, base)) => st.over(base),
                None => return Err(invalid("Unknown named style")),
            },
            None => st.clone(),
        };
        let xf = self.xf_of(&full, 0)?;
        self.named.push((name.into(), xf, full));
        Ok(NamedStyleId(self.named.len() as u32 - 1))
    }

    /// The style `id` with number format `code`, unless it has a number format already.
    pub(crate) fn with_format(&mut self, id: StyleId, code: &str) -> Result<StyleId> {
        if let Some(&d) = self.derived.get(&(id.0, code.to_string())) {
            return Ok(d);
        }
        let mut st = self
            .styles
            .get(id.index() as usize)
            .cloned()
            .unwrap_or_default();
        if st.num_format != NumFormat::General {
            return Ok(id);
        }
        st.num_format = NumFormat::Code(code.into());
        let parent = self
            .xfs
            .items
            .get(id.index() as usize)
            .map_or(0, |x| x.parent);
        let xf = self.xf_of(&st, parent)?;
        if !self.xfs.index.contains_key(&xf) && self.xfs.items.len() >= MAX_XFS {
            return Err(invalid("Excel allows at most 64,000 cell formats"));
        }
        let i = self.xfs.intern(&xf);
        let new = self.mk(i);
        while self.styles.len() <= new.index() as usize {
            self.styles.push(Style::new());
        }
        if let Some(slot) = self.styles.get_mut(new.index() as usize) {
            *slot = st;
        }
        self.derived.insert((id.0, code.to_string()), new);
        Ok(new)
    }

    /// Register the look of a conditional format; returns its `dxfId`.
    pub(crate) fn add_dxf(&mut self, h: &super::Highlight) -> u32 {
        self.dxfs.intern(h)
    }

    /// The id of cell format `index` of this registry. Index 0 is the default style of every writer.
    fn mk(&self, index: u32) -> StyleId {
        if index == 0 {
            StyleId::DEFAULT
        } else {
            StyleId((u64::from(self.owner) << 32) | u64::from(index))
        }
    }

    /// Whether style `id` is one this registry made.
    pub(crate) fn contains(&self, id: StyleId) -> bool {
        let owner = (id.0 >> 32) as u32;
        (owner == 0 || owner == self.owner) && (id.index() as usize) < self.xfs.items.len()
    }

    pub(crate) fn has_num_format(&self, id: StyleId) -> bool {
        self.xfs
            .items
            .get(id.index() as usize)
            .is_some_and(|x| x.num_fmt != 0)
    }

    pub(crate) fn write_xml(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        );
        if !self.codes.is_empty() {
            out.extend_from_slice(b"<numFmts count=\"");
            num(out, self.codes.len() as u64);
            out.extend_from_slice(b"\">");
            for (i, c) in self.codes.iter().enumerate() {
                out.extend_from_slice(b"<numFmt numFmtId=\"");
                num(out, 164 + i as u64);
                out.extend_from_slice(b"\" formatCode=\"");
                attr(out, c);
                out.extend_from_slice(b"\"/>");
            }
            out.extend_from_slice(b"</numFmts>");
        }
        out.extend_from_slice(b"<fonts count=\"");
        num(out, self.fonts.items.len() as u64);
        out.extend_from_slice(b"\">");
        for f in &self.fonts.items {
            write_font(out, f);
        }
        out.extend_from_slice(b"</fonts><fills count=\"");
        num(out, self.fills.items.len() as u64);
        out.extend_from_slice(b"\">");
        for (i, f) in self.fills.items.iter().enumerate() {
            match (i, f) {
                (0, _) => {
                    out.extend_from_slice(b"<fill><patternFill patternType=\"none\"/></fill>")
                }
                (1, _) => {
                    out.extend_from_slice(b"<fill><patternFill patternType=\"gray125\"/></fill>");
                }
                (_, Some(c)) => {
                    out.extend_from_slice(
                        b"<fill><patternFill patternType=\"solid\"><fgColor rgb=\"",
                    );
                    color(out, *c);
                    out.extend_from_slice(b"\"/><bgColor indexed=\"64\"/></patternFill></fill>");
                }
                _ => out.extend_from_slice(b"<fill><patternFill patternType=\"none\"/></fill>"),
            }
        }
        out.extend_from_slice(b"</fills><borders count=\"");
        num(out, self.borders.items.len() as u64);
        out.extend_from_slice(b"\">");
        for b in &self.borders.items {
            out.extend_from_slice(b"<border>");
            side(out, "left", b.left);
            side(out, "right", b.right);
            side(out, "top", b.top);
            side(out, "bottom", b.bottom);
            out.extend_from_slice(b"<diagonal/></border>");
        }
        out.extend_from_slice(b"</borders><cellStyleXfs count=\"");
        num(out, self.named.len() as u64);
        out.extend_from_slice(b"\">");
        for (_, xf, _) in &self.named {
            write_xf(out, xf, false);
        }
        out.extend_from_slice(b"</cellStyleXfs><cellXfs count=\"");
        num(out, self.xfs.items.len() as u64);
        out.extend_from_slice(b"\">");
        for xf in &self.xfs.items {
            write_xf(out, xf, true);
        }
        out.extend_from_slice(b"</cellXfs><cellStyles count=\"");
        num(out, self.named.len() as u64);
        out.extend_from_slice(b"\">");
        for (i, (name, _, _)) in self.named.iter().enumerate() {
            out.extend_from_slice(b"<cellStyle name=\"");
            attr(out, name);
            out.extend_from_slice(b"\" xfId=\"");
            num(out, i as u64);
            out.extend_from_slice(if i == 0 {
                b"\" builtinId=\"0\"/>"
            } else {
                b"\"/>"
            });
        }
        out.extend_from_slice(b"</cellStyles><dxfs count=\"");
        num(out, self.dxfs.items.len() as u64);
        out.extend_from_slice(b"\">");
        for h in &self.dxfs.items {
            out.extend_from_slice(b"<dxf>");
            if h.font_color.is_some() || h.bold {
                out.extend_from_slice(b"<font>");
                if h.bold {
                    out.extend_from_slice(b"<b/>");
                }
                if let Some(c) = h.font_color {
                    out.extend_from_slice(b"<color rgb=\"");
                    color(out, c);
                    out.extend_from_slice(b"\"/>");
                }
                out.extend_from_slice(b"</font>");
            }
            if let Some(c) = h.fill {
                out.extend_from_slice(b"<fill><patternFill><bgColor rgb=\"");
                color(out, c);
                out.extend_from_slice(b"\"/></patternFill></fill>");
            }
            out.extend_from_slice(b"</dxf>");
        }
        out.extend_from_slice(b"</dxfs></styleSheet>");
    }
}

pub(crate) fn hex_color(out: &mut Vec<u8>, c: Color) {
    color(out, c);
}

fn color(out: &mut Vec<u8>, c: Color) {
    out.extend_from_slice(b"FF");
    for shift in [20, 16, 12, 8, 4, 0] {
        out.push(hex_digit(c.0 >> shift));
    }
}

fn side(out: &mut Vec<u8>, tag: &str, s: BorderSide) {
    out.push(b'<');
    out.extend_from_slice(tag.as_bytes());
    if s.style == BorderStyle::None {
        out.extend_from_slice(b"/>");
        return;
    }
    out.extend_from_slice(b" style=\"");
    out.extend_from_slice(s.style.name().as_bytes());
    out.extend_from_slice(b"\">");
    match s.color {
        Some(c) => {
            out.extend_from_slice(b"<color rgb=\"");
            color(out, c);
            out.extend_from_slice(b"\"/>");
        }
        None => out.extend_from_slice(b"<color auto=\"1\"/>"),
    }
    out.extend_from_slice(b"</");
    out.extend_from_slice(tag.as_bytes());
    out.push(b'>');
}

fn write_font(out: &mut Vec<u8>, f: &Font) {
    out.extend_from_slice(b"<font>");
    if f.bold {
        out.extend_from_slice(b"<b/>");
    }
    if f.italic {
        out.extend_from_slice(b"<i/>");
    }
    if f.strike {
        out.extend_from_slice(b"<strike/>");
    }
    match f.underline {
        Underline::None => {}
        Underline::Single => out.extend_from_slice(b"<u/>"),
        Underline::Double => out.extend_from_slice(b"<u val=\"double\"/>"),
        Underline::SingleAccounting => out.extend_from_slice(b"<u val=\"singleAccounting\"/>"),
        Underline::DoubleAccounting => out.extend_from_slice(b"<u val=\"doubleAccounting\"/>"),
    }
    match f.script {
        VerticalAlign::Baseline => {}
        VerticalAlign::Superscript => out.extend_from_slice(b"<vertAlign val=\"superscript\"/>"),
        VerticalAlign::Subscript => out.extend_from_slice(b"<vertAlign val=\"subscript\"/>"),
    }
    out.extend_from_slice(b"<sz val=\"");
    let whole = u64::from(f.size_centipoints / 100);
    num(out, whole);
    let frac = f.size_centipoints % 100;
    if frac != 0 {
        out.push(b'.');
        if frac.is_multiple_of(10) {
            num(out, u64::from(frac / 10));
        } else {
            out.push(b'0' + (frac / 10) as u8);
            out.push(b'0' + (frac % 10) as u8);
        }
    }
    out.extend_from_slice(b"\"/>");
    if let Some(c) = f.color {
        out.extend_from_slice(b"<color rgb=\"");
        color(out, c);
        out.extend_from_slice(b"\"/>");
    }
    out.extend_from_slice(b"<name val=\"");
    attr(out, &f.name);
    out.extend_from_slice(b"\"/><family val=\"2\"/></font>");
}

fn write_xf(out: &mut Vec<u8>, xf: &Xf, cell_xf: bool) {
    out.extend_from_slice(b"<xf numFmtId=\"");
    num(out, u64::from(xf.num_fmt));
    out.extend_from_slice(b"\" fontId=\"");
    num(out, u64::from(xf.font));
    out.extend_from_slice(b"\" fillId=\"");
    num(out, u64::from(xf.fill));
    out.extend_from_slice(b"\" borderId=\"");
    num(out, u64::from(xf.border));
    if cell_xf {
        out.extend_from_slice(b"\" xfId=\"");
        num(out, u64::from(xf.parent));
    }
    out.push(b'"');
    if xf.num_fmt != 0 {
        out.extend_from_slice(b" applyNumberFormat=\"1\"");
    }
    if xf.font != 0 {
        out.extend_from_slice(b" applyFont=\"1\"");
    }
    if xf.fill != 0 {
        out.extend_from_slice(b" applyFill=\"1\"");
    }
    if xf.border != 0 {
        out.extend_from_slice(b" applyBorder=\"1\"");
    }
    let a = xf.align;
    let has_align = a != Alignment::default();
    if has_align {
        out.extend_from_slice(b" applyAlignment=\"1\"");
    }
    if !xf.locked {
        out.extend_from_slice(b" applyProtection=\"1\"");
    }
    if !has_align && xf.locked {
        out.extend_from_slice(b"/>");
        return;
    }
    out.push(b'>');
    if has_align {
        out.extend_from_slice(b"<alignment");
        let h = match a.horizontal {
            HAlign::General => "",
            HAlign::Left => "left",
            HAlign::Center => "center",
            HAlign::Right => "right",
            HAlign::Fill => "fill",
            HAlign::Justify => "justify",
            HAlign::CenterContinuous => "centerContinuous",
            HAlign::Distributed => "distributed",
        };
        if !h.is_empty() {
            out.extend_from_slice(b" horizontal=\"");
            out.extend_from_slice(h.as_bytes());
            out.push(b'"');
        }
        let v = match a.vertical {
            VAlign::Bottom => "",
            VAlign::Top => "top",
            VAlign::Center => "center",
            VAlign::Justify => "justify",
            VAlign::Distributed => "distributed",
        };
        if !v.is_empty() {
            out.extend_from_slice(b" vertical=\"");
            out.extend_from_slice(v.as_bytes());
            out.push(b'"');
        }
        if a.rotation != 0 {
            // Excel stores counterclockwise degrees as 0 to 90 and clockwise as 91 to 180.
            let r = if a.rotation < 0 {
                90 - a.rotation
            } else {
                a.rotation
            };
            out.extend_from_slice(b" textRotation=\"");
            num(out, r as u64);
            out.push(b'"');
        }
        if a.wrap {
            out.extend_from_slice(b" wrapText=\"1\"");
        }
        if a.indent != 0 {
            out.extend_from_slice(b" indent=\"");
            num(out, u64::from(a.indent));
            out.push(b'"');
        }
        if a.shrink_to_fit {
            out.extend_from_slice(b" shrinkToFit=\"1\"");
        }
        match a.reading_order {
            ReadingOrder::Context => {}
            ReadingOrder::LeftToRight => out.extend_from_slice(b" readingOrder=\"1\""),
            ReadingOrder::RightToLeft => out.extend_from_slice(b" readingOrder=\"2\""),
        }
        out.extend_from_slice(b"/>");
    }
    if !xf.locked {
        out.extend_from_slice(b"<protection locked=\"0\"/>");
    }
    out.extend_from_slice(b"</xf>");
}
