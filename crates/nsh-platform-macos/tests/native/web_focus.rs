//! `focus()` on a web view gives its page the keyboard, as on Windows
//! (#8388): keys typed then reach the page. Asked for before the
//! `WKWebView` is there, it waits for it, and leaves the keyboard with a
//! field that took it meanwhile or, after a `blur()` or
//! `dismiss_keyboard()`, with the root. `focusable={false}` keeps the focus
//! out; a web view reports its focus and blur, also when AppKit gives its
//! page the keyboard, as a click does. Read from a real `AppView` in a
//! window.
//!
//! `NSH_WEB_FOCUS_CHECK_ONLY=1` runs this check alone.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_base::input;
use nsh_core::{element::web_view_html, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType,
        NSTextField, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{
        NSDate, NSDefaultRunLoopMode, NSPoint, NSProcessInfo, NSRect, NSSize, NSString,
    },
};

/// What the page does next: 1 focuses the web view, 2 blurs it, 3 focuses
/// the field, 4 makes the web view unfocusable, 5 focusable again.
static ACTION: AtomicU8 = AtomicU8::new(0);
/// What the page does as it mounts: 0 focuses the web view, 1 the web view
/// and then the field, 2 focuses the web view and blurs it, 3 focuses it
/// and dismisses the keyboard, 4 focuses a field, the web view and another
/// field, 5 another web view and then this one, 6 as 0, the web view being
/// `focusable`.
static MOUNT: AtomicU8 = AtomicU8::new(0);
/// The keys the page heard, `loaded` as it loads, and the web view's
/// `focus` and `blur`.
static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// It focuses nothing itself: WebKit would then take the keyboard for it as
/// it loads, whatever the app asked for.
const HTML: &str = "<body><script>
addEventListener('keydown', (e) => window.nsh.postMessage(e.key))
window.nsh.postMessage('loaded')
</script></body>";

fn heard(what: &str) -> bool {
    HEARD.lock().unwrap().iter().any(|k| k == what)
}

#[component]
fn Page() -> impl IntoElement {
    let focusable = signal(true);
    let mount = MOUNT.load(Ordering::SeqCst);
    let (web, field) = (element_ref(), element_ref());
    let (first, other) = (element_ref(), element_ref());
    set_timeout(Duration::ZERO, move || {
        match mount {
            4 => first.focus(),
            5 => other.focus(),
            _ => {}
        }
        web.focus();
        match mount {
            1 | 4 => field.focus(),
            2 => web.blur(),
            3 => dismiss_keyboard(),
            _ => {}
        }
    });
    set_interval(Duration::from_millis(5), move || {
        match ACTION.swap(0, Ordering::SeqCst) {
            1 => web.focus(),
            2 => web.blur(),
            3 => field.focus(),
            4 => focusable.set(false),
            5 => focusable.set(true),
            _ => {}
        }
    });
    view()
        .size_full()
        .child(
            input()
                .element_ref(&field)
                .w(px(200.0))
                .h(px(32.0))
                .p(px(6.0)),
        )
        .child(
            input()
                .element_ref(&first)
                .w(px(100.0))
                .h(px(32.0))
                .p(px(6.0)),
        )
        .children((mount == 5).then(|| {
            web_view_html("<p>Other</p>", None)
                .element_ref(&other)
                .w(px(100.0))
                .h(px(40.0))
        }))
        .child({
            let page = web_view_html(HTML, None)
                .element_ref(&web)
                .on_message(|data: &str| HEARD.lock().unwrap().push(data.into()))
                .w(px(300.0))
                .h(px(100.0));
            let page = if mount == 6 {
                page.focusable(move || focusable.get())
            } else {
                page
            };
            page.on_focus(|| HEARD.lock().unwrap().push("focus".into()))
                .on_blur(|| HEARD.lock().unwrap().push("blur".into()))
        })
}

fn pump(app: &NSApplication, ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    // SAFETY: AppKit's immutable default run-loop mode.
    let mode = unsafe { NSDefaultRunLoopMode };
    while Instant::now() < deadline {
        if let Some(e) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
            NSEventMask::Any,
            Some(&NSDate::dateWithTimeIntervalSinceNow(0.002)),
            mode,
            true,
        ) {
            app.sendEvent(&e);
        }
        app.updateWindows();
    }
}

/// Runs the loop until `done`, failing with `what` after a few seconds.
fn until(app: &NSApplication, what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(
            Instant::now() < deadline,
            "{what}: {:?}",
            HEARD.lock().unwrap()
        );
        pump(app, 10);
    }
}

/// Asks the page for `action` and waits until it took it.
fn act(app: &NSApplication, action: u8) {
    ACTION.store(action, Ordering::SeqCst);
    until(app, "the page did not act", || {
        ACTION.load(Ordering::SeqCst) == 0
    });
    pump(app, 60);
}

/// What holds the keyboard focus: `web`, `other` (the narrow web view),
/// `field` or `first` (their editor), or `root`.
fn focused(window: &NSWindow) -> &'static str {
    let mut at = window
        .firstResponder()
        .and_then(|r| r.downcast::<NSView>().ok());
    while let Some(view) = at {
        let class = view.class().name().to_bytes();
        let narrow = view.frame().size.width < 150.0;
        if class.ends_with(b"WKWebView") {
            return if narrow { "other" } else { "web" };
        }
        if view.downcast_ref::<NSTextField>().is_some() {
            return if narrow { "first" } else { "field" };
        }
        // SAFETY: a plain getter on the main thread.
        at = unsafe { view.superview() };
    }
    "root"
}

