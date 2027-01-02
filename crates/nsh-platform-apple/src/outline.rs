//! Boxes with rounded corners as Core Graphics paths: the shapes the macOS
//! and iOS decorations fill, stroke and mask with.

use nsh_core::{
    CornerRadii, Corners, Point, Points,
    geometry::{bounds, point, size},
    shape::{Segment, rounded_rect},
};
use objc2_core_foundation::{CFRetained, CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGContext, CGMutablePath};

/// `rect` shrunk by `d` on every side.
pub fn inset(rect: CGRect, d: CGFloat) -> CGRect {
    CGRect::new(
        CGPoint::new(rect.origin.x + d, rect.origin.y + d),
        CGSize::new(
            (rect.size.width - 2.0 * d).max(0.0),
            (rect.size.height - 2.0 * d).max(0.0),
        ),
    )
}

/// A rectangle with the corners `radii` (circular or continuous).
pub fn rounded(rect: CGRect, radii: CornerRadii) -> CFRetained<CGMutablePath> {
    let path = CGMutablePath::new();
    add_rounded(&path, rect, radii, false);
    path
}

/// Adds a rectangle with the corners `radii` to `path`, counterclockwise
/// with `reverse` (a hole under the non-zero rule).
pub fn add_rounded(path: &CGMutablePath, rect: CGRect, radii: CornerRadii, reverse: bool) {
    let corners = radii.to_array().map(|r| (r.0 as CGFloat, r.0 as CGFloat));
    add_outline(path, rect, corners, radii.continuous, reverse);
}

/// Adds the outline of [`rounded`] to the path `cx` is building: for a box that
/// is only drawn, without a path object in between.
pub fn add_rounded_to(cx: &CGContext, rect: CGRect, radii: CornerRadii) {
    let corners = radii.to_array().map(|r| (r.0 as CGFloat, r.0 as CGFloat));
    let c = Some(cx);
    let cg = |p: Point<Points>| (p.x.0 as CGFloat, p.y.0 as CGFloat);
    segments(rect, corners, radii.continuous, false, &mut |s| match s {
        Segment::Move(to) => {
            let (x, y) = cg(to);
            CGContext::move_to_point(c, x, y);
        }
        Segment::Line(to) => {
            let (x, y) = cg(to);
            CGContext::add_line_to_point(c, x, y);
        }
        Segment::Cubic([c1, c2, to]) => {
            let ((x1, y1), (x2, y2), (x, y)) = (cg(c1), cg(c2), cg(to));
            CGContext::add_curve_to_point(c, x1, y1, x2, y2, x, y);
        }
        Segment::Close => CGContext::close_path(c),
    });
}

/// The area between the outer edge of `rect` (corners `radii`) and the inner
/// edge of borders `[top, right, bottom, left]` wide. Inner corners are
/// elliptical where the adjacent sides differ.
///
/// The inner edge runs the other way round: the two lie on each other along a
/// side without width, and Core Animation draws a line between edges that run
/// alike as soon as they are off the pixel grid.
pub fn ring(rect: CGRect, radii: CornerRadii, widths: [CGFloat; 4]) -> CFRetained<CGMutablePath> {
    let path = rounded(rect, radii);
    let [top, right, bottom, left] = widths;
    let inner = CGRect::new(
        CGPoint::new(rect.origin.x + left, rect.origin.y + top),
        CGSize::new(
            rect.size.width - left - right,
            rect.size.height - top - bottom,
        ),
    );
    if inner.size.width <= 0.0 || inner.size.height <= 0.0 {
        return path;
    }
    let [tl, tr, br, bl] = radii.to_array().map(|r| r.0 as CGFloat);
    // (horizontal, vertical) radii of each inner corner.
    let corner = |r: CGFloat, h: CGFloat, v: CGFloat| ((r - h).max(0.0), (r - v).max(0.0));
    let corners = [
        corner(tl, left, top),
        corner(tr, right, top),
        corner(br, right, bottom),
        corner(bl, left, bottom),
    ];
    add_outline(&path, inner, corners, radii.continuous, true);
    path
}

