//! `fetlar write` for kind xlsx: sheets of rows streamed from JSON into an `XlsxWriter`.
//!
//! The input is read in two passes. The first collects what a sheet needs before its rows (name, right to
//! left, column widths, merges, freeze), whatever the key order; the second streams the rows into the
//! writer, so no workbook is ever held in memory.

use super::{finish_output, is_broken_pipe, open_output, Args, Failure, Output};
use crate::mcp_formula::{formula_problem, plain_reference};
use fetlar::write::docx::Image;
use fetlar::write::xlsx::{
    parse_chart_ref, BorderSide, BorderStyle, Chart, ChartKind, ChartSeries, Color, Column,
    Compare, CondRule, DocProperties, HAlign, Highlight, Legend, LinkTarget, Picture, Placement,
    PrintSetup, Range, RowOptions, SheetOptions, SheetState, Stacking, StringMode, Style, StyleId,
    Table, Underline, VAlign, Validation, ValidationKind, XlsxOptions, XlsxWriter,
};
use fetlar::write::{Cached, Cell, DateTime};
use serde::de::{
    DeserializeSeed, Deserializer, Error as _, IgnoredAny, MapAccess, SeqAccess, Visitor,
};
use serde_json::value::RawValue;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[path = "xlsx_scan.rs"]
mod scan;

/// Exit code for input that uses something this writer does not do (yet).
pub(super) const UNSUPPORTED: u8 = 3;

pub(super) fn go(a: &Args, data: &[u8], name: &str) -> Result<(), Failure> {
    for (given, flag) in [
        (a.delimiter.is_some(), "--delimiter"),
        (a.no_bom, "--no-bom"),
        (a.lf, "--lf"),
        (a.encoding.is_some(), "--encoding"),
        (a.guard_formulas, "--guard-formulas"),
        (a.safe, "--safe"),
    ] {
        if given {
            let only = if flag == "--safe" { "docx" } else { "csv" };
            return Err((2, format!("{flag} is for {only} output only")));
        }
    }
    check_duplicates(data, name)?;
    let head = parse_head(data, name)?;
    check_head(&head)?;
    let mut head = head;
    if scan::needed(&head) {
        scan::run(data, &mut head);
    }
    let base = a
        .input()
        .parent()
        .map(Path::to_path_buf)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("."));
    let mut opts = XlsxOptions::default()
        .strings(if a.shared_strings {
            StringMode::Shared
        } else {
            StringMode::Inline
        })
        .date1904(head.date1904)
        .properties(head.props.clone());
    if let Some(c) = a.compression {
        opts = opts.compression(c);
    }
    opts = opts.large_file(a.large_file);
    opts.validate().map_err(|e| (2, e.to_string()))?;
    let out_name = a.output().to_string_lossy().into_owned();
    let Output { sink, temp } = open_output(a.output(), &out_name)?;
    // Without a temporary file (stdout, a device) the first bytes of the zip would go out before a later
    // error in the input is seen: hold them back so a failed write leaves nothing.
    let discard = Arc::new(AtomicBool::new(false));
    let sink: Box<dyn Write> = if temp.is_none() {
        Box::new(Held {
            inner: sink,
            buf: Vec::new(),
            discard: Arc::clone(&discard),
        })
    } else {
        sink
    };
    let (result, broken) = stream(data, name, &out_name, opts, head, sink, &discard, base);
    finish_output(result, broken, temp, &out_name)
}

/// Holds back the start of the output (up to 1 MB) until it is clear that the write works.
pub(super) struct Held {
    pub(super) inner: Box<dyn Write>,
    pub(super) buf: Vec<u8>,
    pub(super) discard: Arc<AtomicBool>,
}

const HOLD: usize = 1 << 20;

impl Write for Held {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.buf.len() + b.len() > HOLD {
            self.flush()?;
            if b.len() > HOLD {
                return self.inner.write(b);
            }
        }
        self.buf.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if !self.buf.is_empty() {
            self.inner.write_all(&self.buf)?;
            self.buf.clear();
        }
        self.inner.flush()
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if !self.discard.load(Ordering::Relaxed) {
            let _ = self.flush();
        }
    }
}

// ----------------------------------------------------------------------------------- duplicate keys

/// Walks the whole input and fails on an object that has the same key twice: which one wins would
/// otherwise depend on the reader.
struct NoDup;

impl<'de> DeserializeSeed<'de> for NoDup {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(NoDupVisitor)
    }
}

struct NoDupVisitor;

impl<'de> Visitor<'de> for NoDupVisitor {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JSON")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut seen: Vec<Cow<'de, str>> = Vec::new();
        while let Some(k) = map.next_key::<Cow<'de, str>>()? {
            if seen.contains(&k) {
                return Err(A::Error::custom(format!("duplicate key \"{k}\"")));
            }
            seen.push(k);
            map.next_value_seed(NoDup)?;
        }
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element_seed(NoDup)?.is_some() {}
        Ok(())
    }
    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
}

pub(super) fn check_duplicates(data: &[u8], name: &str) -> Result<(), Failure> {
    let mut de = serde_json::Deserializer::from_slice(data);
    NoDup
        .deserialize(&mut de)
        .and_then(|()| de.end())
        .map_err(|e| (65, super::json_msg(name, &e)))
}

// ------------------------------------------------------------------------------------------ first pass

struct SheetHead {
    name: String,
    rtl: bool,
    state: SheetState,
    cols: Vec<Option<ColHead>>,
    merges: Vec<String>,
    freeze: Option<(u32, u32)>,
    autofilter: Option<String>,
    tab_color: Option<Color>,
    gridlines: bool,
    /// Options by 0-based row, from `row_heights`, `hidden_rows` and `outline_rows`.
    row_opts: BTreeMap<u32, RowOptions>,
    outline_max: u8,
    hidden_cols: Vec<u32>,
    tables: Vec<Table>,
    validations: Vec<Validation>,
    conds: Vec<(fetlar::write::xlsx::Range, CondRule)>,
    print: Option<PrintSetup>,
    /// `auto_width`: every column without a width of its own is sized to its text.
    auto_width: bool,
    /// Widths measured from the cells (by column), when any column is sized automatically.
    auto_widths: Vec<Option<f64>>,
    images: Vec<ImageSpec>,
    charts: Vec<Chart>,
}

/// A picture of a sheet, before it is loaded.
struct ImageSpec {
    src: String,
    placement: Placement,
    alt: Option<String>,
}

#[derive(Default, Clone, Copy)]
struct ColHead {
    width: Option<f64>,
    /// `"width": "auto"`.
    auto: bool,
    hidden: bool,
}

struct Head {
    names: Vec<(String, String)>,
    sheets: Vec<SheetHead>,
    props: DocProperties,
    date1904: bool,
}

/// Marks an error message as "not supported" (exit code 3) instead of invalid input (65).
pub(super) const UNS: char = '\u{0}';

fn uns(what: &str, key: &str) -> String {
    format!("{UNS}xlsx {what} \"{key}\" is not supported by this writer yet")
}

/// An error message to its exit code and text.
pub(super) fn failure(m: String) -> Failure {
    match m.strip_prefix(UNS) {
        Some(rest) => (UNSUPPORTED, rest.to_string()),
        None => (65, m),
    }
}

fn unsupported(what: &str, key: &str) -> Failure {
    let valid = match what {
        "setting" => "sheets, properties, names, date1904",
        "property" => "title, subject, author, keywords, comments, company, created",
        "sheet setting" => "name, rows, rtl, state, hidden, gridlines, tab_color, freeze, merges, autofilter, cols, auto_width, row_heights, hidden_rows, hidden_cols, outline_rows, tables, validations, cond_formats, print, images, charts",
        "row setting" => "cells, height, hidden",
        "column setting" => "width (a number or \"auto\"), hidden",
        _ => "",
    };
    let more = if valid.is_empty() {
        String::new()
    } else {
        format!(". Valid keys here: {valid}")
    };
    (
        UNSUPPORTED,
        format!("xlsx {what} \"{key}\" is not supported by this writer yet{more}"),
    )
}

/// The sheets and settings of the input, before the rows.
fn parse_head(data: &[u8], name: &str) -> Result<Head, Failure> {
    let mut slot: Option<Failure> = None;
    let mut de = serde_json::Deserializer::from_slice(data);
    let r = de
        .deserialize_map(HeadVisitor { slot: &mut slot })
        .and_then(|h| de.end().map(|()| h));
    match (r, slot) {
        (_, Some(f)) => Err(f),
        (Ok(h), None) => Ok(h),
        (Err(e), None) => Err((65, super::json_msg(name, &e))),
    }
}

struct HeadVisitor<'s> {
    slot: &'s mut Option<Failure>,
}

