//! LOCAL BENCH ONLY (T-J0193/T-J0194, not for a PR): drives a window resize
//! like a drag of its right edge, timing each step on the main thread and
//! splitting it into phases.
//! NSH_RESIZE_BENCH=<delay_ms>:<steps>[:nolive][:<step_ms>] NSH_RESIZE_BENCH_OUT=<file>
use std::{
    io::Write,
    sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Instant,
};

use objc2::{Message, msg_send, rc::Retained};
use objc2_app_kit::NSWindow;
use objc2_quartz_core::CATransaction;

static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

pub(crate) fn now_ns() -> u64 {
    EPOCH.elapsed().as_nanos() as u64
}

/// Main thread: time blocked in `recv_deadline` of `await_layout`.
pub(crate) static WAIT: AtomicU64 = AtomicU64::new(0);
/// Main thread: time handling messages (batches applied) in `await_layout`.
pub(crate) static HANDLE: AtomicU64 = AtomicU64::new(0);
/// Main thread: whole `await_layout`.
pub(crate) static AWAIT: AtomicU64 = AtomicU64::new(0);
/// Main thread: whole `Surface::resized`.
pub(crate) static RESIZED: AtomicU64 = AtomicU64::new(0);
/// Main thread: batches applied in `await_layout`.
pub(crate) static BATCHES: AtomicU64 = AtomicU64::new(0);
/// Main thread: items in those batches.
pub(crate) static ITEMS: AtomicU64 = AtomicU64::new(0);
/// `await_layout` hit its deadline / was skipped as late.
pub(crate) static LATE: AtomicU64 = AtomicU64::new(0);
pub(crate) static SKIPPED: AtomicU64 = AtomicU64::new(0);
/// Engine thread: time in `prerender` and when the first submit of the step began.
pub(crate) static PRERENDER: AtomicU64 = AtomicU64::new(0);
pub(crate) static FIRST_SUBMIT: AtomicU64 = AtomicU64::new(0);
/// Main thread: when `control.resize` was called in the step.
pub(crate) static RESIZE_AT: AtomicU64 = AtomicU64::new(0);
/// Main thread: drains of the main queue (outside await_layout) and their time.
pub(crate) static DRAINS: AtomicU64 = AtomicU64::new(0);
pub(crate) static DRAIN_T: AtomicU64 = AtomicU64::new(0);

pub(crate) fn add(a: &AtomicU64, start: Instant) {
    a.fetch_add(start.elapsed().as_nanos() as u64, Relaxed);
}

pub(crate) fn submit_started() {
    let t = now_ns();
    let _ = FIRST_SUBMIT.compare_exchange(0, t, Relaxed, Relaxed);
}

/// `NSH_RESIZE_LOG=<file>`: one line per handled resize, for a real drag:
/// `at_ms dur_ms items` (at since the first resize, items applied in it).
pub(crate) fn log_resize(at: u64, start: Instant) {
    use std::sync::Mutex;
    static LOG: LazyLock<Option<Mutex<std::fs::File>>> = LazyLock::new(|| {
        let path = std::env::var("NSH_RESIZE_LOG").ok()?;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()
            .map(Mutex::new)
    });
    let Some(log) = LOG.as_ref() else { return };
    let dur = start.elapsed().as_nanos() as u64;
    let mut f = log.lock().unwrap();
    let _ = writeln!(f, "{:.3} {:.3} {}", ms(at), ms(dur), ITEMS.load(Relaxed));
}

struct W(Retained<NSWindow>);
unsafe impl Send for W {}

pub(crate) fn start(window: &NSWindow) {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Ok(spec) = std::env::var("NSH_RESIZE_BENCH") else {
        return;
    };
    if STARTED.swap(true, Relaxed) {
        return;
    }
    LazyLock::force(&EPOCH);
    let mut it = spec.split(':');
    let delay: u64 = it.next().and_then(|s| s.parse().ok()).unwrap_or(8000);
    let steps: usize = it.next().and_then(|s| s.parse().ok()).unwrap_or(600);
    let live = it.next() != Some("nolive");
    let every: u64 = it.next().and_then(|s| s.parse().ok()).unwrap_or(8);
    let w = W(window.retain());
    crate::surface::after(delay, move || {
        let w = w;
        let window = target(w.0);
        let base = window.frame();
        eprintln!(
            "nsh resize bench: window {:?} {}x{}",
            window.title(),
            base.size.width,
            base.size.height
        );
        let view = window.contentView().unwrap();
        if live {
            for v in all_views(&view) {
                let _: () = unsafe { msg_send![&*v, viewWillStartLiveResize] };
            }
        }
        step(
            W(window),
            base,
            0,
            steps,
            live,
            every,
            Vec::with_capacity(steps),
        );
    });
}

