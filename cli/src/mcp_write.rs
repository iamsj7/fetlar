//! The writing tools of `fetlar mcp`: `write_office_file` and `describe_write_format`.
//!
//! The arguments come from a model that may have been prompt-injected, so everything here assumes hostile
//! input:
//!
//! - The output goes only under the allowed roots (`FETLAR_MCP_WRITE_ROOTS`, else the working directory),
//!   with symbolic links and `..` resolved before the check, never through a symbolic link, never over a
//!   special file, and never over an existing file unless `overwrite` is true.
//! - Word files are written in safe mode (field allow-list, `http`, `https` and `mailto` links only) and CSV
//!   files with the formula guard unless it is turned off. Excel formulas and links are checked here.
//! - Pictures are base64 data in the JSON or files under the allowed roots, with size caps.
//! - The write runs in the per-call child process of `mcp.rs`, which has the time limit; a watchdog in the
//!   child ends the call itself at the limit and cleans up its temporary files.
//!
//! `fill_office_template` (see `mcp_fill.rs`) reuses [`roots`], [`resolve_output`], [`Scratch`], [`read_back`]
//! and the picture and path helpers of this module.

use crate::mcp::{Budget, TIMEOUT_ENV};
use crate::mcp_formula::{formula_problem, mailto_ok, plain_reference};
use serde_json::{json, Map, Value};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Colon-separated folders the tool may write under (`;` on Windows). Default: the working directory.
pub const ROOTS_ENV: &str = "FETLAR_MCP_WRITE_ROOTS";
/// Largest `content`, in MB (default 50).
pub(crate) const MAX_INPUT_ENV: &str = "FETLAR_MCP_MAX_INPUT_MB";
/// Largest single picture, in MB (default 20).
pub(crate) const MAX_PICTURE_ENV: &str = "FETLAR_MCP_MAX_PICTURE_MB";
/// Most characters in one text value: a cell, a paragraph, a run (default 1,000,000).
pub(crate) const MAX_TEXT_ENV: &str = "FETLAR_MCP_MAX_TEXT_CHARS";

const ARGUMENTS: [&str; 7] = [
    "path",
    "kind",
    "content",
    "markdown",
    "style",
    "overwrite",
    "options",
];
const KINDS: [&str; 4] = ["csv", "tsv", "xlsx", "docx"];
/// Excel stores at most this many characters in a cell.
const EXCEL_CELL_CHARS: usize = 32_767;
/// Pictures in one document, together, in MB.
pub(crate) const PICTURES_TOTAL_MB: usize = 100;
/// Pictures in one document.
pub(crate) const MAX_PICTURES: usize = 1_000;
/// Largest picture by pixels (width times height).
pub(crate) const MAX_PIXELS: u64 = 100_000_000;
/// Set when the output has been renamed into place, so a timeout does not claim it was not written.
pub static COMMITTED: AtomicBool = AtomicBool::new(false);
/// Whoever prints the call's result first (the call or the watchdog) owns the output.
static OUTPUT_CLAIMED: AtomicBool = AtomicBool::new(false);

/// `true` for the first caller only.
pub fn claim_output() -> bool {
    !OUTPUT_CLAIMED.swap(true, Ordering::SeqCst)
}

/// Server setting (not a tool argument): `off` turns the CSV formula guard off.
const CSV_GUARD_ENV: &str = "FETLAR_MCP_CSV_GUARD";

const FORMAT_CSV: &str = include_str!("mcp_format/csv.md");
const FORMAT_XLSX: &str = include_str!("mcp_format/xlsx.md");
const FORMAT_DOCX: &str = include_str!("mcp_format/docx.md");
const FORMAT_TEMPLATE: &str = include_str!("mcp_format/template.md");
const FORMAT_COMMON: &str = include_str!("mcp_format/common.md");

pub fn tools() -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "write_office_file",
            "title": "Write a CSV, Excel or Word file",
            "description": "Create a .csv, .tsv, .xlsx or .docx file from JSON content (Arabic and right-to-left supported). Call describe_write_format first for the exact content format of the kind. For Word you can send `markdown` (a string) instead of `content`, with an optional `style` object. Returns the absolute path, the size and a read-back of what was written. Writes only inside the allowed folder(s) and refuses to replace an existing file unless overwrite is true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Output file. Relative to the first allowed folder (the server's working directory by default), or absolute inside an allowed folder. The folder must exist. The extension must match the kind." },
                    "kind": { "type": "string", "enum": KINDS, "description": "File kind; default: from `content.kind`, else from the file extension." },
                    "content": { "type": "object", "description": "What to write: an object such as {\"rows\": [[...]]} for csv, {\"sheets\": [...]} for xlsx, {\"blocks\": [...]} for docx. Exact format: describe_write_format.", "additionalProperties": true },
                    "markdown": { "type": "string", "description": "docx only, instead of `content`: the document as Markdown. `title:` in a front matter block sets the title; right-to-left text is detected. Pictures are paths inside the allowed folder. See describe_write_format (docx)." },
                    "style": { "type": "object", "description": "With `markdown`: the look of the document, an object with the docx keys `defaults`, `styles`, `headers`, `footers`, `properties`, one `sections` entry for the page setup (no blocks) and `table` (defaults for every table, such as header_shading).", "additionalProperties": true },
                    "overwrite": { "type": "boolean", "default": false, "description": "Replace the file if it exists." },
                    "options": {
                        "type": "object",
                        "description": "csv/tsv: delimiter, bom, encoding, lf. xlsx: shared_strings, compression. docx: compression.",
                        "properties": {
                            "delimiter": { "type": "string", "enum": [",", ";", "|", " ", "tab"], "description": "csv/tsv: field delimiter; default comma (tab for tsv)." },
                            "bom": { "type": "boolean", "default": true, "description": "csv/tsv: UTF-8 byte order mark (Excel needs it to read Arabic)." },
                            "encoding": { "type": "string", "enum": ["utf-8", "utf-16le"], "default": "utf-8", "description": "csv/tsv text encoding." },
                            "lf": { "type": "boolean", "default": false, "description": "csv/tsv: end rows with LF instead of CRLF." },
                            "shared_strings": { "type": "boolean", "default": false, "description": "xlsx: one shared string table (smaller when text repeats)." },
                            "compression": { "type": "integer", "minimum": 0, "maximum": 9, "description": "xlsx/docx: deflate level, default 4." }
                        },
                        "additionalProperties": false
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false }
        }),
        json!({
            "name": "describe_write_format",
            "title": "Describe the content format of write_office_file",
            "description": "The exact JSON `content` format for csv, tsv, xlsx or docx, and the placeholder syntax of fill_office_template (kind \"template\"), with examples (Arabic and right-to-left, styles, tables, lists, headers and footers, formulas with stored results, number formats). Call it once before the first write of a kind.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["csv", "tsv", "xlsx", "docx", "template", "all"], "default": "all", "description": "Which format to describe." }
                },
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        }),
    ];
    tools.push(crate::mcp_fill::tool());
    tools
}

