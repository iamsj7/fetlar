//! Geometry primitives: rectangles, affine transforms for shapes and groups, distances.

/// A box in page units (EMU).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn cx(&self) -> f64 {
        self.x + self.w / 2.0
    }
    pub fn cy(&self) -> f64 {
        self.y + self.h / 2.0
    }
    pub fn diagonal(&self) -> f64 {
        self.w.hypot(self.h)
    }
    pub fn contains_rect(&self, o: &Rect) -> bool {
        o.x >= self.x
            && o.y >= self.y
            && o.x + o.w <= self.x + self.w
            && o.y + o.h <= self.y + self.h
    }
}

/// An affine transform of the plane: `(x, y) -> (a x + c y + e, b x + d y + f)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Xf {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    e: f64,
    f: f64,
}

impl Xf {
    pub fn identity() -> Xf {
        Xf {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        }
    }

    /// A group's transform: child coordinates (`ch_off`, `ch_ext`) to the group's own space (`off`, `ext`).
    /// A group with an empty child extent maps by translation only.
    pub fn group(off: (f64, f64), ext: (f64, f64), ch_off: (f64, f64), ch_ext: (f64, f64)) -> Xf {
        let sx = if ch_ext.0.abs() > f64::EPSILON {
            ext.0 / ch_ext.0
        } else {
            1.0
        };
        let sy = if ch_ext.1.abs() > f64::EPSILON {
            ext.1 / ch_ext.1
        } else {
            1.0
        };
        Xf {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            e: off.0 - ch_off.0 * sx,
            f: off.1 - ch_off.1 * sy,
        }
    }

    /// A shape's transform: the unit square (0..1, 0..1) to the page. Flips apply first, then the rotation
    /// (clockwise, in 60,000ths of a degree) about the shape's centre.
    pub fn shape(
        off: (f64, f64),
        ext: (f64, f64),
        rot_60000ths: i64,
        flip_h: bool,
        flip_v: bool,
    ) -> Xf {
        let (w, h) = ext;
        let (fx, fy) = (
            if flip_h { -1.0 } else { 1.0 },
            if flip_v { -1.0 } else { 1.0 },
        );
        let theta = (rot_60000ths as f64 / 60000.0).to_radians();
        let (s, co) = theta.sin_cos();
        // p = centre + R * F * (u*w - w/2, v*h - h/2)
        let (cx, cy) = (off.0 + w / 2.0, off.1 + h / 2.0);
        let a = co * fx * w;
        let b = s * fx * w;
        let c = -s * fy * h;
        let d = co * fy * h;
        let e = cx - (a + c) / 2.0;
        let f = cy - (b + d) / 2.0;
        Xf { a, b, c, d, e, f }
    }

    /// This transform first, then `outer`.
    pub fn then(&self, outer: &Xf) -> Xf {
        Xf {
            a: outer.a * self.a + outer.c * self.b,
            b: outer.b * self.a + outer.d * self.b,
            c: outer.a * self.c + outer.c * self.d,
            d: outer.b * self.c + outer.d * self.d,
            e: outer.a * self.e + outer.c * self.f + outer.e,
            f: outer.b * self.e + outer.d * self.f + outer.f,
        }
    }

    pub fn apply(&self, p: (f64, f64)) -> (f64, f64) {
        (
            self.a * p.0 + self.c * p.1 + self.e,
            self.b * p.0 + self.d * p.1 + self.f,
        )
    }
}

/// Distance from a point to a rectangle: 0 inside or on the edge.
pub(crate) fn dist_point_rect(p: (f64, f64), r: &Rect) -> f64 {
    let dx = (r.x - p.0).max(0.0).max(p.0 - (r.x + r.w));
    let dy = (r.y - p.1).max(0.0).max(p.1 - (r.y + r.h));
    dx.hypot(dy)
}

/// Distance from a point to the segment `a`-`b`.
pub(crate) fn dist_point_segment(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 <= f64::EPSILON {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    (p.0 - (a.0 + t * dx)).hypot(p.1 - (a.1 + t * dy))
}

/// The smallest rectangle holding all points (zero-sized for none).
pub(crate) fn bbox_of(points: &[(f64, f64)]) -> Rect {
    let Some(&(x0, y0)) = points.first() else {
        return Rect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        };
    };
    let (mut lo, mut hi) = ((x0, y0), (x0, y0));
    for &(x, y) in points {
        lo = (lo.0.min(x), lo.1.min(y));
        hi = (hi.0.max(x), hi.1.max(y));
    }
    Rect {
        x: lo.0,
        y: lo.1,
        w: hi.0 - lo.0,
        h: hi.1 - lo.1,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    #[test]
    fn flip_h_swaps_ends() {
        let xf = Xf::shape((10.0, 10.0), (100.0, 50.0), 0, true, false);
        assert!(close(xf.apply((0.0, 0.0)), (110.0, 10.0)));
        assert!(close(xf.apply((1.0, 1.0)), (10.0, 60.0)));
    }

    #[test]
    fn flip_v_swaps_ends() {
        let xf = Xf::shape((10.0, 10.0), (100.0, 50.0), 0, false, true);
        assert!(close(xf.apply((0.0, 0.0)), (10.0, 60.0)));
    }

    #[test]
    fn rot_90_about_centre() {
        // A 100x50 box turned 90 degrees clockwise about its centre (50, 25): the top-left corner goes to
        // the top-right of the turned box, (75, -25). (The brief's (25, -25) is the top-left corner, which a
        // clockwise turn cannot give.)
        let xf = Xf::shape((0.0, 0.0), (100.0, 50.0), 5_400_000, false, false);
        assert!(close(xf.apply((0.0, 0.0)), (75.0, -25.0)));
        assert!(close(xf.apply((1.0, 1.0)), (25.0, 75.0)));
    }

    #[test]
    fn nested_group() {
        let g = Xf::group((1000.0, 1000.0), (200.0, 200.0), (0.0, 0.0), (100.0, 100.0));
        assert!(close(g.apply((10.0, 20.0)), (1020.0, 1040.0)));
        let inner = Xf::group((10.0, 10.0), (50.0, 50.0), (0.0, 0.0), (50.0, 50.0));
        // inner child space -> group child space -> page
        assert!(close(inner.then(&g).apply((5.0, 5.0)), (1030.0, 1030.0)));
    }

    #[test]
    fn dist_inside_is_zero() {
        let r = Rect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        };
        assert_eq!(dist_point_rect((5.0, 5.0), &r), 0.0);
        assert_eq!(dist_point_rect((13.0, 14.0), &r), 5.0);
    }

    #[test]
    fn bbox_and_segment() {
        let r = bbox_of(&[(1.0, 5.0), (4.0, 2.0)]);
        assert_eq!(
            r,
            Rect {
                x: 1.0,
                y: 2.0,
                w: 3.0,
                h: 3.0
            }
        );
        assert_eq!(dist_point_segment((5.0, 5.0), (0.0, 0.0), (10.0, 0.0)), 5.0);
    }
}
