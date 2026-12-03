//! `fetlar write` for kind docx: blocks (or sections of blocks) streamed from JSON into a `DocxWriter`.
//!
//! The input is read in two passes. The first collects what must be known before the body (properties,
//! styles, defaults, headers and footers, the page setup of each section); the second streams the blocks
//! into the writer one at a time, so the document is never held in memory (the JSON input is, and pictures
//! until the end).

use super::xlsx::{check_duplicates, failure, Held, UNS};
use super::{finish_output, is_broken_pipe, open_output, Args, Failure, Output};
use fetlar::write::docx::{
    has_rtl, Align, Border, BorderStyle, BreakKind, CellFormat, Color, Columns, Defaults,
    DocProperties, DocxOptions, DocxWriter, Field, HeaderFooterRefs, Highlight, Image, Inline,
    InlinePicture, Lang, Length, LineNumbers, LineSpacing, Link, ListDef, ListId, ListInstance,
    ListLevel, Margins, NoteId, NumberFormat, PageMargins, PaperSize, ParaFormat, RowFormat,
    RunFormat, SectionProps, SectionStart, Shading, StyleDef, StyleKind, Suffix, TabKind,
    TabLeader, TabStop, TableBorders, TableCondition, TableConditionFormat, TableFormat,
    TableStyleDef, TextBox, TextBoxAlign, TocEntry, TocOptions, Underline, VAlign, VMerge,
    VertAlign, Watermark, Width,
};
use fetlar::write::DateTime;
use serde::de::{
    DeserializeSeed, Deserializer, Error as _, IgnoredAny, MapAccess, SeqAccess, Visitor,
};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

type R<T> = Result<T, String>;

/// `key` is only allowed together with `needs`.
fn only_with(what: &str, key: &str, with: &str) -> String {
    format!("{UNS}docx {what} \"{key}\" only works together with {with}")
}

fn uns(what: &str, key: &str) -> String {
    let base = format!("{UNS}docx {what} \"{key}\" is not supported by this writer yet");
    match hint(what, key) {
        Some(h) => format!("{base}. {h}"),
        None => base,
    }
}

/// What to do instead of a key or block type the writer does not have.
fn hint(what: &str, key: &str) -> Option<&'static str> {
    let k = key.to_ascii_lowercase();
    Some(match (what, k.as_str()) {
        ("heading setting", "num_format" | "ordered" | "list") => {
            "Headings are numbered with the top-level \"heading_numbers\" (for example \"1.1\"); a heading leaves the numbering with \"numbered\": false"
        }
        ("paragraph setting", "level" | "ordered" | "num_format" | "list" | "start") => {
            "Those belong to a list_item block (or \"level\" to a heading)"
        }
        ("heading setting" | "paragraph setting" | "list_item setting", "numbered") => {
            "\"numbered\" is for a heading, and only with the top-level \"heading_numbers\""
        }
        ("block type", "chart" | "graph" | "plot") => {
            "A chart cannot be written into a Word file: put its numbers in a table, or make the picture elsewhere and add it as an image block (a PNG, JPEG or GIF path or data: URI)"
        }
        ("block type", "textbox" | "text-box" | "callout" | "box" | "frame" | "sidebar") => {
            "Use the block type \"text_box\" (a framed box with blocks inside), or a one-cell table with shading"
        }
        ("block type", "shape" | "diagram" | "drawing" | "svg") => {
            "Shapes are not written: add the drawing as an image block (PNG, JPEG, GIF), or use a text_box for a framed note"
        }
        ("block type", "equation" | "math" | "formula") => {
            "Equations are not written: put the formula in a paragraph as text, or as an image block"
        }
        ("block type", "list" | "bullets" | "ul" | "ol") => {
            "Use one list_item block per item, with \"ordered\" and \"level\""
        }
        ("block type", "code" | "pre") => {
            "Use a paragraph with \"font\": \"Consolas\" and \"shading\": \"F3F3F3\""
        }
        ("block type", "quote" | "blockquote") => "Use a paragraph with \"style\": \"Quote\"",
        ("block type", "rule" | "hr" | "divider" | "line") => {
            "Use an empty paragraph with \"border\": {\"bottom\": true}"
        }
        ("block type", "section_break" | "break" | "column_break") => {
            "Use \"sections\" for a new page setup, or a page_break block"
        }
        ("block type", "footnote" | "endnote") => {
            "Notes are runs: {\"text\": \"word\", \"footnote\": \"the note\"}"
        }
        ("image setting", "float" | "wrap" | "anchor" | "position") => {
            "Pictures sit in their own paragraph (use \"align\"); to put one beside text, use a table with two columns or a text_box"
        }
        ("setting", "header" | "footer") => "Use \"headers\" or \"footers\" (with default, first, even)",
        ("setting", "numbering" | "heading_numbering" | "headings_numbered" | "number_headings") => {
            "Use \"heading_numbers\": \"1.1\""
        }
        ("setting", "background" | "page_color" | "theme") => {
            "Page background and themes are not written; shade a table or paragraph instead"
        }
        ("setting", "toc") => "A table of contents is a block: {\"type\": \"toc\", \"levels\": \"1-3\"}",
        ("run setting", "image" | "picture") => "A picture is an image block of its own",
        _ => return None,
    })
}

pub(super) fn go(a: &Args, data: &[u8], name: &str) -> Result<(), Failure> {
    for (given, flag) in [
        (a.delimiter.is_some(), "--delimiter"),
        (a.no_bom, "--no-bom"),
        (a.lf, "--lf"),
        (a.encoding.is_some(), "--encoding"),
        (a.guard_formulas, "--guard-formulas"),
        (a.shared_strings, "--shared-strings"),
    ] {
        if given {
            let only = if flag == "--shared-strings" {
                "xlsx"
            } else {
                "csv"
            };
            return Err((2, format!("{flag} is for {only} output only")));
        }
    }
    check_duplicates(data, name)?;
    let mut head = parse_head(data, name)?;
    if data.windows(5).any(|w| w == b"\"toc\"") {
        head.headings = scan_headings(data, &head).map_err(|m| (65, m))?;
    }
    let mut opts = if a.safe {
        DocxOptions::safe()
    } else {
        DocxOptions::default()
    }
    .properties(head.props.clone())
    .defaults(head.defaults.clone())
    .update_fields_on_open(head.update_fields);
    if let Some(c) = a.compression {
        opts = opts.compression(c);
    }
    opts = opts.large_file(a.large_file);
    let base = a
        .input()
        .parent()
        .map(Path::to_path_buf)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("."));
    for f in super::fonts::load(&head.embed_fonts, &base)? {
        opts = opts.embed_font(f);
    }
    super::fonts::warn_missing(data, &opts.embedded_fonts);
    opts.validate().map_err(|e| (2, e.to_string()))?;
    let out_name = a.output().to_string_lossy().into_owned();
    let Output { sink, temp } = open_output(a.output(), &out_name)?;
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

// ------------------------------------------------------------------------------------------ first pass

struct SecHead {
    /// The section's own keys (without `blocks`).
    keys: Map<String, Value>,
}

struct Head {
    props: DocProperties,
    defaults: Defaults,
    update_fields: bool,
    /// `embed_fonts`: paths or data: URIs of TrueType files.
    embed_fonts: Vec<String>,
    rtl: bool,
    styles: Vec<StyleDef>,
    lists: Vec<(String, ListDef)>,
    headers: Option<Value>,
    footers: Option<Value>,
    sections: Vec<SecHead>,
    /// Blocks sit at the top level (no `sections`).
    flat: bool,
    /// The headings of the body when the input has a table of contents (else empty).
    headings: Vec<HeadingInfo>,
    /// `heading_numbers`: the multilevel list Heading 1 to 9 are numbered with.
    heading_numbers: Option<ListDef>,
    /// `watermark` of the whole document (a section can have its own).
    watermark: Option<Value>,
}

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

impl<'s> HeadVisitor<'s> {
    fn fail<E: serde::de::Error>(&mut self, m: String) -> E {
        let f = failure(m.clone());
        *self.slot = Some(f);
        E::custom(m)
    }
}

impl<'de> Visitor<'de> for HeadVisitor<'_> {
    type Value = Head;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object with \"blocks\" or \"sections\"")
    }
    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<Head, A::Error> {
        let mut head = Head {
            props: DocProperties::default(),
            defaults: Defaults::default(),
            update_fields: false,
            embed_fonts: Vec::new(),
            rtl: false,
            styles: Vec::new(),
            lists: Vec::new(),
            headers: None,
            footers: None,
            sections: Vec::new(),
            flat: true,
            headings: Vec::new(),
            heading_numbers: None,
            watermark: None,
        };
        let (mut saw_blocks, mut saw_sections) = (false, false);
        let mut defaults: Option<Value> = None;
        let mut rtl: Option<bool> = None;
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match &*key {
                "blocks" => {
                    saw_blocks = true;
                    map.next_value::<IgnoredAny>()?;
                }
                "sections" => {
                    saw_sections = true;
                    head.flat = false;
                    head.sections = map.next_value_seed(SectionsHead)?;
                }
                "properties" => {
                    let v = map.next_value::<Value>()?;
                    match properties(&v) {
                        Ok(p) => head.props = p,
                        Err(m) => return Err(self.fail(m)),
                    }
                }
                "defaults" => defaults = Some(map.next_value::<Value>()?),
                "styles" => {
                    let v = map.next_value::<Value>()?;
                    match styles(&v) {
                        Ok(s) => head.styles = s,
                        Err(m) => return Err(self.fail(m)),
                    }
                }
                "lists" => {
                    let v = map.next_value::<Value>()?;
                    match list_defs(&v) {
                        Ok(s) => head.lists = s,
                        Err(m) => return Err(self.fail(m)),
                    }
                }
                "heading_numbers" => {
                    let v = map.next_value::<Value>()?;
                    match heading_numbers_def(&v) {
                        Ok(d) => head.heading_numbers = d,
                        Err(m) => return Err(self.fail(m)),
                    }
                }
                "watermark" => {
                    let v = map.next_value::<Value>()?;
                    if !matches!(v, Value::Null | Value::Bool(false)) {
                        if let Err(m) = watermark_of(&v) {
                            return Err(self.fail(m));
                        }
                        head.watermark = Some(v);
                    }
                }
                "headers" => head.headers = Some(map.next_value::<Value>()?),
                "footers" => head.footers = Some(map.next_value::<Value>()?),
                "rtl" => rtl = Some(map.next_value::<bool>()?),
                "update_fields" => head.update_fields = map.next_value::<bool>()?,
                "embed_fonts" => head.embed_fonts = map.next_value::<Vec<String>>()?,
                "kind" | "about" | "expect" | "asserts" | "informational" | "features" => {
                    map.next_value::<IgnoredAny>()?;
                }
                other => return Err(self.fail(uns("setting", other))),
            }
        }
        if !saw_blocks && !saw_sections {
            return Err(self.fail("missing \"blocks\" or \"sections\" in the input".into()));
        }
        if saw_blocks && saw_sections {
            return Err(self.fail("use either \"blocks\" or \"sections\", not both".into()));
        }
        head.rtl = rtl.unwrap_or(false);
        if let Some(d) = defaults {
            match defaults_of(&d, head.rtl) {
                Ok(x) => head.defaults = x,
                Err(m) => return Err(self.fail(m)),
            }
        } else if head.rtl {
            head.defaults = rtl_defaults();
        }
        if head.flat {
            head.sections.push(SecHead { keys: Map::new() });
        }
        Ok(head)
    }
}

struct SectionsHead;

impl<'de> DeserializeSeed<'de> for SectionsHead {
    type Value = Vec<SecHead>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Vec<SecHead>, D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for SectionsHead {
    type Value = Vec<SecHead>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("\"sections\" as a list")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<SecHead>, A::Error> {
        let mut v = Vec::new();
        while let Some(s) = seq.next_element_seed(SectionKeys)? {
            v.push(s);
        }
        Ok(v)
    }
}

struct SectionKeys;

impl<'de> DeserializeSeed<'de> for SectionKeys {
    type Value = SecHead;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<SecHead, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for SectionKeys {
    type Value = SecHead;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a section as an object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<SecHead, A::Error> {
        let mut keys = Map::new();
        while let Some(k) = map.next_key::<String>()? {
            if k == "blocks" {
                map.next_value::<IgnoredAny>()?;
            } else {
                let v = map.next_value::<Value>()?;
                keys.insert(k, v);
            }
        }
        Ok(SecHead { keys })
    }
}

// ------------------------------------------------------------------------------------ small readers

fn obj<'a>(v: &'a Value, what: &str) -> R<&'a Map<String, Value>> {
    v.as_object()
        .ok_or_else(|| format!("{what} must be an object"))
}

fn strict(m: &Map<String, Value>, known: &[&str], what: &str) -> R<()> {
    for k in m.keys() {
        if !known.contains(&k.as_str()) && k != "about" {
            return Err(valid_keys(uns(what, k), known));
        }
    }
    Ok(())
}

/// `msg` followed by the keys that would have been accepted.
fn valid_keys(msg: String, known: &[&str]) -> String {
    let mut keys: Vec<&str> = known.iter().copied().filter(|k| *k != "about").collect();
    keys.sort_unstable();
    keys.dedup();
    format!("{msg}. Valid keys here: {}", keys.join(", "))
}

fn get_s<'a>(m: &'a Map<String, Value>, k: &str) -> R<Option<&'a str>> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("\"{k}\" must be text")),
    }
}

fn get_b(m: &Map<String, Value>, k: &str) -> R<Option<bool>> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("\"{k}\" must be true or false")),
    }
}

fn get_f(m: &Map<String, Value>, k: &str) -> R<Option<f64>> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(f) if f.is_finite() => Ok(Some(f)),
            _ => Err(format!("\"{k}\" is not a usable number")),
        },
        Some(_) => Err(format!("\"{k}\" must be a number")),
    }
}

fn get_u(m: &Map<String, Value>, k: &str) -> R<Option<u64>> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("\"{k}\" must be a whole number, 0 or more")),
        Some(_) => Err(format!("\"{k}\" must be a whole number")),
    }
}

fn get_color(m: &Map<String, Value>, k: &str) -> R<Option<Color>> {
    match get_s(m, k)? {
        Some(s) => Color::parse(s)
            .map(Some)
            .map_err(|e| format!("\"{k}\": {e}")),
        None => Ok(None),
    }
}

fn inches(m: &Map<String, Value>, k: &str) -> R<Option<Length>> {
    Ok(get_f(m, k)?.map(Length::inches))
}

fn points(m: &Map<String, Value>, k: &str) -> R<Option<Length>> {
    Ok(get_f(m, k)?.map(Length::pt))
}

