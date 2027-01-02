use serde_json::json;

use super::*;
use crate::{
    Prop,
    element::{AnyValue, Props, Registry, Rendered, Renderer, Root, dynamic},
    prelude::*,
};

/// Renders each item (`key:label`) with the app's function, keyed by
/// its key; in one paragraph when `inline`.
#[derive(Clone, PartialEq, Props)]
struct ShelfProps {
    #[prop(default)]
    items: crate::element::Prop<Vec<String>>,
    #[prop(default)]
    inline: bool,
    render_item: crate::element::Prop<Option<Renderer<String>>>,
}

fn split(item: &str) -> (String, String) {
    let (key, label) = item.split_once(':').unwrap_or((item, item));
    (key.to_owned(), label.to_owned())
}

#[component]
fn Shelf(props: ShelfProps) -> impl IntoElement {
    let rows = each(
        props.items,
        |item: &String| split(item).0,
        move |item, _| {
            // (A row's root is a node: an `Each` keeps rows by it.)
            view().child(dynamic(move || -> Option<Rendered> {
                let (key, label) = split(&item.get());
                props.render_item.get().map(|r| r.render(key, label))
            }))
        },
    );
    if props.inline {
        text("on the shelf: ").child(rows).into_element()
    } else {
        view().child(rows).into_element()
    }
}

fn core_with_shelf(inline: bool) -> Core<FakeEngine> {
    let mut c = core();
    let mut registry = Registry::new();
    registry.register::<Shelf>();
    c.set_components(registry);
    let mut ops = vec![
        Op::Create {
            id: 2,
            tag: Tag::View,
        },
        Op::SetProp {
            id: 2,
            prop: Prop::Component(std::any::type_name::<Shelf>().into()),
        },
        Op::SetProp {
            id: 2,
            prop: Prop::RustProp(
                "renderItem",
                Some(AnyValue::new(Some(Renderer::<String>::__js_of(
                    "renderItem",
                    2,
                )))),
            ),
        },
        items(&["a:Apple", "b:Banana"]),
    ];
    if inline {
        ops.push(Op::SetProp {
            id: 2,
            prop: rust_prop::<ShelfProps>("inline", Some(json!(true))),
        });
    }
    ops.push(Op::Insert {
        parent: ROOT_ID,
        child: 2,
        before: None,
    });
    apply(&mut c, ops);
    c
}

fn items(items: &[&str]) -> Op {
    Op::SetProp {
        id: 2,
        prop: rust_prop::<ShelfProps>("items", Some(json!(items))),
    }
}

/// What the core asked JS: `$render key value` / `$unrender key`.
fn asked(c: &mut Core<FakeEngine>) -> Vec<String> {
    js_events(c)
        .into_iter()
        .filter_map(|(host, _, payload)| match payload {
            EventPayload::Native { name, data } if name.starts_with("$") => {
                assert_eq!(host, 2);
                assert_eq!(data["prop"], "renderItem");
                let key = data["key"].as_str().unwrap().to_owned();
                Some(match data.get("value") {
                    Some(v) => format!("{name} {key} {}", v.as_str().unwrap()),
                    None => format!("{name} {key}"),
                })
            }
            _ => None,
        })
        .collect()
}

/// JS's answer to `$render key`: holder `holder` with a text of
/// `label`, inserted into the host.
fn holder(holder: NodeId, key: &str, label: &str) -> Vec<Op> {
    vec![
        Op::Create {
            id: holder,
            tag: Tag::View,
        },
        Op::SetProp {
            id: holder,
            prop: Prop::ComponentRender(format!("renderItem\u{1f}{key}").into()),
        },
        Op::Create {
            id: holder + 2,
            tag: Tag::Text,
        },
        Op::CreateText {
            id: holder + 4,
            text: label.into(),
        },
        Op::Insert {
            parent: holder + 2,
            child: holder + 4,
            before: None,
        },
        Op::Insert {
            parent: holder,
            child: holder + 2,
            before: None,
        },
        Op::Insert {
            parent: 2,
            child: holder,
            before: None,
        },
    ]
}

fn parent_of(c: &Core<FakeEngine>, id: NodeId) -> Option<NodeId> {
    let key = c.key(id).ok()?;
    let parent = c.nodes[key as usize].parent;
    (parent != NO_KEY).then(|| c.nodes[parent as usize].id)
}

#[test]
fn js_renders_each_key_once_per_value_and_releases_it() {
    let mut c = core_with_shelf(false);
    c.commit().unwrap();
    assert_eq!(asked(&mut c), ["$render a Apple", "$render b Banana"]);
    apply(&mut c, holder(10, "a", "Apple"));
    apply(&mut c, holder(20, "b", "Banana"));
    c.commit().unwrap();
    // Each holder is the only child of its placeholder, a view of the
    // core's in the component's view.
    let (a, b) = (parent_of(&c, 10).unwrap(), parent_of(&c, 20).unwrap());
    assert_eq!((a % 2, b % 2), (1, 1));
    assert_ne!(a, b);
    // In their rows.
    let row = |p| parent_of(&c, p).and_then(|r| parent_of(&c, r));
    assert_eq!(row(a), row(b));
    assert!(asked(&mut c).is_empty());
    // An equal value asks nothing; a new one asks again; the holder of
    // the new render replaces the old one.
    apply(&mut c, vec![items(&["a:Apple", "b:Banana"])]);
    let _ = c.commit();
    assert!(asked(&mut c).is_empty());
    apply(&mut c, vec![items(&["a:Avocado", "b:Banana"])]);
    let _ = c.commit();
    assert_eq!(asked(&mut c), ["$render a Avocado"]);
    apply(&mut c, holder(30, "a", "Avocado"));
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: 2,
                child: 10,
            },
            Op::Release { id: 10 },
        ],
    );
    c.commit().unwrap();
    assert_eq!(parent_of(&c, 30), Some(a));
    // A key that leaves is released once.
    apply(&mut c, vec![items(&["b:Banana"])]);
    let _ = c.commit();
    assert_eq!(asked(&mut c), ["$unrender a"]);
    assert_eq!(parent_of(&c, 30), None, "out of the tree");
    assert!(c.key(a).is_err(), "the placeholder went");
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: 2,
                child: 30,
            },
            Op::Release { id: 30 },
        ],
    );
    let _ = c.commit();
    assert!(asked(&mut c).is_empty());
    // Back: rendered again.
    apply(&mut c, vec![items(&["a:Apple", "b:Banana"])]);
    let _ = c.commit();
    assert_eq!(asked(&mut c), ["$render a Apple"]);
    // The host goes: nothing is left of its renders.
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: ROOT_ID,
                child: 2,
            },
            Op::Release { id: 2 },
        ],
    );
    let _ = c.commit();
    assert!(c.components.renders.is_empty());
}

#[test]
fn a_holder_coming_after_its_key_left_stays_out_of_the_tree() {
    let mut c = core_with_shelf(false);
    c.commit().unwrap();
    asked(&mut c);
    apply(&mut c, vec![items(&["b:Banana"])]);
    let _ = c.commit();
    assert_eq!(asked(&mut c), ["$unrender a"]);
    // JS answers the first ask after the core moved on.
    apply(&mut c, holder(10, "a", "Apple"));
    let _ = c.commit();
    assert_eq!(parent_of(&c, 10), None);
}

#[test]
fn renders_in_a_paragraph_are_inline_views() {
    let mut c = core_with_shelf(true);
    c.commit().unwrap();
    assert_eq!(asked(&mut c), ["$render a Apple", "$render b Banana"]);
    apply(&mut c, holder(10, "a", "Apple"));
    let batch = c.commit().unwrap();
    let place = parent_of(&c, 10).unwrap();
    // The row is an inline view of the paragraph.
    let paragraph = parent_of(&c, parent_of(&c, place).unwrap()).unwrap();
    let key = c.key(paragraph).unwrap();
    assert_eq!(c.nodes[key as usize].kind, Kind::Text);
    // Laid out as an attachment of the paragraph: it has a frame.
    assert!(frame_of(&batch, place).is_some(), "{:?}", batch.items);
}

/// One render placed straight in a paragraph (as `TextView` places
/// `renderCustom`'s inline nodes).
#[derive(Clone, PartialEq, Props)]
struct MentionProps {
    render_item: crate::element::Prop<Option<Renderer<String>>>,
}

#[component]
fn Mention(props: MentionProps) -> impl IntoElement {
    text("Hi ").child(dynamic(move || -> Option<Rendered> {
        props
            .render_item
            .get()
            .map(|r| r.render("a", "Ann".to_owned()))
    }))
}

/// A [`Mention`] in a box of the component's own (as `TextView` places an
/// image's, which takes its press).
#[component]
fn FramedMention(props: MentionProps) -> impl IntoElement {
    text("Hi ").child(
        view()
            .max_w(relative(1.0))
            .__pass_position(true)
            .child(dynamic(move || -> Option<Rendered> {
                props
                    .render_item
                    .get()
                    .map(|r| r.render("a", "Ann".to_owned()))
            })),
    )
}

