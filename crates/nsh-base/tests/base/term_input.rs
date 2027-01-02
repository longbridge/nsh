//! `Terminal`'s input methods: what one composes is drawn at the cursor,
//! which is hidden while it lasts, and the hidden input that takes the
//! keyboard sits on the cursor's cell, where the platform opens the
//! candidates. A program that hides the cursor still composes where it is.
//! The program gets what a composition commits, once, at its end, in each
//! platform's order of events, and nothing of one cancelled.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicUsize, Ordering},
    },
    time::Duration,
};

use nsh_base::{
    Terminal, TerminalApi, TerminalCursor, TerminalEmulator, TerminalEmulatorEvent,
    TerminalEmulatorFactory, TerminalEvent, TerminalLine, TerminalRun, TerminalSize, TerminalStyle,
    VtEmulator, terminal,
};
use nsh_core::{
    EventKind, EventPayload, MountItem, NodeId, PayloadValue, Size, ViewKind,
    element::measure_text, prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

/// A cell's width, as the harness measured it.
static CELL: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, PartialEq, Props)]
struct HarnessProps {
    /// What the program wrote before the terminal was laid out.
    output: String,
    /// `send_composing`.
    live: bool,
}

/// A terminal 400 wide and five rows of 18 high, whose emulator has
/// `output` already, and under it what the terminal sent the program
/// (`Sent [..]`, each `Data` event's text).
#[component]
fn Harness(props: HarnessProps) -> impl IntoElement {
    let output = props.output.clone();
    let cell = measure_text("13px monospace", "0000000000") / 10.0;
    CELL.store(cell.0.to_bits(), Ordering::Relaxed);
    provide_context(TerminalEmulatorFactory::new(move |size, scrollback| {
        let mut vt = VtEmulator::new(size, scrollback);
        vt.feed(output.as_bytes());
        Box::new(vt)
    }));
    let sent = signal(Vec::<String>::new());
    view()
        .child(
            view().w(px(400.0)).h(px(18.0 * 5.0)).child(
                terminal()
                    .font_family("monospace")
                    .accessibility_label("Shell")
                    .send_composing(props.live)
                    .flex_1()
                    .on_data(move |data: &SharedString| {
                        sent.update(|s| s.push(data.to_string()));
                    }),
            ),
        )
        .child(text(move || format!("Sent {:?}", sent.get())))
}

fn start(output: &str) -> Headless {
    start_with(output, false)
}

fn start_with(output: &str, live: bool) -> Headless {
    let output = output.to_owned();
    let config = EngineConfig {
        viewport: Size::new(px(400.0), px(400.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<Harness>(move || {
            HarnessProps {
                output: output.clone(),
                live,
            }
        }))
    };
    let mut app = Headless::start(config).expect("the engine starts");
    app.wait_for("text:$ abc").unwrap();
    app
}

/// An input method's composition changing in the hidden input, as the
/// platform reports it. The driver has no composition step and does not
/// expose the input's node id, so the event goes to every node; only the
/// input listens to it.
fn compose(app: &mut Headless, composing: bool, text: &str) {
    for id in 1..4096 {
        app.engine().control().dispatch_event(
            id,
            EventKind::CompositionChange,
            EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(composing)),
                ("text", PayloadValue::Str(text.to_owned())),
            ]),
        );
    }
    app.wait(Duration::from_millis(50)).unwrap();
}

/// Where the hidden input is, in the root's points.
fn input_at(app: &Headless) -> Point<Points> {
    let input = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| n.kind == ViewKind::Input)
        .expect("the hidden input");
    input.bounds.origin
}

/// The hidden input, reporting a platform's events in the order it gives
/// them: its edits (`onChange`, the whole text with an edit count) and an
/// input method's composition.
struct Sink {
    id: NodeId,
    count: u32,
}

impl Sink {
    fn of(app: &Headless) -> Self {
        let id = app
            .screen()
            .layout_nodes()
            .into_iter()
            .find(|n| n.kind == ViewKind::Input)
            .expect("the hidden input")
            .id;
        Sink { id, count: 0 }
    }

    /// The input's text is now `text`.
    fn change(&mut self, app: &mut Headless, text: &str) {
        self.count += 1;
        app.engine().control().dispatch_event(
            self.id,
            EventKind::ChangeText,
            EventPayload::Text {
                text: text.to_owned(),
                count: self.count,
            },
        );
        app.wait(Duration::from_millis(20)).unwrap();
    }

