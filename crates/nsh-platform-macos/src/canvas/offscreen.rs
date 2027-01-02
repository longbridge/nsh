//! `Command::RenderCanvas` (`OffscreenCanvas`'s `convertToBlob`): a drawing
//! replayed as a canvas view's is ([`Replay`]), into a bitmap
//! context of its own off the main thread, and encoded with ImageIO. The
//! images it names load first, on the main thread, through the shared
//! loader; the image goes to the engine as one root
//! [`EventKind::CanvasImage`].

use std::{cell::RefCell, rc::Rc, sync::Arc};

use dispatch2::DispatchQueue;
use nsh_core::{
    EventKind, EventPayload, ROOT_ID,
    canvas::{
        Drawing,
        render::{ImageFormat, RenderFailure},
    },
};
use nsh_platform_apple::{canvas_colors::DrawingColors, canvas_depth, canvas_image::encode};
use objc2_core_foundation::{CFRetained, CGFloat};
use objc2_core_graphics::{CGContext, CGImage};
use rustc_hash::FxHashMap;

use super::{CanvasState, Replay};
use crate::surface::Surface;

type Images = FxHashMap<Arc<str>, Option<crate::image::CanvasBitmap>>;

/// Renders `drawing` into a `width` × `height` pixel image at `scale`
/// pixels per point and answers request `id`.
pub(crate) fn render(
    surface: &Rc<Surface>,
    id: u32,
    drawing: Arc<Drawing>,
    (width, height): (u32, u32),
    scale: f32,
    format: ImageFormat,
) {
    let key = surface.key();
    let mut uris: Vec<Arc<str>> = drawing.images().map(|i| i.uri.clone()).collect();
    uris.sort_unstable();
    uris.dedup();
    let job = move |images: Images| {
        let job = Job {
            drawing,
            images,
            width,
            height,
            scale,
            format,
        };
        DispatchQueue::global_queue(dispatch2::GlobalQueueIdentifier::Priority(
            dispatch2::DispatchQueueGlobalPriority::Default,
        ))
        .exec_async(move || {
            let result = job.encode();
            DispatchQueue::main().exec_async(move || {
                if let Some(surface) = Surface::with_key(key) {
                    surface.event(
                        ROOT_ID,
                        EventKind::CanvasImage,
                        EventPayload::CanvasImage { id, result },
                    );
                }
            });
        });
    };
    if uris.is_empty() {
        job(Images::default());
        return;
    }
    // Each image once, as a canvas view loads them: the job runs when the
    // last has loaded or failed (a failed one draws nothing).
    let waiting = Rc::new(RefCell::new((uris.len(), Images::default(), Some(job))));
    for uri in uris {
        let waiting = waiting.clone();
        let key = uri.clone();
        crate::image::load(surface, &uri, scale, move |result| {
            let mut w = waiting.borrow_mut();
            let image = result
                .inspect_err(|e| log::warn!("offscreen canvas: {e}"))
                .ok();
            w.1.insert(key, image);
            w.0 -= 1;
            if w.0 == 0
                && let Some(job) = w.2.take()
            {
                let images = std::mem::take(&mut w.1);
                drop(w);
                job(images);
            }
        });
    }
}

/// What a background thread paints and encodes.
struct Job {
    drawing: Arc<Drawing>,
    images: Images,
    width: u32,
    height: u32,
    scale: f32,
    format: ImageFormat,
}

// SAFETY: Core Graphics images are immutable and thread-safe; the drawing is
// plain data. The job is moved to one thread and used there only.
unsafe impl Send for Job {}

impl Job {
    fn encode(self) -> Result<Vec<u8>, RenderFailure> {
        let format = self.format;
        let image = self.paint()?;
        encode(&image, format)
    }

