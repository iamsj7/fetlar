//! `fetlar write INPUT.json -o OUT`: write a file from JSON content.

mod docx;
mod fonts;
pub(crate) mod markdown;
mod xlsx;

#[cfg(unix)]
use crate::write_strict as strict;

use clap::{Parser, ValueEnum};
use fetlar::write::csv::{Encoding, LineEnding};
use fetlar::write::{Cell, CsvOptions, CsvWriter};
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, ValueEnum)]
enum Enc {
    #[value(name = "utf-8", alias = "utf8")]
    Utf8,
    #[value(name = "utf-16le", alias = "utf16le")]
    Utf16le,
}

/// Write a CSV, Excel (.xlsx) or Word (.docx) file from JSON.
///
/// The JSON has a `kind` (csv, tsv, xlsx or docx; without it the output file extension decides) and the
/// content: `rows` for CSV and TSV, `sheets` for xlsx, `blocks` (or `sections`) for docx. For example:
///
/// CSV: `{"kind": "csv", "rows": [["name", "age"], ["علي", 30], ["Sara", null]]}`
///
/// XLSX: `{"kind": "xlsx", "sheets": [{"name": "Data", "rows": [[{"v": "Item", "bold": true}, {"v": 1250.5,
/// "fmt": "#,##0.00"}, {"f": "SUM(B2:B3)", "v": 1337.5}]]}]}`
///
/// DOCX: `{"kind": "docx", "blocks": [{"type": "heading", "level": 1, "text": "Plan"}, {"type": "paragraph",
/// "runs": [{"text": "plain "}, {"text": "bold", "bold": true}, {"text": "one", "break": "line"}]}]}`
///
/// Every key, with its values, is listed by `fetlar write --format csv|xlsx|docx|template|all` (the same
/// text the MCP tool `describe_write_format` returns); no input file is needed. A key this writer does not
/// know exits with code 3, so nothing you wrote is dropped silently. A run's `text` is written first, then
/// its `symbol`, `tab` and `break` (`line`, `page` or `column`); a field run shows its `result` (or `text`) and takes no symbol, tab or break.
///
/// On success one line on stderr says what was written (`-q` leaves it out; it is not printed when the
/// output is `-`). `--verify` then reads the file back with Fetlar's reader and prints it as Markdown on
/// stdout, to check it against what you meant.
///
/// Fonts: `embed_fonts` (a list of .ttf paths next to the
/// JSON file, or base64 data: URIs) embeds fonts in the Word file so they show on machines without them; the
/// font's license must allow embedding (refused when restricted; a warning when preview and print only), and
/// PostScript-flavoured .otf and .ttc files are refused. A named font that is neither embedded nor installed
/// here gives a warning on stderr.
///
/// The output is written to a temporary file next to OUT and renamed when complete, so a failed write
/// never leaves a partial file or destroys an existing one.
///
/// An existing output file is replaced even if it is read-only (the folder's permissions decide), and it
/// keeps its permission bits.
///
/// If a regular file named `write` exists in the current folder, `fetlar write` with no other writer
/// arguments reads that file instead (as older versions did). To force reading a file named write, use
/// `fetlar -- write` or `fetlar ./write`.
#[derive(Parser)]
#[command(
    name = "fetlar write",
    version,
    after_help = "Exit codes: 0 success, 2 bad command line or invalid option combination, 3 this kind or a feature of the input is not supported yet, 65 the input is not valid or can't be written as asked, 66 the input can't be opened, 74 the output can't be written. A closed pipe on `-o -` ends quietly with 0."
)]
struct Args {
    /// JSON file; `-` reads stdin
    #[arg(value_name = "INPUT.json")]
    input: Option<PathBuf>,

    /// Output file; `-` writes to stdout
    #[arg(short, long, value_name = "OUT")]
    output: Option<PathBuf>,

    /// Print the input format of a kind (the text `describe_write_format` gives AI agents) and exit; no
    /// input file is needed
    #[arg(long, value_name = "KIND", value_parser = ["csv", "tsv", "xlsx", "docx", "template", "all"])]
    format: Option<String>,

    /// Do not print the one-line summary of what was written
    #[arg(short, long)]
    quiet: bool,

