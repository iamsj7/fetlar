//! Turning shapes and lines into graphs, independent of the file format (spec 6.1).
//!
//! A line's ends are resolved in order of confidence: glued (the file names the shape), touching (the end
//! lies on a shape) and near (the nearest shape, only when clearly nearer than the runner-up). Lines that
//! cannot be tied to two shapes are counted, never guessed. A spatial grid keeps the search near O(n).

// Every index below comes from this module's own bounded loops over `shapes`, `edges` and `members`, or is
// clamped to the grid; none comes from the file.
#![allow(clippy::indexing_slicing)]

use super::geom::{dist_point_rect, dist_point_segment, Rect};
use crate::model::{
    DEdge, DNode, Diagram, DiagramKind, DiagramMode, DiagramSource, Found, Lane, Role,
};
use crate::util::has_text;
use std::collections::{HashMap, HashSet};

/// End within this many page diagonals of a shape: touching.
pub(crate) const TOUCH: f64 = 0.005;
/// End within this many page diagonals of a shape: near (when unambiguous).
pub(crate) const NEAR: f64 = 0.02;
/// A text box this many page diagonals from a line (to the nearest point on the segment, not its middle) may be
/// its label, when no node is nearer.
pub(crate) const LABEL: f64 = 0.04;
/// The runner-up must be at least this many times farther than the nearest shape.
pub(crate) const NEAR_RATIO: f64 = 2.0;
/// Whether edges found by position are in the default (`On`) output. The labelled-set measurement may turn it off.
pub(crate) const NEAR_IN_DEFAULT: bool = true;

/// A shape the format reader collected.
pub(crate) struct ShapeIn {
    /// The id the file gives the shape (connectors glue to it). May be empty or repeated: then it glues nothing.
    pub id: String,
    /// Identity of the shape in the file (its XML node), unique per page: what `Built::consumed` returns.
    pub key: usize,
    pub text: String,
    pub rtl: bool,
    pub bbox: Rect,
    /// `a:prstGeom/@prst`, e.g. "flowChartDecision".
    pub preset: Option<String>,
    /// Slide title or heading placeholder: never a node.
    pub title: bool,
    /// Reading-order index from the text walker.
    pub order: usize,
    /// Text with no outline, fill or style of its own (a plain text box): an arrow between two of these
    /// points at words, it is not a link between boxes.
    pub plain: bool,
    /// A decoration (callout, picture without a usable name): never a node, and a line ending on one is not
    /// tied to a neighbouring node.
    pub decor: bool,
}

/// A connector or line the format reader collected.
pub(crate) struct LineIn {
    pub id: String,
    pub p0: (f64, f64),
    pub p1: (f64, f64),
    /// Ids of the shapes the ends are glued to (`stCxn`, `endCxn`).
    pub st: Option<String>,
    pub end: Option<String>,
    /// Arrowhead at `p0`.
    pub head: bool,
    /// Arrowhead at `p1`.
    pub tail: bool,
    /// The connector's own text.
    pub text: String,
}

/// One diagram found on a page.
pub(crate) struct Built {
    pub diagram: Diagram,
    /// Keys of the shapes the diagram took (nodes, label shapes, lane titles): the text walker skips them.
    pub consumed: Vec<usize>,
    /// The smallest reading-order index among the nodes: where the diagram goes among the page's blocks.
    pub first_order: usize,
    /// The diagram's own caption, when the format reader can tell (not set by `build`).
    pub title: Option<String>,
}

const MAX_GRID: usize = 64;
/// A page with more shapes plus lines than this is not read as a diagram (its text comes out as before): the
/// passes below are near-linear, but a bound keeps a hostile file's cost fixed.
pub(crate) const MAX_ITEMS: usize = 20_000;
/// Pairs of (label candidates x edges) searched at most, to keep the label search bounded.
const MAX_LABEL_PAIRS: usize = 4_000_000;

/// A uniform grid over shape boxes.
struct Grid {
    ox: f64,
    oy: f64,
    cell: f64,
    nx: usize,
    ny: usize,
    cells: Vec<Vec<u32>>,
}

impl Grid {
    fn new(page: &Rect, cell: f64) -> Grid {
        let cell = cell.max(1.0);
        let nx = ((page.w / cell).ceil() as usize).clamp(1, MAX_GRID);
        let ny = ((page.h / cell).ceil() as usize).clamp(1, MAX_GRID);
        // With the clamp the cells may be larger than asked for.
        let cell = cell.max(page.w / nx as f64).max(page.h / ny as f64);
        Grid {
            ox: page.x,
            oy: page.y,
            cell,
            nx,
            ny,
            cells: vec![Vec::new(); nx * ny],
        }
    }

    fn range(&self, r: &Rect) -> (usize, usize, usize, usize) {
        let ix = |x: f64| (((x - self.ox) / self.cell).floor().max(0.0) as usize).min(self.nx - 1);
        let iy = |y: f64| (((y - self.oy) / self.cell).floor().max(0.0) as usize).min(self.ny - 1);
        (ix(r.x), ix(r.x + r.w), iy(r.y), iy(r.y + r.h))
    }

