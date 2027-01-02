//! Texts painted off the main thread.
//!
//! A content layer drawn by its delegate (`drawLayer:inContext:`) is drawn
//! by Core Animation during the main thread's transaction commit: a page
//! that shows a hundred new texts spends that commit allocating a backing
//! store per text and running CoreText into each. Instead, the engine
//! thread paints the texts of a batch it hands over ([`prerender_into`]) into
//! IOSurfaces, in parallel, before the batch leaves it; the main thread
//! sets a surface as the content layer's `contents` ([`show`]), which the
//! window server shows as it is. The page's first frame shows its text,
//! and the commit only carries the surfaces. A batch with many new texts
//! leaves as soon as each has its place, and the main thread waits for the
//! painting once it has put the views in ([`Painting`]).
//!
//! Most of a batch's texts share a few atlas surfaces ([`Atlas`]), each
//! text's layer showing its own place through `contentsRect`: Core
//! Animation's commit pays for each distinct picture its layers show
//! (about 15µs each on an M-series Mac mini), so a page of 240 short texts
//! commits a handful instead of 240 (#2066). An atlas goes back to the
//! pool once none of its texts shows it any more; a text that draws again
//! on the main thread shows all of its own backing store again.
//!
//! A raster is a picture of one `MountItem::Text` at its view's known
//! `MountItem::Frame` size (remembered across batches in [`State`], so an
//! updated text whose frame did not change—such as a recycled list
//! cell—still paints off the main thread), at the window's backing scale.
//! Whatever it cannot know draws on the main thread as before: a layer of
//! another size or density (a view still waiting to be placed, a scaled
//! ancestor), a selection, an animated or transitioning color, or a
//! colors-only re-paint keeping the same layout (`super::damage` partial
//! redraw). A raster is shown once when its text draws; every later redraw
//! (selection, colors, density) is Core Animation's again, and a text out
//! of sight when its batch is applied drops its raster
//! ([`super::drop_raster`]), so no picture waits for a view that may never
//! show.
//!
//! A text with a blurred shadow is the exception: Core Graphics would blur
//! the shadow of each of its runs on the main thread. Recolored, a short one
//! is painted here again, and whatever is left to the main thread is painted
//! there as it is here ([`repaint`]), of a long text only the lines that
//! changed.

use std::{
    any::Any,
    sync::{
        Arc, LazyLock, Weak,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use dispatch2::{DispatchQoS, DispatchQueue, DispatchTime, GlobalQueueIdentifier};
use nsh_core::{
    AttributedText, Bounds, Color, Command, MountBatch, MountItem, NodeId, Points, TextLayout,
    ViewKind, canvas::Damage, desktop::DesktopCommand,
};
use objc2::rc::Retained;
use objc2_core_foundation::{
    CFDictionary, CFNumber, CFRetained, CFString, CFType, CGAffineTransform, CGFloat, CGPoint,
    CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBlendMode, CGColorSpace, CGContext, CGImageAlphaInfo,
    CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_core_text::CTLineBoundsOptions;
use objc2_io_surface::{
    IOSurfaceLockOptions, IOSurfacePurgeabilityState, IOSurfaceRef, kIOSurfaceBytesPerElement,
    kIOSurfaceBytesPerRow, kIOSurfaceColorSpace, kIOSurfaceHeight, kIOSurfacePixelFormat,
    kIOSurfaceWidth,
};
use objc2_quartz_core::CALayer;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    CoreTextLayout,
    blur::{self, Picture},
};

/// `'BGRA'`: 8 bits a channel, premultiplied, blue first in memory.
const BGRA: i32 = 0x4247_5241;

/// The most pixels a side a raster has: a content layer's own bound
/// (`view::content_density`), past which the main thread draws it.
const MAX_SIDE: usize = 4096;

/// The fewest texts a thread paints: a batch of up to this many is painted
/// on the engine thread alone. Waking GCD's threads costs more than the few
/// dozen texts each would take over: a page whose texts keep changing (a
/// quotes feed, about 100 batches a second) used about a quarter more CPU
/// sharing them 8 a thread, for the same latency.
const PER_THREAD: usize = 256;

/// At most this many threads paint a batch's texts.
const MAX_THREADS: usize = 8;

/// One text painted off the main thread.
pub(crate) struct Raster {
    surface: CFRetained<IOSurfaceRef>,
    /// Where in `surface` it is, in pixels from the top left, when the
    /// surface is an atlas shared with the batch's other texts
    /// ([`Atlas`]) or a stepped surface of its own larger than it
    /// ([`stepped`]); `None` when it is all of its own surface.
    place: Option<Place>,
    /// The layer size (points) and density it was painted for.
    size: CGSize,
    scale: CGFloat,
    /// That layer's top left in its view: not zero where a shadow passes it.
    origin: [i16; 2],
    /// Whether it misses some of a text with a shadow ([`super::cut`]).
    cut: bool,
    /// What it shows: the item's text and layout, to tell it from another
    /// item of the same view in the batch.
    text: Arc<AttributedText>,
    layout: TextLayout,
}

// SAFETY: the surface is written only until the batch's texts are painted;
// a main thread that has it before then only hands it to a layer, and waits
// for the painting before anything reads it ([`Painting::wait`]). After that
// it is only read (shown), and IOSurfaces are shared between threads and
// processes. The text and layout are `Send` themselves.
unsafe impl Send for Raster {}

impl Raster {
    /// Whether it shows `text` laid out as `layout`.
    pub(super) fn shows(&self, text: &Arc<AttributedText>, layout: &TextLayout) -> bool {
        Arc::ptr_eq(&self.text, text) && Arc::ptr_eq(&self.layout.0, &layout.0)
    }

    /// Whether it misses some of its text, which has a shadow.
    pub(super) fn cuts(&self) -> bool {
        self.cut
    }
}

/// The rasters of a batch's texts, by view, and of the texts it moves out
/// of sparse atlases ([`State::moves`]).
#[derive(Default)]
pub(crate) struct Rasters(FxHashMap<NodeId, Raster>, Vec<Moved>, Option<Painting>);

/// The painting of a batch handed over before its texts were painted
/// ([`HAND_OVER`]). The engine thread holds the lock from before the batch
/// leaves it until the last text is painted, so a main thread that is done
/// first waits on it, lending it its priority. It holds the texts not
/// painted: all of them until the end, should painting panic.
#[derive(Clone)]
pub(crate) struct Painting(Arc<std::sync::Mutex<Vec<NodeId>>>);

impl Painting {
    /// Waits until the texts are painted; those that could not be, which the
    /// main thread is to draw.
    pub(crate) fn wait(self) -> Vec<NodeId> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(|err| err.into_inner()))
    }
}

/// A text painted again, unchanged, into a new atlas, for its layer to show
/// instead of its place in the old one (the atlas's address).
pub(crate) type Moved = (NodeId, Raster, usize);

impl Rasters {
    /// Whether it painted nothing.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty() && self.1.is_empty()
    }

    /// The raster of `id`'s text, if it was painted for `text` and
    /// `layout`.
    pub(crate) fn take(
        &mut self,
        id: NodeId,
        text: &Arc<AttributedText>,
        layout: &TextLayout,
    ) -> Option<Raster> {
        if self.0.get(&id)?.shows(text, layout) {
            self.0.remove(&id)
        } else {
            None
        }
    }

    /// The painting still going on, if the batch did not wait for it: the
    /// pictures are not to reach the screen before [`Painting::wait`].
    pub(crate) fn painting(&mut self) -> Option<Painting> {
        self.2.take()
    }

    /// The views whose texts it painted.
    pub(crate) fn ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.0.keys().copied()
    }

    /// A later batch, still to be applied after this one (`items`), painted
    /// the texts of `later` again: this batch lets go of those pictures and
    /// drops its own text items for them, so the views keep what they show
    /// until the later batch replaces it. The main thread never draws them,
    /// and while it falls behind the queued batches do not each hold an
    /// atlas of pictures nothing will show (a label that ticks repaints its
    /// texts in every batch). A view the batch creates or gives a new frame
    /// keeps its text: it would show nothing, or the old picture in the new
    /// box (drawn again on the main thread when that box needs it).
    ///
    /// The views it painted leave `later`: batches before this one already
    /// let go of them when it was queued, or come before the view existed.
    /// Returns how many texts it let go of.
    pub(crate) fn supersede(
        &mut self,
        items: &mut Vec<MountItem>,
        later: &mut FxHashSet<NodeId>,
    ) -> usize {
        let mut gone: FxHashSet<NodeId> = FxHashSet::default();
        for id in self.0.keys() {
            if later.remove(id) {
                gone.insert(*id);
            }
        }
        if gone.is_empty() {
            return 0;
        }
        for item in items.iter() {
            if let MountItem::Create { id, .. } | MountItem::Frame { id, .. } = item {
                gone.remove(id);
            }
        }
        for id in &gone {
            self.0.remove(id);
        }
        if !gone.is_empty() {
            items.retain(|item| !matches!(item, MountItem::Text { id, .. } if gone.contains(id)));
        }
        gone.len()
    }

    /// The rasters of texts the batch did not change, painted again so
    /// that their layers let go of the sparse atlases they show.
    pub(crate) fn take_moved(&mut self) -> Vec<Moved> {
        std::mem::take(&mut self.1)
    }
}

/// What [`prerender_into`] remembers across a surface's batches so a text
/// updated without a new `MountItem::Frame` (such as a recycled `<List>`
/// cell whose relative frame did not change) still paints off the main
/// thread at its known view size.
#[derive(Default)]
pub(crate) struct State {
    /// Tests share batches smaller than [`PER_THREAD`] texts a thread.
    #[cfg(test)]
    per_thread: Option<usize>,
    /// Last known `MountItem::Frame` of each live node (origin + size).
    frames: FxHashMap<NodeId, Bounds<Points>>,
    /// Parent of each live node in the mounted tree, for off-screen culling.
    parents: FxHashMap<NodeId, NodeId>,
    /// Nodes that clip descendants (`ViewKind::Scroll` or clipping `Overflow`).
    clips: FxHashMap<NodeId, bool>,
    /// Nodes created as `ViewKind::Scroll` (always clip regardless of style).
    scroll_views: FxHashSet<NodeId>,
    /// Nodes with transforms or animation bindings (conservatively never culled).
    transformed: FxHashSet<NodeId>,
    /// Latest known scroll offset `(x, y)` per scroll container (`NaN` = unknown/zoomed).
    scrolls: FxHashMap<NodeId, (f32, f32)>,
    /// Weak handle to the last pre-rendered `TextLayout` of each live text
    /// node, so colors-only updates that keep the same layout
    /// (`super::damage` partial redraws) do not re-rasterize the whole text
    /// into a new surface.
    layouts: FxHashMap<NodeId, Weak<dyn Any + Send + Sync>>,
    /// The atlas each text painted into one was last painted into, and what
    /// it takes to paint it again there ([`State::moves`]).
    homes: FxHashMap<NodeId, Home>,
    /// The atlases texts were painted into, by address.
    atlases: FxHashMap<usize, AtlasUse>,
    /// Counts the batches that painted texts.
    batches: u64,
    /// When the last batch came ([`now`]), for [`State::compaction_due`].
    last_batch: u64,
}

/// A text in an atlas, as [`State::homes`] knows it.
struct Home {
    /// The atlas's address and [`AtlasUse::batch`].
    atlas: (usize, u64),
    /// Its pixels.
    area: usize,
    text: Arc<AttributedText>,
    layout: TextLayout,
    content: nsh_core::Bounds<Points>,
    size: CGSize,
}

/// An atlas as [`State::atlases`] knows it.
struct AtlasUse {
    /// The batch that painted it: a pooled atlas painted again is another.
    batch: u64,
    /// Its pixels, and those of the texts in it no later batch painted
    /// again or deleted.
    area: usize,
    live: usize,
}

/// An atlas whose texts have been left alone for this many batches...
const MOVE_AGE: u64 = 40;

/// ...and that holds at most a quarter of its pixels in texts...
const MOVE_SPARSE: usize = 4;

/// ...and at least this many unused pixels (1 MiB), has its texts painted
/// again into a new one ([`State::moves`]).
const MOVE_WASTE: usize = 256 << 10;

/// At most this many texts a batch (or a [`compact`] pass) moves.
const MOVE_MAX: usize = 64;

/// Once no batch came for this long, the texts that stay in sparse atlases
/// are painted again ([`compact`])...
pub(crate) const COMPACT_QUIET: Duration = QUIET;

/// ...if a later batch came after the atlas's: those the last batch (or a
/// compaction, which counts no batch) painted are as full as their texts
/// pack, and moving them again would not make them fuller.
const COMPACT_AGE: u64 = 1;

/// What [`State::moves`] paints again: a text, unchanged.
struct Move {
    id: NodeId,
    /// The atlas it is in ([`surface_key`]).
    from: usize,
    text: Arc<AttributedText>,
    layout: TextLayout,
    content: nsh_core::Bounds<Points>,
    size: CGSize,
    clips: bool,
}

/// A layer's origin as [`Raster::origin`]: whole points.
fn origin_of(layer: CGRect) -> [i16; 2] {
    [layer.origin.x as i16, layer.origin.y as i16]
}

/// Margin (in points) outside a clipping ancestor's viewport within which
/// texts are still prerendered so single-frame scroll jumps stay smooth while
/// deep off-screen virtual-list overscan rows are skipped.
const OFFSCREEN_MARGIN: f32 = 64.0;

impl State {
    /// Copies the latest main-thread scroll offsets from `shared`.
    pub(crate) fn sync_scrolls(
        &mut self,
        shared: &std::sync::Mutex<FxHashMap<NodeId, (f32, f32)>>,
    ) {
        let map = shared.lock().unwrap_or_else(|err| err.into_inner());
        for (&id, &offset) in map.iter() {
            self.scrolls.insert(id, offset);
        }
    }

    /// Whether node `id` is strictly outside the visible bounds (plus
    /// [`OFFSCREEN_MARGIN`]) of some clipping ancestor. Returns `false`
    /// conservatively whenever geometry is incomplete, zoomed, or transformed.
    fn off_screen(&self, id: NodeId) -> bool {
        if self.clips.is_empty() {
            return false;
        }
        let Some(&frame) = self.frames.get(&id) else {
            return false;
        };
        if !(frame.size.width.0 > 0.0 && frame.size.height.0 > 0.0) {
            return false;
        }
        let mut x = frame.origin.x.0;
        let mut y = frame.origin.y.0;
        let w = frame.size.width.0;
        let h = frame.size.height.0;
        let mut cur = id;
        for _ in 0..64 {
            if self.transformed.contains(&cur) {
                return false;
            }
            let Some(&parent) = self.parents.get(&cur) else {
                return false;
            };
            if self.transformed.contains(&parent) {
                return false;
            }
            if let Some(&(sx, sy)) = self.scrolls.get(&parent) {
                if !(sx.is_finite() && sy.is_finite()) {
                    return false;
                }
                x -= sx;
                y -= sy;
            }
            let Some(&pframe) = self.frames.get(&parent) else {
                return false;
            };
            if self.clips.get(&parent).copied().unwrap_or(false)
                && pframe.size.width.0 > 0.0
                && pframe.size.height.0 > 0.0
                && (x + w < -OFFSCREEN_MARGIN
                    || x > pframe.size.width.0 + OFFSCREEN_MARGIN
                    || y + h < -OFFSCREEN_MARGIN
                    || y > pframe.size.height.0 + OFFSCREEN_MARGIN)
            {
                return true;
            }
            x += pframe.origin.x.0;
            y += pframe.origin.y.0;
            cur = parent;
        }
        false
    }

    /// Whether node `id` clips.
    fn clips(&self, id: NodeId) -> bool {
        self.clips.get(&id).copied().unwrap_or(false)
    }

    /// `id`'s text is no longer (or not only) where it was last painted.
    fn leave(&mut self, id: NodeId) {
        let Some(home) = self.homes.remove(&id) else {
            return;
        };
        if let Some(atlas) = self.atlases.get_mut(&home.atlas.0)
            && atlas.batch == home.atlas.1
        {
            atlas.live = atlas.live.saturating_sub(home.area);
            if atlas.live == 0 {
                self.atlases.remove(&home.atlas.0);
            }
        }
    }

    /// The texts to paint again: those of the atlases few of whose texts
    /// are still there after `age` batches ([`MOVE_AGE`] while batches
    /// come, [`COMPACT_AGE`] once they keep quiet).
    ///
    /// A layer showing its place in an atlas holds all of it: one text that
    /// stays while the batch's others change or go keeps the whole surface
    /// (up to 2048 × 2048 pixels, 16 MiB) for as long as it shows. Painted
    /// again together, the texts that stay fill an atlas of their own, and
    /// the old one goes back to the pool once their layers show the new.
    fn moves(&mut self, age: u64) -> Vec<Move> {
        let sparse: FxHashSet<(usize, u64)> =
            self.sparse(age).map(|(key, a)| (*key, a.batch)).collect();
        if sparse.is_empty() {
            return Vec::new();
        }
        let ids: Vec<NodeId> = self
            .homes
            .iter()
            .filter(|(_, home)| sparse.contains(&home.atlas))
            .map(|(id, _)| *id)
            .take(MOVE_MAX)
            .collect();
        let moves = ids
            .iter()
            .filter_map(|id| {
                let home = self.homes.get(id)?;
                Some(Move {
                    id: *id,
                    from: home.atlas.0,
                    text: home.text.clone(),
                    layout: home.layout.clone(),
                    content: home.content,
                    size: home.size,
                    clips: self.clips(*id),
                })
            })
            .collect();
        for id in ids {
            self.leave(id);
        }
        moves
    }

    /// The atlases at least `age` batches old that hold at most a
    /// [`MOVE_SPARSE`]th of their pixels in texts, and [`MOVE_WASTE`] unused.
    fn sparse(&self, age: u64) -> impl Iterator<Item = (&usize, &AtlasUse)> {
        let batch = self.batches;
        self.atlases.iter().filter(move |(_, a)| {
            batch.saturating_sub(a.batch) >= age
                && a.live * MOVE_SPARSE <= a.area
                && a.area - a.live >= MOVE_WASTE
        })
    }

    /// When [`compact`] has texts to move ([`State::compaction_due_at`]).
    pub(crate) fn compaction_due(&self) -> Option<Duration> {
        self.compaction_due_at(now())
    }

    /// When [`compact`] has texts to move at `now` ([`now`]): `None` if no
    /// atlas is sparse, else how long until no batch came for
    /// [`COMPACT_QUIET`] (zero once none did).
    fn compaction_due_at(&self, now: u64) -> Option<Duration> {
        self.sparse(COMPACT_AGE).next()?;
        let quiet = Duration::from_nanos(now.saturating_sub(self.last_batch));
        Some(COMPACT_QUIET.saturating_sub(quiet))
    }

    /// The texts of `atlases` that painted (`rasters`) are there now.
    fn settle(&mut self, atlases: &[Atlas], rasters: &FxHashMap<NodeId, Raster>) {
        for atlas in atlases {
            let key = surface_key(&atlas.surface);
            self.atlases.insert(
                key,
                AtlasUse {
                    batch: self.batches,
                    area: atlas.surface.width() * atlas.surface.height(),
                    live: 0,
                },
            );
            for (job, (_, _, w, h)) in &atlas.jobs {
                if !rasters.contains_key(&job.id) {
                    continue;
                }
                self.leave(job.id);
                self.homes.insert(
                    job.id,
                    Home {
                        atlas: (key, self.batches),
                        area: w * h,
                        text: job.text.clone(),
                        layout: job.layout.clone(),
                        content: job.content,
                        size: job.size,
                    },
                );
                if let Some(used) = self.atlases.get_mut(&key) {
                    used.live += w * h;
                }
            }
            if self.atlases.get(&key).is_some_and(|used| used.live == 0) {
                self.atlases.remove(&key);
            }
        }
    }
}

/// An atlas's address: the key of [`State::atlases`], and what a layer
/// showing it has as `contents`.
fn surface_key(surface: &IOSurfaceRef) -> usize {
    surface as *const IOSurfaceRef as usize
}

/// [`prerender_into`], for its rasters alone.
#[cfg(test)]
pub(crate) fn prerender(batch: &MountBatch, scale: CGFloat, state: &mut State) -> Rasters {
    let mut out = Rasters::default();
    prerender_into(batch, scale, state, |_, rasters| out = rasters);
    out
}

/// Paints the texts of `batch` that are new, re-laid out, or resized at
/// the backing `scale` using each view's latest `MountItem::Frame` size in
/// `state`, on the engine thread and as many others as there are texts to
/// share (up to [`MAX_THREADS`]). Each view's last text item counts: the
/// earlier are replaced before anything draws. Same-layout updates at the
/// same view size are skipped so partial color redraws keep their backing
/// store. `hand_over` gets the batch and its rasters once they are painted
/// or, with at least [`HAND_OVER`] new texts in atlases, before
/// ([`Rasters::painting`]).
pub(crate) fn prerender_into<B: std::borrow::Borrow<MountBatch>>(
    batch: B,
    scale: CGFloat,
    state: &mut State,
    hand_over: impl FnOnce(B, Rasters),
) {
    let (jobs, moves) = jobs(batch.borrow(), scale, state);
    if jobs.is_empty() && moves.is_empty() {
        hand_over(batch, Rasters::default());
    } else {
        paint(jobs, moves, per_thread(state), scale, state, |rasters| {
            hand_over(batch, rasters)
        });
    }
    // Once painted: a compaction waiting for the state then sees a batch
    // that just came, and leaves its fresh atlases alone.
    state.last_batch = now();
    // The texts the batch replaces or deletes let go of their surfaces once
    // the main thread has applied it: [`POOL`] looks at them when the
    // batches keep quiet.
    POOL.batch(now(), collect_after);
}

/// Paints again, into atlases of their own, the texts that stay in sparse
/// atlases ([`State::moves`]) once no batch came for [`COMPACT_QUIET`]
/// ([`State::compaction_due`]): while batches come, an atlas waits
/// [`MOVE_AGE`] of them, which never come once the load stops, and a few
/// texts that stay on screen would keep whole atlases for as long as they
/// show. The rasters carry only those moved ([`Rasters::take_moved`]),
/// [`MOVE_MAX`] at most: the caller asks again until none is.
pub(crate) fn compact(scale: CGFloat, state: &mut State) -> Rasters {
    if !(scale.is_finite() && scale > 0.0) {
        return Rasters::default();
    }
    let moves = state.moves(COMPACT_AGE);
    if moves.is_empty() {
        return Rasters::default();
    }
    let mut rasters = Rasters::default();
    paint(Vec::new(), moves, per_thread(state), scale, state, |r| {
        rasters = r
    });
    // The old atlases go back to the pool once the main thread shows the
    // new ones: the pool looks at them when this keeps quiet too.
    POOL.batch(now(), collect_after);
    rasters
}

/// The texts of `batch` to paint, and those to move out of sparse atlases.
fn jobs(batch: &MountBatch, scale: CGFloat, state: &mut State) -> (Vec<Job>, Vec<Move>) {
    let mut resized: FxHashSet<NodeId> = FxHashSet::default();
    let mut texts: FxHashMap<NodeId, usize> = FxHashMap::default();
    let mut created: FxHashSet<NodeId> = FxHashSet::default();
    for (i, item) in batch.items.iter().enumerate() {
        match item {
            MountItem::Create { id, kind } => {
                if *kind == ViewKind::Text {
                    created.insert(*id);
                }
                state.frames.remove(id);
                state.parents.remove(id);
                state.transformed.remove(id);
                state.scrolls.remove(id);
                if *kind == ViewKind::Scroll {
                    state.scroll_views.insert(*id);
                    state.clips.insert(*id, true);
                } else {
                    state.scroll_views.remove(id);
                    state.clips.remove(id);
                }
                state.layouts.remove(id);
                state.leave(*id);
            }
            MountItem::Insert { parent, child, .. } => {
                state.parents.insert(*child, *parent);
            }
            MountItem::Remove { id } => {
                state.parents.remove(id);
            }
            MountItem::ViewStyle { id, style } => {
                if !state.scroll_views.contains(id) {
                    if style.overflow_hidden {
                        state.clips.insert(*id, true);
                    } else {
                        state.clips.remove(id);
                    }
                }
                if !style.transform.is_identity() {
                    state.transformed.insert(*id);
                } else {
                    state.transformed.remove(id);
                }
            }
            MountItem::AnimationBindings { id, .. } => {
                state.transformed.insert(*id);
            }
            MountItem::ScrollBy { id, dx, dy } => match state.scrolls.get_mut(id) {
                Some((sx, sy)) if sx.is_finite() && sy.is_finite() => {
                    *sx += dx.0;
                    *sy += dy.0;
                }
                Some(_) => {}
                None => {
                    state.scrolls.insert(*id, (dx.0, dy.0));
                }
            },
            MountItem::Command { id, command } => match command {
                Command::Desktop(cmd) if matches!(&**cmd, DesktopCommand::OpenWindow(_)) => {
                    state.parents.remove(id);
                }
                Command::ScrollTo { .. } => {
                    state.scrolls.insert(*id, (f32::NAN, f32::NAN));
                }
                _ => {}
            },
            MountItem::Frame { id, frame } => {
                let prev = state.frames.insert(*id, *frame).map(|b| b.size);
                if prev != Some(frame.size) {
                    resized.insert(*id);
                    state.leave(*id);
                }
            }
            MountItem::Text { id, .. } => {
                texts.insert(*id, i);
            }
            MountItem::Delete { id } => {
                state.frames.remove(id);
                state.parents.remove(id);
                state.clips.remove(id);
                state.scroll_views.remove(id);
                state.transformed.remove(id);
                state.scrolls.remove(id);
                state.layouts.remove(id);
                state.leave(*id);
                texts.remove(id);
            }
            _ => {}
        }
    }
    if !(scale.is_finite() && scale > 0.0) {
        return Default::default();
    }
    // A text the batch changes is painted again or drawn on the main
    // thread: it leaves its atlas either way. One sent again as it was
    // keeps showing its place (`super::damage` finds nothing to draw).
    for (id, i) in &texts {
        let same = matches!(&batch.items[*i], MountItem::Text { text, layout, content, .. }
        if state.homes.get(id).is_some_and(|home| {
            Arc::ptr_eq(&home.text, text)
                && Arc::ptr_eq(&home.layout.0, &layout.0)
                && home.content == *content
        }));
        if !same || resized.contains(id) {
            state.leave(*id);
        }
    }
    state.batches += 1;
    let moves = state.moves(MOVE_AGE);
    let jobs: Vec<Job> = texts
        .into_iter()
        .filter_map(|(id, i)| {
            let MountItem::Text {
                text,
                layout,
                content,
                ..
            } = &batch.items[i]
            else {
                return None;
            };
            let size = state.frames.get(&id)?.size;
            let same_layout = state
                .layouts
                .get(&id)
                .and_then(Weak::upgrade)
                .is_some_and(|prev| Arc::ptr_eq(&prev, &layout.0));
            state.layouts.insert(id, Arc::downgrade(&layout.0));
            // Only its colors changed: the main thread draws those lines again,
            // unless they have a blurred shadow. Not even those did if it is
            // still in its atlas, or only now leaves that for another.
            let recolored = same_layout && !resized.contains(&id);
            let unchanged =
                || state.homes.contains_key(&id) || moves.iter().any(|moved| moved.id == id);
            let sharp = || text.shadow.is_none_or(|shadow| shadow.radius.0 <= 0.0);
            if recolored && (sharp() || unchanged()) {
                return None;
            }
            // Skip texts strictly outside a clipping ancestor's viewport (e.g.
            // virtual-list overscan rows): the main thread drops their rasters
            // immediately, so painting them only wastes CPU and pins dead pixels
            // inside shared atlases held by visible texts.
            if state.off_screen(id) {
                return None;
            }
            // A text that clips keeps its underlines inside its box
            // (`view.rs` `desired_content_bounds`).
            let clips = state.clips(id);
            let below = if clips {
                0.0
            } else {
                super::underline_overflow(layout)
            };
            let job = Job {
                id,
                created: created.contains(&id),
                clips,
                text: text.clone(),
                layout: layout.clone(),
                content: *content,
                // Its content layer's size: a nowrap line past the box
                // widens it, and underlines below the box lengthen
                // it, unless the view clips (not known here: such a
                // text draws on the main thread, `show` refusing the size).
                size: CGSize::new(
                    super::overflow_width(text, *content, size.width.0 as CGFloat, false),
                    size.height.0 as CGFloat + below,
                ),
            };
            // Of a long one the main thread draws only a part ([`Job::part`]).
            let short = || {
                job.blurred(scale).is_some()
                    && job
                        .pixels(scale)
                        .is_some_and(|(_, h)| h <= ATLAS_ITEM_HEIGHT)
            };
            (!recolored || short()).then_some(job)
        })
        .collect();
    (jobs, moves)
}