    /// After writing, read the file back with Fetlar's reader and print it as Markdown on stdout
    #[arg(long)]
    verify: bool,

    /// Field delimiter: one ASCII character, or `tab`. Default: comma; tab for kind tsv and for utf-16le
    /// (Excel opens UTF-16 text split on tabs)
    #[arg(long, value_name = "CHAR", value_parser = parse_delimiter)]
    delimiter: Option<u8>,

    /// Leave out the byte order mark (Excel then reads UTF-8 as ANSI and garbles Arabic)
    #[arg(long)]
    no_bom: bool,

    /// End rows with LF instead of CRLF
    #[arg(long)]
    lf: bool,

    /// Text encoding. Excel opens utf-16le too
    #[arg(long, value_enum)]
    encoding: Option<Enc>,

    /// Prefix `'` to fields starting with = + - @ tab or CR, and quote fields holding , ; or tab, so
    /// spreadsheets don't run them as formulas (plain numbers such as -3 are left alone). This changes the
    /// data, so it is off by default. This protects spreadsheet programs that parse CSV quoting (Excel, LibreOffice, Google Sheets); it does not sanitise text for tools that split on separators without honouring quotes. The delimiter can't be `'` with this flag
    #[arg(long)]
    guard_formulas: bool,

    /// XLSX: store text in one shared string table instead of in each cell. Smaller files when text repeats a
    /// lot; every distinct string stays in memory until the end. Default: text in each cell (flat memory)
    #[arg(long)]
    shared_strings: bool,

    /// XLSX and DOCX: deflate level 0 to 9. Default 4 (6 is 2x slower for 1.5% smaller files)
    #[arg(long, value_name = "0-9", value_parser = clap::value_parser!(u8).range(0..=9))]
    compression: Option<u8>,

    /// XLSX and DOCX: allow a part over 4 GB (ZIP64). Off by default because some readers, such as pandoc,
    /// cannot open ZIP64 entries; without it a part over 4 GB is an error
    #[arg(long)]
    large_file: bool,

    /// DOCX: safe mode for input you do not trust. Only fields that compute from the document are allowed
    /// (page numbers, dates, references, contents; not DDE, INCLUDEPICTURE, INCLUDETEXT, LINK, ...) and
    /// links must be http://, https:// or mailto:. Pictures are still read from paths next to the input
    /// file: do not use this with input that names files you do not want embedded
    #[arg(long)]
    safe: bool,

    /// Read the input as Markdown and write a .docx (automatic for .md and .markdown; use this for stdin)
    #[arg(long)]
    markdown: bool,

    /// Markdown input: a JSON file with the look of the document (`defaults`, `styles`, `headers`, `footers`,
    /// `properties`, one `sections` page setup, `table` defaults such as `header_shading`)
    #[arg(long, value_name = "STYLE.json")]
    style: Option<PathBuf>,
}

impl Args {
    /// The input file; empty when none was given.
    fn input(&self) -> &Path {
        self.input.as_deref().unwrap_or(Path::new(""))
    }

    /// The output file; empty when none was given.
    fn output(&self) -> &Path {
        self.output.as_deref().unwrap_or(Path::new(""))
    }
}

fn parse_delimiter(s: &str) -> Result<u8, String> {
    if s.eq_ignore_ascii_case("tab") || s == "\\t" {
        return Ok(b'\t');
    }
    match s.as_bytes() {
        [b] if b.is_ascii() && !matches!(b, b'"' | b'\r' | b'\n') => Ok(*b),
        _ => Err("must be one ASCII character other than a quote, CR or LF, or `tab`".into()),
    }
}

/// Whether the arguments after `write` are meant for the writer (`-o`, `-`, a `.json` input, a writer flag).
/// Used when a regular file named `write` exists, to tell `fetlar write` (read it) from `fetlar write in.json
/// -o out.csv`.
pub(crate) fn is_write_call(rest: &[OsString]) -> bool {
    rest.iter().any(|a| {
        let Some(a) = a.to_str() else { return false };
        let lower = a.to_ascii_lowercase();
        a == "-"
            || a.starts_with("-o")
            || a.starts_with("--output")
            || a.starts_with("--delimiter")
            || a.starts_with("--encoding")
            || a.starts_with("--compression")
            || a.starts_with("--format")
            || matches!(
                a,
                "--no-bom"
                    | "--lf"
                    | "--guard-formulas"
                    | "--shared-strings"
                    | "--large-file"
                    | "--safe"
                    | "--verify"
                    | "--quiet"
                    | "--markdown"
            )
            || a.starts_with("--style")
            || lower.ends_with(".json")
            || markdown::is_markdown_name(&lower)
    })
}

