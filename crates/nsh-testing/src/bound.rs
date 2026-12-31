//! The values the app's animations put on the views they are bound to, for
//! [`crate::screen::Screen::view_style`]: where each ends, not the frame on
//! screen.

use std::collections::HashMap;

use nsh_core::{
    MountItem, NodeId,
    animation::{AnimValues, AnimationOp, Animator},
    time::{Clock, Instant},
};

/// The most steps an animation is followed for to its end: one whose end is
/// not known in advance (a spring) is looked at every 0.1 s.
const STEPS: usize = 10_000;

/// The animation graph of a screen, fed by the batches alone.
#[derive(Default)]
pub(crate) struct Bound {
    animator: Animator,
    /// The time the app's animations run on, which says how far one had come
    /// when the app stopped it.
    clock: Clock,
    /// When the first animation started (the graph's times are since then).
    epoch: Option<Instant>,
    /// When the graph was last stepped.
    at: f64,
    /// Whether a view was ever bound: most apps bind none.
    used: bool,
}

impl std::fmt::Debug for Bound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bound")
            .field("used", &self.used)
            .finish_non_exhaustive()
    }
}

impl Bound {
    /// Runs on `clock`, the app's.
    pub(crate) fn set_clock(&mut self, clock: Clock) {
        self.clock = clock;
    }

    /// Takes in one item of a batch.
    pub(crate) fn apply(&mut self, item: &MountItem) {
        match item {
            MountItem::AnimationBindings { bindings, .. } => self.used |= !bindings.is_empty(),
            MountItem::Animation(
                AnimationOp::Stop { .. }
                | AnimationOp::StopAnimation { .. }
                | AnimationOp::Start { .. }
                | AnimationOp::StartComposite { .. },
            ) => {
                let now = self.now();
                run(&mut self.animator, self.at, now);
                self.at = now;
            }
            _ => {}
        }
        self.animator.apply(item);
        // An animation starts at its first step.
        if matches!(
            item,
            MountItem::Animation(AnimationOp::Start { .. } | AnimationOp::StartComposite { .. })
        ) {
            let now = self.now();
            self.animator.tick(now);
        }
        self.animator.finished.clear();
    }

    /// The seconds since the first animation.
    fn now(&mut self) -> f64 {
        let now = self.clock.now();
        (now - *self.epoch.get_or_insert(now)).as_secs_f64()
    }

    /// The bound values of every view once its animations have ended. One
    /// that repeats forever has no end: its values are those of a moment on
    /// its way. What a drag or a scroll view sets natively is not here: no
    /// batch says it.
    pub(crate) fn ends(&self) -> HashMap<NodeId, AnimValues> {
        let mut ends = HashMap::new();
        if !self.used {
            return ends;
        }
        let mut animator = self.animator.clone();
        run(&mut animator, self.at, f64::INFINITY);
        animator.write(Some, |id, values, _| {
            ends.insert(id, values);
        });
        ends
    }
}

/// Runs `animator`, last stepped `at`, to `until`, or to where every
/// animation that ends has ended.
fn run(animator: &mut Animator, mut at: f64, until: f64) {
    for _ in 0..STEPS {
        match animator.deadline(at) {
            Some(next) if next <= until => {
                at = next.max(at);
                animator.tick(at);
            }
            _ => break,
        }
    }
    if until.is_finite() {
        animator.tick(until);
    }
}
