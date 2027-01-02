//! Typed root parts reach the document's text before classes and styles;
//! a table's grid takes the app's frame; inline links are stops of Tab,
//! pressed with Return; a link's press reports the modifier keys held;
//! blocks' `first:` and `last:` read their place among the blocks; a
//! right click on a link opens its menu, with the app's items beside it.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use nsh_base::{
    TextViewClasses, TextViewContextMenuSelectEvent, TextViewLinkPressEvent, TextViewMenuItem,
    TextViewPart, TextViewParts, TextViewStyles, TextViewTaskPressEvent, text_view,
};
use nsh_core::{
    Color, Command, MountItem, NodeId, PayloadValue, StyleKey, ViewStyle,
    element::Style,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::{DragOptions, Headless};

/// Every level of heading, one with a link in it and one underlined.
#[component]
fn Headings() -> impl IntoElement {
    text_view().markdown(
        "# One\n\n## Two\n\n### [Three](https://nsh.dev)\n\n#### Four\n\n##### Five\n\n\
         ###### Six\n\nUnder\n---\n",
    )
}

#[test]
fn headings_have_their_level() {
    for idiom in [Idiom::Desktop, Idiom::Terminal] {
        let mut config = EngineConfig::new(nsh_testing::windowed_root::<Headings>());
        config.environment.idiom = idiom;
        let mut app = Headless::start(config).unwrap();
        app.wait_for("Under").unwrap();
        let screen = app.screen();
        let levels: Vec<_> = (0..screen.count("role:header").unwrap())
            .map(|i| {
                screen
                    .accessibility_level(&format!("role:header >> nth={i}"))
                    .unwrap()
            })
            .collect();
        assert_eq!(levels, [1, 2, 3, 4, 5, 6, 2].map(Some), "{idiom:?}");
    }
}

#[component]
fn AnnotatedCode() -> impl IntoElement {
    use nsh_base::text_view::{
        Block, CodeBlock, CustomNode, Document, Inline, TextViewCodeAction, TextViewCodeActionEvent,
    };
    // Annotations are custom nodes shown as their content: spans of the
    // code's text, styled through the `custom` part.
    provide_context(TextViewParts::new().part(TextViewPart::Custom, |s| {
        s.font_weight(FontWeight::SEMIBOLD)
    }));
    let mut code = CodeBlock::new(None, "prefix 日本語 suffix");
    code.id = Some("annotated".into());
    code.wrap = true;
    code.content = vec![
        Inline::text("prefix "),
        Inline::Custom(CustomNode::new("mark").with_text("日本語")),
        Inline::text(" suffix"),
    ];
    let mut fallback = CodeBlock::new(None, "literal <tag>");
    fallback.id = Some("fallback".into());
    fallback.content = vec![Inline::text("replacement")];
    let pressed = signal(String::new());
    view()
        .child(
            text_view()
                .document(Document::new(vec![
                    Block::CodeBlock(code),
                    Block::CodeBlock(fallback),
                ]))
                .code_block_actions(vec![TextViewCodeAction::new("export").with_label("Export")])
                .on_code_block_action(move |e: &TextViewCodeActionEvent| {
                    pressed.set(format!(
                        "{} {}: {}",
                        e.id,
                        e.code.id.as_deref().unwrap_or_default(),
                        e.code.code
                    ));
                }),
        )
        .child(text(move || format!("Pressed {}", pressed.get())))
}

#[test]
fn annotated_code_shows_its_spans_and_hands_its_block_to_actions() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<AnnotatedCode>(),
    ))
    .unwrap();
    app.wait_for("prefix 日本語 suffix").unwrap();
    assert_eq!(
        app.screen().span_style("text:日本語").unwrap().font_weight,
        600
    );
    assert_eq!(
        app.screen().span_style("text:prefix").unwrap().font_weight,
        400
    );
    app.press("label:Export >> nth=0").unwrap();
    app.wait_for("Pressed export annotated: prefix 日本語 suffix")
        .unwrap();
}

/// The hit slop the platforms last got for the code block action
/// Export, with the app on `os`.
fn code_action_slop(os: nsh_core::platform::Os) -> nsh_core::EdgeInsets {
    let seen: Arc<Mutex<Vec<nsh_core::MountItem>>> = Arc::default();
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<AnnotatedCode>());
    config.environment.os = os;
    let mut app = Headless::start(config).unwrap();
    let log = seen.clone();
    app.observe(move |_: &str, batch: &nsh_core::MountBatch| {
        log.lock().unwrap().extend(batch.items.iter().cloned());
    });
    app.wait_for("prefix 日本語 suffix").unwrap();
    let id = app
        .screen()
        .press_target("label:Export >> nth=0")
        .unwrap()
        .expect("the action is pressable");
    seen.lock()
        .unwrap()
        .iter()
        .filter_map(|item| match item {
            nsh_core::MountItem::ViewProps { id: of, props } if *of == id => Some(props.hit_slop),
            _ => None,
        })
        .next_back()
        .unwrap_or_default()
}

#[test]
fn a_code_block_action_presses_past_its_24_point_frame() {
    use nsh_core::{EdgeInsets, platform::Os};
    // 24 x 24 drawn: 28 x 28 for a pointer, 44 x 44 on touch.
    assert_eq!(code_action_slop(Os::MacOs), EdgeInsets::all(px(2.0)));
    assert_eq!(code_action_slop(Os::Ios), EdgeInsets::all(px(10.0)));
}

/// The keyboard reaches the actions of a code block no pointer is over:
/// their row shows while one of them has the focus, and that one its ring.
#[test]
fn code_block_actions_show_while_the_keyboard_is_on_them() {
    let styles: Arc<Mutex<HashMap<NodeId, ViewStyle>>> = Arc::default();
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<AnnotatedCode>());
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    let log = styles.clone();
    app.observe(move |_: &str, batch: &nsh_core::MountBatch| {
        let mut log = log.lock().unwrap();
        for item in &batch.items {
            if let MountItem::ViewStyle { id, style } = item {
                log.insert(*id, (**style).clone());
            }
        }
    });
    app.wait_for("prefix 日本語 suffix").unwrap();
    let action = |app: &Headless, n: usize| {
        app.screen()
            .press_target(&format!("label:Export >> nth={n}"))
            .unwrap()
            .expect("the action is pressable")
    };
    let (first, second) = (action(&app, 0), action(&app, 1));
    // How many of the two rows are hidden, and which actions have a ring.
    let shown = || {
        let styles = styles.lock().unwrap();
        let ring = |id| styles.get(&id).is_some_and(|s| s.outline.width > px(0.0));
        (
            styles.values().filter(|s| s.opacity == 0.0).count(),
            ring(first),
            ring(second),
        )
    };
    assert_eq!(shown(), (2, false, false));
    app.press_key("tab").unwrap();
    assert_eq!(shown(), (1, true, false));
    app.press_key("tab").unwrap();
    assert_eq!(shown(), (1, false, true));
    app.press_key("shift+tab").unwrap();
    assert_eq!(shown(), (1, true, false));
}

/// Two code blocks with an action, and a theme with a ring of its own once
/// pressed.
#[component]
fn ThemedActions() -> impl IntoElement {
    view()
        .child(
            text_view()
                .markdown("```\none\n```\n\n```\ntwo\n```")
                .code_block_actions(vec![nsh_base::TextViewCodeAction::new("run").with_label("Run")]),
        )
        .child(view().child(text("Theme")).on_press(|| {
            let json = r##"{ "cssVars": { "light": { "ring": "#ff0000" }, "dark": { "ring": "#ff0000" } } }"##;
            nsh_core::element::set_tokens(nsh_base::tokens_of(Some(json)).unwrap());
        }))
}

#[test]
fn code_block_actions_take_a_new_theme() {
    let rings: Arc<Mutex<Vec<Color>>> = Arc::default();
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<ThemedActions>());
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    let log = rings.clone();
    app.observe(move |_: &str, batch: &nsh_core::MountBatch| {
        for item in &batch.items {
            if let MountItem::ViewStyle { style, .. } = item
                && style.outline.width > px(0.0)
            {
                log.lock().unwrap().push(style.outline.color);
            }
        }
    });
    app.wait_for("two").unwrap();
    let red = Color(0xff00_00ff);
    app.press_key("tab").unwrap();
    assert!(!rings.lock().unwrap().is_empty());
    assert!(!rings.lock().unwrap().contains(&red));
    app.press("Theme").unwrap();
    rings.lock().unwrap().clear();
    app.press_key("tab").unwrap();
    app.press_key("tab").unwrap();
    assert!(!rings.lock().unwrap().is_empty());
    assert!(rings.lock().unwrap().iter().all(|&c| c == red));
}

#[test]
fn code_content_that_does_not_spell_the_code_is_ignored() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<AnnotatedCode>(),
    ))
    .unwrap();
    app.wait_for("literal <tag>").unwrap();
    assert!(!app.shows("replacement"));
}

#[component]
fn TypedRoot() -> impl IntoElement {
    provide_context(TextViewParts::new().part(TextViewPart::Root, |s| s.text_size(px(11.0))));
    text_view().markdown("Hello\n\nAnother paragraph")
}

#[component]
fn RootOverrides() -> impl IntoElement {
    provide_context(TextViewParts::new().part(TextViewPart::Root, |s| s.text_size(px(11.0))));
    let classes = TextViewClasses {
        root: Some("text-[18px]".into()),
        ..Default::default()
    };
    let styles = TextViewStyles {
        root: Some(
            Style::default()
                .with(
                    StyleKey::FontSize,
                    StyleKey::FontSize.number_value(23.0).unwrap(),
                )
                .into(),
        ),
        ..Default::default()
    };
    view()
        .child(text_view().markdown("Class wins").classes(classes.clone()))
        .child(
            text_view()
                .markdown("Style wins")
                .classes(classes)
                .styles(styles),
        )
}

#[component]
fn DefaultRoot() -> impl IntoElement {
    text_view().markdown("Default text")
}

#[test]
fn typed_root_styles_are_inherited_by_paragraphs() {
    let mut app =
        Headless::start(EngineConfig::new(nsh_testing::windowed_root::<TypedRoot>())).unwrap();
    app.wait_for("Another paragraph").unwrap();
    for text in ["Hello", "Another paragraph"] {
        assert_eq!(app.screen().span_style(text).unwrap().font_size, px(11.0));
    }
}

#[test]
fn root_classes_override_typed_parts_and_inline_styles_override_classes() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<RootOverrides>(),
    ))
    .unwrap();
    app.wait_for("Style wins").unwrap();
    assert_eq!(
        app.screen().span_style("Class wins").unwrap().font_size,
        px(18.0)
    );
    assert_eq!(
        app.screen().span_style("Style wins").unwrap().font_size,
        px(23.0)
    );
}

#[test]
fn root_without_typed_parts_keeps_the_default_typography() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<DefaultRoot>(),
    ))
    .unwrap();
    app.wait_for("Default text").unwrap();
    assert_eq!(
        app.screen().span_style("Default text").unwrap().font_size,
        px(15.0)
    );
}

/// Text in colors the HTML gives it, and the same over the app's
/// `textStyle` part.
#[component]
fn ColoredText() -> impl IntoElement {
    let classes = TextViewClasses {
        text_style: Some("text-[#0000ff]".into()),
        ..Default::default()
    };
    view()
        .child(text_view().html(
            r##"<p>Plain <span style="color: #e54545">red words</span> and <font color="#00aa00">green words</font></p>"##,
        ))
        .child(
            text_view()
                .html(r##"<p>Then <span style="color: #e54545">the app's color</span></p>"##)
                .classes(classes),
        )
}

#[test]
fn text_takes_the_documents_colors_under_the_apps_text_style_part() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<ColoredText>(),
    ))
    .unwrap();
    app.wait_for("Then the app's color").unwrap();
    let color = |selector: &str| app.screen().span_style(selector).unwrap().color;
    assert_eq!(color("text:red words"), Color(0xe545_45ff));
    assert_eq!(color("text:green words"), Color(0x00aa_00ff));
    // The text around keeps the view's color; the part's classes win.
    assert_ne!(color("text:Plain"), Color(0xe545_45ff));
    assert_eq!(color("text:the app's color"), Color(0x0000_ffff));
}

/// Paragraphs whose `classes` read their place among the blocks:
/// `first:` and `last:` match the first and last block, as each block
/// is the one its row shows.
#[component]
fn PlacedParagraphs() -> impl IntoElement {
    text_view()
        .markdown("Alpha\n\nBravo\n\nCharlie")
        .classes(TextViewClasses {
            paragraph: Some("text-[#ff0000] first:text-[#00ff00] last:text-[#0000ff]".into()),
            ..Default::default()
        })
}

#[test]
fn blocks_take_their_place_among_the_blocks() {
    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        PlacedParagraphs,
    >()))
    .unwrap();
    app.wait_for("Charlie").unwrap();
    let color = |selector: &str| app.screen().span_style(selector).unwrap().color;
    assert_eq!(color("text:Alpha"), Color(0x00ff_00ff));
    assert_eq!(color("text:Bravo"), Color(0xff00_00ff));
    assert_eq!(color("text:Charlie"), Color(0x0000_ffff));
}

/// A table whose grid the app frames by `classes`: a border on every
/// side and a background.
#[component]
fn FramedTable() -> impl IntoElement {
    text_view()
        .markdown("| Name | Size |\n|------|-----:|\n| Alpha | 12 |")
        .classes(TextViewClasses {
            table_grid: Some("border-2 border-[#ff0000] bg-[#00ff00]".into()),
            ..Default::default()
        })
}

#[test]
fn a_tables_grid_takes_the_apps_frame() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<FramedTable>(),
    ))
    .unwrap();
    let styles = Arc::new(Mutex::new(Vec::new()));
    let into = styles.clone();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::ViewStyle { id, style } = item {
                into.lock().unwrap().push((*id, style.clone()));
            }
        }
    });
    app.first_render().unwrap();
    app.wait_for("Alpha").unwrap();
    let styles = styles.lock().unwrap();
    let grid: Vec<_> = styles
        .iter()
        .filter(|(_, style)| style.background_color == Color(0x00ff_00ff))
        .collect();
    // One view, the grid: not its cells or rows.
    assert!(!grid.is_empty(), "no view has the grid's background");
    assert!(grid.iter().all(|(id, _)| *id == grid[0].0), "{grid:?}");
    // The app's border on every side: over the top and left lines the
    // grid draws itself, and on the right and bottom, which it leaves to
    // the cells.
    let borders = &grid.last().unwrap().1.borders;
    assert_eq!(borders.colors, [Color(0xff00_00ff); 4]);
    let widths = borders.widths;
    assert_eq!(
        [widths.top, widths.right, widths.bottom, widths.left],
        [px(2.0); 4]
    );
}

#[component]
fn GrowingTable() -> impl IntoElement {
    use nsh_base::text_view::MarkdownOptions;
    let phase = signal(0);
    view().flex_col()
        .child(text("Update").on_press(move || phase.update(|p| *p += 1)))
        .child(text_view().options(MarkdownOptions { streaming: true, ..Default::default() })
            .markdown(move || {
                let markdown = match phase.get() {
                    0 => "| Key | Value |\n| --- | ---: |\n| Retained | First |\n",
                    1 => "| Key | Value |\n| --- | ---: |\n| Retained | First |\n| Extra | Second |",
                    2 => "| Key | Value |\n| --- | ---: |\n| Retained | First |\n| Extra | Changed |",
                    3 => "| Key |\n| --- |\n| Narrow |",
                    _ => "Following paragraph",
                };
                Some(SharedString::from(markdown))
            }))
}

#[test]
fn streaming_table_keeps_completed_cells_through_appends_and_last_row_edits() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<GrowingTable>(),
    ))
    .unwrap();
    app.wait_for("Retained").unwrap();
    let id = app.screen().id("Retained").unwrap();
    for text in ["Second", "Changed"] {
        app.press("Update").unwrap();
        app.wait_for(text).unwrap();
        assert_eq!(app.screen().id("Retained").unwrap(), id);
    }
    app.press("Update").unwrap();
    app.wait_for("Narrow").unwrap();
    assert!(!app.shows("Retained"));
    assert!(!app.shows("Changed"));
    app.press("Update").unwrap();
    app.wait_for("Following paragraph").unwrap();
    assert!(!app.shows("Narrow"));
}

#[component]
fn LongStreamingTable() -> impl IntoElement {
    use nsh_base::text_view::MarkdownOptions;
    let mut markdown = String::from("| Name | Type | Notes |\n|---|---|---|\n");
    for n in 0..40 {
        let notes = if n == 5 {
            "a much longer note than the rest"
        } else {
            "short"
        };
        markdown.push_str(&format!("| n{n} | t{n} | {notes} {n} |\n"));
    }
    markdown.push_str("| tail | tt | being writ");
    text_view()
        .options(MarkdownOptions {
            streaming: true,
            ..Default::default()
        })
        .markdown(SharedString::from(markdown))
}

/// A streaming table lays its rows out in blocks of grids: rows of
/// different blocks keep the same columns and stack without gaps.
#[test]
fn streaming_table_blocks_share_columns() {
    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        LongStreamingTable,
    >()))
    .unwrap();
    app.wait_for("t39").unwrap();
    let screen = app.screen();
    let at = |s: &str| screen.layout(s).unwrap().unwrap().bounds;
    for (a, b) in [
        ("n1", "n38"),
        ("t1", "t38"),
        ("short 1", "short 38"),
        ("t30", "t31"),
    ] {
        assert_eq!(at(a).origin.x, at(b).origin.x, "{a} / {b}");
    }
    // Row n31 starts the second block (the head is row 0). Rows round
    // to whole points, so steps differ by at most one, block edge or not.
    // (Rows the view culls are not on screen: steps between shown ones.)
    let y = |n: usize| {
        screen
            .layout(&format!("n{n}"))
            .unwrap()
            .map(|l| l.bounds.origin.y.0)
    };
    let steps: Vec<f32> = (1..40)
        // n5 wraps its long note onto a second line.
        .filter(|n| *n != 5)
        .filter_map(|n| Some(y(n + 1)? - y(n)?))
        .collect();
    assert!(steps.len() >= 30, "{steps:?}");
    let (lo, hi) = steps
        .iter()
        .fold((f32::MAX, 0.0f32), |(l, h), s| (l.min(*s), h.max(*s)));
    assert!(hi - lo <= 1.0, "{steps:?}");
}

/// A Rust block streaming in, 20 lines a press, with an action.
#[component]
fn GrowingCode() -> impl IntoElement {
    use nsh_base::text_view::{MarkdownOptions, TextViewCodeAction, TextViewCodeActionEvent};
    let lines = signal(300usize);
    let exported = signal(String::new());
    view()
        .flex_col()
        .child(text("More").on_press(move || lines.update(|n| *n += 20)))
        .child(text(move || format!("Exported {}", exported.get())))
        .child(
            text_view()
                .options(MarkdownOptions {
                    streaming: true,
                    ..Default::default()
                })
                .code_block_actions(vec![TextViewCodeAction::new("export").with_label("Export")])
                .on_code_block_action(move |e: &TextViewCodeActionEvent| {
                    let last = e
                        .code
                        .code
                        .lines()
                        .next_back()
                        .unwrap_or_default()
                        .to_owned();
                    exported.set(format!("{} lines, {last}", e.code.code.lines().count()));
                })
                .markdown(move || {
                    let mut markdown = String::from("```rust\n");
                    for n in 0..lines.get() {
                        markdown.push_str(&format!("let value_{n} = {n};\n"));
                    }
                    Some(SharedString::from(markdown))
                }),
        )
}

/// A streamed code block shows every line as it grows (its settled lines'
/// spans kept, the last ones made again), and its actions get the block as
/// it is when pressed, not as it was when they were made.
#[test]
fn a_streamed_code_block_hands_its_actions_its_latest_code() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<GrowingCode>(),
    ))
    .unwrap();
    app.wait_for("text:/value_299 = 299;/").unwrap();
    for lines in [320, 340] {
        app.press("More").unwrap();
        let last = lines - 1;
        app.wait_for(&format!("text:/value_{last} = {last};/"))
            .unwrap();
        app.press("label:Export >> nth=0").unwrap();
        app.wait_for(&format!(
            "Exported {lines} lines, let value_{last} = {last};"
        ))
        .unwrap();
    }
}

/// A paragraph with two links, and a stop after it; what the links
/// reported and where the focus came, on screen.
#[component]
fn Links() -> impl IntoElement {
    let pressed = signal(Vec::<String>::new());
    let after = signal(false);
    view()
        .child(
            text_view()
                .markdown("Read [the guide](https://example.com/guide) or [the notes](#notes).")
                .on_link_press(move |e: &TextViewLinkPressEvent| {
                    let url = e.url.to_string();
                    pressed.update(|p| p.push(url));
                }),
        )
        .child(
            view()
                .focusable(true)
                .on_focus(move || after.set(true))
                .child(text("After")),
        )
        .child(text(move || {
            format!("Pressed: {}", pressed.get().join(" "))
        }))
        .child(text(move || format!("After focused: {}", after.get())))
}

#[test]
fn tab_reaches_a_documents_links_in_order_and_return_presses_them() {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<Links>());
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("the guide").unwrap();
    app.press_key("tab").unwrap();
    app.press_key("enter").unwrap();
    app.wait_for("Pressed: https://example.com/guide").unwrap();
    app.press_key("tab").unwrap();
    app.press_key("enter").unwrap();
    app.wait_for("Pressed: https://example.com/guide #notes")
        .unwrap();
    assert!(app.shows("After focused: false"), "the links came first");
    app.press_key("tab").unwrap();
    app.wait_for("After focused: true").unwrap();
    // Back from the stop after it: the last link.
    app.press_key("shift+tab").unwrap();
    app.press_key("enter").unwrap();
    app.wait_for("Pressed: https://example.com/guide #notes #notes")
        .unwrap();
}

/// A link with a title, a long link and a link to a heading of the
/// document, in one paragraph.
#[component]
fn HoveredLinks() -> impl IntoElement {
    text_view().markdown(
        "See [the guide](https://docs.example.com/guide \"Read the guide\"), [the archive](https://example.com/archive/2026/11/09/a-very-long-article-name-that-goes-on-and-on?utm_source=newsletter&page=2) or [the notes](#notes).",
    )
}

/// The archive's link: a path longer than a hint's line.
const LONG: &str = "https://example.com/archive/2026/11/09/a-very-long-article-name-that-goes-on-and-on?utm_source=newsletter&page=2";

fn desktop<C: Component<Props = ()>>() -> Headless {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<C>());
    config.clock = nsh_engine::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    config.environment.os = Os::Linux;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.wait(std::time::Duration::from_millis(32)).unwrap();
    app
}

#[test]
fn resting_on_a_link_shows_its_title_over_its_url() {
    let mut app = desktop::<HoveredLinks>();
    app.wait_for("the guide").unwrap();
    app.hover("the guide").unwrap();
    app.wait(std::time::Duration::from_millis(600)).unwrap();
    // One line of two parts: the scheme and host, then the rest (a URL
    // needs `text:`: its `https:` would be read as a selector's prefix).
    app.wait_for("text:https://docs.example.com").unwrap();
    assert!(app.shows("/guide"), "the path, after the host");
    assert!(app.shows("Read the guide"), "the title, above the URL");
    // Over a link to the document's own heading: the anchor shows too,
    // and the guide's hint is gone.
    app.hover("the notes").unwrap();
    app.wait(std::time::Duration::from_millis(1000)).unwrap();
    app.wait_for("text:#notes").unwrap();
    assert!(!app.shows("https://docs.example.com"));
    assert!(!app.shows("Read the guide"), "no stale title");
}

#[test]
fn a_long_links_hint_keeps_its_host_and_the_end_of_its_url() {
    let mut app = desktop::<HoveredLinks>();
    app.wait_for("the archive").unwrap();
    app.hover("the archive").unwrap();
    // 64 characters: the hint's budget.
    let (head, rest) = nsh_core::open_url::hint_url(LONG, 64).unwrap();
    assert_eq!(head, "https://example.com");
    assert!(rest.starts_with("/archive/"), "{rest}");
    assert!(rest.ends_with("page=2") && rest.contains('…'), "{rest}");
    app.wait(std::time::Duration::from_millis(600)).unwrap();
    app.wait_for(&format!("text:{head}")).unwrap();
    // `shows` compares texts as written (no selector): the rest's slashes
    // are not read as a regex.
    assert!(app.shows(&rest), "{rest}");
}

#[test]
fn a_phone_shows_no_hint_for_a_link() {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<HoveredLinks>());
    config.environment.os = Os::Web;
    config.environment.idiom = Idiom::Phone;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("the guide").unwrap();
    app.hover("the guide").unwrap();
    app.wait(std::time::Duration::from_millis(1000)).unwrap();
    assert!(!app.shows("https://docs.example.com"));
}

/// An image in a link that has a title, on its own and in a line of text.
#[component]
fn LinkedImages() -> impl IntoElement {
    text_view().html(
        "<p><a href=\"https://example.com/home\" title=\"Home page\"><img src=\"https://example.com/logo.png\" alt=\"Logo\" width=\"40\" height=\"40\"></a></p>\
         <p>Go <a href=\"https://example.com/shop\"><img src=\"https://example.com/cart.png\" alt=\"Cart\" width=\"16\" height=\"16\"></a> now</p>",
    )
}

#[test]
fn resting_on_a_linked_image_shows_the_links_destination() {
    let mut app = desktop::<LinkedImages>();
    // A block image: the image taking the link's press is the anchor.
    app.wait_for("label:Logo").unwrap();
    app.hover("label:Logo").unwrap();
    app.wait(std::time::Duration::from_millis(600)).unwrap();
    app.wait_for("text:https://example.com").unwrap();
    assert!(app.shows("/home"), "the path, after the host");
    assert!(app.shows("Home page"), "the outer link's title");
    // An image in a line of text: the same, with its own link's URL.
    app.hover("label:Cart").unwrap();
    app.wait(std::time::Duration::from_millis(1000)).unwrap();
    assert!(app.shows("/shop"), "the inline image's link");
    assert!(!app.shows("/home"), "no stale destination");
    assert!(!app.shows("Home page"), "no stale title");
}

/// A link and a footnote reference; each press, with whether Command was
/// held, on screen.
#[component]
fn LinkModifiers() -> impl IntoElement {
    let pressed = signal(Vec::<String>::new());
    view()
        .child(
            text_view()
                .markdown("Read [the guide](https://example.com/guide)[^n].\n\n[^n]: A note.")
                .on_link_press(move |e: &TextViewLinkPressEvent| {
                    let held = if e.modifiers.cmd { "cmd" } else { "plain" };
                    let press = format!("{}:{held}", e.url);
                    pressed.update(|p| p.push(press));
                }),
        )
        .child(text(move || {
            format!("Pressed: {}", pressed.get().join(" "))
        }))
}

#[test]
fn a_link_press_reports_the_modifier_keys_held() {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<LinkModifiers>());
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("the guide").unwrap();
    app.press("the guide").unwrap();
    app.wait_for("Pressed: https://example.com/guide:plain")
        .unwrap();
    app.hold_keys("mod", true).unwrap();
    app.press("the guide").unwrap();
    app.wait_for("Pressed: https://example.com/guide:plain https://example.com/guide:cmd")
        .unwrap();
    app.press("1").unwrap();
    app.wait_for(
        "Pressed: https://example.com/guide:plain https://example.com/guide:cmd #footnote-n:cmd",
    )
    .unwrap();
    // The keyboard holds no pointer's modifiers: Return presses with none.
    app.hold_keys("mod", false).unwrap();
    app.press_key("tab").unwrap();
    app.press_key("enter").unwrap();
    app.wait_for(
        "Pressed: https://example.com/guide:plain https://example.com/guide:cmd \
         #footnote-n:cmd https://example.com/guide:plain",
    )
    .unwrap();
}

/// A paragraph with a link to a page, one to a heading of the document and
/// one around emphasis, to a path of the app's.
#[component]
fn LinkDestinations() -> impl IntoElement {
    text_view().markdown(
        "See [the guide](https://example.com/guide), [the notes](#notes) or [*this*](/this).",
    )
}

#[test]
fn each_link_of_a_paragraph_carries_its_url_to_the_platform() {
    let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, Size::new(px(400.0), px(200.0)));
    core.mount_root(&nsh_core::element::Root::of::<LinkDestinations>());
    let batch = core.commit().expect("initial batch");
    let text = batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { text, .. } if text.text.starts_with("See") => Some(text.clone()),
            _ => None,
        })
        .expect("the paragraph");
    // Each link's characters and where they go (the web draws them as an
    // `<a href>`): the URL as written, whatever it is.
    let links: Vec<_> = text
        .links
        .iter()
        .enumerate()
        .map(|(i, l)| {
            (
                &text.text[l.start as usize..l.end as usize],
                text.link_href(i),
            )
        })
        .collect();
    assert_eq!(
        links,
        [
            ("the guide", Some("https://example.com/guide")),
            ("the notes", Some("#notes")),
            ("this", Some("/this")),
        ]
    );
}