    /// The drawing replayed into a transparent bitmap, y down, `scale`
    /// pixels per point.
    fn paint(self) -> Result<CFRetained<CGImage>, RenderFailure> {
        let (pw, ph) = (self.width as usize, self.height as usize);
        let scale = CGFloat::from(self.scale);
        let ops = &self.drawing.ops;
        let canvas = CanvasState {
            colors: Arc::new(DrawingColors::new(ops)),
            images: self.images,
            ..CanvasState::default()
        };
        // Off the main thread, as the tiles of a panned canvas.
        canvas_depth::offscreen(ops, (pw, ph), self.scale, |cx, depth, wanted| {
            // As a flipped view over a window's: y down, points.
            CGContext::translate_ctm(Some(cx), 0.0, ph as CGFloat);
            CGContext::scale_ctm(Some(cx), scale, -scale);
            // The bitmap's base space (its pixels, y up) from the view's.
            let base = CGContext::ctm(Some(cx));
            let mut replay = Replay::new(cx, &canvas, base).off_main(depth);
            for (i, op) in ops.iter().enumerate() {
                if wanted(i) {
                    replay.op(op);
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::{
        Color,
        canvas::{CanvasOp, Num, Paint},
    };
    use nsh_platform_apple::canvas_image::bitmap_context;
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::{
        super::tiles::tests::{Look, Random, image_pixels, scatter},
        *,
    };

    fn job(ops: Vec<CanvasOp>, (width, height): (u32, u32), scale: f32) -> Job {
        Job {
            drawing: Arc::new(Drawing {
                ops,
                ..Drawing::default()
            }),
            images: Images::default(),
            width,
            height,
            scale,
            format: ImageFormat::Png,
        }
    }

    /// The pixel at (x, y), y down, as `[b, g, r, a]` (premultiplied).
    fn pixel(image: &CGImage, x: usize, y: usize) -> [u8; 4] {
        let (w, h) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
        let cx = bitmap_context(w, h).unwrap();
        // SAFETY: the bitmap Core Graphics allocated holds `w * h * 4`
        // bytes while the context lives; read after drawing the image in.
        unsafe {
            CGContext::draw_image(
                Some(&cx),
                CGRect::new(CGPoint::ZERO, CGSize::new(w as CGFloat, h as CGFloat)),
                Some(image),
            );
            let data = objc2_core_graphics::CGBitmapContextGetData(Some(&cx)).cast::<u8>();
            // Rows are stored top first.
            let at = (y * w + x) * 4;
            let p = std::slice::from_raw_parts(data, w * h * 4);
            [p[at], p[at + 1], p[at + 2], p[at + 3]]
        }
    }

    #[test]
    fn a_drawing_paints_y_down_at_its_scale() {
        let red = Paint::Color(Color(0xff00_00ff));
        // The top half red, the rest transparent.
        let ops = vec![
            CanvasOp::FillStyle(red),
            CanvasOp::FillRect([
                Num::Const(0.0),
                Num::Const(0.0),
                Num::Const(30.0),
                Num::Const(10.0),
            ]),
        ];
        let image = job(ops, (60, 40), 2.0).paint().unwrap();
        assert_eq!(
            (CGImage::width(Some(&image)), CGImage::height(Some(&image))),
            (60, 40)
        );
        assert_eq!(pixel(&image, 5, 5), [0, 0, 255, 255]);
        assert_eq!(pixel(&image, 59, 19), [0, 0, 255, 255]);
        assert_eq!(pixel(&image, 5, 25)[3], 0);
    }

    #[test]
    fn renders_at_once_keep_their_colors() {
        // Core Graphics mixes up translucent colors painted on several
        // threads into 8 bits (`nsh_platform_apple::canvas_depth`).
        let c = Num::Const;
        let mut ops = Vec::new();
        for i in 0..64u32 {
            let color = Color((i * 0x3f_1d35 + 0x20_4060) << 8 | (i % 16 * 15 + 9));
            ops.push(CanvasOp::FillStyle(Paint::Color(color)));
            let (x, y) = ((i % 8) as f32 * 31.0 + 4.3, (i / 8) as f32 * 31.0 + 4.7);
            ops.push(CanvasOp::FillRect([c(x), c(y), c(25.0), c(25.0)]));
        }
        let pixels = |image: &CGImage| {
            objc2_core_graphics::CGDataProvider::data(
                CGImage::data_provider(Some(image)).as_deref(),
            )
            .unwrap()
            .to_vec()
        };
        let render = || pixels(&job(ops.clone(), (256, 256), 1.0).paint().unwrap());
        let alone = render();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for i in 0..40 {
                        assert!(render() == alone, "render {i} has other colors");
                    }
                });
            }
        });
    }

