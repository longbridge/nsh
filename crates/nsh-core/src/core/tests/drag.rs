//! Drag and drop inside the app (`drag.rs`): a press on a source becomes a
//! drag past the slop (a finger's after a long press), the innermost
//! destination under the pointer that takes the value gets it, Escape and
//! a release elsewhere cancel it, a held drag scrolls the scroll view near
//! whose edge it is, and the preview shows only while it drags.

use super::*;
use crate::{
    CanDrop, DragValue, PointerType, TouchEvent, TouchPhase, TouchPoint,
    geometry::{point, px},
};

/// A touch of one finger (`pointer`) at `(x, y)` in phase `phase`, on the
/// views of `path`.
fn touch(phase: TouchPhase, pointer: PointerType, x: f32, y: f32, path: &[NodeId]) -> EventPayload {
    EventPayload::Touch(Box::new(TouchEvent {
        phase,
        timestamp: 0.0,
        points: vec![TouchPoint {
            id: 1,
            target: path[0],
            path: path.to_vec(),
            page: point(px(x), px(y)),
            location: point(px(x), px(y)),
            changed: true,
            pointer_type: pointer,
            pressure: 0.5,
            tilt_x: 0.0,
            tilt_y: 0.0,
            coalesced: Vec::new(),
            eraser: false,
            barrel: false,
        }],
        modifiers: Default::default(),
        activated: None,
    }))
}

fn listen(id: NodeId, kinds: &[EventKind]) -> Vec<Op> {
    kinds
        .iter()
        .map(|&event| Op::Listen {
            id,
            event,
            enabled: true,
        })
        .collect()
}

const DESTINATION: [EventKind; 4] = [
    EventKind::DragEnter,
    EventKind::DragOver,
    EventKind::DragLeave,
    EventKind::Drop,
];

/// A source (2, 0 to 40) above a destination that takes everything (4, 40
/// to 140) holding one that takes only "bot" (8, its top half), and one
/// that refuses everything (6, 140 to 240).
pub(super) fn board() -> Core<FakeEngine> {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(&mut c, 4, Tag::View, ROOT_ID, &[("height", Number(100.0))]);
    add(&mut c, 8, Tag::View, 4, &[("height", Number(50.0))]);
    add(&mut c, 6, Tag::View, ROOT_ID, &[("height", Number(100.0))]);
    let mut ops = vec![
        Op::SetProp {
            id: 2,
            prop: Prop::DragValue(Some(DragValue::new("bot"))),
        },
        Op::SetProp {
            id: 8,
            prop: Prop::CanDrop(Some(CanDrop::new(|v: &DragValue| {
                v.downcast_ref::<&str>() == Some(&"bot")
            }))),
        },
        Op::SetProp {
            id: 6,
            prop: Prop::CanDrop(Some(CanDrop::new(|_: &DragValue| false))),
        },
    ];
    for id in [4, 6, 8] {
        ops.extend(listen(id, &DESTINATION));
    }
    apply(&mut c, ops);
    c.commit();
    c
}

/// The drag events JS got since the last call: `(view, event, y)`.
pub(super) fn drag_events(c: &mut Core<FakeEngine>) -> Vec<(NodeId, EventKind, f32)> {
    js_events(c)
        .into_iter()
        .filter_map(|(id, kind, payload)| match payload {
            EventPayload::Drag(e) => Some((id, kind, e.position.y.0)),
            _ => None,
        })
        .collect()
}

pub(super) fn send(c: &mut Core<FakeEngine>, phase: TouchPhase, pointer: PointerType, y: f32) {
    c.component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch(phase, pointer, 10.0, y, &[2, ROOT_ID]),
    );
}

pub(super) fn data(c: &Core<FakeEngine>, id: NodeId) -> Vec<&'static str> {
    let key = c.key(id).unwrap();
    c.nodes[key as usize].rare().data.to_vec()
}

#[test]
fn a_source_listens_to_touches_and_mounts_no_drag_events() {
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    let mut ops = vec![Op::SetProp {
        id: 2,
        prop: Prop::DragValue(Some(DragValue::default())),
    }];
    ops.extend(listen(2, &DESTINATION));
    apply(&mut c, ops);
    let batch = c.commit().unwrap();
    let events = batch.items.iter().find_map(|i| match i {
        MountItem::Events { id: 2, events } => Some(*events),
        _ => None,
    });
    let events = events.expect("the source's events");
    assert!(events.contains(EventKind::Touch));
    for kind in super::super::drag::DRAG_EVENTS {
        assert!(!events.contains(kind), "{kind:?}");
    }
    // No longer a source: no longer listening.
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 2,
            prop: Prop::DragValue(None),
        }],
    );
    let batch = c.commit().unwrap();
    assert!(batch.items.iter().any(|i| matches!(
        i,
        MountItem::Events { id: 2, events } if !events.contains(EventKind::Touch)
    )));
}

#[test]
fn a_pointer_drag_drops_on_the_innermost_destination_that_takes_it() {
    let mut c = board();
    use EventKind::*;
    use PointerType::Mouse;
    send(&mut c, TouchPhase::Start, Mouse, 10.0);
    // Under the slop: a press still.
    send(&mut c, TouchPhase::Move, Mouse, 13.0);
    assert!(drag_events(&mut c).is_empty());
    // Into 8, inside 4: 8 takes the bot and is innermost.
    send(&mut c, TouchPhase::Move, Mouse, 60.0);
    assert_eq!(
        drag_events(&mut c),
        [(8, DragEnter, 0.0), (8, DragOver, 20.0)]
    );
    assert_eq!(data(&c, 2), ["dragging"]);
    assert_eq!(data(&c, 8), ["drag-over"]);
    // Out of 8 into the rest of 4.
    send(&mut c, TouchPhase::Move, Mouse, 120.0);
    assert_eq!(
        drag_events(&mut c),
        [
            (8, DragLeave, 0.0),
            (4, DragEnter, 0.0),
            (4, DragOver, 80.0)
        ]
    );
    assert!(data(&c, 8).is_empty());
    // Over 6, which refuses it: 4 hears it leave, 6 nothing.
    send(&mut c, TouchPhase::Move, Mouse, 200.0);
    assert_eq!(drag_events(&mut c), [(4, DragLeave, 0.0)]);
    // Back over 4, and let go there: its drop, then the source's end.
    send(&mut c, TouchPhase::Move, Mouse, 130.0);
    drag_events(&mut c);
    send(&mut c, TouchPhase::End, Mouse, 135.0);
    assert_eq!(drag_events(&mut c), [(4, DragOver, 95.0), (4, Drop, 95.0),]);
    assert!(data(&c, 2).is_empty() && data(&c, 4).is_empty());
}

#[test]
fn a_release_where_nothing_takes_it_drops_nothing() {
    let mut c = board();
    use PointerType::Pen;
    send(&mut c, TouchPhase::Start, Pen, 10.0);
    send(&mut c, TouchPhase::Move, Pen, 200.0);
    assert_eq!(data(&c, 2), ["dragging"]);
    send(&mut c, TouchPhase::End, Pen, 200.0);
    assert!(drag_events(&mut c).is_empty());
    assert!(data(&c, 2).is_empty());
}

#[test]
fn a_finger_drags_after_a_long_press_but_on_a_desktop() {
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = board();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::Ios,
        idiom: crate::platform::Idiom::Phone,
        ..crate::element::Environment::default()
    });
    use PointerType::Touch;
    // A swipe: the scroll view's.
    send(&mut c, TouchPhase::Start, Touch, 10.0);
    send(&mut c, TouchPhase::Move, Touch, 60.0);
    assert!(data(&c, 2).is_empty());
    send(&mut c, TouchPhase::End, Touch, 60.0);
    assert!(drag_events(&mut c).is_empty());
    // Held first: a drag.
    send(&mut c, TouchPhase::Start, Touch, 10.0);
    clock.advance_to(crate::time::now() + std::time::Duration::from_millis(600));
    send(&mut c, TouchPhase::Move, Touch, 60.0);
    assert_eq!(data(&c, 2), ["dragging"]);
    send(&mut c, TouchPhase::End, Touch, 60.0);
    drag_events(&mut c);
    // On a desktop any press drags past the slop.
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        idiom: crate::platform::Idiom::Desktop,
        ..crate::element::Environment::default()
    });
    send(&mut c, TouchPhase::Start, Touch, 10.0);
    send(&mut c, TouchPhase::Move, Touch, 60.0);
    assert_eq!(data(&c, 2), ["dragging"]);
}

#[test]
fn escape_cancels_the_drag_and_a_cancelled_touch_too() {
    let mut c = board();
    use PointerType::Mouse;
    send(&mut c, TouchPhase::Start, Mouse, 10.0);
    send(&mut c, TouchPhase::Move, Mouse, 60.0);
    let batch = c.commit().unwrap();
    // Escape is bound while it drags.
    let keymap = batch.items.iter().find_map(|i| match i {
        MountItem::Keymap(k) => Some(k.clone()),
        _ => None,
    });
    assert!(keymap.is_some_and(|k| {
        k.bindings()
            .iter()
            .any(|b| b.id == overlay::DRAG_ESCAPE_BINDING)
    }));
    drag_events(&mut c);
    c.component_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(PayloadValue::Number(overlay::DRAG_ESCAPE_BINDING as f64)),
    );
    assert_eq!(drag_events(&mut c), [(8, EventKind::DragLeave, 0.0),]);
    // The rest of the gesture moves nothing.
    send(&mut c, TouchPhase::Move, Mouse, 120.0);
    send(&mut c, TouchPhase::End, Mouse, 120.0);
    assert!(drag_events(&mut c).is_empty());
    // A touch the system cancels ends it too.
    send(&mut c, TouchPhase::Start, Mouse, 10.0);
    send(&mut c, TouchPhase::Move, Mouse, 60.0);
    drag_events(&mut c);
    send(&mut c, TouchPhase::Cancel, Mouse, 60.0);
    assert_eq!(drag_events(&mut c), [(8, EventKind::DragLeave, 0.0),]);
}

#[test]
fn a_disabled_source_or_destination_takes_no_part() {
    let mut c = board();
    use PointerType::Mouse;
    let disable = |id| Op::SetProp {
        id,
        prop: Prop::Native(NativeProp::Disabled(true)),
    };
    apply(&mut c, vec![disable(8)]);
    c.commit();
    send(&mut c, TouchPhase::Start, Mouse, 10.0);
    send(&mut c, TouchPhase::Move, Mouse, 60.0);
    // 8 is disabled: 4 around it takes the drag.
    let events = drag_events(&mut c);
    assert!(
        events.contains(&(4, EventKind::DragEnter, 0.0)),
        "{events:?}"
    );
    send(&mut c, TouchPhase::End, Mouse, 60.0);
    drag_events(&mut c);
    apply(&mut c, vec![disable(2)]);
    c.commit();
    send(&mut c, TouchPhase::Start, Mouse, 10.0);
    send(&mut c, TouchPhase::Move, Mouse, 60.0);
    assert!(drag_events(&mut c).is_empty());
}

#[test]
fn a_destination_released_mid_drag_is_not_dropped_on() {
    let mut c = board();
    use PointerType::Mouse;
    send(&mut c, TouchPhase::Start, Mouse, 10.0);
    send(&mut c, TouchPhase::Move, Mouse, 60.0);
    drag_events(&mut c);
    apply(&mut c, vec![Op::Release { id: 8 }]);
    c.commit();
    // 4 is under the pointer now.
    send(&mut c, TouchPhase::End, Mouse, 61.0);
    let events = drag_events(&mut c);
    assert!(events.contains(&(4, EventKind::Drop, 21.0)), "{events:?}");
    assert!(!events.iter().any(|e| e.0 == 8), "{events:?}");
}