/// `None` when `name` is not a tool of this module.
pub fn call(name: &str, args: &Value, budget: &Budget) -> Option<Result<String, String>> {
    match name {
        "write_office_file" => Some(write_file(args, budget)),
        "describe_write_format" => Some(describe_format(args)),
        "fill_office_template" => Some(crate::mcp_fill::fill(args, budget)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------- format

fn describe_format(args: &Value) -> Result<String, String> {
    let obj = args.as_object().ok_or("arguments must be an object")?;
    unknown_keys(obj, &["kind"], "argument")?;
    let kind = match obj.get("kind") {
        None | Some(Value::Null) => "all".to_string(),
        Some(Value::String(s)) => s.to_ascii_lowercase(),
        Some(_) => return Err("`kind` must be text: csv, tsv, xlsx, docx, template or all".into()),
    };
    format_text(&kind)
}

/// The input format of a kind (`csv`, `tsv`, `xlsx`, `docx`, `template` or `all`): the text of
/// `describe_write_format`, also printed by `fetlar write --format KIND`.
pub(crate) fn format_text(kind: &str) -> Result<String, String> {
    let part = |t: &str| t.trim_end().to_string();
    match kind.to_ascii_lowercase().as_str() {
        "csv" | "tsv" => Ok(format!("{}\n\n{}", part(FORMAT_COMMON), part(FORMAT_CSV))),
        "xlsx" => Ok(format!("{}\n\n{}", part(FORMAT_COMMON), part(FORMAT_XLSX))),
        "docx" => Ok(format!("{}\n\n{}", part(FORMAT_COMMON), part(FORMAT_DOCX))),
        "template" => Ok(part(FORMAT_TEMPLATE)),
        "all" => Ok([
            FORMAT_COMMON,
            FORMAT_CSV,
            FORMAT_XLSX,
            FORMAT_DOCX,
            FORMAT_TEMPLATE,
        ]
        .map(part)
        .join("\n\n")),
        other => Err(format!(
            "unknown kind \"{other}\"; use csv, tsv, xlsx, docx, template or all"
        )),
    }
}

// ------------------------------------------------------------------------------------------------ limits

pub(crate) struct Limits {
    pub(crate) input: usize,
    pub(crate) picture: usize,
    pub(crate) pictures_total: usize,
    pub(crate) text: usize,
}

pub(crate) fn mb_env(name: &str, default_mb: f64) -> usize {
    let mb = std::env::var(name)
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(default_mb);
    (mb * 1024.0 * 1024.0) as usize
}

pub(crate) fn limits() -> Limits {
    Limits {
        input: mb_env(MAX_INPUT_ENV, 50.0),
        picture: mb_env(MAX_PICTURE_ENV, 20.0),
        pictures_total: PICTURES_TOTAL_MB * 1024 * 1024,
        text: std::env::var(MAX_TEXT_ENV)
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(1_000_000),
    }
}

// ----------------------------------------------------------------------------------------------- the call

fn write_file(args: &Value, budget: &Budget) -> Result<String, String> {
    let obj = args.as_object().ok_or("arguments must be an object")?;
    unknown_keys(obj, &ARGUMENTS, "argument")?;
    let lim = limits();
    let path_arg = obj
        .get("path")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or("`path` is required: the file to write, e.g. \"report.docx\"")?;
    // From here on the call is bounded: the scratch folder exists and the watchdog is running.
    let scratch = Scratch::new()?;
    let done = Arc::new(AtomicBool::new(false));
    let _done = DoneOnDrop(Arc::clone(&done));
    watchdog(budget, path_arg, scratch.dir.clone(), Arc::clone(&done));
    let overwrite = match obj.get("overwrite") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("`overwrite` must be true or false".into()),
    };
    let mut md_warnings: Vec<String> = Vec::new();
    let mut content = match obj.get("markdown") {
        None | Some(Value::Null) => {
            if matches!(obj.get("style"), Some(v) if !v.is_null()) {
                return Err("`style` goes with `markdown`".into());
            }
            content_object(obj.get("content"))?
        }
        Some(Value::String(md)) => {
            if matches!(obj.get("content"), Some(v) if !v.is_null()) {
                return Err("give either `content` or `markdown`, not both".into());
            }
            if md.len() > lim.input {
                return Err(format!(
                    "`markdown` is {} MB, over the {} MB limit ({MAX_INPUT_ENV}). Write less per call.",
                    md.len() / (1024 * 1024),
                    lim.input / (1024 * 1024)
                ));
            }
            let style = match obj.get("style") {
                None | Some(Value::Null) => None,
                Some(v @ Value::Object(_)) => Some(v.clone()),
                Some(Value::String(t)) => Some(
                    serde_json::from_str::<Value>(t)
                        .map_err(|e| format!("`style` is not valid JSON: {e}"))?,
                ),
                Some(_) => return Err("`style` must be a JSON object".into()),
            };
            let (v, w) = crate::write::markdown::to_content_with_warnings(md, style.as_ref())
                .map_err(|e| format!("markdown: {e}"))?;
            md_warnings = w;
            v
        }
        Some(_) => return Err("`markdown` must be text".into()),
    };
    let arg_kind = match obj.get("kind") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.to_ascii_lowercase()),
        Some(_) => return Err("`kind` must be text: csv, tsv, xlsx or docx".into()),
    };
    let kind = resolve_kind(arg_kind, &content, path_arg)?;
    let flags = option_flags(obj.get("options"), &kind)?;
    let roots = roots()?;
    let dest = resolve_output(path_arg, &kind, overwrite, &roots)?;
    if let Value::Object(m) = &mut content {
        m.insert("kind".into(), Value::String(kind.clone()));
    }
    let size = serde_json::to_vec(&content)
        .map_err(|e| e.to_string())?
        .len();
    if size > lim.input {
        return Err(format!(
            "`content` is {} MB, over the {} MB limit ({MAX_INPUT_ENV}). Write less per call, or split the data across files.",
            size / (1024 * 1024),
            lim.input / (1024 * 1024)
        ));
    }
    check_content(&mut content, &kind, &roots, &lim, &scratch)?;
    let rows = content
        .get("rows")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);

    if Instant::now() >= budget.deadline {
        return Err(timeout_text(path_arg, budget));
    }
    let input = scratch.dir.join("content.json");
    std::fs::write(
        &input,
        serde_json::to_vec(&content).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("could not stage the content: {e}"))?;
    hold_output_folder(&dest, &roots, overwrite)?;
    let mut argv: Vec<OsString> = vec![input.clone().into(), "-o".into(), dest.clone().into()];
    argv.extend(flags.into_iter().map(OsString::from));
    let (outcome, mut warnings) =
        crate::write::collect_warnings(|| crate::write::run_checked(argv));
    warnings.splice(0..0, md_warnings);
    if let Err((code, msg)) = outcome {
        return Err(failure_text(
            code,
            &msg,
            &input.display().to_string(),
            &content,
        ));
    }
    let shown = std::fs::symlink_metadata(&dest)
        .ok()
        .filter(|m| m.is_file());
    let bytes = shown.as_ref().map_or(0, std::fs::Metadata::len);
    let mut text = format!(
        "Wrote {} ({kind}, {} bytes).\n",
        dest.display(),
        group(bytes)
    );
    if !warnings.is_empty() {
        text.push_str(&warnings_text(&warnings));
    }
    if shown.is_some() {
        text.push_str(&read_back(&dest, &kind, rows, budget));
    }
    Ok(text)
}