/// An image at the end of a paragraph that wraps in a narrow column.
#[component]
fn WrappedInlineImage() -> impl IntoElement {
    view().w(px(120.0)).child(text_view().html(
        "<p>A paragraph long enough to wrap onto several lines <img src=\"https://example.com/dot.png\" alt=\"Dot\" width=\"10\" height=\"10\"></p>",
    ))
}

#[test]
fn an_image_in_a_wrapped_line_is_inside_the_column() {
    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        WrappedInlineImage,
    >()))
    .unwrap();
    app.wait_for("label:Dot").unwrap();
    let id = app.screen().id("label:Dot").unwrap();
    let nodes = app.screen().layout_nodes();
    let dot = nodes.iter().find(|n| n.id == id).unwrap().bounds;
    let text = nodes
        .iter()
        .find(|n| n.text.is_some())
        .expect("the paragraph")
        .bounds;
    assert!(dot.origin.x < px(120.0), "{dot:?}");
    // On the last line, not the first.
    assert!(
        dot.origin.y > text.origin.y + px(25.0),
        "{dot:?} in {text:?}"
    );
}

/// An app's own image as wide as it asks, at most its box: 400 points
/// wide in a column of 300, on its own and in a link.
fn wide_card(image: &nsh_base::text_view::Image) -> View {
    view()
        .test_id(&format!("card:{}", image.alt))
        .w(px(400.0))
        .max_w(relative(1.0))
        .h(px(40.0))
}

#[component]
fn WideCustomImages() -> impl IntoElement {
    view().w(px(300.0)).child(
        text_view()
            .markdown(
                "![Alone](https://example.com/a.png)\n\n\
                 [![Linked](https://example.com/b.png)](https://example.com)\n\n\
                 ![Full](https://example.com/d.png)\n\n\
                 ![Small](https://example.com/e.png)\n\n\
                 Text ![Inline](https://example.com/c.png) after\n\n\
                 | A | B |\n|---|---|\n| ![Cell](https://example.com/f.png) | x |",
            )
            .render_image(
                |InContext(image, _): &InContext<
                    nsh_base::text_view::Image,
                    nsh_base::TextViewImageContext,
                >| {
                    if image.alt == "Inline" {
                        view().test_id("card:Inline").w(px(20.0)).h(px(10.0))
                    } else if image.alt == "Full" {
                        view().test_id("card:Full").w_full().h(px(40.0))
                    } else if image.alt == "Cell" {
                        view().test_id("card:Cell").w(px(60.0)).h(px(20.0))
                    } else if image.alt == "Small" {
                        view().test_id("card:Small").w(px(100.0)).h(px(40.0))
                    } else {
                        wide_card(image)
                    }
                },
            ),
    )
}

/// The same image alone and in a link: the app's `renderImage` tells
/// them apart by the link beside the image.
#[component]
fn LinkedCustomImages() -> impl IntoElement {
    text_view()
        .markdown(
            "Alone: ![badge](https://example.com/badge.svg)\n\n\
             In a link: [![badge](https://example.com/badge.svg)](https://example.com/run \"Run\")",
        )
        .render_image(
            |InContext(image, context): &InContext<
                nsh_base::text_view::Image,
                nsh_base::TextViewImageContext,
            >| {
                let id = match &context.link {
                    Some(link) => format!(
                        "image:{} in {} ({})",
                        image.alt,
                        link.url,
                        link.title.as_deref().unwrap_or("")
                    ),
                    None => format!("image:{}", image.alt),
                };
                view().test_id(&id).w(px(20.0)).h(px(20.0))
            },
        )
}

#[test]
fn an_apps_image_in_a_link_gets_the_link() {
    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        LinkedCustomImages,
    >()))
    .unwrap();
    app.wait_for("id:image:badge").unwrap();
    app.wait_for("id:image:badge in https://example.com/run (Run)")
        .unwrap();
}

/// A wide image of the document's own, on its own.
#[component]
fn WideImage() -> impl IntoElement {
    view().w(px(300.0)).child(text_view().html(
        "<p><img src=\"https://example.com/wide.png\" alt=\"Wide\" width=\"1200\" height=\"300\"></p>",
    ))
}

/// The bounds of the view with `test_id`.
fn bounds_of(app: &Headless, test_id: &str) -> Bounds<Points> {
    app.screen()
        .layout_nodes()
        .into_iter()
        .find(|n| n.test_id.as_deref() == Some(test_id))
        .unwrap_or_else(|| panic!("a view {test_id}"))
        .bounds
}

#[test]
fn an_apps_image_on_its_own_is_at_most_as_wide_as_the_text() {
    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        WideCustomImages,
    >()))
    .unwrap();
    app.wait_for("label:Inline").unwrap();
    for card in ["card:Alone", "card:Linked"] {
        let bounds = bounds_of(&app, card);
        assert_eq!(bounds.size.width, px(300.0), "{card}: {bounds:?}");
        assert!(
            bounds.origin.x + bounds.size.width <= px(300.0),
            "{card}: {bounds:?}"
        );
    }
    // One as wide as its box is as wide as the text, a narrow one keeps
    // its width.
    assert_eq!(bounds_of(&app, "card:Full").size.width, px(300.0));
    assert_eq!(bounds_of(&app, "card:Small").size.width, px(100.0));
    // In a table's cell, as wide as it asks.
    assert_eq!(bounds_of(&app, "card:Cell").size.width, px(60.0));
    // An image in a line of text keeps the size it asks for.
    let inline = bounds_of(&app, "card:Inline");
    assert_eq!(inline.size.width, px(20.0), "{inline:?}");
    assert_eq!(inline.size.height, px(10.0), "{inline:?}");
}

#[component]
fn WideInlineCustomImages() -> impl IntoElement {
    view().w(px(300.0)).child(
        text_view()
            .markdown(concat!(
                "Text ![WideInline](https://example.com/a.png)\n\n",
                "Text [![WideLinked](https://example.com/b.png)](https://example.com)\n\n",
                "Text ![SmallInline](https://example.com/c.png) ok",
            ))
            .render_image(
                |InContext(image, _): &InContext<
                    nsh_base::text_view::Image,
                    nsh_base::TextViewImageContext,
                >| {
                    let width = if image.alt == "SmallInline" {
                        80.0
                    } else {
                        1200.0
                    };
                    view()
                        .test_id(&format!("card:{}", image.alt))
                        .w(px(width))
                        .max_w(relative(1.0))
                        .child(view().w_full().aspect_ratio(2.0))
                },
            ),
    )
}

#[test]
fn an_apps_inline_image_is_at_most_as_wide_as_the_text() {
    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        WideInlineCustomImages,
    >()))
    .unwrap();
    app.wait_for("label:SmallInline").unwrap();
    for card in ["card:WideInline", "card:WideLinked"] {
        let bounds = bounds_of(&app, card);
        assert_eq!(bounds.size.width, px(300.0), "{card}: {bounds:?}");
        assert_eq!(bounds.size.height, px(150.0), "{card}: {bounds:?}");
    }
    let small = bounds_of(&app, "card:SmallInline");
    assert_eq!(small.size.width, px(80.0), "{small:?}");
    assert_eq!(small.size.height, px(40.0), "{small:?}");
}

/// An app's own images in lines of text: half as wide as it, also in a link,
/// as wide as it in a shape of their own, and two icons.
#[component]
fn SharedInlineCustomImages() -> impl IntoElement {
    view().w(px(300.0)).child(
        text_view()
            .markdown(concat!(
                "Text ![Half](https://example.com/a.png)\n\n",
                "Text [![Linked](https://example.com/b.png)](https://example.com)\n\n",
                "Text ![Full](https://example.com/c.png)\n\n",
                "Text ![Low](https://example.com/d.png) ![Middle](https://example.com/e.png)",
            ))
            .render_image(
                |InContext(image, _): &InContext<
                    nsh_base::text_view::Image,
                    nsh_base::TextViewImageContext,
                >| {
                    let card = view().test_id(&format!("card:{}", image.alt));
                    match image.alt.as_str() {
                        "Full" => card.w_full().aspect_ratio(2.0),
                        "Low" => card.size(px(10.0)),
                        "Middle" => card.size(px(10.0)).align_middle(),
                        _ => card.w(relative(0.5)).h(px(20.0)),
                    }
                },
            ),
    )
}

#[test]
fn an_apps_inline_image_takes_its_share_and_its_place_in_the_line() {
    // On a desktop the image in a link has the link's hint beside it.
    let app = desktop::<SharedInlineCustomImages>();
    let bounds = |alt: &str| bounds_of(&app, &format!("card:{alt}"));
    for (alt, width, height) in [
        ("Half", 150.0, 20.0),
        ("Linked", 150.0, 20.0),
        ("Full", 300.0, 150.0),
    ] {
        let size = bounds(alt).size;
        assert_eq!(size, Size::new(px(width), px(height)), "{alt}");
    }
    // One stands on the line, the other on the middle of its letters.
    let (low, middle) = (bounds("Low"), bounds("Middle"));
    assert!(middle.origin.y > low.origin.y, "{middle:?} by {low:?}");
}

/// Several images and nothing else in a paragraph and in a table's cell.
#[component]
fn RowsOfImages() -> impl IntoElement {
    view().w(px(300.0)).child(text_view().html(concat!(
        "<p><img src='https://example.com/a.png' alt='A' width='21' height='21'>",
        "<a href='https://example.com'><img src='https://example.com/b.png' alt='B' width='40' height='10'></a></p>",
        "<p><img src='https://example.com/c.png' alt='C' width='140' height='20'>",
        "<img src='https://example.com/d.png' alt='D' width='140' height='20'>",
        "<img src='https://example.com/e.png' alt='E' width='140' height='20'></p>",
        "<p><img src='https://example.com/f.png' alt='F' width='40%'>",
        "<img src='https://example.com/g.png' alt='G' width='40%' height='30'></p>",
        "<table><tr><td><img src='https://example.com/h.png' alt='H' width='20' height='20'>",
        "<img src='https://example.com/i.png' alt='I' width='20' height='20'></td></tr></table>",
        "<p><img src='https://example.com/j.png' alt='J' width='5%'>",
        "<img src='https://example.com/k.png' alt='K' width='15' height='15'></p>",
    )))
}

#[test]
fn images_of_a_paragraph_stand_side_by_side_and_wrap() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<RowsOfImages>(),
    ))
    .unwrap();
    let transforms = Arc::new(Mutex::new(std::collections::HashMap::new()));
    let into = transforms.clone();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::ViewStyle { id, style } = item {
                into.lock().unwrap().insert(*id, style.transform);
            }
        }
    });
    app.first_render().unwrap();
    app.wait_for("label:K").unwrap();
    let nodes = app.screen().layout_nodes();
    let bounds = |alt: &str| {
        let id = app.screen().id(&format!("label:{alt}")).unwrap();
        nodes.iter().find(|n| n.id == id).unwrap().bounds
    };
    let end = |b: Bounds<Points>| b.origin.x + b.size.width;
    let bottom = |b: Bounds<Points>| b.origin.y + b.size.height;
    // Side by side with their bottoms on the line, one of them in a link.
    let (a, b) = (bounds("A"), bounds("B"));
    assert_eq!((a.origin.x, b.origin.x), (px(0.0), end(a)), "{a:?} {b:?}");
    assert_eq!(bottom(a), bottom(b), "{a:?} {b:?}");
    // What does not fit wraps.
    let (c, d, e) = (bounds("C"), bounds("D"), bounds("E"));
    assert_eq!((d.origin.x, d.origin.y), (end(c), c.origin.y));
    assert_eq!(e.origin.x, px(0.0), "{e:?}");
    assert!(e.origin.y >= bottom(c), "{c:?} {e:?}");
    // A percentage is of the text's width, and a height beside it counts.
    let (f, g) = (bounds("F"), bounds("G"));
    assert_eq!(f.size.width, px(120.0));
    assert_eq!(g.size, Size::new(px(120.0), px(30.0)));
    assert_eq!(g.origin.x, end(f));
    let (h, i) = (bounds("H"), bounds("I"));
    assert_eq!((i.origin.x, i.origin.y), (end(h), h.origin.y));
    // One lower than the line is moved down for its height, however it asks
    // for it.
    let moved = |alt: &str| {
        let id = app.screen().id(&format!("label:{alt}")).unwrap();
        transforms.lock().unwrap()[&id]
    };
    assert_eq!(bounds("J").size, bounds("K").size);
    assert_eq!(moved("J"), moved("K"));
    assert_ne!(moved("J"), moved("F"));
}

/// The app's own images of a paragraph: two icons, and two as wide as the
/// text.
#[component]
fn RowsOfCustomImages() -> impl IntoElement {
    view().w(px(300.0)).child(
        text_view()
            .markdown(concat!(
                "![A](https://example.com/a.png)![B](https://example.com/b.png)\n\n",
                "![Wide](https://example.com/c.png)![Wider](https://example.com/d.png)",
            ))
            .render_image(
                |InContext(image, _): &InContext<
                    nsh_base::text_view::Image,
                    nsh_base::TextViewImageContext,
                >| {
                    let card = view().test_id(&format!("card:{}", image.alt));
                    match image.alt.starts_with("Wide") {
                        true => card.w_full().h(px(40.0)),
                        false => card.size(px(21.0)),
                    }
                },
            ),
    )
}

#[test]
fn an_apps_images_of_a_paragraph_stand_side_by_side_where_they_fit() {
    let app = desktop::<RowsOfCustomImages>();
    let bounds = |alt: &str| bounds_of(&app, &format!("card:{alt}"));
    let (a, b) = (bounds("A"), bounds("B"));
    assert_eq!((b.origin.x, b.origin.y), (px(21.0), a.origin.y), "{a:?}");
    let (wide, wider) = (bounds("Wide"), bounds("Wider"));
    assert_eq!((wide.size.width, wider.size.width), (px(300.0), px(300.0)));
    assert!(wider.origin.y > wide.origin.y, "{wide:?} {wider:?}");
}

/// Images that say no size, or only one side of it: in a line, and several
/// in a paragraph. One that is a share of the text wide and says its height.
/// And some with a side of zero, as emails have them for space and to count
/// who reads them.
#[component]
fn UnsizedImages() -> impl IntoElement {
    text_view().html(concat!(
        "<p>Text <img src='https://example.com/a.png' alt='Line'></p>",
        "<p>Text <img src='https://example.com/b.png' alt='Tall' height='30'></p>",
        "<p><img src='https://example.com/c.png' alt='One'><img src='https://example.com/d.png' alt='Two'></p>",
        "<p>Text <img src='https://example.com/wide.png' alt='Wide'></p>",
        "<p>Text <img src='https://example.com/i.png' alt='Share' width='40%' height='200'></p>",
        "<p>Text <img src='https://example.com/e.png' alt='Thin' width='0' height='10'>",
        "<img src='https://example.com/f.png' alt='Flat' width='10' height='0'>",
        "<img src='https://example.com/g.png' alt='None' width='0'></p>",
        "<p><img src='https://example.com/h.png' alt='Alone' width='0' height='10'></p>",
    ))
}

#[test]
fn an_image_in_a_line_has_its_natural_size_at_most_the_texts_width() {
    let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, Size::new(px(300.0), px(800.0)));
    core.mount_root(&nsh_core::element::Root::of::<UnsizedImages>());
    let mut sizes = std::collections::HashMap::new();
    let mut labels = std::collections::HashMap::new();
    // Each image asks for its natural size once it is there.
    while let Some(batch) = core.commit() {
        for item in batch.items {
            match item {
                MountItem::ViewProps { id, props } => {
                    if let Some(label) = props.accessibility.label.as_deref() {
                        labels.insert(label.to_owned(), id);
                    }
                }
                MountItem::Frame { id, frame } => {
                    sizes.insert(id, frame.size);
                }
                MountItem::Command {
                    command: Command::ImageInfo { id, uri },
                    ..
                } => {
                    let (width, height) = match uri.contains("wide") {
                        true => (600.0, 200.0),
                        false => (120.0, 60.0),
                    };
                    let size = EventPayload::Map(vec![
                        ("id", PayloadValue::Number(f64::from(id))),
                        ("width", PayloadValue::Number(width)),
                        ("height", PayloadValue::Number(height)),
                    ]);
                    core.component_event(nsh_core::ROOT_ID, EventKind::ImageInfo, &size);
                }
                _ => {}
            }
        }
        core.run_component_tasks();
    }
    for (alt, width, height) in [
        ("Line", 120.0, 60.0),
        ("Tall", 60.0, 30.0),
        ("One", 120.0, 60.0),
        ("Two", 120.0, 60.0),
        ("Wide", 300.0, 100.0),
        ("Share", 120.0, 200.0),
        ("Thin", 0.0, 10.0),
        ("Flat", 10.0, 0.0),
        ("None", 0.0, 0.0),
        ("Alone", 0.0, 0.0),
    ] {
        let size = sizes.get(&labels[alt]).copied().unwrap_or_default();
        assert_eq!(size, Size::new(px(width), px(height)), "{alt}");
    }
}

/// The sizes an image says place it in its line: a document full of icons
/// does not wait for their layout to be laid out again.
#[test]
fn an_image_that_says_its_size_is_in_place_after_one_commit() {
    #[component]
    fn Icon() -> impl IntoElement {
        text_view().html("<p>Text <img src='https://example.com/a.png' width='16' height='16'></p>")
    }
    let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, Size::new(px(300.0), px(800.0)));
    core.mount_root(&nsh_core::element::Root::of::<Icon>());
    assert!(core.commit().is_some());
    let mut events = Vec::new();
    core.take_events(&mut events);
    for event in events {
        if let nsh_core::element::JsEvent::Event(id, kind, payload) = event {
            core.component_event(id, kind, &payload);
        }
    }
    core.run_component_tasks();
    assert!(core.commit().is_none());
}

/// A named control as mounted for the platform, including its press handler.
fn image_control(
    batch: &nsh_core::MountBatch,
    label: &str,
    role: AccessibilityRole,
) -> nsh_core::NodeId {
    let (id, props) = batch
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some(label) =>
            {
                Some((*id, props))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing label: {label}"));
    assert_eq!(props.accessibility.role, role, "{label}");
    assert_ne!(props.accessibility.accessible, Some(false), "{label}");
    assert!(!props.accessibility.hidden);
    assert!(props.focus_stop(true));
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Events { id: target, events } if *target == id && events.contains(EventKind::Press)
    )));
    id
}

#[test]
fn plain_custom_images_keep_their_image_buttons_and_links() {
    let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, Size::new(px(400.0), px(800.0)));
    core.mount_root(&nsh_core::element::Root::of::<WideCustomImages>());
    let batch = core.commit().expect("initial batch");
    image_control(&batch, "Alone", AccessibilityRole::ImageButton);
    image_control(&batch, "Inline", AccessibilityRole::ImageButton);
    image_control(&batch, "Linked", AccessibilityRole::Link);
}

/// A press on a plain picture reveals the renderer's own control.
#[component]
fn ImageWithControls() -> impl IntoElement {
    use nsh_base::{TextViewImageContext, text_view::Image};

    let controls = signal(false);
    text_view()
        .markdown("![Photo](https://example.com/photo.png)")
        .on_image_press(move |image: &Image| {
            assert_eq!(image.alt, "Photo");
            controls.set(true);
        })
        .render_image(
            move |InContext(image, _): &InContext<Image, TextViewImageContext>| {
                view()
                    .child(
                        nsh_core::element::image(image.src.clone())
                            .w(px(80.))
                            .h(px(60.)),
                    )
                    .child(when(controls, move || {
                        view()
                            .role(AccessibilityRole::Button)
                            .label("Close")
                            .on_press(move |_: &PressEvent| controls.set(false))
                            .child(text("Close"))
                    }))
            },
        )
}

#[test]
fn custom_image_labels_do_not_group_the_renderers_controls() {
    let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, Size::new(px(400.0), px(800.0)));
    core.mount_root(&nsh_core::element::Root::of::<ImageWithControls>());
    let batch = core.commit().expect("plain image");
    let wrapper = image_control(&batch, "Photo", AccessibilityRole::ImageButton);
    assert!(core.component_event(wrapper, EventKind::Press, &EventPayload::None));

    let batch = core.commit().expect("ImagePress revealed the control");
    let close = image_control(&batch, "Close", AccessibilityRole::Button);
    assert_ne!(wrapper, close);
    let props = batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == wrapper => Some(props),
            _ => None,
        })
        .expect("the wrapper yielded to its control");
    assert_eq!(props.accessibility.role, AccessibilityRole::None);
    assert_eq!(props.accessibility.label, None);
    assert_eq!(props.accessibility.accessible, Some(false));
    assert!(!props.accessibility.hidden);
    assert!(!props.focus_stop(true));

    assert!(core.component_event(close, EventKind::Press, &EventPayload::None));
    let batch = core.commit().expect("the plain image is a button again");
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::ViewProps { id, props } if *id == wrapper
            && props.accessibility.role == AccessibilityRole::ImageButton
            && props.accessibility.label.as_deref() == Some("Photo")
            && props.accessibility.accessible != Some(false)
            && props.focus_stop(true)
    )));
}

#[test]
fn a_wide_image_on_its_own_is_at_most_as_wide_as_the_text() {
    let mut app =
        Headless::start(EngineConfig::new(nsh_testing::windowed_root::<WideImage>())).unwrap();
    app.wait_for("label:Wide").unwrap();
    let id = app.screen().id("label:Wide").unwrap();
    let bounds = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| n.id == id)
        .unwrap()
        .bounds;
    assert_eq!(bounds.size.width, px(300.0), "{bounds:?}");
    assert_eq!(
        bounds.size.height,
        px(75.0),
        "the aspect ratio kept: {bounds:?}"
    );
}

mod streaming {
    //! A reply arriving in a `TextView`, 24 bytes at a time: what each
    //! update costs from the press that adds the text to the batch of mount
    //! items (reading the Markdown, the rows, layout), and how many items
    //! it sends.

    use std::{
        cell::RefCell,
        sync::Mutex,
        time::{Duration, Instant},
    };

    use nsh_base::{MarkdownOptions, text_view};
    use nsh_core::{
        ApproxTextEngine, Core, EventKind, EventPayload, MountItem, ROOT_ID, Size, prelude::*,
    };
    use nsh_engine::EngineConfig;
    use nsh_testing::Headless;

    thread_local! {
        /// The reply the view streams.
        static REPLY: RefCell<String> = const { RefCell::new(String::new()) };
        /// Whether the streamed view is given a caret.
        static USE_CARET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// Images rendered in the stepped view since asked.
        static IMAGE_RENDERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// The caret the streaming tests follow through the document.
    fn caret() -> impl IntoElement {
        view().test_id("caret-view").child(text("CARET"))
    }

    /// Shows 24 bytes more of [`REPLY`] with each press.
    #[component]
    fn Streamed() -> impl IntoElement {
        let shown = signal(0usize);
        view()
            .flex_1()
            .on_press(move || shown.update(|n| *n += 24))
            .child(
                text_view()
                    .markdown(move || {
                        let shown = shown.get();
                        Some(REPLY.with_borrow(|reply| {
                            SharedString::from(reply[..shown.min(reply.len())].to_owned())
                        }))
                    })
                    .options(MarkdownOptions {
                        streaming: true,
                        ..MarkdownOptions::default()
                    })
                    .streaming_caret(when(USE_CARET.with(|c| c.get()), caret)),
            )
    }

    fn reply(bytes: usize) -> String {
        let section = "## Section\n\nSome **bold** text with `code`, a [link](https://example.com) and $x^2$.\n\n- item one\n- item two with *emphasis*\n\n```rust\nfn main() { println!(\"hi\"); }\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n> [!NOTE]\n> A note.\n\n";
        section.repeat(bytes / section.len() + 1)[..bytes].to_owned()
    }

    fn table(rows: usize) -> String {
        let mut text =
            String::from("Here are the fields:\n\n| Name | Type | Notes |\n|---|---|---|\n");
        for n in 0..rows {
            text.push_str(&format!("| `field_{n}` | `Option<u32>` | see `docs` |\n"));
        }
        text
    }

    /// A table whose first row is wider than anything the tail adds, so
    /// streaming into the tail does not resize every column.
    fn stable_table(rows: usize) -> String {
        let mut text = String::from(
            "| Name | Type | Notes |\n|---|---|---|\n| `a_field_with_a_much_longer_name_than_any_other` | `Option<VeryLongTypeName>` | see the unusually wide documentation notes |\n",
        );
        for n in 1..rows {
            text.push_str(&format!("| `f{n}` | `u32` | docs |\n"));
        }
        text
    }

    fn list(items: usize) -> String {
        let mut text = String::from("Intro.\n\n");
        for n in 0..items {
            text.push_str(&format!("- `item_{n}`: calls `foo()` then `bar()`\n"));
        }
        text
    }

    fn program(lines: usize) -> String {
        let mut text = String::from("Here is the program:\n\n```rust\n");
        for n in 0..lines {
            text.push_str(&format!(
                "    let value_{n} = compute(&items[{n}], Some(\"x\"))?;\n"
            ));
        }
        text.push_str("```\n");
        text
    }

    /// `source` streamed: the time of every update and the mount items it
    /// sent.
    fn stream(source: &str) -> (Vec<Duration>, Vec<usize>) {
        stream_with_caret(source, false)
    }

    fn stream_with_caret(source: &str, caret: bool) -> (Vec<Duration>, Vec<usize>) {
        REPLY.set(source.to_owned());
        USE_CARET.with(|c| c.set(caret));
        let mut core = Core::new(ApproxTextEngine, Size::new(px(390.0), px(844.0)));
        core.mount_root(&nsh_testing::windowed_root_with::<Streamed>(|| ()));
        let batch = core.commit().expect("the first frame");
        USE_CARET.with(|c| c.set(false));
        let host = batch
            .items
            .iter()
            .find_map(|i| match i {
                MountItem::Insert {
                    parent: ROOT_ID,
                    child,
                    ..
                } => Some(*child),
                _ => None,
            })
            .expect("the root's host");
        let (mut times, mut items) = (Vec::new(), Vec::new());
        for _ in 0..source.len().div_ceil(24) {
            let start = Instant::now();
            assert!(core.component_event(host, EventKind::Press, &EventPayload::None));
            let batch = core.commit();
            times.push(start.elapsed());
            items.push(batch.map_or(0, |b| b.items.len()));
        }
        (times, items)
    }

    /// `cargo test --release -p nsh-base --test base bench_text_view_streaming
    /// -- --ignored --nocapture`; the numbers are in `docs/dev/performance.md`.
    /// With `NSH_BENCH_ITEMS=<file>` the mount items of every update are
    /// written there, to compare two builds.
    #[test]
    #[ignore]
    fn bench_text_view_streaming() {
        let mut counts = String::new();
        println!("total ms over the stream / average ms of the last 10 updates / mount items");
        for (name, source) in [
            ("typical, 20 KB", reply(20_000)),
            ("typical, 40 KB", reply(40_000)),
            ("ends in a 400-row table", table(400)),
            ("ends in a 400-item list", list(400)),
            ("ends in 400 lines of code", program(400)),
        ] {
            let (times, items) = stream(&source);
            let ms = |d: &Duration| d.as_secs_f64() * 1000.0;
            let total: f64 = times.iter().map(ms).sum();
            let last = &times[times.len().saturating_sub(10)..];
            let last: f64 = last.iter().map(ms).sum::<f64>() / last.len() as f64;
            println!(
                "{name:<26} {:>5} updates | {total:>9.1} / {last:>7.3} | {:>7} items",
                times.len(),
                items.iter().sum::<usize>()
            );
            counts.push_str(&format!("{name}: {items:?}\n"));
        }
        if let Ok(path) = std::env::var("NSH_BENCH_ITEMS") {
            std::fs::write(path, counts).unwrap();
        }
    }

    #[cfg(feature = "math")]
    fn formula_reply() -> String {
        let mut text = String::new();
        for i in 0..6 {
            text.push_str(&format!(
                "Section {i} derives $E = mc^2$, $x = \\frac{{-b \\pm \\sqrt{{b^2 - 4ac}}}}{{2a}}$, $\\int_0^\\infty e^{{-x^2}}\\,dx = \\frac{{\\sqrt{{\\pi}}}}{{2}}$, $\\lim_{{n \\to \\infty}} \\left(1 + \\frac{{1}}{{n}}\\right)^n = e$, $\\sum_{{n=1}}^{{\\infty}} \\frac{{1}}{{n^2}} = \\frac{{\\pi^2}}{{6}}$, $\\begin{{pmatrix}} 1 & 2 \\\\ 3 & 4 \\end{{pmatrix}}$, $\\mathbb{{R}}^n \\to \\mathcal{{L}}$, and $f(x) = \\begin{{cases}} x^2 & x \\geq 0 \\\\ -x & \\text{{otherwise}} \\end{{cases}}$ in one open paragraph before moving on.\n\n> Quoted check {i}: $E = mc^2$, $\\int_0^\\infty e^{{-x^2}}\\,dx = \\frac{{\\sqrt{{\\pi}}}}{{2}}$, $\\sum_{{n=1}}^{{\\infty}} \\frac{{1}}{{n^2}} = \\frac{{\\pi^2}}{{6}}$, and $x = \\frac{{-b \\pm \\sqrt{{b^2 - 4ac}}}}{{2a}}$ streamed across multiple chunks.\n\n$$\n\\sum_{{n=1}}^{{\\infty}} \\frac{{1}}{{n^2}} = \\frac{{\\pi^2}}{{6}}\n$$\n\n",
            ));
        }
        text
    }

    /// `cargo test --release -p nsh-base --features math --test base
    /// bench_text_view_formula_streaming -- --ignored --nocapture --test-threads=1`.
    #[cfg(feature = "math")]
    #[test]
    #[ignore]
    fn bench_text_view_formula_streaming() {
        let source = formula_reply();
        let (times, items) = stream(&source);
        let ms = |d: &Duration| d.as_secs_f64() * 1000.0;
        let total: f64 = times.iter().map(ms).sum();
        let last = &times[times.len().saturating_sub(10)..];
        let last: f64 = last.iter().map(ms).sum::<f64>() / last.len() as f64;
        println!(
            "formula stream ({} B, {} updates): {total:.1} ms total | {last:.3} ms last-10 avg | {} items",
            source.len(),
            times.len(),
            items.iter().sum::<usize>()
        );
    }

    /// The 400-row table and 400-item list of [`bench_text_view_streaming`]
    /// with each update split: p50/p95, updates over a 120 Hz frame
    /// (8.3 ms), and the commit phases (`Core::take_commit_phases`) summed
    /// and at p95. `cargo test --release -p nsh-base --test base
    /// bench_text_view_streaming_phases -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_text_view_streaming_phases() {
        let pct = |v: &mut Vec<f64>, p: f64| {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v[((v.len() - 1) as f64 * p).round() as usize]
        };
        for (name, source, caret) in [
            ("ends in a 400-row table", table(400), false),
            ("ends in a stable 400-row table", stable_table(400), false),
            (
                "ends in a stable 400-row table, caret",
                stable_table(400),
                true,
            ),
            ("ends in a 400-item list", list(400), false),
            ("ends in a 400-item list, caret", list(400), true),
            ("typical, 20 KB", reply(20_000), false),
        ] {
            REPLY.set(source.clone());
            USE_CARET.with(|c| c.set(caret));
            let mut core = Core::new(ApproxTextEngine, Size::new(px(390.0), px(844.0)));
            core.set_phase_timing(true);
            core.mount_root(&nsh_testing::windowed_root_with::<Streamed>(|| ()));
            let batch = core.commit().expect("the first frame");
            USE_CARET.with(|c| c.set(false));
            let host = batch
                .items
                .iter()
                .find_map(|i| match i {
                    MountItem::Insert {
                        parent: ROOT_ID,
                        child,
                        ..
                    } => Some(*child),
                    _ => None,
                })
                .expect("the root's host");
            let _ = core.take_commit_phases();
            let start_work = core.work_counts();
            let (mut times, mut items) = (Vec::new(), 0usize);
            let mut phases: Vec<Vec<f64>> = vec![Vec::new(); 9];
            let mut names = [""; 9];
            let mut event_ms = Vec::new();
            for _ in 0..source.len().div_ceil(24) {
                let start = Instant::now();
                assert!(core.component_event(host, EventKind::Press, &EventPayload::None));
                event_ms.push(start.elapsed().as_secs_f64() * 1000.0);
                let batch = core.commit();
                times.push(start.elapsed().as_secs_f64() * 1000.0);
                items += batch.map_or(0, |b| b.items.len());
                for (i, (n, d)) in core.take_commit_phases().named().iter().enumerate() {
                    names[i] = n;
                    phases[i].push(d.as_secs_f64() * 1000.0);
                }
            }
            let end_work = core.work_counts();
            let n = times.len();
            let over = times.iter().filter(|t| **t > 8.3).count();
            let total: f64 = times.iter().sum();
            let ev_total: f64 = event_ms.iter().sum();
            let (p50, p95, max) = (pct(&mut times, 0.5), pct(&mut times, 0.95), times[n - 1]);
            println!(
                "{name}: {n} updates, total {total:.1} ms, p50 {p50:.2} / p95 {p95:.2} / max {max:.2} ms, over 8.3 ms: {over}, items {items}"
            );
            // Whether an update's own cost grows with the document: the mean
            // over the first and the last tenth of the stream.
            let tenth = (n / 10).max(1);
            let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
            let (early, late) = (mean(&event_ms[..tenth]), mean(&event_ms[n - tenth..]));
            println!(
                "  event (before commit): total {ev_total:.1} ms, p95 {:.2}, mean first/last tenth {early:.3} / {late:.3}",
                pct(&mut event_ms, 0.95)
            );
            for (i, v) in phases.iter_mut().enumerate() {
                let sum: f64 = v.iter().sum();
                if sum >= 1.0 {
                    println!(
                        "  {:<11} total {sum:>8.1} ms, p95 {:>6.2}",
                        names[i],
                        pct(v, 0.95)
                    );
                }
            }
            println!(
                "  layouts {} (hits {}), text measures {} (hits {}), list binds {}",
                end_work.layouts - start_work.layouts,
                end_work.layout_cache_hits - start_work.layout_cache_hits,
                end_work.text_measures - start_work.text_measures,
                end_work.text_cache_hits - start_work.text_cache_hits,
                end_work.list_binds - start_work.list_binds,
            );
        }
    }

