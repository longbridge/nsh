//! The links in a text are stops of Tab, as in the headless driver, the TUI
//! and a browser: after their text, in text order, one stop for a link over
//! two lines, none for one that is not `focusable`, disabled or cut away.
//! Return and Space press the link with the focus, a text drawn again or
//! moved to another parent keeps it, a dialog and an alert give it back, and
//! a link that goes leaves it to the window's root. The texts stay layers of
//! their parents': only the one with the focus has a view in the window. Read
//! from the page's own events in a real `AppView`, keys sent as AppKit sends
//! them.
//!
//! `NSH_LINK_TAB_STOPS_CHECK_ONLY=1` runs this check alone.
use std::{
    rc::Rc,
    sync::{
        Mutex,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_base::{alert_dialog, nav_page, nav_stack, popover};
use nsh_core::{ModalAnimation, element::modal, prelude::*};
#[cfg(feature = "js")]
use nsh_platform_macos::objc2_foundation::NSContainsRect;
use nsh_platform_macos::{
    self as platform,
    objc2::{
        MainThreadMarker, MainThreadOnly, Message, msg_send, rc::Retained, runtime::AnyObject,
    },
    objc2_app_kit::{
        NSAccessibility, NSAlertFirstButtonReturn, NSApplication, NSBackingStoreType, NSEvent,
        NSEventModifierFlags, NSEventType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{
        NSArray, NSDate, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize, NSString,
    },
};
use objc2_core_graphics::CGPath;
use objc2_quartz_core::{CALayer, CAShapeLayer};

/// What the page does next: one of the constants below.
static ACTION: AtomicU8 = AtomicU8::new(0);
/// Writes other words before the links.
const REWRITE: u8 = 1;
/// Takes `guide` out of its text, or puts one there.
const DROP_GUIDE: u8 = 2;
const PUT_GUIDE: u8 = 3;
const DISABLE_TEXT: u8 = 4;
const ENABLE_TEXT: u8 = 5;
const HIDE_TEXT: u8 = 6;
const SHOW_TEXT: u8 = 7;
/// Leaves the first text alone in the window.
const DROP_THE_REST: u8 = 8;
const OPEN_DIALOG: u8 = 9;
const CLOSE_DIALOG: u8 = 10;
const SHOW_ALERT: u8 = 11;
const FOCUS_BEFORE: u8 = 12;
const FOCUS_WHOLE: u8 = 13;
const BLUR_WHOLE: u8 = 14;
const FOCUS_BUTTON: u8 = 15;
/// Turns the lines around, and puts a stop before them.
const REVERSE: u8 = 16;
const PUT_STOP: u8 = 17;
/// Fades a row, which makes views of it and the rows beside it outside a batch.
const FADE: u8 = 18;
const DROP_ROW: u8 = 19;

/// What the page's stops heard since the last [`heard`]: `+id` as `id` takes
/// the focus, `-id` as it loses it, `id` as it is pressed.
static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn note(event: String) {
    EVENTS.lock().unwrap().push(event);
}

fn heard() -> String {
    std::mem::take(&mut *EVENTS.lock().unwrap()).join(" ")
}

/// `el` as a stop that notes what it hears.
fn noted<E: Interactive>(el: E, id: &'static str) -> E {
    el.on_press(move || note(id.into()))
        .on_focus(move || note(format!("+{id}")))
        .on_blur(move || note(format!("-{id}")))
}

fn stop(id: &'static str) -> View {
    noted(view().test_id(id).h(px(20.0)), id).child(text(id))
}

fn link(id: &'static str, words: &'static str) -> Text {
    noted(text(words), id)
}

fn row(id: &'static str) -> View {
    view().child(text("See ").child(link(id, id)))
}

#[component]
fn Page() -> impl IntoElement {
    let words = signal("Read the ");
    let guide_there = signal(true);
    let disabled = signal(false);
    let hidden = signal(false);
    let rest = signal(true);
    let dialog = signal(false);
    let before = element_ref();
    let whole = element_ref();
    set_interval(Duration::from_millis(5), move || {
        match ACTION.swap(0, Ordering::SeqCst) {
            REWRITE => words.set("Before you come to us, read the "),
            DROP_GUIDE => guide_there.set(false),
            PUT_GUIDE => guide_there.set(true),
            DISABLE_TEXT => disabled.set(true),
            ENABLE_TEXT => disabled.set(false),
            HIDE_TEXT => hidden.set(true),
            SHOW_TEXT => hidden.set(false),
            DROP_THE_REST => rest.set(false),
            OPEN_DIALOG => dialog.set(true),
            CLOSE_DIALOG => dialog.set(false),
            SHOW_ALERT => drop(alert_dialog().title("Sure?").action("ok", "OK").show()),
            FOCUS_BEFORE => before.focus(),
            FOCUS_WHOLE => whole.focus(),
            BLUR_WHOLE => whole.blur(),
            _ => {}
        }
    });
    view()
        .size_full()
        .p(px(12.0))
        .gap(px(6.0))
        .child(when(
            move || rest.get(),
            move || stop("before").element_ref(&before),
        ))
        .child(
            view()
                .style_when(move || hidden.get(), |s| s.hidden())
                .child(
                    text(move || words.get())
                        .w(px(220.0))
                        .disabled(move || disabled.get())
                        .child(when(move || guide_there.get(), || link("guide", "guide")))
                        .child(text(", the "))
                        .child(link("list", "list of papers you have to bring with you"))
                        .child(link("away", ", not this").focusable(false))
                        .child(link("off", ", nor this").disabled(true)),
                ),
        )
        .child(when(
            move || rest.get(),
            move || {
                view()
                    .gap(px(6.0))
                    .child(
                        text("One line that has no room at all for the ")
                            .w(px(120.0))
                            .number_of_lines(1u32)
                            .child(link("cut", "link at its end")),
                    )
                    .child(
                        noted(text("All of it, or "), "whole")
                            .element_ref(&whole)
                            .child(link("inner", "a part")),
                    )
                    .child(
                        text("Next to ")
                            .child(link("near", "a link"))
                            .child(text(" "))
                            .child(noted(view().w(px(20.0)).h(px(12.0)), "chip")),
                    )
                    .child(stop("after"))
            },
        ))
        .child(when(
            move || dialog.get(),
            || {
                modal()
                    .animation(ModalAnimation::None)
                    .child(stop("answer"))
            },
        ))
}

/// A link in a card that is a stop itself, in a row, in the cells on both sides
/// of a button, and in a row after them.
#[component]
fn Rows() -> impl IntoElement {
    let dialog = signal(false);
    let button = element_ref();
    set_interval(Duration::from_millis(5), move || {
        match ACTION.swap(0, Ordering::SeqCst) {
            OPEN_DIALOG => dialog.set(true),
            FOCUS_BUTTON => button.focus(),
            _ => {}
        }
    });
    let cell = |id| row(id).role(AccessibilityRole::Cell);
    view()
        .size_full()
        .p(px(12.0))
        .gap(px(6.0))
        .child(noted(view(), "card").child(text("See ").child(link("inside", "inside"))))
        .child(row("one"))
        .child(
            view()
                .flex_row()
                .gap(px(6.0))
                .child(cell("left"))
                .child(stop("button").element_ref(&button))
                .child(cell("right")),
        )
        .child(row("two"))
        .child(when(
            move || dialog.get(),
            || {
                modal()
                    .animation(ModalAnimation::None)
                    .child(stop("answer"))
            },
        ))
}

/// Rows with a link each in one view, where the rows are only layers too.
#[component]
fn List() -> impl IntoElement {
    let rows = ["first", "second", "third", "fourth"];
    view()
        .size_full()
        .p(px(12.0))
        .gap(px(6.0))
        .child(stop("button"))
        .child(view().gap(px(6.0)).children(rows.map(row)))
}

/// Texts straight in one view: lines, and a row laid out from the right.
#[component]
fn Lines() -> impl IntoElement {
    let lines = signal(vec!["first", "", "second", "third"]);
    let stop_there = signal(false);
    set_interval(Duration::from_millis(5), move || {
        match ACTION.swap(0, Ordering::SeqCst) {
            REVERSE => lines.update(|lines| lines.reverse()),
            PUT_STOP => stop_there.set(true),
            _ => {}
        }
    });
    let line = |id: &'static str| match id {
        "" => text("No link here"),
        id => text("See ").child(link(id, id)),
    };
    view()
        .size_full()
        .p(px(12.0))
        .gap(px(6.0))
        .child(stop("button"))
        .child(
            view()
                .test_id("lines")
                .gap(px(6.0))
                .child(when(move || stop_there.get(), || stop("new")))
                .child(each(
                    move || lines.get(),
                    |id| *id,
                    move |id, _| line(id.get()),
                )),
        )
        .child(
            view()
                .flex_row_reverse()
                .children(["right", "left"].map(|id| line(id).w(px(100.0)))),
        )
}

/// Rows that are only layers until one of them fades.
#[component]
fn Fading() -> impl IntoElement {
    let fade = animated_value(1.0);
    let there = signal(true);
    set_interval(Duration::from_millis(5), move || {
        match ACTION.swap(0, Ordering::SeqCst) {
            FADE => fade.set(0.5),
            DROP_ROW => there.set(false),
            _ => {}
        }
    });
    view()
        .size_full()
        .p(px(12.0))
        .gap(px(6.0))
        .child(stop("button"))
        .child(
            view()
                .gap(px(6.0))
                .child(view().bind_opacity(&fade).child(text("Fades")))
                .child(when(move || there.get(), || row("goes")))
                .child(row("stays")),
        )
}

/// An open popover after a text with links, in a panel of its own.
#[component]
fn Overlay() -> impl IntoElement {
    view()
        .size_full()
        .p(px(12.0))
        .gap(px(6.0))
        .items_start()
        .child(stop("button"))
        .child(
            popover()
                .default_open(true)
                .trigger(
                    view().child(row("one")).child(
                        view()
                            .gap(px(6.0))
                            .children(["two", "three"].map(|id| text("See ").child(link(id, id)))),
                    ),
                )
                .child(stop("inside").w(px(60.0))),
        )
        .child(row("four"))
}

/// A link on a screen, and one on the screen under it.
#[component]
fn Screens() -> impl IntoElement {
    view().size_full().child(
        nav_stack()
            .flex_1()
            .child(nav_page().key("under").child(row("under")))
            .child(
                nav_page()
                    .key("top")
                    .child(row("top"))
                    .child(stop("button")),
            ),
    )
}

/// A text with a link that moves between two slots, one of them with a text
/// of its own. Only JS keeps an element as it moves.
#[cfg(feature = "js")]
const MOVES: &str = r#"
    import { host, mount } from "nsh";
    import { append, element, prop } from "nsh:rt";
    mount(() => {
        const root = element("view");
        prop(root, "style", { flex: 1, padding: 12, gap: 12 });
        const text = element("text");
        const slots = ["a", "b"].map((id) => {
            const slot = element("view");
            prop(slot, "testID", id);
            prop(slot, "style", { height: 60, padding: 8 });
            append(root, slot);
            host.on(id, () => append(slot, text));
            return slot;
        });
        const other = element("text");
        append(other, "Other words");
        append(slots[1], other);
        const link = element("text");
        for (const [event, note] of [["onFocus", "+guide"], ["onBlur", "-guide"], ["onPress", "guide"]]) {
            prop(link, event, () => host.post("heard", note));
        }
        append(link, "guide");
        append(text, "Read the ");
        append(text, link);
        append(slots[0], text);
        return root;
    });
"#;

fn find(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|v| v.to_string() == id)
    {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|v| find(&v, id))
}

/// How many views are in `view`.
fn views(view: &NSView) -> usize {
    view.subviews().iter().map(|v| 1 + views(&v)).sum()
}

/// Presses the key `code` that types `chars`, sent to the window as AppKit
/// sends it.
fn key(window: &NSWindow, code: u16, chars: &str, flags: NSEventModifierFlags) {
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
            code,
        )
        .expect("a key event");
        window.sendEvent(&event);
    }
}

