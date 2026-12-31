//! An input under a scaled view (#1675): AppKit places hosted views from
//! its own geometry, which does not see the layer transform above them, so
//! the field drew at the untransformed place (blank when that is off the
//! window) and clicks there missed. The pad is hosted directly above the
//! transformed view in its parent's container, with the box it shows and its
//! natural bounds, so its geometry carries the scale: the editor draws in
//! the box, a click lands where it shows, the caret goes to the character
//! under it, and a sibling stacked over the transformed view stays over the
//! pad and takes its presses.

use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use block2::RcBlock;
use nsh_base::input;
use nsh_core::{geometry::px, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType,
        NSControlTextDidEndEditingNotification, NSEvent, NSEventModifierFlags, NSEventType,
        NSTextField, NSTextInputClient, NSTextView, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{
        NSDate, NSNotification, NSNotificationCenter, NSPoint, NSRange, NSRect, NSRunLoop, NSSize,
        NSString,
    },
};

/// The window's content, 400 × 300 points.
const VIEWPORT: (f64, f64) = (400.0, 300.0);

/// The scale of the view around the input.
const SCALE: f64 = 2.0;

/// The input's box in the scaled view's space: (x, y, width, height).
const FIELD: (f32, f32, f32, f32) = (60.0, 50.0, 150.0, 30.0);

/// A view stacked over the middle of the field's box on screen (inside the
/// window, so a press there reaches it).
const COVER: (f32, f32, f32, f32) = (200.0, 120.0, 100.0, 60.0);

static OUTSIDE_PRESSES: AtomicUsize = AtomicUsize::new(0);
/// Presses of the view covering the field's right half.
static COVER_PRESSES: AtomicUsize = AtomicUsize::new(0);

/// Changes zoom and scroll while the cell editor keeps focus.
static CLIPPED_STEP: AtomicUsize = AtomicUsize::new(0);

/// A field at [`FIELD`] under a view scaled [`SCALE`] times about its top
/// left corner, with a view stacked over its right half.
#[component]
fn Page() -> impl IntoElement {
    view()
        .size_full()
        .child(
            overlay()
                .w(px(12.0))
                .h(px(12.0))
                .on_press_outside(|_: &Point<Points>| {
                    OUTSIDE_PRESSES.fetch_add(1, Ordering::SeqCst);
                }),
        )
        .child(
            view()
                .absolute()
                .left(px(20.0))
                .top(px(20.0))
                .w(px(180.0))
                .h(px(60.0))
                .origin_top_left()
                .scale(SCALE as f32)
                .test_id("scaled")
                .child(
                    input()
                        .absolute()
                        .left(px(FIELD.0))
                        .top(px(FIELD.1))
                        .w(px(FIELD.2))
                        .h(px(FIELD.3))
                        .test_id("field")
                        .default_value("Hello world"),
                ),
        )
        .child(
            view()
                .absolute()
                .left(px(COVER.0))
                .top(px(COVER.1))
                .w(px(COVER.2))
                .h(px(COVER.3))
                .test_id("cover")
                .on_press(|| {
                    COVER_PRESSES.fetch_add(1, Ordering::SeqCst);
                }),
        )
}

/// A scrolling viewport between a downscaled pane and its cell editor.
#[component]
fn ClippedPage() -> impl IntoElement {
    let scale = signal(0.6);
    let viewport = element_ref();
    set_interval(Duration::from_millis(5), move || {
        match CLIPPED_STEP.swap(0, Ordering::SeqCst) {
            1 => scale.set(1.0),
            2 => scale.set(1.4),
            3 => viewport.scroll_to(Point::new(px(0.0), px(70.0)), false),
            4 => viewport.scroll_to(Point::new(px(0.0), px(150.0)), false),
            5 => viewport.scroll_to(Point::new(px(0.0), px(0.0)), false),
            _ => {}
        }
    });
    view().size_full().child(
        view()
            .absolute()
            .left(px(40.0))
            .top(px(30.0))
            .w(px(500.0))
            .h(px(400.0))
            .origin_top_left()
            .style_with(move |s| s.scale(scale.get()))
            .child(
                scroll()
                    .element_ref(&viewport)
                    .w(px(240.0))
                    .h(px(100.0))
                    .rounded(px(16.0))
                    .child(
                        view().w(px(180.0)).h(px(300.0)).overflow_hidden().child(
                            input()
                                .absolute()
                                .left(px(0.0))
                                .top(px(70.0))
                                .w(px(200.0))
                                .h(px(60.0))
                                .test_id("clipped-field")
                                .default_value("Clipped editor"),
                        ),
                    ),
            ),
    )
}

/// The first view under `view` (itself included) that `matches`.
fn find(view: &NSView, matches: &dyn Fn(&NSView) -> bool) -> Option<Retained<NSView>> {
    if matches(view) {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|c| find(&c, matches))
}

/// The view whose accessibility identifier is `id`.
fn view_with_id(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    find(view, &|v| {
        v.accessibilityIdentifier()
            .is_some_and(|value| value.to_string() == id)
    })
}

/// The field editing the input (its placeholder is hidden, and NSH draws
/// every other text itself, so a shown `NSTextField` is the editor).
fn editor(root: &NSView) -> Option<Retained<NSTextField>> {
    find(root, &|v| {
        v.downcast_ref::<NSTextField>().is_some() && !v.isHiddenOrHasHiddenAncestor()
    })
    .map(|v| v.downcast::<NSTextField>().unwrap())
}

