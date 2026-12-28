//! How a drawing is rasterized off the main thread: the pixel format of the
//! bitmap it is replayed into.
//!
//! **Core Graphics mixes up translucent colors between threads.** Observed
//! on macOS 27.2.1 (26B131, Apple silicon) and in the iOS 26.0 and 27.2
//! simulators on it: threads that each paint into an 8-bit bitmap context
//! of their own get wrong colors (another paint's, or a paint missing) in
//! some shapes once the process paints about eight or more different
//! translucent colors. Two threads are enough; one never goes wrong, nor do
//! up to seven colors. Making each thread its own
//! `CGColor`s and contexts changes nothing. What goes wrong is anti-aliased
//! fills, strokes and text whose color or context alpha is under 1, shadows
//! with a translucent color, and shapes in any color under a blend mode
//! other than normal and copy. Opaque shapes, images and gradients do not,
//! nor does anything painted into a 16-bit float context, and painting into
//! one leaves the 8-bit contexts of other threads alone too. This looks like
//! a cache of a few colors shared by the whole process whose entries are
//! replaced while another thread reads them; that is a guess from the
//! behavior.
//!
//! So a background thread replays a drawing that may paint any of these into
//! a float bitmap ([`Depth::Float`]), converted to 8 bits when done
//! ([`rasterized`]). The count of colors decides nothing here: the limit is
//! the process's, and the main thread paints meanwhile. Opaque drawings keep
//! the 8-bit bitmap, which is faster for images.
//!
//! Some drawings need 8 bits all the same: blend modes that come out
//! differently in floats, and offscreen canvases so large that a float
//! bitmap would take too much memory. Background threads paint those one at
//! a time ([`Depth::ByteInTurn`]), which keeps them from each other but not
//! from other threads that paint translucent colors into 8 bits meanwhile,
//! as the main thread does: colors of either can still go wrong. With one
//! background thread painting nonstop, 2 to 14 in 100 of the main thread's
//! bitmaps did (200 shapes each, 16 colors or more), and none with 6 colors.
//! A canvas that keeps changing paints its tiles at once all the same and
//! corrects them when it rests (macOS, `canvas/tiles.rs`).

use std::sync::{Mutex, PoisonError};

use nsh_core::canvas::{CanvasOp, Composite, Num, Paint, render::RenderFailure};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGBitmapContextGetBytesPerRow,
    CGBitmapContextGetData, CGBitmapContextGetHeight, CGBitmapContextGetWidth, CGColorSpace,
    CGContext, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo, CGImageComponentInfo,
    kCGColorSpaceSRGB,
};

use crate::canvas_image::{bitmap_context, too_large};

/// The most pixels an offscreen canvas's float bitmap has (16 Mi, such as
/// 4096 × 4096). It takes 8 bytes a pixel beside the 8-bit image it is
/// converted to: 128 MiB here, but 512 MiB for the largest image allowed
/// (`nsh_core::canvas::render`), which a phone may not have.
const MAX_FLOAT_PIXELS: usize = 16 * 1024 * 1024;

/// Held while a [`Depth::ByteInTurn`] bitmap is painted.
static TURN: Mutex<()> = Mutex::new(());

/// The bitmap a background thread replays a drawing into ([`depth`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// 8 bits a channel: every paint of an opaque drawing is safe there.
    Byte,
    /// 16-bit floats, converted when done.
    Float,
    /// 8 bits a channel, one bitmap at a time in the process: it paints
    /// what is not safe there, but would not look the same from floats or
    /// would take too much memory.
    ByteInTurn,
}

