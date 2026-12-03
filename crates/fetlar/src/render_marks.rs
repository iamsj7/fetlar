//! Markdown for text with marks (`Options::marks`).
//!
//! Inline HTML carries what formatting says, because Markdown has no words for it and every Markdown reader
//! passes inline HTML through untouched (and escaped `<` in the text itself cannot be mistaken for a tag):
//!
//! - highlight: `<mark data-color="yellow">text</mark>`; run shading: `<mark data-fill="D9D9D9 grey">`
//! - text colour: `<span data-text-color="C00000 red">text</span>`
//! - tracked changes: `<ins data-author="Ann" data-date="2026-03-02T09:30:00Z">new</ins>` and `<del ...>old</del>`
//! - bold and italic: `**text**` and `*text*`
//! - a comment: `[^c1]` after the text it covers, with `[^c1]: Ann (2026-03-02): ...` at the end
//!
//! Spaces at the edge of a piece stay outside its tags. Each piece between two changes of formatting is
//! wrapped on its own, so tags never cross.

use std::cell::Cell;
use std::collections::BTreeSet;

use crate::marks::color_label;
use crate::model::{CellMark, ChangeKind, Seg, TextMark};
use crate::normalize::{apply, Normalize};
use crate::util::{has_text, is_space};

/// Marks of one text that are written out (the rest are left out of the Markdown, not of the JSON).
const MAX_MARKS: usize = 5_000;

/// Work (pieces and marks) a whole document may spend on marks; past it, texts are written without marks.
const BUDGET: usize = 2_000_000;

thread_local! {
    static LEFT: Cell<usize> = const { Cell::new(BUDGET) };
}

/// Start a new document's render budget.
pub(crate) fn reset_budget() {
    LEFT.with(|l| l.set(BUDGET));
}

/// Take `n` units of the budget; false when it is used up.
fn spend(n: usize) -> bool {
    LEFT.with(|l| match l.get().checked_sub(n) {
        Some(r) => {
            l.set(r);
            true
        }
        None => {
            l.set(0);
            false
        }
    })
}

