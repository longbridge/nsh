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
//! A float bitmap takes twice the memory of the 8-bit one it becomes, so an
//! offscreen canvas is painted a band of rows at a time into a small one
//! ([`offscreen`]). `lighter` adds up past 1 there, where 8 bits stop: the
//! replay cuts that off before it paints in another mode ([`Sums`]).
//!
//! Other blend modes come out differently in floats and need 8 bits, as does
//! a drawing that would cut too often. Background threads paint those one at
//! a time ([`Depth::ByteInTurn`]), which keeps them from each other but not
//! from other threads that paint translucent colors into 8 bits meanwhile,
//! as the main thread does: colors of either can still go wrong. With one
//! background thread painting nonstop, 2 to 14 in 100 of the main thread's
//! bitmaps did (200 shapes each, 16 colors or more), and none with 6 colors.
//! A canvas that keeps changing paints its tiles at once all the same and
//! corrects them when it rests (macOS, `canvas/tiles.rs`).

use std::{
    cell::Cell,
    ffi::c_void,
    ops::Range,
    ptr::NonNull,
    sync::{Arc, Mutex, PoisonError, Weak},
};

use nsh_core::{
    canvas::{
        CanvasOp, Composite, Num, Paint,
        render::RenderFailure,
        tiles::{PaintIndex, PanZoom},
    },
    geometry::{Bounds, Point, Points, size},
};
use objc2_core_foundation::{CFRetained, CGFloat};
use objc2_core_graphics::{
    CGBitmapContextCreateImage, CGBitmapContextCreateWithData, CGBitmapContextGetBitsPerComponent,
    CGBitmapContextGetBytesPerRow, CGBitmapContextGetData, CGBitmapContextGetHeight,
    CGBitmapContextGetWidth, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, CGImageComponentInfo, kCGColorSpaceSRGB,
};

use crate::canvas_image::{bitmap_context, too_large};

/// About how many pixels of an offscreen canvas are painted in floats at a
/// time ([`offscreen`]): 8 MiB of them.
const BAND_PIXELS: usize = 1024 * 1024;

/// The most times a tile is cut ([`Sums`]), or all of an offscreen canvas's
/// bands; a drawing that would take more is painted in 8 bits, in turn. A
/// cut goes over the whole bitmap (8 µs for a tile), whatever little was
/// painted before it, and every tile replays all paints in `lighter`: this
/// many add 2 ms to a tile.
const MAX_CUTS: usize = 256;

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
    /// what is not safe there, but would not look the same from floats.
    ByteInTurn,
}

/// How to rasterize a drawing of `ops` off the main thread. What a paint
/// uses is not followed through the state (`save` / `restore`): one
/// operation setting a translucent color, an alpha, a translucent shadow or
/// a blend mode decides for the whole drawing, and so does a value read
/// from a slot. Every part of a drawing is then rasterized alike.
pub fn depth(ops: &[CanvasOp]) -> Depth {
    limited(ops, MAX_CUTS)
}

/// [`depth`], for a bitmap of floats that may be cut `max_cuts` times.
fn limited(ops: &[CanvasOp], max_cuts: usize) -> Depth {
    let mut depth = Depth::Byte;
    let mut lighter = false;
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
                // Core Graphics computes these differently in floats.
                Composite::ColorDodge
                | Composite::ColorBurn
                | Composite::Hue
                | Composite::Saturation
                | Composite::Color
                | Composite::Luminosity => return Depth::ByteInTurn,
                mode => {
                    lighter |= *mode == Composite::Lighter;
                    true
                }
            },
            _ => false,
        };
        if float {
            depth = Depth::Float;
        }
    }
    if lighter && cuts(ops) > max_cuts {
        return Depth::ByteInTurn;
    }
    depth
}

/// How often a replay of `ops` paints in another mode after `lighter`. One
/// that skips paints out of its area does so no more often.
fn cuts(ops: &[CanvasOp]) -> usize {
    let (mut mode, mut stack) = (Composite::SourceOver, Vec::new());
    let (mut added, mut cuts) = (false, 0);
    for op in ops {
        match op {
            CanvasOp::Save => stack.push(mode),
            CanvasOp::Restore => mode = stack.pop().unwrap_or(mode),
            CanvasOp::Composite(m) => mode = *m,
            op if op.paints() => {
                let adds = adds(op, mode);
                cuts += usize::from(added && !adds);
                added = adds;
            }
            _ => {}
        }
    }
    cuts
}

/// Whether `op`, a paint, adds to what is there under `mode`.
fn adds(op: &CanvasOp, mode: Composite) -> bool {
    mode == Composite::Lighter && !matches!(op, CanvasOp::ClearRect(_))
}

/// Keeps what `lighter` adds up within 0 to 1 while a drawing is replayed
/// into a float bitmap, as an 8-bit one does by itself. Adding only grows a
/// channel, so stopping at 1 once, after the last of several paints, gives
/// what stopping at each would; a paint in another mode must see it stopped
/// ([`Sums::before`]).
#[derive(Debug)]
pub struct Sums {
    float: bool,
    added: Cell<bool>,
}

impl Sums {
    /// For a replay into a bitmap of `depth` ([`rasterized`],
    /// [`offscreen`]), or, with `None`, into any other context.
    pub fn new(depth: Option<Depth>) -> Self {
        Sums {
            float: depth == Some(Depth::Float),
            added: Cell::new(false),
        }
    }

    /// The replay into `cx` is about to do `op`, under blend mode `mode`.
    pub fn before(&self, cx: &CGContext, op: &CanvasOp, mode: Composite) {
        if !self.float || !op.paints() {
            return;
        }
        let adds = adds(op, mode);
        if self.added.replace(adds) && !adds {
            cut(cx);
        }
    }
}

/// Cuts the channels of `float` ([`float_context`]) to 0 to 1.
fn cut(float: &CGContext) {
    let f = Some(float);
    let data = CGBitmapContextGetData(f);
    if data.is_null() || CGBitmapContextGetBitsPerComponent(f) != 16 {
        debug_assert!(false, "not a float bitmap");
        return;
    }
    CGContext::flush(f);
    let (width, height) = (CGBitmapContextGetWidth(f), CGBitmapContextGetHeight(f));
    let row = CGBitmapContextGetBytesPerRow(f);
    for y in 0..height {
        // SAFETY: the bitmap holds `height` rows of `row` bytes, at least
        // `width` pixels of four half floats, while its context lives; it
        // is only touched here now, and Core Graphics aligns it to more
        // than a half float.
        let channels = unsafe {
            std::slice::from_raw_parts_mut(data.cast::<u8>().add(y * row).cast::<u16>(), width * 4)
        };
        for channel in channels {
            *channel = within_one(*channel);
        }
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
        let mut bytes = Narrowed::new(width, height)?;
        bytes.append(&cx, 0..height)?;
        return bytes.image();
    }
    let cx = bitmap_context(width, height)?;
    let turn =
        (depth == Depth::ByteInTurn).then(|| TURN.lock().unwrap_or_else(PoisonError::into_inner));
    paint(&cx);
    // Core Graphics may put paints off until then.
    CGContext::flush(Some(&cx));
    drop(turn);
    image(&cx)
}

fn image(bytes: &CGContext) -> Result<CFRetained<CGImage>, RenderFailure> {
    CGBitmapContextCreateImage(Some(bytes)).ok_or_else(|| "the bitmap has no image".into())
}

/// The image of an offscreen canvas of `width` × `height` pixels, `scale`
/// to a point, on which `ops` are drawn (no slots in them have a value).
///
/// `paint` replays them into the context, whose base space is the whole
/// canvas's (its pixels, y up), and is told how it is painted ([`Sums`])
/// and which operations to leave out: those whose index the function says no
/// to. It is called once, or for floats once for every band of rows, each
/// into a small bitmap of its own, one after the other in the same memory.
pub fn offscreen(
    ops: &[CanvasOp],
    (width, height): (usize, usize),
    scale: f32,
    paint: impl FnMut(&CGContext, Depth, &dyn Fn(usize) -> bool),
) -> Result<CFRetained<CGImage>, RenderFailure> {
    let rows = (BAND_PIXELS / width.max(1)).max(1);
    in_bands(
        ops,
        (width, height),
        scale,
        rows,
        &SpareFloats::empty(),
        paint,
    )
}

/// [`offscreen`], floats `rows` rows at a time, in memory from `floats`. It
/// keeps none of it.
fn in_bands(
    ops: &[CanvasOp],
    (width, height): (usize, usize),
    scale: f32,
    rows: usize,
    floats: &SpareFloats,
    mut paint: impl FnMut(&CGContext, Depth, &dyn Fn(usize) -> bool),
) -> Result<CFRetained<CGImage>, RenderFailure> {
    // Each band is cut as often as the drawing takes it.
    let depth = limited(ops, MAX_CUTS / height.div_ceil(rows).max(1));
    if depth != Depth::Float || height <= rows {
        return rasterized(depth, width, height, |cx| paint(cx, depth, &|_| true));
    }
    let mut bytes = Narrowed::new(width, height)?;
    let margin = margin(ops, scale);
    let tall = rows.saturating_add(margin.saturating_mul(2)).min(height);
    let mut needed = Needed::new(ops);
    let mut top = 0;
    while top < height {
        let band = top..(top + rows).min(height);
        // The bitmap's first row in the canvas.
        let first = top.saturating_sub(margin).min(height - tall);
        // Grown by a pixel for anti-aliasing.
        let points = |pixels: f32| Points(pixels / scale);
        let area = Bounds::new(
            Point::new(points(-1.0), points(first as f32 - 1.0)),
            size(points(width as f32 + 2.0), points(tall as f32 + 2.0)),
        );
        needed.find(area);
        // As tall for every band, so the memory of the last one fits.
        floats.painted(width, tall, |cx| {
            // Rows are stored top first, and y goes up.
            let below = height - first - tall;
            CGContext::translate_ctm(Some(cx), 0.0, -(below as CGFloat));
            paint(cx, depth, &|i| needed.ops[i]);
            let within = band.start - first..band.end - first;
            bytes.append(cx, within)
        })?;
        top = band.end;
    }
    // Before the image, which may need memory of its own.
    floats.clear();
    bytes.image()
}

