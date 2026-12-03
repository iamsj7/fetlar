//! Inline Markdown: emphasis, strikethrough, code spans, links, images, escapes, entities and line breaks.
//!
//! The emphasis rules follow CommonMark's delimiter-run algorithm (flanking runs, the rule of three).

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Node {
    Text(String),
    Code(String),
    Em(Vec<Node>),
    Strong(Vec<Node>),
    Strike(Vec<Node>),
    /// Link text and destination.
    Link(Vec<Node>, String),
    /// Alt text and source.
    Image(String, String),
    Break,
    /// A footnote reference `[^label]`.
    Note(String),
    /// A raw HTML tag that is dropped (its name).
    Html(String),
}

struct Delim {
    ch: char,
    n: usize,
    orig: usize,
    open: bool,
    close: bool,
}

enum Tok {
    N(Node),
    D(Delim),
    /// `[` or `![`; `at` is where the text after it starts.
    Open {
        image: bool,
        at: usize,
    },
}

/// Link reference definitions: normalised label to destination.
pub(super) type Refs = HashMap<String, String>;

pub(super) fn label(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn is_punct(c: char) -> bool {
    !c.is_alphanumeric() && !c.is_whitespace()
}

pub(super) fn parse(src: &str, refs: &Refs) -> Vec<Node> {
    let ch: Vec<char> = src.chars().collect();
    let mut toks: Vec<Tok> = Vec::new();
    let mut buf = String::new();
    let mut i = 0;
    // Positions in `toks` of the `[` markers still open.
    let mut brackets: Vec<usize> = Vec::new();
    // How many of `brackets` (from the bottom) can no longer open a link.
    let mut spent = 0usize;
    // Characters that scans ahead may still read (closing backticks, `>`, link destinations). Normal text
    // never comes near it; it bounds the work of text built to make those scans fail again and again.
    let mut work = 16 * ch.len() + 65_536;

    macro_rules! flush {
        () => {
            if !buf.is_empty() {
                toks.push(Tok::N(Node::Text(std::mem::take(&mut buf))));
            }
        };
    }

    while i < ch.len() {
        let c = ch[i];
        match c {
            '\\' => match ch.get(i + 1) {
                Some('\n') => {
                    flush!();
                    toks.push(Tok::N(Node::Break));
                    i += 2;
                    while ch.get(i) == Some(&' ') {
                        i += 1;
                    }
                }
                Some(&n) if n.is_ascii_punctuation() => {
                    buf.push(n);
                    i += 2;
                }
                _ => {
                    buf.push('\\');
                    i += 1;
                }
            },
            '`' => {
                let n = run_len(&ch, i, '`');
                match find_closing_ticks(&ch, i + n, n, &mut work) {
                    Some(end) => {
                        flush!();
                        let raw: String = ch[i + n..end].iter().collect();
                        let mut s = raw.replace('\n', " ");
                        if s.len() > 2
                            && s.starts_with(' ')
                            && s.ends_with(' ')
                            && !s.chars().all(|c| c == ' ')
                        {
                            s = s[1..s.len() - 1].to_string();
                        }
                        toks.push(Tok::N(Node::Code(s)));
                        i = end + n;
                    }
                    None => {
                        for _ in 0..n {
                            buf.push('`');
                        }
                        i += n;
                    }
                }
            }
            '&' => match entity(&ch, i) {
                Some((s, next)) => {
                    buf.push_str(&s);
                    i = next;
                }
                None => {
                    buf.push('&');
                    i += 1;
                }
            },
            '<' => match angle(&ch, i, &mut work) {
                Some((Angle::Link(url), next)) => {
                    flush!();
                    let shown = url.strip_prefix("mailto:").unwrap_or(&url).to_string();
                    toks.push(Tok::N(Node::Link(vec![Node::Text(shown)], url)));
                    i = next;
                }
                Some((Angle::Break, next)) => {
                    flush!();
                    toks.push(Tok::N(Node::Break));
                    i = next;
                }
                Some((Angle::Skip, next)) => i = next,
                Some((Angle::Tag(name), next)) => {
                    flush!();
                    toks.push(Tok::N(Node::Html(name)));
                    i = next;
                }
                None => {
                    buf.push('<');
                    i += 1;
                }
            },
            '*' | '_' | '~' => {
                let n = run_len(&ch, i, c);
                if c == '~' && n != 2 {
                    for _ in 0..n {
                        buf.push('~');
                    }
                    i += n;
                    continue;
                }
                let prev = if i == 0 { ' ' } else { ch[i - 1] };
                let next = ch.get(i + n).copied().unwrap_or(' ');
                let (pw, nw) = (prev.is_whitespace(), next.is_whitespace());
                let (pp, np) = (is_punct(prev), is_punct(next));
                let left = !nw && (!np || pw || pp);
                let right = !pw && (!pp || nw || np);
                let (open, close) = if c == '_' {
                    (left && (!right || pp), right && (!left || np))
                } else {
                    (left, right)
                };
                flush!();
                toks.push(Tok::D(Delim {
                    ch: c,
                    n,
                    orig: n,
                    open,
                    close,
                }));
                i += n;
            }
            '!' if ch.get(i + 1) == Some(&'[') => {
                flush!();
                brackets.push(toks.len());
                toks.push(Tok::Open {
                    image: true,
                    at: i + 2,
                });
                i += 2;
            }
            '[' if ch.get(i + 1) == Some(&'^') && note_label(&ch, i).is_some() => {
                let (label, next) = note_label(&ch, i).unwrap_or_default();
                flush!();
                toks.push(Tok::N(Node::Note(label)));
                i = next;
            }
            '[' => {
                flush!();
                brackets.push(toks.len());
                toks.push(Tok::Open {
                    image: false,
                    at: i + 1,
                });
                i += 1;
            }
            ']' => {
                let Some(&pos) = brackets.last() else {
                    buf.push(']');
                    i += 1;
                    continue;
                };
                let (image, at) = match &toks[pos] {
                    Tok::Open { image, at } => (*image, *at),
                    _ => (false, 0),
                };
                brackets.pop();
                // The `[` below `spent` sit before a finished link: they cannot start another.
                spent = spent.min(brackets.len());
                let active = image || brackets.len() >= spent;
                flush!();
                let target = if active {
                    link_target(&ch, i + 1, at, refs, &mut work)
                } else {
                    None
                };
                match target {
                    Some((url, next)) => {
                        let inner: Vec<Tok> = toks.drain(pos + 1..).collect();
                        toks.pop(); // the opener
                        let kids = emphasis(inner);
                        if image {
                            toks.push(Tok::N(Node::Image(plain(&kids), url)));
                        } else {
                            toks.push(Tok::N(Node::Link(kids, url)));
                            // A link cannot hold a link: the `[` before this one are spent.
                            spent = brackets.len();
                        }
                        i = next;
                    }
                    None => {
                        toks[pos] = Tok::N(Node::Text(if image { "![" } else { "[" }.into()));
                        buf.push(']');
                        i += 1;
                    }
                }
            }
            '\n' => {
                while buf.ends_with(' ') && !buf.ends_with("  ") {
                    buf.pop();
                }
                let hard = buf.ends_with("  ");
                while buf.ends_with(' ') {
                    buf.pop();
                }
                if hard {
                    flush!();
                    toks.push(Tok::N(Node::Break));
                } else {
                    buf.push(' ');
                }
                i += 1;
                while ch.get(i) == Some(&' ') {
                    i += 1;
                }
            }
            'h' if brackets.is_empty()
                && (i == 0 || !ch[i - 1].is_alphanumeric())
                && (starts_with(&ch, i, "http://") || starts_with(&ch, i, "https://")) =>
            {
                let mut end = i;
                while end < ch.len() && !ch[end].is_whitespace() && ch[end] != '<' {
                    end += 1;
                }
                let mut opens = ch[i..end].iter().filter(|&&c| c == '(').count();
                let mut closes = ch[i..end].iter().filter(|&&c| c == ')').count();
                while end > i {
                    let last = ch[end - 1];
                    if "?!.,:;*_~'\"".contains(last) || (last == ')' && closes > opens) {
                        match last {
                            '(' => opens -= 1,
                            ')' => closes -= 1,
                            _ => {}
                        }
                        end -= 1;
                    } else {
                        break;
                    }
                }
                let url: String = ch[i..end].iter().collect();
                if url.len() > "https://".len() {
                    flush!();
                    toks.push(Tok::N(Node::Link(vec![Node::Text(url.clone())], url)));
                    i = end;
                } else {
                    buf.push('h');
                    i += 1;
                }
            }
            _ => {
                buf.push(c);
                i += 1;
            }
        }
    }
    flush!();
    emphasis(toks)
}

/// The position of the first `c` at or after `from`, as long as `work` lasts.
fn find_char(ch: &[char], from: usize, c: char, work: &mut usize) -> Option<usize> {
    let mut k = from;
    while k < ch.len() {
        *work = work.checked_sub(1)?;
        if ch[k] == c {
            return Some(k);
        }
        k += 1;
    }
    None
}

fn starts_with(ch: &[char], i: usize, pat: &str) -> bool {
    pat.chars()
        .enumerate()
        .all(|(k, p)| ch.get(i + k) == Some(&p))
}

fn run_len(ch: &[char], i: usize, c: char) -> usize {
    ch[i..].iter().take_while(|&&x| x == c).count()
}

fn find_closing_ticks(ch: &[char], from: usize, n: usize, work: &mut usize) -> Option<usize> {
    let mut i = from;
    while i < ch.len() {
        *work = work.checked_sub(1)?;
        if ch[i] == '`' {
            let m = run_len(ch, i, '`');
            if m == n {
                return Some(i);
            }
            i += m;
        } else {
            i += 1;
        }
    }
    None
}

/// Plain text of a node list (image alt text).
/// How deep emphasis may nest inside one paragraph.
const MAX_INLINE_DEPTH: usize = 32;

/// The nesting depth of `nodes` (trees built here never exceed `MAX_INLINE_DEPTH + 1`).
fn depth(nodes: &[Node]) -> usize {
    nodes
        .iter()
        .map(|n| match n {
            Node::Em(k) | Node::Strong(k) | Node::Strike(k) | Node::Link(k, _) => 1 + depth(k),
            _ => 0,
        })
        .max()
        .unwrap_or(0)
}

pub(super) fn plain(nodes: &[Node]) -> String {
    let mut s = String::new();
    for n in nodes {
        match n {
            Node::Text(t) | Node::Code(t) => s.push_str(t),
            Node::Em(k) | Node::Strong(k) | Node::Strike(k) | Node::Link(k, _) => {
                s.push_str(&plain(k))
            }
            Node::Image(alt, _) => s.push_str(alt),
            Node::Break => s.push(' '),
            Node::Note(_) | Node::Html(_) => {}
        }
    }
    s
}

// ------------------------------------------------------------------------------------------ emphasis

fn flatten(toks: Vec<Tok>) -> Vec<Node> {
    let mut out: Vec<Node> = Vec::new();
    for t in toks {
        let n = match t {
            Tok::N(n) => n,
            Tok::D(d) => Node::Text(d.ch.to_string().repeat(d.n)),
            Tok::Open { image, .. } => Node::Text(if image { "![" } else { "[" }.into()),
        };
        match (out.last_mut(), n) {
            (Some(Node::Text(a)), Node::Text(b)) => a.push_str(&b),
            (_, n) => out.push(n),
        }
    }
    out
}

/// Sentinel for "no slot".
const NONE: usize = usize::MAX;

/// CommonMark's "process emphasis" over a doubly linked list of slots, so a match costs time in proportion
/// to what it wraps, and with `openers_bottom` per (character, can open, length mod 3) so a closer that
/// finds no opener is not searched for again by the closers after it. The whole pass is linear.
fn emphasis(toks: Vec<Tok>) -> Vec<Node> {
    // Slot 0 is the head of the token list; token k is slot k + 1. `prev`/`next` link every token that is
    // still in the list, `dprev`/`dnext` only the delimiters, in document order (slot numbers of delimiters
    // grow with their position).
    let mut slots: Vec<Tok> = Vec::with_capacity(toks.len() + 1);
    slots.push(Tok::N(Node::Text(String::new())));
    slots.extend(toks);
    let count = slots.len();
    let mut prev: Vec<usize> = (0..count).map(|k| k.wrapping_sub(1)).collect();
    let mut next: Vec<usize> = (0..count)
        .map(|k| if k + 1 < count { k + 1 } else { NONE })
        .collect();
    prev[0] = NONE;
    let mut depths: Vec<usize> = slots
        .iter()
        .map(|t| match t {
            Tok::N(n) => depth(std::slice::from_ref(n)),
            _ => 0,
        })
        .collect();
    let mut dprev = vec![NONE; count];
    let mut dnext = vec![NONE; count];
    let mut first = NONE;
    let mut last = NONE;
    for (k, t) in slots.iter().enumerate() {
        if matches!(t, Tok::D(_)) {
            dprev[k] = last;
            if last == NONE {
                first = k;
            } else {
                dnext[last] = k;
            }
            last = k;
        }
    }
    // Remove delimiter `k` from the delimiter list.
    macro_rules! unlink_delim {
        ($k:expr) => {{
            let k = $k;
            let (p, n) = (dprev[k], dnext[k]);
            if p != NONE {
                dnext[p] = n;
            }
            if n != NONE {
                dprev[n] = p;
            }
        }};
    }
    // Remove slot `k` from the token list.
    macro_rules! unlink_tok {
        ($k:expr) => {{
            let k = $k;
            let (p, n) = (prev[k], next[k]);
            next[p] = n;
            if n != NONE {
                prev[n] = p;
            }
        }};
    }
    let mut bottoms: HashMap<(char, bool, usize), usize> = HashMap::new();
    let mut cur = first;
    while cur != NONE {
        let (ch, can_open, orig, n_close) = match &slots[cur] {
            Tok::D(d) if d.close && d.n > 0 => (d.ch, d.open, d.orig, d.n),
            _ => {
                cur = dnext[cur];
                continue;
            }
        };
        let key = (ch, can_open, orig % 3);
        let bottom = bottoms.get(&key).copied();
        let mut found = NONE;
        let mut j = dprev[cur];
        while j != NONE && bottom.is_none_or(|b| j > b) {
            if let Tok::D(o) = &slots[j] {
                if o.ch == ch && o.open && o.n > 0 {
                    let odd = (can_open || o.close)
                        && (o.orig + orig) % 3 == 0
                        && !(o.orig % 3 == 0 && orig % 3 == 0);
                    if !odd && (ch != '~' || (o.n >= 2 && n_close >= 2)) {
                        found = j;
                        break;
                    }
                }
            }
            j = dprev[j];
        }
        if found == NONE {
            if dprev[cur] != NONE {
                bottoms.insert(key, dprev[cur]);
            }
            let after = dnext[cur];
            if !can_open {
                if let Tok::D(d) = &mut slots[cur] {
                    d.close = false;
                }
                unlink_delim!(cur);
            }
            cur = after;
            continue;
        }
        let j = found;
        let on = match &slots[j] {
            Tok::D(o) => o.n,
            _ => 0,
        };
        let used = if ch == '~' || (on >= 2 && n_close >= 2) {
            2
        } else {
            1
        };
        // What the pair wraps leaves the list; delimiters between them become literal text.
        let mut inner: Vec<Tok> = Vec::new();
        let mut inner_depth = 0;
        let mut k = next[j];
        while k != cur {
            inner_depth = inner_depth.max(depths[k]);
            inner.push(std::mem::replace(
                &mut slots[k],
                Tok::N(Node::Text(String::new())),
            ));
            k = next[k];
        }
        dnext[j] = cur;
        dprev[cur] = j;
        let kids = flatten(inner);
        // Past MAX_INLINE_DEPTH the text is kept without more formatting, so a hostile run of
        // delimiters cannot build a tree deep enough to exhaust the stack when it is walked or dropped.
        let (node, node_depth) = if inner_depth >= MAX_INLINE_DEPTH {
            (Node::Text(plain(&kids)), 0)
        } else {
            (
                match (ch, used) {
                    ('~', _) => Node::Strike(kids),
                    (_, 2) => Node::Strong(kids),
                    _ => Node::Em(kids),
                },
                inner_depth + 1,
            )
        };
        let s = slots.len();
        slots.push(Tok::N(node));
        depths.push(node_depth);
        prev.push(j);
        next.push(cur);
        dprev.push(NONE);
        dnext.push(NONE);
        next[j] = s;
        prev[cur] = s;
        if let Tok::D(o) = &mut slots[j] {
            o.n -= used;
        }
        if let Tok::D(c) = &mut slots[cur] {
            c.n -= used;
        }
        let closer_done = matches!(&slots[cur], Tok::D(c) if c.n == 0);
        let after = dnext[cur];
        if closer_done {
            unlink_tok!(cur);
            unlink_delim!(cur);
        }
        if matches!(&slots[j], Tok::D(o) if o.n == 0) {
            unlink_tok!(j);
            unlink_delim!(j);
        }
        // Carry on at the closer when anything is left of it, else at what followed it.
        if closer_done {
            cur = after;
        }
    }
    let mut out = Vec::new();
    let mut k = next[0];
    while k != NONE {
        out.push(std::mem::replace(
            &mut slots[k],
            Tok::N(Node::Text(String::new())),
        ));
        k = next[k];
    }
    flatten(out)
}

// ------------------------------------------------------------------------------------------- links

/// The destination of a link whose text is `ch[open..at - 1]` (its `]` is at `ch[at - 1]`), and where the
/// text goes on.
fn link_target(
    ch: &[char],
    at: usize,
    open: usize,
    refs: &Refs,
    work: &mut usize,
) -> Option<(String, usize)> {
    let inner = |work: &mut usize| -> Option<String> {
        *work = work.checked_sub(at - open)?;
        Some(ch[open..at - 1].iter().collect())
    };
    match ch.get(at) {
        Some('(') => {
            if let Some(r) = inline_dest(ch, at, work) {
                return Some(r);
            }
        }
        Some('[') => {
            let end = find_char(ch, at + 1, ']', work)?;
            let raw: String = ch[at + 1..end].iter().collect();
            let key = if raw.trim().is_empty() {
                if refs.is_empty() {
                    return None;
                }
                label(&inner(work)?)
            } else {
                label(&raw)
            };
            return refs.get(&key).map(|u| (u.clone(), end + 1));
        }
        _ => {}
    }
    if refs.is_empty() {
        return None;
    }
    refs.get(&label(&inner(work)?)).map(|u| (u.clone(), at))
}

/// `(url "title")` starting at the `(`.
fn inline_dest(ch: &[char], at: usize, work: &mut usize) -> Option<(String, usize)> {
    let mut i = at + 1;
    let skip_ws = |i: &mut usize| {
        while ch.get(*i).is_some_and(|c| c.is_whitespace()) {
            *i += 1;
        }
    };
    skip_ws(&mut i);
    let mut url = String::new();
    if ch.get(i) == Some(&'<') {
        i += 1;
        while let Some(&c) = ch.get(i) {
            *work = work.checked_sub(1)?;
            match c {
                '>' => break,
                '\n' | '<' => return None,
                '\\' if ch.get(i + 1).is_some_and(|c| c.is_ascii_punctuation()) => {
                    url.push(ch[i + 1]);
                    i += 2;
                }
                _ => {
                    url.push(c);
                    i += 1;
                }
            }
        }
        if ch.get(i) != Some(&'>') {
            return None;
        }
        i += 1;
    } else {
        let mut depth = 0;
        while let Some(&c) = ch.get(i) {
            *work = work.checked_sub(1)?;
            match c {
                c if c.is_whitespace() => break,
                '(' => {
                    depth += 1;
                    url.push(c);
                }
                ')' => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    url.push(c);
                }
                '\\' if ch.get(i + 1).is_some_and(|c| c.is_ascii_punctuation()) => {
                    url.push(ch[i + 1]);
                    i += 1;
                }
                _ => url.push(c),
            }
            i += 1;
        }
    }
    skip_ws(&mut i);
    if let Some(&q) = ch.get(i) {
        if q == '"' || q == '\'' || q == '(' {
            let close = if q == '(' { ')' } else { q };
            i += 1;
            while ch.get(i).is_some_and(|&c| c != close) {
                *work = work.checked_sub(1)?;
                i += 1;
            }
            ch.get(i)?;
            i += 1;
            skip_ws(&mut i);
        }
    }
    (ch.get(i) == Some(&')')).then_some((url, i + 1))
}

