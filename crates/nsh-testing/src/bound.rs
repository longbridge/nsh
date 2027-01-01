//! Where the app's animations leave the views they are bound to, for
//! `app.viewStyle`: the values they end at, not those of the frame on
//! screen.

use std::collections::HashMap;

#[cfg(any(test, feature = "agent", feature = "js"))]
use nsh_core::animation::Animator;
use nsh_core::{NodeId, animation::AnimValues};

/// The bound values of each view that has some.
pub(crate) type Ends = HashMap<NodeId, AnimValues>;

/// The most steps the graph is run for to an end: a spring is looked at
/// every 0.1 s, a loop once for each of its turns.
#[cfg(any(test, feature = "agent", feature = "js"))]
const STEPS: usize = 10_000;

/// The bound values of every view once the animations of `graph`, last
/// stepped `at`, have ended. One that repeats forever, or for more than
/// [`STEPS`], gives the values of a moment on its way.
#[cfg(any(test, feature = "agent", feature = "js"))]
pub(crate) fn ends(graph: &Animator, at: f64) -> Ends {
    let mut graph = graph.clone();
    run(&mut graph, at, f64::INFINITY);
    let mut ends = Ends::new();
    graph.write(Some, |id, values, _| {
        ends.insert(id, values);
    });
    ends
}

/// Steps `graph`, last stepped `at`, at each end of an animation up to
/// `until`.
#[cfg(any(test, feature = "agent", feature = "js"))]
pub(crate) fn run(graph: &mut Animator, mut at: f64, until: f64) {
    for _ in 0..STEPS {
        match graph.deadline(at) {
            Some(next) if next <= until => {
                at = next.max(at);
                graph.tick(at);
            }
            _ => break,
        }
    }
}
