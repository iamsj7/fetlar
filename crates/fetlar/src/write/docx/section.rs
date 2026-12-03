//! Sections: page setup, columns, numbering, headers and footers.

use super::types::Length;
use super::types::{str_el, Border, NumberFormat, TextDirection, VAlign};
use super::xml::num_i;
use crate::error::{invalid, Result};

/// Paper sizes, in portrait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PaperSize {
    A3,
    A4,
    A5,
    B5,
    Letter,
    Legal,
    Executive,
    Tabloid,
}

impl PaperSize {
    /// Width and height in portrait.
    pub fn size(self) -> (Length, Length) {
        let (w, h) = match self {
            PaperSize::A3 => (16838, 23811),
            PaperSize::A4 => (11906, 16838),
            PaperSize::A5 => (8392, 11906),
            PaperSize::B5 => (10318, 14570),
            PaperSize::Letter => (12240, 15840),
            PaperSize::Legal => (12240, 20160),
            PaperSize::Executive => (10440, 15120),
            PaperSize::Tabloid => (15840, 24480),
        };
        (Length(w), Length(h))
    }
    /// Word's code for the printer paper source (`w:code`).
    fn code(self) -> u32 {
        match self {
            PaperSize::A3 => 8,
            PaperSize::A4 => 9,
            PaperSize::A5 => 11,
            PaperSize::B5 => 13,
            PaperSize::Letter => 1,
            PaperSize::Legal => 5,
            PaperSize::Executive => 7,
            PaperSize::Tabloid => 3,
        }
    }
    pub fn from_name(s: &str) -> Option<PaperSize> {
        Some(match s.to_ascii_lowercase().as_str() {
            "a3" => PaperSize::A3,
            "a4" => PaperSize::A4,
            "a5" => PaperSize::A5,
            "b5" => PaperSize::B5,
            "letter" => PaperSize::Letter,
            "legal" => PaperSize::Legal,
            "executive" => PaperSize::Executive,
            "tabloid" => PaperSize::Tabloid,
            _ => return None,
        })
    }
}

/// How a section starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum SectionStart {
    #[default]
    NextPage,
    /// On the same page.
    Continuous,
    /// A new column.
    NextColumn,
    /// The next even-numbered page.
    EvenPage,
    /// The next odd-numbered page.
    OddPage,
}

/// Page margins. `header` and `footer` are the distances from the page edge to the header and footer.
/// `gutter` is extra binding space (on the left; on the right with [`SectionProps::rtl_gutter`]).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct PageMargins {
    pub top: Length,
    pub bottom: Length,
    pub left: Length,
    pub right: Length,
    pub header: Length,
    pub footer: Length,
    pub gutter: Length,
}

impl PageMargins {
    /// The same margin on all four sides; header and footer at 0.5 inch.
    pub fn all(l: Length) -> PageMargins {
        PageMargins {
            top: l,
            bottom: l,
            left: l,
            right: l,
            header: Length(720),
            footer: Length(720),
            gutter: Length(0),
        }
    }
}

impl Default for PageMargins {
    fn default() -> Self {
        PageMargins::all(Length(1440))
    }
}

/// Text columns.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Columns {
    pub count: u16,
    /// Space between equal columns.
    pub space: Length,
    pub separator: bool,
    /// Unequal columns: (width, space after). Overrides `count`.
    pub widths: Vec<(Length, Length)>,
}

impl Columns {
    pub fn equal(count: u16) -> Columns {
        Columns {
            count,
            space: Length(720),
            separator: false,
            widths: Vec::new(),
        }
    }
    #[must_use]
    pub fn separator(mut self) -> Self {
        self.separator = true;
        self
    }
    #[must_use]
    pub fn space(mut self, l: Length) -> Self {
        self.space = l;
        self
    }
}

/// Line numbers in the margin.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct LineNumbers {
    /// Show every n-th line.
    pub count_by: u16,
    pub start: u32,
    /// Distance from the text.
    pub distance: Option<Length>,
    /// Restart on each page, each section or never.
    pub restart: LineNumberRestart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineNumberRestart {
    EachPage,
    EachSection,
    Continuous,
}

impl Default for LineNumbers {
    fn default() -> Self {
        LineNumbers {
            count_by: 1,
            start: 1,
            distance: None,
            restart: LineNumberRestart::EachPage,
        }
    }
}

/// Page borders.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct PageBorders {
    pub top: Option<Border>,
    pub left: Option<Border>,
    pub bottom: Option<Border>,
    pub right: Option<Border>,
    /// Measure the border from the page edge (not the text).
    pub from_page_edge: bool,
}

/// A header or footer registered with the writer (see `DocxWriter::define_header`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HeaderFooterId(pub(super) u32);