    thread_local! {
        /// Ordered Markdown snapshots stepped through by [`Stepped`].
        static STEPS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    /// Advances to the next Markdown snapshot in [`STEPS`] on each press.
    #[component]
    fn Stepped() -> impl IntoElement {
        let step = signal(0usize);
        view()
            .flex_1()
            .on_press(move || step.update(|n| *n += 1))
            .child(
                text_view()
                    .markdown(move || {
                        let i = step.get();
                        STEPS.with_borrow(|steps| steps.get(i).cloned().map(SharedString::from))
                    })
                    .options(MarkdownOptions {
                        streaming: true,
                        ..MarkdownOptions::default()
                    })
                    .streaming_caret(when(USE_CARET.with(|c| c.get()), caret))
                    .render_image(
                        |InContext(image, _): &InContext<
                            nsh_base::text_view::Image,
                            nsh_base::TextViewImageContext,
                        >| {
                            IMAGE_RENDERS.with(|c| c.set(c.get() + 1));
                            view()
                                .test_id(&format!("image:{}", image.alt))
                                .w(px(1.0))
                                .h(px(1.0))
                        },
                    ),
            )
    }

    fn run_steps(snapshots: Vec<String>) -> Vec<usize> {
        run_steps_with_caret(snapshots, false)
    }

    fn run_steps_with_caret(snapshots: Vec<String>, caret: bool) -> Vec<usize> {
        run_steps_measured_with_caret(snapshots, caret).0
    }

    fn run_steps_measured_with_caret(
        snapshots: Vec<String>,
        caret: bool,
    ) -> (Vec<usize>, nsh_core::WorkCounts, usize) {
        let count = snapshots.len();
        STEPS.set(snapshots);
        USE_CARET.with(|c| c.set(caret));
        // Caret mount-count tests use a viewport that holds the long cases:
        // overflow culling would add a bounded, alignment-dependent row or
        // two and hide the per-token delta they assert.
        let size = if caret {
            Size::new(px(800.0), px(8000.0))
        } else {
            Size::new(px(390.0), px(844.0))
        };
        let mut core = Core::new(ApproxTextEngine, size);
        core.mount_root(&nsh_testing::windowed_root_with::<Stepped>(|| ()));
        let batch = core.commit().expect("the first frame");
        USE_CARET.with(|c| c.set(false));
        let start_work = core.work_counts();
        IMAGE_RENDERS.with(|c| c.set(0));
        let host = batch
            .items
            .iter()
            .find_map(|i| match i {
                MountItem::Insert {
                    parent: ROOT_ID,
                    child,
                    ..
                } => Some(*child),
                _ => None,
            })
            .expect("the root's host");
        let mut items = Vec::with_capacity(count.saturating_sub(1));
        for _ in 1..count {
            assert!(core.component_event(host, EventKind::Press, &EventPayload::None));
            let batch = core.commit();
            items.push(batch.map_or(0, |b| b.items.len()));
        }
        (
            items,
            core.work_counts().since(start_work),
            IMAGE_RENDERS.with(|c| c.get()),
        )
    }

    #[test]
    fn streaming_updates_keep_settled_blocks_mounted() {
        let prefix = |sections: usize| {
            let block = "## Heading\n\nParagraph text.\n\n- item one\n- item two\n\n```rust\nlet x = 1;\n```\n\n> A quote.\n\n---\n\n";
            block.repeat(sections)
        };
        let snapshots = |sections: usize| {
            let base = prefix(sections);
            vec![
                format!("{base}Tail paragraph"),
                format!("{base}Tail paragraph with more words"),
                format!("{base}Tail paragraph with more words\n\n| Col A | Col B |\n"),
                format!(
                    "{base}Tail paragraph with more words\n\n| Col A | Col B |\n|---|---|\n| 1 | 2 |\n"
                ),
            ]
        };

        // Both documents exceed the viewport height so the root emits the same
        // single overflow update alongside the tail's mount items.
        let medium = run_steps(snapshots(3));
        let long = run_steps(snapshots(12));
        // Settled blocks before the tail keep their rows and emit zero mount
        // items regardless of how many blocks precede the update.
        assert_eq!(medium, long);
        assert!(
            medium.iter().all(|&n| n > 0),
            "each step updates the tail: {medium:?}"
        );
    }

    #[test]
    fn streaming_list_keeps_settled_items_mounted() {
        // A list that is the last block: the item being written, and the
        // one that stops being the last, are made again; the items before
        // them keep their views however many there are.
        let snapshots = |items: usize| {
            let base: String = (0..items)
                .map(|n| format!("- item `{n}` with *text*\n"))
                .collect();
            vec![
                format!("Intro.\n\n{base}- tail"),
                format!("Intro.\n\n{base}- tail with more"),
                format!("Intro.\n\n{base}- tail with more\n- next"),
                format!("Intro.\n\n{base}- tail with more\n- next item\n  - nested"),
            ]
        };
        // Both exceed the viewport, as in the test above.
        let short = run_steps(snapshots(60));
        let long = run_steps(snapshots(200));
        assert_eq!(short, long);
        assert!(short.iter().all(|&n| n > 0), "each step updates: {short:?}");
    }

    #[test]
    fn streaming_list_with_caret_keeps_settled_items_mounted() {
        let image = "![i](https://example.com/i.png)";
        let snapshots = |items: usize| {
            let base: String = (0..items)
                .map(|n| format!("- item `{n}` {image}\n"))
                .collect();
            vec![
                format!("Intro.\n\n{base}- tail"),
                format!("Intro.\n\n{base}- tail with more"),
                format!("Intro.\n\n{base}- tail with more and more"),
                format!("Intro.\n\n{base}- tail with more and more and more"),
                format!("Intro.\n\n{base}- tail with more\n- next"),
                format!("Intro.\n\n{base}- tail with more\n- next item\n  - nested"),
            ]
        };
        // Rendering a settled item again is what the mount-item diff alone
        // cannot show (reconciliation keeps its node either way): count the
        // images their rows render. Before the streaming list took the caret,
        // every token rendered every item again.
        let (short, short_work, short_images) = run_steps_measured_with_caret(snapshots(60), true);
        let (long, long_work, long_images) = run_steps_measured_with_caret(snapshots(200), true);
        assert_eq!(short, vec![2, 2, 2, 31, 34]);
        assert_eq!(short, long);
        assert_eq!(short_images, 0);
        assert_eq!(short_images, long_images);
        assert_eq!(short_work.layouts, long_work.layouts);
        assert_eq!(short_work.text_measures, long_work.text_measures);
        assert!(short.iter().all(|&n| n > 0), "each step updates: {short:?}");
    }

    #[test]
    fn streaming_table_with_caret_keeps_settled_rows_mounted() {
        let image = "![i](https://example.com/i.png)";
        let snapshots = |rows: usize| {
            let mut base = String::from(
                "| Name | Value |\n|---|---|\n| wide | a value wider than anything the tail adds |\n",
            );
            for n in 1..rows {
                base.push_str(&format!("| row {n} | value {n} {image} |\n"));
            }
            vec![
                format!("{base}| tail | one |"),
                format!("{base}| tail | one and more |"),
                format!("{base}| tail | one and more and more |"),
                format!("{base}| tail | one and more and more and more |"),
                format!("{base}| tail | one and more |\n| next | two |"),
                format!("{base}| tail | one and more |\n| next | two |\n\nAfter the table"),
                format!("{base}| tail | one and more |"),
            ]
        };
        // The first row keeps the column widths stable, so width relayout
        // does not hide the row cache's mount-item delta. As in the list,
        // the image count proves settled rows are not rendered again.
        let (short, _, short_images) = run_steps_measured_with_caret(snapshots(40), true);
        let (long, _, long_images) = run_steps_measured_with_caret(snapshots(200), true);
        assert_eq!(short, vec![2, 2, 2, 34, 13, 24]);
        assert_eq!(short, long);
        assert_eq!(short_images, 0);
        assert_eq!(short_images, long_images);
        assert!(short.iter().all(|&n| n > 0), "each step updates: {short:?}");
    }

    /// The snapshots [`CaretStepped`] reads on the engine thread, and the
    /// lock serializing the tests that share them.
    static HEADLESS_STEPS: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static HEADLESS_TEST: Mutex<()> = Mutex::new(());

    /// Advances [`HEADLESS_STEPS`] in a headless window, with the caret passed.
    #[component]
    fn CaretStepped() -> impl IntoElement {
        let step = signal(0usize);
        view()
            .flex_col()
            .child(text("Advance").on_press(move || step.update(|n| *n += 1)))
            .child(
                text_view()
                    .markdown(move || {
                        let i = step.get();
                        HEADLESS_STEPS
                            .lock()
                            .unwrap()
                            .get(i)
                            .cloned()
                            .map(SharedString::from)
                    })
                    .options(MarkdownOptions {
                        streaming: true,
                        ..MarkdownOptions::default()
                    })
                    .streaming_caret(caret()),
            )
    }

    fn caret_count(app: &Headless) -> usize {
        app.screen()
            .texts()
            .iter()
            .filter(|t| **t == "CARET")
            .count()
    }

    fn assert_one_caret_through(snapshots: Vec<String>) {
        let _serial = HEADLESS_TEST.lock().unwrap();
        let count = snapshots.len();
        *HEADLESS_STEPS.lock().unwrap() = snapshots;
        let mut config = EngineConfig::new(nsh_testing::windowed_root::<CaretStepped>());
        config.viewport = Size::new(px(800.0), px(4000.0));
        let mut app = Headless::start(config).unwrap();
        app.first_render().unwrap();
        app.wait_for("Advance").unwrap();
        app.wait_for("CARET").unwrap();
        assert_eq!(
            caret_count(&app),
            1,
            "initial caret: {:?}",
            app.screen().texts()
        );
        for step in 1..count {
            app.press("Advance").unwrap();
            assert_eq!(caret_count(&app), 1, "caret after step {step}");
        }
    }

    #[test]
    fn streaming_table_caret_stays_unique_across_rows_chunks_blocks_and_shrink() {
        let rows = |n: usize| {
            let mut table = String::from("| Name | Value |\n|---|---|\n");
            for row in 0..n {
                table.push_str(&format!("| row {row} | value {row} |\n"));
            }
            table
        };
        // Thirty generated rows put the tail in the first 32-row chunk;
        // the thirty-first moves it into the second.
        assert_one_caret_through(vec![
            format!("{}| tail | one |", rows(30)),
            format!("{}| tail | one and more |", rows(30)),
            format!("{}| row 30 | value 30 |\n| tail | one and more |", rows(30)),
            format!(
                "{}| row 30 | value 30 |\n| tail | one and more |\n\nAfter the table",
                rows(30)
            ),
            format!("{}| tail | one and more |", rows(30)),
        ]);
    }

    /// `count` lines of code.
    fn code_lines(count: usize) -> String {
        (0..count)
            .map(|n| format!("let value_{n} = {n};\n"))
            .collect()
    }

    /// A long streamed code block lays out, prepares and mounts again only
    /// the text its last lines are in, however long it is (#9622).
    #[test]
    fn streamed_code_makes_again_only_its_last_text() {
        let snapshots = |lines: usize| {
            (0..4)
                .map(|n| format!("```\n{}", code_lines(lines + n)))
                .collect()
        };
        let (short, short_work, _) = run_steps_measured_with_caret(snapshots(85), false);
        let (long, long_work, _) = run_steps_measured_with_caret(snapshots(885), false);
        assert_eq!(short, long);
        assert_eq!(short_work.text_prepares, long_work.text_prepares);
        assert_eq!(short_work.text_prepares, 3);
    }

    #[test]
    fn streamed_code_caret_stays_unique_across_its_texts() {
        let code = |lines: usize| format!("```\n{}", code_lines(lines));
        assert_one_caret_through(vec![
            code(39),
            code(40),
            code(41),
            code(42),
            code(130),
            code(131),
            format!("{}```\n\nAfter the code", code(131)),
            code(90),
            code(3),
        ]);
    }

    #[test]
    fn streaming_list_caret_stays_unique_across_items_nesting_blocks_and_shrink() {
        assert_one_caret_through(vec![
            "- before\n- tail one".into(),
            "- before\n- tail one and more".into(),
            "- before\n- tail one and more\n- next".into(),
            "- before\n- tail one and more\n- next\n  - nested tail".into(),
            "- before\n- tail one and more\n- next\n  - nested tail\n\nAfter the list".into(),
            "- before\n- tail one and more".into(),
        ]);
    }

    #[test]
    fn streaming_caret_stays_unique_through_non_text_tails_and_short_rows() {
        // An image-only table cell has no text to carry the caret: it is on
        // a line after the table, as the general renderer puts it, until the
        // cell has text again. A short row uses the general table renderer.
        assert_one_caret_through(vec![
            "| A |\n|---|\n| ![pixel](https://example.com/p.png) |".into(),
            "| A |\n|---|\n| text |".into(),
            "| A |\n|---|\n| ![pixel](https://example.com/p.png) |".into(),
            "| A | B |\n|---|---|\n| short |".into(),
            "| A |\n|---|\n| text |\n\nAfter the table".into(),
        ]);
        // So does an image-only paragraph ending a streaming list's last
        // item, and a horizontal rule that becomes the document's tail.
        assert_one_caret_through(vec![
            "- before\n- ![pixel](https://example.com/p.png)".into(),
            "- before\n- text".into(),
            "- before\n- ![pixel](https://example.com/p.png)".into(),
            "- before\n- ![pixel](https://example.com/p.png)\n\n---".into(),
            "- before\n- text".into(),
        ]);
    }

    /// The same stepped document, with a switch passing or omitting the
    /// caret at runtime.
    #[component]
    fn ToggledCaretStepped() -> impl IntoElement {
        let step = signal(0usize);
        let shown = signal(true);
        view()
            .flex_col()
            .child(text("Advance").on_press(move || step.update(|n| *n += 1)))
            .child(text("Toggle").on_press(move || shown.update(|s| *s = !*s)))
            .child(
                text_view()
                    .markdown(move || {
                        let i = step.get();
                        HEADLESS_STEPS
                            .lock()
                            .unwrap()
                            .get(i)
                            .cloned()
                            .map(SharedString::from)
                    })
                    .options(MarkdownOptions {
                        streaming: true,
                        ..MarkdownOptions::default()
                    })
                    .streaming_caret(when(shown, caret)),
            )
    }

    #[test]
    fn streaming_list_caret_survives_empty_tail_items() {
        // An empty last item has no block to carry the caret: as in the
        // general renderer it goes on a line after the list.
        assert_one_caret_through(vec![
            "- before\n- tail one".into(),
            "- before\n- tail one\n-".into(),
            "- before\n- tail one\n- ".into(),
            "- before\n- tail one\n-\n".into(),
            "- before\n- tail one\n-".into(),
            "- before\n- tail one\n- text".into(),
            "- before\n- tail one\n-\n".into(),
        ]);
    }

    #[test]
    fn streaming_list_caret_survives_empty_items_and_empty_lists() {
        // HTML items without content, and a list without items at all.
        assert_one_caret_through(vec![
            "- before\n- tail one".into(),
            "- before\n- tail one\n<ul><li></li></ul>".into(),
            "- before\n- tail one".into(),
        ]);
        assert_one_caret_through(vec![
            "Before".into(),
            "Before\n\n<ul></ul>".into(),
            "Before".into(),
        ]);
    }

    #[test]
    fn streaming_caret_can_be_toggled_off_and_on() {
        let _serial = HEADLESS_TEST.lock().unwrap();
        *HEADLESS_STEPS.lock().unwrap() = vec![
            "| A |\n|---|\n| tail one |".into(),
            "| A |\n|---|\n| tail one and more |".into(),
        ];
        let mut config = EngineConfig::new(nsh_testing::windowed_root::<ToggledCaretStepped>());
        config.viewport = Size::new(px(800.0), px(1000.0));
        let mut app = Headless::start(config).unwrap();
        app.wait_for("CARET").unwrap();
        assert_eq!(caret_count(&app), 1);
        app.press("Toggle").unwrap();
        assert_eq!(caret_count(&app), 0);
        app.press("Toggle").unwrap();
        assert_eq!(caret_count(&app), 1);
        app.press("Advance").unwrap();
        assert_eq!(caret_count(&app), 1);
        app.press("Toggle").unwrap();
        assert_eq!(caret_count(&app), 0);
    }
}

mod word_fade {
    //! A paragraph whose words fade in as they arrive, as a chat app's
    //! streamed reply does: a plugin splits the newest text into word
    //! spans, hidden until their turn and then fading from transparent by
    //! their text color; a word done fading joins the plain text again.
    //! Measured on the engine thread, from the press that adds the words or
    //! advances a frame to the finished batch of mount items, with a text
    //! engine that draws colors from the text, as the desktop platforms'.

    use std::{
        cell::{Cell, RefCell},
        collections::BTreeMap,
        rc::Rc,
        time::{Duration, Instant},
    };

    use nsh_base::{
        MarkdownOptions, MarkdownPlugin, MarkdownPlugins, text_view,
        text_view::{CustomNode, Inline, ParseContext, mdast::Node},
    };
    use nsh_core::{
        ApproxTextEngine, AttributedText, Core, EventKind, EventPayload, MountItem, Points,
        ROOT_ID, Size, TextEngine, TextLayout, TextLine, element::Root, prelude::*,
    };

    /// [`ApproxTextEngine`] drawing the colors and hidden runs from the
    /// mounted text, as the macOS, Windows, Linux and GPUI engines do; it
    /// counts the characters it typesets ([`TYPESET`]), what a platform's
    /// engine spends its time on.
    struct ColorsAtDraw;

    thread_local! {
        /// Characters prepared and laid out by [`ColorsAtDraw`].
        static TYPESET: Cell<usize> = const { Cell::new(0) };
    }

    impl TextEngine for ColorsAtDraw {
        type Prepared = <ApproxTextEngine as TextEngine>::Prepared;

        fn prepare(&self, text: &AttributedText) -> Self::Prepared {
            TYPESET.set(TYPESET.get() + text.text.len());
            ApproxTextEngine.prepare(text)
        }

        fn measure(&self, prepared: &Self::Prepared, max_width: Option<Points>) -> Size<Points> {
            TYPESET.set(TYPESET.get() + prepared.chars());
            ApproxTextEngine.measure(prepared, max_width)
        }

        fn draws_colors_from_text(&self) -> bool {
            true
        }

        fn breaks_lines_greedily(&self) -> bool {
            ApproxTextEngine.breaks_lines_greedily()
        }

        fn layout(&self, prepared: &Self::Prepared, size: Size<Points>) -> TextLayout {
            TYPESET.set(TYPESET.get() + prepared.chars());
            ApproxTextEngine.layout(prepared, size)
        }

        fn lines(&self, layout: &TextLayout) -> Vec<TextLine> {
            ApproxTextEngine.lines(layout)
        }

        fn attachments(&self, layout: &TextLayout) -> Vec<Option<Point<Points>>> {
            ApproxTextEngine.attachments(layout)
        }
    }

    /// Milliseconds a frame (about 30 a second).
    const FRAME: f32 = 33.0;
    /// Milliseconds between two words' starts (60 words a second).
    const GAP: f32 = 1000.0 / 60.0;
    /// Milliseconds a word takes to fade in.
    const FADE: f32 = 280.0;
    const WORD: &str = "fade-word";
    const VOCABULARY: [&str; 8] = [
        "streamed ",
        "words ",
        "fade ",
        "in ",
        "one ",
        "after ",
        "another ",
        "here ",
    ];

    /// When each word (by its byte offset) starts, and up to where the
    /// text has been seen.
    #[derive(Default)]
    struct Pacer {
        starts: RefCell<BTreeMap<usize, f32>>,
        seen: Cell<usize>,
        last_start: Cell<f32>,
        now: Cell<f32>,
        fading: Cell<bool>,
    }

    impl Pacer {
        fn alpha(&self, start: usize) -> f32 {
            self.starts
                .borrow()
                .get(&start)
                .map_or(1.0, |&at| ((self.now.get() - at) / FADE).clamp(0.0, 1.0))
        }
    }

    struct Fade {
        pacer: Rc<Pacer>,
        frame: Signal<u64>,
    }

    impl MarkdownPlugin for Fade {
        fn name(&self) -> &str {
            "word-fade"
        }

        fn inline(&self, node: &Node, _: &mut ParseContext<'_>) -> Option<Inline> {
            let Node::Text(text) = node else {
                return None;
            };
            let base = text.position.as_ref().map_or(0, |p| p.start.offset);
            let pacer = &*self.pacer;
            let now = pacer.now.get();
            let mut starts = pacer.starts.borrow_mut();
            starts.retain(|_, at| now < *at + FADE);
            let mut out: Vec<Inline> = Vec::new();
            let mut at = 0;
            for piece in text.value.split_inclusive(' ') {
                let start = base + at;
                at += piece.len();
                if start >= pacer.seen.get() && pacer.fading.get() {
                    let begin = (pacer.last_start.get() + GAP).max(now);
                    pacer.last_start.set(begin);
                    starts.insert(start, begin);
                }
                if starts.contains_key(&start) {
                    out.push(Inline::Custom(
                        CustomNode::new(WORD)
                            .with_text(piece)
                            .with_attribute("start", start.to_string()),
                    ));
                } else if let Some(Inline::Text { text }) = out.last_mut() {
                    text.push_str(piece);
                } else {
                    out.push(Inline::text(piece));
                }
            }
            pacer
                .seen
                .set(pacer.seen.get().max(base + text.value.len()));
            match out.len() {
                1 => out.pop(),
                _ => Some(Inline::Custom(CustomNode::new("group").with_content(out))),
            }
        }

        fn render(&self, node: &CustomNode) -> Option<AnyElement> {
            if node.name != WORD {
                return None;
            }
            let start: usize = node.attributes.get("start")?.parse().ok()?;
            let (color, queued) = (self.pacer.clone(), self.pacer.clone());
            let frame = self.frame;
            Some(
                text(node.text.clone())
                    .test_id(&format!("word-{start}"))
                    .text_color(move || {
                        frame.get();
                        hsla(0.0, 0.0, 0.1, color.alpha(start))
                    })
                    .style_when(
                        move || {
                            frame.get();
                            queued.alpha(start) <= 0.0
                        },
                        |s| s.invisible(),
                    )
                    .into_element(),
            )
        }
    }

    thread_local! {
        static PACER: RefCell<Rc<Pacer>> = RefCell::new(Rc::default());
        static WORDS: Cell<usize> = const { Cell::new(0) };
    }

