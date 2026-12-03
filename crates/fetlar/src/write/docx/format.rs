//! Character and paragraph formatting.

use super::types::{
    bool_el, str_el, val_el, Align, Border, Color, Fonts, Highlight, Lang, Length, Shading,
    TabKind, TabLeader, TextDirection, Underline, VertAlign,
};
use super::xml::{attr, num_i};
use crate::error::{invalid, Result};

/// Character formatting. Every field that is `None` is left to the style.
///
/// In a right-to-left run Word uses the complex-script variants (`bold_cs`, `italic_cs`, `size_cs` and the
/// `cs` font). [`bold`](RunFormat::bold), [`italic`](RunFormat::italic) and [`size`](RunFormat::size) set both
/// variants, as Word does when you press Ctrl+B; set the `_cs` fields afterwards to tell them apart.
#[derive(Clone, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct RunFormat {
    /// A character style, by id.
    pub style: Option<String>,
    pub fonts: Fonts,
    pub bold: Option<bool>,
    pub bold_cs: Option<bool>,
    pub italic: Option<bool>,
    pub italic_cs: Option<bool>,
    pub caps: Option<bool>,
    pub small_caps: Option<bool>,
    pub strike: Option<bool>,
    pub double_strike: Option<bool>,
    pub outline: Option<bool>,
    pub shadow: Option<bool>,
    pub emboss: Option<bool>,
    pub imprint: Option<bool>,
    /// Never spell-check this text.
    pub no_proof: Option<bool>,
    /// Hidden text (`vanish`).
    pub hidden: Option<bool>,
    pub color: Option<Color>,
    /// Extra space between characters, in points (negative condenses).
    pub spacing_pt: Option<f32>,
    /// Horizontal scale in percent (50 to 600).
    pub scale_pct: Option<u16>,
    /// Kerning from this size up, in points.
    pub kern_pt: Option<f32>,
    /// Raise (positive) or lower (negative) the text, in points.
    pub position_pt: Option<f32>,
    /// Size in points, in steps of a half.
    pub size: Option<f32>,
    pub size_cs: Option<f32>,
    pub highlight: Option<Highlight>,
    /// Underline style and optional color.
    pub underline: Option<(Underline, Option<Color>)>,
    pub border: Option<Border>,
    pub shading: Option<Shading>,
    pub vert_align: Option<VertAlign>,
    /// Right-to-left run: Arabic, Hebrew. `None` leaves it to the style.
    pub rtl: Option<bool>,
    /// Complex-script run (rarely needed: `rtl` runs are complex script already).
    pub cs: Option<bool>,
    pub lang: Option<Lang>,
}

macro_rules! flag_setters {
    ($($name:ident),+ $(,)?) => {
        $(
            #[must_use]
            pub fn $name(mut self, on: bool) -> Self {
                self.$name = Some(on);
                self
            }
        )+
    };
}

