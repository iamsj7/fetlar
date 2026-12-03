//! The `fill_office_template` tool of `fetlar mcp`: fill a Word or Excel template with data.
//!
//! The model that calls it may have been prompt-injected and the template may be hostile, so:
//!
//! - The template is read from under the allowed folders (`FETLAR_MCP_TEMPLATE_ROOTS`, else
//!   `FETLAR_MCP_WRITE_ROOTS`, else the working directory) through the same no-follow open as pictures: a
//!   regular file with one name, `.docx` `.xlsx` `.dotx` or `.xltx`, at most `FETLAR_MCP_MAX_TEMPLATE_MB`.
//!   Macro-enabled templates are refused.
//! - The output follows the rules of `write_office_file` (`resolve_output`, the held output folder, no
//!   replacing without `overwrite`) and must be the same kind as the template. It is never the template itself.
//! - The fill runs with `strip_external` on (the package is parsed: relationships only of types on an
//!   allowlist, no embedded objects, external workbooks, connections, dangerous fields or macros; parts
//!   nothing refers to are left out), every formula of an Excel template goes through the same check as
//!   `write_office_file`'s, pictures are only `data:image/...;base64` values in the data (no file paths) with
//!   caps on size, pixels and number that the library enforces where the picture is resolved, and there are
//!   conservative limits on loop iterations, value length and output size (compressed and uncompressed).
//!   The deadline is the call's.
//! - Data is text for the library: it escapes it and never makes formulas, markup or tags of it.

use crate::mcp::Budget;
use crate::mcp_write::{
    base64, clip, expand_home, group, hold_output_folder, image_size, inside, limits, mb_env,
    read_picture_file, roots, roots_from, timeout_text, unknown_keys, watchdog, DoneOnDrop, Limits,
    Scratch, MAX_INPUT_ENV, MAX_PICTURES, MAX_PICTURE_ENV, MAX_PIXELS, MAX_TEXT_ENV,
    PICTURES_TOTAL_MB,
};
use fetlar::template::{
    FillOptions, FillReport, FormulaScreen, ImageAccess, Missing, Template, TemplateKind,
};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

/// Colon-separated folders templates may be read from. Default: the write folders.
pub const TEMPLATE_ROOTS_ENV: &str = "FETLAR_MCP_TEMPLATE_ROOTS";
/// Largest template file, in MB (default 25).
const MAX_TEMPLATE_ENV: &str = "FETLAR_MCP_MAX_TEMPLATE_MB";
/// Most loop iterations in one fill (default 1,000,000).
const MAX_ITER_ENV: &str = "FETLAR_MCP_FILL_MAX_ITERATIONS";
/// Largest output, in MB (default 100).
const MAX_OUTPUT_ENV: &str = "FETLAR_MCP_FILL_MAX_OUTPUT_MB";
/// Largest output once uncompressed, in MB, all parts together (default 256).
const MAX_UNCOMPRESSED_ENV: &str = "FETLAR_MCP_FILL_MAX_UNCOMPRESSED_MB";
/// Longest single value, in characters (default 200,000; `FETLAR_MCP_MAX_TEXT_CHARS` overrides).
const DEFAULT_VALUE_CHARS: usize = 200_000;

pub const ARGUMENTS: [&str; 5] = ["template", "data", "path", "overwrite", "missing"];
const TEMPLATE_EXTENSIONS: [&str; 4] = ["docx", "xlsx", "dotx", "xltx"];
const MACRO_EXTENSIONS: [&str; 6] = ["docm", "dotm", "xlsm", "xltm", "xlam", "pptm"];

