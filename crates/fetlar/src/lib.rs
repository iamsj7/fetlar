//! Exact text and structure from Word, Excel and PowerPoint files (DOCX, XLSX, PPTX and their macro and
//! template variants, and Excel 97-2003 XLS), with no rendering and no OCR. CSV, TSV and HTML files are read into the
//! same [`Document`].
//!
//! ```no_run
//! let doc = fetlar::read_path("report.docx", &fetlar::Options::default()).unwrap();
//! println!("{}", doc.to_markdown(&fetlar::RenderOptions::default()));
//! ```
//!
//! Untrusted input is expected: XML is parsed without DTDs or entity expansion, zip parts are bounded in
//! count and expanded size before anything is read, and nesting, cells and pages are capped (see [`Limits`]).

pub mod cells;
mod chart;
mod diagram;
pub mod diff;
mod docx;
mod docx_body;
pub mod edit;
mod error;
mod html;
mod images;
mod input;
mod lists;
mod marks;
mod math;
mod model;
pub mod normalize;
pub mod numfmt;
mod pkg;
mod pptx;
mod pptx_marks;
pub mod preview;
pub mod render;
mod render_marks;
pub mod template;
mod util;
pub mod write;
mod xls;
mod xlsx;
mod xml;

pub use error::{Error, Result};
pub use input::InputFormat;
pub use marks::{color_label, color_name};
pub use model::{
    AnimStep, Block, CellMark, CellMore, Change, ChangeKind, ChartInfo, Comment, DEdge, DNode,
    Diagram, DiagramKind, DiagramMode, DiagramSource, DocKind, Document, Extra, Found, GanttTask,
    Kind, Lane, Media, Page, Rgb, RgbHex, Role, Span, TextMark,
};
pub use normalize::Normalize;
pub use pkg::{unpacked_size, unpacked_xml_sizes};
pub use render::MdTables;

use pkg::{parse_xml, Package, P, S, W};

/// Safety limits for untrusted files.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Total expanded size of all parts.
    pub max_uncompressed_mb: u64,
    /// Number of parts in the zip.
    pub max_entries: u64,
    /// Non-empty cells in a workbook.
    pub max_cells: u64,
    /// Slides in a presentation or sheets in a workbook.
    pub max_pages: u64,
    /// Word content nested deeper than this (tables in tables, text boxes) is returned as plain paragraphs.
    pub max_nesting: usize,
    /// Excel with `Options::formulas`: the formula text kept per workbook, in MiB (shared formulas count once
    /// per cell they are expanded to). Formulas past it are left out, with a warning.
    pub max_formula_mb: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_uncompressed_mb: 512,
            max_entries: 20_000,
            max_cells: 2_000_000,
            max_pages: 1_000,
            max_nesting: 64,
            max_formula_mb: 64,
        }
    }
}

/// What to extract.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub limits: Limits,
    /// List embedded pictures as `image` blocks (their part names), e.g. to OCR them separately.
    pub images: bool,
    /// At most this many distinct pictures are listed.
    pub max_images: usize,
    /// Include PowerPoint speaker notes (as `note` blocks).
    pub notes: bool,
    /// Include the PowerPoint slide numbers and dates a slide shows (on by default). Footers are always read.
    pub slide_numbers: bool,
    /// Include what the author hid: hidden slides, hidden sheets, rows and columns, and hidden text in
    /// Word. Deleted tracked changes and comments are left out either way.
    pub hidden: bool,
    /// Give up with [`Error::Timeout`] once this instant has passed. The clock is checked between zip
    /// entries and parts and every few hundred rows, cells, paragraphs, runs or shapes, so the read stops
    /// shortly after the deadline rather than exactly at it. `None` (the default) means no time limit.
    pub deadline: Option<std::time::Instant>,
    /// Read the sheets of a large workbook on several threads (rayon's global pool, or the pool the call
    /// runs in). The result is the same either way; `false` keeps the read on the calling thread. Needs the
    /// `parallel` feature (on by default).
    pub parallel: bool,
    /// Keep what formatting and annotations say: highlight, text colour and shading, bold and italic, cell
    /// fills and colours (Word tables, Excel), comments and notes, tracked insertions and deletions,
    /// conditional formatting results, data validation lists, hyperlink targets, picture alternative text and
    /// equations as linear text. Off by default: the output is then exactly what it was before this option.
    pub marks: bool,
    /// Excel: keep each formula (as the formula bar shows it) next to its cached value, in
    /// [`Block::formulas`](model::Block). Off by default: the output is then exactly what it was before.
    pub formulas: bool,
    /// Read flowcharts, connector diagrams and SmartArt as steps and links (default `On`).
    pub diagrams: DiagramMode,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            limits: Limits::default(),
            images: false,
            max_images: 200,
            notes: true,
            slide_numbers: true,
            hidden: false,
            deadline: None,
            parallel: true,
            marks: false,
            formulas: false,
            diagrams: DiagramMode::On,
        }
    }
}

