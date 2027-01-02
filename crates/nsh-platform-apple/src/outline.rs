//! Boxes with rounded corners as Core Graphics paths: the shapes the macOS
//! and iOS decorations fill, stroke and mask with.
//! Explicit shapes follow the radii's top-left, top-right, bottom-right,
//! bottom-left order; all-round shapes keep the circular/continuous path.

use nsh_core::{
    CornerRadii, CornerShape, Corners, Point, Points,
    geometry::{bounds, point, size},
    shape::{Segment, shaped_rect},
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
    shaped(rect, radii, Corners::all(CornerShape::ROUND))
}

/// A rectangle with an explicit shape per corner; round corners retain their curve.
pub fn shaped(
    rect: CGRect,
    radii: CornerRadii,
    shape: Corners<CornerShape>,
) -> CFRetained<CGMutablePath> {
    let path = CGMutablePath::new();
    add_shaped(&path, rect, radii, shape, false);
    path
}

/// Adds a rectangle with the corners `radii` to `path`, counterclockwise
/// with `reverse` (a hole under the non-zero rule).
pub fn add_rounded(path: &CGMutablePath, rect: CGRect, radii: CornerRadii, reverse: bool) {
    add_shaped(path, rect, radii, Corners::all(CornerShape::ROUND), reverse);
}

/// Adds a shaped rectangle, counterclockwise with `reverse` for a hole.
pub fn add_shaped(
    path: &CGMutablePath,
    rect: CGRect,
    radii: CornerRadii,
    shape: Corners<CornerShape>,
    reverse: bool,
) {
    let corners = radii.to_array().map(|r| (r.0 as CGFloat, r.0 as CGFloat));
    add_outline(path, rect, corners, radii.continuous, shape, reverse);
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
    shaped_ring(rect, radii, Corners::all(CornerShape::ROUND), widths)
}