/// How to rasterize a drawing of `ops` off the main thread. What a paint
/// uses is not followed through the state (`save` / `restore`): one
/// operation setting a translucent color, an alpha, a translucent shadow or
/// a blend mode decides for the whole drawing, and so does a value read
/// from a slot. Every part of a drawing is then rasterized alike.
pub fn depth(ops: &[CanvasOp]) -> Depth {
    let mut depth = Depth::Byte;
    for op in ops {
        let float = match op {
            CanvasOp::FillStyle(p) | CanvasOp::StrokeStyle(p) => match p {
                Paint::Color(c) => c.0 & 0xff != 0xff,
                Paint::Slot(_) => true,
                Paint::Gradient(_) => false,
            },
            // Transparent: no shadow is drawn.
            CanvasOp::ShadowColor(c) => !matches!(c.0 & 0xff, 0 | 0xff),
            // An alpha above 1 is ignored.
            CanvasOp::GlobalAlpha(a) => !matches!(a, Num::Const(a) if *a >= 1.0),
            CanvasOp::Composite(mode) => match mode {
                Composite::SourceOver | Composite::Copy => false,
                // Sums past 1, which 8 bits cut at each paint, or formulas
                // Core Graphics computes differently in floats.
                Composite::Lighter
                | Composite::ColorDodge
                | Composite::ColorBurn
                | Composite::Hue
                | Composite::Saturation
                | Composite::Color
                | Composite::Luminosity => return Depth::ByteInTurn,
                _ => true,
            },
            _ => false,
        };
        if float {
            depth = Depth::Float;
        }
    }
    depth
}

/// [`depth`] for an offscreen canvas of `width` × `height` pixels: a large
/// one is not painted in floats.
pub fn offscreen_depth(ops: &[CanvasOp], width: usize, height: usize) -> Depth {
    match depth(ops) {
        Depth::Float if width.saturating_mul(height) > MAX_FLOAT_PIXELS => Depth::ByteInTurn,
        depth => depth,
    }
}

/// The image of what `paint` paints into a transparent `width` × `height`
/// pixel bitmap of `depth`, with [`bitmap_context`]'s 8-bit pixels and
/// space. Waits for its turn for [`Depth::ByteInTurn`]: not for the main
/// thread.
pub fn rasterized(
    depth: Depth,
    width: usize,
    height: usize,
    paint: impl FnOnce(&CGContext),
) -> Result<CFRetained<CGImage>, RenderFailure> {
    if depth == Depth::Float {
        let cx = float_context(width, height)?;
        paint(&cx);
        return narrowed(&cx);
    }
    let cx = bitmap_context(width, height)?;
    let turn =
        (depth == Depth::ByteInTurn).then(|| TURN.lock().unwrap_or_else(PoisonError::into_inner));
    paint(&cx);
    // Core Graphics may put paints off until then.
    CGContext::flush(Some(&cx));
    drop(turn);
    CGBitmapContextCreateImage(Some(&cx)).ok_or_else(|| "the bitmap has no image".into())
}

/// A transparent bitmap context as [`bitmap_context`]'s, with 16-bit float
/// channels, to be converted by [`narrowed`].
fn float_context(width: usize, height: usize) -> Result<CFRetained<CGContext>, RenderFailure> {
    // SAFETY: an extern static Core Graphics defines, read once.
    let name = unsafe { kCGColorSpaceSRGB };
    let space = CGColorSpace::with_name(Some(name)).ok_or("the sRGB color space is unavailable")?;
    let bytes_per_row = width
        .checked_mul(8)
        .ok_or_else(|| too_large(width, height))?;
    // SAFETY: a null data pointer makes Core Graphics allocate the bitmap;
    // 16 bits per component and 8 bytes per pixel match the premultiplied
    // half-float layout asked for.
    unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            width,
            height,
            16,
            bytes_per_row,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0
                | CGImageComponentInfo::Float.0
                | CGImageByteOrderInfo::Order16Little.0,
        )
    }
    .ok_or_else(|| too_large(width, height))
}

