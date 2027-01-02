//! A `TextView`'s search matches: ranges of its plain text in UTF-16 (past
//! multi-byte letters and emoji) show a background behind their glyphs,
//! the current one's stronger, with the text's layout as it was, across a
//! line wrap too; moving the current match recolors the two it leaves and
//! enters; empty ranges, or a new text, show none; a match in a custom node
//! shows and scrolls into view when the node shows its content, and stays
//! the app's when a render function shows it.

use std::sync::atomic::{AtomicUsize, Ordering};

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

#[component]
fn FootnoteSearch() -> impl IntoElement {
    let open = signal(false);
    view()
        .child(button("Open", move || open.set(true)))
        .child(when(move || open.get(), footnote_search_view))
}

fn footnote_search_view() -> impl IntoElement {
    use std::fmt::Write;

    let mut markdown = String::from("Reply 🦀[^a]");
    let mut notes = String::new();
    for i in 0..48 {
        write!(markdown, "[^{i}]").unwrap();
        write!(notes, "[^{i}]: Note {i} 文字\n\n").unwrap();
    }
    write!(
        markdown,
        "[^b]\n\n[^a]: First needle\n\n{notes}[^b]: Last needle"
    )
    .unwrap();
    let ranges = ranges_of(&markdown, "needle");
    let last = ranges[1];
    let current = signal(Some(0));
    let view_ref = component_ref::<TextView>();
    view()
        .child(
            scroll().h(px(100.0)).child(
                text_view()
                    .test_id("view")
                    .component_ref(&view_ref)
                    .markdown(SharedString::from(markdown))
                    .search_matches(ranges)
                    .current_search_match(move || current.get()),
            ),
        )
        .child(button("Next", move || {
            current.set(Some(1));
            view_ref.api::<TextViewApi>().unwrap().reveal_range(last);
        }))
}

fn open_footnotes(culling: bool) -> Headless {
    let config = EngineConfig {
        viewport: Size::new(px(400.0), px(800.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<FootnoteSearch>())
    };
    let mut app = Headless::start(config).unwrap();
    app.wait_for("text:Open").unwrap();
    app.engine().control().set_content_culling(culling);
    app.press("text:Open").unwrap();
    app.wait_for("text:Next").unwrap();
    app
}

#[test]
fn a_search_match_in_a_footnote_shows_and_comes_into_view() {
    let mut app = open_footnotes(false);
    let cut =
        |screen: &nsh_testing::Screen| screen.layout("text:Last needle").unwrap().unwrap().clipped;
    assert!(cut(app.screen()));
    assert_eq!(
        backgrounds(app.screen(), "needle"),
        [Some(0.55), Some(0.25)]
    );
    app.press("text:Next").unwrap();
    wait(&mut app, "needle", &[Some(0.25), Some(0.55)]);
    app.wait_until(
        "the last footnote in view",
        std::time::Duration::from_secs(5),
        |screen| !cut(screen),
    )
    .unwrap();
}

#[test]
fn a_match_in_a_distant_footnote_can_be_revealed_with_culling() {
    let mut app = open_footnotes(true);
    let visible = |screen: &nsh_testing::Screen| {
        screen
            .layout("text:Last needle")
            .ok()
            .flatten()
            .is_some_and(|r| !r.clipped)
    };
    assert!(!visible(app.screen()));
    app.press("text:Next").unwrap();
    app.wait_until(
        "the last footnote in view",
        std::time::Duration::from_secs(5),
        visible,
    )
    .unwrap();
}

static NOTES_MADE: AtomicUsize = AtomicUsize::new(0);

#[component]
fn CountedFootnotes() -> impl IntoElement {
    use nsh_base::{TextViewPart, TextViewParts, TextViewTaskPressEvent};

    provide_context(
        TextViewParts::new()
            .part(TextViewPart::Footnote, |style| {
                NOTES_MADE.fetch_add(1, Ordering::Relaxed);
                style
            })
            .part(TextViewPart::CurrentSearchMatch, |style| {
                style.bg(|| AdaptiveColor::rgb(0x3366ff, 0x6699ff).opacity(0.8))
            }),
    );
    let markdown = "- [ ] needle needle[^a][^b][^c]\n\n[^a]: - [ ] needle needle\n\n[^b]: - [ ] Second needle\n\n[^c]: Last needle";
    let ranges = signal(ranges_of(markdown, "needle"));
    let current = signal(0u32);
    let task = signal(None);
    view()
        .child(
            text_view()
                .test_id("view")
                .markdown(markdown)
                .search_matches(move || ranges.get())
                .current_search_match(move || Some(current.get()))
                .on_task_press(move |e: &TextViewTaskPressEvent| task.set(Some(e.index))),
        )
        .child(text(move || format!("Task {:?}", task.get())))
        .child(button("Next", move || current.update(|i| *i += 1)))
        .child(button("Clear", move || ranges.set(Vec::new())))
}

#[test]
fn moving_a_styled_match_keeps_all_footnotes_in_place() {
    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        CountedFootnotes,
    >()))
    .unwrap();
    app.first_render().unwrap();
    // Two matches in the body, two in the first footnote and one in each of the others.
    let mut want = [Some(0.25); 6];
    want[0] = Some(0.8);
    wait(&mut app, "needle", &want);
    assert_eq!(NOTES_MADE.load(Ordering::Relaxed), 3);
    for i in 0..want.len() - 1 {
        app.press("text:Next").unwrap();
        want.swap(i, i + 1);
        wait(&mut app, "needle", &want);
        assert_eq!(NOTES_MADE.load(Ordering::Relaxed), 3, "from match {i}");
    }
    app.press("label:Second needle").unwrap();
    app.wait_for("Task Some(2)").unwrap();
    app.press("text:Clear").unwrap();
    wait(&mut app, "needle", &[None; 6]);
}