    /// `job`'s drawing painted in floats whole, or in bands with every paint
    /// in each.
    fn unculled(job: &Job, bands: bool) -> Vec<u8> {
        let (w, h) = (job.width as usize, job.height as usize);
        let ops = &job.drawing.ops;
        let canvas = CanvasState::default();
        let paint = |cx: &CGContext, depth| {
            let scale = CGFloat::from(job.scale);
            CGContext::translate_ctm(Some(cx), 0.0, h as CGFloat);
            CGContext::scale_ctm(Some(cx), scale, -scale);
            let base = CGContext::ctm(Some(cx));
            let mut replay = Replay::new(cx, &canvas, base).off_main(depth);
            ops.iter().for_each(|op| replay.op(op));
        };
        let image = if bands {
            canvas_depth::offscreen(ops, (w, h), job.scale, |cx, depth, _| paint(cx, depth))
        } else {
            let depth = canvas_depth::Depth::Float;
            canvas_depth::rasterized(depth, w, h, |cx| paint(cx, depth))
        };
        image_pixels(&image.unwrap())
    }

    #[test]
    fn a_large_canvas_painted_in_bands_is_the_one_painted_whole() {
        // More rounds: `NSH_TILE_ROUNDS=200`.
        let rounds = std::env::var("NSH_TILE_ROUNDS").map_or(4, |v| v.parse().unwrap());
        let mut r = Random(0xd1b5_4a32_d192_ed03);
        for round in 0..rounds {
            let look = [Look::Translucent, Look::Blended][round % 2];
            // 2 to 4 bands.
            let scale = [2.0, 1.5, 2.5][round % 3];
            let mut drawing = (*scatter(&mut r, 400, look)).clone();
            let (x, y) = (r.within(-40.0, 40.0), r.within(-40.0, 40.0));
            drawing.ops[1] = CanvasOp::Translate(Num::Const(x), Num::Const(y));
            // Turned too: what a paint reaches is not its own rectangle.
            drawing.ops[2] = CanvasOp::Rotate(Num::Const([0.0, 0.3, -0.2][r.below(3)]));
            if r.below(2) == 0 {
                // A paint before anything else, in no index.
                let [x, y, w, h] =
                    [450.0, 350.0, 400.0, 340.0].map(|m| Num::Const(r.within(0.0, m)));
                drawing.ops.insert(0, CanvasOp::FillRect([x, y, w, h]));
            }
            let size = ((900.0 * scale) as u32, (700.0 * scale) as u32);
            let job = |d: &Drawing| job(d.ops.clone(), size, scale);
            // Each on a new thread, without shadows cached by the last.
            let run = |f: &(dyn Fn() -> Vec<u8> + Sync)| {
                std::thread::scope(|s| s.spawn(f).join().unwrap())
            };
            let bands = run(&|| image_pixels(&job(&drawing).paint().unwrap()));
            let all = run(&|| unculled(&job(&drawing), true));
            assert!(
                bands == all,
                "round {round}: a paint is missing from a band"
            );

            // Core Graphics flattens a curve cut by a bitmap's edge a little
            // differently: a few pixels of it are some levels off.
            let whole = run(&|| unculled(&job(&drawing), false));
            let off = bands.iter().zip(&whole).map(|(a, b)| a.abs_diff(*b));
            let (one, more) = off.clone().fold((0usize, 0usize), |(one, more), d| {
                (one + usize::from(d == 1), more + usize::from(d > 1))
            });
            let most = off.max().unwrap();
            let n = whole.len();
            println!(
                "round {round}: {look:?}, scale {scale}: of {n} bytes {one} off by 1, {more} by more, most {most}"
            );
            assert!(more * 1000 < n && most <= 32);
        }
    }

