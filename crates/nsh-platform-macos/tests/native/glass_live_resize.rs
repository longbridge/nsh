//! A window's live resize sizes its glass a few times, not on every frame.
//! An `NSGlassEffectView` lays its SwiftUI content out again for each size
//! it is given, so through the drag a glass keeps the largest size it had
//! (grown in steps), its host clips it to the box, and the drag's end
//! gives it the box's size.
//!
//! The window has an app's usual glass: a sidebar as tall as the window, a
//! tab bar and a composer as wide as what the sidebar leaves, and a capsule
//! of a fixed size. It is ordered in without activating the app and
//! ignores the mouse.
//!
//! ```sh
//! NSH_GLASS_LIVE_RESIZE_BENCH=240 cargo test --release -p nsh-platform-macos \
//!     --test native -- --ignored
//! ```
//!
//! prints, for that many frames of a drag that widens and narrows the
//! window, how many times the glass changed size and what a frame cost the
//! main thread (resized, laid out, displayed and committed).

use std::{
    rc::Rc,
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

use nsh_core::{GlassEffect, LayoutAnimation, LayoutCurve, LayoutTransition, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{
        MainThreadMarker, MainThreadOnly, Message, msg_send, rc::Retained, runtime::AnyClass, sel,
    },
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSUserInterfaceItemIdentification,
        NSView, NSWindow, NSWindowOrderingMode, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
};

/// 1: the page has a glass button the window did not start with.
static BUTTON: AtomicU32 = AtomicU32::new(0);
/// The sidebar's width, which the app sets (a dragged divider).
static SIDEBAR: AtomicU32 = AtomicU32::new(260);
/// 1: the sidebar takes its width in a layout animation.
static ANIMATED: AtomicU32 = AtomicU32::new(0);

const SIZE: (f64, f64) = (900.0, 600.0);
/// The glass whose boxes follow the window's size.
const FLUID: [&str; 3] = ["sidebar", "tabs", "composer"];

fn glass(id: &'static str) -> View {
    view()
        .test_id(id)
        .glass_effect(GlassEffect::Regular)
        .rounded(px(20.0))
        .bg(rgba(0xffffff40))
}

#[component]
fn Scene() -> impl IntoElement {
    let button = signal(false);
    let sidebar = signal(SIDEBAR.load(Ordering::SeqCst) as f32);
    set_interval(Duration::from_millis(2), move || {
        let want = BUTTON.load(Ordering::SeqCst) == 1;
        if button.get_untracked() != want {
            button.set(want);
        }
        let width = SIDEBAR.load(Ordering::SeqCst) as f32;
        if sidebar.get_untracked() != width {
            if ANIMATED.load(Ordering::SeqCst) == 1 {
                animate_layout(LayoutAnimation {
                    update: Some(LayoutTransition::new(LayoutCurve::EaseInEaseOut, 400.0)),
                    ..Default::default()
                });
            }
            sidebar.set(width);
        }
    });
    view()
        .size_full()
        .flex_row()
        .bg(rgb(0x8ab4f8))
        .child(
            glass("sidebar")
                .flex_none()
                .w(move || Length::from(px(sidebar.get()))),
        )
        .child(
            view()
                .flex_1()
                .child(glass("tabs").h(px(44.0)))
                .child(
                    view()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap(px(12.0))
                        .child(glass("capsule").w(px(200.0)).h(px(36.0)))
                        .child(when(
                            move || button.get(),
                            || glass("button").h(px(40.0)).self_stretch(),
                        )),
                )
                .child(glass("composer").h(px(120.0))),
        )
}

fn pump(seconds: f64) {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < end, "{what} never happened");
        pump(0.002);
    }
}

fn find(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|v| v.to_string() == id)
    {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|v| find(&v, id))
}

/// The sizes of the box `id`, of the host that clips its glass, and of the
/// glass.
fn sizes(root: &NSView, id: &str) -> (NSSize, NSSize, NSSize) {
    let view = find(root, id).unwrap_or_else(|| panic!("{id}: no such box"));
    let host = view
        .subviews()
        .iter()
        .find(|v| {
            v.identifier()
                .is_some_and(|i| i.to_string() == "nsh.backdrop")
        })
        .unwrap_or_else(|| panic!("{id}: no backdrop"));
    let glass = host.subviews().firstObject().expect("the glass view");
    (view.frame().size, host.frame().size, glass.frame().size)
}

/// Whether the glass `id` covers its box, and its host clips it to the box.
fn covers(root: &NSView, id: &str) -> bool {
    let (view, host, glass) = sizes(root, id);
    host == view && glass.width >= view.width && glass.height >= view.height
}

/// Starts or ends `window`'s live resize as a drag of its edge does, which
/// tells its views, and those added and removed meanwhile.
fn live_resize(window: &NSWindow, start: bool) {
    // SAFETY: `open` checked the window has both, on the main thread.
    unsafe {
        if start {
            let _: () = msg_send![window, _startLiveResize];
        } else {
            let _: () = msg_send![window, _endLiveResize];
        }
    }
}