/// The warnings of a write, in the shape `fill_office_template` uses: a count and a JSON list.
fn warnings_text(warnings: &[String]) -> String {
    let list: Vec<Value> = warnings
        .iter()
        .take(50)
        .map(|m| json!({ "kind": "warning", "location": "write", "message": crate::safe(m) }))
        .collect();
    let mut s = format!("Warnings ({}): {}\n", warnings.len(), Value::Array(list));
    if warnings.len() > 50 {
        s.push_str(&format!("(and {} more)\n", warnings.len() - 50));
    }
    s
}

/// Marks the call as finished when it returns, however it returns.
pub(crate) struct DoneOnDrop(pub(crate) Arc<AtomicBool>);

impl Drop for DoneOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Unix: hold the output folder open, reached from its root without following a symbolic link, so the
/// writer creates and renames its file there whatever happens to the path meanwhile (see `write_strict`).
#[cfg(unix)]
pub(crate) fn hold_output_folder(
    dest: &Path,
    roots: &[PathBuf],
    overwrite: bool,
) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let changed =
        || "the output folder changed while the call ran; nothing was written".to_string();
    let parent = dest.parent().ok_or_else(changed)?;
    let root = roots
        .iter()
        .find(|r| parent.starts_with(r))
        .ok_or_else(changed)?;
    let rel = parent.strip_prefix(root).map_err(|_| changed())?;
    let fd = crate::write_strict::open_dir(root, rel).map_err(|_| changed())?;
    let held = crate::write_strict::identity(&fd).map_err(|_| changed())?;
    let now = std::fs::metadata(parent).map_err(|_| changed())?;
    if held != (now.dev(), now.ino()) {
        return Err(changed());
    }
    let name = dest.file_name().ok_or_else(changed)?.to_os_string();
    crate::write_strict::install(fd, name, overwrite);
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn hold_output_folder(_: &Path, _: &[PathBuf], _: bool) -> Result<(), String> {
    Ok(())
}

/// "12,345".
pub(crate) fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The content as an object. A model sometimes sends the JSON as a string; that is accepted.
fn content_object(v: Option<&Value>) -> Result<Value, String> {
    match v {
        None | Some(Value::Null) => Err(
            "`content` is required: an object such as {\"rows\": [[\"a\", 1]]}; for a .docx, `markdown` (text) is the alternative. Call describe_write_format for the format."
                .into(),
        ),
        Some(Value::Object(m)) => Ok(Value::Object(m.clone())),
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(v @ Value::Object(_)) => Ok(v),
            _ => Err("`content` must be a JSON object (it was text that is not one)".into()),
        },
        Some(_) => Err("`content` must be a JSON object, e.g. {\"rows\": [[\"a\", 1]]}".into()),
    }
}

pub(crate) fn unknown_keys(
    obj: &Map<String, Value>,
    valid: &[&str],
    what: &str,
) -> Result<(), String> {
    if let Some(k) = obj.keys().find(|k| !valid.contains(&k.as_str())) {
        return Err(format!(
            "unknown {what} \"{k}\". Valid: {}",
            valid.join(", ")
        ));
    }
    Ok(())
}

/// The kind from the argument, the content or the file extension; they must agree.
fn resolve_kind(arg: Option<String>, content: &Value, path: &str) -> Result<String, String> {
    let from_content = content
        .get("kind")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase);
    let from_ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|e| KINDS.contains(&e.as_str()));
    for k in [&arg, &from_content].into_iter().flatten() {
        if !KINDS.contains(&k.as_str()) {
            return Err(format!("unknown kind \"{k}\". Valid: {}", KINDS.join(", ")));
        }
    }
    if let (Some(a), Some(c)) = (&arg, &from_content) {
        if a != c {
            return Err(format!(
                "`kind` is \"{a}\" but `content.kind` is \"{c}\"; leave one out or make them equal"
            ));
        }
    }
    arg.or(from_content).or(from_ext).ok_or_else(|| {
        "cannot tell the kind: pass `kind` (csv, tsv, xlsx or docx) or use a file extension that says it"
            .into()
    })
}

/// Extensions a kind may be written to. Keeping to these stops a write from creating a script, a config or
/// a startup file with content a model chose.
fn extensions(kind: &str) -> &'static [&'static str] {
    match kind {
        "csv" => &["csv"],
        "tsv" => &["tsv"],
        "xlsx" => &["xlsx"],
        "pptx" => &["pptx"],
        _ => &["docx"],
    }
}

/// The `fetlar write` flags for `options`.
fn option_flags(v: Option<&Value>, kind: &str) -> Result<Vec<String>, String> {
    let valid: &[&str] = match kind {
        "csv" | "tsv" => &["delimiter", "bom", "encoding", "lf"],
        "xlsx" => &["shared_strings", "compression"],
        _ => &["compression"],
    };
    let mut flags = Vec::new();
    // The formula guard is not a tool argument: a prompt-injected call must not be able to turn it off.
    let guard = matches!(kind, "csv" | "tsv")
        && !std::env::var(CSV_GUARD_ENV).is_ok_and(|v| v.trim().eq_ignore_ascii_case("off"));
    let opts = match v {
        None | Some(Value::Null) => None,
        Some(Value::Object(m)) => Some(m),
        Some(_) => return Err("`options` must be an object".into()),
    };
    if kind == "docx" {
        flags.push("--safe".to_string());
    }
    if let Some(m) = opts {
        if let Some(k) = m.keys().find(|k| !valid.contains(&k.as_str())) {
            return Err(format!(
                "options.{k} does not apply to {kind}. Valid options for {kind}: {}",
                valid.join(", ")
            ));
        }
        let boolean = |k: &str| -> Result<Option<bool>, String> {
            match m.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Bool(b)) => Ok(Some(*b)),
                Some(_) => Err(format!("options.{k} must be true or false")),
            }
        };
        match m.get("delimiter") {
            None | Some(Value::Null) => {}
            Some(Value::String(d))
                if matches!(d.as_str(), "," | ";" | "|" | " " | "tab" | "\t") =>
            {
                flags.push(format!("--delimiter={d}"))
            }
            Some(_) => {
                return Err(
                    "options.delimiter must be one of: \",\" \";\" \"|\" \" \" (space) or \"tab\""
                        .into(),
                )
            }
        }
        if boolean("bom")? == Some(false) {
            flags.push("--no-bom".into());
        }
        if boolean("lf")? == Some(true) {
            flags.push("--lf".into());
        }
        if let Some(e) = m.get("encoding").filter(|e| !e.is_null()) {
            match e.as_str() {
                Some(e @ ("utf-8" | "utf-16le")) => flags.push(format!("--encoding={e}")),
                _ => return Err("options.encoding must be \"utf-8\" or \"utf-16le\"".into()),
            }
        }
        if boolean("shared_strings")? == Some(true) {
            flags.push("--shared-strings".into());
        }
        if let Some(c) = m.get("compression").filter(|c| !c.is_null()) {
            match c.as_u64().filter(|c| *c <= 9) {
                Some(c) => flags.push(format!("--compression={c}")),
                None => return Err("options.compression must be a whole number from 0 to 9".into()),
            }
        }
    }
    if guard {
        flags.push("--guard-formulas".into());
    }
    Ok(flags)
}

