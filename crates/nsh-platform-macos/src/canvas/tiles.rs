//! A long drawing panned as a whole (and maybe zoomed,
//! [`nsh_core::canvas::tiles`]) shown as tiles: each rasterized once on a
//! global queue at a zoom level, and a pan or zoom only moves and scales
//! them (a transform on the layer holding them), without replaying the
//! drawing on the main thread.
//!
//! The view's layer gets a clipping layer where the content layer would be
//! ([`TileLayers`]), holding a container transformed by the pan and the
//! zoom; each tile is a sublayer of it, at its area in content points,
//! showing a [`TILE_PX`]-pixel `CGImage`. A frame plans with
//! [`TileCache::plan`]: tiles not ready are stood in for by others (another
//! level's, the previous drawing's) and rasterized meanwhile, at most
//! [`MAX_JOBS`] at a time, the nearest to the view's center first. The
//! level follows the zoom once it has rested [`SETTLE_MS`].
//!
//! Other slots are shown once they rest [`SETTLE_MS`]
//! ([`CanvasState::set_tiled_args`]): then, as for a new drawing or an
//! image that loaded, the tiles are rasterized again while the old ones
//! stand in. Tiles replay with the images loaded when they started.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use dispatch2::{
    DispatchQueue, DispatchQueueGlobalPriority, DispatchTime, GlobalQueueIdentifier,
    MainThreadBound,
};
use nsh_core::{
    animation::AnimationValue,
    canvas::{
        CanvasOp, Drawing, Num,
        tiles::{
            MIN_TILED_OPS, PanZoom, SETTLE_MS, TILE_BUDGET_BYTES, TILE_PX, TileCache, TileKey,
            content_bounds, fitting_level, level_for, tile_transform, tiles_enabled, visible_tiles,
        },
    },
    geometry::{Bounds, Point, Points, Size, size},
};
use nsh_platform_apple::canvas_image::bitmap_context;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::NSView;
use objc2_core_foundation::{CFRetained, CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreateImage, CGContext, CGImage};
use objc2_quartz_core::{CALayer, CATransform3D};
use rustc_hash::FxHashMap;

use super::{CanvasState, Replay, slot_number};
use crate::{image::CanvasBitmap, view::NshView};

/// How many tiles of a canvas are rasterized at once: enough to use a few
/// cores, few enough that the ones nearest the view's center, asked for
/// first, are not queued behind the rest.
const MAX_JOBS: usize = 4;

/// The bytes of a tile's pixels.
const TILE_BYTES: usize = (TILE_PX * TILE_PX * 4) as usize;

/// The content of a drawing whose bounds are unknown: tiles are then
/// limited by the view only.
const EVERYWHERE: f32 = 1e7;

/// Whether `ops`, panned by `pz` (`nsh_core::canvas::tiles::pan_zoom`),
/// are drawn as tiles: with at least [`MIN_TILED_OPS`] operations after
/// the pan, unless `NSH_CANVAS_TILES=0`.
fn tiled(ops: &[CanvasOp], pz: &PanZoom) -> bool {
    tiles_enabled() && ops.len() - (pz.index + 1) >= MIN_TILED_OPS
}

/// A canvas drawn as tiles ([`CanvasState::tiled`]).
pub(super) struct TiledCanvas {
    /// Tells this canvas's rasterized tiles from those of one made since
    /// (the cache's epochs start again).
    id: u64,
    pz: PanZoom,
    /// The first operation of the content: after the pan, and the zoom.
    start: usize,
    generation: u64,
    cache: TileCache<CFRetained<CGImage>>,
    /// What the content paints, in content points.
    content: Bounds<Points>,
    /// The slot values the tiles show: those other than the pan's and the
    /// zoom's change the tiles only once they rest ([`SETTLE_MS`]).
    shown_args: Vec<Option<AnimationValue>>,
    /// Another slot changed since the last frame.
    args_changed: bool,
    /// When other slots last changed, while the tiles do not show them.
    quiet_since: Option<Instant>,
    /// The cache's epoch, for jobs to skip a tile no longer wanted.
    current: Arc<AtomicU64>,
    /// How often the tiles were made to show new values (tests count it).
    #[cfg(test)]
    invalidations: u32,
    /// The level tiles are rasterized at: `None` before the first frame.
    level: Option<i32>,
    /// The zoom of the last frame, and when it last changed.
    zoom: f32,
    zoomed_at: Option<Instant>,
    /// Device pixels per point, 0 until the view says.
    pixel_ratio: f32,
    /// The tiles being rasterized, by the epoch they started for.
    pending: Vec<(u64, TileKey)>,
    /// A timer waits for the zoom to rest.
    settling: bool,
    layers: Option<TileLayers>,
}