/// Paints `jobs` and `moves` (texts that stay, into atlases of their own),
/// and hands their rasters over: painted, or before with [`HAND_OVER`] new
/// texts in atlases.
fn paint(
    jobs: Vec<Job>,
    moves: Vec<Move>,
    per_thread: usize,
    scale: CGFloat,
    state: &mut State,
    hand_over: impl FnOnce(Rasters),
) {
    // Most of a batch's texts share a few atlas surfaces: Core Animation's
    // commit pays per distinct picture a layer shows (about 15µs each), not
    // per pixel, so a page of 240 short texts commits a handful.
    let (mut atlases, mut jobs) = Atlas::pack(jobs, scale);
    let created = atlases
        .iter()
        .flat_map(|atlas| &atlas.jobs)
        .filter(|(job, _)| job.created)
        .count();
    // The texts that stay go to atlases of their own, which they fill.
    let moving: Vec<Job> = moves
        .iter()
        .map(|m| Job {
            id: m.id,
            created: false,
            text: m.text.clone(),
            layout: m.layout.clone(),
            content: m.content,
            size: m.size,
            clips: m.clips,
        })
        .collect();
    let (more, alone) = Atlas::pack(moving, scale);
    atlases.extend(more);
    jobs.extend(alone);
    let mut targets: Vec<Target<'_>> = Vec::with_capacity(jobs.len());
    let mut locked: Vec<&Atlas> = Vec::new();
    for atlas in &atlases {
        // SAFETY: the atlas is this thread's alone until the batch's
        // rasters leave it (new, or a pooled one nothing holds or shows).
        if unsafe {
            atlas
                .surface
                .lock(IOSurfaceLockOptions::empty(), std::ptr::null_mut())
        } != 0
        {
            continue;
        }
        // A pooled atlas can hold what it showed before. Clear the entire used
        // vertical band (including all places and horizontal/vertical gaps) in
        // one contiguous vectorized `write_bytes` before paint threads start,
        // avoiding thousands of fragmented row-by-row clears inside each place.
        // SAFETY: the atlas is locked above, its rows are `bytes_per_row` bytes,
        // `used_rows <= surface.height()`, and no paint thread has started yet.
        unsafe {
            let row = atlas.surface.bytes_per_row();
            let base = atlas.surface.base_address().as_ptr().cast::<u8>();
            let used_rows = atlas
                .jobs
                .iter()
                .map(|(_, (_, y, _, h))| y + h + ATLAS_GAP)
                .max()
                .unwrap_or(0)
                .min(atlas.surface.height());
            if used_rows > 0 {
                std::ptr::write_bytes(base, 0, used_rows * row);
            }
        }
        locked.push(atlas);
        for (job, place) in &atlas.jobs {
            targets.push(Target {
                job,
                atlas: Some((atlas, *place)),
            });
        }
    }
    if created >= HAND_OVER {
        // The long texts first: their surfaces are taken as they are painted.
        let alone: Vec<Target<'_>> = jobs.iter().map(|job| Target { job, atlas: None }).collect();
        let mut rasters = paint_all(alone, per_thread, scale);
        rasters.extend(
            targets
                .iter()
                .filter_map(|t| Some((t.job.id, t.raster(scale)?))),
        );
        state.settle(&atlases, &rasters);
        let moved = take_moves(&moves, &mut rasters);
        let painting = Painting(Arc::default());
        let failed = painting.0.clone();
        let mut failed = failed.lock().unwrap_or_else(|err| err.into_inner());
        failed.extend(targets.iter().map(|target| target.job.id));
        hand_over(Rasters(rasters, moved, Some(painting)));
        let painted = paint_all(targets, per_thread, scale);
        unlock(&locked);
        failed.retain(|id| !painted.contains_key(id));
        return;
    }
    targets.extend(jobs.iter().map(|job| Target { job, atlas: None }));
    let mut rasters = paint_all(targets, per_thread, scale);
    unlock(&locked);
    state.settle(&atlases, &rasters);
    let moved = take_moves(&moves, &mut rasters);
    hand_over(Rasters(rasters, moved, None));
}

/// The fewest texts with new views, in atlases, for a batch to leave before
/// they are painted: the main thread makes the views meanwhile, and waits for
/// the painting before the pictures can reach the screen ([`Painting`]). Texts
/// that change in views they have give it too little to do meanwhile: a quotes
/// feed handed over early costs the main thread a fifth more time.
const HAND_OVER: usize = 64;

/// The rasters of `moves`, taken out of `rasters`.
fn take_moves(moves: &[Move], rasters: &mut FxHashMap<NodeId, Raster>) -> Vec<Moved> {
    moves
        .iter()
        .filter_map(|m| Some((m.id, rasters.remove(&m.id)?, m.from)))
        .collect()
}

/// Ends the writing into atlases [`paint`] locked.
fn unlock(locked: &[&Atlas]) {
    for atlas in locked {
        // SAFETY: locked by `paint`, and every thread painting into it is done.
        unsafe {
            atlas
                .surface
                .unlock(IOSurfaceLockOptions::empty(), std::ptr::null_mut())
        };
    }
}

/// Paints `targets` on this thread and as many others as they are worth.
fn paint_all(
    mut targets: Vec<Target<'_>>,
    per_thread: usize,
    scale: CGFloat,
) -> FxHashMap<NodeId, Raster> {
    // Glyph-stamp ASCII blits take ~0.5us each; skip GCD wakeup and sorting
    // overhead unless a batch is very large or includes non-ASCII CoreGraphics jobs.
    let all_ascii = targets.iter().all(|t| {
        t.job.text.shadow.is_none()
            && !t.job.text.has_backgrounds()
            && t.job
                .layout
                .downcast::<CoreTextLayout>()
                .is_some_and(|l| l.ascii_fast().is_some())
    });
    let effective_per_thread = if all_ascii {
        per_thread.max(384)
    } else {
        per_thread
    };
    let count_threads = targets.len().div_ceil(effective_per_thread);
    // Large non-ASCII paragraphs (CJK/bidi/emoji) spend ~0.5-1.5ms each in
    // CoreText/CoreGraphics, so even a small batch (e.g. 4-12 paragraphs)
    // benefits strongly from spreading across warm GCD threads.
    let area_threads = if !all_ascii && targets.len() >= 2 && per_thread <= PER_THREAD {
        let heavy_pixels: usize = targets
            .iter()
            .filter(|t| {
                t.job.text.shadow.is_some()
                    || t.job.text.has_backgrounds()
                    || !t
                        .job
                        .layout
                        .downcast::<CoreTextLayout>()
                        .is_some_and(|l| l.ascii_fast().is_some())
            })
            .map(|t| t.job.pixels(scale).map_or(0, |(w, h)| w * h))
            .sum();
        if heavy_pixels >= 200_000 {
            (heavy_pixels / 100_000).min(targets.len())
        } else {
            1
        }
    } else {
        1
    };
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(MAX_THREADS)
        .min(count_threads.max(area_threads))
        .max(1);
    let mut rasters = FxHashMap::default();
    if threads == 1 {
        rasters.extend(paint_share(targets.iter(), scale));
    } else {
        // Long texts first, spread over the threads in turn, so no thread
        // gets all of the long ones.
        targets.sort_unstable_by(|a, b| {
            (b.job.size.width * b.job.size.height)
                .total_cmp(&(a.job.size.width * a.job.size.height))
        });
        let targets = &targets;
        // Each share's rasters; a share that panicked leaves its empty: the
        // main thread draws its texts.
        let shares: Vec<std::sync::Mutex<Vec<(NodeId, Raster)>>> =
            (0..threads).map(|_| Default::default()).collect();
        parallel(threads, &|t| {
            let painted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                paint_share(targets.iter().skip(t).step_by(threads), scale)
            }));
            if let (Ok(painted), Ok(mut share)) = (painted, shares[t].lock()) {
                *share = painted;
            }
        });
        for share in shares {
            rasters.extend(share.into_inner().unwrap_or_default());
        }
    }
    rasters
}

/// The most pixels wide an atlas is.
const ATLAS_WIDTH: usize = 2048;

/// The most pixels tall an atlas is; a batch's texts past it go to another.
const ATLAS_HEIGHT: usize = 2048;

/// A text larger than this (pixels a side) gets a surface of its own: a
/// long paragraph would leave most of an atlas's shelf empty.
const ATLAS_ITEM_WIDTH: usize = 1024;
const ATLAS_ITEM_HEIGHT: usize = 256;

/// Transparent pixels between two texts in an atlas, so that sampling one
/// at its edge never picks up its neighbour.
const ATLAS_GAP: usize = 2;

/// An atlas's height is rounded up to this many pixels, so that the pool
/// has surfaces of a few sizes to reuse rather than one per batch.
const ATLAS_STEP: usize = 32;

/// Candidate atlas widths (pixels), smallest first, so small batches do not
/// allocate a full 2048px-wide surface while keeping a small set of reusable
/// widths in [`POOL`].
const ATLAS_WIDTHS: [usize; 3] = [512, 1024, ATLAS_WIDTH];

/// A text's own surface is up to this many pixels wider than its picture
/// (and its [`ATLAS_GAP`]), with height stepped by [`standalone_height`]
/// (at most 25% vertical headroom above 256 px): few enough sizes for the
/// pool to reuse while a window is resized or a streaming text grows.
const SURFACE_STEP_X: usize = 128;

/// `side` pixels and the [`ATLAS_GAP`] to clear past them, rounded up to a
/// multiple of `step` (at most [`MAX_SIDE`]).
fn stepped(side: usize, step: usize) -> usize {
    ((side + ATLAS_GAP).div_ceil(step) * step).min(MAX_SIDE)
}

/// Standalone text surface height: keeps [`ATLAS_STEP`] up to 256 px and
/// uses `<= 1.25×` steps above it (64 / 128 / 256 / 512 px) so a streaming
/// text growing from 40 px to [`MAX_SIDE`] reuses pooled tiers instead of
/// allocating a fresh kernel `IOSurface` per line, without over-allocating
/// tall live texts past 25%.
fn standalone_height(h: usize) -> usize {
    let step = if h <= 256 {
        ATLAS_STEP
    } else if h <= 512 {
        64
    } else if h <= 1024 {
        128
    } else if h <= 2048 {
        256
    } else {
        512
    };
    stepped(h, step)
}

/// Standalone text surface height bounds `(min_h, max_h, alloc_h)`:
/// `min_h` covers the picture plus [`ATLAS_GAP`], `alloc_h` is
/// [`standalone_height`], and `max_h` allows reusing an existing pooled
/// surface up to `1.25× min_h` (or `alloc_h` for heights `<= 256` px where
/// [`ATLAS_STEP`] exceeds 25%).
fn standalone_height_range(h: usize) -> (usize, usize, usize) {
    let min_h = (h + ATLAS_GAP).min(MAX_SIDE);
    let alloc_h = standalone_height(h);
    let max_h = (min_h + min_h / 4).max(alloc_h).min(MAX_SIDE);
    (min_h, max_h, alloc_h)
}

/// A text's place in an atlas: x, y, width and height in pixels from its
/// top left.
type Place = (usize, usize, usize, usize);

/// A surface a batch's texts share, each in its own place.
struct Atlas {
    surface: CFRetained<IOSurfaceRef>,
    jobs: Vec<(Job, Place)>,
}

impl Atlas {
    /// Packs the small texts of `jobs` into atlases, in shelves of the
    /// tallest first; the rest, to paint into surfaces of their own.
    fn pack(jobs: Vec<Job>, scale: CGFloat) -> (Vec<Atlas>, Vec<Job>) {
        let mut small: Vec<(Job, (usize, usize))> = Vec::with_capacity(jobs.len());
        let mut alone: Vec<Job> = Vec::new();
        for job in jobs {
            match job.pixels(scale) {
                Some((w, h)) if w <= ATLAS_ITEM_WIDTH && h <= ATLAS_ITEM_HEIGHT => {
                    small.push((job, (w, h)));
                }
                _ => alone.push(job),
            }
        }
        if small.len() < 2 {
            alone.extend(small.into_iter().map(|(job, _)| job));
            return (Vec::new(), alone);
        }
        small.sort_unstable_by_key(|(_, (_, h))| std::cmp::Reverse(*h));
        let mut max_w = 0usize;
        let mut est_area = 0usize;
        for (_, (w, h)) in &small {
            max_w = max_w.max(*w);
            est_area = est_area.saturating_add((*w + ATLAS_GAP) * (*h + ATLAS_GAP));
        }
        let atlas_width = ATLAS_WIDTHS
            .into_iter()
            .find(|&width| width >= max_w && est_area <= width * width)
            .unwrap_or(ATLAS_WIDTH);
        // Each page's texts and the height they take.
        let mut pages: Vec<(Vec<(Job, Place)>, usize)> = Vec::new();
        let mut page: Vec<(Job, Place)> = Vec::new();
        // The shelf being filled: its top, height and next free x.
        let (mut top, mut shelf, mut x) = (0, 0, 0);
        for (job, (w, h)) in small {
            if x + w > atlas_width {
                (top, shelf, x) = (top + shelf + ATLAS_GAP, 0, 0);
            }
            if top + h > ATLAS_HEIGHT {
                pages.push((std::mem::take(&mut page), top + shelf));
                (top, shelf, x) = (0, 0, 0);
            }
            page.push((job, (x, top, w, h)));
            x += w + ATLAS_GAP;
            shelf = shelf.max(h);
        }
        pages.push((page, top + shelf));
        let mut atlases = Vec::new();
        let mut rest = alone;
        for (jobs, height) in pages {
            // Stepped heights with up to 1.25x pooled reuse so minor layout
            // fluctuations (e.g. live numeric grids) reuse existing atlases
            // instead of allocating a new kernel IOSurface per 32px step.
            let min_h = (height.div_ceil(ATLAS_STEP) * ATLAS_STEP).min(ATLAS_HEIGHT);
            let max_h = (min_h + min_h / 4).min(ATLAS_HEIGHT);
            let surface = (jobs.len() > 1)
                .then(|| POOL.take_fit(atlas_width, min_h, max_h, min_h))
                .flatten();
            log::debug!(
                "text raster atlas: {} items -> {}x{} (max_w={}, est_area={})",
                jobs.len(),
                atlas_width,
                height,
                max_w,
                est_area
            );
            match surface {
                Some(surface) => atlases.push(Atlas { surface, jobs }),
                None => rest.extend(jobs.into_iter().map(|(job, _)| job)),
            }
        }
        (atlases, rest)
    }
}

/// A text to paint, and the atlas it goes into, if any (locked).
struct Target<'a> {
    job: &'a Job,
    atlas: Option<(&'a Atlas, Place)>,
}

// SAFETY: threads paint disjoint places of a locked atlas; IOSurfaces are
// shared between threads.
unsafe impl Sync for Target<'_> {}
unsafe impl Send for Target<'_> {}
unsafe impl Sync for Atlas {}

/// Paints `targets` on this thread: an atlas's texts through one bitmap
/// context over the whole atlas, made when this thread first paints into
/// it. Making and releasing a context costs more than painting a short
/// text, and both take CoreGraphics locks the other paint threads wait on.
fn paint_share<'a>(
    targets: impl Iterator<Item = &'a Target<'a>>,
    scale: CGFloat,
) -> Vec<(NodeId, Raster)> {
    let mut contexts: Vec<(*const Atlas, Option<CFRetained<CGContext>>)> = Vec::new();
    let mut painted = Vec::new();
    for target in targets {
        let raster = match target.atlas {
            None => target.job.paint(scale),
            Some((atlas, place)) => {
                if let Some(raster) = target.paint_ascii_in(atlas, place, scale) {
                    Some(raster)
                } else {
                    let key: *const Atlas = atlas;
                    let at = match contexts.iter().position(|(a, _)| *a == key) {
                        Some(at) => at,
                        None => {
                            // SAFETY: `paint` keeps the atlas locked for
                            // writing until every paint thread is done, and
                            // this context, dropped here, only writes where
                            // `Target::paint_in` clips it to.
                            contexts.push((key, unsafe { atlas_context(&atlas.surface) }));
                            contexts.len() - 1
                        }
                    };
                    contexts[at]
                        .1
                        .as_deref()
                        .and_then(|cx| target.paint_in(cx, atlas, place, scale))
                }
            }
        };
        if let Some(raster) = raster {
            painted.push((target.job.id, raster));
        }
    }
    for (_, cx) in &contexts {
        CGContext::flush(cx.as_deref());
    }
    painted
}

/// The fewest texts a thread paints: [`PER_THREAD`], or a test's own.
fn per_thread(#[allow(unused_variables)] state: &State) -> usize {
    #[cfg(test)]
    if let Some(n) = state.per_thread {
        return n;
    }
    PER_THREAD
}

/// Runs `work` for each of `0..n` on GCD's threads (and this one), back
/// once all are done: the threads stay up between batches, where spawning
/// a thread per share cost a few new threads every frame of a page whose
/// texts keep changing.
fn parallel(n: usize, work: &(dyn Fn(usize) + Sync)) {
    unsafe extern "C-unwind" fn run(context: *mut std::ffi::c_void, i: usize) {
        // SAFETY: `context` is `work` below, alive until `apply_f` returns.
        let work = unsafe { &*context.cast::<&(dyn Fn(usize) + Sync)>() };
        // A panic must not unwind into libdispatch: `work` catches its own,
        // this is the last guard.
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(i))).is_err() {
            log::error!("text raster share {i} panicked");
        }
    }
    // SAFETY: `run` reads `work` only while `apply_f` runs, which returns
    // once every iteration is done; `None` is `DISPATCH_APPLY_AUTO`, the
    // queue for the calling thread's quality of service.
    unsafe { DispatchQueue::apply_f(n, None, (&raw const work).cast_mut().cast(), run) };
}

/// A bitmap context over the whole of the locked `atlas`, font smoothing
/// on as [`paint_at`]'s.
///
/// # Safety
///
/// `atlas` is locked for writing and outlives the context.
unsafe fn atlas_context(atlas: &IOSurfaceRef) -> Option<CFRetained<CGContext>> {
    // SAFETY: a constant of CoreGraphics.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    // SAFETY: as the caller's: the locked surface's memory, `height` rows
    // of `bytes_per_row` bytes.
    let context = unsafe {
        CGBitmapContextCreate(
            atlas.base_address().as_ptr(),
            atlas.width(),
            atlas.height(),
            8,
            atlas.bytes_per_row(),
            Some(&space),
            CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
        )
    }?;
    let c = Some(&*context);
    CGContext::set_allows_font_smoothing(c, true);
    CGContext::set_should_smooth_fonts(c, true);
    Some(context)
}

impl Target<'_> {
    /// The raster of its place in its atlas, painted or not yet.
    fn raster(&self, scale: CGFloat) -> Option<Raster> {
        let (atlas, place) = self.atlas?;
        let layer = self.job.layer();
        Some(Raster {
            surface: atlas.surface.clone(),
            place: Some(place),
            size: layer.size,
            scale,
            origin: origin_of(layer),
            cut: self.job.cuts(),
            text: self.job.text.clone(),
            layout: self.job.layout.clone(),
        })
    }

    /// Paints an eligible ASCII-fast text directly into its `place` of
    /// `atlas` using cached glyph stamps without touching CoreGraphics.
    fn paint_ascii_in(&self, atlas: &Atlas, (x, y, w, h): Place, scale: CGFloat) -> Option<Raster> {
        let laid = self.job.layout.downcast::<CoreTextLayout>()?;
        let ascii = laid.ascii_fast()?;
        let surface = &atlas.surface;
        let row = surface.bytes_per_row();
        let origin = surface.base_address().as_ptr().cast::<u8>();
        // SAFETY: the atlas is locked for writing by `paint` until every
        // thread is done, its entire used vertical band was zero-cleared before
        // paint threads started, and this place is disjoint from every other thread's.
        let painted = unsafe {
            super::ascii::try_blit(
                origin,
                row,
                (x, y, w, h),
                scale,
                &self.job.text,
                ascii,
                self.job.content,
            )
        };
        painted.then(|| self.raster(scale)).flatten()
    }

    /// Paints its text into its `place` of `atlas` through `cx`, a
    /// context over the whole atlas ([`atlas_context`]).
    fn paint_in(
        &self,
        cx: &CGContext,
        atlas: &Atlas,
        (x, y, w, h): Place,
        scale: CGFloat,
    ) -> Option<Raster> {
        let laid = self.job.layout.downcast::<CoreTextLayout>()?;
        let surface = &atlas.surface;
        let c = Some(cx);
        // The context's y is up from the atlas's last row: the place's top
        // is `height - y` up, and nothing draws outside it.
        let top = (surface.height() - y) as CGFloat;
        CGContext::save_g_state(c);
        CGContext::clip_to_rect(
            c,
            CGRect::new(
                CGPoint::new(x as CGFloat, top - h as CGFloat),
                CGSize::new(w as CGFloat, h as CGFloat),
            ),
        );
        // y down from the place's top, in points, as [`paint_at`]'s.
        CGContext::translate_ctm(c, x as CGFloat, top);
        CGContext::scale_ctm(c, scale, -scale);
        let row = surface.bytes_per_row();
        // SAFETY: the atlas is locked for writing by `paint` until every
        // thread is done, was cleared, and holds the place, which no other
        // text has.
        unsafe {
            let first = surface.base_address().as_ptr().cast::<u8>();
            let pixels = Picture {
                base: first.add(y * row + x * 4),
                row,
                size: (w, h),
            };
            self.job
                .draw(cx, laid, scale, pixels, Look::default(), None);
        }
        CGContext::restore_g_state(c);
        self.raster(scale)
    }
}

/// What a view shows its text with that the text itself does not tell.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Look {
    /// An animated or transitioning color, over the spans' own.
    pub(super) color: Option<Color>,
    /// The characters highlighted in the picture itself.
    pub(super) selected: Option<(u32, u32)>,
}

/// A picture that [`repaint`] made, to draw only what changes in it the next
/// time.
pub(super) struct Painted {
    /// Its surface's address: it is the picture while the layer shows it.
    surface: usize,
    text: Arc<AttributedText>,
    look: Look,
    /// Its layer's bounds and density, and the view's size without a shadow.
    layer: CGRect,
    scale: CGFloat,
    view: CGSize,
    /// Where its shadow was cast from ([`Job::draw`]).
    grid: (isize, isize),
}

/// The rows `from` to `to` of a picture `height` rows high, and those from
/// `top` to `end`, whose glyphs cast into them.
struct Part {
    from: usize,
    to: usize,
    top: usize,
    end: usize,
    height: usize,
    /// [`Painted::grid`].
    grid: (isize, isize),
}

