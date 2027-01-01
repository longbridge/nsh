//! A `TextView`'s search matches: ranges of its plain text in UTF-16 (past
//! multi-byte letters and emoji) show a background behind their glyphs,
//! the current one's stronger, with the text's layout as it was, across a
//! line wrap too; moving the current match recolors the two it leaves and
//! enters; empty ranges, or a new text, show none; a match in a custom node
//! shows and scrolls into view when the node shows its content, and stays
//! the app's when a render function shows it.

use nsh_base::{
    TextView, TextViewApi, TextViewRange, text_view,
    text_view::{Block, CustomNode, MarkdownExtension, MarkdownPlugin, MarkdownPlugins},
};
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

const FIRST: &str = "Il était une fois 🦀 un **crabe** qui cherchait un café, puis un autre café au bout de la très longue rue pavée.";
const SECOND: &str = "A new text with café in it.";

/// The UTF-16 ranges of `needle` in `markdown`'s plain text.
fn ranges_of(markdown: &str, needle: &str) -> Vec<TextViewRange> {
    let doc = nsh_base::text_view::Parser::new().markdown(markdown);
    let text = TextView::plain_text(doc);
    text.match_indices(needle)
        .map(|(at, m)| {
            let start = text[..at].encode_utf16().count() as u32;
            TextViewRange::new(start, start + m.encode_utf16().count() as u32)
        })
        .collect()
}

/// A button: `label`, doing `f`.
fn button(label: &'static str, f: impl Fn() + 'static) -> View {
    view().h(px(20.0)).on_press(f).child(text(label))
}

/// A text view 200 wide, its matches set by the buttons below it.
#[component]
fn Find() -> impl IntoElement {
    let markdown = signal(FIRST);
    let ranges = signal(Vec::<TextViewRange>::new());
    let current = signal(None::<u32>);
    view()
        .child(
            view().w(px(200.0)).child(
                text_view()
                    .test_id("view")
                    .markdown(move || Some(markdown.get().into()))
                    .search_matches(move || ranges.get())
                    .current_search_match(move || current.get()),
            ),
        )
        .child(button("Find café", move || {
            ranges.set(ranges_of(markdown.get_untracked(), "café"));
            current.set(Some(0));
        }))
        .child(button("Next", move || current.set(Some(1))))
        .child(button("Find wrapped", move || {
            ranges.set(ranges_of(FIRST, "au bout de la très longue rue"))
        }))
        .child(button("Clear", move || ranges.set(Vec::new())))
        .child(button("New text", move || markdown.set(SECOND)))
        .child(button("Inline code", move || {
            markdown.set("Try `🦀pre_café_café_post` here.")
        }))
}

