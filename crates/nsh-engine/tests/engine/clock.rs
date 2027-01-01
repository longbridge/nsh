//! A manual clock (`EngineConfig::clock`): the app's time moves only when
//! the engine is told to move it, and what comes due on the way runs in
//! order, each at its time; `Date` and `performance.now()` follow it.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use crossbeam_channel::Receiver;
use nsh_core::{ApproxTextEngine, MountBatch, MountItem, element::Root, prelude::*, time::Clock};
use nsh_engine::{
    App, Engine, EngineConfig, FetchEvent, FetchEvents, FetchTask, HttpHead, HttpRequest, Network,
};

/// Sends the batches, and fails on the app's errors.
struct Sink(crossbeam_channel::Sender<MountBatch>);

impl nsh_engine::MountSink for Sink {
    fn submit(&self, batch: MountBatch) {
        let _ = self.0.send(batch);
    }

    fn report_error(&self, message: &str) {
        panic!("the app failed: {message}");
    }

    fn report(&self, error: &nsh_engine::AppError) {
        panic!("the app failed: {error:?}");
    }
}

/// The time the clock starts at: 2026-01-01T00:00:00Z.
fn start_time() -> std::time::SystemTime {
    std::time::SystemTime::UNIX_EPOCH + Duration::from_millis(1_767_225_600_000)
}

const APP: &str = r#"import { mount, signal, Text } from "nsh";

const log = signal("");
const add = (what: string) => log.set(`${log()} ${what}@${performance.now()}`);
const started = new Date();
setTimeout(() => add("b"), 300);
setTimeout(() => {
  add("a");
  // What a timer schedules on the way comes due in the same move.
  setTimeout(() => add("c"), 150);
}, 100);
const ticks = signal(0);
const interval = setInterval(() => {
  ticks.set(ticks() + 1);
  if (ticks() === 3) clearInterval(interval);
}, 1000);
mount(() => (
  <Text>{`${started.toISOString()} ${Date.now() - started.getTime()} ${new Date() instanceof Date} ${typeof Date()} ticks ${ticks()}|${log()}`}</Text>
));
"#;

/// A Rust root whose task and interval wait on the clock.
#[component]
fn Waiting() -> impl IntoElement {
    let done = signal("waiting");
    let ticks = signal(0);
    spawn(async move {
        timer(Duration::from_millis(500)).await;
        done.set("done");
    });
    let interval = set_interval(Duration::from_millis(200), move || {
        ticks.update(|t| *t += 1)
    });
    std::mem::forget(interval);
    text(move || format!("{} {}", done.get(), ticks.get()))
}

fn start(clock: Clock) -> (Engine, Receiver<MountBatch>) {
    start_app("nsh-clock", APP, clock, None)
}

