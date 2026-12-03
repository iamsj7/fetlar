//! Pictures and charts on a sheet: the drawing part (anchors) and the DrawingML chart parts.

use super::range::Range;
use super::style::Color;
use super::xml::{attr, cell_ref_string, num, plain};
use super::{MAX_COLUMNS, MAX_ROWS};
use crate::error::{invalid, Result};
use crate::write::docx::{Image, ImageFormat};

/// Most pictures and charts on one sheet.
pub const MAX_DRAWINGS_PER_SHEET: usize = 1000;
/// Most points a chart series may cache (a series longer than this is refused).
pub const MAX_SERIES_POINTS: u64 = 100_000;
/// Most series in one chart.
pub const MAX_SERIES: usize = 255;

const EMU_PER_PX: i64 = 9525;
/// Excel's default chart size, in pixels.
const DEFAULT_CHART_PX: (u32, u32) = (480, 288);
const MAX_PX: u32 = 20_000;

/// Where a picture or chart sits: its top left cell, then either a size in pixels or the last cell it
/// covers.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Placement {
    /// Top left cell (0-based row and column).
    pub row: u32,
    pub col: u32,
    /// The last cell covered (included): the object is stretched from the top left cell to its far corner.
    pub to: Option<(u32, u32)>,
    /// Size in pixels when there is no `to`. A picture without either keeps its own size (one given side
    /// scales the other); a chart without either is 480 x 288.
    pub width_px: Option<u32>,
    pub height_px: Option<u32>,
}

impl Placement {
    /// At a cell such as `B2`.
    pub fn at(cell: &str) -> Result<Placement> {
        let (row, col) = one_cell(cell, "at")?;
        Ok(Placement {
            row,
            col,
            to: None,
            width_px: None,
            height_px: None,
        })
    }

    /// Cover everything down to the cell `F12` (included).
    pub fn to(mut self, cell: &str) -> Result<Self> {
        let (r, c) = one_cell(cell, "to")?;
        if r < self.row || c < self.col {
            return Err(invalid(format!(
                "\"to\" ({cell}) must be below and to the right of \"at\""
            )));
        }
        self.to = Some((r, c));
        Ok(self)
    }

    #[must_use]
    pub fn width_px(mut self, w: u32) -> Self {
        self.width_px = Some(w);
        self
    }

    #[must_use]
    pub fn height_px(mut self, h: u32) -> Self {
        self.height_px = Some(h);
        self
    }

    fn check(&self) -> Result<()> {
        if self.row >= MAX_ROWS || self.col >= MAX_COLUMNS {
            return Err(invalid("A picture or chart is placed outside the sheet"));
        }
        if let Some((r, c)) = self.to {
            if r >= MAX_ROWS - 1 || c >= MAX_COLUMNS - 1 {
                return Err(invalid("A picture or chart reaches outside the sheet"));
            }
        }
        for (k, v) in [("width_px", self.width_px), ("height_px", self.height_px)] {
            if v.is_some_and(|v| v == 0 || v > MAX_PX) {
                return Err(invalid(format!("{k} is 1 to {MAX_PX}")));
            }
        }
        if self.to.is_some() && (self.width_px.is_some() || self.height_px.is_some()) {
            return Err(invalid(
                "Give either \"to\" or a size (width_px, height_px), not both",
            ));
        }
        Ok(())
    }
}

fn one_cell(s: &str, what: &str) -> Result<(u32, u32)> {
    match Range::parse(s) {
        Ok(r) if r.is_cell() => Ok((r.first_row, r.first_col)),
        _ => Err(invalid(format!(
            "\"{what}\" is a single cell such as B2, not \"{s}\""
        ))),
    }
}

/// A picture on a sheet.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Picture {
    pub image: Image,
    pub placement: Placement,
    /// Alternative text for screen readers.
    pub alt: Option<String>,
}

impl Picture {
    /// A PNG, JPEG or GIF (Excel shows no other formats from a file this writer makes).
    pub fn new(image: Image, placement: Placement) -> Self {
        Picture {
            image,
            placement,
            alt: None,
        }
    }

    #[must_use]
    pub fn alt(mut self, t: &str) -> Self {
        self.alt = Some(t.to_string());
        self
    }

    pub(crate) fn check(&self) -> Result<()> {
        if !matches!(
            self.image.format(),
            ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif
        ) {
            return Err(invalid(
                "A picture on a sheet must be a PNG, JPEG or GIF (BMP and SVG are not written)",
            ));
        }
        self.placement.check()
    }