fn start() -> Headless {
    let config = EngineConfig {
        viewport: Size::new(px(400.0), px(800.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<Find>())
    };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app
}

#[component]
fn StyledMatches() -> impl IntoElement {
    use nsh_base::{TextViewStyles, text_view::PartStyle};
    use nsh_core::element::StyleRefinement;

    let shared = StyleRefinement::default()
        .text_color(rgb(0xff0000))
        .bg(rgb(0xffff00));
    let current = StyleRefinement::default().bg(rgb(0x00ff00));
    text_view()
        .markdown("one one")
        .search_matches(ranges_of("one one", "one"))
        .current_search_match(Some(0))
        .styles(TextViewStyles {
            search_match: Some(PartStyle(shared.into())),
            current_search_match: Some(PartStyle(current.into())),
            ..Default::default()
        })
}

#[test]
fn the_current_match_overrides_only_the_styles_it_sets() {
    use nsh_core::Color;

    let mut app = Headless::start(EngineConfig::new(
        nsh_testing::windowed_root::<StyledMatches>(),
    ))
    .unwrap();
    app.first_render().unwrap();
    let current = app.screen().span_style("text:one >> nth=0").unwrap();
    let other = app.screen().span_style("text:one >> nth=1").unwrap();
    assert_eq!(current.color, Color(0xff00_00ff));
    assert_eq!(other.color, current.color);
    assert_eq!(current.background.unwrap().color, Color(0x00ff_00ff));
    assert_eq!(other.background.unwrap().color, Color(0xffff_00ff));
}

/// The background behind each place `text` reads, in order: its alpha
/// (0.25 a match, 0.55 the current one), `None` where no match shows.
fn backgrounds(screen: &nsh_testing::Screen, text: &str) -> Vec<Option<f32>> {
    (0..)
        .map_while(|n| {
            screen
                .span_style(&format!("id:view >> text:{text} >> nth={n}"))
                .ok()
        })
        .map(|style| {
            style
                .background
                .map(|b| ((b.color.0 & 0xff) as f32 / 255.0 * 100.0).round() / 100.0)
        })
        .collect()
}

/// Waits until `text`'s places show `want`.
fn wait(app: &mut Headless, text: &str, want: &[Option<f32>]) {
    app.wait_until(
        &format!("{text}: {want:?}"),
        std::time::Duration::from_secs(5),
        |screen| backgrounds(screen, text) == want,
    )
    .unwrap();
}

#[test]
fn matches_past_multi_byte_text_and_emoji_show_and_the_current_one_moves() {
    let mut app = start();
    assert_eq!(backgrounds(app.screen(), "café"), [None, None]);
    app.press("text:Find café").unwrap();
    // The first is current; the bold word and the emoji before them are
    // untouched.
    wait(&mut app, "café", &[Some(0.55), Some(0.25)]);
    assert_eq!(backgrounds(app.screen(), "crabe"), [None]);
    assert_eq!(backgrounds(app.screen(), "🦀"), [None]);
    app.press("text:Next").unwrap();
    wait(&mut app, "café", &[Some(0.25), Some(0.55)]);
}

#[test]
fn matches_inside_inline_code_keep_the_code_font_and_layout() {
    let mut app = start();
    app.press("text:Inline code").unwrap();
    app.wait_for("text:/pre_café/").unwrap();
    let before = app.screen().span_style("text:pre_").unwrap();
    let bounds = app.screen().layout("id:view").unwrap().unwrap().bounds;
    app.press("text:Find café").unwrap();
    wait(&mut app, "café", &[Some(0.55), Some(0.25)]);
    let hit = app
        .screen()
        .span_style("id:view >> text:café >> nth=0")
        .unwrap();
    assert_eq!(hit.font_family, before.font_family);
    assert_eq!(hit.font_size, before.font_size);
    assert_eq!(backgrounds(app.screen(), "pre_"), [Some(0.06)]);
    assert_eq!(backgrounds(app.screen(), "_post"), [Some(0.06)]);
    assert_eq!(
        app.screen().layout("id:view").unwrap().unwrap().bounds,
        bounds
    );
    app.press("text:Next").unwrap();
    wait(&mut app, "café", &[Some(0.25), Some(0.55)]);
    app.press("text:Clear").unwrap();
    wait(&mut app, "café", &[Some(0.06), Some(0.06)]);
}

#[component]
fn Keycaps() -> impl IntoElement {
    use nsh_base::{TextViewStyles, text_view::PartStyle};
    use nsh_core::element::StyleRefinement;

    let keys = StyleRefinement::default().text_color(rgb(0x336699));
    text_view()
        .test_id("view")
        .html("<p>🦀 <kbd>Ctrl+P</kbd> or <kbd>⌘+P</kbd></p>")
        .styles(TextViewStyles {
            keyboard: Some(PartStyle(keys.into())),
            ..Default::default()
        })
        .search_matches(vec![TextViewRange::new(8, 9), TextViewRange::new(15, 16)])
        .current_search_match(Some(1))
}

#[test]
fn matches_inside_keycaps_keep_the_keyboard_style() {
    let config = EngineConfig::new(nsh_testing::windowed_root::<Keycaps>());
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    assert_eq!(backgrounds(app.screen(), "P"), [Some(0.25), Some(0.55)]);
    assert_eq!(backgrounds(app.screen(), "Ctrl+"), [Some(0.06)]);
    let hit = app.screen().span_style("text:P >> nth=0").unwrap();
    assert_eq!(hit.color, nsh_core::Color(0x3366_99ff));
}

#[component]
fn CodeWithMention() -> impl IntoElement {
    struct Mentions;
    impl MarkdownPlugin for Mentions {
        fn name(&self) -> &str {
            "mentions"
        }

        fn render(&self, node: &CustomNode) -> Option<AnyElement> {
            assert_eq!(node.name, "mention");
            None
        }
    }
    provide_context(MarkdownPlugins::new().with(Mentions));
    text_view()
        .test_id("view")
        .markdown("`pre_needle_post` <kbd>needle</kbd> @you")
        .extensions(vec![MarkdownExtension::pattern("mention", "@you")])
        .search_matches(vec![TextViewRange::new(4, 10), TextViewRange::new(16, 22)])
        .render_custom(|node: &CustomNode| text(format!("Hello {}", node.text)))
}

#[test]
fn plugins_and_render_custom_only_see_the_apps_own_nodes() {
    let config = EngineConfig::new(nsh_testing::windowed_root::<CodeWithMention>());
    let mut app = Headless::start(config).unwrap();
    app.wait_for("text:/Hello @you/").unwrap();
    wait(&mut app, "needle", &[Some(0.25), Some(0.25)]);
}

#[component]
fn TablesWithMatches() -> impl IntoElement {
    use nsh_base::text_view::{Inline, Parser, Table};

    let doc = Parser::new()
        .extensions(vec![MarkdownExtension::tag("aside", "aside")])
        .html(concat!(
            "<table><tr><td><code>cache_one</code></td></tr></table>",
            "<aside><details open><summary>More</summary><blockquote>",
            "<ol><li>First</li><li><p>Second</p>",
            "<table><tr><td><code>cache_two</code></td></tr></table>",
            "</li></ol></blockquote></details></aside>",
        ));
    let ranges = TextView::plain_text(doc.clone())
        .match_indices("cache")
        .map(|(at, _)| TextViewRange::new(at as u32, at as u32 + 5))
        .collect::<Vec<_>>();
    text_view()
        .test_id("view")
        .document(doc)
        .search_matches(ranges)
        .render_table_actions(|table: &Table| {
            let [Inline::Code { code }] = &table.rows[0][0].content[..] else {
                panic!("expected the original code span, got {table:?}");
            };
            text(format!("Export {}", code.trim_start_matches("cache_")))
        })
}

#[test]
fn table_actions_get_the_original_cells_even_in_nested_tables() {
    let config = EngineConfig::new(nsh_testing::windowed_root::<TablesWithMatches>());
    let mut app = Headless::start(config).unwrap();
    app.wait_for("text:Export one").unwrap();
    app.wait_for("text:Export two").unwrap();
    wait(&mut app, "cache", &[Some(0.25), Some(0.25)]);
}

#[test]
fn a_match_across_a_line_wrap_changes_no_layout() {
    let mut app = start();
    let before = app.screen().layout("id:view").unwrap().unwrap().bounds;
    app.press("text:Find wrapped").unwrap();
    wait(&mut app, "au bout de la très longue rue", &[Some(0.25)]);
    // Its last word too: the match is one span across the wrap.
    assert_eq!(backgrounds(app.screen(), "rue"), [Some(0.25)]);
    // The match wraps in 200 points (it is longer than a line), and the
    // view is as it was.
    assert_eq!(
        app.screen().layout("id:view").unwrap().unwrap().bounds,
        before
    );
}

#[test]
fn empty_ranges_or_a_new_text_show_no_match() {
    let mut app = start();
    app.press("text:Find café").unwrap();
    wait(&mut app, "café", &[Some(0.55), Some(0.25)]);
    app.press("text:Clear").unwrap();
    wait(&mut app, "café", &[None, None]);
    // Matches again, then a new text: the old ranges are not the new
    // text's.
    app.press("text:Find café").unwrap();
    wait(&mut app, "café", &[Some(0.55), Some(0.25)]);
    app.press("text:New text").unwrap();
    app.wait_for("text:/A new text/").unwrap();
    wait(&mut app, "café", &[None]);
}

#[derive(Clone, PartialEq, Props)]
struct AsideProps {
    /// Whether the app shows the `<aside>` itself.
    render: bool,
}

/// A word, then 30 lines and a needle in an `<aside>`, a custom node, 100
/// points of it all in sight.
#[component]
fn Aside(props: AsideProps) -> impl IntoElement {
    let lines = "<p>line</p>".repeat(30);
    let html = format!("<p>start</p><aside>{lines}<p>the needle</p></aside>");
    let extensions = vec![MarkdownExtension::tag("aside", "aside")];
    let doc = nsh_base::text_view::Parser::new()
        .extensions(extensions.clone())
        .html(&html);
    let at = TextView::plain_text(doc).find("needle").unwrap() as u32;
    let needle = TextViewRange::new(at, at + 6);
    let ranges = signal(Vec::<TextViewRange>::new());
    let view_ref = component_ref::<TextView>();
    let mut shown = text_view()
        .test_id("view")
        .component_ref(&view_ref)
        .html(SharedString::from(html))
        .extensions(extensions)
        .search_matches(move || ranges.get());
    if props.render {
        shown = shown.render_custom(|node: &CustomNode| {
            let Some(Block::Paragraph { content, .. }) = node.children.last() else {
                panic!("{node:?}");
            };
            text(format!("The app's: {content:?}")).into_element()
        });
    }
    view()
        .child(scroll().h(px(100.0)).child(shown))
        .child(button("Find", move || {
            ranges.set(vec![TextViewRange::new(0, 5), needle])
        }))
        .child(button("Reveal", move || {
            view_ref.api::<TextViewApi>().unwrap().reveal_range(needle)
        }))
}

fn start_aside(render: bool) -> Headless {
    let config = EngineConfig {
        viewport: Size::new(px(400.0), px(800.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<Aside>(move || {
            AsideProps { render }
        }))
    };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app
}

#[test]
fn a_match_in_a_custom_node_shown_as_its_content_shows_and_comes_into_view() {
    let mut app = start_aside(false);
    app.press("text:Find").unwrap();
    wait(&mut app, "start", &[Some(0.25)]);
    assert_eq!(backgrounds(app.screen(), "needle"), [Some(0.25)]);
    let cut = |screen: &nsh_testing::Screen| {
        let needle = screen.layout("text:the needle").unwrap().unwrap();
        needle.clipped
    };
    assert!(cut(app.screen()));
    app.press("text:Reveal").unwrap();
    app.wait_until(
        "the needle in view",
        std::time::Duration::from_secs(5),
        |screen| !cut(screen),
    )
    .unwrap();
}

#[test]
fn a_custom_node_the_app_shows_comes_to_it_without_the_matches() {
    let mut app = start_aside(true);
    let node = r#"The app's: [Text { text: "the needle" }]"#;
    app.wait_for(node).unwrap();
    app.press("text:Find").unwrap();
    wait(&mut app, "start", &[Some(0.25)]);
    app.wait_for(node).unwrap();
}