/// How to render markdown or text.
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderOptions {
    pub normalize: Normalize,
    pub md_tables: MdTables,
    /// Show each Excel formula after the cell's value (`3 ⟨=SUM(A1:B1)⟩`); needs `Options::formulas`.
    pub formulas: bool,
}

/// The text form of a diagram: numbered steps with `→ n` links (`◇` decisions, `≈` links found by position,
/// `—` undirected links), or a nested list for a hierarchy. Node ids are taken to be in reading order.
pub fn diagram_lines(d: &Diagram, rtl: bool) -> Vec<String> {
    diagram::render::lines(d, rtl)
}

/// Read an Office, CSV/TSV or HTML file from disk. The extension helps to tell text formats apart.
pub fn read_path(path: impl AsRef<std::path::Path>, opts: &Options) -> Result<Document> {
    let data =
        std::fs::read(path.as_ref()).map_err(|e| error::io_error(path.as_ref().display(), &e))?;
    read_with_hint(data, InputFormat::from_path(path.as_ref()), opts)
}

/// Read an Office, CSV/TSV or HTML file from memory. Office files are told by their contents; text formats
/// by byte order marks, `<!doctype html>` / `<html>` and a consistent delimiter (`,` `;` tab `|`).
pub fn read_bytes(data: Vec<u8>, opts: &Options) -> Result<Document> {
    read_with_hint(data, None, opts)
}

/// Read a CSV/TSV or HTML file from memory when its format is known (for example from a file name or a
/// content type). Office files are still told by their contents, whatever `format` says.
pub fn read_bytes_as(data: Vec<u8>, format: InputFormat, opts: &Options) -> Result<Document> {
    read_with_hint(data, Some(format), opts)
}

/// Like [`read_bytes_as`] (or [`read_bytes`] when `format` is `None`), but a PowerPoint file is read only
/// for the slides numbered in `slides` (1-based, inclusive ranges); other kinds of file are read whole, so
/// the caller still filters the pages. The slides that are read come out exactly as in a full read.
pub fn read_bytes_pages(
    data: Vec<u8>,
    format: Option<InputFormat>,
    opts: &Options,
    slides: &[(usize, usize)],
) -> Result<Document> {
    read_with_pages(data, format, opts, Some(slides))
}

fn read_with_hint(data: Vec<u8>, hint: Option<InputFormat>, opts: &Options) -> Result<Document> {
    read_with_pages(data, hint, opts, None)
}

fn read_with_pages(
    data: Vec<u8>,
    hint: Option<InputFormat>,
    opts: &Options,
    slides: Option<&[(usize, usize)]>,
) -> Result<Document> {
    if data.starts_with(&xls::CFB_MAGIC) {
        // An OLE container: an Excel 97-2003 workbook is read, other legacy and protected files refused.
        return match xls::open(data, opts)? {
            xls::Container::Workbook(stream) => xls::read(&stream, opts),
            xls::Container::Refused(why) => Err(Error::Invalid(why.into())),
        };
    }
    // Not a zip package: a text format when it reads as one, else the Office error below.
    if !data.starts_with(b"PK") {
        // A zip behind junk (which `Package::open` can recover) is tried as Office first, even when the
        // file name says CSV or HTML.
        if hint.is_some() && input::has_zip_signature(&data) {
            if let Ok(doc) = read_office(data.clone(), opts, slides) {
                return Ok(doc);
            }
        }
        if let Some(doc) = input::read(&data, hint, opts)? {
            return Ok(doc);
        }
    }
    read_office(data, opts, slides)
}

