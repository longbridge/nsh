//! Tests of the Markdown parser.

use std::time::Instant;

use markdown::{Constructs, ParseOptions};

use super::{
    super::{
        Alert, Block, CodeBlock, ColumnAlign, CustomNode, Document, Footnote, Image, Inline,
        ListItem, MarkdownExtension, MarkdownOptions, MarkdownPlugin, ParseContext, Parser, Table,
        TableCell, mdast,
    },
    PARSED_BYTES, PROSE_PARSED, tree,
};

fn md(source: &str) -> Document {
    Parser::new().markdown(source)
}

fn blocks(source: &str) -> Vec<Block> {
    md(source).blocks
}

fn t(text: &str) -> Inline {
    Inline::text(text)
}

fn p(content: Vec<Inline>) -> Block {
    Block::paragraph(content)
}

fn strong(content: Vec<Inline>) -> Inline {
    Inline::Strong { content }
}

fn em(content: Vec<Inline>) -> Inline {
    Inline::Emphasis { content }
}

fn code(code: &str) -> Inline {
    Inline::Code { code: code.into() }
}

fn link(url: &str, content: Vec<Inline>) -> Inline {
    Inline::Link {
        url: url.into(),
        title: None,
        content,
    }
}

fn heading(level: u8, text: &str, anchor: &str) -> Block {
    Block::Heading {
        level,
        content: vec![t(text)],
        anchor: Some(anchor.into()),
        align: ColumnAlign::None,
    }
}

fn item(children: Vec<Block>) -> ListItem {
    ListItem::new(children)
}

fn options() -> MarkdownOptions {
    MarkdownOptions::default()
}

#[test]
fn paragraphs_and_emphasis() {
    assert_eq!(
        blocks("Hello **bold** and *it* and ~~gone~~ and `code`.\n\nSecond"),
        vec![
            p(vec![
                t("Hello "),
                strong(vec![t("bold")]),
                t(" and "),
                em(vec![t("it")]),
                t(" and "),
                Inline::Strikethrough {
                    content: vec![t("gone")]
                },
                t(" and "),
                code("code"),
                t("."),
            ]),
            p(vec![t("Second")]),
        ]
    );
}

#[test]
fn single_tildes_are_literal_alongside_double_tilde_strikethrough() {
    assert_eq!(
        blocks("全部、~1.1M 字符，预期省 ~100~200 轮，约 -10~18s，~~删~~"),
        vec![p(vec![
            t("全部、~1.1M 字符，预期省 ~100~200 轮，约 -10~18s，"),
            Inline::Strikethrough {
                content: vec![t("删")]
            },
        ])]
    );
    assert_eq!(
        blocks("About ~5 and ~10 items, 3~4 days."),
        vec![p(vec![t("About ~5 and ~10 items, 3~4 days.")])]
    );
}

#[test]
fn emphasis_beside_cjk_text() {
    // Closing after full-width punctuation, before a digit or a letter.
    assert_eq!(
        blocks("**涨幅：**5%"),
        vec![p(vec![strong(vec![t("涨幅：")]), t("5%")])]
    );
    // Opening after a CJK letter, before punctuation; no mispairing.
    assert_eq!(
        blocks("**涨幅：**5%，中**“引号”**中"),
        vec![p(vec![
            strong(vec![t("涨幅：")]),
            t("5%，中"),
            strong(vec![t("“引号”")]),
            t("中"),
        ])]
    );
    assert_eq!(
        blocks("这是**「重点」**吗，*注：*见下"),
        vec![p(vec![
            t("这是"),
            strong(vec![t("「重点」")]),
            t("吗，"),
            em(vec![t("注：")]),
            t("见下"),
        ])]
    );
    assert_eq!(
        blocks("~~旧价：~~新价"),
        vec![p(vec![
            Inline::Strikethrough {
                content: vec![t("旧价：")]
            },
            t("新价"),
        ])]
    );
    assert_eq!(
        blocks("**[文档](https://a.dev)**里有"),
        vec![p(vec![
            strong(vec![link("https://a.dev", vec![t("文档")])]),
            t("里有"),
        ])]
    );
    assert_eq!(
        blocks("- **注意：**这里\n\n| 项 |\n|---|\n| **说明：**内容 |"),
        vec![
            Block::List {
                ordered: false,
                start: 1,
                loose: false,
                items: vec![item(vec![p(vec![strong(vec![t("注意：")]), t("这里")])])],
            },
            Block::Table(Table {
                align: vec![ColumnAlign::None],
                head: vec![TableCell::new(vec![t("项")])],
                rows: vec![vec![TableCell::new(vec![
                    strong(vec![t("说明：")]),
                    t("内容")
                ])]],
            }),
        ]
    );
    // Full-width brackets inside, punctuation after; plain CJK letters.
    assert_eq!(
        blocks("说明**（可选）**为"),
        vec![p(vec![t("说明"), strong(vec![t("（可选）")]), t("为")])]
    );
    assert_eq!(
        blocks("**注意**：这里，中文**加粗**中文"),
        vec![p(vec![
            strong(vec![t("注意")]),
            t("：这里，中文"),
            strong(vec![t("加粗")]),
            t("中文"),
        ])]
    );
    // Neither is a URL for the parser.
    assert_eq!(
        blocks("以**https://**开头，见**http://a_b/**这里"),
        vec![p(vec![
            t("以"),
            strong(vec![t("https://")]),
            t("开头，见"),
            strong(vec![t("http://a_b/")]),
            t("这里"),
        ])]
    );
    // `_` reads as in CommonMark: not inside words.
    assert_eq!(blocks("中_“x”_中"), vec![p(vec![t("中_“x”_中")])]);
    // Code, HTML and links keep their text as written.
    let doc = md("`**涨幅：**5%` <span>中**“引号”**中</span>");
    let [Block::Paragraph { content, .. }] = doc.blocks.as_slice() else {
        panic!("{doc:?}");
    };
    assert_eq!(content[0], code("**涨幅：**5%"));
    assert_eq!(doc.plain_text().trim(), "**涨幅：**5% 中**“引号”**中");
    let doc =
        md("[中**“x”**中](https://a.dev/中**“x”**中 \"中**：**x\")\n\n```\n**涨幅：**5%\n```");
    assert!(!format!("{doc:?}").contains('\u{FDD0}'), "{doc:?}");
}

#[test]
fn cjk_text_in_what_a_plugin_turned_off() {
    struct Without(fn(&mut Constructs));
    impl MarkdownPlugin for Without {
        fn name(&self) -> &str {
            "without"
        }
        fn configure(&self, options: &mut ParseOptions) {
            (self.0)(&mut options.constructs);
        }
    }
    let bold = || strong(vec![t("注意!")]);
    let url = "https://a.dev/|中文";
    for (text, plugin, read) in [
        ("`**注意!**继续`", Without(|c| c.code_text = false), bold()),
        (
            "~~~\n**注意!**继续\n~~~",
            Without(|c| c.code_fenced = false),
            bold(),
        ),
        (
            "[a](**注意!**继续)",
            Without(|c| c.label_start_link = false),
            bold(),
        ),
        (
            "https://a.dev/**注意!**继续",
            Without(|c| c.gfm_autolink_literal = false),
            bold(),
        ),
        (
            "a|b\n-|-\nhttps://a.dev/|中文",
            Without(|c| c.gfm_table = false),
            link(url, vec![t(url)]),
        ),
    ] {
        let doc = Parser::new().plugin(plugin).markdown(text);
        assert!(
            matches!(&doc.blocks[..], [Block::Paragraph { content, .. }] if content.contains(&read)),
            "{doc:?}"
        );
    }
}

/// Each node of `text`'s tree, in order, as its kind and the text its
/// position slices from `text`; every position's line and column checked
/// against its offset.
fn node_sources(text: &str) -> Vec<String> {
    let tree = super::tree(&Parser::new(), text, true);
    assert_eq!(tree.source, text);
    let mut out = Vec::new();
    let mut stack: Vec<&mdast::Node> = vec![&tree.root];
    while let Some(node) = stack.pop() {
        let position = node.position().expect("a position");
        for point in [&position.start, &position.end] {
            let before = &text[..point.offset];
            let line_start = before.rfind('\n').map_or(0, |i| i + 1);
            assert_eq!(point.line, before.matches('\n').count() + 1, "{node:?}");
            assert_eq!(point.column, point.offset - line_start + 1, "{node:?}");
        }
        let debug = format!("{node:?}");
        let kind = debug.split([' ', '(']).next().unwrap_or_default();
        out.push(format!(
            "{kind}: {}",
            &text[position.start.offset..position.end.offset]
        ));
        if let Some(children) = node.children() {
            stack.extend(children.iter().rev());
        }
    }
    out
}

