//! Word: paragraphs, tables, headers, footers and footnotes.

use super::align::{
    align, dice, increasing, pair_in_gap, sorted_words, word_spans, Ctx, Pair, Pairing, Step,
};
use super::{Change, ChangeKind, DiffOptions, Location, Part};
use crate::model::{Block, Document, Kind};
use crate::util::has_text;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet, VecDeque};

/// Paragraphs at least this alike (shared words) are one paragraph edited rather than two.
const PARAGRAPH_SIMILARITY: f64 = 0.5;
/// When there are as many old as new paragraphs between two matches, they are paired in order if at least
/// this alike.
const PARAGRAPH_EQUAL_MIN: f64 = 0.2;
/// Table rows at least this alike (cells in common) are one row edited.
const ROW_SIMILARITY: f64 = 0.5;

/// A block of the document with what the comparison needs.
struct Item<'a> {
    block: &'a Block,
    part: Part,
    /// The heading this block is, or falls under.
    section: Option<&'a str>,
    /// Which table this is (1-based, counting body tables), for tables.
    table_no: usize,
    /// What makes two blocks "the same text".
    key: String,
    /// The sorted words, computed when two blocks are compared.
    words: OnceCell<Vec<&'a str>>,
}

impl<'a> Item<'a> {
    fn is_table(&self) -> bool {
        self.block.is_table()
    }

    fn words(&self) -> &[&'a str] {
        self.words.get_or_init(|| {
            let b: &'a Block = self.block;
            match &b.rows {
                Some(rows) if self.is_table() => {
                    sorted_words(rows.iter().flatten().map(String::as_str))
                }
                _ => sorted_words([b.text.as_str()]),
            }
        })
    }

    fn similarity(&self, other: &Item<'_>) -> f64 {
        dice(self.words(), other.words(), self.key == other.key)
    }

    fn location(&self) -> Location {
        Location {
            part: Some(self.part),
            section: self.section.map(str::to_string),
            ..Location::default()
        }
    }

    /// The text as a reader sees it, with its list number or footnote number.
    fn display(&self) -> String {
        let b = self.block;
        if b.is_table() {
            return b.lines().join("\n");
        }
        match (b.kind, b.label.as_deref()) {
            (Kind::ListItem, Some(l)) if !l.is_empty() => format!("{l} {}", b.text),
            (Kind::Footnote, Some(l)) => format!("[{l}] {}", b.text),
            _ => b.text.clone(),
        }
    }

    fn style(&self) -> String {
        let b = self.block;
        match (b.kind, b.level) {
            (Kind::Heading, Some(l)) => format!("heading {l}"),
            (Kind::ListItem, Some(l)) => {
                let list = if b.ordered == Some(true) {
                    "numbered list"
                } else {
                    "bulleted list"
                };
                format!("{list} item, level {}", l + 1)
            }
            (k, _) => k.as_str().replace('_', " "),
        }
    }
}

fn part_of(kind: Kind) -> Option<Part> {
    match kind {
        Kind::Image => None,
        Kind::Header => Some(Part::Header),
        Kind::Footer => Some(Part::Footer),
        Kind::Footnote => Some(Part::Footnote),
        _ => Some(Part::Body),
    }
}

fn items(doc: &Document) -> Vec<Item<'_>> {
    let mut out = Vec::new();
    let mut section: Option<&str> = None;
    let mut tables = 0;
    for page in &doc.pages {
        for b in &page.blocks {
            let Some(part) = part_of(b.kind) else {
                continue;
            };
            if part == Part::Body && b.kind == Kind::Heading {
                section = Some(b.text.as_str()).filter(|t| has_text(t));
            }
            let (key, table_no) = if b.is_table() {
                if part == Part::Body {
                    tables += 1;
                }
                let rows = b.rows.as_deref().unwrap_or_default();
                let body: Vec<String> = rows.iter().map(|r| r.join("\u{1f}")).collect();
                (format!("\u{1}table\u{1e}{}", body.join("\u{1e}")), tables)
            } else {
                (b.text.clone(), 0)
            };
            out.push(Item {
                block: b,
                part,
                section: if part == Part::Body { section } else { None },
                table_no,
                key,
                words: OnceCell::new(),
            });
        }
    }
    out
}

