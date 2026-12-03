//! Simple HTML tables inside Markdown: `<table>`, `<tr>`, `<td>`, `<th>` (with `colspan` and `rowspan`),
//! `<thead>`, `<caption>`, and bold, italic, code, links and line breaks inside a cell. Anything else is
//! dropped with a warning that says so; nothing is silently lost.

use super::inline::{decode_entities, Node};

pub(super) struct HCell {
    pub header: bool,
    pub colspan: usize,
    pub rowspan: usize,
    pub align: Option<&'static str>,
    pub nodes: Vec<Node>,
}

pub(super) struct HTable {
    pub rows: Vec<Vec<HCell>>,
    pub header_rows: usize,
    pub caption: Option<String>,
    pub warnings: Vec<String>,
}

enum Ev {
    Text(String),
    Open(String, Vec<(String, String)>),
    Close(String),
}

/// Tags and text of `raw`; comments are dropped.
fn events(raw: &str) -> Vec<Ev> {
    let ch: Vec<char> = raw.chars().collect();
    let mut out = Vec::new();
    let mut text = String::new();
    let mut i = 0;
    while i < ch.len() {
        if ch[i] != '<' {
            text.push(ch[i]);
            i += 1;
            continue;
        }
        if ch[i..].starts_with(&['<', '!', '-', '-']) {
            // A comment.
            let mut k = i + 4;
            while k + 2 < ch.len() && !(ch[k] == '-' && ch[k + 1] == '-' && ch[k + 2] == '>') {
                k += 1;
            }
            i = (k + 3).min(ch.len());
            continue;
        }
        let closing = ch.get(i + 1) == Some(&'/');
        let name_at = i + 1 + usize::from(closing);
        if !ch.get(name_at).is_some_and(|c| c.is_ascii_alphabetic()) {
            text.push('<');
            i += 1;
            continue;
        }
        // Find the closing `>` outside quotes.
        let mut k = name_at;
        let mut quote: Option<char> = None;
        while k < ch.len() {
            match (quote, ch[k]) {
                (None, '>') => break,
                (None, c @ ('"' | '\'')) => quote = Some(c),
                (Some(q), c) if c == q => quote = None,
                _ => {}
            }
            k += 1;
        }
        if k >= ch.len() {
            // No closing `>` anywhere after this point: the rest is plain text.
            text.extend(&ch[i..]);
            i = ch.len();
            continue;
        }
        if !text.is_empty() {
            out.push(Ev::Text(std::mem::take(&mut text)));
        }
        let inner: String = ch[name_at..k].iter().collect();
        let name_len = inner
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .count();
        let name: String = inner
            .chars()
            .take(name_len)
            .collect::<String>()
            .to_ascii_lowercase();
        let rest: String = inner.chars().skip(name_len).collect();
        if closing {
            out.push(Ev::Close(name));
        } else {
            out.push(Ev::Open(name, attributes(&rest)));
        }
        i = k + 1;
    }
    if !text.is_empty() {
        out.push(Ev::Text(text));
    }
    out
}

