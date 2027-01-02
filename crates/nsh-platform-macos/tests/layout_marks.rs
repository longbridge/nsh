//! Which of an app's views AppKit may lay out. AppKit marks a view for
//! layout each time its frame changes size, and the window then walks its
//! whole view tree before the next commit, every frame while views resize
//! (a scrolling table's cells). A view whose subviews are all the app's
//! keeps no such mark: nsh places them itself. One holding a hosted AppKit
//! view keeps it, so AppKit lays that view out. AppKit views live on the
//! main thread, so this test runs without libtest's harness.

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
#[path = "support/window.rs"]
mod test_window;

#[cfg(target_os = "macos")]
mod macos {
    use std::time::{Duration, Instant};

    use nsh_core::{element::Root, geometry::point, prelude::*};
    use nsh_platform_macos::{
        AppOptions, AppView,
        objc2::{
            AnyThread, MainThreadMarker, MainThreadOnly, Message, msg_send,
            rc::{Retained, autoreleasepool},
        },
        objc2_app_kit::{
            NSAccessibility, NSApplication, NSBackingStoreType, NSTrackingArea,
            NSTrackingAreaOptions, NSView, NSWindow, NSWindowStyleMask,
        },
        objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
    };

    fn tracking_dirty(view: &NSView) -> isize {
        // SAFETY: internal NSView getter returning NSInteger on the main thread.
        unsafe { msg_send![view, _trackingAreasDirty] }
    }

    fn clear_tracking_dirty(view: &NSView) {
        // SAFETY: internal NSView setter clearing the dirty flag on the main thread.
        let _: () = unsafe { msg_send![view, _setTrackingAreasDirty: 0usize] };
    }

    /// A box holding a text, plus a scroll view whose `NshContainer` holds a
    /// resizable row (and optionally a deeper tree when benchmarking).
    #[component]
    fn Boxes() -> impl IntoElement {
        let bench = std::env::var_os("NSH_LAYOUT_MARKS_BENCH").is_some();
        let scroller = element_ref();
        let scrolled = std::cell::Cell::new(false);
        set_interval(Duration::from_millis(5), move || {
            if !scrolled.replace(true) {
                scroller.scroll_to(point(px(0.0), px(40.0)), false);
            }
        });
        let mut s = scroll()
            .element_ref(&scroller)
            .test_id("scroll")
            .w(px(360.0))
            .h(px(200.0))
            .child(
                view()
                    .test_id("row")
                    .w(px(320.0))
                    .h(px(32.0))
                    .child(text("Streaming row")),
            )
            // Overflow the 200pt viewport so scrolling mounts `NshScrollOverlay`
            // and exercises its layout / tracking-dirty overrides.
            .child(view().w(px(320.0)).h(px(400.0)));
        if bench {
            // 18-level nested subtree + 200 rows to mirror a long chat / table view.
            let mut deep = view().w(px(200.0)).h(px(20.0)).child(text("Leaf"));
            for _ in 0..18 {
                deep = view().child(deep);
            }
            s = s.child(deep).children((0..200).map(|i| {
                view()
                    .w(px(320.0))
                    .h(px(28.0))
                    .child(text(format!("Row {i}")))
                    .into_element()
            }));
        }
        view()
            .child(
                view()
                    .test_id("box")
                    .w(px(120.0))
                    .h(px(40.0))
                    .child(text("Orders")),
            )
            .child(s)
    }

