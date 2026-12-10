//! `onPagePosition` from TSX: a view hears its top left corner move in
//! the root view, here as the window is resized.

use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use nsh_core::{MountBatch, MountItem, Size, geometry::px};
use nsh_engine::Environment;

const APP: &str = r#"import { mount, signal, Text, View } from "nsh";

function App() {
  const ys = signal<number[]>([]);
  return (
    <View style={{ flexGrow: 1 }}>
      <Text>{"log " + ys().join("|")}</Text>
      <View style={{ flexGrow: 1 }} />
      <View style={{ height: 20 }} onPagePosition={(e) => ys.update((l) => [...l, e.pagePosition.y])} />
    </View>
  );
}

mount(App);
"#;

/// The last `log ` text the batches show, waiting until it ends with
/// `want`.
fn until_log(rx: &Receiver<MountBatch>, want: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut last = String::new();
    while let Ok(batch) = rx.recv_deadline(deadline) {
        for item in &batch.items {
            if let MountItem::Text { text, .. } = item
                && text.text.starts_with("log ")
            {
                last = text.text.clone();
            }
        }
        if last.ends_with(want) {
            return last;
        }
    }
    panic!("no log ending with {want:?}; last: {last:?}");
}

/// The view at the bottom is told where it is once laid out, then again
/// as a resize moves it (the core's tests cover scrolls and ancestors).
#[test]
fn a_view_hears_its_page_position_from_tsx() {
    let (engine, rx) = crate::components::start_with(APP, Environment::default(), None, None);
    // 844 high: 20 above the bottom.
    until_log(&rx, "log 824");
    engine.control().resize(Size::new(px(390.0), px(600.0)));
    assert_eq!(until_log(&rx, "|580"), "log 824|580");
}
