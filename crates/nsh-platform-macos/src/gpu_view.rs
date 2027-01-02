//! GPU views: views whose box a renderer of the app's own draws with wgpu
//! ([`nsh_core::gpu`], `MountItem::GpuView`), on the surface's render
//! thread (`nsh_engine::gpu`), shown as the contents of a sublayer under
//! the children.
//!
//! The surface keeps one [`GpuViews`] (made with the first GPU view, which
//! starts the render thread). Its frames go to IOSurfaces
//! ([`GpuViews::show_on_surfaces`]). An isolated change on an idle surface
//! asks for a frame on the main queue. Changes within a frame of the last
//! pass share the display link's frames. A wake just after an empty tick
//! can still draw on that frame. The render thread sets the
//! resulting surface as the layer's contents.
//! Frames without a surface are read back and shown as CGImages. The layer is
//! shaped as a shader's fill ([`crate::decor`]: under the children, inside
//! the rounded corners). A view out of sight (a list row scrolled away, a
//! screen under another) renders nothing until it shows again ([`shown`],
//! from [`crate::mount::Mounter::revisit`]). The renderers' events reach
//! the app as the views' `NativeEvent`s.

use std::{
    cell::{RefCell, RefMut},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use dispatch2::DispatchQueue;
use nsh_core::{
    EventKind, EventPayload, JsonValue, NodeId, animation::AnimatedPropValue, canvas::Damage,
    gpu::GpuSource,
};
use nsh_engine::{gpu::GpuViews, shader::PixelFormat};
use objc2::rc::Retained;
use objc2_quartz_core::CALayer;

use crate::{surface::Surface, view::NshView};

/// What a GPU view shows.
pub(crate) struct GpuState {
    /// Shows the frames: a sublayer of the view's layer, under its
    /// children ([`crate::decor`] shapes it).
    layer: Retained<CALayer>,
}

impl GpuState {
    /// The layer the frames show in.
    pub(crate) fn layer(&self) -> &CALayer {
        &self.layer
    }
}

/// What drives the views. As for shaders, starting the display link for
/// one frame wakes the process about as often as keeping it running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Drive {
    /// Nothing left for the main thread.
    #[default]
    Idle,
    /// The main queue, once the batch that changed the views is done.
    Soon,
    /// The display link: continuing work, a burst, or a link running anyway.
    Link,
}

/// Keep the link through gaps in a burst, as for JS frames.
const LINK_GRACE: u8 = 2;

/// The surface's GPU views, and whether its draw callback runs.
#[derive(Default)]
pub(crate) struct SurfaceGpu {
    views: Option<GpuViews>,
    /// The GPU views, to size them and tell those out of sight.
    shown: Vec<NshView>,
    drive: Drive,
    /// Last pass on either driver. A wake just after the link stops must
    /// wait for the next display frame too.
    last_frame: Option<Instant>,
    /// Empty ticks left before giving up the draw callback.
    grace: u8,
    /// An empty display frame a late change can still use, once.
    empty_tick: Option<Instant>,
    /// A pass is due, so the render thread need not wake the main queue.
    /// An empty tick lets a wake through again ([`finish`]).
    ticking: Arc<AtomicBool>,
}

impl SurfaceGpu {
    fn drive(&mut self, drive: Drive) {
        self.drive = drive;
        self.grace = if drive == Drive::Link { LINK_GRACE } else { 0 };
        self.empty_tick = None;
        self.ticking.store(drive != Drive::Idle, Ordering::SeqCst);
    }

    fn close_tick(&mut self) {
        if self.empty_tick.take().is_some() {
            self.ticking.store(true, Ordering::SeqCst);
        }
    }

    fn views(&mut self, surface_key: u64) -> &mut GpuViews {
        let ticking = &self.ticking;
        // RGBA, as the shaders' frames ([`crate::shader`]).
        self.views.get_or_insert_with(|| {
            let views = GpuViews::new(PixelFormat::Rgba);
            let ticking = Arc::clone(ticking);
            views.on_ready(move || {
                if !ticking.load(Ordering::SeqCst) {
                    ready(surface_key, ticking.clone());
                }
            });
            views
        })
    }
}

/// Mounts `source`'s renderer on `view` (`None`: it draws nothing of its
/// own).
pub(crate) fn set(surface: &Rc<Surface>, view: &NshView, source: Option<GpuSource>) {
    {
        let mut state = view.state_mut();
        let gpu = state.gpu.get_or_insert_with(|| {
            Box::new(GpuState {
                layer: crate::shader::fill_layer(),
            })
        });
        if source.is_none() {
            // SAFETY: clearing the contents.
            crate::surface::quiet(|| unsafe { gpu.layer.setContents(None) });
        }
    }
    {
        let mut gpu = surface.gpu.borrow_mut();
        if !gpu.shown.contains(view) {
            gpu.shown.push(view.clone());
        }
        let on = source.is_some();
        let layer = view.state().gpu.as_ref().map(|g| g.layer.clone());
        let views = gpu.views(surface.key());
        views.set(view.id(), source);
        if on {
            views.show_on_surfaces(view.id(), true);
            if let Some(layer) = layer {
                views.present_on_render_thread(view.id(), Some(presenter(layer)));
            }
        }
    }
    // The decoration shapes the layer and adds it to the view's.
    view.restyle();
    start(surface);
}