    fn insert(&mut self, id: u32, r: &Rect) {
        let (x0, x1, y0, y1) = self.range(r);
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.cells[y * self.nx + x].push(id);
            }
        }
    }

    /// Ids of boxes that may lie within `radius` of the rectangle `r` (a superset; check distances).
    fn query(&self, r: &Rect, radius: f64) -> Vec<u32> {
        let wide = Rect {
            x: r.x - radius,
            y: r.y - radius,
            w: r.w + 2.0 * radius,
            h: r.h + 2.0 * radius,
        };
        let (x0, x1, y0, y1) = self.range(&wide);
        let mut out = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                out.extend_from_slice(&self.cells[y * self.nx + x]);
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

fn point_rect(p: (f64, f64)) -> Rect {
    Rect {
        x: p.0,
        y: p.1,
        w: 0.0,
        h: 0.0,
    }
}

fn is_flowchart(preset: &Option<String>) -> bool {
    preset
        .as_deref()
        .is_some_and(|p| p.starts_with("flowChart"))
}

fn labelish(s: &ShapeIn) -> bool {
    matches!(s.preset.as_deref(), None | Some("rect") | Some("textBox"))
}

fn one_line(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Resolver<'a> {
    shapes: &'a [ShapeIn],
    grid: Grid,
    /// Shape is a node candidate (not a lane, not a title).
    node: Vec<bool>,
    ids: HashMap<&'a str, usize>,
    /// Decorations (callouts, nameless pictures): a line ending on one is tied to no node.
    decor_grid: Grid,
    /// Lane shapes: a line ending on the border of one with no node there is tied to the lane itself.
    lane_grid: &'a Grid,
    lane: &'a [bool],
    touch: f64,
    near: f64,
}

/// Distance from a point to the border of a rectangle (inside or outside).
fn dist_point_border(p: (f64, f64), r: &Rect) -> f64 {
    let out = dist_point_rect(p, r);
    if out > 0.0 {
        return out;
    }
    (p.0 - r.x)
        .min(r.x + r.w - p.0)
        .min(p.1 - r.y)
        .min(r.y + r.h - p.1)
        .max(0.0)
}

impl Resolver<'_> {
    fn end(
        &self,
        p: (f64, f64),
        other: (f64, f64),
        glue: Option<&String>,
    ) -> Option<(usize, Found)> {
        if let Some(&i) = glue.and_then(|g| self.ids.get(g.as_str())) {
            return Some((i, Found::Glued));
        }
        let pr = point_rect(p);
        let mut hits: Vec<(f64, usize)> = self
            .grid
            .query(&pr, 2.0 * self.near)
            .into_iter()
            .map(|i| i as usize)
            .filter(|&i| self.node[i])
            .map(|i| (dist_point_rect(p, &self.shapes[i].bbox), i))
            .filter(|(d, _)| *d <= 2.0 * self.near)
            .filter(|&(_, i)| !self.runs_along(p, other, i))
            .collect();
        // The nearest decoration within reach.
        let decor = self
            .decor_grid
            .query(&pr, 2.0 * self.near)
            .into_iter()
            .map(|i| dist_point_rect(p, &self.shapes[i as usize].bbox))
            .filter(|d| *d <= 2.0 * self.near)
            .fold(f64::INFINITY, f64::min);
        if hits.is_empty() {
            return self.on_lane_border(p);
        }
        // Touching: innermost (smallest) box among those the end lies on or inside.
        let area = |i: usize| self.shapes[i].bbox.w * self.shapes[i].bbox.h;
        let touching = hits
            .iter()
            .filter(|(d, _)| *d <= self.touch)
            .min_by(|a, b| {
                area(a.1)
                    .total_cmp(&area(b.1))
                    .then(a.0.total_cmp(&b.0))
                    .then(a.1.cmp(&b.1))
            });
        if let Some(&(_, i)) = touching {
            return Some((i, Found::Touching));
        }
        // On a decoration and on no node: the line points at the decoration, not at the node behind it.
        if decor <= self.touch {
            return None;
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let (d0, i0) = hits[0];
        if d0 > self.near || decor <= d0 {
            return self.on_lane_border(p);
        }
        if let Some(&(d1, _)) = hits.get(1) {
            if d1 < NEAR_RATIO * d0 {
                // Two shapes about as near: the line ends at the one behind its end, not the one it
                // is heading towards (the line's own direction breaks the tie, never a guess).
                let (ux, uy) = (p.0 - other.0, p.1 - other.1);
                if ux == 0.0 && uy == 0.0 {
                    return self.on_lane_border(p);
                }
                let mut behind = hits.iter().filter(|(_, i)| {
                    let b = &self.shapes[*i].bbox;
                    let q = (p.0.clamp(b.x, b.x + b.w), p.1.clamp(b.y, b.y + b.h));
                    (q.0 - p.0) * ux + (q.1 - p.1) * uy > 0.0
                });
                return match (behind.next(), behind.next()) {
                    (Some(&(d, i)), None) if d <= self.near => Some((i, Found::Near)),
                    _ => self.on_lane_border(p),
                };
            }
        }
        Some((i0, Found::Near))
    }

    /// The line from `p` to `other` runs along the border of shape `i` (a quarter, half and three quarters of
    /// the way all lie on the border): a caption sitting on the line, not a box the line joins.
    fn runs_along(&self, p: (f64, f64), other: (f64, f64), i: usize) -> bool {
        let len = (other.0 - p.0).hypot(other.1 - p.1);
        if len <= 6.0 * self.touch {
            return false;
        }
        [0.25, 0.5, 0.75].iter().all(|t| {
            let q = (p.0 + (other.0 - p.0) * t, p.1 + (other.1 - p.1) * t);
            dist_point_border(q, &self.shapes[i].bbox) <= self.touch
        })
    }

    /// A container (a box holding other shapes): an arrow that ends on its border, where no node is, goes to
    /// the container itself.
    fn on_lane_border(&self, p: (f64, f64)) -> Option<(usize, Found)> {
        let mut best: Option<(f64, usize)> = None;
        for j in self.lane_grid.query(&point_rect(p), self.touch) {
            let j = j as usize;
            if !self.lane[j] {
                continue;
            }
            let d = dist_point_border(p, &self.shapes[j].bbox);
            if d <= self.touch && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, j));
            }
        }
        best.map(|(_, j)| (j, Found::Touching))
    }
}

struct Edge {
    line: usize,
    from: usize,
    to: usize,
    directed: bool,
    found: Found,
    label: Option<String>,
    label_shape: Option<usize>,
}

fn find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