impl TiledCanvas {
    fn new(pz: PanZoom) -> Self {
        static IDS: AtomicU64 = AtomicU64::new(0);
        TiledCanvas {
            id: IDS.fetch_add(1, Ordering::Relaxed),
            pz,
            start: Self::content_start(pz),
            generation: 0,
            cache: TileCache::new(TILE_BUDGET_BYTES),
            content: everywhere(),
            shown_args: Vec::new(),
            args_changed: false,
            quiet_since: None,
            current: Arc::default(),
            #[cfg(test)]
            invalidations: 0,
            level: None,
            zoom: f32::NAN,
            zoomed_at: None,
            pixel_ratio: 0.0,
            pending: Vec::new(),
            settling: false,
            layers: None,
        }
    }

    /// The first operation after the pan, and the zoom.
    fn content_start(pz: PanZoom) -> usize {
        pz.index + 1 + usize::from(pz.zoom.is_some())
    }

    /// Whether slot `k` is the pan's or the zoom's.
    fn owns(&self, k: u16) -> bool {
        [Some(self.pz.x), Some(self.pz.y), self.pz.zoom].contains(&Some(Num::Slot(k)))
    }

    /// What the tiles show changed (a new drawing, other slots at `args`):
    /// the tiles so far stand in until the new ones are ready.
    fn invalidate(&mut self, ops: &[CanvasOp], args: &[Option<AnimationValue>]) {
        self.generation += 1;
        self.cache.set_drawing(self.generation);
        self.shown_args.clear();
        self.shown_args.extend_from_slice(args);
        self.args_changed = false;
        self.quiet_since = None;
        self.content = content_bounds(ops, &self.pz, |s| slot_number(&self.shown_args, s))
            .unwrap_or_else(everywhere);
        #[cfg(test)]
        {
            self.invalidations += 1;
        }
    }

    /// The pan, in the view's points, and the zoom now.
    fn pan_zoom_now(&self, args: &[Option<AnimationValue>]) -> ((f32, f32), f32) {
        let n = |v: Num| v.get(|s| slot_number(args, s));
        ((n(self.pz.x), n(self.pz.y)), self.pz.zoom.map_or(1.0, n))
    }
}

fn everywhere() -> Bounds<Points> {
    Bounds {
        origin: Point::new(Points(-EVERYWHERE), Points(-EVERYWHERE)),
        size: Size::new(Points(2.0 * EVERYWHERE), Points(2.0 * EVERYWHERE)),
    }
}

/// What a frame of a tiled canvas shows.
pub(super) struct Composite {
    size: CGSize,
    /// The pan, rounded to device pixels, and the zoom.
    pan: (f64, f64),
    zoom: f64,
    /// The level the tiles are planned at.
    pub(super) level: i32,
    /// The tiles, stand-ins first, with their areas in content points.
    pub(super) tiles: Vec<(TileKey, CFRetained<CGImage>, CGRect)>,
}

/// A frame of a tiled canvas ([`CanvasState::tile_frame`]).
pub(super) struct Frame {
    pub(super) composite: Composite,
    /// The tiles to rasterize now.
    pub(super) jobs: Vec<Job>,
    /// When to plan again for the zoom's level, once it rests.
    pub(super) settle_in: Option<Duration>,
}

/// What tiles replay: the drawing, its loaded images and the slot values
/// the tiles show.
struct Snapshot {
    drawing: Arc<Drawing>,
    images: FxHashMap<Arc<str>, Option<CanvasBitmap>>,
    args: Vec<Option<AnimationValue>>,
}

/// A tile to rasterize.
pub(super) struct Job {
    canvas: u64,
    epoch: u64,
    /// The canvas's epoch now: a tile of an earlier one is not drawn.
    current: Arc<AtomicU64>,
    key: TileKey,
    pixel_ratio: f32,
    pz: PanZoom,
    start: usize,
    snapshot: Arc<Snapshot>,
}

/// A rasterized tile.
pub(super) struct Done {
    canvas: u64,
    epoch: u64,
    key: TileKey,
    image: Option<CFRetained<CGImage>>,
}

// SAFETY: a job is moved to one thread and used there, its result moved
// back to the main thread. Its `Snapshot` is shared by the jobs of a frame,
// read concurrently on several threads: that holds only immutable data
// (drawings and slot values are plain data; Core Graphics images are
// immutable and thread-safe) and Core Foundation's reference counts are
// atomic, so sharing it is as sound as if it were `Sync`.
unsafe impl Send for Job {}
// SAFETY: as for `Job`.
unsafe impl Send for Done {}

