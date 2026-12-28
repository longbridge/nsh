//! Paths that Core Animation can move one to the other.
//!
//! It moves them point by point, so both need the same segments: between two
//! paths without it shows the shape of neither. The outline of a box leaves
//! out what has no length (`nsh_core::shape::rounded_rect`): the curve of a
//! corner without a radius, the transitions of a continuous corner without
//! room for them, the inner edge of a border that fills its box. A box that
//! collapses or shrinks to a pill loses them on the way.

use std::{array, ffi::c_void, ptr::NonNull};

use objc2_core_foundation::{CFRetained, CGPoint, Type};
use objc2_core_graphics::{CGMutablePath, CGPath, CGPathElement, CGPathElementType};

/// `from` and `to` with the same segments, for an animation between them:
/// what one of them leaves out is there without length. `None` if they
/// differ in more than that.
pub fn matched(from: &CGPath, to: &CGPath) -> Option<(CFRetained<CGPath>, CFRetained<CGPath>)> {
    let (a, b) = (elements(from), elements(to));
    if a.iter().map(|e| e.kind).eq(b.iter().map(|e| e.kind)) {
        return Some((from.retain(), to.retain()));
    }
    let (mut a, mut b) = (outlines(&a)?, outlines(&b)?);
    complete(&mut a, &b);
    complete(&mut b, &a);
    let same = a.iter().map(Vec::len).eq(b.iter().map(Vec::len));
    same.then(|| (path(&a), path(&b)))
}

#[derive(Clone, Copy)]
struct Element {
    kind: CGPathElementType,
    /// The control points and the end of a curve, else the end alone.
    points: [CGPoint; 3],
}

/// The corner of an outline: where it begins, then three curves, each its
/// control points and its end. They have no length where a corner has fewer.
type Corner = [CGPoint; 10];