/// Starts the app `source` (written to a directory named after `name`) on
/// `clock`, with `network`.
fn start_app(
    name: &str,
    source: &str,
    clock: Clock,
    network: Option<Arc<dyn Network>>,
) -> (Engine, Receiver<MountBatch>) {
    let dir = crate::temporary_root().join(format!("{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("App.tsx");
    std::fs::write(&entry, source).unwrap();
    let ui_set: nsh_core::element::description::SetDescription = crate::test_ui::registry().into();
    let bundle = crate::vm::bundle(&nsh_bundler::BundleOptions {
        entry,
        minify: false,
        split: false,
        ui_sets: vec![ui_set.clone()],
        ..Default::default()
    })
    .unwrap();
    let bytecode = nsh_js::compile_bytecode_with(&bundle.code, false, &[ui_set]).unwrap();
    let config = EngineConfig {
        clock,
        network,
        ui_sets: vec![crate::test_ui::registry()],
        // SAFETY: compiled just now by this runtime.
        ..EngineConfig::new(nsh_engine::App::Js(unsafe {
            crate::vm::bytecode(bytecode)
        }))
    };
    let (tx, rx) = crossbeam_channel::unbounded();
    (
        Engine::start(config, || ApproxTextEngine, Sink(tx)).unwrap(),
        rx,
    )
}

/// The last text the batches so far showed.
fn shown(rx: &Receiver<MountBatch>, last: &mut String) -> String {
    while let Ok(batch) = rx.try_recv() {
        for item in &batch.items {
            if let MountItem::Text { text, .. } = item {
                last.clone_from(&text.text);
            }
        }
    }
    last.clone()
}

/// Moves `engine`'s clock by `ms` and waits until it got there.
fn advance(engine: &Engine, ms: u64) {
    let (tx, rx) = crossbeam_channel::bounded(1);
    engine
        .control()
        .advance_clock(Duration::from_millis(ms), move || {
            let _ = tx.send(());
        });
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
}

#[test]
fn a_manual_clock_moves_only_when_told_and_runs_what_comes_due_in_order() {
    let (engine, rx) = start(Clock::manual(start_time()));
    let mut last = String::new();
    advance(&engine, 0);
    assert_eq!(
        shown(&rx, &mut last),
        "2026-01-01T00:00:00.000Z 0 true string ticks 0|"
    );
    // Time stands still on its own.
    std::thread::sleep(Duration::from_millis(400));
    advance(&engine, 0);
    assert_eq!(
        shown(&rx, &mut last),
        "2026-01-01T00:00:00.000Z 0 true string ticks 0|"
    );
    // Each timer runs at its time, the one `a` scheduled included (the
    // text renders as `c` runs, at 250 ms).
    advance(&engine, 260);
    assert_eq!(
        shown(&rx, &mut last),
        "2026-01-01T00:00:00.000Z 250 true string ticks 0| a@100 c@250"
    );
    // The interval ticks at 1, 2 and 3 s, then stops.
    advance(&engine, 5000);
    assert_eq!(
        shown(&rx, &mut last),
        "2026-01-01T00:00:00.000Z 3000 true string ticks 3| a@100 c@250 b@300"
    );
}

/// Runs what was sent to `engine` and is due now: whether it is idle.
fn flush(engine: &Engine) -> bool {
    let (tx, rx) = crossbeam_channel::bounded(1);
    engine.control().flush(move |idle| {
        let _ = tx.send(idle);
    });
    rx.recv_timeout(Duration::from_secs(10)).unwrap()
}

/// Answers `/now` as it is asked, and holds the other requests until the
/// test answers them.
#[derive(Default)]
struct HeldNetwork(Mutex<Vec<FetchEvents>>);

struct Held;

impl FetchTask for Held {
    fn send(&mut self, _: Vec<u8>) {}
    fn finish(&mut self) {}
    fn pause(&mut self, _: bool) {}
    fn cancel(self: Box<Self>) {}
}

impl Network for HeldNetwork {
    fn fetch(&self, request: HttpRequest, mut events: FetchEvents) -> Box<dyn FetchTask> {
        if request.url.ends_with("/now") {
            events(FetchEvent::Head(HttpHead {
                status: 200,
                ..HttpHead::default()
            }));
            events(FetchEvent::Data(b"here".to_vec()));
            events(FetchEvent::End);
        } else {
            self.0.lock().unwrap().push(events);
        }
        Box::new(Held)
    }
}

const FLUSHED: &str = r#"import { mount, signal, Text } from "nsh";

const log = signal("");
const add = (what: string) => log.set(`${log()} ${what}@${performance.now()}`);
// Due now, a turn after another: a microtask, then a timer that sets one.
Promise.resolve().then(() => setTimeout(() => setTimeout(() => add("now"), 0), 0));
setTimeout(() => {
  add("later");
  fetch("https://example.com/held").then(() => {
    add("answered");
    // Answered as it is asked, at the end of the turn that asked.
    return fetch("https://example.com/now")
      .then((r) => r.text())
      .then(add);
  });
}, 100);
mount(() => <Text>{`log:${log()}`}</Text>);
"#;

#[test]
fn a_flush_runs_what_is_due_now_and_says_whether_the_engine_is_idle() {
    let network = Arc::new(HeldNetwork::default());
    let (engine, rx) = start_app(
        "nsh-clock-flush",
        FLUSHED,
        Clock::manual(start_time()),
        Some(network.clone()),
    );
    let mut last = String::new();
    // The first render, and the work due at its time, with the clock
    // where it was.
    assert!(flush(&engine));
    assert_eq!(shown(&rx, &mut last), "log: now@0");
    // A request in flight: its answer comes from elsewhere.
    advance(&engine, 100);
    assert!(!flush(&engine));
    assert_eq!(shown(&rx, &mut last), "log: now@0 later@100");
    let mut events = network.0.lock().unwrap().pop().unwrap();
    events(FetchEvent::Head(HttpHead {
        status: 200,
        ..HttpHead::default()
    }));
    events(FetchEvent::End);
    assert!(flush(&engine));
    assert_eq!(
        shown(&rx, &mut last),
        "log: now@0 later@100 answered@100 here@100"
    );
}

#[test]
fn the_system_clock_ignores_moves() {
    let (engine, rx) = start(Clock::system());
    let mut last = String::new();
    advance(&engine, 10_000);
    let text = shown(&rx, &mut last);
    assert!(text.ends_with("ticks 0|"), "{text}");
}

#[test]
fn rust_tasks_wait_on_the_manual_clock_too() {
    let config = EngineConfig {
        clock: Clock::manual(start_time()),
        ..EngineConfig::new(App::Rust(Root::new::<Waiting>(|| ())))
    };
    let (tx, rx) = crossbeam_channel::unbounded();
    let engine = Engine::start(config, || ApproxTextEngine, Sink(tx)).unwrap();
    let mut last = String::new();
    advance(&engine, 0);
    std::thread::sleep(Duration::from_millis(300));
    advance(&engine, 0);
    assert_eq!(shown(&rx, &mut last), "waiting 0");
    advance(&engine, 450);
    assert_eq!(shown(&rx, &mut last), "waiting 2");
    advance(&engine, 50);
    assert_eq!(shown(&rx, &mut last), "done 2");
}

const FRAMES: &str = r#"import { mount, signal, Text } from "nsh";

const frames = signal(0);
const at = signal(0);
const loop = (time: number) => {
  frames.set(frames() + 1);
  at.set(Math.round(time));
  requestAnimationFrame(loop);
};
requestAnimationFrame(loop);
mount(() => <Text>{`${frames()} frames, the last at ${at()}`}</Text>);
"#;

#[test]
fn a_clock_that_moves_with_frames_runs_them_at_the_display_pace() {
    let dir = crate::temporary_root().join(format!("nsh-clock-frames-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("App.tsx");
    std::fs::write(&entry, FRAMES).unwrap();
    let bundle = crate::vm::bundle(&nsh_bundler::BundleOptions {
        entry,
        minify: false,
        split: false,
        ui_sets: Vec::new(),
        ..Default::default()
    })
    .unwrap();
    let bytecode = nsh_js::compile_bytecode(&bundle.code, false).unwrap();
    let config = EngineConfig {
        clock: Clock::manual(start_time()).with_frames(),
        // SAFETY: compiled just now by this runtime.
        ..EngineConfig::new(nsh_engine::App::Js(unsafe {
            crate::vm::bytecode(bytecode)
        }))
    };
    let (tx, rx) = crossbeam_channel::unbounded();
    let engine = Engine::start(config, || ApproxTextEngine, Sink(tx)).unwrap();
    let mut last = String::new();
    // A second of the app's time: a frame every 1/60 s on the way, as
    // a headless run's display gives them.
    advance(&engine, 1000);
    assert_eq!(shown(&rx, &mut last), "59 frames, the last at 983");
    // The platform's display frame comes a frame after the last: the
    // clock moves to its time first.
    engine.control().frame();
    advance(&engine, 0);
    assert_eq!(shown(&rx, &mut last), "60 frames, the last at 1000");
}

/// The test's [`Sink`], counting the frames the engine asks the platform
/// for ([`nsh_engine::MountSink::request_frame`]).
struct Asking {
    batches: crossbeam_channel::Sender<MountBatch>,
    asked: Arc<AtomicUsize>,
}

impl nsh_engine::MountSink for Asking {
    fn submit(&self, batch: MountBatch) {
        let _ = self.batches.send(batch);
    }
    fn request_frame(&self) {
        self.asked.fetch_add(1, Ordering::SeqCst);
    }
    fn report_error(&self, message: &str) {
        panic!("the app failed: {message}");
    }
    fn report(&self, error: &nsh_engine::AppError) {
        panic!("the app failed: {error:?}");
    }
}

/// Holds `engine`'s clock, or lets it move again, and waits until it took it.
fn hold(engine: &Engine, held: bool) {
    let (tx, rx) = crossbeam_channel::bounded(1);
    engine.control().hold_clock(held, move || {
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
}

/// Waits until the engine handled what was sent to it so far.
fn flushed(engine: &Engine) {
    let (tx, rx) = crossbeam_channel::bounded(1);
    engine.control().flush(move |_| {
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
}

/// Waits until the engine asked the platform for `frames` frames.
fn asked(asked: &AtomicUsize, frames: usize) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while asked.load(Ordering::SeqCst) < frames {
        assert!(
            std::time::Instant::now() < deadline,
            "the engine asked for {} frames",
            asked.load(Ordering::SeqCst)
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_held_clock_keeps_the_frames_the_app_asks_for_until_a_move_runs_them() {
    let dir = crate::temporary_root().join(format!("nsh-clock-held-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("App.tsx");
    std::fs::write(&entry, FRAMES).unwrap();
    let bundle = crate::vm::bundle(&nsh_bundler::BundleOptions {
        entry,
        minify: false,
        split: false,
        ui_sets: Vec::new(),
        ..Default::default()
    })
    .unwrap();
    let bytecode = nsh_js::compile_bytecode(&bundle.code, false).unwrap();
    let config = EngineConfig {
        clock: Clock::manual(start_time()).with_frames(),
        // SAFETY: compiled just now by this runtime.
        ..EngineConfig::new(nsh_engine::App::Js(unsafe {
            crate::vm::bytecode(bytecode)
        }))
    };
    let (tx, rx) = crossbeam_channel::unbounded();
    let asks = Arc::new(AtomicUsize::new(0));
    let engine = Engine::start(
        config,
        || ApproxTextEngine,
        Asking {
            batches: tx,
            asked: asks.clone(),
        },
    )
    .unwrap();
    let mut last = String::new();
    // The app asked for its first frame: the platform was asked for it.
    asked(&asks, 1);
    hold(&engine, true);
    // The platform's frame came, and waits for the test: nothing ran.
    engine.control().frame();
    flushed(&engine);
    assert_eq!(shown(&rx, &mut last), "0 frames, the last at 0");
    // A move runs it, and those after it a display frame apart.
    advance(&engine, 120);
    assert_eq!(shown(&rx, &mut last), "7 frames, the last at 117");
    // Let go: the frame the app asked for since is asked for again (the
    // platform gave the one it was asked for, and asks no more until it is).
    hold(&engine, false);
    asked(&asks, 2);
    // The platform's frames move the clock again.
    engine.control().frame();
    advance(&engine, 0);
    assert_eq!(shown(&rx, &mut last), "8 frames, the last at 133");
}

/// A Rust root with nothing to wake the engine after its first frame.
#[component]
fn Still() -> impl IntoElement {
    view().flex_1().child(text("still"))
}

/// What the engine handed a [`Reports`] sink.
#[derive(Debug)]
enum Sent {
    Batch(MountBatch),
    Resized(Size<Points>),
}

/// Hands batches and resize reports to the test, in order.
struct Reports(crossbeam_channel::Sender<Sent>);

impl nsh_engine::MountSink for Reports {
    fn submit(&self, batch: MountBatch) {
        let _ = self.0.send(Sent::Batch(batch));
    }

    fn resized(&self, size: Size<Points>) {
        let _ = self.0.send(Sent::Resized(size));
    }
}

#[test]
fn a_resize_sent_before_the_first_frame_is_reported_with_it() {
    // On a manual clock a Rust app has no timer, collection or resize
    // burst to end: after its first frame nothing wakes the engine, so the
    // report cannot ride on a later turn.
    let config = EngineConfig {
        clock: Clock::manual(start_time()),
        ..EngineConfig::new(App::Rust(Root::new::<Still>(|| ())))
    };
    let size = Size::new(px(500.0), px(700.0));
    let (tx, rx) = crossbeam_channel::unbounded();
    // Sent before the engine starts, the resize is handled while the app
    // starts, as one that comes while a slow app starts is.
    let _engine = Engine::start_with(
        config,
        || ApproxTextEngine,
        Reports(tx),
        |control| control.resize(size),
    )
    .unwrap();
    let next = || rx.recv_timeout(Duration::from_secs(5)).expect("a message");
    let Sent::Batch(batch) = next() else {
        panic!("the first frame first");
    };
    assert!(
        batch.items.iter().any(|i| matches!(
            i,
            MountItem::Frame { frame, .. } if frame.size.width.0 == 500.0 && frame.size.height.0 == 700.0
        )),
        "the first frame is laid out at the new size"
    );
    assert!(matches!(next(), Sent::Resized(s) if s == size));
}

/// A Rust root whose task waits on the clock, then on an answer the core
/// gives in the commit, then on the clock again.
#[component]
fn Answered() -> impl IntoElement {
    let done = signal("waiting");
    let node = element_ref();
    spawn(async move {
        timer(Duration::from_millis(100)).await;
        let _ = node.transition_time().await;
        timer(Duration::from_millis(150)).await;
        done.set("done");
    });
    view()
        .element_ref(&node)
        .child(text(move || done.get().to_string()))
}

#[test]
fn a_task_woken_on_the_way_runs_at_the_time_it_was_woken() {
    let config = EngineConfig {
        clock: Clock::manual(start_time()),
        ..EngineConfig::new(App::Rust(Root::new::<Answered>(|| ())))
    };
    let (tx, rx) = crossbeam_channel::unbounded();
    let engine = Engine::start(config, || ApproxTextEngine, Sink(tx)).unwrap();
    let mut last = String::new();
    advance(&engine, 0);
    assert_eq!(shown(&rx, &mut last), "waiting");
    // The answer comes at 100 ms, in the commit after the first timer: the
    // second timer runs from there, not from where the move ends.
    advance(&engine, 300);
    assert_eq!(shown(&rx, &mut last), "done");
}

/// A Rust root whose view's layout listener makes it taller, which changes
/// the layout it hears, for good, beside a task that waits on the clock.
#[component]
fn Unsettled() -> impl IntoElement {
    let height = signal(1.0f32);
    let done = signal("waiting");
    spawn(async move {
        timer(Duration::from_millis(500)).await;
        done.set("done");
    });
    view()
        .child(
            view()
                .h(move || px(height.get()))
                .on_layout(move |bounds: &Bounds<Points>| {
                    height.set(bounds.size.height.0 + 1.0);
                }),
        )
        .child(text(move || format!("{} {}", done.get(), height.get())))
}

#[test]
fn layout_that_never_settles_goes_on_once_a_frame_and_lets_the_clock_move() {
    // Each commit runs out of rounds with the next layout event left over.
    // It goes on in a turn at once a few times, then once a display frame:
    // turn after turn at the same time would hold a manual clock where it
    // is (a headless run's `advance` never returned) and keep a real
    // display's engine from ever idling.
    let config = EngineConfig {
        clock: Clock::manual(start_time()).with_frames(),
        ..EngineConfig::new(App::Rust(Root::new::<Unsettled>(|| ())))
    };
    let (tx, rx) = crossbeam_channel::unbounded();
    let engine = Engine::start(config, || ApproxTextEngine, Sink(tx)).unwrap();
    advance(&engine, 1000);
    let batches: Vec<MountBatch> = rx.try_iter().collect();
    let mut last = String::new();
    for batch in &batches {
        for item in &batch.items {
            if let MountItem::Text { text, .. } = item {
                last.clone_from(&text.text);
            }
        }
    }
    let (done, height) = last.split_once(' ').unwrap();
    assert_eq!(done, "done", "the task's timer came due on the way");
    // Its frames never come back, so it is heard past the turns at once: a
    // size fitted a step a report gets where it is going.
    let height: f32 = height.parse().unwrap();
    assert!(height > 300.0, "stopped at {height}");
    // About a turn a frame for the second, after the turns at once.
    assert!(
        batches.len() < 200,
        "{} batches in a second of the app's time",
        batches.len()
    );
}

/// #9513: a view placed by the width its own `onLayout` reports. At 1.25 its
/// edges snap to a pixel more or less by where it is, which moves it again,
/// and with it the view around it and the one after it, which only keep what
/// they hear. `BOX` is the view, whose listener is `measure`.
const CIRCLING: &str = r#"import { mount, signal, Text, View } from "nsh";
import { Measured } from "test/ui";

let reports = 0;
let outer = 0;
let follower = 0;
const measured = signal(100);
const shown = signal("");
const measure = (width: number) => {
  reports += 1;
  measured.set(width);
};
console.log("NAME starts");
setInterval(() => shown.set(`${performance.now()} ${reports} ${outer} ${follower}`), 500);
mount(() => (
  <View>
    <View style={{ flexDirection: "row", alignItems: "flex-start" }}>
      <View style={{ width: measured() / 4 }} />
      <View
        testID="NAME-outer"
        style={{ height: 40 }}
        onLayout={({ bounds }) => { outer = bounds.size.width; }}
      >
        BOX
      </View>
      <View
        testID="NAME-follower"
        style={{ width: 10, height: 60 }}
        onLayout={({ bounds }) => { follower = bounds.origin.x; }}
      />
    </View>
    <Text>{shown()}</Text>
  </View>
));
"#;

const CIRCLING_BOX: &str = r#"<View
          testID="NAME-box"
          style={{ width: 100.3, height: 20 }}
          onLayout={({ bounds }) => measure(bounds.size.width)}
        />"#;

/// Runs [`CIRCLING`] as `name` at `pixel_ratio`: the reports the box's
/// listener has heard after ten seconds and after eleven. The others must
/// have heard the frames their views ended with.
fn circling_reports(name: &str, circling: &str, pixel_ratio: f32) -> (u32, u32) {
    let (engine, rx) = start_app(
        &format!("nsh-{name}"),
        &CIRCLING.replace("BOX", circling).replace("NAME", name),
        Clock::manual(start_time()).with_frames(),
        None,
    );
    engine
        .control()
        .set_environment(nsh_core::platform::Environment {
            pixel_ratio,
            ..Default::default()
        });
    let (mut last, mut outer, mut follower) = (String::new(), 0.0, 0.0);
    let mut reports = |ms, at: &str| {
        advance(&engine, ms);
        while let Ok(batch) = rx.try_recv() {
            for item in &batch.items {
                match item {
                    MountItem::Text { text, .. } => last.clone_from(&text.text),
                    MountItem::Frame { frame, .. } if frame.size.height.0 == 40.0 => {
                        outer = frame.size.width.0;
                    }
                    MountItem::Frame { frame, .. } if frame.size.height.0 == 60.0 => {
                        follower = frame.origin.x.0;
                    }
                    _ => {}
                }
            }
        }
        let heard: Vec<f32> = last.split(' ').map(|n| n.parse().unwrap()).collect();
        assert_eq!(heard[0], at.parse::<f32>().unwrap());
        assert!(outer >= 100.0 && follower > 100.0, "{outer} {follower}");
        assert!((heard[2] - outer).abs() < 0.01, "{last}: {outer} wide");
        assert!((heard[3] - follower).abs() < 0.01, "{last}: at {follower}");
        heard[1] as u32
    };
    (reports(10_000, "10000"), reports(1000, "11000"))
}

/// The warnings of layouts that go round in circles, of the engine that
/// logged `marker`.
fn warnings(marker: &str) -> Vec<String> {
    crate::logs::lines_containing_on_thread_of(marker, "onLayout of a view")
}

/// The box stops, with one warning that has its size and none for the views
/// it moves along.
fn assert_stops(name: &str, circling: &str) {
    crate::logs::capture();
    let (early, late) = circling_reports(name, circling, 1.25);
    // Not before a long chain that ends would have: some 4,000 rounds, of
    // which the component's reports take two each.
    assert!((2000..5000).contains(&early), "{early} reports");
    assert_eq!(early, late, "no report once it stopped");
    let warnings = warnings(&format!("{name} starts"));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains(" x 20, "), "{warnings:?}");
}

#[test]
fn a_layout_listener_that_moves_its_own_view_back_and_forth_stops() {
    assert_stops("circling", CIRCLING_BOX);
}

/// The report takes two rounds to change the layout: the component hears it
/// in one, the app its event in the next.
#[test]
fn a_component_that_reports_its_layout_to_the_app_stops_too() {
    assert_stops(
        "emitting",
        "<Measured onSize={({ value }) => measure(value)} />",
    );
}

#[test]
fn a_view_placed_by_its_own_width_settles_at_whole_pixel_ratios() {
    for ratio in [1, 2] {
        let name = format!("settling-{ratio}");
        let (early, late) = circling_reports(&name, CIRCLING_BOX, ratio as f32);
        assert_eq!(early, late, "at {ratio}");
        assert!(early <= 3, "{early} reports at {ratio}");
    }
}

/// The last text and the last frame of the view `height` tall.
fn text_and_frame(rx: &Receiver<MountBatch>, height: f32) -> (String, Bounds<Points>) {
    let (mut last, mut found) = (String::new(), None);
    for item in rx.try_iter().flat_map(|batch| batch.items) {
        match item {
            MountItem::Text { text, .. } => last.clone_from(&text.text),
            MountItem::Frame { frame, .. } if frame.size.height.0 == height => found = Some(frame),
            _ => {}
        }
    }
    (last, found.unwrap())
}

fn start_root<M: nsh_core::element::Component<Props = ()>>() -> (Engine, Receiver<MountBatch>) {
    let config = EngineConfig {
        clock: Clock::manual(start_time()).with_frames(),
        ..EngineConfig::new(App::Rust(Root::new::<M>(|| ())))
    };
    let (tx, rx) = crossbeam_channel::unbounded();
    let engine = Engine::start(config, || ApproxTextEngine, Sink(tx)).unwrap();
    (engine, rx)
}

/// Two Rust views whose listeners each toggle their own height, above one
/// that only shows where it is: it takes holding both back to settle the
/// layout, and the last one is to hear where it ends.
#[component]
fn Toggling() -> impl IntoElement {
    log::debug!(target: "js", "toggling starts");
    let toggling = |width: f32| {
        let height = signal(10.0f32);
        view()
            .w(px(width))
            .h(move || px(height.get()))
            .on_layout(move |bounds: &Bounds<Points>| {
                height.set(if bounds.size.height.0 < 10.5 {
                    11.0
                } else {
                    10.0
                });
            })
    };
    let follower = signal(0.0f32);
    view()
        .child(toggling(71.0))
        .child(toggling(72.0))
        .child(
            view()
                .h(px(60.0))
                .on_layout(move |bounds: &Bounds<Points>| follower.set(bounds.origin.y.0)),
        )
        .child(text(move || follower.get().to_string()))
}

#[test]
fn several_layouts_that_go_round_in_circles_all_stop() {
    crate::logs::capture();
    let (engine, rx) = start_root::<Toggling>();
    advance(&engine, 10_000);
    let (heard, frame) = text_and_frame(&rx, 60.0);
    assert_eq!(heard, frame.origin.y.0.to_string());
    advance(&engine, 1000);
    assert_eq!(rx.try_iter().count(), 0, "it stopped");
    let mut warnings = warnings("toggling starts");
    warnings.sort();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains(" 71 x ") && warnings[1].contains(" 72 x "));
}

/// A view that shrinks for 360 reports, and then goes through the same 30 heights over and over, above one that shows
/// where it is.
#[component]
fn Cycling() -> impl IntoElement {
    log::debug!(target: "js", "cycling starts");
    let height = signal(400.0f32);
    let follower = signal(0.0f32);
    view()
        .child(
            view()
                .h(move || px(height.get()))
                .on_layout(move |bounds: &Bounds<Points>| {
                    height.set(if bounds.size.height.0 > 10.5 {
                        bounds.size.height.0 - 1.0
                    } else {
                        39.0
                    });
                }),
        )
        .child(
            view()
                .h(px(60.0))
                .on_layout(move |bounds: &Bounds<Points>| follower.set(bounds.origin.y.0)),
        )
        .child(text(move || follower.get().to_string()))
}

#[test]
fn a_layout_that_comes_back_after_many_others_stops_too() {
    crate::logs::capture();
    let (engine, rx) = start_root::<Cycling>();
    advance(&engine, 20_000);
    let (heard, frame) = text_and_frame(&rx, 60.0);
    assert_eq!(heard, frame.origin.y.0.to_string());
    advance(&engine, 1000);
    assert_eq!(rx.try_iter().count(), 0, "it stopped");
    let warnings = warnings("cycling starts");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
}

/// A view that toggles its own height in one whose listener places a third
/// by the height it hears: only the first keeps the layout going.
#[component]
fn Placing() -> impl IntoElement {
    log::debug!(target: "js", "placing starts");
    let (height, place) = (signal(10.0f32), signal(0.0f32));
    view()
        .child(
            view()
                .on_layout(move |bounds: &Bounds<Points>| place.set(bounds.size.height.0))
                .child(view().w(px(73.0)).h(move || px(height.get())).on_layout(
                    move |bounds: &Bounds<Points>| {
                        height.set(if bounds.size.height.0 < 10.5 {
                            11.0
                        } else {
                            10.0
                        });
                    },
                )),
        )
        .child(
            view()
                .w(move || px(place.get()))
                .h(px(60.0))
                .on_layout(|_: &Bounds<Points>| {}),
        )
        .child(text("placed"))
}

#[test]
fn a_view_that_places_another_by_a_layout_that_circles_hears_its_last() {
    crate::logs::capture();
    let (engine, rx) = start_root::<Placing>();
    advance(&engine, 10_000);
    // Below the outer view, as wide as that is tall.
    let (_, placed) = text_and_frame(&rx, 60.0);
    assert_eq!(placed.origin.y, placed.size.width);
    advance(&engine, 1000);
    assert_eq!(rx.try_iter().count(), 0, "it stopped");
    let warnings = warnings("placing starts");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains(" 73 x "), "{warnings:?}");
}

/// A view its listener makes taller a step a report until it fits, beside
/// `VIEWS` that go between three widths meanwhile and only note their own.
/// The steps take it past where layouts that go round in circles are looked
/// for, by a commit or so.
const FITS: u32 = 4_150;
const VIEWS: usize = 40;

#[component]
fn Fitting() -> impl IntoElement {
    log::debug!(target: "js", "fitting starts");
    let steps = signal(1u32);
    let beside = signal([0.0f32; VIEWS]);
    let mut root = view().child(view().h(move || px(100.0 + steps.get() as f32)).on_layout(
        move |_: &Bounds<Points>| {
            steps.update(|n| *n = FITS.min(*n + 1));
        },
    ));
    for i in 0..VIEWS {
        root = root.child(
            view()
                .w(move || px(20.0 + (steps.get() % 3) as f32))
                .h(px(60.0))
                .on_layout(move |bounds: &Bounds<Points>| {
                    beside.update(|widths| widths[i] = bounds.size.width.0);
                }),
        );
    }
    root.child(text(move || {
        let widths = beside.get();
        let last = 20.0 + (FITS % 3) as f32;
        let heard = widths.iter().filter(|width| **width == last).count();
        format!("{} {heard}", steps.get())
    }))
}

#[test]
fn views_beside_a_long_chain_hear_their_last_layout_as_it_ends() {
    crate::logs::capture();
    let (engine, rx) = start_root::<Fitting>();
    let mut last = String::new();
    for _ in 0..1000 {
        advance(&engine, 16);
        let heard = shown(&rx, &mut last);
        if let Some(heard) = heard.strip_prefix(&format!("{FITS} ")) {
            // Within the frame, not one a round.
            assert_eq!(heard, VIEWS.to_string());
            assert!(warnings("fitting starts").is_empty());
            return;
        }
    }
    panic!("the steps never came to their end: {last}");
}

/// How many labels [`MeasuringAll`] measures.
const LABELS: u32 = 1000;

/// One view measures labels one after another: its listener shows the next.
/// Their widths come back, as those of a layout that goes round in circles.
#[component]
fn MeasuringAll() -> impl IntoElement {
    log::debug!(target: "js", "measuring starts");
    let label = signal(0u32);
    let measured = signal(0u32);
    view()
        .child(
            view()
                .w(move || px(30.0 + (label.get() % 3) as f32))
                .on_layout(move |_: &Bounds<Points>| {
                    measured.update(|n| *n += 1);
                    label.update(|n| *n = (LABELS - 1).min(*n + 1));
                }),
        )
        .child(text(move || measured.get().to_string()))
}

#[test]
fn a_view_that_measures_labels_one_after_another_gets_through_them() {
    crate::logs::capture();
    let (engine, rx) = start_root::<MeasuringAll>();
    advance(&engine, 5000);
    assert_eq!(shown(&rx, &mut String::new()), LABELS.to_string());
    assert!(warnings("measuring starts").is_empty());
}

/// A view that toggles its own height, and starts again after 15 seconds.
#[component]
fn Restarting() -> impl IntoElement {
    log::debug!(target: "js", "restarting starts");
    let (height, base) = (signal(10.0f32), signal(0.0f32));
    let reports = signal(0u32);
    spawn(async move {
        timer(Duration::from_secs(15)).await;
        base.set(100.0);
    });
    view()
        .child(view().h(move || px(base.get() + height.get())).on_layout(
            move |_: &Bounds<Points>| {
                reports.update(|n| *n += 1);
                height.update(|h| *h = if *h < 10.5 { 11.0 } else { 10.0 });
            },
        ))
        .child(text(move || reports.get().to_string()))
}

#[test]
fn a_layout_that_was_stopped_stops_sooner_the_next_time() {
    crate::logs::capture();
    let (engine, rx) = start_root::<Restarting>();
    let mut last = String::new();
    advance(&engine, 14_000);
    let first: u32 = shown(&rx, &mut last).parse().unwrap();
    assert!((4000..5000).contains(&first), "{first} reports");
    advance(&engine, 2000);
    let again = shown(&rx, &mut last).parse::<u32>().unwrap() - first;
    assert!((8..300).contains(&again), "{again} more reports");
    assert_eq!(warnings("restarting starts").len(), 2);
}

/// Two views that toggle their heights for good, in a view that is as tall as
/// both, whose listener makes it as wide as that: it takes a report or two
/// more to get there, and is not at fault.
#[component]
fn Following() -> impl IntoElement {
    log::debug!(target: "js", "following starts");
    let toggling = |width: f32| {
        let height = signal(10.0f32);
        view()
            .w(px(width))
            .h(move || px(height.get()))
            .on_layout(move |bounds: &Bounds<Points>| {
                height.set(if bounds.size.height.0 < 10.5 {
                    11.0
                } else {
                    10.0
                });
            })
    };
    let (width, heard) = (signal(100.0f32), signal(0.0f32));
    view()
        .items_start()
        .child(
            view()
                .w(move || px(width.get()))
                .on_layout(move |bounds: &Bounds<Points>| {
                    width.set(80.0 + bounds.size.height.0);
                    heard.set(bounds.size.width.0);
                })
                .child(toggling(71.0))
                .child(toggling(72.0)),
        )
        .child(
            view()
                .w(move || px(heard.get()))
                .h(px(60.0))
                .on_layout(|_: &Bounds<Points>| {}),
        )
        .child(text("following"))
}

#[test]
fn a_view_that_follows_layouts_that_circle_is_not_stopped() {
    crate::logs::capture();
    let (engine, rx) = start_root::<Following>();
    advance(&engine, 10_000);
    let (_, last) = text_and_frame(&rx, 60.0);
    // It heard its last width, which is that of its last height.
    assert_eq!(last.size.width.0, 80.0 + last.origin.y.0);
    advance(&engine, 1000);
    assert_eq!(rx.try_iter().count(), 0, "it stopped");
    let mut warnings = warnings("following starts");
    warnings.sort();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains(" 71 x ") && warnings[1].contains(" 72 x "));
}

/// Two views whose listeners each size the other, so neither comes back by
/// its own report alone, above one that shows where it is.
#[component]
fn Mutual() -> impl IntoElement {
    log::debug!(target: "js", "mutual starts");
    let (one, two) = (signal(10.0f32), signal(10.0f32));
    let follower = signal(0.0f32);
    view()
        .child(
            view()
                .w(px(71.0))
                .h(move || px(one.get()))
                .on_layout(move |bounds: &Bounds<Points>| two.set(bounds.size.height.0)),
        )
        .child(view().w(px(72.0)).h(move || px(two.get())).on_layout(
            move |bounds: &Bounds<Points>| {
                one.set(if bounds.size.height.0 < 10.5 {
                    11.0
                } else {
                    10.0
                });
            },
        ))
        .child(
            view()
                .h(px(60.0))
                .on_layout(move |bounds: &Bounds<Points>| follower.set(bounds.origin.y.0)),
        )
        .child(text(move || follower.get().to_string()))
}

#[test]
fn two_views_that_move_each_other_stop() {
    crate::logs::capture();
    let (engine, rx) = start_root::<Mutual>();
    advance(&engine, 10_000);
    let (heard, frame) = text_and_frame(&rx, 60.0);
    assert_eq!(heard, frame.origin.y.0.to_string());
    advance(&engine, 1000);
    assert_eq!(rx.try_iter().count(), 0, "it stopped");
    let warnings = warnings("mutual starts");
    assert!(matches!(warnings.len(), 1 | 2), "{warnings:?}");
    assert!(
        warnings.iter().all(|w| !w.contains(" x 60, ")),
        "{warnings:?}"
    );
}