impl Job {
    /// Rasterizes the tile (on any thread).
    pub(super) fn run(self) -> Done {
        // Not wanted any more (other slots or a new drawing since): its
        // result would be dropped.
        if self.current.load(Ordering::Relaxed) != self.epoch {
            return Done {
                canvas: self.canvas,
                epoch: self.epoch,
                key: self.key,
                image: None,
            };
        }
        let image = self.paint();
        if image.is_none() {
            log::warn!("canvas: a tile could not be rasterized");
        }
        Done {
            canvas: self.canvas,
            epoch: self.epoch,
            key: self.key,
            image,
        }
    }

    fn paint(&self) -> Option<CFRetained<CGImage>> {
        let px = TILE_PX as usize;
        let cx = bitmap_context(px, px).ok()?;
        let c = Some(&*cx);
        // Its pixels, y down.
        CGContext::translate_ctm(c, 0.0, px as CGFloat);
        CGContext::scale_ctm(c, 1.0, -1.0);
        // Shadows fall in the view's points, as on the canvas.
        let pr = f64::from(self.pixel_ratio);
        let base = CGAffineTransform {
            a: pr,
            b: 0.0,
            c: 0.0,
            d: -pr,
            tx: 0.0,
            ty: px as CGFloat,
        };
        // Content points to the tile's pixels, in place of the pan and zoom.
        let [a, b, c_, d, tx, ty] = tile_transform(self.key, self.pixel_ratio);
        CGContext::concat_ctm(
            c,
            CGAffineTransform {
                a,
                b,
                c: c_,
                d,
                tx,
                ty,
            },
        );
        let s = &self.snapshot;
        let canvas = CanvasState {
            drawing: Some(s.drawing.clone()),
            images: s.images.clone(),
            args: s.args.clone(),
            ..CanvasState::default()
        };
        let ops = &s.drawing.ops;
        let mut replay = Replay::new(&cx, &canvas, base);
        // What comes before the pan only sets the state (`pan_zoom`).
        for op in ops[..self.pz.index].iter().chain(&ops[self.start..]) {
            replay.op(op);
        }
        drop(replay);
        CGBitmapContextCreateImage(c)
    }
}

impl CanvasState {
    /// Draws `drawing`, panned by `pz` (`pan_zoom`), as tiles, or not
    /// ([`tiled`]).
    pub(super) fn set_tiled(&mut self, drawing: &Drawing, pz: Option<PanZoom>) {
        let Some(pz) = pz.filter(|pz| tiled(&drawing.ops, pz)) else {
            self.tiled = None;
            return;
        };
        let t = match &mut self.tiled {
            // The tiles so far stand in for the new drawing's: both are
            // in the space after the pan and the zoom.
            Some(t) => {
                t.pz = pz;
                t.start = TiledCanvas::content_start(pz);
                t
            }
            tiled => tiled.insert(Box::new(TiledCanvas::new(pz))),
        };
        t.invalidate(&drawing.ops, &self.args);
    }

    /// An image the drawing names loaded: tiles are rasterized again.
    pub(super) fn tiled_images_changed(&mut self) {
        if let Some(t) = self.tiled.as_deref_mut() {
            t.cache.mark_stale();
        }
    }

    /// Stores animated `values` for a tiled canvas; whether its frame
    /// changes ([`update`]). A pan or zoom only moves the tiles. Other
    /// slots (a line width following the zoom, a pulsing highlight) are
    /// shown once they rest [`SETTLE_MS`] ([`Self::tile_frame`]): tiles
    /// rasterized again on every frame of an animation would be dropped
    /// before they are done. Only a slot's first value shows at once.
    pub(super) fn set_tiled_args(&mut self, values: &[(u16, AnimationValue)]) -> bool {
        let Some(t) = self.tiled.as_deref_mut() else {
            return false;
        };
        let (mut changed, mut first) = (false, false);
        for &(k, value) in values {
            if self.args.get(k as usize).copied().flatten() != Some(value) {
                changed = true;
                if !t.owns(k) {
                    t.args_changed = true;
                    first |= t.shown_args.get(k as usize).copied().flatten().is_none();
                }
            }
        }
        super::store(&mut self.args, values);
        if first && let Some(drawing) = &self.drawing {
            t.invalidate(&drawing.ops, &self.args);
        }
        changed
    }

