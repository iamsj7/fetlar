//! The document model: pages of blocks in reading order.

use crate::util::{has_text, rtl_text, rtl_text_of};
use serde::ser::{SerializeMap, Serializer};
use serde::Serialize;

/// A text piece of a paragraph and the link it points to, if any.
pub type Seg = (String, Option<String>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Heading,
    Paragraph,
    ListItem,
    Table,
    Chart,
    /// A flowchart, connector diagram or SmartArt read as steps and links (see [`Diagram`]).
    Diagram,
    Image,
    Note,
    Footnote,
    Header,
    Footer,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Heading => "heading",
            Kind::Paragraph => "paragraph",
            Kind::ListItem => "list_item",
            Kind::Table => "table",
            Kind::Chart => "chart",
            Kind::Diagram => "diagram",
            Kind::Image => "image",
            Kind::Note => "note",
            Kind::Footnote => "footnote",
            Kind::Header => "header",
            Kind::Footer => "footer",
        }
    }
}

/// A merged block of table cells, named by its top-left cell. The cells it covers are empty strings in
/// `rows` (nothing is lost for readers that ignore spans), and a span always covers more than one cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct Span {
    /// 0-based row of the top-left cell, in the block's `rows`.
    pub row: usize,
    /// 0-based column of the top-left cell.
    pub col: usize,
    /// Rows covered (1 or more).
    pub rowspan: usize,
    /// Columns covered (1 or more).
    pub colspan: usize,
}

/// One structural element of a page. More fields may be added in minor releases, so blocks are built with
/// the constructors.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Block {
    pub kind: Kind,
    /// Plain text (empty for tables and charts: see `rows`).
    pub text: String,
    /// Text pieces with links; only kept when the block has a link.
    pub segs: Option<Vec<Seg>>,
    /// Heading level (1-6) or list level (0 = top).
    pub level: Option<i64>,
    pub ordered: Option<bool>,
    /// List number as the document shows it ("3.2.1", "(b)"), or the footnote number.
    pub label: Option<String>,
    /// Table and chart cells.
    pub rows: Option<Vec<Vec<String>>>,
    pub header_rows: usize,
    /// Merged cells of a table: only the blocks of more than one cell, in reading order, never overlapping.
    /// Empty for a table without merges.
    pub spans: Vec<Span>,
    /// Table columns that hold numbers (shown right-aligned in markdown); empty when not known.
    pub right_cols: Vec<bool>,
    /// Chart title.
    pub title: Option<String>,
    /// Word page the block starts on.
    pub page: Option<i64>,
    pub rtl: bool,
    /// Image blocks: the picture's part name inside the package.
    pub image: Option<String>,
    /// Formatting and annotations on stretches of `text` (only read with `Options::marks`).
    pub marks: Vec<TextMark>,
    /// Table cells with a fill, a colour, a link, a comment or marked text (only with `Options::marks`).
    pub cell_marks: Vec<CellMark>,
    /// A picture's alternative text (only with `Options::marks`).
    pub alt: Option<String>,
    /// Comments, data validation and conditional formatting notes (only with `Options::marks`).
    pub extra: Option<Box<Extra>>,
    /// Excel formulas of table cells as the formula bar shows them (only with `Options::formulas`).
    pub formulas: Vec<CellFormula>,
    /// A diagram block's graph (kind `Diagram`).
    pub diagram: Option<Box<Diagram>>,
    /// A chart block's type, axes and timeline, when known.
    pub chart: Option<Box<ChartInfo>>,
}

/// The formula of a table cell. Rows and columns are 0-based, in the block's `rows`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CellFormula {
    pub row: usize,
    pub col: usize,
    /// With the leading `=`; array formulas in braces.
    pub formula: String,
}

/// Whether a stretch of text was inserted or deleted as a tracked change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Ins,
    Del,
}

/// A tracked change: who made it and when, as written in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub kind: ChangeKind,
    pub author: Option<String>,
    pub date: Option<String>,
}

/// Formatting or an annotation on a stretch of a block's text. `start` and `end` are character offsets into
/// `Block::text` (a deletion has `start == end`: where the deleted `text` was, which is not in the block's
/// text). A mark with `comment` set is where that comment is anchored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextMark {
    pub start: usize,
    pub end: usize,
    pub text: String,
    /// Word highlight colour name ("yellow", "darkBlue").
    pub highlight: Option<String>,
    /// Text colour as RRGGBB (never automatic or black).
    pub color: Option<String>,
    /// Run shading as RRGGBB.
    pub shading: Option<String>,
    pub bold: bool,
    pub italic: bool,
    pub change: Option<Change>,
    /// Label of the comment (see `Comment`) anchored here.
    pub comment: Option<String>,
    pub link: Option<String>,
}