/// Which operations of a drawing a band needs: the paints that may reach it
/// and what sets their state. A band replayed with all states of a drawing
/// that saves, clips and builds paths a lot spends more on those than on
/// its paints. Left out:
///
/// - all from a `save` to its `restore` with none of the band's paints in
///   between. A `restore` does not bring back the current path, so not when
///   a path built there is still used after it;
/// - what builds a path that none of the band's paints and no clip uses;
/// - all after the band's last paint.
///
/// Transforms, styles and clips elsewhere stay, needed or not: finding out
/// costs about what they do.
struct Needed<'a> {
    drawing: &'a [CanvasOp],
    index: PaintIndex,
    /// Every `save` that ends and its `restore`, in the order of the latter.
    saved: Vec<(usize, usize)>,
    /// The paints of the band looked for last, in order.
    paints: Vec<usize>,
    /// Whether that band needs each operation.
    ops: Vec<bool>,
}

impl<'a> Needed<'a> {
    fn new(drawing: &'a [CanvasOp]) -> Self {
        // As if the drawing were panned by nothing at its first operation;
        // that one is not indexed.
        let still = PanZoom {
            index: 0,
            x: Num::Const(0.0),
            y: Num::Const(0.0),
            zoom: None,
        };
        let (mut open, mut saved) = (Vec::new(), Vec::new());
        for (i, op) in drawing.iter().enumerate() {
            match op {
                CanvasOp::Save => open.push(i),
                CanvasOp::Restore => saved.extend(open.pop().map(|save| (save, i))),
                _ => {}
            }
        }
        Needed {
            drawing,
            index: PaintIndex::build(drawing, &still, |_| 0.0),
            saved,
            paints: Vec::new(),
            ops: vec![false; drawing.len()],
        }
    }

    /// Finds those of a band, `area` in the canvas's points.
    fn find(&mut self, area: Bounds<Points>) {
        self.paints.clear();
        // In every band, being in no index.
        let first = self.drawing.first().is_some_and(CanvasOp::paints);
        self.paints.extend(first.then_some(0));
        self.paints.extend(self.index.paints_in(area));
        self.mark();
    }

    /// Marks what `paints` need, from the last operation to the first: what
    /// comes later tells whether one is needed.
    fn mark(&mut self) {
        self.ops.fill(false);
        // Those before operation `i`.
        let (mut paints, mut saved) = (self.paints.as_slice(), self.saved.as_slice());
        // Whether the current path is used before another one begins.
        let mut path = false;
        let mut i = self.paints.last().map_or(0, |last| last + 1);
        while i > 0 {
            i -= 1;
            self.ops[i] = match &self.drawing[i] {
                op if op.paints() => {
                    let wanted = paints.last() == Some(&i);
                    if wanted {
                        paints = &paints[..paints.len() - 1];
                        path |= matches!(op, CanvasOp::Fill(None, _) | CanvasOp::Stroke(None));
                    }
                    wanted
                }
                CanvasOp::Restore => {
                    while saved.last().is_some_and(|(_, restore)| *restore > i) {
                        saved = &saved[..saved.len() - 1];
                    }
                    if let Some(&(save, restore)) = saved.last()
                        && restore == i
                        && !path
                        && paints.last().is_none_or(|paint| *paint < save)
                    {
                        // None of it: on before the `save`.
                        i = save;
                        continue;
                    }
                    true
                }
                CanvasOp::Path(_) => path,
                CanvasOp::BeginPath => std::mem::take(&mut path),
                CanvasOp::Clip(None, _) => {
                    path = true;
                    true
                }
                _ => true,
            };
        }
    }
}

/// How many rows a band is painted past its own on either side. Culling
/// does not depend on it: Core Graphics flattens a curve cut by a bitmap's
/// edge a little differently, and the farther away the edge is, the less of
/// that shows. As far as half the widest line and the farthest shadow of
/// `ops` reach, transforms aside, and at least [`MIN_MARGIN`].
fn margin(ops: &[CanvasOp], scale: f32) -> usize {
    let (mut line, mut blur, mut offset) = (0f32, 0f32, 0f32);
    for op in ops {
        match op {
            CanvasOp::LineWidth(Num::Const(w)) => line = line.max(*w),
            CanvasOp::ShadowBlur(b) => blur = blur.max(b.0),
            CanvasOp::ShadowOffset(o) => offset = offset.max(o.y.0.abs()),
            _ => {}
        }
    }
    let reach = (line / 2.0).max(blur + offset) * scale;
    // Not finite or huge: a cast stops at the bounds.
    (reach.ceil() as usize).clamp(MIN_MARGIN, MAX_MARGIN)
}

/// The bounds of [`margin`].
const MIN_MARGIN: usize = 16;
const MAX_MARGIN: usize = 128;

/// A transparent bitmap context as [`bitmap_context`]'s, with 16-bit float
/// channels, to be converted by [`Narrowed`]. Core Graphics allocates its
/// memory.
fn float_context(width: usize, height: usize) -> Result<CFRetained<CGContext>, RenderFailure> {
    // SAFETY: no memory of ours.
    unsafe { float_context_in(None, width, height) }
}

/// [`float_context`] in `pages`, which the context shares until Core
/// Graphics is done with them.
///
/// # Safety
///
/// `pages` are zero, hold `width` × `height` pixels of 8 bytes, and are
/// touched by nothing else while the context has its share.
unsafe fn float_context_in(
    pages: Option<&Arc<Pages>>,
    width: usize,
    height: usize,
) -> Result<CFRetained<CGContext>, RenderFailure> {
    let space = CGColorSpace::with_name(Some(
        // SAFETY: an extern static Core Graphics defines, read once.
        unsafe { kCGColorSpaceSRGB },
    ))
    .ok_or("the sRGB color space is unavailable")?;
    let bytes_per_row = width
        .checked_mul(8)
        .ok_or_else(|| too_large(width, height))?;
    let share = pages.map(|p| Arc::into_raw(p.clone()));
    // SAFETY: 16 bits per component and 8 bytes per pixel match the
    // premultiplied half-float layout asked for. Null data makes Core
    // Graphics allocate the bitmap; `pages` are large enough by the caller
    // and live until `context_gone` drops the context's share.
    let cx = unsafe {
        CGBitmapContextCreateWithData(
            pages.map_or(std::ptr::null_mut(), |p| p.start.as_ptr().cast()),
            width,
            height,
            16,
            bytes_per_row,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0
                | CGImageComponentInfo::Float.0
                | CGImageByteOrderInfo::Order16Little.0,
            share.is_some().then_some(context_gone as _),
            share.map_or(std::ptr::null_mut(), |s| s.cast_mut().cast()),
        )
    };
    if cx.is_none()
        && let (Some(pages), Some(share)) = (pages, share)
        // Core Graphics does not document whether it calls back then.
        && Arc::strong_count(pages) > 1
    {
        // SAFETY: the share made above, which nothing took.
        drop(unsafe { Arc::from_raw(share) });
    }
    cx.ok_or_else(|| too_large(width, height))
}

/// Core Graphics is done with a context of [`float_context_in`].
unsafe extern "C-unwind" fn context_gone(share: *mut c_void, _data: *mut c_void) {
    // SAFETY: the share made for this one call.
    drop(unsafe { Arc::from_raw(share.cast_const().cast::<Pages>()) });
}

/// The memory of the float bitmaps a canvas's tiles were painted into, kept
/// for its next ones, or that of an offscreen canvas's bands, for the next
/// band. A new bitmap costs a page fault for every page it is painted on,
/// and a canvas that moves needs hundreds a second.
///
/// It keeps as many as were painted at once, up to 8. Whoever owns it calls
/// [`clear`](Self::clear) when no more are to come; [`trim`] clears all.
/// Any thread may use it.
pub struct SpareFloats {
    free: Mutex<Vec<Pages>>,
    /// The pages mapped for it and not given back yet.
    #[cfg(test)]
    mapped: Arc<std::sync::atomic::AtomicUsize>,
    /// How often pages were mapped for it.
    #[cfg(test)]
    maps: std::sync::atomic::AtomicUsize,
}

/// Those of every canvas, for [`trim`] to reach: each belongs to its canvas.
static SPARE: Mutex<Vec<Weak<SpareFloats>>> = Mutex::new(Vec::new());