#[test]
fn a_rebound_row_ignores_its_old_can_drop_answer() {
    use std::cell::RefCell;

    use EventKind::*;

    use crate::element::{Callback, CallbackHandle, JsCall};

    // Keep both JS calls pending while their answers reach the core.
    struct Pending(RefCell<Vec<JsCall>>);
    impl CallbackHandle for Pending {
        fn call_now(&self, _: JsCall) {
            unreachable!()
        }

        fn post(&self, call: JsCall) {
            self.0.borrow_mut().push(call);
        }
    }

    let calls = Rc::new(Pending(RefCell::default()));
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &at(0.0, 0.0, 40.0, 40.0));
    add(&mut c, 4, Tag::View, ROOT_ID, &at(0.0, 40.0, 40.0, 40.0));
    let mut ops = listen(4, &DESTINATION);
    ops.push(Op::SetProp {
        id: 4,
        prop: Prop::CanDrop(Some(CanDrop::js(Callback::from_handle(calls.clone())))),
    });
    apply(&mut c, ops);
    hold(&mut c, 2, (20.0, 10.0));
    let session = c.drag.session().unwrap();
    send(&mut c, TouchPhase::Move, PointerType::Mouse, 60.0);
    assert!(drag_events(&mut c).is_empty());

    // The same view shows a different row without moving.
    c.drag_cell_rebound(c.key(4).unwrap());
    c.drag_tick(session);
    let pending = calls.0.take();
    assert_eq!(pending.len(), 2);
    c.drop_answered(session, 4, 1, true);
    assert!(drag_events(&mut c).is_empty());
    c.drop_answered(session, 4, 2, true);
    assert_eq!(
        drag_events(&mut c),
        [(4, DragEnter, 0.0), (4, DragOver, 20.0)]
    );
    send(&mut c, TouchPhase::End, PointerType::Mouse, 60.0);
    assert_eq!(drag_events(&mut c), [(4, Drop, 20.0)]);
}

/// The ways view `id` leaves the tree, by when the JS engine frees its
/// element: once it is out of it, much later (never, here), and at once.
fn leaves(id: NodeId) -> [Vec<Op>; 3] {
    let remove = || Op::Remove {
        parent: ROOT_ID,
        child: id,
    };
    [
        vec![remove()],
        vec![remove(), Op::Release { id }],
        vec![Op::Release { id }],
    ]
}

#[test]
fn a_drag_goes_on_without_its_source_whenever_that_is_released() {
    use PointerType::Mouse;
    for ops in leaves(2) {
        let mut c = board();
        send(&mut c, TouchPhase::Start, Mouse, 10.0);
        send(&mut c, TouchPhase::Move, Mouse, 60.0);
        drag_events(&mut c);
        let case = format!("{ops:?}");
        apply(&mut c, ops);
        // The destinations keep their places.
        apply(
            &mut c,
            vec![style_op(4, &[("marginTop", StyleValue::Number(40.0))])],
        );
        c.commit();
        assert!(drag_events(&mut c).is_empty(), "{case}");
        let session = c.drag.session().expect("it goes on");
        c.drag_tick(session);
        send(&mut c, TouchPhase::Move, Mouse, 70.0);
        send(&mut c, TouchPhase::End, Mouse, 70.0);
        let over = (8, EventKind::DragOver, 30.0);
        let drop = (8, EventKind::Drop, 30.0);
        assert_eq!(drag_events(&mut c), [over, drop], "{case}");
        assert!(c.drag.session().is_none() && c.drag.escape_window().is_none());
    }
}

#[test]
fn a_press_on_a_source_that_left_starts_no_drag() {
    use PointerType::Mouse;
    for ops in leaves(2) {
        let mut c = board();
        send(&mut c, TouchPhase::Start, Mouse, 10.0);
        apply(&mut c, ops);
        c.commit();
        send(&mut c, TouchPhase::Move, Mouse, 60.0);
        assert!(c.drag.session().is_none());
        assert!(drag_events(&mut c).is_empty());
    }
}

#[test]
fn a_destination_that_left_hears_no_leave() {
    use PointerType::Mouse;
    let later = leaves(4).into_iter().map(|ops| (ops, true));
    let at_once = leaves(4).into_iter().map(|ops| (ops, false));
    for (ops, commits) in later.chain(at_once) {
        let mut c = board();
        send(&mut c, TouchPhase::Start, Mouse, 10.0);
        // Over 4, past 8 in it.
        send(&mut c, TouchPhase::Move, Mouse, 110.0);
        assert_eq!(drag_events(&mut c)[0], (4, EventKind::DragEnter, 0.0));
        apply(&mut c, ops);
        // The pointer may move before the next frame too.
        if commits {
            c.commit();
        }
        send(&mut c, TouchPhase::Move, Mouse, 120.0);
        send(&mut c, TouchPhase::End, Mouse, 120.0);
        assert!(drag_events(&mut c).is_empty());
    }
}

#[test]
fn a_destination_is_asked_once_it_is_in_the_tree() {
    use PointerType::Mouse;
    use StyleValue::Number;
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering::Relaxed},
    };
    let insert = |parent, child| Op::Insert {
        parent,
        child,
        before: None,
    };
    // Put in the tree itself, with the page it is in, or out of a page that
    // stays out of it.
    let ways = [
        (None, insert(ROOT_ID, 12)),
        (Some(insert(14, 12)), insert(ROOT_ID, 14)),
        (Some(insert(14, 12)), insert(ROOT_ID, 12)),
    ];
    for (before, comes_in) in ways {
        let case = format!("{before:?}, {comes_in:?}");
        let mut c = board();
        send(&mut c, TouchPhase::Start, Mouse, 10.0);
        send(&mut c, TouchPhase::Move, Mouse, 60.0);
        let asked = Arc::new(AtomicU32::new(0));
        let count = asked.clone();
        // As JS mounts one: it listens before it is put in the tree.
        let create = |id| Op::Create { id, tag: Tag::View };
        let mut ops = vec![
            create(12),
            create(14),
            style_op(12, &[("height", Number(100.0))]),
            Op::SetProp {
                id: 12,
                prop: Prop::CanDrop(Some(CanDrop::new(move |_: &DragValue| {
                    asked.fetch_add(1, Relaxed);
                    true
                }))),
            },
        ];
        ops.extend(listen(12, &DESTINATION));
        apply(&mut c, ops);
        c.commit();
        let session = c.drag.session().unwrap();
        c.drag_tick(session);
        apply(&mut c, before.into_iter().collect());
        c.commit();
        c.drag_tick(session);
        c.drag_tick(session);
        assert_eq!(count.load(Relaxed), 0, "not while it is out of it: {case}");
        apply(&mut c, vec![comes_in]);
        c.commit();
        c.drag_tick(session);
        drag_events(&mut c);
        send(&mut c, TouchPhase::Move, Mouse, 250.0);
        send(&mut c, TouchPhase::End, Mouse, 251.0);
        assert_eq!(count.load(Relaxed), 1, "{case}");
        let drop = (12, EventKind::Drop, 11.0);
        assert!(drag_events(&mut c).contains(&drop), "{case}");
    }
}

#[test]
fn every_destination_of_a_page_is_asked_as_the_page_comes_in() {
    use PointerType::Mouse;
    let mut c = board();
    let create = |id| Op::Create { id, tag: Tag::View };
    let insert = |parent, child| Op::Insert {
        parent,
        child,
        before: None,
    };
    // Two pages out of the tree, the destinations of both by turns.
    let mut ops = vec![create(20), create(40)];
    for id in [22, 42, 24, 44, 26] {
        ops.extend([create(id), insert(if id < 40 { 20 } else { 40 }, id)]);
        ops.extend(listen(id, &DESTINATION));
    }
    apply(&mut c, ops);
    c.commit();
    send(&mut c, TouchPhase::Start, Mouse, 10.0);
    send(&mut c, TouchPhase::Move, Mouse, 60.0);
    let session = c.drag.session().unwrap();
    for (page, takes) in [
        (20, [Some(true), None, Some(true), None, Some(true)]),
        (40, [Some(true); 5]),
    ] {
        apply(&mut c, vec![insert(ROOT_ID, page)]);
        c.commit();
        c.drag_tick(session);
        assert_eq!([22, 42, 24, 44, 26].map(|id| c.drag.takes(id)), takes);
    }
}

#[test]
fn a_row_bound_as_it_comes_in_is_asked_once() {
    use PointerType::Mouse;
    let mut c = board();
    send(&mut c, TouchPhase::Start, Mouse, 10.0);
    send(&mut c, TouchPhase::Move, Mouse, 60.0);
    let session = c.drag.session().unwrap();
    // As JS makes a list's cell: it listens, is put in, then is bound.
    let create = |id| Op::Create { id, tag: Tag::View };
    let insert = |parent, child| Op::Insert {
        parent,
        child,
        before: None,
    };
    let mut ops = vec![
        create(14),
        create(12),
        style_op(12, &[("height", StyleValue::Number(100.0))]),
    ];
    ops.extend(listen(12, &DESTINATION));
    ops.extend([insert(14, 12), insert(ROOT_ID, 14)]);
    apply(&mut c, ops);
    let cell = c.key(14).unwrap();
    c.drag_cell_rebound(cell);
    c.commit();
    drag_events(&mut c);
    send(&mut c, TouchPhase::Move, Mouse, 250.0);
    c.drag_tick(session);
    c.drag_tick(session);
    let of_row: Vec<_> = drag_events(&mut c)
        .into_iter()
        .filter(|e| e.0 == 12 && e.1 != EventKind::DragOver)
        .collect();
    assert_eq!(of_row, [(12, EventKind::DragEnter, 0.0)]);
}

#[test]
fn a_release_right_after_a_page_came_in_drops_on_it() {
    use PointerType::Mouse;
    let mut c = board();
    send(&mut c, TouchPhase::Start, Mouse, 10.0);
    send(&mut c, TouchPhase::Move, Mouse, 60.0);
    let mut ops = vec![
        Op::Create {
            id: 12,
            tag: Tag::View,
        },
        style_op(12, &[("height", StyleValue::Number(100.0))]),
    ];
    ops.extend(listen(12, &DESTINATION));
    ops.push(Op::Insert {
        parent: ROOT_ID,
        child: 12,
        before: None,
    });
    apply(&mut c, ops);
    c.commit();
    send(&mut c, TouchPhase::End, Mouse, 250.0);
    assert!(drag_events(&mut c).contains(&(12, EventKind::Drop, 10.0)));
}

#[test]
fn a_drag_of_a_closed_dialog_asks_nothing_in_the_next_one() {
    use PointerType::Mouse;
    for ops in leaves(30) {
        let case = format!("{ops:?}");
        let mut c = core();
        add(&mut c, 30, Tag::Modal, ROOT_ID, &[]);
        add(
            &mut c,
            2,
            Tag::View,
            30,
            &[("height", StyleValue::Number(40.0))],
        );
        apply(
            &mut c,
            vec![Op::SetProp {
                id: 2,
                prop: Prop::DragValue(Some(DragValue::new("bot"))),
            }],
        );
        c.commit();
        send(&mut c, TouchPhase::Start, Mouse, 10.0);
        send(&mut c, TouchPhase::Move, Mouse, 60.0);
        assert!(c.drag.session().is_some());
        // The next dialog may take the key of the one released.
        apply(&mut c, ops);
        add(&mut c, 50, Tag::Modal, ROOT_ID, &[]);
        add(&mut c, 52, Tag::View, 50, &[]);
        apply(&mut c, listen(52, &DESTINATION));
        assert_ne!(c.drag.takes(52), Some(true), "{case}");
    }
}

#[test]
fn destinations_asked_together_are_each_asked_in_their_own_window_or_dialog() {
    use PointerType::Mouse;
    let mut c = core();
    for dialog in [30, 60] {
        add(&mut c, dialog, Tag::Modal, ROOT_ID, &[]);
    }
    // A popup of the first dialog, and a view of the window.
    add(&mut c, 40, Tag::Overlay, 30, &[]);
    add(&mut c, 80, Tag::View, ROOT_ID, &[]);
    let source = [("height", StyleValue::Number(40.0))];
    add(&mut c, 2, Tag::View, 30, &source);
    let drag_value = Prop::DragValue(Some(DragValue::new("bot")));
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 2,
            prop: drag_value,
        }],
    );
    // Two in each, so that one follows another of its own and of others'.
    let mut destinations = Vec::new();
    for (parent, takes) in [(30, true), (60, false), (40, true), (80, false)] {
        for id in [parent + 2, parent + 4] {
            add(&mut c, id, Tag::View, parent, &[]);
            apply(&mut c, listen(id, &DESTINATION));
            destinations.push((id, takes));
        }
    }
    c.commit();
    send(&mut c, TouchPhase::Start, Mouse, 10.0);
    send(&mut c, TouchPhase::Move, Mouse, 60.0);
    for (id, takes) in destinations {
        assert_eq!(c.drag.takes(id), Some(takes), "{id}");
    }
}