impl<'de> Visitor<'de> for HeadVisitor<'_> {
    type Value = Head;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object with \"sheets\"")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Head, A::Error> {
        let mut head = Head {
            names: Vec::new(),
            sheets: Vec::new(),
            props: DocProperties::default(),
            date1904: false,
        };
        let mut seen = false;
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match &*key {
                "sheets" => {
                    if seen {
                        *self.slot = Some((65, "duplicate \"sheets\" in the input".into()));
                        return Err(A::Error::custom("duplicate sheets"));
                    }
                    seen = true;
                    head.sheets = map.next_value_seed(SheetsHead {
                        slot: &mut *self.slot,
                    })?;
                }
                "date1904" => head.date1904 = map.next_value::<bool>()?,
                "properties" => {
                    head.props = map.next_value_seed(PropsSeed {
                        slot: &mut *self.slot,
                    })?
                }
                "names" => {
                    let v = map.next_value::<Vec<Value>>()?;
                    for n in v {
                        let g = |k: &str| n.get(k).and_then(Value::as_str).map(str::to_string);
                        match (g("name"), g("ref")) {
                            (Some(a), Some(b)) => head.names.push((a, b)),
                            _ => {
                                *self.slot = Some((65, "a name needs \"name\" and \"ref\"".into()));
                                return Err(A::Error::custom("bad name"));
                            }
                        }
                    }
                }
                "kind" | "about" | "expect" | "asserts" | "informational" | "features" => {
                    map.next_value::<IgnoredAny>()?;
                }
                other => {
                    *self.slot = Some(unsupported("setting", other));
                    return Err(A::Error::custom("unsupported"));
                }
            }
        }
        if !seen {
            *self.slot = Some((65, "missing \"sheets\" in the input".into()));
            return Err(A::Error::custom("missing sheets"));
        }
        Ok(head)
    }
}

struct PropsSeed<'s> {
    slot: &'s mut Option<Failure>,
}

impl<'de> DeserializeSeed<'de> for PropsSeed<'_> {
    type Value = DocProperties;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<DocProperties, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for PropsSeed<'_> {
    type Value = DocProperties;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("\"properties\" as an object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<DocProperties, A::Error> {
        let mut p = DocProperties::default();
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            let v = map.next_value::<Option<Cow<'de, str>>>()?;
            let Some(v) = v else { continue };
            match &*key {
                "title" => p = p.title(&v),
                "subject" => p = p.subject(&v),
                "author" | "creator" => p = p.author(&v),
                "keywords" => p = p.keywords(&v),
                "comments" | "description" => p = p.comments(&v),
                "company" => p = p.company(&v),
                "created" => match DateTime::parse(&v) {
                    Ok(d) => p = p.created(d),
                    Err(e) => {
                        *self.slot = Some((65, format!("properties.created: {e}")));
                        return Err(A::Error::custom("bad date"));
                    }
                },
                other => {
                    *self.slot = Some(unsupported("property", other));
                    return Err(A::Error::custom("unsupported"));
                }
            }
        }
        Ok(p)
    }
}

struct SheetsHead<'s> {
    slot: &'s mut Option<Failure>,
}

impl<'de> DeserializeSeed<'de> for SheetsHead<'_> {
    type Value = Vec<SheetHead>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Vec<SheetHead>, D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for SheetsHead<'_> {
    type Value = Vec<SheetHead>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("\"sheets\" as a list of sheets")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<SheetHead>, A::Error> {
        let mut v = Vec::new();
        while let Some(s) = seq.next_element_seed(SheetHeadSeed {
            slot: &mut *self.slot,
        })? {
            v.push(s);
        }
        Ok(v)
    }
}

struct SheetHeadSeed<'s> {
    slot: &'s mut Option<Failure>,
}

impl<'de> DeserializeSeed<'de> for SheetHeadSeed<'_> {
    type Value = SheetHead;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<SheetHead, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for SheetHeadSeed<'_> {
    type Value = SheetHead;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a sheet as an object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<SheetHead, A::Error> {
        let mut s = SheetHead {
            name: String::new(),
            rtl: false,
            state: SheetState::Visible,
            cols: Vec::new(),
            merges: Vec::new(),
            freeze: None,
            autofilter: None,
            tab_color: None,
            gridlines: true,
            row_opts: BTreeMap::new(),
            outline_max: 0,
            hidden_cols: Vec::new(),
            tables: Vec::new(),
            validations: Vec::new(),
            conds: Vec::new(),
            print: None,
            auto_width: false,
            auto_widths: Vec::new(),
            images: Vec::new(),
            charts: Vec::new(),
        };
        let mut named = false;
        let bad = |slot: &mut Option<Failure>, m: String| {
            *slot = Some((65, m));
            A::Error::custom("bad sheet")
        };
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match &*key {
                "name" => {
                    s.name = map.next_value::<String>()?;
                    named = true;
                }
                "rtl" => s.rtl = map.next_value::<bool>()?,
                "hidden" => {
                    if map.next_value::<bool>()? {
                        s.state = SheetState::Hidden;
                    }
                }
                "state" => {
                    let v = map.next_value::<String>()?;
                    s.state = match v.to_ascii_lowercase().as_str() {
                        "visible" => SheetState::Visible,
                        "hidden" => SheetState::Hidden,
                        "veryhidden" | "very_hidden" => SheetState::VeryHidden,
                        _ => {
                            return Err(bad(
                                self.slot,
                                format!(
                                    "sheet state \"{v}\" must be visible, hidden or veryHidden"
                                ),
                            ))
                        }
                    };
                }
                "gridlines" => s.gridlines = map.next_value::<bool>()?,
                "tab_color" => {
                    let v = map.next_value::<String>()?;
                    match Color::parse(&v) {
                        Ok(c) => s.tab_color = Some(c),
                        Err(e) => return Err(bad(self.slot, e.to_string())),
                    }
                }
                "freeze" => {
                    let v = map.next_value::<Option<Vec<u32>>>()?;
                    match v.as_deref() {
                        None => {}
                        Some(&[r, c]) => s.freeze = Some((r, c)),
                        Some(_) => return Err(bad(self.slot, "freeze is [rows, columns]".into())),
                    }
                }
                "merges" => s.merges = map.next_value::<Vec<String>>()?,
                "autofilter" => s.autofilter = map.next_value::<Option<String>>()?,
                "cols" => {
                    let raw = map.next_value::<Vec<Option<Box<RawValue>>>>()?;
                    for c in raw {
                        let Some(c) = c else {
                            s.cols.push(None);
                            continue;
                        };
                        match col_head(c.get()) {
                            Ok(c) => s.cols.push(Some(c)),
                            Err(Ok(m)) => return Err(bad(self.slot, m)),
                            Err(Err(k)) => {
                                *self.slot = Some(unsupported("column setting", &k));
                                return Err(A::Error::custom("unsupported"));
                            }
                        }
                    }
                }
                "row_heights" => {
                    let m = map.next_value::<BTreeMap<String, f64>>()?;
                    for (k, h) in m {
                        let Some(r) = k.parse::<u32>().ok().filter(|r| *r >= 1) else {
                            return Err(bad(
                                self.slot,
                                format!("row_heights: \"{k}\" is not a row number"),
                            ));
                        };
                        let o = s.row_opts.entry(r - 1).or_default();
                        *o = o.height(h);
                    }
                }
                "hidden_rows" => {
                    for r in map.next_value::<Vec<u32>>()? {
                        if r == 0 {
                            return Err(bad(self.slot, "hidden_rows counts rows from 1".into()));
                        }
                        let o = s.row_opts.entry(r - 1).or_default();
                        *o = o.hidden();
                    }
                }
                "hidden_cols" => s.hidden_cols = map.next_value::<Vec<u32>>()?,
                "auto_width" => s.auto_width = map.next_value::<bool>()?,
                "outline_rows" => {
                    let v = map.next_value::<Vec<Value>>()?;
                    if let Err(m) = outline(&v, &mut s) {
                        return Err(bad(self.slot, m));
                    }
                }
                "tables" | "validations" | "cond_formats" | "print" | "images" | "charts" => {
                    let v = map.next_value::<Value>()?;
                    if let Err(m) = extras(&key, &v, &mut s) {
                        *self.slot = Some(match m.strip_prefix(UNS) {
                            Some(_) => failure(m),
                            None => (65, format!("{key}: {m}")),
                        });
                        return Err(A::Error::custom("bad sheet"));
                    }
                }
                "rows" | "about" => {
                    map.next_value::<IgnoredAny>()?;
                }
                other => {
                    *self.slot = Some(unsupported("sheet setting", other));
                    return Err(A::Error::custom("unsupported"));
                }
            }
        }
        if !named {
            return Err(bad(self.slot, "a sheet needs a \"name\"".into()));
        }
        Ok(s)
    }
}

