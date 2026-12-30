//! Real-window fast-fling blank-frame benchmark and check for lists.
//!
//! ```sh
//! NSH_LIST_FAST_FLING_BENCH=1 cargo test --release -p nsh-platform-macos \
//!     --test native -- --ignored
//! NSH_LIST_FAST_FLING_CHECK_ONLY=1 cargo test --release -p nsh-platform-macos \
//!     --test native -- --ignored
//! ```
//!
//! The benchmark runs five workloads on real AppKit windows and prints
//! structured metrics and a summary table: a JS chat list with the default
//! tiny estimate, the same chat list with the exact average estimate, the
//! same chat built in Rust, the dense 300-row table of #6022 and a plain
//! 2 000-row one-line list. The JS workloads run when the `js` feature is
//! enabled. Chat workloads run a cold pass (rows not yet
//! measured) and a warm pass (after the same rows were measured).
//!
//! While the trackpad flicks run, the list's live visual scroll offset is
//! sampled every ~8 ms without rasterizing: the container's committed
//! bounds origin less its live `sublayerTransform` translation. On moving
//! samples two vertical blank bands are measured inside the clamped
//! viewport: the largest band not covered by visible cell frames, and the
//! largest band not covered by painted leaf layers (layers showing
//! `contents`, or background-only leaves) inside each cell; empty layout
//! containers and the outer card wrapper never count. A sample is blank
//! when the content band exceeds 64 pt (well above the 12 pt row gap), and
//! severe when it exceeds half the viewport. Each phase samples the
//! performance monitor every ~120 ms so the worst active flick frames are
//! kept before the 120-frame ring fills with idle frames, and reports
//! cumulative travel and the largest single-sample scroll step. The check
//! mode asserts zero blank samples on the chat workloads; the benchmark
//! mode only reports them.
//!
//! The window is ordered in unoccluded with zero alpha, no shadow and
//! click-through so the display link ticks at the panel's refresh rate
//! without covering foreground apps or taking focus.

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use nsh_core::{element::list as element_list, prelude::*};
use nsh_engine::perf::{PerfMonitor, PerfSnapshot};
use nsh_platform_macos as platform;
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{CGEvent, CGEventField, CGScrollEventUnit};
use objc2_quartz_core::CALayer;
use platform::{
    objc2::{
        MainThreadMarker, MainThreadOnly, Message,
        rc::{Retained, autoreleasepool},
    },
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent,
        NSScreen, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize, NSString},
};

const BLANK_THRESHOLD_PT: f64 = 64.0;
const SETTLED_BLANK_LIMIT_PT: f64 = 80.0;
const SAMPLE_INTERVAL: Duration = Duration::from_millis(8);
const PERF_SAMPLE_INTERVAL: Duration = Duration::from_millis(120);

/// The mean measured height of the 100 chat messages in `CHAT_JS` and
/// `ChatScene`: 34 kind-0 rows at 259 pt, 33 kind-1 rows at 552 pt and 33
/// kind-2 rows at 1,088 pt.
#[cfg(feature = "js")]
const CHAT_EXACT_EST_PT: f64 = 629.3;

/// One printed row of measurements.
struct ReportRow {
    scenario: &'static str,
    phase: &'static str,
    metrics: Metrics,
}

/// The worst readings seen across a phase's `PerfMonitor` snapshots.
#[derive(Default, Clone)]
struct PerfWorst {
    frame_p95_ms: f64,
    frame_max_ms: f64,
    core_p95_ms: f64,
    core_max_ms: f64,
    js_p95_ms: f64,
    js_max_ms: f64,
    hz: Option<f32>,
}

impl PerfWorst {
    fn record(&mut self, snapshot: &PerfSnapshot) {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        self.frame_p95_ms = self.frame_p95_ms.max(ms(snapshot.frame.p95));
        self.frame_max_ms = self.frame_max_ms.max(ms(snapshot.frame.max));
        self.core_p95_ms = self.core_p95_ms.max(ms(snapshot.layout.p95));
        self.core_max_ms = self.core_max_ms.max(ms(snapshot.layout.max));
        self.js_p95_ms = self.js_p95_ms.max(ms(snapshot.js.p95));
        self.js_max_ms = self.js_max_ms.max(ms(snapshot.js.max));
        if snapshot.refresh_rate.is_some() {
            self.hz = snapshot.refresh_rate;
        }
    }
}

/// Measurements over one phase (cold/warm pass, or steady+fling for the
/// controls). Perf fields take the worst snapshot sampled during the phase
/// because the monitor keeps only the last 120 frames.
#[derive(Default)]
struct Metrics {
    moving_frames: usize,
    blank_frames: usize,
    severe_blank_frames: usize,
    max_cell_blank_pt: f64,
    max_content_blank_pt: f64,
    longest_blank_streak_ms: f64,
    travel_pt: f64,
    max_step_pt: f64,
    peak_layers: usize,
    perf: PerfWorst,
}

impl Metrics {
    fn finish(&mut self, stats: &SampleStats) {
        self.moving_frames = stats.moving_frames;
        self.blank_frames = stats.blank_frames;
        self.severe_blank_frames = stats.severe_blank_frames;
        self.max_cell_blank_pt = stats.max_cell_blank_pt;
        self.max_content_blank_pt = stats.max_content_blank_pt;
        self.longest_blank_streak_ms = stats.longest_blank_streak_ms;
        self.travel_pt = stats.travel_pt;
        self.max_step_pt = stats.max_step_pt;
        self.peak_layers = stats.peak_layers;
        self.perf = stats.perf.clone();
    }
}

/// Live blank-band sampler over one phase.
struct SampleStats {
    prev_scroll_y: Option<f64>,
    last_sample: Option<Instant>,
    last_perf: Option<Instant>,
    moving_frames: usize,
    blank_frames: usize,
    severe_blank_frames: usize,
    max_cell_blank_pt: f64,
    max_content_blank_pt: f64,
    longest_blank_streak_ms: f64,
    streak_start: Option<Instant>,
    last_blank_at: Option<Instant>,
    travel_pt: f64,
    max_step_pt: f64,
    peak_layers: usize,
    perf: PerfWorst,
}

impl SampleStats {
    fn new(scroll_y: f64) -> SampleStats {
        SampleStats {
            prev_scroll_y: Some(scroll_y),
            last_sample: None,
            last_perf: Some(Instant::now()),
            moving_frames: 0,
            blank_frames: 0,
            severe_blank_frames: 0,
            max_cell_blank_pt: 0.0,
            max_content_blank_pt: 0.0,
            longest_blank_streak_ms: 0.0,
            streak_start: None,
            last_blank_at: None,
            travel_pt: 0.0,
            max_step_pt: 0.0,
            peak_layers: 0,
            perf: PerfWorst::default(),
        }
    }

    fn maybe_sample(&mut self, scene: &Scene, now: Instant) {
        let due = self
            .last_sample
            .is_none_or(|last| now.duration_since(last) >= SAMPLE_INTERVAL);
        if !due {
            return;
        }
        self.last_sample = Some(now);
        self.sample(scene, now);
    }

