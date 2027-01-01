use super::*;

#[test]
fn pan_permission_filters_native_values_and_events_without_losing_them() {
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::PanValues(None, Some(7)),
            },
            Op::Listen {
                id: 2,
                event: EventKind::PanEnd,
                enabled: true,
            },
            Op::Listen {
                id: 2,
                event: EventKind::Press,
                enabled: true,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::PanEnabled(false),
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Events { id: 2, events } if events.contains(EventKind::Press) && !events.contains(EventKind::PanEnd)
    )));
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Gestures { id: 2, values } if values.pan_y.is_none()
    )));
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 2,
            prop: Prop::PanEnabled(true),
        }],
    );
    let batch = c.commit().unwrap();
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Events { id: 2, events } if events.contains(EventKind::PanEnd) && events.contains(EventKind::Press)
    )));
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Gestures { id: 2, values } if values.pan_y == Some(7)
    )));
}

#[test]
fn a_pan_is_reported_from_its_start_to_its_end_whoever_listens() {
    let mut c = core();
    let mut ops = Vec::new();
    for id in 2..5 {
        let tag = Tag::View;
        ops.push(Op::Create { id, tag });
        ops.push(Op::Insert {
            parent: ROOT_ID,
            child: id,
            before: None,
        });
    }
    // One listens to the end, one only has a value that follows it.
    let (event, enabled) = (EventKind::PanEnd, true);
    ops.push(Op::Listen {
        id: 2,
        event,
        enabled,
    });
    let prop = Prop::PanValues(Some(7), None);
    ops.push(Op::SetProp { id: 3, prop });
    apply(&mut c, ops);
    let batch = c.commit().unwrap();
    let reported: Vec<NodeId> = batch
        .items
        .iter()
        .filter_map(|item| match item {
            MountItem::Events { id, events } => Some((*id, *events)),
            _ => None,
        })
        .filter(|(_, e)| e.contains(EventKind::PanStart) && e.contains(EventKind::PanEnd))
        .map(|(id, _)| id)
        .collect();
    assert_eq!(reported, [2, 3]);
}

#[test]
fn native_components_get_their_name_props_and_size() {
    let mut c = core();
    let prop = |name: &str, value: Option<crate::JsonValue>| Op::SetProp {
        id: 2,
        prop: Prop::ComponentProp(name.into(), value),
    };
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::Native,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Component("com.example.map".into()),
            },
            prop("zoom", Some(serde_json::json!(3))),
            prop("center", Some(serde_json::json!({ "lat": 1.5, "lng": 2 }))),
            style_op(2, &[("alignSelf", StyleValue::Str("flex-start"))]),
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    let at = |pred: &dyn Fn(&MountItem) -> bool| batch.items.iter().position(pred);
    let create = at(&|i| {
        matches!(
            i,
            MountItem::Create {
                id: 2,
                kind: ViewKind::Native
            }
        )
    })
    .unwrap();
    let component =
        at(&|i| matches!(i, MountItem::Component { id: 2, name } if &**name == "com.example.map"))
            .unwrap();
    let props = batch
        .items
        .iter()
        .position(|i| matches!(i, MountItem::ComponentProps { id: 2, .. }))
        .unwrap();
    assert!(create < component && component < props);
    let MountItem::ComponentProps { props: all, .. } = &batch.items[props] else {
        unreachable!()
    };
    assert_eq!(all.len(), 2);
    assert!(all.contains(&(
        "center".into(),
        Some(serde_json::json!({ "lat": 1.5, "lng": 2 }))
    )));
    // No size of its own yet.
    assert_eq!(
        frame_of(&batch, 2).map(|f| (f.size.width.0, f.size.height.0)),
        Some((0.0, 0.0))
    );

    // Only what changed; removals as `None`.
    apply(
        &mut c,
        vec![
            prop("zoom", Some(serde_json::json!(4))),
            prop("center", None),
        ],
    );
    let batch = c.commit().unwrap();
    let changed: Vec<_> = batch
        .items
        .iter()
        .filter_map(|i| match i {
            MountItem::ComponentProps { id: 2, props } => Some(props.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        changed,
        [vec![
            ("zoom".into(), Some(serde_json::json!(4))),
            ("center".into(), None)
        ]]
    );

    // The size it reports lays it out.
    c.set_component_size(2, size_pt(120.0, 40.0));
    let batch = c.commit().unwrap();
    assert_eq!(
        frame_of(&batch, 2).map(|f| (f.size.width.0, f.size.height.0)),
        Some((120.0, 40.0))
    );
}

#[test]
fn a_native_component_gets_its_accent_color_as_a_prop() {
    // `accentColor` (or `accent-*`) on a native component reaches it as its
    // `accentColor` prop, `#RRGGBBAA`; a style it no longer has removes it.
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::Native,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Component("com.example.switch".into()),
            },
            style_op(2, &[("accentColor", StyleValue::Str("#34c759"))]),
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    let accent = |c: &mut Core<FakeEngine>| {
        let batch = c.commit().unwrap();
        batch
            .items
            .iter()
            .filter_map(|i| match i {
                MountItem::ComponentProps { id: 2, props } => {
                    props.iter().find(|(k, _)| &**k == "accentColor").cloned()
                }
                _ => None,
            })
            .map(|(_, v)| v)
            .collect::<Vec<_>>()
    };
    assert_eq!(accent(&mut c), [Some(serde_json::json!("#34C759FF"))]);
    // The class, once the style no longer sets it.
    c.apply(class_op(2, "accent-[#ff0000]")).unwrap();
    c.apply(style_op(2, &[])).unwrap();
    assert_eq!(accent(&mut c), [Some(serde_json::json!("#FF0000FF"))]);
    // Unchanged: not sent again.
    c.apply(style_op(2, &[("opacity", StyleValue::Number(0.5))]))
        .unwrap();
    assert_eq!(accent(&mut c), Vec::<Option<serde_json::Value>>::new());
    c.apply(class_op(2, "")).unwrap();
    assert_eq!(accent(&mut c), [None]);
}

#[test]
fn z_index_orders_native_views() {
    let mut c = core();
    let z = |v: f32| style(&[("zIndex", StyleValue::Number(v))]);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::Create {
                id: 3,
                tag: Tag::View,
            },
            Op::Create {
                id: 4,
                tag: Tag::View,
            },
            Op::SetStyle {
                id: 2,
                style: z(5.0),
                patch: StylePatch::default(),
            },
            Op::Insert {
                parent: 1,
                child: 2,
                before: None,
            },
            Op::Insert {
                parent: 1,
                child: 3,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    // 3 (z 0) goes below 2 (z 5) although it comes later in the tree.
    assert_eq!(insert_items(&batch), vec![(1, 2, None), (1, 3, Some(2))]);
    // Raising 3 above 2 moves it to the top.
    apply(
        &mut c,
        vec![Op::SetStyle {
            id: 3,
            style: z(9.0),
            patch: StylePatch::default(),
        }],
    );
    let batch = c.commit().unwrap();
    assert_eq!(insert_items(&batch), vec![(1, 3, None)]);
    // A new child with the default z index goes below both.
    apply(
        &mut c,
        vec![Op::Insert {
            parent: 1,
            child: 4,
            before: None,
        }],
    );
    let batch = c.commit().unwrap();
    assert_eq!(insert_items(&batch), vec![(1, 4, Some(2))]);
}

/// `nativeID` names any view for the embedding app (a scroll view it
/// watches, `watchScroll`): it reaches the platforms apart from `testID`.
#[test]
fn native_id_reaches_the_platform() {
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::Scroll,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::NativeId(Some("page".into())),
            },
            Op::Insert {
                parent: 1,
                child: 2,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert!(batch.items.iter().any(|i| matches!(i, MountItem::ViewProps { id: 2, props } if props.native_id.as_deref() == Some("page") && props.test_id.is_none())));
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 2,
            prop: Prop::NativeId(None),
        }],
    );
    let batch = c.commit().unwrap();
    assert!(
        batch.items.iter().any(
            |i| matches!(i, MountItem::ViewProps { id: 2, props } if props.native_id.is_none())
        )
    );
}

#[test]
fn a_page_outside_a_stack_warns_and_one_in_a_stack_does_not() {
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::Stack,
            },
            Op::Create {
                id: 3,
                tag: Tag::Screen,
            },
            Op::Insert {
                parent: 2,
                child: 3,
                before: None,
            },
            Op::Insert {
                parent: 1,
                child: 2,
                before: None,
            },
        ],
    );
    assert!(c.denied.is_empty(), "{:?}", c.denied);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 4,
                tag: Tag::View,
            },
            Op::Create {
                id: 5,
                tag: Tag::Screen,
            },
            Op::Insert {
                parent: 4,
                child: 5,
                before: None,
            },
            Op::Insert {
                parent: 1,
                child: 4,
                before: None,
            },
        ],
    );
    assert!(
        c.denied
            .iter()
            .any(|m| m.contains("`NavPage` (node 5) is rendered outside a `NavStack`")),
        "{:?}",
        c.denied
    );
}

#[test]
fn screens_fill_their_stack_below_the_header() {
    let mut c = core();
    c.set_safe_area(crate::EdgeInsets {
        top: px(20.0),
        ..Default::default()
    });
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::Stack,
            },
            style_op(2, &[("flex", StyleValue::Number(1.0))]),
            Op::Create {
                id: 3,
                tag: Tag::Screen,
            },
            Op::Create {
                id: 4,
                tag: Tag::View,
            },
            style_op(4, &[("flex", StyleValue::Number(1.0))]),
            Op::Insert {
                parent: 3,
                child: 4,
                before: None,
            },
            Op::Insert {
                parent: 2,
                child: 3,
                before: None,
            },
            Op::Insert {
                parent: 1,
                child: 2,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    // The screen fills the stack; its content starts below the status bar
    // and the 44pt bar.
    assert_eq!(frame_of(&batch, 3), Some(rect(0.0, 0.0, 320.0, 480.0)));
    assert_eq!(frame_of(&batch, 4), Some(rect(0.0, 64.0, 320.0, 416.0)));
    assert!(batch.items.iter().any(
        |i| matches!(i, MountItem::ScreenConfig { id: 3, config } if config.header_height == px(64.0))
    ));
    // The header the platform measured replaces the estimate (Catalyst
    // can show its bar in the window's title bar).
    c.set_screen_header(3, Some(px(52.0)));
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 4), Some(rect(0.0, 52.0, 320.0, 428.0)));
    assert!(batch.items.iter().any(
        |i| matches!(i, MountItem::ScreenConfig { id: 3, config } if config.header_height == px(52.0))
    ));
    // Without a header, the content starts at the top.
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 3,
            prop: Prop::Screen(crate::ScreenProp::HeaderVisible(false)),
        }],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 4), Some(rect(0.0, 0.0, 320.0, 480.0)));
}

/// The header height the platform got for screen `id` in `batch`.
fn header_height(batch: &MountBatch, id: NodeId) -> Option<Points> {
    batch.items.iter().rev().find_map(|i| match i {
        MountItem::ScreenConfig { id: screen, config } if *screen == id => {
            Some(config.header_height)
        }
        _ => None,
    })
}

/// A 20pt status bar, and `nodes` (their tags and parents) in the root view
/// in that order, each but the screens filling what it is in.
fn under_a_status_bar(nodes: &[(NodeId, Tag, NodeId)]) -> Core<FakeEngine> {
    let mut c = core();
    c.set_safe_area(crate::EdgeInsets {
        top: px(20.0),
        ..Default::default()
    });
    let mut ops = Vec::new();
    for &(id, tag, parent) in nodes {
        ops.push(Op::Create { id, tag });
        if tag != Tag::Screen {
            ops.push(style_op(id, &[("flex", StyleValue::Number(1.0))]));
        }
        ops.push(Op::Insert {
            parent,
            child: id,
            before: None,
        });
    }
    apply(&mut c, ops);
    c
}

