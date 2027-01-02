//! `sample_backdrop` in a popover reads what the popover shows under the
//! reader: its views are in a panel of their own, whose layers are not in the
//! window's tree. Readers alone and side by side (they share one picture), in
//! the popover and in the window below it, which reads its own views as
//! before; and again after what is under them changes.
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use nsh_base::popover;
use nsh_core::{prelude::*, shader::Shader};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextGetData, CGColorSpace, CGContext, CGImageAlphaInfo,
    CGImageByteOrderInfo,
};
use objc2_quartz_core::CALayer;

/// Whether the left half under the readers is blue rather than red, in the
/// window and in the popovers.
static WINDOW_BLUE: AtomicBool = AtomicBool::new(false);
static POPOVER_BLUE: AtomicBool = AtomicBool::new(false);

/// Red and green trade places, so that only the shader's own frame passes.
const SWAPPED: &str = "fn shade(uv: vec2f) -> vec4f { let c = sample_backdrop(uv); return vec4f(c.g, c.r, c.b, c.a); }";

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const YELLOW: [u8; 4] = [255, 255, 0, 255];

fn reader(id: &'static str, left: f32, width: f32) -> AnyElement {
    shader_effect()
        .test_id(id)
        .source(Shader::compile(SWAPPED).unwrap())
        .absolute()
        .left(px(left))
        .top(px(10.0))
        .w(px(width))
        .h(px(20.0))
        .into_element()
}

/// 120 × 40 points, its left half red (or blue) and its right half green
/// over yellow, under `readers`.
fn halves(blue: Signal<bool>, readers: Vec<AnyElement>) -> AnyElement {
    view()
        .w(px(120.0))
        .h(px(40.0))
        .bg(rgb(0x00ff00))
        .child(
            view()
                .absolute()
                .left(px(0.0))
                .top(px(0.0))
                .w(px(60.0))
                .h(px(40.0))
                .bg(rgb(0xff0000))
                .style_when(blue, |s| s.bg(rgb(0x0000ff))),
        )
        .child(
            view()
                .absolute()
                .left(px(60.0))
                .top(px(20.0))
                .w(px(60.0))
                .h(px(20.0))
                .bg(rgb(0xffff00)),
        )
        .children(readers)
        .into_element()
}

#[component]
fn Page() -> impl IntoElement {
    let (window_blue, blue) = (signal(false), signal(false));
    set_interval(Duration::from_millis(5), move || {
        for (shown, next) in [(window_blue, &WINDOW_BLUE), (blue, &POPOVER_BLUE)] {
            let next = next.load(Ordering::SeqCst);
            if shown.get_untracked() != next {
                shown.set(next);
            }
        }
    });
    let popover = |content: AnyElement| {
        popover()
            .default_open(true)
            .close_on_press_outside(false)
            .trigger(view().w(px(80.0)).h(px(24.0)))
            .child(content)
    };
    view()
        .size_full()
        .p(px(20.0))
        .child(halves(
            window_blue,
            vec![
                reader("window-left", 5.0, 50.0),
                reader("window-right", 65.0, 50.0),
            ],
        ))
        .child(popover(halves(blue, vec![reader("alone", 10.0, 100.0)])))
        .child(popover(halves(
            blue,
            vec![reader("left", 5.0, 50.0), reader("right", 65.0, 50.0)],
        )))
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

/// The view `id`, in `window` or in a panel over it, as `panel` says.
fn view_in(window: &NSWindow, id: &str, panel: bool) -> Option<Retained<NSView>> {
    if !panel {
        return find(&*window.contentView()?, id);
    }
    NSApplication::sharedApplication(MainThreadMarker::from(window))
        .windows()
        .iter()
        .filter(|w| w.parentWindow().as_deref() == Some(window))
        .find_map(|w| find(&*w.contentView()?, id))
}

/// The quarters of the shader's frame: top left, top right, bottom left and
/// bottom right.
fn quarters(view: &NSView) -> Option<[[u8; 4]; 4]> {
    // SAFETY: the main thread owns the layer tree.
    let layer: Retained<CALayer> = unsafe { view.layer()?.sublayers() }?
        .iter()
        .find(|l| l.zPosition() >= 1.0e6)?;
    let space = CGColorSpace::new_device_rgb()?;
    let mut pixels = [0u8; 16];
    // SAFETY: the four pixels outlive the context, which draws into them.
    unsafe {
        let context = CGBitmapContextCreate(
            pixels.as_mut_ptr().cast(),
            2,
            2,
            8,
            8,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0,
        )?;
        let size = layer.bounds().size;
        CGContext::scale_ctm(Some(&context), 2.0 / size.width, 2.0 / size.height);
        layer.renderInContext(&context);
        debug_assert!(!CGBitmapContextGetData(Some(&context)).is_null());
    }
    let at = |i: usize| [0, 1, 2, 3].map(|c| pixels[i * 4 + c]);
    // Rendered on its own, a layer of a flipped tree comes out bottom up.
    Some([at(2), at(3), at(0), at(1)])
}

/// Waits until reader `id`'s frame shows `expected` ([`quarters`]).
fn shows(window: &NSWindow, id: &str, panel: bool, expected: [[u8; 4]; 4]) {
    let near = |(a, b): (&[u8; 4], &[u8; 4])| a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 4);
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let seen = view_in(window, id, panel).and_then(|v| quarters(&v));
        if seen.is_some_and(|seen| seen.iter().zip(&expected).all(near)) {
            return;
        }
        assert!(
            Instant::now() < end,
            "popover_backdrop: {id} shows {seen:?}, not {expected:?}"
        );
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
    }
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("main thread");
    NSApplication::sharedApplication(mtm).finishLaunching();
    // SAFETY: created on the main thread and kept until it closes below.
    let window = unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(240.0, 240.0), NSSize::new(320.0, 240.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window
    };
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (320, 240),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    app.load(platform::App::Rust(platform::Root::of::<Page>()));
    crate::test_window::show_background(&window);
    // Red shows as green and green as red; blue and yellow stay. The window
    // changes alone, then the popovers alone, then both.
    for (window_blue, popover_blue) in [(false, false), (true, false), (true, true), (false, false)]
    {
        WINDOW_BLUE.store(window_blue, Ordering::SeqCst);
        POPOVER_BLUE.store(popover_blue, Ordering::SeqCst);
        let left = |blue| if blue { BLUE } else { GREEN };
        let (below, over) = (left(window_blue), left(popover_blue));
        let right = [RED, RED, YELLOW, YELLOW];
        shows(&window, "window-left", false, [below; 4]);
        shows(&window, "window-right", false, right);
        shows(&window, "alone", true, [over, RED, over, YELLOW]);
        shows(&window, "left", true, [over; 4]);
        shows(&window, "right", true, right);
    }
    app.stop();
    window.close();
    println!("popover_backdrop: readers in popovers and below them read their own window");
}