fn pump(ms: u64) {
    NSRunLoop::currentRunLoop()
        .runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(ms as f64 / 1000.0));
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never happened");
        pump(5);
    }
}

/// The accessibility role of what an assistive technology finds focused.
fn focused_role(window: &NSWindow) -> Option<String> {
    // SAFETY: accessibility getters: the element, and its role, a string.
    let role: Option<Retained<NSString>> = unsafe {
        let focused: Option<Retained<AnyObject>> = msg_send![window, accessibilityFocusedUIElement];
        msg_send![&*focused?, accessibilityRole]
    };
    role.map(|role| role.to_string())
}

/// An app in a window of its own.
struct Shown {
    window: Retained<NSWindow>,
    root: Retained<NSView>,
    app: Rc<platform::AppView>,
}

impl Shown {
    /// `app` once its view `id` is there.
    fn new(
        mtm: MainThreadMarker,
        options: platform::AppOptions,
        app: platform::App,
        id: &str,
    ) -> Self {
        // SAFETY: a plain titled window, released by its owner.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(320.0, 320.0)),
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
                size: (320, 320),
                ..options
            },
        );
        let root = view.view();
        window.setContentView(Some(&root));
        view.load(app);
        window.makeKeyAndOrderFront(None);
        until("the page mounts", || find(&root, id).is_some());
        pump(100);
        Self {
            window,
            root,
            app: view,
        }
    }

    fn tab(&self, times: usize) -> String {
        for _ in 0..times {
            key(&self.window, 48, "\t", NSEventModifierFlags::empty());
            pump(30);
        }
        heard()
    }

    fn back(&self, times: usize) -> String {
        for _ in 0..times {
            key(&self.window, 48, "\u{19}", NSEventModifierFlags::Shift);
            pump(30);
        }
        heard()
    }

    fn press(&self, code: u16, chars: &str) -> String {
        key(&self.window, code, chars, NSEventModifierFlags::empty());
        pump(30);
        heard()
    }

    fn close(self) {
        self.app.stop();
        self.window.close();
    }
}

