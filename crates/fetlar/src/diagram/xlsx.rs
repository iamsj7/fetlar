//! Excel collector: `xdr:sp`, `xdr:cxnSp` and `xdr:grpSp` in a sheet's drawing part, placed by their anchors.
//! Two-cell anchors are converted with Excel's default column width and row height: only relative positions
//! matter, not exact page boxes.

use super::drawingml::{
    arrows, custgeom_ends, custgeom_is_open_line, group_xf, is_line_preset, preset, text_body, xfrm,
};
use super::geom::{bbox_of, Rect, Xf};
use super::resolve::{LineIn, ShapeIn};
use crate::pkg::{A, MC, XDR};
use crate::util::int_or;
use crate::xml::{child, is, kids, Node};

/// Default column width and row height of a sheet, in EMU (64 px, 20 px).
const COL: f64 = 609_600.0;
const ROW: f64 = 190_500.0;
const MAX_DEPTH: usize = 64;

/// The shape's `cNvPr/@id` (inside whichever `nv*Pr` wrapper it has).
pub(crate) fn shape_id(sh: Node) -> String {
    for w in ["nvSpPr", "nvCxnSpPr", "nvGrpSpPr", "nvPicPr"] {
        if let Some(c) = child(sh, XDR, w).and_then(|n| child(n, XDR, "cNvPr")) {
            return c.attribute("id").unwrap_or("").to_string();
        }
    }
    String::new()
}

fn cell_pos(m: Node) -> (f64, f64) {
    let f = |n: &str| {
        child(m, XDR, n)
            .map(|e| int_or(Some(crate::xml::text(e)), 0))
            .unwrap_or(0) as f64
    };
    (f("col") * COL + f("colOff"), f("row") * ROW + f("rowOff"))
}

/// The box an anchor gives its shape.
fn anchor_box(a: Node) -> Option<Rect> {
    let ext = |e: Node| {
        (
            int_or(e.attribute("cx"), 0) as f64,
            int_or(e.attribute("cy"), 0) as f64,
        )
    };
    let (x, y, w, h) = if let (Some(f), Some(t)) = (child(a, XDR, "from"), child(a, XDR, "to")) {
        let (p, q) = (cell_pos(f), cell_pos(t));
        (p.0, p.1, (q.0 - p.0).max(0.0), (q.1 - p.1).max(0.0))
    } else if let (Some(f), Some(e)) = (child(a, XDR, "from"), child(a, XDR, "ext")) {
        let p = cell_pos(f);
        let e = ext(e);
        (p.0, p.1, e.0, e.1)
    } else if let (Some(p), Some(e)) = (child(a, XDR, "pos"), child(a, XDR, "ext")) {
        let e = ext(e);
        (
            int_or(p.attribute("x"), 0) as f64,
            int_or(p.attribute("y"), 0) as f64,
            e.0,
            e.1,
        )
    } else {
        return None;
    };
    Some(Rect { x, y, w, h })
}

/// Shapes and lines of one drawing part (`xdr:wsDr`).
pub(crate) fn collect(root: Node, over_time: &dyn Fn() -> bool) -> (Vec<ShapeIn>, Vec<LineIn>) {
    let mut shapes = Vec::new();
    let mut lines = Vec::new();
    for a in kids(root) {
        if over_time() {
            break;
        }
        if is(a, MC, "AlternateContent") {
            if let Some(choice) = child(a, MC, "Choice") {
                for a in kids(choice) {
                    anchor(a, &mut shapes, &mut lines, over_time);
                }
            }
        } else {
            anchor(a, &mut shapes, &mut lines, over_time);
        }
    }
    let page = super::docx::page_of(&shapes);
    super::pptx::reading_order(&mut shapes, &page);
    (shapes, lines)
}

fn anchor(
    a: Node,
    shapes: &mut Vec<ShapeIn>,
    lines: &mut Vec<LineIn>,
    over_time: &dyn Fn() -> bool,
) {
    let Some(b) = anchor_box(a) else { return };
    for k in kids(a) {
        item(k, Some(b), &Xf::identity(), shapes, lines, over_time, 0);
    }
}

