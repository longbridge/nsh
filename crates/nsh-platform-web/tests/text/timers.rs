//! Host tests for the web backend's manual-clock timers (`src/browser/timers.rs`).

use std::{
    cmp::Reverse,
    time::{Duration, SystemTime},
};

use nsh_core::time::Clock;

mod values {
    use std::cell::RefCell;

    use nsh_core::element::PropError;

    thread_local! {
        pub(super) static CALLS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
        static ARRAYS: RefCell<Vec<Vec<Value>>> = const { RefCell::new(Vec::new()) };
        static NUMBERS: RefCell<Vec<f64>> = const { RefCell::new(Vec::new()) };
    }

    /// Minimal stand-in for `browser::values::Value` on the host.
    /// Encoding:
    /// - `0`: undefined / falsy
    /// - `1..1_000_000`: callback tag (recorded by `call`)
    /// - `1_000_000..2_000_000`: index into `NUMBERS`
    /// - `2_000_000..`: index into `ARRAYS`
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub(super) struct Value(pub(super) u32);

    const NUM_BASE: u32 = 1_000_000;
    const ARR_BASE: u32 = 2_000_000;

    impl Value {
        pub(super) fn callback(tag: u32) -> Self {
            Self(tag)
        }

        pub(super) fn number(n: f64) -> Self {
            NUMBERS.with(|nums| {
                let mut nums = nums.borrow_mut();
                let idx = nums.len() as u32;
                nums.push(n);
                Self(NUM_BASE + idx)
            })
        }

        pub(super) fn array(items: impl IntoIterator<Item = Value>) -> Result<Self, PropError> {
            ARRAYS.with(|arrs| {
                let mut arrs = arrs.borrow_mut();
                let idx = arrs.len() as u32;
                arrs.push(items.into_iter().collect());
                Ok(Self(ARR_BASE + idx))
            })
        }

        pub(super) fn index(&self, i: usize) -> Result<Self, PropError> {
            ARRAYS.with(|arrs| {
                let arrs = arrs.borrow();
                let list = arrs
                    .get((self.0.saturating_sub(ARR_BASE)) as usize)
                    .ok_or_else(|| PropError("not an array".into()))?;
                Ok(list.get(i).cloned().unwrap_or(Value(0)))
            })
        }

        pub(super) fn as_number(&self) -> Option<f64> {
            if self.0 >= NUM_BASE && self.0 < ARR_BASE {
                NUMBERS.with(|nums| nums.borrow().get((self.0 - NUM_BASE) as usize).copied())
            } else {
                None
            }
        }

        pub(super) fn truthy(&self) -> bool {
            match self.as_number() {
                Some(n) => n != 0.0 && !n.is_nan(),
                None => self.0 != 0,
            }
        }

        pub(super) fn call(&self, _this: &Value, _args: &Value) -> Result<Value, PropError> {
            CALLS.with(|calls| calls.borrow_mut().push(self.0));
            Ok(Value(0))
        }
    }

    pub(super) fn invoke(_op: u32, _a: u32, _b: u32, _c: u32, _d: f64) {}

    pub(super) fn take_calls() -> Vec<u32> {
        CALLS.with(|calls| std::mem::take(&mut *calls.borrow_mut()))
    }
}

#[path = "../../src/browser/timers.rs"]
#[allow(dead_code, unused_imports)]
mod inner;

use inner::{MAX_DELAY, MIN_STALE, Timers};
use values::Value;

fn set_timer(timers: &Timers, tag: u32, ms: f64, repeat: bool) -> u32 {
    let args = Value::array([
        Value::callback(tag),
        Value::number(ms),
        Value::number(if repeat { 1.0 } else { 0.0 }),
    ])
    .unwrap();
    timers.call(1003, &args).unwrap().as_number().unwrap() as u32
}

fn clear_timer(timers: &Timers, id: u32) {
    let args = Value::array([Value::number(f64::from(id))]).unwrap();
    timers.call(1004, &args).unwrap();
}

