//! The colors of the gradient layers that draw `backgroundImage` and
//! `maskImage` in the macOS and iOS backends.

use std::{cell::RefCell, ffi::c_void, ptr::NonNull};

use nsh_core::{
    Color, Gradient, Points, Size,
    geometry::{Percentage, Radians},
};
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_core_foundation::{
    CFDictionary, CFRetained, CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapInfo, CGColor, CGColorBufferFormat, CGColorConversionInfo, CGColorRenderingIntent,
    CGColorSpace, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo, CGImageComponentInfo,
    kCGColorSpaceSRGB,
};
use objc2_foundation::{NSArray, NSNumber};
use objc2_quartz_core::{CAGradientLayer, CALayer};

use crate::{canvas_colors::srgb, generations::Generations, rgba};

/// Core Animation draws a gradient layer from this many colors, spread
/// evenly over the gradient's line however long it is.
const COLORS: CGFloat = 256.0;

/// The most pixels of a line's picture: a texture's longest side.
const MAX_PIXELS: CGFloat = 16_384.0;

type Stop = (Color, Percentage);

/// Gives `g`, whose type and start and end points are `gradient`'s over a
/// box of `size`, its colors up to `reach` along the gradient's line.
///
/// [`COLORS`] colors smear a hard edge over the step from one to the next, and
/// lose what is narrower, such as the lines of a grid in a large box. So a
/// linear gradient with one such edge has them all around it, and one with
/// more is a picture of its line, for `scale` pixels per point, which `g`
/// stretches over the box, or a layer inside `g` where the line does not go
/// straight across. A line so short that each of its pixels has two colors
/// keeps them: they draw it as well, and better once its box zooms in.
pub fn set_colors(
    g: &CAGradientLayer,
    gradient: &Gradient,
    size: CGSize,
    reach: CGFloat,
    scale: CGFloat,
) {
    let box_size = Size::new(size.width, size.height).map(|side| Points(side.max(1.0) as f32));
    let stops = gradient.unrolled_stops(box_size, Percentage(reach as f32));
    // SAFETY: a getter; the layer is retained.
    let picture = unsafe { g.sublayers() }.and_then(|l| l.firstObject());
    let angle = are_narrow(&stops).then(|| gradient.kind.linear_angle(box_size));
    let line = angle.flatten().map(|a| Line::new(a, size, scale));
    match (line, only_change(&stops)) {
        (Some(line), Some(edge)) => draw_edge(g, edge, &line),
        (Some(line), None) if line.pixels > COLORS => {
            let pixels = picture_pixels(gradient, &stops, line.pixels);
            return draw_picture(g, &stops, &line, pixels, picture);
        }
        _ => draw_colors(g, &stops),
    }
    if let Some(picture) = picture {
        picture.removeFromSuperlayer();
    }
    clear_contents(g);
}

/// Takes the picture out of `g`, if `g` has one itself.
fn clear_contents(g: &CAGradientLayer) {
    // SAFETY: a getter, and no contents.
    unsafe {
        if g.contents().is_some() {
            g.setContents(None);
        }
    }
}

/// Whether `stops` have a hard edge or a band that [`COLORS`] colors may miss:
/// two different colors less than two steps apart.
fn are_narrow(stops: &[Stop]) -> bool {
    stops
        .windows(2)
        .any(|s| s[0].0 != s[1].0 && (s[1].1.0 - s[0].1.0) as CGFloat * COLORS < 2.0)
}

/// The two of `stops` between which the color changes, if it does once.
fn only_change(stops: &[Stop]) -> Option<[Stop; 2]> {
    let mut changes = stops.array_windows().filter(|[a, b]| a.0 != b.0);
    changes.next().filter(|_| changes.next().is_none()).copied()
}

