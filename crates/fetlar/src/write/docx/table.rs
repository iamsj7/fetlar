//! Table formatting.

use super::format::{check_id, RunFormat};
use super::types::{bool_el, str_el, Align, Border, Length, Shading, TextDirection, VAlign};
use super::xml::num_i;
use crate::error::{invalid, Result};

/// A table or cell width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Width {
    /// Whatever the content needs.
    Auto,
    /// A fixed width.
    Fixed(Length),
    /// A share of the available width, in percent (0 to 100).
    Percent(f32),
}

impl Width {
    pub(super) fn write(self, o: &mut Vec<u8>, tag: &str) {
        o.extend_from_slice(b"<w:");
        o.extend_from_slice(tag.as_bytes());
        match self {
            Width::Auto => o.extend_from_slice(b" w:w=\"0\" w:type=\"auto\"/>"),
            Width::Fixed(l) => {
                o.extend_from_slice(b" w:w=\"");
                num_i(o, i64::from(l.0));
                o.extend_from_slice(b"\" w:type=\"dxa\"/>");
            }
            Width::Percent(p) => {
                o.extend_from_slice(b" w:w=\"");
                // Fiftieths of a percent.
                num_i(o, (f64::from(p) * 50.0).round() as i64);
                o.extend_from_slice(b"\" w:type=\"pct\"/>");
            }
        }
    }
}

/// Space between a cell's border and its text, per side.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct Margins {
    pub top: Option<Length>,
    pub start: Option<Length>,
    pub bottom: Option<Length>,
    pub end: Option<Length>,
}

impl Margins {
    pub fn all(l: Length) -> Margins {
        Margins {
            top: Some(l),
            start: Some(l),
            bottom: Some(l),
            end: Some(l),
        }
    }
    pub fn new(top: Length, start: Length, bottom: Length, end: Length) -> Margins {
        Margins {
            top: Some(top),
            start: Some(start),
            bottom: Some(bottom),
            end: Some(end),
        }
    }
    pub(super) fn write(&self, o: &mut Vec<u8>, tag: &str) {
        o.extend_from_slice(b"<w:");
        o.extend_from_slice(tag.as_bytes());
        o.push(b'>');
        for (t, v) in [
            ("top", self.top),
            ("left", self.start),
            ("bottom", self.bottom),
            ("right", self.end),
        ] {
            if let Some(v) = v {
                o.extend_from_slice(b"<w:");
                o.extend_from_slice(t.as_bytes());
                o.extend_from_slice(b" w:w=\"");
                num_i(o, i64::from(v.0));
                o.extend_from_slice(b"\" w:type=\"dxa\"/>");
            }
        }
        o.extend_from_slice(b"</w:");
        o.extend_from_slice(tag.as_bytes());
        o.push(b'>');
    }
}

/// Borders of a table: the outer sides and the lines between rows and columns.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct TableBorders {
    pub top: Option<Border>,
    /// The leading side (the left; the right in a right-to-left table).
    pub start: Option<Border>,
    pub bottom: Option<Border>,
    pub end: Option<Border>,
    pub inside_h: Option<Border>,
    pub inside_v: Option<Border>,
}

impl TableBorders {
    /// The same border everywhere: a grid.
    pub fn grid(b: Border) -> TableBorders {
        TableBorders {
            top: Some(b),
            start: Some(b),
            bottom: Some(b),
            end: Some(b),
            inside_h: Some(b),
            inside_v: Some(b),
        }
    }
    pub(super) fn check(&self) -> Result<()> {
        for b in [
            self.top,
            self.start,
            self.bottom,
            self.end,
            self.inside_h,
            self.inside_v,
        ]
        .into_iter()
        .flatten()
        {
            b.check()?;
        }
        Ok(())
    }
    pub(super) fn write(&self, o: &mut Vec<u8>, tag: &str) {
        o.extend_from_slice(b"<w:");
        o.extend_from_slice(tag.as_bytes());
        o.push(b'>');
        for (t, v) in [
            ("top", self.top),
            ("left", self.start),
            ("bottom", self.bottom),
            ("right", self.end),
            ("insideH", self.inside_h),
            ("insideV", self.inside_v),
        ] {
            if let Some(b) = v {
                b.write(o, t);
            }
        }
        o.extend_from_slice(b"</w:");
        o.extend_from_slice(tag.as_bytes());
        o.push(b'>');
    }
}

