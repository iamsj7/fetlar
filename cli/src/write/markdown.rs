//! Markdown as input for the Word writer: `fetlar write report.md -o report.docx`.
//!
//! The Markdown is turned into the JSON document the docx writer already takes, so there is one writer and
//! all of its checks and safety rules apply (links, pictures, fields, limits). The parser is written here for
//! the subset below, so no dependency is added.
//!
//! Supported: ATX and setext headings, paragraphs, hard line breaks (two spaces, backslash, `<br>`), bold,
//! italic, strikethrough, inline code, fenced and indented code blocks, links (inline, reference, `<url>`
//! and bare `http(s)://`; only http, https and mailto stay links), images (a path relative to the Markdown
//! file, or `data:`), ordered and unordered lists with nesting and start numbers, task items, block quotes,
//! thematic breaks, pipe tables with alignment, backslash escapes and HTML entities. `title:` and other
//! simple `key: value` lines of a front matter block become document properties.

mod blocks;
mod html;
mod inline;

use blocks::{normalise, parse_blocks, take_notes, take_refs, Align, Block, Item, Notes};
use inline::{parse, plain, Node, Refs};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

type R<T> = Result<T, String>;
type RunMap = Map<String, Value>;
/// Runs of text, then the picture (alt, source) that follows them.
type Part = (Vec<RunMap>, Option<(String, String)>);

/// Top-level keys a style file may hold (`blocks` is what the Markdown provides).
const STYLE_KEYS: &[&str] = &[
    "defaults",
    "styles",
    "lists",
    "headers",
    "footers",
    "properties",
    "sections",
    "rtl",
    "update_fields",
    "table",
    "kind",
    "embed_fonts",
    "heading_numbers",
    "watermark",
];

/// Keys of `style.table`: the look of a table, never its content.
const TABLE_STYLE_KEYS: &[&str] = &[
    "header_rows",
    "repeat_header",
    "header_shading",
    "borders",
    "widths",
    "align",
    "width_pct",
    "fixed",
    "cell_margin",
    "header_bold",
    "header_color",
    "band_shading",
    "cell_padding",
    "font_size",
    "row_height",
    "cant_split",
    "style",
];

/// Front matter keys that become document properties.
const FRONT_PROPERTIES: &[(&str, &str)] = &[
    ("title", "title"),
    ("author", "author"),
    ("subject", "subject"),
    ("keywords", "keywords"),
    ("description", "comments"),
    ("comments", "comments"),
    ("category", "category"),
    ("company", "company"),
    ("language", "language"),
    ("lang", "language"),
];

/// Whether `name` is read as Markdown: `.md` or `.markdown`.
pub(crate) fn is_markdown_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

/// For `fetlar write`: when the input is Markdown (by its name or `--markdown`), the docx JSON made from it.
pub(super) fn convert_input(
    a: &super::Args,
    raw: &[u8],
    name: &str,
) -> Result<Option<Vec<u8>>, super::Failure> {
    let md = a.markdown || is_markdown_name(name);
    if !md {
        if a.style.is_some() {
            return Err((
                2,
                "--style is for Markdown input (.md, or --markdown)".into(),
            ));
        }
        return Ok(None);
    }
    let ext = a
        .output()
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if let Some(e) = ext.filter(|e| matches!(e.as_str(), "csv" | "tsv" | "xlsx")) {
        return Err((
            2,
            format!("Markdown can only be written as a Word file (.docx), not .{e}"),
        ));
    }
    let text = std::str::from_utf8(raw)
        .map_err(|_| (65, format!("{name}: the Markdown is not valid UTF-8")))?;
    let style = match &a.style {
        None => None,
        Some(p) => {
            let shown = p.display().to_string();
            let bytes = std::fs::read(p).map_err(|e| (66, format!("{shown}: {e}")))?;
            let bytes = super::json_bytes(&bytes, &shown)?;
            let mut v = serde_json::from_slice::<Value>(bytes)
                .map_err(|e| (65, super::json_msg(&shown, &e)))?;
            // Font paths in a style file are relative to the style file, not to the Markdown.
            if let Some(Value::Array(list)) = v.get_mut("embed_fonts") {
                let dir = p
                    .parent()
                    .map(|d| std::path::absolute(d).unwrap_or_else(|_| d.to_path_buf()));
                for f in list.iter_mut() {
                    if let (Some(s), Some(dir)) = (f.as_str(), &dir) {
                        let is_data = s.trim_start().to_ascii_lowercase().starts_with("data:");
                        if !is_data && !std::path::Path::new(s).is_absolute() {
                            *f = json!(dir.join(s).to_string_lossy());
                        }
                    }
                }
            }
            Some(v)
        }
    };
    let content = to_content(text, style.as_ref()).map_err(|m| (65, format!("{name}: {m}")))?;
    serde_json::to_vec(&content)
        .map(Some)
        .map_err(|e| (65, format!("{name}: {e}")))
}

/// The docx JSON for a Markdown text, with an optional style (an object with the docx top-level keys
/// except `blocks`).
pub(crate) fn to_content(md: &str, style: Option<&Value>) -> R<Value> {
    let (v, warnings) = to_content_with_warnings(md, style)?;
    for w in warnings {
        super::warn(w);
    }
    Ok(v)
}

