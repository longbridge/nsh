//! What an input method composes is the document's text as anyone reads it,
//! and goes into the document once, when it ends or the app changes it.
//! Observers of its start and end see settled state and can remove the view.

use nsh_base::rich_editor::state::{
    AllSelection, Plugin, PluginKey, PluginSpec, TextSelection, Transaction,
};

use super::{
    typing::{bold, plain, text_doc},
    *,
};

#[derive(Clone, PartialEq, Props)]
struct CompositionProps {
    session: Option<EditorSession>,
    close_on_end: bool,
}

#[component]
fn CompositionProbe(props: CompositionProps) -> impl IntoElement {
    let editor = props.session.clone().expect("a session");
    let shown = signal(true);
    let transitions = signal(Vec::<bool>::new());
    let settled = signal(true);
    let observed = signal(String::new());
    let close_on_end = props.close_on_end;
    view()
        .child(
            view()
                .test_id("close")
                .on_press(move || shown.set(false))
                .child(text("Close")),
        )
        .child(when(
            move || shown.get(),
            move || {
                let read = editor.clone();
                view()
                    .test_id("composition-editor")
                    .w(px(400.0))
                    .h(px(120.0))
                    .child(
                        rich_editor()
                            .editor(editor.clone())
                            .size_full()
                            .on_composition_change(move |composing: &bool| {
                                settled.set(read.composing() == *composing);
                                observed.set(doc_text(read.state().doc()));
                                transitions.update(|seen| seen.push(*composing));
                                if !composing && close_on_end {
                                    shown.set(false);
                                }
                            }),
                    )
            },
        ))
        // Rendered witnesses make event completion observable to the
        // headless driver even when the document/layout never changes.
        .child(text(move || format!("Transitions {:?}", transitions.get())))
        .child(text(move || format!("Settled {}", settled.get())))
        .child(text(move || format!("Observed {}", observed.get())))
        .child(text(move || if shown.get() { "Open" } else { "Closed" }))
}

fn start_composition(close_on_end: bool) -> (Headless, EditorSession) {
    start_composition_in(&["Seed"], Os::Linux, close_on_end)
}

fn start_composition_in(texts: &[&str], os: Os, close_on_end: bool) -> (Headless, EditorSession) {
    let editor = session(paragraphs(texts));
    let shown = editor.clone();
    let mut config = EngineConfig::new(nsh_testing::windowed_root_with::<CompositionProbe>(
        move || CompositionProps {
            session: Some(shown.clone()),
            close_on_end,
        },
    ));
    config.environment.os = os;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("text:Transitions []").unwrap();
    app.type_text("id:composition-editor", "").unwrap();
    (app, editor)
}

#[test]
fn start_repeated_updates_and_cancel_report_only_transitions() {
    let (mut app, editor) = start_composition(false);
    let state = editor.state();
    compose(&mut app, true, "");
    see(&mut app, "Transitions [true]");
    see(&mut app, "Settled true");
    assert!(editor.composing());
    assert_eq!(editor.state().revision(), state.revision());
    for text in ["に", "にほ", "にほ"] {
        compose(&mut app, true, text);
    }
    see(&mut app, "Transitions [true]");
    let composed = editor.state();
    assert!(doc_text(composed.doc()).contains("にほ"));
    // One edit, whichever texts came before it.
    assert_eq!(composed.revision(), state.revision() + 1);
    compose(&mut app, false, "");
    see(&mut app, "Transitions [true, false]");
    see(&mut app, "Observed Seed");
    see(&mut app, "Settled true");
    assert!(!editor.composing());
    assert_eq!(doc_text(editor.state().doc()), "Seed");
    compose(&mut app, false, "");
    see(&mut app, "Transitions [true, false]");
}

#[test]
fn an_end_observer_sees_the_committed_text_and_composition_state() {
    let (mut app, editor) = start_composition(false);
    let state = editor.state();
    compose(&mut app, true, "にほん");
    // The platform reports the commit, then the end: the end observer runs
    // with the commit in the document.
    sink_text(&mut app, "日本");
    compose(&mut app, false, "");
    see(&mut app, "Transitions [true, false]");
    see(&mut app, "Settled true");
    let committed = doc_text(editor.state().doc());
    assert!(committed.contains("日本"), "{committed}");
    see(&mut app, &format!("Observed {committed}"));
    assert!(editor.state().revision() > state.revision());
    assert!(!editor.composing());
    keys(&mut app, &["mod+z"]);
    assert_eq!(
        doc_text(editor.state().doc()),
        "Seed",
        "one undo removes the composition commit"
    );
}

#[test]
fn a_cancel_observer_can_remove_the_editor_after_its_state_settles() {
    let (mut app, editor) = start_composition(true);
    let state = editor.state();
    compose(&mut app, true, "");
    see(&mut app, "Transitions [true]");
    compose(&mut app, false, "");
    see(&mut app, "Closed");
    see(&mut app, "Transitions [true, false]");
    see(&mut app, "Settled true");
    app.wait_for_gone("id:composition-editor", Duration::from_secs(5))
        .unwrap();
    assert!(!editor.composing());
    assert_eq!(editor.state().revision(), state.revision());
    assert!(editor.state().doc().ptr_eq(state.doc()));
}

#[test]
fn the_generated_js_event_payload_names_the_composing_state() {
    let mut registry = nsh_core::element::Registry::new();
    registry.register::<nsh_base::rich_editor::view::RichEditor>();
    let declarations = nsh_core::element::declarations(&registry, &[]);
    assert!(
        declarations.contains("onCompositionChange?: (event: { composing: boolean }) => void;"),
        "{declarations}"
    );
}

/// Android keyboards compose the word before the caret again when it
/// lands there (FlorisBoard's `setComposingRegion` over "notes" in
/// "Release notes", which the sink holds as the caret's context): the
/// document holds that word already, so only what the composition adds goes
/// in, not the word a second time after the caret.
#[test]
fn a_composition_over_the_word_before_the_caret_draws_it_once() {
    let mut app = start_on(paragraphs(&["Release notes"]), Os::Android, false);
    app.type_text("id:editor", "").unwrap();
    keys(&mut app, &["end"]);
    see(&mut app, "Sel 14-14");
    compose(&mut app, true, "notes");
    see(&mut app, "Release notes");
    assert!(!app.shows("Release notesnotes"), "the word reads twice");
    // Typing on it: the composition is reported before the text holding it.
    compose(&mut app, true, "notesx");
    sink_text(&mut app, "Release notesx");
    see(&mut app, "Release notesx");
    assert!(!app.shows("Release notesnotesx"), "the word reads twice");
    compose(&mut app, false, "");
    see(&mut app, &doc("Release notesx"));
    see(&mut app, "Sel 15-15");
}

/// A correction an input method makes as a composition, further back than the
/// caret: the word and what stands between it and the caret keep their marks,
/// and a mention there stays one, while it composes, also when the word is gone
/// in between, once it is committed and when it is cancelled.
#[test]
fn a_composed_correction_leaves_what_stands_after_the_word() {
    let weight = |app: &Headless, text: &str| {
        let span = app
            .screen()
            .span_style(&format!("id:editor >> text:{text}"));
        span.unwrap().font_weight
    };
    let mention = json!({"type": "mention", "attrs": {"id": "a", "label": "Ann"}});
    for (content, caret, old, new, after, line) in [
        (
            json!([plain("x helllo "), bold("now"), plain(" "), mention]),
            15,
            "helllo",
            "hello",
            " now \u{fffc}",
            r#""x @ ", bold("now"), " ", mention"#,
        ),
        (
            json!([plain("x "), bold("teh"), plain(" now")]),
            10,
            "teh",
            "the",
            " now",
            r#""x ", bold("@"), " now""#,
        ),
        // A letter more, right before the mention.
        (
            json!([plain("x yo"), mention]),
            6,
            "yo",
            "you",
            "\u{fffc}",
            r#""x @", mention"#,
        ),
    ] {
        let tree = |word: &str| format!("doc(paragraph({}))", line.replace('@', word));
        for (os, end) in [
            (Os::Ios, new),
            (Os::Ios, old),
            (Os::Android, new),
            (Os::Android, old),
        ] {
            let (mut app, editor) = composing_in(os, text_doc(content.clone()), caret);
            let changes = changes_of(&editor);
            compose(&mut app, true, new);
            sink_text(&mut app, &format!("x {new}{after}"));
            if after.contains("now") {
                assert_ne!(weight(&app, new), weight(&app, "now"), "{os:?}");
            }
            assert_eq!(editor.state().doc().to_string(), tree(new), "{os:?}");
            sink_text(&mut app, &format!("x {after}"));
            sink_text(&mut app, &format!("x {end}{after}"));
            assert_eq!(editor.state().doc().to_string(), tree(end), "{os:?}");
            assert!(changes.lock().unwrap().is_empty(), "{os:?}");
            compose(&mut app, false, "");
            see(&mut app, &format!("Tree {}", tree(end)));
            assert!(!editor.composing(), "{os:?}");
        }
    }
}

/// A composition that takes a bold word out: what is typed next is bold where
/// the word was, not where the caret stands further on.
#[test]
fn a_composition_that_removes_a_word_leaves_its_marks_there() {
    for (content, caret, left, typed) in [
        (
            json!([plain("x "), bold("teh")]),
            6,
            "x ",
            r#"doc(paragraph("x ", bold("s")))"#,
        ),
        (
            json!([plain("x "), bold("teh"), plain(" now")]),
            10,
            "x  now",
            r#"doc(paragraph("x  nows"))"#,
        ),
    ] {
        for os in [Os::Ios, Os::Android] {
            let (mut app, _editor) = composing_in(os, text_doc(content.clone()), caret);
            compose(&mut app, true, "teh");
            sink_text(&mut app, left);
            compose(&mut app, false, "");
            sink_text(&mut app, &format!("{left}s"));
            see(&mut app, &format!("Tree {typed}"));
        }
    }
}

