//! HTML pages as blocks: headings, paragraphs, lists, tables, links, `<pre>` and `<br>`, with direction
//! from `dir` and `lang`. The tokenizer is html5gum (WHATWG-conformant, no dependencies, no unsafe); the
//! tree is never built: a stack of open elements, bounded by `Limits::max_nesting`, is all the state.
//! Script, style, navigation and hidden elements are dropped. Character references are decoded by the
//! tokenizer.

use crate::error::{self, Result};
use crate::model::{table_with_spans, Block, DocKind, Document, Kind, Page, Seg, Span};
use crate::util::{has_text, safe_url};
use crate::Options;
use html5gum::{Token, Tokenizer};
use std::time::Instant;

/// Elements whose content is never shown.
const SKIPPED: &[&str] = &[
    "script", "style", "noscript", "template", "nav", "svg", "canvas", "iframe", "object", "embed",
    "select", "datalist", "audio", "video", "map",
];
/// Elements without content or an end tag.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
/// Elements that start and end a line of text.
const BLOCKS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "center",
    "dd",
    "details",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "html",
    "li",
    "main",
    "menu",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "ul",
];
const RTL_LANGS: &[&str] = &[
    "ar", "fa", "he", "iw", "ur", "ps", "sd", "ug", "yi", "dv", "ckb",
];
const MAX_SPAN: usize = 1000;
const MAX_COLS: usize = 16_384;

struct Frame {
    name: String,
    /// Effective direction: Some(true) right to left, Some(false) left to right, None undecided.
    dir: Option<bool>,
    href: Option<String>,
    /// List items: the number to show, and whether it was already used by a block.
    label: Option<(bool, String)>,
}

struct Cell {
    text: String,
    colspan: usize,
    rowspan: usize,
    th: bool,
}

#[derive(Default)]
struct Table {
    rows: Vec<Vec<String>>,
    all_th: Vec<bool>,
    header_rows: usize,
    row: Option<Vec<String>>,
    /// Widest row so far, and the cells charged to the limit for this table (rows x width).
    width: usize,
    charged: u64,
    full: bool,
    row_th: bool,
    cell: Option<Cell>,
    /// Rows still covered by a cell above, per column.
    covered: Vec<usize>,
    /// Merged cells so far, in the rows of the table.
    spans: Vec<Span>,
    caption: Option<String>,
    in_caption: bool,
    dir: Option<bool>,
}

struct Walker<'a> {
    opts: &'a Options,
    max_depth: usize,
    stack: Vec<Frame>,
    /// Start tags beyond the depth limit; their end tags are matched by count.
    ghosts: usize,
    /// Index in `stack` of the element whose content is being dropped.
    skip_at: Option<usize>,
    blocks: Vec<Block>,
    run: Vec<Seg>,
    run_pre: bool,
    pre_depth: usize,
    /// Open lists: ordered?, the next number.
    lists: Vec<(bool, i64)>,
    tables: Vec<Table>,
    title: String,
    cells: u64,
    cut_cells: bool,
}

fn attr<'t>(t: &'t html5gum::StartTag<()>, name: &str) -> Option<&'t str> {
    let v = t.attributes.get(name.as_bytes())?;
    std::str::from_utf8(&v.value).ok()
}

fn lower(s: &str) -> String {
    s.trim().to_ascii_lowercase()
}

fn parse_usize(v: Option<&str>, default: usize) -> usize {
    v.and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(default)
        .clamp(1, MAX_SPAN)
}

pub(super) fn read(text: &str, opts: &Options) -> Result<Document> {
    let mut w = Walker {
        opts,
        max_depth: opts.limits.max_nesting.clamp(8, 256),
        stack: Vec::new(),
        ghosts: 0,
        skip_at: None,
        blocks: Vec::new(),
        run: Vec::new(),
        run_pre: false,
        pre_depth: 0,
        lists: Vec::new(),
        tables: Vec::new(),
        title: String::new(),
        cells: 0,
        cut_cells: false,
    };
    let mut emitter = html5gum::DefaultEmitter::<()>::default();
    emitter.naively_switch_states(true);
    let tokens = Tokenizer::new_with_emitter(text, emitter);
    for (n, token) in tokens.enumerate() {
        if n % 4096 == 0 && opts.deadline.is_some_and(|d| Instant::now() > d) {
            return Err(error::timeout());
        }
        let Ok(token) = token;
        match token {
            Token::StartTag(t) => w.start(&t),
            Token::EndTag(t) => w.end(&String::from_utf8_lossy(&t.name).to_ascii_lowercase()),
            Token::String(s) => w.text(&String::from_utf8_lossy(&s.value)),
            _ => {}
        }
    }
    // Close everything still open, innermost first.
    while !w.stack.is_empty() {
        w.pop_one();
    }
    w.flush();
    let mut warnings = Vec::new();
    if w.cut_cells {
        warnings.push(format!(
            "Read only the first {} table cells; the rest were cut off",
            opts.limits.max_cells
        ));
    }
    let title =
        Some(w.title.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty());
    Ok(Document {
        kind: DocKind::Html,
        pages: vec![Page {
            number: 1,
            title,
            blocks: w.blocks,
        }],
        warnings,
    })
}