/// A column entry. The error is a message, or (inner Err) the name of a key that is not supported.
fn col_head(raw: &str) -> Result<ColHead, Result<String, String>> {
    let v: serde_json::Map<String, serde_json::Value> = serde_json::from_str(raw)
        .map_err(|_| Ok("a column setting must be an object like {\"width\": 20}".to_string()))?;
    let mut c = ColHead::default();
    for (k, v) in v {
        match k.as_str() {
            "width" if v.as_str() == Some("auto") => c.auto = true,
            "width" => {
                c.width = Some(v.as_f64().ok_or_else(|| {
                    Ok("a column width must be a number of characters, or \"auto\"".to_string())
                })?);
            }
            "hidden" => {
                c.hidden = v
                    .as_bool()
                    .ok_or_else(|| Ok("a column's \"hidden\" must be true or false".to_string()))?;
            }
            "about" => {}
            other => return Err(Err(other.to_string())),
        }
    }
    Ok(c)
}

/// `outline_rows`: rows from 1. `hidden` hides the rows of the group; `collapsed` marks the summary row
/// below the group, where Excel puts it.
fn outline(list: &[Value], s: &mut SheetHead) -> Result<(), String> {
    for e in list {
        strict(
            e,
            &["from", "to", "level", "hidden", "collapsed", "about"],
            "outline entry",
        )?;
        let n = |k: &str| {
            e.get(k)
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
        };
        let (Some(from), Some(to), Some(level)) = (n("from"), n("to"), n("level")) else {
            return Err("an outline entry needs from, to and level".into());
        };
        if from == 0 || to < from || level == 0 || level > 7 {
            return Err("an outline entry is rows from 1 and level 1 to 7".into());
        }
        let hidden = flag(e, "hidden")?;
        for r in from..=to {
            let o = s.row_opts.entry(r - 1).or_default();
            // A row in two groups keeps the deeper level.
            if o.outline_level < level as u8 {
                *o = o.outline_level(level as u8);
            }
            if hidden {
                *o = o.hidden();
            }
        }
        if flag(e, "collapsed")? {
            let o = s.row_opts.entry(to).or_default();
            *o = o.collapsed();
        }
        s.outline_max = s.outline_max.max(level as u8);
    }
    Ok(())
}

/// An optional true or false.
fn flag(v: &Value, k: &str) -> Result<bool, String> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("\"{k}\" must be true or false")),
    }
}

/// Fail with "not supported" for a key of the object that is not in `known`.
fn strict(v: &Value, known: &[&str], what: &str) -> Result<(), String> {
    if let Some(o) = v.as_object() {
        if let Some(k) = o.keys().find(|k| !known.contains(&k.as_str())) {
            let mut keys: Vec<&str> = known.iter().copied().filter(|k| *k != "about").collect();
            keys.sort_unstable();
            return Err(format!(
                "{}. Valid keys here: {}",
                uns(what, k),
                keys.join(", ")
            ));
        }
    }
    Ok(())
}

fn range(v: Option<&Value>) -> Result<Range, String> {
    let t = v.and_then(Value::as_str).ok_or("a range is missing")?;
    Range::parse(t).map_err(|e| e.to_string())
}

fn text(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}

/// Whole rows or columns given as numbers.
fn numbers(x: &Value, what: &str) -> Result<Vec<u32>, String> {
    x.as_array()
        .ok_or_else(|| format!("{what} is a list of numbers"))?
        .iter()
        .map(|n| {
            n.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n >= 1)
                .ok_or_else(|| format!("{what} counts from 1"))
        })
        .collect()
}