impl RunFormat {
    pub fn new() -> RunFormat {
        RunFormat::default()
    }
    /// Bold, in the Latin and the complex-script variants.
    #[must_use]
    pub fn bold(mut self, on: bool) -> Self {
        self.bold = Some(on);
        self.bold_cs = Some(on);
        self
    }
    #[must_use]
    pub fn italic(mut self, on: bool) -> Self {
        self.italic = Some(on);
        self.italic_cs = Some(on);
        self
    }
    /// Size in points, for Latin and complex-script text.
    #[must_use]
    pub fn size(mut self, pt: f32) -> Self {
        self.size = Some(pt);
        self.size_cs = Some(pt);
        self
    }
    flag_setters!(
        caps,
        small_caps,
        strike,
        double_strike,
        outline,
        shadow,
        emboss,
        imprint,
        no_proof,
        hidden,
        bold_cs,
        italic_cs,
        rtl,
        cs,
    );
    #[must_use]
    pub fn style(mut self, id: &str) -> Self {
        self.style = Some(id.into());
        self
    }
    #[must_use]
    pub fn fonts(mut self, f: Fonts) -> Self {
        self.fonts = f;
        self
    }
    /// One font for Latin text.
    #[must_use]
    pub fn font(mut self, name: &str) -> Self {
        self.fonts.ascii = Some(name.into());
        self.fonts.h_ansi = Some(name.into());
        self
    }
    #[must_use]
    pub fn color(mut self, c: Color) -> Self {
        self.color = Some(c);
        self
    }
    #[must_use]
    pub fn highlight(mut self, h: Highlight) -> Self {
        self.highlight = Some(h);
        self
    }
    #[must_use]
    pub fn underline(mut self, u: Underline) -> Self {
        self.underline = Some((u, None));
        self
    }
    #[must_use]
    pub fn underline_color(mut self, u: Underline, c: Color) -> Self {
        self.underline = Some((u, Some(c)));
        self
    }
    #[must_use]
    pub fn vert_align(mut self, v: VertAlign) -> Self {
        self.vert_align = Some(v);
        self
    }
    #[must_use]
    pub fn shading(mut self, s: Shading) -> Self {
        self.shading = Some(s);
        self
    }
    #[must_use]
    pub fn border(mut self, b: Border) -> Self {
        self.border = Some(b);
        self
    }
    #[must_use]
    pub fn spacing_pt(mut self, pt: f32) -> Self {
        self.spacing_pt = Some(pt);
        self
    }
    #[must_use]
    pub fn lang(mut self, l: Lang) -> Self {
        self.lang = Some(l);
        self
    }

    pub(super) fn is_empty(&self) -> bool {
        *self == RunFormat::default()
    }

    pub(super) fn check(&self) -> Result<()> {
        for (n, v) in [("size", self.size), ("size", self.size_cs)] {
            if let Some(s) = v {
                if !(s.is_finite() && (0.5..=1638.0).contains(&s)) {
                    return Err(invalid(format!(
                        "A {n} of {s} points is outside 0.5 to 1638"
                    )));
                }
            }
        }
        if let Some(p) = self.scale_pct {
            if !(1..=600).contains(&p) {
                return Err(invalid("The horizontal scale is 1 to 600 percent"));
            }
        }
        for v in [self.spacing_pt, self.kern_pt, self.position_pt]
            .into_iter()
            .flatten()
        {
            if !v.is_finite() || v.abs() > 1584.0 {
                return Err(invalid(
                    "Character spacing, kerning or position is out of range",
                ));
            }
        }
        if let Some(b) = &self.border {
            b.check()?;
        }
        if let Some(l) = &self.lang {
            l.check()?;
        }
        if let Some(s) = &self.style {
            check_id(s)?;
        }
        Ok(())
    }

    /// `<w:rPr>` content in schema order, without the wrapper.
    pub(super) fn write_props(&self, o: &mut Vec<u8>) {
        if let Some(s) = &self.style {
            str_el(o, "rStyle", s);
        }
        self.fonts.write(o);
        bool_el(o, "b", self.bold);
        bool_el(o, "bCs", self.bold_cs);
        bool_el(o, "i", self.italic);
        bool_el(o, "iCs", self.italic_cs);
        bool_el(o, "caps", self.caps);
        bool_el(o, "smallCaps", self.small_caps);
        bool_el(o, "strike", self.strike);
        bool_el(o, "dstrike", self.double_strike);
        bool_el(o, "outline", self.outline);
        bool_el(o, "shadow", self.shadow);
        bool_el(o, "emboss", self.emboss);
        bool_el(o, "imprint", self.imprint);
        bool_el(o, "noProof", self.no_proof);
        bool_el(o, "vanish", self.hidden);
        if let Some(c) = self.color {
            o.extend_from_slice(b"<w:color w:val=\"");
            c.write(o);
            o.extend_from_slice(b"\"/>");
        }
        if let Some(s) = self.spacing_pt {
            val_el(o, "spacing", (f64::from(s) * 20.0).round() as i64);
        }
        if let Some(s) = self.scale_pct {
            val_el(o, "w", i64::from(s));
        }
        if let Some(s) = self.kern_pt {
            val_el(o, "kern", (f64::from(s) * 2.0).round() as i64);
        }
        if let Some(s) = self.position_pt {
            val_el(o, "position", (f64::from(s) * 2.0).round() as i64);
        }
        if let Some(s) = self.size {
            val_el(o, "sz", (f64::from(s) * 2.0).round() as i64);
        }
        if let Some(s) = self.size_cs {
            val_el(o, "szCs", (f64::from(s) * 2.0).round() as i64);
        }
        if let Some(h) = self.highlight {
            str_el(o, "highlight", h.xml());
        }
        if let Some((u, c)) = self.underline {
            o.extend_from_slice(b"<w:u w:val=\"");
            o.extend_from_slice(u.xml().as_bytes());
            if let Some(c) = c {
                o.extend_from_slice(b"\" w:color=\"");
                c.write(o);
            }
            o.extend_from_slice(b"\"/>");
        }
        if let Some(b) = &self.border {
            b.write(o, "bdr");
        }
        if let Some(s) = &self.shading {
            s.write(o);
        }
        if let Some(v) = self.vert_align {
            str_el(o, "vertAlign", v.xml());
        }
        bool_el(o, "rtl", self.rtl);
        bool_el(o, "cs", self.cs);
        if let Some(l) = &self.lang {
            l.write(o);
        }
    }