fn act(action: u8) -> String {
    ACTION.store(action, Ordering::SeqCst);
    pump(100);
    heard()
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    every_kind(mtm);
    one_after_the_other(mtm);
    #[cfg(feature = "js")]
    moved(mtm);
    println!("link tab stops: ok");
}

/// The links of `Page`.
fn every_kind(mtm: MainThreadMarker) {
    let page = platform::App::Rust(platform::Root::of::<Page>());
    let shown = Shown::new(mtm, Default::default(), page, "after");
    let window = &shown.window;
    let tab = |times| shown.tab(times);
    let back = |times| shown.back(times);
    let press = |code, chars| shown.press(code, chars);

    // Through all of them, and back.
    assert_eq!(
        tab(8),
        "+before -before +guide -guide +list -list +whole -whole +inner -inner +near -near \
         +chip -chip +after"
    );
    assert_eq!(
        back(7),
        "-after +chip -chip +near -near +inner -inner +whole -whole +list -list +guide -guide \
         +before"
    );

    // The app moves the focus from a link to its text, and takes off the
    // text only its own.
    assert_eq!(
        tab(4),
        "-before +guide -guide +list -list +whole -whole +inner"
    );
    assert_eq!(act(BLUR_WHOLE), "");
    assert_eq!(act(FOCUS_WHOLE), "-inner +whole");
    assert_eq!(press(36, "\r"), "whole");
    assert_eq!(act(BLUR_WHOLE), "-whole");
    assert_eq!(tab(1), "+before");

    // Return, the keypad's Enter and Space press it.
    assert_eq!(tab(1), "-before +guide");
    assert_eq!(press(36, "\r"), "guide");
    assert_eq!(press(76, "\u{3}"), "guide");
    assert_eq!(press(49, " "), "guide");
    assert_eq!(focused_role(window).as_deref(), Some("AXLink"));

    // The text laid out anew keeps the focus where it is, and the ring goes
    // to where the link stands now.
    let before = ring(window).expect("the ring");
    assert_eq!(act(REWRITE), "");
    let after = ring(window).expect("the ring");
    assert!(
        before.origin != after.origin,
        "the ring stayed at {after:?}"
    );
    assert_eq!(press(36, "\r"), "guide");
    assert_eq!(tab(1), "-guide +list");

    // A dialog keeps Tab from the links under it and gives the focus back.
    assert_eq!(act(OPEN_DIALOG), "-list +answer");
    assert_eq!(tab(1), "");
    assert_eq!(act(CLOSE_DIALOG), "+list");

    // So does an alert, from where the app moved it meanwhile.
    assert_eq!(act(SHOW_ALERT), "");
    let alert = window.attachedSheet().expect("the alert");
    assert_eq!(act(FOCUS_BEFORE), "-list +before");
    window.endSheet_returnCode(&alert, NSAlertFirstButtonReturn);
    until("the alert gone", || window.attachedSheet().is_none());
    pump(100);
    assert_eq!(heard(), "-before +list");

    // A link that goes hears nothing more, as any view, and leaves the focus
    // to the root: Tab starts over.
    assert_eq!(back(1), "-list +guide");
    assert_eq!(act(DROP_GUIDE), "");
    assert_eq!(press(36, "\r"), "");
    assert_eq!(tab(2), "+before -before +list");
    assert_eq!(act(PUT_GUIDE), "");
    assert_eq!(back(1), "-list +guide");

    // The text out of the keyboard's reach takes its links along.
    assert_eq!(act(DISABLE_TEXT), "-guide");
    assert_eq!(tab(2), "+before -before +whole");
    assert_eq!(act(ENABLE_TEXT), "");
    assert_eq!(back(1), "-whole +list");
    assert_eq!(act(HIDE_TEXT), "-list");
    assert_eq!(tab(2), "+before -before +whole");
    assert_eq!(act(SHOW_TEXT), "");
    assert_eq!(back(1), "-whole +list");

    // The only stops there are: Tab comes around in their text.
    assert_eq!(act(DROP_THE_REST), "");
    assert_eq!(tab(2), "-list +guide -guide +list");
    assert_eq!(back(2), "-list +guide -guide +list");
    assert_eq!(act(DROP_GUIDE), "");
    assert_eq!(tab(1), "", "the only stop keeps the focus");
    assert_eq!(press(36, "\r"), "list");
    shown.close();
}