/// The area of [`ring`] for square corners, as one bar along each side with a
/// width: less to build and to draw. Core Animation cannot move bars to a ring
/// or to more of them (`animated_path`), so they are for a border whose path
/// it does not animate.
pub fn bars(rect: CGRect, widths: [CGFloat; 4]) -> CFRetained<CGMutablePath> {
    let path = CGMutablePath::new();
    let bar = |x, y, width, height| {
        if width > 0.0 && height > 0.0 {
            let bar = CGRect::new(CGPoint::new(x, y), CGSize::new(width, height));
            // SAFETY: a valid mutable path and a null transform.
            unsafe { CGMutablePath::add_rect(Some(&path), std::ptr::null(), bar) };
        }
    };
    let (CGPoint { x, y }, CGSize { width, height }) = (rect.origin, rect.size);
    let [top, right, bottom, left] = widths;
    let between = height - top - bottom;
    if between <= 0.0 || width - left - right <= 0.0 {
        bar(x, y, width, height);
    } else {
        bar(x, y, width, top);
        bar(x, y + height - bottom, width, bottom);
        bar(x, y + top, left, between);
        bar(x + width - right, y + top, right, between);
    }
    path
}

/// Adds `nsh_core::shape::rounded_rect` to `path`: `rect` with elliptical
/// `corners` (horizontal and vertical radii, clockwise from the top left).
fn add_outline(
    path: &CGMutablePath,
    rect: CGRect,
    corners: [(CGFloat, CGFloat); 4],
    continuous: bool,
    reverse: bool,
) {
    segments(rect, corners, continuous, reverse, &mut |s| add(path, s));
}

/// Side `side` (`0` the top, then clockwise) of the outline [`rounded`] draws:
/// an open line from the middle of one corner to the middle of the next. It
/// has the same segments on every box, as Core Animation moves one path to
/// another point by point.
pub fn rounded_side(rect: CGRect, radii: CornerRadii, side: usize) -> CFRetained<CGMutablePath> {
    // The corner each side ends in: where it begins and the points of its curves
    // (none, one or three), and how many points it has.
    let none = point(Points::ZERO, Points::ZERO);
    let mut corners = [([none; 10], 0); 4];
    let mut count = 0;
    let circles = radii.to_array().map(|r| (r.0 as CGFloat, r.0 as CGFloat));
    segments(rect, circles, radii.continuous, false, &mut |s| match s {
        Segment::Move(to) | Segment::Line(to) => {
            corners[count] = ([to; 10], 1);
            count += 1;
        }
        Segment::Cubic(curve) => {
            let (points, len) = &mut corners[count - 1];
            points[*len..*len + 3].copy_from_slice(&curve);
            *len += 3;
        }
        Segment::Close => {}
    });
    let (points, len) = &corners[side];
    let [corner, into @ ..] = first_half(&points[..*len]);
    let (points, len) = &mut corners[(side + 3) % 4];
    points[..*len].reverse();
    let mut before = first_half(&points[..*len]);
    before.reverse();
    let [start, out_of @ ..] = before;

    let path = CGMutablePath::new();
    let curves = |points: [Point<Points>; 6]| {
        for &curve in points.as_chunks().0 {
            add(&path, Segment::Cubic(curve));
        }
    };
    add(&path, Segment::Move(start));
    curves(out_of);
    add(&path, Segment::Line(corner));
    curves(into);
    path
}