/// The pad the editor is in: the field's superview.
fn pad(editor: &NSTextField) -> Option<Retained<NSView>> {
    // SAFETY: AppKit's getter on the main thread.
    unsafe { editor.superview() }
}

/// Where `view` is drawn in the window's content, through the layer tree
/// (AppKit's own conversions do not see layer transforms).
fn drawn(window: &NSWindow, view: &NSView) -> NSRect {
    let content = window.contentView().unwrap();
    let layer = view.layer().expect("a layer-backed view");
    let mut outer = view.retain();
    // SAFETY: AppKit's getter on the main thread.
    let mut parent = unsafe { view.superview() };
    while let Some(view) = parent {
        // SAFETY: AppKit's getter on the main thread.
        parent = unsafe { view.superview() };
        if view.layer().is_some() {
            outer = view;
        }
    }
    let bounds = layer.convertRect_toLayer(view.bounds(), outer.layer().as_deref());
    let r = outer.convertRect_toView(bounds, None);
    let r = content.convertRect_fromView(r, None);
    if content.isFlipped() {
        r
    } else {
        let h = content.frame().size.height;
        NSRect::new(
            NSPoint::new(r.origin.x, h - r.origin.y - r.size.height),
            r.size,
        )
    }
}

/// Runs the app's events for `ms`.
fn pump(ms: u64) {
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    let deadline = Instant::now() + Duration::from_millis(ms);
    // SAFETY: AppKit's immutable default run-loop mode.
    let mode = unsafe { objc2_foundation::NSDefaultRunLoopMode };
    while Instant::now() < deadline {
        if let Some(e) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
            objc2_app_kit::NSEventMask::Any,
            Some(&NSDate::dateWithTimeIntervalSinceNow(0.005)),
            mode,
            true,
        ) {
            app.sendEvent(&e);
        }
        app.updateWindows();
    }
}

/// Runs the app until `done` holds, for at most five seconds.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never happened");
        pump(10);
    }
}

/// A point of the window's content (from its top left) in window
/// coordinates.
fn to_window(window: &NSWindow, x: f64, y: f64) -> NSPoint {
    NSPoint::new(x, window.contentView().unwrap().frame().size.height - y)
}

/// A left click at `(x, y)` of the window's content.
fn click(window: &NSWindow, x: f64, y: f64) {
    send_click(window, x, y);
    pump(120);
}

fn send_click(window: &NSWindow, x: f64, y: f64) {
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    let at = to_window(window, x, y);
    let now = objc2_foundation::NSProcessInfo::processInfo().systemUptime();
    let event = |kind, t| {
        NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind, at, NSEventModifierFlags::empty(), t, window.windowNumber(), None, 0, 1, 1.0,
        )
        .unwrap()
    };
    // A field tracks the press until it sees the release, inside
    // `sendEvent`, so the release must already be queued. The press goes to
    // the window itself: the checks run from a terminal, which keeps the
    // key, and an app-level first click would only activate it.
    app.postEvent_atStart(&event(NSEventType::LeftMouseUp, now + 0.05), false);
    window.sendEvent(&event(NSEventType::LeftMouseDown, now));
}

/// Types `text` into the field that has the focus, as the keyboard does.
fn type_text(window: &NSWindow, text: &str) {
    let responder = window.firstResponder().expect("a focused editor");
    let text = NSString::from_str(text);
    // SAFETY: `NSTextInputClient`'s insertion on the field editor, on the
    // main thread.
    let _: () = unsafe {
        objc2::msg_send![
            &*responder,
            insertText: &*text,
            replacementRange: objc2_foundation::NSRange::new(isize::MAX as usize, 0)
        ]
    };
    pump(50);
}

/// Tolerance for native/layer geometry checks in points: on a 1x display,
/// backing-store alignment can round each edge by up to 0.5 pt (~1 pt width).
const GEOMETRY_TOLERANCE: f64 = 1.1;

fn near(a: f64, b: f64, what: &str) {
    assert!((a - b).abs() < GEOMETRY_TOLERANCE, "{what}: {a} is not {b}");
}

static DIALOG_STEP: AtomicUsize = AtomicUsize::new(0);
const DIALOG_FADE: [(f32, f32); 4] = [
    (0.982, 0.00005),
    (0.984, 0.0),
    (0.986, 0.99995),
    (0.988, 1.0),
];
static DIALOG_FOCUSES: AtomicUsize = AtomicUsize::new(0);
static TITLE_FITS: AtomicBool = AtomicBool::new(false);
static BODY_OVERFLOWS: AtomicBool = AtomicBool::new(false);