fn extras(key: &str, v: &Value, s: &mut SheetHead) -> Result<(), String> {
    if key == "print" {
        let mut p = PrintSetup::new();
        for (k, x) in v.as_object().ok_or("print is an object")? {
            match k.as_str() {
                "orientation" => match x.as_str() {
                    Some("landscape") => p = p.landscape(),
                    Some("portrait") => {}
                    _ => return Err("orientation is portrait or landscape".into()),
                },
                "paper" => {
                    p = p.paper(
                        x.as_u64()
                            .and_then(|n| u16::try_from(n).ok())
                            .ok_or("paper is Excel's paper number")?,
                    );
                }
                "fit_width" => {
                    if x.as_bool().ok_or("fit_width is true or false")? {
                        p = p.fit_width();
                    }
                }
                "repeat_rows" => {
                    let a = x
                        .as_array()
                        .filter(|a| a.len() == 2)
                        .ok_or("repeat_rows is [first, last]")?;
                    let n = |i: usize| {
                        a.get(i)
                            .and_then(Value::as_u64)
                            .filter(|n| *n >= 1)
                            .and_then(|n| u32::try_from(n - 1).ok())
                    };
                    p = p.repeat_rows(
                        n(0).ok_or("repeat_rows counts from 1")?,
                        n(1).ok_or("repeat_rows counts from 1")?,
                    );
                }
                "margins" => {
                    strict(x, &["left", "right", "top", "bottom"], "margin")?;
                    let g = |k: &str| {
                        x.get(k)
                            .and_then(Value::as_f64)
                            .ok_or("margins need left, right, top and bottom")
                    };
                    p = p.margins(g("left")?, g("right")?, g("top")?, g("bottom")?);
                }
                "header" => p = p.header(x.as_str().ok_or("header is text")?),
                "footer" => p = p.footer(x.as_str().ok_or("footer is text")?),
                "area" => p = p.area(range(Some(x))?),
                // A break after row n (counted from 1) is after row index n - 1.
                "h_breaks" => {
                    p.row_breaks = numbers(x, "h_breaks")?.into_iter().map(|n| n - 1).collect();
                }
                // A break after n columns is after column index n - 1.
                "v_breaks" => {
                    p.col_breaks = numbers(x, "v_breaks")?.into_iter().map(|n| n - 1).collect();
                }
                "about" => {}
                other => return Err(uns("print setting", other)),
            }
        }
        s.print = Some(p);
        return Ok(());
    }
    for e in v.as_array().ok_or("a list is expected")? {
        match key {
            "images" => {
                strict(
                    e,
                    &["src", "at", "to", "width_px", "height_px", "alt", "about"],
                    "image setting",
                )?;
                let src = text(e, "src")
                    .ok_or("an image needs a \"src\": a file path or a base64 data: URI")?;
                s.images.push(ImageSpec {
                    src,
                    placement: placement(e)?,
                    alt: text(e, "alt"),
                });
            }
            "charts" => s.charts.push(chart_of(e)?),
            "tables" => {
                strict(
                    e,
                    &["range", "name", "style", "columns", "about"],
                    "table setting",
                )?;
                let cols: Vec<String> = e
                    .get("columns")
                    .and_then(Value::as_array)
                    .ok_or("a table needs its column names")?
                    .iter()
                    .map(|c| {
                        c.as_str().map(str::to_string).ok_or_else(|| {
                            format!("table column names must be text, not {c}; write numbers as \"{c}\"")
                        })
                    })
                    .collect::<Result<_, _>>()?;
                let names: Vec<&str> = cols.iter().map(String::as_str).collect();
                let mut t = Table::new(
                    range(e.get("range"))?,
                    &text(e, "name").ok_or("a table needs a name")?,
                    &names,
                );
                match e.get("style") {
                    Some(Value::String(st)) => t = t.style(st),
                    Some(Value::Null) => t.style = None,
                    None => {}
                    Some(_) => return Err("a table style is text or null".into()),
                }
                s.tables.push(t);
            }
            "validations" => {
                strict(
                    e,
                    &["range", "type", "source", "min", "max", "error", "about"],
                    "validation setting",
                )?;
                let r = range(e.get("range"))?;
                let kind = match e.get("type").and_then(Value::as_str) {
                    Some("list") => match e.get("source") {
                        Some(Value::Array(a)) => ValidationKind::List(
                            a.iter()
                                .map(|x| match x {
                                    Value::String(t) => Ok(t.clone()),
                                    Value::Number(n) => Ok(n.to_string()),
                                    Value::Bool(b) => {
                                        Ok(if *b { "TRUE" } else { "FALSE" }.to_string())
                                    }
                                    other => Err(format!(
                                        "a list choice is text or a number, not {other}"
                                    )),
                                })
                                .collect::<Result<_, _>>()?,
                        ),
                        Some(Value::String(t)) => ValidationKind::ListRef(t.clone()),
                        _ => return Err("a list validation needs a source".into()),
                    },
                    Some("whole") => ValidationKind::Whole {
                        min: e
                            .get("min")
                            .and_then(Value::as_i64)
                            .ok_or("whole needs min and max")?,
                        max: e
                            .get("max")
                            .and_then(Value::as_i64)
                            .ok_or("whole needs min and max")?,
                    },
                    Some("decimal") => ValidationKind::Decimal {
                        min: e
                            .get("min")
                            .and_then(Value::as_f64)
                            .ok_or("decimal needs min and max")?,
                        max: e
                            .get("max")
                            .and_then(Value::as_f64)
                            .ok_or("decimal needs min and max")?,
                    },
                    Some(other) => return Err(uns("validation type", other)),
                    None => return Err("a validation needs a type".into()),
                };
                let mut v = Validation::new(r, kind);
                match e.get("error") {
                    Some(Value::String(m)) => v = v.error(m),
                    None | Some(Value::Null) => {}
                    Some(_) => return Err("a validation error message is text".into()),
                }
                s.validations.push(v);
            }
            "cond_formats" => {
                strict(
                    e,
                    &[
                        "range",
                        "type",
                        "op",
                        "value",
                        "value2",
                        "font_color",
                        "fill",
                        "colors",
                        "about",
                    ],
                    "conditional format setting",
                )?;
                let r = range(e.get("range"))?;
                let color = |k: &str| -> Result<Option<Color>, String> {
                    match e.get(k) {
                        None | Some(Value::Null) => Ok(None),
                        Some(Value::String(c)) => {
                            Color::parse(c).map(Some).map_err(|e| e.to_string())
                        }
                        Some(_) => Err(format!("\"{k}\" is a color such as FFC7CE")),
                    }
                };
                let rule = match e.get("type").and_then(Value::as_str) {
                    Some("cell") => {
                        let op = match e.get("op").and_then(Value::as_str) {
                            Some(">") => Compare::Greater,
                            Some(">=") => Compare::GreaterOrEqual,
                            Some("<") => Compare::Less,
                            Some("<=") => Compare::LessOrEqual,
                            Some("=" | "==") => Compare::Equal,
                            Some("!=" | "<>") => Compare::NotEqual,
                            Some("between") => Compare::Between,
                            Some("not_between") => Compare::NotBetween,
                            _ => {
                                return Err("op is one of > >= < <= = != between not_between".into())
                            }
                        };
                        // Text is quoted with inner quotes doubled; numbers and booleans as they are.
                        for k in ["value", "value2"] {
                            if matches!(e.get(k), Some(Value::Array(_) | Value::Object(_))) {
                                return Err(format!(
                                    "{k} must be a number, boolean or text, not a list or object"
                                ));
                            }
                        }
                        let val = |k: &str| match e.get(k) {
                            Some(Value::String(t)) => {
                                Some(format!("\"{}\"", t.replace('"', "\"\"")))
                            }
                            Some(Value::Null) | None => None,
                            Some(other) => Some(other.to_string()),
                        };
                        let mut h = Highlight::new();
                        if let Some(c) = color("font_color")? {
                            h = h.font_color(c);
                        }
                        if let Some(c) = color("fill")? {
                            h = h.fill(c);
                        }
                        CondRule::Cell {
                            compare: op,
                            value: val("value").ok_or("a cell rule needs a value")?,
                            value2: val("value2"),
                            highlight: h,
                        }
                    }
                    Some("color_scale") => CondRule::ColorScale(
                        e.get("colors")
                            .and_then(Value::as_array)
                            .ok_or("a color scale needs colors")?
                            .iter()
                            .map(|c| {
                                Color::parse(c.as_str().unwrap_or("")).map_err(|e| e.to_string())
                            })
                            .collect::<Result<_, _>>()?,
                    ),
                    Some(other) => return Err(uns("conditional format type", other)),
                    None => return Err("a conditional format needs a type".into()),
                };
                s.conds.push((r, rule));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Where a picture or chart goes: `at`, then `to` or a size in pixels.
fn placement(e: &Value) -> Result<Placement, String> {
    let at = text(e, "at").ok_or("it needs \"at\": the top left cell, such as B2")?;
    let mut p = Placement::at(&at).map_err(|e| e.to_string())?;
    if let Some(v) = e.get("to").filter(|v| !v.is_null()) {
        p = p
            .to(v.as_str().ok_or("\"to\" is a cell such as F12")?)
            .map_err(|e| e.to_string())?;
    }
    for k in ["width_px", "height_px"] {
        if let Some(v) = e.get(k).filter(|v| !v.is_null()) {
            let n = v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| format!("\"{k}\" is a whole number of pixels"))?;
            p = if k == "width_px" {
                p.width_px(n)
            } else {
                p.height_px(n)
            };
        }
    }
    Ok(p)
}

/// One entry of `charts`.
fn chart_of(e: &Value) -> Result<Chart, String> {
    strict(
        e,
        &[
            "type",
            "title",
            "at",
            "to",
            "width_px",
            "height_px",
            "series",
            "legend",
            "stacked",
            "x_title",
            "y_title",
            "alt",
            "about",
        ],
        "chart setting",
    )?;
    let ty = text(e, "type")
        .ok_or("a chart needs a \"type\": bar, column, line, pie, scatter or area")?;
    let kind = ChartKind::parse(&ty).ok_or_else(|| uns("chart type", &ty))?;
    let mut c = Chart::new(kind, placement(e)?);
    c.title = text(e, "title");
    c.x_title = text(e, "x_title");
    c.y_title = text(e, "y_title");
    c.alt = text(e, "alt");
    c.legend = match e.get("legend") {
        None | Some(Value::Null) | Some(Value::Bool(true)) => Legend::Auto,
        Some(Value::Bool(false)) => Legend::None,
        Some(Value::String(l)) => match l.as_str() {
            "auto" => Legend::Auto,
            "none" => Legend::None,
            "bottom" => Legend::Bottom,
            "top" => Legend::Top,
            "left" => Legend::Left,
            "right" => Legend::Right,
            other => {
                return Err(format!(
                    "legend \"{other}\" is not one of bottom, top, left, right, none"
                ))
            }
        },
        Some(_) => return Err("legend is bottom, top, left, right or none".into()),
    };
    c.stacking = match e.get("stacked") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Stacking::None,
        Some(Value::Bool(true)) => Stacking::Stacked,
        Some(Value::String(p)) if p == "percent" => Stacking::Percent,
        Some(_) => return Err("stacked is true, false or \"percent\"".into()),
    };
    let list = e
        .get("series")
        .and_then(Value::as_array)
        .filter(|l| !l.is_empty())
        .ok_or("a chart needs \"series\": [{\"name\": \"Sales\", \"categories\": \"Data!A2:A13\", \"values\": \"Data!B2:B13\"}]")?;
    for (i, sv) in list.iter().enumerate() {
        strict(
            sv,
            &["name", "categories", "values", "color", "about"],
            "chart series setting",
        )?;
        let values = text(sv, "values").ok_or_else(|| {
            format!(
                "series {}: \"values\" is a range such as Data!B2:B13",
                i + 1
            )
        })?;
        let mut s = ChartSeries::new(&values);
        s.name = text(sv, "name");
        s.categories = text(sv, "categories");
        if let Some(col) = text(sv, "color") {
            s.color = Some(Color::parse(&col).map_err(|e| e.to_string())?);
        }
        c.series.push(s);
    }
    Ok(c)
}

/// A `style` object: font, fill, border and alignment.
fn style_of(st: Style, v: &Value) -> Result<Style, String> {
    let mut st = st;
    let color = |x: &Value| Color::parse(x.as_str().unwrap_or("")).map_err(|e| e.to_string());
    for (k, x) in v.as_object().ok_or("style is an object")? {
        match k.as_str() {
            "font" => {
                for (fk, f) in x.as_object().ok_or("font is an object")? {
                    let on = f.as_bool().unwrap_or(false);
                    match fk.as_str() {
                        "bold" if on => st = st.bold(),
                        "italic" if on => st = st.italic(),
                        "strike" if on => st = st.strike(),
                        "bold" | "italic" | "strike" => {}
                        "underline" => match f.as_str() {
                            Some("single") => st = st.underline(Underline::Single),
                            Some("double") => st = st.underline(Underline::Double),
                            _ if on => st = st.underline(Underline::Single),
                            _ => {}
                        },
                        "size" => st = st.font_size(f.as_f64().ok_or("font size is a number")?),
                        "color" => st = st.font_color(color(f)?),
                        "name" => st = st.font_name(f.as_str().ok_or("font name is text")?),
                        other => return Err(uns("font setting", other)),
                    }
                }
            }
            "fill" => st = st.fill(color(x)?),
            "border" => {
                for (bk, b) in x.as_object().ok_or("border is an object")? {
                    let bs = BorderSide {
                        style: match b.get("style").and_then(Value::as_str) {
                            Some("thin") => BorderStyle::Thin,
                            Some("medium") => BorderStyle::Medium,
                            Some("thick") => BorderStyle::Thick,
                            Some("dashed") => BorderStyle::Dashed,
                            Some("dotted") => BorderStyle::Dotted,
                            Some("double") => BorderStyle::Double,
                            Some("hair") => BorderStyle::Hair,
                            _ => return Err("border style is thin, medium, thick, dashed, dotted, double or hair".into()),
                        },
                        color: match b.get("color") {
                            Some(c) => Some(color(c)?),
                            None => None,
                        },
                    };
                    match bk.as_str() {
                        "all" => {
                            st.border.left = bs;
                            st.border.right = bs;
                            st.border.top = bs;
                            st.border.bottom = bs;
                        }
                        "left" => st.border.left = bs,
                        "right" => st.border.right = bs,
                        "top" => st.border.top = bs,
                        "bottom" => st.border.bottom = bs,
                        other => return Err(uns("border side", other)),
                    }
                }
            }
            "align" => {
                for (ak, a) in x.as_object().ok_or("align is an object")? {
                    match ak.as_str() {
                        "h" => {
                            st = st.align(match a.as_str() {
                                Some("left") => HAlign::Left,
                                Some("center") => HAlign::Center,
                                Some("right") => HAlign::Right,
                                Some("center_across") => HAlign::CenterContinuous,
                                Some("justify") => HAlign::Justify,
                                Some("fill") => HAlign::Fill,
                                Some("distributed") => HAlign::Distributed,
                                _ => return Err("align h is left, center, right, center_across, justify, fill or distributed".into()),
                            });
                        }
                        "v" => {
                            st = st.valign(match a.as_str() {
                                Some("top") => VAlign::Top,
                                Some("middle" | "center") => VAlign::Center,
                                Some("bottom") => VAlign::Bottom,
                                Some("justify") => VAlign::Justify,
                                Some("distributed") => VAlign::Distributed,
                                _ => return Err("align v is top, middle or bottom".into()),
                            });
                        }
                        "wrap" if a.as_bool() == Some(true) => st = st.wrap(),
                        "shrink" if a.as_bool() == Some(true) => st = st.shrink_to_fit(),
                        "rtl" if a.as_bool() == Some(true) => st = st.rtl(),
                        "wrap" | "shrink" | "rtl" => {}
                        "indent" => {
                            st = st.indent(
                                a.as_u64()
                                    .and_then(|n| u8::try_from(n).ok())
                                    .ok_or("indent is 0 to 250")?,
                            )
                        }
                        "rotation" => {
                            st = st.rotation(match a {
                                Value::String(t) if t == "stacked" => 255,
                                other => other
                                    .as_i64()
                                    .and_then(|n| i16::try_from(n).ok())
                                    .ok_or("rotation is degrees or stacked")?,
                            });
                        }
                        other => return Err(uns("alignment setting", other)),
                    }
                }
            }
            other => return Err(uns("style setting", other)),
        }
    }
    Ok(st)
}

// ----------------------------------------------------------------------------------------- second pass

struct Ctx {
    w: XlsxWriter<Box<dyn Write>>,
    head: Head,
    fail: Option<Failure>,
    broken: bool,
    /// Index of the sheet being read.
    sheet: usize,
    /// Rows of the sheet so far.
    row: u32,
    out: String,
    /// Links and comments of the cells of the row being read: (column, link, comment).
    marks: Vec<(u32, Option<LinkTarget>, Option<String>)>,
    /// What formulas and links may name: the sheets, tables and defined names of the workbook.
    scope: Scope,
    /// The folder of the JSON file: relative picture paths start here.
    base: PathBuf,
    /// Pictures already loaded, by `src`.
    images: HashMap<String, Image>,
}

/// The names of the workbook, for the checks of formulas and links.
#[derive(Default)]
struct Scope {
    sheets: Vec<String>,
    tables: Vec<String>,
    names: Vec<String>,
}

impl Scope {
    fn of(head: &Head) -> Scope {
        Scope {
            sheets: head.sheets.iter().map(|s| s.name.clone()).collect(),
            tables: head
                .sheets
                .iter()
                .flat_map(|s| s.tables.iter().map(|t| t.name.clone()))
                .collect(),
            names: head.names.iter().map(|(n, _)| n.clone()).collect(),
        }
    }
}

impl Ctx {
    fn here(&self) -> String {
        let n = self
            .head
            .sheets
            .get(self.sheet)
            .map_or("", |s| s.name.as_str());
        format!("sheet \"{n}\", row {}", self.row + 1)
    }

    /// Record why the stream stops. Library errors about the content are 65; failing writes are 74.
    fn lib_error(&mut self, e: &fetlar::Error, context: &str) -> String {
        let m = match e {
            fetlar::Error::Io { .. } => {
                self.broken = is_broken_pipe(e);
                self.fail = Some((74, format!("{}: {e}", self.out)));
                return e.to_string();
            }
            _ => format!("{context}{e}"),
        };
        self.fail = Some((65, m.clone()));
        m
    }
}

fn w_abandon(ctx: Ctx) {
    ctx.w.abandon();
}

#[allow(clippy::too_many_arguments)]
fn stream(
    data: &[u8],
    name: &str,
    out_name: &str,
    opts: XlsxOptions,
    head: Head,
    sink: Box<dyn Write>,
    discard: &AtomicBool,
    base: PathBuf,
) -> (Result<(), Failure>, bool) {
    let w = match XlsxWriter::new(sink, opts) {
        Ok(w) => w,
        Err(e) => return (Err((2, e.to_string())), false),
    };
    let scope = Scope::of(&head);
    let mut ctx = Ctx {
        w,
        head,
        scope,
        fail: None,
        broken: false,
        sheet: 0,
        row: 0,
        out: out_name.to_string(),
        marks: Vec::new(),
        base,
        images: HashMap::new(),
    };
    for (n, r) in std::mem::take(&mut ctx.head.names) {
        if let Err(e) = ctx.w.define_name(&n, &r) {
            discard.store(true, Ordering::Relaxed);
            w_abandon(ctx);
            return (Err((65, format!("name \"{n}\": {e}"))), false);
        }
    }
    let mut de = serde_json::Deserializer::from_slice(data);
    let parsed = de.deserialize_map(Doc(&mut ctx)).and_then(|()| de.end());
    let Ctx {
        w, fail, broken, ..
    } = ctx;
    let result = match (parsed, fail) {
        (_, Some(f)) => {
            discard.store(true, Ordering::Relaxed);
            w.abandon();
            Err(f)
        }
        (Err(e), None) => {
            discard.store(true, Ordering::Relaxed);
            w.abandon();
            Err((65, super::json_msg(name, &e)))
        }
        (Ok(()), None) => {
            // finish() flushes what it holds back when it works; when it fails nothing may go out.
            discard.store(true, Ordering::Relaxed);
            match w.finish() {
                Ok(_) => Ok(()),
                Err(e @ fetlar::Error::Io { .. }) => {
                    return (Err((74, format!("{out_name}: {e}"))), is_broken_pipe(&e));
                }
                Err(e) => Err((65, e.to_string())),
            }
        }
    };
    (result, broken)
}

struct Doc<'c>(&'c mut Ctx);

impl<'de> Visitor<'de> for Doc<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object with \"sheets\"")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if key == "sheets" {
                map.next_value_seed(Sheets(&mut *self.0))?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

struct Sheets<'c>(&'c mut Ctx);