/// `fetlar write ...`, with `args` being everything after `write`.
pub(crate) fn run(args: Vec<OsString>) -> ExitCode {
    let args = Args::parse_from(std::iter::once(OsString::from("fetlar write")).chain(args));
    if let Some(kind) = &args.format {
        return match crate::mcp_write::format_text(kind) {
            Ok(text) => {
                let mut out = std::io::stdout().lock();
                // A closed pipe is not a failure.
                let _ = writeln!(out, "{text}").and_then(|()| out.flush());
                ExitCode::SUCCESS
            }
            Err(msg) => {
                eprintln!("fetlar: {}", crate::safe(&msg));
                ExitCode::from(2)
            }
        };
    }
    if args.verify && args.output().as_os_str() == "-" {
        eprintln!("fetlar: --verify needs a file output, not -o -");
        return ExitCode::from(2);
    }
    match go(&args) {
        Ok(kind) => {
            let to_stdout = args.output().as_os_str() == "-";
            if !args.quiet && !to_stdout {
                eprintln!("{}", summary(args.output(), &kind));
            }
            if args.verify {
                return verify(args.output());
            }
            ExitCode::SUCCESS
        }
        Err((code, msg)) => {
            eprintln!("fetlar: {}", crate::safe(&msg));
            ExitCode::from(code)
        }
    }
}

/// What the writer counted while it wrote, for the summary line.
struct Stats {
    rows: AtomicU64,
    sheets: AtomicU64,
    blocks: AtomicU64,
    tables: AtomicU64,
    images: AtomicU64,
}

static STATS: Stats = Stats {
    rows: AtomicU64::new(0),
    sheets: AtomicU64::new(0),
    blocks: AtomicU64::new(0),
    tables: AtomicU64::new(0),
    images: AtomicU64::new(0),
};

impl Stats {
    fn reset(&self) {
        for c in [
            &self.rows,
            &self.sheets,
            &self.blocks,
            &self.tables,
            &self.images,
        ] {
            c.store(0, Ordering::Relaxed);
        }
    }

    pub(crate) fn add(counter: &AtomicU64, n: u64) {
        counter.fetch_add(n, Ordering::Relaxed);
    }
}