    /// Runs the main run loop until `done` holds, for at most 5 s.
    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "{what} never happened");
            let soon = NSDate::dateWithTimeIntervalSinceNow(0.02);
            NSRunLoop::currentRunLoop().runUntilDate(&soon);
        }
    }

    /// The view with accessibility identifier `id` under `view`.
    fn find(view: &NSView, id: &str) -> Option<Retained<NSView>> {
        if view
            .accessibilityIdentifier()
            .is_some_and(|i| i.to_string() == id)
        {
            return Some(view.retain());
        }
        view.subviews().iter().find_map(|c| find(&c, id))
    }

    pub(super) fn run() {
        let mtm = MainThreadMarker::new().expect("the main thread");
        let _app = NSApplication::sharedApplication(mtm);
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(400.0, 300.0));
        // SAFETY: a plain titled window, released by the test's end.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Titled,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        let app = AppView::new(
            mtm,
            AppOptions {
                size: (400, 300),
                ..AppOptions::default()
            },
        );
        let root = app.view();
        window.setContentView(Some(&root));
        crate::test_window::show_background(&window);
        app.load(Root::of::<Boxes>().into());
        until("the first mount", || find(&root, "box").is_some());
        let boxed = find(&root, "box").expect("the box");

        // Resized, as nsh resizes it: AppKit marks it, and neither the layout
        // mark nor the tracking-area dirty flag is kept on a pure NSH view.
        clear_tracking_dirty(&boxed);
        boxed.setFrameSize(NSSize::new(160.0, 48.0));
        assert!(
            !boxed.needsLayout(),
            "a view of the app's own kept AppKit's layout mark"
        );
        assert_eq!(
            tracking_dirty(&boxed),
            0,
            "a pure NSH view dirtied tracking areas on setFrameSize:"
        );
        boxed.setFrameOrigin(NSPoint::new(4.0, 6.0));
        assert_eq!(
            tracking_dirty(&boxed),
            0,
            "a pure NSH view dirtied tracking areas on setFrameOrigin:"
        );
        boxed.setNeedsLayout(true);
        assert!(
            !boxed.needsLayout(),
            "a view of the app's own kept AppKit's layout mark"
        );

        // An explicit tracking area added to a pure NSH view keeps tracking
        // dirtying active until removed.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                NSTrackingAreaOptions::MouseEnteredAndExited
                    | NSTrackingAreaOptions::ActiveAlways
                    | NSTrackingAreaOptions::InVisibleRect,
                Some(&boxed),
                None,
            )
        };
        boxed.addTrackingArea(&area);
        clear_tracking_dirty(&boxed);
        boxed.setFrameSize(NSSize::new(164.0, 48.0));
        assert_ne!(
            tracking_dirty(&boxed),
            0,
            "an NSH view with its own tracking area lost tracking-area dirtying"
        );
        boxed.removeTrackingArea(&area);
        clear_tracking_dirty(&boxed);
        boxed.setFrameSize(NSSize::new(160.0, 48.0));
        assert_eq!(
            tracking_dirty(&boxed),
            0,
            "an NSH view kept dirtying tracking areas after removing its tracking area"
        );

        // A hosted AppKit view in it: AppKit lays it out and refreshes its
        // tracking areas.
        let hosted = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(10.0, 10.0)),
        );
        boxed.addSubview(&hosted);
        clear_tracking_dirty(&boxed);
        boxed.setFrameSize(NSSize::new(170.0, 48.0));
        assert!(
            boxed.needsLayout(),
            "a view holding a hosted view lost its layout mark"
        );
        assert_ne!(
            tracking_dirty(&boxed),
            0,
            "a view holding a hosted view lost tracking-area dirtying"
        );

        // A scroll view's `NshContainer` holding only NSH children keeps no
        // layout mark and no tracking-area dirty mark when its child resizes,
        // moves, or its bounds change.
        until("the scroll mount", || find(&root, "row").is_some());
        let scroll = find(&root, "scroll").expect("the scroll view");
        let container = scroll
            .subviews()
            .iter()
            .find(|v| v.class().name().to_str() == Ok("NshContainer"))
            .expect("the scroll view's NshContainer");
        let row = find(&scroll, "row").expect("the scroll row");
        window.layoutIfNeeded();
        assert!(!container.needsLayout());
        clear_tracking_dirty(&scroll);
        clear_tracking_dirty(&container);
        clear_tracking_dirty(&row);

        if std::env::var_os("NSH_LAYOUT_MARKS_BENCH").is_some() {
            let mut dirty_hits = 0usize;
            let mut tracking_hits = 0usize;
            let start = Instant::now();
            for step in 0u32..200 {
                let h = if step % 2 == 0 { 48.0 } else { 32.0 };
                row.setFrameSize(NSSize::new(320.0, h));
                if container.needsLayout() {
                    dirty_hits += 1;
                }
                if tracking_dirty(&row) != 0 || tracking_dirty(&container) != 0 {
                    tracking_hits += 1;
                }
                window.layoutIfNeeded();
            }
            let elapsed_us = start.elapsed().as_micros();
            println!(
                "layout_marks bench: 200 resizes elapsed_us={elapsed_us} \
                 container_needs_layout_hits={dirty_hits}/200 \
                 tracking_dirty_hits={tracking_hits}/200"
            );
        }

        row.setFrameSize(NSSize::new(320.0, 64.0));
        assert!(
            !container.needsLayout(),
            "a scroll NshContainer kept AppKit's layout mark after a child resized"
        );
        assert_eq!(
            tracking_dirty(&row),
            0,
            "a pure NSH row inside NshContainer dirtied tracking areas on resize"
        );
        container.setBoundsOrigin(NSPoint::new(0.0, 12.0));
        assert_eq!(
            tracking_dirty(&container),
            0,
            "a pure NSH scroll container dirtied tracking areas on setBoundsOrigin:"
        );
        // An overflowing scroll view mounts `NshScrollOverlay` on scroll; it
        // must not count as a foreign view or dirty layout / tracking areas
        // when resized.
        until("NshScrollOverlay mount", || {
            scroll
                .subviews()
                .iter()
                .any(|v| v.class().name().to_str() == Ok("NshScrollOverlay"))
        });
        let overlay = scroll
            .subviews()
            .iter()
            .find(|v| v.class().name().to_str() == Ok("NshScrollOverlay"))
            .expect("overflowing scroll view must mount NshScrollOverlay");
        clear_tracking_dirty(&overlay);
        overlay.setFrameSize(NSSize::new(362.0, 200.0));
        assert!(
            !overlay.needsLayout(),
            "NshScrollOverlay kept AppKit's layout mark on resize"
        );
        assert_eq!(
            tracking_dirty(&overlay),
            0,
            "NshScrollOverlay dirtied tracking areas on resize"
        );
        scroll.setFrameSize(NSSize::new(362.0, 200.0));
        assert_eq!(
            tracking_dirty(&scroll),
            0,
            "a pure NSH scroll view with NshScrollOverlay dirtied tracking areas on resize"
        );
        container.setNeedsLayout(true);
        assert!(
            !container.needsLayout(),
            "a scroll NshContainer without foreign subviews kept AppKit's layout mark"
        );

        // A foreign view hosted inside a child keeps its direct host's layout
        // mark without dirtying the enclosing container's layout, while
        // propagating tracking-area dirtying up through `container` and `scroll`
        // so scrolling moves the foreign view's tracking areas too.
        let child_foreign = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(20.0, 12.0)),
        );
        row.addSubview(&child_foreign);
        window.layoutIfNeeded();
        clear_tracking_dirty(&row);
        clear_tracking_dirty(&container);
        row.setFrameSize(NSSize::new(320.0, 72.0));
        assert!(
            row.needsLayout(),
            "a child hosting a foreign view inside NshContainer lost its layout mark"
        );
        assert!(
            !container.needsLayout(),
            "a grandchild foreign view unnecessarily dirtied NshContainer"
        );
        assert_ne!(
            tracking_dirty(&row),
            0,
            "a child hosting a foreign view lost tracking-area dirtying"
        );
        container.setBoundsOrigin(NSPoint::new(0.0, 24.0));
        assert_ne!(
            tracking_dirty(&container),
            0,
            "an NshContainer with a grandchild foreign view lost tracking-area dirtying on scroll"
        );
        window.layoutIfNeeded();
        assert!(
            !row.needsLayout(),
            "AppKit failed to traverse clean NshContainer to lay out grandchild host"
        );
        // Removing the grandchild foreign view restores zero tracking dirtying
        // for both `row` and `container`.
        child_foreign.removeFromSuperview();
        clear_tracking_dirty(&row);
        clear_tracking_dirty(&container);
        row.setFrameSize(NSSize::new(320.0, 68.0));
        container.setBoundsOrigin(NSPoint::new(0.0, 28.0));
        assert_eq!(
            tracking_dirty(&row),
            0,
            "removing a foreign view did not restore zero tracking dirtying on its host"
        );
        assert_eq!(
            tracking_dirty(&container),
            0,
            "removing a grandchild foreign view did not restore zero tracking dirtying on container"
        );

        // Window root always keeps tracking-area dirtying on resize.
        clear_tracking_dirty(&root);
        root.setFrameSize(NSSize::new(404.0, 300.0));
        assert_ne!(
            tracking_dirty(&root),
            0,
            "window root lost tracking-area dirtying on resize"
        );

        // A foreign view directly in `NshContainer`: AppKit lays it out.
        let container_foreign = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(10.0, 10.0)),
        );
        container.addSubview(&container_foreign);
        window.layoutIfNeeded();
        assert!(!container.needsLayout());
        container.setNeedsLayout(true);
        assert!(
            container.needsLayout(),
            "an NshContainer holding a direct foreign view lost its layout mark"
        );
        window.layoutIfNeeded();
        assert!(!container.needsLayout());

        // Exercise `dealloc` of both `ViewObj` (`boxed`) and `Container`
        // (`container`) while they still hold foreign subviews (`hosted`,
        // `container_foreign`) and an explicit `NSTrackingArea` so
        // `-[NSView dealloc]` fires `willRemoveSubview:` on them without
        // retaining `self` or reading dropped `Ivars`.
        boxed.addTrackingArea(&area);
        autoreleasepool(|_| {
            app.stop();
            window.setContentView(None);
            drop(overlay);
            drop(row);
            drop(container);
            drop(scroll);
            drop(hosted);
            drop(container_foreign);
            drop(boxed);
            drop(root);
            drop(app);
            window.close();
        });
        println!("layout_marks: ok");
    }
}