impl<'de> DeserializeSeed<'de> for Sheets<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Sheets<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("\"sheets\" as a list of sheets")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let mut i = 0;
        while seq
            .next_element_seed(SheetBody {
                ctx: &mut *self.0,
                index: i,
            })?
            .is_some()
        {
            i += 1;
        }
        Ok(())
    }
}

struct SheetBody<'c> {
    ctx: &'c mut Ctx,
    index: usize,
}

impl<'de> DeserializeSeed<'de> for SheetBody<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for SheetBody<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a sheet as an object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let SheetBody { ctx, index } = self;
        ctx.sheet = index;
        ctx.row = 0;
        super::Stats::add(&super::STATS.sheets, 1);
        if let Err(m) = start_sheet(ctx) {
            return Err(A::Error::custom(m));
        }
        let mut rows_seen = false;
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if key == "rows" {
                if rows_seen {
                    ctx.fail = Some((65, format!("{}: duplicate \"rows\"", ctx.here())));
                    return Err(A::Error::custom("duplicate rows"));
                }
                rows_seen = true;
                map.next_value_seed(Rows(&mut *ctx))?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        if let Err(m) = finish_sheet(ctx) {
            return Err(A::Error::custom(m));
        }
        Ok(())
    }
}

fn start_sheet(ctx: &mut Ctx) -> Result<(), String> {
    let Some(h) = ctx.head.sheets.get(ctx.sheet) else {
        ctx.fail = Some((65, "the input changed while it was read".into()));
        return Err("changed".into());
    };
    let mut o = SheetOptions::new().state(h.state);
    if h.rtl {
        o = o.rtl();
    }
    if let Some((r, c)) = h.freeze {
        o = o.freeze(r, c);
    }
    if let Some(c) = h.tab_color {
        o = o.tab_color(c);
    }
    if !h.gridlines {
        o = o.hide_gridlines();
    }
    let ncols = h.cols.len().max(h.auto_widths.len()).max(
        h.hidden_cols
            .iter()
            .map(|c| *c as usize + 1)
            .max()
            .unwrap_or(0),
    );
    for i in 0..ncols {
        let c = h.cols.get(i).copied().flatten().unwrap_or_default();
        let hidden = c.hidden || h.hidden_cols.contains(&(i as u32));
        // A width of its own wins; otherwise the measured one for `auto` columns (all of them with
        // `auto_width`).
        let width = c.width.or_else(|| {
            (c.auto || h.auto_width)
                .then(|| h.auto_widths.get(i).copied().flatten())
                .flatten()
        });
        if width.is_some() || hidden {
            let mut col = Column::at(i as u32);
            if let Some(w) = width {
                col = col.width(w);
            }
            if hidden {
                col = col.hidden();
            }
            o = o.column(col);
        }
    }
    if h.outline_max > 0 {
        o = o.outline_levels(h.outline_max);
    }
    if let Some(p) = &h.print {
        o = o.print(p.clone());
    }
    let name = h.name.clone();
    let tables = h.tables.clone();
    if let Err(e) = ctx.w.add_sheet(&name, o) {
        return Err(ctx.lib_error(&e, ""));
    }
    // Before the first row, so that the writer can check the header cells.
    for t in tables {
        if let Err(e) = ctx.w.add_table(t) {
            return Err(ctx.lib_error(&e, &format!("sheet \"{name}\": ")));
        }
    }
    Ok(())
}