/// Only the text with the focus has a view, wherever Tab comes from.
fn one_after_the_other(mtm: MainThreadMarker) {
    let show = |page| {
        let shown = Shown::new(mtm, Default::default(), platform::App::Rust(page), "button");
        let at_first = views(&shown.root);
        (shown, at_first)
    };
    let rows = || show(platform::Root::of::<Rows>());

    let (shown, at_first) = rows();
    assert_eq!(shown.tab(2), "+card -card +inside");
    assert_eq!(views(&shown.root), at_first + 1, "one text");
    assert_eq!(shown.tab(1), "-inside +one");
    assert_eq!(views(&shown.root), at_first + 1, "the other text");
    assert_eq!(
        shown.tab(5),
        "-one +left -left +button -button +right -right +two -two +card"
    );
    shown.close();

    let (shown, at_first) = rows();
    assert_eq!(shown.back(1), "+two");
    assert_eq!(views(&shown.root), at_first + 1, "one text, from the end");
    assert_eq!(
        shown.back(5),
        "-two +right -right +button -button +left -left +one -one +inside"
    );
    shown.close();

    // Rows that are only layers too, and stay that.
    let list = || show(platform::Root::of::<List>());
    let (shown, at_first) = list();
    assert_eq!(shown.tab(2), "+button -button +first");
    assert_eq!(views(&shown.root), at_first + 1, "one text of a row");
    assert_eq!(shown.tab(1), "-first +second");
    assert_eq!(views(&shown.root), at_first + 1, "the next row's text");
    assert_eq!(
        shown.tab(3),
        "-second +third -third +fourth -fourth +button"
    );
    shown.close();
    let (shown, at_first) = list();
    assert_eq!(shown.back(1), "+fourth");
    assert_eq!(views(&shown.root), at_first + 1, "a text, from the end");
    assert_eq!(shown.back(2), "-fourth +third -third +second");
    shown.close();

    // From between the cells of a row.
    for (backward, reached) in [(false, "-button +right"), (true, "-button +left")] {
        let (shown, _) = rows();
        assert_eq!(act(FOCUS_BUTTON), "+button");
        let heard = if backward {
            shown.back(1)
        } else {
            shown.tab(1)
        };
        assert_eq!(heard, reached);
        shown.close();
    }

    let lines = || show(platform::Root::of::<Lines>());
    let (shown, at_first) = lines();
    assert_eq!(shown.tab(2), "+button -button +first");
    assert_eq!(views(&shown.root), at_first + 1, "one line");
    let there = find(&shown.root, "lines").expect("the lines");
    assert_eq!(elements(&there), 7, "a text with a link has two elements");
    // As they stand on the screen.
    assert_eq!(
        shown.tab(5),
        "-first +second -second +third -third +left -left +right -right +button"
    );
    assert_eq!(
        shown.back(5),
        "-button +right -right +left -left +third -third +second -second +first"
    );
    // The line keeps the focus, and the ring, as it moves among the others and
    // as all of them become views for a stop beside them.
    let before = ring(&shown.window).expect("the ring");
    assert_eq!(act(REVERSE), "");
    let after = ring(&shown.window).expect("the ring");
    assert!(
        before.origin.y > after.origin.y + 40.0,
        "{before:?} {after:?}"
    );
    assert_eq!(shown.press(36, "\r"), "first");
    assert_eq!(shown.back(1), "-first +second");
    assert_eq!(act(PUT_STOP), "");
    let ring = ring(&shown.window).expect("the ring");
    let there = there.convertRect_toView(there.bounds(), None);
    assert!(
        ring.origin.x > there.origin.x && ring.origin.y > there.origin.y,
        "the ring {ring:?} is in the lines: {there:?}"
    );
    assert_eq!(shown.press(36, "\r"), "second");
    assert_eq!(shown.back(2), "-second +third -third +new");
    assert_eq!(elements(&find(&shown.root, "lines").unwrap()), 8);
    shown.close();

    // The focus of a link leaves with a row that became a view since.
    let (shown, at_first) = show(platform::Root::of::<Fading>());
    assert_eq!(shown.tab(2), "+button -button +goes");
    assert_eq!(views(&shown.root), at_first + 1, "one text");
    assert_eq!(act(FADE), "");
    assert!(views(&shown.root) > at_first + 1, "the rows are views");
    assert_eq!(act(DROP_ROW), "");
    let responder = shown.window.firstResponder();
    let responder = responder.and_then(|r| r.downcast::<NSView>().ok());
    assert!(
        responder.is_some_and(|view| view == shown.root || view.isDescendantOf(&shown.root)),
        "the focus is in the app's views"
    );
    assert!(self::ring(&shown.window).is_none(), "no ring is left");
    assert_eq!(shown.tab(2), "+button -button +stays");
    shown.close();

    // The stops of a popover come after the last text before it.
    let (shown, _) = show(platform::Root::of::<Overlay>());
    let panels = shown.window.childWindows().expect("the popover's panel");
    let panel = panels.firstObject().expect("the popover's panel");
    let from_panel = |chars, flags| {
        key(&panel, 48, chars, flags);
        pump(30);
        heard()
    };
    // The trigger, which tells nothing, is a stop too.
    assert_eq!(
        shown.tab(6),
        "+button -button +one -one +two -two +three -three +inside"
    );
    assert_eq!(
        from_panel("\t", NSEventModifierFlags::empty()),
        "-inside +four"
    );
    assert_eq!(shown.back(1), "-four +inside");
    assert_eq!(
        from_panel("\u{19}", NSEventModifierFlags::Shift),
        "-inside +three"
    );
    assert_eq!(shown.back(3), "-three +two -two +one -one +button");
    shown.close();

    // None under a dialog, nor on a screen under another.
    let (shown, _) = rows();
    assert_eq!(act(OPEN_DIALOG), "+answer");
    let at_first = views(&shown.root);
    assert_eq!(shown.tab(1), "");
    assert_eq!(views(&shown.root), at_first, "no text under the dialog");
    shown.close();
    let (shown, at_first) = show(platform::Root::of::<Screens>());
    assert_eq!(shown.tab(3), "+top -top +button -button +top");
    assert_eq!(
        views(&shown.root),
        at_first + 1,
        "the text of the top screen"
    );
    shown.close();
}