/// Which headers and footers a section uses. A kind that is `None` is inherited from the section before it
/// (Word's "Link to Previous"); in the first section it means none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct HeaderFooterRefs {
    pub default: Option<HeaderFooterId>,
    /// The first page (needs `title_page`).
    pub first: Option<HeaderFooterId>,
    /// Even pages (turns on odd and even pages for the document).
    pub even: Option<HeaderFooterId>,
}

/// Everything about one section.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct SectionProps {
    pub start: SectionStart,
    pub paper: Option<PaperSize>,
    /// Page size when it is not a paper size: (width, height) as they appear on the page, so a landscape
    /// page has the larger one as width.
    pub page_size: Option<(Length, Length)>,
    pub landscape: bool,
    pub margins: PageMargins,
    pub columns: Option<Columns>,
    /// Right-to-left section (the page layout of an Arabic or Hebrew document).
    pub rtl: bool,
    /// Put the gutter on the right (for right-to-left bound documents).
    pub rtl_gutter: bool,
    /// Number format of the page numbers (`HindiNumbers` for Arabic-Indic digits).
    pub page_number_format: Option<NumberFormat>,
    pub page_number_start: Option<u32>,
    pub line_numbers: Option<LineNumbers>,
    pub page_borders: Option<PageBorders>,
    pub v_align: Option<VAlign>,
    /// A different header and footer on the first page.
    pub title_page: bool,
    pub text_direction: Option<TextDirection>,
    pub headers: HeaderFooterRefs,
    pub footers: HeaderFooterRefs,
}

impl Default for SectionProps {
    fn default() -> Self {
        SectionProps {
            start: SectionStart::NextPage,
            paper: Some(PaperSize::A4),
            page_size: None,
            landscape: false,
            margins: PageMargins::default(),
            columns: None,
            rtl: false,
            rtl_gutter: false,
            page_number_format: None,
            page_number_start: None,
            line_numbers: None,
            page_borders: None,
            v_align: None,
            title_page: false,
            text_direction: None,
            headers: HeaderFooterRefs::default(),
            footers: HeaderFooterRefs::default(),
        }
    }
}

impl SectionProps {
    pub fn new() -> SectionProps {
        SectionProps::default()
    }
    #[must_use]
    pub fn paper(mut self, p: PaperSize) -> Self {
        self.paper = Some(p);
        self.page_size = None;
        self
    }
    #[must_use]
    pub fn landscape(mut self) -> Self {
        self.landscape = true;
        self
    }
    #[must_use]
    pub fn margins(mut self, m: PageMargins) -> Self {
        self.margins = m;
        self
    }
    #[must_use]
    pub fn columns(mut self, c: Columns) -> Self {
        self.columns = Some(c);
        self
    }
    #[must_use]
    pub fn rtl(mut self) -> Self {
        self.rtl = true;
        self
    }
    #[must_use]
    pub fn start(mut self, s: SectionStart) -> Self {
        self.start = s;
        self
    }
    #[must_use]
    pub fn title_page(mut self) -> Self {
        self.title_page = true;
        self
    }
    #[must_use]
    pub fn page_numbers(mut self, f: NumberFormat, start: Option<u32>) -> Self {
        self.page_number_format = Some(f);
        self.page_number_start = start;
        self
    }
    #[must_use]
    pub fn headers(mut self, h: HeaderFooterRefs) -> Self {
        self.headers = h;
        self
    }
    #[must_use]
    pub fn footers(mut self, f: HeaderFooterRefs) -> Self {
        self.footers = f;
        self
    }

    pub(super) fn check(&self) -> Result<()> {
        let (w, h) = self.size();
        if w.0 < 720 || h.0 < 720 || w.0 > 31_680 || h.0 > 31_680 {
            return Err(invalid("A page is 0.5 to 22 inches on each side"));
        }
        let m = &self.margins;
        for l in [
            m.top, m.bottom, m.left, m.right, m.header, m.footer, m.gutter,
        ] {
            if l.0 < 0 || l.0 > 31_680 {
                return Err(invalid("A margin is 0 to 22 inches"));
            }
        }
        if m.left.0 + m.right.0 + m.gutter.0 >= w.0 || m.top.0 + m.bottom.0 >= h.0 {
            return Err(invalid("The margins leave no room for text on the page"));
        }
        if let Some(c) = &self.columns {
            if c.count == 0 || c.count > 45 {
                return Err(invalid("A section has 1 to 45 columns"));
            }
            if !c.widths.is_empty() && c.widths.len() > 45 {
                return Err(invalid("A section has 1 to 45 columns"));
            }
        }
        if let Some(l) = &self.line_numbers {
            if l.count_by == 0 {
                return Err(invalid("Line numbers count by at least 1"));
            }
        }
        if let Some(p) = &self.page_borders {
            for b in [p.top, p.left, p.bottom, p.right].into_iter().flatten() {
                b.check()?;
            }
        }
        if (self.headers.first.is_some() || self.footers.first.is_some()) && !self.title_page {
            return Err(invalid(
                "A first-page header or footer needs title_page (a different first page)",
            ));
        }
        Ok(())
    }