    /// The size in EMU when the anchor gives one.
    fn extent(&self) -> (i64, i64) {
        let (nw, nh) = (
            i64::from(self.image.width_px()),
            i64::from(self.image.height_px()),
        );
        let p = &self.placement;
        let (w, h) = match (p.width_px, p.height_px) {
            (Some(w), Some(h)) => (i64::from(w), i64::from(h)),
            (Some(w), None) => (i64::from(w), (i64::from(w) * nh / nw.max(1)).max(1)),
            (None, Some(h)) => ((i64::from(h) * nw / nh.max(1)).max(1), i64::from(h)),
            (None, None) => (nw, nh),
        };
        (w * EMU_PER_PX, h * EMU_PER_PX)
    }
}

/// What a chart draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ChartKind {
    /// Horizontal bars.
    Bar,
    /// Vertical bars.
    Column,
    Line,
    Pie,
    /// Points from x and y values (the series' categories are the x values).
    Scatter,
    Area,
}

impl ChartKind {
    pub fn parse(s: &str) -> Option<ChartKind> {
        Some(match s {
            "bar" => ChartKind::Bar,
            "column" => ChartKind::Column,
            "line" => ChartKind::Line,
            "pie" => ChartKind::Pie,
            "scatter" => ChartKind::Scatter,
            "area" => ChartKind::Area,
            _ => return None,
        })
    }
}

/// Where the legend goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Legend {
    /// The default: at the right for a pie or several series, none for one series.
    Auto,
    None,
    Bottom,
    Top,
    Left,
    Right,
}

/// How the series of a bar, column, line or area chart add up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Stacking {
    None,
    Stacked,
    /// Stacked to 100 percent.
    Percent,
}

/// One point of a cached category.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ChartPoint {
    Empty,
    Number(f64),
    Text(String),
}

/// One data series of a chart. The ranges are `Sheet!A2:A13` (a single row or column of a sheet of the
/// workbook; quote names with spaces: `'My Sheet'!A2:A13`).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ChartSeries {
    /// The series name as text; a cell reference such as `Data!B1` makes it follow that cell.
    pub name: Option<String>,
    /// Labels (x values of a scatter chart).
    pub categories: Option<String>,
    pub values: String,
    /// `RRGGBB`; the default colors of the Office palette otherwise.
    pub color: Option<Color>,
    /// The cells' values as of writing, so that readers that do not calculate (and the preview before
    /// Excel recalculates) show the chart: one per cell of the range.
    pub categories_cache: Option<Vec<ChartPoint>>,
    pub values_cache: Option<Vec<Option<f64>>>,
    /// The number format of the cached values (and of numeric categories).
    pub values_format: Option<String>,
    pub categories_format: Option<String>,
    /// The text of the cell a cell-reference `name` points to, as of writing.
    pub name_cache: Option<String>,
}

impl ChartSeries {
    pub fn new(values: &str) -> Self {
        ChartSeries {
            name: None,
            categories: None,
            values: values.to_string(),
            color: None,
            categories_cache: None,
            values_cache: None,
            values_format: None,
            categories_format: None,
            name_cache: None,
        }
    }

    #[must_use]
    pub fn name(mut self, n: &str) -> Self {
        self.name = Some(n.to_string());
        self
    }

    #[must_use]
    pub fn categories(mut self, r: &str) -> Self {
        self.categories = Some(r.to_string());
        self
    }

    #[must_use]
    pub fn color(mut self, c: Color) -> Self {
        self.color = Some(c);
        self
    }
}

/// A chart on a sheet.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Chart {
    pub kind: ChartKind,
    pub title: Option<String>,
    pub placement: Placement,
    pub series: Vec<ChartSeries>,
    pub legend: Legend,
    pub stacking: Stacking,
    pub x_title: Option<String>,
    pub y_title: Option<String>,
    pub alt: Option<String>,
}

impl Chart {
    pub fn new(kind: ChartKind, placement: Placement) -> Self {
        Chart {
            kind,
            title: None,
            placement,
            series: Vec::new(),
            legend: Legend::Auto,
            stacking: Stacking::None,
            x_title: None,
            y_title: None,
            alt: None,
        }
    }

    #[must_use]
    pub fn title(mut self, t: &str) -> Self {
        self.title = Some(t.to_string());
        self
    }

    #[must_use]
    pub fn series(mut self, s: ChartSeries) -> Self {
        self.series.push(s);
        self
    }