    /// Plans a frame of a tiled canvas of `view` points at `pixel_ratio`
    /// device pixels each: the tiles to show and those to rasterize.
    pub(super) fn tile_frame(
        &mut self,
        view: CGSize,
        pixel_ratio: f32,
        now: Instant,
    ) -> Option<Frame> {
        let CanvasState {
            drawing,
            args,
            images,
            tiled,
            ..
        } = self;
        let drawing = drawing.as_ref()?;
        let t = tiled.as_deref_mut()?;
        let (pan, zoom) = t.pan_zoom_now(args);
        if pixel_ratio != t.pixel_ratio {
            t.pixel_ratio = pixel_ratio;
            t.cache.set_pixel_ratio(pixel_ratio);
        }
        if zoom != t.zoom {
            if t.level.is_some() {
                t.zoomed_at = Some(now);
            }
            t.zoom = zoom;
        }
        // Rasterized at the zoom's level once it rests; until then the
        // tiles of the level so far scale.
        let wanted = level_for(zoom);
        let mut settle_in = None;
        let level = match t.level {
            Some(level) if level != wanted => {
                let rest = t.zoomed_at.map_or(Duration::ZERO, |at| {
                    (at + Duration::from_millis(SETTLE_MS)).saturating_duration_since(now)
                });
                if rest.is_zero() {
                    wanted
                } else {
                    settle_in = Some(rest);
                    level
                }
            }
            _ => wanted,
        };
        t.level = Some(level);
        // Other slots, once they rest.
        if t.args_changed {
            t.args_changed = false;
            t.quiet_since = Some(now);
        }
        if let Some(at) = t.quiet_since {
            let rest = (at + Duration::from_millis(SETTLE_MS)).saturating_duration_since(now);
            if rest.is_zero() {
                t.invalidate(&drawing.ops, args);
            } else {
                settle_in = Some(settle_in.map_or(rest, |s: Duration| s.min(rest)));
            }
        }
        let points = size(Points(view.width as f32), Points(view.height as f32));
        let level = fitting_level(points, zoom, level, pixel_ratio, t.content);
        let visible = if view.width > 0.0 && view.height > 0.0 && pixel_ratio > 0.0 {
            visible_tiles(points, pan, zoom, level, pixel_ratio, t.content)
        } else {
            Vec::new()
        };
        let epoch = t.cache.epoch();
        t.current.store(epoch, Ordering::Relaxed);
        let plan = t.cache.plan(&visible);
        let tiles = plan
            .draw
            .iter()
            .map(|(key, image, area)| {
                let area = CGRect::new(
                    CGPoint::new(area.origin.x.0.into(), area.origin.y.0.into()),
                    CGSize::new(area.size.width.0.into(), area.size.height.0.into()),
                );
                (*key, (*image).clone(), area)
            })
            .collect();
        let missing = plan.missing;
        let mut jobs = Vec::new();
        let mut snapshot = None;
        // Jobs of earlier epochs end soon (they skip their tile) and do
        // not hold back the current one's.
        let mut running = t.pending.iter().filter(|p| p.0 == epoch).count();
        for &key in &missing {
            if running >= MAX_JOBS {
                break;
            }
            if t.pending.contains(&(epoch, key)) {
                continue;
            }
            t.pending.push((epoch, key));
            running += 1;
            let snapshot = snapshot
                .get_or_insert_with(|| {
                    Arc::new(Snapshot {
                        drawing: drawing.clone(),
                        images: images.clone(),
                        args: t.shown_args.clone(),
                    })
                })
                .clone();
            jobs.push(Job {
                canvas: t.id,
                epoch,
                current: t.current.clone(),
                key,
                pixel_ratio,
                pz: t.pz,
                start: t.start,
                snapshot,
            });
        }
        // Whole device pixels: a tile rasterized at the zoom shows sharp.
        let pr = f64::from(pixel_ratio).max(1.0);
        let snap = |v: f32| (f64::from(v) * pr).round() / pr;
        Some(Frame {
            composite: Composite {
                size: view,
                pan: (snap(pan.0), snap(pan.1)),
                zoom: zoom.into(),
                level,
                tiles,
            },
            jobs,
            settle_in,
        })
    }

    /// A tile was rasterized ([`Job::run`]).
    pub(super) fn tile_done(&mut self, done: Done) {
        let Some(t) = self.tiled.as_deref_mut() else {
            return;
        };
        if t.id != done.canvas {
            return;
        }
        t.pending.retain(|&p| p != (done.epoch, done.key));
        if let Some(image) = done.image {
            t.cache.insert(done.epoch, done.key, image, TILE_BYTES);
        }
    }
}