    /// A paragraph of [`WORDS`] words. Presses take turns: one adds two
    /// words, the next advances a frame.
    #[component]
    fn Paragraph() -> impl IntoElement {
        let pacer = PACER.with_borrow(Rc::clone);
        let frame = signal(0u64);
        let source = signal(
            (0..WORDS.get())
                .map(|i| VOCABULARY[i % VOCABULARY.len()])
                .collect::<String>(),
        );
        // What was there at first shows at once.
        pacer.seen.set(source.get_untracked().len());
        provide_context(MarkdownPlugins::new().with(Fade {
            pacer: pacer.clone(),
            frame,
        }));
        let added = Cell::new(WORDS.get());
        let words_next = Cell::new(true);
        view()
            .flex_1()
            .on_press(move || {
                if words_next.replace(!words_next.get()) {
                    source.update(|s| {
                        for _ in 0..2 {
                            s.push_str(VOCABULARY[added.get() % VOCABULARY.len()]);
                            added.set(added.get() + 1);
                        }
                    });
                } else {
                    pacer.now.set(pacer.now.get() + FRAME);
                    frame.update(|f| *f += 1);
                }
            })
            .child(
                text_view()
                    .markdown(move || Some(SharedString::from(source.get())))
                    .options(MarkdownOptions {
                        streaming: true,
                        ..MarkdownOptions::default()
                    }),
            )
    }

    /// What a frame costs on average: two words added, then a frame
    /// advanced.
    #[derive(Default, Clone, Copy)]
    struct Cost {
        /// Engine time of the words: reading the Markdown and building the
        /// elements, then the commit.
        event: Duration,
        commit: Duration,
        /// Engine time of the frame.
        tick: Duration,
        /// Characters typeset ([`TYPESET`]) for the words, for the frame.
        typeset_add: usize,
        typeset_tick: usize,
        /// Mount items of both.
        items: usize,
    }

    impl Cost {
        fn total(&self) -> Duration {
            self.event + self.commit + self.tick
        }
    }

    /// The average [`Cost`] of `frames` frames of a paragraph of `words`
    /// words at first, after a second of warming up (the words in flight
    /// reach their steady count).
    fn run(words: usize, fading: bool, frames: usize) -> Cost {
        WORDS.set(words);
        let pacer = Rc::new(Pacer {
            fading: Cell::new(fading),
            last_start: Cell::new(f32::NEG_INFINITY),
            ..Pacer::default()
        });
        PACER.with_borrow_mut(|p| *p = pacer);
        let mut core = Core::new(ColorsAtDraw, Size::new(px(720.0), px(900.0)));
        core.mount_root(&Root::new::<Paragraph>(|| ()));
        let batch = core.commit().expect("the first frame");
        let host = batch
            .items
            .iter()
            .find_map(|i| match i {
                MountItem::Insert {
                    parent: ROOT_ID,
                    child,
                    ..
                } => Some(*child),
                _ => None,
            })
            .expect("the root's host");
        let mut sum = Cost::default();
        let warm = 30;
        for f in 0..warm + frames {
            let (start, typeset) = (Instant::now(), TYPESET.get());
            core.component_event(host, EventKind::Press, &EventPayload::None);
            let event = start.elapsed();
            let added = core.commit();
            let commit = start.elapsed() - event;
            let typeset_add = TYPESET.get() - typeset;
            let (start, typeset) = (Instant::now(), TYPESET.get());
            core.component_event(host, EventKind::Press, &EventPayload::None);
            let ticked = core.commit();
            let (tick, typeset_tick) = (start.elapsed(), TYPESET.get() - typeset);
            if f >= warm {
                sum.event += event;
                sum.commit += commit;
                sum.tick += tick;
                sum.typeset_add += typeset_add;
                sum.typeset_tick += typeset_tick;
                sum.items +=
                    added.map_or(0, |b| b.items.len()) + ticked.map_or(0, |b| b.items.len());
            }
        }
        let n = frames as u32;
        Cost {
            event: sum.event / n,
            commit: sum.commit / n,
            tick: sum.tick / n,
            typeset_add: sum.typeset_add / frames,
            typeset_tick: sum.typeset_tick / frames,
            items: sum.items / frames,
        }
    }

    #[test]
    fn fading_words_typeset_the_paragraph_only_for_new_words() {
        let (off, on) = (run(400, false, 20), run(400, true, 20));
        // A frame only changes colors and hidden runs: the layout stands.
        assert_eq!(on.typeset_tick, 0);
        // New words typeset the paragraph once, as without fading.
        assert_eq!(on.typeset_add, off.typeset_add);
        // The frame mounts the text again, with the layout drawn.
        assert_eq!(on.items, off.items + 1);
    }

    /// `cargo test --release -p nsh-base --test base bench_word_fade -- --ignored --nocapture`;
    /// the numbers are in `docs/dev/performance.md`. Medians of three
    /// rounds, fading off and on in turn.
    #[test]
    #[ignore]
    fn bench_word_fade() {
        let frames = 90;
        let us = |d: Duration| d.as_secs_f64() * 1e6;
        println!(
            "words | fade | words: event + commit µs (chars typeset) | frame µs (chars typeset) | items | extra µs"
        );
        for words in [200, 800, 1600, 3200] {
            let mut rounds: Vec<(Cost, Cost)> = (0..3)
                .map(|_| (run(words, false, frames), run(words, true, frames)))
                .collect();
            rounds.sort_by_key(|(off, on)| on.total().saturating_sub(off.total()));
            let (off, on) = rounds[1];
            for (name, c) in [("off", off), ("on", on)] {
                print!(
                    "{words:>5} | {name:>4} | {:>7.1} + {:>6.1} ({:>6}) | {:>6.1} ({:>5}) | {:>5}",
                    us(c.event),
                    us(c.commit),
                    c.typeset_add,
                    us(c.tick),
                    c.typeset_tick,
                    c.items
                );
                match name {
                    "on" => println!(" | {:>+6.1}", us(on.total()) - us(off.total())),
                    _ => println!(" |"),
                }
            }
        }
    }
}

const TASKS: &str = "- [ ] first\n- [x] second\n  - [ ] nested\n\n<details>\n<summary>More</summary>\n\n\
                     - [x] hidden\n\n</details>\n\n> - [ ] last";

/// Task items at the top, nested, in a closed disclosure and in a quote
/// after it; what their boxes' presses reported.
#[component]
fn PressableTasks() -> impl IntoElement {
    let pressed = signal(Vec::<String>::new());
    view()
        .child(
            text_view()
                .markdown(TASKS)
                .on_task_press(move |e: &TextViewTaskPressEvent| {
                    let report = format!("{}:{}", e.index, e.checked);
                    pressed.update(|p| p.push(report));
                }),
        )
        .child(text(move || {
            format!("Pressed: {}", pressed.get().join(" "))
        }))
}

#[test]
fn a_pressed_task_box_reports_its_place_in_the_document_and_the_state_asked_for() {
    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        PressableTasks,
    >()))
    .unwrap();
    app.wait_for("first").unwrap();
    app.press("label:second").unwrap();
    app.press("label:nested").unwrap();
    // The closed disclosure's task keeps its place before the one after it.
    app.press("label:last").unwrap();
    app.wait_for("Pressed: 1:false 2:true 4:true").unwrap();
    // Opened, closed and opened again, its task is counted from the same place.
    app.press("More").unwrap();
    app.press("label:hidden").unwrap();
    app.press("More").unwrap();
    app.press("More").unwrap();
    app.press("label:hidden").unwrap();
    app.press("label:first").unwrap();
    app.wait_for("Pressed: 1:false 2:true 4:true 3:false 3:false 0:true")
        .unwrap();
}

/// A numbered list with a bulleted one nested in its second item.
#[component]
fn NestedLists() -> impl IntoElement {
    view().child(text_view().markdown("1. one\n2. two\n   - nested\n3. three"))
}

#[test]
fn a_lists_markers_come_before_their_items_in_tree_order() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<NestedLists>(),
    ))
    .unwrap();
    app.wait_for("three").unwrap();
    // Screen readers and tree traversal still see each marker before its
    // item's text and nested list, even though markers stay out of text
    // selection (`userSelect: "none"`).
    assert_eq!(
        app.screen().texts(),
        ["1.", "one", "2.", "two", "◦", "nested", "3.", "three"]
    );
}

const REPRO_LIST_QUOTE: &str = "\
- **不想辩论、礼貌结束话题版：**

  > “每个人对安全感的定义不一样，你觉得岗位不动才稳，我觉得自己一直在涨本事才稳。”
";

#[component]
fn ReproListQuote() -> impl IntoElement {
    use nsh_base::{TextSelectionFormat, TextSelectionOptions, TextView, TextViewApi};
    let doc_ref = component_ref::<TextView>();
    let selected = signal(String::new());
    let markdown = signal(String::new());
    view()
        .flex_col()
        .p(px(16.0))
        .gap(px(12.0))
        .child(
            text_view()
                .component_ref(&doc_ref)
                .selectable(true)
                .markdown(REPRO_LIST_QUOTE)
                .on_selection_change(move |e: &nsh_base::TextViewSelectionEvent| {
                    selected.set(e.text.to_string());
                    let md = doc_ref
                        .api::<TextViewApi>()
                        .map(|r| {
                            r.selected_text(Some(TextSelectionOptions::format(
                                TextSelectionFormat::Markdown,
                            )))
                        })
                        .unwrap_or_default();
                    markdown.set(md);
                }),
        )
        .child(text(move || format!("Selected: {}", selected.get())))
        .child(text(move || format!("Markdown: {}", markdown.get())))
}

#[test]
fn list_item_blockquote_overshoot_drag_does_not_select_marker() {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<ReproListQuote>());
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    // Wide enough for the blockquote to lay out on one line so `center()` lands
    // in the middle of the quote and dragging `(+200, +40)` overshoots both its
    // right and bottom edges.
    config.viewport = Size::new(px(640.0), px(480.0));
    let mut app = Headless::start(config).unwrap();
    let quote = "“每个人对安全感的定义不一样，你觉得岗位不动才稳，我觉得自己一直在涨本事才稳。”";
    app.wait_for(quote).unwrap();
    // Tree/reading order puts the bullet before its item's paragraphs.
    let doc_texts: Vec<&str> = app
        .screen()
        .texts()
        .into_iter()
        .take_while(|t| !t.starts_with("Selected:"))
        .collect();
    assert_eq!(doc_texts, ["•", "不想辩论、礼貌结束话题版：", quote]);
    // Dragging inside the blockquote and slightly past its bottom/right must
    // select only the blockquote text, never the bullet marker at top-left.
    app.drag(
        &format!("text:{quote}"),
        point(px(220.0), px(40.0)),
        DragOptions::default(),
    )
    .unwrap();
    let chosen = app
        .screen()
        .texts()
        .into_iter()
        .find_map(|t| t.strip_prefix("Selected: "))
        .unwrap_or_default()
        .to_owned();
    assert!(!chosen.is_empty(), "expected a non-empty selection");
    assert!(
        !chosen.contains('•'),
        "list marker leaked into selection: {chosen:?}"
    );
    assert!(
        quote.contains(&chosen),
        "selection should stay inside the blockquote: {chosen:?}"
    );
    let md = app
        .screen()
        .texts()
        .into_iter()
        .find_map(|t| t.strip_prefix("Markdown: "))
        .unwrap_or_default()
        .to_owned();
    // The selection's Markdown is the quote's line under its list item, not
    // escaped plain text.
    assert_eq!(md, format!("- > {chosen}"));
}

const KITCHEN_SINK: &str = "\
# Heading

- Bullet one
  - Nested bullet
- Bullet two

1. First ordered
2. Second ordered

- [x] Done task
- [ ] Open task

> [!NOTE]
> Alert body

<details open>
<summary>Toggle summary</summary>

Details body

</details>

```rs
let x = 1;
```

| ColA | ColB |
| --- | --- |
| Val1 | Val2 |

Ref[^1]

[^1]: Footnote body
";

#[component]
fn KitchenSinkSelectable() -> impl IntoElement {
    use nsh_base::{
        TextSelectionFormat, TextSelectionOptions, TextView, TextViewApi, TextViewCodeAction,
    };
    let doc_ref = component_ref::<TextView>();
    let selected = signal(String::new());
    let markdown = signal(String::new());
    let html = signal(String::new());
    view()
        .flex_col()
        .p(px(16.0))
        .gap(px(8.0))
        .child(
            text_view()
                .component_ref(&doc_ref)
                .selectable(true)
                .markdown(KITCHEN_SINK)
                .code_block_actions(vec![
                    TextViewCodeAction::new("copy").with_label("Copy code"),
                    TextViewCodeAction::new("run").with_label("Run code"),
                ])
                .render_table_actions(|_| text("TableAction"))
                .on_selection_change(move |e: &nsh_base::TextViewSelectionEvent| {
                    selected.set(e.text.to_string());
                    if let Some(r) = doc_ref.api::<TextViewApi>() {
                        markdown.set(r.selected_text(Some(TextSelectionOptions::format(
                            TextSelectionFormat::Markdown,
                        ))));
                        html.set(r.selected_text(Some(TextSelectionOptions::format(
                            TextSelectionFormat::Html,
                        ))));
                    }
                }),
        )
        .child(text(move || format!("Selected: {}", selected.get())))
        .child(text(move || format!("Markdown: {}", markdown.get())))
        .child(text(move || format!("Html: {}", html.get())))
}

#[component]
fn DeferredOrderedList() -> impl IntoElement {
    let markdown = (0..240)
        .map(|i| {
            if i == 55 {
                format!("{}. [Entry {i}](https://example.com)", i + 7)
            } else {
                format!("{}. **Entry {i}**", i + 7)
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    // A prop the rows read: flipping it renders every row again.
    let bars = signal(true);
    view()
        .size_full()
        .child(
            text("Render again")
                .label("Render again")
                .on_press(move || bars.update(|b| *b = !*b)),
        )
        .child(
            scroll().flex_1().test_id("history").child(
                text_view()
                    .markdown(markdown)
                    .table_scrollbar(bars)
                    .selectable(true),
            ),
        )
}

const BREAK_LIST_ITEMS: usize = 128;
const BREAK_LIST_ITEM: usize = 100;
const BREAK_LIST_START: u32 = 7;

fn break_list_document(ordered: bool) -> nsh_base::text_view::Document {
    use nsh_base::text_view::{Block, Document, Inline, ListItem};

    let items = (0..BREAK_LIST_ITEMS)
        .map(|i| {
            let content = if i == BREAK_LIST_ITEM {
                vec![
                    Inline::text(format!("alpha {i}")),
                    Inline::Break,
                    Inline::text(format!("beta {i}")),
                ]
            } else {
                vec![Inline::text(format!("entry {i}"))]
            };
            ListItem::new(vec![Block::paragraph(content)])
        })
        .collect();
    Document::new(vec![Block::List {
        ordered,
        start: BREAK_LIST_START,
        loose: false,
        items,
    }])
}

fn break_list_copy(ordered: bool) -> String {
    (0..BREAK_LIST_ITEMS)
        .map(|i| {
            let marker = if ordered {
                format!("{}.", BREAK_LIST_START + i as u32)
            } else {
                "•".to_owned()
            };
            let text = if i == BREAK_LIST_ITEM {
                format!("alpha {i}\nbeta {i}")
            } else {
                format!("entry {i}")
            };
            format!("{marker} {text}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn break_list_app(ordered: bool, full_rows: bool) -> AnyElement {
    let area = element_ref();
    let mut content = text_view()
        .document(break_list_document(ordered))
        .selectable(true);
    if full_rows {
        // Any non-default classes disable the deferred representation; this
        // one does not change what selection copies.
        content = content.classes(TextViewClasses {
            paragraph: Some("text-left".into()),
            ..Default::default()
        });
    }
    view()
        .size_full()
        .flex_col()
        .child(
            text("Select all")
                .label("Select all")
                .on_press(move || area.select_all()),
        )
        .child(
            scroll().flex_1().child(
                view()
                    .selectable(true)
                    .element_ref(&area)
                    .on_text_selection_change(move |e: &nsh_core::element::TextSelectionEvent| {
                        drop(set_clipboard_text(e.text.to_string()));
                    })
                    .child(content),
            ),
        )
        .into_element()
}

#[component]
fn DeferredOrderedBreakList() -> impl IntoElement {
    break_list_app(true, false)
}

#[component]
fn FullOrderedBreakList() -> impl IntoElement {
    break_list_app(true, true)
}

#[component]
fn DeferredUnorderedBreakList() -> impl IntoElement {
    break_list_app(false, false)
}

#[component]
fn FullUnorderedBreakList() -> impl IntoElement {
    break_list_app(false, true)
}

fn copied_break_list<C: nsh_core::element::Component>(ordered: bool, deferred: bool) -> String
where
    C::Props: Default,
{
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<C>());
    config.viewport = Size::new(px(500.0), px(350.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("entry 0").unwrap();
    // A run before the hard break is still deferred: its marker is embedded
    // in the item's single text rather than mounted as a row's marker text.
    let embedded = if ordered {
        format!("{}. entry 60", BREAK_LIST_START + 60)
    } else {
        "• entry 60".to_owned()
    };
    if deferred {
        assert!(
            app.screen().texts().iter().any(|t| t == &embedded),
            "no deferred run text {embedded:?}; texts: {:?}",
            app.screen().texts()
        );
    }
    app.press("Select all").unwrap();
    app.screen()
        .clipboard()
        .expect("selecting all writes the copy text")
        .to_owned()
}

fn deferred_break_list_copy_matches_full_rows<CDeferred, CFull>(ordered: bool)
where
    CDeferred: nsh_core::element::Component,
    CDeferred::Props: Default,
    CFull: nsh_core::element::Component,
    CFull::Props: Default,
{
    let expected = break_list_copy(ordered);
    let full = copied_break_list::<CFull>(ordered, false);
    assert_eq!(full, expected, "full rows copy");
    let deferred = copied_break_list::<CDeferred>(ordered, true);
    assert_eq!(deferred, full, "deferred and full copies differ");
    assert_eq!(deferred, expected, "deferred copy");
}

#[test]
fn deferred_ordered_list_with_a_hard_break_copies_like_full_rows() {
    deferred_break_list_copy_matches_full_rows::<DeferredOrderedBreakList, FullOrderedBreakList>(
        true,
    );
}

#[test]
fn deferred_unordered_list_with_a_hard_break_copies_like_full_rows() {
    deferred_break_list_copy_matches_full_rows::<DeferredUnorderedBreakList, FullUnorderedBreakList>(
        false,
    );
}

#[component]
fn ShortList() -> impl IntoElement {
    let markdown = (0..95)
        .map(|i| format!("{}. Entry {i}", i + 1))
        .collect::<Vec<_>>()
        .join("\n");
    scroll()
        .size_full()
        .child(text_view().markdown(markdown).selectable(true))
}

#[test]
fn deferred_list_keeps_every_selectable_line_and_materializes_its_original_number() {
    let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, Size::new(px(500.), px(350.)));
    core.set_content_culling(false);
    core.mount_root(&nsh_core::element::Root::of::<DeferredOrderedList>());
    let batch = core.commit().expect("initial mount");
    let texts = selectable_area_texts(&batch.items);
    let mut copy_lines = Vec::new();
    let mut pending_marker: Option<&str> = None;
    for t in &texts {
        if t.selectable == Some(false) {
            pending_marker = Some(t.text.trim());
            continue;
        }
        let marker = pending_marker.take();
        for line in t.text.lines() {
            if let Some(m) = marker {
                copy_lines.push(format!("{m} {line}"));
            } else {
                copy_lines.push(line.to_owned());
            }
        }
    }
    let expected: Vec<String> = (0..240).map(|i| format!("{}. Entry {i}", i + 7)).collect();
    assert_eq!(copy_lines, expected);
    let marker_count = texts.iter().filter(|t| t.selectable == Some(false)).count();
    assert!(
        marker_count > 0 && marker_count < 120,
        "{marker_count} markers mounted"
    );

    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        DeferredOrderedList,
    >()))
    .unwrap();
    app.wait_for("Entry 1").unwrap();
    assert!(!app.shows("127."));
    app.scroll("id:history", px(3450.)).unwrap();
    app.wait_for("127.").unwrap();
    assert!(app.shows("Entry 120"));
    // A render of the rows again keeps the runs a scroll brought in.
    app.press("label:Render again").unwrap();
    app.settle();
    assert!(app.shows("127."), "a shown run went back to its text");
}

#[test]
fn a_list_under_the_threshold_mounts_every_row() {
    let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, Size::new(px(500.), px(350.)));
    core.set_content_culling(false);
    core.mount_root(&nsh_core::element::Root::of::<ShortList>());
    let batch = core.commit().expect("initial mount");
    let texts = selectable_area_texts(&batch.items);
    let markers = texts.iter().filter(|t| t.selectable == Some(false)).count();
    assert_eq!(markers, 95, "every item has its own marker row");
}

/// A text under a batch's selectable view: its content, its `userSelect`
/// and its top in the view's points.
struct AreaText {
    text: String,
    selectable: Option<bool>,
    top: Points,
}

/// The texts under the selectable view of a first mount batch, in tree
/// order, rebuilt from its `Insert`, `ViewProps`, `Text` and `Frame` items.
fn selectable_area_texts(items: &[MountItem]) -> Vec<AreaText> {
    use std::collections::HashMap;

    use nsh_core::{AttributedText, NodeId};

    let mut texts: HashMap<NodeId, &Arc<AttributedText>> = HashMap::new();
    let mut frames: HashMap<NodeId, Bounds<Points>> = HashMap::new();
    let mut children: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    let mut area = None;
    for item in items {
        match item {
            MountItem::Insert {
                parent,
                child,
                before,
            } => {
                let kids = children.entry(*parent).or_default();
                match before.and_then(|b| kids.iter().position(|&id| id == b)) {
                    Some(at) => kids.insert(at, *child),
                    None => kids.push(*child),
                }
            }
            MountItem::Remove { id } | MountItem::Delete { id } => {
                for siblings in children.values_mut() {
                    siblings.retain(|child| child != id);
                }
            }
            MountItem::ViewProps { id, props } if props.selectable_view => area = Some(*id),
            MountItem::Text { id, text, .. } => {
                texts.insert(*id, text);
            }
            MountItem::Frame { id, frame } => {
                frames.insert(*id, *frame);
            }
            _ => {}
        }
    }
    let area = area.expect("a selectable view");
    let mut out = Vec::new();
    let mut stack = vec![(area, Points::ZERO)];
    while let Some((id, parent_top)) = stack.pop() {
        let top = match id == area {
            true => Points::ZERO,
            false => parent_top + frames.get(&id).copied().unwrap_or_default().origin.y,
        };
        if let Some(t) = texts.get(&id) {
            out.push(AreaText {
                text: t.text.clone(),
                selectable: t.selectable,
                top,
            });
        }
        if let Some(kids) = children.get(&id) {
            stack.extend(kids.iter().rev().map(|&kid| (kid, top)));
        }
    }
    out
}

/// Architectural invariant: every generated chrome/marker node in `TextView`
/// carries `userSelect: "none"`, every selectable content node is in
/// non-decreasing visual `top` order, and real drags across lists/tasks/
/// alerts/code/footnotes produce clean text and structured Markdown/HTML.
#[test]
fn selectable_text_view_excludes_all_generated_chrome_and_keeps_visual_order() {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<KitchenSinkSelectable>());
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Footnote body").unwrap();

    // The mounted tree and frames, straight from `Core`.
    let mut core =
        nsh_core::Core::new(nsh_core::ApproxTextEngine, Size::new(px(640.0), px(2000.0)));
    core.mount_root(&nsh_core::element::Root::of::<KitchenSinkSelectable>());
    let batch = core.commit().expect("initial batch");
    let all_texts: Vec<(String, Option<bool>, Points)> = selectable_area_texts(&batch.items)
        .into_iter()
        .map(|t| (t.text, t.selectable, t.top))
        .collect();

    // 1. Every chrome/marker text MUST be excluded (`selectable == Some(false)`).
    for chrome in [
        "•",
        "◦",
        "1.",
        "2.",
        "✓",
        "i",
        "▾ ",
        "Run code",
        "TableAction",
    ] {
        let matches: Vec<_> = all_texts.iter().filter(|(t, _, _)| t == chrome).collect();
        assert!(
            !matches.is_empty(),
            "expected chrome text {chrome:?} in {all_texts:?}"
        );
        for (t, sel, _) in matches {
            assert_eq!(
                *sel,
                Some(false),
                "chrome text {t:?} must have userSelect: none"
            );
        }
    }

    // 2. Every selectable text MUST appear in non-decreasing visual `top` order
    // (no out-of-flow/absolute selectable element placed after lower content).
    let selectable_texts: Vec<&(String, Option<bool>, Points)> = all_texts
        .iter()
        .filter(|(_, sel, _)| *sel != Some(false))
        .collect();
    for pair in selectable_texts.windows(2) {
        assert!(
            pair[0].2 <= pair[1].2,
            "selectable texts out of visual order: {:?} (y={}) before {:?} (y={})",
            pair[0].0,
            pair[0].2.0,
            pair[1].0,
            pair[1].2.0
        );
    }

    // 3. The selectable texts' content matches the document's content alone.
    let selectable_strings: Vec<&str> = selectable_texts
        .iter()
        .map(|(t, _, _)| t.as_str())
        .collect();
    assert_eq!(
        selectable_strings,
        [
            "Heading",
            "Bullet one",
            "Nested bullet",
            "Bullet two",
            "First ordered",
            "Second ordered",
            "Done task",
            "Open task",
            "Alert body",
            "Toggle summary",
            "Details body",
            "let x = 1;",
            "ColA",
            "ColB",
            "Val1",
            "Val2",
            "Ref1",
            "Footnote body",
        ]
    );

    // 4. Dragging across list items reports clean plain text AND valid
    // structured Markdown/HTML (not escaped plain text fallback).
    app.drag(
        "text:Bullet one",
        point(px(0.0), px(65.0)),
        DragOptions::default(),
    )
    .unwrap();
    let sel = app
        .screen()
        .texts()
        .into_iter()
        .find_map(|t| t.strip_prefix("Selected: "))
        .unwrap_or_default()
        .to_owned();
    // Whole list items copy with their markers (#3284); markers never
    // leak as tabs or mid-line fragments.
    assert!(!sel.contains('\t'), "got {sel:?}");
    assert!(
        sel.lines().all(|l| !(l.contains('•') || l.contains('◦'))
            || l.starts_with('•')
            || l.starts_with('◦')),
        "got {sel:?}"
    );
    let md = app
        .screen()
        .texts()
        .into_iter()
        .find_map(|t| t.strip_prefix("Markdown: "))
        .unwrap_or_default()
        .to_owned();
    assert!(md.contains("- "), "expected Markdown list, got {md:?}");
    let html = app
        .screen()
        .texts()
        .into_iter()
        .find_map(|t| t.strip_prefix("Html: "))
        .unwrap_or_default()
        .to_owned();
    assert!(
        html.contains("<ul><li>"),
        "expected HTML list, got {html:?}"
    );

    // 5. Dragging past the bottom of a code block with floating text actions
    // must never select the floating "Run code" button text.
    app.drag(
        "text:let x = 1;",
        point(px(120.0), px(20.0)),
        DragOptions::default(),
    )
    .unwrap();
    let code_sel = app
        .screen()
        .texts()
        .into_iter()
        .find_map(|t| t.strip_prefix("Selected: "))
        .unwrap_or_default()
        .to_owned();
    assert!(
        !code_sel.contains("Run code"),
        "floating code action leaked into code selection: {code_sel:?}"
    );
}

#[component]
fn OverriddenMarker() -> impl IntoElement {
    let classes = TextViewClasses {
        list_marker: Some("select-text".into()),
        ..TextViewClasses::default()
    };
    text_view()
        .selectable(true)
        .classes(classes)
        .markdown("- Item")
}

#[test]
fn app_part_classes_can_still_override_marker_user_select() {
    let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, Size::new(px(400.0), px(200.0)));
    core.mount_root(&nsh_core::element::Root::of::<OverriddenMarker>());
    let batch = core.commit().expect("initial batch");
    let marker = batch.items.iter().find_map(|item| match item {
        MountItem::Text { text, .. } if text.text == "•" => Some(text.selectable),
        _ => None,
    });
    assert_eq!(marker, Some(Some(true)));
}

#[component]
fn TerminalChromeDoc() -> impl IntoElement {
    text_view()
        .selectable(true)
        .markdown("# Title\n\n- Bullet\n- [x] Done\n\n> Quoted\n\n> [!TIP]\n> Tip\n\n```rs\nfn a() {}\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |")
}

#[test]
fn terminal_text_view_excludes_decorative_chrome_from_selection() {
    let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, Size::new(px(480.0), px(600.0)));
    let env = nsh_core::element::Environment {
        idiom: Idiom::Terminal,
        ..Default::default()
    };
    core.set_environment(env);
    core.mount_root(&nsh_core::element::Root::of::<TerminalChromeDoc>());
    let batch = core.commit().expect("initial batch");
    let selectable: Vec<String> = selectable_area_texts(&batch.items)
        .into_iter()
        .filter(|t| t.selectable != Some(false))
        .map(|t| t.text)
        .collect();
    assert_eq!(
        selectable,
        [
            "Title",
            "Bullet",
            "Done",
            "Quoted",
            "Tip",
            "fn a() {}",
            "A",
            "B",
            "1",
            "2"
        ]
    );
}

