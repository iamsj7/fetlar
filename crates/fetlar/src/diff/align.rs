//! Sequence alignment: a longest common subsequence (Myers' O(ND) algorithm, with unique-line anchors
//! (patience) when two sequences differ too much for it), ordered pairing of what is left between two
//! matches, and word-level spans for edited text.
//!
//! Hand-rolled rather than a crate: it is a couple of hundred lines, works on any hashable items (lines,
//! rows, words) and keeps the library free of one more dependency to ship in the WebAssembly build.

use super::{SpanOp, WordSpan};
use crate::util::is_space;
use std::cell::Cell;
use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;
use std::time::Instant;
use unicode_general_category::{get_general_category, GeneralCategory as G};

/// Most edits Myers' search explores on a stretch before the unique-item anchors split it (memory grows
/// with its square).
const MAX_EDITS: isize = 1000;

/// How deep anchoring recurses into the stretches between anchors.
const MAX_DEPTH: usize = 24;

/// Steps Myers' search may take in total over one comparison (all stretches, all recursion levels); once spent,
/// what is left to align counts as replaced.
const MAX_TOTAL_WORK: u64 = 100_000_000;

/// Gaps whose pairing costs more than this many word comparisons are not paired by similarity.
pub(super) const MAX_PAIR_WORK: usize = 20_000_000;

/// The time budget of a comparison. Loops check it and stop early once it has passed; the caller turns
/// that into the crate's timeout error.
pub struct Ctx {
    deadline: Option<Instant>,
    ticks: Cell<u32>,
    expired: Cell<bool>,
    work: Cell<u64>,
    /// Bytes of text the report may still hold, and whether it ran out.
    emit_left: Cell<u64>,
    emit_over: Cell<bool>,
    /// Whether formulas count in a comparison (not when a side has none to give: .xls, CSV, TSV).
    formulas: Cell<bool>,
}

impl Ctx {
    #[cfg(test)]
    pub fn new(deadline: Option<Instant>) -> Ctx {
        Ctx::with_budget(deadline, u64::MAX)
    }

    /// A comparison whose report may hold `emit_bytes` bytes of text (formulas and values) at most.
    pub fn with_budget(deadline: Option<Instant>, emit_bytes: u64) -> Ctx {
        Ctx {
            emit_left: Cell::new(emit_bytes),
            emit_over: Cell::new(false),
            formulas: Cell::new(true),
            deadline,
            ticks: Cell::new(0),
            expired: Cell::new(false),
            work: Cell::new(0),
        }
    }

    /// Compare formulas too (the default) or only the values.
    pub fn set_formulas(&self, on: bool) {
        self.formulas.set(on);
    }

    pub fn formulas(&self) -> bool {
        self.formulas.get()
    }

    /// Whether the deadline has passed (reads the clock).
    pub fn expired(&self) -> bool {
        if !self.expired.get() && self.deadline.is_some_and(|d| Instant::now() >= d) {
            self.expired.set(true);
        }
        self.expired.get()
    }

    /// Take `n` bytes from the report's text budget; false (and sticky) once it is spent.
    pub fn charge(&self, n: usize) -> bool {
        match self.emit_left.get().checked_sub(n as u64) {
            Some(left) if !self.emit_over.get() => {
                self.emit_left.set(left);
                true
            }
            _ => {
                self.emit_over.set(true);
                false
            }
        }
    }

    /// Whether the report outgrew its text budget.
    pub fn over_budget(&self) -> bool {
        self.emit_over.get()
    }

    /// Charge `n` steps of alignment work; false once the comparison's whole budget is spent.
    fn spend(&self, n: u64) -> bool {
        let w = self.work.get().saturating_add(n);
        self.work.set(w);
        w <= MAX_TOTAL_WORK
    }

    /// Like `expired`, but reads the clock only every 256th call: for tight loops.
    pub fn tick(&self) -> bool {
        let t = self.ticks.get().wrapping_add(1);
        self.ticks.set(t);
        if t.is_multiple_of(256) {
            self.expired()
        } else {
            self.expired.get()
        }
    }
}