/// A layer the render thread sets the contents of.
struct RenderLayer(Retained<CALayer>);

// SAFETY: only `contents` is set from the render thread, inside an explicit
// `CATransaction` of its own (Core Animation's layer properties are thread
// safe within a transaction); the main thread lays the layer out.
unsafe impl Send for RenderLayer {}

impl RenderLayer {
    /// The layer (a method, so closures capture the whole `Send` wrapper).
    fn get(&self) -> &CALayer {
        &self.0
    }
}

/// Shows a view's frames from the render thread, as soon as each is
/// scheduled on the GPU, in a transaction of its own: committed about a
/// millisecond after the main thread's (which laid the view out on the same
/// display frame), so both reach the same composite without the main thread
/// waiting.
fn presenter(layer: Retained<CALayer>) -> nsh_engine::gpu::Presenter {
    let layer = RenderLayer(layer);
    Box::new(move |surface| {
        // The render thread has no pool of its own: what Core Animation
        // autoreleases goes with each commit.
        objc2::rc::autoreleasepool(|_| {
            let contents = surface.map(crate::shader::surface_object);
            objc2_quartz_core::CATransaction::begin();
            objc2_quartz_core::CATransaction::setDisableActions(true);
            // SAFETY: an IOSurface is a valid `contents` object (none clears it).
            unsafe { layer.get().setContents(contents.as_deref()) };
            objc2_quartz_core::CATransaction::commit();
        });
    })
}

/// Whether view `id` is a GPU view.
pub(crate) fn has(surface: &Surface, id: NodeId) -> bool {
    surface
        .gpu
        .borrow()
        .views
        .as_ref()
        .is_some_and(|v| v.has(id))
}

/// Props of `view`'s renderer changed; `false` when it is no GPU view.
pub(crate) fn props(
    surface: &Rc<Surface>,
    view: &NshView,
    props: &[(Arc<str>, Option<JsonValue>)],
) -> bool {
    if view.state().gpu.is_none() {
        return false;
    }
    surface
        .gpu
        .borrow_mut()
        .views(surface.key())
        .set_props(view.id(), props);
    start(surface);
    true
}

/// Takes the bound props that moved for GPU views out of `moved` and
/// hands them to their renderers.
pub(crate) fn animated(surface: &Surface, moved: &mut Vec<(NodeId, Arc<str>, AnimatedPropValue)>) {
    let any = {
        let mut gpu = surface.gpu.borrow_mut();
        let Some(views) = gpu.views.as_mut() else {
            return;
        };
        let before = moved.len();
        moved.retain(|(id, name, value)| {
            if !views.has(*id) {
                return true;
            }
            views.set_animated(*id, name, *value);
            false
        });
        moved.len() != before
    };
    if any && let Some(surface) = Surface::with_key(surface.key()) {
        start(&surface);
    }
}

/// Its size changed: a frame of the new size is rendered.
pub(crate) fn resized(surface: &Rc<Surface>, view: &NshView) {
    if view.state().gpu.is_some() {
        start(surface);
    }
}

/// `view` was deleted: its renderer goes.
pub(crate) fn deleted(surface: &Surface, view: &NshView) {
    if view.state().gpu.is_none() {
        return;
    }
    let mut gpu = surface.gpu.borrow_mut();
    gpu.shown.retain(|v| v != view);
    if let Some(views) = gpu.views.as_mut() {
        views.remove(view.id());
    }
}

/// It can be seen again (after [`crate::mount::Mounter::draw_when_shown`]
/// put it off): renders what it missed.
pub(crate) fn shown(view: &NshView) {
    if view.state().gpu.is_none() {
        return;
    }
    if let Some(surface) = view.surface() {
        start(&surface);
    }
}

/// The app stopped: its views render no more.
pub(crate) fn clear(surface: &Surface) {
    let mut gpu = surface.gpu.borrow_mut();
    gpu.drive(Drive::Idle);
    // A queued pass or draw callback belongs to the old views.
    *gpu = SurfaceGpu::default();
}