fn finish_sheet(ctx: &mut Ctx) -> Result<(), String> {
    let (merges, filter, name) = match ctx.head.sheets.get(ctx.sheet) {
        Some(h) => (h.merges.clone(), h.autofilter.clone(), h.name.clone()),
        None => return Ok(()),
    };
    for m in merges {
        let Ok(r) = Range::parse(&m) else {
            let msg = format!("sheet \"{name}\": \"{m}\" is not a cell range such as A1:C1");
            ctx.fail = Some((65, msg.clone()));
            return Err(msg);
        };
        if let Err(e) = ctx.w.merge(r) {
            return Err(ctx.lib_error(&e, &format!("sheet \"{name}\", merge {m}: ")));
        }
    }
    if let Some(f) = filter {
        let Ok(r) = Range::parse(&f) else {
            let msg = format!("sheet \"{name}\": \"{f}\" is not a cell range such as A1:C10");
            ctx.fail = Some((65, msg.clone()));
            return Err(msg);
        };
        if let Err(e) = ctx.w.autofilter(r) {
            return Err(ctx.lib_error(&e, &format!("sheet \"{name}\", autofilter: ")));
        }
    }
    let rest: Vec<(u32, RowOptions)> = match ctx.head.sheets.get(ctx.sheet) {
        Some(h) => h.row_opts.range(ctx.row..).map(|(r, o)| (*r, *o)).collect(),
        None => Vec::new(),
    };
    for (r, o) in rest {
        if let Err(e) = ctx.w.set_row(r, o) {
            return Err(ctx.lib_error(&e, &format!("sheet \"{name}\": ")));
        }
    }
    let (validations, conds) = match ctx.head.sheets.get(ctx.sheet) {
        Some(h) => (h.validations.clone(), h.conds.clone()),
        None => return Ok(()),
    };
    for v in validations {
        if let Err(e) = ctx.w.add_validation(v) {
            return Err(ctx.lib_error(&e, &format!("sheet \"{name}\": ")));
        }
    }
    for (r, rule) in conds {
        if let Err(e) = ctx.w.add_conditional_format(r, rule) {
            return Err(ctx.lib_error(&e, &format!("sheet \"{name}\": ")));
        }
    }
    let (images, charts) = match ctx.head.sheets.get(ctx.sheet) {
        Some(h) => (
            h.images
                .iter()
                .map(|i| (i.src.clone(), i.placement.clone(), i.alt.clone()))
                .collect::<Vec<_>>(),
            h.charts.clone(),
        ),
        None => return Ok(()),
    };
    for (n, (src, placement, alt)) in images.into_iter().enumerate() {
        let at = format!("sheet \"{name}\", images[{n}]");
        let image = load_image(ctx, &src).map_err(|(code, m)| {
            let m = format!("{at}: {m}");
            ctx.fail = Some((code, m.clone()));
            m
        })?;
        let mut p = Picture::new(image, placement);
        if let Some(a) = alt {
            p = p.alt(&a);
        }
        if let Err(e) = ctx.w.add_picture(p) {
            return Err(ctx.lib_error(&e, &format!("{at}: ")));
        }
    }
    for (n, c) in charts.into_iter().enumerate() {
        if let Err(e) = ctx.w.add_chart(c) {
            return Err(ctx.lib_error(&e, &format!("sheet \"{name}\", charts[{n}]: ")));
        }
    }
    Ok(())
}

/// Most cells all the chart series of a workbook may cover together.
const MAX_CHART_POINTS: u64 = 1_000_000;

/// Largest picture file (bytes) and picture size (pixels), as for pictures in the MCP tool.
const MAX_PICTURE_BYTES: usize = 20 * 1024 * 1024;

/// A picture from a file next to the JSON (or an absolute path) or a base64 `data:` URI; loaded once per
/// `src`. PNG, JPEG or GIF; web addresses are refused.
fn load_image(ctx: &mut Ctx, src: &str) -> Result<Image, Failure> {
    if let Some(i) = ctx.images.get(src) {
        return Ok(i.clone());
    }
    let lower = src.trim_start().to_ascii_lowercase();
    let bytes = if lower.starts_with("data:") {
        let (head, data) = src.trim_start().split_once(',').ok_or_else(|| {
            (
                65,
                "a data: picture looks like data:image/png;base64,AAAA...".to_string(),
            )
        })?;
        if !head.to_ascii_lowercase().ends_with(";base64") {
            return Err((
                65,
                "only base64 data: pictures are accepted (data:image/png;base64,...)".into(),
            ));
        }
        if data.len() / 4 * 3 > MAX_PICTURE_BYTES + 3 {
            return Err((65, too_big()));
        }
        crate::mcp_write::base64(data)
            .ok_or_else(|| (65, "the picture is not valid base64".to_string()))?
    } else {
        if src.contains("://") || lower.starts_with("file:") || lower.starts_with("\\\\") {
            return Err((
                65,
                "pictures are not fetched from web addresses. Save the picture next to the JSON file and give its path, or send base64 (data:image/png;base64,...)".into(),
            ));
        }
        let p = Path::new(src);
        let path = if p.is_absolute() {
            p.to_path_buf()
        } else {
            ctx.base.join(p)
        };
        let meta =
            std::fs::metadata(&path).map_err(|e| (66, format!("{}: {e}", path.display())))?;
        if meta.len() > MAX_PICTURE_BYTES as u64 {
            return Err((65, too_big()));
        }
        std::fs::read(&path).map_err(|e| (66, format!("{}: {e}", path.display())))?
    };
    if bytes.len() > MAX_PICTURE_BYTES {
        return Err((65, too_big()));
    }
    let image = Image::from_bytes(bytes).map_err(|e| (65, e.to_string()))?;
    if u64::from(image.width_px()) * u64::from(image.height_px()) > crate::mcp_write::MAX_PIXELS {
        return Err((
            65,
            format!(
                "the picture is {} x {} pixels, over the limit of {} million",
                image.width_px(),
                image.height_px(),
                crate::mcp_write::MAX_PIXELS / 1_000_000
            ),
        ));
    }
    ctx.images.insert(src.to_string(), image.clone());
    Ok(image)
}

fn too_big() -> String {
    format!(
        "the picture is over the {} MB limit",
        MAX_PICTURE_BYTES / (1024 * 1024)
    )
}

struct Rows<'c>(&'c mut Ctx);