/// Component `C` with JS's answer to its render: a holder (10) of the
/// app's view, a chip (12) styled `chip`.
fn core_with_mention<C: crate::element::Component<Props = MentionProps>>(
    chip: &[(&str, StyleValue<'_>)],
) -> (Core<FakeEngine>, MountBatch) {
    let mut c = core();
    let mut registry = Registry::new();
    registry.register::<C>();
    c.set_components(registry);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Component(std::any::type_name::<C>().into()),
            },
            Op::SetProp {
                id: 2,
                prop: Prop::RustProp(
                    "renderItem",
                    Some(AnyValue::new(Some(Renderer::<String>::__js_of(
                        "renderItem",
                        2,
                    )))),
                ),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    c.commit().unwrap();
    assert_eq!(asked(&mut c), ["$render a Ann"]);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 10,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 10,
                prop: Prop::ComponentRender("renderItem\u{1f}a".into()),
            },
            Op::Create {
                id: 12,
                tag: Tag::View,
            },
            style_op(12, chip),
            Op::Insert {
                parent: 10,
                child: 12,
                before: None,
            },
            Op::Insert {
                parent: 2,
                child: 10,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    (c, batch)
}

/// The placeholder, JS's holder and a box of the component's own around
/// them are not the app's views: the content's `verticalAlign` and
/// `copyText` count for the render in its line.
#[test]
fn a_render_in_a_paragraph_sits_by_its_contents_vertical_align() {
    fn check<C: crate::element::Component<Props = MentionProps>>() {
        let chip = |align: &'static str| {
            [
                ("width", StyleValue::Number(30.0)),
                ("height", StyleValue::Number(20.0)),
                ("verticalAlign", StyleValue::Str(align)),
            ]
        };
        let aligned = |c: &mut Core<FakeEngine>, batch: &MountBatch| {
            let (paragraph, text) = batch
                .items
                .iter()
                .find_map(|i| match i {
                    MountItem::Text { id, text, .. } => Some((*id, text.clone())),
                    _ => None,
                })
                .expect("the text is built again");
            let layout = c.nodes[c.key(paragraph).unwrap() as usize].layout.unwrap();
            assert_eq!(text.attachments.len(), 1);
            let align = c.text_cx(layout).alignments.get(text.attachments[0].index);
            (align, text.copied_text(0..text.len_utf16()))
        };
        let (mut c, batch) = core_with_mention::<C>(&chip("middle"));
        let name = std::any::type_name::<C>();
        assert_eq!(
            aligned(&mut c, &batch),
            (crate::VerticalAlign::Middle, "Hi ".to_owned()),
            "{name}"
        );
        // A change of the content's builds the text again.
        apply(&mut c, vec![style_op(12, &chip("text-top"))]);
        let batch = c.commit().unwrap();
        assert_eq!(
            aligned(&mut c, &batch).0,
            crate::VerticalAlign::TextTop,
            "{name}"
        );
        apply(
            &mut c,
            vec![Op::SetProp {
                id: 12,
                prop: Prop::CopyText(Some("@ann".into())),
            }],
        );
        let batch = c.commit().unwrap();
        assert_eq!(aligned(&mut c, &batch).1, "Hi @ann", "{name}");
    }
    check::<Mention>();
    check::<FramedMention>();
}

/// The percentages of a render's content in a paragraph are of the
/// paragraph's width, though the boxes around it are as wide as it is.
#[test]
fn a_render_in_a_paragraph_takes_its_share_of_the_paragraphs_width() {
    fn sizes(batch: &MountBatch) -> ((f32, f32), (f32, f32)) {
        let chip = frame_of(batch, 12).expect("the content's frame").size;
        let attached = batch.items.iter().find_map(|i| match i {
            MountItem::Text { text, .. } => text.attachments.first(),
            _ => None,
        });
        let attached = attached.expect("the text is built again");
        (
            (chip.width.0, chip.height.0),
            (attached.width.0, attached.height.0),
        )
    }
    fn check<C: crate::element::Component<Props = MentionProps>>() {
        let name = std::any::type_name::<C>();
        // 320 points of text: half of them, in a shape of its own, beside
        // a margin.
        let (mut c, batch) = core_with_mention::<C>(&[
            ("width", StyleValue::Str("50%")),
            ("aspectRatio", StyleValue::Number(2.0)),
            ("marginLeft", StyleValue::Number(10.0)),
        ]);
        assert_eq!(sizes(&batch), ((160.0, 80.0), (170.0, 80.0)), "{name}");
        // A new width of the text.
        c.set_viewport(size_pt(200.0, 480.0));
        let batch = c.commit().unwrap();
        assert_eq!(sizes(&batch), ((100.0, 50.0), (110.0, 50.0)), "{name}");
        // Held to a share of it.
        apply(
            &mut c,
            vec![style_op(
                12,
                &[
                    ("width", StyleValue::Number(400.0)),
                    ("maxWidth", StyleValue::Str("25%")),
                    ("height", StyleValue::Number(20.0)),
                ],
            )],
        );
        let batch = c.commit().unwrap();
        assert_eq!(sizes(&batch), ((50.0, 20.0), (50.0, 20.0)), "{name}");
    }
    check::<Mention>();
    check::<FramedMention>();
    // A maximum of more than all of it, which the text has room for.
    let (_, batch) = core_with_mention::<Mention>(&[
        ("width", StyleValue::Number(700.0)),
        ("maxWidth", StyleValue::Str("150%")),
        ("height", StyleValue::Number(20.0)),
    ]);
    assert_eq!(sizes(&batch), ((480.0, 20.0), (480.0, 20.0)));
}

/// A view whose limits are percentages keeps its width where they leave it as
/// it is, also after a width of the text that they did not.
#[test]
fn a_render_in_a_paragraph_keeps_the_width_its_shares_allow() {
    let width = |c: &mut Core<FakeEngine>, text: f32| {
        c.set_viewport(size_pt(text, 480.0));
        let batch = c.commit().unwrap();
        frame_of(&batch, 12)
            .expect("the content's frame")
            .size
            .width
            .0
    };
    // At most half as much again as the text.
    let (mut c, _) = core_with_mention::<Mention>(&[
        ("width", StyleValue::Number(300.0)),
        ("maxWidth", StyleValue::Str("150%")),
        ("height", StyleValue::Number(20.0)),
    ]);
    for (text, wide) in [(100.0, 150.0), (240.0, 300.0), (160.0, 240.0)] {
        assert_eq!(width(&mut c, text), wide, "in {text}");
    }
    // At least a fifth of it.
    let (mut c, _) = core_with_mention::<Mention>(&[
        ("width", StyleValue::Number(40.0)),
        ("minWidth", StyleValue::Str("20%")),
        ("height", StyleValue::Number(20.0)),
    ]);
    for (text, wide) in [(150.0, 40.0), (400.0, 80.0), (100.0, 40.0)] {
        assert_eq!(width(&mut c, text), wide, "in {text}");
    }
}

/// A [`Mention`] with a width of its own.
#[component]
fn SizedMention(props: MentionProps) -> impl IntoElement {
    text("Hi ").child(dynamic(move || -> Option<Rendered> {
        let render = props.render_item.get();
        render.map(|r| r.render("a", "Ann".to_owned()).w(px(100.0)))
    }))
}

/// A [`Mention`] with a limit of its own.
#[component]
fn LimitedMention(props: MentionProps) -> impl IntoElement {
    text("Hi ").child(dynamic(move || -> Option<Rendered> {
        let render = props.render_item.get();
        render.map(|r| r.render("a", "Ann".to_owned()).max_w(px(100.0)))
    }))
}

/// A [`Mention`] with a padding of its own.
#[component]
fn PaddedMention(props: MentionProps) -> impl IntoElement {
    text("Hi ").child(dynamic(move || -> Option<Rendered> {
        let render = props.render_item.get();
        render.map(|r| r.render("a", "Ann".to_owned()).p(px(10.0)))
    }))
}

/// A [`Mention`] as wide as its height and proportions make it.
#[component]
fn ShapedMention(props: MentionProps) -> impl IntoElement {
    text("Hi ").child(dynamic(move || -> Option<Rendered> {
        let render = props.render_item.get();
        render.map(|r| {
            let place = r.render("a", "Ann".to_owned());
            place.h(px(50.0)).aspect_ratio(2.0)
        })
    }))
}

/// A [`Mention`] in a column of a width of its own.
#[component]
fn GridMention(props: MentionProps) -> impl IntoElement {
    text("Hi ").child(dynamic(move || -> Option<Rendered> {
        let render = props.render_item.get();
        render.map(|r| {
            let place = r.render("a", "Ann".to_owned());
            place.grid().grid_template_columns("100px")
        })
    }))
}

/// Where a box around a render's content has a width, a limit, a padding or
/// a column of its own, the content's percentages are of what that leaves.
#[test]
fn a_render_in_a_paragraph_takes_its_share_of_a_sized_box_around_it() {
    fn check<C: crate::element::Component<Props = MentionProps>>(room: f32) {
        let name = std::any::type_name::<C>();
        let width = |chip: [(&str, StyleValue<'_>); 2]| {
            let height = ("height", StyleValue::Number(20.0));
            let (_, batch) = core_with_mention::<C>(&[chip[0], chip[1], height]);
            let chip = frame_of(&batch, 12).expect("the content's frame");
            chip.size.width.0
        };
        let half = ("width", StyleValue::Str("50%"));
        let wide = ("width", StyleValue::Number(400.0));
        let held = ("maxWidth", StyleValue::Str("100%"));
        assert_eq!(width([half, held]), room / 2.0, "{name}");
        assert_eq!(width([wide, held]), room, "{name}");
    }
    check::<SizedMention>(100.0);
    check::<ShapedMention>(100.0);
    check::<LimitedMention>(100.0);
    check::<GridMention>(100.0);
    // 320 points of text less 20.
    check::<PaddedMention>(300.0);
    // Out of the flow, of the box it is placed in: 20 points of padding.
    let (_, batch) = core_with_mention::<PaddedMention>(&[
        ("position", StyleValue::Str("absolute")),
        ("width", StyleValue::Str("50%")),
        ("height", StyleValue::Number(20.0)),
    ]);
    assert_eq!(frame_of(&batch, 12).unwrap().size.width.0, 10.0);
}

/// A maximum that is a share of the paragraph's width narrows a render's
/// content only where the content is wider. One of all the width costs no
/// layout elsewhere, also in a paragraph that was narrower before.
#[test]
fn a_render_in_a_paragraph_is_narrowed_only_where_it_is_wider_than_its_maximum() {
    fn run<C: crate::element::Component<Props = MentionProps>>(
        chip: &[(&str, StyleValue<'_>)],
    ) -> ([Option<f32>; 4], u64) {
        let mut c = core_with_mention::<C>(chip).0;
        let bar = [
            ("width", StyleValue::Number(40.0)),
            ("height", StyleValue::Number(10.0)),
        ];
        apply(
            &mut c,
            vec![
                Op::Create {
                    id: 13,
                    tag: Tag::View,
                },
                style_op(13, &bar),
                Op::Insert {
                    parent: 12,
                    child: 13,
                    before: None,
                },
            ],
        );
        c.commit().unwrap();
        let seen = [30.0, 300.0, 280.0, 30.0].map(|width| {
            c.set_viewport(size_pt(width, 480.0));
            c.layout.computed = 0;
            let batch = c.commit().unwrap();
            let view = frame_of(&batch, 12).map(|f| f.size.width.0);
            (view, c.layout.computed)
        });
        // The view's widths, and the layouts from one width with room for it
        // to another.
        (seen.map(|(view, _)| view), seen[2].1)
    }
    fn check<C: crate::element::Component<Props = MentionProps>>() {
        let own = ("width", StyleValue::Number(40.0));
        let all = ("maxWidth", StyleValue::Str("100%"));
        let half = ("maxWidth", StyleValue::Str("50%"));
        let (_, layouts) = run::<C>(&[own]);
        for chip in [&[own, all][..], &[all]] {
            let widths = [Some(30.0), Some(40.0), None, Some(30.0)];
            assert_eq!(run::<C>(chip), (widths, layouts));
        }
        for chip in [&[own, half][..], &[half]] {
            let widths = [Some(15.0), Some(40.0), None, Some(15.0)];
            assert_eq!(run::<C>(chip).0, widths);
        }
    }
    check::<Mention>();
    check::<FramedMention>();
}

/// A view (12) styled `chip` straight in a text (2).
fn core_with_view_in_text(chip: &[(&str, StyleValue<'_>)]) -> Core<FakeEngine> {
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::Text,
            },
            Op::Create {
                id: 12,
                tag: Tag::View,
            },
            style_op(12, chip),
            Op::Insert {
                parent: 2,
                child: 12,
                before: None,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    c
}

/// A view in a paragraph is as wide as it is rounded to where its margin
/// puts it, which another width of the paragraph changes: so is its room in
/// the text, which its margin is part of.
#[test]
fn a_view_in_a_paragraph_is_rounded_where_its_margin_puts_it() {
    let mut c = core_with_view_in_text(&[
        ("width", StyleValue::Number(100.4)),
        ("height", StyleValue::Number(20.0)),
        ("marginLeft", StyleValue::Str("10%")),
    ]);
    let mut widths = Vec::new();
    for width in [320.0, 324.0] {
        c.set_viewport(size_pt(width, 480.0));
        let batch = c.commit().unwrap();
        let frame = frame_of(&batch, 12).expect("the view's frame");
        let room = batch.items.iter().find_map(|i| match i {
            MountItem::Text { text, .. } => text.attachments.first(),
            _ => None,
        });
        widths.push((frame.size.width.0, room.map(|r| r.width.0)));
    }
    assert_eq!(widths, [(100.0, Some(132.0)), (101.0, Some(133.0))]);
}

/// The margins of what a render shows in a paragraph count for it in its
/// line, through the holders around it, until they are taken off.
#[test]
fn a_render_in_a_paragraph_keeps_room_for_its_contents_margins() {
    let chip = |left, right| {
        [
            ("width", StyleValue::Number(30.0)),
            ("height", StyleValue::Number(20.0)),
            ("marginLeft", StyleValue::Number(left)),
            ("marginRight", StyleValue::Number(right)),
        ]
    };
    let (mut c, batch) = core_with_mention::<Mention>(&chip(8.0, 4.0));
    let room = |batch: &MountBatch| {
        let sent = batch.items.iter().rev().find_map(|i| match i {
            MountItem::Text { text, .. } => text.attachments.first().map(|a| a.width.0),
            _ => None,
        });
        sent.expect("the text is sent")
    };
    assert_eq!(room(&batch), 42.0);
    apply(&mut c, vec![style_op(12, &chip(0.0, 0.0))]);
    assert_eq!(room(&c.commit().unwrap()), 30.0);
}

/// A view in a paragraph whose padding is a share of the paragraph's width
/// holds its content elsewhere in another width, though its size stays.
#[test]
fn a_view_in_a_paragraph_moves_its_content_with_its_padding() {
    let chip = [
        ("width", StyleValue::Number(100.0)),
        ("height", StyleValue::Number(20.0)),
        ("paddingLeft", StyleValue::Str("10%")),
    ];
    let in_text = core_with_view_in_text(&chip);
    let rendered = core_with_mention::<Mention>(&chip).0;
    let framed = core_with_mention::<FramedMention>(&chip).0;
    for (name, mut c) in [
        ("a view", in_text),
        ("a render", rendered),
        ("a render in a box", framed),
    ] {
        apply(
            &mut c,
            vec![
                Op::Create {
                    id: 13,
                    tag: Tag::View,
                },
                style_op(
                    13,
                    &[
                        ("width", StyleValue::Number(10.0)),
                        ("height", StyleValue::Number(10.0)),
                    ],
                ),
                Op::Insert {
                    parent: 12,
                    child: 13,
                    before: None,
                },
            ],
        );
        let left = |batch: MountBatch| frame_of(&batch, 13).map(|f| f.origin.x.0);
        assert_eq!(left(c.commit().unwrap()), Some(32.0), "{name}");
        c.set_viewport(size_pt(200.0, 480.0));
        assert_eq!(left(c.commit().unwrap()), Some(20.0), "{name}");
    }
}

#[component]
fn InlineSpanMention(props: MentionProps) -> impl IntoElement {
    text("Hi ").child(dynamic(move || -> Option<Rendered> {
        props
            .render_item
            .get()
            .map(|r| r.__render_inline("a", "Ann".to_owned()))
    }))
}

#[test]
fn a_render_inline_text_holder_flattens_into_its_paragraph_and_a_view_stays_an_attachment() {
    let mut c = core();
    let mut registry = Registry::new();
    registry.register::<InlineSpanMention>();
    c.set_components(registry);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Component(std::any::type_name::<InlineSpanMention>().into()),
            },
            Op::SetProp {
                id: 2,
                prop: Prop::RustProp(
                    "renderItem",
                    Some(AnyValue::new(Some(Renderer::<String>::__js_of(
                        "renderItem",
                        2,
                    )))),
                ),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    c.commit().unwrap();
    let mut events = Vec::new();
    c.take_events(&mut events);
    let asked_events = events
        .into_iter()
        .filter_map(|e| match e {
            crate::element::JsEvent::Render {
                host,
                prop,
                key,
                inline,
                ..
            } => Some((host, prop, key.to_string(), inline)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(asked_events, [(2, "renderItem", "a".to_owned(), true)]);

    // Case 1: JS creates a Tag::Text holder (10) containing a Tag::Text span (12) -> zero attachments.
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 10,
                tag: Tag::Text,
            },
            Op::SetProp {
                id: 10,
                prop: Prop::ComponentRender("renderItem\u{1f}a".into()),
            },
            Op::Create {
                id: 12,
                tag: Tag::Text,
            },
            Op::SetProp {
                id: 12,
                prop: Prop::TestId(Some("inline-span".into())),
            },
            Op::CreateText {
                id: 14,
                text: "Ann".into(),
            },
            Op::Insert {
                parent: 12,
                child: 14,
                before: None,
            },
            Op::Insert {
                parent: 10,
                child: 12,
                before: None,
            },
            Op::Insert {
                parent: 2,
                child: 10,
                before: None,
            },
        ],
    );
    c.commit().unwrap();
    let place = parent_of(&c, 10).unwrap();
    let paragraph = parent_of(&c, place).unwrap();
    let p_key = c.key(paragraph).unwrap();
    let layout = c.nodes[p_key as usize].layout.unwrap();
    {
        let cx = c.text_cx(layout);
        assert_eq!(cx.text.text, "Hi Ann");
        assert!(
            cx.text.attachments.is_empty(),
            "inline <Text> inside render_inline must not create an attachment: {:?}",
            cx.text.attachments
        );
        assert_eq!(cx.text.test_ids.len(), 1);
        assert_eq!(cx.text.test_ids[0].test_id.as_ref(), "inline-span");
        assert_eq!((cx.text.test_ids[0].start, cx.text.test_ids[0].end), (3, 6));
    }

    // Case 2: Returning a <View> chip (20) inside the Tag::Text holder still renders as an attachment.
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: 10,
                child: 12,
            },
            Op::Release { id: 12 },
            Op::Release { id: 14 },
            Op::Create {
                id: 20,
                tag: Tag::View,
            },
            style_op(
                20,
                &[
                    ("width", StyleValue::Number(30.0)),
                    ("height", StyleValue::Number(20.0)),
                    ("verticalAlign", StyleValue::Str("middle")),
                ],
            ),
            Op::Insert {
                parent: 10,
                child: 20,
                before: None,
            },
        ],
    );
    c.commit().unwrap();
    let cx = c.text_cx(layout);
    assert_eq!(cx.text.attachments.len(), 1);
    assert_eq!(
        cx.alignments.get(cx.text.attachments[0].index),
        crate::VerticalAlign::Middle
    );
}

#[test]
fn rust_renderer_render_inline_flattens_text_span_without_attachment() {
    #[component]
    fn Host() -> impl IntoElement {
        let r = Renderer::new(|name: &String| text(name.clone()).test_id("rust-inline"));
        view().child(text("Hi ").child(r.__render_inline("k", "World".to_owned())))
    }
    let mut c = core();
    let mut registry = Registry::new();
    registry.register::<Host>();
    c.set_components(registry);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Component(std::any::type_name::<Host>().into()),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    c.commit().unwrap();
    let host_key = c.key(2).unwrap();
    let para_key = c.nodes[host_key as usize].children[0];
    assert_eq!(c.nodes[para_key as usize].kind, Kind::Text);
    let layout = c.nodes[para_key as usize].layout.unwrap();
    let cx = c.text_cx(layout);
    assert_eq!(cx.text.text, "Hi World");
    assert!(cx.text.attachments.is_empty());
    assert_eq!(cx.text.test_ids.len(), 1);
    assert_eq!(cx.text.test_ids[0].test_id.as_ref(), "rust-inline");
}

/// A popup's list: a scroll view as long as its rows (up to 300 pt),
/// the rows in its viewport, each drawn by the app's function, keyed by
/// their items' keys.
#[derive(Clone, PartialEq, Props)]
struct PickerProps {
    #[prop(default)]
    items: crate::element::Prop<Vec<String>>,
    render_item: crate::element::Prop<Option<Renderer<String>>>,
}

#[component]
fn Picker(props: PickerProps) -> impl IntoElement {
    let (items, render) = (props.items, props.render_item);
    view().max_h(px(300.0)).child(
        scroll().flex_shrink(1.0).min_h(px(0.0)).child(
            list(
                move || items.with(Vec::len),
                move |at| {
                    view().child(dynamic(move || -> Option<Rendered> {
                        let (key, label) = items.with(|i| split(&i[at.index()]));
                        render.get().map(|r| r.render(key, label))
                    }))
                },
            )
            .keys(move || items.with(|i| i.iter().map(|i| split(i).0).collect::<Vec<_>>()))
            .viewport(ListViewport::Parent),
        ),
    )
}

#[test]
fn a_lists_rows_drawn_by_js_are_measured_once_their_drawing_arrives() {
    let mut c = core();
    let mut registry = Registry::new();
    registry.register::<Picker>();
    c.set_components(registry);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Component(std::any::type_name::<Picker>().into()),
            },
            Op::SetProp {
                id: 2,
                prop: Prop::RustProp(
                    "renderItem",
                    Some(AnyValue::new(Some(Renderer::<String>::__js_of(
                        "renderItem",
                        2,
                    )))),
                ),
            },
            Op::SetProp {
                id: 2,
                prop: rust_prop::<PickerProps>("items", Some(json!(["a:Apple", "b:Banana"]))),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    // Asked in no particular order.
    let mut renders = asked(&mut c);
    renders.sort();
    assert_eq!(renders, ["$render a Apple", "$render b Banana"]);
    let scroll = batch
        .items
        .iter()
        .find_map(|i| match i {
            MountItem::Create {
                id,
                kind: crate::ViewKind::Scroll,
            } => Some(*id),
            _ => None,
        })
        .expect("the scroll view");
    // The rows hold only their placeholders: they keep their estimates
    // (50 pt) instead of measuring nothing, which would leave the
    // scroll view no viewport to render them in.
    let height = |batch: &MountBatch| frame_of(batch, scroll).map(|f| f.size.height.0);
    assert_eq!(height(&batch), Some(100.0), "{:?}", batch.items);

    // JS's drawings arrive: the rows are measured in this commit (16 pt
    // each), the scroll view follows and the rows are placed.
    apply(&mut c, holder(10, "a", "Apple"));
    apply(&mut c, holder(20, "b", "Banana"));
    let batch = c.commit().unwrap();
    assert_eq!(height(&batch), Some(32.0), "{:?}", batch.items);
    let cell = |holder: NodeId| {
        let mut key = c.key(holder).unwrap();
        loop {
            let parent = c.nodes[key as usize].parent;
            assert_ne!(parent, NO_KEY, "in a cell");
            if c.nodes[parent as usize].list.is_some() {
                return c.nodes[key as usize].id;
            }
            key = parent;
        }
    };
    let rows: Vec<(f32, f32)> = [10, 20]
        .into_iter()
        .map(|h| {
            let frame = frame_of(&batch, cell(h)).expect("the row is placed");
            (frame.origin.y.0, frame.size.height.0)
        })
        .collect();
    assert_eq!(rows, [(0.0, 16.0), (16.0, 16.0)], "{:?}", batch.items);
    // What JS drew is laid out in them.
    for holder in [10, 20] {
        let frame = frame_of(&batch, holder).expect("the holder is laid out");
        assert_eq!(frame.size.height.0, 16.0);
    }
}

#[test]
fn js_rendered_rust_list_rows_defer_content_size_change_until_holders_arrive() {
    let mut c = core();
    let mut registry = Registry::new();
    registry.register::<Picker>();
    c.set_components(registry);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Component(std::any::type_name::<Picker>().into()),
            },
            Op::SetProp {
                id: 2,
                prop: Prop::RustProp(
                    "renderItem",
                    Some(AnyValue::new(Some(Renderer::<String>::__js_of(
                        "renderItem",
                        2,
                    )))),
                ),
            },
            Op::SetProp {
                id: 2,
                prop: rust_prop::<PickerProps>("items", Some(json!(["a:Apple", "b:Banana"]))),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    let _ = batch;
    let list_id = c
        .nodes
        .iter()
        .find_map(|(_, n)| n.list.as_ref().map(|_| n.id))
        .expect("the list");
    // Attach `onContentSizeChange` to the parent-viewport list while the
    // render-slot holders are still pending.
    apply(
        &mut c,
        vec![Op::Listen {
            id: list_id,
            event: EventKind::ContentSizeChange,
            enabled: true,
        }],
    );
    let content_sizes = |c: &mut Core<FakeEngine>| {
        js_events(c)
            .into_iter()
            .filter_map(|(id, kind, p)| match (kind, p) {
                (EventKind::ContentSizeChange, EventPayload::Map(fields)) => fields
                    .iter()
                    .find(|(k, _)| *k == "height")
                    .and_then(|(_, v)| match v {
                        PayloadValue::Number(h) => Some((id, *h)),
                        _ => None,
                    }),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    // Still awaiting JS holders: the list does not leak the transient 100 pt estimate.
    c.commit();
    assert!(content_sizes(&mut c).is_empty());

    // JS holders arrive (16 pt each): the list reports the exact 32 pt height.
    apply(&mut c, holder(10, "a", "Apple"));
    apply(&mut c, holder(20, "b", "Banana"));
    c.commit().unwrap();
    let reported = content_sizes(&mut c);
    assert_eq!(reported, vec![(list_id, 32.0)]);
}

#[test]
fn a_row_drawn_by_js_stays_in_its_cell_when_rows_before_it_go() {
    let mut c = core();
    let mut registry = Registry::new();
    registry.register::<Picker>();
    c.set_components(registry);
    let fruits = [
        "a:Apple", "b:Banana", "c:Cherry", "d:Date", "e:Elder", "f:Fig",
    ];
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Component(std::any::type_name::<Picker>().into()),
            },
            Op::SetProp {
                id: 2,
                prop: Prop::RustProp(
                    "renderItem",
                    Some(AnyValue::new(Some(Renderer::<String>::__js_of(
                        "renderItem",
                        2,
                    )))),
                ),
            },
            Op::SetProp {
                id: 2,
                prop: rust_prop::<PickerProps>("items", Some(json!(fruits))),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    c.commit().unwrap();
    assert_eq!(asked(&mut c).len(), 6);
    for (i, fruit) in fruits.iter().enumerate() {
        let (key, label) = split(fruit);
        apply(&mut c, holder(10 * (i as NodeId + 1), &key, &label));
    }
    c.commit().unwrap();
    let (elder, fig) = (parent_of(&c, 50).unwrap(), parent_of(&c, 60).unwrap());

    // A filter keeps the last two: their cells move up to rows 0 and 1.
    // The freed cells of Apple and Banana read the rows now at their
    // old indices, Elder and Fig, and place them too; the rows' own
    // cells keep showing them.
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 2,
            prop: rust_prop::<PickerProps>("items", Some(json!(["e:Elder", "f:Fig"]))),
        }],
    );
    let batch = c.commit().unwrap();
    assert_eq!(
        (parent_of(&c, 50), parent_of(&c, 60)),
        (Some(elder), Some(fig)),
        "{:?}",
        batch.items
    );
    let mut renders = asked(&mut c);
    renders.sort();
    assert_eq!(
        renders,
        ["$unrender a", "$unrender b", "$unrender c", "$unrender d"]
    );
}

/// A Rust view passing a closure: rendered on the spot.
#[derive(Clone, PartialEq, Props)]
struct ShelvesProps {}

#[component]
fn Shelves(_props: ShelvesProps) -> impl IntoElement {
    shelf()
        .items(vec!["a:Apple".to_owned(), "b:Banana".to_owned()])
        .render_item(|label| text(format!("[{label}]")))
}

#[test]
fn a_rust_renderer_renders_in_place() {
    let mut c = core();
    c.mount_root(&Root::new::<Shelves>(|| ShelvesProps {}));
    let batch = c.commit().unwrap();
    let texts: Vec<_> = batch
        .items
        .iter()
        .filter_map(|i| match i {
            MountItem::Text { text, .. } => Some(text.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["[Apple]", "[Banana]"]);
    assert!(js_events(&mut c).is_empty());
}

/// A view styling a part with the app's classes.
#[derive(Clone, PartialEq, Props)]
struct CardProps {
    #[prop(default)]
    heading_class: crate::element::Prop<Option<SharedString>>,
}

#[component]
fn Card(props: CardProps) -> impl IntoElement {
    view().child(
        view()
            .bg(crate::element::palette::RED.shade(500))
            .border_2()
            .app_class(props.heading_class),
    )
}

fn core_with_card(class: &str) -> Core<FakeEngine> {
    let mut c = core();
    let mut registry = Registry::new();
    registry.register::<Card>();
    c.set_components(registry);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Component(std::any::type_name::<Card>().into()),
            },
            card_class(class),
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    c
}

fn card_class(class: &str) -> Op {
    Op::SetProp {
        id: 2,
        prop: rust_prop::<CardProps>("headingClass", Some(json!(class))),
    }
}

/// The heading's view: the host's only child.
fn heading(c: &Core<FakeEngine>) -> NodeId {
    let key = c.key(2).unwrap();
    let child = c.nodes[key as usize].children[0];
    c.nodes[child as usize].id
}

#[test]
fn the_apps_classes_go_after_an_elements_own_styles() {
    let mut c = core_with_card("bg-white dark:bg-black");
    let batch = c.commit().unwrap();
    let id = heading(&c);
    let style = view_style_of(&batch, id).unwrap();
    // The app's background wins; the view's own border stays.
    assert_eq!(style.background_color, Color(0xffff_ffff));
    assert_eq!(style.borders.widths.to_array().map(|w| w.0), [2.0; 4]);
    // Dark: the app's dark variant.
    c.set_class_environment(crate::tailwind::ClassEnvironment {
        dark: true,
        ..Default::default()
    });
    let batch = c.commit().unwrap();
    assert_eq!(
        view_style_of(&batch, id).unwrap().background_color,
        Color(0x0000_00ff)
    );
    // Another class from the app: applied again, on the same node.
    apply(&mut c, vec![card_class("bg-red-500 dark:bg-white")]);
    let batch = c.commit().unwrap();
    assert_eq!(heading(&c), id);
    assert_eq!(
        view_style_of(&batch, id).unwrap().background_color,
        Color(0xffff_ffff)
    );
    // None: the view's own.
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 2,
            prop: rust_prop::<CardProps>("headingClass", None),
        }],
    );
    let batch = c.commit().unwrap();
    assert_eq!(
        view_style_of(&batch, id).unwrap().background_color,
        Color::from(crate::element::palette::RED.shade(500))
    );
}

/// Parts with classes, some for a state, and the typed styles of a style
/// prop: set once, bound, and only later (`state_inline_style`).
#[component]
fn StyledParts() -> impl IntoElement {
    use crate::element::{Style, StyleRefinement};
    let tall = signal(false);
    let given =
        move || Style::from(StyleRefinement::default().h(px(if tall.get() { 30.0 } else { 20.0 })));
    let later = move || match tall.get() {
        true => Style::from(StyleRefinement::default().h(px(30.0))),
        false => Style::default(),
    };
    let class = || Some(SharedString::from("w-[5px] h-[8px] dark:h-[9px]"));
    view()
        .on_press(move || tall.set(true))
        .child(view().app_class(class()).inline_style(given()))
        .child(view().inline_style(given).app_class(class()))
        .child(view().state_inline_style(later).app_class(class()))
        // The view's own typed style stays under its class.
        .child(view().h(px(20.0)).app_class(class()))
}

#[test]
fn a_style_props_typed_styles_win_over_the_parts_classes() {
    let mut c = core();
    c.mount_root(&Root::new::<StyledParts>(|| ()));
    let batch = c.commit().unwrap();
    let top = views::root_host(&batch);
    let parts = c.nodes[c.key(top).unwrap() as usize].children.to_vec();
    let mut heights = vec![0.0; parts.len()];
    // What the platform has after `batch` too.
    let mut after = |c: &Core<FakeEngine>, batch: &MountBatch| {
        for (&part, height) in parts.iter().zip(&mut heights) {
            if let Some(frame) = frame_of(batch, c.nodes[part as usize].id) {
                assert_eq!(frame.size.width.0, 5.0, "the class's");
                *height = frame.size.height.0;
            }
        }
        heights.clone()
    };
    assert_eq!(after(&c, &batch), [20.0, 20.0, 8.0, 8.0]);
    assert!(c.component_event(top, EventKind::Press, &EventPayload::None));
    let batch = c.commit().unwrap();
    assert_eq!(after(&c, &batch), [20.0, 30.0, 30.0, 8.0]);
    // A class for a state or the appearance stays over them.
    c.set_class_environment(crate::tailwind::ClassEnvironment {
        dark: true,
        ..Default::default()
    });
    let batch = c.commit().unwrap();
    assert_eq!(after(&c, &batch), [9.0; 4]);
}

/// A part style given beside classes of a state and of a group, and its
/// own variants over theirs.
#[component]
fn PartsInStates() -> impl IntoElement {
    use crate::element::{Style, StyleRefinement};
    let given = || Style::from(StyleRefinement::default().h(px(20.0)));
    let class = |c: &'static str| Some(SharedString::from(c));
    view()
        .app_class(class("group"))
        .child(
            view()
                .app_class(class("h-[8px] hover:h-[12px]"))
                .inline_style(given()),
        )
        .child(
            view()
                .app_class(class("h-[8px] group-hover:h-[14px]"))
                .inline_style(given()),
        )
        // Its own variant over the class's of the same.
        .child(
            view()
                .app_class(class("h-[8px] group-hover:h-[14px]"))
                .inline_style(Style::from(
                    StyleRefinement::default()
                        .h(px(20.0))
                        .group_hover(|s| s.h(px(16.0))),
                )),
        )
}

#[test]
fn a_style_props_typed_styles_stay_under_a_states_classes() {
    let mut c = core();
    c.mount_root(&Root::new::<PartsInStates>(|| ()));
    let batch = c.commit().unwrap();
    let top = views::root_host(&batch);
    let parts = c.nodes[c.key(top).unwrap() as usize].children.to_vec();
    let heights = |c: &Core<FakeEngine>| {
        parts
            .iter()
            .map(|&p| c.nodes[p as usize].frame.size.height.0)
            .collect::<Vec<_>>()
    };
    assert_eq!(heights(&c), [20.0; 3]);
    c.set_states(
        c.nodes[parts[0] as usize].id,
        crate::tailwind::state::HOVERED,
    );
    c.commit().unwrap();
    assert_eq!(heights(&c), [12.0, 20.0, 20.0]);
    c.set_states(c.nodes[parts[0] as usize].id, 0);
    c.set_states(top, crate::tailwind::state::HOVERED);
    c.commit().unwrap();
    assert_eq!(heights(&c), [20.0, 14.0, 16.0]);
}

/// A bound part style, then classes coming and going under it.
#[component]
fn ClassUnderAPartStyle() -> impl IntoElement {
    use crate::element::{Style, StyleRefinement};
    let step = signal(0u32);
    let height = move || match step.get() {
        0 => 21.0,
        4 => 22.0,
        _ => 20.0,
    };
    view().on_press(move || step.update(|s| *s += 1)).child(
        view()
            .h(px(10.0))
            .inline_style(move || Style::from(StyleRefinement::default().h(px(height()))))
            .app_class(move || matches!(step.get(), 2 | 4).then(|| SharedString::from("h-[8px]"))),
    )
}

#[test]
fn a_part_style_lowered_without_classes_is_lowered_again_for_them() {
    let mut c = core();
    c.mount_root(&Root::new::<ClassUnderAPartStyle>(|| ()));
    let batch = c.commit().unwrap();
    let top = views::root_host(&batch);
    let part = c.nodes[c.key(top).unwrap() as usize].children[0];
    let mut heights = vec![c.nodes[part as usize].frame.size.height.0];
    for _ in 0..4 {
        assert!(c.component_event(top, EventKind::Press, &EventPayload::None));
        let _ = c.commit();
        heights.push(c.nodes[part as usize].frame.size.height.0);
    }
    // The part style's, over the class whenever it is there.
    assert_eq!(heights, [21.0, 20.0, 20.0, 20.0, 22.0]);
}

/// Bound paint of the element's own beside a part style's paint: under
/// the part's background, beside its opacity, and beside its background.
#[component]
fn PaintBesidePartStyles() -> impl IntoElement {
    use crate::element::{Style, StyleRefinement};
    let step = signal(0u32);
    let part = || StyleRefinement::default();
    let color = move || match step.get() % 2 {
        0 => rgb(0x336699),
        _ => rgb(0x993366),
    };
    view()
        .on_press(move || step.update(|s| *s += 1))
        .child(
            view()
                .w(px(10.0))
                .inline_style(Style::from(part().bg(rgb(0x00ff00))))
                .bg(color),
        )
        .child(
            view()
                .w(px(10.0))
                .inline_style(Style::from(part().opacity(0.5)))
                .bg(color),
        )
        .child(
            view()
                .w(px(10.0))
                .inline_style(Style::from(part().bg(rgb(0x00ff00))))
                .translate_x(move || px(step.get() as f32)),
        )
}

#[test]
fn bound_paint_beside_a_part_styles_paint_is_patched_in_place() {
    let mut c = core();
    c.mount_root(&Root::new::<PaintBesidePartStyles>(|| ()));
    let batch = c.commit().unwrap();
    let top = views::root_host(&batch);
    let parts = c.nodes[c.key(top).unwrap() as usize].children.to_vec();
    let classes = |c: &Core<FakeEngine>| {
        (parts.iter())
            .map(|&p| {
                c.nodes[p as usize]
                    .classes
                    .clone()
                    .map(|l| std::rc::Rc::as_ptr(&l))
            })
            .collect::<Vec<_>>()
    };
    let lowered = classes(&c);
    let green = Color::from(rgb(0x00ff00));
    for step in 1..4u32 {
        assert!(c.component_event(top, EventKind::Press, &EventPayload::None));
        let batch = c.commit().unwrap();
        let id = |i: usize| c.nodes[parts[i] as usize].id;
        // The part's background stays over the element's own: nothing to
        // send.
        assert!(view_style_of(&batch, id(0)).is_none(), "{:?}", batch.items);
        assert_eq!(
            c.nodes[parts[0] as usize].view_style.background_color,
            green
        );
        // Beside a part's opacity, the element's own background.
        let style = view_style_of(&batch, id(1)).unwrap();
        let color = [rgb(0x336699), rgb(0x993366)][step as usize % 2];
        assert_eq!(style.background_color, Color::from(color));
        assert_eq!(style.opacity, 0.5);
        // Beside a part's background, the element's own translation.
        let style = view_style_of(&batch, id(2)).unwrap();
        assert_eq!(style.background_color, green);
        let mut moved = crate::transform::Transform::IDENTITY;
        moved.push(crate::transform::TransformKind::TranslateX, step as f32);
        assert_eq!(style.transform, moved);
        // None lowered again.
        assert_eq!(classes(&c), lowered);
    }
}

/// A part of [`RandomParts`]: `(how, kind, n)` of each declaration (`how`:
/// 0 its own, 1 its own bound, 2 a part style's, 3 a bound part style's, 4
/// a part style's while the value is odd, 5 and 6 a part style of
/// [`several`] declarations, static and bound, 7 its own while the value is
/// even, 8 a part style of [`several`] while it is odd; `kind`:
/// [`declared`]), and
/// its class (0 none, 1 always, 2 while the value's second bit is set, 3 a
/// decoration's while that bit is set).
#[derive(Clone, Debug)]
struct PartRecipe {
    decls: Vec<(u8, usize, usize)>,
    class: u8,
}

thread_local! {
    /// [`RandomParts`]'s parts and the values their signals start at.
    static RECIPES: std::cell::RefCell<(Vec<PartRecipe>, Vec<u32>)> =
        const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
    /// The signals of the parts [`RandomParts`] made last.
    static VALUES: std::cell::RefCell<Vec<Signal<u32>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// A background of each appearance: `n`'s light, the next one dark.
fn adaptive(n: usize) -> crate::element::AdaptiveColor {
    let colors = [rgb(0xff0000), rgb(0x00ff00), rgb(0x0000ff), rgb(0x123456)];
    crate::element::AdaptiveColor {
        light: colors[n % 4].into(),
        dark: colors[(n + 1) % 4].into(),
    }
}

/// `s` with declaration `kind` (a background, an opacity, a translation, a
/// scale, a height, a gradient background, a perspective, an underline, a
/// line through, no decoration, a rotation, no translation, no scale, no
/// rotation, a background of each appearance, no 3D transform, an X
/// rotation) of value `n`.
fn declared<S: crate::element::Styled>(s: S, kind: usize, n: usize) -> S {
    let colors = [rgb(0xff0000), rgb(0x00ff00), rgb(0x0000ff), rgb(0x123456)];
    let angle = crate::geometry::Radians(n as f32 / 10.0);
    match kind {
        0 => s.bg(colors[n % 4]),
        1 => s.opacity(0.25 * (n % 4) as f32),
        2 => s.translate_x(px(n as f32)),
        3 => s.scale(1.0 + n as f32 / 10.0),
        4 => s.h(px(10.0 + n as f32)),
        5 => s
            .bg_linear(crate::geometry::deg(10.0 * n as f32))
            .gradient_from(colors[n % 4])
            .gradient_to(colors[(n + 2) % 4]),
        6 => s.perspective(px(100.0 + n as f32)),
        7 => s.underline(),
        8 => s.line_through(),
        9 => s.no_underline(),
        10 => s.rotate(angle),
        11 => s.translate_none(),
        12 => s.scale_none(),
        13 => s.rotate_none(),
        14 => s.bg(adaptive(n)),
        15 => s.transform_none(),
        _ => s.rotate_x(angle),
    }
}

/// [`declared`], bound to `value` (plus `at`).
fn bound<S: crate::element::Styled>(s: S, kind: usize, value: Signal<u32>, at: usize) -> S {
    bound_to(s, kind, move || value.get() as usize + at)
}

/// [`declared`], bound to what `n` reads.
fn bound_to<S: crate::element::Styled>(
    s: S,
    kind: usize,
    n: impl Fn() -> usize + Copy + 'static,
) -> S {
    let colors = [rgb(0xff0000), rgb(0x00ff00), rgb(0x0000ff), rgb(0x123456)];
    match kind {
        0 => s.bg(move || colors[n() % 4]),
        1 => s.opacity(move || 0.25 * (n() % 4) as f32),
        2 => s.translate_x(move || px(n() as f32)),
        3 => s.scale(move || 1.0 + n() as f32 / 10.0),
        4 => s.h(move || px(10.0 + n() as f32)),
        5 => s
            .bg_linear(move || crate::geometry::deg(10.0 * n() as f32))
            .gradient_from(move || colors[n() % 4]),
        6 => s.perspective(move || px(100.0 + n() as f32)),
        10 => s.rotate(move || crate::geometry::Radians(n() as f32 / 10.0)),
        14 => s.bg(move || adaptive(n())),
        16 => s.rotate_x(move || crate::geometry::Radians(n() as f32 / 10.0)),
        // Decorations and the `none`s take no value.
        kind => declared(s, kind, 0),
    }
}

#[component]
fn RandomParts() -> impl IntoElement {
    use crate::element::{Style, StyleRefinement};
    let (recipes, values) = RECIPES.with(|r| r.borrow().clone());
    let mut signals = Vec::new();
    let mut parts = view();
    for (recipe, value) in recipes.into_iter().zip(values) {
        let value = signal(value);
        signals.push(value);
        let mut part = view().w(px(5.0));
        for (at, &(how, kind, n)) in recipe.decls.iter().enumerate() {
            let given = move |n: usize| Style::from(declared(StyleRefinement::default(), kind, n));
            part = match how {
                0 => declared(part, kind, n),
                1 => bound(part, kind, value, at),
                2 => part.inline_style(given(n)),
                3 => part.inline_style(move || given(value.get() as usize + at)),
                4 => part.state_inline_style(move || match value.get() % 2 {
                    1 => given(n),
                    _ => Style::default(),
                }),
                5 => part.inline_style(several(kind, n)),
                6 => part.inline_style(move || several(kind, value.get() as usize + at)),
                7 => part.style_when(move || value.get() % 2 == 0, |s| declared(s, kind, n)),
                _ => part.state_inline_style(move || match value.get() % 2 {
                    1 => several(kind, n),
                    _ => Style::default(),
                }),
            };
        }
        let class = recipe.class;
        let class = move || match class {
            1 => Some("h-[8px] bg-[#abcdef]"),
            2 if value.get() & 2 != 0 => Some("h-[8px] bg-[#abcdef]"),
            3 if value.get() & 2 != 0 => Some("line-through"),
            _ => None,
        };
        parts = parts.child(part.app_class(move || class().map(SharedString::from)));
    }
    VALUES.with(|v| *v.borrow_mut() = signals);
    parts
}

/// A part style of 2 to 4 declarations ([`declared`]), as `n` says: of
/// `kind` and the kinds 5, 10 and 15 after it.
fn several(kind: usize, n: usize) -> crate::element::Style {
    let mut s = crate::element::StyleRefinement::default();
    for i in 0..2 + n % 3 {
        s = declared(s, (kind + 5 * i) % 17, n + i);
    }
    crate::element::Style::from(s)
}

/// `C` mounted, in dark appearance when `dark`, and its root view.
fn mount_in<C: Component<Props = ()>>(dark: bool) -> (Core<FakeEngine>, Key) {
    let mut c = core();
    c.set_class_environment(crate::tailwind::ClassEnvironment {
        dark,
        ..Default::default()
    });
    c.mount_root(&Root::new::<C>(|| ()));
    let batch = c.commit().unwrap();
    let top = c.key(views::root_host(&batch)).unwrap();
    (c, top)
}

/// What each part in `top` draws, the text style it gives, and its frame.
fn drawn_parts(c: &Core<FakeEngine>, top: Key) -> Vec<String> {
    c.nodes[top as usize]
        .children
        .iter()
        .map(|&p| {
            let n = &c.nodes[p as usize];
            format!("{:?} {:?} {:?}", *n.view_style, *n.text_style, n.frame)
        })
        .collect()
}

#[test]
fn bound_styles_beside_part_styles_draw_what_a_fresh_mount_draws() {
    for seed in 0..200u64 {
        let mut random = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut below = move |n: usize| {
            random ^= random >> 12;
            random ^= random << 25;
            random ^= random >> 27;
            (random.wrapping_mul(0x2545_F491_4F6C_DD1D) % n as u64) as usize
        };
        let recipes: Vec<_> = (0..6)
            .map(|_| PartRecipe {
                decls: (0..1 + below(4))
                    .map(|_| (below(5) as u8, below(17), below(8)))
                    .collect(),
                class: [0, 0, 1, 2, 3][below(5)] as u8,
            })
            .collect();
        random_parts_draw_what_a_fresh_mount_draws(seed, &recipes, &mut below);
    }
}

/// [`RandomParts`] of `recipes`, in dark appearance for an odd `seed`, over
/// 8 rounds of changed values (`below` picks them): what each draws is what
/// a fresh mount of the same values draws.
fn random_parts_draw_what_a_fresh_mount_draws(
    seed: u64,
    recipes: &[PartRecipe],
    below: &mut impl FnMut(usize) -> usize,
) {
    RECIPES.with(|r| *r.borrow_mut() = (recipes.to_vec(), vec![0; recipes.len()]));
    let dark = seed % 2 == 1;
    let (mut c, top) = mount_in::<RandomParts>(dark);
    let signals = VALUES.with(|v| v.borrow().clone());
    let mut values = vec![0u32; recipes.len()];
    for round in 0..8 {
        {
            let _entered = c.components.runtime.enter();
            for (i, signal) in signals.iter().enumerate() {
                if below(3) != 0 {
                    values[i] += 1 + below(2) as u32;
                    signal.set(values[i]);
                }
            }
        }
        let _ = c.commit();
        RECIPES.with(|r| r.borrow_mut().1 = values.clone());
        let (fresh, fresh_top) = mount_in::<RandomParts>(dark);
        assert_eq!(
            drawn_parts(&c, top),
            drawn_parts(&fresh, fresh_top),
            "seed {seed}, round {round}: {recipes:?} at {values:?}"
        );
    }
}

/// Part styles of several declarations, static and bound, beside several
/// bound paint declarations of the element's own (and, among them, some of
/// the other kinds) draw what a fresh mount draws; as a value turns odd or
/// even, the element's own bound declarations grow as the part style's
/// shrink, or the other way.
#[test]
fn several_part_declarations_beside_several_bound_ones_draw_what_a_fresh_mount_draws() {
    // What a paint patch writes: backgrounds, an opacity, the transforms.
    const PAINT: [usize; 7] = [0, 1, 2, 3, 10, 14, 16];
    for seed in 0..200u64 {
        let mut random = (seed + 991).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut below = move |n: usize| {
            random ^= random >> 12;
            random ^= random << 25;
            random ^= random >> 27;
            (random.wrapping_mul(0x2545_F491_4F6C_DD1D) % n as u64) as usize
        };
        let recipes: Vec<_> = (0..6)
            .map(|_| {
                let mut decls: Vec<_> = (0..2 + below(3))
                    .map(|_| (1, PAINT[below(PAINT.len())], below(8)))
                    .collect();
                for _ in 0..1 + below(3) {
                    let decl = ([5, 5, 6, 0, 2, 3, 7, 8][below(8)], below(17), below(8));
                    decls.insert(below(decls.len() + 1), decl);
                }
                PartRecipe {
                    decls,
                    class: [0, 0, 1, 2, 3][below(5)] as u8,
                }
            })
            .collect();
        random_parts_draw_what_a_fresh_mount_draws(seed, &recipes, &mut below);
    }
}

thread_local! {
    /// [`PropAndOwnBound`]: the part style's kind of paint and the
    /// element's own ([`declared`]), whether the element's own is given
    /// first, and the values of the part style's signal and the element's.
    static PROP_AND_OWN: Cell<(usize, usize, bool, u32, u32)> =
        const { Cell::new((0, 0, false, 0, 0)) };
}

/// A part whose part style's paint and own paint are each bound to a
/// signal of their own ([`PROP_AND_OWN`]; the signals go to [`VALUES`]).
#[component]
fn PropAndOwnBound() -> impl IntoElement {
    use crate::element::{Style, StyleRefinement};
    let (prop_kind, own_kind, own_first, p, o) = PROP_AND_OWN.with(Cell::get);
    let (prop, own) = (signal(p), signal(o));
    VALUES.with(|v| *v.borrow_mut() = vec![prop, own]);
    let given = move || {
        let value = prop.get() as usize;
        Style::from(declared(StyleRefinement::default(), prop_kind, value))
    };
    let part = view().w(px(5.0));
    let part = if own_first {
        bound(part, own_kind, own, 0).inline_style(given)
    } else {
        bound(part.inline_style(given), own_kind, own, 0)
    };
    view().child(part)
}

#[test]
fn a_part_styles_and_the_elements_own_bound_paint_changed_in_one_commit_draw_what_a_fresh_mount_draws()
 {
    // A background, an opacity, a translation, a scale, a rotation, a
    // background of each appearance.
    let kinds = [0, 1, 2, 3, 10, 14];
    for prop_kind in kinds {
        for own_kind in kinds {
            for (own_first, prop_set_first, dark) in
                (0..8).map(|i| (i & 1 != 0, i & 2 != 0, i & 4 != 0))
            {
                PROP_AND_OWN.with(|c| c.set((prop_kind, own_kind, own_first, 0, 0)));
                let (mut c, top) = mount_in::<PropAndOwnBound>(dark);
                let [prop, own] = VALUES.with(|v| v.borrow().clone()).try_into().unwrap();
                for step in 1..4u32 {
                    let (p, o) = (step, 2 * step + 1);
                    {
                        let _entered = c.components.runtime.enter();
                        if prop_set_first {
                            prop.set(p);
                            own.set(o);
                        } else {
                            own.set(o);
                            prop.set(p);
                        }
                    }
                    let _ = c.commit();
                    PROP_AND_OWN.with(|c| c.set((prop_kind, own_kind, own_first, p, o)));
                    let (fresh, fresh_top) = mount_in::<PropAndOwnBound>(dark);
                    assert_eq!(
                        drawn_parts(&c, top),
                        drawn_parts(&fresh, fresh_top),
                        "part style {prop_kind} at {p}, own {own_kind} at {o}, own first \
                         {own_first}, part style's set first {prop_set_first}, dark {dark}"
                    );
                }
            }
        }
    }
}

thread_local! {
    /// [`SharedValue`]: the element's own kind of paint and the part
    /// style's ([`declared`]), whether the element's own is given first,
    /// and the values of the signal both read and of the one that makes
    /// one of them fail.
    static SHARED: Cell<(usize, usize, bool, u32, u8)> = const { Cell::new((0, 0, false, 0, 0)) };
    /// How many times [`SharedValue`]'s styles failed.
    static FAILED: Cell<u32> = const { Cell::new(0) };
}

/// Fails (panics) when `fail` reads `which`.
fn fail_at(fail: Signal<u32>, which: u32) {
    if fail.get() == which {
        FAILED.with(|c| c.set(c.get() + 1));
        panic!("a bound style failed");
    }
}

/// A part whose own bound paint and part style read one signal (the first
/// in [`VALUES`]). The second fails one of them: 1 the element's own, 2
/// the part style, before it reads the first. At 2 mod 3 the part style
/// is taken away; at 3 mod 4 the element's own stops reading the signal.
#[component]
fn SharedValue() -> impl IntoElement {
    use crate::element::{Style, StyleRefinement};
    let (own_kind, prop_kind, own_first, n, f) = SHARED.with(Cell::get);
    let (value, fail) = (signal(n), signal(u32::from(f)));
    VALUES.with(|v| *v.borrow_mut() = vec![value, fail]);
    let given = move || {
        fail_at(fail, 2);
        match value.get() as usize {
            n if n % 3 == 2 => Style::default(),
            n => Style::from(declared(StyleRefinement::default(), prop_kind, n)),
        }
    };
    let own = move || {
        fail_at(fail, 1);
        match value.get_untracked() % 4 {
            3 => 3,
            _ => value.get() as usize,
        }
    };
    let part = view().w(px(5.0));
    let part = if own_first {
        bound_to(part, own_kind, own).state_inline_style(given)
    } else {
        bound_to(part.state_inline_style(given), own_kind, own)
    };
    view().child(part)
}

/// The element's own bound paint resolves before a part style's, whichever
/// was given first: one reading a signal the other reads, failing before
/// it reads it, or no longer reading it draws what a fresh mount draws once
/// nothing fails.
#[test]
fn bound_styles_reading_one_signal_draw_what_a_fresh_mount_draws_after_one_fails() {
    // The signal's value and which one fails, step by step.
    let steps: [(u32, u8); 13] = [
        (1, 0),
        (2, 0),
        (3, 1),
        (4, 1),
        (5, 0),
        (6, 2),
        (7, 2),
        (8, 0),
        (11, 0),
        (12, 1),
        (12, 0),
        (14, 2),
        (15, 0),
    ];
    let kinds = [0, 1, 2, 3, 4, 14];
    for own_kind in kinds {
        for prop_kind in kinds {
            for own_first in [false, true] {
                SHARED.with(|c| c.set((own_kind, prop_kind, own_first, 0, 0)));
                let (mut c, top) = mount_in::<SharedValue>(false);
                let [value, fail] = VALUES.with(|v| v.borrow().clone()).try_into().unwrap();
                let mut failing = 0;
                for (n, f) in steps {
                    let before = FAILED.with(Cell::get);
                    {
                        // Which fails first: each set runs what reads it.
                        let _entered = c.components.runtime.enter();
                        fail.set(u32::from(f));
                        value.set(n);
                    }
                    let _ = c.commit();
                    // Failing from this step on. While it fails, whether a
                    // new value runs the style again depends on what ran
                    // before the failure.
                    let failed = FAILED.with(Cell::get) > before;
                    let case = format!(
                        "own {own_kind}, part style {prop_kind}, own first {own_first}, at {n}"
                    );
                    if f == 0 {
                        assert!(!failed, "{case}");
                    } else if failing == 0 {
                        assert!(failed, "{case}");
                    }
                    failing = f;
                    if f != 0 {
                        continue;
                    }
                    SHARED.with(|c| c.set((own_kind, prop_kind, own_first, n, 0)));
                    let (fresh, fresh_top) = mount_in::<SharedValue>(false);
                    assert_eq!(
                        drawn_parts(&c, top),
                        drawn_parts(&fresh, fresh_top),
                        "own {own_kind}, part style {prop_kind}, own first {own_first}, at {n}"
                    );
                }
            }
        }
    }
}

thread_local! {
    /// [`PartStyleReplaced`]: the element's own kind of paint
    /// ([`declared`]), whether it is given first, and the values of the
    /// part style's signal and the element's.
    static REPLACED: Cell<(usize, bool, u32, u32)> = const { Cell::new((0, false, 0, 0)) };
}

/// A part whose part style is replaced and taken away
/// (`state_inline_style`), beside paint of its own bound to a signal of
/// its own ([`REPLACED`]; the signals go to [`VALUES`]).
#[component]
fn PartStyleReplaced() -> impl IntoElement {
    use crate::element::{Style, StyleRefinement};
    let (own_kind, own_first, w, o) = REPLACED.with(Cell::get);
    let (which, own) = (signal(w), signal(o));
    VALUES.with(|v| *v.borrow_mut() = vec![which, own]);
    let part_style = move || {
        let s = StyleRefinement::default();
        match which.get() % 4 {
            0 => Style::from(s.bg(rgb(0x00ff00))),
            1 => Style::from(s.opacity(0.5)),
            2 => Style::default(),
            _ => Style::from(s.bg(rgb(0x0000ff)).translate_x(px(3.0))),
        }
    };
    let part = view().w(px(5.0));
    let part = if own_first {
        bound(part, own_kind, own, 0).state_inline_style(part_style)
    } else {
        bound(part.state_inline_style(part_style), own_kind, own, 0)
    };
    view().child(part)
}

#[test]
fn the_elements_own_bound_paint_after_its_part_style_is_replaced_or_taken_away_draws_what_a_fresh_mount_draws()
 {
    // The part style's (a background, an opacity, none, another background
    // and a translation) and the element's own value, one change a commit,
    // then both in one.
    let steps = [
        (1, 0),
        (1, 1),
        (2, 1),
        (2, 2),
        (3, 2),
        (3, 3),
        (0, 3),
        (0, 0),
        (2, 0),
        (2, 1),
        (3, 2),
        (0, 3),
        (1, 0),
        (2, 1),
        (0, 2),
    ];
    for own_kind in [0, 1, 2, 14] {
        for (own_first, dark) in (0..4).map(|i| (i & 1 != 0, i & 2 != 0)) {
            REPLACED.with(|c| c.set((own_kind, own_first, 0, 0)));
            let (mut c, top) = mount_in::<PartStyleReplaced>(dark);
            let [which, own] = VALUES.with(|v| v.borrow().clone()).try_into().unwrap();
            for (w, o) in steps {
                {
                    let _entered = c.components.runtime.enter();
                    which.set(w);
                    own.set(o);
                }
                let _ = c.commit();
                REPLACED.with(|c| c.set((own_kind, own_first, w, o)));
                let (fresh, fresh_top) = mount_in::<PartStyleReplaced>(dark);
                assert_eq!(
                    drawn_parts(&c, top),
                    drawn_parts(&fresh, fresh_top),
                    "own {own_kind} at {o}, part style {w}, own first {own_first}, dark {dark}"
                );
            }
        }
    }
}

thread_local! {
    /// The value [`SharedPartStyle`]'s signal mounts at.
    static SHARED_PART_AT: Cell<u32> = const { Cell::new(0) };
    /// [`SharedPartStyle`]'s part style as it was made, and as a state gave
    /// it each time.
    static SHARED_PART_SEEN: std::cell::RefCell<(String, Vec<String>)> =
        const { std::cell::RefCell::new((String::new(), Vec::new())) };
}

/// One part style, with a group of its own, given as it is to three parts
/// (each with a group of its own first, so the part style's is renamed in
/// each), by a state to a fourth, and last to a fifth, beside bound paint
/// of each part's own.
#[component]
fn SharedPartStyle() -> impl IntoElement {
    use crate::element::{Style, StyleRefinement};
    let value = signal(SHARED_PART_AT.with(Cell::get));
    VALUES.with(|v| *v.borrow_mut() = vec![value]);
    let part = Style::from(
        StyleRefinement::default()
            .h(px(12.0))
            .bg(rgb(0x00ff00))
            .group_hover_named("row", |s| s.opacity(0.5)),
    );
    SHARED_PART_SEEN.with(|s| *s.borrow_mut() = (format!("{part:?}"), Vec::new()));
    let color = move || match value.get() % 2 {
        0 => rgb(0x336699),
        _ => rgb(0x993366),
    };
    let mut parts = view();
    for name in ["a", "b", "c"] {
        parts = parts.child(
            view()
                .group_hover_named(name, |s| s.w(px(6.0)))
                .w(px(5.0))
                .inline_style(part.clone())
                .bg(color),
        );
    }
    let later = part.clone();
    parts = parts.child(view().w(px(5.0)).bg(color).state_inline_style(move || {
        SHARED_PART_SEEN.with(|s| s.borrow_mut().1.push(format!("{later:?}")));
        match value.get() % 2 {
            1 => later.clone(),
            _ => Style::default(),
        }
    }));
    parts.child(view().w(px(5.0)).inline_style(part).bg(color))
}

#[test]
fn a_part_style_given_to_several_parts_stays_as_the_app_made_it() {
    let mount = |at: u32| {
        SHARED_PART_AT.with(|s| s.set(at));
        mount_in::<SharedPartStyle>(false)
    };
    let (mut c, top) = mount(0);
    let [value] = VALUES.with(|v| v.borrow().clone()).try_into().unwrap();
    for step in 1..5 {
        {
            let _entered = c.components.runtime.enter();
            value.set(step);
        }
        let _ = c.commit();
        let (made, seen) = SHARED_PART_SEEN.with(|s| s.borrow().clone());
        assert!(!seen.is_empty());
        assert!(seen.iter().all(|s| *s == made), "{made} then {seen:?}");
        let (fresh, fresh_top) = mount(step);
        assert_eq!(
            drawn_parts(&c, top),
            drawn_parts(&fresh, fresh_top),
            "step {step}"
        );
    }
}

#[component]
fn TokenChild() -> impl IntoElement {
    view().w(px(9.0)).h(px(2.0))
}

#[component]
fn TokenParent() -> impl IntoElement {
    view().child(token_child().app_class(Some(SharedString::from("w-(--width)"))))
}

#[test]
fn token_values_restyle_classes_given_to_nested_components() {
    let mut tokens = crate::element::tokens::sample();
    tokens.set_number("width", -1.0);
    let mut c = core();
    c.set_tokens(tokens);
    c.mount_root(&Root::of::<TokenParent>());
    let batch = c.commit().unwrap();
    let child = c
        .nodes
        .iter()
        .find_map(|(_, node)| {
            (node.children.is_empty() && node.frame.size.width.0 == 9.0).then_some(node.id)
        })
        .expect("the child keeps its own 9pt width");
    assert_eq!(
        frame_of(&batch, child).map(|frame| frame.size.width.0),
        Some(9.0),
        "{:?}",
        batch.items
    );

    let mut tokens = crate::element::tokens::sample();
    tokens.set_number("width", 4.0);
    c.set_tokens(tokens);
    let batch = c
        .commit()
        .expect("the token value change restyles the child");
    assert_eq!(
        frame_of(&batch, child).map(|frame| frame.size.width.0),
        Some(4.0),
        "{:?}",
        batch.items
    );
}

/// Bound paint of the element's own before a part style's static
/// declarations in the list: beside the part's height and background, beside
/// its height alone, and under a part background whose bound one comes and
/// goes.
#[component]
fn OwnBeforeStaticPartStyles() -> impl IntoElement {
    use crate::element::{Style, StyleRefinement};
    let step = signal(0u32);
    let part = StyleRefinement::default;
    let color = move || match step.get() % 2 {
        0 => rgb(0x336699),
        _ => rgb(0x993366),
    };
    view()
        .on_press(move || step.update(|s| *s += 1))
        .child(
            view()
                .w(px(10.0))
                .inline_style(Style::from(part().h(px(20.0)).bg(rgb(0x00ff00))))
                .bg(color),
        )
        .child(
            view()
                .w(px(10.0))
                .inline_style(Style::from(part().h(px(20.0))))
                .bg(color),
        )
        .child(
            view()
                .w(px(10.0))
                .inline_style(Style::from(part().bg(rgb(0x00ff00))))
                .state_inline_style(move || match step.get() % 3 {
                    1 => Style::from(part().bg(rgb(0x0000ff))),
                    _ => Style::default(),
                })
                .bg(color),
        )
}

#[test]
fn a_part_styles_static_declarations_after_the_elements_bound_paint_keep_the_direct_path() {
    let mut c = core();
    c.mount_root(&Root::new::<OwnBeforeStaticPartStyles>(|| ()));
    let batch = c.commit().unwrap();
    let top = views::root_host(&batch);
    let parts = c.nodes[c.key(top).unwrap() as usize].children.to_vec();
    let lowered = |c: &Core<FakeEngine>, i: usize| {
        (c.nodes[parts[i] as usize].classes.clone()).map(|l| std::rc::Rc::as_ptr(&l))
    };
    let (first, second) = (lowered(&c, 0), lowered(&c, 1));
    let (green, blue) = (Color::from(rgb(0x00ff00)), Color::from(rgb(0x0000ff)));
    for step in 1..7u32 {
        assert!(c.component_event(top, EventKind::Press, &EventPayload::None));
        let batch = c.commit().unwrap();
        let id = |i: usize| c.nodes[parts[i] as usize].id;
        // Under the part's background, beside its height: nothing to send,
        // nothing lowered again.
        assert!(view_style_of(&batch, id(0)).is_none(), "{:?}", batch.items);
        assert_eq!(
            c.nodes[parts[0] as usize].view_style.background_color,
            green
        );
        assert_eq!(lowered(&c, 0), first);
        // Beside the part's height: the element's own background, patched.
        let color = Color::from([rgb(0x336699), rgb(0x993366)][step as usize % 2]);
        assert_eq!(
            view_style_of(&batch, id(1)).unwrap().background_color,
            color
        );
        assert_eq!(lowered(&c, 1), second);
        // The part's bound background over its static one, and the static
        // one back when it goes.
        let color = if step % 3 == 1 { blue } else { green };
        assert_eq!(
            c.nodes[parts[2] as usize].view_style.background_color,
            color
        );
    }
}

/// A part of [`StatefulParts`]: `(how, state, kind, n)` of each declaration
/// (`how` as in [`PartRecipe`]; `state`: 0 none, 1 hovered, 2 pressed, 3
/// the group hovered, 4 the group pressed, a part style's in the group's
/// states alone), its class (0 none, 1 plain, 2 with states) and whether
/// its colors transition.
#[derive(Clone, Debug)]
struct StatefulRecipe {
    decls: Vec<(u8, u8, usize, usize)>,
    class: u8,
    transition: bool,
}

thread_local! {
    /// [`StatefulParts`]'s parts and the values their signals start at.
    static STATEFUL: std::cell::RefCell<(Vec<StatefulRecipe>, Vec<u32>)> =
        const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
}

/// [`RandomParts`] in a group, with states.
#[component]
fn StatefulParts() -> impl IntoElement {
    use crate::element::{Style, StyleRefinement};
    let (recipes, values) = STATEFUL.with(|r| r.borrow().clone());
    let mut signals = Vec::new();
    let mut parts = view().group();
    for (recipe, value) in recipes.into_iter().zip(values) {
        let value = signal(value);
        signals.push(value);
        let mut part = view().w(px(5.0));
        if recipe.transition {
            part = part.transition_colors();
        }
        for (at, &(how, state, kind, n)) in recipe.decls.iter().enumerate() {
            let given = move |n: usize| {
                let s = StyleRefinement::default();
                Style::from(match state {
                    0 => declared(s, kind, n),
                    1 | 3 => s.group_hover(|s| declared(s, kind, n)),
                    _ => s.group_active(|s| declared(s, kind, n)),
                })
            };
            let own = move |s: StyleRefinement| match how {
                0 => declared(s, kind, n),
                _ => bound(s, kind, value, at),
            };
            part = match (how, state) {
                (0, 0) => declared(part, kind, n),
                (1, 0) => bound(part, kind, value, at),
                (0 | 1, 1) => part.hover(own),
                (0 | 1, 2) => part.active(own),
                (0 | 1, 3) => part.group_hover(own),
                (0 | 1, _) => part.group_active(own),
                (2, _) => part.inline_style(given(n)),
                (3, _) => part.inline_style(move || given(value.get() as usize + at)),
                _ => part.state_inline_style(move || match value.get() % 2 {
                    1 => given(n),
                    _ => Style::default(),
                }),
            };
        }
        let class = match recipe.class {
            1 => Some("h-[8px] bg-[#abcdef]"),
            2 => Some("h-[8px] hover:bg-[#abcdef] active:opacity-50 group-hover:h-[12px]"),
            _ => None,
        };
        parts = parts.child(part.app_class(class.map(SharedString::from)));
    }
    VALUES.with(|v| *v.borrow_mut() = signals);
    parts
}

#[test]
fn part_styles_beside_states_and_bound_paint_draw_what_a_fresh_mount_draws() {
    let mut steps = 0;
    for seed in 0..40u64 {
        let mut random = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut below = move |n: usize| {
            random ^= random >> 12;
            random ^= random << 25;
            random ^= random >> 27;
            (random.wrapping_mul(0x2545_F491_4F6C_DD1D) % n as u64) as usize
        };
        let recipes: Vec<_> = (0..5)
            .map(|_| StatefulRecipe {
                decls: (0..1 + below(4))
                    .map(|_| (below(5) as u8, below(5) as u8, below(17), below(8)))
                    .collect(),
                class: below(3) as u8,
                transition: below(4) == 0,
            })
            .collect();
        STATEFUL.with(|r| *r.borrow_mut() = (recipes.clone(), vec![0; recipes.len()]));
        let dark = seed % 2 == 1;
        let (mut c, top) = mount_in::<StatefulParts>(dark);
        let signals = VALUES.with(|v| v.borrow().clone());
        let parts = c.nodes[top as usize].children.to_vec();
        let (mut values, mut states, mut group) = (vec![0u32; 5], vec![0u16; 5], 0u16);
        for step in 0..20 {
            // A value, a part's states or the group's change.
            match below(3) {
                0 => {
                    let _entered = c.components.runtime.enter();
                    let i = below(5);
                    values[i] += 1 + below(2) as u32;
                    signals[i].set(values[i]);
                }
                1 => {
                    let i = below(5);
                    states[i] = below(4) as u16;
                    c.set_states(c.nodes[parts[i] as usize].id, states[i]);
                }
                _ => {
                    group = below(4) as u16;
                    c.set_states(c.nodes[top as usize].id, group);
                }
            }
            let _ = c.commit();
            STATEFUL.with(|r| r.borrow_mut().1 = values.clone());
            let (mut fresh, fresh_top) = mount_in::<StatefulParts>(dark);
            let fresh_parts = fresh.nodes[fresh_top as usize].children.to_vec();
            for (&p, &s) in fresh_parts.iter().zip(&states) {
                fresh.set_states(fresh.nodes[p as usize].id, s);
            }
            fresh.set_states(fresh.nodes[fresh_top as usize].id, group);
            let _ = fresh.commit();
            assert_eq!(
                drawn_parts(&c, top),
                drawn_parts(&fresh, fresh_top),
                "seed {seed}, step {step}: {recipes:?} at {values:?}, states {states:?}, group {group}"
            );
            steps += 1;
        }
    }
    assert_eq!(steps, 800);
}

thread_local! {
    /// The step [`TakenRules`] mounts at.
    static TAKEN_AT: Cell<u32> = const { Cell::new(0) };
}

/// A part whose own bound background changes at every step, beside a part
/// style, classes and a theme color that change at some, and that another
/// element takes the place of at step 7.
#[component]
fn TakenRules() -> impl IntoElement {
    use crate::element::{Style, StyleRefinement};
    let step = signal(TAKEN_AT.with(Cell::get));
    let color = move || match step.get() % 2 {
        0 => rgb(0x336699),
        _ => rgb(0x993366),
    };
    // The same at steps 0 to 1, 2 to 4 and from 5 (in a state too).
    let part = move || {
        let s = StyleRefinement::default();
        Style::from(match step.get() {
            0 | 1 => s.h(px(20.0)),
            2..=4 => s.h(px(24.0)),
            _ => s.h(px(26.0)).group_hover(|s| s.opacity(0.25)),
        })
    };
    // The same at steps 0 to 2 and from 3, with a theme color (the theme
    // changes at step 4).
    let class = move || {
        Some(SharedString::from(match step.get() {
            0..=2 => "h-[8px] rounded-[2px]",
            _ => "h-[9px] border border-brand opacity-50",
        }))
    };
    let other = move || {
        let s = StyleRefinement::default();
        Style::from(s.h(px(30.0)).opacity(0.75))
    };
    view().on_press(move || step.update(|s| *s += 1)).child(
        when(
            move || step.get() >= 7,
            move || {
                view()
                    .w(px(12.0))
                    .inline_style(other)
                    .app_class(class)
                    .bg(color)
            },
        )
        .otherwise(move || {
            view()
                .w(px(10.0))
                .inline_style(part)
                .app_class(class)
                .bg(color)
        }),
    )
}

/// What every node under `key` draws, and its frame.
fn drawn_tree(c: &Core<FakeEngine>, key: Key, out: &mut Vec<String>) {
    for &k in &c.nodes[key as usize].children {
        let n = &c.nodes[k as usize];
        out.push(format!(
            "{:?} {:?} {:?}",
            *n.view_style, *n.text_style, n.frame
        ));
        drawn_tree(c, k, out);
    }
}

#[test]
fn a_part_styles_rules_are_taken_again_only_where_nothing_of_theirs_changed() {
    const THEME: &str = r##"{ "colors": { "brand": "#ff0000" } }"##;
    let mount = |step: u32| {
        TAKEN_AT.with(|s| s.set(step));
        let mut c = core();
        if step >= 4 {
            c.set_tailwind_theme(THEME);
        }
        c.mount_root(&Root::new::<TakenRules>(|| ()));
        let batch = c.commit().unwrap();
        let top = views::root_host(&batch);
        (c, top)
    };
    let drawn = |c: &Core<FakeEngine>, top: NodeId| {
        let mut out = Vec::new();
        drawn_tree(c, c.key(top).unwrap(), &mut out);
        out
    };
    let (mut c, top) = mount(0);
    let mut heights = Vec::new();
    for step in 1..10 {
        if step == 4 {
            c.set_tailwind_theme(THEME);
        }
        assert!(c.component_event(top, EventKind::Press, &EventPayload::None));
        let _ = c.commit();
        let (fresh, fresh_top) = mount(step);
        let now = drawn(&c, top);
        assert_eq!(now, drawn(&fresh, fresh_top), "step {step}");
        let part = c.nodes[c.key(top).unwrap() as usize].children[0];
        heights.push(c.nodes[part as usize].frame.size.height.0);
    }
    // The part style's height, over the classes' at every step.
    assert_eq!(
        heights,
        [20.0, 24.0, 24.0, 24.0, 26.0, 26.0, 30.0, 30.0, 30.0]
    );
}

/// A declaration of a [`PrecedencePart`]: where it comes from (0 the
/// element's own static, 1 its own bound, 2 its own `hover`, 3 its own
/// `group-hover`, 4 to 7 the same of a part style), the property (a
/// height, an opacity, a background) and its value.
#[derive(Clone, Copy, Debug)]
struct Given {
    from: u8,
    property: u8,
    n: u32,
}

/// A part of [`PrecedenceParts`]: its declarations, its classes (a variant:
/// none, `hover:`, `group-hover:`, `dark:`, `!`; a property; a value) and
/// when it has them: always, at an odd value of its second signal, never.
#[derive(Clone, Debug)]
struct PrecedencePart {
    given: Vec<Given>,
    classes: Vec<(u8, u8, u32)>,
    classes_when: u8,
}

thread_local! {
    /// [`PrecedenceParts`]' parts.
    static PRECEDENCE: std::cell::RefCell<Vec<PrecedencePart>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// The signals of the parts [`PrecedenceParts`] made last: the bound
    /// values, the classes.
    static PRECEDENCE_SIGNALS: std::cell::RefCell<Vec<(Signal<u32>, Signal<u32>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

const PRECEDENCE_COLORS: [u32; 8] = [
    0x110000, 0x220000, 0x330000, 0x440000, 0x550000, 0x660000, 0x770000, 0x880000,
];

/// `s` with `property` at `n`.
fn precedence_set<S: crate::element::Styled>(s: S, property: u8, n: u32) -> S {
    match property {
        0 => s.h(px(10.0 + (n % 8) as f32)),
        1 => s.opacity(0.125 * (n % 8) as f32),
        _ => s.bg(rgb(PRECEDENCE_COLORS[(n % 8) as usize])),
    }
}

/// `s` with `property` at `n` plus `value`, bound to it.
fn precedence_bound<S: crate::element::Styled>(
    s: S,
    property: u8,
    n: u32,
    value: Signal<u32>,
) -> S {
    match property {
        0 => s.h(move || px(10.0 + ((n + value.get()) % 8) as f32)),
        1 => s.opacity(move || 0.125 * ((n + value.get()) % 8) as f32),
        _ => s.bg(move || rgb(PRECEDENCE_COLORS[((n + value.get()) % 8) as usize])),
    }
}

/// The class string of `classes`.
fn precedence_classes(classes: &[(u8, u8, u32)]) -> String {
    let classes = classes.iter().map(|&(variant, property, n)| {
        let n = (n % 8) as usize;
        let utility = match property {
            0 => format!("h-[{}px]", 10 + n),
            1 => format!("opacity-[{}]", 0.125 * n as f32),
            _ => format!("bg-[#{:06x}]", PRECEDENCE_COLORS[n]),
        };
        let prefix = ["", "hover:", "group-hover:", "dark:", ""][variant as usize];
        let important = if variant == 4 { "!" } else { "" };
        format!("{prefix}{utility}{important}")
    });
    classes.collect::<Vec<_>>().join(" ")
}

/// Whether a part has its classes at the value `v` of its second signal.
fn precedence_classes_on(when: u8, v: u32) -> bool {
    match when {
        0 => true,
        1 => v & 1 == 1,
        _ => false,
    }
}

/// Parts of random declarations, part styles and classes in a group.
#[component]
fn PrecedenceParts() -> impl IntoElement {
    use crate::element::{Style, StyleRefinement};
    let parts = PRECEDENCE.with(|p| p.borrow().clone());
    let mut group = view().app_class(Some(SharedString::from("group")));
    let mut signals = Vec::new();
    for part in parts {
        let (value, classes_at) = (signal(0u32), signal(0u32));
        signals.push((value, classes_at));
        let mut element = view().w(px(5.0));
        for &Given { from, property, n } in &part.given {
            let s = StyleRefinement::default;
            element = match from {
                0 => precedence_set(element, property, n),
                1 => precedence_bound(element, property, n, value),
                2 => element.hover(move |s| precedence_set(s, property, n)),
                3 => element.group_hover(move |s| precedence_set(s, property, n)),
                4 => element.inline_style(Style::from(precedence_set(s(), property, n))),
                5 => element.inline_style(move || {
                    Style::from(precedence_set(s(), property, n + value.get()))
                }),
                6 => element.inline_style(Style::from(StyleRefinement::hovered(move |s| {
                    precedence_set(s, property, n)
                }))),
                _ => element.inline_style(Style::from(
                    s().group_hover(move |s| precedence_set(s, property, n)),
                )),
            };
        }
        let (classes, when) = (
            SharedString::from(precedence_classes(&part.classes)),
            part.classes_when,
        );
        let classes =
            move || precedence_classes_on(when, classes_at.get()).then(|| classes.clone());
        group = group.child(element.app_class(classes));
    }
    PRECEDENCE_SIGNALS.with(|s| *s.borrow_mut() = signals);
    group
}

/// What `part` draws of `property`, told from the order of precedence
/// alone: a variant over none (`group-hover:`, `hover:`, `dark:` in turn,
/// `!` over all), and in each, the element's own, its classes, its part
/// style; static, then bound; the later over the earlier. `v` is the
/// values of its signals.
fn precedence_winner(
    part: &PrecedencePart,
    property: u8,
    v: [u32; 2],
    hover: bool,
    group: bool,
    dark: bool,
) -> Option<u32> {
    let mut best: Option<((u8, u8, u8, usize), u32)> = None;
    let mut take = |rank, n| {
        if best.is_none_or(|(r, _)| rank >= r) {
            best = Some((rank, n));
        }
    };
    let given = part.given.iter().enumerate();
    for (i, g) in given.filter(|(_, g)| g.property == property) {
        let bound = matches!(g.from, 1 | 5);
        let n = if bound { g.n + v[0] } else { g.n };
        match g.from {
            0 | 1 => take((0, 0, u8::from(bound), i), n),
            4 | 5 => take((0, 2, u8::from(bound), i), n),
            3 if group => take((1, 0, 0, i), n),
            7 if group => take((1, 2, 0, i), n),
            2 if hover => take((2, 0, 0, i), n),
            6 if hover => take((2, 2, 0, i), n),
            _ => {}
        }
    }
    if precedence_classes_on(part.classes_when, v[1]) {
        let classes = part.classes.iter().enumerate();
        for (i, &(variant, _, n)) in classes.filter(|(_, c)| c.1 == property) {
            match variant {
                0 => take((0, 1, 0, i), n),
                2 if group => take((1, 1, 0, i), n),
                1 if hover => take((2, 1, 0, i), n),
                3 if dark => take((3, 1, 0, i), n),
                4 => take((9, 0, 0, i), n),
                _ => {}
            }
        }
    }
    best.map(|(_, n)| n % 8)
}

/// What each part draws is what the order of precedence gives, through
/// hover, a group's hover, bound values and classes coming and going: not
/// only what a fresh mount draws.
#[test]
fn bound_and_part_styles_draw_what_the_order_of_precedence_gives() {
    use crate::tailwind::state::HOVERED;
    let mut checked = 0;
    for seed in 0..200u64 {
        let mut random = (seed + 77).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut below = move |n: u32| {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            ((random >> 20) % u64::from(n)) as u32
        };
        let parts: Vec<PrecedencePart> = (0..6)
            .map(|_| PrecedencePart {
                given: (0..1 + below(6))
                    .map(|_| Given {
                        from: below(8) as u8,
                        property: below(3) as u8,
                        n: below(8),
                    })
                    .collect(),
                // One class of a property and variant: two would go by
                // Tailwind's own order.
                classes: {
                    let mut classes = Vec::new();
                    for v in 0..5u8 {
                        for p in 0..3u8 {
                            if below(5) == 0 {
                                classes.push((v, p, below(8)));
                            }
                        }
                    }
                    classes
                },
                classes_when: below(3) as u8,
            })
            .collect();
        PRECEDENCE.with(|p| *p.borrow_mut() = parts.clone());
        let dark = seed % 3 == 0;
        let (mut c, top) = mount_in::<PrecedenceParts>(dark);
        let signals = PRECEDENCE_SIGNALS.with(|s| s.borrow().clone());
        let kids = c.nodes[top as usize].children.to_vec();
        let (mut at, mut hover, mut group) = (vec![[0u32; 2]; 6], [false; 6], false);
        for step in 0..14 {
            if step > 0 {
                match below(5) {
                    0 => {
                        let i = below(6) as usize;
                        hover[i] = !hover[i];
                    }
                    1 => group = !group,
                    _ => {
                        let _entered = c.components.runtime.enter();
                        for (i, (value, classes_at)) in signals.iter().enumerate() {
                            if below(2) == 0 {
                                at[i][0] += 1 + below(3);
                                value.set(at[i][0]);
                            }
                            if below(4) == 0 {
                                at[i][1] += 1;
                                classes_at.set(at[i][1]);
                            }
                        }
                    }
                }
                // The states again after the commit, as a platform tells
                // them once a view tracks them.
                for _ in 0..2 {
                    for (i, &k) in kids.iter().enumerate() {
                        let states = if hover[i] { HOVERED } else { 0 };
                        c.set_states(c.nodes[k as usize].id, states);
                    }
                    let states = if group { HOVERED } else { 0 };
                    c.set_states(c.nodes[top as usize].id, states);
                    let _ = c.commit();
                }
            }
            for (i, part) in parts.iter().enumerate() {
                let node = &c.nodes[kids[i] as usize];
                for property in 0..3u8 {
                    let want = precedence_winner(part, property, at[i], hover[i], group, dark);
                    let drawn = match property {
                        0 => node.frame.size.height.0 == want.map_or(0.0, |w| 10.0 + w as f32),
                        1 => node.view_style.opacity == want.map_or(1.0, |w| 0.125 * w as f32),
                        _ => {
                            let color = want.map_or(Color::TRANSPARENT, |w| {
                                Color::from(rgb(PRECEDENCE_COLORS[w as usize]))
                            });
                            node.view_style.background_color == color
                        }
                    };
                    assert!(
                        drawn,
                        "seed {seed}, step {step}, part {i}, property {property}: want {want:?}, \
                         at {:?}, hover {}, group {group}, dark {dark}: {part:?}",
                        at[i], hover[i]
                    );
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 200 * 14 * 6 * 3);
}