/// Which parts of a table style apply (the "Table Style Options" in Word).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableLook {
    pub first_row: bool,
    pub last_row: bool,
    pub first_column: bool,
    pub last_column: bool,
    pub banded_rows: bool,
    pub banded_columns: bool,
}

impl Default for TableLook {
    fn default() -> Self {
        TableLook {
            first_row: true,
            last_row: false,
            first_column: true,
            last_column: false,
            banded_rows: true,
            banded_columns: false,
        }
    }
}

/// A table: its settings. Rows and cells follow through the writer.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct TableFormat {
    /// A table style, by id (`TableGrid`, or your own).
    pub style: Option<String>,
    /// Column widths. They give the grid; with `Width::Auto` and a count only, columns share the width.
    pub columns: Vec<Length>,
    /// How many columns when `columns` is empty (at least 1).
    pub column_count: usize,
    pub width: Width,
    pub align: Option<Align>,
    /// Indent from the leading edge.
    pub indent: Option<Length>,
    pub borders: Option<TableBorders>,
    pub shading: Option<Shading>,
    /// Fixed layout: the column widths hold whatever the text says.
    pub fixed_layout: bool,
    pub cell_margins: Option<Margins>,
    /// Space between cells.
    pub cell_spacing: Option<Length>,
    /// Right to left: the first column is on the right.
    pub rtl: bool,
    pub look: Option<TableLook>,
    pub caption: Option<String>,
    pub description: Option<String>,
}

impl Default for TableFormat {
    fn default() -> Self {
        TableFormat {
            style: None,
            columns: Vec::new(),
            column_count: 1,
            width: Width::Auto,
            align: None,
            indent: None,
            borders: None,
            shading: None,
            fixed_layout: false,
            cell_margins: None,
            cell_spacing: None,
            rtl: false,
            look: None,
            caption: None,
            description: None,
        }
    }
}

impl TableFormat {
    /// A table with equal columns (`n` of them) that fills the page width.
    pub fn with_columns(n: usize) -> TableFormat {
        TableFormat {
            column_count: n,
            width: Width::Percent(100.0),
            ..TableFormat::default()
        }
    }
    /// A table with these column widths.
    pub fn with_widths(w: &[Length]) -> TableFormat {
        TableFormat {
            columns: w.to_vec(),
            column_count: w.len(),
            ..TableFormat::default()
        }
    }
    #[must_use]
    pub fn style(mut self, id: &str) -> Self {
        self.style = Some(id.into());
        self
    }
    #[must_use]
    pub fn width(mut self, w: Width) -> Self {
        self.width = w;
        self
    }
    #[must_use]
    pub fn align(mut self, a: Align) -> Self {
        self.align = Some(a);
        self
    }
    #[must_use]
    pub fn borders(mut self, b: TableBorders) -> Self {
        self.borders = Some(b);
        self
    }
    #[must_use]
    pub fn rtl(mut self) -> Self {
        self.rtl = true;
        self
    }
    #[must_use]
    pub fn fixed_layout(mut self) -> Self {
        self.fixed_layout = true;
        self
    }
    #[must_use]
    pub fn cell_margins(mut self, m: Margins) -> Self {
        self.cell_margins = Some(m);
        self
    }
    #[must_use]
    pub fn caption(mut self, t: &str) -> Self {
        self.caption = Some(t.into());
        self
    }
    #[must_use]
    pub fn description(mut self, t: &str) -> Self {
        self.description = Some(t.into());
        self
    }
    #[must_use]
    pub fn look(mut self, l: TableLook) -> Self {
        self.look = Some(l);
        self
    }

    pub(super) fn grid_len(&self) -> usize {
        if self.columns.is_empty() {
            self.column_count
        } else {
            self.columns.len()
        }
    }