/// A dialog with fitting and overflowing text at different distances from the scale origin.
#[component]
fn Dialog() -> impl IntoElement {
    // A scrollbar supplied by the app uses these same measurements.
    let title = element_ref();
    let body = element_ref();
    watch_scroll(
        move || title.node(),
        |e| {
            TITLE_FITS.store(
                e.size.height.0 > 0.0 && e.content_size.height == e.size.height,
                Ordering::SeqCst,
            );
        },
    );
    watch_scroll(
        move || body.node(),
        |e| BODY_OVERFLOWS.store(e.content_size.height > e.size.height, Ordering::SeqCst),
    );
    let scale = animated_value(0.955);
    let fade = animated_value(1.0);
    set_interval(Duration::from_millis(10), move || {
        match DIALOG_STEP.swap(0, Ordering::SeqCst) {
            1 => {
                scale.timing(1.0, 450.0, Easing::Linear);
            }
            2 => {
                scale.timing(0.98, 600.0, Easing::Linear);
            }
            3 => {
                scale.timing(
                    0.96,
                    400.0,
                    Easing::Steps(2, nsh_core::animation::StepPosition::JumpStart),
                );
                fade.timing(0.5, 400.0, Easing::Linear);
            }
            step @ 4.. => {
                let (size, value) = DIALOG_FADE[step - 4];
                scale.set(size);
                fade.set(value);
            }
            _ => {}
        }
    });
    let field = |value: &'static str, height| {
        input()
            .multiline(true)
            .w_full()
            .h(px(height))
            .bg(rgb(0xffffff))
            .text_color(rgb(0x142333))
            .text_size(px(14.0))
            .line_height(nsh_core::LineHeight::Points(px(20.0)))
            .default_value(value)
    };
    view().size_full().bg(rgb(0xe6edf4)).p(px(12.)).child(
        view()
            .size_full()
            .bind_scale(&scale)
            .bind_opacity(&fade)
            .rounded(px(16.))
            .overflow_hidden()
            .bg(rgb(0xf5f7fa))
            .p(px(16.))
            .gap(px(4.))
            .child(
                input()
                    .auto_focus(true)
                    .w_full()
                    .h(px(24.))
                    .default_value("Plan")
                    .selected_range((1, 3))
                    .on_focus(|| {
                        DIALOG_FOCUSES.fetch_add(1, Ordering::SeqCst);
                    }),
            )
            .child(field("Title", 20.0).element_ref(&title))
            .child(field("Line one\nLine two", 40.0))
            .child(field("Notes", 44.0))
            .child(field("Details", 36.0))
            .child(field("One\nTwo\nThree\nFour\nFive", 60.0).element_ref(&body)),
    )
}

