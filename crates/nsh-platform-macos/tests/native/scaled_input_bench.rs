//! Release performance benchmarks for macOS text input scaling, sync,
//! multiline layout, and mounting.
//!
//! Run each scene in its own process for isolated peak memory:
//!
//! ```sh
//! for scene in dialog_scale translate pointer_events_none multiline_scroll mount_60; do
//!   NSH_SCALED_INPUT_BENCH=$scene cargo test --release -p nsh-platform-macos \
//!     --test native -- --ignored --nocapture
//! done
//! ```

use std::{
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use nsh_base::input;
use nsh_core::{PointerEvents, geometry::px, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSTextField, NSTextView, NSView,
        NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
};
use objc2_quartz_core::CATransaction;

const SIZE: (f64, f64) = (600.0, 480.0);
const ANIM_MS: f32 = 300.0;
const CYCLES: usize = 6;

static STEP: AtomicUsize = AtomicUsize::new(0);
static MOUNT_COUNT: AtomicUsize = AtomicUsize::new(0);
static SHOW_INPUTS: AtomicBool = AtomicBool::new(false);

fn thread_cpu() -> Duration {
    // SAFETY: an all-zero timespec is valid, and clock_gettime writes it.
    let mut time: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: `time` is valid writable storage.
    let ok = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    assert_eq!(ok, 0);
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

fn peak_rss_mib() -> f64 {
    // SAFETY: an all-zero rusage is valid, and getrusage writes it.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: `usage` is valid writable storage.
    let ok = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
    assert_eq!(ok, 0);
    // On macOS `ru_maxrss` is in bytes.
    usage.ru_maxrss as f64 / (1024.0 * 1024.0)
}

fn phys_footprint_line() -> String {
    let out = std::process::Command::new("/usr/bin/footprint")
        .args(["-p", &std::process::id().to_string()])
        .output();
    if let Ok(out) = out {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if line.contains("phys_footprint") {
                return line.trim().to_string();
            }
        }
    }
    "phys_footprint: unavailable".to_string()
}

fn pump(seconds: f64) {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "{what} never happened");
        pump(0.001);
    }
}

fn find(view: &NSView, matches: &dyn Fn(&NSView) -> bool) -> Option<Retained<NSView>> {
    if matches(view) {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|c| find(&c, matches))
}

fn collect(view: &NSView, matches: &dyn Fn(&NSView) -> bool, out: &mut Vec<Retained<NSView>>) {
    if matches(view) {
        out.push(view.retain());
    }
    for c in view.subviews().iter() {
        collect(&c, matches, out);
    }
}

fn drawn(window: &NSWindow, view: &NSView) -> NSRect {
    let content = window.contentView().unwrap();
    let layer = view.layer().expect("a layer-backed view");
    let mut outer = view.retain();
    // SAFETY: AppKit's getter on the main thread.
    let mut parent = unsafe { view.superview() };
    while let Some(view) = parent {
        // SAFETY: AppKit's getter on the main thread.
        parent = unsafe { view.superview() };
        if view.layer().is_some() {
            outer = view;
        }
    }
    let bounds = layer.convertRect_toLayer(view.bounds(), outer.layer().as_deref());
    let r = outer.convertRect_toView(bounds, None);
    let r = content.convertRect_fromView(r, None);
    if content.isFlipped() {
        r
    } else {
        let h = content.frame().size.height;
        NSRect::new(
            NSPoint::new(r.origin.x, h - r.origin.y - r.size.height),
            r.size,
        )
    }
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 * q).ceil() as usize).clamp(1, sorted.len()) - 1;
    sorted[idx]
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

fn make_window(mtm: MainThreadMarker, title: &str) -> (Retained<NSWindow>, Rc<platform::AppView>) {
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(SIZE.0, SIZE.1)),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(title));
    window.setIgnoresMouseEvents(true);
    let surface: Rc<platform::AppView> = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (SIZE.0 as i32, SIZE.1 as i32),
            fps: true,
            ..Default::default()
        },
    );
    window.setContentView(Some(&surface.view()));
    if std::env::var_os("NSH_SCALED_INPUT_BENCH_OPAQUE").is_some() {
        window.orderFrontRegardless();
    } else {
        crate::test_window::show_invisible(&window);
    }
    surface.set_fps_mode(FpsMode::Hidden);
    (window, surface)
}

fn multiline_field(value: &'static str, height: f32) -> impl IntoElement {
    input()
        .multiline(true)
        .w_full()
        .h(px(height))
        .bg(rgb(0xffffff))
        .text_color(rgb(0x142333))
        .text_size(px(14.0))
        .line_height(nsh_core::LineHeight::Points(px(20.0)))
        .default_value(value)
}

