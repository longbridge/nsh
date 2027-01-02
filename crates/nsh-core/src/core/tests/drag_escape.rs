//! Escape during a drag and drop inside the app (`drag.rs`), pressed as a
//! platform does: the key is matched in the table last mounted and the
//! binding it fires is reported. Whatever modifiers are held (Ctrl to
//! copy, Shift to move), it cancels the drag of the window it is pressed
//! in, and only while there is one.

use std::sync::Arc;

use super::{
    drag::{board, data, drag_events, send},
    *,
};
use crate::{
    KeyCapture, PointerType,
    TouchPhase::{End, Move, Start},
    keymap::{Key, KeyBinding, KeyMatch, Keymap, Keystroke, Modifiers, When},
    tailwind::state::FOCUSED,
};

const MOUSE: PointerType = PointerType::Mouse;

/// Escape with every combination of modifiers held, alone first.
fn escapes() -> Vec<Keystroke> {
    (0..16)
        .map(|held| Keystroke {
            modifiers: Modifiers {
                ctrl: held & 1 != 0,
                alt: held & 2 != 0,
                shift: held & 4 != 0,
                cmd: held & 8 != 0,
                alt_graph: false,
            },
            key: Key::Escape,
        })
        .collect()
}

fn stroke(keys: &str) -> Keystroke {
    Keystroke::parse_with(keys, false).unwrap()
}

/// Commits, keeping the table mounted last in `mounted`.
fn commit(c: &mut Core<FakeEngine>, mounted: &mut Arc<Keymap>) {
    for _ in 0..3 {
        for item in c.commit().map(|b| b.items).unwrap_or_default() {
            if let MountItem::Keymap(k) = item {
                *mounted = k;
            }
        }
    }
}

/// Reports `found` as a platform does.
fn fire(c: &mut Core<FakeEngine>, found: KeyMatch) {
    let id = found.fired().expect("a binding");
    c.component_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(PayloadValue::Number(f64::from(id))),
    );
}

/// Drags 2 of [`board`] over 8, with the drag's table mounted.
fn drag_over(c: &mut Core<FakeEngine>, mounted: &mut Arc<Keymap>) {
    send(c, Start, MOUSE, 10.0);
    send(c, Move, MOUSE, 60.0);
    commit(c, mounted);
    assert_eq!(data(c, 2), ["dragging"]);
    drag_events(c);
}

/// A popup (20) of 2 listening to `onCancel`, with a view (22) in it.
fn popup(c: &mut Core<FakeEngine>) {
    add(c, 20, Tag::Overlay, 2, &[]);
    add(c, 22, Tag::View, 20, &[]);
    apply(
        c,
        vec![
            overlay_prop(
                20,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
            ),
            Op::Listen {
                id: 20,
                event: EventKind::Cancel,
                enabled: true,
            },
        ],
    );
}

fn cancelled(c: &mut Core<FakeEngine>) -> bool {
    js_events(c).iter().any(|e| e.1 == EventKind::Cancel)
}

/// What each of [`escapes`] fires in `mounted`, in a text input or not.
fn fired(mounted: &Keymap, editing: bool) -> Vec<Option<u32>> {
    escapes()
        .into_iter()
        .map(|escape| mounted.find(escape, editing, false).fired())
        .collect()
}

#[test]
fn escape_cancels_the_drag_whatever_modifiers_are_held() {
    let mut c = board();
    let mut mounted = Arc::default();
    for escape in escapes() {
        for editing in [false, true] {
            // Each round drags again after the one before it was cancelled.
            drag_over(&mut c, &mut mounted);
            fire(&mut c, mounted.find(escape, editing, false));
            commit(&mut c, &mut mounted);
            assert_eq!(
                drag_events(&mut c),
                [(8, EventKind::DragLeave, 0.0)],
                "{escape}"
            );
            assert!(data(&c, 2).is_empty(), "{escape}: the source");
            assert!(data(&c, 8).is_empty(), "{escape}: the destination");
            assert_eq!(fired(&mounted, editing), [None; 16], "{escape}: unbound");
            // Neither the rest of the gesture nor its release does anything.
            send(&mut c, Move, MOUSE, 120.0);
            send(&mut c, End, MOUSE, 60.0);
            assert!(drag_events(&mut c).is_empty(), "{escape}");
        }
    }
    drag_over(&mut c, &mut mounted);
    send(&mut c, End, MOUSE, 60.0);
    assert!(drag_events(&mut c).contains(&(8, EventKind::Drop, 20.0)));
}

