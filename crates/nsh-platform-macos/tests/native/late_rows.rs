//! Rows of a scroll view that take presses only after they were mounted, as a
//! TSX page can (`onPress={editing() ? f : undefined}`), stay layers without
//! views: a click presses them, and Tab and Shift+Tab stop at each in the
//! order of the page, with the rows that are views from the start and the
//! stops around the page. Only the rows Tab stops at become views. Tab is
//! sent as AppKit sends the key.
use std::time::{Duration, Instant};

use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSEvent, NSEventModifierFlags,
        NSEventType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize, NSString},
};

/// Ten rows, 20 high, five of them in sight, below a stop 20 high and above
/// another. The fifth takes presses from the start; `late` gives some of the
/// others theirs, and the text in the fourth.
const BUNDLE: &str = r##"
import { mount, host, signal } from "nsh";
import { element, prop, append, insert } from "nsh:rt";
mount(() => {
    const pressed = signal("");
    const press = (r, id) => {
        prop(r, "testID", id);
        prop(r, "onPress", () => pressed.set(pressed() + id + " "));
    };
    const row = (name) => {
        const r = element("view");
        prop(r, "style", { height: 20, backgroundColor: "rgb(240, 240, 240)" });
        const t = element("text");
        insert(t, name);
        append(r, t);
        return [r, t];
    };
    const root = element("view");
    prop(root, "style", { flex: 1 });
    const [top] = row("top");
    press(top, "top");
    const said = element("text");
    prop(said, "testID", "said");
    prop(said, "style", { height: 20 });
    insert(said, () => pressed());
    const page = element("scroll");
    prop(page, "testID", "page");
    prop(page, "style", { height: 100 });
    const rows = Array.from({ length: 10 }, (_, i) => row("row " + i));
    press(rows[4][0], "r4");
    for (const [r] of rows) append(page, r);
    const [bottom] = row("bottom");
    press(bottom, "bottom");
    for (const c of [top, page, bottom, said]) append(root, c);
    host.on("late", () => {
        for (const i of [1, 2, 6, 7]) press(rows[i][0], "r" + i);
        press(rows[3][1], "t3");
    });
    const plain = signal(false);
    const plains = Array.from({ length: 10 }, (_, i) => row("plain " + i)[0]);
    host.on("plain", () => plain.set(true));
    host.on("blur", () => {
        for (const r of plains) prop(r, "style", { height: 20, filter: "blur(1px)" });
    });
    insert(root, () => {
        if (!plain()) return null;
        const s = element("scroll");
        prop(s, "testID", "plain");
        prop(s, "style", { height: 200 });
        for (const r of plains) append(s, r);
        return s;
    });
    return root;
});
"##;

const IDS: [&str; 8] = ["top", "r1", "r2", "t3", "r4", "r6", "r7", "bottom"];

fn find(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|v| v.to_string() == id)
    {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|v| find(&v, id))
}

/// How many rows are views.
fn views(root: &NSView) -> usize {
    let page = find(root, "page").expect("the page");
    page.subviews()
        .iter()
        .find(|v| v.class().name().to_str() == Ok("NshContainer"))
        .expect("the scroll view's container")
        .subviews()
        .iter()
        .filter(|v| v.frame().size.height == 20.0)
        .count()
}

/// The test id of the view that has the focus or is around it.
fn focused(window: &NSWindow) -> Option<&'static str> {
    let mut at = window
        .firstResponder()
        .and_then(|r| r.downcast::<NSView>().ok());
    while let Some(view) = at {
        if let Some(id) = view.accessibilityIdentifier().map(|s| s.to_string())
            && let Some(id) = IDS.into_iter().find(|i| *i == id)
        {
            return Some(id);
        }
        // SAFETY: a plain getter of the view tree, on the main thread.
        at = unsafe { view.superview() };
    }
    None
}

fn tab(window: &NSWindow, backward: bool) {
    let (flags, chars) = if backward {
        (NSEventModifierFlags::Shift, "\u{19}")
    } else {
        (NSEventModifierFlags::empty(), "\t")
    };
    let chars = NSString::from_str(chars);
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            kind,
            NSPoint::new(0.0, 0.0),
            flags,
            NSProcessInfo::processInfo().systemUptime(),
            window.windowNumber(),
            None,
            &chars,
            &chars,
            false,
            48,
        )
        .expect("a key event");
        window.sendEvent(&event);
    }
}