    /// The composition started or changed to `text`, or ended.
    fn compose(&self, app: &mut Headless, composing: bool, text: &str) {
        app.engine().control().dispatch_event(
            self.id,
            EventKind::CompositionChange,
            EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(composing)),
                ("text", PayloadValue::Str(text.to_owned())),
            ]),
        );
        app.wait(Duration::from_millis(20)).unwrap();
    }
}

/// The terminal sent the program `expected` so far, each a `Data` event's
/// text, and nothing else. A busy runner may show the last of it late.
#[track_caller]
fn assert_sent(app: &mut Headless, expected: &[&str]) {
    // What must not be sent has this long to come.
    app.wait(Duration::from_millis(30)).unwrap();
    app.wait_for(&format!("text:Sent {expected:?}")).unwrap();
}

fn cell() -> f32 {
    f32::from_bits(CELL.load(Ordering::Relaxed))
}

#[test]
fn a_composition_is_drawn_at_the_cursor_and_the_input_sits_on_its_cell() {
    let mut app = start("$ abc");
    // The cursor is after `$ abc`: column 5 of the first row.
    let at = input_at(&app);
    // Layout places views on whole points.
    assert!(
        (at.x.0 - 5.0 * cell()).abs() < 0.5,
        "{at:?}, a cell {}",
        cell()
    );
    assert_eq!(at.y.0, 0.0);
    compose(&mut app, true, "ni hao");
    app.wait_for("text:ni hao").unwrap();
    compose(&mut app, false, "");
    app.wait_for_gone("text:ni hao", Duration::from_secs(2))
        .unwrap();
}

#[test]
fn the_input_follows_the_cursor_and_a_hidden_cursor_still_has_a_place() {
    let mut app = start("$ abc\r\n> \x1b[?25l");
    let at = input_at(&app);
    assert!((at.x.0 - 2.0 * cell()).abs() < 0.5, "{at:?}");
    assert_eq!(at.y.0, 18.0, "the second row");
    compose(&mut app, true, "ka");
    app.wait_for("text:ka").unwrap();
}

#[test]
fn an_ios_composition_sends_only_what_it_commits() {
    // UIKit keeps the marked text in the field's text: each start or
    // change of the composition, then the text holding it; the commit's
    // text, then the end.
    let mut app = start("$ abc");
    let mut sink = Sink::of(&app);
    sink.compose(&mut app, true, "n");
    sink.change(&mut app, "n");
    sink.compose(&mut app, true, "ni");
    sink.change(&mut app, "ni");
    // Drawn at the cursor, not sent.
    app.wait_for("text:ni").unwrap();
    assert_sent(&mut app, &[]);
    sink.change(&mut app, "你");
    sink.compose(&mut app, false, "");
    assert_sent(&mut app, &["你"]);
    app.wait_for_gone("text:ni", Duration::from_secs(2))
        .unwrap();
    // Typing goes on from the committed text.
    sink.change(&mut app, "你a");
    assert_sent(&mut app, &["你", "a"]);
}

#[test]
fn an_ios_commit_of_the_marked_text_unchanged_is_sent_once() {
    let mut app = start("$ abc");
    let mut sink = Sink::of(&app);
    sink.compose(&mut app, true, "ni");
    sink.change(&mut app, "ni");
    // Return commits the letters: the same text again, then the end.
    sink.change(&mut app, "ni");
    assert_sent(&mut app, &[]);
    sink.compose(&mut app, false, "");
    assert_sent(&mut app, &["ni"]);
}

#[test]
fn an_ios_cancelled_composition_sends_nothing() {
    let mut app = start("$ abc");
    let mut sink = Sink::of(&app);
    sink.change(&mut app, "a");
    sink.compose(&mut app, true, "ka");
    sink.change(&mut app, "aka");
    // The marked text removed, then the end.
    sink.change(&mut app, "a");
    sink.compose(&mut app, false, "");
    assert_sent(&mut app, &["a"]);
    app.wait_for_gone("text:ka", Duration::from_secs(2))
        .unwrap();
    sink.change(&mut app, "ab");
    assert_sent(&mut app, &["a", "b"]);
}