/// Word main parts at least this large are read in pieces.
const CUT_MIN_BYTES: usize = 1 << 20;

/// A Word document's pages with its body read in pieces. The part is cut on another thread while the pieces
/// found so far are read (one thread when `opts.parallel` is off).
fn read_docx_cut(
    pkg: &Package,
    main: &str,
    src: &str,
    opts: &Options,
    mut images: images::Images,
) -> Result<Vec<Page>> {
    let read = |msgs: &mut dyn Iterator<Item = docx_body::Msg>, images: &mut images::Images| {
        docx::Docx::new(pkg, main, images, opts.hidden, opts.marks)?
            .with_diagrams(opts.diagrams)
            .pages_cut(src, msgs)
    };
    let over_time = || pkg.over_time();
    let at_once = |images: &mut images::Images| {
        let msgs = docx_body::cut(src, &over_time)
            .ok_or_else(|| Error::Invalid("DOCX body could not be cut".into()))?;
        read(&mut msgs.into_iter(), images)
    };
    if !opts.parallel {
        return at_once(&mut images);
    }
    std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        let cutter = std::thread::Builder::new().spawn_scoped(s, move || {
            // Stops when the reader is gone; a part that can't be cut ends without `Msg::End`.
            docx_body::scan(src, &over_time, &mut |m| tx.send(m).is_ok());
        });
        match cutter {
            Ok(_) => read(&mut rx.into_iter(), &mut images),
            // No thread to be had: cut first, then read.
            Err(_) => at_once(&mut images),
        }
    })
}

pub(crate) fn read_with_cells_inner(
    data: Vec<u8>,
    format: Option<InputFormat>,
    opts: &Options,
) -> Result<(Document, Option<Vec<cells::SheetCells>>)> {
    if data.starts_with(b"PK") && !opts.marks {
        let mut cells = None;
        let doc = read_office_with(data, opts, None, Some(&mut cells), CUT_MIN_BYTES)?;
        return Ok((doc, cells));
    }
    Ok((read_with_pages(data, format, opts, None)?, None))
}

fn read_office(
    data: Vec<u8>,
    opts: &Options,
    slides: Option<&[(usize, usize)]>,
) -> Result<Document> {
    read_office_with(data, opts, slides, None, CUT_MIN_BYTES)
}

/// [`read_office`], with Word main parts of `cut_min` bytes or more read in pieces.
#[cfg(test)]
fn read_office_cut_at(data: Vec<u8>, opts: &Options, cut_min: usize) -> Result<Document> {
    read_office_with(data, opts, None, None, cut_min)
}

