//! Blocks from an HTML altChunk (HTML that Word shows inline): headings, paragraphs, list items, tables.

use crate::model::{table, Block, Kind};
use crate::util::{is_space, strip};

struct State {
    blocks: Vec<Block>,
    buf: String,
    kind: (Kind, i64),
    skip: usize,
    table: Option<Vec<Vec<String>>>,
    row: Option<Vec<String>>,
    cell: Option<String>,
    list_depth: i64,
}

fn collapse_ws(s: &str, keep_newlines: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_ws = false;
    for c in s.chars() {
        let ws = if keep_newlines {
            matches!(c, ' ' | '\t' | '\r' | '\x0c' | '\x0b')
        } else {
            is_space(c)
        };
        if ws {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
        } else {
            out.push(c);
            in_ws = false;
        }
    }
    out
}

impl State {
    fn flush(&mut self) {
        let t = collapse_ws(&std::mem::take(&mut self.buf), false);
        let t = strip(&t);
        if !t.is_empty() {
            let b = match self.kind {
                (Kind::Heading, level) => Block::text(Kind::Heading, t, None).with_level(level),
                (Kind::ListItem, _) => Block::text(Kind::ListItem, t, None).list(
                    (self.list_depth - 1).max(0),
                    false,
                    None,
                ),
                _ => Block::text(Kind::Paragraph, t, None),
            };
            self.blocks.push(b);
        }
        self.kind = (Kind::Paragraph, 0);
    }

    fn start(&mut self, tag: &str) {
        match tag {
            "script" | "style" | "head" | "title" => self.skip += 1,
            "table" => {
                self.flush();
                self.table = Some(Vec::new());
            }
            "tr" if self.table.is_some() => self.row = Some(Vec::new()),
            "td" | "th" if self.row.is_some() => self.cell = Some(String::new()),
            "br" => match &mut self.cell {
                Some(c) => c.push('\n'),
                None => self.buf.push(' '),
            },
            "ul" | "ol" => {
                self.flush();
                self.list_depth += 1;
            }
            "p" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if self.cell.is_none() => {
                self.flush();
                if tag == "li" {
                    self.kind = (Kind::ListItem, 0);
                } else if let Some(level) = tag.strip_prefix('h') {
                    self.kind = (Kind::Heading, level.parse().unwrap_or(1));
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: &str) {
        match tag {
            "script" | "style" | "head" | "title" => self.skip = self.skip.saturating_sub(1),
            "td" | "th" if self.cell.is_some() && self.row.is_some() => {
                if let (Some(c), Some(row)) = (self.cell.take(), self.row.as_mut()) {
                    row.push(strip(&collapse_ws(&c, true)).to_string());
                }
            }
            "tr" if self.row.is_some() && self.table.is_some() => {
                if let (Some(r), Some(table)) = (self.row.take(), self.table.as_mut()) {
                    table.push(r);
                }
            }
            "table" if self.table.is_some() => {
                if let Some(t) = self.table.take().and_then(|rows| table(rows, None, 1)) {
                    self.blocks.push(t);
                }
            }
            "ul" | "ol" => {
                self.flush();
                self.list_depth = (self.list_depth - 1).max(0);
            }
            "p" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if self.cell.is_none() => {
                self.flush()
            }
            _ => {}
        }
    }

    fn data(&mut self, d: &str) {
        if self.skip > 0 {
            return;
        }
        match &mut self.cell {
            Some(c) => c.push_str(d),
            None => self.buf.push_str(d),
        }
    }
}

/// A forgiving HTML tokenizer: tags, text with character references, comments; script/style bodies skipped.
pub fn html_blocks(src: &str) -> Vec<Block> {
    let mut st = State {
        blocks: Vec::new(),
        buf: String::new(),
        kind: (Kind::Paragraph, 0),
        skip: 0,
        table: None,
        row: None,
        cell: None,
        list_depth: 0,
    };
    let b = src.as_bytes();
    let mut i = 0;
    let mut text_start = 0;
    while let Some(&byte) = b.get(i) {
        if byte != b'<' {
            i += 1;
            continue;
        }
        if text_start < i {
            st.data(&html_escape::decode_html_entities(
                src.get(text_start..i).unwrap_or_default(),
            ));
        }
        let rest = src.get(i..).unwrap_or_default();
        if rest.starts_with("<!--") {
            i += rest.find("-->").map(|e| e + 3).unwrap_or(rest.len());
            text_start = i;
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            i += rest.find('>').map(|e| e + 1).unwrap_or(rest.len());
            text_start = i;
            continue;
        }
        let closing = rest.starts_with("</");
        let name_start = if closing { 2 } else { 1 };
        let name: String = rest
            .get(name_start..)
            .unwrap_or_default()
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        if name.is_empty() {
            // Not a tag: literal '<'.
            st.data("<");
            i += 1;
            text_start = i;
            continue;
        }
        let end = rest.find('>').map(|e| e + 1).unwrap_or(rest.len());
        let self_closing = rest.get(..end).unwrap_or(rest).ends_with("/>");
        i += end;
        text_start = i;
        if closing {
            st.end(&name);
        } else {
            st.start(&name);
            if self_closing {
                st.end(&name);
            } else if name == "script" || name == "style" {
                // Raw text until the closing tag.
                let close = format!("</{name}");
                let rest = src.as_bytes().get(i..).unwrap_or_default();
                let stop = rest
                    .windows(close.len())
                    .position(|w| w.eq_ignore_ascii_case(close.as_bytes()))
                    .unwrap_or(rest.len());
                i += stop;
                text_start = i;
            }
        }
    }
    if text_start < b.len() {
        st.data(&html_escape::decode_html_entities(
            src.get(text_start..).unwrap_or_default(),
        ));
    }
    st.flush();
    st.blocks
}