static DISCLOSURE_SPANS_MADE: AtomicUsize = AtomicUsize::new(0);

#[component]
fn FootnoteDisclosure() -> impl IntoElement {
    use nsh_base::{TextViewPart, TextViewParts, text_view::Parser};

    provide_context(TextViewParts::new().part(TextViewPart::Strong, |style| {
        DISCLOSURE_SPANS_MADE.fetch_add(1, Ordering::Relaxed);
        style
    }));
    let parser = Parser::new();
    let mut doc = parser.markdown("Body[^a][^b]\n\n[^a]: First\n\n[^b]: **needle**");
    doc.footnotes[0].children = parser
        .html("<details><summary>More</summary><p><strong>Still open</strong></p></details>")
        .blocks;
    let at = doc.plain_text().find("needle").unwrap() as u32;
    let ranges = signal(Vec::new());
    view()
        .child(
            text_view()
                .test_id("view")
                .document(doc)
                .search_matches(move || ranges.get()),
        )
        .child(button("Find", move || {
            ranges.set(vec![TextViewRange::new(at, at + 6)])
        }))
        .child(button("Clear", move || ranges.set(Vec::new())))
}

#[test]
fn changing_matches_keeps_a_disclosure_in_another_footnote_open() {
    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        FootnoteDisclosure,
    >()))
    .unwrap();
    app.wait_for("More").unwrap();
    app.press("text:More").unwrap();
    app.wait_for("Still open").unwrap();
    assert_eq!(DISCLOSURE_SPANS_MADE.load(Ordering::Relaxed), 2);
    for (button, background, made) in [("text:Find", Some(0.25), 3), ("text:Clear", None, 4)] {
        app.press(button).unwrap();
        wait(&mut app, "needle", &[background]);
        assert!(app.shows("Still open"), "{button}");
        assert_eq!(DISCLOSURE_SPANS_MADE.load(Ordering::Relaxed), made);
    }
}

#[component]
fn DisclosureFound() -> impl IntoElement {
    let doc = nsh_base::text_view::Parser::new()
        .html("<details><summary>More</summary><p>inside</p></details>");
    let at = doc.plain_text().find("More").unwrap() as u32;
    let ranges = signal(Vec::new());
    view()
        .child(
            text_view()
                .test_id("view")
                .document(doc)
                .search_matches(move || ranges.get()),
        )
        .child(button("Find", move || {
            ranges.set(vec![TextViewRange::new(at, at + 4)])
        }))
        .child(button("Clear", move || ranges.set(Vec::new())))
}

#[test]
fn a_match_in_its_summary_keeps_a_disclosure_open() {
    let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
        DisclosureFound,
    >()))
    .unwrap();
    app.wait_for("More").unwrap();
    app.press("text:More").unwrap();
    app.wait_for("inside").unwrap();
    for (button, background) in [("text:Find", Some(0.25)), ("text:Clear", None)] {
        app.press(button).unwrap();
        wait(&mut app, "More", &[background]);
        assert!(app.shows("inside"), "{button}");
    }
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