/// The window the app's content is in: a `currentWindow()` app shows it
/// in an implicitly opened `main` window, not the root's (T-J0195). Picks
/// the largest visible window; `NSH_RESIZE_BENCH_ROOT=1` keeps the root's.
fn target(root: Retained<NSWindow>) -> Retained<NSWindow> {
    if std::env::var_os("NSH_RESIZE_BENCH_ROOT").is_some() {
        return root;
    }
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return root;
    };
    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    let area = |w: &NSWindow| {
        let f = w.frame();
        f.size.width * f.size.height
    };
    app.windows()
        .iter()
        .filter(|w| w.isVisible())
        .max_by(|a, b| area(a).total_cmp(&area(b)))
        .unwrap_or(root)
}

fn all_views(v: &objc2_app_kit::NSView) -> Vec<Retained<objc2_app_kit::NSView>> {
    let mut out = vec![v.retain()];
    for s in v.subviews().iter() {
        out.extend(all_views(&s));
    }
    out
}

const ALL: [&AtomicU64; 14] = [
    &WAIT,
    &HANDLE,
    &AWAIT,
    &RESIZED,
    &BATCHES,
    &ITEMS,
    &LATE,
    &SKIPPED,
    &PRERENDER,
    &FIRST_SUBMIT,
    &RESIZE_AT,
    &DRAINS,
    &DRAIN_T,
    &WAIT,
];

fn ms(ns: u64) -> f64 {
    ns as f64 / 1e6
}

fn step(
    w: W,
    base: objc2_core_foundation::CGRect,
    i: usize,
    n: usize,
    live: bool,
    every: u64,
    mut rows: Vec<String>,
) {
    if i == n {
        let window = w.0;
        if live {
            for v in all_views(&window.contentView().unwrap()) {
                let _: () = unsafe { msg_send![&*v, viewDidEndLiveResize] };
            }
        }
        window.setFrame_display(base, true);
        let path = std::env::var("NSH_RESIZE_BENCH_OUT").unwrap_or("/tmp/resize-bench.txt".into());
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(
                f,
                "# live={live} every={every}ms\ni gap total setframe resized await wait handle other_setframe flush batches items late skipped prerender engine_lat drains drain_t"
            );
            for r in rows {
                let _ = writeln!(f, "{r}");
            }
        }
        return;
    }
    // Drains between steps (engine batches landing on the main queue).
    let drains = DRAINS.swap(0, Relaxed);
    let drain_t = DRAIN_T.swap(0, Relaxed);
    for a in ALL {
        a.store(0, Relaxed);
    }
    // A triangle wave of the width: 300 pt in 10 pt steps, like a drag.
    let t = i % 60;
    let dw = if t < 30 { t } else { 60 - t } as f64 * 10.0;
    let mut frame = base;
    frame.size.width -= dw;
    static LAST: AtomicU64 = AtomicU64::new(0);
    let begin = now_ns();
    let gap = begin.saturating_sub(LAST.swap(begin, Relaxed));
    let start = Instant::now();
    w.0.setFrame_display(frame, true);
    let setframe = start.elapsed().as_nanos() as u64;
    let f0 = Instant::now();
    CATransaction::flush();
    let flush = f0.elapsed().as_nanos() as u64;
    let total = start.elapsed().as_nanos() as u64;
    let resized = RESIZED.load(Relaxed);
    let first = FIRST_SUBMIT.load(Relaxed);
    let at = RESIZE_AT.load(Relaxed);
    let lat = if first > at && at > 0 { first - at } else { 0 };
    rows.push(format!(
        "{i} {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} {} {} {} {} {:.2} {:.2} {} {:.2}",
        ms(gap),
        ms(total),
        ms(setframe),
        ms(resized),
        ms(AWAIT.load(Relaxed)),
        ms(WAIT.load(Relaxed)),
        ms(HANDLE.load(Relaxed)),
        ms(setframe.saturating_sub(resized)),
        ms(flush),
        BATCHES.load(Relaxed),
        ITEMS.load(Relaxed),
        LATE.load(Relaxed),
        SKIPPED.load(Relaxed),
        ms(PRERENDER.load(Relaxed)),
        ms(lat),
        drains,
        ms(drain_t),
    ));
    crate::surface::after(every, move || step(w, base, i + 1, n, live, every, rows));
}
