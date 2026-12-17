//! Views resized on one display frame after another: a divider dragged
//! between panes, a panel the app sizes itself.
//!
//! Every `setFrame:` makes AppKit work out again, at the commit, the whole
//! window's tracking areas and the region it can be dragged by, and wait
//! for the window server to take them: most of such a frame's main-thread
//! time, whatever the views draw. While sizes keep changing ([`Run`]), plain
//! views show their frames by their layers alone, as a sticky cell does
//! while its scroll view moves ([`crate::scroll::place_shifted`]). Their
//! `NSView` frames follow once the sizes rest ([`SETTLE`]), and before
//! AppKit's geometry is asked for: a press, a focus move, a hosted view or
//! an input placed ([`commit`]).

use std::cell::{Cell, RefCell};

use crate::{surface::Surface, view::NshView};

/// The longest time (seconds) between two batches that resize views for the
/// second to go on from the first: a few frames at 60 Hz, so one dropped
/// under load does not end the run.
const GAP: f64 = 0.05;

/// The batches of a run that still write `NSView` frames. A layout that
/// changes once or twice (a window opening, a panel toggled, a line added)
/// stays AppKit's throughout.
const FIRST: u32 = 2;

/// How long (seconds) sizes rest before the `NSView` frames follow.
const SETTLE: f64 = 0.1;

/// Counts the batches in a row that resized a view.
#[derive(Debug, Default)]
struct Run {
    /// Such batches so far, this one left out.
    batches: Cell<u32>,
    /// When the last one was applied (seconds).
    last: Cell<f64>,
    /// The batch being applied resized one.
    resized: Cell<bool>,
}

impl Run {
    /// Whether the frames of a batch applied at `now` are shown by layers.
    fn holds(&self, now: f64) -> bool {
        self.batches.get() >= FIRST && now - self.last.get() <= GAP
    }

    /// A batch was applied at `now`.
    fn applied(&self, now: f64) {
        if !self.resized.replace(false) {
            return;
        }
        let goes_on = now - self.last.get() <= GAP;
        self.batches
            .set(if goes_on { self.batches.get() + 1 } else { 1 });
        self.last.set(now);
    }
}

/// A surface's views shown by their layers until their frames are written.
#[derive(Debug, Default)]
pub(crate) struct Resizing {
    run: Run,
    held: RefCell<Vec<NshView>>,
    /// A [`settle`] is scheduled.
    armed: Cell<bool>,
}

impl Resizing {
    /// A batch changed the size of a view.
    pub(crate) fn resized(&self) {
        self.run.resized.set(true);
    }

    /// Shows `view`'s new frame by its layer, if its batch goes on from
    /// others that resized views and the view can; returns whether it does.
    pub(crate) fn hold(&self, view: &NshView) -> bool {
        if view.held() {
            return true;
        }
        if !self.run.holds(now()) || !view.can_hold() {
            return false;
        }
        view.set_held(true);
        self.held.borrow_mut().push(view.clone());
        true
    }

    /// Forgets the views of a surface that stops.
    pub(crate) fn clear(&self) {
        self.held.borrow_mut().clear();
    }
}

/// A batch was applied: has the frames it held written once sizes rest.
pub(crate) fn batch_applied(surface: &Surface) {
    let resizing = &surface.resizing;
    resizing.run.applied(now());
    if !resizing.held.borrow().is_empty() && !resizing.armed.replace(true) {
        settle_in(surface.key(), SETTLE);
    }
}

/// Writes the `NSView` frames of every view of `surface` shown by its layer:
/// before anything asks AppKit where views are.
pub(crate) fn commit(surface: &Surface) {
    let held = std::mem::take(&mut *surface.resizing.held.borrow_mut());
    if held.is_empty() {
        return;
    }
    crate::surface::quiet(|| {
        for view in held {
            view.set_held(false);
            view.place();
        }
    });
}

/// A timer, not a frame callback: batches wait for the next frame while
/// one of those runs ([`Surface::defers_batches`]).
fn settle_in(key: u64, seconds: f64) {
    let ms = (seconds * 1000.0).ceil().max(1.0) as u64;
    crate::input::later(ms, move || settle(key));
}

fn settle(key: u64) {
    let Some(surface) = Surface::with_key(key) else {
        return;
    };
    let resizing = &surface.resizing;
    let left = SETTLE - (now() - resizing.run.last.get());
    if left > 0.001 {
        settle_in(key, left);
        return;
    }
    resizing.armed.set(false);
    commit(&surface);
}

fn now() -> f64 {
    objc2_quartz_core::CACurrentMediaTime()
}

#[cfg(test)]
mod tests {
    use super::{GAP, Run};

    fn batch(run: &Run, at: f64, resizes: bool) -> bool {
        let holds = run.holds(at);
        if resizes {
            run.resized.set(true);
        }
        run.applied(at);
        holds
    }

    #[test]
    fn a_run_of_resizes_is_held_after_its_first_batches() {
        let run = Run::default();
        let frame = 1.0 / 120.0;
        let held: Vec<bool> = (0..5)
            .map(|i| batch(&run, 10.0 + f64::from(i) * frame, true))
            .collect();
        assert_eq!(held, [false, false, true, true, true]);
    }

    #[test]
    fn a_pause_ends_the_run() {
        let run = Run::default();
        for i in 0..4 {
            batch(&run, 10.0 + f64::from(i) * 0.01, true);
        }
        assert!(!batch(&run, 10.03 + GAP * 2.0, true));
        assert!(!batch(&run, 10.04 + GAP * 2.0, true));
        assert!(batch(&run, 10.05 + GAP * 2.0, true));
    }

    #[test]
    fn batches_that_resize_nothing_do_not_make_a_run() {
        let run = Run::default();
        for i in 0..20 {
            assert!(!batch(&run, 10.0 + f64::from(i) * 0.01, false));
        }
    }
}
