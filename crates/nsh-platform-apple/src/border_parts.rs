//! Which part of a box each side of a border whose sides differ draws in.
//!
//! The macOS and iOS backends fill such a border as one ring per color and
//! mask each to its sides' parts; a dashed or dotted one is a stroke per
//! side ([`stroke_side`]). A part is where the distance to its side, in that
//! side's border widths, is less than to any other side. Adjacent parts meet
//! on the line from the outer corner through the inner one (as CSS joins
//! differing borders), which runs on into the box until it meets another: a
//! rounded corner's ring lies whole in the two parts beside it, however far
//! its arc bends inward. A side without width has no part, so its neighbours
//! take the whole arc.

use nsh_core::{BorderStyle, Borders, CornerRadii, CornerShape, Corners, Points};
use objc2::rc::Retained;
use objc2_core_foundation::{CFRetained, CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGMutablePath;
use objc2_foundation::{NSArray, NSNumber};
use objc2_quartz_core::{CAShapeLayer, kCALineCapButt, kCALineCapRound};

use crate::outline::shaped_side;

/// Shapes `layer` as side `side`, which has a width, of dashed or dotted
/// `borders` whose sides differ, on a box `rect` with the corners `radii`: a
/// line as wide as the side, along that side only. The color is the caller's.
pub fn stroke_side(
    layer: &CAShapeLayer,
    rect: CGRect,
    radii: CornerRadii,
    borders: &Borders,
    side: usize,
) {
    stroke_shaped_side(
        layer,
        rect,
        radii,
        Corners::all(CornerShape::ROUND),
        borders,
        side,
    );
}

/// Like [`stroke_side`], with the decoration's explicit corner shape.
pub fn stroke_shaped_side(
    layer: &CAShapeLayer,
    rect: CGRect,
    radii: CornerRadii,
    shape: Corners<CornerShape>,
    borders: &Borders,
    side: usize,
) {
    let widths = borders.widths.to_array().map(|w| w.0 as CGFloat);
    let width = widths[side];
    let radii = radii.inset(borders.widths.to_array()[side] / 2.0);
    // The line is halfway into the border.
    let mut insets = [width / 2.0; 4];
    let mut parts = widths;
    let mut masked = false;
    let (before, after) = ((side + 3) % 4, (side + 1) % 4);
    for (corner, next) in [(side, before), (after, after)] {
        if radii.to_array()[corner] > Points::ZERO && shape.to_array()[corner].exponent() < 24.0 {
            // It ends in the middle of a round corner, where the line of the
            // next side begins.
            parts[next] = 0.0;
        } else {
            // It runs to the edge of the box at a square one. The next side
            // covers this corner too, and a dot on the edge is cut in half.
            insets[next] = 0.0;
            masked |= widths[next] > 0.0 || borders.style == BorderStyle::Dotted;
        }
    }
    let [top, right, bottom, left] = insets;
    let (w, h) = (rect.size.width, rect.size.height);
    let line = CGRect::new(
        CGPoint::new(rect.origin.x + left, rect.origin.y + top),
        CGSize::new((w - left - right).max(0.0), (h - top - bottom).max(0.0)),
    );
    layer.setPath(Some(&shaped_side(line, radii, shape, side)));
    layer.setLineWidth(width);
    set_dashes(layer, borders.style, width);
    if masked {
        set_mask(layer, rect, &parts_path(w, h, parts, std::iter::once(side)));
    } else {
        // SAFETY: clearing the mask.
        unsafe { layer.setMask(None) };
    }
}

/// Masks `layer`, which draws in the box `rect`, to `part` of the box. The
/// mask stays the same layer: a resize that iOS animates takes along the
/// layers that were there before it.
pub fn set_mask(layer: &CAShapeLayer, rect: CGRect, part: &CGMutablePath) {
    let mask = layer.mask().and_then(|m| m.downcast::<CAShapeLayer>().ok());
    let mask = mask.unwrap_or_else(|| {
        let mask = CAShapeLayer::new();
        // SAFETY: a fresh mask layer owned by `layer`.
        unsafe { layer.setMask(Some(&mask)) };
        mask
    });
    mask.setFrame(rect);
    mask.setPath(Some(part));
}

/// Sets the dash pattern of a stroke `width` wide in `style`.
pub fn set_dashes(layer: &CAShapeLayer, style: BorderStyle, width: CGFloat) {
    let pattern: Option<Retained<NSArray<NSNumber>>> = match style {
        BorderStyle::Solid => None,
        BorderStyle::Dashed => Some(NSArray::from_retained_slice(&[
            NSNumber::new_f64(width * 3.0),
            NSNumber::new_f64(width * 3.0),
        ])),
        // A tiny positive dash keeps Core Animation from dropping dots on
        // an open, straight path. Round caps supply the visible circle.
        BorderStyle::Dotted => Some(NSArray::from_retained_slice(&[
            NSNumber::new_f64(width * 0.001),
            NSNumber::new_f64(width * 2.0),
        ])),
    };
    layer.setLineDashPattern(pattern.as_deref());
    // SAFETY: immutable Core Animation constants.
    layer.setLineCap(unsafe {
        if style == BorderStyle::Dotted {
            kCALineCapRound
        } else {
            kCALineCapButt
        }
    });
}

/// The parts of a `w` x `h` box that `sides` of borders `widths` (top,
/// right, bottom, left) draw in, as a mask's path.
pub fn parts_path(
    w: CGFloat,
    h: CGFloat,
    widths: [CGFloat; 4],
    sides: impl Iterator<Item = usize>,
) -> CFRetained<CGMutablePath> {
    let path = CGMutablePath::new();
    let p = Some(&*path);
    let m = std::ptr::null();
    for side in sides {
        let part = side_part(w, h, widths, side);
        if part.points().is_empty() {
            continue;
        }
        let [(x, y), rest @ ..] = part.padded();
        // SAFETY: a valid mutable path and a null transform.
        unsafe {
            CGMutablePath::move_to_point(p, m, x, y);
            for (x, y) in rest {
                CGMutablePath::add_line_to_point(p, m, x, y);
            }
            CGMutablePath::close_subpath(p);
        }
    }
    path
}

/// A convex part of a box, clockwise from its side's edge (`points`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Part {
    buf: [(f64, f64); 8],
    len: usize,
}

