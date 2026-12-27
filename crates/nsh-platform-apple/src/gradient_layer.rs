//! The colors of the gradient layers that draw `backgroundImage` and
//! `maskImage` in the macOS and iOS backends.

use nsh_core::{
    Color, Gradient, Points, Size,
    geometry::{Percentage, Radians},
};
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_core_foundation::{CFRetained, CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSNumber};
use objc2_quartz_core::{CAGradientLayer, CALayer};

use crate::{canvas_colors::srgb, rgba};

/// Core Animation draws a gradient layer from this many colors, spread
/// evenly over the gradient's line however long it is.
const COLORS: CGFloat = 256.0;

/// The most pixels of a line's picture: a texture's longest side.
const MAX_PIXELS: CGFloat = 16_384.0;

/// Gives `g`, whose type and start and end points are `gradient`'s over a
/// box of `size`, its colors up to `reach` along the gradient's line.
///
/// [`COLORS`] colors smear a hard edge over the step from one to the next, and
/// lose what is narrower, such as the lines of a grid in a large box. A linear
/// gradient with such stops is a picture of its line instead, of `scale`
/// pixels per point, stretched over the box by a layer inside `g`.
pub fn set_colors(
    g: &CAGradientLayer,
    gradient: &Gradient,
    size: CGSize,
    reach: CGFloat,
    scale: CGFloat,
) {
    let box_size = Size::new(Points(size.width as f32), Points(size.height as f32));
    let stops = gradient.unrolled_stops(box_size, Percentage(reach as f32));
    // SAFETY: a getter; the layer is retained.
    let picture = unsafe { g.sublayers() }.and_then(|l| l.firstObject());
    if let Some(angle) = gradient.kind.linear_angle(box_size)
        && are_narrow(&stops)
        && stretch_picture(g, &stops, angle, size, scale, picture.as_deref())
    {
        g.setLocations(None);
        // SAFETY: no colors.
        unsafe { g.setColors(None) };
        return;
    }
    if let Some(picture) = picture {
        picture.removeFromSuperlayer();
    }
    // A transparent stop takes its neighbor's hue (as CSS's premultiplied
    // mixing does), so fades to transparent do not darken.
    let colors: Vec<Retained<AnyObject>> = (0..stops.len())
        .map(|i| {
            let c = stops[i].0;
            let c = if c.is_transparent() {
                let neighbor = stops[i + 1..]
                    .iter()
                    .chain(stops[..i].iter().rev())
                    .map(|(n, _)| *n)
                    .find(|n| !n.is_transparent());
                neighbor.map_or(c, |n| Color(n.0 & 0xffff_ff00))
            } else {
                c
            };
            // SAFETY: a CGColor, which `colors` takes; CF objects are
            // Objective-C objects.
            unsafe {
                Retained::from_raw(CFRetained::into_raw(srgb(c)).as_ptr().cast()).expect("color")
            }
        })
        .collect();
    let locations: Vec<Retained<NSNumber>> = stops
        .iter()
        .map(|(_, p)| NSNumber::new_f64(p.0 as f64))
        .collect();
    // SAFETY: an array of CGColors, as `colors` documents.
    unsafe { g.setColors(Some(&NSArray::from_retained_slice(&colors))) };
    g.setLocations(Some(&NSArray::from_retained_slice(&locations)));
}

/// Whether `stops` have a hard edge or a band that [`COLORS`] colors may miss:
/// two different colors less than two steps apart.
fn are_narrow(stops: &[(Color, Percentage)]) -> bool {
    stops
        .windows(2)
        .any(|s| s[0].0 != s[1].0 && (s[1].1.0 - s[0].1.0) as CGFloat * COLORS < 2.0)
}

