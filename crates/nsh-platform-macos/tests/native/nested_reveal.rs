//! Tab, faster than the scrolls it starts, along a horizontal list inside a
//! horizontal scroll view: once they end, the item that has the focus shows
//! whole in both, whichever way the list is laid out.
//!
//! `NSH_NESTED_REVEAL_CHECK_ONLY=1` runs this check alone.
use nsh_core::prelude::*;
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly},
    objc2_app_kit::{NSApplication, NSBackingStoreType, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSPoint, NSRect, NSSize},
};

use super::right_to_left_tab::{find, focused, pump, tab, until};

/// Eight items of 100 in 300, 200 into the content of a scroll view of 200.
fn row(name: &'static str, direction: LayoutDirection) -> impl IntoElement {
    let space = || view().w(px(200.0)).h(px(28.0)).flex_shrink_0();
    scroll()
        .horizontal()
        .direction(LayoutDirection::Ltr)
        .test_id(&format!("{name}-outer"))
        .w(px(200.0))
        .h(px(28.0))
        .child(space())
        .child(
            list(8, move |at| {
                view()
                    .test_id(&format!("{name}{}", at.index() + 1))
                    .w(px(100.0))
                    .h(px(28.0))
                    .on_press(|| {})
            })
            .horizontal()
            .estimated_item_size(px(100.0))
            .direction(direction)
            .test_id(&format!("{name}-list"))
            .flex_shrink_0()
            .w(px(300.0))
            .h(px(28.0)),
        )
        .child(space())
}

#[component]
fn Page() -> impl IntoElement {
    view()
        .size_full()
        .p(px(12.0))
        .gap(px(6.0))
        .child(row("L", LayoutDirection::Ltr))
        .child(row("R", LayoutDirection::Rtl))
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    // SAFETY: a plain titled window, released by its owner.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(360.0, 120.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the retained window owns its lifetime after close.
    unsafe { window.setReleasedWhenClosed(false) };
    let view = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (360, 120),
            ..Default::default()
        },
    );
    let root = view.view();
    window.setContentView(Some(&root));
    view.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    until("the page mounts", || {
        ["L2", "R2"].iter().all(|id| find(&root, id).is_some())
    });
    pump(100);

    // The left and right edges of `id` in the window.
    let place = |id: &str| {
        let view = find(&root, id)?;
        let rect = view.convertRect_toView(view.bounds(), None);
        Some((rect.origin.x, rect.origin.x + rect.size.width))
    };
    // Along both rows without a rest between them: a locked Mac gives the
    // scrolls that run now a few frames, and may give later ones none.
    for name in ["L", "R"] {
        let first = find(&root, &format!("{name}1")).unwrap();
        assert!(window.makeFirstResponder(Some(&first)));
        for _ in 1..6 {
            tab(&window, false);
            pump(30);
        }
        assert_eq!(focused(&window), Some(format!("{name}6")));
    }
    let places = || ["L6", "R6"].map(|id| place(id).expect("the item with the focus"));
    let (mut last, mut still) = (places(), 0);
    for _ in 0..40 {
        pump(250);
        let now = places();
        still = if now == last { still + 1 } else { 0 };
        last = now;
        if still == 4 {
            break;
        }
    }
    for (name, (left, right)) in ["L", "R"].into_iter().zip(last) {
        for around in ["list", "outer"] {
            let (start, end) = place(&format!("{name}-{around}")).unwrap();
            assert!(
                left >= start - 0.5 && right <= end + 0.5,
                "{name}6 rests at {left}..{right}, its {around} shows {start}..{end}"
            );
        }
    }
    window.close();
    println!("nested reveal: ok");
}