mod large_document {
    //! A long Markdown document opened at once in a scroll view: reading
    //! it, and mounting its blocks, each a row of the same parent.

    use std::{
        cell::RefCell,
        time::{Duration, Instant},
    };

    use nsh_base::{
        text_view,
        text_view::{Document, Parser},
    };
    use nsh_core::{ApproxTextEngine, Core, Size, element::Root, prelude::*};

    thread_local! {
        static SOURCE: RefCell<Option<String>> = const { RefCell::new(None) };
        static DOCUMENT: RefCell<Option<Document>> = const { RefCell::new(None) };
    }

    /// [`SOURCE`] read by the view, or [`DOCUMENT`] read before.
    #[component]
    fn Opened() -> impl IntoElement {
        let view = match SOURCE.take() {
            Some(source) => text_view().markdown(SharedString::from(source)),
            None => text_view().document(DOCUMENT.take().expect("a document")),
        };
        scroll().size_full().child(view)
    }

    /// Sections of a heading, a paragraph with bold words and a link, and
    /// a list of two items, about 50 bytes a block.
    fn document(bytes: usize) -> String {
        let mut text = String::with_capacity(bytes + 200);
        let mut n = 0;
        while text.len() < bytes {
            n += 1;
            text.push_str(&format!(
                "## Section {n}\n\nSome **bold** text and a [link](https://example.com/{n}), with a few more words in each paragraph.\n\n- the first item of the list\n- the second item\n\n"
            ));
        }
        text
    }

    fn mount(culling: bool) -> (Duration, usize) {
        let mut core = Core::new(ApproxTextEngine, Size::new(px(390.0), px(844.0)));
        core.set_content_culling(culling);
        let start = Instant::now();
        core.mount_root(&Root::new::<Opened>(|| ()));
        let mut items = 0;
        // What waits for later turns is made too, as a test driver has it.
        for _ in 0..if culling { 1 } else { 8 } {
            match core.commit() {
                Some(batch) => items += batch.items.len(),
                None => break,
            }
        }
        (start.elapsed(), items)
    }

    /// `cargo test --release -p nsh-base --test base bench_large_document
    /// -- --ignored --nocapture`; the numbers are in `docs/dev/performance.md`.
    #[test]
    #[ignore]
    fn bench_large_document() {
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        println!("ms to read | ms to mount the read document, culling on / off | both, culling on");
        for kb in [190, 475, 950, 1_900] {
            let source = document(kb * 1_000);
            let start = Instant::now();
            let document = Parser::new().markdown(&source);
            let read = start.elapsed();
            let blocks = document.blocks.len();
            let mut shown = Vec::new();
            for culling in [true, false] {
                DOCUMENT.set(Some(document.clone()));
                shown.push(mount(culling));
            }
            SOURCE.set(Some(source));
            let both = mount(true);
            println!(
                "{kb:>5} KB {blocks:>6} blocks | {:>8.1} | {:>8.1} ({} items) / {:>8.1} ({} items) | {:>8.1}",
                ms(read),
                ms(shown[0].0),
                shown[0].1,
                ms(shown[1].0),
                shown[1].1,
                ms(both.0),
            );
        }
    }
}

/// Headings whose parts have typed styles (`StyleRefinement`, as a Rust
/// app types them): every heading's, then its level's over it.
#[component]
fn TypedHeadings() -> impl IntoElement {
    use nsh_base::text_view::PartStyle;
    use nsh_core::element::StyleRefinement;

    let color = |c: u32| PartStyle(StyleRefinement::default().text_color(rgb(c)).into());
    let styles = TextViewStyles {
        heading: Some(color(0xff0000)),
        heading1: Some(color(0x0000ff)),
        ..Default::default()
    };
    text_view().markdown("# Big\n\n## Small").styles(styles)
}

#[test]
fn typed_part_styles_reach_headings_in_order() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<TypedHeadings>(),
    ))
    .unwrap();
    app.wait_for("Small").unwrap();
    let color = |selector: &str| app.screen().span_style(selector).unwrap().color;
    assert_eq!(color("text:Big"), Color(0x0000_ffff));
    assert_eq!(color("text:Small"), Color(0xff00_00ff));
}

/// A quote whose part has a typed style (`StyleRefinement`, as a Rust app
/// types it) or the same in declarations: either wins over the color the
/// view gives quotes, which follows the theme.
#[derive(Clone, PartialEq, Props)]
struct QuoteProps {
    typed: bool,
}

#[component]
fn StyledQuote(props: QuoteProps) -> impl IntoElement {
    use nsh_base::text_view::PartStyle;
    use nsh_core::element::StyleRefinement;

    let red = rgb(0xff0000);
    let style = if props.typed {
        StyleRefinement::default().text_color(red).into()
    } else {
        Style::default().with(
            StyleKey::Color,
            nsh_core::PropertyValue::Color(Some(red.into())),
        )
    };
    let styles = TextViewStyles {
        blockquote: Some(PartStyle(style)),
        ..Default::default()
    };
    text_view().markdown("> quoted").styles(styles)
}

#[test]
fn a_quotes_typed_part_style_wins_over_its_theme_color() {
    for typed in [false, true] {
        let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root_with::<
            StyledQuote,
        >(move || QuoteProps { typed })))
        .unwrap();
        app.wait_for("quoted").unwrap();
        assert_eq!(
            app.screen().span_style("text:quoted").unwrap().color,
            Color(0xff00_00ff),
            "typed: {typed}"
        );
    }
}

/// `ParseContext::conversion_id`: one id for every callback of a
/// conversion, another for each conversion.
mod conversion_ids {
    use std::{
        cell::{Cell, RefCell},
        collections::{BTreeMap, HashMap, HashSet},
        rc::Rc,
        sync::{Arc, Mutex},
    };

    use nsh_base::{
        MarkdownExtension, MarkdownPlugin, MarkdownPlugins,
        text_view::{
            Block, ConversionId, CustomNode, Inline, ParseContext, Parser, mdast::Node, text_view,
        },
    };
    use nsh_core::prelude::*;
    use nsh_engine::EngineConfig;
    use nsh_testing::Headless;

    /// The callbacks a plugin saw: the node's source and the conversion.
    type Seen = Arc<Mutex<Vec<(String, ConversionId)>>>;

    /// Notes every node offered; reads a quote's blocks itself, and an
    /// inline code's text with a parser of its own (a conversion inside a
    /// callback).
    struct Note(Seen);

    impl Note {
        fn note(&self, node: &Node, cx: &ParseContext<'_>) {
            let source = cx.node_source(node).unwrap_or_default().to_owned();
            self.0.lock().unwrap().push((source, cx.conversion_id()));
        }
    }

    impl MarkdownPlugin for Note {
        fn name(&self) -> &str {
            "note-conversions"
        }

        fn block(&self, node: &Node, cx: &mut ParseContext<'_>) -> Option<Block> {
            self.note(node, cx);
            let Node::Blockquote(quote) = node else {
                return None;
            };
            let children = cx.blocks(&quote.children);
            Some(Block::Custom(
                CustomNode::new("quote").with_children(children),
            ))
        }

        fn inline(&self, node: &Node, cx: &mut ParseContext<'_>) -> Option<Inline> {
            self.note(node, cx);
            let Node::InlineCode(code) = node else {
                return None;
            };
            let inner = Parser::new()
                .plugin(Note(self.0.clone()))
                .markdown(&code.value);
            Some(Inline::Custom(
                CustomNode::new("nested").with_children(inner.blocks),
            ))
        }
    }

    const SOURCE: &str = "Intro **bold**[^a].\n\n:::note\n\nInside *it*.\n\n:::\n\n> Quoted _text_.\n\n- An item\n\n[^a]: A *footnote*.\n";

    fn parser(seen: &Seen) -> Parser {
        Parser::new()
            .extension(MarkdownExtension::container("note", "note"))
            .plugin(Note(seen.clone()))
    }

    /// The ids of `seen`, each with the sources it saw, in order.
    fn by_id(seen: &Seen) -> BTreeMap<String, Vec<String>> {
        let mut out = BTreeMap::<String, Vec<String>>::new();
        for (source, id) in seen.lock().unwrap().iter() {
            out.entry(format!("{id:?}"))
                .or_default()
                .push(source.clone());
        }
        out
    }

    #[test]
    fn every_callback_of_a_conversion_has_its_id() {
        let seen = Seen::default();
        parser(&seen).markdown(SOURCE);
        let seen = seen.lock().unwrap();
        let first = seen[0].1;
        assert!(seen.iter().all(|(_, id)| *id == first), "{seen:#?}");
        // Inside a container, in a quote's blocks the plugin read, in a
        // footnote.
        for part in ["*it*", "_text_", "*footnote*", "An item"] {
            assert!(seen.iter().any(|(s, _)| s == part), "{part}: {seen:#?}");
        }
    }

    #[test]
    fn each_conversion_has_an_id_of_its_own() {
        let seen = Seen::default();
        let parser = parser(&seen);
        // The same source, at the same address.
        parser.markdown(SOURCE);
        let count = seen.lock().unwrap().len();
        parser.markdown(SOURCE);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2 * count);
        assert_ne!(seen[0].1, seen[count].1);
        assert!(seen[..count].iter().all(|(_, id)| *id == seen[0].1));
        assert!(seen[count..].iter().all(|(_, id)| *id == seen[count].1));
    }

    #[test]
    fn a_conversion_inside_a_callback_has_its_own_id() {
        let seen = Seen::default();
        parser(&seen).markdown("Before `**inner**` after *outer*.");
        let seen = seen.lock().unwrap();
        let outer = seen[0].1;
        // The paragraph and the strong text of the inline code's text.
        let inner: Vec<_> = seen.iter().filter(|(s, _)| s == "**inner**").collect();
        assert_eq!(inner.len(), 2, "{seen:#?}");
        assert_ne!(inner[0].1, outer);
        assert_eq!(inner[0].1, inner[1].1);
        // The outer conversion goes on with its id.
        let after = seen.iter().find(|(s, _)| s == "*outer*").unwrap();
        assert_eq!(after.1, outer);
    }

    #[test]
    fn a_long_text_read_in_parts_is_one_conversion() {
        let seen = Seen::default();
        // Long enough to be read a part at a time; no container or
        // definition, which have it read whole.
        let long = "A paragraph with *emphasis*.\n\n".repeat(4000);
        Parser::new().plugin(Note(seen.clone())).markdown(&long);
        let ids = by_id(&seen);
        assert_eq!(ids.len(), 1);
        let seen = ids.values().next().unwrap();
        assert_eq!(seen.iter().filter(|s| *s == "*emphasis*").count(), 4000);
    }

    /// The plugin of the user docs: abbreviations (`*[HTML]: HyperText
    /// Markup Language` lines anywhere in the text) worked out once per
    /// conversion, consulted for every text node.
    type Terms = Rc<HashMap<String, String>>;

    #[derive(Default)]
    struct Abbreviations {
        last: RefCell<Option<(ConversionId, Terms)>>,
        /// How many times the source was read for them.
        reads: Rc<Cell<usize>>,
    }

    impl Abbreviations {
        fn of(&self, cx: &ParseContext<'_>) -> Terms {
            let mut last = self.last.borrow_mut();
            if let Some((id, terms)) = &*last
                && *id == cx.conversion_id()
            {
                return terms.clone();
            }
            self.reads.set(self.reads.get() + 1);
            let terms: Terms = Rc::new(
                cx.source()
                    .lines()
                    .filter_map(|line| line.strip_prefix("*[")?.split_once("]: "))
                    .map(|(term, title)| (term.to_owned(), title.to_owned()))
                    .collect(),
            );
            *last = Some((cx.conversion_id(), terms.clone()));
            terms
        }
    }

    impl MarkdownPlugin for Abbreviations {
        fn name(&self) -> &str {
            "abbreviations"
        }

        /// The lines that define them are not shown.
        fn block(&self, node: &Node, cx: &mut ParseContext<'_>) -> Option<Block> {
            let source = cx.node_source(node)?;
            (matches!(node, Node::Paragraph(_)) && source.lines().all(|l| l.starts_with("*[")))
                .then(|| Block::Custom(CustomNode::new("abbreviations")))
        }

        /// A text that is an abbreviation is one, with its title.
        fn inline(&self, node: &Node, cx: &mut ParseContext<'_>) -> Option<Inline> {
            let Node::Text(text) = node else {
                return None;
            };
            let terms = self.of(cx);
            let title = terms.get(text.value.trim())?;
            Some(Inline::Custom(
                CustomNode::new("abbr")
                    .with_text(text.value.clone())
                    .with_attribute("title", title.clone()),
            ))
        }
    }

    #[test]
    fn a_plugin_works_out_the_source_once_per_conversion() {
        let plugin = Abbreviations::default();
        let reads = plugin.reads.clone();
        let parser = Parser::new().plugin(plugin);
        let source = "*HTML* and *CSS*, then *HTML* again.\n\n- *CSS*\n- *JS*\n\n*[HTML]: HyperText Markup Language\n*[CSS]: Cascading Style Sheets\n";
        let document = parser.markdown(source);
        assert_eq!(reads.get(), 1);
        let abbrs = format!("{document:?}").matches("\"abbr\"").count();
        assert_eq!(abbrs, 4);
        // The same text again, and another: read again each time, never
        // with what an earlier conversion found.
        parser.markdown(source);
        assert_eq!(reads.get(), 2);
        let other = parser.markdown("*HTML*\n\n*[HTML]: Hypertext\n");
        assert_eq!(reads.get(), 3);
        assert!(format!("{other:?}").contains("Hypertext"));
        assert!(!format!("{other:?}").contains("HyperText Markup"));
    }

    static SHARED: Mutex<Option<Seen>> = Mutex::new(None);

    /// Two views of the same text, given at the same address, sharing a
    /// plugin.
    #[component]
    fn TwoViews() -> impl IntoElement {
        let seen = SHARED.lock().unwrap().clone().unwrap();
        provide_context(MarkdownPlugins::new().with(Note(seen)));
        view()
            .child(text_view().markdown("Shared *text*."))
            .child(text_view().markdown("Shared *text*."))
    }

    #[test]
    fn views_sharing_a_plugin_read_in_conversions_of_their_own() {
        let seen = Seen::default();
        *SHARED.lock().unwrap() = Some(seen.clone());
        let mut app =
            Headless::start(EngineConfig::new(nsh_testing::windowed_root::<TwoViews>())).unwrap();
        app.wait_for("Shared text.").unwrap();
        // One conversion saw one view's nodes only.
        let one = {
            let seen = Seen::default();
            Parser::new()
                .plugin(Note(seen.clone()))
                .markdown("Shared *text*.");
            seen.lock()
                .unwrap()
                .iter()
                .map(|(s, _)| s.clone())
                .collect::<Vec<_>>()
        };
        let ids = by_id(&seen);
        assert!(ids.len() >= 2, "{ids:#?}");
        assert!(ids.values().all(|s| *s == one), "{ids:#?}");
        let distinct: HashSet<_> = ids.keys().collect();
        assert_eq!(distinct.len(), ids.len());
    }
}

/// A paragraph with a link and `items` as its context menu; the presses
/// and choices it reported, on screen.
fn link_menu(items: Option<Vec<TextViewMenuItem>>) -> impl IntoElement {
    let heard = signal(Vec::<String>::new());
    let doc = text_view()
        .markdown("Read [the guide](https://example.com/guide) today.")
        .on_link_press(move |e: &TextViewLinkPressEvent| {
            let line = format!("press {}", e.url);
            heard.update(|h| h.push(line));
        })
        .on_context_menu_select(move |e: &TextViewContextMenuSelectEvent| {
            let line = format!("{} {}", e.id, e.url.as_deref().unwrap_or("-"));
            heard.update(|h| h.push(line));
        });
    let doc = match items {
        Some(items) => doc.context_menu(items),
        None => doc,
    };
    view()
        .child(doc)
        .child(text(move || format!("Heard: {}", heard.get().join(", "))))
}

#[component]
fn DefaultLinkMenu() -> impl IntoElement {
    link_menu(None)
}

#[component]
fn AppLinkMenu() -> impl IntoElement {
    link_menu(Some(vec![
        TextViewMenuItem::new(TextViewMenuItem::OPEN_LINK).with_label("Open in Browser"),
        TextViewMenuItem::new(TextViewMenuItem::COPY_LINK),
        TextViewMenuItem::new("quote").with_label("Quote"),
    ]))
}

#[component]
fn NoLinkMenu() -> impl IntoElement {
    link_menu(Some(Vec::new()))
}

fn labels(app: &Headless) -> Vec<String> {
    app.menu()
        .unwrap_or_default()
        .into_iter()
        .map(|e| e.label)
        .collect()
}

#[test]
fn a_right_click_on_a_link_offers_to_open_or_copy_it() {
    let mut app = desktop::<DefaultLinkMenu>();
    app.wait_for("the guide").unwrap();
    app.right_click("the guide").unwrap();
    assert_eq!(labels(&app), ["Open Link", "Copy Link"]);
    app.choose_menu_item("Copy Link").unwrap();
    app.wait_for("Heard: copyLink https://example.com/guide")
        .unwrap();
    assert_eq!(
        app.screen().clipboard(),
        Some("https://example.com/guide"),
        "the URL was copied"
    );
    // Open does what a press does: the app hears the press.
    app.right_click("the guide").unwrap();
    app.choose_menu_item("Open Link").unwrap();
    app.wait_for(
        "Heard: copyLink https://example.com/guide, press https://example.com/guide, openLink https://example.com/guide",
    )
    .unwrap();
}

#[test]
fn text_outside_links_keeps_the_platforms_menu_by_default() {
    let mut app = desktop::<DefaultLinkMenu>();
    app.wait_for("the guide").unwrap();
    app.right_click("text:Read the guide today.").unwrap();
    assert!(app.menu().is_none(), "no menu of the view's");
}

#[test]
fn the_apps_items_join_the_menu_everywhere_and_report_where() {
    let mut app = desktop::<AppLinkMenu>();
    app.wait_for("the guide").unwrap();
    app.right_click("the guide").unwrap();
    assert_eq!(labels(&app), ["Open in Browser", "Copy Link", "Quote"]);
    app.choose_menu_item("Quote").unwrap();
    app.wait_for("Heard: quote https://example.com/guide")
        .unwrap();
    // Outside the link: the app's item alone, with no URL.
    app.right_click("text:Read the guide today.").unwrap();
    assert_eq!(labels(&app), ["Quote"]);
    app.choose_menu_item("Quote").unwrap();
    app.wait_for("Heard: quote https://example.com/guide, quote -")
        .unwrap();
}

#[test]
fn no_items_leave_a_links_right_click_to_the_platform() {
    let mut app = desktop::<NoLinkMenu>();
    app.wait_for("the guide").unwrap();
    app.right_click("the guide").unwrap();
    assert!(app.menu().is_none());
}

#[component]
fn DynamicLinkMenu() -> impl IntoElement {
    let heard = signal(Vec::<String>::new());
    let outer_hits = signal(0u32);
    let mode = signal(0u8);
    let menu = move || match mode.get() {
        0 => vec![
            TextViewMenuItem::new(TextViewMenuItem::OPEN_LINK).with_label("Open link"),
            TextViewMenuItem::new(TextViewMenuItem::COPY_LINK).with_label("Copy link"),
        ],
        1 => Vec::new(),
        _ => vec![TextViewMenuItem::new(TextViewMenuItem::COPY_LINK)],
    };
    let markdown = concat!(
        "Visit [**bold** and `code` link](https://example.com/nested?a=1&b=2), ",
        "[blank link](<>), and ",
        "[![linked logo](https://example.com/logo.png)](https://example.com/home)."
    );
    let doc = text_view()
        .markdown(markdown)
        .context_menu(menu)
        .on_context_menu_select(move |e: &TextViewContextMenuSelectEvent| {
            let line = format!("{} {}", e.id, e.url.as_deref().unwrap_or("-"));
            heard.update(|h| h.push(line));
        });
    view()
        .child(
            view()
                .on_context_menu(move |_: &ContextMenuEvent| outer_hits.update(|n| *n += 1))
                .child(doc),
        )
        .child(
            view()
                .on_press(move |_: &PressEvent| mode.set(1))
                .child(text("clear menu")),
        )
        .child(
            view()
                .on_press(move |_: &PressEvent| mode.set(2))
                .child(text("restore menu")),
        )
        .child(text(move || {
            format!("Mode: {} Outer: {}", mode.get(), outer_hits.get())
        }))
        .child(text(move || format!("Heard: {}", heard.get().join(", "))))
}

#[test]
fn link_context_menu_handles_nested_formatting_blank_hrefs_linked_images_and_toggle() {
    let mut app = desktop::<DynamicLinkMenu>();
    app.wait_for("bold and code link").unwrap();

    // Right-clicking a link with nested strong/code spans opens the link menu and copies the URL.
    app.right_click("bold and code link").unwrap();
    assert_eq!(labels(&app), ["Open link", "Copy link"]);
    app.choose_menu_item("Copy link").unwrap();
    app.wait_for("Heard: copyLink https://example.com/nested?a=1&b=2")
        .unwrap();
    assert_eq!(
        app.screen().clipboard(),
        Some("https://example.com/nested?a=1&b=2")
    );

    // Empty hrefs must not open a link context menu and must fall through without consuming.
    app.right_click("blank link").unwrap();
    assert!(
        app.menu().is_none(),
        "empty href links must not open a link context menu"
    );
    app.wait_for("Mode: 0 Outer: 1").unwrap();

    // Linked image exposes the link context menu too.
    app.right_click("linked logo").unwrap();
    assert_eq!(labels(&app), ["Open link", "Copy link"]);
    app.choose_menu_item("Copy link").unwrap();
    app.wait_for(
        "Heard: copyLink https://example.com/nested?a=1&b=2, copyLink https://example.com/home",
    )
    .unwrap();
    assert_eq!(app.screen().clipboard(), Some("https://example.com/home"));

    // Clearing contextMenu at runtime detaches link handlers instead of swallowing right-clicks.
    app.press("clear menu").unwrap();
    app.wait_for("Mode: 1 Outer: 1").unwrap();
    app.right_click("bold and code link").unwrap();
    assert!(
        app.menu().is_none(),
        "clearing contextMenu must leave link right-clicks to the platform"
    );
    app.wait_for("Mode: 1 Outer: 2").unwrap();

    // Restoring contextMenu at runtime re-attaches link handlers with the updated items.
    app.press("restore menu").unwrap();
    app.wait_for("Mode: 2 Outer: 2").unwrap();
    app.right_click("bold and code link").unwrap();
    assert_eq!(labels(&app), ["Copy Link"]);
    app.wait_for("Mode: 2 Outer: 2").unwrap();
}

#[component]
fn DeferredMixedList() -> impl IntoElement {
    let markdown = (0..350)
        .map(|i| {
            if i % 7 == 3 {
                format!(
                    "{}. A long entry {i} that wraps past the width of the view, with *emphasis*, **strong** text and `inline code` along the way to a second line",
                    i + 1
                )
            } else {
                format!("{}. Entry **{i}** with *style* and `code`", i + 1)
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    scroll().size_full().test_id("history").child(
        view()
            .flex_col()
            .child(view().h(px(1.0)).test_id("start"))
            .child(text_view().markdown(markdown).selectable(true))
            .child(view().h(px(1.0)).test_id("end")),
    )
}

#[test]
fn a_deferred_run_is_as_tall_as_its_rows() {
    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        DeferredMixedList,
    >()))
    .unwrap();
    app.wait_for("Entry 1 with style and code").unwrap();
    // The distance from above the view to below it, before and after
    // a scroll to the end shows every run.
    let height = |app: &Headless| {
        let screen = app.screen();
        let start = screen.layout("id:start").unwrap().unwrap().bounds;
        let end = screen.layout("id:end").unwrap().unwrap().bounds;
        f32::from(end.origin.y - start.origin.y)
    };
    let deferred = height(&app);
    app.scroll("id:history", px(20000.)).unwrap();
    app.settle();
    assert!(app.shows("340."), "every run is shown");
    let shown = height(&app);
    assert!(
        (deferred - shown).abs() <= 1.0,
        "deferred {deferred}pt, shown {shown}pt"
    );
}

/// Images alone in aligned blocks: a centered `<p>`, a right-aligned one,
/// and a README's `<div align="center">` around Markdown.
#[component]
fn AlignedImages() -> impl IntoElement {
    view().w(px(300.0)).child(text_view().markdown(concat!(
        "<p align=\"center\"><img src=\"https://example.com/a.png\" alt=\"Middle\" width=\"40\" height=\"10\"></p>\n\n",
        "<p align=\"right\"><img src=\"https://example.com/b.png\" alt=\"End\" width=\"40\" height=\"10\"></p>\n\n",
        "<div align=\"center\">\n\n# Title\n\n<img src=\"https://example.com/c.png\" alt=\"Logo\" width=\"40\" height=\"10\">\n\n</div>\n\n",
        "<p><img src=\"https://example.com/d.png\" alt=\"Start\" width=\"40\" height=\"10\"></p>\n",
    )))
}

#[test]
fn images_line_up_as_their_block_aligns() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<AlignedImages>(),
    ))
    .unwrap();
    app.wait_for("label:Start").unwrap();
    let x = |selector: &str| {
        let id = app.screen().id(selector).unwrap();
        let nodes = app.screen().layout_nodes();
        nodes.iter().find(|n| n.id == id).unwrap().bounds
    };
    let start = x("label:Start");
    let middle = x("label:Middle");
    let end = x("label:End");
    let logo = x("label:Logo");
    assert_eq!(start.origin.x, px(0.0), "{start:?}");
    let center = |b: Bounds<Points>| b.origin.x + b.size.width / 2.0;
    assert!((center(middle) - px(150.0)).abs() < px(1.0), "{middle:?}");
    assert!((center(logo) - px(150.0)).abs() < px(1.0), "{logo:?}");
    assert!(
        (end.origin.x + end.size.width - px(300.0)).abs() < px(1.0),
        "{end:?}"
    );
}

#[component]
fn TextViewDragging() -> impl IntoElement {
    let log = signal(String::new());
    view()
        .flex_1()
        .items_start()
        .child(
            text_view()
                .selectable(true)
                .markdown("Hello dragging world")
                .on_selection_change(move |e: &nsh_base::TextViewSelectionEvent| {
                    log.update(|s| {
                        if !s.is_empty() {
                            s.push(';');
                        }
                        s.push_str(&format!("{}:{}", e.text, e.dragging));
                    });
                }),
        )
        .child(text(move || format!("Log {}", log.get())))
}

#[test]
fn text_view_selection_change_forwards_dragging_state() {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<TextViewDragging>());
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Hello dragging world").unwrap();
    app.drag(
        "Hello dragging world",
        point(px(50.0), px(0.0)),
        DragOptions::default(),
    )
    .unwrap();
    let line = app
        .screen()
        .texts()
        .into_iter()
        .find(|t| t.starts_with("Log "))
        .expect("log text")
        .trim_start_matches("Log ")
        .to_string();
    let events: Vec<(&str, bool)> = line
        .split(';')
        .filter(|s| !s.is_empty())
        .map(|item| {
            let (t, d) = item.rsplit_once(':').unwrap();
            (t, d == "true")
        })
        .collect();
    assert!(
        events.iter().any(|(t, d)| !t.is_empty() && *d),
        "expected TextView dragging=true mid-drag, got {events:?}"
    );
    let &(final_text, final_dragging) = events.last().expect("final event");
    assert!(!final_text.is_empty(), "got {events:?}");
    assert!(
        !final_dragging,
        "expected dragging=false after release, got {events:?}"
    );
}

/// Tasks of every combination of states, nested two deep under checked
/// and unchecked parents.
#[component]
fn NestedTasks() -> impl IntoElement {
    text_view().markdown(
        "- [x] Done parent\n  - [ ] Open child\n    - [x] Done grandchild\n      - [ ] Open great\n  - [x] Done child\n  - Plain child\n- [ ] Open parent\n  - [x] Done under open\n  - [ ] Open under open",
    )
}

#[test]
fn a_checked_tasks_style_stays_on_its_own_text() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<NestedTasks>(),
    ))
    .unwrap();
    app.wait_for("Open under open").unwrap();
    let style = |text: &str| app.screen().span_style(&format!("text:{text}")).unwrap();
    let open = style("Open parent");
    let done = style("Done parent");
    assert!(done.decoration.line_through);
    assert!(!open.decoration.line_through);
    assert_ne!(done.color, open.color);
    for text in ["Open child", "Open great", "Plain child", "Open under open"] {
        let s = style(text);
        assert!(!s.decoration.line_through, "{text} is struck through");
        assert_eq!(s.color, open.color, "{text} is muted");
    }
    for text in ["Done grandchild", "Done child", "Done under open"] {
        let s = style(text);
        assert!(s.decoration.line_through, "{text} is not struck through");
        assert_eq!(s.color, done.color, "{text} is not muted");
    }
}

