//! `TextView.stream` of `nsh/base`: an app reads a reply as it grows and
//! gets, on every update, the document `TextView.parse` makes of the same
//! text: through a fenced code block still open, a table, and an edit that
//! does not extend the text.

use std::time::Duration;

use nsh_core::{ApproxTextEngine, MountItem, Size, geometry::px};
use nsh_engine::{Bundle, Engine, EngineConfig};

use crate::ChannelSink;

const APP: &str = r##"import { mount, Text } from "nsh";
import { TextView } from "nsh/base";

const reply = "# Plan\n\nRun:\n\n```sh\nmake test\nmake lint\n```\n\n| a | b |\n| - | - |\n| 1 | 2 |\n";
const texts = [...Array.from({ length: reply.length }, (_, i) => reply.slice(0, i + 1)), "# Done" + reply.slice(6)];
const stream = TextView.stream({ streaming: true });
const differs = texts.filter(
  (text) => JSON.stringify(stream.update(text)) !== JSON.stringify(TextView.parse(text, { streaming: true })),
);
const last = TextView.stream().update(reply).blocks.map((b) => b.type).join(",");
mount(() => <Text>{`streamed ${texts.length} differs ${differs.length} blocks ${last}`}</Text>);
"##;

fn bundle(app: &str) -> Bundle {
    let dir = crate::temporary_root().join(format!("nsh-text-view-stream-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("App.tsx");
    std::fs::write(&entry, app).unwrap();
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

#[test]
fn a_streams_updates_are_the_documents_parse_makes() {
    let (tx, rx) = crossbeam_channel::unbounded();
    let config = EngineConfig {
        viewport: Size::new(px(400.0), px(600.0)),
        ui_sets: vec![nsh_base::registry()],
        ..EngineConfig::new(bundle(APP))
    };
    let engine = Engine::start(config, || ApproxTextEngine, ChannelSink(tx)).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut shown = String::new();
    while !shown.starts_with("streamed") && std::time::Instant::now() < deadline {
        if let Ok(batch) = rx.recv_timeout(Duration::from_millis(100)) {
            for item in batch.items {
                if let MountItem::Text { text, .. } = item {
                    shown = text.text.to_string();
                }
            }
        }
    }
    assert_eq!(
        shown,
        "streamed 76 differs 0 blocks heading,paragraph,codeBlock,table"
    );
    drop(engine);
}