/// Resizes `window`'s content to `size` and waits for the layout at it.
fn resize(window: &NSWindow, root: &NSView, size: (f64, f64)) {
    window.setContentSize(NSSize::new(size.0, size.1));
    window.displayIfNeeded();
    until("the layout at the window's size", || {
        let (sidebar, _, _) = sizes(root, "sidebar");
        let (tabs, _, _) = sizes(root, "tabs");
        sidebar.height == size.1 && sidebar.width + tabs.width == size.0
    });
}

/// The window and its page, where there is glass and a live resize to
/// start.
fn open(mtm: MainThreadMarker) -> Option<(Retained<NSWindow>, Rc<platform::AppView>)> {
    // No `NSGlassEffectView`, and so no backdrop to size, before macOS 26.
    AnyClass::get(c"NSGlassEffectView")?;
    NSApplication::sharedApplication(mtm).finishLaunching();
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(SIZE.0, SIZE.1)),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Resizable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe { window.setReleasedWhenClosed(false) };
    // SAFETY: asking the window on the main thread.
    let drags: bool = unsafe {
        msg_send![&*window, respondsToSelector: sel!(_startLiveResize)]
            && msg_send![&*window, respondsToSelector: sel!(_endLiveResize)]
    };
    if !drags {
        window.close();
        return None;
    }
    window.setTitle(&NSString::from_str("NSH glass live resize"));
    window.setIgnoresMouseEvents(true);
    let surface = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (SIZE.0 as i32, SIZE.1 as i32),
            ..Default::default()
        },
    );
    window.setContentView(Some(&surface.view()));
    BUTTON.store(0, Ordering::SeqCst);
    SIDEBAR.store(260, Ordering::SeqCst);
    ANIMATED.store(0, Ordering::SeqCst);
    surface.load(platform::App::Rust(platform::Root::of::<Scene>()));
    window.orderFrontRegardless();
    let root = surface.view();
    until("the page mounting", || find(&root, "composer").is_some());
    resize(&window, &root, SIZE);
    Some((window, surface))
}

fn bench(frames: usize) {
    let mtm = MainThreadMarker::new().expect("the bench runs on the main thread");
    let Some((window, surface)) = open(mtm) else {
        println!("glass live resize bench: no glass or live resize on this macOS");
        return;
    };
    let root = surface.view();
    pump(0.3);
    let glass = |root: &NSView| FLUID.map(|id| sizes(root, id).2);
    let mut last = glass(&root);
    let mut changes = 0;
    let mut costs = Vec::with_capacity(frames);
    live_resize(&window, true);
    for frame in 0..frames {
        // 60 frames wider by 4 points each, then 60 narrower, and again.
        let step = frame % 120;
        let grown = if step < 60 { step + 1 } else { 119 - step } as f64 * 4.0;
        let size = (SIZE.0 + grown, SIZE.1 + grown / 2.0);
        let start = Instant::now();
        window.setContentSize(NSSize::new(size.0, size.1));
        window.displayIfNeeded();
        objc2_quartz_core::CATransaction::flush();
        costs.push(start.elapsed().as_secs_f64() * 1000.0);
        resize(&window, &root, size);
        let now = glass(&root);
        changes += now.iter().zip(&last).filter(|(a, b)| a != b).count();
        last = now;
    }
    let start = Instant::now();
    live_resize(&window, false);
    objc2_quartz_core::CATransaction::flush();
    let end = start.elapsed().as_secs_f64() * 1000.0;
    let now = glass(&root);
    let settled = now.iter().zip(&last).filter(|(a, b)| a != b).count();
    costs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let at = |q: f64| costs[((costs.len() as f64 * q).ceil() as usize).clamp(1, costs.len()) - 1];
    println!(
        "glass live resize bench: {frames} frames, {} glass views that follow the window",
        FLUID.len()
    );
    println!("  glass size changes: {changes} during the drag, {settled} at its end");
    println!(
        "  main-thread cost per frame: mean {:.2} ms, p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms; \
         the drag's end {end:.2} ms",
        costs.iter().sum::<f64>() / costs.len() as f64,
        at(0.5),
        at(0.95),
        at(1.0),
    );
    surface.stop();
    window.close();
}