/// Like [`to_content`], with what was dropped or changed returned as warnings instead of printed.
pub(crate) fn to_content_with_warnings(md: &str, style: Option<&Value>) -> R<(Value, Vec<String>)> {
    let style = match style {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => return Err("the style must be a JSON object".into()),
    };
    for k in style.keys() {
        if k == "blocks" {
            return Err("style: the style holds no \"blocks\"; they come from the Markdown".into());
        }
        if !STYLE_KEYS.contains(&k.as_str()) {
            return Err(format!(
                "style: unknown key \"{k}\". Valid keys: {}",
                STYLE_KEYS.join(", ")
            ));
        }
    }
    match style.get("table") {
        None | Some(Value::Null) => {}
        Some(Value::Object(t)) => {
            for k in t.keys() {
                if !TABLE_STYLE_KEYS.contains(&k.as_str()) {
                    return Err(format!(
                        "style: unknown key \"{k}\" in \"table\". Valid keys: {}",
                        TABLE_STYLE_KEYS.join(", ")
                    ));
                }
            }
        }
        Some(_) => return Err("style: \"table\" must be an object".into()),
    }
    let lines = normalise(md);
    let (front, lines) = front_matter(lines);
    let (lines, refs) = take_refs(lines);
    let (lines, notes, multi_para) = take_notes(lines);
    let tree = parse_blocks(&lines);

    // Direction: the style or front matter decides; otherwise the majority of the text does.
    let forced = style
        .get("rtl")
        .and_then(Value::as_bool)
        .or_else(|| front_rtl(&front));
    let mut cx = Cx::new(&refs, &notes, &tree, &style, false);
    let _ = cx.blocks(&tree, &Env::default());
    let rtl = forced.unwrap_or(cx.rtl_letters > cx.ltr_letters);
    let mut cx = Cx::new(&refs, &notes, &tree, &style, rtl);
    let body = cx.blocks(&tree, &Env::default())?;
    for label in &multi_para {
        cx.warn(format!(
            "footnote [^{label}] has several paragraphs; they are joined into one"
        ));
    }
    for (label, _) in &notes {
        if !cx.used_notes.contains(label) {
            cx.warn(format!(
                "footnote [^{label}] is defined but never referenced, so it is left out"
            ));
        }
    }
    let warnings = std::mem::take(&mut cx.warnings);

    let mut doc = style;
    doc.insert("kind".into(), json!("docx"));
    doc.remove("table");
    if rtl {
        doc.insert("rtl".into(), json!(true));
    } else {
        doc.remove("rtl");
    }
    let mut props = match doc.remove("properties") {
        Some(Value::Object(m)) => m,
        Some(_) => return Err("style: \"properties\" must be an object".into()),
        None => Map::new(),
    };
    for (k, v) in &front {
        if let Some((_, prop)) = FRONT_PROPERTIES.iter().find(|(f, _)| f == k) {
            if !v.is_empty() {
                props.insert((*prop).into(), json!(v));
            }
        }
    }
    if !props.is_empty() {
        doc.insert("properties".into(), Value::Object(props));
    }
    match doc.remove("sections") {
        None => {
            doc.insert("blocks".into(), Value::Array(body));
        }
        Some(s) => {
            let mut secs = match s {
                Value::Array(a) => a,
                o @ Value::Object(_) => vec![o],
                _ => return Err("style: \"sections\" must be a list".into()),
            };
            if secs.len() != 1 {
                return Err(
                    "style: \"sections\" holds the page setup of one section; the Markdown fills it"
                        .into(),
                );
            }
            let Some(Value::Object(sec)) = secs.pop() else {
                return Err("style: a section must be an object".into());
            };
            let mut sec = sec;
            if sec.contains_key("blocks") {
                return Err(
                    "style: a section holds no \"blocks\"; they come from the Markdown".into(),
                );
            }
            sec.insert("blocks".into(), Value::Array(body));
            doc.insert("sections".into(), json!([Value::Object(sec)]));
        }
    }
    Ok((Value::Object(doc), warnings))
}

/// Front matter (`---` ... `---` at the very start) as `key: value` pairs, and the lines after it.
fn front_matter(lines: Vec<String>) -> (Vec<(String, String)>, Vec<String>) {
    if lines.first().map(|l| l.trim_end()) != Some("---") {
        return (Vec::new(), lines);
    }
    let Some(end) = lines
        .iter()
        .skip(1)
        .position(|l| matches!(l.trim_end(), "---" | "..."))
    else {
        return (Vec::new(), lines);
    };
    let end = end + 1;
    let mut pairs = Vec::new();
    for l in &lines[1..end] {
        if l.starts_with([' ', '#', '-']) {
            continue;
        }
        if let Some((k, v)) = l.split_once(':') {
            let v = v.trim();
            let v = if v.len() >= 2
                && ((v.starts_with('"') && v.ends_with('"'))
                    || (v.starts_with('\'') && v.ends_with('\'')))
            {
                &v[1..v.len() - 1]
            } else {
                v
            };
            pairs.push((k.trim().to_ascii_lowercase(), v.to_string()));
        }
    }
    (pairs, lines[end + 1..].to_vec())
}