/// A page (3) whose content (4) holds a stack of its own (5): its page (6)
/// and that one's content (7).
fn stack_in_a_page() -> Core<FakeEngine> {
    under_a_status_bar(&[
        (2, Tag::Stack, ROOT_ID),
        (3, Tag::Screen, 2),
        (4, Tag::View, 3),
        (5, Tag::Stack, 4),
        (6, Tag::Screen, 5),
        (7, Tag::View, 6),
    ])
}

fn set_screen(c: &mut Core<FakeEngine>, id: NodeId, prop: crate::ScreenProp) {
    apply(
        c,
        vec![Op::SetProp {
            id,
            prop: Prop::Screen(prop),
        }],
    );
}

/// The headers of a stack inside a page (a column beside the main content)
/// make room for what covers the page's top there: the status bar, where the
/// page shows no header, and a header the page's content is under.
#[test]
fn a_stack_in_a_page_keeps_its_headers_clear_of_what_covers_the_page() {
    use crate::ScreenProp::{HeaderTransparent, HeaderVisible};
    let mut c = stack_in_a_page();
    // Below the page's own bar nothing covers the inner one.
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 4), Some(rect(0.0, 64.0, 320.0, 416.0)));
    assert_eq!(frame_of(&batch, 7), Some(rect(0.0, 44.0, 320.0, 372.0)));
    assert_eq!(header_height(&batch, 6), Some(px(44.0)));
    // Without one, the status bar does.
    set_screen(&mut c, 3, HeaderVisible(false));
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 4), Some(rect(0.0, 0.0, 320.0, 480.0)));
    assert_eq!(frame_of(&batch, 7), Some(rect(0.0, 64.0, 320.0, 416.0)));
    assert_eq!(header_height(&batch, 6), Some(px(64.0)));
    // Under a bar that shows the content behind it, the inner one starts
    // where that ends.
    set_screen(&mut c, 3, HeaderVisible(true));
    set_screen(&mut c, 3, HeaderTransparent(true));
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 7), Some(rect(0.0, 108.0, 320.0, 372.0)));
    assert_eq!(header_height(&batch, 6), Some(px(108.0)));
    // An opaque bar covers what is out of the page's flow.
    set_screen(&mut c, 3, HeaderTransparent(false));
    let top = [
        ("position", StyleValue::Str("absolute")),
        ("top", StyleValue::Number(10.0)),
        ("height", StyleValue::Number(300.0)),
    ];
    apply(&mut c, vec![style_op(4, &top)]);
    let batch = c.commit().unwrap();
    assert_eq!(header_height(&batch, 6), Some(px(98.0)));
}

/// How far the status bar reaches into a stack goes by all that is above it:
/// in its page, and above the stack its page is in.
#[test]
fn a_header_in_a_page_counts_what_is_above_the_stacks_around_it() {
    for (outer, inner, header) in [(8.0, 4.0, 52.0), (30.0, 0.0, 44.0), (0.0, 30.0, 44.0)] {
        let mut c = stack_in_a_page();
        set_screen(&mut c, 3, crate::ScreenProp::HeaderVisible(false));
        let down = |id, top| {
            style_op(
                id,
                &[
                    ("flex", StyleValue::Number(1.0)),
                    ("marginTop", StyleValue::Number(top)),
                ],
            )
        };
        apply(&mut c, vec![down(2, outer), down(5, inner)]);
        let batch = c.commit().unwrap();
        assert_eq!(
            header_height(&batch, 6),
            Some(px(header)),
            "{outer} and {inner} above"
        );
    }
}

/// A new view `id` in `content`, `height` tall, above `before`.
fn strip(id: NodeId, height: f32, content: NodeId, before: NodeId) -> Vec<Op> {
    vec![
        Op::Create { id, tag: Tag::View },
        style_op(id, &[("height", StyleValue::Number(height))]),
        Op::Insert {
            parent: content,
            child: id,
            before: Some(before),
        },
    ]
}

/// Puts a strip above `stack` in `content` and takes it away: the header of
/// its `page` reaches as far up as the status bar comes down to it in the
/// same layout. `content`'s size does not depend on what is in it, and the
/// row it starts with keeps its baseline, so it is laid out alone.
fn follows_its_stack(mut c: Core<FakeEngine>, content: NodeId, stack: NodeId, page: NodeId) {
    let row = |id, height| strip(id, height, content, stack);
    apply(&mut c, row(8, 4.0));
    let batch = c.commit().unwrap();
    assert_eq!(header_height(&batch, page), Some(px(60.0)));
    for (strip, header) in [(10.0, 50.0), (30.0, 44.0)] {
        apply(&mut c, row(9, strip));
        let batch = c.commit().unwrap();
        assert_eq!(header_height(&batch, page), Some(px(header)));
        let gone = Op::Remove {
            parent: content,
            child: 9,
        };
        apply(&mut c, vec![gone, Op::Release { id: 9 }]);
        let batch = c.commit().unwrap();
        assert_eq!(header_height(&batch, page), Some(px(60.0)));
    }
}

#[test]
fn a_header_follows_its_stack_down_from_the_status_bar() {
    let c = under_a_status_bar(&[
        (2, Tag::View, ROOT_ID),
        (3, Tag::Stack, 2),
        (4, Tag::Screen, 3),
    ]);
    follows_its_stack(c, 2, 3, 4);
}

#[test]
fn a_header_in_a_page_follows_its_stack_down_from_the_status_bar() {
    let mut c = stack_in_a_page();
    set_screen(&mut c, 3, crate::ScreenProp::HeaderVisible(false));
    follows_its_stack(c, 4, 5, 6);
}

/// What is laid out alone in a page is laid out again with the page: its
/// views get the frames of the last layout only.
#[test]
fn a_page_whose_header_and_content_change_together_sends_each_frame_once() {
    let mut c = stack_in_a_page();
    set_screen(&mut c, 3, crate::ScreenProp::HeaderVisible(false));
    apply(&mut c, strip(8, 4.0, 4, 5));
    c.commit();
    apply(&mut c, strip(9, 10.0, 4, 5));
    set_screen(&mut c, 3, crate::ScreenProp::HeaderVisible(true));
    let batch = c.commit().unwrap();
    let frames = |id| {
        let of = |i: &MountItem| matches!(i, MountItem::Frame { id: view, .. } if *view == id);
        batch.items.iter().filter(|i| of(i)).count()
    };
    assert_eq!(frame_of(&batch, 5), Some(rect(0.0, 14.0, 320.0, 402.0)));
    assert_eq!([4, 5, 6, 7, 9].map(frames), [1; 5]);
    assert_eq!(header_height(&batch, 6), Some(px(44.0)));
}

/// A page fills its stack: a margin of its own moves nothing.
#[test]
fn a_header_in_a_page_does_not_count_the_pages_margin() {
    let mut c = stack_in_a_page();
    set_screen(&mut c, 3, crate::ScreenProp::HeaderVisible(false));
    apply(
        &mut c,
        vec![style_op(3, &[("marginTop", StyleValue::Number(20.0))])],
    );
    let batch = c.commit().unwrap();
    assert_eq!(header_height(&batch, 6), Some(px(64.0)));
}

/// A page is as large as its stack on the screen, and its header reaches up
/// from the pixel the stack starts on, where its edges are between two.
#[test]
fn a_page_takes_the_pixels_of_its_stack() {
    for ratio in [1.0, 1.5, 2.625] {
        for (top, height) in [(0.0, 100.3), (3.3, 100.3), (4.5, 99.5), (-2.7, 90.2)] {
            let mut c = under_a_status_bar(&[(2, Tag::Stack, ROOT_ID), (3, Tag::Screen, 2)]);
            at_ratio(&mut c, ratio);
            let place = [
                ("marginTop", top),
                ("height", height),
                ("marginLeft", top),
                ("width", height),
            ];
            let place = place.map(|(key, value)| (key, StyleValue::Number(value)));
            apply(&mut c, vec![style_op(2, &place)]);
            let batch = c.commit().unwrap();
            let stack = frame_of(&batch, 2).unwrap();
            let page = frame_of(&batch, 3).unwrap();
            assert_eq!(page.size, stack.size, "{top}, {height} at {ratio}");
            let covered = (20.0 - stack.origin.y.0).max(0.0);
            assert_eq!(
                header_height(&batch, 3),
                Some(px(44.0 + covered)),
                "{top}, {height} at {ratio}"
            );
        }
    }
}

/// A stack in a list's row, 40pt down in the window: the status bar does not
/// reach it.
#[test]
fn a_header_in_a_list_counts_what_is_above_the_list() {
    let mut c = under_a_status_bar(&[(2, Tag::View, ROOT_ID)]);
    let height = |id, h| style_op(id, &[("height", StyleValue::Number(h))]);
    let insert = |parent, child| Op::Insert {
        parent,
        child,
        before: None,
    };
    let list = |prop| Op::SetProp { id: 4, prop };
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 3,
                tag: Tag::View,
            },
            height(3, 40.0),
            insert(2, 3),
            Op::Create {
                id: 4,
                tag: Tag::List,
            },
            style_op(4, &[("flex", StyleValue::Number(1.0))]),
            list(Prop::EstimatedItemSize(px(200.0))),
            list(Prop::Count(1)),
            insert(2, 4),
        ],
    );
    c.commit();
    let mut binds = Vec::new();
    c.take_list_binds(&mut binds);
    let (slot, index) = binds[0].binds[0];
    let cell = |prop| Op::SetProp { id: 5, prop };
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 5,
                tag: Tag::Cell,
            },
            cell(Prop::Slot(CellSlot::Item(slot))),
            insert(4, 5),
            cell(Prop::CellIndex(index)),
            Op::Create {
                id: 6,
                tag: Tag::Stack,
            },
            height(6, 200.0),
            insert(5, 6),
            Op::Create {
                id: 7,
                tag: Tag::Screen,
            },
            insert(6, 7),
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(header_height(&batch, 7), Some(px(44.0)));
    // And once its row is placed.
    c.set_safe_area(crate::EdgeInsets {
        top: px(50.0),
        ..Default::default()
    });
    let batch = c.commit().unwrap();
    assert_eq!(header_height(&batch, 7), Some(px(54.0)));
}

/// Only UIKit draws a large title, and its scroll views inset themselves
/// under it: on iOS the content starts at the top. Android has no large
/// title, so its content stays below the opaque bar, as without one.
#[test]
fn a_large_title_lays_content_under_the_header_only_on_ios() {
    for (os, top) in [
        (crate::platform::Os::Ios, 0.0),
        (crate::platform::Os::Android, 64.0),
    ] {
        let mut c = core();
        c.set_environment(crate::element::Environment {
            os,
            ..Default::default()
        });
        c.set_safe_area(crate::EdgeInsets {
            top: px(20.0),
            ..Default::default()
        });
        apply(
            &mut c,
            vec![
                Op::Create {
                    id: 2,
                    tag: Tag::Stack,
                },
                style_op(2, &[("flex", StyleValue::Number(1.0))]),
                Op::Create {
                    id: 3,
                    tag: Tag::Screen,
                },
                Op::SetProp {
                    id: 3,
                    prop: Prop::Screen(crate::ScreenProp::HeaderLargeTitle(true)),
                },
                Op::Create {
                    id: 4,
                    tag: Tag::View,
                },
                style_op(4, &[("flex", StyleValue::Number(1.0))]),
                Op::Insert {
                    parent: 3,
                    child: 4,
                    before: None,
                },
                Op::Insert {
                    parent: 2,
                    child: 3,
                    before: None,
                },
                Op::Insert {
                    parent: 1,
                    child: 2,
                    before: None,
                },
            ],
        );
        let batch = c.commit().unwrap();
        assert_eq!(
            frame_of(&batch, 4),
            Some(rect(0.0, top, 320.0, 480.0 - top)),
            "{os:?}"
        );
        // A header the platform measured counts on Android as without a
        // large title.
        c.set_screen_header(3, Some(px(60.0)));
        let frame = c.commit().and_then(|batch| frame_of(&batch, 4));
        if top == 0.0 {
            assert_eq!(frame, None, "{os:?}");
        } else {
            assert_eq!(frame, Some(rect(0.0, 60.0, 320.0, 420.0)), "{os:?}");
        }
    }
}