pub(super) fn run() {
    if let Some(frames) = std::env::var("NSH_GLASS_LIVE_RESIZE_BENCH")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    {
        bench(frames);
        return;
    }
    let mtm = MainThreadMarker::new().expect("the check runs on the main thread");
    let Some((window, surface)) = open(mtm) else {
        println!("glass_live_resize: no glass or live resize on this macOS");
        return;
    };
    let root = surface.view();
    let exact = |what: &str| {
        for id in ["sidebar", "tabs", "composer", "capsule"] {
            let (view, host, glass) = sizes(&root, id);
            assert_eq!((host, glass), (view, view), "{id}: {what}");
        }
    };
    exact("a glass has its box's size");

    // Outside a drag the glass follows its box.
    resize(&window, &root, (SIZE.0 + 20.0, SIZE.1 + 10.0));
    exact("a resize that is not a drag sizes the glass");
    resize(&window, &root, SIZE);
    exact("a resize that is not a drag sizes the glass");

    live_resize(&window, true);
    // Narrower and shorter: the glass keeps its size, clipped to the box.
    let start = FLUID.map(|id| sizes(&root, id).2);
    for step in 1..=5 {
        let d = step as f64 * 30.0;
        resize(&window, &root, (SIZE.0 - d, SIZE.1 - d));
        for (id, start) in FLUID.iter().zip(&start) {
            assert!(covers(&root, id), "{id}: clipped to its smaller box");
            assert_eq!(sizes(&root, id).2, *start, "{id}: sized while it shrinks");
        }
    }
    // Wider and taller, 600 points past where it started: a few sizes.
    let mut last = start;
    let mut changes = [0; FLUID.len()];
    for step in 1..=75 {
        let d = step as f64 * 10.0 - 150.0;
        resize(&window, &root, (SIZE.0 + d, SIZE.1 + d));
        for (i, id) in FLUID.iter().enumerate() {
            assert!(covers(&root, id), "{id}: covers its larger box");
            let glass = sizes(&root, id).2;
            if glass != last[i] {
                changes[i] += 1;
                last[i] = glass;
            }
        }
    }
    for (id, changes) in FLUID.iter().zip(changes) {
        assert!(
            (1..=4).contains(&changes),
            "{id}: sized {changes} times in 75 frames"
        );
    }
    let (view, _, glass) = sizes(&root, "capsule");
    assert_eq!(glass, view, "a box that keeps its size keeps its glass");

    // A glass made during the drag is the same.
    BUTTON.store(1, Ordering::SeqCst);
    until("the button mounting", || find(&root, "button").is_some());
    until("the button's layout", || {
        sizes(&root, "button").0.width > 0.0
    });
    resize(&window, &root, (SIZE.0 + 700.0, SIZE.1));
    assert!(covers(&root, "button"), "a glass made in the drag covers");
    resize(&window, &root, (SIZE.0 + 100.0, SIZE.1));
    assert!(
        covers(&root, "button"),
        "a glass made in the drag is clipped"
    );
    let (view, _, glass) = sizes(&root, "button");
    assert!(
        glass.width > view.width,
        "its glass waits for the drag's end"
    );

    live_resize(&window, false);
    exact("the drag's end gives the glass its box's size");
    let (view, host, glass) = sizes(&root, "button");
    assert_eq!((host, glass), (view, view), "button: after the drag");

    // A glass removed during a drag goes with its view. One mounted again
    // in the same drag, and a view taken out of the window and put back,
    // are sized as any other in it.
    live_resize(&window, true);
    resize(&window, &root, (SIZE.0 + 300.0, SIZE.1 + 40.0));
    BUTTON.store(0, Ordering::SeqCst);
    until("the button's removal", || find(&root, "button").is_none());
    BUTTON.store(1, Ordering::SeqCst);
    until("the button mounting again", || {
        find(&root, "button").is_some() && sizes(&root, "button").0.width > 0.0
    });
    let tabs = find(&root, "tabs").expect("the tab bar");
    // SAFETY: reading the superview on the main thread.
    let column = unsafe { tabs.superview() }.expect("the tab bar's column");
    tabs.removeFromSuperview();
    column.addSubview_positioned_relativeTo(&tabs, NSWindowOrderingMode::Below, None);
    resize(&window, &root, (SIZE.0 + 500.0, SIZE.1 + 40.0));
    for id in ["button", "tabs"] {
        assert!(covers(&root, id), "{id}: covers its box when back");
        let (view, _, glass) = sizes(&root, id);
        assert!(glass.width > view.width, "{id}: a step ahead when back");
    }
    resize(&window, &root, SIZE);
    live_resize(&window, false);
    exact("a second drag ends at the boxes' sizes");
    let (view, host, glass) = sizes(&root, "button");
    assert_eq!((host, glass), (view, view), "button: after its drag");

    // A layout animation still running as a drag ends keeps the glass it
    // took as it started: its last frame gives the glass its box's size.
    live_resize(&window, true);
    ANIMATED.store(1, Ordering::SeqCst);
    SIDEBAR.store(400, Ordering::SeqCst);
    until("the sidebar's animation", || {
        sizes(&root, "sidebar").2.width > 400.0
    });
    let (view, _, before) = sizes(&root, "sidebar");
    live_resize(&window, false);
    // Reduced motion gives the sidebar its width at once.
    if view.width < 400.0 {
        let glass = sizes(&root, "sidebar").2;
        assert_eq!(glass, before, "a drag's end leaves an animating glass");
    }
    until("the animation's end", || {
        sizes(&root, "sidebar").0.width == 400.0
    });
    pump(0.1);
    exact("an animation's last frame gives the glass its box's size");
    ANIMATED.store(0, Ordering::SeqCst);

    // The app's own resizes (a dragged divider) are not the window's.
    for width in [300, 340, 280] {
        SIDEBAR.store(width, Ordering::SeqCst);
        until("the sidebar's width", || {
            sizes(&root, "sidebar").0.width == width as f64
        });
        exact("the app's resize sizes the glass");
    }

    surface.stop();
    window.close();
    println!("glass_live_resize: glass is sized a few times in a drag, and at its end");
}