    fn sample(&mut self, scene: &Scene, now: Instant) {
        let scroll_y = scene.scroll_y();
        let prev = self.prev_scroll_y.unwrap_or(scroll_y);
        let delta = (scroll_y - prev).abs();
        self.prev_scroll_y = Some(scroll_y);
        self.travel_pt += delta;
        self.max_step_pt = self.max_step_pt.max(delta);

        // The monitor's frame ring holds only the last 120 frames and its
        // commit window is time-based: sample while the flick moves so the
        // worst active frames stay in the rings, plus the short tails after
        // each flick before idle frames replace them.
        if self
            .last_perf
            .is_none_or(|last| now.duration_since(last) >= PERF_SAMPLE_INTERVAL)
        {
            self.last_perf = Some(now);
            self.perf.record(&scene.monitor.snapshot());
        }

        if delta <= 1.0 {
            // Movement stopped (or is below a point): a blank streak ended.
            if self
                .last_blank_at
                .is_none_or(|at| now.duration_since(at) > Duration::from_millis(40))
            {
                self.streak_start = None;
                self.last_blank_at = None;
            }
            return;
        }
        self.moving_frames += 1;
        let layers = scene
            .window
            .contentView()
            .and_then(|view| view.layer())
            .map_or(1, |layer| count_layers(&layer));
        self.peak_layers = self.peak_layers.max(layers);

        let (cell_blank, content_blank) = blank_bands(scene, scroll_y);
        self.max_cell_blank_pt = self.max_cell_blank_pt.max(cell_blank);
        self.max_content_blank_pt = self.max_content_blank_pt.max(content_blank);
        if content_blank > BLANK_THRESHOLD_PT {
            self.blank_frames += 1;
            if content_blank > scene.viewport_h * 0.5 {
                self.severe_blank_frames += 1;
            }
            let continuing = self
                .last_blank_at
                .is_some_and(|at| now.duration_since(at) <= Duration::from_millis(40));
            if !continuing {
                self.streak_start = Some(now);
            }
            self.last_blank_at = Some(now);
            if let Some(start) = self.streak_start {
                let ms = now.duration_since(start).as_secs_f64() * 1000.0 + 8.0;
                self.longest_blank_streak_ms = self.longest_blank_streak_ms.max(ms);
            }
        } else {
            self.streak_start = None;
            self.last_blank_at = None;
        }
    }
}

/// A live list scene: window, app view, mounted list and its scroll
/// container.
struct Scene {
    window: Retained<NSWindow>,
    surface: Rc<platform::AppView>,
    container: Retained<NSView>,
    monitor: std::sync::Arc<PerfMonitor>,
    hit: Retained<NSView>,
    at: (f64, f64),
    viewport_h: f64,
}

impl Drop for Scene {
    fn drop(&mut self) {
        self.surface.stop();
        self.window.close();
    }
}

impl Scene {
    fn scroll_y(&self) -> f64 {
        // Same as `draw_on_show::scroll_offset_y`: the committed bounds
        // origin less the live layer scroll translation.
        let bounds_y = self.container.bounds().origin.y;
        let shift_y = self
            .container
            .layer()
            .map_or(0.0, |layer| layer.sublayerTransform().m42);
        bounds_y - shift_y
    }
}

fn find(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|value| value.to_string() == id)
    {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|child| find(&child, id))
}

/// The list's scroll container: its subview whose class is not
/// `NshScrollOverlay`.
fn scroll_container(list: &NSView) -> Option<Retained<NSView>> {
    list.subviews()
        .iter()
        .find(|view| view.class().name().to_str() != Ok("NshScrollOverlay"))
        .map(|view| view.retain())
}

fn pump(ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        autoreleasepool(|_| {
            NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.004));
        });
    }
}

fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < end, "{what} never happened");
        pump(5);
    }
}

fn hit_view(content: &NSView, at: (f64, f64)) -> Retained<NSView> {
    let point = NSPoint::new(at.0, at.1);
    // SAFETY: a superview's point, as `hitTest:` takes.
    let outer = unsafe { content.superview() };
    let point = outer.map_or(point, |o| o.convertPoint_fromView(point, None));
    content.hitTest(point).unwrap_or_else(|| content.retain())
}

/// Opens a window for `app`, orders it in unoccluded and invisible, and
/// waits for the list mounting and its scroll position settling.
fn open_scene(
    mtm: MainThreadMarker,
    app: platform::App,
    width: f64,
    height: f64,
    settle_bottom: bool,
) -> Scene {
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(200.0, 160.0), NSSize::new(width, height)),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str("NSH list fast fling"));
    window.setIgnoresMouseEvents(true);
    let surface: Rc<platform::AppView> = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (width as i32, height as i32),
            fps: true,
            ..Default::default()
        },
    );
    let root = surface.view();
    window.setContentView(Some(&root));
    surface.load(app);
    crate::test_window::show_invisible(&window);
    surface.set_fps_mode(FpsMode::Hidden);
    let list = until("the list mounting", || {
        find(&root, "list").filter(|list| list.frame().size.width > 0.0)
    });
    let container = until("the list's scroll container", || scroll_container(&list));

    // Wait for the first cells and for the scroll offset to stop moving
    // (initialScrollAtEnd measures and pins the bottom rows).
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut last_y = live_scroll_y(&container);
    let mut stable_since = Instant::now();
    let mut had_children = false;
    while Instant::now() < deadline {
        pump(16);
        if container.subviews().count() > 0 {
            had_children = true;
        }
        let y = live_scroll_y(&container);
        if !had_children || (y - last_y).abs() > 0.05 {
            last_y = y;
            stable_since = Instant::now();
        } else if stable_since.elapsed() >= Duration::from_millis(400) {
            break;
        }
    }
    if settle_bottom {
        let y = live_scroll_y(&container);
        assert!(
            y > 1.0,
            "the chat list should open at its end (scroll position {y})"
        );
    }
    pump(200);
    let at = (width * 0.5, height * 0.5);
    let hit = hit_view(&root, at);
    let monitor = surface
        .perf_monitor()
        .expect("the performance monitor should be enabled");
    Scene {
        window,
        surface,
        container,
        monitor,
        hit,
        at,
        viewport_h: height,
    }
}

/// Checks that a settled window is fully painted: no leaf coverage band
/// taller than the limit may remain once the list has settled, proving
/// `blank_bands` has no false positive on a complete screen.
fn check_settled(scene: &Scene, name: &str) {
    let (cell_blank, content_blank) = blank_bands(scene, scene.scroll_y());
    println!(
        "list_fast_fling scenario={name} settled_cell_blank_pt={cell_blank:.1} settled_blank_pt={content_blank:.1}"
    );
    assert!(
        content_blank <= SETTLED_BLANK_LIMIT_PT,
        "{name}: a settled screen leaves {content_blank:.1} pt unpainted (cell blank {cell_blank:.1} pt)"
    );
}

fn live_scroll_y(container: &NSView) -> f64 {
    let bounds_y = container.bounds().origin.y;
    let shift_y = container
        .layer()
        .map_or(0.0, |layer| layer.sublayerTransform().m42);
    bounds_y - shift_y
}

fn pump_sampled(scene: &Scene, stats: &mut SampleStats, ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        let now = Instant::now();
        let slice = (deadline - now)
            .min(Duration::from_millis(4))
            .max(Duration::from_millis(1));
        autoreleasepool(|_| {
            NSRunLoop::currentRunLoop()
                .runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(slice.as_secs_f64()));
        });
        stats.maybe_sample(scene, Instant::now());
    }
    stats.maybe_sample(scene, Instant::now());
}

/// A trackpad scroll of `dy` points (content up) in gesture `phase` and
/// momentum `momentum`, stamped now.
fn wheel(
    window: &NSWindow,
    at: (f64, f64),
    dy: i32,
    phase: i64,
    momentum: i64,
) -> Retained<NSEvent> {
    let event =
        CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, -dy, 0, 0).unwrap();
    // A window-less event's `locationInWindow` is its screen point (y up
    // from the primary display's bottom): place it at the window point.
    let main_height = NSScreen::screens(MainThreadMarker::from(window))
        .firstObject()
        .map_or(0.0, |screen| screen.frame().size.height);
    CGEvent::set_location(Some(&event), CGPoint::new(at.0, main_height - at.1));
    if phase != 0 {
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::ScrollWheelEventScrollPhase,
            phase,
        );
    }
    if momentum != 0 {
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::ScrollWheelEventMomentumPhase,
            momentum,
        );
    }
    let now = NSProcessInfo::processInfo().systemUptime();
    CGEvent::set_timestamp(Some(&event), (now * 1e9) as u64);
    NSEvent::eventWithCGEvent(&event).unwrap()
}