impl TextMark {
    /// Whether the mark has no formatting, change, comment or link: nothing to show.
    pub fn is_plain(&self) -> bool {
        self.highlight.is_none()
            && self.color.is_none()
            && self.shading.is_none()
            && !self.bold
            && !self.italic
            && self.change.is_none()
            && self.comment.is_none()
            && self.link.is_none()
    }
}

/// An RRGGBB colour, kept in four bytes (an `Option<Rgb>` is four bytes too). It shows and serializes as the six
/// upper-case hex digits Fetlar has always given ("FF0000").
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Rgb(std::num::NonZeroU32);

/// The six hex digits of an [`Rgb`], on the stack: derefs to `&str`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RgbHex([u8; 6]);

impl std::ops::Deref for RgbHex {
    type Target = str;
    fn deref(&self) -> &str {
        // Only ASCII hex digits are ever written into it.
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
}

impl Rgb {
    /// Bit 24 marks the value as present, so that it is never zero (black is `0x000000`).
    const SET: u32 = 1 << 24;

    /// The colour `0xRRGGBB` (bits above the low 24 are ignored).
    pub fn new(rgb: u32) -> Rgb {
        let v = (rgb & 0x00FF_FFFF) | Self::SET;
        // `v` has bit 24 set: never zero.
        Rgb(std::num::NonZeroU32::new(v).unwrap_or(std::num::NonZeroU32::MIN))
    }

    /// Six hex digits ("ff0000" or "FF0000"); None for anything else.
    pub fn parse(hex: &str) -> Option<Rgb> {
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(hex, 16).ok().map(Rgb::new)
    }

    /// The colour as `0xRRGGBB`.
    pub fn value(self) -> u32 {
        self.0.get() & 0x00FF_FFFF
    }

    /// The colour as six upper-case hex digits, without allocating.
    pub fn hex(self) -> RgbHex {
        const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
        let v = self.value();
        let mut out = [b'0'; 6];
        for (i, slot) in out.iter_mut().enumerate() {
            let shift = 20 - 4 * i;
            *slot = DIGITS
                .get(((v >> shift) & 0xF) as usize)
                .copied()
                .unwrap_or(b'0');
        }
        RgbHex(out)
    }
}

impl std::fmt::Display for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.hex())
    }
}

impl std::fmt::Debug for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Rgb({})", &*self.hex())
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.hex())
    }
}

/// What a table cell carries beyond its text. Rows and columns are 0-based, in the block's `rows`.
///
/// A large sheet read with marks has a cell mark for every filled cell, so the mark is kept small: the colours are
/// four bytes each and what few cells carry (a link, comments, a rule, marked text) sits behind one pointer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CellMark {
    pub row: usize,
    pub col: usize,
    /// Cell fill.
    pub fill: Option<Rgb>,
    /// Text colour.
    pub color: Option<Rgb>,
    /// Links, comments, rules and marked text: None when the cell has none of them.
    pub more: Option<Box<CellMore>>,
}

/// The rarer things a [`CellMark`] carries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CellMore {
    pub link: Option<String>,
    /// Labels of comments on the cell.
    pub comments: Vec<String>,
    /// Conditional formatting rule that gives the fill or colour now ("cellIs greaterThan 100").
    pub rule: Option<String>,
    /// Marks on the cell's text (offsets into the cell's text).
    pub marks: Vec<TextMark>,
    /// The cell's formula, on its way to `Block::formulas` (never part of `cell_marks`).
    pub formula: Option<String>,
}

impl CellMore {
    fn is_blank(&self) -> bool {
        self.link.is_none()
            && self.comments.is_empty()
            && self.rule.is_none()
            && self.marks.is_empty()
    }
}

impl CellMark {
    /// The cell's link target.
    pub fn link(&self) -> Option<&str> {
        self.more.as_ref().and_then(|m| m.link.as_deref())
    }

    /// Labels of comments on the cell.
    pub fn comments(&self) -> &[String] {
        self.more.as_ref().map_or(&[], |m| &m.comments)
    }

    /// The conditional formatting rule that gives the fill or colour now.
    pub fn rule(&self) -> Option<&str> {
        self.more.as_ref().and_then(|m| m.rule.as_deref())
    }

    /// Marks on the cell's text.
    pub fn marks(&self) -> &[TextMark] {
        self.more.as_ref().map_or(&[], |m| &m.marks)
    }

    /// The cell's formula (only while the table is built).
    pub fn formula(&self) -> Option<&str> {
        self.more.as_ref().and_then(|m| m.formula.as_deref())
    }

    /// The rarer fields, made when first needed.
    pub fn more_mut(&mut self) -> &mut CellMore {
        self.more.get_or_insert_with(Box::default)
    }

