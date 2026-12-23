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