impl<'de> DeserializeSeed<'de> for Rows<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Rows<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("\"rows\" as a list of rows")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let mut cells: Vec<(Val<'de>, StyleId)> = Vec::new();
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

/// One cell's content.
enum Val<'de> {
    Empty,
    Text(Cow<'de, str>),
    Number(&'de str),
    Bool(bool),
    Date(DateTime),
    Formula(Cow<'de, str>, Cv<'de>),
}

enum Cv<'de> {
    None,
    Number(&'de str),
    Text(Cow<'de, str>),
    Bool(bool),
    Error(Cow<'de, str>),
}

impl Val<'_> {
    fn cell(&self) -> Cell<'_> {
        match self {
            Val::Empty => Cell::Empty,
            Val::Text(t) => Cell::Text(t),
            Val::Number(n) => Cell::Number(n),
            Val::Bool(b) => Cell::Bool(*b),
            Val::Date(d) => Cell::DateTime(*d),
            Val::Formula(f, c) => Cell::Formula {
                formula: f,
                cached: match c {
                    Cv::None => Cached::None,
                    Cv::Number(n) => Cached::Number(n),
                    Cv::Text(t) => Cached::Text(t),
                    Cv::Bool(b) => Cached::Bool(*b),
                    Cv::Error(e) => Cached::Error(e),
                },
            },
        }
    }
}

struct Row<'c, 'de> {
    ctx: &'c mut Ctx,
    cells: &'c mut Vec<(Val<'de>, StyleId)>,
}

impl<'de> DeserializeSeed<'de> for Row<'_, 'de> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Row<'_, 'de> {
    fn cell(&mut self, raw: &'de RawValue, col: usize) -> Result<(), String> {
        match cell(self.ctx, raw.get()) {
            Ok((v, st, link, comment)) => {
                self.cells.push((v, st));
                if link.is_some() || comment.is_some() {
                    self.ctx.marks.push((col as u32, link, comment));
                }
                Ok(())
            }
            Err(m) => {
                let (code, text) = failure(m);
                let msg = if code == 65 {
                    format!("{}, column {}: {text}", self.ctx.here(), col + 1)
                } else {
                    text
                };
                if self.ctx.fail.is_none() {
                    self.ctx.fail = Some((code, msg.clone()));
                }
                Err(msg)
            }
        }
    }

    fn write(&mut self, opts: Option<RowOptions>) -> Result<(), String> {
        let ctx = &mut *self.ctx;
        let base = ctx
            .head
            .sheets
            .get(ctx.sheet)
            .and_then(|s| s.row_opts.get(&ctx.row))
            .copied();
        if base.is_some() || opts.is_some() {
            let mut o = base.unwrap_or_default();
            if let Some(g) = opts {
                if g.height.is_some() {
                    o.height = g.height;
                }
                o.hidden |= g.hidden;
            }
            if let Err(e) = ctx.w.set_row(ctx.row, o) {
                return Err(ctx.lib_error(&e, &format!("{}: ", ctx.here())));
            }
        }
        let r = ctx
            .w
            .write_styled_cells(self.cells.iter().map(|(v, s)| (v.cell(), *s)));
        if let Err(e) = r {
            return Err(ctx.lib_error(&e, &format!("{}: ", ctx.here())));
        }
        for (col, link, comment) in std::mem::take(&mut ctx.marks) {
            let r = match (link, comment) {
                (Some(l), Some(c)) => ctx
                    .w
                    .add_hyperlink(ctx.row, col, l)
                    .and_then(|()| ctx.w.add_comment(ctx.row, col, &c)),
                (Some(l), None) => ctx.w.add_hyperlink(ctx.row, col, l),
                (None, Some(c)) => ctx.w.add_comment(ctx.row, col, &c),
                (None, None) => Ok(()),
            };
            if let Err(e) = r {
                return Err(ctx.lib_error(&e, &format!("{}, column {}: ", ctx.here(), col + 1)));
            }
        }
        ctx.row += 1;
        super::Stats::add(&super::STATS.rows, 1);
        Ok(())
    }
}

impl<'de> Visitor<'de> for Row<'_, 'de> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a row as a list of cells, or an object with \"cells\"")
    }
    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<(), A::Error> {
        self.cells.clear();
        self.ctx.marks.clear();
        while let Some(raw) = seq.next_element::<&'de RawValue>()? {
            let n = self.cells.len();
            self.cell(raw, n).map_err(A::Error::custom)?;
        }
        self.write(None).map_err(A::Error::custom)
    }
    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<(), A::Error> {
        self.cells.clear();
        self.ctx.marks.clear();
        let mut o = RowOptions::new();
        let mut any = false;
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match &*key {
                "cells" => {
                    let list = map.next_value::<Vec<&'de RawValue>>()?;
                    for (i, raw) in list.into_iter().enumerate() {
                        self.cell(raw, i).map_err(A::Error::custom)?;
                    }
                }
                "height" => {
                    o = o.height(map.next_value::<f64>()?);
                    any = true;
                }
                "hidden" => {
                    if map.next_value::<bool>()? {
                        o = o.hidden();
                    }
                    any = true;
                }
                "about" => {
                    map.next_value::<IgnoredAny>()?;
                }
                other => {
                    self.ctx.fail = Some(unsupported("row setting", other));
                    return Err(A::Error::custom("unsupported"));
                }
            }
        }
        self.write(any.then_some(o)).map_err(A::Error::custom)
    }
}

/// A string, number, boolean or null as a value; `Err` for anything else.
fn scalar(raw: &str) -> Result<Val<'_>, String> {
    Ok(match raw.as_bytes().first() {
        Some(b'"') => Val::Text(string_of(raw)?),
        Some(b'n') => Val::Empty,
        Some(b't') => Val::Bool(true),
        Some(b'f') => Val::Bool(false),
        Some(b'-' | b'0'..=b'9') => Val::Number(raw),
        _ => return Err("a value must be a string, number, boolean or null".into()),
    })
}

fn string_of(raw: &str) -> Result<Cow<'_, str>, String> {
    let inner = raw.get(1..raw.len().saturating_sub(1)).unwrap_or("");
    if inner.contains('\\') {
        serde_json::from_str::<String>(raw)
            .map(Cow::Owned)
            .map_err(|_| "not a valid string".to_string())
    } else {
        Ok(Cow::Borrowed(inner))
    }
}

/// One cell of a row: a value, or an object with a value and formatting.
type Parsed<'de> = (Val<'de>, StyleId, Option<LinkTarget>, Option<String>);