fn front_rtl(front: &[(String, String)]) -> Option<bool> {
    for (k, v) in front {
        let v = v.to_ascii_lowercase();
        match k.as_str() {
            "rtl" => return Some(matches!(v.as_str(), "true" | "yes" | "1")),
            "dir" | "direction" => return Some(v == "rtl"),
            _ => {}
        }
    }
    None
}

// ---------------------------------------------------------------------------------------------- text

fn is_rtl_char(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF)
}

/// Letters that read right to left and letters that read left to right.
fn count_letters(s: &str) -> (usize, usize) {
    let mut r = 0;
    let mut l = 0;
    for c in s.chars().filter(|c| c.is_alphabetic()) {
        if is_rtl_char(c) {
            r += 1;
        } else {
            l += 1;
        }
    }
    (r, l)
}

/// Cut `text` into stretches of Latin letters and digits and the rest; spaces and punctuation stay with the
/// stretch before them.
fn latin_segments(text: &str) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    for c in text.chars() {
        let strong = c.is_alphanumeric();
        let latin = strong
            && !is_rtl_char(c)
            && (c.is_ascii_alphanumeric() || ('\u{C0}'..='\u{24F}').contains(&c));
        match out.last_mut() {
            Some((s, kind)) if !strong || *kind == latin => s.push(c),
            _ => out.push((c.to_string(), latin && strong)),
        }
    }
    out
}

fn safe_href(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    u.starts_with("http://") || u.starts_with("https://") || u.starts_with("mailto:")
}

/// The picture source to hand to the writer: a path (percent-decoded) or a `data:` URI; `None` for anything
/// fetched from elsewhere.
fn image_src(src: &str) -> Option<String> {
    let s = src.trim();
    let lower = s.to_ascii_lowercase();
    if s.is_empty() || s.contains("://") || lower.starts_with("file:") || lower.starts_with("\\\\")
    {
        return None;
    }
    if lower.starts_with("data:") {
        return Some(s.to_string());
    }
    if let Some(i) = s.find(':') {
        // A scheme such as javascript: (a Windows drive letter is one letter).
        if i > 1
            && s[..i]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        {
            return None;
        }
    }
    if s.contains('%') {
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%'
                && i + 2 < bytes.len()
                && bytes[i + 1].is_ascii_hexdigit()
                && bytes[i + 2].is_ascii_hexdigit()
            {
                let hex = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
                out.push(hex(bytes[i + 1]) << 4 | hex(bytes[i + 2]));
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        }
        return String::from_utf8(out).ok();
    }
    Some(s.to_string())
}

// ----------------------------------------------------------------------------------------- converter

#[derive(Clone, Default)]
struct Env {
    /// Depth of block quotes.
    quote: usize,
    /// Extra left indent in inches (continuation blocks of a list item).
    indent: f64,
}

struct Cx<'a> {
    refs: &'a Refs,
    doc_rtl: bool,
    rtl_letters: usize,
    ltr_letters: usize,
    next_list: u64,
    code_style: bool,
    table_defaults: Map<String, Value>,
    rule_width: f64,
    notes: HashMap<String, (String, bool)>,
    used_notes: HashSet<String>,
    /// Anchor id (lower case) to the bookmark of its heading.
    ids: HashMap<String, String>,
    /// The bookmark each heading gets, in document order (`None`: nothing links to it).
    heading_marks: Vec<Option<String>>,
    heading_seq: usize,
    warnings: Vec<String>,
}

enum Piece {
    Run(Map<String, Value>),
    Image { alt: String, src: String },
}

#[derive(Clone, Default)]
struct Fmt {
    bold: bool,
    italic: bool,
    strike: bool,
    link: Option<String>,
}