    /// Whether the cell carries nothing but (maybe) a formula.
    fn is_blank(&self) -> bool {
        self.fill.is_none()
            && self.color.is_none()
            && self.more.as_ref().is_none_or(|m| m.is_blank())
    }
}

/// A comment (Word) or note (Excel).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Comment {
    pub label: String,
    pub author: Option<String>,
    pub date: Option<String>,
    pub text: String,
    /// The text range the comment covers (Word).
    pub anchor: Option<String>,
    /// The cell it is on, "B3" (Excel).
    pub cell: Option<String>,
    /// Label of the comment this one replies to.
    pub reply_to: Option<String>,
}

/// An annotation that is a block of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Extra {
    Comment(Comment),
    /// An Excel data validation: the cells it covers, its kind ("list") and the allowed options.
    Validation {
        range: String,
        kind: String,
        options: Vec<String>,
        source: Option<String>,
        /// Values of the list beyond `options` (a list on another sheet is cut at 100).
        more: usize,
    },
    /// A conditional formatting rule that could not be applied to the cells (listed with its range).
    Format {
        range: String,
        rule: String,
    },
    /// A watermark of the page header: the words of a text watermark, or the alt text of a picture one.
    Watermark {
        text: String,
        picture: bool,
    },
    /// The entrance animations of a slide, in the order they play (PowerPoint, `--marks`).
    Animation {
        steps: Vec<AnimStep>,
    },
    /// A video or audio clip on a slide (PowerPoint, `--marks`).
    Media(Media),
}

/// One entrance effect of a slide's animation build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimStep {
    /// The shape's name.
    pub shape: String,
    /// The start of the shape's text, when it has any.
    pub text: Option<String>,
    /// "click", "with previous" or "after previous".
    pub trigger: String,
    /// The 1-based paragraph the effect builds, when it builds by paragraph.
    pub paragraph: Option<usize>,
}

/// A video or audio clip: what the file says about it, never opened or followed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Media {
    /// "video" or "audio".
    pub kind: String,
    /// The file name of an embedded clip, or the link target of a linked one.
    pub target: String,
    /// The clip is linked (outside the file), not embedded.
    pub linked: bool,
    /// The alt text of the clip's picture frame.
    pub alt: Option<String>,
    /// The file name of the poster image, when the clip has one.
    pub poster: Option<String>,
}

// ---- Diagrams and chart details (wave 0.6.1) ----

