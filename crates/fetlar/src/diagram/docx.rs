//! Word collector: `wpg:wgp` groups, `wpc:wpc` canvases and `wps:wsp` shapes inside a `w:drawing`. Connectors
//! carry `wps:cNvCnPr`. Inside `mc:AlternateContent` only the Choice is read (the Fallback is the same
//! drawing in VML).

use super::drawingml::{
    arrows, custgeom_ends, custgeom_is_open_line, group_xf, is_line_preset, preset, xfrm,
};
use super::geom::{bbox_of, Rect, Xf};
use super::resolve::{LineIn, ShapeIn};
use crate::pkg::{A, MC, W};
use crate::util::{has_text, rtl_text};
use crate::xml::{child, is, iter, kids, text, Node};

const WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const WPG: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";
const WPC: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas";
const MAX_DEPTH: usize = 64;

/// The id a shape goes by: its `wps:cNvPr/@id`, else a name made from its place in the XML. Used both to
/// glue connectors and to tell the text walker which text boxes a diagram took.
pub(crate) fn shape_id(wsp: Node) -> String {
    match child(wsp, WPS, "cNvPr")
        .and_then(|c| c.attribute("id"))
        .filter(|v| !v.is_empty())
    {
        Some(v) => v.to_string(),
        None => format!("#{}", wsp.id().get_usize()),
    }
}

/// Shapes and lines of one `w:drawing` (or any element holding drawings).
pub(crate) fn collect(el: Node, over_time: &dyn Fn() -> bool) -> (Vec<ShapeIn>, Vec<LineIn>) {
    let mut shapes = Vec::new();
    let mut lines = Vec::new();
    for gd in iter(el, A, "graphicData") {
        walk(gd, &Xf::identity(), &mut shapes, &mut lines, over_time, 0);
    }
    let page = page_of(&shapes);
    super::pptx::reading_order(&mut shapes, &page);
    (shapes, lines)
}

pub(crate) fn page_of(shapes: &[ShapeIn]) -> Rect {
    let mut pts = Vec::new();
    for s in shapes {
        pts.push((s.bbox.x, s.bbox.y));
        pts.push((s.bbox.x + s.bbox.w, s.bbox.y + s.bbox.h));
    }
    bbox_of(&pts)
}

fn walk(
    node: Node,
    cur: &Xf,
    shapes: &mut Vec<ShapeIn>,
    lines: &mut Vec<LineIn>,
    over_time: &dyn Fn() -> bool,
    depth: usize,
) {
    if depth >= MAX_DEPTH {
        return;
    }
    for k in kids(node) {
        if over_time() {
            return;
        }
        if is(k, MC, "AlternateContent") {
            if let Some(choice) = child(k, MC, "Choice") {
                walk(choice, cur, shapes, lines, over_time, depth + 1);
            }
        } else if is(k, WPG, "wgp") || is(k, WPG, "grpSp") {
            let g = child(k, WPG, "grpSpPr")
                .and_then(|p| child(p, A, "xfrm"))
                .and_then(group_xf);
            let inner = match g {
                Some(g) => g.then(cur),
                None => *cur,
            };
            walk(k, &inner, shapes, lines, over_time, depth + 1);
        } else if is(k, WPC, "wpc") {
            walk(k, cur, shapes, lines, over_time, depth + 1);
        } else if is(k, WPS, "wsp") {
            wsp(k, cur, shapes, lines);
        }
    }
}

fn wsp(sh: Node, cur: &Xf, shapes: &mut Vec<ShapeIn>, lines: &mut Vec<LineIn>) {
    let Some(sp_pr) = child(sh, WPS, "spPr") else {
        return;
    };
    let Some(x) = child(sp_pr, A, "xfrm").and_then(xfrm) else {
        return;
    };
    let id = shape_id(sh);
    let unit = x.xf().then(cur);
    let cnv = child(sh, WPS, "cNvCnPr");
    let mut body = String::new();
    if let Some(tx) = child(sh, WPS, "txbx").and_then(|t| child(t, W, "txbxContent")) {
        let mut ls: Vec<String> = Vec::new();
        for p in iter(tx, W, "p") {
            let t: String = iter(p, W, "t").map(text).collect();
            if has_text(&t) {
                ls.push(t);
            }
        }
        body = ls.join("\n");
    }
    let prst = preset(sp_pr);
    let line_like = cnv.is_some()
        || (body.is_empty()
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
    let rtl = rtl_text(&body);
    shapes.push(ShapeIn {
        id,
        text: body,
        rtl,
        bbox,
        preset: prst,
        title: false,
        order: 0,
    });
}