fn animated_dialog(surface: &platform::AppView, window: &NSWindow) {
    let root = surface.view();
    surface.load(platform::App::Rust(platform::Root::of::<Dialog>()));
    let area = |value: &str| {
        find(&root, &|v| {
            v.downcast_ref::<NSTextView>()
                .is_some_and(|t| t.string().to_string() == value)
        })
        .and_then(|v| v.downcast::<NSTextView>().ok())
    };
    until("the dialog", || area("Details").is_some());
    // No click or explicit focus. Start composing at the initial selection
    // and keep it through the first frame and the pad's return home.
    let line = editor(&root).unwrap();
    until("auto focus in the existing window", || {
        line.currentEditor().is_some()
    });
    let editing = line
        .currentEditor()
        .unwrap()
        .downcast::<NSTextView>()
        .unwrap();
    assert_eq!(editing.selectedRange(), NSRange::new(1, 2));
    super::ime::mark(window, &NSString::from_str("ni"));
    assert!(editing.hasMarkedText());
    until("TextKit reporting fitting and overflowing text", || {
        TITLE_FITS.load(Ordering::SeqCst) && BODY_OVERFLOWS.load(Ordering::SeqCst)
    });
    let fields = [
        "Title",
        "Line one\nLine two",
        "Notes",
        "Details",
        "One\nTwo\nThree\nFour\nFive",
    ]
    .map(|s| area(s).unwrap());
    let scrolls = fields
        .each_ref()
        .map(|text| text.enclosingScrollView().unwrap());
    // SAFETY: The scroll view owns its NSClipView, a subclass of NSView.
    let clip: Retained<NSView> = unsafe { objc2::msg_send![&*scrolls[4], contentView] };
    // SAFETY: The editor's scroll view is hosted directly by the pad.
    let pad = unsafe { scrolls[0].superview() }.unwrap();
    let full = pad.bounds().size.width;
    let mut moving = 0;
    let mut frames = 0;
    let mut last = pad.frame();
    let mut previous = drawn(window, &scrolls[0]).size.width;
    near(previous, full * 0.955, "initial width");
    let start = clip.bounds().origin.y;
    DIALOG_STEP.store(1, Ordering::SeqCst);
    until("the dialog reaching full size", || {
        let shown = drawn(window, &scrolls[0]).size.width;
        if (shown - previous).abs() > 0.001 {
            previous = shown;
            moving += 1;
        }
        if pad.frame() != last {
            last = pad.frame();
            frames += 1;
        }
        for scroll in &scrolls[..4] {
            assert!(
                !scroll.hasVerticalScroller(),
                "a fitting field enabled its scrollbar at width {shown}"
            );
            assert!(
                !scroll
                    .verticalScroller()
                    .is_some_and(|bar| !bar.isHidden() && bar.alphaValue() > 0.0),
                "a fitting field showed a scrollbar at width {shown}"
            );
        }
        assert!(
            scrolls[4].hasVerticalScroller(),
            "the overflowing field lost its scrollbar"
        );
        assert!(TITLE_FITS.load(Ordering::SeqCst));
        assert!(BODY_OVERFLOWS.load(Ordering::SeqCst));
        near(
            clip.bounds().origin.y,
            start,
            "overflowing field's scroll offset",
        );
        (shown - full).abs() < 0.001
    });
    // Native geometry commits on the display frame after the last sample.
    until("the dialog settling native geometry at full size", || {
        if pad.frame() != last {
            last = pad.frame();
            frames += 1;
        }
        (pad.frame().size.width - full).abs() < GEOMETRY_TOLERANCE
    });
    assert!(
        moving > 4 && frames * 2 < moving,
        "{frames} native frame changes for {moving} steps"
    );
    println!(
        "scaled_input: animated dialog {frames} native frame changes for {moving} scale steps"
    );
    near(pad.frame().size.width, full, "full-size native width");
    assert_eq!(DIALOG_FOCUSES.load(Ordering::SeqCst), 1);
    assert!(editing.hasMarkedText(), "auto focus lost the composition");
    type_text(window, "你");
    assert_eq!(line.stringValue().to_string(), "P你n");
    window.makeFirstResponder(Some(&root));
    fields[4].scrollRangeToVisible(NSRange::new(fields[4].string().length(), 0));
    until("scrolling the overflowing field", || {
        clip.bounds().origin.y > start + 1.0
    });

    // A geometry query for one field and a click on another must both
    // see their drawn boxes immediately, with the animation still running.
    let home_size = pad.frame().size;
    DIALOG_STEP.store(2, Ordering::SeqCst);
    until("an intermediate scale", || {
        drawn(window, &scrolls[0]).size.width < full * 0.992
    });
    // Moving away from identity can rehost the pad, but the first
    // changed scale should not resize its native backing.
    assert_eq!(pad.frame().size, home_size, "resized on the way out");
    let at = drawn(window, &scrolls[0]);
    let _ = fields[1].accessibilityFrame();
    near(
        scrolls[1]
            .convertRect_toView(scrolls[1].bounds(), None)
            .size
            .width,
        at.size.width,
        "accessible native width",
    );
    send_click(window, at.origin.x + 1.0, at.origin.y + 9.0);
    assert_eq!(fields[0].selectedRange().location, 0);
    near(
        scrolls[0]
            .convertRect_toView(scrolls[0].bounds(), None)
            .size
            .width,
        at.size.width,
        "clicked native width",
    );
    type_text(window, "A");
    assert_eq!(fields[0].string().to_string(), "ATitle");

    // Programmatic focus must also commit before a composition starts.
    let composing = &fields[3];
    assert!(window.makeFirstResponder(Some(composing)));
    composing.setSelectedRange(NSRange::new(0, 0));
    super::ime::mark(window, &NSString::from_str("ni"));
    assert!(composing.hasMarkedText());
    near(
        composing
            .convertRect_toView(composing.bounds(), None)
            .size
            .width,
        drawn(window, composing).size.width,
        "composing native width",
    );

    // A non-identity endpoint commits native geometry on the display frame
    // after the last sample, even for an untouched editor.
    until("the dialog settling at 98%", || {
        (drawn(window, &scrolls[2]).size.width - full * 0.98).abs() < 0.001
            && scrolls[..4].iter().all(|scroll| {
                (scroll.convertRect_toView(scroll.bounds(), None).size.width - full * 0.98).abs()
                    < GEOMETRY_TOLERANCE
            })
    });
    for scroll in &scrolls[..4] {
        near(
            scroll.convertRect_toView(scroll.bounds(), None).size.width,
            full * 0.98,
            "settled native width",
        );
    }
    assert!(composing.hasMarkedText(), "scaling committed marked text");
    type_text(window, "你");
    assert_eq!(composing.string().to_string(), "你Details");

    // The same editor can gain and lose overflow while the scale stays fixed.
    composing.setSelectedRange(NSRange::new(composing.string().length(), 0));
    type_text(window, "\nSecond\nThird");
    until("the extra lines enabling the scrollbar", || {
        scrolls[3].hasVerticalScroller() && scrolls[3].documentVisibleRect().origin.y > 0.0
    });
    composing.setSelectedRange(NSRange::new(0, composing.string().length()));
    type_text(window, "Short");
    until("the fitting line disabling the scrollbar", || {
        !scrolls[3].hasVerticalScroller()
    });

    // Opacity-only frames while a scale animation holds on a mid-scale
    // plateau must not resize the lifted pad early.
    window.makeFirstResponder(Some(&root));
    let settled_98 = pad.frame();
    DIALOG_STEP.store(3, Ordering::SeqCst);
    until("opacity changing during held mid-scale step", || {
        assert_eq!(
            pad.frame(),
            settled_98,
            "opacity-only frame resized lifted pad early"
        );
        (drawn(window, &scrolls[0]).size.width - full * 0.97).abs() < GEOMETRY_TOLERANCE
            && pad.alphaValue() < 0.85
    });
    until("the dialog settling at 96% after plateau", || {
        (drawn(window, &scrolls[0]).size.width - full * 0.96).abs() < 0.001
            && (pad.alphaValue() - 0.5).abs() < 0.0001
            && (pad.frame().size.width - full * 0.96).abs() < GEOMETRY_TOLERANCE
    });
    near(
        pad.frame().size.width,
        full * 0.96,
        "settled width after plateau",
    );

    // Each width identifies a committed update independently of its
    // opacity. Even a last step below 0.0001 must reach the native pad.
    for (i, (size, value)) in DIALOG_FADE.into_iter().enumerate() {
        DIALOG_STEP.store(4 + i, Ordering::SeqCst);
        until("the new lifted width", || {
            (pad.frame().size.width - full * f64::from(size)).abs() < 0.001
        });
        assert_eq!(pad.alphaValue() as f32, value, "lifted opacity at step {i}");
    }
}

static SCALE_EMPTY: AtomicBool = AtomicBool::new(false);