/// With a native header, a title view is as wide as its content, at most
/// the room the bar leaves between its items: a long one-line title shrinks
/// instead of running under the trailing item (#1895), a short one keeps
/// its width.
#[test]
fn a_native_title_view_fits_between_the_header_items() {
    let insert = |parent, child| Op::Insert {
        parent,
        child,
        before: None,
    };
    let build = |title: &str| {
        let mut c = core();
        let mut ops = vec![
            Op::Create {
                id: 2,
                tag: Tag::Stack,
            },
            style_op(2, &[("flex", StyleValue::Number(1.0))]),
            Op::Create {
                id: 3,
                tag: Tag::Screen,
            },
            // The title view: a clamped text, then a button.
            Op::Create {
                id: 4,
                tag: Tag::HeaderItem,
            },
            Op::SetProp {
                id: 4,
                prop: Prop::HeaderSlot(crate::HeaderSlot::Title),
            },
            Op::Create {
                id: 6,
                tag: Tag::View,
            },
            style_op(6, &[("flexDirection", StyleValue::Str("row"))]),
            Op::Create {
                id: 10,
                tag: Tag::View,
            },
            style_op(
                10,
                &[
                    ("flex", StyleValue::Number(1.0)),
                    ("minWidth", StyleValue::Number(0.0)),
                ],
            ),
            Op::Create {
                id: 12,
                tag: Tag::Text,
            },
            style_op(12, &[("numberOfLines", StyleValue::Number(1.0))]),
            Op::CreateText {
                id: 13,
                text: title.to_string(),
            },
            Op::Create {
                id: 14,
                tag: Tag::View,
            },
            style_op(
                14,
                &[
                    ("width", StyleValue::Number(40.0)),
                    ("height", StyleValue::Number(40.0)),
                    ("flexShrink", StyleValue::Number(0.0)),
                ],
            ),
            // The trailing item, 60 wide.
            Op::Create {
                id: 20,
                tag: Tag::HeaderItem,
            },
            Op::SetProp {
                id: 20,
                prop: Prop::HeaderSlot(crate::HeaderSlot::Right),
            },
            Op::Create {
                id: 22,
                tag: Tag::View,
            },
            style_op(
                22,
                &[
                    ("width", StyleValue::Number(60.0)),
                    ("height", StyleValue::Number(40.0)),
                ],
            ),
        ];
        ops.extend([
            insert(12, 13),
            insert(10, 12),
            insert(6, 10),
            insert(6, 14),
            insert(4, 6),
            insert(20, 22),
            insert(3, 4),
            insert(3, 20),
            insert(2, 3),
            insert(ROOT_ID, 2),
        ]);
        apply(&mut c, ops);
        let mut frames = std::collections::HashMap::new();
        let batch = c.commit().unwrap();
        for item in &batch.items {
            if let MountItem::Frame { id, frame } = item {
                frames.insert(*id, *frame);
            }
        }
        frames
    };
    // 320 wide: the room is 320 - 2 * 16 (insets) - (60 + 16) (the item).
    let frames = build(&"a title far too long to fit on one line of the header".repeat(2));
    assert_eq!(frames[&4].size.width, px(212.0));
    let button = frames[&14];
    assert_eq!(
        button.origin.x + button.size.width,
        px(212.0),
        "the button in the title"
    );
    let frames = build("Hi");
    assert!(
        frames[&4].size.width < px(100.0),
        "a short title keeps its width"
    );
}

#[test]
fn a_screen_keeps_the_bottom_bar_unless_it_says_otherwise() {
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::Stack,
            },
            style_op(2, &[("flex", StyleValue::Number(1.0))]),
            Op::Create {
                id: 3,
                tag: Tag::Screen,
            },
            Op::Insert {
                parent: 2,
                child: 3,
                before: None,
            },
            Op::Insert {
                parent: 1,
                child: 2,
                before: None,
            },
        ],
    );
    // `hidesBottomBarWhenPushed` is off unless the page asks for it: the
    // platform looks the flag up on the screen it shows.
    let batch = c.commit().unwrap();
    assert!(
        batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::ScreenConfig { id: 3, config }
            if !config.hides_bottom_bar_when_pushed))
    );
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 3,
            prop: Prop::Screen(crate::ScreenProp::HidesBottomBarWhenPushed(true)),
        }],
    );
    let batch = c.commit().unwrap();
    assert!(
        batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::ScreenConfig { id: 3, config }
            if config.hides_bottom_bar_when_pushed))
    );
}

/// `windows={{ backdrop }}` decodes its one name, reaches the view
/// style, and clears through the Windows-qualified decode key.
#[test]
fn windows_backdrop_decodes_and_clears() {
    use crate::{
        WindowsBackdrop, WindowsBackdropMaterial,
        js::host::{HostCx, HostProps},
    };
    let decode = |value: HostTestValue<'_>| {
        let mut cx = HostCx::for_element(Tag::View);
        <Prop as HostProps>::decode("windows.backdrop", &value, &mut cx)
            .expect("a Windows backdrop prop")
            .expect("a value")
    };
    let backdrop = WindowsBackdrop {
        material: WindowsBackdropMaterial::Blur,
    };
    let prop = decode(HostTestValue::object([(
        "material",
        HostTestValue::String("blur"),
    )]));
    assert_eq!(prop, Prop::WindowsBackdrop(Some(backdrop)));
    for value in [
        HostTestValue::String("blur"),
        HostTestValue::Number(1.0),
        HostTestValue::object([]),
        HostTestValue::object([("material", HostTestValue::String("mica"))]),
        HostTestValue::object([("material", HostTestValue::Number(1.0))]),
        HostTestValue::object([("blending", HostTestValue::String("behindWindow"))]),
        HostTestValue::Null,
    ] {
        assert_eq!(decode(value), Prop::WindowsBackdrop(None));
    }

    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: prop.clone(),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    assert_eq!(
        view_style_of(&c.commit().unwrap(), 2)
            .unwrap()
            .windows_backdrop,
        Some(backdrop)
    );
    c.apply(Op::SetProp {
        id: 2,
        prop: <Prop as HostProps>::reset(&prop).unwrap(),
    })
    .unwrap();
    assert_eq!(
        view_style_of(&c.commit().unwrap(), 2)
            .unwrap()
            .windows_backdrop,
        None
    );
}

#[test]
fn rust_windows_backdrop_reaches_the_view_style() {
    use crate::{WindowsBackdrop, element::Root, prelude::*};

    #[component]
    fn BackdropView() -> impl IntoElement {
        view().windows_backdrop(WindowsBackdrop::default())
    }

    let mut c = core();
    c.mount_root(&Root::new::<BackdropView>(|| ()));
    let backdrops = c
        .commit()
        .unwrap()
        .items
        .into_iter()
        .filter_map(|item| match item {
            MountItem::ViewStyle { style, .. } => style.windows_backdrop,
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(backdrops, [WindowsBackdrop::default()]);
}

#[test]
fn platform_variants_restyle_when_the_platform_changes() {
    let mut c = core();
    view_with_classes(&mut c, 2, "bg-white ios:bg-black");
    let background = |batch: &MountBatch| view_style_of(batch, 2).map(|s| s.background_color);
    assert_eq!(background(&c.commit().unwrap()), Some(Color(0x0000_00ff)));
    c.set_class_environment(crate::tailwind::ClassEnvironment {
        platform: crate::tailwind::Platform::Other,
        ..Default::default()
    });
    assert_eq!(background(&c.commit().unwrap()), Some(Color(0xffff_ffff)));
}

/// Under the window model the host's root view keeps its size while the
/// app's primary window is resized: width variants follow the window the
/// platform reports, as `windowSize()` does (#3526).
#[test]
fn breakpoints_follow_the_reported_window_not_the_host_root() {
    let mut c = core();
    view_with_classes(&mut c, 2, "p-2 max-[900px]:p-6");
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 3,
                tag: Tag::View,
            },
            style_op(3, &[("height", StyleValue::Number(5.0))]),
            Op::Insert {
                parent: 2,
                child: 3,
                before: None,
            },
        ],
    );
    c.set_viewport(size_pt(1200.0, 800.0));
    let window = |width| crate::element::Environment {
        window: size_pt(width, 600.0),
        ..Default::default()
    };
    c.set_environment(window(1100.0));
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 3).unwrap().origin.x.0, 8.0);
    // The window narrows below 900 while the host root stays 1200 wide.
    c.set_environment(window(760.0));
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 3).unwrap().origin.x.0, 24.0);
    // And widens again.
    c.set_environment(window(1136.0));
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 3).unwrap().origin.x.0, 8.0);
}