/// Whether the editor's sink was told to end its input method's
/// composition.
fn commit_sent(app: &Headless) -> bool {
    app.screen()
        .commands()
        .iter()
        .any(|(_, c)| *c == nsh_core::Command::CommitComposition)
}

/// A composer's Send reads the document and clears it (or sets the next
/// draft) while an input method still composes in the editor (#5431): the
/// composition ends there, and what it composed is not typed into the new
/// content when the input method's own end comes after: neither where the
/// platform already holds the composed text in the sink (macOS, iOS,
/// Android), nor where it reports it as an edit only as it commits (an
/// input method on Linux that commits on reset).
#[test]
fn an_app_change_ends_the_composition_without_carrying_it_into_the_new_content() {
    // Cleared, then set to the next draft.
    for expected in ["", "Draft"] {
        for held_in_sink in [true, false] {
            let os = if held_in_sink { Os::Web } else { Os::Linux };
            let (mut app, editor) = start_composition_in(&["Seed"], os, false);
            app.clear_commands();
            compose(&mut app, true, "にほん");
            if held_in_sink {
                sink_text(&mut app, "にほん");
            }
            see(&mut app, "Transitions [true]");
            assert!(editor.composing());
            // A read has what the user sees (#8498).
            let read = doc_text(editor.state().doc());
            assert!(read.contains("にほん"), "{read}");
            let mut tr = editor.state().tr();
            let end = tr.doc().content().size() - 1;
            if expected.is_empty() {
                tr.delete(1, end).unwrap();
            } else {
                tr.insert_text(expected, Some(1), Some(end));
            }
            editor.dispatch(tr).unwrap();
            see(&mut app, "Transitions [true, false]");
            assert!(commit_sent(&app), "the sink's composition is committed");
            assert!(!editor.composing());
            // The input method's own end of it, after the app's change.
            sink_text(&mut app, "にほん");
            compose(&mut app, false, "");
            assert_eq!(doc_text(editor.state().doc()), expected);
            see(&mut app, "Transitions [true, false]");
            // The next message starts clean. On Linux the platform still
            // holds the commit, which made the value set before it stale.
            let held = if held_in_sink { "" } else { "にほん" };
            compose(&mut app, true, "か");
            sink_text(&mut app, &format!("{held}か"));
            compose(&mut app, false, "");
            see(&mut app, "Transitions [true, false, true, false]");
            let text = doc_text(editor.state().doc());
            assert_eq!(text.matches('か').count(), 1, "{text}");
            assert_eq!(text.replace('か', ""), expected);
        }
    }
}

/// A change the app makes away from the composition (another block)
/// leaves it going: it commits as the user ends it.
#[test]
fn an_app_change_elsewhere_leaves_the_composition_alone() {
    let (mut app, editor) = start_composition_in(&["Seed", "Other"], Os::Linux, false);
    app.clear_commands();
    compose(&mut app, true, "にほん");
    sink_text(&mut app, "日本");
    see(&mut app, "Transitions [true]");
    // The block the caret is not in: "Seed" spans 1..5, "Other" 7..12.
    let head = editor.state().selection().head();
    let at = if head <= 6 { 12 } else { 5 };
    let mut tr = editor.state().tr();
    tr.insert_text("!", Some(at), Some(at));
    editor.dispatch(tr).unwrap();
    app.wait(Duration::from_millis(50)).unwrap();
    assert!(editor.composing());
    assert!(!commit_sent(&app));
    compose(&mut app, false, "");
    see(&mut app, "Transitions [true, false]");
    let text = doc_text(editor.state().doc());
    assert!(text.contains("日本") && text.contains('!'), "{text}");
}

/// The view's own edits (the input method's commit) are not the app's:
/// they do not end a composition.
#[test]
fn the_views_own_commit_does_not_ask_the_sink_to_commit() {
    let (mut app, editor) = start_composition(false);
    app.clear_commands();
    compose(&mut app, true, "にほん");
    sink_text(&mut app, "日本");
    compose(&mut app, false, "");
    see(&mut app, "Transitions [true, false]");
    assert!(doc_text(editor.state().doc()).contains("日本"));
    assert!(!commit_sent(&app));
    compose(&mut app, true, "か");
    sink_text(&mut app, "日本か");
    see(&mut app, "Transitions [true, false, true]");
    assert!(editor.composing());
    assert!(!commit_sent(&app));
}

#[component]
fn CompositionShortcutProbe(props: CompositionProps) -> impl IntoElement {
    let editor = props.session.expect("session");
    let outer_enters = signal(0u32);
    let composing = signal(false);
    on_key_with(
        "enter",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| outer_enters.update(|n| *n += 1),
    );
    view()
        .w(px(500.0))
        .h(px(200.0))
        .child(
            view()
                .test_id("composition-editor")
                .w(px(400.0))
                .h(px(120.0))
                .child(
                    rich_editor()
                        .editor(editor)
                        .size_full()
                        .on_composition_change(move |active: &bool| composing.set(*active)),
                ),
        )
        .child(text(move || format!("OuterEnter {}", outer_enters.get())))
        .child(text(move || format!("Composing {}", composing.get())))
}

#[test]
fn shortcuts_are_released_while_composing_and_rebound_after() {
    let editor = session(paragraphs(&["Seed"]));
    let shown = editor.clone();
    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root_with::<
        CompositionShortcutProbe,
    >(move || CompositionProps {
        session: Some(shown.clone()),
        close_on_end: false,
    })))
    .unwrap();
    app.wait_for("text:OuterEnter 0").unwrap();
    app.type_text("id:composition-editor", "").unwrap();

    // Focused, not composing: RichEditor holds Enter and splits the paragraph.
    keys(&mut app, &["enter"]);
    app.wait_until("Enter splits while focused", Duration::from_secs(5), |_| {
        editor.state().doc().child_count() == 2
    })
    .unwrap();
    see(&mut app, "OuterEnter 0");

    // While composing, RichEditor must release its shortcuts so the key is not
    // swallowed by its keymap (allowing the IME / lower-priority handlers to receive it).
    compose(&mut app, true, "nihao");
    see(&mut app, "Composing true");
    keys(&mut app, &["enter"]);
    see(&mut app, "OuterEnter 1");
    assert_eq!(editor.state().doc().child_count(), 2);

    // Ending composition rebinds RichEditor shortcuts again.
    compose(&mut app, false, "");
    see(&mut app, "Composing false");
    keys(&mut app, &["enter"]);
    app.wait_until(
        "Enter splits again after composition",
        Duration::from_secs(5),
        |_| editor.state().doc().child_count() == 3,
    )
    .unwrap();
    see(&mut app, "OuterEnter 1");
}

/// A press elsewhere ends the composition where it was typed, as in a
/// native text field, then puts the caret at the press.
#[test]
fn a_press_elsewhere_commits_the_composition_where_it_was_typed() {
    let mut app = start(paragraphs(&["hello world", "other"]));
    app.type_text("id:editor", "").unwrap();
    app.press_at("text:other", Point::new(px(500.0), px(5.0)))
        .unwrap();
    see(&mut app, "Sel 19-19");
    app.compose("id:editor", "ni").unwrap();
    see(&mut app, "otherni");
    let at = char_point(&app, "hello world", 0);
    app.press_at("text:hello world", Point::new(px(0.0), at.y))
        .unwrap();
    see(&mut app, &doc("hello world|otherni"));
    see(&mut app, "Sel 1-1");
    assert!(commit_sent(&app));
    // What is composed next goes in at the press, and the commit before it
    // is one step to undo.
    app.compose("id:editor", "h").unwrap();
    see(&mut app, "hhello world");
    app.compose("id:editor", "").unwrap();
    keys(&mut app, &["mod+z"]);
    see(&mut app, &doc("hello world|other"));
}

/// A press in the line composed in lands in the text the commit leaves.
#[test]
fn a_press_after_the_composition_in_its_line_counts_the_committed_text() {
    let mut app = start(paragraphs(&["hello world"]));
    app.type_text("id:editor", "").unwrap();
    app.press_at("text:hello world", Point::new(px(0.0), px(5.0)))
        .unwrap();
    see(&mut app, "Sel 1-1");
    app.compose("id:editor", "ni").unwrap();
    see(&mut app, "nihello world");
    app.press_at("text:nihello world", Point::new(px(500.0), px(5.0)))
        .unwrap();
    see(&mut app, &doc("nihello world"));
    see(&mut app, "Sel 14-14");
}

/// A finger's tap and long press end it too, and the long press selects
/// the word under it once it has.
#[test]
fn a_tap_and_a_long_press_commit_the_composition_where_it_was_typed() {
    let line = "alpha beta";
    let mut app = start_with(paragraphs(&[line]), Os::Android, false, Idiom::Phone);
    app.press_at(&format!("text:{line}"), Point::new(px(300.0), px(5.0)))
        .unwrap();
    see(&mut app, "Sel 11-11");
    app.compose("id:editor", "x").unwrap();
    see(&mut app, "alpha betax");
    app.wait(Duration::from_secs(1)).unwrap();
    app.press_at("text:alpha betax", Point::new(px(0.0), px(5.0)))
        .unwrap();
    see(&mut app, &doc("alpha betax"));
    see(&mut app, "Sel 1-1");
    app.compose("id:editor", "y").unwrap();
    see(&mut app, "yalpha betax");
    app.wait(Duration::from_secs(1)).unwrap();
    let at = char_point(&app, "yalpha betax", 9);
    app.long_press_at("text:yalpha betax", at).unwrap();
    see(&mut app, &doc("yalpha betax"));
    see(&mut app, "Sel 8-13");
    // The finger lifted before the word was selected: its menu opens.
    app.wait(Duration::from_millis(50)).unwrap();
    assert!(app.menu().is_some());
}

