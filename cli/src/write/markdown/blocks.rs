//! Block-level Markdown: headings, paragraphs, code, quotes, lists, rules and pipe tables.

use super::inline::{label, Refs};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Align {
    Default,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Block {
    Heading(usize, String),
    Para(String),
    Code(Vec<String>),
    Quote(Vec<Block>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<Item>,
    },
    Rule,
    /// A raw HTML table (`<table>` ... `</table>`).
    Html(String),
    Table {
        aligns: Vec<Align>,
        header: Vec<String>,
        rows: Vec<Vec<String>>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Item {
    /// `Some(done)` for a task list item.
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

/// Lines with tabs in the indentation turned into spaces.
pub(super) fn normalise(src: &str) -> Vec<String> {
    let text = src.strip_prefix('\u{FEFF}').unwrap_or(src);
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(|l| {
            let lead = l.len() - l.trim_start_matches([' ', '\t']).len();
            if l[..lead].contains('\t') {
                let mut col = 0;
                let mut s = String::new();
                for c in l[..lead].chars() {
                    if c == '\t' {
                        let n = 4 - col % 4;
                        s.push_str(&" ".repeat(n));
                        col += n;
                    } else {
                        s.push(' ');
                        col += 1;
                    }
                }
                s.push_str(&l[lead..]);
                s
            } else {
                l.to_string()
            }
        })
        .collect()
}

/// Remove link reference definitions (`[label]: url "title"`) from the lines and collect them.
pub(super) fn take_refs(lines: Vec<String>) -> (Vec<String>, Refs) {
    let mut refs = Refs::new();
    let mut out = Vec::with_capacity(lines.len());
    let mut fence: Option<(char, usize)> = None;
    for l in lines {
        if let Some((c, n)) = fence {
            if closes_fence(&l, c, n) {
                fence = None;
            }
            out.push(l);
            continue;
        }
        if let Some((c, n, _)) = open_fence(&l) {
            fence = Some((c, n));
            out.push(l);
            continue;
        }
        match ref_def(&l) {
            Some((k, url)) => {
                refs.entry(k).or_insert(url);
            }
            None => out.push(l),
        }
    }
    (out, refs)
}

fn ref_def(l: &str) -> Option<(String, String)> {
    if indent(l) > 3 {
        return None;
    }
    let t = l.trim();
    let rest = t.strip_prefix('[')?;
    let close = rest.find("]:")?;
    let key = &rest[..close];
    if key.is_empty() || key.starts_with('^') || key.contains('[') || key.contains(']') {
        return None;
    }
    let after = rest[close + 2..].trim();
    let (url, tail) = if let Some(r) = after.strip_prefix('<') {
        let end = r.find('>')?;
        (&r[..end], r[end + 1..].trim())
    } else {
        match after.split_once(char::is_whitespace) {
            Some((u, t)) => (u, t.trim()),
            None => (after, ""),
        }
    };
    if url.is_empty() {
        return None;
    }
    let titled = ["\"", "'", "("].iter().any(|q| tail.starts_with(q));
    if !tail.is_empty() && !titled {
        return None;
    }
    Some((label(key), url.to_string()))
}

/// Footnote definitions: label to text, in the order they were written.
pub(super) type Notes = Vec<(String, String)>;

/// Remove footnote definitions (`[^1]: text`, with indented continuation lines) from the lines and collect
/// them. Several paragraphs of one note are joined with a space.
pub(super) fn take_notes(lines: Vec<String>) -> (Vec<String>, Notes, Vec<String>) {
    let mut notes: Notes = Vec::new();
    let mut multi: Vec<String> = Vec::new();
    let mut out = Vec::with_capacity(lines.len());
    let mut fence: Option<(char, usize)> = None;
    let mut i = 0;
    while i < lines.len() {
        let l = &lines[i];
        if let Some((c, n)) = fence {
            if closes_fence(l, c, n) {
                fence = None;
            }
            out.push(l.clone());
            i += 1;
            continue;
        }
        if let Some((c, n, _)) = open_fence(l) {
            fence = Some((c, n));
            out.push(l.clone());
            i += 1;
            continue;
        }
        let Some((label, first)) = note_def(l) else {
            out.push(l.clone());
            i += 1;
            continue;
        };
        let mut text = first;
        let mut paragraphs = 1;
        i += 1;
        while i < lines.len() {
            let next = &lines[i];
            if blank(next) {
                // A blank line goes on only when an indented line follows.
                let mut j = i;
                while j < lines.len() && blank(&lines[j]) {
                    j += 1;
                }
                if j < lines.len() && indent(&lines[j]) >= 4 {
                    paragraphs += 1;
                    i = j;
                    continue;
                }
                break;
            }
            if indent(next) >= 2 && note_def(next).is_none() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(next.trim());
                i += 1;
            } else {
                break;
            }
        }
        if paragraphs > 1 {
            multi.push(label.clone());
        }
        if !notes.iter().any(|(k, _)| *k == label) {
            notes.push((label, text.trim().to_string()));
        }
    }
    (out, notes, multi)
}

fn note_def(l: &str) -> Option<(String, String)> {
    if indent(l) > 3 {
        return None;
    }
    let rest = l.trim_start().strip_prefix("[^")?;
    let close = rest.find("]:")?;
    let label = &rest[..close];
    if label.is_empty() || label.contains(char::is_whitespace) || label.contains(['[', ']', '^']) {
        return None;
    }
    Some((label.to_string(), rest[close + 2..].trim().to_string()))
}

/// The raw HTML of a table that starts at `lines[i]`, and the line after it.
fn html_table(lines: &[String], i: usize) -> Option<(String, usize)> {
    let first = &lines[i];
    if indent(first) > 3
        || !first
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("<table")
    {
        return None;
    }
    let mut depth = 0i32;
    let mut raw = String::new();
    let mut j = i;
    while j < lines.len() {
        let l = &lines[j];
        if blank(l) && j > i {
            break;
        }
        let lower = l.to_ascii_lowercase();
        depth += lower.matches("<table").count() as i32;
        depth -= lower.matches("</table").count() as i32;
        raw.push_str(l);
        raw.push('\n');
        j += 1;
        if depth <= 0 {
            break;
        }
    }
    Some((raw, j))
}

pub(super) fn indent(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

fn blank(l: &str) -> bool {
    l.trim().is_empty()
}

fn open_fence(l: &str) -> Option<(char, usize, usize)> {
    let ind = indent(l);
    if ind > 3 {
        return None;
    }
    let t = &l[ind..];
    let c = t.chars().next()?;
    if c != '`' && c != '~' {
        return None;
    }
    let n = t.chars().take_while(|&x| x == c).count();
    if n < 3 || (c == '`' && t[n..].contains('`')) {
        return None;
    }
    Some((c, n, ind))
}

fn closes_fence(l: &str, c: char, n: usize) -> bool {
    if indent(l) > 3 {
        return false;
    }
    let t = l.trim();
    t.len() >= n && t.chars().all(|x| x == c)
}

fn atx(l: &str) -> Option<(usize, String)> {
    let ind = indent(l);
    if ind > 3 {
        return None;
    }
    let t = l[ind..].trim_end();
    let n = t.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&n) {
        return None;
    }
    let rest = &t[n..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let mut text = rest.trim();
    // A closing run of #, if it is set off by a space.
    let stripped = text.trim_end_matches('#');
    if stripped.len() != text.len() && (stripped.is_empty() || stripped.ends_with(' ')) {
        text = stripped.trim_end();
    }
    Some((n, text.to_string()))
}

fn is_rule(l: &str) -> bool {
    if indent(l) > 3 {
        return false;
    }
    let t: String = l.chars().filter(|c| !c.is_whitespace()).collect();
    let Some(c) = t.chars().next() else {
        return false;
    };
    matches!(c, '-' | '*' | '_') && t.len() >= 3 && t.chars().all(|x| x == c)
}

fn setext(l: &str) -> Option<usize> {
    if indent(l) > 3 {
        return None;
    }
    let t = l.trim();
    if t.is_empty() {
        return None;
    }
    if t.chars().all(|c| c == '=') {
        Some(1)
    } else if t.chars().all(|c| c == '-') {
        Some(2)
    } else {
        None
    }
}

fn strip_quote(l: &str) -> Option<String> {
    if indent(l) > 3 {
        return None;
    }
    let t = l.trim_start();
    let r = t.strip_prefix('>')?;
    Some(r.strip_prefix(' ').unwrap_or(r).to_string())
}

#[derive(Debug, Clone, Copy)]
struct Marker {
    ordered: bool,
    delim: char,
    num: u64,
    content_col: usize,
    empty: bool,
}

fn list_marker(l: &str) -> Option<Marker> {
    let ind = indent(l);
    if ind > 3 {
        return None;
    }
    let t = &l[ind..];
    let (ordered, delim, num, w) = match t.chars().next()? {
        c @ ('-' | '+' | '*') => (false, c, 0, 1),
        c if c.is_ascii_digit() => {
            let digits = t.chars().take_while(char::is_ascii_digit).count();
            if digits > 9 {
                return None;
            }
            let d = t[digits..].chars().next()?;
            if d != '.' && d != ')' {
                return None;
            }
            (true, d, t[..digits].parse().ok()?, digits + 1)
        }
        _ => return None,
    };
    let rest = &t[w..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let spaces = rest.len() - rest.trim_start_matches(' ').len();
    let empty = rest.trim().is_empty();
    let content_col = if empty || spaces >= 5 {
        ind + w + 1
    } else {
        ind + w + spaces
    };
    Some(Marker {
        ordered,
        delim,
        num,
        content_col,
        empty,
    })
}

/// Whether the line starts a block that can interrupt a paragraph.
fn interrupts(l: &str) -> bool {
    if blank(l) {
        return true;
    }
    if open_fence(l).is_some()
        || atx(l).is_some()
        || is_rule(l)
        || strip_quote(l).is_some()
        || (indent(l) <= 3 && l.trim_start().to_ascii_lowercase().starts_with("<table"))
    {
        return true;
    }
    matches!(list_marker(l), Some(m) if !m.empty && (!m.ordered || m.num == 1))
}

fn split_row(l: &str) -> Vec<String> {
    let t = l.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut esc = false;
    for c in t.chars() {
        if esc {
            cur.push(c);
            esc = false;
        } else if c == '\\' {
            cur.push(c);
            esc = true;
        } else if c == '|' {
            cells.push(std::mem::take(&mut cur).trim().to_string());
        } else {
            cur.push(c);
        }
    }
    // The text after the last pipe is a cell unless it is empty (a closing pipe).
    if !cur.trim().is_empty() || !t.ends_with('|') {
        cells.push(cur.trim().to_string());
    }
    cells
}

fn delimiter_row(l: &str) -> Option<Vec<Align>> {
    if !l.contains('-') || indent(l) > 3 {
        return None;
    }
    let cells = split_row(l);
    if cells.is_empty() {
        return None;
    }
    cells
        .iter()
        .map(|c| {
            let left = c.starts_with(':');
            let right = c.ends_with(':') && c.len() > 1;
            let core = c.trim_matches(':');
            if core.is_empty() || !core.chars().all(|x| x == '-') {
                return None;
            }
            Some(match (left, right) {
                (true, true) => Align::Center,
                (true, false) => Align::Left,
                (false, true) => Align::Right,
                _ => Align::Default,
            })
        })
        .collect()
}

/// How deep quotes and lists may nest; deeper content is kept as plain text, so a hostile input cannot
/// exhaust the stack.
const MAX_NESTING: usize = 32;

pub(super) fn parse_blocks(lines: &[String]) -> Vec<Block> {
    parse_nested(lines, 0)
}

fn parse_nested(lines: &[String], depth: usize) -> Vec<Block> {
    if depth > MAX_NESTING {
        let text: Vec<&str> = lines
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect();
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![Block::Para(text.join("\n"))]
        };
    }
    let n = lines.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        let line = &lines[i];
        if blank(line) {
            i += 1;
            continue;
        }
        if indent(line) >= 4 {
            let mut code = Vec::new();
            while i < n && (blank(&lines[i]) || indent(&lines[i]) >= 4) {
                code.push(lines[i].get(4..).unwrap_or("").to_string());
                i += 1;
            }
            while code.last().is_some_and(|l| blank(l)) {
                code.pop();
            }
            out.push(Block::Code(code));
            continue;
        }
        if let Some((c, len, ind)) = open_fence(line) {
            i += 1;
            let mut code = Vec::new();
            while i < n && !closes_fence(&lines[i], c, len) {
                let l = &lines[i];
                let strip = indent(l).min(ind);
                code.push(l[strip..].to_string());
                i += 1;
            }
            i += 1; // the closing fence, or past the end
            out.push(Block::Code(code));
            continue;
        }
        if let Some((level, text)) = atx(line) {
            out.push(Block::Heading(level, text));
            i += 1;
            continue;
        }
        if is_rule(line) {
            out.push(Block::Rule);
            i += 1;
            continue;
        }
        if strip_quote(line).is_some() {
            let mut inner: Vec<String> = Vec::new();
            while i < n {
                if let Some(rest) = strip_quote(&lines[i]) {
                    inner.push(rest);
                } else if !blank(&lines[i])
                    && inner.last().is_some_and(|l| !blank(l))
                    && !interrupts(&lines[i])
                {
                    inner.push(lines[i].trim_start().to_string());
                } else {
                    break;
                }
                i += 1;
            }
            out.push(Block::Quote(parse_nested(&inner, depth + 1)));
            continue;
        }
        if let Some(m) = list_marker(line) {
            let (block, next) = parse_list(lines, i, m, depth);
            out.push(block);
            i = next;
            continue;
        }
        if let Some((raw, next)) = html_table(lines, i) {
            out.push(Block::Html(raw));
            i = next;
            continue;
        }
        if i + 1 < n && line.contains('|') {
            if let Some(aligns) = delimiter_row(&lines[i + 1]) {
                let header = split_row(line);
                if header.len() == aligns.len() {
                    let mut rows = Vec::new();
                    let mut j = i + 2;
                    while j < n
                        && !blank(&lines[j])
                        && lines[j].contains('|')
                        && !interrupts(&lines[j])
                    {
                        let mut r = split_row(&lines[j]);
                        r.resize(header.len(), String::new());
                        rows.push(r);
                        j += 1;
                    }
                    out.push(Block::Table {
                        aligns,
                        header,
                        rows,
                    });
                    i = j;
                    continue;
                }
            }
        }
        // A paragraph, or a setext heading.
        let mut text = vec![line.trim_start().to_string()];
        i += 1;
        let mut heading = None;
        while i < n {
            let l = &lines[i];
            if blank(l) {
                break;
            }
            if let Some(level) = setext(l) {
                heading = Some(level);
                i += 1;
                break;
            }
            if interrupts(l) {
                break;
            }
            text.push(l.trim_start().to_string());
            i += 1;
        }
        let joined = text.join("\n");
        out.push(match heading {
            Some(level) => Block::Heading(level, joined.trim().to_string()),
            None => Block::Para(joined.trim_end().to_string()),
        });
    }
    out
}

fn parse_list(lines: &[String], start: usize, first: Marker, depth: usize) -> (Block, usize) {
    let n = lines.len();
    let mut i = start;
    let mut items = Vec::new();
    while let Some(m) = list_marker(&lines[i]) {
        let col = m.content_col;
        let mut item_lines: Vec<String> = vec![lines[i].get(col..).unwrap_or("").to_string()];
        i += 1;
        while i < n {
            let l = &lines[i];
            if blank(l) {
                // Blank lines belong to the item when more of it follows.
                let mut k = i;
                while k < n && blank(&lines[k]) {
                    k += 1;
                }
                if k < n && indent(&lines[k]) >= col {
                    while i < k {
                        item_lines.push(String::new());
                        i += 1;
                    }
                    continue;
                }
                break;
            }
            if indent(l) >= col {
                item_lines.push(l[col..].to_string());
            } else if item_lines.last().is_some_and(|p| !blank(p))
                && list_marker(l).is_none()
                && !interrupts(l)
            {
                item_lines.push(l.trim_start().to_string());
            } else {
                break;
            }
            i += 1;
        }
        let mut blocks = parse_nested(&item_lines, depth + 1);
        let mut task = None;
        if let Some(Block::Para(p)) = blocks.first_mut() {
            for (pre, done) in [("[ ] ", false), ("[x] ", true), ("[X] ", true)] {
                if let Some(rest) = p.strip_prefix(pre) {
                    task = Some(done);
                    *p = rest.to_string();
                    break;
                }
            }
        }
        items.push(Item { task, blocks });
        // A sibling item, after any blank lines?
        let mut k = i;
        while k < n && blank(&lines[k]) {
            k += 1;
        }
        match lines
            .get(k)
            .and_then(|l| list_marker(l).filter(|_| !is_rule(l)))
        {
            Some(next) if next.ordered == first.ordered && next.delim == first.delim => i = k,
            _ => break,
        }
    }
    (
        Block::List {
            ordered: first.ordered,
            start: first.num,
            items,
        },
        i,
    )
}