#[test]
fn projected_states_are_mounted_only_for_a_platform_that_asks() {
    use crate::tailwind::state;
    let projected = |id, states| Op::SetProp {
        id,
        prop: Prop::ProjectedStates(states),
    };
    let sent = |items: &[MountItem]| {
        items
            .iter()
            .filter_map(|i| match i {
                MountItem::ProjectStates { id, states } => Some((*id, *states)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    // Elsewhere the classes show them and nothing more is sent.
    let mut c = core();
    view_with_classes(&mut c, 2, "focus:opacity-50");
    c.commit();
    apply(&mut c, vec![projected(2, state::FOCUSED)]);
    let items = c.commit().map(|b| b.items).unwrap_or_default();
    assert_eq!(sent(&items), []);

    // A terminal marks a list's highlighted option itself.
    let mut c = core();
    c.set_projected_state_mounting(true);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            projected(2, state::FOCUSED),
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    let items = c.commit().unwrap().items;
    let create = items
        .iter()
        .position(|i| matches!(i, MountItem::Create { id: 2, .. }))
        .unwrap();
    let shown = items
        .iter()
        .position(|i| matches!(i, MountItem::ProjectStates { id: 2, .. }))
        .unwrap();
    assert!(create < shown, "{items:?}");
    assert_eq!(sent(&items), [(2, state::FOCUSED)]);
    apply(&mut c, vec![projected(2, 0)]);
    let items = c.commit().unwrap().items;
    assert_eq!(sent(&items), [(2, 0)]);
    // An unchanged value sends nothing.
    apply(&mut c, vec![projected(2, 0)]);
    let items = c.commit().map(|b| b.items).unwrap_or_default();
    assert_eq!(sent(&items), []);
}

/// In a native app (no base), a relative image or video source loads
/// nothing for an app with capabilities: the platforms read it against the
/// working directory.
#[test]
fn relative_media_sources_load_nothing_in_a_native_app() {
    let mut c = core();
    c.set_access(Arc::new(crate::access::Access {
        declared: crate::access::Capabilities::from_json(
            &serde_json::json!({ "network": { "hosts": ["*"] } }),
        )
        .unwrap(),
        granted: None,
    }));
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::Image,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Source(Some(ImageSource {
                    uri: "img/a.png".into(),
                    size: None,
                    scales: ImageScales::NONE,
                    data: None,
                })),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
            Op::Create {
                id: 4,
                tag: Tag::Video,
            },
            Op::SetProp {
                id: 4,
                prop: Prop::Native(NativeProp::Src(Some("Users/a/clip.mp4".into()))),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 4,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    let image = batch.items.iter().find_map(|i| match i {
        MountItem::Image { id: 2, source, .. } => Some(source.clone()),
        _ => None,
    });
    assert_eq!(image, Some(None));
    let video = batch.items.iter().rev().find_map(|i| match i {
        MountItem::NativeProps {
            id: 4,
            props: crate::NativeProps::Video(p),
        } => Some(p.source.clone()),
        _ => None,
    });
    assert_eq!(video.flatten(), None);
}

/// `desktop={{ windowDrag }}` reaches the platform in the view's props, and
/// clearing it sends them again.
#[test]
fn window_drag_is_a_view_prop() {
    let mut c = core();
    let drag = |value| Op::SetProp {
        id: 2,
        prop: Prop::WindowDrag(value),
    };
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            drag(Some(true)),
            Op::Insert {
                parent: crate::ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert!(batch.items.iter().any(
        |i| matches!(i, MountItem::ViewProps { id: 2, props } if props.window_drag == Some(true))
    ));
    apply(&mut c, vec![drag(None)]);
    let batch = c.commit().unwrap();
    assert!(batch.items.iter().any(
        |i| matches!(i, MountItem::ViewProps { id: 2, props } if props.window_drag.is_none())
    ));
}

#[test]
fn a_platform_places_the_overlays_beyond_a_root_view_and_says_where_they_went() {
    use StyleValue::Number;
    // The same 320 × 480 root and trigger: the trigger's bottom is at 460.
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(420.0))]);
    add(
        &mut c,
        4,
        Tag::View,
        ROOT_ID,
        &[
            ("width", Number(80.0)),
            ("height", Number(40.0)),
            ("marginLeft", Number(120.0)),
        ],
    );
    add(&mut c, 10, Tag::Overlay, 4, &[]);
    add(
        &mut c,
        12,
        Tag::View,
        10,
        &[("width", Number(360.0)), ("height", Number(200.0))],
    );
    apply(
        &mut c,
        vec![
            overlay_prop(
                10,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(4)),
            ),
            overlay_prop(10, crate::OverlayProp::Align(crate::overlay::Align::Start)),
            overlay_prop(10, crate::OverlayProp::Margin(px(8.0))),
            Op::Listen {
                id: 10,
                event: EventKind::Position,
                enabled: true,
            },
        ],
    );
    c.commit().unwrap();
    js_events(&mut c);

    let anchor = |batch: &MountBatch| {
        batch.items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id: 10, props } => {
                Some((props.beyond_root, props.overlay_anchor))
            }
            _ => None,
        })
    };
    let told = |c: &mut Core<FakeEngine>| {
        js_events(c).into_iter().rev().find_map(|e| match e {
            (10, EventKind::Position, payload) => Some(payload),
            _ => None,
        })
    };

    // The platform places them: on the side asked for, from the trigger's
    // start, as if nothing were in the way (past the root's bottom and
    // right edge), told the display's room less the margin.
    c.set_root_overlay_room(ROOT_ID, Some(crate::geometry::size(px(1920.0), px(1080.0))));
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(120.0, 460.0, 360.0, 200.0)));
    let (beyond, placed) = anchor(&batch).unwrap();
    assert!(beyond);
    let placed = placed.unwrap();
    assert_eq!(placed.bounds, rect(120.0, 420.0, 80.0, 40.0));
    assert_eq!(placed.placement, crate::overlay::Placement::Bottom);
    let payload = told(&mut c).unwrap();
    assert!(format!("{payload:?}").contains("1904"));

    // It flipped it above the trigger to keep it on screen: the frame and
    // `onPosition` follow, and the anchor carries the side it went on.
    c.set_overlay_placed(
        10,
        point(px(120.0), px(220.0)),
        crate::overlay::Placement::Top,
        crate::geometry::size(px(360.0), px(200.0)),
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(120.0, 220.0, 360.0, 200.0)));
    assert_eq!(
        anchor(&batch).unwrap().1.unwrap().placement,
        crate::overlay::Placement::Top
    );
    assert!(format!("{:?}", told(&mut c).unwrap()).contains("top"));

    // It had only 150 of its height on screen there (a compositor shrinks
    // such a popup): that is its room beside this trigger, told as
    // `available`, so a list scrolls within it.
    c.set_overlay_placed(
        10,
        point(px(120.0), px(270.0)),
        crate::overlay::Placement::Top,
        crate::geometry::size(px(360.0), px(150.0)),
    );
    c.commit().unwrap();
    let payload = format!("{:?}", told(&mut c).unwrap());
    assert!(payload.contains("150"), "{payload}");
    assert!(payload.contains("1904"), "{payload}");

    // The trigger moved: what it said was for the old one, so the overlay
    // goes on its side of the new one until the platform says again.
    apply(
        &mut c,
        vec![style_op(
            4,
            &[
                ("width", Number(80.0)),
                ("height", Number(40.0)),
                ("marginLeft", Number(40.0)),
            ],
        )],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(40.0, 460.0, 360.0, 200.0)));
    // The room it had beside the old one went with it.
    let payload = format!("{:?}", told(&mut c).unwrap());
    assert!(
        payload.contains("1064") && !payload.contains("150"),
        "{payload}"
    );

    // Back to the root view.
    c.set_root_overlay_room(ROOT_ID, None);
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(8.0, 220.0, 360.0, 200.0)));
    assert_eq!(anchor(&batch).map(|a| a.0), Some(false));
}

#[test]
fn a_page_lists_spare_cells_are_hidden_when_its_rows_change() {
    let mut c = core();
    page(&mut c, 100.0, &[100]);
    c.commit();
    let (mut next_id, mut cells) = (100, Vec::new());
    let mut batches = Vec::new();
    render_binds(&mut c, &mut next_id, &mut cells, 50.0);
    batches.extend(c.commit());
    // Far down the page, then other rows and back to the top, as an app
    // switching what the page shows does.
    c.set_scroll_offset(2, point(px(0.0), px(4000.0)), 0);
    batches.extend(c.commit());
    render_binds(&mut c, &mut next_id, &mut cells, 50.0);
    batches.extend(c.commit());
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 4,
            prop: Prop::Count(20),
        }],
    );
    c.set_scroll_offset(2, point(px(0.0), px(0.0)), 0);
    batches.extend(c.commit());
    render_binds(&mut c, &mut next_id, &mut cells, 50.0);
    batches.extend(c.commit());
    // Every cell without a row is hidden, every cell with one shows.
    let list = c.nodes[c.key(4).unwrap() as usize].list.as_ref().unwrap();
    let mut spare = 0;
    for (slot, &cell) in cells.iter().enumerate() {
        let (mut style, mut props) = (false, false);
        for batch in &batches {
            let (s, p) = hidden_in(batch, cell);
            style = s.unwrap_or(style);
            props = p.unwrap_or(props);
        }
        let unbound = list.slots[slot].index.is_none();
        spare += unbound as u32;
        assert_eq!((style, props), (unbound, unbound), "cell {cell}");
    }
    assert!(spare > 0);
}

#[test]
fn lists_in_one_page_scroll_with_it() {
    let mut c = core();
    // 20 rows (1000) then 100 rows, below no header.
    page(&mut c, 0.0, &[20, 100]);
    c.commit();
    assert_eq!(bound_items(&c, 4), (0..=16).collect::<Vec<_>>());
    // The second starts at 1000, below the viewport and its overscan.
    assert!(bound_items(&c, 5).is_empty());
    let key = c.key(2).unwrap();
    assert_eq!(
        c.nodes[key as usize]
            .scroll
            .as_ref()
            .unwrap()
            .dependents
            .len(),
        2
    );
    // Scrolled 1500: the first list is past, the second 500 into its rows.
    c.set_scroll_offset(2, point(px(0.0), px(1500.0)), 0);
    c.commit();
    assert!(bound_items(&c, 4).is_empty());
    assert_eq!(bound_items(&c, 5), (2..=26).collect::<Vec<_>>());
}

#[test]
fn a_page_list_loads_more_as_its_end_nears() {
    let mut c = core();
    page(&mut c, 1000.0, &[20]);
    c.commit();
    let load_more = |c: &mut Core<FakeEngine>| {
        js_events(c)
            .iter()
            .any(|e| e.0 == 4 && e.1 == EventKind::LoadMore)
    };
    assert!(!load_more(&mut c));
    c.set_scroll_offset(2, point(px(0.0), px(1100.0)), 0);
    c.commit();
    assert!(!load_more(&mut c));
    // Its end 600 below the viewport's end, within a viewport.
    c.set_scroll_offset(2, point(px(0.0), px(1300.0)), 0);
    c.commit();
    assert!(load_more(&mut c));
}

#[test]
fn a_page_moves_only_for_rows_wholly_above_its_viewport() {
    let mut c = core();
    page(&mut c, 100.0, &[100]);
    c.commit();
    let (mut next_id, mut cells) = (100, Vec::new());
    // The list's start shows: rows taller than estimated push what is
    // below them down, and the page stays.
    render_binds(&mut c, &mut next_id, &mut cells, 80.0);
    let batch = c.commit().unwrap();
    assert!(page_scrolls(&batch).is_empty());
    // (Laid out far below the viewport: no view there yet.)
    assert_eq!(
        c.measure(9).map(|m| m.frame),
        Some(rect(0.0, 100.0 + 15.0 * 80.0 + 85.0 * 50.0, 320.0, 10.0))
    );
    // Far down, then back up over rows not measured yet: those wholly
    // above the viewport's top keep the visible rows in place.
    c.set_scroll_offset(2, point(px(0.0), px(3000.0)), 0);
    c.commit();
    render_binds(&mut c, &mut next_id, &mut cells, 50.0);
    c.commit();
    c.set_scroll_offset(2, point(px(0.0), px(2200.0)), 0);
    c.commit();
    render_binds(&mut c, &mut next_id, &mut cells, 80.0);
    let batch = c.commit().unwrap();
    let scrolls = page_scrolls(&batch);
    assert_eq!(scrolls.len(), 1, "one ScrollBy per commit: {scrolls:?}");
    let (to, by) = scrolls[0];
    assert!(!to && by > 0.0, "{scrolls:?}");
    // The page's content grew first.
    let grow = batch
        .items
        .iter()
        .position(|i| matches!(i, MountItem::ScrollContent { id: 2, .. }))
        .unwrap();
    let scroll = batch
        .items
        .iter()
        .position(|i| matches!(i, MountItem::ScrollBy { id: 2, .. }))
        .unwrap();
    assert!(grow < scroll);
    // The window already moved with it: a stale report (before the
    // platform applied the scroll) does not move it back.
    let list = c.nodes[c.key(4).unwrap() as usize].list.as_ref().unwrap();
    let local = list.offset;
    c.set_scroll_offset(2, point(px(0.0), px(2200.0)), 0);
    c.commit();
    let list = c.nodes[c.key(4).unwrap() as usize].list.as_ref().unwrap();
    assert_eq!(list.offset, local);
    // Applied, it reports where it is.
    c.set_scroll_offset(2, point(px(0.0), px(2200.0 + by)), 1);
    c.commit();
    let list = c.nodes[c.key(4).unwrap() as usize].list.as_ref().unwrap();
    assert_eq!(list.offset, local);
}