#[test]
fn a_desktop_composition_sends_its_commit_once_and_a_cancel_nothing() {
    // Windows, GPUI, AppKit and GTK keep the composition out of the text
    // they report: no change while it composes; the commit's change, then
    // the end.
    let mut app = start("$ abc");
    let mut sink = Sink::of(&app);
    sink.change(&mut app, "a");
    sink.compose(&mut app, true, "n");
    sink.compose(&mut app, true, "ni");
    app.wait_for("text:ni").unwrap();
    sink.change(&mut app, "a你");
    sink.compose(&mut app, false, "");
    assert_sent(&mut app, &["a", "你"]);
    // Escape cancels: the end alone.
    sink.compose(&mut app, true, "hao");
    sink.compose(&mut app, false, "");
    assert_sent(&mut app, &["a", "你"]);
}

#[test]
fn an_android_composition_sends_each_committed_part_once() {
    // Android's composing span is in the text, as on iOS; a Japanese
    // input method commits 日本 while it goes on composing ご.
    let mut app = start("$ abc");
    let mut sink = Sink::of(&app);
    sink.compose(&mut app, true, "にほんご");
    sink.change(&mut app, "にほんご");
    sink.compose(&mut app, true, "ご");
    sink.change(&mut app, "日本ご");
    // What part is committed is not reported: all of it waits for the end.
    assert_sent(&mut app, &[]);
    sink.change(&mut app, "日本語");
    sink.compose(&mut app, false, "");
    assert_sent(&mut app, &["日本語"]);
}

#[test]
fn a_cancel_that_removes_text_matching_what_was_sent_sends_nothing() {
    let mut app = start("$ abc");
    let mut sink = Sink::of(&app);
    sink.change(&mut app, "abc");
    sink.compose(&mut app, true, "c");
    sink.change(&mut app, "abcc");
    // Cancelled: the marked `c` removed, then the end.
    sink.change(&mut app, "abc");
    sink.compose(&mut app, false, "");
    assert_sent(&mut app, &["abc"]);
}

#[test]
fn an_empty_composition_holds_back_what_changes_during_it() {
    let mut app = start("$ abc");
    let mut sink = Sink::of(&app);
    sink.change(&mut app, "a");
    sink.compose(&mut app, true, "");
    sink.change(&mut app, "ax");
    assert_sent(&mut app, &["a"]);
    sink.compose(&mut app, false, "");
    assert_sent(&mut app, &["a", "x"]);
}

/// The terminal's cursor views on the first row at column `col`: a cell
/// wide and a row high.
fn cursors_at(app: &Headless, col: f32) -> usize {
    app.screen()
        .layout_nodes()
        .into_iter()
        .filter(|n| {
            n.kind == ViewKind::View
                && (n.bounds.origin.x.0 - col * cell()).abs() < 0.5
                && n.bounds.origin.y.0 == 0.0
                && (n.bounds.size.width.0 - cell()).abs() < 0.5
                && n.bounds.size.height.0 == 18.0
        })
        .count()
}

#[test]
fn the_cursor_is_hidden_while_a_composition_lasts() {
    let mut app = start("$ abc");
    let sink = Sink::of(&app);
    app.wait(Duration::from_millis(30)).unwrap();
    // After `$ abc`: column 5.
    assert_eq!(cursors_at(&app, 5.0), 1);
    // A composition without text yet hides it as well.
    sink.compose(&mut app, true, "");
    app.wait(Duration::from_millis(30)).unwrap();
    assert_eq!(cursors_at(&app, 5.0), 0);
    sink.compose(&mut app, true, "ni hao");
    app.wait_for("text:ni hao").unwrap();
    assert_eq!(cursors_at(&app, 5.0), 0);
    assert_eq!(cursors_at(&app, 5.0 + 6.0), 0, "not after the composition");
    sink.compose(&mut app, false, "");
    app.wait_for_gone("text:ni hao", Duration::from_secs(2))
        .unwrap();
    assert_eq!(cursors_at(&app, 5.0), 1);
}