#[test]
fn a_destination_that_listens_by_another_name_is_asked_as_it_comes_in() {
    use PointerType::Mouse;
    let mut c = board();
    // As a Rust component whose view's root is another component: the
    // listeners given to that one are its alias's.
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 12,
                tag: Tag::View,
            },
            style_op(12, &[("height", StyleValue::Number(100.0))]),
        ],
    );
    c.alias(90, 12).unwrap();
    let asked = CanDrop::new(|v: &DragValue| v.downcast_ref::<&str>() == Some(&"bot"));
    apply(&mut c, listen(90, &DESTINATION));
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 90,
            prop: Prop::CanDrop(Some(asked)),
        }],
    );
    send(&mut c, TouchPhase::Start, Mouse, 10.0);
    send(&mut c, TouchPhase::Move, Mouse, 60.0);
    assert_eq!(c.drag.takes(12), None);
    apply(
        &mut c,
        vec![Op::Insert {
            parent: ROOT_ID,
            child: 12,
            before: None,
        }],
    );
    c.commit();
    let session = c.drag.session().unwrap();
    c.drag_tick(session);
    assert_eq!(c.drag.takes(12), Some(true));
}

#[test]
fn a_popup_of_the_dialog_a_drag_is_in_is_asked_before_it_shows() {
    use PointerType::Mouse;
    // The dialog the popup goes in, or the surface beside it.
    for (parent, takes) in [(30, true), (ROOT_ID, false)] {
        let mut c = core();
        add(&mut c, 30, Tag::Modal, ROOT_ID, &[]);
        add(
            &mut c,
            2,
            Tag::View,
            30,
            &[("height", StyleValue::Number(40.0))],
        );
        add(&mut c, 4, Tag::View, 30, &[]);
        apply(
            &mut c,
            vec![Op::SetProp {
                id: 2,
                prop: Prop::DragValue(Some(DragValue::new("bot"))),
            }],
        );
        c.commit();
        send(&mut c, TouchPhase::Start, Mouse, 10.0);
        send(&mut c, TouchPhase::Move, Mouse, 60.0);
        // A destination in a popup, then another asked in the same batch,
        // before the popup has a host.
        let insert = |parent, child| Op::Insert {
            parent,
            child,
            before: None,
        };
        let create = |id, tag| Op::Create { id, tag };
        let mut ops = vec![create(40, Tag::Overlay), create(42, Tag::View)];
        ops.extend(listen(42, &DESTINATION));
        ops.extend([insert(40, 42), insert(parent, 40)]);
        ops.extend(listen(4, &DESTINATION));
        apply(&mut c, ops);
        c.commit();
        let session = c.drag.session().unwrap();
        c.drag_tick(session);
        assert_eq!(c.drag.takes(42), Some(takes), "in {parent}");
    }
}

#[test]
fn a_destination_moved_out_of_a_closed_dialog_is_asked_whenever_that_is_released() {
    use PointerType::Mouse;
    for ops in leaves(30) {
        let case = format!("{ops:?}");
        let mut c = board();
        add(&mut c, 30, Tag::Modal, ROOT_ID, &[]);
        add(&mut c, 32, Tag::View, 30, &[]);
        apply(&mut c, listen(32, &DESTINATION));
        c.commit();
        apply(&mut c, ops);
        c.commit();
        send(&mut c, TouchPhase::Start, Mouse, 10.0);
        send(&mut c, TouchPhase::Move, Mouse, 60.0);
        assert_eq!(c.drag.takes(32), None, "{case}");
        apply(
            &mut c,
            vec![Op::Insert {
                parent: ROOT_ID,
                child: 32,
                before: None,
            }],
        );
        c.commit();
        let session = c.drag.session().unwrap();
        c.drag_tick(session);
        assert_eq!(c.drag.takes(32), Some(true), "{case}");
    }
}

#[test]
fn the_scroll_view_of_a_page_as_large_as_the_one_it_replaces_is_stepped() {
    let mut c = scroll_around_view(0.0, 30.0);
    hold(&mut c, 6, (10.0, 30.0));
    c.component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch(TouchPhase::Move, PointerType::Mouse, 10.0, 296.0, &[6]),
    );
    assert_eq!(c.auto_scroll().map(|(id, _)| id), Some(2));
    apply(&mut c, [6, 4, 2].map(|id| Op::Release { id }).into());
    for (id, tag, parent, height) in [
        (20, Tag::Scroll, ROOT_ID, 300.0),
        (22, Tag::View, 20, 1000.0),
        (24, Tag::View, 22, 30.0),
    ] {
        add(
            &mut c,
            id,
            tag,
            parent,
            &[("height", StyleValue::Number(height))],
        );
    }
    c.commit();
    let session = c.drag.session().unwrap();
    c.drag_tick(session);
    assert_eq!(c.auto_scroll().map(|(id, _)| id), Some(20));
}

#[test]
fn a_drag_ends_as_the_dialog_it_started_in_goes() {
    use StyleValue::Number;
    for next in ["tick", "move", "release"] {
        for ops in leaves(30) {
            let mut c = core();
            add(&mut c, 30, Tag::Modal, ROOT_ID, &[]);
            add(&mut c, 2, Tag::View, 30, &[("height", Number(40.0))]);
            add(&mut c, 4, Tag::View, 30, &[("height", Number(100.0))]);
            let mut wanted = listen(4, &DESTINATION);
            wanted.push(Op::SetProp {
                id: 2,
                prop: Prop::DragValue(Some(DragValue::new("bot"))),
            });
            apply(&mut c, wanted);
            c.commit();
            send(&mut c, TouchPhase::Start, PointerType::Mouse, 10.0);
            send(&mut c, TouchPhase::Move, PointerType::Mouse, 60.0);
            assert_eq!(drag_events(&mut c)[0], (4, EventKind::DragEnter, 0.0));
            apply(&mut c, ops);
            c.commit();
            match next {
                "tick" => {
                    let session = c.drag.session().expect("until it looks again");
                    c.drag_tick(session);
                }
                "move" => send(&mut c, TouchPhase::Move, PointerType::Mouse, 70.0),
                _ => send(&mut c, TouchPhase::End, PointerType::Mouse, 60.0),
            }
            assert!(c.drag.session().is_none());
            assert!(c.drag.escape_window().is_none());
            assert!(drag_events(&mut c).is_empty());
        }
    }
}

#[test]
fn the_preview_shows_at_the_pointer_only_while_it_drags() {
    use StyleValue::Number;
    let mut c = board();
    use PointerType::Mouse;
    // JS's element (10), held by an overlay the core makes inside 2.
    add(&mut c, 10, Tag::View, ROOT_ID, &[("height", Number(20.0))]);
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: ROOT_ID,
                child: 10,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::DragPreview(Some(10)),
            },
        ],
    );
    c.commit();
    assert!(!c.drag_preview_shown(2), "hidden until it drags");
    send(&mut c, TouchPhase::Start, Mouse, 10.0);
    send(&mut c, TouchPhase::Move, Mouse, 60.0);
    c.commit();
    assert!(c.drag_preview_shown(2), "shown while it drags");
    let shown = c.measure(10).expect("laid out while it drags");
    assert_eq!(shown.page, point(px(10.0), px(60.0)));
    send(&mut c, TouchPhase::Move, Mouse, 90.0);
    c.commit();
    assert_eq!(c.measure(10).unwrap().page, point(px(10.0), px(90.0)));
    send(&mut c, TouchPhase::End, Mouse, 90.0);
    c.commit();
    assert!(!c.drag_preview_shown(2), "hidden once it ends");
}

#[test]
fn a_held_drag_steps_the_scroll_view_near_whose_edge_it_is() {
    // A scroll view (2) 300 high over 1000 of content (4), holding a
    // source (6) at 20.
    let mut c = scroll_around_view(0.0, 30.0);
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 6,
            prop: Prop::DragValue(Some(DragValue::default())),
        }],
    );
    c.commit();
    let step = |c: &mut Core<FakeEngine>, y: f32| {
        c.component_event(
            ROOT_ID,
            EventKind::Touch,
            &touch(
                TouchPhase::Move,
                PointerType::Mouse,
                10.0,
                y,
                &[6, 2, ROOT_ID],
            ),
        );
        let session = c.drag.session().unwrap();
        c.drag_tick(session);
        c.commit().and_then(|batch| {
            batch.items.iter().find_map(|item| match item {
                MountItem::Command {
                    id: 2,
                    command: Command::ScrollTo { y, animated, .. },
                } => {
                    assert!(!animated);
                    Some(y.0)
                }
                _ => None,
            })
        })
    };
    c.component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch(
            TouchPhase::Start,
            PointerType::Mouse,
            10.0,
            30.0,
            &[6, 2, ROOT_ID],
        ),
    );
    // Mid viewport: none; at the top edge of the start: none.
    assert_eq!(step(&mut c, 150.0), None);
    assert_eq!(step(&mut c, 2.0), None);
    let first = step(&mut c, 296.0).expect("a step down");
    assert!(first > 0.0 && first <= 64.0, "{first}");
    c.set_scroll_offset(2, point(px(0.0), px(100.0)), u32::MAX);
    // Outside the viewport: none; farther in the edge zone: a longer step.
    assert_eq!(step(&mut c, 340.0), None);
    assert!(step(&mut c, 299.0).unwrap() - 100.0 > first);
    // At the end: none; back up near the top edge.
    c.set_scroll_offset(2, point(px(0.0), px(700.0)), u32::MAX);
    assert_eq!(step(&mut c, 296.0), None);
    assert!(step(&mut c, 4.0).unwrap() < 700.0);
}

/// A list of 12 rows of 100 in 300, along the page and laid out in
/// `direction`, or down it (`None`), with `inset` before its rows, at
/// `offset`: how far a drag held at `at` along it steps it on `os`.
fn list_step(
    (os, idiom): (crate::platform::Os, crate::platform::Idiom),
    direction: Option<&'static str>,
    inset: f32,
    offset: f32,
    at: f32,
) -> Option<f32> {
    use StyleValue::{Number, Str};
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os,
        idiom,
        ..crate::element::Environment::default()
    });
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    let style = [
        ("height", Number(300.0)),
        ("width", Number(300.0)),
        ("direction", Str(direction.unwrap_or("ltr"))),
    ];
    add(&mut c, 4, Tag::List, ROOT_ID, &style);
    let along = |v: f32| match direction {
        Some(_) => (v, 0.0),
        None => (0.0, v),
    };
    let (left, top) = along(inset);
    let inset = crate::EdgeInsets {
        left: px(left),
        top: px(top),
        ..Default::default()
    };
    let set = |id, prop| Op::SetProp { id, prop };
    apply(
        &mut c,
        vec![
            set(2, Prop::DragValue(Some(DragValue::default()))),
            set(4, Prop::Horizontal(direction.is_some())),
            set(4, Prop::Count(12)),
            set(4, Prop::EstimatedItemSize(px(100.0))),
            set(4, Prop::Scroll(crate::ops::ScrollProp::ContentInset(inset))),
        ],
    );
    c.commit();
    let (x, y) = along(offset);
    c.set_scroll_offset(4, point(px(x), px(y)), u32::MAX);
    c.commit();
    let (x, y) = match direction {
        Some(_) => (at, 190.0),
        None => (150.0, 40.0 + at),
    };
    for (phase, x, y) in [(TouchPhase::Start, 10.0, 10.0), (TouchPhase::Move, x, y)] {
        let e = touch(phase, PointerType::Mouse, x, y, &[2, ROOT_ID]);
        c.component_event(ROOT_ID, EventKind::Touch, &e);
    }
    let session = c.drag.session().unwrap();
    c.drag_tick(session);
    let batch = c.commit()?;
    batch.items.iter().find_map(|item| match item {
        MountItem::Command {
            id: 4,
            command: Command::ScrollTo { x, y, .. },
        } => Some(if direction.is_some() { x.0 } else { y.0 } - offset),
        _ => None,
    })
}