/// A corner to the middle of its arc: where it begins, the curve that leads a
/// continuous one into its arc, and half of the arc. A curve that the corner
/// does not have is there without length.
fn first_half(corner: &[Point<Points>]) -> [Point<Points>; 7] {
    let [start, a, b, c, d, e, f] = match *corner {
        [start, a, b, c, d, e, f, ..] => [start, a, b, c, d, e, f],
        [start, d, e, f] => [start, start, start, start, d, e, f],
        _ => [corner[0]; 7],
    };
    let mid = |p: Point<Points>, q: Point<Points>| point((p.x + q.x) / 2.0, (p.y + q.y) / 2.0);
    let (cd, de, ef) = (mid(c, d), mid(d, e), mid(e, f));
    let (cde, def) = (mid(cd, de), mid(de, ef));
    [start, a, b, c, cd, cde, mid(cde, def)]
}

/// The segments of `nsh_core::shape::rounded_rect`.
fn segments(
    rect: CGRect,
    corners: [(CGFloat, CGFloat); 4],
    continuous: bool,
    reverse: bool,
    out: &mut impl FnMut(Segment),
) {
    let pt = |v: CGFloat| Points(v as f32);
    let rect = bounds(
        point(pt(rect.origin.x), pt(rect.origin.y)),
        size(pt(rect.size.width), pt(rect.size.height)),
    );
    let [tl, tr, br, bl] = corners.map(|(h, v)| size(pt(h), pt(v)));
    let corners = Corners {
        top_left: tl,
        top_right: tr,
        bottom_right: br,
        bottom_left: bl,
    };
    rounded_rect(rect, corners, continuous, reverse, out);
}

