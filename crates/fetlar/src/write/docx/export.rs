//! A document that was read ([`Document`]) written as a Word file.
//!
//! The same document always gives the same bytes: nothing here reads the clock or a random source.
//!
//! What is kept: headings (levels 1 to 6), paragraphs with their links, real Word lists (bullets, numbers,
//! letters, Roman numerals, Arabic letters and digits, `1.1.1` outline numbers, a list that carries on at
//! 3 or `(c)`), tables with header rows and right-aligned number columns, charts as a title and a table,
//! speaker notes, headers and footers, and the direction of every paragraph and table. A sheet or slide
//! starts on a new page, and spreadsheets and slides get a landscape page.
//!
//! What is not: the model has no fonts, colors, sizes or pictures, so the export has none. Merged cells are
//! real (`gridSpan` and `vMerge`; a merge that crosses the 63-column split starts anew in the next table).
//! Footnotes become paragraphs that start with their number: the model does not say where the reference
//! was. A table wider than Word's 63 columns is split into tables of 63.

use super::{
    has_rtl, Align, CellFormat, Color, DocxOptions, DocxWriter, Inline, Length, Link, ListDef,
    ListId, ListInstance, ListLevel, NumberFormat, ParaFormat, RowFormat, RunFormat, SectionProps,
    Shading, TableFormat, VMerge,
};
use crate::error::Result;
use crate::input::delimited::numeric_columns;
use crate::lists::{fmt_num, ABJAD, ALIF_BA};
use crate::model::{Block, DocKind, Document, Kind};
use crate::util::has_text;
use std::collections::HashMap;
use std::io::Write;

/// Write `doc` as a .docx file into `out` and give `out` back.
pub fn write_document<W: Write>(doc: &Document, out: W, opts: &DocxOptions) -> Result<W> {
    let mut w = DocxWriter::new(out, opts.clone())?;
    match export(doc, &mut w) {
        Ok(()) => w.finish(),
        Err(e) => {
            w.abandon();
            Err(e)
        }
    }
}

/// `doc` as the bytes of a .docx file.
///
/// ```
/// use fetlar::write::docx::{from_document, DocxOptions};
///
/// let csv = b"a,b\n1,2\n".to_vec();
/// let doc = fetlar::read_bytes_as(csv, fetlar::InputFormat::Csv, &fetlar::Options::default()).unwrap();
/// let bytes = from_document(&doc, &DocxOptions::default()).unwrap();
/// assert!(bytes.starts_with(b"PK"));
/// ```
pub fn from_document(doc: &Document, opts: &DocxOptions) -> Result<Vec<u8>> {
    write_document(doc, Vec::new(), opts)
}

