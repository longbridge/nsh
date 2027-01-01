//! A fast tap on a web button while a field has an input context. Return
//! the input method's answers in reverse order, independently of the Mac's
//! keyboard settings, then check the events the real page received.
//!
//! `NSH_WEB_MOUSE_ORDER_CHECK_ONLY=1` runs this check alone.

use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

use block2::{DynBlock, RcBlock};
use nsh_core::{element::web_view_html, prelude::*};
use nsh_platform_macos as platform;
use objc2::{
    MainThreadMarker, MainThreadOnly, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool, Imp, Method, Sel},
    sel,
};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSEvent, NSEventModifierFlags, NSEventType, NSView,
    NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSDate, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize, NSString};

type Reply = dyn Fn(Bool);
thread_local! {
    static WAITING: RefCell<Vec<RcBlock<Reply>>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "C-unwind" fn defer(_: &AnyObject, _: Sel, _: &NSEvent, reply: &DynBlock<Reply>) {
    WAITING.with(|q| q.borrow_mut().push(reply.copy()));
}

const HTML: &str = r#"<body style="margin:0">
<input autofocus style="height:35px">
<button style="width:100%;height:230px">Model</button>
<script>
for (const kind of ['mousedown', 'mouseup', 'click'])
    document.addEventListener(kind, e => document.title += ' ' + e.type + ':' + e.target.tagName)
document.querySelector('input').focus()
document.title = 'ready'
</script>"#;

#[component]
fn Page() -> impl IntoElement {
    view()
        .size_full()
        .child(web_view_html(HTML, None).incognito(true).size_full())
}

fn find_web(view: Retained<NSView>) -> Option<Retained<NSView>> {
    if view.class().name().to_bytes().ends_with(b"WKWebView") {
        return Some(view);
    }
    view.subviews().iter().find_map(find_web)
}

fn pump() {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
}

fn title(web: &NSView) -> String {
    // SAFETY: find_web returned a WKWebView on the main thread.
    let title: Option<Retained<NSString>> = unsafe { msg_send![web, title] };
    title.map(|s| s.to_string()).unwrap_or_default()
}

struct Restore(&'static Method, Imp);

impl Drop for Restore {
    fn drop(&mut self) {
        // SAFETY: Restore the method's original implementation.
        unsafe { self.0.set_implementation(self.1) };
    }
}

/// Defer the two replies without pumping the run loop on systems that
/// support asynchronous handling. Otherwise exercise an ordinary tap.
fn tap(window: &NSWindow, web: &NSView, context: &AnyObject) -> Option<[RcBlock<Reply>; 2]> {
    let time = NSProcessInfo::processInfo().systemUptime();
    let event = |kind, offset: isize, pressure| {
        NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind, NSPoint::new(150.0, 125.0), NSEventModifierFlags::empty(),
            time + 0.001 * offset as f64, window.windowNumber(), None, 10 + offset, 1, pressure,
        ).unwrap()
    };
    let down = event(NSEventType::LeftMouseDown, 0, 1.0);
    let up = event(NSEventType::LeftMouseUp, 1, 0.0);
    let Some(method) = context
        .class()
        .instance_method(sel!(handleEvent:completionHandler:))
    else {
        web.mouseDown(&down);
        web.mouseUp(&up);
        return None;
    };
    // SAFETY: Match NSTextInputContext's event and void (^)(BOOL) block.
    // This test runs alone on the main thread. Restore before the run loop
    // can service any other events, including the deferred replies.
    let original = unsafe {
        method.set_implementation(std::mem::transmute::<
            unsafe extern "C-unwind" fn(&AnyObject, Sel, &NSEvent, &DynBlock<Reply>),
            Imp,
        >(defer))
    };
    let _restore = Restore(method, original);
    web.mouseDown(&down);
    web.mouseUp(&up);
    let mut replies = WAITING.take().into_iter();
    assert_eq!(
        replies.len(),
        2,
        "both events should reach the input method"
    );
    Some([replies.next().unwrap(), replies.next().unwrap()])
}

fn expect_events(web: &NSView, expected: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while title(web) != expected && Instant::now() < deadline {
        pump();
    }
    assert_eq!(title(web), expected);
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    // SAFETY: AppKit window created on the main thread and held through close.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(-25000.0, -25000.0), NSSize::new(480.0, 280.0)),
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: retained here through close.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setAlphaValue(0.0);
    window.setIgnoresMouseEvents(true);
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (480, 280),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    app.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.orderBack(None);
    let deadline = Instant::now() + Duration::from_secs(10);
    let web = loop {
        pump();
        if let Some(web) = find_web(app.view())
            && title(&web) == "ready"
        {
            break web;
        }
        assert!(Instant::now() < deadline, "page not ready");
    };
    window.makeFirstResponder(Some(&web));
    let context = loop {
        pump();
        if let Some(context) = web.inputContext() {
            break context;
        }
        assert!(Instant::now() < deadline, "field has no input context");
    };
    if let Some([down, up]) = tap(&window, &web, &context) {
        // Changing the view hierarchy within the same window can send both
        // notifications. The input method still gets to consume the press.
        up.call((Bool::NO,));
        web.viewWillMoveToWindow(Some(&window));
        web.viewDidMoveToWindow();
        down.call((Bool::YES,));
        expect_events(&web, "ready mouseup:BUTTON");

        let [down, up] = tap(&window, &web, &context).unwrap();
        up.call((Bool::NO,));
        down.call((Bool::NO,));
        expect_events(
            &web,
            "ready mouseup:BUTTON mousedown:BUTTON mouseup:BUTTON click:BUTTON",
        );
    } else {
        expect_events(&web, "ready mousedown:BUTTON mouseup:BUTTON click:BUTTON");
    }
    app.stop();
    window.close();
}
