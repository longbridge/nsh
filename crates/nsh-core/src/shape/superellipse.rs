//! CSS Borders 4 corner shapes. The parameter K is the base-two logarithm
//! of the power, not the power itself. A negative K reflects the positive
//! curve across the bevel, so a scoop mirrors a circular corner.

use ordered_float::OrderedFloat;

use super::Segment;
use crate::geometry::{Point, Points};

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

    /// The radius that keeps a circular corner's diagonal intersection
    /// before fitting to the box. A square cannot cut into a nonzero radius.
    /// Returns `None` for negative, non-finite or unrepresentable lengths.
    pub fn compensated_radius(self, radius: Points) -> Option<Points> {
        if !radius.0.is_finite() || radius < Points::ZERO {
            return None;
        }
        if radius == Points::ZERO || self.is_round() {
            return Some(radius);
        }
        let k = f64::from(self.exponent());
        let power = -std::f64::consts::LN_2 * (-k.abs()).exp2();
        // exp_m1 avoids subtracting nearly equal numbers for large K.
        let cut = if k < 0.0 {
            power.exp()
        } else {
            -power.exp_m1()
        };
        let result = (f64::from(radius.0) * (1.0 - std::f64::consts::FRAC_1_SQRT_2) / cut) as f32;
        (result.is_finite() && result >= 0.0).then_some(Points(result))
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
                k => Self::superellipse(crate::calc::number(k)?)?,
            },
        })
    }
}

// Sample only the octant between the edge and the diagonal. Its slope
// never exceeds one. Mirror it for the other octant and share the knots
// between all four corners; no allocation or recursion in a paint pass.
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

    fn outline(shape: CornerShape, radius: f32, reverse: bool) -> Vec<Segment> {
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
            shape,
            reverse,
            &mut |s| result.push(s),
        );
        result
    }

    #[test]
    fn compensated_corners_keep_the_diagonal() {
        let r = px(60.0);
        let cut = 60.0 * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
        assert_eq!(CornerShape::ROUND.compensated_radius(r), Some(r));
        assert_eq!(CornerShape::SQUARE.compensated_radius(r), None);
        assert_eq!(
            CornerShape::SQUARE.compensated_radius(px(0.0)),
            Some(px(0.0))
        );
        assert!(CornerShape::superellipse(f32::NAN).is_none());
        assert!(
            (CornerShape::SQUIRCLE.compensated_radius(r).unwrap().0 - 110.453_78).abs() < 0.001
        );
        for k in [-2.0, -1.0, -0.5, 0.5, 1.7, 2.0] {
            let shape = CornerShape::superellipse(k).unwrap();
            let radius = shape.compensated_radius(r).unwrap();
            for reverse in [false, true] {
                let path = outline(shape, radius.0, reverse);
                let Segment::Cubic([_, _, mid]) = path[STEPS] else {
                    panic!()
                };
                let x = if reverse { mid.x.0 } else { 300.0 - mid.x.0 };
                assert!(
                    (x - cut).abs() < 0.001 && (mid.y.0 - cut).abs() < 0.001,
                    "{k}"
                );
                assert_eq!(path.last(), Some(&Segment::Close));
            }
        }
    }

    #[test]
    fn straight_edges_and_limits() {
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
