//! Paths that Core Animation can move one to the other.
//!
//! It moves them segment by segment, so both need the same ones: between two
//! paths without it shows the shape of neither. The outline of a box leaves
//! out what has no length (`nsh_core::shape::rounded_rect`): the curve of a
//! corner without a radius, the transitions of a continuous corner without
//! room for them, the inner edge of a border that fills its box. The line
//! that closes an outline is a segment too, but only where it has a length. A
//! box that collapses or shrinks to a pill loses them on the way, so an
//! animation gets every outline with all that one can have.

use std::{array, ffi::c_void, ptr::NonNull};

use objc2_core_foundation::{CFRetained, CGPoint, Type};
use objc2_core_graphics::{CGMutablePath, CGPath, CGPathElement, CGPathElementType};

/// `from` and `to`, outlines of boxes, with the same segments for an
/// animation between them: what one of them leaves out is there without
/// length. `None` if either has other shapes.
pub fn matched(from: &CGPath, to: &CGPath) -> Option<(CFRetained<CGPath>, CFRetained<CGPath>)> {
    let (mut a, mut b) = (outlines(from)?, outlines(to)?);
    complete(&mut a, &b);
    complete(&mut b, &a);
    Some((path(&a), path(&b)))
}

/// The outline of a box: its corners, with a line from each to the next.
type Outline = [Corner; 4];

/// The corner of an outline: where it begins, then three curves, each its
/// control points and its end. They have no length where a corner has fewer.
type Corner = [CGPoint; 10];

struct Element {
    kind: CGPathElementType,
    /// The control points and the end of a curve, else the end three times.
    points: [CGPoint; 3],
}

fn elements(path: &CGPath) -> Vec<Element> {
    unsafe extern "C-unwind" fn visit(info: *mut c_void, element: NonNull<CGPathElement>) {
        // SAFETY: `info` is the vector passed below, alive through the call.
        let elements = unsafe { &mut *info.cast::<Vec<Element>>() };
        // SAFETY: Core Graphics passes a valid element.
        let element = unsafe { element.as_ref() };
        // SAFETY: an element has as many points as its type says.
        let point = |i| unsafe { *element.points.as_ptr().add(i) };
        let points = match element.r#type {
            CGPathElementType::MoveToPoint | CGPathElementType::AddLineToPoint => [point(0); 3],
            CGPathElementType::AddQuadCurveToPoint => [point(0), point(1), point(1)],
            CGPathElementType::AddCurveToPoint => [point(0), point(1), point(2)],
            _ => [CGPoint::ZERO; 3],
        };
        elements.push(Element {
            kind: element.r#type,
            points,
        });
    }
    let mut elements = Vec::new();
    // SAFETY: `visit` uses the vector only during the call.
    unsafe { CGPath::apply(Some(path), (&raw mut elements).cast(), Some(visit)) };
    elements
}

fn outlines(path: &CGPath) -> Option<Vec<Outline>> {
    let elements = elements(path);
    let outlines = elements.split_inclusive(|e| e.kind == CGPathElementType::CloseSubpath);
    outlines.map(outline).collect()
}

fn outline(elements: &[Element]) -> Option<Outline> {
    let (close, elements) = elements.split_last()?;
    if close.kind != CGPathElementType::CloseSubpath {
        return None;
    }
    let corners: Option<Vec<Corner>> = match elements.split_at_checked(16) {
        // Made by [`path`]: four elements a corner, then the line back to the
        // start. Their kinds say nothing, as Core Animation shows an outline
        // on its way with curves for lines, and lines for curves without
        // length. But a polygon does not come back to its start.
        Some((corners, [last])) if last.points[2] == corners[0].points[2] => {
            corners.chunks(4).map(corner).collect()
        }
        _ => elements
            .chunk_by(|_, next| next.kind == CGPathElementType::AddCurveToPoint)
            .map(corner)
            .collect(),
    };
    corners?.try_into().ok()
}