/// "1 table", "6 tables".
fn count(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// "812 bytes", "48 KB", "1.3 MB".
fn size_text(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} bytes")
    } else if bytes < 1024 * 1024 {
        format!("{} KB", (bytes + 512) / 1024)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// `fetlar: wrote report.docx (48 KB): 70 blocks, 6 tables, 2 images`
fn summary(out: &Path, kind: &str) -> String {
    let n = |c: &AtomicU64| c.load(Ordering::Relaxed);
    let bytes = std::fs::metadata(out).map_or(0, |m| m.len());
    let counts = match kind {
        "docx" => {
            let mut parts = vec![count(n(&STATS.blocks), "block", "blocks")];
            if n(&STATS.tables) > 0 {
                parts.push(count(n(&STATS.tables), "table", "tables"));
            }
            if n(&STATS.images) > 0 {
                parts.push(count(n(&STATS.images), "image", "images"));
            }
            parts.join(", ")
        }
        "xlsx" => format!(
            "{}, {}",
            count(n(&STATS.sheets), "sheet", "sheets"),
            count(n(&STATS.rows), "row", "rows")
        ),
        _ => count(n(&STATS.rows), "row", "rows"),
    };
    format!(
        "fetlar: wrote {} ({}): {counts}",
        crate::safe(&out.to_string_lossy()),
        size_text(bytes)
    )
}

/// `--verify`: read the written file back and print it as Markdown on stdout.
fn verify(out: &Path) -> ExitCode {
    let shown = crate::safe(&out.to_string_lossy());
    let read = std::fs::read(out)
        .map_err(|e| e.to_string())
        .and_then(|data| {
            let opts = crate::base_options();
            match fetlar::InputFormat::from_path(out) {
                Some(f) => fetlar::read_bytes_as(data, f, &opts),
                None => fetlar::read_bytes(data, &opts),
            }
            .map_err(|e| e.to_string())
        });
    match read {
        Ok(doc) => {
            let md = doc.to_markdown(&fetlar::RenderOptions::default());
            let mut so = std::io::stdout().lock();
            let _ = writeln!(so, "{md}").and_then(|()| so.flush());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!(
                "fetlar: {shown}: written, but reading it back failed: {}",
                crate::safe(&e)
            );
            ExitCode::from(65)
        }
    }
}

pub(crate) type Failure = (u8, String);

thread_local! {
    /// Where warnings go while a caller inside this program (the MCP server) collects them; `None`: stderr.
    static WARNINGS: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

/// A warning: one line on stderr (`fetlar: warning: ...`), or kept for the caller of [`collect_warnings`].
pub(crate) fn warn(msg: String) {
    let kept = WARNINGS.with(|w| match w.borrow_mut().as_mut() {
        Some(v) => {
            v.push(msg.clone());
            true
        }
        None => false,
    });
    if !kept {
        eprintln!("fetlar: warning: {}", crate::safe(&msg));
    }
}

/// Run `f`, keeping the warnings it gives instead of printing them.
pub(crate) fn collect_warnings<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
    WARNINGS.with(|w| *w.borrow_mut() = Some(Vec::new()));
    let r = f();
    let kept = WARNINGS.with(|w| w.borrow_mut().take()).unwrap_or_default();
    (r, kept)
}

/// The writer for callers inside this program (the MCP server): the same arguments as the command line
/// after `write`, and the failure as a value instead of a message on stderr.
pub(crate) fn run_checked(args: Vec<OsString>) -> Result<(), Failure> {
    let args = Args::try_parse_from(std::iter::once(OsString::from("fetlar write")).chain(args))
        .map_err(|e| (2, e.to_string().lines().next().unwrap_or("").to_string()))?;
    go(&args).map(|_| ())
}

/// The message for JSON that does not parse. A lone surrogate escape gets its own explanation (the input is
/// not text: JSON allows `\ud800` but no Unicode string can hold it).
pub(super) fn json_msg(name: &str, e: &serde_json::Error) -> String {
    let base = format!("{name}: not valid writer input: {e}");
    if e.to_string().contains("surrogate") || e.to_string().contains("hex escape") {
        format!("{base} (a \\uD800 to \\uDFFF escape is half of a character: write the character itself, or both halves as a pair)")
    } else {
        base
    }
}

/// Only the `kind` of the input; everything else (the rows) is skipped.
#[derive(Deserialize)]
struct Head {
    kind: Option<String>,
}

/// The JSON bytes without a UTF-8 byte order mark; UTF-16 input is refused with a clear message.
pub(crate) fn json_bytes<'a>(data: &'a [u8], name: &str) -> Result<&'a [u8], Failure> {
    match data {
        [0xEF, 0xBB, 0xBF, rest @ ..] => Ok(rest),
        [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..] => Err((
            65,
            format!("{name}: the input is UTF-16; save the JSON as UTF-8"),
        )),
        _ => Ok(data),
    }
}

/// Write the file; the kind that was written (`csv`, `tsv`, `xlsx` or `docx`).
fn go(a: &Args) -> Result<String, Failure> {
    if a.input().as_os_str().is_empty() || a.output().as_os_str().is_empty() {
        return Err((
            2,
            "an INPUT.json and -o OUT are needed (`fetlar write --format docx` prints the input format)"
                .into(),
        ));
    }
    STATS.reset();
    let kind = write_kind(a)?;
    Ok(kind)
}