/// Shows a tiled canvas's frame in `view`, rasterizing the tiles it lacks;
/// `full`: the view's pixel ratio is read again (it was drawn, resized or
/// rescaled; a pan keeps the last). Whether the canvas is tiled (as far as
/// can be told: AppKit may rescale a view while its state is borrowed).
pub(crate) fn update(view: &NshView, full: bool) -> bool {
    let pixel_ratio = {
        let Some(state) = view.try_state() else {
            return false;
        };
        match state.canvas.as_ref().and_then(|c| c.tiled.as_ref()) {
            None => return false,
            Some(t) if !full && 0.0 < t.pixel_ratio => Some(t.pixel_ratio),
            Some(_) => None,
        }
    };
    let pixel_ratio = pixel_ratio.unwrap_or_else(|| view.tile_pixel_ratio() as f32);
    let size = view.ns().frame().size;
    let host = view.ns().layer();
    let (jobs, settle) = {
        let Some(mut state) = view.try_state_mut() else {
            return true;
        };
        let Some(c) = state.canvas.as_deref_mut() else {
            return true;
        };
        let Some(frame) = c.tile_frame(size, pixel_ratio, Instant::now()) else {
            return true;
        };
        let Some(t) = c.tiled.as_deref_mut() else {
            return true;
        };
        let layers = t.layers.get_or_insert_with(TileLayers::new);
        layers.apply(&frame.composite);
        if let Some(host) = &host {
            layers.attach(host);
        }
        let settle = frame.settle_in.filter(|_| !t.settling);
        if settle.is_some() {
            t.settling = true;
        }
        (frame.jobs, settle)
    };
    let mtm = MainThreadMarker::from(view.ns());
    for job in jobs {
        let weak = MainThreadBound::new(objc2::rc::Weak::new(view.ns()), mtm);
        DispatchQueue::global_queue(GlobalQueueIdentifier::Priority(
            DispatchQueueGlobalPriority::Default,
        ))
        .exec_async(move || {
            let done = job.run();
            DispatchQueue::main().exec_async(move || {
                let mtm = MainThreadMarker::new().expect("the main queue");
                let Some(view) = loaded(weak.into_inner(mtm)) else {
                    return;
                };
                if let Some(c) = view.state_mut().canvas.as_deref_mut() {
                    c.tile_done(done);
                }
                update(&view, false);
            });
        });
    }
    if let Some(rest) = settle {
        let weak = MainThreadBound::new(objc2::rc::Weak::new(view.ns()), mtm);
        let when = DispatchTime::NOW.time(rest.as_nanos().try_into().unwrap_or(i64::MAX));
        let _ = DispatchQueue::main().after(when, move || {
            let mtm = MainThreadMarker::new().expect("the main queue");
            let Some(view) = loaded(weak.into_inner(mtm)) else {
                return;
            };
            if let Some(t) = view
                .state_mut()
                .canvas
                .as_deref_mut()
                .and_then(|c| c.tiled.as_deref_mut())
            {
                t.settling = false;
            }
            update(&view, false);
        });
    }
    true
}

fn loaded(weak: objc2::rc::Weak<NSView>) -> Option<NshView> {
    weak.load().and_then(|v| NshView::from_ns(&v))
}

/// The layers showing a tiled canvas: a layer clipping to the view, a
/// container moved and scaled by the pan and zoom, and a sublayer of it per
/// tile, reused from frame to frame.
pub(super) struct TileLayers {
    clip: Retained<CALayer>,
    container: Retained<CALayer>,
    shown: FxHashMap<TileKey, Shown>,
    /// Hidden tile layers, to show other tiles.
    spare: Vec<Retained<CALayer>>,
}

struct Shown {
    layer: Retained<CALayer>,
    /// The image it shows.
    image: *const CGImage,
    /// In the frame being applied.
    live: bool,
}

/// How many hidden tile layers are kept for reuse.
const MAX_SPARE: usize = 64;

impl TileLayers {
    pub(super) fn new() -> Self {
        let clip = CALayer::new();
        clip.setAnchorPoint(CGPoint::ZERO);
        clip.setMasksToBounds(true);
        // Where the content layer would be: above the decoration behind
        // the view, below its children.
        clip.setZPosition(crate::decor::BEHIND / 2.0);
        let container = CALayer::new();
        container.setAnchorPoint(CGPoint::ZERO);
        container.setBounds(CGRect::ZERO);
        container.setPosition(CGPoint::ZERO);
        clip.addSublayer(&container);
        TileLayers {
            clip,
            container,
            shown: FxHashMap::default(),
            spare: Vec::new(),
        }
    }

    /// Puts the layers in `host` (the view's layer).
    pub(super) fn attach(&self, host: &CALayer) {
        if !self
            .clip
            .superlayer()
            .is_some_and(|s| std::ptr::eq(&*s, host))
        {
            crate::surface::quiet(|| host.addSublayer(&self.clip));
        }
    }