    /// `n` random operations over `w` × `h` points that set states more than
    /// they paint: `save`s that nest, never end or never began, clips in
    /// clips, paths used after the `save` they were built in or added to
    /// after a paint, and what paints or clears far from its shape.
    fn states(r: &mut Random, n: usize, (w, h): (f32, f32)) -> Vec<CanvasOp> {
        use nsh_core::{
            canvas::{Composite, FillRule, PathOp},
            geometry::{Point, px},
        };
        let c = Num::Const;
        let color =
            |r: &mut Random| Color((r.below(1 << 24) as u32) << 8 | (30 + r.below(200) as u32));
        // Translucent, so painted in floats.
        let mut ops = vec![CanvasOp::FillStyle(Paint::Color(Color(0x3366_9980)))];
        for _ in 0..n {
            let (x, y) = (r.within(-0.1, 0.9) * w, r.within(-0.1, 0.9) * h);
            let (dx, dy) = (r.within(0.02, 0.3) * w, r.within(0.02, 0.3) * h);
            let rect = [c(x), c(y), c(dx), c(dy)];
            let op = match r.below(32) {
                0..=4 => CanvasOp::Save,
                5..=9 => CanvasOp::Restore,
                10 | 11 => CanvasOp::BeginPath,
                12 => CanvasOp::Path(PathOp::Rect(rect)),
                13 => CanvasOp::Path(PathOp::RoundRect(rect, [c(dy / 4.0); 4])),
                14 => CanvasOp::Path(PathOp::LineTo(c(x), c(y))),
                15 => {
                    // Wide, for clips within it to leave something.
                    let wide = [c(x - w / 4.0), c(y - h / 4.0), c(w / 1.5), c(h / 1.5)];
                    ops.extend([CanvasOp::BeginPath, CanvasOp::Path(PathOp::Rect(wide))]);
                    CanvasOp::Clip(None, FillRule::NonZero)
                }
                16 => CanvasOp::Translate(c(dx / 9.0), c(dy / 9.0)),
                17 => CanvasOp::Rotate(c(r.within(-0.3, 0.3))),
                18 | 19 => CanvasOp::FillStyle(Paint::Color(color(r))),
                20 => CanvasOp::StrokeStyle(Paint::Color(color(r))),
                21 => CanvasOp::LineWidth(c(r.within(0.5, 5.0))),
                22 => CanvasOp::GlobalAlpha(c(r.within(0.3, 1.0))),
                23 => CanvasOp::Composite(
                    [
                        Composite::SourceOver,
                        Composite::SourceOver,
                        Composite::SourceOver,
                        Composite::SourceOver,
                        Composite::SourceOver,
                        Composite::SourceIn,
                        Composite::SourceOut,
                        Composite::SourceAtop,
                        Composite::DestinationOver,
                        Composite::DestinationIn,
                        Composite::DestinationOut,
                        Composite::DestinationAtop,
                        Composite::Lighter,
                        Composite::Copy,
                        Composite::Xor,
                        Composite::Multiply,
                    ][r.below(16)],
                ),
                24 if r.below(3) == 0 => CanvasOp::ShadowColor(color(r)),
                24 => CanvasOp::ShadowColor(Color(0)),
                25 if r.below(2) == 0 => CanvasOp::ShadowBlur(px(r.within(0.0, 6.0))),
                25 => CanvasOp::ShadowOffset(Point::new(px(3.0), px(h / 3.0))),
                26 => CanvasOp::ClearRect(rect),
                27 => CanvasOp::FillRect(rect),
                28 => CanvasOp::FillText {
                    text: "row".into(),
                    x: c(x),
                    y: c(y),
                    max_width: None,
                },
                29 | 30 => CanvasOp::Fill(None, FillRule::NonZero),
                _ => CanvasOp::Stroke(None),
            };
            ops.push(op);
        }
        ops
    }

    #[test]
    fn a_band_has_every_state_its_paints_need() {
        // More rounds: `NSH_TILE_ROUNDS=200`.
        let rounds = std::env::var("NSH_TILE_ROUNDS").map_or(12, |v| v.parse().unwrap());
        // Three bands.
        let size = (8192, 384);
        let mut r = Random(0x2545_f491_4f6c_dd1d);
        let mut painted = 0;
        for round in 0..rounds {
            let ops = states(&mut r, 120, (size.0 as f32, size.1 as f32));
            let bands = image_pixels(&job(ops.clone(), size, 1.0).paint().unwrap());
            let all = unculled(&job(ops.clone(), size, 1.0), true);
            assert!(bands == all, "round {round}: {ops:?}");
            painted += usize::from(bands.iter().any(|&b| b != 0));
        }
        assert!(painted * 2 > rounds, "{painted} of {rounds} paint anything");
    }

