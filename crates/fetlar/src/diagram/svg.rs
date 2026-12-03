//! The preview's drawing of a diagram: an inline SVG from the graph with a layered layout (longest-path
//! layers, one barycentre pass). Right-to-left pages are laid out right to left. Text stays as the file has it.

use crate::model::{Diagram, Found, Role};
use std::collections::{HashMap, HashSet};

/// Diagrams with more nodes than this are shown as their text instead.
const MAX_NODES: usize = 300;
const LINE: usize = 26;
const GAP_X: f64 = 28.0;
const GAP_Y: f64 = 56.0;

fn esc(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
}

fn wrap(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for w in text.split_whitespace() {
        let len = cur.chars().count() + w.chars().count() + 1;
        if !cur.is_empty() && len > LINE {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(w);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// A node's index, size and wrapped text lines, before it gets a place.
type Sized = (usize, f64, f64, Vec<String>);

struct Placed {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    lines: Vec<String>,
}

/// The SVG, or None when the diagram is too large to draw.
pub(crate) fn svg(d: &Diagram, rtl: bool) -> Option<String> {
    let n = d.nodes.len();
    if n == 0 || n > MAX_NODES {
        return None;
    }
    let index: HashMap<u32, usize> = d.nodes.iter().enumerate().map(|(i, x)| (x.id, i)).collect();
    // Edges as index pairs; back edges (found by depth-first search from the earliest nodes) leave layering.
    let pairs: Vec<(usize, usize)> = d
        .edges
        .iter()
        .filter_map(|e| Some((*index.get(&e.from)?, *index.get(&e.to)?)))
        .collect();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(a, b) in &pairs {
        if let Some(v) = adj.get_mut(a) {
            v.push(b);
        }
    }
    let mut back: HashSet<(usize, usize)> = HashSet::new();
    let mut state = vec![0u8; n]; // 0 new, 1 on stack, 2 done
    for s in 0..n {
        if state.get(s) != Some(&0) {
            continue;
        }
        let mut stack: Vec<(usize, usize)> = vec![(s, 0)];
        if let Some(x) = state.get_mut(s) {
            *x = 1;
        }
        while let Some(&(u, i)) = stack.last() {
            let next = adj.get(u).and_then(|v| v.get(i)).copied();
            if let Some(top) = stack.last_mut() {
                top.1 += 1;
            }
            match next {
                Some(v) => match state.get(v).copied() {
                    Some(0) => {
                        if let Some(x) = state.get_mut(v) {
                            *x = 1;
                        }
                        stack.push((v, 0));
                    }
                    Some(1) => {
                        back.insert((u, v));
                    }
                    _ => {}
                },
                None => {
                    if let Some(x) = state.get_mut(u) {
                        *x = 2;
                    }
                    stack.pop();
                }
            }
        }
    }
    // Longest-path layers by repeated relaxation over the DAG edges (n rounds at most).
    let dag: Vec<(usize, usize)> = pairs
        .iter()
        .copied()
        .filter(|p| !back.contains(p) && p.0 != p.1)
        .collect();
    let mut layer = vec![0usize; n];
    for _ in 0..n {
        let mut changed = false;
        for &(a, b) in &dag {
            let la = layer.get(a).copied().unwrap_or(0);
            if let Some(lb) = layer.get_mut(b) {
                if *lb < la + 1 {
                    *lb = la + 1;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let depth = layer.iter().copied().max().unwrap_or(0) + 1;
    let mut rows: Vec<Vec<usize>> = vec![Vec::new(); depth];
    for (i, l) in layer.iter().enumerate() {
        if let Some(r) = rows.get_mut(*l) {
            r.push(i);
        }
    }
    // One barycentre pass, top to bottom.
    let mut pos = vec![0.0f64; n];
    for (i, p) in pos.iter_mut().enumerate() {
        *p = i as f64;
    }
    for li in 0..rows.len() {
        if li > 0 {
            let keys: HashMap<usize, f64> = rows
                .get(li)
                .into_iter()
                .flatten()
                .map(|&v| {
                    let preds: Vec<f64> = dag
                        .iter()
                        .filter(|p| p.1 == v)
                        .filter_map(|p| pos.get(p.0).copied())
                        .collect();
                    let k = if preds.is_empty() {
                        pos.get(v).copied().unwrap_or(0.0)
                    } else {
                        preds.iter().sum::<f64>() / preds.len() as f64
                    };
                    (v, k)
                })
                .collect();
            if let Some(r) = rows.get_mut(li) {
                r.sort_by(|a, b| {
                    let (ka, kb) = (
                        keys.get(a).copied().unwrap_or(0.0),
                        keys.get(b).copied().unwrap_or(0.0),
                    );
                    ka.total_cmp(&kb).then(a.cmp(b))
                });
            }
        }
        for (k, &v) in rows.get(li).into_iter().flatten().enumerate() {
            if let Some(p) = pos.get_mut(v) {
                *p = k as f64;
            }
        }
    }
    // Sizes and coordinates.
    let mut placed: Vec<Option<Placed>> = (0..n).map(|_| None).collect();
    let mut y = 12.0;
    let mut widths: Vec<f64> = Vec::new();
    let mut row_boxes: Vec<(f64, Vec<Sized>)> = Vec::new();
    for r in &rows {
        let mut boxes = Vec::new();
        let mut total = 0.0;
        let mut tallest: f64 = 0.0;
        for &v in r {
            let text = d.nodes.get(v).map(|x| x.text.as_str()).unwrap_or("");
            let lines = wrap(text);
            let chars = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1) as f64;
            let decision = d.nodes.get(v).is_some_and(|x| x.role == Role::Decision);
            let w = (chars * 7.2 + 28.0).max(80.0) * if decision { 1.3 } else { 1.0 };
            let h = (lines.len() as f64 * 16.0 + 24.0).max(40.0) * if decision { 1.4 } else { 1.0 };
            total += w + GAP_X;
            tallest = tallest.max(h);
            boxes.push((v, w, h, lines));
        }
        widths.push(total - GAP_X);
        row_boxes.push((tallest, boxes));
    }
    let width = widths.iter().copied().fold(0.0, f64::max) + 24.0;
    for (ri, (tallest, boxes)) in row_boxes.into_iter().enumerate() {
        let rw = widths.get(ri).copied().unwrap_or(0.0);
        let mut x = 12.0 + (width - 24.0 - rw) / 2.0;
        for (v, w, h, lines) in boxes {
            let bx = if rtl { width - x - w } else { x };
            if let Some(slot) = placed.get_mut(v) {
                *slot = Some(Placed {
                    x: bx,
                    y: y + (tallest - h) / 2.0,
                    w,
                    h,
                    lines,
                });
            }
            x += w + GAP_X;
        }
        y += tallest + GAP_Y;
    }
    let height = y - GAP_Y + 12.0;

    let mut out = String::new();
    out.push_str(&format!(
        "<svg class=\"diagram\" role=\"img\" viewBox=\"0 0 {w:.0} {h:.0}\" width=\"{w:.0}\" style=\"max-width:100%;height:auto\" xmlns=\"http://www.w3.org/2000/svg\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.2\">",
        w = width,
        h = height
    ));
    out.push_str("<defs><marker id=\"fm-arrow\" viewBox=\"0 0 10 10\" refX=\"9\" refY=\"5\" markerWidth=\"7\" markerHeight=\"7\" orient=\"auto-start-reverse\"><path d=\"M0 0L10 5L0 10z\" fill=\"currentColor\" stroke=\"none\"/></marker></defs>");
    for (e, &(a, b)) in d.edges.iter().zip(pairs.iter()) {
        let (Some(Some(pa)), Some(Some(pb))) = (placed.get(a), placed.get(b)) else {
            continue;
        };
        let (ax, ay, bx, by) = if layer.get(a) < layer.get(b) {
            (pa.x + pa.w / 2.0, pa.y + pa.h, pb.x + pb.w / 2.0, pb.y)
        } else if layer.get(a) > layer.get(b) {
            (pa.x + pa.w / 2.0, pa.y, pb.x + pb.w / 2.0, pb.y + pb.h)
        } else {
            let (sx, tx) = if pa.x < pb.x {
                (pa.x + pa.w, pb.x)
            } else {
                (pa.x, pb.x + pb.w)
            };
            (sx, pa.y + pa.h / 2.0, tx, pb.y + pb.h / 2.0)
        };
        let dash = if e.found == Found::Near {
            " stroke-dasharray=\"5 4\""
        } else {
            ""
        };
        let marker = if e.directed {
            " marker-end=\"url(#fm-arrow)\""
        } else {
            ""
        };
        out.push_str(&format!(
            "<line x1=\"{ax:.1}\" y1=\"{ay:.1}\" x2=\"{bx:.1}\" y2=\"{by:.1}\"{dash}{marker}/>"
        ));
        if let Some(l) = &e.label {
            out.push_str(&format!(
                "<text class=\"el\" x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"11\" fill=\"currentColor\" stroke=\"none\">",
                (ax + bx) / 2.0,
                (ay + by) / 2.0 - 3.0
            ));
            esc(l, &mut out);
            out.push_str("</text>");
        }
    }
    for (v, p) in placed.iter().enumerate() {
        let Some(p) = p else { continue };
        let Some(node) = d.nodes.get(v) else { continue };
        match node.role {
            Role::Decision => out.push_str(&format!(
                "<polygon points=\"{:.1},{:.1} {:.1},{:.1} {:.1},{:.1} {:.1},{:.1}\"/>",
                p.x + p.w / 2.0,
                p.y,
                p.x + p.w,
                p.y + p.h / 2.0,
                p.x + p.w / 2.0,
                p.y + p.h,
                p.x,
                p.y + p.h / 2.0
            )),
            Role::Terminator => out.push_str(&format!(
                "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"{:.1}\"/>",
                p.x,
                p.y,
                p.w,
                p.h,
                p.h / 2.0
            )),
            _ => out.push_str(&format!(
                "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"4\"/>",
                p.x, p.y, p.w, p.h
            )),
        }
        let total = p.lines.len() as f64 * 16.0;
        out.push_str(&format!(
            "<text class=\"nd\" text-anchor=\"middle\" font-size=\"13\" fill=\"currentColor\" stroke=\"none\"{}>",
            if node.rtl { " direction=\"rtl\"" } else { "" }
        ));
        for (k, l) in p.lines.iter().enumerate() {
            out.push_str(&format!(
                "<tspan x=\"{:.1}\" y=\"{:.1}\">",
                p.x + p.w / 2.0,
                p.y + (p.h - total) / 2.0 + 12.0 + k as f64 * 16.0
            ));
            esc(l, &mut out);
            out.push_str("</tspan>");
        }
        out.push_str("</text>");
    }
    out.push_str("</svg>");
    Some(out)
}