mod narrow_updates {
    //! A streamed reply leaves its footnotes as they were made, and a plain
    //! `selectedText` is the selection the platform reported, read without
    //! the document.

    use std::{
        cell::Cell,
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };

    use nsh_base::{
        MarkdownOptions, TextSelectionFormat, TextSelectionOptions, TextView, TextViewApi,
        TextViewSelectionEvent, text_view,
    };
    use nsh_core::{
        ApproxTextEngine, Core, EventKind, EventPayload, MountItem, ROOT_ID, Size,
        platform::{Idiom, Os},
        prelude::*,
    };
    use nsh_engine::EngineConfig;
    use nsh_testing::{DragOptions, Headless};

    thread_local! {
        /// How many times the footnote's image was made.
        static NOTE_RENDERS: Cell<usize> = const { Cell::new(0) };
    }

    /// The average time of a plain `selectedText` call and the text it
    /// gave, measured by [`LargeSelectable`] on the engine's thread.
    static PLAIN_CALL: Mutex<Option<(Duration, String)>> = Mutex::new(None);

    /// A reply whose last paragraph grows by a word with each press, with
    /// a footnote whose image counts the times it is made.
    #[component]
    fn StreamedWithNote() -> impl IntoElement {
        let words = signal(0usize);
        view()
            .flex_1()
            .on_press(move || words.update(|n| *n += 1))
            .child(
                text_view()
                    .markdown(move || {
                        let mut md = String::from(
                            "[^n]: The note ![pic](https://example.com/n.png)\n\nIntro[^n] and",
                        );
                        for _ in 0..words.get() {
                            md.push_str(" word");
                        }
                        Some(SharedString::from(md))
                    })
                    .options(MarkdownOptions {
                        streaming: true,
                        ..MarkdownOptions::default()
                    })
                    .render_image(
                        |InContext(image, _): &InContext<
                            nsh_base::text_view::Image,
                            nsh_base::TextViewImageContext,
                        >| {
                            NOTE_RENDERS.set(NOTE_RENDERS.get() + 1);
                            view()
                                .test_id(&format!("image:{}", image.alt))
                                .w(px(10.0))
                                .h(px(10.0))
                        },
                    ),
            )
    }

    /// Tokens appended to the body leave the footnotes alone: the view's
    /// footnotes depend on the footnotes and the task count, not on every
    /// block of the document.
    #[test]
    fn footnotes_are_not_made_again_for_tokens_outside_them() {
        NOTE_RENDERS.set(0);
        let mut core = Core::new(ApproxTextEngine, Size::new(px(390.0), px(844.0)));
        core.mount_root(&nsh_testing::windowed_root_with::<StreamedWithNote>(|| ()));
        let batch = core.commit().expect("the first frame");
        let host = batch
            .items
            .iter()
            .find_map(|i| match i {
                MountItem::Insert {
                    parent: ROOT_ID,
                    child,
                    ..
                } => Some(*child),
                _ => None,
            })
            .expect("the root's host");
        let first = NOTE_RENDERS.get();
        assert!(first >= 1, "the footnote's image was not made");
        for _ in 0..8 {
            assert!(core.component_event(host, EventKind::Press, &EventPayload::None));
            core.commit();
        }
        assert_eq!(
            NOTE_RENDERS.get(),
            first,
            "the footnotes were made again for tokens outside them"
        );
    }

    /// A selectable view reporting, at each selection, whether its plain
    /// `selectedText` (the default format and `plain` given) is the text
    /// the event carries.
    #[component]
    fn PlainSelection() -> impl IntoElement {
        let doc_ref = component_ref::<TextView>();
        let log = signal(String::new());
        view()
            .flex_1()
            .items_start()
            .child(
                text_view()
                    .component_ref(&doc_ref)
                    .selectable(true)
                    .markdown("# Title\n\nQuote **this** part, with a [link](https://x.y).")
                    .on_selection_change(move |e: &TextViewSelectionEvent| {
                        let (default, plain) = doc_ref
                            .api::<TextViewApi>()
                            .map(|r| {
                                (
                                    r.selected_text(None),
                                    r.selected_text(Some(TextSelectionOptions::format(
                                        TextSelectionFormat::Plain,
                                    ))),
                                )
                            })
                            .unwrap_or_default();
                        let same = default == e.text.as_str() && plain == e.text.as_str();
                        log.set(format!("{}|{same}", e.text));
                    }),
            )
            .child(text(move || format!("Plain {}", log.get())))
    }

    #[test]
    fn plain_selected_text_is_the_reported_selection() {
        let mut config = EngineConfig::new(nsh_testing::windowed_root::<PlainSelection>());
        config.environment.os = Os::MacOs;
        config.environment.idiom = Idiom::Desktop;
        let mut app = Headless::start(config).unwrap();
        app.wait_for("Title").unwrap();
        app.drag("Title", point(px(120.0), px(40.0)), DragOptions::default())
            .unwrap();
        let line = app
            .screen()
            .texts()
            .into_iter()
            .find_map(|t| t.strip_prefix("Plain "))
            .expect("the log")
            .to_owned();
        let (selected, same) = line.rsplit_once('|').expect("a selection was reported");
        assert!(!selected.is_empty(), "nothing was selected: {line:?}");
        assert_eq!(same, "true", "selectedText differs from {selected:?}");
    }

    /// The code [`StreamedCode`] has when it is `count` lines long. Line 41
    /// is blank, which the 40 a text holds end before.
    fn streamed_lines(count: usize) -> String {
        (0..count)
            .map(|n| match n {
                40 => "\n".to_owned(),
                _ => format!("line {n} of it\n"),
            })
            .collect()
    }

    /// What is selected in [`StreamedCode`], and the lock of the tests that
    /// read it.
    static HELD: Mutex<String> = Mutex::new(String::new());
    static HELD_TEST: Mutex<()> = Mutex::new(());
    /// The lines it has at first, and its language.
    static START: Mutex<(usize, &str)> = Mutex::new((0, ""));

    fn held() -> String {
        HELD.lock().unwrap().clone()
    }

    /// A selectable code block being streamed.
    #[component]
    fn StreamedCode() -> impl IntoElement {
        let (start, language) = *START.lock().unwrap();
        let lines = signal(start);
        let streaming = signal(true);
        scroll()
            .items_start()
            .child(text("Grow").on_press(move || lines.update(|n| *n += 10)))
            .child(text("End").on_press(move || streaming.set(false)))
            .child(
                text_view()
                    .selectable(true)
                    .markdown(move || {
                        let code = match lines.get() {
                            0 => String::new(),
                            n => format!("```{language}\n{}", streamed_lines(n)),
                        };
                        Some(SharedString::from(code))
                    })
                    .options(move || nsh_base::MarkdownOptions {
                        streaming: streaming.get(),
                        ..Default::default()
                    })
                    .on_selection_change(|e: &TextViewSelectionEvent| {
                        *HELD.lock().unwrap() = e.text.to_string();
                    }),
            )
    }

    /// The texts of a streamed code block share a selection: what it holds
    /// across them is the code as written, and it stays while lines come.
    #[test]
    fn a_selection_runs_across_the_texts_of_streamed_code() {
        for language in ["", "rust"] {
            selects_across_streamed_code(language);
        }
    }

    fn selects_across_streamed_code(language: &'static str) {
        let _serial = HELD_TEST.lock().unwrap();
        *START.lock().unwrap() = (95, language);
        let mut config = EngineConfig::new(nsh_testing::windowed_root::<StreamedCode>());
        config.environment.os = Os::MacOs;
        config.environment.idiom = Idiom::Desktop;
        config.viewport = nsh_core::Size::new(px(800.0), px(4000.0));
        let mut app = Headless::start(config).unwrap();
        app.wait_for("Grow").unwrap();
        let texts: Vec<String> = app
            .screen()
            .texts()
            .into_iter()
            .filter(|t| t.starts_with("line "))
            .map(str::to_owned)
            .collect();
        assert_eq!(texts.len(), 3, "{texts:?}");
        assert_eq!(texts.join("\n").trim_end(), streamed_lines(95).trim_end());

        // From the middle of the first text to the middle of the last.
        app.drag(
            &texts[0],
            point(px(0.0), px(1400.0)),
            DragOptions::default(),
        )
        .unwrap();
        let selected = held();
        let code = streamed_lines(95);
        assert!(code.contains(&selected), "not as written: {selected:?}");
        assert!(
            selected.contains("line 39 of it\n\nline 41 of it\nline 42 of it\n")
                && selected.contains("line 81 of it\nline 82 of it\n"),
            "{selected:?}"
        );
        // The text it ends in grows, and ones after it come.
        for _ in 0..4 {
            app.press("Grow").unwrap();
            assert_eq!(held(), selected);
        }
        // The stream ends: nothing of it is made again in one text.
        let shown = |app: &Headless| {
            let screen = app.screen();
            let texts = screen
                .texts()
                .into_iter()
                .filter(|t| t.starts_with("line "));
            texts.map(str::to_owned).collect::<Vec<_>>()
        };
        let streamed = shown(&app);
        assert_eq!(streamed.len(), 4);
        app.press("End").unwrap();
        assert_eq!(shown(&app), streamed);
        assert_eq!(held(), selected);
    }

    /// The texts of an area as a platform lists them.
    struct Listed(Vec<(String, Bounds<Points>, Option<u32>)>);

    impl nsh_core::selection::SelectionTexts for Listed {
        fn len(&self) -> usize {
            self.0.len()
        }

        fn content(&self, i: usize) -> &str {
            &self.0[i].0
        }

        fn frame(&self, i: usize) -> Bounds<Points> {
            self.0[i].1
        }

        fn offset_at(&self, _: usize, _: Point<Points>) -> u32 {
            0
        }

        fn document_line(&self, i: usize) -> Option<u32> {
            self.0[i].2
        }
    }

    /// A triple click on streamed code selects all of it, whichever of its
    /// texts it is on.
    #[test]
    fn a_triple_click_selects_all_of_the_streamed_code() {
        let _serial = HELD_TEST.lock().unwrap();
        for language in ["", "rust"] {
            *START.lock().unwrap() = (0, language);
            let mut config = EngineConfig::new(nsh_testing::windowed_root::<StreamedCode>());
            config.viewport = Size::new(px(800.0), px(4000.0));
            let lines = Arc::new(Mutex::new(std::collections::HashMap::new()));
            let named = lines.clone();
            let mut app = Headless::start(config).unwrap();
            app.observe(move |_, batch| {
                for item in &batch.items {
                    if let MountItem::ViewProps { id, props } = item {
                        named.lock().unwrap().insert(*id, props.document_line);
                    }
                }
            });
            app.wait_for("Grow").unwrap();
            for _ in 0..10 {
                app.press("Grow").unwrap();
            }
            let screen = app.screen();
            let nodes = screen.layout_nodes().into_iter();
            let texts = Listed(
                nodes
                    .filter_map(|node| {
                        let shown = node.text?;
                        let text = shown.text.text.to_string();
                        let line = lines.lock().unwrap().get(&node.id).copied().flatten();
                        text.starts_with("line ")
                            .then_some((text, shown.content, line))
                    })
                    .collect(),
            );
            assert_eq!(texts.0.len(), 3, "{language}");
            for (_, frame, _) in &texts.0 {
                let mut model = nsh_core::selection::SelectionModel::new();
                model.press(&texts, frame.center(), 3, false);
                assert_eq!(
                    model.text(&texts).trim_end(),
                    streamed_lines(100).trim_end(),
                    "{language}"
                );
            }
        }
    }

    /// Every line of a code block far past what shows is there to copy.
    #[test]
    fn all_of_a_long_streamed_code_block_is_selected() {
        let _serial = HELD_TEST.lock().unwrap();
        *START.lock().unwrap() = (3000, "");
        let mut config = EngineConfig::new(nsh_testing::windowed_root::<StreamedCode>());
        config.environment.os = Os::MacOs;
        config.environment.idiom = Idiom::Desktop;
        let mut app = Headless::start(config).unwrap();
        app.wait_for("Grow").unwrap();
        let first = streamed_lines(42);
        app.drag(
            first.trim_end(),
            point(px(0.0), px(60.0)),
            DragOptions::default(),
        )
        .unwrap();
        app.press_key("mod+a").unwrap();
        assert_eq!(held().lines().count(), 3000);
        assert_eq!(held().trim_end(), streamed_lines(3000).trim_end());
    }

    /// A long selectable document whose first selection times plain
    /// `selectedText` calls ([`PLAIN_CALL`]).
    #[component]
    fn LargeSelectable() -> impl IntoElement {
        let doc_ref = component_ref::<TextView>();
        let mut md = String::from("# Title\n\n");
        for n in 0..4000 {
            md.push_str(&format!(
                "Paragraph {n} with **bold**, `code` and a [link](https://example.com/{n}).\n\n"
            ));
        }
        let md = SharedString::from(md);
        view().flex_1().items_start().child(
            text_view()
                .component_ref(&doc_ref)
                .selectable(true)
                .markdown(move || Some(md.clone()))
                .on_selection_change(move |e: &TextViewSelectionEvent| {
                    if e.text.is_empty() || PLAIN_CALL.lock().unwrap().is_some() {
                        return;
                    }
                    let Some(api) = doc_ref.api::<TextViewApi>() else {
                        return;
                    };
                    const CALLS: u32 = 10_000;
                    let start = Instant::now();
                    let mut text = String::new();
                    for _ in 0..CALLS {
                        text = std::hint::black_box(api.selected_text(None));
                    }
                    *PLAIN_CALL.lock().unwrap() = Some((start.elapsed() / CALLS, text));
                }),
        )
    }

    /// `cargo test --release -p nsh-base --test base bench_plain_selected_text
    /// -- --ignored --nocapture`: a plain `selectedText` of a 4000-block
    /// document costs a copy of the selection, not of the document.
    #[test]
    #[ignore]
    fn bench_plain_selected_text() {
        *PLAIN_CALL.lock().unwrap() = None;
        let mut config = EngineConfig::new(nsh_testing::windowed_root::<LargeSelectable>());
        config.environment.os = Os::MacOs;
        config.environment.idiom = Idiom::Desktop;
        let mut app = Headless::start(config).unwrap();
        app.wait_for("Title").unwrap();
        app.drag("Title", point(px(200.0), px(60.0)), DragOptions::default())
            .unwrap();
        let (per_call, text) = PLAIN_CALL
            .lock()
            .unwrap()
            .clone()
            .expect("a selection was reported");
        println!(
            "plain selectedText of a 4000-block document: {:.3} µs per call ({} bytes selected)",
            per_call.as_secs_f64() * 1e6,
            text.len()
        );
    }
}

#[test]
fn inline_custom_render_flattens_text_spans_and_keeps_view_attachments() {
    use nsh_base::text_view::{Block, CustomNode, Document, Inline};

    #[component]
    fn CustomInlineHost() -> impl IntoElement {
        let doc = Document::new(vec![Block::paragraph(vec![
            Inline::text("Start "),
            Inline::Strong {
                content: vec![Inline::Custom(
                    CustomNode::new("seg").with_content(vec![Inline::text("bold-seg")]),
                )],
            },
            Inline::text(" and "),
            Inline::Custom(CustomNode::new("chip").with_text("badge")),
        ])]);
        text_view()
            .document(doc)
            .render_custom(|node: &CustomNode| {
                if node.name == "chip" {
                    view()
                        .test_id("custom-chip")
                        .w(px(40.0))
                        .h(px(16.0))
                        .child(text(node.text.clone()))
                        .into_element()
                } else {
                    let label = match node.content.first() {
                        Some(Inline::Text { text }) => text.clone(),
                        _ => node.text.clone(),
                    };
                    text(label)
                        .test_id("custom-inline-span")
                        .bg(Color::rgba(0x11, 0x22, 0x33, 0xff))
                        .into_element()
                }
            })
    }

    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        CustomInlineHost,
    >()))
    .unwrap();
    app.wait_for("badge").unwrap();
    let span = app.screen().span_style("id:custom-inline-span").unwrap();
    assert_eq!(span.font_weight, 600);
    assert!(span.background.is_some());
    assert!(
        app.screen()
            .view_style("id:custom-inline-span")
            .unwrap()
            .is_none()
    );
    assert!(app.screen().matches("id:custom-chip").unwrap());
    assert!(app.screen().view_style("id:custom-chip").unwrap().is_some());
}

#[test]
fn a_list_marker_sits_in_the_indent_on_the_leading_side_of_a_local_rtl_layout() {
    #[derive(Clone, PartialEq, Props)]
    struct DirectionProps {
        rtl: bool,
    }
    #[component]
    fn DirectedList(props: DirectionProps) -> impl IntoElement {
        view()
            // Room on both sides, so a marker on the wrong side stays on screen.
            .px(px(64.0))
            .w(px(320.0))
            .direction(if props.rtl {
                LayoutDirection::Rtl
            } else {
                LayoutDirection::Ltr
            })
            .child(text_view().markdown("- Point one\n\n1. Step one"))
    }
    for rtl in [false, true] {
        let mut config =
            EngineConfig::new(nsh_testing::windowed_root_with::<DirectedList>(move || {
                DirectionProps { rtl }
            }));
        config.environment.os = Os::MacOs;
        // The root lays out left to right: only the list's container is RTL.
        config.environment.rtl = false;
        let mut app = Headless::start(config).unwrap();
        app.wait_for("text:Step one").unwrap();
        let bounds = |app: &mut Headless, selector: &str| {
            app.screen().layout(selector).unwrap().unwrap().bounds
        };
        for (marker, item) in [("text:•", "text:Point one"), ("text:1.", "text:Step one")] {
            let marker = bounds(&mut app, marker);
            let item = bounds(&mut app, item);
            if rtl {
                assert!(
                    marker.left() >= item.right(),
                    "RTL marker {marker:?} must be after the item's text {item:?}"
                );
            } else {
                assert!(
                    marker.right() <= item.left(),
                    "LTR marker {marker:?} must be before the item's text {item:?}"
                );
            }
        }
    }
}

#[test]
fn a_table_at_its_column_floor_sum_does_not_overflow_its_inner_scroll_view() {
    use std::collections::HashMap;

    use nsh_base::text_view::MarkdownOptions;
    use nsh_core::NodeId;

    // 9 columns whose estimated floors are [6.2, 7.2, 5.0 * 6, 4.0] = 47.4 rem.
    const FLOOR_REMS: f32 = 47.4;
    const TABLE_MD: &str = "\
| 代码 | 名称 | 最新价 | 涨跌幅 | 买一价 | 买一量 | 卖一价 | 卖一量 | 点差 |
|---|---|---|---|---|---|---|---|---|
| 700.HK | 腾讯控股 | 512.4 | +1.2% | 512.2 | 1,200 | 512.4 | 900 | 0.2 |
| 9988.HK | 阿里巴巴-W | 88.6 | -0.4% | 88.5 | 8,000 | 88.6 | 6,500 | 0.1 |";

    #[derive(Clone, PartialEq, Props)]
    struct TableHostProps {
        width: f32,
        streaming: bool,
    }

    #[component]
    fn TableHost(props: TableHostProps) -> impl IntoElement {
        view()
            .w(px(props.width))
            .child(text_view().markdown(TABLE_MD).options(MarkdownOptions {
                streaming: props.streaming,
                ..Default::default()
            }))
    }

    // Check both settled and streaming tables at exact floor-sum width (with
    // both integer and fractional DPRs, where 1 pt left borders snap to device
    // pixels) and narrower than the floor sum (where the inner scroll view must
    // still overflow to scroll horizontally).
    for (streaming, dpr) in [(false, 1.0_f32), (false, 2.625), (true, 2.625)] {
        let mut config =
            EngineConfig::new(nsh_testing::windowed_root_with::<TableHost>(move || {
                TableHostProps {
                    width: FLOOR_REMS * 16.0,
                    streaming,
                }
            }));
        config.environment.pixel_ratio = dpr;
        let frames = Arc::new(Mutex::new(HashMap::<NodeId, Bounds<Points>>::new()));
        let contents = Arc::new(Mutex::new(HashMap::<NodeId, Size<Points>>::new()));
        let mut app = Headless::start(config).unwrap();
        let (frames_in, contents_in) = (frames.clone(), contents.clone());
        app.observe(move |_, batch| {
            for item in &batch.items {
                match item {
                    MountItem::Frame { id, frame } => {
                        frames_in.lock().unwrap().insert(*id, *frame);
                    }
                    MountItem::ScrollContent { id, size } => {
                        contents_in.lock().unwrap().insert(*id, *size);
                    }
                    _ => {}
                }
            }
        });
        app.first_render().unwrap();
        app.wait_for("text:700.HK").unwrap();
        let frames = frames.lock().unwrap();
        let contents = contents.lock().unwrap();
        let (&scroll_id, &content) = contents
            .iter()
            .find(|(_, size)| size.width.0 > 500.0)
            .expect("table scroll view mounts a content size");
        let frame = frames[&scroll_id];
        assert!(
            content.width.0 <= frame.size.width.0 + 0.01,
            "streaming={streaming} dpr={dpr}: inner table scroll overflowed its floor-sum viewport: content={} frame={}",
            content.width.0,
            frame.size.width.0
        );
    }

    // Narrower than the floor sum: the table still overflows to scroll horizontally.
    let config = EngineConfig::new(nsh_testing::windowed_root_with::<TableHost>(|| {
        TableHostProps {
            width: 380.0,
            streaming: false,
        }
    }));
    let frames = Arc::new(Mutex::new(HashMap::<NodeId, Bounds<Points>>::new()));
    let contents = Arc::new(Mutex::new(HashMap::<NodeId, Size<Points>>::new()));
    let mut app = Headless::start(config).unwrap();
    let (frames_in, contents_in) = (frames.clone(), contents.clone());
    app.observe(move |_, batch| {
        for item in &batch.items {
            match item {
                MountItem::Frame { id, frame } => {
                    frames_in.lock().unwrap().insert(*id, *frame);
                }
                MountItem::ScrollContent { id, size } => {
                    contents_in.lock().unwrap().insert(*id, *size);
                }
                _ => {}
            }
        }
    });
    app.first_render().unwrap();
    app.wait_for("text:700.HK").unwrap();
    let frames = frames.lock().unwrap();
    let contents = contents.lock().unwrap();
    let (&scroll_id, &content) = contents
        .iter()
        .find(|(_, size)| size.width.0 > 500.0)
        .expect("narrow table scroll view mounts a content size");
    let frame = frames[&scroll_id];
    assert!(
        content.width.0 >= FLOOR_REMS * 16.0 - 1.0 && content.width.0 > frame.size.width.0 + 100.0,
        "narrow table must still overflow to scroll: content={} frame={}",
        content.width.0,
        frame.size.width.0
    );
}

#[test]
fn ordered_list_indent_expands_for_multi_digit_markers() {
    const MD: &str = "Heading anchor\n\n- Bullet item\n\n### One\n1. Single digit\n\n### Two\n12. Twelve item\n13. Thirteen item\n\n### Three\n100. Hundred item\n\n### Four\n1000. Thousand item";

    #[component]
    fn MultiDigitLists() -> impl IntoElement {
        view()
            .overflow_hidden()
            .w(px(360.0))
            .h(px(600.0))
            .child(text_view().markdown(MD))
    }

    let mut config = EngineConfig::new(nsh_testing::windowed_root::<MultiDigitLists>());
    config.environment.os = Os::MacOs;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("text:Thousand item").unwrap();

    let bounds =
        |app: &mut Headless, selector: &str| app.screen().layout(selector).unwrap().unwrap().bounds;
    let origin_x = bounds(&mut app, "text:Heading anchor").left().0;
    let bullet_x = bounds(&mut app, "text:Bullet item").left().0 - origin_x;
    let one_x = bounds(&mut app, "text:Single digit").left().0 - origin_x;
    let twelve_x = bounds(&mut app, "text:Twelve item").left().0 - origin_x;
    let thirteen_x = bounds(&mut app, "text:Thirteen item").left().0 - origin_x;
    let hundred_x = bounds(&mut app, "text:Hundred item").left().0 - origin_x;
    let thousand_x = bounds(&mut app, "text:Thousand item").left().0 - origin_x;

    assert!((bullet_x - 21.0).abs() <= 1.0, "bullet indent: {bullet_x}");
    assert!((one_x - 21.0).abs() <= 1.0, "1-digit indent: {one_x}");
    assert!((twelve_x - 31.5).abs() <= 1.0, "2-digit indent: {twelve_x}");
    assert!(
        (thirteen_x - twelve_x).abs() <= 0.5,
        "items in same list stay aligned: {twelve_x} vs {thirteen_x}"
    );
    assert!(
        (hundred_x - 42.0).abs() <= 1.0,
        "3-digit indent: {hundred_x}"
    );
    assert!(
        (thousand_x - 52.5).abs() <= 1.0,
        "4-digit indent: {thousand_x}"
    );

    let marker_1000 = bounds(&mut app, "text:1000.");
    assert!(
        marker_1000.size.width.0 >= 52.0,
        "4-digit marker box widens to avoid wrapping: {marker_1000:?}"
    );
}

#[test]
fn an_empty_list_item_holds_a_line_for_its_marker() {
    #[component]
    fn EmptyMiddleItem() -> impl IntoElement {
        view()
            .overflow_hidden()
            .w(px(360.0))
            .h(px(600.0))
            .child(text_view().markdown("1. one\n2.\n3. three"))
    }

    let mut config = EngineConfig::new(nsh_testing::windowed_root::<EmptyMiddleItem>());
    config.environment.os = Os::MacOs;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("text:three").unwrap();

    let bounds =
        |app: &mut Headless, selector: &str| app.screen().layout(selector).unwrap().unwrap().bounds;
    let marker_y = |app: &mut Headless, selector: &str| f32::from(bounds(app, selector).origin.y);
    let one_y = marker_y(&mut app, "text:1.");
    let two_y = marker_y(&mut app, "text:2.");
    let three_y = marker_y(&mut app, "text:3.");

    assert!(
        two_y - one_y >= 25.0,
        "2. sits a line under 1.: {two_y} - {one_y}"
    );
    // The empty item holds its marker's line: before the fix it was 0
    // tall and "3." started over its marker, one items' gap below it.
    assert!(
        three_y - two_y >= 25.0,
        "3. starts a line under the empty item's marker: {three_y} - {two_y}"
    );
}

/// Items in the app's own smaller text are as high as its lines, the empty
/// one too.
#[test]
fn an_empty_list_item_is_as_high_as_the_apps_text() {
    #[component]
    fn SmallList() -> impl IntoElement {
        text_view()
            .classes(TextViewClasses {
                root: Some("text-[12px] leading-[18px]".into()),
                ..Default::default()
            })
            .markdown("1. one\n2. two\n3.\n4. four")
    }

    let mut app =
        Headless::start(EngineConfig::new(nsh_testing::windowed_root::<SmallList>())).unwrap();
    app.wait_for("text:four").unwrap();
    let screen = app.screen();
    let ys = ["text:1.", "text:2.", "text:3.", "text:4."]
        .map(|marker| f32::from(screen.layout(marker).unwrap().unwrap().bounds.origin.y));
    let steps = [ys[1] - ys[0], ys[2] - ys[1], ys[3] - ys[2]];
    assert!(steps[0] < 23.0, "{steps:?}");
    // Lines are whole pixels.
    assert!(
        steps.iter().all(|step| (step - steps[0]).abs() <= 1.0),
        "{steps:?}"
    );
}

/// The streaming caret of an empty last item is on the marker's line, so the
/// list keeps its height when the item's text arrives.
#[test]
fn the_caret_of_an_empty_last_item_is_on_its_line() {
    #[component]
    fn StreamedItem() -> impl IntoElement {
        let source = signal("1. one\n2.");
        view()
            .child(
                text_view()
                    .test_id("reply")
                    .markdown(move || Some(SharedString::from(source.get())))
                    .streaming_caret(view().test_id("caret").size(px(8.0))),
            )
            .child(
                view()
                    .test_id("more")
                    .size(px(20.0))
                    .on_press(move || source.set("1. one\n2. two")),
            )
    }

    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<StreamedItem>(),
    ))
    .unwrap();
    app.wait_for("id:caret").unwrap();
    let bounds =
        |app: &Headless, selector: &str| app.screen().layout(selector).unwrap().unwrap().bounds;
    let (caret, marker) = (bounds(&app, "id:caret"), bounds(&app, "text:2."));
    assert!(
        caret.origin.y >= marker.origin.y && caret.bottom() <= marker.bottom(),
        "{caret:?} {marker:?}"
    );
    let height = bounds(&app, "id:reply").size.height;
    app.press("id:more").unwrap();
    app.wait_for("text:/two/").unwrap();
    assert_eq!(bounds(&app, "id:reply").size.height, height, "no jump");
}

