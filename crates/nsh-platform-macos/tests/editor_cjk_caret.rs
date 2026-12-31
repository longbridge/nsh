//! Real macOS `CoreTextEngine` + `Editor` caret alignment tests verifying
//! that `Editor` measures text in the app's resolved `shaping_locale` (fixing
//! `#8945` in English apps where unlocalized measurement drifted by up to
//! 24 pt against `Text` drawn in `en`, and re-measuring on runtime locale
//! changes).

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
struct EditorCaretProps {
    text: String,
    font_family: Option<String>,
    font_size: f32,
}

#[component]
fn EditorCaretHarness(props: EditorCaretProps) -> impl IntoElement {
    let mut ed = editor()
        .default_value(props.text)
        .line_numbers(false)
        .font_size(px(props.font_size))
        .size_full();
    if let Some(fam) = props.font_family {
        ed = ed.font_family(SharedString::from(fam));
    }
    view()
        .test_id("editor")
        .w(px(1200.0))
        .h(px(120.0))
        .child(ed)
}

fn coretext_advance(text: &str, font_family: Option<&str>, font_size: f32, locale: Locale) -> f32 {
    let engine = CoreTextEngine::default();
    let mut t = AttributedText {
        no_wrap: true,
        max_lines: 1,
        locale: Some(locale),
        ..Default::default()
    };
    t.push(
        text,
        ResolvedTextStyle {
            font_family: Some(FontFamily::new(font_family.unwrap_or("monospace"))),
            font_size: Points(font_size),
            font_weight: 400,
            ..Default::default()
        },
    );
    let p = engine.prepare(&t);
    engine.measure_advance(&p).0
}

fn caret_x(app: &Headless) -> f32 {
    let caret = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| (n.bounds.size.width.0 - 2.0).abs() < 0.01 && n.bounds.size.height.0 >= 10.0)
        .expect("a visible 2pt caret bar");
    caret.bounds.origin.x.0 + caret.bounds.size.width.0 / 2.0
}

fn editor_end_caret(
    sample: &str,
    font_family: Option<&str>,
    font_size: f32,
    locale: Locale,
) -> f32 {
    let sample_owned = sample.to_owned();
    let fam_owned = font_family.map(str::to_owned);
    let mut config = EngineConfig {
        viewport: Size::new(px(1200.0), px(160.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<EditorCaretHarness>(
            move || EditorCaretProps {
                text: sample_owned.clone(),
                font_family: fam_owned.clone(),
                font_size,
            },
        ))
    };
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    config.environment.locale = locale;
    let mut app = Headless::start_with_text_engine(config, CoreTextEngine::default).unwrap();
    app.first_render().unwrap();
    app.type_text("id:editor", "").unwrap();
    app.press_key("cmd+left").unwrap();
    let start_x = caret_x(&app);
    app.press_key("cmd+right").unwrap();
    caret_x(&app) - start_x
}

#[test]
fn editor_caret_matches_coretext_advance_in_english_locale() {
    let en = Locale::parse("en").unwrap();
    let samples = [
        "abcdefgh",
        "继续注意",
        "继续，注意",
        "a，b？c。d",
        "继续，，注意",
        "（（测试））。",
        "（（测试））。ID",
        "，，，，，",
        "（（（（（ID",
        "测试），（测试",
        "测试，（测试）",
        "测试，。！？；：",
        "《书名》、「引用」、【注释】",
        "这是一段长测试：逗号，句号。问号？感叹号！括号（一）、（二），书名号《测试》；连续标点），（测试！",
    ];

    for font in [None, Some("system-ui")] {
        let label = font.unwrap_or("monospace");
        for sample in samples {
            let caret = editor_end_caret(sample, font, 13.0, en);
            let drawn = coretext_advance(sample, font, 13.0, en);
            let diff = caret - drawn;
            assert!(
                diff.abs() <= 1.5,
                "locale=en font={label} sample={sample:?}: caret={caret:.2} vs coretext={drawn:.2} (diff={diff:+.2})"
            );
        }
    }
}

#[test]
fn editor_caret_updates_when_app_locale_changes_at_runtime() {
    let sample = "（（测试））。ID";
    let en = Locale::parse("en").unwrap();
    let zh = Locale::parse("zh-Hans").unwrap();
    let mut config = EngineConfig {
        viewport: Size::new(px(1200.0), px(160.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<EditorCaretHarness>(
            move || EditorCaretProps {
                text: sample.to_owned(),
                font_family: None,
                font_size: 13.0,
            },
        ))
    };
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    config.environment.locale = en;
    let mut app = Headless::start_with_text_engine(config, CoreTextEngine::default).unwrap();
    app.first_render().unwrap();
    app.type_text("id:editor", "").unwrap();
    app.press_key("cmd+left").unwrap();
    let start_x = caret_x(&app);
    app.press_key("cmd+right").unwrap();

    let en_caret = caret_x(&app) - start_x;
    let en_drawn = coretext_advance(sample, None, 13.0, en);
    assert!(
        (en_caret - en_drawn).abs() <= 1.5,
        "en caret {en_caret:.2} != drawn {en_drawn:.2}"
    );

    // Switching the app locale at runtime must re-measure the Editor in the
    // new `shaping_locale` (moving the caret substantially left in `zh-Hans`).
    app.set_environment("switch to zh-Hans", |e| e.locale = zh)
        .unwrap();
    let zh_caret = caret_x(&app) - start_x;
    assert!(
        en_caret - zh_caret > 10.0,
        "caret must update across locale switch (en={en_caret:.2}, zh={zh_caret:.2})"
    );
    let started = editor_end_caret(sample, None, 13.0, zh);
    assert!(
        (zh_caret - started).abs() <= 0.1,
        "switched to zh {zh_caret:.2} != started in zh {started:.2}"
    );
}