/// Sizes the views and, with `sight`, tells those out of sight (shown
/// again through [`shown`]). While mounting, AppKit has not placed them
/// yet and every one would look out of sight.
fn sync(surface: &Surface, sight: bool) {
    let hidden = {
        let mut gpu = surface.gpu.borrow_mut();
        let SurfaceGpu { views, shown, .. } = &mut *gpu;
        let Some(views) = views.as_mut() else {
            return;
        };
        let mut hidden = Vec::new();
        for view in shown.iter() {
            let size = view.state().frame.size;
            views.set_size(
                view.id(),
                size,
                crate::view::backing_scale_of(view.ns()) as f32,
            );
            let out = sight && !view.shown();
            views.set_hidden(view.id(), out);
            if out {
                hidden.push(view.clone());
            }
        }
        hidden
    };
    if !hidden.is_empty()
        && let Ok(mounter) = surface.mounter.try_borrow()
    {
        for view in &hidden {
            mounter.draw_when_shown(view, Damage::All);
        }
    }
}

/// Whether a GPU view in sight waits for a frame while nothing on the
/// display link says so: its pass is queued, or the render thread draws it
/// ([`Drive::Soon`], then [`Drive::Idle`]). On the link the views are one
/// of its frame callbacks, which [`Surface::animating`] counts already.
#[cfg(any(feature = "dev", test))]
pub(crate) fn picture_due(surface: &Surface) -> bool {
    let Ok(gpu) = surface.gpu.try_borrow() else {
        // A nested run loop still holds the views: a pass is under way.
        return true;
    };
    gpu.drive != Drive::Link && gpu.views.as_ref().is_some_and(GpuViews::wants_frame)
}

/// The render thread or an external waker found the views idle.
fn ready(key: u64, ticking: Arc<AtomicBool>) {
    DispatchQueue::main().exec_async(move || {
        let Some(surface) = Surface::with_key(key) else {
            return;
        };
        let Ok(mut gpu) = surface.gpu.try_borrow_mut() else {
            // A nested run loop still holds the views.
            ready(key, ticking);
            return;
        };
        if !Arc::ptr_eq(&gpu.ticking, &ticking) {
            return;
        }
        let events = gpu
            .views
            .as_mut()
            .map(GpuViews::take_view_events)
            .unwrap_or_default();
        drop(gpu);
        send_events(&surface, events);
        start(&surface);
    });
}

fn send_events(surface: &Surface, events: Vec<(NodeId, EventKind, EventPayload)>) {
    for (id, kind, payload) in events {
        surface.event(id, kind, payload);
    }
}

/// An isolated change can render once its batch is done. The display
/// link paces bursts and continuing work.
fn start(surface: &Rc<Surface>) {
    start_with_clock(surface, Instant::now);
}

fn start_with_clock(surface: &Rc<Surface>, now: impl FnOnce() -> Instant) {
    let tick = {
        let gpu = surface.gpu.borrow();
        if gpu.drive == Drive::Link && gpu.empty_tick.is_none() {
            return;
        }
        gpu.empty_tick
    };
    sync(surface, false);
    let mut gpu = surface.gpu.borrow_mut();
    if let Some(tick) = tick {
        if gpu.drive != Drive::Link || gpu.empty_tick != Some(tick) {
            return;
        }
        return catch_up(surface, gpu, tick, now);
    }
    if gpu.drive != Drive::Idle {
        // The pass picks up the change and checks the clock again.
        return;
    }
    let next = next_drive(&gpu, surface);
    gpu.drive(next);
    drop(gpu);
    schedule(surface, next);
}

/// Leave half a frame for the renderer and keep successive passes apart.
fn can_catch_up(
    empty_tick: Option<Instant>,
    last_frame: Option<Instant>,
    now: Instant,
    frame_interval: Duration,
) -> bool {
    let half = frame_interval / 2;
    empty_tick.is_some_and(|tick| now.saturating_duration_since(tick) < half)
        && last_frame.is_none_or(|last| now.saturating_duration_since(last) >= half)
}

fn catch_up(
    surface: &Rc<Surface>,
    mut gpu: RefMut<'_, SurfaceGpu>,
    tick: Instant,
    now: impl FnOnce() -> Instant,
) {
    // An event alone leaves the tick open for a later change.
    if !gpu
        .views
        .as_ref()
        .is_some_and(GpuViews::has_unscheduled_change)
    {
        return;
    }
    gpu.close_tick();
    if can_catch_up(
        Some(tick),
        gpu.last_frame,
        now(),
        surface.display_frame_interval(),
    ) {
        drop(gpu);
        frame(surface);
    }
}

/// Only near-display-rate work (or a renderer needing the clock) refills
/// link grace, so a half-rate stream (for example 60 Hz on a 120 Hz panel)
/// that briefly enters `Drive::Link` leaves it again instead of oscillating
/// on every other tick.
fn keep_grace(
    needs_clock: bool,
    last_frame: Option<Instant>,
    now: Instant,
    frame_interval: Duration,
) -> bool {
    needs_clock
        || last_frame.is_none_or(|last| {
            now.saturating_duration_since(last) < frame_interval + frame_interval / 2
        })
}

