//! The deadline of a `fetch` on `NSURLSession`. The system's own
//! (`timeoutInterval`) runs whenever nothing arrives, so it also ends a body
//! that is quiet for a minute (an event stream, a model that thinks), and a
//! task keeps the one it started with. So requests go without it
//! ([`no_timeout`]), and the network stacks end the ones whose response has
//! not begun themselves ([`HeadDeadline`], [`watch`]).
//!
//! A session reports the head of a `text/plain` response, or of one without
//! a type, once enough of the body is there to guess the type from, and says
//! nothing of it before: such a response begins when its head is
//! reported. With `X-Content-Type-Options: nosniff` that is at once.

use std::time::{Duration, Instant};

use dispatch2::{DispatchQoS, DispatchQueue, DispatchTime, GlobalQueueIdentifier};
use objc2::rc::Retained;
use objc2_foundation::{NSMutableURLRequest, NSURLSessionTask};

/// What a request that ran into its deadline fails with, as the system
/// words it.
pub const TIMED_OUT: &str = "The request timed out.";

/// The longest a request may take as a whole by default
/// (`timeoutIntervalForResource`): seven days.
const WHOLE: f64 = 7.0 * 24.0 * 60.0 * 60.0;

/// Takes the system's deadline for the next bytes off `request`.
pub fn no_timeout(request: &NSMutableURLRequest) {
    request.setTimeoutInterval(WHOLE);
}

/// A task whose response has not begun, and since when nothing of it moved.
pub struct HeadDeadline {
    task: Retained<NSURLSessionTask>,
    limit: Duration,
    moved: Instant,
}

// SAFETY: NSURLSessionTask is thread-safe (`cancel`).
unsafe impl Send for HeadDeadline {}

impl HeadDeadline {
    /// `task`, about to start, may go without moving for `limit`.
    pub fn new(task: Retained<NSURLSessionTask>, limit: Duration) -> Self {
        Self {
            task,
            limit,
            moved: Instant::now(),
        }
    }

    /// The task moved: a part of its body was sent, or it was redirected.
    pub fn moved(&mut self) {
        self.moved = Instant::now();
    }

    /// How long until the deadline; `None` once it passed.
    pub fn left(&self) -> Option<Duration> {
        self.limit
            .checked_sub(self.moved.elapsed())
            .filter(|left| !left.is_zero())
    }

    /// The task.
    pub fn task(&self) -> &NSURLSessionTask {
        &self.task
    }
}

/// Runs `check` after `delay`, and again after each delay it returns.
pub fn watch(delay: Duration, check: impl Fn() -> Option<Duration> + Send + 'static) {
    let when = DispatchTime::NOW.time(delay.as_nanos() as i64);
    DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
        DispatchQoS::Utility,
    ))
    .after(when, move || {
        if let Some(left) = check() {
            watch(left, check);
        }
    })
    .ok();
}