impl<'a> Cx<'a> {
    fn new(
        refs: &'a Refs,
        notes: &Notes,
        tree: &[Block],
        style: &Map<String, Value>,
        doc_rtl: bool,
    ) -> Cx<'a> {
        let code_style = style
            .get("styles")
            .and_then(Value::as_array)
            .is_some_and(|a| {
                a.iter()
                    .any(|s| s.get("id").and_then(Value::as_str) == Some("Code"))
            });
        let table_defaults = style
            .get("table")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut cx = Cx {
            refs,
            doc_rtl,
            rtl_letters: 0,
            ltr_letters: 0,
            next_list: 1,
            code_style,
            table_defaults,
            rule_width: text_width(style),
            notes: HashMap::new(),
            used_notes: HashSet::new(),
            ids: HashMap::new(),
            heading_marks: Vec::new(),
            heading_seq: 0,
            warnings: Vec::new(),
        };
        for (label, text) in notes {
            let nodes = parse(text, refs);
            let formatted = nodes.iter().any(|n| !matches!(n, Node::Text(_)));
            cx.notes.insert(label.clone(), (plain(&nodes), formatted));
        }
        cx.plan_anchors(tree);
        cx
    }

    fn warn(&mut self, msg: String) {
        if !self.warnings.contains(&msg) {
            self.warnings.push(msg);
        }
    }

    /// Give every heading its id (`{#id}` or GitHub's slug of its text) and a bookmark where an explicit id
    /// was written or a link points to it.
    fn plan_anchors(&mut self, tree: &[Block]) {
        let mut raws: Vec<String> = Vec::new();
        let mut targets: HashSet<String> = HashSet::new();
        for url in self.refs.values() {
            if let Some(f) = url.strip_prefix('#') {
                targets.insert(f.to_lowercase());
            }
        }
        walk(tree, &mut |b| match b {
            Block::Heading(_, raw) => {
                raws.push(raw.clone());
                collect_targets(raw, &mut targets);
            }
            Block::Para(raw) => collect_targets(raw, &mut targets),
            Block::Table { header, rows, .. } => {
                for c in header.iter().chain(rows.iter().flatten()) {
                    collect_targets(c, &mut targets);
                }
            }
            _ => {}
        });
        let mut slugs: HashMap<String, usize> = HashMap::new();
        let mut taken: HashSet<String> = HashSet::new();
        let mut marks = Vec::new();
        for raw in raws {
            let (text, explicit) = split_heading_id(&raw);
            let id = match &explicit {
                Some(e) => e.clone(),
                None => {
                    let slug = slugify(&plain(&parse(&text, self.refs)));
                    let n = slugs.entry(slug.clone()).or_insert(0);
                    let id = if *n == 0 {
                        slug.clone()
                    } else {
                        format!("{slug}-{n}")
                    };
                    *n += 1;
                    id
                }
            };
            let key = id.to_lowercase();
            if explicit.is_some() && self.ids.contains_key(&key) {
                self.warn(format!(
                    "heading id {{#{id}}} is used twice; links go to the first heading"
                ));
                marks.push(None);
                continue;
            }
            if explicit.is_some() || (!key.is_empty() && targets.contains(&key)) {
                let mark = bookmark_name(&id, &mut taken);
                self.ids.insert(key, mark.clone());
                marks.push(Some(mark));
            } else {
                marks.push(None);
            }
        }
        self.heading_marks = marks;
    }

    fn blocks(&mut self, bs: &[Block], env: &Env) -> R<Vec<Value>> {
        let mut out = Vec::new();
        for b in bs {
            self.block(b, env, &mut out)?;
        }
        Ok(out)
    }

    fn block(&mut self, b: &Block, env: &Env, out: &mut Vec<Value>) -> R<()> {
        match b {
            Block::Heading(level, raw) => {
                let (text, _) = split_heading_id(raw);
                let mark = self.heading_marks.get(self.heading_seq).cloned().flatten();
                self.heading_seq += 1;
                let mut extra = vec![("level", json!(level))];
                if let Some(m) = mark {
                    extra.push(("bookmark", json!(m)));
                }
                self.text_block("heading", extra, &text, "", env, out);
            }
            Block::Html(raw) => self.html_table(raw, out),
            Block::Para(raw) => {
                let style = (env.quote > 0).then(|| ("style", json!("Quote")));
                self.text_block("paragraph", style.into_iter().collect(), raw, "", env, out);
            }
            Block::Code(lines) => self.code(lines, env, out),
            Block::Quote(inner) => {
                let env = Env {
                    quote: env.quote + 1,
                    indent: env.indent,
                };
                for b in inner {
                    self.block(b, &env, out)?;
                }
            }
            Block::List {
                ordered,
                start,
                items,
            } => {
                let id = self.next_list;
                self.next_list += 1;
                self.list(*ordered, *start, items, 0, id, env, out)?;
            }
            Block::Rule => {
                let mut p = Map::new();
                p.insert("type".into(), json!("paragraph"));
                p.insert("runs".into(), json!([{"tab": true, "color": "A6A6A6"}]));
                p.insert(
                    "tabs".into(),
                    json!([{"pos": self.rule_width, "kind": "right", "leader": "underscore"}]),
                );
                p.insert("space_before".into(), json!(6));
                p.insert("space_after".into(), json!(6));
                if self.doc_rtl {
                    p.insert("rtl".into(), json!(false));
                }
                out.push(Value::Object(p));
            }
            Block::Table {
                aligns,
                header,
                rows,
            } => out.push(self.table(aligns, header, rows)),
        }
        Ok(())
    }

    fn code(&mut self, lines: &[String], env: &Env, out: &mut Vec<Value>) {
        let last = lines.len().saturating_sub(1);
        for (i, l) in lines.iter().enumerate() {
            let mut p = Map::new();
            p.insert("type".into(), json!("paragraph"));
            p.insert("text".into(), json!(l.replace('\t', "    ")));
            if self.code_style {
                p.insert("style".into(), json!("Code"));
            } else {
                p.insert("font".into(), json!("Consolas"));
                p.insert("size".into(), json!(10));
                p.insert("shading".into(), json!("F3F3F3"));
                p.insert("space_after".into(), json!(if i == last { 8 } else { 0 }));
                p.insert("space_before".into(), json!(0));
            }
            p.insert("keep_together".into(), json!(true));
            if self.doc_rtl {
                p.insert("rtl".into(), json!(false));
            }
            let mut v = Value::Object(p);
            bump_indent(&mut v, env.indent + 0.2 * env.quote as f64);
            out.push(v);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn list(
        &mut self,
        ordered: bool,
        start: u64,
        items: &[Item],
        level: usize,
        id: u64,
        env: &Env,
        out: &mut Vec<Value>,
    ) -> R<()> {
        for (k, item) in items.iter().enumerate() {
            let mut extra = vec![
                ("ordered", json!(ordered)),
                ("level", json!(level.min(8))),
                ("list", json!(id)),
            ];
            if ordered && k == 0 && start != 1 {
                extra.push(("start", json!(start)));
            }
            let prefix = match item.task {
                Some(true) => "\u{2611} ",
                Some(false) => "\u{2610} ",
                None => "",
            };
            let (head, rest) = match item.blocks.split_first() {
                Some((Block::Para(raw), rest)) => (raw.as_str(), rest),
                _ => ("", item.blocks.as_slice()),
            };
            self.text_block("list_item", extra, head, prefix, env, out);
            let cont = Env {
                quote: env.quote,
                indent: env.indent + 0.5 * (level.min(8) + 1) as f64,
            };
            for b in rest {
                match b {
                    Block::List {
                        ordered: o,
                        start: s,
                        items: nested,
                    } => {
                        let nid = if *o == ordered {
                            id
                        } else {
                            self.next_list += 1;
                            self.next_list - 1
                        };
                        self.list(*o, *s, nested, level + 1, nid, env, out)?;
                    }
                    other => self.block(other, &cont, out)?,
                }
            }
        }
        Ok(())
    }

    /// A paragraph, heading or list item from inline Markdown. A picture in the text becomes an image block
    /// after the text before it; the text after it goes on in a paragraph.
    fn text_block(
        &mut self,
        typ: &str,
        extra: Vec<(&str, Value)>,
        raw: &str,
        prefix: &str,
        env: &Env,
        out: &mut Vec<Value>,
    ) {
        let nodes = parse(raw, self.refs);
        let (r, l) = nodes_letters(&nodes);
        self.rtl_letters += r;
        self.ltr_letters += l;
        let block_rtl = if r + l == 0 { self.doc_rtl } else { r > l };
        let mut pieces = Vec::new();
        if !prefix.is_empty() {
            pieces.push(run_with_text(prefix, &Fmt::default()));
        }
        self.pieces(&nodes, &Fmt::default(), &mut pieces, false);
        let mut parts: Vec<Part> = Vec::new();
        let mut runs = Vec::new();
        for piece in pieces {
            match piece {
                Piece::Run(m) => runs.push(m),
                Piece::Image { alt, src } => {
                    parts.push((std::mem::take(&mut runs), Some((alt, src))))
                }
            }
        }
        parts.push((runs, None));
        let mut first = true;
        for (runs, image) in parts {
            let runs = merge_runs(runs);
            let runs = if block_rtl { tag_latin(runs) } else { runs };
            // A heading or list item is always written; a paragraph only when it has text.
            if !runs.is_empty() || (first && typ != "paragraph") {
                let mut p = Map::new();
                if first {
                    p.insert("type".into(), json!(typ));
                    for (k, v) in &extra {
                        p.insert((*k).into(), v.clone());
                    }
                } else {
                    p.insert("type".into(), json!("paragraph"));
                    if let Some((_, v)) = extra.iter().find(|(k, _)| *k == "style") {
                        p.insert("style".into(), v.clone());
                    }
                }
                set_text(&mut p, runs);
                if block_rtl != self.doc_rtl {
                    p.insert("rtl".into(), json!(block_rtl));
                }
                let mut v = Value::Object(p);
                if v["type"] == "paragraph" {
                    bump_indent(
                        &mut v,
                        env.indent + 0.4 * env.quote.saturating_sub(1) as f64,
                    );
                }
                out.push(v);
                first = false;
            }
            if let Some((alt, src)) = image {
                let name = src
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or("image")
                    .to_string();
                let alt = if alt.trim().is_empty() { name } else { alt };
                out.push(json!({"type": "image", "src": src, "alt": alt}));
                first = false;
            }
        }
    }

    fn table(&mut self, aligns: &[Align], header: &[String], rows: &[Vec<String>]) -> Value {
        let mut all: Vec<Vec<Vec<Node>>> = Vec::new();
        for row in std::iter::once(header).chain(rows.iter().map(Vec::as_slice)) {
            all.push(row.iter().map(|c| parse(c, self.refs)).collect());
        }
        let mut cell_align = Map::new();
        for (row, _) in all.iter().enumerate() {
            for (col, a) in aligns.iter().enumerate() {
                let name = match a {
                    Align::Default => continue,
                    Align::Left => "left",
                    Align::Center => "center",
                    Align::Right => "right",
                };
                cell_align.insert(format!("{row},{col}"), json!(name));
            }
        }
        Value::Object(self.table_value(&all, 1, cell_align, Vec::new(), None))
    }

    /// The `table` block for a grid of parsed cells.
    fn table_value(
        &mut self,
        all: &[Vec<Vec<Node>>],
        header_rows: usize,
        cell_align: Map<String, Value>,
        merges: Vec<Value>,
        caption: Option<String>,
    ) -> Map<String, Value> {
        let (mut r, mut l) = (0, 0);
        for cell in all.iter().flatten() {
            let (cr, cl) = nodes_letters(cell);
            r += cr;
            l += cl;
        }
        self.rtl_letters += r;
        self.ltr_letters += l;
        let table_rtl = if r + l == 0 { self.doc_rtl } else { r > l };
        let mut json_rows = Vec::new();
        for cells in all {
            let mut row = Vec::new();
            for nodes in cells {
                let mut pieces = Vec::new();
                self.pieces(nodes, &Fmt::default(), &mut pieces, true);
                let runs: Vec<Map<String, Value>> = pieces
                    .into_iter()
                    .filter_map(|p| match p {
                        Piece::Run(m) => Some(m),
                        Piece::Image { .. } => None,
                    })
                    .collect();
                let runs = merge_runs(runs);
                let runs = if table_rtl { tag_latin(runs) } else { runs };
                let plain = runs.iter().all(|m| m.len() == 1 && m.contains_key("text"));
                if plain {
                    let s: String = runs
                        .iter()
                        .filter_map(|m| m.get("text").and_then(Value::as_str))
                        .collect();
                    row.push(json!(s));
                } else {
                    // Runs (not blocks) so the table's header, size and alignment settings reach the text.
                    row.push(json!({"runs": runs}));
                }
            }
            json_rows.push(Value::Array(row));
        }
        let mut t = Map::new();
        t.insert("type".into(), json!("table"));
        t.insert("header_rows".into(), json!(header_rows));
        t.insert("borders".into(), json!(true));
        t.insert("widths".into(), json!("auto"));
        t.insert("rows".into(), Value::Array(json_rows));
        if !cell_align.is_empty() {
            t.insert("cell_align".into(), Value::Object(cell_align));
        }
        if !merges.is_empty() {
            t.insert("merges".into(), Value::Array(merges));
        }
        if let Some(c) = caption {
            t.insert("caption".into(), json!(c));
        }
        for (k, v) in &self.table_defaults {
            t.insert(k.clone(), v.clone());
        }
        if table_rtl != self.doc_rtl {
            t.insert("rtl".into(), json!(table_rtl));
        }
        t
    }

    /// An HTML `<table>`: a table block, with `colspan` and `rowspan` as merges.
    fn html_table(&mut self, raw: &str, out: &mut Vec<Value>) {
        let t = html::parse_table(raw);
        for w in &t.warnings {
            self.warn(w.clone());
        }
        let nrows = t.rows.len();
        if nrows == 0 {
            self.warn("an HTML table with no rows was dropped".into());
            return;
        }
        let mut occupied: Vec<Vec<bool>> = vec![Vec::new(); nrows];
        let mut placed: Vec<(usize, usize, usize, usize, &html::HCell)> = Vec::new();
        for (r, row) in t.rows.iter().enumerate() {
            let mut c = 0;
            for cell in row {
                while occupied[r].get(c).copied().unwrap_or(false) {
                    c += 1;
                }
                let rs = cell.rowspan.min(nrows - r);
                for taken in occupied.iter_mut().skip(r).take(rs) {
                    if taken.len() < c + cell.colspan {
                        taken.resize(c + cell.colspan, false);
                    }
                    for slot in taken.iter_mut().skip(c).take(cell.colspan) {
                        *slot = true;
                    }
                }
                placed.push((r, c, rs, cell.colspan, cell));
                c += cell.colspan;
            }
        }
        let ncols = occupied.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let mut grid: Vec<Vec<Vec<Node>>> = vec![vec![Vec::new(); ncols]; nrows];
        let mut merges = Vec::new();
        let mut cell_align = Map::new();
        for (r, c, rs, cs, cell) in placed {
            grid[r][c] = cell.nodes.clone();
            if rs > 1 || cs > 1 {
                merges.push(json!({"from": [r, c], "to": [r + rs - 1, c + cs - 1]}));
            }
            if let Some(a) = cell.align {
                cell_align.insert(format!("{r},{c}"), json!(a));
            }
        }
        let header_rows = t.header_rows.min(nrows);
        let mut v = self.table_value(&grid, header_rows, cell_align, merges, t.caption);
        if header_rows == 0 {
            v.remove("header_rows");
        }
        out.push(Value::Object(v));
    }

    /// Runs and pictures for inline nodes; what cannot be kept is said in a warning.
    fn pieces(&mut self, nodes: &[Node], f: &Fmt, out: &mut Vec<Piece>, in_cell: bool) {
        for n in nodes {
            match n {
                Node::Text(t) => out.push(run_with_text(t, f)),
                Node::Code(t) => {
                    if let Piece::Run(mut m) = run_with_text(t, f) {
                        m.insert("font".into(), json!("Consolas"));
                        m.insert("shading".into(), json!("EEEEEE"));
                        out.push(Piece::Run(m));
                    }
                }
                Node::Em(k) => self.pieces(
                    k,
                    &Fmt {
                        italic: true,
                        ..f.clone()
                    },
                    out,
                    in_cell,
                ),
                Node::Strong(k) => self.pieces(
                    k,
                    &Fmt {
                        bold: true,
                        ..f.clone()
                    },
                    out,
                    in_cell,
                ),
                Node::Strike(k) => self.pieces(
                    k,
                    &Fmt {
                        strike: true,
                        ..f.clone()
                    },
                    out,
                    in_cell,
                ),
                Node::Link(k, url) => {
                    let u = url.trim();
                    let g = if let Some(frag) = u.strip_prefix('#') {
                        let key = frag.to_lowercase();
                        let mark = self
                            .ids
                            .get(&key)
                            .or_else(|| self.ids.get(&slugify(frag)))
                            .cloned();
                        match mark {
                            Some(m) => Fmt {
                                link: Some(format!("#{m}")),
                                ..f.clone()
                            },
                            None => {
                                self.warn(format!(
                                    "link to #{frag}: no heading has that id, so the link is dropped and its text kept"
                                ));
                                f.clone()
                            }
                        }
                    } else if safe_href(u) {
                        Fmt {
                            link: Some(u.to_string()),
                            ..f.clone()
                        }
                    } else {
                        self.warn(format!(
                            "link to \"{}\" is dropped and its text kept (only http, https, mailto and #heading links stay links)",
                            clip(u)
                        ));
                        f.clone()
                    };
                    self.pieces(k, &g, out, in_cell);
                }
                Node::Image(alt, src) => match image_src(src) {
                    Some(s) if !in_cell => out.push(Piece::Image {
                        alt: alt.clone(),
                        src: s,
                    }),
                    Some(_) => {
                        self.warn(format!(
                            "picture \"{}\" in a table cell is not supported; {}",
                            clip(src),
                            kept_alt(alt)
                        ));
                        if !alt.is_empty() {
                            out.push(run_with_text(alt, f));
                        }
                    }
                    None => {
                        self.warn(format!(
                            "picture \"{}\" is a link and links are never downloaded (safe mode); {}. Download the file and use its path, or embed it as a data: URI",
                            clip(src),
                            kept_alt(alt)
                        ));
                        if !alt.is_empty() {
                            out.push(run_with_text(alt, f));
                        }
                    }
                },
                Node::Break => {
                    let mut m = Map::new();
                    m.insert("break".into(), json!("line"));
                    out.push(Piece::Run(m));
                }
                Node::Note(label) => match self.notes.get(label).cloned() {
                    Some((text, formatted)) => {
                        self.used_notes.insert(label.clone());
                        if formatted {
                            self.warn(format!(
                                "footnote [^{label}] keeps its text only; bold, italic and links inside a note are dropped"
                            ));
                        }
                        let mut m = Map::new();
                        m.insert("footnote".into(), json!(text));
                        out.push(Piece::Run(m));
                    }
                    None => {
                        self.warn(format!(
                            "footnote reference [^{label}] has no definition; it stays as text"
                        ));
                        out.push(run_with_text(&format!("[^{label}]"), f));
                    }
                },
                Node::Html(name) => {
                    self.warn(format!(
                        "raw HTML <{name}> is dropped; the text inside it is kept"
                    ));
                }
            }
        }
    }
}

/// Every block of the tree, in document order, including those inside quotes and lists.
fn walk(blocks: &[Block], f: &mut impl FnMut(&Block)) {
    for b in blocks {
        f(b);
        match b {
            Block::Quote(inner) => walk(inner, f),
            Block::List { items, .. } => {
                for it in items {
                    walk(&it.blocks, f);
                }
            }
            _ => {}
        }
    }
}

/// The ids that `](#id)` links in `raw` point to.
fn collect_targets(raw: &str, targets: &mut HashSet<String>) {
    let mut rest = raw;
    while let Some(i) = rest.find("](#") {
        rest = &rest[i + 3..];
        let end = rest.find([')', ' ']).unwrap_or(rest.len());
        targets.insert(rest[..end].to_lowercase());
    }
}

/// `Heading text {#id}`: the text and the id.
fn split_heading_id(raw: &str) -> (String, Option<String>) {
    let t = raw.trim_end();
    if let Some(body) = t.strip_suffix('}') {
        if let Some(i) = body.rfind("{#") {
            let id = &body[i + 2..];
            let ok = !id.is_empty()
                && id
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'));
            if ok && (i == 0 || body[..i].ends_with(char::is_whitespace)) {
                return (body[..i].trim_end().to_string(), Some(id.to_string()));
            }
        }
    }
    (raw.to_string(), None)
}

/// GitHub's heading anchor: lower case, spaces to hyphens, punctuation dropped.
fn slugify(text: &str) -> String {
    let mut s = String::new();
    for c in text.trim().chars() {
        if c.is_alphanumeric() {
            s.extend(c.to_lowercase());
        } else if c == ' ' || c == '-' {
            s.push('-');
        } else if c == '_' {
            s.push('_');
        }
    }
    s
}

/// A Word bookmark name for an anchor id: letters, digits and underscores, at most 40 characters, unique
/// regardless of case.
fn bookmark_name(id: &str, taken: &mut HashSet<String>) -> String {
    let mut name: String = id
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    if !name.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        name.insert(0, '_');
    }
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    let mut cand = cut(&name, 40);
    let mut k = 2;
    while !taken.insert(cand.to_lowercase()) {
        let suffix = format!("_{k}");
        cand = format!("{}{suffix}", cut(&name, 40 - suffix.len()));
        k += 1;
    }
    cand
}

