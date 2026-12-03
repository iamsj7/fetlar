//! The `edit_office_file` tool of `fetlar mcp`: change text in a Word or PowerPoint file, or cells in an
//! Excel file, in place and offline.
//!
//! The model that calls it may have been prompt-injected and the file may be hostile, so:
//!
//! - The file is read from under the write folders (`FETLAR_MCP_WRITE_ROOTS`, else the working directory)
//!   through the same no-follow open as pictures: a regular file with one name, `.docx` `.xlsx` or `.pptx`,
//!   at most `FETLAR_MCP_MAX_INPUT_MB`. Macro-enabled files are refused, by name and by content (a VBA
//!   project part or a macro-enabled content type).
//! - The output follows the rules of `write_office_file` (`resolve_output`, the held output folder, no
//!   replacing without `overwrite`) and is the same kind as the input.
//! - Word edits are tracked changes unless `track` is false, and the author is "AI (Fetlar)" unless given,
//!   so a person reviews them. A digitally signed file is refused (the tool cannot force it).
//! - Formulas go through the same check as the formulas of `write_office_file`.
//! - The edits are all-or-nothing, bounded by the call's deadline and the library's limits.

use crate::mcp::Budget;
use crate::mcp_write::{
    clip, expand_home, group, hold_output_folder, inside, limits, read_picture_file, roots,
    timeout_text, unknown_keys, watchdog, DoneOnDrop, Scratch,
};
use fetlar::edit::{edit, from_values, CellValue, Edit, EditOptions};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

pub const ARGUMENTS: [&str; 6] = ["path", "output", "overwrite", "edits", "track", "author"];
const EXTENSIONS: [&str; 3] = ["docx", "xlsx", "pptx"];
const MACRO_EXTENSIONS: [&str; 6] = ["docm", "dotm", "xlsm", "xltm", "xlam", "pptm"];
/// The author of tracked changes and comments unless the call gives one.
const DEFAULT_AUTHOR: &str = "AI (Fetlar)";

pub fn tool() -> Value {
    json!({
        "name": "edit_office_file",
        "title": "Edit a Word, Excel or PowerPoint file in place",
        "description": "Change one thing in an existing .docx, .xlsx or .pptx; everything else stays byte for byte. Word: replace text, insert a paragraph or table row after text, delete a paragraph, comment, accept or reject tracked changes; edits are TRACKED CHANGES (author \"AI (Fetlar)\") unless track is false. Excel: set a cell's value or formula, style kept. PowerPoint: replace text in slides and notes (untracked). All-or-nothing: any edit that cannot apply writes nothing. Writes a NEW file inside the allowed folders; returns what changed and a read-back. Signed and macro files are refused.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "The file to edit: a .docx, .xlsx or .pptx inside the allowed folder(s) (relative to the first one, or absolute)." },
                "output": { "type": "string", "description": "The edited file to write: same kind and extension as `path`, inside an allowed folder; the folder must exist." },
                "overwrite": { "type": "boolean", "default": false, "description": "Replace the output file if it exists." },
                "edits": {
                    "type": "array",
                    "description": "The edits, applied in order. {op:\"replace\", find, with, expect?, slide?, notes?} (Word, PowerPoint; every match, `expect` fails unless exactly that many; slide limits it to slide N from 1; notes to speaker notes) | {op:\"set\", cell:\"Sheet!B3\" or \"B3\", value | formula} (Excel; value is a number, text or true/false; formula has no leading =) | {op:\"insert_paragraph_after\", find, text} (Word; the one paragraph that contains find) | {op:\"delete_paragraph\", find} (Word) | {op:\"insert_row_after\", find, cells:[...]} (Word table; one text per cell) | {op:\"comment\", find, text} (Word) | {op:\"accept_changes\"} | {op:\"reject_changes\"} (Word). At most 10,000. A JSON string of the list is also accepted.",
                    "items": { "type": "object", "additionalProperties": true }
                },
                "track": { "type": "boolean", "default": true, "description": "Word: make text edits tracked changes (default true). false makes plain edits." },
                "author": { "type": "string", "default": DEFAULT_AUTHOR, "description": "Author name on tracked changes and comments." }
            },
            "required": ["path", "output", "edits"],
            "additionalProperties": false
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false }
    })
}