#[cfg(test)]
thread_local! {
    /// How many pictures this thread drew a part of alone.
    pub(super) static PARTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The fewest lines of a text of which a part is worth drawing alone.
const PART_LINES: usize = 6;

/// A text to paint: of a batch, or for its view ([`repaint`]).
struct Job {
    id: NodeId,
    /// Its view is new in this batch.
    created: bool,
    text: Arc<AttributedText>,
    layout: TextLayout,
    content: nsh_core::Bounds<Points>,
    /// Its view's size (points), which its content layer has without the
    /// text's shadow ([`Job::layer`]).
    size: CGSize,
    /// Whether the view clips.
    clips: bool,
}

impl Job {
    /// Its content layer's bounds (points): past the view's top left, its
    /// origin is negative. Not kept: few texts have a shadow, and every text
    /// of a batch is moved about as it is packed.
    fn layer(&self) -> CGRect {
        super::drawn_box(
            &self.text,
            &self.layout,
            self.content,
            self.size,
            self.clips,
        )
    }

    /// Whether its picture misses some of a text with a shadow: it clips the
    /// glyphs to the layer without the shadow ([`super::paint_in`]).
    fn cuts(&self) -> bool {
        self.text.shadow.is_some() && super::cut(self.content, self.size)
    }

    /// The portion of the layer (from top-left, in points) that actually
    /// receives ink. Wide flex-stretched views with short left-aligned text
    /// pack only their tight ink box instead of empty trailing whitespace;
    /// `CALayer`'s `kCAGravityBottomLeft` renders `contentsRect` at its
    /// intrinsic pixel size pinned to visual top-left without stretching.
    fn paint_size(&self) -> Option<CGSize> {
        let laid = self.layout.downcast::<CoreTextLayout>()?;
        if self.text.text.is_empty() && !self.text.has_backgrounds() {
            return None;
        }
        if !self.text.text.is_empty()
            && let Some(tight) = laid.tight_size()
        {
            let (pad_x, pad_y) = if laid.ascii_fast().is_some() && self.text.shadow.is_none() {
                (1.5, 1.5)
            } else {
                let (px, py) = super::paint_margins(&self.text);
                // Underlines can reach past the tight box.
                (px, py.max(super::underline_overflow(&self.layout) + 2.0))
            };
            let CGRect { origin, size } = self.layer();
            let w = (self.content.origin.x.0 as CGFloat - origin.x + tight.width + pad_x)
                .min(size.width)
                .max(1.0);
            let h = (self.content.origin.y.0 as CGFloat - origin.y + tight.height + pad_y)
                .min(size.height)
                .max(1.0);
            return Some(CGSize::new(w, h));
        }
        Some(self.layer().size)
    }

    /// Its picture's size in pixels at `scale`, if it is painted off the
    /// main thread at all.
    fn pixels(&self, scale: CGFloat) -> Option<(usize, usize)> {
        Self::in_pixels(self.paint_size()?, scale)
    }

    /// A picture of `size` points in pixels, unless it is too large.
    fn in_pixels(size: CGSize, scale: CGFloat) -> Option<(usize, usize)> {
        let (w, h) = ((size.width * scale).ceil(), (size.height * scale).ceil());
        if !(w >= 1.0 && h >= 1.0) || w > MAX_SIDE as CGFloat || h > MAX_SIDE as CGFloat {
            return None;
        }
        Some((w as usize, h as usize))
    }

    /// The blurred shadow to cast from its glyphs once they are drawn, if it
    /// has one ([`super::blur`]). As Core Graphics takes it: the radius up
    /// to whole pixels, the offset to the nearest.
    fn blurred(&self, scale: CGFloat) -> Option<blur::Shadow> {
        let shadow = self.text.shadow?;
        let radius = shadow.radius.0 as CGFloat * scale;
        if radius.is_nan() || radius < 0.5 || shadow.color.is_transparent() {
            return None;
        }
        // No farther than past any picture.
        let far = 2.0 * MAX_SIDE as CGFloat;
        let pixels = |v: f32| (v as CGFloat * scale).round().clamp(-far, far) as isize;
        let [r, g, b, a] = shadow.color.0.to_be_bytes();
        let premultiplied = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
        Some(blur::Shadow {
            dx: pixels(shadow.offset_x.0),
            dy: pixels(shadow.offset_y.0),
            radius: radius.ceil().min(far) as usize,
            color: [premultiplied(b), premultiplied(g), premultiplied(r), a],
        })
    }

    /// Which sides (left, top, right, bottom) of its picture of `size` points
    /// some of its ink may stand past without touching them: above and below
    /// a line shorter than its font (an accent over its letter, an underline),
    /// and any side where marks stack or a short line leans. Only the glyphs
    /// of those last two are asked for their bounds, which costs half of what
    /// drawing them does.
    fn passes(&self, laid: &CoreTextLayout, size: CGSize) -> [bool; 4] {
        let (from, origin) = (self.content.origin, self.layer().origin);
        let x = from.x.0 as CGFloat - origin.x;
        // The lines are y up from the bottom of their box.
        let top = from.y.0 as CGFloat - origin.y;
        let bottom = top + self.content.size.height.0 as CGFloat;
        let rises = self.text.spans.iter().map(|s| super::glyph_rise(&s.style));
        let rise = rises.fold(0.0, f32::max) as CGFloat;
        // A view that does not clip mostly has room for it in its layer.
        let short = |room: CGFloat| rise > 0.0 && (self.clips || rise > room);
        let mut passes = [false, short(top), false, short(size.height - bottom)];
        // Combining marks, and the scripts that have them.
        let stacks = |c| {
            matches!(
                c,
                '\u{300}'..='\u{36f}'
                    | '\u{590}'..='\u{1fff}'
                    | '\u{20d0}'..='\u{20ff}'
                    | '\u{a800}'..='\u{abff}'
                    | '\u{fb1d}'..='\u{feff}'
                    | '\u{10a00}'..='\u{11fff}'
            )
        };
        // A leaning letter of a short line may pass a corner alone.
        let leans = rise > 0.0 && self.text.spans.iter().any(|s| s.style.italic);
        if !leans && !self.text.text.chars().any(stacks) {
            return passes;
        }
        for line in &laid.lines {
            // SAFETY: a valid line.
            let ink = unsafe {
                let glyphs = CTLineBoundsOptions::UseGlyphPathBounds;
                line.line.bounds_with_options(glyphs)
            };
            // No glyphs: none, or a null rectangle.
            if !(ink.size.width > 0.0 && ink.size.height > 0.0) {
                continue;
            }
            let left = x + line.origin.x + ink.origin.x;
            let low = bottom - line.origin.y - ink.origin.y;
            passes[0] |= left < 0.0;
            passes[1] |= low - ink.size.height < 0.0;
            passes[2] |= left + ink.size.width > size.width;
            passes[3] |= low > size.height;
        }
        passes
    }

    /// How many pixels past each side of its picture (left, top, right,
    /// bottom) ink may stand whose `shadow` falls into it: none past a side
    /// nothing passes (`passed`), nor farther than a glyph is large.
    fn room_past(&self, passed: [bool; 4], shadow: blur::Shadow, scale: CGFloat) -> [usize; 4] {
        if passed == [false; 4] {
            return [0; 4];
        }
        let sizes = self.text.spans.iter().map(|s| s.style.font_size.0);
        let glyph = (sizes.fold(0.0, f32::max) as CGFloat * scale).ceil();
        let glyph = glyph.min(MAX_SIDE as CGFloat) as isize;
        let (dx, dy, blur) = (shadow.dx, shadow.dy, shadow.radius as isize);
        let reach = [blur + dx, blur + dy, blur - dx, blur - dy];
        std::array::from_fn(|i| {
            if passed[i] {
                reach[i].clamp(0, glyph) as usize
            } else {
                0
            }
        })
    }

    /// Casts `shadow` into `pixels` from them and from strips around them, in
    /// which its glyphs are drawn again: what stands `past` them.
    ///
    /// # Safety
    ///
    /// As [`Job::draw`]'s.
    unsafe fn cast_from_past(
        &self,
        laid: &CoreTextLayout,
        scale: CGFloat,
        pixels: Picture,
        shadow: blur::Shadow,
        [left, top, right, bottom]: [usize; 4],
        color: Option<Color>,
    ) -> Option<Option<(isize, isize)>> {
        let (w, h) = pixels.size;
        let wide = left + w + right;
        let strips = [
            (0, 0, wide, top),
            (0, top + h, wide, bottom),
            (0, top, left, h),
            (left + w, top, right, h),
        ];
        let origin = self.layer().origin;
        let mut memory = Vec::new();
        let mut source = vec![(pixels, left, top)];
        for (x, y, w, h) in strips {
            if w == 0 || h == 0 {
                continue;
            }
            let mut glyphs = vec![0u8; w * h * 4];
            let base = glyphs.as_mut_ptr();
            // SAFETY: `h` rows of `w` pixels of its own.
            unsafe {
                paint_at(base.cast(), w * 4, (w, h), scale, |cx| {
                    CGContext::translate_ctm(
                        Some(cx),
                        (left as CGFloat - x as CGFloat) / scale - origin.x,
                        (top as CGFloat - y as CGFloat) / scale - origin.y,
                    );
                    let (text, content) = (&self.text, self.content);
                    super::paint_in(cx, text, laid, content, None, color, None, self.size);
                })?;
            }
            let (row, size) = (w * 4, (w, h));
            source.push((Picture { base, row, size }, x, y));
            memory.push(glyphs);
        }
        let shadow = blur::Shadow {
            dx: shadow.dx - left as isize,
            dy: shadow.dy - top as isize,
            ..shadow
        };
        // SAFETY: as the caller's, and the strips' own memory, kept until
        // here.
        let grid = unsafe { blur::cast(blur::Source(&source), pixels, shadow, None) };
        drop(memory);
        Some(grid.map(|(x, y)| (x - left as isize, y - top as isize)))
    }

    /// Draws it in `cx`, in points from its picture's top left, y down.
    /// `pixels` are the picture's in the context's memory. Returns where its
    /// blurred shadow was cast from ([`blur::cast`]), for a part of it to go
    /// on from.
    ///
    /// Of a `part`, `pixels` are its rows from the top to the end, and none
    /// of it is cast where ink that passes the picture may cast into them.
    ///
    /// # Safety
    ///
    /// `pixels` are empty, writable and this call's alone.
    unsafe fn draw(
        &self,
        cx: &CGContext,
        laid: &CoreTextLayout,
        scale: CGFloat,
        pixels: Picture,
        Look { color, selected }: Look,
        part: Option<&Part>,
    ) -> Option<(isize, isize)> {
        let c = Some(cx);
        let origin = self.layer().origin;
        if let Some(part) = part {
            CGContext::translate_ctm(c, 0.0, -(part.top as CGFloat) / scale);
        }
        if origin != CGPoint::ZERO {
            CGContext::translate_ctm(c, -origin.x, -origin.y);
        }
        let (text, content, plain) = (&self.text, self.content, self.size);
        let Some(shadow) = self.blurred(scale) else {
            let base = Some(pixel_space(scale));
            super::paint_in(cx, text, laid, content, selected, color, base, plain);
            return None;
        };
        super::paint_in(cx, text, laid, content, None, color, None, plain);
        CGContext::flush(c);
        let clip = super::clip_of(content, laid, plain);
        // SAFETY: as the caller's; the context has drawn what it was given.
        let cast = unsafe {
            // Ink may pass the picture (an accent above a short line, a
            // leaning letter) and its shadow fall into it. Clipped glyphs
            // cast nothing from there.
            let past = match clip {
                None => {
                    let (w, h) = (pixels.size.0, part.map_or(pixels.size.1, |p| p.height));
                    let size = CGSize::new(w as CGFloat / scale, h as CGFloat / scale);
                    let (inked, passes) = (pixels.inked_sides(), self.passes(laid, size));
                    let passed = std::array::from_fn(|i| {
                        // A part that ends at other lines has all that casts
                        // into it.
                        let ends = match (i, part) {
                            (1, Some(part)) => part.top == 0,
                            (3, Some(part)) => part.end == part.height,
                            _ => true,
                        };
                        ends && (inked[i] || passes[i])
                    });
                    self.room_past(passed, shadow, scale)
                }
                Some(_) => [0; 4],
            };
            let grid = part.map(|p| (p.grid.0, p.grid.1 - p.top as isize));
            let whole = || blur::cast(blur::Source(&[(pixels, 0, 0)]), pixels, shadow, grid);
            if past == [0; 4] {
                whole()
            } else if part.is_some() {
                return None;
            } else {
                let grid = self.cast_from_past(laid, scale, pixels, shadow, past, color);
                // No part of it could be drawn alone, if ink passes its sides.
                let parts = past[0] == 0 && past[2] == 0;
                grid.unwrap_or_else(whole).filter(|_| parts)
            }
        };
        if text.has_backgrounds() || selected.is_some() {
            CGContext::save_g_state(c);
            CGContext::set_blend_mode(c, CGBlendMode::DestinationOver);
            if let Some(clip) = clip {
                CGContext::clip_to_rect(c, clip);
            }
            // From the top down: each goes under what is there.
            if let Some(range) = selected {
                super::fill_selection(cx, text, laid, content, range);
            }
            if text.has_backgrounds() {
                super::draw_backgrounds(cx, text, laid, content, true);
            }
            CGContext::restore_g_state(c);
        }
        cast
    }

    /// Draws the rows from `part.from` to `part.to` of its picture into
    /// `pixels`, all of it, and copies the rest from `old`, the same picture
    /// with other rows there; whether it could.
    ///
    /// # Safety
    ///
    /// As [`Job::draw`]'s; `old` is readable and as large.
    unsafe fn draw_part(
        &self,
        laid: &CoreTextLayout,
        scale: CGFloat,
        pixels: Picture,
        look: Look,
        part: &Part,
        old: Picture,
    ) -> Option<()> {
        let (w, h) = pixels.size;
        let rows = part.end - part.top;
        let mut drawn = vec![0u8; w * rows * 4];
        let base = drawn.as_mut_ptr();
        let size = (w, rows);
        let mut cast = None;
        // SAFETY: `rows` rows of `w` pixels of its own, and the caller's.
        unsafe {
            paint_at(base.cast(), w * 4, size, scale, |cx| {
                let row = w * 4;
                let drawn = Picture { base, row, size };
                cast = self.draw(cx, laid, scale, drawn, look, Some(part));
            })?;
            cast?;
            for y in 0..h {
                let from = if (part.from..part.to).contains(&y) {
                    base.add((y - part.top) * w * 4).cast_const()
                } else {
                    old.base.add(y * old.row).cast_const()
                };
                std::ptr::copy_nonoverlapping(from, pixels.base.add(y * pixels.row), w * 4);
            }
        }
        Some(())
    }

    /// The rows of its picture of `h` pixel rows to draw again where `was`,
    /// which the picture shows, and it are drawn otherwise, if they are few.
    fn part(&self, laid: &CoreTextLayout, scale: CGFloat, h: usize, was: &Painted) -> Option<Part> {
        let shadow = self.blurred(scale)?;
        let Damage::Rect(rect) =
            super::recolored_damage(&was.text, &self.text, laid, self.content, 1.0)
        else {
            return None;
        };
        let top = (rect.origin.y.0 as CGFloat - self.layer().origin.y) * scale;
        let bottom = top + rect.size.height.0 as CGFloat * scale;
        let inside = |v: CGFloat| v.clamp(0.0, h as CGFloat) as usize;
        let (from, to) = (inside(top.floor()), inside(bottom.ceil()));
        // What casts into them, from a row on that the density halves at.
        let (reach, step) = blur::reach(shadow.radius);
        let reach = reach as isize;
        let up = from.saturating_add_signed(-(reach + shadow.dy).max(0));
        let up = up.saturating_sub((up as isize - was.grid.1).rem_euclid(step as isize) as usize);
        let end = to.saturating_add_signed((reach - shadow.dy).max(0)).min(h);
        (from < to && (end - up) * 2 <= h).then_some(Part {
            from,
            to,
            top: up,
            end,
            height: h,
            grid: was.grid,
        })
    }

    /// Its picture at `scale`, or `None` when the main thread is to draw
    /// it (nothing to show, too large, not CoreText's, or no surface).
    fn paint(&self, scale: CGFloat) -> Option<Raster> {
        self.paint_over(scale, Look::default(), None, &mut None)
    }

    /// [`Job::paint`] with a `look`, and where its shadow was cast from
    /// ([`Job::draw`]). What `old`, a surface as large, shows is taken from
    /// it where it stays.
    fn paint_over(
        &self,
        scale: CGFloat,
        look: Look,
        old: Option<(&IOSurfaceRef, &Painted)>,
        grid: &mut Option<(isize, isize)>,
    ) -> Option<Raster> {
        let laid = self.layout.downcast::<CoreTextLayout>()?;
        let (w, h) = match look.selected {
            // A highlight reaches past the glyphs.
            Some(_) => Self::in_pixels(self.layer().size, scale)?,
            None => self.pixels(scale)?,
        };
        // A stepped size (plus `[min_h, 1.25·min_h]` height reuse in the pool),
        // so that a text whose size changes every frame (a window resize or a
        // streaming text growing line by line) paints into a pooled surface
        // rather than faulting a new kernel IOSurface per frame. The picture
        // is the surface's top left `w` × `h`, shown through `contentsRect`
        // as an atlas place is.
        let sw = stepped(w, SURFACE_STEP_X);
        let (min_h, max_h, alloc_h) = standalone_height_range(h);
        let surface = POOL.take_fit(sw, min_h, max_h, alloc_h)?;
        let (sw, sh) = (surface.width(), surface.height());
        // SAFETY: the surface is this thread's alone (new, or a pooled one
        // nothing else holds or shows, see [`Pool::take`]): locked for
        // writing while the context draws into its memory, `sh` rows of
        // `bytes_per_row` bytes, and unlocked before anyone else sees it.
        unsafe {
            if surface.lock(IOSurfaceLockOptions::empty(), std::ptr::null_mut()) != 0 {
                return None;
            }
            let pixels = Picture {
                base: surface.base_address().as_ptr().cast::<u8>(),
                row: surface.bytes_per_row(),
                size: (w, h),
            };
            let ascii = laid.ascii_fast().filter(|_| self.text.shadow.is_none());
            let painted = if let Some(ascii) = ascii {
                let row = surface.bytes_per_row();
                let origin = surface.base_address().as_ptr().cast::<u8>();
                let clear_rows = (h + ATLAS_GAP).min(sh);
                std::ptr::write_bytes(origin, 0, clear_rows * row);
                if super::ascii::try_blit(
                    origin,
                    row,
                    (0, 0, w, h),
                    scale,
                    &self.text,
                    ascii,
                    self.content,
                ) {
                    Some(())
                } else {
                    paint_into(&surface, (w, h), scale, |cx| {
                        self.draw(cx, laid, scale, pixels, look, None);
                    })
                }
            } else {
                // A pooled surface holds what it showed before: the gaps to
                // the picture's right and below are cleared, as an atlas
                // place's are, so that nothing stale is where Core Animation
                // samples its edges. The rest is never sampled.
                if (sw, sh) != (w, h) {
                    let row = surface.bytes_per_row();
                    let origin = surface.base_address().as_ptr().cast::<u8>();
                    let right = (w + ATLAS_GAP).min(sw);
                    for r in 0..h {
                        std::ptr::write_bytes(origin.add(r * row + w * 4), 0, (right - w) * 4);
                    }
                    for r in h..(h + ATLAS_GAP).min(sh) {
                        std::ptr::write_bytes(origin.add(r * row), 0, right * 4);
                    }
                }
                let part = old.and_then(|(shown, was)| {
                    let part = self.part(laid, scale, h, was)?;
                    let lock = IOSurfaceLockOptions::ReadOnly;
                    if shown.lock(lock, std::ptr::null_mut()) != 0 {
                        return None;
                    }
                    let from = Picture {
                        base: shown.base_address().as_ptr().cast::<u8>(),
                        row: shown.bytes_per_row(),
                        size: (w, h),
                    };
                    let drawn = self.draw_part(laid, scale, pixels, look, &part, from);
                    shown.unlock(lock, std::ptr::null_mut());
                    *grid = drawn.map(|()| part.grid);
                    #[cfg(test)]
                    PARTS.with(|n| n.set(n.get() + usize::from(drawn.is_some())));
                    drawn
                });
                part.or_else(|| {
                    paint_into(&surface, (w, h), scale, |cx| {
                        *grid = self.draw(cx, laid, scale, pixels, look, None);
                    })
                })
            };
            surface.unlock(IOSurfaceLockOptions::empty(), std::ptr::null_mut());
            painted?;
        }
        let layer = self.layer();
        Some(Raster {
            place: ((sw, sh) != (w, h)).then_some((0, 0, w, h)),
            surface,
            size: layer.size,
            scale,
            origin: origin_of(layer),
            cut: self.cuts(),
            text: self.text.clone(),
            layout: self.layout.clone(),
        })
    }
}

/// Runs `paint` into the locked `surface` of `w` × `h` pixels, cleared,
/// y down in points at `scale`: as Core Animation hands a content layer's
/// delegate its context, font smoothing on (Core Animation smooths, which
/// darkens stems, in the backing stores of layers that are not opaque too;
/// a raster drawn without it looked lighter on every glyph).
///
/// # Safety
///
/// `surface` is locked for writing and is `w` × `h` `'BGRA'` pixels.
unsafe fn paint_into(
    surface: &IOSurfaceRef,
    (w, h): (usize, usize),
    scale: CGFloat,
    paint: impl FnOnce(&CGContext),
) -> Option<()> {
    // SAFETY: as the caller's.
    unsafe {
        paint_at(
            surface.base_address().as_ptr(),
            surface.bytes_per_row(),
            (w, h),
            scale,
            paint,
        )
    }
}

/// The transform from a picture's space (points, y down) at `scale` to the
/// base space of the bitmap context it is painted in: its pixels, y up.
pub(super) fn pixel_space(scale: CGFloat) -> CGAffineTransform {
    CGAffineTransform {
        a: scale,
        b: 0.0,
        c: 0.0,
        d: -scale,
        tx: 0.0,
        ty: 0.0,
    }
}

/// [`paint_into`] the `w` × `h` pixels at `base`, rows `bytes_per_row`
/// apart (a place in an atlas, or a whole surface).
///
/// # Safety
///
/// `base` is writable memory of `h` rows of `bytes_per_row` bytes, the
/// first `w * 4` of each this call's alone.
unsafe fn paint_at(
    base: *mut std::ffi::c_void,
    bytes_per_row: usize,
    (w, h): (usize, usize),
    scale: CGFloat,
    paint: impl FnOnce(&CGContext),
) -> Option<()> {
    // SAFETY: a constant of CoreGraphics.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    // SAFETY: the surface's memory, locked by the caller, holds `h` rows of
    // `bytes_per_row` bytes and outlives the context, dropped here.
    let context = unsafe {
        CGBitmapContextCreate(
            base,
            w,
            h,
            8,
            bytes_per_row,
            Some(&space),
            CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
        )
    }?;
    let c = Some(&*context);
    let full = CGRect::new(
        CGPoint::new(0.0, 0.0),
        CGSize::new(w as CGFloat, h as CGFloat),
    );
    CGContext::clear_rect(c, full);
    CGContext::set_allows_font_smoothing(c, true);
    CGContext::set_should_smooth_fonts(c, true);
    // Memory's first row is the picture's top, which a layer shows at its
    // top: y down from there, in points.
    CGContext::translate_ctm(c, 0.0, h as CGFloat);
    CGContext::scale_ctm(c, scale, -scale);
    paint(&context);
    CGContext::flush(c);
    Some(())
}

/// An IOSurface of `w` × `h` premultiplied `'BGRA'` pixels in sRGB, the
/// space the texts' colors are in.
fn surface(w: usize, h: usize) -> Option<CFRetained<IOSurfaceRef>> {
    // SAFETY: constants of IOSurface.
    let (keys, row): ([&CFString; 5], usize) = unsafe {
        (
            [
                kIOSurfaceWidth,
                kIOSurfaceHeight,
                kIOSurfaceBytesPerElement,
                kIOSurfaceBytesPerRow,
                kIOSurfacePixelFormat,
            ],
            IOSurfaceRef::align_property(kIOSurfaceBytesPerRow, w * 4),
        )
    };
    let numbers = [
        CFNumber::new_i64(w as i64),
        CFNumber::new_i64(h as i64),
        CFNumber::new_i32(4),
        CFNumber::new_i64(row as i64),
        CFNumber::new_i32(BGRA),
    ];
    let values: Vec<&CFType> = numbers.iter().map(|n| n.as_ref()).collect();
    let properties = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
    // SAFETY: the dictionary holds IOSurface's properties, numbers each.
    let surface = unsafe { IOSurfaceRef::new(properties.as_opaque()) }?;
    // The window server matches the colors from sRGB to the display's
    // (`kCGColorSpaceSRGB`'s value is its name).
    let srgb = CFString::from_static_str("kCGColorSpaceSRGB");
    // SAFETY: a color space name is a valid `IOSurfaceColorSpace`.
    unsafe { surface.set_value(kIOSurfaceColorSpace, srgb.as_ref()) };
    Some(surface)
}

/// The surfaces of the rasters painted, by pixel size, to paint again
/// once nothing shows them: a recycled list cell paints a text of the same
/// size as the one it showed, and making an IOSurface is a call into the
/// kernel that costs more than painting a short text into it.
///
/// Once no batch came for [`QUIET`], the kept surfaces nothing shows are
/// made volatile ([`Pool::collect`]); while batches keep coming (a label
/// that ticks), those nothing has shown for [`QUIET`] are. Their memory no
/// longer counts as the app's, which would otherwise keep the texts of a
/// closed window (up to [`POOL_BYTES`]), and the system may take it back
/// under memory pressure.
/// Painting into one again makes it non-volatile first; what the system
/// took back reads as cleared memory, and [`paint_into`] clears it anyway.
static POOL: Pool = Pool::new();

/// At most this many surfaces of one size are kept to be reused.
const POOL_PER_SIZE: usize = 64;

/// At most this many bytes of surfaces are kept to be reused; past it, the
/// least recently used free ones are let go. Fits triple-buffered full-width
/// Retina atlases without kernel surface thrashing while bounding idle footprint.
const POOL_BYTES: usize = 24 << 20;

/// How long no batch comes before the pool marks the surfaces nothing shows
/// volatile: time for the main thread to apply the last batch and for the
/// window server to let go of what it replaced. Batches that keep coming
/// (a list scrolling) paint into the surfaces they free again soon, and
/// marking those in between would cost two calls into the kernel each.
const QUIET: Duration = Duration::from_secs(1);

/// How many times in a row a quiet pool looks again for surfaces only the
/// window server still shows, before it waits for the next batch: it lets
/// go of a layer's old contents a few frames after the layer did, and one
/// it keeps showing (a minimized window's) is not polled for.
const RETRIES: u32 = 8;

struct Pool {
    state: std::sync::Mutex<PoolState>,
    /// Whether a kept surface may not be volatile: a collection has
    /// something to look at.
    dirty: AtomicBool,
    /// When the last batch came ([`now`]).
    last_batch: AtomicU64,
    /// Whether a collection is due, so that one is at a time.
    armed: AtomicBool,
    /// Collections in a row since the last batch that looked again
    /// ([`RETRIES`]).
    retries: AtomicU32,
}

#[derive(Default)]
struct PoolState {
    sizes: FxHashMap<(usize, usize), Vec<Pooled>>,
    bytes: usize,
    /// Counts the surfaces taken, to tell the least recently used.
    clock: u64,
    #[cfg(test)]
    allocations: usize,
}

struct Pooled {
    surface: CFRetained<IOSurfaceRef>,
    used: u64,
    /// Whether it is volatile ([`Pool::collect`]).
    volatile: bool,
    /// Since when a collection first saw nothing show it ([`now`]).
    free_since: Option<u64>,
}

// SAFETY: IOSurfaces are shared between threads (and processes); the pool
// hands one out only while nothing else holds it.
unsafe impl Send for Pooled {}

impl Pooled {
    /// Whether nothing but the pool holds it, in this process (a layer's
    /// `contents`, a raster) or out of it (the window server showing it).
    fn free(&self) -> bool {
        self.surface.retain_count() == 1 && !self.surface.is_in_use()
    }

    /// Whether only the window server still shows it: it lets go soon.
    fn shown_out_of_process(&self) -> bool {
        self.surface.retain_count() == 1 && self.surface.is_in_use()
    }

    /// Makes it non-volatile to paint into; whether it is.
    fn keep(&mut self) -> bool {
        if self.volatile {
            self.volatile = !purgeable(
                &self.surface,
                IOSurfacePurgeabilityState::PurgeableNonVolatile,
            );
        }
        !self.volatile
    }

    fn bytes(&self) -> usize {
        self.surface.bytes_per_row() * self.surface.height()
    }
}

impl Pool {
    const fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(PoolState {
                sizes: FxHashMap::with_hasher(rustc_hash::FxBuildHasher),
                bytes: 0,
                clock: 0,
                #[cfg(test)]
                allocations: 0,
            }),
            dirty: AtomicBool::new(false),
            last_batch: AtomicU64::new(0),
            armed: AtomicBool::new(false),
            retries: AtomicU32::new(0),
        }
    }

    /// Notes a batch handed over at `now` ([`now`]): once no other comes for
    /// [`QUIET`], the surfaces nothing shows are marked volatile. `after`
    /// looks again after a delay ([`collect_after`]).
    fn batch(&self, now: u64, after: impl FnOnce(Duration)) {
        self.last_batch.store(now, Ordering::SeqCst);
        self.retries.store(0, Ordering::SeqCst);
        if self.dirty.load(Ordering::SeqCst) && !self.armed.swap(true, Ordering::SeqCst) {
            after(QUIET);
        }
    }

    /// The collection due at `now`: marks the surfaces nothing shows
    /// volatile if no batch came for [`QUIET`]; else only those nothing has
    /// shown for [`QUIET`], and waits for the rest of it. A quiet pool looks
    /// again (up to [`RETRIES`] times) while the window server still shows
    /// a surface nothing else holds.
    fn due(&self, now: u64, after: impl FnOnce(Duration)) {
        // Disarmed first: a batch noted from here on arms a collection of
        // its own, and one noted before is seen below.
        self.armed.store(false, Ordering::SeqCst);
        let quiet =
            Duration::from_nanos(now.saturating_sub(self.last_batch.load(Ordering::SeqCst)));
        let again = self.collect(now, quiet >= QUIET);
        let delay = if quiet < QUIET {
            Some(QUIET - quiet)
        } else if again && self.retries.fetch_add(1, Ordering::SeqCst) < RETRIES {
            Some(QUIET)
        } else {
            None
        };
        if let Some(delay) = delay
            && self.dirty.load(Ordering::SeqCst)
            && !self.armed.swap(true, Ordering::SeqCst)
        {
            after(delay);
        }
    }

    /// Marks the kept surfaces nothing shows volatile: all of them, or
    /// (while batches keep coming) those nothing has shown for [`QUIET`];
    /// whether one may be marked if looked at again (nothing in the app
    /// shows it but it is not marked yet).
    fn collect(&self, now: u64, all: bool) -> bool {
        let Ok(mut pool) = self.state.lock() else {
            return false;
        };
        let mut dirty = false;
        let mut again = false;
        for pooled in pool.sizes.values_mut().flatten() {
            if !pooled.volatile {
                if pooled.free() {
                    let since = *pooled.free_since.get_or_insert(now);
                    if all || now.saturating_sub(since) >= QUIET.as_nanos() as u64 {
                        pooled.volatile = purgeable(
                            &pooled.surface,
                            IOSurfacePurgeabilityState::PurgeableVolatile,
                        );
                    }
                    again |= !pooled.volatile;
                } else {
                    pooled.free_since = None;
                    again |= pooled.shown_out_of_process();
                }
            }
            dirty |= !pooled.volatile;
        }
        self.dirty.store(dirty, Ordering::SeqCst);
        again
    }

    /// A surface of exact size `w` × `h` pixels.
    #[cfg(test)]
    fn take(&self, w: usize, h: usize) -> Option<CFRetained<IOSurfaceRef>> {
        self.take_fit(w, h, h, h)
    }

    /// A surface of width `w` and height in `min_h..=max_h` (allocating
    /// `w` × `alloc_h` on miss), kept in the pool to reuse once nothing shows
    /// it. Checks exact `(w, alloc_h)` first, then the smallest free surface
    /// of width `w` whose height fits `min_h..=max_h`.
    ///
    /// The pool is locked only to look a surface up and to keep a new one:
    /// making an IOSurface is a call into the kernel, and a batch's paint
    /// threads all take surfaces at once. While a window is resized every
    /// text's size is new, so each take makes one: made under the lock,
    /// the threads would wait on each other's and paint in turn.
    fn take_fit(
        &self,
        w: usize,
        min_h: usize,
        max_h: usize,
        alloc_h: usize,
    ) -> Option<CFRetained<IOSurfaceRef>> {
        let Ok(mut pool) = self.state.lock() else {
            return surface(w, alloc_h);
        };
        pool.clock += 1;
        let clock = pool.clock;
        if let Some(pooled) = pool
            .sizes
            .get_mut(&(w, alloc_h))
            .and_then(|list| list.iter_mut().find(|p| p.free()))
            && pooled.keep()
        {
            pooled.used = clock;
            pooled.free_since = None;
            self.dirty.store(true, Ordering::SeqCst);
            return Some(pooled.surface.clone());
        }
        if min_h < max_h {
            let mut best: Option<(usize, usize)> = None;
            for (&(sw, sh), list) in &pool.sizes {
                if sw != w || sh < min_h || sh > max_h || sh == alloc_h {
                    continue;
                }
                if best.is_some_and(|(bh, _)| sh >= bh) {
                    continue;
                }
                if let Some(idx) = list.iter().position(Pooled::free) {
                    best = Some((sh, idx));
                }
            }
            if let Some((sh, idx)) = best
                && let Some(pooled) = pool.sizes.get_mut(&(w, sh)).and_then(|l| l.get_mut(idx))
                && pooled.keep()
            {
                pooled.used = clock;
                pooled.free_since = None;
                self.dirty.store(true, Ordering::SeqCst);
                return Some(pooled.surface.clone());
            }
        }
        drop(pool);
        let surface = surface(w, alloc_h)?;
        let Ok(mut pool) = self.state.lock() else {
            return Some(surface);
        };
        #[cfg(test)]
        {
            pool.allocations += 1;
        }
        let list = pool.sizes.entry((w, alloc_h)).or_default();
        if list.len() >= POOL_PER_SIZE {
            return Some(surface);
        }
        list.push(Pooled {
            surface: surface.clone(),
            used: clock,
            volatile: false,
            free_since: None,
        });
        self.dirty.store(true, Ordering::SeqCst);
        pool.bytes += surface.bytes_per_row() * surface.height();
        let freed = if pool.bytes > POOL_BYTES {
            pool.trim()
        } else {
            Vec::new()
        };
        drop(pool);
        // Let go with the pool unlocked: freeing a surface is a call into
        // the kernel too.
        drop(freed);
        Some(surface)
    }
}

