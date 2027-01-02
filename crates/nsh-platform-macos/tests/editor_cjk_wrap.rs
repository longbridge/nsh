//! Where the Editor wraps text in Chinese and Latin: CoreText draws the two
//! apart where they meet, which no character's own width tells.
#![cfg(all(target_os = "macos", feature = "dev"))]

use std::process::Command;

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

/// CoreText draws the space beside words by the user's languages, which it
/// reads once per process: each setting is a run of its own, whatever the
/// languages of the Mac are.
#[test]
fn rows_wrap_at_the_width_coretext_draws() {
    for (languages, inside) in [("(en)", "false"), ("(en, \"zh-Hans\")", "true")] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["rows_wrap_in_the_languages_of_this_process", "--exact"])
            .args(["--ignored", "--nocapture", "--"])
            .args(["-AppleLanguages", languages])
            .env("SPACE_INSIDE", inside)
            .output()
            .unwrap();
        let text = [output.stdout, output.stderr].concat();
        let text = String::from_utf8_lossy(&text);
        assert!(output.status.success(), "{languages}: {text}");
        assert!(text.contains("1 passed"), "{languages}: {text}");
    }
}

#[test]
#[ignore = "rows_wrap_at_the_width_coretext_draws runs it in each language"]
fn rows_wrap_in_the_languages_of_this_process() {
    let apart = |text: &str, c: &str| drawn_width(&format!("{text}{c}")) - drawn_width(text);
    let inside = apart("中中中", "A") > apart("A", "A") + 0.1;
    if let Ok(expected) = std::env::var("SPACE_INSIDE") {
        assert_eq!(inside.to_string(), expected, "the space beside a word");
    }
    let (mut count, mut past, mut early) = (0, vec![], vec![]);
    for text in [
        "我们使用NSH写App时，调用API返回JSON，再用Rust处理path和mode参数，共3个平台和12个用例。",
        "用App写Web和Rust与Linux及Mac和iOS跑的时候用App写Web和Rust与Linux及Mac和iOS跑",
        "用(NSH)写App[3]和C++与50%的foo/bar，日本語とEnglishのテスト、café和Straße与я字。",
        "ユーザーIDとサーバーURL、・iPhone・iPad、二〇2六年〆A、ｱｲｳABC、３A４＊B、ユーザーIDとサーバーURL",
        "// 用户点击「保存」后，应用会写入配置（见文档）；不要重试，否则会丢失数据。",
    ] {
        for width in (300..340).map(|width| width as f32) {
            let rows = rows(text, width);
            let shown: String = rows.iter().map(|(row, _)| row.as_str()).collect();
            assert_eq!(shown, text, "{width} wide");
            count += rows.len();
            for (i, (row, end)) in rows.iter().enumerate() {
                if *end > width + 0.01 {
                    past.push((end - width, row.clone()));
                }
                // A row may break between any two ideographs: the first of
                // the next row had no room.
                let Some((next, _)) = rows.get(i + 1) else {
                    continue;
                };
                let mut next = next.chars();
                let (first, second) = (next.next().unwrap(), next.next().unwrap_or(' '));
                let han = |c: char| ('\u{4e00}'..='\u{9fff}').contains(&c);
                if han(first) && han(second) {
                    let end = end - drawn_width(row) + drawn_width(&format!("{row}{first}"));
                    if end <= width - 0.01 {
                        early.push((width - end, row.clone()));
                    }
                }
            }
        }
    }
    assert!(
        past.is_empty() && early.is_empty(),
        "of {count} rows, {} past their room: {past:?}\n{} broken early: {early:?}",
        past.len(),
        early.len()
    );
}
