//! CSS Borders 4 corner shapes. The parameter K is the base-two logarithm
//! of the power, not the power itself. A negative K reflects the positive
//! curve across the bevel, so a scoop mirrors a circular corner.

use ordered_float::OrderedFloat;

use super::Segment;
use crate::{
    css,
    geometry::{Corners, Point, Points},
};

/// The shape drawn inside a view's corner radii (`cornerShape`).
/// Independent of the radius: `SQUIRCLE` is CSS `superellipse(2)`, not
/// the system's continuous corner (`borderCurve: "continuous"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct CornerShape(OrderedFloat<f32>);

impl Default for CornerShape {
    fn default() -> Self {
        Self::ROUND
    }
}

impl CornerShape {
    /// An ordinary quarter circle, the default.
    pub const ROUND: Self = Self(OrderedFloat(1.0));
    /// A fourth-power superellipse.
    pub const SQUIRCLE: Self = Self(OrderedFloat(2.0));
    /// A sharp corner, independent of the radius.
    pub const SQUARE: Self = Self(OrderedFloat(f32::INFINITY));
    /// A straight diagonal cut.
    pub const BEVEL: Self = Self(OrderedFloat(0.0));
    /// A concave quarter circle.
    pub const SCOOP: Self = Self(OrderedFloat(-1.0));
    /// A rectangular cutout.
    pub const NOTCH: Self = Self(OrderedFloat(f32::NEG_INFINITY));

    /// CSS `superellipse(k)`. The two infinities denote square and notch;
    /// NaN is not a shape.
    pub fn superellipse(k: f32) -> Option<Self> {
        (!k.is_nan()).then_some(Self(OrderedFloat(k)))
    }

    /// The CSS `superellipse()` parameter K (not 2 raised to K).
    pub const fn exponent(self) -> f32 {
        self.0.0
    }

    /// Whether the ordinary circular path can draw this shape.
    pub fn is_round(self) -> bool {
        self == Self::ROUND
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        Some(match value.trim() {
            "round" => Self::ROUND,
            "squircle" => Self::SQUIRCLE,
            "bevel" => Self::BEVEL,
            "scoop" => Self::SCOOP,
            "square" => Self::SQUARE,
            "notch" => Self::NOTCH,
            other => match other
                .strip_prefix("superellipse(")?
                .strip_suffix(')')?
                .trim()
            {
                "infinity" => Self::SQUARE,
                "-infinity" => Self::NOTCH,
                k => Self::superellipse(css::number(k)?)?,
            },
        })
    }
}

impl From<CornerShape> for Corners<CornerShape> {
    fn from(shape: CornerShape) -> Self {
        Self::all(shape)
    }
}

impl Corners<CornerShape> {
    /// Whether all four corners can use the ordinary rounded rectangle path.
    #[inline]
    pub fn is_round(&self) -> bool {
        !self.any(|shape| !shape.is_round())
    }

    /// CSS `corner-shape`: clockwise from the top left, repeating opposite
    /// corners. Only `superellipse()` can contain whitespace within a value.
    pub(crate) fn parse_shapes(mut s: &str) -> Option<Self> {
        let mut shapes = [CornerShape::ROUND; 4];
        s = s.trim();
        for i in 0..4 {
            let end = if s.starts_with("superellipse(") {
                s.find(')')? + 1
            } else {
                s.find(char::is_whitespace).unwrap_or(s.len())
            };
            shapes[i] = CornerShape::parse(&s[..end])?;
            s = &s[end..];
            if s.is_empty() {
                return css::sides(&shapes[..=i]).map(Self::from);
            }
            if !s.starts_with(char::is_whitespace) {
                return None;
            }
            s = s.trim_start();
        }
        None
    }
}

// Sample only the octant between the edge and the diagonal. Its slope
// never exceeds one. Mirror it for the other octant and share the knots
// between consecutive corners of the same shape; no allocation or recursion in a paint pass.
#[derive(Clone, Copy)]
struct Knot {
    x: f64,
    y: f64,
    slope: f64,
}

const STEPS: usize = 10;

pub(super) struct Curve {
    knots: [Knot; STEPS + 1],
    concave: bool,
}

impl Curve {
    pub(super) fn new(shape: CornerShape) -> Self {
        let k = f64::from(shape.exponent());
        let n = k.abs().exp2();
        let diagonal = 0.5_f64.powf(1.0 / n);
        let knots = std::array::from_fn(|i| {
            // Concentrate knots near both ends: the tangent turns rapidly
            // at the edge near bevel, and at the diagonal near square.
            let t = i as f64 / STEPS as f64;
            let x = diagonal * t.powi(3) / (t.powi(3) + (1.0 - t).powi(3));
            let h = (1.0 - x.powf(n)).powf(1.0 / n);
            Knot {
                x,
                y: 1.0 - h,
                slope: (x / h).powf(n - 1.0),
            }
        });
        Self {
            knots,
            concave: k < 0.0,
        }
    }

