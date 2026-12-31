//! Paths that Core Animation can move one to the other.
//!
//! It moves them segment by segment, so both need the same ones: between two
//! paths without it shows the shape of neither. The outline of a box leaves
//! out what has no length (`nsh_core::shape::rounded_rect`): the curve of a
//! corner without a radius, the transitions of a continuous corner without
//! room for them, the inner edge of a border that fills its box. The line
//! that closes an outline is a segment too, but only where it has a length. A
//! box that collapses or shrinks to a pill loses them on the way, so its
//! animation gets both outlines with all that one can have.

use std::{array, ffi::c_void, iter, ptr::NonNull};

use objc2_core_foundation::{CFRetained, CGPoint, Type};
use objc2_core_graphics::{CGMutablePath, CGPath, CGPathElement, CGPathElementType};

/// `from` and `to`, outlines of boxes, with the same segments for an
/// animation between them: what one of them leaves out is there without
/// length. `None` if they have the same ones already, as in a resize that
/// keeps the corners, also from the middle of another one, or if either has
/// other shapes.
pub fn matched(from: &CGPath, to: &CGPath) -> Option<(CFRetained<CGPath>, CFRetained<CGPath>)> {
    let (from, to) = (elements(from), elements(to));
    if kinds(&from).eq(kinds(&to)) {
        return None;
    }
    let (mut from, mut to) = (outlines(&from)?, outlines(&to)?);
    complete(&mut from, &to);
    complete(&mut to, &from);
    Some((path(&from), path(&to)))
}

/// The outline of a box: its corners (top right, bottom right, bottom left,
/// top left), with a line from each to the next.
type Outline = [Corner; 4];

/// The corner of an outline: where it begins, then three curves, each its
/// control points and its end. They have no length where a corner has fewer.
type Corner = [CGPoint; 10];

pub(crate) struct Element {
    pub(crate) kind: CGPathElementType,
    /// The control points and the end of a curve, else the end three times.
    pub(crate) points: [CGPoint; 3],
}

/// The elements of `path`, with the line that closes an outline where it has
/// a length.
pub(crate) fn elements(path: &CGPath) -> Vec<Element> {
    #[derive(Default)]
    struct Visit {
        elements: Vec<Element>,
        start: CGPoint,
        at: CGPoint,
    }
    unsafe extern "C-unwind" fn visit(info: *mut c_void, element: NonNull<CGPathElement>) {
        // SAFETY: `info` is the `Visit` passed below, alive through the call.
        let v = unsafe { &mut *info.cast::<Visit>() };
        // SAFETY: Core Graphics passes a valid element.
        let element = unsafe { element.as_ref() };
        // SAFETY: an element has as many points as its type says.
        let point = |i| unsafe { *element.points.as_ptr().add(i) };
        let kind = element.r#type;
        let points = match kind {
            CGPathElementType::MoveToPoint | CGPathElementType::AddLineToPoint => [point(0); 3],
            CGPathElementType::AddQuadCurveToPoint => [point(0), point(1), point(1)],
            CGPathElementType::AddCurveToPoint => [point(0), point(1), point(2)],
            _ => [v.start; 3],
        };
        let end = points[2];
        match kind {
            CGPathElementType::MoveToPoint => v.start = end,
            CGPathElementType::CloseSubpath if v.at != end => v.elements.push(Element {
                kind: CGPathElementType::AddLineToPoint,
                points,
            }),
            _ => {}
        }
        v.at = end;
        v.elements.push(Element { kind, points });
    }
    let mut v = Visit::default();
    // SAFETY: `visit` uses `v` only during the call.
    unsafe { CGPath::apply(Some(path), (&raw mut v).cast(), Some(visit)) };
    v.elements
}

/// The kinds of `elements`, with a straight curve as the line it is: Core
/// Animation shows a line on its way as a curve, and moves one to the other.
fn kinds(elements: &[Element]) -> impl Iterator<Item = CGPathElementType> {
    let starts = iter::once(CGPoint::ZERO).chain(elements.iter().map(|e| e.points[2]));
    starts.zip(elements).map(|(start, e)| match e.kind {
        CGPathElementType::AddCurveToPoint if is_straight(start, e.points) => {
            CGPathElementType::AddLineToPoint
        }
        kind => kind,
    })
}