pub(crate) fn build(
    shapes: &[ShapeIn],
    lines: &[LineIn],
    page: Rect,
    mode: DiagramMode,
    rtl_page: bool,
) -> Vec<Built> {
    if mode == DiagramMode::Off
        || lines.is_empty()
        || shapes.len() < 2
        || shapes.len().saturating_add(lines.len()) > MAX_ITEMS
    {
        return Vec::new();
    }
    let page = if page.w > 0.0 && page.h > 0.0 && page.w.is_finite() && page.h.is_finite() {
        page
    } else {
        let mut x0 = f64::MAX;
        let mut y0 = f64::MAX;
        let mut x1 = f64::MIN;
        let mut y1 = f64::MIN;
        for s in shapes {
            x0 = x0.min(s.bbox.x);
            y0 = y0.min(s.bbox.y);
            x1 = x1.max(s.bbox.x + s.bbox.w);
            y1 = y1.max(s.bbox.y + s.bbox.h);
        }
        Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    };
    let diag = page.diagonal();
    if !(diag > 0.0 && diag.is_finite()) {
        return Vec::new();
    }
    let (touch, near) = (TOUCH * diag, NEAR * diag);
    let label_tol = LABEL * diag;
    let near_ok = match mode {
        DiagramMode::Strict | DiagramMode::Off => false,
        DiagramMode::On => NEAR_IN_DEFAULT,
        DiagramMode::All => true,
    };

    // Candidates: shapes with text, or a flowchart preset, that are not titles.
    let cand: Vec<bool> = shapes
        .iter()
        .map(|s| {
            !s.title
                && !s.decor
                && (has_text(&s.text) || is_flowchart(&s.preset))
                && s.bbox.x.is_finite()
                && s.bbox.y.is_finite()
                && s.bbox.w >= 0.0
                && s.bbox.h >= 0.0
        })
        .collect();
    let mut grid = Grid::new(&page, 2.0 * near);
    for (i, s) in shapes.iter().enumerate() {
        if cand[i] {
            grid.insert(i as u32, &s.bbox);
        }
    }

    // Lanes: a shape with text that holds at least two smaller candidates and is not glued to a line.
    let glued: HashSet<&str> = lines
        .iter()
        .flat_map(|l| [l.st.as_deref(), l.end.as_deref()])
        .flatten()
        .collect();
    let area = |r: &Rect| r.w * r.h;
    let mut lane_shape = vec![false; shapes.len()];
    for (i, s) in shapes.iter().enumerate() {
        if !cand[i]
            || !has_text(&s.text)
            || (!s.id.is_empty() && glued.contains(s.id.as_str()))
            || area(&s.bbox) <= 0.0
        {
            continue;
        }
        let inside = grid
            .query(&s.bbox, 0.0)
            .into_iter()
            .map(|j| j as usize)
            .filter(|&j| {
                j != i
                    && cand[j]
                    && s.bbox.contains_rect(&shapes[j].bbox)
                    && area(&shapes[j].bbox) * 2.0 <= area(&s.bbox)
            })
            .count();
        if inside >= 2 {
            lane_shape[i] = true;
        }
    }
    let mut lane_grid = Grid::new(&page, 2.0 * near);
    for (i, s) in shapes.iter().enumerate() {
        if lane_shape[i] {
            lane_grid.insert(i as u32, &s.bbox);
        }
    }
    let node: Vec<bool> = (0..shapes.len())
        .map(|i| cand[i] && !lane_shape[i])
        .collect();
    // A file id that is empty or used twice glues nothing (the connector falls back to its geometry).
    let mut id_count: HashMap<&str, usize> = HashMap::new();
    for s in shapes {
        *id_count.entry(s.id.as_str()).or_default() += 1;
    }
    let mut ids: HashMap<&str, usize> = HashMap::new();
    for (i, s) in shapes.iter().enumerate() {
        if node[i] && !s.id.is_empty() && id_count.get(s.id.as_str()) == Some(&1) {
            ids.insert(s.id.as_str(), i);
        }
    }
    let mut decor_grid = Grid::new(&page, 2.0 * near);
    for (i, s) in shapes.iter().enumerate() {
        if s.decor
            && s.bbox.x.is_finite()
            && s.bbox.y.is_finite()
            && s.bbox.w >= 0.0
            && s.bbox.h >= 0.0
        {
            decor_grid.insert(i as u32, &s.bbox);
        }
    }
    let r = Resolver {
        shapes,
        grid,
        node,
        ids,
        decor_grid,
        lane_grid: &lane_grid,
        lane: &lane_shape,
        touch,
        near,
    };

    // Resolve every line.
    let mut edges: Vec<Edge> = Vec::new();
    let mut page_unresolved = 0usize;
    let mut shape_unresolved = vec![0usize; shapes.len()];
    for (li, l) in lines.iter().enumerate() {
        let keep = |e: Option<(usize, Found)>| e.filter(|(_, f)| *f != Found::Near || near_ok);
        let a = keep(r.end(l.p0, l.p1, l.st.as_ref()));
        let b = keep(r.end(l.p1, l.p0, l.end.as_ref()));
        match (a, b) {
            (Some((i, fi)), Some((j, fj))) => {
                if i == j {
                    continue;
                }
                // A line between two plain text boxes that no connector is glued to at both ends points at words (or
                // divides columns): it is not a link between boxes.
                if shapes[i].plain && shapes[j].plain && fi != Found::Glued && fj != Found::Glued {
                    page_unresolved += 1;
                    continue;
                }
                let found = if fi == Found::Near || fj == Found::Near {
                    Found::Near
                } else if fi == Found::Touching || fj == Found::Touching {
                    Found::Touching
                } else {
                    Found::Glued
                };
                let (from, to, directed) = match (l.head, l.tail) {
                    (false, true) => (i, j, true),
                    (true, false) => (j, i, true),
                    _ => (i, j, false),
                };
                let label = Some(one_line(&l.text)).filter(|t| !t.is_empty());
                edges.push(Edge {
                    line: li,
                    from,
                    to,
                    directed,
                    found,
                    label,
                    label_shape: None,
                });
            }
            (Some((i, _)), None) | (None, Some((i, _))) => shape_unresolved[i] += 1,
            (None, None) => page_unresolved += 1,
        }
    }
    // Several lines between the same two shapes, when one of them is a column of lines of text: each arrow
    // points at a line of the column, not at the box. (Two glued connectors are the author's own doing.)
    let mut pair_count: HashMap<(usize, usize), usize> = HashMap::new();
    for e in &edges {
        if e.found != Found::Glued {
            *pair_count
                .entry((e.from.min(e.to), e.from.max(e.to)))
                .or_default() += 1;
        }
    }
    let column = |i: usize| shapes[i].text.lines().count() >= 3;
    edges.retain(|e| {
        let multi = e.found != Found::Glued
            && pair_count.get(&(e.from.min(e.to), e.from.max(e.to))) > Some(&1)
            && (column(e.from) || column(e.to));
        if multi {
            page_unresolved += 1;
        }
        !multi
    });
    if edges.is_empty() {
        return Vec::new();
    }

    // Graph nodes: shapes on at least one edge.
    let mut in_graph = vec![false; shapes.len()];
    for e in &edges {
        in_graph[e.from] = true;
        in_graph[e.to] = true;
    }

    // Edge labels from small text shapes lying on the line, nearer to it than to any node.
    let labels: Vec<usize> = (0..shapes.len())
        .filter(|&i| cand[i] && !lane_shape[i] && !in_graph[i] && labelish(&shapes[i]))
        .collect();
    if labels.len().saturating_mul(edges.len()) <= MAX_LABEL_PAIRS {
        let mut best: Vec<(f64, usize, usize)> = Vec::new(); // (distance, label shape, edge)
        for &i in &labels {
            let c = (shapes[i].bbox.cx(), shapes[i].bbox.cy());
            let mut pick: Option<(f64, usize)> = None;
            for (ei, e) in edges.iter().enumerate() {
                let l = &lines[e.line];
                let d = dist_point_segment(c, l.p0, l.p1);
                if d <= label_tol && pick.is_none_or(|(pd, _)| d < pd) {
                    pick = Some((d, ei));
                }
            }
            let Some((d, ei)) = pick else { continue };
            let cr = point_rect(c);
            let node_closer = r
                .grid
                .query(&cr, d)
                .into_iter()
                .map(|j| j as usize)
                .any(|j| {
                    j != i && r.node[j] && in_graph[j] && dist_point_rect(c, &shapes[j].bbox) <= d
                });
            if !node_closer {
                best.push((d, i, ei));
            }
        }
        best.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (_, i, ei) in best {
            if edges[ei].label.is_none() {
                edges[ei].label = Some(one_line(&shapes[i].text));
                edges[ei].label_shape = Some(i);
            }
        }
    }

    // Components.
    let mut parent: Vec<usize> = (0..shapes.len()).collect();
    for e in &edges {
        let (a, b) = (find(&mut parent, e.from), find(&mut parent, e.to));
        if a != b {
            parent[a] = b;
        }
    }
    let mut comps: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, g) in in_graph.iter().enumerate() {
        if *g {
            let root = find(&mut parent, i);
            comps.entry(root).or_default().push(i);
        }
    }
    let mut comp_list: Vec<Vec<usize>> = comps.into_values().collect();
    for c in &mut comp_list {
        c.sort_by_key(|&i| (shapes[i].order, i));
    }
    comp_list.sort_by_key(|c| (shapes[c[0]].order, c[0]));

    // Edges by component, in one pass.
    let mut comp_edges: HashMap<usize, Vec<usize>> = HashMap::new();
    for (ei, e) in edges.iter().enumerate() {
        let root = find(&mut parent, e.from);
        comp_edges.entry(root).or_default().push(ei);
    }

    let mut out = Vec::new();
    for (ci, members) in comp_list.iter().enumerate() {
        let local: HashMap<usize, u32> = members
            .iter()
            .enumerate()
            .map(|(k, &i)| (i, k as u32 + 1))
            .collect();
        let root = find(&mut parent, members[0]);
        let ces: Vec<&Edge> = comp_edges
            .get(&root)
            .map(|v| v.iter().map(|&ei| &edges[ei]).collect())
            .unwrap_or_default();
        let mut indeg = vec![0usize; members.len()];
        let mut outdeg = vec![0usize; members.len()];
        for e in &ces {
            outdeg[(local[&e.from] - 1) as usize] += 1;
            indeg[(local[&e.to] - 1) as usize] += 1;
        }
        // Lanes holding at least two of the nodes.
        let mut lane_ids: Vec<(usize, u32)> = Vec::new();
        let mut node_lane: Vec<Option<u32>> = vec![None; members.len()];
        let mut lane_count: HashMap<usize, usize> = HashMap::new();
        let mut node_lane_shape: Vec<Option<usize>> = vec![None; members.len()];
        for (k, &i) in members.iter().enumerate() {
            let c = (shapes[i].bbox.cx(), shapes[i].bbox.cy());
            let best = lane_grid
                .query(&point_rect(c), 0.0)
                .into_iter()
                .map(|j| j as usize)
                .filter(|&j| !in_graph[j] && dist_point_rect(c, &shapes[j].bbox) == 0.0)
                .min_by(|&a, &b| {
                    area(&shapes[a].bbox)
                        .total_cmp(&area(&shapes[b].bbox))
                        .then(a.cmp(&b))
                });
            if let Some(j) = best {
                node_lane_shape[k] = Some(j);
                *lane_count.entry(j).or_default() += 1;
            }
        }
        let mut used_lanes: Vec<usize> = lane_count
            .iter()
            .filter(|(_, &n)| n >= 2)
            .map(|(&j, _)| j)
            .collect();
        used_lanes.sort_by_key(|&j| (shapes[j].order, j));
        for (n, &j) in used_lanes.iter().enumerate() {
            lane_ids.push((j, n as u32 + 1));
        }
        for (k, ls) in node_lane_shape.iter().enumerate() {
            if let Some(j) = ls {
                node_lane[k] = lane_ids.iter().find(|(s, _)| s == j).map(|(_, id)| *id);
            }
        }
        let lanes: Vec<Lane> = lane_ids
            .iter()
            .map(|&(j, id)| Lane {
                id,
                title: one_line(&shapes[j].text),
                vertical: shapes[j].bbox.h > shapes[j].bbox.w,
            })
            .collect();

        let nodes: Vec<DNode> = members
            .iter()
            .enumerate()
            .map(|(k, &i)| {
                let s = &shapes[i];
                DNode {
                    id: k as u32 + 1,
                    text: one_line(&s.text),
                    role: role(s, indeg[k], outdeg[k]),
                    lane: node_lane[k],
                    parent: None,
                    rtl: s.rtl,
                }
            })
            .collect();
        let dedges: Vec<DEdge> = ces
            .iter()
            .map(|e| DEdge {
                from: local[&e.from],
                to: local[&e.to],
                directed: e.directed,
                label: e.label.clone(),
                found: e.found,
            })
            .collect();
        let unresolved = members.iter().map(|&i| shape_unresolved[i]).sum::<usize>()
            + if ci == 0 { page_unresolved } else { 0 };
        let kind = classify(&nodes, &dedges);
        let mut consumed: Vec<usize> = members.iter().map(|&i| shapes[i].key).collect();
        consumed.extend(
            ces.iter()
                .filter_map(|e| e.label_shape)
                .map(|i| shapes[i].key),
        );
        consumed.extend(
            used_lanes
                .iter()
                .filter(|&&j| has_text(&shapes[j].text))
                .map(|&j| shapes[j].key),
        );
        let _ = rtl_page;
        out.push(Built {
            diagram: Diagram {
                kind,
                source: DiagramSource::Shapes,
                nodes,
                edges: dedges,
                lanes,
                unresolved,
            },
            consumed,
            first_order: shapes[members[0]].order,
            title: None,
        });
    }
    out
}