/// The text with the focused link keeps it, and its ring, as it moves.
#[cfg(feature = "js")]
fn moved(mtm: MainThreadMarker) {
    let channel = nsh_engine::HostChannel::new();
    channel.handle("heard", |mut call| {
        if let Some(event) = call.take_data().as_str() {
            note(event.to_owned());
        }
    });
    let mut bundle = nsh_engine::Bundle::source(MOVES.to_owned());
    bundle.policy.declared = Some(
        nsh_core::access::Capabilities::from_json(&serde_json::json!({ "host": true })).unwrap(),
    );
    let options = platform::AppOptions {
        host: channel.clone(),
        ..Default::default()
    };
    let shown = Shown::new(mtm, options, platform::App::Js(bundle), "b");
    assert_eq!(shown.tab(1), "+guide");
    for slot in ["b", "a", "b"] {
        channel.send(slot, serde_json::Value::Null).unwrap();
        pump(100);
        assert_eq!(heard(), "", "the link has the focus in {slot}");
        let there = find(&shown.root, slot).expect("the slot");
        let there = there.convertRect_toView(there.bounds(), None);
        let ring = ring(&shown.window).expect("the ring");
        assert!(
            NSContainsRect(there, ring),
            "the ring {ring:?} is over the text in {slot}: {there:?}"
        );
        assert_eq!(shown.press(36, "\r"), "guide");
    }
    shown.close();
}