/// What the document reads once what was sent has been applied.
fn reads(app: &mut Headless, editor: &EditorSession, expected: &str) {
    app.wait_until(expected, Duration::from_secs(5), |_| {
        doc_text(editor.state().doc()) == expected
    })
    .unwrap_or_else(|_| panic!("{:?} is not {expected:?}", doc_text(editor.state().doc())));
}

/// The harness's editor on `os`, focused with the caret at its end.
fn composing_on(os: Os, line: &str) -> (Headless, EditorSession) {
    composing_in(os, paragraphs(&[line]), line.encode_utf16().count() + 1)
}

/// The harness's editor with `doc`, focused with the caret at `end`, where its
/// first line ends.
fn composing_in(os: Os, doc: serde_json::Value, end: usize) -> (Headless, EditorSession) {
    let made = session(doc);
    let editor = made.clone();
    let mut app = start_session(move || made.clone(), os, os == Os::MacOs, Idiom::Desktop);
    app.type_text("id:editor", "").unwrap();
    keys(&mut app, &["end"]);
    see(&mut app, &format!("Sel {end}-{end}"));
    (app, editor)
}

/// Composes `composed` after `line`, as the platform reports it: the
/// composed text alone (GTK, RichEdit), with where it is marked (AppKit),
/// or before the text of the input that holds it (UIKit, Android, a
/// browser).
fn compose_after(app: &mut Headless, os: Os, line: &str, composed: &str) {
    match os {
        Os::Linux | Os::Windows => compose(app, true, composed),
        Os::MacOs => {
            let held = app.screen().input_field_text("id:editor").unwrap();
            let start = held.unwrap_or_default().encode_utf16().count();
            composition_event(app, true, composed, Some(start as u32));
        }
        Os::Web => {
            compose(app, true, composed);
            sink_text(app, composed);
        }
        Os::Ios | Os::Android => {
            compose(app, true, composed);
            sink_text(app, &format!("{line}{composed}"));
        }
    }
}

const EVERY_OS: [Os; 6] = [
    Os::Linux,
    Os::Windows,
    Os::MacOs,
    Os::Ios,
    Os::Android,
    Os::Web,
];

/// #8498: a composer's Send reads the word still being composed, and the
/// clear after it takes that word too.
#[test]
fn a_send_reads_the_word_still_being_composed() {
    for os in EVERY_OS {
        let (mut app, editor) = composing_on(os, "Tesla price ");
        for composed in ["n", "no", "now"] {
            compose_after(&mut app, os, "Tesla price ", composed);
        }
        reads(&mut app, &editor, "Tesla price now");
        assert!(editor.composing());
        let mut tr = editor.state().tr();
        let end = tr.doc().content().size() - 1;
        tr.delete(1, end).unwrap();
        editor.dispatch(tr).unwrap();
        reads(&mut app, &editor, "");
        app.wait_until("it ends", Duration::from_secs(5), |_| !editor.composing())
            .unwrap();
        compose(&mut app, false, "");
        app.wait(Duration::from_millis(80)).unwrap();
        assert_eq!(doc_text(editor.state().doc()), "", "{os:?}");
    }
}

/// The app sends while the editor keeps the focus, and the input method then
/// commits what it composed, which can read otherwise: Microsoft Pinyin
/// shows "ni'hao" and commits "nihao". It is not typed into the next message.
/// What is typed after the composition's end is.
#[test]
fn a_commit_that_reads_otherwise_is_not_typed_after_a_send() {
    for os in [Os::Linux, Os::Windows] {
        for commits in [true, false] {
            let (mut app, editor) = composing_on(os, "ab");
            for composed in ["ni", "ni'h", "ni'hao"] {
                compose(&mut app, true, composed);
            }
            reads(&mut app, &editor, "abni'hao");
            let mut tr = editor.state().tr();
            let end = tr.doc().content().size() - 1;
            tr.delete(1, end).unwrap();
            editor.dispatch(tr).unwrap();
            app.wait_until("it ends", Duration::from_secs(5), |_| !editor.composing())
                .unwrap();
            if commits {
                sink_text(&mut app, "nihao");
            }
            compose(&mut app, false, "");
            app.wait(Duration::from_millis(80)).unwrap();
            assert_eq!(doc_text(editor.state().doc()), "", "{os:?}");
            sink_text(&mut app, if commits { "nihaox" } else { "x" });
            reads(&mut app, &editor, "x");
        }
    }
}

/// The app sends "ni" while the platform already has the next keys: it
/// reports them before it hears of the end, then commits all of it. The next
/// message has what followed "ni", not "ni" again. A word chosen meanwhile
/// is typed whole: nothing says which part of it was sent.
#[test]
fn keys_typed_as_the_app_sends_go_into_the_next_message() {
    for os in [Os::Linux, Os::Windows] {
        for (on, commit, next) in [
            ("ni'h", "nih", "h"),
            ("ni h", "nih", "h"),
            ("ni", "ni", ""),
            ("n", "n", ""),
            ("ni'hao", "你好", "你好"),
        ] {
            let (mut app, editor) = composing_on(os, "ab");
            compose(&mut app, true, "ni");
            reads(&mut app, &editor, "abni");
            let mut tr = editor.state().tr();
            let end = tr.doc().content().size() - 1;
            tr.delete(1, end).unwrap();
            editor.dispatch(tr).unwrap();
            app.wait_until("it ends", Duration::from_secs(5), |_| !editor.composing())
                .unwrap();
            compose(&mut app, true, on);
            assert!(!editor.composing(), "{os:?} {on}");
            sink_text(&mut app, commit);
            compose(&mut app, false, "");
            app.wait(Duration::from_millis(80)).unwrap();
            assert_eq!(doc_text(editor.state().doc()), next, "{os:?} {on}");
            // The platform still holds the commit.
            compose(&mut app, true, "ao");
            reads(&mut app, &editor, &format!("{next}ao"));
            sink_text(&mut app, &format!("{commit}奥"));
            compose(&mut app, false, "");
            reads(&mut app, &editor, &format!("{next}奥"));
        }
    }
}

/// As above, between brackets the input method typed: what the platform holds
/// after the caret is neither typed into the next draft nor taken from it.
#[test]
fn keys_typed_between_brackets_as_the_app_sends_go_into_the_next_draft() {
    for os in [Os::Linux, Os::Windows] {
        let (mut app, editor) = composing_on(os, "ab");
        sink_text(&mut app, "（）");
        reads(&mut app, &editor, "ab（）");
        sink_caret(&mut app, 1);
        compose(&mut app, true, "ni");
        reads(&mut app, &editor, "ab（ni）");
        let mut tr = editor.state().tr();
        let end = tr.doc().content().size() - 1;
        tr.insert_text("hello", Some(1), Some(end));
        editor.dispatch(tr).unwrap();
        app.wait_until("it ends", Duration::from_secs(5), |_| !editor.composing())
            .unwrap();
        compose(&mut app, true, "ni'h");
        sink_text(&mut app, "（nih）");
        compose(&mut app, false, "");
        reads(&mut app, &editor, "helloh");
        sink_text(&mut app, "（nihx）");
        reads(&mut app, &editor, "hellohx");
    }
}

/// On Windows the end always follows the commit, however late: the document
/// never reads the commit beside the composed text it replaces.
#[test]
fn a_late_end_on_windows_does_not_show_the_commit_twice() {
    let (mut app, editor) = composing_on(Os::Windows, "ab");
    compose(&mut app, true, "ni'hao");
    reads(&mut app, &editor, "abni'hao");
    sink_text(&mut app, "nihao");
    app.wait(Duration::from_millis(80)).unwrap();
    assert_eq!(doc_text(editor.state().doc()), "abni'hao");
    compose(&mut app, false, "");
    reads(&mut app, &editor, "abnihao");
}

/// GTK drops what is composed when the focus leaves, as a press on a Send
/// button does: the document keeps it, and the next word is typed after it.
#[test]
fn a_blur_keeps_what_gtk_drops() {
    let (mut app, editor) = composing_on(Os::Linux, "Tesla price ");
    for composed in ["n", "no", "now"] {
        compose(&mut app, true, composed);
    }
    reads(&mut app, &editor, "Tesla price now");
    editor.blur();
    app.wait_until("blurred", Duration::from_secs(5), |_| !editor.is_focused())
        .unwrap();
    compose(&mut app, false, "");
    app.settle();
    assert_eq!(doc_text(editor.state().doc()), "Tesla price now");
    assert!(!editor.composing());
    editor.focus();
    app.wait_until("focused", Duration::from_secs(5), |_| editor.is_focused())
        .unwrap();
    sink_text(&mut app, "!");
    reads(&mut app, &editor, "Tesla price now!");
    // Cancelled in the focused editor, it goes.
    compose(&mut app, true, "ni");
    reads(&mut app, &editor, "Tesla price now!ni");
    compose(&mut app, false, "");
    reads(&mut app, &editor, "Tesla price now!");
}

/// What the input method commits as the focus leaves takes the place of what
/// it composed.
#[test]
fn a_commit_on_blur_is_not_typed_twice() {
    for os in [Os::Linux, Os::Windows] {
        let (mut app, editor) = composing_on(os, "ab");
        compose(&mut app, true, "ni");
        reads(&mut app, &editor, "abni");
        editor.blur();
        app.wait_until("blurred", Duration::from_secs(5), |_| !editor.is_focused())
            .unwrap();
        sink_text(&mut app, "你");
        compose(&mut app, false, "");
        app.settle();
        assert_eq!(doc_text(editor.state().doc()), "ab你", "{os:?}");
    }
}

/// The whole of a composition and its commit is one step to undo.
#[test]
fn a_composition_is_one_undo_step_on_every_platform() {
    for os in EVERY_OS {
        let (mut app, editor) = composing_on(os, "ab");
        for composed in ["n", "ni", "ni'h"] {
            compose_after(&mut app, os, "ab", composed);
        }
        reads(&mut app, &editor, "abni'h");
        sink_text(
            &mut app,
            match os {
                Os::Linux | Os::Windows | Os::Web => "你好",
                _ => "ab你好",
            },
        );
        compose(&mut app, false, "");
        reads(&mut app, &editor, "ab你好");
        keys(&mut app, &["mod+z"]);
        reads(&mut app, &editor, "ab");
    }
}

