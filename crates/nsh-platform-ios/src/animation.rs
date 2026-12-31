//! Runs the native animation graph on the main thread, driven by a
//! `CADisplayLink` that only runs while something animates.
//!
//! Both display links ask for the screen's full rate ([`full_rate`]): on a
//! ProMotion iPhone a link left at its default runs at 60 Hz, and above
//! 60 Hz only in an app whose `Info.plist` sets
//! `CADisableMinimumFrameDurationOnPhone` (`nsh package` and the
//! development host do). The graph's link asks for less while every
//! running animation does ([`Graph::frame_rate`], their `frameRate`); the
//! system runs the screen at the highest rate any link or animation asks
//! for.

use std::cell::Cell;

use nsh_core::animation::{AnimationOp, AnimationValue, Finished, Graph, NodeId, ReachScratch};
use objc2::{
    MainThreadMarker,
    rc::Retained,
    runtime::{AnyObject, Sel},
    sel,
};
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes};
use objc2_quartz_core::{CADisplayLink, CAFrameRateRange};
use objc2_ui_kit::UIScreen;
use rustc_hash::FxHashSet;

use crate::target::EventTarget;

/// A display link on the main run loop, firing in its common modes, so also
/// while a scroll view is tracking. It fires while its owner has it
/// [run](Self::set_running), but never while the surface's scene is in the
/// background ([`Self::suspend`]), where nothing it does can be seen: an app
/// that goes on working there (a background task, audio) would be woken for
/// every frame.
pub(crate) struct Link {
    link: Retained<CADisplayLink>,
    /// Its owner has it run.
    running: Cell<bool>,
    /// The scene is in the background.
    suspended: Cell<bool>,
}

impl Link {
    /// A link that calls `action` on `target` at the screen's full rate
    /// ([`full_rate`]) once it runs.
    ///
    /// # Safety
    ///
    /// `target` answers `action`, a method taking the link.
    pub(crate) unsafe fn new(target: &AnyObject, action: Sel) -> Self {
        // SAFETY: the caller's; the link retains its target until it is
        // invalidated (`Drop`).
        let link = unsafe { CADisplayLink::displayLinkWithTarget_selector(target, action) };
        full_rate(&link);
        link.setPaused(true);
        // SAFETY: the main run loop and standard modes.
        unsafe { link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes) };
        Self {
            link,
            running: Cell::new(false),
            suspended: Cell::new(false),
        }
    }

    pub(crate) fn set_running(&self, running: bool) {
        if self.running.replace(running) != running {
            self.follow();
        }
    }

    /// The surface's scene went to the background, or came back: a link
    /// that ran, or was started meanwhile, goes on then.
    pub(crate) fn suspend(&self, suspended: bool) {
        if self.suspended.replace(suspended) != suspended {
            self.follow();
        }
    }

    pub(crate) fn suspended(&self) -> bool {
        self.suspended.get()
    }

    /// Has it fire at `rate` Hz ([`rate_range`]).
    pub(crate) fn set_rate(&self, rate: Option<f32>) {
        set_rate(&self.link, rate);
    }

    fn follow(&self) {
        self.link
            .setPaused(!self.running.get() || self.suspended.get());
    }

    /// Whether it does not fire now.
    #[cfg(test)]
    pub(crate) fn is_paused(&self) -> bool {
        self.link.isPaused()
    }

    /// When the frame it fires for shows, in seconds.
    pub(crate) fn target_timestamp(&self) -> f64 {
        self.link.targetTimestamp()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        // The link retains its target; invalidating breaks the cycle.
        self.link.invalidate();
    }
}

pub(crate) struct Animator {
    graph: Graph,
    finished: Vec<Finished>,
    link: Link,
    /// The rate the link was last asked for (`None`: the screen's highest).
    rate: Option<f32>,
}

impl Animator {
    pub(crate) fn new(target: &EventTarget) -> Self {
        // SAFETY: `tick:` is implemented by `EventTarget`.
        let link = unsafe { Link::new(target, sel!(tick:)) };
        Self {
            graph: Graph::new_tracked(),
            finished: Vec::new(),
            link,
            rate: None,
        }
    }

