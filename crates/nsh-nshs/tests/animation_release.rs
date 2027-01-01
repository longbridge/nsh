//! `nsh`'s animations on nshs, let go of: a node of the animation graph
//! (and a composite) is released once nothing has it, and not while a view,
//! a node derived from it or a composite reads it.

use std::collections::HashMap;

use nsh_core::{
    EventKind, EventPayload, Op, Tag,
    animation::{AnimationOp, NodeId},
    geometry::{Bounds, point, size},
};

/// The graph as the core would have it: each node made, by id.
#[derive(Default)]
struct Graph {
    /// A value's start, or what its node is derived from.
    live: HashMap<NodeId, String>,
    composites_released: usize,
}

impl Graph {
    fn apply(&mut self, ops: &[Op]) {
        for op in ops {
            let Op::Animation(op) = op else { continue };
            match op {
                AnimationOp::CreateValue { node, value } => {
                    self.live.insert(*node, format!("{value}"));
                }
                AnimationOp::CreateMath { node, op, .. } => {
                    self.live.insert(*node, format!("{op:?}"));
                }
                AnimationOp::CreateDiffClamp { node, .. } => {
                    self.live.insert(*node, "clamp".to_owned());
                }
                AnimationOp::Release { node } => {
                    assert!(self.live.remove(node).is_some(), "{node} released twice");
                }
                AnimationOp::ReleaseComposite { .. } => self.composites_released += 1,
                _ => {}
            }
        }
    }

    fn names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.live.values().map(String::as_str).collect();
        names.sort_unstable();
        names
    }
}

/// The ops queued once what nothing has is collected.
fn settle(app: &mut nsh_nshs::App) -> Vec<Op> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    app.collect_garbage();
    app.take_ops(&mut ops);
    ops
}

#[test]
fn nodes_and_composites_go_with_their_objects() {
    let path = format!(
        "{}/tests/fixtures/animation_release.tsx",
        env!("CARGO_MANIFEST_DIR")
    )
    .replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = nsh_nshs::App::start_with(
        &path,
        &source,
        &[],
        &nsh_core::platform::Environment::default(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let mut graph = Graph::default();
    let first = settle(&mut app);
    graph.apply(&first);
    let canvas = first
        .iter()
        .find_map(|op| match op {
            Op::Create {
                id,
                tag: Tag::Canvas,
            } => Some(*id),
            _ => None,
        })
        .expect("a canvas");
    let pressable = first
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
    let frame = Bounds {
        origin: point(nsh_core::Points(0.0), nsh_core::Points(0.0)),
        size: size(nsh_core::Points(10.0), nsh_core::Points(10.0)),
    };
    app.dispatch_event(canvas, EventKind::Layout, &EventPayload::Layout(frame));
    graph.apply(&settle(&mut app));
    // (The view keeps the styles it was given whole, with the opacity
    // another replaces. The endless loop's composite is gone, not its value.)
    assert_eq!(
        graph.names(),
        [
            "101", "102", "103", "104", "105", "200", "201", "202", "203", "300", "Add", "Mul",
            "Mul", "Mul", "clamp"
        ]
    );
    let composites = graph.composites_released;
    assert!(composites >= 2, "{composites}");

    let press = |app: &mut nsh_nshs::App, graph: &mut Graph| {
        app.dispatch_event(pressable, EventKind::Press, &EventPayload::None);
        graph.apply(&settle(app));
    };
    // `mul(3)` has an object left; the endless loop's value has none.
    press(&mut app, &mut graph);
    assert_eq!(
        graph.names(),
        [
            "103", "104", "200", "201", "202", "203", "300", "Mul", "Mul"
        ]
    );
    // The style is plain, the canvas gone, the sequence dropped.
    press(&mut app, &mut graph);
    assert_eq!(graph.names(), ["104"]);
    assert!(graph.composites_released > composites);
    // Deriving it again makes a new node.
    press(&mut app, &mut graph);
    assert_eq!(graph.names(), ["104", "Mul"]);
}