    pub(super) fn check(&self) -> Result<()> {
        let n = self.grid_len();
        if n == 0 || n > 63 {
            return Err(invalid("A table has 1 to 63 columns"));
        }
        if let Some(s) = &self.style {
            check_id(s)?;
        }
        for c in &self.columns {
            if c.0 <= 0 || c.0 > 31_680 {
                return Err(invalid("A column width is 1 twip to 22 inches"));
            }
        }
        if let Some(b) = &self.borders {
            b.check()?;
        }
        Ok(())
    }

    pub(super) fn write_open(&self, o: &mut Vec<u8>, text_width: Length) {
        o.extend_from_slice(b"<w:tbl><w:tblPr>");
        if let Some(s) = &self.style {
            str_el(o, "tblStyle", s);
        }
        bool_el(o, "bidiVisual", self.rtl.then_some(true));
        let w = match (self.width, self.columns.is_empty()) {
            (Width::Auto, false) if self.fixed_layout => {
                Width::Fixed(Length(self.columns.iter().map(|c| c.0).sum()))
            }
            (w, _) => w,
        };
        w.write(o, "tblW");
        if let Some(a) = self.align {
            str_el(o, "jc", a.xml());
        }
        if let Some(l) = self.cell_spacing {
            Width::Fixed(l).write(o, "tblCellSpacing");
        }
        if let Some(l) = self.indent {
            Width::Fixed(l).write(o, "tblInd");
        }
        if let Some(b) = &self.borders {
            b.write(o, "tblBorders");
        }
        if let Some(s) = &self.shading {
            s.write(o);
        }
        if self.fixed_layout {
            o.extend_from_slice(b"<w:tblLayout w:type=\"fixed\"/>");
        }
        if let Some(m) = &self.cell_margins {
            m.write(o, "tblCellMar");
        }
        if let Some(l) = self
            .look
            .or(self.style.as_ref().map(|_| TableLook::default()))
        {
            let flags = (u32::from(l.first_row) * 0x20)
                | (u32::from(l.last_row) * 0x40)
                | (u32::from(l.first_column) * 0x80)
                | (u32::from(l.last_column) * 0x100)
                | (u32::from(!l.banded_rows) * 0x200)
                | (u32::from(!l.banded_columns) * 0x400);
            o.extend_from_slice(b"<w:tblLook w:val=\"");
            for shift in [12, 8, 4, 0] {
                o.push(super::xml::hex_digit(flags >> shift));
            }
            o.extend_from_slice(b"\" w:firstRow=\"");
            o.push(b'0' + u8::from(l.first_row));
            o.extend_from_slice(b"\" w:lastRow=\"");
            o.push(b'0' + u8::from(l.last_row));
            o.extend_from_slice(b"\" w:firstColumn=\"");
            o.push(b'0' + u8::from(l.first_column));
            o.extend_from_slice(b"\" w:lastColumn=\"");
            o.push(b'0' + u8::from(l.last_column));
            o.extend_from_slice(b"\" w:noHBand=\"");
            o.push(b'0' + u8::from(!l.banded_rows));
            o.extend_from_slice(b"\" w:noVBand=\"");
            o.push(b'0' + u8::from(!l.banded_columns));
            o.extend_from_slice(b"\"/>");
        }
        if let Some(c) = &self.caption {
            str_el(o, "tblCaption", c);
        }
        if let Some(d) = &self.description {
            str_el(o, "tblDescription", d);
        }
        o.extend_from_slice(b"</w:tblPr><w:tblGrid>");
        let n = self.grid_len();
        for i in 0..n {
            let w = match self.columns.get(i) {
                Some(l) => i64::from(l.0),
                // Nominal: the table is a share of the page width, so Word lays it out itself.
                None => i64::from(text_width.0.max(1) / n.max(1) as i32),
            };
            o.extend_from_slice(b"<w:gridCol w:w=\"");
            num_i(o, w);
            o.extend_from_slice(b"\"/>");
        }
        o.extend_from_slice(b"</w:tblGrid>");
    }
}

/// Row settings.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct RowFormat {
    /// A header row, repeated at the top of each page the table continues on.
    pub header: bool,
    /// Do not split the row across pages.
    pub cant_split: bool,
    pub height: Option<Length>,
    /// The height is exact (not a minimum).
    pub height_exact: bool,
    pub hidden: bool,
}