pub fn tool() -> Value {
    json!({
        "name": "fill_office_template",
        "title": "Fill a Word or Excel template with data",
        "description": "Fill a .docx or .xlsx template that has {{placeholders}} with JSON `data` and save a new file; the template keeps its styles, headers and page setup (Arabic, right-to-left and Hijri dates supported). Call describe_write_format with kind \"template\" first for the syntax. One output per call: for a mail merge call it once per record. Returns the output path, size, warnings and a read-back. Template and output must be inside the allowed folder(s); the output is the same kind as the template and is never replaced unless overwrite is true. Pictures only as data: URIs. Links to outside the file are removed or refused, and so are formulas write_office_file would refuse.",
            "inputSchema": {
            "type": "object",
            "properties": {
                "template": { "type": "string", "description": "The template: a .docx, .dotx, .xlsx or .xltx file inside the allowed folder(s) (relative to the first one, or absolute). Macro-enabled files are refused." },
                "data": { "type": "object", "description": "The values the placeholders read: an object such as {\"name\": \"Sara\", \"items\": [{\"price\": 10}]}. Values are text, numbers, booleans, lists and objects; they are never run as formulas or markup. A picture for {{%logo}} is a \"data:image/png;base64,...\" value. A JSON string of the object is also accepted.", "additionalProperties": true },
                "path": { "type": "string", "description": "Output file. Relative to the first allowed folder, or absolute inside an allowed folder; the folder must exist. .docx for a Word template, .xlsx for an Excel template." },
                "overwrite": { "type": "boolean", "default": false, "description": "Replace the output file if it exists." },
                "missing": { "type": "string", "enum": ["error", "leave", "empty"], "default": "error", "description": "A placeholder the data has no value for: error lists all of them with their places in the template (default); leave keeps the {{placeholder}} text; empty replaces it with nothing." }
            },
            "required": ["template", "data", "path"],
            "additionalProperties": false
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false }
    })
}

fn max_template_bytes() -> usize {
    mb_env(MAX_TEMPLATE_ENV, 25.0)
}

fn count_env(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(default)
}

/// The options of every MCP fill. Nothing here comes from the call except `missing`.
fn fill_options(missing: Missing, lim: &Limits, budget: &Budget) -> Result<FillOptions, String> {
    let mut o = FillOptions::default()
        .missing(missing)
        .images(
            // Data URIs only: no registered pictures, no picture folder.
            ImageAccess::new()
                .data_uris(true)
                .max_bytes(lim.picture)
                .max_pixels(MAX_PIXELS)
                .max_pictures(MAX_PICTURES)
                .max_total_bytes(lim.pictures_total),
        )
        .strip_external(true)
        .screen_formulas(FormulaScreen::new(|f, scope| {
            crate::mcp_formula::formula_problem(f, scope.sheets, scope.tables, scope.names)
        }));
    o = o.today(crate::fill::parse_today(&None).map_err(|(_, m)| m)?);
    o.max_iterations = count_env(MAX_ITER_ENV, 1_000_000);
    o.max_output_mb = count_env(MAX_OUTPUT_ENV, 100);
    o.max_uncompressed_mb = count_env(MAX_UNCOMPRESSED_ENV, 256);
    o.max_value_chars = std::env::var(MAX_TEXT_ENV)
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_VALUE_CHARS);
    o.deadline = Some(budget.deadline);
    Ok(o)
}