#[test]
fn typing_sends_each_character_and_a_composition_without_a_commit_nothing() {
    let mut app = start("$ abc");
    app.type_text("label:Shell", "ls").unwrap();
    assert_sent(&mut app, &["l", "s"]);
    // The driver's composition, ended with nothing committed.
    app.compose("label:Shell", "ni").unwrap();
    app.wait_for("text:ni").unwrap();
    app.compose("label:Shell", "").unwrap();
    assert_sent(&mut app, &["l", "s"]);
    app.type_text("label:Shell", " -a").unwrap();
    assert_sent(&mut app, &["l", "s", " ", "-", "a"]);
}

/// A software keyboard's return submits the hidden input (Android's editor
/// action, iOS's return key) instead of pressing Enter: the program gets
/// its Enter, as from the key.
#[test]
fn a_software_keyboards_return_is_the_programs_enter() {
    let mut app = start("$ abc");
    app.type_text("label:Shell", "ls").unwrap();
    let mut sink = Sink::of(&app);
    sink.count += 2;
    app.engine().control().dispatch_event(
        sink.id,
        EventKind::SubmitEditing,
        EventPayload::Text {
            text: "ls".to_owned(),
            count: sink.count,
        },
    );
    assert_sent(&mut app, &["l", "s", "\r"]);
    // Enter on a hardware keyboard is the key binding's, once.
    app.press_key("enter").unwrap();
    assert_sent(&mut app, &["l", "s", "\r", "\r"]);
}

/// A software keyboard's Delete edits the hidden input's text (no key the
/// terminal binds): the program gets a backspace for each character taken
/// off. On an empty input it changes nothing and is reported as a key.
#[test]
fn a_software_keyboards_delete_is_the_programs_backspace() {
    let mut app = start("$ abc");
    let mut sink = Sink::of(&app);
    sink.change(&mut app, "ab");
    sink.change(&mut app, "a");
    sink.change(&mut app, "");
    app.engine().control().dispatch_event(
        sink.id,
        EventKind::KeyPress,
        EventPayload::Map(vec![("key", PayloadValue::Str("Backspace".to_owned()))]),
    );
    assert_sent(&mut app, &["ab", "\u{7f}", "\u{7f}", "\u{7f}"]);
}

/// A hardware Backspace is the key binding's, sent once, also on an
/// empty input.
#[test]
fn a_hardware_backspace_is_sent_once() {
    let mut app = start("$ abc");
    app.type_text("label:Shell", "l").unwrap();
    app.press_key("backspace").unwrap();
    app.press_key("backspace").unwrap();
    assert_sent(&mut app, &["l", "\u{7f}", "\u{7f}"]);
}

#[test]
fn control_brackets_and_backslash_send_one_byte_each() {
    let mut app = start("$ abc");
    app.type_text("label:Shell", "l").unwrap();
    app.press_key("ctrl+[").unwrap();
    app.press_key("ctrl+\\").unwrap();
    app.press_key("ctrl+]").unwrap();
    assert_sent(&mut app, &["l", "\x1b", "\x1c", "\x1d"]);
}

/// Returns typed before the input's emptying after the first one landed:
/// each emptying is its own, not a Delete for the program.
#[test]
fn lines_typed_faster_than_the_input_empties_send_no_backspace() {
    let mut app = start("$ abc");
    let mut sink = Sink::of(&app);
    app.type_text("label:Shell", "").unwrap();
    // Typed in the platform's field ahead of the terminal's commands.
    sink.change(&mut app, "a");
    app.engine().control().dispatch_event(
        sink.id,
        EventKind::SubmitEditing,
        EventPayload::Text {
            text: "a".to_owned(),
            count: sink.count,
        },
    );
    sink.change(&mut app, "ab");
    app.engine().control().dispatch_event(
        sink.id,
        EventKind::SubmitEditing,
        EventPayload::Text {
            text: "ab".to_owned(),
            count: sink.count,
        },
    );
    sink.change(&mut app, "abc");
    // The emptyings land, in order.
    sink.change(&mut app, "bc");
    sink.change(&mut app, "");
    assert_sent(&mut app, &["a", "\r", "b", "\r", "c"]);
    // Deletes and typing afterwards are the program's again.
    sink.change(&mut app, "d");
    sink.change(&mut app, "");
    assert_sent(&mut app, &["a", "\r", "b", "\r", "c", "d", "\u{7f}"]);
}

