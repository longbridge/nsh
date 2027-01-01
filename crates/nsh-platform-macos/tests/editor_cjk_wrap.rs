//! Where the Editor wraps text in Chinese and Latin: CoreText draws the two
//! apart where they meet, which no character's own width tells.
#![cfg(all(target_os = "macos", feature = "dev"))]

use nsh_base::editor::editor;
use nsh_core::{
    AttributedText, FontFamily, Points, ResolvedTextStyle, Size, TextEngine,
    platform::{Idiom, Locale, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_platform_macos::CoreTextEngine;
use nsh_testing::Headless;

#[derive(Clone, PartialEq, Props)]
struct WrapProps {
    text: String,
    width: f32,
}

#[component]
fn WrapHarness(props: WrapProps) -> impl IntoElement {
    view().w(px(props.width)).h(px(200.0)).child(
        editor()
            .default_value(props.text)
            .line_numbers(false)
            .soft_wrap(true)
            .font_size(px(13.0))
            .size_full(),
    )
}

fn chinese() -> Locale {
    Locale::parse("zh-Hans").unwrap()
}

/// The rows of `text` in an app in Chinese, each with where it ends in the
/// view `width` wide.
fn rows(text: &'static str, width: f32) -> Vec<(String, f32)> {
    let mut config = EngineConfig {
        viewport: Size::new(px(1200.0), px(300.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<WrapHarness>(move || {
            WrapProps {
                text: text.to_owned(),
                width,
            }
        }))
    };
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    config.environment.locale = chinese();
    let mut app = Headless::start_with_text_engine(config, CoreTextEngine::default).unwrap();
    app.first_render().unwrap();
    let mut rows: Vec<_> = app
        .screen()
        .layout_nodes()
        .into_iter()
        .filter_map(|node| node.text)
        .filter(|text| !text.text.text.is_empty())
        .map(|text| (text.text.text.to_string(), text.content.origin))
        .collect();
    rows.sort_by(|a, b| a.1.y.0.total_cmp(&b.1.y.0));
    rows.into_iter()
        .map(|(row, origin)| {
            let end = origin.x.0 + drawn_width(&row);
            (row, end)
        })
        .collect()
}

/// How wide CoreText draws `text` on one line.
fn drawn_width(text: &str) -> f32 {
    let engine = CoreTextEngine::default();
    let mut line = AttributedText {
        no_wrap: true,
        max_lines: 1,
        locale: Some(chinese()),
        ..Default::default()
    };
    let style = ResolvedTextStyle {
        font_family: Some(FontFamily::new("monospace")),
        font_size: Points(13.0),
        font_weight: 400,
        ..Default::default()
    };
    line.push(text, style);
    let prepared = engine.prepare(&line);
    engine.measure_advance(&prepared).0
}

#[test]
fn rows_wrap_at_the_width_coretext_draws() {
    for text in [
        "我们使用NSH写App时，调用API返回JSON，再用Rust处理path和mode参数，共3个平台和12个用例。",
        "用(NSH)写App[3]和C++与50%的foo/bar，日本語とEnglishのテスト、café和Straße与я字。",
        "ユーザーIDとサーバーURL、・iPhone・iPad、二〇2六年〆A、ｱｲｳABC、３A４＊B、ユーザーIDとサーバーURL",
        "// 用户点击「保存」后，应用会写入配置（见文档）；不要重试，否则会丢失数据。",
    ] {
        for width in (300..340).map(|width| width as f32) {
            let rows = rows(text, width);
            let shown: String = rows.iter().map(|(row, _)| row.as_str()).collect();
            assert_eq!(shown, text, "{width} wide");
            for (row, end) in rows {
                assert!(end <= width + 0.01, "{row:?} ends at {end} of {width}");
            }
        }
    }
}