#[test]
fn streaming_ordered_list_widens_indent_when_crossing_ten_items() {
    use nsh_base::text_view::MarkdownOptions;

    #[component]
    fn StreamingOrderedList() -> impl IntoElement {
        let md = signal(SharedString::from(
            "Anchor\n\n1. Alpha\n2. Bravo\n3. Charlie\n4. Delta\n5. Echo\n6. Foxtrot\n7. Golf\n8. Hotel\n9. India",
        ));
        view().flex_col().w(px(360.0)).h(px(600.0)).children([
            view()
                .test_id("grow-list")
                .on_press(move || {
                    md.set(SharedString::from(
                        "Anchor\n\n1. Alpha\n2. Bravo\n3. Charlie\n4. Delta\n5. Echo\n6. Foxtrot\n7. Golf\n8. Hotel\n9. India\n10. Juliet\n11. Kilo",
                    ));
                })
                .child(text("grow"))
                .into_element(),
            view()
                .overflow_hidden()
                .flex_1()
                .child(
                    text_view()
                        .markdown(move || Some(md.get()))
                        .options(MarkdownOptions {
                            streaming: true,
                            ..Default::default()
                        }),
                )
                .into_element(),
        ])
    }

    let mut config = EngineConfig::new(nsh_testing::windowed_root::<StreamingOrderedList>());
    config.environment.os = Os::MacOs;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("text:India").unwrap();

    let bounds =
        |app: &mut Headless, selector: &str| app.screen().layout(selector).unwrap().unwrap().bounds;
    let origin_x = bounds(&mut app, "text:Anchor").left().0;
    let alpha_before = bounds(&mut app, "text:Alpha").left().0 - origin_x;
    assert!(
        (alpha_before - 21.0).abs() <= 1.0,
        "9-item streaming list keeps 1-digit indent: {alpha_before}"
    );

    app.press("id:grow-list").unwrap();
    app.wait_for("text:Kilo").unwrap();

    let alpha_after = bounds(&mut app, "text:Alpha").left().0 - origin_x;
    let juliet = bounds(&mut app, "text:Juliet").left().0 - origin_x;
    assert!(
        (alpha_after - 31.5).abs() <= 1.0,
        "earlier cached item widens reactively to 2-digit indent: {alpha_after}"
    );
    assert!(
        (juliet - 31.5).abs() <= 1.0,
        "10th item uses 2-digit indent: {juliet}"
    );
    assert!(
        (alpha_after - juliet).abs() <= 0.5,
        "all items stay aligned after streaming past 9: {alpha_after} vs {juliet}"
    );
}

#[cfg(feature = "math")]
#[test]
fn formulas_scale_with_their_surrounding_text_and_part_styles() {
    fn formula_size(app: &mut Headless, selector: &str) -> Size<Points> {
        app.screen().layout(selector).unwrap().unwrap().bounds.size
    }

    fn assert_ratio(actual: Size<Points>, base: Size<Points>, ratio: f32, context: &str) {
        // Layout rounds each frame to whole points independently, so the
        // rounded measurement can differ from `base * ratio` by up to
        // `0.5 + 0.5 * ratio` points on each axis.
        let tol = 0.5 + 0.5 * ratio + 0.05;
        let dw = (actual.width.0 - base.width.0 * ratio).abs();
        let dh = (actual.height.0 - base.height.0 * ratio).abs();
        assert!(
            dw <= tol && dh <= tol,
            "{context}: expected ratio {ratio:.3} ({}x{}), got {actual:?} vs {base:?} (diff {dw:.2}, {dh:.2}, tol {tol:.2})",
            base.width.0 * ratio,
            base.height.0 * ratio,
        );
    }

    #[component]
    fn SurroundingText() -> impl IntoElement {
        let md = concat!(
            "Body $x^2 + y^2 = z^2$\n\n",
            "# Heading $x^2 + y^2 = z^2$\n\n",
            "| Head $x^2 + y^2 = z^2$ |\n| --- |\n| Cell $x^2 + y^2 = z^2$ |\n\n",
            "Note[^1] <small>$x^2 + y^2 = z^2$</small> <sup>$x^2 + y^2 = z^2$</sup>\n\n",
            "[^1]: Footnote $x^2 + y^2 = z^2$",
        );
        view().w(px(600.0)).child(text_view().markdown(md))
    }

    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        SurroundingText,
    >()))
    .unwrap();
    let sel = |i| format!("label:x^2 + y^2 = z^2 >> nth={i}");
    app.wait_for(&sel(6)).unwrap();
    let body = formula_size(&mut app, &sel(0));
    let heading = formula_size(&mut app, &sel(1));
    let table_head = formula_size(&mut app, &sel(2));
    let table_cell = formula_size(&mut app, &sel(3));
    let small = formula_size(&mut app, &sel(4));
    let sup = formula_size(&mut app, &sel(5));
    let footnote = formula_size(&mut app, &sel(6));
    assert_ratio(heading, body, 27.0 / 15.0, "h1");
    assert_ratio(table_head, body, 13.0 / 15.0, "table header");
    assert_ratio(table_cell, body, 14.0 / 15.0, "table cell");
    assert_ratio(small, body, 13.0 / 15.0, "small");
    assert_ratio(sup, body, 12.0 / 15.0, "sup");
    assert_ratio(footnote, body, 13.0 / 15.0, "footnote");

    #[component]
    fn DisplayOverrides() -> impl IntoElement {
        provide_context(
            TextViewParts::new().part(TextViewPart::MathBlock, |s| s.text_size(px(22.5))),
        );
        let classes = TextViewClasses {
            math_block: Some("text-[30px]".into()),
            ..Default::default()
        };
        let styles = TextViewStyles {
            math_block: Some(
                Style::default()
                    .with(
                        StyleKey::FontSize,
                        StyleKey::FontSize.number_value(36.0).unwrap(),
                    )
                    .into(),
            ),
            ..Default::default()
        };
        let root_size = signal(15.0_f32);
        let inline_classes = TextViewClasses {
            math: Some("text-[24px]".into()),
            ..Default::default()
        };
        view()
            .w(px(600.0))
            .child(
                view()
                    .test_id("double-root")
                    .on_press(move || root_size.set(30.0))
                    .child(text(move || {
                        if root_size.get() > 20.0 {
                            "doubled"
                        } else {
                            "double"
                        }
                    })),
            )
            .child(text_view().markdown("$$\nx^2 + y^2 = z^2\n$$"))
            .child(
                text_view()
                    .markdown("$$\nx^2 + y^2 = z^2\n$$")
                    .classes(classes.clone()),
            )
            .child(
                text_view()
                    .markdown("$$\nx^2 + y^2 = z^2\n$$")
                    .classes(classes)
                    .styles(styles),
            )
            .child(
                text_view()
                    .markdown("Inline $x^2 + y^2 = z^2$")
                    .classes(inline_classes),
            )
            .child(
                text_view()
                    .text_size(move || px(root_size.get()))
                    .markdown("Live $x^2 + y^2 = z^2$"),
            )
    }

    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        DisplayOverrides,
    >()))
    .unwrap();
    app.wait_for(&sel(4)).unwrap();
    let typed_part = formula_size(&mut app, &sel(0));
    let class_override = formula_size(&mut app, &sel(1));
    let style_override = formula_size(&mut app, &sel(2));
    let inline_class_override = formula_size(&mut app, &sel(3));
    let live_before = formula_size(&mut app, &sel(4));
    assert_ratio(class_override, typed_part, 30.0 / 22.5, "mathBlock class");
    assert_ratio(style_override, typed_part, 36.0 / 22.5, "mathBlock style");
    assert_ratio(inline_class_override, body, 24.0 / 15.0, "math class");
    assert_ratio(live_before, body, 1.0, "live inline before");

    app.press("id:double-root").unwrap();
    app.wait_for("doubled").unwrap();
    let live_after = formula_size(&mut app, &sel(4));
    assert_ratio(live_after, live_before, 2.0, "live inline after");

    #[component]
    fn DisplayDefault() -> impl IntoElement {
        view()
            .w(px(600.0))
            .child(text_view().markdown("$$\nx^2 + y^2 = z^2\n$$"))
            .child(
                text_view()
                    .text_size(px(30.0))
                    .markdown("$$\nx^2 + y^2 = z^2\n$$"),
            )
    }

    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        DisplayDefault,
    >()))
    .unwrap();
    app.wait_for(&sel(1)).unwrap();
    let display_default = formula_size(&mut app, &sel(0));
    let display_scaled = formula_size(&mut app, &sel(1));
    assert_ratio(
        display_scaled,
        display_default,
        2.0,
        "display scales with root",
    );
    assert_ratio(
        typed_part,
        display_default,
        22.5 / 16.5,
        "display default is 1.1x body",
    );
}

#[cfg(feature = "math")]
#[test]
fn styled_math_part_boxes_do_not_stretch_or_distort_formulas() {
    #[component]
    fn StyledMathBoxes() -> impl IntoElement {
        let classes = |math: &'static str| TextViewClasses {
            math: Some(math.into()),
            ..Default::default()
        };
        view()
            .w(px(600.0))
            .child(text_view().markdown("Base $x$"))
            .child(text_view().markdown("Fixed $x$").classes(classes("h-10")))
            .child(
                text_view()
                    .markdown("Min $x$")
                    .classes(classes("min-h-10 px-2")),
            )
            .child(
                text_view()
                    .markdown("Col $x$")
                    .classes(classes("flex-col w-20")),
            )
    }

    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        StyledMathBoxes,
    >()))
    .unwrap();
    let sel = |i| format!("label:x >> nth={i}");
    app.wait_for(&sel(3)).unwrap();

    let nodes = app.screen().layout_nodes();
    let part_and_canvas = |i: usize| {
        let part_id = app.screen().id(&sel(i)).unwrap();
        let part = nodes.iter().find(|n| n.id == part_id).unwrap();
        let canvas = nodes
            .iter()
            .find(|n| n.parent == part_id && n.kind == nsh_core::ViewKind::Canvas)
            .unwrap();
        (part, canvas)
    };

    let (_, base_canvas) = part_and_canvas(0);
    let base_size = base_canvas.bounds.size;
    // Taffy rounds each view's edges to whole points independently, so a
    // centered box can differ in width or height by up to 1 pt.
    let assert_close = |a: Points, b: Points, context: &str| {
        assert!(
            (a.0 - b.0).abs() <= 1.0,
            "{context}: expected ~{b:?}, got {a:?}"
        );
    };
    let assert_close_size = |actual: Size<Points>, expected: Size<Points>, context: &str| {
        assert_close(actual.width, expected.width, context);
        assert_close(actual.height, expected.height, context);
    };

    let (fixed_part, fixed_canvas) = part_and_canvas(1);
    assert_eq!(fixed_part.bounds.size.height, px(40.0));
    assert_close(
        fixed_part.bounds.size.width,
        base_size.width,
        "h-10 part width",
    );
    assert_close_size(fixed_canvas.bounds.size, base_size, "h-10 canvas");
    let fixed_top = fixed_canvas.bounds.origin.y.0 - fixed_part.bounds.origin.y.0;
    assert!(
        (fixed_top - (40.0 - base_size.height.0) * 0.5).abs() <= 1.0,
        "h-10 canvas not centered vertically: {fixed_top} vs {}",
        (40.0 - base_size.height.0) * 0.5
    );

    let (min_part, min_canvas) = part_and_canvas(2);
    assert_eq!(min_part.bounds.size.height, px(40.0));
    assert_close(
        min_part.bounds.size.width,
        px(base_size.width.0 + 16.0),
        "min-h-10 px-2 part width",
    );
    assert_close_size(min_canvas.bounds.size, base_size, "min-h-10 px-2 canvas");
    let min_top = min_canvas.bounds.origin.y.0 - min_part.bounds.origin.y.0;
    assert!(
        (min_top - (40.0 - base_size.height.0) * 0.5).abs() <= 1.0,
        "min-h-10 px-2 canvas not centered vertically: {min_top} vs {}",
        (40.0 - base_size.height.0) * 0.5
    );

    let (col_part, col_canvas) = part_and_canvas(3);
    assert_eq!(col_part.bounds.size.width, px(80.0));
    assert_close(
        col_part.bounds.size.height,
        base_size.height,
        "flex-col w-20 part height",
    );
    assert_close_size(col_canvas.bounds.size, base_size, "flex-col w-20 canvas");
    let col_left = col_canvas.bounds.origin.x.0 - col_part.bounds.origin.x.0;
    assert!(
        (col_left - (80.0 - base_size.width.0) * 0.5).abs() <= 1.0,
        "flex-col w-20 canvas not centered horizontally: {col_left} vs {}",
        (80.0 - base_size.width.0) * 0.5
    );
}

#[cfg(feature = "math")]
#[test]
fn typeset_formula_blocks_copy_as_tex_and_match_markdown_and_html() {
    use nsh_base::{
        TextSelectionFormat, TextSelectionOptions, TextView, TextViewApi, TextViewSelectionEvent,
    };

    #[component]
    fn FormulaCopy() -> impl IntoElement {
        let doc_ref = component_ref::<TextView>();
        let out = signal(String::new());
        let md = concat!(
            "# Intro\n\n",
            "Given $a^2 + b^2 = c^2$, we have:\n\n",
            "$$\n\\int_0^\\infty e^{-x^2}\\,dx = \\frac{\\sqrt{\\pi}}{2}\n$$\n\n",
            "Hence the Gaussian integral converges.\n\n",
            "$$\n\\unknowncmd\n$$"
        );
        view()
            .w(px(600.0))
            .child(
                text_view()
                    .component_ref(&doc_ref)
                    .selectable(true)
                    .markdown(md)
                    .on_selection_change(move |e: &TextViewSelectionEvent| {
                        let (plain, markdown, html) = doc_ref
                            .api::<TextViewApi>()
                            .map(|api| {
                                (
                                    api.selected_text(None),
                                    api.selected_text(Some(TextSelectionOptions::format(
                                        TextSelectionFormat::Markdown,
                                    ))),
                                    api.selected_text(Some(TextSelectionOptions::format(
                                        TextSelectionFormat::Html,
                                    ))),
                                )
                            })
                            .unwrap_or_default();
                        out.set(format!(
                            "SEL:{}\nEVENT:{}\nMD:{}\nHTML:{}",
                            plain, e.text, markdown, html
                        ));
                    }),
            )
            .child(text(move || out.get()))
    }

    let read = |app: &Headless| {
        app.screen()
            .texts()
            .into_iter()
            .find(|t| t.starts_with("SEL:"))
            .expect("selection output")
            .to_owned()
    };
    let field = |blob: &str, name: &str| {
        let marker = format!("{name}:");
        let start = blob.find(&marker).unwrap() + marker.len();
        let next = ["\nEVENT:", "\nMD:", "\nHTML:"]
            .into_iter()
            .filter_map(|m| blob[start..].find(m).map(|i| start + i))
            .min()
            .unwrap_or(blob.len());
        blob[start..next].to_owned()
    };

    let mut config = EngineConfig::new(nsh_testing::windowed_root::<FormulaCopy>());
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    let block_tex = "\\int_0^\\infty e^{-x^2}\\,dx = \\frac{\\sqrt{\\pi}}{2}";
    let block_sel = format!("label:{block_tex}");
    app.wait_for(&block_sel).unwrap();

    // 1. Selecting the typeset display formula block alone: `app.drag`
    // starts at the block's center (offset 1 in `ApproxTextEngine`), so
    // drag left past its start to select offset `0..1`.
    let block_bounds = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| n.id == app.screen().id(&block_sel).unwrap())
        .unwrap()
        .bounds;
    app.drag(
        &block_sel,
        point(px(-block_bounds.size.width.0 - 40.0), px(0.0)),
        DragOptions::default(),
    )
    .unwrap();
    let alone = read(&app);
    assert_eq!(field(&alone, "EVENT"), format!("$$\n{block_tex}\n$$"));
    assert_eq!(field(&alone, "SEL"), format!("$$\n{block_tex}\n$$"));
    assert_eq!(field(&alone, "MD"), format!("$$\n{block_tex}\n$$"));
    assert_eq!(
        field(&alone, "HTML"),
        format!("<div class=\"math\">$${block_tex}$$</div>")
    );

    // 2. Selecting across inline formula, typeset formula block, and prose.
    let para_box = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| {
            n.text
                .as_ref()
                .is_some_and(|t| t.text.text.contains("converges."))
        })
        .unwrap()
        .bounds;
    let intro_box = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| n.text.as_ref().is_some_and(|t| t.text.text == "Intro"))
        .unwrap()
        .bounds;
    app.drag(
        "text:Intro",
        point(
            px(para_box.size.width.0),
            px(para_box.origin.y.0 - intro_box.origin.y.0),
        ),
        DragOptions::default(),
    )
    .unwrap();
    let mixed = read(&app);
    let expected_suffix = format!(
        "Given $a^2 + b^2 = c^2$, we have:\n\n$$\n{block_tex}\n$$\n\nHence the Gaussian integral converges."
    );
    assert!(
        field(&mixed, "EVENT").ends_with(&expected_suffix),
        "unexpected EVENT: {mixed}"
    );
    assert_eq!(field(&mixed, "SEL"), field(&mixed, "EVENT"));
    assert!(
        field(&mixed, "MD").ends_with(&expected_suffix),
        "unexpected MD: {mixed}"
    );
    assert!(
        field(&mixed, "HTML").contains("<span class=\"math\">$a^2 + b^2 = c^2$</span>")
            && field(&mixed, "HTML")
                .contains(&format!("<div class=\"math\">$${block_tex}$$</div>")),
        "unexpected html: {mixed}"
    );

    // 3. Including the un-typesettable display formula block (`\unknowncmd`).
    let bad_box = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| {
            n.text
                .as_ref()
                .is_some_and(|t| t.text.text == "\\unknowncmd")
        })
        .unwrap()
        .bounds;
    app.drag(
        "text:Intro",
        point(
            px(bad_box.size.width.0 + 40.0),
            px(bad_box.origin.y.0 - intro_box.origin.y.0),
        ),
        DragOptions::default(),
    )
    .unwrap();
    let with_bad = read(&app);
    assert!(
        field(&with_bad, "EVENT").ends_with("converges.\n\n\\unknowncmd"),
        "un-typesettable formula should copy without $$: {with_bad}"
    );
    assert!(
        field(&with_bad, "MD").contains("$$\n\\unknowncmd\n$$")
            && field(&with_bad, "MD").contains(&format!("$$\n{block_tex}\n$$"))
            && field(&with_bad, "MD").contains("$a^2 + b^2 = c^2$"),
        "unexpected markdown with un-typesettable formula: {with_bad}"
    );
    assert!(
        field(&with_bad, "HTML").contains("<div class=\"math\">$$\\unknowncmd$$</div>")
            && field(&with_bad, "HTML").contains("<span class=\"math\">$a^2 + b^2 = c^2$</span>"),
        "unexpected html with un-typesettable formula: {with_bad}"
    );
}

#[component]
fn AlignedTable() -> impl IntoElement {
    text_view().markdown(
        "| Wide Left Heading | Wide Center Heading | Wide Right Heading |\n|:---|:---:|---:|\n| L | C | R |",
    )
}

#[test]
fn aligned_table_cell_text_uses_auto_margins_instead_of_stretching() {
    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<AlignedTable>(),
    ))
    .unwrap();
    app.wait_for("text:R").unwrap();
    let bounds = |selector: &str| {
        let id = app.screen().id(selector).unwrap();
        app.screen()
            .layout_nodes()
            .into_iter()
            .find(|n| n.id == id)
            .unwrap()
            .bounds
    };
    let hdr_c = bounds("text:Wide Center Heading");
    let cell_c = bounds("text:C");
    assert!(
        cell_c.size.width < hdr_c.size.width,
        "center-aligned cell text should stay at its own width ({:?}) rather than stretch ({:?})",
        cell_c.size.width,
        hdr_c.size.width,
    );
    assert!(cell_c.origin.x > hdr_c.origin.x);
    let hdr_r = bounds("text:Wide Right Heading");
    let cell_r = bounds("text:R");
    assert!(
        cell_r.size.width < hdr_r.size.width,
        "right-aligned cell text should stay at its own width ({:?}) rather than stretch ({:?})",
        cell_r.size.width,
        hdr_r.size.width,
    );
    assert!(cell_r.origin.x > hdr_r.origin.x);
}