    /// `<w:rPr>…</w:rPr>`, or nothing when there is nothing to say.
    pub(super) fn write_rpr(&self, o: &mut Vec<u8>) {
        if self.is_empty() {
            return;
        }
        o.extend_from_slice(b"<w:rPr>");
        self.write_props(o);
        o.extend_from_slice(b"</w:rPr>");
    }
}

/// Style ids are XML names: letters, digits, `-`, `_`, and may not be empty.
pub(super) fn check_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 100
        || id
            .chars()
            .any(|c| c.is_control() || c == '"' || c == '<' || c == '&')
    {
        return Err(invalid(format!("\"{id}\" is not a usable style id")));
    }
    Ok(())
}

/// How the distance between lines is measured.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineSpacing {
    /// A multiple of the single line: 1.0 single, 1.5, 2.0 double.
    Multiple(f32),
    /// Exactly this tall; text taller than that is cut off.
    Exactly(Length),
    /// At least this tall.
    AtLeast(Length),
}

/// A tab stop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabStop {
    pub position: Length,
    pub kind: TabKind,
    pub leader: TabLeader,
}

impl TabStop {
    pub fn new(position: Length, kind: TabKind) -> TabStop {
        TabStop {
            position,
            kind,
            leader: TabLeader::None,
        }
    }
    #[must_use]
    pub fn leader(mut self, l: TabLeader) -> TabStop {
        self.leader = l;
        self
    }
}

/// Paragraph borders.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct ParaBorders {
    pub top: Option<Border>,
    pub left: Option<Border>,
    pub bottom: Option<Border>,
    pub right: Option<Border>,
    /// Between paragraphs that share the same borders.
    pub between: Option<Border>,
    pub bar: Option<Border>,
}

impl ParaBorders {
    /// The same border on all four sides.
    pub fn boxed(b: Border) -> ParaBorders {
        ParaBorders {
            top: Some(b),
            left: Some(b),
            bottom: Some(b),
            right: Some(b),
            between: None,
            bar: None,
        }
    }
}

/// A list a paragraph belongs to: the instance from [`DocxWriter::list_instance`](super::DocxWriter) and the
/// level (0 to 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Numbering {
    pub num_id: u32,
    pub level: u8,
}