impl Part {
    /// The corners of the part; fewer than three when it is empty.
    pub fn points(&self) -> &[(f64, f64)] {
        &self.buf[..self.len]
    }

    /// The corners with the last one repeated, as many for every part. Core
    /// Animation moves one path to another point by point, and the part of a
    /// tall box has other corners than that of a wide or a collapsed one.
    fn padded(&self) -> [(f64, f64); 8] {
        let mut points = self.buf;
        if let Some(&last) = self.points().last() {
            points[self.len..].fill(last);
        }
        points
    }

    /// Whether `(x, y)` is in the part (on its edge included).
    pub fn contains(&self, (x, y): (f64, f64)) -> bool {
        let p = self.points();
        if p.len() < 3 {
            return false;
        }
        // Clockwise in a y-down frame: each edge has the part on its right.
        (0..p.len()).all(|i| {
            let (ax, ay) = p[i];
            let (bx, by) = p[(i + 1) % p.len()];
            (bx - ax) * (y - ay) - (by - ay) * (x - ax) >= -1e-9
        })
    }
}

/// Side `side`'s part (`0` top, `1` right, `2` bottom, `3` left) of a
/// `w` x `h` box with border `widths` (top, right, bottom, left).
pub fn side_part(w: f64, h: f64, widths: [f64; 4], side: usize) -> Part {
    let mut part = Part {
        buf: [(0.0, 0.0); 8],
        len: 4,
    };
    part.buf[..4].copy_from_slice(&[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]);
    // From the side's own edge, whose two corners are always in its part.
    part.buf[..4].rotate_left(side);
    let wi = widths[side];
    if wi <= 0.0 {
        part.len = 0;
        return part;
    }
    // The distance to each side: dx * x + dy * y + dc.
    let distance = |s: usize| match s {
        0 => (0.0, 1.0, 0.0),
        1 => (-1.0, 0.0, w),
        2 => (0.0, -1.0, h),
        _ => (1.0, 0.0, 0.0),
    };
    let (ix, iy, ic) = distance(side);
    for (k, &wk) in widths.iter().enumerate() {
        if k == side {
            continue;
        }
        let (kx, ky, kc) = distance(k);
        // distance(side) * wk <= distance(k) * wi; always true for a side
        // `k` without width.
        part = clip(
            &part,
            ix * wk - kx * wi,
            iy * wk - ky * wi,
            ic * wk - kc * wi,
        );
    }
    part
}