fn export<W: Write>(doc: &Document, w: &mut DocxWriter<W>) -> Result<()> {
    let all = || doc.pages.iter().flat_map(|p| p.blocks.iter());
    let mut section = SectionProps::new();
    if matches!(
        doc.kind,
        DocKind::Xlsx | DocKind::Csv | DocKind::Tsv | DocKind::Pptx
    ) {
        section = section.landscape();
    }
    let texts = all().filter(|b| !b.is_table() && has_text(&b.text));
    let (rtl, ltr) = texts.fold((0usize, 0usize), |(r, l), b| {
        if b.rtl {
            (r + 1, l)
        } else {
            (r, l + 1)
        }
    });
    if rtl > ltr {
        section = section.rtl();
    }
    for kind in [Kind::Header, Kind::Footer] {
        let mut seen: Vec<&str> = Vec::new();
        let blocks: Vec<&Block> = all()
            .filter(|b| b.kind == kind && has_text(&b.text))
            .filter(|b| {
                let new = !seen.contains(&b.text.as_str());
                seen.push(&b.text);
                new
            })
            .collect();
        if blocks.is_empty() {
            continue;
        }
        let part = |w: &mut DocxWriter<W>| -> Result<()> {
            for b in &blocks {
                w.paragraph(&para_format(b), &inlines(b, &RunFormat::new()))?;
            }
            Ok(())
        };
        if kind == Kind::Header {
            section.headers.default = Some(w.define_header(part)?);
        } else {
            section.footers.default = Some(w.define_footer(part)?);
        }
    }
    w.set_section(section)?;

    let mut st = State::default();
    let mut first = true;
    for page in &doc.pages {
        let blocks: Vec<&Block> = page
            .blocks
            .iter()
            .filter(|b| !matches!(b.kind, Kind::Header | Kind::Footer | Kind::Image))
            .filter(|b| b.is_table() || has_text(&b.text) || b.kind == Kind::ListItem)
            .collect();
        let title = page.title.as_deref().filter(|t| has_text(t));
        if blocks.is_empty() && title.is_none() {
            continue;
        }
        if !first {
            w.page_break()?;
            st.after_table = false;
        }
        first = false;
        if let Some(t) = title {
            let has_heading = blocks
                .first()
                .is_some_and(|b| b.kind == Kind::Heading && b.text == t);
            if !has_heading {
                w.paragraph(
                    &ParaFormat::new().style("Heading2"),
                    &[Inline::Text(t, RunFormat::new())],
                )?;
            }
        }
        let mut i = 0;
        while let Some(b) = blocks.get(i) {
            if b.kind == Kind::ListItem {
                let end = blocks
                    .iter()
                    .skip(i)
                    .position(|b| b.kind != Kind::ListItem)
                    .map_or(blocks.len(), |n| i + n);
                let run: Vec<&Block> = blocks.get(i..end).unwrap_or_default().to_vec();
                st.list_run(w, &run)?;
                i = end;
            } else {
                st.block(w, b)?;
                i += 1;
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct State {
    /// List definitions already added, by what they look like.
    defs: HashMap<String, ListId>,
    after_table: bool,
}

/// The direction of a paragraph.
fn para_format(b: &Block) -> ParaFormat {
    let f = ParaFormat::new();
    if b.rtl {
        f.bidi(true)
    } else {
        f
    }
}

/// Only these links are kept: the others (`file:`, `javascript:` and so on) stay as plain text.
fn link_ok(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    u.starts_with("http://") || u.starts_with("https://") || u.starts_with("mailto:")
}

/// The runs of a block: its text pieces, links included. Arabic runs of a right-to-left paragraph are
/// marked as right to left, so Word picks the complex-script font.
fn inlines<'a>(b: &'a Block, base: &RunFormat) -> Vec<Inline<'a>> {
    let run = |t: &str| {
        if b.rtl && has_rtl(t) {
            base.clone().rtl(true)
        } else {
            base.clone()
        }
    };
    let mut out = Vec::new();
    match &b.segs {
        Some(segs) => {
            for (t, url) in segs {
                if t.is_empty() {
                    continue;
                }
                match url.as_deref().filter(|u| link_ok(u)) {
                    Some(u) => {
                        out.push(Inline::LinkStart(Link::external(u)));
                        out.push(Inline::Text(t, run(t)));
                        out.push(Inline::LinkEnd);
                    }
                    None => out.push(Inline::Text(t, run(t))),
                }
            }
        }
        None => {
            if !b.text.is_empty() {
                out.push(Inline::Text(&b.text, run(&b.text)));
            }
        }
    }
    out
}

impl State {
    fn block<W: Write>(&mut self, w: &mut DocxWriter<W>, b: &Block) -> Result<()> {
        let was_table = std::mem::take(&mut self.after_table);
        match b.kind {
            Kind::Table | Kind::Chart => {
                if was_table {
                    // Two tables with nothing between would be one table in Word.
                    w.paragraph(&ParaFormat::new(), &[])?;
                }
                if let Some(t) = b
                    .title
                    .as_deref()
                    .filter(|t| b.kind == Kind::Chart && has_text(t))
                {
                    let f = if b.rtl {
                        ParaFormat::new().bidi(true)
                    } else {
                        ParaFormat::new()
                    };
                    let r = if b.rtl && has_rtl(t) {
                        RunFormat::new().bold(true).rtl(true)
                    } else {
                        RunFormat::new().bold(true)
                    };
                    w.paragraph(&f.keep_next(true), &[Inline::Text(t, r)])?;
                }
                self.after_table = table(w, b)?;
            }
            Kind::Heading => {
                let level = b.level.filter(|l| *l != 0).unwrap_or(1).clamp(1, 6);
                let f = para_format(b).style(&format!("Heading{level}"));
                w.paragraph(&f, &inlines(b, &RunFormat::new()))?;
            }
            Kind::Note => {
                let f = para_format(b).style("Quote");
                w.paragraph(&f, &inlines(b, &RunFormat::new()))?;
            }
            Kind::Footnote => {
                let label = format!("[{}] ", b.label.as_deref().unwrap_or(""));
                let f = para_format(b).style("FootnoteText");
                let mut parts = vec![Inline::Text(&label, RunFormat::new())];
                parts.extend(inlines(b, &RunFormat::new()));
                w.paragraph(&f, &parts)?;
            }
            _ => {
                w.paragraph(&para_format(b), &inlines(b, &RunFormat::new()))?;
            }
        }
        Ok(())
    }
}

// ----------------------------------------------------------------------------------------- tables

/// Word's tables have at most 63 columns.
const MAX_COLS: usize = 63;

/// What a cell of a column slice is: an ordinary cell, the first cell of a merged block (`rows` high and `cols`
/// wide in the slice), or a cell under the first one that continues the merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Plain,
    Start { rows: usize, cols: usize },
    Below { cols: usize },
}

/// The merged cells of `b` laid out for the columns `start..end`: a block that reaches past a slice is cut at its
/// edge (the part in a later slice starts anew), and one that starts in the header rows ends there.
fn slice_layout(b: &Block, start: usize, end: usize) -> Vec<Vec<Slot>> {
    let rows = b.rows.as_deref().unwrap_or_default();
    let mut out: Vec<Vec<Slot>> = rows
        .iter()
        .map(|_| vec![Slot::Plain; end - start])
        .collect();
    let mut claimed: Vec<Vec<bool>> = rows.iter().map(|_| vec![false; end - start]).collect();
    for s in &b.spans {
        let c0 = s.col.max(start);
        let c1 = s.col.saturating_add(s.colspan).min(end);
        let mut r1 = s.row.saturating_add(s.rowspan).min(rows.len());
        if s.row < b.header_rows {
            r1 = r1.min(b.header_rows);
        }
        if c0 >= c1 || s.row >= r1 || (r1 - s.row) * (c1 - c0) < 2 {
            continue;
        }
        // A span that overlaps one already placed is skipped.
        let free = (s.row..r1).all(|r| {
            (c0..c1).all(|c| claimed.get(r).and_then(|l| l.get(c - start)) == Some(&false))
        });
        if !free {
            continue;
        }
        for r in s.row..r1 {
            for c in c0..c1 {
                if let Some(x) = claimed.get_mut(r).and_then(|l| l.get_mut(c - start)) {
                    *x = true;
                }
            }
        }
        for r in s.row..r1 {
            if let Some(slot) = out.get_mut(r).and_then(|l| l.get_mut(c0 - start)) {
                *slot = if r == s.row {
                    Slot::Start {
                        rows: r1 - s.row,
                        cols: c1 - c0,
                    }
                } else {
                    Slot::Below { cols: c1 - c0 }
                };
            }
        }
    }
    out
}

/// Returns whether a table was written.
fn table<W: Write>(w: &mut DocxWriter<W>, b: &Block) -> Result<bool> {
    let rows = b.rows.as_deref().unwrap_or_default();
    let ncols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() || ncols == 0 {
        return Ok(false);
    }
    // Number columns: the reader knows them for CSV; for other tables they are found from the cells.
    let right: Vec<bool> = if !b.right_cols.is_empty() {
        b.right_cols.clone()
    } else if b.header_rows > 0 {
        numeric_columns(&b.rows)
    } else {
        Vec::new()
    };
    let mut start = 0;
    while start < ncols {
        let end = (start + MAX_COLS).min(ncols);
        if start > 0 {
            w.paragraph(&ParaFormat::new(), &[])?;
        }
        let mut tf = TableFormat::with_columns(end - start).style("TableGrid");
        if b.rtl {
            tf = tf.rtl();
        }
        w.begin_table(&tf)?;
        let layout = slice_layout(b, start, end);
        for (ri, row) in rows.iter().enumerate() {
            let header = ri < b.header_rows;
            w.begin_row(&if header {
                RowFormat::new().header()
            } else {
                RowFormat::new()
            })?;
            let mut j = start;
            while j < end {
                let at = layout
                    .get(ri)
                    .and_then(|l| l.get(j - start))
                    .copied()
                    .unwrap_or(Slot::Plain);
                let (span, merge) = match at {
                    Slot::Plain => (1, VMerge::None),
                    Slot::Start { rows, cols } => (
                        cols,
                        if rows > 1 {
                            VMerge::Restart
                        } else {
                            VMerge::None
                        },
                    ),
                    Slot::Below { cols } => (cols, VMerge::Continue),
                };
                let text = if matches!(at, Slot::Below { .. }) {
                    ""
                } else {
                    row.get(j).map_or("", String::as_str)
                };
                let col = j;
                j += span;
                let j = col;
                let mut cf = CellFormat::new().span(span as u16).v_merge(merge);
                let mut pf = ParaFormat::new();
                let mut rf = RunFormat::new();
                if header {
                    cf = cf.shading(Shading::fill(Color::rgb(0x00F2_F2F2)));
                    rf = rf.bold(true);
                }
                if b.rtl {
                    pf = pf.bidi(true);
                    if has_rtl(text) {
                        rf = rf.rtl(true);
                    }
                }
                // The trailing edge: the right in a left-to-right table, the left in a right-to-left one
                // (Word reads `right` in a right-to-left paragraph that way).
                if right.get(j).copied().unwrap_or(false) {
                    pf = pf.align(Align::Right);
                }
                w.begin_cell(&cf)?;
                if matches!(at, Slot::Below { .. }) {
                    // The cell under a merge holds nothing: the writer adds its empty paragraph.
                    w.end_cell()?;
                    continue;
                }
                if text.is_empty() {
                    w.paragraph(&pf, &[])?;
                } else {
                    w.paragraph(&pf, &[Inline::Text(text, rf)])?;
                }
                w.end_cell()?;
            }
            w.end_row()?;
        }
        w.end_table()?;
        start = end;
    }
    Ok(true)
}

// ------------------------------------------------------------------------------------------ lists

/// What a list item's number looks like, read from the label the reader found.
#[derive(Clone, Debug)]
enum Marker {
    Bullet,
    Num {
        prefix: String,
        suffix: String,
        /// `1.2.3` has depth 3: the numbers of the levels above, then its own.
        depth: usize,
        /// The ways the item's own number can be read: `i` is the letter 9th or the Roman numeral 1.
        cands: Vec<(NumberFormat, u32)>,
        /// The numbers of the levels above (outline numbers).
        parents: Vec<u32>,
    },
    /// A label no Word list can make: it is written as text.
    Literal,
}

fn marker(b: &Block, level: usize) -> Marker {
    let label = b.label.as_deref().map(str::trim).filter(|l| !l.is_empty());
    let Some(label) = label else {
        return Marker::Bullet;
    };
    let prefix: String = label.chars().take_while(|c| !c.is_alphanumeric()).collect();
    let rest = label.get(prefix.len()..).unwrap_or_default();
    let core_end = rest
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric())
        .map_or(0, |(i, c)| i + c.len_utf8());
    let core = rest.get(..core_end).unwrap_or_default();
    let suffix = rest.get(core_end..).unwrap_or_default().to_string();
    if core.is_empty() {
        // A bullet character such as • or -.
        return Marker::Bullet;
    }
    if core.contains('.') {
        let parts: Vec<&str> = core.split('.').collect();
        let nums: Option<Vec<u32>> = parts
            .iter()
            .map(|p| {
                if !p.is_empty() && p.len() <= 6 && p.chars().all(|c| c.is_ascii_digit()) {
                    p.parse::<u32>().ok().filter(|n| *n > 0)
                } else {
                    None
                }
            })
            .collect();
        return match nums {
            Some(mut nums) if nums.len() == level + 1 => {
                let own = nums.pop().unwrap_or(1);
                Marker::Num {
                    prefix,
                    suffix,
                    depth: parts.len(),
                    cands: vec![(NumberFormat::Decimal, own)],
                    parents: nums,
                }
            }
            _ => Marker::Literal,
        };
    }
    let cands = candidates(core);
    if cands.is_empty() {
        return Marker::Literal;
    }
    Marker::Num {
        prefix,
        suffix,
        depth: 1,
        cands,
        parents: Vec::new(),
    }
}