/// What the diagram reader does (library option `Options::diagrams`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiagramMode {
    /// Leave diagrams as scattered text, exactly as before 0.6.1.
    Off,
    /// Read diagrams: links the file states, links that touch, and links found by position when sure.
    #[default]
    On,
    /// Only links the file states or that touch.
    Strict,
    /// Also links found by position even when unsure.
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagramKind {
    Flow,
    Hierarchy,
    Cycle,
    Timeline,
    Network,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagramSource {
    Shapes,
    SmartArt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Process,
    Decision,
    Terminator,
    Data,
    Document,
    Other,
}

/// How the end of a link was resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Found {
    /// The file names the shape (exact).
    Glued,
    /// The end lies on or inside the shape.
    Touching,
    /// The nearest shape, found by position.
    Near,
    /// SmartArt data model.
    Structure,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DNode {
    pub id: u32,
    pub text: String,
    pub role: Role,
    pub lane: Option<u32>,
    pub parent: Option<u32>,
    pub rtl: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DEdge {
    pub from: u32,
    pub to: u32,
    pub directed: bool,
    pub label: Option<String>,
    pub found: Found,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Lane {
    pub id: u32,
    pub title: String,
    pub vertical: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Diagram {
    pub kind: DiagramKind,
    pub source: DiagramSource,
    pub nodes: Vec<DNode>,
    pub edges: Vec<DEdge>,
    pub lanes: Vec<Lane>,
    /// Lines not attached to any node (counted, never guessed).
    pub unresolved: usize,
}

/// What a chart is: its type, stacking, axis titles, invisible helper series and Gantt tasks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ChartInfo {
    /// "bar", "column", "line", "pie", "area", "scatter", "doughnut", "radar" or "combo".
    pub chart_type: String,
    pub stacked: bool,
    pub axes: Vec<String>,
    /// Indices of series with no fill and no line.
    pub helper_series: Vec<usize>,
    pub timeline: Vec<GanttTask>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GanttTask {
    pub task: String,
    pub start: String,
    pub end: String,
    pub duration: String,
}

impl Block {
    fn empty(kind: Kind) -> Block {
        Block {
            kind,
            text: String::new(),
            segs: None,
            level: None,
            ordered: None,
            label: None,
            rows: None,
            header_rows: 0,
            spans: Vec::new(),
            right_cols: Vec::new(),
            title: None,
            page: None,
            rtl: false,
            image: None,
            marks: Vec::new(),
            cell_marks: Vec::new(),
            alt: None,
            extra: None,
            formulas: Vec::new(),
            diagram: None,
            chart: None,
        }
    }

    /// A diagram block: its readable `text` (steps and links) and the graph.
    pub fn diagram(text: impl Into<String>, rtl: bool, diagram: Diagram) -> Block {
        let mut b = Block::text(Kind::Diagram, text, Some(rtl));
        b.diagram = Some(Box::new(diagram));
        b
    }

    /// Attach chart details to a chart block.
    pub fn with_chart(mut self, info: ChartInfo) -> Block {
        self.chart = Some(Box::new(info));
        self
    }

    /// A block that carries an annotation (comment, validation, formatting rule) with its readable text.
    pub fn annotation(kind: Kind, text: impl Into<String>, extra: Extra) -> Block {
        let mut b = Block::text(kind, text, None);
        b.extra = Some(Box::new(extra));
        b
    }

    /// A picture known only by its alternative text (its part is not listed).
    pub fn picture_alt(alt: String) -> Block {
        let mut b = Block::empty(Kind::Image);
        b.alt = Some(alt);
        b
    }

    /// The comment this block carries, if it is a comment block.
    pub fn comment(&self) -> Option<&Comment> {
        match self.extra.as_deref() {
            Some(Extra::Comment(c)) => Some(c),
            _ => None,
        }
    }

    /// A paragraph-like block from text pieces; `rtl` is inferred from the text when not given.
    pub fn from_segs(kind: Kind, segs: Vec<Seg>, rtl: Option<bool>) -> Block {
        let text: String = segs.iter().map(|(t, _)| t.as_str()).collect();
        let linked = segs.iter().any(|(_, u)| u.is_some());
        let mut b = Block::empty(kind);
        b.rtl = rtl.unwrap_or_else(|| rtl_text(&text));
        b.text = text;
        if linked {
            b.segs = Some(segs);
        }
        b
    }

    pub fn text(kind: Kind, text: impl Into<String>, rtl: Option<bool>) -> Block {
        let text = text.into();
        let mut b = Block::empty(kind);
        b.rtl = rtl.unwrap_or_else(|| rtl_text(&text));
        b.text = text;
        b
    }

    pub fn image(part: String) -> Block {
        let mut b = Block::empty(Kind::Image);
        b.image = Some(part);
        b
    }

    pub fn with_level(mut self, level: i64) -> Self {
        self.level = Some(level);
        self
    }

    pub fn list(mut self, level: i64, ordered: bool, label: Option<String>) -> Self {
        self.level = Some(level);
        self.ordered = Some(ordered);
        self.label = label;
        self
    }

    pub fn is_table(&self) -> bool {
        matches!(self.kind, Kind::Table | Kind::Chart)
    }

    /// Plain text lines of the block (tables: one line per row, cells joined by ` | `).
    /// [`Block::lines`] joined by newlines, built in one string (a table's lines are not collected first).
    fn lines_joined(&self) -> String {
        if !self.is_table() {
            return self.lines().join("\n");
        }
        let mut out = String::new();
        let mut first = true;
        let mut start = |out: &mut String| {
            if !first {
                out.push('\n');
            }
            first = false;
        };
        if let Some(t) = self.title.as_deref().filter(|t| !t.is_empty()) {
            start(&mut out);
            out.push_str(t);
        }
        for r in self.rows.iter().flatten() {
            start(&mut out);
            for (j, c) in r.iter().enumerate() {
                if j > 0 {
                    out.push_str(" | ");
                }
                for (k, part) in c.split('\n').enumerate() {
                    if k > 0 {
                        out.push(' ');
                    }
                    out.push_str(part);
                }
            }
        }
        out
    }

    pub fn lines(&self) -> Vec<String> {
        if self.is_table() {
            let mut out = Vec::new();
            if let Some(t) = self.title.as_deref().filter(|t| !t.is_empty()) {
                out.push(t.to_string());
            }
            for r in self.rows.iter().flatten() {
                out.push(
                    r.iter()
                        .map(|c| c.replace('\n', " "))
                        .collect::<Vec<_>>()
                        .join(" | "),
                );
            }
            return out;
        }
        if self.kind == Kind::ListItem {
            if let Some(l) = self.label.as_deref().filter(|l| !l.is_empty()) {
                return vec![format!("{l} {}", self.text)];
            }
        }
        if self.kind == Kind::Footnote {
            return vec![format!(
                "[{}] {}",
                self.label.as_deref().unwrap_or("None"),
                self.text
            )];
        }
        self.text
            .split('\n')
            .filter(|s| has_text(s))
            .map(str::to_string)
            .collect()
    }
}

/// A table block: blank rows and all-blank columns are dropped. None when nothing is left.
pub fn table(rows: Vec<Vec<String>>, rtl: Option<bool>, header_rows: usize) -> Option<Block> {
    table_with_spans(rows, Vec::new(), rtl, header_rows)
}

/// [`table`] with merged cells. `spans` are in the coordinates of `rows`. They are kept through the dropping of
/// blank rows and columns (a span shrinks by the rows and columns that go); a span that falls outside the table,
/// overlaps an earlier one or is left covering a single cell is dropped.
pub fn table_with_spans(
    rows: Vec<Vec<String>>,
    spans: Vec<Span>,
    rtl: Option<bool>,
    header_rows: usize,
) -> Option<Block> {
    table_full(rows, spans, rtl, header_rows, Vec::new())
}

/// [`table_with_spans`] with cell marks (in the coordinates of `rows`, remapped like the spans).
pub fn table_full(
    rows: Vec<Vec<String>>,
    spans: Vec<Span>,
    rtl: Option<bool>,
    header_rows: usize,
    cells: Vec<CellMark>,
) -> Option<Block> {
    // A cell with a formula keeps its row and column even when it has no value (a formula never calculated).
    // One pass over the cells: the rows and columns that hold a formula.
    let mut formula_rows = std::collections::HashSet::new();
    let mut formula_cols = std::collections::HashSet::new();
    for c in cells.iter().filter(|c| c.formula().is_some()) {
        formula_rows.insert(c.row);
        formula_cols.insert(c.col);
    }
    let keep_row: Vec<bool> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| r.iter().any(|c| has_text(c)) || formula_rows.contains(&i))
        .collect();
    let in_width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut rows: Vec<Vec<String>> = rows
        .into_iter()
        .zip(&keep_row)
        .filter(|(_, k)| **k)
        .map(|(r, _)| r)
        .collect();
    if rows.is_empty() {
        return None;
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    for r in rows.iter_mut() {
        r.resize(width, String::new());
    }
    let keep: Vec<bool> = (0..width)
        .map(|j| {
            rows.iter().any(|r| r.get(j).is_some_and(|c| has_text(c))) || formula_cols.contains(&j)
        })
        .collect();
    if keep.contains(&false) {
        for r in rows.iter_mut() {
            let mut k = keep.iter();
            r.retain(|_| k.next().copied().unwrap_or(false));
        }
    }
    let cell_marks = if cells.is_empty() {
        cells
    } else {
        remap_cells(cells, &keep_row, &keep, in_width)
    };
    let spans = if spans.is_empty() {
        spans
    } else {
        remap_spans(spans, &keep_row, &keep, in_width)
    };
    // Same as rtl_text over the cells joined by spaces (spaces are not letters).
    let rtl = rtl.unwrap_or_else(|| rtl_text_of(rows.iter().flatten().map(String::as_str)));
    let mut b = Block::empty(Kind::Table);
    let mut header_rows = header_rows.min(rows.len());
    // A merged cell that starts in the header and runs below it (a label over two rows) makes those rows header
    // rows too: a row group cannot be cut through a merge. The spans are in reading order.
    let wanted = spans
        .iter()
        .filter(|s| s.row < header_rows)
        .map(|s| s.row.saturating_add(s.rowspan))
        .max();
    if let Some(end) = wanted.filter(|e| *e > header_rows && e.saturating_mul(2) <= rows.len()) {
        // Only when the header stays the smaller half: a label merged down a whole form is not a header.
        header_rows = end;
    }
    b.header_rows = header_rows;
    b.rows = Some(rows);
    b.spans = spans;
    // Formulas travel on the cell marks until here; they are a list of their own.
    let mut cell_marks = cell_marks;
    b.formulas = cell_marks
        .iter_mut()
        .filter_map(|c| {
            c.more.as_mut()?.formula.take().map(|formula| CellFormula {
                row: c.row,
                col: c.col,
                formula,
            })
        })
        .collect();
    cell_marks.retain_mut(|c| {
        // A cell whose only rare field was its formula keeps no box.
        if c.more.as_ref().is_some_and(|m| m.is_blank()) {
            c.more = None;
        }
        !c.is_blank()
    });
    b.cell_marks = cell_marks;
    b.rtl = rtl;
    Some(b)
}

/// Cell marks from the table before blank rows and columns were dropped to the table after; the marks of
/// dropped rows and columns go.
fn remap_cells(
    cells: Vec<CellMark>,
    keep_row: &[bool],
    keep: &[bool],
    in_width: usize,
) -> Vec<CellMark> {
    let mut row_at = Vec::with_capacity(keep_row.len());
    let mut n = 0usize;
    for k in keep_row {
        row_at.push(k.then_some(n));
        n += usize::from(*k);
    }
    let mut col_at = Vec::with_capacity(in_width.max(keep.len()));
    let mut n = 0usize;
    for j in 0..in_width.max(keep.len()) {
        let k = keep.get(j).copied().unwrap_or(false);
        col_at.push(k.then_some(n));
        n += usize::from(k);
    }
    let mut out: Vec<CellMark> = cells
        .into_iter()
        .filter_map(|mut c| {
            c.row = row_at.get(c.row).copied().flatten()?;
            c.col = col_at.get(c.col).copied().flatten()?;
            Some(c)
        })
        .collect();
    out.sort_by_key(|c| (c.row, c.col));
    out
}

/// Spans from the table before blank rows and columns were dropped to the table after. `keep_row` has an entry
/// per input row, `keep` per column of the kept rows (columns past it are dropped).
fn remap_spans(spans: Vec<Span>, keep_row: &[bool], keep: &[bool], in_width: usize) -> Vec<Span> {
    // New index of each kept row / column, and of the first kept one at or after each position.
    let prefix = |flags: &[bool], len: usize| -> Vec<usize> {
        let mut at = Vec::with_capacity(len + 1);
        let mut n = 0;
        for i in 0..len {
            at.push(n);
            if flags.get(i).copied().unwrap_or(false) {
                n += 1;
            }
        }
        at.push(n);
        at
    };
    let row_at = prefix(keep_row, keep_row.len());
    let col_at = prefix(keep, in_width.max(keep.len()));
    let (new_rows, new_cols) = (
        row_at.last().copied().unwrap_or(0),
        col_at.last().copied().unwrap_or(0),
    );
    let mut sorted = spans;
    sorted.sort_by_key(|s| {
        (
            s.row,
            s.col,
            std::cmp::Reverse(s.rowspan.saturating_mul(s.colspan)),
            s.rowspan,
        )
    });
    let mut taken = vec![false; new_rows.saturating_mul(new_cols)];
    // Hostile files list huge, overlapping merges: the cells looked at are bounded by a multiple of the table.
    let mut work = 0usize;
    let max_work = new_rows
        .saturating_mul(new_cols)
        .saturating_mul(4)
        .saturating_add(4096);
    let mut out = Vec::new();
    sorted.dedup();
    for s in sorted {
        if work > max_work {
            // Too many refused merges: the rest are skipped unchecked, not trusted.
            break;
        }
        let (r1, c1) = (
            s.row.saturating_add(s.rowspan.max(1)).min(keep_row.len()),
            s.col.saturating_add(s.colspan.max(1)).min(col_at.len() - 1),
        );
        if s.row >= keep_row.len() || s.col >= col_at.len() - 1 {
            continue;
        }
        // Kept rows and columns inside the span: [a, b) in the new numbering.
        let (Some(&ra), Some(&rb), Some(&ca), Some(&cb)) = (
            row_at.get(s.row),
            row_at.get(r1),
            col_at.get(s.col),
            col_at.get(c1),
        ) else {
            continue;
        };
        if rb <= ra || cb <= ca || (rb - ra) * (cb - ca) < 2 {
            continue;
        }
        // Overlap check; only the cells looked at for a span that is refused are charged to the budget.
        let mut looked = 0usize;
        let mut free = true;
        'scan: for r in ra..rb {
            for c in ca..cb {
                looked += 1;
                if taken.get(r * new_cols + c) != Some(&false) {
                    free = false;
                    break 'scan;
                }
            }
        }
        if !free {
            work += looked;
            continue;
        }
        for r in ra..rb {
            for c in ca..cb {
                if let Some(t) = taken.get_mut(r * new_cols + c) {
                    *t = true;
                }
            }
        }
        out.push(Span {
            row: ra,
            col: ca,
            rowspan: rb - ra,
            colspan: cb - ca,
        });
    }
    out
}

impl Block {
    /// Merged cells laid out for a writer: for each cell of `rows`, `None` when a span covers it (do not write
    /// it), else the (rowspan, colspan) to write. Spans that reach past the table are cut, and with
    /// `header_rows` set a span that starts in the header is cut at its end (HTML row groups cannot be crossed).
    pub fn cell_spans(&self, clip_at_header: bool) -> Vec<Vec<Option<(usize, usize)>>> {
        let rows = self.rows.as_deref().unwrap_or_default();
        let mut grid: Vec<Vec<Option<(usize, usize)>>> =
            rows.iter().map(|r| vec![Some((1, 1)); r.len()]).collect();
        for s in &self.spans {
            let mut r1 = s.row.saturating_add(s.rowspan.max(1)).min(rows.len());
            if clip_at_header && s.row < self.header_rows {
                r1 = r1.min(self.header_rows);
            }
            let width = grid.get(s.row).map_or(0, Vec::len);
            let c1 = s.col.saturating_add(s.colspan.max(1)).min(width);
            if s.row >= r1 || s.col >= c1 {
                continue;
            }
            for r in s.row..r1 {
                for c in s.col..c1.min(grid.get(r).map_or(0, Vec::len)) {
                    if let Some(cell) = grid.get_mut(r).and_then(|row| row.get_mut(c)) {
                        *cell = None;
                    }
                }
            }
            if let Some(cell) = grid.get_mut(s.row).and_then(|row| row.get_mut(s.col)) {
                *cell = Some((r1 - s.row, c1 - s.col));
            }
        }
        grid
    }
}

/// One page: a Word document, a sheet or a slide.
#[derive(Clone, Debug)]
pub struct Page {
    /// 1-based page number (slide number for presentations).
    pub number: usize,
    /// Sheet name for workbooks.
    pub title: Option<String>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum DocKind {
    Docx,
    Xlsx,
    Pptx,
    Csv,
    Tsv,
    Html,
}

impl DocKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DocKind::Docx => "docx",
            DocKind::Xlsx => "xlsx",
            DocKind::Pptx => "pptx",
            DocKind::Csv => "csv",
            DocKind::Tsv => "tsv",
            DocKind::Html => "html",
        }
    }
}

/// An extracted document: an Office file, a delimited text table or an HTML page.
#[derive(Clone, Debug)]
pub struct Document {
    pub kind: DocKind,
    pub pages: Vec<Page>,
    /// Things the reader should know, such as cells cut off at the cell limit.
    pub warnings: Vec<String>,
}

impl Serialize for Block {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("type", self.kind.as_str())?;
        let text: std::borrow::Cow<str> = if self.text.is_empty() {
            self.lines_joined().into()
        } else {
            self.text.as_str().into()
        };
        m.serialize_entry("text", &text)?;
        m.serialize_entry("rtl", &self.rtl)?;
        if let Some(v) = self.level {
            m.serialize_entry("level", &v)?;
        }
        if let Some(v) = self.ordered {
            m.serialize_entry("ordered", &v)?;
        }
        if let Some(v) = &self.label {
            m.serialize_entry("label", v)?;
        }
        if let Some(v) = &self.rows {
            m.serialize_entry("rows", v)?;
        }
        if !self.spans.is_empty() {
            m.serialize_entry("spans", &self.spans)?;
        }
        if let Some(v) = &self.title {
            m.serialize_entry("title", v)?;
        }
        if let Some(v) = self.page {
            m.serialize_entry("page", &v)?;
        }
        if let Some(v) = &self.image {
            m.serialize_entry("image", v)?;
        }
        if let Some(v) = &self.alt {
            m.serialize_entry("alt", v)?;
        }
        if !self.marks.is_empty() {
            m.serialize_entry("marks", &self.marks)?;
        }
        if !self.cell_marks.is_empty() {
            m.serialize_entry("cell_marks", &self.cell_marks)?;
        }
        if let Some(e) = &self.extra {
            e.serialize_into(&mut m)?;
        }
        if !self.formulas.is_empty() {
            m.serialize_entry("formulas", &self.formulas)?;
        }
        if let Some(d) = &self.diagram {
            m.serialize_entry("diagram", d)?;
        }
        if let Some(c) = &self.chart {
            m.serialize_entry("chart", c)?;
        }
        m.end()
    }
}