/// Sends a finger event through the window (as AppKit does) or a momentum
/// event to the surface's root view, then pumps and samples ~`ms`.
fn send_wheel(scene: &Scene, stats: &mut SampleStats, dy: i32, phase: i64, momentum: i64, ms: u64) {
    let event = wheel(&scene.window, scene.at, dy, phase, momentum);
    if event.momentumPhase().is_empty() {
        scene.window.sendEvent(&event);
    } else {
        scene.hit.scrollWheel(&event);
    }
    pump_sampled(scene, stats, ms);
}

/// A fast trackpad flick in `dir` (-1: towards the start/up, +1: towards
/// the end/down): 6 finger events of `step` points every ~8 ms, then the
/// system's momentum events on the same 8 ms cadence until the coast ends.
fn fast_flick(scene: &Scene, stats: &mut SampleStats, dir: i32, step: i32) {
    let dy = dir * step;
    send_wheel(scene, stats, 0, 1, 0, 8);
    for _ in 0..6 {
        send_wheel(scene, stats, dy, 2, 0, 8);
    }
    send_wheel(scene, stats, 0, 4, 0, 8);
    send_wheel(scene, stats, dy, 0, 1, 8);
    let mut last_y = scene.scroll_y();
    let mut still_ms = 0u32;
    for i in 0..280 {
        send_wheel(scene, stats, dy, 0, 2, 8);
        let y = scene.scroll_y();
        if (y - last_y).abs() < 0.05 {
            still_ms += 8;
        } else {
            still_ms = 0;
        }
        last_y = y;
        if i >= 8 && still_ms >= 96 {
            break;
        }
    }
    send_wheel(scene, stats, 0, 0, 3, 8);
    pump_sampled(scene, stats, 120);
}

/// Scrolls a chat list back to its bottom without sampling (rows already
/// traversed stay measured), so the warm pass starts at the same place as
/// the cold pass.
fn scroll_to_bottom(scene: &Scene) {
    for _ in 0..80 {
        let y = scene.scroll_y();
        let content_h = content_extent(&scene.container, scene.viewport_h);
        let max = (content_h - scene.viewport_h).max(0.0);
        if y >= max - 2.0 {
            break;
        }
        let start = wheel(&scene.window, scene.at, 0, 1, 0);
        scene.window.sendEvent(&start);
        pump(4);
        for _ in 0..8 {
            let event = wheel(&scene.window, scene.at, 160, 2, 0);
            scene.window.sendEvent(&event);
            pump(4);
        }
        let end = wheel(&scene.window, scene.at, 0, 4, 0);
        scene.window.sendEvent(&end);
        pump(40);
    }
    pump(400);
    let y = scene.scroll_y();
    let content_h = content_extent(&scene.container, scene.viewport_h);
    let max = (content_h - scene.viewport_h).max(0.0);
    assert!(
        y >= max - 2.0,
        "the chat list should scroll back to its end (scroll position {y}, end {max})"
    );
}

fn content_extent(container: &NSView, viewport_h: f64) -> f64 {
    let mut content_h = 0.0f64;
    for view in container.subviews().iter() {
        let frame = view.frame();
        if frame.size.width <= 0.0
            || frame.size.height <= 0.0
            || !frame.origin.y.is_finite()
            || frame.origin.y < -1000.0
        {
            continue;
        }
        content_h = content_h.max(frame.origin.y + frame.size.height);
    }
    if content_h <= 0.0 {
        viewport_h
    } else {
        content_h
    }
}

fn count_layers(layer: &CALayer) -> usize {
    let mut count = 1;
    // SAFETY: a main-thread read of the layer's sublayers.
    if let Some(sublayers) = unsafe { layer.sublayers() } {
        for child in sublayers.iter() {
            count += count_layers(&child);
        }
    }
    count
}

fn layer_visible(layer: &CALayer) -> bool {
    !layer.isHidden() && layer.opacity() > 0.0
}

fn view_visible(view: &NSView) -> bool {
    if view.isHidden() || view.alphaValue() <= 0.0 {
        return false;
    }
    match view.layer() {
        Some(layer) => layer_visible(&layer),
        None => true,
    }
}

struct LayerRect {
    y: f64,
    w: f64,
    h: f64,
    depth: usize,
    has_bg: bool,
    has_children: bool,
    has_contents: bool,
}

/// Collects visible sublayers of `layer` in content coordinates (adding
/// each frame origin to its parent's absolute origin). `depth` counts
/// layers below the scroll container: cell layers are 1, their children 2.
fn collect_layers(layer: &CALayer, parent_y: f64, depth: usize, out: &mut Vec<LayerRect>) {
    if !layer_visible(layer) {
        return;
    }
    let frame = layer.frame();
    let (w, h) = (frame.size.width, frame.size.height);
    let abs_y = parent_y + frame.origin.y;
    // SAFETY: a main-thread read of the layer's sublayers.
    let children = unsafe { layer.sublayers() };
    let has_children = children.as_ref().is_some_and(|s| s.count() > 0);
    if w > 0.0 && h > 0.0 && abs_y.is_finite() {
        // SAFETY: a main-thread read of the layer's contents.
        let has_contents = unsafe { layer.contents() }.is_some();
        out.push(LayerRect {
            y: abs_y,
            w,
            h,
            depth,
            has_bg: layer.backgroundColor().is_some(),
            has_children,
            has_contents,
        });
    }
    if let Some(children) = children {
        for child in children.iter() {
            collect_layers(&child, abs_y, depth + 1, out);
        }
    }
}

fn largest_gap(view_top: f64, view_bottom: f64, intervals: &[(f64, f64)]) -> f64 {
    if view_bottom <= view_top {
        return 0.0;
    }
    let mut clipped: Vec<(f64, f64)> = intervals
        .iter()
        .filter_map(|&(start, end)| {
            let lo = start.max(view_top);
            let hi = end.min(view_bottom);
            (hi > lo).then_some((lo, hi))
        })
        .collect();
    clipped.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cursor = view_top;
    let mut gap = 0.0f64;
    for (lo, hi) in clipped {
        if lo > cursor {
            gap = gap.max(lo - cursor);
        }
        if hi > cursor {
            cursor = hi;
        }
    }
    gap.max(view_bottom - cursor)
}

/// Computes (cell_blank_pt, content_blank_pt) for the live viewport at
/// `scroll_y`.
fn blank_bands(scene: &Scene, scroll_y: f64) -> (f64, f64) {
    let subviews = scene.container.subviews();
    let mut content_h = 0.0f64;
    let mut cells: Vec<(f64, f64, Retained<NSView>)> = Vec::new();
    for view in subviews.iter() {
        let frame = view.frame();
        let (w, h) = (frame.size.width, frame.size.height);
        if w <= 0.0 || h <= 0.0 || !frame.origin.y.is_finite() || frame.origin.y < -1000.0 {
            continue;
        }
        let top = frame.origin.y;
        let bottom = top + h;
        content_h = content_h.max(bottom);
        if view_visible(&view) {
            cells.push((top, bottom, view.retain()));
        }
    }
    if content_h <= 0.0 {
        content_h = scene.viewport_h;
    }
    let view_top = scroll_y.clamp(0.0, content_h);
    let view_bottom = (scroll_y + scene.viewport_h).clamp(0.0, content_h);
    let (view_top, view_bottom) = if view_bottom < view_top {
        (view_top, view_top)
    } else {
        (view_top, view_bottom)
    };
    if view_bottom - view_top <= 1.0 {
        return (0.0, 0.0);
    }

    let cell_intervals: Vec<(f64, f64)> = cells
        .iter()
        .map(|&(top, bottom, _)| (top, bottom))
        .collect();
    let cell_blank = largest_gap(view_top, view_bottom, &cell_intervals);

    let mut content_intervals: Vec<(f64, f64)> = Vec::new();
    for (_, _, cell) in &cells {
        let frame = cell.frame();
        let cell_top = frame.origin.y;
        let cell_bottom = cell_top + frame.size.height;
        if cell_bottom <= view_top || cell_top >= view_bottom {
            continue;
        }
        let (cell_w, cell_h) = (frame.size.width, frame.size.height);
        let mut layers: Vec<LayerRect> = Vec::new();
        if let Some(layer) = cell.layer()
            && layer_visible(&layer)
        {
            // SAFETY: a main-thread read of the cell layer's sublayers.
            if let Some(children) = unsafe { layer.sublayers() } {
                for child in children.iter() {
                    collect_layers(&child, cell_top, 2, &mut layers);
                }
            }
        }
        for rect in &layers {
            // Skip the cell's outer card wrapper: the full-size first-depth
            // layer holding the card background or the inner content. Its
            // background alone must not mask missing inner blocks.
            let outer_wrapper =
                rect.depth == 2 && rect.h >= cell_h * 0.85 && rect.w >= cell_w * 0.85;
            if outer_wrapper {
                continue;
            }
            // Only painted visual leaves cover space: a layer showing a
            // picture (`contents`) or a leaf with a background. Empty
            // containers and transparent layout views never mask missing
            // text or pills.
            let paints = rect.has_contents || (!rect.has_children && rect.has_bg);
            if !paints {
                continue;
            }
            content_intervals.push((rect.y, rect.y + rect.h));
        }
    }
    let content_blank = largest_gap(view_top, view_bottom, &content_intervals);
    (cell_blank, content_blank)
}

