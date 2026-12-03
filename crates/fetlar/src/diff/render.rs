//! Text and markdown views of a report.

use super::{Change, ChangeKind, DiffReport, Location, Part, SpanOp};

/// Text from a file made safe to print: control characters (terminal escapes) are escaped, newlines kept.
/// Right-to-left text and bidi marks are left exactly as they are.
fn safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() && c != '\n' {
                c.escape_default().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

fn one_line(s: &str) -> String {
    safe(&s.replace('\n', " "))
}

/// A short quote of a long text.
fn quote(s: &str) -> String {
    const MAX: usize = 60;
    let flat = one_line(s);
    if flat.chars().count() > MAX {
        let cut: String = flat.chars().take(MAX).collect();
        format!("\"{}…\"", cut.trim_end())
    } else {
        format!("\"{flat}\"")
    }
}

/// "§4.2" for a heading numbered "4.2 Payment terms", the quoted heading otherwise.
pub(super) fn section_ref(section: Option<&str>) -> String {
    match section {
        None => "before the first heading".to_string(),
        Some(s) => match s.split_whitespace().next() {
            Some(first)
                if first.starts_with(|c: char| c.is_ascii_digit())
                    && first
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == ')') =>
            {
                format!("§{}", first.trim_end_matches('.'))
            }
            _ => quote(s),
        },
    }
}

/// The heading line a Word change is listed under.
pub(super) fn scope(l: &Location) -> Option<String> {
    if l.sheet.is_some() {
        return None;
    }
    match l.part {
        Some(Part::Header) => Some("Header".into()),
        Some(Part::Footer) => Some("Footer".into()),
        Some(Part::Footnote) => Some("Footnotes".into()),
        _ => l.section.as_deref().map(|s| {
            if s.starts_with(|c: char| c.is_ascii_digit()) {
                format!("§{}", safe(s))
            } else {
                safe(s)
            }
        }),
    }
}