fn ext_of(p: &Path) -> String {
    p.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

fn code_text(e: &fetlar::Error, budget: &Budget, out: &str) -> String {
    let msg = e
        .to_string()
        .lines()
        .map(crate::safe)
        .collect::<Vec<_>>()
        .join("\n");
    match e {
        fetlar::Error::Timeout(_) => timeout_text(out, budget),
        fetlar::Error::TooLarge(_) => format!("The edit is over a safety limit: {msg}."),
        _ => format!("Could not edit the file: {msg}. Nothing was written."),
    }
}

/// The edits as the library takes them: a list, or the text of one.
fn edit_list(v: Option<&Value>) -> Result<Vec<Edit>, String> {
    let list: Vec<Value> = match v {
        None | Some(Value::Null) => {
            return Err("`edits` is required: a list such as [{\"op\":\"replace\",\"find\":\"30 days\",\"with\":\"45 days\"}]".into())
        }
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Array(a)) => a,
            _ => return Err("`edits` must be a list of edits (it was text that is not one)".into()),
        },
        Some(_) => return Err("`edits` must be a list of edits".into()),
    };
    from_values(&list).map_err(|e| crate::safe(&e.to_string()))
}

pub fn call(args: &Value, budget: &Budget) -> Result<String, String> {
    let obj = args.as_object().ok_or("arguments must be an object")?;
    unknown_keys(obj, &ARGUMENTS, "argument")?;
    let text_arg = |key: &str, hint: &str| -> Result<String, String> {
        obj.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .ok_or_else(|| format!("`{key}` is required: {hint}"))
    };
    let path_arg = text_arg("path", "the file to edit, e.g. \"contract.docx\"")?;
    let out_arg = text_arg("output", "the file to write, e.g. \"contract-v2.docx\"")?;
    let flag = |key: &str, default: bool| -> Result<bool, String> {
        match obj.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(format!("`{key}` must be true or false")),
        }
    };
    let overwrite = flag("overwrite", false)?;
    let track = flag("track", true)?;
    let author = match obj.get("author") {
        None | Some(Value::Null) => DEFAULT_AUTHOR.to_string(),
        Some(Value::String(s)) if !s.trim().is_empty() => {
            if s.chars().count() > 100 || s.chars().any(char::is_control) {
                return Err("`author` must be a short name without control characters".into());
            }
            s.trim().to_string()
        }
        Some(_) => return Err("`author` must be text".into()),
    };
    let edits = edit_list(obj.get("edits"))?;
    let lim = limits();
    // From here on the call is bounded: the scratch folder exists and the watchdog is running.
    let scratch = Scratch::new()?;
    let done = Arc::new(AtomicBool::new(false));
    let _done = DoneOnDrop(Arc::clone(&done));
    watchdog(budget, &out_arg, scratch.dir.clone(), Arc::clone(&done));

    // The input: read first, so a bad one is reported before anything about the output.
    let wroots = roots()?;
    let ext_in = ext_of(Path::new(path_arg.trim()));
    if MACRO_EXTENSIONS.contains(&ext_in.as_str()) {
        return Err(format!(
            "macro-enabled files (.{ext_in}) are not edited by this tool. Save a copy as .docx, .xlsx or .pptx without macros."
        ));
    }
    if !EXTENSIONS.contains(&ext_in.as_str()) {
        return Err(format!(
            "`path` must be a .docx, .xlsx or .pptx file; got \"{}\"",
            clip(&path_arg)
        ));
    }
    let mut p = expand_home(path_arg.trim());
    if p.is_relative() {
        p = wroots[0].join(p);
    }
    let missing = || {
        format!(
            "no file \"{}\" inside the allowed folders ({}). It must be a regular file with a single name, not a link.",
            clip(&path_arg),
            crate::mcp_write::allowed_list(&wroots)
        )
    };
    let (bytes, canon) = read_picture_file(&p, &wroots, lim.input).map_err(|e| {
        if e.kind() == std::io::ErrorKind::FileTooLarge {
            format!(
                "the file is over the {} MB limit (FETLAR_MCP_MAX_INPUT_MB)",
                lim.input / (1024 * 1024)
            )
        } else {
            missing()
        }
    })?;
    if !inside(&canon, &wroots) || ext_of(&canon) != ext_in {
        return Err(missing());
    }
    // A macro-enabled package keeps its macros under any name: look inside, not only at the extension.
    if fetlar::edit::has_macros(&bytes).map_err(|e| crate::safe(&e.to_string()))? {
        return Err(format!(
            "the file holds macros (a VBA project), although it is named .{ext_in}; macro files are not edited by this tool. Save a copy without macros."
        ));
    }
    let kind = ext_in.as_str();

    // The output: the rules of write_office_file, and the input's kind.
    let dest = crate::mcp_write::resolve_output(&out_arg, kind, overwrite, &wroots).map_err(|e| {
        if e.contains("must have the extension") {
            format!("{e} (the output is the same kind as the input: edit a .{kind} file into a .{kind} file)")
        } else {
            e
        }
    })?;

    // Formulas are checked like those of write_office_file.
    if edits.iter().any(|e| {
        matches!(
            e,
            Edit::Set {
                value: CellValue::Formula(_),
                ..
            }
        )
    }) {
        let names =
            fetlar::edit::workbook_names(&bytes).map_err(|e| crate::safe(&e.to_string()))?;
        for (i, e) in edits.iter().enumerate() {
            if let Edit::Set {
                value: CellValue::Formula(f),
                cell,
            } = e
            {
                if let Some(why) = crate::mcp_formula::formula_problem(
                    f,
                    &names.sheets,
                    &names.tables,
                    &names.defined_names,
                ) {
                    return Err(format!(
                        "Edit {}: the formula for {} is not allowed: {why}",
                        i + 1,
                        crate::safe(cell)
                    ));
                }
            }
        }
    }

    let opts = EditOptions {
        track,
        author,
        date: None,
        force: false,
        limits: fetlar::Limits::default(),
        deadline: Some(budget.deadline),
    };
    if Instant::now() >= budget.deadline {
        return Err(timeout_text(&out_arg, budget));
    }
    let (new, report) =
        edit(&bytes, None, &edits, &opts).map_err(|e| code_text(&e, budget, &out_arg))?;
    let max_out = 100 * 1024 * 1024;
    if new.len() > max_out {
        return Err("the edited file is over 100 MB; nothing was written".into());
    }
    hold_output_folder(&dest, &wroots, overwrite)?;
    let shown = dest.display().to_string();
    let crate::write::Output { mut sink, temp } =
        crate::write::open_output(&dest, &shown).map_err(|(_, m)| m)?;
    let result = sink
        .write_all(&new)
        .and_then(|()| sink.flush())
        .map_err(|e| (74, format!("{shown}: {e}")));
    drop(sink);
    crate::write::finish_output(result, false, temp, &shown).map_err(|(_, m)| m)?;

    let mut text = format!(
        "Edited {} into {} ({kind}, {} bytes).\n",
        canon.display(),
        dest.display(),
        group(new.len() as u64)
    );
    for ap in &report.applied {
        text.push_str(&crate::safe(&crate::edit::describe(
            edits.get(ap.edit.saturating_sub(1)),
            ap,
        )));
        text.push('\n');
    }
    if report.tracked {
        text.push_str(&format!(
            "The text edits are tracked changes by {}: a person can review them in Word.\n",
            crate::safe(&opts.author)
        ));
    }
    for n in &report.notes {
        text.push_str(&crate::safe(n));
        text.push('\n');
    }
    if let Some(d) = crate::edit::compare(&bytes, &new, Some(budget.deadline)) {
        text.push_str(&format!("Compared with the original: {}\n", d.summary()));
        let detail = d.to_text();
        let detail: String = detail.chars().take(3000).collect();
        if !detail.trim().is_empty() {
            text.push_str(&detail);
            text.push('\n');
        }
    }
    if std::fs::symlink_metadata(&dest).is_ok_and(|m| m.is_file()) {
        text.push_str(&crate::mcp_write::read_back(&dest, kind, 0, budget));
    }
    Ok(text)
}
