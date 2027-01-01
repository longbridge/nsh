//! A panel attached while its owner is hidden shows and hides with it.
//! AppKit windows run on the main thread of a process of their own.

#[cfg(target_os = "macos")]
#[path = "support/window.rs"]
mod test_window;

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    use std::time::{Duration, Instant};

    use nsh_core::{
        element::{Root, overlay},
        prelude::*,
    };
    use nsh_platform_macos::{
        AppOptions, AppView,
        objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained},
        objc2_app_kit::{
            NSApplication, NSBackingStoreType, NSResponder, NSWindow, NSWindowOrderingMode,
            NSWindowStyleMask,
        },
        objc2_foundation::{NSDate, NSObject, NSPoint, NSRect, NSRunLoop, NSSize},
    };

    define_class!(
        #[unsafe(super(NSWindow, NSResponder, NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "NshTestOverlayOwner"]
        struct Owner;

        impl Owner {
            #[unsafe(method(addChildWindow:ordered:))]
            fn attach(&self, child: &NSWindow, order: NSWindowOrderingMode) {
                child.setAlphaValue(0.0);
                child.setIgnoresMouseEvents(true);
                // SAFETY: NSWindow's own method with the child and order it was given.
                let _: () = unsafe { msg_send![super(self), addChildWindow: child, ordered: order] };
            }
        }
    );

    #[component]
    fn Hint() -> impl IntoElement {
        view().size_full().child(
            overlay()
                .anchor_point(|| point(px(40.0), px(40.0)))
                .pointer_events(PointerEvents::None)
                .child(view().w(px(80.0)).h(px(20.0))),
        )
    }

    let mtm = MainThreadMarker::new().expect("the main thread");
    nsh_platform_apple::headless::enable(mtm);
    let _app = NSApplication::sharedApplication(mtm);
    let frame = NSRect::new(NSPoint::ZERO, NSSize::new(400.0, 300.0));
    // SAFETY: NSWindow's designated initializer.
    let owner: Retained<Owner> = unsafe {
        msg_send![Owner::alloc(mtm), initWithContentRect: frame,
            styleMask: NSWindowStyleMask::Borderless, backing: NSBackingStoreType::Buffered,
            defer: false]
    };
    // SAFETY: this scope retains the window until after it closes.
    unsafe { owner.setReleasedWhenClosed(false) };
    owner.setAlphaValue(0.0);
    let app = AppView::new(
        mtm,
        AppOptions {
            size: (400, 300),
            ..Default::default()
        },
    );
    owner.setContentView(Some(&app.view()));
    app.load(Root::of::<Hint>().into());
    let deadline = Instant::now() + Duration::from_secs(5);
    let panel = loop {
        if let Some(panel) = owner.childWindows().and_then(|c| c.firstObject()) {
            break panel;
        }
        assert!(Instant::now() < deadline, "the overlay got no panel");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.02));
    };
    assert!(!panel.isVisible());
    test_window::show_background(&owner);
    assert!(panel.isVisible());
    owner.orderOut(None);
    assert!(!panel.isVisible());
    app.stop();
    owner.close();
}