#[test]
fn cancel_compacts_stale_heap_entries_behind_live_interval() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let timers = Timers::default();
    timers.set_clock(clock.clone());
    let _ = values::take_calls();

    // A short live interval sits at the front of the heap while far-off
    // timers are repeatedly scheduled and cancelled behind it.
    let interval = set_timer(&timers, 1, 10.0, true);
    let mut peak = 0;
    for i in 0..2000_u32 {
        let id = set_timer(&timers, 100 + i, 60_000.0, false);
        clear_timer(&timers, id);
        peak = peak.max(timers.heap.borrow().len());
    }
    assert!(
        peak <= MIN_STALE + 2,
        "heap grew to {peak} entries for 1 live timer"
    );

    let at = clock.now() + Duration::from_millis(10);
    clock.advance_to(at);
    timers.run(at);
    assert_eq!(values::take_calls(), vec![1]);
    assert_eq!(timers.timers.borrow().len(), 1);
    assert_eq!(timers.next_deadline(), Some(at + Duration::from_millis(10)));
    assert!(timers.heap.borrow().len() <= MIN_STALE + 1);

    clear_timer(&timers, interval);
    assert_eq!(timers.next_deadline(), None);
}

#[test]
fn cancel_compaction_keeps_equal_deadline_order() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let timers = Timers::default();
    timers.set_clock(clock.clone());
    let _ = values::take_calls();

    let at = clock.now();
    let mut ids = Vec::new();
    for i in 1..=200_u32 {
        ids.push((i, set_timer(&timers, i, 0.0, false)));
    }
    let interval = set_timer(&timers, 999, 10.0, true);
    // Force every timer onto the same deadline so order depends on id.
    {
        let mut heap = timers.heap.borrow_mut();
        *heap = heap
            .drain()
            .map(|Reverse((_, id))| Reverse((at, id)))
            .collect();
    }

    let mut expected_tags = Vec::new();
    for (idx, &(tag, id)) in ids.iter().enumerate() {
        if idx % 10 == 0 {
            expected_tags.push(tag);
        } else {
            clear_timer(&timers, id);
        }
    }
    let live = timers.timers.borrow().len();
    assert_eq!(live, expected_tags.len() + 1);
    let stale = timers.heap.borrow().len() - live;
    assert!(
        stale <= MIN_STALE.max(2 * live),
        "{stale} stale entries for {live} live timers"
    );

    expected_tags.push(999);
    timers.run(at);
    assert_eq!(values::take_calls(), expected_tags);
    assert!(timers.timers.borrow().contains_key(&interval));
    assert_eq!(timers.next_deadline(), Some(at + Duration::from_millis(10)));
    assert_eq!(timers.heap.borrow().len(), 1);
    timers.clear();
}

#[test]
fn large_and_non_finite_delays_do_not_panic() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let timers = Timers::default();
    timers.set_clock(clock.clone());
    let start = clock.now();

    // Huge finite values clamp to MAX_DELAY instead of panicking in
    // `Duration::from_secs_f64` or overflowing `Instant`.
    let huge = set_timer(&timers, 1, f64::MAX, false);
    assert_eq!(timers.next_deadline(), Some(start + MAX_DELAY));
    clear_timer(&timers, huge);

    let big = set_timer(&timers, 2, 1e308, false);
    assert_eq!(timers.next_deadline(), Some(start + MAX_DELAY));
    clear_timer(&timers, big);

    // Non-finite and negative delays resolve to zero.
    for ms in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -10.0, 0.0] {
        let id = set_timer(&timers, 3, ms, false);
        assert_eq!(timers.next_deadline(), Some(start));
        clear_timer(&timers, id);
    }

    // Normal positive delays keep their exact duration.
    let normal = set_timer(&timers, 4, 25.0, false);
    assert_eq!(
        timers.next_deadline(),
        Some(start + Duration::from_millis(25))
    );
    clear_timer(&timers, normal);
}