/// The platform reports a commit and, at once, the composition's next
/// state (`composed`; its end when empty), as GTK, RichEdit and GPUI do.
fn commit_at_once(app: &mut Headless, text: &str, composed: &str) {
    for id in 1..4096 {
        let control = app.engine().control();
        control.dispatch_event(
            id,
            EventKind::ChangeText,
            EventPayload::Text {
                text: text.to_owned(),
                count: 0,
            },
        );
        let fields = vec![
            ("composing", PayloadValue::Bool(!composed.is_empty())),
            ("text", PayloadValue::Str(composed.to_owned())),
        ];
        control.dispatch_event(id, EventKind::CompositionChange, EventPayload::Map(fields));
    }
    app.settle();
}

/// A commit that ends the composition, or goes on with the next one, is the
/// only text the app hears: never the commit beside what it replaces.
#[test]
fn a_commit_replaces_the_composed_text_at_once() {
    let (mut app, editor) = composing_on(Os::Linux, "ab");
    let changes = changes_of(&editor);
    compose(&mut app, true, "가");
    commit_at_once(&mut app, "가", "나");
    reads(&mut app, &editor, "ab가나");
    commit_at_once(&mut app, "가나", "");
    app.wait(Duration::from_millis(80)).unwrap();
    reads(&mut app, &editor, "ab가나");
    assert!(!editor.composing());
    assert_eq!(*changes.lock().unwrap(), ["ab가나"]);
}

/// What was committed before the caret moved is not taken for a text the
/// input still holds when the next composition starts with it.
#[test]
fn composing_the_same_text_on_the_next_line_keeps_it() {
    let (mut app, editor) = composing_on(Os::Linux, "");
    compose(&mut app, true, "は");
    commit_at_once(&mut app, "は", "");
    reads(&mut app, &editor, "は");
    keys(&mut app, &["enter"]);
    reads(&mut app, &editor, "は|");
    compose(&mut app, true, "は");
    compose(&mut app, true, "はし");
    reads(&mut app, &editor, "は|はし");
    // Nor when the commit starts with it.
    commit_at_once(&mut app, "はし", "");
    app.wait(Duration::from_millis(80)).unwrap();
    assert_eq!(doc_text(editor.state().doc()), "は|はし");
}

/// A line break that comes with the commit is the Enter key's.
#[test]
fn a_line_break_in_the_commit_splits_the_paragraph() {
    let (mut app, editor) = composing_on(Os::Linux, "");
    compose(&mut app, true, "가");
    commit_at_once(&mut app, "가\n", "");
    reads(&mut app, &editor, "가|");
}

/// A character limit refuses composed text that does not fit; what it
/// refused is not taken out of the document, and a commit that fits goes in.
#[test]
fn a_composition_past_a_character_limit_leaves_the_text() {
    use nsh_base::rich_editor::extensions::character_count::{
        CharacterCountOptions, character_count,
    };
    let schema = starter::schema();
    let mut options = CharacterCountOptions::default();
    options.limit = Some(6);
    let mut plugins = starter::plugins(&schema);
    plugins.push(character_count(options));
    let doc = schema.node_from_json(&paragraphs(&["Japan"])).unwrap();
    let state =
        EditorState::create(EditorStateConfig::new(schema).doc(doc).plugins(plugins)).unwrap();
    let editor = EditorSession::new(state, NodeViews::new());
    let made = editor.clone();
    let mut app = start_session(move || made.clone(), Os::Linux, false, Idiom::Desktop);
    app.type_text("id:editor", "").unwrap();
    keys(&mut app, &["end"]);
    compose(&mut app, true, "an");
    compose(&mut app, false, "");
    reads(&mut app, &editor, "Japan");
    compose(&mut app, true, "an");
    commit_at_once(&mut app, "你", "");
    reads(&mut app, &editor, "Japan你");
}

/// GTK commits a syllable and goes on composing the next (Korean): the
/// commit goes in before what is composed, also when the two read the same.
#[test]
fn a_commit_while_composing_goes_before_what_is_composed_next() {
    let (mut app, editor) = composing_on(Os::Linux, "");
    compose(&mut app, true, "가");
    reads(&mut app, &editor, "가");
    sink_text(&mut app, "가");
    compose(&mut app, true, "나");
    reads(&mut app, &editor, "가나");
    // Committed, and the same syllable composed again: nothing says so.
    sink_text(&mut app, "가나");
    reads(&mut app, &editor, "가나나");
    compose(&mut app, true, "난");
    reads(&mut app, &editor, "가나난");
    compose(&mut app, false, "");
    reads(&mut app, &editor, "가나");
}

/// Input rules wait for the composition to end, then read the whole text.
#[test]
fn an_input_rule_waits_for_the_composition_to_end() {
    for os in [Os::Linux, Os::Android] {
        let made = session(paragraphs(&[""]));
        let editor = made.clone();
        let mut app = start_session(move || made.clone(), os, false, Idiom::Desktop);
        app.type_text("id:editor", "").unwrap();
        compose_after(&mut app, os, "", "**ni**");
        reads(&mut app, &editor, "**ni**");
        if os == Os::Linux {
            sink_text(&mut app, "**ni**");
        }
        compose(&mut app, false, "");
        reads(&mut app, &editor, "ni");
    }
}

/// A caret the app takes elsewhere ends the composition where it is.
#[test]
fn a_caret_the_app_moves_leaves_the_composed_text() {
    let (mut app, editor) = composing_on(Os::Linux, "ab");
    compose(&mut app, true, "ni");
    reads(&mut app, &editor, "abni");
    let mut tr = editor.state().tr();
    tr.set_selection(TextSelection::create(tr.doc(), 1, None));
    editor.dispatch(tr).unwrap();
    app.wait_until("it ends", Duration::from_secs(5), |_| !editor.composing())
        .unwrap();
    app.settle();
    assert!(commit_sent(&app));
    // The input method commits as it is reset: not typed at the new caret.
    sink_text(&mut app, "ni");
    compose(&mut app, false, "");
    app.wait(Duration::from_millis(80)).unwrap();
    assert_eq!(doc_text(editor.state().doc()), "abni");
}

/// An app that commits the editor's transactions later
/// (`dispatchTransaction`) gets the composition once, when it ends.
#[test]
fn a_composition_goes_in_once_where_the_app_commits_later() {
    let (mut app, editor) = composing_on(Os::Linux, "ab");
    let held = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let taken = held.clone();
    editor.set_dispatch_transaction(Some(std::sync::Arc::new(move |_, tr| {
        taken.lock().unwrap().push(tr);
    })));
    for (composed, expected) in [("n", "abn"), ("ni", "abni"), ("你", "ab你")] {
        compose(&mut app, true, composed);
        assert!(held.lock().unwrap().is_empty(), "{composed}");
        reads(&mut app, &editor, expected);
        app.wait(Duration::from_millis(50)).unwrap();
        assert!(editor.composing(), "{composed}");
    }
    commit_at_once(&mut app, "你", "");
    app.wait(Duration::from_millis(80)).unwrap();
    let trs = std::mem::take(&mut *held.lock().unwrap());
    assert_eq!(trs.len(), 1);
    for tr in trs {
        editor.update_state(editor.state().apply(tr).unwrap());
    }
    reads(&mut app, &editor, "ab你");
}

/// Also a correction further back than the caret, which the input method
/// changes before it ends.
#[test]
fn a_composed_correction_goes_in_once_where_the_app_commits_later() {
    for os in [Os::Ios, Os::Android] {
        let line = json!([plain("x "), bold("teh"), plain(" now")]);
        let (mut app, editor) = composing_in(os, text_doc(line), 10);
        let held = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let taken = held.clone();
        editor.set_dispatch_transaction(Some(std::sync::Arc::new(move |_, tr| {
            taken.lock().unwrap().push(tr);
        })));
        for word in ["the", "that"] {
            compose(&mut app, true, word);
            sink_text(&mut app, &format!("x {word} now"));
            reads(&mut app, &editor, &format!("x {word} now"));
        }
        assert!(held.lock().unwrap().is_empty(), "{os:?}");
        compose(&mut app, false, "");
        app.wait(Duration::from_millis(80)).unwrap();
        let trs = std::mem::take(&mut *held.lock().unwrap());
        assert_eq!(trs.len(), 1, "{os:?}");
        for tr in trs {
            editor.update_state(editor.state().apply(tr).unwrap());
        }
        let tree = r#"doc(paragraph("x ", bold("that"), " now"))"#;
        assert_eq!(editor.state().doc().to_string(), tree, "{os:?}");
    }
}

/// The document's text at each change the session tells its listeners of.
fn changes_of(editor: &EditorSession) -> std::sync::Arc<std::sync::Mutex<Vec<String>>> {
    use nsh_base::rich_editor::view::SessionEventKind;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (list, read) = (seen.clone(), editor.clone());
    editor.on(
        SessionEventKind::Update,
        std::sync::Arc::new(move |_| list.lock().unwrap().push(doc_text(read.state().doc()))),
    );
    seen
}

