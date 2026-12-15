//! #6252: an `Input` in an `antialiased` view draws its text without font
//! smoothing, as a `Text` does: its idle field, its field editor, a
//! multiline input's text view and both placeholders are as light as the
//! same text in a `Text`, and lighter than an input left to the platform's
//! smoothing. Read from a real `AppView` in a window: the ink (the red
//! channel's sum, white text on black) of each input against a `Text` with
//! the same string and style.
//!
//! `NSH_INPUT_SMOOTHING_CHECK_ONLY=1` runs this check alone.

use std::time::{Duration, Instant};

use nsh_base::input;
use nsh_core::{FontSmoothing, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSBitmapImageRep, NSColor, NSTextField,
        NSTextView, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRange, NSRect, NSRunLoop, NSSize},
};

const TEXT: &str = "but text looks bolder than answer.";

#[component]
fn Page() -> impl IntoElement {
    let column = |smoothing: FontSmoothing, suffix: &'static str| {
        let id = move |name: &str| format!("{name}-{suffix}");
        let field = move |name: &str| {
            input()
                .test_id(&id(name))
                .w(px(300.0))
                .h(px(25.0))
                .text_size(px(15.5))
                .text_color(rgb(0xffffff))
        };
        view()
            .font_smoothing(smoothing)
            .gap(px(8.0))
            .child(
                view()
                    .test_id(&id("text"))
                    .text_size(px(15.5))
                    .text_color(rgb(0xffffff))
                    .child(text(TEXT)),
            )
            .child(field("line").default_value(TEXT))
            .child(field("edited").default_value(TEXT))
            .child(field("area").multiline(true).default_value(TEXT))
            .child(
                field("hint")
                    .placeholder(TEXT)
                    .placeholder_color(rgb(0xffffff)),
            )
            .child(
                field("area-hint")
                    .multiline(true)
                    .placeholder(TEXT)
                    .placeholder_color(rgb(0xffffff)),
            )
    };
    view()
        .size_full()
        .p(px(16.0))
        .flex_row()
        .gap(px(16.0))
        .bg(rgb(0x000000))
        .child(column(FontSmoothing::Antialiased, "aa"))
        .child(column(FontSmoothing::Auto, "auto"))
}

fn find(view: &NSView, matches: &dyn Fn(&NSView) -> bool) -> Option<Retained<NSView>> {
    if matches(view) {
        return Some(view.retain());
    }
    view.subviews()
        .iter()
        .find_map(|child| find(&child, matches))
}

fn by_id(root: &NSView, id: &str) -> Option<Retained<NSView>> {
    find(root, &|v| {
        v.accessibilityIdentifier()
            .is_some_and(|s| s.to_string() == id)
    })
}

fn settle() {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.05));
}

fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        settle();
    }
}

/// The window's content as drawn, in-process.
fn shot(root: &NSView) -> Retained<NSBitmapImageRep> {
    let rep = root
        .bitmapImageRepForCachingDisplayInRect(root.bounds())
        .unwrap();
    root.cacheDisplayInRect_toBitmapImageRep(root.bounds(), &rep);
    rep
}

/// The red channel's sum over `view`'s frame in `rep` (the shot of `root`).
fn ink(rep: &NSBitmapImageRep, root: &NSView, view: &NSView) -> u64 {
    let rect = view.convertRect_toView(view.bounds(), Some(root));
    let scale = rep.pixelsWide() as f64 / root.bounds().size.width;
    let flipped = root.isFlipped();
    let height = root.bounds().size.height;
    let top = if flipped {
        rect.origin.y
    } else {
        height - rect.origin.y - rect.size.height
    };
    let (x0, y0) = ((rect.origin.x * scale) as isize, (top * scale) as isize);
    let (x1, y1) = (
        ((rect.origin.x + rect.size.width) * scale) as isize,
        ((top + rect.size.height) * scale) as isize,
    );
    let mut sum = 0u64;
    for y in y0.max(0)..y1.min(rep.pixelsHigh()) {
        for x in x0.max(0)..x1.min(rep.pixelsWide()) {
            if let Some(color) = rep.colorAtX_y(x, y) {
                sum += (color.redComponent() * 255.0).round() as u64;
            }
        }
    }
    sum
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    // SAFETY: window creation and ownership on the main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(200.0, 200.0), NSSize::new(700.0, 260.0)),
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
            size: (700, 260),
            ..Default::default()
        },
    );
    let root = surface.view();
    window.setContentView(Some(&root));
    surface.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    app.activate();
    until("inputs did not mount", || {
        by_id(&root, "area-hint-auto").is_some()
    });
    // The field editor draws `edited`'s text.
    for suffix in ["aa", "auto"] {
        let input = by_id(&root, &format!("edited-{suffix}")).unwrap();
        let field = find(&input, &|v| v.downcast_ref::<NSTextField>().is_some())
            .unwrap()
            .downcast::<NSTextField>()
            .unwrap();
        assert!(window.makeFirstResponder(Some(&field)));
        until("the field is not edited", || {
            field.currentEditor().is_some()
        });
        // Neither the selection AppKit makes nor the caret is text.
        let editor = field
            .currentEditor()
            .unwrap()
            .downcast::<NSTextView>()
            .unwrap();
        editor.setSelectedRange(NSRange::new(0, 0));
        editor.setInsertionPointColor(Some(&NSColor::clearColor()));
        for _ in 0..6 {
            settle();
        }
        let rep = shot(&root);
        let text = ink(
            &rep,
            &root,
            &by_id(&root, &format!("text-{suffix}")).unwrap(),
        );
        let edited = ink(&rep, &root, &input);
        println!("input_smoothing: {suffix}: text {text}, edited {edited}");
        if suffix == "aa" {
            assert_close(text, edited, "edited");
        }
    }
    let rep = shot(&root);
    let mut drawn = Vec::new();
    for name in ["text", "line", "area", "hint", "area-hint"] {
        let [aa, auto] = ["aa", "auto"].map(|suffix| {
            ink(
                &rep,
                &root,
                &by_id(&root, &format!("{name}-{suffix}")).unwrap(),
            )
        });
        println!("input_smoothing: {name}: antialiased {aa}, auto {auto}");
        drawn.push((name, aa, auto));
    }
    let text = drawn[0].1;
    for &(name, aa, auto) in &drawn[1..] {
        assert_close(text, aa, name);
        assert!(
            (aa as f64) < auto as f64 * 0.95,
            "{name} drew as heavy antialiased ({aa}) as with the platform's smoothing ({auto})"
        );
    }
    window.close();
    println!("input_smoothing: ok");
}

/// `input`'s ink is within 5% of the `Text`'s.
fn assert_close(text: u64, input: u64, what: &str) {
    let ratio = input as f64 / text as f64;
    assert!(
        (0.95..=1.05).contains(&ratio),
        "an antialiased {what} input drew {ratio:.3}× the ink of the same Text"
    );
}
