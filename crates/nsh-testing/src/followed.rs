//! An app's animation graph followed from its batches, for the agent: a
//! platform's own graph runs on its UI thread, where tests do not see it.

use nsh_core::{
    MountBatch, MountItem,
    animation::{AnimationOp, Animator},
    time::{Clock, Instant},
};

use crate::bound::{Ends, ends, run};

/// The graph, without what a drag or a scroll view sets natively: no batch
/// says it.
#[derive(Default)]
pub(crate) struct Followed {
    graph: Animator,
    /// The time the app's animations run on, which says how far one had come
    /// when the app stopped it.
    clock: Clock,
    /// When the first animation started (the graph's times are since then).
    epoch: Option<Instant>,
    /// When the graph was last stepped.
    at: f64,
    /// Whether an animation waits for its first step, which starts it.
    starting: bool,
    /// Whether a view was ever bound: most apps bind none.
    used: bool,
}

impl Followed {
    /// Runs on `clock`, the app's.
    pub(crate) fn set_clock(&mut self, clock: Clock) {
        self.clock = clock;
    }

    /// Takes in a batch.
    pub(crate) fn apply(&mut self, batch: &MountBatch) {
        // The graph is stepped once for a batch, however many it starts.
        let mut stepped = false;
        for item in &batch.items {
            match item {
                MountItem::AnimationBindings { bindings, .. } => self.used |= !bindings.is_empty(),
                MountItem::Animation(
                    op @ (AnimationOp::Stop { .. }
                    | AnimationOp::StopAnimation { .. }
                    | AnimationOp::Start { .. }
                    | AnimationOp::StartComposite { .. }),
                ) => {
                    if !stepped {
                        self.step();
                        stepped = true;
                    }
                    self.starting |= matches!(
                        op,
                        AnimationOp::Start { .. } | AnimationOp::StartComposite { .. }
                    );
                }
                _ => {}
            }
            self.graph.apply(item);
        }
        self.graph.finished.clear();
    }

    /// Steps the graph to now.
    fn step(&mut self) {
        let now = self.clock.now();
        let now = (now - *self.epoch.get_or_insert(now)).as_secs_f64();
        if self.starting {
            self.graph.tick(self.at);
            self.starting = false;
        }
        run(&mut self.graph, self.at, now);
        self.graph.tick(now);
        self.at = now;
    }

    /// The values it ends at ([`ends`]).
    pub(crate) fn ends(&self) -> Ends {
        if self.used {
            ends(&self.graph, self.at)
        } else {
            Ends::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use nsh_core::{
        NodeId,
        animation::{AnimationProp, Driver, Easing},
    };

    use super::*;

    fn bound() -> (Followed, Clock) {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let mut bound = Followed::default();
        bound.set_clock(clock.clone());
        (bound, clock)
    }

    fn apply(bound: &mut Followed, items: impl IntoIterator<Item = MountItem>) {
        bound.apply(&MountBatch {
            items: items.into_iter().collect(),
        });
    }

    /// Value `id` at 1, which view `id` has its opacity from.
    fn shown(id: NodeId) -> [MountItem; 2] {
        [
            MountItem::Animation(AnimationOp::CreateValue {
                node: id,
                value: 1.0,
            }),
            MountItem::AnimationBindings {
                id,
                bindings: vec![(AnimationProp::Opacity, id)],
            },
        ]
    }

    /// A second's way of value `id` to 0.
    fn fade(id: NodeId) -> MountItem {
        MountItem::Animation(AnimationOp::Start {
            node: id,
            animation: id,
            driver: Driver::Timing {
                to: 0.0,
                duration_ms: 1_000.0,
                easing: Easing::Linear,
                delay_ms: 0.0,
                frame_rate: None,
            },
        })
    }

    fn opacity(bound: &Followed, id: NodeId) -> f32 {
        bound.ends()[&id].opacity.unwrap()
    }

    #[test]
    fn animations_of_one_batch_end_where_they_go() {
        let (mut bound, _) = bound();
        apply(
            &mut bound,
            (1..=1_000).flat_map(|id| {
                let [value, binding] = shown(id);
                [value, binding, fade(id)]
            }),
        );
        let ends = bound.ends();
        assert_eq!(ends.len(), 1_000);
        assert!(ends.values().all(|v| v.opacity == Some(0.0)));
    }

    #[test]
    fn a_stopped_animation_stays_where_it_was() {
        let (mut bound, clock) = bound();
        apply(&mut bound, shown(1).into_iter().chain(shown(2)));
        apply(&mut bound, [fade(1), fade(2)]);
        clock.advance_to(clock.now() + Duration::from_millis(250));
        apply(
            &mut bound,
            [MountItem::Animation(AnimationOp::Stop { node: 1 })],
        );
        assert!((opacity(&bound, 1) - 0.75).abs() < 0.001);
        assert_eq!(opacity(&bound, 2), 0.0);
    }

    #[test]
    fn an_animation_starts_with_its_own_batch() {
        let (mut bound, clock) = bound();
        apply(&mut bound, shown(1).into_iter().chain(shown(2)));
        apply(&mut bound, [fade(1)]);
        clock.advance_to(clock.now() + Duration::from_millis(500));
        apply(&mut bound, [fade(2)]);
        clock.advance_to(clock.now() + Duration::from_millis(250));
        let stop = |node| MountItem::Animation(AnimationOp::Stop { node });
        apply(&mut bound, [stop(1), stop(2)]);
        assert!((opacity(&bound, 1) - 0.25).abs() < 0.001);
        assert!((opacity(&bound, 2) - 0.75).abs() < 0.001);
    }
}
