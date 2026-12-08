//! Pointer latency probe (measurement only, T-14074): `NSH_POINTER_LATENCY=1`
//! logs, every 200 samples, how long a mouse move takes from the event's
//! timestamp to the Core Animation commit of the frame that applied the
//! engine's answer to it, split into:
//!
//! - `deliver`: event timestamp → the main thread handles it (AppKit's
//!   delivery and coalescing, the main thread being busy);
//! - `engine`: handled → the first batch after it is applied in a display
//!   link tick (the engine thread round trip and the wait for the tick);
//! - `commit`: applied → the frame's transaction is committed;
//! - `total`: event timestamp → commit;
//! - `shown`: event timestamp → the frame's target timestamp, when the
//!   display link expects it on screen (render server and scan-out after
//!   the commit are not measured).
//!
//! One move is followed at a time: the first one after the last sample, so
//! a sample is the latency of the oldest unanswered move. An app where only
//! the pointer changes the screen gives clean samples; animations elsewhere
//! answer moves early.
//!
//! `NSH_POINTER_LATENCY=2` also prints every sample as `nsh::latency-sample
//! deliver engine commit total shown` (ms), for percentiles over a whole run.
//!
//! `NSH_MOUSE_COALESCING=0` turns AppKit's mouse coalescing off at launch
//! (`+[NSEvent setMouseCoalescingEnabled:NO]`): every move is delivered.
//!
//! Both are off without the variables and cost one thread-local check.

use std::cell::{Cell, RefCell};
use std::sync::OnceLock;

use objc2_app_kit::NSEvent;

const REPORT_EVERY: usize = 200;

fn level() -> u8 {
    static LEVEL: OnceLock<u8> = OnceLock::new();
    *LEVEL.get_or_init(|| match std::env::var("NSH_POINTER_LATENCY").as_deref() {
        Ok("1") => 1,
        Ok("2") => 2,
        _ => 0,
    })
}

fn enabled() -> bool {
    level() > 0
}

/// Applies `NSH_MOUSE_COALESCING=0` (call once, at launch).
pub(crate) fn configure() {
    if std::env::var("NSH_MOUSE_COALESCING").is_ok_and(|v| v == "0") {
        NSEvent::setMouseCoalescingEnabled(false);
        log::info!(target: "nsh::latency", "mouse coalescing off");
    }
}

#[derive(Clone, Copy)]
struct Pending {
    event: f64,
    handled: f64,
    applied: Option<f64>,
}

#[derive(Default)]
struct Samples {
    deliver: Vec<f64>,
    engine: Vec<f64>,
    commit: Vec<f64>,
    total: Vec<f64>,
    shown: Vec<f64>,
    moves: usize,
}

thread_local! {
    static PENDING: Cell<Option<Pending>> = const { Cell::new(None) };
    static SAMPLES: RefCell<Samples> = RefCell::new(Samples::default());
}

fn now() -> f64 {
    objc2_quartz_core::CACurrentMediaTime()
}

/// A mouse move (or drag) reached the main thread. `NSEvent.timestamp` and
/// `CACurrentMediaTime` are both seconds of `mach_absolute_time`.
pub(crate) fn moved(event: &NSEvent) {
    if !enabled() {
        return;
    }
    SAMPLES.with_borrow_mut(|s| s.moves += 1);
    PENDING.with(|p| {
        if p.get().is_none() {
            p.set(Some(Pending { event: event.timestamp(), handled: now(), applied: None }));
        }
    });
}

/// A tick applied at least one batch.
pub(crate) fn applied() {
    if !enabled() {
        return;
    }
    PENDING.with(|p| {
        if let Some(mut pending) = p.get()
            && pending.applied.is_none()
        {
            pending.applied = Some(now());
            p.set(Some(pending));
        }
    });
}

/// A frame's transaction was committed; `target` is when the display link
/// expects it on screen.
pub(crate) fn committed(target: f64) {
    if !enabled() {
        return;
    }
    let Some(Pending { event, handled, applied: Some(applied) }) = PENDING.with(|p| p.get()) else {
        return;
    };
    PENDING.with(|p| p.set(None));
    let committed = now();
    let ms = |a: f64, b: f64| (b - a) * 1000.0;
    if level() == 2 {
        eprintln!(
            "nsh::latency-sample {:.3} {:.3} {:.3} {:.3} {:.3}",
            ms(event, handled),
            ms(handled, applied),
            ms(applied, committed),
            ms(event, committed),
            ms(event, target)
        );
    }
    SAMPLES.with_borrow_mut(|s| {
        s.deliver.push(ms(event, handled));
        s.engine.push(ms(handled, applied));
        s.commit.push(ms(applied, committed));
        s.total.push(ms(event, committed));
        s.shown.push(ms(event, target));
        if s.total.len() >= REPORT_EVERY {
            report(s);
            *s = Samples::default();
        }
    });
}

fn report(s: &mut Samples) {
    let mut line = format!("n {} moves {}", s.total.len(), s.moves);
    for (name, v) in [
        ("deliver", &mut s.deliver),
        ("engine", &mut s.engine),
        ("commit", &mut s.commit),
        ("total", &mut s.total),
        ("shown", &mut s.shown),
    ] {
        v.sort_by(f64::total_cmp);
        let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
        let mean = v.iter().sum::<f64>() / v.len() as f64;
        line.push_str(&format!(
            " {name} {mean:.2}/{:.2}/{:.2}/{:.2}",
            at(0.5),
            at(0.95),
            at(0.99)
        ));
    }
    // stderr as well: a probe run reads it without a logger set up.
    eprintln!("nsh::latency {line}");
    log::info!(target: "nsh::latency", "{line}");
}
