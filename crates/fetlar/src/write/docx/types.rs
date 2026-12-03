//! Small value types shared by the DOCX writer: lengths, colors, borders, shading and the enumerations
//! Word's XML uses.

use super::xml::{attr, num_i};
use crate::error::{invalid, Result};

/// A length in twentieths of a point (twips), Word's unit for page sizes, margins, indents and spacing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Length(pub i32);

impl Length {
    pub const ZERO: Length = Length(0);
    pub const fn twips(n: i32) -> Length {
        Length(n)
    }
    /// Points (1/72 inch).
    pub fn pt(p: f64) -> Length {
        Length((p * 20.0).round() as i32)
    }
    pub fn inches(i: f64) -> Length {
        Length((i * 1440.0).round() as i32)
    }
    pub fn cm(c: f64) -> Length {
        Length((c * 566.929_133_858).round() as i32)
    }
    pub fn mm(m: f64) -> Length {
        Length((m * 56.692_913_385_8).round() as i32)
    }
    /// English metric units, for drawings (914,400 to the inch).
    pub fn emu(self) -> i64 {
        i64::from(self.0) * 635
    }
}

/// A color: automatic (the reader's choice, black on white) or red, green and blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Color {
    Auto,
    Rgb(u32),
}

impl Color {
    /// `0xRRGGBB`.
    pub const fn rgb(v: u32) -> Color {
        Color::Rgb(v & 0xFF_FFFF)
    }
    /// `auto`, `RRGGBB` or `#RRGGBB`.
    pub fn parse(s: &str) -> Result<Color> {
        let t = s.strip_prefix('#').unwrap_or(s);
        if t.eq_ignore_ascii_case("auto") {
            return Ok(Color::Auto);
        }
        if t.len() == 6 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
            if let Ok(v) = u32::from_str_radix(t, 16) {
                return Ok(Color::Rgb(v));
            }
        }
        Err(invalid(format!(
            "Color \"{s}\" is not auto or six hex digits (RRGGBB)"
        )))
    }
    pub(super) fn write(self, out: &mut Vec<u8>) {
        match self {
            Color::Auto => out.extend_from_slice(b"auto"),
            Color::Rgb(v) => {
                for shift in [20, 16, 12, 8, 4, 0] {
                    out.push(super::xml::hex_digit(v >> shift));
                }
            }
        }
    }
}

macro_rules! names {
    ($(#[$m:meta])* $name:ident { $($var:ident = $s:literal,)+ }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name { $($var,)+ }
        impl $name {
            /// The word Word's XML uses.
            pub const fn xml(self) -> &'static str {
                match self { $($name::$var => $s,)+ }
            }
            /// Look a value up by its XML word (ignoring case).
            pub fn from_name(s: &str) -> Option<Self> {
                $(if s.eq_ignore_ascii_case($s) { return Some($name::$var); })+
                None
            }
        }
    };
}

names!(
    /// Highlight colors (the 16 Word offers).
    Highlight {
        Black = "black", Blue = "blue", Cyan = "cyan", DarkBlue = "darkBlue", DarkCyan = "darkCyan",
        DarkGray = "darkGray", DarkGreen = "darkGreen", DarkMagenta = "darkMagenta", DarkRed = "darkRed",
        DarkYellow = "darkYellow", Green = "green", LightGray = "lightGray", Magenta = "magenta",
        None = "none", Red = "red", White = "white", Yellow = "yellow",
    }
);

names!(
    /// Underline styles.
    Underline {
        Single = "single", Words = "words", Double = "double", Thick = "thick", Dotted = "dotted",
        DottedHeavy = "dottedHeavy", Dash = "dash", DashedHeavy = "dashedHeavy", DashLong = "dashLong",
        DashLongHeavy = "dashLongHeavy", DotDash = "dotDash", DashDotHeavy = "dashDotHeavy",
        DotDotDash = "dotDotDash", DashDotDotHeavy = "dashDotDotHeavy", Wave = "wave",
        WavyHeavy = "wavyHeavy", WavyDouble = "wavyDouble", None = "none",
    }
);

names!(
    /// Superscript and subscript.
    VertAlign {
        Baseline = "baseline", Superscript = "superscript", Subscript = "subscript",
    }
);

names!(
    /// Paragraph alignment as Word writes it. In a right-to-left paragraph Word reads `Left` as the
    /// leading edge (the right) and `Right` as the trailing edge; `Start` and `End` say that directly (Word
    /// 2010 and later). `Both` is justified; `Distribute` spreads letters too; the kashida values stretch
    /// Arabic letters.
    Align {
        Left = "left", Center = "center", Right = "right", Both = "both", Distribute = "distribute",
        Start = "start", End = "end", ThaiDistribute = "thaiDistribute", LowKashida = "lowKashida",
        MediumKashida = "mediumKashida", HighKashida = "highKashida",
    }
);

