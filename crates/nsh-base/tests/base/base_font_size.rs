//! A change of the theme's base font size (the token `font-size`) while the
//! app runs: a `TextView`'s text follows it, and what is in points, code and
//! what the app reads of its window keep their size.

use std::sync::{Arc, Mutex};

use nsh_base::{editor, text_view};
use nsh_core::{
    MountItem,
    element::{pixel_ratio, window},
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[component]
fn Page() -> impl IntoElement {
    view()
        .child(
            view()
                .test_id("larger")
                .h(px(20.0))
                .on_press(|| {
                    let mut theme = nsh_base::Theme::default();
                    theme.set_number("font-size", 20.0);
                    set_tokens(theme);
                })
                .child(text("Larger")),
        )
        // A theme without a base font size.
        .child(
            view()
                .test_id("other")
                .h(px(20.0))
                .on_press(|| set_tokens(nsh_base::Theme::default()))
                .child(text("Other")),
        )
        .child(
            view()
                .test_id("points")
                .w(px(200.0))
                .h(px(24.0))
                .border_1()
                .rounded(px(6.0)),
        )
        .child(
            text_view()
                .markdown("Body\n\n| Head |\n| --- |\n| Cell |\n\n```\ncode\n```\n")
                .code_block_actions(vec![
                    nsh_base::TextViewCodeAction::new("run").with_label("Run"),
                ]),
        )
        .child(
            view()
                .w(px(300.0))
                .h(px(60.0))
                .child(editor().default_value("source").size_full()),
        )
        .child(text(move || {
            let size = window();
            format!(
                "{}x{} @{} rem {}",
                size.width.0,
                size.height.0,
                pixel_ratio(),
                nsh_base::theme().font_size.0
            )
        }))
}

#[test]
fn text_follows_a_change_and_points_code_and_the_window_stay() {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<Page>());
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.wait_for("text:code").unwrap();
    let window = |app: &Headless, rem: &str| {
        let texts = app.screen().match_texts(&format!("text:/ rem {rem}$/"));
        texts.unwrap()[0].strip_suffix(rem).unwrap().to_owned()
    };
    let size = |app: &Headless, text: &str| {
        let style = app.screen().span_style(&format!("text:{text}")).unwrap();
        style.font_size.0
    };
    let points = |app: &Headless| {
        let screen = app.screen();
        let style = screen.view_style("id:points").unwrap().unwrap();
        let bounds = screen.layout("id:points").unwrap().unwrap().bounds;
        (bounds.size, style.border_widths, style.corner_radii)
    };
    let before = (window(&app, "16"), points(&app));
    let fonts =
        |app: &Headless| ["Body", "Head", "Cell", "code", "source"].map(|text| size(app, text));
    let [body, head, cell, code, source] = fonts(&app);
    // The button around a code block's action, whose style is shared.
    let action = |app: &Headless| {
        let layout = app.screen().layout("label:Run").unwrap().unwrap();
        layout.bounds.size.height
    };
    assert_eq!(action(&app), px(24.0));
    for press in ["id:larger", "id:other"] {
        app.press(press).unwrap();
        app.wait_for("text:/ rem 20$/").unwrap();
        assert_eq!((window(&app, "20"), points(&app)), before, "{press}");
        let grown = [body, head, cell].map(|size| size * 1.25);
        let shown = fonts(&app);
        assert_eq!(shown[..3], grown, "{press}");
        assert_eq!(shown[3..], [code, source], "{press}");
        assert_eq!(action(&app), px(30.0), "{press}");
    }
}

const DOT: &str = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

#[component]
fn Pictures() -> impl IntoElement {
    let picture =
        |alt: &str| format!("<img alt=\"{alt}\" src=\"{DOT}\" width=\"12\" height=\"12\">");
    let [line, item, cell, inside] = ["line", "item", "cell", "inside"].map(picture);
    let markdown = format!(
        "Before {line} after\n\n- An item {item}\n\n| Head |\n| --- |\n| A {cell} |\n\n<details open>\n<summary>More</summary>\n\nInside {inside} it\n\n</details>\n"
    );
    view()
        .child(
            view()
                .test_id("larger")
                .h(px(20.0))
                .on_press(|| {
                    let mut theme = nsh_base::Theme::default();
                    theme.set_number("font-size", 20.0);
                    set_tokens(theme);
                })
                .child(text("Larger")),
        )
        .child(text_view().markdown(markdown))
}

/// A picture in a line sits on the middle of its letters, which are larger.
#[test]
fn pictures_in_a_line_follow_a_change() {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<Pictures>());
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    let moved = Arc::new(Mutex::new(std::collections::BTreeMap::new()));
    let into = moved.clone();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::ViewStyle { id, style } = item
                && let [down] = style.transform.ops()
            {
                into.lock().unwrap().insert(*id, down.value);
            }
        }
    });
    app.first_render().unwrap();
    app.wait_for("label:cell").unwrap();
    // The four pictures: nothing else is moved.
    let pictures = || -> Vec<f32> {
        let moved = std::mem::take(&mut *moved.lock().unwrap());
        moved.into_values().collect()
    };
    let before = pictures();
    assert_eq!(before.len(), 4, "{before:?}");
    app.press("id:larger").unwrap();
    app.settle();
    let after = pictures();
    assert_eq!(after.len(), 4, "{after:?}");
    // Half its height, which stays, less a part of the letters' size.
    for (before, after) in before.into_iter().zip(after) {
        let letters = (6.0 - before) * 1.25;
        assert!((6.0 - after - letters).abs() < 0.01, "{before} {after}");
    }
}