/// A key of a composition is no edit: the app hears of the text once, when
/// it is committed, and reads it at any time.
#[test]
fn a_composed_key_changes_nothing_until_it_is_read() {
    for os in EVERY_OS {
        let (mut app, editor) = composing_on(os, "ab");
        let changes = changes_of(&editor);
        for composed in ["n", "ni", "ni'h"] {
            compose_after(&mut app, os, "ab", composed);
        }
        see(&mut app, "abni'h");
        assert!(changes.lock().unwrap().is_empty(), "{os:?}");
        let first = editor.state();
        assert_eq!(doc_text(first.doc()), "abni'h", "{os:?}");
        assert_eq!(first.selection().head(), 7, "{os:?}");
        compose_after(&mut app, os, "ab", "ni'hao");
        let second = editor.state();
        assert_eq!(doc_text(second.doc()), "abni'hao", "{os:?}");
        assert!(second.revision() > first.revision(), "{os:?}");
        assert!(changes.lock().unwrap().is_empty(), "{os:?}");
        let text = match os {
            Os::Linux | Os::Windows | Os::Web => "你好",
            _ => "ab你好",
        };
        commit_at_once(&mut app, text, "");
        app.wait(Duration::from_millis(80)).unwrap();
        assert_eq!(*changes.lock().unwrap(), ["ab你好"], "{os:?}");
        assert!(editor.state().revision() > second.revision(), "{os:?}");
    }
}

/// The app hears at once that the first composed text fills an empty
/// editor, for a Send button, and that it is empty again.
#[test]
fn an_empty_editor_says_that_composing_fills_it() {
    for os in EVERY_OS {
        let (mut app, editor) = composing_on(os, "");
        let changes = changes_of(&editor);
        for composed in ["n", "ni", "nih"] {
            compose_after(&mut app, os, "", composed);
        }
        assert_eq!(*changes.lock().unwrap(), ["n"], "{os:?}");
        // The app's `onChange` too.
        see(&mut app, &doc("n"));
        reads(&mut app, &editor, "nih");
        let read = editor.state().revision();
        if !matches!(os, Os::Linux | Os::Windows) {
            sink_text(&mut app, "");
        }
        compose(&mut app, false, "");
        reads(&mut app, &editor, "");
        assert_eq!(*changes.lock().unwrap(), ["n", ""], "{os:?}");
        see(&mut app, &doc(""));
        assert!(editor.state().revision() > read, "{os:?}");
        assert!(!editor.composing());
    }
}

/// Positions the app reads while an input method composes are the
/// document's it reads: with the composed text.
#[test]
fn positions_count_the_composed_text() {
    #[derive(Clone, PartialEq, Props)]
    struct PositionsProps {
        session: Option<EditorSession>,
    }

    /// Says where each position's caret is, in steps of a letter, and the
    /// position found there.
    #[component]
    fn Positions(props: PositionsProps) -> impl IntoElement {
        let editor = props.session.clone().expect("a session");
        let said = signal(String::new());
        let asked = editor.clone();
        view()
            .child(
                view()
                    .test_id("editor")
                    .w(px(600.0))
                    .h(px(200.0))
                    .child(rich_editor().editor(editor).size_full()),
            )
            .child(
                view()
                    .test_id("ask")
                    .on_press(move || {
                        let at = |pos| asked.coords_at_pos(pos, 1).expect("a caret");
                        let x = |pos| at(pos).origin.x.0;
                        let end = asked.state().doc().content().size() - 1;
                        let step = x(end) - x(end - 1);
                        let carets: Vec<_> = (1..=end)
                            .map(|pos| ((x(pos) - x(1)) / step).round() as i32)
                            .collect();
                        let hits: Vec<_> = (1..=end)
                            .map(|pos| {
                                let b = at(pos);
                                let mid = b.origin.y + b.size.height * 0.5;
                                asked.pos_at_coords(Point::new(b.origin.x, mid)).unwrap()
                            })
                            .collect();
                        let caret = asked.selection_rect().expect("the caret").origin.x.0;
                        let caret = ((caret - x(1)) / step).round() as i32;
                        said.set(format!("{carets:?} {hits:?} {caret}"));
                    })
                    .child(text("Ask")),
            )
            .child(text(move || format!("Said {}", said.get())))
    }

    let editor = session(paragraphs(&["abcd"]));
    let shown = editor.clone();
    let mut config = EngineConfig::new(nsh_testing::windowed_root_with::<Positions>(move || {
        PositionsProps {
            session: Some(shown.clone()),
        }
    }));
    config.environment.os = Os::Linux;
    config.environment.apple_keyboard = false;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("text:Said ").unwrap();
    app.type_text("id:editor", "").unwrap();
    keys(&mut app, &["home", "right", "right"]);
    compose(&mut app, true, "ni");
    see(&mut app, "abnicd");
    assert_eq!(editor.state().selection().head(), 5);
    app.press("id:ask").unwrap();
    // Inside the composed text there is no place for a caret: its end.
    see(
        &mut app,
        "Said [0, 1, 2, 3, 4, 5, 6] [1, 2, 5, 5, 5, 6, 7] 4",
    );
    // Over a selection, "bc": drawn after it, where the document has it in
    // its place.
    compose(&mut app, false, "");
    keys(&mut app, &["home", "right", "shift+right", "shift+right"]);
    compose(&mut app, true, "ni");
    see(&mut app, "abcnid");
    assert_eq!(doc_text(editor.state().doc()), "anid");
    app.press("id:ask").unwrap();
    see(&mut app, "Said [0, 3, 4, 5, 6] [1, 4, 4, 4, 5] 1");
}

/// A change of the app's elsewhere takes the composed text in, and the
/// composition goes on over it.
#[test]
fn a_composition_goes_on_after_the_app_changes_another_block() {
    let made = session(paragraphs(&["ab", "x"]));
    let editor = made.clone();
    let mut app = start_session(move || made.clone(), Os::Linux, false, Idiom::Desktop);
    app.type_text("id:editor", "").unwrap();
    editor
        .dispatch({
            let mut tr = editor.state().tr();
            tr.set_selection(TextSelection::create(tr.doc(), 3, None));
            tr
        })
        .unwrap();
    see(&mut app, "Sel 3-3");
    compose(&mut app, true, "n");
    compose(&mut app, true, "ni");
    let mut tr = editor.state().tr();
    let end = tr.doc().content().size() - 1;
    tr.insert_text("y", Some(end), None);
    editor.dispatch(tr).unwrap();
    see(&mut app, "xy");
    assert!(editor.composing());
    see(&mut app, "abni");
    compose(&mut app, true, "nih");
    see(&mut app, "abnih");
    commit_at_once(&mut app, "你", "");
    app.wait(Duration::from_millis(80)).unwrap();
    assert_eq!(doc_text(editor.state().doc()), "ab你|xy");
    // The app's edit is a step of its own.
    keys(&mut app, &["mod+z", "mod+z", "mod+z"]);
    reads(&mut app, &editor, "ab|x");
}

/// The editor goes away while an input method composes: the document has
/// the text, and the session's listeners hear of it.
#[test]
fn an_editor_that_goes_away_keeps_the_composed_text() {
    let editor = session(paragraphs(&["Seed"]));
    let shown = editor.clone();
    let mut config = EngineConfig::new(nsh_testing::windowed_root_with::<CompositionProbe>(
        move || CompositionProps {
            session: Some(shown.clone()),
            close_on_end: false,
        },
    ));
    config.environment.os = Os::Linux;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("text:Transitions []").unwrap();
    app.type_text("id:composition-editor", "").unwrap();
    compose(&mut app, true, "ni");
    see(&mut app, "Transitions [true]");
    let changes = changes_of(&editor);
    app.press("id:close").unwrap();
    see(&mut app, "Closed");
    app.settle();
    assert_eq!(*changes.lock().unwrap(), ["niSeed"]);
    let text = doc_text(editor.state().doc());
    assert!(text.contains("ni") && text.len() == 6, "{text}");
}

/// Text the app inserts through the editor's ref while an input method
/// composes ends the composition: neither text is taken for the other's.
#[test]
fn the_views_own_insert_ends_the_composition() {
    let (mut app, editor) = composing_on(Os::Web, "ab");
    compose(&mut app, true, "ni");
    sink_text(&mut app, "ni");
    reads(&mut app, &editor, "abni");
    let mut tr = editor.state().tr();
    tr.insert_text("!!", None, None);
    editor.dispatch(tr).unwrap();
    app.wait_until("it ends", Duration::from_secs(5), |_| !editor.composing())
        .unwrap();
    // The platform's end of it, then a letter in the text it kept.
    sink_text(&mut app, "ni");
    compose(&mut app, false, "");
    sink_text(&mut app, "nix");
    reads(&mut app, &editor, "abni!!x");
}

/// AppKit reports the composed text with the commit the app's change made:
/// the document holds it already.
#[test]
fn an_end_reported_as_text_keeps_the_composed_text_once() {
    let (mut app, editor) = composing_on(Os::MacOs, "ab");
    composition_event(&mut app, true, "ni", Some(2));
    reads(&mut app, &editor, "abni");
    let mut tr = editor.state().tr();
    tr.set_selection(TextSelection::create(tr.doc(), 1, None));
    editor.dispatch(tr).unwrap();
    app.wait_until("it ends", Duration::from_secs(5), |_| !editor.composing())
        .unwrap();
    sink_text(&mut app, "abni");
    compose(&mut app, false, "");
    app.wait(Duration::from_millis(80)).unwrap();
    assert_eq!(doc_text(editor.state().doc()), "abni");
}

