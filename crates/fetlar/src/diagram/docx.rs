//! Word collector: `wpg:wgp` groups, `wpc:wpc` canvases and `wps:wsp` shapes inside a `w:drawing`. Connectors
//! carry `wps:cNvCnPr`. Inside `mc:AlternateContent` only the Choice is read (the Fallback is the same
//! drawing in VML).

use super::drawingml::{
    arrows, custgeom_ends, custgeom_is_open_line, group_xf, is_line_preset, preset, xfrm,
};
use super::geom::{bbox_of, Rect, Xf};
use super::resolve::{LineIn, ShapeIn};
use crate::pkg::{A, MC, W};
use crate::xml::{child, is, iter_outside, kids, Node};

const WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const WPG: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";
const WPC: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas";
const MAX_DEPTH: usize = 64;

/// The id the file gives a shape (`wps:cNvPr/@id`); empty when it has none.
fn shape_id(wsp: Node) -> String {
    child(wsp, WPS, "cNvPr")
        .and_then(|c| c.attribute("id"))
        .unwrap_or("")
        .to_string()
}

/// Whether `n` is a `wps:wsp`.
pub(crate) fn is_wsp(n: Node) -> bool {
    is(n, WPS, "wsp")
}

/// A shape's text box: the index of its `ShapeIn` and its `w:txbxContent`. The caller reads the text with the
/// document's own rules (hidden text, fields), then calls [`finish`].
pub(crate) type Body<'a, 'i> = (usize, Node<'a, 'i>);

/// Shapes (without text) and lines of one `w:drawing` (or any element holding drawings), and the text boxes.
pub(crate) fn collect<'a, 'i>(
    el: Node<'a, 'i>,
    over_time: &dyn Fn() -> bool,
) -> (Vec<ShapeIn>, Vec<LineIn>, Vec<Body<'a, 'i>>) {
    let mut shapes = Vec::new();
    let mut lines = Vec::new();
    let mut bodies = Vec::new();
    // Only this drawing's own level: drawings inside a text box are read when that text box is.
    for gd in iter_outside(el, A, "graphicData", (W, "txbxContent")) {
        if shapes.len() + lines.len() > super::resolve::MAX_ITEMS {
            break; // past the per-page cap the diagram is not built anyway
        }
        walk(
            gd,
            &Xf::identity(),
            &mut shapes,
            &mut lines,
            &mut bodies,
            over_time,
            0,
        );
    }
    (shapes, lines, bodies)
}

/// Number the shapes in reading order, once their text is in.
pub(crate) fn finish(shapes: &mut [ShapeIn]) {
    let page = page_of(shapes);
    super::pptx::reading_order(shapes, &page);
}

pub(crate) fn page_of(shapes: &[ShapeIn]) -> Rect {
    let mut pts = Vec::new();
    for s in shapes {
        pts.push((s.bbox.x, s.bbox.y));
        pts.push((s.bbox.x + s.bbox.w, s.bbox.y + s.bbox.h));
    }
    bbox_of(&pts)
}

fn walk<'a, 'i>(
    node: Node<'a, 'i>,
    cur: &Xf,
    shapes: &mut Vec<ShapeIn>,
    lines: &mut Vec<LineIn>,
    bodies: &mut Vec<Body<'a, 'i>>,
    over_time: &dyn Fn() -> bool,
    depth: usize,
) {
    if depth >= MAX_DEPTH {
        return;
    }
    for k in kids(node) {
        if over_time() || shapes.len() + lines.len() > super::resolve::MAX_ITEMS {
            return;
        }
        if is(k, MC, "AlternateContent") {
            if let Some(choice) = child(k, MC, "Choice") {
                walk(choice, cur, shapes, lines, bodies, over_time, depth + 1);
            }
        } else if is(k, WPG, "wgp") || is(k, WPG, "grpSp") {
            let g = child(k, WPG, "grpSpPr")
                .and_then(|p| child(p, A, "xfrm"))
                .and_then(group_xf);
            let inner = match g {
                Some(g) => g.then(cur),
                None => *cur,
            };
            walk(k, &inner, shapes, lines, bodies, over_time, depth + 1);
        } else if is(k, WPC, "wpc") {
            walk(k, cur, shapes, lines, bodies, over_time, depth + 1);
        } else if is(k, WPS, "wsp") {
            wsp(k, cur, shapes, lines, bodies);
        }
    }
}

fn wsp<'a, 'i>(
    sh: Node<'a, 'i>,
    cur: &Xf,
    shapes: &mut Vec<ShapeIn>,
    lines: &mut Vec<LineIn>,
    bodies: &mut Vec<Body<'a, 'i>>,
) {
    let Some(sp_pr) = child(sh, WPS, "spPr") else {
        return;
    };
    let Some(x) = child(sp_pr, A, "xfrm").and_then(xfrm) else {
        return;
    };
    let id = shape_id(sh);
    let unit = x.xf().then(cur);
    let cnv = child(sh, WPS, "cNvCnPr");
    let txbx = child(sh, WPS, "txbx").and_then(|t| child(t, W, "txbxContent"));
    let prst = preset(sp_pr);
    let line_like = cnv.is_some()
        || (txbx.is_none()
            && (prst.as_deref().is_some_and(is_line_preset) || custgeom_is_open_line(sp_pr)));
    if line_like {
        let (u0, u1) = if prst.is_none() && child(sp_pr, A, "custGeom").is_some() {
            custgeom_ends(sp_pr, x.ext).unwrap_or(((0.0, 0.0), (1.0, 1.0)))
        } else {
            ((0.0, 0.0), (1.0, 1.0))
        };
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
    if let Some(t) = txbx {
        bodies.push((shapes.len(), t));
    }
    shapes.push(ShapeIn {
        id,
        key: sh.id().get_usize(),
        text: String::new(),
        rtl: false,
        bbox,
        preset: prst,
        title: false,
        order: 0,
        plain: false,
        decor: false,
    });
}
