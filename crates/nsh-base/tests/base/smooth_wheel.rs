//! A window's `smoothWheel` reaches the scroll views the components make
//! themselves, their popups' included.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
    time::Duration,
};

use nsh_base::{
    CommandItem, DataTableColumn, DataTableRows, SelectItem, TreeItem, command, data_table,
    diff_view, editor, select, tree,
};
use nsh_core::{
    MountItem, NodeId, Size,
    desktop::WindowAttributes,
    element::{Root, desktop::window},
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[derive(Clone, PartialEq, Props)]
struct AppProps {
    part: String,
    smooth: bool,
}

fn part(name: &str) -> AnyElement {
    let rows = 0..200;
    match name {
        "tree" => tree()
            .items(
                rows.map(|i| TreeItem::new(format!("{i}"), format!("{i}")))
                    .collect::<Vec<_>>(),
            )
            .into_element(),
        "editor" => editor()
            .default_value("a line\n".repeat(200))
            .size_full()
            .into_element(),
        "rich editor" => nsh_base::rich_editor::view::rich_editor()
            .size_full()
            .into_element(),
        "table" => {
            let mut column = DataTableColumn::default();
            column.key = "n".into();
            data_table()
                .h(px(200.0))
                .columns(vec![column])
                .data(DataTableRows::new(200).numbers("n", rows.map(f64::from)))
                .into_element()
        }
        "command" => command()
            .items(
                rows.map(|i| CommandItem::new(format!("{i}"), format!("{i}")))
                    .collect::<Vec<_>>(),
            )
            .h(px(200.0))
            .into_element(),
        "diff" => diff_view()
            .patch(format!(
                "--- a/a.txt\n+++ b/a.txt\n@@ -1,1 +1,200 @@\n line\n{}",
                "+added\n".repeat(199)
            ))
            .size_full()
            .into_element(),
        "select" => select()
            .items(
                rows.map(|i| SelectItem::new(format!("{i}"), format!("{i}")))
                    .collect::<Vec<_>>(),
            )
            .trigger(view().w(px(160.0)).h(px(30.0)).child(text("Pick")))
            .into_element(),
        _ => unreachable!(),
    }
}

#[component]
fn App(props: AppProps) -> impl IntoElement {
    let name = props.part;
    let mut attributes = WindowAttributes::default();
    attributes.smooth_wheel = Some(props.smooth);
    window()
        .id("main")
        .attributes(attributes)
        .content(move || view().w(px(400.0)).h(px(300.0)).child(part(&name)))
}

/// The component's scroll views, and those that glide.
fn scroll_views(part: &'static str, smooth: bool) -> (usize, usize) {
    let mut config = EngineConfig {
        viewport: Size::new(px(800.0), px(900.0)),
        clock: nsh_engine::Clock::manual(std::time::SystemTime::now()),
        ..EngineConfig::new(Root::new::<App>(move || AppProps {
            part: part.into(),
            smooth,
        }))
    };
    config.environment.os = Os::Linux;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).expect("the engine starts");
    let seen = Arc::new(Mutex::new((
        BTreeSet::<NodeId>::new(),
        HashMap::<NodeId, bool>::new(),
    )));
    let into = seen.clone();
    app.observe(move |_, batch| {
        let mut seen = into.lock().unwrap();
        for item in &batch.items {
            match item {
                MountItem::ScrollConfig { id, .. } => {
                    seen.0.insert(*id);
                }
                MountItem::ScrollBehavior { id, behavior } => {
                    seen.1.insert(*id, behavior.smooth_wheel);
                }
                _ => {}
            }
        }
    });
    app.first_render().unwrap();
    app.run_for(Duration::from_millis(500)).unwrap();
    if part == "select" {
        app.press("role:combobox").unwrap();
        app.run_for(Duration::from_millis(500)).unwrap();
    }
    let seen = seen.lock().unwrap();
    let glide = seen.0.iter().filter(|id| seen.1.get(id) == Some(&true));
    (seen.0.len(), glide.count())
}

#[test]
fn components_follow_their_windows_smooth_wheel() {
    for part in [
        "tree",
        "editor",
        "rich editor",
        "table",
        "command",
        "diff",
        "select",
    ] {
        let (all, glide) = scroll_views(part, true);
        assert!(all > 0, "{part} scrolls");
        assert_eq!(glide, all, "{part}");
        assert_eq!(scroll_views(part, false), (all, 0), "{part}, off");
    }
}