    /// The width text can use: the page less margins and gutter, or the first column.
    pub fn text_width(&self) -> Length {
        let (w, _) = self.size();
        let m = &self.margins;
        let full = (w.0 - m.left.0 - m.right.0 - m.gutter.0).max(0);
        let w = match &self.columns {
            Some(c) if !c.widths.is_empty() => {
                c.widths.first().map_or(full, |(w, _)| w.0.min(full))
            }
            Some(c) if c.count > 1 => {
                let n = i32::from(c.count);
                ((full - c.space.0 * (n - 1)) / n).max(0)
            }
            _ => full,
        };
        Length(w)
    }

    /// Page width and height as laid out (landscape swaps the portrait size).
    pub(super) fn size(&self) -> (Length, Length) {
        let (w, h) = match (self.page_size, self.paper) {
            (Some(s), _) => s,
            (None, Some(p)) => {
                let (w, h) = p.size();
                if self.landscape {
                    (h, w)
                } else {
                    (w, h)
                }
            }
            (None, None) => (Length(11906), Length(16838)),
        };
        if self.page_size.is_some() && self.landscape && w < h {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// `<w:sectPr>` for this section; `rid` gives the relationship id of a header or footer.
    pub(super) fn write(&self, o: &mut Vec<u8>, rid: &dyn Fn(HeaderFooterId, bool) -> String) {
        o.extend_from_slice(b"<w:sectPr>");
        for (is_header, refs) in [(true, &self.headers), (false, &self.footers)] {
            let tag: &[u8] = if is_header {
                b"<w:headerReference w:type=\""
            } else {
                b"<w:footerReference w:type=\""
            };
            for (kind, id) in [
                ("default", refs.default),
                ("first", refs.first),
                // Even pages of a section that gives only a default fall back to it: with odd and even
                // headers on (a document-wide setting), Word would otherwise leave them blank or take the
                // previous section's. Without that setting Word ignores the extra reference.
                ("even", refs.even.or(refs.default)),
            ] {
                if let Some(id) = id {
                    o.extend_from_slice(tag);
                    o.extend_from_slice(kind.as_bytes());
                    o.extend_from_slice(b"\" r:id=\"");
                    o.extend_from_slice(rid(id, is_header).as_bytes());
                    o.extend_from_slice(b"\"/>");
                }
            }
        }
        match self.start {
            SectionStart::NextPage => {}
            SectionStart::Continuous => o.extend_from_slice(b"<w:type w:val=\"continuous\"/>"),
            SectionStart::NextColumn => o.extend_from_slice(b"<w:type w:val=\"nextColumn\"/>"),
            SectionStart::EvenPage => o.extend_from_slice(b"<w:type w:val=\"evenPage\"/>"),
            SectionStart::OddPage => o.extend_from_slice(b"<w:type w:val=\"oddPage\"/>"),
        }
        let (w, h) = self.size();
        o.extend_from_slice(b"<w:pgSz w:w=\"");
        num_i(o, i64::from(w.0));
        o.extend_from_slice(b"\" w:h=\"");
        num_i(o, i64::from(h.0));
        o.push(b'"');
        if w > h {
            o.extend_from_slice(b" w:orient=\"landscape\"");
        }
        if let (Some(p), None) = (self.paper, self.page_size) {
            o.extend_from_slice(b" w:code=\"");
            num_i(o, i64::from(p.code()));
            o.push(b'"');
        }
        o.extend_from_slice(b"/>");
        let m = &self.margins;
        o.extend_from_slice(b"<w:pgMar w:top=\"");
        num_i(o, i64::from(m.top.0));
        o.extend_from_slice(b"\" w:right=\"");
        num_i(o, i64::from(m.right.0));
        o.extend_from_slice(b"\" w:bottom=\"");
        num_i(o, i64::from(m.bottom.0));
        o.extend_from_slice(b"\" w:left=\"");
        num_i(o, i64::from(m.left.0));
        o.extend_from_slice(b"\" w:header=\"");
        num_i(o, i64::from(m.header.0));
        o.extend_from_slice(b"\" w:footer=\"");
        num_i(o, i64::from(m.footer.0));
        o.extend_from_slice(b"\" w:gutter=\"");
        num_i(o, i64::from(m.gutter.0));
        o.extend_from_slice(b"\"/>");
        if let Some(p) = &self.page_borders {
            o.extend_from_slice(if p.from_page_edge {
                b"<w:pgBorders w:offsetFrom=\"page\">"
            } else {
                b"<w:pgBorders w:offsetFrom=\"text\">"
            });
            for (t, b) in [
                ("top", p.top),
                ("left", p.left),
                ("bottom", p.bottom),
                ("right", p.right),
            ] {
                if let Some(b) = b {
                    b.write(o, t);
                }
            }
            o.extend_from_slice(b"</w:pgBorders>");
        }
        if let Some(l) = &self.line_numbers {
            o.extend_from_slice(b"<w:lnNumType w:countBy=\"");
            num_i(o, i64::from(l.count_by));
            o.extend_from_slice(b"\" w:start=\"");
            num_i(o, i64::from(l.start));
            if let Some(d) = l.distance {
                o.extend_from_slice(b"\" w:distance=\"");
                num_i(o, i64::from(d.0));
            }
            o.extend_from_slice(match l.restart {
                LineNumberRestart::EachPage => b"\" w:restart=\"newPage\"/>" as &[u8],
                LineNumberRestart::EachSection => b"\" w:restart=\"newSection\"/>",
                LineNumberRestart::Continuous => b"\" w:restart=\"continuous\"/>",
            });
        }
        if self.page_number_format.is_some() || self.page_number_start.is_some() {
            o.extend_from_slice(b"<w:pgNumType");
            if let Some(f) = self.page_number_format {
                o.extend_from_slice(b" w:fmt=\"");
                o.extend_from_slice(f.xml().as_bytes());
                o.push(b'"');
            }
            if let Some(s) = self.page_number_start {
                o.extend_from_slice(b" w:start=\"");
                num_i(o, i64::from(s));
                o.push(b'"');
            }
            o.extend_from_slice(b"/>");
        }
        if let Some(c) = &self.columns {
            if c.widths.is_empty() {
                o.extend_from_slice(b"<w:cols w:num=\"");
                num_i(o, i64::from(c.count));
                o.extend_from_slice(b"\" w:space=\"");
                num_i(o, i64::from(c.space.0));
                o.push(b'"');
                if c.separator {
                    o.extend_from_slice(b" w:sep=\"1\"");
                }
                o.extend_from_slice(b"/>");
            } else {
                o.extend_from_slice(b"<w:cols w:equalWidth=\"0\" w:num=\"");
                num_i(o, c.widths.len() as i64);
                o.push(b'"');
                if c.separator {
                    o.extend_from_slice(b" w:sep=\"1\"");
                }
                o.push(b'>');
                for (w, s) in &c.widths {
                    o.extend_from_slice(b"<w:col w:w=\"");
                    num_i(o, i64::from(w.0));
                    o.extend_from_slice(b"\" w:space=\"");
                    num_i(o, i64::from(s.0));
                    o.extend_from_slice(b"\"/>");
                }
                o.extend_from_slice(b"</w:cols>");
            }
        }
        if self.columns.is_none() {
            o.extend_from_slice(b"<w:cols w:space=\"720\"/>");
        }
        if let Some(v) = self.v_align {
            str_el(o, "vAlign", v.xml());
        }
        if self.title_page {
            o.extend_from_slice(b"<w:titlePg/>");
        }
        if let Some(t) = self.text_direction {
            str_el(o, "textDirection", t.xml());
        }
        if self.rtl {
            o.extend_from_slice(b"<w:bidi/>");
        }
        if self.rtl_gutter {
            o.extend_from_slice(b"<w:rtlGutter/>");
        }
        o.extend_from_slice(b"<w:docGrid w:linePitch=\"360\"/>");
        o.extend_from_slice(b"</w:sectPr>");
    }
}

impl PageBorders {
    /// The same border on all four sides, measured from the text.
    pub fn boxed(b: Border) -> PageBorders {
        PageBorders {
            top: Some(b),
            left: Some(b),
            bottom: Some(b),
            right: Some(b),
            from_page_edge: false,
        }
    }
}

impl HeaderFooterRefs {
    pub fn new() -> HeaderFooterRefs {
        HeaderFooterRefs::default()
    }
    #[must_use]
    pub fn default_page(mut self, id: HeaderFooterId) -> Self {
        self.default = Some(id);
        self
    }
    #[must_use]
    pub fn first_page(mut self, id: HeaderFooterId) -> Self {
        self.first = Some(id);
        self
    }
    #[must_use]
    pub fn even_pages(mut self, id: HeaderFooterId) -> Self {
        self.even = Some(id);
        self
    }
}