fn cell<'de>(ctx: &mut Ctx, raw: &'de str) -> Result<Parsed<'de>, String> {
    if raw.as_bytes().first() != Some(&b'{') {
        return Ok((scalar(raw)?, StyleId::DEFAULT, None, None));
    }
    let obj: Vec<(Cow<'de, str>, &'de RawValue)> = parse_object(raw)?;
    let mut v: Option<&'de RawValue> = None;
    let mut t: Option<String> = None;
    let mut f: Option<Cow<'de, str>> = None;
    let mut st = Style::new();
    let mut styled = false;
    let mut link: Option<LinkTarget> = None;
    let mut comment: Option<String> = None;
    let mut border: Option<BorderStyle> = None;
    let mut border_color: Option<Color> = None;
    for (k, val) in obj {
        let s = val.get();
        let want_str = |s: &str| -> Result<String, String> {
            match s.as_bytes().first() {
                Some(b'"') => string_of(s).map(Cow::into_owned),
                _ => Err(format!("\"{k}\" must be a string")),
            }
        };
        let want_bool = |s: &str| -> Result<bool, String> {
            match s {
                "true" => Ok(true),
                "false" => Ok(false),
                _ => Err(format!("\"{k}\" must be true or false")),
            }
        };
        match &*k {
            "v" => v = Some(val),
            "t" => t = Some(want_str(s)?),
            "f" => f = Some(Cow::Owned(want_str(s)?)),
            "about" => {}
            "style" => {
                let sv: Value =
                    serde_json::from_str(s).map_err(|_| "style is an object".to_string())?;
                st = style_of(st, &sv)?;
                styled = true;
            }
            "link" => {
                let lv: Value =
                    serde_json::from_str(s).map_err(|_| "link is an object".to_string())?;
                link = Some(
                    match (text(&lv, "url"), text(&lv, "sheet"), text(&lv, "cell")) {
                        (Some(u), _, _) => LinkTarget::Url(u),
                        (None, Some(sheet), Some(cell)) => LinkTarget::Cell { sheet, cell },
                        _ => return Err("a link has a url, or a sheet and a cell".into()),
                    },
                );
            }
            "comment" => comment = Some(want_str(s)?),
            "fmt" => {
                st = st.num_format(&want_str(s)?);
                styled = true;
            }
            "bold" => {
                if want_bool(s)? {
                    st = st.bold();
                }
                styled = true;
            }
            "italic" => {
                if want_bool(s)? {
                    st = st.italic();
                }
                styled = true;
            }
            "strike" => {
                if want_bool(s)? {
                    st = st.strike();
                }
                styled = true;
            }
            "underline" => {
                st = match s {
                    "true" => st.underline(Underline::Single),
                    "false" => st,
                    _ => match want_str(s)?.as_str() {
                        "single" => st.underline(Underline::Single),
                        "double" => st.underline(Underline::Double),
                        other => {
                            return Err(format!("underline \"{other}\" must be true or double"))
                        }
                    },
                };
                styled = true;
            }
            "size" => {
                st = st.font_size(
                    s.parse::<f64>()
                        .map_err(|_| "\"size\" must be a number".to_string())?,
                );
                styled = true;
            }
            "font" => {
                st = st.font_name(&want_str(s)?);
                styled = true;
            }
            "color" => {
                st = st.font_color(Color::parse(&want_str(s)?).map_err(|e| e.to_string())?);
                styled = true;
            }
            "fill" => {
                st = st.fill(Color::parse(&want_str(s)?).map_err(|e| e.to_string())?);
                styled = true;
            }
            "align" => {
                let name = want_str(s)?;
                st = st.align(match name.as_str() {
                    "left" => HAlign::Left,
                    "center" => HAlign::Center,
                    "right" => HAlign::Right,
                    "fill" => HAlign::Fill,
                    "justify" => HAlign::Justify,
                    "centerContinuous" => HAlign::CenterContinuous,
                    "distributed" => HAlign::Distributed,
                    "general" => HAlign::General,
                    other => return Err(format!("align \"{other}\" is not one of left, center, right, fill, justify, centerContinuous, distributed")),
                });
                styled = true;
            }
            "valign" => {
                let name = want_str(s)?;
                st = st.valign(match name.as_str() {
                    "top" => VAlign::Top,
                    "center" => VAlign::Center,
                    "bottom" => VAlign::Bottom,
                    "justify" => VAlign::Justify,
                    "distributed" => VAlign::Distributed,
                    other => return Err(format!("valign \"{other}\" is not one of top, center, bottom, justify, distributed")),
                });
                styled = true;
            }
            "wrap" => {
                if want_bool(s)? {
                    st = st.wrap();
                }
                styled = true;
            }
            "rtl" => {
                if want_bool(s)? {
                    st = st.rtl();
                }
                styled = true;
            }
            "locked" => {
                st = st.locked(want_bool(s)?);
                styled = true;
            }
            "indent" => {
                st = st.indent(
                    s.parse::<u8>()
                        .map_err(|_| "\"indent\" must be 0 to 250".to_string())?,
                );
                styled = true;
            }
            "rotate" => {
                st = st.rotation(
                    s.parse::<i16>()
                        .map_err(|_| "\"rotate\" must be a whole number of degrees".to_string())?,
                );
                styled = true;
            }
            "border" => {
                border = Some(match s {
                    "true" => BorderStyle::Thin,
                    "false" => BorderStyle::None,
                    _ => match want_str(s)?.as_str() {
                        "thin" => BorderStyle::Thin,
                        "medium" => BorderStyle::Medium,
                        "thick" => BorderStyle::Thick,
                        "dashed" => BorderStyle::Dashed,
                        "dotted" => BorderStyle::Dotted,
                        "double" => BorderStyle::Double,
                        "hair" => BorderStyle::Hair,
                        other => return Err(format!("border \"{other}\" is not one of thin, medium, thick, dashed, dotted, double, hair")),
                    },
                });
                styled = true;
            }
            "border_color" => {
                border_color = Some(Color::parse(&want_str(s)?).map_err(|e| e.to_string())?);
                styled = true;
            }
            other => {
                return Err(format!(
                    "{}. Valid keys here: v, t, f, fmt, style, link, comment, bold, italic, underline, strike, size, font, color, fill, align, valign, wrap, indent, rotate, rtl, border, border_color, locked",
                    uns("cell setting", other)
                ))
            }
        }
    }
    if border.is_some() || border_color.is_some() {
        st = st.border(border.unwrap_or(BorderStyle::Thin), border_color);
    }
    if let Some(formula) = &f {
        let sc = &ctx.scope;
        if let Some(why) = formula_problem(formula, &sc.sheets, &sc.tables, &sc.names) {
            return Err(format!("f: {why}"));
        }
    }
    if let Some(l) = &link {
        link_problem(l, &ctx.scope.sheets)?;
    }
    let value = match v {
        Some(raw) => raw.get(),
        None => "null",
    };
    let t_is_error = t.as_deref() == Some("error");
    let val = match (&f, t.as_deref()) {
        (Some(formula), _) => {
            let cached = match scalar(value)? {
                Val::Empty => Cv::None,
                Val::Text(t) if t_is_error => Cv::Error(t),
                Val::Text(t) => Cv::Text(t),
                Val::Number(n) => Cv::Number(n),
                Val::Bool(b) => Cv::Bool(b),
                _ => Cv::None,
            };
            Val::Formula(formula.clone(), cached)
        }
        (None, Some("date")) => match scalar(value)? {
            Val::Text(s) => Val::Date(DateTime::parse(&s).map_err(|e| e.to_string())?),
            Val::Empty => Val::Empty,
            _ => return Err("a date cell needs an ISO date string such as \"2026-03-01\"".into()),
        },
        (None, Some("text")) => match scalar(value)? {
            Val::Number(n) => Val::Text(Cow::Borrowed(n)),
            Val::Bool(b) => Val::Text(Cow::Borrowed(if b { "TRUE" } else { "FALSE" })),
            other => other,
        },
        (None, Some("number")) => match scalar(value)? {
            Val::Text(Cow::Borrowed(s)) => Val::Number(s),
            Val::Text(Cow::Owned(_)) => return Err("a number cell can't have escapes in it".into()),
            other => other,
        },
        (None, Some(other)) if other != "string" && other != "bool" && other != "boolean" => {
            return Err(format!(
                "cell type \"{other}\" is not one of date, text, number"
            ));
        }
        (None, _) => scalar(value)?,
    };
    if link.is_some() && !styled {
        // Excel's look for a link.
        st = st.font_rgb(0x0563C1).underline(Underline::Single);
        styled = true;
    }
    let style = if styled {
        ctx.w.add_style(&st).map_err(|e| e.to_string())?
    } else {
        StyleId::DEFAULT
    };
    Ok((val, style, link, comment))
}

/// A link the docs do not allow: only http, https and mailto addresses, or a cell of a sheet of this workbook.
fn link_problem(l: &LinkTarget, sheets: &[String]) -> Result<(), String> {
    match l {
        LinkTarget::Url(u) if !crate::mcp_write::safe_url(u) => Err(format!(
            "link.url: only http://, https:// and mailto: links are written; got \"{}\"",
            crate::mcp_write::clip(u)
        )),
        LinkTarget::Cell { sheet, cell } => {
            let target = format!("'{}'!{cell}", sheet.replace('\'', "''"));
            if plain_reference(&target, sheets) {
                Ok(())
            } else {
                Err("link: `sheet` must be a sheet name of this workbook and `cell` a cell such as A1".into())
            }
        }
        _ => Ok(()),
    }
}

/// Checks of the settings that Excel reads as references, once every sheet is known: defined names,
/// validation lists from a range. Same rules as the MCP tool.
fn check_head(h: &Head) -> Result<(), Failure> {
    let sheets: Vec<String> = h.sheets.iter().map(|s| s.name.clone()).collect();
    let plain = |t: &str, at: &str| -> Result<(), Failure> {
        if plain_reference(t, &sheets) {
            Ok(())
        } else {
            Err((
                65,
                format!(
                    "{at}: \"{}\" is not a plain reference. Only a cell or range such as Sheet1!$A$1:$B$9 (this workbook) is accepted, not formulas, names or other workbooks.",
                    crate::mcp_write::clip(t)
                ),
            ))
        }
    };
    for (i, (_, r)) in h.names.iter().enumerate() {
        plain(r, &format!("names[{i}].ref"))?;
    }
    let mut points = 0u64;
    for s in &h.sheets {
        if s.charts.len() + s.images.len() > fetlar::write::xlsx::MAX_DRAWINGS_PER_SHEET {
            return Err((
                65,
                format!(
                    "sheet \"{}\": at most {} pictures and charts on a sheet",
                    s.name,
                    fetlar::write::xlsx::MAX_DRAWINGS_PER_SHEET
                ),
            ));
        }
        for (n, c) in s.charts.iter().enumerate() {
            let at = format!("sheet \"{}\", charts[{n}]", s.name);
            let used = c.check(&s.name).map_err(|e| (65, format!("{at}: {e}")))?;
            // Every series range is at most MAX_SERIES_POINTS (checked above); the workbook's total is
            // bounded too, since the cached values are held while the rows are read.
            for se in &c.series {
                for r in std::iter::once(&se.values).chain(se.categories.iter()) {
                    if let Ok((_, r)) = parse_chart_ref(r, &s.name) {
                        points += u64::from(r.last_row - r.first_row + 1)
                            * u64::from(r.last_col - r.first_col + 1);
                    }
                }
            }
            if points > MAX_CHART_POINTS {
                return Err((
                    65,
                    format!(
                        "{at}: the charts of this workbook read more than {MAX_CHART_POINTS} cells in all; plot fewer or smaller ranges"
                    ),
                ));
            }
            for u in used {
                if !sheets.iter().any(|x| x.to_lowercase() == u.to_lowercase()) {
                    return Err((
                        65,
                        format!(
                            "{at}: the range reads from the sheet \"{u}\", which is not a sheet of this workbook"
                        ),
                    ));
                }
            }
        }
        for v in &s.validations {
            if let ValidationKind::ListRef(r) = &v.kind {
                plain(r, &format!("sheet \"{}\", validations source", s.name))?;
            }
        }
    }
    Ok(())
}

/// The members of a JSON object, values left raw.
fn parse_object<'de>(raw: &'de str) -> Result<Vec<(Cow<'de, str>, &'de RawValue)>, String> {
    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = Vec<(Cow<'de, str>, &'de RawValue)>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut v = Vec::new();
            while let Some(k) = map.next_key::<Cow<'de, str>>()? {
                v.push((k, map.next_value::<&'de RawValue>()?));
            }
            Ok(v)
        }
    }
    let mut de = serde_json::Deserializer::from_str(raw);
    de.deserialize_map(V)
        .map_err(|_| "not a valid cell".to_string())
}