names!(
    /// Border line styles.
    BorderStyle {
        None = "none", Single = "single", Thick = "thick", Double = "double", Dotted = "dotted",
        Dashed = "dashed", DotDash = "dotDash", DotDotDash = "dotDotDash", Triple = "triple",
        ThinThickSmallGap = "thinThickSmallGap", ThickThinSmallGap = "thickThinSmallGap",
        ThinThickThinSmallGap = "thinThickThinSmallGap", ThinThickMediumGap = "thinThickMediumGap",
        ThickThinMediumGap = "thickThinMediumGap", ThinThickLargeGap = "thinThickLargeGap",
        ThickThinLargeGap = "thickThinLargeGap", Wave = "wave", DoubleWave = "doubleWave",
        DashSmallGap = "dashSmallGap", DashDotStroked = "dashDotStroked", ThreeDEmboss = "threeDEmboss",
        ThreeDEngrave = "threeDEngrave", Outset = "outset", Inset = "inset", Nil = "nil",
    }
);

names!(
    /// Shading patterns. `Clear` with a fill color is a plain background; `Solid` paints the pattern color.
    ShadingPattern {
        Clear = "clear", Solid = "solid", Pct5 = "pct5", Pct10 = "pct10", Pct20 = "pct20",
        Pct25 = "pct25", Pct30 = "pct30", Pct40 = "pct40", Pct50 = "pct50", Pct60 = "pct60",
        Pct70 = "pct70", Pct75 = "pct75", Pct80 = "pct80", Pct90 = "pct90", HorzStripe = "horzStripe",
        VertStripe = "vertStripe", ReverseDiagStripe = "reverseDiagStripe", DiagStripe = "diagStripe",
        HorzCross = "horzCross", DiagCross = "diagCross", Nil = "nil",
    }
);

names!(
    /// Kinds of tab stop.
    TabKind {
        Left = "left", Center = "center", Right = "right", Decimal = "decimal", Bar = "bar",
        Clear = "clear", Start = "start", End = "end",
    }
);

names!(
    /// What fills the space before a tab stop.
    TabLeader {
        None = "none", Dot = "dot", Hyphen = "hyphen", Underscore = "underscore", Heavy = "heavy",
        MiddleDot = "middleDot",
    }
);

names!(
    /// Vertical alignment of a cell or of a page.
    VAlign {
        Top = "top", Center = "center", Bottom = "bottom", Both = "both",
    }
);

names!(
    /// Text flow in a cell, a paragraph or a section.
    TextDirection {
        LrTb = "lrTb", TbRl = "tbRl", BtLr = "btLr", LrTbV = "lrTbV", TbRlV = "tbRlV", TbLrV = "tbLrV",
    }
);

names!(
    /// Number formats for lists, page numbers and notes. `ArabicAlpha` is the letters أ ب ت ث (hijā'ī order),
    /// `ArabicAbjad` أ ب ج د (abjad order).
    ///
    /// `HindiNumbers` (`hindiNumbers`, what Word writes for its own "Hindi Arabic" style) is the format Word
    /// uses for the digits ١ ٢ ٣, but the digit script is chosen by Word, not by the file: measured with Word for
    /// Mac (English UI) it shows the Devanagari digits १ २ ३ in list labels and page numbers whatever the
    /// language, direction, font or `w:lang` of the label says, and LibreOffice shows 1 2 3. Nothing in the file
    /// changes that (tried: run language, `w:rtl`, complex-script fonts, `custom` formats). Where the digits
    /// must be ١ ٢ ٣ on every reader, write the numbers as text.
    NumberFormat {
        Decimal = "decimal", UpperRoman = "upperRoman", LowerRoman = "lowerRoman",
        UpperLetter = "upperLetter", LowerLetter = "lowerLetter", Ordinal = "ordinal",
        CardinalText = "cardinalText", OrdinalText = "ordinalText", Bullet = "bullet", None = "none",
        DecimalZero = "decimalZero", DecimalEnclosedCircle = "decimalEnclosedCircle",
        DecimalEnclosedParen = "decimalEnclosedParen", ArabicAlpha = "arabicAlpha",
        ArabicAbjad = "arabicAbjad", HindiNumbers = "hindiNumbers", HindiConsonants = "hindiConsonants",
        HindiVowels = "hindiVowels", HindiCounting = "hindiCounting", HebrewOne = "hebrew1",
        HebrewTwo = "hebrew2", ThaiNumbers = "thaiNumbers", ChineseCounting = "chineseCounting",
        TaiwaneseCounting = "taiwaneseCounting", JapaneseCounting = "japaneseCounting",
        KoreanCounting = "koreanCounting", Russian = "russianLower", RussianUpper = "russianUpper",
        DecimalFullWidth = "decimalFullWidth", Hex = "hex", Chicago = "chicago",
    }
);