#[test]
fn positions_are_offsets_in_the_text_given() {
    // Marks beside the emphasis and the escapes of prose `$` are inserted
    // before parsing; the positions leave them out.
    let text = "**涨幅：**5%，中**“引号”**中\n\ncosts $5 and **$10：**涨";
    assert_eq!(
        node_sources(text),
        vec![
            format!("Root: {text}"),
            "Paragraph: **涨幅：**5%，中**“引号”**中".to_owned(),
            "Strong: **涨幅：**".to_owned(),
            "Text: 涨幅：".to_owned(),
            "Text: 5%，中".to_owned(),
            "Strong: **“引号”**".to_owned(),
            "Text: “引号”".to_owned(),
            "Text: 中".to_owned(),
            "Paragraph: costs $5 and **$10：**涨".to_owned(),
            "Text: costs $5 and ".to_owned(),
            "Strong: **$10：**".to_owned(),
            "Text: $10：".to_owned(),
            "Text: 涨".to_owned(),
        ]
    );
    // A plugin reads the text given.
    struct Sources(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
    impl MarkdownPlugin for Sources {
        fn name(&self) -> &str {
            "sources"
        }
        fn inline(&self, node: &mdast::Node, cx: &mut ParseContext<'_>) -> Option<Inline> {
            assert!(!cx.source().contains('\u{FDD0}'));
            if let mdast::Node::Strong(_) = node {
                let source = cx.node_source(node).unwrap_or_default().to_owned();
                self.0.lock().unwrap().push(source);
            }
            None
        }
    }
    let sources = std::sync::Arc::default();
    Parser::new()
        .plugin(Sources(std::sync::Arc::clone(&sources)))
        .markdown("中**“引号”**中，**涨幅：**5%");
    assert_eq!(*sources.lock().unwrap(), vec!["**“引号”**", "**涨幅：**"]);
}

#[test]
fn bare_urls_end_at_cjk_text() {
    let url = |url: &str| link(url, vec![t(url)]);
    assert_eq!(
        blocks("https://example.com。下一句"),
        vec![p(vec![url("https://example.com"), t("。下一句")])]
    );
    assert_eq!(
        blocks("详见 https://a.dev/docs，然后看www.b.dev"),
        vec![p(vec![
            t("详见 "),
            url("https://a.dev/docs"),
            t("，然后看www.b.dev"),
        ])]
    );
    assert_eq!(
        blocks("www.a.dev很好"),
        vec![p(vec![
            link("http://www.a.dev", vec![t("www.a.dev")]),
            t("很好")
        ])]
    );
    // Curly quotes, trailing punctuation, a second URL after CJK text.
    assert_eq!(
        blocks("见“https://a.dev/x”。或 https://b.dev.。"),
        vec![p(vec![
            t("见“"),
            url("https://a.dev/x"),
            t("”。或 "),
            url("https://b.dev"),
            t(".。"),
        ])]
    );
    assert_eq!(
        blocks("https://a.dev中https://b.dev"),
        vec![p(vec![url("https://a.dev"), t("中"), url("https://b.dev")])]
    );
    // Emphasis closing after the URL.
    assert_eq!(
        blocks("**来源：https://x.dev**。后面"),
        vec![p(vec![
            strong(vec![t("来源："), url("https://x.dev")]),
            t("。后面"),
        ])]
    );
    // Emphasis after the CJK text that ends the URL.
    assert_eq!(
        blocks("访问https://a.dev获取**数据**"),
        vec![p(vec![
            t("访问"),
            url("https://a.dev"),
            t("获取"),
            strong(vec![t("数据")]),
        ])]
    );
    // A path keeps its CJK characters and ends at CJK punctuation; angle
    // brackets and links keep the whole URL.
    assert_eq!(
        blocks("https://zh.wikipedia.org/wiki/中文"),
        vec![p(vec![url("https://zh.wikipedia.org/wiki/中文")])]
    );
    assert_eq!(
        blocks("见https://zh.wikipedia.org/wiki/中文（维基）。"),
        vec![p(vec![
            t("见"),
            url("https://zh.wikipedia.org/wiki/中文"),
            t("（维基）。"),
        ])]
    );
    assert_eq!(
        blocks("<https://zh.wikipedia.org/wiki/中文> [维基](https://zh.wikipedia.org/wiki/中文)"),
        vec![p(vec![
            url("https://zh.wikipedia.org/wiki/中文"),
            t(" "),
            link("https://zh.wikipedia.org/wiki/中文", vec![t("维基")]),
        ])]
    );
    // Code keeps its text; positions are offsets in the text given.
    assert_eq!(
        blocks("`https://a.dev中`"),
        vec![p(vec![code("https://a.dev中")])]
    );
    assert_eq!(
        node_sources("https://example.com。下一句"),
        vec![
            "Root: https://example.com。下一句",
            "Paragraph: https://example.com。下一句",
            "Link: https://example.com",
            "Text: https://example.com",
            "Text: 。下一句",
        ]
    );
}

#[test]
fn bare_urls_beside_latin_text_are_githubs() {
    let url = |url: &str| link(url, vec![t(url)]);
    assert_eq!(
        blocks(
            "See https://example.com/a?b#c. Or www.example.com/path, (https://x.dev/a_(b)) café"
        ),
        vec![p(vec![
            t("See "),
            url("https://example.com/a?b#c"),
            t(". Or "),
            link(
                "http://www.example.com/path",
                vec![t("www.example.com/path")]
            ),
            t(", ("),
            url("https://x.dev/a_(b)"),
            t(") café"),
        ])]
    );
    assert_eq!(
        blocks("https://a.dev/é/ü"),
        vec![p(vec![url("https://a.dev/é/ü")])]
    );
}

#[test]
fn bare_urls_in_link_text_are_text() {
    // Links do not contain other links (GFM): a URL written as a link's
    // text is that text, at any depth, from a reference or `<a>` too.
    assert_eq!(
        blocks("[https://a.com](https://b.com)"),
        vec![p(vec![link("https://b.com", vec![t("https://a.com")])])]
    );
    assert_eq!(
        blocks("[see **www.a.com** 中文](https://b.com)"),
        vec![p(vec![link(
            "https://b.com",
            vec![t("see "), strong(vec![t("www.a.com")]), t(" 中文")]
        )])]
    );
    assert_eq!(
        blocks("[https://a.com][r]\n\n[r]: https://b.com"),
        vec![p(vec![link("https://b.com", vec![t("https://a.com")])])]
    );
    assert_eq!(
        blocks("<a href=\"https://b.com\">https://a.com</a>"),
        vec![p(vec![link("https://b.com", vec![t("https://a.com")])])]
    );
}

#[test]
fn emphasis_beside_latin_text_is_commonmarks() {
    // CommonMark's examples, unchanged.
    assert_eq!(blocks("a**\"foo\"**"), vec![p(vec![t("a**\"foo\"**")])]);
    assert_eq!(blocks("a*\"foo\"*"), vec![p(vec![t("a*\"foo\"*")])]);
    assert_eq!(blocks("__foo__bar"), vec![p(vec![t("__foo__bar")])]);
    assert_eq!(
        blocks("foo**bar**"),
        vec![p(vec![t("foo"), strong(vec![t("bar")])])]
    );
    assert_eq!(
        blocks("**foo \"*bar*\" foo**"),
        vec![p(vec![strong(vec![
            t("foo \""),
            em(vec![t("bar")]),
            t("\" foo"),
        ])])]
    );
    assert_eq!(blocks("naïve**“q”**x"), vec![p(vec![t("naïve**“q”**x")])]);
    assert_eq!(
        blocks("**bold**text a*b*c"),
        vec![p(vec![
            strong(vec![t("bold")]),
            t("text a"),
            em(vec![t("b")]),
            t("c"),
        ])]
    );
}

#[test]
fn soft_and_hard_breaks() {
    assert_eq!(
        blocks("one\ntwo  \nthree\\\nfour"),
        vec![p(vec![
            t("one two"),
            Inline::Break,
            t("three"),
            Inline::Break,
            t("four"),
        ])]
    );
    assert_eq!(
        Parser::new()
            .options(MarkdownOptions {
                preserve_line_breaks: true,
                ..options()
            })
            .markdown("one\ntwo\n*three\nfour*")
            .blocks,
        vec![p(vec![
            t("one"),
            Inline::Break,
            t("two"),
            Inline::Break,
            em(vec![t("three"), Inline::Break, t("four")]),
        ])]
    );
    // Unresolved references and non-tag HTML preserve line breaks too.
    assert_eq!(
        Parser::new()
            .options(MarkdownOptions {
                preserve_line_breaks: true,
                html: false,
                ..options()
            })
            .markdown("[missing\nref] <raw\ntag>")
            .blocks,
        vec![p(vec![
            t("[missing"),
            Inline::Break,
            t("ref] <raw"),
            Inline::Break,
            t("tag>"),
        ])]
    );
    // CRLF reads as LF.
    assert_eq!(blocks("a\r\nb\r\n\r\nc"), blocks("a\nb\n\nc"));
    assert_eq!(
        Parser::new()
            .options(MarkdownOptions {
                preserve_line_breaks: true,
                ..options()
            })
            .markdown("a\r\nb")
            .blocks,
        vec![p(vec![t("a"), Inline::Break, t("b")])]
    );
    // Multiline Setext headings (soft or hard break) keep their default content and anchor.
    assert_eq!(
        Parser::new()
            .options(MarkdownOptions {
                preserve_line_breaks: true,
                ..options()
            })
            .markdown("Getting\nstarted\n-------")
            .blocks,
        vec![Block::Heading {
            level: 2,
            content: vec![t("Getting started")],
            anchor: Some("getting-started".into()),
            align: ColumnAlign::None,
        }]
    );
    for preserve in [false, true] {
        assert_eq!(
            Parser::new()
                .options(MarkdownOptions {
                    preserve_line_breaks: preserve,
                    ..options()
                })
                .markdown("Getting  \nstarted\n-------")
                .blocks,
            vec![Block::Heading {
                level: 2,
                content: vec![t("Getting"), Inline::Break, t("started")],
                anchor: Some("gettingstarted".into()),
                align: ColumnAlign::None,
            }]
        );
    }
}

#[test]
fn headings_and_anchors() {
    assert_eq!(
        blocks("# Intro\n\nIntro\n=====\n\n## Intro\n\nSub\n---\n\n###### Getting *started*!"),
        vec![
            heading(1, "Intro", "intro"),
            heading(1, "Intro", "intro-1"),
            heading(2, "Intro", "intro-2"),
            heading(2, "Sub", "sub"),
            Block::Heading {
                level: 6,
                content: vec![t("Getting "), em(vec![t("started")]), t("!")],
                anchor: Some("getting-started".into()),
                align: ColumnAlign::None,
            },
        ]
    );
}

#[test]
fn links_images_and_references() {
    let source = "[a](https://a.com \"T\") [b][ref] [ref] ![i](i.png) ![r][img] <https://auto.dev> www.x.com x@y.com [none]\n\n[ref]: https://ref.dev\n[img]: r.png \"R\"";
    assert_eq!(
        blocks(source),
        vec![p(vec![
            Inline::Link {
                url: "https://a.com".into(),
                title: Some("T".into()),
                content: vec![t("a")],
            },
            t(" "),
            link("https://ref.dev", vec![t("b")]),
            t(" "),
            link("https://ref.dev", vec![t("ref")]),
            t(" "),
            Inline::Image(Image {
                src: "i.png".into(),
                alt: "i".into(),
                title: None,
                ..Image::default()
            }),
            t(" "),
            Inline::Image(Image {
                src: "r.png".into(),
                alt: "r".into(),
                title: Some("R".into()),
                ..Image::default()
            }),
            t(" "),
            link("https://auto.dev", vec![t("https://auto.dev")]),
            t(" "),
            link("http://www.x.com", vec![t("www.x.com")]),
            t(" "),
            link("mailto:x@y.com", vec![t("x@y.com")]),
            t(" [none]"),
        ])]
    );
}

#[test]
fn links_and_images_can_be_left_out() {
    let source = "[a](https://a.com) [b][ref] ![i](i.png) [![linked](i.png)](https://x.y) <a href=\"https://h.dev\">**html**</a> <img src=\"x.png\" alt=\"Alt\">\n\n[ref]: https://ref.dev";
    let parser = Parser::new().options(MarkdownOptions {
        links: false,
        images: false,
        ..options()
    });
    // A link is its text, an image its `alt` text; what is around them
    // stays as it is.
    assert_eq!(
        parser.markdown(source).blocks,
        vec![p(vec![
            t("a b i linked "),
            strong(vec![t("html")]),
            t(" Alt"),
        ])]
    );
}

#[test]
fn images_off_keeps_their_links() {
    let parser = Parser::new().options(MarkdownOptions {
        images: false,
        ..options()
    });
    assert_eq!(
        parser.markdown("[![alt](i.png)](https://x.y)").blocks,
        vec![p(vec![link("https://x.y", vec![t("alt")])])]
    );
    // A reference image too.
    assert_eq!(
        parser.markdown("![r][img]\n\n[img]: r.png").blocks,
        vec![p(vec![t("r")])]
    );
}

#[test]
fn links_off_keeps_their_images() {
    let parser = Parser::new().options(MarkdownOptions {
        links: false,
        ..options()
    });
    assert_eq!(
        parser.markdown("[![alt](i.png)](https://x.y)").blocks,
        vec![p(vec![Inline::Image(Image {
            alt: "alt".into(),
            ..Image::new("i.png")
        })])]
    );
}

#[test]
fn entities_are_decoded() {
    assert_eq!(
        blocks("a &amp; b &copy; &#65;"),
        vec![p(vec![t("a & b © A")])]
    );
}

#[test]
fn quotes_and_alerts() {
    assert_eq!(
        blocks("> quoted\n> > nested"),
        vec![Block::Blockquote {
            children: vec![
                p(vec![t("quoted")]),
                Block::Blockquote {
                    children: vec![p(vec![t("nested")])],
                    alert: None,
                },
            ],
            alert: None,
        }]
    );
    assert_eq!(
        blocks("> [!NOTE]\n> Useful **info**.\n\n> [!warning]\n\n> [!TIP]\n> \n> Para"),
        vec![
            Block::Blockquote {
                children: vec![p(vec![t("Useful "), strong(vec![t("info")]), t(".")])],
                alert: Some(Alert::Note),
            },
            Block::Blockquote {
                children: vec![],
                alert: Some(Alert::Warning),
            },
            Block::Blockquote {
                children: vec![p(vec![t("Para")])],
                alert: Some(Alert::Tip),
            },
        ]
    );
    // Not alone on its line, unknown, or turned off: a quote.
    for (source, options) in [
        ("> [!NOTE] inline", options()),
        ("> [!OTHER]\n> x", options()),
        (
            "> [!NOTE]\n> x",
            MarkdownOptions {
                alerts: false,
                ..options()
            },
        ),
    ] {
        let doc = Parser::new().options(options).markdown(source);
        assert!(
            matches!(&doc.blocks[0], Block::Blockquote { alert: None, .. }),
            "{source}: {doc:?}"
        );
    }
}

#[test]
fn lists() {
    assert_eq!(
        blocks("- a\n- b\n  1. c\n\n3. x\n4. y\n\n   z\n\n- [ ] todo\n- [x] done"),
        vec![
            Block::List {
                ordered: false,
                start: 1,
                loose: false,
                items: vec![
                    item(vec![p(vec![t("a")])]),
                    item(vec![
                        p(vec![t("b")]),
                        Block::List {
                            ordered: true,
                            start: 1,
                            loose: false,
                            items: vec![item(vec![p(vec![t("c")])])],
                        },
                    ]),
                ],
            },
            Block::List {
                ordered: true,
                start: 3,
                loose: true,
                items: vec![
                    item(vec![p(vec![t("x")])]),
                    item(vec![p(vec![t("y")]), p(vec![t("z")])]),
                ],
            },
            Block::List {
                ordered: false,
                start: 1,
                loose: false,
                items: vec![
                    ListItem {
                        checked: Some(false),
                        children: vec![p(vec![t("todo")])],
                    },
                    ListItem {
                        checked: Some(true),
                        children: vec![p(vec![t("done")])],
                    },
                ],
            },
        ]
    );
}

#[test]
fn code_blocks_and_rules() {
    assert_eq!(
        blocks(
            "```rust title=\"main.rs\"\nfn main() {}\n```\n\n    indented\n\n***\n\n~~~\nplain\n~~~"
        ),
        vec![
            Block::CodeBlock(CodeBlock {
                language: Some("rust".into()),
                meta: Some("title=\"main.rs\"".into()),
                code: "fn main() {}".into(),
                ..Default::default()
            }),
            Block::CodeBlock(CodeBlock::new(None, "indented")),
            Block::Rule,
            Block::CodeBlock(CodeBlock::new(None, "plain")),
        ]
    );
    // An unclosed fence runs to the end.
    assert_eq!(
        blocks("```js\nlet a"),
        vec![Block::CodeBlock(CodeBlock::new(Some("js".into()), "let a"))]
    );
}

#[test]
fn tables() {
    assert_eq!(
        blocks("| a | b | c |\n|:--|:-:|--:|\n| 1 | **2** |\n| x | y | z | extra |"),
        vec![Block::Table(Table {
            align: vec![ColumnAlign::Left, ColumnAlign::Center, ColumnAlign::Right],
            head: vec![
                TableCell::new(vec![t("a")]),
                TableCell::new(vec![t("b")]),
                TableCell::new(vec![t("c")]),
            ],
            rows: vec![
                vec![
                    TableCell::new(vec![t("1")]),
                    TableCell::new(vec![strong(vec![t("2")])]),
                    TableCell::default(),
                ],
                vec![
                    TableCell::new(vec![t("x")]),
                    TableCell::new(vec![t("y")]),
                    TableCell::new(vec![t("z")]),
                ],
            ],
        })]
    );
}

#[test]
fn footnotes_numbered_by_first_reference() {
    let doc = md(
        "B[^b] A[^a] B again[^b]\n\n[^a]: Note A[^c]\n[^b]: Note B\n[^c]: Note C\n[^unused]: Never",
    );
    assert_eq!(
        doc.blocks,
        vec![p(vec![
            t("B"),
            Inline::FootnoteReference {
                label: "b".into(),
                index: 1
            },
            t(" A"),
            Inline::FootnoteReference {
                label: "a".into(),
                index: 2
            },
            t(" B again"),
            Inline::FootnoteReference {
                label: "b".into(),
                index: 1
            },
        ])]
    );
    assert_eq!(
        doc.footnotes,
        vec![
            Footnote {
                label: "b".into(),
                index: 1,
                children: vec![p(vec![t("Note B")])],
            },
            Footnote {
                label: "a".into(),
                index: 2,
                children: vec![p(vec![
                    t("Note A"),
                    Inline::FootnoteReference {
                        label: "c".into(),
                        index: 3
                    }
                ])],
            },
            Footnote {
                label: "c".into(),
                index: 3,
                children: vec![p(vec![t("Note C")])],
            },
        ]
    );
}

#[test]
fn math() {
    assert_eq!(
        blocks(
            "Euler: $e^{i\\pi}+1=0$ and $$x$$.\n\n$$\n\\int_0^1 x\\,dx\n$$\n\n```math\na^2\n```"
        ),
        vec![
            p(vec![
                t("Euler: "),
                Inline::Math {
                    tex: "e^{i\\pi}+1=0".into()
                },
                t(" and "),
                Inline::Math { tex: "x".into() },
                t("."),
            ]),
            Block::Math {
                tex: "\\int_0^1 x\\,dx".into()
            },
            Block::Math { tex: "a^2".into() },
        ]
    );
    // Prices are prose.
    assert_eq!(
        blocks("It costs $5 and $10, or $x$."),
        vec![p(vec![
            t("It costs $5 and $10, or "),
            Inline::Math { tex: "x".into() },
            t("."),
        ])]
    );
    assert_eq!(
        blocks("Between $1 and *$2*"),
        vec![p(vec![t("Between $1 and "), em(vec![t("$2")])])]
    );
    // Turned off: text.
    let doc = Parser::new()
        .options(MarkdownOptions {
            math: false,
            ..options()
        })
        .markdown("$x$\n\n```math\na\n```");
    assert_eq!(
        doc.blocks,
        vec![
            p(vec![t("$x$")]),
            Block::CodeBlock(CodeBlock::new(Some("math".into()), "a"))
        ]
    );
}

#[test]
fn tex_delimiters() {
    assert_eq!(
        blocks(
            "Euler \\(e^{i\\pi} + 1 = 0\\), inline \\[x\\].\n\n\\[\n\\int_0^1 x\\,dx\n\\]\n\nAfter `\\(code\\)`"
        ),
        vec![
            p(vec![
                t("Euler "),
                Inline::Math {
                    tex: "e^{i\\pi} + 1 = 0".into()
                },
                t(", inline "),
                Inline::Math { tex: "x".into() },
                t("."),
            ]),
            Block::Math {
                tex: "\\int_0^1 x\\,dx".into()
            },
            p(vec![t("After "), code("\\(code\\)")]),
        ]
    );
    // In a list item and a quote.
    assert_eq!(
        blocks("> \\[ a^2 \\]"),
        vec![Block::Blockquote {
            children: vec![Block::Math { tex: "a^2".into() }],
            alert: None,
        }]
    );
    // In a fence: code.
    assert_eq!(
        blocks("```\n\\(x\\)\n```"),
        vec![Block::CodeBlock(CodeBlock::new(None, "\\(x\\)"))]
    );
    // Math off: escaped parentheses, as Markdown reads them.
    let doc = Parser::new()
        .options(MarkdownOptions {
            math: false,
            ..options()
        })
        .markdown("\\(x\\)");
    assert_eq!(doc.blocks, vec![p(vec![t("(x)")])]);
    // Streamed: closed while open.
    let doc = Parser::new()
        .options(MarkdownOptions {
            streaming: true,
            ..options()
        })
        .markdown("So \\(x^2 + y");
    assert_eq!(
        doc.blocks,
        vec![p(vec![
            t("So "),
            Inline::Math {
                tex: "x^2 + y".into()
            }
        ])]
    );
}

/// A closing fence is followed by spaces or tabs only (CommonMark): after
/// a no-break space or an ideographic space the line is content, so the
/// TeX rewrite and the streaming repair leave the code after it as written.
#[test]
fn fence_closer_with_unicode_space_is_content() {
    let streamed = Parser::new().options(MarkdownOptions {
        streaming: true,
        ..options()
    });
    for space in ['\u{a0}', '\u{3000}'] {
        let code = format!("a\n```{space}\n\\(x\\) **b");
        let expected = vec![Block::CodeBlock(CodeBlock::new(None, &code))];
        let source = format!("```\n{code}\n```\n");
        assert_eq!(super::latex::rewrite(&source), source.as_str());
        assert_eq!(blocks(&source), expected, "{space:?}");
        assert_eq!(streamed.markdown(&source).blocks, expected, "{space:?}");
        // Still open: the code runs to the end, repaired as written.
        let open = format!("```\n{code}");
        assert_eq!(super::streaming::repair_streaming(&open), open.as_str());
        assert_eq!(streamed.markdown(&open).blocks, expected, "{space:?}");
    }
}

#[test]
fn escaped_brackets_are_text() {
    // Reference numbers written with escaped brackets: text, not display
    // formulas.
    assert_eq!(blocks("\\[1\\]\\[3\\]"), vec![p(vec![t("[1][3]")])]);
    assert_eq!(
        blocks("增长较快\\[1\\]\\[3\\]，见\\[注\\]。"),
        vec![p(vec![t("增长较快[1][3]，见[注]。")])]
    );
    // A formula in the same brackets.
    assert_eq!(blocks("\\[x^2\\]"), vec![Block::Math { tex: "x^2".into() }]);
}

#[test]
fn frontmatter() {
    let source = "---\ntitle: Hi\n---\n# Body";
    let doc = Parser::new()
        .options(MarkdownOptions {
            frontmatter: true,
            ..options()
        })
        .markdown(source);
    assert_eq!(
        doc.blocks,
        vec![
            Block::Custom(CustomNode::new("frontmatter").with_text("title: Hi")),
            heading(1, "Body", "body"),
        ]
    );
    // Off: a rule and a heading.
    assert_eq!(blocks(source)[0], Block::Rule);
}

/// Front matter that nothing closes is a rule and the Markdown after it, as
/// without the option.
#[test]
fn frontmatter_that_nothing_closes() {
    for source in ["---\n   1. item\n> # Head", "---\ntext\n- a\n- b"] {
        let doc = Parser::new()
            .options(MarkdownOptions {
                frontmatter: true,
                ..options()
            })
            .markdown(source);
        assert_eq!(doc.blocks[0], Block::Rule, "{source:?}");
        assert_eq!(doc.blocks, blocks(source), "{source:?}");
    }
}

#[test]
fn html_in_markdown() {
    let doc = md("Press <kbd>Ctrl</kbd> + <b>x</b>, E=mc<sup>2</sup><br>next");
    let [Block::Paragraph { content, .. }] = doc.blocks.as_slice() else {
        panic!("{doc:?}");
    };
    assert_eq!(content[0], t("Press "));
    assert!(
        content.contains(&Inline::Keyboard {
            text: "Ctrl".into()
        }),
        "{content:?}"
    );
    assert!(content.contains(&strong(vec![t("x")])), "{content:?}");
    assert!(
        content.contains(&Inline::Superscript {
            content: vec![t("2")]
        }),
        "{content:?}"
    );
    assert!(content.contains(&Inline::Break), "{content:?}");

    // Flow HTML with Markdown between its tags.
    let doc = md("<details>\n<summary>More</summary>\n\nHidden **text**\n\n</details>\n\nAfter");
    assert_eq!(
        doc.blocks,
        vec![
            Block::Details {
                open: false,
                summary: vec![t("More")],
                children: vec![p(vec![t("Hidden "), strong(vec![t("text")])])],
            },
            p(vec![t("After")]),
        ]
    );

    // Turned off: text.
    let doc = Parser::new()
        .options(MarkdownOptions {
            html: false,
            ..options()
        })
        .markdown("a <b>x</b>\n\n<div>\nblock\n</div>");
    assert_eq!(
        doc.blocks,
        vec![
            p(vec![t("a <b>x</b>")]),
            p(vec![
                t("<div>"),
                Inline::Break,
                t("block"),
                Inline::Break,
                t("</div>")
            ]),
        ]
    );
}

#[test]
fn closing_tags_right_above_other_html_close_their_elements() {
    let details = |summary: &str, children: Vec<Block>| Block::Details {
        open: false,
        summary: vec![t(summary)],
        children,
    };
    // One section after another with no blank line between them, in a quote
    // too, and text right under the last.
    let source = "<details>\n<summary>A</summary>\n\ntext A\n\n</details>\n<details>\n<summary>B</summary>\n\ntext B\n\n</details>\nAfter";
    let sections = vec![
        details("A", vec![p(vec![t("text A")])]),
        details("B", vec![p(vec![t("text B")])]),
        p(vec![t("After")]),
    ];
    assert_eq!(blocks(source), sections);
    assert_eq!(
        blocks(&format!("> {}", source.replace('\n', "\n> "))),
        vec![Block::Blockquote {
            children: sections,
            alert: None,
        }]
    );
    // Sections in each other, closed on lines in a row.
    assert_eq!(
        blocks(
            "<details>\n<summary>Outer</summary>\n\n<details>\n<summary>Inner</summary>\n\ntext\n\n</details>\n</details>\n\nAfter"
        ),
        vec![
            details("Outer", vec![details("Inner", vec![p(vec![t("text")])])]),
            p(vec![t("After")]),
        ]
    );
    // An aligned block likewise.
    assert_eq!(
        blocks("<div align=\"center\">\n\none\n\n</div>\n<div align=\"right\">\n\ntwo\n\n</div>"),
        vec![
            Block::Paragraph {
                content: vec![t("one")],
                align: ColumnAlign::Center,
            },
            Block::Paragraph {
                content: vec![t("two")],
                align: ColumnAlign::Right,
            },
        ]
    );

    // The nodes are where they are written (what a plugin reads).
    let source = "> </details>\n>  </div> <div>\n> x";
    let tree = super::tree(&Parser::new(), source, true);
    let quote = &tree.root.children().expect("blocks")[0];
    let written: Vec<&str> = quote
        .children()
        .expect("blocks")
        .iter()
        .map(|node| {
            let position = node.position().expect("a position");
            &source[position.start.offset..position.end.offset]
        })
        .collect();
    assert_eq!(written, ["</details>", "</div>", "<div>\n> x"]);
}

#[test]
fn tags_of_no_element_are_text() {
    // Not HTML's elements: the tags show as written.
    assert_eq!(
        blocks("美股 <US tech> 板块与 <公司名> 都涨了"),
        vec![p(vec![t("美股 <US tech> 板块与 <公司名> 都涨了")])]
    );
    assert_eq!(
        blocks("a <Foo bar>b</Foo> c"),
        vec![p(vec![t("a <Foo bar>b</Foo> c")])]
    );
    // Alone on its line: the tag is text, the lines after it Markdown.
    assert_eq!(
        blocks("<US tech>\n**涨了** 2%\n\nNext"),
        vec![
            p(vec![t("<US tech> "), strong(vec![t("涨了")]), t(" 2%")]),
            p(vec![t("Next")]),
        ]
    );
    // HTML's elements, any case, and comments read as before.
    assert_eq!(
        blocks("x <B>y</B> <!-- hidden --> z"),
        blocks("x <b>y</b> <!-- hidden --> z")
    );
    assert_eq!(
        blocks("x <b>y</b>"),
        vec![p(vec![t("x "), strong(vec![t("y")])])]
    );
    // A `tag` extension's element is read as the extension.
    let doc = Parser::new()
        .extension(MarkdownExtension::tag("ticker", "Ticker"))
        .markdown("Buy <Ticker sym=\"AAPL\">Apple</Ticker> now");
    let [Block::Paragraph { content, .. }] = doc.blocks.as_slice() else {
        panic!("{doc:?}");
    };
    assert!(
        content
            .iter()
            .any(|i| matches!(i, Inline::Custom(node) if node.name == "ticker")),
        "{content:?}"
    );
}

#[test]
fn mdx() {
    let parser = Parser::new()
        .options(MarkdownOptions {
            mdx: true,
            ..options()
        })
        .extension(MarkdownExtension::tag("callout", "Callout"));
    let doc = parser.markdown(
        "<Callout kind=\"tip\" open n={1 + 1}>\n  Some *text*\n</Callout>\n\nHi <Badge tone='x'>New</Badge> {name}\n\n{flow}\n\n<>\nfrag\n</>",
    );
    assert_eq!(
        doc.blocks,
        vec![
            Block::Custom(CustomNode {
                name: "callout".into(),
                attributes: [("kind", "tip"), ("open", "true"), ("n", "1 + 1")]
                    .into_iter()
                    .map(|(k, v)| (k.into(), v.into()))
                    .collect(),
                text: "Some text".into(),
                children: vec![p(vec![t("Some "), em(vec![t("text")])])],
                ..CustomNode::default()
            }),
            p(vec![
                t("Hi "),
                Inline::Custom(CustomNode {
                    name: "Badge".into(),
                    attributes: [("tone".into(), "x".into())].into_iter().collect(),
                    text: "New".into(),
                    content: vec![t("New")],
                    ..CustomNode::default()
                }),
                t(" "),
                Inline::Custom(CustomNode::new("expression").with_text("name")),
            ]),
            Block::Custom(CustomNode::new("expression").with_text("flow")),
            p(vec![t("frag")]),
        ]
    );
    // JSX not closed yet: read as Markdown.
    let doc = parser.markdown("Text <Callout");
    assert_eq!(doc.blocks.len(), 1);
}

#[test]
fn language_extension() {
    let doc = Parser::new()
        .extension(MarkdownExtension::language("chart", "Chart"))
        .markdown("```chart {\"w\":1}\nbar 1 2\n```\n\n```rust\nx\n```");
    assert_eq!(
        doc.blocks,
        vec![
            Block::Custom(
                CustomNode::new("chart")
                    .with_text("bar 1 2")
                    .with_attribute("meta", "{\"w\":1}")
            ),
            Block::CodeBlock(CodeBlock::new(Some("rust".into()), "x")),
        ]
    );
}

#[test]
fn pattern_extension() {
    let doc = Parser::new()
        .extension(MarkdownExtension::pattern("mention", r"@(\w+)"))
        .markdown("# Hi @ann\n\n**@bo** `@code` [@link](u) | x |\n\n| @c |\n|--|\n| @d |");
    let mention = |name: &str| {
        Inline::Custom(
            CustomNode::new("mention")
                .with_text(format!("@{name}"))
                .with_attribute("1", name),
        )
    };
    assert_eq!(
        doc.blocks,
        vec![
            Block::Heading {
                level: 1,
                content: vec![t("Hi "), mention("ann")],
                anchor: Some("hi-ann".into()),
                align: ColumnAlign::None,
            },
            p(vec![
                strong(vec![mention("bo")]),
                t(" "),
                code("@code"),
                t(" "),
                link("u", vec![t("@link")]),
                t(" | x |"),
            ]),
            Block::Table(Table {
                align: vec![ColumnAlign::None],
                head: vec![TableCell::new(vec![mention("c")])],
                rows: vec![vec![TableCell::new(vec![mention("d")])]],
            }),
        ]
    );
}

#[test]
fn container_extension() {
    let parser = Parser::new()
        .extension(MarkdownExtension::container("note", "note"))
        .extension(MarkdownExtension::pattern("mention", r"@\w+"));
    let doc = parser.markdown(
        "Intro[^1]\n\n:::note[Heads up]{kind=tip .wide}\nInside **bold** @x\n\n```\n:::\n```\n:::\n\n:::other\nstays\n:::\n\n[^1]: Foot",
    );
    assert_eq!(
        doc.blocks,
        vec![
            p(vec![
                t("Intro"),
                Inline::FootnoteReference {
                    label: "1".into(),
                    index: 1
                }
            ]),
            Block::Custom(CustomNode {
                name: "note".into(),
                attributes: [("label", "Heads up"), ("kind", "tip"), ("class", "wide")]
                    .into_iter()
                    .map(|(k, v)| (k.into(), v.into()))
                    .collect(),
                children: vec![
                    p(vec![
                        t("Inside "),
                        strong(vec![t("bold")]),
                        t(" "),
                        Inline::Custom(CustomNode::new("mention").with_text("@x")),
                    ]),
                    Block::CodeBlock(CodeBlock::new(None, ":::")),
                ],
                ..CustomNode::default()
            }),
            p(vec![t(":::other stays :::")]),
        ]
    );
    assert_eq!(doc.footnotes.len(), 1);
}

/// Inline code starting with `=` is a formula of the plugin's.
struct Formulas;

impl MarkdownPlugin for Formulas {
    fn name(&self) -> &str {
        "formulas"
    }

    fn inline(&self, node: &mdast::Node, cx: &mut ParseContext<'_>) -> Option<Inline> {
        let mdast::Node::InlineCode(code) = node else {
            return None;
        };
        let formula = code.value.strip_prefix('=')?;
        assert!(cx.node_source(node).is_some_and(|s| s.starts_with('`')));
        Some(Inline::Custom(
            CustomNode::new("formula").with_text(formula),
        ))
    }

    fn block(&self, node: &mdast::Node, cx: &mut ParseContext<'_>) -> Option<Block> {
        let mdast::Node::Blockquote(quote) = node else {
            return None;
        };
        // Read the children as the parser would, inside a node of its own.
        let children = cx.blocks(&quote.children);
        Some(Block::Custom(
            CustomNode::new("aside").with_children(children),
        ))
    }
}

#[test]
fn plugins() {
    let doc = Parser::new()
        .plugin(Formulas)
        .markdown("Sum `=A1+B1` and `code`\n\n> quoted `=x`");
    assert_eq!(
        doc.blocks,
        vec![
            p(vec![
                t("Sum "),
                Inline::Custom(CustomNode::new("formula").with_text("A1+B1")),
                t(" and "),
                code("code"),
            ]),
            Block::Custom(CustomNode::new("aside").with_children(vec![p(vec![
                t("quoted "),
                Inline::Custom(CustomNode::new("formula").with_text("x")),
            ])])),
        ]
    );
}

#[test]
fn streaming() {
    let parser = Parser::new().options(MarkdownOptions {
        streaming: true,
        ..options()
    });
    assert_eq!(
        parser.markdown("Some **bold").blocks,
        vec![p(vec![t("Some "), strong(vec![t("bold")])])]
    );
    assert_eq!(
        parser.markdown("See [docs](https://exa").blocks,
        vec![p(vec![t("See docs")])]
    );
    assert_eq!(
        parser.markdown("Run `cargo").blocks,
        vec![p(vec![t("Run "), code("cargo")])]
    );
    assert_eq!(
        parser.markdown("| a | b |\n| -").blocks,
        vec![Block::Table(Table {
            align: vec![ColumnAlign::None, ColumnAlign::None],
            head: vec![TableCell::new(vec![t("a")]), TableCell::new(vec![t("b")])],
            rows: vec![],
        })]
    );
    // Without the option, as written.
    assert_eq!(md("Some **bold").blocks, vec![p(vec![t("Some **bold")])]);
}

#[test]
fn streamed_reference_brackets_and_unknown_tags_stay_text() {
    // Every prefix of a streamed reply: reference numbers in escaped
    // brackets never flash as a formula, and words in an unknown tag never
    // vanish once their `>` has arrived.
    let parser = Parser::new().options(MarkdownOptions {
        streaming: true,
        ..options()
    });
    for source in [
        "增长较快\\[1\\]\\[3\\]，见 <US tech> 板块",
        "\\[1\\] \\[3\\]",
        "<foo> and <US tech>\nnext",
    ] {
        for (end, _) in source.char_indices().skip(1).chain([(source.len(), ' ')]) {
            let prefix = &source[..end];
            let doc = parser.markdown(prefix);
            let debug = format!("{:?}", doc.blocks);
            assert!(!debug.contains("Math"), "{prefix:?}: {debug}");
            let text = doc.plain_text();
            for tag in ["<US tech>", "<foo>"] {
                if prefix.contains(tag) {
                    assert!(text.contains(tag), "{prefix:?}: {text:?}");
                }
            }
        }
    }
    // Finished, the same text.
    assert_eq!(
        blocks("增长较快\\[1\\]\\[3\\]，见 <US tech> 板块"),
        vec![p(vec![t("增长较快[1][3]，见 <US tech> 板块")])]
    );
    assert_eq!(blocks("\\[1\\] \\[3\\]"), vec![p(vec![t("[1] [3]")])]);
    assert_eq!(blocks("<foo> x"), vec![p(vec![t("<foo> x")])]);
}

#[test]
fn streamed_text_after_a_less_than_sign_shows() {
    // Every prefix shows all that arrived but the last word or two, which
    // may still be a tag's.
    for (source, held) in [
        ("若 a<b，则交换二者的值。", "<b"),
        ("If a<b then the loop goes on", "<b then"),
    ] {
        for (prefix, doc) in streamed_prefixes(source) {
            let (text, prefix) = (doc.plain_text(), prefix.trim_end());
            let rest = prefix.strip_prefix(text.as_str());
            assert!(
                rest.is_some_and(|rest| held.starts_with(rest)),
                "{prefix:?}: {text:?}"
            );
        }
    }
}

#[test]
fn streamed_closers_brackets_and_task_boxes_show_no_markers() {
    // Every prefix of a streamed reply: a closer typed in part, a label
    // whose `(` has not arrived and a task box alone never show their
    // markers as text.
    for source in [
        "Some **bold** and *it* and __b__ and ~~del~~ end",
        "See [the docs](https://example.com) and ![alt](a.png) end",
    ] {
        for (prefix, doc) in streamed_prefixes(source) {
            let text = doc.plain_text();
            assert!(
                !text.contains(['*', '_', '~', '[', ']']),
                "{prefix:?}: {text:?}"
            );
        }
    }
    for (prefix, doc) in streamed_prefixes("Run ``a`b`` now") {
        let debug = format!("{:?}", doc.blocks);
        assert!(!debug.contains("``"), "{prefix:?}: {debug}");
    }
    for (prefix, doc) in streamed_prefixes("- [x] done\n- [ ] todo\n\n1. [X] one") {
        let text = doc.plain_text();
        assert!(!text.contains(['[', ']']), "{prefix:?}: {text:?}");
        let (mut items, mut code) = (Vec::new(), Vec::new());
        walk(&doc.blocks, &mut items, &mut code);
        assert!(
            items.iter().all(|item| item.checked.is_some()),
            "{prefix:?}: {:?}",
            doc.blocks
        );
    }
}

/// Every prefix of `source` (at each character), as a streamed reply
/// shows it.
fn streamed_prefixes(source: &str) -> impl Iterator<Item = (&str, Document)> {
    let parser = Parser::new().options(MarkdownOptions {
        streaming: true,
        ..options()
    });
    source
        .char_indices()
        .skip(1)
        .map(|(end, _)| end)
        .chain([source.len()])
        .map(move |end| (&source[..end], parser.markdown(&source[..end])))
}

/// The list items and blocks of code in `blocks`, at any depth.
fn walk<'b>(blocks: &'b [Block], items: &mut Vec<&'b ListItem>, code: &mut Vec<&'b CodeBlock>) {
    for block in blocks {
        match block {
            Block::List { items: list, .. } => {
                for item in list {
                    items.push(item);
                    walk(&item.children, items, code);
                }
            }
            Block::Blockquote { children, .. } | Block::Details { children, .. } => {
                walk(children, items, code);
            }
            Block::CodeBlock(block) => code.push(block),
            _ => {}
        }
    }
}