impl PoolState {
    /// Takes out the least recently used free surfaces until the pool is
    /// within [`POOL_BYTES`] (or none is free), for the caller to let go
    /// once the pool is unlocked.
    #[must_use]
    fn trim(&mut self) -> Vec<Pooled> {
        let mut out = Vec::new();
        let mut free: Vec<(u64, (usize, usize))> = self
            .sizes
            .iter()
            .flat_map(|(size, list)| {
                list.iter()
                    .filter(|p| p.free())
                    .map(move |p| (p.used, *size))
            })
            .collect();
        free.sort_unstable();
        for (used, size) in free {
            if self.bytes <= POOL_BYTES * 3 / 4 {
                break;
            }
            let Some(list) = self.sizes.get_mut(&size) else {
                continue;
            };
            if let Some(i) = list.iter().position(|p| p.used == used && p.free()) {
                let pooled = list.swap_remove(i);
                self.bytes -= pooled.bytes();
                out.push(pooled);
            }
            if list.is_empty() {
                self.sizes.remove(&size);
            }
        }
        out
    }
}

/// Sets `surface`'s purgeability; whether it took.
fn purgeable(surface: &IOSurfaceRef, state: IOSurfacePurgeabilityState) -> bool {
    let mut old = 0;
    // SAFETY: `old` is a place for the state it had.
    unsafe { surface.set_purgeable(state.0, &mut old) == libc::KERN_SUCCESS }
}

/// Nanoseconds since the pool first looked at the time.
fn now() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_nanos() as u64
}

/// Runs [`POOL`]'s due collection after `delay`, on a queue of the
/// system's: neither the main thread nor the engine's waits for it.
fn collect_after(delay: Duration) {
    let when = DispatchTime::NOW.time(delay.as_nanos().try_into().unwrap_or(i64::MAX));
    let queue = DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
        DispatchQoS::Utility,
    ));
    if let Err(err) = queue.after(when, || POOL.due(now(), collect_after)) {
        log::warn!("text: cannot schedule the surface pool's collection: {err:?}");
        // The next batch tries again.
        POOL.armed.store(false, Ordering::SeqCst);
    }
}

/// Marks idle pooled text-raster surfaces volatile immediately (for
/// backgrounding and OS memory pressure) so the kernel can reclaim their
/// backing pages without waiting for [`QUIET`], leaving in-use surfaces
/// untouched.
pub(crate) fn trim_idle() {
    POOL.collect(now(), true);
}

/// Paints `drawn` for its content `layer` and shows it there, as the engine
/// thread would: a text whose shadow is blurred ([`super::blur`]), which Core
/// Graphics would blur again for each run. Its view is `view` large without
/// the shadow and `clips` or not. `None` when Core Animation is to draw it;
/// else whether the picture misses some of the text ([`super::cut`]).
pub(super) fn repaint(
    layer: &CALayer,
    drawn: &super::DrawnText,
    view: CGSize,
    clips: bool,
    look: Look,
) -> Option<bool> {
    let scale = layer.contentsScale();
    let job = Job {
        // Of no batch: nothing is told by it.
        id: NodeId::default(),
        created: false,
        text: drawn.text.clone(),
        layout: drawn.layout.clone(),
        content: drawn.content,
        size: view,
        clips,
    };
    // Not one on its way to another size: `show` would refuse the picture.
    if layer.bounds().size != job.layer().size || job.blurred(scale).is_none() {
        return None;
    }
    let bounds = layer.bounds();
    // SAFETY: reading the layer's contents.
    let shown = unsafe { layer.contents() };
    // A highlight changes where hidden characters show, which the lines that
    // are drawn otherwise do not tell.
    let was = drawn.painted.take().filter(|was| {
        look.selected.is_none()
            && was.look == look
            && was.layer == bounds
            && was.scale == scale
            && was.view == view
    });
    let old = was
        .as_deref()
        .zip(shown.as_deref())
        .and_then(|(was, shown)| {
            let at: *const objc2::runtime::AnyObject = shown;
            // SAFETY: the surface `was` was painted into (its address), which the
            // layer holds: an IOSurfaceRef is an Objective-C object.
            (at as usize == was.surface).then(|| (unsafe { &*at.cast::<IOSurfaceRef>() }, was))
        });
    let mut grid = None;
    let raster = job.paint_over(scale, look, old, &mut grid)?;
    // No batch may come that would have the pool look at what this replaces.
    POOL.batch(now(), collect_after);
    if !show(layer, &raster) {
        return None;
    }
    let lines = drawn.layout.downcast::<CoreTextLayout>()?.lines.len();
    drawn
        .painted
        .set(grid.filter(|_| lines >= PART_LINES).map(|grid| {
            Box::new(Painted {
                surface: surface_key(&raster.surface),
                text: drawn.text.clone(),
                look,
                layer: bounds,
                scale,
                view,
                grid,
            })
        }));
    Some(raster.cuts())
}

/// Shows `raster` in `layer`, the content layer of a text drawn with
/// nothing the raster leaves out; whether it could (the layer's size and
/// density are those it was painted for).
pub(super) fn show(layer: &CALayer, raster: &Raster) -> bool {
    let bounds = layer.bounds();
    if bounds.size != raster.size
        || origin_of(bounds) != raster.origin
        || layer.contentsScale() != raster.scale
    {
        return false;
    }
    let ptr = &*raster.surface as *const IOSurfaceRef as *mut objc2::runtime::AnyObject;
    // SAFETY: an IOSurfaceRef is an Objective-C object (`IOSurface`,
    // toll-free bridged); retained for the layer.
    let Some(object) = (unsafe { Retained::retain(ptr) }) else {
        return false;
    };
    // Its place in an atlas, as a fraction of the atlas (y down: the
    // atlas's first row is the picture's top), or all of its own surface.
    let rect = match raster.place {
        Some((x, y, w, h)) => {
            let (sw, sh) = (
                raster.surface.width() as CGFloat,
                raster.surface.height() as CGFloat,
            );
            CGRect::new(
                CGPoint::new(x as CGFloat / sw, y as CGFloat / sh),
                CGSize::new(w as CGFloat / sw, h as CGFloat / sh),
            )
        }
        None => UNIT,
    };
    if layer.contentsRect() != rect {
        layer.setContentsRect(rect);
    }
    // SAFETY: an IOSurface is a valid `contents` object.
    unsafe { layer.setContents(Some(&object)) };
    true
}