impl RowFormat {
    pub fn new() -> RowFormat {
        RowFormat::default()
    }
    #[must_use]
    pub fn header(mut self) -> Self {
        self.header = true;
        self
    }
    #[must_use]
    pub fn cant_split(mut self) -> Self {
        self.cant_split = true;
        self
    }
    #[must_use]
    pub fn height(mut self, l: Length) -> Self {
        self.height = Some(l);
        self
    }
    #[must_use]
    pub fn height_exact(mut self, l: Length) -> Self {
        self.height = Some(l);
        self.height_exact = true;
        self
    }
    pub(super) fn write(&self, o: &mut Vec<u8>) {
        if !(self.header || self.cant_split || self.height.is_some() || self.hidden) {
            return;
        }
        o.extend_from_slice(b"<w:trPr>");
        bool_el(o, "cantSplit", self.cant_split.then_some(true));
        if let Some(h) = self.height {
            o.extend_from_slice(b"<w:trHeight w:val=\"");
            num_i(o, i64::from(h.0));
            o.extend_from_slice(if self.height_exact {
                b"\" w:hRule=\"exact\"/>"
            } else {
                b"\" w:hRule=\"atLeast\"/>"
            });
        }
        bool_el(o, "tblHeader", self.header.then_some(true));
        bool_el(o, "hidden", self.hidden.then_some(true));
        o.extend_from_slice(b"</w:trPr>");
    }
}

/// How a cell joins the cell above it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VMerge {
    #[default]
    None,
    /// The first cell of a merged column of cells.
    Restart,
    /// A cell merged into the one above (its content is hidden).
    Continue,
}

/// Cell settings.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct CellFormat {
    /// Columns this cell spans (1 for no merge).
    pub span: u16,
    pub v_merge: VMerge,
    /// Overrides the width taken from the grid.
    pub width: Option<Width>,
    pub borders: Option<TableBorders>,
    pub shading: Option<Shading>,
    pub margins: Option<Margins>,
    pub v_align: Option<VAlign>,
    pub text_direction: Option<TextDirection>,
    pub no_wrap: bool,
    pub fit_text: bool,
}

impl Default for CellFormat {
    fn default() -> Self {
        CellFormat {
            span: 1,
            v_merge: VMerge::None,
            width: None,
            borders: None,
            shading: None,
            margins: None,
            v_align: None,
            text_direction: None,
            no_wrap: false,
            fit_text: false,
        }
    }
}

impl CellFormat {
    pub fn new() -> CellFormat {
        CellFormat::default()
    }
    #[must_use]
    pub fn span(mut self, n: u16) -> Self {
        self.span = n;
        self
    }
    #[must_use]
    pub fn v_merge(mut self, v: VMerge) -> Self {
        self.v_merge = v;
        self
    }
    #[must_use]
    pub fn shading(mut self, s: Shading) -> Self {
        self.shading = Some(s);
        self
    }
    #[must_use]
    pub fn v_align(mut self, v: VAlign) -> Self {
        self.v_align = Some(v);
        self
    }
    #[must_use]
    pub fn borders(mut self, b: TableBorders) -> Self {
        self.borders = Some(b);
        self
    }
    #[must_use]
    pub fn margins(mut self, m: Margins) -> Self {
        self.margins = Some(m);
        self
    }
    #[must_use]
    pub fn width(mut self, w: Width) -> Self {
        self.width = Some(w);
        self
    }
    #[must_use]
    pub fn text_direction(mut self, d: TextDirection) -> Self {
        self.text_direction = Some(d);
        self
    }
    pub(super) fn check(&self) -> Result<()> {
        if self.span == 0 || self.span > 63 {
            return Err(invalid("A cell spans 1 to 63 columns"));
        }
        if let Some(b) = &self.borders {
            b.check()?;
        }
        Ok(())
    }
    /// `<w:tcPr>`; `grid_width` is the width from the grid, used unless the cell has its own.
    pub(super) fn write(&self, o: &mut Vec<u8>, grid_width: Option<Length>) {
        o.extend_from_slice(b"<w:tcPr>");
        match (self.width, grid_width) {
            (Some(w), _) => w.write(o, "tcW"),
            (None, Some(l)) => Width::Fixed(l).write(o, "tcW"),
            (None, None) => Width::Auto.write(o, "tcW"),
        }
        if self.span > 1 {
            o.extend_from_slice(b"<w:gridSpan w:val=\"");
            num_i(o, i64::from(self.span));
            o.extend_from_slice(b"\"/>");
        }
        match self.v_merge {
            VMerge::None => {}
            VMerge::Restart => o.extend_from_slice(b"<w:vMerge w:val=\"restart\"/>"),
            VMerge::Continue => o.extend_from_slice(b"<w:vMerge/>"),
        }
        if let Some(b) = &self.borders {
            b.write_cell(o);
        }
        if let Some(s) = &self.shading {
            s.write(o);
        }
        bool_el(o, "noWrap", self.no_wrap.then_some(true));
        if let Some(m) = &self.margins {
            m.write(o, "tcMar");
        }
        if let Some(t) = self.text_direction {
            str_el(o, "textDirection", t.xml());
        }
        bool_el(o, "tcFitText", self.fit_text.then_some(true));
        if let Some(v) = self.v_align {
            str_el(o, "vAlign", v.xml());
        }
        o.extend_from_slice(b"</w:tcPr>");
    }
}