    #[must_use]
    pub fn legend(mut self, l: Legend) -> Self {
        self.legend = l;
        self
    }

    #[must_use]
    pub fn stacking(mut self, s: Stacking) -> Self {
        self.stacking = s;
        self
    }

    /// Checks everything that does not depend on the other sheets, and gives the sheets the chart reads
    /// from (`own` is the sheet the chart is on, which a range without a sheet name means). The caller
    /// checks that each exists.
    pub fn check(&self, own: &str) -> Result<Vec<String>> {
        self.placement.check()?;
        if self.series.is_empty() {
            return Err(invalid("A chart needs at least one series"));
        }
        if self.series.len() > MAX_SERIES {
            return Err(invalid(format!("A chart has at most {MAX_SERIES} series")));
        }
        if self.kind == ChartKind::Pie && self.series.len() != 1 {
            return Err(invalid(
                "A pie chart has exactly one series (one slice per cell)",
            ));
        }
        if self.stacking != Stacking::None
            && !matches!(
                self.kind,
                ChartKind::Bar | ChartKind::Column | ChartKind::Line | ChartKind::Area
            )
        {
            return Err(invalid(
                "`stacked` is for bar, column, line and area charts",
            ));
        }
        if (self.x_title.is_some() || self.y_title.is_some()) && self.kind == ChartKind::Pie {
            return Err(invalid("A pie chart has no axes to give titles to"));
        }
        let mut sheets = Vec::new();
        for (i, s) in self.series.iter().enumerate() {
            let at = |m: &str| invalid(format!("series {}: {m}", i + 1));
            let (sheet, r) = parse_chart_ref(&s.values, own).map_err(|e| at(&e.to_string()))?;
            line_check(&r).map_err(|m| at(&format!("values {m}")))?;
            sheets.push(sheet);
            let points = cells(&r);
            if let Some(c) = &s.categories {
                let (sheet, cr) = parse_chart_ref(c, own).map_err(|e| at(&e.to_string()))?;
                line_check(&cr).map_err(|m| at(&format!("categories {m}")))?;
                if cells(&cr) != points {
                    return Err(at(&format!(
                        "categories ({c}) and values ({}) must have the same number of cells",
                        s.values
                    )));
                }
                sheets.push(sheet);
            }
            if let Some(n) = &s.name {
                if n.contains('!') {
                    if let Ok((sheet, nr)) = parse_chart_ref(n, own) {
                        if !nr.is_cell() {
                            return Err(at("a name taken from a cell is one cell"));
                        }
                        sheets.push(sheet);
                    }
                }
            }
            if let Some(v) = &s.values_cache {
                if v.len() as u64 != points {
                    return Err(at("the cached values do not match the range"));
                }
            }
        }
        sheets.sort_unstable();
        sheets.dedup();
        Ok(sheets)
    }
}

fn cells(r: &Range) -> u64 {
    u64::from(r.last_row - r.first_row + 1) * u64::from(r.last_col - r.first_col + 1)
}

fn line_check(r: &Range) -> std::result::Result<(), String> {
    if r.first_row != r.last_row && r.first_col != r.last_col {
        return Err(format!("({r}) must be one row or one column, not a block"));
    }
    if cells(r) > MAX_SERIES_POINTS {
        return Err(format!("({r}) has more than {MAX_SERIES_POINTS} cells"));
    }
    Ok(())
}

/// Read `Sheet!A2:A13`, `'My Sheet'!$A$2:$A$13` or (without a sheet) `A2:A13`, which means `own`.
pub fn parse_chart_ref(s: &str, own: &str) -> Result<(String, Range)> {
    let t = s.trim();
    let t = t.strip_prefix('=').unwrap_or(t);
    let (sheet, cells) = match t.rfind('!') {
        Some(p) => {
            let name = &t[..p];
            let name = match name.strip_prefix('\'').and_then(|n| n.strip_suffix('\'')) {
                Some(q) => q.replace("''", "'"),
                None => name.to_string(),
            };
            (name, &t[p + 1..])
        }
        None => (own.to_string(), t),
    };
    if sheet.is_empty() {
        return Err(invalid(format!("\"{s}\" has no sheet name before the !")));
    }
    if sheet.contains(['[', ']']) {
        return Err(invalid(format!(
            "\"{s}\" looks like a reference to another workbook; charts read this workbook only"
        )));
    }
    let r = Range::parse(cells).map_err(|_| {
        invalid(format!(
            "\"{s}\" is not a range such as Data!A2:A13 (a cell range of a sheet of this workbook)"
        ))
    })?;
    Ok((sheet, r))
}