/// Runs the loop until `what` has the focus.
fn until_focused(app: &NSApplication, window: &NSWindow, what: &str, when: &str) {
    until(app, &format!("the focus is not on {what}: {when}"), || {
        focused(window) == what
    });
}

/// Runs the loop until the web view's focus and blur are `want`, in order.
fn until_reported(app: &NSApplication, want: &[&str], when: &str) {
    until(app, &format!("not {want:?}: {when}"), || {
        let heard = HEARD.lock().unwrap();
        let focus = heard.iter().filter(|h| *h == "focus" || *h == "blur");
        focus.eq(want)
    });
}

fn text_field(view: &NSView) -> Option<Retained<NSTextField>> {
    view.subviews()
        .iter()
        .find_map(|child| match child.downcast_ref::<NSTextField>() {
            Some(field) if !field.isHiddenOrHasHiddenAncestor() => Some(field.retain()),
            _ => text_field(&child),
        })
}

fn type_key(app: &NSApplication, window: &NSWindow, key: &str, code: u16) {
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        let key = NSString::from_str(key);
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            kind,
            NSPoint::ZERO,
            NSEventModifierFlags::empty(),
            NSProcessInfo::processInfo().systemUptime(),
            window.windowNumber(),
            None,
            &key,
            &key,
            false,
            code,
        )
        .unwrap();
        window.sendEvent(&event);
    }
    pump(app, 60);
}

/// Runs `check` on a page mounted in a window of its own, as `mount` says.
fn with_page(mount: u8, check: impl FnOnce(&NSApplication, &NSWindow)) {
    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    // SAFETY: window creation and ownership on the main thread.
    let window: Retained<NSWindow> = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(200.0, 200.0), NSSize::new(400.0, 200.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: retained here through close.
    unsafe { window.setReleasedWhenClosed(false) };
    let surface = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (400, 200),
            ..Default::default()
        },
    );
    window.setContentView(Some(&surface.view()));
    ACTION.store(0, Ordering::SeqCst);
    MOUNT.store(mount, Ordering::SeqCst);
    HEARD.lock().unwrap().clear();
    surface.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    app.activate();
    until(&app, "the page did not load", || heard("loaded"));
    pump(&app, 100);
    check(&app, &window);
    surface.stop();
    window.close();
    pump(&app, 100);
}

pub(super) fn run() {
    with_page(0, |app, window| {
        until_focused(app, window, "web", "focus() as the page mounts");
        type_key(app, window, "a", 0);
        until(app, "the page heard no key", || heard("a"));

        act(app, 2);
        until_focused(app, window, "root", "blur()");
        type_key(app, window, "s", 1);

        // From a field that edits, as after a dialog.
        act(app, 3);
        until_focused(app, window, "field", "focus() on the field");
        act(app, 1);
        until_focused(app, window, "web", "focus() after the field");
        type_key(app, window, "d", 2);
        until(app, "the page heard no key after the field", || heard("d"));
        assert!(!heard("s"), "a blurred page heard a key");

        // AppKit moves the focus itself, as clicks into the page and the
        // field do.
        let page = window
            .firstResponder()
            .and_then(|r| r.downcast::<NSView>().ok())
            .expect("the page");
        let field = text_field(&window.contentView().unwrap()).expect("a field");
        assert!(window.makeFirstResponder(Some(&field)));
        pump(app, 200);
        HEARD.lock().unwrap().clear();
        assert!(window.makeFirstResponder(Some(&page)));
        pump(app, 200);
        until_reported(app, &["focus"], "a click into the page");
        assert!(window.makeFirstResponder(Some(&field)));
        pump(app, 200);
        until_reported(
            app,
            &["focus", "blur"],
            "a click from the page into a field",
        );
    });
    // What moves the focus after a `focus()` that waits for its page wins.
    for (mount, holds) in [
        (1, "field"),
        (2, "root"),
        (3, "root"),
        (4, "field"),
        (5, "web"),
    ] {
        with_page(mount, |app, window| {
            until_focused(app, window, holds, &format!("mounted as {mount}"));
            pump(app, 200);
            assert_eq!(focused(window), holds, "mounted as {mount}, later");
            act(app, 1);
            until_focused(app, window, "web", "focus() after that");
        });
    }
    with_page(6, |app, window| {
        let reports = |want: &[&str], when: &str| until_reported(app, want, when);
        until_focused(app, window, "web", "focus() on a focusable one");
        type_key(app, window, "a", 0);
        until(app, "the page heard no key", || heard("a"));
        reports(&["focus"], "its page has the keyboard");
        // AppKit moves the focus itself, as a click into a field does. The
        // web view hears it, and its blur() leaves the field editing.
        let field = text_field(&window.contentView().unwrap()).expect("a field");
        assert!(window.makeFirstResponder(Some(&field)));
        reports(&["focus", "blur"], "a click into a field");
        act(app, 2);
        assert_eq!(focused(window), "field", "blur() while a field edits");
        act(app, 1);
        until_focused(app, window, "web", "focus() after the click");
        reports(&["focus", "blur", "focus"], "focus() after the click");
        act(app, 2);
        until_focused(app, window, "root", "blur() on a focusable one");
        reports(&["focus", "blur", "focus", "blur"], "blur()");
        act(app, 4);
        act(app, 1);
        assert_eq!(focused(window), "root", "focus() while not focusable");
        act(app, 5);
        act(app, 1);
        until_focused(app, window, "web", "focus() once focusable again");
    });
    println!("web_focus: focus() hands the keyboard to the page, blur() takes it back");
}