/// The corner of what leads to it and its curves.
fn corner(elements: &[Element]) -> Option<Corner> {
    let (start, curves) = elements.split_first()?;
    let start = start.points[2];
    let curves = match curves {
        [] => [[start; 3]; 3],
        [arc] => [[start; 3], arc.points, [arc.points[2]; 3]],
        [first, arc, last] => [first.points, arc.points, last.points],
        _ => return None,
    };
    let mut corner = [start; 10];
    corner[1..].copy_from_slice(curves.as_flattened());
    Some(corner)
}

/// Adds the outlines only `other` has (a border's inner edge), as far from
/// the one before as there.
fn complete(outlines: &mut Vec<Outline>, other: &[Outline]) {
    let Some(mut last) = outlines.last().copied() else {
        return;
    };
    for i in outlines.len()..other.len() {
        let (before, missing) = (&other[i - 1], &other[i]);
        let mut added: Outline = array::from_fn(|c| {
            array::from_fn(|p| {
                let (at, from, to) = (last[c][p], before[c][p], missing[c][p]);
                CGPoint::new(at.x + to.x - from.x, at.y + to.y - from.y)
            })
        });
        fold(&mut added, |c| distance(&before[c], &missing[c]));
        outlines.push(added);
        last = added;
    }
}

/// Leaves the inner `edge` of a border no area where the border fills the
/// box: corners across from each other lie on each other. Of two, the one
/// closer to the box's own (`offset`) stays where it is, to move with that.
fn fold(edge: &mut Outline, offset: impl Fn(usize) -> f64) {
    let back = |mut corner: Corner| {
        corner.reverse();
        corner
    };
    let across = |a: usize, b: usize| distance(&edge[a], &back(edge[b]));
    let pairs = if across(0, 1) < across(0, 3) {
        [(0, 1), (3, 2)]
    } else {
        [(0, 3), (1, 2)]
    };
    for (a, b) in pairs {
        let (stays, moves) = if offset(a) <= offset(b) {
            (a, b)
        } else {
            (b, a)
        };
        edge[moves] = back(edge[stays]);
    }
}

/// How far the points of two corners are from each other.
fn distance(a: &Corner, b: &Corner) -> f64 {
    let points = a.iter().zip(b);
    points
        .map(|(a, b)| (a.x - b.x).abs() + (a.y - b.y).abs())
        .sum()
}