fn write_kind(a: &Args) -> Result<String, Failure> {
    let name = a.input().to_string_lossy().into_owned();
    let raw = if a.input().as_os_str() == "-" {
        let mut buf = Vec::new();
        std::io::stdin()
            .read_to_end(&mut buf)
            .map_err(|e| (66, format!("stdin: {e}")))?;
        buf
    } else {
        std::fs::read(a.input()).map_err(|e| (66, format!("{name}: {e}")))?
    };
    let converted = markdown::convert_input(a, &raw, &name)?;
    let data = match &converted {
        Some(bytes) => bytes.as_slice(),
        None => json_bytes(&raw, &name)?,
    };
    // First pass: the kind only. It decides the options, and may come after the rows.
    let head: Head = serde_json::from_slice(data).map_err(|e| (65, json_msg(&name, &e)))?;
    let ext = a
        .output()
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let from_ext = head.kind.is_none();
    let kind = match (&head.kind, &ext) {
        (Some(k), _) => k.to_ascii_lowercase(),
        (None, Some(e)) => e.clone(),
        (None, None) => {
            return Err((
                65,
                "No \"kind\" in the input and the output has no extension".into(),
            ))
        }
    };
    let family = |k: &str| {
        if k == "tsv" {
            "csv".to_string()
        } else {
            k.to_string()
        }
    };
    match kind.as_str() {
        "csv" | "tsv" => {}
        "xlsx" | "docx" => {}
        other => {
            let origin = if from_ext {
                " (from the output extension); use csv, tsv, xlsx or docx"
            } else {
                " (csv, tsv, xlsx or docx)"
            };
            return Err((65, format!("Unknown kind \"{other}\"{origin}")));
        }
    }
    if let Some(e) = &ext {
        if matches!(e.as_str(), "csv" | "tsv" | "xlsx" | "docx") && family(e) != family(&kind) {
            warn(format!(
                "writing {kind} content to a .{e} file; programs will not open it as {e}"
            ));
        }
    }
    if kind == "xlsx" {
        return xlsx::go(a, data, &name).map(|()| kind);
    }
    if kind == "docx" {
        return docx::go(a, data, &name).map(|()| kind);
    }
    for (given, flag) in [
        (a.shared_strings, "--shared-strings"),
        (a.compression.is_some(), "--compression"),
        (a.large_file, "--large-file"),
        (a.safe, "--safe"),
    ] {
        if given {
            let only = match flag {
                "--safe" => "docx",
                "--large-file" | "--compression" => "xlsx and docx",
                _ => "xlsx",
            };
            return Err((2, format!("{flag} is for {only} output only")));
        }
    }
    let encoding = match a.encoding.unwrap_or(Enc::Utf8) {
        Enc::Utf8 => Encoding::Utf8,
        Enc::Utf16le => Encoding::Utf16Le,
    };
    let delimiter =
        a.delimiter
            .unwrap_or(if kind == "tsv" || matches!(encoding, Encoding::Utf16Le) {
                b'\t'
            } else {
                b','
            });
    let opts = CsvOptions::default()
        .delimiter(delimiter)
        .bom(!a.no_bom)
        .line_ending(if a.lf {
            LineEnding::Lf
        } else {
            LineEnding::Crlf
        })
        .encoding(encoding)
        .guard_formulas(a.guard_formulas);
    // Before anything is created.
    opts.validate().map_err(|e| (2, e.to_string()))?;

    let out_name = a.output().to_string_lossy().into_owned();
    let Output { sink, temp } = open_output(a.output(), &out_name)?;
    let (result, broken) = stream(data, &name, &out_name, opts, sink);
    finish_output(result, broken, temp, &out_name).map(|()| kind)
}

/// Put the output in place when it was written, or remove the temporary file when it was not. A closed pipe
/// is not a failure.
pub(crate) fn finish_output(
    result: Result<(), Failure>,
    broken: bool,
    temp: Option<Temp>,
    out_name: &str,
) -> Result<(), Failure> {
    let result = match (result, &temp) {
        (Ok(()), Some(t)) => t.commit(out_name),
        (r, _) => r,
    };
    cleanup_on_signal::disarm();
    if result.is_err() {
        if let Some(t) = &temp {
            t.discard();
        }
        if broken {
            return Ok(());
        }
    }
    result
}