/// A footnote reference at `i` (`[^label]`): the label and where the text goes on.
fn note_label(ch: &[char], i: usize) -> Option<(String, usize)> {
    let mut k = i + 2;
    let mut label = String::new();
    while let Some(&c) = ch.get(k) {
        if c == ']' {
            return (!label.is_empty() && label.chars().count() <= 64).then_some((label, k + 1));
        }
        if c.is_whitespace() || c == '[' || c == '^' || label.chars().count() > 64 {
            return None;
        }
        label.push(c);
        k += 1;
    }
    None
}

/// `text` with its HTML entities (`&amp;`, `&#39;`) replaced.
pub(super) fn decode_entities(text: &str) -> String {
    let ch: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < ch.len() {
        if ch[i] == '&' {
            if let Some((s, next)) = entity(&ch, i) {
                out.push_str(&s);
                i = next;
                continue;
            }
        }
        out.push(ch[i]);
        i += 1;
    }
    out
}

// -------------------------------------------------------------------------------------- <...> things

enum Angle {
    Link(String),
    Break,
    /// A comment: nothing is shown.
    Skip,
    /// Any other tag (its lower-case name).
    Tag(String),
}

fn angle(ch: &[char], i: usize, work: &mut usize) -> Option<(Angle, usize)> {
    if starts_with(ch, i, "<!--") {
        // A comment may hold a `>`: look for `-->`.
        let mut k = i + 4;
        while k + 2 < ch.len() && !starts_with(ch, k, "-->") {
            *work = work.checked_sub(1)?;
            k += 1;
        }
        return starts_with(ch, k, "-->").then_some((Angle::Skip, k + 3));
    }
    let end = find_char(ch, i + 1, '>', work)?;
    let inner: String = ch[i + 1..end].iter().collect();
    let lower = inner.to_ascii_lowercase();
    if !inner.contains(char::is_whitespace)
        && (lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("mailto:"))
    {
        return Some((Angle::Link(inner), end + 1));
    }
    if let Some((user, host)) = inner.split_once('@') {
        if !user.is_empty()
            && host.contains('.')
            && !inner.contains(char::is_whitespace)
            && !inner.contains([':', '<', '/'])
        {
            return Some((Angle::Link(format!("mailto:{inner}")), end + 1));
        }
    }
    let tag = lower.trim_start_matches('/');
    let name: String = tag
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    if name == "br" && !lower.starts_with('/') {
        return Some((Angle::Break, end + 1));
    }
    Some((Angle::Tag(name), end + 1))
}

