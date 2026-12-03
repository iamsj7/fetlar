//! Markdown and plain-text rendering of blocks.

use crate::model::{Block, Extra, Kind};
use crate::normalize::{apply, apply_cow, Normalize};
use crate::render_marks;
use crate::util::{has_text, is_digit, is_space, rstrip, strip};
use std::ops::{Deref, DerefMut};

/// Rendered text as it is produced: kept in a `String` (the `to_markdown` and `to_text` functions), or written
/// to a writer in chunks of about [`CHUNK`] bytes, so that a large document never needs its whole output in
/// memory. The renderers push into it as into a `String` and call [`Out::spill`] where a chunk may end.
pub(crate) struct Out<'w> {
    buf: String,
    sink: Option<&'w mut dyn std::io::Write>,
    /// Bytes already handed to the writer.
    written: usize,
    err: Option<std::io::Error>,
}

/// Bytes kept before they are handed to the writer.
const CHUNK: usize = 256 * 1024;

impl Out<'static> {
    /// Everything kept in memory.
    pub(crate) fn string() -> Out<'static> {
        Out {
            buf: String::new(),
            sink: None,
            written: 0,
            err: None,
        }
    }
}

impl<'w> Out<'w> {
    /// Written to `w` as it is produced.
    pub(crate) fn writer(w: &'w mut dyn std::io::Write) -> Out<'w> {
        Out {
            buf: String::with_capacity(CHUNK),
            sink: Some(w),
            written: 0,
            err: None,
        }
    }

    /// Everything produced so far, written or not.
    pub(crate) fn len(&self) -> usize {
        self.written + self.buf.len()
    }

    /// Hand the text so far to the writer once a chunk is full (nothing for a `String`).
    #[inline]
    pub(crate) fn spill(&mut self) {
        if self.buf.len() >= CHUNK {
            self.drain();
        }
    }

    fn drain(&mut self) {
        if let Some(w) = self.sink.as_mut() {
            if self.err.is_none() {
                if let Err(e) = w.write_all(self.buf.as_bytes()) {
                    self.err = Some(e);
                }
            }
            self.written += self.buf.len();
            self.buf.clear();
        }
    }

    /// The text (for a `String`), or the rest written and the first write error.
    pub(crate) fn finish(mut self) -> std::io::Result<String> {
        self.drain();
        match self.err {
            Some(e) => Err(e),
            None => Ok(self.buf),
        }
    }
}

impl Deref for Out<'_> {
    type Target = String;
    fn deref(&self) -> &String {
        &self.buf
    }
}

impl DerefMut for Out<'_> {
    fn deref_mut(&mut self) -> &mut String {
        &mut self.buf
    }
}

/// How tables are written in markdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MdTables {
    /// Pipe tables, HTML for right-to-left tables (pipe tables cannot carry direction) and for tables with merged
    /// cells (pipe tables cannot span cells).
    #[default]
    Auto,
    Pipe,
    Html,
}

fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Escape a line start that markdown would read as a heading, quote, list item or setext underline.
fn md_line(line: &str) -> String {
    let lead: usize = line
        .chars()
        .take_while(|c| is_space(*c))
        .map(char::len_utf8)
        .sum();
    let rest = line.get(lead..).unwrap_or_default();
    let mut chars = rest.chars();
    let needs = match chars.next() {
        Some('#' | '>' | '+' | '=') => true,
        // "- item", a lone "-", and a run of dashes ("---", "- - -": a thematic break, or a setext underline
        // that would turn the line above into a heading).
        Some('-') => {
            chars.next().is_none_or(is_space) || rest.chars().all(|c| c == '-' || is_space(c))
        }
        // Only ASCII digits start a CommonMark ordered list: "٣. نص" needs no escape. "1." alone is an
        // (empty) list item too.
        Some(c) if c.is_ascii_digit() => {
            let after: String = rest
                .chars()
                .skip_while(char::is_ascii_digit)
                .take(2)
                .collect();
            let mut a = after.chars();
            matches!(a.next(), Some('.' | ')')) && a.next().is_none_or(is_space)
        }
        _ => false,
    };
    if needs {
        format!("{}\\{}", line.get(..lead).unwrap_or_default(), rest)
    } else {
        line.to_string()
    }
}