/// `part` where `a * x + b * y + c <= 0`.
fn clip(part: &Part, a: f64, b: f64, c: f64) -> Part {
    let mut out = Part::default();
    let p = part.points();
    let mut push = |pt: (f64, f64)| {
        if out.len < out.buf.len() {
            out.buf[out.len] = pt;
            out.len += 1;
        }
    };
    for i in 0..p.len() {
        let (px, py) = p[i];
        let (qx, qy) = p[(i + 1) % p.len()];
        let fp = a * px + b * py + c;
        let fq = a * qx + b * qy + c;
        if fp <= 0.0 {
            push((px, py));
        }
        if (fp < 0.0 && fq > 0.0) || (fp > 0.0 && fq < 0.0) {
            let s = fp / (fp - fq);
            push((px + (qx - px) * s, py + (qy - py) * s));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterned_sides_clip_only_their_square_endpoints() {
        let rect = CGRect::new(CGPoint::ZERO, CGSize::new(100.0, 80.0));
        let radii = CornerRadii::all(Points(20.0));
        let mut borders = Borders {
            widths: nsh_core::Edges::all(Points(4.0)),
            ..Borders::default()
        };
        let shapes = Corners {
            top_left: CornerShape::SQUARE,
            top_right: CornerShape::SCOOP,
            bottom_right: CornerShape::BEVEL,
            bottom_left: CornerShape::NOTCH,
        };
        for style in [BorderStyle::Dashed, BorderStyle::Dotted] {
            borders.style = style;
            for side in 0..4 {
                let layer = CAShapeLayer::new();
                stroke_shaped_side(&layer, rect, radii, shapes, &borders, side);
                assert_eq!(layer.mask().is_some(), side == 0 || side == 3);
                assert!(layer.path().is_some());
                stroke_side(&layer, rect, radii, &borders, side);
                assert!(
                    layer.mask().is_none(),
                    "round reset removes endpoint clipping"
                );
            }
        }
    }

    /// The middle of the ring of the top left corner of radius `r`, between
    /// the outer circle and the inner ellipse (`r - left` by `r - top`).
    fn arc_middle(r: f64, top: f64, left: f64) -> (f64, f64) {
        let a = std::f64::consts::FRAC_PI_4;
        let outer = (r - r * a.cos(), r - r * a.sin());
        let inner = (r - (r - left) * a.cos(), r - (r - top) * a.sin());
        ((outer.0 + inner.0) / 2.0, (outer.1 + inner.1) / 2.0)
    }

    fn owner(w: f64, h: f64, widths: [f64; 4], pt: (f64, f64)) -> Vec<usize> {
        (0..4)
            .filter(|&s| side_part(w, h, widths, s).contains(pt))
            .collect()
    }

    #[test]
    fn the_parts_meet_on_the_lines_through_the_inner_corners() {
        // A 1pt top, left and right with rounded top corners of 16: the
        // middle of each arc is on its corner's diagonal, the top's and the
        // side's edge; just above it is the top's, just below the side's.
        let widths = [1.0, 1.0, 0.0, 1.0];
        let (x, y) = arc_middle(16.0, 1.0, 1.0);
        assert_eq!(owner(200.0, 120.0, widths, (x + 0.2, y - 0.2)), [0]);
        assert_eq!(owner(200.0, 120.0, widths, (x - 0.2, y + 0.2)), [3]);
        assert_eq!(owner(200.0, 120.0, widths, (200.0 - x + 0.2, y + 0.2)), [1]);
        // A wide top takes more of its corners: the split runs from the
        // corner through the inner corner (10, 40).
        let widths = [40.0, 10.0, 10.0, 10.0];
        assert_eq!(owner(200.0, 100.0, widths, (9.0, 40.0)), [3]);
        assert_eq!(owner(200.0, 100.0, widths, (11.0, 40.0)), [0]);
    }

    #[test]
    fn a_side_without_width_has_no_part() {
        let widths = [3.0, 3.0, 3.0, 0.0];
        assert!(side_part(200.0, 120.0, widths, 3).points().is_empty());
        // Its corners' arcs are the top's and the bottom's, to the edge.
        assert_eq!(owner(200.0, 120.0, widths, (0.5, 20.0)), [0]);
        assert_eq!(owner(200.0, 120.0, widths, (0.5, 100.0)), [2]);
        let (x, y) = arc_middle(24.0, 3.0, 0.0);
        assert_eq!(owner(200.0, 120.0, widths, (x, y)), [0]);
    }

    #[test]
    fn the_parts_cover_the_box_once() {
        for widths in [
            [1.0, 1.0, 0.0, 1.0],
            [10.0, 1.0, 10.0, 1.0],
            [6.0, 2.0, 4.0, 8.0],
            [3.0, 0.0, 0.0, 0.0],
        ] {
            for i in 0..40 {
                for j in 0..20 {
                    let pt = (i as f64 * 5.0 + 1.3, j as f64 * 5.0 + 1.7);
                    let owners = owner(200.0, 100.0, widths, pt);
                    assert_eq!(owners.len(), 1, "{widths:?} {pt:?}: {owners:?}");
                }
            }
        }
    }

    /// A resize that iOS animates moves the points of the old box's parts to
    /// those of the new one: halfway, the border is split as on the box
    /// halfway.
    #[test]
    fn the_parts_of_two_boxes_have_those_of_the_box_between_them() {
        let half = |a: f64, b: f64| (a + b) / 2.0;
        for widths in [[4.0; 4], [4.0, 2.0, 6.0, 3.0], [3.0, 3.0, 0.0, 3.0]] {
            for [(w0, h0), (w1, h1)] in [
                [(80.0, 150.0), (80.0, 50.0)],
                [(80.0, 150.0), (80.0, 0.0)],
                [(300.0, 40.0), (20.0, 40.0)],
                [(300.0, 40.0), (0.0, 40.0)],
            ] {
                let (w, h) = (half(w0, w1), half(h0, h1));
                let between = [0, 1, 2, 3].map(|side| {
                    let old = side_part(w0, h0, widths, side).padded();
                    let new = side_part(w1, h1, widths, side).padded();
                    Part {
                        buf: std::array::from_fn(|i| {
                            (half(old[i].0, new[i].0), half(old[i].1, new[i].1))
                        }),
                        len: 8,
                    }
                });
                for i in 0..w as usize {
                    for j in 0..h as usize {
                        let (x, y) = (i as f64 + 0.31, j as f64 + 0.73);
                        let distances = [y, w - x, h - y, x];
                        if (0..4).all(|s| distances[s] >= widths[s]) {
                            continue;
                        }
                        let owners: Vec<usize> = (0..4)
                            .filter(|&s| widths[s] > 0.0 && between[s].contains((x, y)))
                            .collect();
                        let expected = owner(w, h, widths, (x, y));
                        assert_eq!(owners, expected, "{widths:?} {w}x{h}: {x}, {y}");
                    }
                }
            }
        }
    }
}