const ALIGNED_SELECTION_TABLE: &str = "| Name (left) | Centered heading | Right amount |
|:---|:---:|---:|
| a | C | 1 |
| long wrap | This centered cell holds a long sentence that has to wrap onto several lines when the window is narrow | This right cell holds a long sentence that also wraps onto several lines, ending 42 |
| [link](https://nsh.dev) | [centered link](https://nsh.dev) | [right link](https://nsh.dev) |";

static ALIGNED_PROBE_TARGET: std::sync::Mutex<(f32, f32)> = std::sync::Mutex::new((0.0, 0.0));

#[component]
fn AlignedSelectableTable() -> impl IntoElement {
    let selected = signal(String::new());
    let probe = signal((0.0_f32, 0.0_f32));
    view()
        .flex_col()
        .w(px(960.0))
        .child(
            view()
                .w(px(960.0))
                .selectable(true)
                .on_text_selection_change(move |e: &nsh_core::element::TextSelectionEvent| {
                    selected.set(e.text.to_string());
                })
                .child(
                    text_view()
                        .markdown(ALIGNED_SELECTION_TABLE)
                        .selectable(true),
                )
                .child(
                    view()
                        .test_id("aligned-probe")
                        .absolute()
                        .left(move || px(probe.get().0))
                        .top(move || px(probe.get().1))
                        .size(px(1.0)),
                ),
        )
        .child(
            view()
                .test_id("place-probe")
                .size(px(20.0))
                .on_press(move || {
                    let pos = *ALIGNED_PROBE_TARGET.lock().unwrap();
                    probe.set(pos);
                }),
        )
        .child(text(move || format!("Selected: {}", selected.get())))
}

#[test]
fn aligned_table_cell_selection_covers_empty_auto_margin_space() {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<AlignedSelectableTable>());
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    config.viewport = Size::new(px(960.0), px(640.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("right link").unwrap();

    let bounds_of = |app: &Headless, label: &str| {
        app.screen()
            .layout_nodes()
            .into_iter()
            .find(|n| {
                n.kind == nsh_core::ViewKind::Text
                    && n.text.as_ref().is_some_and(|t| t.text.text == label)
            })
            .unwrap_or_else(|| panic!("missing text node {label:?}"))
            .bounds
    };
    let selected_text = |app: &Headless| {
        app.screen()
            .texts()
            .into_iter()
            .find_map(|t| t.strip_prefix("Selected: "))
            .unwrap_or_default()
            .to_owned()
    };
    let place_probe = |app: &mut Headless, x: f32, y: f32| {
        *ALIGNED_PROBE_TARGET.lock().unwrap() = (x, y);
        app.press("place-probe").unwrap();
    };

    let wrapped_center = bounds_of(
        &app,
        "This centered cell holds a long sentence that has to wrap onto several lines when the window is narrow",
    );
    let wrapped_right = bounds_of(
        &app,
        "This right cell holds a long sentence that also wraps onto several lines, ending 42",
    );
    let link = bounds_of(&app, "link");
    let centered_link = bounds_of(&app, "centered link");
    let right_link = bounds_of(&app, "right link");

    // Confirm the aligned texts stay narrower than their columns (auto-margin layout).
    let empty_center_x = wrapped_center.origin.x.0 + 12.0;
    let empty_right_x = wrapped_right.origin.x.0 + 12.0;
    assert!(
        empty_center_x + 20.0 < centered_link.origin.x.0,
        "expected empty auto-margin space left of centered link ({empty_center_x} vs {})",
        centered_link.origin.x.0,
    );
    assert!(
        empty_right_x + 20.0 < right_link.origin.x.0,
        "expected empty auto-margin space left of right link ({empty_right_x} vs {})",
        right_link.origin.x.0,
    );

    // 1. Drag from the empty left part of the centered cell across "centered link".
    let row_y = centered_link.center().y.0;
    place_probe(&mut app, empty_center_x, row_y);
    app.drag(
        "aligned-probe",
        point(px(centered_link.right().0 + 10.0 - empty_center_x), px(0.0)),
        DragOptions::default(),
    )
    .unwrap();
    assert_eq!(selected_text(&app), "centered link");

    // 2. Drag from inside "link" into the empty left part of the centered cell.
    place_probe(&mut app, link.origin.x.0 + 8.0, link.center().y.0);
    app.drag(
        "aligned-probe",
        point(px(empty_center_x - (link.origin.x.0 + 8.0)), px(0.0)),
        DragOptions::default(),
    )
    .unwrap();
    let cross = selected_text(&app);
    assert!(
        !cross.is_empty() && "link".ends_with(&cross),
        "dragging from link into the centered cell's empty left space must not pick up other cells: {cross:?}",
    );

    // 3. Drag from the empty left part of the right-aligned cell across "right link".
    place_probe(&mut app, empty_right_x, right_link.center().y.0);
    app.drag(
        "aligned-probe",
        point(px(right_link.right().0 + 10.0 - empty_right_x), px(0.0)),
        DragOptions::default(),
    )
    .unwrap();
    assert_eq!(selected_text(&app), "right link");
}

#[test]
fn static_markdown_cache_preserves_rendering_across_remounts() {
    #[component]
    fn SwitchDocs() -> impl IntoElement {
        let active = signal(0u8);
        let doc_a = SharedString::from(
            "# Session Alpha\n\nFirst paragraph with **bold** and `inline`.\n\n- Item A1\n- Item A2",
        );
        let doc_b = SharedString::from(
            "# Session Beta\n\nSecond paragraph with [link](https://example.com).\n\n1. First\n2. Second",
        );
        view().flex_col().w(px(400.0)).h(px(400.0)).children([
            view()
                .test_id("switch")
                .on_press(move || active.set((active.get() + 1) % 2))
                .child(text("switch"))
                .into_element(),
            dynamic(move || {
                let md = if active.get() == 0 {
                    doc_a.clone()
                } else {
                    doc_b.clone()
                };
                vec![text_view().markdown(Some(md)).into_element()]
            })
            .into_element(),
        ])
    }

    let mut app =
        Headless::start(EngineConfig::new(nsh_testing::windowed_root::<SwitchDocs>())).unwrap();
    app.wait_for("text:Session Alpha").unwrap();
    app.wait_for("text:Item A2").unwrap();

    app.press("id:switch").unwrap();
    app.wait_for("text:Session Beta").unwrap();
    app.wait_for("text:Second").unwrap();

    // Remounting Session Alpha hits the thread-local parse cache.
    app.press("id:switch").unwrap();
    app.wait_for("text:Session Alpha").unwrap();
    app.wait_for("text:Item A2").unwrap();
}

// --- The menu of links (`linkMenus`) -----------------------------------------

#[derive(Default)]
struct LinkMenuSeen {
    /// The context menus' components mounted, in order.
    menus: Vec<nsh_core::NodeId>,
    props: std::collections::HashMap<(nsh_core::NodeId, String), Option<nsh_core::JsonValue>>,
    hrefs: std::collections::HashMap<nsh_core::NodeId, std::sync::Arc<str>>,
    texts: std::collections::HashMap<nsh_core::NodeId, std::sync::Arc<nsh_core::AttributedText>>,
    /// The views marked as the trigger of a context menu.
    triggers: std::collections::HashSet<nsh_core::NodeId>,
}

struct PhoneApp {
    app: Headless,
    seen: Arc<Mutex<LinkMenuSeen>>,
}

fn phone<C: Component>(os: Os) -> PhoneApp
where
    C::Props: Default,
{
    let mut config = EngineConfig {
        viewport: Size::new(px(390.0), px(844.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<C>())
    };
    config.environment.os = os;
    config.environment.idiom = Idiom::Phone;
    let mut app = Headless::start(config).expect("headless starts");
    let seen = Arc::new(Mutex::new(LinkMenuSeen::default()));
    let into = seen.clone();
    app.observe(move |_, batch| {
        let mut seen = into.lock().unwrap();
        for item in &batch.items {
            match item {
                MountItem::Component { id, name }
                    if name.as_ref() == nsh_core::platform::CONTEXT_MENU_COMPONENT =>
                {
                    seen.menus.push(*id);
                }
                MountItem::ComponentProps { id, props } => {
                    for (name, value) in props {
                        seen.props.insert((*id, name.to_string()), value.clone());
                    }
                }
                MountItem::ViewProps { id, props } => {
                    match &props.href {
                        Some(href) => seen.hrefs.insert(*id, href.clone()),
                        None => seen.hrefs.remove(id),
                    };
                    match props.context_menu_trigger {
                        true => seen.triggers.insert(*id),
                        false => seen.triggers.remove(id),
                    };
                }
                MountItem::Text { id, text, .. } => {
                    seen.texts.insert(*id, text.clone());
                }
                MountItem::Delete { id } => {
                    seen.menus.retain(|menu| menu != id);
                    seen.props.retain(|(node, _), _| node != id);
                    seen.hrefs.remove(id);
                    seen.texts.remove(id);
                }
                _ => {}
            }
        }
    });
    app.first_render().unwrap();
    PhoneApp { app, seen }
}

impl PhoneApp {
    fn menus(&self) -> Vec<nsh_core::NodeId> {
        self.seen.lock().unwrap().menus.clone()
    }

    /// The one menu of a `TextView`'s links mounted now.
    fn link_menu(&self) -> Option<nsh_core::NodeId> {
        let links: Vec<_> = self
            .menus()
            .into_iter()
            .filter(|&id| self.prop(id, "links") == Some(serde_json::json!(true)))
            .collect();
        assert!(links.len() < 2, "one menu for all links");
        links.first().copied()
    }

    fn prop(&self, id: nsh_core::NodeId, name: &str) -> Option<nsh_core::JsonValue> {
        let seen = self.seen.lock().unwrap();
        seen.props.get(&(id, name.to_owned())).cloned().flatten()
    }

    /// What the platform tells of the links' menu.
    fn tell(&mut self, id: nsh_core::NodeId, name: &str, data: nsh_core::JsonValue) {
        self.app.engine().control().dispatch_event(
            id,
            EventKind::NativeEvent,
            EventPayload::Native {
                name: name.into(),
                data,
            },
        );
        self.app.settle();
    }

    /// The link span over `label`.
    fn span(&self, label: &str) -> nsh_core::TextLink {
        let seen = self.seen.lock().unwrap();
        seen.texts
            .values()
            .find_map(|text| {
                let at = text.text.find(label)? as u32;
                let link = text.links.iter().find(|l| l.start <= at && at < l.end)?;
                Some(*link)
            })
            .unwrap_or_else(|| panic!("no link over {label}"))
    }

    /// The events the link span over `label` listens to.
    fn span_events(&self, label: &str) -> nsh_core::EventMask {
        self.span(label).events
    }

    /// iOS: the system opens the menu of the link `node`, held at `x`, 20.
    fn hold(&mut self, node: nsh_core::NodeId, x: f64) {
        self.app.engine().control().dispatch_event(
            node,
            EventKind::Menu,
            EventPayload::Map(vec![
                ("x", nsh_core::PayloadValue::Number(x)),
                ("y", nsh_core::PayloadValue::Number(20.0)),
            ]),
        );
        self.app.settle();
    }
}

fn default_link_items() -> nsh_core::JsonValue {
    serde_json::json!([
        { "id": "openLink", "label": "Open Link" },
        { "id": "copyLink", "label": "Copy Link" },
    ])
}

#[component]
fn LinksToHold() -> impl IntoElement {
    let md = signal(SharedString::from(
        "Visit [the docs](https://user:secret@example.com:8443/guide?token=1#top), [mail](mailto:ada@example.com) or [blank](<>).",
    ));
    let own = signal(None::<Vec<nsh_base::MenuButtonItem>>);
    let shown = signal(true);
    let heard = signal(Vec::<String>::new());
    let button = |label: &'static str, press: Box<dyn Fn()>| {
        view()
            .on_press(move |_: &PressEvent| press())
            .child(text(label))
    };
    view()
        .child(when(shown, move || {
            text_view()
                .markdown(move || md.get())
                .selectable(true)
                .links(nsh_base::TextViewLinks::Open)
                .link_menus(move || own.get())
                .on_link_press(move |e: &TextViewLinkPressEvent| {
                    heard.update(|h| h.push(format!("press:{}", e.url)));
                })
                .on_context_menu_select(move |e: &TextViewContextMenuSelectEvent| {
                    let line = format!("select:{}:{}", e.id, e.url.as_deref().unwrap_or("-"));
                    heard.update(|h| h.push(line));
                })
        }))
        .child(button(
            "other doc",
            Box::new(move || md.set("Now [another](https://other.test/new).".into())),
        ))
        .child(button(
            "no links",
            Box::new(move || md.set("Nothing to hold.".into())),
        ))
        .child(button(
            "a note",
            Box::new(move || {
                md.set("Read [the docs](https://nsh.dev)[^1].\n\n[^1]: A note.".into())
            }),
        ))
        .child(button(
            "own items",
            Box::new(move || {
                own.set(Some(vec![
                    nsh_base::MenuButtonItem::new("copyLink", "Copy Address"),
                    nsh_base::MenuButtonItem::submenu(
                        "Share",
                        [nsh_base::MenuButtonItem::new("chat", "In Chat")],
                    ),
                ]));
            }),
        ))
        .child(button(
            "no items",
            Box::new(move || own.set(Some(Vec::new()))),
        ))
        .child(button("unmount", Box::new(move || shown.set(false))))
        .child(text(move || format!("Heard: {}", heard.get().join(" | "))))
}

const HELD_URL: &str = "https://user:secret@example.com:8443/guide?token=1#top";

#[test]
fn link_menus_on_android_open_the_context_menu_where_the_link_is_held() {
    let mut app = phone::<LinksToHold>(Os::Android);
    app.app.wait_for("the docs").unwrap();
    assert!(app.menus().is_empty(), "no menu until a link is held");
    assert!(app.span_events("the docs").contains(EventKind::LongPress));
    assert!(
        !app.span_events("the docs").contains(EventKind::Touch),
        "outside a ContextMenu a link does not listen to touches"
    );
    assert!(!app.span_events("blank").contains(EventKind::LongPress));

    app.app.long_press("the docs").unwrap();
    let menu = app.link_menu().expect("the menu is up");
    assert_eq!(app.prop(menu, "items"), Some(default_link_items()));
    assert_eq!(app.prop(menu, "open"), Some(serde_json::json!(true)));
    assert_eq!(
        app.prop(menu, "title"),
        Some(serde_json::json!("https://example.com:8443")),
        "where the link goes, without the credentials"
    );
    assert!(app.prop(menu, "at").is_some());

    // The menu is about the link that was held, whatever the document is now.
    app.app.press("other doc").unwrap();
    app.app.wait_for("another").unwrap();
    assert_eq!(app.link_menu(), Some(menu), "a new document keeps it open");
    app.tell(menu, "select", serde_json::json!("copyLink"));
    assert_eq!(app.app.screen().clipboard(), Some(HELD_URL));
    app.tell(menu, "close", nsh_core::JsonValue::Null);
    assert!(app.menus().is_empty(), "gone once it closed");
    app.app
        .wait_for(&format!("Heard: select:copyLink:{HELD_URL}"))
        .unwrap();

    app.app.long_press("another").unwrap();
    let menu = app.link_menu().unwrap();
    app.tell(menu, "select", serde_json::json!("openLink"));
    app.tell(menu, "close", nsh_core::JsonValue::Null);
    assert_eq!(app.app.screen().opened_urls(), ["https://other.test/new"]);

    // The app's items change in the open menu; without any it closes, and
    // items there again do not open it.
    app.app.long_press("another").unwrap();
    let menu = app.link_menu().unwrap();
    app.app.press("own items").unwrap();
    app.app.settle();
    assert_eq!(app.link_menu(), Some(menu), "new items keep it open");
    assert_ne!(app.prop(menu, "items"), Some(default_link_items()));
    app.app.press("no items").unwrap();
    app.app.settle();
    assert!(app.menus().is_empty());
    app.app.press("own items").unwrap();
    app.app.settle();
    assert!(app.menus().is_empty(), "only a hold opens it");

    app.app.long_press("another").unwrap();
    assert!(app.link_menu().is_some());
    app.app.press("unmount").unwrap();
    app.app.settle();
    assert!(app.menus().is_empty(), "the menu goes with its view");
}

#[test]
fn link_menus_on_ios_come_with_the_link_the_system_holds() {
    let mut app = phone::<LinksToHold>(Os::Ios);
    app.app.wait_for("the docs").unwrap();
    assert!(app.menus().is_empty(), "no menu until a link is held");
    let docs = app.span("the docs");
    assert!(docs.events.contains(EventKind::Menu));
    assert!(!docs.events.contains(EventKind::LongPress));
    assert!(!app.span_events("blank").contains(EventKind::Menu));

    app.hold(docs.node, 40.0);
    let menu = app.link_menu().expect("made for the held link");
    assert_eq!(app.prop(menu, "items"), Some(default_link_items()));
    assert_eq!(
        app.prop(menu, "at"),
        Some(serde_json::json!({ "x": 40.0, "y": 20.0 })),
        "the platform knows its hold by this"
    );
    // A hold that ended before its menu showed is not told: holding the same
    // link again makes the menu again.
    app.hold(docs.node, 40.0);
    let again = app.link_menu().unwrap();
    assert_ne!(again, menu);

    // A document that has no links any more keeps the menu open.
    app.app.press("no links").unwrap();
    app.app.wait_for("Nothing to hold.").unwrap();
    assert_eq!(app.link_menu(), Some(again));
    app.tell(again, "select", serde_json::json!("copyLink"));
    assert_eq!(app.app.screen().clipboard(), Some(HELD_URL));
    app.tell(again, "close", nsh_core::JsonValue::Null);
    assert!(app.menus().is_empty(), "gone once it closed");

    app.app.press("other doc").unwrap();
    app.app.wait_for("another").unwrap();
    let another = app.span("another").node;
    app.hold(another, 8.0);
    let menu = app.link_menu().unwrap();
    app.tell(menu, "select", serde_json::json!("openLink"));
    let url = "https://other.test/new";
    assert_eq!(app.app.screen().opened_urls(), [url]);
    app.app
        .wait_for(&format!(
            "Heard: select:copyLink:{HELD_URL} | press:{url} | select:openLink:{url}"
        ))
        .unwrap();
    app.app.press("unmount").unwrap();
    app.app.settle();
    assert!(app.menus().is_empty());
}

#[test]
fn link_menus_left_without_items_close_and_stay_closed() {
    crate::menu::capture_log();
    // Beside footnotes the menu has a region of its own.
    for (os, note) in [
        (Os::Ios, false),
        (Os::Ios, true),
        (Os::Android, false),
        (Os::Android, true),
    ] {
        let case = format!("{os:?}, a footnote: {note}");
        let mut app = phone::<LinksToHold>(os);
        app.app.wait_for("the docs").unwrap();
        if note {
            app.app.press("a note").unwrap();
            app.app.wait_for("A note.").unwrap();
        }
        let hold = |app: &mut PhoneApp| match os {
            Os::Ios => app.hold(app.span("the docs").node, 40.0),
            _ => app.app.long_press("the docs").unwrap(),
        };
        let press = |app: &mut PhoneApp, label: &str| {
            app.app.press(label).unwrap();
            app.app.settle();
        };
        hold(&mut app);
        assert!(app.link_menu().is_some(), "{case}");
        press(&mut app, "no items");
        assert!(app.menus().is_empty(), "{case}: closes without items");
        press(&mut app, "own items");
        assert!(app.menus().is_empty(), "{case}: only a hold opens it");
        // The next hold opens it, and its close ends that hold too.
        hold(&mut app);
        let menu = app.link_menu().expect("a new hold opens it");
        app.tell(menu, "close", nsh_core::JsonValue::Null);
        assert!(app.menus().is_empty(), "{case}");
    }
    let written = crate::menu::logged_with(&["written in an effect", "link_menus.rs"]);
    assert!(written.is_empty(), "{written:?}");
}

#[test]
fn link_menus_take_the_apps_items_and_none_on_every_platform() {
    let own = serde_json::json!([
        { "id": "copyLink", "label": "Copy Address" },
        { "id": "", "label": "Share", "items": [{ "id": "chat", "label": "In Chat" }] },
    ]);
    for os in [Os::Ios, Os::Android] {
        let mut app = phone::<LinksToHold>(os);
        app.app.wait_for("the docs").unwrap();
        app.app.press("own items").unwrap();
        app.app.settle();
        match os {
            Os::Ios => app.hold(app.span("the docs").node, 40.0),
            _ => app.app.long_press("the docs").unwrap(),
        }
        let menu = app.link_menu().unwrap();
        assert_eq!(app.prop(menu, "items"), Some(own.clone()), "{os:?}");
        app.tell(menu, "select", serde_json::json!("chat"));
        app.app
            .wait_for(&format!("Heard: select:chat:{HELD_URL}"))
            .unwrap();
        app.tell(menu, "close", nsh_core::JsonValue::Null);

        app.app.press("no items").unwrap();
        app.app.settle();
        assert!(app.menus().is_empty(), "{os:?}");
        let events = app.span_events("the docs");
        assert!(!events.contains(EventKind::LongPress) && !events.contains(EventKind::Menu));
    }

    let mut app = desktop::<LinksToHold>();
    app.wait_for("the docs").unwrap();
    app.right_click("the docs").unwrap();
    assert_eq!(labels(&app), ["Open Link", "Copy Link"]);
    app.close_menu().unwrap();
    app.press("own items").unwrap();
    app.settle();
    app.right_click("the docs").unwrap();
    assert_eq!(labels(&app), ["Copy Address", "Share > In Chat"]);
    app.choose_menu_item("Share > In Chat").unwrap();
    app.wait_for(&format!("Heard: select:chat:{HELD_URL}"))
        .unwrap();
    app.press("no items").unwrap();
    app.settle();
    app.right_click("the docs").unwrap();
    assert!(app.menu().is_none());
}

#[component]
fn LinkedImagesToHold() -> impl IntoElement {
    let heard = signal(Vec::<String>::new());
    view()
        .child(
            text_view()
                .markdown(concat!(
                    "See [![inline logo](https://example.com/a.png)](https://example.com/inline) ",
                    "and ![plain pic](https://example.com/plain.png).\n\n",
                    "<a href=\"https://example.com/block\">",
                    "<img src=\"https://example.com/b.png\" alt=\"block logo\" width=\"64\" height=\"48\" /></a>",
                ))
                .on_context_menu_select(move |e: &TextViewContextMenuSelectEvent| {
                    let line = format!("{}:{}", e.id, e.url.as_deref().unwrap_or("-"));
                    heard.update(|h| h.push(line));
                }),
        )
        .child(
            text_view()
                .markdown("[![drawn logo](https://example.com/c.png)](https://example.com/drawn)")
                .link_menus(Some(Vec::new()))
                .render_image(|ctx| {
                    view()
                        .w(px(64.0))
                        .h(px(48.0))
                        .child(text(ctx.0.alt.clone()))
                }),
        )
        .child(text(move || format!("Heard: {}", heard.get().join(", "))))
}

#[test]
fn link_menus_open_on_linked_images() {
    let mut app = phone::<LinkedImagesToHold>(Os::Android);
    app.app.wait_for("inline logo").unwrap();
    for (label, url) in [
        ("inline logo", "https://example.com/inline"),
        ("block logo", "https://example.com/block"),
    ] {
        app.app.long_press(label).unwrap();
        let menu = app.link_menu().expect("a linked image has the menu");
        app.tell(menu, "select", serde_json::json!("copyLink"));
        app.tell(menu, "close", nsh_core::JsonValue::Null);
        assert_eq!(app.app.screen().clipboard(), Some(url));
    }
    app.app.long_press("plain pic").unwrap();
    app.app.long_press("drawn logo").unwrap();
    assert!(app.menus().is_empty(), "no link, or a view without a menu");

    let mut app = phone::<LinkedImagesToHold>(Os::Ios);
    app.app.wait_for("inline logo").unwrap();
    let hrefs = app.seen.lock().unwrap().hrefs.clone();
    let mut hrefs: Vec<_> = hrefs.into_iter().collect();
    hrefs.sort_unstable_by(|a, b| a.1.cmp(&b.1));
    let urls: Vec<_> = hrefs.iter().map(|(_, url)| &**url).collect();
    assert_eq!(
        urls,
        ["https://example.com/block", "https://example.com/inline"],
        "the platform finds where a held image goes"
    );
    for (image, url) in hrefs {
        app.hold(image, 12.0);
        let menu = app.link_menu().expect("a linked image has the menu");
        app.tell(menu, "select", serde_json::json!("copyLink"));
        app.tell(menu, "close", nsh_core::JsonValue::Null);
        assert_eq!(app.app.screen().clipboard(), Some(&*url));
    }
}

/// A context menu in a linked image that the app draws, and one beside the
/// text.
#[component]
fn MenuInImage() -> impl IntoElement {
    use nsh_base::{context_menu, menu_item};
    let disabled = signal(false);
    let menu = move || {
        context_menu()
            .disabled(disabled)
            .trigger(view().size(px(64.0)))
            .child(menu_item().child(text("Save image")))
    };
    let image = "[![linked](https://example.com/a.png)](https://example.com/a)";
    view()
        .child(text_view().markdown(image).render_image(move |_| menu()))
        .child(menu())
        .child(
            view()
                .test_id("disable")
                .on_press(move || disabled.set(true))
                .child(text("Disable")),
        )
}

#[test]
fn ios_hears_beforehand_of_a_context_menu_in_a_text_view() {
    // UIKit asks for a link's menu at once, so the view that has the hold
    // instead is marked. On Android the press tells.
    for (os, marked) in [(Os::Ios, 1), (Os::Android, 0)] {
        let mut app = phone::<MenuInImage>(os);
        app.app.wait_for("Disable").unwrap();
        assert_eq!(app.seen.lock().unwrap().triggers.len(), marked, "{os:?}");
        app.app.press("id:disable").unwrap();
        app.app.settle();
        assert!(app.seen.lock().unwrap().triggers.is_empty(), "{os:?}");
    }
}

#[component]
fn LinksInContextMenus() -> impl IntoElement {
    use nsh_base::{MenuButtonItem, context_menu, menu_item};
    let bubble = |header: &'static str, link: &'static str| {
        view()
            .flex_col()
            .child(view().h(px(24.0)).child(text(header)))
            .child(
                text_view()
                    .markdown(format!("See [{link}](https://example.com/a) now."))
                    .selectable(true),
            )
    };
    view()
        .child(
            context_menu()
                .items(vec![MenuButtonItem::new("reply", "Reply")])
                .trigger(bubble("System bubble", "system link")),
        )
        .child(
            context_menu()
                .trigger(bubble("Drawn bubble", "drawn link"))
                .child(menu_item().h(px(32.0)).child(text("Drawn reply"))),
        )
}

#[test]
fn a_held_link_opens_its_own_menu_inside_a_context_menu() {
    for os in [Os::Android, Os::Ios] {
        let mut app = phone::<LinksInContextMenus>(os);
        app.app.wait_for("system link").unwrap();
        let links = |app: &PhoneApp| {
            let is_link = |id: &nsh_core::NodeId| app.prop(*id, "links").is_some();
            app.menus().into_iter().filter(is_link).count()
        };
        let outer = app
            .menus()
            .into_iter()
            .find(|&id| app.prop(id, "links").is_none())
            .expect("the bubble's system menu");
        let closed = Some(serde_json::json!(false));
        app.app.long_press("system link").unwrap();
        assert_eq!(app.prop(outer, "open"), closed, "{os:?}");
        app.app.long_press("drawn link").unwrap();
        assert!(
            !app.app.screen().texts().contains(&"Drawn reply"),
            "{os:?}: the link takes the hold"
        );
        // The held link's alone: the one opened before is gone. iOS's system
        // tells of its holds itself.
        if os == Os::Ios {
            for link in ["system link", "drawn link"] {
                app.hold(app.span(link).node, 40.0);
            }
        }
        assert_eq!(links(&app), 1, "{os:?}");
        app.app.long_press("Drawn bubble").unwrap();
        app.app.wait_for("Drawn reply").unwrap();
    }
}

/// [`PlacedParagraphs`] with a link, whose menu is no block.
#[component]
fn PlacedLinks() -> impl IntoElement {
    text_view()
        .markdown("Alpha\n\nBravo\n\nLast [Charlie](https://charlie.test)")
        .classes(TextViewClasses {
            paragraph: Some("text-[#ff0000] first:text-[#00ff00] last:text-[#0000ff]".into()),
            ..Default::default()
        })
}

#[test]
fn a_menu_of_links_takes_no_place_among_the_blocks() {
    for os in [Os::Linux, Os::Ios, Os::Android] {
        let mut app = phone::<PlacedLinks>(os);
        app.app.wait_for("Alpha").unwrap();
        match os {
            Os::Android => app.app.long_press("Charlie").unwrap(),
            Os::Ios => app.hold(app.span("Charlie").node, 40.0),
            _ => {}
        }
        assert_eq!(app.link_menu().is_some(), os != Os::Linux, "{os:?}");
        let color = |selector: &str| app.app.screen().span_style(selector).unwrap().color;
        assert_eq!(color("text:Alpha"), Color(0x00ff_00ff), "{os:?}");
        assert_eq!(color("text:Bravo"), Color(0xff00_00ff), "{os:?}");
        assert_eq!(color("text:/Last/"), Color(0x0000_ffff), "{os:?}");
    }
}

#[test]
fn blocks_on_phones_keep_first_and_last_pseudo_classes() {
    for os in [Os::Ios, Os::Android] {
        let mut app = phone::<PlacedParagraphs>(os);
        app.app.wait_for("Charlie").unwrap();
        let color = |selector: &str| app.app.screen().span_style(selector).unwrap().color;
        assert_eq!(color("text:Alpha"), Color(0x00ff_00ff), "{os:?}");
        assert_eq!(color("text:Bravo"), Color(0xff00_00ff), "{os:?}");
        assert_eq!(color("text:Charlie"), Color(0x0000_ffff), "{os:?}");
    }
}

/// A streamed code block whose part has a style that is of one text keeps
/// its code in one (`line-clamp-3` counts the lines of a text).
#[test]
fn streamed_code_with_a_line_limit_stays_one_text() {
    use nsh_base::text_view::{MarkdownOptions, PartStyle, TextViewClasses, TextViewStyles};
    use nsh_core::element::StyleRefinement;

    fn code(lines: usize) -> String {
        (0..lines).map(|n| format!("line {n}\n")).collect()
    }

    #[component]
    fn Clamped() -> impl IntoElement {
        let lines = signal(95usize);
        let streamed = move || {
            text_view()
                .markdown(move || Some(SharedString::from(format!("```\n{}", code(lines.get())))))
                .options(MarkdownOptions {
                    streaming: true,
                    ..Default::default()
                })
        };
        view()
            .flex_col()
            .child(text("Grow").on_press(move || lines.update(|n| *n += 1)))
            .child(streamed().classes(TextViewClasses {
                code_block_code: Some("p-0 line-clamp-3".into()),
                ..Default::default()
            }))
            .child(streamed().styles(TextViewStyles {
                code_block_code: Some(PartStyle(
                    StyleRefinement::default().number_of_lines(3).into(),
                )),
                ..Default::default()
            }))
    }

    let mut app =
        Headless::start(EngineConfig::new(nsh_testing::windowed_root::<Clamped>())).unwrap();
    app.wait_for("Grow").unwrap();
    for lines in [95, 96, 97] {
        let screen = app.screen();
        let texts: Vec<&str> = screen
            .texts()
            .into_iter()
            .filter(|t| t.starts_with("line "))
            .collect();
        assert_eq!(texts.len(), 2, "{texts:?}");
        for shown in texts {
            assert_eq!(shown.trim_end(), code(lines).trim_end());
        }
        app.press("Grow").unwrap();
    }
}

/// A streamed code block is as large as the same one made whole, and its
/// texts stand where the lines of one do, whatever language it is in, with
/// the font and padding the app gives it. One that wraps stays one text.
#[test]
fn streamed_code_in_texts_takes_the_room_of_one_text() {
    use nsh_base::text_view::{
        Block, CodeBlock, Document, MarkdownOptions, PartStyle, TextViewClasses, TextViewStyles,
    };
    use nsh_core::{StyleDecl, StyleKey, StyleValue, element::Style};

    fn code(name: &str, lines: usize) -> String {
        (0..lines)
            .map(|n| format!("let {name}{n} = \"{}\";\n", "long ".repeat(n % 50)))
            .collect()
    }
    fn set(key: StyleKey, value: f32) -> StyleDecl {
        StyleDecl::Set(key, key.parse_value(StyleValue::Number(value)).unwrap())
    }

    #[component]
    fn Both() -> impl IntoElement {
        let lines = signal(35usize);
        let one = move |streaming: bool, language: &'static str, wrap: bool, styled: u8| {
            let name = format!(
                "{}{language}{wrap}{styled}x",
                ["w", "s"][usize::from(streaming)]
            );
            text_view()
                .test_id(&format!("{name}v"))
                .document(move || {
                    let code = code(&name, lines.get());
                    let mut block = CodeBlock::default();
                    block.language = Some(language.to_owned()).filter(|l| !l.is_empty());
                    block.code = code.trim_end().into();
                    block.wrap = wrap;
                    Some(Document::new(vec![Block::CodeBlock(block)]))
                })
                .options(MarkdownOptions {
                    streaming,
                    ..Default::default()
                })
                .classes(TextViewClasses {
                    code_block: Some("gap-3".into()),
                    code_block_code: (styled == 1).then(|| "p-3 text-[13px]".into()),
                    ..Default::default()
                })
                .styles(TextViewStyles {
                    code_block_code: (styled == 2).then(|| {
                        PartStyle(Style::from_decls([
                            set(StyleKey::Padding, 20.0),
                            set(StyleKey::LineHeight, 18.0),
                        ]))
                    }),
                    ..Default::default()
                })
        };
        let mut all = scroll()
            .w(px(600.0))
            .child(text("Grow").on_press(move || lines.update(|n| *n += 30)));
        for (language, wrap, styled) in cases() {
            all = all
                .child(one(false, language, wrap, styled))
                .child(one(true, language, wrap, styled));
        }
        all
    }
    fn cases() -> impl Iterator<Item = (&'static str, bool, u8)> {
        ["", "rust"].into_iter().flat_map(|language| {
            [false, true]
                .into_iter()
                .flat_map(move |wrap| (0..3).map(move |styled| (language, wrap, styled)))
        })
    }

    let mut config = EngineConfig::new(nsh_testing::windowed_root::<Both>());
    config.viewport = Size::new(px(700.0), px(200_000.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Grow").unwrap();
    for lines in [35usize, 65, 95] {
        for (language, wrap, styled) in cases() {
            let case = format!("{language}{wrap}{styled}x");
            let size = |name: &str| bounds_of(&app, &format!("{name}{case}v")).size;
            // Heights of text that are no whole number of points round up.
            let (streamed, whole) = (size("s"), size("w"));
            assert_eq!(streamed.width, whole.width);
            let more = (streamed.height - whole.height).abs();
            assert!(
                more <= px(2.0),
                "{case} of {lines}: {streamed:?}, {whole:?}"
            );
            let screen = app.screen();
            let texts: Vec<&str> = screen
                .texts()
                .into_iter()
                .filter(|t| t.starts_with("let ") && t.contains(&format!("s{case}")))
                .collect();
            let expected = if wrap { 1 } else { lines.div_ceil(40) };
            assert_eq!(texts.len(), expected, "{case}");
            assert_eq!(
                texts.join("\n"),
                code(&format!("s{case}"), lines).trim_end()
            );
        }
        app.press("Grow").unwrap();
    }
}

/// Code whose tokens take long to get is colored also when the block is done
/// and something comes after it before they are there.
#[test]
fn streamed_code_is_colored_when_it_ends_before_its_tokens_come() {
    use nsh_base::text_view::MarkdownOptions;

    #[component]
    fn Reply() -> impl IntoElement {
        let after = signal(0usize);
        let code: String = (0..400)
            .map(|n| format!("let late{n} = (\"text{n}\", {n}); // note {n}\n"))
            .collect();
        scroll()
            .child(text("Next").on_press(move || after.update(|n| *n += 1)))
            .child(
                text_view()
                    .markdown(move || {
                        let after = match after.get() {
                            0 => String::new(),
                            n => format!("```\n\nAfter {n}"),
                        };
                        Some(SharedString::from(format!("```rust\n{code}{after}")))
                    })
                    .options(MarkdownOptions {
                        streaming: true,
                        ..Default::default()
                    }),
            )
    }

    let mut config = EngineConfig::new(nsh_testing::windowed_root::<Reply>());
    config.viewport = Size::new(px(800.0), px(20_000.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Next").unwrap();
    app.press("Next").unwrap();
    let colored = |app: &Headless| {
        let style = app.screen().span_style("text:\"text399\"");
        let plain = app.screen().span_style("text:After 1");
        style.is_ok_and(|style| plain.is_ok_and(|plain| style.color != plain.color))
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !colored(&app) {
        assert!(
            std::time::Instant::now() < deadline,
            "the code stays plain: {:?}",
            app.screen().span_style("text:\"text399\"")
        );
        // Lets the tasks that are done be heard of.
        drop(app.wait_for("After 1"));
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