#[component]
fn EmptyLine() -> impl IntoElement {
    let scale = animated_value(0.955);
    set_interval(Duration::from_millis(10), move || {
        if SCALE_EMPTY.swap(false, Ordering::SeqCst) {
            scale.timing(1.0, 450.0, Easing::Linear);
        }
    });
    view().size_full().bind_scale(&scale).child(
        input()
            .auto_focus(true)
            .w_full()
            .h(px(30.))
            .placeholder("Title"),
    )
}

/// AppKit can ask for the insertion point before the first keystroke.
/// A composition can also start without a preceding coordinate request.
fn check_empty_line(surface: &platform::AppView, window: &NSWindow, query: bool) {
    let root = surface.view();
    let old = editor(&root);
    surface.load(platform::App::Rust(platform::Root::of::<EmptyLine>()));
    until("an empty line with automatic focus", || {
        editor(&root).is_some_and(|field| {
            old.as_ref()
                .is_none_or(|prev| !std::ptr::eq(&**prev, &*field))
                && field.currentEditor().is_some()
        })
    });
    let field = editor(&root).unwrap();
    let editing = field
        .currentEditor()
        .unwrap()
        .downcast::<NSTextView>()
        .unwrap();
    let pad = pad(&field).unwrap();
    let initial = pad.frame();
    let start = drawn(window, &field).size.width;
    assert_eq!(editing.string().length(), 0);
    SCALE_EMPTY.store(true, Ordering::SeqCst);
    until("the empty editor scaling with its layer", || {
        drawn(window, &field).size.width > start + 3.0
    });
    assert_eq!(pad.frame(), initial, "auto focus caused native resizing");
    // The field extends past the pad on both sides to cancel its cell
    // padding. Compare the same box via AppKit and the layer tree.
    let native_width = || field.convertRect_toView(field.bounds(), None).size.width;
    let shown = drawn(window, &field);
    if query {
        // SAFETY: the live editor on the main thread, with no out pointer.
        let caret = unsafe {
            editing.firstRectForCharacterRange_actualRange(NSRange::new(0, 0), std::ptr::null_mut())
        };
        assert!(caret.size.height > 0.0);
        near(
            native_width(),
            shown.size.width,
            "before the IME query returns",
        );
    }
    super::ime::mark(window, &NSString::from_str("ni"));
    assert!(editing.hasMarkedText());
    near(native_width(), shown.size.width, "first marked text");
    until("the marked line growing", || {
        drawn(window, &field).size.width > shown.size.width + 2.0
    });
    near(
        native_width(),
        drawn(window, &field).size.width,
        "ongoing composition",
    );
    assert!(editing.hasMarkedText());
    type_text(window, "你");
    assert_eq!(field.stringValue().to_string(), "你");
    until("the edited field returning home", || {
        (pad.frame().size.width - pad.bounds().size.width).abs() < 0.001
    });
    assert!(field.currentEditor().is_some_and(|e| std::ptr::eq(
        &*e,
        &*editing as &nsh_platform_macos::objc2_app_kit::NSText
    )));
}

#[component]
fn FocusOrder() -> impl IntoElement {
    let field = |name: &'static str| {
        input()
            .auto_focus(true)
            .default_value(name)
            .w_full()
            .h(px(30.0))
    };
    view()
        .size_full()
        .bind_scale(&animated_value(0.9))
        .child(field("First"))
        .child(field("Second"))
}

/// Both fields want focus in the same batch. The last request wins.
/// A later focus and selection must survive every outstanding fallback.
fn check_focus_order(surface: &platform::AppView, window: &NSWindow) {
    let root = surface.view();
    surface.load(platform::App::Rust(platform::Root::of::<FocusOrder>()));
    let field = |name: &str| {
        find(&root, &|v| {
            v.downcast_ref::<NSTextField>()
                .is_some_and(|f| f.stringValue().to_string() == name)
        })
        .and_then(|v| v.downcast::<NSTextField>().ok())
    };
    until("the last auto focus request", || {
        field("Second").is_some_and(|f| f.currentEditor().is_some())
    });
    let first = field("First").unwrap();
    assert!(window.makeFirstResponder(Some(&first)));
    let selection = NSRange::new(1, 2);
    first.currentEditor().unwrap().setSelectedRange(selection);
    pump(100);
    assert_eq!(first.currentEditor().unwrap().selectedRange(), selection);
    assert!(field("Second").unwrap().currentEditor().is_none());
}

static EDITOR_KIND: AtomicUsize = AtomicUsize::new(0);

/// A multiline placeholder belongs to its own editor even when the
/// input keeps its node and changes the type of control at runtime.
#[component]
fn ChangingEditor() -> impl IntoElement {
    let kind = signal(0);
    set_interval(Duration::from_millis(10), move || {
        let next = EDITOR_KIND.load(Ordering::SeqCst);
        if next != kind.get_untracked() {
            kind.set(next);
        }
    });
    view().size_full().bind_scale(&animated_value(0.9)).child(
        input()
            .w_full()
            .h(px(80.0))
            .multiline(move || kind.get() == 0)
            .masked(move || kind.get() == 2)
            .placeholder("Editor hint"),
    )
}