pub fn fill(args: &Value, budget: &Budget) -> Result<String, String> {
    let obj = args.as_object().ok_or("arguments must be an object")?;
    unknown_keys(obj, &ARGUMENTS, "argument")?;
    let text_arg = |key: &str, hint: &str| -> Result<String, String> {
        obj.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .ok_or_else(|| format!("`{key}` is required: {hint}"))
    };
    let template_arg = text_arg("template", "the template file, e.g. \"letter.docx\"")?;
    let path_arg = text_arg("path", "the file to write, e.g. \"letter-sara.docx\"")?;
    let lim = limits();
    // From here on the call is bounded: the scratch folder exists and the watchdog is running.
    let scratch = Scratch::new()?;
    let done = Arc::new(AtomicBool::new(false));
    let _done = DoneOnDrop(Arc::clone(&done));
    watchdog(budget, &path_arg, scratch.dir.clone(), Arc::clone(&done));
    let overwrite = match obj.get("overwrite") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("`overwrite` must be true or false".into()),
    };
    let missing = match obj.get("missing") {
        None | Some(Value::Null) => Missing::Error,
        Some(Value::String(s)) => match s.to_ascii_lowercase().as_str() {
            "error" => Missing::Error,
            "leave" => Missing::Leave,
            "empty" => Missing::Empty,
            _ => return Err("`missing` must be \"error\", \"leave\" or \"empty\"".into()),
        },
        Some(_) => return Err("`missing` must be \"error\", \"leave\" or \"empty\"".into()),
    };
    let data = data_object(obj.get("data"), &lim)?;
    check_pictures(&data, &lim)?;

    // The template: read first, so a bad one is reported before anything about the output.
    let troots = template_roots()?;
    let (bytes, canon) = read_template(&template_arg, &troots)?;
    let template = Template::open(bytes).map_err(|e| {
        format!(
            "the template could not be opened: {}",
            crate::safe(&e.to_string())
        )
    })?;
    let (kind, ext_ok): (&str, &[&str]) = match template.kind() {
        TemplateKind::Docx => ("docx", &["docx", "dotx"]),
        _ => ("xlsx", &["xlsx", "xltx"]),
    };
    let ext = ext_of(&canon);
    if !ext_ok.contains(&ext.as_str()) {
        return Err(format!(
            "the template is named .{ext} but is a {} file. Name it .{}.",
            if kind == "docx" { "Word" } else { "Excel" },
            ext_ok[0]
        ));
    }

    // The output: the rules of write_office_file, and the template's kind.
    let wroots = roots()?;
    let dest = crate::mcp_write::resolve_output(&path_arg, kind, overwrite, &wroots).map_err(
        |e| {
            if e.contains("must have the extension") {
                format!("{e} (the output is the same kind as the template: a {kind} template fills into a .{kind} file)")
            } else {
                e
            }
        },
    )?;
    if std::fs::canonicalize(&dest).is_ok_and(|d| d == canon) {
        return Err("`path` is the template itself; choose another output file".into());
    }
    let opts = fill_options(missing, &lim, budget)?;
    if Instant::now() >= budget.deadline {
        return Err(timeout_text(&path_arg, budget));
    }
    hold_output_folder(&dest, &wroots, overwrite)?;
    let shown = dest.display().to_string();
    let crate::write::Output { sink, temp } =
        crate::write::open_output(&dest, &shown).map_err(|(_, m)| m)?;
    let mut report = FillReport::default();
    let result = template
        .fill_to_report(&data, &opts, sink)
        .map(|(mut s, r)| {
            report = r;
            s.flush()
        })
        .map_err(|e| {
            (
                fill_code(&e),
                fill_error(&e, &template_arg, &path_arg, budget),
            )
        })
        .and_then(|r| r.map_err(|e| (74, format!("{shown}: {e}"))));
    crate::write::finish_output(result, false, temp, &shown).map_err(|(_, m)| m)?;

    let meta = std::fs::symlink_metadata(&dest)
        .ok()
        .filter(|m| m.is_file());
    let size = meta.as_ref().map_or(0, std::fs::Metadata::len);
    let mut text = format!(
        "Filled {} from {} ({kind}, {} bytes).\n",
        dest.display(),
        canon.display(),
        group(size)
    );
    text.push_str(&warnings_text(&report));
    if meta.is_some() {
        text.push_str(&crate::mcp_write::read_back(&dest, kind, 0, budget));
    }
    Ok(text)
}

/// Where templates are read from: the template setting if there is one, else the write folders.
fn template_roots() -> Result<Vec<PathBuf>, String> {
    if std::env::var_os(TEMPLATE_ROOTS_ENV).is_some() {
        roots_from(TEMPLATE_ROOTS_ENV, "read")
    } else {
        roots()
    }
}

fn fill_code(e: &fetlar::Error) -> u8 {
    match e {
        fetlar::Error::TooLarge(_) | fetlar::Error::Timeout(_) => 75,
        fetlar::Error::Io { .. } => 74,
        _ => 65,
    }
}

