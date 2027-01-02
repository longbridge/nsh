//! How far a text's shadow reaches past its view, for the macOS and iOS
//! backends: the layer a text draws in is that much larger than its view,
//! as a shadow paints past its box unless the view clips.

use nsh_core::{AttributedText, Bounds, Points, ResolvedTextStyle};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_text::CTLine;

/// The most points a side grows to for a shadow. A layer holds at most 4096
/// pixels a side: past it, all of the text would be drawn at a lower
/// density to make room for the shadow.
const MAX_SIDE: CGFloat = 2048.0;

/// The box a text draws in, in its view's space (y down): `size`, the layer
/// it has without a shadow, and what its shadow reaches past it, in whole
/// points. `ink` is the size of its lines from the top left of `content`,
/// if known to be smaller than `content`, and `underlines` how low its
/// underlines reach when that is under the view (0: they do not).
pub fn shadowed_box(
    text: &AttributedText,
    content: Bounds<Points>,
    ink: Option<CGSize>,
    underlines: CGFloat,
    size: CGSize,
) -> CGRect {
    let plain = CGRect::new(CGPoint::new(0.0, 0.0), size);
    let Some(shadow) = text.shadow.filter(|s| s.color.0 & 0xff != 0) else {
        return plain;
    };
    // Glyphs lean and stand a little past their lines' boxes, more so in
    // lines shorter than the font.
    let (mut lean, mut rise) = (1.0f32, 1.0f32);
    for span in &text.spans {
        lean = lean.max(span.style.font_size.0 * 0.2);
        rise = rise.max(glyph_rise(&span.style));
    }
    // Core Graphics' blur ends at its radius, in whole pixels.
    let blur = shadow.radius.0.max(0.0) + 1.0;
    let (x, y) = (
        (content.origin.x.0 + shadow.offset_x.0) as CGFloat,
        (content.origin.y.0 + shadow.offset_y.0) as CGFloat,
    );
    let ink = ink.unwrap_or(CGSize::new(
        content.size.width.0 as CGFloat,
        content.size.height.0 as CGFloat,
    ));
    let (across, down) = (CGFloat::from(lean + blur), CGFloat::from(rise + blur));
    let (left, right) = side(x - across, x + ink.width + across, size.width);
    let low = (y + ink.height + down).max(underlines + CGFloat::from(shadow.offset_y.0 + blur));
    let (top, bottom) = side(y - down, low, size.height);
    CGRect::new(
        CGPoint::new(left, top),
        CGSize::new(right - left, bottom - top),
    )
}

/// How far the glyphs of `style` may stand past the top and bottom of a line
/// that is shorter than their font, zero or less when it is not.
pub fn glyph_rise(style: &ResolvedTextStyle) -> f32 {
    let (font, line) = (style.font_size.0, style.line_height.0);
    if line > 0.0 {
        (font * 1.4 - line) / 2.0
    } else {
        0.0
    }
}

/// `0..size` grown to take in `from..to`, by whole points.
fn side(from: CGFloat, to: CGFloat, size: CGFloat) -> (CGFloat, CGFloat) {
    let start = from.floor().min(0.0);
    let end = if to > size { to.ceil() } else { size };
    if (end - start).is_finite() && end - start <= MAX_SIDE {
        (start, end)
    } else {
        (0.0, size)
    }
}

/// Where the glyphs of `lines` (each a CoreText line and its baseline's
/// origin, y up from the bottom of their box `content`) may show in a layer
/// that is `plain` large without their shadow: what passes it shows nothing,
/// and casts nothing in the larger one. `None` when none does.
pub fn glyph_clip<L>(
    content: Bounds<Points>,
    lines: &[L],
    line: impl Fn(&L) -> (&CTLine, CGPoint),
    plain: CGSize,
) -> Option<CGRect> {
    /// A box is rounded to pixels around its lines.
    const ROUNDING: CGFloat = 1.0;
    let (x, y) = (content.origin.x.0 as CGFloat, content.origin.y.0 as CGFloat);
    let right = x + content.size.width.0 as CGFloat;
    let bottom = y + content.size.height.0 as CGFloat;
    let past = |bottom: CGFloat| bottom > plain.height + ROUNDING;
    let passes = x < 0.0
        || y < 0.0
        || right > plain.width + ROUNDING
        || past(bottom)
        // CoreText leaves out the lines its box has no room for, but not a
        // first one.
        || matches!(lines, [only] if {
            let (line, origin) = line(only);
            let mut descent = 0.0;
            // SAFETY: a valid line and out pointer.
            unsafe {
                line.typographic_bounds(
                    std::ptr::null_mut(),
                    &mut descent,
                    std::ptr::null_mut(),
                );
            }
            past(bottom - origin.y + descent)
        });
    passes.then(|| CGRect::new(CGPoint::new(0.0, 0.0), plain))
}