/// A composing field leaves its text as it is on `insertText`: that
/// emptying never lands, and must not be matched against a later one.
#[test]
fn an_emptying_refused_while_composing_repeats_no_letter() {
    let mut app = start("$ abc");
    let mut sink = Sink::of(&app);
    let submit = |app: &mut Headless, sink: &Sink| {
        app.engine().control().dispatch_event(
            sink.id,
            EventKind::SubmitEditing,
            EventPayload::Text {
                text: String::new(),
                count: sink.count,
            },
        );
        app.wait(Duration::from_millis(20)).unwrap();
    };
    sink.change(&mut app, "ls");
    submit(&mut app, &sink);
    // A composition starts before the emptying lands: the field refuses it.
    sink.compose(&mut app, true, "n");
    sink.compose(&mut app, false, "");
    sink.change(&mut app, "ls你");
    submit(&mut app, &sink);
    // Typed before the second emptying lands, which then takes all but it.
    sink.change(&mut app, "ls你x");
    sink.change(&mut app, "x");
    sink.change(&mut app, "xy");
    assert_sent(&mut app, &["ls", "\r", "你", "\r", "x", "y"]);
}

/// Bound terminal keys and submit events must neither send VT bytes nor clear
/// the hidden input while an input method is composing, must not rebuild the
/// keymap on composition transitions, and must resume once composition ends.
#[test]
fn bound_keys_do_not_fire_during_composition_and_resume_after() {
    let mut app = start("$ abc");
    let mut sink = Sink::of(&app);
    app.type_text("label:Shell", "").unwrap();
    sink.change(&mut app, "a");
    assert_sent(&mut app, &["a"]);
    let keymaps = Arc::new(AtomicUsize::new(0));
    let seen = keymaps.clone();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if matches!(item, MountItem::Keymap(_)) {
                seen.fetch_add(1, Ordering::Relaxed);
            }
        }
    });
    sink.compose(&mut app, true, "ni");
    app.wait_for("text:ni").unwrap();
    for key in [
        "enter",
        "left",
        "up",
        "escape",
        "tab",
        "backspace",
        "ctrl+c",
    ] {
        app.press_key(key).unwrap();
    }
    // A software keyboard submit arriving mid-composition is also ignored.
    app.engine().control().dispatch_event(
        sink.id,
        EventKind::SubmitEditing,
        EventPayload::Text {
            text: "a".to_owned(),
            count: sink.count,
        },
    );
    app.wait(Duration::from_millis(20)).unwrap();
    assert_sent(&mut app, &["a"]);
    sink.change(&mut app, "a你");
    sink.compose(&mut app, false, "");
    assert_sent(&mut app, &["a", "你"]);
    assert_eq!(
        keymaps.load(Ordering::Relaxed),
        0,
        "composition start and end must not rebuild the terminal keymap"
    );
    // Deleting back to empty still reaches the program, confirming Enter and
    // SubmitEditing mid-composition did not queue a `clear_input()` emptying
    // for `"a"`.
    sink.change(&mut app, "a");
    sink.change(&mut app, "");
    assert_sent(&mut app, &["a", "你", "\u{7f}", "\u{7f}"]);
    // Bound keys resume once composition ends.
    app.press_key("left").unwrap();
    app.press_key("enter").unwrap();
    assert_sent(&mut app, &["a", "你", "\u{7f}", "\u{7f}", "\x1b[D", "\r"]);
}

/// With `send_composing` the program has each letter of the word a phone's
/// keyboard still composes: a key goes after them, as it does without one.
#[test]
fn keys_reach_the_program_while_it_gets_the_composition_live() {
    let mut app = start_with("$ abc", true);
    let mut sink = Sink::of(&app);
    app.type_text("label:Shell", "").unwrap();
    for word in ["c", "cd"] {
        sink.compose(&mut app, true, word);
        sink.change(&mut app, word);
    }
    assert_sent(&mut app, &["c", "d"]);
    for key in ["tab", "up", "ctrl+c"] {
        app.press_key(key).unwrap();
    }
    assert_sent(&mut app, &["c", "d", "\t", "\x1b[A", "\u{3}"]);
}