fn at(v: &[isize], i: isize) -> isize {
    usize::try_from(i)
        .ok()
        .and_then(|i| v.get(i))
        .copied()
        .unwrap_or(0)
}

/// Index pairs `(i, j)` with `a[i] == b[j]`, increasing in both: a longest common subsequence where the
/// sequences differ by few edits, a good common subsequence anchored on items that are unique to both
/// sequences otherwise. Stops early (with what it has) once the deadline has passed.
pub fn lcs<T: Eq + Hash>(a: &[T], b: &[T], ctx: &Ctx) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    solve(a, b, 0, 0, ctx, 0, &mut out);
    out
}

fn solve<T: Eq + Hash>(
    a: &[T],
    b: &[T],
    ao: usize,
    bo: usize,
    ctx: &Ctx,
    depth: usize,
    out: &mut Vec<(usize, usize)>,
) {
    if ctx.expired() || ctx.work.get() > MAX_TOTAL_WORK {
        return;
    }
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    out.extend((0..pre).map(|i| (ao + i, bo + i)));
    let (ra, rb) = (
        a.get(pre..).unwrap_or_default(),
        b.get(pre..).unwrap_or_default(),
    );
    let suf = ra
        .iter()
        .rev()
        .zip(rb.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let ma = ra.get(..ra.len() - suf).unwrap_or_default();
    let mb = rb.get(..rb.len() - suf).unwrap_or_default();
    let (mao, mbo) = (ao + pre, bo + pre);
    if !ma.is_empty() && !mb.is_empty() {
        match myers(ma, mb, ctx) {
            Some(pairs) => out.extend(pairs.into_iter().map(|(i, j)| (i + mao, j + mbo))),
            None if depth < MAX_DEPTH => anchored(ma, mb, mao, mbo, ctx, depth, out),
            None => {}
        }
    }
    let (ea, eb) = (a.len() - suf, b.len() - suf);
    out.extend((0..suf).map(|k| (ao + ea + k, bo + eb + k)));
}

/// Split on items that occur exactly once on each side (the longest run of them in the same order), and
/// align what is between them.
fn anchored<T: Eq + Hash>(
    a: &[T],
    b: &[T],
    ao: usize,
    bo: usize,
    ctx: &Ctx,
    depth: usize,
    out: &mut Vec<(usize, usize)>,
) {
    let mut count: HashMap<&T, (usize, usize, usize, usize)> = HashMap::new(); // (n in a, n in b, i, j)
    for (i, x) in a.iter().enumerate() {
        let e = count.entry(x).or_insert((0, 0, i, 0));
        e.0 += 1;
    }
    for (j, y) in b.iter().enumerate() {
        if let Some(e) = count.get_mut(y) {
            e.1 += 1;
            e.3 = j;
        }
    }
    let mut cands: Vec<(usize, usize)> = count
        .values()
        .filter(|(na, nb, _, _)| *na == 1 && *nb == 1)
        .map(|(_, _, i, j)| (*i, *j))
        .collect();
    cands.sort_unstable();
    let js: Vec<usize> = cands.iter().map(|(_, j)| *j).collect();
    let (mut i0, mut j0) = (0, 0);
    let found = increasing(&js);
    if found.is_empty() {
        // Nothing to anchor on: the stretch counts as replaced, not solved again.
        return;
    }
    for k in found {
        let Some(&(i, j)) = cands.get(k) else {
            continue;
        };
        if let (Some(sa), Some(sb)) = (a.get(i0..i), b.get(j0..j)) {
            // Only stretches smaller than the whole are solved again.
            solve(sa, sb, ao + i0, bo + j0, ctx, depth + 1, out);
        }
        out.push((ao + i, bo + j));
        i0 = i + 1;
        j0 = j + 1;
    }
    if let (Some(sa), Some(sb)) = (a.get(i0..), b.get(j0..)) {
        solve(sa, sb, ao + i0, bo + j0, ctx, depth + 1, out);
    }
}

/// Positions in `seq` (distinct values) of a longest strictly increasing subsequence, in order.
pub fn increasing(seq: &[usize]) -> Vec<usize> {
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = Vec::with_capacity(seq.len());
    for (i, &v) in seq.iter().enumerate() {
        let pos = tails.partition_point(|&t| seq.get(t).is_some_and(|x| *x < v));
        prev.push(pos.checked_sub(1).and_then(|p| tails.get(p).copied()));
        match tails.get_mut(pos) {
            Some(slot) => *slot = i,
            None => tails.push(i),
        }
    }
    let mut out = Vec::new();
    let mut cur = tails.last().copied();
    while let Some(i) = cur {
        out.push(i);
        cur = prev.get(i).copied().flatten();
    }
    out.reverse();
    out
}

fn myers<T: PartialEq>(a: &[T], b: &[T], ctx: &Ctx) -> Option<Vec<(usize, usize)>> {
    let n = a.len() as isize;
    let m = b.len() as isize;
    let max = (n + m).min(MAX_EDITS);
    let off = max + 1;
    let mut v = vec![0isize; (2 * max + 3) as usize];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut found = None;
    'search: for d in 0..=max {
        if d % 16 == 0 && ctx.expired() {
            return None;
        }
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let down = k == -d || (k != d && at(&v, off + k - 1) < at(&v, off + k + 1));
            let mut x = if down {
                at(&v, off + k + 1)
            } else {
                at(&v, off + k - 1) + 1
            };
            let mut y = x - k;
            let start = x;
            while x < n && y >= 0 && y < m && a.get(x as usize) == b.get(y as usize) {
                x += 1;
                y += 1;
            }
            if !ctx.spend((x - start) as u64 + 1) {
                return None;
            }
            if let Some(slot) = usize::try_from(off + k).ok().and_then(|i| v.get_mut(i)) {
                *slot = x;
            }
            if x >= n && y >= m {
                found = Some(d);
                break 'search;
            }
            k += 2;
        }
    }
    let end = found?;
    let (mut x, mut y) = (n, m);
    let mut pairs = Vec::new();
    for d in (1..=end).rev() {
        let v = trace.get(d as usize)?;
        let k = x - y;
        let down = k == -d || (k != d && at(v, off + k - 1) < at(v, off + k + 1));
        let pk = if down { k + 1 } else { k - 1 };
        let px = at(v, off + pk);
        let py = px - pk;
        while x > px && y > py {
            x -= 1;
            y -= 1;
            pairs.push((x as usize, y as usize));
        }
        x = px;
        y = py;
    }
    while x > 0 && y > 0 {
        x -= 1;
        y -= 1;
        pairs.push((x as usize, y as usize));
    }
    pairs.reverse();
    Some(pairs)
}