    pub(crate) fn apply(&mut self, op: AnimationOp) {
        self.graph.apply(op, &mut self.finished);
        self.update_link();
    }

    /// Sets a value from a gesture or a scroll position.
    pub(crate) fn set(&mut self, node: NodeId, value: f32) {
        self.graph.set(node, value, &mut self.finished);
        self.update_link();
    }

    pub(crate) fn mouse_moved(
        &mut self,
        axes: [Option<NodeId>; 2],
        position: nsh_core::Point<nsh_core::Points>,
    ) {
        self.graph.mouse_moved(axes, position, &mut self.finished);
        self.update_link();
    }

    /// The scroll view whose scroll value is `node` came to rest: the
    /// snapping values that follow it settle.
    pub(crate) fn settle(&mut self, node: NodeId) {
        if self.graph.settle(node) {
            self.update_link();
        }
    }

    pub(crate) fn value(&self, node: NodeId) -> f32 {
        self.graph.value(node).unwrap_or(0.0)
    }

    pub(crate) fn eval(&self, node: NodeId) -> AnimationValue {
        self.graph.eval(node)
    }

    /// Moves graph node ids invalidated since the last call into `out`.
    pub(crate) fn drain_dirty(&mut self, out: &mut Vec<NodeId>) {
        self.graph.drain_dirty(out);
    }

    /// Advances to the display link's target time. Returns true if values
    /// changed. Only display frames tick it ([`Graph::tick_frame`]).
    pub(crate) fn tick(&mut self) -> bool {
        let changed = self
            .graph
            .tick_frame(self.link.target_timestamp(), &mut self.finished);
        self.update_link();
        changed
    }

    #[cfg(test)]
    pub(crate) fn tick_at(&mut self, now: f64) -> bool {
        let changed = self.graph.tick_frame(now, &mut self.finished);
        self.update_link();
        changed
    }

    /// Whether the graph runs an animation that ends by itself (not one
    /// looping forever, which no test step waits for).
    #[cfg(feature = "dev")]
    pub(crate) fn finishing(&self) -> bool {
        self.graph.is_finishing()
    }

    pub(crate) fn take_finished(&mut self) -> Vec<Finished> {
        std::mem::take(&mut self.finished)
    }

    /// Monotonic stamp incremented whenever an animation driver or settling
    /// snap starts or ends (`Graph::drivers_epoch`).
    pub(crate) fn drivers_epoch(&self) -> u64 {
        self.graph.drivers_epoch()
    }

    /// Records every node in `candidates` currently driven by a running
    /// animation or settling snap into `active` in one reachability pass.
    pub(crate) fn collect_animating_nodes(
        &self,
        candidates: &FxHashSet<NodeId>,
        active: &mut FxHashSet<NodeId>,
        scratch: &mut ReachScratch,
    ) {
        collect_animating_nodes_in_graph(&self.graph, candidates, active, scratch);
    }

    fn update_link(&mut self) {
        let animating = self.graph.is_animating();
        if animating {
            let rate = self.graph.frame_rate();
            if rate != self.rate {
                self.rate = rate;
                self.link.set_rate(rate);
            }
        }
        self.link.set_running(animating);
    }

    /// Its link rests while the scene is in the background
    /// ([`Link::suspend`]).
    pub(crate) fn suspend(&self, suspended: bool) {
        self.link.suspend(suspended);
    }
}

/// A paused display link calling `frame:` on `target` for JS frame requests
/// and for rechecking a backdrop blocked by a finite native animation.
pub(crate) fn frame_link(target: &EventTarget) -> Link {
    // SAFETY: `frame:` is implemented by `EventTarget`.
    unsafe { Link::new(target, sel!(frame:)) }
}