fn fail_str<T>(s: &str, what: &str, allowed: &str) -> R<T> {
    Err(format!("\"{s}\" is not a {what} ({allowed})"))
}

fn properties(v: &Value) -> R<DocProperties> {
    let m = obj(v, "\"properties\"")?;
    let known = [
        "title",
        "author",
        "subject",
        "keywords",
        "comments",
        "description",
        "category",
        "company",
        "last_modified_by",
        "language",
        "created",
        "modified",
        "custom",
    ];
    strict(m, &known, "property")?;
    let mut p = DocProperties::default();
    for (k, v) in m {
        let t = |v: &Value| v.as_str().map(str::to_string);
        match k.as_str() {
            "title" => p.title = t(v),
            "author" => p.author = t(v),
            "subject" => p.subject = t(v),
            "keywords" => p.keywords = t(v),
            "comments" | "description" => p.comments = t(v),
            "category" => p.category = t(v),
            "company" => p.company = t(v),
            "last_modified_by" => p.last_modified_by = t(v),
            "language" => p.language = t(v),
            "created" | "modified" => {
                if let Some(s) = v.as_str() {
                    let d = DateTime::parse(s).map_err(|e| format!("\"{k}\": {e}"))?;
                    if k == "created" {
                        p.created = Some(d);
                    } else {
                        p.modified = Some(d);
                    }
                }
            }
            "custom" => {
                let c = obj(v, "\"custom\"")?;
                for (name, val) in c {
                    use fetlar::write::docx::CustomValue as C;
                    let cv = match val {
                        Value::String(s) => C::Text(s.clone()),
                        Value::Bool(b) => C::Bool(*b),
                        Value::Number(n) => match n.as_i64().and_then(|i| i32::try_from(i).ok()) {
                            Some(i) => C::Int(i),
                            None => C::Float(n.as_f64().unwrap_or(0.0)),
                        },
                        _ => {
                            return Err(format!(
                                "custom property \"{name}\" must be text, a number or a boolean"
                            ))
                        }
                    };
                    p.custom.push((name.clone(), cv));
                }
            }
            _ => {}
        }
    }
    Ok(p)
}

/// Defaults for a right-to-left document: right to left, with Arabic as the complex-script language only.
/// The main language stays the library's default (so Latin text is not spell-checked as Arabic); the user
/// sets `defaults.lang` and `defaults.bidi_lang` (for example `he-IL`) to change either.
fn rtl_defaults() -> Defaults {
    let mut d = Defaults::default();
    d.lang.bidi = Some("ar-SA".into());
    d.rtl = true;
    d
}

fn defaults_of(v: &Value, rtl: bool) -> R<Defaults> {
    let m = obj(v, "\"defaults\"")?;
    strict(
        m,
        &[
            "font",
            "cs_font",
            "east_asia_font",
            "size",
            "lang",
            "bidi_lang",
            "rtl",
            "space_after",
            "line_spacing",
        ],
        "default",
    )?;
    let mut d = if get_b(m, "rtl")?.unwrap_or(rtl) {
        rtl_defaults()
    } else {
        Defaults::default()
    };
    if let Some(f) = get_s(m, "font")? {
        d.fonts.ascii = Some(f.into());
        d.fonts.h_ansi = Some(f.into());
    }
    if let Some(f) = get_s(m, "cs_font")? {
        d.fonts.cs = Some(f.into());
    }
    if let Some(f) = get_s(m, "east_asia_font")? {
        d.fonts.east_asia = Some(f.into());
    }
    if let Some(s) = get_f(m, "size")? {
        d.size = s as f32;
    }
    if let Some(l) = get_s(m, "lang")? {
        d.lang.val = Some(l.into());
    }
    if let Some(l) = get_s(m, "bidi_lang")? {
        d.lang.bidi = Some(l.into());
    }
    if let Some(s) = get_f(m, "space_after")? {
        d.space_after_pt = s as f32;
    }
    if let Some(s) = get_f(m, "line_spacing")? {
        d.line_spacing = s as f32;
    }
    Ok(d)
}

fn num_format(s: &str) -> R<NumberFormat> {
    let lower = s.to_ascii_lowercase();
    let alias = match lower.as_str() {
        "arabic-indic" | "arabicindic" | "arabic_indic" => "hindiNumbers",
        "arabic_letters" | "arabicletters" => "arabicAlpha",
        "abjad" => "arabicAbjad",
        "decimal_zero" => "decimalZero",
        "upper_roman" => "upperRoman",
        "lower_roman" => "lowerRoman",
        "upper_letter" => "upperLetter",
        "lower_letter" => "lowerLetter",
        _ => s,
    };
    NumberFormat::from_name(alias).ok_or_else(|| {
        format!("\"{s}\" is not a number format (decimal, upperRoman, lowerRoman, upperLetter, lowerLetter, arabicAlpha, arabicAbjad, hindiNumbers, bullet, ...)")
    })
}

/// `heading_numbers`: a style name, `true` (1, 1.1, 1.1.1), or `{"style", "start", "levels", "suffix"}`.
fn heading_numbers_def(v: &Value) -> R<Option<ListDef>> {
    const STYLES: &str = "\"1.1\", \"1.1.\", \"chapter\", \"A.\", \"I.\", \"I.A.1\", \"arabic-indic\" (\u{661}.\u{661}), \"abjad\" (\u{623}.)";
    let (style, start, levels, suffix) = match v {
        Value::Null | Value::Bool(false) => return Ok(None),
        Value::Bool(true) => ("1.1".to_string(), 1u32, 9usize, None),
        Value::String(s) => (s.clone(), 1, 9, None),
        Value::Object(o) => {
            strict(
                o,
                &["style", "start", "levels", "suffix"],
                "heading_numbers setting",
            )?;
            let levels = match get_u(o, "levels")? {
                None => 9,
                Some(n) if (1..=9).contains(&n) => n as usize,
                Some(_) => return Err("heading_numbers \"levels\" is 1 to 9".into()),
            };
            let start = match get_u(o, "start")? {
                None => 1,
                Some(n) if (1..=9999).contains(&n) => n as u32,
                Some(_) => return Err("heading_numbers \"start\" is 1 to 9999".into()),
            };
            let suffix = match get_s(o, "suffix")? {
                None => None,
                Some("tab") => Some(Suffix::Tab),
                Some("space") => Some(Suffix::Space),
                Some("nothing") => Some(Suffix::Nothing),
                Some(x) => return fail_str(x, "suffix", "tab, space or nothing"),
            };
            (
                get_s(o, "style")?.unwrap_or("1.1").to_string(),
                start,
                levels,
                suffix,
            )
        }
        _ => return Err("\"heading_numbers\" is true, a style name or an object".into()),
    };
    let join = |i: usize| {
        (1..=i + 1)
            .map(|n| format!("%{n}"))
            .collect::<Vec<_>>()
            .join(".")
    };
    let at = |i: usize| Length(432 + 144 * i as i32);
    let mut lv: Vec<ListLevel> = Vec::new();
    let key = style.trim().to_lowercase();
    for i in 0..9usize {
        let level = match key.as_str() {
            "1.1" | "decimal" | "legal" => {
                ListLevel::new(NumberFormat::Decimal, &join(i)).indent(at(i), at(i))
            }
            "1.1." => {
                ListLevel::new(NumberFormat::Decimal, &format!("{}.", join(i))).indent(at(i), at(i))
            }
            "chapter" => {
                if i == 0 {
                    ListLevel::new(NumberFormat::Decimal, "Chapter %1")
                        .indent(Length(0), Length(0))
                        .suffix(Suffix::Space)
                } else {
                    ListLevel::new(NumberFormat::Decimal, &join(i)).indent(at(i), at(i))
                }
            }
            "a." | "i." => {
                let first = if key == "a." {
                    NumberFormat::UpperLetter
                } else {
                    NumberFormat::UpperRoman
                };
                if i == 0 {
                    ListLevel::new(first, "%1.").indent(at(0), at(0))
                } else {
                    ListLevel::new(NumberFormat::Decimal, &join(i)).indent(at(i), at(i))
                }
            }
            "i.a.1" | "outline" => {
                let (f, t) = match i {
                    0 => (NumberFormat::UpperRoman, "%1."),
                    1 => (NumberFormat::UpperLetter, "%2."),
                    2 => (NumberFormat::Decimal, "%3."),
                    3 => (NumberFormat::LowerLetter, "%4)"),
                    4 => (NumberFormat::LowerRoman, "%5)"),
                    5 => (NumberFormat::Decimal, "(%6)"),
                    6 => (NumberFormat::LowerLetter, "(%7)"),
                    7 => (NumberFormat::LowerRoman, "(%8)"),
                    _ => (NumberFormat::Decimal, "%9)"),
                };
                ListLevel::new(f, t).indent(at(i), at(i))
            }
            "arabic-indic" | "arabic_indic" | "hindi" | "\u{661}.\u{661}" => {
                ListLevel::new(NumberFormat::HindiNumbers, &join(i)).indent(at(i), at(i))
            }
            "abjad" | "\u{623}." | "\u{623}" => {
                if i == 0 {
                    ListLevel::new(NumberFormat::ArabicAbjad, "%1.").indent(at(0), at(0))
                } else {
                    ListLevel::new(NumberFormat::HindiNumbers, &join(i)).indent(at(i), at(i))
                }
            }
            _ => {
                return Err(format!(
                    "\"{style}\" is not a heading number style. Styles: {STYLES}"
                ))
            }
        };
        let level = match suffix {
            Some(sfx) => level.suffix(sfx),
            None => level,
        };
        lv.push(level);
    }
    lv.truncate(levels);
    if let Some(l) = lv.first_mut() {
        l.start = start;
    }
    Ok(Some(ListDef::new(lv)))
}

/// A watermark: its text, or `{"text", "color", "opacity", "font", "diagonal"}`.
fn watermark_of(v: &Value) -> R<Watermark> {
    match v {
        Value::String(t) if !t.trim().is_empty() => Ok(Watermark::new(t)),
        Value::String(_) => Err("a watermark needs text".into()),
        Value::Object(o) => {
            strict(
                o,
                &["text", "color", "opacity", "font", "diagonal"],
                "watermark setting",
            )?;
            let t = get_s(o, "text")?
                .filter(|t| !t.trim().is_empty())
                .ok_or("a watermark needs \"text\"")?;
            let mut w = Watermark::new(t);
            if let Some(c) = get_color(o, "color")? {
                w = w.color(c);
            }
            if let Some(op) = get_f(o, "opacity")? {
                if !(0.0..=1.0).contains(&op) {
                    return Err("a watermark's \"opacity\" is 0 to 1".into());
                }
                w = w.opacity(op as f32);
            }
            if let Some(f) = get_s(o, "font")? {
                w = w.font(f);
            }
            if let Some(d) = get_b(o, "diagonal")? {
                w = w.diagonal(d);
            }
            Ok(w)
        }
        _ => Err("a watermark is text such as \"DRAFT\" or {\"text\": ..., \"color\": ...}".into()),
    }
}

/// `v` (a header's content) with a run holding the watermark added to its first paragraph.
fn inject_watermark(v: Value, wm: &Value) -> Value {
    let run = || {
        let mut r = Map::new();
        r.insert("watermark".into(), wm.clone());
        Value::Object(r)
    };
    let para = |runs: Vec<Value>| {
        let mut p = Map::new();
        p.insert("type".into(), Value::String("paragraph".into()));
        p.insert("runs".into(), Value::Array(runs));
        Value::Object(p)
    };
    let in_blocks = |mut blocks: Vec<Value>| -> Vec<Value> {
        for b in blocks.iter_mut() {
            let Some(m) = b.as_object_mut() else { continue };
            if m.get("type").and_then(Value::as_str) != Some("paragraph") {
                continue;
            }
            if let Some(Value::Array(r)) = m.get_mut("runs") {
                r.push(run());
                return blocks;
            }
            if let Some(Value::String(t)) = m.get("text").cloned() {
                if !m.keys().any(|k| RUN_KEYS.contains(&k.as_str())) {
                    m.remove("text");
                    m.insert("runs".into(), Value::Array(vec![Value::String(t), run()]));
                    return blocks;
                }
            }
        }
        blocks.insert(0, para(vec![run()]));
        blocks
    };
    match v {
        Value::String(t) => Value::Array(vec![Value::String(t), run()]),
        Value::Array(a) if !a.is_empty() && a.iter().all(|x| x.get("type").is_some()) => {
            Value::Array(in_blocks(a))
        }
        Value::Array(mut a) => {
            a.push(run());
            Value::Array(a)
        }
        Value::Object(mut o) if o.contains_key("blocks") => {
            if let Some(Value::Array(b)) = o.remove("blocks") {
                o.insert("blocks".into(), Value::Array(in_blocks(b)));
            }
            Value::Object(o)
        }
        Value::Object(mut o) => {
            match o.get_mut("runs") {
                Some(Value::Array(r)) => r.push(run()),
                _ => {
                    let has_run_keys = o.keys().any(|k| RUN_KEYS.contains(&k.as_str()));
                    if has_run_keys {
                        return Value::Array(in_blocks(vec![Value::Object(o)]));
                    }
                    let mut runs = Vec::new();
                    if let Some(t) = o.remove("text") {
                        runs.push(t);
                    }
                    runs.push(run());
                    o.insert("runs".into(), Value::Array(runs));
                }
            }
            Value::Object(o)
        }
        other => other,
    }
}

/// The `headers` of a section with the watermark in each header it has (and in the ones it needs: the
/// default, and the first-page one on a section with a different first page). `wm` of `None` makes a blank
/// header, to take away a watermark an earlier section had.
fn headers_with_watermark(
    h: Option<Value>,
    wm: Option<&Value>,
    title_page: bool,
    inherits_default: bool,
) -> Value {
    let mut m = match h {
        Some(Value::Object(m)) => m,
        Some(other) => return other,
        None => Map::new(),
    };
    if !inherits_default {
        m.entry("default").or_insert(Value::String(String::new()));
    }
    if title_page {
        m.entry("first").or_insert(Value::String(String::new()));
    }
    if let Some(w) = wm {
        for k in ["default", "first", "even"] {
            if let Some(c) = m.remove(k) {
                m.insert(k.into(), inject_watermark(c, w));
            }
        }
    }
    Value::Object(m)
}

fn list_defs(v: &Value) -> R<Vec<(String, ListDef)>> {
    let m = obj(v, "\"lists\"")?;
    let mut out = Vec::new();
    for (name, d) in m {
        let o = obj(d, "a list definition")?;
        strict(o, &["format", "legal", "bullets", "levels"], "list setting")?;
        let def = if get_b(o, "legal")?.unwrap_or(false) {
            ListDef::legal()
        } else if get_b(o, "bullets")?.unwrap_or(false) {
            ListDef::bullets()
        } else if let Some(f) = get_s(o, "format")? {
            ListDef::numbered_in(num_format(f)?)
        } else {
            ListDef::numbered()
        };
        out.push((name.clone(), def));
    }
    Ok(out)
}

