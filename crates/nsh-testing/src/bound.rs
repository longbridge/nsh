//! Where the app's animations leave the views they are bound to, for
//! `app.viewStyle`: the values they end at, not those of the frame on
//! screen.

use std::collections::HashMap;

#[cfg(any(test, feature = "agent", feature = "js"))]
use nsh_core::animation::{AnimationOp, Animator, Composite, Driver};
use nsh_core::{NodeId, animation::AnimValues};

/// The bound values of each view that has some.
pub(crate) type Ends = HashMap<NodeId, AnimValues>;

/// The most steps the graph is run for to an end: a spring is looked at
/// every 0.1 s, a loop once for each of its turns.
#[cfg(any(test, feature = "agent", feature = "js"))]
const STEPS: usize = 10_000;

/// The steps that stop at every end of a graph [`ordered`] says it matters
/// for.
#[cfg(any(test, feature = "agent", feature = "js"))]
const EXACT: usize = 32;

/// The bound values of `views` once the animations of `graph`, last
/// stepped `at`, have ended. One that repeats forever gives the values of a
/// moment on its way.
#[cfg(any(test, feature = "agent", feature = "js"))]
pub(crate) fn ends(graph: &Animator, views: &[NodeId], at: f64, ordered: bool) -> Ends {
    let mut graph = graph.part(views);
    run(&mut graph, at, f64::INFINITY, ordered);
    let mut ends = Ends::new();
    graph.write(Some, |id, values, _| {
        ends.insert(id, values);
    });
    ends
}

/// Steps `graph`, last stepped `at`, at each end of an animation up to
/// `until`, and returns when it last was. Each step goes through all that
/// runs, so they grow longer and take in many ends at once: from the start,
/// or after the first [`EXACT`] where what runs is `ordered`.
#[cfg(any(test, feature = "agent", feature = "js"))]
pub(crate) fn run(graph: &mut Animator, mut at: f64, until: f64, ordered: bool) -> f64 {
    let exact = if ordered { EXACT } else { 0 };
    let mut gap = 0.0;
    for step in 0..STEPS {
        match graph.deadline(at) {
            Some(next) if next <= until => {
                if step >= exact {
                    gap = (gap * 2.0_f64).clamp(0.01, 60.0);
                }
                at = next.max(at + gap).min(until);
                graph.tick(at);
            }
            _ => break,
        }
    }
    at
}

/// Whether what `op` reads as can depend on the steps taken: two parts
/// of a parallel move one value, and the order of their ends says which
/// wins; one in another stops the others once its own have ended; or a value
/// decays, or springs in a composite, and ends at the first step that finds
/// it slow, which is where what follows it starts.
/// (What another animation moves, a new one takes over at once.)
#[cfg(any(test, feature = "agent", feature = "js"))]
pub(crate) fn ordered(op: &AnimationOp) -> bool {
    fn parallel(spec: &Composite) -> bool {
        match spec {
            Composite::Parallel { .. } => true,
            Composite::Sequence(children) => children.iter().any(parallel),
            Composite::Loop { child, .. } => parallel(child),
            _ => false,
        }
    }
    fn within(spec: &Composite) -> bool {
        match spec {
            Composite::Run { driver, .. } => {
                matches!(driver, Driver::Decay { .. } | Driver::Spring { .. })
            }
            Composite::Delay(_) => false,
            Composite::Loop { child, .. } => within(child),
            Composite::Sequence(children) => children.iter().any(within),
            Composite::Parallel { children, .. } => {
                let mut moved = std::collections::HashSet::new();
                children.iter().any(|child| {
                    let mut nodes = Vec::new();
                    child.nodes(&mut nodes);
                    within(child)
                        || parallel(child)
                        || nodes.into_iter().any(|node| !moved.insert(node))
                })
            }
        }
    }
    match op {
        AnimationOp::Start { driver, .. } => matches!(driver, Driver::Decay { .. }),
        AnimationOp::StartComposite { spec, .. } => within(spec),
        _ => false,
    }
}