#[test]
fn the_apps_own_escape_bindings_wait_for_the_drag_to_end() {
    let mut c = board();
    let mut mounted = Arc::default();
    let own = escapes()
        .into_iter()
        .zip(1..)
        .map(|(escape, id)| KeyBinding::new(id, escape, When::Always, false).over_focused(true))
        .collect();
    apply(
        &mut c,
        vec![Op::SetProp {
            id: ROOT_ID,
            prop: Prop::Keymap(Arc::new(Keymap::new(own))),
        }],
    );
    commit(&mut c, &mut mounted);
    let apps: Vec<_> = (1..=16).map(Some).collect();
    assert_eq!(fired(&mounted, false), apps);
    drag_over(&mut c, &mut mounted);
    assert_eq!(
        fired(&mounted, false),
        [Some(overlay::DRAG_ESCAPE_BINDING); 16]
    );
    fire(&mut c, mounted.find(stroke("shift+escape"), false, false));
    commit(&mut c, &mut mounted);
    assert_eq!(fired(&mounted, false), apps, "the app's again");
    // A drag that ends in a drop gives them back too.
    send(&mut c, End, MOUSE, 60.0);
    drag_over(&mut c, &mut mounted);
    send(&mut c, End, MOUSE, 60.0);
    commit(&mut c, &mut mounted);
    assert_eq!(fired(&mounted, false), apps);
}

#[test]
fn a_popup_keeps_its_escape_and_a_late_one_of_the_drag_leaves_it_open() {
    let mut c = board();
    let mut mounted = Arc::default();
    popup(&mut c);
    commit(&mut c, &mut mounted);
    // Only Escape alone is the popup's.
    let mut popups = [None; 16];
    popups[0] = Some(overlay::ESCAPE_BINDING);
    assert_eq!(fired(&mounted, false), popups);
    for keys in ["escape", "shift+escape"] {
        drag_over(&mut c, &mut mounted);
        let found = mounted.find(stroke(keys), false, false);
        c.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(f64::from(found.fired().unwrap()))),
        );
        let events = js_events(&mut c);
        let count = |kind| events.iter().filter(|e| e.1 == kind).count();
        assert_eq!(count(EventKind::DragLeave), 1, "{keys}: {events:?}");
        assert_eq!(count(EventKind::Cancel), 0, "{keys}: the popup stays");
        // The same key again, matched before the new table is mounted: the
        // drag it was for is over, and the popup is not what it cancels.
        fire(&mut c, found);
        assert!(!cancelled(&mut c), "{keys}: late");
        send(&mut c, End, MOUSE, 60.0);
        commit(&mut c, &mut mounted);
        assert_eq!(fired(&mounted, false), popups, "{keys}");
    }
    js_events(&mut c);
    fire(&mut c, mounted.find(stroke("escape"), false, false));
    assert!(cancelled(&mut c), "without a drag Escape is the popup's");
}

#[test]
fn escape_cancels_the_drag_over_a_popups_content_that_captures_it() {
    let mut c = board();
    let mut mounted = Arc::default();
    popup(&mut c);
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 22,
            prop: Prop::KeyCapture(KeyCapture::keys([stroke("escape")])),
        }],
    );
    c.set_states(22, FOCUSED);
    commit(&mut c, &mut mounted);
    assert_eq!(fired(&mounted, false), [None; 16], "the content's");
    drag_over(&mut c, &mut mounted);
    js_events(&mut c);
    fire(&mut c, mounted.find(stroke("escape"), false, false));
    commit(&mut c, &mut mounted);
    let events = js_events(&mut c);
    assert!(events.iter().any(|e| e.1 == EventKind::DragLeave));
    assert!(!events.iter().any(|e| e.1 == EventKind::Cancel));
    assert_eq!(fired(&mounted, false), [None; 16], "the content's again");
}

