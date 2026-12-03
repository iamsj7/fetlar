//! A self-contained, script-free HTML page of a document, for previews (macOS Quick Look, `fetlar -t html`).
//! Every piece of text is escaped here, and the page carries a CSP that forbids scripts and network access, so a hostile file cannot run anything.

use crate::{Block, DocKind, Document, Kind, Page};

const CSS: &str = include_str!("preview.css");

/// Pages (sheets or slides) shown at most.
const MAX_PAGES: usize = 20;
/// Warnings shown at the end of a page, and the most characters of each: a hostile file can carry any number
/// of long ones, and they come after the content budget.
const MAX_WARNINGS: usize = 5;
const MAX_WARNING_CHARS: usize = 240;
/// Room kept under the budget for the notes and warnings that follow the content (a warning of
/// `MAX_WARNING_CHARS` characters is at most six times as long once escaped).
const TAIL_ROOM: usize = 512 + MAX_WARNINGS * (MAX_WARNING_CHARS * 6 + 32);
/// Rows of one table shown at most.
const MAX_ROWS: usize = 500;
/// Columns of one table shown at most.
const MAX_COLS: usize = 40;
/// Characters of one table cell shown at most.
const MAX_CELL_CHARS: usize = 1_000;
/// Characters of one paragraph, heading or note shown at most.
const MAX_PARA_CHARS: usize = 20_000;

fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            // Control characters other than tab and newline are not valid in HTML text.
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    escape(s, &mut o);
    o
}

fn head(title: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">\
<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<meta name=\"color-scheme\" content=\"light dark\"><title>{}</title><style>{CSS}</style></head><body>",
        esc(title)
    )
}

const FOOT: &str = "</body></html>";

/// A page that says why the file could not be shown.
pub fn error_page(heading: &str, message: &str) -> String {
    format!(
        "{}<div class=\"err\" dir=\"auto\"><h1>{}</h1><p>{}</p></div>{FOOT}",
        head(heading),
        esc(heading),
        esc(message)
    )
}

fn dir(b: &Block) -> &'static str {
    if b.rtl {
        "rtl"
    } else {
        "auto"
    }
}

/// Text pieces of a block, at most `MAX_PARA_CHARS` characters in all and nothing once `out` passes `limit`.
fn inline(b: &Block, out: &mut String, limit: usize) {
    let mut left = MAX_PARA_CHARS;
    match &b.segs {
        Some(segs) => {
            for (text, url) in segs {
                if !piece(text, url.is_some(), &mut left, out, limit) {
                    break;
                }
            }
        }
        None => {
            piece(&b.text, false, &mut left, out, limit);
        }
    }
}

/// One text piece; false once the allowance or the budget is used up.
fn piece(text: &str, link: bool, left: &mut usize, out: &mut String, limit: usize) -> bool {
    if *left == 0 || out.len() > limit {
        out.push('\u{2026}');
        return false;
    }
    let (shown, cut) = match text.char_indices().nth(*left) {
        Some((i, _)) => (text.get(..i).unwrap_or_default(), true),
        None => (text, false),
    };
    *left = left.saturating_sub(shown.chars().count());
    if link {
        // Links are shown, not followed: Quick Look is not a browser.
        out.push_str("<span class=\"link\">");
        escape(shown, out);
        out.push_str("</span>");
    } else {
        escape(shown, out);
    }
    if cut {
        out.push('\u{2026}');
    }
    !cut
}

fn cell_text(c: &str, out: &mut String) {
    match c.char_indices().nth(MAX_CELL_CHARS) {
        Some((i, _)) => {
            escape(c.get(..i).unwrap_or_default(), out);
            out.push('\u{2026}');
        }
        None => escape(c, out),
    }
}