fn quoted(sheet: &str) -> String {
    format!("'{}'", sheet.replace('\'', "''"))
}

fn abs_ref(sheet: &str, r: &Range) -> String {
    let cells = if r.is_cell() {
        cell_ref_string(r.first_row, r.first_col, true)
    } else {
        r.absolute()
    };
    format!("{}!{}", quoted(sheet), cells)
}

// ------------------------------------------------------------------------------------------ drawing part

const NS_XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const NS_C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// One thing on the drawing: a picture or a chart, with the relationship id its part has in the drawing's
/// relationships.
pub(crate) enum Item<'a> {
    Picture(&'a Picture, u32),
    Chart(&'a Chart, u32),
}

fn anchor_from(out: &mut Vec<u8>, row: u32, col: u32) {
    out.extend_from_slice(b"<xdr:from><xdr:col>");
    num(out, u64::from(col));
    out.extend_from_slice(b"</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>");
    num(out, u64::from(row));
    out.extend_from_slice(b"</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from>");
}

pub(crate) fn drawing_xml(items: &[Item<'_>], out: &mut Vec<u8>) {
    out.extend_from_slice(
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<xdr:wsDr xmlns:xdr=\"{NS_XDR}\" xmlns:a=\"{NS_A}\">"
        )
        .as_bytes(),
    );
    for (i, item) in items.iter().enumerate() {
        let id = i as u64 + 2;
        let (p, size) = match item {
            Item::Picture(pic, _) => (&pic.placement, pic.extent()),
            Item::Chart(c, _) => {
                let (w, h) = (
                    c.placement.width_px.unwrap_or(DEFAULT_CHART_PX.0),
                    c.placement.height_px.unwrap_or(DEFAULT_CHART_PX.1),
                );
                (
                    &c.placement,
                    (i64::from(w) * EMU_PER_PX, i64::from(h) * EMU_PER_PX),
                )
            }
        };
        match p.to {
            Some((r, c)) => {
                out.extend_from_slice(b"<xdr:twoCellAnchor editAs=\"oneCell\">");
                anchor_from(out, p.row, p.col);
                out.extend_from_slice(b"<xdr:to><xdr:col>");
                num(out, u64::from(c) + 1);
                out.extend_from_slice(b"</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>");
                num(out, u64::from(r) + 1);
                out.extend_from_slice(b"</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>");
            }
            None => {
                out.extend_from_slice(b"<xdr:oneCellAnchor>");
                anchor_from(out, p.row, p.col);
                out.extend_from_slice(
                    format!("<xdr:ext cx=\"{}\" cy=\"{}\"/>", size.0, size.1).as_bytes(),
                );
            }
        }
        match item {
            Item::Picture(pic, rid) => {
                out.extend_from_slice(
                    format!(
                        "<xdr:pic><xdr:nvPicPr><xdr:cNvPr id=\"{id}\" name=\"Picture {}\" descr=\"",
                        i + 1
                    )
                    .as_bytes(),
                );
                attr(out, pic.alt.as_deref().unwrap_or(""));
                out.extend_from_slice(
                    format!(
                        "\"/><xdr:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></xdr:cNvPicPr></xdr:nvPicPr><xdr:blipFill><a:blip xmlns:r=\"{NS_R}\" r:embed=\"rId{rid}\"/><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic>",
                        size.0, size.1
                    )
                    .as_bytes(),
                );
            }
            Item::Chart(c, rid) => {
                out.extend_from_slice(
                    format!("<xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"{id}\" name=\"Chart {}\" descr=\"", i + 1)
                        .as_bytes(),
                );
                attr(out, c.alt.as_deref().or(c.title.as_deref()).unwrap_or(""));
                out.extend_from_slice(
                    format!(
                        "\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></xdr:xfrm><a:graphic><a:graphicData uri=\"{NS_C}\"><c:chart xmlns:c=\"{NS_C}\" xmlns:r=\"{NS_R}\" r:id=\"rId{rid}\"/></a:graphicData></a:graphic></xdr:graphicFrame>"
                    )
                    .as_bytes(),
                );
            }
        }
        out.extend_from_slice(b"<xdr:clientData/>");
        out.extend_from_slice(if p.to.is_some() {
            b"</xdr:twoCellAnchor>".as_slice()
        } else {
            b"</xdr:oneCellAnchor>".as_slice()
        });
    }
    out.extend_from_slice(b"</xdr:wsDr>");
}

// ---------------------------------------------------------------------------------------------- chart part

const PALETTE: [u32; 10] = [
    0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47, 0x264478, 0x9E480E, 0x636363,
    0x997300,
];

/// The palette color for the i-th series or slice.
fn palette(i: usize) -> u32 {
    PALETTE
        .get(i % PALETTE.len())
        .copied()
        .unwrap_or(PALETTE[0])
}

fn color_of(i: usize, s: &ChartSeries) -> u32 {
    s.color.map(Color::to_rgb).unwrap_or_else(|| palette(i))
}

fn tag(out: &mut Vec<u8>, name: &str, text: &str) {
    out.extend_from_slice(format!("<{name}>").as_bytes());
    plain(out, text);
    out.extend_from_slice(format!("</{name}>").as_bytes());
}

fn rich_title(out: &mut Vec<u8>, text: &str, size: u32, bold: bool) {
    out.extend_from_slice(
        format!(
            "<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz=\"{size}\" b=\"{b}\"/></a:pPr><a:r><a:rPr lang=\"en-US\" sz=\"{size}\" b=\"{b}\"/><a:t>",
            b = u8::from(bold)
        )
        .as_bytes(),
    );
    plain(out, text);
    out.extend_from_slice(b"</a:t></a:r></a:p></c:rich></c:tx><c:overlay val=\"0\"/></c:title>");
}

fn num_text(v: f64) -> String {
    let mut b = Vec::new();
    crate::write::num::push_f64(&mut b, v);
    String::from_utf8(b).unwrap_or_default()
}

fn num_ref(out: &mut Vec<u8>, f: &str, cache: Option<&[Option<f64>]>, code: Option<&str>) {
    out.extend_from_slice(b"<c:numRef><c:f>");
    plain(out, f);
    out.extend_from_slice(b"</c:f>");
    if let Some(vals) = cache {
        out.extend_from_slice(b"<c:numCache><c:formatCode>");
        plain(out, code.filter(|c| !c.is_empty()).unwrap_or("General"));
        out.extend_from_slice(
            format!("</c:formatCode><c:ptCount val=\"{}\"/>", vals.len()).as_bytes(),
        );
        for (i, v) in vals.iter().enumerate() {
            if let Some(v) = v.filter(|v| v.is_finite()) {
                out.extend_from_slice(
                    format!("<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", num_text(v)).as_bytes(),
                );
            }
        }
        out.extend_from_slice(b"</c:numCache>");
    }
    out.extend_from_slice(b"</c:numRef>");
}

fn str_ref(out: &mut Vec<u8>, f: &str, cache: Option<&[ChartPoint]>) {
    out.extend_from_slice(b"<c:strRef><c:f>");
    plain(out, f);
    out.extend_from_slice(b"</c:f>");
    if let Some(pts) = cache {
        out.extend_from_slice(format!("<c:strCache><c:ptCount val=\"{}\"/>", pts.len()).as_bytes());
        for (i, p) in pts.iter().enumerate() {
            let t = match p {
                ChartPoint::Empty => continue,
                ChartPoint::Number(n) => num_text(*n),
                ChartPoint::Text(t) => t.clone(),
            };
            out.extend_from_slice(format!("<c:pt idx=\"{i}\"><c:v>").as_bytes());
            plain(out, &t);
            out.extend_from_slice(b"</c:v></c:pt>");
        }
        out.extend_from_slice(b"</c:strCache>");
    }
    out.extend_from_slice(b"</c:strRef>");
}

/// Categories (or x values): numbers when they all are, text otherwise.
fn categories(out: &mut Vec<u8>, tagname: &str, f: &str, s: &ChartSeries, force_numbers: bool) {
    out.extend_from_slice(format!("<c:{tagname}>").as_bytes());
    match &s.categories_cache {
        Some(pts)
            if force_numbers
                || (!pts.is_empty()
                    && pts
                        .iter()
                        .all(|p| matches!(p, ChartPoint::Number(_) | ChartPoint::Empty))
                    && pts.iter().any(|p| matches!(p, ChartPoint::Number(_)))) =>
        {
            let vals: Vec<Option<f64>> = pts
                .iter()
                .map(|p| match p {
                    ChartPoint::Number(n) => Some(*n),
                    _ => None,
                })
                .collect();
            num_ref(out, f, Some(&vals), s.categories_format.as_deref());
        }
        Some(pts) => str_ref(out, f, Some(pts)),
        None if force_numbers => num_ref(out, f, None, None),
        None => str_ref(out, f, None),
    }
    out.extend_from_slice(format!("</c:{tagname}>").as_bytes());
}

fn series_xml(out: &mut Vec<u8>, c: &Chart, i: usize, s: &ChartSeries, own: &str) {
    let kind = c.kind;
    out.extend_from_slice(format!("<c:ser><c:idx val=\"{i}\"/><c:order val=\"{i}\"/>").as_bytes());
    if let Some(n) = &s.name {
        match parse_chart_ref(n, own) {
            Ok((sheet, r)) if n.contains('!') && r.is_cell() => {
                out.extend_from_slice(b"<c:tx>");
                let cache = s.name_cache.clone().map(|t| vec![ChartPoint::Text(t)]);
                str_ref(out, &abs_ref(&sheet, &r), cache.as_deref());
                out.extend_from_slice(b"</c:tx>");
            }
            _ => {
                out.extend_from_slice(b"<c:tx>");
                tag(out, "c:v", n);
                out.extend_from_slice(b"</c:tx>");
            }
        }
    }
    let rgb = color_of(i, s);
    let fill = format!("<a:solidFill><a:srgbClr val=\"{rgb:06X}\"/></a:solidFill>");
    match kind {
        ChartKind::Bar | ChartKind::Column => {
            out.extend_from_slice(
                format!("<c:spPr>{fill}</c:spPr><c:invertIfNegative val=\"0\"/>").as_bytes(),
            );
        }
        ChartKind::Area => out.extend_from_slice(format!("<c:spPr>{fill}</c:spPr>").as_bytes()),
        ChartKind::Line => {
            out.extend_from_slice(
                format!("<c:spPr><a:ln w=\"28575\" cap=\"rnd\">{fill}<a:round/></a:ln></c:spPr><c:marker><c:symbol val=\"circle\"/><c:size val=\"5\"/><c:spPr>{fill}<a:ln w=\"9525\">{fill}</a:ln></c:spPr></c:marker>")
                    .as_bytes(),
            );
        }
        ChartKind::Scatter => {
            out.extend_from_slice(
                format!("<c:spPr><a:ln w=\"19050\"><a:noFill/></a:ln></c:spPr><c:marker><c:symbol val=\"circle\"/><c:size val=\"6\"/><c:spPr>{fill}<a:ln w=\"9525\">{fill}</a:ln></c:spPr></c:marker>")
                    .as_bytes(),
            );
        }
        ChartKind::Pie => {
            // One color per slice.
            let n = s
                .categories
                .as_deref()
                .and_then(|r| parse_chart_ref(r, own).ok())
                .or_else(|| parse_chart_ref(&s.values, own).ok())
                .map_or(0, |(_, r)| cells(&r).min(1000));
            for k in 0..n as usize {
                let col = palette(k);
                out.extend_from_slice(
                    format!("<c:dPt><c:idx val=\"{k}\"/><c:bubble3D val=\"0\"/><c:spPr><a:solidFill><a:srgbClr val=\"{col:06X}\"/></a:solidFill><a:ln w=\"19050\"><a:solidFill><a:srgbClr val=\"FFFFFF\"/></a:solidFill></a:ln></c:spPr></c:dPt>")
                        .as_bytes(),
                );
            }
        }
    }
    let scatter = kind == ChartKind::Scatter;
    if let Some(cat) = &s.categories {
        if let Ok((sheet, r)) = parse_chart_ref(cat, own) {
            categories(
                out,
                if scatter { "xVal" } else { "cat" },
                &abs_ref(&sheet, &r),
                s,
                scatter,
            );
        }
    }
    if let Ok((sheet, r)) = parse_chart_ref(&s.values, own) {
        out.extend_from_slice(if scatter { b"<c:yVal>" } else { b"<c:val>" });
        num_ref(
            out,
            &abs_ref(&sheet, &r),
            s.values_cache.as_deref(),
            s.values_format.as_deref(),
        );
        out.extend_from_slice(if scatter { b"</c:yVal>" } else { b"</c:val>" });
    }
    if matches!(kind, ChartKind::Line | ChartKind::Scatter) {
        out.extend_from_slice(b"<c:smooth val=\"0\"/>");
    }
    out.extend_from_slice(b"</c:ser>");
}

const AX_CAT: u32 = 500_000_001;
const AX_VAL: u32 = 500_000_002;

fn axis_pair(out: &mut Vec<u8>, c: &Chart) {
    let horizontal = c.kind == ChartKind::Bar;
    let scatter = c.kind == ChartKind::Scatter;
    let (cat_pos, val_pos) = if horizontal { ("l", "b") } else { ("b", "l") };
    // The category axis (a value axis for scatter).
    out.extend_from_slice(
        format!(
            "<c:{ax}><c:axId val=\"{AX_CAT}\"/><c:scaling><c:orientation val=\"{o}\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"{cat_pos}\"/>",
            ax = if scatter { "valAx" } else { "catAx" },
            o = "minMax"
        )
        .as_bytes(),
    );
    if let Some(t) = &c.x_title {
        rich_title(out, t, 1000, false);
    }
    out.extend_from_slice(
        format!(
            "<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:majorTickMark val=\"out\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/><c:crossAx val=\"{AX_VAL}\"/><c:crosses val=\"autoZero\"/>"
        )
        .as_bytes(),
    );
    if scatter {
        out.extend_from_slice(b"<c:crossBetween val=\"midCat\"/></c:valAx>");
    } else {
        out.extend_from_slice(b"<c:auto val=\"1\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset val=\"100\"/><c:noMultiLvlLbl val=\"0\"/></c:catAx>");
    }
    // The value axis.
    out.extend_from_slice(
        format!(
            "<c:valAx><c:axId val=\"{AX_VAL}\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"{val_pos}\"/><c:majorGridlines><c:spPr><a:ln w=\"9525\"><a:solidFill><a:srgbClr val=\"D9D9D9\"/></a:solidFill></a:ln></c:spPr></c:majorGridlines>"
        )
        .as_bytes(),
    );
    if let Some(t) = &c.y_title {
        rich_title(out, t, 1000, false);
    }
    let fmt = if c.stacking == Stacking::Percent {
        "0%"
    } else {
        "General"
    };
    out.extend_from_slice(
        format!(
            "<c:numFmt formatCode=\"{fmt}\" sourceLinked=\"{}\"/><c:majorTickMark val=\"out\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/><c:crossAx val=\"{AX_CAT}\"/><c:crosses val=\"autoZero\"/><c:crossBetween val=\"{}\"/></c:valAx>",
            u8::from(c.stacking != Stacking::Percent),
            if scatter || c.kind == ChartKind::Area { "midCat" } else { "between" }
        )
        .as_bytes(),
    );
}

pub(crate) fn chart_xml(c: &Chart, own: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<c:chartSpace xmlns:c=\"{NS_C}\" xmlns:a=\"{NS_A}\" xmlns:r=\"{NS_R}\"><c:roundedCorners val=\"0\"/><c:chart>"
        )
        .as_bytes(),
    );
    if let Some(t) = &c.title {
        rich_title(out, t, 1400, false);
    }
    out.extend_from_slice(
        format!(
            "<c:autoTitleDeleted val=\"{}\"/><c:plotArea><c:layout/>",
            u8::from(c.title.is_none())
        )
        .as_bytes(),
    );
    let grouping = match c.stacking {
        Stacking::None => "standard",
        Stacking::Stacked => "stacked",
        Stacking::Percent => "percentStacked",
    };
    let (open, close): (String, &str) = match c.kind {
        ChartKind::Bar | ChartKind::Column => (
            format!(
                "<c:barChart><c:barDir val=\"{}\"/><c:grouping val=\"{}\"/><c:varyColors val=\"0\"/>",
                if c.kind == ChartKind::Bar { "bar" } else { "col" },
                if c.stacking == Stacking::None { "clustered" } else { grouping }
            ),
            "barChart",
        ),
        ChartKind::Line => (
            format!("<c:lineChart><c:grouping val=\"{grouping}\"/><c:varyColors val=\"0\"/>"),
            "lineChart",
        ),
        ChartKind::Area => (
            format!("<c:areaChart><c:grouping val=\"{grouping}\"/><c:varyColors val=\"0\"/>"),
            "areaChart",
        ),
        ChartKind::Scatter => (
            "<c:scatterChart><c:scatterStyle val=\"lineMarker\"/><c:varyColors val=\"0\"/>".into(),
            "scatterChart",
        ),
        ChartKind::Pie => ("<c:pieChart><c:varyColors val=\"1\"/>".into(), "pieChart"),
    };
    out.extend_from_slice(open.as_bytes());
    for (i, s) in c.series.iter().enumerate() {
        series_xml(out, c, i, s, own);
    }
    match c.kind {
        ChartKind::Bar | ChartKind::Column => {
            out.extend_from_slice(b"<c:gapWidth val=\"150\"/>");
            if c.stacking != Stacking::None {
                out.extend_from_slice(b"<c:overlap val=\"100\"/>");
            }
        }
        ChartKind::Line => out.extend_from_slice(b"<c:marker val=\"1\"/>"),
        ChartKind::Pie => out.extend_from_slice(b"<c:firstSliceAng val=\"0\"/>"),
        _ => {}
    }
    if c.kind != ChartKind::Pie {
        out.extend_from_slice(
            format!("<c:axId val=\"{AX_CAT}\"/><c:axId val=\"{AX_VAL}\"/>").as_bytes(),
        );
    }
    out.extend_from_slice(format!("</c:{close}>").as_bytes());
    if c.kind != ChartKind::Pie {
        axis_pair(out, c);
    }
    out.extend_from_slice(b"</c:plotArea>");
    let pos = match c.legend {
        Legend::None => None,
        Legend::Bottom => Some("b"),
        Legend::Top => Some("t"),
        Legend::Left => Some("l"),
        Legend::Right => Some("r"),
        Legend::Auto if c.kind == ChartKind::Pie || c.series.len() > 1 => Some("r"),
        Legend::Auto => None,
    };
    if let Some(p) = pos {
        out.extend_from_slice(
            format!("<c:legend><c:legendPos val=\"{p}\"/><c:overlay val=\"0\"/></c:legend>")
                .as_bytes(),
        );
    }
    out.extend_from_slice(
        b"<c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart></c:chartSpace>",
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_references() {
        let (s, r) = parse_chart_ref("Data!A2:A13", "X").unwrap();
        assert_eq!((s.as_str(), r.to_string().as_str()), ("Data", "A2:A13"));
        let (s, r) = parse_chart_ref("='My ''Sheet'!$B$2:$B$5", "X").unwrap();
        assert_eq!((s.as_str(), r.to_string().as_str()), ("My 'Sheet", "B2:B5"));
        let (s, _) = parse_chart_ref("B2:B5", "Own").unwrap();
        assert_eq!(s, "Own");
        for bad in [
            "[1]Data!A1:A2",
            "'[b.xlsx]S'!A1",
            "Data!A1:",
            "Data!Z",
            "!A1",
            "Data!INDIRECT(A1)",
            "Data!A1:B2:C3",
        ] {
            assert!(parse_chart_ref(bad, "X").is_err(), "{bad}");
        }
        assert_eq!(
            abs_ref("My 'S", &Range::parse("B2:B5").unwrap()),
            "'My ''S'!$B$2:$B$5"
        );
    }

    #[test]
    fn charts_are_checked() {
        let p = || Placement::at("H2").unwrap();
        let s = |v: &str| ChartSeries::new(v).categories("Data!A2:A4");
        let ok = Chart::new(ChartKind::Column, p()).series(s("Data!B2:B4"));
        assert_eq!(ok.check("Data").unwrap(), vec!["Data".to_string()]);
        // Several sheets, sorted and unique.
        let two = Chart::new(ChartKind::Line, p())
            .series(ChartSeries::new("Z!B2:B4").categories("A!A2:A4"))
            .series(ChartSeries::new("A!B2:B4"));
        assert_eq!(
            two.check("Own").unwrap(),
            vec!["A".to_string(), "Z".to_string()]
        );
        for bad in [
            Chart::new(ChartKind::Column, p()),
            Chart::new(ChartKind::Pie, p())
                .series(s("Data!B2:B4"))
                .series(s("Data!C2:C4")),
            // A block, not a line; categories of another length.
            Chart::new(ChartKind::Column, p()).series(ChartSeries::new("Data!B2:C4")),
            Chart::new(ChartKind::Column, p())
                .series(ChartSeries::new("Data!B2:B5").categories("Data!A2:A4")),
            Chart::new(ChartKind::Scatter, p())
                .series(s("Data!B2:B4"))
                .stacking(Stacking::Stacked),
        ] {
            assert!(bad.check("Data").is_err());
        }
        assert!(Placement::at("H2").unwrap().to("G9").is_err());
        assert!(Placement::at("H2")
            .unwrap()
            .to("I9")
            .unwrap()
            .width_px(10)
            .check()
            .is_err());
    }
}