/// Has `link` fire at the screen's `maximumFramesPerSecond` (120 Hz on
/// ProMotion), at least 80 there: animations, scroll-driven values and JS
/// frames move at the rate the system's own scrolling does.
pub(crate) fn full_rate(link: &CADisplayLink) {
    set_rate(link, None);
}

/// Has `link` fire at `rate` Hz ([`rate_range`]).
fn set_rate(link: &CADisplayLink, rate: Option<f32>) {
    link.setPreferredFrameRateRange(rate_range(rate));
}

/// The frame rates to ask for to run at `rate` Hz (`None`: the screen's
/// highest): `rate` within the screen's as the preferred and the highest,
/// and at least 80 Hz below it on a faster screen or the rate itself on a
/// slower one, so a request of 30 Hz is honored.
pub(crate) fn rate_range(rate: Option<f32>) -> CAFrameRateRange {
    // The main screen: the links are made before the surface is in a
    // window, and every iOS device has one screen rate.
    #[allow(deprecated)]
    let max = MainThreadMarker::new()
        .map_or(60, |mtm| UIScreen::mainScreen(mtm).maximumFramesPerSecond())
        .max(1) as f32;
    let preferred = rate.map_or(max, |rate| rate.clamp(1.0, max));
    CAFrameRateRange {
        minimum: preferred.min(80.0),
        maximum: preferred,
        preferred,
    }
}

fn collect_animating_nodes_in_graph(
    graph: &Graph,
    candidates: &FxHashSet<NodeId>,
    active: &mut FxHashSet<NodeId>,
    scratch: &mut ReachScratch,
) {
    active.clear();
    if candidates.is_empty() || !graph.is_animating() {
        return;
    }
    graph.any_animating_reachable(scratch, |node| {
        if candidates.contains(&node) {
            active.insert(node);
            if active.len() == candidates.len() {
                return true;
            }
        }
        false
    });
}

#[cfg(test)]
mod tests {
    use nsh_core::animation::{
        AnimationOp, Composite, Driver, Easing, Graph, Operand, ReachScratch,
    };
    use rustc_hash::FxHashSet;

    use super::{Link, collect_animating_nodes_in_graph};

    /// In the background no link fires, one started there included; back in
    /// the foreground those that run go on, and only those.
    #[test]
    fn a_link_rests_in_the_background_and_goes_on_after() {
        let target = objc2_foundation::NSObject::new();
        // SAFETY: the link never fires: no run loop turns in this test.
        let link = unsafe { Link::new(&target, objc2::sel!(description)) };
        assert!(link.is_paused(), "made at rest");
        link.set_running(true);
        assert!(!link.is_paused());
        link.suspend(true);
        assert!(link.is_paused(), "resting in the background");
        link.set_running(false);
        link.set_running(true);
        assert!(link.is_paused(), "started in the background");
        link.suspend(false);
        assert!(!link.is_paused(), "back in the foreground");
        link.suspend(true);
        link.set_running(false);
        link.suspend(false);
        assert!(link.is_paused(), "stopped in the background");
    }