/// A list in its parent's viewport scrolls with the plain scroll view
/// around it. Measurement counts the instant scroll the list asked for in
/// the batch, before the platform's report of it comes back.
#[test]
fn measuring_a_page_list_row_follows_the_pages_instant_scroll() {
    let mut c = core();
    page(&mut c, 100.0, &[100]);
    c.commit();
    let (mut next_id, mut cells) = (100, Vec::new());
    render_binds(&mut c, &mut next_id, &mut cells, 50.0);
    c.commit();
    let row = cell_showing(&c, 4, 10);
    assert_eq!(c.measure(row).unwrap().page.y.0, 600.0);

    c.apply(Op::Command {
        id: row,
        command: Command::Measure { call: 9 },
    })
    .unwrap();
    c.apply(Op::Command {
        id: 4,
        command: Command::ScrollToIndex {
            index: 10,
            animated: false,
            view_position: crate::geometry::Percentage(0.0),
            view_offset: px(0.0),
        },
    })
    .unwrap();
    let batch = c.commit().expect("the scroll");
    assert_eq!(page_scrolls(&batch), [(true, 600.0)]);
    assert_eq!(c.measure(row).unwrap().page.y.0, 0.0);
    let answered = js_events(&mut c)
        .into_iter()
        .find_map(|(_, _, payload)| match payload {
            EventPayload::Native { name, data } if &*name == "$return" && data["c"] == 9 => {
                Some(data["v"].clone())
            }
            _ => None,
        })
        .expect("the measure answer");
    assert_eq!(
        answered["pagePosition"]["y"],
        serde_json::json!(0.0),
        "ref.measure() answers with the batch's coordinates"
    );

    // A report made before the scroll reaches the core after it: the
    // instant `ScrollTo` it does not count still applies.
    c.set_scroll_offset(2, point(px(0.0), px(0.0)), 0);
    c.commit();
    assert_eq!(c.measure(row).unwrap().page.y.0, 0.0);
    c.set_scroll_offset(2, point(px(0.0), px(600.0)), u32::MAX);
    c.commit();
    assert_eq!(c.measure(row).unwrap().page.y.0, 0.0);
}

#[test]
fn a_page_lists_padding_and_border_place_its_cells() {
    let mut c = core();
    page(&mut c, 0.0, &[3]);
    c.apply(style_op(
        4,
        &[
            ("paddingTop", StyleValue::Number(20.0)),
            ("paddingLeft", StyleValue::Number(16.0)),
            ("paddingRight", StyleValue::Number(16.0)),
            ("paddingBottom", StyleValue::Number(30.0)),
        ],
    ))
    .unwrap();
    let batch = c.commit().unwrap();
    // Its padding around the rows, as in a browser.
    assert_eq!(frame_of(&batch, 9).map(|f| f.origin.y.0), Some(200.0));
    let (mut next_id, mut cells) = (100, Vec::new());
    render_binds(&mut c, &mut next_id, &mut cells, 50.0);
    let batch = c.commit().unwrap();
    assert_eq!(
        frame_of(&batch, cells[1]),
        Some(rect(16.0, 70.0, 288.0, 50.0))
    );
}

#[test]
fn a_page_list_with_no_scroll_view_around_it_renders_for_the_screen() {
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 4,
                tag: Tag::List,
            },
            Op::SetProp {
                id: 4,
                prop: Prop::ListViewport(crate::ListViewport::Parent),
            },
            Op::SetProp {
                id: 4,
                prop: Prop::Count(100),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 4,
                before: None,
            },
        ],
    );
    c.commit();
    // The screen (480 tall) and a screen more.
    assert_eq!(bound_items(&c, 4), (0..=19).collect::<Vec<_>>());
}

#[test]
fn a_page_list_in_a_cell_of_a_list_follows_that_list() {
    let mut c = core();
    // An outer list of its own (400 tall) with one row: a list in its
    // parent's viewport, below a 100 pt header in the row.
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::List,
            },
            style_op(2, &[("height", StyleValue::Number(400.0))]),
            Op::SetProp {
                id: 2,
                prop: Prop::Count(1),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    c.commit();
    let mut binds = Vec::new();
    c.take_list_binds(&mut binds);
    assert_eq!(binds[0].binds, [(0, 0)]);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 50,
                tag: Tag::Cell,
            },
            Op::SetProp {
                id: 50,
                prop: Prop::Slot(CellSlot::Item(0)),
            },
            Op::Insert {
                parent: 2,
                child: 50,
                before: None,
            },
            Op::Create {
                id: 3,
                tag: Tag::View,
            },
            style_op(3, &[("height", StyleValue::Number(100.0))]),
            Op::Insert {
                parent: 50,
                child: 3,
                before: None,
            },
            Op::Create {
                id: 4,
                tag: Tag::List,
            },
            Op::SetProp {
                id: 4,
                prop: Prop::ListViewport(crate::ListViewport::Parent),
            },
            Op::SetProp {
                id: 4,
                prop: Prop::Count(100),
            },
            Op::Insert {
                parent: 50,
                child: 4,
                before: None,
            },
            Op::SetProp {
                id: 50,
                prop: Prop::CellIndex(0),
            },
        ],
    );
    let batch = c.commit().unwrap();
    // The outer row is as tall as the header and the list.
    assert_eq!(scroll_content(&batch, 2), Some(5100.0));
    assert_eq!(bound_items(&c, 4), (0..=14).collect::<Vec<_>>());
    let key = c.key(2).unwrap();
    assert_eq!(
        c.nodes[key as usize]
            .scroll
            .as_ref()
            .unwrap()
            .dependents
            .len(),
        1
    );
    // The outer list scrolls 2100: 2000 into the inner one.
    c.set_scroll_offset(2, point(px(0.0), px(2100.0)), u32::MAX);
    c.commit();
    assert_eq!(bound_items(&c, 4), (32..=56).collect::<Vec<_>>());
    // Released, the outer list leaves the inner one without a view.
    c.apply(Op::Remove {
        parent: ROOT_ID,
        child: 2,
    })
    .unwrap();
    c.apply(Op::Release { id: 2 }).unwrap();
    c.commit();
    let key = c.key(4).unwrap();
    assert_eq!(c.nodes[key as usize].list.as_ref().unwrap().outer, None);
}

#[test]
fn a_page_list_keeps_its_scroll_commands_until_it_is_placed() {
    let mut c = core();
    page(&mut c, 100.0, &[100]);
    c.commit();
    // Out of the page: no view to scroll yet.
    c.apply(Op::Remove {
        parent: 2,
        child: 4,
    })
    .unwrap();
    c.apply(Op::Command {
        id: 4,
        command: Command::ScrollToIndex {
            index: 10,
            animated: false,
            view_position: crate::geometry::Percentage(0.0),
            view_offset: px(0.0),
        },
    })
    .unwrap();
    let batch = c.commit().unwrap();
    assert!(page_scrolls(&batch).is_empty());
    // Back in the page: the page scrolls to the row.
    c.apply(Op::Insert {
        parent: 2,
        child: 4,
        before: Some(9),
    })
    .unwrap();
    let batch = c.commit().unwrap();
    assert_eq!(page_scrolls(&batch), [(true, 600.0)]);
}

#[test]
fn page_lists_sticky_rows_stick_to_the_pages_viewport() {
    let mut c = core();
    // Two lists of 20 rows (1000) below a 100 pt header; rows 0 and 10 of
    // each stick.
    page(&mut c, 100.0, &[20, 20]);
    for id in [4, 5] {
        c.apply(Op::SetProp {
            id,
            prop: Prop::StickyIndices(vec![0, 10]),
        })
        .unwrap();
    }
    // The second list's views, bottom to top, as the batches stack them.
    let mut stacked = Vec::new();
    stack_children(&mut stacked, 5, c.commit().as_ref());
    let (mut next_id, mut cells) = (100, rustc_hash::FxHashMap::default());
    render_lists_binds(&mut c, &mut next_id, &mut cells, 50.0);
    let batch = c.commit().unwrap();
    stack_children(&mut stacked, 5, Some(&batch));
    // The page's scroll view pins them, in its offsets: the first list's
    // row 0 from 100 until row 10 pushes it out, row 10 from 600 until its
    // bottom meets the list's end (1100).
    let pinned = sticky_of(&batch, 2).expect("the page's sticky cells");
    assert!(
        pinned.contains(&(cells[&4][bound_slot(&c, 4, 0) as usize], 100.0, 550.0)),
        "{pinned:?}"
    );
    assert!(
        pinned.contains(&(cells[&4][bound_slot(&c, 4, 10) as usize], 600.0, 1050.0)),
        "{pinned:?}"
    );
    // None for the lists themselves.
    assert_eq!(sticky_of(&batch, 4), None);
    // The second list's rows are not bound yet (it starts at 1100, past
    // the window); scrolled there, its row 0 joins, from 1100.
    c.set_scroll_offset(2, point(px(0.0), px(1200.0)), 0);
    stack_children(&mut stacked, 5, c.commit().as_ref());
    render_lists_binds(&mut c, &mut next_id, &mut cells, 50.0);
    let batch = c.commit().unwrap();
    stack_children(&mut stacked, 5, Some(&batch));
    let pinned = sticky_of(&batch, 2).expect("the page's sticky cells");
    assert!(
        pinned.contains(&(cells[&5][bound_slot(&c, 5, 0) as usize], 1100.0, 1550.0)),
        "{pinned:?}"
    );
    assert!(
        pinned.contains(&(cells[&4][bound_slot(&c, 4, 10) as usize], 600.0, 1050.0)),
        "{pinned:?}"
    );
    // A sticky cell goes on top of its list's other cells: only sticky
    // cells are above it.
    let sticky = [0, 10].map(|i| cells[&5][bound_slot(&c, 5, i) as usize]);
    let at = stacked.iter().position(|&v| v == sticky[0]).unwrap();
    assert!(
        stacked[at + 1..].iter().all(|v| sticky.contains(v)),
        "{stacked:?}"
    );
    // The first list leaves the page: its cells leave the page's set, and
    // the second list's move up with it (it now starts at 100).
    c.apply(Op::Remove {
        parent: 2,
        child: 4,
    })
    .unwrap();
    let batch = c.commit().unwrap();
    let pinned = sticky_of(&batch, 2).expect("the page's sticky cells");
    assert!(
        pinned.iter().all(|p| cells[&5].contains(&p.0)),
        "{pinned:?}"
    );
    assert!(
        pinned.contains(&(cells[&5][bound_slot(&c, 5, 0) as usize], 100.0, 550.0)),
        "{pinned:?}"
    );
}

#[test]
fn paced_cells_stay_below_a_page_lists_sticky_header() {
    let mut c = core();
    // The page is 400 pt tall. All 80 rows fit, but the last ones
    // exceed the turn's view budget and mount after the header pins.
    page(&mut c, 0.0, &[80]);
    for prop in [
        Prop::EstimatedItemSize(px(5.0)),
        Prop::StickyIndices(vec![0]),
    ] {
        c.apply(Op::SetProp { id: 4, prop }).unwrap();
    }
    c.commit();
    let (mut next_id, mut cells) = (100, rustc_hash::FxHashMap::default());
    render_lists_binds(&mut c, &mut next_id, &mut cells, 5.0);
    assert!(c.has_paced_mounts());

    let mut stacked = Vec::new();
    stack_children(&mut stacked, 4, c.commit().as_ref());
    let header = cells[&4][bound_slot(&c, 4, 0) as usize];
    assert_eq!(stacked.len(), 80);
    assert_eq!(stacked.last(), Some(&header));
}

