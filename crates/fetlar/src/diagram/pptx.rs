//! PowerPoint collector: walks a slide's shape tree (groups included) and returns the shapes and lines with
//! their boxes in slide coordinates. It only reads; `resolve::build` makes the graphs.

use super::drawingml::{
    arrows, custgeom_ends, custgeom_is_open_line, group_xf, is_line_preset, preset, text_body, xfrm,
};
use super::geom::{bbox_of, Rect, Xf};
use super::resolve::{LineIn, ShapeIn};
use crate::pkg::{A, MC, P};
use crate::util::rtl_text_of;
use crate::xml::{child, is, kids, path, Node};

const MAX_DEPTH: usize = 256;

/// Shapes and lines of one slide, with reading-order indices on the shapes.
pub(crate) fn collect(
    tree: Node,
    page: Rect,
    over_time: &dyn Fn() -> bool,
) -> (Vec<ShapeIn>, Vec<LineIn>) {
    let mut shapes = Vec::new();
    let mut lines = Vec::new();
    walk(tree, &Xf::identity(), &mut shapes, &mut lines, over_time, 0);
    reading_order(&mut shapes, &page);
    (shapes, lines)
}

/// Reading order like the slide's text walker: rows of shapes whose tops are close (4% of the slide height),
/// each row left to right, or right to left on a right-to-left slide.
pub(super) fn reading_order(shapes: &mut [ShapeIn], page: &Rect) {
    let rtl = rtl_text_of(shapes.iter().map(|s| s.text.as_str()));
    let mut idx: Vec<usize> = (0..shapes.len()).collect();
    idx.sort_by(|&a, &b| {
        let (sa, sb) = (shapes.get(a), shapes.get(b));
        match (sa, sb) {
            (Some(x), Some(y)) => x
                .bbox
                .y
                .total_cmp(&y.bbox.y)
                .then(x.bbox.x.total_cmp(&y.bbox.x)),
            _ => std::cmp::Ordering::Equal,
        }
    });
    let tol = page.h * 0.04;
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut top: Option<f64> = None;
    for i in idx {
        let y = shapes.get(i).map_or(0.0, |s| s.bbox.y);
        if top.is_none_or(|t| y - t > tol) {
            rows.push(Vec::new());
            top = Some(y);
        }
        if let Some(r) = rows.last_mut() {
            r.push(i);
        }
    }
    let mut n = 0;
    for mut row in rows {
        row.sort_by(|&a, &b| {
            let (xa, xb) = (
                shapes.get(a).map_or(0.0, |s| s.bbox.x),
                shapes.get(b).map_or(0.0, |s| s.bbox.x),
            );
            if rtl {
                xb.total_cmp(&xa)
            } else {
                xa.total_cmp(&xb)
            }
        });
        for i in row {
            if let Some(s) = shapes.get_mut(i) {
                s.order = n;
            }
            n += 1;
        }
    }
}

fn walk(
    tree: Node,
    cur: &Xf,
    shapes: &mut Vec<ShapeIn>,
    lines: &mut Vec<LineIn>,
    over_time: &dyn Fn() -> bool,
    depth: usize,
) {
    if depth >= MAX_DEPTH {
        return;
    }
    for sh in kids(tree) {
        if over_time() {
            return;
        }
        if is(sh, MC, "AlternateContent") {
            if let Some(choice) = child(sh, MC, "Choice") {
                walk(choice, cur, shapes, lines, over_time, depth + 1);
            }
        } else if is(sh, P, "grpSp") {
            let g = path(sh, &[(P, "grpSpPr"), (A, "xfrm")]).and_then(group_xf);
            let inner = match g {
                Some(g) => g.then(cur),
                None => *cur,
            };
            walk(sh, &inner, shapes, lines, over_time, depth + 1);
        } else if is(sh, P, "sp") {
            sp(sh, cur, shapes, lines);
        } else if is(sh, P, "cxnSp") {
            cxn_sp(sh, cur, lines);
        } else if is(sh, P, "pic") {
            pic(sh, cur, shapes);
        }
    }
}

fn id_of(nv: Option<Node>) -> String {
    nv.and_then(|n| child(n, P, "cNvPr"))
        .and_then(|c| c.attribute("id"))
        .unwrap_or("")
        .to_string()
}

fn page_box(unit_xf: &Xf) -> Rect {
    bbox_of(&[
        unit_xf.apply((0.0, 0.0)),
        unit_xf.apply((1.0, 0.0)),
        unit_xf.apply((0.0, 1.0)),
        unit_xf.apply((1.0, 1.0)),
    ])
}