/// A fill failure as text for the model.
fn fill_error(e: &fetlar::Error, template: &str, out: &str, budget: &Budget) -> String {
    let msg = e
        .to_string()
        .lines()
        .map(crate::safe)
        .collect::<Vec<_>>()
        .join("\n");
    match e {
        fetlar::Error::Timeout(_) => timeout_text(out, budget),
        fetlar::Error::TooLarge(_) => format!(
            "The fill is over a safety limit: {msg}. Limits are set by {MAX_ITER_ENV}, {MAX_OUTPUT_ENV}, {MAX_UNCOMPRESSED_ENV}, {MAX_TEXT_ENV} and {MAX_TEMPLATE_ENV}; fill less data per call."
        ),
        _ if msg.contains("External references") => format!(
            "{template}: the template refers to things outside the file or carries things this tool does not keep (embedded objects, external workbooks or data connections, fields that read other files, macros, add-ins): {msg}"
        ),
        _ if msg.contains("formula that is not allowed") => format!(
            "{template}: {msg}. Formulas in a template go through the same check as formulas written by write_office_file; remove or replace this one in the template."
        ),
        _ => {
            let mut s = format!("Could not fill {template}: {msg}.");
            if msg.contains("no value for") {
                s.push_str(" Add these names to `data`, or pass missing: \"empty\" (or \"leave\") if a value may be absent.");
            } else if msg.contains("longer than") {
                s.push_str(&format!(" The limit is set by {MAX_TEXT_ENV}."));
            }
            s.push_str(" Call describe_write_format with kind \"template\" for the syntax.");
            s
        }
    }
}

/// The warnings of a fill: a count and a JSON list of kind, location (the part of the file) and message.
fn warnings_text(report: &FillReport) -> String {
    if report.warnings.is_empty() {
        return "Warnings: none.\n".to_string();
    }
    let list: Vec<Value> = report
        .warnings
        .iter()
        .take(50)
        .map(|w| {
            json!({
                "kind": format!("{:?}", w.kind).to_ascii_lowercase(),
                "location": crate::safe(&w.part),
                "message": crate::safe(&w.message),
            })
        })
        .collect();
    let more = report.warnings.len().saturating_sub(list.len());
    let mut s = format!(
        "Warnings ({}): {}\n",
        report.warnings.len(),
        Value::Array(list)
    );
    if more > 0 {
        s.push_str(&format!("(and {more} more)\n"));
    }
    s
}

fn ext_of(p: &Path) -> String {
    p.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

/// The template's bytes and canonical path: inside a root, opened without following a link, one name.
fn read_template(arg: &str, roots: &[PathBuf]) -> Result<(Vec<u8>, PathBuf), String> {
    if arg.contains('\0') {
        return Err("`template` has a NUL character".into());
    }
    let ext = ext_of(Path::new(arg.trim()));
    if MACRO_EXTENSIONS.contains(&ext.as_str()) {
        return Err(format!(
            "macro-enabled files (.{ext}) are not accepted as templates. Save the template as .docx, .dotx, .xlsx or .xltx without macros."
        ));
    }
    if !TEMPLATE_EXTENSIONS.contains(&ext.as_str()) {
        return Err(format!(
            "a template must be a .docx, .dotx, .xlsx or .xltx file; got \"{}\"",
            clip(arg)
        ));
    }
    let mut p = expand_home(arg.trim());
    if p.is_relative() {
        p = roots[0].join(p);
    }
    let max = max_template_bytes();
    // One message for a missing file, a file outside the folders, a link out of them and a special file.
    let missing = || {
        format!(
            "no template file \"{}\" inside the allowed folders ({}; {TEMPLATE_ROOTS_ENV} or the write folders). It must be a regular file with a single name, not a link.",
            clip(arg),
            crate::mcp_write::allowed_list(roots)
        )
    };
    let (bytes, canon) = read_picture_file(&p, roots, max).map_err(|e| {
        if e.kind() == std::io::ErrorKind::FileTooLarge {
            format!(
                "the template is over the {} MB limit ({MAX_TEMPLATE_ENV})",
                max / (1024 * 1024)
            )
        } else {
            missing()
        }
    })?;
    if !inside(&canon, roots) || !TEMPLATE_EXTENSIONS.contains(&ext_of(&canon).as_str()) {
        return Err(missing());
    }
    Ok((bytes, canon))
}

/// `data` as an object: the object itself, or JSON text of one.
fn data_object(v: Option<&Value>, lim: &Limits) -> Result<Value, String> {
    let data = match v {
        None | Some(Value::Null) => {
            return Err("`data` is required: an object with the values of the placeholders, e.g. {\"name\": \"Sara\"}".into())
        }
        Some(Value::Object(m)) => Value::Object(m.clone()),
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(v @ Value::Object(_)) => v,
            _ => return Err("`data` must be a JSON object (it was text that is not one)".into()),
        },
        Some(_) => return Err("`data` must be a JSON object, e.g. {\"name\": \"Sara\"}".into()),
    };
    let size = serde_json::to_vec(&data).map_err(|e| e.to_string())?.len();
    if size > lim.input {
        return Err(format!(
            "`data` is {} MB, over the {} MB limit ({MAX_INPUT_ENV}). Fill fewer records per call.",
            size / (1024 * 1024),
            lim.input / (1024 * 1024)
        ));
    }
    Ok(data)
}