#[test]
fn page_lists_stick_below_an_animated_offset() {
    let mut c = core();
    page(&mut c, 100.0, &[20]);
    apply(
        &mut c,
        vec![
            Op::Animation(AnimationOp::CreateValue {
                node: 2,
                value: 56.0,
            }),
            Op::SetProp {
                id: 4,
                prop: Prop::StickyIndices(vec![0, 10]),
            },
            Op::SetProp {
                id: 4,
                prop: Prop::StickyOffsetNode(Some(2)),
            },
        ],
    );
    c.commit();
    let (mut next_id, mut cells) = (100, Vec::new());
    render_binds(&mut c, &mut next_id, &mut cells, 50.0);
    let batch = c.commit().unwrap();
    // The ranges are the list's as without an offset (the platforms add
    // the value), and each cell carries the value's node.
    let row0 = cells[bound_slot(&c, 4, 0) as usize];
    assert!(
        sticky_of(&batch, 2)
            .unwrap()
            .contains(&(row0, 100.0, 550.0))
    );
    assert!(
        sticky_offsets_of(&batch, 2)
            .unwrap()
            .iter()
            .all(|&(_, n)| n == Some(2))
    );
    // A number again: no node.
    c.apply(Op::SetProp {
        id: 4,
        prop: Prop::StickyOffset(px(8.0)),
    })
    .unwrap();
    let batch = c.commit().unwrap();
    assert!(
        sticky_offsets_of(&batch, 2)
            .unwrap()
            .iter()
            .all(|&(_, n)| n.is_none())
    );
    assert!(sticky_of(&batch, 2).unwrap().contains(&(row0, 92.0, 542.0)));
}

#[test]
fn a_videos_poster_reaches_the_platform() {
    // The image shown until the video's first frame is ready is the app's,
    // not a platform extra.
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::Video,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Native(crate::NativeProp::Poster(Some(
                    "https://example.com/poster.png".into(),
                ))),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    let items = c.commit().unwrap();
    let props = items
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::NativeProps {
                id: 2,
                props: crate::NativeProps::Video(v),
            } => Some(v),
            _ => None,
        })
        .expect("the video's props");
    assert_eq!(
        props.poster.as_deref(),
        Some("https://example.com/poster.png")
    );
}

#[test]
fn safe_area_insets_are_those_of_the_root_view_a_node_renders_in() {
    let mut c = core();
    c.set_environment(crate::element::Environment {
        window: size_pt(320.0, 480.0),
        safe_area: EdgeInsets {
            top: px(20.0),
            bottom: px(34.0),
            ..Default::default()
        },
        ..Default::default()
    });
    let padded = [
        (
            "paddingTop",
            StyleValue::Str("calc(env(safe-area-inset-top) + 8px)"),
        ),
        (
            "paddingBottom",
            StyleValue::Str("env(safe-area-inset-bottom)"),
        ),
    ];
    apply(
        &mut c,
        vec![
            // On the surface.
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            style_op(2, &padded),
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
            // On a page, whose header covers the top.
            Op::Create {
                id: 4,
                tag: Tag::Stack,
            },
            Op::Create {
                id: 6,
                tag: Tag::Screen,
            },
            Op::Create {
                id: 8,
                tag: Tag::View,
            },
            style_op(8, &padded),
            Op::Insert {
                parent: 6,
                child: 8,
                before: None,
            },
            Op::Insert {
                parent: 4,
                child: 6,
                before: None,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 4,
                before: None,
            },
        ],
    );
    c.commit();
    assert_eq!(
        env_applied(&c, 2)[0],
        EdgeInsets {
            top: px(20.0),
            bottom: px(34.0),
            ..Default::default()
        }
    );
    assert_eq!(
        env_applied(&c, 8)[0],
        EdgeInsets {
            bottom: px(34.0),
            ..Default::default()
        }
    );
    // The page reports its insets: its node follows, the surface's does
    // not.
    c.component_event(
        6,
        EventKind::Insets,
        &EventPayload::Map(vec![
            ("top", PayloadValue::Number(64.0)),
            ("bottom", PayloadValue::Number(0.0)),
        ]),
    );
    c.commit();
    assert_eq!(
        env_applied(&c, 8)[0],
        EdgeInsets {
            top: px(64.0),
            ..Default::default()
        }
    );
    assert_eq!(env_applied(&c, 2)[0].top, px(20.0));
}

#[test]
fn a_page_shader_and_a_shader_share_one_compiled_source() {
    use crate::shader::{NavShaderSpec, Shader, TransitionShader};
    let mut c = core();
    let source = "struct Uniforms { amount: f32 }\nfn shade(uv: vec2f) -> vec4f { return mix(sample_from(uv), sample_to(uv), nsh.progress * uniforms.amount); }";
    let rust = TransitionShader::new(Shader::compile(source).expect("compiles"))
        .uniform("amount", 0.5)
        .duration(std::time::Duration::from_millis(500));
    let spec = || NavShaderSpec {
        source: source.into(),
        uniforms: Default::default(),
        duration: None,
    };
    apply(
        &mut c,
        vec![
            // Not a page or a dialog: nothing compiles.
            Op::Create {
                id: 4,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 4,
                prop: Prop::TransitionShader(Some(spec())),
            },
        ],
    );
    c.commit();
    assert!(c.shaders.is_empty());
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::Modal,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::TransitionShader(Some(rust.into())),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
            Op::Create {
                id: 6,
                tag: Tag::Screen,
            },
            Op::SetProp {
                id: 6,
                prop: Prop::TransitionShader(Some(spec())),
            },
            Op::Create {
                id: 8,
                tag: Tag::Shader,
            },
            Op::SetProp {
                id: 8,
                prop: Prop::ShaderSource(Some(source.into())),
            },
        ],
    );
    let batch = c.commit().unwrap();
    let shader = batch
        .items
        .iter()
        .find_map(|i| match i {
            MountItem::NavShader {
                id: 2,
                shader: Some(s),
            } => Some(s.clone()),
            _ => None,
        })
        .expect("the dialog's shader");
    assert_eq!(shader.duration, std::time::Duration::from_millis(500));
    assert_eq!(shader.layer.uniforms[0], 0.5f32.to_bits());
    assert_eq!(
        c.shaders.len(),
        1,
        "one compile for the dialog, the page and the view"
    );
}

#[test]
fn a_bad_page_shader_keeps_its_error() {
    let mut c = core();
    let spec = || crate::shader::NavShaderSpec {
        source: "fn shade() {}".into(),
        uniforms: Default::default(),
        duration: None,
    };
    for id in [2, 4] {
        apply(
            &mut c,
            vec![
                Op::Create {
                    id,
                    tag: Tag::Screen,
                },
                Op::SetProp {
                    id,
                    prop: Prop::TransitionShader(Some(spec())),
                },
            ],
        );
    }
    c.commit();
    assert!(
        matches!(c.shaders.values().next(), Some(Err(_))),
        "its error kept"
    );
    assert_eq!(c.shaders.len(), 1);
}

/// `ios={{ zoomTransition }}`: a pushed page zooms from the view with that
/// key on the page below, never from its own, and from none when nothing
/// with the key shows.
#[test]
fn a_page_zooms_from_the_shared_element_on_the_page_below() {
    use StyleValue::Number;
    let mut c = core();
    let mut ops = vec![
        Op::Create {
            id: 2,
            tag: Tag::Stack,
        },
        style_op(2, &[("flex", Number(1.0))]),
    ];
    // Page 3 holds the thumbnail 4; page 5, pushed on it, the photo 6.
    for (page, view, size) in [(3, 4, 40.0), (5, 6, 200.0)] {
        ops.extend([
            Op::Create {
                id: page,
                tag: Tag::Screen,
            },
            Op::Create {
                id: view,
                tag: Tag::View,
            },
            style_op(view, &[("width", Number(size)), ("height", Number(size))]),
            Op::SetProp {
                id: view,
                prop: Prop::SharedElement(Some("photo".into())),
            },
            Op::Insert {
                parent: page,
                child: view,
                before: None,
            },
        ]);
    }
    ops.extend([
        Op::Insert {
            parent: 2,
            child: 3,
            before: None,
        },
        Op::Insert {
            parent: 1,
            child: 2,
            before: None,
        },
    ]);
    apply(&mut c, ops);
    c.commit().unwrap();
    let zoom_of = |batch: &MountBatch| {
        batch.items.iter().find_map(|i| match i {
            MountItem::ScreenConfig { id: 5, config } => Some(config.zoom_source),
            _ => None,
        })
    };
    apply(
        &mut c,
        vec![
            Op::SetProp {
                id: 5,
                prop: Prop::Screen(ScreenProp::ZoomTransition(Some("photo".into()))),
            },
            Op::Insert {
                parent: 2,
                child: 5,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(zoom_of(&batch), Some(Some(4)));
    // The thumbnail goes (the list below changed): the page's options go
    // out again, with no source.
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: 3,
                child: 4,
            },
            Op::Release { id: 4 },
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(zoom_of(&batch), Some(None));
    // Another view takes the key: it is the source.
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 7,
                tag: Tag::View,
            },
            style_op(7, &[("width", Number(40.0)), ("height", Number(40.0))]),
            Op::Insert {
                parent: 3,
                child: 7,
                before: None,
            },
            Op::SetProp {
                id: 7,
                prop: Prop::SharedElement(Some("photo".into())),
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(zoom_of(&batch), Some(Some(7)));
    // A key nothing below carries: no source.
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 5,
            prop: Prop::Screen(ScreenProp::ZoomTransition(Some("other".into()))),
        }],
    );
    let batch = c.commit().unwrap();
    assert_eq!(zoom_of(&batch), Some(None));
    // The page is popped, its photo released before it in the same commit
    // (the photo queues the page's options; the page's key is then free).
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 5,
            prop: Prop::Screen(ScreenProp::ZoomTransition(Some("photo".into()))),
        }],
    );
    c.commit().unwrap();
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: 2,
                child: 5,
            },
            Op::Release { id: 6 },
            Op::Release { id: 5 },
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(zoom_of(&batch), None);
}

#[test]
fn a_dialog_slides_by_default_and_when_it_asks_to() {
    for (animation, shown) in [
        (ScreenAnimation::Default, crate::ModalAnimation::Slide),
        (ScreenAnimation::Slide, crate::ModalAnimation::Slide),
        (ScreenAnimation::None, crate::ModalAnimation::None),
    ] {
        let mut c = core();
        apply(
            &mut c,
            vec![
                Op::Create {
                    id: 2,
                    tag: Tag::Modal,
                },
                Op::SetProp {
                    id: 2,
                    prop: Prop::Screen(ScreenProp::Animation(animation)),
                },
                Op::Insert {
                    parent: ROOT_ID,
                    child: 2,
                    before: None,
                },
            ],
        );
        let batch = c.commit().unwrap();
        assert!(
            batch.items.iter().any(|i| {
                matches!(i, MountItem::ModalConfig { id: 2, config } if config.animation == shown)
            }),
            "{animation:?}"
        );
    }
}