fn table(b: &Block, out: &mut String, limit: usize) {
    let rows = b.rows.as_deref().unwrap_or_default();
    let total = rows.len();
    out.push_str("<div class=\"tw\"><table dir=\"");
    out.push_str(dir(b));
    out.push_str("\">");
    if let Some(t) = b.title.as_deref().filter(|t| !t.is_empty()) {
        out.push_str("<caption>");
        escape(t, out);
        out.push_str("</caption>");
    }
    let cells = b.cell_spans(false);
    for (i, r) in rows.iter().take(MAX_ROWS).enumerate() {
        if out.len() > limit {
            break;
        }
        let th = i < b.header_rows;
        out.push_str("<tr>");
        for (j, c) in r.iter().take(MAX_COLS).enumerate() {
            if out.len() > limit {
                break;
            }
            let (rs, cs) = match cells.get(i).and_then(|row| row.get(j)) {
                Some(Some(span)) => *span,
                Some(None) => continue,
                None => (1, 1),
            };
            let tag = if th { "th" } else { "td" };
            out.push('<');
            out.push_str(tag);
            if rs > 1 {
                out.push_str(&format!(" rowspan=\"{rs}\""));
            }
            if cs > 1 {
                out.push_str(&format!(" colspan=\"{cs}\""));
            }
            if b.right_cols.get(j).copied().unwrap_or(false) {
                out.push_str(" class=\"n\"");
            }
            if let Some(m) = b
                .cell_marks
                .binary_search_by_key(&(i, j), |m| (m.row, m.col))
                .ok()
                .and_then(|k| b.cell_marks.get(k))
            {
                // Fills and colours (read with `marks`): RRGGBB only, so nothing else can get into the style.
                fn hex(c: &Option<String>) -> Option<&str> {
                    c.as_deref()
                        .filter(|c| c.len() == 6 && c.bytes().all(|x| x.is_ascii_hexdigit()))
                }
                let fill = hex(&m.fill);
                let text = hex(&m.color);
                if fill.is_some() || text.is_some() {
                    out.push_str(" style=\"");
                    if let Some(f) = fill {
                        out.push_str(&format!("background:#{f};"));
                        if text.is_none() {
                            // Dark text on a light fill and the reverse, whatever the page's colour scheme.
                            let lum = crate::marks::hsl(f).map_or(1.0, |(_, _, l)| l);
                            out.push_str(if lum > 0.5 {
                                "color:#000;"
                            } else {
                                "color:#fff;"
                            });
                        }
                    }
                    if let Some(t) = text {
                        out.push_str(&format!("color:#{t};"));
                    }
                    out.push('"');
                }
            }
            out.push_str(" dir=\"auto\">");
            cell_text(c, out);
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
        }
        out.push_str("</tr>");
    }
    out.push_str("</table></div>");
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if total > MAX_ROWS || cols > MAX_COLS {
        let shown_cols = cols.min(MAX_COLS);
        out.push_str(&format!(
            "<p class=\"cut\">Showing the first {} of {total} rows and {shown_cols} of {cols} columns.</p>",
            total.min(MAX_ROWS)
        ));
    }
}

fn block(b: &Block, out: &mut String, limit: usize) {
    let d = dir(b);
    match b.kind {
        Kind::Heading => {
            let lv = b.level.unwrap_or(1).clamp(1, 6);
            out.push_str(&format!("<h{lv} dir=\"{d}\">"));
            inline(b, out, limit);
            out.push_str(&format!("</h{lv}>"));
        }
        Kind::Paragraph => {
            if b.text.trim().is_empty() {
                return;
            }
            out.push_str(&format!("<p dir=\"{d}\">"));
            inline(b, out, limit);
            out.push_str("</p>");
        }
        Kind::ListItem => {
            let lv = b.level.unwrap_or(0).clamp(0, 8);
            let label = match b.label.as_deref().filter(|l| !l.is_empty()) {
                Some(l) => l.to_string(),
                None if b.ordered == Some(true) => String::new(),
                None => "\u{2022}".to_string(),
            };
            out.push_str(&format!(
                "<div class=\"li\" dir=\"{d}\" style=\"margin-inline-start:{}em\"><span class=\"lb\">",
                f64::from(lv as i32) * 1.6
            ));
            escape(&label, out);
            out.push_str("</span><span class=\"tx\">");
            inline(b, out, limit);
            out.push_str("</span></div>");
        }
        Kind::Table | Kind::Chart => table(b, out, limit),
        Kind::Note | Kind::Footnote | Kind::Header | Kind::Footer => {
            if b.text.trim().is_empty() {
                return;
            }
            let (tag, cls) = match b.kind {
                Kind::Note => ("Notes", "aside"),
                Kind::Footnote => ("", "aside"),
                _ => ("", "mute"),
            };
            out.push_str(&format!("<div class=\"{cls}\" dir=\"{d}\">"));
            if !tag.is_empty() {
                out.push_str(tag);
                out.push_str(": ");
            }
            if b.kind == Kind::Footnote {
                if let Some(l) = b.label.as_deref() {
                    out.push('[');
                    escape(l, out);
                    out.push_str("] ");
                }
            }
            inline(b, out, limit);
            out.push_str("</div>");
        }
        Kind::Diagram => {
            let drawn = b
                .diagram
                .as_deref()
                .and_then(|g| crate::diagram::svg::svg(g, b.rtl));
            match drawn {
                Some(svg) => {
                    out.push_str("<div class=\"diagram\" dir=\"ltr\">");
                    out.push_str(&svg);
                    out.push_str("</div>");
                }
                None => {
                    out.push_str(&format!("<pre dir=\"{d}\">"));
                    escape(&b.text, out);
                    out.push_str("</pre>");
                }
            }
        }
        Kind::Image => {}
    }
}