fn role(s: &ShapeIn, indeg: usize, outdeg: usize) -> Role {
    match s.preset.as_deref() {
        Some("flowChartDecision" | "diamond") => Role::Decision,
        Some("flowChartTerminator") => Role::Terminator,
        Some("roundRect") if indeg == 0 || outdeg == 0 => Role::Terminator,
        Some("flowChartInputOutput" | "parallelogram") => Role::Data,
        Some("flowChartDocument") => Role::Document,
        Some(_) if has_text(&s.text) => Role::Process,
        _ => Role::Other,
    }
}

/// Spec 6.1 step 9 (timelines come from dates in charts, not from shapes).
fn classify(nodes: &[DNode], edges: &[DEdge]) -> DiagramKind {
    let n = nodes.len();
    let m = edges.len();
    let mut indeg = vec![0usize; n];
    let mut outdeg = vec![0usize; n];
    for e in edges {
        outdeg[(e.from - 1) as usize] += 1;
        indeg[(e.to - 1) as usize] += 1;
    }
    let all_directed = edges.iter().all(|e| e.directed);
    let chain = indeg.iter().all(|&d| d <= 1) && outdeg.iter().all(|&d| d <= 1);
    let ring = n >= 3
        && m == n
        && if all_directed {
            indeg.iter().all(|&d| d == 1) && outdeg.iter().all(|&d| d == 1)
        } else {
            (0..n).all(|k| indeg[k] + outdeg[k] == 2)
        };
    if ring {
        return DiagramKind::Cycle;
    }
    let has_decision = nodes.iter().any(|x| x.role == Role::Decision);
    if all_directed {
        let sources = indeg.iter().filter(|&&d| d == 0).count();
        if sources == 1 {
            if chain || has_decision {
                return DiagramKind::Flow;
            }
            let tree = m == n - 1 && indeg.iter().all(|&d| d <= 1);
            return if tree {
                DiagramKind::Hierarchy
            } else {
                DiagramKind::Flow
            };
        }
        return DiagramKind::Network;
    }
    // Undirected: degrees only.
    let deg: Vec<usize> = (0..n).map(|k| indeg[k] + outdeg[k]).collect();
    if m == n - 1 {
        return if deg.iter().all(|&d| d <= 2) {
            DiagramKind::Flow
        } else {
            DiagramKind::Hierarchy
        };
    }
    DiagramKind::Network
}