pub fn diff_documents(
    old: &Document,
    new: &Document,
    opts: &DiffOptions,
    ctx: &Ctx,
) -> Vec<Change> {
    let (oi, ni) = (items(old), items(new));
    let mut out = Vec::new();
    for part in [Part::Body, Part::Header, Part::Footer, Part::Footnote] {
        let o: Vec<&Item> = oi.iter().filter(|i| i.part == part).collect();
        let n: Vec<&Item> = ni.iter().filter(|i| i.part == part).collect();
        diff_group(&o, &n, opts, ctx, &mut out);
    }
    out
}

/// A change and where it goes in the report: a position in the new sequence.
type Placed = (isize, Change);

fn diff_group(old: &[&Item], new: &[&Item], opts: &DiffOptions, ctx: &Ctx, out: &mut Vec<Change>) {
    // A header or footer with one paragraph on each side is the same slot with new text, however little
    // the two texts share ("Draft" and "Final"): report it as an edit, not a removal plus an addition.
    if let ([a], [b]) = (old, new) {
        if matches!(a.part, Part::Header | Part::Footer)
            && a.part == b.part
            && !a.is_table()
            && !b.is_table()
            && a.key != b.key
        {
            let mut placed = Vec::new();
            edited(a, b, 0, ctx, &mut placed);
            out.extend(placed.into_iter().map(|(_, c)| c));
            return;
        }
    }
    let ko: Vec<&str> = old.iter().map(|i| i.key.as_str()).collect();
    let kn: Vec<&str> = new.iter().map(|i| i.key.as_str()).collect();
    let steps = align(&ko, &kn, ctx);

    // Which gap each unmatched item is in.
    let mut gap_old: HashMap<usize, usize> = HashMap::new();
    let mut gap_new: HashMap<usize, usize> = HashMap::new();
    for (g, s) in steps.iter().enumerate() {
        if let Step::Gap(o, n) = s {
            gap_old.extend(o.clone().map(|i| (i, g)));
            gap_new.extend(n.clone().map(|j| (j, g)));
        }
    }

    // Unmatched items with the same text on both sides: text that moved, or that merely sits in a gap
    // where the alignment gave up. Those in the same gap in the same order have not moved.
    let mut free_old: HashMap<&str, VecDeque<usize>> = HashMap::new();
    let mut olds: Vec<usize> = gap_old.keys().copied().collect();
    olds.sort_unstable();
    for i in olds {
        if let Some(it) = old.get(i).filter(|it| has_text(&it.key)) {
            free_old.entry(it.key.as_str()).or_default().push_back(i);
        }
    }
    let mut news: Vec<usize> = gap_new.keys().copied().collect();
    news.sort_unstable();
    let mut cands: Vec<(usize, usize)> = Vec::new(); // (new, old)
    for j in news {
        let Some(it) = new.get(j).filter(|it| has_text(&it.key)) else {
            continue;
        };
        if let Some(i) = free_old
            .get_mut(it.key.as_str())
            .and_then(VecDeque::pop_front)
        {
            cands.push((j, i));
        }
    }
    let same_gap: Vec<(usize, usize)> = cands
        .iter()
        .copied()
        .filter(|(j, i)| gap_new.get(j) == gap_old.get(i))
        .collect();
    let order: Vec<usize> = same_gap.iter().map(|(_, i)| *i).collect();
    let unmoved: HashSet<(usize, usize)> = increasing(&order)
        .into_iter()
        .filter_map(|k| same_gap.get(k).copied())
        .collect();
    let mut moved_to: HashMap<usize, usize> = HashMap::new(); // new index -> old index
    let mut skip_old: HashSet<usize> = HashSet::new();
    let mut skip_new: HashSet<usize> = HashSet::new();
    for (j, i) in cands {
        skip_old.insert(i);
        skip_new.insert(j);
        if !unmoved.contains(&(j, i)) {
            moved_to.insert(j, i);
        }
    }

    let mut placed: Vec<Placed> = Vec::new();
    let mut heading_pairs: Vec<(usize, usize)> = Vec::new();
    for s in &steps {
        if ctx.expired() {
            break;
        }
        match s {
            Step::Match(i, j) => {
                if opts.ignore_formatting {
                    continue;
                }
                if let (Some(o), Some(n)) = (old.get(*i), new.get(*j)) {
                    if o.style() != n.style() {
                        let mut c = Change::new(ChangeKind::FormatChanged, n.location())
                            .old(o.style())
                            .new_text(n.style());
                        c.text = Some(n.display());
                        placed.push((*j as isize * 2, c));
                    }
                }
            }
            Step::Gap(o, n) => {
                let go: Vec<usize> = o.clone().filter(|i| !skip_old.contains(i)).collect();
                let gn: Vec<usize> = n.clone().filter(|j| !skip_new.contains(j)).collect();
                let compatible = |i: usize, j: usize| matches!((old.get(i), new.get(j)), (Some(a), Some(b)) if a.is_table() == b.is_table());
                let sim = |i: usize, j: usize| match (old.get(i), new.get(j)) {
                    (Some(a), Some(b)) => a.similarity(b),
                    _ => 0.0,
                };
                let weight = |v: &[&Item], g: &[usize]| -> usize {
                    g.iter()
                        .filter_map(|&i| v.get(i))
                        .map(|it| it.words().len() + 1)
                        .sum()
                };
                let cost = gn
                    .len()
                    .saturating_mul(weight(old, &go))
                    .saturating_add(go.len().saturating_mul(weight(new, &gn)));
                let pairing = Pairing {
                    compatible: &compatible,
                    similarity: &sim,
                    threshold: PARAGRAPH_SIMILARITY,
                    equal_min: PARAGRAPH_EQUAL_MIN,
                    cost,
                };
                let mut last = n.start as isize * 2 - 1;
                for p in pair_in_gap(&go, &gn, &pairing, ctx) {
                    match p {
                        Pair::Both(i, j) => {
                            last = j as isize * 2;
                            heading_pairs.push((i, j));
                            if let (Some(a), Some(b)) = (old.get(i), new.get(j)) {
                                edited(a, b, last, ctx, &mut placed);
                            }
                        }
                        Pair::Old(i) => {
                            last += 1;
                            if let Some(a) = old.get(i) {
                                placed.push((last, whole(ChangeKind::Removed, a)));
                            }
                        }
                        Pair::New(j) => {
                            last = j as isize * 2;
                            if let Some(b) = new.get(j) {
                                placed.push((last, whole(ChangeKind::Added, b)));
                            }
                        }
                    }
                }
                for j in n.clone() {
                    if let (Some(&i), Some(b)) = (moved_to.get(&j), new.get(j)) {
                        if let Some(a) = old.get(i) {
                            let mut c = Change::new(ChangeKind::Moved, b.location());
                            c.from = Some(a.location());
                            c.text = Some(b.display());
                            placed.push((j as isize * 2, c));
                        }
                    }
                }
            }
        }
    }
    moved_across_headings(old, new, &steps, &heading_pairs, ctx, &mut placed);
    placed.sort_by_key(|(k, _)| *k);
    out.extend(placed.into_iter().map(|(_, c)| c));
}

