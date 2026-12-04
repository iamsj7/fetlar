//! fetlar: Word, Excel and PowerPoint files to markdown, text or JSON.

mod batch;
mod diff;
mod edit;
mod fill;
mod hint;
mod index;
mod index_ext;
mod mcp;
mod mcp_cache;
mod mcp_diff;
mod mcp_edit;
mod mcp_fill;
mod mcp_formula;
mod mcp_write;
mod update;
mod write;
#[cfg(unix)]
mod write_strict;

/// mimalloc instead of the system allocator: Office files make millions of small strings, and the system
/// allocators (musl's in particular) are slow at that. The library itself leaves the allocator to its users.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use clap::{Parser, ValueEnum};
use fetlar::{MdTables, Normalize, Options, RenderOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, ValueEnum)]
enum To {
    Markdown,
    Md,
    Text,
    Txt,
    Json,
    Docx,
    Xlsx,
    Html,
}

#[derive(Clone, Copy, ValueEnum)]
enum Tables {
    Auto,
    Pipe,
    Html,
}

#[derive(Clone, Copy, ValueEnum)]
enum DiagramsArg {
    On,
    Strict,
    All,
}

#[derive(Clone, Copy, ValueEnum)]
enum Norm {
    None,
    Llm,
    Search,
}

/// Credit line at the end of `--help`.
const CREDIT: &str = concat!(
    "Exit codes: 0 success, 65 the file can't be read, 66 the input can't be opened, 74 the output can't be \
     written, 75 over a safety limit (size, parts) or --timeout. Several inputs: 0 when every file was \
     converted, otherwise the code of the first input (in the order given) that failed; each failure is \
     reported on stderr.\n\n",
    "FETLAR_THREADS=N limits the threads used (1: one file and one sheet at a time).\n\n",
    "Fetlar ",
    env!("CARGO_PKG_VERSION"),
    " by Shaik Jaleel · Apache-2.0 · https://fetlar.dev\n\nWrite a CSV, Excel or Word file: `fetlar write INPUT.json -o OUT.csv` (see `fetlar write --help`; `fetlar write --format docx` prints the input format). Fill a Word or Excel template: `fetlar fill TEMPLATE.docx DATA.json -o OUT.docx` (see `fetlar fill --help`). Edit a file in place: `fetlar edit FILE --replace OLD NEW -o OUT` (see `fetlar edit --help`). To read a file named `write`, use `fetlar -- write`.\n\nUpdate Fetlar: `fetlar update` (see `fetlar update --help`; Fetlar never checks for updates by itself).\n\nSearch your files offline: `fetlar index add FOLDER`, then `fetlar search WORDS` (see `fetlar index --help`).\n\nFor AI agents: `fetlar mcp` runs an MCP server (tools: read_office_file, describe_office_file, write_office_file, describe_write_format, fill_office_template, edit_office_file, search_office_files, index_status, index_add_folder, compare_office_files)."
);

/// `--version` (long form); `-V` stays the short `fetlar <version>` for scripts.
const LONG_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    "\nCopyright 2026 Shaik Jaleel\nLicensed under the Apache License, Version 2.0\nhttps://fetlar.dev · https://github.com/iamsj7/fetlar"
);

/// Exact text and structure from Word, Excel and PowerPoint files: headings, real list numbers, tables,
/// footnotes, charts, speaker notes. No rendering, no OCR.
#[derive(Parser)]
#[command(
    name = "fetlar",
    version,
    long_version = LONG_VERSION,
    about,
    long_about = None,
    after_help = CREDIT
)]
struct Cli {
    /// Input file (.docx .xlsx .pptx and macro/template variants, .xls, .csv .tsv .html); `-` reads stdin. Several files or a
    /// folder convert in one go (on all cores) into the folder given with -o
    #[arg(required = true, value_name = "INPUT")]
    inputs: Vec<String>,

    /// Output format: markdown, text, json, html (a self-contained preview page, long tables cut), or a Word (docx) or Excel (xlsx) file of what was read (needs -o)
    #[arg(short = 't', long = "to", value_enum, default_value = "markdown")]
    to: To,

    /// Write to this file instead of stdout. With several inputs or a folder: the folder to write into
    /// (created if needed), one file per input named after it (report.docx -> report.md)
    #[arg(short, long)]
    output: Option<String>,

    /// Markdown tables: pipe tables, HTML tables, or auto (HTML for right-to-left tables and tables with merged cells)
    #[arg(long, value_enum, default_value = "auto")]
    md_tables: Tables,