/// The formats and numbers that spell `core` (`c` is a letter and a Roman numeral).
fn candidates(core: &str) -> Vec<(NumberFormat, u32)> {
    let mut out: Vec<(NumberFormat, u32)> = Vec::new();
    let mut add = |fmt: NumberFormat, n: u32| {
        if n > 0 && fmt_num(i64::from(n), fmt.xml()) == core {
            out.push((fmt, n));
        }
    };
    if core.chars().all(|c| c.is_ascii_digit()) {
        if core.len() <= 9 {
            if let Ok(n) = core.parse::<u32>() {
                add(NumberFormat::Decimal, n);
                add(NumberFormat::DecimalZero, n);
            }
        }
        return out;
    }
    if core.chars().all(|c| ('\u{660}'..='\u{669}').contains(&c)) {
        let n = core
            .chars()
            .take(9)
            .fold(0u32, |a, c| a * 10 + (u32::from(c) - 0x660));
        add(NumberFormat::HindiNumbers, n);
        return out;
    }
    let mut chars = core.chars();
    let (Some(c), n) = (chars.next(), core.chars().count()) else {
        return out;
    };
    if n <= 4 && core.chars().all(|x| x == c) {
        let rep = n as u32 - 1;
        let pos = |alphabet: &str| {
            alphabet
                .chars()
                .position(|a| a == c)
                .map(|p| p as u32 + 1 + rep * alphabet.chars().count() as u32)
        };
        if c.is_ascii_lowercase() {
            add(NumberFormat::LowerLetter, u32::from(c) - 96 + rep * 26);
        } else if c.is_ascii_uppercase() {
            add(NumberFormat::UpperLetter, u32::from(c) - 64 + rep * 26);
        }
        if let Some(p) = pos(ABJAD) {
            add(NumberFormat::ArabicAbjad, p);
        }
        if let Some(p) = pos(ALIF_BA) {
            add(NumberFormat::ArabicAlpha, p);
        }
    }
    if let Some(v) = roman_value(core) {
        if core.chars().all(|c| c.is_ascii_lowercase()) {
            add(NumberFormat::LowerRoman, v);
        } else if core.chars().all(|c| c.is_ascii_uppercase()) {
            add(NumberFormat::UpperRoman, v);
        }
    }
    out
}