fn path(outlines: &[Outline]) -> CFRetained<CGPath> {
    let path = CGMutablePath::new();
    let (p, m) = (Some(&*path), std::ptr::null());
    for outline in outlines {
        let start = outline[0][0];
        // SAFETY: a valid mutable path and a null transform.
        unsafe { CGMutablePath::move_to_point(p, m, start.x, start.y) };
        for (i, corner) in outline.iter().enumerate() {
            let next = outline[(i + 1) % 4][0];
            // SAFETY: as above.
            unsafe {
                for [a, b, end] in corner[1..].as_chunks::<3>().0 {
                    CGMutablePath::add_curve_to_point(p, m, a.x, a.y, b.x, b.y, end.x, end.y);
                }
                CGMutablePath::add_line_to_point(p, m, next.x, next.y);
            }
        }
        CGMutablePath::close_subpath(p);
    }
    CGPath::retain(&path)
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use nsh_core::{
        Corners, Points,
        geometry::{bounds, point, px, size},
        shape::{Segment, rounded_rect},
    };
    use objc2_core_foundation::CGSize;

    use super::*;

    /// The outlines of boxes at `at`, `w` by `h` with corners of `r`.
    fn boxes(boxes: &[((f32, f32), f32, f32, f32)], continuous: bool) -> CFRetained<CGPath> {
        let path = CGMutablePath::new();
        let (p, m) = (Some(&*path), std::ptr::null());
        let cg = |p: nsh_core::Point<Points>| (f64::from(p.x.0), f64::from(p.y.0));
        for &((x, y), w, h, r) in boxes {
            let rect = bounds(point(px(x), px(y)), size(px(w), px(h)));
            let corners = Corners::all(size(px(r), px(r)));
            rounded_rect(rect, corners, continuous, false, &mut |s| {
                // SAFETY: a valid mutable path and a null transform.
                unsafe {
                    match s {
                        Segment::Move(to) => {
                            let (x, y) = cg(to);
                            CGMutablePath::move_to_point(p, m, x, y);
                        }
                        Segment::Line(to) => {
                            let (x, y) = cg(to);
                            CGMutablePath::add_line_to_point(p, m, x, y);
                        }
                        Segment::Cubic([a, b, to]) => {
                            let ((ax, ay), (bx, by), (x, y)) = (cg(a), cg(b), cg(to));
                            CGMutablePath::add_curve_to_point(p, m, ax, ay, bx, by, x, y);
                        }
                        Segment::Close => CGMutablePath::close_subpath(p),
                    }
                }
            });
        }
        CGPath::retain(&path)
    }

    /// What Core Animation shows halfway from one path to the other: lines are
    /// curves there, and curves without length lines.
    fn halfway(from: &CGPath, to: &CGPath) -> CFRetained<CGPath> {
        let (from, to) = matched(from, to).expect("outlines of boxes");
        let (from, to) = (elements(&from), elements(&to));
        assert_eq!(from.len(), to.len());
        let path = CGMutablePath::new();
        let (p, m) = (Some(&*path), std::ptr::null());
        let (mut start, mut at) = (CGPoint::ZERO, CGPoint::ZERO);
        for (a, b) in from.iter().zip(&to) {
            assert_eq!(a.kind, b.kind);
            let [c, d, end] = array::from_fn(|i| {
                let (a, b) = (a.points[i], b.points[i]);
                CGPoint::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0)
            });
            // SAFETY: a valid mutable path and a null transform.
            unsafe {
                match a.kind {
                    CGPathElementType::MoveToPoint => {
                        CGMutablePath::move_to_point(p, m, end.x, end.y);
                        start = end;
                    }
                    CGPathElementType::CloseSubpath => {
                        assert_eq!(
                            at, start,
                            "the line that closes it is not a segment of its own"
                        );
                        CGMutablePath::close_subpath(p);
                    }
                    _ if at == end => CGMutablePath::add_line_to_point(p, m, end.x, end.y),
                    _ => CGMutablePath::add_curve_to_point(p, m, c.x, c.y, d.x, d.y, end.x, end.y),
                }
            }
            at = end;
        }
        CGPath::retain(&path)
    }

    /// Whether both are the outlines of the same boxes.
    fn assert_near(a: &CGPath, b: &CGPath) {
        let (a, b) = (outlines(a).expect("boxes"), outlines(b).expect("boxes"));
        assert_eq!(a.len(), b.len());
        for (a, b) in a.iter().zip(&b).flat_map(|(a, b)| a.iter().zip(b)) {
            assert!(distance(a, b) < 1e-3, "{a:?} {b:?}");
        }
    }

    #[test]
    fn a_box_that_collapses_keeps_its_corners_on_the_way() {
        let open = boxes(&[((0.0, 0.0), 80.0, 100.0, 12.0)], false);
        let shut = boxes(&[((0.0, 0.0), 80.0, 0.0, 0.0)], false);
        let between = boxes(&[((0.0, 0.0), 80.0, 50.0, 6.0)], false);
        assert_near(&halfway(&open, &shut), &between);
        assert_near(&halfway(&shut, &open), &between);
    }

    #[test]
    fn a_continuous_corner_gets_circular_as_it_loses_its_room() {
        let card = boxes(&[((0.0, 0.0), 80.0, 100.0, 12.0)], true);
        let pill = boxes(&[((0.0, 0.0), 80.0, 24.0, 12.0)], true);
        assert_ne!(elements(&card).len(), elements(&pill).len());
        let (from, to) = matched(&card, &pill).unwrap();
        assert_near(&card, &from);
        assert_near(&pill, &to);
        let between = halfway(&card, &pill);
        assert_eq!(CGPath::bounding_box(Some(&between)).size.height, 62.0);
    }

    /// The ring of a border 4 wide at the bottom, in a box that shrinks to
    /// the border alone.
    #[test]
    fn a_border_that_fills_its_box_keeps_its_inner_edge() {
        let ring = |h: f32| {
            let edges = [((0.0, 0.0), 80.0, h, 0.0), ((0.0, 0.0), 80.0, h - 4.0, 0.0)];
            boxes(&edges, false)
        };
        let shut = boxes(&[((0.0, 0.0), 80.0, 4.0, 0.0)], false);
        assert_near(&halfway(&ring(100.0), &shut), &ring(52.0));
        assert_near(&halfway(&shut, &ring(100.0)), &ring(52.0));
    }

    /// In a box as narrow as its corners are round, no line closes the outer
    /// edge of its border: the inner one, which comes after it, was drawn from
    /// the wrong corner on.
    #[test]
    fn a_border_keeps_its_inner_edge_in_a_box_as_narrow_as_its_corners() {
        let ring = |w: f32| {
            let edges = [((0.0, 0.0), w, 100.0, 12.0), ((0.0, 0.0), w, 96.0, 12.0)];
            boxes(&edges, false)
        };
        assert_near(&halfway(&ring(200.0), &ring(24.0)), &ring(112.0));
        assert_near(&halfway(&ring(24.0), &ring(200.0)), &ring(112.0));
    }

    #[test]
    fn a_box_sent_back_midway_starts_from_what_is_on_screen() {
        for continuous in [false, true] {
            let size = |w, h, r| boxes(&[((0.0, 0.0), w, h, r)], continuous);
            let (open, shut) = (size(80.0, 100.0, 12.0), size(80.0, 0.0, 0.0));
            let shown = halfway(&open, &shut);
            let (from, to) = matched(&shown, &open).unwrap();
            assert_near(&from, &shown);
            assert_near(&to, &open);
            // And once more, from there to another size.
            let again = halfway(&shown, &size(40.0, 50.0, 6.0));
            assert_eq!(
                CGPath::bounding_box(Some(&again)).size,
                CGSize::new(60.0, 50.0)
            );
        }
    }

    /// A border can be wider than its box's corners are round. The inner edge
    /// an animation gets where the border fills the box covers nothing there.
    #[test]
    fn an_added_inner_edge_has_no_area() {
        for (inner, shut) in [
            // A border 20 wide at the bottom, at the top and on the right.
            (((0.0, 0.0), 200.0, 140.0), (200.0, 20.0)),
            (((0.0, 20.0), 200.0, 140.0), (200.0, 20.0)),
            (((0.0, 0.0), 180.0, 160.0), (20.0, 160.0)),
        ] {
            for continuous in [false, true] {
                let (at, w, h) = inner;
                let open = [((0.0, 0.0), 200.0, 160.0, 12.0), (at, w, h, 12.0)];
                let open = boxes(&open, continuous);
                let shut = boxes(&[((0.0, 0.0), shut.0, shut.1, 12.0)], continuous);
                let (_, to) = matched(&open, &shut).unwrap();
                let points = outlines(&to).unwrap()[1].concat();
                let next = points.iter().cycle().skip(1);
                let area: f64 = points
                    .iter()
                    .zip(next)
                    .map(|(a, b)| (a.x * b.y - b.x * a.y) / 2.0)
                    .sum();
                assert!(area.abs() < 1e-6, "{inner:?}, {continuous}: {area}");
            }
        }
    }

    /// The outline of a polygon with `points` corners, as a `clipPath` has it.
    fn polygon(points: u32) -> CFRetained<CGPath> {
        let path = CGMutablePath::new();
        let (p, m) = (Some(&*path), std::ptr::null());
        for i in 0..points {
            let (y, x) = (f64::from(i) * TAU / f64::from(points)).sin_cos();
            // SAFETY: a valid mutable path and a null transform.
            unsafe {
                if i == 0 {
                    CGMutablePath::move_to_point(p, m, x, y);
                } else {
                    CGMutablePath::add_line_to_point(p, m, x, y);
                }
            }
        }
        CGMutablePath::close_subpath(p);
        CGPath::retain(&path)
    }

    /// Also not one with as many points as an outline has elements in an
    /// animation.
    #[test]
    fn other_shapes_do_not_match() {
        let square = boxes(&[((0.0, 0.0), 80.0, 40.0, 0.0)], false);
        for points in [3, 17] {
            let polygon = polygon(points);
            assert!(matched(&polygon, &polygon).is_none(), "{points} points");
            assert!(matched(&polygon, &square).is_none(), "{points} points");
            assert!(matched(&square, &polygon).is_none(), "{points} points");
        }
    }
}