fn attributes(s: &str) -> Vec<(String, String)> {
    let ch: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < ch.len() {
        while i < ch.len() && (ch[i].is_whitespace() || ch[i] == '/') {
            i += 1;
        }
        let start = i;
        while i < ch.len() && !ch[i].is_whitespace() && ch[i] != '=' && ch[i] != '/' {
            i += 1;
        }
        if i == start {
            break;
        }
        let name: String = ch[start..i].iter().collect::<String>().to_ascii_lowercase();
        while i < ch.len() && ch[i].is_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if ch.get(i) == Some(&'=') {
            i += 1;
            while i < ch.len() && ch[i].is_whitespace() {
                i += 1;
            }
            match ch.get(i) {
                Some(&q) if q == '"' || q == '\'' => {
                    i += 1;
                    while i < ch.len() && ch[i] != q {
                        value.push(ch[i]);
                        i += 1;
                    }
                    i += 1;
                }
                _ => {
                    while i < ch.len() && !ch[i].is_whitespace() {
                        value.push(ch[i]);
                        i += 1;
                    }
                }
            }
        }
        out.push((name, decode_entities(&value)));
    }
    out
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in decode_entities(s).chars() {
        if c.is_whitespace() && c != '\u{a0}' {
            space = true;
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    if space {
        out.push(' ');
    }
    out
}

/// Most formatting tags kept open at once inside one cell.
const MAX_FRAMES: usize = 32;

/// The cell being filled: finished nodes and the formatting tags still open.
struct Building {
    cell: HCell,
    frames: Vec<(String, Option<String>, Vec<Node>)>,
}

impl Building {
    fn nodes(&mut self) -> &mut Vec<Node> {
        match self.frames.last_mut() {
            Some((_, _, n)) => n,
            None => &mut self.cell.nodes,
        }
    }
    fn push_text(&mut self, t: String) {
        let n = self.nodes();
        match n.last_mut() {
            Some(Node::Text(x)) => x.push_str(&t),
            _ => n.push(Node::Text(t)),
        }
    }
    /// Open a formatting frame; false when too many are already open.
    fn open(&mut self, tag: &str, href: Option<String>) -> bool {
        if self.frames.len() >= MAX_FRAMES {
            return false;
        }
        self.frames.push((tag.to_string(), href, Vec::new()));
        true
    }
    /// Close the innermost frame named `tag` (and any opened inside it).
    fn close(&mut self, tag: &str) {
        let Some(pos) = self.frames.iter().rposition(|(t, _, _)| t == tag) else {
            return;
        };
        while self.frames.len() > pos {
            let Some((t, href, kids)) = self.frames.pop() else {
                break;
            };
            let node = match t.as_str() {
                "b" | "strong" => Node::Strong(kids),
                "i" | "em" | "cite" => Node::Em(kids),
                "s" | "strike" | "del" => Node::Strike(kids),
                "code" => Node::Code(super::inline::plain(&kids)),
                "a" => match href {
                    Some(h) => Node::Link(kids, h),
                    None => {
                        for k in kids {
                            self.nodes().push(k);
                        }
                        continue;
                    }
                },
                _ => {
                    for k in kids {
                        self.nodes().push(k);
                    }
                    continue;
                }
            };
            self.nodes().push(node);
        }
    }
    fn finish(mut self) -> HCell {
        while let Some(t) = self.frames.last().map(|f| f.0.clone()) {
            self.close(&t);
        }
        trim_edges(&mut self.cell.nodes);
        self.cell
    }
}

fn trim_edges(nodes: &mut Vec<Node>) {
    while matches!(nodes.last(), Some(Node::Break)) {
        nodes.pop();
    }
    let lead = nodes
        .iter()
        .take_while(|n| matches!(n, Node::Break))
        .count();
    nodes.drain(..lead);
    if let Some(Node::Text(t)) = nodes.first_mut() {
        *t = t.trim_start().to_string();
    }
    if let Some(Node::Text(t)) = nodes.last_mut() {
        *t = t.trim_end().to_string();
    }
    nodes.retain(|n| !matches!(n, Node::Text(t) if t.is_empty()));
}

fn cell_align(attrs: &[(String, String)]) -> Option<&'static str> {
    let given = attr(attrs, "align")
        .map(str::to_ascii_lowercase)
        .or_else(|| {
            attr(attrs, "style").and_then(|s| {
                let l = s.to_ascii_lowercase();
                let i = l.find("text-align")?;
                let v = l[i + 10..].trim_start().strip_prefix(':')?.trim_start();
                Some(v.split([';', ' ']).next().unwrap_or("").to_string())
            })
        })?;
    match given.as_str() {
        "left" => Some("left"),
        "center" => Some("center"),
        "right" => Some("right"),
        _ => None,
    }
}

pub(super) fn parse_table(raw: &str) -> HTable {
    let mut t = HTable {
        rows: Vec::new(),
        header_rows: 0,
        caption: None,
        warnings: Vec::new(),
    };
    let warn = |t: &mut HTable, m: String| {
        if !t.warnings.contains(&m) {
            t.warnings.push(m);
        }
    };
    let mut in_table = false;
    let mut nested = 0usize;
    let mut in_thead = false;
    let mut in_caption = false;
    let mut caption = String::new();
    let mut row: Option<Vec<HCell>> = None;
    let mut row_in_head = false;
    let mut head_rows = 0usize;
    let mut cell: Option<Building> = None;

    macro_rules! end_cell {
        () => {
            if let Some(b) = cell.take() {
                if let Some(r) = row.as_mut() {
                    r.push(b.finish());
                }
            }
        };
    }
    macro_rules! end_row {
        () => {
            end_cell!();
            if let Some(r) = row.take() {
                if !r.is_empty() {
                    if row_in_head && head_rows == t.rows.len() {
                        head_rows += 1;
                    }
                    t.rows.push(r);
                }
            }
        };
    }

    for ev in events(raw) {
        match ev {
            Ev::Open(name, attrs) => {
                if name == "table" {
                    if in_table {
                        nested += 1;
                        if nested == 1 {
                            warn(
                                &mut t,
                                "a table inside a table cell is not supported; its text is kept in the cell as plain text".into(),
                            );
                        }
                        if let Some(b) = cell.as_mut() {
                            b.push_text(" ".into());
                        }
                    }
                    in_table = true;
                    continue;
                }
                if !in_table {
                    continue;
                }
                if nested > 0 {
                    if matches!(name.as_str(), "td" | "th" | "tr") {
                        if let Some(b) = cell.as_mut() {
                            b.push_text(" ".into());
                        }
                    }
                    continue;
                }
                match name.as_str() {
                    "thead" => in_thead = true,
                    "tbody" | "tfoot" | "colgroup" | "col" => {}
                    "caption" => in_caption = true,
                    "tr" => {
                        end_row!();
                        row = Some(Vec::new());
                        row_in_head = in_thead;
                    }
                    "td" | "th" => {
                        end_cell!();
                        if row.is_none() {
                            row = Some(Vec::new());
                            row_in_head = in_thead;
                        }
                        let num = |k: &str, max: usize| {
                            attr(&attrs, k)
                                .and_then(|v| v.trim().parse::<usize>().ok())
                                .map_or(1, |n| n.clamp(1, max))
                        };
                        cell = Some(Building {
                            cell: HCell {
                                header: name == "th",
                                colspan: num("colspan", 63),
                                rowspan: num("rowspan", 1000),
                                align: cell_align(&attrs),
                                nodes: Vec::new(),
                            },
                            frames: Vec::new(),
                        });
                    }
                    other => {
                        let Some(b) = cell.as_mut() else {
                            if !in_caption {
                                warn(
                                    &mut t,
                                    format!("raw HTML <{other}> outside a table cell is dropped"),
                                );
                            }
                            continue;
                        };
                        let mut too_deep = false;
                        match other {
                            "b" | "strong" | "i" | "em" | "cite" | "s" | "strike" | "del" => {
                                too_deep = !b.open(other, None)
                            }
                            "a" => {
                                let href = attr(&attrs, "href").map(str::to_string);
                                too_deep = !b.open("a", href);
                            }
                            "code" | "kbd" | "samp" | "tt" => too_deep = !b.open("code", None),
                            "br" => b.nodes().push(Node::Break),
                            "p" | "div" => {
                                if !matches!(b.nodes().last(), None | Some(Node::Break)) {
                                    b.nodes().push(Node::Break);
                                }
                            }
                            "ul" | "ol" => {}
                            "li" => {
                                if !matches!(b.nodes().last(), None | Some(Node::Break)) {
                                    b.nodes().push(Node::Break);
                                }
                                b.push_text("\u{2022} ".into());
                            }
                            "span" | "u" | "small" | "mark" | "font" | "abbr" | "sup" | "sub"
                            | "img" => {
                                let what = match other {
                                    "img" => format!(
                                        "<img> in a table cell is dropped (pictures are not supported in cells){}",
                                        match attr(&attrs, "alt") {
                                            Some(a) if !a.is_empty() => "; its alt text is kept",
                                            _ => "",
                                        }
                                    ),
                                    _ => format!("raw HTML <{other}> in a table cell is dropped; its text is kept"),
                                };
                                if other == "img" {
                                    if let Some(a) = attr(&attrs, "alt").filter(|a| !a.is_empty()) {
                                        b.push_text(a.to_string());
                                    }
                                }
                                warn(&mut t, what);
                            }
                            _ => warn(
                                &mut t,
                                format!("raw HTML <{other}> in a table cell is dropped; its text is kept"),
                            ),
                        }
                        if too_deep {
                            warn(
                                &mut t,
                                format!("formatting tags nested more than {MAX_FRAMES} deep in a table cell; the extra <{other}> tags are ignored"),
                            );
                        }
                    }
                }
            }
            Ev::Close(name) => {
                if !in_table {
                    continue;
                }
                if name == "table" {
                    if nested > 0 {
                        nested -= 1;
                        continue;
                    }
                    end_row!();
                    in_table = false;
                    continue;
                }
                if nested > 0 {
                    continue;
                }
                match name.as_str() {
                    "thead" => {
                        end_row!();
                        in_thead = false;
                    }
                    "caption" => in_caption = false,
                    "tr" => {
                        end_row!();
                    }
                    "td" | "th" => {
                        end_cell!();
                    }
                    other => {
                        if let Some(b) = cell.as_mut() {
                            let tag = match other {
                                "kbd" | "samp" | "tt" => "code",
                                o => o,
                            };
                            b.close(tag);
                            if matches!(other, "p" | "div")
                                && !matches!(b.nodes().last(), None | Some(Node::Break))
                            {
                                b.nodes().push(Node::Break);
                            }
                        }
                    }
                }
            }
            Ev::Text(s) => {
                if !in_table {
                    continue;
                }
                if in_caption {
                    caption.push_str(&collapse(&s));
                } else if let Some(b) = cell.as_mut() {
                    let c = collapse(&s);
                    if !c.is_empty() {
                        b.push_text(c);
                    }
                }
            }
        }
    }
    end_row!();
    if in_table {
        warn(
            &mut t,
            "a <table> is not closed before the next blank line; the HTML block ends there and the rest is read as Markdown".into(),
        );
    }
    let c = caption.trim().to_string();
    t.caption = (!c.is_empty()).then_some(c);
    t.header_rows = if head_rows > 0 {
        head_rows
    } else {
        t.rows
            .iter()
            .take_while(|r| !r.is_empty() && r.iter().all(|c| c.header))
            .count()
    };
    t
}
