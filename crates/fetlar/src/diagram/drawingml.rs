//! DrawingML pieces shared by the PowerPoint, Word and Excel collectors: transforms, geometry, arrowheads
//! and shape text. The namespaces of the wrappers differ per format; the `a:` children do not.

use super::geom::Xf;
use crate::pkg::A;
use crate::util::{has_text, int_or, rtl_text};
use crate::xml::{child, children, is, iter, kids, text, Node};

/// A shape's `a:xfrm`: offset, extent, rotation (60,000ths of a degree) and flips.
#[derive(Clone, Copy, Debug)]
pub(super) struct Xfrm {
    pub off: (f64, f64),
    pub ext: (f64, f64),
    pub rot: i64,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl Xfrm {
    /// Unit square to the space the shape's parent uses.
    pub fn xf(&self) -> Xf {
        Xf::shape(self.off, self.ext, self.rot, self.flip_h, self.flip_v)
    }
}

fn flag(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true"))
}

/// Read an `a:xfrm` element. None without both offset and extent (the shape inherits its place).
pub(super) fn xfrm(x: Node) -> Option<Xfrm> {
    let off = child(x, A, "off")?;
    let ext = child(x, A, "ext")?;
    let f = |n: Node, a: &str| int_or(n.attribute(a), 0) as f64;
    Some(Xfrm {
        off: (f(off, "x"), f(off, "y")),
        ext: (f(ext, "cx"), f(ext, "cy")),
        rot: int_or(x.attribute("rot"), 0),
        flip_h: flag(x.attribute("flipH")),
        flip_v: flag(x.attribute("flipV")),
    })
}

/// The transform a group applies to its children: child coordinates to the group's own space.
pub(super) fn group_xf(x: Node) -> Option<Xf> {
    let off = child(x, A, "off")?;
    let ext = child(x, A, "ext")?;
    let choff = child(x, A, "chOff")?;
    let chext = child(x, A, "chExt")?;
    let f = |n: Node, a: &str, d: i64| int_or(n.attribute(a), d) as f64;
    Some(Xf::group(
        (f(off, "x", 0), f(off, "y", 0)),
        (f(ext, "cx", 1), f(ext, "cy", 1)),
        (f(choff, "x", 0), f(choff, "y", 0)),
        (f(chext, "cx", 1), f(chext, "cy", 1)),
    ))
}

/// `a:prstGeom/@prst` of a shape's properties.
pub(super) fn preset(sp_pr: Node) -> Option<String> {
    child(sp_pr, A, "prstGeom")
        .and_then(|g| g.attribute("prst"))
        .map(str::to_string)
}

/// Presets that are lines or connectors.
pub(super) fn is_line_preset(p: &str) -> bool {
    p == "line"
        || p == "straightConnector1"
        || p.starts_with("bentConnector")
        || p.starts_with("curvedConnector")
}

/// Arrowheads on a shape's line: (at the start, at the end).
pub(super) fn arrows(sp_pr: Node) -> (bool, bool) {
    let Some(ln) = child(sp_pr, A, "ln") else {
        return (false, false);
    };
    let has = |name: &str| {
        child(ln, A, name)
            .and_then(|e| e.attribute("type"))
            .is_some_and(|t| t != "none")
    };
    (has("headEnd"), has("tailEnd"))
}

fn pt(n: Node) -> Option<(f64, f64)> {
    let p = child(n, A, "pt")?;
    Some((
        int_or(p.attribute("x"), 0) as f64,
        int_or(p.attribute("y"), 0) as f64,
    ))
}

/// A freeform line: no closed path and no fill. Its ends are the first and last points of its path.
pub(super) fn custgeom_is_open_line(sp_pr: Node) -> bool {
    let Some(g) = child(sp_pr, A, "custGeom") else {
        return false;
    };
    child(sp_pr, A, "noFill").is_some() && iter(g, A, "close").next().is_none()
}

/// The two ends of a `a:custGeom` path in unit-square coordinates (the first `moveTo` point and the last
/// point of the last path), scaled by the path's own width and height, or by the shape's extent.
pub(super) fn custgeom_ends(sp_pr: Node, ext: (f64, f64)) -> Option<((f64, f64), (f64, f64))> {
    let g = child(sp_pr, A, "custGeom")?;
    let paths = child(g, A, "pathLst")?;
    let last_path = children(paths, A, "path").last()?;
    let first_path = children(paths, A, "path").next()?;
    let first = iter(first_path, A, "moveTo").next().and_then(pt)?;
    let last = iter(last_path, A, "pt")
        .last()
        .map(|p| {
            (
                int_or(p.attribute("x"), 0) as f64,
                int_or(p.attribute("y"), 0) as f64,
            )
        })
        .unwrap_or(first);
    let scale = |path: Node| {
        let w = int_or(path.attribute("w"), 0) as f64;
        let h = int_or(path.attribute("h"), 0) as f64;
        (
            if w > 0.0 { w } else { ext.0 },
            if h > 0.0 { h } else { ext.1 },
        )
    };
    let unit = |p: (f64, f64), s: (f64, f64)| {
        (
            if s.0 > 0.0 { p.0 / s.0 } else { 0.0 },
            if s.1 > 0.0 { p.1 / s.1 } else { 0.0 },
        )
    };
    Some((unit(first, scale(first_path)), unit(last, scale(last_path))))
}

/// The text of a text body, one line per paragraph with text; and whether it reads right to left.
pub(super) fn text_body(tb: Node) -> (String, bool) {
    let mut lines: Vec<String> = Vec::new();
    for p in iter(tb, A, "p") {
        let mut s = String::new();
        for r in kids(p) {
            if is(r, A, "r") || is(r, A, "fld") {
                if let Some(t) = child(r, A, "t") {
                    s.push_str(text(t));
                }
            } else if is(r, A, "br") {
                s.push(' ');
            }
        }
        if has_text(&s) {
            lines.push(s);
        }
    }
    let t = lines.join("\n");
    let rtl = rtl_text(&t);
    (t, rtl)
}