/// Draws the linear gradient of `stops` at `angle` as a picture of its line in
/// `picture`, or in a new layer in `g`. `false` if there is no such picture.
fn stretch_picture(
    g: &CAGradientLayer,
    stops: &[(Color, Percentage)],
    angle: Radians,
    size: CGSize,
    scale: CGFloat,
    picture: Option<&CALayer>,
) -> bool {
    // Clockwise from up; `y` goes down.
    let (x, up) = (angle.0 as f64).sin_cos();
    let y = -up;
    let length = (size.width * x).abs() + (size.height * y).abs();
    let pixels = (length * scale).round().min(MAX_PIXELS) as u32;
    let Some(image) = rgba::premultiplied(pixels, 1, line(stops, pixels as usize)) else {
        return false;
    };
    let layer = picture.map_or_else(CALayer::new, Retained::from);
    // SAFETY: a CGImage is valid layer contents.
    unsafe { layer.setContents(Some(image.as_ref())) };
    // Along the line to its ends, and across it past the box's corners.
    layer.setBounds(CGRect::new(
        CGPoint::ZERO,
        CGSize::new(
            length,
            (size.width * y).abs() + (size.height * x).abs() + 2.0,
        ),
    ));
    layer.setPosition(CGPoint::new(size.width / 2.0, size.height / 2.0));
    layer.setAffineTransform(CGAffineTransform {
        a: x,
        b: y,
        c: -y,
        d: x,
        tx: 0.0,
        ty: 0.0,
    });
    if picture.is_none() {
        g.addSublayer(&layer);
    }
    g.setMasksToBounds(true);
    true
}

/// The premultiplied RGBA of `pixels` pixels along the line of a gradient of
/// `stops`, each the mean of the colors over it.
fn line(stops: &[(Color, Percentage)], pixels: usize) -> Vec<u8> {
    let color = |c: Color| {
        let (r, g, b, a) = c.to_f64();
        [r * a, g * a, b * a, a].map(|v| v * 255.0)
    };
    // The first color goes on to the start, the last one to the end.
    let first = stops.first().map(|s| (s.0, Percentage(0.0)));
    let last = stops.last().map(|s| (s.0, Percentage(1.0)));
    let mut stops = (first.iter().chain(stops).chain(&last))
        .map(|&(c, at)| (color(c), at.0 as f64 * pixels as f64));
    let mut sums = vec![[0.0; 4]; pixels];
    let Some(mut from) = stops.next() else {
        return vec![0; pixels * 4];
    };
    for to in stops {
        let end = to.1.min(pixels as f64);
        let mut at = from.1.max(0.0);
        while at < end {
            let pixel = at as usize;
            let next = end.min((pixel + 1) as f64);
            // The mean of an even change is its middle.
            let t = ((at + next) / 2.0 - from.1) / (to.1 - from.1);
            for (sum, (a, b)) in sums[pixel].iter_mut().zip(from.0.iter().zip(to.0)) {
                *sum += (a + (b - a) * t) * (next - at);
            }
            at = next;
        }
        from = to;
    }
    sums.as_flattened()
        .iter()
        .map(|c| c.round() as u8)
        .collect()
}