/// `cells`, when given, is set to the cells of a workbook (see [`cells::read_with_cells`]).
fn read_office_with(
    data: Vec<u8>,
    opts: &Options,
    slides: Option<&[(usize, usize)]>,
    cells: Option<&mut Option<Vec<cells::SheetCells>>>,
    cut_min: usize,
) -> Result<Document> {
    let pkg = Package::open(data, opts.limits, opts.deadline)?;
    let main = pkg
        .rel_of_type("", "officeDocument")?
        .ok_or_else(|| Error::Invalid("Not an Office document (no main part)".into()))?;
    if !pkg.has(&main) {
        return Err(Error::Invalid(
            "The Office file is damaged: its main document part is missing".into(),
        ));
    }
    let src = pkg.text(&main)?;
    let new_images = || {
        let mut images = images::Images::new(opts.images, opts.max_images);
        images.marks = opts.marks;
        images
    };
    // A large Word body is read in pieces (a DOM of the whole part takes many times its size). Any failure but
    // the time limit reads it again below as a whole part, which gives the same blocks and says what is wrong
    // exactly as before.
    if src.len() >= cut_min && docx_body::root_is_document(&src) {
        match read_docx_cut(&pkg, &main, &src, opts, new_images()) {
            Ok(pages) => {
                if pkg.expired() {
                    return Err(error::timeout());
                }
                return Ok(Document {
                    kind: DocKind::Docx,
                    pages,
                    warnings: Vec::new(),
                });
            }
            Err(e @ Error::Timeout(_)) => return Err(e),
            Err(_) => {}
        }
    }
    // The main part is parsed once here and handed to the reader for its kind.
    let doc = parse_xml(&src)?;
    let tn = doc.root_element().tag_name();
    let mut images = new_images();
    let mut warnings = Vec::new();
    let (kind, pages) = match (tn.namespace().unwrap_or(""), tn.name()) {
        (W, "document") => (
            DocKind::Docx,
            docx::Docx::new(&pkg, &main, &mut images, opts.hidden, opts.marks)?
                .with_diagrams(opts.diagrams)
                .pages(&doc)?,
        ),
        (P, "presentation") => (DocKind::Pptx, {
            let p = pptx::Pptx::new(&pkg, &main, &mut images, opts);
            match slides {
                Some(r) => p.only_pages(r, opts),
                None => p,
            }
            .pages(&doc)?
        }),
        (S, "workbook") => {
            let mut x = xlsx::Xlsx::new(&pkg, &main, opts.parallel, opts.hidden)?
                .with_marks(opts.marks)
                .with_formulas(opts.formulas)
                .with_diagrams(opts.diagrams);
            let (pages, w) = match cells {
                Some(out) => {
                    x = x.with_cell_tee();
                    let (pages, w, found) = x.pages_with_cells(&doc)?;
                    *out = found;
                    (pages, w)
                }
                None => x.pages(&doc)?,
            };
            warnings = w;
            (DocKind::Xlsx, pages)
        }
        _ => return Err(Error::Invalid("Unsupported Office document type".into())),
    };
    // The parsers stop early once the deadline passes; what they produced by then is incomplete.
    if pkg.expired() {
        return Err(error::timeout());
    }
    Ok(Document {
        kind,
        pages,
        warnings,
    })
}

impl Document {
    /// Markdown: pages separated by `---`.
    pub fn to_markdown(&self, o: &RenderOptions) -> String {
        let mut out = render::Out::string();
        self.markdown_out(&mut out, o);
        out.finish().unwrap_or_default()
    }

    /// [`to_markdown`](Self::to_markdown), written to `w` as it is produced (the same bytes, without the
    /// whole text in memory). `w` is not flushed.
    pub fn write_markdown(
        &self,
        o: &RenderOptions,
        w: &mut dyn std::io::Write,
    ) -> std::io::Result<()> {
        let mut out = render::Out::writer(w);
        self.markdown_out(&mut out, o);
        out.finish().map(drop)
    }

    fn markdown_out(&self, out: &mut render::Out, o: &RenderOptions) {
        render_marks::reset_budget();
        for (i, p) in self.pages.iter().enumerate() {
            if i > 0 {
                out.push_str("\n\n---\n\n");
            }
            render::markdown_into(
                out,
                &render::with_formulas(&p.blocks, o.formulas),
                o.normalize,
                o.md_tables,
                None,
            );
        }
    }

    /// Plain text: pages separated by form feeds.
    pub fn to_text(&self, o: &RenderOptions) -> String {
        let mut out = render::Out::string();
        self.text_out(&mut out, o);
        out.finish().unwrap_or_default()
    }

    /// [`to_text`](Self::to_text), written to `w` as it is produced. `w` is not flushed.
    pub fn write_text(&self, o: &RenderOptions, w: &mut dyn std::io::Write) -> std::io::Result<()> {
        let mut out = render::Out::writer(w);
        self.text_out(&mut out, o);
        out.finish().map(drop)
    }