/// Every value that is a `data:image/...` picture is a PNG, JPEG, GIF or BMP within the caps (size, pixels,
/// number, total); the first problem is reported with its place in `data`.
fn check_pictures(data: &Value, lim: &Limits) -> Result<(), String> {
    struct Seen {
        distinct: std::collections::HashSet<u64>,
        total: usize,
    }
    fn go(v: &Value, at: &mut String, lim: &Limits, seen: &mut Seen) -> Result<(), String> {
        match v {
            Value::String(s) if s.len() > 11 && s.starts_with("data:image/") => {
                picture(s, at, lim, seen)
            }
            Value::Object(m) => {
                for (k, c) in m {
                    let before = at.len();
                    at.push('.');
                    at.push_str(k);
                    go(c, at, lim, seen)?;
                    at.truncate(before);
                }
                Ok(())
            }
            Value::Array(a) => {
                for (i, c) in a.iter().enumerate() {
                    let before = at.len();
                    at.push_str(&format!("[{i}]"));
                    go(c, at, lim, seen)?;
                    at.truncate(before);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
    fn picture(src: &str, at: &str, lim: &Limits, seen: &mut Seen) -> Result<(), String> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        src.hash(&mut h);
        if !seen.distinct.insert(h.finish()) {
            return Ok(());
        }
        let (head, body) = src
            .split_once(',')
            .ok_or_else(|| format!("{at}: a picture looks like data:image/png;base64,AAAA..."))?;
        if !head.to_ascii_lowercase().ends_with(";base64") {
            return Err(format!(
                "{at}: only base64 data: pictures are accepted (data:image/png;base64,...)"
            ));
        }
        if body.len() / 4 * 3 > lim.picture + 3 {
            return Err(format!(
                "{at}: the picture is over the {} MB limit ({MAX_PICTURE_ENV})",
                lim.picture / (1024 * 1024)
            ));
        }
        let bytes = base64(body).ok_or_else(|| format!("{at}: the picture is not valid base64"))?;
        if bytes.len() > lim.picture {
            return Err(format!(
                "{at}: the picture is over the {} MB limit ({MAX_PICTURE_ENV})",
                lim.picture / (1024 * 1024)
            ));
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
        if seen.distinct.len() > MAX_PICTURES {
            return Err(format!("{at}: more than {MAX_PICTURES} different pictures"));
        }
        seen.total += bytes.len();
        if seen.total > lim.pictures_total {
            return Err(format!(
                "{at}: the pictures together are over {PICTURES_TOTAL_MB} MB"
            ));
        }
        Ok(())
    }
    let mut seen = Seen {
        distinct: std::collections::HashSet::new(),
        total: 0,
    };
    go(data, &mut String::from("data"), lim, &mut seen)
}