/// Adds `segment` to `path`.
fn add(path: &CGMutablePath, segment: Segment) {
    let cg = |p: Point<Points>| (p.x.0 as CGFloat, p.y.0 as CGFloat);
    let p = Some(path);
    let m = std::ptr::null();
    // SAFETY: a valid mutable path and a null transform.
    unsafe {
        match segment {
            Segment::Move(to) => {
                let (x, y) = cg(to);
                CGMutablePath::move_to_point(p, m, x, y)
            }
            Segment::Line(to) => {
                let (x, y) = cg(to);
                CGMutablePath::add_line_to_point(p, m, x, y)
            }
            Segment::Cubic([c1, c2, to]) => {
                let ((a, b), (c, d), (x, y)) = (cg(c1), cg(c2), cg(to));
                CGMutablePath::add_curve_to_point(p, m, a, b, c, d, x, y)
            }
            Segment::Close => CGMutablePath::close_subpath(p),
        }
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::geometry::px;
    use objc2_core_graphics::{CGPath, CGPathElementType};

    use super::*;
    use crate::{animated_path::elements, canvas_image::bitmap_context};

    /// The area `path` runs around clockwise, less what it runs around the
    /// other way, with curves as straight lines.
    fn area(path: &CGPath) -> f64 {
        let (mut start, mut at, mut sum) = (CGPoint::ZERO, CGPoint::ZERO, 0.0);
        for element in elements(path) {
            let to = match element.kind {
                CGPathElementType::CloseSubpath => start,
                _ => element.points[2],
            };
            if element.kind == CGPathElementType::MoveToPoint {
                start = to;
            } else {
                sum += (at.x * to.y - to.x * at.y) / 2.0;
            }
            at = to;
        }
        sum
    }

    /// The edges undo each other where they lie on each other: along a side
    /// without width, and around the corners next to it.
    #[test]
    fn the_inner_edge_of_a_ring_runs_against_the_outer_one() {
        let rect = CGRect::new(CGPoint::ZERO, CGSize::new(100.0, 40.0));
        for (widths, radius, expected) in [
            ([0.0, 0.0, 4.0, 0.0], 0.0, 400.0),
            ([0.0, 1.0, 0.0, 1.0], 0.0, 80.0),
            ([1.0, 2.0, 3.0, 4.0], 0.0, 616.0),
            ([0.0, 0.0, 4.0, 0.0], 10.0, 360.0),
        ] {
            let ring = ring(rect, CornerRadii::all(px(radius)), widths);
            assert_eq!(area(&ring), expected, "{widths:?}, corners {radius}");
        }
    }

    #[test]
    fn the_bars_of_a_square_border_cover_what_its_ring_does() {
        let rect = CGRect::new(CGPoint::new(3.0, 5.0), CGSize::new(100.0, 40.0));
        for widths in [
            [0.0, 0.0, 4.0, 0.0],
            [0.0, 1.0, 0.0, 1.0],
            [1.0, 2.0, 3.0, 4.0],
            // It fills the box.
            [30.0, 0.0, 30.0, 0.0],
        ] {
            let (bars, ring) = (
                bars(rect, widths),
                ring(rect, CornerRadii::default(), widths),
            );
            assert_eq!(area(&bars), area(&ring), "{widths:?}");
        }
        // Core Animation gets the bar alone, not the box around it.
        let line = CGPath::path_bounding_box(Some(&bars(rect, [0.0, 0.0, 4.0, 0.0])));
        let expected = CGRect::new(CGPoint::new(3.0, 41.0), CGSize::new(100.0, 4.0));
        assert_eq!(line, expected);
    }

    fn kinds(path: &CGPath) -> Vec<CGPathElementType> {
        elements(path).iter().map(|e| e.kind).collect()
    }

    #[test]
    fn a_side_runs_between_the_middles_of_its_corners() {
        let (w, h, r) = (100.0, 60.0, 12.0);
        let rect = CGRect::new(CGPoint::ZERO, CGSize::new(w, h));
        let round = CornerRadii::all(px(r as f32));
        let continuous = CornerRadii {
            continuous: true,
            ..round
        };
        let square = kinds(&rounded_side(rect, CornerRadii::default(), 0));
        for (radii, r) in [(CornerRadii::default(), 0.0), (round, r), (continuous, r)] {
            // How far from both edges the middle of a corner is.
            let d = r - r * std::f64::consts::FRAC_1_SQRT_2;
            for (side, (x, y, w, h)) in [
                (d, 0.0, w - 2.0 * d, d),
                (w - d, d, d, h - 2.0 * d),
                (d, h - d, w - 2.0 * d, d),
                (0.0, d, d, h - 2.0 * d),
            ]
            .into_iter()
            .enumerate()
            {
                let path = rounded_side(rect, radii, side);
                let b = CGPath::path_bounding_box(Some(&path));
                let b = [b.origin.x, b.origin.y, b.size.width, b.size.height];
                assert!(
                    b.iter()
                        .zip([x, y, w, h])
                        .all(|(a, b)| (a - b).abs() < 0.01),
                    "side {side}, {radii:?}: {b:?}"
                );
                assert_eq!(kinds(&path), square, "side {side}, {radii:?}");
            }
        }
    }

    /// A box drawn straight into a context has the outline of its path.
    #[test]
    fn an_outline_added_to_a_context_is_that_of_the_path() {
        let cx = bitmap_context(8, 8).expect("a context");
        let c = Some(&*cx);
        let rect = CGRect::new(CGPoint::new(1.25, -2.5), CGSize::new(100.0, 60.0));
        let uneven = CornerRadii {
            top_left: px(3.0),
            bottom_right: px(24.0),
            ..CornerRadii::default()
        };
        let points = |path: &CGPath| -> Vec<_> {
            let elements = elements(path);
            elements.iter().map(|e| (e.kind, e.points)).collect()
        };
        let even = [0.0, 0.25, 12.0, 30.0, 400.0].map(|r| CornerRadii::all(px(r)));
        for radii in even.into_iter().chain([uneven]) {
            for continuous in [false, true] {
                let radii = CornerRadii {
                    continuous,
                    ..radii
                };
                CGContext::begin_path(c);
                add_rounded_to(&cx, rect, radii);
                let added = CGContext::path(c).expect("a path");
                assert_eq!(points(&added), points(&rounded(rect, radii)), "{radii:?}");
            }
        }
    }
}
