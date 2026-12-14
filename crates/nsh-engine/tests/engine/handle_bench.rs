//! Benchmark of the handles Rust components keep: what one use of an
//! `AnimatedValue` or an `ElementRef` costs in a listener (setting the
//! value, setting up a timing, deriving a node made before, reading the
//! ref's node, sending it a command). Each is called 1000 times in one
//! press; the minimum of the presses, per call.
//!
//! Run with `cargo test --release -p nsh-engine --test engine bench_handles
//! -- --ignored --nocapture --test-threads=1`; the numbers are in
//! `docs/dev/performance.md`.

use std::{
    cell::{Cell, RefCell},
    hint::black_box,
    time::{Duration, Instant},
};

use nsh_base::input;
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, ROOT_ID, Size,
    element::{Root, create_root},
    prelude::*,
};

/// Calls per press.
const CALLS: u32 = 1000;
/// Presses per operation.
const ROUNDS: usize = 200;

const OPS: [&str; 5] = [
    "AnimatedValue::set",
    "AnimatedValue::timing",
    "AnimatedValue::interpolate (made before)",
    "ElementRef::node",
    "ElementRef::focus",
];

thread_local! {
    /// The view's handles, for the listener (no closure captures them, so
    /// the same code measures them as `Rc`s and as `Copy` handles).
    static HANDLES: RefCell<Option<(AnimatedValue, ElementRef)>> = const { RefCell::new(None) };
    /// The operation the next press measures, and what it took.
    static OP: Cell<usize> = const { Cell::new(0) };
    static TOOK: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// A value bound to its opacity and an input carrying a ref; a press runs
/// the operation `OP` names.
#[component]
fn Handles() -> impl IntoElement {
    let value = animated_value(0.0);
    let field = element_ref();
    let root = view()
        .flex_1()
        .bind_opacity(&value.interpolate(&[0.0, 1.0], &[0.0, 1.0]))
        .child(input().element_ref(&field))
        .on_press(run);
    HANDLES.with(|h| *h.borrow_mut() = Some((value, field)));
    root
}

fn run(_: &()) {
    HANDLES.with(|h| {
        let h = h.borrow();
        let (value, field) = h.as_ref().expect("the view ran");
        // Under an owner of their own, as in a region: what they make goes
        // with it (listeners run under none).
        let (owner, took) = create_root(|| {
            let start = Instant::now();
            match OP.get() {
                0 => (0..CALLS).for_each(|i| value.set(i as f32)),
                1 => (0..CALLS).for_each(|i| drop(value.timing(i as f32, 100.0, Easing::Linear))),
                2 => (0..CALLS)
                    .for_each(|_| _ = black_box(value.interpolate(&[0.0, 1.0], &[0.0, 1.0]))),
                3 => (0..CALLS).for_each(|_| _ = black_box(field.node())),
                _ => (0..CALLS).for_each(|_| field.focus()),
            }
            start.elapsed()
        });
        owner.dispose();
        TOOK.set(took);
    });
}

#[test]
#[ignore]
fn bench_handles() {
    let mut core = Core::new(ApproxTextEngine, Size::new(px(390.0), px(844.0)));
    core.mount_root(&Root::new::<Handles>(|| ()));
    let batch = core.commit().expect("the first frame");
    let host = batch
        .items
        .iter()
        .find_map(|i| match i {
            MountItem::Insert {
                parent: ROOT_ID,
                child,
                ..
            } => Some(*child),
            _ => None,
        })
        .expect("the root's host");
    for (op, name) in OPS.iter().enumerate() {
        OP.set(op);
        let mut best = Duration::MAX;
        for _ in 0..ROUNDS {
            assert!(core.component_event(host, EventKind::Press, &EventPayload::None));
            best = best.min(TOOK.get());
            // What the calls asked for goes out, so queues start empty.
            let _ = core.commit();
        }
        eprintln!(
            "{name}: {:.1}ns per call",
            best.as_secs_f64() * 1e9 / f64::from(CALLS)
        );
    }
}

thread_local! {
    static FAN: RefCell<Option<[Signal<i64>; 4]>> = const { RefCell::new(None) };
    static FAN_TOTAL: RefCell<Option<Memo<i64>>> = const { RefCell::new(None) };
    static FAN_EFFECTS: Cell<u64> = const { Cell::new(0) };
    static FAN_MEMOS: Cell<u64> = const { Cell::new(0) };
    static FAN_N: Cell<i64> = const { Cell::new(0) };
    static FAN_SEEN_OK: Cell<bool> = const { Cell::new(true) };
}

/// T-J0703: the Rust twin of the TSX fan-out bench.
#[component]
fn Fanout() -> impl IntoElement {
    let [a, b, c, d] = [signal(0i64), signal(0i64), signal(0i64), signal(0i64)];
    let s1 = computed(move || { FAN_MEMOS.set(FAN_MEMOS.get() + 1); a.get() + b.get() });
    let s2 = computed(move || { FAN_MEMOS.set(FAN_MEMOS.get() + 1); c.get() + d.get() });
    let total = computed(move || { FAN_MEMOS.set(FAN_MEMOS.get() + 1); s1.get() + s2.get() + a.get() });
    effect(move || { FAN_EFFECTS.set(FAN_EFFECTS.get() + 1); total.get(); });
    effect(move || { FAN_EFFECTS.set(FAN_EFFECTS.get() + 1); s1.get(); s2.get(); });
    effect(move || { FAN_EFFECTS.set(FAN_EFFECTS.get() + 1); a.get(); b.get(); c.get(); d.get(); });
    FAN.with(|f| *f.borrow_mut() = Some([a, b, c, d]));
    FAN_TOTAL.with(|f| *f.borrow_mut() = Some(total));
    view()
        .flex_1()
        .child(text(move || SharedString::from(format!("{}", total.get()))))
        .child(text(move || SharedString::from(format!("{} - {}", s1.get(), s2.get()))))
        .on_press(fan_press)
}

fn fan_press(_: &()) {
    let n = FAN_N.get() + 1;
    FAN_N.set(n);
    FAN.with(|f| {
        for s in f.borrow().as_ref().unwrap() {
            s.set(n);
        }
    });
    let seen = FAN_TOTAL.with(|t| t.borrow().as_ref().unwrap().get());
    if seen != n * 5 {
        FAN_SEEN_OK.set(false);
    }
}

#[test]
#[ignore]
fn bench_sched_fanout_rust() {
    let mode = std::env::var("NSH_SCHED").unwrap_or_else(|_| "base".into());
    let mut core = Core::new(ApproxTextEngine, Size::new(px(390.0), px(844.0)));
    core.mount_root(&Root::new::<Fanout>(|| ()));
    let batch = core.commit().expect("the first frame");
    let host = batch
        .items
        .iter()
        .find_map(|i| match i {
            MountItem::Events { id, events } if events.contains(EventKind::Press) => Some(*id),
            _ => None,
        })
        .expect("the pressable view");
    let (e0, m0) = (FAN_EFFECTS.get(), FAN_MEMOS.get());
    for _ in 0..10 {
        assert!(core.component_event(host, EventKind::Press, &EventPayload::None));
        let _ = core.commit();
    }
    println!(
        "fanout-rust[{mode}] per press: effect runs {:.1}, memo runs {:.1}, read-after-write sees new value: {}",
        (FAN_EFFECTS.get() - e0) as f64 / 10.0,
        (FAN_MEMOS.get() - m0) as f64 / 10.0,
        FAN_SEEN_OK.get()
    );
    let mut t = Vec::new();
    for _ in 0..5000 {
        let s = Instant::now();
        core.component_event(host, EventKind::Press, &EventPayload::None);
        let _ = core.commit();
        t.push(s.elapsed());
    }
    t.sort();
    println!("  fanout-rust press+commit: {:?} / {:?}", t[0], t[t.len() / 2]);
}