/// Inline Markdown of a block: escaped text and links, tabs as spaces, before line-start escapes.
fn inline_segs(b: &Block, norm: Normalize, emphasis: bool) -> String {
    if !b.marks.is_empty() {
        let s = render_marks::marked(
            &b.text,
            b.segs.as_deref(),
            &b.marks,
            norm,
            emphasis,
            "\n",
            &esc,
            false,
        );
        return s.replace('\t', " ");
    }
    let s = match &b.segs {
        Some(segs) => {
            let mut s = String::new();
            for (text, url) in segs {
                let t = if text.is_empty() {
                    String::new()
                } else {
                    esc(&apply(norm, text))
                };
                match url {
                    Some(u) if has_text(&t) => s.push_str(&format!("[{t}]({u})")),
                    _ => s.push_str(&t),
                }
            }
            s
        }
        None => esc(&apply(norm, &b.text)),
    };
    s.replace('\t', " ")
}

fn inline_md(b: &Block, norm: Normalize) -> String {
    let s = inline_segs(b, norm, true);
    let lines: Vec<String> = s.split('\n').map(|l| md_line(rstrip(l))).collect();
    lines.join("\n").trim_matches('\n').to_string()
}

/// Heading text on one line. After `## ` nothing can start a list, quote or another heading,
/// so the line-start escapes of `md_line` are not needed ("1. Delivery" stays as written).
/// Only a trailing run of `#` would be read as a closing sequence and dropped, so it is escaped.
fn heading_md(b: &Block, norm: Normalize) -> String {
    let s = inline_segs(b, norm, false);
    let mut s = s
        .split('\n')
        .map(|l| l.trim_matches(is_space))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let hashes = s.len() - s.trim_end_matches('#').len();
    if hashes > 0 {
        let start = s.len() - hashes;
        if start == 0 || s[..start].ends_with(is_space) {
            s.insert(start, '\\');
        }
    }
    s
}

/// Text on one line: every control character and line separator becomes a space.
fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

fn html_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

/// A cell with marks (fill, colour, comments, marked text) as Markdown or, in an HTML table, as HTML: its text
/// with the marks around it and the markers after it. None when the cell has no marks.
fn marked_cell(b: &Block, i: usize, j: usize, norm: Normalize, html: bool) -> Option<String> {
    let k = b
        .cell_marks
        .binary_search_by_key(&(i, j), |m| (m.row, m.col))
        .ok()?;
    let cm = b.cell_marks.get(k)?;
    let raw = b.rows.as_ref()?.get(i)?.get(j)?;
    let esc_cell: &dyn Fn(&str) -> String = if html { &html_esc } else { &esc };
    let mut s = render_marks::marked(raw, None, cm.marks(), norm, true, "<br>", esc_cell, html);
    if let Some(l) = cm.link().filter(|_| has_text(raw)) {
        s = if html {
            format!(
                "<a href=\"{}\">{s}</a>",
                html_esc(&crate::marks::clean_url(l))
            )
        } else {
            format!("[{s}]({})", crate::marks::clean_url(l))
        };
    }
    s.push_str(&render_marks::cell_markers(cm, html));
    let s = s.replace('\t', " ");
    Some(strip(&s).to_string())
}

fn cell_html_into(out: &mut String, c: &str) {
    if !has_text(c) {
        return;
    }
    for ch in c.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            '\n' => out.push_str("<br>"),
            _ => out.push(ch),
        }
    }
}