fn clip(s: &str) -> String {
    let t: String = s.chars().take(60).collect();
    if t.len() < s.len() {
        format!("{t}...")
    } else {
        t
    }
}

fn kept_alt(alt: &str) -> String {
    if alt.is_empty() {
        "it had no alt text, so nothing is kept".into()
    } else {
        format!("the alt text \"{}\" is kept instead", clip(alt))
    }
}

/// The width in inches of the text area, from the style's page setup (A4 with 1 inch margins otherwise).
fn text_width(style: &Map<String, Value>) -> f64 {
    let sec = match style.get("sections") {
        Some(Value::Array(a)) => a.first().and_then(Value::as_object),
        Some(Value::Object(o)) => Some(o),
        _ => None,
    };
    let Some(sec) = sec else { return 6.2 };
    let (mut w, mut h) = match sec
        .get("page")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("letter") => (8.5, 11.0),
        Some("legal") => (8.5, 14.0),
        Some("a3") => (11.69, 16.54),
        Some("a5") => (5.83, 8.27),
        _ => (8.27, 11.69),
    };
    if sec.get("orientation").and_then(Value::as_str) == Some("landscape") {
        std::mem::swap(&mut w, &mut h);
    }
    let margin = |k: &str| {
        sec.get("margins")
            .and_then(|m| m.get(k))
            .and_then(Value::as_f64)
            .unwrap_or(1.0)
    };
    (((w - margin("left") - margin("right")) * 100.0).floor() / 100.0 - 0.05).max(1.0)
}