    #[test]
    fn what_lighter_adds_up_stops_at_one_before_the_next_paint() {
        use nsh_core::canvas::Composite;
        let c = Num::Const;
        let all = [c(0.0), c(0.0), c(20.0), c(20.0)];
        // White twice, then half black over it: gray, not white.
        let ops = vec![
            CanvasOp::Save,
            CanvasOp::Composite(Composite::Lighter),
            CanvasOp::FillStyle(Paint::Color(Color(0xffff_ffff))),
            CanvasOp::FillRect(all),
            CanvasOp::FillRect(all),
            CanvasOp::Restore,
            CanvasOp::FillStyle(Paint::Color(Color(0x0000_0080))),
            CanvasOp::FillRect(all),
        ];
        let image = job(ops, (20, 20), 1.0).paint().unwrap();
        let [b, g, r, a] = pixel(&image, 10, 10);
        assert_eq!(a, 255);
        assert!(
            [b, g, r].iter().all(|c| (126..=128).contains(c)),
            "{b} {g} {r}"
        );
    }

    #[test]
    fn a_first_operation_that_paints_is_in_every_band() {
        let c = Num::Const;
        let (w, h) = (2048usize, 1536usize);
        // Black, as nothing set a color yet, over all three bands; then
        // half red over the left half.
        let ops = vec![
            CanvasOp::FillRect([c(0.0), c(0.0), c(2048.0), c(1536.0)]),
            CanvasOp::FillStyle(Paint::Color(Color(0xff00_0080))),
            CanvasOp::FillRect([c(0.0), c(0.0), c(1024.0), c(1536.0)]),
        ];
        let size = (w as u32, h as u32);
        let bands = image_pixels(&job(ops.clone(), size, 1.0).paint().unwrap());
        let whole = unculled(&job(ops, size, 1.0), false);
        for y in 0..h {
            let row = y * w * 4..(y + 1) * w * 4;
            assert!(bands[row.clone()] == whole[row.clone()], "row {y}");
            assert_eq!(bands[row.end - 4..row.end], [0, 0, 0, 255], "row {y}");
        }
    }

    #[test]
    fn a_save_left_open_does_not_shift_the_next_band() {
        use nsh_core::canvas::{FillRule, PathOp};
        let c = Num::Const;
        let whole = [c(0.0), c(0.0), c(2048.0), c(1536.0)];
        // A clip within a `save` that never ends, then a square in the last
        // of three bands.
        let ops = vec![
            CanvasOp::Save,
            CanvasOp::BeginPath,
            CanvasOp::Path(PathOp::Rect(whole)),
            CanvasOp::Clip(None, FillRule::NonZero),
            CanvasOp::FillStyle(Paint::Color(Color(0xff00_0080))),
            CanvasOp::FillRect([c(100.0), c(1400.0), c(50.0), c(50.0)]),
        ];
        let image = job(ops, (2048, 1536), 1.0).paint().unwrap();
        let pixels = image_pixels(&image);
        let alpha = |x: usize, y: usize| pixels[(y * 2048 + x) * 4 + 3];
        assert_eq!([alpha(120, 1399), alpha(120, 1400)], [0, 0x80]);
        assert_eq!([alpha(120, 1449), alpha(120, 1450)], [0x80, 0]);
        let painted = pixels.iter().skip(3).step_by(4).filter(|a| **a != 0);
        assert_eq!(painted.count(), 50 * 50);
    }

    #[test]
    fn an_image_is_encoded_as_png() {
        let png = job(Vec::new(), (3, 2), 1.0).encode().unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        // IHDR: width and height, big-endian.
        assert_eq!(&png[16..24], &[0, 0, 0, 3, 0, 0, 0, 2]);
    }

    #[test]
    fn a_bitmap_past_the_systems_limits_is_too_large() {
        // Rows whose byte length overflows, and 4 EiB no allocator gives.
        for (width, height) in [(usize::MAX, 1), (1 << 40, 1 << 20)] {
            assert!(
                matches!(
                    bitmap_context(width, height),
                    Err(RenderFailure::TooLarge(_))
                ),
                "{width}×{height}"
            );
        }
    }
}