/// Losing focus mid-composition before its end is reported (a browser whose
/// tab goes to the back) sends what was composed, once, clears the preview
/// and leaves the keys working on refocus.
#[test]
fn blur_during_composition_sends_it_and_restores_key_bindings_on_refocus() {
    #[component]
    fn BlurHarness() -> impl IntoElement {
        let field = component_ref::<Terminal>();
        let api = move || field.api::<TerminalApi>().unwrap();
        let area = element_ref();
        let other = element_ref();
        let focused = signal(false);
        area.on_focus_in(move || focused.set(true));
        area.on_focus_out(move || focused.set(false));
        let sent = signal(Vec::<String>::new());
        provide_context(TerminalEmulatorFactory::new(|size, scrollback| {
            let mut vt = VtEmulator::new(size, scrollback);
            vt.feed(b"$ abc");
            Box::new(vt)
        }));
        view()
            .child(
                view()
                    .element_ref(&area)
                    .w(px(400.0))
                    .h(px(18.0 * 5.0))
                    .child(
                        terminal()
                            .component_ref(&field)
                            .font_family("monospace")
                            .accessibility_label("Shell")
                            .flex_1()
                            .on_data(move |data: &SharedString| {
                                sent.update(|s| s.push(data.to_string()));
                            }),
                    ),
            )
            .child(
                view()
                    .test_id("other")
                    .size(px(20.0))
                    .element_ref(&other)
                    .focusable(true)
                    .on_press(move || other.focus()),
            )
            .child(
                view()
                    .test_id("refocus")
                    .size(px(20.0))
                    .on_press(move || api().focus()),
            )
            .child(text(move || {
                if focused.get() {
                    "focused"
                } else {
                    "unfocused"
                }
            }))
            .child(text(move || format!("Sent {:?}", sent.get())))
    }

    let config = EngineConfig {
        viewport: Size::new(px(400.0), px(400.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<BlurHarness>())
    };
    let mut app = Headless::start(config).expect("the engine starts");
    app.wait_for("text:$ abc").unwrap();
    let mut sink = Sink::of(&app);
    app.type_text("label:Shell", "").unwrap();
    app.wait_for("text:focused").unwrap();
    sink.change(&mut app, "a");
    assert_sent(&mut app, &["a"]);
    sink.compose(&mut app, true, "ni hao");
    sink.change(&mut app, "ani hao");
    app.wait_for("text:ni hao").unwrap();
    // Move focus away without a closing CompositionChange(false).
    app.press("id:other").unwrap();
    app.wait_for("text:unfocused").unwrap();
    app.wait_for_gone("text:ni hao", Duration::from_secs(2))
        .unwrap();
    assert_sent(&mut app, &["a", "ni hao"]);
    // Refocusing restores bound keys, and a stale closing event emits nothing.
    app.press("id:refocus").unwrap();
    app.wait_for("text:focused").unwrap();
    sink.compose(&mut app, false, "");
    app.press_key("left").unwrap();
    app.press_key("enter").unwrap();
    assert_sent(&mut app, &["a", "ni hao", "\x1b[D", "\r"]);
}

/// An empty `compositionstart` still scrolls back to the bottom when scrolled
/// up so the input method opens its candidate window in view.
#[test]
fn empty_composition_start_scrolls_to_bottom_when_scrolled_up() {
    #[component]
    fn ScrollHarness() -> impl IntoElement {
        let field = component_ref::<Terminal>();
        let api = move || field.api::<TerminalApi>().unwrap();
        let sized = signal(false);
        view()
            .child(
                view().test_id("box").w(px(400.0)).h(px(90.0)).child(
                    terminal()
                        .component_ref(&field)
                        .font_family("monospace")
                        .accessibility_label("Shell")
                        .on_resize(move |_: &TerminalEvent| sized.set(true))
                        .flex_1(),
                ),
            )
            .child(view().test_id("seed").size(px(20.0)).on_press(move || {
                api().write((0..30).map(|i| format!("line{i}\r\n")).collect());
            }))
            .child(text(move || {
                if sized.get() {
                    "Ready sized"
                } else {
                    "Ready pending"
                }
            }))
    }

    let mut config = EngineConfig::new(nsh_testing::windowed_root::<ScrollHarness>());
    config.viewport = Size::new(px(400.0), px(400.0));
    let mut app = Headless::start(config).expect("the engine starts");
    app.wait_for("text:Ready sized").unwrap();
    app.press("id:seed").unwrap();
    let visible = |row: &'static str| {
        move |screen: &nsh_testing::Screen| {
            screen
                .layout(row)
                .unwrap()
                .is_some_and(|layout| (0.0..90.0).contains(&layout.bounds.origin.y.0))
        }
    };
    app.wait_until("at bottom", Duration::from_secs(5), visible("text:line29"))
        .unwrap();
    app.wheel("id:box", point(px(0.0), px(-180.0))).unwrap();
    app.wait_until(
        "scrolled up",
        Duration::from_secs(5),
        visible("text:line20"),
    )
    .unwrap();
    assert!(!visible("text:line29")(app.screen()));
    let sink = Sink::of(&app);
    sink.compose(&mut app, true, "");
    app.wait_until(
        "empty compositionstart jumps to bottom",
        Duration::from_secs(5),
        visible("text:line29"),
    )
    .unwrap();
    sink.compose(&mut app, false, "");
}