/// Paragraph formatting. Every `None` is left to the style.
#[derive(Clone, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct ParaFormat {
    /// A paragraph style, by id (`Heading1`, `Title`, ...).
    pub style: Option<String>,
    pub keep_next: Option<bool>,
    pub keep_lines: Option<bool>,
    pub page_break_before: Option<bool>,
    pub widow_control: Option<bool>,
    pub numbering: Option<Numbering>,
    pub suppress_line_numbers: Option<bool>,
    pub borders: Option<ParaBorders>,
    pub shading: Option<Shading>,
    pub tabs: Vec<TabStop>,
    /// Right-to-left paragraph (Arabic, Hebrew): the leading edge is on the right.
    pub bidi: Option<bool>,
    pub space_before: Option<Length>,
    pub space_after: Option<Length>,
    /// Space before and after in hundredths of a line (overrides the lengths).
    pub space_before_lines: Option<u32>,
    pub space_after_lines: Option<u32>,
    pub auto_space_before: Option<bool>,
    pub auto_space_after: Option<bool>,
    pub line: Option<LineSpacing>,
    /// Indent from the leading edge (the left; in a right-to-left paragraph, the right).
    pub indent_start: Option<Length>,
    /// Indent from the trailing edge.
    pub indent_end: Option<Length>,
    /// Extra indent of the first line.
    pub first_line: Option<Length>,
    /// How far the lines after the first stick out left of the first (a hanging indent).
    pub hanging: Option<Length>,
    pub contextual_spacing: Option<bool>,
    pub mirror_indents: Option<bool>,
    pub align: Option<Align>,
    pub text_direction: Option<TextDirection>,
    /// Outline level 0 to 8 (heading levels 1 to 9); 9 is body text.
    pub outline_level: Option<u8>,
    /// Formatting of the paragraph mark (and the number of a list item).
    pub mark: Option<RunFormat>,
}

macro_rules! para_flags {
    ($($name:ident),+ $(,)?) => {
        $(
            #[must_use]
            pub fn $name(mut self, on: bool) -> Self {
                self.$name = Some(on);
                self
            }
        )+
    };
}

impl ParaFormat {
    pub fn new() -> ParaFormat {
        ParaFormat::default()
    }
    para_flags!(
        keep_next,
        keep_lines,
        page_break_before,
        widow_control,
        suppress_line_numbers,
        bidi,
        contextual_spacing,
        mirror_indents,
    );
    #[must_use]
    pub fn style(mut self, id: &str) -> Self {
        self.style = Some(id.into());
        self
    }
    /// Right to left.
    #[must_use]
    pub fn rtl(self) -> Self {
        self.bidi(true)
    }
    #[must_use]
    pub fn align(mut self, a: Align) -> Self {
        self.align = Some(a);
        self
    }
    #[must_use]
    pub fn space_before(mut self, l: Length) -> Self {
        self.space_before = Some(l);
        self
    }
    #[must_use]
    pub fn space_after(mut self, l: Length) -> Self {
        self.space_after = Some(l);
        self
    }
    #[must_use]
    pub fn line(mut self, l: LineSpacing) -> Self {
        self.line = Some(l);
        self
    }
    #[must_use]
    pub fn indent_start(mut self, l: Length) -> Self {
        self.indent_start = Some(l);
        self
    }
    #[must_use]
    pub fn indent_end(mut self, l: Length) -> Self {
        self.indent_end = Some(l);
        self
    }
    #[must_use]
    pub fn first_line(mut self, l: Length) -> Self {
        self.first_line = Some(l);
        self
    }
    #[must_use]
    pub fn hanging(mut self, l: Length) -> Self {
        self.hanging = Some(l);
        self
    }
    #[must_use]
    pub fn outline_level(mut self, l: u8) -> Self {
        self.outline_level = Some(l);
        self
    }
    #[must_use]
    /// Put the paragraph in a list: `list` comes from [`list_instance`](super::DocxWriter::list_instance), `level`
    /// is 0 to 8.
    pub fn numbering(mut self, list: super::ListInstance, level: u8) -> Self {
        self.numbering = Some(Numbering {
            num_id: list.num_id(),
            level,
        });
        self
    }
    /// Take the paragraph out of the list its style puts it in (a heading that stays unnumbered).
    #[must_use]
    pub fn no_numbering(mut self) -> Self {
        self.numbering = Some(Numbering {
            num_id: 0,
            level: 0,
        });
        self
    }
    #[must_use]
    pub fn tab(mut self, t: TabStop) -> Self {
        self.tabs.push(t);
        self
    }
    #[must_use]
    pub fn borders(mut self, b: ParaBorders) -> Self {
        self.borders = Some(b);
        self
    }
    #[must_use]
    pub fn shading(mut self, s: Shading) -> Self {
        self.shading = Some(s);
        self
    }
    #[must_use]
    pub fn mark(mut self, m: RunFormat) -> Self {
        self.mark = Some(m);
        self
    }

    pub(super) fn is_empty(&self) -> bool {
        *self == ParaFormat::default()
    }