/// A pipe-table cell: markdown-escaped, line breaks as `<br>`, tabs as spaces (into `buf`, trimmed).
fn md_cell<'b>(buf: &'b mut String, c: &str) -> &'b str {
    buf.clear();
    if !has_text(c) {
        return buf;
    }
    for ch in c.chars() {
        match ch {
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' => {
                buf.push('\\');
                buf.push(ch);
            }
            '\n' => buf.push_str("<br>"),
            '\t' => buf.push(' '),
            _ => buf.push(ch),
        }
    }
    strip(buf)
}

/// A table (or chart data) in markdown, appended to `out`. Nothing is written for a table without rows.
fn table_md_into(out: &mut Out, b: &Block, norm: Normalize, md_tables: MdTables) {
    // Cells are normalised as they are written: the table is not copied.
    let rows: &[Vec<String>] = b.rows.as_deref().unwrap_or_default();
    let Some((head, body)) = rows.split_first() else {
        return;
    };
    let use_html = md_tables == MdTables::Html
        || (md_tables == MdTables::Auto && (b.rtl || !b.spans.is_empty()));
    if use_html {
        let hr = b.header_rows.min(rows.len());
        let (head_rows, body_rows) = rows.split_at_checked(hr).unwrap_or((rows, &[]));
        out.push_str(if b.rtl {
            "<table dir=\"rtl\">"
        } else {
            "<table dir=\"ltr\">"
        });
        let cells = b.cell_spans(true);
        let row = |out: &mut Out, i: usize, r: &[String], tag: &str| {
            out.push_str("\n<tr>");
            for (j, c) in r.iter().enumerate() {
                let (rs, cs) = match cells.get(i).and_then(|row| row.get(j)) {
                    Some(Some(span)) => *span,
                    Some(None) => continue,
                    None => (1, 1),
                };
                out.push('<');
                out.push_str(tag);
                if rs > 1 {
                    out.push_str(&format!(" rowspan=\"{rs}\""));
                }
                if cs > 1 {
                    out.push_str(&format!(" colspan=\"{cs}\""));
                }
                out.push('>');
                match marked_cell(b, i, j, norm, true) {
                    Some(s) => out.push_str(&s),
                    None => cell_html_into(out, &apply_cow(norm, c)),
                }
                out.push_str("</");
                out.push_str(tag);
                out.push('>');
            }
            out.push_str("</tr>");
            out.spill();
        };
        if hr > 0 {
            out.push_str("\n<thead>");
            for (i, r) in head_rows.iter().enumerate() {
                row(out, i, r, "th");
            }
            out.push_str("\n</thead>");
        }
        out.push_str("\n<tbody>");
        for (i, r) in body_rows.iter().enumerate() {
            row(out, hr + i, r, "td");
        }
        out.push_str("\n</tbody>\n</table>");
        return;
    }
    let mut buf = String::new();
    let mut row = |out: &mut Out, at: usize, r: &[String]| {
        out.push_str("| ");
        for (j, c) in r.iter().enumerate() {
            if j > 0 {
                out.push_str(" | ");
            }
            match marked_cell(b, at, j, norm, false) {
                Some(s) => out.push_str(&s),
                None => out.push_str(md_cell(&mut buf, &apply_cow(norm, c))),
            }
        }
        out.push_str(" |");
        out.spill();
    };
    row(out, 0, head);
    out.push_str("\n|");
    for (i, _) in head.iter().enumerate() {
        let right = b.right_cols.get(i).copied().unwrap_or(false);
        out.push_str(if right { "---:|" } else { "---|" });
    }
    for (i, r) in body.iter().enumerate() {
        out.push('\n');
        row(out, i + 1, r);
    }
}

/// "12." or "3)" (a label markdown can show as an ordered list number).
fn numeric_label(label: &str) -> bool {
    let digits = label.chars().take_while(|c| is_digit(*c)).count();
    let rest: Vec<char> = label.chars().skip(digits).collect();
    (1..=9).contains(&digits) && matches!(rest.as_slice(), ['.' | ')'])
}