/// Gives back the memory every canvas keeps for its next float bitmaps:
/// under memory pressure, or with the app's views out of sight.
pub fn trim() {
    let live: Vec<_> = {
        let spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
        spare.iter().filter_map(Weak::upgrade).collect()
    };
    for floats in live {
        floats.clear();
    }
}

impl SpareFloats {
    /// One that keeps nothing yet, which [`trim`] clears too.
    pub fn new() -> Arc<Self> {
        let floats = Arc::new(Self::empty());
        let mut spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
        spare.retain(|s| s.strong_count() > 0);
        spare.push(Arc::downgrade(&floats));
        floats
    }

    fn empty() -> Self {
        SpareFloats {
            free: Mutex::default(),
            #[cfg(test)]
            mapped: Arc::default(),
            #[cfg(test)]
            maps: Default::default(),
        }
    }

    /// The most it keeps: as many tiles as a canvas rasterizes at once. Those
    /// of a drawing just replaced may still be painted beside them.
    const KEPT: usize = 8;

    /// [`rasterized`], a [`Depth::Float`] bitmap in memory kept here.
    pub fn rasterized(
        &self,
        depth: Depth,
        width: usize,
        height: usize,
        paint: impl FnOnce(&CGContext),
    ) -> Result<CFRetained<CGImage>, RenderFailure> {
        if depth != Depth::Float {
            return rasterized(depth, width, height, paint);
        }
        self.painted(width, height, |cx| {
            paint(cx);
            let mut bytes = Narrowed::new(width, height)?;
            bytes.append(cx, 0..height)?;
            Ok(bytes)
        })
        .and_then(Narrowed::image)
    }

    /// Runs `paint` with a transparent float bitmap in memory kept here,
    /// which is kept again after it unless it fails.
    fn painted<T>(
        &self,
        width: usize,
        height: usize,
        paint: impl FnOnce(&CGContext) -> Result<T, RenderFailure>,
    ) -> Result<T, RenderFailure> {
        let pages = Arc::new(self.take(width, height)?);
        // A new context every time: a drawing may leave states saved and
        // clips set.
        // SAFETY: `take` gives zero pages of that size, its own; they are
        // kept again only once the context's share is back.
        let cx = unsafe { float_context_in(Some(&pages), width, height) }?;
        let painted = paint(&cx)?;
        drop(cx);
        // Not if something still has the context: it frees them later.
        if let Some(pages) = Arc::into_inner(pages) {
            let mut free = self.free();
            if free.len() < Self::KEPT {
                free.push(pages);
            }
        }
        Ok(painted)
    }

    /// Zero pages for `width` × `height` pixels.
    fn take(&self, width: usize, height: usize) -> Result<Pages, RenderFailure> {
        let len = width.checked_mul(8).and_then(|row| row.checked_mul(height));
        let len = len.ok_or_else(|| too_large(width, height))?;
        let kept = self.free().pop();
        if let Some(mut pages) = kept.filter(|p| p.len == len) {
            pages.zero();
            return Ok(pages);
        }
        let pages = Pages::new(len).ok_or_else(|| too_large(width, height))?;
        #[cfg(test)]
        let pages = {
            self.maps.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            pages.counted(&self.mapped)
        };
        Ok(pages)
    }

    /// Gives the memory back to the system.
    pub fn clear(&self) {
        let kept = std::mem::take(&mut *self.free());
        // Unmapped without the lock.
        drop(kept);
    }

    /// How many bitmaps' memory it keeps.
    pub fn len(&self) -> usize {
        self.free().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn free(&self) -> std::sync::MutexGuard<'_, Vec<Pages>> {
        self.free.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Memory mapped from the system, unmapped when dropped. The allocator
/// would keep blocks of this size after they are freed.
struct Pages {
    start: NonNull<u8>,
    len: usize,
    #[cfg(test)]
    mapped: Option<Arc<std::sync::atomic::AtomicUsize>>,
}

// SAFETY: it owns its memory, which has no tie to a thread; what shares it
// (`Arc`) only reads the address and the length.
unsafe impl Send for Pages {}
// SAFETY: as above.
unsafe impl Sync for Pages {}

impl Pages {
    /// `len` bytes, all zero.
    fn new(len: usize) -> Option<Self> {
        // SAFETY: a new private mapping, which replaces nothing.
        let start = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_ANON | libc::MAP_PRIVATE,
                -1,
                0,
            )
        };
        (start != libc::MAP_FAILED).then_some(())?;
        Some(Pages {
            start: NonNull::new(start.cast())?,
            len,
            #[cfg(test)]
            mapped: None,
        })
    }

    fn zero(&mut self) {
        // SAFETY: all of its own mapping, which nothing else uses.
        unsafe { self.start.as_ptr().write_bytes(0, self.len) };
    }

    #[cfg(test)]
    fn counted(mut self, mapped: &Arc<std::sync::atomic::AtomicUsize>) -> Self {
        mapped.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.mapped = Some(mapped.clone());
        self
    }
}