// -------------------------------------------------------------------------------------------- locations

/// The folders the tool may write under, resolved. A setting that is empty, or names no absolute folder that
/// exists, means nothing is writable: it never falls back to the working directory.
pub fn roots() -> Result<Vec<PathBuf>, String> {
    roots_from(ROOTS_ENV, "written")
}

/// The folders named by the setting `env` (default: the working directory), resolved; `verb` is only for the
/// error text.
pub(crate) fn roots_from(env: &str, verb: &str) -> Result<Vec<PathBuf>, String> {
    let mut roots = Vec::new();
    match std::env::var_os(env) {
        Some(v) => {
            for p in std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()) {
                let p = expand_home(&p.to_string_lossy());
                if !p.is_absolute() {
                    eprintln!(
                        "fetlar mcp: {env}: {} is not an absolute path; ignored",
                        p.display()
                    );
                    continue;
                }
                match std::fs::canonicalize(&p) {
                    Ok(c) if c.is_dir() => roots.push(c),
                    _ => eprintln!(
                        "fetlar mcp: {env}: {} is not a folder that exists; ignored",
                        p.display()
                    ),
                }
            }
            if roots.is_empty() {
                return Err(format!(
                    "{env} names no absolute folder that exists, so nothing can be {verb}. Fix the setting of the MCP server."
                ));
            }
        }
        None => {
            let cwd = std::env::current_dir()
                .and_then(std::fs::canonicalize)
                .map_err(|e| format!("cannot find the working directory: {e}"))?;
            roots.push(cwd);
        }
    }
    Ok(roots)
}

pub(crate) fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(p)
}