#[test]
fn streamed_markers_never_flash_empty_items_or_headings() {
    // A list marker alone, digits that become one and a `-` line being
    // typed: no empty item and no heading of the line above in any
    // prefix, and the finished reply as it parses without streaming.
    for source in [
        "para\n\n- one\n- two\n\n1. first\n2. second\n10. tenth",
        "Intro\n- **bold** item\n  - nested\n> - quoted\n> - again",
        "Title\n-- not a heading, a dash\n\nText\n== and equals",
        "Done: 1 + 1\n= 2, and -1\n-2 stays text",
    ] {
        for (prefix, doc) in streamed_prefixes(source) {
            let debug = format!("{:?}", doc.blocks);
            assert!(!debug.contains("Heading"), "{prefix:?}: {debug}");
            let (mut items, mut code) = (Vec::new(), Vec::new());
            walk(&doc.blocks, &mut items, &mut code);
            assert!(
                items.iter().all(|item| !item.children.is_empty()),
                "{prefix:?}: {debug}"
            );
        }
        let (_, streamed) = streamed_prefixes(source).last().expect("a prefix");
        assert_eq!(streamed.blocks, blocks(source), "{source:?}");
    }
    // A heading's underline is one once its line ends.
    let source = "Title\n---\nBody";
    for (prefix, doc) in streamed_prefixes(source) {
        let heading = doc
            .blocks
            .iter()
            .any(|b| matches!(b, Block::Heading { .. }));
        assert_eq!(heading, prefix.contains("---\n"), "{prefix:?}: {doc:?}");
    }
    assert_eq!(
        blocks(source),
        vec![heading(2, "Title", "title"), p(vec![t("Body")])]
    );
    // Finished, CommonMark as written.
    assert_eq!(
        blocks("para\n\n-"),
        vec![
            p(vec![t("para")]),
            Block::List {
                ordered: false,
                start: 1,
                loose: false,
                items: vec![item(vec![])],
            }
        ]
    );
    assert_eq!(blocks("Title\n--")[0], heading(2, "Title", "title"));
}