fn next_drive(gpu: &SurfaceGpu, surface: &Surface) -> Drive {
    let Some(views) = &gpu.views else {
        return Drive::Idle;
    };
    let on_link = surface.wants_frames();
    // Once on the link, keep it while the render thread takes the frame.
    // In a burst the next change then joins the same callback instead of
    // pausing and restarting the link on every frame.
    let clock = views.needs_clock() || (gpu.drive == Drive::Link && views.wants_frame());
    let changed = !clock && views.has_unscheduled_change();
    // Only a candidate for the main queue needs to look up the screen.
    let interval = if changed && !on_link && gpu.last_frame.is_some() {
        surface.display_frame_interval()
    } else {
        Duration::ZERO
    };
    drive(
        on_link,
        clock,
        changed,
        gpu.last_frame,
        Instant::now(),
        interval,
    )
}

fn drive(
    on_link: bool,
    clock: bool,
    changed: bool,
    last_frame: Option<Instant>,
    now: Instant,
    frame_interval: Duration,
) -> Drive {
    if !clock && !changed {
        Drive::Idle
    } else if clock
        || on_link
        || last_frame.is_some_and(|last| now.saturating_duration_since(last) < frame_interval)
    {
        Drive::Link
    } else {
        Drive::Soon
    }
}

fn schedule(surface: &Rc<Surface>, next: Drive) {
    match next {
        Drive::Idle => {}
        Drive::Soon => soon(surface.key(), surface.gpu.borrow().ticking.clone()),
        Drive::Link => drive_on_link(surface),
    }
}

fn soon(key: u64, ticking: Arc<AtomicBool>) {
    DispatchQueue::main().exec_async(move || {
        let Some(surface) = Surface::with_key(key) else {
            return;
        };
        let Ok(gpu) = surface.gpu.try_borrow_mut() else {
            soon(key, ticking);
            return;
        };
        if gpu.drive != Drive::Soon || !Arc::ptr_eq(&gpu.ticking, &ticking) {
            return;
        }
        drop(gpu);
        pass(&surface, &ticking);
    });
}

/// One pass off the display link. The render thread shows the frame and
/// tells us if it needs another, however long the frame takes.
fn pass(surface: &Rc<Surface>, ticking: &Arc<AtomicBool>) {
    let drew = frame(surface);
    finish_or_continue(surface, ticking, Drive::Soon, drew);
}

/// [`pass`], for unit tests that run no main queue.
#[cfg(test)]
pub(crate) fn pass_for_tests(surface: &Rc<Surface>) {
    let ticking = surface.gpu.borrow().ticking.clone();
    pass(surface, &ticking);
}

/// Renders on every display frame until the views need it no more.
fn drive_on_link(surface: &Rc<Surface>) {
    let ticking = surface.gpu.borrow().ticking.clone();
    surface.add_draw_callback(move |surface, _| {
        let Ok(gpu) = surface.gpu.try_borrow_mut() else {
            return true;
        };
        if gpu.drive != Drive::Link || !Arc::ptr_eq(&gpu.ticking, &ticking) {
            return false;
        }
        drop(gpu);
        let drew = frame(surface);
        finish_or_continue(surface, &ticking, Drive::Link, drew)
    });
}

fn finish_or_continue(
    surface: &Rc<Surface>,
    ticking: &Arc<AtomicBool>,
    drive: Drive,
    drew: bool,
) -> bool {
    {
        let gpu = surface.gpu.borrow();
        // Delivering a frame's events may have stopped the app.
        if !Arc::ptr_eq(&gpu.ticking, ticking) {
            return false;
        }
        if drive == Drive::Link && (drew || next_drive(&gpu, surface) != Drive::Idle) {
            return true;
        }
    }
    let next = finish(
        &surface.gpu,
        |gpu| {
            let events = gpu
                .views
                .as_mut()
                .map(GpuViews::take_view_events)
                .unwrap_or_default();
            (events, next_drive(gpu, surface))
        },
        |next, events, tick| {
            if drive != Drive::Link || next != Drive::Link {
                schedule(surface, next);
            }
            send_events(surface, events);
            let Some(tick) = tick else {
                return;
            };
            let gpu = surface.gpu.borrow_mut();
            if Arc::ptr_eq(&gpu.ticking, ticking) {
                catch_up(surface, gpu, tick, Instant::now);
            }
        },
    );
    drive == Drive::Link && next == Drive::Link
}