/// How many accessibility elements are in `view`, one without its own
/// leaves.
fn elements(view: &NSView) -> usize {
    fn count(element: &AnyObject) -> usize {
        // SAFETY: an accessibility getter of an element, an array of them.
        let children: Option<Retained<NSArray>> =
            unsafe { msg_send![element, accessibilityChildren] };
        let children = children.iter().flat_map(|c| c.iter());
        children.map(|c| 1 + count(&c)).sum()
    }
    count(view.as_ref())
}

/// The box of the ring around the link with the focus, in `window`: the one
/// shape as wide as a ring, wherever its text is drawn.
fn ring(window: &NSWindow) -> Option<NSRect> {
    fn find(layer: &CALayer, root: &CALayer) -> Option<NSRect> {
        if let Some(shape) = layer.downcast_ref::<CAShapeLayer>()
            && shape.lineWidth() == 3.0
            && let Some(path) = shape.path()
        {
            return Some(layer.convertRect_toLayer(CGPath::bounding_box(Some(&*path)), Some(root)));
        }
        // SAFETY: a main-thread read of the layer's sublayers.
        let layers = unsafe { layer.sublayers() }?;
        layers.iter().find_map(|layer| find(&layer, root))
    }
    let root = window.contentView()?;
    let layer = root.layer()?;
    let ring = find(&layer, &layer)?;
    Some(root.convertRect_toView(root.convertRectFromLayer(ring), None))
}