/// What was painted into `float` ([`float_context`]) as an image with
/// [`bitmap_context`]'s 8-bit pixels.
fn narrowed(float: &CGContext) -> Result<CFRetained<CGImage>, RenderFailure> {
    let f = Some(float);
    let (width, height) = (CGBitmapContextGetWidth(f), CGBitmapContextGetHeight(f));
    let bytes = bitmap_context(width, height)?;
    let b = Some(&*bytes);
    CGContext::flush(f);
    let (from, to) = (CGBitmapContextGetData(f), CGBitmapContextGetData(b));
    if from.is_null() || to.is_null() {
        return Err("a bitmap has no pixels".into());
    }
    let (from_row, to_row) = (
        CGBitmapContextGetBytesPerRow(f),
        CGBitmapContextGetBytesPerRow(b),
    );
    for y in 0..height {
        // SAFETY: each bitmap holds `height` rows of its bytes per row, at
        // least `width` pixels of four half floats and of four bytes, while
        // its context lives; both are only touched here now, and Core
        // Graphics aligns them to more than a half float.
        let (from, to) = unsafe {
            (
                std::slice::from_raw_parts(
                    from.cast::<u8>().add(y * from_row).cast::<[u16; 4]>(),
                    width,
                ),
                std::slice::from_raw_parts_mut(
                    to.cast::<u8>().add(y * to_row).cast::<[u8; 4]>(),
                    width,
                ),
            )
        };
        narrow_row(from, to);
    }
    CGBitmapContextCreateImage(b).ok_or_else(|| "the bitmap has no image".into())
}

/// Half-float `[r, g, b, a]` pixels as 8-bit `[b, g, r, a]` ones.
fn narrow_row(from: &[[u16; 4]], to: &mut [[u8; 4]]) {
    for (to, &[r, g, b, a]) in to.iter_mut().zip(from) {
        *to = [byte(b), byte(g), byte(r), byte(a)];
    }
}

/// A half float (its bits) from 0 to 1 as 0 to 255, rounded; others cut to
/// that range. Without branches, so rows are converted several pixels at a
/// time.
#[inline(always)]
fn byte(half: u16) -> u8 {
    // Ordered as integers from +0 to 1 (0x3c00); negative ones are negative.
    let half = (half as i16).clamp(0, 0x3c00) as u32;
    // The exponent and fraction in a float's place; the exponents' biases
    // differ by 112.
    let value = f32::from_bits(half << 13) * f32::from_bits((127 + 112) << 23);
    (value * 255.0 + 0.5) as u8
}

#[cfg(test)]
mod tests {
    use nsh_core::Color;

    use super::*;

    fn fill(c: u32) -> CanvasOp {
        CanvasOp::FillStyle(Paint::Color(Color(c)))
    }

    fn pixels(image: &CGImage) -> Vec<u8> {
        objc2_core_graphics::CGDataProvider::data(CGImage::data_provider(Some(image)).as_deref())
            .unwrap()
            .to_vec()
    }