/// Stream the rows of `data` into a CSV on `sink`. The flag tells whether the output was a closed pipe.
fn stream(
    data: &[u8],
    name: &str,
    out_name: &str,
    opts: CsvOptions,
    sink: Box<dyn Write>,
) -> (Result<(), Failure>, bool) {
    let w = match CsvWriter::new(sink, opts) {
        Ok(w) => w,
        Err(e) => return (Err((2, e.to_string())), false),
    };
    let mut ctx = Ctx {
        w,
        fail: None,
        broken: false,
        row: 0,
        out: out_name.to_string(),
    };
    // Second pass: stream the rows straight into the writer.
    let mut de = serde_json::Deserializer::from_slice(data);
    let parsed = de.deserialize_map(Doc(&mut ctx)).and_then(|()| de.end());
    let Ctx {
        w, fail, broken, ..
    } = ctx;
    let result = match (parsed, fail) {
        (_, Some(f)) => {
            w.abandon();
            Err(f)
        }
        (Err(e), None) => {
            // Bad input: don't let a half-written tail out.
            w.abandon();
            Err((65, json_msg(name, &e)))
        }
        (Ok(()), None) => match w.finish() {
            Ok(_) => Ok(()),
            Err(e) => return (Err((74, format!("{out_name}: {e}"))), is_broken_pipe(&e)),
        },
    };
    (result, broken)
}

fn is_broken_pipe(e: &fetlar::Error) -> bool {
    matches!(
        e,
        fetlar::Error::Io {
            kind: std::io::ErrorKind::BrokenPipe,
            ..
        }
    )
}

/// The sink, and the temporary file when the output is written through one.
pub(crate) struct Output {
    pub(crate) sink: Box<dyn Write>,
    pub(crate) temp: Option<Temp>,
}

/// A temporary file next to the destination, renamed over it when the output is complete.
pub(crate) struct Temp {
    path: PathBuf,
    dest: PathBuf,
    /// Another handle on the same file, to flush it to disk before the rename.
    handle: File,
    /// MCP mode: the temporary file lives in a held folder and is put in place without following links.
    #[cfg(unix)]
    strict: Option<strict::Tmp>,
}

impl Temp {
    /// Remove the temporary file.
    fn discard(&self) {
        #[cfg(unix)]
        if let (Some(t), Some(spec)) = (&self.strict, strict::active()) {
            spec.discard(t);
            return;
        }
        let _ = std::fs::remove_file(&self.path);
    }

    /// Make the output durable and put it in place.
    fn commit(&self, shown: &str) -> Result<(), Failure> {
        let fail = |e: std::io::Error| (74, format!("{shown}: {e}"));
        self.handle.sync_all().map_err(fail)?;
        #[cfg(unix)]
        if let (Some(t), Some(spec)) = (&self.strict, strict::active()) {
            return spec.commit(t).map_err(fail);
        }
        std::fs::rename(&self.path, &self.dest).map_err(fail)?;
        // Best effort: make the rename itself durable.
        let dir = match self.dest.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    }
}

/// Follow symbolic links, also dangling ones, to the path that will be written.
fn resolve(out: &Path) -> std::io::Result<PathBuf> {
    let mut p = out.to_path_buf();
    for _ in 0..40 {
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => {
                let target = std::fs::read_link(&p)?;
                p = match p.parent() {
                    Some(dir) => dir.join(target),
                    None => target,
                };
            }
            _ => return Ok(std::fs::canonicalize(&p).unwrap_or(p)),
        }
    }
    Err(std::io::Error::other("too many levels of symbolic links"))
}