    /// Shows `frame`: only the container's transform changes for a pan or
    /// zoom, and the layers of tiles that came or went.
    pub(super) fn apply(&mut self, frame: &Composite) {
        crate::surface::quiet(|| {
            let bounds = CGRect::new(CGPoint::ZERO, frame.size);
            if self.clip.frame() != bounds {
                self.clip.setFrame(bounds);
            }
            let (x, y) = frame.pan;
            let z = frame.zoom;
            let mut m = crate::view::IDENTITY;
            m.m11 = z;
            m.m22 = z;
            m.m41 = x;
            m.m42 = y;
            if !same(self.container.transform(), m) {
                self.container.setTransform(m);
            }
            for s in self.shown.values_mut() {
                s.live = false;
            }
            for (key, image, area) in &frame.tiles {
                let s = self.shown.entry(*key).or_insert_with(|| {
                    let layer = self.spare.pop().unwrap_or_else(|| {
                        let layer = CALayer::new();
                        layer.setAnchorPoint(CGPoint::ZERO);
                        self.container.addSublayer(&layer);
                        layer
                    });
                    layer.setHidden(false);
                    Shown {
                        layer,
                        image: std::ptr::null(),
                        live: true,
                    }
                });
                s.live = true;
                // A key's area changes with the pixel ratio.
                if s.layer.frame() != *area {
                    s.layer.setFrame(*area);
                }
                let ptr: *const CGImage = &**image;
                if s.image != ptr {
                    s.image = ptr;
                    let object = crate::decor::image_object(image);
                    // SAFETY: a CGImage is a valid `contents` object.
                    unsafe { s.layer.setContents(Some(&object)) };
                }
                // Stand-ins of other levels under the tiles of the frame's.
                let z = if key.level == frame.level { 1.0 } else { 0.0 };
                if s.layer.zPosition() != z {
                    s.layer.setZPosition(z);
                }
            }
            let spare = &mut self.spare;
            self.shown.retain(|_, s| {
                if s.live {
                    return true;
                }
                // SAFETY: clearing the contents.
                unsafe { s.layer.setContents(None) };
                if spare.len() < MAX_SPARE {
                    s.layer.setHidden(true);
                    spare.push(s.layer.clone());
                } else {
                    s.layer.removeFromSuperlayer();
                }
                false
            });
        });
    }
}

fn same(a: CATransform3D, b: CATransform3D) -> bool {
    (a.m11, a.m22, a.m41, a.m42, a.m12, a.m21) == (b.m11, b.m22, b.m41, b.m42, b.m12, b.m21)
}

impl Drop for TileLayers {
    fn drop(&mut self) {
        crate::surface::quiet(|| self.clip.removeFromSuperlayer());
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        sync::Arc,
        time::{Duration, Instant},
    };

    use nsh_core::{
        Color,
        animation::AnimationValue,
        canvas::{CanvasOp, Damage, Drawing, Num, Paint},
    };
    use nsh_platform_apple::canvas_image::bitmap_context;
    use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{CGBitmapContextGetData, CGContext};
    use objc2_quartz_core::CALayer;

    use super::*;
    use crate::canvas::{CanvasState, REPLAYS};

    /// `n` rectangles in four colors over 1500 × 1000 points, some on
    /// fractional edges, panned by slots 0 and 1 and zoomed by slot 2.
    fn rects(n: usize) -> Arc<Drawing> {
        let c = Num::Const;
        let colors = [0xd04040ff, 0x40a060c0, 0x3060d0ff, 0x202020a0];
        let mut ops = vec![
            CanvasOp::Save,
            CanvasOp::Translate(Num::Slot(0), Num::Slot(1)),
            CanvasOp::Scale(Num::Slot(2), Num::Slot(2)),
        ];
        for i in 0..n {
            let x = (i * 7919 % 1500) as f32 + 0.3;
            let y = (i * 104_729 % 1000) as f32 + 0.6;
            ops.push(CanvasOp::FillStyle(Paint::Color(Color(colors[i % 4]))));
            ops.push(CanvasOp::FillRect([c(x), c(y), c(23.5), c(17.25)]));
        }
        ops.push(CanvasOp::Restore);
        Arc::new(Drawing {
            ops,
            ..Drawing::default()
        })
    }

    fn args(x: f32, y: f32, zoom: f32) -> [(u16, AnimationValue); 3] {
        [
            (0, AnimationValue::Number(x)),
            (1, AnimationValue::Number(y)),
            (2, AnimationValue::Number(zoom)),
        ]
    }

    const VIEW: CGSize = CGSize {
        width: 400.0,
        height: 300.0,
    };
    const SCALE: f32 = 2.0;

    /// Rasterizes the tiles `canvas` shows until all are there, as the
    /// global queue would, and returns the frame showing them.
    fn settle(canvas: &mut CanvasState, now: Instant) -> Frame {
        loop {
            let frame = canvas.tile_frame(VIEW, SCALE, now).expect("a tiled canvas");
            // None being rasterized: every missing tile has a job.
            if frame.jobs.is_empty() {
                return frame;
            }
            for job in frame.jobs {
                canvas.tile_done(job.run());
            }
        }
    }