#[test]
fn streamed_heading_markers_never_flash_empty_headings() {
    // `#` markers alone: no heading until its text arrives, then the
    // heading of their level, after a paragraph and after a closed fence.
    for (source, level) in [("Intro\n\n### Title", 3), ("```\ncode\n```\n## Title", 2)] {
        for (prefix, doc) in streamed_prefixes(source) {
            let headings: Vec<_> = doc
                .blocks
                .iter()
                .filter_map(|b| match b {
                    Block::Heading { level, content, .. } => Some((*level, content.len())),
                    _ => None,
                })
                .collect();
            let expected = if prefix.contains("# T") {
                vec![(level, 1)]
            } else {
                vec![]
            };
            assert_eq!(headings, expected, "{prefix:?}: {doc:?}");
        }
    }
    // Finished, CommonMark as written.
    assert!(matches!(
        &blocks("###")[..],
        [Block::Heading { level: 3, content, .. }] if content.is_empty()
    ));
}

#[test]
fn streamed_fences_never_flash_empty_code_or_their_closer() {
    // A fence's info string and its closer being typed: no block of code
    // before its opening line ends, and no backtick of the closer in the
    // code.
    for source in [
        "Intro\n\n```python\nprint(1)\n```\n\nAfter",
        "- step\n\n  ```sh\n  ls\n  ```",
        "````md\n```\nnested\n```\n````",
        "~~~\nplain\n~~~",
    ] {
        let finished = blocks(source);
        let mut finished_code = Vec::new();
        walk(&finished, &mut Vec::new(), &mut finished_code);
        for (prefix, doc) in streamed_prefixes(source) {
            let (mut items, mut code) = (Vec::new(), Vec::new());
            walk(&doc.blocks, &mut items, &mut code);
            for block in code {
                // What a block holds is the start of what it holds
                // finished, never more (a closer's backtick).
                assert!(
                    finished_code
                        .iter()
                        .any(|f| f.code.starts_with(&block.code) && f.language == block.language),
                    "{prefix:?}: {block:?}"
                );
                // A language's name never shows half typed.
                let opener = format!("{}\n", block.language.as_deref().unwrap_or(""));
                assert!(prefix.contains(&opener), "{prefix:?}: {block:?}");
            }
        }
        let (_, streamed) = streamed_prefixes(source).last().expect("a prefix");
        assert_eq!(streamed.blocks, finished, "{source:?}");
    }
    // Finished, CommonMark as written: an open fence runs to the end.
    assert_eq!(
        blocks("```py\nx\n``"),
        vec![Block::CodeBlock(CodeBlock {
            language: Some("py".into()),
            meta: None,
            code: "x\n``".into(),
            ..Default::default()
        })]
    );
}