/// A right-to-left list starts at its right: a drag held near its left edge
/// scrolls it onward, one near its right edge back. A terminal draws it from
/// the left.
#[test]
fn a_held_drag_steps_a_right_to_left_list_towards_the_edge_it_is_near() {
    use crate::platform::{Idiom, Os};
    let window = (Os::MacOs, Idiom::Desktop);
    let terminal = (Os::MacOs, Idiom::Terminal);
    for (on, direction, onward, back) in [
        (window, None, 296.0, 4.0),
        (window, Some("ltr"), 296.0, 4.0),
        (window, Some("rtl"), 4.0, 296.0),
        (terminal, Some("ltr"), 296.0, 4.0),
        (terminal, Some("rtl"), 296.0, 4.0),
    ] {
        let step = |offset, at| list_step(on, direction, 0.0, offset, at);
        let what = format!("{on:?} {direction:?}");
        let (there, here) = (step(400.0, onward).unwrap(), step(400.0, back).unwrap());
        assert!(there > 0.0 && here == -there, "{what}: {there} {here}");
        assert_eq!(step(400.0, 150.0), None, "{what}");
        // At its start only onward, at its end only back.
        assert!(step(0.0, onward).unwrap() > 0.0, "{what}");
        assert_eq!(step(0.0, back), None, "{what}");
        assert_eq!(step(900.0, onward), None, "{what}");
        assert!(step(900.0, back).unwrap() < 0.0, "{what}");
    }
}

/// `contentInset` keeps room before the first row, which offsets before 0
/// show: a drag held near that edge scrolls back over it and stays there. In a
/// browser offsets start at 0.
#[test]
fn a_held_drag_steps_a_list_back_over_the_room_before_it() {
    use crate::platform::{Idiom, Os};
    for (direction, back) in [(None, 4.0), (Some("ltr"), 4.0), (Some("rtl"), 296.0)] {
        let step = |offset| {
            let on = (Os::MacOs, Idiom::Desktop);
            list_step(on, direction, 40.0, offset, back)
        };
        let on = (Os::Android, Idiom::Phone);
        assert_eq!(list_step(on, direction, 40.0, -35.0, back), Some(-5.0));
        assert_eq!(step(-40.0), None, "{direction:?}");
        assert_eq!(step(-35.0), Some(-5.0), "{direction:?}");
        assert!(step(0.0).unwrap() < 0.0, "{direction:?}");
        // Past the range at either end, as under a navigation bar on iOS: not
        // back into it, away from the edge.
        assert_eq!(step(-100.0), None, "{direction:?}");
        let ahead = list_step(
            (Os::Ios, Idiom::Phone),
            direction,
            40.0,
            950.0,
            300.0 - back,
        );
        assert_eq!(ahead, None, "{direction:?}");
        let on = (Os::Web, Idiom::Desktop);
        assert_eq!(list_step(on, direction, 40.0, 0.0, back), None);
    }
}

/// A list in its parent's viewport has no offset of its own, so no room of a
/// `contentInset` to go back over: the view around it scrolls.
#[test]
fn a_held_drag_steps_the_view_around_a_list_in_its_viewport() {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(
        &mut c,
        4,
        Tag::Scroll,
        ROOT_ID,
        &at(0.0, 40.0, 300.0, 300.0),
    );
    add(&mut c, 6, Tag::List, 4, &[]);
    let set = |id, prop| Op::SetProp { id, prop };
    let inset = crate::EdgeInsets {
        top: px(40.0),
        ..Default::default()
    };
    apply(
        &mut c,
        vec![
            set(2, Prop::DragValue(Some(DragValue::default()))),
            set(6, Prop::ListViewport(crate::ListViewport::Parent)),
            set(6, Prop::Count(12)),
            set(6, Prop::EstimatedItemSize(px(100.0))),
            set(6, Prop::Scroll(crate::ops::ScrollProp::ContentInset(inset))),
        ],
    );
    c.commit();
    c.commit();
    hold(&mut c, 2, (10.0, 44.0));
    // At the start of both: nothing to go back to.
    assert!(c.auto_scroll().is_none());
    hold(&mut c, 2, (10.0, 336.0));
    assert_eq!(c.auto_scroll().map(|(id, _)| id), Some(4));
}

#[test]
fn auto_scroll_picks_inner_scroll_view_even_when_an_unrelated_scroll_overlaps() {
    use StyleValue::{Number, Str};
    let mut c = core();
    // Created in slab order: outer (2), unrelated overlapping overlay (6),
    // then inner (10) nested inside outer. A partial-order comparator that
    // returns Equal for unrelated pairs leaves `[2, 6, 10]` unsorted on small
    // slices, scrolling outer instead of inner.
    add(
        &mut c,
        2,
        Tag::Scroll,
        ROOT_ID,
        &[("height", Number(300.0))],
    );
    add(&mut c, 4, Tag::View, 2, &[("height", Number(1000.0))]);
    add(
        &mut c,
        6,
        Tag::Scroll,
        ROOT_ID,
        &[
            ("position", Str("absolute")),
            ("top", Number(0.0)),
            ("left", Number(0.0)),
            ("width", Number(300.0)),
            ("height", Number(300.0)),
        ],
    );
    add(&mut c, 8, Tag::View, 6, &[("height", Number(300.0))]);
    add(&mut c, 10, Tag::Scroll, 4, &[("height", Number(300.0))]);
    add(&mut c, 12, Tag::View, 10, &[("height", Number(1000.0))]);
    add(&mut c, 14, Tag::View, 12, &[("height", Number(30.0))]);
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 14,
            prop: Prop::DragValue(Some(DragValue::default())),
        }],
    );
    c.commit();

    let path = &[14, 12, 10, 4, 2, ROOT_ID];
    c.component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch(TouchPhase::Start, PointerType::Mouse, 10.0, 15.0, path),
    );
    c.component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch(TouchPhase::Move, PointerType::Mouse, 10.0, 296.0, path),
    );
    let session = c.drag.session().expect("a drag");
    let tick_scroll = |c: &mut Core<FakeEngine>| -> Vec<(NodeId, f32)> {
        c.drag_tick(session);
        c.commit()
            .expect("scroll command")
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Command {
                    id,
                    command: Command::ScrollTo { y, animated, .. },
                } => {
                    assert!(!animated);
                    Some((*id, y.0))
                }
                _ => None,
            })
            .collect()
    };
    let scrolled = tick_scroll(&mut c);
    assert_eq!(scrolled.len(), 1, "{scrolled:?}");
    assert_eq!(
        scrolled[0].0, 10,
        "expected inner scroll view, got {scrolled:?}"
    );
    assert!(scrolled[0].1 > 0.0, "{scrolled:?}");

    // Once inner reaches its end, auto-scroll falls back to its outer ancestor.
    c.set_scroll_offset(10, point(px(0.0), px(700.0)), u32::MAX);
    let scrolled = tick_scroll(&mut c);
    assert_eq!(scrolled.len(), 1, "{scrolled:?}");
    assert_eq!(
        scrolled[0].0, 2,
        "expected outer scroll view fallback, got {scrolled:?}"
    );
    assert!(scrolled[0].1 > 0.0, "{scrolled:?}");
}

#[test]
fn auto_scroll_sorts_many_overlapping_scroll_views_without_panicking() {
    use StyleValue::{Number, Str};
    let mut c = core();
    let mut next_id: NodeId = 2;
    let mut alloc = || {
        let id = next_id;
        next_id += 2;
        id
    };
    let abs_box = [
        ("position", Str("absolute")),
        ("top", Number(0.0)),
        ("left", Number(0.0)),
        ("width", Number(300.0)),
        ("height", Number(300.0)),
    ];

    // Build 30 overlapping scroll views mixing a nested chain and unrelated
    // siblings so the slice exceeds small-sort thresholds and violates strict
    // weak ordering under an `is_ancestor` comparator (causing driftsort to
    // panic before the depth-based fix).
    let mut parent = ROOT_ID;
    let mut deepest = ROOT_ID;
    let mut deepest_content = ROOT_ID;
    for i in 0..30 {
        // Interleave unrelated siblings into a deep nested chain so runs
        // contain both strictly ordered ancestors/descendants and incomparable
        // siblings.
        if i % 3 == 1 {
            let sibling = alloc();
            let sibling_content = alloc();
            add(&mut c, sibling, Tag::Scroll, ROOT_ID, &abs_box);
            add(
                &mut c,
                sibling_content,
                Tag::View,
                sibling,
                &[("height", Number(300.0))],
            );
            continue;
        }
        let scroller = alloc();
        let content = alloc();
        if parent == ROOT_ID {
            add(&mut c, scroller, Tag::Scroll, ROOT_ID, &abs_box);
        } else {
            add(
                &mut c,
                scroller,
                Tag::Scroll,
                parent,
                &[("height", Number(300.0))],
            );
        }
        add(
            &mut c,
            content,
            Tag::View,
            scroller,
            &[("height", Number(1000.0))],
        );
        parent = content;
        deepest = scroller;
        deepest_content = content;
    }

    let source = alloc();
    add(
        &mut c,
        source,
        Tag::View,
        deepest_content,
        &[("height", Number(30.0))],
    );
    apply(
        &mut c,
        vec![Op::SetProp {
            id: source,
            prop: Prop::DragValue(Some(DragValue::default())),
        }],
    );
    c.commit();

    let path = &[source, deepest_content, deepest, ROOT_ID];
    c.component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch(TouchPhase::Start, PointerType::Mouse, 10.0, 15.0, path),
    );
    c.component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch(TouchPhase::Move, PointerType::Mouse, 10.0, 296.0, path),
    );
    let session = c.drag.session().expect("a drag");
    c.drag_tick(session);
    let batch = c.commit().expect("scroll command");
    let scrolled: Vec<(NodeId, f32)> = batch
        .items
        .iter()
        .filter_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::ScrollTo { y, animated, .. },
            } => {
                assert!(!animated);
                Some((*id, y.0))
            }
            _ => None,
        })
        .collect();
    assert_eq!(scrolled.len(), 1, "{scrolled:?}");
    assert_eq!(
        scrolled[0].0, deepest,
        "expected deepest scroll view ({deepest}), got {scrolled:?}"
    );
    assert!(scrolled[0].1 > 0.0, "{scrolled:?}");
}

/// `source` drags from here on, with the pointer at `at`.
fn hold(c: &mut Core<FakeEngine>, source: NodeId, at: (f32, f32)) {
    apply(
        c,
        vec![Op::SetProp {
            id: source,
            prop: Prop::DragValue(Some(DragValue::default())),
        }],
    );
    c.commit();
    let path = [source, ROOT_ID];
    for (phase, x) in [(TouchPhase::Start, at.0 - 10.0), (TouchPhase::Move, at.0)] {
        c.component_event(
            ROOT_ID,
            EventKind::Touch,
            &touch(phase, PointerType::Mouse, x, at.1, &path),
        );
    }
}

/// The destination the drag going on is over with the pointer at `(x, y)`,
/// and where the pointer is in it.
fn over(c: &mut Core<FakeEngine>, source: NodeId, x: f32, y: f32) -> Option<(NodeId, f32, f32)> {
    // Off everything first, so the way in is always told.
    for (x, y) in [(-1000.0, -1000.0), (x, y)] {
        js_events(c);
        c.component_event(
            ROOT_ID,
            EventKind::Touch,
            &touch(
                TouchPhase::Move,
                PointerType::Mouse,
                x,
                y,
                &[source, ROOT_ID],
            ),
        );
    }
    js_events(c)
        .into_iter()
        .find_map(|(id, kind, payload)| match payload {
            EventPayload::Drag(e) if kind == EventKind::DragOver => {
                Some((id, e.position.x.0, e.position.y.0))
            }
            _ => None,
        })
}

/// A source (2) and a view of `tag` and `style` (4) at 100, 100 of 100 by
/// 100 holding a destination (6) at 50, 50 in it of 200 by 200.
fn clipping(tag: Tag, style: &[(&'static str, StyleValue<'static>)]) -> Core<FakeEngine> {
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &at(0.0, 0.0, 20.0, 20.0));
    let mut around = at(100.0, 100.0, 100.0, 100.0).to_vec();
    around.extend_from_slice(style);
    add(&mut c, 4, tag, ROOT_ID, &around);
    add(&mut c, 6, Tag::View, 4, &at(50.0, 50.0, 200.0, 200.0));
    apply(&mut c, listen(6, &DESTINATION));
    hold(&mut c, 2, (15.0, 10.0));
    c
}