impl Walker<'_> {
    fn dir(&self) -> Option<bool> {
        self.stack.last().and_then(|f| f.dir)
    }

    fn find(&self, name: &str, stop: &[&str]) -> Option<usize> {
        for (i, f) in self.stack.iter().enumerate().rev() {
            if f.name == name {
                return Some(i);
            }
            if stop.contains(&f.name.as_str()) {
                return None;
            }
        }
        None
    }

    /// Pop frames until the stack is `len` long.
    fn pop_to(&mut self, len: usize) {
        while self.stack.len() > len {
            self.pop_one();
        }
    }

    fn pop_one(&mut self) {
        let Some(top) = self.stack.last() else { return };
        let idx = self.stack.len() - 1;
        if self.skip_at.is_none() {
            let name = top.name.clone();
            self.on_end(&name);
        }
        self.stack.pop();
        if self.skip_at == Some(idx) {
            self.skip_at = None;
        }
    }

    fn start(&mut self, t: &html5gum::StartTag<()>) {
        let name = String::from_utf8_lossy(&t.name).to_ascii_lowercase();
        let void = VOID.contains(&name.as_str());
        if self.skip_at.is_none() {
            self.implied_ends(&name);
        }
        if void {
            if self.skip_at.is_none() {
                if name == "br" {
                    self.line_break();
                } else if name == "hr" {
                    self.flush();
                }
            }
            return;
        }
        if t.self_closing && !matches!(name.as_str(), "td" | "th" | "tr" | "table") {
            // `<div/>` is an open tag in HTML, but `<p/>`-style tag soup is far more often meant empty.
            return;
        }
        if self.stack.len() >= self.max_depth {
            self.ghosts += 1;
            return;
        }
        let parent_dir = self.dir();
        let dir = match attr(t, "dir").map(lower).as_deref() {
            Some("rtl") => Some(true),
            Some("ltr") => Some(false),
            Some("auto") => None,
            _ => match attr(t, "lang").map(lower) {
                Some(l) if RTL_LANGS.contains(&l.split(['-', '_']).next().unwrap_or("")) => {
                    Some(true)
                }
                _ => parent_dir,
            },
        };
        let href = attr(t, "href")
            .and_then(safe_url)
            .filter(|_| name == "a")
            .or_else(|| self.stack.last().and_then(|f| f.href.clone()));
        let hidden = SKIPPED.contains(&name.as_str())
            || t.attributes.contains_key(b"hidden".as_slice())
            || attr(t, "aria-hidden").is_some_and(|v| lower(v) == "true")
            || attr(t, "style").is_some_and(|s| {
                let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
                let s = s.to_ascii_lowercase();
                s.contains("display:none") || s.contains("visibility:hidden")
            });
        let idx = self.stack.len();
        self.stack.push(Frame {
            name: name.clone(),
            dir,
            href,
            label: None,
        });
        if self.skip_at.is_some() {
            return;
        }
        if hidden {
            self.skip_at = Some(idx);
            return;
        }
        self.on_start(&name, t);
    }

    fn end(&mut self, name: &str) {
        if self.ghosts > 0 && !VOID.contains(&name) {
            self.ghosts -= 1;
            return;
        }
        if name == "br" {
            // `</br>` is read as `<br>`.
            if self.skip_at.is_none() {
                self.line_break();
            }
            return;
        }
        let table_part = matches!(
            name,
            "table" | "tr" | "td" | "th" | "thead" | "tbody" | "tfoot" | "caption"
        );
        let stop: &[&str] = if table_part {
            &["table"]
        } else if matches!(name, "li") {
            &["ul", "ol", "table"]
        } else {
            &["td", "th", "caption", "table"]
        };
        if let Some(root) = self.skip_at {
            // Inside dropped content nothing is shown, so an end tag closes its element wherever it is, even
            // past an unclosed cell; but never an element outside the dropped region.
            if let Some(i) = self.find(name, &[]).filter(|i| *i >= root) {
                self.pop_to(i);
            }
            return;
        }
        if let Some(i) = self.find(name, stop) {
            self.pop_to(i);
        }
    }

    /// Elements that an open element of the same family ends (`<li>` after `<li>`, `<td>` after `<td>`).
    fn implied_ends(&mut self, name: &str) {
        let closes_p = BLOCKS.contains(&name)
            || matches!(
                name,
                "table" | "pre" | "hr" | "tr" | "thead" | "tbody" | "tfoot"
            );
        if closes_p {
            if let Some(i) = self.find("p", &["table", "td", "th", "caption", "body", "html"]) {
                self.pop_to(i);
            }
        }
        match name {
            "li" => {
                if let Some(i) = self.find("li", &["ul", "ol", "table", "td", "th"]) {
                    self.pop_to(i);
                }
            }
            "dt" | "dd" => {
                let i = self
                    .find("dt", &["dl", "table"])
                    .or_else(|| self.find("dd", &["dl", "table"]));
                if let Some(i) = i {
                    self.pop_to(i);
                }
            }
            "tr" => {
                if let Some(i) = self.find("tr", &["table"]) {
                    self.pop_to(i);
                }
            }
            "td" | "th" => {
                let i = self
                    .find("td", &["tr", "table"])
                    .or_else(|| self.find("th", &["tr", "table"]));
                if let Some(i) = i {
                    self.pop_to(i);
                }
            }
            "thead" | "tbody" | "tfoot" => {
                if let Some(t) = self.find("table", &[]) {
                    self.pop_to(t + 1);
                }
            }
            _ => {}
        }
    }

    fn on_start(&mut self, name: &str, t: &html5gum::StartTag<()>) {
        match name {
            "pre" => {
                self.flush();
                self.pre_depth += 1;
            }
            "ul" | "ol" => {
                self.flush();
                let start = attr(t, "start")
                    .and_then(|s| s.trim().parse::<i64>().ok())
                    .unwrap_or(1)
                    .clamp(-1_000_000, 1_000_000_000);
                self.lists.push((name == "ol", start));
            }
            "li" => {
                self.flush();
                let (ordered, next) = self.lists.last().copied().unwrap_or((false, 1));
                let n = attr(t, "value")
                    .and_then(|s| s.trim().parse::<i64>().ok())
                    .unwrap_or(next)
                    .clamp(-1_000_000, 1_000_000_000);
                if let Some(l) = self.lists.last_mut() {
                    l.1 = if ordered { n.saturating_add(1) } else { next };
                }
                if let Some(f) = self.stack.last_mut() {
                    f.label = Some((
                        ordered,
                        if ordered {
                            format!("{n}.")
                        } else {
                            String::new()
                        },
                    ));
                }
            }
            "table" => {
                self.flush();
                self.tables.push(Table {
                    dir: self.dir(),
                    ..Table::default()
                });
            }
            "caption" => {
                self.flush();
                if let Some(t) = self.tables.last_mut() {
                    t.in_caption = true;
                }
            }
            "tr" => {
                self.flush();
                if let Some(t) = self.tables.last_mut() {
                    t.row = Some(Vec::new());
                    t.row_th = true;
                }
            }
            "td" | "th" => {
                self.flush();
                let in_row = self.tables.last().is_some_and(|t| t.row.is_some());
                if !in_row {
                    self.start_implicit_row();
                }
                let (colspan, rowspan) = (
                    parse_usize(attr(t, "colspan"), 1),
                    parse_usize(attr(t, "rowspan"), 1),
                );
                if let Some(tb) = self.tables.last_mut() {
                    tb.cell = Some(Cell {
                        text: String::new(),
                        colspan,
                        rowspan,
                        th: name == "th",
                    });
                }
            }
            _ if BLOCKS.contains(&name) => self.flush(),
            _ => {}
        }
    }

    fn start_implicit_row(&mut self) {
        if let Some(t) = self.tables.last_mut() {
            t.row = Some(Vec::new());
            t.row_th = true;
        }
    }

    fn on_end(&mut self, name: &str) {
        match name {
            "title" => {}
            "pre" => {
                self.flush();
                self.pre_depth = self.pre_depth.saturating_sub(1);
            }
            "ul" | "ol" => {
                self.flush();
                self.lists.pop();
            }
            "caption" => {
                self.flush();
                if let Some(t) = self.tables.last_mut() {
                    t.in_caption = false;
                }
            }
            "td" | "th" => {
                self.flush();
                self.end_cell();
            }
            "tr" => {
                self.flush();
                self.end_row();
            }
            "table" => {
                self.flush();
                self.end_table();
            }
            _ if BLOCKS.contains(&name) => self.flush(),
            _ => {}
        }
    }

    fn end_cell(&mut self) {
        let in_head = self.in_thead();
        let Some(t) = self.tables.last_mut() else {
            return;
        };
        let (Some(cell), Some(row)) = (t.cell.take(), t.row.as_mut()) else {
            return;
        };
        if !cell.th && !in_head {
            t.row_th = false;
        }
        if t.full || row.len() >= MAX_COLS {
            return;
        }
        // Columns still covered by a cell from an earlier row come first.
        loop {
            let col = row.len();
            match t.covered.get_mut(col) {
                Some(c) if *c > 0 => {
                    *c -= 1;
                    row.push(String::new());
                }
                _ => break,
            }
        }
        let col = row.len();
        row.push(cell.text);
        let colspan = cell.colspan.clamp(1, MAX_COLS.saturating_sub(col).max(1));
        if colspan * cell.rowspan > 1 {
            t.spans.push(Span {
                row: t.rows.len(),
                col,
                rowspan: cell.rowspan,
                colspan,
            });
        }
        for k in 1..cell.colspan.min(MAX_COLS.saturating_sub(col)) {
            row.push(String::new());
            if cell.rowspan > 1 {
                set_covered(&mut t.covered, col + k, cell.rowspan - 1);
            }
        }
        if cell.rowspan > 1 {
            set_covered(&mut t.covered, col, cell.rowspan - 1);
        }
    }

    fn in_thead(&self) -> bool {
        for f in self.stack.iter().rev() {
            match f.name.as_str() {
                "thead" => return true,
                "table" => return false,
                _ => {}
            }
        }
        false
    }

    fn end_row(&mut self) {
        let in_head = self.in_thead();
        let Some(t) = self.tables.last_mut() else {
            return;
        };
        let Some(mut row) = t.row.take() else { return };
        // Trailing columns covered from above.
        loop {
            let col = row.len();
            match t.covered.get_mut(col) {
                Some(c) if *c > 0 => {
                    *c -= 1;
                    row.push(String::new());
                }
                _ => break,
            }
        }
        if row.is_empty() {
            return;
        }
        // The table pads every row to the widest: charge rows x width to the cell limit.
        let width = t.width.max(row.len());
        let padded = (t.rows.len() as u64 + 1).saturating_mul(width as u64);
        let total = self.cells - t.charged + padded;
        if t.full || total > self.opts.limits.max_cells {
            t.full = true;
            self.cut_cells = true;
            return;
        }
        self.cells = total;
        t.charged = padded;
        t.width = width;
        t.all_th.push(t.row_th);
        t.rows.push(row);
        if in_head {
            t.header_rows = t.rows.len();
        }
    }

    fn end_table(&mut self) {
        let Some(mut t) = self.tables.pop() else {
            return;
        };
        if t.row.is_some() {
            self.tables.push(t);
            self.end_row();
            let Some(back) = self.tables.pop() else {
                return;
            };
            t = back;
        }
        if t.header_rows == 0 {
            // No `<thead>`: the leading rows made only of `<th>` cells are the header.
            t.header_rows = t.all_th.iter().take_while(|th| **th).count();
        }
        let rtl = t.dir;
        if let Some(c) = t
            .caption
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            if self.tables.is_empty() {
                self.blocks.push(Block::text(Kind::Paragraph, c, rtl));
            }
        }
        // A table inside a cell becomes lines of text in that cell.
        if let Some(outer) = self.tables.last_mut().and_then(|o| o.cell.as_mut()) {
            for r in &t.rows {
                if !outer.text.is_empty() {
                    outer.text.push('\n');
                }
                outer.text.push_str(
                    &r.iter()
                        .map(|c| c.replace('\n', " "))
                        .collect::<Vec<_>>()
                        .join(" | "),
                );
            }
            return;
        }
        if !self.tables.is_empty() {
            return;
        }
        if let Some(b) = table_with_spans(t.rows, t.spans, rtl, t.header_rows) {
            self.blocks.push(b);
        }
    }

    fn line_break(&mut self) {
        if let Some(last) = self.run.last_mut() {
            let trimmed = last.0.trim_end_matches(' ').len();
            last.0.truncate(trimmed);
        }
        self.push_text("\n");
    }

    fn text(&mut self, s: &str) {
        if self.skip_at.is_some() {
            return;
        }
        if self.stack.last().is_some_and(|f| f.name == "title") {
            self.title.push_str(s);
            return;
        }
        if self.pre_depth > 0 {
            let s = s.replace("\r\n", "\n").replace('\r', "\n");
            // A newline right after `<pre>` is not part of the text.
            let s = if self.run.is_empty() {
                s.strip_prefix('\n').unwrap_or(&s).to_string()
            } else {
                s
            };
            self.run_pre = true;
            self.push_text(&s);
            return;
        }
        let mut out = String::with_capacity(s.len());
        let mut at_space = self.at_space();
        for c in s.chars() {
            if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c') {
                if !at_space {
                    out.push(' ');
                }
                at_space = true;
            } else {
                out.push(c);
                at_space = false;
            }
        }
        self.push_text(&out);
    }

    /// The run is empty or ends in a space or line break.
    fn at_space(&self) -> bool {
        self.run
            .iter()
            .rev()
            .find(|(t, _)| !t.is_empty())
            .and_then(|(t, _)| t.chars().next_back())
            .is_none_or(|c| c == ' ' || c == '\n')
    }

    fn push_text(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let href = self.stack.last().and_then(|f| f.href.clone());
        match self.run.last_mut() {
            Some((t, h)) if *h == href => t.push_str(s),
            _ => self.run.push((s.to_string(), href)),
        }
    }

    /// End the current line of text: it becomes a block (or part of a table cell or caption).
    fn flush(&mut self) {
        let mut run = std::mem::take(&mut self.run);
        let pre = std::mem::take(&mut self.run_pre);
        if self.skip_at.is_some() || run.is_empty() {
            return;
        }
        // Trim the ends of the run.
        if let Some(first) = run.first_mut() {
            if !pre {
                first.0 = first.0.trim_start_matches([' ', '\n']).to_string();
            } else {
                first.0 = first.0.trim_start_matches('\n').to_string();
            }
        }
        if let Some(last) = run.last_mut() {
            last.0 = last.0.trim_end_matches([' ', '\n', '\t', '\r']).to_string();
        }
        run.retain(|(t, _)| !t.is_empty());
        let text: String = run.iter().map(|(t, _)| t.as_str()).collect();
        if !has_text(&text) {
            return;
        }
        let dir = self.dir();
        let (kind, level, label) = self.run_kind();
        if let Some(t) = self.tables.last_mut() {
            if t.in_caption && t.cell.is_none() {
                let c = t.caption.get_or_insert_with(String::new);
                if !c.is_empty() {
                    c.push(' ');
                }
                c.push_str(&text);
                return;
            }
            if let Some(cell) = t.cell.as_mut() {
                if !cell.text.is_empty() {
                    cell.text.push('\n');
                }
                if kind == Kind::ListItem {
                    match label {
                        Some((true, l)) => {
                            cell.text.push_str(&l);
                            cell.text.push(' ');
                        }
                        Some((false, _)) => cell.text.push_str("- "),
                        None => {}
                    }
                }
                cell.text.push_str(&text);
                return;
            }
            // Text between table tags is layout whitespace and stray text: dropped.
            return;
        }
        let block = match kind {
            Kind::Heading => with_run(Kind::Heading, run, dir).with_level(level),
            Kind::ListItem => match label {
                Some((ordered, l)) => with_run(Kind::ListItem, run, dir).list(
                    self.lists.len().saturating_sub(1) as i64,
                    ordered,
                    Some(l).filter(|l| !l.is_empty()),
                ),
                None => with_run(Kind::Paragraph, run, dir),
            },
            _ => with_run(Kind::Paragraph, run, dir),
        };
        self.blocks.push(block);
    }

    /// What the text since the last line break is: a heading, a list item (taking the item's number the
    /// first time) or a paragraph.
    fn run_kind(&mut self) -> (Kind, i64, Option<(bool, String)>) {
        for f in self.stack.iter_mut().rev() {
            match f.name.as_str() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let level = f.name.get(1..).and_then(|n| n.parse().ok()).unwrap_or(1);
                    return (Kind::Heading, level, None);
                }
                "li" => return (Kind::ListItem, 0, f.label.take()),
                "td" | "th" | "table" => break,
                _ => {}
            }
        }
        (Kind::Paragraph, 0, None)
    }
}

fn with_run(kind: Kind, run: Vec<Seg>, dir: Option<bool>) -> Block {
    Block::from_segs(kind, run, dir)
}

fn set_covered(covered: &mut Vec<usize>, col: usize, rows: usize) {
    if col >= MAX_COLS {
        return;
    }
    if covered.len() <= col {
        covered.resize(col + 1, 0);
    }
    if let Some(c) = covered.get_mut(col) {
        *c = rows;
    }
}