fn check_editor_changes(surface: &platform::AppView, window: &NSWindow) {
    use platform::objc2_app_kit::NSSecureTextField;
    let root = surface.view();
    surface.load(platform::App::Rust(platform::Root::of::<ChangingEditor>()));
    let hint = || {
        find(&root, &|v| {
            v.downcast_ref::<NSTextField>()
                .is_some_and(|f| f.stringValue().to_string() == "Editor hint")
        })
    };
    let area = || {
        find(&root, &|v| {
            v.downcast_ref::<NSTextView>()
                .is_some_and(|a| !a.isFieldEditor())
        })
        .and_then(|v| v.downcast::<NSTextView>().ok())
    };
    until("the multiline hint", || {
        area().is_some() && hint().is_some_and(|v| !v.isHiddenOrHasHiddenAncestor())
    });
    assert!(window.makeFirstResponder(Some(&area().unwrap())));
    type_text(window, "示例 abc");
    assert!(hint().unwrap().isHidden());
    for next in [1, 2, 0] {
        EDITOR_KIND.store(next, Ordering::SeqCst);
        if next == 0 {
            until("the multiline editor again", || {
                area().is_some_and(|a| a.string().to_string() == "示例 abc")
                    && hint().is_some_and(|v| v.isHidden())
            });
        } else {
            until("the field with the same text", || {
                hint().is_none()
                    && editor(&root).is_some_and(|f| {
                        f.downcast_ref::<NSSecureTextField>().is_some() == (next == 2)
                            && f.stringValue().to_string() == "示例 abc"
                    })
            });
        }
    }
    let area = area().unwrap();
    assert!(window.makeFirstResponder(Some(&area)));
    area.setSelectedRange(NSRange::new(0, area.string().length()));
    // SAFETY: the live text view is first responder on the main thread.
    unsafe { area.delete(None) };
    until("the restored hint", || {
        hint().is_some_and(|v| !v.isHiddenOrHasHiddenAncestor())
    });
}

static SHOW_STATIC_AUTO_FOCUS: AtomicBool = AtomicBool::new(false);

/// A static view that mounts a single `auto_focus` input with no animations
/// and no deleted views when toggled on.
#[component]
fn StaticAutoFocus() -> impl IntoElement {
    let show = signal(false);
    set_interval(Duration::from_millis(5), move || {
        let next = SHOW_STATIC_AUTO_FOCUS.load(Ordering::SeqCst);
        if next != show.get_untracked() {
            show.set(next);
        }
    });
    view()
        .size_full()
        .test_id("static-auto-focus-root")
        .child(when(
            move || show.get(),
            || {
                input()
                    .auto_focus(true)
                    .default_value("Static")
                    .w_full()
                    .h(px(30.0))
            },
        ))
}