fn styles(v: &Value) -> R<Vec<StyleDef>> {
    let arr = v.as_array().ok_or("\"styles\" must be a list")?;
    arr.iter().map(style_def).collect()
}

const PARA_KEYS: &[&str] = &[
    "style",
    "align",
    "rtl",
    "space_before",
    "space_after",
    "line_spacing",
    "line_exact",
    "line_at_least",
    "indent_left",
    "indent_right",
    "indent_first",
    "indent_hanging",
    "keep_with_next",
    "keep_together",
    "page_break_before",
    "widow_control",
    "outline_level",
    "shading",
    "border",
    "tabs",
    "contextual_spacing",
    "suppress_line_numbers",
];

const RUN_KEYS: &[&str] = &[
    "bold",
    "italic",
    "underline",
    "underline_color",
    "strike",
    "double_strike",
    "color",
    "highlight",
    "size",
    "font",
    "cs_font",
    "east_asia_font",
    "superscript",
    "subscript",
    "small_caps",
    "all_caps",
    "hidden",
    "spacing",
    "shading",
    "lang",
    "bold_cs",
    "italic_cs",
    "size_cs",
    "no_proof",
];

fn style_def(v: &Value) -> R<StyleDef> {
    let m = obj(v, "a style")?;
    let mut known = vec![
        "id",
        "name",
        "type",
        "based_on",
        "next",
        "link",
        "quick",
        "priority",
        "borders",
        "first_row",
        "band_rows",
        "hidden",
    ];
    known.extend_from_slice(PARA_KEYS);
    known.extend_from_slice(RUN_KEYS);
    strict(m, &known, "style setting")?;
    let id = get_s(m, "id")?.ok_or("a style needs an \"id\"")?;
    let name = get_s(m, "name")?.unwrap_or(id);
    let kind = match get_s(m, "type")?.unwrap_or("paragraph") {
        "paragraph" => StyleKind::Paragraph,
        "character" => StyleKind::Character,
        "table" => StyleKind::Table,
        o => return fail_str(o, "style type", "paragraph, character or table"),
    };
    let mut s = StyleDef::new(kind, id, name);
    if kind == StyleKind::Table {
        s.table = Some(TableStyleDef::default());
    }
    if let Some(b) = get_s(m, "based_on")? {
        s.based_on = Some(b.into());
    }
    if let Some(b) = get_s(m, "next")? {
        s.next = Some(b.into());
    }
    if let Some(b) = get_s(m, "link")? {
        s.link = Some(b.into());
    }
    s.quick_format = get_b(m, "quick")?.unwrap_or(false);
    s.semi_hidden = get_b(m, "hidden")?.unwrap_or(false);
    if let Some(p) = get_u(m, "priority")? {
        s.ui_priority = Some(p as u32);
    }
    let rtl = get_b(m, "rtl")?;
    s.run = run_format(m, None)?;
    if kind != StyleKind::Character {
        s.para = para_format(m, rtl)?;
        s.para.style = None;
    } else if rtl.is_some() {
        s.run.rtl = rtl;
    }
    if kind == StyleKind::Table {
        let mut t = TableStyleDef::default();
        match m.get("borders") {
            Some(Value::Bool(true)) => t.borders = Some(TableBorders::grid(Border::single())),
            Some(Value::Bool(false)) | None => {}
            Some(other) => t.borders = Some(TableBorders::grid(border_of(other)?)),
        }
        if let Some(fr) = m.get("first_row") {
            let o = obj(fr, "\"first_row\"")?;
            strict(o, &["bold", "color", "shading"], "first_row setting")?;
            let mut c = TableConditionFormat::new(TableCondition::FirstRow);
            if get_b(o, "bold")?.unwrap_or(false) {
                c.run = c.run.bold(true);
            }
            if let Some(col) = get_color(o, "color")? {
                c.run = c.run.color(col);
            }
            if let Some(f) = get_color(o, "shading")? {
                c = c.shading(Shading::fill(f));
            }
            t.conditions.push(c);
        }
        if let Some(br) = m.get("band_rows") {
            let o = obj(br, "\"band_rows\"")?;
            strict(o, &["shading"], "band_rows setting")?;
            if let Some(f) = get_color(o, "shading")? {
                t.conditions.push(
                    TableConditionFormat::new(TableCondition::BandedRows).shading(Shading::fill(f)),
                );
            }
        }
        s.table = Some(t);
    }
    Ok(s)
}

fn border_of(v: &Value) -> R<Border> {
    match v {
        Value::Bool(true) => Ok(Border::single()),
        Value::String(s) => Ok(Border::new(
            BorderStyle::from_name(s).ok_or_else(|| format!("\"{s}\" is not a border style"))?,
            0.5,
            Color::Auto,
        )),
        Value::Object(o) => {
            strict(o, &["style", "width", "color", "space"], "border setting")?;
            let st = match get_s(o, "style")? {
                Some(s) => BorderStyle::from_name(s)
                    .ok_or_else(|| format!("\"{s}\" is not a border style"))?,
                None => BorderStyle::Single,
            };
            let mut b = Border::new(
                st,
                get_f(o, "width")?.unwrap_or(0.5) as f32,
                get_color(o, "color")?.unwrap_or(Color::Auto),
            );
            if let Some(s) = get_u(o, "space")? {
                b = b.space(s as u32);
            }
            Ok(b)
        }
        _ => Err("a border is true, a style name or an object".into()),
    }
}

/// A paragraph's `border`: one border for all four sides (`true`, a style name, or `{style, width, color,
/// space}`), or an object with sides: `top`, `bottom`, `left`, `right`, `between`. `start` and `end` are
/// the same edges as `left` and `right` (Word mirrors them in a right-to-left paragraph).
fn para_borders(v: &Value) -> R<fetlar::write::docx::ParaBorders> {
    const SIDES: &[&str] = &["top", "bottom", "left", "right", "start", "end", "between"];
    if let Value::Object(o) = v {
        if o.keys().any(|k| SIDES.contains(&k.as_str())) {
            strict(o, SIDES, "paragraph border side")?;
            let mut b = fetlar::write::docx::ParaBorders::default();
            let side = |a: &str, alias: Option<&str>| -> R<Option<Border>> {
                match (o.get(a), alias.and_then(|k| o.get(k))) {
                    (Some(_), Some(_)) => Err(format!(
                        "\"{a}\" and \"{}\" are the same side; use one",
                        alias.unwrap_or(a)
                    )),
                    (Some(x), None) | (None, Some(x)) => Ok(Some(border_of(x)?)),
                    (None, None) => Ok(None),
                }
            };
            b.top = side("top", None)?;
            b.bottom = side("bottom", None)?;
            b.left = side("left", Some("start"))?;
            b.right = side("right", Some("end"))?;
            b.between = side("between", None)?;
            return Ok(b);
        }
    }
    Ok(fetlar::write::docx::ParaBorders::boxed(border_of(v)?))
}

fn run_format(m: &Map<String, Value>, rtl_block: Option<bool>) -> R<RunFormat> {
    let mut f = RunFormat::default();
    if let Some(b) = get_b(m, "bold")? {
        f = f.bold(b);
    }
    if let Some(b) = get_b(m, "italic")? {
        f = f.italic(b);
    }
    if let Some(b) = get_b(m, "bold_cs")? {
        f.bold_cs = Some(b);
    }
    if let Some(b) = get_b(m, "italic_cs")? {
        f.italic_cs = Some(b);
    }
    match m.get("underline") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => {}
        Some(Value::Bool(true)) => f = f.underline(Underline::Single),
        Some(Value::String(s)) => {
            f = f.underline(
                Underline::from_name(s)
                    .ok_or_else(|| format!("\"{s}\" is not an underline style"))?,
            )
        }
        Some(_) => return Err("\"underline\" must be true or a style name".into()),
    }
    if let (Some(c), Some((u, _))) = (get_color(m, "underline_color")?, f.underline) {
        f.underline = Some((u, Some(c)));
    }
    if let Some(b) = get_b(m, "strike")? {
        f = f.strike(b);
    }
    if let Some(b) = get_b(m, "double_strike")? {
        f = f.double_strike(b);
    }
    if let Some(c) = get_color(m, "color")? {
        f = f.color(c);
    }
    if let Some(h) = get_s(m, "highlight")? {
        f = f.highlight(
            Highlight::from_name(h).ok_or_else(|| format!("\"{h}\" is not a highlight color"))?,
        );
    }
    if let Some(s) = get_f(m, "size")? {
        f = f.size(s as f32);
    }
    if let Some(s) = get_f(m, "size_cs")? {
        f.size_cs = Some(s as f32);
    }
    if let Some(n) = get_s(m, "font")? {
        f = f.font(n);
    }
    if let Some(n) = get_s(m, "cs_font")? {
        f.fonts.cs = Some(n.into());
    }
    if let Some(n) = get_s(m, "east_asia_font")? {
        f.fonts.east_asia = Some(n.into());
    }
    if get_b(m, "superscript")?.unwrap_or(false) {
        f = f.vert_align(VertAlign::Superscript);
    }
    if get_b(m, "subscript")?.unwrap_or(false) {
        f = f.vert_align(VertAlign::Subscript);
    }
    if let Some(b) = get_b(m, "small_caps")? {
        f = f.small_caps(b);
    }
    if let Some(b) = get_b(m, "all_caps")? {
        f = f.caps(b);
    }
    if let Some(b) = get_b(m, "hidden")? {
        f = f.hidden(b);
    }
    if let Some(b) = get_b(m, "no_proof")? {
        f = f.no_proof(b);
    }
    if let Some(s) = get_f(m, "spacing")? {
        f = f.spacing_pt(s as f32);
    }
    if let Some(c) = get_color(m, "shading")? {
        f = f.shading(Shading::fill(c));
    }
    if let Some(l) = get_s(m, "lang")? {
        let rtl_lang = ["ar", "he", "fa", "ur", "ps", "sd", "ug", "dv", "yi"]
            .iter()
            .any(|p| {
                l.eq_ignore_ascii_case(p) || l.to_ascii_lowercase().starts_with(&format!("{p}-"))
            });
        f = f.lang(if rtl_lang {
            Lang::new().bidi(l)
        } else {
            Lang::new().val(l)
        });
    }
    if let Some(b) = get_b(m, "rtl")?.or(rtl_block) {
        f = f.rtl(b);
    }
    Ok(f)
}

fn align_of(s: &str) -> R<Align> {
    let a = match s {
        "justify" => Some(Align::Both),
        other => Align::from_name(other),
    };
    a.ok_or_else(|| {
        format!(
            "\"{s}\" is not an alignment (left, center, right, justify, distribute, start, end)"
        )
    })
}

fn para_format(m: &Map<String, Value>, rtl: Option<bool>) -> R<ParaFormat> {
    let mut p = ParaFormat::default();
    if let Some(s) = get_s(m, "style")? {
        p = p.style(s);
    }
    if let Some(a) = get_s(m, "align")? {
        p = p.align(align_of(a)?);
    }
    if let Some(b) = rtl {
        p = p.bidi(b);
    }
    if let Some(l) = points(m, "space_before")? {
        p = p.space_before(l);
    }
    if let Some(l) = points(m, "space_after")? {
        p = p.space_after(l);
    }
    if let Some(x) = get_f(m, "line_spacing")? {
        p = p.line(LineSpacing::Multiple(x as f32));
    }
    if let Some(l) = points(m, "line_exact")? {
        p = p.line(LineSpacing::Exactly(l));
    }
    if let Some(l) = points(m, "line_at_least")? {
        p = p.line(LineSpacing::AtLeast(l));
    }
    if let Some(l) = inches(m, "indent_left")? {
        p = p.indent_start(l);
    }
    if let Some(l) = inches(m, "indent_right")? {
        p = p.indent_end(l);
    }
    if let Some(l) = inches(m, "indent_first")? {
        p = p.first_line(l);
    }
    if let Some(l) = inches(m, "indent_hanging")? {
        p = p.hanging(l);
    }
    if let Some(b) = get_b(m, "keep_with_next")? {
        p = p.keep_next(b);
    }
    if let Some(b) = get_b(m, "keep_together")? {
        p = p.keep_lines(b);
    }
    if let Some(b) = get_b(m, "page_break_before")? {
        p = p.page_break_before(b);
    }
    if let Some(b) = get_b(m, "widow_control")? {
        p = p.widow_control(b);
    }
    if let Some(b) = get_b(m, "contextual_spacing")? {
        p = p.contextual_spacing(b);
    }
    if let Some(b) = get_b(m, "suppress_line_numbers")? {
        p = p.suppress_line_numbers(b);
    }
    if let Some(n) = get_u(m, "outline_level")? {
        p = p.outline_level(n.min(255) as u8);
    }
    if let Some(c) = get_color(m, "shading")? {
        p = p.shading(Shading::fill(c));
    }
    if let Some(b) = m.get("border") {
        if !matches!(b, Value::Null | Value::Bool(false)) {
            p = p.borders(para_borders(b)?);
        }
    }
    if let Some(t) = m.get("tabs") {
        let arr = t.as_array().ok_or("\"tabs\" must be a list")?;
        for tab in arr {
            let o = obj(tab, "a tab stop")?;
            strict(o, &["pos", "kind", "leader"], "tab setting")?;
            let pos = inches(o, "pos")?.ok_or("a tab stop needs \"pos\" (inches)")?;
            let kind = match get_s(o, "kind")? {
                Some(k) => {
                    TabKind::from_name(k).ok_or_else(|| format!("\"{k}\" is not a tab kind"))?
                }
                None => TabKind::Left,
            };
            let mut ts = TabStop::new(pos, kind);
            if let Some(l) = get_s(o, "leader")? {
                ts = ts.leader(
                    TabLeader::from_name(l)
                        .ok_or_else(|| format!("\"{l}\" is not a tab leader"))?,
                );
            }
            p = p.tab(ts);
        }
    }
    Ok(p)
}

// ------------------------------------------------------------------------------------------ second pass

struct Ctx {
    w: DocxWriter<Box<dyn Write>>,
    head: Head,
    fail: Option<Failure>,
    broken: bool,
    out: String,
    st: BlockState,
    block: usize,
    section: usize,
    /// The watermark the previous section had (its `watermark` or the document's).
    prev_wm: Option<Value>,
    /// An earlier section set a default header, which a later section without its own inherits.
    had_default_header: bool,
}