fn nodes_letters(nodes: &[Node]) -> (usize, usize) {
    let (mut r, mut l) = (0, 0);
    for n in nodes {
        let (a, b) = match n {
            Node::Text(t) => count_letters(t),
            Node::Em(k) | Node::Strong(k) | Node::Strike(k) | Node::Link(k, _) => nodes_letters(k),
            Node::Image(alt, _) => count_letters(alt),
            Node::Code(_) | Node::Break | Node::Note(_) | Node::Html(_) => (0, 0),
        };
        r += a;
        l += b;
    }
    (r, l)
}

fn run_with_text(text: &str, f: &Fmt) -> Piece {
    let mut m = Map::new();
    m.insert("text".into(), json!(text));
    if f.bold {
        m.insert("bold".into(), json!(true));
    }
    if f.italic {
        m.insert("italic".into(), json!(true));
    }
    if f.strike {
        m.insert("strike".into(), json!(true));
    }
    if let Some(l) = &f.link {
        m.insert("link".into(), json!(l));
    }
    Piece::Run(m)
}

/// Neighbouring text runs with the same formatting become one run.
fn merge_runs(runs: Vec<Map<String, Value>>) -> Vec<Map<String, Value>> {
    let mut out: Vec<Map<String, Value>> = Vec::new();
    for r in runs {
        if let (Some(last), Some(Value::String(add))) = (out.last_mut(), r.get("text")) {
            if let Some(Value::String(prev)) = last.get("text") {
                let same = last.len() == r.len()
                    && last.iter().all(|(k, v)| k == "text" || r.get(k) == Some(v));
                if same {
                    let joined = format!("{prev}{add}");
                    last.insert("text".into(), json!(joined));
                    continue;
                }
            }
        }
        out.push(r);
    }
    out.retain(|m| m.get("text").is_none_or(|t| t != ""));
    out
}