/// Static `autoFocus` in a visible key window focuses on the main run loop
/// without registering a frame callback or waking the display link.
fn check_static_auto_focus(surface: &platform::AppView, window: &NSWindow) {
    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    let root = surface.view();
    window.makeKeyAndOrderFront(None);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    window.makeKeyWindow();
    window.makeFirstResponder(Some(&root));
    SHOW_STATIC_AUTO_FOCUS.store(false, Ordering::SeqCst);
    surface.set_fps_monitor(false);
    surface.load(platform::App::Rust(platform::Root::of::<StaticAutoFocus>()));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if !window.isKeyWindow() {
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);
            window.makeKeyAndOrderFront(None);
            window.makeKeyWindow();
        }
        let mounted = view_with_id(&root, "static-auto-focus-root").is_some();
        #[cfg(feature = "dev")]
        let idle = !surface.display_link_running();
        #[cfg(not(feature = "dev"))]
        let idle = true;
        if mounted && window.isKeyWindow() && idle {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "static auto-focus root mounted, key, and idle never happened (mounted={mounted}, key={}, active={}, idle={idle}, root_subviews={})",
            window.isKeyWindow(),
            app.isActive(),
            root.subviews().count(),
        );
        pump(10);
    }
    assert!(
        window.isKeyWindow(),
        "static auto-focus window did not become key"
    );
    let field = || {
        find(&root, &|v| {
            v.downcast_ref::<NSTextField>()
                .is_some_and(|f| f.stringValue().to_string() == "Static")
        })
        .and_then(|v| v.downcast::<NSTextField>().ok())
    };
    SHOW_STATIC_AUTO_FOCUS.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        #[cfg(feature = "dev")]
        assert!(
            !surface.display_link_running(),
            "static autoFocus left a frame callback running"
        );
        if field().is_some_and(|f| f.currentEditor().is_some()) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "static autoFocus never focused the field"
        );
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.001));
    }
    for _ in 0..20 {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.001));
        #[cfg(feature = "dev")]
        assert!(
            !surface.display_link_running(),
            "static autoFocus left a frame callback running"
        );
    }
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app.finishLaunching();
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(
                NSPoint::new(200.0, 200.0),
                NSSize::new(VIEWPORT.0, VIEWPORT.1),
            ),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str("NSH scaled input regression"));
    let options = platform::AppOptions {
        size: (VIEWPORT.0 as i32, VIEWPORT.1 as i32),
        ..Default::default()
    };
    let surface: std::rc::Rc<platform::AppView> = platform::AppView::new(mtm, options);
    window.setContentView(Some(&surface.view()));
    surface.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    // Activation completes asynchronously; wait before synthetic clicks and
    // key-window checks so the window starts active and key.
    let wait = Instant::now() + Duration::from_secs(2);
    while !(app.isActive() && window.isKeyWindow()) && Instant::now() < wait {
        pump(10);
    }
    let root = surface.view();
    let failures = RefCell::new(Vec::new());
    let fail = |what: String| failures.borrow_mut().push(what);

    until("the field", || editor(&root).is_some());
    let field = editor(&root).expect("the editor");
    let pad = pad(&field).expect("the pad");
    let input = view_with_id(&root, "field").expect("the input view");

    // The pad carries the scale in its geometry, with the input view's
    // space as its bounds, so AppKit draws the text at the scale it shows
    // at and converts presses at that scale.
    let frame = pad.frame().size;
    let bounds = pad.bounds().size;
    if (frame.width - bounds.width * SCALE).abs() > GEOMETRY_TOLERANCE
        || (frame.height - bounds.height * SCALE).abs() > GEOMETRY_TOLERANCE
    {
        fail(format!(
            "the pad's frame {frame:?} is not {SCALE} times its bounds {bounds:?}"
        ));
    }
    if pad.isDescendantOf(&input) {
        fail("the pad is still inside the input view".into());
    }

    // The pad rides directly above the transformed view in its parent's
    // container, so a sibling stacked over that view stays over the pad.
    let scaled = view_with_id(&root, "scaled").expect("the scaled view");
    let cover = view_with_id(&root, "cover").expect("the cover");
    // SAFETY: AppKit's getters, on the main thread.
    let holder = unsafe { scaled.superview() }.expect("the scaled view's container");
    let pad_holder = unsafe { pad.superview() };
    let subs: Vec<_> = holder.subviews().iter().collect();
    let index = subs.iter().position(|v| std::ptr::eq(&**v, &*pad));
    let below = index
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| subs.get(i));
    let above = index.and_then(|i| {
        subs.iter()
            .position(|v| std::ptr::eq(&**v, &*cover))
            .map(|c| c > i)
    });
    if !pad_holder.is_some_and(|s| std::ptr::eq(&*s, &*holder))
        || !below.is_some_and(|v| std::ptr::eq(&**v, &*scaled))
        || above != Some(true)
    {
        fail("the pad is not stacked directly above the scaled view, under the cover".into());
    }

    // It draws where the input view does, its text inside the box.
    let box_rect = drawn(&window, &input);
    let editor_rect = drawn(&window, &field);
    let inside = editor_rect.origin.x >= box_rect.origin.x - 4.0
        && editor_rect.origin.y >= box_rect.origin.y - 1.0
        && editor_rect.origin.x + editor_rect.size.width
            <= box_rect.origin.x + box_rect.size.width + 4.0
        && editor_rect.origin.y + editor_rect.size.height
            <= box_rect.origin.y + box_rect.size.height + 1.0;
    if !inside {
        fail(format!(
            "the editor {editor_rect:?} does not draw in the box {box_rect:?}"
        ));
    }
    near(
        box_rect.origin.x,
        20.0 + FIELD.0 as f64 * SCALE,
        "the box drawn at x",
    );
    near(
        box_rect.origin.y,
        20.0 + FIELD.1 as f64 * SCALE,
        "the box drawn at y",
    );
    near(
        box_rect.size.width,
        FIELD.2 as f64 * SCALE,
        "the box drawn width",
    );

    // A click at the drawn left edge puts the caret before the text; at
    // the middle, in it; at the right edge, after it. The untransformed
    // geometry put all of them beside the field.
    let caret = |field: &NSTextField| {
        field
            .currentEditor()
            .map(|e| {
                let range = e.selectedRange();
                if range.length == 0 {
                    range.location
                } else {
                    usize::MAX
                }
            })
            .unwrap_or(usize::MAX)
    };
    // A press in the box's padding, above the editor: the pad sends it to
    // the editor at the clicked x, as a press on an input's padding does.
    let padding = box_rect.origin.y + 4.0;
    let before = OUTSIDE_PRESSES.load(Ordering::SeqCst);
    click(&window, box_rect.origin.x + 3.0, padding);
    until("one outside press from the input", || {
        OUTSIDE_PRESSES.load(Ordering::SeqCst) == before + 1
    });
    until("the field's focus", || field.currentEditor().is_some());
    let start = caret(&field);
    if start != 0 {
        fail(format!(
            "a click at the box's left put the caret at {start}"
        ));
    }
    type_text(&window, "X");
    pump(80);
    if field.stringValue().to_string() != "XHello world" {
        fail(format!(
            "typing at the caret gave `{}`",
            field.stringValue()
        ));
    }

    // A press elsewhere in the drawn box reaches the editor at the text
    // position drawn there: AppKit maps the window point through the pad's
    // scaled geometry, so the insertion index follows the scaled box. (The
    // window's field editor only moves its caret for presses while the test
    // app, started from a terminal, has the key; this asks the same text
    // view where a press would put it.)
    let editor = field
        .currentEditor()
        .and_then(|e| e.downcast::<NSTextView>().ok())
        .expect("the focused editor");
    let middle_y = box_rect.origin.y + box_rect.size.height / 2.0;
    let insertion = |x: f64| {
        let at = to_window(&window, x, middle_y);
        let local = editor.convertPoint_fromView(at, None);
        editor.characterIndexForInsertionAtPoint(local)
    };
    let end = insertion(box_rect.origin.x + box_rect.size.width - 3.0);
    if end != "XHello world".len() {
        fail(format!(
            "a press at the box's right maps to {end}, not {}",
            "XHello world".len()
        ));
    }
    let middle = insertion(box_rect.origin.x + 80.0);
    if !(3..="XHello world".len() - 2).contains(&middle) {
        fail(format!("a press in the text maps to {middle}, not in it"));
    }

    // A sibling stacked over the scaled view takes the press where it shows:
    // the pad under it must not swallow it (it used to sit above every
    // sibling, on the host view itself).
    let before = COVER_PRESSES.load(Ordering::SeqCst);
    click(
        &window,
        (COVER.0 + COVER.2 / 2.0) as f64,
        (COVER.1 + COVER.3 / 2.0) as f64,
    );
    pump(150);
    let pressed = COVER_PRESSES.load(Ordering::SeqCst);
    if pressed != before + 1 {
        fail(format!(
            "a press under the cover reached the pad (cover presses {before} to {pressed})"
        ));
    }

    surface.load(platform::App::Rust(platform::Root::of::<ClippedPage>()));
    until("the clipped field", || {
        view_with_id(&root, "clipped-field").is_some()
    });
    pump(100);
    let field = self::editor(&root).expect("the clipped editor");
    let input = view_with_id(&root, "clipped-field").unwrap();
    let box_rect = drawn(&window, &input);
    let native_rect = field.convertRect_toView(field.bounds(), None);
    near(
        native_rect.size.width,
        (200.0 + 4.0) * 0.6,
        "clipped native width",
    );
    click(&window, box_rect.origin.x + 2.0, box_rect.origin.y + 3.0);
    until("the clipped editor's focus", || {
        field.currentEditor().is_some()
    });
    type_text(&window, "X");
    assert_eq!(field.stringValue().to_string(), "XClipped editor");

    // A field can get the same shared field editor back after a move.
    // Checking focus alone would miss ending the edit and restarting it.
    let center = NSNotificationCenter::defaultCenter();
    let ended = Rc::new(Cell::new(false));
    let block = RcBlock::new({
        let ended = ended.clone();
        move |_: NonNull<NSNotification>| ended.set(true)
    });
    // SAFETY: notifications for this field are synchronous on the main thread.
    let observer = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSControlTextDidEndEditingNotification),
            Some(&field),
            None,
            &block,
        )
    };
    let pad = self::pad(&field).unwrap();
    let hits_pad = |x, y| {
        let p = root.convertPoint_fromView(to_window(&window, x, y), None);
        root.hitTest(p).is_some_and(|hit| hit.isDescendantOf(&pad))
    };
    for (step, scale) in [(0, 0.6), (1, 1.0), (2, 1.4)] {
        CLIPPED_STEP.store(step, Ordering::SeqCst);
        pump(150);
        near(
            field.convertRect_toView(field.bounds(), None).size.width,
            204.0 * scale,
            "native width after zoom",
        );
        near(
            field.convertRect_toView(field.bounds(), None).origin.x,
            40.0 - 2.0 * scale,
            "native position after zoom",
        );
        // AppKit insets the accessible frame from the field's native edge.
        // It must still have the drawn field's center and scale.
        let accessible = field.accessibilityFrame();
        let native = window.convertRectToScreen(field.convertRect_toView(field.bounds(), None));
        near(
            accessible.origin.x + accessible.size.width / 2.0,
            native.origin.x + native.size.width / 2.0,
            "accessible center after zoom",
        );
        assert!((accessible.size.width - 204.0 * scale).abs() < 4.0);
        assert!(field.currentEditor().is_some(), "zoom lost the edit");
        assert!(hits_pad(40.0 + 30.0 * scale, 30.0 + 80.0 * scale));
        assert!(
            !hits_pad(40.0 + 190.0 * scale, 30.0 + 80.0 * scale),
            "nested clip leaked a hit"
        );
        assert!(
            !hits_pad(40.0 + 30.0 * scale, 30.0 + 110.0 * scale),
            "viewport clip leaked a hit"
        );
    }
    // SAFETY: the observer belongs to this center.
    unsafe { center.removeObserver(observer.as_ref()) };
    assert!(!ended.get(), "zoom restarted the field editor");
    CLIPPED_STEP.store(3, Ordering::SeqCst);
    pump(200);
    near(drawn(&window, &input).origin.y, 30.0, "scrolled editor y");
    assert!(hits_pad(40.0 + 30.0 * 1.4, 30.0 + 10.0 * 1.4));
    assert!(
        !hits_pad(40.0 + 1.4, 30.0 + 1.4),
        "rounded viewport corner leaked a hit"
    );
    CLIPPED_STEP.store(4, Ordering::SeqCst);
    pump(200);
    assert!(!hits_pad(60.0, 40.0), "fully clipped editor leaked a hit");
    CLIPPED_STEP.store(5, Ordering::SeqCst);
    pump(200);
    assert!(field.currentEditor().is_some(), "scrolling lost the edit");
    type_text(&window, "Y");
    assert_eq!(field.stringValue().to_string(), "XYClipped editor");

    animated_dialog(&surface, &window);
    check_empty_line(&surface, &window, true);
    check_empty_line(&surface, &window, false);
    check_focus_order(&surface, &window);
    check_editor_changes(&surface, &window);
    check_static_auto_focus(&surface, &window);
    surface.stop();
    window.close();
    let failures = failures.into_inner();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    println!("scaled_input: the field under a scaled view draws and edits where it shows");
    println!(
        "scaled_input: nested and rounded clips, scrolling, focus and accessibility checked at 0.6, 1.0 and 1.4"
    );
}
