//! What stops the app's code: the engine's stop, a call over its time
//! budget, the heap's limit, too many changes at once ([`Limits`]). ts-lite
//! asks [`Budget::why_stop`] now and then while code runs.

use std::{
    cell::{Cell, RefCell},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use nsh_core::{js::Limits, time::Instant};

/// The time of the call that runs, and whether the app was stopped for good.
pub(crate) struct Budget {
    limits: Limits,
    /// Set when the engine stops: what runs then ends, reported to nobody.
    stop: Option<Arc<AtomicBool>>,
    /// When the running call is over its budget, and the budget.
    deadline: Cell<Option<(Instant, Duration)>>,
    /// The running call went over its budget.
    tripped: Cell<Option<Duration>>,
    /// Why no code of the app runs any more.
    fatal: RefCell<Option<String>>,
    /// See [`Budget::cut_off`].
    cut_off: Cell<bool>,
}

impl Default for Budget {
    fn default() -> Self {
        Self::new(Limits::standalone(), None)
    }
}

impl Budget {
    pub(crate) fn new(limits: Limits, stop: Option<Arc<AtomicBool>>) -> Self {
        Self {
            limits,
            stop,
            deadline: Cell::new(None),
            tripped: Cell::new(None),
            fatal: RefCell::new(None),
            cut_off: Cell::new(false),
        }
    }

    /// A call begins, with the budget `budget` (`Duration::MAX`: none).
    fn begin(&self, budget: Duration) {
        self.tripped.set(None);
        self.deadline.set(
            nsh_core::time::now()
                .checked_add(budget)
                .filter(|_| budget != Duration::MAX)
                .map(|at| (at, budget)),
        );
    }

    /// Running the app's top level begins.
    pub(crate) fn begin_load(&self) {
        self.begin(self.limits.load_budget);
    }

    /// A call into the app begins; `false` once it was stopped.
    pub(crate) fn begin_call(&self) -> bool {
        if self.fatal.borrow().is_some() {
            return false;
        }
        if self.limits.call_budget != Duration::MAX || self.deadline.get().is_some() {
            self.begin(self.limits.call_budget);
        }
        true
    }

    /// Whether the engine stops.
    pub(crate) fn stopping(&self) -> bool {
        self.stop
            .as_ref()
            .is_some_and(|stop| stop.load(Ordering::Relaxed))
    }

    /// Code of the app was cut off because the engine stops.
    pub(crate) fn cut_off(&self) -> bool {
        self.cut_off.get()
    }

    /// Stops the app for `reason` (the first one stays).
    pub(crate) fn stop(&self, reason: String) {
        self.fatal.borrow_mut().get_or_insert(reason);
    }

    pub(crate) fn fatal(&self) -> Option<String> {
        self.fatal.borrow().clone()
    }

    /// Why the running code has to end, if it has; `ops`: the changes it
    /// has made.
    pub(crate) fn why_stop(&self, ops: usize) -> Option<String> {
        if self.stopping() {
            self.cut_off.set(true);
            return Some("the app was stopped".to_owned());
        }
        if ops > self.limits.max_op_values {
            self.stop(format!(
                "the app made more than {} changes at once and was stopped",
                self.limits.max_op_values
            ));
        }
        if let Some(reason) = self.fatal() {
            return Some(reason);
        }
        let (at, budget) = self.deadline.get()?;
        (nsh_core::time::now() >= at).then(|| {
            self.tripped.set(Some(budget));
            over_budget(budget)
        })
    }

    /// The message for `message`, what a call ended with (`interrupted`:
    /// the code was stopped, not failing); `None`: nothing to report. A
    /// heap over its limit stops the app.
    pub(crate) fn classify(&self, interrupted: bool, message: &str) -> Option<String> {
        if self.stopping() {
            return None;
        }
        if !interrupted {
            return Some(message.to_owned());
        }
        if self.tripped.take().is_none() && self.fatal.borrow().is_none() {
            let reason = format!(
                "the app ran out of memory (its heap is limited to {} MB) and was stopped",
                self.limits.memory_bytes >> 20
            );
            self.stop(reason.clone());
            return Some(format!("{reason}\n{message}"));
        }
        Some(message.to_owned())
    }

    /// The heap's limit in bytes, if any.
    pub(crate) fn max_heap(&self) -> Option<usize> {
        Some(self.limits.memory_bytes).filter(|&bytes| bytes != 0)
    }
}

fn over_budget(budget: Duration) -> String {
    format!(
        "the call ran over its budget of {} ms and was interrupted",
        budget.as_millis()
    )
}
