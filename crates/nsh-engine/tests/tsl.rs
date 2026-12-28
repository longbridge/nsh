//! End-to-end on ts-lite (feature `tsl`): the counter example compiled by
//! ts-lite, run on the engine thread, a button tapped after the idle GC.

use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use nsh_core::{ApproxTextEngine, EventKind, MountBatch, MountItem, Size, geometry::px};
use nsh_engine::{Bundle, Engine, EngineConfig, MountSink};

/// Hands the engine's batches to the test.
struct ChannelSink(Sender<MountBatch>);

impl MountSink for ChannelSink {
    fn submit(&self, batch: MountBatch) {
        let _ = self.0.send(batch);
    }
}

fn start() -> (Engine, Receiver<MountBatch>) {
    start_with(config("counter/App.tsx"))
}

fn start_with(config: EngineConfig) -> (Engine, Receiver<MountBatch>) {
    let (tx, rx) = crossbeam_channel::unbounded();
    (
        Engine::start(config, || ApproxTextEngine, ChannelSink(tx)).unwrap(),
        rx,
    )
}

/// The config running example `example`'s entry module.
fn config(example: &str) -> EngineConfig {
    let path =
        format!("{}/../../examples/{example}", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    EngineConfig {
        app: nsh_engine::App::Js(Bundle::ts_lite(path, source)),
        viewport: Size::new(px(390.0), px(844.0)),
        trace: false,
        content_culling: false,
        network: None,
        websocket: None,
        refuse_connections: None,
        filesystem: None,
        assets: None,
        environment: Default::default(),
        header_heights: (nsh_core::Points(44.0), nsh_core::Points(96.0)),
        limits: nsh_engine::Limits::default(),
        ui_sets: Vec::new(),
        runtime: None,
        support_dir: None,
        cache: nsh_engine::CacheOptions::off(),
        storage: None,
        clock: Default::default(),
        context: Default::default(),
        pinned: Default::default(),
        clipboard: None,
        host: Default::default(),
        picker: None,
        audio: None,
        windows: None,
        login_item: None,
        data_dir: None,
    }
}

fn texts(batch: &MountBatch) -> Vec<String> {
    batch
        .items
        .iter()
        .filter_map(|i| match i {
            MountItem::Text { text, .. } => Some(text.text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn tap_after_idle_gc_updates_the_ui() {
    let (engine, rx) = start();
    let first = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("first frame");
    assert!(texts(&first).contains(&"0".to_owned()));
    let buttons: Vec<_> = first
        .items
        .iter()
        .filter_map(|i| match i {
            MountItem::Events { id, events } if events.contains(EventKind::Press) => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(buttons.len(), 2, "two buttons");

    // Let the idle collector run: the app must stay reachable from JS.
    while rx.recv_timeout(Duration::from_millis(1300)).is_ok() {}

    let plus = buttons[1];
    engine
        .control()
        .dispatch_event(plus, EventKind::Press, nsh_core::EventPayload::None);
    let batch = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("update after tap");
    let texts = texts(&batch);
    assert!(texts.contains(&"1".to_owned()), "{texts:?}");
    assert!(texts.contains(&"• 1".to_owned()), "{texts:?}");
}

/// The presses of `batch`'s elements, in order.
fn presses(batch: &MountBatch) -> Vec<nsh_core::NodeId> {
    batch
        .items
        .iter()
        .filter_map(|i| match i {
            MountItem::Events { id, events } if events.contains(EventKind::Press) => Some(*id),
            _ => None,
        })
        .collect()
}

/// Texts and presses of the batches until `want` shows (or a timeout).
fn wait_for(rx: &Receiver<MountBatch>, want: &str) -> (Vec<String>, Vec<nsh_core::NodeId>) {
    let mut seen = Vec::new();
    let mut pressed = Vec::new();
    // (Long: a debug build compiles the app first.)
    while let Ok(batch) = rx.recv_timeout(Duration::from_secs(20)) {
        seen.extend(texts(&batch));
        pressed.extend(presses(&batch));
        if seen.iter().any(|t| t == want) {
            break;
        }
    }
    (seen, pressed)
}

/// The rust-exports example: its app crate's module (a value at once, a
/// promise awaited at the top level, a Rust signal read as an accessor),
/// class (members, a callback Rust posts to) and component.
#[test]
fn rust_exports_module_class_and_callbacks() {
    let _ = env_logger::builder().is_test(true).try_init();
    let mut config = config("rust-exports/App.tsx");
    config.ui_sets = vec![nsh_base::registry(), rust_exports_native::registry()];
    let (engine, rx) = start_with(config);
    let (shown, buttons) = wait_for(&rx, "Copies so far: 0");
    assert!(shown.contains(&"Copies so far: 0".to_owned()), "{shown:?}");
    assert!(shown.contains(&"Savings: $120.00".to_owned()), "{shown:?}");
    // Copy statement, Fetch rate, Deposit $25, ...
    engine
        .control()
        .dispatch_event(buttons[2], EventKind::Press, nsh_core::EventPayload::None);
    let (seen, _) = wait_for(&rx, "Heard: 145");
    assert!(seen.contains(&"Savings: $145.00".to_owned()), "{seen:?}");
    assert!(seen.contains(&"Heard: 145".to_owned()), "{seen:?}");
    engine
        .control()
        .dispatch_event(buttons[0], EventKind::Press, nsh_core::EventPayload::None);
    let (seen, _) = wait_for(&rx, "Copies so far: 1");
    assert!(seen.contains(&"Copies so far: 1".to_owned()), "{seen:?}");
}

/// The post-editor example: its app crate's rich editor extensions
/// (registered by the set's setup, which the core runs) and module, the
/// post it starts from going out as the HTML it came in as.
#[test]
fn post_editor_extensions_from_its_crate() {
    let _ = env_logger::builder().is_test(true).try_init();
    let mut config = config("post-editor/App.tsx");
    config.ui_sets = vec![nsh_base::registry(), post_editor_native::registry()];
    let (_engine, rx) = start_with(config);
    let sample = concat!(
        r#"<p>看多 <span type="security-tag" counter_id="ST/US/NVDA" name="NVIDIA" trend="1"></span> "#,
        r#"<span type="mention" member_id="1001" name="Alice">@Alice</span> 的下一个季度</p>"#
    );
    // (The first batch comes after the app and its rich editor's modules
    // compile: longer than `wait_for`'s pause in a debug build.)
    let first = rx
        .recv_timeout(Duration::from_secs(300))
        .expect("a first batch");
    let (mut shown, _) = wait_for(&rx, sample);
    shown.extend(texts(&first));
    assert!(shown.iter().any(|t| t == sample), "{shown:?}");
    assert!(shown.contains(&"hashtags: []".to_owned()), "{shown:?}");
}

/// Answers every request with its URL, on another thread.
struct EchoNetwork(std::sync::Mutex<Vec<String>>);

struct NoTask;

impl nsh_engine::FetchTask for NoTask {
    fn send(&mut self, _: Vec<u8>) {}
    fn finish(&mut self) {}
    fn pause(&mut self, _: bool) {}
    fn cancel(self: Box<Self>) {}
}

impl nsh_engine::Network for EchoNetwork {
    fn fetch(
        &self,
        request: nsh_engine::HttpRequest,
        mut events: nsh_engine::FetchEvents,
    ) -> Box<dyn nsh_engine::FetchTask> {
        self.0.lock().unwrap().push(request.url.clone());
        std::thread::spawn(move || {
            events(nsh_engine::FetchEvent::Head(nsh_engine::HttpHead {
                status: 200,
                url: request.url.clone(),
                ..Default::default()
            }));
            events(nsh_engine::FetchEvent::Data(request.url.into_bytes()));
            events(nsh_engine::FetchEvent::End);
        });
        Box::new(NoTask)
    }
}

/// `fetch` on ts-lite through the engine's network: a request the app's
/// capabilities grant reaches the platform's stack and its body comes
/// back; one they do not fails with `ERR_ACCESS_DENIED` and never leaves.
#[test]
fn fetch_goes_through_the_engines_network() {
    let _ = env_logger::builder().is_test(true).try_init();
    let mut config = config("../crates/nsh-engine/tests/tsl/fetch.tsx");
    let nsh_engine::App::Js(bundle) = config.app else {
        unreachable!()
    };
    config.app = nsh_engine::App::Js(
        bundle
            .with_capabilities_json(Some(r#"{ "network": { "hosts": ["api.example.com"] } }"#))
            .unwrap(),
    );
    let network = std::sync::Arc::new(EchoNetwork(std::sync::Mutex::default()));
    config.network = Some(network.clone());
    let (_engine, rx) = start_with(config);
    let mut seen = Vec::new();
    while let Ok(batch) = rx.recv_timeout(Duration::from_secs(20)) {
        seen.extend(texts(&batch));
        let done = |p: &str| {
            seen.iter()
                .any(|t| t.starts_with(p) && !t.ends_with("loading"))
        };
        if done("granted") && done("denied") {
            break;
        }
    }
    assert!(
        seen.contains(&"granted: https://api.example.com/hello".to_owned()),
        "{seen:?}"
    );
    assert!(
        seen.contains(&"denied: ERR_ACCESS_DENIED".to_owned()),
        "{seen:?}"
    );
    assert_eq!(
        *network.0.lock().unwrap(),
        ["https://api.example.com/hello"]
    );
}

/// `Application.on`: the platform's quit requests and reopening reach the
/// app, and the engine's stop waits for what its quit listener does.
#[test]
fn application_events_and_the_quit_listeners() {
    use nsh_core::{
        EventPayload, ROOT_ID,
        desktop::{DesktopCommand, WindowEvent},
        platform::{Idiom, Os},
    };
    let _ = env_logger::builder().is_test(true).try_init();
    let mut config = config("../crates/nsh-engine/tests/tsl/quit.tsx");
    config.environment.os = Os::Windows;
    config.environment.idiom = Idiom::Desktop;
    let network = std::sync::Arc::new(EchoNetwork(std::sync::Mutex::default()));
    config.network = Some(network.clone());
    let (engine, rx) = start_with(config);
    // The platform leaves quitting to the app (`false`), or no longer.
    let quits_on_request = |batch: &MountBatch, on: bool| {
        let command = format!("{:?}", DesktopCommand::SetQuitOnRequest(on));
        batch
            .items
            .iter()
            .any(|i| format!("{i:?}").contains(&command))
    };
    let mut listens = false;
    while let Ok(batch) = rx.recv_timeout(Duration::from_secs(20)) {
        listens |= quits_on_request(&batch, false);
        if listens {
            break;
        }
    }
    assert!(listens, "the app hears quit requests");
    let send = |event: WindowEvent| {
        engine.control().dispatch_event(
            ROOT_ID,
            EventKind::Window,
            EventPayload::Window(Box::new(event)),
        );
    };
    send(WindowEvent::QuitRequest);
    assert!(wait_for(&rx, "asked 1").0.contains(&"asked 1".to_owned()));
    // The second stops listening: quit requests quit again.
    send(WindowEvent::QuitRequest);
    let mut quits = false;
    while let Ok(batch) = rx.recv_timeout(Duration::from_secs(2)) {
        quits |= quits_on_request(&batch, true);
        if quits {
            break;
        }
    }
    assert!(quits, "quit requests quit again");
    send(WindowEvent::Reopen);
    assert!(
        wait_for(&rx, "reopened 1")
            .0
            .contains(&"reopened 1".to_owned())
    );
    drop(engine);
    assert_eq!(*network.0.lock().unwrap(), ["https://api.example.com/bye"]);
}

/// A call into the app that runs over its budget ends and is reported; the
/// app goes on. `process.exit` asks the platform to exit.
#[test]
fn calls_over_their_budget_end() {
    let _ = env_logger::builder().is_test(true).try_init();
    let mut config = config("../crates/nsh-engine/tests/tsl/budget.tsx");
    config.limits.call_budget = Duration::from_millis(100);
    config.limits.load_budget = Duration::MAX;
    let (tx, rx) = crossbeam_channel::unbounded();
    let (errors, reported) = crossbeam_channel::unbounded();
    struct Sink(Sender<MountBatch>, Sender<String>);
    impl MountSink for Sink {
        fn submit(&self, batch: MountBatch) {
            let _ = self.0.send(batch);
        }

        fn report(&self, error: &nsh_engine::AppError) {
            let _ = self.1.send(error.message.clone());
        }
    }
    let engine = Engine::start(config, || ApproxTextEngine, Sink(tx, errors)).unwrap();
    let (_, pressed) = wait_for(&rx, "count 0");
    let press = |id| {
        engine
            .control()
            .dispatch_event(id, EventKind::Press, nsh_core::EventPayload::None);
    };
    press(pressed[0]);
    let error = reported.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(error.contains("budget of 100 ms"), "{error}");
    press(pressed[1]);
    assert!(wait_for(&rx, "count 1").0.contains(&"count 1".to_owned()));
}

/// The root of an app embedded in another one is on the host's surface; a
/// desktop app of its own gets a window for it.
#[test]
fn an_embedded_root_opens_no_window() {
    let opens = |standalone: bool| {
        let mut config = config("../crates/nsh-engine/tests/tsl/inline.tsx");
        config.environment.os = nsh_core::platform::Os::MacOs;
        config.context = nsh_engine::desktop_context(standalone);
        let (engine, rx) = start_with(config);
        let mut opens = false;
        let mut wait = Duration::from_secs(30);
        while let Ok(batch) = rx.recv_timeout(wait) {
            opens |= format!("{:?}", batch.items).contains("OpenWindow");
            wait = Duration::from_millis(300);
        }
        drop(engine);
        opens
    };
    assert!(opens(true));
    assert!(!opens(false));
}