/// A text border (also used for paragraphs, cells and pages).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Border {
    pub style: BorderStyle,
    /// Line width in points; Word keeps eighths of a point, from 0.25 to 12.
    pub width_pt: f32,
    /// Distance from the text, in points (0 to 31).
    pub space_pt: u32,
    pub color: Color,
    pub shadow: bool,
}

impl Border {
    pub fn new(style: BorderStyle, width_pt: f32, color: Color) -> Border {
        Border {
            style,
            width_pt,
            space_pt: 0,
            color,
            shadow: false,
        }
    }
    /// A thin black single line.
    pub fn single() -> Border {
        Border::new(BorderStyle::Single, 0.5, Color::Auto)
    }
    #[must_use]
    pub fn space(mut self, pt: u32) -> Border {
        self.space_pt = pt;
        self
    }
    #[must_use]
    pub fn shadow(mut self) -> Border {
        self.shadow = true;
        self
    }
    pub(super) fn check(&self) -> Result<()> {
        if !(self.width_pt.is_finite() && (0.0..=12.0).contains(&self.width_pt)) {
            return Err(invalid("A border is 0 to 12 points wide"));
        }
        if self.space_pt > 31 {
            return Err(invalid(
                "The space between a border and the text is 0 to 31 points",
            ));
        }
        Ok(())
    }
    pub(super) fn write(&self, out: &mut Vec<u8>, tag: &str) {
        out.extend_from_slice(b"<w:");
        out.extend_from_slice(tag.as_bytes());
        out.extend_from_slice(b" w:val=\"");
        out.extend_from_slice(self.style.xml().as_bytes());
        out.extend_from_slice(b"\" w:sz=\"");
        // Eighths of a point, at least 2 (Word's minimum line), as Word writes them.
        let sz = ((self.width_pt * 8.0).round() as u32).clamp(2, 96);
        num_i(out, i64::from(sz));
        out.extend_from_slice(b"\" w:space=\"");
        num_i(out, i64::from(self.space_pt));
        out.extend_from_slice(b"\" w:color=\"");
        self.color.write(out);
        out.push(b'"');
        if self.shadow {
            out.extend_from_slice(b" w:shadow=\"1\"");
        }
        out.extend_from_slice(b"/>");
    }
}

/// Background shading.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Shading {
    pub pattern: ShadingPattern,
    /// The background (with `Clear`) or the pattern's gaps.
    pub fill: Color,
    /// The pattern's own color.
    pub color: Color,
}

impl Shading {
    /// A plain background color.
    pub fn fill(c: Color) -> Shading {
        Shading {
            pattern: ShadingPattern::Clear,
            fill: c,
            color: Color::Auto,
        }
    }
    #[must_use]
    pub fn pattern(mut self, p: ShadingPattern, color: Color) -> Shading {
        self.pattern = p;
        self.color = color;
        self
    }
    pub(super) fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"<w:shd w:val=\"");
        out.extend_from_slice(self.pattern.xml().as_bytes());
        out.extend_from_slice(b"\" w:color=\"");
        self.color.write(out);
        out.extend_from_slice(b"\" w:fill=\"");
        self.fill.write(out);
        out.extend_from_slice(b"\"/>");
    }
}

/// Languages of a run or of the document: BCP 47 tags such as `en-US` or `ar-SA`. `bidi` is the one for
/// right-to-left (complex script) text.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Lang {
    pub val: Option<String>,
    pub east_asia: Option<String>,
    pub bidi: Option<String>,
}

