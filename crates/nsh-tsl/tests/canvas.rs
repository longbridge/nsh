//! `Canvas` on ts-lite: `draw` runs once the canvas is laid out, and what it
//! recorded reaches the core as an `Op::Draw` (paths, text, gradients,
//! `Path2D`s); the context answers hit tests after `draw` returned.

use nsh_core::{
    EventKind, EventPayload, Op,
    canvas::{CanvasOp, FillRule, Paint, PathOp},
    geometry::{Bounds, point, size},
    platform::Environment,
};

fn take(app: &mut nsh_tsl::App) -> Vec<Op> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops
}

fn texts(ops: &[Op]) -> Vec<String> {
    ops.iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn listened(ops: &[Op], kind: EventKind) -> Vec<u32> {
    ops.iter()
        .filter_map(|op| match op {
            Op::Listen {
                id,
                event,
                enabled: true,
            } if *event == kind => Some(*id),
            _ => None,
        })
        .collect()
}

#[test]
fn draws_once_laid_out() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path =
        format!("{}/tests/fixtures/canvas.tsx", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_tsl::App::start_with(&path, &source, &[], &Environment::default()) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    app.set_text_measurers(
        Box::new(|_, text| nsh_core::Points(text.chars().count() as f32 * 6.0)),
        Box::new(|_, _| (nsh_core::Points(9.0), nsh_core::Points(3.0))),
    );
    let ops = take(&mut app);
    // Nothing is drawn before the size is known.
    assert!(!ops.iter().any(|op| matches!(op, Op::Draw { .. })));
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
    // The spread props go to the element; `draw` does not.
    assert!(
        ops.iter().any(|op| matches!(
            op,
            Op::SetProp { id, prop: nsh_core::Prop::Accessibility(nsh_core::AccessibilityProp::Label(Some(_))) } if *id == canvas
        )),
        "{ops:#?}"
    );
    assert_eq!(listened(&ops, EventKind::Layout), [canvas]);
    let press = listened(&ops, EventKind::Press)[0];
    let frame = Bounds {
        origin: point(nsh_core::Points(0.0), nsh_core::Points(0.0)),
        size: size(nsh_core::Points(100.0), nsh_core::Points(50.0)),
    };
    app.dispatch_event(canvas, EventKind::Layout, &EventPayload::Layout(frame));
    let ops = take(&mut app);
    let drawing = ops
        .iter()
        .find_map(|op| match op {
            Op::Draw { id, drawing } if *id == canvas => Some(drawing.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no drawing: {ops:#?}"));
    let d = &drawing.ops;
    // The current path, in order.
    let path: Vec<&PathOp> = d
        .iter()
        .filter_map(|op| match op {
            CanvasOp::Path(p) => Some(p),
            _ => None,
        })
        .collect();
    assert!(matches!(path[0], PathOp::MoveTo(..)), "{path:?}");
    assert!(matches!(path[1], PathOp::LineTo(..)), "{path:?}");
    assert!(matches!(path[2], PathOp::QuadTo(..)), "{path:?}");
    assert!(matches!(path[3], PathOp::CubicTo(..)), "{path:?}");
    assert!(
        matches!(path[4], PathOp::Arc { ccw: false, .. }),
        "{path:?}"
    );
    assert!(matches!(path[5], PathOp::RoundRect(..)), "{path:?}");
    assert!(matches!(path[6], PathOp::Close), "{path:?}");
    // The gradient, its stops in offset order.
    let gradient = d
        .iter()
        .find_map(|op| match op {
            CanvasOp::FillStyle(Paint::Gradient(g)) => Some(g.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no gradient: {d:#?}"));
    assert_eq!(gradient.stops.len(), 2);
    assert!(gradient.stops[0].0.0 < gradient.stops[1].0.0);
    assert!(
        d.iter()
            .any(|op| matches!(op, CanvasOp::FillText { text, .. } if &**text == "hi")),
        "{d:#?}"
    );
    // `Path2D`s: from SVG data, built, and both.
    let paths: Vec<usize> = d
        .iter()
        .filter_map(|op| match op {
            CanvasOp::Stroke(Some(p)) | CanvasOp::Fill(Some(p), _) => Some(p.len()),
            _ => None,
        })
        .collect();
    assert_eq!(paths.len(), 3, "{d:#?}");
    assert!(
        paths[0] >= 3 && paths[1] == 1 && paths[2] == paths[0] + 1,
        "{paths:?}"
    );
    assert!(
        d.iter()
            .any(|op| matches!(op, CanvasOp::Fill(Some(_), FillRule::EvenOdd)))
    );
    assert!(
        d.iter()
            .any(|op| matches!(op, CanvasOp::LineDash(dash) if dash.len() == 6))
    );
    // An image at its natural size: NaN until it is loaded.
    let dest = d.iter().find_map(|op| match op {
        CanvasOp::DrawImage { dest, .. } => Some(format!("{dest:?}")),
        _ => None,
    });
    assert_eq!(dest.expect("an image").matches("NaN").count(), 2);
    assert!(d.iter().any(|op| matches!(op, CanvasOp::Save)));
    assert!(d.iter().any(|op| matches!(op, CanvasOp::Restore)));
    // The state's values as set, then as restored; `measureText`.
    assert!(
        texts(&ops).contains(&"3 1,2,3,1,2,3 true | 1 0 #000 | 12".to_owned()),
        "{:?}",
        texts(&ops)
    );
    // Hit tests after `draw` returned, under its last transform.
    app.dispatch_event(press, EventKind::Press, &EventPayload::None);
    let shown = texts(&take(&mut app));
    assert!(
        shown.iter().any(|t| t.starts_with("hit true false")),
        "{shown:?}"
    );
}