fn roman_value(s: &str) -> Option<u32> {
    let mut total = 0u32;
    let mut prev = 0u32;
    for c in s.chars().rev() {
        let v = match c.to_ascii_uppercase() {
            'I' => 1,
            'V' => 5,
            'X' => 10,
            'L' => 50,
            'C' => 100,
            'D' => 500,
            'M' => 1000,
            _ => return None,
        };
        if v < prev {
            total = total.checked_sub(v)?;
        } else {
            total += v;
            prev = v;
        }
    }
    (total > 0 && total < 4000).then_some(total)
}

/// What one level of a list looks like.
#[derive(Clone, Debug, PartialEq)]
enum Spec {
    Bullet,
    Num {
        fmt: NumberFormat,
        prefix: String,
        suffix: String,
        depth: usize,
    },
}

struct Item<'b> {
    block: &'b Block,
    level: usize,
    marker: Marker,
}

impl Item<'_> {
    /// The number of the item in `fmt`, when its label can be read that way.
    fn value(&self, fmt: NumberFormat) -> Option<u32> {
        match &self.marker {
            Marker::Num { cands, .. } => cands.iter().find(|(f, _)| *f == fmt).map(|(_, n)| *n),
            _ => None,
        }
    }

    /// Whether the item fits the look of its level.
    fn fits(&self, spec: &Spec) -> bool {
        match (&self.marker, spec) {
            (Marker::Bullet, Spec::Bullet) => true,
            (
                Marker::Num {
                    prefix,
                    suffix,
                    depth,
                    ..
                },
                Spec::Num {
                    fmt,
                    prefix: p,
                    suffix: s,
                    depth: d,
                },
            ) => prefix == p && suffix == s && depth == d && self.value(*fmt).is_some(),
            _ => false,
        }
    }
}