impl Lang {
    pub fn new() -> Lang {
        Lang::default()
    }
    /// Latin text in `val`, right-to-left text in `bidi`.
    pub fn of(val: &str, bidi: &str) -> Lang {
        Lang {
            val: Some(val.into()),
            east_asia: None,
            bidi: Some(bidi.into()),
        }
    }
    /// Arabic (Saudi Arabia) for right-to-left text.
    pub fn arabic() -> Lang {
        Lang {
            val: None,
            east_asia: None,
            bidi: Some("ar-SA".into()),
        }
    }
    #[must_use]
    pub fn val(mut self, v: &str) -> Lang {
        self.val = Some(v.into());
        self
    }
    #[must_use]
    pub fn east_asia(mut self, v: &str) -> Lang {
        self.east_asia = Some(v.into());
        self
    }
    #[must_use]
    pub fn bidi(mut self, v: &str) -> Lang {
        self.bidi = Some(v.into());
        self
    }
    pub(super) fn check(&self) -> Result<()> {
        for t in [&self.val, &self.east_asia, &self.bidi]
            .into_iter()
            .flatten()
        {
            if t.is_empty()
                || t.len() > 35
                || !t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return Err(invalid(format!(
                    "\"{t}\" is not a language tag such as en-US"
                )));
            }
        }
        Ok(())
    }
    pub(super) fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"<w:lang");
        for (k, v) in [
            ("val", &self.val),
            ("eastAsia", &self.east_asia),
            ("bidi", &self.bidi),
        ] {
            if let Some(v) = v {
                out.extend_from_slice(b" w:");
                out.extend_from_slice(k.as_bytes());
                out.extend_from_slice(b"=\"");
                attr(out, v);
                out.push(b'"');
            }
        }
        out.extend_from_slice(b"/>");
    }
}

/// Fonts by script. `ascii` and `h_ansi` cover Latin text, `cs` Arabic, Hebrew and other complex scripts,
/// `east_asia` Chinese, Japanese and Korean.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Fonts {
    pub ascii: Option<String>,
    pub h_ansi: Option<String>,
    pub east_asia: Option<String>,
    pub cs: Option<String>,
}

impl Fonts {
    pub fn new() -> Fonts {
        Fonts::default()
    }
    /// One font for Latin text (ascii and high ANSI).
    pub fn latin(name: &str) -> Fonts {
        Fonts {
            ascii: Some(name.into()),
            h_ansi: Some(name.into()),
            east_asia: None,
            cs: None,
        }
    }
    /// One font for everything.
    pub fn all(name: &str) -> Fonts {
        Fonts {
            ascii: Some(name.into()),
            h_ansi: Some(name.into()),
            east_asia: Some(name.into()),
            cs: Some(name.into()),
        }
    }
    #[must_use]
    pub fn cs(mut self, name: &str) -> Fonts {
        self.cs = Some(name.into());
        self
    }
    #[must_use]
    pub fn east_asia(mut self, name: &str) -> Fonts {
        self.east_asia = Some(name.into());
        self
    }
    pub(super) fn is_empty(&self) -> bool {
        self.ascii.is_none()
            && self.h_ansi.is_none()
            && self.east_asia.is_none()
            && self.cs.is_none()
    }
    pub(super) fn write(&self, out: &mut Vec<u8>) {
        if self.is_empty() {
            return;
        }
        out.extend_from_slice(b"<w:rFonts");
        for (k, v) in [
            ("ascii", &self.ascii),
            ("hAnsi", &self.h_ansi),
            ("eastAsia", &self.east_asia),
            ("cs", &self.cs),
        ] {
            if let Some(v) = v {
                out.extend_from_slice(b" w:");
                out.extend_from_slice(k.as_bytes());
                out.extend_from_slice(b"=\"");
                attr(out, v);
                out.push(b'"');
            }
        }
        out.extend_from_slice(b"/>");
    }
}

/// Whether `s` has a character from a right-to-left script (Arabic, Hebrew, Syriac, Thaana, N'Ko and their
/// presentation forms).
pub fn has_rtl(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(c as u32,
            0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFC | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF)
    })
}

pub(super) fn bool_el(out: &mut Vec<u8>, tag: &str, v: Option<bool>) {
    match v {
        Some(true) => {
            out.extend_from_slice(b"<w:");
            out.extend_from_slice(tag.as_bytes());
            out.extend_from_slice(b"/>");
        }
        Some(false) => {
            out.extend_from_slice(b"<w:");
            out.extend_from_slice(tag.as_bytes());
            out.extend_from_slice(b" w:val=\"0\"/>");
        }
        None => {}
    }
}

pub(super) fn val_el(out: &mut Vec<u8>, tag: &str, v: i64) {
    out.extend_from_slice(b"<w:");
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(b" w:val=\"");
    num_i(out, v);
    out.extend_from_slice(b"\"/>");
}

pub(super) fn str_el(out: &mut Vec<u8>, tag: &str, v: &str) {
    out.extend_from_slice(b"<w:");
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(b" w:val=\"");
    attr(out, v);
    out.extend_from_slice(b"\"/>");
}