    /// `point` maps the unit square from the start of the arc (0,0)
    /// to its end (1,1), with the original vertex at (1,0).
    pub(super) fn draw(
        &self,
        point: impl Fn(f64, f64) -> Point<Points>,
        out: &mut impl FnMut(Segment),
    ) {
        let Self { knots, concave } = self;
        let at = |x, y| if *concave { point(y, x) } else { point(x, y) };
        // Cubic Hermite interpolation. Keep handles in the segment's box
        // even at very large powers, where a tangent turns almost instantly.
        for reverse in [false, true] {
            for i in 0..STEPS {
                let j = if reverse { STEPS - 1 - i } else { i };
                let (a, b) = (knots[j], knots[j + 1]);
                let dx = (b.x - a.x) / 3.0;
                let y1 = (a.y + a.slope * dx).min(b.y);
                let y2 = (b.y - b.slope * dx).max(y1);
                out(Segment::Cubic(if reverse {
                    [
                        at(1.0 - y2, 1.0 - b.x + dx),
                        at(1.0 - y1, 1.0 - a.x - dx),
                        at(1.0 - a.y, 1.0 - a.x),
                    ]
                } else {
                    [at(a.x + dx, y1), at(b.x - dx, y2), at(b.x, b.y)]
                }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        geometry::{Corners, bounds, point, px, size},
        shape::shaped_rect,
    };

    fn outline(shape: impl Into<Corners<CornerShape>>, radius: f32, reverse: bool) -> Vec<Segment> {
        let mut result = Vec::new();
        let c = size(px(radius), px(radius));
        shaped_rect(
            bounds(point(px(0.0), px(0.0)), size(px(300.0), px(240.0))),
            Corners {
                top_left: c,
                top_right: c,
                bottom_right: c,
                bottom_left: c,
            },
            false,
            shape.into(),
            reverse,
            &mut |s| result.push(s),
        );
        result
    }

    #[test]
    fn mixed_corners_stay_in_place_when_drawing_a_hole() {
        use CornerShape as C;
        let shapes = [C::NOTCH, C::SQUARE, C::BEVEL, C::SQUIRCLE];
        let p = |x, y| point(px(x), px(y));
        let path = outline(shapes, 20.0, false);
        assert_eq!(path[0], Segment::Move(p(300.0, 0.0)));
        assert_eq!(path[1], Segment::Line(p(300.0, 220.0)));
        assert_eq!(path[2], Segment::Line(p(280.0, 240.0)));
        assert_eq!(path[3], Segment::Line(p(20.0, 240.0)));
        assert_eq!(path[5 + 2 * STEPS], Segment::Line(p(20.0, 20.0)));
        let hole = outline(shapes, 20.0, true);
        assert_eq!(hole[0], Segment::Move(p(20.0, 0.0)));
        assert_eq!(hole[1], Segment::Line(p(20.0, 20.0)));
        assert_eq!(hole[2], Segment::Line(p(0.0, 20.0)));
        assert_eq!(hole[3], Segment::Line(p(0.0, 220.0)));
        assert_eq!(hole[4 + 2 * STEPS], Segment::Line(p(280.0, 240.0)));
        assert_eq!(hole[5 + 2 * STEPS], Segment::Line(p(300.0, 220.0)));
        assert_eq!(hole[6 + 2 * STEPS], Segment::Line(p(300.0, 0.0)));
        assert_eq!(hole.last(), Some(&Segment::Close));
    }

    #[test]
    fn straight_edges_and_limits() {
        assert!(CornerShape::superellipse(f32::NAN).is_none());
        assert_eq!(
            CornerShape::parse("superellipse(infinity)"),
            Some(CornerShape::SQUARE)
        );
        assert_eq!(
            CornerShape::parse("superellipse(-infinity)"),
            Some(CornerShape::NOTCH)
        );
        let square = outline(CornerShape::SQUARE, 20.0, false);
        assert_eq!(square.len(), 5);
        assert_eq!(square, outline(CornerShape::SQUIRCLE, 0.0, false));
        assert_eq!(
            square,
            outline(CornerShape::superellipse(f32::MAX).unwrap(), 20.0, false)
        );
        let bevel = outline(CornerShape::BEVEL, 20.0, false);
        assert_eq!(bevel[0], Segment::Move(point(px(280.0), px(0.0))));
        assert_eq!(bevel[1], Segment::Line(point(px(300.0), px(20.0))));
        let notch = outline(CornerShape::NOTCH, 20.0, false);
        assert_eq!(notch[1], Segment::Line(point(px(280.0), px(20.0))));
        assert_eq!(notch[2], bevel[1]);
        assert_eq!(
            notch,
            outline(CornerShape::superellipse(-f32::MAX).unwrap(), 20.0, false)
        );
    }

    #[test]
    fn custom_curves_stay_inside_the_corner() {
        for k in [0.0001, -0.2, 0.5, 1.7, 2.0, -3.5, 7.5, 17.0, -23.0] {
            let path = outline(CornerShape::superellipse(k).unwrap(), 20.0, false);
            let mut last = (280.0, 0.0);
            for s in &path[1..=2 * STEPS] {
                let Segment::Cubic(points) = s else { panic!() };
                for p in points {
                    let (x, y) = (p.x.0, p.y.0);
                    assert!(
                        (last.0..=300.0).contains(&x) && (last.1..=20.0).contains(&y),
                        "{k}: {p:?}"
                    );
                    last = (x, y);
                }
            }
            assert_eq!(last, (300.0, 20.0));
        }
    }
}