fn elements(path: &CGPath) -> Vec<Element> {
    unsafe extern "C-unwind" fn visit(info: *mut c_void, element: NonNull<CGPathElement>) {
        // SAFETY: `info` is the vector passed below, alive through the call.
        let elements = unsafe { &mut *info.cast::<Vec<Element>>() };
        // SAFETY: Core Graphics passes a valid element.
        let element = unsafe { element.as_ref() };
        let count = match element.r#type {
            CGPathElementType::MoveToPoint | CGPathElementType::AddLineToPoint => 1,
            CGPathElementType::AddQuadCurveToPoint => 2,
            CGPathElementType::AddCurveToPoint => 3,
            _ => 0,
        };
        let mut points = [CGPoint::ZERO; 3];
        for (i, point) in points[..count].iter_mut().enumerate() {
            // SAFETY: an element has as many points as its type says.
            *point = unsafe { *element.points.as_ptr().add(i) };
        }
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

/// The closed outlines of a path as their corners. `None` for a path with
/// other shapes.
fn outlines(elements: &[Element]) -> Option<Vec<Vec<Corner>>> {
    let mut outlines: Vec<Vec<Corner>> = Vec::new();
    let mut closed = 0;
    let mut rest = elements;
    while let Some((element, after)) = rest.split_first() {
        let is_curve = |e: &&Element| e.kind == CGPathElementType::AddCurveToPoint;
        let (curves, others) = after.split_at(after.iter().take_while(is_curve).count());
        match element.kind {
            CGPathElementType::MoveToPoint => {
                outlines.push(vec![corner(element.points[0], curves)?]);
            }
            CGPathElementType::AddLineToPoint => {
                outlines
                    .last_mut()?
                    .push(corner(element.points[0], curves)?);
            }
            CGPathElementType::CloseSubpath if curves.is_empty() => closed += 1,
            _ => return None,
        }
        rest = others;
    }
    (closed == outlines.len()).then_some(outlines)
}

fn corner(start: CGPoint, curves: &[Element]) -> Option<Corner> {
    let [first, arc, last] = match curves {
        [] => [[start; 3]; 3],
        [arc] => [[start; 3], arc.points, [arc.points[2]; 3]],
        [first, arc, last] => [first.points, arc.points, last.points],
        _ => return None,
    };
    let mut points = [start; 10];
    points[1..4].copy_from_slice(&first);
    points[4..7].copy_from_slice(&arc);
    points[7..].copy_from_slice(&last);
    Some(points)
}

/// Adds the outlines only `other` has (a border's inner edge), as far from
/// the one before as there.
fn complete(outlines: &mut Vec<Vec<Corner>>, other: &[Vec<Corner>]) {
    while let (Some(last), Some([before, missing])) = (
        outlines.last(),
        other.get(outlines.len() - 1..=outlines.len()),
    ) {
        let corners = last.iter().zip(before).zip(missing);
        let added = corners.map(|((at, from), to)| {
            array::from_fn(|i| {
                CGPoint::new(at[i].x + to[i].x - from[i].x, at[i].y + to[i].y - from[i].y)
            })
        });
        let added = added.collect();
        outlines.push(added);
    }
}

fn path(outlines: &[Vec<Corner>]) -> CFRetained<CGPath> {
    let path = CGMutablePath::new();
    let (p, m) = (Some(&*path), std::ptr::null());
    for outline in outlines {
        for (i, [start, curves @ ..]) in outline.iter().enumerate() {
            // SAFETY: a valid mutable path and a null transform.
            unsafe {
                if i == 0 {
                    CGMutablePath::move_to_point(p, m, start.x, start.y);
                } else {
                    CGMutablePath::add_line_to_point(p, m, start.x, start.y);
                }
                for [a, b, end] in curves.as_chunks::<3>().0 {
                    CGMutablePath::add_curve_to_point(p, m, a.x, a.y, b.x, b.y, end.x, end.y);
                }
            }
        }
        CGMutablePath::close_subpath(p);
    }
    CGPath::retain(&path)
}

#[cfg(test)]
mod tests {
    use nsh_core::{
        Corners, Points,
        geometry::{bounds, point, px, size},
        shape::{Segment, rounded_rect},
    };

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

    /// What Core Animation shows halfway from one path to the other.
    fn halfway(from: &CGPath, to: &CGPath) -> Vec<CGPoint> {
        let (from, to) = matched(from, to).expect("the same segments");
        let (from, to) = (elements(&from), elements(&to));
        assert_eq!(from.len(), to.len());
        let pairs = from.iter().zip(&to);
        pairs
            .flat_map(|(a, b)| {
                assert_eq!(a.kind, b.kind);
                a.points.into_iter().zip(b.points)
            })
            .map(|(a, b)| CGPoint::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0))
            .collect()
    }

    /// The points of `path` with every curve a corner can have.
    fn whole(path: &CGPath) -> Vec<CGPoint> {
        let outlines = outlines(&elements(path)).unwrap();
        let path = super::path(&outlines);
        elements(&path).iter().flat_map(|e| e.points).collect()
    }

    fn assert_near(a: &[CGPoint], b: &[CGPoint]) {
        assert_eq!(a.len(), b.len());
        for (a, b) in a.iter().zip(b) {
            assert!(
                (a.x - b.x).abs() < 1e-4 && (a.y - b.y).abs() < 1e-4,
                "{a:?} {b:?}"
            );
        }
    }

    #[test]
    fn a_box_that_collapses_keeps_its_corners_on_the_way() {
        let open = boxes(&[((0.0, 0.0), 80.0, 100.0, 12.0)], false);
        let shut = boxes(&[((0.0, 0.0), 80.0, 0.0, 0.0)], false);
        let between = boxes(&[((0.0, 0.0), 80.0, 50.0, 6.0)], false);
        assert_near(&halfway(&open, &shut), &whole(&between));
        assert_near(&halfway(&shut, &open), &whole(&between));
    }

    #[test]
    fn a_continuous_corner_gets_circular_as_it_loses_its_room() {
        let card = boxes(&[((0.0, 0.0), 80.0, 100.0, 12.0)], true);
        let pill = boxes(&[((0.0, 0.0), 80.0, 24.0, 12.0)], true);
        assert_ne!(elements(&card).len(), elements(&pill).len());
        let (from, to) = matched(&card, &pill).unwrap();
        assert_near(&whole(&card), &whole(&from));
        assert_near(&whole(&pill), &whole(&to));
        // Both halves of a side's length are where the box's are.
        let ys = halfway(&card, &pill).into_iter().map(|p| p.y);
        assert_eq!(ys.fold(0.0, f64::max), 62.0);
    }

    /// The ring of a border 4 wide at the bottom, in a box that shrinks to
    /// the border alone.
    #[test]
    fn a_border_that_fills_its_box_keeps_its_inner_edge() {
        let open = boxes(
            &[
                ((0.0, 0.0), 80.0, 100.0, 0.0),
                ((0.0, 0.0), 80.0, 96.0, 0.0),
            ],
            false,
        );
        let shut = boxes(&[((0.0, 0.0), 80.0, 4.0, 0.0)], false);
        let between = boxes(
            &[((0.0, 0.0), 80.0, 52.0, 0.0), ((0.0, 0.0), 80.0, 48.0, 0.0)],
            false,
        );
        assert_near(&halfway(&open, &shut), &whole(&between));
        assert_near(&halfway(&shut, &open), &whole(&between));
    }

    #[test]
    fn paths_of_different_shapes_do_not_match() {
        let triangle = CGMutablePath::new();
        let p = Some(&*triangle);
        // SAFETY: a valid mutable path and a null transform.
        unsafe {
            CGMutablePath::move_to_point(p, std::ptr::null(), 0.0, 0.0);
            CGMutablePath::add_line_to_point(p, std::ptr::null(), 80.0, 0.0);
            CGMutablePath::add_line_to_point(p, std::ptr::null(), 40.0, 40.0);
        }
        CGMutablePath::close_subpath(p);
        let square = boxes(&[((0.0, 0.0), 80.0, 40.0, 0.0)], false);
        assert!(matched(&triangle, &square).is_none());
        // Its own shape, whatever it is, has the same segments.
        assert!(matched(&triangle, &triangle).is_some());
    }
}