// --- Scenarios -------------------------------------------------------------

#[cfg(feature = "js")]
const CHAT_JS: &str = r##"
import { mount } from "nsh";
import { list, element, prop, append, insert, text } from "nsh:rt";

function mkView(parent, style) {
  const v = element("view");
  prop(v, "style", style);
  if (parent) append(parent, v);
  return v;
}
function mkText(parent, value, style) {
  const t = element("text");
  prop(t, "style", style);
  insert(t, value);
  if (parent) append(parent, t);
  return t;
}
function chatHeader(parent, i) {
  const row = mkView(parent, { width: "100%", height: 32, flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 8, borderRadius: 8, backgroundColor: "#ffffff" });
  const avatar = mkView(row, { width: 24, height: 24, borderRadius: 12, backgroundColor: "#cbd5e1", flexDirection: "column", alignItems: "center", justifyContent: "center" });
  mkText(avatar, String.fromCharCode(65 + (i % 26)), { fontSize: 11, color: "#334155" });
  mkView(row, { width: 8, height: 8, borderRadius: 4, backgroundColor: "#94a3b8" });
  const meta = mkView(row, { flexDirection: "column", gap: 2 });
  mkText(meta, "Author " + i, { fontSize: 12, color: "#0f172a" });
  mkText(meta, i % 3 === 0 ? "You" : "Assistant", { fontSize: 10, color: "#64748b" });
  mkText(row, "09:41", { fontSize: 10, color: "#64748b" });
  const badge = mkView(row, { height: 18, paddingHorizontal: 6, borderRadius: 9, backgroundColor: "#e2e8f0", flexDirection: "row", alignItems: "center" });
  mkText(badge, i % 3 === 0 ? "sent" : "model", { fontSize: 10, color: "#475569" });
}
function chatHeading(parent, value) {
  const heading = mkView(parent, { width: "100%", paddingHorizontal: 8, paddingVertical: 2, borderRadius: 6, backgroundColor: "#ffffff", flexDirection: "column", flexShrink: 0 });
  mkText(heading, value, { fontSize: 14, lineHeight: 20, fontWeight: 600, color: "#0f172a" });
}
function inlineText(parts) {
  const t = element("text");
  prop(t, "style", { fontSize: 12, lineHeight: 15, color: "#334155" });
  for (const part of parts) {
    if (typeof part === "string") {
      append(t, text(part));
    } else if (part.code !== undefined) {
      const span = element("text");
      prop(span, "style", { fontFamily: "monospace", fontSize: 11, color: "#0f172a", backgroundColor: "#f1f5f9", borderRadius: 4, paddingHorizontal: 3 });
      append(span, text(part.code));
      append(t, span);
    } else if (part.bold !== undefined) {
      const span = element("text");
      prop(span, "style", { fontWeight: 600, color: "#0f172a" });
      append(span, text(part.bold));
      append(t, span);
    }
  }
  return t;
}
function chatProse(parent, parts) {
  const p = mkView(parent, { width: "100%", paddingHorizontal: 8, paddingVertical: 2, borderRadius: 6, backgroundColor: "#ffffff", flexDirection: "column", flexShrink: 0 });
  append(p, inlineText(parts));
}
function chatTags(parent, i) {
  const row = mkView(parent, { width: "100%", height: 24, flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 8, borderRadius: 6, backgroundColor: "#ffffff" });
  for (let t = 0; t < 4; t++) {
    const pill = mkView(row, { height: 20, flexDirection: "row", alignItems: "center", paddingHorizontal: 6, borderRadius: 10, backgroundColor: "#e2e8f0" });
    mkText(pill, "tag" + (t + 1) + "-" + i, { fontSize: 10, color: "#475569" });
  }
}
function chatFooter(parent) {
  const row = mkView(parent, { width: "100%", height: 32, flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 8, borderRadius: 8, backgroundColor: "#ffffff" });
  const labels = ["Copy", "Share", "Save"];
  for (let a = 0; a < 3; a++) {
    const action = mkView(row, { height: 24, flexDirection: "row", alignItems: "center", gap: 4, paddingHorizontal: 8, borderRadius: 8, backgroundColor: "#e2e8f0" });
    mkView(action, { width: 10, height: 10, borderRadius: 5, backgroundColor: "#94a3b8" });
    mkText(action, labels[a], { fontSize: 11, color: "#334155" });
  }
}
function chatBullets(parent, i) {
  const bullets = mkView(parent, { width: "100%", height: 146, flexDirection: "column", gap: 4, flexShrink: 0 });
  for (let b = 0; b < 6; b++) {
    const row = mkView(bullets, { height: 21, flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 8, borderRadius: 6, backgroundColor: "#f8fafc" });
    mkView(row, { width: 6, height: 6, borderRadius: 3, backgroundColor: "#94a3b8" });
    mkText(row, "Bullet " + b + " for message " + i + " with detail", { fontSize: 11, color: "#334155" });
  }
}
function chatSummary(parent, i) {
  const card = mkView(parent, { width: "100%", flexDirection: "column", paddingTop: 10, paddingBottom: 10, paddingHorizontal: 10, gap: 4, flexShrink: 0 });
  const head = mkView(card, { width: "100%", height: 20, flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 8, borderRadius: 6, backgroundColor: "#e2e8f0" });
  mkView(head, { width: 10, height: 10, borderRadius: 5, backgroundColor: "#94a3b8" });
  mkText(head, "Summary", { fontSize: 11, color: "#334155" });
  const rows = mkView(card, { width: "100%", flexDirection: "column", gap: 4 });
  for (let r = 0; r < 4; r++) {
    const row = mkView(rows, { height: 20, flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 6, borderRadius: 6, backgroundColor: "#ffffff" });
    const labelWrap = mkView(row, { flexDirection: "row", alignItems: "center", gap: 4 });
    mkText(labelWrap, "Metric " + r, { fontSize: 10, color: "#64748b" });
    mkText(row, "value " + r + " for " + i, { fontSize: 11, color: "#0f172a" });
    mkView(row, { width: 8, height: 8, borderRadius: 4, backgroundColor: "#94a3b8" });
  }
}
function chatCode(parent, i) {
  const card = mkView(parent, { width: "100%", flexDirection: "column", paddingTop: 12, paddingBottom: 12, paddingHorizontal: 12, gap: 6, flexShrink: 0 });
  const head = mkView(card, { width: "100%", height: 24, flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 8, borderRadius: 6, backgroundColor: "#e2e8f0" });
  mkView(head, { width: 8, height: 8, borderRadius: 4, backgroundColor: "#94a3b8" });
  mkText(head, "rust", { fontSize: 11, color: "#334155" });
  const lines = mkView(card, { width: "100%", flexDirection: "column", gap: 2 });
  for (let l = 0; l < 16; l++) {
    const row = mkView(lines, { height: 15, flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 6, borderRadius: 4, backgroundColor: "#f8fafc" });
    mkText(row, (l + 1 < 10 ? "0" : "") + (l + 1), { fontSize: 10, color: "#94a3b8" });
    mkText(row, "let value_" + l + " = compute(" + i + ", " + l + ");", { fontSize: 11, color: "#334155" });
  }
}
function chatTool(parent, i) {
  const card = mkView(parent, { width: "100%", flexDirection: "column", paddingTop: 10, paddingBottom: 10, paddingHorizontal: 10, gap: 6, flexShrink: 0 });
  const head = mkView(card, { width: "100%", height: 24, flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 8, borderRadius: 6, backgroundColor: "#e2e8f0" });
  mkView(head, { width: 10, height: 10, borderRadius: 5, backgroundColor: "#94a3b8" });
  mkText(head, "Tool result", { fontSize: 11, color: "#334155" });
  const rows = mkView(card, { width: "100%", flexDirection: "column", gap: 4 });
  for (let r = 0; r < 6; r++) {
    const row = mkView(rows, { height: 18, flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 6, borderRadius: 4, backgroundColor: "#f8fafc" });
    const keyWrap = mkView(row, { flexDirection: "row", alignItems: "center", gap: 4 });
    mkText(keyWrap, "key" + r, { fontSize: 10, color: "#64748b" });
    mkText(row, "result " + r + " for " + i, { fontSize: 11, color: "#0f172a" });
  }
}
function chatRow(index) {
  const card = mkView(null, { width: "100%", flexDirection: "column", gap: 8, padding: 12, borderRadius: 12, backgroundColor: "#f1f5f9", flexShrink: 0 });
  const kind = index % 3;
  chatHeader(card, index);
  if (kind === 0) {
    chatHeading(card, "Build update " + index);
    chatProse(card, [
      "The renderer patch for message " + index + " keeps visible cells warm during a fast fling so the viewport stays filled with painted text instead of an empty card. The run in ",
      { code: "crates/nsh-core" },
      " recorded ",
      { bold: "zero blank frames" },
      " across the pass, which supports the fix.",
    ]);
    chatProse(card, [
      "While checking the new scheduling path I also compared the ",
      { bold: "measured row heights" },
      " against the ",
      { code: "estimatedItemSize" },
      " guess used at startup. Once the first tall replies were measured the list settled cleanly and stopped overshooting, so scrolling back into older messages no longer triggers a burst of off-screen mounts. The extra telemetry makes regressions easy to spot in the warm pass too.",
    ]);
    chatTags(card, index);
  } else if (kind === 1) {
    chatHeading(card, "Implementation plan " + index);
    chatProse(card, [
      "I reviewed the fling trace from message " + index + " and the layout work stays balanced between the core thread and the main thread even when the gesture accelerates. The next step is to verify the same numbers on a ",
      { bold: "120 Hz display" },
      " before we ship the patch.",
    ]);
    chatProse(card, [
      "The discussion around ",
      { code: "scroll_y" },
      " suggests we should keep the per-frame cache small and avoid rebuilding cells for rows that remain off screen. I have added a ",
      { bold: "short checklist" },
      " of follow-up checks so the change lands safely with a matching compatibility case.",
    ]);
    chatProse(card, [
      "For the summary card below I grouped the ",
      { bold: "key observations" },
      " by confidence and impact, then linked each item back to the ",
      { bold: "benchmark output" },
      " from message " + index + ". Please take a quick look before the next run so we can adjust any thresholds that still look noisy.",
    ]);
    chatBullets(card, index);
    chatSummary(card, index);
  } else {
    chatHeading(card, "Deep dive: renderer pipeline " + index);
    chatProse(card, [
      "In message " + index + " I traced the blank frames back to ",
      { code: "update_window" },
      " measuring only the cells that were already visible when a fast gesture begins. With a small startup estimate the list has to ask for ",
      { bold: "several unmeasured rows at once" },
      ", and because their real height is much larger than the guess, those pending cells push the next layout pass far down the content. Keeping the request bounded gives the renderer time to paint the rows that overlap the viewport before the user sees an empty band, even across two chained flicks without waiting for a later frame.",
    ]);
    chatProse(card, [
      "The pacing code in ",
      { code: "pace.rs" },
      " already spreads off-screen mounts across display frames once a turn makes more than the allowed budget. What was missing was the same discipline for list bindings created during a scroll turn, especially when the ",
      { bold: "urgent span ahead of the viewport" },
      " overlaps a cell that has not been materialized yet. By ranking child views by their distance from the visible rectangle we can mount the important ones immediately and leave the rest waiting for the next frame instead of forcing them all into one commit before the next refresh.",
    ]);
    chatProse(card, [
      "One constraint from the ",
      { code: "PerfMonitor" },
      " work is that frame time and commit time must be ",
      { bold: "sampled while the flick is still moving" },
      " rather than after the ring buffer has filled with idle frames. I also added travel distance and maximum scroll step to the report so a slow coast cannot hide behind a short burst of motion. The check mode will continue to fail whenever any moving sample leaves an unpainted band taller than the threshold, and the summary table prints the worst core and JS timings beside the frame timings so slow commits stand out during review.",
    ]);
    chatProse(card, [
      "The remaining item for message " + index + " is to confirm that ",
      { code: "estimatedItemSize" },
      " and measured row heights stay in sync after rows are recycled for a different item. A cell that updates reactively should ",
      { bold: "rebuild its text subtree" },
      " and repaint its layers in the same turn, so the settled screen stays fully covered and the fast fling pass reports the true worst case for both cold and warm runs. I will follow up with the outline numbers and the scroll travel report once the next profile finishes on the long chat workload with the same check mode output as before.",
    ]);
    chatBullets(card, index);
    chatCode(card, index);
    chatTool(card, index);
  }
  chatFooter(card);
  return card;
}
const items = Array.from({ length: 100 }, (_, i) => i);
mount(() => {
  const root = element("view");
  prop(root, "testID", "root");
  prop(root, "style", { width: "100%", height: "100%", backgroundColor: "#ffffff", flexDirection: "column" });
  const l = list({
    each: items,
    children: (item, index) => {
      const slot = element("view");
      prop(slot, "style", { width: "100%", flexDirection: "column" });
      insert(slot, () => chatRow(index()));
      return slot;
    },
    testID: "list",
    initialScrollAtEnd: true,
    __EST__contentStyle: { paddingTop: 12, paddingBottom: 12, rowGap: 12 },
    style: { flex: 1, width: "100%", backgroundColor: "#ffffff" },
  });
  append(root, l);
  return root;
});
"##;