// ------------------------------------------------------------------------------------------ entities

fn entity(ch: &[char], i: usize) -> Option<(String, usize)> {
    let semi = ch[i + 1..].iter().take(32).position(|&c| c == ';')? + i + 1;
    let name: String = ch[i + 1..semi].iter().collect();
    let c = if let Some(num) = name.strip_prefix('#') {
        let code = match num.strip_prefix(['x', 'X']) {
            Some(h) => u32::from_str_radix(h, 16).ok()?,
            None => num.parse::<u32>().ok()?,
        };
        char::from_u32(code)
            .filter(|&c| c != '\0')
            .unwrap_or('\u{FFFD}')
    } else {
        named_entity(&name)?
    };
    Some((c.to_string(), semi + 1))
}

fn named_entity(n: &str) -> Option<char> {
    Some(match n {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{A0}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "laquo" => '«',
        "raquo" => '»',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "sect" => '§',
        "para" => '¶',
        "deg" => '°',
        "plusmn" => '±',
        "times" => '×',
        "divide" => '÷',
        "middot" => '·',
        "bull" => '•',
        "larr" => '←',
        "rarr" => '→',
        "uarr" => '↑',
        "darr" => '↓',
        "ne" => '≠',
        "le" => '≤',
        "ge" => '≥',
        "frac12" => '½',
        "micro" => 'µ',
        "shy" => '\u{AD}',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "lrm" => '\u{200E}',
        "rlm" => '\u{200F}',
        _ => return None,
    })
}