fn numbered_list() -> String {
    (1..=96)
        .map(|i| format!("{i}. Entry {i}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[component]
fn FindInList() -> impl IntoElement {
    let markdown = numbered_list();
    let ranges = ranges_of(&markdown, "Entry");
    let (target, earlier) = (ranges[79], ranges[65]);
    let span = TextViewRange::new(ranges[30].start, target.end);
    let current = signal(None);
    let view_ref = component_ref::<TextView>();
    view()
        .child(
            scroll().test_id("list").h(px(120.0)).child(
                text_view()
                    .component_ref(&view_ref)
                    .markdown(markdown)
                    .search_matches(ranges)
                    .current_search_match(move || current.get()),
            ),
        )
        .child(button("Reveal", move || {
            current.set(Some(79));
            view_ref.api::<TextViewApi>().unwrap().reveal_range(target)
        }))
        .child(button("Earlier", move || {
            current.set(Some(65));
            view_ref.api::<TextViewApi>().unwrap().reveal_range(earlier)
        }))
        .child(button("Span", move || {
            view_ref.api::<TextViewApi>().unwrap().reveal_range(span)
        }))
}

#[test]
fn a_match_in_a_deferred_list_item_comes_into_view_on_the_first_reveal() {
    let config = EngineConfig::new(nsh_testing::windowed_root::<FindInList>());
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Entry 1").unwrap();
    // The deferred item's text still includes its marker.
    assert!(app.shows("80. Entry 80"));
    let reveal = |app: &mut Headless, button: &str, item: &str| {
        let visible = |screen: &nsh_testing::Screen| {
            screen.layout(item).unwrap().is_some_and(|row| !row.clipped)
        };
        assert!(!visible(app.screen()));
        app.press(button).unwrap();
        app.wait_until(
            "the full row for the match in view",
            std::time::Duration::from_secs(5),
            visible,
        )
        .unwrap();
    };
    reveal(&mut app, "text:Reveal", "text:Entry 80");
    // The full row replaces the deferred text and becomes the target.
    app.scroll("id:list", px(-400.0)).unwrap();
    reveal(&mut app, "text:Reveal", "text:Entry 80");
    // The opposite end of the same run now has its own target too.
    reveal(&mut app, "text:Earlier", "text:Entry 66");
    // Of a range over several matches the first counts, also while it waits
    // and a later one has its own target.
    reveal(&mut app, "text:Span", "text:Entry 31");
}

#[test]
fn starting_a_search_and_revealing_a_list_item_together_keeps_it_in_view() {
    #[component]
    fn FirstSearch() -> impl IntoElement {
        let list = numbered_list();
        let markdown = format!("{list}\n\n# More\n\n{}", list.replace("Entry", "Other"));
        let target = ranges_of(&markdown, "Entry 70")[0];
        let other = ranges_of(&markdown, "Other 70")[0];
        let ranges = signal(Vec::<TextViewRange>::new());
        let view_ref = component_ref::<TextView>();
        view()
            .child(
                scroll().h(px(120.0)).child(
                    text_view()
                        .component_ref(&view_ref)
                        .markdown(markdown)
                        .search_matches(move || ranges.get()),
                ),
            )
            .child(button("Find", move || {
                ranges.set(vec![target]);
                view_ref.api::<TextViewApi>().unwrap().reveal_range(target);
            }))
            .child(button("Change search", move || {
                ranges.set(vec![other]);
                view_ref.api::<TextViewApi>().unwrap().reveal_range(other);
            }))
    }

    let config = EngineConfig::new(nsh_testing::windowed_root::<FirstSearch>());
    let mut app = Headless::start(config).unwrap();
    app.wait_for("text:Find").unwrap();
    assert!(app.shows("70. Entry 70"));
    app.press("text:Find").unwrap();
    // Measuring the runs above the match must not undo the scroll.
    assert!(app.settle());
    let row = app.screen().layout("text:Entry 70").unwrap().unwrap();
    assert!(!row.clipped, "{row:?}");

    // Reuse the same match index in another list while the old row is shown.
    assert!(app.shows("70. Other 70"));
    app.press("text:Change search").unwrap();
    assert!(app.settle());
    let row = app.screen().layout("text:Other 70").unwrap().unwrap();
    assert!(!row.clipped, "{row:?}");
}
