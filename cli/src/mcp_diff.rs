//! The `compare_office_files` tool: what changed between two Word, Excel, CSV or TSV files, as the same
//! JSON `fetlar diff -f json` prints, with a short summary on top.
//!
//! It is a read tool: both files are read like `read_office_file` reads one (any local path, absolute,
//! relative or `~/`), in the isolated call process with its time and memory limits and the reader's size
//! limits. Nothing is written.

use crate::mcp::Budget;
use fetlar::diff::{diff_bytes_as, DiffOptions, DiffReport};
use fetlar::InputFormat;
use serde_json::{json, Value};
use std::path::PathBuf;

/// Changes returned per call unless the agent asks for another amount.
const DEFAULT_MAX_CHANGES: usize = 200;
const MAX_CHANGES_CEILING: usize = 2000;

pub fn tools() -> Vec<Value> {
    let path = |which: &str| {
        json!({
            "type": "string",
            "description": format!("The {which} file: .docx, .xlsx, .xls, .csv or .tsv. Absolute, relative to the server's working directory, or starting with ~/.")
        })
    };
    vec![json!({
        "name": "compare_office_files",
        "title": "Compare two Office files",
        "description": "Compare two files by what people see and return what changed: paragraphs with the changed words, table cells, moved paragraphs and notes under their heading (Word); cells by displayed value and formula, inserted or deleted rows, added or renamed sheets (Excel, .xls, CSV, TSV). Pairs that compare: two Word files, two workbooks (.xlsx or .xls), two delimited files (.csv or .tsv). Returns a summary and the JSON of `fetlar diff -f json`; long results come in parts (use offset). Reads only.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "old_path": path("old"),
                "new_path": path("new"),
                "formatting": { "type": "boolean", "default": false, "description": "Also report formatting-only changes (a paragraph that became a heading, a changed heading level)." },
                "hidden": { "type": "boolean", "default": false, "description": "Include what the author hid: hidden sheets, rows and columns and Word hidden text." },
                "max_changes": { "type": "integer", "minimum": 1, "maximum": MAX_CHANGES_CEILING, "default": DEFAULT_MAX_CHANGES, "description": "Most changes to return in this call." },
                "offset": { "type": "integer", "minimum": 0, "default": 0, "description": "Number of changes to skip, to continue after a cut." }
            },
            "required": ["old_path", "new_path"],
            "additionalProperties": false
        },
        "annotations": { "readOnlyHint": true, "openWorldHint": false }
    })]
}

fn path_of(args: &Value, key: &str) -> Result<PathBuf, String> {
    let p = args
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("`{key}` is required"))?;
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            return Ok(PathBuf::from(home).join(rest));
        }
    }
    Ok(PathBuf::from(p))
}

/// "12 changes: 8 edited, 2 added, 1 removed, 1 moved."
fn summary(r: &DiffReport) -> String {
    if r.is_identical() {
        return "No differences: the two files are identical.".into();
    }
    format!("{}.", r.summary())
}

pub fn call(args: &Value, budget: &Budget) -> Result<String, String> {
    let (old, new) = (path_of(args, "old_path")?, path_of(args, "new_path")?);
    let flag = |k: &str| args.get(k).and_then(Value::as_bool).unwrap_or(false);
    let int = |k: &str, default: usize| match args.get(k) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_u64()
            .map(|n| n as usize)
            .ok_or_else(|| format!("`{k}` must be a whole number")),
    };
    let max = int("max_changes", DEFAULT_MAX_CHANGES)?.clamp(1, MAX_CHANGES_CEILING);
    let offset = int("offset", 0)?;
    let read = |p: &PathBuf| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    let (a, b) = (read(&old)?, read(&new)?);
    let opts = DiffOptions {
        ignore_formatting: !flag("formatting"),
        read: fetlar::Options {
            hidden: flag("hidden"),
            deadline: Some(budget.deadline),
            ..crate::base_options()
        },
    };
    let report = diff_bytes_as(
        a,
        InputFormat::from_path(&old),
        b,
        InputFormat::from_path(&new),
        &opts,
    )
    .map_err(|e| match e {
        fetlar::Error::Timeout(_) => format!(
            "Comparing took longer than {} s and was stopped. Set {} to allow more time.",
            crate::mcp::secs(budget.limit),
            crate::mcp::TIMEOUT_ENV
        ),
        e => format!("{} and {}: {e}", old.display(), new.display()),
    })?;
    let total = report.changes.len();
    let head = format!(
        "Compared {} (old) with {} (new): {}",
        old.display(),
        new.display(),
        summary(&report)
    );
    if offset >= total && total > 0 {
        return Ok(format!(
            "{head}\n\n[Nothing left: there are {total} changes.]"
        ));
    }
    let end = offset.saturating_add(max).min(total);
    let shown = DiffReport {
        kind: report.kind,
        changes: report
            .changes
            .get(offset..end)
            .map(<[fetlar::diff::Change]>::to_vec)
            .unwrap_or_default(),
    };
    let mut out = format!("{head}\n");
    if offset > 0 || end < total {
        out.push_str(&format!(
            "Showing changes {} to {end} of {total}.\n",
            offset.saturating_add(1)
        ));
    }
    out.push('\n');
    out.push_str(&shown.to_json_with_summary(false, report.counts()));
    if end < total {
        out.push_str(&format!(
            "\n\n[Cut after change {end} of {total}. Call compare_office_files again with offset={end} to continue.]"
        ));
    }
    Ok(out)
}