#[test]
fn escape_cancels_the_drag_while_a_shortcut_is_recorded() {
    let mut c = board();
    let mut mounted = Arc::default();
    let own = KeyBinding::new(1, stroke("shift+escape"), When::Always, false);
    apply(
        &mut c,
        vec![Op::SetProp {
            id: ROOT_ID,
            prop: Prop::Keymap(Arc::new(Keymap::new(vec![own]))),
        }],
    );
    {
        // As `suspend_shortcuts` does.
        let mut keys = c.components.executor.keys.borrow_mut();
        keys.suspended += 1;
        keys.list.changes += 1;
    }
    commit(&mut c, &mut mounted);
    assert_eq!(fired(&mounted, false), [None; 16], "the recorder's");
    drag_over(&mut c, &mut mounted);
    fire(&mut c, mounted.find(stroke("shift+escape"), false, false));
    commit(&mut c, &mut mounted);
    assert_eq!(drag_events(&mut c), [(8, EventKind::DragLeave, 0.0)]);
    assert_eq!(fired(&mounted, false), [None; 16], "the recorder's again");
}

#[test]
fn escape_cancels_a_drag_only_in_its_window() {
    use crate::desktop::{DesktopCommand, OpenWindow};
    let mut c = board();
    let mut mounted = Arc::default();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        ..Default::default()
    });
    add(&mut c, 30, Tag::Modal, ROOT_ID, &[]);
    let mut open = OpenWindow::default();
    open.options.id = "other".into();
    c.apply(Op::Command {
        id: 30,
        command: Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::new(open)))),
    })
    .unwrap();
    add(&mut c, 32, Tag::View, 30, &[]);
    commit(&mut c, &mut mounted);
    drag_over(&mut c, &mut mounted);
    for escape in escapes() {
        assert_eq!(
            mounted.find_in(30, escape, false, false),
            KeyMatch::None,
            "{escape} in the other window"
        );
        assert_eq!(
            mounted.find_in(ROOT_ID, escape, false, false),
            KeyMatch::Fire(overlay::DRAG_ESCAPE_BINDING),
            "{escape} in the drag's"
        );
    }
}

#[test]
fn a_popups_escape_matched_before_the_drag_started_cancels_the_drag() {
    let mut c = board();
    let mut mounted = Arc::default();
    popup(&mut c);
    commit(&mut c, &mut mounted);
    let found = mounted.find(stroke("escape"), false, false);
    assert_eq!(found, KeyMatch::Fire(overlay::ESCAPE_BINDING));
    drag_over(&mut c, &mut mounted);
    js_events(&mut c);
    fire(&mut c, found);
    let events = js_events(&mut c);
    assert!(events.iter().any(|e| e.1 == EventKind::DragLeave));
    assert!(!events.iter().any(|e| e.1 == EventKind::Cancel));
    assert!(data(&c, 2).is_empty());
}

#[test]
fn a_drags_moves_mount_no_table() {
    let mut c = board();
    let tables = |c: &mut Core<FakeEngine>| {
        let items = c.commit().map(|b| b.items).unwrap_or_default();
        (items.iter())
            .filter(|i| matches!(i, MountItem::Keymap(_)))
            .count()
    };
    send(&mut c, Start, MOUSE, 10.0);
    assert_eq!(tables(&mut c), 0);
    send(&mut c, Move, MOUSE, 60.0);
    assert_eq!(tables(&mut c), 1, "it starts");
    for y in 61..140 {
        send(&mut c, Move, MOUSE, y as f32);
        assert_eq!(tables(&mut c), 0, "at {y}");
    }
    send(&mut c, End, MOUSE, 139.0);
    assert_eq!(tables(&mut c), 1, "it ends");
}