#[component]
fn DialogScaleScene() -> impl IntoElement {
    let scale = animated_value(0.955);
    set_interval(Duration::from_millis(2), move || {
        match STEP.swap(0, Ordering::SeqCst) {
            1 => {
                scale.timing(1.0, ANIM_MS, Easing::Linear);
            }
            2 => {
                scale.timing(0.955, ANIM_MS, Easing::Linear);
            }
            _ => {}
        }
    });
    view().size_full().bg(rgb(0xe6edf4)).p(px(12.)).child(
        view()
            .test_id("animated-box")
            .size_full()
            .bind_scale(&scale)
            .rounded(px(16.))
            .overflow_hidden()
            .bg(rgb(0xf5f7fa))
            .p(px(16.))
            .gap(px(4.))
            .child(
                input()
                    .auto_focus(true)
                    .w_full()
                    .h(px(24.))
                    .default_value("Plan"),
            )
            .child(multiline_field("Title", 20.0))
            .child(multiline_field("Line one\nLine two", 40.0))
            .child(multiline_field("Notes", 44.0))
            .child(multiline_field("Details", 36.0))
            .child(multiline_field("One\nTwo\nThree\nFour\nFive", 60.0)),
    )
}

#[component]
fn TranslateScene() -> impl IntoElement {
    let tx = animated_value(0.0);
    set_interval(Duration::from_millis(2), move || {
        match STEP.swap(0, Ordering::SeqCst) {
            1 => {
                tx.timing(120.0, ANIM_MS, Easing::Linear);
            }
            2 => {
                tx.timing(0.0, ANIM_MS, Easing::Linear);
            }
            _ => {}
        }
    });
    view().size_full().bg(rgb(0xe6edf4)).p(px(12.)).child(
        view()
            .test_id("animated-box")
            .w(px(420.0))
            .h(px(420.0))
            .bind_translate_x(&tx)
            .rounded(px(16.))
            .overflow_hidden()
            .bg(rgb(0xf5f7fa))
            .p(px(16.))
            .gap(px(4.))
            .child(input().w_full().h(px(24.)).default_value("Plan"))
            .child(multiline_field("Title", 20.0))
            .child(multiline_field("Line one\nLine two", 40.0))
            .child(multiline_field("Notes", 44.0))
            .child(multiline_field("Details", 36.0))
            .child(multiline_field("One\nTwo\nThree\nFour\nFive", 60.0)),
    )
}

#[component]
fn PointerEventsNoneScene() -> impl IntoElement {
    let scale = animated_value(0.9);
    set_interval(Duration::from_millis(2), move || {
        match STEP.swap(0, Ordering::SeqCst) {
            1 => {
                scale.timing(1.0, ANIM_MS, Easing::Linear);
            }
            2 => {
                scale.timing(0.9, ANIM_MS, Easing::Linear);
            }
            _ => {}
        }
    });
    view().size_full().bg(rgb(0xe6edf4)).p(px(12.)).child(
        view()
            .test_id("animated-box")
            .size_full()
            .bind_scale(&scale)
            .pointer_events(PointerEvents::None)
            .p(px(4.))
            .child(
                view()
                    .size_full()
                    .p(px(4.))
                    .child(view().size_full().p(px(4.)).child(
                        view().size_full().gap(px(2.)).children((0..20).map(|i| {
                            if i % 2 == 0 {
                                input()
                                    .w_full()
                                    .h(px(18.0))
                                    .default_value(format!("Single {i}"))
                                    .into_element()
                            } else {
                                input()
                                    .multiline(true)
                                    .w_full()
                                    .h(px(20.0))
                                    .default_value(format!("Multi {i}"))
                                    .into_element()
                            }
                        })),
                    )),
            ),
    )
}

#[component]
fn MultilineScrollScene() -> impl IntoElement {
    let body: String = (0..400)
        .map(|i| {
            format!(
                "Line {i:03}: The quick brown fox jumps over the lazy dog in a long multiline editor.\n"
            )
        })
        .collect();
    view().size_full().p(px(16.0)).child(
        input()
            .multiline(true)
            .w(px(500.0))
            .h(px(240.0))
            .bg(rgb(0xffffff))
            .text_size(px(14.0))
            .line_height(nsh_core::LineHeight::Points(px(20.0)))
            .default_value(body),
    )
}