#[test]
fn streamed_stars_inside_words_stay_text() {
    // A `*` inside a word is closed by nothing the stream adds: no prefix
    // shows emphasis the finished reply does not have.
    for source in ["a*b", "f(x) = a*x + b\n\nso 2*3 is 6", "- x*y\n- a*b"] {
        for (prefix, doc) in streamed_prefixes(source) {
            let debug = format!("{:?}", doc.blocks);
            assert!(!debug.contains("Emphasis"), "{prefix:?}: {debug}");
        }
        let (_, streamed) = streamed_prefixes(source).last().expect("a prefix");
        assert_eq!(streamed.blocks, blocks(source), "{source:?}");
    }
    assert_eq!(blocks("a*b"), vec![p(vec![t("a*b")])]);
    // Emphasis written inside a word is still emphasis once closed.
    assert_eq!(
        blocks("a*b*c"),
        vec![p(vec![t("a"), em(vec![t("b")]), t("c")])]
    );
}

#[test]
fn empty_paragraphs_are_dropped() {
    assert_eq!(
        blocks("<!-- comment -->\n\na <!-- c --> b"),
        vec![p(vec![t("a  b")])]
    );
    assert_eq!(blocks(""), vec![]);
    assert_eq!(blocks("   \n\n  "), vec![]);
}