/// The look of the level of `items[at]`, chosen so that as many of the items after it as possible read
/// as a sequence in that format.
fn spec_for(items: &[Item<'_>], at: usize) -> Option<Spec> {
    let item = items.get(at)?;
    match &item.marker {
        Marker::Bullet => Some(Spec::Bullet),
        Marker::Literal => None,
        Marker::Num {
            prefix,
            suffix,
            depth,
            cands,
            ..
        } => {
            let same_look = |o: &&Item<'_>| {
                o.level == item.level
                    && matches!(&o.marker, Marker::Num { prefix: p, suffix: s, depth: d, .. }
                        if p == prefix && s == suffix && d == depth)
            };
            let best = cands.iter().min_by_key(|(fmt, n)| {
                let score = items
                    .iter()
                    .skip(at)
                    .filter(same_look)
                    .filter(|o| o.value(*fmt).is_some())
                    .count();
                (usize::MAX - score, *n != 1, *n)
            })?;
            Some(Spec::Num {
                fmt: best.0,
                prefix: prefix.clone(),
                suffix: suffix.clone(),
                depth: *depth,
            })
        }
    }
}

fn level_text(spec: &Spec, level: usize) -> String {
    match spec {
        Spec::Bullet => String::new(),
        Spec::Num {
            prefix,
            suffix,
            depth,
            ..
        } => {
            let n = if *depth > 1 { *depth } else { 1 };
            let body = if n > 1 {
                (1..=n)
                    .map(|k| format!("%{k}"))
                    .collect::<Vec<_>>()
                    .join(".")
            } else {
                format!("%{}", level + 1)
            };
            format!("{prefix}{body}{suffix}")
        }
    }
}

