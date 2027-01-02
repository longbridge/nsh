//! Real macOS `CoreTextEngine` + `Editor` caret alignment tests verifying
//! that `Editor` measures text in the app's resolved `shaping_locale` (fixing
//! `#8945` in English apps where unlocalized measurement drifted by up to
//! 24 pt against `Text` drawn in `en`, and re-measuring on runtime locale
//! changes).

#![cfg(all(target_os = "macos", feature = "dev"))]

use std::sync::{Arc, Mutex};

use nsh_base::{
    EditorPosition,
    editor::{Editor, EditorApi, EditorEvent, EditorSelection, editor},
};
use nsh_core::{
    Affinity, AttributedText, FontFamily, MountItem, Points, ResolvedTextStyle, Size, TextEngine,
    TextPosition,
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
    soft_wrap: bool,
    width: f32,
}

#[component]
fn EditorCaretHarness(props: EditorCaretProps) -> impl IntoElement {
    let mut ed = editor()
        .default_value(props.text)
        .line_numbers(false)
        .soft_wrap(props.soft_wrap)
        .font_size(px(props.font_size))
        .size_full();
    if let Some(fam) = props.font_family {
        ed = ed.font_family(SharedString::from(fam));
    }
    view()
        .test_id("editor")
        .w(px(props.width))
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
    caret_at(app).0
}

/// The middle of the caret across, and its top.
fn caret_at(app: &Headless) -> (f32, f32) {
    let caret = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| (n.bounds.size.width.0 - 2.0).abs() < 0.01 && n.bounds.size.height.0 >= 10.0)
        .expect("a visible 2pt caret bar");
    let (origin, size) = (caret.bounds.origin, caret.bounds.size);
    (origin.x.0 + size.width.0 / 2.0, origin.y.0)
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
                soft_wrap: false,
                width: 1200.0,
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

/// An editor of `text` in an app in Chinese, 1200 pt wide.
fn open_in_chinese(text: &str, soft_wrap: bool) -> Headless {
    open_in_chinese_at(text, soft_wrap, 1200.0)
}

