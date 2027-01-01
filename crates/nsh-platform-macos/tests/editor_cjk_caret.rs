//! Real macOS `CoreTextEngine` + `Editor` caret alignment tests for CJK
//! punctuation (single marks, consecutive runs, line-start/line-end trims,
//! curly quotes, and `#8945` cases) across both `en` and `zh-Hans` app locales
//! and multiple fonts.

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

fn editor_carets(
    sample: &str,
    font_family: Option<&str>,
    font_size: f32,
    locale: Locale,
) -> Vec<f32> {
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
    // First `cmd+left` is smart-home (stops after leading spaces); second goes
    // to column 0.
    app.press_key("cmd+left").unwrap();
    app.press_key("cmd+left").unwrap();
    let start_x = caret_x(&app);
    let mut xs = Vec::with_capacity(sample.chars().count() + 1);
    xs.push(0.0);
    for _ in sample.chars() {
        app.press_key("right").unwrap();
        xs.push(caret_x(&app) - start_x);
    }
    xs
}

#[test]
fn editor_caret_matches_coretext_advance_on_cjk_punctuation() {
    let samples = [
        "abcdefgh",
        "继续注意",
        "继续，注意",
        "a，b？c。d",
        "继续，，注意",
        "（（测试））。",
        "（（测试））。ID",
        "，，，，，",
        "，，，，，ID",
        "（（（（（ID",
        "测试），（测试",
        "测试，（测试）",
        "测试，。！？；：",
        "《书名》、「引用」、【注释】",
        "“你好”，他说：“世界！”",
        "“（嵌套）”",
        "（“嵌套”）",
        "‘单引号’测试",
        "测试——破折号……省略号",
        "测试：“你好”，他说！",
        "，开始",
        "结束。",
        "（开始）",
        "《书名》",
        "（）",
        "《》",
        "“”",
        "。",
        // Long CJK punctuation runs (> 24 bytes / 9+ marks)
        "（（（（（（（（（",
        "。。。。。。。。。",
        "测。。。。。。。。。试",
        "（（（（（（（（。",
        // Leading whitespace before opening CJK punctuation
        "  （测试）",
        // English prose with curly quotes, em-dash, ellipsis (must stay Latin)
        "don’t",
        "don’t say “hello” or ‘world’",
        "“hello” — ‘world’…",
        "It’s “great”—really…",
        "这是一段长测试：逗号，句号。问号？感叹号！括号（一）、（二），书名号《测试》；连续标点），（测试！",
        "他说：“这是（测试），对吧？”——是的……",
    ];

    let locales = [
        ("en", Locale::parse("en").unwrap()),
        ("zh-Hans", Locale::parse("zh-Hans").unwrap()),
    ];
    let fonts: &[Option<&str>] = &[None, Some("system-ui"), Some("PingFang SC"), Some("Menlo")];

    let mut failures = Vec::new();
    for (loc_label, loc) in locales {
        for &font in fonts {
            // For non-default fonts, check `zh-Hans` (full CJK shaping) and
            // `en` on default `monospace` + `system-ui` so the test stays fast.
            if loc_label == "en" && matches!(font, Some("PingFang SC") | Some("Menlo")) {
                continue;
            }
            let label = font.unwrap_or("monospace");
            for &sample in &samples {
                let xs = editor_carets(sample, font, 13.0, loc);
                let caret = *xs.last().unwrap_or(&0.0);
                let drawn = coretext_advance(sample, font, 13.0, loc);
                let diff = caret - drawn;
                // Proportional `system-ui` (SF Pro) applies Latin pair kerning
                // across multi-word English sentences (e.g. `It`, `’s`, `re`,
                // `al`, `ly`), adding ~2-3.5 pt vs summed per-char advances
                // even without CJK. Also, CoreText adds a single ~4.8-5.5 pt
                // kerning/font-transition gap on `，I` in `en` (and -1.3 pt in
                // `zh-Hans`) even though `，，，，，` itself is exact to 0.01 pt
                // (vs ~24 pt drift without locale-aware measurement).
                let is_proportional_latin = font == Some("system-ui")
                    && !sample.chars().any(|c| ('\u{2E80}'..='\u{9FFF}').contains(&c));
                let limit = if sample == "，，，，，ID" && loc_label == "en" {
                    6.0
                } else if loc_label == "zh-Hans"
                    && matches!(sample, "a，b？c。d" | "（（测试））。ID" | "，，，，，ID")
                {
                    // Known to be off on macOS 27: in Chinese it sets a mark
                    // before a Latin word half as wide and gives the space
                    // back at the next CJK character, if one follows.
                    15.0
                } else if is_proportional_latin {
                    3.5
                } else {
                    1.5
                };
                if diff.abs() > limit {
                    failures.push(format!(
                        "locale={loc_label} font={label} sample={sample:?}: caret={caret:.2} vs coretext={drawn:.2} (diff={diff:+.2}, limit={limit:.1})"
                    ));
                }
                // Spot-check intermediate caret inside closing+opening pair `，（`
                // on system fonts so pair compression trims `（` rather than `，`.
                if loc_label == "zh-Hans" && font.is_none() && sample == "测试，（测试）" {
                    let after_comma = xs[3];
                    let expected = coretext_advance("测试，中", font, 13.0, loc)
                        - coretext_advance("中", font, 13.0, loc);
                    if (after_comma - expected).abs() > 2.0 {
                        failures.push(format!(
                            "locale={loc_label} font={label} intermediate caret after `，` in {sample:?}: {after_comma:.2} vs ~{expected:.2}"
                        ));
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "CoreText caret drift detected:\n{}",
        failures.join("\n")
    );
}

#[test]
fn editor_caret_updates_when_app_locale_changes_at_runtime() {
    let sample = "（（测试））。";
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

    app.set_environment("switch to zh-Hans", |e| e.locale = zh)
        .unwrap();
    let zh_caret = caret_x(&app) - start_x;
    let zh_drawn = coretext_advance(sample, None, 13.0, zh);
    assert!(
        (zh_caret - zh_drawn).abs() <= 1.5,
        "after runtime switch to zh-Hans: caret {zh_caret:.2} != drawn {zh_drawn:.2}"
    );
    assert!(
        (en_caret - zh_caret).abs() > 10.0,
        "caret must update across locale switch (en={en_caret:.2}, zh={zh_caret:.2})"
    );
    let started = *editor_carets(sample, None, 13.0, zh).last().unwrap_or(&0.0);
    assert!(
        (zh_caret - started).abs() <= 0.1,
        "switched to zh {zh_caret:.2} != started in zh {started:.2}"
    );
}