impl Ctx {
    fn record(&mut self, e: &fetlar::Error) -> String {
        match e {
            fetlar::Error::Io { .. } => {
                self.broken = is_broken_pipe(e);
                self.fail = Some((74, format!("{}: {e}", self.out)));
                e.to_string()
            }
            _ => {
                let m = format!("block {}: {e}", self.block + 1);
                self.fail = Some((65, m.clone()));
                m
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stream(
    data: &[u8],
    name: &str,
    out_name: &str,
    opts: DocxOptions,
    head: Head,
    sink: Box<dyn Write>,
    discard: &AtomicBool,
    base: PathBuf,
) -> (Result<(), Failure>, bool) {
    let w = match DocxWriter::new(sink, opts) {
        Ok(w) => w,
        Err(e) => return (Err((2, e.to_string())), false),
    };
    let mut ctx = Ctx {
        w,
        head,
        fail: None,
        broken: false,
        out: out_name.to_string(),
        st: BlockState {
            base,
            ..BlockState::default()
        },
        block: 0,
        section: 0,
        prev_wm: None,
        had_default_header: false,
    };
    ctx.st.named = ctx.head.lists.clone();
    ctx.st.rtl_doc = ctx.head.rtl;
    ctx.st.headings = std::mem::take(&mut ctx.head.headings);
    let styles = std::mem::take(&mut ctx.head.styles);
    for s in styles {
        if let Err(e) = ctx.w.add_style(s) {
            discard.store(true, Ordering::Relaxed);
            ctx.w.abandon();
            return (Err((65, e.to_string())), false);
        }
    }
    if let Some(def) = ctx.head.heading_numbers.take() {
        if let Err(e) = ctx.w.number_headings(def) {
            discard.store(true, Ordering::Relaxed);
            ctx.w.abandon();
            return (Err((65, e.to_string())), false);
        }
        ctx.st.number_headings = true;
    }
    if let Err(m) = begin_section(&mut ctx, 0) {
        discard.store(true, Ordering::Relaxed);
        ctx.w.abandon();
        return (Err(ctx.fail.take().unwrap_or_else(|| failure(m))), false);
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
        f.write_str("an object with \"blocks\" or \"sections\"")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match &*key {
                "blocks" => map.next_value_seed(Blocks(&mut *self.0))?,
                "sections" => map.next_value_seed(Sections(&mut *self.0))?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }
}

struct Sections<'c>(&'c mut Ctx);

impl<'de> DeserializeSeed<'de> for Sections<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Sections<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("\"sections\" as a list")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let ctx = self.0;
        let mut i = 0usize;
        while seq
            .next_element_seed(SectionBody {
                ctx: &mut *ctx,
                index: i,
            })?
            .is_some()
        {
            i += 1;
        }
        Ok(())
    }
}

struct SectionBody<'c> {
    ctx: &'c mut Ctx,
    index: usize,
}

impl<'de> DeserializeSeed<'de> for SectionBody<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for SectionBody<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a section as an object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let SectionBody { ctx, index } = self;
        if index > 0 {
            if let Err(e) = ctx.w.end_section() {
                let m = ctx.record(&e);
                return Err(A::Error::custom(m));
            }
            if let Err(m) = begin_section(ctx, index) {
                return Err(A::Error::custom(m));
            }
        }
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if key == "blocks" {
                map.next_value_seed(Blocks(&mut *ctx))?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

struct Blocks<'c>(&'c mut Ctx);

impl<'de> DeserializeSeed<'de> for Blocks<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Blocks<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("\"blocks\" as a list")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let ctx = self.0;
        while let Some(v) = seq.next_element::<Value>()? {
            if let Err(m) = block(ctx, &v) {
                if ctx.fail.is_none() {
                    let n = ctx.block + 1;
                    ctx.fail = Some(match m.strip_prefix(UNS) {
                        Some(rest) => failure(format!("{UNS}block {n}: {rest}")),
                        None => failure(format!("block {n}: {m}")),
                    });
                }
                return Err(A::Error::custom(m));
            }
            ctx.block += 1;
        }
        Ok(())
    }
}

// ----------------------------------------------------------------------------------- sections, headers

fn begin_section(ctx: &mut Ctx, index: usize) -> R<()> {
    ctx.section = index;
    let keys = match ctx.head.sections.get(index) {
        Some(s) => s.keys.clone(),
        None => {
            ctx.fail = Some((65, "the input changed while it was read".into()));
            return Err("the input changed while it was read".into());
        }
    };
    let mut known = vec![
        "page",
        "orientation",
        "margins",
        "columns",
        "start",
        "rtl",
        "rtl_gutter",
        "page_number_format",
        "page_number_start",
        "line_numbers",
        "vertical_align",
        "title_page",
        "headers",
        "footers",
        "blocks",
        "page_borders",
        "watermark",
    ];
    known.sort_unstable();
    strict(&keys, &known, "section setting").inspect_err(|m| {
        ctx.fail = Some(failure(m.clone()));
    })?;
    let r = (|| -> R<SectionProps> {
        let mut s = SectionProps::default();
        s.rtl = get_b(&keys, "rtl")?.unwrap_or(ctx.head.rtl);
        match keys.get("page") {
            None | Some(Value::Null) => {}
            Some(Value::String(p)) => {
                s = s.paper(PaperSize::from_name(p).ok_or_else(|| {
                    format!("\"{p}\" is not a page size (A3, A4, A5, B5, Letter, Legal, Executive, Tabloid)")
                })?)
            }
            Some(Value::Object(o)) => {
                strict(o, &["width", "height"], "page setting")?;
                let w = inches(o, "width")?.ok_or("\"page\" needs width and height (inches)")?;
                let h = inches(o, "height")?.ok_or("\"page\" needs width and height (inches)")?;
                s.paper = None;
                s.page_size = Some((w, h));
            }
            Some(_) => return Err("\"page\" is a size name or {width, height}".into()),
        }
        match get_s(&keys, "orientation")? {
            None | Some("portrait") => {}
            Some("landscape") => s.landscape = true,
            Some(o) => return fail_str(o, "orientation", "portrait or landscape"),
        }
        if let Some(m) = keys.get("margins") {
            let o = obj(m, "\"margins\"")?;
            strict(
                o,
                &[
                    "top", "bottom", "left", "right", "header", "footer", "gutter",
                ],
                "margin",
            )?;
            let mut pm = PageMargins::default();
            if let Some(l) = inches(o, "top")? {
                pm.top = l;
            }
            if let Some(l) = inches(o, "bottom")? {
                pm.bottom = l;
            }
            if let Some(l) = inches(o, "left")? {
                pm.left = l;
            }
            if let Some(l) = inches(o, "right")? {
                pm.right = l;
            }
            if let Some(l) = inches(o, "header")? {
                pm.header = l;
            }
            if let Some(l) = inches(o, "footer")? {
                pm.footer = l;
            }
            if let Some(l) = inches(o, "gutter")? {
                pm.gutter = l;
            }
            s.margins = pm;
        }
        match keys.get("columns") {
            None | Some(Value::Null) => {}
            Some(Value::Number(n)) => {
                let c = n
                    .as_u64()
                    .filter(|c| (1..=45).contains(c))
                    .ok_or("\"columns\" is 1 to 45")?;
                s.columns = Some(Columns::equal(c as u16));
            }
            Some(Value::Object(o)) => {
                strict(o, &["count", "space", "separator"], "columns setting")?;
                let c = get_u(o, "count")?
                    .filter(|c| (1..=45).contains(c))
                    .ok_or("\"columns\" needs a count of 1 to 45")?;
                let mut cols = Columns::equal(c as u16);
                if let Some(l) = inches(o, "space")? {
                    cols = cols.space(l);
                }
                if get_b(o, "separator")?.unwrap_or(false) {
                    cols = cols.separator();
                }
                s.columns = Some(cols);
            }
            Some(_) => return Err("\"columns\" is a number or an object".into()),
        }
        match get_s(&keys, "start")? {
            None | Some("next_page") => {}
            Some("continuous") => s.start = SectionStart::Continuous,
            Some("next_column") => s.start = SectionStart::NextColumn,
            Some("even") | Some("even_page") => s.start = SectionStart::EvenPage,
            Some("odd") | Some("odd_page") => s.start = SectionStart::OddPage,
            Some(o) => {
                return fail_str(
                    o,
                    "section start",
                    "next_page, continuous, next_column, even, odd",
                )
            }
        }
        s.rtl_gutter = get_b(&keys, "rtl_gutter")?.unwrap_or(false);
        if let Some(f) = get_s(&keys, "page_number_format")? {
            s.page_number_format = Some(num_format(f)?);
        }
        if let Some(n) = get_u(&keys, "page_number_start")? {
            s.page_number_start = Some(n as u32);
        }
        match keys.get("line_numbers") {
            None | Some(Value::Null) | Some(Value::Bool(false)) => {}
            Some(Value::Bool(true)) => s.line_numbers = Some(LineNumbers::default()),
            Some(Value::Object(o)) => {
                strict(o, &["count_by", "start", "restart"], "line_numbers setting")?;
                let mut l = LineNumbers::default();
                if let Some(n) = get_u(o, "count_by")? {
                    l.count_by = n.clamp(1, 100) as u16;
                }
                if let Some(n) = get_u(o, "start")? {
                    l.start = n as u32;
                }
                match get_s(o, "restart")? {
                    None | Some("page") => {}
                    Some("section") => {
                        l.restart = fetlar::write::docx::LineNumberRestart::EachSection
                    }
                    Some("continuous") => {
                        l.restart = fetlar::write::docx::LineNumberRestart::Continuous
                    }
                    Some(o) => return fail_str(o, "restart", "page, section, continuous"),
                }
                s.line_numbers = Some(l);
            }
            Some(_) => return Err("\"line_numbers\" is true or an object".into()),
        }
        if let Some(v) = get_s(&keys, "vertical_align")? {
            s.v_align = Some(
                VAlign::from_name(v)
                    .ok_or_else(|| format!("\"{v}\" is not top, center, bottom or both"))?,
            );
        }
        if let Some(b) = keys.get("page_borders") {
            let b = border_of(b)?;
            s.page_borders = Some(fetlar::write::docx::PageBorders::boxed(b));
        }
        s.title_page = get_b(&keys, "title_page")?.unwrap_or(false);
        Ok(s)
    })();
    let mut props = r.inspect_err(|m| {
        ctx.fail = Some(failure(m.clone()));
    })?;
    // Headers and footers: the section's own, or (first section) the top-level ones.
    let hv = keys.get("headers").cloned().or_else(|| {
        if index == 0 {
            ctx.head.headers.clone()
        } else {
            None
        }
    });
    let fv = keys.get("footers").cloned().or_else(|| {
        if index == 0 {
            ctx.head.footers.clone()
        } else {
            None
        }
    });
    let wm: Option<Value> = match keys.get("watermark") {
        Some(Value::Null | Value::Bool(false)) => None,
        Some(v) => {
            watermark_of(v).inspect_err(|m| {
                ctx.fail = Some(failure(m.clone()));
            })?;
            Some(v.clone())
        }
        None => ctx.head.watermark.clone(),
    };
    let wm_changed = wm != ctx.prev_wm;
    ctx.prev_wm = wm.clone();
    // A section that does not say otherwise inherits the default header (and its watermark) when the
    // watermark is the same; a changed watermark needs a header of its own.
    let inherits = ctx.had_default_header && !wm_changed;
    let hv = match (&wm, hv) {
        (Some(w), h) if h.is_some() || wm_changed => Some(headers_with_watermark(
            h,
            Some(w),
            props.title_page,
            inherits,
        )),
        (None, None) if wm_changed => {
            Some(headers_with_watermark(None, None, props.title_page, false))
        }
        (_, h) => h,
    };
    for (v, is_header) in [(hv, true), (fv, false)] {
        let Some(v) = v else { continue };
        let refs = match header_footer(ctx, &v, is_header) {
            Ok(r) => r,
            Err(m) => {
                if ctx.fail.is_none() {
                    ctx.fail = Some(failure(m.clone()));
                }
                return Err(m);
            }
        };
        if refs.first.is_some() {
            props.title_page = true;
        }
        if is_header {
            ctx.had_default_header |= refs.default.is_some();
            props.headers = refs;
        } else {
            props.footers = refs;
        }
    }
    if let Err(e) = ctx.w.set_section(props) {
        return Err(ctx.record(&e));
    }
    Ok(())
}

fn header_footer(ctx: &mut Ctx, v: &Value, is_header: bool) -> R<HeaderFooterRefs> {
    let what = if is_header { "headers" } else { "footers" };
    let m = obj(v, what)?;
    strict(m, &["default", "first", "even"], what)?;
    let mut refs = HeaderFooterRefs::default();
    for (k, content) in m {
        if k == "about" {
            continue;
        }
        let mut inner: Option<BErr> = None;
        let mut st = std::mem::take(&mut ctx.st);
        let mut build = |w: &mut DocxWriter<Box<dyn Write>>| match hf_content(w, &mut st, content) {
            Ok(()) => Ok(()),
            Err(e) => {
                let m = e.to_string();
                inner = Some(e);
                Err(fetlar::Error::Invalid(m))
            }
        };
        let r = if is_header {
            ctx.w.define_header(&mut build)
        } else {
            ctx.w.define_footer(&mut build)
        };
        ctx.st = st;
        let id = match (r, inner) {
            (Ok(id), _) => id,
            (Err(_), Some(BErr(m))) => return Err(m),
            (Err(e), None) => return Err(ctx.record(&e)),
        };
        match k.as_str() {
            "default" => refs.default = Some(id),
            "first" => refs.first = Some(id),
            _ => refs.even = Some(id),
        }
    }
    Ok(refs)
}

/// What a header or footer holds: text, runs, one paragraph object, or blocks.
fn hf_content(
    w: &mut DocxWriter<Box<dyn Write>>,
    st: &mut BlockState,
    v: &Value,
) -> Result<(), BErr> {
    match v {
        Value::String(s) => write_block(w, st, &paragraph_from_runs(&[Value::String(s.clone())])),
        Value::Array(a) if !a.is_empty() && a.iter().all(|x| x.get("type").is_some()) => {
            a.iter().try_for_each(|b| write_block(w, st, b))
        }
        Value::Array(a) => write_block(w, st, &paragraph_from_runs(a)),
        Value::Object(o) if o.contains_key("blocks") => {
            strict(o, &["blocks"], "header or footer setting").map_err(BErr)?;
            let blocks = o
                .get("blocks")
                .and_then(Value::as_array)
                .ok_or("\"blocks\" must be a list")?;
            blocks.iter().try_for_each(|b| write_block(w, st, b))
        }
        Value::Object(_) => {
            let mut o = v.clone();
            if let Some(m) = o.as_object_mut() {
                m.entry("type").or_insert(Value::String("paragraph".into()));
            }
            write_block(w, st, &o)
        }
        _ => Err("a header or footer is text, a list of runs, a paragraph or blocks".into()),
    }
}

