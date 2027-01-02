//! What the mouse sends a program that tracks it, with NSH's emulator and
//! with one of the app's own.

use std::{
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use nsh_base::{
    TerminalCursor, TerminalEmulator, TerminalEmulatorEvent, TerminalEmulatorFactory, TerminalLine,
    TerminalModes, TerminalMouseTracking, TerminalSize, VtEmulator, terminal,
};
use nsh_core::{
    EventKind, EventPayload, Size, WheelEvent,
    element::{MouseButton, WheelDelta, measure_text},
    keymap::Modifiers,
    platform::Os,
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

/// An app's emulator: it reports its modes itself.
struct Own(VtEmulator, Option<TerminalMouseTracking>);

impl TerminalEmulator for Own {
    fn feed(&mut self, bytes: &[u8]) {
        self.0.feed(bytes);
    }
    fn resize(&mut self, size: TerminalSize) {
        self.0.resize(size);
    }
    fn line_count(&self) -> usize {
        self.0.line_count()
    }
    fn line(&self, index: usize) -> TerminalLine {
        self.0.line(index)
    }
    fn cursor(&self) -> Option<TerminalCursor> {
        self.0.cursor()
    }
    fn take_events(&mut self) -> Vec<TerminalEmulatorEvent> {
        self.0.take_events()
    }
    fn modes(&self) -> TerminalModes {
        let mut modes = TerminalModes::default();
        modes.mouse_tracking = self.1;
        modes
    }
}

/// A cell's width, as the harness measured it.
static CELL: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, PartialEq, Props)]
struct HarnessProps {
    output: String,
    own: bool,
    /// The view around the terminal has a context menu.
    menu: bool,
}

#[component]
fn Harness(props: HarnessProps) -> impl IntoElement {
    let (output, own) = (props.output.clone(), props.own);
    let cell = measure_text("13px monospace", "0000000000") / 10.0;
    CELL.store(cell.0.to_bits(), Ordering::Relaxed);
    provide_context(TerminalEmulatorFactory::new(move |size, scrollback| {
        let mut vt = VtEmulator::new(size, scrollback);
        vt.feed(output.as_bytes());
        match own {
            true => Box::new(Own(vt, Some(TerminalMouseTracking::Press))),
            false => Box::new(vt),
        }
    }));
    let sent = signal(Vec::<String>::new());
    let term = component_ref::<nsh_base::Terminal>();
    view()
        .child(text("Track").on_press(move || {
            let api = term.api::<nsh_base::TerminalApi>().unwrap();
            api.write("\x1b[?1002;1006h".into());
        }))
        .child(
            view()
                .test_id("box")
                .w(px(400.0))
                .h(px(95.0))
                .when(props.menu, |v| v.on_context_menu(|_: &ContextMenuEvent| {}))
                .child(
                    terminal()
                        .component_ref(&term)
                        .font_family("monospace")
                        .flex_1()
                        .on_data(move |d: &SharedString| sent.update(|s| s.push(d.to_string()))),
                ),
        )
        .child(text(move || format!("Sent {:?}", sent.get())))
}

fn start(output: &str, own: bool) -> Headless {
    start_on(output, own, false, Os::Linux)
}

