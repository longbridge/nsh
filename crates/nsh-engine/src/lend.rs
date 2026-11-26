//! The engine's state lent to JS while JS runs, for `ref.measureNow()`.
//!
//! The engine calls JS with its state borrowed mutably (an event's
//! dispatch, a timer, a reply): JS cannot reach the core then. A
//! synchronous measurement must apply what JS queued and lay it out before
//! returning, so the engine lends the state for the length of each call
//! into JS ([`Lend::run`]): the caller hands its `&mut` over and cannot use
//! it until the call returns, and the measurement, made from inside that
//! call, is its only user meanwhile ([`Lend::measure`]).

use std::{cell::Cell, ptr::NonNull};

use nsh_core::{Measurement, NodeId, Op};

/// What JS can ask of the lent state.
pub(crate) trait LayOut {
    /// Applies the ops taken before `ops` and not applied yet, then `ops`,
    /// lays the result out ([`nsh_core::Core::lay_out_now`]) and measures
    /// node `id`.
    fn measure_now(&mut self, ops: Vec<Op>, id: NodeId) -> Option<Measurement>;
}

/// The state lent to the JS running now, if any.
#[derive(Default)]
pub(crate) struct Lend(Cell<Option<NonNull<dyn LayOut>>>);

impl Lend {
    /// Runs `f`, a call into JS, with `state` lent to it.
    pub(crate) fn run<R>(&self, state: &mut (dyn LayOut + 'static), f: impl FnOnce() -> R) -> R {
        // A nested call (JS calling into the engine calling JS) lends the
        // same state again; the outer lend is back once it returns.
        struct Restore<'a>(&'a Lend, Option<NonNull<dyn LayOut>>);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.0.0.set(self.1);
            }
        }
        let _restore = Restore(self, self.0.replace(Some(NonNull::from(state))));
        f()
    }

    /// Measures node `id` after applying `ops`, with the lent state; `ops`
    /// back when no state is lent (JS runs outside an engine call: the
    /// caller keeps them queued) or a measurement is under way.
    pub(crate) fn measure(&self, ops: Vec<Op>, id: NodeId) -> Result<Option<Measurement>, Vec<Op>> {
        // Taken while it measures: the measurement runs no JS, and a
        // reentry would alias the state.
        let Some(state) = self.0.take() else {
            return Err(ops);
        };
        // SAFETY: `run` made `state` from a `&mut` its caller handed over
        // for the call into JS this runs inside of (the lend is cleared
        // when that call returns, by `Restore`), so the state is alive and
        // nothing else uses it until then; taking it out of the cell keeps
        // this the only use.
        let measured = unsafe { (*state.as_ptr()).measure_now(ops, id) };
        self.0.set(Some(state));
        Ok(measured)
    }
}
