//! `nsh`'s animations on ts-lite (`runtime/animated.ts`): animated values,
//! derived nodes, drivers, composites, keyframes and motions reach the
//! core as animation ops, styles bind them, and the core's reports of
//! their ends settle their promises and callbacks.

use nsh_core::{
    Command, Op, StyleDecl,
    animation::{
        AnimationOp, AnimationProp, Composite, Curve, Driver, EaseMode, Easing, Finished, Output,
    },
    platform::Environment,
};

fn take(app: &mut nsh_tsl::App) -> Vec<Op> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops
}

fn animation_ops(ops: &[Op]) -> Vec<&AnimationOp> {
    ops.iter()
        .filter_map(|op| match op {
            Op::Animation(a) => Some(a),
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

fn start() -> nsh_tsl::App {
    let _ = env_logger::builder().is_test(true).try_init();
    let path = format!(
        "{}/tests/fixtures/animation.tsx",
        env!("CARGO_MANIFEST_DIR")
    )
    .replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    match nsh_tsl::App::start_with(&path, &source, &[], &Environment::default()) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn values_drivers_and_composites_reach_the_core() {
    let mut app = start();
    let ops = take(&mut app);
    let anim = animation_ops(&ops);
    // The values, in order: fade (0), slide (1), then the motion's channels.
    let values: Vec<(u32, f32)> = anim
        .iter()
        .filter_map(|op| match op {
            AnimationOp::CreateValue { node, value } => Some((*node, *value)),
            _ => None,
        })
        .collect();
    assert_eq!(values[0].1, 0.0);
    assert_eq!(values[1].1, 1.0);
    let (fade, slide) = (values[0].0, values[1].0);
    // `fadeInUp` starts the motion's opacity at 0 and its translateY at 24.
    assert_eq!(values.len(), 2 + 9, "{values:?}");
    assert_eq!(values[2].1, 0.0);
    assert_eq!(values[4].1, 24.0);

    // One interpolation for the two identical ones, one for the colors.
    let interpolations: Vec<_> = anim
        .iter()
        .filter_map(|op| match op {
            AnimationOp::CreateInterpolate {
                node,
                input,
                output,
                ..
            } => Some((*node, *input, output.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(interpolations.len(), 2, "{interpolations:?}");
    assert_eq!(interpolations[0].1, slide);
    assert_eq!(interpolations[0].2, Output::Numbers(vec![14.0, 0.0]));
    assert!(matches!(interpolations[1].2, Output::Colors(_)));
    let y = interpolations[0].0;

    // `timing` with `Easing.out(Easing.cubic)`, `spring`, a read.
    assert!(anim.iter().any(|op| matches!(op,
        AnimationOp::Start { node, animation: 2, driver: Driver::Timing { to, duration_ms, easing: Easing::Curve(Curve::Cubic, EaseMode::Out), .. } }
            if *node == fade && *to == 1.0 && *duration_ms == 200.0)), "{anim:#?}");
    assert!(anim.iter().any(|op| matches!(op,
        AnimationOp::Start { node, animation: 4, driver: Driver::Spring { to, stiffness, damping, .. } }
            if *node == slide && *to == 0.0 && *stiffness == 300.0 && *damping == 30.0)));
    assert!(
        anim.iter()
            .any(|op| matches!(op, AnimationOp::Read { node, request: 6 } if *node == fade))
    );

    // The sequence: a timing, a delay and a loop of a spring.
    let composites: Vec<_> = anim
        .iter()
        .filter_map(|op| match op {
            AnimationOp::StartComposite {
                animation, spec, ..
            } => Some((*animation, spec)),
            _ => None,
        })
        .collect();
    let (id, seq) = composites[0];
    assert_eq!(id, 8);
    let Composite::Sequence(steps) = seq else {
        panic!("{seq:?}")
    };
    assert!(
        matches!(&steps[0], Composite::Run { node, driver: Driver::Timing { to, duration_ms, .. } } if *node == fade && *to == 0.5 && *duration_ms == 100.0)
    );
    assert_eq!(steps[1], Composite::Delay(50.0));
    assert!(
        matches!(&steps[2], Composite::Loop { iterations: Some(2), reset: true, child } if matches!(**child, Composite::Run { node, driver: Driver::Spring { to, .. } } if node == slide && to == 1.0))
    );
    // `value.keyframes`, the motion's `enter` and the parallel group made
    // natively from their configs.
    assert_eq!(
        composites.iter().map(|c| c.0).collect::<Vec<_>>(),
        [8, 10, 12, 14]
    );
    let Composite::Parallel {
        children,
        stop_together: true,
    } = composites[3].1
    else {
        panic!("{:?}", composites[3].1)
    };
    assert_eq!(children.len(), 2);

    // Styles bind the values: opacity, a transform list's entry, a color,
    // and `scale` / `translate` as `[x, y]`.
    let styles: Vec<_> = ops
        .iter()
        .filter_map(|op| match op {
            Op::SetStyle { patch, .. } => Some(patch.decls().to_vec()),
            _ => None,
        })
        .collect();
    let first = &styles[0];
    assert!(
        first.contains(&StyleDecl::Animated(AnimationProp::Opacity, fade)),
        "{first:?}"
    );
    assert!(first.iter().any(|d| matches!(
        d,
        StyleDecl::Animated(AnimationProp::BackgroundColor, n) if *n == interpolations[1].0
    )));
    let transform = |decls: &[StyleDecl]| {
        decls
            .iter()
            .find_map(|d| match d {
                StyleDecl::SetTransform(_, steps) => Some(steps.to_vec()),
                _ => None,
            })
            .unwrap()
    };
    let steps = transform(first);
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert_eq!(steps[0].2, Some(y));
    assert_eq!((steps[1].1, steps[1].2), (45.0, None));
    let scaled = transform(&styles[1]);
    assert_eq!(scaled[0].2, Some(fade));
    // The motion's style: its opacity and its transform's seven steps.
    let motion = &styles[2];
    assert!(motion.iter().any(|d| matches!(
        d,
        StyleDecl::Animated(AnimationProp::Opacity, n) if *n == values[2].0
    )));
    assert_eq!(transform(motion).len(), 7);
    assert!(!ops.iter().any(|op| matches!(
        op,
        Op::Command {
            command: Command::LayoutAnimation(_),
            ..
        }
    )));

    let shown = log(&ops);
    // (`back`'s default is the core's, an `f32`: as on nsh-js.)
    for part in [
        r#"easing {"curve":"cubic","mode":"out"} [0.7,0.6,0.9,0.8] {"#,
        r#""curve":"back""#,
        r#""param":1.70158"#,
        r#""mode":"in""#,
        r#"} {"steps":4}"#,
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    assert!(shown.contains("sample 0,0.5,1"), "{shown}");
    assert!(shown.contains("springs true true"), "{shown}");
    assert!(shown.contains("motions enter true"), "{shown}");
    assert!(shown.contains("reduce false"), "{shown}");
    assert!(shown.contains("layout spring true"), "{shown}");
    assert!(shown.contains("same true"), "{shown}");

    // The core reports ends: promises settle, the callback runs first.
    app.animations_finished(&[
        Finished::new(2, true),
        Finished::new(4, false),
        Finished {
            animation: 6,
            finished: true,
            value: Some(0.25),
        },
        Finished::new(8, true),
    ]);
    let shown = log(&take(&mut app));
    for line in [
        "timing true",
        "spring false",
        "value 0.25",
        "callback true",
        "sequence true",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }
    assert!(
        shown.find("callback true") < shown.find("sequence true"),
        "{shown}"
    );
}
