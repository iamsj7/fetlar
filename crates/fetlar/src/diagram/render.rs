//! The text form of a diagram (spec 6.4): numbered steps and links, with symbols and numbers only.
//!
//! `◇` marks a decision, `→ n` a link to step n, `— n` an undirected link, `≈` a link found by position and
//! `⟨…⟩` the lane a step sits in. No word is added to the file's own text.

use crate::model::{DEdge, DNode, Diagram, DiagramKind, Found, Role};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

/// One line per step. Node ids are in reading order (right to left on right-to-left pages, as the reader
/// that built the diagram numbered them), so ties are broken by id and the text is never mirrored.
pub(crate) fn lines(d: &Diagram, rtl: bool) -> Vec<String> {
    lines_with(d, rtl, &|t| t.to_string())
}

/// [`lines`] with `f` applied to every piece of the file's own text (node, label and lane titles), so that
/// Markdown can escape them while the symbols and step numbers stay literal.
pub(crate) fn lines_with(d: &Diagram, _rtl: bool, f: &dyn Fn(&str) -> String) -> Vec<String> {
    if d.kind == DiagramKind::Hierarchy {
        if let Some(l) = hierarchy(d, f) {
            return l;
        }
    }
    numbered(d, f)
}

fn lane_suffix(d: &Diagram, n: &DNode, f: &dyn Fn(&str) -> String) -> String {
    n.lane
        .and_then(|l| d.lanes.iter().find(|x| x.id == l))
        .filter(|l| !l.title.is_empty())
        .map(|l| format!(" \u{27e8}{}\u{27e9}", f(&l.title)))
        .unwrap_or_default()
}

/// Topological order (Kahn); ties by id; a cycle is broken at the earliest-read node left.
fn walk_order(d: &Diagram) -> Vec<u32> {
    let mut indeg: HashMap<u32, usize> = d.nodes.iter().map(|n| (n.id, 0)).collect();
    let mut out: HashMap<u32, Vec<u32>> = HashMap::new();
    for e in d.edges.iter().filter(|e| e.directed) {
        if e.from != e.to && indeg.contains_key(&e.from) && indeg.contains_key(&e.to) {
            out.entry(e.from).or_default().push(e.to);
            if let Some(c) = indeg.get_mut(&e.to) {
                *c += 1;
            }
        }
    }
    let mut ready: BinaryHeap<Reverse<u32>> = d
        .nodes
        .iter()
        .filter(|n| indeg.get(&n.id) == Some(&0))
        .map(|n| Reverse(n.id))
        .collect();
    let mut done: HashSet<u32> = HashSet::new();
    let mut order = Vec::with_capacity(d.nodes.len());
    let mut remaining: Vec<u32> = d.nodes.iter().map(|n| n.id).collect();
    remaining.sort_unstable();
    let mut cursor = 0usize;
    while order.len() < d.nodes.len() {
        let next = match ready.pop() {
            Some(Reverse(id)) => id,
            None => {
                // Only cycles are left: break at the earliest-read node not yet placed.
                while remaining.get(cursor).is_some_and(|id| done.contains(id)) {
                    cursor += 1;
                }
                match remaining.get(cursor) {
                    Some(&id) => id,
                    None => break,
                }
            }
        };
        if !done.insert(next) {
            continue;
        }
        order.push(next);
        for &t in out.get(&next).into_iter().flatten() {
            if let Some(c) = indeg.get_mut(&t) {
                *c = c.saturating_sub(1);
                if *c == 0 && !done.contains(&t) {
                    ready.push(Reverse(t));
                }
            }
        }
    }
    order
}