/// Like [`ring`], with explicit shapes per corner on both edges.
pub fn shaped_ring(
    rect: CGRect,
    radii: CornerRadii,
    shape: Corners<CornerShape>,
    widths: [CGFloat; 4],
) -> CFRetained<CGMutablePath> {
    let path = shaped(rect, radii, shape);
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
    add_outline(&path, inner, corners, radii.continuous, shape, true);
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

/// Adds `nsh_core::shape::shaped_rect` to `path`: `rect` with elliptical
/// `corners` (horizontal and vertical radii, clockwise from the top left).
fn add_outline(
    path: &CGMutablePath,
    rect: CGRect,
    corners: [(CGFloat, CGFloat); 4],
    continuous: bool,
    shape: Corners<CornerShape>,
    reverse: bool,
) {
    shaped_segments(rect, corners, continuous, shape, reverse, &mut |s| {
        add(path, s)
    });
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

/// Like [`rounded_side`], for a custom shape. Round corners keep the existing
/// circular/continuous splitting, including its zero-length animation curves.
pub fn shaped_side(
    rect: CGRect,
    radii: CornerRadii,
    shape: Corners<CornerShape>,
    side: usize,
) -> CFRetained<CGMutablePath> {
    if shape.is_round() {
        return rounded_side(rect, radii, side);
    }
    let radii = radii.fit(size(
        Points(rect.size.width as f32),
        Points(rect.size.height as f32),
    ));
    let circles = radii.to_array().map(|r| (r.0 as CGFloat, r.0 as CGFloat));
    let mut all = Vec::new();
    shaped_segments(rect, circles, radii.continuous, shape, false, &mut |s| {
        all.push(s)
    });
    let mut remaining = all.as_slice();
    let mut corners: [Vec<Point<Points>>; 4] = std::array::from_fn(|_| Vec::new());
    // Core emits corners clockwise starting at the top right. Each starts
    // with Move/Line; custom bevel and notch corners have straight segments.
    for (i, corner) in corners.iter_mut().enumerate() {
        let (first, rest) = remaining.split_first().expect("corner start");
        let start = match *first {
            Segment::Move(p) | Segment::Line(p) => p,
            _ => unreachable!("corner starts with a point"),
        };
        corner.push(start);
        remaining = rest;
        let radius = radii.to_array()[(i + 1) % 4];
        let corner_shape = shape.to_array()[(i + 1) % 4];
        let lines = if radius <= Points::ZERO || corner_shape.exponent() >= 24.0 {
            0
        } else if corner_shape.exponent() <= -24.0 {
            2
        } else if corner_shape == CornerShape::BEVEL {
            1
        } else {
            0
        };
        for _ in 0..lines {
            let Segment::Line(to) = remaining[0] else {
                unreachable!("straight corner")
            };
            let from = *corner.last().unwrap();
            // A line as a cubic so the same half/reversal logic handles it.
            corner.extend([from, to, to]);
            remaining = &remaining[1..];
        }
        while let Some(Segment::Cubic(curve)) = remaining.first() {
            corner.extend(curve);
            remaining = &remaining[1..];
        }
    }
    let into = custom_half(&corners[side]);
    let mut before = corners[(side + 3) % 4].clone();
    before.reverse();
    let mut out_of = custom_half(&before);
    out_of.reverse();
    let path = CGMutablePath::new();
    add(&path, Segment::Move(out_of[0]));
    for curve in out_of[1..].as_chunks::<3>().0 {
        add(&path, Segment::Cubic(*curve));
    }
    add(&path, Segment::Line(into[0]));
    for curve in into[1..].as_chunks::<3>().0 {
        add(&path, Segment::Cubic(*curve));
    }
    path
}

/// The first half of a symmetric custom corner's cubics, splitting its
/// middle cubic with de Casteljau when there is an odd number of them.
fn custom_half(points: &[Point<Points>]) -> Vec<Point<Points>> {
    let count = (points.len() - 1) / 3;
    let end = 1 + (count / 2) * 3;
    let mut half = points[..end].to_vec();
    if count % 2 != 0 {
        let [c, d, e, f] = points[end - 1..end + 3] else {
            unreachable!()
        };
        let mid = |p: Point<Points>, q: Point<Points>| point((p.x + q.x) / 2.0, (p.y + q.y) / 2.0);
        let (cd, de, ef) = (mid(c, d), mid(d, e), mid(e, f));
        let (cde, def) = (mid(cd, de), mid(de, ef));
        half.extend([cd, cde, mid(cde, def)]);
    }
    half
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
    shaped_segments(rect, corners, continuous, Corners::default(), reverse, out);
}

/// The segments of `nsh_core::shape::shaped_rect` for arbitrary corner profiles.
fn shaped_segments(
    rect: CGRect,
    corners: [(CGFloat, CGFloat); 4],
    continuous: bool,
    shape: Corners<CornerShape>,
    reverse: bool,
    out: &mut impl FnMut(Segment),
) {
    // Insets and shadow spread may leave custom inner corners overlapping.
    // Do not change the established circular/continuous outline's fitting.
    let corners = if shape.is_round() {
        corners
    } else {
        let [tl, tr, br, bl] = corners;
        let mut factor: CGFloat = 1.0;
        for (extent, sum) in [
            (rect.size.width, tl.0 + tr.0),
            (rect.size.width, bl.0 + br.0),
            (rect.size.height, tl.1 + bl.1),
            (rect.size.height, tr.1 + br.1),
        ] {
            if sum > 0.0 {
                factor = factor.min(extent.max(0.0) / sum);
            }
        }
        corners.map(|(h, v)| (h * factor, v * factor))
    };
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
    shaped_rect(rect, corners, continuous, shape, reverse, out);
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

    #[test]
    fn explicit_round_paths_keep_the_shared_outline() {
        let rect = CGRect::new(CGPoint::new(3.0, 5.0), CGSize::new(100.0, 60.0));
        for continuous in [false, true] {
            let radii = CornerRadii {
                continuous,
                ..CornerRadii::all(px(12.0))
            };
            let same = |a: &CGPath, b: &CGPath| {
                let (a, b) = (elements(a), elements(b));
                assert_eq!(a.len(), b.len());
                for (a, b) in a.iter().zip(&b) {
                    assert_eq!(a.kind, b.kind);
                    assert_eq!(a.points, b.points);
                }
            };
            same(
                &rounded(rect, radii),
                &shaped(rect, radii, Corners::all(CornerShape::ROUND)),
            );
            same(
                &ring(rect, radii, [2.0, 3.0, 4.0, 5.0]),
                &shaped_ring(
                    rect,
                    radii,
                    Corners::all(CornerShape::ROUND),
                    [2.0, 3.0, 4.0, 5.0],
                ),
            );
            for side in 0..4 {
                same(
                    &rounded_side(rect, radii, side),
                    &shaped_side(rect, radii, Corners::all(CornerShape::ROUND), side),
                );
            }
        }
    }

    #[test]
    fn custom_rings_keep_the_inner_edge_reversed() {
        let rect = CGRect::new(CGPoint::ZERO, CGSize::new(100.0, 60.0));
        let radii = CornerRadii::all(px(20.0));
        for shape in [
            Corners::all(CornerShape::SQUIRCLE),
            Corners::all(CornerShape::BEVEL),
            Corners::all(CornerShape::SCOOP),
            Corners::all(CornerShape::NOTCH),
            Corners::all(CornerShape::SQUARE),
            Corners {
                top_left: CornerShape::SCOOP,
                top_right: CornerShape::BEVEL,
                bottom_right: CornerShape::SQUIRCLE,
                bottom_left: CornerShape::NOTCH,
            },
        ] {
            let ring = shaped_ring(rect, radii, shape, [2.0, 3.0, 4.0, 5.0]);
            // The center is a hole under the non-zero rule, not only even-odd.
            // SAFETY: a live path and a null transform.
            unsafe {
                assert!(!CGPath::contains_point(
                    Some(&ring),
                    std::ptr::null(),
                    CGPoint::new(50.0, 30.0),
                    false
                ));
                assert!(CGPath::contains_point(
                    Some(&ring),
                    std::ptr::null(),
                    CGPoint::new(50.0, 1.0),
                    false
                ));
            }
        }
    }

    #[test]
    fn mixed_shapes_keep_corner_order_in_outlines_and_sides() {
        let rect = CGRect::new(CGPoint::ZERO, CGSize::new(100.0, 80.0));
        let contains = |path: &CGPath, at| {
            // SAFETY: a live path, a null transform and the non-zero winding rule.
            unsafe { CGPath::contains_point(Some(path), std::ptr::null(), at, false) }
        };
        for mut shapes in [
            [
                CornerShape::SCOOP,
                CornerShape::BEVEL,
                CornerShape::SQUIRCLE,
                CornerShape::NOTCH,
            ],
            [
                CornerShape::ROUND,
                CornerShape::SQUARE,
                CornerShape::NOTCH,
                CornerShape::BEVEL,
            ],
        ] {
            for _ in 0..4 {
                let shape = Corners {
                    top_left: shapes[0],
                    top_right: shapes[1],
                    bottom_right: shapes[2],
                    bottom_left: shapes[3],
                };
                for radii in [
                    CornerRadii::all(px(20.0)),
                    CornerRadii {
                        top_left: px(0.0),
                        ..CornerRadii::all(px(20.0))
                    },
                ] {
                    let path = shaped(rect, radii, shape);
                    let reversed = CGMutablePath::new();
                    add_shaped(&reversed, rect, radii, shape, true);
                    for (i, &corner) in shapes.iter().enumerate() {
                        let uniform = shaped(rect, radii, Corners::all(corner));
                        // Samples in each corner square are independent of the other corners.
                        for x in [1.3, 5.3, 9.3, 15.3, 19.3] {
                            for y in [1.7, 5.7, 9.7, 15.7, 19.7] {
                                let at = match i {
                                    0 => CGPoint::new(x, y),
                                    1 => CGPoint::new(100.0 - x, y),
                                    2 => CGPoint::new(100.0 - x, 80.0 - y),
                                    _ => CGPoint::new(x, 80.0 - y),
                                };
                                let expected = contains(&uniform, at);
                                assert_eq!(contains(&path, at), expected, "{shape:?}, corner {i}");
                                assert_eq!(
                                    contains(&reversed, at),
                                    expected,
                                    "reversed {shape:?}, corner {i}"
                                );
                            }
                        }
                    }
                    for side in 0..4 {
                        let mixed = elements(&shaped_side(rect, radii, shape, side));
                        let before =
                            elements(&shaped_side(rect, radii, Corners::all(shapes[side]), side));
                        let after = elements(&shaped_side(
                            rect,
                            radii,
                            Corners::all(shapes[(side + 1) % 4]),
                            side,
                        ));
                        assert_eq!(
                            mixed[0].points[2], before[0].points[2],
                            "{shape:?}, side {side} start"
                        );
                        assert_eq!(
                            mixed.last().unwrap().points[2],
                            after.last().unwrap().points[2],
                            "{shape:?}, side {side} end"
                        );
                        assert!(
                            !mixed
                                .iter()
                                .any(|e| e.kind == CGPathElementType::CloseSubpath)
                        );
                    }
                }
                shapes.rotate_left(1);
            }
        }
    }

    #[test]
    fn custom_sides_are_open_and_stay_in_the_box() {
        for shape in [
            Corners::all(CornerShape::SQUIRCLE),
            Corners::all(CornerShape::BEVEL),
            Corners::all(CornerShape::SCOOP),
            Corners::all(CornerShape::NOTCH),
            Corners::all(CornerShape::SQUARE),
        ] {
            for (w, h, radii) in [
                (100.0, 60.0, CornerRadii::all(px(20.0))),
                (
                    100.0,
                    60.0,
                    CornerRadii {
                        top_left: px(20.0),
                        ..CornerRadii::default()
                    },
                ),
                (100.0, 0.0, CornerRadii::all(px(20.0))),
            ] {
                let rect = CGRect::new(CGPoint::ZERO, CGSize::new(w, h));
                for side in 0..4 {
                    let path = shaped_side(rect, radii, shape, side);
                    let elements = elements(&path);
                    assert_eq!(elements[0].kind, CGPathElementType::MoveToPoint);
                    assert!(
                        !elements
                            .iter()
                            .any(|e| e.kind == CGPathElementType::CloseSubpath)
                    );
                    let bounds = CGPath::path_bounding_box(Some(&path));
                    assert!(
                        bounds.origin.x >= -0.001 && bounds.origin.y >= -0.001,
                        "{shape:?}, side {side}"
                    );
                    assert!(
                        bounds.origin.x + bounds.size.width <= w + 0.001
                            && bounds.origin.y + bounds.size.height <= h + 0.001,
                        "{shape:?}, side {side}"
                    );
                }
            }
        }
    }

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