/// One step of an alignment: a match, or a stretch where the two sequences differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Match(usize, usize),
    /// Items of the old sequence and of the new one that have no match (either range may be empty).
    Gap(Range<usize>, Range<usize>),
}

/// The alignment of two sequences as matches and the gaps between them, in order.
pub fn align<T: Eq + Hash>(a: &[T], b: &[T], ctx: &Ctx) -> Vec<Step> {
    let mut steps = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (x, y) in lcs(a, b, ctx) {
        if x > i || y > j {
            steps.push(Step::Gap(i..x, j..y));
        }
        steps.push(Step::Match(x, y));
        i = x + 1;
        j = y + 1;
    }
    if a.len() > i || b.len() > j {
        steps.push(Step::Gap(i..a.len(), j..b.len()));
    }
    steps
}

/// What happened to the items of a gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pair {
    /// An old item and the new item it became.
    Both(usize, usize),
    Old(usize),
    New(usize),
}

/// How to pair the unmatched items of a gap.
pub struct Pairing<'a> {
    /// Whether two items may be paired at all (a paragraph and a table may not).
    pub compatible: &'a dyn Fn(usize, usize) -> bool,
    /// How alike two items are, 0 to 1.
    pub similarity: &'a dyn Fn(usize, usize) -> f64,
    /// Least similarity for pairing when the old and new items differ in number.
    pub threshold: f64,
    /// Least similarity for pairing when there are as many old as new items (paired in order).
    pub equal_min: f64,
    /// About how many comparisons pairing by similarity takes; over `MAX_PAIR_WORK` nothing is paired.
    pub cost: usize,
}