/// Keys the user typed as the app sent "ni h", which AppKit reports before it
/// hears of the end: the next message has them, not "ni h" again. AppKit ends
/// the composition as told, with what it composed by then as its text after
/// the end, or the user has committed before that, with the end after it.
/// Told to end, it applies the value set first: a word committed before is in
/// its text no more.
#[test]
fn keys_typed_on_macos_as_the_app_sends_go_into_the_next_message() {
    for (before, on, commit, next) in [
        // Told to end, the composed text stays as it is.
        ("", &["ni ha", "ni hao"][..], None, "ao"),
        ("你好", &["ni ha", "ni hao"], None, "ao"),
        // One letter deleted, or nothing typed.
        ("", &["ni"], None, ""),
        ("你好", &["ni"], None, ""),
        ("", &[], None, ""),
        ("你好", &[], None, ""),
        // Committed by the user: as letters, as a word.
        ("", &["ni ha", "ni hao"], Some("nihao"), "ao"),
        ("你好", &["ni ha", "ni hao"], Some("nihao"), "ao"),
        ("", &["ni ha", "ni hao"], Some("你好"), "你好"),
        ("你好", &["ni ha", "ni hao"], Some("你好"), "你好"),
        ("", &[], Some("你"), ""),
        ("你好", &[], Some("你"), ""),
    ] {
        let case = format!("{before:?}, {on:?}, then {commit:?}");
        let (mut app, editor) = composing_on(Os::MacOs, "ab");
        if !before.is_empty() {
            sink_text(&mut app, before);
        }
        let start = Some(before.encode_utf16().count() as u32);
        composition_event(&mut app, true, "ni h", start);
        reads(&mut app, &editor, &format!("ab{before}ni h"));
        let mut tr = editor.state().tr();
        let end = tr.doc().content().size() - 1;
        tr.delete(1, end).unwrap();
        editor.dispatch(tr).unwrap();
        app.wait_until("it ends", Duration::from_secs(5), |_| !editor.composing())
            .unwrap();
        for composed in on {
            composition_event(&mut app, true, composed, start);
            assert!(!editor.composing(), "{case}");
        }
        let mut held = String::new();
        if let Some(commit) = commit {
            held = format!("{before}{commit}");
            sink_text(&mut app, &held);
            compose(&mut app, false, "");
        } else {
            compose(&mut app, false, "");
            sink_text(&mut app, on.last().unwrap_or(&"ni h"));
        }
        app.wait(Duration::from_millis(80)).unwrap();
        assert_eq!(doc_text(editor.state().doc()), next, "{case}");
        // The next word, after what the platform holds.
        let start = held.encode_utf16().count() as u32;
        composition_event(&mut app, true, "ma", Some(start));
        reads(&mut app, &editor, &format!("{next}ma"));
        sink_text(&mut app, &format!("{held}吗"));
        compose(&mut app, false, "");
        reads(&mut app, &editor, &format!("{next}吗"));
    }
}

/// Screen readers read the composed text once the composition ends, with
/// the caret after it, not at every key of it.
#[test]
fn screen_readers_read_the_text_once_the_composition_ends() {
    let read = |app: &Headless| {
        let node = app.screen().accessibility(Some("role:textbox"));
        let value = node.unwrap().expect("the editor's text box").value;
        value.expect("its value")
    };
    for os in EVERY_OS {
        let (mut app, editor) = composing_on(os, "Tesla ");
        let before = read(&app);
        for composed in ["n", "no", "now"] {
            compose_after(&mut app, os, "Tesla ", composed);
            reads(&mut app, &editor, &format!("Tesla {composed}"));
            assert_eq!(read(&app), before, "{os:?}");
        }
        let text = match os {
            Os::Linux | Os::Windows | Os::Web => "now",
            _ => "Tesla now",
        };
        sink_text(&mut app, text);
        compose(&mut app, false, "");
        app.settle();
        assert_eq!(doc_text(editor.state().doc()), "Tesla now", "{os:?}");
        assert_eq!(read(&app), "Tesla now", "{os:?}");
    }
}

/// A composition starts at `at` (UTF-16) of the text the platform's input
/// holds, as GTK and RichEdit report it.
fn compose_at(app: &mut Headless, text: &str, at: u32) {
    for id in 1..4096 {
        let fields = vec![
            ("composing", PayloadValue::Bool(true)),
            ("text", PayloadValue::Str(text.to_owned())),
            ("at", PayloadValue::Number(f64::from(at))),
        ];
        let control = app.engine().control();
        control.dispatch_event(id, EventKind::CompositionChange, EventPayload::Map(fields));
    }
    app.settle();
}

/// The app was busy as the caret moved: the platform composes on in the text
/// the move emptied its input of, and the commit comes with that text.
#[test]
fn a_composition_in_the_text_the_input_held_before_goes_in_at_the_caret() {
    for os in [Os::Linux, Os::Windows] {
        // Committed, or cancelled first: then the input is empty.
        for cancelled in [false, true] {
            let (mut app, editor) = composing_on(os, "");
            compose_at(&mut app, "ni'hao", 0);
            commit_at_once(&mut app, "你好", "");
            reads(&mut app, &editor, "你好");
            keys(&mut app, &["left"]);
            see(&mut app, "Sel 2-2");
            compose_at(&mut app, "shi'jie", 2);
            reads(&mut app, &editor, "你shi'jie好");
            let mut held = "你好";
            if cancelled {
                compose(&mut app, false, "");
                reads(&mut app, &editor, "你好");
                compose_at(&mut app, "shi'jie", 0);
                reads(&mut app, &editor, "你shi'jie好");
                held = "";
            }
            commit_at_once(&mut app, &format!("{held}世界"), "");
            reads(&mut app, &editor, "你世界好");
            see(&mut app, "Sel 4-4");
            // And what is typed next.
            sink_text(&mut app, &format!("{held}世界a"));
            reads(&mut app, &editor, "你世界a好");
        }
    }
}

/// Cancelled there, the platform's input takes the empty value: its caret
/// at the start and a letter that begins the text before are no move and no
/// deletion.
#[test]
fn a_letter_after_a_composition_cancelled_in_the_text_held_before_is_typed() {
    for os in [Os::Linux, Os::Windows] {
        let (mut app, editor) = composing_on(os, "");
        sink_text(&mut app, "ab");
        reads(&mut app, &editor, "ab");
        // Left and back: the input is emptied and the caret after "ab".
        keys(&mut app, &["left", "right"]);
        see(&mut app, "Sel 3-3");
        compose_at(&mut app, "n", 2);
        reads(&mut app, &editor, "abn");
        compose(&mut app, false, "");
        sink_caret(&mut app, 0);
        reads(&mut app, &editor, "ab");
        app.wait(Duration::from_millis(80)).unwrap();
        see(&mut app, "Sel 3-3");
        sink_text(&mut app, "a");
        reads(&mut app, &editor, "aba");
    }
}

/// The platform took the empty value: a commit that begins as the text
/// before it is all new.
#[test]
fn a_commit_that_begins_as_the_last_one_is_typed_whole() {
    for os in [Os::Linux, Os::Windows] {
        let (mut app, editor) = composing_on(os, "");
        compose_at(&mut app, "ni", 0);
        commit_at_once(&mut app, "你", "");
        keys(&mut app, &["enter"]);
        reads(&mut app, &editor, "你|");
        compose_at(&mut app, "ni'hao", 0);
        commit_at_once(&mut app, "你好", "");
        reads(&mut app, &editor, "你|你好");
    }
}

type Heard = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

/// `lines` with a part selected, on `os`, and what the app hears after that.
fn composing_over(os: Os, lines: &[&str], selection: Range) -> (Headless, EditorSession, Heard) {
    let made = session(paragraphs(lines));
    let editor = made.clone();
    let mut app = start_session(move || made.clone(), os, os == Os::MacOs, Idiom::Desktop);
    app.type_text("id:editor", "").unwrap();
    let mut tr = editor.state().tr();
    let selection = match selection {
        Range::Text(anchor, head) => TextSelection::create(tr.doc(), anchor, Some(head)),
        Range::All => AllSelection::new(tr.doc()).into(),
    };
    tr.set_selection(selection);
    editor.dispatch(tr).unwrap();
    app.settle();
    let heard = changes_of(&editor);
    (app, editor, heard)
}

#[derive(Clone, Copy)]
enum Range {
    Text(usize, usize),
    All,
}

/// A composition that starts over a selection leaves it until the commit, as
/// the document itself waits: the app hears nothing of its keys and reads what
/// the user sees, a cancel gives the selection back, and the commit replaces
/// it as one undo step.
#[test]
fn a_composition_over_a_selection_replaces_it_when_it_is_committed() {
    for os in EVERY_OS {
        for (lines, over, read, end) in [
            (&["abcd"][..], Range::Text(2, 4), "ani'hd", "a你d"),
            (&["abcd"], Range::Text(4, 2), "ani'hd", "a你d"),
            (&["abcd"], Range::Text(1, 5), "ni'h", "你"),
            (&["abcd"], Range::All, "ni'h", "你"),
            (&["ab", "cd"], Range::Text(2, 6), "ani'hd", "a你d"),
            (&["ab", "cd"], Range::All, "ni'h", "你"),
        ] {
            let (mut app, editor, heard) = composing_over(os, lines, over);
            let before = lines.join("|");
            let selected = editor.state().selection().clone();
            for composed in ["n", "ni", "ni'h"] {
                compose_after(&mut app, os, "", composed);
            }
            reads(&mut app, &editor, read);
            assert!(heard.lock().unwrap().is_empty(), "{os:?} {read}");
            if !matches!(os, Os::Linux | Os::Windows) {
                sink_text(&mut app, "");
            }
            compose(&mut app, false, "");
            app.settle();
            assert_eq!(doc_text(editor.state().doc()), before, "{os:?}");
            assert!(editor.state().selection() == &selected, "{os:?} {read}");
            assert!(heard.lock().unwrap().is_empty(), "{os:?} {read}");

            compose_after(&mut app, os, "", "ni");
            commit_at_once(&mut app, "你", "");
            app.wait(Duration::from_millis(80)).unwrap();
            assert_eq!(doc_text(editor.state().doc()), end, "{os:?}");
            assert_eq!(*heard.lock().unwrap(), [end], "{os:?}");
            keys(&mut app, &["mod+z"]);
            reads(&mut app, &editor, &before);
        }
    }
}

/// The composed text is drawn at the selection's head, and the selected text
/// stays in sight until the commit.
#[test]
fn a_composition_over_a_selection_is_drawn_at_its_head() {
    for (over, drawn) in [
        (Range::Text(2, 6), "abcdenif"),
        (Range::Text(6, 2), "anibcdef"),
        (Range::All, "abcdefni"),
    ] {
        let (mut app, editor, _) = composing_over(Os::Linux, &["abcdef"], over);
        compose(&mut app, true, "ni");
        see(&mut app, drawn);
        app.settle();
        let read = doc_text(editor.state().doc());
        assert_eq!(
            read,
            if matches!(over, Range::All) {
                "ni"
            } else {
                "anif"
            }
        );
        compose(&mut app, false, "");
        see(&mut app, "abcdef");
    }
}