    /// Normalize text for LLMs (llm) or search indexes (search); never changes the structure
    #[arg(long, value_enum, default_value = "none")]
    normalize: Norm,

    /// List embedded pictures as image blocks (JSON) with their part names
    #[arg(long)]
    images: bool,

    /// Leave out PowerPoint speaker notes
    #[arg(long)]
    no_notes: bool,

    /// Leave out the slide numbers and dates PowerPoint slides show (read by default; footers are always read)
    #[arg(long)]
    no_slide_numbers: bool,

    /// Slide numbers are read by default now; kept so older scripts still run
    #[arg(long, hide = true)]
    slide_numbers: bool,

    /// Include what the author hid: hidden slides, sheets, rows, columns and Word hidden text
    #[arg(long)]
    hidden: bool,

    /// Show what formatting and annotations say: highlight, text colour and bold in Word, cell fills and colours in
    /// Word and Excel, comments and notes, tracked insertions and deletions, conditional formatting, dropdown
    /// lists, link targets, picture alt text, equations as text. Markdown gets inline HTML (<mark>, <ins>, <del>)
    /// and [fill:FF0000 red] markers; JSON gets "marks", "cell_marks" and "comments"
    #[arg(long)]
    marks: bool,

    /// Excel: show each cell's formula after its value, `3 ⟨=SUM(A1:B1)⟩`; JSON gets a "formulas" list on each
    /// table (shared formulas expanded, array formulas in braces). Old .xls formulas are not read
    #[arg(long)]
    formulas: bool,
    /// Read flowcharts, connector diagrams and SmartArt as steps and links (on by default); strict: only links the
    /// file states or that touch; all: also links found by position even when unsure
    #[arg(
        long,
        value_enum,
        value_name = "MODE",
        default_value = "on",
        conflicts_with = "no_diagrams"
    )]
    diagrams: DiagramsArg,

    /// Leave diagrams as scattered text, as before 0.7.1
    #[arg(long)]
    no_diagrams: bool,

    /// Excel: read at most this many non-empty cells (the rest is cut off, with a note saying so)
    #[arg(long, value_name = "N", default_value_t = 2_000_000)]
    max_cells: u64,

    /// Give up after this many seconds (exit code 75); no limit by default
    #[arg(long, value_name = "SECS", value_parser = clap::value_parser!(u64).range(1..))]
    timeout: Option<u64>,

    /// Compact JSON (one line)
    #[arg(long)]
    compact: bool,
}