/// Pair the unmatched old and new items of a gap, in order.
pub fn pair_in_gap(old: &[usize], new: &[usize], p: &Pairing, ctx: &Ctx) -> Vec<Pair> {
    let mut out = Vec::new();
    if old.len() == new.len() {
        for (&i, &j) in old.iter().zip(new) {
            if (p.compatible)(i, j) && (p.similarity)(i, j) >= p.equal_min {
                out.push(Pair::Both(i, j));
            } else {
                out.push(Pair::Old(i));
                out.push(Pair::New(j));
            }
            if ctx.tick() {
                break;
            }
        }
        return out;
    }
    if p.cost > MAX_PAIR_WORK {
        out.extend(old.iter().map(|&i| Pair::Old(i)));
        out.extend(new.iter().map(|&j| Pair::New(j)));
        return out;
    }
    let mut next = 0usize;
    for &i in old {
        let mut best: Option<(usize, f64)> = None;
        if !ctx.expired() {
            for (pos, &j) in new.iter().enumerate().skip(next) {
                if ctx.tick() {
                    break;
                }
                if !(p.compatible)(i, j) {
                    continue;
                }
                let s = (p.similarity)(i, j);
                if s >= p.threshold && best.is_none_or(|(_, b)| s > b) {
                    best = Some((pos, s));
                }
            }
        }
        match best {
            Some((pos, _)) => {
                out.extend(
                    new.iter()
                        .enumerate()
                        .skip(next)
                        .take(pos - next)
                        .map(|(_, &j)| Pair::New(j)),
                );
                if let Some(&j) = new.get(pos) {
                    out.push(Pair::Both(i, j));
                }
                next = pos + 1;
            }
            None => out.push(Pair::Old(i)),
        }
    }
    out.extend(new.iter().skip(next).map(|&j| Pair::New(j)));
    out
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(c, '\u{200c}' | '\u{200d}')
        || matches!(
            get_general_category(c),
            G::NonspacingMark | G::SpacingMark | G::EnclosingMark
        )
}

/// Characters that stay inside a number when a digit is on both sides: separators of thousands and decimals
/// (including Arabic ones and narrow or no-break spaces), and the dashes, slashes and colons of dates and times.
fn is_number_joiner(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | '\u{66b}' | '\u{66c}' | '\'' | '\u{a0}' | '\u{202f}' | '-' | '/' | ':'
    )
}

/// Words, runs of whitespace and single other characters, in the order they are in the text. Arabic and
/// other scripts are cut at the same places as Latin text; nothing is reordered or normalized. A number
/// (12.500, 1,200, 2026-11-27, ٣٠٫٥) is one word.
pub fn tokens(s: &str) -> Vec<&str> {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut out = Vec::new();
    let mut start = 0;
    let mut class: Option<u8> = None;
    for (n, &(i, c)) in chars.iter().enumerate() {
        let inside_number = is_number_joiner(c)
            && n > 0
            && chars.get(n - 1).is_some_and(|&(_, p)| p.is_numeric())
            && chars.get(n + 1).is_some_and(|&(_, q)| q.is_numeric());
        let k = if is_word_char(c) || inside_number {
            0
        } else if is_space(c) {
            1
        } else {
            2
        };
        match class {
            Some(prev) if prev == k && k != 2 => {}
            Some(_) => {
                out.extend(s.get(start..i));
                start = i;
                class = Some(k);
            }
            None => class = Some(k),
        }
    }
    if class.is_some() {
        out.extend(s.get(start..));
    }
    out
}

/// The words of a text, sorted: what `dice` compares.
pub fn sorted_words<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut w: Vec<&str> = texts
        .into_iter()
        .flat_map(tokens)
        .filter(|t| t.chars().next().is_some_and(is_word_char))
        .collect();
    w.sort_unstable();
    w
}