    pub(super) fn check(&self) -> Result<()> {
        if let Some(s) = &self.style {
            check_id(s)?;
        }
        if let Some(n) = self.numbering {
            if n.level > 8 {
                return Err(invalid("A list has levels 0 to 8"));
            }
        }
        if let Some(l) = self.outline_level {
            if l > 9 {
                return Err(invalid("The outline level is 0 to 8, or 9 for body text"));
            }
        }
        if let Some(LineSpacing::Multiple(m)) = self.line {
            if !(m.is_finite() && (0.0..=132.0).contains(&m)) {
                return Err(invalid("Line spacing is 0 to 132 lines"));
            }
        }
        if let Some(b) = &self.borders {
            for x in [b.top, b.left, b.bottom, b.right, b.between, b.bar]
                .into_iter()
                .flatten()
            {
                x.check()?;
            }
        }
        if self.tabs.len() > 64 {
            return Err(invalid("A paragraph has at most 64 tab stops"));
        }
        if self.hanging.is_some() && self.first_line.is_some() {
            return Err(invalid(
                "A paragraph has a first-line indent or a hanging indent, not both",
            ));
        }
        if let Some(m) = &self.mark {
            m.check()?;
        }
        for l in [
            self.indent_start,
            self.indent_end,
            self.first_line,
            self.hanging,
            self.space_before,
            self.space_after,
        ]
        .into_iter()
        .flatten()
        {
            if l.0.unsigned_abs() > 31_680 {
                return Err(invalid("An indent or spacing is out of range (22 inches)"));
            }
        }
        // Word reads these as unsigned: a negative value makes it refuse the file (a negative left or
        // right indent is fine: text may stick out into the margin).
        for (l, what) in [
            (self.first_line, "first-line indent"),
            (self.hanging, "hanging indent"),
            (self.space_before, "space before"),
            (self.space_after, "space after"),
        ] {
            if l.is_some_and(|l| l.0 < 0) {
                return Err(invalid(format!("A {what} cannot be negative")));
            }
        }
        Ok(())
    }