#[component]
fn Mount60Scene() -> impl IntoElement {
    let show = signal(SHOW_INPUTS.load(Ordering::SeqCst));
    let count = signal(MOUNT_COUNT.load(Ordering::SeqCst));
    set_interval(Duration::from_millis(2), move || {
        let next_show = SHOW_INPUTS.load(Ordering::SeqCst);
        let next_count = MOUNT_COUNT.load(Ordering::SeqCst);
        if show.get_untracked() != next_show || count.get_untracked() != next_count {
            count.set(next_count);
            show.set(next_show);
        }
    });
    view().size_full().child(when(
        move || show.get(),
        move || {
            let n = count.get_untracked();
            view()
                .size_full()
                .flex_row()
                .flex_wrap()
                .gap(px(4.0))
                .p(px(8.0))
                .children((0..n).map(|i| {
                    if i % 2 == 0 {
                        input()
                            .w(px(90.0))
                            .h(px(24.0))
                            .placeholder("Single")
                            .default_value(format!("Field {i}"))
                            .into_element()
                    } else {
                        input()
                            .multiline(true)
                            .w(px(90.0))
                            .h(px(36.0))
                            .placeholder("Multi")
                            .default_value(format!("Area {i}\nLine 2"))
                            .into_element()
                    }
                }))
        },
    ))
}

fn run_animated_scene<C: Component>(
    mtm: MainThreadMarker,
    name: &str,
    measure_pad_resizes: bool,
    target_a: f64,
    target_b: f64,
    sample_metric: impl Fn(&NSWindow, &NSView) -> f64,
) where
    C::Props: Default,
{
    STEP.store(0, Ordering::SeqCst);
    let (window, surface) = make_window(mtm, name);
    let root = surface.view();
    surface.load(platform::App::Rust(platform::Root::of::<C>()));
    until("animated scene mounting", || {
        find(&root, &|v| v.downcast_ref::<NSTextView>().is_some()).is_some()
    });
    let box_view = find(&root, &|v| {
        v.accessibilityIdentifier()
            .is_some_and(|id| id.to_string() == "animated-box")
    })
    .expect("animated-box");
    let first_pad = find(&root, &|v| v.downcast_ref::<NSTextView>().is_some()).and_then(|tv| {
        let tv = tv.downcast::<NSTextView>().ok()?;
        let scroll = tv.enclosingScrollView()?;
        // SAFETY: AppKit getter on main thread.
        unsafe { scroll.superview() }
    });
    pump(0.15);

    let monitor = surface.perf_monitor().expect("performance monitor");

    let run_leg = |step_cmd: usize, target: f64| -> (usize, usize, Duration, Vec<f64>) {
        let before_cpu = thread_cpu();
        let start = Instant::now();
        let mut last_metric = sample_metric(&window, &box_view);
        let mut last_pad_frame = first_pad.as_ref().map(|p| p.frame());
        let mut steps = 0usize;
        let mut resizes = 0usize;
        let deadline = start + Duration::from_secs(5);
        STEP.store(step_cmd, Ordering::SeqCst);
        loop {
            pump(0.001);
            let cur = sample_metric(&window, &box_view);
            if (cur - last_metric).abs() > 0.01 {
                last_metric = cur;
                steps += 1;
            }
            if let Some(pad) = &first_pad {
                let frame = pad.frame();
                if Some(frame) != last_pad_frame {
                    last_pad_frame = Some(frame);
                    resizes += 1;
                }
            }
            if (cur - target).abs() < 0.5
                && start.elapsed() > Duration::from_millis(ANIM_MS as u64 + 40)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "{name}: leg never settled (cur={cur}, target={target})"
            );
        }
        let cpu = thread_cpu() - before_cpu;
        let snapshot = monitor.snapshot();
        let n = steps.min(snapshot.frames.len());
        let frame_ms: Vec<f64> = snapshot.frames[snapshot.frames.len() - n..]
            .iter()
            .map(|d| d.as_secs_f64() * 1000.0)
            .collect();
        (steps, resizes, cpu, frame_ms)
    };

    // Warm up 1 cycle.
    let _ = run_leg(1, target_a);
    pump(0.05);
    let _ = run_leg(2, target_b);
    pump(0.1);

    let mut leg_steps = Vec::new();
    let mut leg_resizes = Vec::new();
    let mut cycle_cpus = Vec::new();
    let mut all_frames = Vec::new();
    for _ in 0..CYCLES {
        let (s1, r1, c1, f1) = run_leg(1, target_a);
        pump(0.04);
        let (s2, r2, c2, f2) = run_leg(2, target_b);
        pump(0.04);
        leg_steps.push(s1);
        leg_steps.push(s2);
        leg_resizes.push(r1);
        leg_resizes.push(r2);
        cycle_cpus.push((c1 + c2).as_secs_f64() * 1000.0);
        all_frames.extend(f1);
        all_frames.extend(f2);
    }
    all_frames.sort_by(f64::total_cmp);
    let refresh = monitor.snapshot().refresh_rate;
    let mean_steps = leg_steps.iter().sum::<usize>() as f64 / leg_steps.len() as f64;
    let mean_resizes = leg_resizes.iter().sum::<usize>() as f64 / leg_resizes.len() as f64;
    let mean_frame = if all_frames.is_empty() {
        0.0
    } else {
        all_frames.iter().sum::<f64>() / all_frames.len() as f64
    };
    let med_cpu = median(&mut cycle_cpus);
    let rss = peak_rss_mib();
    let fp = phys_footprint_line();
    println!(
        "bench {name}: refresh={refresh:?}Hz, steps/leg={mean_steps:.1}, {}",
        if measure_pad_resizes {
            format!("pad_resizes/leg={mean_resizes:.1}, ")
        } else {
            String::new()
        }
    );
    println!(
        "  cycle_cpu_med={med_cpu:.2}ms, frame_ms mean={mean_frame:.3} p50={:.3} p95={:.3} max={:.3}, peak_rss={rss:.1}MiB, {fp}",
        percentile(&all_frames, 0.50),
        percentile(&all_frames, 0.95),
        all_frames.last().copied().unwrap_or(0.0),
    );

    surface.stop();
    window.close();
}