pub(crate) fn allowed_list(roots: &[PathBuf]) -> String {
    roots
        .iter()
        .map(|r| r.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn inside(p: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|r| p.starts_with(r))
}

/// The message for any path outside the allowed folders. It never says what the path resolves to or whether
/// anything exists there.
fn outside(roots: &[PathBuf]) -> String {
    format!(
        "`path` is outside the folders this server may write to ({ROOTS_ENV}): {}. Use a path inside one of them.",
        allowed_list(roots)
    )
}

/// `.` and `..` resolved by text alone. In a verbatim Windows path (`\\?\C:\...`) Rust reads `.` and `..` as
/// plain names, while Windows still resolves them, so they are resolved here too.
fn lexical(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(n) if n == ".." => {
                out.pop();
            }
            Component::CurDir => {}
            Component::Normal(n) if n == "." => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Names a file here would be harmful to create, whatever the extension: build, package and account files.
const DENIED_STEMS: [&str; 14] = [
    "requirements",
    "cmakelists",
    "makefile",
    "dockerfile",
    "package",
    "tsconfig",
    "pyproject",
    "cargo",
    "gemfile",
    "authorized_keys",
    "passwd",
    "hosts",
    "crontab",
    "sudoers",
];

/// Where the output goes: inside a root, a new file or (with `overwrite`) a regular file, never reached
/// through a symbolic link. The checks are repeated without following links when the file is written.
pub fn resolve_output(
    path: &str,
    kind: &str,
    overwrite: bool,
    roots: &[PathBuf],
) -> Result<PathBuf, String> {
    if path.contains('\0') {
        return Err("`path` has a NUL character".into());
    }
    let mut p = expand_home(path.trim());
    if p.is_relative() {
        p = roots[0].join(p);
    }
    let name = match p.components().next_back() {
        Some(std::path::Component::Normal(n)) => n.to_os_string(),
        _ => return Err("`path` must name a file (not a folder, \".\" or \"..\")".into()),
    };
    let lex_parent = lexical(&p)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let parent = p.parent().unwrap_or(Path::new("/"));
    let parent = match std::fs::canonicalize(parent) {
        Ok(c) if inside(&c, roots) => c,
        Ok(_) => return Err(outside(roots)),
        Err(_) => {
            // The nearest folder that exists decides: a missing folder under an allowed one is said to be
            // missing, anything that leads elsewhere gets the same message as any outside path.
            let mut up = lex_parent.as_path();
            let existing = loop {
                if let Ok(c) = std::fs::canonicalize(up) {
                    break Some(c);
                }
                match up.parent() {
                    Some(n) => up = n,
                    None => break None,
                }
            };
            return Err(match existing {
                Some(c) if inside(&c, roots) => {
                    "the folder does not exist; use an existing folder inside the allowed one(s)"
                        .into()
                }
                _ => outside(roots),
            });
        }
    };
    let dest = parent.join(&name);
    let name_text = name.to_string_lossy().into_owned();
    if name_text.starts_with('.') {
        return Err("a file name must not start with a dot".into());
    }
    let ext = dest
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !extensions(kind).contains(&ext.as_str()) {
        return Err(format!(
            "a {kind} file must have the extension .{}; got \"{name_text}\"",
            extensions(kind).join(" or .")
        ));
    }
    let stem = name_text
        .rsplit_once('.')
        .map_or(name_text.as_str(), |(s, _)| s)
        .to_ascii_lowercase();
    if DENIED_STEMS.contains(&stem.as_str()) {
        return Err(format!(
            "the file name \"{name_text}\" is one this tool does not create; choose another"
        ));
    }
    match std::fs::symlink_metadata(&dest) {
        Ok(m) if m.file_type().is_symlink() => Err(format!(
            "{} is a symbolic link; the tool never writes through one. Choose another file name.",
            dest.display()
        )),
        Ok(m) if !m.is_file() => Err(format!(
            "{} exists and is not a regular file; refusing to write to it",
            dest.display()
        )),
        Ok(_) if !overwrite => Err(format!(
            "{} already exists. Choose another name, or pass overwrite: true to replace it.",
            dest.display()
        )),
        Ok(_) => Ok(dest),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(dest),
        Err(e) => Err(format!("{}: {e}", dest.display())),
    }
}

// ------------------------------------------------------------------------------------------ scratch dir

/// A private folder for the staged content and decoded pictures, removed when dropped.
pub struct Scratch {
    pub dir: PathBuf,
    pictures: std::cell::Cell<usize>,
    /// Pictures already stored, by data URI or canonical path, so the same one is kept once.
    seen: std::cell::RefCell<std::collections::HashMap<String, String>>,
}

impl Scratch {
    pub fn new() -> Result<Scratch, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!("fetlar-mcp-{}-{nanos:x}", std::process::id()));
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(&dir)
            .map_err(|e| format!("cannot create a scratch folder: {e}"))?;
        Ok(Scratch {
            dir,
            pictures: std::cell::Cell::new(0),
            seen: std::cell::RefCell::new(std::collections::HashMap::new()),
        })
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ------------------------------------------------------------------------------------------------ watchdog

pub(crate) fn timeout_text(what: &str, budget: &Budget) -> String {
    format!(
        "{what}: writing took longer than {} s and was stopped; the file was not written. Set {TIMEOUT_ENV} to allow more time, or write less.",
        crate::mcp::secs(budget.limit)
    )
}

/// At the deadline, report the timeout from inside the child, remove the scratch folder and end the process
/// (a termination signal also removes the temporary output file, see `cleanup_on_signal` in `write.rs`). A
/// file that has already been put in place is left alone: the call is allowed to finish.
pub(crate) fn watchdog(budget: &Budget, what: &str, scratch: PathBuf, done: Arc<AtomicBool>) {
    let deadline = budget.deadline;
    let text = timeout_text(&crate::safe(what), budget);
    std::thread::spawn(move || {
        let left = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(left);
        if done.load(Ordering::SeqCst) || COMMITTED.load(Ordering::SeqCst) {
            return;
        }
        if !claim_output() {
            return;
        }
        let result = json!({ "content": [{ "type": "text", "text": text }], "isError": true });
        {
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{result}").and_then(|()| out.flush());
        }
        let _ = std::fs::remove_dir_all(&scratch);
        #[cfg(unix)]
        // SAFETY: raising a signal in this process; the handler (or the default action) ends it.
        unsafe {
            libc::raise(libc::SIGTERM);
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        std::process::exit(143);
    });
}

// -------------------------------------------------------------------------------------- content checks

enum Seg {
    Key(String),
    Idx(usize),
}

fn show(path: &[Seg]) -> String {
    let mut s = String::new();
    for seg in path {
        match seg {
            Seg::Key(k) => {
                s.push('.');
                s.push_str(k);
            }
            Seg::Idx(i) => s.push_str(&format!("[{i}]")),
        }
    }
    format!("content{s}")
}

type Visit<'a> = dyn FnMut(&mut Value, &[Seg]) -> Result<(), String> + 'a;

/// Visit every value of `v`, parents before children. `f` may rewrite the value it gets.
fn walk(v: &mut Value, path: &mut Vec<Seg>, f: &mut Visit) -> Result<(), String> {
    f(v, path)?;
    match v {
        Value::Object(m) => {
            for (k, child) in m.iter_mut() {
                path.push(Seg::Key(k.clone()));
                let r = walk(child, path, f);
                path.pop();
                r?;
            }
        }
        Value::Array(a) => {
            for (i, child) in a.iter_mut().enumerate() {
                path.push(Seg::Idx(i));
                let r = walk(child, path, f);
                path.pop();
                r?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_content(
    content: &mut Value,
    kind: &str,
    roots: &[PathBuf],
    lim: &Limits,
    scratch: &Scratch,
) -> Result<(), String> {
    let sheets: Vec<String> = content
        .get("sheets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| s.get("name").and_then(Value::as_str).map(str::to_string))
        .collect();
    let tables: Vec<String> = content
        .get("sheets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|s| {
            s.get("tables")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string))
        .collect();
    // Defined names a formula may use by name.
    let names: Vec<String> = content
        .get("names")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|n| n.get("name").and_then(Value::as_str).map(str::to_string))
        .collect();
    if kind == "xlsx" {
        check_xlsx_references(content, &sheets)?;
        check_xlsx_images(content, roots, lim, scratch)?;
    }
    if kind == "docx" {
        check_embed_fonts(content, roots, lim, scratch)?;
    }
    let mut total = 0usize;
    let mut f = |v: &mut Value, path: &[Seg]| -> Result<(), String> {
        match v {
            Value::String(s) => {
                // Cheap test first: a string of at most `text` bytes cannot have more characters.
                if s.len() > lim.text && s.chars().count() > lim.text {
                    return Err(format!(
                        "{}: text of {} characters is over the limit of {} ({MAX_TEXT_ENV}). Split it into several paragraphs or rows.",
                        show(path),
                        s.chars().count(),
                        lim.text
                    ));
                }
                if kind == "xlsx" && s.len() > EXCEL_CELL_CHARS && is_cell(path) {
                    let n = s.chars().count();
                    if n > EXCEL_CELL_CHARS {
                        return Err(format!(
                            "{}: a cell holds at most {EXCEL_CELL_CHARS} characters in Excel; this one has {n}",
                            show(path)
                        ));
                    }
                }
            }
            Value::Object(m) => {
                if kind == "docx" && m.get("type").and_then(Value::as_str) == Some("image") {
                    for key in ["src", "fallback"] {
                        if let Some(Value::String(src)) = m.get(key) {
                            let at = format!("{}.{key}", show(path));
                            let new = picture(src, &at, roots, lim, scratch, &mut total)?;
                            m.insert(key.into(), Value::String(new));
                        }
                    }
                }
                if kind == "xlsx" {
                    if let Some(Value::Object(link)) = m.get("link") {
                        let sheet = link.get("sheet").and_then(Value::as_str);
                        let cell = link.get("cell").and_then(Value::as_str);
                        if sheet.is_some() || cell.is_some() {
                            let target = format!(
                                "'{}'!{}",
                                sheet.unwrap_or("").replace('\'', "''"),
                                cell.unwrap_or("")
                            );
                            if sheet.is_none()
                                || cell.is_none()
                                || !plain_reference(&target, &sheets)
                            {
                                return Err(format!(
                                    "{}.link: `sheet` must be a sheet name of this workbook and `cell` a cell such as A1",
                                    show(path)
                                ));
                            }
                        }
                        if let Some(Value::String(url)) = link.get("url") {
                            if !safe_url(url) {
                                return Err(format!(
                                    "{}.link.url: only http://, https:// and mailto: links are written; got \"{}\"",
                                    show(path),
                                    clip(url)
                                ));
                            }
                        }
                    }
                    if let Some(Value::String(f)) = m.get("f") {
                        if let Some(why) = formula_problem(f, &sheets, &tables, &names) {
                            return Err(format!("{}.f: {why}", show(path)));
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    };
    walk(content, &mut Vec::new(), &mut f)
}

/// The fields of an xlsx content that Excel reads as references or formulas, other than a cell's `f`:
/// defined names, validation lists, conditional-format operands, print areas. Defined names, validation
/// sources and print areas take plain references only; conditional-format operands must be plain values
/// (the writer quotes text itself).
fn check_xlsx_references(content: &Value, sheets: &[String]) -> Result<(), String> {
    let plain = |v: &Value, at: &str| -> Result<(), String> {
        match v {
            Value::String(t) if plain_reference(t, sheets) => Ok(()),
            Value::String(t) => Err(format!(
                "{at}: \"{}\" is not a plain reference. Only a cell or range such as Sheet1!$A$1:$B$9 (this workbook) is accepted, not formulas, names or other workbooks.",
                clip(t)
            )),
            _ => Err(format!("{at}: must be text such as \"Sheet1!$A$1:$A$9\"")),
        }
    };
    if let Some(names) = content.get("names").and_then(Value::as_array) {
        for (i, n) in names.iter().enumerate() {
            if let Some(r) = n.get("ref") {
                plain(r, &format!("content.names[{i}].ref"))?;
            }
        }
    }
    for (i, sheet) in content
        .get("sheets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        for (j, v) in sheet
            .get("validations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            if let Some(src @ Value::String(_)) = v.get("source") {
                plain(src, &format!("content.sheets[{i}].validations[{j}].source"))?;
            }
        }
        for (j, v) in sheet
            .get("cond_formats")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            for k in ["value", "value2"] {
                if matches!(v.get(k), Some(Value::Array(_) | Value::Object(_))) {
                    return Err(format!(
                        "content.sheets[{i}].cond_formats[{j}].{k}: must be a number, boolean or text, not a list or object"
                    ));
                }
            }
        }
        if let Some(area) = sheet.get("print").and_then(|p| p.get("area")) {
            plain(area, &format!("content.sheets[{i}].print.area"))?;
        }
    }
    Ok(())
}

/// `sheets[i].images[j].src` of an xlsx: a base64 `data:` URI or a path inside the allowed folders, read like
/// the pictures of a docx (no web addresses, no links out of the folders, size limits), with a copy in the
/// scratch folder replacing it.
fn check_xlsx_images(
    content: &mut Value,
    roots: &[PathBuf],
    lim: &Limits,
    scratch: &Scratch,
) -> Result<(), String> {
    let mut total = 0usize;
    let Some(sheets) = content.get_mut("sheets").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for (i, sheet) in sheets.iter_mut().enumerate() {
        let Some(images) = sheet.get_mut("images").and_then(Value::as_array_mut) else {
            continue;
        };
        for (j, image) in images.iter_mut().enumerate() {
            let at = format!("content.sheets[{i}].images[{j}].src");
            match image.get("src") {
                Some(Value::String(src)) => {
                    let new = picture(&src.clone(), &at, roots, lim, scratch, &mut total)?;
                    image["src"] = Value::String(new);
                }
                Some(_) => {
                    return Err(format!("{at}: must be a path or a base64 data: URI (text)"))
                }
                None => {}
            }
        }
    }
    Ok(())
}

/// Whether the path is `sheets[i].rows[j][k]` or `.v` of such a cell.
fn is_cell(path: &[Seg]) -> bool {
    let rows = path
        .iter()
        .position(|s| matches!(s, Seg::Key(k) if k == "rows"));
    match rows {
        Some(i) => path.len() >= i + 3,
        None => false,
    }
}

pub(crate) fn clip(s: &str) -> String {
    s.chars().take(60).collect()
}

pub(crate) fn safe_url(u: &str) -> bool {
    let l = u.trim().to_ascii_lowercase();
    if l.chars().any(char::is_control) {
        return false;
    }
    l.starts_with("http://") || l.starts_with("https://") || mailto_ok(u)
}

// ---------------------------------------------------------------------------------------------- pictures

/// A picture reference made safe. The bytes come from a base64 data URI, or from a regular file that is
/// opened without following a link, has one name only and is checked to lie under an allowed root once it is
/// open. They must be a PNG, JPEG, GIF or BMP of at most [`MAX_PIXELS`] pixels (SVG is refused: it can carry
/// scripts and references). The writer never opens the original file: it gets a copy in the scratch folder,
/// kept once however often it is used.
fn picture(
    src: &str,
    at: &str,
    roots: &[PathBuf],
    lim: &Limits,
    scratch: &Scratch,
    total: &mut usize,
) -> Result<String, String> {
    let too_big = || {
        format!(
            "{at}: the picture is over the {} MB limit ({MAX_PICTURE_ENV})",
            lim.picture / (1024 * 1024)
        )
    };
    let lower = src.trim_start().to_ascii_lowercase();
    let (key, bytes) = if lower.starts_with("data:") {
        if let Some(done) = scratch.seen.borrow().get(src) {
            return Ok(done.clone());
        }
        let (head, data) = src.trim_start().split_once(',').ok_or_else(|| {
            format!("{at}: a data: picture looks like data:image/png;base64,AAAA...")
        })?;
        if !head.to_ascii_lowercase().ends_with(";base64") {
            return Err(format!(
                "{at}: only base64 data: pictures are accepted (data:image/png;base64,...)"
            ));
        }
        if data.len() / 4 * 3 > lim.picture + 3 {
            return Err(too_big());
        }
        if *total + data.len() / 4 * 3 > lim.pictures_total + 3 {
            return Err(format!(
                "{at}: the pictures together are over {PICTURES_TOTAL_MB} MB"
            ));
        }
        let bytes = base64(data).ok_or_else(|| format!("{at}: the picture is not valid base64"))?;
        (src.to_string(), bytes)
    } else {
        if src.contains("://") || lower.starts_with("file:") || lower.starts_with("\\\\") {
            return Err(format!(
                "{at}: pictures are not fetched from URLs or file: links. Send base64 (data:image/png;base64,...) or a path inside the allowed folders"
            ));
        }
        let mut p = expand_home(src.trim());
        if p.is_relative() {
            p = roots[0].join(p);
        }
        // One message for a missing file, a file outside the folders and a link out of them.
        let missing = || {
            format!(
                "{at}: no picture file \"{}\" inside the allowed folders ({})",
                clip(src),
                allowed_list(roots)
            )
        };
        let (bytes, canon) = read_picture_file(&p, roots, lim.picture).map_err(|e| {
            if e.kind() == std::io::ErrorKind::FileTooLarge {
                too_big()
            } else {
                missing()
            }
        })?;
        let key = canon.display().to_string();
        if let Some(done) = scratch.seen.borrow().get(&key) {
            return Ok(done.clone());
        }
        (key, bytes)
    };
    if bytes.len() > lim.picture {
        return Err(too_big());
    }
    let Some((w, h)) = image_size(&bytes) else {
        return Err(format!(
            "{at}: the picture must be a PNG, JPEG, GIF or BMP (SVG and other formats are not accepted)"
        ));
    };
    if w.saturating_mul(h) > MAX_PIXELS {
        return Err(format!(
            "{at}: the picture is {w} x {h} pixels, over the limit of {} million",
            MAX_PIXELS / 1_000_000
        ));
    }
    count(total, bytes.len(), lim, at)?;
    let n = scratch.pictures.get();
    if n >= MAX_PICTURES {
        return Err(format!("{at}: more than {MAX_PICTURES} different pictures"));
    }
    scratch.pictures.set(n + 1);
    let p = scratch.dir.join(format!("picture-{n}"));
    std::fs::write(&p, &bytes).map_err(|e| format!("{at}: {e}"))?;
    let out = p.display().to_string();
    scratch.seen.borrow_mut().insert(key, out.clone());
    Ok(out)
}

/// `embed_fonts` of a docx: each entry is a base64 `data:` URI or a path inside the allowed folders, read the
/// way pictures are (no links out of the folders), at most the picture size each and 64 MB
/// together, and a copy in the scratch folder replaces it. The writer checks that the bytes are a TrueType font.
fn check_embed_fonts(
    content: &mut Value,
    roots: &[PathBuf],
    lim: &Limits,
    scratch: &Scratch,
) -> Result<(), String> {
    let Some(v) = content.get_mut("embed_fonts") else {
        return Ok(());
    };
    let list = v
        .as_array_mut()
        .ok_or("`embed_fonts` must be a list of font files (.ttf paths or base64 data: URIs)")?;
    if list.len() > fetlar::write::docx::MAX_FONTS {
        return Err(format!(
            "`embed_fonts` has {} fonts; at most {} can be embedded",
            list.len(),
            fetlar::write::docx::MAX_FONTS
        ));
    }
    let max = lim.picture.min(fetlar::write::docx::MAX_FONT_BYTES);
    let mut total = 0usize;
    for (n, item) in list.iter_mut().enumerate() {
        let at = format!("content.embed_fonts[{n}]");
        let src = item
            .as_str()
            .ok_or_else(|| format!("{at}: a font is a path or a base64 data: URI (text)"))?;
        let too_big = || {
            format!(
                "{at}: the font is over the {} MB limit",
                max / (1024 * 1024)
            )
        };
        let lower = src.trim_start().to_ascii_lowercase();
        let bytes = if lower.starts_with("data:") {
            let (head, data) = src.trim_start().split_once(',').ok_or_else(|| {
                format!("{at}: a data: font looks like data:font/ttf;base64,AAAA...")
            })?;
            if !head.to_ascii_lowercase().ends_with(";base64") {
                return Err(format!("{at}: only base64 data: fonts are accepted"));
            }
            if data.len() / 4 * 3 > max + 3 {
                return Err(too_big());
            }
            base64(data).ok_or_else(|| format!("{at}: the font is not valid base64"))?
        } else {
            if src.contains("://") || lower.starts_with("file:") || lower.starts_with("\\\\") {
                return Err(format!(
                    "{at}: fonts are not fetched from URLs or file: links. Send base64 (data:font/ttf;base64,...) or a path inside the allowed folders"
                ));
            }
            let mut p = expand_home(src.trim());
            if p.is_relative() {
                p = roots[0].join(p);
            }
            let (bytes, _) = read_picture_file(&p, roots, max).map_err(|e| {
                if e.kind() == std::io::ErrorKind::FileTooLarge {
                    too_big()
                } else {
                    format!(
                        "{at}: no font file \"{}\" inside the allowed folders ({})",
                        clip(src),
                        allowed_list(roots)
                    )
                }
            })?;
            bytes
        };
        if bytes.len() > max {
            return Err(too_big());
        }
        total += bytes.len();
        if total > fetlar::write::docx::MAX_FONTS_TOTAL_BYTES {
            return Err(format!(
                "{at}: the fonts are over {} MB together",
                fetlar::write::docx::MAX_FONTS_TOTAL_BYTES / (1024 * 1024)
            ));
        }
        let p = scratch.dir.join(format!("font-{n}"));
        std::fs::write(&p, &bytes).map_err(|e| format!("{at}: {e}"))?;
        *item = Value::String(p.display().to_string());
    }
    Ok(())
}

/// The bytes of a picture file under a root. The final name is opened with `O_NOFOLLOW`, the open file must
/// be a regular file with a single name, and the place the open file is at (asked of the system) must be
/// under a root, so a path swapped for a link after the check reads nothing from outside.
pub(crate) fn read_picture_file(
    p: &Path,
    roots: &[PathBuf],
    max: usize,
) -> std::io::Result<(Vec<u8>, PathBuf)> {
    use std::io::Read;
    let denied = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let canon = std::fs::canonicalize(p)?;
    if !inside(&canon, roots) {
        return Err(denied());
    }
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NONBLOCK: opening a named pipe must not wait for a writer.
        open.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = open.open(&canon)?;
    let meta = f.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() > 1 {
            return Err(denied());
        }
        match open_file_path(&f) {
            Some(at) if inside(&at, roots) => {}
            Some(_) => return Err(denied()),
            None => {}
        }
    }
    if !meta.is_file() {
        return Err(denied());
    }
    if meta.len() as usize > max {
        return Err(std::io::Error::from(std::io::ErrorKind::FileTooLarge));
    }
    let mut bytes = Vec::new();
    f.take(max as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err(std::io::Error::from(std::io::ErrorKind::FileTooLarge));
    }
    Ok((bytes, canon))
}

/// Where an open file is, as the system reports it (`None` where it cannot).
#[cfg(target_os = "macos")]
fn open_file_path(f: &std::fs::File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: F_GETPATH writes a NUL-terminated path of at most PATH_MAX bytes into `buf`.
    let r = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) };
    if r < 0 {
        return None;
    }
    let end = buf.iter().position(|b| *b == 0)?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..end])))
}

#[cfg(target_os = "linux")]
fn open_file_path(f: &std::fs::File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).ok()
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn open_file_path(_: &std::fs::File) -> Option<PathBuf> {
    None
}

/// Width and height from the header of a PNG, JPEG, GIF or BMP; `None` for anything else.
pub(crate) fn image_size(b: &[u8]) -> Option<(u64, u64)> {
    let be32 = |i: usize| {
        b.get(i..i + 4)
            .map(|x| u64::from(u32::from_be_bytes([x[0], x[1], x[2], x[3]])))
    };
    let le16 = |i: usize| {
        b.get(i..i + 2)
            .map(|x| u64::from(u16::from_le_bytes([x[0], x[1]])))
    };
    let le32 = |i: usize| {
        b.get(i..i + 4)
            .map(|x| i64::from(i32::from_le_bytes([x[0], x[1], x[2], x[3]])))
    };
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((be32(16)?, be32(20)?));
    }
    if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        return Some((le16(6)?, le16(8)?));
    }
    if b.starts_with(b"BM") {
        return Some((le32(18)?.unsigned_abs(), le32(22)?.unsigned_abs()));
    }
    if b.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        while i + 4 <= b.len() {
            if b[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = b[i + 1];
            if marker == 0xFF {
                i += 1;
                continue;
            }
            if marker == 0x01 || (0xD0..=0xD9).contains(&marker) {
                i += 2;
                continue;
            }
            let len = usize::from(u16::from_be_bytes([b[i + 2], b[i + 3]]));
            if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
                let h = u64::from(u16::from_be_bytes([*b.get(i + 5)?, *b.get(i + 6)?]));
                let w = u64::from(u16::from_be_bytes([*b.get(i + 7)?, *b.get(i + 8)?]));
                return Some((w, h));
            }
            i += 2 + len;
        }
    }
    None
}