fn numbered(d: &Diagram, f: &dyn Fn(&str) -> String) -> Vec<String> {
    let order = walk_order(d);
    let number: HashMap<u32, usize> = order
        .iter()
        .enumerate()
        .map(|(i, &id)| (id, i + 1))
        .collect();
    let by_id: HashMap<u32, &DNode> = d.nodes.iter().map(|n| (n.id, n)).collect();
    let link = |e: &DEdge, to: usize| {
        let near = if e.found == Found::Near {
            "\u{2248}"
        } else {
            ""
        };
        match &e.label {
            Some(l) => format!("{}: {near}{to}", f(l)),
            None => format!("{near}{to}"),
        }
    };
    order
        .iter()
        .filter_map(|id| by_id.get(id).map(|n| (*id, *n)))
        .map(|(id, n)| {
            let me = number.get(&id).copied().unwrap_or(0);
            let mut directed: Vec<(usize, String)> = Vec::new();
            let mut plain: Vec<(usize, String)> = Vec::new();
            for e in &d.edges {
                let (a, b) = (number.get(&e.from).copied(), number.get(&e.to).copied());
                let (Some(a), Some(b)) = (a, b) else { continue };
                if e.directed && e.from == id {
                    directed.push((b, link(e, b)));
                } else if !e.directed && a.min(b) == me && a != b {
                    let other = if a == me { b } else { a };
                    plain.push((other, link(e, other)));
                }
            }
            directed.sort_by_key(|x| x.0);
            plain.sort_by_key(|x| x.0);
            let mut s = format!(
                "{me}. {}{}",
                if n.role == Role::Decision {
                    "\u{25c7} "
                } else {
                    ""
                },
                f(&n.text)
            );
            let join = |v: &[(usize, String)]| {
                v.iter()
                    .map(|x| x.1.as_str())
                    .collect::<Vec<_>>()
                    .join(" \u{b7} ")
            };
            if !directed.is_empty() {
                s.push_str(&format!(" \u{2192} {}", join(&directed)));
            }
            if !plain.is_empty() {
                s.push_str(&format!(" \u{2014} {}", join(&plain)));
            }
            s.push_str(&lane_suffix(d, n, f));
            s
        })
        .collect()
}

/// A nested `- text` list; None when the graph is not a tree reachable from its roots.
fn hierarchy(d: &Diagram, f: &dyn Fn(&str) -> String) -> Option<Vec<String>> {
    let directed = d.edges.iter().all(|e| e.directed);
    let by_id: HashMap<u32, &DNode> = d.nodes.iter().map(|n| (n.id, n)).collect();
    let mut kids: HashMap<u32, Vec<(u32, &DEdge)>> = HashMap::new();
    let mut has_parent: HashSet<u32> = HashSet::new();
    if directed {
        for e in &d.edges {
            kids.entry(e.from).or_default().push((e.to, e));
            has_parent.insert(e.to);
        }
    }
    let roots: Vec<u32> = if directed {
        d.nodes
            .iter()
            .filter(|n| !has_parent.contains(&n.id))
            .map(|n| n.id)
            .collect()
    } else {
        d.nodes.iter().map(|n| n.id).take(1).collect()
    };
    if !directed {
        // Undirected tree: walk outwards from the first node; each edge once.
        let mut seen: HashSet<u32> = roots.iter().copied().collect();
        let mut stack = roots.clone();
        while let Some(u) = stack.pop() {
            for e in &d.edges {
                let v = if e.from == u {
                    e.to
                } else if e.to == u {
                    e.from
                } else {
                    continue;
                };
                if seen.insert(v) {
                    kids.entry(u).or_default().push((v, e));
                    stack.push(v);
                }
            }
        }
    }
    let mut out = Vec::new();
    let mut seen: HashSet<u32> = HashSet::new();
    struct Ctx<'a> {
        d: &'a Diagram,
        f: &'a dyn Fn(&str) -> String,
        by_id: HashMap<u32, &'a DNode>,
        kids: HashMap<u32, Vec<(u32, &'a DEdge)>>,
    }
    fn go(
        id: u32,
        depth: usize,
        label: Option<&str>,
        c: &Ctx,
        seen: &mut HashSet<u32>,
        out: &mut Vec<String>,
    ) {
        if !seen.insert(id) || depth > 64 {
            return;
        }
        let Some(n) = c.by_id.get(&id) else { return };
        let lead = label.map(|l| format!("{}: ", (c.f)(l))).unwrap_or_default();
        out.push(format!(
            "{}- {lead}{}{}",
            "  ".repeat(depth),
            (c.f)(&n.text),
            lane_suffix(c.d, n, c.f)
        ));
        let mut cs: Vec<(u32, &DEdge)> = c.kids.get(&id).cloned().unwrap_or_default();
        cs.sort_by_key(|x| x.0);
        for (k, e) in cs {
            go(k, depth + 1, e.label.as_deref(), c, seen, out);
        }
    }
    let ctx = Ctx { d, f, by_id, kids };
    for r in roots {
        go(r, 0, None, &ctx, &mut seen, &mut out);
    }
    if seen.len() != d.nodes.len() {
        return None;
    }
    Some(out)
}
