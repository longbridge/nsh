//! Touches and the gesture responder on nshs (`runtime/rt.ts`): raw
//! touch handlers capture then bubble, a `PanResponder` view becomes the
//! responder once its pan moved far enough, follows the gesture and is
//! released when the finger lifts.

mod common;

use nsh_core::{
    Command, EventKind, EventPayload, NodeId, Op, PointerType, TouchEvent, TouchPhase, TouchPoint,
    geometry::{point, px},
};

fn text(ops: &[Op]) -> Option<String> {
    ops.iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .next_back()
}

fn touch(phase: TouchPhase, x: f32, timestamp: f64, path: &[NodeId]) -> EventPayload {
    EventPayload::Touch(Box::new(TouchEvent {
        phase,
        timestamp,
        points: vec![TouchPoint {
            id: 1,
            target: path[0],
            path: path.to_vec(),
            page: point(px(x), px(5.0)),
            location: point(px(x), px(5.0)),
            changed: true,
            pointer_type: PointerType::Touch,
            pressure: 0.5,
            tilt_x: 0.0,
            tilt_y: 0.0,
            coalesced: Vec::new(),
            eraser: false,
            barrel: false,
        }],
        activated: None,
        modifiers: Default::default(),
    }))
}

#[test]
fn touches_and_pan_responder() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/touch.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_nshs::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let ops = common::take(&mut app);
    let listening: Vec<NodeId> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Listen {
                id,
                event: EventKind::Touch,
                enabled: true,
            } => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(listening.len(), 2, "{ops:#?}");
    // The pan's view is inside the other.
    let (outer, inner) = if ops.iter().any(|op| {
        matches!(op, Op::Insert { parent, child, .. } if *parent == listening[0] && *child == listening[1])
    }) {
        (listening[0], listening[1])
    } else {
        (listening[1], listening[0])
    };
    let path = [inner, outer];
    let mut all = Vec::new();
    let send = |app: &mut nsh_nshs::App, all: &mut Vec<Op>, phase, x, t| {
        app.dispatch_event(inner, EventKind::Touch, &touch(phase, x, t, &path));
        let ops = common::take(app);
        let shown = text(&ops);
        all.extend(ops);
        shown
    };
    send(&mut app, &mut all, TouchPhase::Start, 10.0, 0.0);
    send(&mut app, &mut all, TouchPhase::Move, 12.0, 1.0);
    send(&mut app, &mut all, TouchPhase::Move, 30.0, 2.0);
    // The grant measured the view: the core answers.
    let call = all
        .iter()
        .find_map(|op| match op {
            Op::Command {
                id,
                command: Command::Measure { call },
            } if *id == inner => Some(*call),
            _ => None,
        })
        .expect("a measure");
    app.deliver(nsh_core::element::JsEvent::Reply {
        call,
        result: Ok(Box::new(serde_json::json!({
            "bounds": { "origin": { "x": 3, "y": 0 }, "size": { "width": 50, "height": 20 } },
            "pagePosition": { "x": 7, "y": 0 },
        }))),
    });
    send(&mut app, &mut all, TouchPhase::Move, 40.0, 3.0);
    let last = send(&mut app, &mut all, TouchPhase::End, 40.0, 4.0).expect("a log");
    assert_eq!(
        last.lines().collect::<Vec<_>>(),
        [
            "outer capture",
            "outer start 10 1",
            "grant",
            "move 0",
            "measured 7",
            "move 10",
            "release 10 true"
        ],
        "{all:#?}"
    );
    let commands: Vec<(NodeId, &Command)> = all
        .iter()
        .filter_map(|op| match op {
            Op::Command {
                command: Command::Measure { .. },
                ..
            } => None,
            Op::Command { id, command } => Some((*id, command)),
            _ => None,
        })
        .collect();
    assert!(
        matches!(
            commands.as_slice(),
            [
                // (A move took the touches: the presses in the view end.)
                (ended, Command::EndPresses),
                (i, Command::SetJsResponder { block: true }),
                (1, Command::ClearJsResponder)
            ] if *ended == inner && *i == inner
        ),
        "{commands:?}"
    );
}