    #[test]
    fn bitmaps_painted_at_once_are_those_of_one_thread() {
        use objc2_core_foundation::{CGPoint, CGRect, CGSize};
        // Enough translucent colors, and edges between pixels, for 8-bit
        // bitmaps to go wrong.
        let ops: Vec<_> = (0..64u32)
            .map(|i| fill((i * 0x3f_1d35 + 0x20_4060) << 8 | (i % 16 * 15 + 9)))
            .collect();
        let render = || {
            let image = rasterized(depth(&ops), 256, 256, |cx| {
                for (i, op) in ops.iter().enumerate() {
                    let CanvasOp::FillStyle(Paint::Color(color)) = op else {
                        unreachable!()
                    };
                    let cg = crate::canvas_colors::srgb(*color);
                    CGContext::set_fill_color_with_color(Some(cx), Some(&cg));
                    let at = CGPoint::new((i % 8) as f64 * 31.0 + 4.3, (i / 8) as f64 * 31.0 + 4.7);
                    CGContext::fill_rect(Some(cx), CGRect::new(at, CGSize::new(25.0, 25.0)));
                }
            });
            pixels(&image.unwrap())
        };
        let alone = render();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for i in 0..40 {
                        assert!(render() == alone, "bitmap {i} has other colors");
                    }
                });
            }
        });
    }

    #[test]
    fn bitmaps_that_need_turns_are_painted_one_at_a_time() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let painting = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..20 {
                        rasterized(Depth::ByteInTurn, 8, 8, |_| {
                            assert_eq!(painting.fetch_add(1, Ordering::SeqCst), 0);
                            std::thread::sleep(std::time::Duration::from_micros(50));
                            painting.fetch_sub(1, Ordering::SeqCst);
                        })
                        .unwrap();
                    }
                });
            }
        });
    }

    #[test]
    fn a_large_offscreen_canvas_is_not_painted_in_floats() {
        let translucent = [fill(0x11223380)];
        assert_eq!(offscreen_depth(&translucent, 4096, 4096), Depth::Float);
        assert_eq!(offscreen_depth(&translucent, 4096, 4097), Depth::ByteInTurn);
        // Nothing in an opaque one goes wrong at any size.
        assert_eq!(
            offscreen_depth(&[fill(0x112233ff)], 8192, 8192),
            Depth::Byte
        );
    }

    #[test]
    fn half_floats_become_the_nearest_byte() {
        for (half, want) in [
            (0u16, 0u8),
            (0x3c00, 255),
            // 0.5 and 0.25.
            (0x3800, 128),
            (0x3400, 64),
            // The smallest one, -0, -1, 1.5, infinity.
            (1, 0),
            (0x8000, 0),
            (0xbc00, 0),
            (0x3e00, 255),
            (0x7c00, 255),
        ] {
            assert_eq!(byte(half), want, "{half:#06x}");
        }
        assert!((0..0x3c00u16).all(|h| byte(h) <= byte(h + 1)), "in order");
    }

    #[test]
    fn opaque_colors_survive_the_float_bitmap() {
        // The same bytes as an 8-bit bitmap's, for every value: parts of a
        // canvas rasterized either way meet without a seam.
        let paint = |c: &CGContext| {
            for v in 0..=255u32 {
                let color = Color(v << 24 | (255 - v) << 16 | (v * 7 % 256) << 8 | 0xff);
                let cg = crate::canvas_colors::srgb(color);
                CGContext::set_fill_color_with_color(Some(c), Some(&cg));
                CGContext::fill_rect(
                    Some(c),
                    objc2_core_foundation::CGRect::new(
                        objc2_core_foundation::CGPoint::new(f64::from(v), 0.0),
                        objc2_core_foundation::CGSize::new(1.0, 1.0),
                    ),
                );
            }
        };
        let bytes = bitmap_context(256, 1).unwrap();
        paint(&bytes);
        let float = float_context(256, 1).unwrap();
        paint(&float);
        assert_eq!(
            pixels(&CGBitmapContextCreateImage(Some(&bytes)).unwrap()),
            pixels(&narrowed(&float).unwrap()),
        );
    }

    #[test]
    fn what_goes_wrong_between_threads_is_painted_in_floats() {
        let c = Num::Const;
        let opaque = || vec![CanvasOp::Save, fill(0x112233ff), CanvasOp::Restore];
        assert_eq!(depth(&opaque()), Depth::Byte);
        for op in [
            CanvasOp::GlobalAlpha(c(1.0)),
            CanvasOp::ShadowColor(Color(0x11223300)),
            CanvasOp::ShadowColor(Color(0x112233ff)),
            CanvasOp::Composite(Composite::SourceOver),
            CanvasOp::Composite(Composite::Copy),
        ] {
            let mut ops = opaque();
            ops.push(op.clone());
            assert_eq!(depth(&ops), Depth::Byte, "{op:?}");
        }
        for op in [
            fill(0x112233fe),
            CanvasOp::StrokeStyle(Paint::Color(Color(0x11223380))),
            CanvasOp::FillStyle(Paint::Slot(3)),
            CanvasOp::GlobalAlpha(c(0.48)),
            CanvasOp::GlobalAlpha(Num::Slot(0)),
            CanvasOp::ShadowColor(Color(0x11223340)),
            CanvasOp::Composite(Composite::Multiply),
            CanvasOp::Composite(Composite::DestinationOver),
        ] {
            // Set within a `save` that ends counts too.
            let ops = [CanvasOp::Save, op.clone(), CanvasOp::Restore];
            assert_eq!(depth(&ops), Depth::Float, "{op:?}");
        }
        for mode in [Composite::Lighter, Composite::Hue, Composite::ColorBurn] {
            let ops = [fill(0x11223380), CanvasOp::Composite(mode), fill(0x80)];
            assert_eq!(depth(&ops), Depth::ByteInTurn, "{mode:?}");
        }
    }
}