/// Text the app changes elsewhere, or sends, while a composition is over a
/// selection: it takes the composed text in, and the send ends it.
#[test]
fn a_change_of_the_app_takes_in_a_composition_over_a_selection() {
    for os in EVERY_OS {
        let (mut app, editor, _) = composing_over(os, &["abcd", "x"], Range::Text(2, 4));
        compose_after(&mut app, os, "", "ni");
        let mut tr = editor.state().tr();
        let end = tr.doc().content().size() - 1;
        tr.insert_text("y", Some(end), None);
        editor.dispatch(tr).unwrap();
        reads(&mut app, &editor, "anid|xy");
        app.settle();
        assert!(editor.composing(), "{os:?}");
        let mut tr = editor.state().tr();
        let end = tr.doc().content().size() - 1;
        tr.delete(1, end).unwrap();
        editor.dispatch(tr).unwrap();
        app.wait_until("it ends", Duration::from_secs(5), |_| !editor.composing())
            .unwrap();
        compose(&mut app, false, "");
        reads(&mut app, &editor, "");
    }
}

/// A field of digits: it takes every other text, and puts nothing in.
struct Digits;

impl PluginSpec for Digits {
    fn key(&self) -> PluginKey {
        PluginKey::new("digits")
    }

    fn handle_text_input(
        &self,
        _: &EditorState,
        _: usize,
        _: usize,
        text: &str,
        _: &mut dyn FnMut(Transaction),
    ) -> bool {
        !text.chars().all(|c| c.is_ascii_digit())
    }
}

/// A plugin's `handle_text_input` that takes the text keeps it out, composed
/// as typed, also when a change of the app's had taken it in already.
#[test]
fn a_plugin_that_takes_the_text_keeps_composed_text_out() {
    for os in EVERY_OS {
        for changes in [false, true] {
            let schema = starter::schema();
            let mut plugins = vec![std::sync::Arc::new(Digits) as Plugin];
            plugins.extend(starter::plugins(&schema));
            let doc = schema.node_from_json(&paragraphs(&["12", "x"])).unwrap();
            let state =
                EditorState::create(EditorStateConfig::new(schema).doc(doc).plugins(plugins));
            let editor = EditorSession::new(state.unwrap(), NodeViews::new());
            let made = editor.clone();
            let mut app = start_session(move || made.clone(), os, os == Os::MacOs, Idiom::Desktop);
            app.type_text("id:editor", "").unwrap();
            let mut tr = editor.state().tr();
            tr.set_selection(TextSelection::create(tr.doc(), 3, None));
            editor.dispatch(tr).unwrap();
            app.settle();
            let heard = changes_of(&editor);
            let held = app.screen().input_field_text("id:editor").unwrap();
            let held = held.unwrap_or_default().to_owned();
            compose_after(&mut app, os, &held, "ni");
            let mut after = "12|x";
            if changes {
                let mut tr = editor.state().tr();
                let end = tr.doc().content().size() - 1;
                tr.insert_text("y", Some(end), None);
                editor.dispatch(tr).unwrap();
                app.settle();
                after = "12|xy";
            }
            commit_at_once(&mut app, &format!("{held}你"), "");
            app.wait(Duration::from_millis(80)).unwrap();
            assert_eq!(doc_text(editor.state().doc()), after, "{os:?}");
            if !changes {
                assert!(heard.lock().unwrap().is_empty(), "{os:?}");
            }
            // The next text goes on from there.
            sink_text(&mut app, &format!("{held}你3"));
            reads(&mut app, &editor, &after.replace("12", "123"));
        }
    }
}

/// It keeps out what a composed correction changes, and not what stands
/// between that and the caret.
#[test]
fn a_plugin_that_takes_a_composed_correction_leaves_what_stands_after_it() {
    for os in [Os::Ios, Os::Android] {
        for changes in [false, true] {
            let schema = starter::schema();
            let mut plugins = vec![std::sync::Arc::new(Digits) as Plugin];
            plugins.extend(starter::plugins(&schema));
            let line = text_doc(json!([plain("12"), bold("34")]));
            let doc = schema.node_from_json(&line).unwrap();
            let state =
                EditorState::create(EditorStateConfig::new(schema).doc(doc).plugins(plugins));
            let editor = EditorSession::new(state.unwrap(), NodeViews::new());
            let made = editor.clone();
            let mut app = start_session(move || made.clone(), os, false, Idiom::Desktop);
            app.type_text("id:editor", "").unwrap();
            keys(&mut app, &["end"]);
            app.settle();
            compose(&mut app, true, "1a34");
            sink_text(&mut app, "1a34");
            let mut expected = r#"doc(paragraph("12", bold("34")))"#;
            if changes {
                // Takes the correction in, and the 2 is gone with it.
                let mut tr = editor.state().tr();
                tr.set_meta("cursor", true.into());
                editor.dispatch(tr).unwrap();
                app.settle();
                expected = r#"doc(paragraph("1", bold("34")))"#;
            }
            compose(&mut app, false, "");
            app.wait(Duration::from_millis(80)).unwrap();
            assert_eq!(editor.state().doc().to_string(), expected, "{os:?}");
        }
    }
}

/// An app that commits the editor's transactions in its next turn: a word it
/// commits once the next one is being composed goes in before that one, which
/// goes on. So does a letter typed without composing, and a transaction made
/// before the composition's first key.
#[test]
fn a_word_the_app_commits_later_goes_in_before_the_next_one() {
    for os in [Os::Linux, Os::Windows, Os::Web] {
        for (composes, reading) in [(true, false), (true, true), (false, true)] {
            let (mut app, editor) = composing_on(os, "ab");
            let held = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let taken = held.clone();
            editor.set_dispatch_transaction(Some(std::sync::Arc::new(move |_, tr| {
                taken.lock().unwrap().push(tr);
            })));
            let word = if composes { "你" } else { "x" };
            if composes {
                compose_after(&mut app, os, "", "ni");
                commit_at_once(&mut app, word, "");
            } else {
                sink_text(&mut app, word);
            }
            let next = |app: &mut Headless, text: &str| {
                compose(app, true, text);
                if os == Os::Web {
                    sink_text(app, &format!("{word}{text}"));
                }
            };
            next(&mut app, "h");
            if reading {
                reads(&mut app, &editor, "abh");
            }
            next(&mut app, "ha");
            let trs = std::mem::take(&mut *held.lock().unwrap());
            assert_eq!(trs.len(), 1);
            let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let hears = heard.clone();
            let listening = editor.subscribe(std::sync::Arc::new(move |state| {
                hears.lock().unwrap().push(doc_text(state.doc()));
            }));
            for tr in trs {
                let (state, applied) = editor.state().apply_transaction(tr).unwrap();
                editor.commit(state, &applied);
            }
            reads(&mut app, &editor, &format!("ab{word}ha"));
            assert_eq!(heard.lock().unwrap()[0], format!("ab{word}ha"));
            editor.unsubscribe(listening);
            app.settle();
            assert!(editor.composing(), "{os:?}");
            next(&mut app, "hao");
            see(&mut app, &format!("ab{word}hao"));
            editor.set_dispatch_transaction(None);
            commit_at_once(&mut app, &format!("{word}好"), "");
            app.wait(Duration::from_millis(80)).unwrap();
            assert_eq!(
                doc_text(editor.state().doc()),
                format!("ab{word}好"),
                "{os:?}"
            );
        }
    }
    let made = session(paragraphs(&["ab", "x"]));
    let editor = made.clone();
    let mut app = start_session(move || made.clone(), Os::Linux, false, Idiom::Desktop);
    app.type_text("id:editor", "").unwrap();
    let mut tr = editor.state().tr();
    tr.set_selection(TextSelection::create(tr.doc(), 3, None));
    editor.dispatch(tr).unwrap();
    app.settle();
    let mut tr = editor.state().tr();
    let end = tr.doc().content().size() - 1;
    tr.insert_text("y", Some(end), None);
    compose(&mut app, true, "ni");
    let read = editor.state().revision();
    editor.dispatch(tr).unwrap();
    reads(&mut app, &editor, "abni|xy");
    assert!(editor.state().revision() > read);
    commit_at_once(&mut app, "你", "");
    reads(&mut app, &editor, "ab你|xy");
    // The app's edit is a step of its own.
    keys(&mut app, &["mod+z"]);
    reads(&mut app, &editor, "ab|xy");
}

/// The letter that was being composed as the app cleared the editor, typed
/// again later: it is the user's, not the platform's late report.
#[test]
fn the_same_letter_typed_after_a_send_is_typed() {
    for os in EVERY_OS {
        let (mut app, editor) = composing_on(os, "ab");
        let held = app.screen().input_field_text("id:editor").unwrap();
        let held = held.unwrap_or_default().to_owned();
        compose_after(&mut app, os, &held, "n");
        let mut tr = editor.state().tr();
        let end = tr.doc().content().size() - 1;
        tr.delete(1, end).unwrap();
        editor.dispatch(tr).unwrap();
        app.wait_until("it ends", Duration::from_secs(5), |_| !editor.composing())
            .unwrap();
        compose(&mut app, false, "");
        app.wait(Duration::from_millis(400)).unwrap();
        sink_text(&mut app, "n");
        reads(&mut app, &editor, "n");
        sink_text(&mut app, "no");
        reads(&mut app, &editor, "no");
    }
}

