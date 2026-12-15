//! `Application.on("assist")` of `nsh/desktop`: an invocation of the app
//! as Android's digital assistant reaches the listener, in order, those
//! that came before it first, each field only when the system gave it,
//! and an invocation with none of the three reaches it not at all.

use std::time::Duration;

use nsh_core::{
    ApproxTextEngine, EventKind, EventPayload, MountItem, PayloadValue, ROOT_ID, Size, geometry::px,
};
use nsh_engine::{Bundle, Engine, EngineConfig, EngineControl};

use crate::ChannelSink;

/// Listens only after a while, so the invocations reported at the start
/// wait for it; says `done` a while later.
const APP: &str = r#"
import { mount, signal, Text } from "nsh";
import { Application } from "nsh/desktop";
function App() {
  const said = signal("");
  const note = (s: string) => said.set(`${said()} ${s}`);
  setTimeout(() => {
    Application.on("assist", ({ screenshotPath, text, url }) =>
      note(`assist:${screenshotPath ?? "-"}/${text ?? "-"}/${url ?? "-"}`));
    note("later:");
  }, 200);
  setTimeout(() => note("done"), 1000);
  return <Text>{`opened:${said()}`}</Text>;
}
mount(App);
"#;

fn bundle() -> Bundle {
    let dir = crate::temporary_root().join(format!("nsh-assist-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("App.tsx");
    std::fs::write(&entry, APP).unwrap();
    let ui_sets = [nsh_base::registry()];
    let bundle = nsh_bundler::bundle(&nsh_bundler::BundleOptions {
        entry,
        minify: false,
        split: false,
        ui_sets: ui_sets.iter().map(Into::into).collect(),
        ..Default::default()
    })
    .unwrap();
    let bytecode = nsh_js::compile_bytecode_with(
        &bundle.code,
        false,
        &ui_sets.iter().map(Into::into).collect::<Vec<_>>(),
    )
    .unwrap();
    // SAFETY: compiled just now by this runtime.
    unsafe { Bundle::bytecode(bytecode) }
}

/// Reports an invocation as Android's activity does: each field the
/// system gave, `""` for none.
fn assist(control: &EngineControl, screenshot: &str, text: &str, url: &str) {
    control.dispatch_event(
        ROOT_ID,
        EventKind::Assist,
        EventPayload::Map(vec![
            (
                nsh_core::assist::SCREENSHOT_PATH,
                PayloadValue::Str(screenshot.into()),
            ),
            (nsh_core::assist::TEXT, PayloadValue::Str(text.into())),
            (nsh_core::assist::URL, PayloadValue::Str(url.into())),
        ]),
    );
}

/// Runs the app, reporting `launch` before the engine starts and one
/// invocation once the app listens; the text once it says `done`.
fn run(launch: &[(&str, &str, &str)], later: (&str, &str, &str)) -> String {
    let config = EngineConfig {
        viewport: Size::new(px(400.0), px(600.0)),
        ui_sets: vec![nsh_base::registry()],
        ..EngineConfig::new(bundle())
    };
    let (tx, rx) = crossbeam_channel::unbounded();
    let engine = Engine::start_with(
        config,
        || ApproxTextEngine,
        ChannelSink(tx),
        |control| {
            for (screenshot, text, url) in launch {
                assist(control, screenshot, text, url);
            }
        },
    )
    .unwrap();
    let control = engine.control();
    let mut said = String::new();
    let mut sent_later = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        let Ok(batch) = rx.recv_timeout(Duration::from_millis(50)) else {
            continue;
        };
        for item in batch.items {
            if let MountItem::Text { text, .. } = item {
                said = text.text.to_string();
            }
        }
        if !sent_later && said.contains("later:") {
            sent_later = true;
            assist(&control, later.0, later.1, later.2);
        }
        if said.contains("done") {
            return said;
        }
    }
    panic!("the app did not finish; last: {said}");
}

#[test]
fn an_assistant_invocation_waits_for_the_listener_and_comes_in_order() {
    let said = run(
        &[
            ("/cache/shot.png", "Hello", "https://example.com"),
            ("/cache/other.png", "", ""),
        ],
        ("", "later", ""),
    );
    assert_eq!(
        said,
        "opened: later: assist:/cache/shot.png/Hello/https://example.com assist:/cache/other.png/-/- assist:-/later/- done"
    );
}

#[test]
fn an_assistant_invocation_with_nothing_reaches_no_listener() {
    let said = run(&[("", " \n ", "")], ("", "", ""));
    assert_eq!(said, "opened: later: done");
}