fn open_in_chinese_at(text: &str, soft_wrap: bool, width: f32) -> Headless {
    let text = text.to_owned();
    let mut config = EngineConfig {
        viewport: Size::new(px(1200.0), px(160.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<EditorCaretHarness>(
            move || EditorCaretProps {
                text: text.clone(),
                font_family: None,
                font_size: 13.0,
                soft_wrap,
                width,
            },
        ))
    };
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    config.environment.locale = Locale::parse("zh-Hans").unwrap();
    let mut app = Headless::start_with_text_engine(config, CoreTextEngine::default).unwrap();
    app.first_render().unwrap();
    app.type_text("id:editor", "").unwrap();
    app
}

/// The x of every character's start, and of the end, where CoreText draws
/// the whole line `text`.
fn drawn_xs(text: &str) -> Vec<f32> {
    let engine = CoreTextEngine::default();
    let mut line = AttributedText {
        no_wrap: true,
        max_lines: 1,
        locale: Some(Locale::parse("zh-Hans").unwrap()),
        ..Default::default()
    };
    line.push(
        text,
        ResolvedTextStyle {
            font_family: Some(FontFamily::new("monospace")),
            font_size: Points(13.0),
            font_weight: 400,
            ..Default::default()
        },
    );
    let prepared = engine.prepare(&line);
    let layout = engine.layout(&prepared, engine.measure(&prepared, None));
    let mut at = 0;
    let mut xs = vec![0.0];
    for c in text.chars() {
        at += c.len_utf16() as u32;
        let position = TextPosition::new(at, Affinity::Upstream);
        xs.push(engine.caret_rect(&layout, position).unwrap().origin.x.0);
    }
    xs
}

/// Lines whose marks CoreText spaces by what is around them, in Chinese.
const SPACED: [&str; 10] = [
    "// 调用 API，返回 JSON（见文档）。",
    "中文，API 中文，再来 API，结束。",
    "打开文件，3 个参数：path、mode、flag。",
    "“你好”，他说：“世界！”",
    "这是一段长测试：逗号，句号。问号？感叹号！括号（一）、（二），书名号《测试》。",
    "let s = \"你好，world！\"; // 打招呼，再见。",
    "a，b？c。d",
    "（（测试））。ID",
    // Chinese and Latin side by side, which CoreText draws apart.
    "我们使用NSH写App，调用API返回JSON。",
    "共3个平台和12个用例在Linux上运行",
];

#[test]
fn editor_carets_are_where_coretext_draws_the_row() {
    for text in SPACED {
        let mut app = open_in_chinese(text, false);
        app.press_key("cmd+left").unwrap();
        let start = caret_x(&app);
        for (i, x) in drawn_xs(text).into_iter().enumerate() {
            if i > 0 {
                app.press_key("right").unwrap();
            }
            let caret = caret_x(&app) - start;
            assert!(
                (caret - x).abs() <= 1.0,
                "{text:?} at {i}: the caret is at {caret:.1}, the text at {x:.1}"
            );
        }
    }
}

#[test]
fn a_press_lands_beside_the_character_coretext_draws_there() {
    let text = "这是：逗号，API 中文。问号？（一）、（二），path、mode、flag。";
    let xs = drawn_xs(text);
    let mut app = open_in_chinese(text, false);
    app.press_key("cmd+left").unwrap();
    let start = caret_x(&app);
    let count = xs.len() - 1;
    for (part, after) in [(0.2, 0), (0.8, 1)] {
        for i in 0..count {
            // Far from the one before: two near each other are a double press.
            let i = i * 11 % count;
            let at = xs[i] + (xs[i + 1] - xs[i]) * part;
            let at = nsh_core::Point::new(px(at), px(8.0));
            app.press_at(&format!("text:{text}"), at).unwrap();
            let caret = caret_x(&app) - start;
            let x = xs[i + after];
            assert!(
                (caret - x).abs() <= 1.0,
                "a press at {at:?}: the caret is at {caret:.1}, the text at {x:.1}"
            );
        }
    }
}

#[test]
fn typing_beside_a_mark_moves_the_caret_once() {
    let text = "问号？感叹号！括号（一）、（二），书名号《测试》";
    let mut app = open_in_chinese(text, false);
    app.press_key("cmd+left").unwrap();
    let start = caret_x(&app);
    app.press_key("cmd+right").unwrap();
    let frames = Arc::new(Mutex::new(Vec::new()));
    let seen = frames.clone();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::Frame { frame, .. } = item
                && (frame.size.width.0 - 2.0).abs() < 0.01
            {
                seen.lock().unwrap().push(frame.origin.x.0);
            }
        }
    });
    app.type_text("id:editor", "。").unwrap();
    // The platform's layout is known before the frame goes out: no frame
    // has the caret where the widths alone put it.
    assert_eq!(frames.lock().unwrap().len(), 1);
    let x = *drawn_xs(&format!("{text}。")).last().unwrap();
    let caret = caret_x(&app) - start;
    assert!((caret - x).abs() <= 1.0, "caret {caret:.1}, text {x:.1}");
}

#[test]
fn a_tab_and_a_wrap_keep_carets_on_the_drawn_row() {
    // A tab is drawn as spaces, and each row of a wrapped line is a text.
    let line = "\t读取配置，失败时返回默认值（见文档）；不要重试，否则会丢失数据。".repeat(4);
    let mut app = open_in_chinese(&line, true);
    app.press_key("cmd+left").unwrap();
    app.press_key("cmd+left").unwrap();
    let rows: Vec<(String, f32)> = app
        .screen()
        .layout_nodes()
        .into_iter()
        .filter_map(|n| n.text)
        .map(|t| (t.text.text.to_string(), t.content.size.width.0))
        .filter(|(text, _)| text.contains("，"))
        .collect();
    assert!(rows.len() > 1, "{rows:?}");
    for (text, width) in &rows {
        // The row's end is not cut off.
        let drawn = *drawn_xs(text).last().unwrap();
        assert!(drawn <= width + 1.0, "{text:?} is {drawn} in {width}");
    }
    let start = caret_x(&app);
    // Before the last character of the first row: its end is where the
    // second starts.
    app.press_key("cmd+right").unwrap();
    app.press_key("left").unwrap();
    let xs = drawn_xs(&rows[0].0);
    let (x, caret) = (xs[xs.len() - 2], caret_x(&app) - start);
    assert!((caret - x).abs() <= 1.0, "caret {caret:.1}, text {x:.1}");
}