impl Serialize for Page {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("page", &self.number)?;
        m.serialize_entry("title", &self.title)?;
        if self.blocks.iter().any(|b| b.comment().is_some()) {
            // Comments are a list of their own (the Markdown shows them as footnotes at the end).
            let blocks: Vec<&Block> = self
                .blocks
                .iter()
                .filter(|b| b.comment().is_none())
                .collect();
            m.serialize_entry("blocks", &blocks)?;
            let comments: Vec<&Comment> = self.blocks.iter().filter_map(Block::comment).collect();
            m.serialize_entry("comments", &comments)?;
        } else {
            m.serialize_entry("blocks", &self.blocks)?;
        }
        m.end()
    }
}

impl Serialize for Document {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("kind", self.kind.as_str())?;
        m.serialize_entry("pages", &self.pages)?;
        if !self.warnings.is_empty() {
            m.serialize_entry("warnings", &self.warnings)?;
        }
        m.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_keeps_the_six_digits_in_four_bytes() {
        for hex in ["000000", "FFFFFF", "FF0000", "00B050", "0070C0", "ABCDEF"] {
            let c = Rgb::parse(hex).unwrap();
            assert_eq!(c.to_string(), hex);
            assert_eq!(&*c.hex(), hex);
        }
        assert_eq!(Rgb::parse("ff00aa").unwrap().to_string(), "FF00AA");
        assert_eq!(Rgb::new(0x1234_5678).value(), 0x34_5678);
        for bad in ["", "FFF", "FFFFFFF", "GG0000", "#FF000"] {
            assert!(Rgb::parse(bad).is_none(), "{bad}");
        }
        assert_eq!(
            serde_json::to_string(&Rgb::new(0xC0)).unwrap(),
            "\"0000C0\""
        );
        assert_eq!(std::mem::size_of::<Option<Rgb>>(), 4);
        // A fill-only cell mark is small: two colours and one pointer past its position.
        assert!(std::mem::size_of::<CellMark>() <= 32);
    }