#[cfg(test)]
#[allow(clippy::too_many_arguments, clippy::unwrap_used)]
mod tests {
    use super::*;

    const W: f64 = 12_192_000.0;
    const H: f64 = 6_858_000.0;

    fn page() -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            w: W,
            h: H,
        }
    }

    fn diag() -> f64 {
        page().diagonal()
    }

    fn sh(
        id: &str,
        text: &str,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        preset: Option<&str>,
        order: usize,
    ) -> ShapeIn {
        ShapeIn {
            id: id.into(),
            key: order,
            text: text.into(),
            rtl: false,
            bbox: Rect { x, y, w, h },
            preset: preset.map(String::from),
            title: false,
            order,
            plain: false,
            decor: false,
        }
    }

    fn ln(id: &str, p0: (f64, f64), p1: (f64, f64), st: Option<&str>, end: Option<&str>) -> LineIn {
        LineIn {
            id: id.into(),
            p0,
            p1,
            st: st.map(String::from),
            end: end.map(String::from),
            head: false,
            tail: true,
            text: String::new(),
        }
    }

    /// The invoice example: 6 steps, a decision with Yes/No label shapes, 6 connectors.
    /// `glue` gives ends by id; otherwise ends lie `inset` inside the boxes.
    fn invoice(glue: bool, inset: f64) -> (Vec<ShapeIn>, Vec<LineIn>) {
        let shapes = vec![
            sh(
                "1",
                "Invoice received",
                4.0e6,
                0.3e6,
                2.0e6,
                0.8e6,
                Some("rect"),
                0,
            ),
            sh(
                "2",
                "Check against PO",
                4.0e6,
                1.4e6,
                2.0e6,
                0.8e6,
                Some("rect"),
                1,
            ),
            sh(
                "3",
                "Over 10,000?",
                4.0e6,
                2.5e6,
                2.0e6,
                0.8e6,
                Some("flowChartDecision"),
                2,
            ),
            sh(
                "4",
                "Manager approves",
                1.5e6,
                3.7e6,
                2.0e6,
                0.8e6,
                Some("rect"),
                3,
            ),
            sh(
                "5",
                "CFO approves",
                6.5e6,
                3.7e6,
                2.0e6,
                0.8e6,
                Some("rect"),
                4,
            ),
            sh(
                "6",
                "Pay invoice",
                4.0e6,
                5.0e6,
                2.0e6,
                0.8e6,
                Some("rect"),
                5,
            ),
            sh("7", "No", 3.0e6, 3.175e6, 0.4e6, 0.25e6, None, 6),
            sh("8", "Yes", 6.35e6, 3.175e6, 0.4e6, 0.25e6, None, 7),
        ];
        let i = inset;
        let g = |a: &'static str, b: &'static str| {
            if glue {
                (Some(a), Some(b))
            } else {
                (None, None)
            }
        };
        let mk = |id: &str, p0: (f64, f64), p1: (f64, f64), a: &'static str, b: &'static str| {
            let (s, e) = g(a, b);
            ln(id, p0, p1, s, e)
        };
        let lines = vec![
            mk("l1", (5.0e6, 1.1e6 - i), (5.0e6, 1.4e6 + i), "1", "2"),
            mk("l2", (5.0e6, 2.2e6 - i), (5.0e6, 2.5e6 + i), "2", "3"),
            mk("l3", (4.0e6 + i, 2.9e6), (2.5e6, 3.7e6 + i), "3", "4"),
            mk("l4", (6.0e6 - i, 2.9e6), (7.5e6, 3.7e6 + i), "3", "5"),
            mk("l5", (2.5e6, 4.5e6 - i), (4.0e6 + i, 5.4e6), "4", "6"),
            mk("l6", (7.5e6, 4.5e6 - i), (6.0e6 - i, 5.4e6), "5", "6"),
        ];
        (shapes, lines)
    }

    #[test]
    fn glued_flow() {
        let (s, l) = invoice(true, 0.0);
        let out = build(&s, &l, page(), DiagramMode::On, false);
        assert_eq!(out.len(), 1);
        let d = &out[0].diagram;
        assert_eq!(d.kind, DiagramKind::Flow);
        assert_eq!(d.nodes.len(), 6);
        assert_eq!(d.edges.len(), 6);
        assert!(d
            .edges
            .iter()
            .all(|e| e.found == Found::Glued && e.directed));
        let dec = d.nodes.iter().find(|n| n.text == "Over 10,000?").unwrap();
        assert_eq!(dec.role, Role::Decision);
        for k in 0..8usize {
            assert!(out[0].consumed.contains(&k), "{k}");
        }
        let labels: Vec<_> = d.edges.iter().filter_map(|e| e.label.as_deref()).collect();
        assert!(labels.contains(&"Yes") && labels.contains(&"No"));
        assert_eq!(out[0].first_order, 0);
    }

    #[test]
    fn touching_unglued() {
        let (s, l) = invoice(false, 0.001 * diag());
        let out = build(&s, &l, page(), DiagramMode::On, false);
        assert_eq!(out.len(), 1);
        let d = &out[0].diagram;
        assert_eq!(d.edges.len(), 6);
        assert!(d.edges.iter().all(|e| e.found == Found::Touching));
        assert_eq!(d.kind, DiagramKind::Flow);
    }

    #[test]
    fn near_ratio_rejects_ambiguous() {
        // A and B 0.2 M apart; an end in the gap is equally far from both; C is glued to A.
        let shapes = vec![
            sh("a", "A", 0.0, 0.0, 1.0e6, 1.0e6, Some("rect"), 0),
            sh("b", "B", 1.2e6, 0.0, 1.0e6, 1.0e6, Some("rect"), 1),
            sh("c", "C", 0.0, 3.0e6, 1.0e6, 1.0e6, Some("rect"), 2),
        ];
        let lines = vec![
            ln("l1", (0.5e6, 1.0e6), (0.5e6, 3.0e6), Some("a"), Some("c")),
            // Along the gap: neither box is in the direction the line points, so it stays unresolved.
            ln("l2", (1.1e6, 0.3e6), (1.1e6, 0.7e6), None, None),
        ];
        let out = build(&shapes, &lines, page(), DiagramMode::All, false);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].diagram.edges.len(), 1);
        assert_eq!(out[0].diagram.unresolved, 1);
    }

    #[test]
    fn near_found_when_clear() {
        let shapes = vec![
            sh("a", "A", 0.0, 0.0, 1.0e6, 1.0e6, Some("rect"), 0),
            sh("b", "B", 3.0e6, 0.0, 1.0e6, 1.0e6, Some("rect"), 1),
        ];
        // Ends 0.1 M short of each box (touch is about 70 k, near about 280 k).
        let lines = vec![ln("l", (1.1e6, 0.5e6), (2.9e6, 0.5e6), None, None)];
        let on = build(&shapes, &lines, page(), DiagramMode::On, false);
        assert_eq!(on[0].diagram.edges[0].found, Found::Near);
    }

    #[test]
    fn decorative_line_ignored() {
        let mut t = sh("t", "Quarterly plan", 1.0e6, 0.2e6, 6.0e6, 0.8e6, None, 0);
        t.title = true;
        let shapes = vec![
            t,
            sh("b", "Body text here", 1.0e6, 3.0e6, 6.0e6, 1.0e6, None, 1),
        ];
        // An underline below the title: no node at either end.
        let lines = vec![ln("u", (1.0e6, 1.6e6), (7.0e6, 1.6e6), None, None)];
        assert!(build(&shapes, &lines, page(), DiagramMode::On, false).is_empty());
    }

    #[test]
    fn glued_to_missing_id_falls_back() {
        let (s, mut l) = invoice(false, 0.001 * diag());
        l[0].st = Some("999".into());
        l[0].end = Some("also-missing".into());
        let out = build(&s, &l, page(), DiagramMode::On, false);
        assert_eq!(out.len(), 1);
        let first = &out[0].diagram.edges[0];
        assert_eq!(first.found, Found::Touching);
        // A missing id with an end in empty space invents nothing.
        let shapes = vec![
            sh("a", "A", 0.0, 0.0, 1.0e6, 1.0e6, Some("rect"), 0),
            sh("b", "B", 3.0e6, 0.0, 1.0e6, 1.0e6, Some("rect"), 1),
        ];
        let lines = vec![ln(
            "l",
            (9.0e6, 5.0e6),
            (10.0e6, 5.0e6),
            Some("zz"),
            Some("yy"),
        )];
        assert!(build(&shapes, &lines, page(), DiagramMode::All, false).is_empty());
    }

    #[test]
    fn duplicate_ids_glue_nothing() {
        // Two shapes share the id "x": a connector glued to "x" must not pick one of them; with no
        // geometry to go on it resolves to nothing, and the shapes' text is not consumed.
        let shapes = vec![
            sh("x", "A", 0.0, 0.0, 1.0e6, 1.0e6, Some("rect"), 0),
            sh("x", "B", 3.0e6, 0.0, 1.0e6, 1.0e6, Some("rect"), 1),
            sh("c", "C", 6.0e6, 0.0, 1.0e6, 1.0e6, Some("rect"), 2),
        ];
        let lines = vec![ln(
            "l",
            (9.0e6, 4.0e6),
            (6.5e6, 0.5e6),
            Some("x"),
            Some("c"),
        )];
        let out = build(&shapes, &lines, page(), DiagramMode::All, false);
        assert!(out.is_empty(), "{}", out.len());
    }

    #[test]
    fn empty_ids_never_match() {
        let shapes = vec![
            sh("", "A", 0.0, 0.0, 1.0e6, 1.0e6, Some("rect"), 0),
            sh("", "B", 3.0e6, 0.0, 1.0e6, 1.0e6, Some("rect"), 1),
        ];
        // Glued to the empty id, ends in empty space: nothing resolves.
        let mut l = ln("l", (9.0e6, 4.0e6), (10.0e6, 5.0e6), None, None);
        l.st = Some(String::new());
        l.end = Some(String::new());
        assert!(build(&shapes, &[l], page(), DiagramMode::All, false).is_empty());
    }

    #[test]
    fn strict_drops_near() {
        let shapes = vec![
            sh("a", "A", 0.0, 0.0, 1.0e6, 1.0e6, Some("rect"), 0),
            sh("b", "B", 3.0e6, 0.0, 1.0e6, 1.0e6, Some("rect"), 1),
        ];
        let lines = vec![ln("l", (1.1e6, 0.5e6), (2.9e6, 0.5e6), None, None)];
        assert!(build(&shapes, &lines, page(), DiagramMode::Strict, false).is_empty());
        assert_eq!(
            build(&shapes, &lines, page(), DiagramMode::All, false).len(),
            1
        );
        assert!(build(&shapes, &lines, page(), DiagramMode::Off, false).is_empty());
    }

    #[test]
    fn direction_from_arrowheads() {
        let shapes = vec![
            sh("a", "A", 0.0, 0.0, 1.0e6, 1.0e6, Some("rect"), 0),
            sh("b", "B", 3.0e6, 0.0, 1.0e6, 1.0e6, Some("rect"), 1),
        ];
        let mut l = ln("l", (1.0e6, 0.5e6), (3.0e6, 0.5e6), Some("a"), Some("b"));
        l.tail = false;
        l.head = true; // arrowhead at p0: B -> A
        let d = &build(&shapes, &[l], page(), DiagramMode::On, false)[0].diagram;
        assert_eq!(
            (
                d.nodes[(d.edges[0].from - 1) as usize].text.as_str(),
                d.edges[0].directed
            ),
            ("B", true)
        );
        let mut l = ln("l", (1.0e6, 0.5e6), (3.0e6, 0.5e6), Some("a"), Some("b"));
        l.tail = false;
        let d = &build(&shapes, &[l], page(), DiagramMode::On, false)[0].diagram;
        assert!(!d.edges[0].directed);
    }

    #[test]
    fn lanes_and_hierarchy() {
        let shapes = vec![
            sh("lane", "Finance", 0.0, 0.0, 8.0e6, 3.0e6, Some("rect"), 0),
            sh("r", "Root", 3.0e6, 0.2e6, 1.0e6, 0.6e6, Some("rect"), 1),
            sh("x", "Left", 1.0e6, 1.5e6, 1.0e6, 0.6e6, Some("rect"), 2),
            sh("y", "Right", 5.0e6, 1.5e6, 1.0e6, 0.6e6, Some("rect"), 3),
        ];
        let lines = vec![
            ln("a", (3.5e6, 0.8e6), (1.5e6, 1.5e6), Some("r"), Some("x")),
            ln("b", (3.5e6, 0.8e6), (5.5e6, 1.5e6), Some("r"), Some("y")),
        ];
        let out = build(&shapes, &lines, page(), DiagramMode::On, false);
        let d = &out[0].diagram;
        assert_eq!(d.kind, DiagramKind::Hierarchy);
        assert_eq!(d.lanes.len(), 1);
        assert_eq!(d.lanes[0].title, "Finance");
        assert!(d.nodes.iter().all(|n| n.lane == Some(1)));
        assert!(out[0].consumed.contains(&0));
    }

    #[test]
    fn cycle_kind() {
        let shapes = vec![
            sh("a", "A", 0.0, 0.0, 1.0e6, 1.0e6, Some("rect"), 0),
            sh("b", "B", 3.0e6, 0.0, 1.0e6, 1.0e6, Some("rect"), 1),
            sh("c", "C", 1.5e6, 3.0e6, 1.0e6, 1.0e6, Some("rect"), 2),
        ];
        let lines = vec![
            ln("1", (1.0e6, 0.5e6), (3.0e6, 0.5e6), Some("a"), Some("b")),
            ln("2", (3.5e6, 1.0e6), (2.0e6, 3.0e6), Some("b"), Some("c")),
            ln("3", (1.5e6, 3.5e6), (0.5e6, 1.0e6), Some("c"), Some("a")),
        ];
        let out = build(&shapes, &lines, page(), DiagramMode::On, false);
        assert_eq!(out[0].diagram.kind, DiagramKind::Cycle);
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "timing is measured in release")]
    fn resolve_scales_to_2000_shapes() {
        let mut shapes = Vec::new();
        let mut lines = Vec::new();
        let (cols, rows) = (40usize, 25usize);
        let (dx, dy) = (W / cols as f64, H / rows as f64);
        for r in 0..rows {
            for c in 0..cols {
                let n = r * cols + c;
                shapes.push(sh(
                    &format!("s{n}"),
                    &format!("Box {n}"),
                    c as f64 * dx + dx * 0.1,
                    r as f64 * dy + dy * 0.2,
                    dx * 0.6,
                    dy * 0.6,
                    Some("rect"),
                    n,
                ));
            }
        }
        for r in 0..rows {
            for c in 0..cols {
                let n = r * cols + c;
                let y = r as f64 * dy + dy * 0.5;
                if c + 1 < cols {
                    let x0 = c as f64 * dx + dx * 0.7;
                    lines.push(ln(
                        &format!("h{n}"),
                        (x0, y),
                        (x0 + dx * 0.4, y),
                        None,
                        None,
                    ));
                }
                if r + 1 < rows {
                    let x = c as f64 * dx + dx * 0.4;
                    let y0 = r as f64 * dy + dy * 0.8;
                    lines.push(ln(
                        &format!("v{n}"),
                        (x, y0),
                        (x, y0 + dy * 0.4),
                        None,
                        None,
                    ));
                }
            }
        }
        let t = std::time::Instant::now();
        let out = build(&shapes, &lines, page(), DiagramMode::All, false);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        // A loose bound: it catches a quadratic blow-up (seconds), not a few ms on a slow build machine.
        assert!(ms < 1000.0, "{ms} ms");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].diagram.nodes.len(), 1000);
    }

    /// Many separate components (one edge each) and lanes holding several nodes.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "timing is measured in release")]
    fn resolve_scales_with_many_components_and_lanes() {
        let mut shapes = Vec::new();
        let mut lines = Vec::new();
        let (cols, rows) = (40usize, 25usize);
        let (dx, dy) = (W / cols as f64, H / rows as f64);
        // Each cell pair (2 columns) is its own component; every 5th row has a lane across a 2-cell pair.
        for r in 0..rows {
            for c in 0..cols {
                let n = r * cols + c;
                shapes.push(sh(
                    &format!("s{n}"),
                    &format!("Box {n}"),
                    c as f64 * dx + dx * 0.1,
                    r as f64 * dy + dy * 0.2,
                    dx * 0.3,
                    dy * 0.6,
                    Some("rect"),
                    n,
                ));
                if c % 2 == 0 {
                    let y = r as f64 * dy + dy * 0.5;
                    let x0 = c as f64 * dx + dx * 0.4;
                    lines.push(ln(
                        &format!("h{n}"),
                        (x0, y),
                        (x0 + dx * 0.7, y),
                        None,
                        None,
                    ));
                }
            }
            if r % 5 == 0 {
                for c in (0..cols).step_by(2) {
                    shapes.push(sh(
                        &format!("lane{r}_{c}"),
                        "Lane",
                        c as f64 * dx,
                        r as f64 * dy,
                        dx * 2.0,
                        dy,
                        Some("rect"),
                        10_000 + r * cols + c,
                    ));
                }
            }
        }
        let t = std::time::Instant::now();
        let out = build(&shapes, &lines, page(), DiagramMode::All, false);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        // A loose bound: it catches a quadratic blow-up (seconds), not a few ms on a slow build machine.
        assert!(ms < 1000.0, "{ms} ms");
        assert_eq!(out.len(), 500);
        assert!(out.iter().any(|b| !b.diagram.lanes.is_empty()));
    }

    #[test]
    fn page_over_the_cap_is_not_read() {
        let mut shapes = Vec::new();
        let mut lines = Vec::new();
        for i in 0..(MAX_ITEMS / 2 + 1) {
            shapes.push(sh(
                &format!("s{i}"),
                "T",
                0.0,
                0.0,
                1.0,
                1.0,
                Some("rect"),
                i,
            ));
            lines.push(ln(&format!("l{i}"), (0.0, 0.0), (1.0, 1.0), None, None));
        }
        assert!(build(&shapes, &lines, page(), DiagramMode::All, false).is_empty());
        let shapes = vec![
            sh("a", "A", 0.0, 0.0, 1.0e6, 1.0e6, Some("rect"), 0),
            sh("b", "B", 3.0e6, 0.0, 1.0e6, 1.0e6, Some("rect"), 1),
        ];
        let lines = vec![ln(
            "l",
            (1.0e6, 0.5e6),
            (3.0e6, 0.5e6),
            Some("a"),
            Some("b"),
        )];
        assert!(!build(&shapes, &lines, page(), DiagramMode::All, false).is_empty());
    }

    // ---- tuning rules (labelled-set measurement) ----

    #[test]
    fn near_tie_broken_by_line_direction() {
        // Short arrow in the 0.32 M gap between A and B, 0.1 M and 0.2 M from the boxes: ends are each nearer
        // one box than the other by less than the ratio, so only the direction decides.
        let shapes = vec![
            sh("a", "A", 0.0, 0.0, 1.0e6, 1.0e6, Some("rect"), 0),
            sh("b", "B", 1.32e6, 0.0, 1.0e6, 1.0e6, Some("rect"), 1),
        ];
        let lines = vec![ln("l", (1.11e6, 0.5e6), (1.21e6, 0.5e6), None, None)];
        let out = build(&shapes, &lines, page(), DiagramMode::On, false);
        let d = &out[0].diagram;
        assert_eq!(d.edges.len(), 1);
        assert_eq!(d.edges[0].found, Found::Near);
        assert_eq!(
            (d.nodes[0].text.as_str(), d.nodes[1].text.as_str()),
            ("A", "B")
        );
        // Zero length: no direction, so no guess.
        let lines = vec![ln("l", (1.16e6, 0.5e6), (1.16e6, 0.5e6), None, None)];
        assert!(build(&shapes, &lines, page(), DiagramMode::On, false).is_empty());
    }

    #[test]
    fn label_on_a_diagonal_uses_distance_to_the_segment() {
        let shapes = vec![
            sh("a", "A", 1.0e6, 0.5e6, 1.5e6, 0.8e6, Some("rect"), 0),
            sh("b", "B", 6.0e6, 4.5e6, 1.5e6, 0.8e6, Some("rect"), 1),
            // 0.3 M (about 2.6% of the diagonal) off the middle of the diagonal, on the outer side.
            sh("t", "Yes", 3.6e6, 2.2e6, 0.6e6, 0.3e6, Some("rect"), 2),
        ];
        let lines = vec![ln(
            "l",
            (2.5e6, 1.3e6),
            (6.0e6, 4.9e6),
            Some("a"),
            Some("b"),
        )];
        let out = build(&shapes, &lines, page(), DiagramMode::On, false);
        assert_eq!(out[0].diagram.edges[0].label.as_deref(), Some("Yes"));
    }

    #[test]
    fn plain_text_columns_are_not_nodes() {
        let mut left = sh("l", "A\nB\nC", 1.0e6, 1.0e6, 1.0e6, 3.0e6, None, 0);
        let mut right = sh("r", "D\nX\nZ", 4.0e6, 1.0e6, 1.0e6, 3.0e6, None, 1);
        left.plain = true;
        right.plain = true;
        let lines = vec![
            ln("1", (2.0e6, 1.5e6), (4.0e6, 1.5e6), None, None),
            ln("2", (2.0e6, 2.5e6), (4.0e6, 2.5e6), None, None),
            ln("3", (2.0e6, 3.5e6), (4.0e6, 3.5e6), None, None),
        ];
        let shapes = vec![left, right];
        assert!(build(&shapes, &lines, page(), DiagramMode::All, false).is_empty());
        // Drawn boxes with several lines of text and several arrows between them: still a column, not a link.
        let mut shapes = shapes;
        shapes[0].plain = false;
        shapes[1].plain = false;
        assert!(build(&shapes, &lines, page(), DiagramMode::All, false).is_empty());
        // One arrow between drawn boxes is an edge.
        let one = [lines[0].p0, lines[0].p1];
        let lines = vec![ln("1", one[0], one[1], None, None)];
        assert_eq!(
            build(&shapes, &lines, page(), DiagramMode::All, false).len(),
            1
        );
    }

    #[test]
    fn arrow_between_plain_text_boxes_is_text_unless_glued_both_ends() {
        let mut a = sh("a", "Argument", 1.0e6, 1.0e6, 2.0e6, 0.6e6, None, 0);
        let mut b = sh("b", "big = max(x)", 5.0e6, 1.0e6, 2.0e6, 0.6e6, None, 1);
        a.plain = true;
        b.plain = true;
        let shapes = vec![a, b];
        let touching = vec![ln("l", (3.0e6, 1.3e6), (5.0e6, 1.3e6), None, None)];
        assert!(build(&shapes, &touching, page(), DiagramMode::On, false).is_empty());
        let glued = vec![ln(
            "l",
            (3.0e6, 1.3e6),
            (5.0e6, 1.3e6),
            Some("a"),
            Some("b"),
        )];
        assert_eq!(
            build(&shapes, &glued, page(), DiagramMode::On, false).len(),
            1
        );
    }

    #[test]
    fn line_ending_on_a_decoration_is_not_tied_to_the_node_behind() {
        let mut bubble = sh(
            "c",
            "if x < 3",
            3.0e6,
            1.0e6,
            2.0e6,
            1.0e6,
            Some("wedgeEllipseCallout"),
            2,
        );
        bubble.decor = true;
        let shapes = vec![
            sh("a", "A", 0.0, 1.0e6, 2.0e6, 1.0e6, Some("rect"), 0),
            sh("b", "B", 4.0e6, 1.0e6, 3.0e6, 1.0e6, Some("rect"), 1),
            bubble,
        ];
        // The end lies on the bubble, which lies over B: no edge to B. The decoration is not a node either.
        let lines = vec![ln("l", (2.0e6, 1.5e6), (3.0e6, 1.5e6), None, None)];
        assert!(build(&shapes, &lines, page(), DiagramMode::All, false).is_empty());
        // On B itself (outside the bubble) it is an edge.
        let lines = vec![ln("l", (2.0e6, 1.5e6), (6.0e6, 1.5e6), None, None)];
        assert_eq!(
            build(&shapes, &lines, page(), DiagramMode::All, false).len(),
            1
        );
    }

    #[test]
    fn arrow_ending_on_a_containers_border_goes_to_the_container() {
        let shapes = vec![
            sh(
                "box",
                "Software",
                3.0e6,
                1.0e6,
                5.0e6,
                4.0e6,
                Some("rect"),
                0,
            ),
            sh("c", "CPU", 3.5e6, 2.0e6, 1.5e6, 1.0e6, Some("rect"), 1),
            sh("m", "Memory", 3.5e6, 3.8e6, 1.5e6, 1.0e6, Some("rect"), 2),
            sh("io", "Devices", 0.5e6, 2.0e6, 1.5e6, 1.0e6, Some("rect"), 3),
        ];
        let lines = vec![ln("l", (2.0e6, 2.5e6), (3.0e6, 2.5e6), None, None)];
        let out = build(&shapes, &lines, page(), DiagramMode::On, false);
        let d = &out[0].diagram;
        let texts: Vec<&str> = d.nodes.iter().map(|n| n.text.as_str()).collect();
        assert!(texts.contains(&"Software") && texts.contains(&"Devices"));
        assert_eq!(d.edges.len(), 1);
        assert!(d.lanes.is_empty());
        // Into the container's middle, where a node is, it is that node.
        let lines = vec![ln("l", (2.0e6, 2.5e6), (3.6e6, 2.5e6), None, None)];
        let out = build(&shapes, &lines, page(), DiagramMode::On, false);
        assert!(out[0].diagram.nodes.iter().any(|n| n.text == "CPU"));
    }

    #[test]
    fn caption_lying_along_a_line_is_not_its_end() {
        // The arrow runs along the bottom of the caption "SQL" and ends in the gap before B.
        let shapes = vec![
            sh("a", "A", 0.0, 0.0, 1.0e6, 1.0e6, Some("rect"), 0),
            sh("t", "SQL", 1.5e6, 0.2e6, 2.0e6, 0.3e6, Some("rect"), 1),
            sh("b", "B", 5.2e6, 0.0, 1.0e6, 1.0e6, Some("rect"), 2),
        ];
        let lines = vec![ln("l", (1.0e6, 0.5e6), (5.2e6, 0.5e6), None, None)];
        let out = build(&shapes, &lines, page(), DiagramMode::All, false);
        let d = &out[0].diagram;
        let texts: Vec<&str> = d.nodes.iter().map(|n| n.text.as_str()).collect();
        assert_eq!(texts, ["A", "B"]);
    }
}