#[test]
fn a_line_separator_inside_a_row_does_not_send_the_caret_back() {
    // CoreText draws what follows it on a line of its own: no x there is one
    // in the row.
    let text = "用户写入，配置。\u{2028}「保存」";
    let mut app = open_in_chinese(text, false);
    app.press_key("cmd+left").unwrap();
    let mut last = caret_x(&app);
    for at in 1..=text.chars().count() {
        app.press_key("right").unwrap();
        let x = caret_x(&app);
        assert!(x >= last, "{at}: {x} after {last}");
        last = x;
    }
}

#[test]
fn what_follows_a_line_break_inside_a_row_is_not_drawn_over_the_next() {
    for mark in ['\u{2028}', '\u{2029}', '\u{85}', '\u{b}', '\u{c}'] {
        for (row, soft_wrap) in [("写入，配置。", false), ("let a", false), ("let a", true)] {
            let app = open_in_chinese(&format!("{row}{mark}保存\n下一行"), soft_wrap);
            let heights: Vec<f32> = app
                .screen()
                .layout_nodes()
                .into_iter()
                .filter_map(|n| n.text.map(|t| (t.text.text.to_string(), n.bounds)))
                .filter(|(text, _)| text.contains(row) || text == "下一行")
                .map(|(_, bounds)| bounds.size.height.0)
                .collect();
            assert_eq!(heights.len(), 2, "{mark:?} {row:?}");
            assert_eq!(heights[0], heights[1], "{mark:?} {row:?}");
        }
    }
}

#[test]
fn typing_past_the_edge_keeps_the_caret_in_view() {
    // CoreText draws the row wider than its widths add up to: each change
    // of script adds a little.
    let width = 400.0;
    let mut app = open_in_chinese_at("", false, width);
    let phrase = "我们使用NSH写App调用API返回JSON并解析";
    let left = caret_x(&app);
    let mut out = Vec::new();
    for (i, c) in phrase.repeat(5).chars().enumerate() {
        app.type_text("id:editor", &c.to_string()).unwrap();
        let x = caret_x(&app);
        // It keeps some points from the edge: the rows' box reaches past it.
        if x < left - 1.0 || x > width - 5.0 {
            out.push((i, x));
        }
    }
    assert!(out.is_empty(), "the caret is out of view: {out:?}");
}

/// An editor with long rows of Chinese and Latin out of view, whose app
/// puts the caret there and scrolls in one handler.
#[component]
fn ScrolledAway() -> impl IntoElement {
    let ed = component_ref::<Editor>();
    let row = "我们使用NSH写App调用API返回JSON并解析".repeat(5);
    let lines: Vec<String> = (0..1260)
        .map(|i| match i {
            15 | 200 => row.clone(),
            _ => format!("第{i}行"),
        })
        .collect();
    let at = signal(String::new());
    let size = signal(13.0f32);
    let content = signal(0.0f32);
    let button = move |id: &str, f: Box<dyn Fn(&EditorApi)>| {
        view()
            .test_id(id)
            .w(px(20.0))
            .h(px(20.0))
            .on_press(move || f(&ed.api::<EditorApi>().unwrap()))
    };
    let caret = |line| vec![EditorSelection::caret(EditorPosition::new(line, 120))];
    view()
        .child(
            view().test_id("editor").w(px(400.0)).h(px(120.0)).child(
                editor()
                    .component_ref(&ed)
                    .default_value(lines.join("\n"))
                    .soft_wrap(false)
                    .font_size(move || px(size.get()))
                    .on_scroll(move |e: &EditorEvent| {
                        if let EditorEvent::Scroll(_, of, _) = e {
                            content.set(of.width.0);
                        }
                    })
                    .size_full(),
            ),
        )
        .child(text(move || at.get()))
        .child(text(move || format!("wide {}", content.get())))
        .child(button("smaller", Box::new(move |_| size.set(3.0))))
        .child(button(
            "select",
            Box::new(move |api| api.set_selections(caret(200))),
        ))
        .child(button(
            "select-then-scroll",
            Box::new(move |api| {
                api.set_selections(caret(200));
                api.set_scroll_offset(point(px(0.0), px(0.0)));
            }),
        ))
        .child(button(
            "insert-then-scroll",
            Box::new(move |api| {
                api.set_selections(caret(15));
                api.insert("写N".into());
                api.set_scroll_offset(point(px(0.0), px(0.0)));
            }),
        ))
        .child(button(
            "reveal-then-select",
            Box::new(move |api| {
                api.reveal_line_at_top(190);
                api.set_selections(caret(200));
            }),
        ))
        .child(button(
            "read",
            Box::new(move |api| {
                let offset = api.scroll_offset();
                at.set(format!("at {} {}", offset.x.0, offset.y.0));
            }),
        ))
}