#[test]
fn a_destination_takes_a_drag_only_where_the_views_around_it_show_it() {
    use StyleValue::Str;
    // Nothing clips: all of it, past the view it is in too.
    let mut c = clipping(Tag::View, &[]);
    assert_eq!(over(&mut c, 2, 160.0, 160.0), Some((6, 10.0, 10.0)));
    assert_eq!(over(&mut c, 2, 250.0, 160.0), Some((6, 100.0, 10.0)));
    // Clipped at 200: where the pointer is in it is by its whole box.
    let clips: [(Tag, &[(&str, StyleValue<'static>)]); 3] = [
        (Tag::Scroll, &[]),
        (Tag::View, &[("overflow", Str("hidden"))]),
        (Tag::View, &[("clipPath", Str("inset(0px)"))]),
    ];
    for (tag, style) in clips {
        let mut c = clipping(tag, style);
        assert_eq!(over(&mut c, 2, 160.0, 160.0), Some((6, 10.0, 10.0)));
        assert_eq!(over(&mut c, 2, 199.5, 160.0), Some((6, 49.5, 10.0)));
        for (x, y) in [(200.0, 160.0), (250.0, 160.0), (160.0, 200.0)] {
            assert_eq!(over(&mut c, 2, x, y), None, "{tag:?} {style:?} {x} {y}");
        }
        // The release looks again too.
        c.component_event(
            ROOT_ID,
            EventKind::Touch,
            &touch(
                TouchPhase::End,
                PointerType::Mouse,
                250.0,
                160.0,
                &[2, ROOT_ID],
            ),
        );
        assert!(drag_events(&mut c).is_empty());
    }
    // Its own `clipPath` cuts it as it does for a press.
    let mut c = clipping(Tag::View, &[]);
    let mut own = at(50.0, 50.0, 200.0, 200.0).to_vec();
    own.push(("clipPath", Str("inset(0px 150px 0px 0px)")));
    apply(&mut c, vec![style_op(6, &own)]);
    c.commit();
    assert_eq!(over(&mut c, 2, 190.0, 160.0), Some((6, 40.0, 10.0)));
    assert_eq!(over(&mut c, 2, 210.0, 160.0), None);
}

/// A view clips where it is drawn, not where it is laid out: a destination
/// in a panel moved from its place is not refused where it shows.
#[test]
fn a_view_moved_from_its_place_clips_where_it_is_drawn() {
    use StyleValue::{Number, Str};
    // Clips from 140 to 240, the destination in it laid out from 150 to 350.
    for by in ["translateX(40px)", "translateX(40%)"] {
        let mut c = clipping(
            Tag::View,
            &[("overflow", Str("hidden")), ("transform", Str(by))],
        );
        // The destination moves with the clip: it starts at 190, not 150.
        assert_eq!(over(&mut c, 2, 160.0, 160.0), None, "{by}");
        assert_eq!(over(&mut c, 2, 220.0, 160.0), Some((6, 30.0, 10.0)), "{by}");
        assert_eq!(over(&mut c, 2, 245.0, 160.0), None, "{by}");
    }
    // A scale is not worked out: it cuts nothing off.
    let mut c = clipping(
        Tag::View,
        &[("overflow", Str("hidden")), ("transform", Str("scale(2)"))],
    );
    assert_eq!(over(&mut c, 2, 220.0, 160.0).map(|o| o.0), Some(6));

    // A sidebar (6) stuck at the top of the page's scroll view (2), with a
    // list 200 high (8) in it: laid out 500 above, drawn from 0 to 200.
    let mut c = core();
    add(
        &mut c,
        2,
        Tag::Scroll,
        ROOT_ID,
        &[("height", Number(400.0))],
    );
    add(&mut c, 4, Tag::View, 2, &[("height", Number(2000.0))]);
    let sticky = [
        ("position", Str("sticky")),
        ("top", Number(0.0)),
        ("height", Number(300.0)),
    ];
    add(&mut c, 6, Tag::View, 4, &sticky);
    add(&mut c, 8, Tag::Scroll, 6, &[("height", Number(200.0))]);
    add(&mut c, 10, Tag::View, 8, &[("height", Number(1500.0))]);
    add(&mut c, 12, Tag::View, ROOT_ID, &[("height", Number(20.0))]);
    // Unlike 10, this small target is entirely off screen without pinning.
    add(&mut c, 14, Tag::View, 10, &[("height", Number(30.0))]);
    apply(&mut c, listen(10, &DESTINATION));
    apply(&mut c, listen(14, &DESTINATION));
    hold(&mut c, 12, (15.0, 410.0));
    for offset in [0.0, 500.0] {
        c.set_scroll_offset(2, point(px(0.0), px(offset)), u32::MAX);
        assert_eq!(over(&mut c, 12, 15.0, 15.0), Some((14, 15.0, 15.0)));
        assert_eq!(over(&mut c, 12, 15.0, 100.0), Some((10, 15.0, 100.0)));
        assert_eq!(over(&mut c, 12, 15.0, 250.0), None, "{offset}");
    }
}

#[test]
fn a_drag_reaches_a_destination_translated_past_its_layout_box() {
    use StyleValue::Str;
    let mut c = clipping(
        Tag::View,
        &[
            ("overflow", Str("hidden")),
            ("transform", Str("translateX(-40px)")),
        ],
    );
    // Shown from 110 to 160, laid out from 150. The pointer is ten
    // points inside the visible edge, both on the way in and on release.
    assert_eq!(over(&mut c, 2, 120.0, 160.0), Some((6, 10.0, 10.0)));
    assert_eq!(data(&c, 6), ["drag-over"]);
    let drop = hears(&mut c, TouchPhase::End, 120.0, 160.0);
    assert_eq!(drop.len(), 1);
    assert_eq!((drop[0].0, drop[0].1), (6, EventKind::Drop));
    assert_eq!(drop[0].2.position, point(px(10.0), px(10.0)));
}

#[test]
fn a_clipped_destination_leaves_the_drag_to_the_one_around_or_beside_it() {
    use StyleValue::Number;
    // 8 holds a scroll view (10) whose content reaches past it into the
    // rest of 8 and over its neighbor (14).
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &at(0.0, 0.0, 20.0, 20.0));
    add(&mut c, 8, Tag::View, ROOT_ID, &at(0.0, 100.0, 100.0, 200.0));
    add(&mut c, 10, Tag::Scroll, 8, &at(0.0, 0.0, 100.0, 100.0));
    add(&mut c, 12, Tag::View, 10, &[("height", Number(400.0))]);
    add(
        &mut c,
        14,
        Tag::View,
        ROOT_ID,
        &at(0.0, 300.0, 200.0, 200.0),
    );
    for id in [8, 12, 14] {
        apply(&mut c, listen(id, &DESTINATION));
    }
    hold(&mut c, 2, (15.0, 10.0));
    assert_eq!(over(&mut c, 2, 50.0, 150.0), Some((12, 50.0, 50.0)));
    assert_eq!(over(&mut c, 2, 50.0, 250.0), Some((8, 50.0, 150.0)));
    assert_eq!(over(&mut c, 2, 50.0, 350.0), Some((14, 50.0, 50.0)));
}

#[test]
fn scrolling_under_a_held_drag_brings_a_destination_in_and_out_of_the_clip() {
    use EventKind::*;
    use StyleValue::Number;
    // A scroll view 300 high; its destination (6) is at 400 to 500, so it
    // shows only once scrolled past 100.
    let mut c = core();
    add(
        &mut c,
        2,
        Tag::Scroll,
        ROOT_ID,
        &[("height", Number(300.0))],
    );
    add(&mut c, 4, Tag::View, 2, &[("height", Number(1000.0))]);
    add(&mut c, 6, Tag::View, 4, &at(0.0, 400.0, 100.0, 100.0));
    add(&mut c, 8, Tag::View, ROOT_ID, &[("height", Number(20.0))]);
    apply(&mut c, listen(6, &DESTINATION));
    // Below the scroll view, over where 6 is laid out.
    hold(&mut c, 8, (15.0, 410.0));
    let session = c.drag.session().unwrap();
    let scrolled = |c: &mut Core<FakeEngine>, y: f32| {
        c.set_scroll_offset(2, point(px(0.0), px(y)), u32::MAX);
        c.drag_tick(session);
        drag_events(c)
    };
    assert!(scrolled(&mut c, 0.0).is_empty());
    let to = |c: &mut Core<FakeEngine>, phase, y| {
        c.component_event(
            ROOT_ID,
            EventKind::Touch,
            &touch(phase, PointerType::Mouse, 15.0, y, &[8, ROOT_ID]),
        );
    };
    to(&mut c, TouchPhase::Move, 150.0);
    assert!(drag_events(&mut c).is_empty());
    assert_eq!(
        scrolled(&mut c, 300.0),
        [(6, DragEnter, 0.0), (6, DragOver, 50.0)]
    );
    assert_eq!(data(&c, 6), ["drag-over"]);
    // Scrolled back out from under the pointer.
    assert_eq!(scrolled(&mut c, 100.0), [(6, DragLeave, 0.0)]);
    assert!(data(&c, 6).is_empty());
    // Over it again, then released where it is laid out but clipped.
    assert_eq!(scrolled(&mut c, 300.0).len(), 2);
    c.set_scroll_offset(2, point(px(0.0), px(0.0)), u32::MAX);
    to(&mut c, TouchPhase::End, 410.0);
    assert_eq!(drag_events(&mut c), [(6, DragLeave, 0.0)]);
}

#[test]
fn a_popup_in_a_scroll_view_is_not_clipped_by_it() {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &at(0.0, 0.0, 20.0, 20.0));
    add(&mut c, 4, Tag::Scroll, ROOT_ID, &at(0.0, 50.0, 100.0, 50.0));
    // `position: fixed`, holding a view that clips and one in it.
    add(
        &mut c,
        6,
        Tag::View,
        4,
        &[
            ("position", StyleValue::Str("fixed")),
            ("left", Number(150.0)),
            ("top", Number(200.0)),
            ("width", Number(100.0)),
            ("height", Number(100.0)),
            ("overflow", StyleValue::Str("hidden")),
        ],
    );
    add(&mut c, 8, Tag::View, 6, &at(50.0, 0.0, 100.0, 50.0));
    apply(&mut c, listen(8, &DESTINATION));
    c.commit();
    hold(&mut c, 2, (15.0, 10.0));
    assert_eq!(over(&mut c, 2, 210.0, 210.0), Some((8, 10.0, 10.0)));
    // Its own clip counts.
    assert_eq!(over(&mut c, 2, 260.0, 210.0), None);
}

#[test]
fn a_destination_and_scroll_edge_moved_into_another_root_stop_taking_a_drag() {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &at(0.0, 0.0, 20.0, 20.0));
    add(
        &mut c,
        4,
        Tag::Scroll,
        ROOT_ID,
        &at(100.0, 100.0, 100.0, 100.0),
    );
    add(
        &mut c,
        6,
        Tag::View,
        4,
        &[("width", Number(100.0)), ("height", Number(1000.0))],
    );
    apply(&mut c, listen(6, &DESTINATION));
    hold(&mut c, 2, (15.0, 10.0));
    assert_eq!(over(&mut c, 2, 150.0, 196.0), Some((6, 50.0, 96.0)));
    assert_eq!(c.auto_scroll().map(|(id, _)| id), Some(4));
    let boxes = [4, 6].map(|id| c.shown(c.key(id).unwrap()).unwrap());
    let session = c.drag.session().unwrap();

    // Same boxes and same drag, but the pointer is outside this modal's page.
    add(&mut c, 8, Tag::Modal, ROOT_ID, &[]);
    apply(
        &mut c,
        vec![Op::Insert {
            parent: 8,
            child: 4,
            before: None,
        }],
    );
    c.commit();
    assert_eq!([4, 6].map(|id| c.shown(c.key(id).unwrap()).unwrap()), boxes);
    assert_eq!(over(&mut c, 2, 150.0, 196.0), None);
    assert_eq!(c.drag.session(), Some(session));
    assert_eq!(c.auto_scroll(), None);
}