/// The app replaces the document without having read the composed text: what
/// the platform reports of it after that is not typed into the new one.
#[test]
fn a_late_report_is_not_typed_into_a_document_set_without_reading() {
    for os in [Os::Android, Os::Ios, Os::MacOs] {
        let (mut app, editor) = composing_on(os, "ab");
        let held = app.screen().input_field_text("id:editor").unwrap();
        let held = held.unwrap_or_default().to_owned();
        let state = editor.state();
        let doc = state.schema().node_from_json(&paragraphs(&[""])).unwrap();
        let blank = EditorStateConfig::new(state.schema().clone())
            .doc(doc)
            .plugins(state.plugins().to_vec());
        let blank = EditorState::create(blank).unwrap();
        compose_after(&mut app, os, &held, "ni");
        editor.update_state(blank);
        app.settle();
        sink_text(&mut app, &format!("{held}ni"));
        compose(&mut app, false, "");
        app.wait(Duration::from_millis(80)).unwrap();
        assert_eq!(doc_text(editor.state().doc()), "", "{os:?}");
        sink_text(&mut app, "x");
        reads(&mut app, &editor, "x");
    }
}

/// An edit of the app's in another block while composing is a step of its own
/// to undo, not the composition's.
#[test]
fn the_apps_edit_while_composing_is_not_undone_with_the_word() {
    let made = session(paragraphs(&["ab", "x"]));
    let editor = made.clone();
    let mut app = start_session(move || made.clone(), Os::Linux, false, Idiom::Desktop);
    app.type_text("id:editor", "").unwrap();
    let mut tr = editor.state().tr();
    tr.set_selection(TextSelection::create(tr.doc(), 3, None));
    editor.dispatch(tr).unwrap();
    app.settle();
    compose(&mut app, true, "ni");
    let mut tr = editor.state().tr();
    let end = tr.doc().content().size() - 1;
    tr.insert_text("y", Some(end), None);
    editor.dispatch(tr).unwrap();
    commit_at_once(&mut app, "你", "");
    reads(&mut app, &editor, "ab你|xy");
    keys(&mut app, &["mod+z"]);
    reads(&mut app, &editor, "abni|xy");
    keys(&mut app, &["mod+z"]);
    reads(&mut app, &editor, "abni|x");
    keys(&mut app, &["mod+z"]);
    reads(&mut app, &editor, "ab|x");
}

/// A change of the app's takes the composed text in, also one that edits
/// nothing (a collaborator's cursor). Cancelled after that, a composition over
/// a selection still gives the selection back.
#[test]
fn a_cancel_gives_the_selection_back_after_the_app_changed_something() {
    for os in EVERY_OS {
        for (lines, over, end) in [
            (&["abcd", "x"][..], Range::Text(2, 4), "a你d|x"),
            (&["abcd", "x"], Range::Text(4, 2), "a你d|x"),
            (&["abcd", "x"], Range::Text(1, 5), "你|x"),
            (&["ab", "cd", "x"], Range::Text(2, 6), "a你d|x"),
            (&["ab", "", "cd", "x"], Range::Text(8, 2), "a你d|x"),
            (&["abcd"], Range::All, "你"),
            (&["ab", "cd"], Range::All, "你"),
        ] {
            for edits in [false, true] {
                if edits && matches!(over, Range::All) {
                    continue;
                }
                let (mut app, editor, _) = composing_over(os, lines, over);
                let selected = editor.state().selection().to_json();
                let change = |app: &mut Headless| {
                    let mut tr = editor.state().tr();
                    tr.set_meta("cursor", true.into());
                    if edits {
                        let end = tr.doc().content().size() - 1;
                        tr.insert_text("y", Some(end), None);
                    }
                    editor.dispatch(tr).unwrap();
                    app.settle();
                    assert!(editor.composing(), "{os:?}");
                };
                compose_after(&mut app, os, "", "n");
                change(&mut app);
                compose_after(&mut app, os, "", "ni");
                compose_after(&mut app, os, "", "ni'h");
                change(&mut app);
                if !matches!(os, Os::Linux | Os::Windows) {
                    sink_text(&mut app, "");
                }
                compose(&mut app, false, "");
                app.settle();
                let y = if edits { "yy" } else { "" };
                let before = format!("{}{y}", lines.join("|"));
                let case = format!("{os:?} {before} {end}");
                assert_eq!(doc_text(editor.state().doc()), before, "{case}");
                assert_eq!(editor.state().selection().to_json(), selected, "{case}");

                compose_after(&mut app, os, "", "ni");
                commit_at_once(&mut app, "你", "");
                app.wait(Duration::from_millis(80)).unwrap();
                reads(&mut app, &editor, &format!("{end}{y}"));
                if edits {
                    // The app's edits are undo steps between the composition's.
                    continue;
                }
                keys(&mut app, &["mod+z"]);
                reads(&mut app, &editor, &before);
                assert_eq!(editor.state().selection().to_json(), selected, "{case}");
            }
        }
    }
}

/// The app deletes the line with a transaction it made before the first key
/// was composed: what the platform reports of the composition after that is
/// not typed into the empty line.
#[test]
fn a_late_report_is_not_typed_after_a_change_made_before_the_composition() {
    for os in EVERY_OS {
        let (mut app, editor) = composing_on(os, "ab");
        let held = app.screen().input_field_text("id:editor").unwrap();
        let held = held.unwrap_or_default().to_owned();
        let mut tr = editor.state().tr();
        let end = tr.doc().content().size() - 1;
        tr.delete(1, end).unwrap();
        compose_after(&mut app, os, &held, "ni");
        editor.dispatch(tr).unwrap();
        app.settle();
        assert!(!editor.composing(), "{os:?}");
        if !matches!(os, Os::Linux | Os::Windows) {
            sink_text(&mut app, &format!("{held}ni"));
        }
        compose(&mut app, false, "");
        app.wait(Duration::from_millis(400)).unwrap();
        assert_eq!(doc_text(editor.state().doc()), "", "{os:?}");
        sink_text(&mut app, "x");
        reads(&mut app, &editor, "x");
    }
}

/// A plugin that takes the text of a composition over a selection, which a
/// change of the app's had taken in: the selected text is back.
#[test]
fn a_plugin_that_takes_the_text_gives_the_selection_back() {
    for os in EVERY_OS {
        let schema = starter::schema();
        let mut plugins = vec![std::sync::Arc::new(Digits) as Plugin];
        plugins.extend(starter::plugins(&schema));
        let doc = schema.node_from_json(&paragraphs(&["1234"])).unwrap();
        let state = EditorState::create(EditorStateConfig::new(schema).doc(doc).plugins(plugins));
        let editor = EditorSession::new(state.unwrap(), NodeViews::new());
        let made = editor.clone();
        let mut app = start_session(move || made.clone(), os, os == Os::MacOs, Idiom::Desktop);
        app.type_text("id:editor", "").unwrap();
        let mut tr = editor.state().tr();
        tr.set_selection(TextSelection::create(tr.doc(), 2, Some(4)));
        editor.dispatch(tr).unwrap();
        app.settle();
        compose_after(&mut app, os, "", "ni");
        let mut tr = editor.state().tr();
        tr.set_meta("cursor", true.into());
        editor.dispatch(tr).unwrap();
        app.settle();
        commit_at_once(&mut app, "ni", "");
        app.wait(Duration::from_millis(80)).unwrap();
        reads(&mut app, &editor, "1234");
        let state = editor.state();
        assert_eq!((state.selection().from(), state.selection().to()), (2, 4));
    }
}

/// `content` with 2 to 5 selected on Linux, with a `limit` of characters if
/// any, and "n" composed over that.
fn composed_over(content: serde_json::Value, limit: Option<usize>) -> (Headless, EditorSession) {
    use nsh_base::rich_editor::extensions::character_count::{
        CharacterCountOptions, character_count,
    };
    let schema = starter::schema();
    let mut options = CharacterCountOptions::default();
    options.limit = limit;
    let mut plugins = starter::plugins(&schema);
    plugins.push(character_count(options));
    let doc = schema.node_from_json(&content).unwrap();
    let state = EditorState::create(EditorStateConfig::new(schema).doc(doc).plugins(plugins));
    let editor = EditorSession::new(state.unwrap(), NodeViews::new());
    let made = editor.clone();
    let mut app = start_session(move || made.clone(), Os::Linux, false, Idiom::Desktop);
    app.type_text("id:editor", "").unwrap();
    let mut tr = editor.state().tr();
    tr.set_selection(TextSelection::create(tr.doc(), 2, Some(5)));
    editor.dispatch(tr).unwrap();
    app.settle();
    compose(&mut app, true, "n");
    (app, editor)
}

/// The app filled the room the selected text had, or made its block one that
/// cannot hold it: a cancel takes the composed text out all the same.
#[test]
fn a_cancel_without_room_for_the_selected_text_takes_the_composed_text_out() {
    let (mut app, editor) = composed_over(paragraphs(&["abcde", "x"]), Some(6));
    let mut tr = editor.state().tr();
    let end = tr.doc().content().size() - 1;
    tr.insert_text("yy", Some(end), None);
    editor.dispatch(tr).unwrap();
    app.settle();
    reads(&mut app, &editor, "ane|xyy");
    compose(&mut app, false, "");
    reads(&mut app, &editor, "ae|xyy");

    let text = |text: &str| serde_json::json!({ "type": "text", "text": text });
    let line = [
        text("ab"),
        serde_json::json!({ "type": "hardBreak" }),
        text("cd"),
    ];
    let content = serde_json::json!({
        "type": "doc",
        "content": [{ "type": "paragraph", "content": line }],
    });
    let (mut app, editor) = composed_over(content, None);
    let state = editor.state();
    let code = state.schema().node_type("codeBlock").unwrap().clone();
    let mut tr = state.tr();
    tr.set_block_type(1, 1, &code, None).unwrap();
    editor.dispatch(tr).unwrap();
    app.settle();
    // An empty paragraph follows a code block at the end.
    reads(&mut app, &editor, "and|");
    compose(&mut app, false, "");
    reads(&mut app, &editor, "ad|");
}