#[test]
fn releasing_a_page_sends_only_a_changed_pop_animation_before_delete() {
    for animation in [ScreenAnimation::Default, ScreenAnimation::Fade] {
        let mut c = core();
        hero_scene(&mut c);
        push_hero(&mut c, ScreenAnimation::Default);
        apply(
            &mut c,
            vec![
                Op::SetProp {
                    id: 5,
                    prop: Prop::Screen(ScreenProp::Animation(animation)),
                },
                // A release can detach the page itself, without a Remove.
                Op::Release { id: 5 },
            ],
        );
        let batch = c.commit().unwrap();
        let mut page = batch.items.iter().filter(|i| {
            matches!(
                i,
                MountItem::ScreenConfig { id: 5, .. } | MountItem::Delete { id: 5 }
            )
        });
        if animation == ScreenAnimation::Fade {
            assert!(
                matches!(page.next(), Some(MountItem::ScreenConfig { config, .. })
                if config.animation == animation && config.header_height == px(44.0))
            );
        }
        assert!(matches!(page.next(), Some(MountItem::Delete { id: 5 })));
        assert!(page.next().is_none());
    }
}

#[test]
fn a_hero_page_grows_its_hero_out_of_the_source_below_and_back() {
    let mut c = core();
    hero_scene(&mut c);
    let batch = push_hero(&mut c, crate::ScreenAnimation::Shared);
    // The photo starts where the thumbnail shows on the page below, then
    // moves to its own frame with the shared transition (both under the
    // pages' 44-point header).
    assert_eq!(
        frames_of(&batch, 6),
        vec![rect(10.0, 64.0, 40.0, 40.0), rect(0.0, 44.0, 200.0, 200.0)]
    );
    let animated: Vec<_> = animated_frames(&batch)
        .into_iter()
        .filter(|(id, _)| *id == 6)
        .collect();
    assert_eq!(
        animated,
        vec![
            (6, None),
            (6, Some(super::shared::DEFAULT_SHARED_TRANSITION))
        ]
    );
    // The thumbnail stays: not moved, not deleted.
    assert!(frames_of(&batch, 4).is_empty());
    assert!(
        !batch
            .items
            .iter()
            .any(|m| matches!(m, MountItem::Delete { id: 4 } | MountItem::Remove { id: 4 }))
    );
    // Popped: the thumbnail comes back from where the photo showed.
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: 2,
                child: 5,
            },
            Op::Release { id: 6 },
            Op::Release { id: 5 },
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(
        frames_of(&batch, 4),
        vec![rect(0.0, 44.0, 200.0, 200.0), rect(10.0, 64.0, 40.0, 40.0)]
    );
}

#[test]
fn a_page_without_a_hero_transition_pairs_nothing_across_pages() {
    for animation in [
        crate::ScreenAnimation::Default,
        crate::ScreenAnimation::Fade,
    ] {
        let mut c = core();
        hero_scene(&mut c);
        let batch = push_hero(&mut c, animation);
        assert!(
            frames_of(&batch, 6).len() <= 1,
            "{:?}",
            frames_of(&batch, 6)
        );
    }
}

#[test]
fn a_hero_shown_later_on_a_page_already_on_top_does_not_fly() {
    use StyleValue::Number;
    let mut c = core();
    hero_scene(&mut c);
    // The hero page is pushed before its hero view shows (an image that
    // loads): nothing pairs then, and nothing later.
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 5,
                tag: Tag::Screen,
            },
            Op::SetProp {
                id: 5,
                prop: Prop::Screen(ScreenProp::Animation(crate::ScreenAnimation::Shared)),
            },
            Op::Insert {
                parent: 2,
                child: 5,
                before: None,
            },
        ],
    );
    c.commit().unwrap();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 6,
                tag: Tag::View,
            },
            style_op(6, &[("width", Number(200.0)), ("height", Number(200.0))]),
            Op::SetProp {
                id: 6,
                prop: Prop::SharedElement(Some("photo".into())),
            },
            Op::Insert {
                parent: 5,
                child: 6,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frames_of(&batch, 6), vec![rect(0.0, 44.0, 200.0, 200.0)]);
}

#[test]
fn native_before_matches_brute_force_across_rank_mutations() {
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    c.commit();
    let parent = c.key(2).unwrap();

    // Mix negative zIndex, zero, positive zIndex, sticky, tied ranks,
    // modals, and uncreated children, inserting at head, middle, and tail.
    let mut next_id = 10u32;
    let mut live_ids = Vec::new();
    let mut state: u64 = 0x1234_5678_9abc_def0;
    let mut next_rand = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };

    let verify_all = |c: &mut Core<FakeEngine>| {
        c.flush_detached_node(parent);
        assert_parent_rank_and_created_invariants(c, parent);
        let children = c.nodes[parent as usize].children.clone();
        for (pos, &child) in children.iter().enumerate() {
            let expected = reference_native_before(c, parent, child);
            let got = c.native_before_at(parent, child, pos);
            assert_eq!(
                got,
                expected,
                "native_before_at mismatch at pos={pos}, child={child}, rank={:?}",
                c.nodes[child as usize].stack_rank()
            );
        }
    };

    for step in 0..120 {
        let op = next_rand() % 5;
        if op < 2 || live_ids.len() < 8 {
            // Insert a new child at head, tail, or middle with varied rank/kind.
            let id = next_id;
            next_id += 1;
            let tag = if step % 19 == 0 {
                Tag::Modal
            } else {
                Tag::View
            };
            c.apply(Op::Create { id, tag }).unwrap();
            let z_pick = next_rand() % 7;
            let style_pairs: Vec<(&str, StyleValue)> = match z_pick {
                0 => vec![("zIndex", StyleValue::Number(-5.0))],
                1 => vec![("zIndex", StyleValue::Number(-1.0))],
                2 => vec![("zIndex", StyleValue::Number(1.0))],
                3 => vec![("zIndex", StyleValue::Number(5.0))],
                4 => vec![
                    ("position", StyleValue::Str("sticky")),
                    ("top", StyleValue::Number(0.0)),
                ],
                _ => vec![],
            };
            if !style_pairs.is_empty() {
                c.apply(style_op(id, &style_pairs)).unwrap();
            }
            let before = if live_ids.is_empty() || next_rand() % 3 == 0 {
                None
            } else {
                let idx = (next_rand() as usize) % live_ids.len();
                Some(live_ids[idx])
            };
            c.apply(Op::Insert {
                parent: 2,
                child: id,
                before,
            })
            .unwrap();
            if let Some(b) = before {
                let pos = live_ids.iter().position(|&x| x == b).unwrap();
                live_ids.insert(pos, id);
            } else {
                live_ids.push(id);
            }
        } else if op == 2 {
            // Mutate zIndex / sticky on an existing child (including resetting back to 0).
            let idx = (next_rand() as usize) % live_ids.len();
            let id = live_ids[idx];
            let pairs: Vec<(&str, StyleValue)> = match next_rand() % 6 {
                0 => vec![("zIndex", StyleValue::Number(0.0))],
                1 => vec![("zIndex", StyleValue::Number(10.0))],
                2 => vec![("zIndex", StyleValue::Number(-3.0))],
                3 => vec![
                    ("position", StyleValue::Str("sticky")),
                    ("top", StyleValue::Number(0.0)),
                ],
                4 => vec![
                    ("position", StyleValue::Str("sticky")),
                    ("top", StyleValue::Number(0.0)),
                    ("zIndex", StyleValue::Number(1.0)),
                ],
                _ => vec![
                    ("position", StyleValue::Str("relative")),
                    ("zIndex", StyleValue::Number(0.0)),
                ],
            };
            c.apply(style_op(id, &pairs)).unwrap();
        } else if op == 3 && live_ids.len() > 4 {
            // Remove and release a child.
            let idx = (next_rand() as usize) % live_ids.len();
            let id = live_ids.remove(idx);
            c.apply(Op::Remove {
                parent: 2,
                child: id,
            })
            .unwrap();
            c.apply(Op::Release { id }).unwrap();
        } else {
            // Move an existing child within the same parent.
            let from = (next_rand() as usize) % live_ids.len();
            let id = live_ids[from];
            let to = (next_rand() as usize) % (live_ids.len() + 1);
            let before = live_ids.get(to).copied().filter(|&b| b != id);
            c.apply(Op::Insert {
                parent: 2,
                child: id,
                before,
            })
            .unwrap();
            live_ids.remove(from);
            if let Some(b) = before {
                let pos = live_ids.iter().position(|&x| x == b).unwrap();
                live_ids.insert(pos, id);
            } else {
                live_ids.push(id);
            }
        }
        verify_all(&mut c);
    }

    // Clearing all ranked properties returns `has_ranked_children()` to false.
    for &id in &live_ids {
        c.apply(style_op(
            id,
            &[
                ("position", StyleValue::Str("relative")),
                ("zIndex", StyleValue::Number(0.0)),
            ],
        ))
        .unwrap();
    }
    verify_all(&mut c);
    assert!(
        !c.nodes[parent as usize].has_ranked_children(),
        "ranked_children must clear once no ranked children remain"
    );
}

#[test]
fn first_window_size_overrides_first_normal_window_only() {
    use crate::{
        access::{Access, Capabilities},
        desktop::{DesktopCommand, MainWindowOptions, OpenWindow, WindowKind},
    };

    let open_window = |c: &mut Core<FakeEngine>,
                       node: NodeId,
                       child: Option<NodeId>,
                       window_id: &str,
                       kind: WindowKind,
                       default_size: Option<Size<Points>>,
                       builtin: bool| {
        let mut open = OpenWindow::default();
        open.options.id = window_id.into();
        open.options.kind = kind;
        open.options.default_size = default_size;
        open.options.builtin = builtin;
        let mut ops = vec![
            Op::Create {
                id: node,
                tag: Tag::Modal,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: node,
                before: None,
            },
        ];
        if let Some(child) = child {
            ops.push(Op::Create {
                id: child,
                tag: Tag::View,
            });
            ops.push(style_op(child, &[("flex", StyleValue::Number(1.0))]));
            ops.push(Op::Insert {
                parent: node,
                child,
                before: None,
            });
        }
        ops.push(Op::Command {
            id: node,
            command: Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::new(open)))),
        });
        apply(c, ops);
    };

    let opened_size = |batch: &MountBatch, window_id: &str| {
        batch.items.iter().find_map(|item| match item {
            MountItem::Command {
                command: Command::Desktop(desktop),
                ..
            } => match desktop.as_ref() {
                DesktopCommand::OpenWindow(open) if open.options.id == window_id => {
                    Some(open.options.default_size)
                }
                _ => None,
            },
            _ => None,
        })
    };

    // Without an override, a window keeps its own default_size.
    let mut plain = core();
    plain.set_environment(crate::element::Environment {
        os: crate::platform::Os::Windows,
        ..Default::default()
    });
    open_window(
        &mut plain,
        2,
        None,
        "main",
        WindowKind::Normal,
        Some(size_pt(1280.0, 820.0)),
        false,
    );
    let batch = plain.commit().unwrap();
    assert_eq!(
        opened_size(&batch, "main"),
        Some(Some(size_pt(1280.0, 820.0)))
    );

    // Invalid (non-positive / non-finite) override sizes are ignored.
    for invalid in [size_pt(0.0, 600.0), size_pt(f32::NAN, 600.0)] {
        let mut c = core();
        c.set_environment(crate::element::Environment {
            os: crate::platform::Os::Windows,
            ..Default::default()
        });
        c.__set_first_window_size(invalid);
        open_window(
            &mut c,
            2,
            None,
            "main",
            WindowKind::Normal,
            Some(size_pt(1280.0, 820.0)),
            false,
        );
        let batch = c.commit().unwrap();
        assert_eq!(
            opened_size(&batch, "main"),
            Some(Some(size_pt(1280.0, 820.0)))
        );
    }

    // With an override: Popup, builtin, and refused windows keep their size
    // without consuming the override; the first admitted Normal app window
    // takes the override over both `<Window defaultSize>` and `nsh.json`'s
    // `window.defaultSize`, and lays out at that size on its first commit;
    // a later Normal window keeps its own size.
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::Windows,
        ..Default::default()
    });
    c.set_main_window(&MainWindowOptions {
        default_size: Some(size_pt(1280.0, 820.0)),
        ..Default::default()
    });
    c.__set_first_window_size(size_pt(900.0, 600.0));

    // A refused Normal window does not consume the override.
    c.set_access(Arc::new(Access {
        declared: Capabilities::default(),
        granted: None,
    }));
    open_window(
        &mut c,
        10,
        None,
        "denied",
        WindowKind::Normal,
        Some(size_pt(640.0, 480.0)),
        false,
    );
    let denied_batch = c.commit().unwrap();
    assert_eq!(opened_size(&denied_batch, "denied"), None);

    // Grant windows for the remaining windows.
    c.set_access(Arc::new(Access::all()));
    // Non-Normal (Popup) and builtin windows keep their sizes and do not
    // consume the override.
    open_window(
        &mut c,
        20,
        None,
        "splash",
        WindowKind::Popup,
        Some(size_pt(400.0, 300.0)),
        false,
    );
    open_window(
        &mut c,
        30,
        None,
        "updater",
        WindowKind::Normal,
        Some(size_pt(500.0, 320.0)),
        true,
    );
    // First admitted Normal app window overrides its explicit default_size.
    open_window(
        &mut c,
        40,
        Some(41),
        "main",
        WindowKind::Normal,
        Some(size_pt(1280.0, 820.0)),
        false,
    );
    // Second Normal app window keeps its own size.
    open_window(
        &mut c,
        50,
        Some(51),
        "aside",
        WindowKind::Normal,
        Some(size_pt(420.0, 280.0)),
        false,
    );
    let batch = c.commit().unwrap();
    assert_eq!(
        opened_size(&batch, "splash"),
        Some(Some(size_pt(400.0, 300.0)))
    );
    assert_eq!(
        opened_size(&batch, "updater"),
        Some(Some(size_pt(500.0, 320.0)))
    );
    assert_eq!(
        opened_size(&batch, "main"),
        Some(Some(size_pt(900.0, 600.0)))
    );
    assert_eq!(
        frame_of(&batch, 41).map(|f| f.size),
        Some(size_pt(900.0, 600.0)),
        "first Normal window lays out at the overridden size on commit 1"
    );
    assert_eq!(
        opened_size(&batch, "aside"),
        Some(Some(size_pt(420.0, 280.0)))
    );
    assert_eq!(
        frame_of(&batch, 51).map(|f| f.size),
        Some(size_pt(420.0, 280.0))
    );
}

