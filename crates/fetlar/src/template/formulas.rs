//! Formulas a template carries, for a caller that wants to refuse some of them.
//!
//! The library never evaluates a formula and never writes one from data, but Excel does evaluate the ones
//! the template has (and the filler asks it to recalculate everything when the file opens). A caller that
//! cannot trust the template (a service that fills templates somebody else made) gives the fill a
//! [`FormulaScreen`]: a function that says why a formula is not acceptable. Every formula of the template is
//! shown to it before anything is written: cell formulas (shared masters and array formulas included),
//! defined names, data validations, conditional formats and the formulas of tables.

use crate::error::{invalid, Result};
use quick_xml::events::Event;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// What a formula may refer to by name.
#[derive(Clone, Copy, Debug)]
pub struct FormulaScope<'a> {
    pub sheets: &'a [String],
    pub tables: &'a [String],
    pub names: &'a [String],
}

type Check = dyn Fn(&str, &FormulaScope<'_>) -> Option<String> + Send + Sync;

/// A function that returns the reason a formula is refused, or `None` when it is fine.
#[derive(Clone)]
pub struct FormulaScreen(Arc<Check>);

impl FormulaScreen {
    pub fn new(
        f: impl Fn(&str, &FormulaScope<'_>) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        FormulaScreen(Arc::new(f))
    }
}

impl std::fmt::Debug for FormulaScreen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FormulaScreen(..)")
    }
}

/// The formulas of a workbook template, each distinct text once with its first place.
#[derive(Default)]
pub(super) struct Found {
    sheets: Vec<String>,
    tables: Vec<String>,
    names: Vec<String>,
    /// (part, place, formula)
    formulas: Vec<(String, String, String)>,
    seen: HashSet<String>,
    /// A part whose formulas could not be read: with a screen the fill is refused.
    problems: Vec<(String, String)>,
}

fn clip(s: &str) -> String {
    let t: String = s.chars().filter(|c| !c.is_control()).take(80).collect();
    if s.chars().count() > 80 {
        format!("{t}...")
    } else {
        t
    }
}

impl Found {
    /// Show every formula to the screen.
    pub fn screen(
        &self,
        screen: &FormulaScreen,
        left_out: &std::collections::HashSet<String>,
    ) -> Result<()> {
        if let Some((_, p)) = self.problems.iter().find(|(n, _)| !left_out.contains(n)) {
            return Err(invalid(format!(
                "The template's formulas could not be checked: {p}"
            )));
        }
        let scope = FormulaScope {
            sheets: &self.sheets,
            tables: &self.tables,
            names: &self.names,
        };
        let mut cache: HashMap<&str, Option<String>> = HashMap::new();
        for (part, place, f) in &self.formulas {
            let verdict = cache
                .entry(f.as_str())
                .or_insert_with(|| (screen.0)(f, &scope));
            if let Some(why) = verdict {
                return Err(invalid(format!(
                    "The template has a formula that is not allowed: {} ({place} in {part}: {})",
                    why.chars().filter(|c| !c.is_control()).collect::<String>(),
                    clip(f)
                )));
            }
        }
        Ok(())
    }

    fn add(&mut self, part: &str, place: String, formula: String) {
        let f = formula.trim().to_string();
        if !f.is_empty() && self.seen.insert(f.clone()) {
            self.formulas.push((part.to_string(), place, f));
        }
    }
}

/// Read the formulas of every part that is not positively binary data, whatever it is called: a worksheet may
/// be stored under any name and with any amount of white space before its first tag. A part that cannot be
/// read as UTF-8 XML is a problem, and with a screen the fill is refused.
pub(super) fn collect(
    ar: &mut super::Archive,
    entries: &[super::Entry],
    binary: &std::collections::HashSet<String>,
) -> Found {
    let mut found = Found::default();
    for e in entries {
        if e.name.ends_with('/') || binary.contains(&e.name) {
            continue;
        }
        let bytes = match super::read_part(ar, &e.name) {
            Ok(b) => b,
            Err(_) => {
                found
                    .problems
                    .push((e.name.clone(), format!("{} could not be read", e.name)));
                continue;
            }
        };
        let r = super::external::utf8_text(&bytes)
            .and_then(|(_, t)| read_part(&e.name, t.as_bytes(), &mut found));
        if let Err(m) = r {
            found
                .problems
                .push((e.name.clone(), format!("{} ({m})", e.name)));
        }
    }
    found
}