/// Whether the control points of a curve from `start` are on the line to its
/// end.
fn is_straight(start: CGPoint, [a, b, end]: [CGPoint; 3]) -> bool {
    let (dx, dy) = (end.x - start.x, end.y - start.y);
    let off = |p: CGPoint| ((p.x - start.x) * dy - (p.y - start.y) * dx).abs();
    off(a).max(off(b)) < 1e-4 * (dx * dx + dy * dy)
}

fn outlines(elements: &[Element]) -> Option<Vec<Outline>> {
    let outlines = elements.split_inclusive(|e| e.kind == CGPathElementType::CloseSubpath);
    outlines.map(outline).collect()
}

fn outline(elements: &[Element]) -> Option<Outline> {
    let (close, elements) = elements.split_last()?;
    if close.kind != CGPathElementType::CloseSubpath {
        return None;
    }
    let curve = |e: &Element| e.kind == CGPathElementType::AddCurveToPoint;
    // Core Animation shows an outline on its way with curves for its lines, but
    // for the one that closes it, and with lines for what has no length.
    let mut segments = elements.windows(2).rev().skip(1);
    let on_its_way = segments.all(|e| curve(&e[1]) || e[0].points[2] == e[1].points[2]);
    let mut corners: Vec<_> = if !on_its_way {
        elements.chunk_by(|_, next| curve(next)).collect()
    } else if matches!(elements.len(), 16 | 17) {
        // All that an outline can have, without and with the line that closes
        // it.
        elements.chunks(4).collect()
    } else {
        let bent = |e: &Element, start| curve(e) && !is_straight(start, e.points);
        let corner = |e: &Element, next: &Element| bent(next, e.points[2]);
        elements.chunk_by(corner).collect()
    };
    // The line that closes it is no corner.
    if let [.., [_]] = corners[..]
        && corners.len() == 5
    {
        corners.pop();
    }
    let corners: Option<Vec<Corner>> = corners.into_iter().map(corner).collect();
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

/// Adds the outlines only `other` has: the inner edge of a border that fills
/// the box here, which runs against the outer one.
fn complete(outlines: &mut Vec<Outline>, other: &[Outline]) {
    for i in outlines.len()..other.len() {
        let Some(outer) = outlines.last() else { return };
        let inner = folded(outer, &other[i - 1], &back(&other[i]));
        outlines.push(back(&inner));
    }
}

/// `outline` run through the other way.
fn back(outline: &Outline) -> Outline {
    array::from_fn(|c| {
        let mut corner = outline[3 - c];
        corner.reverse();
        corner
    })
}

/// The inner edge of a border that fills its box, whose outer edge is `edge`:
/// where the sides across from each other meet. How wide the sides are is taken
/// from the `outer` and `inner` edge at the other end. All of them run the same
/// way.
///
/// Every point is between those of the outer edge, so inside of it. On the way
/// Core Animation turns the handle of a curve, which goes from an end of it to
/// a control point, from one direction to the other. One that points back here
/// would swing out of the box, so it has no length and only gets shorter. If
/// only one of the sides has a width, that leaves a gap at a round corner, less
/// than a quarter of its radius wide.
fn folded(edge: &Outline, outer: &Outline, inner: &Outline) -> Outline {
    // Where the sides next to a corner would meet without its radius.
    let tip = |o: &Outline, c: usize| {
        let (start, end) = (o[c][0], o[c][9]);
        match c % 2 {
            0 => CGPoint::new(end.x, start.y),
            _ => CGPoint::new(start.x, end.y),
        }
    };
    let apart = |a: CGPoint, b: CGPoint| [(a.x - b.x).abs(), (a.y - b.y).abs()];
    let [right, top] = apart(tip(outer, 0), tip(inner, 0));
    let [left, bottom] = apart(tip(outer, 2), tip(inner, 2));
    let [width, height] = apart(tip(edge, 0), tip(edge, 2));
    // How far across the box each side reaches. The two that fill more of it
    // meet.
    let fill = |sides: [f64; 2], size: f64| match size > 0.0 {
        true => (sides[0] + sides[1]) / size,
        false => f64::INFINITY,
    };
    let level = fill([top, bottom], height) >= fill([right, left], width);
    let shares = |sides: [f64; 2], size: f64, meet: bool| {
        let sum = sides[0] + sides[1];
        let all = if meet { sum } else { sum.max(size) };
        sides.map(|side| if all > 0.0 { side / all } else { 0.0 })
    };
    let across = shares([right, left], width, !level);
    let down = shares([top, bottom], height, level);
    array::from_fn(|c| {
        let (x, y) = (across[c / 2], down[c.div_ceil(2) % 2]);
        // Between the same point of the corner above or below, and of the two
        // across from them.
        let mut corner: Corner = array::from_fn(|p| {
            let here = between(edge[c][p], edge[c ^ 1][9 - p], y);
            let there = between(edge[3 - c][9 - p], edge[(c + 2) % 4][p], y);
            between(here, there, x)
        });
        for (control, end) in [(1, 0), (2, 3), (4, 3), (5, 6), (7, 6), (8, 9)] {
            let handle = |corner: &Corner| {
                let (control, end) = (corner[control], corner[end]);
                (control.x - end.x, control.y - end.y)
            };
            let (here, there) = (handle(&corner), handle(&inner[c]));
            if here.0 * there.0 + here.1 * there.1 < 0.0 {
                corner[control] = corner[end];
            }
        }
        corner
    })
}

/// The point a share `t` of the way from `a` to `b`.
fn between(a: CGPoint, b: CGPoint, t: f64) -> CGPoint {
    CGPoint::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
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
    use std::f64::consts::{PI, TAU};

    use nsh_core::{
        Corners, Points,
        geometry::{bounds, point, px, size},
        shape::{Segment, rounded_rect},
    };

    use super::*;

    /// Adds the outline of a box at `x` and `y` to `path`: `w` by `h`, with
    /// `radii` across and down for the corners from the top left one on. With
    /// `back` it runs the other way.
    fn add_box(
        path: &CGMutablePath,
        [x, y, w, h]: [f32; 4],
        radii: [[f32; 2]; 4],
        continuous: bool,
        back: bool,
    ) {
        let (p, m) = (Some(path), std::ptr::null());
        let cg = |p: nsh_core::Point<Points>| (f64::from(p.x.0), f64::from(p.y.0));
        let rect = bounds(point(px(x), px(y)), size(px(w), px(h)));
        let [top_left, top_right, bottom_right, bottom_left] =
            radii.map(|[across, down]| size(px(across), px(down)));
        let corners = Corners {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        };
        rounded_rect(rect, corners, continuous, back, &mut |s| {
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

    /// The outlines of boxes at `at`, `w` by `h` with corners of `r`, the
    /// second against the first, as a border's edges run.
    fn boxes(boxes: &[((f32, f32), f32, f32, f32)], continuous: bool) -> CFRetained<CGPath> {
        let path = CGMutablePath::new();
        for (i, &((x, y), w, h, r)) in boxes.iter().enumerate() {
            add_box(&path, [x, y, w, h], [[r; 2]; 4], continuous, i > 0);
        }
        CGPath::retain(&path)
    }

    /// The ring of a border: `radii` from the top left corner on, `widths` from
    /// the top side on. Without an inner edge where it fills the box.
    fn ring(
        [w, h]: [f32; 2],
        radii: [f32; 4],
        widths: [f32; 4],
        continuous: bool,
    ) -> CFRetained<CGPath> {
        let path = CGMutablePath::new();
        // Neighbors that are longer than their side share it.
        let [tl, tr, br, bl] = radii;
        let share = [w / (tl + tr), h / (tr + br), w / (br + bl), h / (bl + tl)];
        let share = share.into_iter().fold(1.0, f32::min);
        let radii = radii.map(|r| r * share);
        add_box(
            &path,
            [0.0, 0.0, w, h],
            radii.map(|r| [r; 2]),
            continuous,
            false,
        );
        let [top, right, bottom, left] = widths;
        let inner = [left, top, w - left - right, h - top - bottom];
        if inner[2] > 0.0 && inner[3] > 0.0 {
            let sides = [[left, top], [right, top], [right, bottom], [left, bottom]];
            let corners = array::from_fn(|i| sides[i].map(|side| (radii[i] - side).max(0.0)));
            add_box(&path, inner, corners, continuous, true);
        }
        CGPath::retain(&path)
    }

    /// `path` as outlines of boxes.
    fn read(path: &CGPath) -> Vec<Outline> {
        outlines(&elements(path)).expect("outlines of boxes")
    }

    /// What Core Animation shows of a path on its way from `from` to `to`, a
    /// share `t` of it done. Every segment is a curve there, but one without
    /// length a line, and the handles of a curve get longer and turn.
    fn shown(from: &CGPath, to: &CGPath, t: f64) -> CFRetained<CGPath> {
        let both = matched(from, to);
        let (from, to) = both.as_ref().map_or((from, to), |(a, b)| (a, b));
        let (from, to) = (elements(from), elements(to));
        assert_eq!(from.len(), to.len());
        let path = CGMutablePath::new();
        let (p, m) = (Some(&*path), std::ptr::null());
        let (mut start, mut at) = (CGPoint::ZERO, CGPoint::ZERO);
        let mut before = [CGPoint::ZERO; 2];
        for (a, b) in from.iter().zip(&to) {
            let end = between(a.points[2], b.points[2], t);
            let [first, last] = {
                let [a, b] = [handles(before[0], a), handles(before[1], b)];
                [turned(a[0], b[0], t), turned(a[1], b[1], t)]
            };
            let c = CGPoint::new(at.x + first.x, at.y + first.y);
            let d = CGPoint::new(end.x + last.x, end.y + last.y);
            // SAFETY: a valid mutable path and a null transform.
            unsafe {
                match a.kind {
                    CGPathElementType::MoveToPoint => {
                        CGMutablePath::move_to_point(p, m, end.x, end.y);
                        start = end;
                    }
                    CGPathElementType::CloseSubpath => {
                        assert_eq!(at, start, "the line that closes it is one of its own");
                        CGMutablePath::close_subpath(p);
                    }
                    _ if at == end => CGMutablePath::add_line_to_point(p, m, end.x, end.y),
                    _ => CGMutablePath::add_curve_to_point(p, m, c.x, c.y, d.x, d.y, end.x, end.y),
                }
            }
            at = end;
            before = [a.points[2], b.points[2]];
        }
        CGPath::retain(&path)
    }

    /// From the start and from the end of a segment to its control points. A
    /// line has them at its thirds.
    fn handles(start: CGPoint, segment: &Element) -> [CGPoint; 2] {
        let [mut a, mut b, end] = segment.points;
        if a == end && b == end {
            (a, b) = (
                between(start, end, 1.0 / 3.0),
                between(start, end, 2.0 / 3.0),
            );
        }
        let from = |a: CGPoint, b: CGPoint| CGPoint::new(b.x - a.x, b.y - a.y);
        [from(start, a), from(end, b)]
    }

    /// A handle on its way from `a` to `b`: it turns by the shorter way, and one
    /// too short to have a direction has that of the other.
    fn turned(a: CGPoint, b: CGPoint, t: f64) -> CGPoint {
        let [(long, from), (longer, to)] = [a, b].map(|p| (p.x.hypot(p.y), p.y.atan2(p.x)));
        let (from, to) = match (long < 1e-4, longer < 1e-4) {
            (true, _) => (to, to),
            (_, true) => (from, from),
            _ => (from, to),
        };
        let turn = match to - from {
            turn if turn > PI => turn - TAU,
            turn if turn < -PI => turn + TAU,
            turn => turn,
        };
        let (long, angle) = (long + (longer - long) * t, from + turn * t);
        CGPoint::new(long * angle.cos(), long * angle.sin())
    }

    /// Whether both are the outlines of the same boxes.
    fn assert_near(a: &CGPath, b: &CGPath) {
        let (a, b) = (read(a), read(b));
        assert_eq!(a.len(), b.len());
        for (a, b) in a.iter().zip(&b).flat_map(|(a, b)| a.iter().zip(b)) {
            let near = |(a, b): (&CGPoint, &CGPoint)| (a.x - b.x).hypot(a.y - b.y) < 0.03;
            assert!(a.iter().zip(b).all(near), "{a:?} {b:?}");
        }
    }

    #[test]
    fn a_box_that_collapses_keeps_its_corners_on_the_way() {
        let open = boxes(&[((0.0, 0.0), 80.0, 100.0, 12.0)], false);
        let shut = boxes(&[((0.0, 0.0), 80.0, 0.0, 0.0)], false);
        let between = boxes(&[((0.0, 0.0), 80.0, 50.0, 6.0)], false);
        assert_near(&shown(&open, &shut, 0.5), &between);
        assert_near(&shown(&shut, &open, 0.5), &between);
    }

    #[test]
    fn a_continuous_corner_gets_circular_as_it_loses_its_room() {
        let card = boxes(&[((0.0, 0.0), 80.0, 100.0, 12.0)], true);
        let pill = boxes(&[((0.0, 0.0), 80.0, 24.0, 12.0)], true);
        assert_ne!(elements(&card).len(), elements(&pill).len());
        let (from, to) = matched(&card, &pill).unwrap();
        assert_near(&card, &from);
        assert_near(&pill, &to);
        let between = shown(&card, &pill, 0.5);
        assert_eq!(CGPath::bounding_box(Some(&between)).size.height, 62.0);
    }

    /// The ring of a border 4 wide at the bottom, in a box that shrinks to
    /// the border alone.
    #[test]
    fn a_border_that_fills_its_box_keeps_its_inner_edge() {
        let ring = |w: f32, h: f32| {
            let edges = [((0.0, 0.0), w, h, 0.0), ((0.0, 0.0), w, h - 4.0, 0.0)];
            boxes(&edges, false)
        };
        let shut = boxes(&[((0.0, 0.0), 40.0, 4.0, 0.0)], false);
        let halfway = ring(60.0, 52.0);
        assert_near(&shown(&ring(80.0, 100.0), &shut, 0.5), &halfway);
        assert_near(&shown(&shut, &ring(80.0, 100.0), 0.5), &halfway);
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
        assert_near(&shown(&ring(200.0), &ring(24.0), 0.5), &ring(112.0));
        assert_near(&shown(&ring(24.0), &ring(200.0), 0.5), &ring(112.0));
    }

    #[test]
    fn a_resize_that_keeps_the_corners_is_left_alone() {
        for (radius, continuous) in [(0.0, false), (12.0, false), (12.0, true)] {
            let card = |h| ring([200.0, h], [radius; 4], [1.0; 4], continuous);
            assert!(matched(&card(160.0), &card(80.0)).is_none());
        }
    }

    /// Its lines are curves there, which Core Animation moves to lines.
    #[test]
    fn a_resize_that_keeps_the_corners_is_left_alone_midway() {
        for (radius, continuous) in [(0.0, false), (12.0, false), (12.0, true)] {
            let card = |h| ring([200.0, h], [radius; 4], [2.0; 4], continuous);
            let midway = shown(&card(160.0), &card(120.0), 0.5);
            for h in [60.0, 160.0] {
                assert!(matched(&midway, &card(h)).is_none());
            }
            // Without its corners it still gets all segments.
            assert!(matched(&midway, &card(2.0)).is_some());
        }
    }

    #[test]
    fn a_box_sent_back_midway_starts_from_what_is_on_screen() {
        for continuous in [false, true] {
            let size = |w, h, r| boxes(&[((0.0, 0.0), w, h, r)], continuous);
            let (open, shut) = (size(80.0, 100.0, 12.0), size(80.0, 0.0, 0.0));
            // On its way to another size with the same corners, and to one
            // without them.
            for to in [size(80.0, 60.0, 12.0), shut] {
                let shown_midway = shown(&open, &to, 0.5);
                for to in [&open, &size(80.0, 0.0, 0.0)] {
                    let Some((from, end)) = matched(&shown_midway, to) else {
                        continue;
                    };
                    assert_near(&from, &shown_midway);
                    assert_near(&end, to);
                }
                // And once more, from there to another size.
                let again = shown(&shown_midway, &size(40.0, 50.0, 6.0), 0.5);
                let size = |path: &CGPath| CGPath::bounding_box(Some(path)).size;
                let (half, full) = (size(&again), size(&shown_midway));
                assert!((half.width - 60.0).abs() < 1e-3);
                assert!((half.height - (full.height + 50.0) / 2.0).abs() < 1e-3);
            }
        }
    }

    /// Borders whose sides and corners differ, in a box of 200 by 160, and the
    /// size at which each fills it: radii from the top left corner on, widths
    /// from the top side on.
    const FILLED: [([f32; 4], [f32; 4], [f32; 2]); 10] = [
        ([12.0; 4], [4.0; 4], [200.0, 0.0]),
        ([12.0; 4], [0.0, 0.0, 4.0, 0.0], [200.0, 4.0]),
        // Next to a side as wide as the corner is round, the inner edge has a
        // radius in one direction only.
        ([4.0; 4], [0.0, 0.0, 0.0, 4.0], [4.0, 160.0]),
        ([12.0; 4], [0.0, 0.0, 20.0, 0.0], [200.0, 20.0]),
        ([24.0; 4], [4.0, 4.0, 30.0, 4.0], [62.0, 34.0]),
        ([24.0; 4], [20.0, 0.0, 0.0, 0.0], [200.0, 18.0]),
        ([24.0; 4], [0.0, 20.0, 0.0, 0.0], [18.0, 160.0]),
        ([24.0; 4], [0.0, 20.0, 0.0, 20.0], [200.0, 0.0]),
        ([24.0; 4], [16.0, 12.0, 8.0, 12.0], [20.0, 20.0]),
        (
            [96.0, 0.0, 64.0, 0.0],
            [20.0, 40.0, 40.0, 40.0],
            [200.0, 60.0],
        ),
    ];

    /// The border fills its box there.
    #[test]
    fn an_added_inner_edge_has_next_to_no_area() {
        for (radii, widths, filled) in FILLED {
            for continuous in [false, true] {
                let open = ring([200.0, 160.0], radii, widths, continuous);
                let shut = ring(filled, radii, widths, continuous);
                let (_, to) = matched(&open, &shut).unwrap();
                let points = read(&to)[1].concat();
                let next = points.iter().cycle().skip(1);
                let area: f64 = points
                    .iter()
                    .zip(next)
                    .map(|(a, b)| (a.x * b.y - b.x * a.y) / 2.0)
                    .sum();
                let whole = f64::from(filled[0] * filled[1]);
                assert!(
                    area.abs() <= whole / 100.0 + 1e-6,
                    "{widths:?}, {continuous}: {area} of {whole}"
                );
            }
        }
    }

    /// What is outside of the outer edge would be filled as well.
    #[test]
    fn an_added_inner_edge_stays_inside_the_box_on_the_way() {
        for (radii, widths, filled) in FILLED {
            for continuous in [false, true] {
                let open = ring([200.0, 160.0], radii, widths, continuous);
                let shut = ring(filled, radii, widths, continuous);
                // The inner edge of continuous corners can reach out a bit
                // where it stands.
                let allowed = outside(&open) + 0.05;
                for t in [0.1, 0.25, 0.5, 0.75, 0.9] {
                    let out = outside(&shown(&open, &shut, t));
                    let case = (radii, widths, continuous, t);
                    assert!(out < allowed, "{case:?}: {out} of {allowed}");
                }
            }
        }
    }

    /// How far the second outline of `path` reaches out of the first.
    fn outside(path: &CGPath) -> f64 {
        let edges = read(path);
        let outer = super::path(&edges[..1]);
        let size = CGPath::bounding_box(Some(&outer)).size;
        let middle = CGPoint::new(size.width / 2.0, size.height / 2.0);
        let is_out = |p: CGPoint| {
            // SAFETY: a null transform.
            !unsafe { CGPath::contains_point(Some(&outer), std::ptr::null(), p, false) }
        };
        let mut out = 0.0f64;
        for corner in &edges[1] {
            let mut start = corner[0];
            for [a, b, end] in corner[1..].as_chunks::<3>().0 {
                for i in 0..=8 {
                    let t = f64::from(i) / 8.0;
                    let [d, e, f] =
                        [(start, *a), (*a, *b), (*b, *end)].map(|(a, b)| between(a, b, t));
                    let p = between(between(d, e, t), between(e, f, t), t);
                    // Moved towards the middle until it is inside.
                    let far = (p.x - middle.x).hypot(p.y - middle.y);
                    let step = 0.01;
                    let mut moved = step;
                    while far > moved && is_out(between(p, middle, moved / far)) {
                        moved += step;
                    }
                    out = out.max(moved - step);
                }
                start = *end;
            }
        }
        out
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
        for points in [5, 17] {
            let polygon = polygon(points);
            assert!(matched(&polygon, &polygon).is_none(), "{points} points");
            assert!(matched(&polygon, &square).is_none(), "{points} points");
            assert!(matched(&square, &polygon).is_none(), "{points} points");
        }
    }
}
