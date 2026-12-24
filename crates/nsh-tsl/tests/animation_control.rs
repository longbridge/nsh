//! `nsh`'s animations on ts-lite, controlled: a value's own operations, a
//! composite's and a motion's stop and reset, layout animations (and their
//! end), animated values a canvas reads while it draws, and `reduceMotion`
//! following the platform.

use nsh_core::{
    Command, EventKind, EventPayload, Op, Prop,
    animation::{AnimationOp, Finished},
    geometry::{Bounds, point, size},
    platform::Environment,
};

fn take(app: &mut nsh_tsl::App) -> Vec<Op> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops
}

fn animation_ops(ops: &[Op]) -> Vec<AnimationOp> {
    ops.iter()
        .filter_map(|op| match op {
            Op::Animation(a) => Some(a.clone()),
            _ => None,
        })
        .collect()
}

/// The log the fixture shows (its last text).
fn log(ops: &[Op]) -> String {
    ops.iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .next_back()
        .unwrap_or_default()
}

#[test]
fn values_composites_motions_and_layout_animations_are_controlled() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path = format!(
        "{}/tests/fixtures/animation_control.tsx",
        env!("CARGO_MANIFEST_DIR")
    )
    .replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut env = Environment::default();
    let mut app = match nsh_tsl::App::start_with(&path, &source, &[], &env) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let ops = take(&mut app);
    let anim = animation_ops(&ops);
    let AnimationOp::CreateValue { node: v, value } = anim[0] else {
        panic!("{anim:#?}")
    };
    assert_eq!(value, 5.0);
    assert_eq!(
        anim[1..7],
        [
            AnimationOp::Set {
                node: v,
                value: 2.0
            },
            AnimationOp::SetOffset {
                node: v,
                offset: 1.0
            },
            AnimationOp::FlattenOffset { node: v },
            AnimationOp::ExtractOffset { node: v },
            AnimationOp::Stop { node: v },
            AnimationOp::Read {
                node: v,
                request: 2
            },
        ]
    );
    let key = anim
        .iter()
        .find_map(|op| match op {
            AnimationOp::StartComposite {
                animation: 4, key, ..
            } => Some(*key),
            _ => None,
        })
        .expect("the loop started");
    let at = |wanted: &AnimationOp| anim.iter().position(|op| op == wanted);
    let stopped = at(&AnimationOp::StopAnimation { animation: 4 }).expect("the loop stopped");
    let reset = at(&AnimationOp::ResetComposite { key }).expect("the loop reset");
    assert!(stopped < reset);

    // The motion: its nine channels (opacity at 0.5), `shake` played, then
    // each channel stopped and set back at rest.
    let channels: Vec<(u32, f32)> = anim
        .iter()
        .filter_map(|op| match op {
            AnimationOp::CreateValue { node, value } if *node != v => Some((*node, *value)),
            _ => None,
        })
        .collect();
    assert_eq!(channels.len(), 9);
    assert_eq!(channels[0].1, 0.5);
    assert!(
        anim.iter()
            .any(|op| matches!(op, AnimationOp::StartComposite { animation: 6, .. }))
    );
    for (node, _) in &channels {
        assert!(at(&AnimationOp::Stop { node: *node }).is_some());
    }
    let rest: Vec<f32> = anim
        .iter()
        .filter_map(|op| match op {
            AnimationOp::Set { node, value } if channels.iter().any(|c| c.0 == *node) => {
                Some(*value)
            }
            _ => None,
        })
        .collect();
    assert_eq!(rest, [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);

    // Two layout animations: `create(1500, "linear", "scaleXY")`, the spring
    // preset.
    let layouts: Vec<_> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Command {
                command: Command::LayoutAnimation(l),
                ..
            } => Some(*l),
            _ => None,
        })
        .collect();
    assert_eq!(layouts.len(), 2);
    let create = layouts[0].create.expect("create");
    assert_eq!(create.duration_ms, 1500.0);
    assert_eq!(create.property, nsh_core::LayoutProperty::Scale);

    // The canvas reads the value and the color interpolated from it.
    let tint = anim
        .iter()
        .find_map(|op| match op {
            AnimationOp::CreateInterpolate { node, input, .. } if *input == v => Some(*node),
            _ => None,
        })
        .expect("the tint");
    let canvas = ops
        .iter()
        .find_map(|op| match op {
            Op::Create {
                id,
                tag: nsh_core::Tag::Canvas,
            } => Some(*id),
            _ => None,
        })
        .expect("a canvas");
    let frame = Bounds {
        origin: point(nsh_core::Points(0.0), nsh_core::Points(0.0)),
        size: size(nsh_core::Points(10.0), nsh_core::Points(10.0)),
    };
    app.dispatch_event(canvas, EventKind::Layout, &EventPayload::Layout(frame));
    let drawing = take(&mut app)
        .into_iter()
        .find_map(|op| match op {
            Op::Draw { drawing, .. } => Some(drawing),
            _ => None,
        })
        .expect("a drawing");
    assert!(drawing.slots.contains(&v), "{:?}", drawing.slots);
    assert!(drawing.slots.contains(&tint), "{:?}", drawing.slots);

    // The ends: `stop`'s read, the motion interrupted.
    app.animations_finished(&[
        Finished {
            animation: 2,
            finished: true,
            value: Some(3.5),
        },
        Finished::new(6, false),
    ]);
    let shown = log(&take(&mut app));
    assert!(shown.contains("stopped 3.5"), "{shown}");
    assert!(shown.contains("shake false"), "{shown}");
    assert!(shown.contains("reduce false"), "{shown}");
    assert!(!shown.contains("layout done"), "{shown}");

    // The layout animation's end: at the first frame once its 1.5 s
    // passed.
    assert!(app.wants_frame());
    app.run_frame(std::time::Duration::ZERO);
    assert!(!log(&take(&mut app)).contains("layout done"));
    std::thread::sleep(std::time::Duration::from_millis(1600));
    assert!(app.wants_frame());
    app.run_frame(std::time::Duration::ZERO);
    assert!(log(&take(&mut app)).contains("layout done"));
    assert!(!app.wants_frame());

    // The native component's prop: bound to the value, then unbound
    // before it takes a number.
    let progress = |op: &Op| match op {
        Op::SetProp {
            prop: Prop::ComponentPropBinding(name, node),
            ..
        } if &**name == "progress" => Some(format!("bind {node:?}")),
        Op::SetProp {
            prop: Prop::ComponentProp(name, Some(value)),
            ..
        } if &**name == "progress" => Some(format!("value {value}")),
        _ => None,
    };
    let bound: Vec<_> = ops.iter().filter_map(progress).collect();
    assert_eq!(bound, [format!("bind Some({v})")]);
    let press = ops
        .iter()
        .find_map(|op| match op {
            Op::Listen {
                id,
                event: EventKind::Press,
                enabled: true,
            } => Some(*id),
            _ => None,
        })
        .expect("a pressable");
    app.dispatch_event(press, EventKind::Press, &EventPayload::None);
    let changed: Vec<_> = take(&mut app).iter().filter_map(progress).collect();
    assert_eq!(changed, ["bind None", "value 0.5"]);

    // Less motion, asked for by the user.
    env.reduce_motion = true;
    app.set_environment(&env);
    assert!(log(&take(&mut app)).contains("reduce true"));
}