/// A pending-wrap cursor (`col == cols`) clamps the 1pt hidden input inside
/// `rows_frame` rather than placing it past the right edge.
#[test]
fn pending_wrap_cursor_clamps_sink_inside_rows_frame() {
    struct PendingWrapScreen {
        size: TerminalSize,
        cursor: TerminalCursor,
    }

    impl TerminalEmulator for PendingWrapScreen {
        fn feed(&mut self, _: &[u8]) {}
        fn resize(&mut self, _: TerminalSize) {}
        fn screen_size(&self) -> Option<TerminalSize> {
            Some(self.size)
        }
        fn line_count(&self) -> usize {
            self.size.rows as usize
        }
        fn line(&self, index: usize) -> TerminalLine {
            if index == 0 {
                TerminalLine::new(vec![TerminalRun::new(
                    "0123456789",
                    TerminalStyle::default(),
                )])
            } else {
                TerminalLine::default()
            }
        }
        fn cursor(&self) -> Option<TerminalCursor> {
            Some(self.cursor)
        }
        fn take_events(&mut self) -> Vec<TerminalEmulatorEvent> {
            Vec::new()
        }
    }

    #[component]
    fn ClampHarness() -> impl IntoElement {
        let cell = measure_text("13px monospace", "0000000000") / 10.0;
        let width = px((cell.0 * 10.0).floor());
        let mut cursor = TerminalCursor::default();
        cursor.col = 10;
        cursor.row = 5;
        provide_context(TerminalEmulatorFactory::new(move |_, _| {
            Box::new(PendingWrapScreen {
                size: TerminalSize::new(10, 5),
                cursor,
            })
        }));
        view()
            .w(width)
            .h(px(18.0 * 5.0))
            .child(terminal().font_family("monospace").flex_1())
    }

    let config = EngineConfig {
        viewport: Size::new(px(400.0), px(400.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<ClampHarness>())
    };
    let mut app = Headless::start(config).expect("the engine starts");
    app.wait_for("text:0123456789").unwrap();
    app.wait(Duration::from_millis(20)).unwrap();
    let nodes = app.screen().layout_nodes();
    let rows = nodes
        .iter()
        .find(|n| n.kind == ViewKind::Scroll)
        .expect("rows scroll container")
        .bounds;
    let input = nodes
        .iter()
        .find(|n| n.kind == ViewKind::Input)
        .expect("the hidden input")
        .bounds;
    let max_x = rows.origin.x + rows.size.width - px(1.0);
    let max_y = rows.origin.y + rows.size.height - px(18.0);
    assert!(
        (input.origin.x.0 - max_x.0).abs() < 0.5,
        "pending-wrap input {input:?} must clamp to right edge {max_x:?} of rows_frame {rows:?}"
    );
    assert!(
        (input.origin.y.0 - max_y.0).abs() < 0.5,
        "out-of-range row input {input:?} must clamp to bottom row {max_y:?} of rows_frame {rows:?}"
    );
    assert!(
        input.origin.x >= rows.origin.x
            && input.origin.x + input.size.width <= rows.origin.x + rows.size.width,
        "input {input:?} must stay horizontally inside rows_frame {rows:?}"
    );
    assert!(
        input.origin.y >= rows.origin.y
            && input.origin.y + input.size.height <= rows.origin.y + rows.size.height,
        "input {input:?} must stay vertically inside rows_frame {rows:?}"
    );
}