/// A left click `y` below the top of the window's content.
fn click(window: &NSWindow, y: f64) {
    let height = window.contentView().unwrap().frame().size.height;
    for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind,
            NSPoint::new(100.0, height - y),
            NSEventModifierFlags::empty(),
            NSProcessInfo::processInfo().systemUptime(),
            window.windowNumber(),
            None,
            0,
            1,
            1.0,
        )
        .expect("a mouse event");
        window.sendEvent(&event);
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never happened");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
    }
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    NSApplication::sharedApplication(mtm).finishLaunching();
    // SAFETY: a plain titled window, released by its owner.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(320.0, 400.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the retained window owns its lifetime after close.
    unsafe { window.setReleasedWhenClosed(false) };
    let channel = nsh_engine::HostChannel::new();
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (320, 400),
            host: channel.clone(),
            ..Default::default()
        },
    );
    let root = app.view();
    window.setContentView(Some(&root));
    let mut bundle = platform::Bundle::source(BUNDLE.to_owned());
    bundle.policy.declared = Some(
        nsh_core::access::Capabilities::from_json(&serde_json::json!({ "host": true })).unwrap(),
    );
    app.load(platform::App::Js(bundle));
    window.makeKeyAndOrderFront(None);
    until("the page mounts", || find(&root, "bottom").is_some());
    assert_eq!(views(&root), 1, "the row that takes presses");
    channel.send("late", serde_json::json!(true)).unwrap();

    let said = || {
        find(&root, "said")
            .and_then(|v| v.accessibilityValue())
            .and_then(|v| v.downcast::<NSString>().ok())
            .map_or_else(String::new, |v| v.to_string())
    };
    until("a press of the third row", || {
        click(&window, 70.0);
        said().contains("r2")
    });
    // The text of the fourth, not the row around it.
    click(&window, 90.0);
    until("a press of the text", || said().contains("t3"));
    assert_eq!(views(&root), 1, "a press needs no view");

    let focus = |id| {
        let view = find(&root, id).unwrap();
        assert!(window.makeFirstResponder(Some(&view)));
        assert_eq!(focused(&window), Some(id));
    };
    let step = |backward: bool, to: &str| {
        tab(&window, backward);
        assert_eq!(focused(&window), Some(to), "backward: {backward}");
    };
    focus("bottom");
    // The page scrolls to show them.
    for to in ["r7", "r6", "r4", "t3"] {
        step(true, to);
    }
    assert_eq!(views(&root), 4, "those Tab stopped at");
    focus("top");
    for to in ["r1", "r2", "t3", "r4", "r6", "r7", "bottom", "top"] {
        step(false, to);
    }
    assert_eq!(views(&root), 6);

    // What only views draw makes one of each row in sight, at once in a page
    // that has none; the page stays where it was.
    channel.send("plain", serde_json::json!(true)).unwrap();
    until("the plain page", || find(&root, "plain").is_some());
    let plain = find(&root, "plain").unwrap();
    let layer = || {
        let container = plain
            .subviews()
            .iter()
            .find(|v| v.class().name().to_str() == Ok("NshContainer"))
            .expect("the scroll view's container");
        let layer = container.layer().unwrap();
        let above = plain
            .subviews()
            .iter()
            .position(|v| std::ptr::eq(&*v, &*container));
        // SAFETY: getters of the layer tree, on the main thread.
        let rows = unsafe { layer.sublayers() }.map_or(0, |l| l.len());
        (
            rows,
            container.subviews().count(),
            (
                layer.frame(),
                layer.bounds(),
                layer.sublayerTransform().m42,
                above,
            ),
        )
    };
    until("its rows", || layer().0 == 10);
    let (_, none, place) = layer();
    assert_eq!(none, 0);
    channel.send("blur", serde_json::json!(true)).unwrap();
    until("its views", || layer().1 == 10);
    assert_eq!(layer(), (10, 10, place));
    println!("late_rows: rows that take presses later are layers until Tab stops at them");
    app.stop();
    window.close();
}