/// Markdown for a page's blocks. `image_md` renders image blocks (None: they are left out).
pub fn markdown(
    blocks: &[Block],
    norm: Normalize,
    md_tables: MdTables,
    image_md: Option<&dyn Fn(&Block) -> String>,
) -> String {
    let mut out = Out::string();
    render_marks::reset_budget();
    markdown_into(&mut out, blocks, norm, md_tables, image_md);
    out.finish().unwrap_or_default()
}

/// [`markdown`], appended to `out` (tables are written in place rather than built and copied).
pub(crate) fn markdown_into(
    out: &mut Out,
    blocks: &[Block],
    norm: Normalize,
    md_tables: MdTables,
    image_md: Option<&dyn Fn(&Block) -> String>,
) {
    let start = out.len();
    let mut prev_list = false;
    for b in blocks {
        let is_list = b.kind == Kind::ListItem;
        let sep = if is_list && prev_list { "\n" } else { "\n\n" };
        let s = match b.kind {
            Kind::Heading => {
                let level = b.level.filter(|l| *l != 0).unwrap_or(1).clamp(1, 6) as usize;
                format!("{} {}", "#".repeat(level), heading_md(b, norm))
            }
            Kind::ListItem => {
                let indent = "  ".repeat(b.level.unwrap_or(0).clamp(0, 8) as usize);
                let body = inline_md(b, norm).replace('\n', &format!("\n{indent}  "));
                match b.label.as_deref().filter(|l| !l.is_empty()) {
                    Some(l) if numeric_label(l) => format!("{indent}{l} {body}"),
                    Some(l) => format!("{indent}- {} {body}", esc(l)),
                    None => format!("{indent}- {body}"),
                }
            }
            Kind::Table | Kind::Chart => {
                // Written straight into `out`: a table is shown when it has rows, a chart title always.
                let caption = chart_caption(b, &|t| esc(&one_line(&apply(norm, t))));
                if caption.is_none() && b.rows.iter().flatten().next().is_none() {
                    continue;
                }
                if out.len() > start {
                    out.push_str(sep);
                }
                if let Some(caption) = caption {
                    out.push_str("**");
                    out.push_str(&caption);
                    out.push_str("**\n\n");
                }
                table_md_into(out, b, norm, md_tables);
                for l in timeline_lines(b, &|t| esc(&one_line(&apply(norm, t)))) {
                    out.push_str("\n\n");
                    out.push_str(&l);
                }
                prev_list = is_list;
                out.spill();
                continue;
            }
            Kind::Image => {
                let s = image_md.map(|f| f(b)).unwrap_or_default();
                match &b.alt {
                    Some(alt) if !has_text(&s) => format!(
                        "![{}]({})",
                        one_line(alt).replace('\\', "\\\\").replace(']', "\\]"),
                        b.image.as_deref().unwrap_or("")
                    ),
                    _ => s,
                }
            }
            // The watermark's words in square brackets, as the block's text says (not escaped as a link).
            Kind::Header if matches!(b.extra.as_deref(), Some(Extra::Watermark { .. })) => {
                match b.extra.as_deref() {
                    Some(Extra::Watermark { text, .. }) => {
                        format!("[watermark: {}]", esc(&apply(norm, &one_line(text))))
                    }
                    _ => String::new(),
                }
            }
            // From the graph, not from `b.text`: the file's words are escaped, the symbols stay literal.
            Kind::Diagram => match &b.diagram {
                Some(d) => crate::diagram::render::lines_with(d, b.rtl, &|t| {
                    esc(&one_line(&apply(norm, t)))
                })
                .join("\n"),
                None => inline_md(b, norm),
            },
            Kind::Note => inline_md(b, norm)
                .split('\n')
                .map(|l| format!("> {l}"))
                .collect::<Vec<_>>()
                .join("\n"),
            Kind::Footnote => format!(
                "[^{}]: {}",
                b.label.as_deref().unwrap_or("None"),
                inline_md(b, norm).replace('\n', " ")
            ),
            _ => inline_md(b, norm),
        };
        if !has_text(&s) {
            continue;
        }
        if out.len() > start {
            out.push_str(sep);
        }
        out.push_str(&s);
        prev_list = is_list;
        out.spill();
    }
}

