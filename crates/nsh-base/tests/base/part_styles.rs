//! What a Rust app gives a component's parts counts as a TSX app's does: a
//! part's style wins over the part's class, and a popup lines up with its
//! trigger's own box, also where the layout stretches the trigger.

use nsh_base::{button, menu, menu_item, popover, progress};
use nsh_core::{
    Size,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[component]
fn Screen() -> impl IntoElement {
    view()
        .p(px(20.0))
        .w(px(440.0))
        .child(
            progress()
                .value(50.0)
                .track_class("h-[8px]")
                .track_style(|s| s.h(px(20.0)))
                .indicator_class("h-full")
                .child(view().test_id("after").h(px(1.0))),
        )
        .child(
            popover()
                .align(Align::Start)
                .trigger(button().test_id("popover").child(text("Open")))
                .child(view().test_id("content").size(px(40.0))),
        )
        .child(
            menu()
                .align(Align::Start)
                .trigger(button().test_id("menu").child(text("Open")))
                .child(menu_item().child(view().test_id("item").size(px(40.0)))),
        )
}

fn start() -> Headless {
    let mut config = EngineConfig {
        viewport: Size::new(px(800.0), px(600.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<Screen>())
    };
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).expect("the engine starts");
    app.first_render().unwrap();
    app
}

fn left(app: &Headless, selector: &str) -> f32 {
    let layout = app.screen().layout(selector).unwrap().expect("laid out");
    layout.bounds.origin.x.0
}

#[test]
fn a_part_style_wins_over_the_parts_class() {
    let app = start();
    let after = app.screen().layout("id:after").unwrap().unwrap();
    assert_eq!(after.bounds.origin.y.0, 40.0, "below a track 20 tall");
}

#[test]
fn a_popup_lines_up_with_a_stretched_triggers_own_box() {
    for (trigger, content) in [("id:popover", "id:content"), ("id:menu", "id:item")] {
        let mut app = start();
        let shown = app.screen().layout(trigger).unwrap().unwrap().bounds;
        assert_eq!(shown.size.width.0, 400.0, "stretched");
        app.press(trigger).unwrap();
        app.wait_for(content).unwrap();
        assert_eq!(left(&app, content), shown.origin.x.0, "{trigger}");
    }
}