fn indent(level: usize) -> (Length, Length) {
    (Length(720 * (level as i32 + 1)), Length(360))
}

fn list_def(specs: &[Option<Spec>]) -> ListDef {
    let bullets = ListDef::bullets().levels;
    let levels = (0..9)
        .map(|i| {
            let (ind, hang) = indent(i);
            match specs.get(i).and_then(Option::as_ref) {
                Some(Spec::Bullet) => bullets
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| ListLevel::new(NumberFormat::Bullet, "\u{F0B7}")),
                Some(s @ Spec::Num { fmt, .. }) => {
                    let mut l = ListLevel::new(*fmt, &level_text(s, i)).indent(ind, hang);
                    // A number built from the levels above shows them as digits (1.1), whatever their format.
                    l.legal = matches!(s, Spec::Num { depth, .. } if *depth > 1);
                    l
                }
                None => {
                    ListLevel::new(NumberFormat::Decimal, &format!("%{}.", i + 1)).indent(ind, hang)
                }
            }
        })
        .collect();
    ListDef::new(levels)
}

impl State {
    /// Consecutive list items: split where a level changes look, each part one Word list.
    fn list_run<W: Write>(&mut self, w: &mut DocxWriter<W>, run: &[&Block]) -> Result<()> {
        let items: Vec<Item<'_>> = run
            .iter()
            .map(|b| {
                let level = b.level.unwrap_or(0).clamp(0, 8) as usize;
                Item {
                    block: b,
                    level,
                    marker: marker(b, level),
                }
            })
            .collect();
        let mut at = 0;
        while let Some(item) = items.get(at) {
            if matches!(item.marker, Marker::Literal) {
                let label = item.block.label.as_deref().unwrap_or("");
                let f = para_format(item.block)
                    .style("ListParagraph")
                    .indent_start(Length(720 * (item.level as i32 + 1)));
                let lead = format!("{label} ");
                let mut parts = vec![Inline::Text(&lead, RunFormat::new())];
                parts.extend(inlines(item.block, &RunFormat::new()));
                w.paragraph(&f, &parts)?;
                at += 1;
                self.after_table = false;
                continue;
            }
            // The group: items up to the first that does not fit its level's look.
            let mut specs: Vec<Option<Spec>> = vec![None; 9];
            let mut end = at;
            while let Some(it) = items.get(end) {
                if matches!(it.marker, Marker::Literal) {
                    break;
                }
                match specs.get(it.level).cloned().flatten() {
                    Some(s) if !it.fits(&s) => break,
                    Some(_) => {}
                    None => match spec_for(&items, end) {
                        Some(s) => {
                            if let Some(slot) = specs.get_mut(it.level) {
                                *slot = Some(s);
                            }
                        }
                        None => break,
                    },
                }
                end += 1;
            }
            let group = items.get(at..end).unwrap_or_default();
            self.group(w, group, &specs)?;
            at = end.max(at + 1);
            self.after_table = false;
        }
        Ok(())
    }