/// All of a layer's contents.
pub(crate) const UNIT: CGRect = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1.0, 1.0));

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

    use nsh_core::{
        AttributedText, Bounds, Color, MountBatch, MountItem, Point, Points, ROOT_ID,
        ResolvedTextStyle, Size, TextEngine, ViewKind, ViewStyle, platform::Environment,
    };
    use objc2::{ClassType, define_class, msg_send, rc::Retained};
    use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGBitmapContextGetBitmapInfo, CGBitmapContextGetBitsPerPixel,
        CGBitmapContextGetBytesPerRow, CGBitmapContextGetData, CGBitmapContextGetHeight,
        CGBitmapContextGetWidth, CGColorSpace, CGContext, CGImageAlphaInfo, CGImageByteOrderInfo,
        kCGColorSpaceSRGB,
    };
    use objc2_io_surface::{IOSurfaceLockOptions, IOSurfacePurgeabilityState, IOSurfaceRef};
    use objc2_quartz_core::CALayer;

    use super::{
        super::CoreTextEngine, ATLAS_GAP, ATLAS_STEP, COMPACT_QUIET, HAND_OVER, Look, MOVE_AGE,
        POOL, Painting, Place, Pool, QUIET, RETRIES, Raster, Rasters, SURFACE_STEP_X, State,
        compact, prerender, prerender_into, stepped, surface_key,
    };
    use crate::test_appkit::lock as detached_views_lock;

    /// What the probe layer paints.
    type Paint = Box<dyn Fn(&CGContext, objc2_core_foundation::CGAffineTransform)>;

    thread_local! {
        /// What the probe layer paints, and the pixels Core Animation's
        /// backing store held after it did (RGBA, top row first).
        static PROBE: RefCell<(Option<Paint>, Option<Pixels>)> =
            RefCell::new((None, None));
    }

    /// Premultiplied RGBA bytes, `w` × `h`, top row first.
    struct Pixels {
        w: usize,
        h: usize,
        rgba: Vec<u8>,
    }

    /// The bitmap of `cx` as RGBA bytes, top row first.
    fn read_bitmap(cx: &CGContext) -> Pixels {
        let c = Some(cx);
        let data = CGBitmapContextGetData(c).cast::<u8>();
        assert!(
            !data.is_null(),
            "Core Animation's context is a bitmap context"
        );
        assert_eq!(CGBitmapContextGetBitsPerPixel(c), 32, "8 bits a channel");
        let (w, h, stride) = (
            CGBitmapContextGetWidth(c),
            CGBitmapContextGetHeight(c),
            CGBitmapContextGetBytesPerRow(c),
        );
        let info = CGBitmapContextGetBitmapInfo(c).0;
        let alpha = info & 0x1f;
        let little = info & 0x7000 == CGImageByteOrderInfo::Order32Little.0;
        let alpha_first = alpha == CGImageAlphaInfo::PremultipliedFirst.0
            || alpha == CGImageAlphaInfo::First.0
            || alpha == CGImageAlphaInfo::NoneSkipFirst.0;
        // Where R, G, B and A are in a pixel's four bytes.
        let order: [usize; 4] = match (little, alpha_first) {
            (true, true) => [2, 1, 0, 3],
            (true, false) => [3, 2, 1, 0],
            (false, true) => [1, 2, 3, 0],
            (false, false) => [0, 1, 2, 3],
        };
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            // SAFETY: the context's own `h` rows of `stride` bytes.
            let row = unsafe { std::slice::from_raw_parts(data.add(y * stride), w * 4) };
            for px in row.as_chunks::<4>().0 {
                rgba.extend(order.iter().map(|&i| px[i]));
            }
        }
        Pixels { w, h, rgba }
    }

    define_class!(
        /// A layer that paints what [`PROBE`] holds in the context Core
        /// Animation gives it, and keeps what its backing store then holds.
        #[unsafe(super(CALayer))]
        #[name = "NshTextRasterProbe"]
        struct Probe;

        impl Probe {
            #[unsafe(method(drawInContext:))]
            fn draw_in_context(&self, cx: &CGContext) {
                let c = Some(cx);
                CGContext::save_g_state(c);
                // As the content layer's delegate: top down.
                let mut base = super::pixel_space(1.0);
                if self.contentsAreFlipped() {
                    base.d = 1.0;
                } else {
                    CGContext::translate_ctm(c, 0.0, self.bounds().size.height);
                    CGContext::scale_ctm(c, 1.0, -1.0);
                }
                PROBE.with(|p| {
                    if let Some(paint) = &p.borrow().0 {
                        paint(cx, base);
                    }
                });
                CGContext::restore_g_state(c);
                CGContext::flush(c);
                let pixels = read_bitmap(cx);
                PROBE.with(|p| p.borrow_mut().1 = Some(pixels));
            }
        }
    );

    /// What Core Animation draws in a content layer of `size` points at
    /// `scale` for `paint`: the reference a raster must match.
    fn drawn_by_core_animation(size: CGSize, scale: CGFloat, paint: Paint) -> Pixels {
        drawn_in_content_layer(size, scale, false, paint)
    }

    /// [`drawn_by_core_animation`], in a layer whose contents are `flipped`
    /// as a view's are.
    fn drawn_in_content_layer(size: CGSize, scale: CGFloat, flipped: bool, paint: Paint) -> Pixels {
        PROBE.with(|p| *p.borrow_mut() = (Some(paint), None));
        // SAFETY: `+new` of a CALayer subclass.
        let layer: Retained<Probe> = unsafe { msg_send![Probe::class(), new] };
        layer.setBounds(CGRect::new(CGPoint::new(0.0, 0.0), size));
        layer.setContentsScale(scale);
        layer.setGeometryFlipped(flipped);
        assert_eq!(layer.contentsAreFlipped(), flipped);
        layer.setDrawsAsynchronously(false);
        layer.setNeedsDisplay();
        layer.displayIfNeeded();
        PROBE
            .with(|p| p.borrow_mut().1.take())
            .expect("Core Animation drew the layer")
    }

    fn text_item(engine: &CoreTextEngine, id: u32) -> (MountItem, Size<Points>) {
        let mut text = AttributedText::default();
        let style = ResolvedTextStyle {
            font_size: Points(15.0),
            line_height: Points(20.0),
            ..ResolvedTextStyle::default()
        };
        text.push("Painted off the main thread\n", style);
        // Gray and a color, as a dark theme's text and links.
        text.push(
            "Two lines, ",
            ResolvedTextStyle {
                color: Color(0xd4d4_d4ff),
                ..style
            },
        );
        text.push(
            "a link",
            ResolvedTextStyle {
                color: Color(0x3b82_f6ff),
                font_weight: 600,
                ..style
            },
        );
        let text = Arc::new(text);
        let prepared = engine.prepare(&text);
        let size = engine.measure(&prepared, Some(Points(240.0)));
        let layout = engine.layout(&prepared, size);
        let item = MountItem::Text {
            id,
            text,
            layout,
            content: Bounds::new(Point::new(Points(4.0), Points(3.0)), size),
        };
        (item, size)
    }

    /// The engine thread paints a batch's texts whose views get a frame in
    /// it, only for the item that put them there, and pixel for pixel as
    /// Core Animation draws them in the content layer's own backing store
    /// (font smoothing included; colors within a step of rounding, as the
    /// backing store's color space may not be sRGB).
    #[test]
    fn a_batch_paints_its_framed_texts_as_core_animation_draws_them() {
        let engine = CoreTextEngine::default();
        let (framed, size) = text_item(&engine, 2);
        let (unframed, _) = text_item(&engine, 4);
        let view = Size::new(size.width + Points(8.0), size.height + Points(6.0));
        let batch = MountBatch {
            items: vec![
                MountItem::Frame {
                    id: 2,
                    frame: Bounds::new(Point::default(), view),
                },
                framed.clone(),
                unframed,
            ],
        };
        let scale: CGFloat = 2.0;
        let mut rasters = prerender(&batch, scale, &mut State::default());
        let MountItem::Text {
            text,
            layout,
            content,
            ..
        } = &framed
        else {
            unreachable!()
        };
        // Another item of the same view does not take it.
        let other = Arc::new(AttributedText::default());
        assert!(rasters.take(2, &other, layout).is_none());
        assert!(rasters.take(4, text, layout).is_none());
        let raster = rasters.take(2, text, layout).expect("a raster");
        let points = CGSize::new(view.width.0 as CGFloat, view.height.0 as CGFloat);
        // Alone in its batch, on a stepped surface of its own, at its top
        // left, tightly bounded around the painted ink.
        let (x, y, w, h) = raster.place.expect("a tight raster place");
        assert_eq!((x, y), (0, 0));
        assert!(
            w <= (points.width * scale).ceil() as usize
                && h <= (points.height * scale).ceil() as usize
        );
        assert_eq!(
            (raster.surface.width(), raster.surface.height()),
            (stepped(w, SURFACE_STEP_X), stepped(h, ATLAS_STEP))
        );

        let (text, layout, content) = (text.clone(), layout.clone(), *content);
        let expected = drawn_by_core_animation(
            points,
            scale,
            Box::new(move |cx, base| {
                let laid = layout.downcast::<super::super::CoreTextLayout>().unwrap();
                super::super::paint(cx, &text, laid, content, None, None, base);
            }),
        );
        assert_matches(&raster.surface, (0, 0, w, h), &expected);
        assert_clear_gaps(&raster.surface, &[(0, 0, w, h)]);
    }

    /// A text's shadow in a picture painted off the main thread falls as it
    /// does where Core Animation draws the text, in a content layer with
    /// flipped contents (a view's) or not: right and down by its offset, in
    /// points at any scale, with the same blur.
    #[test]
    fn a_shadow_falls_as_core_animation_draws_it() {
        let engine = CoreTextEngine::default();
        let blurs = [0.0, 0.5, 1.0, 3.0, 8.0].into_iter();
        let cases = blurs.flat_map(|r| [(r, 1.0, false), (r, 2.0, false), (r, 2.0, true)]);
        for (radius, scale, boxed) in cases {
            let mut text = AttributedText {
                shadow: Some(nsh_core::TextShadow {
                    color: Color(0xff00_00ff),
                    offset_x: Points(3.0),
                    offset_y: Points(5.0),
                    radius: Points(radius),
                }),
                ..AttributedText::default()
            };
            text.push(
                "Shadow    ",
                ResolvedTextStyle {
                    font_size: Points(15.0),
                    line_height: Points(20.0),
                    // Under the glyphs and under their shadow.
                    background: boxed.then_some(nsh_core::TextBackground {
                        color: Color(0x00ff_0080),
                        radius: Points(3.0),
                        node: 9,
                        top: Points(0.0),
                        bottom: Points(0.0),
                    }),
                    ..ResolvedTextStyle::default()
                },
            );
            let text = Arc::new(text);
            let prepared = engine.prepare(&text);
            let size = engine.measure(&prepared, None);
            let layout = engine.layout(&prepared, size);
            let content = Bounds::new(Point::new(Points(20.0), Points(20.0)), size);
            let view = Size::new(
                Points(size.width.0.ceil() + 40.0),
                Points(size.height.0.ceil() + 40.0),
            );
            let batch = MountBatch {
                items: vec![
                    MountItem::Frame {
                        id: 2,
                        frame: Bounds::new(Point::default(), view),
                    },
                    MountItem::Text {
                        id: 2,
                        text: text.clone(),
                        layout: layout.clone(),
                        content,
                    },
                ],
            };
            let mut rasters = prerender(&batch, scale, &mut State::default());
            let raster = rasters.take(2, &text, &layout).expect("a raster");
            let place = raster.place.expect("a tight raster place");
            // What its view shows it with when it draws it again.
            let (color, selected) = (Some(Color(0x00a0_00ff)), Some((1, 10)));
            let (jobs, _) = super::jobs(&batch, scale, &mut State::default());
            let again = jobs[0].paint_over(scale, Look { color, selected }, None, &mut None);
            let again = again.expect("a raster");
            for flipped in [true, false] {
                let expected = |Look { color, selected }: Look| {
                    let (text, layout) = (text.clone(), layout.clone());
                    drawn_in_content_layer(
                        CGSize::new(view.width.0 as CGFloat, view.height.0 as CGFloat),
                        scale,
                        flipped,
                        Box::new(move |cx, base| {
                            let laid = layout.downcast::<super::super::CoreTextLayout>().unwrap();
                            super::super::paint(cx, &text, laid, content, selected, color, base);
                        }),
                    )
                };
                // A blur of the glyphs' own pixels ([`super::super::blur`]).
                let slack = if radius == 0.0 { 0 } else { 8 };
                assert_near(&raster.surface, place, &expected(Look::default()), slack);
                let expected = expected(Look { color, selected });
                assert_near(&again.surface, again.place.unwrap(), &expected, slack);
            }
        }
    }

    /// A long text with a blurred shadow of which a few words change their
    /// color draws the lines around them alone, as drawing all of it would.
    #[test]
    fn a_part_drawn_again_is_as_all_of_it() {
        let engine = CoreTextEngine::default();
        let text = |radius: f32, offset_y: f32, boxed: bool, color: u32, at: usize| {
            let mut text = AttributedText {
                shadow: Some(nsh_core::TextShadow {
                    color: Color(0x0000_ffff),
                    offset_x: Points(1.0),
                    offset_y: Points(offset_y),
                    radius: Points(radius),
                }),
                ..AttributedText::default()
            };
            for line in 0..60 {
                let here = line == at;
                let style = ResolvedTextStyle {
                    font_size: Points(15.0),
                    line_height: Points(20.0),
                    color: Color(if here { color } else { 0x0000_00ff }),
                    background: (boxed && line % 2 == 0).then_some(nsh_core::TextBackground {
                        color: Color(0x00ff_0080),
                        radius: Points(3.0),
                        node: 9,
                        top: Points(0.0),
                        bottom: Points(0.0),
                    }),
                    ..ResolvedTextStyle::default()
                };
                text.push(&format!("Line {line} of many\n"), style);
            }
            Arc::new(text)
        };
        let bytes = |raster: &Raster| {
            let (x, y, w, h) = raster.place.expect("a place");
            let (surface, mut out) = (&raster.surface, Vec::new());
            // SAFETY: locked for reading while its rows are copied.
            unsafe {
                surface.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
                let base = surface.base_address().as_ptr().cast::<u8>();
                for row in y..y + h {
                    let row = base.add(row * surface.bytes_per_row() + x * 4);
                    out.push(std::slice::from_raw_parts(row, w * 4).to_vec());
                }
                surface.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
            }
            out
        };
        let shadows = [
            (0.5, 1.0),
            (3.0, 4.0),
            (8.0, 4.0),
            (9.0, -12.0),
            (24.0, 0.0),
        ];
        for (i, (radius, offset_y)) in shadows.into_iter().enumerate() {
            for (scale, boxed, at) in [(1.0, false, 0), (2.0, true, 30), (2.0, false, 59)] {
                let was = text(radius, offset_y, boxed, 0xff00_00ff, at);
                let new = text(radius, offset_y, boxed, 0x00a0_00ff, at);
                let prepared = engine.prepare(&was);
                let size = engine.measure(&prepared, None);
                let layout = engine.layout(&prepared, size);
                let job = |text: &Arc<AttributedText>| {
                    let frame = Bounds::new(Point::default(), size);
                    let (id, text, layout) = (2, text.clone(), layout.clone());
                    let content = frame;
                    let items = vec![
                        MountItem::Frame { id, frame },
                        MountItem::Text {
                            id,
                            text,
                            layout,
                            content,
                        },
                    ];
                    let batch = MountBatch { items };
                    super::jobs(&batch, scale, &mut State::default())
                        .0
                        .remove(0)
                };
                let mut grid = None;
                let first = job(&was).paint_over(scale, Look::default(), None, &mut grid);
                let (first, job) = (first.expect("a raster"), job(&new));
                let painted = super::Painted {
                    surface: 0,
                    text: was,
                    look: Look::default(),
                    layer: job.layer(),
                    scale,
                    view: job.size,
                    grid: grid.expect("a shadow"),
                };
                let laid = layout.downcast::<super::super::CoreTextLayout>().unwrap();
                let h = first.place.unwrap().3;
                let part = job.part(laid, scale, h, &painted).expect("a part");
                assert!(part.end - part.top <= h / 2);
                let old = Some((&*first.surface, &painted));
                let drawn = job.paint_over(scale, Look::default(), old, &mut grid);
                let all = job.paint(scale).expect("a raster");
                let (drawn, all) = (bytes(&drawn.expect("a raster")), bytes(&all));
                let other = drawn.iter().zip(&all).position(|(a, b)| a != b);
                assert_eq!(other, None, "{i}: {radius} at {scale}, line {at}");
                assert!(all != bytes(&first), "nothing changed");
            }
        }
    }

    /// [`super::super::paint`] with one shadow for the whole text, by Core
    /// Graphics: it casts one for each line otherwise, twice as strong where
    /// the ink of two lines overlaps.
    fn paint_as_one(
        cx: &CGContext,
        text: &AttributedText,
        laid: &super::super::CoreTextLayout,
        content: Bounds<Points>,
        base: objc2_core_foundation::CGAffineTransform,
    ) {
        let c = Some(cx);
        let all = CGSize::new(CGFloat::INFINITY, CGFloat::INFINITY);
        if text.has_backgrounds() {
            super::super::draw_backgrounds(cx, text, laid, content, false);
        }
        let shadow = text.shadow.unwrap();
        CGContext::set_shadow_with_color(
            c,
            CGSize::new(
                base.a * shadow.offset_x.0 as CGFloat,
                base.d * shadow.offset_y.0 as CGFloat,
            ),
            base.a * shadow.radius.0 as CGFloat,
            Some(&super::super::cg_color(shadow.color)),
        );
        // SAFETY: no auxiliary info.
        unsafe { CGContext::begin_transparency_layer(c, None) };
        super::super::paint_in(cx, text, laid, content, None, None, None, all);
        CGContext::end_transparency_layer(c);
    }

    /// Accents above a line shorter than its font (cut or past a gap), a
    /// leaning letter and a leaning tone mark past a gap pass the view of a
    /// clipped text: their shadow falls into it as when Core Animation draws
    /// it. Boxes of lines that overlap stack as it stacks them.
    #[test]
    fn a_blurred_shadow_has_what_passes_the_picture() {
        let engine = CoreTextEngine::default();
        let shadows = [
            ((0.0, 8.0), 4.0),
            ((6.0, 6.0), 1.0),
            ((-4.0, -5.0), 3.0),
            ((-9.0, 0.0), 2.0),
            ((0.0, -8.0), 2.0),
        ];
        let cases = shadows.into_iter().flat_map(|(offset, radius)| {
            let latin = ["\u{c9}\u{c2}gj\n", "\u{c5}\u{d1}qy"];
            let thai = [
                "\u{e01}\u{e35}\u{e49}\n",
                "\u{e2a}\u{e33}\u{e01}\u{e35}\u{e49}",
            ];
            [
                (22.0, latin),
                (28.0, latin),
                (32.0, ["HAM\n", "HAM"]),
                (0.0, thai),
            ]
            .map(|(h, w)| (offset, radius, h, w))
        });
        for (offset, radius, line_height, lines) in cases {
            let mut text = AttributedText {
                shadow: Some(nsh_core::TextShadow {
                    color: Color(0xff00_00ff),
                    offset_x: Points(offset.0),
                    offset_y: Points(offset.1),
                    radius: Points(radius),
                }),
                ..AttributedText::default()
            };
            for (i, words) in lines.into_iter().enumerate() {
                text.push(
                    words,
                    ResolvedTextStyle {
                        font_size: Points(40.0),
                        line_height: Points(line_height),
                        italic: true,
                        decoration: nsh_core::TextDecoration {
                            underline: words.contains('H'),
                            ..Default::default()
                        },
                        background: Some(nsh_core::TextBackground {
                            color: [Color(0x00ff_00ff), Color(0x0000_ffff)][i],
                            radius: Points(0.0),
                            node: 9 + i as u32,
                            top: Points(0.0),
                            bottom: Points(0.0),
                        }),
                        ..ResolvedTextStyle::default()
                    },
                );
            }
            for boxed in [false, true] {
                if !boxed {
                    text.spans
                        .iter_mut()
                        .for_each(|s| s.style.background = None);
                }
                let text = Arc::new(text.clone());
                let prepared = engine.prepare(&text);
                let size = engine.measure(&prepared, None);
                let layout = engine.layout(&prepared, size);
                let content = Bounds::new(Point::default(), size);
                let plain = CGSize::new(
                    size.width.0.ceil() as CGFloat,
                    size.height.0.ceil() as CGFloat,
                );
                let job = super::Job {
                    id: 2,
                    created: true,
                    text: text.clone(),
                    layout: layout.clone(),
                    content,
                    size: plain,
                    clips: true,
                };
                let raster = job.paint(2.0).expect("a raster");
                let (_, _, w, h) =
                    raster
                        .place
                        .unwrap_or((0, 0, raster.surface.width(), raster.surface.height()));
                let (text, shown) = (text.clone(), layout.clone());
                let expected = drawn_in_content_layer(
                    plain,
                    2.0,
                    true,
                    Box::new(move |cx, base| {
                        let laid = shown.downcast::<super::super::CoreTextLayout>().unwrap();
                        paint_as_one(cx, &text, laid, content, base);
                    }),
                );
                assert_near(&raster.surface, (0, 0, w, h), &expected, 8);
            }
        }
    }

    /// A text alone in its batch whose view gets a few pixels wider every
    /// frame (a paragraph while its window is resized) paints into the
    /// same pooled surface once nothing shows the last one, rather than a
    /// new surface per size; what the surface showed before is cleared
    /// around the new picture.
    #[test]
    fn a_resized_text_paints_into_its_pooled_surface_again() {
        let engine = CoreTextEngine::default();
        // Right-aligned text reaches the view's right edge so resizing changes
        // the painted pixel dimensions within the same stepped surface.
        let mut text = AttributedText {
            align: nsh_core::TextAlign::Right,
            ..Default::default()
        };
        text.push(
            "Right-aligned paragraph",
            ResolvedTextStyle {
                font_size: Points(15.0),
                line_height: Points(20.0),
                ..ResolvedTextStyle::default()
            },
        );
        let text = Arc::new(text);
        let prepared = engine.prepare(&text);
        let size = engine.measure(&prepared, Some(Points(600.0)));
        let layout = engine.layout(&prepared, size);
        let item = MountItem::Text {
            id: 3_000,
            text: text.clone(),
            layout: layout.clone(),
            content: Bounds::new(Point::default(), size),
        };
        let scale: CGFloat = 1.0;
        let batch = |extra: f32| MountBatch {
            items: vec![
                MountItem::Frame {
                    id: 3_000,
                    // A size no other test's text has, so the shared
                    // pool's surfaces of its step (640 × 448) are this
                    // test's.
                    frame: Bounds::new(
                        Point::default(),
                        Size::new(Points(600.0 + extra), Points(431.0)),
                    ),
                },
                item.clone(),
            ],
        };
        let raster = prerender(&batch(0.0), scale, &mut State::default())
            .take(3_000, &text, &layout)
            .expect("a raster");
        let first: *const IOSurfaceRef = &*raster.surface;
        let place = raster.place.expect("smaller than its stepped surface");
        drop(raster);
        with_kept(&POOL, first, |surface| fill_surface(surface, 0xff));

        let raster = prerender(&batch(3.0), scale, &mut State::default())
            .take(3_000, &text, &layout)
            .expect("a raster");
        assert!(
            std::ptr::eq(&*raster.surface, first),
            "the pooled surface is painted again"
        );
        assert_eq!(place, (0, 0, 600, 431));
        let resized = raster.place.expect("smaller than its stepped surface");
        assert_eq!(resized, (0, 0, 603, 431));
        assert_clear_gaps(&raster.surface, &[resized]);
    }

    /// A batch's small texts share one atlas, each in a place of its own
    /// that no other overlaps, painted as Core Animation draws it there.
    #[test]
    fn a_batch_packs_its_texts_into_one_atlas() {
        packs_into_one_atlas(20..26);
    }

    #[test]
    fn a_batch_shared_by_threads_paints_each_text_as_core_animation_draws_it() {
        // Past 8 texts a share each: painted on several threads, each
        // through its own context over the one atlas.
        packs_into_one_atlas_shared(20..20 + 6 * 8, Some(8));
    }

    fn packs_into_one_atlas(ids: std::ops::Range<u32>) {
        packs_into_one_atlas_shared(ids, None);
    }

    fn packs_into_one_atlas_shared(ids: std::ops::Range<u32>, per_thread: Option<usize>) {
        let engine = CoreTextEngine::default();
        let scale: CGFloat = 2.0;
        let mut items = Vec::new();
        let mut views = Vec::new();
        for id in ids {
            let (item, size) = text_item(&engine, id);
            let view = Size::new(
                size.width + Points(8.0 + id as f32),
                size.height + Points(6.0),
            );
            items.push(MountItem::Frame {
                id,
                frame: Bounds::new(Point::default(), view),
            });
            items.push(item.clone());
            views.push((item, view));
        }
        let mut state = State {
            per_thread,
            ..State::default()
        };
        let mut rasters = prerender(&MountBatch { items }, scale, &mut state);
        let mut taken = Vec::new();
        for (item, view) in &views {
            let MountItem::Text {
                id,
                text,
                layout,
                content,
            } = item
            else {
                unreachable!()
            };
            let raster = rasters.take(*id, text, layout).expect("a raster");
            let (x, y, w, h) = raster.place.expect("in an atlas");
            let points = CGSize::new(view.width.0 as CGFloat, view.height.0 as CGFloat);
            assert!(
                w <= (points.width * scale).ceil() as usize
                    && h <= (points.height * scale).ceil() as usize
            );
            assert!(x + w <= raster.surface.width() && y + h <= raster.surface.height());
            let (text, layout, content) = (text.clone(), layout.clone(), *content);
            let expected = drawn_by_core_animation(
                points,
                scale,
                Box::new(move |cx, base| {
                    let laid = layout.downcast::<super::super::CoreTextLayout>().unwrap();
                    super::super::paint(cx, &text, laid, content, None, None, base);
                }),
            );
            assert_matches(&raster.surface, (x, y, w, h), &expected);
            taken.push(raster);
        }
        for a in &taken {
            assert!(std::ptr::eq(&*a.surface, &*taken[0].surface), "one atlas");
        }
        for (i, a) in taken.iter().enumerate() {
            let (ax, ay, aw, ah) = a.place.unwrap();
            for b in &taken[i + 1..] {
                let (bx, by, bw, bh) = b.place.unwrap();
                let apart = ax + aw <= bx || bx + bw <= ax || ay + ah <= by || by + bh <= ay;
                assert!(apart, "places overlap");
            }
        }
    }

    /// The texts that stay in an atlas whose others went are painted again
    /// together, once the atlas has been left alone for `MOVE_AGE` batches,
    /// including one the batches keep sending unchanged; the old atlas is
    /// then theirs to let go of.
    #[test]
    fn texts_that_stay_in_a_sparse_atlas_move_to_a_new_one() {
        let engine = CoreTextEngine::default();
        let scale: CGFloat = 2.0;
        let mut items = Vec::new();
        let mut texts = Vec::new();
        for id in 100..160 {
            let (item, size) = text_item(&engine, id);
            items.push(MountItem::Frame {
                id,
                frame: Bounds::new(Point::default(), size),
            });
            items.push(item.clone());
            texts.push(item);
        }
        let mut state = State::default();
        let mut first = prerender(&MountBatch { items }, scale, &mut state);
        let take = |rasters: &mut Rasters, item: &MountItem| {
            let MountItem::Text {
                id, text, layout, ..
            } = item
            else {
                unreachable!()
            };
            rasters.take(*id, text, layout)
        };
        // Two stay, shown by their layers; the rest are deleted.
        let kept: Vec<Raster> = texts[..2]
            .iter()
            .map(|item| take(&mut first, item).expect("a raster"))
            .collect();
        drop(first);
        let old = surface_key(&kept[0].surface);
        assert_eq!(old, surface_key(&kept[1].surface), "one atlas");
        let deletes = (102..160).map(|id| MountItem::Delete { id }).collect();
        let mut moved = prerender(&MountBatch { items: deletes }, scale, &mut state).take_moved();
        // A label ticks elsewhere; the first text is sent again as it was.
        for _ in 1..MOVE_AGE {
            assert!(moved.is_empty(), "too early");
            let items = vec![texts[0].clone()];
            moved = prerender(&MountBatch { items }, scale, &mut state).take_moved();
        }
        let mut ids: Vec<nsh_core::NodeId> = moved.iter().map(|(id, _, _)| *id).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec![100, 101]);
        for (id, raster, from) in &moved {
            assert_eq!(*from, old);
            assert_ne!(surface_key(&raster.surface), old, "a new surface");
            let item = &texts[(*id - 100) as usize];
            let MountItem::Text { text, layout, .. } = item else {
                unreachable!()
            };
            assert!(raster.shows(text, layout));
        }
        // Moved once: the new atlas holds only them.
        let items = vec![texts[0].clone()];
        assert!(
            prerender(&MountBatch { items }, scale, &mut state)
                .take_moved()
                .is_empty()
        );
        drop(kept);
    }

    /// Once no batch came for `COMPACT_QUIET`, the texts that stay in a
    /// sparse atlas move without waiting for `MOVE_AGE` batches, which
    /// never come once the load stops; a full atlas stays as it is.
    #[test]
    fn texts_that_stay_in_a_sparse_atlas_move_once_the_batches_keep_quiet() {
        let engine = CoreTextEngine::default();
        let scale: CGFloat = 2.0;
        let mut items = Vec::new();
        let mut texts = Vec::new();
        for id in 100..160 {
            let (item, size) = text_item(&engine, id);
            items.push(MountItem::Frame {
                id,
                frame: Bounds::new(Point::default(), size),
            });
            items.push(item.clone());
            texts.push(item);
        }
        let mut state = State::default();
        let mut first = prerender(&MountBatch { items }, scale, &mut state);
        assert_eq!(state.compaction_due_at(u64::MAX), None, "a full atlas");
        let kept: Vec<Raster> = texts[..2]
            .iter()
            .map(|item| {
                let MountItem::Text {
                    id, text, layout, ..
                } = item
                else {
                    unreachable!()
                };
                first.take(*id, text, layout).expect("a raster")
            })
            .collect();
        drop(first);
        let old = surface_key(&kept[0].surface);
        let deletes = (102..160).map(|id| MountItem::Delete { id }).collect();
        assert!(
            prerender(&MountBatch { items: deletes }, scale, &mut state)
                .take_moved()
                .is_empty()
        );
        let last = state.last_batch;
        assert_eq!(state.compaction_due_at(last), Some(COMPACT_QUIET));
        let quiet = last + COMPACT_QUIET.as_nanos() as u64;
        assert_eq!(state.compaction_due_at(quiet), Some(Duration::ZERO));
        let mut moved = compact(scale, &mut state).take_moved();
        moved.sort_unstable_by_key(|(id, _, _)| *id);
        let ids: Vec<nsh_core::NodeId> = moved.iter().map(|(id, _, _)| *id).collect();
        assert_eq!(ids, vec![100, 101]);
        for (id, raster, from) in &moved {
            assert_eq!(*from, old);
            assert_ne!(surface_key(&raster.surface), old, "a new surface");
            let MountItem::Text { text, layout, .. } = &texts[(*id - 100) as usize] else {
                unreachable!()
            };
            assert!(raster.shows(text, layout));
        }
        // Moved once: the new atlas holds only them.
        assert_eq!(state.compaction_due_at(u64::MAX), None);
        assert!(compact(scale, &mut state).is_empty());
        drop(kept);
    }

    /// The `place` of `surface` holds `expected` (which may be a wider/taller
    /// view frame): coverage matches pixel-for-pixel inside `(w, h)`, colors
    /// within a step of rounding, and every pixel outside `(w, h)` in
    /// `expected` is transparent (confirming tight bounds never clip ink).
    fn assert_matches(surface: &IOSurfaceRef, place: Place, expected: &Pixels) {
        assert_near(surface, place, expected, 0);
    }

    /// [`assert_matches`], with an alpha off by up to `slack`.
    fn assert_near(surface: &IOSurfaceRef, (x0, y0, w, h): Place, expected: &Pixels, slack: u8) {
        assert!(
            w <= expected.w && h <= expected.h,
            "tight raster ({w}x{h}) exceeds view backing store ({}x{})",
            expected.w,
            expected.h
        );
        let (mut worst, mut inked) = (0u8, false);
        // SAFETY: locked for reading while its rows are compared.
        unsafe {
            assert_eq!(
                surface.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut()),
                0
            );
            let base = surface.base_address().as_ptr().cast::<u8>();
            let stride = surface.bytes_per_row();
            for y in 0..h {
                let row = std::slice::from_raw_parts(base.add((y0 + y) * stride + x0 * 4), w * 4);
                for (x, px) in row.as_chunks::<4>().0.iter().enumerate() {
                    let ours = [px[2], px[1], px[0], px[3]];
                    let at = (y * expected.w + x) * 4;
                    let theirs = &expected.rgba[at..at + 4];
                    inked |= ours[3] != 0;
                    let (a, b) = (ours[3], theirs[3]);
                    assert!(a.abs_diff(b) <= slack, "alpha at ({x}, {y}): {a}, not {b}");
                    let diff = (0..3)
                        .map(|i| ours[i].abs_diff(theirs[i]))
                        .max()
                        .unwrap_or(0);
                    worst = worst.max(diff);
                }
            }
            surface.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
        }
        for y in 0..expected.h {
            let x_start = if y < h { w } else { 0 };
            for x in x_start..expected.w {
                let alpha = expected.rgba[(y * expected.w + x) * 4 + 3];
                assert_eq!(
                    alpha, 0,
                    "ink clipped at ({x}, {y}) outside tight raster ({w}x{h})"
                );
            }
        }
        assert!(inked, "the text is painted");
        assert!(worst <= slack.max(2), "colors differ by up to {worst}");
    }

    /// A batch whose first shelf is narrower than its second: at 1× the
    /// views are A(500×100), B(300×100), C(500×99) and D(520×99), so in a
    /// 1024px atlas the first shelf reaches x = 802 and the second shelf starts
    /// at y = 102 and reaches x = 1022. Six short texts fill a third shelf,
    /// enough for the batch to paint on several workers. Right-aligned so each
    /// view's full box is packed.
    fn narrow_wide_shelves_batch(engine: &CoreTextEngine) -> MountBatch {
        let specs = [
            (1_000, 500.0, 100.0),
            (1_001, 300.0, 100.0),
            (1_002, 500.0, 99.0),
            (1_003, 520.0, 99.0),
            (1_004, 100.0, 20.0),
            (1_005, 100.0, 20.0),
            (1_006, 100.0, 20.0),
            (1_007, 100.0, 20.0),
            (1_008, 100.0, 20.0),
            (1_009, 100.0, 20.0),
        ];
        let mut items = Vec::new();
        for (id, width, height) in specs {
            let mut text = AttributedText {
                align: nsh_core::TextAlign::Right,
                ..Default::default()
            };
            text.push(
                "Shelf text",
                ResolvedTextStyle {
                    font_size: Points(14.0),
                    line_height: Points(18.0),
                    ..ResolvedTextStyle::default()
                },
            );
            let text = Arc::new(text);
            let prepared = engine.prepare(&text);
            let size = engine.measure(&prepared, Some(Points(width)));
            let layout = engine.layout(&prepared, size);
            items.push(MountItem::Frame {
                id,
                frame: Bounds::new(Point::default(), Size::new(Points(width), Points(height))),
            });
            items.push(MountItem::Text {
                id,
                text,
                layout,
                content: Bounds::new(Point::default(), size),
            });
        }
        MountBatch { items }
    }

    /// Fills the visible pixels of `surface` with `byte`, as the stale
    /// glyphs a pooled atlas can hold from the batch that showed it before.
    fn fill_surface(surface: &IOSurfaceRef, byte: u8) {
        // SAFETY: locked for writing while its visible rows are filled.
        unsafe {
            assert_eq!(
                surface.lock(IOSurfaceLockOptions::empty(), std::ptr::null_mut()),
                0
            );
            let base = surface.base_address().as_ptr().cast::<u8>();
            let stride = surface.bytes_per_row();
            for y in 0..surface.height() {
                std::ptr::write_bytes(base.add(y * stride), byte, surface.width() * 4);
            }
            surface.unlock(IOSurfaceLockOptions::empty(), std::ptr::null_mut());
        }
    }

    /// Every pixel in the `ATLAS_GAP` border around every `place` is
    /// transparent, including the corners, clipped only by the surface.
    fn assert_clear_gaps(surface: &IOSurfaceRef, places: &[Place]) {
        // SAFETY: locked for reading while the pixels are checked.
        unsafe {
            assert_eq!(
                surface.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut()),
                0
            );
            let base = surface.base_address().as_ptr().cast::<u8>();
            let stride = surface.bytes_per_row();
            for &(x, y, w, h) in places {
                let left = x.saturating_sub(ATLAS_GAP);
                let top = y.saturating_sub(ATLAS_GAP);
                let right = (x + w + ATLAS_GAP).min(surface.width());
                let bottom = (y + h + ATLAS_GAP).min(surface.height());
                for py in top..bottom {
                    let row =
                        std::slice::from_raw_parts(base.add(py * stride), surface.width() * 4);
                    for px in left..right {
                        let inside = px >= x && px < x + w && py >= y && py < y + h;
                        if inside {
                            continue;
                        }
                        let pixel = &row[px * 4..px * 4 + 4];
                        assert_eq!(
                            pixel,
                            &[0, 0, 0, 0][..],
                            "stale pixel at ({px}, {py}), beside place ({x}, {y}, {w}, {h})"
                        );
                    }
                }
            }
            surface.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
        }
    }

    /// A reused pooled atlas clears every gap around its texts: the wide
    /// second shelf's top gap reaches beyond the narrow first shelf's.
    #[test]
    fn a_reused_atlas_clears_the_gaps_on_every_side() {
        let engine = CoreTextEngine::default();
        let batch = narrow_wide_shelves_batch(&engine);
        let scale: CGFloat = 1.0;

        let first = prerender(&batch, scale, &mut State::default());
        assert_eq!(first.0.len(), 10);
        let mut atlas = None;
        for raster in first.0.values() {
            assert_eq!(raster.surface.width(), 1024);
            assert_eq!(
                raster.surface.height(),
                224usize.div_ceil(ATLAS_STEP) * ATLAS_STEP
            );
            let ptr = &*raster.surface as *const IOSurfaceRef;
            if let Some(atlas) = atlas {
                assert_eq!(atlas, ptr, "one atlas");
            } else {
                atlas = Some(ptr);
            }
        }
        let atlas = atlas.expect("an atlas");
        drop(first);

        with_kept(&POOL, atlas, |surface| fill_surface(surface, 0xff));

        let second = prerender(&batch, scale, &mut State::default());
        assert_eq!(second.0.len(), 10);
        let mut places = Vec::new();
        let mut reused = None;
        for raster in second.0.values() {
            let ptr = &*raster.surface as *const IOSurfaceRef;
            assert_eq!(ptr, atlas, "the pooled atlas is reused");
            places.push(raster.place.expect("in an atlas"));
            reused = Some(raster);
        }
        assert_clear_gaps(&reused.expect("a raster").surface, &places);
    }

    /// A wide flex-stretched cell (`560 × 52 pt`) holding a short label packs
    /// tightly into an atlas instead of spilling into a standalone surface,
    /// while matching Core Animation's full-view draw pixel-for-pixel.
    #[test]
    fn wide_flex_text_packs_tightly_without_clipping_ink() {
        let engine = CoreTextEngine::default();
        let scale: CGFloat = 2.0;
        let mut items = Vec::new();
        let mut checks = Vec::new();
        for id in 4_000..4_004 {
            let mut text = AttributedText::default();
            text.push(
                "Olivia Schmidt",
                ResolvedTextStyle {
                    font_size: Points(14.0),
                    line_height: Points(18.0),
                    ..ResolvedTextStyle::default()
                },
            );
            let text = Arc::new(text);
            let prepared = engine.prepare(&text);
            let measured = engine.measure(&prepared, Some(Points(540.0)));
            let content = Bounds::new(
                Point::new(Points(12.0), Points(16.0)),
                Size::new(Points(536.0), measured.height),
            );
            let layout = engine.layout(&prepared, content.size);
            let view = Size::new(Points(560.0), Points(52.0));
            items.push(MountItem::Frame {
                id,
                frame: Bounds::new(Point::default(), view),
            });
            items.push(MountItem::Text {
                id,
                text: text.clone(),
                layout: layout.clone(),
                content,
            });
            checks.push((id, text, layout, content, view));
        }
        let mut rasters = prerender(&MountBatch { items }, scale, &mut State::default());
        let mut shared = None;
        for (id, text, layout, content, view) in checks {
            let raster = rasters.take(id, &text, &layout).expect("a raster");
            let (x, y, w, h) = raster.place.expect("packed into atlas");
            assert!(w < 300, "tight width {w}px instead of 1120px");
            assert!(h < 90, "tight height {h}px instead of 104px");
            assert_eq!(raster.surface.width(), 512, "small batch uses 512px atlas");
            let ptr = &*raster.surface as *const IOSurfaceRef;
            if let Some(prev) = shared {
                assert_eq!(prev, ptr, "all cells share one atlas");
            } else {
                shared = Some(ptr);
            }
            let expected = drawn_by_core_animation(
                CGSize::new(view.width.0 as CGFloat, view.height.0 as CGFloat),
                scale,
                Box::new(move |cx, base| {
                    let laid = layout.downcast::<super::super::CoreTextLayout>().unwrap();
                    super::super::paint(cx, &text, laid, content, None, None, base);
                }),
            );
            assert_matches(&raster.surface, (x, y, w, h), &expected);
        }
    }

    /// Texts strictly outside a clipping scroll container's viewport are not
    /// prerendered (preventing off-screen virtual-list overscan rows from
    /// pinning pixels in shared atlases), and begin prerendering once scrolled
    /// into view.
    #[test]
    fn offscreen_scroll_texts_are_skipped_while_visible_ones_prerender() {
        let engine = CoreTextEngine::default();
        let scroll_id = 5_000;
        let visible_id = 5_001;
        let offscreen_id = 5_002;
        let (vis_item, vis_size) = text_item(&engine, visible_id);
        let (off_item, off_size) = text_item(&engine, offscreen_id);
        let batch = MountBatch {
            items: vec![
                MountItem::Create {
                    id: scroll_id,
                    kind: ViewKind::Scroll,
                },
                MountItem::Frame {
                    id: scroll_id,
                    frame: Bounds::new(Point::default(), Size::new(Points(400.0), Points(300.0))),
                },
                MountItem::Create {
                    id: visible_id,
                    kind: ViewKind::Text,
                },
                MountItem::Insert {
                    parent: scroll_id,
                    child: visible_id,
                    before: None,
                },
                MountItem::Frame {
                    id: visible_id,
                    frame: Bounds::new(Point::new(Points(0.0), Points(20.0)), vis_size),
                },
                vis_item.clone(),
                MountItem::Create {
                    id: offscreen_id,
                    kind: ViewKind::Text,
                },
                MountItem::Insert {
                    parent: scroll_id,
                    child: offscreen_id,
                    before: None,
                },
                MountItem::Frame {
                    id: offscreen_id,
                    frame: Bounds::new(Point::new(Points(0.0), Points(900.0)), off_size),
                },
                off_item.clone(),
            ],
        };
        let mut state = State::default();
        let rasters = prerender(&batch, 2.0, &mut state);
        assert!(rasters.0.contains_key(&visible_id), "visible text painted");
        assert!(
            !rasters.0.contains_key(&offscreen_id),
            "far off-screen overscan text skipped"
        );

        // Once scrolled down to y = 800, a new text at y = 900 is visible and
        // prerenders off-thread.
        let shared = std::sync::Mutex::new(rustc_hash::FxHashMap::from_iter([(
            scroll_id,
            (0.0, 800.0),
        )]));
        state.sync_scrolls(&shared);
        let (new_off_item, _) = text_item(&engine, offscreen_id);
        let next = prerender(
            &MountBatch {
                items: vec![new_off_item],
            },
            2.0,
            &mut state,
        );
        assert!(
            next.0.contains_key(&offscreen_id),
            "scrolled-in text prerenders off-thread"
        );
    }

    /// A batch waiting behind another lets go of the texts the later one
    /// painted again, pictures and items, but keeps the rest and the texts
    /// of views it creates or gives a new frame.
    #[test]
    fn a_later_batch_supersedes_the_texts_it_paints_again() {
        let engine = CoreTextEngine::default();
        let mut state = State::default();
        let scale: CGFloat = 2.0;
        let frame = |id, size: Size<Points>| MountItem::Frame {
            id,
            frame: Bounds::new(Point::default(), size),
        };
        let is_text = |item: &MountItem, n| matches!(item, MountItem::Text { id, .. } if *id == n);
        // Views 2 and 4 show texts already.
        let (two, size) = text_item(&engine, 2);
        let (four, _) = text_item(&engine, 4);
        let _ = prerender(
            &MountBatch {
                items: vec![frame(2, size), frame(4, size), two, four],
            },
            scale,
            &mut state,
        );
        // Text 2 ticks; view 4 also gets a new frame; view 6 is new.
        let (tick, _) = text_item(&engine, 2);
        let (resized, _) = text_item(&engine, 4);
        let (new, _) = text_item(&engine, 6);
        let wider = Size::new(size.width + Points(10.0), size.height);
        let mut first = MountBatch {
            items: vec![
                MountItem::Create {
                    id: 6,
                    kind: nsh_core::ViewKind::Text,
                },
                frame(6, size),
                frame(4, wider),
                tick,
                resized,
                new,
            ],
        };
        let mut first_rasters = prerender(&first, scale, &mut state);
        assert_eq!(first_rasters.0.len(), 3);
        let second = MountBatch {
            items: [2, 4, 6].map(|id| text_item(&engine, id).0).to_vec(),
        };
        let second_rasters = prerender(&second, scale, &mut state);
        assert_eq!(second_rasters.0.len(), 3);

        let mut later: rustc_hash::FxHashSet<nsh_core::NodeId> = second_rasters.ids().collect();
        assert_eq!(first_rasters.supersede(&mut first.items, &mut later), 1);
        assert!(!first_rasters.0.contains_key(&2));
        assert!(!first.items.iter().any(|item| is_text(item, 2)));
        for id in [4, 6] {
            assert!(first_rasters.0.contains_key(&id));
            assert!(first.items.iter().any(|item| is_text(item, id)));
        }
        // Batches before this one have nothing left to give up.
        assert!(later.is_empty());
    }

    #[test]
    fn updated_text_reuses_remembered_frame_size_until_deleted() {
        let engine = CoreTextEngine::default();
        let mut state = State::default();
        let scale: CGFloat = 2.0;

        // Batch 1: initial frame + text yields a raster and remembers the size.
        let (first, size) = text_item(&engine, 2);
        let view = Size::new(size.width + Points(8.0), size.height + Points(6.0));
        let mut rasters = prerender(
            &MountBatch {
                items: vec![
                    MountItem::Frame {
                        id: 2,
                        frame: Bounds::new(Point::default(), view),
                    },
                    first.clone(),
                ],
            },
            scale,
            &mut state,
        );
        let MountItem::Text {
            text: first_text,
            layout: first_layout,
            content,
            ..
        } = &first
        else {
            unreachable!()
        };
        assert!(rasters.take(2, first_text, first_layout).is_some());

        // Batch 2: updated text with a new layout (e.g. a recycled List cell)
        // and no MountItem::Frame reuses the remembered view size.
        let (second, _) = text_item(&engine, 2);
        let MountItem::Text {
            text: second_text,
            layout: second_layout,
            ..
        } = &second
        else {
            unreachable!()
        };
        let mut rasters = prerender(
            &MountBatch {
                items: vec![second.clone()],
            },
            scale,
            &mut state,
        );
        assert!(rasters.take(2, second_text, second_layout).is_some());

        // Batch 3: same layout at the same size (e.g. partial color redraw)
        // skips pre-rendering so partial invalidation keeps its backing store.
        let recolored_text = second_text.clone();
        let mut rasters = prerender(
            &MountBatch {
                items: vec![MountItem::Text {
                    id: 2,
                    text: recolored_text.clone(),
                    layout: second_layout.clone(),
                    content: *content,
                }],
            },
            scale,
            &mut state,
        );
        assert!(rasters.take(2, &recolored_text, second_layout).is_none());

        // Batch 4 & 5: deleting the node forgets its frame size.
        let _ = prerender(
            &MountBatch {
                items: vec![MountItem::Delete { id: 2 }],
            },
            scale,
            &mut state,
        );
        let (after_delete, _) = text_item(&engine, 2);
        let MountItem::Text {
            text: after_text,
            layout: after_layout,
            ..
        } = &after_delete
        else {
            unreachable!()
        };
        let mut rasters = prerender(
            &MountBatch {
                items: vec![after_delete.clone()],
            },
            scale,
            &mut state,
        );
        assert!(rasters.take(2, after_text, after_layout).is_none());
    }

    /// Live resize: every text's view changes size each frame, so no pooled
    /// surface fits and each is new; the frame before stays shown (held)
    /// until the next is painted. `cargo test -p nsh-platform-macos --lib
    /// --release resize_bench -- --ignored --nocapture`
    #[test]
    #[ignore = "live-resize timing benchmark"]
    fn resize_bench() {
        let engine = CoreTextEngine::default();
        let n: u32 = std::env::var("BENCH_TEXTS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(120);
        let frames: usize = std::env::var("BENCH_FRAMES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(60);
        let items: Vec<(MountItem, Size<Points>)> =
            (0..n).map(|i| text_item(&engine, 10_000 + i)).collect();
        let mut state = State::default();
        let mut shown: Option<Rasters> = None;
        let mut times = Vec::new();
        for f in 0..frames {
            let mut batch = MountBatch { items: Vec::new() };
            for (item, size) in &items {
                let MountItem::Text { id, .. } = item else {
                    unreachable!()
                };
                let view = Size::new(
                    size.width + Points(8.0 + f as f32),
                    size.height + Points(6.0),
                );
                batch.items.push(MountItem::Frame {
                    id: *id,
                    frame: Bounds::new(Point::default(), view),
                });
                batch.items.push(item.clone());
            }
            let t = std::time::Instant::now();
            let rasters = prerender(&batch, 2.0, &mut state);
            times.push(t.elapsed().as_secs_f64() * 1e3);
            assert_eq!(rasters.0.len(), n as usize);
            shown = Some(rasters);
        }
        drop(shown);
        let warm = &mut times[5..];
        warm.sort_by(f64::total_cmp);
        let at = |q: f64| warm[((warm.len() - 1) as f64 * q).round() as usize];
        println!(
            "prerender {n} texts x {} frames: p50 {:.2}ms p95 {:.2}ms max {:.2}ms",
            warm.len(),
            at(0.5),
            at(0.95),
            at(1.0)
        );
    }

    #[test]
    fn a_surface_nothing_holds_is_painted_again() {
        // Sizes no other test uses, so the shared pool is this test's.
        let (w, h) = (37, 23);
        let first = POOL.take(w, h).unwrap();
        let held = POOL.take(w, h).unwrap();
        // One still held (as by a raster or a layer's contents) is not
        // handed out again.
        assert!(!std::ptr::eq(&*first, &*held));
        let ptr: *const IOSurfaceRef = &*first;
        drop(first);
        let again = POOL.take(w, h).unwrap();
        assert!(std::ptr::eq(&*again, ptr));
        assert_eq!((again.width(), again.height()), (w, h));
        drop(held);
        // Another size never gets it.
        let other = POOL.take(w + 1, h).unwrap();
        assert!(!std::ptr::eq(&*other, ptr));
    }

    /// The purgeability `surface` has.
    fn purgeability(surface: &IOSurfaceRef) -> IOSurfacePurgeabilityState {
        let mut state = 0;
        // SAFETY: `state` is a place for the state it has.
        let read = unsafe {
            surface.set_purgeable(
                IOSurfacePurgeabilityState::PurgeableKeepCurrent.0,
                &mut state,
            )
        };
        assert_eq!(read, libc::KERN_SUCCESS);
        IOSurfacePurgeabilityState(state)
    }

    /// Runs `f` with the surface at `ptr` that `pool` keeps.
    fn with_kept<R>(
        pool: &Pool,
        ptr: *const IOSurfaceRef,
        f: impl FnOnce(&IOSurfaceRef) -> R,
    ) -> R {
        let state = pool.state.lock().unwrap();
        let pooled = state
            .sizes
            .values()
            .flatten()
            .find(|p| std::ptr::eq(&*p.surface, ptr))
            .expect("the pool keeps it");
        f(&pooled.surface)
    }

    /// Whether the surface at `ptr` that `pool` keeps is volatile (the
    /// system may also have taken its memory back already: empty).
    fn volatile(pool: &Pool, ptr: *const IOSurfaceRef) -> bool {
        with_kept(pool, ptr, purgeability) != IOSurfacePurgeabilityState::PurgeableNonVolatile
    }

    #[test]
    fn a_surface_nothing_shows_is_volatile_until_painted_again() {
        let pool = Pool::new();
        let (w, h) = (40, 20);
        let shown = pool.take(w, h).unwrap();
        let freed = pool.take(w, h).unwrap();
        let ptr: *const IOSurfaceRef = &*freed;
        drop(freed);
        pool.collect(0, true);
        // What nothing shows no longer counts as the app's memory; what a
        // layer still shows (as `shown`) stays as it is.
        assert!(volatile(&pool, ptr));
        assert_eq!(
            purgeability(&shown),
            IOSurfacePurgeabilityState::PurgeableNonVolatile
        );
        // Taken again, it is the app's to paint into.
        let again = pool.take(w, h).unwrap();
        assert!(std::ptr::eq(&*again, ptr));
        assert_eq!(
            purgeability(&again),
            IOSurfacePurgeabilityState::PurgeableNonVolatile
        );
    }

    #[test]
    fn a_surface_the_window_server_still_shows_is_not_volatile() {
        let pool = Pool::new();
        let surface = pool.take(40, 21).unwrap();
        let ptr: *const IOSurfaceRef = &*surface;
        // As the window server does while it shows a layer's contents
        // after the layer let go of them.
        surface.increment_use_count();
        drop(surface);
        pool.collect(0, true);
        assert!(!volatile(&pool, ptr));
        with_kept(&pool, ptr, IOSurfaceRef::decrement_use_count);
        pool.collect(0, true);
        assert!(volatile(&pool, ptr));
    }

    #[test]
    fn a_collection_waits_for_the_batches_to_keep_quiet() {
        let ms = |ms: u64| ms * 1_000_000;
        let pool = Pool::new();
        let mut due = Vec::new();
        // Nothing kept, nothing to collect.
        pool.batch(ms(0), |delay| due.push(delay));
        assert!(due.is_empty());
        let shown = pool.take(40, 22).unwrap();
        let ptr: *const IOSurfaceRef = &*shown;
        pool.batch(ms(0), |delay| due.push(delay));
        assert_eq!(due, [QUIET]);
        // One collection at a time.
        pool.batch(ms(400), |delay| due.push(delay));
        assert_eq!(due, [QUIET]);
        drop(shown);
        // Due 600ms after the last batch: it waits for the rest.
        pool.due(ms(1000), |delay| due.push(delay));
        assert_eq!(due, [QUIET, Duration::from_millis(400)]);
        assert!(!volatile(&pool, ptr));
        // Quiet long enough: what nothing shows is marked, and the next
        // batch has nothing to collect.
        pool.due(ms(1400), |delay| due.push(delay));
        assert!(volatile(&pool, ptr));
        pool.batch(ms(2000), |delay| due.push(delay));
        assert_eq!(due, [QUIET, Duration::from_millis(400)]);
        // Painted into again, it is to be collected again.
        let again = pool.take(40, 22).unwrap();
        assert!(std::ptr::eq(&*again, ptr));
        pool.batch(ms(2100), |delay| due.push(delay));
        assert_eq!(due, [QUIET, Duration::from_millis(400), QUIET]);
    }

    #[test]
    fn a_label_that_keeps_ticking_does_not_keep_what_nothing_shows() {
        let ms = |ms: u64| ms * 1_000_000;
        let pool = Pool::new();
        let mut due = Vec::new();
        // A ticking label's surface, and a closed tab's that nothing shows.
        let label = pool.take(40, 23).unwrap();
        let old = pool.take(40, 24).unwrap();
        let ptr: *const IOSurfaceRef = &*old;
        drop(old);
        // The label repaints every 400ms: the batches never keep quiet for
        // a whole QUIET, so collections keep coming due in between.
        let mut ticks = (0..).step_by(400).peekable();
        let mut until = |t: u64, pool: &Pool| {
            while ticks.peek().is_some_and(|&tick| tick <= t) {
                pool.batch(ms(ticks.next().unwrap()), |_| {});
            }
        };
        until(0, &pool);
        // The first collection sees the old surface free...
        until(1000, &pool);
        pool.due(ms(1000), |delay| due.push(delay));
        assert!(!volatile(&pool, ptr));
        until(1800, &pool);
        pool.due(ms(1800), |delay| due.push(delay));
        assert!(!volatile(&pool, ptr));
        // ...and the first past QUIET from then marks it.
        until(2200, &pool);
        pool.due(ms(2200), |delay| due.push(delay));
        assert!(volatile(&pool, ptr));
        // Each waited for the rest of the label's quiet.
        assert_eq!(due, [Duration::from_millis(800); 3]);
        // What the label shows stays the app's.
        assert_eq!(
            purgeability(&label),
            IOSurfacePurgeabilityState::PurgeableNonVolatile
        );
    }

    #[test]
    fn a_quiet_pool_looks_again_while_the_window_server_lets_go() {
        let ms = |ms: u64| ms * 1_000_000;
        let pool = Pool::new();
        let mut due = Vec::new();
        let surface = pool.take(40, 25).unwrap();
        let ptr: *const IOSurfaceRef = &*surface;
        pool.batch(ms(0), |delay| due.push(delay));
        assert_eq!(due, [QUIET]);
        // The layer let go of it, the window server still shows it.
        surface.increment_use_count();
        drop(surface);
        pool.due(ms(1000), |delay| due.push(delay));
        assert!(!volatile(&pool, ptr));
        assert_eq!(due, [QUIET, QUIET]);
        // Once it lets go, the next look marks it, and none is due after.
        with_kept(&pool, ptr, IOSurfaceRef::decrement_use_count);
        pool.due(ms(2000), |delay| due.push(delay));
        assert!(volatile(&pool, ptr));
        assert_eq!(due, [QUIET, QUIET]);
    }

    #[test]
    fn a_quiet_pool_stops_looking_for_what_the_window_server_keeps() {
        let ms = |ms: u64| ms * 1_000_000;
        let pool = Pool::new();
        let mut due = Vec::new();
        let surface = pool.take(40, 26).unwrap();
        let ptr: *const IOSurfaceRef = &*surface;
        pool.batch(ms(0), |delay| due.push(delay));
        surface.increment_use_count();
        drop(surface);
        let mut t = 1000;
        for _ in 0..RETRIES + 4 {
            pool.due(ms(t), |delay| due.push(delay));
            t += 1000;
        }
        // The first arm, then RETRIES looks; none past them.
        assert_eq!(due.len(), 1 + RETRIES as usize);
        // A batch starts looking again.
        pool.batch(ms(t), |delay| due.push(delay));
        assert_eq!(due.len(), 2 + RETRIES as usize);
        with_kept(&pool, ptr, IOSurfaceRef::decrement_use_count);
    }

    #[test]
    fn trim_idle_marks_free_surfaces_volatile_without_touching_in_use_ones() {
        let pool = Pool::new();
        let in_use = pool.take(40, 27).unwrap();
        let idle = pool.take(40, 28).unwrap();
        let idle_ptr: *const IOSurfaceRef = &*idle;
        let in_use_ptr: *const IOSurfaceRef = &*in_use;
        drop(idle);
        // Immediate collection (`all = true`, as `trim_idle` calls) marks the
        // free surface volatile without waiting for `QUIET` and leaves the
        // held surface non-volatile.
        pool.collect(0, true);
        assert!(volatile(&pool, idle_ptr));
        assert!(!volatile(&pool, in_use_ptr));
        assert_eq!(
            purgeability(&in_use),
            IOSurfacePurgeabilityState::PurgeableNonVolatile
        );
    }

    /// A surface with a root that visibility passes treat as shown, without
    /// opening a window. The view hierarchy never leaves the test thread.
    fn mounted_surface() -> Rc<crate::surface::Surface> {
        let mtm = crate::test_appkit::marker();
        let surface = crate::surface::Surface::detached_for_tests(mtm, Environment::default());
        surface.root.set_test_top_shown(true);
        let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(300.0, 200.0));
        surface.root.ns().setFrame(frame);
        surface.root.state_mut().frame =
            Bounds::new(Point::default(), Size::new(Points(300.0), Points(200.0)));
        surface
    }

    /// Applies `batch` with `rasters` as `Surface::apply_batch` does, then
    /// runs the visibility pass that follows a drained batch.
    fn apply_rasters(surface: &Rc<crate::surface::Surface>, batch: &MountBatch, rasters: Rasters) {
        {
            let mut mounter = surface.mounter.borrow_mut();
            mounter.rasters = rasters;
            mounter.begin_batch(&batch.items);
            for item in &batch.items {
                mounter.apply(surface, item);
            }
            mounter.end_batch(surface);
        }
        surface.revisit();
    }

    fn submit(surface: &Rc<crate::surface::Surface>, batch: &MountBatch, state: &mut State) {
        let rasters = prerender(batch, 2.0, state);
        apply_rasters(surface, batch, rasters);
    }

    fn frame_item(id: u32, x: f32, y: f32, width: f32, height: f32) -> MountItem {
        MountItem::Frame {
            id,
            frame: Bounds::new(
                Point::new(Points(x), Points(y)),
                Size::new(Points(width), Points(height)),
            ),
        }
    }

    fn create_and_insert(id: u32, x: f32, y: f32, width: f32, height: f32) -> [MountItem; 3] {
        [
            MountItem::Create {
                id,
                kind: ViewKind::Text,
            },
            frame_item(id, x, y, width, height),
            MountItem::Insert {
                parent: ROOT_ID,
                child: id,
                before: None,
            },
        ]
    }

    /// A page of `n` texts in the root.
    fn page(n: usize) -> MountBatch {
        let engine = CoreTextEngine::default();
        let mut items = Vec::new();
        for i in 0..n {
            let id = 60_000 + i as u32;
            items.extend(create_and_insert(
                id,
                0.0,
                (i % 8) as f32 * 20.0,
                80.0,
                20.0,
            ));
            items.push(positioned_text_item(&engine, id, &format!("Row {i}"), 0.0));
        }
        MountBatch { items }
    }

    #[test]
    fn a_page_of_texts_is_handed_over_before_they_are_painted() {
        for (n, before) in [(HAND_OVER - 1, false), (HAND_OVER, true)] {
            let mut handed = None;
            prerender_into(page(n), 2.0, &mut State::default(), |_, mut rasters| {
                let painting = rasters.painting();
                assert_eq!(painting.is_some(), before, "{n} texts");
                if let Some(Painting(painting)) = &painting {
                    assert!(painting.try_lock().is_err(), "still to be painted");
                }
                handed = Some((rasters, painting));
            });
            let (rasters, painting) = handed.expect("handed over");
            assert_eq!(rasters.ids().count(), n);
            if let Some(painting) = painting {
                assert!(painting.wait().is_empty(), "every text is painted");
            }
            // Each has ink in its place.
            for raster in rasters.0.values() {
                let (x, y, w, h) = raster.place.expect("in an atlas");
                let surface = &raster.surface;
                // SAFETY: the surface is locked for reading while its memory
                // is read, inside the raster's place.
                let ink = unsafe {
                    assert_eq!(
                        surface.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut()),
                        0
                    );
                    let base = surface.base_address().as_ptr().cast::<u8>();
                    let row = surface.bytes_per_row();
                    let ink =
                        (y..y + h).any(|r| (x..x + w).any(|c| *base.add(r * row + c * 4 + 3) != 0));
                    surface.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
                    ink
                };
                assert!(ink);
            }
        }
    }

    #[test]
    fn a_batch_waits_for_its_painting_and_draws_what_was_not_painted() {
        let _views = detached_views_lock();
        let surface = mounted_surface();
        let batch = page(2);
        let mut rasters = prerender(&batch, 2.0, &mut State::default());
        let painting = Painting(Arc::default());
        rasters.2 = Some(painting.clone());
        let (locked, is_locked) = std::sync::mpsc::channel();
        let painter = std::thread::spawn(move || {
            let mut failed = painting.0.lock().unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(50));
            // The second text could not be painted.
            failed.push(60_001);
            std::time::Instant::now()
        });
        is_locked.recv().unwrap();
        apply_rasters(&surface, &batch, rasters);
        let applied = std::time::Instant::now();
        assert!(
            applied >= painter.join().unwrap(),
            "waited for the painting"
        );
        let needs_display = |id: u32| {
            let view = surface.mounter.borrow().views[&id].clone();
            view.shown_layer().expect("a text layer").needsDisplay()
        };
        assert!(!needs_display(60_000), "shows its picture");
        assert!(needs_display(60_001), "drawn by the main thread");
    }

    /// A text item whose ink starts `x` points into its view, so a redrawn
    /// replacement is distinguishable from the one it replaces by position.
    fn positioned_text_item(engine: &CoreTextEngine, id: u32, label: &str, x: f32) -> MountItem {
        let mut text = AttributedText::default();
        text.push(
            label,
            ResolvedTextStyle {
                font_size: Points(15.0),
                line_height: Points(20.0),
                ..ResolvedTextStyle::default()
            },
        );
        let text = Arc::new(text);
        let prepared = engine.prepare(&text);
        let size = engine.measure(&prepared, Some(Points(72.0)));
        let layout = engine.layout(&prepared, size);
        MountItem::Text {
            id,
            text,
            layout,
            content: Bounds::new(Point::new(Points(x), Points(1.0)), size),
        }
    }

    fn hidden_item(id: u32, hidden: bool) -> MountItem {
        let mut style = Box::<ViewStyle>::default();
        style.hidden = hidden;
        MountItem::ViewStyle { id, style }
    }

    fn mounted_view(surface: &crate::surface::Surface, id: u32) -> crate::view::NshView {
        surface
            .mounter
            .borrow()
            .views
            .get(&id)
            .expect("a mounted view")
            .clone()
    }

    /// Whether the view still holds a raster it has not shown. The raster is
    /// put back: `Cell` has no read-only inspection, and no drawing reenters
    /// this test helper while it is taken.
    fn has_pending_raster(view: &crate::view::NshView) -> bool {
        let state = view.state();
        let Some(drawn) = &state.text else {
            return false;
        };
        let raster = drawn.raster.take();
        let has = raster.is_some();
        drawn.raster.set(raster);
        has
    }

    fn layer_contents(layer: &CALayer) -> Option<*const IOSurfaceRef> {
        // SAFETY: only the object identity is read.
        unsafe { layer.contents() }.map(|object| Retained::as_ptr(&object).cast())
    }

    /// `layer` rendered into a one-point-per-pixel bitmap (x positions are
    /// therefore the view's points); alpha is coverage, whatever the color.
    fn layer_pixels(layer: &CALayer) -> Pixels {
        let size = layer.bounds().size;
        let (w, h) = (
            size.width.ceil().max(1.0) as usize,
            size.height.ceil().max(1.0) as usize,
        );
        // SAFETY: a constant of CoreGraphics.
        let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).unwrap();
        // SAFETY: the context owns its buffer; `w` × `h` 'BGRA' pixels.
        let context = unsafe {
            CGBitmapContextCreate(
                std::ptr::null_mut(),
                w,
                h,
                8,
                w * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
            )
        }
        .expect("a bitmap context");
        layer.renderInContext(&context);
        read_bitmap(&context)
    }

    fn alpha_before(pixels: &Pixels, end: usize) -> bool {
        (0..pixels.h)
            .any(|y| (0..end.min(pixels.w)).any(|x| pixels.rgba[(y * pixels.w + x) * 4 + 3] != 0))
    }

    fn alpha_from(pixels: &Pixels, start: usize) -> bool {
        (0..pixels.h).any(|y| {
            (start.min(pixels.w)..pixels.w).any(|x| pixels.rgba[(y * pixels.w + x) * 4 + 3] != 0)
        })
    }

    fn shared_atlas(rasters: &Rasters, a: u32, b: u32) -> *const IOSurfaceRef {
        let a = &rasters.0.get(&a).expect("the first raster").surface;
        let b = &rasters.0.get(&b).expect("the second raster").surface;
        assert!(std::ptr::eq(&**a, &**b), "the texts share an atlas");
        &**a as *const IOSurfaceRef
    }

    fn wrapped_text_item(
        engine: &CoreTextEngine,
        id: u32,
        label: &str,
        width: f32,
    ) -> (MountItem, Size<Points>) {
        let mut text = AttributedText::default();
        text.push(
            label,
            ResolvedTextStyle {
                font_size: Points(16.0),
                line_height: Points(22.0),
                ..ResolvedTextStyle::default()
            },
        );
        let text = Arc::new(text);
        let prepared = engine.prepare(&text);
        let size = engine.measure(&prepared, Some(Points(width)));
        let layout = engine.layout(&prepared, size);
        (
            MountItem::Text {
                id,
                text,
                layout,
                content: Bounds::new(Point::default(), size),
            },
            size,
        )
    }

    /// Renders `layer` (a text view's own layer or its leaf-hosting parent
    /// layer) as seen through a scroll viewport starting at `(scroll_x, scroll_y)`
    /// of size `width × height` in top-down points. Because detached `NSView`s
    /// outside an `NSWindow` do not wire subview layers into their superview's
    /// layer tree, rendering the layer that directly owns the text content
    /// layer tests Core Animation's exact unclipped `kCAGravityBottomLeft`
    /// compositing at the scrolled viewport window.
    fn render_at_scroll_offset(
        layer: &CALayer,
        scroll_x: CGFloat,
        scroll_y: CGFloat,
        width: usize,
        height: usize,
    ) -> Pixels {
        // SAFETY: a constant of CoreGraphics.
        let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).unwrap();
        // SAFETY: the context owns its buffer; `width` × `height` 'BGRA' pixels.
        let context = unsafe {
            CGBitmapContextCreate(
                std::ptr::null_mut(),
                width,
                height,
                8,
                width * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
            )
        }
        .expect("a bitmap context");
        let detached = layer.superlayer().is_none() && !layer.isGeometryFlipped();
        if detached {
            layer.setGeometryFlipped(true);
        }
        objc2_core_graphics::CGContext::translate_ctm(
            Some(&context),
            -scroll_x,
            height as CGFloat + scroll_y,
        );
        objc2_core_graphics::CGContext::scale_ctm(Some(&context), 1.0, -1.0);
        layer.renderInContext(&context);
        if detached {
            layer.setGeometryFlipped(false);
        }
        read_bitmap(&context)
    }

    fn alpha_in_rect(pixels: &Pixels, x0: usize, y0: usize, x1: usize, y1: usize) -> bool {
        (y0.min(pixels.h)..y1.min(pixels.h)).any(|y| {
            (x0.min(pixels.w)..x1.min(pixels.w))
                .any(|x| pixels.rgba[(y * pixels.w + x) * 4 + 3] != 0)
        })
    }

    fn content_sublayer(view: &crate::view::NshView) -> Retained<CALayer> {
        if view.is_leaf_layer() {
            return view.shown_layer().expect("a leaf text layer");
        }
        let host = view.ns().layer().expect("a view-backed text layer");
        // SAFETY: main/test-thread read of the view's own sublayers.
        let sublayers = unsafe { host.sublayers() }.expect("a content sublayer");
        sublayers
            .iter()
            .find(|l| l.delegate().is_some())
            .expect("a text content sublayer with a delegate")
    }

    /// A hidden text already marked stale keeps its new text and layout but
    /// must not keep the atlas its unshown raster pins. Its visible sibling
    /// in the same batch shows that atlas normally, and showing the text
    /// again draws the latest content on the first frame.
    #[test]
    fn an_already_stale_hidden_text_drops_its_new_raster() {
        let _guard = detached_views_lock();
        const HIDDEN: u32 = 701;
        const SIBLING: u32 = 702;
        let engine = CoreTextEngine::default();
        let surface = mounted_surface();
        let mut state = State::default();

        let mut items = Vec::new();
        items.extend(create_and_insert(HIDDEN, 0.0, 0.0, 180.0, 32.0));
        items.extend(create_and_insert(SIBLING, 0.0, 44.0, 180.0, 32.0));
        items.push(positioned_text_item(&engine, HIDDEN, "old left", 4.0));
        items.push(positioned_text_item(&engine, SIBLING, "old beside", 4.0));
        submit(&surface, &MountBatch { items }, &mut state);
        let hidden = mounted_view(&surface, HIDDEN);
        let sibling = mounted_view(&surface, SIBLING);
        let hidden_layer = hidden.shown_layer().expect("a text layer");
        let sibling_layer = sibling.shown_layer().expect("a text layer");
        let _old_contents = layer_contents(&hidden_layer).expect("the old raster is shown");
        let old_pixels = layer_pixels(&hidden_layer);
        assert!(
            alpha_before(&old_pixels, 70),
            "the old text starts at the left"
        );
        assert!(
            !alpha_from(&old_pixels, 90),
            "nothing of it starts at the right"
        );

        submit(
            &surface,
            &MountBatch {
                items: vec![hidden_item(HIDDEN, true)],
            },
            &mut state,
        );
        submit(
            &surface,
            &MountBatch {
                items: vec![positioned_text_item(&engine, HIDDEN, "first update", 4.0)],
            },
            &mut state,
        );
        assert!(hidden.is_stale(), "the hidden text waits to be drawn again");
        assert!(!has_pending_raster(&hidden));
        assert_eq!(
            layer_contents(&hidden_layer),
            None,
            "the stale hidden text drops its outdated contents"
        );
        assert_eq!(
            hidden_layer.contentsRect(),
            crate::text::UNIT_RECT,
            "the cleared layer resets its contentsRect"
        );

        let batch = MountBatch {
            items: vec![
                positioned_text_item(&engine, HIDDEN, "latest right", 96.0),
                positioned_text_item(&engine, SIBLING, "new beside", 96.0),
            ],
        };
        let rasters = prerender(&batch, 2.0, &mut state);
        assert_eq!(rasters.0.len(), 2);
        let atlas = shared_atlas(&rasters, HIDDEN, SIBLING);
        apply_rasters(&surface, &batch, rasters);

        assert!(
            !has_pending_raster(&hidden),
            "the stale hidden text keeps no unshown atlas raster"
        );
        assert!(hidden.is_stale(), "it still waits to be drawn again");
        assert_eq!(
            layer_contents(&hidden_layer),
            None,
            "the stale hidden text keeps no outdated contents"
        );
        assert_eq!(hidden_layer.contentsRect(), crate::text::UNIT_RECT);
        assert_eq!(
            layer_contents(&sibling_layer),
            Some(atlas),
            "the visible sibling shows the shared atlas"
        );
        let sibling_pixels = layer_pixels(&sibling_layer);
        assert!(
            alpha_from(&sibling_pixels, 90),
            "the visible sibling is not blank"
        );

        submit(
            &surface,
            &MountBatch {
                items: vec![hidden_item(HIDDEN, false)],
            },
            &mut state,
        );
        assert!(!hidden.is_stale(), "the re-shown text was revisited");
        hidden_layer.displayIfNeeded();
        let shown = layer_pixels(&hidden_layer);
        assert!(
            !alpha_before(&shown, 70),
            "the first frame no longer shows the old left text"
        );
        assert!(
            alpha_from(&shown, 90),
            "the first frame shows the latest text at the right"
        );
    }

    /// A text can become stale after its item was applied in the same batch
    /// (here a resize of its already-cut content layer marks it), then be
    /// hidden before the batch ends. The end-of-batch stale skip must drop
    /// its unshown raster too.
    #[test]
    fn a_text_staled_later_in_its_batch_drops_its_pending_raster() {
        let _guard = detached_views_lock();
        const HIDDEN: u32 = 711;
        const SIBLING: u32 = 712;
        let engine = CoreTextEngine::default();
        let surface = mounted_surface();
        let mut state = State::default();

        let mut items = Vec::new();
        // Shorter than its text's content box: once drawn, `cut` is set, so a
        // resize marks the view stale instead of keeping the layer as-is.
        items.extend(create_and_insert(HIDDEN, 0.0, 0.0, 180.0, 12.0));
        items.extend(create_and_insert(SIBLING, 0.0, 44.0, 180.0, 32.0));
        items.push(positioned_text_item(&engine, HIDDEN, "old left", 4.0));
        items.push(positioned_text_item(&engine, SIBLING, "old beside", 4.0));
        submit(&surface, &MountBatch { items }, &mut state);
        let hidden = mounted_view(&surface, HIDDEN);
        let sibling = mounted_view(&surface, SIBLING);
        let hidden_layer = hidden.shown_layer().expect("a text layer");
        let sibling_layer = sibling.shown_layer().expect("a text layer");
        assert!(
            hidden
                .state()
                .text
                .as_ref()
                .is_some_and(|text| text.cut.get())
        );

        let batch = MountBatch {
            items: vec![
                positioned_text_item(&engine, HIDDEN, "latest right", 96.0),
                frame_item(HIDDEN, 0.0, 0.0, 180.0, 18.0),
                hidden_item(HIDDEN, true),
                positioned_text_item(&engine, SIBLING, "new beside", 96.0),
            ],
        };
        let rasters = prerender(&batch, 2.0, &mut state);
        assert_eq!(rasters.0.len(), 2);
        let atlas = shared_atlas(&rasters, HIDDEN, SIBLING);
        apply_rasters(&surface, &batch, rasters);

        assert!(
            hidden.is_stale(),
            "the same-batch resize and hide left it stale"
        );
        assert!(
            !has_pending_raster(&hidden),
            "the end-of-batch stale skip drops the unshown raster"
        );
        assert_eq!(
            layer_contents(&sibling_layer),
            Some(atlas),
            "the visible sibling shows the shared atlas"
        );

        submit(
            &surface,
            &MountBatch {
                items: vec![hidden_item(HIDDEN, false)],
            },
            &mut state,
        );
        assert!(!hidden.is_stale(), "the re-shown text was revisited");
        hidden_layer.displayIfNeeded();
        let shown = layer_pixels(&hidden_layer);
        assert!(
            !alpha_before(&shown, 70),
            "the first frame no longer shows the old left text"
        );
        assert!(
            alpha_from(&shown, 90),
            "the first frame shows the latest text at the right"
        );
    }

    /// A text out of sight when it is mounted (a list's overscan rows) is
    /// not drawn into a backing store of Core Animation's in the next
    /// commit: it waits, as one changed out of sight does, and draws once
    /// it shows.
    #[test]
    fn a_text_mounted_out_of_sight_draws_when_it_shows() {
        let _guard = detached_views_lock();
        const HIDDEN: u32 = 711;
        let engine = CoreTextEngine::default();
        let surface = mounted_surface();
        let mut state = State::default();

        let mut items = Vec::new();
        items.extend(create_and_insert(HIDDEN, 0.0, 0.0, 180.0, 32.0));
        items.push(hidden_item(HIDDEN, true));
        items.push(positioned_text_item(&engine, HIDDEN, "below the fold", 4.0));
        submit(&surface, &MountBatch { items }, &mut state);
        let hidden = mounted_view(&surface, HIDDEN);
        let layer = hidden.shown_layer().expect("a text layer");
        assert!(hidden.is_stale(), "it waits until it shows");
        assert!(
            !layer.needsDisplay(),
            "Core Animation does not draw it in the next commit"
        );
        assert_eq!(layer_contents(&layer), None, "it holds no picture");

        submit(
            &surface,
            &MountBatch {
                items: vec![hidden_item(HIDDEN, false)],
            },
            &mut state,
        );
        assert!(!hidden.is_stale(), "the shown text was revisited");
        layer.displayIfNeeded();
        assert!(
            alpha_from(&layer_pixels(&layer), 0),
            "it draws once it shows"
        );
    }

    /// The texts of a row out of sight go in with no layers, and all get
    /// them, in the row's order and at their places, once the row shows.
    #[test]
    fn a_row_out_of_sight_gets_its_layers_when_it_shows() {
        let _guard = detached_views_lock();
        const ROW: u32 = 731;
        const TEXTS: [u32; 3] = [732, 733, 734];
        let engine = CoreTextEngine::default();
        let surface = mounted_surface();
        let mut state = State::default();

        let mut items = vec![MountItem::Create {
            id: ROW,
            kind: ViewKind::View,
        }];
        for (i, id) in TEXTS.into_iter().enumerate() {
            let [create, frame, _] =
                create_and_insert(id, i as f32 * 90.0, 6.0 + i as f32, 80.0, 20.0);
            items.extend([
                create,
                MountItem::Insert {
                    parent: ROW,
                    child: id,
                    before: None,
                },
                frame,
                positioned_text_item(&engine, id, "cell", 4.0),
            ]);
        }
        // The surface is 200 points high.
        items.push(frame_item(ROW, 0.0, 500.0, 300.0, 32.0));
        items.push(MountItem::Insert {
            parent: ROOT_ID,
            child: ROW,
            before: None,
        });
        submit(&surface, &MountBatch { items }, &mut state);
        let texts = TEXTS.map(|id| mounted_view(&surface, id));
        for text in &texts {
            assert!(text.is_leaf_layer(), "a leaf of its row");
            assert!(text.is_stale(), "it waits until it shows");
            assert!(!text.has_layer(), "it costs no layer until then");
        }

        // One moved, and one faded, before they show.
        let mut faded = Box::<ViewStyle>::default();
        faded.opacity = 0.5;
        submit(
            &surface,
            &MountBatch {
                items: vec![
                    frame_item(TEXTS[1], 95.0, 9.0, 80.0, 20.0),
                    MountItem::ViewStyle {
                        id: TEXTS[2],
                        style: faded,
                    },
                ],
            },
            &mut state,
        );
        assert!(texts.iter().all(|t| !t.has_layer()), "still out of sight");

        submit(
            &surface,
            &MountBatch {
                items: vec![frame_item(ROW, 0.0, 40.0, 300.0, 32.0)],
            },
            &mut state,
        );
        let layers = texts.each_ref().map(|t| {
            assert!(!t.is_stale() && t.has_layer(), "it shows");
            t.shown_layer().expect("its layer")
        });
        let host = layers[0].superlayer().expect("in its row's layer");
        // SAFETY: a test-thread read of the layer tree.
        let order: Vec<_> = unsafe { host.sublayers() }
            .expect("the texts")
            .iter()
            .filter(|l| layers.contains(l))
            .collect();
        assert_eq!(order, layers, "in the row's order");
        assert_eq!(layers[1].position(), CGPoint::new(95.0, 9.0));
        assert_eq!(layers[2].opacity(), 0.5);
        for layer in &layers {
            layer.displayIfNeeded();
            assert!(alpha_from(&layer_pixels(layer), 0), "it draws");
        }
    }

    /// A text with no layer yet gets one when something asks where it is,
    /// and a text put in before it goes below it.
    #[test]
    fn asking_for_a_layer_out_of_sight_makes_it() {
        let _guard = detached_views_lock();
        const FIRST: u32 = 741;
        const SECOND: u32 = 742;
        const BETWEEN: u32 = 743;
        let engine = CoreTextEngine::default();
        let surface = mounted_surface();
        let mut state = State::default();

        let mut items = Vec::new();
        for (id, y) in [(FIRST, 0.0), (SECOND, 44.0)] {
            items.extend(create_and_insert(id, 0.0, y, 180.0, 32.0));
            items.push(hidden_item(id, true));
            items.push(positioned_text_item(&engine, id, "text", 4.0));
        }
        submit(&surface, &MountBatch { items }, &mut state);
        let (first, second) = (
            mounted_view(&surface, FIRST),
            mounted_view(&surface, SECOND),
        );
        assert!(!first.has_layer() && !second.has_layer());

        let mut items = create_and_insert(BETWEEN, 0.0, 88.0, 180.0, 32.0).to_vec();
        items[2] = MountItem::Insert {
            parent: ROOT_ID,
            child: BETWEEN,
            before: Some(SECOND),
        };
        items.push(positioned_text_item(&engine, BETWEEN, "between", 4.0));
        submit(&surface, &MountBatch { items }, &mut state);
        let between = mounted_view(&surface, BETWEEN);
        let layers = [&first, &between, &second].map(|t| t.shown_layer().expect("its layer"));
        let host = layers[0].superlayer().expect("in the root's layer");
        // SAFETY: a test-thread read of the layer tree.
        let order: Vec<_> = unsafe { host.sublayers() }
            .expect("the texts")
            .iter()
            .filter(|l| layers.contains(l))
            .collect();
        assert_eq!(order, layers);
        assert!(layers[0].isHidden() && layers[2].isHidden());
        assert_eq!(layers[2].position(), CGPoint::new(0.0, 44.0));
        assert!(!layers[2].needsDisplay(), "it is drawn once it shows");
    }

    /// A text its own animation brings into sight, with no batch, frame or
    /// scroll to tell of it, asks to be drawn although it has no layer whose
    /// transform would have changed.
    #[test]
    fn an_animation_into_sight_draws_a_text_with_no_layer() {
        let _guard = detached_views_lock();
        const LABEL: u32 = 751;
        let engine = CoreTextEngine::default();
        let surface = mounted_surface();
        let mut state = State::default();

        // The surface is 200 points high.
        let mut items = create_and_insert(LABEL, 0.0, 260.0, 180.0, 32.0).to_vec();
        let mut style = Box::<ViewStyle>::default();
        style
            .transform
            .push(nsh_core::TransformKind::TranslateY, 0.0);
        items.push(MountItem::ViewStyle { id: LABEL, style });
        items.push(positioned_text_item(&engine, LABEL, "toast", 4.0));
        submit(&surface, &MountBatch { items }, &mut state);
        let label = mounted_view(&surface, LABEL);
        assert!(label.is_stale() && !label.has_layer());

        let mut values = nsh_core::animation::AnimValues::default();
        values.transform[0] = Some(-160.0);
        label.state_mut().set_anim(values);
        label.moved();
        assert!(surface.needs_revisit(), "it may show now");
        surface.revisit_if_moved();
        assert!(!label.is_stale() && label.has_layer(), "it shows");
    }

    /// A scale taken away and given back while the text had no layer, or
    /// around its making, still draws it at that scale.
    #[test]
    fn a_scale_changed_with_no_layer_stays_sharp() {
        let _guard = detached_views_lock();
        const ROW: u32 = 761;
        const LABEL: u32 = 762;
        let engine = CoreTextEngine::default();
        let surface = mounted_surface();
        let mut state = State::default();
        let scaled = |scale: f32| {
            let mut style = Box::<ViewStyle>::default();
            style.transform.push(nsh_core::TransformKind::Scale, scale);
            MountItem::ViewStyle { id: LABEL, style }
        };

        let [create, frame, _] = create_and_insert(LABEL, 0.0, 0.0, 180.0, 32.0);
        let items = vec![
            MountItem::Create {
                id: ROW,
                kind: ViewKind::View,
            },
            create,
            MountItem::Insert {
                parent: ROW,
                child: LABEL,
                before: None,
            },
            frame,
            scaled(2.0),
            positioned_text_item(&engine, LABEL, "label", 4.0),
            // The surface is 200 points high.
            frame_item(ROW, 0.0, 600.0, 300.0, 32.0),
            MountItem::Insert {
                parent: ROOT_ID,
                child: ROW,
                before: None,
            },
        ];
        submit(&surface, &MountBatch { items }, &mut state);
        let label = mounted_view(&surface, LABEL);
        assert!(!label.has_layer());
        let one = |item| MountBatch { items: vec![item] };
        submit(&surface, &one(scaled(1.0)), &mut state);
        assert!(!label.has_layer());

        submit(
            &surface,
            &one(frame_item(ROW, 0.0, 40.0, 300.0, 32.0)),
            &mut state,
        );
        assert!(label.has_layer(), "it shows");
        let plain = label.shown_layer().unwrap().contentsScale();
        submit(&surface, &one(scaled(2.0)), &mut state);
        // Densities go in steps, up to the next.
        assert!(label.shown_layer().unwrap().contentsScale() >= plain * 2.0);
    }

    /// Texts moved to another row, or made views, before they had a layer.
    #[test]
    fn a_text_with_no_layer_moves_and_becomes_a_view() {
        let _guard = detached_views_lock();
        const ROWS: [u32; 2] = [771, 772];
        const TEXTS: [u32; 3] = [773, 774, 775];
        const BOX: u32 = 776;
        let engine = CoreTextEngine::default();
        let surface = mounted_surface();
        let mut state = State::default();
        let insert = |parent, child, before| MountItem::Insert {
            parent,
            child,
            before,
        };

        let mut items = Vec::new();
        // The surface is 200 points high.
        for (row, y) in ROWS.into_iter().zip([500.0, 540.0]) {
            let [_, frame, insert] = create_and_insert(row, 0.0, y, 300.0, 32.0);
            let kind = ViewKind::View;
            items.extend([MountItem::Create { id: row, kind }, frame, insert]);
        }
        for (i, id) in TEXTS.into_iter().enumerate() {
            let [create, frame, _] = create_and_insert(id, i as f32 * 90.0, 6.0, 80.0, 20.0);
            let row = ROWS[usize::from(i == 2)];
            items.extend([create, insert(row, id, None), frame]);
            items.push(positioned_text_item(&engine, id, "cell", 4.0));
        }
        submit(&surface, &MountBatch { items }, &mut state);
        let texts = TEXTS.map(|id| mounted_view(&surface, id));
        assert!(texts.iter().all(|t| t.is_leaf_layer() && !t.has_layer()));

        // The first goes after the last; what is left gets a view beside it.
        let mut items = vec![
            MountItem::Remove { id: TEXTS[0] },
            insert(ROWS[1], TEXTS[0], None),
        ];
        let kind = ViewKind::View;
        items.push(MountItem::Create { id: BOX, kind });
        items.push(frame_item(BOX, 200.0, 0.0, 20.0, 20.0));
        items.push(insert(ROWS[0], BOX, None));
        for (row, y) in ROWS.into_iter().zip([0.0, 40.0]) {
            items.push(frame_item(row, 0.0, y, 300.0, 32.0));
        }
        submit(&surface, &MountBatch { items }, &mut state);
        let [moved, alone, last] = texts.each_ref().map(|t| t.shown_layer().unwrap());
        assert!(texts.iter().all(|t| !t.is_stale()), "all show");
        let host = last.superlayer().expect("in the second row's layer");
        // SAFETY: a test-thread read of the layer tree.
        let order: Vec<_> = unsafe { host.sublayers() }
            .expect("the texts")
            .iter()
            .filter(|l| *l == last || *l == moved)
            .collect();
        assert_eq!(order, [last, moved], "in the order they went in");
        assert_ne!(alone.superlayer(), Some(host));
        assert!(alone.superlayer().is_some());
    }

    /// A leaf text emptied at a zero frame (a `display: none` panel) and
    /// given its frame back draws on its own surface: what Core Animation
    /// shows of that picture is all of it, not the place its text had in
    /// the atlas it was first shown from.
    #[test]
    fn an_emptied_leaf_text_draws_its_whole_picture_again() {
        let _guard = detached_views_lock();
        const LABEL: u32 = 721;
        const SIBLING: u32 = 722;
        let engine = CoreTextEngine::default();
        let surface = mounted_surface();
        let mut state = State::default();

        let mut items = Vec::new();
        items.extend(create_and_insert(LABEL, 0.0, 0.0, 180.0, 32.0));
        items.extend(create_and_insert(SIBLING, 0.0, 44.0, 180.0, 32.0));
        items.push(positioned_text_item(&engine, LABEL, "old left", 4.0));
        items.push(positioned_text_item(&engine, SIBLING, "old beside", 4.0));
        submit(&surface, &MountBatch { items }, &mut state);
        let label = mounted_view(&surface, LABEL);
        let label_layer = label.shown_layer().expect("a text layer");
        assert!(label.is_leaf_layer(), "the label is a leaf");
        assert_ne!(
            label_layer.contentsRect(),
            crate::text::UNIT_RECT,
            "the label shows its place in a shared atlas"
        );

        // Emptied, as a panel hidden with `display: none` empties its
        // leaves: a zero frame, and redrawn on its own surface when the
        // frame comes back, with no new text (and no raster) to show.
        submit(
            &surface,
            &MountBatch {
                items: vec![frame_item(LABEL, 0.0, 0.0, 0.0, 0.0)],
            },
            &mut state,
        );
        assert_eq!(
            label_layer.contentsRect(),
            crate::text::UNIT_RECT,
            "an emptied leaf keeps no atlas place"
        );
        submit(
            &surface,
            &MountBatch {
                items: vec![frame_item(LABEL, 0.0, 0.0, 180.0, 32.0)],
            },
            &mut state,
        );
        label_layer.displayIfNeeded();
        assert_eq!(
            label_layer.contentsRect(),
            crate::text::UNIT_RECT,
            "drawn on its own surface, the layer shows all of its picture"
        );
        let shown = layer_pixels(&label_layer);
        assert!(
            alpha_before(&shown, 70),
            "the text is drawn again at the left"
        );
    }

    /// A text drawn tall while narrow and then reflowed shorter above a scroll
    /// viewport becomes stale out of sight. Its old `kCAGravityBottomLeft`
    /// bitmap must be cleared rather than protruding below its shrunken bounds
    /// into the visible viewport; scrolling back must draw the new wide text
    /// immediately.
    #[test]
    fn offscreen_stale_text_shrinking_vertically_does_not_overflow_into_viewport() {
        let _guard = detached_views_lock();
        const SCROLL: u32 = 731;
        const COLUMN: u32 = 732;
        const ABOVE: u32 = 733;
        const COPY: &str = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu";
        let engine = CoreTextEngine::default();
        let surface = mounted_surface();
        let mut state = State::default();

        let (narrow_item, narrow_size) = wrapped_text_item(&engine, ABOVE, COPY, 110.0);
        let (wide_item, wide_size) = wrapped_text_item(&engine, ABOVE, COPY, 290.0);
        assert!(
            narrow_size.height.0 >= 110.0 && wide_size.height.0 <= 60.0,
            "narrow height ({}) must clearly exceed wide height ({})",
            narrow_size.height.0,
            wide_size.height.0
        );
        let scroll_top = wide_size.height.0.ceil() + 20.0;
        assert!(
            narrow_size.height.0 > scroll_top + 20.0,
            "narrow text must initially reach into viewport below y={scroll_top}"
        );

        submit(
            &surface,
            &MountBatch {
                items: vec![
                    MountItem::Create {
                        id: SCROLL,
                        kind: ViewKind::Scroll,
                    },
                    frame_item(SCROLL, 0.0, 0.0, 300.0, 200.0),
                    MountItem::Insert {
                        parent: ROOT_ID,
                        child: SCROLL,
                        before: None,
                    },
                    MountItem::ScrollConfig {
                        id: SCROLL,
                        horizontal: false,
                        scrollbar_visible: false,
                        replaced: false,
                        mirrored: false,
                        scroll_value: None,
                        pull_value: None,
                        keyboard_dismiss: Default::default(),
                    },
                    MountItem::ScrollContent {
                        id: SCROLL,
                        size: Size::new(Points(300.0), Points(600.0)),
                    },
                    MountItem::Create {
                        id: COLUMN,
                        kind: ViewKind::View,
                    },
                    frame_item(COLUMN, 0.0, 0.0, 300.0, 600.0),
                    MountItem::Insert {
                        parent: SCROLL,
                        child: COLUMN,
                        before: None,
                    },
                    MountItem::Create {
                        id: ABOVE,
                        kind: ViewKind::Text,
                    },
                    frame_item(ABOVE, 0.0, 0.0, 110.0, narrow_size.height.0),
                    MountItem::Insert {
                        parent: COLUMN,
                        child: ABOVE,
                        before: None,
                    },
                    narrow_item,
                    MountItem::ScrollBy {
                        id: SCROLL,
                        dx: Points(0.0),
                        dy: Points(scroll_top),
                    },
                ],
            },
            &mut state,
        );

        let column = mounted_view(&surface, COLUMN);
        let above = mounted_view(&surface, ABOVE);
        assert!(above.is_leaf_layer(), "plain text under column is a leaf");
        let host_layer = column.ns().layer().expect("column layer");
        let above_layer = content_sublayer(&above);
        assert!(
            layer_contents(&above_layer).is_some(),
            "initially visible narrow text drew into its layer"
        );
        let before = render_at_scroll_offset(&host_layer, 0.0, scroll_top as CGFloat, 300, 200);
        assert!(
            alpha_in_rect(&before, 0, 0, 120, 60),
            "narrow text reaches into the top of the scrolled viewport before widening"
        );

        // Container widens: the paragraph reflows shorter and now ends above `scroll_top`.
        submit(
            &surface,
            &MountBatch {
                items: vec![
                    frame_item(ABOVE, 0.0, 0.0, 290.0, wide_size.height.0),
                    wide_item,
                ],
            },
            &mut state,
        );
        assert!(above.is_stale(), "reflowed text above viewport is stale");
        let after = render_at_scroll_offset(&host_layer, 0.0, scroll_top as CGFloat, 300, 200);
        assert!(
            !alpha_in_rect(&after, 0, 0, 300, 200),
            "old narrow-tall bitmap must not hang down into the scroll viewport"
        );
        assert_eq!(
            layer_contents(&above_layer),
            None,
            "stale offscreen text drops its oversized old bitmap"
        );
        assert_eq!(
            above_layer.contentsRect(),
            crate::text::UNIT_RECT,
            "cleared stale text resets contentsRect to unit rect"
        );

        // Scroll back to top: the text is revisited immediately and paints the wide layout.
        submit(
            &surface,
            &MountBatch {
                items: vec![MountItem::ScrollBy {
                    id: SCROLL,
                    dx: Points(0.0),
                    dy: Points(-scroll_top),
                }],
            },
            &mut state,
        );
        assert!(!above.is_stale(), "scrolling back revisits the text");
        above_layer.displayIfNeeded();
        assert_eq!(above_layer.contentsRect(), crate::text::UNIT_RECT);
        let back = render_at_scroll_offset(&host_layer, 0.0, 0.0, 300, 200);
        let wide_h = wide_size.height.0.ceil() as usize;
        assert!(
            alpha_in_rect(&back, 140, 0, 290, wide_h),
            "wide layout renders across the expanded width on the first visible frame"
        );
        assert!(
            !alpha_in_rect(&back, 0, wide_h + 6, 300, 200),
            "nothing from the old tall bitmap remains below the wide box"
        );
    }

    /// Symmetric horizontal case: a text drawn wide and then reflowed narrower
    /// to the left of a horizontal scroll viewport must not leak its old wide
    /// bitmap rightward into the viewport.
    #[test]
    fn offscreen_stale_text_shrinking_horizontally_does_not_overflow_into_viewport() {
        let _guard = detached_views_lock();
        const SCROLL: u32 = 741;
        const ROW: u32 = 742;
        const LEFT: u32 = 743;
        const COPY: &str = "alpha beta gamma delta epsilon";
        let engine = CoreTextEngine::default();
        let surface = mounted_surface();
        let mut state = State::default();

        let (wide_item, wide_size) = wrapped_text_item(&engine, LEFT, COPY, 260.0);
        let (narrow_item, narrow_size) = wrapped_text_item(&engine, LEFT, COPY, 80.0);
        assert!(
            wide_size.width.0 > 150.0 && narrow_size.width.0 <= 85.0,
            "wide ({}) vs narrow ({})",
            wide_size.width.0,
            narrow_size.width.0
        );
        let scroll_left = 100.0;

        submit(
            &surface,
            &MountBatch {
                items: vec![
                    MountItem::Create {
                        id: SCROLL,
                        kind: ViewKind::Scroll,
                    },
                    frame_item(SCROLL, 0.0, 0.0, 200.0, 160.0),
                    MountItem::Insert {
                        parent: ROOT_ID,
                        child: SCROLL,
                        before: None,
                    },
                    MountItem::ScrollConfig {
                        id: SCROLL,
                        horizontal: true,
                        scrollbar_visible: false,
                        replaced: false,
                        mirrored: false,
                        scroll_value: None,
                        pull_value: None,
                        keyboard_dismiss: Default::default(),
                    },
                    MountItem::ScrollContent {
                        id: SCROLL,
                        size: Size::new(Points(600.0), Points(160.0)),
                    },
                    MountItem::Create {
                        id: ROW,
                        kind: ViewKind::View,
                    },
                    frame_item(ROW, 0.0, 0.0, 600.0, 160.0),
                    MountItem::Insert {
                        parent: SCROLL,
                        child: ROW,
                        before: None,
                    },
                    MountItem::Create {
                        id: LEFT,
                        kind: ViewKind::Text,
                    },
                    frame_item(LEFT, 0.0, 0.0, 260.0, wide_size.height.0),
                    MountItem::Insert {
                        parent: ROW,
                        child: LEFT,
                        before: None,
                    },
                    wide_item,
                    MountItem::ScrollBy {
                        id: SCROLL,
                        dx: Points(scroll_left),
                        dy: Points(0.0),
                    },
                ],
            },
            &mut state,
        );

        let row = mounted_view(&surface, ROW);
        let left = mounted_view(&surface, LEFT);
        let host_layer = row.ns().layer().expect("row layer");
        let left_layer = content_sublayer(&left);
        let before = render_at_scroll_offset(&host_layer, scroll_left as CGFloat, 0.0, 200, 160);
        assert!(
            alpha_in_rect(&before, 0, 0, 140, 40),
            "wide text initially reaches into the horizontally scrolled viewport"
        );

        submit(
            &surface,
            &MountBatch {
                items: vec![
                    frame_item(LEFT, 0.0, 0.0, 80.0, narrow_size.height.0),
                    narrow_item,
                ],
            },
            &mut state,
        );
        assert!(left.is_stale());
        let after = render_at_scroll_offset(&host_layer, scroll_left as CGFloat, 0.0, 200, 160);
        assert!(
            !alpha_in_rect(&after, 0, 0, 200, 160),
            "old wide bitmap must not protrude rightward into the viewport"
        );
        assert_eq!(layer_contents(&left_layer), None);
        assert_eq!(left_layer.contentsRect(), crate::text::UNIT_RECT);

        submit(
            &surface,
            &MountBatch {
                items: vec![MountItem::ScrollBy {
                    id: SCROLL,
                    dx: Points(-scroll_left),
                    dy: Points(0.0),
                }],
            },
            &mut state,
        );
        assert!(!left.is_stale());
        left_layer.displayIfNeeded();
        let back = render_at_scroll_offset(&host_layer, 0.0, 0.0, 200, 160);
        assert!(
            alpha_in_rect(&back, 0, 0, 80, narrow_size.height.0.ceil() as usize),
            "narrow wrapped layout draws on scroll back"
        );
        assert!(
            !alpha_in_rect(&back, 90, 0, 200, 160),
            "nothing from the old wide bitmap remains past the narrow box"
        );
    }

    /// View-backed (non-leaf) texts also leave `masksToBounds` off (#5341).
    /// Their content sublayer must clear stale offscreen bitmaps identically
    /// to leaf texts while preserving `masksToBounds == false`.
    #[test]
    fn offscreen_stale_view_backed_text_clears_outdated_contents() {
        let _guard = detached_views_lock();
        const SCROLL: u32 = 751;
        const ABOVE: u32 = 752;
        const COPY: &str = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu";
        let engine = CoreTextEngine::default();
        let surface = mounted_surface();
        let mut state = State::default();

        let (narrow_item, narrow_size) = wrapped_text_item(&engine, ABOVE, COPY, 110.0);
        let (wide_item, wide_size) = wrapped_text_item(&engine, ABOVE, COPY, 290.0);
        let scroll_top = wide_size.height.0.ceil() + 20.0;

        submit(
            &surface,
            &MountBatch {
                items: vec![
                    MountItem::Create {
                        id: SCROLL,
                        kind: ViewKind::Scroll,
                    },
                    frame_item(SCROLL, 0.0, 0.0, 300.0, 200.0),
                    MountItem::Insert {
                        parent: ROOT_ID,
                        child: SCROLL,
                        before: None,
                    },
                    MountItem::ScrollConfig {
                        id: SCROLL,
                        horizontal: false,
                        scrollbar_visible: false,
                        replaced: false,
                        mirrored: false,
                        scroll_value: None,
                        pull_value: None,
                        keyboard_dismiss: Default::default(),
                    },
                    MountItem::ScrollContent {
                        id: SCROLL,
                        size: Size::new(Points(300.0), Points(600.0)),
                    },
                    MountItem::Create {
                        id: ABOVE,
                        kind: ViewKind::Text,
                    },
                    MountItem::Events {
                        id: ABOVE,
                        events: {
                            let mut events = nsh_core::EventMask::default();
                            events.set(nsh_core::EventKind::Press, true);
                            events
                        },
                    },
                    frame_item(ABOVE, 0.0, 0.0, 110.0, narrow_size.height.0),
                    MountItem::Insert {
                        parent: SCROLL,
                        child: ABOVE,
                        before: None,
                    },
                    narrow_item,
                    MountItem::ScrollBy {
                        id: SCROLL,
                        dx: Points(0.0),
                        dy: Points(scroll_top),
                    },
                ],
            },
            &mut state,
        );

        let above = mounted_view(&surface, ABOVE);
        assert!(!above.is_leaf_layer(), "interactive text is view-backed");
        let view_layer = above.ns().layer().expect("view layer");
        assert!(
            !view_layer.masksToBounds(),
            "non-clipping text view keeps masksToBounds off (#5341)"
        );
        let content_layer = content_sublayer(&above);
        let before = render_at_scroll_offset(&view_layer, 0.0, scroll_top as CGFloat, 300, 200);
        assert!(
            alpha_in_rect(&before, 0, 0, 120, 60),
            "narrow view-backed text initially reaches past scroll_top"
        );

        submit(
            &surface,
            &MountBatch {
                items: vec![
                    frame_item(ABOVE, 0.0, 0.0, 290.0, wide_size.height.0),
                    wide_item,
                ],
            },
            &mut state,
        );
        assert!(above.is_stale());
        let after = render_at_scroll_offset(&view_layer, 0.0, scroll_top as CGFloat, 300, 200);
        assert!(
            !alpha_in_rect(&after, 0, 0, 300, 200),
            "view-backed stale text must not leak old pixels into the viewport"
        );
        assert_eq!(layer_contents(&content_layer), None);
        assert_eq!(content_layer.contentsRect(), crate::text::UNIT_RECT);
        assert!(
            !view_layer.masksToBounds(),
            "fix does not re-enable masksToBounds (#5341)"
        );
    }

    /// A text marked `cut` and resized offscreen via `MountItem::Frame` alone
    /// goes stale through `NshView::content_resized`; it must also clear its
    /// outdated bitmap instead of leaking past the shrunken box.
    #[test]
    fn offscreen_cut_text_resized_by_frame_clears_outdated_contents() {
        let _guard = detached_views_lock();
        const SCROLL: u32 = 761;
        const COLUMN: u32 = 762;
        const ABOVE: u32 = 763;
        const COPY: &str = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu";
        let engine = CoreTextEngine::default();
        let surface = mounted_surface();
        let mut state = State::default();

        let (narrow_item, narrow_size) = wrapped_text_item(&engine, ABOVE, COPY, 110.0);
        // Box slightly shorter than content so `cut` is set after initial draw.
        let initial_h = (narrow_size.height.0 - 10.0).max(100.0);
        let scroll_top = 60.0;

        submit(
            &surface,
            &MountBatch {
                items: vec![
                    MountItem::Create {
                        id: SCROLL,
                        kind: ViewKind::Scroll,
                    },
                    frame_item(SCROLL, 0.0, 0.0, 300.0, 200.0),
                    MountItem::Insert {
                        parent: ROOT_ID,
                        child: SCROLL,
                        before: None,
                    },
                    MountItem::ScrollConfig {
                        id: SCROLL,
                        horizontal: false,
                        scrollbar_visible: false,
                        replaced: false,
                        mirrored: false,
                        scroll_value: None,
                        pull_value: None,
                        keyboard_dismiss: Default::default(),
                    },
                    MountItem::ScrollContent {
                        id: SCROLL,
                        size: Size::new(Points(300.0), Points(600.0)),
                    },
                    MountItem::Create {
                        id: COLUMN,
                        kind: ViewKind::View,
                    },
                    frame_item(COLUMN, 0.0, 0.0, 300.0, 600.0),
                    MountItem::Insert {
                        parent: SCROLL,
                        child: COLUMN,
                        before: None,
                    },
                    MountItem::Create {
                        id: ABOVE,
                        kind: ViewKind::Text,
                    },
                    frame_item(ABOVE, 0.0, 0.0, 110.0, initial_h),
                    MountItem::Insert {
                        parent: COLUMN,
                        child: ABOVE,
                        before: None,
                    },
                    narrow_item,
                    MountItem::ScrollBy {
                        id: SCROLL,
                        dx: Points(0.0),
                        dy: Points(scroll_top),
                    },
                ],
            },
            &mut state,
        );

        let column = mounted_view(&surface, COLUMN);
        let above = mounted_view(&surface, ABOVE);
        assert!(
            above.state().text.as_ref().is_some_and(|t| t.cut.get()),
            "initial draw shorter than content sets cut"
        );
        let host_layer = column.ns().layer().expect("column layer");
        let above_layer = content_sublayer(&above);
        let before = render_at_scroll_offset(&host_layer, 0.0, scroll_top as CGFloat, 300, 200);
        assert!(
            alpha_in_rect(&before, 0, 0, 120, 60),
            "initial cut text reaches past scroll_top"
        );

        // Shrink frame alone above `scroll_top`: triggers `content_resized`.
        submit(
            &surface,
            &MountBatch {
                items: vec![frame_item(ABOVE, 0.0, 0.0, 290.0, 30.0)],
            },
            &mut state,
        );
        assert!(above.is_stale());
        let after = render_at_scroll_offset(&host_layer, 0.0, scroll_top as CGFloat, 300, 200);
        assert!(
            !alpha_in_rect(&after, 0, 0, 300, 200),
            "cut text shrunk offscreen via Frame must not leak old pixels"
        );
        assert_eq!(layer_contents(&above_layer), None);
        assert_eq!(above_layer.contentsRect(), crate::text::UNIT_RECT);
    }

    #[test]
    fn scroll_by_preserves_offscreen_text_culling() {
        let engine = CoreTextEngine::default();
        let mut state = State::default();
        const SCROLL: u32 = 801;
        const VISIBLE: u32 = 802;
        const OFFSCREEN_ABOVE: u32 = 803;

        let setup = MountBatch {
            items: vec![
                MountItem::Create {
                    id: SCROLL,
                    kind: ViewKind::Scroll,
                },
                MountItem::Insert {
                    parent: ROOT_ID,
                    child: SCROLL,
                    before: None,
                },
                frame_item(SCROLL, 0.0, 0.0, 400.0, 300.0),
                MountItem::Create {
                    id: VISIBLE,
                    kind: ViewKind::Text,
                },
                MountItem::Insert {
                    parent: SCROLL,
                    child: VISIBLE,
                    before: None,
                },
                frame_item(VISIBLE, 0.0, 1050.0, 300.0, 40.0),
                MountItem::Create {
                    id: OFFSCREEN_ABOVE,
                    kind: ViewKind::Text,
                },
                MountItem::Insert {
                    parent: SCROLL,
                    child: OFFSCREEN_ABOVE,
                    before: None,
                },
                frame_item(OFFSCREEN_ABOVE, 0.0, 50.0, 300.0, 40.0),
            ],
        };
        let _ = prerender(&setup, 2.0, &mut state);

        // Simulate a live scroll offset of y=500 followed by a prepend anchor
        // ScrollBy(+500) in the same batch that mounts both visible and far-above text.
        state.scrolls.insert(SCROLL, (0.0, 500.0));
        let prepend = MountBatch {
            items: vec![
                MountItem::ScrollBy {
                    id: SCROLL,
                    dx: Points(0.0),
                    dy: Points(500.0),
                },
                positioned_text_item(&engine, VISIBLE, "visible row", 0.0),
                positioned_text_item(&engine, OFFSCREEN_ABOVE, "prepended far above", 0.0),
            ],
        };
        let rasters = prerender(&prepend, 2.0, &mut state);
        assert!(
            rasters.0.contains_key(&VISIBLE),
            "visible text at y=1050 (scroll y=1000) should still prerender"
        );
        assert!(
            !rasters.0.contains_key(&OFFSCREEN_ABOVE),
            "offscreen prepended text at y=50 (scroll y=1000) must stay culled after ScrollBy"
        );
    }

    #[test]
    fn standalone_height_caps_vertical_headroom_at_25_percent() {
        for h in 1..=256 {
            assert_eq!(super::standalone_height(h), stepped(h, ATLAS_STEP));
        }
        for h in 257..=super::MAX_SIDE {
            let sh = super::standalone_height(h);
            let min_h = (h + ATLAS_GAP).min(super::MAX_SIDE);
            assert!(sh >= min_h && sh <= super::MAX_SIDE, "h={h} sh={sh}");
            assert!(
                sh * 4 <= min_h * 5,
                "h={h} min_h={min_h} sh={sh} exceeded 1.25x vertical headroom"
            );
        }
    }

    #[test]
    fn standalone_fit_reuses_within_headroom_and_bounds_streaming_allocs() {
        let pool = Pool::new();
        let sw = stepped(1400, SURFACE_STEP_X);

        // Growing 40 -> 4000 px in 40 px steps (100 steps) allocates far fewer
        // IOSurfaces than linear 32 px stepping (100 allocs).
        let mut shown = None;
        for step in 1..=100 {
            let h = step * 40;
            let (min_h, max_h, alloc_h) = super::standalone_height_range(h);
            let next = pool.take_fit(sw, min_h, max_h, alloc_h).expect("surface");
            assert!(next.height() >= min_h && next.height() <= max_h);
            shown = Some(next);
        }
        let grow_allocs = pool.state.lock().unwrap().allocations;
        assert!(
            grow_allocs <= 45,
            "expected <= 45 IOSurface allocations for 100-step 40..4000 stream, got {grow_allocs}"
        );
        drop(shown);

        // Shrinking or jittering within [min_h, 1.25*min_h] reuses an existing
        // free surface without allocating a new one.
        let before_shrink = pool.state.lock().unwrap().allocations;
        let h = 3400; // alloc_h = 3584, 1.25 * 3402 = 4252 -> reuses free 3584 or 4096
        let (min_h, max_h, alloc_h) = super::standalone_height_range(h);
        let reused = pool
            .take_fit(sw, min_h, max_h, alloc_h)
            .expect("reused surface");
        assert!(reused.height() >= min_h && reused.height() <= max_h);
        assert_eq!(pool.state.lock().unwrap().allocations, before_shrink);
    }

    #[test]
    #[ignore = "streaming IOSurface allocation benchmark"]
    fn bench_streaming_text_pool_allocs() {
        let sw = stepped(1400, SURFACE_STEP_X);
        for &(label, steps, delta) in &[("100x+40px", 100usize, 40usize), ("200x+20px", 200, 20)] {
            let pool_before = Pool::new();
            let mut shown = None;
            for step in 1..=steps {
                let h = step * delta;
                shown = Some(pool_before.take(sw, stepped(h, ATLAS_STEP)).unwrap());
            }
            drop(shown);
            let before_allocs = pool_before.state.lock().unwrap().allocations;
            let before_buckets = pool_before.state.lock().unwrap().sizes.len();

            let pool_after = Pool::new();
            let mut shown = None;
            for step in 1..=steps {
                let h = step * delta;
                let (min_h, max_h, alloc_h) = super::standalone_height_range(h);
                shown = Some(pool_after.take_fit(sw, min_h, max_h, alloc_h).unwrap());
            }
            drop(shown);
            let after_allocs = pool_after.state.lock().unwrap().allocations;
            let after_buckets = pool_after.state.lock().unwrap().sizes.len();
            println!(
                "stream {label} (40..4000px): before allocs={before_allocs} buckets={before_buckets} -> after allocs={after_allocs} buckets={after_buckets}"
            );
        }
    }
}