#[cfg(feature = "js")]
const PLAIN_JS: &str = r##"
import { mount } from "nsh";
import { list, element, prop, append, insert } from "nsh:rt";

function plainRow(index) {
  const row = element("view");
  prop(row, "style", { width: "100%", height: 40, paddingHorizontal: 16, justifyContent: "center", flexDirection: "column", flexShrink: 0 });
  const t = element("text");
  prop(t, "style", { fontSize: 13, color: "#334155" });
  insert(t, () => "Row " + index());
  append(row, t);
  return row;
}
const items = Array.from({ length: 2000 }, (_, i) => i);
mount(() => {
  const root = element("view");
  prop(root, "style", { width: "100%", height: "100%", backgroundColor: "#ffffff", flexDirection: "column" });
  const l = list({
    each: items,
    children: (item, index) => plainRow(index),
    testID: "list",
    estimatedItemSize: 40,
    style: { flex: 1, width: "100%", backgroundColor: "#ffffff" },
  });
  append(root, l);
  return root;
});
"##;

fn chat_header(index: usize) -> AnyElement {
    let role = if index.is_multiple_of(3) {
        "You"
    } else {
        "Assistant"
    };
    let badge = if index.is_multiple_of(3) {
        "sent"
    } else {
        "model"
    };
    view()
        .w_full()
        .h(px(32.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .bg(rgb(0xffffff))
        .child(
            view()
                .w(px(24.0))
                .h(px(24.0))
                .rounded(px(12.0))
                .bg(rgb(0xcbd5e1))
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    text(((b'A' + (index % 26) as u8) as char).to_string())
                        .text_size(px(11.0))
                        .text_color(rgb(0x334155)),
                ),
        )
        .child(
            view()
                .w(px(8.0))
                .h(px(8.0))
                .rounded(px(4.0))
                .bg(rgb(0x94a3b8)),
        )
        .child(
            view()
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(format!("Author {index}"))
                        .text_size(px(12.0))
                        .text_color(rgb(0x0f172a)),
                )
                .child(text(role).text_size(px(10.0)).text_color(rgb(0x64748b))),
        )
        .child(text("09:41").text_size(px(10.0)).text_color(rgb(0x64748b)))
        .child(
            view()
                .h(px(18.0))
                .px(px(6.0))
                .rounded(px(9.0))
                .bg(rgb(0xe2e8f0))
                .flex_row()
                .items_center()
                .child(text(badge).text_size(px(10.0)).text_color(rgb(0x475569))),
        )
        .into_element()
}