/// The blocks with each cell's formula after its value (`3 ⟨=SUM(A1:B1)⟩`), when `on` and a block has any.
pub(crate) fn with_formulas(blocks: &[Block], on: bool) -> std::borrow::Cow<'_, [Block]> {
    if !on || !blocks.iter().any(|b| !b.formulas.is_empty()) {
        return std::borrow::Cow::Borrowed(blocks);
    }
    std::borrow::Cow::Owned(
        blocks
            .iter()
            .map(|b| {
                let mut b = b.clone();
                if let Some(rows) = b.rows.as_mut() {
                    for f in &b.formulas {
                        if let Some(c) = rows.get_mut(f.row).and_then(|r| r.get_mut(f.col)) {
                            if !c.is_empty() {
                                c.push(' ');
                            }
                            c.push_str(&format!("⟨{}⟩", one_line(&f.formula)));
                        }
                    }
                }
                b
            })
            .collect(),
    )
}

/// One caption line for a chart: `Chart (scatter): Title \u{2014} x: Axis, y: Axis`.
/// Parts that are not known are left out; nothing for a non-chart, a Gantt chart
/// (which keeps only its bare title) or a chart with no title, no axes and no known type. `f` prepares each piece of text.
fn chart_caption(b: &Block, f: &dyn Fn(&str) -> String) -> Option<String> {
    if b.kind != Kind::Chart {
        return None;
    }
    let info = b.chart.as_deref();
    let title = b.title.as_deref().filter(|t| !t.is_empty());
    if info.is_some_and(|c| !c.timeline.is_empty()) {
        // A Gantt chart keeps its bare title: the timeline lines say the rest.
        return title.map(f);
    }
    let title = title.map(str::trim).filter(|t| !t.is_empty());
    let kind = info.map(|c| c.chart_type.trim()).filter(|t| !t.is_empty());
    let axes: Vec<&str> = info
        .map(|c| {
            c.axes
                .iter()
                .map(|a| a.trim())
                .filter(|a| !a.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if title.is_none() && axes.is_empty() && kind.is_none() {
        return None;
    }
    let mut out = String::from("Chart");
    if let Some(k) = kind {
        out.push_str(" (");
        out.push_str(&f(k));
        out.push(')');
    }
    if let Some(t) = title {
        out.push_str(": ");
        out.push_str(&f(t));
    }
    if !axes.is_empty() {
        out.push_str(if title.is_some() { " \u{2014} " } else { ": " });
        // A horizontal bar chart lists its category axis (drawn up the side) first.
        let flipped = kind == Some("bar");
        let parts: Vec<String> = match axes.as_slice() {
            [a, v] => {
                let (x, y) = if flipped { (v, a) } else { (a, v) };
                vec![format!("x: {}", f(x)), format!("y: {}", f(y))]
            }
            [a] => vec![format!("axis: {}", f(a))],
            many => vec![format!(
                "axes: {}",
                many.iter().map(|a| f(a)).collect::<Vec<_>>().join(", ")
            )],
        };
        out.push_str(&parts.join(", "));
    }
    Some(out)
}

/// A Gantt chart's tasks as `n. Task: start – end` lines (empty for any other block).
fn timeline_lines(b: &Block, f: &dyn Fn(&str) -> String) -> Vec<String> {
    b.chart
        .as_deref()
        .map(|c| {
            c.timeline
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    format!(
                        "{}. {}: {} \u{2013} {}",
                        i + 1,
                        f(&t.task),
                        f(&t.start),
                        f(&t.end)
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Plain text for a page's blocks (tables: one line per row, cells separated by tabs).
pub fn text(
    blocks: &[Block],
    norm: Normalize,
    image_text: Option<&dyn Fn(&Block) -> String>,
) -> String {
    let mut out = Out::string();
    text_into(&mut out, blocks, norm, image_text);
    out.finish().unwrap_or_default()
}

/// [`text`], appended to `out`.
pub(crate) fn text_into(
    out: &mut Out,
    blocks: &[Block],
    norm: Normalize,
    image_text: Option<&dyn Fn(&Block) -> String>,
) {
    // Lines joined by newlines.
    let mut first = true;
    let mut line = |out: &mut Out| {
        if !first {
            out.push('\n');
        }
        first = false;
    };
    for b in blocks {
        if b.is_table() {
            if let Some(caption) = chart_caption(b, &|t| one_line(&apply(norm, t))) {
                line(out);
                out.push_str(&caption);
            }
            for r in b.rows.iter().flatten() {
                line(out);
                for (i, c) in r.iter().enumerate() {
                    if i > 0 {
                        out.push('\t');
                    }
                    for ch in apply_cow(norm, c).chars() {
                        out.push(if ch == '\n' { ' ' } else { ch });
                    }
                }
                out.spill();
            }
            for l in timeline_lines(b, &|t| one_line(&apply(norm, t))) {
                line(out);
                out.push_str(&l);
            }
            continue;
        }
        let s = match b.kind {
            Kind::Image => {
                let s = image_text.map(|f| f(b)).unwrap_or_default();
                match &b.alt {
                    Some(alt) if !has_text(&s) => format!("[Image: {}]", one_line(alt)),
                    _ => s,
                }
            }
            Kind::ListItem => {
                let label = b.label.as_deref().filter(|l| !l.is_empty()).unwrap_or("•");
                format!(
                    "{}{label} {}",
                    "  ".repeat(b.level.unwrap_or(0).clamp(0, 8) as usize),
                    apply_cow(norm, &b.text)
                )
            }
            Kind::Footnote => format!(
                "[{}] {}",
                b.label.as_deref().unwrap_or("None"),
                apply_cow(norm, &b.text)
            ),
            _ => {
                let t = apply_cow(norm, &b.text);
                if has_text(&t) {
                    line(out);
                    out.push_str(rstrip(&t));
                }
                out.spill();
                continue;
            }
        };
        if has_text(&s) {
            line(out);
            out.push_str(rstrip(&s));
        }
        out.spill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ChartInfo;

    fn chart(title: Option<&str>, kind: &str, axes: &[&str]) -> Block {
        let mut b = Block::text(Kind::Chart, "", None);
        b.title = title.map(str::to_string);
        b.with_chart(ChartInfo {
            chart_type: kind.to_string(),
            stacked: false,
            axes: axes.iter().map(|a| a.to_string()).collect(),
            helper_series: vec![],
            timeline: vec![],
        })
    }

    fn cap(b: &Block) -> Option<String> {
        chart_caption(b, &|t| esc(&one_line(&apply(Normalize::None, t))))
    }

    #[test]
    fn chart_caption_all_parts() {
        let b = chart(
            Some("Page load time"),
            "scatter",
            &["Roles / users", "Load (ms)"],
        );
        assert_eq!(
            cap(&b).as_deref(),
            Some("Chart (scatter): Page load time \u{2014} x: Roles / users, y: Load (ms)")
        );
    }

    #[test]
    fn chart_caption_some_parts() {
        assert_eq!(
            cap(&chart(Some("Sales"), "pie", &[])).as_deref(),
            Some("Chart (pie): Sales")
        );
        assert_eq!(
            cap(&chart(None, "line", &["Year", "Total"])).as_deref(),
            Some("Chart (line): x: Year, y: Total")
        );
        assert_eq!(
            cap(&chart(Some("Only title"), "", &[])).as_deref(),
            Some("Chart: Only title")
        );
        assert_eq!(
            cap(&chart(None, "bar", &["Team", "Hours"])).as_deref(),
            Some("Chart (bar): x: Hours, y: Team")
        );
    }

    #[test]
    fn chart_caption_none_when_nothing_is_known() {
        assert_eq!(cap(&chart(None, "", &[])), None);
        assert_eq!(cap(&chart(Some("  "), "", &[])), None);
    }

    #[test]
    fn chart_caption_keeps_arabic_and_escapes_markdown() {
        let b = chart(Some("المبيعات"), "column", &["الشهر", "القيمة"]);
        assert_eq!(
            cap(&b).as_deref(),
            Some("Chart (column): المبيعات \u{2014} x: الشهر, y: القيمة")
        );
        let m = chart(Some("a_b *c* [d]"), "line", &[]);
        assert_eq!(
            cap(&m).as_deref(),
            Some("Chart (line): a\\_b \\*c\\* \\[d\\]")
        );
    }

    #[test]
    fn chart_caption_skips_gantt() {
        let mut b = chart(Some("Plan"), "bar", &[]);
        if let Some(c) = b.chart.as_deref_mut() {
            c.timeline.push(crate::model::GanttTask {
                task: "A".into(),
                start: "1".into(),
                end: "2".into(),
                duration: "1".into(),
            });
        }
        assert_eq!(cap(&b).as_deref(), Some("Plan"));
    }

    fn h(text: &str) -> String {
        heading_md(&Block::text(Kind::Heading, text, None), Normalize::None)
    }

    #[test]
    fn heading_text_is_not_escaped_as_a_list_or_quote() {
        assert_eq!(h("1. Delivery"), "1. Delivery");
        assert_eq!(h("3) Term"), "3) Term");
        assert_eq!(h("- dash"), "- dash");
        assert_eq!(h("> quote"), "\\> quote");
        assert_eq!(h("+ plus"), "+ plus");
        assert_eq!(h("#hashtag"), "#hashtag");
    }

    #[test]
    fn heading_keeps_a_trailing_hash_run_as_text() {
        assert_eq!(h("Item #"), "Item \\#");
        assert_eq!(h("Part ##"), "Part \\##");
        assert_eq!(h("###"), "\\###");
        assert_eq!(h("C#"), "C#");
        assert_eq!(h("Notes #1"), "Notes #1");
    }

    #[test]
    fn heading_joins_lines_and_still_escapes_inline_markup() {
        assert_eq!(h("  Two\nlines  "), "Two lines");
        assert_eq!(h("a_b *c*"), "a\\_b \\*c\\*");
    }

    #[test]
    fn paragraphs_still_escape_line_starts() {
        let p = inline_md(
            &Block::text(Kind::Paragraph, "1. not a list", None),
            Normalize::None,
        );
        assert_eq!(p, "\\1. not a list");
    }

    #[test]
    fn only_ascii_digits_make_a_line_start_a_list() {
        let md = |t: &str| inline_md(&Block::text(Kind::Paragraph, t, None), Normalize::None);
        assert_eq!(md("12) item"), "\\12) item");
        // Arabic-Indic (U+0660..0669) and Extended Arabic-Indic (U+06F0..06F9) digits are plain text.
        assert_eq!(md("٣. البند"), "٣. البند");
        assert_eq!(md("۱۲) بند"), "۱۲) بند");
        assert_eq!(md("1٣. mixed"), "1٣. mixed");
    }

    #[test]
    fn dash_runs_and_bare_markers_are_escaped() {
        let md = |t: &str| inline_md(&Block::text(Kind::Paragraph, t, None), Normalize::None);
        // A thematic break or setext underline would change the document.
        assert_eq!(md("---"), "\\---");
        assert_eq!(md("- - -"), "\\- - -");
        assert_eq!(md("Title\n---"), "Title\n\\---");
        // Bare list markers make empty list items.
        assert_eq!(md("-"), "\\-");
        assert_eq!(md("1."), "\\1.");
        assert_eq!(md("2)"), "\\2)");
        // Ordinary text that only starts like a marker stays as written.
        assert_eq!(md("--flag"), "--flag");
        assert_eq!(md("-5 degrees"), "-5 degrees");
        assert_eq!(md("1.5 m"), "1.5 m");
        assert_eq!(md("2026"), "2026");
    }
}