fn paragraph_from_runs(runs: &[Value]) -> Value {
    let mut m = Map::new();
    m.insert("type".into(), Value::String("paragraph".into()));
    m.insert("runs".into(), Value::Array(runs.to_vec()));
    Value::Object(m)
}

// ------------------------------------------------------------------------------------------- blocks

/// What blocks share while they are written: where pictures are looked for, the lists made so far.
#[derive(Default)]
struct BlockState {
    base: PathBuf,
    list_ids: HashMap<String, ListId>,
    instances: HashMap<(String, i64), ListInstance>,
    images: HashMap<String, Image>,
    named: Vec<(String, ListDef)>,
    /// The next block is a top-level block of the body (headings there get table of contents bookmarks).
    top: bool,
    headings: Vec<HeadingInfo>,
    heading_seq: usize,
    /// Width in twips of the table cell being filled, when known (for `"widths": "auto"` of a nested table).
    cell_width: Option<i32>,
    /// `heading_numbers` is on: headings outside the body (in cells, headers, text boxes) leave the numbering.
    number_headings: bool,
    /// Top-level `rtl`: tables are right to left unless they say otherwise.
    rtl_doc: bool,
}

/// The writer's error as text; library errors keep their message.
struct BErr(String);
impl std::fmt::Display for BErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl From<String> for BErr {
    fn from(s: String) -> Self {
        BErr(s)
    }
}
impl From<&str> for BErr {
    fn from(s: &str) -> Self {
        BErr(s.to_string())
    }
}
impl From<fetlar::Error> for BErr {
    fn from(e: fetlar::Error) -> Self {
        match e {
            fetlar::Error::Io { .. } => BErr(format!("{UNS}\u{1}{e}")),
            other => BErr(other.to_string()),
        }
    }
}

fn block(ctx: &mut Ctx, v: &Value) -> R<()> {
    ctx.st.top = true;
    let r = write_block(&mut ctx.w, &mut ctx.st, v);
    ctx.st.top = false;
    match r {
        Ok(()) => Ok(()),
        Err(BErr(m)) => {
            if let Some(rest) = m.strip_prefix(&format!("{UNS}\u{1}")) {
                // An I/O error from the output.
                ctx.fail = Some((74, format!("{}: {rest}", ctx.out)));
                ctx.broken = rest.contains("Broken pipe");
                return Err(rest.to_string());
            }
            Err(m)
        }
    }
}

fn runs_of<'a>(
    w: &mut DocxWriter<Box<dyn Write>>,
    m: &'a Map<String, Value>,
) -> Result<Vec<Inline<'a>>, BErr> {
    let mut out = Vec::new();
    if let Some(r) = m.get("runs") {
        if m.contains_key("text") {
            return Err("use either \"text\" or \"runs\", not both".into());
        }
        let arr = r.as_array().ok_or("\"runs\" must be a list")?;
        for run in arr {
            run_inlines(w, run, None, &mut out)?;
        }
    } else if let Some(t) = m.get("text") {
        let t = t.as_str().ok_or("\"text\" must be text")?;
        out.push(Inline::Text(t, run_format(m, None).map_err(BErr)?));
    }
    Ok(out)
}

/// Keys of a run that would be ignored (a field next to text, a field setting without a field) are refused,
/// so nothing a caller wrote is dropped silently.
fn check_run_keys(m: &Map<String, Value>) -> Result<(), BErr> {
    let given = |k: &str| matches!(m.get(k), Some(v) if !v.is_null());
    if given("field") {
        for k in ["symbol", "tab", "break"] {
            if given(k) && m.get(k) != Some(&Value::Bool(false)) {
                return Err(BErr(format!(
                    "{}. A field run shows its \"result\"; put \"{k}\" in its own run",
                    uns("run setting", k)
                )));
            }
        }
        // `text` next to a field is the text it shows until Word updates it, the same as `result`.
        if given("text") && given("result") && m.get("text") != m.get("result") {
            return Err(BErr(format!(
                "{}. A field run shows its \"result\"; \"text\" is the same thing, so give only one",
                uns("run setting", "text")
            )));
        }
    } else {
        for k in ["result", "name", "format", "instruction"] {
            if given(k) {
                return Err(BErr(only_with("run setting", k, "a \"field\"")));
            }
        }
    }
    for (k, needs) in [
        ("symbol_font", "symbol"),
        ("tooltip", "link"),
        ("comment_author", "comment"),
        ("comment_initials", "comment"),
    ] {
        if given(k) && !given(needs) {
            return Err(BErr(only_with("run setting", k, &format!("\"{needs}\""))));
        }
    }
    Ok(())
}

fn run_inlines<'a>(
    w: &mut DocxWriter<Box<dyn Write>>,
    v: &'a Value,
    rtl_default: Option<bool>,
    out: &mut Vec<Inline<'a>>,
) -> Result<(), BErr> {
    if let Value::String(s) = v {
        out.push(Inline::Text(s, RunFormat::default()));
        return Ok(());
    }
    let m = v.as_object().ok_or("a run is text or an object")?;
    let mut known = vec![
        "text",
        "rtl",
        "style",
        "link",
        "tooltip",
        "footnote",
        "endnote",
        "bookmark",
        "field",
        "result",
        "format",
        "name",
        "instruction",
        "tab",
        "break",
        "comment",
        "comment_author",
        "comment_initials",
        "symbol",
        "symbol_font",
        "watermark",
    ];
    known.extend_from_slice(RUN_KEYS);
    strict(m, &known, "run setting").map_err(BErr)?;
    check_run_keys(m)?;
    let mut f = run_format(m, rtl_default).map_err(BErr)?;
    if let Some(s) = get_s(m, "style").map_err(BErr)? {
        f = f.style(s);
    }
    if let Some(name) = get_s(m, "bookmark").map_err(BErr)? {
        out.push(Inline::BookmarkStart(name));
    }
    let comment = match get_s(m, "comment").map_err(BErr)? {
        Some(text) => {
            let author = get_s(m, "comment_author")
                .map_err(BErr)?
                .unwrap_or("Author");
            let initials = get_s(m, "comment_initials").map_err(BErr)?.unwrap_or("A");
            let id = w.comment(author, initials, None, |w| {
                w.text_paragraph(&ParaFormat::default(), text, &RunFormat::default())
            })?;
            out.push(Inline::CommentStart(id));
            Some(id)
        }
        None => None,
    };
    let link = get_s(m, "link").map_err(BErr)?;
    if let Some(l) = link {
        let tip = get_s(m, "tooltip").map_err(BErr)?;
        let mut lk = match l.strip_prefix('#') {
            Some(anchor) => Link::anchor(anchor),
            None => Link::external(l),
        };
        if let Some(t) = tip {
            lk = lk.tooltip(t);
        }
        out.push(Inline::LinkStart(lk));
    }
    if let Some(field) = get_s(m, "field").map_err(BErr)? {
        let result = match get_s(m, "result").map_err(BErr)? {
            Some(r) => r,
            None => get_s(m, "text").map_err(BErr)?.unwrap_or(""),
        };
        let name = get_s(m, "name").map_err(BErr)?.unwrap_or("");
        let fmt = get_s(m, "format").map_err(BErr)?;
        let fl = match field.to_ascii_uppercase().as_str() {
            "PAGE" => Field::page(),
            "NUMPAGES" => Field::num_pages(),
            "SECTIONPAGES" => Field::section_pages(),
            "DATE" => Field::date(fmt.unwrap_or("dd/MM/yyyy"), result),
            "TIME" => Field::time(fmt.unwrap_or("HH:mm"), result),
            "SEQ" => Field::seq(
                if name.is_empty() { "Figure" } else { name },
                if result.is_empty() { "1" } else { result },
            ),
            "REF" => Field::reference(name, result),
            "PAGEREF" => Field::page_ref(name, result),
            _ => Field::new(
                get_s(m, "instruction").map_err(BErr)?.unwrap_or(field),
                result,
            ),
        };
        let mut fl = fl;
        if (field.eq_ignore_ascii_case("PAGE") || field.eq_ignore_ascii_case("NUMPAGES"))
            && !result.is_empty()
        {
            fl.result = result.into();
        }
        out.push(Inline::Field(fl, f.clone()));
    } else {
        // Text first, then a symbol, a tab and a break (each of them when given), so no key is dropped.
        if let Some(t) = get_s(m, "text").map_err(BErr)? {
            out.push(Inline::Text(t, f.clone()));
        }
        if let Some(sym) = get_u(m, "symbol").map_err(BErr)? {
            let font = get_s(m, "symbol_font").map_err(BErr)?.unwrap_or("Symbol");
            out.push(Inline::Symbol {
                font,
                code: u16::try_from(sym)
                    .map_err(|_| "a symbol code is 0 to 65535 (0xFFFF)".to_string())?,
                format: f.clone(),
            });
        }
        if get_b(m, "tab").map_err(BErr)?.unwrap_or(false) {
            out.push(Inline::Tab(f.clone()));
        }
        if let Some(b) = get_s(m, "break").map_err(BErr)? {
            out.push(Inline::Break(match b {
                "line" => BreakKind::Line,
                "page" => BreakKind::Page,
                "column" => BreakKind::Column,
                o => return Err(format!("\"{o}\" is not a break (line, page, column)").into()),
            }));
        }
    }
    if link.is_some() {
        out.push(Inline::LinkEnd);
    }
    match m.get("watermark") {
        None | Some(Value::Null) => {}
        Some(v) => out.push(Inline::Watermark(Box::new(watermark_of(v).map_err(BErr)?))),
    }
    for (key, foot) in [("footnote", true), ("endnote", false)] {
        if let Some(text) = get_s(m, key).map_err(BErr)? {
            let id: NoteId = if foot {
                w.footnote_text(text)?
            } else {
                w.endnote_text(text)?
            };
            out.push(Inline::Note(id, RunFormat::default()));
        }
    }
    if let Some(id) = comment {
        out.push(Inline::CommentEnd(id));
    }
    if let Some(name) = get_s(m, "bookmark").map_err(BErr)? {
        out.push(Inline::BookmarkEnd(name));
    }
    Ok(())
}

const BLOCK_KEYS: &[&str] = &["type", "text", "runs", "bookmark", "read_as"];