fn draw_colors(g: &CAGradientLayer, stops: &[Stop]) {
    let colors: Vec<Retained<AnyObject>> = (0..stops.len())
        .map(|i| {
            let near = stops[i + 1..].iter().chain(stops[..i].iter().rev());
            color(stops[i].0, near.map(|s| s.0))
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

/// The color of a stop as [`CAGradientLayer::colors`] takes it. A transparent
/// one takes the hue of the nearest of `neighbors` (as CSS's premultiplied
/// mixing does), so fades to transparent do not darken.
fn color(c: Color, neighbors: impl IntoIterator<Item = Color>) -> Retained<AnyObject> {
    let c = if c.is_transparent() {
        let neighbor = neighbors.into_iter().find(|n| !n.is_transparent());
        neighbor.map_or(c, |n| Color(n.0 & 0xffff_ff00))
    } else {
        c
    };
    // SAFETY: CF objects are Objective-C objects.
    unsafe { Retained::from_raw(CFRetained::into_raw(srgb(c)).as_ptr().cast()).expect("color") }
}

thread_local! {
    /// The locations of a single change of color, made once. No stop has them:
    /// those are `f32`s.
    static EDGE: Retained<NSArray<NSNumber>> =
        NSArray::from_retained_slice(&[1.0 / 3.0, 2.0 / 3.0].map(NSNumber::new_f64));
}

/// Draws the change from one color to another in the middle third of `g`,
/// whose ends move there from those of `line`. A gradient layer goes on past
/// its ends in the colors it has there.
fn draw_edge(g: &CAGradientLayer, [from, to]: [Stop; 2], line: &Line) {
    let (first, last) = (from.1.0 as CGFloat, to.1.0 as CGFloat);
    // A hard edge changes over a pixel, which smooths a slanted one, or over
    // less where [`COLORS`] colors along the line would.
    let width = (last - first).max(1.0 / line.pixels.max(COLORS));
    let middle = (first + last) / 2.0;
    let (start, end) = (g.startPoint(), g.endPoint());
    let at = |t: CGFloat| {
        CGPoint::new(
            start.x + (end.x - start.x) * t,
            start.y + (end.y - start.y) * t,
        )
    };
    g.setStartPoint(at(middle - 1.5 * width));
    g.setEndPoint(at(middle + 1.5 * width));
    let colors = [color(from.0, [to.0]), color(to.0, [from.0])];
    // SAFETY: an array of CGColors, as `colors` documents.
    unsafe { g.setColors(Some(&NSArray::from_retained_slice(&colors))) };
    EDGE.with(|edge| g.setLocations(Some(edge)));
}

/// Whether [`set_colors`] drew the only change of color in `g`, whose ends are
/// then around it.
pub fn is_edge(g: &CAGradientLayer) -> bool {
    EDGE.with(|edge| g.locations().is_some_and(|l| l == *edge))
}

/// The line of a linear gradient over a box of `size`.
struct Line {
    /// Its direction; `y` goes down.
    direction: CGPoint,
    /// Those it has on the screen, or two for each of a short one.
    pixels: CGFloat,
    size: CGSize,
}

impl Line {
    fn new(angle: Radians, size: CGSize, scale: CGFloat) -> Line {
        // Clockwise from up.
        let (x, up) = (angle.0 as f64).sin_cos();
        let direction = CGPoint::new(x, -up);
        let length = placed(direction, size).0.size.width;
        let pixels = match (length * scale).round() {
            // Two for each of a short line, whose mean the layer draws, so that
            // [`COLORS`] would look no better once its box zooms in or shrinks.
            pixels if pixels <= COLORS => 2.0 * pixels,
            pixels => pixels.min(MAX_PIXELS),
        };
        Line {
            direction,
            pixels,
            size,
        }
    }
}

/// Draws the gradient of `stops` along `line` as a picture of the line with
/// `pixels` pixels: as the contents of `g` where the line goes straight across,
/// which cost a layer less, else in `picture` or in a new layer in `g`.
fn draw_picture(
    g: &CAGradientLayer,
    stops: &[Stop],
    line: &Line,
    pixels: u32,
    picture: Option<Retained<CALayer>>,
) {
    let CGPoint { x, y } = line.direction;
    let image = |is_back| PICTURES.with_borrow_mut(|p| p.get(stops, pixels, is_back));
    if y.abs() < 1e-6 {
        if let Some(picture) = picture {
            picture.removeFromSuperlayer();
        }
        let image = image(x < 0.0);
        // SAFETY: getters, no colors, and a CGImage, which is valid layer
        // contents. The layer draws them only where it has no colors.
        unsafe {
            if g.contents().is_none() {
                g.setLocations(None);
                g.setColors(None);
            }
            g.setContents(image.as_ref().map(|i| i.as_ref()));
        }
        return;
    }
    clear_contents(g);
    let turn = CGAffineTransform {
        a: x,
        b: y,
        c: -y,
        d: x,
        tx: 0.0,
        ty: 0.0,
    };
    // Another one for another angle: one that turns there in a transition does
    // not cover the box on the way.
    let picture = picture.filter(|p| p.affineTransform() == turn);
    let layer = picture.unwrap_or_else(|| {
        let layer = CALayer::new();
        layer.setAffineTransform(turn);
        g.setMasksToBounds(true);
        g.setLocations(None);
        // SAFETY: a layer that is nowhere else, and no colors.
        unsafe {
            g.setSublayers(Some(&NSArray::from_slice(&[&*layer])));
            g.setColors(None);
        }
        layer
    });
    let image = image(false);
    // SAFETY: a CGImage is valid layer contents.
    unsafe { layer.setContents(image.as_ref().map(|i| i.as_ref())) };
    let (bounds, position) = placed(line.direction, line.size);
    layer.setBounds(bounds);
    layer.setPosition(position);
}

/// How many pixels the picture of `gradient`, whose line has `pixels` on the
/// screen, has: as many where a band is so narrow that its place among them
/// shows, or a stop is in points. Those are often on the edge of a pixel, which
/// other pixels blur, and move along the line in every resize. Else a few more,
/// up to twice as many, so that a box keeps its picture while it is resized:
/// a new one takes longer to commit than the colors of a gradient layer.
fn picture_pixels(gradient: &Gradient, stops: &[Stop], pixels: CGFloat) -> u32 {
    let is_narrow = |s: &[Stop]| {
        let width = (s[1].1.0 - s[0].1.0) as CGFloat * pixels;
        width > 0.0 && width < 8.0
    };
    let is_exact = gradient.has_lengths() || stops.windows(2).any(is_narrow);
    match pixels as u32 {
        pixels if is_exact => pixels,
        pixels @ ..=2048 => pixels.next_power_of_two(),
        pixels => pixels.next_multiple_of(2048),
    }
}

thread_local! {
    static PICTURES: RefCell<Pictures> = RefCell::new(Pictures {
        last: Generations::default(),
        colors: SpaceColors::new(screen_space()),
    });
}

/// The stops of a picture, by color and place, its pixels, and whether it goes
/// back from the last stop to the first.
type PictureKey = (Vec<(u32, u32)>, u32, bool);

/// The last pictures of lines. Core Animation copies each one as it commits
/// it, at a higher cost than that of a gradient layer, so layers with the same
/// gradient share one, as the rows of a list have it.
struct Pictures {
    last: Generations<PictureKey, Option<CFRetained<CGImage>>, 8>,
    colors: SpaceColors,
}

impl Pictures {
    /// The picture of `stops` along a line of `pixels` pixels, from its last one
    /// if it `is_back`.
    fn get(&mut self, stops: &[Stop], pixels: u32, is_back: bool) -> Option<CFRetained<CGImage>> {
        let Pictures { last, colors } = self;
        let key = stops.iter().map(|(c, at)| (c.0, at.0.to_bits())).collect();
        last.get_or_insert_with((key, pixels, is_back), || {
            let mut line = colors_along(&colors.premultiplied(stops), pixels as usize);
            if is_back {
                line.as_chunks_mut::<4>().0.reverse();
            }
            // Core Animation commits a picture that almost fills a page of
            // memory at a fifth more than one of two rows, which does not.
            let rows = if (3072..4096).contains(&pixels) { 2 } else { 1 };
            if rows == 2 {
                line.extend_from_within(..);
            }
            rgba::premultiplied(pixels, rows, line, &colors.space)
        })
    }
}

/// The colors of stops in the color space of every picture.
struct SpaceColors {
    space: CFRetained<CGColorSpace>,
    matching: Matching,
    /// The last ones matched: a frame of a resize has none that are new.
    last: Generations<u32, [f32; 4], 256>,
}

/// How a color gets from sRGB to another space.
enum Matching {
    /// That space is sRGB.
    Same,
    /// All new colors in one call, at a tenth of the cost of one after another.
    AtOnce(ConvertData, CFRetained<CGColorConversionInfo>),
    /// Before macOS 15, which has no such call.
    OneByOne,
}

/// `CGColorConversionInfoConvertData`.
type ConvertData = unsafe extern "C-unwind" fn(
    &CGColorConversionInfo,
    usize,
    usize,
    NonNull<c_void>,
    CGColorBufferFormat,
    NonNull<c_void>,
    CGColorBufferFormat,
    Option<&CFDictionary>,
) -> bool;

fn convert_data() -> Option<ConvertData> {
    // SAFETY: `dlsym` with `RTLD_DEFAULT` and a NUL-terminated name only looks
    // the symbol up, which is the function of this signature.
    unsafe {
        let name = c"CGColorConversionInfoConvertData";
        std::mem::transmute(libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()))
    }
}

impl SpaceColors {
    fn new(space: CFRetained<CGColorSpace>) -> Self {
        // SAFETY: a constant of Core Graphics.
        let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
        let matching = if srgb.as_ref() == Some(&space) {
            Matching::Same
        } else {
            let info = || CGColorConversionInfo::new(srgb.as_deref(), Some(&space));
            match convert_data().and_then(|convert| Some((convert, info()?))) {
                Some((convert, info)) => Matching::AtOnce(convert, info),
                None => Matching::OneByOne,
            }
        };
        SpaceColors {
            space,
            matching,
            last: Generations::default(),
        }
    }

    /// `stops` with their colors in the space, premultiplied, up to 255.
    fn premultiplied(&mut self, stops: &[Stop]) -> Vec<([f32; 4], Percentage)> {
        let SpaceColors {
            space,
            matching,
            last,
        } = self;
        if let Matching::AtOnce(convert, info) = matching {
            let mut new: Vec<_> = (stops.iter().map(|s| s.0))
                .filter(|c| !last.contains(&c.0))
                .collect();
            new.sort_unstable_by_key(|c| c.0);
            new.dedup();
            for (c, matched) in new.iter().zip(all_matched(&new, *convert, info)) {
                last.get_or_insert_with(c.0, || matched);
            }
        }
        let color = |&(c, at): &Stop| {
            let [r, g, b, a] = match matching {
                Matching::Same => components(c),
                _ => last.get_or_insert_with(c.0, || matched(c, space)),
            };
            ([r * a, g * a, b * a, a].map(|v| v * 255.0), at)
        };
        stops.iter().map(color).collect()
    }
}

/// The color space Core Animation converts a picture to as it commits it,
/// which is most of its cost: the screen's on macOS, sRGB on iOS. A picture for
/// another screen is converted as any other image is. Tests have sRGB on every
/// screen.
fn screen_space() -> CFRetained<CGColorSpace> {
    #[cfg(all(target_os = "macos", not(test)))]
    if let Some(space) = objc2::MainThreadMarker::new()
        .and_then(objc2_app_kit::NSScreen::mainScreen)
        .and_then(|screen| screen.colorSpace()?.CGColorSpace())
        .filter(|space| {
            let model = CGColorSpace::model(Some(space));
            model == objc2_core_graphics::CGColorSpaceModel::RGB
        })
    {
        return space.into();
    }
    // SAFETY: a constant of Core Graphics.
    CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).expect("sRGB")
}

/// `color` in sRGB.
fn components(color: Color) -> [f32; 4] {
    <[f64; 4]>::from(color.to_f64()).map(|v| v as f32)
}

/// `colors` in the color space `info` converts them to.
fn all_matched(
    colors: &[Color],
    convert: ConvertData,
    info: &CGColorConversionInfo,
) -> Vec<[f32; 4]> {
    let source: Vec<_> = colors.iter().map(|&c| components(c)).collect();
    let mut colors = source.clone();
    if source.is_empty() {
        return colors;
    }
    let format = CGColorBufferFormat {
        version: 0,
        bitmapInfo: CGBitmapInfo(
            CGImageAlphaInfo::Last.0
                | CGImageByteOrderInfo::Order32Little.0
                | CGImageComponentInfo::Float.0,
        ),
        bitsPerComponent: 32,
        bitsPerPixel: 128,
        bytesPerRow: size_of_val(&source[..]),
    };
    let from = NonNull::from(&source[..]).cast();
    let to = NonNull::from(&mut colors[..]).cast();
    // SAFETY: two rows of as many pixels in this format, and no options.
    unsafe { convert(info, source.len(), 1, to, format, from, format, None) };
    colors
}

/// `color` in the RGB color space `space`.
fn matched(color: Color, space: &CGColorSpace) -> [f32; 4] {
    let intent = CGColorRenderingIntent::RenderingIntentDefault;
    let color = srgb(color);
    // SAFETY: there are no options.
    let color = unsafe {
        CGColor::new_copy_by_matching_to_color_space(Some(space), intent, Some(&color), None)
    }
    .expect("a color in an RGB space");
    // SAFETY: a color in an RGB space has three components and its opacity,
    // which live as long as it does.
    let components = unsafe { *CGColor::components(Some(&color)).cast::<[CGFloat; 4]>() };
    components.map(|v| v as f32)
}

/// The layer in `g` with the picture of its line, if [`set_colors`] made one
/// (contents of `g` itself need no moving, as they fill its bounds),
/// and the bounds and the position it has in a box of `size`.
pub fn picture(g: &CAGradientLayer, size: CGSize) -> Option<(Retained<CALayer>, CGRect, CGPoint)> {
    // SAFETY: a getter; the layer is retained.
    let picture = unsafe { g.sublayers() }?.firstObject()?;
    let turn = picture.affineTransform();
    let (bounds, position) = placed(CGPoint::new(turn.a, turn.b), size);
    Some((picture, bounds, position))
}

/// The bounds and the position of the picture of a line in `direction` over a
/// box of `size`: as long as the line, and across it as wide as the box. Both
/// change evenly with the size, so a picture that moves from one box to another
/// is in its place over every box between them.
fn placed(direction: CGPoint, size: CGSize) -> (CGRect, CGPoint) {
    let CGPoint { x, y } = direction;
    let along = (size.width * x).abs() + (size.height * y).abs();
    let across = (size.width * y).abs() + (size.height * x).abs();
    (
        CGRect::new(CGPoint::ZERO, CGSize::new(along, across)),
        CGPoint::new(size.width / 2.0, size.height / 2.0),
    )
}

/// The bytes of `pixels` pixels along the line of a gradient of `stops`, whose
/// colors are [`premultiplied`], each the mean of the colors over it.
fn colors_along(stops: &[([f32; 4], Percentage)], pixels: usize) -> Vec<u8> {
    let bytes = |c: [f32; 4]| c.map(|v| (v + 0.5) as u8);
    // The first color goes on to the start, the last one to the end.
    let first = stops.first().map(|s| (s.0, Percentage(0.0)));
    let last = stops.last().map(|s| (s.0, Percentage(1.0)));
    let mut stops =
        (first.iter().chain(stops).chain(&last)).map(|&(c, at)| (c, at.0 * pixels as f32));
    let mut line = vec![[0; 4]; pixels];
    let Some(mut from) = stops.next() else {
        return line.into_flattened();
    };
    // The part so far of the pixel that a stop is in.
    let mut sum = [0.0; 4];
    for to in stops {
        let slope: [f32; 4] = std::array::from_fn(|i| (to.0[i] - from.0[i]) / (to.1 - from.1));
        let color =
            |at: f32| -> [f32; 4] { std::array::from_fn(|i| from.0[i] + slope[i] * (at - from.1)) };
        let end = to.1.min(pixels as f32);
        let mut at = from.1.max(0.0);
        while at < end {
            let pixel = at as usize;
            // The mean of an even change is its middle.
            if at == pixel as f32 && end as usize > pixel {
                let whole = &mut line[pixel..end as usize];
                if from.0 == to.0 {
                    whole.fill(bytes(from.0));
                } else {
                    // In 16 bits after the point.
                    let fixed = |v: f32| (v * 65536.0) as i32;
                    let start = color(at + 0.5).map(|v| fixed(v + 0.5));
                    let step = slope.map(fixed);
                    let mut at = start;
                    // Four pixels at once, which the compiler makes vectors of.
                    let (fours, rest) = whole.as_chunks_mut::<4>();
                    for four in fours {
                        let sums: [i32; 16] =
                            std::array::from_fn(|i| at[i % 4] + step[i % 4] * (i / 4) as i32);
                        let bytes = sums.map(|v| (v >> 16) as u8);
                        *four = std::array::from_fn(|p| std::array::from_fn(|c| bytes[p * 4 + c]));
                        at = std::array::from_fn(|c| at[c] + 4 * step[c]);
                    }
                    for (i, out) in rest.iter_mut().enumerate() {
                        *out = std::array::from_fn(|c| ((at[c] + step[c] * i as i32) >> 16) as u8);
                    }
                }
                at = (end as usize) as f32;
            } else {
                let next = end.min((pixel + 1) as f32);
                let color = color((at + next) / 2.0);
                for (sum, c) in sum.iter_mut().zip(color) {
                    *sum += c * (next - at);
                }
                if next == (pixel + 1) as f32 {
                    line[pixel] = bytes(sum);
                    sum = [0.0; 4];
                }
                at = next;
            }
        }
        from = to;
    }
    line.into_flattened()
}

#[cfg(test)]
mod tests {
    use nsh_core::{
        ColorStop, GradientKind,
        geometry::{deg, percentage, px, size},
    };
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGBitmapContextGetData, CGImageAlphaInfo, CGImageByteOrderInfo,
        kCGColorSpaceDisplayP3,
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

    /// A stop in points.
    fn at(color: Color, at: f32) -> ColorStop {
        ColorStop {
            color,
            position: Some(px(at).into()),
        }
    }

    /// The bytes of the line of `stops` in sRGB.
    fn line(stops: &[Stop], pixels: usize) -> Vec<u8> {
        colors_along(
            &SpaceColors::new(screen_space()).premultiplied(stops),
            pixels,
        )
    }

    #[derive(Debug, PartialEq)]
    enum Drawn {
        Colors,
        Contents,
        Layer,
    }

    /// What draws `g`, which has nothing else.
    fn made_of(g: &CAGradientLayer) -> Drawn {
        // SAFETY: getters.
        let (colors, contents, layers) = unsafe {
            let layers = g.sublayers().map_or(0, |l| l.count());
            (g.colors().is_some(), g.contents().is_some(), layers)
        };
        match (colors, contents, layers) {
            (true, false, 0) => Drawn::Colors,
            (false, true, 0) => Drawn::Contents,
            (false, false, 1) => Drawn::Layer,
            other => panic!("{other:?}"),
        }
    }

    /// The picture that is the contents of `g`.
    fn contents(g: &CAGradientLayer) -> Retained<AnyObject> {
        assert_eq!(made_of(g), Drawn::Contents);
        // SAFETY: a getter.
        unsafe { g.contents() }.unwrap()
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

    #[test]
    fn a_color_is_matched_to_the_space_of_a_picture() {
        // SAFETY: a constant of Core Graphics.
        let p3 = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceDisplayP3 })).unwrap();
        let red = Color(0xff00_0080);
        let stops = [(red, percentage(0.0)), (BLUE, percentage(1.0))];
        let bytes = |colors: &mut SpaceColors| {
            let [red, blue] = colors.premultiplied(&stops).try_into().unwrap();
            [red.0, blue.0].map(|c| c.map(f32::round))
        };
        let mut colors = SpaceColors::new(screen_space());
        assert!(matches!(colors.matching, Matching::Same));
        let blue = [0.0, 0.0, 255.0, 255.0];
        assert_eq!(bytes(&mut colors), [[128.0, 0.0, 0.0, 128.0], blue]);
        // Red is 234, 51, 35 there, and blue 0, 0, 245.
        let in_p3 = [[117.0, 26.0, 18.0, 128.0], [0.0, 0.0, 245.0, 255.0]];
        let mut colors = SpaceColors::new(p3.clone());
        assert_eq!(bytes(&mut colors), in_p3);
        let mut colors = SpaceColors {
            matching: Matching::OneByOne,
            ..SpaceColors::new(p3)
        };
        assert_eq!(bytes(&mut colors), in_p3);
    }

    /// Core Animation copies it once then.
    #[test]
    fn layers_with_the_same_gradient_share_its_picture() {
        let bands = linear(90.0, &[(RED, 0.5), (BLUE, 0.5), (BLUE, 0.6), (RED, 0.6)]);
        let shown = |g: &CAGradientLayer, width, height| {
            let size = CGSize::new(width, height);
            set_colors(g, &bands, size, 1.0, 2.0);
            Retained::as_ptr(&contents(g))
        };
        let [first, second] = [CAGradientLayer::new(), CAGradientLayer::new()];
        let image = shown(&first, 240.0, 40.0);
        assert_eq!(shown(&second, 240.0, 40.0), image);
        assert_eq!(shown(&second, 240.0, 60.0), image, "across the line");
        assert_eq!(shown(&second, 250.0, 60.0), image, "a little along it");
        assert_ne!(shown(&second, 300.0, 60.0), image, "along the line");
    }

    /// The columns and the rows of a picture.
    fn pixels_of(image: &AnyObject) -> (usize, usize) {
        // SAFETY: a CGImage, as the contents of these layers are.
        let image = unsafe { &*std::ptr::from_ref(image).cast::<CGImage>() };
        (CGImage::width(Some(image)), CGImage::height(Some(image)))
    }

    /// Else the lines would be of uneven widths, and the stripes, which are on
    /// whole pixels, blurred at their edges.
    #[test]
    fn a_picture_of_lines_or_of_stripes_in_points_has_the_pixels_of_the_screen() {
        let lines = linear(
            90.0,
            &[(RED, 0.5), (BLUE, 0.5), (BLUE, 0.501), (RED, 0.501)],
        );
        let stripes = Gradient {
            stops: vec![at(RED, 0.0), at(RED, 10.0), at(BLUE, 10.0), at(BLUE, 20.0)],
            repeating: true,
            ..lines.clone()
        };
        let g = CAGradientLayer::new();
        for (width, pixels) in [(1300.0, (2600, 1)), (1920.0, (3840, 2))] {
            for gradient in [&lines, &stripes] {
                set_colors(&g, gradient, CGSize::new(width, 40.0), 1.0, 2.0);
                assert_eq!(pixels_of(&contents(&g)), pixels, "{width}");
            }
        }
    }

    /// So a box that zooms in or shrinks looks no worse than with them.
    #[test]
    fn a_picture_has_more_pixels_than_a_layer_has_colors() {
        let bands = linear(90.0, &[(RED, 0.5), (BLUE, 0.5), (BLUE, 0.6), (RED, 0.6)]);
        let g = CAGradientLayer::new();
        for (width, pixels) in [
            (1920.0, Some(4096)),
            (1200.0, Some(4096)),
            (128.5, Some(512)),
            (128.0, Some(512)),
            (64.5, Some(512)),
            (64.0, None),
            (0.0, None),
        ] {
            let size = CGSize::new(width, 40.0);
            set_colors(&g, &bands, size, 1.0, 2.0);
            let drawn = (made_of(&g) != Drawn::Colors).then(|| pixels_of(&contents(&g)).0);
            assert_eq!(drawn, pixels, "{width}");
        }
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
            let is_across = angle == 90.0 || angle == 270.0;
            let by = [Drawn::Layer, Drawn::Contents];
            assert_eq!(made_of(&g), by[is_across as usize], "{angle}");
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

    /// UIKit animates both sides of a box evenly from one size to another.
    #[test]
    fn a_picture_covers_its_box_halfway_to_another_shape() {
        let (wide, high) = (CGSize::new(600.0, 40.0), CGSize::new(40.0, 600.0));
        let middle = |a: CGFloat, b: CGFloat| (a + b) / 2.0;
        for angle in [0.0, 30.0, 90.0, 135.0, 250.0] {
            let line = Line::new(deg(angle), wide, 1.0);
            let [from, to, halfway] =
                [wide, high, CGSize::new(320.0, 320.0)].map(|size| placed(line.direction, size));
            let size = |f: (CGRect, CGPoint)| f.0.size;
            let apart = [
                middle(size(from).width, size(to).width) - size(halfway).width,
                middle(size(from).height, size(to).height) - size(halfway).height,
                middle(from.1.x, to.1.x) - halfway.1.x,
                middle(from.1.y, to.1.y) - halfway.1.y,
            ];
            assert!(apart.iter().all(|a| a.abs() < 1e-6), "{angle}: {apart:?}");
        }
    }

    #[test]
    fn a_picture_at_another_angle_is_another_one() {
        let size = CGSize::new(600.0, 40.0);
        let g = CAGradientLayer::new();
        let draw = |angle| {
            let band = [(RED, 0.5), (BLUE, 0.5), (BLUE, 0.6), (RED, 0.6)];
            set_colors(&g, &linear(angle, &band), size, 1.0, 1.0);
            assert_eq!(made_of(&g), Drawn::Layer);
            picture(&g, size).unwrap().0
        };
        let first = draw(30.0);
        assert_eq!(draw(30.0), first);
        assert_ne!(draw(60.0), first);
    }

    /// A pixel wide, however long the line is.
    #[test]
    fn a_single_edge_has_all_the_colors_of_the_layer() {
        let (width, height) = (400, 40);
        let size = CGSize::new(width as f64, height as f64);
        for (angle, at) in [(90.0, 0.25), (90.0, 0.99), (270.0, 0.25), (180.0, 0.5)] {
            let g = CAGradientLayer::new();
            g.setFrame(CGRect::new(CGPoint::ZERO, size));
            let (s, c) = (angle as f64).to_radians().sin_cos();
            g.setStartPoint(CGPoint::new(0.5 - s / 2.0, 0.5 + c / 2.0));
            g.setEndPoint(CGPoint::new(0.5 + s / 2.0, 0.5 - c / 2.0));
            set_colors(&g, &linear(angle, &[(RED, at), (BLUE, at)]), size, 1.0, 1.0);
            assert_eq!(made_of(&g), Drawn::Colors);
            assert!(is_edge(&g));
            let length = (size.width * s).abs() + (size.height * c).abs();
            for (i, [r, _, b, _]) in drawn(&g, width, height).into_iter().enumerate() {
                let x = (i % width) as f64 + 0.5 - size.width / 2.0;
                let y = size.height / 2.0 - 0.5 - (i / width) as f64;
                let from_edge = (0.5 - at as f64) * length + x * s - y * c;
                if from_edge.abs() >= 1.0 {
                    assert_eq!(r > b, from_edge < 0.0, "{angle}: {r}, {b} at {x}, {y}");
                    assert!(r.min(b) < 8, "{angle}: {r}, {b} at {x}, {y}");
                }
            }
        }
    }

    #[test]
    fn a_layer_goes_from_colors_to_a_picture_and_back() {
        let size = CGSize::new(1300.0, 650.0);
        let smooth = linear(90.0, &[(RED, 0.0), (BLUE, 1.0)]);
        let bands = |angle| linear(angle, &[(RED, 0.5), (BLUE, 0.5), (BLUE, 0.6), (RED, 0.6)]);
        let g = CAGradientLayer::new();
        let set = |gradient: &Gradient| {
            set_colors(&g, gradient, size, 1.0, 2.0);
            made_of(&g)
        };
        for _ in 0..2 {
            assert_eq!(set(&smooth), Drawn::Colors);
            assert!(!is_edge(&g));
            assert_eq!(set(&bands(90.0)), Drawn::Contents);
            assert_eq!(set(&bands(270.0)), Drawn::Contents);
            assert_eq!(set(&bands(30.0)), Drawn::Layer);
            assert_eq!(set(&bands(30.0)), Drawn::Layer);
            assert_eq!(set(&smooth), Drawn::Colors);
            assert_eq!(set(&bands(30.0)), Drawn::Layer);
            assert_eq!(set(&bands(90.0)), Drawn::Contents);
        }
    }
}