fn main() -> ExitCode {
    configure_threads();
    // Windows: remove the program file a previous `fetlar update` moved aside (no network, no other effect).
    update::cleanup_stale();
    // `fetlar mcp` serves the Model Context Protocol on stdin/stdout instead of converting one file. The
    // server runs each tool call in a child process started with the internal `__mcp-call` argument.
    let first = std::env::args_os().nth(1);
    let mode = match first.as_deref().and_then(std::ffi::OsStr::to_str) {
        // `fetlar write ...` writes a file. A regular file literally named `write` in the current folder is
        // still read, as before (with a hint on stderr); `fetlar -- write` and `fetlar ./write` always read.
        Some("write") => {
            let rest: Vec<std::ffi::OsString> = std::env::args_os().skip(2).collect();
            let file = std::path::Path::new("write").is_file();
            if file && !write::is_write_call(&rest) {
                eprintln!(
                    "fetlar: reading the file named `write` (to write a file, give an input and -o, or run `fetlar write` from another folder)"
                );
                Mode::Cli(Box::new(Cli::parse()))
            } else {
                if file {
                    eprintln!("fetlar: writing; to read the file named `write` here, use `fetlar -- write` or `fetlar ./write`");
                }
                Mode::Write(rest)
            }
        }
        // `fetlar fill TEMPLATE DATA.json -o OUT` fills a Word or Excel template. A regular file named `fill`
        // in the current folder is still read when the arguments do not look like a fill call.
        Some("fill")
            if !std::path::Path::new("fill").is_file()
                || fill::is_fill_call(&std::env::args_os().skip(2).collect::<Vec<_>>()) =>
        {
            Mode::Fill(std::env::args_os().skip(2).collect())
        }
        // `fetlar diff OLD NEW` compares two files; a file named `diff` is still read unless two files are given.
        Some("diff")
            if !std::path::Path::new("diff").is_file()
                || diff::is_diff_call(&std::env::args_os().skip(2).collect::<Vec<_>>()) =>
        {
            Mode::Diff(std::env::args_os().skip(2).collect())
        }
        // `fetlar edit FILE --replace OLD NEW -o OUT` changes a Word, Excel or PowerPoint file in place. A file
        // named `edit` in the current folder is still read unless the arguments look like an edit call.
        Some("edit")
            if !std::path::Path::new("edit").is_file()
                || edit::is_edit_call(&std::env::args_os().skip(2).collect::<Vec<_>>()) =>
        {
            Mode::Edit(std::env::args_os().skip(2).collect())
        }
        // `fetlar update` replaces this program with a newer version (the only command that uses the network).
        // A file named `update` in the current folder is still read unless an update flag is given.
        Some("update")
            if !std::path::Path::new("update").is_file()
                || std::env::args_os().skip(2).any(|a| {
                    matches!(
                        a.to_str(),
                        Some("--check" | "--force" | "--help" | "-h" | "--version")
                    ) || a.to_str().is_some_and(|t| t.starts_with("--version="))
                }) =>
        {
            Mode::Update(std::env::args_os().skip(2).collect())
        }
        // `fetlar index ...` and `fetlar search ...` keep a local full-text index; a file named `index` or
        // `search` is still read when the arguments are not those of the command.
        Some("index")
            if index::is_index_call(&std::env::args_os().skip(2).collect::<Vec<_>>())
                || !std::path::Path::new("index").is_file() =>
        {
            Mode::Index(std::env::args_os().skip(2).collect())
        }
        Some("search")
            if index::is_search_call(&std::env::args_os().skip(2).collect::<Vec<_>>())
                || !std::path::Path::new("search").is_file() =>
        {
            Mode::Search(std::env::args_os().skip(2).collect())
        }
        Some("mcp") if std::env::args_os().count() == 2 => Mode::Mcp,
        Some("mcp")
            if std::env::args_os().count() == 3
                && matches!(
                    std::env::args_os()
                        .nth(2)
                        .as_deref()
                        .and_then(std::ffi::OsStr::to_str),
                    Some("--help" | "-h")
                ) =>
        {
            Mode::McpHelp
        }
        Some(mcp::CHILD_ARG) if std::env::args_os().count() == 2 => Mode::McpCall,
        _ => Mode::Cli(Box::new(Cli::parse())),
    };
    // Deeply nested documents recurse; give the parser a generous stack.
    let worker = std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(move || match mode {
            Mode::Cli(cli) => run(*cli),
            Mode::Mcp => mcp::serve(),
            Mode::McpCall => mcp::child(),
            Mode::McpHelp => mcp::help(),
            Mode::Write(args) => write::run(args),
            Mode::Fill(args) => fill::run(args),
            Mode::Diff(args) => diff::run(args),
            Mode::Edit(args) => edit::run(args),
            Mode::Update(args) => update::run(args),
            Mode::Index(args) => index::run_index(args),
            Mode::Search(args) => index::run_search(args),
        });
    match worker.map(|h| h.join()) {
        Ok(Ok(code)) => code,
        _ => {
            eprintln!("fetlar: internal error");
            ExitCode::from(70)
        }
    }
}

/// Environment variable: how many threads to use (a whole number, at least 1). Unset: all cores.
const THREADS_ENV: &str = "FETLAR_THREADS";

/// Whether large workbooks are read a sheet per thread (`FETLAR_THREADS=1` turns that off).
static PARALLEL: AtomicBool = AtomicBool::new(true);

/// `FETLAR_THREADS`: the size of the thread pool; 1 reads everything on one thread. Ignored unless it is a
/// whole number of at least 1.
fn configure_threads() {
    let Some(n) = std::env::var(THREADS_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n >= 1)
    else {
        return;
    };
    PARALLEL.store(n > 1, Ordering::Relaxed);
    // Only fails when the pool already exists, which cannot happen this early.
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(n)
        .build_global();
}

/// Library options for a read: parallel sheets unless `FETLAR_THREADS=1`.
pub(crate) fn base_options() -> Options {
    Options {
        parallel: PARALLEL.load(Ordering::Relaxed),
        ..Options::default()
    }
}

/// Stack size of the threads that read documents (deeply nested documents recurse).
const STACK_SIZE: usize = 256 * 1024 * 1024;

enum Mode {
    Cli(Box<Cli>),
    Mcp,
    McpCall,
    McpHelp,
    Write(Vec<std::ffi::OsString>),
    Fill(Vec<std::ffi::OsString>),
    Diff(Vec<std::ffi::OsString>),
    Edit(Vec<std::ffi::OsString>),
    Update(Vec<std::ffi::OsString>),
    Index(Vec<std::ffi::OsString>),
    Search(Vec<std::ffi::OsString>),
}