#[test]
fn never_panics() {
    let deep_list: String = (0..200)
        .map(|i| format!("{}- x\n", "  ".repeat(i)))
        .collect();
    let deep_quote = format!("{} x", ">".repeat(500));
    let parser = Parser::new()
        .options(MarkdownOptions {
            frontmatter: true,
            streaming: true,
            ..options()
        })
        .extension(MarkdownExtension::container("box", "box"))
        .extension(MarkdownExtension::pattern("any", r"\b"))
        .extension(MarkdownExtension::pattern("bad", r"("));
    let mdx = Parser::new().options(MarkdownOptions {
        mdx: true,
        streaming: true,
        ..options()
    });
    for source in [
        "",
        "***",
        "---",
        "\n",
        "\r\n\r\n",
        "[",
        "![",
        "<",
        "$",
        "$$",
        "`",
        "|",
        "| a |\n|",
        "> [!NOTE]",
        ":::box",
        ":::box\n:::",
        "::::::",
        "[^1]",
        "[^1]:",
        "<details>",
        "</details>",
        "{",
        "<A",
        "中文 **粗体** 😀 *é*",
        "a\u{0}b",
        &deep_list,
        &deep_quote,
    ] {
        let _ = parser.markdown(source);
        let _ = mdx.markdown(source);
        let _ = md(source);
    }
}

/// Thousands of nested quotes and lists (a degenerate reply) are read on a
/// thread of a common stack size: what is past the depth read is gathered
/// as text without recursion.
#[test]
fn deep_nesting_past_the_bound_is_read_as_text() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            // 5000 levels, a list in a quote in each: gathered recursively,
            // their text ran the stack out (lists alone do too, but
            // `markdown-rs` takes seconds to parse them this deep).
            let doc = md(&format!("{}deep", "> - ".repeat(2_500)));
            assert!(format!("{doc:?}").contains("deep"));
        })
        .unwrap()
        .join()
        .unwrap();
}

/// A wide header does not fill every row with as many empty cells.
#[test]
fn rows_far_shorter_than_the_header_stay_short() {
    let table = |columns: usize, rows: usize| {
        let source = format!(
            "{}\n{}\n{}",
            "|a".repeat(columns),
            "|-".repeat(columns),
            "|b|\n".repeat(rows)
        );
        let [Block::Table(table)] = &blocks(&source)[..] else {
            panic!("one table");
        };
        table.clone()
    };
    assert_eq!(table(3, 1).rows[0].len(), 3);
    assert_eq!(table(65, 1).rows[0].len(), 65);
    let wide = table(1_000, 1_000);
    assert_eq!(wide.columns(), 1_000);
    assert!(wide.rows.iter().all(|row| row.len() == 1));
}