#[test]
fn a_clipped_scroll_view_does_not_step_where_it_does_not_show() {
    use StyleValue::Number;
    // An outer scroll view (4) 200 high; the one in it (8) is laid out from
    // 100 to 400, so its bottom edge is out of sight at 400.
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &at(300.0, 0.0, 20.0, 20.0));
    add(
        &mut c,
        4,
        Tag::Scroll,
        ROOT_ID,
        &[("height", Number(200.0))],
    );
    add(&mut c, 6, Tag::View, 4, &[("height", Number(400.0))]);
    add(&mut c, 8, Tag::Scroll, 6, &at(0.0, 100.0, 100.0, 300.0));
    add(&mut c, 10, Tag::View, 8, &[("height", Number(1000.0))]);
    hold(&mut c, 2, (15.0, 396.0));
    assert_eq!(c.auto_scroll(), None);
    // Shown whole, it steps there.
    apply(&mut c, vec![style_op(4, &[("height", Number(400.0))])]);
    c.commit();
    assert_eq!(c.auto_scroll().map(|(id, _)| id), Some(8));
}

/// A source (2) above a scroll view (4) at 0, 40, 300 by 300 and zoomed to
/// `zoom`, holding a destination (6) laid out at 20, 10, 40 by 20.
fn zoomed(zoom: f32) -> Core<FakeEngine> {
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &at(400.0, 0.0, 20.0, 20.0));
    add(
        &mut c,
        4,
        Tag::Scroll,
        ROOT_ID,
        &at(0.0, 40.0, 300.0, 300.0),
    );
    add(&mut c, 6, Tag::View, 4, &at(20.0, 10.0, 40.0, 20.0));
    apply(&mut c, listen(6, &DESTINATION));
    c.commit();
    c.set_zoom(4, zoom);
    hold(&mut c, 2, (415.0, 10.0));
    c
}