    /// The pixels of `draw` into a fresh bitmap of the view at [`SCALE`],
    /// y down as a flipped view's.
    fn bitmap(draw: impl FnOnce(&CGContext)) -> Vec<u8> {
        let (pw, ph) = (
            (VIEW.width * f64::from(SCALE)) as usize,
            (VIEW.height * f64::from(SCALE)) as usize,
        );
        let cx = bitmap_context(pw, ph).unwrap();
        CGContext::translate_ctm(Some(&cx), 0.0, ph as CGFloat);
        CGContext::scale_ctm(Some(&cx), f64::from(SCALE), -f64::from(SCALE));
        draw(&cx);
        // SAFETY: the bitmap Core Graphics allocated holds `pw * ph * 4`
        // bytes while the context lives; read after drawing.
        unsafe {
            let data = CGBitmapContextGetData(Some(&cx)).cast::<u8>();
            std::slice::from_raw_parts(data, pw * ph * 4).to_vec()
        }
    }

    /// The whole drawing replayed, as `render_offscreen` replays it.
    fn full_replay(canvas: &CanvasState) -> Vec<u8> {
        bitmap(|cx| {
            let base = CGContext::ctm(Some(cx));
            canvas.paint(
                cx,
                CGRect::new(CGPoint::ZERO, VIEW),
                VIEW,
                f64::from(SCALE),
                false,
                base,
            );
        })
    }

    #[test]
    fn tiled_pan_does_not_replay() {
        let mut canvas = CanvasState::default();
        canvas.set_drawing(rects(2000));
        assert!(canvas.tiled.is_some(), "a long panned drawing is tiled");
        let now = Instant::now();
        canvas.set_args(&args(0.0, 0.0, 1.0), None);
        settle(&mut canvas, now);
        // Replays wherever they happen: the view's, and the jobs' (run on
        // this thread here).
        REPLAYS.with(|n| n.set(0));
        let mut rasterized = 0;
        for f in 1..=100 {
            let damage = canvas.set_args(&args(-3.0 * f as f32, -2.0 * f as f32, 1.0), None);
            if damage != Damage::None {
                // What the view's content layer would replay.
                full_replay(&canvas);
            }
            let frame = canvas.tile_frame(VIEW, SCALE, now).unwrap();
            // Tiles coming into view are rasterized off the canvas.
            for job in frame.jobs {
                rasterized += 1;
                canvas.tile_done(job.run());
            }
        }
        assert!(rasterized > 0, "the pan brings new tiles into view");
        assert_eq!(
            REPLAYS.with(Cell::get),
            rasterized,
            "only tiles coming into view replay, once each"
        );
    }

    /// `frame` composited by its layers, as the view shows it.
    fn composited(frame: &Frame) -> Vec<u8> {
        let mut layers = TileLayers::new();
        layers.apply(&frame.composite);
        // A flipped view's layer, as AppKit makes it.
        let host = CALayer::new();
        host.setGeometryFlipped(true);
        host.setBounds(CGRect::new(CGPoint::ZERO, VIEW));
        layers.attach(&host);
        bitmap(|cx| host.renderInContext(cx))
    }

    /// The largest difference of a channel between `tiled` and `whole`.
    fn worst(tiled: &[u8], whole: &[u8]) -> u8 {
        tiled
            .iter()
            .zip(whole)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap()
    }

    #[test]
    fn tiled_pixels_match_full_replay() {
        let mut canvas = CanvasState::default();
        canvas.set_drawing(rects(2000));
        canvas.set_args(&args(37.0, -12.0, 1.0), None);
        let frame = settle(&mut canvas, Instant::now());
        let whole = full_replay(&canvas);
        let worst = worst(&composited(&frame), &whole);
        assert!(worst <= 1, "tiles differ from a full replay by {worst}/255");
        assert!(whole.iter().any(|&b| b != 0), "the drawing shows");
    }

    /// `n` stroked rectangles as [`rects`] places them, their line width
    /// slot 3 (a tree's lines keep their width at any zoom: `1 / zoom`).
    fn strokes(n: usize) -> Arc<Drawing> {
        let c = Num::Const;
        let mut ops = vec![
            CanvasOp::Save,
            CanvasOp::Translate(Num::Slot(0), Num::Slot(1)),
            CanvasOp::Scale(Num::Slot(2), Num::Slot(2)),
            CanvasOp::StrokeStyle(Paint::Color(Color(0x3060d0ff))),
            CanvasOp::LineWidth(Num::Slot(3)),
        ];
        for i in 0..n {
            let x = (i * 7919 % 1500) as f32;
            let y = (i * 104_729 % 1000) as f32;
            ops.push(CanvasOp::StrokeRect([c(x), c(y), c(23.0), c(17.0)]));
        }
        ops.push(CanvasOp::Restore);
        Arc::new(Drawing {
            ops,
            ..Drawing::default()
        })
    }