/// What to do with each file: the options that apply to every input.
pub(crate) struct Job {
    to: To,
    compact: bool,
    images: bool,
    notes: bool,
    slide_numbers: bool,
    hidden: bool,
    marks: bool,
    formulas: bool,
    diagrams: fetlar::DiagramMode,
    max_cells: u64,
    timeout: Option<u64>,
    render: RenderOptions,
}

impl Job {
    fn new(cli: &Cli) -> Job {
        Job {
            to: cli.to,
            compact: cli.compact,
            images: cli.images,
            notes: !cli.no_notes,
            slide_numbers: !cli.no_slide_numbers,
            hidden: cli.hidden,
            marks: cli.marks,
            formulas: cli.formulas,
            diagrams: if cli.no_diagrams {
                fetlar::DiagramMode::Off
            } else {
                match cli.diagrams {
                    DiagramsArg::On => fetlar::DiagramMode::On,
                    DiagramsArg::Strict => fetlar::DiagramMode::Strict,
                    DiagramsArg::All => fetlar::DiagramMode::All,
                }
            },
            max_cells: cli.max_cells,
            timeout: cli.timeout,
            render: RenderOptions {
                normalize: match cli.normalize {
                    Norm::None => Normalize::None,
                    Norm::Llm => Normalize::Llm,
                    Norm::Search => Normalize::Search,
                },
                md_tables: match cli.md_tables {
                    Tables::Auto => MdTables::Auto,
                    Tables::Pipe => MdTables::Pipe,
                    Tables::Html => MdTables::Html,
                },
                formulas: cli.formulas,
            },
        }
    }

    /// Whether the output is a file format (Word, Excel) rather than text.
    pub(crate) fn binary(&self) -> bool {
        matches!(self.to, To::Docx | To::Xlsx)
    }

    /// File name extension of the output format.
    fn extension(&self) -> &'static str {
        match self.to {
            To::Markdown | To::Md => "md",
            To::Text | To::Txt => "txt",
            To::Json => "json",
            To::Docx => "docx",
            To::Xlsx => "xlsx",
            To::Html => "html",
        }
    }

    /// Read a file's bytes and render them: the output (Markdown, text and JSON are written later, as they are
    /// produced) and the warnings, or the exit code and the message for an unreadable file. The time limit
    /// starts now.
    fn convert(
        &self,
        data: Vec<u8>,
        format: Option<fetlar::InputFormat>,
        name: &str,
    ) -> Result<(Rendered, Vec<String>), (u8, String)> {
        let mut opts = Options {
            images: self.images,
            notes: self.notes,
            slide_numbers: self.slide_numbers,
            hidden: self.hidden,
            marks: self.marks,
            formulas: self.formulas,
            diagrams: self.diagrams,
            ..base_options()
        };
        opts.limits.max_cells = self.max_cells;
        opts.deadline = self
            .timeout
            .map(|secs| Instant::now() + Duration::from_secs(secs));
        let read = match format {
            Some(f) => fetlar::read_bytes_as(data, f, &opts),
            None => fetlar::read_bytes(data, &opts),
        };
        let doc = read.map_err(|e| {
            let detail = match (&e, self.timeout) {
                (fetlar::Error::Timeout(_), Some(secs)) => format!(" (--timeout {secs})"),
                _ => String::new(),
            };
            let code = match e {
                fetlar::Error::TooLarge(_) | fetlar::Error::Timeout(_) => 75,
                _ => 65,
            };
            (code, format!("{}{detail}", safe(&e.to_string())))
        })?;
        let out = match self.to {
            To::Markdown | To::Md | To::Text | To::Txt | To::Json => {
                let warnings = doc.warnings.clone();
                return Ok((Rendered::Doc(doc), warnings));
            }
            // A self-contained page with every text escaped and no scripts (what macOS Quick Look shows);
            // long tables and files are cut, with a note on the page.
            To::Html => doc.to_html(name, 8 << 20).0.into_bytes(),
            // Written from what was read: the same text, lists and tables as the Markdown shows.
            To::Docx => doc
                .to_docx(&fetlar::write::docx::DocxOptions::default())
                .map_err(|e| (74, safe(&e.to_string())))?,
            To::Xlsx => doc
                .to_xlsx(&fetlar::write::xlsx::XlsxOptions::default())
                .map_err(|e| (74, safe(&e.to_string())))?,
        };
        Ok((Rendered::Bytes(out), doc.warnings))
    }

    /// The output and, for text, a final newline. Markdown, text and JSON are written as they are rendered, so
    /// a large output is never held in memory whole; a Word or Excel file is written as it is.
    pub(crate) fn write_output<W: Write>(&self, w: &mut W, out: &Rendered) -> std::io::Result<()> {
        match out {
            Rendered::Bytes(b) => w.write_all(b)?,
            Rendered::Doc(doc) => match self.to {
                To::Text | To::Txt => doc.write_text(&self.render, w)?,
                To::Json => doc.write_json(!self.compact, &mut *w)?,
                _ => doc.write_markdown(&self.render, w)?,
            },
        }
        if !self.binary() {
            w.write_all(b"\n")?;
        }
        w.flush()
    }
}