#[cfg(test)]
mod tests {
    use nsh_core::{
        ColorStop, GradientKind,
        geometry::{deg, percentage, px, size},
    };
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGBitmapContextGetData, CGColorSpace, CGImageAlphaInfo,
        CGImageByteOrderInfo, kCGColorSpaceSRGB,
    };

    use super::*;

    const RED: Color = Color(0xff00_00ff);
    const BLUE: Color = Color(0x0000_ffff);
    const CLEAR: Color = Color(0);

    fn linear(angle: f32, stops: &[(Color, f32)]) -> Gradient {
        Gradient {
            kind: GradientKind::Linear { angle: deg(angle) },
            stops: stops
                .iter()
                .map(|&(color, at)| ColorStop {
                    color,
                    position: Some(percentage(at).into()),
                })
                .collect(),
            repeating: false,
        }
    }

    /// Whether `g` has colors, and how many layers in it.
    fn made_of(g: &CAGradientLayer) -> (bool, usize) {
        // SAFETY: getters.
        unsafe { (g.colors().is_some(), g.sublayers().map_or(0, |l| l.count())) }
    }

    /// The pixels of `layer`, `width` × `height` large.
    fn drawn(layer: &CALayer, width: usize, height: usize) -> Vec<[u8; 4]> {
        // SAFETY: an RGBA context CoreGraphics allocates, read while it lives.
        unsafe {
            let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB)).unwrap();
            let context = CGBitmapContextCreate(
                std::ptr::null_mut(),
                width,
                height,
                8,
                width * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0,
            )
            .unwrap();
            layer.renderInContext(&context);
            let data = CGBitmapContextGetData(Some(&context)).cast::<[u8; 4]>();
            std::slice::from_raw_parts(data, width * height).to_vec()
        }
    }

    /// Lines of a point every 24 points, on a line of 1300 at two pixels per
    /// point.
    #[test]
    fn a_line_has_every_band_at_its_place() {
        let at = |color, at: f32| ColorStop {
            color,
            position: Some(px(at).into()),
        };
        let lines = Gradient {
            kind: GradientKind::Linear { angle: deg(90.0) },
            stops: vec![at(RED, 0.0), at(RED, 1.0), at(CLEAR, 1.0), at(CLEAR, 24.0)],
            repeating: true,
        };
        let stops = lines.unrolled_stops(size(px(1300.0), px(10.0)), percentage(1.0));
        for (x, pixel) in line(&stops, 2600).as_chunks::<4>().0.iter().enumerate() {
            let expected = if x % 48 < 2 { [255, 0, 0, 255] } else { [0; 4] };
            assert_eq!(*pixel, expected, "pixel {x}");
        }
    }

    #[test]
    fn a_pixel_of_a_line_is_the_mean_of_its_colors() {
        // The first and the last color go on to the ends.
        let stops = [(RED, percentage(0.25)), (CLEAR, percentage(0.25))];
        assert_eq!(line(&stops, 2), [128, 0, 0, 128, 0, 0, 0, 0]);
        let stops = [(RED, percentage(0.0)), (BLUE, percentage(1.0))];
        assert_eq!(line(&stops, 2), [191, 0, 64, 255, 64, 0, 191, 255]);
    }

    /// Red to blue, then red to nothing, with an edge between them.
    #[test]
    fn a_picture_goes_along_the_line_at_every_angle() {
        let (width, height) = (600.0, 400.0);
        let stops = [(RED, 0.0), (BLUE, 0.5), (RED, 0.5), (CLEAR, 1.0)];
        for angle in [0.0, 30.0, 90.0, 135.0, 180.0, 250.0, 270.0] {
            let g = CAGradientLayer::new();
            let size = CGSize::new(width, height);
            g.setFrame(CGRect::new(CGPoint::ZERO, size));
            set_colors(&g, &linear(angle, &stops), size, 1.0, 1.0);
            assert_eq!(made_of(&g), (false, 1));
            let (s, c) = (angle as f64).to_radians().sin_cos();
            let length = (width * s).abs() + (height * c).abs();
            let pixels = drawn(&g, width as usize, height as usize);
            for (i, pixel) in pixels.iter().enumerate() {
                // The first row is the layer's last: the context's y goes up.
                let x = (i % width as usize) as f64 + 0.5 - width / 2.0;
                let y = height / 2.0 - 0.5 - (i / width as usize) as f64;
                let t = 0.5 + (x * s - y * c) / length;
                if (t - 0.5).abs() * length < 1.5 {
                    continue;
                }
                let color = if t < 0.5 {
                    [1.0 - 2.0 * t, 0.0, 2.0 * t, 1.0]
                } else {
                    [2.0 - 2.0 * t, 0.0, 0.0, 2.0 - 2.0 * t]
                };
                for (drawn, color) in pixel.iter().zip(color) {
                    let apart = (*drawn as f64 - color * 255.0).abs();
                    assert!(apart <= 2.0, "{angle}: {pixel:?} at {x}, {y}");
                }
            }
        }
    }

    #[test]
    fn a_layer_goes_from_colors_to_a_picture_and_back() {
        let size = CGSize::new(1300.0, 650.0);
        let smooth = linear(90.0, &[(RED, 0.0), (BLUE, 1.0)]);
        let edge = linear(90.0, &[(RED, 0.5), (BLUE, 0.5)]);
        let g = CAGradientLayer::new();
        set_colors(&g, &smooth, size, 1.0, 2.0);
        assert_eq!(made_of(&g), (true, 0));
        for _ in 0..2 {
            set_colors(&g, &edge, size, 1.0, 2.0);
            assert_eq!(made_of(&g), (false, 1));
        }
        set_colors(&g, &smooth, size, 1.0, 2.0);
        assert_eq!(made_of(&g), (true, 0));
    }
}