/// Containers inside others, and lines of a tag that is text each starting
/// the next, are read to a depth: past it they are text, on the stack of a
/// small thread too.
#[test]
fn deep_containers_and_unknown_tags_are_read_as_text() {
    fn depth(blocks: &[Block]) -> usize {
        blocks
            .iter()
            .map(|b| match b {
                Block::Custom(node) => 1 + depth(&node.children),
                _ => 0,
            })
            .max()
            .unwrap_or(0)
    }
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let notes = Parser::new().extension(MarkdownExtension::container("note", "note"));
            let nested = |n: usize| {
                let fences = |i: usize| ":".repeat(3 + n - i);
                let open: String = (0..n).map(|i| format!("{}note\n", fences(i))).collect();
                let close: String = (0..n).rev().map(|i| fences(i) + "\n").collect();
                format!("{open}deep\n{close}after\n")
            };
            for (n, read) in [(3, 3), (32, 32), (40, 32)] {
                let doc = notes.markdown(&nested(n));
                assert_eq!(depth(&doc.blocks), read, "{n}");
                assert!(format!("{doc:?}").contains("deep"), "{n}");
                assert_eq!(doc.blocks.last(), Some(&p(vec![t("after")])), "{n}");
            }
            let doc = notes.markdown(&":::note\n".repeat(5_000));
            assert_eq!(depth(&doc.blocks), 32);

            // The levels of both count together.
            let mixed = format!("{}<x>\n", ":::note\n".repeat(20)).repeat(20);
            assert!(depth(&notes.markdown(&mixed).blocks) <= 32);

            let headings = |n: usize| {
                let blocks = blocks(&"<x>\n# a\n".repeat(n));
                let read = |b: &&Block| matches!(b, Block::Heading { .. });
                (blocks.iter().filter(read).count(), blocks.len())
            };
            assert_eq!(headings(10), (10, 20));
            let (read, all) = headings(500);
            assert!((20..=32).contains(&read), "{read}");
            // The rest is one paragraph, as written.
            assert_eq!(all, 2 * read + 1);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn a_long_reply_parses_quickly() {
    let chunk = "## Section\n\nSome **bold** text with `code`, a [link](https://example.com) and $x^2$.\n\n- item one\n- item two with *emphasis*\n\n```rust\nfn main() { println!(\"hi\"); }\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n> [!NOTE]\n> A note.\n\n";
    let source = chunk.repeat(20_000 / chunk.len() + 1);
    let parser = Parser::new()
        .options(MarkdownOptions {
            streaming: true,
            ..options()
        })
        .extension(MarkdownExtension::pattern("mention", r"@\w+"));
    let start = Instant::now();
    let doc = parser.markdown(&source);
    let elapsed = start.elapsed();
    assert!(doc.blocks.len() > 100);
    // Generous for debug builds; a release build takes a few milliseconds.
    assert!(elapsed.as_secs_f64() < 2.0, "{elapsed:?}");
}

#[test]
fn inline_html_images_keep_their_size_in_the_paragraph() {
    use nsh_core::geometry::Points;

    use super::super::ImageLength;
    // gpui-kit's `test_inline_html_image_stays_in_markdown_paragraph`.
    assert_eq!(
        blocks(
            r#"Before <img src="https://example.com/avatar.png" alt="Avatar" width="32" height="32" /> after."#
        ),
        vec![p(vec![
            t("Before "),
            Inline::Image(Image {
                alt: "Avatar".into(),
                width: Some(ImageLength::Points(Points(32.0))),
                height: Some(ImageLength::Points(Points(32.0))),
                ..Image::new("https://example.com/avatar.png")
            }),
            t(" after."),
        ])]
    );
    // `..._without_size_...`: no size is none.
    assert_eq!(
        blocks(r#"Before <img src="https://example.com/avatar.png" alt="Avatar"> after."#),
        vec![p(vec![
            t("Before "),
            Inline::Image(Image {
                alt: "Avatar".into(),
                ..Image::new("https://example.com/avatar.png")
            }),
            t(" after."),
        ])]
    );
    // A percentage, in an HTML block of its own.
    assert_eq!(
        blocks(r#"<img src="a.png" alt="A" width="100%" />"#),
        vec![p(vec![Inline::Image(Image {
            alt: "A".into(),
            width: Some(ImageLength::Fraction(nsh_core::geometry::Percentage(1.0))),
            ..Image::new("a.png")
        })])]
    );
}

#[test]
fn linked_images_are_in_their_link() {
    let image = Inline::Image(Image {
        alt: "alt".into(),
        ..Image::new("i.png")
    });
    assert_eq!(
        blocks("[![alt](i.png)](https://x.y)"),
        vec![p(vec![link("https://x.y", vec![image.clone()])])]
    );
    assert_eq!(
        blocks(r#"<a href="https://x.y"><img src="i.png" alt="alt"></a>"#),
        vec![p(vec![link("https://x.y", vec![image])])]
    );
}

#[test]
fn inline_html_marks_keep_their_color() {
    // gpui-kit's `inline_html_mark_applies_highlight_colors`.
    assert_eq!(
        blocks(
            r#"a <mark color="yellow">b</mark> <mark style="background-color: #336699">c</mark>"#
        ),
        vec![p(vec![
            t("a "),
            Inline::Highlight {
                content: vec![t("b")],
                color: Some("#facc15".into()),
            },
            t(" "),
            Inline::Highlight {
                content: vec![t("c")],
                color: Some("#336699".into()),
            },
        ])]
    );
}

#[test]
fn inline_html_marks_follow_gpui_kits_colors() {
    // gpui-kit's `inline_html_mark_applies_highlight_colors`.
    let source = concat!(
        r#"Plain <mark>highlighted</mark> text and "#,
        r##"<mark data_id="1" color="#ff000059">red</mark> and "##,
        r#"<mark style="background-color: #336699">hex</mark>."#
    );
    let mark = |text: &str, color: Option<&str>| Inline::Highlight {
        content: vec![t(text)],
        color: color.map(str::to_owned),
    };
    assert_eq!(
        blocks(source),
        vec![p(vec![
            t("Plain "),
            mark("highlighted", None),
            t(" text and "),
            mark("red", Some("#ff000059")),
            t(" and "),
            mark("hex", Some("#336699")),
            t("."),
        ])]
    );
}

#[test]
fn inline_html_formatting_holds_markdown() {
    // gpui-kit's `inline_html_formatting_tags_pair_across_siblings`: the
    // Markdown between paired tags is read as Markdown.
    let doc = blocks(
        "a <strong>b *c* <em>d</em></strong> e <b>f</b> <i>g</i> <del>h</del> <br> <strong>unclosed",
    );
    assert_eq!(
        doc,
        vec![p(vec![
            t("a "),
            strong(vec![
                t("b "),
                Inline::Emphasis {
                    content: vec![t("c")]
                },
                t(" "),
                Inline::Emphasis {
                    content: vec![t("d")]
                },
            ]),
            t(" e "),
            strong(vec![t("f")]),
            t(" "),
            Inline::Emphasis {
                content: vec![t("g")]
            },
            t(" "),
            Inline::Strikethrough {
                content: vec![t("h")]
            },
            t(" "),
            Inline::Break,
            t(" unclosed"),
        ])]
    );
    // A link's content as well; a `<mark>` keeps its color around it.
    assert_eq!(
        blocks(r#"<a href="https://x.y" title="T">**go**</a> <mark color="blue">`x`</mark>"#),
        vec![p(vec![
            Inline::Link {
                url: "https://x.y".into(),
                title: Some("T".into()),
                content: vec![strong(vec![t("go")])],
            },
            t(" "),
            Inline::Highlight {
                content: vec![Inline::Code { code: "x".into() }],
                color: Some("#3b82f6".into()),
            },
        ])]
    );
    // Elements with literal content stay HTML.
    assert_eq!(
        blocks("<code>*x*</code>"),
        vec![p(vec![Inline::Code { code: "*x*".into() }])]
    );
}

#[test]
fn inline_html_text_colors_hold_markdown() {
    // A colored span or font keeps its color around the Markdown in it.
    assert_eq!(
        blocks(r#"a <span style="color: #e54545">**b** c</span> <font color="blue">d</font>"#),
        vec![p(vec![
            t("a "),
            Inline::TextStyle {
                content: vec![strong(vec![t("b")]), t(" c")],
                color: Some("#e54545".into()),
            },
            t(" "),
            Inline::TextStyle {
                content: vec![t("d")],
                color: Some("blue".into()),
            },
        ])]
    );
    // A span without a color is its content, read as HTML, as before.
    assert_eq!(
        blocks(r#"a <span class="x">**b**</span>"#),
        vec![p(vec![t("a **b**")])]
    );
}

#[test]
fn prose_math_does_not_leak_escapes_into_inline_code_autolinks_or_math() {
    let prices_and_code = "**估算 ~$2,400（窗口 $600）**，按 `$3/M in + $0.15/M cache + $15/M out` 计费，折合 **$24**。";
    assert_eq!(
        blocks(prices_and_code),
        vec![p(vec![
            strong(vec![t("估算 ~$2,400（窗口 $600）")]),
            t("，按 "),
            Inline::Code {
                code: "$3/M in + $0.15/M cache + $15/M out".into(),
            },
            t(" 计费，折合 "),
            strong(vec![t("$24")]),
            t("。"),
        ])]
    );
    assert!(
        node_sources(prices_and_code)
            .contains(&"InlineCode: `$3/M in + $0.15/M cache + $15/M out`".to_owned())
    );

    let autolink = "$0 https://example.com/$1/$2 $3";
    assert_eq!(
        blocks(autolink),
        vec![p(vec![
            t("$0 "),
            link(
                "https://example.com/$1/$2",
                vec![t("https://example.com/$1/$2")],
            ),
            t(" $3"),
        ])]
    );

    assert_eq!(
        blocks("$1 $a+$ 2$c$"),
        vec![p(vec![
            t("$1 "),
            Inline::Math { tex: "a+".into() },
            t(" 2"),
            Inline::Math { tex: "c".into() },
        ])]
    );

    // Leading prose `$` at paragraph or emphasis start.
    assert_eq!(
        blocks("**$10** and $20"),
        vec![p(vec![strong(vec![t("$10")]), t(" and $20")])]
    );
    assert_eq!(blocks("\\\\$1 $2"), vec![p(vec![t("\\$1 $2")])]);

    // Surrounding spaces inside `$ ... $` are prose even though `markdown-rs`
    // strips one padding space from `InlineMath.value`.
    assert_eq!(
        blocks("costs $ 5 and $ more"),
        vec![p(vec![t("costs $ 5 and $ more")])]
    );

    let many = (1..=100)
        .map(|n| format!("${n}"))
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(blocks(&many), vec![p(vec![t(&many)])]);
}

#[test]
fn markdown_inside_an_aligned_div_takes_its_alignment() {
    let source = concat!(
        "<div align=\"center\">\n",
        "<img src=\"logo.png\" alt=\"Logo\">\n",
        "\n",
        "# Title\n",
        "\n",
        "A **fast** shell.\n",
        "\n",
        "<div>\n\nNested\n\n</div>\n",
        "\n",
        "</div>\n",
        "\n",
        "After.\n",
    );
    let got: Vec<(String, ColumnAlign)> = blocks(source)
        .iter()
        .filter_map(|b| match b {
            Block::Paragraph { align, .. } | Block::Heading { align, .. } => {
                Some((b.plain_text(), *align))
            }
            _ => None,
        })
        .collect();
    let a = |s: &str, align| (s.to_owned(), align);
    assert_eq!(
        got,
        vec![
            a("Logo", ColumnAlign::Center),
            a("Title", ColumnAlign::Center),
            a("A fast shell.", ColumnAlign::Center),
            a("Nested", ColumnAlign::Center),
            a("After.", ColumnAlign::None),
        ]
    );
}

#[test]
fn dollars_of_shell_variables_are_prose() {
    for source in [
        "Compare \"$FOO\" with \"$BAR\" here.",
        "It goes to $HOME/$USER/bin.",
        "Run $(pwd)/$(date) now.",
        "Run $(pwd)$(date) now.",
        "Copy ${SRC}/a:${DST} there.",
        "Prefix $x${y} too.",
        "Set $HOME/bin:$PATH first.",
        "Both '$FOO','$BAR' and `$BAZ`.",
        "Named $FOO_$BAR or $FOO-$BAR.",
        "Joined $FOO$BAR here.",
        "Mail $user@$host now.",
        "Copy $name.$ext there.",
        "Price $5 to $6 ok.",
        "Set $FOO to 5% and {$BAR} of it.",
    ] {
        let shown = source.replace('`', "");
        assert_eq!(p_text(&blocks(source)), (shown, 0), "{source}");
    }
    // The other dollars of the text still hold formulas.
    assert_eq!(
        blocks("In \"$HOME\"/\"$USER\", $x$ is it."),
        vec![p(vec![
            t("In \"$HOME\"/\"$USER\", "),
            Inline::Math { tex: "x".into() },
            t(" is it."),
        ])]
    );
}

#[test]
fn formulas_a_word_or_a_parenthesis_follows_stay_formulas() {
    for (source, tex) in [
        ("The $n$th item.", "n"),
        ("The $(n+1)$th item.", "(n+1)"),
        ("The $f'$s slope.", "f'"),
        ("An $x_{i}$s sum.", "x_{i}"),
        ("Of $n!$ways.", "n!"),
        ("A $C^*$algebra.", "C^*"),
        ("The $H^+$ion.", "H^+"),
        ("The $\\alpha$helix.", "\\alpha"),
        ("The $AB$s.", "AB"),
        ("Value $f$(x) here.", "f"),
        ("Value $p$(see below).", "p"),
        ("Norm $|x|$of it.", "|x|"),
        ("The $=$sign.", "="),
        ("Set $:=$by it.", ":="),
        ("A $p-$adic one.", "p-"),
        ("The $\\sigma-$algebra.", "\\sigma-"),
        ("A $Na+$channel.", "Na+"),
        ("At $(x,y)$(see it).", "(x,y)"),
        ("Of $(a+b)^2$(expanded).", "(a+b)^2"),
        ("In $(n)$(see it).", "(n)"),
        ("Set $\\#$P here.", "\\#"),
        ("So $x=1.$Then it is.", "x=1."),
        ("\u{5176}\u{4e2d}$x$\u{662f}\u{6570}", "x"),
        ("Ends $x=1.$", "x=1."),
        ("In ($a$, $b$)", "a"),
        ("Runs at $100$MHz.", "100"),
        ("A $3D$CNN.", "3D"),
        ("See $(10)$(below).", "(10)"),
        ("Up to $n.$Then it is.", "n."),
        ("The $]a,b[$is open.", "]a,b["),
        ("The $n${}$ th item.", "n"),
    ] {
        let blocks = blocks(source);
        let Block::Paragraph { content, .. } = &blocks[0] else {
            panic!("{source}: {blocks:?}");
        };
        let math = content.iter().find_map(|i| match i {
            Inline::Math { tex } => Some(tex.to_string()),
            _ => None,
        });
        assert_eq!(math.as_deref(), Some(tex), "{source}");
    }
}

/// The tree of a text with stand-ins for its prose `$` is the one of a text
/// parsed again with them escaped, positions included.
#[test]
fn prose_dollars_found_before_parsing_read_as_when_parsed_again() {
    let parts = [
        "$FOO",
        "$",
        "$x$",
        "\"$BAR\"",
        "/",
        " ",
        " and ",
        "$5",
        "$(pwd)",
        "${A}",
        "a",
        "\n",
        "*b*",
        "**",
        "`$c`",
        "\\",
        "_",
        "[$d](e)",
        "https://a.b/",
        "www.",
        "&amp;",
        "~",
        "\u{4e2d}",
        "@h.io",
        "\n> ",
        "\n\n- ",
        "| ",
        "$$",
        "<b>",
        "  \n",
        "**$7**",
        "%",
        "}",
        "\nb",
        "\n    b",
        " https://a.b/$c ",
        "\n\n[a]: /$b",
        "[$a]: ",
        "<!-- $a -->",
        "<a href=\"$b\">",
        "\n- ",
        "\n```\n",
        "\n<div>\n",
        "$$d$$",
        "<a, ](/u>",
        "<a b=\"\" c=\"",
        "<a/$b | c> ",
        "https://$h/",
        "http://$h:$p/x ",
        "https://${h}",
        "http://a_b/$c ",
        "<in $A >",
    ];
    let mut parser = Parser::default();
    let read = |parser: &Parser, text: &str, parsed: bool| {
        PROSE_PARSED.with(|p| p.set(parsed));
        PARSED_BYTES.with(|b| b.set(0));
        let root = tree(parser, text, true).root;
        PROSE_PARSED.with(|p| p.set(false));
        (
            format!("{:?}", *root),
            PARSED_BYTES.with(std::cell::Cell::get),
        )
    };
    let mut state = 17_990_u64;
    let mut pick = |n: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) as usize % n
    };
    let mut saved = 0;
    for round in 0..20_000 {
        // Half of them of the first parts only, which are all prose.
        let parts = &parts[..if round % 2 == 0 { 12 } else { parts.len() }];
        let text: String = (0..3 + pick(8)).map(|_| parts[pick(parts.len())]).collect();
        let (found, once) = read(&parser, &text, false);
        let (parsed, again) = read(&parser, &text, true);
        // Parsing again may take the escaped one for the end of a formula, and
        // may leave empty texts beside CJK characters.
        if text.contains("\\$$") || parsed.contains("value: \"\"") {
            continue;
        }
        assert_eq!(found, parsed, "{text:?}");
        saved += usize::from(once < again);
    }
    assert!(saved > 3_000, "{saved}");
    // What takes a `$` that the text around it does not show.
    for text in [
        "Mail <$USER@example.com> or use $HOME.",
        "Mail <'$USER@example.com> or use $HOME.",
        "Mail <1$a@b.c> and $HOME, or <$5 and $6.",
        "[http://a.b]( $5 \"$6\")",
        "![http://a.b/x.png]( /$5.png \"$6\")",
        "[http://a.b](/b \"c$\") y$x$ $5 and $6",
        "z <!-- 5 -> 6 $a=1 --> f$x$ $5 $6",
        "[a `x\n# y` b]: $dest\n\n$5 and $10",
        "[a <b\n# c=d> e]: $A/$B\nfoo $5 and $10",
        "> z <a\n> href=\"$x\"> a$ or $ b",
        "z <?php a> b$c ?> y$x$ $5 and $6",
        "z <![CDATA[ a> b$c ]]> y$x$ $5 and $6",
    ] {
        let read = |parsed| read(&parser, text, parsed).0;
        assert_eq!(read(false), read(true), "{text:?}");
    }
    parser.options.mdx = true;
    let text = "<Foo\n\n$a=\"x\" $b=\"y\" />";
    let read = |parsed| read(&parser, text, parsed).0;
    assert_eq!(read(false), read(true), "{text:?}");
}

/// Text with shell variables or prices is parsed once, whatever stands between
/// them.
#[test]
fn prose_dollars_cost_no_further_parse() {
    for text in [
        "Set \"$FOO\" *then* \"$BAR\" or `$A` and **$HOME/$USER** now.",
        "Set \"$FOO\" by [a *b*](https://a.dev/x) or <b>\"$BAR\"</b> now.",
        "Set \"$FOO\" from https://a.dev/x to 5% of $HOME/$USER now.",
        "From **$5** *up* to **$10**, `a$b` or 20% with $x$.",
        "| $a$ | $5 | `x` $6 |\n| - | - | - |\n| $x$ | *$1* | $2 |",
        "Wrapped `a\nb` and $FOO.\n\nThen \"$FOO\" *or* \"$BAR\".",
        "Set \"$FOO\" with \"$BAR\", $HOME/$USER and $(pwd)/$(date).",
        "It costs $5 and $10 now, $20 later, or $30 with $x$ and $y$.",
        "Wrapped $HOME/bin\nand $MY_VAR/$OTHER_VAR of it.",
        "- Wrapped $HOME/bin\n  and $MY_VAR/$OTHER_VAR of it.",
        // One definition has the whole text read at once.
        "Set \"$FOO\" *to* \"$BAR\" as [a] says.\n\n[a]: /u\n\nIt costs $5 or $10.",
        "Python has `if a[b]:` but \"$FOO\" *or* \"$BAR\" not.",
        "So $$x$$ is \"$FOO\" *or* \"$BAR\" now.",
        "Wrapped `a\nb` and \"$FOO\" *or* \"$BAR\" now.",
        "> Wrapped `a\n> b` and \"$FOO\" *or* \"$BAR\" now.",
        "- Wrapped $a +\n  b$ and \"$FOO\" *or* \"$BAR\" now.",
        "Get https://a.dev/$ID with \"$FOO\" *or* \"$BAR\" now.",
        "Get [x](/a/$ID) with \"$FOO\" *or* \"$BAR\" now.",
        "Get <!-- $ID --> or <a href=\"/$ID\">x</a> with \"$FOO\" *or* \"$BAR\" now.",
        // No tags, and no URLs.
        "Get <path/to/file>, <key=value>, <a | b> or A<b[]> with \"$FOO\" *or* \"$BAR\" now.",
        "Run sort <in $A >out with \"$FOO\" *or* \"$BAR\" now.",
        "Get https://$HOST/a, http://my_host/$ID or http://$HOST:$PORT/${ID} with \"$FOO\" *or* \"$BAR\" now.",
        "1. Run:\n\n   ~~~sh\n   echo $HOME `$USER\n   ~~~\n\n2. Set \"$FOO\" *or* \"$BAR\" now.",
        // Nothing to guess about what is next to them.
        "[$a] and [x][$a] with \"$FOO\" *or* \"$BAR\" now.\n\n[$a]: /u",
        "See [a [b](/$x) c](/$y) with \"$FOO\" *or* \"$BAR\" now.",
        "Get https://a.dev/x[$I] with \"$FOO\" *or* \"$BAR\" now.",
        "Say `a|$b` with \"$FOO\" *or* \"$BAR\" now.\n\n| a |\n| - |",
        "Say `a\n# b` with \"$FOO\" *or* \"$BAR\" now.",
    ] {
        PARSED_BYTES.with(|b| b.set(0));
        blocks(text);
        assert_eq!(
            PARSED_BYTES.with(std::cell::Cell::get),
            text.len(),
            "{text}"
        );
    }
}

/// What looks like a link and is none has the text parsed again for it, and not
/// once for each `$` behind it.
#[test]
fn a_wrong_guess_costs_one_parse() {
    let set = "Set \"$FOO\" *to* \"$BAR\" and $x$, ".repeat(20);
    let text = format!("See a](/b/$ID) or [a [b](/$x) c](/d/$y). {set}");
    PARSED_BYTES.with(|b| b.set(0));
    let found = format!("{:?}", *tree(&Parser::default(), &text, true).root);
    let parsed = PARSED_BYTES.with(std::cell::Cell::get);
    assert!(parsed <= 3 * text.len(), "{parsed}, {}", text.len());
    assert_eq!(found.matches("InlineMath").count(), 20, "{found}");
}

/// A `$` in the label of a definition is the one of its references, whatever is
/// beside them.
#[test]
fn references_with_a_dollar_find_their_definition() {
    let count = |text: &str| {
        let shown = format!("{:?}", *tree(&Parser::default(), text, true).root);
        let count = |name: &str| shown.matches(name).count();
        (count("Reference {"), count("InlineMath"), count("Link {"))
    };
    let set = "\"$FOO\" *or* \"$BAR\"";
    for (text, expected) in [
        ("[$a], [x][$a], [$a][] and ![$a]", (4, 0, 0)),
        ("[x][$a]$x$", (1, 1, 0)),
        // A formula goes before the text of a link.
        ("[$a] $b$", (1, 1, 0)),
        ("[$a$]", (0, 1, 0)),
        ("[$b]", (0, 0, 0)),
        ("`[$a]` and [x](/$a)", (0, 0, 1)),
    ] {
        let text = format!("{text} {set}\n\n[$a]: /u\n");
        assert_eq!(count(&text), expected, "{text}");
    }
    // No definition, as it is in a paragraph.
    assert_eq!(count(&format!("a\n[$a]: /u\n{set}")), (0, 0, 0));
    // The text of an image may have a link.
    assert_eq!(count("![a [b](/$x) c](/$y)"), (0, 0, 0));
}

/// What the parser is given for prose `$` is nowhere in the tree.
#[test]
fn stand_ins_are_taken_out_of_all_values() {
    let source = "# $FOO/$BAR **$5** and $6 `$C`\n\n\
        [$FOO/$BAR](u) ![$FOO/$BAR](u) [a](u \"$t\")\n\n\
        | $5 *a* | $FOO/$BAR |\n| - | - |\n\n\
        <div>$FOO/$BAR</div>\n\n\
        ```sh $FOO/$BAR\n$FOO/$BAR\n```\n\n    $FOO/$BAR\n\n\
        $$\n$FOO/$BAR x\n$$\n";
    for source in [source.to_owned(), format!("{source}\n%")] {
        let shown = format!("{:?}", *tree(&Parser::default(), &source, true).root);
        assert!(
            !shown.contains(['\u{1a}']) && !shown.contains("u{1a}"),
            "{shown}"
        );
        assert_eq!(shown.contains('%'), source.contains('%'), "{shown}");
        assert!(!shown.contains("}5"), "{shown}");
        assert_eq!(shown.matches("$FOO/$BAR").count(), 9, "{shown}");
    }
}

/// The text of the paragraphs in `blocks`, and how many formulas they hold.
fn p_text(blocks: &[Block]) -> (String, usize) {
    let mut formulas = 0;
    let mut out = String::new();
    for block in blocks {
        if let Block::Paragraph { content, .. } = block {
            formulas += content
                .iter()
                .filter(|i| matches!(i, Inline::Math { .. }))
                .count();
        }
        out.push_str(&block.plain_text());
    }
    (out, formulas)
}

/// Text `markdown-rs` panics on is shown as it is.
#[test]
fn a_text_the_parser_fails_on_is_shown_as_its_source() {
    let source = "- | a |\n  | --- |\n- <";
    assert_eq!(blocks(source), [p(vec![t("- | a |   | --- | - <")])]);
}

#[test]
fn only_closing_tags_with_more_below_are_split() {
    fn tags(node: &mdast::Node) -> usize {
        let within = node
            .children()
            .into_iter()
            .flatten()
            .map(tags)
            .sum::<usize>();
        within + usize::from(matches!(node, mdast::Node::Html(_)))
    }
    // The nodes of HTML each text has.
    for (text, nodes) in [
        ("Hello <b>there</b> you", 2),
        ("<details>\n\na\n\n</details>\n\n<details>", 3),
        ("<div>\n</div>", 1),
        ("</details>\n", 1),
        ("<div>\n\n</details>\r\n\r\nb", 2),
        ("> <div>\n>\n> </details>\n>\n> b", 2),
        ("</details>\n<details>", 2),
        ("</details>\r\n<details>", 2),
        ("</details></div>\n</div>", 1),
        ("<div>\n\n  </details></div>", 3),
        ("> </details>\n> <details>", 2),
        ("1. </details>\n   <details>", 2),
        ("<div>\n\n</details", 2),
    ] {
        let tree = super::tree(&Parser::new(), text, true);
        assert_eq!(tags(&tree.root), nodes, "{text:?}");
    }
}

#[test]
fn closing_tags_with_nothing_open_hide_no_section_below() {
    let text = "</div>\n<details>\n<summary>A</summary>\n\ntext A\n\n</details>\n";
    let below = text.split_once('\n').unwrap().1;
    assert_eq!(blocks(text), blocks(below));
    assert_eq!(blocks(&"</div>\n".repeat(50)), []);
}