/// What a conversion produced: a document still to be rendered as Markdown, text or JSON, or the bytes of the
/// other formats.
pub(crate) enum Rendered {
    Doc(fetlar::Document),
    Bytes(Vec<u8>),
}

/// Bytes buffered before a write to the output.
const OUT_BUF: usize = 64 * 1024;

fn run(cli: Cli) -> ExitCode {
    // A first argument that is no file but looks like a command (an MCP tool name, a typo).
    if let Some((first, rest)) = cli.inputs.split_first() {
        if let Some(msg) = hint::unknown_command(first, rest) {
            eprintln!("fetlar: {msg}\nFor more information, try '--help'.");
            return ExitCode::from(2);
        }
    }
    let job = Job::new(&cli);
    let batch = match cli.inputs.as_slice() {
        [one] => std::path::Path::new(one).is_dir(),
        _ => true,
    };
    if batch {
        return batch::run(&cli.inputs, cli.output.as_deref(), &job);
    }
    let input = cli.inputs.first().map(String::as_str).unwrap_or("-");
    if job.binary() {
        if let Err(msg) = check_binary_target(input, cli.output.as_deref()) {
            eprintln!("fetlar: {msg}");
            return ExitCode::from(74);
        }
    }
    let data = if input == "-" {
        let mut buf = Vec::new();
        if let Err(e) = std::io::stdin().read_to_end(&mut buf) {
            eprintln!("fetlar: stdin: {e}");
            return ExitCode::from(66);
        }
        buf
    } else {
        match std::fs::read(input) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("fetlar: {}: {}", safe(input), safe(&e.to_string()));
                return ExitCode::from(66);
            }
        }
    };
    let (out, warnings) = match job.convert(
        data,
        fetlar::InputFormat::from_path(input),
        &title_of(input),
    ) {
        Ok(done) => done,
        Err((code, msg)) => {
            eprintln!("fetlar: {}: {msg}", safe(input));
            return ExitCode::from(code);
        }
    };
    for w in &warnings {
        eprintln!("fetlar: warning: {}", safe(w));
    }
    let res = match &cli.output {
        Some(path) => std::fs::File::create(path).and_then(|f| {
            job.write_output(&mut std::io::BufWriter::with_capacity(OUT_BUF, f), &out)
        }),
        None => job.write_output(
            &mut std::io::BufWriter::with_capacity(OUT_BUF, std::io::stdout().lock()),
            &out,
        ),
    };
    if let Err(e) = res {
        if e.kind() != std::io::ErrorKind::BrokenPipe {
            eprintln!("fetlar: {e}");
            return ExitCode::from(74);
        }
    }
    ExitCode::SUCCESS
}

/// Text from a file (sheet names, part names) made safe for a terminal: control characters escaped.
pub(crate) fn safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() {
                c.escape_default().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// A Word or Excel file goes to a file (not a terminal), and never over the file it was read from.
pub(crate) fn check_binary_target(input: &str, output: Option<&str>) -> Result<(), String> {
    use std::io::IsTerminal;
    match output {
        None if std::io::stdout().is_terminal() => {
            Err("this format is a file: give -o FILE (or pipe the output)".into())
        }
        Some(out) if input != "-" && same_file(Path::new(input), Path::new(out)) => Err(format!(
            "{}: this would overwrite the input; give another name",
            safe(out)
        )),
        _ => Ok(()),
    }
}

/// Whether two paths are the same existing file.
pub(crate) fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    // The same real path, or the same device and file index (a hard link, on Windows too).
    same_file::is_same_file(a, b).unwrap_or(false)
}

/// The file name without its folder and extension (the title of an HTML page).
pub(crate) fn title_of(input: &str) -> String {
    Path::new(input)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Fetlar")
        .to_string()
}
