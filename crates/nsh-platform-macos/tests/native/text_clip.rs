//! A text that is a view of its own (it has a background, a `testID`, a
//! listener...) clips to its box only with `overflow-hidden`: its layer
//! does not mask to its bounds otherwise, so a `whitespace-nowrap` line
//! shows past the box, as a leaf text's does. Each layer that masks to its
//! bounds costs the window server a scissor rectangle: a dense table of
//! such texts went past the GPU's limit and the window flickered.

use std::time::{Duration, Instant};

use nsh_core::prelude::*;
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextGetData, CGColorSpace, CGImageAlphaInfo,
    CGImageByteOrderInfo,
};
use objc2_quartz_core::CALayer;

/// The row holding the nowrap text, which is narrower than its line.
const ROW: (usize, usize) = (240, 30);
const NOWRAP_WIDTH: f32 = 60.0;

fn label(id: &str) -> Text {
    text("Orders")
        .test_id(id)
        .w(px(120.0))
        .h(px(24.0))
        .bg(rgb(0xeeeeee))
        .rounded(px(6.0))
}

#[component]
fn Scene() -> impl IntoElement {
    view()
        .size_full()
        .flex_col()
        .p(px(8.0))
        .child(label("plain"))
        .child(label("clipped").overflow_hidden())
        .child(
            view()
                .test_id("row")
                .w(px(ROW.0 as f32))
                .h(px(ROW.1 as f32))
                .child(
                    text("WWWWWWWWWWWWWWWW")
                        .test_id("nowrap")
                        .w(px(NOWRAP_WIDTH))
                        .whitespace_nowrap()
                        .text_size(px(16.0))
                        .text_color(rgb(0xff0000))
                        .bg(rgb(0xffffff)),
                ),
        )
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

fn layer_of(root: &NSView, id: &str) -> Retained<CALayer> {
    let layer = find(root, id).and_then(|v| v.layer());
    layer.unwrap_or_else(|| panic!("{id} has no layer"))
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
    }
}

/// Red pixels right of `from` (in points, one pixel each) when `layer` is
/// rendered into a bitmap of the row's size.
fn red_right_of(layer: &CALayer, from: usize) -> usize {
    let (w, h) = ROW;
    let space = CGColorSpace::new_device_rgb().unwrap();
    // SAFETY: Core Graphics allocates and owns the pixel buffer while read.
    unsafe {
        let context = CGBitmapContextCreate(
            std::ptr::null_mut(),
            w,
            h,
            8,
            w * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0,
        )
        .unwrap();
        layer.renderInContext(&context);
        let data = std::slice::from_raw_parts(
            CGBitmapContextGetData(Some(&context)).cast::<u8>(),
            w * h * 4,
        );
        data.as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(i, p)| i % w > from && p[0] > 180 && p[1] < 90 && p[3] > 180)
            .count()
    }
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    // SAFETY: main-thread creation; retained until after close.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(120.0, 120.0), NSSize::new(320.0, 200.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the retained window is closed explicitly below.
    unsafe { window.setReleasedWhenClosed(false) };
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (320, 200),
            ..Default::default()
        },
    );
    let root = app.view();
    window.setContentView(Some(&root));
    window.orderFront(None);
    app.load(platform::App::Rust(platform::Root::of::<Scene>()));

    until("the texts are laid out", || {
        [
            ("plain", 120.0),
            ("clipped", 120.0),
            ("nowrap", NOWRAP_WIDTH),
        ]
        .iter()
        .all(|&(id, w)| {
            find(&root, id)
                .and_then(|v| v.layer())
                .is_some_and(|l| l.frame().size.width == w as f64)
        })
    });
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.2));

    let plain = layer_of(&root, "plain");
    assert!(
        !plain.masksToBounds() && plain.mask().is_none(),
        "a text that does not clip must not mask its layer"
    );
    assert!(
        plain.cornerRadius() > 0.0,
        "its background keeps its corners"
    );
    assert!(
        layer_of(&root, "clipped").masksToBounds(),
        "an `overflow-hidden` text masks its layer to its bounds"
    );

    let nowrap = layer_of(&root, "nowrap");
    assert!(
        !nowrap.masksToBounds(),
        "a nowrap text that does not clip must not mask its layer"
    );
    let row = layer_of(&root, "row");
    row.displayIfNeeded();
    let past = red_right_of(&row, NOWRAP_WIDTH as usize + 4);
    assert!(
        past > 20,
        "the nowrap line must show past its box, {past} red pixels there"
    );

    println!("text_clip: texts mask to their bounds only with overflow-hidden");
    app.stop();
    window.close();
}