/// In right-to-left text, put runs of Latin letters and digits in runs of their own tagged `en-US`.
fn tag_latin(runs: Vec<Map<String, Value>>) -> Vec<Map<String, Value>> {
    let mut out = Vec::new();
    for r in runs {
        let text = match r.get("text") {
            Some(Value::String(t)) if !r.contains_key("lang") && !r.contains_key("font") => {
                t.clone()
            }
            _ => {
                out.push(r);
                continue;
            }
        };
        let segs = latin_segments(&text);
        if segs.len() == 1 && !segs[0].1 {
            out.push(r);
            continue;
        }
        for (s, latin) in segs {
            let mut m = r.clone();
            m.insert("text".into(), json!(s));
            if latin {
                m.insert("lang".into(), json!("en-US"));
            }
            out.push(m);
        }
    }
    out
}

fn set_text(p: &mut Map<String, Value>, runs: Vec<Map<String, Value>>) {
    if runs.is_empty() {
        p.insert("text".into(), json!(""));
    } else if runs.len() == 1 && runs[0].len() == 1 && runs[0].contains_key("text") {
        p.insert("text".into(), runs[0]["text"].clone());
    } else {
        p.insert("runs".into(), json!(runs));
    }
}

fn bump_indent(v: &mut Value, by: f64) {
    if by <= 0.0 {
        return;
    }
    if let Value::Object(m) = v {
        let cur = m.get("indent_left").and_then(Value::as_f64).unwrap_or(0.0);
        m.insert(
            "indent_left".into(),
            json!(((cur + by) * 100.0).round() / 100.0),
        );
    }
}

#[cfg(test)]
mod tests;