fn write_block(
    w: &mut DocxWriter<Box<dyn Write>>,
    st: &mut BlockState,
    v: &Value,
) -> Result<(), BErr> {
    let m = v.as_object().ok_or("a block must be an object")?;
    let t = get_s(m, "type")
        .map_err(BErr)?
        .ok_or("a block needs a \"type\"")?;
    // Only top-level blocks of the body count as headings of the table of contents (blocks in headers and
    // table cells do not).
    let top = std::mem::take(&mut st.top);
    if top {
        super::Stats::add(&super::STATS.blocks, 1);
    }
    match t {
        "paragraph" | "heading" | "list_item" => {
            let mut known: Vec<&str> = BLOCK_KEYS.to_vec();
            known.extend_from_slice(PARA_KEYS);
            known.extend_from_slice(RUN_KEYS);
            match t {
                "heading" => known.extend_from_slice(&["level", "numbered"]),
                "list_item" => known.extend_from_slice(&["level", "ordered", "num_format", "list"]),
                _ => {}
            }
            // `start` (the number an ordered list begins at) only means something on an ordered list item.
            if t == "list_item" && get_b(m, "ordered").map_err(BErr)?.unwrap_or(false) {
                known.push("start");
            }
            strict(m, &known, &format!("{t} setting")).map_err(BErr)?;
            let rtl = get_b(m, "rtl").map_err(BErr)?;
            let mut pf = para_format(m, rtl).map_err(BErr)?;
            if t == "paragraph"
                && st.number_headings
                && !top
                && pf.style.as_deref().is_some_and(|s| {
                    s.strip_prefix("Heading")
                        .is_some_and(|n| n.parse::<u8>().is_ok())
                })
            {
                pf = pf.no_numbering();
            }
            if t == "heading" {
                let level = get_u(m, "level")
                    .map_err(BErr)?
                    .ok_or("a heading needs a \"level\"")?;
                if !(1..=9).contains(&level) {
                    return Err("a heading's level is 1 to 9".into());
                }
                if pf.style.is_none() {
                    pf = pf.style(&format!("Heading{level}"));
                }
                let numbered = get_b(m, "numbered").map_err(BErr)?;
                if numbered == Some(true) && !st.number_headings {
                    return Err(BErr(only_with(
                        "heading setting",
                        "numbered",
                        "the top-level \"heading_numbers\"",
                    )));
                }
                // A heading outside the body (header, cell, text box) or one that says so stays unnumbered.
                if st.number_headings && (!top || numbered == Some(false)) {
                    pf = pf.no_numbering();
                }
            }
            if t == "list_item" {
                let ordered = get_b(m, "ordered").map_err(BErr)?.unwrap_or(false);
                let level = get_u(m, "level").map_err(BErr)?.unwrap_or(0);
                if level > 8 {
                    return Err("a list level is 0 to 8".into());
                }
                let fmt = get_s(m, "num_format").map_err(BErr)?;
                let list = match m.get("list") {
                    None | Some(Value::Null) => 0,
                    Some(Value::Number(n)) => {
                        n.as_i64().ok_or("\"list\" must be a whole number")?
                    }
                    Some(_) => return Err("\"list\" must be a whole number".into()),
                };
                let def_key = format!("{}:{}", if ordered { "n" } else { "b" }, fmt.unwrap_or(""));
                let id = match st.list_ids.get(&def_key) {
                    Some(id) => *id,
                    None => {
                        let def = if !ordered {
                            ListDef::bullets()
                        } else if let Some(f) = fmt {
                            match st.named.iter().find(|(n, _)| n == f) {
                                Some((_, d)) => d.clone(),
                                None => ListDef::numbered_in(num_format(f).map_err(BErr)?),
                            }
                        } else {
                            ListDef::numbered()
                        };
                        let id = w.add_list(def)?;
                        st.list_ids.insert(def_key.clone(), id);
                        id
                    }
                };
                let num = match st.instances.get(&(def_key.clone(), list)) {
                    Some(n) => *n,
                    None => {
                        // `start`: the number the list's first item has (a Markdown list that begins at 3).
                        let n = match get_u(m, "start").map_err(BErr)? {
                            Some(s) if ordered => {
                                let s = u32::try_from(s).map_err(|_| "\"start\" is too large")?;
                                w.restart_list(id, &[(level as u8, s)])?
                            }
                            _ => w.list_instance(id)?,
                        };
                        st.instances.insert((def_key, list), n);
                        n
                    }
                };
                pf = pf.numbering(num, level as u8);
                if pf.style.is_none() {
                    pf = pf.style("ListParagraph");
                }
            }
            let mut parts = runs_of(w, m)?;
            if let Some(b) = get_s(m, "bookmark").map_err(BErr)? {
                parts.insert(0, Inline::BookmarkStart(b));
                parts.push(Inline::BookmarkEnd(b));
            }
            let toc_bookmark = if top && !st.headings.is_empty() && heading_level(m).is_some() {
                let i = st.heading_seq;
                st.heading_seq += 1;
                st.headings.get(i).map(|h| h.bookmark.clone())
            } else {
                None
            };
            if let Some(b) = &toc_bookmark {
                parts.insert(0, Inline::BookmarkStart(b));
                parts.push(Inline::BookmarkEnd(b));
            }
            w.paragraph(&pf, &parts)?;
        }
        "page_break" => {
            strict(m, &["type"], "page_break setting").map_err(BErr)?;
            w.page_break()?;
        }
        "toc" => {
            strict(
                m,
                &[
                    "type",
                    "levels",
                    "hyperlinks",
                    "dirty",
                    "outline",
                    "read_as",
                ],
                "toc setting",
            )
            .map_err(BErr)?;
            let mut o = TocOptions::default();
            o.levels = toc_levels(m).map_err(BErr)?;
            if let Some(h) = get_b(m, "hyperlinks").map_err(BErr)? {
                o.hyperlinks = h;
            }
            if let Some(h) = get_b(m, "outline").map_err(BErr)? {
                o.use_outline_levels = h;
            }
            // Word builds the table itself when it opens the file, so the page numbers are right; the
            // entries written here (headings and a best guess of their pages) are what other readers show.
            o.dirty = get_b(m, "dirty").map_err(BErr)?.unwrap_or(true);
            let pages: Vec<String> = st.headings.iter().map(|h| h.page.to_string()).collect();
            let entries: Vec<TocEntry<'_>> = st
                .headings
                .iter()
                .zip(&pages)
                .filter(|(h, _)| (o.levels.0..=o.levels.1).contains(&h.level) && !h.text.is_empty())
                .map(|(h, p)| TocEntry {
                    level: h.level,
                    text: &h.text,
                    page: p,
                    bookmark: Some(&h.bookmark),
                })
                .collect();
            w.toc(&o, &entries)?;
        }
        "image" => {
            let mut known: Vec<&str> = vec![
                "type",
                "src",
                "fallback",
                "width_in",
                "height_in",
                "alt",
                "decorative",
                "name",
                "bookmark",
            ];
            known.extend_from_slice(PARA_KEYS);
            strict(m, &known, "image setting").map_err(BErr)?;
            super::Stats::add(&super::STATS.images, 1);
            let src = get_s(m, "src")
                .map_err(BErr)?
                .ok_or("an image needs a \"src\" path")?;
            let img = match st.images.get(src) {
                Some(i) => i.clone(),
                None => {
                    let bytes = picture_bytes(src, &st.base, "src")?;
                    let read_fallback = |name: &str| -> Result<Vec<u8>, BErr> {
                        picture_bytes(name, &st.base, "fallback")
                    };
                    let i = match get_s(m, "fallback").map_err(BErr)? {
                        Some(f) => Image::svg(bytes, read_fallback(f)?)?,
                        None => Image::from_bytes(bytes)?,
                    };
                    st.images.insert(src.to_string(), i.clone());
                    i
                }
            };
            let mut p = InlinePicture::new(img);
            if let Some(l) = inches(m, "width_in").map_err(BErr)? {
                p = p.width(l);
            }
            if let Some(l) = inches(m, "height_in").map_err(BErr)? {
                p = p.height(l);
            }
            if let Some(a) = get_s(m, "alt").map_err(BErr)? {
                p = p.alt(a);
            }
            if let Some(a) = get_s(m, "name").map_err(BErr)? {
                p = p.name(a);
            }
            if get_b(m, "decorative").map_err(BErr)?.unwrap_or(false) {
                p = p.decorative();
            }
            let pf = para_format(m, get_b(m, "rtl").map_err(BErr)?).map_err(BErr)?;
            let mut parts = vec![Inline::Picture(&p, RunFormat::default())];
            if let Some(b) = get_s(m, "bookmark").map_err(BErr)? {
                parts.insert(0, Inline::BookmarkStart(b));
                parts.push(Inline::BookmarkEnd(b));
            }
            w.paragraph(&pf, &parts)?;
        }
        "table" => {
            super::Stats::add(&super::STATS.tables, 1);
            table(w, st, m)?
        }
        "text_box" => text_box(w, st, m)?,
        other => return Err(BErr(uns("block type", other))),
    }
    Ok(())
}

/// The bytes of a picture `src`: a base64 `data:` URI or a file next to the input. URLs are never fetched.
fn picture_bytes(src: &str, base: &Path, key: &str) -> Result<Vec<u8>, BErr> {
    let trimmed = src.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("data:") {
        let (head, data) = trimmed.split_once(',').ok_or_else(|| {
            BErr(format!(
                "{key}: a data: picture looks like data:image/png;base64,AAAA..."
            ))
        })?;
        if !head.to_ascii_lowercase().ends_with(";base64") {
            return Err(BErr(format!(
                "{key}: only base64 data: pictures are accepted (data:image/png;base64,...)"
            )));
        }
        return crate::mcp_write::base64(data)
            .ok_or_else(|| BErr(format!("{key}: the data: picture is not valid base64")));
    }
    if lower.contains("://") || lower.starts_with("file:") {
        return Err(BErr(format!(
            "{UNS}docx image \"{key}\" {} is a link: pictures are not fetched from URLs (safe mode). Download the file and give its path, or embed it as a data URI (data:image/png;base64,...)",
            clip_src(src)
        )));
    }
    let p = Path::new(src);
    let path = if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    };
    std::fs::read(&path).map_err(|e| BErr(format!("{}: {e}", path.display())))
}

fn clip_src(s: &str) -> String {
    let t: String = s.chars().take(60).collect();
    if t.len() < s.len() {
        format!("\"{t}...\"")
    } else {
        format!("\"{t}\"")
    }
}

/// A framed text box holding blocks (`text` or `runs` for a single paragraph).
fn text_box(
    w: &mut DocxWriter<Box<dyn Write>>,
    st: &mut BlockState,
    m: &Map<String, Value>,
) -> Result<(), BErr> {
    strict(
        m,
        &[
            "type",
            "blocks",
            "text",
            "runs",
            "width_in",
            "height_in",
            "border",
            "shading",
            "align",
            "float",
            "name",
            "padding_in",
        ],
        "text_box setting",
    )
    .map_err(BErr)?;
    let width = inches(m, "width_in")
        .map_err(BErr)?
        .unwrap_or(Length::inches(3.0));
    let padding = inches(m, "padding_in")
        .map_err(BErr)?
        .unwrap_or(Length::inches(0.1));
    let single;
    let blocks: Vec<&Value> = match (
        m.get("blocks"),
        m.contains_key("text") || m.contains_key("runs"),
    ) {
        (Some(_), true) => {
            return Err("use either \"blocks\" or \"text\"/\"runs\" in a text_box".into())
        }
        (Some(Value::Array(a)), false) => a.iter().collect(),
        (Some(_), false) => return Err("\"blocks\" must be a list".into()),
        (None, true) => {
            let mut p = Map::new();
            p.insert("type".into(), Value::String("paragraph".into()));
            for k in ["text", "runs"] {
                if let Some(v) = m.get(k) {
                    p.insert(k.into(), v.clone());
                }
            }
            single = Value::Object(p);
            vec![&single]
        }
        (None, false) => return Err("a text_box needs \"blocks\" (or \"text\")".into()),
    };
    let height = match inches(m, "height_in").map_err(BErr)? {
        Some(h) => h,
        None => Length::inches(estimate_box_inches(
            &blocks,
            width.0 as f64 / 1440.0,
            padding.0 as f64 / 1440.0,
        )),
    };
    let mut tb = TextBox::new(width, height).padding(padding);
    let mut align = match get_s(m, "align").map_err(BErr)? {
        None | Some("center") => TextBoxAlign::Center,
        Some("left") => TextBoxAlign::Left,
        Some("right") => TextBoxAlign::Right,
        Some(o) => {
            return Err(BErr(
                fail_str::<()>(o, "text_box align", "left, center or right").unwrap_err(),
            ))
        }
    };
    let mut wrap = false;
    match get_s(m, "float").map_err(BErr)? {
        None | Some("none") => {}
        Some("left") => {
            align = TextBoxAlign::Left;
            wrap = true;
        }
        Some("right") => {
            align = TextBoxAlign::Right;
            wrap = true;
        }
        Some(o) => {
            return Err(BErr(
                fail_str::<()>(o, "text_box float", "left, right or none").unwrap_err(),
            ))
        }
    }
    tb = tb.align(align).wrap(wrap);
    match m.get("border") {
        None | Some(Value::Null) | Some(Value::Bool(true)) => {}
        Some(Value::Bool(false)) => tb = tb.border(None),
        Some(Value::String(c)) => {
            let col = Color::parse(c).map_err(|e| BErr(e.to_string()))?;
            tb = tb.border(Some((col, Length::pt(0.75))));
        }
        Some(Value::Object(o)) => {
            strict(o, &["color", "width"], "text_box border setting").map_err(BErr)?;
            let col = get_color(o, "color")
                .map_err(BErr)?
                .unwrap_or(Color::rgb(0x7F7F7F));
            let wd = get_f(o, "width").map_err(BErr)?.unwrap_or(0.75);
            if !(0.05..=72.0).contains(&wd) {
                return Err("a text_box border \"width\" is 0.05 to 72 points".into());
            }
            tb = tb.border(Some((col, Length::pt(wd))));
        }
        Some(_) => {
            return Err("a text_box \"border\" is true, false, a color or {color, width}".into())
        }
    }
    if let Some(c) = get_color(m, "shading").map_err(BErr)? {
        tb = tb.shading(c);
    }
    if let Some(n) = get_s(m, "name").map_err(BErr)? {
        tb = tb.name(n);
    }
    w.begin_text_box(&tb)?;
    for b in blocks {
        write_block(w, st, b)?;
    }
    w.end_text_box()?;
    Ok(())
}

/// A guess of the height of a text box's content in inches (the box grows to fit what it holds).
fn estimate_box_inches(blocks: &[&Value], width: f64, padding: f64) -> f64 {
    let per_line = ((width - 2.0 * padding) * 14.0).max(8.0);
    let mut h = 2.0 * padding;
    for b in blocks {
        let Some(m) = b.as_object() else { continue };
        match m.get("type").and_then(Value::as_str) {
            Some("table") => {
                h += m.get("rows").and_then(Value::as_array).map_or(1, Vec::len) as f64 * 0.3 + 0.1;
            }
            Some("image") => {
                h += m
                    .get("height_in")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.5)
                    .clamp(0.0, 22.0)
                    + 0.1;
            }
            _ => {
                let lines = (plain_text(m).chars().count() as f64 / per_line)
                    .ceil()
                    .max(1.0);
                h += lines * 0.2 + 0.11;
            }
        }
    }
    h.clamp(0.4, 22.0)
}

type CellParts<'a> = (ParaFormat, Vec<Inline<'a>>, CellFormat, Vec<&'a Value>);

/// One cell's text as it is given: a string, or an object.
fn cell_parts<'a>(
    w: &mut DocxWriter<Box<dyn Write>>,
    v: &'a Value,
    rtl_table: bool,
) -> Result<CellParts<'a>, BErr> {
    let mut cf = CellFormat::default();
    match v {
        Value::Null => Ok((ParaFormat::default(), Vec::new(), cf, Vec::new())),
        Value::String(s) => {
            let mut pf = ParaFormat::default();
            let mut rf = RunFormat::default();
            if rtl_table {
                pf = pf.bidi(true);
                if has_rtl(s) {
                    rf = rf.rtl(true);
                }
            }
            Ok((pf, vec![Inline::Text(s, rf)], cf, Vec::new()))
        }
        Value::Number(n) => {
            let _ = n;
            Err("a cell is text; write numbers as strings".into())
        }
        Value::Object(o) => {
            let mut known: Vec<&str> = vec![
                "text", "runs", "span", "shading", "valign", "blocks", "no_wrap", "width",
            ];
            known.extend_from_slice(PARA_KEYS);
            known.extend_from_slice(RUN_KEYS);
            strict(o, &known, "cell setting").map_err(BErr)?;
            if o.contains_key("runs") && o.contains_key("text") {
                return Err("use either \"text\" or \"runs\" in a cell, not both".into());
            }
            let rtl = get_b(o, "rtl").map_err(BErr)?.or(rtl_table.then_some(true));
            // The cell's `shading` goes on the cell only, not on its paragraph and runs.
            let mut fmt = o.clone();
            fmt.remove("shading");
            let pf = para_format(&fmt, rtl).map_err(BErr)?;
            if let Some(s) = get_u(o, "span").map_err(BErr)? {
                cf.span = s.clamp(1, 63) as u16;
            }
            if let Some(c) = get_color(o, "shading").map_err(BErr)? {
                cf = cf.shading(Shading::fill(c));
            }
            if let Some(a) = get_s(o, "valign").map_err(BErr)? {
                cf = cf.v_align(
                    VAlign::from_name(a)
                        .ok_or_else(|| format!("\"{a}\" is not top, center or bottom"))?,
                );
            }
            cf.no_wrap = get_b(o, "no_wrap").map_err(BErr)?.unwrap_or(false);
            if let Some(w) = inches(o, "width").map_err(BErr)? {
                cf = cf.width(Width::Fixed(w));
            }
            let blocks: Vec<&Value> = match o.get("blocks") {
                Some(b) => b
                    .as_array()
                    .ok_or("\"blocks\" must be a list")?
                    .iter()
                    .collect(),
                None => Vec::new(),
            };
            let mut cell_runs = o.clone();
            // Bold, color etc. at the cell level apply to its text.
            let has_block_run_keys = RUN_KEYS.iter().any(|k| fmt.contains_key(*k));
            let mut parts = Vec::new();
            if o.contains_key("runs") || o.contains_key("text") {
                if let Some(t) = o
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|_| has_block_run_keys)
                {
                    let rf = run_format(&fmt, rtl).map_err(BErr)?;
                    let _ = &mut cell_runs;
                    parts.push(Inline::Text(t, rf));
                } else if let Some(t) = o.get("text").and_then(Value::as_str) {
                    let mut rf = RunFormat::default();
                    if rtl.unwrap_or(false) && has_rtl(t) {
                        rf = rf.rtl(true);
                    }
                    parts.push(Inline::Text(t, rf));
                } else {
                    parts = runs_of(w, o)?;
                }
            }
            Ok((pf, parts, cf, blocks))
        }
        _ => Err("a cell is text or an object".into()),
    }
}

