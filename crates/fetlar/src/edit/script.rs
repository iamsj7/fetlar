//! The JSON edit script: a list of edits, as the MCP tool `edit_office_file` takes them.

use super::{CellValue, Edit, MAX_EDITS};
use crate::error::{invalid, too_large, Result};
use serde_json::{Map, Value};

/// Parse an edit script: a JSON array of edits, or an object with an `edits` array.
pub fn parse_script(json: &str) -> Result<Vec<Edit>> {
    let v: Value = serde_json::from_str(json)
        .map_err(|e| invalid(format!("The edit script is not valid JSON ({e})")))?;
    let list =
        match &v {
            Value::Array(a) => a,
            Value::Object(o) => match o.get("edits") {
                Some(Value::Array(a)) => a,
                _ => return Err(invalid(
                    "The edit script must be a list of edits, or an object with an \"edits\" list",
                )),
            },
            _ => return Err(invalid("The edit script must be a list of edits")),
        };
    from_values(list)
}

/// The same from values already parsed (the MCP tool).
pub fn from_values(list: &[Value]) -> Result<Vec<Edit>> {
    if list.len() > MAX_EDITS {
        return Err(too_large(format!(
            "An edit script holds at most {MAX_EDITS} edits; this one has {}",
            list.len()
        )));
    }
    list.iter()
        .enumerate()
        .map(|(i, v)| one(v).map_err(|e| invalid(format!("Edit {}: {e}", i + 1))))
        .collect()
}

fn keys(o: &Map<String, Value>, allowed: &[&str]) -> Result<()> {
    for k in o.keys() {
        if k != "op" && !allowed.contains(&k.as_str()) {
            return Err(invalid(format!(
                "\"{k}\" is not a field of this edit (fields: {})",
                allowed.join(", ")
            )));
        }
    }
    Ok(())
}

fn text(o: &Map<String, Value>, k: &str) -> Result<String> {
    match o.get(k) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(invalid(format!("\"{k}\" must be text"))),
        None => Err(invalid(format!("\"{k}\" is required"))),
    }
}

fn find(o: &Map<String, Value>) -> Result<String> {
    let s = text(o, "find")?;
    if s.is_empty() {
        return Err(invalid("\"find\" must not be empty"));
    }
    Ok(s)
}

fn one(v: &Value) -> Result<Edit> {
    let o = v
        .as_object()
        .ok_or_else(|| invalid("an edit must be an object with an \"op\""))?;
    let op = o
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("\"op\" is required"))?;
    match op {
        "replace" => {
            keys(o, &["find", "with", "expect", "slide", "notes"])?;
            let count = |k: &str| -> Result<Option<usize>> {
                match o.get(k) {
                    None | Some(Value::Null) => Ok(None),
                    Some(n) => n
                        .as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .map(Some)
                        .ok_or_else(|| invalid(format!("\"{k}\" must be a whole number"))),
                }
            };
            let notes = match o.get("notes") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return Err(invalid("\"notes\" must be true or false")),
            };
            let slide = count("slide")?;
            if slide == Some(0) {
                return Err(invalid("\"slide\" starts at 1"));
            }
            Ok(Edit::Replace {
                find: find(o)?,
                with: text(o, "with")?,
                expect: count("expect")?,
                slide,
                notes,
            })
        }
        "set" => {
            keys(o, &["cell", "value", "formula"])?;
            let cell = text(o, "cell")?;
            let value = match (o.get("value"), o.get("formula")) {
                (Some(_), Some(_)) => {
                    return Err(invalid("give either \"value\" or \"formula\", not both"))
                }
                (Some(Value::Number(n)), None) => CellValue::Number(
                    n.as_f64()
                        .filter(|f| f.is_finite())
                        .ok_or_else(|| invalid("\"value\" is not a usable number"))?,
                ),
                (Some(Value::String(s)), None) => CellValue::Text(s.clone()),
                (Some(Value::Bool(b)), None) => CellValue::Bool(*b),
                (None, Some(Value::String(f))) => {
                    CellValue::Formula(f.trim_start_matches('=').to_string())
                }
                (Some(_), None) => {
                    return Err(invalid("\"value\" must be a number, text or true or false"))
                }
                (None, Some(_)) => return Err(invalid("\"formula\" must be text")),
                (None, None) => return Err(invalid("\"value\" or \"formula\" is required")),
            };
            Ok(Edit::Set { cell, value })
        }
        "insert_paragraph_after" => {
            keys(o, &["find", "text"])?;
            Ok(Edit::InsertParagraphAfter {
                find: find(o)?,
                text: text(o, "text")?,
            })
        }
        "delete_paragraph" => {
            keys(o, &["find"])?;
            Ok(Edit::DeleteParagraph { find: find(o)? })
        }
        "insert_row_after" => {
            keys(o, &["find", "cells"])?;
            let cells = match o.get("cells") {
                Some(Value::Array(a)) => a
                    .iter()
                    .map(|c| match c {
                        Value::String(s) => Ok(s.clone()),
                        Value::Number(n) => Ok(n.to_string()),
                        _ => Err(invalid("\"cells\" holds text or numbers")),
                    })
                    .collect::<Result<Vec<_>>>()?,
                _ => return Err(invalid("\"cells\" must be a list")),
            };
            Ok(Edit::InsertRowAfter {
                find: find(o)?,
                cells,
            })
        }
        "comment" => {
            keys(o, &["find", "text"])?;
            Ok(Edit::Comment {
                find: find(o)?,
                text: text(o, "text")?,
            })
        }
        "accept_changes" => {
            keys(o, &[])?;
            Ok(Edit::AcceptChanges)
        }
        "reject_changes" => {
            keys(o, &[])?;
            Ok(Edit::RejectChanges)
        }
        other => Err(invalid(format!(
            "unknown op \"{other}\" (replace, set, insert_paragraph_after, delete_paragraph, insert_row_after, comment, accept_changes, reject_changes)"
        ))),
    }
}