    #[test]
    fn per_node_reachability_settles_finite_timing_alongside_endless_loop() {
        let mut graph = Graph::new_tracked();
        let mut finished = Vec::new();
        let mut scratch = ReachScratch::default();
        let mut active = FxHashSet::default();
        for node in [1, 2] {
            graph.apply(AnimationOp::CreateValue { node, value: 0.0 }, &mut finished);
        }
        // Node 1 (e.g. opacity): endless pulsing loop on the same view.
        graph.apply(
            AnimationOp::StartComposite {
                animation: 10,
                key: 1,
                spec: Composite::Loop {
                    child: Box::new(Composite::Run {
                        node: 1,
                        driver: Driver::Timing {
                            to: 1.0,
                            duration_ms: 400.0,
                            easing: Easing::Linear,
                            delay_ms: 0.0,
                            frame_rate: None,
                        },
                    }),
                    iterations: None,
                    reset: true,
                },
            },
            &mut finished,
        );
        // Node 2 (e.g. translateY on the same view): finite 200ms timing.
        graph.apply(
            AnimationOp::Start {
                node: 2,
                animation: 20,
                driver: Driver::Timing {
                    to: 1.0,
                    duration_ms: 200.0,
                    easing: Easing::Linear,
                    delay_ms: 0.0,
                    frame_rate: None,
                },
            },
            &mut finished,
        );
        let candidates: FxHashSet<_> = [1, 2].into_iter().collect();

        // First tick starts the loop child leaf; second frame at 1/60s avoids
        // FIRST_FRAME_STALL (50ms) so start stays at 0.0.
        graph.tick_frame(0.0, &mut finished);
        let running_epoch = graph.drivers_epoch();
        graph.tick_frame(1.0 / 60.0, &mut finished);
        graph.tick_frame(0.10, &mut finished);
        assert!(finished.is_empty());
        assert_eq!(graph.drivers_epoch(), running_epoch);
        collect_animating_nodes_in_graph(&graph, &candidates, &mut active, &mut scratch);
        assert!(active.contains(&1) && active.contains(&2));

        // At t = 0.25s: finite timing settles and bumps drivers_epoch; loop stays active.
        graph.tick_frame(0.25, &mut finished);
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].animation, 20);
        assert!(graph.drivers_epoch() > running_epoch);
        collect_animating_nodes_in_graph(&graph, &candidates, &mut active, &mut scratch);
        assert!(active.contains(&1), "endless loop remains active");
        assert!(
            !active.contains(&2),
            "finite timing settled independently on the same view"
        );

        // Across loop wrap-arounds (0.45s, 0.85s) and steady frames within a pass (0.55s):
        // no Finished events, loop node stays active so it never flushes.
        finished.clear();
        graph.tick_frame(0.45, &mut finished);
        let iter2_epoch = graph.drivers_epoch();
        graph.tick_frame(0.55, &mut finished);
        assert_eq!(graph.drivers_epoch(), iter2_epoch);
        graph.tick_frame(0.85, &mut finished);
        assert!(finished.is_empty());
        collect_animating_nodes_in_graph(&graph, &candidates, &mut active, &mut scratch);
        assert!(active.contains(&1));
    }

    #[test]
    fn diff_clamp_snap_settles_via_drivers_epoch_without_finished_event() {
        let mut graph = Graph::new_tracked();
        let mut finished = Vec::new();
        let mut scratch = ReachScratch::default();
        let mut active = FxHashSet::default();
        graph.apply(
            AnimationOp::CreateValue {
                node: 1,
                value: 0.0,
            },
            &mut finished,
        );
        graph.apply(
            AnimationOp::CreateDiffClamp {
                node: 2,
                input: 1,
                min: Operand::Const(0.0),
                max: Operand::Const(100.0),
                snap: true,
            },
            &mut finished,
        );
        let candidates: FxHashSet<_> = [2].into_iter().collect();
        graph.set(1, 80.0, &mut finished);
        let before = graph.drivers_epoch();
        assert!(graph.settle(1));
        let snapping = graph.drivers_epoch();
        assert!(snapping > before);

        graph.tick_frame(2.0, &mut finished);
        graph.tick_frame(2.0 + 1.0 / 60.0, &mut finished);
        graph.tick_frame(2.10, &mut finished);
        assert!(finished.is_empty());
        assert_eq!(graph.drivers_epoch(), snapping);
        collect_animating_nodes_in_graph(&graph, &candidates, &mut active, &mut scratch);
        assert!(active.contains(&2), "snap stays active mid-flight");

        graph.tick_frame(2.25, &mut finished);
        assert!(
            finished.is_empty(),
            "diffClamp snap emits no Finished event"
        );
        assert!(
            graph.drivers_epoch() > snapping,
            "snap completion bumps drivers_epoch"
        );
        collect_animating_nodes_in_graph(&graph, &candidates, &mut active, &mut scratch);
        assert!(
            !active.contains(&2),
            "snap is no longer active once settled"
        );
    }
}