/// Moves (or lifts) the pointer of a drag of source 2 to `(x, y)`: what the
/// destinations hear.
fn hears(
    c: &mut Core<FakeEngine>,
    phase: TouchPhase,
    x: f32,
    y: f32,
) -> Vec<(NodeId, EventKind, crate::DragEvent)> {
    js_events(c);
    let path = [2, ROOT_ID];
    c.component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch(phase, PointerType::Mouse, x, y, &path),
    );
    js_events(c)
        .into_iter()
        .filter_map(|(id, kind, payload)| match payload {
            EventPayload::Drag(e) => Some((id, kind, *e)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_destination_in_a_zoomed_scroll_view_takes_a_drag_where_it_shows() {
    use EventKind::*;
    for zoom in [0.5, 1.0, 2.0] {
        let mut c = zoomed(zoom);
        // Where 6 shows: every side, half a point in and half a point out.
        let (left, top) = (20.0 * zoom, 40.0 + 10.0 * zoom);
        let (right, bottom) = (left + 40.0 * zoom, top + 20.0 * zoom);
        let (x, y) = ((left + right) / 2.0, (top + bottom) / 2.0);
        for (inside, outside) in [
            ((left + 0.5, y), (left - 0.5, y)),
            ((right - 0.5, y), (right + 0.5, y)),
            ((x, top + 0.5), (x, top - 0.5)),
            ((x, bottom - 0.5), (x, bottom + 0.5)),
        ] {
            let what = format!("zoom {zoom}, {inside:?} and {outside:?}");
            // In: told where the pointer is in it, in its own points.
            let heard = hears(&mut c, TouchPhase::Move, inside.0, inside.1);
            let kinds: Vec<_> = heard.iter().map(|(id, kind, _)| (*id, *kind)).collect();
            assert_eq!(kinds, [(6, DragEnter), (6, DragOver)], "{what}");
            let e = &heard[1].2;
            let own = point(px((inside.0 - left) / zoom), px((inside.1 - top) / zoom));
            assert_eq!(
                (e.position, e.size),
                (own, crate::geometry::size(px(40.0), px(20.0))),
                "{what}"
            );
            assert_eq!(data(&c, 6), ["drag-over"], "{what}");
            // Out.
            let heard = hears(&mut c, TouchPhase::Move, outside.0, outside.1);
            let kinds: Vec<_> = heard.iter().map(|(id, kind, _)| (*id, *kind)).collect();
            assert_eq!(kinds, [(6, DragLeave)], "{what}");
            assert!(data(&c, 6).is_empty(), "{what}");
        }
        // The drop says the same place, three quarters down.
        let heard = hears(&mut c, TouchPhase::End, x, top + 15.0 * zoom);
        let drop = heard.iter().find(|(_, kind, _)| *kind == Drop);
        let (id, _, e) = drop.unwrap_or_else(|| panic!("zoom {zoom}: a drop"));
        assert_eq!(*id, 6);
        assert_eq!(e.position, point(px(20.0), px(15.0)), "zoom {zoom}");
        assert_eq!(e.size, crate::geometry::size(px(40.0), px(20.0)));
        // Released below it: no drop.
        let mut c = zoomed(zoom);
        hears(&mut c, TouchPhase::Move, x, y);
        let heard = hears(&mut c, TouchPhase::End, x, bottom + 0.5);
        assert!(
            heard.iter().all(|(_, kind, _)| *kind != Drop),
            "zoom {zoom}"
        );
    }
}

#[test]
fn a_destination_takes_a_drag_where_the_zooms_around_it_show_it() {
    // A scroll view (8) in the zoomed one (4) with a zoom of its own; its
    // destination (10) is laid out at 10, 10, 20 by 20.
    for (outer, inner, right) in [(2.0, 2.0, 180.0), (2.0, 0.5, 90.0), (0.5, 2.0, 45.0)] {
        let mut c = zoomed(outer);
        add(&mut c, 8, Tag::Scroll, 4, &at(30.0, 30.0, 100.0, 100.0));
        add(&mut c, 10, Tag::View, 8, &at(10.0, 10.0, 20.0, 20.0));
        apply(&mut c, listen(10, &DESTINATION));
        c.commit();
        c.set_zoom(8, inner);
        let zoom = outer * inner;
        let left = 30.0 * outer + 10.0 * zoom;
        assert_eq!(left + 20.0 * zoom, right);
        let y = 40.0 + 30.0 * outer + 20.0 * zoom;
        let got = over(&mut c, 2, right - 1.0, y);
        assert_eq!(got, Some((10, 20.0 - 1.0 / zoom, 10.0)), "{outer}, {inner}");
        assert_eq!(over(&mut c, 2, right + 1.0, y), None, "{outer}, {inner}");
        assert_eq!(over(&mut c, 2, left - 1.0, y), None, "{outer}, {inner}");
    }
}

#[test]
fn a_clipped_destination_in_a_zoomed_scroll_view_takes_a_drag_only_where_it_shows() {
    use EventKind::*;
    use StyleValue::Str;
    let size = crate::geometry::size(px(100.0), px(100.0));
    for zoom in [0.5, 2.0] {
        // 10, 100 by 100, shows only its left 40 and its top 30: cut off by
        // the scroll view's own edges, then by a view in it.
        for by_scroll in [true, false] {
            let mut c = zoomed(zoom);
            let (left, top) = if by_scroll {
                let (left, top) = (300.0 / zoom - 40.0, 300.0 / zoom - 30.0);
                add(&mut c, 10, Tag::View, 4, &at(left, top, 100.0, 100.0));
                (left, top)
            } else {
                let mut around = at(30.0, 60.0, 50.0, 50.0).to_vec();
                around.push(("overflow", Str("hidden")));
                add(&mut c, 8, Tag::View, 4, &around);
                add(&mut c, 10, Tag::View, 8, &at(10.0, 20.0, 100.0, 100.0));
                (40.0, 80.0)
            };
            apply(&mut c, listen(10, &DESTINATION));
            c.commit();
            // The pointer at `x`, `y` of the destination, in its own points.
            let to = |c: &mut Core<FakeEngine>, phase, x: f32, y: f32| {
                hears(c, phase, (left + x) * zoom, 40.0 + (top + y) * zoom)
            };
            for (x, y) in [(1.0, 1.0), (39.0, 1.0), (1.0, 29.0), (39.0, 29.0)] {
                let what = format!("zoom {zoom}, by the scroll view {by_scroll}, {x}, {y}");
                let heard = to(&mut c, TouchPhase::Move, x, y);
                let over = heard.iter().find(|(_, kind, _)| *kind == DragOver);
                let (id, _, e) = over.unwrap_or_else(|| panic!("{what}: over it"));
                assert_eq!(
                    (*id, e.position, e.size),
                    (10, point(px(x), px(y)), size),
                    "{what}"
                );
            }
            // Cut off there, though still in its box.
            for (x, y) in [(41.0, 1.0), (1.0, 31.0), (41.0, 31.0), (99.0, 99.0)] {
                let what = format!("zoom {zoom}, by the scroll view {by_scroll}, {x}, {y}");
                to(&mut c, TouchPhase::Move, 20.0, 15.0);
                let heard = to(&mut c, TouchPhase::Move, x, y);
                let kinds: Vec<_> = heard.iter().map(|(id, kind, _)| (*id, *kind)).collect();
                assert_eq!(kinds, [(10, DragLeave)], "{what}");
            }
            // Released on the part that shows.
            let heard = to(&mut c, TouchPhase::End, 39.0, 29.0);
            let drop = heard.iter().find(|(_, kind, _)| *kind == Drop);
            let (_, _, e) = drop.unwrap_or_else(|| panic!("zoom {zoom}: a drop"));
            assert_eq!((e.position, e.size), (point(px(39.0), px(29.0)), size));
        }
    }
}

#[test]
fn of_two_destinations_the_one_that_shows_smaller_gets_the_drag() {
    // 8 lies over 6 with more points, and shows smaller: 6 is zoomed.
    let mut c = zoomed(3.0);
    add(&mut c, 8, Tag::View, ROOT_ID, &at(60.0, 70.0, 60.0, 30.0));
    apply(&mut c, listen(8, &DESTINATION));
    c.commit();
    assert_eq!(over(&mut c, 2, 90.0, 85.0), Some((8, 30.0, 15.0)));
    assert_eq!(over(&mut c, 2, 90.0, 115.0), Some((6, 10.0, 15.0)));
}

#[test]
fn zooming_under_a_held_drag_brings_a_destination_to_it_and_away() {
    use EventKind::*;
    let mut c = zoomed(1.0);
    let session = c.drag.session().unwrap();
    // Right of 6 as laid out, on it at 2.
    assert!(hears(&mut c, TouchPhase::Move, 80.0, 90.0).is_empty());
    let zoom = |c: &mut Core<FakeEngine>, zoom: f32| {
        c.set_zoom(4, zoom);
        c.drag_tick(session);
        drag_events(c)
    };
    assert_eq!(
        zoom(&mut c, 2.0),
        [(6, DragEnter, 0.0), (6, DragOver, 15.0)]
    );
    // The pointer rests; the place in it changed.
    assert_eq!(zoom(&mut c, 2.5), [(6, DragOver, 10.0)]);
    assert_eq!(zoom(&mut c, 2.5), []);
    assert_eq!(zoom(&mut c, 1.0), [(6, DragLeave, 0.0)]);
    // Released where it showed at 2.
    let heard = hears(&mut c, TouchPhase::End, 80.0, 90.0);
    assert!(heard.is_empty(), "{heard:?}");
}

#[test]
fn a_held_drag_notices_a_frame_change_without_a_page_measurement() {
    let mut c = zoomed(1.0);
    let session = c.drag.session().unwrap();
    assert!(hears(&mut c, TouchPhase::Move, 80.0, 90.0).is_empty());
    c.drag_tick(session);
    assert!(drag_events(&mut c).is_empty());
    // Move 6 under the resting pointer without a scroll or a new commit.
    let key = c.key(6).unwrap();
    let mut frame = c.nodes[key as usize].frame;
    frame.origin.x = px(60.0);
    frame.origin.y = px(40.0);
    c.set_frame(key, frame);
    c.drag_tick(session);
    assert_eq!(
        drag_events(&mut c),
        [
            (6, EventKind::DragEnter, 0.0),
            (6, EventKind::DragOver, 10.0)
        ]
    );
}

#[test]
fn a_held_drag_follows_a_translation_from_its_own_drag_over_style() {
    let mut c = zoomed(2.0);
    let session = c.drag.session().unwrap();
    apply(
        &mut c,
        vec![class_op(6, "data-drag-over:translate-y-[5px]")],
    );
    c.commit();
    assert_eq!(over(&mut c, 2, 80.0, 80.0), Some((6, 20.0, 10.0)));

    // Moving the flag restyles 6 without a scroll, a new frame or a move.
    c.drag_tick(session);
    assert_eq!(drag_events(&mut c), [(6, EventKind::DragOver, 5.0)]);
    c.drag_tick(session);
    assert!(drag_events(&mut c).is_empty());
    let drop = hears(&mut c, TouchPhase::End, 80.0, 80.0);
    assert_eq!(drop.len(), 1);
    assert_eq!((drop[0].0, drop[0].1), (6, EventKind::Drop));
    assert_eq!(drop[0].2.position, point(px(20.0), px(5.0)));
}

#[test]
fn a_drag_shares_a_translated_parent_but_only_one_branch_falls_back_to_layout() {
    use StyleValue::{Number, Str};
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &at(280.0, 0.0, 40.0, 40.0));
    add(&mut c, 4, Tag::Scroll, ROOT_ID, &at(0.0, 0.0, 260.0, 300.0));
    let content = [
        ("height", Number(600.0)),
        ("transform", Str("translateX(40px)")),
    ];
    add(&mut c, 6, Tag::View, 4, &content);
    for (column, x) in [(8, 0.0), (10, 100.0)] {
        let mut style = at(x, 0.0, 100.0, 100.0).to_vec();
        if column == 10 {
            style.push(("transform", Str("scale(2)")));
        }
        add(&mut c, column, Tag::View, 6, &style);
        let row = column + 4;
        add(&mut c, row, Tag::View, column, &at(0.0, 40.0, 40.0, 40.0));
        apply(&mut c, listen(row, &DESTINATION));
    }
    hold(&mut c, 2, (300.0, 20.0));
    for scroll in [0.0, 20.0] {
        c.set_scroll_offset(4, point(px(0.0), px(scroll)), u32::MAX);
        let y = 50.0 - scroll;
        assert_eq!(over(&mut c, 2, 50.0, y), Some((12, 10.0, 10.0)));
        assert_eq!(over(&mut c, 2, 110.0, y), Some((14, 10.0, 10.0)));
        assert_eq!(over(&mut c, 2, 150.0, y), None);
    }
    // Removing the scale makes this branch inherit the translation too.
    apply(&mut c, vec![style_op(10, &at(100.0, 0.0, 100.0, 100.0))]);
    c.commit();
    assert_eq!(over(&mut c, 2, 150.0, 30.0), Some((14, 10.0, 10.0)));
    apply(&mut c, vec![Op::Release { id: 6 }]);
    assert_eq!(over(&mut c, 2, 150.0, 30.0), None);
}

#[test]
fn a_translated_row_hears_which_half_the_drag_is_over_and_drops_on() {
    let mut row = at(20.0, 10.0, 40.0, 40.0).to_vec();
    row.push(("transform", StyleValue::Str("translateY(40px)")));
    for zoom in [0.5, 1.0, 2.0] {
        for y in [10.0, 30.0] {
            let mut c = zoomed(zoom);
            apply(&mut c, vec![style_op(6, &row)]);
            c.commit();
            // The row starts 50 points into the scroll view's content.
            let (x, page_y) = (30.0 * zoom, 40.0 + (50.0 + y) * zoom);
            assert_eq!(over(&mut c, 2, x, page_y), Some((6, 10.0, y)));
            let drop = hears(&mut c, TouchPhase::End, x, page_y);
            assert_eq!(drop.len(), 1);
            let (id, kind, e) = &drop[0];
            assert_eq!((*id, *kind), (6, EventKind::Drop));
            assert_eq!(e.position, point(px(10.0), px(y)));
            assert_eq!(e.position.y.0 > e.size.height.0 / 2.0, y > 20.0);
        }
    }
}

#[test]
fn a_destination_translated_under_zoom_moves_away_before_release() {
    let mut c = zoomed(2.0);
    let frame = at(20.0, 10.0, 40.0, 20.0);
    let mut moved = frame.to_vec();
    moved.push(("transform", StyleValue::Str("translateX(100%)")));
    apply(&mut c, vec![style_op(6, &moved)]);
    c.commit();
    // From 40..120 to 120..200 on screen, still 40 points wide in events.
    assert_eq!(over(&mut c, 2, 80.0, 80.0), None);
    assert_eq!(over(&mut c, 2, 160.0, 80.0), Some((6, 20.0, 10.0)));
    apply(&mut c, vec![style_op(6, &frame)]);
    c.commit();
    let heard = hears(&mut c, TouchPhase::End, 160.0, 80.0);
    assert!(!heard.iter().any(|(_, kind, _)| *kind == EventKind::Drop));
}

#[test]
fn a_scroll_edge_can_move_under_a_resting_drag() {
    let mut c = zoomed(1.0);
    hears(&mut c, TouchPhase::Move, 100.0, 176.0);
    assert!(c.auto_scroll().is_none());
    // A new scroll view ends four points below the pointer.
    add(&mut c, 8, Tag::Scroll, 4, &at(20.0, 60.0, 120.0, 80.0));
    add(
        &mut c,
        10,
        Tag::View,
        8,
        &[("height", StyleValue::Number(1000.0))],
    );
    c.commit();
    assert_eq!(c.auto_scroll().map(|(id, _)| id), Some(8));
    // Its edge scrolls away and back without a pointer move.
    c.set_scroll_offset(4, point(px(0.0), px(40.0)), u32::MAX);
    assert!(c.auto_scroll().is_none());
    c.set_scroll_offset(4, point(px(0.0), px(0.0)), u32::MAX);
    assert_eq!(c.auto_scroll().map(|(id, _)| id), Some(8));

    // A different scroll view takes its place between ticks. There are
    // just as many nodes, but the replacement is near the pointer.
    hears(&mut c, TouchPhase::Move, 100.0, 216.0);
    assert!(c.auto_scroll().is_none());
    let count = c.nodes.len();
    apply(&mut c, vec![Op::Release { id: 10 }, Op::Release { id: 8 }]);
    add(&mut c, 12, Tag::Scroll, 4, &at(20.0, 100.0, 120.0, 80.0));
    add(
        &mut c,
        14,
        Tag::View,
        12,
        &[("height", StyleValue::Number(1000.0))],
    );
    c.commit();
    assert_eq!(c.nodes.len(), count);
    assert_eq!(c.auto_scroll().map(|(id, _)| id), Some(12));
}

#[test]
fn a_translated_scroll_view_steps_at_its_drawn_edge() {
    use StyleValue::{Number, Str};
    let mut c = zoomed(2.0);
    let mut style = at(20.0, 10.0, 60.0, 80.0).to_vec();
    style.push(("transform", Str("translateY(50%)")));
    add(&mut c, 8, Tag::Scroll, 4, &style);
    add(&mut c, 10, Tag::View, 8, &[("height", Number(1000.0))]);
    c.commit();
    // Before translation the bottom was at 40 + 90 * 2, now 40 + 130 * 2.
    hears(&mut c, TouchPhase::Move, 100.0, 212.0);
    assert_eq!(c.auto_scroll(), None);
    hears(&mut c, TouchPhase::Move, 100.0, 292.0);
    assert_eq!(c.auto_scroll().map(|(id, _)| id), Some(8));
}

#[test]
fn a_scroll_view_in_a_zoomed_one_steps_near_its_edge_as_it_shows() {
    use StyleValue::Number;
    for zoom in [0.5, 1.0, 2.0] {
        // 8 is laid out at 100, 10, 60 by 80, over 1000 of content.
        let mut c = zoomed(zoom);
        add(&mut c, 8, Tag::Scroll, 4, &at(100.0, 10.0, 60.0, 80.0));
        add(&mut c, 10, Tag::View, 8, &[("height", Number(1000.0))]);
        c.commit();
        let steps = |c: &mut Core<FakeEngine>, x: f32, y: f32| {
            hears(c, TouchPhase::Move, x * zoom, 40.0 + y * zoom);
            match c.auto_scroll() {
                Some((8, Command::ScrollTo { y, .. })) => Some(y.0),
                other => {
                    assert_eq!(other, None);
                    None
                }
            }
        };
        assert_eq!(steps(&mut c, 130.0, 50.0), None, "{zoom}: its middle");
        // The same place in it steps it as far, whatever the zoom.
        let step = steps(&mut c, 130.0, 86.0).expect("a step");
        let own =
            crate::scroll::edge_speed(px(76.0), px(80.0), crate::scroll::AUTOSCROLL_INNER_ZONE);
        assert_eq!(step, own.0, "{zoom}");
        assert_eq!(steps(&mut c, 130.0, 92.0), None, "{zoom}: below it");
        assert_eq!(steps(&mut c, 162.0, 86.0), None, "{zoom}: beside it");
    }
}

fn add_destinations(
    c: &mut Core<FakeEngine>,
    root: NodeId,
    rows: u32,
    columns: u32,
    wrappers: u32,
    translated: bool,
) {
    let mut ids = (10..).step_by(2);
    for column in 0..columns {
        let mut parent = root;
        if columns > 1 {
            parent = ids.next().unwrap();
            let x = column as f32 * 50.0;
            add(c, parent, Tag::View, root, &at(x, 0.0, 50.0, 480.0));
        }
        for row in 0..rows / columns {
            let mut view = parent;
            for depth in 0..=wrappers {
                let id = ids.next().unwrap();
                let y = if depth == 0 { row as f32 * 40.0 } else { 0.0 };
                add(c, id, Tag::View, view, &at(0.0, y, 50.0, 40.0));
                view = id;
            }
            if translated {
                apply(c, vec![class_op(view, "translate-x-2")]);
            }
            apply(c, listen(view, &DESTINATION));
        }
    }
}

/// Moving within a row can reuse its geometry. Crossing rows changes
/// `data-drag-over`. Neither case scrolls or commits between moves.
#[test]
#[ignore]
fn per_move_cost_of_a_drag_without_scrolling() {
    for (rows, columns, wrappers, translated, crossing) in [
        (2000, 1, 0, false, true),
        (2000, 1, 0, false, false),
        (50, 1, 0, false, false),
        (2000, 1, 0, true, false),
        (3, 1, 4, false, false),
        (200, 5, 0, false, false),
        (200, 5, 1, false, true),
        (1000, 1, 2, false, true),
        (1000, 1, 2, false, false),
    ] {
        let mut c = core();
        add(&mut c, 2, Tag::View, ROOT_ID, &at(280.0, 0.0, 40.0, 40.0));
        add_destinations(&mut c, ROOT_ID, rows, columns, wrappers, translated);
        hold(&mut c, 2, (300.0, 20.0));
        let ys = [20.0, if crossing { 60.0 } else { 21.0 }];
        let hit = ys.map(|y| {
            hears(&mut c, TouchPhase::Move, 20.0, y)
                .into_iter()
                .find(|e| e.1 == EventKind::DragOver)
                .expect("over a destination")
                .0
        });
        assert_eq!(hit[0] != hit[1], crossing);

        let moves = ys.map(|y| touch(TouchPhase::Move, PointerType::Mouse, 20.0, y, &[2, ROOT_ID]));
        let mut events = Vec::new();
        let mut times = [0.0; 21];
        for time in &mut times {
            let start = std::time::Instant::now();
            for i in 0..32 {
                c.component_event(ROOT_ID, EventKind::Touch, &moves[i % 2]);
                c.take_events(&mut events);
                events.clear();
            }
            *time = start.elapsed().as_secs_f64() * 1e9 / 32.0;
        }
        times.sort_by(f64::total_cmp);
        println!(
            "{rows} rows, {columns} columns, {wrappers} wrappers, translated={translated}, crossing={crossing}: {:.1} ns/move",
            times[times.len() / 2]
        );
    }
}

/// Measure just the first move after a scroll step. Each step invalidates
/// the boxes even though the pointer stays over the same destination.
#[test]
#[ignore]
fn per_move_cost_of_a_drag_after_scrolling() {
    use StyleValue::{Number, Str};
    for style in ["plain", "translated", "sticky"] {
        for (rows, columns, wrappers) in [
            (2000, 1, 0),
            (1000, 1, 1),
            (1000, 1, 2),
            (1000, 1, 3),
            (200, 5, 0),
            (200, 5, 1),
            (12, 3, 3),
            (3, 1, 20),
            (1, 1, 0),
        ] {
            let mut c = core();
            add(&mut c, 2, Tag::View, ROOT_ID, &at(280.0, 0.0, 40.0, 40.0));
            add(&mut c, 4, Tag::Scroll, ROOT_ID, &at(0.0, 0.0, 260.0, 300.0));
            let height = (rows / columns) as f32 * 40.0 + 500.0;
            add(&mut c, 6, Tag::View, 4, &[("height", Number(height))]);
            if style == "sticky" {
                let sticky = [
                    ("position", Str("sticky")),
                    ("top", Number(0.0)),
                    ("height", Number(4.0)),
                ];
                add(&mut c, 8, Tag::View, 6, &sticky);
            }
            add_destinations(&mut c, 6, rows, columns, wrappers, style == "translated");
            hold(&mut c, 2, (300.0, 20.0));
            assert_eq!(c.pinning_scrolls > 0, style == "sticky");
            let hit = over(&mut c, 2, 20.0, 20.0).expect("over a destination");
            let moves = [20.0, 21.0]
                .map(|y| touch(TouchPhase::Move, PointerType::Mouse, 20.0, y, &[2, ROOT_ID]));
            let mut events = Vec::new();
            let mut times = [0.0; 11];
            for time in &mut times {
                let mut elapsed = std::time::Duration::ZERO;
                for i in 0..16 {
                    c.set_scroll_offset(4, point(px(0.0), px(1.0 + (i % 2) as f32)), u32::MAX);
                    let start = std::time::Instant::now();
                    c.component_event(ROOT_ID, EventKind::Touch, &moves[i % 2]);
                    elapsed += start.elapsed();
                    c.take_events(&mut events);
                    events.clear();
                }
                *time = elapsed.as_secs_f64() * 1e9 / 16.0;
            }
            assert_eq!(
                over(&mut c, 2, 20.0, 20.0),
                Some((hit.0, hit.1, hit.2 + 2.0))
            );
            times.sort_by(f64::total_cmp);
            println!(
                "scroll {style}, {rows} rows, {columns} columns, {wrappers} wrappers: {:.1} ns/move",
                times[times.len() / 2]
            );
        }
    }
}

/// What a drag costs per frame on a dense page, against the 8.3 ms frame of
/// a 120 Hz display: a scroll view of `rows` destinations, each a row of
/// four views with a horizontal scroll view of its own, one drag held near
/// the bottom edge. A move resolves the destination under the pointer; a
/// tick also steps the scroll view (`drag.rs`). Run in release:
/// `cargo test -p nsh-core --release --lib per_frame_cost -- --ignored --nocapture`.
#[test]
#[ignore]
fn per_frame_cost_of_a_drag_on_a_dense_page() {
    for (rows, style) in [
        (50, "plain"),
        (2000, "plain"),
        (2000, "sticky"),
        (2000, "translated"),
    ] {
        println!("{style}, {rows} rows");
        drag_on_a_dense_page(rows, style);
    }
}

fn dense_page(rows: u32, wrappers: u32, style: &str) -> Core<FakeEngine> {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(
        &mut c,
        4,
        Tag::Scroll,
        ROOT_ID,
        &[("height", Number(400.0))],
    );
    add(&mut c, 6, Tag::View, 4, &[]);
    let mut ops = vec![Op::SetProp {
        id: 2,
        prop: Prop::DragValue(Some(DragValue::new(1_u32))),
    }];
    let mut next = 8;
    let mut alloc = || {
        let id = next;
        next += 2;
        id
    };
    for row in 0..rows {
        let mut parent = 6;
        for _ in 0..wrappers {
            let id = alloc();
            ops.push(Op::Create { id, tag: Tag::View });
            ops.push(style_op(id, &[("height", Number(40.0))]));
            ops.push(Op::Insert {
                parent,
                child: id,
                before: None,
            });
            parent = id;
        }
        let target = alloc();
        ops.push(Op::Create {
            id: target,
            tag: Tag::View,
        });
        ops.push(style_op(
            target,
            &[
                ("height", Number(40.0)),
                ("flexDirection", StyleValue::Str("row")),
            ],
        ));
        ops.push(Op::Insert {
            parent,
            child: target,
            before: None,
        });
        ops.extend(listen(target, &DESTINATION));
        match style {
            "sticky" if row == 0 => ops.push(class_op(target, "sticky top-0")),
            "translated" => ops.push(class_op(target, "translate-x-2")),
            _ => {}
        }
        if row % 2 == 0 {
            ops.push(Op::SetProp {
                id: target,
                prop: Prop::CanDrop(Some(CanDrop::new(|_: &DragValue| true))),
            });
        }
        let strip = alloc();
        ops.push(Op::Create {
            id: strip,
            tag: Tag::Scroll,
        });
        ops.push(Op::SetProp {
            id: strip,
            prop: Prop::Horizontal(true),
        });
        ops.push(style_op(strip, &[("width", Number(200.0))]));
        ops.push(Op::Insert {
            parent: target,
            child: strip,
            before: None,
        });
        for _ in 0..3 {
            let cell = alloc();
            ops.push(Op::Create {
                id: cell,
                tag: Tag::View,
            });
            ops.push(style_op(
                cell,
                &[("width", Number(100.0)), ("height", Number(30.0))],
            ));
            ops.push(Op::Insert {
                parent: strip,
                child: cell,
                before: None,
            });
        }
    }
    apply(&mut c, ops);
    c.commit();
    c
}

/// Measure a tick with the pointer still, first without movement and then
/// just after a scroll report, before a pointer move can refresh any boxes.
#[test]
#[ignore]
fn per_tick_cost_of_a_drag() {
    for (rows, wrappers, style) in [
        (2000, 0, "plain"),
        (2000, 0, "translated"),
        (2000, 0, "sticky"),
        (50, 0, "plain"),
        (3, 20, "plain"),
    ] {
        let mut c = dense_page(rows, wrappers, style);
        hold(&mut c, 2, (300.0, 10.0));
        let hit = over(&mut c, 2, 150.0, 100.0).expect("over a destination");
        let session = c.drag.session().unwrap();
        assert!(c.auto_scroll().is_none());
        let mut events = Vec::new();
        for scrolling in [false, true] {
            let mut times = [0.0; 11];
            for time in &mut times {
                let mut elapsed = std::time::Duration::ZERO;
                for i in 0..32 {
                    if scrolling {
                        c.set_scroll_offset(4, point(px(0.0), px(1.0 + (i % 2) as f32)), u32::MAX);
                    }
                    let start = std::time::Instant::now();
                    c.drag_tick(session);
                    elapsed += start.elapsed();
                    c.take_events(&mut events);
                    events.clear();
                }
                *time = elapsed.as_secs_f64() * 1e9 / 32.0;
            }
            times.sort_by(f64::total_cmp);
            println!(
                "tick {style}, {rows} rows, {wrappers} wrappers, scrolling={scrolling}: {:.1} ns/tick",
                times[times.len() / 2]
            );
        }
        assert_eq!(
            over(&mut c, 2, 150.0, 100.0),
            Some((hit.0, hit.1, hit.2 + 2.0))
        );
    }
}

fn drag_on_a_dense_page(rows: u32, style: &str) {
    let mut c = dense_page(rows, 0, style);
    let nodes = c.nodes.len();
    let at = |y: f32| {
        touch(
            TouchPhase::Move,
            PointerType::Mouse,
            300.0,
            y,
            &[2, ROOT_ID],
        )
    };
    c.component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch(
            TouchPhase::Start,
            PointerType::Mouse,
            300.0,
            10.0,
            &[2, ROOT_ID],
        ),
    );
    c.component_event(ROOT_ID, EventKind::Touch, &at(100.0));
    let session = c.drag.session().expect("a drag");
    js_events(&mut c);
    let frames = 300;
    let mut moves = Vec::with_capacity(frames);
    let mut ticks = Vec::with_capacity(frames);
    for i in 0..frames {
        // Held 4 points above the scroll view's bottom edge, wiggling.
        let y = 436.0 - (i % 3) as f32;
        let started = std::time::Instant::now();
        c.component_event(ROOT_ID, EventKind::Touch, &at(y));
        moves.push(started.elapsed());
        let started = std::time::Instant::now();
        c.drag_tick(session);
        ticks.push(started.elapsed());
        c.commit();
        // The platform applies the scroll the tick sent.
        let offset = c.nodes[c.key(4).unwrap() as usize]
            .scroll
            .as_ref()
            .and_then(|s| s.target.map(|(_, to)| to));
        if let Some((x, y)) = offset {
            c.set_scroll_offset(4, point(px(x), px(y)), u32::MAX);
        }
        js_events(&mut c);
    }
    let stats = |name: &str, d: &mut Vec<std::time::Duration>| {
        d.sort();
        let us = |x: std::time::Duration| x.as_secs_f64() * 1e6;
        println!(
            "{name}: median {:.1} µs, p95 {:.1} µs, max {:.1} µs",
            us(d[d.len() / 2]),
            us(d[d.len() * 95 / 100]),
            us(d[d.len() - 1])
        );
    };
    println!(
        "{nodes} nodes, {rows} destinations, {} scroll views, {frames} frames",
        rows + 1
    );
    stats("move (resolve)", &mut moves);
    stats("tick (auto-scroll + resolve)", &mut ticks);
    let offset = c.nodes[c.key(4).unwrap() as usize]
        .scroll
        .as_ref()
        .unwrap()
        .offset;
    assert!(offset.1 > 0.0, "it scrolled: {offset:?}");
}

/// A list row dragged with no preview and scrolled out of the window
/// keeps its cell (as the focus does): `dragging` stays on the row being
/// dragged, not on the row another cell would show (#6704).
#[test]
fn a_list_row_dragged_out_of_the_window_keeps_its_cell() {
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::List,
            },
            style_op(2, &[("height", StyleValue::Number(400.0))]),
            Op::SetProp {
                id: 2,
                prop: Prop::EstimatedItemSize(px(40.0)),
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Count(1000),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    c.commit();
    let (mut next_id, mut cells) = (100, Vec::new());
    render_binds(&mut c, &mut next_id, &mut cells, 40.0);
    c.commit();
    let source = cell_showing(&c, 2, 3);
    apply(
        &mut c,
        vec![Op::SetProp {
            id: source,
            prop: Prop::DragValue(Some(DragValue::new(3u32))),
        }],
    );
    c.commit();
    let at = |phase, y| touch(phase, PointerType::Mouse, 10.0, y, &[source, 2, ROOT_ID]);
    c.component_event(ROOT_ID, EventKind::Touch, &at(TouchPhase::Start, 130.0));
    c.component_event(ROOT_ID, EventKind::Touch, &at(TouchPhase::Move, 30.0));
    c.commit();
    assert_eq!(data(&c, source), ["dragging"]);

    // Scrolled far down: every other cell is bound to another row.
    c.set_scroll_offset(2, point(px(0.0), px(20_000.0)), u32::MAX);
    c.commit();
    render_binds(&mut c, &mut next_id, &mut cells, 40.0);
    c.commit();
    assert_eq!(cell_showing(&c, 2, 3), source, "the source's cell is kept");
    for &cell in &cells {
        if cell != source {
            assert!(
                data(&c, cell).is_empty(),
                "cell {cell}: {:?}",
                data(&c, cell)
            );
        }
    }
    assert_eq!(data(&c, source), ["dragging"]);

    // Once the drag ends, its cell is free to show another row.
    c.component_event(ROOT_ID, EventKind::Touch, &at(TouchPhase::End, 30.0));
    c.commit();
    assert!(data(&c, source).is_empty());
}