fn open_scrolled_away() -> Headless {
    let mut config = EngineConfig {
        viewport: Size::new(px(1200.0), px(300.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<ScrolledAway>())
    };
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    config.environment.locale = Locale::parse("zh-Hans").unwrap();
    let mut app = Headless::start_with_text_engine(config, CoreTextEngine::default).unwrap();
    app.first_render().unwrap();
    app
}

/// How wide what the editor of [`ScrolledAway`] scrolls over is.
fn wide(app: &Headless) -> f32 {
    let screen = app.screen();
    let wide = screen
        .texts()
        .into_iter()
        .find_map(|t| t.strip_prefix("wide "));
    wide.unwrap().parse().unwrap()
}

/// Where the editor of [`ScrolledAway`] is scrolled to.
fn scrolled_to(app: &mut Headless) -> (f32, f32) {
    app.press("id:read").unwrap();
    let screen = app.screen();
    let at = screen
        .texts()
        .into_iter()
        .find_map(|t| t.strip_prefix("at "));
    let (x, y) = at.unwrap().split_once(' ').unwrap();
    (x.parse().unwrap(), y.parse().unwrap())
}

#[test]
fn a_caret_row_laid_out_later_does_not_take_a_scroll_back() {
    let mut app = open_scrolled_away();
    app.press("id:select-then-scroll").unwrap();
    // The row of the caret is made some way before it comes into view.
    for step in 0..10 {
        assert_eq!(scrolled_to(&mut app), (0.0, step as f32 * 400.0));
        app.wheel("id:editor", point(px(0.0), px(400.0))).unwrap();
    }

    let mut app = open_scrolled_away();
    app.press("id:insert-then-scroll").unwrap();
    assert_eq!(scrolled_to(&mut app), (0.0, 0.0));

    let mut app = open_scrolled_away();
    app.press("id:reveal-then-select").unwrap();
    let (x, y) = scrolled_to(&mut app);
    assert_eq!(y, 190.0 * 20.0);
    // Sideways, the caret is shown where the platform draws it all the same.
    let mut app = open_scrolled_away();
    app.press("id:select").unwrap();
    assert_eq!(x, scrolled_to(&mut app).0);
    assert!(x > 0.0);
}

#[test]
fn a_drag_to_the_right_never_scrolls_left() {
    let mut app = open_scrolled_away();
    app.press("id:select").unwrap();
    app.type_text("id:editor", "").unwrap();
    app.press_key("cmd+right").unwrap();
    let (end, _) = scrolled_to(&mut app);
    app.drag_and_hold("id:editor", point(px(500.0), px(0.0)), Default::default())
        .unwrap();
    for _ in 0..5 {
        app.wait(std::time::Duration::from_millis(100)).unwrap();
        // The widths of the row add up to less than where it is now.
        assert!(scrolled_to(&mut app).0 >= end);
    }
}

#[test]
fn a_caret_row_scrolled_out_of_view_moves_nothing_sideways() {
    let mut app = open_scrolled_away();
    app.press("id:select").unwrap();
    app.type_text("id:editor", "").unwrap();
    app.press_key("cmd+right").unwrap();
    let (x, y) = scrolled_to(&mut app);
    let at_row = wide(&app);
    // So far that other rows are laid out in its views.
    for _ in 0..3 {
        app.wheel("id:editor", point(px(0.0), px(5000.0))).unwrap();
    }
    assert_eq!(scrolled_to(&mut app), (x, y + 15000.0));
    assert_eq!(wide(&app), at_row);
}

#[test]
fn the_box_of_the_rows_is_as_wide_as_the_caret_s_row() {
    let mut app = open_scrolled_away();
    let at_first = wide(&app);
    app.press("id:select").unwrap();
    app.type_text("id:editor", "").unwrap();
    app.press_key("cmd+right").unwrap();
    let at_row = wide(&app);
    assert!(at_row > at_first);
    // The caret on a row that is laid out already.
    app.press_key("up").unwrap();
    assert!(wide(&app) < at_row);
    app.press_key("down").unwrap();
    app.press_key("cmd+right").unwrap();
    assert_eq!(wide(&app), at_row);
    // No edit: the row fits now.
    app.press("id:smaller").unwrap();
    assert_eq!(wide(&app), 400.0);
}

#[test]
fn a_row_wider_than_measured_keeps_its_last_word() {
    // The widths place rows to a fraction of a point, and leave out the
    // space CoreText puts between `ー` and a letter that is not ASCII: at
    // some widths a row is drawn wider than its room.
    let lines = [
        "// 用户点击「保存」后，应用会写入配置（见文档）；不要重试，否则会丢失数据。",
        "我们使用NSH写App时，调用API返回JSON，再用Rust处理path和mode参数，共3个平台。",
        "ーéーéーéーéーéーéーéーéーéーéーéーéーéーéーéーéーéーé",
    ];
    for (line, width) in lines
        .into_iter()
        .flat_map(|l| (300..330).map(move |w| (l, w)))
    {
        let app = open_in_chinese_at(line, true, width as f32);
        for node in app.screen().layout_nodes() {
            // It is not wrapped again, and does not scroll sideways.
            if let Some(text) = node.text {
                let (row, width) = (&text.text.text, text.content.size.width.0);
                let drawn = *drawn_xs(row).last().unwrap();
                assert!(drawn <= width + 0.1, "{row:?} is {drawn} in {width}");
            }
            if let Some(content) = node.scroll.and_then(|s| s.content_size) {
                let room = node.bounds.size.width.0 + 1.0;
                assert!(content.width.0 <= room, "{content:?} in {room}");
            }
        }
    }
}

/// CoreText draws the space between `ー` and `é` where the user's languages
/// have Chinese. It reads them once per process, so this is a run of its own.
#[test]
fn a_caret_at_the_end_of_a_full_row_stays_there_up_and_down() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["a_caret_at_the_end_of_a_row_wider_than_its_room", "--exact"])
        .args(["--ignored", "--nocapture", "--"])
        .args(["-AppleLanguages", "(\"zh-Hans\")"])
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    let text = String::from_utf8_lossy(&text);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