fn count(total: &mut usize, n: usize, lim: &Limits, at: &str) -> Result<(), String> {
    *total += n;
    if *total > lim.pictures_total {
        return Err(format!(
            "{at}: the pictures together are over {PICTURES_TOTAL_MB} MB"
        ));
    }
    Ok(())
}

/// Standard base64 (with or without padding, whitespace ignored); `None` if it is not.
pub(crate) fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    let mut pad = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => {
                pad += 1;
                continue;
            }
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        if pad > 0 {
            return None;
        }
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    (pad <= 2).then_some(out)
}

// ------------------------------------------------------------------------------------------------ errors

/// A writer failure as text for the model: scratch paths replaced, the likely places of the named key in
/// the content, and what to do next.
pub fn failure_text(code: u8, msg: &str, input: &str, content: &Value) -> String {
    let msg = crate::safe(&msg.replace(input, "content"));
    let mut s = match code {
        3 => format!("Not supported by the writer: {msg}"),
        2 => format!("Invalid option: {msg}"),
        74 => format!("Could not write the file: {msg}"),
        _ => format!("Invalid content: {msg}"),
    };
    if matches!(code, 3 | 65) {
        let found = locate(content, &msg);
        if !found.1.is_empty() {
            s.push_str(&format!(" [\"{}\" is at {}]", found.0, found.1.join("; ")));
        }
        if !s.ends_with('.') {
            s.push('.');
        }
        s.push_str(" Call describe_write_format for the format.");
    }
    s
}

