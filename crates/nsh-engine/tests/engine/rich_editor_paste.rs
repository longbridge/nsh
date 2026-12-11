//! Exact-path access follows delivery of a native file paste to the editor's JS listener.
use std::{path::Path, time::Duration};

use nsh_core::{EventKind, EventPayload, MountItem, PasteEvent, platform::clipboard::file_url};

use crate::rust_classes::{shown, start_with};

#[test]
fn rich_editor_grants_only_files_delivered_to_its_paste_listener() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/engine");
    let selected = dir.join("fs.rs");
    let other = dir.join("main.rs");
    let url = |path: &Path| file_url(path.to_str().unwrap());
    let selected_url = url(&selected);
    let app = format!(
        r#"import {{ mount, signal, Text, View }} from "nsh";
import {{ RichEditor }} from "nsh/base";
import fs from "fs/promises";
const enabled = signal(false);
const result = signal("ready");
const read = path => fs.stat(path).then(s => s.isFile(), e => e.code);
const receive = async ({{ paste }}) => {{
  result.set("done " + (paste.uris[0] === {selected_url:?}) + " " +
    (await read({selected:?})) + " " + (await read({other:?})));
}};
mount(() => <View>
  <RichEditor onPasteFiles={{enabled() ? receive : undefined}} />
  <View onFileDragEnter={{() => {{ enabled.set(true); result.set("listening"); }} }} />
  <Text>{{result()}}</Text>
</View>);"#,
    );
    let (engine, rx) = start_with(&app, vec![nsh_base::registry()], Some("{}"));
    let mut sink = None;
    let mut toggle = None;
    while sink.is_none() || toggle.is_none() {
        for item in rx.recv_timeout(Duration::from_secs(5)).unwrap().items {
            if let MountItem::Events { id, events } = item {
                if events.contains(EventKind::Paste) {
                    sink = Some(id);
                }
                if events.contains(EventKind::FileDragEnter) {
                    toggle = Some(id);
                }
            }
        }
    }
    let control = engine.control();
    let paste = |uri| {
        let mut event = PasteEvent::default();
        event.uris.push(uri);
        control.dispatch_event(
            sink.unwrap(),
            EventKind::Paste,
            EventPayload::Paste(Box::new(event)),
        );
    };

    paste(url(&other));
    control.dispatch_event(
        toggle.unwrap(),
        EventKind::FileDragEnter,
        EventPayload::FileDrop(vec![]),
    );
    assert_eq!(shown(&rx, "listening"), "listening");
    paste(selected_url);
    assert_eq!(shown(&rx, "done"), "done true true ERR_ACCESS_DENIED");
}