    fn text_out(&self, out: &mut render::Out, o: &RenderOptions) {
        for (i, p) in self.pages.iter().enumerate() {
            if i > 0 {
                out.push('\x0c');
            }
            render::text_into(
                out,
                &render::with_formulas(&p.blocks, o.formulas),
                o.normalize,
                None,
            );
        }
    }

    /// A Word file (.docx) with this document's headings, lists, tables and text, right-to-left text
    /// included; see [`write::docx::from_document`].
    pub fn to_docx(&self, o: &write::docx::DocxOptions) -> Result<Vec<u8>> {
        write::docx::from_document(self, o)
    }

    /// An Excel workbook (.xlsx): a sheet for every page, tables as rows; see
    /// [`write::xlsx::from_document`].
    pub fn to_xlsx(&self, o: &write::xlsx::XlsxOptions) -> Result<Vec<u8>> {
        write::xlsx::from_document(self, o)
    }

    /// A self-contained HTML page for previews (see [`preview`]): every text escaped, no scripts, about
    /// `max_bytes` at most; the bool says whether the page was cut short.
    pub fn to_html(&self, title: &str, max_bytes: usize) -> (String, bool) {
        let r = preview::render(self, title, max_bytes);
        (r.html, r.truncated)
    }

    /// JSON: `{"kind": ..., "pages": [{"page", "title", "blocks": [...]}]}`.
    pub fn to_json(&self, pretty: bool) -> String {
        if pretty {
            serde_json::to_string_pretty(self).unwrap_or_default()
        } else {
            serde_json::to_string(self).unwrap_or_default()
        }
    }

    /// [`to_json`](Self::to_json), serialized straight to `w` (the same bytes). Give a buffered writer;
    /// `w` is not flushed.
    pub fn write_json<W: std::io::Write>(&self, pretty: bool, w: W) -> std::io::Result<()> {
        let r = if pretty {
            serde_json::to_writer_pretty(w, self)
        } else {
            serde_json::to_writer(w, self)
        };
        r.map_err(std::io::Error::from)
    }
}

#[cfg(test)]
mod cut_tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;

    /// Every Word fixture read in pieces (on one thread and on two) gives exactly what the whole part gives.
    #[test]
    fn word_bodies_read_in_pieces_match_the_whole_part() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut n = 0;
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.extension().and_then(|x| x.to_str()) != Some("docx") {
                continue;
            }
            let data = std::fs::read(&path).unwrap();
            for (marks, hidden) in [(false, false), (true, true)] {
                let whole_opts = Options {
                    marks,
                    hidden,
                    images: true,
                    ..Options::default()
                };
                let whole = read_office_cut_at(data.clone(), &whole_opts, usize::MAX).unwrap();
                for parallel in [false, true] {
                    let opts = Options {
                        parallel,
                        ..whole_opts
                    };
                    // The pieces are really what is read (not the whole part after a failed cut).
                    let pkg = Package::open(data.clone(), opts.limits, None).unwrap();
                    let main = pkg.rel_of_type("", "officeDocument").unwrap().unwrap();
                    let src = pkg.text(&main).unwrap();
                    let mut images = images::Images::new(opts.images, opts.max_images);
                    images.marks = opts.marks;
                    let pages = read_docx_cut(&pkg, &main, &src, &opts, images)
                        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                    let cut = Document {
                        kind: DocKind::Docx,
                        pages,
                        warnings: Vec::new(),
                    };
                    let ro = RenderOptions::default();
                    assert_eq!(cut.to_json(true), whole.to_json(true), "{}", path.display());
                    assert_eq!(cut.to_markdown(&ro), whole.to_markdown(&ro));
                    assert_eq!(cut.to_text(&ro), whole.to_text(&ro));
                    assert_eq!(
                        read_office_cut_at(data.clone(), &opts, 0)
                            .unwrap()
                            .to_json(true),
                        whole.to_json(true)
                    );
                }
            }
            n += 1;
        }
        assert!(n >= 4, "Word fixtures missing");
    }
}