fn run_multiline_scroll(mtm: MainThreadMarker) {
    let (window, surface) = make_window(mtm, "multiline_scroll");
    let root = surface.view();
    surface.load(platform::App::Rust(platform::Root::of::<
        MultilineScrollScene,
    >()));
    until("multiline scroll text view", || {
        find(&root, &|v| {
            v.downcast_ref::<NSTextView>()
                .is_some_and(|tv| tv.string().length() > 1000)
        })
        .is_some()
    });
    let text_view = find(&root, &|v| v.downcast_ref::<NSTextView>().is_some())
        .unwrap()
        .downcast::<NSTextView>()
        .unwrap();
    let scroller = text_view
        .enclosingScrollView()
        .expect("enclosing scroll view");
    // SAFETY: NSScrollView's contentView is an NSClipView (NSView subclass).
    let clip: Retained<NSView> = unsafe { objc2::msg_send![&scroller, contentView] };
    pump(0.15);

    let max_y = (text_view.frame().size.height - clip.bounds().size.height).max(0.0);
    assert!(
        max_y > 1000.0,
        "expected tall multiline document, got max_y={max_y}"
    );

    let scroll_pass = || -> (f64, f64, Vec<f64>) {
        let steps = 40usize;
        let wall_start = Instant::now();
        let cpu_start = thread_cpu();
        let mut step_cpus = Vec::with_capacity(steps * 2);
        for i in 1..=steps {
            let y = max_y * (i as f64 / steps as f64);
            let s_cpu = thread_cpu();
            clip.setBoundsOrigin(NSPoint::new(0.0, y));
            // SAFETY: scroller's own clip view on main thread.
            let _: () = unsafe { objc2::msg_send![&scroller, reflectScrolledClipView: &*clip] };
            text_view.setNeedsLayout(true);
            scroller.layoutSubtreeIfNeeded();
            CATransaction::flush();
            pump(0.001);
            step_cpus.push((thread_cpu() - s_cpu).as_secs_f64() * 1000.0);
        }
        for i in (0..steps).rev() {
            let y = max_y * (i as f64 / steps as f64);
            let s_cpu = thread_cpu();
            clip.setBoundsOrigin(NSPoint::new(0.0, y));
            // SAFETY: scroller's own clip view on main thread.
            let _: () = unsafe { objc2::msg_send![&scroller, reflectScrolledClipView: &*clip] };
            text_view.setNeedsLayout(true);
            scroller.layoutSubtreeIfNeeded();
            CATransaction::flush();
            pump(0.001);
            step_cpus.push((thread_cpu() - s_cpu).as_secs_f64() * 1000.0);
        }
        (
            wall_start.elapsed().as_secs_f64() * 1000.0,
            (thread_cpu() - cpu_start).as_secs_f64() * 1000.0,
            step_cpus,
        )
    };

    // Warm up 1 pass.
    let _ = scroll_pass();

    let mut pass_walls = Vec::new();
    let mut pass_cpus = Vec::new();
    let mut all_steps = Vec::new();
    for _ in 0..3 {
        let (w, c, s) = scroll_pass();
        pass_walls.push(w);
        pass_cpus.push(c);
        all_steps.extend(s);
    }
    all_steps.sort_by(f64::total_cmp);
    let rss = peak_rss_mib();
    let fp = phys_footprint_line();
    println!("bench multiline_scroll: 80 steps x 3 passes, max_y={max_y:.0}pt");
    println!(
        "  pass_wall_med={:.2}ms, pass_cpu_med={:.2}ms, step_cpu_ms p50={:.3} p95={:.3} max={:.3}, peak_rss={rss:.1}MiB, {fp}",
        median(&mut pass_walls),
        median(&mut pass_cpus),
        percentile(&all_steps, 0.50),
        percentile(&all_steps, 0.95),
        all_steps.last().copied().unwrap_or(0.0),
    );

    surface.stop();
    window.close();
}