/// Let wakes through before looking for work: a racing wake either sees
/// the cleared flag or leaves work for this check. Settle who drives the views
/// before delivering events, which may themselves start another pass.
fn finish<T>(
    gpu: &RefCell<SurfaceGpu>,
    check: impl FnOnce(&mut SurfaceGpu) -> (T, Drive),
    send: impl FnOnce(Drive, T, Option<Instant>),
) -> Drive {
    let (events, next, tick) = {
        let mut gpu = gpu.borrow_mut();
        if gpu.drive == Drive::Link && gpu.grace > 0 {
            gpu.grace -= 1;
            gpu.empty_tick = Some(Instant::now());
            gpu.ticking.store(false, Ordering::SeqCst);
        } else {
            gpu.drive(Drive::Idle);
        }
        let (events, next) = check(&mut gpu);
        // A wake that missed the cleared flag can use this very tick.
        let mut tick = None;
        if next != Drive::Idle {
            tick = gpu.empty_tick;
            gpu.drive(if tick.is_some() { Drive::Link } else { next });
        }
        (events, gpu.drive, tick)
    };
    send(next, events, tick);
    next
}

/// Asks for the frames due, shows those done and reports the events.
fn frame(surface: &Rc<Surface>) -> bool {
    sync(surface, true);
    let mut new = Vec::new();
    let (events, drew) = {
        let mut gpu = surface.gpu.borrow_mut();
        gpu.close_tick();
        let SurfaceGpu {
            views,
            shown,
            last_frame,
            drive,
            grace,
            ..
        } = &mut *gpu;
        let Some(views) = views.as_mut() else {
            return false;
        };
        // A final callback can find that the render thread took the last
        // frame. Only date a pass with work, after syncing size and sight.
        let drew = views.needs_clock() || views.has_unscheduled_change() || views.wants_frame();
        if drew {
            let now = Instant::now();
            let prev = *last_frame;
            let needs_clock = views.needs_clock();
            views.tick(|id| new.push(id));
            *last_frame = Some(now);
            if *drive == Drive::Link {
                let interval = if !needs_clock && prev.is_some() {
                    surface.display_frame_interval()
                } else {
                    Duration::ZERO
                };
                if keep_grace(needs_clock, prev, now, interval) {
                    *grace = LINK_GRACE;
                }
            }
        }
        for id in &new {
            let Some(view) = shown.iter().find(|v| v.id() == *id) else {
                continue;
            };
            let state = view.state();
            let Some(layer) = state.gpu.as_ref().map(|g| &g.layer) else {
                continue;
            };
            if views
                .with_surface(*id, |s| crate::shader::show_surface(layer, s))
                .is_none()
            {
                // No surface (no Metal device): the frame read back.
                views.with_frame(*id, |f| crate::shader::show_pixels(layer, f));
            }
        }
        (views.take_view_events(), drew)
    };
    send_events(surface, events);
    drew
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_drive(gpu: &RefCell<SurfaceGpu>, expected: Drive) {
        let gpu = gpu.borrow();
        assert_eq!(gpu.drive, expected);
        assert_eq!(gpu.ticking.load(Ordering::SeqCst), expected != Drive::Idle);
    }

    const INTERVAL: Duration = Duration::from_nanos(16_666_667);

    #[test]
    fn only_changes_at_least_a_frame_apart_can_skip_the_link() {
        let first = Instant::now();
        for hz in [60.0, 120.0] {
            let interval = Duration::from_secs_f64(1.0 / hz);
            let change = |last, now| drive(false, false, true, last, now, interval);
            assert_eq!(change(None, first), Drive::Soon);
            assert_eq!(
                change(Some(first), first + interval - Duration::from_nanos(1)),
                Drive::Link
            );
            assert_eq!(change(Some(first), first + interval), Drive::Soon);
            assert_eq!(
                change(Some(first), first + Duration::from_millis(33)),
                Drive::Soon
            );

            // The link just drew and stopped. At 1000 wakes/s the next
            // wake is a frame past the first pass, but only 1 ms past this one.
            let linked = first + interval;
            assert_eq!(
                change(Some(linked), linked + Duration::from_millis(1)),
                Drive::Link
            );
        }
    }

    #[test]
    fn discrete_changes_need_no_display_link() {
        let gpu = RefCell::new(SurfaceGpu::default());
        let mut now = Instant::now();
        for hz in [30.0, 60.0] {
            for _ in 0..3 {
                let last = gpu.borrow().last_frame;
                let next = drive(false, false, true, last, now, INTERVAL);
                gpu.borrow_mut().drive(next);
                assert_drive(&gpu, Drive::Soon);
                gpu.borrow_mut().last_frame = Some(now);
                finish(
                    &gpu,
                    |_| ((), Drive::Idle),
                    |next, (), tick| {
                        assert_eq!(next, Drive::Idle);
                        assert_eq!(tick, None);
                    },
                );
                assert_drive(&gpu, Drive::Idle);
                assert_eq!(gpu.borrow().grace, 0);
                assert_eq!(gpu.borrow().empty_tick, None);
                now += Duration::from_secs_f64(1.0 / hz);
            }
        }
    }

    #[test]
    fn only_the_first_half_of_an_empty_frame_can_still_draw() {
        let tick = Instant::now();
        let late = tick + Duration::from_micros(50);
        for hz in [60.0, 120.0] {
            let interval = Duration::from_secs_f64(1.0 / hz);
            let half = interval / 2;
            let ns = Duration::from_nanos(1);
            assert!(!can_catch_up(None, None, late, interval));
            let can = |last, now| can_catch_up(Some(tick), last, now, interval);
            assert!(can(None, tick + half - ns));
            assert!(!can(None, tick + half));
            assert!(!can(None, tick + interval));
            assert!(can(Some(late - half), late));
            assert!(!can(Some(late - half + ns), late));
            assert!(!can(Some(late), late));
        }
        assert!(can_catch_up(
            Some(tick),
            Some(late - Duration::from_micros(8300)),
            late,
            Duration::from_secs_f64(1.0 / 120.0),
        ));
    }

    #[test]
    fn two_empty_ticks_let_a_wake_through_before_the_link_stops() {
        let _appkit = crate::test_appkit::lock();
        let mtm = crate::test_appkit::marker();
        let surface = Surface::detached_for_tests(mtm, nsh_engine::Environment::default());
        surface.gpu.borrow_mut().drive(Drive::Link);
        let ticking = surface.gpu.borrow().ticking.clone();
        for left in [1, 0] {
            assert!(!frame(&surface));
            assert!(finish_or_continue(&surface, &ticking, Drive::Link, false));
            let gpu = surface.gpu.borrow();
            assert_eq!(gpu.drive, Drive::Link);
            assert_eq!(gpu.grace, left);
            assert!(gpu.empty_tick.is_some());
            assert!(!ticking.load(Ordering::SeqCst));
            assert!(!picture_due(&surface));
        }
        assert!(!frame(&surface));
        assert!(!finish_or_continue(&surface, &ticking, Drive::Link, false));
        assert_drive(&surface.gpu, Drive::Idle);
        assert_eq!(surface.gpu.borrow().empty_tick, None);
    }

    #[test]
    fn half_rate_work_does_not_refill_link_grace() {
        let first = Instant::now();
        let ns = Duration::from_nanos(1);
        for hz in [60.0, 120.0] {
            let interval = Duration::from_secs_f64(1.0 / hz);
            let limit = interval + interval / 2;
            assert!(keep_grace(false, None, first, interval));
            assert!(keep_grace(false, Some(first), first + interval, interval));
            assert!(keep_grace(false, Some(first), first + limit - ns, interval));
            assert!(!keep_grace(false, Some(first), first + limit, interval));
            assert!(!keep_grace(
                false,
                Some(first),
                first + interval * 2,
                interval
            ));
            assert!(keep_grace(
                true,
                Some(first),
                first + interval * 2,
                interval
            ));
        }

        // A 60 Hz stream on a 120 Hz panel draws every second tick: without
        // refilling grace on those 2-frame gaps, it leaves `Drive::Link`.
        let interval = Duration::from_secs_f64(1.0 / 120.0);
        let gpu = RefCell::new(SurfaceGpu::default());
        gpu.borrow_mut().drive(Drive::Link);
        let mut now = first;
        gpu.borrow_mut().last_frame = Some(now);
        for expected_grace in [1, 0] {
            now += interval;
            finish(&gpu, |_| ((), Drive::Idle), |_, (), _| {});
            assert_eq!(gpu.borrow().drive, Drive::Link);
            assert_eq!(gpu.borrow().grace, expected_grace);

            now += interval;
            let mut g = gpu.borrow_mut();
            g.close_tick();
            let prev = g.last_frame;
            g.last_frame = Some(now);
            if keep_grace(false, prev, now, interval) {
                g.grace = LINK_GRACE;
            }
            assert_eq!(g.grace, expected_grace);
        }
        finish(&gpu, |_| ((), Drive::Idle), |_, (), _| {});
        assert_drive(&gpu, Drive::Idle);
    }

    #[test]
    fn a_wake_racing_an_empty_tick_can_still_use_it() {
        let gpu = RefCell::new(SurfaceGpu::default());
        gpu.borrow_mut().drive(Drive::Link);
        let ticking = gpu.borrow().ticking.clone();
        let work = AtomicBool::new(false);
        // The wake missed both the pass and the check before finish.
        std::thread::scope(|s| {
            s.spawn(|| {
                work.store(true, Ordering::SeqCst);
                assert!(ticking.load(Ordering::SeqCst));
            });
        });
        finish(
            &gpu,
            |gpu| {
                assert!(!ticking.load(Ordering::SeqCst));
                let now = gpu.empty_tick.unwrap();
                let changed = work.load(Ordering::SeqCst);
                (now, drive(false, false, changed, None, now, INTERVAL))
            },
            |next, now, tick| {
                assert_eq!(next, Drive::Link);
                assert!(can_catch_up(tick, None, now, INTERVAL));
                assert_drive(&gpu, Drive::Link);
                assert_eq!(gpu.borrow().grace, LINK_GRACE);
                assert_eq!(gpu.borrow().empty_tick, None);
            },
        );
    }

    #[cfg(feature = "shader")]
    fn surface_with_empty_tick() -> (Rc<Surface>, Instant) {
        let mtm = crate::test_appkit::marker();
        let surface = Surface::detached_for_tests(mtm, nsh_engine::Environment::default());
        let view = &surface.root;
        view.set_test_top_shown(true);
        {
            let mut gpu = surface.gpu.borrow_mut();
            gpu.drive(Drive::Link);
            gpu.shown.push(view.clone());
            gpu.views(surface.key()).set(view.id(), None);
        }
        let ticking = surface.gpu.borrow().ticking.clone();
        assert!(finish_or_continue(&surface, &ticking, Drive::Link, false));
        let tick = surface.gpu.borrow().empty_tick.unwrap();
        (surface, tick)
    }

    #[cfg(feature = "shader")]
    #[test]
    fn a_start_without_a_change_leaves_the_tick_open() {
        use nsh_core::{Points, Size};

        let _appkit = crate::test_appkit::lock();
        let (surface, tick) = surface_with_empty_tick();
        start_with_clock(&surface, || tick);
        {
            let gpu = surface.gpu.borrow();
            assert_eq!(gpu.empty_tick, Some(tick));
            assert!(!gpu.ticking.load(Ordering::SeqCst));
            assert_eq!(gpu.last_frame, None);
        }

        let view = &surface.root;
        view.state_mut().frame.size = Size::new(Points(2.0), Points(2.0));
        view.place();
        start_with_clock(&surface, || tick + Duration::from_micros(50));
        assert_drive(&surface.gpu, Drive::Link);
        assert_eq!(surface.gpu.borrow().empty_tick, None);
        assert!(surface.gpu.borrow().last_frame.is_some());
    }

    #[cfg(feature = "shader")]
    #[test]
    fn a_late_change_can_use_an_empty_frame_only_once() {
        use nsh_core::{Points, Size};

        let _appkit = crate::test_appkit::lock();
        let (surface, tick) = surface_with_empty_tick();
        let ticking = surface.gpu.borrow().ticking.clone();
        let view = &surface.root;
        view.state_mut().frame.size = Size::new(Points(2.0), Points(2.0));
        view.place();
        start_with_clock(&surface, || tick + Duration::from_micros(50));
        let last = surface.gpu.borrow().last_frame.unwrap();
        assert_drive(&surface.gpu, Drive::Link);
        assert_eq!(surface.gpu.borrow().grace, LINK_GRACE);
        assert_eq!(surface.gpu.borrow().empty_tick, None);

        view.state_mut().frame.size.width = Points(3.0);
        for _ in 0..10 {
            start_with_clock(&surface, || panic!("the frame already drew"));
            assert!(ticking.load(Ordering::SeqCst));
        }
        assert_eq!(surface.gpu.borrow().last_frame, Some(last));
        assert!(frame(&surface));
        assert!(finish_or_continue(&surface, &ticking, Drive::Link, true));
        assert_drive(&surface.gpu, Drive::Link);

        // A change too late for this frame still has the next callback.
        let last = surface.gpu.borrow().last_frame;
        let interval = surface.display_frame_interval();
        surface.gpu.borrow_mut().empty_tick = Some(tick);
        ticking.store(false, Ordering::SeqCst);
        view.state_mut().frame.size.width = Points(4.0);
        start_with_clock(&surface, || tick + interval);
        assert_drive(&surface.gpu, Drive::Link);
        assert_eq!(surface.gpu.borrow().empty_tick, None);
        assert_eq!(surface.gpu.borrow().last_frame, last);
        assert!(frame(&surface));
    }

    #[test]
    fn a_view_needing_the_clock_or_a_running_link_takes_the_link() {
        let now = Instant::now();
        let next = |on_link, clock, changed| drive(on_link, clock, changed, None, now, INTERVAL);
        assert_eq!(next(false, false, false), Drive::Idle);
        assert_eq!(next(true, false, false), Drive::Idle);
        assert_eq!(next(true, false, true), Drive::Link);
        for changed in [false, true] {
            assert_eq!(next(false, true, changed), Drive::Link);
            assert_eq!(next(true, true, changed), Drive::Link);
        }
    }

    #[test]
    fn a_wake_racing_the_stop_is_seen_by_the_final_check() {
        for from in [Drive::Soon, Drive::Link] {
            for next in [Drive::Soon, Drive::Link] {
                let gpu = RefCell::new(SurfaceGpu::default());
                gpu.borrow_mut().drive(from);
                gpu.borrow_mut().grace = 0;
                let now = Instant::now();
                gpu.borrow_mut().last_frame = (next == Drive::Link).then_some(now);
                let ticking = gpu.borrow().ticking.clone();
                finish(
                    &gpu,
                    |gpu| {
                        assert_eq!(gpu.drive, Drive::Idle);
                        // Force the wake between publishing idle and reading
                        // the change or clock request it left.
                        let work = AtomicBool::new(false);
                        std::thread::scope(|s| {
                            s.spawn(|| {
                                work.store(true, Ordering::SeqCst);
                                assert!(!ticking.load(Ordering::SeqCst));
                            });
                        });
                        let work = work.load(Ordering::SeqCst);
                        ((), drive(false, false, work, gpu.last_frame, now, INTERVAL))
                    },
                    |scheduled, (), _| assert_eq!(scheduled, next),
                );
                assert_drive(&gpu, next);
            }
        }
    }

    #[cfg(feature = "shader")]
    #[test]
    fn both_drivers_record_the_last_pass_with_work() {
        use nsh_core::{Points, Size};

        let _appkit = crate::test_appkit::lock();
        let mtm = crate::test_appkit::marker();
        let surface = Surface::detached_for_tests(mtm, nsh_engine::Environment::default());
        frame(&surface);
        assert_eq!(surface.gpu.borrow().last_frame, None);
        surface.gpu.borrow_mut().views(surface.key());
        frame(&surface);
        assert_eq!(surface.gpu.borrow().last_frame, None);

        let view = &surface.root;
        view.set_test_top_shown(true);
        {
            let mut gpu = surface.gpu.borrow_mut();
            gpu.shown.push(view.clone());
            gpu.views(surface.key()).set(view.id(), None);
        }
        for (driver, width) in [(Drive::Soon, 2.0), (Drive::Link, 3.0)] {
            view.state_mut().frame.size = Size::new(Points(width), Points(2.0));
            view.place();
            let before = Instant::now();
            surface.gpu.borrow_mut().drive(driver);
            frame(&surface);
            let last = surface.gpu.borrow().last_frame.unwrap();
            assert!(last >= before);
            assert_eq!(
                drive(false, false, true, Some(last), last, INTERVAL),
                Drive::Link
            );
        }
        let last = surface.gpu.borrow().last_frame;
        surface
            .gpu
            .borrow_mut()
            .views(surface.key())
            .remove(view.id());
        surface.gpu.borrow_mut().shown.clear();
        frame(&surface);
        assert_eq!(surface.gpu.borrow().last_frame, last);
    }

    #[test]
    fn clearing_the_views_stops_either_driver() {
        let _appkit = crate::test_appkit::lock();
        let mtm = crate::test_appkit::marker();
        let surface = Surface::detached_for_tests(mtm, nsh_engine::Environment::default());
        for from in [Drive::Soon, Drive::Link] {
            surface.gpu.borrow_mut().drive(from);
            let now = Instant::now();
            surface.gpu.borrow_mut().last_frame = Some(now);
            if from == Drive::Link {
                let ticking = surface.gpu.borrow().ticking.clone();
                assert!(finish_or_continue(&surface, &ticking, from, false));
                assert!(surface.gpu.borrow().empty_tick.is_some());
            }
            let ticking = surface.gpu.borrow().ticking.clone();
            clear(&surface);
            assert_drive(&surface.gpu, Drive::Idle);
            assert_eq!(surface.gpu.borrow().grace, 0);
            assert_eq!(surface.gpu.borrow().empty_tick, None);
            let last = surface.gpu.borrow().last_frame;
            assert_eq!(last, None);
            assert_eq!(drive(false, false, true, last, now, INTERVAL), Drive::Soon);
            assert!(!ticking.load(Ordering::SeqCst));
            assert!(!finish_or_continue(&surface, &ticking, from, false));
            assert!(!Arc::ptr_eq(&surface.gpu.borrow().ticking, &ticking));
        }
    }

    #[test]
    fn delivering_a_trailing_event_can_start_another_pass() {
        let gpu = RefCell::new(SurfaceGpu::default());
        gpu.borrow_mut().drive(Drive::Link);
        gpu.borrow_mut().grace = 0;
        finish(
            &gpu,
            |_| (Drive::Soon, Drive::Idle),
            |next, change, _| {
                assert_eq!(next, Drive::Idle);
                assert_drive(&gpu, Drive::Idle);
                gpu.borrow_mut().drive(change);
            },
        );
        assert_drive(&gpu, Drive::Soon);
    }
}