fn chat_heading(value: String) -> AnyElement {
    view()
        .w_full()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(rgb(0xffffff))
        .flex_col()
        .flex_shrink_0()
        .child(
            text(value)
                .text_size(px(14.0))
                .line_height(px(20.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(0x0f172a)),
        )
        .into_element()
}

enum ProsePart {
    Text(String),
    Code(String),
    Bold(String),
}

fn prose_text(parts: Vec<ProsePart>) -> Text {
    let mut parts = parts.into_iter();
    let first = match parts.next() {
        Some(ProsePart::Text(run)) => run,
        _ => String::new(),
    };
    let mut block = text(first)
        .text_size(px(12.0))
        .line_height(px(15.0))
        .text_color(rgb(0x334155));
    for part in parts {
        block = match part {
            ProsePart::Text(run) => block.child(text(run)),
            ProsePart::Code(run) => block.child(
                text(run)
                    .font_family("monospace")
                    .text_size(px(11.0))
                    .text_color(rgb(0x0f172a))
                    .bg(rgb(0xf1f5f9))
                    .rounded(px(4.0))
                    .px(px(3.0)),
            ),
            ProsePart::Bold(run) => block.child(
                text(run)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0x0f172a)),
            ),
        };
    }
    block
}

fn chat_prose(parts: Vec<ProsePart>) -> AnyElement {
    view()
        .w_full()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(rgb(0xffffff))
        .flex_col()
        .flex_shrink_0()
        .child(prose_text(parts))
        .into_element()
}