fn sp(sh: Node, cur: &Xf, shapes: &mut Vec<ShapeIn>, lines: &mut Vec<LineIn>) {
    let nv = child(sh, P, "nvSpPr");
    let id = id_of(nv);
    let Some(sp_pr) = child(sh, P, "spPr") else {
        return;
    };
    let Some(x) = child(sp_pr, A, "xfrm").and_then(xfrm) else {
        return; // inherits its place from the layout: not a diagram element
    };
    let unit = x.xf().then(cur);
    let (text, rtl) = child(sh, P, "txBody").map(text_body).unwrap_or_default();
    let prst = preset(sp_pr);
    let has_text = !text.is_empty();
    let line_like =
        !has_text && (prst.as_deref().is_some_and(is_line_preset) || custgeom_is_open_line(sp_pr));
    if line_like {
        let (u0, u1) = if prst.is_some() {
            ((0.0, 0.0), (1.0, 1.0))
        } else {
            custgeom_ends(sp_pr, x.ext).unwrap_or(((0.0, 0.0), (1.0, 1.0)))
        };
        let (head, tail) = arrows(sp_pr);
        lines.push(LineIn {
            id,
            p0: unit.apply(u0),
            p1: unit.apply(u1),
            st: None,
            end: None,
            head,
            tail,
            text: String::new(),
        });
        return;
    }
    let ph = path(sh, &[(P, "nvSpPr"), (P, "nvPr"), (P, "ph")]).is_some();
    let plain = has_text && is_plain(sh, sp_pr);
    let decor = prst.as_deref().is_some_and(is_callout);
    shapes.push(ShapeIn {
        id,
        key: sh.id().get_usize(),
        text,
        rtl,
        bbox: page_box(&unit),
        preset: prst,
        title: ph,
        order: 0,
        plain,
        decor,
    });
}

fn cxn_sp(sh: Node, cur: &Xf, lines: &mut Vec<LineIn>) {
    let nv = child(sh, P, "nvCxnSpPr");
    let id = id_of(nv);
    let Some(sp_pr) = child(sh, P, "spPr") else {
        return;
    };
    let Some(x) = child(sp_pr, A, "xfrm").and_then(xfrm) else {
        return;
    };
    let unit = x.xf().then(cur);
    let (u0, u1) = if child(sp_pr, A, "custGeom").is_some() {
        custgeom_ends(sp_pr, x.ext).unwrap_or(((0.0, 0.0), (1.0, 1.0)))
    } else {
        ((0.0, 0.0), (1.0, 1.0))
    };
    let cnv = nv.and_then(|n| child(n, P, "cNvCxnSpPr"));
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
}

fn pic(sh: Node, cur: &Xf, shapes: &mut Vec<ShapeIn>) {
    let nv = child(sh, P, "nvPicPr");
    let alt = nv
        .and_then(|n| child(n, P, "cNvPr"))
        .and_then(|c| c.attribute("descr"))
        .unwrap_or("")
        .trim()
        .to_string();
    let Some(x) = path(sh, &[(P, "spPr"), (A, "xfrm")]).and_then(xfrm) else {
        return;
    };
    let rtl = crate::util::rtl_text(&alt);
    // A picture whose name is a file name says nothing: it is a decoration.
    let decor = alt.is_empty() || file_name_like(&alt);
    shapes.push(ShapeIn {
        id: id_of(nv),
        key: sh.id().get_usize(),
        text: if decor { String::new() } else { alt },
        rtl,
        bbox: page_box(&x.xf().then(cur)),
        preset: Some("rect".into()),
        title: false,
        order: 0,
        plain: false,
        decor,
    });
}

/// Callout presets (`wedgeRoundRectCallout`, `borderCallout1`, `cloudCallout` ...): speech bubbles and notes.
fn is_callout(p: &str) -> bool {
    p.ends_with("Callout") || p.contains("Callout")
}

/// "source2.png", "image1.jpeg", "IMG_0034.jpg": a name the camera or the tool gave (a file name with a
/// digit in it), not a description. "database.png" still says something.
fn file_name_like(alt: &str) -> bool {
    let a = alt.trim().to_ascii_lowercase();
    let ext = [
        ".png", ".jpg", ".jpeg", ".gif", ".bmp", ".tif", ".tiff", ".svg", ".emf", ".wmf", ".webp",
    ];
    ext.iter().any(|e| a.ends_with(e)) && a.chars().any(|c| c.is_ascii_digit())
}

/// No fill, no outline and no theme style: a text box that is only words.
fn is_plain(sh: Node, sp_pr: Node) -> bool {
    if child(sh, P, "style").is_some() {
        return false;
    }
    let filled = ["solidFill", "gradFill", "blipFill", "pattFill"]
        .iter()
        .any(|f| child(sp_pr, A, f).is_some());
    let outlined = child(sp_pr, A, "ln").is_some_and(|ln| {
        ["solidFill", "gradFill", "pattFill"]
            .iter()
            .any(|f| child(ln, A, f).is_some())
    });
    !filled && !outlined
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decorations() {
        assert!(is_callout("wedgeRoundRectCallout"));
        assert!(is_callout("borderCallout1"));
        assert!(is_callout("cloudCallout"));
        assert!(!is_callout("rect"));
        assert!(file_name_like("source2.png"));
        assert!(file_name_like("IMG_0034.JPG"));
        assert!(!file_name_like("database.png"));
        assert!(!file_name_like("A server rack with 3 units"));
    }
}