fn count_editors(root: &NSView) -> (usize, usize) {
    let mut fields = Vec::new();
    let mut areas = Vec::new();
    collect(
        root,
        &|v| {
            v.downcast_ref::<NSTextField>()
                .is_some_and(|f| f.stringValue().to_string().starts_with("Field "))
        },
        &mut fields,
    );
    collect(
        root,
        &|v| {
            v.downcast_ref::<NSTextView>()
                .is_some_and(|t| !t.isFieldEditor() && t.string().to_string().starts_with("Area "))
        },
        &mut areas,
    );
    (fields.len(), areas.len())
}

fn run_mount_60(mtm: MainThreadMarker) {
    SHOW_INPUTS.store(false, Ordering::SeqCst);
    MOUNT_COUNT.store(2, Ordering::SeqCst);
    let (window, surface) = make_window(mtm, "mount_60");
    let root = surface.view();
    surface.load(platform::App::Rust(platform::Root::of::<Mount60Scene>()));
    pump(0.05);

    // Warm up with 2 inputs (1 single-line + 1 multiline).
    SHOW_INPUTS.store(true, Ordering::SeqCst);
    until("warmup 2 inputs", || count_editors(&root) == (1, 1));
    SHOW_INPUTS.store(false, Ordering::SeqCst);
    until("warmup cleared", || count_editors(&root) == (0, 0));
    pump(0.05);

    MOUNT_COUNT.store(60, Ordering::SeqCst);
    let mut walls = Vec::new();
    let mut cpus = Vec::new();
    let runs = 5;
    for run in 0..runs {
        let wall_start = Instant::now();
        let cpu_start = thread_cpu();
        SHOW_INPUTS.store(true, Ordering::SeqCst);
        until("60 inputs mounted", || count_editors(&root) == (30, 30));
        CATransaction::flush();
        walls.push(wall_start.elapsed().as_secs_f64() * 1000.0);
        cpus.push((thread_cpu() - cpu_start).as_secs_f64() * 1000.0);
        if run + 1 < runs {
            SHOW_INPUTS.store(false, Ordering::SeqCst);
            until("60 inputs cleared", || count_editors(&root) == (0, 0));
            pump(0.05);
        }
    }
    let rss = peak_rss_mib();
    let fp = phys_footprint_line();
    println!("bench mount_60: 60 inputs (30 single-line + 30 multiline), {runs} mounts");
    println!(
        "  wall_med={:.2}ms, cpu_med={:.2}ms, peak_rss={rss:.1}MiB, {fp}",
        median(&mut walls),
        median(&mut cpus),
    );

    surface.stop();
    window.close();
}

pub(super) fn run() {
    let scene = std::env::var("NSH_SCALED_INPUT_BENCH").unwrap_or_default();
    let mtm = MainThreadMarker::new().expect("the bench runs on the main thread");
    match scene.as_str() {
        "dialog_scale" => {
            let full_w = SIZE.0 - 24.0;
            run_animated_scene::<DialogScaleScene>(
                mtm,
                "dialog_scale",
                true,
                full_w,
                full_w * 0.955,
                |w, v| drawn(w, v).size.width,
            );
        }
        "translate" => {
            run_animated_scene::<TranslateScene>(mtm, "translate", false, 132.0, 12.0, |w, v| {
                drawn(w, v).origin.x
            });
        }
        "pointer_events_none" => {
            let full_w = SIZE.0 - 24.0;
            run_animated_scene::<PointerEventsNoneScene>(
                mtm,
                "pointer_events_none",
                false,
                full_w,
                full_w * 0.9,
                |w, v| drawn(w, v).size.width,
            );
        }
        "multiline_scroll" => run_multiline_scroll(mtm),
        "mount_60" => run_mount_60(mtm),
        other => panic!(
            "unknown NSH_SCALED_INPUT_BENCH={other:?}; expected one of: dialog_scale, translate, pointer_events_none, multiline_scroll, mount_60"
        ),
    }
}