/// `anchor`: the box of a top-level shape (None for children, which use their own `a:xfrm`).
fn item(
    k: Node,
    anchor: Option<Rect>,
    cur: &Xf,
    shapes: &mut Vec<ShapeIn>,
    lines: &mut Vec<LineIn>,
    over_time: &dyn Fn() -> bool,
    depth: usize,
) {
    if depth >= MAX_DEPTH || over_time() {
        return;
    }
    if is(k, XDR, "grpSp") {
        let gx = child(k, XDR, "grpSpPr").and_then(|p| child(p, A, "xfrm"));
        let g = gx.and_then(group_xf).map(|g| match anchor {
            // A top-level group takes its place from the anchor.
            Some(b) => {
                let ch = gx.map(|x| (child(x, A, "chOff"), child(x, A, "chExt")));
                match ch {
                    Some((Some(co), Some(ce))) => {
                        let f = |n: Node, a: &str| int_or(n.attribute(a), 0) as f64;
                        Xf::group(
                            (b.x, b.y),
                            (b.w, b.h),
                            (f(co, "x"), f(co, "y")),
                            (f(ce, "cx"), f(ce, "cy")),
                        )
                    }
                    _ => g,
                }
            }
            None => g,
        });
        let inner = match g {
            Some(g) => g.then(cur),
            None => *cur,
        };
        for c in kids(k) {
            item(c, None, &inner, shapes, lines, over_time, depth + 1);
        }
        return;
    }
    let is_cxn = is(k, XDR, "cxnSp");
    if !(is(k, XDR, "sp") || is_cxn) {
        return;
    }
    let Some(sp_pr) = child(k, XDR, "spPr") else {
        return;
    };
    let own = child(sp_pr, A, "xfrm").and_then(xfrm);
    let (off, ext, rot, fh, fv) = match (anchor, own) {
        (Some(b), o) => (
            (b.x, b.y),
            (b.w, b.h),
            o.map_or(0, |x| x.rot),
            o.is_some_and(|x| x.flip_h),
            o.is_some_and(|x| x.flip_v),
        ),
        (None, Some(x)) => (x.off, x.ext, x.rot, x.flip_h, x.flip_v),
        (None, None) => return,
    };
    let unit = Xf::shape(off, ext, rot, fh, fv).then(cur);
    let id = shape_id(k);
    let prst = preset(sp_pr);
    let (body, rtl) = child(k, XDR, "txBody").map(text_body).unwrap_or_default();
    let line_like = is_cxn
        || (body.is_empty()
            && (prst.as_deref().is_some_and(is_line_preset) || custgeom_is_open_line(sp_pr)));
    if line_like {
        let (u0, u1) = if prst.is_none() && child(sp_pr, A, "custGeom").is_some() {
            custgeom_ends(sp_pr, ext).unwrap_or(((0.0, 0.0), (1.0, 1.0)))
        } else {
            ((0.0, 0.0), (1.0, 1.0))
        };
        let cnv = child(k, XDR, "nvCxnSpPr").and_then(|n| child(n, XDR, "cNvCxnSpPr"));
        let glue = |name: &str| {
            cnv.and_then(|c| child(c, A, name))
                .and_then(|e| e.attribute("id"))
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        let (head, tail) = arrows(sp_pr);
        lines.push(LineIn {
            id,
            p0: unit.apply(u0),
            p1: unit.apply(u1),
            st: glue("stCxn"),
            end: glue("endCxn"),
            head,
            tail,
            text: String::new(),
        });
        return;
    }
    let bbox = bbox_of(&[
        unit.apply((0.0, 0.0)),
        unit.apply((1.0, 0.0)),
        unit.apply((0.0, 1.0)),
        unit.apply((1.0, 1.0)),
    ]);
    shapes.push(ShapeIn {
        id,
        key: k.id().get_usize(),
        text: body,
        rtl,
        bbox,
        preset: prst,
        title: false,
        order: 0,
        plain: false,
        decor: false,
    });
}