impl TableBorders {
    /// Cell borders: top, left, bottom, right (inside lines do not exist for a cell).
    fn write_cell(&self, o: &mut Vec<u8>) {
        o.extend_from_slice(b"<w:tcBorders>");
        for (t, v) in [
            ("top", self.top),
            ("left", self.start),
            ("bottom", self.bottom),
            ("right", self.end),
        ] {
            if let Some(b) = v {
                b.write(o, t);
            }
        }
        o.extend_from_slice(b"</w:tcBorders>");
    }
}

/// Which cells of a table a conditional style part applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TableCondition {
    WholeTable,
    FirstRow,
    LastRow,
    FirstColumn,
    LastColumn,
    BandedRows,
    EvenBandedRows,
    BandedColumns,
    EvenBandedColumns,
}

impl TableCondition {
    pub(super) fn xml(self) -> &'static str {
        match self {
            TableCondition::WholeTable => "wholeTable",
            TableCondition::FirstRow => "firstRow",
            TableCondition::LastRow => "lastRow",
            TableCondition::FirstColumn => "firstCol",
            TableCondition::LastColumn => "lastCol",
            TableCondition::BandedRows => "band1Horz",
            TableCondition::EvenBandedRows => "band2Horz",
            TableCondition::BandedColumns => "band1Vert",
            TableCondition::EvenBandedColumns => "band2Vert",
        }
    }
}

/// Formatting a table style applies to some cells.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct TableConditionFormat {
    pub which: TableCondition,
    pub run: RunFormat,
    pub shading: Option<Shading>,
    pub borders: Option<TableBorders>,
}

impl TableConditionFormat {
    pub fn new(which: TableCondition) -> Self {
        TableConditionFormat {
            which,
            run: RunFormat::default(),
            shading: None,
            borders: None,
        }
    }
    #[must_use]
    pub fn run(mut self, r: RunFormat) -> Self {
        self.run = r;
        self
    }
    #[must_use]
    pub fn shading(mut self, s: Shading) -> Self {
        self.shading = Some(s);
        self
    }
    #[must_use]
    pub fn borders(mut self, b: TableBorders) -> Self {
        self.borders = Some(b);
        self
    }
    pub(super) fn write(&self, o: &mut Vec<u8>) {
        o.extend_from_slice(b"<w:tblStylePr w:type=\"");
        o.extend_from_slice(self.which.xml().as_bytes());
        o.extend_from_slice(b"\">");
        self.run.write_rpr(o);
        if self.shading.is_some() || self.borders.is_some() {
            o.extend_from_slice(b"<w:tcPr>");
            if let Some(b) = &self.borders {
                b.write_cell(o);
            }
            if let Some(s) = &self.shading {
                s.write(o);
            }
            o.extend_from_slice(b"</w:tcPr>");
        }
        o.extend_from_slice(b"</w:tblStylePr>");
    }
}