    fn args4(x: f32, y: f32, zoom: f32, width: f32) -> [(u16, AnimationValue); 4] {
        let [a, b, c] = args(x, y, zoom);
        [a, b, c, (3, AnimationValue::Number(width))]
    }

    fn invalidations(canvas: &CanvasState) -> (u32, u64) {
        let t = canvas.tiled.as_deref().unwrap();
        (t.invalidations, t.cache.epoch())
    }

    #[test]
    fn tiled_zoom_with_derived_slot_stays_cheap() {
        let mut canvas = CanvasState::default();
        canvas.set_drawing(strokes(1000));
        let start = Instant::now();
        canvas.set_args(&args4(0.0, 0.0, 1.0, 1.0), None);
        settle(&mut canvas, start);
        let before = invalidations(&canvas);
        let ms = |n: u64| start + Duration::from_millis(n);
        for f in 1..=50u64 {
            let zoom = 1.0 + f as f32 / 100.0;
            let damage = canvas.set_args(&args4(0.0, 0.0, zoom, 1.0 / zoom), None);
            assert_eq!(damage, Damage::None, "a zoom frame draws nothing");
            let frame = canvas.tile_frame(VIEW, SCALE, ms(f * 8)).unwrap();
            for job in frame.jobs {
                canvas.tile_done(job.run());
            }
        }
        assert_eq!(
            invalidations(&canvas),
            before,
            "the line width waits while the zoom moves"
        );
        let rested = ms(50 * 8 + SETTLE_MS);
        canvas.tile_frame(VIEW, SCALE, rested).unwrap();
        let (count, epoch) = invalidations(&canvas);
        assert_eq!(count, before.0 + 1, "shown once the zoom rests");
        assert!(epoch > before.1);
        settle(&mut canvas, rested);
        assert_eq!(invalidations(&canvas).0, count, "and only once");
    }

    #[test]
    fn animating_slot_converges() {
        // Chosen behavior: the tiles show another slot's values once it
        // rests SETTLE_MS (no invalidation while it animates), then once.
        let mut canvas = CanvasState::default();
        canvas.set_drawing(strokes(1000));
        let start = Instant::now();
        canvas.set_args(&args4(37.0, -12.0, 1.0, 1.0), None);
        settle(&mut canvas, start);
        let before = invalidations(&canvas);
        let ms = |n: u64| start + Duration::from_millis(n);
        // 40 frames 10 ms apart: longer than SETTLE_MS.
        for f in 1..=40u64 {
            let width = 1.0 + f as f32 / 10.0;
            canvas.set_args(&args4(37.0, -12.0, 1.0, width), None);
            let frame = canvas.tile_frame(VIEW, SCALE, ms(f * 10)).unwrap();
            assert!(frame.settle_in.is_some(), "a timer waits for it to rest");
            for job in frame.jobs {
                canvas.tile_done(job.run());
            }
            assert_eq!(invalidations(&canvas), before, "frame {f}");
        }
        let rested = ms(400 + SETTLE_MS);
        let frame = settle(&mut canvas, rested);
        assert_eq!(invalidations(&canvas).0, before.0 + 1);
        // The tiles of the new values are all there, as a full replay.
        let worst = worst(&composited(&frame), &full_replay(&canvas));
        assert!(worst <= 1, "tiles differ from a full replay by {worst}/255");
    }

    #[test]
    fn tiled_zoom_waits_to_settle() {
        let mut canvas = CanvasState::default();
        canvas.set_drawing(rects(2000));
        let start = Instant::now();
        canvas.set_args(&args(0.0, 0.0, 1.0), None);
        settle(&mut canvas, start);
        canvas.set_args(&args(0.0, 0.0, 2.0), None);
        let frame = canvas.tile_frame(VIEW, SCALE, start).unwrap();
        assert_eq!(frame.composite.level, 0, "the old level, scaled");
        assert_eq!(frame.settle_in, Some(Duration::from_millis(SETTLE_MS)));
        assert!(frame.jobs.is_empty(), "nothing rasterized while zooming");
        let later = start + Duration::from_millis(SETTLE_MS);
        let frame = canvas.tile_frame(VIEW, SCALE, later).unwrap();
        assert_eq!(frame.composite.level, 2, "the zoom's own level");
        assert!(!frame.jobs.is_empty());
        assert!(
            frame.composite.tiles.iter().all(|(k, ..)| k.level == 0),
            "the old level stands in"
        );
    }
}