/// For each item, the index of the heading it falls under (a heading is under itself); `None` before the
/// first heading. Only the body has sections.
fn governing_headings(items: &[&Item]) -> Vec<Option<usize>> {
    let mut cur = None;
    items
        .iter()
        .enumerate()
        .map(|(i, it)| {
            // A heading with no text keeps the section it sits in: inserting or deleting an empty heading
            // must not make the paragraphs under it look moved.
            if it.part == Part::Body && it.block.kind == Kind::Heading && has_text(&it.block.text) {
                cur = Some(i);
            }
            cur
        })
        .collect()
}

/// Most pairs of unpaired headings compared by similarity (a document has few headings; this only guards
/// against a hostile one).
const MAX_HEADING_PAIRS: usize = 1_000_000;

/// Paragraphs the alignment matched (same text, same order) but that now sit under another heading: the
/// paragraph stayed in the sequence while its heading was edited and ended up on the other side of it. The
/// headings do not pair in the alignment (the matched paragraph sits between them), so they are paired here
/// by position and, when edited, by similarity; a matched paragraph whose old heading and new heading are
/// not counterparts has moved.
fn moved_across_headings(
    old: &[&Item],
    new: &[&Item],
    steps: &[Step],
    gap_pairs: &[(usize, usize)],
    ctx: &Ctx,
    placed: &mut Vec<Placed>,
) {
    let (go, gn) = (governing_headings(old), governing_headings(new));
    let is_heading = |it: Option<&&Item>| {
        it.is_some_and(|it| it.part == Part::Body && it.block.kind == Kind::Heading)
    };
    let mut cp: HashMap<usize, usize> = HashMap::new(); // old heading -> new heading
    let mut inv: HashMap<usize, usize> = HashMap::new();
    let mut link = |i: usize, j: usize| {
        cp.insert(i, j);
        inv.insert(j, i);
    };
    let mut matched: Vec<(usize, usize)> = Vec::new();
    for s in steps {
        if let Step::Match(i, j) = s {
            if is_heading(old.get(*i)) && is_heading(new.get(*j)) {
                link(*i, *j);
            } else {
                matched.push((*i, *j));
            }
        }
    }
    for &(i, j) in gap_pairs {
        if is_heading(old.get(i)) && is_heading(new.get(j)) {
            link(i, j);
        }
    }
    let free = |v: &[&Item], linked: &dyn Fn(usize) -> bool| -> Vec<usize> {
        (0..v.len())
            .filter(|&i| is_heading(v.get(i)) && !linked(i))
            .collect()
    };
    let (fo, fn_) = (
        free(old, &|i| cp.contains_key(&i)),
        free(new, &|j| inv.contains_key(&j)),
    );
    // Comparing two headings costs the words of both; bound the total like `pair_in_gap` does.
    let words = |v: &[&Item], idx: &[usize]| -> usize {
        idx.iter()
            .filter_map(|&i| v.get(i))
            .map(|it| it.words().len() + 1)
            .sum()
    };
    let work = fn_
        .len()
        .saturating_mul(words(old, &fo))
        .saturating_add(fo.len().saturating_mul(words(new, &fn_)));
    if fo.is_empty()
        || fn_.is_empty()
        || fo.len().saturating_mul(fn_.len()) > MAX_HEADING_PAIRS
        || work > super::align::MAX_PAIR_WORK
        || ctx.expired()
    {
        return finish(old, new, &matched, &go, &gn, &cp, &inv, placed);
    }
    // Pair what is left by similarity, best first, each heading once, keeping the order.
    let mut cands: Vec<(f64, usize, usize)> = Vec::new();
    for &i in &fo {
        for &j in &fn_ {
            if let (Some(a), Some(b)) = (old.get(i), new.get(j)) {
                let sim = a.similarity(b);
                if sim >= PARAGRAPH_SIMILARITY {
                    cands.push((sim, i, j));
                }
            }
            if ctx.tick() {
                return finish(old, new, &matched, &go, &gn, &cp, &inv, placed);
            }
        }
    }
    cands.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    for (_, i, j) in cands {
        if !cp.contains_key(&i) && !inv.contains_key(&j) {
            cp.insert(i, j);
            inv.insert(j, i);
        }
    }
    finish(old, new, &matched, &go, &gn, &cp, &inv, placed);
}