fn prefixed(prefix: &str, text: &str) -> String {
    text.split('\n')
        .map(|l| format!("{prefix} {}", safe(l)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn show(v: &Option<String>) -> String {
    match v.as_deref() {
        Some(s) if !s.is_empty() => one_line(s),
        _ => "(empty)".to_string(),
    }
}

pub(super) fn table_where(l: &Location) -> String {
    let mut s = format!("Table {}", l.table.unwrap_or(1));
    if let Some(r) = l.row {
        s.push_str(&format!(", row {r}"));
    }
    if let Some(c) = l.column {
        s.push_str(&format!(", column {c}"));
    }
    s
}

/// One change as plain text (possibly several lines).
fn line(c: &Change) -> String {
    let sheet = c
        .location
        .sheet
        .as_deref()
        .map(|s| format!("Sheet \"{}\"", safe(s)));
    let is_table = c.location.table.is_some();
    match c.kind {
        ChangeKind::Added => prefixed("+", c.new.as_deref().unwrap_or_default()),
        ChangeKind::Removed => prefixed("-", c.old.as_deref().unwrap_or_default()),
        ChangeKind::Edited if is_table => format!(
            "  {}: {} → {}",
            table_where(&c.location),
            show(&c.old),
            show(&c.new)
        ),
        ChangeKind::Edited => format!(
            "{}\n{}",
            prefixed("-", c.old.as_deref().unwrap_or_default()),
            prefixed("+", c.new.as_deref().unwrap_or_default())
        ),
        ChangeKind::Moved => format!(
            "Moved: {} was {}, now {} (text unchanged)",
            quote(c.text.as_deref().unwrap_or_default()),
            section_ref(c.from.as_ref().and_then(|f| f.section.as_deref())),
            section_ref(c.location.section.as_deref())
        ),
        ChangeKind::FormatChanged => format!(
            "Format: {}: {} → {}",
            quote(c.text.as_deref().unwrap_or_default()),
            show(&c.old),
            show(&c.new)
        ),
        ChangeKind::CellChanged => {
            let addr = c.location.cell.as_deref().unwrap_or_default();
            let moved = c
                .from
                .as_ref()
                .and_then(|f| f.cell.as_deref())
                .map(|f| format!(" (was {f})"))
                .unwrap_or_default();
            let mut s = format!("{}  {addr}{moved}  ", sheet.unwrap_or_default());
            if c.old_formula.is_some() || c.new_formula.is_some() {
                s.push_str(&format!(
                    "{} → {}",
                    c.old_formula
                        .as_deref()
                        .map_or("(no formula)".to_string(), one_line),
                    c.new_formula
                        .as_deref()
                        .map_or("(no formula)".to_string(), one_line)
                ));
                if c.old != c.new {
                    s.push_str(&format!("  ({} → {})", show(&c.old), show(&c.new)));
                } else {
                    s.push_str(&format!("  (still {})", show(&c.new)));
                }
            } else {
                s.push_str(&format!("{} → {}", show(&c.old), show(&c.new)));
            }
            s
        }
        ChangeKind::RowAdded | ChangeKind::RowRemoved => {
            let added = c.kind == ChangeKind::RowAdded;
            let word = if added { "inserted" } else { "deleted" };
            let text = if added { &c.new } else { &c.old };
            let text = match text.as_deref() {
                Some(t) if !t.is_empty() => format!(": {}", one_line(t)),
                _ => " (empty)".to_string(),
            };
            match sheet {
                Some(s) => format!("{s}  row {} {word}{text}", c.location.row.unwrap_or(0)),
                None => format!(
                    "  {}: row {word}{text}",
                    table_where(&Location {
                        column: None,
                        ..c.location.clone()
                    })
                ),
            }
        }
        ChangeKind::SheetAdded => format!("Sheet added: \"{}\"", show(&c.new)),
        ChangeKind::SheetRemoved => format!("Sheet removed: \"{}\"", show(&c.old)),
        ChangeKind::SheetRenamed => {
            format!("Sheet renamed: \"{}\" → \"{}\"", show(&c.old), show(&c.new))
        }
        ChangeKind::SheetVisibilityChanged => format!(
            "{}  {} → {}",
            sheet.unwrap_or_default(),
            show(&c.old),
            show(&c.new)
        ),
    }
}

pub fn text(r: &DiffReport) -> String {
    let mut out = String::new();
    let mut last: Option<String> = None;
    for c in &r.changes {
        let s = scope(&c.location);
        if s.is_some() && s != last {
            out.push_str(s.as_deref().unwrap_or_default());
            out.push('\n');
        }
        if s.is_some() {
            last = s;
        }
        out.push_str(&line(c));
        out.push('\n');
    }
    out
}

/// Inline markdown for an edited text: deleted words struck through, inserted words in bold.
fn inline(c: &Change) -> String {
    let mut s = String::new();
    for sp in &c.spans {
        let t = one_line(&sp.text);
        match sp.op {
            SpanOp::Equal => s.push_str(&t),
            SpanOp::Delete => s.push_str(&format!("~~{}~~", t.trim_end())),
            SpanOp::Insert => s.push_str(&format!("**{}**", t.trim_end())),
        }
        if sp.op != SpanOp::Equal && t.ends_with(' ') {
            s.push(' ');
        }
    }
    s
}

/// Text made safe to put in markdown: markup characters escaped, HTML written as entities.
fn md(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\\' | '`' | '*' | '_' | '~' | '|' | '#' | '[' | ']' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// A copy of the change with every piece of file text escaped for markdown.
fn escaped(c: &Change) -> Change {
    let o = |v: &Option<String>| v.as_deref().map(md);
    let mut e = c.clone();
    e.old = o(&c.old);
    e.new = o(&c.new);
    e.text = o(&c.text);
    e.old_formula = o(&c.old_formula);
    e.new_formula = o(&c.new_formula);
    for l in std::iter::once(&mut e.location).chain(e.from.as_mut()) {
        l.section = l.section.as_deref().map(md);
        l.sheet = l.sheet.as_deref().map(md);
    }
    for s in &mut e.spans {
        s.text = md(&s.text);
    }
    e
}

pub fn markdown(r: &DiffReport) -> String {
    let mut out = String::new();
    let mut last: Option<String> = None;
    for c in r.changes.iter().map(escaped) {
        let c = &c;
        let s = scope(&c.location).or_else(|| {
            c.location
                .sheet
                .as_deref()
                .map(|n| format!("Sheet \"{}\"", safe(n)))
        });
        if s != last {
            if let Some(h) = &s {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&format!("### {h}\n\n"));
            }
            last = s;
        }
        let body = match c.kind {
            ChangeKind::Edited if c.location.table.is_none() => inline(c),
            ChangeKind::Added => {
                format!("Added: {}", one_line(c.new.as_deref().unwrap_or_default()))
            }
            ChangeKind::Removed => format!(
                "Removed: {}",
                one_line(c.old.as_deref().unwrap_or_default())
            ),
            _ => line(c).trim().replace('\n', " "),
        };
        out.push_str(&format!("- {body}\n"));
    }
    out
}