fn start_on(output: &str, own: bool, menu: bool, os: Os) -> Headless {
    let output = output.to_owned();
    let mut config = EngineConfig {
        viewport: Size::new(px(400.0), px(400.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<Harness>(move || {
            HarnessProps {
                output: output.clone(),
                own,
                menu,
            }
        }))
    };
    config.environment.os = os;
    if os == Os::Linux {
        config.environment.idiom = nsh_core::platform::Idiom::Desktop;
    }
    let mut app = Headless::start(config).unwrap();
    app.wait_for("text:$ abc").unwrap();
    after(&mut app);
    app
}

/// What the program got since the start, as the harness shows it.
fn sent(app: &Headless) -> String {
    app.screen()
        .texts()
        .into_iter()
        .find_map(|t| t.strip_prefix("Sent ").map(str::to_owned))
        .unwrap()
}

fn after(app: &mut Headless) -> String {
    app.settle();
    app.wait(Duration::from_millis(50)).unwrap();
    sent(app)
}

/// A report as the harness shows it.
fn report(body: &str) -> String {
    format!("\\u{{1b}}[<{body}")
}

/// The mouse at cell (`col`, `row`) with `shift` and a button, as a
/// platform reports it to every view under it (only the terminal's
/// listen).
fn mouse(
    app: &mut Headless,
    kind: EventKind,
    at: (f32, f32),
    shift: bool,
    pressed: Option<MouseButton>,
    released: Option<MouseButton>,
) -> String {
    let cell = f32::from_bits(CELL.load(Ordering::Relaxed));
    let at = point(px((at.0 + 0.5) * cell), px(5.0 + (at.1 + 0.5) * 18.0));
    let held = Modifiers {
        shift,
        ..Default::default()
    };
    let mut e = MouseEvent::new(at, at, held, pressed);
    e.button = released;
    for id in 1..4096 {
        app.engine()
            .control()
            .dispatch_event(id, kind, EventPayload::Mouse(e));
    }
    after(app)
}

/// The wheel over the terminal, to whatever takes the pointer there.
fn wheel(app: &mut Headless, y: f32) -> String {
    app.wheel("id:box", point(px(0.0), px(y))).unwrap();
    after(app)
}

#[test]
fn a_program_that_does_not_track_gets_no_mouse() {
    for modes in [
        "",
        "\x1b[?1000h",
        "\x1b[?1006h",
        "\x1b[?1002;1006h\x1b[?1002l",
    ] {
        let mut app = start(&format!("$ abc{modes}"), false);
        assert!(app.wait_for("id:terminal-mouse").is_err(), "{modes:?}");
        wheel(&mut app, 36.0);
        assert_eq!(after(&mut app), "[]", "{modes:?}");
    }
}

#[test]
fn a_program_gets_the_events_it_tracks() {
    let (press, drag, all) = (1, 2, 3);
    for (modes, own, level) in [
        ("\x1b[?1000h\x1b[?1006h", false, press),
        ("", true, press),
        ("\x1b[?1002;1006h", false, drag),
        ("\x1b[?1003;1006h", false, all),
    ] {
        let mut app = start(&format!("$ abc{modes}"), own);
        let hovered = mouse(
            &mut app,
            EventKind::MouseMove,
            (2.0, 1.0),
            false,
            None,
            None,
        );
        assert_eq!(
            hovered.contains(&report("35;3;2M")),
            level == all,
            "{hovered}"
        );

        app.drag(
            "id:terminal-mouse",
            point(px(0.0), px(18.0)),
            Default::default(),
        )
        .unwrap();
        let dragged = after(&mut app);
        // From the middle of five rows, one down.
        let col = (200.0 / f32::from_bits(CELL.load(Ordering::Relaxed))) as u32 + 1;
        let down = dragged.find(&report(&format!("0;{col};3M")));
        let moved = dragged.find(&report(&format!("32;{col};4M")));
        let up = dragged.find(&report(&format!("0;{col};4m")));
        assert!(down.is_some() && down < up, "{dragged}");
        assert_eq!(moved.is_some(), level >= drag, "{dragged}");
        assert!(moved.is_none() || (down < moved && moved < up), "{dragged}");

        // One report for an event, however far it goes.
        let before = after(&mut app);
        let wheeled = wheel(&mut app, 18.0);
        assert_eq!(wheeled.matches(&report("65;")).count(), 1, "{wheeled}");
        let wheeled = wheel(&mut app, -100.0);
        assert_eq!(wheeled.matches(&report("64;")).count(), 1, "{wheeled}");
        assert_eq!(
            wheeled.matches(&report("")).count(),
            before.matches(&report("")).count() + 2
        );
    }
}

#[test]
fn the_other_buttons_are_pressed_once() {
    let mut app = start("$ abc\x1b[?1002;1006h", false);
    app.press_button("id:terminal-mouse", None, MouseButton::Middle)
        .unwrap();
    let clicked = after(&mut app);
    assert_eq!(clicked.matches(&report("1;")).count(), 2, "{clicked}");

    // The middle button is told as it goes down, not at its first move.
    let (middle, right) = (Some(MouseButton::Middle), Some(MouseButton::Right));
    let held = mouse(
        &mut app,
        EventKind::MouseDown,
        (1.0, 1.0),
        false,
        middle,
        middle,
    );
    let new = held.strip_prefix(clicked.trim_end_matches(']')).unwrap();
    assert!(new.contains(&report("1;2;2M")), "{new}");
    assert_eq!(new.matches(&report("")).count(), 1, "{new}");
    // Let go outside the view.
    let up = mouse(
        &mut app,
        EventKind::MouseUp,
        (999.0, 1.0),
        false,
        None,
        middle,
    );
    let new = up.strip_prefix(held.trim_end_matches(']')).unwrap();
    assert!(new.contains(&report("1;")) && new.contains(";2m"), "{new}");
    assert_eq!(new.matches(&report("")).count(), 1, "{new}");

    // A drag tells of the press where it began; its release is not a click.
    mouse(
        &mut app,
        EventKind::MouseDown,
        (1.0, 1.0),
        false,
        right,
        right,
    );
    mouse(
        &mut app,
        EventKind::MouseMove,
        (3.0, 1.0),
        false,
        right,
        None,
    );
    let dragged = mouse(&mut app, EventKind::MouseUp, (3.0, 1.0), false, None, right);
    let new = dragged.strip_prefix(up.trim_end_matches(']')).unwrap();
    let want = [report("2;2;2M"), report("34;4;2M"), report("2;4;2m")];
    let mut from = 0;
    for part in &want {
        from += new[from..].find(part.as_str()).expect(new) + part.len();
    }
    assert_eq!(new.matches(&report("")).count(), 3, "{new}");

    // Moved too far for a click, but within the cell.
    let (from, to) = ((3.0, 0.6), (3.0, 1.4));
    mouse(&mut app, EventKind::MouseDown, from, false, right, right);
    mouse(&mut app, EventKind::MouseMove, to, false, right, None);
    let clicked = mouse(&mut app, EventKind::MouseUp, to, false, None, right);
    let new = clicked.strip_prefix(dragged.trim_end_matches(']')).unwrap();
    assert!(new.contains(&report("2;4;2M")), "{new}");
    assert!(new.contains(&report("2;4;2m")), "{new}");
    assert_eq!(new.matches(&report("")).count(), 2, "{new}");
}

#[test]
fn a_click_the_apps_menu_takes_is_not_the_programs() {
    let output = "$ abc\x1b[?1002;1006h";
    let mut app = start(output, false);
    app.right_click("id:terminal-mouse").unwrap();
    let clicked = after(&mut app);
    assert_eq!(clicked.matches(&report("2;")).count(), 2, "{clicked}");

    let mut app = start_on(output, false, true, Os::Linux);
    app.right_click("id:terminal-mouse").unwrap();
    assert_eq!(after(&mut app), "[]");
    // Nor one where the hand slipped into the next cell.
    let right = Some(MouseButton::Right);
    let (from, to) = ((2.0, 1.0), (3.0, 1.0));
    mouse(&mut app, EventKind::MouseDown, from, false, right, right);
    mouse(&mut app, EventKind::MouseMove, to, false, right, None);
    let slipped = mouse(&mut app, EventKind::MouseUp, to, false, None, right);
    assert_eq!(slipped, "[]");
}

#[test]
fn shift_leaves_the_mouse_to_the_selection() {
    let mut app = start("$ abc\x1b[?1002;1006h", false);
    let before = mouse(&mut app, EventKind::MouseMove, (2.0, 1.0), true, None, None);
    // The wheel goes where a press would: to the rows.
    assert_eq!(wheel(&mut app, 18.0), before);
    // Let go, the program has the mouse again.
    mouse(
        &mut app,
        EventKind::MouseMove,
        (2.0, 1.0),
        false,
        None,
        None,
    );
    assert!(wheel(&mut app, 18.0).contains(&report("65;")));
}

#[test]
fn a_view_scrolled_back_keeps_the_mouse() {
    let lines: String = (0..40).map(|i| format!("line {i}\r\n")).collect();
    let mut app = start(&format!("{lines}$ abc\x1b[?1002;1006h"), false);
    let before = mouse(&mut app, EventKind::MouseMove, (2.0, 1.0), true, None, None);
    wheel(&mut app, -180.0);
    mouse(
        &mut app,
        EventKind::MouseMove,
        (2.0, 1.0),
        false,
        None,
        None,
    );
    // It scrolls on, down to the end, and what is left of the gesture then
    // is not the program's.
    assert_eq!(wheel(&mut app, 36.0), before);
    // At once: a wheel that rested is a new gesture.
    app.wheel("id:box", point(px(0.0), px(400.0))).unwrap();
    app.settle();
    assert_eq!(wheel(&mut app, 18.0), before);
    app.wait(Duration::from_millis(200)).unwrap();
    assert!(wheel(&mut app, 18.0).contains(&report("65;")));
}

/// The wheel over the terminal, as a platform reports it: to the `layer`
/// that takes the pointer, or to what is under it.
fn wheel_on(app: &mut Headless, delta: WheelDelta, shift: bool, layer: bool) -> String {
    let at = point(px(20.0), px(20.0));
    let held = Modifiers {
        shift,
        ..Default::default()
    };
    let e = WheelEvent::new(at, at, delta, held);
    let mouse = app.screen().id("id:terminal-mouse").unwrap();
    for id in (1..4096).filter(|id| (*id == mouse) == layer) {
        app.engine()
            .control()
            .dispatch_event(id, EventKind::Wheel, EventPayload::Wheel(e));
    }
    after(app)
}

fn shows(app: &Headless, line: &str) -> bool {
    app.screen().texts().contains(&line)
}

#[test]
fn shift_and_a_notch_scroll_back() {
    // Windows and macOS count lines; macOS turns them sideways itself.
    for (os, x, y) in [
        (Os::Windows, 0.0, -3.0),
        (Os::Linux, 0.0, -1.0),
        (Os::MacOs, -3.0, 0.0),
    ] {
        let lines: String = (0..40).map(|i| format!("line {i}\r\n")).collect();
        let mut app = start_on(&format!("{lines}$ abc\x1b[?1002;1006h"), false, false, os);
        let before = after(&mut app);
        let (back, on) = (
            WheelDelta::Lines(point(x, y)),
            WheelDelta::Lines(point(-x, -y)),
        );
        assert!(!shows(&app, "line 21"));
        for i in 0..6 {
            // The first before a move told of Shift.
            assert_eq!(wheel_on(&mut app, back, true, i == 0), before);
        }
        assert!(shows(&app, "line 21"), "{os:?}: {:?}", app.screen().texts());
        // The view stays the terminal's until it is back at its end.
        mouse(
            &mut app,
            EventKind::MouseMove,
            (2.0, 1.0),
            false,
            None,
            None,
        );
        assert_eq!(wheel(&mut app, 18.0), before);
        for _ in 0..8 {
            assert_eq!(wheel_on(&mut app, on, true, false), before);
        }
        app.wait(Duration::from_millis(200)).unwrap();
        assert!(wheel(&mut app, 18.0).contains(&report("65;")));
    }
}

/// A window that has not the keyboard hears of Shift from the wheel alone,
/// and the layer keeps a touchpad's gesture it began on.
#[test]
fn a_gesture_that_began_with_shift_is_not_the_programs() {
    let lines: String = (0..40).map(|i| format!("line {i}\r\n")).collect();
    let mut app = start_on(
        &format!("{lines}$ abc\x1b[?1002;1006h"),
        false,
        false,
        Os::MacOs,
    );
    let before = after(&mut app);
    let by = |y: f32| WheelDelta::Points(point(px(0.0), px(y)));
    for i in 0..18 {
        // Shift is let go halfway.
        assert_eq!(wheel_on(&mut app, by(-18.0), i < 9, true), before);
    }
    assert!(shows(&app, "line 21"), "{:?}", app.screen().texts());
    // Down to the end, and what is left there is dropped.
    for _ in 0..18 {
        assert_eq!(wheel_on(&mut app, by(18.0), false, true), before);
    }
    assert_eq!(wheel_on(&mut app, by(18.0), false, true), before);
    // The program has the wheel again, though no move told of Shift.
    app.wait(Duration::from_millis(200)).unwrap();
    assert!(wheel(&mut app, 18.0).contains(&report("65;")));
}

#[test]
fn a_view_scrolled_back_before_the_program_tracks_keeps_the_mouse() {
    let lines: String = (0..40).map(|i| format!("line {i}\r\n")).collect();
    let mut app = start(&format!("{lines}$ abc"), false);
    wheel(&mut app, -180.0);
    app.press("text:Track").unwrap();
    app.wait_for("id:terminal-mouse").unwrap();
    after(&mut app);
    assert_eq!(wheel(&mut app, 36.0), "[]");
}

#[test]
fn fingers_keep_scrolling() {
    let mut app = start_on("$ abc\x1b[?1002;1006h", false, false, Os::Android);
    assert_eq!(wheel(&mut app, 18.0), "[]");
    // A mouse is there: the program has it, until the next finger.
    mouse(
        &mut app,
        EventKind::MouseMove,
        (2.0, 1.0),
        false,
        None,
        None,
    );
    let before = wheel(&mut app, 18.0);
    assert!(before.contains(&report("65;")), "{before}");
    app.drag(
        "id:terminal-mouse",
        point(px(0.0), px(18.0)),
        Default::default(),
    )
    .unwrap();
    assert_eq!(wheel(&mut app, 18.0), before);
}
