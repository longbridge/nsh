//! An app's animation graph followed from its batches, for the agent: a
//! platform's own graph runs on its UI thread, where tests do not see it.

use std::collections::HashSet;

use nsh_core::{
    MountBatch, MountItem, NodeId,
    animation::{AnimationOp, Animator},
    time::{Clock, Instant},
};

use crate::bound::{Ends, ends, ordered, run};

/// The shortest time between two steps: a platform steps its graph once a
/// display frame.
const FRAME: f64 = 1.0 / 60.0;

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
    /// Whether the values of what runs depend on the steps ([`ordered`]).
    ordered: bool,
    /// The views values are, or were, bound to.
    bound: HashSet<NodeId>,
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
                MountItem::Animation(_) => {}
                MountItem::AnimationBindings { id, bindings } => {
                    if !bindings.is_empty() {
                        self.bound.insert(*id);
                    }
                }
                MountItem::Delete { id } if !self.bound.is_empty() && self.bound.remove(id) => {}
                // Nothing it ends at follows from the rest.
                _ => continue,
            }
            if let MountItem::Animation(op) = item
                && !matches!(
                    op,
                    AnimationOp::CreateValue { .. }
                        | AnimationOp::CreateInterpolate { .. }
                        | AnimationOp::CreateDiffClamp { .. }
                        | AnimationOp::CreateMath { .. }
                )
            {
                if !stepped {
                    self.step();
                    stepped = true;
                }
                self.ordered = ordered(op) || self.ordered && self.graph.animating();
                self.starting |= matches!(
                    op,
                    AnimationOp::Start { .. } | AnimationOp::StartComposite { .. }
                );
            }
            self.graph.apply(item);
            // The graph looks through these at each operation.
            self.graph.finished.clear();
        }
    }

    /// Steps the graph to now, unless it was within a [`FRAME`].
    fn step(&mut self) {
        let now = self.clock.now();
        let now = (now - *self.epoch.get_or_insert(now)).as_secs_f64();
        if now - self.at < FRAME {
            return;
        }
        if self.starting {
            self.graph.tick(self.at);
            self.starting = false;
        }
        let from = run(&mut self.graph, self.at, now, self.ordered);
        // A loop without an end has no deadline to stop at, and one tick
        // makes up for 16 of its turns at most.
        let ticks = ((now - from) * 2.0).ceil().clamp(1.0, 64.0);
        for tick in 1..ticks as u32 {
            if !self.graph.animating() {
                break;
            }
            self.graph
                .tick(from + (now - from) * f64::from(tick) / ticks);
        }
        self.graph.tick(now);
        self.at = now;
    }

    /// The values `views` end at ([`ends`]).
    pub(crate) fn ends(&self, views: &[NodeId]) -> Ends {
        ends(&self.graph, views, self.at, self.ordered)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use nsh_core::animation::{AnimationProp, Composite, Driver, Easing};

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

    /// Where views 1 to `last` end.
    fn all(bound: &Followed, last: NodeId) -> Ends {
        bound.ends(&(1..=last).collect::<Vec<_>>())
    }

    fn opacity(bound: &Followed, id: NodeId) -> f32 {
        bound.ends(&[id])[&id].opacity.unwrap()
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
        let ends = all(&bound, 1_000);
        assert_eq!(ends.len(), 1_000);
        assert!(ends.values().all(|v| v.opacity == Some(0.0)));
    }

    #[test]
    fn animations_that_end_one_after_another_end_where_they_go() {
        let (mut bound, _) = bound();
        apply(
            &mut bound,
            (1..=3_000).flat_map(|id| {
                let [value, binding] = shown(id);
                let MountItem::Animation(AnimationOp::Start {
                    node,
                    animation,
                    driver:
                        Driver::Timing {
                            to,
                            duration_ms,
                            easing,
                            frame_rate,
                            ..
                        },
                }) = fade(id)
                else {
                    unreachable!()
                };
                let driver = Driver::Timing {
                    to,
                    duration_ms,
                    easing,
                    delay_ms: id as f32 * 20.0,
                    frame_rate,
                };
                [
                    value,
                    binding,
                    MountItem::Animation(AnimationOp::Start {
                        node,
                        animation,
                        driver,
                    }),
                ]
            }),
        );
        let ends = all(&bound, 3_000);
        assert_eq!(ends.len(), 3_000);
        assert!(ends.values().all(|v| v.opacity == Some(0.0)));
    }

    #[test]
    fn animations_started_in_batches_of_their_own_end_where_they_go() {
        let (mut bound, clock) = bound();
        for id in 1..=3_000 {
            let [value, binding] = shown(id);
            apply(&mut bound, [value, binding, fade(id)]);
            clock.advance_to(clock.now() + Duration::from_micros(100));
        }
        // 300 ms after the first started.
        let stop = |node| MountItem::Animation(AnimationOp::Stop { node });
        apply(&mut bound, [stop(1)]);
        assert!((opacity(&bound, 1) - 0.7).abs() < 0.02);
        assert_eq!(opacity(&bound, 3_000), 0.0);
    }

    #[test]
    fn animations_restarted_in_one_batch_end_where_they_go_now() {
        let (mut bound, clock) = bound();
        apply(&mut bound, (1..=3_000).flat_map(shown));
        apply(&mut bound, (1..=3_000).map(fade));
        clock.advance_to(clock.now() + Duration::from_millis(500));
        apply(
            &mut bound,
            (1..=3_000).map(|id| {
                MountItem::Animation(AnimationOp::Start {
                    node: id,
                    animation: 3_000 + id,
                    driver: Driver::Timing {
                        to: 0.25,
                        duration_ms: 1_000.0,
                        easing: Easing::Linear,
                        delay_ms: 0.0,
                        frame_rate: None,
                    },
                })
            }),
        );
        assert!(all(&bound, 3_000).values().all(|v| v.opacity == Some(0.25)));
    }

    /// `node` moving to `to` in `duration_ms`, a step of a composite.
    fn moving(node: NodeId, to: f32, duration_ms: f32) -> Composite {
        Composite::Run {
            node,
            driver: Driver::Timing {
                to,
                duration_ms,
                easing: Easing::Linear,
                delay_ms: 0.0,
                frame_rate: None,
            },
        }
    }

    fn composite(spec: Composite) -> MountItem {
        composite_of(1, spec)
    }

    fn composite_of(id: u32, spec: Composite) -> MountItem {
        MountItem::Animation(AnimationOp::StartComposite {
            animation: id,
            key: id,
            spec,
        })
    }

    #[test]
    fn a_value_set_after_a_sequence_ended_leaves_the_others_at_their_ends() {
        let (mut bound, clock) = bound();
        apply(&mut bound, [1, 2].into_iter().flat_map(shown));
        let steps = vec![moving(1, 0.5, 300.0), moving(2, 0.0, 300.0)];
        apply(&mut bound, [composite(Composite::Sequence(steps))]);
        clock.advance_to(clock.now() + Duration::from_secs(5));
        let set = AnimationOp::Set {
            node: 1,
            value: 0.25,
        };
        apply(&mut bound, [MountItem::Animation(set)]);
        assert_eq!(opacity(&bound, 1), 0.25);
        assert_eq!(opacity(&bound, 2), 0.0);
    }

    #[test]
    fn a_loop_stopped_after_many_turns_stays_where_it_was() {
        let (mut bound, clock) = bound();
        apply(&mut bound, shown(1));
        let looped = Composite::Loop {
            child: Box::new(moving(1, 0.0, 500.0)),
            iterations: None,
            reset: true,
        };
        apply(&mut bound, [composite(looped)]);
        // 40 turns and half of one.
        clock.advance_to(clock.now() + Duration::from_millis(20_250));
        let stop = AnimationOp::Stop { node: 1 };
        apply(&mut bound, [MountItem::Animation(stop)]);
        assert!(
            (opacity(&bound, 1) - 0.5).abs() < 0.05,
            "{}",
            opacity(&bound, 1)
        );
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

    #[test]
    fn a_parallel_that_moves_one_value_twice_ends_as_it_does_step_by_step() {
        let (mut bound, _) = bound();
        apply(
            &mut bound,
            (1..=100).flat_map(|id| {
                let [value, binding] = shown(id);
                let delayed = Composite::Sequence(vec![
                    Composite::Delay(id as f32 * 20.0),
                    moving(id, 0.0, 100.0),
                ]);
                [value, binding, composite_of(id, delayed)]
            }),
        );
        // The later of the two to start wins, though it is listed first.
        let from =
            |delay, to| Composite::Sequence(vec![Composite::Delay(delay), moving(101, to, 100.0)]);
        let both = Composite::Parallel {
            children: vec![from(210.0, 0.75), from(200.0, 0.25)],
            stop_together: false,
        };
        apply(&mut bound, shown(101));
        apply(&mut bound, [composite_of(101, both)]);
        assert_eq!(opacity(&bound, 101), 0.75);
    }

    #[test]
    fn what_follows_a_spring_starts_when_it_settles() {
        let (mut bound, clock) = bound();
        apply(&mut bound, shown(1).into_iter().chain(shown(2)));
        let spring = Composite::Run {
            node: 1,
            driver: Driver::Spring {
                to: 0.0,
                stiffness: 100.0,
                damping: 20.0,
                mass: 1.0,
                velocity: None,
                frame_rate: None,
            },
        };
        let steps = vec![spring, moving(2, 0.0, 1_000.0)];
        apply(&mut bound, [composite(Composite::Sequence(steps))]);
        clock.advance_to(clock.now() + Duration::from_millis(1_500));
        let stop = AnimationOp::Stop { node: 2 };
        apply(&mut bound, [MountItem::Animation(stop)]);
        // The spring settles after 1.2 s, which leaves 0.3 s for the fade.
        assert!(
            (opacity(&bound, 2) - 0.7).abs() < 0.05,
            "{}",
            opacity(&bound, 2)
        );
    }
}