/// Text for inside an HTML attribute: markup characters, `|` (a table cell ends there) and every control
/// character (a line break would end a table row or a paragraph) become character references.
fn attr_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '|' => out.push_str("&#124;"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                out.push_str(&format!("&#{};", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

fn change_attrs(m: &TextMark) -> String {
    let mut s = String::new();
    if let Some(c) = &m.change {
        if let Some(a) = &c.author {
            s.push_str(&format!(" data-author=\"{}\"", attr_esc(a)));
        }
        if let Some(d) = &c.date {
            s.push_str(&format!(" data-date=\"{}\"", attr_esc(d)));
        }
    }
    s
}

/// The marks that cover the piece being written: what `wrap` needs from them, kept up to date as the sweep
/// moves on. Sets hold mark indices, so the first mark (in file order) with an attribute is `first()`.
#[derive(Default)]
struct Active<'a> {
    on: BTreeSet<usize>,
    bold: usize,
    italic: usize,
    color: BTreeSet<usize>,
    highlight: BTreeSet<usize>,
    shading: BTreeSet<usize>,
    ins: BTreeSet<usize>,
    link: BTreeSet<usize>,
    marks: &'a [TextMark],
}

impl<'a> Active<'a> {
    fn new(marks: &'a [TextMark]) -> Self {
        Active {
            marks,
            ..Active::default()
        }
    }

    fn add(&mut self, i: usize) {
        let Some(m) = self.marks.get(i) else { return };
        self.on.insert(i);
        self.bold += usize::from(m.bold);
        self.italic += usize::from(m.italic);
        if m.color.is_some() {
            self.color.insert(i);
        }
        if m.highlight.is_some() {
            self.highlight.insert(i);
        }
        if m.shading.is_some() {
            self.shading.insert(i);
        }
        if m.change.as_ref().is_some_and(|c| c.kind == ChangeKind::Ins) {
            self.ins.insert(i);
        }
        if m.link.is_some() {
            self.link.insert(i);
        }
    }

    fn remove(&mut self, i: usize) {
        let Some(m) = self.marks.get(i) else { return };
        if !self.on.remove(&i) {
            return;
        }
        self.bold -= usize::from(m.bold);
        self.italic -= usize::from(m.italic);
        self.color.remove(&i);
        self.highlight.remove(&i);
        self.shading.remove(&i);
        self.ins.remove(&i);
        self.link.remove(&i);
    }

    fn first(&self, set: &BTreeSet<usize>) -> Option<&'a TextMark> {
        set.first().and_then(|i| self.marks.get(*i))
    }
}

/// A piece of escaped text with the marks that cover it, as Markdown.
fn wrap(core: &str, active: &Active, url: Option<&str>, emphasis: bool, html: bool) -> String {
    let mut s = core.to_string();
    if emphasis && active.italic > 0 {
        s = format!("*{s}*");
    }
    if emphasis && active.bold > 0 {
        s = format!("**{s}**");
    }
    if let Some(c) = active.first(&active.color).and_then(|m| m.color.as_deref()) {
        s = format!(
            "<span data-text-color=\"{}\">{s}</span>",
            attr_esc(&color_label(c))
        );
    }
    let hl = active
        .first(&active.highlight)
        .and_then(|m| m.highlight.as_deref());
    let shade = active
        .first(&active.shading)
        .and_then(|m| m.shading.as_deref());
    if hl.is_some() || shade.is_some() {
        let mut attrs = String::new();
        if let Some(h) = hl {
            attrs.push_str(&format!(" data-color=\"{}\"", attr_esc(h)));
        }
        if let Some(sh) = shade {
            attrs.push_str(&format!(" data-fill=\"{}\"", attr_esc(&color_label(sh))));
        }
        s = format!("<mark{attrs}>{s}</mark>");
    }
    if let Some(m) = active.first(&active.ins) {
        s = format!("<ins{}>{s}</ins>", change_attrs(m));
    }
    if let Some(u) = url {
        if has_text(core) {
            s = if html {
                format!(
                    "<a href=\"{}\">{s}</a>",
                    attr_esc(&crate::marks::clean_url(u))
                )
            } else {
                format!("[{s}]({})", crate::marks::clean_url(u))
            };
        }
    }
    s
}

/// `text` as Markdown with its marks. `segs` are the text's pieces with links (the links of `marks` are used
/// where `segs` has none). `esc` escapes a piece for the place it goes (a paragraph, a table cell) and `nl` is
/// what a line break becomes there.
#[allow(clippy::too_many_arguments)]
pub(crate) fn marked(
    text: &str,
    segs: Option<&[Seg]>,
    marks: &[TextMark],
    norm: Normalize,
    emphasis: bool,
    nl: &str,
    esc: &dyn Fn(&str) -> String,
    html: bool,
) -> String {
    // A hostile file can carry any number of marks; each piece is checked against them.
    let marks = marks.get(..MAX_MARKS).unwrap_or(marks);
    let total = text.chars().count();
    // Byte offset of every character boundary.
    let mut at: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    at.push(text.len());
    // Boundaries: ends of links and of every mark; insertions (deleted text, comment references) sit on them.
    let mut cuts: Vec<usize> = vec![0, total];
    let mut seg_ends: Vec<(usize, Option<&str>)> = Vec::new();
    if let Some(segs) = segs {
        let mut n = 0usize;
        for (t, u) in segs {
            n += t.chars().count();
            seg_ends.push((n.min(total), u.as_deref()));
            cuts.push(n.min(total));
        }
    }
    let mut inserts: Vec<(usize, u8, String)> = Vec::new();
    for m in marks {
        let (s, e) = (m.start.min(total), m.end.min(total));
        cuts.push(s);
        cuts.push(e);
        if let Some(c) = &m.change {
            if c.kind == ChangeKind::Del && has_text(&m.text) {
                inserts.push((
                    s,
                    0,
                    format!(
                        "<del{}>{}</del>",
                        change_attrs(m),
                        esc(&apply(norm, &m.text)).replace('\n', nl)
                    ),
                ));
            }
        }
        if let Some(label) = &m.comment {
            inserts.push((e, 1, format!("[^{label}]")));
        }
    }
    cuts.sort_unstable();
    cuts.dedup();
    inserts.sort_by_key(|(p, order, _)| (*p, *order));
    // Work for this text; the document-wide budget keeps hostile files with many marked texts bounded.
    if !spend(cuts.len() + marks.len() + 1) {
        return esc(&apply(norm, text)).replace('\n', nl);
    }
    // Sweep over the windows between cuts: marks enter in order of start and leave in order of end.
    let mut by_start: Vec<usize> = (0..marks.len())
        .filter(|i| marks.get(*i).is_some_and(|m| m.start < m.end))
        .collect();
    by_start.sort_by_key(|i| marks.get(*i).map_or(0, |m| m.start));
    let mut by_end = by_start.clone();
    by_end.sort_by_key(|i| marks.get(*i).map_or(0, |m| m.end));
    let (mut next_in, mut next_out) = (0usize, 0usize);
    let mut active = Active::new(marks);
    let mut seg_i = 0usize;
    let mut done = 0usize;
    let mut out = String::new();
    let flush = |out: &mut String, upto: usize, done: &mut usize| {
        while let Some((_, _, s)) = inserts.get(*done).filter(|(p, _, _)| *p <= upto) {
            out.push_str(s);
            *done += 1;
        }
    };
    for w in cuts.windows(2) {
        let [a, b] = w else { continue };
        let (a, b) = (*a, *b);
        flush(&mut out, a, &mut done);
        // Marks that start at or before `a` are in; those that end at or before `a` are out.
        while let Some(i) = by_start.get(next_in).copied() {
            if marks.get(i).is_none_or(|m| m.start > a) {
                break;
            }
            active.add(i);
            next_in += 1;
        }
        while let Some(i) = by_end.get(next_out).copied() {
            if marks.get(i).is_none_or(|m| m.end > a) {
                break;
            }
            active.remove(i);
            next_out += 1;
        }
        let piece = text
            .get(at.get(a).copied().unwrap_or(0)..at.get(b).copied().unwrap_or(text.len()))
            .unwrap_or_default();
        if piece.is_empty() {
            continue;
        }
        while seg_ends.get(seg_i).is_some_and(|(end, _)| a >= *end) {
            seg_i += 1;
        }
        let url = seg_ends
            .get(seg_i)
            .and_then(|(_, u)| *u)
            .or_else(|| active.first(&active.link).and_then(|m| m.link.as_deref()));
        let lines: Vec<String> = piece
            .split('\n')
            .map(|line| {
                let core = line.trim_matches(is_space);
                if core.is_empty() {
                    return esc(&apply(norm, line));
                }
                let lead = line.get(..line.len() - line.trim_start_matches(is_space).len());
                let trail = line.get(line.trim_end_matches(is_space).len()..);
                format!(
                    "{}{}{}",
                    lead.unwrap_or_default(),
                    wrap(&esc(&apply(norm, core)), &active, url, emphasis, html),
                    trail.unwrap_or_default()
                )
            })
            .collect();
        out.push_str(&lines.join(nl));
    }
    flush(&mut out, usize::MAX, &mut done);
    out
}

/// A rule's text for inside a marker. In Markdown the characters it would take for markup are escaped; in an
/// HTML table cell they become character references (so `<img onerror=...>` stays text).
fn plain(s: &str, html: bool) -> String {
    if html {
        return attr_esc(s);
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        // A line break would end the table row or paragraph the marker sits in.
        let c = if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            ' '
        } else {
            c
        };
        if "[]|\\<>".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The marker a cell carries after its text: `[fill:FF0000 red]`, `[color:C00000 red]`, `[rule:cellIs ...]`
/// and `[^c1]` for comments. `html`: the cell is in an HTML table.
pub(crate) fn cell_markers(cm: &CellMark, html: bool) -> String {
    let mut s = String::new();
    let mut tags: Vec<String> = Vec::new();
    if let Some(f) = cm.fill {
        tags.push(format!("fill:{}", plain(&color_label(&f.hex()), html)));
    }
    if let Some(c) = cm.color {
        tags.push(format!("color:{}", plain(&color_label(&c.hex()), html)));
    }
    if let Some(r) = cm.rule() {
        tags.push(format!("rule:{}", plain(r, html)));
    }
    for t in tags {
        s.push_str(&format!(" [{t}]"));
    }
    for c in cm.comments() {
        s.push_str(&format!(" [^{}]", plain(c, html)));
    }
    s
}

#[cfg(test)]
// Test code: a bad fixture should panic.
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn esc(s: &str) -> String {
        s.to_string()
    }

    #[test]
    fn the_most_overlapping_marks_render_quickly() {
        reset_budget();
        let text = "x".repeat(MAX_MARKS * 2);
        // Nested marks: every piece is covered by a different number of marks.
        let marks: Vec<TextMark> = (0..MAX_MARKS)
            .map(|i| TextMark {
                start: i,
                end: MAX_MARKS * 2 - i,
                bold: i % 2 == 0,
                color: Some("C00000".into()),
                ..TextMark::default()
            })
            .collect();
        let t = std::time::Instant::now();
        let out = marked(
            &text,
            None,
            &marks,
            Normalize::default(),
            true,
            "\n",
            &esc,
            false,
        );
        assert!(t.elapsed().as_millis() < 900, "{:?}", t.elapsed());
        assert!(out.contains("data-text-color"));
    }

    #[test]
    fn past_the_document_budget_text_is_written_without_marks() {
        reset_budget();
        assert!(spend(BUDGET));
        let marks = vec![TextMark {
            start: 0,
            end: 3,
            bold: true,
            ..TextMark::default()
        }];
        let out = marked(
            "abc",
            None,
            &marks,
            Normalize::default(),
            true,
            "\n",
            &esc,
            false,
        );
        assert_eq!(out, "abc");
        reset_budget();
    }
}
