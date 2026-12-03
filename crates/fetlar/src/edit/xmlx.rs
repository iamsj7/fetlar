//! Small helpers for patching XML text in place: element ranges from the parsed tree, escaping and splicing.
//! The parsed tree is only used to find where things are; the output is the original text with the touched
//! pieces replaced, so everything else stays byte for byte.

use crate::error::{invalid, Result};
use roxmltree::Node;
use std::ops::Range;

pub(crate) fn esc_text(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            _ => o.push(c),
        }
    }
    o
}

pub(crate) fn esc_attr(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            _ => o.push(c),
        }
    }
    o
}

/// Text that goes into a document: no control characters other than tab (XML 1.0 cannot hold them).
pub(crate) fn check_text(s: &str, what: &str) -> Result<()> {
    if s.chars().any(|c| c.is_control() && c != '\t') {
        return Err(invalid(format!(
            "{what} has a line break or control character; each edit is one paragraph of plain text"
        )));
    }
    Ok(())
}

pub(crate) fn slice(src: &str, r: Range<usize>) -> &str {
    src.get(r).unwrap_or("")
}

/// The element as written.
pub(crate) fn raw<'a>(src: &'a str, n: &Node) -> &'a str {
    slice(src, n.range())
}

/// An element's start tag, for an element that has children.
pub(crate) fn open_tag<'a>(src: &'a str, n: &Node) -> &'a str {
    let r = n.range();
    match n.first_child() {
        Some(c) => slice(src, r.start..c.range().start),
        None => slice(src, r),
    }
}

/// An element's end tag, for an element that has children.
pub(crate) fn close_tag<'a>(src: &'a str, n: &Node) -> &'a str {
    let r = n.range();
    match n.last_child() {
        Some(c) => slice(src, c.range().end..r.end),
        None => "",
    }
}

/// What is between the start and end tag.
pub(crate) fn inner<'a>(src: &'a str, n: &Node) -> &'a str {
    let r = n.range();
    match (n.first_child(), n.last_child()) {
        (Some(a), Some(b)) => slice(src, a.range().start..b.range().end),
        _ => slice(src, r.start..r.start),
    }
}

pub(crate) fn is(n: &Node, ns: &str, name: &str) -> bool {
    n.is_element() && n.tag_name().name() == name && n.tag_name().namespace() == Some(ns)
}

pub(crate) fn child<'a, 'i>(n: &Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is(c, ns, name))
}

/// The text of an element (its text children, joined).
pub(crate) fn text_of(n: &Node) -> String {
    n.children()
        .filter(|c| c.is_text())
        .filter_map(|c| c.text())
        .collect()
}

/// The value of an attribute in a namespace.
pub(crate) fn attr<'a>(n: &Node<'a, '_>, ns: &str, name: &str) -> Option<&'a str> {
    n.attribute((ns, name))
}

/// `w:` for the prefix the document uses for a namespace, or nothing for the default namespace.
pub(crate) fn prefix_of(root: &Node, ns: &str) -> String {
    match root.lookup_prefix(ns) {
        Some(p) if !p.is_empty() => format!("{p}:"),
        _ => String::new(),
    }
}

/// Replace ranges of `src` (sorted or not, not overlapping) with new text.
pub(crate) fn splice(src: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|(r, _)| r.start);
    let mut out = String::with_capacity(src.len() + 256);
    let mut at = 0;
    for (r, s) in edits {
        if r.start < at {
            continue;
        }
        out.push_str(slice(src, at..r.start));
        out.push_str(&s);
        at = r.end;
    }
    out.push_str(slice(src, at..src.len()));
    out
}

/// The current time as UTC ISO 8601 (`2026-12-03T10:15:00Z`).
pub(crate) fn now_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}