/// `rect`, in the view's space, in the one CoreText draws the lines of
/// `content` in (y up from its bottom left).
pub fn in_text_space(rect: CGRect, content: Bounds<Points>) -> CGRect {
    let bottom = (content.origin.y.0 + content.size.height.0) as CGFloat;
    CGRect::new(
        CGPoint::new(
            rect.origin.x - content.origin.x.0 as CGFloat,
            bottom - rect.origin.y - rect.size.height,
        ),
        rect.size,
    )
}

/// The anchor point that keeps a layer of `bounds` where its space's origin
/// is: one that reaches past its view's top left stays at the view's.
pub fn origin_anchor(bounds: CGRect) -> CGPoint {
    let part = |origin: CGFloat, size: CGFloat| {
        if origin < 0.0 && size > 0.0 {
            -origin / size
        } else {
            0.0
        }
    };
    CGPoint::new(
        part(bounds.origin.x, bounds.size.width),
        part(bounds.origin.y, bounds.size.height),
    )
}

#[cfg(test)]
mod tests {
    use nsh_core::{Color, Point, Size, TextShadow};

    use super::*;

    fn boxed(shadow: Option<(f32, f32, f32)>, pad: f32, size: (f64, f64)) -> [f64; 4] {
        let mut text = AttributedText {
            shadow: shadow.map(|(x, y, radius)| TextShadow {
                color: Color(0x0000_00ff),
                offset_x: Points(x),
                offset_y: Points(y),
                radius: Points(radius),
            }),
            ..AttributedText::default()
        };
        text.push(
            "Label",
            ResolvedTextStyle {
                font_size: Points(15.0),
                line_height: Points(21.0),
                ..ResolvedTextStyle::default()
            },
        );
        let content = Bounds::new(
            Point::new(Points(pad), Points(pad)),
            Size::new(
                Points(size.0 as f32 - 2.0 * pad),
                Points(size.1 as f32 - 2.0 * pad),
            ),
        );
        let r = shadowed_box(&text, content, None, 0.0, CGSize::new(size.0, size.1));
        [r.origin.x, r.origin.y, r.size.width, r.size.height]
    }

    #[test]
    fn a_box_grows_only_where_the_shadow_passes_it() {
        let size = (100.0, 21.0);
        assert_eq!(boxed(None, 0.0, size), [0.0, 0.0, 100.0, 21.0]);
        // 3 points of lean, 1 of rise and 9 of blur.
        assert_eq!(
            boxed(Some((0.0, 4.0, 8.0)), 0.0, size),
            [-12.0, -6.0, 124.0, 41.0]
        );
        // A hard one to the right and down passes nothing on the left.
        assert_eq!(
            boxed(Some((20.0, 20.0, 0.0)), 0.0, size),
            [0.0, 0.0, 124.0, 43.0]
        );
        // Room enough in the view's own padding.
        assert_eq!(
            boxed(Some((0.0, 4.0, 8.0)), 16.0, (200.0, 60.0)),
            [0.0, 0.0, 200.0, 60.0]
        );
        // No room in a layer's pixels: as without a shadow on that side.
        assert_eq!(
            boxed(Some((0.0, 4.0, 8.0)), 0.0, (300.0, 2040.0)),
            [-12.0, 0.0, 324.0, 2040.0]
        );
    }

    #[test]
    fn the_anchor_is_the_space_s_origin() {
        let bounds = CGRect::new(CGPoint::new(-12.0, -6.0), CGSize::new(124.0, 48.0));
        let anchor = origin_anchor(bounds);
        assert!((bounds.origin.x + anchor.x * bounds.size.width).abs() < 1e-9);
        assert!((bounds.origin.y + anchor.y * bounds.size.height).abs() < 1e-9);
        assert_eq!(
            origin_anchor(CGRect::new(CGPoint::ZERO, CGSize::new(10.0, 10.0))),
            CGPoint::ZERO
        );
    }
}