    fn rows(r: &[&[&str]]) -> Vec<Vec<String>> {
        r.iter()
            .map(|r| r.iter().map(ToString::to_string).collect())
            .collect()
    }

    fn sp(row: usize, col: usize, rowspan: usize, colspan: usize) -> Span {
        Span {
            row,
            col,
            rowspan,
            colspan,
        }
    }

    #[test]
    fn spans_shrink_with_dropped_rows_and_columns() {
        // Row 1 and column 2 are blank and go; the spans over them lose that row and column.
        let t = table_with_spans(
            rows(&[&["a", "", "", "d"], &["", "", "", ""], &["e", "f", "", "g"]]),
            vec![sp(0, 0, 3, 1), sp(0, 1, 1, 2), sp(0, 3, 3, 1)],
            None,
            1,
        )
        .unwrap();
        assert_eq!(t.rows.as_ref().unwrap()[0], ["a", "", "d"]);
        assert_eq!(t.spans, vec![sp(0, 0, 2, 1), sp(0, 2, 2, 1)]);
    }

    #[test]
    fn bad_spans_are_dropped() {
        let t = table_with_spans(
            rows(&[&["a", "b"], &["c", "d"]]),
            vec![
                sp(0, 0, 2, 2),
                sp(0, 1, 1, 1), // one cell
                sp(1, 1, 1, 2), // overlaps the first
                sp(5, 5, 2, 2), // outside
                sp(1, 0, 0, 0), // empty
            ],
            None,
            1,
        )
        .unwrap();
        assert_eq!(t.spans, vec![sp(0, 0, 2, 2)]);
    }