    fn group<W: Write>(
        &mut self,
        w: &mut DocxWriter<W>,
        group: &[Item<'_>],
        specs: &[Option<Spec>],
    ) -> Result<()> {
        let key = format!("{specs:?}");
        let id = match self.defs.get(&key) {
            Some(id) => *id,
            None => {
                let id = w.add_list(list_def(specs))?;
                self.defs.insert(key, id);
                id
            }
        };
        let mut current: Option<ListInstance> = None;
        // The number last shown at each level (0: none yet).
        let mut counters = [0u32; 9];
        for it in group {
            let spec = specs.get(it.level).and_then(Option::as_ref);
            let value = match spec {
                Some(Spec::Num { fmt, .. }) => it.value(*fmt),
                _ => None,
            };
            let parents: &[u32] = match &it.marker {
                Marker::Num { parents, .. } => parents,
                _ => &[],
            };
            let counter = counters.get(it.level).copied().unwrap_or(0);
            let continues = match value {
                Some(v) => {
                    counter + 1 == v
                        && parents
                            .iter()
                            .enumerate()
                            .all(|(k, p)| counters.get(k).copied() == Some(*p))
                }
                None => true,
            };
            let inst = match current {
                Some(inst) if continues => inst,
                _ => {
                    let mut starts: Vec<(u8, u32)> = parents
                        .iter()
                        .enumerate()
                        .map(|(k, p)| (k as u8, *p))
                        .collect();
                    if let Some(v) = value {
                        starts.push((it.level as u8, v));
                        counters = [0; 9];
                        for (k, p) in parents.iter().enumerate() {
                            if let Some(c) = counters.get_mut(k) {
                                *c = *p;
                            }
                        }
                    }
                    let inst = w.restart_list(id, &starts)?;
                    current = Some(inst);
                    inst
                }
            };
            if let Some(v) = value {
                if let Some(c) = counters.get_mut(it.level) {
                    *c = v;
                }
            }
            for c in counters.iter_mut().skip(it.level + 1) {
                *c = 0;
            }
            let f = para_format(it.block)
                .style("ListParagraph")
                .numbering(inst, it.level as u8);
            w.paragraph(&f, &inlines(it.block, &RunFormat::new()))?;
        }
        Ok(())
    }
}