#[test]
fn first_window_size_yields_to_restored_placement_and_still_consumes_override() {
    use std::collections::BTreeMap;

    use crate::{
        desktop::{
            DesktopCommand, OpenWindow, WindowKind, WindowMode, WindowPlacement,
            window::placement_key,
        },
        storage::{StorageBackend, StorageChange},
    };

    struct SeededStorage(BTreeMap<String, String>);

    impl StorageBackend for SeededStorage {
        fn load(&self) -> Result<BTreeMap<String, String>, String> {
            Ok(self.0.clone())
        }

        fn write(&self, _change: StorageChange) -> Result<(), String> {
            Ok(())
        }
    }

    let kept = WindowPlacement::new(WindowMode::Normal, rect(40.0, 50.0, 700.0, 500.0));
    let mut entries = BTreeMap::new();
    entries.insert(placement_key("main"), serde_json::to_string(&kept).unwrap());

    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::Windows,
        ..Default::default()
    });
    c.set_storage(Some(Arc::new(SeededStorage(entries))));
    c.__set_first_window_size(size_pt(900.0, 600.0));

    let mut main_open = OpenWindow::default();
    main_open.options.id = "main".into();
    main_open.options.kind = WindowKind::Normal;
    main_open.options.default_size = Some(size_pt(1280.0, 820.0));
    main_open.options.restore_bounds = true;

    let mut aside_open = OpenWindow::default();
    aside_open.options.id = "aside".into();
    aside_open.options.kind = WindowKind::Normal;
    aside_open.options.default_size = Some(size_pt(420.0, 280.0));

    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::Modal,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
            Op::Create {
                id: 3,
                tag: Tag::View,
            },
            style_op(3, &[("flex", StyleValue::Number(1.0))]),
            Op::Insert {
                parent: 2,
                child: 3,
                before: None,
            },
            Op::Command {
                id: 2,
                command: Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::new(
                    main_open,
                )))),
            },
            Op::Create {
                id: 4,
                tag: Tag::Modal,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 4,
                before: None,
            },
            Op::Command {
                id: 4,
                command: Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::new(
                    aside_open,
                )))),
            },
        ],
    );
    let batch = c.commit().unwrap();
    let find_open = |window_id: &str| {
        batch
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::Command {
                    command: Command::Desktop(desktop),
                    ..
                } => match desktop.as_ref() {
                    DesktopCommand::OpenWindow(open) if open.options.id == window_id => Some(open),
                    _ => None,
                },
                _ => None,
            })
            .unwrap_or_else(|| panic!("expected OpenWindow for {window_id}"))
    };

    let main = find_open("main");
    assert_eq!(main.placement, Some(kept));
    assert_eq!(main.options.default_size, Some(size_pt(1280.0, 820.0)));
    assert_eq!(
        frame_of(&batch, 3).map(|f| f.size),
        Some(size_pt(700.0, 500.0)),
        "restored bounds win over the test viewport override"
    );

    let aside = find_open("aside");
    assert_eq!(
        aside.options.default_size,
        Some(size_pt(420.0, 280.0)),
        "restoring the first Normal window still consumes the override"
    );
}

/// A window's `smoothWheel` reaches the scroll views in it that do not set
/// their own, also when it changes, and no other window's.
#[test]
fn scroll_views_follow_their_windows_smooth_wheel() {
    use crate::desktop::{DesktopCommand, OpenWindow, WindowAttributes};
    fn glides(batch: &MountBatch, id: NodeId) -> Option<bool> {
        batch.items.iter().rev().find_map(|i| match i {
            MountItem::ScrollBehavior { id: at, behavior } if *at == id => {
                Some(behavior.smooth_wheel)
            }
            _ => None,
        })
    }
    let open =
        |node: NodeId, name: &str, smooth: Option<bool>, views: &[(NodeId, Option<bool>)]| {
            let mut open = OpenWindow::default();
            open.options.id = name.into();
            open.options.attributes.smooth_wheel = smooth;
            let mut ops = vec![
                Op::Create {
                    id: node,
                    tag: Tag::Modal,
                },
                Op::Insert {
                    parent: ROOT_ID,
                    child: node,
                    before: None,
                },
                Op::Command {
                    id: node,
                    command: Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::new(open)))),
                },
            ];
            for &(id, own) in views {
                ops.push(Op::Create {
                    id,
                    tag: Tag::Scroll,
                });
                if own.is_some() {
                    ops.push(Op::SetProp {
                        id,
                        prop: Prop::Scroll(ScrollProp::SmoothWheel(own)),
                    });
                }
                ops.push(Op::Insert {
                    parent: node,
                    child: id,
                    before: None,
                });
            }
            ops
        };
    let set = |node: NodeId, smooth: bool| Op::Command {
        id: node,
        command: Command::Desktop(Box::new(DesktopCommand::SetAttributes(Box::new(
            WindowAttributes {
                smooth_wheel: Some(smooth),
                ..Default::default()
            },
        )))),
    };
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::Windows,
        ..Default::default()
    });
    apply(
        &mut c,
        open(2, "main", Some(true), &[(3, None), (4, Some(false))]),
    );
    apply(
        &mut c,
        open(5, "other", None, &[(6, None), (7, Some(true))]),
    );
    let batch = c.commit().unwrap();
    assert_eq!(glides(&batch, 3), Some(true), "follows its window");
    assert_ne!(glides(&batch, 4), Some(true), "keeps its own");
    assert_eq!(glides(&batch, 6), None, "the other window does not");
    assert_eq!(glides(&batch, 7), Some(true), "sets its own");

    apply(&mut c, vec![set(2, false), set(5, true)]);
    let batch = c.commit().unwrap();
    assert_eq!(glides(&batch, 3), Some(false));
    assert_eq!(glides(&batch, 4), None);
    assert_eq!(glides(&batch, 6), Some(true));
    assert_eq!(glides(&batch, 7), None);

    // Dropping its own, it follows its window again.
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 7,
            prop: Prop::Scroll(ScrollProp::SmoothWheel(None)),
        }],
    );
    apply(&mut c, vec![set(5, false)]);
    assert_eq!(glides(&c.commit().unwrap(), 7), Some(false));
}

/// A view follows the window it is in: one whose `smoothWheel` changed
/// while the view was out of the tree, one it moves to (in a new view too),
/// and one opened after its content was made (a plain root's).
#[test]
fn scroll_views_follow_the_smooth_wheel_of_the_window_they_come_to() {
    use crate::desktop::{DesktopCommand, OpenWindow, WindowAttributes};
    let smooth = |on: bool| WindowAttributes {
        smooth_wheel: Some(on),
        ..Default::default()
    };
    let create = |id: NodeId, tag: Tag| Op::Create { id, tag };
    let insert = |parent: NodeId, child: NodeId| Op::Insert {
        parent,
        child,
        before: None,
    };
    let remove = |parent: NodeId, child: NodeId| Op::Remove { parent, child };
    let open = |id: NodeId, name: &str, on: bool| {
        let mut open = OpenWindow::default();
        open.options.id = name.into();
        open.options.attributes = smooth(on);
        Op::Command {
            id,
            command: Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::new(open)))),
        }
    };
    let set = |id: NodeId, on: bool| Op::Command {
        id,
        command: Command::Desktop(Box::new(DesktopCommand::SetAttributes(Box::new(smooth(
            on,
        ))))),
    };
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::Windows,
        ..Default::default()
    });
    // Whether the platform's view 4 glides after `ops`.
    let mut shown = false;
    let mut after = |ops: Vec<Op>| {
        apply(&mut c, ops);
        for item in c.commit().map(|b| b.items).unwrap_or_default() {
            match item {
                MountItem::Create { id: 4, .. } => shown = false,
                MountItem::ScrollBehavior { id: 4, behavior } => shown = behavior.smooth_wheel,
                _ => {}
            }
        }
        shown
    };
    // Content first, then the window around it.
    assert!(after(vec![
        create(2, Tag::Modal),
        insert(ROOT_ID, 2),
        create(3, Tag::View),
        insert(2, 3),
        create(4, Tag::Scroll),
        insert(3, 4),
        open(2, "main", true),
    ]));
    // Turned off, then on, while its panel is out of the tree.
    after(vec![remove(2, 3)]);
    after(vec![set(2, false)]);
    assert!(!after(vec![insert(2, 3)]));
    after(vec![remove(2, 3)]);
    after(vec![set(2, true)]);
    assert!(after(vec![insert(2, 3)]));
    // To a window without it and back, the second time in a new view.
    after(vec![
        create(5, Tag::Modal),
        insert(ROOT_ID, 5),
        open(5, "panel", false),
    ]);
    assert!(!after(vec![insert(5, 3)]));
    after(vec![remove(5, 3)]);
    after(vec![create(6, Tag::View), insert(6, 3)]);
    assert!(after(vec![insert(2, 6)]));
    // Put back into a text, as an attachment of it.
    after(vec![create(7, Tag::Text), insert(2, 7), remove(6, 3)]);
    assert!(after(vec![insert(7, 3)]));
    after(vec![remove(7, 3)]);
    after(vec![set(2, false)]);
    assert!(!after(vec![insert(7, 3)]));
}