    #[test]
    fn a_merge_below_the_header_makes_those_rows_header_rows() {
        let t = table_with_spans(
            rows(&[
                &["a", "b"],
                &["", "c"],
                &["1", "2"],
                &["3", "4"],
                &["5", "6"],
            ]),
            vec![sp(0, 0, 2, 1)],
            None,
            1,
        )
        .unwrap();
        assert_eq!(t.header_rows, 2);
    }

    #[test]
    fn huge_overlapping_spans_are_cheap() {
        let r = vec![vec!["x".to_string(); 200]; 200];
        let spans: Vec<Span> = (0..200_000).map(|_| sp(0, 0, 200, 200)).collect();
        let t = table_with_spans(r, spans, None, 1).unwrap();
        assert_eq!(t.spans.len(), 1);
    }

    #[test]
    fn cell_spans_marks_covered_cells() {
        let t = table_with_spans(
            rows(&[&["a", "", "b"], &["", "", "c"], &["f", "g", "h"]]),
            vec![sp(0, 0, 2, 2)],
            None,
            0,
        )
        .unwrap();
        assert_eq!(
            t.cell_spans(false),
            vec![
                vec![Some((2, 2)), None, Some((1, 1))],
                vec![None, None, Some((1, 1))],
                vec![Some((1, 1)), Some((1, 1)), Some((1, 1))],
            ]
        );
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;

    #[test]
    fn a_label_merged_down_most_of_the_table_does_not_extend_the_header() {
        let rows: Vec<Vec<String>> = (0..4)
            .map(|i| vec![format!("a{i}"), format!("b{i}")])
            .collect();
        let span = Span {
            row: 0,
            col: 0,
            rowspan: 4,
            colspan: 1,
        };
        let t = table_with_spans(rows, vec![span], None, 1).unwrap();
        assert_eq!(t.header_rows, 1);
    }

    #[test]
    fn real_spans_after_a_refused_flood_still_count() {
        let rows = vec![vec!["x".to_string(); 6]; 6];
        let mut spans = vec![Span {
            row: 0,
            col: 0,
            rowspan: 6,
            colspan: 6,
        }];
        spans.push(Span {
            row: 3,
            col: 3,
            rowspan: 2,
            colspan: 2,
        });
        let t = table_with_spans(rows, spans, None, 1).unwrap();
        assert_eq!(t.spans.len(), 1);
    }
}