/// Where the output goes: stdout, a device or other special file directly, or a temporary file next to the
/// destination.
pub(crate) fn open_output(out: &Path, shown: &str) -> Result<Output, Failure> {
    let fail = |e: std::io::Error| (74, format!("{shown}: {e}"));
    if out.as_os_str() == "-" {
        return Ok(Output {
            sink: Box::new(std::io::stdout().lock()),
            temp: None,
        });
    }
    #[cfg(unix)]
    if let Some(spec) = strict::active() {
        let (f, tmp) = spec.create().map_err(fail)?;
        let handle = f.try_clone().map_err(fail)?;
        cleanup_on_signal::arm_at(spec.dir_fd(), &tmp.name);
        return Ok(Output {
            sink: Box::new(f),
            temp: Some(Temp {
                path: PathBuf::from(&tmp.name),
                dest: out.to_path_buf(),
                handle,
                strict: Some(tmp),
            }),
        });
    }
    let dest = resolve(out).map_err(fail)?;
    if matches!(std::fs::metadata(&dest), Ok(m) if !m.is_file()) {
        let f = File::create(&dest).map_err(fail)?;
        return Ok(Output {
            sink: Box::new(f),
            temp: None,
        });
    }
    let dir = match dest.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let existing = std::fs::metadata(&dest).ok();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let mut attempt = 0u32;
    let (tmp, f) = loop {
        // A leftover from a dead process may have the same name: try another.
        let mut tmp_name = OsString::from(".");
        tmp_name.push(dest.file_name().unwrap_or_default());
        tmp_name.push(format!(
            ".{}-{:x}.tmp",
            std::process::id(),
            nanos.wrapping_add(attempt)
        ));
        let tmp = dir.join(tmp_name);
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        if existing.is_some() {
            // Never wider than the file being replaced, even for a moment.
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        match open.open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 16 => {
                attempt += 1;
            }
            Err(e) => return Err(fail(e)),
        }
    };
    let cleanup = |e: std::io::Error| {
        let _ = std::fs::remove_file(&tmp);
        fail(e)
    };
    if let Some(m) = existing {
        // Keep the permissions of the file being replaced (owner and group are not kept).
        f.set_permissions(m.permissions()).map_err(cleanup)?;
    }
    let handle = f.try_clone().map_err(cleanup)?;
    cleanup_on_signal::arm(&tmp);
    Ok(Output {
        sink: Box::new(f),
        temp: Some(Temp {
            path: tmp,
            dest,
            handle,
            #[cfg(unix)]
            strict: None,
        }),
    })
}

/// Best effort: remove the temporary file when the process is interrupted or terminated (Ctrl-C, SIGTERM,
/// SIGHUP). SIGKILL and a power cut can still leave `.name.pid-nanos.tmp` behind. Unix only.
mod cleanup_on_signal {
    #[cfg(unix)]
    mod imp {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        use std::path::Path;
        use std::sync::atomic::{AtomicPtr, Ordering};

        static PATH: AtomicPtr<libc::c_char> = AtomicPtr::new(std::ptr::null_mut());
        /// A held folder the path is relative to, or -1.
        static DIR: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

        extern "C" fn on_signal(sig: libc::c_int) {
            let p = PATH.load(Ordering::Relaxed);
            // SAFETY: `unlink` and `_exit` are async-signal-safe, and the path is a leaked C string.
            unsafe {
                if !p.is_null() {
                    let d = DIR.load(Ordering::Relaxed);
                    if d >= 0 {
                        libc::unlinkat(d, p, 0);
                    } else {
                        libc::unlink(p);
                    }
                }
                libc::_exit(128 + sig);
            }
        }

        /// Like [`arm`], for a name inside the held folder `dir`.
        pub fn arm_at(dir: std::os::fd::RawFd, name: &std::ffi::OsStr) {
            DIR.store(dir, Ordering::Relaxed);
            arm(Path::new(name));
        }

        pub fn arm(path: &Path) {
            let Ok(c) = CString::new(path.as_os_str().as_bytes()) else {
                return;
            };
            // Leaked on purpose: the handler may run at any time. One small string per output file.
            let old = PATH.swap(c.into_raw(), Ordering::Relaxed);
            let _ = old;
            let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
            // SAFETY: installing a handler that only calls async-signal-safe functions.
            unsafe {
                for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
                    libc::signal(sig, handler);
                }
            }
        }

        pub fn disarm() {
            PATH.store(std::ptr::null_mut(), Ordering::Relaxed);
            DIR.store(-1, Ordering::Relaxed);
        }
    }

    #[cfg(unix)]
    pub use imp::{arm, arm_at, disarm};
    #[cfg(not(unix))]
    pub fn arm(_: &std::path::Path) {}
    #[cfg(not(unix))]
    pub fn disarm() {}
}