/// How alike two texts are from their sorted words, 0 to 1: the share of words they have in common.
/// Texts without words are alike only when equal (`same`).
pub fn dice(wa: &[&str], wb: &[&str], same: bool) -> f64 {
    if wa.is_empty() && wb.is_empty() {
        return if same { 1.0 } else { 0.0 };
    }
    let (mut i, mut j, mut common) = (0, 0, 0usize);
    while let (Some(x), Some(y)) = (wa.get(i), wb.get(j)) {
        match x.cmp(y) {
            std::cmp::Ordering::Equal => {
                common += 1;
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
        }
    }
    (2 * common) as f64 / (wa.len() + wb.len()) as f64
}

fn push_span(spans: &mut Vec<WordSpan>, op: SpanOp, text: &str) {
    if text.is_empty() {
        return;
    }
    match spans.last_mut() {
        Some(last) if last.op == op => last.text.push_str(text),
        _ => spans.push(WordSpan {
            op,
            text: text.to_string(),
        }),
    }
}

/// Word-level spans turning `old` into `new`: equal, deleted and inserted text, in order. Joining the equal
/// and deleted spans gives `old`; the equal and inserted spans give `new`.
pub fn word_spans(old: &str, new: &str, ctx: &Ctx) -> Vec<WordSpan> {
    let (ta, tb) = (tokens(old), tokens(new));
    let mut spans = Vec::new();
    let (mut i, mut j) = (0, 0);
    let flush = |spans: &mut Vec<WordSpan>, i: usize, x: usize, j: usize, y: usize| {
        push_span(
            spans,
            SpanOp::Delete,
            &ta.get(i..x).unwrap_or_default().concat(),
        );
        push_span(
            spans,
            SpanOp::Insert,
            &tb.get(j..y).unwrap_or_default().concat(),
        );
    };
    for (x, y) in lcs(&ta, &tb, ctx) {
        flush(&mut spans, i, x, j, y);
        push_span(
            &mut spans,
            SpanOp::Equal,
            ta.get(x).copied().unwrap_or_default(),
        );
        i = x + 1;
        j = y + 1;
    }
    flush(&mut spans, i, ta.len(), j, tb.len());
    fold_small_equals(spans)
}

/// A single punctuation mark left "equal" between two changed stretches (the dot of 12.500 → 13.750) is
/// part of the change, not a landmark: it is folded into the deleted and inserted text around it.
fn fold_small_equals(spans: Vec<WordSpan>) -> Vec<WordSpan> {
    fn flush(out: &mut Vec<WordSpan>, del: &mut String, ins: &mut String) {
        push_span(out, SpanOp::Delete, del);
        push_span(out, SpanOp::Insert, ins);
        del.clear();
        ins.clear();
    }
    let mut out = Vec::new();
    let (mut del, mut ins) = (String::new(), String::new());
    let mut held: Option<String> = None;
    for s in spans {
        match s.op {
            SpanOp::Delete | SpanOp::Insert => {
                if let Some(h) = held.take() {
                    del.push_str(&h);
                    ins.push_str(&h);
                }
                if s.op == SpanOp::Delete {
                    del.push_str(&s.text);
                } else {
                    ins.push_str(&s.text);
                }
            }
            SpanOp::Equal => {
                if let Some(h) = held.take() {
                    flush(&mut out, &mut del, &mut ins);
                    push_span(&mut out, SpanOp::Equal, &h);
                }
                let mut chars = s.text.chars();
                let single_mark = matches!(
                    (chars.next(), chars.next()),
                    (Some(c), None) if !c.is_whitespace()
                );
                if single_mark && !(del.is_empty() && ins.is_empty()) {
                    held = Some(s.text);
                } else {
                    flush(&mut out, &mut del, &mut ins);
                    push_span(&mut out, SpanOp::Equal, &s.text);
                }
            }
        }
    }
    flush(&mut out, &mut del, &mut ins);
    if let Some(h) = held {
        push_span(&mut out, SpanOp::Equal, &h);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_sequences_with_many_edits_still_align() {
        let ctx = Ctx::new(None);
        let a: Vec<usize> = (0..6000).collect();
        // Every tenth item replaced: 600 edits (1200 steps) is beyond Myers' cap.
        let b: Vec<usize> = a
            .iter()
            .map(|&x| if x % 10 == 5 { x + 100_000 } else { x })
            .collect();
        let pairs = lcs(&a, &b, &ctx);
        assert_eq!(pairs.len(), 5400);
        assert!(pairs.iter().all(|&(i, j)| i == j));
        let mut c = a.clone();
        c.insert(3000, 999_999);
        assert_eq!(lcs(&a, &c, &ctx).len(), 6000);
    }

    #[test]
    fn numbers_are_one_word() {
        assert_eq!(tokens("a 12.500 b"), vec!["a", " ", "12.500", " ", "b"]);
        assert_eq!(tokens("1,200"), vec!["1,200"]);
        assert_eq!(tokens("2026-11-27"), vec!["2026-11-27"]);
        assert_eq!(tokens("10:30"), vec!["10:30"]);
        assert_eq!(tokens("٣٠٫٥"), vec!["٣٠٫٥"]);
        assert_eq!(tokens("1\u{a0}200"), vec!["1\u{a0}200"]);
        assert_eq!(tokens("1\u{202f}200"), vec!["1\u{202f}200"]);
        assert_eq!(tokens("1'200"), vec!["1'200"]);
        assert_eq!(tokens("3/4"), vec!["3/4"]);
    }

    #[test]
    fn punctuation_next_to_words_still_splits() {
        assert_eq!(
            tokens("end. Next, one-two"),
            vec!["end", ".", " ", "Next", ",", " ", "one", "-", "two"]
        );
        assert_eq!(tokens("(12)"), vec!["(", "12", ")"]);
        assert_eq!(tokens("12."), vec!["12", "."]);
    }

    #[test]
    fn a_changed_number_is_one_change() {
        let ctx = Ctx::new(None);
        for (old, new) in [("12.500", "13.750"), ("1,200", "1,350"), ("٣٠٫٥", "٣١٫٥")] {
            let s = word_spans(old, new, &ctx);
            assert_eq!(
                s.iter().map(|x| x.op).collect::<Vec<_>>(),
                vec![SpanOp::Delete, SpanOp::Insert],
                "{old} -> {new}: {s:?}"
            );
        }
    }

    #[test]
    fn a_lone_mark_between_changes_is_folded_in() {
        let ctx = Ctx::new(None);
        // Different tokens that happen to share one mark in between.
        let s = word_spans("ab/cd", "xy/zw", &ctx);
        assert_eq!(s.len(), 2, "{s:?}");
        let (old, new): (String, String) = (
            s.iter()
                .filter(|x| x.op != SpanOp::Insert)
                .map(|x| x.text.as_str())
                .collect(),
            s.iter()
                .filter(|x| x.op != SpanOp::Delete)
                .map(|x| x.text.as_str())
                .collect(),
        );
        assert_eq!((old.as_str(), new.as_str()), ("ab/cd", "xy/zw"));
        // Spaces between words stay as landmarks.
        let s = word_spans("big dog", "red cat", &ctx);
        assert!(
            s.iter().any(|x| x.op == SpanOp::Equal && x.text == " "),
            "{s:?}"
        );
    }

    #[test]
    fn increasing_subsequence() {
        assert_eq!(increasing(&[3, 1, 2, 5, 4, 6]).len(), 4);
        assert!(increasing(&[]).is_empty());
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod work_tests {
    use super::*;

    #[test]
    fn identical_lines_with_scattered_edits_are_bounded() {
        let ctx = Ctx::new(None);
        let a: Vec<&str> = vec!["same"; 20_000];
        let mut b = a.clone();
        for k in 0..1500 {
            if let Some(x) = b.get_mut(k * 13 + 5) {
                *x = "changed";
            }
        }
        let start = std::time::Instant::now();
        let pairs = lcs(&a, &b, &ctx);
        assert!(start.elapsed().as_secs() < 20, "took {:?}", start.elapsed());
        // Whatever it found is a valid common subsequence.
        assert!(pairs.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1));
        assert!(pairs.iter().all(|&(i, j)| a[i] == b[j]));
    }
}