impl Drop for Pages {
    fn drop(&mut self) {
        // SAFETY: its own mapping, which nothing uses anymore.
        let result = unsafe { libc::munmap(self.start.as_ptr().cast(), self.len) };
        debug_assert_eq!(result, 0);
        #[cfg(test)]
        if let Some(mapped) = &self.mapped {
            mapped.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// The 8-bit bitmap ([`bitmap_context`]) that float ones are converted
/// into, from the top down.
///
/// Rows with nothing in them are not written: a new bitmap is transparent,
/// and its memory costs nothing until it is touched, which matters for a
/// large canvas with little on it. So it has to be new and each row has to
/// be converted once: it makes the bitmap itself, lends it to nobody and
/// goes on where it stopped.
struct Narrowed {
    bytes: CFRetained<CGContext>,
    /// The rows converted so far.
    rows: usize,
}

impl Narrowed {
    fn new(width: usize, height: usize) -> Result<Self, RenderFailure> {
        let bytes = bitmap_context(width, height)?;
        Ok(Narrowed { bytes, rows: 0 })
    }

    /// Converts rows `rows` of `float` ([`float_context`], as wide) into
    /// the next ones.
    fn append(&mut self, float: &CGContext, rows: Range<usize>) -> Result<(), RenderFailure> {
        let (f, b) = (Some(float), Some(&*self.bytes));
        CGContext::flush(f);
        let (from, to) = (CGBitmapContextGetData(f), CGBitmapContextGetData(b));
        if from.is_null() || to.is_null() {
            return Err("a bitmap has no pixels".into());
        }
        let width = CGBitmapContextGetWidth(f);
        assert_eq!(width, CGBitmapContextGetWidth(b));
        assert!(rows.end <= CGBitmapContextGetHeight(f));
        assert!(self.rows + rows.len() <= CGBitmapContextGetHeight(b));
        let (from_row, to_row) = (
            CGBitmapContextGetBytesPerRow(f),
            CGBitmapContextGetBytesPerRow(b),
        );
        let convert = narrow_row();
        for y in rows {
            let at = self.rows;
            self.rows += 1;
            // SAFETY: the bitmap holds its height (checked above) in rows of
            // its bytes per row, at least `width` pixels of four half
            // floats, while its context lives; it is only read here now, and
            // Core Graphics aligns it to more than a half float.
            let from = unsafe {
                std::slice::from_raw_parts(
                    from.cast::<u8>().add(y * from_row).cast::<[u16; 4]>(),
                    width,
                )
            };
            if is_empty(from) {
                continue;
            }
            // SAFETY: as above, with pixels of four bytes, and only this
            // touches them.
            let to = unsafe {
                std::slice::from_raw_parts_mut(
                    to.cast::<u8>().add(at * to_row).cast::<[u8; 4]>(),
                    width,
                )
            };
            convert(from, to);
        }
        Ok(())
    }

    fn image(self) -> Result<CFRetained<CGImage>, RenderFailure> {
        image(&self.bytes)
    }
}

/// Whether every pixel of a row is all zero bits, as in a new bitmap. One
/// that only converts to zeros (negative zero, NaN, less than half of
/// 1/255) says no. A row painted from its start is told by the first pixels.
fn is_empty(row: &[[u16; 4]]) -> bool {
    // 64 pixels at a time without a branch, for the compiler to look at
    // several at once.
    row.chunks(64)
        .all(|pixels| pixels.as_flattened().iter().fold(0, |all, half| all | half) == 0)
}

/// Converts a row of half-float `[r, g, b, a]` pixels to 8-bit
/// `[b, g, r, a]` ones.
type NarrowRow = fn(&[[u16; 4]], &mut [[u8; 4]]);

/// The [`NarrowRow`] for this processor: for a whole bitmap, not to ask for
/// every row, though the standard library keeps the answer.
fn narrow_row() -> NarrowRow {
    // Known when built for Macs with Apple silicon and simulators. iOS 15
    // still runs on phones without, so an app for it has to look.
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("fp16") {
        // SAFETY: the processor has the instructions; every one of this
        // architecture has NEON.
        return |from, to| unsafe { narrow_row_fp16(from, to) };
    }
    narrow_row_plain
}

/// The [`NarrowRow`] for any processor.
///
/// One loop over the row with no branch in it, for the compiler to convert
/// several pixels at a time: 43 µs for 256 × 256 pixels on an M-series Mac.
/// In runs of 16 pixels and with [`byte`] in integers, it converted them
/// one by one, in 170 µs. No test fails when that happens again: time it
/// after a change here ([`narrow_row_fp16`] takes 8 µs).
fn narrow_row_plain(from: &[[u16; 4]], to: &mut [[u8; 4]]) {
    for (to, &[r, g, b, a]) in to.iter_mut().zip(from) {
        *to = [byte(b), byte(g), byte(r), byte(a)];
    }
}

/// The [`NarrowRow`] with the processor's conversion of half floats to fixed
/// point.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon,fp16")]
fn narrow_row_fp16(from: &[[u16; 4]], to: &mut [[u8; 4]]) {
    use std::arch::aarch64::*;

    /// [`byte`] of eight channels.
    #[inline]
    #[target_feature(enable = "neon,fp16")]
    fn bytes(halves: uint16x8_t) -> uint8x8_t {
        // Saturated: 0 for NaN and what is negative.
        let fixed = vcvtq_n_u16_f16::<16>(vreinterpretq_f16_u16(halves));
        // 255 / 256 of it, rounded in the last 8 places.
        let up = vshrq_n_u16::<8>(vqaddq_u16(fixed, vdupq_n_u16(255)));
        vrsubhn_u16(fixed, up)
    }

    const BGRA: [u8; 16] = [2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15];
    // 16 at a time take a fifth fewer instructions than 4.
    let (from, from_rest) = from.as_chunks::<16>();
    let (to, to_rest) = to.as_chunks_mut::<16>();
    for (to, from) in to.iter_mut().zip(from) {
        for (to, from) in to
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(from.as_chunks::<4>().0)
        {
            // SAFETY: four pixels each: 16 half floats are read and 16
            // bytes written, neither of which has to be aligned.
            unsafe {
                let from = from.as_ptr().cast::<u16>();
                let four = vcombine_u8(bytes(vld1q_u16(from)), bytes(vld1q_u16(from.add(8))));
                let four = vqtbl1q_u8(four, vld1q_u8(BGRA.as_ptr()));
                vst1q_u8(to.as_mut_ptr().cast(), four);
            }
        }
    }
    narrow_row_plain(from_rest, to_rest);
}

/// A half float (its bits) from 0 to 1 as 0 to 255, rounded; others cut to
/// that range ([`within_one`]).
///
/// Rounded from its first 16 binary places, as [`narrow_row_fp16`] does, so
/// every processor gives the same bytes. That is the nearest byte but for
/// four values: 0x1805 to 0x1807 and 0x1e07, at most 0.002 above the middle
/// of two, give the lower one.
#[inline(always)]
fn byte(half: u16) -> u8 {
    let half = u32::from(within_one(half));
    // The exponent and fraction in a float's place; the exponents' biases
    // differ by 112.
    let value = f32::from_bits(half << 13) * f32::from_bits((127 + 112) << 23);
    ((value * 65536.0).floor() * (255.0 / 65536.0) + 0.5) as u8
}

/// A half float (its bits) cut to 0 to 1; NaN is 0.
#[inline(always)]
fn within_one(half: u16) -> u16 {
    // Past infinity (0x7c00) are NaN and what is negative.
    if half > 0x7c00 { 0 } else { half.min(0x3c00) }
}

#[cfg(test)]
mod tests {
    use nsh_core::{
        Color,
        canvas::{FillRule, PathOp},
    };
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_core_graphics::CGColor;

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

    fn square(x: f32, y: f32, side: f32) -> CanvasOp {
        CanvasOp::FillRect([x, y, side, side].map(Num::Const))
    }

    #[test]
    fn cuts_are_counted_where_the_mode_leaves_lighter() {
        use CanvasOp::{Composite as Mode, Restore, Save};
        let lighter = || Mode(Composite::Lighter);
        let paint = || square(0.0, 0.0, 1.0);
        let clear = CanvasOp::ClearRect([Num::Const(0.0); 4]);
        for (ops, want) in [
            (vec![lighter(), paint(), paint()], 0),
            // The mode changes, and nothing is painted in it.
            (
                vec![lighter(), paint(), Mode(Composite::Xor), lighter(), paint()],
                0,
            ),
            (vec![Save, lighter(), paint(), Restore, paint(), paint()], 1),
            (
                vec![
                    lighter(),
                    Save,
                    Mode(Composite::Xor),
                    paint(),
                    Restore,
                    paint(),
                ],
                0,
            ),
            (
                vec![
                    lighter(),
                    paint(),
                    Save,
                    Mode(Composite::Xor),
                    paint(),
                    Restore,
                    paint(),
                ],
                1,
            ),
            (vec![lighter(), paint(), clear.clone(), paint(), clear], 2),
        ] {
            assert_eq!(cuts(&ops), want, "{ops:?}");
        }

        // One paint added and one over it, again and again.
        let turns = |n| {
            let pair = [Save, lighter(), paint(), Restore, paint()];
            std::iter::repeat_n(pair, n).flatten().collect::<Vec<_>>()
        };
        assert_eq!(depth(&turns(MAX_CUTS)), Depth::Float);
        assert_eq!(depth(&turns(MAX_CUTS + 1)), Depth::ByteInTurn);
        // Four bands are cut four times as often.
        let depth_of = |ops: &[CanvasOp]| {
            let mut used = None;
            in_bands(
                ops,
                (8, 400),
                1.0,
                100,
                &SpareFloats::empty(),
                |_, depth, _| used = Some(depth),
            )
            .unwrap();
            used.unwrap()
        };
        assert_eq!(depth_of(&turns(MAX_CUTS / 4)), Depth::Float);
        assert_eq!(depth_of(&turns(MAX_CUTS / 4 + 1)), Depth::ByteInTurn);
    }

    #[test]
    fn lighter_stops_at_one_before_the_next_mode_paints() {
        // Three times 60% white add up to 1; half black over that is half.
        let modes = [Composite::Lighter; 3]
            .into_iter()
            .chain([Composite::SourceOver]);
        let image = rasterized(Depth::Float, 4, 4, |cx| {
            let sums = Sums::new(Some(Depth::Float));
            for mode in modes {
                let (color, blend) = match mode {
                    Composite::Lighter => {
                        (0xffff_ff99, objc2_core_graphics::CGBlendMode::PlusLighter)
                    }
                    _ => (0x0000_0080, objc2_core_graphics::CGBlendMode::Normal),
                };
                sums.before(cx, &square(0.0, 0.0, 4.0), mode);
                let c = Some(cx);
                CGContext::set_blend_mode(c, blend);
                let cg = crate::canvas_colors::srgb(Color(color));
                CGContext::set_fill_color_with_color(c, Some(&cg));
                CGContext::fill_rect(c, CGRect::new(CGPoint::ZERO, CGSize::new(4.0, 4.0)));
            }
        });
        let pixels = pixels(&image.unwrap());
        assert_eq!(pixels[..4], [127, 127, 127, 255]);
    }

    #[test]
    fn a_band_is_painted_with_what_reaches_it() {
        // A translucent square every 100 rows, 10 of them.
        let mut ops = vec![fill(0x1122_3380)];
        ops.extend((0..10).map(|i| square(2.0, i as f32 * 100.0 + 20.0, 5.0)));
        let calls = Cell::new(0);
        let paint = |cx: &CGContext, depth: Depth, wanted: &dyn Fn(usize) -> bool| {
            assert_eq!(depth, Depth::Float);
            // Every band of 250 rows: its own squares, and those within the
            // margin.
            let some: Vec<_> = (1..=10).filter(|&i| wanted(i)).collect();
            let want: &[usize] = [&[1, 2, 3][..], &[4, 5], &[6, 7, 8], &[8, 9, 10]][calls.get()];
            assert_eq!(some, want, "band {}", calls.get());
            calls.set(calls.get() + 1);
            let c = Some(cx);
            let cg = crate::canvas_colors::srgb(Color(0x1122_3380));
            CGContext::set_fill_color_with_color(c, Some(&cg));
            for i in some {
                let y = 1000.0 - ((i - 1) as f64 * 100.0 + 25.0);
                CGContext::fill_rect(c, CGRect::new(CGPoint::new(2.0, y), CGSize::new(5.0, 5.0)));
            }
        };
        let image = in_bands(&ops, (8, 1000), 1.0, 250, &SpareFloats::empty(), paint).unwrap();
        assert_eq!(calls.get(), 4);
        let row = CGImage::bytes_per_row(Some(&image));
        let pixels = pixels(&image);
        for y in 0..1000 {
            let inside = (20..25).contains(&(y % 100));
            let alpha = pixels[y * row + 4 * 4 + 3];
            assert_eq!(alpha, if inside { 0x80 } else { 0 }, "row {y}");
        }
    }

    /// What a band with paints `paints` of `ops` needs.
    fn needed(ops: &[CanvasOp], paints: &[usize]) -> Vec<usize> {
        let mut needed = Needed::new(ops);
        assert!(paints.iter().all(|&i| ops[i].paints()));
        needed.paints = paints.to_vec();
        needed.mark();
        (0..ops.len()).filter(|&i| needed.ops[i]).collect()
    }

    fn part() -> CanvasOp {
        CanvasOp::Path(PathOp::Rect([Num::Const(1.0); 4]))
    }

    fn fill_path() -> CanvasOp {
        CanvasOp::Fill(None, FillRule::NonZero)
    }

    fn clip() -> CanvasOp {
        CanvasOp::Clip(None, FillRule::NonZero)
    }

    fn moved() -> CanvasOp {
        CanvasOp::Translate(Num::Const(1.0), Num::Const(2.0))
    }

    #[test]
    fn saves_without_a_paint_of_the_band_are_left_out() {
        use CanvasOp::{Restore, Save};
        let a = || square(0.0, 0.0, 1.0);
        // 0..4 and 4..12, in which 6..9 and 9..11 are; then a paint.
        let ops = [
            Save,
            moved(),
            a(),
            Restore, // 3
            Save,
            moved(),
            Save,
            a(),
            Restore, // 8
            Save,
            Restore,
            Restore, // 11
            fill(1),
            a(), // 13
        ];
        assert_eq!(needed(&ops, &[13]), [12, 13]);
        assert_eq!(needed(&ops, &[2]), [0, 1, 2]);
        assert_eq!(needed(&ops, &[7]), [4, 5, 6, 7]);
        assert_eq!(needed(&ops, &[7, 13]), [4, 5, 6, 7, 8, 11, 12, 13]);
        assert_eq!(needed(&ops, &[2, 13]), [0, 1, 2, 3, 12, 13]);
        assert!(needed(&ops, &[]).is_empty());
    }

    #[test]
    fn a_path_built_in_a_save_and_used_after_it_is_kept() {
        use CanvasOp::{BeginPath, Restore, Save};
        // Through every level, with the transforms it is built under.
        let ops = [
            Save,
            moved(),
            Save,
            moved(),
            BeginPath,
            part(),
            Restore, // 6
            Restore,
            part(),
            fill_path(), // 9
        ];
        let all: Vec<_> = (0..ops.len()).collect();
        assert_eq!(needed(&ops, &[9]), all);
        // Not when it is begun anew, in between or in a later `save`.
        let again = [&ops[..8], &[BeginPath], &ops[8..]].concat();
        assert_eq!(needed(&again, &[10]), [8, 9, 10]);
        let again = [&ops[..8], &[Save, BeginPath, Restore], &ops[8..]].concat();
        assert_eq!(needed(&again, &[12]), [8, 9, 10, 11, 12]);
        // One nothing began, and one only a clip uses.
        let ops = [Save, part(), Restore, clip(), square(0.0, 0.0, 1.0)];
        assert_eq!(needed(&ops, &[4]), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn paths_that_the_band_does_not_use_are_left_out() {
        use CanvasOp::{BeginPath, Restore, Save, Stroke};
        let own = [PathOp::Rect([Num::Const(1.0); 4])].into();
        let ops = [
            BeginPath,
            part(),
            fill_path(),
            Stroke(None), // 3
            part(),
            fill_path(), // 5
            BeginPath,
            part(),
            CanvasOp::Fill(Some(own), FillRule::NonZero), // 8
            square(0.0, 0.0, 1.0),                        // 9
        ];
        assert_eq!(needed(&ops, &[9]), [9]);
        // One with a path of its own does not use the current one.
        assert_eq!(needed(&ops, &[8]), [8]);
        assert_eq!(needed(&ops, &[2]), [0, 1, 2]);
        // Added to after a paint of another band.
        assert_eq!(needed(&ops, &[5]), [0, 1, 4, 5]);
        assert_eq!(needed(&ops, &[3, 9]), [0, 1, 3, 9]);
        // A clip needs its path when anything is painted after it, a clip
        // that ended does not.
        let ops = [
            Save,
            BeginPath,
            part(),
            clip(),
            fill_path(),
            Restore, // 5
            BeginPath,
            part(),
            clip(),
            part(),
            square(0.0, 0.0, 1.0), // 10
        ];
        assert_eq!(needed(&ops, &[10]), [6, 7, 8, 10]);
        assert_eq!(needed(&ops, &[4]), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn saves_and_restores_without_the_other_are_kept() {
        use CanvasOp::{Restore, Save};
        let a = || square(0.0, 0.0, 1.0);
        // A `restore` too many: it does nothing, and is no one's end.
        let ops = [moved(), Restore, Save, a(), Restore, Restore, a()];
        assert_eq!(needed(&ops, &[6]), [0, 1, 5, 6]);
        // A `save` that never ends: all in it lasts.
        let ops = [Save, moved(), Save, a(), Restore, a()];
        assert_eq!(needed(&ops, &[5]), [0, 1, 5]);
        assert_eq!(needed(&ops, &[3]), [0, 1, 2, 3]);
    }

    /// The state each of `paints` is painted in when the operations `keep`
    /// says yes to are replayed, as a number that stands for all that made
    /// it: the operations in effect, in order, and the paths they used.
    fn states(ops: &[CanvasOp], paints: &[usize], keep: impl Fn(usize) -> bool) -> Vec<u64> {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        let with = |a: u64, b: u64| BuildHasherDefault::<DefaultHasher>::default().hash_one((a, b));
        // The state, and of it only the transform.
        let (mut state, mut stack, mut path) = ((0, 0), Vec::new(), 0);
        let mut out = Vec::new();
        for (i, op) in ops.iter().enumerate().filter(|(i, _)| keep(*i)) {
            let id = i as u64 + 1;
            match op {
                CanvasOp::Save => stack.push(state),
                CanvasOp::Restore => state = stack.pop().unwrap_or(state),
                CanvasOp::BeginPath => path = 0,
                CanvasOp::Path(_) => path = with(with(path, id), state.1),
                CanvasOp::Clip(None, _) => state.0 = with(with(state.0, id), path),
                CanvasOp::Translate(..) => state = (with(state.0, id), with(state.1, id)),
                op if op.paints() => {
                    if paints.contains(&i) {
                        let own = matches!(op, CanvasOp::Fill(None, _) | CanvasOp::Stroke(None));
                        out.push(with(with(state.0, id), if own { path } else { 1 }));
                    }
                }
                _ => state.0 = with(state.0, id),
            }
        }
        out
    }

    #[test]
    fn every_paint_of_a_band_has_the_state_of_the_whole_drawing() {
        use CanvasOp::{BeginPath, Restore, Save, Stroke};
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut below = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 16) as usize % n
        };
        let (mut kept, mut all) = (0, 0);
        for round in 0..20_000 {
            let len = 1 + below(60);
            // Saves that never end and restores too many come by themselves.
            let ops: Vec<_> = (0..len)
                .map(|_| match below(16) {
                    0..=2 => Save,
                    3..=5 => Restore,
                    6 => moved(),
                    7 | 8 => BeginPath,
                    9 | 10 => part(),
                    11 => clip(),
                    12 => fill(1),
                    13 => fill_path(),
                    14 => Stroke(None),
                    _ => square(0.0, 0.0, 1.0),
                })
                .collect();
            let paints: Vec<_> = (0..len)
                .filter(|&i| ops[i].paints() && below(3) == 0)
                .collect();
            let some = needed(&ops, &paints);
            let want = states(&ops, &paints, |_| true);
            let have = states(&ops, &paints, |i| some.contains(&i));
            assert_eq!(have, want, "round {round}: {paints:?} of {ops:?}");
            // Of the paints, the band's and no other.
            let painted = some.iter().copied().filter(|&i| ops[i].paints());
            assert!(painted.eq(paints), "round {round}");
            (kept, all) = (kept + some.len(), all + len);
        }
        assert!(kept * 2 < all, "{kept} of {all}");
    }

    #[test]
    fn paints_that_may_reach_anywhere_are_in_every_band() {
        use nsh_core::canvas::{CanvasImage, Composite::*};
        // One in the second of 10 bands, after another in the last.
        let bands = |set: &[CanvasOp], paint: CanvasOp| {
            let ops = [&[fill(0x1122_3380), square(0.0, 950.0, 5.0)], set, &[paint]].concat();
            let mut needed = Needed::new(&ops);
            let mut bands = Vec::new();
            for band in 0..10 {
                let top = band as f32 * 100.0;
                needed.find(Bounds::new(
                    Point::new(Points(0.0), Points(top)),
                    size(Points(1000.0), Points(99.0)),
                ));
                assert_eq!(needed.ops[1], band == 9);
                if needed.ops[ops.len() - 1] {
                    // With all that is set for it.
                    assert!(needed.ops[2..].iter().all(|&n| n), "{set:?}");
                    bands.push(band);
                }
            }
            bands
        };
        let all: Vec<_> = (0..10).collect();
        let here = || square(0.0, 150.0, 5.0);
        assert_eq!(bands(&[], here()), [1]);
        for mode in [
            SourceIn,
            SourceOut,
            SourceAtop,
            DestinationOver,
            DestinationIn,
            DestinationOut,
            DestinationAtop,
            Lighter,
            Copy,
            Xor,
            Multiply,
            Screen,
            Overlay,
            Darken,
            Lighten,
            HardLight,
            SoftLight,
            Difference,
            Exclusion,
        ] {
            assert_eq!(bands(&[CanvasOp::Composite(mode)], here()), all, "{mode:?}");
        }
        assert_eq!(
            bands(&[CanvasOp::ShadowColor(nsh_core::Color(0x80))], here()),
            all
        );
        // What clears does so in its rectangle, under any mode everywhere.
        let c = Num::Const;
        let clear = || CanvasOp::ClearRect([c(0.0), c(150.0), c(5.0), c(5.0)]);
        assert_eq!(bands(&[], clear()), [1]);
        assert_eq!(bands(&[CanvasOp::Composite(Copy)], clear()), all);
        // An image in its rectangle, or at a size not known here.
        let image = |w: f32, h: f32| CanvasOp::DrawImage {
            image: CanvasImage {
                uri: "a.png".into(),
            },
            source: None,
            dest: [c(0.0), c(150.0), c(w), c(h)],
        };
        assert_eq!(bands(&[], image(5.0, 5.0)), [1]);
        assert_eq!(bands(&[], image(f32::NAN, f32::NAN)), all);
        // Not finite.
        let endless = CanvasOp::FillRect([c(0.0), c(150.0), c(f32::INFINITY), c(5.0)]);
        assert_eq!(bands(&[], endless), all);
    }

    #[test]
    fn a_first_operation_that_paints_is_in_every_band() {
        // The index knows nothing of it.
        let ops = [
            square(0.0, 0.0, 5.0),
            fill(0x1122_3380),
            square(0.0, 900.0, 5.0),
        ];
        let bands = Cell::new(0);
        let paint = |_: &CGContext, _: Depth, wanted: &dyn Fn(usize) -> bool| {
            assert!(wanted(0), "band {}", bands.get());
            assert_eq!(wanted(2), bands.get() == 3, "band {}", bands.get());
            bands.set(bands.get() + 1);
        };
        in_bands(&ops, (8, 1000), 1.0, 250, &SpareFloats::empty(), paint).unwrap();
        assert_eq!(bands.get(), 4);
    }

    #[test]
    fn a_band_reaches_past_wide_lines_and_shadows() {
        use nsh_core::geometry::px;
        assert_eq!(margin(&[], 2.0), 16);
        let line = CanvasOp::LineWidth(Num::Const(50.0));
        assert_eq!(margin(std::slice::from_ref(&line), 2.0), 50);
        let shadow = [
            line,
            CanvasOp::ShadowBlur(px(24.0)),
            CanvasOp::ShadowOffset(Point::new(px(90.0), px(-10.0))),
        ];
        assert_eq!(margin(&shadow, 2.0), 68);
        assert_eq!(margin(&[CanvasOp::ShadowBlur(px(f32::MAX))], 2.0), 128);
    }

    /// Paints over everything in `color`, and leaves a state saved and a
    /// clip of its left half set.
    fn untidy(color: u32) -> impl Fn(&CGContext) {
        move |cx| {
            let c = Some(cx);
            let cg = crate::canvas_colors::srgb(Color(color));
            CGContext::set_fill_color_with_color(c, Some(&cg));
            let all = CGRect::new(CGPoint::ZERO, CGSize::new(64.0, 64.0));
            CGContext::fill_rect(c, all);
            CGContext::save_g_state(c);
            CGContext::translate_ctm(c, 7.0, 3.0);
            CGContext::clip_to_rect(c, CGRect::new(CGPoint::ZERO, CGSize::new(32.0, 64.0)));
        }
    }

    /// One translucent square in the middle, anti-aliased.
    fn middle(cx: &CGContext) {
        let c = Some(cx);
        let cg = crate::canvas_colors::srgb(Color(0x3366_9980));
        CGContext::set_fill_color_with_color(c, Some(&cg));
        CGContext::fill_rect(
            c,
            CGRect::new(CGPoint::new(10.3, 12.7), CGSize::new(40.0, 30.0)),
        );
    }

    fn mapped(spare: &SpareFloats) -> usize {
        spare.mapped.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[test]
    fn a_bitmap_in_kept_memory_has_nothing_of_the_last_one() {
        let spare = SpareFloats::empty();
        let want = pixels(&rasterized(Depth::Float, 64, 64, middle).unwrap());
        for round in 0..50 {
            let color = 0x0f0f_0f0f_u32.wrapping_mul(round * 2 + 1) | 0x80;
            spare
                .rasterized(Depth::Float, 64, 64, untidy(color))
                .unwrap();
            assert_eq!((spare.len(), mapped(&spare)), (1, 1), "round {round}");
            let image = spare.rasterized(Depth::Float, 64, 64, middle).unwrap();
            assert!(pixels(&image) == want, "round {round}");
        }
        // One of another size does not fit, and takes its place.
        spare.rasterized(Depth::Float, 32, 64, middle).unwrap();
        assert_eq!((spare.len(), mapped(&spare)), (1, 1));
        assert_eq!(spare.free()[0].len, 32 * 64 * 8);
        // Nor does a larger one fit in it.
        let image = spare.rasterized(Depth::Float, 64, 64, middle).unwrap();
        assert!(pixels(&image) == want);
        assert_eq!((spare.len(), mapped(&spare)), (1, 1));
        assert_eq!(spare.free()[0].len, 64 * 64 * 8);
        // Others need no floats.
        spare.rasterized(Depth::Byte, 32, 64, middle).unwrap();
        assert_eq!(spare.len(), 1);
        spare.clear();
        assert_eq!((spare.len(), mapped(&spare)), (0, 0));
        assert!(pixels(&spare.rasterized(Depth::Float, 64, 64, middle).unwrap()) == want);
        let count = spare.mapped.clone();
        drop(spare);
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn kept_memory_is_shared_by_threads_and_at_most_8_bitmaps() {
        let spare = SpareFloats::empty();
        let want = pixels(&rasterized(Depth::Float, 64, 64, middle).unwrap());
        let start = std::sync::Barrier::new(12);
        std::thread::scope(|s| {
            for _ in 0..12 {
                s.spawn(|| {
                    start.wait();
                    for _ in 0..200 {
                        let image = spare.rasterized(Depth::Float, 64, 64, middle).unwrap();
                        assert!(pixels(&image) == want);
                    }
                });
            }
        });
        assert!((1..=8).contains(&spare.len()), "{}", spare.len());
        assert_eq!(mapped(&spare), spare.len());
        // Cleared while others paint: nothing is left behind.
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..200 {
                        spare.rasterized(Depth::Float, 64, 64, middle).unwrap();
                    }
                });
            }
            s.spawn(|| (0..200).for_each(|_| spare.clear()));
        });
        spare.clear();
        assert_eq!(mapped(&spare), 0);
    }

    #[test]
    fn memory_a_context_still_has_is_not_kept() {
        let spare = SpareFloats::empty();
        let mut held = None;
        let paint = |cx: &CGContext| {
            // SAFETY: a live context, retained once more.
            held = Some(unsafe { CFRetained::retain(NonNull::from(cx)) });
        };
        spare.rasterized(Depth::Float, 64, 64, paint).unwrap();
        assert_eq!((spare.len(), mapped(&spare)), (0, 1));
        // It can still be painted into.
        middle(held.as_ref().unwrap());
        CGContext::flush(held.as_deref());
        drop(held);
        assert_eq!(mapped(&spare), 0);
    }

    /// Nothing here takes an image of the float bitmap itself. One that does
    /// must not see the next bitmap painted in the same memory.
    #[test]
    fn an_image_of_the_floats_keeps_its_pixels_when_their_memory_is_used_again() {
        let spare = SpareFloats::empty();
        // Read before its memory is used again, and only after.
        for read_first in [true, false] {
            let mut taken = None;
            let paint = |cx: &CGContext| {
                middle(cx);
                taken = CGBitmapContextCreateImage(Some(cx));
            };
            spare.rasterized(Depth::Float, 64, 64, paint).unwrap();
            let taken = taken.unwrap();
            let mut want = None;
            spare
                .rasterized(Depth::Float, 64, 64, |cx| {
                    middle(cx);
                    want = CGBitmapContextCreateImage(Some(cx)).map(|image| pixels(&image));
                })
                .unwrap();
            let want = want.unwrap();
            assert!(want.iter().any(|&b| b != 0));
            if read_first {
                assert!(pixels(&taken) == want);
            }
            for round in 0..4 {
                let color = 0x0f0f_0f0f_u32.wrapping_mul(round * 2 + 1) | 0x80;
                spare
                    .rasterized(Depth::Float, 64, 64, untidy(color))
                    .unwrap();
                assert!(pixels(&taken) == want, "read first {read_first}, {round}");
            }
        }
    }

    /// A translucent drawing of `size` in bands of 100 rows from `floats`.
    /// Every other band is painted over and left untidy ([`untidy`]), the
    /// others get one square. `each` is told of every context.
    fn banded(
        floats: &SpareFloats,
        size: (usize, usize),
        mut each: impl FnMut(usize, &CGContext),
    ) -> Vec<u8> {
        let mut band = 0;
        let image = in_bands(&[fill(0x1122_3380)], size, 1.0, 100, floats, |cx, d, _| {
            assert_eq!(d, Depth::Float);
            each(band, cx);
            // From the bitmap's corner, wherever the band is.
            let at = CGContext::ctm(Some(cx));
            CGContext::translate_ctm(Some(cx), -at.tx, -at.ty);
            if band % 2 == 0 {
                let c = Some(cx);
                let color = 0x0f0f_0f0f_u32.wrapping_mul(band as u32 * 2 + 1) | 0x80;
                let cg = crate::canvas_colors::srgb(Color(color));
                CGContext::set_fill_color_with_color(c, Some(&cg));
                let all = CGSize::new(size.0 as f64, size.1 as f64);
                CGContext::fill_rect(c, CGRect::new(CGPoint::ZERO, all));
                untidy(color)(cx);
            } else {
                middle(cx);
            }
            band += 1;
        });
        pixels(&image.unwrap())
    }

    /// [`banded`] with new memory for every band: each context is held.
    fn banded_in_new_memory(size: (usize, usize)) -> Vec<u8> {
        let floats = SpareFloats::empty();
        let mut held = Vec::new();
        let image = banded(&floats, size, |band, cx| {
            // None of the contexts before gave its memory back.
            assert_eq!((floats.len(), mapped(&floats)), (0, band + 1));
            // SAFETY: a live context, retained once more.
            held.push(unsafe { CFRetained::retain(NonNull::from(cx)) });
        });
        assert_eq!(held.len(), size.1.div_ceil(100));
        assert_eq!((floats.len(), mapped(&floats)), (0, held.len()));
        drop(held);
        assert_eq!(mapped(&floats), 0);
        image
    }

    #[test]
    fn bands_in_the_same_memory_have_nothing_of_the_last_one() {
        // Wide and narrow, with a last band as tall as the others, of a few
        // rows, and of one.
        for size in [(64, 500), (61, 437), (300, 401), (97, 101)] {
            let want = banded_in_new_memory(size);
            assert!(want.iter().any(|&b| b != 0) && want.contains(&0));
            let floats = SpareFloats::empty();
            let image = banded(&floats, size, |band, _| {
                assert_eq!((floats.len(), mapped(&floats)), (0, 1), "band {band}");
            });
            assert!(image == want, "{size:?}");
            // One mapping for all bands, and nothing is kept past the call.
            assert_eq!(floats.maps.load(std::sync::atomic::Ordering::SeqCst), 1);
            assert_eq!((floats.len(), mapped(&floats)), (0, 0), "{size:?}");
        }
    }

    #[test]
    fn bands_painted_within_a_band_have_memory_of_their_own() {
        let (outer, inner) = ((64, 437), (61, 301));
        let (want, want_inner) = (banded_in_new_memory(outer), banded_in_new_memory(inner));
        let floats = SpareFloats::empty();
        let image = banded(&floats, outer, |_, _| {
            // As an app's canvas would, and even from the same memory.
            assert!(banded(&SpareFloats::empty(), inner, |_, _| {}) == want_inner);
            assert!(banded(&floats, inner, |_, _| {}) == want_inner);
        });
        assert!(image == want);
        assert_eq!((floats.len(), mapped(&floats)), (0, 0));
    }

    #[test]
    fn a_band_that_fails_leaves_no_memory_behind() {
        let floats = SpareFloats::empty();
        let size = (64, 437);
        // Painting itself reports nothing; it can only panic.
        let painted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            banded(&floats, size, |band, _| assert!(band < 2, "stops here"))
        }));
        assert!(painted.is_err());
        assert_eq!((floats.len(), mapped(&floats)), (0, 0));
        // And an error after some was painted.
        let failed = floats.painted(64, 132, |cx| {
            untidy(0x3366_99ff)(cx);
            Err::<(), _>(RenderFailure::from("fails"))
        });
        assert!(failed.is_err());
        assert_eq!((floats.len(), mapped(&floats)), (0, 0));
        assert!(banded(&floats, size, |_, _| {}) == banded_in_new_memory(size));
    }

    #[test]
    fn trimming_clears_the_floats_of_every_canvas() {
        let canvases = [SpareFloats::new(), SpareFloats::new()];
        for spare in &canvases {
            spare.rasterized(Depth::Float, 64, 64, middle).unwrap();
            assert_eq!((spare.len(), mapped(spare)), (1, 1));
        }
        trim();
        for spare in &canvases {
            assert_eq!((spare.len(), mapped(spare)), (0, 0));
            // It works on.
            spare.rasterized(Depth::Float, 64, 64, middle).unwrap();
            assert_eq!(spare.len(), 1);
        }
        // Those of canvases that are gone are forgotten.
        let gone = canvases.each_ref().map(Arc::downgrade);
        drop(canvases);
        assert!(gone.iter().all(|g| g.upgrade().is_none()));
        let _last = SpareFloats::new();
        let listed = SPARE.lock().unwrap();
        assert!(!listed.iter().any(|s| gone.iter().any(|g| g.ptr_eq(s))));
    }

    #[test]
    fn floats_there_is_no_memory_for_are_too_large() {
        let spare = SpareFloats::empty();
        for (width, height) in [(usize::MAX / 4, 2), (1 << 40, 1 << 20)] {
            let failed = spare.rasterized(Depth::Float, width, height, |_| panic!("painted"));
            assert!(matches!(failed, Err(RenderFailure::TooLarge(_))));
        }
        assert_eq!((spare.len(), mapped(&spare)), (0, 0));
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
        // All others, against exact arithmetic.
        let value = |h: u16| {
            let (exponent, fraction) = (i32::from(h >> 10 & 0x1f), f64::from(h & 0x3ff));
            match exponent {
                0 => fraction * 2f64.powi(-24),
                e => (1024.0 + fraction) * 2f64.powi(e - 25),
            }
        };
        let off: Vec<u16> = (0..=0x3c00)
            .filter(|h| f64::from(byte(*h)) != (value(*h) * 255.0).round())
            .collect();
        assert_eq!(off, [0x1805, 0x1806, 0x1807, 0x1e07]);
        for h in off {
            let above = (value(h) * 255.0).fract() - 0.5;
            assert!((0.0..0.002).contains(&above), "{h:#06x}: {above}");
        }
        assert!((0x3c00..=0x7c00).all(|h| byte(h) == 255), "over 1");
        assert!((0x7c01..=0xffff).all(|h| byte(h) == 0), "NaN, negative");
    }

    /// The ways to convert a row here, whichever [`narrow_row`] picks.
    fn conversions() -> Vec<(&'static str, NarrowRow)> {
        vec![
            ("its own", narrow_row()),
            ("plain", narrow_row_plain),
            #[cfg(target_arch = "aarch64")]
            ("fp16", |from, to| {
                assert!(std::arch::is_aarch64_feature_detected!("fp16"));
                // SAFETY: checked above.
                unsafe { narrow_row_fp16(from, to) }
            }),
        ]
    }

    #[test]
    fn every_half_float_is_the_same_byte_either_way() {
        // Each in every channel of a pixel.
        for (name, convert) in conversions() {
            for channel in 0..4 {
                let from: Vec<[u16; 4]> = (0..=u16::MAX - 3)
                    .step_by(4)
                    .map(|h| std::array::from_fn(|c| h + ((c + channel) % 4) as u16))
                    .collect();
                let mut to = vec![[0; 4]; from.len()];
                convert(&from, &mut to);
                for (&[r, g, b, a], to) in from.iter().zip(to) {
                    let want = [byte(b), byte(g), byte(r), byte(a)];
                    assert_eq!(to, want, "{name}: {r:#06x} {g:#06x} {b:#06x} {a:#06x}");
                }
            }
        }
    }

    #[test]
    fn rows_of_every_width_are_converted_to_their_ends() {
        let from: Vec<[u16; 4]> = (0..40u16)
            .map(|i| std::array::from_fn(|c| 0x3000 + i * 71 + c as u16 * 13))
            .collect();
        for (name, convert) in conversions() {
            for width in 0..=33 {
                // From any pixel: rows start where they do.
                for first in 0..4 {
                    let mut to = [[7; 4]; 40];
                    convert(&from[first..first + width], &mut to[first..first + width]);
                    for (i, to) in to.iter().enumerate() {
                        let [r, g, b, a] = from[i];
                        let inside = (first..first + width).contains(&i);
                        let want = if inside {
                            [b, g, r, a].map(byte)
                        } else {
                            [7; 4]
                        };
                        assert_eq!(*to, want, "{name}: {width} from {first}, pixel {i}");
                    }
                }
            }
        }
    }

    /// The half floats of a float bitmap, to write.
    fn halves(cx: &mut CFRetained<CGContext>) -> &mut [[u16; 4]] {
        let c = Some(&**cx);
        let (width, height) = (CGBitmapContextGetWidth(c), CGBitmapContextGetHeight(c));
        assert_eq!(CGBitmapContextGetBytesPerRow(c), width * 8);
        // SAFETY: the context's own pixels, which nothing else uses in a
        // test, for as long as it lives.
        unsafe { std::slice::from_raw_parts_mut(CGBitmapContextGetData(c).cast(), width * height) }
    }

    /// The bytes of a [`Narrowed`], and the ranges of them whose pages are
    /// in memory.
    fn bytes_in_memory(narrowed: &Narrowed) -> (&[u8], Vec<Range<usize>>) {
        let b = Some(&*narrowed.bytes);
        let len = CGBitmapContextGetBytesPerRow(b) * CGBitmapContextGetHeight(b);
        let data = CGBitmapContextGetData(b).cast::<u8>();
        // SAFETY: asks for the size of a page; then for the state of those
        // the bitmap is on, a byte for each. Its bytes are read after that.
        unsafe {
            let page = libc::sysconf(libc::_SC_PAGESIZE) as usize;
            // Core Graphics may have something before the pixels.
            let before = data as usize % page;
            let mut pages = vec![0; (before + len).div_ceil(page)];
            let start = data.sub(before).cast();
            assert_eq!(libc::mincore(start, before + len, pages.as_mut_ptr()), 0);
            let there = pages.iter().enumerate();
            let there = there.filter(|(_, p)| **p & libc::MINCORE_INCORE as i8 != 0);
            let there = there.map(|(i, _)| {
                (i * page).saturating_sub(before)..((i + 1) * page - before).min(len)
            });
            let there = there.collect();
            (std::slice::from_raw_parts(data, len), there)
        }
    }

    #[test]
    fn rows_with_nothing_in_them_take_no_memory() {
        // A row is a page or more, on every processor.
        let (width, rows) = (4096, 64);
        let mut float = float_context(width, rows).unwrap();
        let mut narrowed = Narrowed::new(width, rows * 2).unwrap();
        // The first and last pixel of a row, and one in the middle.
        for (row, x) in [(3, 0), (20, width - 1), (41, 2000)] {
            halves(&mut float)[row * width + x] = [0x3c00; 4];
        }
        narrowed.append(&float, 0..rows).unwrap();
        // The last rows of a bitmap, all empty but one.
        halves(&mut float).fill([0; 4]);
        halves(&mut float)[(rows - 1) * width] = [0x3c00; 4];
        narrowed.append(&float, 0..rows).unwrap();
        let painted = [3, 20, 41, 127];
        let (bytes, there) = bytes_in_memory(&narrowed);
        let row = width * 4;
        for painted in painted {
            let at = painted * row;
            assert!(there.iter().any(|p| p.contains(&at)), "row {painted}");
        }
        for page in there {
            // The first has what Core Graphics keeps before the pixels.
            let painted = painted.iter().map(|r| r * row..(r + 1) * row);
            let mut met = painted.filter(|r| r.start < page.end && page.start < r.end);
            assert!(page.start == 0 || met.next().is_some(), "{page:?}");
        }
        for (row, bytes) in bytes.chunks(width * 4).enumerate() {
            let set = bytes.iter().filter(|&&b| b == 255).count();
            let zero = bytes.iter().filter(|&&b| b == 0).count();
            let want = if painted.contains(&row) { 4 } else { 0 };
            assert_eq!((set, zero), (want, bytes.len() - want), "row {row}");
        }
    }

    #[test]
    fn a_row_is_empty_only_when_all_its_bits_are_zero() {
        for width in [0, 1, 63, 64, 65, 127, 128, 200] {
            let mut row = vec![[0; 4]; width];
            assert!(is_empty(&row), "{width}");
            for x in 0..width {
                for channel in 0..4 {
                    // One, the least, negative zero, NaN and infinity.
                    for half in [0x3c00, 1, 0x8000, 0x7e00, 0xfe00, 0x7c00] {
                        row[x][channel] = half;
                        assert!(!is_empty(&row), "{width}: {half:#06x} in {x}");
                    }
                    row[x][channel] = 0;
                }
            }
        }
    }

    #[test]
    fn rows_come_out_as_converted_one_by_one() {
        // What rounds to nothing, what is nothing in other bits, erased and
        // never painted: all transparent, between rows that are not.
        let kinds: [[u16; 4]; 8] = [
            [0; 4],
            [0x3800, 0x3400, 0, 0x3c00],
            [0x8000; 4],
            [0x7e00, 0, 0xfe00, 0],
            [0; 4],
            [1; 4],
            [0, 0, 0, 0x3c00],
            [0xbc00; 4],
        ];
        for width in [1, 63, 64, 65, 130] {
            let rows = kinds.len();
            let mut float = float_context(width, rows).unwrap();
            for (row, kind) in halves(&mut float).chunks_mut(width).zip(kinds) {
                row[width - 1] = kind;
            }
            let mut want = vec![[9; 4]; width * rows];
            for (from, to) in halves(&mut float).chunks(width).zip(want.chunks_mut(width)) {
                narrow_row_plain(from, to);
            }
            // In one go and in parts, with a last one of a single row.
            for ends in [&[8][..], &[3, 7, 8]] {
                let mut narrowed = Narrowed::new(width, rows).unwrap();
                let mut start = 0;
                for &end in ends {
                    narrowed.append(&float, start..end).unwrap();
                    start = end;
                }
                assert_eq!(pixels(&narrowed.image().unwrap()), want.as_flattened());
            }
        }
    }

    #[test]
    fn what_is_painted_and_erased_is_transparent() {
        let clear_all = |cx: &CGContext| {
            untidy(0x3366_99ff)(cx);
            CGContext::restore_g_state(Some(cx));
            let all = CGRect::new(CGPoint::ZERO, CGSize::new(64.0, 64.0));
            CGContext::clear_rect(Some(cx), all);
        };
        let nothing = pixels(&rasterized(Depth::Float, 64, 64, |_| {}).unwrap());
        assert!(nothing.iter().all(|&b| b == 0));
        let spare = SpareFloats::empty();
        for _ in 0..2 {
            let image = spare.rasterized(Depth::Float, 64, 64, clear_all).unwrap();
            assert!(pixels(&image) == nothing);
        }
        // One band of a canvas.
        let mut band = 0;
        let floats = SpareFloats::empty();
        let image = in_bands(
            &[fill(0x1122_3380)],
            (64, 437),
            1.0,
            100,
            &floats,
            |cx, _, _| {
                let at = CGContext::ctm(Some(cx));
                CGContext::translate_ctm(Some(cx), -at.tx, -at.ty);
                if band == 1 {
                    clear_all(cx)
                } else {
                    middle(cx)
                }
                band += 1;
            },
        );
        let image = pixels(&image.unwrap());
        let rows: Vec<bool> = image
            .chunks(64 * 4)
            .map(|r| r.iter().any(|&b| b != 0))
            .collect();
        assert!(rows[100..200].iter().all(|&painted| !painted));
        assert!(rows[..100].contains(&true) && rows[200..300].contains(&true));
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
        let mut narrowed = Narrowed::new(256, 1).unwrap();
        narrowed.append(&float, 0..1).unwrap();
        assert_eq!(
            pixels(&image(&bytes).unwrap()),
            pixels(&narrowed.image().unwrap()),
        );
    }

    /// A `side` × `side` image of `color` (red, green, blue, alpha) in the
    /// Display P3 space, 16 bits a channel.
    fn p3(side: usize, color: [CGFloat; 4]) -> CFRetained<CGImage> {
        // SAFETY: an extern static Core Graphics defines, read once.
        let name = unsafe { objc2_core_graphics::kCGColorSpaceDisplayP3 };
        let space = CGColorSpace::with_name(Some(name)).unwrap();
        // SAFETY: null data makes Core Graphics allocate the bitmap; 16 bits
        // a component and 8 bytes a pixel match the layout.
        let cx = unsafe {
            CGBitmapContextCreateWithData(
                std::ptr::null_mut(),
                side,
                side,
                16,
                side * 8,
                Some(&space),
                CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order16Little.0,
                None,
                std::ptr::null_mut(),
            )
        }
        .unwrap();
        // SAFETY: four components, as the space's colors have.
        let color = unsafe { CGColor::new(Some(&space), color.as_ptr()) }.unwrap();
        CGContext::set_fill_color_with_color(Some(&cx), Some(&color));
        let side = side as CGFloat;
        CGContext::fill_rect(
            Some(&cx),
            CGRect::new(CGPoint::ZERO, CGSize::new(side, side)),
        );
        CGBitmapContextCreateImage(Some(&cx)).unwrap()
    }

    /// An image can have colors sRGB has not. 8 bits cut them where the image
    /// is painted, before what is painted over it.
    #[test]
    fn colors_outside_srgb_are_cut_before_the_next_paint_as_in_8_bits() {
        let all = CGRect::new(CGPoint::ZERO, CGSize::new(16.0, 16.0));
        for color in [
            [0.0, 1.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 1.0, 1.0, 1.0],
            [1.0, 0.0, 1.0, 0.5],
            [0.2, 0.9, 0.1, 0.8],
        ] {
            let image = p3(16, color);
            for over in [0x0000_0080, 0xffff_ff80, 0x3366_99c0, 0xff00_0040] {
                let paint = |cx: &CGContext| {
                    CGContext::draw_image(Some(cx), all, Some(&image));
                    let cg = crate::canvas_colors::srgb(Color(over));
                    CGContext::set_fill_color_with_color(Some(cx), Some(&cg));
                    CGContext::fill_rect(Some(cx), all);
                };
                let bytes = pixels(&rasterized(Depth::Byte, 16, 16, paint).unwrap());
                let floats = pixels(&rasterized(Depth::Float, 16, 16, paint).unwrap());
                let off = bytes.iter().zip(&floats).map(|(a, b)| a.abs_diff(*b));
                let most = off.max().unwrap();
                assert!(
                    most <= 2,
                    "{color:?} under {over:08x}: {most} levels, {:?} in floats, {:?} in bytes",
                    &floats[..4],
                    &bytes[..4],
                );
            }
        }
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
            CanvasOp::Composite(Composite::Lighter),
        ] {
            // Set within a `save` that ends counts too.
            let ops = [CanvasOp::Save, op.clone(), CanvasOp::Restore];
            assert_eq!(depth(&ops), Depth::Float, "{op:?}");
        }
        for mode in [Composite::Luminosity, Composite::Hue, Composite::ColorBurn] {
            let ops = [fill(0x11223380), CanvasOp::Composite(mode), fill(0x80)];
            assert_eq!(depth(&ops), Depth::ByteInTurn, "{mode:?}");
        }
    }
}