struct Ctx<W: Write> {
    w: CsvWriter<W>,
    /// Why the stream stopped, when it was not a JSON syntax error.
    fail: Option<Failure>,
    /// The output was a closed pipe.
    broken: bool,
    /// Rows written so far.
    row: usize,
    out: String,
}

/// The whole input: an object whose `rows` are streamed, other keys ignored.
struct Doc<'c, W: Write>(&'c mut Ctx<W>);

impl<'de, W: Write> Visitor<'de> for Doc<'_, W> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object with \"rows\"")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        use serde::de::Error;
        let mut seen = false;
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if key == "rows" {
                if seen {
                    self.0.fail = Some((65, "duplicate \"rows\" in the input".into()));
                    return Err(A::Error::custom("duplicate rows"));
                }
                seen = true;
                map.next_value_seed(Rows(&mut *self.0))?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        if !seen {
            self.0.fail = Some((65, "missing \"rows\" in the input".into()));
            return Err(A::Error::custom("missing rows"));
        }
        Ok(())
    }
}

struct Rows<'c, W: Write>(&'c mut Ctx<W>);

impl<'de, W: Write> DeserializeSeed<'de> for Rows<'_, W> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de, W: Write> Visitor<'de> for Rows<'_, W> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("\"rows\" as a list of rows")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let mut cells: Vec<Val<'de>> = Vec::new();
        while seq
            .next_element_seed(Row {
                ctx: &mut *self.0,
                cells: &mut cells,
            })?
            .is_some()
        {}
        Ok(())
    }
}

/// One JSON cell, holding its text.
enum Val<'de> {
    Empty,
    Text(Cow<'de, str>),
    Number(&'de str),
    Bool(bool),
}

impl Val<'_> {
    fn cell(&self) -> Cell<'_> {
        match self {
            Val::Empty => Cell::Empty,
            Val::Text(t) => Cell::Text(t),
            Val::Number(n) => Cell::Number(n),
            Val::Bool(b) => Cell::Bool(*b),
        }
    }
}

struct Row<'c, 'de, W: Write> {
    ctx: &'c mut Ctx<W>,
    cells: &'c mut Vec<Val<'de>>,
}

impl<'de, W: Write> DeserializeSeed<'de> for Row<'_, 'de, W> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de, W: Write> Visitor<'de> for Row<'_, 'de, W> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a row as a list of cells")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        use serde::de::Error;
        let Row { ctx, cells } = self;
        cells.clear();
        while let Some(raw) = seq.next_element::<&'de RawValue>()? {
            match cell(raw.get()) {
                Ok(c) => cells.push(c),
                Err(m) => {
                    ctx.fail = Some((
                        65,
                        format!("row {}, column {}: {m}", ctx.row + 1, cells.len() + 1),
                    ));
                    return Err(A::Error::custom(m));
                }
            }
        }
        if let Err(e) = ctx.w.write_cells(cells.iter().map(Val::cell)) {
            ctx.broken = is_broken_pipe(&e);
            ctx.fail = Some((74, format!("{}: {e}", ctx.out)));
            return Err(A::Error::custom(e));
        }
        ctx.row += 1;
        Stats::add(&STATS.rows, 1);
        Ok(())
    }
}

/// One JSON cell. Strings without escapes and numbers are borrowed from the input.
fn cell(raw: &str) -> Result<Val<'_>, String> {
    Ok(match raw.as_bytes().first() {
        Some(b'"') => {
            let inner = raw.get(1..raw.len().saturating_sub(1)).unwrap_or("");
            if inner.contains('\\') {
                // The position serde reports would be inside this one cell; leave it out.
                Val::Text(Cow::Owned(
                    serde_json::from_str::<String>(raw).map_err(|_| "not a valid string")?,
                ))
            } else {
                Val::Text(Cow::Borrowed(inner))
            }
        }
        Some(b'n') => Val::Empty,
        Some(b't') => Val::Bool(true),
        Some(b'f') => Val::Bool(false),
        // A number, exactly as the JSON spells it.
        Some(b'-' | b'0'..=b'9') => Val::Number(raw),
        _ => return Err("a cell must be a string, number, boolean or null".into()),
    })
}