#[test]
#[ignore = "a_caret_at_the_end_of_a_full_row_stays_there_up_and_down runs it"]
fn a_caret_at_the_end_of_a_row_wider_than_its_room() {
    // The first line is one row drawn wider than its room, which the spaces
    // between `ー` and `é` take it over: rows wrap by those beside ASCII
    // alone.
    let line = "ーéーéーéーéーéーéーéーéーéーéーéーé";
    let drawn = *drawn_xs(line).last().unwrap();
    let mut wider = 0;
    for width in drawn as i32..drawn as i32 + 80 {
        let mut app = open_in_chinese_at(&format!("{line}\n{line}"), true, width as f32);
        app.type_text("id:editor", "").unwrap();
        app.press_key("cmd+down").unwrap();
        let rows = app.screen().layout_nodes().into_iter();
        if !rows.filter_map(|n| n.text).any(|t| t.text.text == line) {
            // It wraps.
            continue;
        }
        app.press_key("cmd+left").unwrap();
        let start = caret_x(&app);
        app.press_key("cmd+right").unwrap();
        let end = caret_at(&app);
        wider += i32::from(end.0 - start < drawn - 1.0);
        app.press_key("up").unwrap();
        let (x, y) = caret_at(&app);
        assert_eq!(x, end.0, "at {width}, text {drawn}");
        assert!(y < end.1);
        app.press_key("down").unwrap();
        assert_eq!(caret_at(&app), end, "at {width}, text {drawn}");
    }
    assert!(wider > 0, "no row was drawn wider than its room");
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
                soft_wrap: false,
                width: 1200.0,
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