/// `cell_padding`: points for all four sides, or `{top, bottom, left, right}` (`start` and `end` are the
/// leading and trailing sides; Word mirrors left and right in a right-to-left table).
fn cell_padding(m: &Map<String, Value>) -> Result<Option<Margins>, BErr> {
    let pt = |v: &Value, k: &str| -> Result<Length, BErr> {
        v.as_f64()
            .filter(|f| f.is_finite() && (0.0..=200.0).contains(f))
            .map(Length::pt)
            .ok_or_else(|| BErr(format!("\"{k}\" is 0 to 200 points")))
    };
    match m.get("cell_padding") {
        None | Some(Value::Null) => Ok(None),
        Some(v @ Value::Number(_)) => Ok(Some(Margins::all(pt(v, "cell_padding")?))),
        Some(Value::Object(o)) => {
            const K: &[&str] = &["top", "bottom", "left", "right", "start", "end"];
            strict(o, K, "cell_padding side").map_err(BErr)?;
            for (a, b) in [("left", "start"), ("right", "end")] {
                if o.contains_key(a) && o.contains_key(b) {
                    return Err(format!("\"{a}\" and \"{b}\" are the same side; use one").into());
                }
            }
            let get = |a: &str, b: &str| -> Result<Option<Length>, BErr> {
                o.get(a)
                    .or_else(|| o.get(b))
                    .filter(|v| !v.is_null())
                    .map(|v| pt(v, a))
                    .transpose()
            };
            let mut mg = Margins::default();
            mg.top = get("top", "top")?;
            mg.bottom = get("bottom", "bottom")?;
            mg.start = get("left", "start")?;
            mg.end = get("right", "end")?;
            Ok(Some(mg))
        }
        Some(_) => Err("\"cell_padding\" is points or {top, bottom, left, right}".into()),
    }
}

/// `band_shading`: one colour (every second body row, starting with the second), or `[odd, even]` (the first,
/// third... and the second, fourth... body rows; `null` leaves a kind unshaded).
fn band_colors(m: &Map<String, Value>) -> Result<Option<[Option<Color>; 2]>, BErr> {
    let one = |v: &Value| -> Result<Option<Color>, BErr> {
        match v {
            Value::Null => Ok(None),
            Value::String(s) => Color::parse(s)
                .map(Some)
                .map_err(|e| BErr(format!("\"band_shading\": {e}"))),
            _ => Err("\"band_shading\" is a colour or [odd, even] colours".into()),
        }
    };
    match m.get("band_shading") {
        None | Some(Value::Null) => Ok(None),
        Some(v @ Value::String(_)) => Ok(Some([None, one(v)?])),
        Some(Value::Array(a)) if a.len() == 2 => Ok(Some([one(&a[0])?, one(&a[1])?])),
        Some(_) => Err("\"band_shading\" is a colour or [odd, even] colours".into()),
    }
}

