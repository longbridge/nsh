//! A box with a backdrop (glass, or a blur where AppKit has no glass) whose
//! only child is a text draws the text over the backdrop: the text is not a
//! leaf layer in the box's own layer, which AppKit draws below the backdrop
//! view in process (the scripts' screenshots), where glass hid it and a
//! blur veiled it.
use std::{
    sync::atomic::{AtomicU8, Ordering},
    time::{Duration, Instant},
};

use nsh_core::{GlassEffect, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{
        MainThreadMarker, MainThreadOnly, Message, msg_send,
        rc::Retained,
        runtime::{AnyClass, NSObjectProtocol},
    },
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};

// Drive style changes on the same mounted pill from the native check.
static MODE: AtomicU8 = AtomicU8::new(0);

fn pill(id: &'static str, glass: bool, label: &'static str) -> AnyElement {
    let v = view()
        .test_id(id)
        .flex_row()
        .items_center()
        .h(px(32.0))
        .px(px(14.0))
        .rounded(px(16.0))
        .bg(rgba(0xffffff40))
        .backdrop_blur(20.0);
    let v = if glass {
        let mode = signal(0u8);
        set_interval(Duration::from_millis(10), move || {
            let next = MODE.load(Ordering::Relaxed);
            if mode.get_untracked() != next {
                mode.set(next);
            }
        });
        v.glass_effect(GlassEffect::Regular)
            .style_with(move |style| match mode.get() {
                0 => style,
                2 => style.overflow_hidden().glass_effect(GlassEffect::None),
                _ => style.overflow_hidden(),
            })
            .macos_backdrop(move || (mode.get() == 3).then(Default::default))
    } else {
        v
    };
    // No `testID` on the text: it would keep the text a view anyway.
    v.child(text(label).text_size(px(13.0)).text_color(rgb(0x000000)))
        .into_element()
}

#[component]
fn Pills() -> impl IntoElement {
    view()
        .flex_1()
        .p(px(24.0))
        .gap(px(16.0))
        .items_start()
        .bg(rgb(0x8ab4f8))
        .child(pill("glass", true, "Only text"))
        .child(pill("blur", false, "Blurred text"))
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

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.001));
    }
}

/// Pixels in `pill` (drawn in process with the rest of `root`) dark enough
/// to be the black text: none where a backdrop covers it.
fn dark_pixels(root: &NSView, pill: &NSView) -> usize {
    root.displayIfNeeded();
    let bounds = root.bounds();
    let rep = root
        .bitmapImageRepForCachingDisplayInRect(bounds)
        .expect("bitmap");
    root.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
    let scale = rep.pixelsWide() as f64 / bounds.size.width;
    let r = pill.convertRect_toView(pill.bounds(), Some(root));
    let top = if root.isFlipped() {
        r.origin.y
    } else {
        bounds.size.height - r.origin.y - r.size.height
    };
    let (x0, x1) = (
        (r.origin.x * scale) as isize,
        ((r.origin.x + r.size.width) * scale) as isize,
    );
    let (y0, y1) = (
        (top * scale) as isize,
        ((top + r.size.height) * scale) as isize,
    );
    let mut dark = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let Some(c) = rep.colorAtX_y(x, y) else {
                continue;
            };
            let luma =
                0.299 * c.redComponent() + 0.587 * c.greenComponent() + 0.114 * c.blueComponent();
            if luma < 0.25 {
                dark += 1;
            }
        }
    }
    dark
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    // SAFETY: created on the main thread and retained until after close.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(320.0, 200.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (320, 200),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    app.load(platform::App::Rust(platform::Root::of::<Pills>()));
    window.orderFront(None);
    let root = app.view();
    until("pills mounted", || {
        find(&root, "glass").is_some() && find(&root, "blur").is_some()
    });
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.5));
    for id in ["glass", "blur"] {
        let pill = find(&root, id).unwrap();
        let subviews = pill.subviews();
        assert!(
            subviews.count() >= 2,
            "{id}: the text starts beside the backdrop"
        );
        // Text shows up as dark pixels once its raster is in.
        until(&format!("{id}: text drawn over the backdrop"), || {
            dark_pixels(&root, &pill) > 20
        });
    }
    if AnyClass::get(c"NSGlassEffectView").is_some() {
        let pill = find(&root, "glass").unwrap();
        let text = pill.subviews().lastObject().expect("visible text");
        // Visible -> clipped -> blur -> glass -> material -> glass -> visible.
        for mode in [1, 2, 1, 3, 1, 0] {
            MODE.store(mode, Ordering::Relaxed);
            until("text mounted in the requested backdrop", || {
                let children = pill.subviews();
                let host = children.firstObject().expect("backdrop");
                let glass = host
                    .subviews()
                    .firstObject()
                    .filter(|v| v.isKindOfClass(AnyClass::get(c"NSGlassEffectView").unwrap()));
                if mode != 1 {
                    return glass.is_some() == (mode == 0)
                        && children.count() == 2
                        && children.lastObject().as_deref() == Some(&*text);
                }
                let Some(glass) = glass else { return false };
                // SAFETY: we checked this object's runtime class above.
                let content: Option<Retained<NSView>> = unsafe { msg_send![&*glass, contentView] };
                let Some(content) = content else { return false };
                if children.count() != 1
                    || content.subviews().count() != 1
                    || content.subviews().firstObject().as_deref() != Some(&*text)
                {
                    return false;
                }
                let center = NSPoint::new(
                    text.bounds().size.width / 2.0,
                    text.bounds().size.height / 2.0,
                );
                assert_eq!(
                    host.hitTest(text.convertPoint_toView(center, Some(&pill)))
                        .as_deref(),
                    Some(&*text)
                );
                assert!(
                    host.hitTest(NSPoint::new(1.0, 1.0)).is_none(),
                    "decoration took the hit"
                );
                true
            });
        }
    }
    app.stop();
    window.close();
    println!("backdrop_text: a lone text draws over glass and blur");
}
