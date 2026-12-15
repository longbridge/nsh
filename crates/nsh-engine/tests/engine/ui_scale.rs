//! An embedding app's UI scale (`Environment::ui_scale`, the platforms'
//! `set_ui_scale`): the app lays out and reads its window, pixel ratio and
//! events in its own points while the platform gets its own, and a change
//! lays the views out again where they are.

use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use nsh_core::{
    ApproxTextEngine, Bounds, EventKind, EventPayload, MountBatch, MountItem, MouseEvent, NodeId,
    Points, Size, geometry::px, keymap::Modifiers,
};
use nsh_engine::{Bundle, Engine, EngineConfig, Environment};

use crate::ChannelSink;

const APP: &str = r#"import { mount, pixelRatio, signal, Text, View, windowSize } from "nsh";

function App() {
  const moved = signal("none");
  return (
    <View>
      <View
        testID="box"
        style={{ width: 100, height: 40, marginLeft: 10, borderWidth: 1, fontSize: 14 }}
        onMouseMove={(e) => moved.set(`${e.position.x},${e.position.y} ${e.pagePosition.x},${e.pagePosition.y}`)}
      />
      <Text style={{ fontSize: 14 }}>
        {`log ${windowSize().width}x${windowSize().height} @${pixelRatio()} moved ${moved()}`}
      </Text>
    </View>
  );
}

mount(App);
"#;

fn start(name: &str, environment: Environment) -> (Engine, Receiver<MountBatch>) {
    let dir = std::env::temp_dir().join(format!("nsh-ui-scale-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("App.tsx"), APP).unwrap();
    let bundle = nsh_bundler::bundle(&nsh_bundler::BundleOptions {
        entry: dir.join("App.tsx"),
        minify: false,
        ui_sets: vec![nsh_base::registry().into()],
        split: false,
        ..Default::default()
    })
    .unwrap();
    let bytecode = nsh_js::compile_bytecode(&bundle.code, false).unwrap();
    let (tx, rx) = crossbeam_channel::unbounded();
    let config = EngineConfig {
        // SAFETY: compiled just now by this runtime.
        app: nsh_engine::App::Js(unsafe { Bundle::bytecode(bytecode) }),
        viewport: Size::new(px(400.0), px(800.0)),
        trace: false,
        content_culling: false,
        network: None,
        websocket: None,
        refuse_connections: None,
        filesystem: None,
        assets: None,
        environment,
        header_heights: (Points(44.0), Points(96.0)),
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
    };
    (
        Engine::start(config, || ApproxTextEngine, ChannelSink(tx)).unwrap(),
        rx,
    )
}

/// What the batches tell until the log text satisfies `done`: the log, the
/// last frame of view `box` and its id, the last font size of the log.
#[derive(Default)]
struct Seen {
    log: String,
    frame: Option<Bounds<Points>>,
    font: Option<f32>,
    box_id: Option<NodeId>,
}

fn until(rx: &Receiver<MountBatch>, seen: &mut Seen, done: impl Fn(&Seen) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while let Ok(batch) = rx.recv_deadline(deadline) {
        for item in &batch.items {
            match item {
                MountItem::ViewProps { id, props } if props.test_id.as_deref() == Some("box") => {
                    seen.box_id = Some(*id);
                }
                MountItem::Frame { id, frame } if Some(*id) == seen.box_id => {
                    seen.frame = Some(*frame);
                }
                MountItem::Text { text, .. } if text.text.starts_with("log ") => {
                    seen.log = text.text.clone();
                    seen.font = Some(text.spans[0].style.font_size.0);
                }
                _ => {}
            }
        }
        if done(seen) {
            return;
        }
    }
    panic!("never done: {:?}", seen.log);
}

fn environment(ui_scale: f32) -> Environment {
    Environment {
        window: Size::new(px(400.0), px(800.0)),
        pixel_ratio: 2.0,
        ui_scale,
        ..Environment::default()
    }
}

#[test]
fn the_app_lays_out_and_reads_in_its_own_points() {
    let (engine, rx) = start("start", environment(1.25));
    let mut seen = Seen::default();
    until(&rx, &mut seen, |s| {
        s.log.starts_with("log ") && s.frame.is_some()
    });
    // The window is the platform's divided by the scale, a point of the
    // app's 2.5 pixels.
    assert!(
        seen.log.starts_with("log 320x640 @2.5 moved none"),
        "{}",
        seen.log
    );
    let frame = seen.frame.unwrap();
    assert_eq!((frame.origin.x, frame.size.width), (px(12.5), px(125.0)));
    assert_eq!(frame.size.height, px(50.0));
    assert_eq!(seen.font, Some(17.5));

    // The platform reports the mouse in its points; the app reads its own.
    let box_id = seen.box_id.unwrap();
    engine.control().dispatch_event(
        box_id,
        EventKind::MouseMove,
        EventPayload::Mouse(MouseEvent::new(
            nsh_core::geometry::point(px(25.0), px(12.5)),
            nsh_core::geometry::point(px(37.5), px(12.5)),
            Modifiers::default(),
            None,
        )),
    );
    until(&rx, &mut seen, |s| s.log.contains("moved 20,10 30,10"));
}

#[test]
fn a_new_scale_lays_the_app_out_again() {
    let (engine, rx) = start("change", environment(1.0));
    let mut seen = Seen::default();
    until(&rx, &mut seen, |s| {
        s.log.starts_with("log 400x800 @2 ") && s.frame.is_some()
    });
    assert_eq!(seen.frame.unwrap().size.width, px(100.0));
    assert_eq!(seen.font, Some(14.0));

    engine.control().set_environment(environment(0.8));
    until(&rx, &mut seen, |s| s.log.starts_with("log 500x1000 @1.6"));
    assert_eq!(seen.frame.unwrap().size.width, px(80.0));
    assert_eq!(seen.font, Some(14.0 * 0.8));

    // A scale out of range is held to it; one that is not a number is 1.
    engine.control().set_environment(environment(10.0));
    until(&rx, &mut seen, |s| s.log.starts_with("log 133."));
    assert_eq!(seen.frame.unwrap().size.width, px(300.0));
    engine.control().set_environment(environment(f32::NAN));
    until(&rx, &mut seen, |s| s.log.starts_with("log 400x800 @2 "));
    assert_eq!(seen.frame.unwrap().size.width, px(100.0));
}