/// The text a cell shows, for sizing columns.
fn cell_text(v: &Value, out: &mut String) {
    match v {
        Value::String(s) => out.push_str(s),
        Value::Object(o) => {
            if let Some(Value::String(t)) = o.get("text") {
                out.push_str(t);
            }
            if let Some(Value::Array(r)) = o.get("runs") {
                for x in r {
                    cell_text(x, out);
                }
            }
            if let Some(Value::Array(b)) = o.get("blocks") {
                for x in b {
                    let mut t = String::new();
                    cell_text(x, &mut t);
                    if !t.is_empty() {
                        if !out.is_empty() {
                            out.push('\n');
                        }
                        out.push_str(&t);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Width of a piece of text in twips at `size` points: about half an em per letter, a quarter for a space or
/// a narrow letter, a whole em for East Asian characters. Arabic and other scripts count as letters.
fn text_twips(s: &str, size: f64, bold: bool) -> f64 {
    let em = size * 20.0;
    let k: f64 = s
        .chars()
        .map(|c| match c {
            ' ' => 0.28,
            '\u{0300}'..='\u{036F}' | '\u{064B}'..='\u{065F}' | '\u{200B}'..='\u{200F}' => 0.0,
            '\u{2E80}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{FF00}'..='\u{FFEF}' => 1.0,
            c if c.is_uppercase() => 0.62,
            c if c.is_ascii_digit() => 0.55,
            'i' | 'l' | 'j' | 't' | 'f' | '.' | ',' | ':' | ';' | '|' | '!' | '\'' => 0.28,
            'm' | 'w' => 0.8,
            _ => 0.5,
        })
        .sum();
    k * em * if bold { 1.08 } else { 1.0 }
}

/// Column widths (twips) for `"widths": "auto"`. Each column needs at least its longest word and would like
/// its longest line, both plus `pad` (the cell's left and right padding). If the wishes fit in `avail`, they
/// are widened in proportion to fill it; if not, every column gets its minimum and the rest is shared by how
/// much more each column wants. Cells that span columns are left out. The widths add up to `avail`.
fn auto_column_widths(
    rows: &[Value],
    ncols: usize,
    header_rows: usize,
    header_bold: bool,
    size: f64,
    avail: i32,
    pad: i32,
) -> Vec<Length> {
    let mut min = vec![0.0f64; ncols];
    let mut pref = vec![0.0f64; ncols];
    for (i, row) in rows.iter().enumerate() {
        let Some(cells) = row.as_array() else {
            continue;
        };
        let bold = header_bold && i < header_rows;
        for (j, c) in cells.iter().enumerate().take(ncols) {
            if c.get("span").and_then(Value::as_u64).unwrap_or(1) > 1 {
                continue;
            }
            let mut t = String::new();
            cell_text(c, &mut t);
            // A size outside the allowed range is reported when the cell is written; do not size by it.
            let size = c
                .get("size")
                .and_then(Value::as_f64)
                .filter(|s| (0.5..=1638.0).contains(s))
                .unwrap_or(size);
            for line in t.lines() {
                pref[j] = pref[j].max(text_twips(line, size, bold));
                for word in line.split_whitespace() {
                    min[j] = min[j].max(text_twips(word, size, bold));
                }
            }
        }
    }
    let pad = f64::from(pad.max(0)) + 20.0;
    // At least a quarter inch of room for the text, so an empty column does not vanish.
    for j in 0..ncols {
        min[j] = min[j].max(360.0) + pad;
        pref[j] = (pref[j] + pad).max(min[j]);
    }
    let total = f64::from(avail.max(ncols as i32 * 360));
    let sum_pref: f64 = pref.iter().sum();
    let sum_min: f64 = min.iter().sum();
    let w: Vec<f64> = if sum_pref <= total {
        pref.iter().map(|p| p * total / sum_pref).collect()
    } else if sum_min >= total {
        min.iter().map(|m| m * total / sum_min).collect()
    } else {
        let extra: f64 = pref.iter().zip(&min).map(|(p, m)| p - m).sum();
        let room = total - sum_min;
        min.iter()
            .zip(&pref)
            .map(|(m, p)| m + room * (p - m) / extra)
            .collect()
    };
    let mut out: Vec<i32> = w.iter().map(|x| x.floor() as i32).collect();
    let rest = total as i32 - out.iter().sum::<i32>();
    if let Some(last) = out.last_mut() {
        *last += rest;
    }
    out.into_iter().map(Length).collect()
}

fn table(
    w: &mut DocxWriter<Box<dyn Write>>,
    st: &mut BlockState,
    m: &Map<String, Value>,
) -> Result<(), BErr> {
    strict(
        m,
        &[
            "type",
            "rows",
            "header_rows",
            "repeat_header",
            "header_shading",
            "borders",
            "widths",
            "merges",
            "cell_align",
            "rtl",
            "style",
            "read_as",
            "read_also",
            "align",
            "width_pct",
            "fixed",
            "cell_margin",
            "caption",
            "description",
            "header_bold",
            "header_color",
            "band_shading",
            "cell_padding",
            "font_size",
            "row_height",
            "cant_split",
        ],
        "table setting",
    )
    .map_err(BErr)?;
    let rows = m
        .get("rows")
        .and_then(Value::as_array)
        .ok_or("a table needs \"rows\"")?;
    if rows.is_empty() {
        return Err("a table needs at least one row".into());
    }
    let rtl = get_b(m, "rtl").map_err(BErr)?.unwrap_or(st.rtl_doc);
    let header_rows = get_u(m, "header_rows").map_err(BErr)?.unwrap_or(0) as usize;
    let repeat = get_b(m, "repeat_header").map_err(BErr)?.unwrap_or(false);
    let header_rows = if repeat && header_rows == 0 {
        1
    } else {
        header_rows
    };
    let ncols = rows
        .iter()
        .map(|r| r.as_array().map_or(0, Vec::len))
        .max()
        .unwrap_or(0);
    if ncols == 0 {
        return Err("a table needs at least one column".into());
    }
    // Merges: (r1,c1,r2,c2,text).
    let mut merges: Vec<(usize, usize, usize, usize, Option<String>)> = Vec::new();
    if let Some(ms) = m.get("merges") {
        for mv in ms.as_array().ok_or("\"merges\" must be a list")? {
            let o = obj(mv, "a merge").map_err(BErr)?;
            strict(o, &["from", "to", "text"], "merge setting").map_err(BErr)?;
            let pair = |k: &str| -> R<(usize, usize)> {
                let a = o
                    .get(k)
                    .and_then(Value::as_array)
                    .ok_or_else(|| format!("a merge needs \"{k}\": [row, column]"))?;
                match (
                    a.first().and_then(Value::as_u64),
                    a.get(1).and_then(Value::as_u64),
                ) {
                    (Some(r), Some(c)) if a.len() == 2 => Ok((r as usize, c as usize)),
                    _ => Err(format!("\"{k}\" is [row, column] from 0")),
                }
            };
            let (r1, c1) = pair("from").map_err(BErr)?;
            let (r2, c2) = pair("to").map_err(BErr)?;
            if r2 < r1 || c2 < c1 || r2 >= rows.len() || c2 >= ncols {
                return Err("a merge goes outside the table or backwards".into());
            }
            merges.push((
                r1,
                c1,
                r2,
                c2,
                get_s(o, "text").map_err(BErr)?.map(str::to_string),
            ));
        }
        for (i, a) in merges.iter().enumerate() {
            for b in merges.iter().skip(i + 1) {
                if a.0 <= b.2 && b.0 <= a.2 && a.1 <= b.3 && b.1 <= a.3 {
                    return Err("two merges overlap".into());
                }
            }
        }
    }
    let font_size = get_f(m, "font_size").map_err(BErr)?;
    if let Some(f) = font_size {
        if !(1.0..=400.0).contains(&f) {
            return Err("\"font_size\" is 1 to 400 points".into());
        }
    }
    let padding = cell_padding(m)?;
    if padding.is_some() && m.contains_key("cell_margin") {
        return Err(
            "use either \"cell_padding\" (points) or \"cell_margin\" (inches), not both".into(),
        );
    }
    let header_color = get_color(m, "header_color").map_err(BErr)?;
    let bands = band_colors(m)?;
    let auto_widths = matches!(m.get("widths"), Some(Value::String(s)) if s == "auto");
    let mut widths: Vec<Length> = match m.get("widths") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(s)) if s == "auto" => Vec::new(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_f64()
                    .filter(|f| *f > 0.0)
                    .map(Length::inches)
                    .ok_or_else(|| BErr("\"widths\" are inches".into()))
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("\"widths\" is \"auto\" or a list of inches".into()),
    };
    if auto_widths {
        let avail = st.cell_width.unwrap_or_else(|| w.section().text_width().0);
        let pad = match (padding, get_f(m, "cell_margin").map_err(BErr)?) {
            (Some(p), _) => p.start.map_or(108, |l| l.0) + p.end.map_or(108, |l| l.0),
            (None, Some(i)) => (i * 2880.0) as i32,
            (None, None) => 216,
        };
        let bold_rows = get_b(m, "header_bold")
            .map_err(BErr)?
            .unwrap_or(header_rows > 0 || m.contains_key("header_shading"));
        widths = auto_column_widths(
            rows,
            ncols,
            header_rows,
            bold_rows,
            font_size.unwrap_or(11.0),
            avail,
            pad,
        );
    }
    if !widths.is_empty() && widths.len() != ncols {
        return Err(format!(
            "\"widths\" has {} entries for {ncols} columns",
            widths.len()
        )
        .into());
    }
    let mut tf = if widths.is_empty() {
        TableFormat::with_columns(ncols)
    } else {
        TableFormat::with_widths(&widths).fixed_layout()
    };
    match m.get("borders") {
        None | Some(Value::Null) | Some(Value::Bool(true)) => tf = tf.style("TableGrid"),
        Some(Value::Bool(false)) => {}
        Some(other) => tf = tf.borders(TableBorders::grid(border_of(other).map_err(BErr)?)),
    }
    if let Some(s) = get_s(m, "style").map_err(BErr)? {
        tf = tf.style(s);
    }
    if rtl {
        tf = tf.rtl();
    }
    if get_b(m, "fixed").map_err(BErr)?.unwrap_or(false) {
        tf = tf.fixed_layout();
    }
    if let Some(p) = get_f(m, "width_pct").map_err(BErr)? {
        if !(1.0..=100.0).contains(&p) {
            return Err("\"width_pct\" is 1 to 100".into());
        }
        tf = tf.width(Width::Percent(p as f32));
    }
    if let Some(a) = get_s(m, "align").map_err(BErr)? {
        tf = tf.align(align_of(a).map_err(BErr)?);
    }
    if let Some(c) = get_s(m, "caption").map_err(BErr)? {
        tf = tf.caption(c);
    }
    if let Some(c) = get_s(m, "description").map_err(BErr)? {
        tf = tf.description(c);
    }
    if let Some(c) = inches(m, "cell_margin").map_err(BErr)? {
        tf = tf.cell_margins(Margins::all(c));
    }
    if let Some(p) = padding {
        tf = tf.cell_margins(p);
    }
    let row_height = inches(m, "row_height").map_err(BErr)?;
    let cant_split = get_b(m, "cant_split").map_err(BErr)?.unwrap_or(false);
    let header_fill = get_color(m, "header_shading").map_err(BErr)?;
    let header_bold = get_b(m, "header_bold")
        .map_err(BErr)?
        .unwrap_or(header_fill.is_some() || header_rows > 0);
    let mut aligns: HashMap<(usize, usize), Align> = HashMap::new();
    if let Some(ca) = m.get("cell_align") {
        for (k, v) in obj(ca, "\"cell_align\"").map_err(BErr)? {
            let (a, b) = k
                .split_once(',')
                .ok_or("\"cell_align\" keys look like \"1,1\"")?;
            let key = (
                a.trim()
                    .parse::<usize>()
                    .map_err(|_| "\"cell_align\" keys look like \"1,1\"")?,
                b.trim()
                    .parse::<usize>()
                    .map_err(|_| "\"cell_align\" keys look like \"1,1\"")?,
            );
            let s = v.as_str().ok_or("\"cell_align\" values are alignments")?;
            aligns.insert(key, align_of(s).map_err(BErr)?);
        }
    }
    let col_widths: Option<Vec<i32>> = if widths.is_empty() {
        None
    } else {
        Some(widths.iter().map(|l| l.0).collect())
    };
    w.begin_table(&tf)?;
    let empty = Value::Null;
    for (i, row) in rows.iter().enumerate() {
        let cells = row.as_array().ok_or("a table row is a list of cells")?;
        let mut rf = RowFormat::default();
        if let Some(h) = row_height {
            rf = rf.height(h);
        }
        if cant_split {
            rf = rf.cant_split();
        }
        if i < header_rows {
            rf = rf.header();
        }
        w.begin_row(&rf)?;
        let mut j = 0usize;
        while j < ncols {
            // Is (i,j) inside a merge?
            let reg = merges
                .iter()
                .find(|g| g.0 <= i && i <= g.2 && g.1 <= j && j <= g.3);
            if let Some(g) = reg {
                if j != g.1 {
                    j += 1;
                    continue;
                }
            }
            let cell_v = cells.get(j).unwrap_or(&empty);
            let (mut pf, mut parts, mut cf, blocks) = cell_parts(w, cell_v, rtl)?;
            let mut span = 1usize;
            if let Some(g) = reg {
                span = g.3 - g.1 + 1;
                cf.span = span as u16;
                if g.2 > g.0 {
                    cf = cf.v_merge(if i == g.0 {
                        VMerge::Restart
                    } else {
                        VMerge::Continue
                    });
                }
                if i != g.0 {
                    parts.clear();
                }
            }
            let override_text = reg.and_then(|g| if i == g.0 { g.4.as_deref() } else { None });
            if let Some(t) = override_text {
                let mut rf = RunFormat::default();
                if rtl && has_rtl(t) {
                    rf = rf.rtl(true);
                }
                parts = vec![Inline::Text(t, rf)];
            }
            if i < header_rows {
                if let (Some(f), None) = (header_fill, cf.shading) {
                    cf = cf.shading(Shading::fill(f));
                }
                for p in &mut parts {
                    if let Inline::Text(_, f) = p {
                        if header_bold && f.bold.is_none() {
                            *f = f.clone().bold(true);
                        }
                        if let (Some(c), None) = (header_color, f.color) {
                            *f = f.clone().color(c);
                        }
                    }
                }
            } else if let Some(band) = bands
                .as_ref()
                .and_then(|b| b[(i - header_rows) % 2])
                .filter(|_| cf.shading.is_none())
            {
                cf = cf.shading(Shading::fill(band));
            }
            if let Some(sz) = font_size {
                for p in &mut parts {
                    if let Inline::Text(_, f) = p {
                        if f.size.is_none() {
                            *f = f.clone().size(sz as f32);
                        }
                    }
                }
            }
            if let Some(a) = aligns.get(&(i, j)) {
                pf = pf.align(*a);
            }
            w.begin_cell(&cf)?;
            if blocks.is_empty() {
                if !parts.is_empty() || cf.v_merge != VMerge::Continue {
                    w.paragraph(&pf, &parts)?;
                }
            } else {
                let outer = st.cell_width;
                if let Some(g) = col_widths.as_ref() {
                    let sum: i32 = g[j..(j + span).min(g.len())].iter().sum();
                    st.cell_width = Some((sum - 216).max(720));
                }
                let r = blocks.into_iter().try_for_each(|b| write_block(w, st, b));
                st.cell_width = outer;
                r?;
            }
            w.end_cell()?;
            j += span;
        }
        w.end_row()?;
    }
    w.end_table()?;
    Ok(())
}

// ------------------------------------------------------------------------------- table of contents

/// A heading of the body, found in the first pass when the input has a table of contents.
struct HeadingInfo {
    level: u8,
    text: String,
    /// Best guess of its page.
    page: u32,
    /// The bookmark the heading gets (`_Toc...`, as Word names them) and its table entry links to.
    bookmark: String,
}

/// The level a block counts as in a table of contents: a heading, a paragraph in a `HeadingN` style, a
/// paragraph with an `outline_level`.
fn heading_level(m: &Map<String, Value>) -> Option<u8> {
    let t = m.get("type")?.as_str()?;
    if !matches!(t, "heading" | "paragraph" | "list_item") {
        return None;
    }
    if t == "heading" {
        let l = m.get("level")?.as_u64()?;
        return u8::try_from(l).ok().filter(|l| (1..=9).contains(l));
    }
    if let Some(n) = m
        .get("style")
        .and_then(Value::as_str)
        .and_then(|s| s.strip_prefix("Heading"))
        .and_then(|n| n.parse::<u8>().ok())
        .filter(|n| (1..=9).contains(n))
    {
        return Some(n);
    }
    let o = m.get("outline_level")?.as_u64()?;
    u8::try_from(o).ok().filter(|o| *o < 9).map(|o| o + 1)
}

fn toc_levels(m: &Map<String, Value>) -> R<(u8, u8)> {
    match m.get("levels") {
        None | Some(Value::Null) => Ok((1, 3)),
        Some(Value::String(s)) => {
            let (a, b) = s.split_once('-').unwrap_or((s, s));
            match (a.trim().parse::<u8>(), b.trim().parse::<u8>()) {
                (Ok(a), Ok(b)) => Ok((a, b)),
                _ => Err(format!("\"{s}\" is not levels such as 1-3")),
            }
        }
        Some(Value::Number(n)) => Ok((1, n.as_u64().unwrap_or(0).min(9) as u8)),
        Some(_) => Err("\"levels\" is a number or text such as 1-3".into()),
    }
}

fn plain_text(m: &Map<String, Value>) -> String {
    if let Some(t) = m.get("text").and_then(Value::as_str) {
        return t.to_string();
    }
    let mut s = String::new();
    if let Some(Value::Array(runs)) = m.get("runs") {
        for r in runs {
            match r {
                Value::String(t) => s.push_str(t),
                Value::Object(o) => {
                    if let Some(t) = o.get("text").and_then(Value::as_str) {
                        s.push_str(t);
                    }
                }
                _ => {}
            }
        }
    }
    s
}

enum Ev {
    Lines(f64),
    Break,
    Toc(u8, u8),
    Heading(usize),
}

/// Walks the blocks once (one block in memory at a time) to find the headings and guess their pages from the
/// text before them, page breaks and section breaks.
struct Scanner<'h> {
    events: Vec<Ev>,
    found: Vec<(u8, String)>,
    head: &'h Head,
    /// Heading numbering: the list and the count of each level so far.
    nums: Option<(ListDef, Vec<u32>)>,
}

impl Scanner<'_> {
    fn lines(&mut self, n: f64) {
        if let Some(Ev::Lines(x)) = self.events.last_mut() {
            *x += n;
        } else {
            self.events.push(Ev::Lines(n));
        }
    }

    fn block(&mut self, v: &Value) {
        let Some(m) = v.as_object() else { return };
        let t = m.get("type").and_then(Value::as_str).unwrap_or("");
        if m.get("page_break_before").and_then(Value::as_bool) == Some(true) {
            self.events.push(Ev::Break);
        }
        match t {
            "page_break" => self.events.push(Ev::Break),
            "toc" => {
                let (a, b) = toc_levels(m).unwrap_or((1, 3));
                self.events.push(Ev::Toc(a, b));
            }
            "table" => {
                let rows = m.get("rows").and_then(Value::as_array).map_or(1, Vec::len);
                self.lines(rows as f64 * 1.4 + 1.0);
            }
            "image" => {
                // The library allows a picture 22 inches at most; anything else is an error when written.
                let h = m
                    .get("height_in")
                    .and_then(Value::as_f64)
                    .filter(|h| h.is_finite())
                    .unwrap_or(2.5)
                    .clamp(0.0, 22.0);
                self.lines(h * 5.5 + 1.0);
            }
            "text_box" => {
                let w = m
                    .get("width_in")
                    .and_then(Value::as_f64)
                    .unwrap_or(3.0)
                    .clamp(0.5, 22.0);
                let h = match m.get("height_in").and_then(Value::as_f64) {
                    Some(h) if h.is_finite() => h.clamp(0.0, 22.0),
                    _ => match m.get("blocks").and_then(Value::as_array) {
                        Some(a) => estimate_box_inches(&a.iter().collect::<Vec<_>>(), w, 0.1),
                        None => 1.0,
                    },
                };
                self.lines(h * 5.5 + 1.0);
            }
            _ => {
                let mut text = plain_text(m);
                let n = (text.chars().count() as f64 / 90.0).ceil().max(1.0);
                if let Some(level) = heading_level(m) {
                    if let Some(label) = self.label(m) {
                        text = format!("{label} {text}");
                    }
                    self.found.push((level, text));
                    self.events.push(Ev::Heading(self.found.len() - 1));
                    self.lines(n + 1.5);
                } else {
                    self.lines(n + 0.7);
                }
            }
        }
    }

    /// The number a heading gets from `heading_numbers`, counting it.
    fn label(&mut self, m: &Map<String, Value>) -> Option<String> {
        let (def, counts) = self.nums.as_mut()?;
        // Numbering comes from the Heading1-9 styles, so a style that is not one of them is not counted.
        let style_level = |s: &str| {
            s.strip_prefix("Heading")
                .and_then(|n| n.parse::<usize>().ok())
        };
        let level = match m.get("type")?.as_str()? {
            "heading" => {
                if m.get("numbered").and_then(Value::as_bool) == Some(false) {
                    return None;
                }
                match m.get("style").and_then(Value::as_str) {
                    Some(s) => style_level(s)?,
                    None => m.get("level")?.as_u64()? as usize,
                }
            }
            "paragraph" => style_level(m.get("style")?.as_str()?)?,
            _ => return None,
        };
        if level == 0 || level > def.levels.len() {
            return None;
        }
        let i = level - 1;
        counts[i] += 1;
        for j in level..counts.len() {
            counts[j] = def.levels[j].start.saturating_sub(1);
        }
        Some(def.label(i, counts))
    }

    fn section_start(&mut self, index: usize) {
        if index == 0 {
            return;
        }
        let start = self
            .head
            .sections
            .get(index)
            .and_then(|s| s.keys.get("start"))
            .and_then(Value::as_str)
            .unwrap_or("next_page");
        if !matches!(start, "continuous" | "next_column") {
            self.events.push(Ev::Break);
        }
    }

    fn finish(self) -> Vec<HeadingInfo> {
        const PAGE: f64 = 40.0;
        let (mut page, mut line) = (1u32, 0.0f64);
        let mut out: Vec<HeadingInfo> = Vec::with_capacity(self.found.len());
        let advance = |page: &mut u32, line: &mut f64, n: f64| {
            let n = if n.is_finite() { n.max(0.0) } else { 0.0 };
            *line += n;
            if *line > PAGE {
                // Arithmetic, not a loop: a huge value must not take time.
                let k = (*line / PAGE).floor();
                *page = page.saturating_add(k.min(f64::from(u32::MAX)) as u32);
                *line -= k * PAGE;
                if !line.is_finite() || *line < 0.0 {
                    *line = 0.0;
                }
            }
        };
        for ev in &self.events {
            match ev {
                Ev::Lines(n) => advance(&mut page, &mut line, *n),
                Ev::Break => {
                    if line > 0.0 {
                        page = page.saturating_add(1);
                        line = 0.0;
                    }
                }
                Ev::Toc(a, b) => {
                    let n = self
                        .found
                        .iter()
                        .filter(|(l, t)| (*a..=*b).contains(l) && !t.is_empty())
                        .count();
                    advance(&mut page, &mut line, n as f64 * 1.25 + 2.0);
                }
                Ev::Heading(i) => {
                    if line > PAGE - 4.0 {
                        page = page.saturating_add(1);
                        line = 0.0;
                    }
                    if let Some((level, text)) = self.found.get(*i) {
                        out.push(HeadingInfo {
                            level: *level,
                            text: text.clone(),
                            page,
                            bookmark: format!("_Toc{}", 900_000_001 + i),
                        });
                    }
                }
            }
        }
        out
    }
}

struct ScanBlocks<'a, 'h>(&'a mut Scanner<'h>);

impl<'de> DeserializeSeed<'de> for ScanBlocks<'_, '_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for ScanBlocks<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("\"blocks\" as a list")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(v) = seq.next_element::<Value>()? {
            self.0.block(&v);
        }
        Ok(())
    }
}

struct ScanDoc<'a, 'h>(&'a mut Scanner<'h>);

impl<'de> Visitor<'de> for ScanDoc<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object with \"blocks\" or \"sections\"")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match &*key {
                "blocks" => map.next_value_seed(ScanBlocks(&mut *self.0))?,
                "sections" => map.next_value_seed(ScanSections(&mut *self.0))?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }
}

struct ScanSections<'a, 'h>(&'a mut Scanner<'h>);

impl<'de> DeserializeSeed<'de> for ScanSections<'_, '_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for ScanSections<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("\"sections\" as a list")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let mut i = 0;
        while seq
            .next_element_seed(ScanSection {
                scan: &mut *self.0,
                index: i,
            })?
            .is_some()
        {
            i += 1;
        }
        Ok(())
    }
}

struct ScanSection<'a, 'h> {
    scan: &'a mut Scanner<'h>,
    index: usize,
}

impl<'de> DeserializeSeed<'de> for ScanSection<'_, '_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for ScanSection<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a section as an object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        self.scan.section_start(self.index);
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if key == "blocks" {
                map.next_value_seed(ScanBlocks(&mut *self.scan))?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

fn scan_headings(data: &[u8], head: &Head) -> Result<Vec<HeadingInfo>, String> {
    let mut sc = Scanner {
        events: Vec::new(),
        found: Vec::new(),
        head,
        nums: head.heading_numbers.clone().map(|d| {
            let counts = d.levels.iter().map(|l| l.start.saturating_sub(1)).collect();
            (d, counts)
        }),
    };
    let mut de = serde_json::Deserializer::from_slice(data);
    de.deserialize_map(ScanDoc(&mut sc))
        .and_then(|()| de.end())
        .map_err(|e| e.to_string())?;
    Ok(sc.finish())
}