fn page_heading(kind: DocKind, p: &Page, out: &mut String) {
    match kind {
        DocKind::Xlsx => {
            out.push_str("<div class=\"sheet\" dir=\"auto\">");
            escape(p.title.as_deref().unwrap_or("Sheet"), out);
            out.push_str("</div>");
        }
        DocKind::Pptx => {
            out.push_str(&format!("<div class=\"slide\">Slide {}</div>", p.number));
        }
        _ => {}
    }
}

pub struct Rendered {
    pub html: String,
    pub truncated: bool,
}

/// Render `doc`, stopping once the page reaches about `max_bytes`. The limit is approximate: a block that
/// starts under the budget is finished (a table row, a paragraph), and the closing note, warnings and tags
/// come after it, so a page can end somewhat larger. The overshoot is bounded (the budget leaves
/// `TAIL_ROOM` for what follows; a paragraph and a table cell are each capped), not exact.
pub fn render(doc: &Document, title: &str, max_bytes: usize) -> Rendered {
    let mut out = head(title);
    out.push_str("<main>");
    let mut truncated = false;
    let many = doc.pages.len() > 1;
    // Leave room for the closing note, the warnings and the tags.
    let budget = max_bytes.saturating_sub(TAIL_ROOM);
    'pages: for (i, p) in doc.pages.iter().enumerate() {
        if i >= MAX_PAGES {
            truncated = true;
            let what = if doc.kind == DocKind::Xlsx {
                "sheets"
            } else {
                "pages"
            };
            out.push_str(&format!(
                "<p class=\"cut\">Showing the first {MAX_PAGES} of {} {what}.</p>",
                doc.pages.len()
            ));
            break;
        }
        // The sheet reader already starts a sheet with its name as a heading; do not say it twice.
        let named = p.blocks.first().is_some_and(|b| {
            b.kind == Kind::Heading && p.title.as_deref() == Some(b.text.as_str())
        });
        if (many || doc.kind == DocKind::Xlsx) && !named {
            page_heading(doc.kind, p, &mut out);
        }
        for b in &p.blocks {
            block(b, &mut out, budget);
            if out.len() > budget {
                truncated = true;
                out.push_str("<p class=\"cut\">Preview cut short: the file is larger than a preview shows. Open it in Fetlar to see everything.</p>");
                break 'pages;
            }
        }
    }
    for w in doc.warnings.iter().take(MAX_WARNINGS) {
        out.push_str("<p class=\"cut\">");
        let mut chars = w.chars();
        let shown: String = chars.by_ref().take(MAX_WARNING_CHARS).collect();
        escape(&shown, &mut out);
        if chars.next().is_some() {
            out.push('…');
        }
        out.push_str("</p>");
    }
    if doc.pages.iter().all(|p| p.blocks.is_empty()) {
        out.push_str("<p class=\"cut\">Nothing to show: the file has no visible content.</p>");
    }
    out.push_str("</main>");
    out.push_str(FOOT);
    Rendered {
        html: out,
        truncated,
    }
}