fn chat_tags(index: usize) -> AnyElement {
    view()
        .w_full()
        .h(px(24.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .bg(rgb(0xffffff))
        .children((0..4).map(|t| {
            view()
                .h(px(20.0))
                .flex_row()
                .items_center()
                .px(px(6.0))
                .rounded(px(10.0))
                .bg(rgb(0xe2e8f0))
                .child(
                    text(format!("tag{}-{index}", t + 1))
                        .text_size(px(10.0))
                        .text_color(rgb(0x475569)),
                )
        }))
        .into_element()
}

fn chat_footer() -> AnyElement {
    let labels = ["Copy", "Share", "Save"];
    view()
        .w_full()
        .h(px(32.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .bg(rgb(0xffffff))
        .children(labels.into_iter().map(|label| {
            view()
                .h(px(24.0))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .px(px(8.0))
                .rounded(px(8.0))
                .bg(rgb(0xe2e8f0))
                .child(
                    view()
                        .w(px(10.0))
                        .h(px(10.0))
                        .rounded(px(5.0))
                        .bg(rgb(0x94a3b8)),
                )
                .child(text(label).text_size(px(11.0)).text_color(rgb(0x334155)))
        }))
        .into_element()
}

fn chat_bullets(index: usize) -> AnyElement {
    view()
        .w_full()
        .h(px(146.0))
        .flex_col()
        .gap(px(4.0))
        .flex_shrink_0()
        .children((0..6).map(|b| {
            view()
                .h(px(21.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(rgb(0xf8fafc))
                .child(
                    view()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(3.0))
                        .bg(rgb(0x94a3b8)),
                )
                .child(
                    text(format!("Bullet {b} for message {index} with detail"))
                        .text_size(px(11.0))
                        .text_color(rgb(0x334155)),
                )
        }))
        .into_element()
}

fn chat_summary(index: usize) -> AnyElement {
    view()
        .w_full()
        .flex_col()
        .pt(px(10.0))
        .pb(px(10.0))
        .px(px(10.0))
        .gap(px(4.0))
        .flex_shrink_0()
        .child(
            view()
                .w_full()
                .h(px(20.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(rgb(0xe2e8f0))
                .child(
                    view()
                        .w(px(10.0))
                        .h(px(10.0))
                        .rounded(px(5.0))
                        .bg(rgb(0x94a3b8)),
                )
                .child(
                    text("Summary")
                        .text_size(px(11.0))
                        .text_color(rgb(0x334155)),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .children((0..4).map(|r| {
                    view()
                        .h(px(20.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(6.0))
                        .rounded(px(6.0))
                        .bg(rgb(0xffffff))
                        .child(
                            view().flex_row().items_center().gap(px(4.0)).child(
                                text(format!("Metric {r}"))
                                    .text_size(px(10.0))
                                    .text_color(rgb(0x64748b)),
                            ),
                        )
                        .child(
                            text(format!("value {r} for {index}"))
                                .text_size(px(11.0))
                                .text_color(rgb(0x0f172a)),
                        )
                        .child(
                            view()
                                .w(px(8.0))
                                .h(px(8.0))
                                .rounded(px(4.0))
                                .bg(rgb(0x94a3b8)),
                        )
                })),
        )
        .into_element()
}

fn chat_code(index: usize) -> AnyElement {
    view()
        .w_full()
        .flex_col()
        .pt(px(12.0))
        .pb(px(12.0))
        .px(px(12.0))
        .gap(px(6.0))
        .flex_shrink_0()
        .child(
            view()
                .w_full()
                .h(px(24.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(rgb(0xe2e8f0))
                .child(
                    view()
                        .w(px(8.0))
                        .h(px(8.0))
                        .rounded(px(4.0))
                        .bg(rgb(0x94a3b8)),
                )
                .child(text("rust").text_size(px(11.0)).text_color(rgb(0x334155))),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(2.0))
                .children((0..16).map(|l| {
                    view()
                        .h(px(15.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(6.0))
                        .rounded(px(4.0))
                        .bg(rgb(0xf8fafc))
                        .child(
                            text(format!("{:02}", l + 1))
                                .text_size(px(10.0))
                                .text_color(rgb(0x94a3b8)),
                        )
                        .child(
                            text(format!("let value_{l} = compute({index}, {l});"))
                                .text_size(px(11.0))
                                .text_color(rgb(0x334155)),
                        )
                })),
        )
        .into_element()
}

fn chat_tool(index: usize) -> AnyElement {
    view()
        .w_full()
        .flex_col()
        .pt(px(10.0))
        .pb(px(10.0))
        .px(px(10.0))
        .gap(px(6.0))
        .flex_shrink_0()
        .child(
            view()
                .w_full()
                .h(px(24.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(rgb(0xe2e8f0))
                .child(
                    view()
                        .w(px(10.0))
                        .h(px(10.0))
                        .rounded(px(5.0))
                        .bg(rgb(0x94a3b8)),
                )
                .child(
                    text("Tool result")
                        .text_size(px(11.0))
                        .text_color(rgb(0x334155)),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .children((0..6).map(|r| {
                    view()
                        .h(px(18.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(6.0))
                        .rounded(px(4.0))
                        .bg(rgb(0xf8fafc))
                        .child(
                            view().flex_row().items_center().gap(px(4.0)).child(
                                text(format!("key{r}"))
                                    .text_size(px(10.0))
                                    .text_color(rgb(0x64748b)),
                            ),
                        )
                        .child(
                            text(format!("result {r} for {index}"))
                                .text_size(px(11.0))
                                .text_color(rgb(0x0f172a)),
                        )
                })),
        )
        .into_element()
}

fn chat_row(index: usize) -> AnyElement {
    let card = view()
        .w_full()
        .flex_col()
        .gap(px(8.0))
        .p(px(12.0))
        .rounded(px(12.0))
        .bg(rgb(0xf1f5f9))
        .flex_shrink_0()
        .child(chat_header(index));
    match index % 3 {
        0 => card
            .child(chat_heading(format!("Build update {index}")))
            .child(chat_prose(vec![
                ProsePart::Text(format!(
                    "The renderer patch for message {index} keeps visible cells warm during a fast fling so the viewport stays filled with painted text instead of an empty card. The run in "
                )),
                ProsePart::Code("crates/nsh-core".into()),
                ProsePart::Text(" recorded ".into()),
                ProsePart::Bold("zero blank frames".into()),
                ProsePart::Text(" across the pass, which supports the fix.".into()),
            ]))
            .child(chat_prose(vec![
                ProsePart::Text("While checking the new scheduling path I also compared the ".into()),
                ProsePart::Bold("measured row heights".into()),
                ProsePart::Text(" against the ".into()),
                ProsePart::Code("estimatedItemSize".into()),
                ProsePart::Text(
                    " guess used at startup. Once the first tall replies were measured the list settled cleanly and stopped overshooting, so scrolling back into older messages no longer triggers a burst of off-screen mounts. The extra telemetry makes regressions easy to spot in the warm pass too."
                        .into(),
                ),
            ]))
            .child(chat_tags(index))
            .child(chat_footer())
            .into_element(),
        1 => card
            .child(chat_heading(format!("Implementation plan {index}")))
            .child(chat_prose(vec![
                ProsePart::Text(format!(
                    "I reviewed the fling trace from message {index} and the layout work stays balanced between the core thread and the main thread even when the gesture accelerates. The next step is to verify the same numbers on a "
                )),
                ProsePart::Bold("120 Hz display".into()),
                ProsePart::Text(" before we ship the patch.".into()),
            ]))
            .child(chat_prose(vec![
                ProsePart::Text("The discussion around ".into()),
                ProsePart::Code("scroll_y".into()),
                ProsePart::Text(
                    " suggests we should keep the per-frame cache small and avoid rebuilding cells for rows that remain off screen. I have added a "
                        .into(),
                ),
                ProsePart::Bold("short checklist".into()),
                ProsePart::Text(
                    " of follow-up checks so the change lands safely with a matching compatibility case."
                        .into(),
                ),
            ]))
            .child(chat_prose(vec![
                ProsePart::Text("For the summary card below I grouped the ".into()),
                ProsePart::Bold("key observations".into()),
                ProsePart::Text(" by confidence and impact, then linked each item back to the ".into()),
                ProsePart::Bold("benchmark output".into()),
                ProsePart::Text(format!(
                    " from message {index}. Please take a quick look before the next run so we can adjust any thresholds that still look noisy."
                )),
            ]))
            .child(chat_bullets(index))
            .child(chat_summary(index))
            .child(chat_footer())
            .into_element(),
        _ => card
            .child(chat_heading(format!(
                "Deep dive: renderer pipeline {index}"
            )))
            .child(chat_prose(vec![
                ProsePart::Text(format!(
                    "In message {index} I traced the blank frames back to "
                )),
                ProsePart::Code("update_window".into()),
                ProsePart::Text(
                    " measuring only the cells that were already visible when a fast gesture begins. With a small startup estimate the list has to ask for "
                        .into(),
                ),
                ProsePart::Bold("several unmeasured rows at once".into()),
                ProsePart::Text(
                    ", and because their real height is much larger than the guess, those pending cells push the next layout pass far down the content. Keeping the request bounded gives the renderer time to paint the rows that overlap the viewport before the user sees an empty band, even across two chained flicks without waiting for a later frame."
                        .into(),
                ),
            ]))
            .child(chat_prose(vec![
                ProsePart::Text("The pacing code in ".into()),
                ProsePart::Code("pace.rs".into()),
                ProsePart::Text(
                    " already spreads off-screen mounts across display frames once a turn makes more than the allowed budget. What was missing was the same discipline for list bindings created during a scroll turn, especially when the "
                        .into(),
                ),
                ProsePart::Bold("urgent span ahead of the viewport".into()),
                ProsePart::Text(
                    " overlaps a cell that has not been materialized yet. By ranking child views by their distance from the visible rectangle we can mount the important ones immediately and leave the rest waiting for the next frame instead of forcing them all into one commit before the next refresh."
                        .into(),
                ),
            ]))
            .child(chat_prose(vec![
                ProsePart::Text("One constraint from the ".into()),
                ProsePart::Code("PerfMonitor".into()),
                ProsePart::Text(
                    " work is that frame time and commit time must be ".into(),
                ),
                ProsePart::Bold("sampled while the flick is still moving".into()),
                ProsePart::Text(
                    " rather than after the ring buffer has filled with idle frames. I also added travel distance and maximum scroll step to the report so a slow coast cannot hide behind a short burst of motion. The check mode will continue to fail whenever any moving sample leaves an unpainted band taller than the threshold, and the summary table prints the worst core and JS timings beside the frame timings so slow commits stand out during review."
                        .into(),
                ),
            ]))
            .child(chat_prose(vec![
                ProsePart::Text(format!(
                    "The remaining item for message {index} is to confirm that "
                )),
                ProsePart::Code("estimatedItemSize".into()),
                ProsePart::Text(
                    " and measured row heights stay in sync after rows are recycled for a different item. A cell that updates reactively should "
                        .into(),
                ),
                ProsePart::Bold("rebuild its text subtree".into()),
                ProsePart::Text(
                    " and repaint its layers in the same turn, so the settled screen stays fully covered and the fast fling pass reports the true worst case for both cold and warm runs. I will follow up with the outline numbers and the scroll travel report once the next profile finishes on the long chat workload with the same check mode output as before."
                        .into(),
                ),
            ]))
            .child(chat_bullets(index))
            .child(chat_code(index))
            .child(chat_tool(index))
            .child(chat_footer())
            .into_element(),
    }
}

#[component]
fn ChatScene() -> impl IntoElement {
    view().size_full().bg(rgb(0xffffff)).child(
        element_list(100, move |at| chat_row(at.index()))
            .test_id("list")
            .estimated_item_size(px(50.0))
            .initial_scroll_at_end()
            .content_padding_y(px(12.0))
            .row_gap(px(12.0))
            .flex_1(),
    )
}

fn dense_row(index: usize) -> AnyElement {
    let mut children: Vec<AnyElement> = Vec::with_capacity(41);
    for column in 0..20 {
        children.push(
            view()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(4.0))
                .bg(rgb(0xf8fafc))
                .flex_shrink_0()
                .into_element(),
        );
        children.push(
            text(format!("{index}:{column}"))
                .h(px(18.0))
                .text_size(px(10.0))
                .text_color(rgb(0x334155))
                .flex_shrink_0()
                .into_element(),
        );
    }
    children.push(
        text(format!("{index}:end"))
            .h(px(18.0))
            .text_size(px(10.0))
            .text_color(rgb(0x334155))
            .flex_shrink_0()
            .into_element(),
    );
    view()
        .w_full()
        .h(px(26.0))
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .px(px(8.0))
        .py(px(3.0))
        .children(children)
        .into_element()
}

#[component]
fn DenseScene() -> impl IntoElement {
    view().size_full().bg(rgb(0xffffff)).child(
        element_list(300, move |at| dense_row(at.index()))
            .test_id("list")
            .estimated_item_size(px(26.0))
            .flex_1(),
    )
}

#[cfg(feature = "js")]
fn chat_js_source(estimated: Option<f64>) -> String {
    let est = estimated.map_or_else(String::new, |value| {
        format!("estimatedItemSize: {value},\n    ")
    });
    CHAT_JS.replace("__EST__", &est)
}

#[cfg(feature = "js")]
fn scenario_chat_js(
    mtm: MainThreadMarker,
    estimated: Option<f64>,
    name: &'static str,
    rows: &mut Vec<ReportRow>,
) {
    let source = chat_js_source(estimated);
    let scene = open_scene(
        mtm,
        platform::App::Js(platform::Bundle::source(source)),
        1000.0,
        850.0,
        true,
    );
    check_settled(&scene, name);
    run_chat_phases(&scene, name, rows);
}

fn scenario_chat_rust(mtm: MainThreadMarker, name: &'static str, rows: &mut Vec<ReportRow>) {
    let scene = open_scene(
        mtm,
        platform::App::Rust(platform::Root::of::<ChatScene>()),
        1000.0,
        850.0,
        true,
    );
    check_settled(&scene, name);
    run_chat_phases(&scene, name, rows);
}

fn run_chat_phases(scene: &Scene, name: &'static str, rows: &mut Vec<ReportRow>) {
    for phase in ["cold", "warm"] {
        let mut stats = SampleStats::new(scene.scroll_y());
        let mut metrics = Metrics::default();
        // Two hard chained flicks up through the conversation, then a fast
        // flick back down.
        fast_flick(scene, &mut stats, -1, 240);
        fast_flick(scene, &mut stats, -1, 360);
        fast_flick(scene, &mut stats, 1, 280);
        // The flicks have settled: a stationary window with a blank band is
        // a failure too, not just a moving frame.
        let (post_cell, post_content) = blank_bands(scene, scene.scroll_y());
        if post_content > SETTLED_BLANK_LIMIT_PT {
            stats.blank_frames += 1;
            stats.max_content_blank_pt = stats.max_content_blank_pt.max(post_content);
            stats.max_cell_blank_pt = stats.max_cell_blank_pt.max(post_cell);
        }
        metrics.finish(&stats);
        rows.push(ReportRow {
            scenario: name,
            phase,
            metrics,
        });
        if phase == "cold" {
            scroll_to_bottom(scene);
        }
    }
}

fn scenario_dense_table(mtm: MainThreadMarker, rows: &mut Vec<ReportRow>) {
    let scene = open_scene(
        mtm,
        platform::App::Rust(platform::Root::of::<DenseScene>()),
        1400.0,
        900.0,
        false,
    );
    check_settled(&scene, "dense_table_6022");
    run_control_phase(&scene, "dense_table_6022", rows);
}

#[cfg(feature = "js")]
fn scenario_plain_list(mtm: MainThreadMarker, rows: &mut Vec<ReportRow>) {
    let scene = open_scene(
        mtm,
        platform::App::Js(platform::Bundle::source(PLAIN_JS.to_owned())),
        1000.0,
        900.0,
        false,
    );
    check_settled(&scene, "plain_list");
    run_control_phase(&scene, "plain_list", rows);
}

fn run_control_phase(scene: &Scene, name: &'static str, rows: &mut Vec<ReportRow>) {
    let mut stats = SampleStats::new(scene.scroll_y());
    let mut metrics = Metrics::default();
    // Steady scroll first: a slow continuous gesture down the list.
    send_wheel(scene, &mut stats, 0, 1, 0, 8);
    for _ in 0..60 {
        send_wheel(scene, &mut stats, 12, 2, 0, 8);
    }
    send_wheel(scene, &mut stats, 0, 4, 0, 8);
    pump_sampled(scene, &mut stats, 100);
    // Then a fast trackpad fling down the list.
    fast_flick(scene, &mut stats, 1, 240);
    metrics.finish(&stats);
    rows.push(ReportRow {
        scenario: name,
        phase: "steady+fling",
        metrics,
    });
}

fn print_report(rows: &[ReportRow]) {
    for row in rows {
        let m = &row.metrics;
        let p = &m.perf;
        println!(
            "list_fast_fling scenario={} phase={} moving_frames={} blank_frames={} severe_blank_frames={} max_cell_blank_pt={:.1} max_content_blank_pt={:.1} longest_blank_streak_ms={:.1} travel_pt={:.0} max_step_pt={:.1} peak_layers={} frame_p95_ms={:.2} frame_max_ms={:.2} core_p95_ms={:.2} core_max_ms={:.2} js_p95_ms={:.2} js_max_ms={:.2} hz={:.1}",
            row.scenario,
            row.phase,
            m.moving_frames,
            m.blank_frames,
            m.severe_blank_frames,
            m.max_cell_blank_pt,
            m.max_content_blank_pt,
            m.longest_blank_streak_ms,
            m.travel_pt,
            m.max_step_pt,
            m.peak_layers,
            p.frame_p95_ms,
            p.frame_max_ms,
            p.core_p95_ms,
            p.core_max_ms,
            p.js_p95_ms,
            p.js_max_ms,
            p.hz.map_or(0.0, f64::from),
        );
    }
    println!();
    println!("list fast fling summary");
    println!(
        "{:<20} {:<12} {:>7} {:>6} {:>7} {:>9} {:>9} {:>8} {:>8} {:>8} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>6}",
        "scenario",
        "phase",
        "moving",
        "blank",
        "severe",
        "cell_max",
        "content_max",
        "streak_ms",
        "travel",
        "step_max",
        "layers",
        "frame95",
        "frameMax",
        "core95",
        "coreMax",
        "js95",
        "jsMax",
        "hz",
    );
    for row in rows {
        let m = &row.metrics;
        let p = &m.perf;
        println!(
            "{:<20} {:<12} {:>7} {:>6} {:>7} {:>9.1} {:>9.1} {:>8.1} {:>8.0} {:>8.1} {:>7} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>6.1}",
            row.scenario,
            row.phase,
            m.moving_frames,
            m.blank_frames,
            m.severe_blank_frames,
            m.max_cell_blank_pt,
            m.max_content_blank_pt,
            m.longest_blank_streak_ms,
            m.travel_pt,
            m.max_step_pt,
            m.peak_layers,
            p.frame_p95_ms,
            p.frame_max_ms,
            p.core_p95_ms,
            p.core_max_ms,
            p.js_p95_ms,
            p.js_max_ms,
            p.hz.map_or(0.0, f64::from),
        );
    }
}

pub(super) fn run() {
    let check_only = std::env::var_os("NSH_LIST_FAST_FLING_CHECK_ONLY").is_some();
    if std::env::var_os("NSH_LIST_FAST_FLING_BENCH").is_none() && !check_only {
        return;
    }
    let mtm = MainThreadMarker::new().expect("the list fast fling bench runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    let _ = app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();

    let mut rows = Vec::new();
    #[cfg(feature = "js")]
    {
        scenario_chat_js(mtm, None, "chat_js_default_est", &mut rows);
        scenario_chat_js(mtm, Some(CHAT_EXACT_EST_PT), "chat_js_exact_est", &mut rows);
    }
    scenario_chat_rust(mtm, "chat_rust", &mut rows);
    scenario_dense_table(mtm, &mut rows);
    #[cfg(feature = "js")]
    scenario_plain_list(mtm, &mut rows);

    print_report(&rows);
    if check_only {
        let chat: Vec<&ReportRow> = rows
            .iter()
            .filter(|row| row.scenario.starts_with("chat_"))
            .collect();
        assert!(!chat.is_empty(), "no chat workloads ran");
        for row in chat {
            let m = &row.metrics;
            assert!(
                m.moving_frames > 0,
                "{} {}: no moving samples were recorded",
                row.scenario,
                row.phase
            );
            assert_eq!(
                m.blank_frames,
                0,
                "{} {}: {} of {} moving frames were blank (max cell blank {:.1} pt, max content blank {:.1} pt, {} severe, longest streak {:.1} ms)",
                row.scenario,
                row.phase,
                m.blank_frames,
                m.moving_frames,
                m.max_cell_blank_pt,
                m.max_content_blank_pt,
                m.severe_blank_frames,
                m.longest_blank_streak_ms
            );
        }
        println!("list fast fling check: zero blank frames on all chat workloads");
    }
}