fn read_part(part: &str, bytes: &[u8], found: &mut Found) -> std::result::Result<(), String> {
    let v = quick_xml::XmlVersion::Implicit1_0;
    let mut r = quick_xml::Reader::from_reader(bytes);
    // Element names from the root down, the cell being read, and the formula being collected.
    let mut path: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut capture: Option<(String, String)> = None;
    let mut any = false;
    let mut name_attr = String::new();
    loop {
        let ev = r.read_event().map_err(|e| e.to_string())?;
        match ev {
            Event::Start(ref e) | Event::Empty(ref e) => {
                any = true;
                let local = e.local_name();
                let n = local.as_ref();
                let empty = matches!(ev, Event::Empty(_));
                let attr = |want: &str| -> std::result::Result<Option<String>, String> {
                    for a in e.attributes() {
                        let a = a.map_err(|e| e.to_string())?;
                        if a.key.local_name().as_ref() == want {
                            return Ok(Some(
                                a.normalized_value(v)
                                    .map_err(|e| e.to_string())?
                                    .into_owned(),
                            ));
                        }
                    }
                    Ok(None)
                };
                match n {
                    "c" => cell = attr("r")?.unwrap_or_default(),
                    "sheet" => {
                        if let Some(s) = attr("name")? {
                            found.sheets.push(s);
                        }
                    }
                    "table" if path.is_empty() => {
                        for k in ["displayName", "name"] {
                            if let Some(s) = attr(k)? {
                                found.tables.push(s);
                            }
                        }
                    }
                    "definedName" => {
                        name_attr = attr("name")?.unwrap_or_default();
                        found.names.push(name_attr.clone());
                    }
                    "cfvo" if attr("type")?.is_some_and(|t| t == "formula") => {
                        if let Some(val) = attr("val")? {
                            found.add(part, "a conditional format".into(), val);
                        }
                    }
                    _ => {}
                }
                if !empty {
                    let place = match n {
                        "f" if !cell.is_empty() => Some(format!("cell {cell}")),
                        "f" => Some("a formula".to_string()),
                        "definedName" => Some(format!("defined name {}", clip(&name_attr))),
                        "formula" | "formula1" | "formula2" => Some(
                            if path.iter().any(|p| p == "dataValidation") {
                                "a data validation"
                            } else if path
                                .iter()
                                .any(|p| p == "cfRule" || p == "conditionalFormatting")
                            {
                                "a conditional format"
                            } else {
                                "a formula"
                            }
                            .to_string(),
                        ),
                        "calculatedColumnFormula" => {
                            Some("a table's calculated column".to_string())
                        }
                        "totalsRowFormula" => Some("a table's totals row".to_string()),
                        _ => None,
                    };
                    if let Some(p) = place {
                        capture = Some((p, String::new()));
                    }
                    path.push(n.to_string());
                    if path.len() > 4096 {
                        return Err("it is nested too deep".into());
                    }
                }
            }
            Event::End(_) => {
                let closing = path.pop();
                if closing.as_deref() == Some("c") {
                    cell.clear();
                }
                if let (Some(c), Some((place, text))) = (closing.as_deref(), capture.take()) {
                    if matches!(
                        c,
                        "f" | "definedName"
                            | "formula"
                            | "formula1"
                            | "formula2"
                            | "calculatedColumnFormula"
                            | "totalsRowFormula"
                    ) {
                        found.add(part, place, text);
                    } else {
                        capture = Some((place, text));
                    }
                }
            }
            Event::Text(ref t) => {
                if let Some((_, s)) = capture.as_mut() {
                    s.push_str(&t.xml_content(v));
                }
            }
            Event::CData(ref t) => {
                if let Some((_, s)) = capture.as_mut() {
                    s.push_str(&t.xml_content(v));
                }
            }
            Event::GeneralRef(ref g) => {
                if let Some((_, s)) = capture.as_mut() {
                    let c = match g.resolve_char_ref().map_err(|e| e.to_string())? {
                        Some(c) => c,
                        None => match g.xml_content(v).as_ref() {
                            "amp" => '&',
                            "lt" => '<',
                            "gt" => '>',
                            "quot" => '"',
                            "apos" => '\'',
                            other => return Err(format!("unknown entity &{other};")),
                        },
                    };
                    s.push(c);
                }
            }
            Event::DocType(_) => return Err("it has a DOCTYPE".into()),
            Event::Eof => break,
            _ => {}
        }
    }
    if !any {
        return Err("it is not XML (no element)".into());
    }
    Ok(())
}