/// The first quoted name in the message and up to three places in the content where an object has it.
fn locate(content: &Value, msg: &str) -> (String, Vec<String>) {
    let Some(start) = msg.find('"') else {
        return (String::new(), Vec::new());
    };
    let Some(len) = msg[start + 1..].find('"') else {
        return (String::new(), Vec::new());
    };
    let name = &msg[start + 1..start + 1 + len];
    let mut found = Vec::new();
    fn go(v: &Value, name: &str, path: &mut String, found: &mut Vec<String>) {
        if found.len() >= 3 {
            return;
        }
        match v {
            Value::Object(m) => {
                for (k, c) in m {
                    let before = path.len();
                    if !path.is_empty() {
                        path.push('.');
                    }
                    path.push_str(k);
                    if k == name {
                        found.push(format!("content.{path}"));
                    }
                    go(c, name, path, found);
                    path.truncate(before);
                }
            }
            Value::Array(a) => {
                for (i, c) in a.iter().enumerate() {
                    let before = path.len();
                    path.push_str(&format!("[{i}]"));
                    go(c, name, path, found);
                    path.truncate(before);
                }
            }
            _ => {}
        }
    }
    if !name.is_empty() && name.len() < 40 {
        go(content, name, &mut String::new(), &mut found);
    }
    (name.to_string(), found)
}