#[allow(clippy::too_many_arguments)]
fn finish(
    old: &[&Item],
    new: &[&Item],
    matched: &[(usize, usize)],
    go: &[Option<usize>],
    gn: &[Option<usize>],
    cp: &HashMap<usize, usize>,
    inv: &HashMap<usize, usize>,
    placed: &mut Vec<Placed>,
) {
    for &(i, j) in matched {
        let (Some(a), Some(b)) = (old.get(i), new.get(j)) else {
            continue;
        };
        if a.part != Part::Body || a.is_table() || b.is_table() || !has_text(&b.key) {
            continue;
        }
        let (oh, nh) = (go.get(i).copied().flatten(), gn.get(j).copied().flatten());
        // The start of the document counts as a heading that is its own counterpart.
        let counterpart = match oh {
            Some(h) => cp.get(&h).map(|&x| Some(x)),
            None => Some(None),
        };
        let back = match nh {
            Some(h) => inv.get(&h).map(|&x| Some(x)),
            None => Some(None),
        };
        if let (Some(x), Some(_)) = (counterpart, back) {
            if x != nh {
                let mut c = Change::new(ChangeKind::Moved, b.location());
                c.from = Some(a.location());
                c.text = Some(b.display());
                placed.push((j as isize * 2, c));
            }
        }
    }
}