    /// `<w:pPr>` content up to and including `rPr`, in schema order. The caller adds `sectPr` after.
    pub(super) fn write_props(&self, o: &mut Vec<u8>) {
        if let Some(s) = &self.style {
            str_el(o, "pStyle", s);
        }
        bool_el(o, "keepNext", self.keep_next);
        bool_el(o, "keepLines", self.keep_lines);
        bool_el(o, "pageBreakBefore", self.page_break_before);
        bool_el(o, "widowControl", self.widow_control);
        if let Some(n) = self.numbering {
            o.extend_from_slice(b"<w:numPr><w:ilvl w:val=\"");
            num_i(o, i64::from(n.level));
            o.extend_from_slice(b"\"/><w:numId w:val=\"");
            num_i(o, i64::from(n.num_id));
            o.extend_from_slice(b"\"/></w:numPr>");
        }
        bool_el(o, "suppressLineNumbers", self.suppress_line_numbers);
        if let Some(b) = &self.borders {
            o.extend_from_slice(b"<w:pBdr>");
            for (tag, x) in [
                ("top", b.top),
                ("left", b.left),
                ("bottom", b.bottom),
                ("right", b.right),
                ("between", b.between),
                ("bar", b.bar),
            ] {
                if let Some(x) = x {
                    x.write(o, tag);
                }
            }
            o.extend_from_slice(b"</w:pBdr>");
        }
        if let Some(s) = &self.shading {
            s.write(o);
        }
        if !self.tabs.is_empty() {
            o.extend_from_slice(b"<w:tabs>");
            for t in &self.tabs {
                o.extend_from_slice(b"<w:tab w:val=\"");
                o.extend_from_slice(t.kind.xml().as_bytes());
                if t.leader != TabLeader::None {
                    o.extend_from_slice(b"\" w:leader=\"");
                    o.extend_from_slice(t.leader.xml().as_bytes());
                }
                o.extend_from_slice(b"\" w:pos=\"");
                num_i(o, i64::from(t.position.0));
                o.extend_from_slice(b"\"/>");
            }
            o.extend_from_slice(b"</w:tabs>");
        }
        bool_el(o, "bidi", self.bidi);
        let sp = self.space_before.is_some()
            || self.space_after.is_some()
            || self.space_before_lines.is_some()
            || self.space_after_lines.is_some()
            || self.auto_space_before.is_some()
            || self.auto_space_after.is_some()
            || self.line.is_some();
        if sp {
            o.extend_from_slice(b"<w:spacing");
            if let Some(v) = self.space_before {
                o.extend_from_slice(b" w:before=\"");
                num_i(o, i64::from(v.0));
                o.push(b'"');
            }
            if let Some(v) = self.space_before_lines {
                o.extend_from_slice(b" w:beforeLines=\"");
                num_i(o, i64::from(v));
                o.push(b'"');
            }
            if let Some(v) = self.auto_space_before {
                o.extend_from_slice(if v {
                    b" w:beforeAutospacing=\"1\""
                } else {
                    b" w:beforeAutospacing=\"0\""
                });
            }
            if let Some(v) = self.space_after {
                o.extend_from_slice(b" w:after=\"");
                num_i(o, i64::from(v.0));
                o.push(b'"');
            }
            if let Some(v) = self.space_after_lines {
                o.extend_from_slice(b" w:afterLines=\"");
                num_i(o, i64::from(v));
                o.push(b'"');
            }
            if let Some(v) = self.auto_space_after {
                o.extend_from_slice(if v {
                    b" w:afterAutospacing=\"1\""
                } else {
                    b" w:afterAutospacing=\"0\""
                });
            }
            match self.line {
                Some(LineSpacing::Multiple(m)) => {
                    o.extend_from_slice(b" w:line=\"");
                    num_i(o, (f64::from(m) * 240.0).round() as i64);
                    o.extend_from_slice(b"\" w:lineRule=\"auto\"");
                }
                Some(LineSpacing::Exactly(l)) => {
                    o.extend_from_slice(b" w:line=\"");
                    num_i(o, i64::from(l.0));
                    o.extend_from_slice(b"\" w:lineRule=\"exact\"");
                }
                Some(LineSpacing::AtLeast(l)) => {
                    o.extend_from_slice(b" w:line=\"");
                    num_i(o, i64::from(l.0));
                    o.extend_from_slice(b"\" w:lineRule=\"atLeast\"");
                }
                None => {}
            }
            o.extend_from_slice(b"/>");
        }
        if self.indent_start.is_some()
            || self.indent_end.is_some()
            || self.first_line.is_some()
            || self.hanging.is_some()
        {
            o.extend_from_slice(b"<w:ind");
            if let Some(v) = self.indent_start {
                o.extend_from_slice(b" w:left=\"");
                num_i(o, i64::from(v.0));
                o.push(b'"');
            }
            if let Some(v) = self.indent_end {
                o.extend_from_slice(b" w:right=\"");
                num_i(o, i64::from(v.0));
                o.push(b'"');
            }
            if let Some(v) = self.first_line {
                o.extend_from_slice(b" w:firstLine=\"");
                num_i(o, i64::from(v.0));
                o.push(b'"');
            }
            if let Some(v) = self.hanging {
                o.extend_from_slice(b" w:hanging=\"");
                num_i(o, i64::from(v.0));
                o.push(b'"');
            }
            o.extend_from_slice(b"/>");
        }
        bool_el(o, "contextualSpacing", self.contextual_spacing);
        bool_el(o, "mirrorIndents", self.mirror_indents);
        if let Some(a) = self.align {
            str_el(o, "jc", a.xml());
        }
        if let Some(t) = self.text_direction {
            str_el(o, "textDirection", t.xml());
        }
        if let Some(l) = self.outline_level {
            val_el(o, "outlineLvl", i64::from(l));
        }
        if let Some(m) = &self.mark {
            m.write_rpr(o);
        }
    }
}

/// Write `s` as the value of attribute `name` (including the leading space).
pub(super) fn attr_str(o: &mut Vec<u8>, name: &str, s: &str) {
    o.push(b' ');
    o.extend_from_slice(name.as_bytes());
    o.extend_from_slice(b"=\"");
    attr(o, s);
    o.push(b'"');
}