// ----------------------------------------------------------------------------------------------- read back

/// What Fetlar's own reader sees in the file just written.
pub fn read_back(dest: &Path, kind: &str, rows: usize, budget: &Budget) -> String {
    if matches!(kind, "csv" | "tsv") {
        return match std::fs::read(dest) {
            Ok(b) => csv_preview(&b, rows),
            Err(e) => format!("Read-back failed: {e}\n"),
        };
    }
    let args = json!({ "path": dest.display().to_string(), "max_chars": 1200 });
    let mut s = String::from("Read back by Fetlar:\n");
    match crate::mcp::describe(&args, budget) {
        Ok(d) => s.push_str(&d),
        Err(e) => {
            return format!("Warning: the file was written but could not be read back: {e}\n")
        }
    }
    match crate::mcp::read(&args, budget) {
        Ok(t) => {
            s.push_str("\nStart of the content:\n");
            s.push_str(&t);
            s.push('\n');
        }
        Err(e) => s.push_str(&format!("\nWarning: reading the content failed: {e}\n")),
    }
    s
}

fn csv_preview(bytes: &[u8], rows: usize) -> String {
    let text = match bytes {
        [0xFF, 0xFE, rest @ ..] => {
            let units: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            String::from_utf16_lossy(&units)
        }
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    };
    let mut s = format!("Read back: {rows} row(s). First lines:\n");
    for (i, line) in text.lines().take(5).enumerate() {
        let shown: String = line.chars().take(160).collect();
        s.push_str(&format!("{}: {}\n", i + 1, shown));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn dots_in_verbatim_windows_paths_are_resolved() {
        assert_eq!(
            lexical(Path::new(r"\\?\C:\root\..\..\Windows\x.docx")),
            PathBuf::from(r"\\?\C:\Windows\x.docx")
        );
        assert!(!inside(
            &lexical(Path::new(r"\\?\C:\root\..\other\x.docx")),
            &[PathBuf::from(r"\\?\C:\root")]
        ));
        assert_eq!(
            lexical(Path::new(r"\\?\C:\root\.\a.docx")),
            PathBuf::from(r"\\?\C:\root\a.docx")
        );
    }

    #[test]
    fn base64_decodes() {
        assert_eq!(base64("aGk=").unwrap(), b"hi");
        assert_eq!(base64("aGk").unwrap(), b"hi");
        assert_eq!(base64("aG\nk=").unwrap(), b"hi");
        assert!(base64("a$k=").is_none());
        assert!(base64("aGk=x").is_none());
    }

    #[test]
    fn grouping() {
        assert_eq!(group(0), "0");
        assert_eq!(group(1234567), "1,234,567");
        assert_eq!(group(999), "999");
    }
}

#[cfg(test)]
mod format_tests {
    use super::*;

    #[test]
    fn the_command_line_prints_what_the_tool_describes() {
        for kind in ["csv", "tsv", "xlsx", "docx", "template", "all"] {
            let tool = describe_format(&json!({ "kind": kind })).unwrap();
            assert_eq!(format_text(kind).unwrap(), tool, "{kind}");
        }
        assert!(format_text("pdf").is_err());
    }
}