/// An added or removed block as a whole.
fn whole(kind: ChangeKind, it: &Item) -> Change {
    let c = Change::new(kind, it.location());
    let text = it.display();
    let mut c = if kind == ChangeKind::Removed {
        c.old(text)
    } else {
        c.new_text(text)
    };
    if it.is_table() {
        c.location.table = Some(it.table_no).filter(|n| *n > 0);
    }
    c
}

fn edited(a: &Item, b: &Item, key: isize, ctx: &Ctx, placed: &mut Vec<Placed>) {
    if a.is_table() {
        let mut cs = Vec::new();
        diff_table(a, b, ctx, &mut cs);
        placed.extend(cs.into_iter().map(|c| (key, c)));
        return;
    }
    let mut c = Change::new(ChangeKind::Edited, b.location())
        .old(a.display())
        .new_text(b.display());
    c.spans = word_spans(&a.block.text, &b.block.text, ctx);
    placed.push((key, c));
}

/// What comparing a row against others costs: its cells and the length of their text.
fn weight(rows: &[Vec<String>], idx: &[usize]) -> usize {
    idx.iter()
        .filter_map(|&i| rows.get(i))
        .map(|r| r.iter().map(|c| c.len() + 1).sum::<usize>() + 1)
        .sum()
}

fn diff_table(a: &Item, b: &Item, ctx: &Ctx, out: &mut Vec<Change>) {
    let ra: &[Vec<String>] = a.block.rows.as_deref().unwrap_or_default();
    let rb: &[Vec<String>] = b.block.rows.as_deref().unwrap_or_default();
    let ka: Vec<String> = ra.iter().map(|r| r.join("\u{1f}")).collect();
    let kb: Vec<String> = rb.iter().map(|r| r.join("\u{1f}")).collect();
    let loc = |row: usize, col: Option<usize>| Location {
        table: Some(b.table_no).filter(|n| *n > 0),
        row: Some(row + 1),
        column: col.map(|c| c + 1),
        ..b.location()
    };
    let row_text = |r: &[String]| {
        r.iter()
            .map(|c| c.replace('\n', " "))
            .collect::<Vec<_>>()
            .join(" | ")
    };
    for s in align(&ka, &kb, ctx) {
        let Step::Gap(o, n) = s else { continue };
        let go: Vec<usize> = o.collect();
        let gn: Vec<usize> = n.collect();
        let row_sim = |i: usize, j: usize| match (ra.get(i), rb.get(j)) {
            (Some(x), Some(y)) => {
                let width = x.len().max(y.len()).max(1);
                let same = x
                    .iter()
                    .zip(y)
                    .filter(|(p, q)| p == q && has_text(p))
                    .count();
                same as f64 / width as f64
            }
            _ => 0.0,
        };
        let pairing = Pairing {
            compatible: &|_, _| true,
            similarity: &row_sim,
            threshold: ROW_SIMILARITY,
            equal_min: 0.0,
            cost: gn
                .len()
                .saturating_mul(weight(ra, &go))
                .saturating_add(go.len().saturating_mul(weight(rb, &gn))),
        };
        for p in pair_in_gap(&go, &gn, &pairing, ctx) {
            match p {
                Pair::Both(i, j) => {
                    let (x, y) = (
                        ra.get(i).map(Vec::as_slice).unwrap_or_default(),
                        rb.get(j).map(Vec::as_slice).unwrap_or_default(),
                    );
                    for c in 0..x.len().max(y.len()) {
                        let (p, q) = (
                            x.get(c).map(String::as_str).unwrap_or_default(),
                            y.get(c).map(String::as_str).unwrap_or_default(),
                        );
                        if p != q {
                            let mut ch = Change::new(ChangeKind::Edited, loc(j, Some(c)))
                                .old(p)
                                .new_text(q);
                            ch.spans = word_spans(p, q, ctx);
                            out.push(ch);
                        }
                    }
                }
                Pair::Old(i) => {
                    let mut ch = Change::new(ChangeKind::RowRemoved, loc(i, None));
                    ch.location.table = Some(a.table_no).filter(|n| *n > 0);
                    ch.old = ra.get(i).map(|r| row_text(r));
                    out.push(ch);
                }
                Pair::New(j) => {
                    let mut ch = Change::new(ChangeKind::RowAdded, loc(j, None));
                    ch.new = rb.get(j).map(|r| row_text(r));
                    out.push(ch);
                }
            }
        }
    }
}
