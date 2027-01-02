use super::*;

/// A dialog in a view that goes `display: none` is taken off: the
/// platforms present a modal over the whole window whatever is around it,
/// so it would stay there, empty, over everything (#4815). Shown again, it
/// is presented again with what it holds.
#[test]
fn a_dialog_in_a_hidden_view_is_taken_off_until_it_shows() {
    let removed = |batch: &MountBatch, view: NodeId| {
        batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::Remove { id } if *id == view))
    };
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 3,
                tag: Tag::View,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 3,
                before: None,
            },
            Op::Create {
                id: 4,
                tag: Tag::Modal,
            },
            Op::Create {
                id: 5,
                tag: Tag::View,
            },
            Op::Insert {
                parent: 4,
                child: 5,
                before: None,
            },
            Op::Insert {
                parent: 3,
                child: 4,
                before: None,
            },
        ],
    );
    let opened = c.commit().unwrap();
    assert!(inserts(&opened).contains(&(3, 4, None)));

    apply(
        &mut c,
        vec![style_op(3, &[("display", StyleValue::Str("none"))])],
    );
    let hidden = c.commit().unwrap();
    assert!(removed(&hidden, 4), "{:?}", hidden.items);
    assert!(!removed(&hidden, 5), "what it holds stays in it");

    // Nothing changed for it: no second removal. `SetStyle` replaces the
    // whole style, so the view stays hidden only if `display: none` is kept.
    apply(
        &mut c,
        vec![style_op(
            3,
            &[
                ("display", StyleValue::Str("none")),
                ("opacity", StyleValue::Number(0.5)),
            ],
        )],
    );
    let again = c.commit().unwrap();
    assert!(
        !removed(&again, 4) && inserts(&again).is_empty(),
        "{:?}",
        again.items
    );

    apply(
        &mut c,
        vec![style_op(3, &[("display", StyleValue::Str("flex"))])],
    );
    let shown = c.commit().unwrap();
    assert_eq!(inserts(&shown), [(3, 4, None)]);

    // Hidden again and then removed by the app: its view is off already.
    apply(
        &mut c,
        vec![style_op(3, &[("display", StyleValue::Str("none"))])],
    );
    assert!(removed(&c.commit().unwrap(), 4));
    apply(
        &mut c,
        vec![Op::Remove {
            parent: 3,
            child: 4,
        }],
    );
    // Nothing else changed, so there may be no batch at all.
    if let Some(gone) = c.commit() {
        assert!(!removed(&gone, 4), "{:?}", gone.items);
    }
}

/// A dialog inserted into a view that is `display: none` is presented
/// only once that view shows.
#[test]
fn a_dialog_opened_in_a_hidden_view_waits_to_show() {
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 3,
                tag: Tag::View,
            },
            style_op(3, &[("display", StyleValue::Str("none"))]),
            Op::Create {
                id: 4,
                tag: Tag::Modal,
            },
            Op::Insert {
                parent: 3,
                child: 4,
                before: None,
            },
            // Built first, then put in the tree, as a renderer mounts.
            Op::Insert {
                parent: ROOT_ID,
                child: 3,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert!(
        !inserts(&batch).iter().any(|&(_, child, _)| child == 4),
        "{:?}",
        batch.items
    );
    apply(
        &mut c,
        vec![style_op(3, &[("display", StyleValue::Str("flex"))])],
    );
    let shown = c.commit().unwrap();
    assert_eq!(inserts(&shown), [(3, 4, None)]);
}

/// A shown dialog moved into a hidden view leaves its place, and is
/// presented in the new one once that shows.
#[test]
fn a_dialog_moved_into_a_hidden_view_is_taken_off() {
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 3,
                tag: Tag::View,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 3,
                before: None,
            },
            Op::Create {
                id: 6,
                tag: Tag::View,
            },
            style_op(6, &[("display", StyleValue::Str("none"))]),
            Op::Insert {
                parent: ROOT_ID,
                child: 6,
                before: None,
            },
            Op::Create {
                id: 4,
                tag: Tag::Modal,
            },
            Op::Insert {
                parent: 3,
                child: 4,
                before: None,
            },
        ],
    );
    assert!(inserts(&c.commit().unwrap()).contains(&(3, 4, None)));
    apply(
        &mut c,
        vec![Op::Insert {
            parent: 6,
            child: 4,
            before: None,
        }],
    );
    let moved = c.commit().unwrap();
    assert!(
        moved
            .items
            .iter()
            .any(|i| matches!(i, MountItem::Remove { id } if *id == 4)),
        "{:?}",
        moved.items
    );
    assert!(!inserts(&moved).iter().any(|&(_, child, _)| child == 4));
    apply(
        &mut c,
        vec![style_op(6, &[("display", StyleValue::Str("flex"))])],
    );
    assert_eq!(inserts(&c.commit().unwrap()), [(6, 4, None)]);
}

#[test]
fn an_overlays_content_is_within_the_view_it_is_in() {
    use crate::tailwind::state::FOCUSED;
    // Regression: a popup's trigger (4) and the popup (an overlay in the
    // same view), whose native view is in the root view: the focus in the
    // popup was not within the view holding the trigger.
    let mut c = core();
    views(
        &mut c,
        &[
            (2, ROOT_ID, "opacity-50 focus-within:opacity-100"),
            (4, 2, ""),
        ],
    );
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 6,
                tag: Tag::Overlay,
            },
            Op::Insert {
                parent: 2,
                child: 6,
                before: None,
            },
        ],
    );
    views(&mut c, &[(8, 6, "")]);
    let batch = c.commit().unwrap();
    assert!(
        inserts(&batch).contains(&(ROOT_ID, 6, None)),
        "shown in the root view"
    );
    c.set_states(8, FOCUSED);
    let batch = c.commit().unwrap();
    assert_eq!(view_style_of(&batch, 2).unwrap().opacity, 1.0);
    // From the popup to the trigger: still within, nothing sent.
    c.set_states(4, FOCUSED);
    c.set_states(8, 0);
    assert!(c.commit().is_none());
    assert!(c.has_focus_within(2) && !c.has_focus_within(6));
}

/// Menu and tray icons load what the check granted, as an `<Image>`
/// does: one the app's capabilities do not grant is dropped.
#[test]
fn menu_and_tray_icons_load_what_the_check_granted() {
    use crate::desktop::{DesktopCommand, MenuAction, MenuItem, Tray};
    let icon = |uri: &str| {
        Some(ImageSource {
            uri: uri.into(),
            ..Default::default()
        })
    };
    let action = |uri: &str| {
        MenuItem::Action(MenuAction {
            id: 1,
            label: "A".into(),
            shortcut: None,
            enabled: true,
            checked: None,
            role: None,
            when: Default::default(),
            icon: icon(uri),
            symbol: None,
            destructive: false,
            subtitle: None,
        })
    };
    let items = || -> Arc<[MenuItem]> {
        vec![
            action("https://cdn.example.com/a.png"),
            MenuItem::Submenu {
                label: "S".into(),
                enabled: true,
                items: vec![action("https://evil.example/b.png")],
                icon: icon("https://evil.example/c.png"),
                symbol: None,
                subtitle: None,
                inline: false,
            },
        ]
        .into()
    };
    let icons = |items: &[MenuItem]| {
        let mut out = Vec::new();
        MenuItem::each_icon(items, &mut |i| out.push(i.uri.to_string()));
        out
    };
    let mut c = core();
    c.set_access(Arc::new(crate::access::Access {
        declared: crate::access::Capabilities::from_json(
            &serde_json::json!({ "network": { "hosts": ["cdn.example.com"] } }),
        )
        .unwrap(),
        granted: None,
    }));
    let mut menu = DesktopCommand::SetMenu(Some(items()));
    c.check_menu_icons(&mut menu);
    let DesktopCommand::SetMenu(Some(checked)) = &menu else {
        unreachable!()
    };
    assert_eq!(icons(checked), ["https://cdn.example.com/a.png"]);
    let mut tray = DesktopCommand::SetTray(Some(Tray {
        icon: icon("https://evil.example/t.png"),
        menu: items(),
        ..Default::default()
    }));
    c.check_menu_icons(&mut tray);
    let DesktopCommand::SetTray(Some(checked)) = &tray else {
        unreachable!()
    };
    assert_eq!(checked.icon, None);
    assert_eq!(icons(&checked.menu), ["https://cdn.example.com/a.png"]);
    let Prop::ContextMenu(Some(checked)) =
        c.check_prop(0, Prop::ContextMenu(Some(items().to_vec())))
    else {
        unreachable!()
    };
    assert_eq!(icons(&checked), ["https://cdn.example.com/a.png"]);
    // Without capabilities every icon loads as written.
    c.set_access(Arc::default());
    let mut menu = DesktopCommand::SetMenu(Some(items()));
    c.check_menu_icons(&mut menu);
    let DesktopCommand::SetMenu(Some(checked)) = &menu else {
        unreachable!()
    };
    assert_eq!(icons(checked).len(), 3);
}

/// A notification's icon loads what the check granted too; one refused
/// leaves the notification without it.
#[test]
fn a_notification_icon_loads_what_the_check_granted() {
    use crate::notifications::Notification;
    let shown = |c: &mut Core<FakeEngine>, uri: &str| {
        let mut notification = Notification::new("a", "T", "B").icon(uri.to_owned());
        c.resolve_notification_icon(&mut notification);
        assert_eq!(notification.title, "T");
        notification.icon.map(|i| i.uri.to_string())
    };
    let (granted, refused) = (
        "https://cdn.example.com/a.png",
        "https://evil.example/a.png",
    );
    let mut c = core();
    assert_eq!(shown(&mut c, refused).as_deref(), Some(refused));
    c.set_access(Arc::new(crate::access::Access {
        declared: crate::access::Capabilities::from_json(
            &serde_json::json!({ "network": { "hosts": ["cdn.example.com"] } }),
        )
        .unwrap(),
        granted: None,
    }));
    assert_eq!(shown(&mut c, granted).as_deref(), Some(granted));
    assert_eq!(shown(&mut c, refused), None);
    // An asset in several densities loads the one for the screen.
    c.set_environment(crate::element::Environment {
        pixel_ratio: 2.0,
        ..Default::default()
    });
    let mut notification = Notification::new("a", "T", "").icon(crate::element::ImageAsset {
        url: "asset:/ada.png",
        size: Size::new(px(8.0), px(8.0)),
        scales: &[1.0, 2.0],
    });
    c.resolve_notification_icon(&mut notification);
    let icon = notification.icon.expect("an icon");
    assert_eq!(&*icon.uri, "asset:/ada@2x.png");
    assert!(icon.scales.is_empty());
}

#[test]
fn context_menus_reach_rust_listeners_with_their_positions() {
    use crate::prelude::*;
    #[component]
    fn Row() -> impl IntoElement {
        let at = signal(String::new());
        view()
            .on_context_menu(move |e: &ContextMenuEvent| {
                at.set(format!(
                    "{} {} {} {}",
                    e.position.x.0, e.position.y.0, e.page_position.x.0, e.page_position.y.0
                ))
            })
            .child(text(move || at.get()))
    }
    let mut c = core();
    c.mount_root(&crate::element::Root::of::<Row>());
    let batch = c.commit().unwrap();
    let host = batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::Events { id, events } if events.contains(EventKind::ContextMenu) => {
                Some(*id)
            }
            _ => None,
        })
        .expect("the listening view mounts ContextMenu in its event mask");
    let event = crate::ContextMenuEvent {
        position: point(px(4.0), px(5.0)),
        page_position: point(px(14.0), px(25.0)),
        pointer_type: Some(crate::PointerType::Mouse),
        ..Default::default()
    };
    assert!(c.component_event(
        host,
        EventKind::ContextMenu,
        &EventPayload::ContextMenu(event)
    ));
    let delivered = c.commit().unwrap();
    assert!(delivered.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "4 5 14 25")));
}

#[test]
fn an_overlay_released_before_sync_leaves_no_dirty_flags() {
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 4,
                tag: Tag::Overlay,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 4,
                before: None,
            },
            Op::Release { id: 4 },
        ],
    );
    c.commit();
    assert!(!c.overlay_state.hosts_dirty);
    assert!(!c.overlay_state.listeners_dirty);
}

#[test]
fn nested_overlays_follow_their_overlay_ancestors_host() {
    let mut c = core();
    add(&mut c, 4, Tag::Overlay, ROOT_ID, &[]);
    add(&mut c, 6, Tag::Overlay, 4, &[]);
    let batch = c.commit().unwrap();
    assert!(inserts(&batch).contains(&(ROOT_ID, 4, None)));
    assert!(inserts(&batch).contains(&(ROOT_ID, 6, None)));
    assert_eq!(c.overlay_state.shown, 2);

    // Out of the tree, both leave their native host; back in, the outer
    // one is in before the inner one that follows its host.
    apply(
        &mut c,
        vec![Op::Remove {
            parent: ROOT_ID,
            child: 4,
        }],
    );
    let batch = c.commit().unwrap();
    for id in [4, 6] {
        assert!(
            batch
                .items
                .iter()
                .any(|i| matches!(i, MountItem::Remove { id: at } if *at == id)),
            "missing Remove for {id}"
        );
    }
    assert_eq!(c.overlay_state.shown, 0);
    apply(
        &mut c,
        vec![Op::Insert {
            parent: ROOT_ID,
            child: 4,
            before: None,
        }],
    );
    let batch = c.commit().unwrap();
    let at = batch.items.iter().filter_map(|i| match i {
        MountItem::Insert { child, .. } => Some(*child),
        _ => None,
    });
    let position = |id| at.clone().position(|child| child == id);
    assert!(position(4).is_some());
    assert!(position(6).is_some());
    assert!(position(4) < position(6));
    assert_eq!(c.overlay_state.shown, 2);
}

#[test]
fn depth_ordered_overlay_sync_covers_independent_overlays() {
    let mut c = core();
    // A depth-two hint inside two shown overlays.
    add(&mut c, 2, Tag::Overlay, ROOT_ID, &[]);
    add(&mut c, 4, Tag::Overlay, 2, &[]);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 14,
                tag: Tag::Overlay,
            },
            overlay_prop(
                14,
                crate::OverlayProp::Hint(Some(std::time::Duration::from_millis(300))),
            ),
            Op::Insert {
                parent: 4,
                child: 14,
                before: None,
            },
            // A detached chain, its inner overlay created first: the sync's
            // depth order, not creation order, opens the outer one first.
            Op::Create {
                id: 22,
                tag: Tag::Overlay,
            },
            Op::Create {
                id: 20,
                tag: Tag::Overlay,
            },
            Op::Insert {
                parent: 20,
                child: 22,
                before: None,
            },
        ],
    );
    c.commit();

    apply(
        &mut c,
        vec![
            overlay_prop(14, crate::OverlayProp::Open(Some(true))),
            Op::Insert {
                parent: ROOT_ID,
                child: 20,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    let inserts: Vec<NodeId> = batch
        .items
        .iter()
        .filter_map(|i| match i {
            MountItem::Insert { child, .. } if matches!(child, 14 | 20 | 22) => Some(*child),
            _ => None,
        })
        .collect();
    assert_eq!(inserts, [20, 22, 14]);
}

#[test]
fn hiding_the_last_anchored_overlay_clears_its_native_anchor() {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(
        &mut c,
        4,
        Tag::Overlay,
        ROOT_ID,
        &[("width", Number(20.0)), ("height", Number(20.0))],
    );
    apply(
        &mut c,
        vec![overlay_prop(
            4,
            crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
        )],
    );
    c.commit();
    let key = c.key(4).unwrap();
    assert!(c.overlay(key).is_some_and(|s| s.native_anchor.is_some()));
    assert_eq!(c.overlay_state.shown, 1);

    apply(
        &mut c,
        vec![Op::Remove {
            parent: ROOT_ID,
            child: 4,
        }],
    );
    let batch = c.commit().unwrap();
    assert_eq!(c.overlay_state.shown, 0);
    assert!(c.overlay(key).is_some_and(|s| s.native_anchor.is_none()));
    assert!(
        batch.items.iter().any(|i| matches!(
            i,
            MountItem::ViewProps { id, props } if *id == 4 && props.overlay_anchor.is_none()
        )),
        "the clearing props go out before the overlay is removed"
    );
    assert!(
        batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::Remove { id } if *id == 4)),
        "the hidden overlay leaves its host"
    );
}

#[test]
fn overlays_show_in_their_root_view_above_its_children() {
    use StyleValue::Number;
    let mut c = core();
    // A clipping box with an overlay deep inside.
    add(
        &mut c,
        2,
        Tag::View,
        ROOT_ID,
        &[
            ("height", Number(100.0)),
            ("overflow", StyleValue::Str("hidden")),
        ],
    );
    add(&mut c, 4, Tag::View, 2, &[("padding", Number(5.0))]);
    add(
        &mut c,
        6,
        Tag::Overlay,
        4,
        &[("left", Number(10.0)), ("top", Number(300.0))],
    );
    add(
        &mut c,
        8,
        Tag::View,
        6,
        &[("width", Number(50.0)), ("height", Number(20.0))],
    );
    let batch = c.commit().unwrap();
    let creates = batch.items.iter().find_map(|i| match i {
        MountItem::Create { id: 6, kind } => Some(*kind),
        _ => None,
    });
    assert_eq!(creates, Some(ViewKind::View));
    let ins = inserts(&batch);
    assert!(ins.contains(&(ROOT_ID, 6, None)), "{ins:?}");
    assert!(!ins.iter().any(|&(p, c, _)| p == 4 && c == 6));
    assert!(ins.contains(&(6, 8, None)));
    // `position: fixed` in the root view, out of its parent's layout.
    assert_eq!(frame_of(&batch, 6), Some(rect(10.0, 300.0, 50.0, 20.0)));
    assert_eq!(frame_of(&batch, 4), Some(rect(0.0, 0.0, 320.0, 10.0)));
    // Measured in the root view.
    let m = c.measure(8).unwrap();
    assert_eq!(m.page, point(px(10.0), px(300.0)));

    // The root view's children go below the overlays.
    add(&mut c, 10, Tag::View, ROOT_ID, &[("height", Number(10.0))]);
    let batch = c.commit().unwrap();
    assert_eq!(inserts(&batch), vec![(ROOT_ID, 10, Some(6))]);

    // Out of the tree: out of the root view; back in: on top.
    add(&mut c, 12, Tag::Overlay, ROOT_ID, &[]);
    c.commit().unwrap();
    apply(
        &mut c,
        vec![Op::Remove {
            parent: ROOT_ID,
            child: 2,
        }],
    );
    let batch = c.commit().unwrap();
    assert!(
        batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::Remove { id: 6 }))
    );
    apply(
        &mut c,
        vec![Op::Insert {
            parent: ROOT_ID,
            child: 2,
            before: Some(10),
        }],
    );
    let batch = c.commit().unwrap();
    let ins = inserts(&batch);
    assert!(ins.contains(&(ROOT_ID, 2, Some(10))), "{ins:?}");
    assert!(ins.contains(&(ROOT_ID, 6, None)), "{ins:?}");
    assert_eq!(c.overlays.last().map(|&k| c.nodes[k as usize].id), Some(6));
    // Released with its parent's subtree.
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: ROOT_ID,
                child: 2,
            },
            Op::Release { id: 6 },
        ],
    );
    let batch = c.commit().unwrap();
    assert!(
        batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::Delete { id: 6 }))
    );
    assert_eq!(c.overlays.len(), 1);
    // `display: none` around it hides it.
    add(&mut c, 14, Tag::View, ROOT_ID, &[]);
    add(&mut c, 16, Tag::Overlay, 14, &[]);
    c.commit().unwrap();
    apply(
        &mut c,
        vec![style_op(14, &[("display", StyleValue::Str("none"))])],
    );
    let batch = c.commit().unwrap();
    assert!(
        batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::Remove { id: 16 }))
    );
}

#[test]
fn shown_overlays_go_in_the_tab_order_after_what_comes_before_them() {
    use StyleValue::Number;

    use crate::TabAfter::View;
    let mut c = core();
    let sized = [("height", Number(10.0))];
    // A popover: its trigger (with a label), a backdrop overlay, then the
    // popup overlay with a field; a button after the popover.
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    add(&mut c, 4, Tag::View, 2, &sized);
    add(&mut c, 6, Tag::View, 4, &sized);
    add(&mut c, 8, Tag::Overlay, 2, &[]);
    add(&mut c, 10, Tag::Overlay, 2, &[]);
    add(&mut c, 12, Tag::View, 10, &sized);
    add(&mut c, 14, Tag::View, ROOT_ID, &sized);
    let batch = c.commit().unwrap();
    assert!(inserts(&batch).contains(&(ROOT_ID, 10, None)));
    // After the trigger's label, not the backdrop.
    assert_eq!(tab_after_in(&batch, 10), Some(Some(View(6))));
    assert_eq!(tab_after_in(&batch, 8), Some(Some(View(6))));
    // A commit that changes nothing around them mounts nothing.
    apply(&mut c, vec![style_op(14, &[("height", Number(12.0))])]);
    let batch = c.commit().unwrap();
    assert_eq!(tab_after_in(&batch, 10), None);
    // A view inserted between the trigger and the popup: after it.
    add(&mut c, 16, Tag::View, 2, &sized);
    apply(
        &mut c,
        vec![Op::Insert {
            parent: 2,
            child: 16,
            before: Some(8),
        }],
    );
    let batch = c.commit().unwrap();
    assert_eq!(tab_after_in(&batch, 10), Some(Some(View(16))));
    // Nothing before it in its parent: after the parent.
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: 2,
                child: 4,
            },
            Op::Remove {
                parent: 2,
                child: 16,
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(tab_after_in(&batch, 10), Some(Some(View(2))));
    // A menu (a list moving the focus with its own keys) keeps its place.
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 18,
                tag: Tag::Overlay,
            },
            Op::SetProp {
                id: 18,
                prop: Prop::Accessibility(AccessibilityProp::Role(crate::AccessibilityRole::Menu)),
            },
            Op::Insert {
                parent: 2,
                child: 18,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert!(inserts(&batch).contains(&(ROOT_ID, 18, None)));
    assert_eq!(tab_after_in(&batch, 18).flatten(), None);
}

/// A list keeps cells that show no row, and recycles the others out of
/// their rows' order: an overlay after one goes after the list, whichever
/// cell shows its last row, and a scroll sends it nothing (#8760).
#[test]
fn an_overlay_after_a_list_follows_all_its_rows_in_the_tab_order() {
    use crate::TabAfter::{List, View};
    for parent in [false, true] {
        let mut c = core();
        page(&mut c, 100.0, &[3]);
        let ops = match parent {
            // The page's footer is not in the way.
            true => vec![Op::Remove {
                parent: 2,
                child: 9,
            }],
            false => {
                let own = Prop::ListViewport(crate::ListViewport::Own);
                vec![
                    Op::SetProp { id: 4, prop: own },
                    style_op(4, &[("height", StyleValue::Number(300.0))]),
                    Op::Remove {
                        parent: 2,
                        child: 9,
                    },
                ]
            }
        };
        apply(&mut c, ops);
        // The overlay is beside the view around the list.
        add(&mut c, 20, Tag::Overlay, ROOT_ID, &[]);
        let (mut next_id, mut cells) = (100, Vec::new());
        let mut settle = |c: &mut Core<FakeEngine>| {
            let mut told = Vec::new();
            loop {
                told.extend(c.commit().and_then(|batch| tab_after_in(&batch, 20)));
                if render_binds(c, &mut next_id, &mut cells, 50.0) == 0 {
                    return told;
                }
            }
        };
        assert_eq!(settle(&mut c), [Some(List(4))]);
        // Rows go and come, and the list scrolls: nothing to tell.
        for (at, removed, added) in [(2, 1, 0), (0, 1, 0), (1, 0, 999)] {
            let prop = Prop::Splice(at, removed, added);
            apply(&mut c, vec![Op::SetProp { id: 4, prop }]);
            assert!(settle(&mut c).is_empty());
        }
        for y in [600.0, 640.0, 300.0, 2400.0, 0.0] {
            let scroller = if parent { 2 } else { 4 };
            c.set_scroll_offset(scroller, point(px(0.0), px(y)), u32::MAX);
            assert!(settle(&mut c).is_empty());
        }
        let row = cell_showing(&c, 4, 0);
        add(&mut c, 21, Tag::View, row, &[]);
        add(&mut c, 22, Tag::Overlay, row, &[]);
        let batch = c.commit().unwrap();
        assert_eq!(tab_after_in(&batch, 22), Some(Some(View(21))));
        assert_eq!(tab_after_in(&batch, 20), None);
        // A view after the list comes between.
        add(&mut c, 23, Tag::View, 2, &[]);
        let batch = c.commit().unwrap();
        assert_eq!(tab_after_in(&batch, 20), Some(Some(View(23))));
    }
}

#[test]
fn overlays_held_to_the_room_they_were_told_flip_at_their_natural_size() {
    use StyleValue::Number;
    let mut c = core();
    // Up to the window's edges: no snap margin.
    c.set_snap_to_window_margin(crate::geometry::px(0.0));
    // A trigger low in a 320 × 480 screen: 56 points below it (less the
    // offset), 376 above.
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(380.0))]);
    add(
        &mut c,
        6,
        Tag::View,
        ROOT_ID,
        &[("width", Number(80.0)), ("height", Number(40.0))],
    );
    add(&mut c, 10, Tag::Overlay, 6, &[]);
    add(
        &mut c,
        12,
        Tag::View,
        10,
        &[("width", Number(120.0)), ("height", Number(40.0))],
    );
    apply(
        &mut c,
        vec![
            overlay_prop(
                10,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(6)),
            ),
            overlay_prop(10, crate::OverlayProp::Align(crate::overlay::Align::Start)),
            overlay_prop(10, crate::OverlayProp::Offset(px(4.0))),
            Op::Listen {
                id: 10,
                event: EventKind::Position,
                enabled: true,
            },
        ],
    );
    // It fits below: there.
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(0.0, 424.0, 120.0, 40.0)));
    let events = js_events(&mut c);
    let (placement, room) = told_room(&events, 10).expect("onPosition");
    assert_eq!(placement, "bottom");
    assert_eq!(room.height, px(56.0));
    // The app holds it to that room (a list scrolling past it), as
    // `nsh-base`'s popups do.
    apply(&mut c, vec![style_op(10, &[("maxHeight", Number(56.0))])]);
    // Its 40 points fit under that: nothing moves, so maybe no batch.
    c.commit();
    // The core sees it held to the room it was told: its max height is
    // that room, the one the last `onPosition` carried.
    let key = c.key(10).unwrap();
    let state = c.overlay(key).expect("overlay");
    assert_eq!(state.told.map(|t| t.height), Some(px(56.0)));
    let layout = c.nodes[key as usize].layout.expect("laid out");
    assert_eq!(
        c.layout.style(layout).max_size.height,
        taffy::LengthPercentageAuto::length(56.0)
    );
    // Its content grows past the room below, fitting above: it goes
    // above, at its whole height once the app gives it the room there.
    apply(
        &mut c,
        vec![style_op(
            12,
            &[("width", Number(120.0)), ("height", Number(300.0))],
        )],
    );
    let batch = c.commit().unwrap();
    // Measured without the room it was told: its natural 300 points.
    let state = c.overlay(key).expect("overlay");
    assert_eq!(state.natural, Some(px(300.0)));
    assert_eq!(frame_of(&batch, 10).map(|f| f.origin.y), Some(px(76.0)));
    let events = js_events(&mut c);
    let (placement, room) = told_room(&events, 10).expect("onPosition");
    assert_eq!(placement, "top");
    assert_eq!(room.height, px(376.0));
    apply(&mut c, vec![style_op(10, &[("maxHeight", Number(376.0))])]);
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(0.0, 76.0, 120.0, 300.0)));
    // Taller than either side's room: the larger one, above, limited to
    // it (the app's max height), from the top of the screen.
    apply(
        &mut c,
        vec![style_op(
            12,
            &[("width", Number(120.0)), ("height", Number(450.0))],
        )],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(0.0, 0.0, 120.0, 376.0)));
    let events = js_events(&mut c);
    assert!(told_room(&events, 10).is_none_or(|(placement, _)| placement == "top"));
    // Short again: it stays above while it fits there (the side asked for
    // has no room for it), at its own height.
    apply(
        &mut c,
        vec![style_op(
            12,
            &[("width", Number(120.0)), ("height", Number(100.0))],
        )],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(0.0, 276.0, 120.0, 100.0)));
}

#[test]
fn closing_anchored_overlay_keeps_its_side_while_resizing_until_reopened() {
    use StyleValue::Number;

    use crate::{OverlayProp, overlay::OverlayAnchor};

    let mut c = core();
    c.set_overlay_area(Some(rect(0.0, 0.0, 320.0, 480.0)));
    add(&mut c, 2, Tag::Overlay, ROOT_ID, &[]);
    add(
        &mut c,
        4,
        Tag::View,
        2,
        &[("width", Number(120.0)), ("height", Number(100.0))],
    );
    apply(
        &mut c,
        vec![overlay_prop(
            2,
            OverlayProp::Anchor(OverlayAnchor::Point(point(px(160.0), px(440.0)))),
        )],
    );
    let batch = c.commit().unwrap();
    // Default placement is Bottom, flipped to Top because 100pt does not fit below y=440.
    assert_eq!(frame_of(&batch, 2), Some(rect(100.0, 340.0, 120.0, 100.0)));

    // Shrinking while closing stays on Top anchored at y=440 instead of flipping below.
    apply(
        &mut c,
        vec![
            overlay_prop(2, OverlayProp::Closing(true)),
            style_op(4, &[("width", Number(120.0)), ("height", Number(20.0))]),
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 2), Some(rect(100.0, 420.0, 120.0, 20.0)));

    // Growing while closing expands upward above y=440 rather than covering the trigger.
    apply(
        &mut c,
        vec![style_op(
            4,
            &[("width", Number(120.0)), ("height", Number(200.0))],
        )],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 2), Some(rect(100.0, 240.0, 120.0, 200.0)));

    // Reopening lets placement choose sides normally again.
    apply(
        &mut c,
        vec![
            overlay_prop(2, OverlayProp::Closing(false)),
            style_op(4, &[("width", Number(120.0)), ("height", Number(20.0))]),
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 2), Some(rect(100.0, 440.0, 120.0, 20.0)));
}

#[test]
fn closing_anchored_overlay_keeps_last_anchor_when_trigger_is_removed() {
    use StyleValue::Number;

    use crate::{OverlayProp, overlay::OverlayAnchor};

    let mut c = core();
    c.set_overlay_area(Some(rect(0.0, 0.0, 320.0, 480.0)));
    add(
        &mut c,
        3,
        Tag::View,
        ROOT_ID,
        &[
            ("position", StyleValue::Str("absolute")),
            ("left", Number(120.0)),
            ("top", Number(440.0)),
            ("width", Number(80.0)),
            ("height", Number(20.0)),
        ],
    );
    add(&mut c, 2, Tag::Overlay, ROOT_ID, &[]);
    add(
        &mut c,
        4,
        Tag::View,
        2,
        &[("width", Number(120.0)), ("height", Number(100.0))],
    );
    apply(
        &mut c,
        vec![overlay_prop(2, OverlayProp::Anchor(OverlayAnchor::Node(3)))],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 2), Some(rect(100.0, 340.0, 120.0, 100.0)));

    apply(
        &mut c,
        vec![
            overlay_prop(2, OverlayProp::Closing(true)),
            Op::Remove {
                parent: ROOT_ID,
                child: 3,
            },
            style_op(4, &[("width", Number(120.0)), ("height", Number(20.0))]),
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 2), Some(rect(100.0, 420.0, 120.0, 20.0)));
}

#[test]
fn closing_unanchored_overlay_keeps_following_its_insets_and_size() {
    use StyleValue::Number;

    use crate::OverlayProp;

    let mut c = core();
    c.set_viewport(Size::new(px(320.0), px(480.0)));
    add(
        &mut c,
        2,
        Tag::Overlay,
        ROOT_ID,
        &[
            ("left", Number(0.0)),
            ("right", Number(0.0)),
            ("bottom", Number(200.0)),
        ],
    );
    add(
        &mut c,
        4,
        Tag::View,
        2,
        &[("width", Number(320.0)), ("height", Number(100.0))],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 2), Some(rect(0.0, 180.0, 320.0, 100.0)));

    // Docked panel with bottom: 200 -> 0 (keyboard leaving) while closing.
    apply(
        &mut c,
        vec![
            overlay_prop(2, OverlayProp::Closing(true)),
            style_op(
                2,
                &[
                    ("left", Number(0.0)),
                    ("right", Number(0.0)),
                    ("bottom", Number(0.0)),
                ],
            ),
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 2), Some(rect(0.0, 380.0, 320.0, 100.0)));

    // Docked panel at bottom: 0 whose content shrinks 100 -> 60 stays on the bottom edge.
    apply(
        &mut c,
        vec![style_op(
            4,
            &[("width", Number(320.0)), ("height", Number(60.0))],
        )],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 2), Some(rect(0.0, 420.0, 320.0, 60.0)));
}

#[test]
fn anchored_overlays_go_beside_their_anchor_and_follow_it() {
    use StyleValue::Number;
    let mut c = core();
    add(
        &mut c,
        2,
        Tag::Scroll,
        ROOT_ID,
        &[("height", Number(480.0))],
    );
    add(&mut c, 4, Tag::View, 2, &[("height", Number(100.0))]);
    add(
        &mut c,
        6,
        Tag::View,
        2,
        &[
            ("width", Number(80.0)),
            ("height", Number(40.0)),
            ("marginLeft", Number(20.0)),
        ],
    );
    add(&mut c, 8, Tag::View, 2, &[("height", Number(1000.0))]);
    add(&mut c, 10, Tag::Overlay, 6, &[]);
    add(
        &mut c,
        12,
        Tag::View,
        10,
        &[("width", Number(120.0)), ("height", Number(60.0))],
    );
    apply(
        &mut c,
        vec![
            overlay_prop(
                10,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(6)),
            ),
            overlay_prop(10, crate::OverlayProp::Align(crate::overlay::Align::Start)),
            overlay_prop(10, crate::OverlayProp::Offset(px(4.0))),
            Op::Listen {
                id: 10,
                event: EventKind::Position,
                enabled: true,
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(20.0, 144.0, 120.0, 60.0)));
    let events = js_events(&mut c);
    assert!(events.iter().any(|(id, kind, payload)| *id == 10
        && *kind == EventKind::Position
        && matches!(payload, EventPayload::Map(m) if m.contains(&("placement", PayloadValue::Str("bottom".into()))))));

    // The scroll view scrolled: it follows.
    c.set_scroll_offset(2, point(px(0.0), px(30.0)), 0);
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(20.0, 114.0, 120.0, 60.0)));
    // Near the bottom of the screen it goes above.
    c.set_scroll_offset(2, point(px(0.0), px(-300.0)), 0);
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(20.0, 336.0, 120.0, 60.0)));
    let events = js_events(&mut c);
    assert!(events.iter().any(|(_, kind, payload)| *kind == EventKind::Position
        && matches!(payload, EventPayload::Map(m) if m.contains(&("placement", PayloadValue::Str("top".into()))))));

    // Kept inside the safe area less the margin.
    c.set_scroll_offset(2, point(px(0.0), px(0.0)), 0);
    c.set_safe_area(EdgeInsets {
        left: px(30.0),
        ..EdgeInsets::default()
    });
    apply(
        &mut c,
        vec![overlay_prop(10, crate::OverlayProp::Margin(px(8.0)))],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10).map(|f| f.origin.x), Some(px(38.0)));

    // A point anchor.
    apply(
        &mut c,
        vec![overlay_prop(
            10,
            crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Point(point(
                px(200.0),
                px(50.0),
            ))),
        )],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(192.0, 54.0, 120.0, 60.0)));

    // A box anchor (an input's caret): below its bottom.
    apply(
        &mut c,
        vec![overlay_prop(
            10,
            crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Bounds(rect(
                200.0, 50.0, 1.0, 20.0,
            ))),
        )],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(192.0, 74.0, 120.0, 60.0)));
}

#[test]
fn anchored_overlays_go_within_the_area_the_platform_shows_them_in() {
    use StyleValue::Number;
    // A 320 × 480 root, 100 points from the left of a 1280 × 800 window and
    // 50 from its top (the web's `overlays: "viewport"`), with a 40 point
    // trigger near its bottom, 120 points from its left.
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
                event: EventKind::PressOutside,
                enabled: true,
            },
        ],
    );
    // In the root view: no room below, above it, and wider than the root,
    // from the margin.
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(8.0, 220.0, 360.0, 200.0)));

    // Over the window: below the trigger, past the root's bottom, and
    // from the trigger's start, past the root's right edge.
    c.set_overlay_area(Some(rect(-100.0, -50.0, 1280.0, 800.0)));
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(120.0, 460.0, 360.0, 200.0)));

    // The page moved the root down to 300 points from the window's top:
    // no room below in the window, above it.
    c.set_overlay_area(Some(rect(-100.0, -300.0, 1280.0, 800.0)));
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(120.0, 220.0, 360.0, 200.0)));

    // Near the window's right edge: kept inside it less the margin.
    c.set_overlay_area(Some(rect(-900.0, -50.0, 1280.0, 800.0)));
    let batch = c.commit().unwrap();
    assert_eq!(
        frame_of(&batch, 10).map(|f| f.origin.x),
        Some(px(380.0 - 360.0 - 8.0))
    );

    // A press on the page around the root: outside the overlay.
    js_events(&mut c);
    let pressed = c.presses_beyond_root(point(px(500.0), px(-20.0)));
    assert_eq!(pressed.len(), 1);
    assert_eq!(pressed[0].0, 10);

    // A press a view's native content took (a web view's page): outside
    // the overlay on another view, inside it on its anchor or its content.
    let page = point(px(10.0), px(10.0));
    let pressed = c.presses_on_native(2, page);
    assert_eq!(pressed.len(), 1);
    assert_eq!(pressed[0].0, 10);
    assert!(c.presses_on_native(4, page).is_empty());
    assert!(c.presses_on_native(12, page).is_empty());

    // Back to the root view.
    c.set_overlay_area(None);
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(8.0, 220.0, 360.0, 200.0)));
}

#[test]
fn anchored_overlays_keep_clear_of_the_software_keyboard() {
    use StyleValue::{Number, Str};
    // A 320 × 480 root with a 34 point bottom safe area, and a 40 point
    // trigger 240 points from its top.
    let mut c = core();
    c.set_environment(env_with_keyboard(0.0, 250.0));
    c.set_safe_area(EdgeInsets {
        bottom: px(34.0),
        ..EdgeInsets::default()
    });
    add(
        &mut c,
        4,
        Tag::View,
        ROOT_ID,
        &[
            ("width", Number(80.0)),
            ("height", Number(40.0)),
            ("marginTop", Number(240.0)),
        ],
    );
    // A popover below the trigger, and one as tall as its room lets it be.
    add(&mut c, 10, Tag::Overlay, 4, &[]);
    add(
        &mut c,
        12,
        Tag::View,
        10,
        &[("width", Number(120.0)), ("height", Number(150.0))],
    );
    add(&mut c, 20, Tag::Overlay, 4, &[("maxHeight", Str("100%"))]);
    add(
        &mut c,
        22,
        Tag::View,
        20,
        &[("width", Number(120.0)), ("height", Number(600.0))],
    );
    for id in [10, 20] {
        apply(
            &mut c,
            vec![
                overlay_prop(
                    id,
                    crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(4)),
                ),
                overlay_prop(id, crate::OverlayProp::Align(crate::overlay::Align::Start)),
                overlay_prop(id, crate::OverlayProp::Margin(px(8.0))),
            ],
        );
    }
    // Room below the trigger above the safe area: there.
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(8.0, 280.0, 120.0, 150.0)));
    assert_eq!(
        frame_of(&batch, 20).map(|f| f.size.height),
        Some(px(480.0 - 34.0 - 16.0))
    );

    // The keyboard comes up 200 points (the safe area under it included):
    // no room left below the trigger above it, so the popover flips above,
    // and the tall one gets only the room above the keyboard.
    c.set_environment(env_with_keyboard(200.0, 250.0));
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(8.0, 90.0, 120.0, 150.0)));
    assert_eq!(
        frame_of(&batch, 20).map(|f| f.size.height),
        Some(px(480.0 - 200.0 - 16.0))
    );
    let room = c.nodes[c.key(20).unwrap() as usize].frame;
    assert!(room.bottom() <= px(480.0 - 200.0 - 8.0), "{room:?}");
    // It moves with the keyboard's own motion.
    assert!(
        matches!(
            &batch.items[0],
            MountItem::LayoutAnimation(crate::LayoutAnimation {
                update: Some(t), .. }) if t.curve == crate::LayoutCurve::Keyboard
        ),
        "{:?}",
        batch.items
    );

    // The keyboard goes: back below the trigger.
    c.set_environment(env_with_keyboard(0.0, 250.0));
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(8.0, 280.0, 120.0, 150.0)));
    assert_eq!(
        frame_of(&batch, 20).map(|f| f.size.height),
        Some(px(480.0 - 34.0 - 16.0))
    );
}

#[test]
fn an_anchored_overlay_wider_than_its_room_wraps_within_the_margin() {
    use StyleValue::Number;
    let mut c = core();
    add(
        &mut c,
        2,
        Tag::View,
        ROOT_ID,
        &[
            ("width", Number(80.0)),
            ("height", Number(40.0)),
            ("marginLeft", Number(120.0)),
        ],
    );
    // A popup of a long paragraph: as wide as its root view (320) would
    // let it be, and wider than the room it keeps from the edges. Its
    // words wrap; one word that long would keep its width, as CSS's
    // fit-content keeps a box's longest word.
    add(&mut c, 10, Tag::Overlay, 2, &[]);
    add(&mut c, 12, Tag::Text, 10, &[]);
    apply(
        &mut c,
        vec![
            Op::CreateText {
                id: 13,
                text: "xxx ".repeat(20),
            },
            Op::Insert {
                parent: 12,
                child: 13,
                before: None,
            },
            overlay_prop(
                10,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
            ),
            overlay_prop(10, crate::OverlayProp::Margin(px(8.0))),
            Op::Listen {
                id: 10,
                event: EventKind::Position,
                enabled: true,
            },
        ],
    );
    let batch = c.commit().unwrap();
    // Laid out in the room it is placed in: 8 from either edge, its text
    // wrapped to that width (640 wide: three lines of 304).
    assert_eq!(frame_of(&batch, 10), Some(rect(8.0, 40.0, 304.0, 48.0)));

    // The safe area narrows that room: laid out again in it.
    c.set_safe_area(EdgeInsets {
        left: px(30.0),
        right: px(10.0),
        ..EdgeInsets::default()
    });
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(38.0, 40.0, 264.0, 48.0)));

    // So does a larger margin.
    c.set_safe_area(EdgeInsets::default());
    apply(
        &mut c,
        vec![overlay_prop(10, crate::OverlayProp::Margin(px(20.0)))],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(20.0, 40.0, 280.0, 48.0)));

    // Without an anchor it is a `position: fixed` box of the whole root
    // view, margin or not.
    apply(
        &mut c,
        vec![
            overlay_prop(
                10,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::None),
            ),
            style_op(
                10,
                &[
                    ("left", Number(0.0)),
                    ("right", Number(0.0)),
                    ("bottom", Number(0.0)),
                ],
            ),
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 10), Some(rect(0.0, 448.0, 320.0, 32.0)));
}

#[test]
fn a_framed_terminal_popup_keeps_its_frame_within_the_margin() {
    use StyleValue::{Number, Str};
    let mut c = core();
    c.set_environment(crate::element::Environment {
        cell: Some(crate::geometry::size_pt(8.0, 16.0)),
        dark: true,
        ..Default::default()
    });
    add(
        &mut c,
        2,
        Tag::View,
        ROOT_ID,
        &[
            ("width", Number(80.0)),
            ("height", Number(32.0)),
            ("marginLeft", Number(120.0)),
        ],
    );
    // A popup with a fill and no border, which a terminal frames one Cell
    // outside its box, holding a paragraph wider than the room it keeps
    // from the edges (8…312).
    add(
        &mut c,
        10,
        Tag::Overlay,
        2,
        &[("backgroundColor", Str("#25262a"))],
    );
    add(&mut c, 12, Tag::Text, 10, &[]);
    apply(
        &mut c,
        vec![
            Op::CreateText {
                id: 13,
                text: "x".repeat(80),
            },
            Op::Insert {
                parent: 12,
                child: 13,
                before: None,
            },
            overlay_prop(
                10,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
            ),
            overlay_prop(10, crate::OverlayProp::Margin(px(8.0))),
        ],
    );
    let batch = c.commit().unwrap();
    let f = frame_of(&batch, 10).expect("the popup's frame");
    // Its text wraps within the frame's room (36 of the area's 38 Cells),
    // and the frame, a Cell each side of the box, stays within the area.
    assert!(f.size.width.0 <= 288.0, "wrapped within its frame: {f:?}");
    assert!(
        f.origin.x.0 - 8.0 >= 8.0,
        "the frame starts at the margin: {f:?}"
    );
    assert!(
        f.origin.x.0 + f.size.width.0 + 8.0 <= 312.0,
        "the frame ends at the margin: {f:?}"
    );
}

#[test]
fn overlays_hear_presses_outside_and_cancel_from_the_top() {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(&mut c, 4, Tag::Overlay, 2, &[]);
    add(&mut c, 6, Tag::Overlay, 4, &[]);
    apply(
        &mut c,
        vec![
            overlay_prop(
                4,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
            ),
            Op::Listen {
                id: 4,
                event: EventKind::PressOutside,
                enabled: true,
            },
            Op::Listen {
                id: 4,
                event: EventKind::Cancel,
                enabled: true,
            },
            Op::Listen {
                id: 6,
                event: EventKind::Cancel,
                enabled: true,
            },
        ],
    );
    let batch = c.commit().unwrap();
    // The overlays, the anchor and the root listen to touches.
    for id in [ROOT_ID, 2, 4, 6] {
        let events = batch.items.iter().find_map(|i| match i {
            MountItem::Events { id: i, events } if *i == id => Some(*events),
            _ => None,
        });
        assert!(events.is_some_and(|e| e.contains(EventKind::Touch)), "{id}");
    }
    // Escape is bound, back listened to.
    let keymap = batch.items.iter().find_map(|i| match i {
        MountItem::Keymap(k) => Some(k.clone()),
        _ => None,
    });
    assert!(keymap.is_some_and(|k| k.bindings().iter().any(|b| b.id == overlay::ESCAPE_BINDING)));
    js_events(&mut c);

    for (path, outside) in [
        (vec![ROOT_ID], true),
        (vec![2, ROOT_ID], false),
        (vec![4, ROOT_ID], false),
        (vec![6, ROOT_ID], false),
    ] {
        c.component_event(ROOT_ID, EventKind::Touch, &touch_down(path.clone()));
        let events = js_events(&mut c);
        let pressed = events
            .iter()
            .any(|(id, kind, _)| *id == 4 && *kind == EventKind::PressOutside);
        assert_eq!(pressed, outside, "{path:?}");
    }

    // The top one listening hears Escape and back.
    c.component_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(PayloadValue::Number(overlay::ESCAPE_BINDING as f64)),
    );
    c.commit();
    let events = js_events(&mut c);
    assert!(
        events.contains(&(6, EventKind::Cancel, EventPayload::None)),
        "{events:?}"
    );
    assert!(!events.iter().any(|(id, ..)| *id == 4));
    apply(
        &mut c,
        vec![Op::Listen {
            id: 6,
            event: EventKind::Cancel,
            enabled: false,
        }],
    );
    c.commit();
    assert!(c.component_event(ROOT_ID, EventKind::BackPress, &EventPayload::None));
    c.commit();
    let events = js_events(&mut c);
    assert!(
        events.contains(&(4, EventKind::Cancel, EventPayload::None)),
        "{events:?}"
    );

    // Closed: nothing is listened to any more.
    apply(
        &mut c,
        vec![Op::Remove {
            parent: 2,
            child: 4,
        }],
    );
    let batch = c.commit().unwrap();
    let root_events = batch.items.iter().find_map(|i| match i {
        MountItem::Events {
            id: ROOT_ID,
            events,
        } => Some(*events),
        _ => None,
    });
    assert!(root_events.is_some_and(|e| !e.contains(EventKind::Touch)));
}

#[test]
fn a_dialog_above_takes_escape_and_back_from_the_overlays_under_it() {
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    add(&mut c, 4, Tag::Overlay, 2, &[]);
    let listen = |id| Op::Listen {
        id,
        event: EventKind::Cancel,
        enabled: true,
    };
    apply(&mut c, vec![listen(4)]);
    let escape_bound = |c: &mut Core<FakeEngine>| -> Option<bool> {
        let batch = c.commit()?;
        batch.items.iter().rev().find_map(|i| match i {
            MountItem::Keymap(k) => {
                Some(k.bindings().iter().any(|b| b.id == overlay::ESCAPE_BINDING))
            }
            _ => None,
        })
    };
    assert_eq!(escape_bound(&mut c), Some(true));

    // A dialog opens: Escape and back are its own, the overlay under it
    // hears neither.
    add(&mut c, 10, Tag::Modal, ROOT_ID, &[]);
    add(&mut c, 12, Tag::View, 10, &[]);
    assert_eq!(escape_bound(&mut c), Some(false));
    js_events(&mut c);
    assert!(!c.overlay_cancel(ROOT_ID, true));
    assert!(js_events(&mut c).is_empty());

    // An overlay of the dialog's takes them, back from the dialog, which
    // listens to it for that overlay alone.
    let hears_back = |c: &Core<FakeEngine>, id| {
        let key = c.key(id).unwrap();
        c.nodes[key as usize]
            .mounted_events()
            .contains(EventKind::BackPress)
    };
    assert!(!hears_back(&c, 10));
    add(&mut c, 14, Tag::Overlay, 12, &[]);
    apply(&mut c, vec![listen(14)]);
    assert_eq!(escape_bound(&mut c), Some(true));
    assert!(hears_back(&c, 10) && !hears_back(&c, ROOT_ID));
    assert!(c.component_event(10, EventKind::BackPress, &EventPayload::None));
    c.commit();
    let events = js_events(&mut c);
    assert!(
        events.contains(&(14, EventKind::Cancel, EventPayload::None)),
        "{events:?}"
    );
    assert!(!events.iter().any(|(id, ..)| *id == 4), "{events:?}");

    // A dialog opened inside that one is on top of it.
    add(&mut c, 16, Tag::Modal, 12, &[]);
    assert_eq!(escape_bound(&mut c), Some(false));
    assert!(!hears_back(&c, 10) && !hears_back(&c, 16));
    // Its own overlay takes them: the dialogs around it are under it.
    add(&mut c, 18, Tag::Overlay, 16, &[]);
    apply(&mut c, vec![listen(18)]);
    assert_eq!(escape_bound(&mut c), Some(true));
    assert!(!hears_back(&c, 10) && hears_back(&c, 16));
    js_events(&mut c);
    assert!(c.overlay_cancel(16, true));
    let events = js_events(&mut c);
    assert!(
        events.contains(&(18, EventKind::Cancel, EventPayload::None)),
        "{events:?}"
    );

    // Both closed: the overlay under them hears Escape and back again.
    apply(
        &mut c,
        vec![Op::Remove {
            parent: ROOT_ID,
            child: 10,
        }],
    );
    // Bound all along: no new table.
    assert_ne!(escape_bound(&mut c), Some(false));
    assert!(hears_back(&c, ROOT_ID));
    c.component_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(PayloadValue::Number(overlay::ESCAPE_BINDING as f64)),
    );
    c.commit();
    let events = js_events(&mut c);
    assert!(
        events.contains(&(4, EventKind::Cancel, EventPayload::None)),
        "{events:?}"
    );
}

#[test]
fn escape_and_back_cancel_the_top_overlay_of_the_window_they_are_pressed_in() {
    use crate::{
        KeyCapture,
        desktop::{DesktopCommand, OpenWindow},
        keymap::{KeyMatch, Keymap, Keystroke},
        tailwind::state::FOCUSED,
    };
    // #5212: two windows of the app's own share one stack of shown
    // overlays. Escape pressed in window A goes to A's top overlay even
    // when B's was shown after it, and leaves B's open.
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        ..Default::default()
    });
    let open_window = |c: &mut Core<FakeEngine>, id: NodeId, name: &str| {
        add(c, id, Tag::Modal, ROOT_ID, &[]);
        let mut open = OpenWindow::default();
        open.options.id = name.into();
        c.apply(Op::Command {
            id,
            command: Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::new(open)))),
        })
        .unwrap();
        add(c, id + 2, Tag::View, id, &[]);
    };
    let show_overlay = |c: &mut Core<FakeEngine>, id: NodeId, parent: NodeId| {
        add(c, id, Tag::Overlay, parent, &[]);
        add(c, id + 2, Tag::View, id, &[]);
        apply(
            c,
            vec![Op::Listen {
                id,
                event: EventKind::Cancel,
                enabled: true,
            }],
        );
    };
    // The newest table of the next commits (one may need the windows'
    // roots mounted first).
    let table = |c: &mut Core<FakeEngine>| -> Option<std::sync::Arc<Keymap>> {
        let mut table = None;
        for _ in 0..3 {
            if let Some(batch) = c.commit() {
                table = batch
                    .items
                    .iter()
                    .rev()
                    .find_map(|i| match i {
                        MountItem::Keymap(k) => Some(k.clone()),
                        _ => None,
                    })
                    .or(table);
            }
        }
        table
    };
    let escape = Keystroke::parse_with("escape", false).unwrap();
    let fired = |table: &Keymap, window: NodeId| match table.find_in(window, escape, false, false) {
        KeyMatch::Fire(id) => Some(id),
        KeyMatch::None => None,
        other => panic!("{other:?}"),
    };
    let press = |c: &mut Core<FakeEngine>, binding: u32| {
        js_events(c);
        assert!(c.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(binding as f64)),
        ));
        c.commit();
        js_events(c)
    };
    let cancelled = |events: &[(NodeId, EventKind, EventPayload)]| -> Vec<NodeId> {
        events
            .iter()
            .filter(|(_, kind, _)| *kind == EventKind::Cancel)
            .map(|(id, ..)| *id)
            .collect()
    };

    open_window(&mut c, 10, "a");
    open_window(&mut c, 30, "b");
    table(&mut c);
    // A's overlay is shown first, then B's: B's is on top of the stack.
    show_overlay(&mut c, 14, 12);
    table(&mut c);
    show_overlay(&mut c, 34, 32);
    let both = table(&mut c).expect("Escape bound");
    let in_a = fired(&both, 10).expect("A's Escape");
    let in_b = fired(&both, 30).expect("B's Escape");
    // Each window's id is derived from it; the main window's is the one
    // Escape had before windows were told apart.
    assert_eq!(in_a, overlay::escape_binding(10));
    assert_eq!(in_b, overlay::escape_binding(30));
    assert_eq!(overlay::escape_binding(ROOT_ID), overlay::ESCAPE_BINDING);
    // The main window shows no overlay: Escape there is not taken, nor
    // is back (its root's).
    assert_eq!(fired(&both, ROOT_ID), None);
    js_events(&mut c);
    assert!(!c.overlay_cancel(ROOT_ID, true));
    assert!(js_events(&mut c).is_empty());

    assert_eq!(
        cancelled(&press(&mut c, in_a)),
        [14],
        "A's overlay, not B's"
    );
    assert_eq!(cancelled(&press(&mut c, in_b)), [34]);
    // Back does the same, from the window's root view, which listens to it
    // for its overlays.
    let hears_back = |c: &Core<FakeEngine>, id: NodeId| {
        let key = c.key(id).unwrap();
        c.nodes[key as usize]
            .mounted_events()
            .contains(EventKind::BackPress)
    };
    assert!(hears_back(&c, 10) && hears_back(&c, 30) && !hears_back(&c, ROOT_ID));
    assert!(c.component_event(10, EventKind::BackPress, &EventPayload::None));
    assert_eq!(cancelled(&js_events(&mut c)), [14]);

    // A's content taking Escape leaves B's bound.
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 16,
            prop: Prop::KeyCapture(KeyCapture::keys([escape])),
        }],
    );
    c.set_states(16, FOCUSED);
    let focused = table(&mut c).expect("a new table");
    assert_eq!(fired(&focused, 10), None, "A's editor's");
    assert_eq!(fired(&focused, 30), Some(in_b));
    c.set_states(16, 0);
    table(&mut c);

    // A's overlay closes: B's keeps its binding, A has none.
    apply(
        &mut c,
        vec![Op::Remove {
            parent: 12,
            child: 14,
        }],
    );
    let only_b = table(&mut c).expect("a new table");
    assert_eq!(fired(&only_b, 10), None);
    assert_eq!(fired(&only_b, 30), Some(in_b));
    assert_eq!(cancelled(&press(&mut c, in_b)), [34]);
    // A key matched in the old table still names A: B's overlay does not
    // hear it.
    assert!(cancelled(&press(&mut c, in_a)).is_empty());
    // Back sent before goes back in A.
    assert!(!hears_back(&c, 10) && hears_back(&c, 30));
    assert!(c.component_event(10, EventKind::BackPress, &EventPayload::None));
    let batch = c.commit().unwrap();
    assert!(batch.items.iter().any(|i| matches!(
        i,
        MountItem::Command {
            id: 10,
            command: Command::Back,
        }
    )));
}

#[test]
fn an_overlay_a_press_outside_leaves_open_does_not_take_secondary_clicks() {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(&mut c, 4, Tag::Overlay, 2, &[]);
    apply(
        &mut c,
        vec![
            overlay_prop(
                4,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
            ),
            overlay_prop(4, crate::OverlayProp::PassSecondaryPress(true)),
            Op::Listen {
                id: 4,
                event: EventKind::PressOutside,
                enabled: true,
            },
        ],
    );
    let batch = c.commit().unwrap();
    // A popover `closeOnPressOutside={false}`: still told of presses, but a
    // secondary click outside it goes on to its menu.
    assert!(!c.closes_on_press_outside(4));
    assert!(!batch.items.iter().any(|i| matches!(
        i,
        MountItem::Events { id: ROOT_ID, events } if events.contains(EventKind::PressOutside)
    )));

    apply(
        &mut c,
        vec![overlay_prop(
            4,
            crate::OverlayProp::PassSecondaryPress(false),
        )],
    );
    let batch = c.commit().unwrap();
    assert!(c.closes_on_press_outside(4));
    assert!(batch.items.iter().any(|i| matches!(
        i,
        MountItem::Events { id: ROOT_ID, events } if events.contains(EventKind::PressOutside)
    )));
}

#[test]
fn overlays_in_a_modal_show_in_it() {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::Modal, ROOT_ID, &[]);
    add(&mut c, 4, Tag::View, 2, &[("height", Number(40.0))]);
    add(
        &mut c,
        6,
        Tag::Overlay,
        4,
        &[("right", Number(0.0)), ("bottom", Number(0.0))],
    );
    add(
        &mut c,
        8,
        Tag::View,
        6,
        &[("width", Number(10.0)), ("height", Number(10.0))],
    );
    c.set_root_size(2, size_pt(200.0, 300.0), EdgeInsets::default());
    let batch = c.commit().unwrap();
    assert!(inserts(&batch).contains(&(2, 6, None)));
    assert_eq!(frame_of(&batch, 6), Some(rect(190.0, 290.0, 10.0, 10.0)));
}

#[test]
fn an_anchored_overlay_lands_on_whole_device_pixels() {
    use StyleValue::Number;
    for ratio in [1.0, 2.0, 3.0] {
        let mut c = core();
        at_ratio(&mut c, ratio);
        add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(480.0))]);
        add(&mut c, 10, Tag::Overlay, 2, &[]);
        add(
            &mut c,
            12,
            Tag::View,
            10,
            &[("width", Number(120.0)), ("height", Number(60.0))],
        );
        // A pointer between pixels, as a context menu opens at.
        apply(
            &mut c,
            vec![overlay_prop(
                10,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Point(point(
                    px(100.38),
                    px(50.71),
                ))),
            )],
        );
        let batch = c.commit().unwrap();
        let frame = frame_of(&batch, 10).expect("overlay frame");
        for v in [frame.origin.x.0, frame.origin.y.0] {
            let pixels = v * ratio;
            assert!(
                (pixels - pixels.round()).abs() < 1.0e-3,
                "{v} is not on a device pixel at {ratio}"
            );
        }
        // Still centred on the pointer (100.38 - 120 / 2), within a pixel.
        assert!((frame.origin.x.0 - 40.38).abs() <= 1.0 / ratio);
    }
}

/// Scroll view 2 at (40, 60), holding what `anchor` adds, scrolled by
/// (10, 10) and zoomed to `zoom`: a point `p` of its content shows at
/// `(30, 50) + p * zoom`. Overlay 8, 30 × 16, is 4 points from its anchor.
fn beside_a_zoomed_anchor(
    zoom: f32,
    anchor: crate::overlay::OverlayAnchor,
    add_anchor: impl Fn(&mut Core<FakeEngine>),
) -> Core<FakeEngine> {
    use StyleValue::Number;
    let mut c = core();
    add(
        &mut c,
        2,
        Tag::Scroll,
        ROOT_ID,
        &at(40.0, 60.0, 240.0, 300.0),
    );
    add_anchor(&mut c);
    add(&mut c, 8, Tag::Overlay, ROOT_ID, &[]);
    add(
        &mut c,
        10,
        Tag::View,
        8,
        &[("width", Number(30.0)), ("height", Number(16.0))],
    );
    apply(
        &mut c,
        vec![
            overlay_prop(8, crate::OverlayProp::Anchor(anchor)),
            overlay_prop(8, crate::OverlayProp::Offset(px(4.0))),
            overlay_prop(8, crate::OverlayProp::Margin(px(0.0))),
        ],
    );
    c.commit().unwrap();
    // While it is open, as a pinch reports it.
    c.set_scroll_offset(2, point(px(10.0), px(10.0)), u32::MAX);
    c.set_zoom(2, zoom);
    c.commit();
    c
}

fn shown_at(c: &Core<FakeEngine>, id: NodeId) -> Bounds<Points> {
    c.nodes[c.key(id).unwrap() as usize].frame
}

#[test]
fn overlays_go_beside_a_zoomed_anchor_as_large_as_it_shows() {
    use StyleValue::{Number, Str};

    use crate::overlay::{Align, OverlayAnchor, Placement};
    // The same 48 × 24 box at (20, 30) in the content: a view, and what a
    // stretched wrapper draws around its child.
    let node = |c: &mut Core<FakeEngine>| {
        add(c, 4, Tag::View, 2, &at(20.0, 30.0, 48.0, 24.0));
    };
    let content = |c: &mut Core<FakeEngine>| {
        add(c, 3, Tag::View, 2, &at(20.0, 30.0, 100.0, 60.0));
        add(
            c,
            4,
            Tag::View,
            3,
            &[
                ("paddingLeft", Number(4.0)),
                ("paddingRight", Number(4.0)),
                ("paddingTop", Number(2.0)),
                ("paddingBottom", Number(2.0)),
            ],
        );
        add(
            c,
            6,
            Tag::View,
            4,
            &[
                ("width", Number(40.0)),
                ("height", Number(20.0)),
                ("alignSelf", Str("flex-start")),
            ],
        );
    };
    for zoom in [0.5, 1.0, 2.0] {
        let (x, y) = (30.0 + 20.0 * zoom, 50.0 + 30.0 * zoom);
        let (w, h) = (48.0 * zoom, 24.0 * zoom);
        for mut c in [
            beside_a_zoomed_anchor(zoom, OverlayAnchor::Node(4), node),
            beside_a_zoomed_anchor(zoom, OverlayAnchor::Content(4), content),
        ] {
            // The platforms place their popup windows against it.
            let anchor = c.overlay(c.key(8).unwrap()).unwrap().native_anchor;
            assert_eq!(anchor.unwrap().bounds, rect(x, y, w, h), "at {zoom}");
            for (align, along) in [(Align::Start, 0.0), (Align::Center, 0.5), (Align::End, 1.0)] {
                let (ax, ay) = (x + (w - 30.0) * along, y + (h - 16.0) * along);
                for (placement, to) in [
                    (Placement::Top, (ax, y - 20.0)),
                    (Placement::Bottom, (ax, y + h + 4.0)),
                    (Placement::Left, (x - 34.0, ay)),
                    (Placement::Right, (x + w + 4.0, ay)),
                ] {
                    apply(
                        &mut c,
                        vec![
                            overlay_prop(8, crate::OverlayProp::Placement(placement)),
                            overlay_prop(8, crate::OverlayProp::Align(align)),
                        ],
                    );
                    c.commit();
                    assert_eq!(
                        shown_at(&c, 8),
                        rect(to.0, to.1, 30.0, 16.0),
                        "{placement:?} {align:?} at {zoom}"
                    );
                }
            }
        }
        // What `ref.measure()` tells keeps the layout's size.
        let c = beside_a_zoomed_anchor(zoom, OverlayAnchor::Node(4), node);
        let told = c.measure(4).unwrap();
        assert_eq!(told.frame, rect(20.0, 30.0, 48.0, 24.0));
        assert_eq!(told.page, point(px(x), px(y)));
    }
}

#[test]
fn overlays_beside_a_zoomed_row_go_outside_the_menu_around_it() {
    use StyleValue::Number;

    use crate::overlay::{Align, OverlayAnchor, Placement};
    let menu = |c: &mut Core<FakeEngine>| {
        let mut style = at(20.0, 30.0, 60.0, 60.0).to_vec();
        style.push(("padding", Number(6.0)));
        add(c, 4, Tag::View, 2, &style);
        add(c, 6, Tag::View, 4, &[("height", Number(20.0))]);
    };
    for zoom in [0.5, 1.0, 2.0] {
        let mut c = beside_a_zoomed_anchor(zoom, OverlayAnchor::Beside { node: 6, edges: 4 }, menu);
        // The row is 48 × 20 at (26, 36), the menu 60 × 60 at (20, 30).
        let (right, bottom) = (30.0 + 80.0 * zoom, 50.0 + 56.0 * zoom);
        for (placement, to) in [
            (Placement::Right, (right + 4.0, bottom - 16.0)),
            (
                Placement::Bottom,
                (30.0 + 74.0 * zoom - 30.0, 50.0 + 90.0 * zoom + 4.0),
            ),
        ] {
            apply(
                &mut c,
                vec![
                    overlay_prop(8, crate::OverlayProp::Placement(placement)),
                    overlay_prop(8, crate::OverlayProp::Align(Align::End)),
                ],
            );
            c.commit();
            assert_eq!(
                shown_at(&c, 8),
                rect(to.0, to.1, 30.0, 16.0),
                "{placement:?} at {zoom}"
            );
        }
    }
}

#[test]
fn overlays_cover_the_middle_of_a_zoomed_anchor() {
    for zoom in [0.5, 1.0, 2.0] {
        let mut c = beside_a_zoomed_anchor(zoom, crate::overlay::OverlayAnchor::Node(4), |c| {
            add(c, 4, Tag::View, 2, &at(20.0, 30.0, 48.0, 24.0));
        });
        apply(
            &mut c,
            vec![overlay_prop(8, crate::OverlayProp::Cover(Some(10)))],
        );
        c.commit();
        // Its start on the anchor's, its middle on the anchor's.
        assert_eq!(
            shown_at(&c, 8),
            rect(30.0 + 20.0 * zoom, 50.0 + 42.0 * zoom - 8.0, 30.0, 16.0),
            "at {zoom}"
        );
    }
}

#[test]
fn overlays_cover_an_anchor_with_a_view_zoomed_inside_them() {
    use StyleValue::Number;
    for zoom in [0.5, 1.0, 2.0] {
        // The anchor shows at (50, 80), 48 × 24: its middle is at y 92.
        let mut c = beside_a_zoomed_anchor(1.0, crate::overlay::OverlayAnchor::Node(4), |c| {
            add(c, 4, Tag::View, 2, &at(20.0, 30.0, 48.0, 24.0));
        });
        // Below the overlay's 16-point view, a scroll view of its own holds
        // the cover view, 20 high and 10 down its content.
        add(
            &mut c,
            12,
            Tag::Scroll,
            8,
            &[("width", Number(100.0)), ("height", Number(80.0))],
        );
        add(&mut c, 14, Tag::View, 12, &at(10.0, 10.0, 40.0, 20.0));
        c.commit().unwrap();
        c.set_zoom(12, zoom);
        apply(
            &mut c,
            vec![overlay_prop(8, crate::OverlayProp::Cover(Some(14)))],
        );
        c.commit();
        // The cover view's middle as it shows, 16 + 20 * zoom down the
        // overlay, is on the anchor's.
        assert_eq!(
            shown_at(&c, 8),
            rect(50.0, 92.0 - 16.0 - 20.0 * zoom, 100.0, 96.0),
            "at {zoom}"
        );
    }
}

/// Shows overlay 90, 30 by 16, below `anchor` from its start.
fn popup_below(c: &mut Core<FakeEngine>, anchor: crate::overlay::OverlayAnchor) {
    use StyleValue::Number;
    add(c, 90, Tag::Overlay, ROOT_ID, &[]);
    let size = [("width", Number(30.0)), ("height", Number(16.0))];
    add(c, 92, Tag::View, 90, &size);
    apply(
        c,
        vec![
            overlay_prop(90, crate::OverlayProp::Anchor(anchor)),
            overlay_prop(90, crate::OverlayProp::Align(crate::overlay::Align::Start)),
            overlay_prop(90, crate::OverlayProp::Margin(px(0.0))),
        ],
    );
    c.commit();
}

/// Where overlay 90 is once `scroll` is scrolled to `(x, y)`.
fn popup_after_scroll(c: &mut Core<FakeEngine>, scroll: NodeId, x: f32, y: f32) -> (f32, f32) {
    c.set_scroll_offset(scroll, point(px(x), px(y)), u32::MAX);
    c.commit();
    let origin = shown_at(c, 90).origin;
    (origin.x.0, origin.y.0)
}

#[test]
fn an_open_overlay_follows_translations_added_changed_and_removed() {
    use crate::overlay::OverlayAnchor;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &at(12.0, 14.0, 100.0, 50.0));
    add(&mut c, 4, Tag::View, 2, &at(20.0, 6.0, 48.0, 24.0));
    popup_below(&mut c, OverlayAnchor::Node(4));
    assert_eq!(shown_at(&c, 90).origin, point(px(32.0), px(44.0)));

    for (parent, trigger, x, y) in [
        ("", "translate-x-1/2", 56.0, 44.0),
        ("translate-y-1/2", "translate-x-2", 40.0, 69.0),
        ("translate-y-1/2", "", 32.0, 69.0),
        ("", "", 32.0, 44.0),
        ("rotate-45", "translate-x-2", 32.0, 44.0),
    ] {
        apply(&mut c, vec![class_op(2, parent), class_op(4, trigger)]);
        c.commit();
        assert_eq!(
            shown_at(&c, 90).origin,
            point(px(x), px(y)),
            "{parent} {trigger}"
        );
        assert_eq!(c.measure(4).unwrap().page, point(px(32.0), px(20.0)));
    }
}

#[test]
fn an_overlay_refreshes_a_fixed_translation_when_its_animation_binding_changes() {
    use crate::{overlay::OverlayAnchor, transform::TransformKind};
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    add(&mut c, 4, Tag::View, 2, &at(20.0, 6.0, 48.0, 24.0));
    apply(
        &mut c,
        vec![
            class_op(4, "translate-x-1"),
            Op::Animation(AnimationOp::CreateValue {
                node: 7,
                value: 8.0,
            }),
        ],
    );
    popup_below(&mut c, OverlayAnchor::Node(4));
    // While the parent is animated the whole translation is unknown,
    // including the four points on the trigger itself.
    for (distance, animated, x) in [
        (8.0, false, 32.0),
        (8.0, true, 20.0),
        (8.0, false, 32.0),
        (12.0, false, 36.0),
    ] {
        let mut style = Box::<Style>::default();
        style
            .view
            .transform
            .push(TransformKind::TranslateX, distance);
        if animated {
            style.animated.push((AnimationProp::Transform(0), 7));
        }
        c.apply(Op::SetStyle {
            id: 2,
            style,
            patch: StylePatch::default(),
        })
        .unwrap();
        c.commit();
        assert_eq!(shown_at(&c, 90).origin, point(px(x), px(30.0)));
    }
}

#[test]
fn an_overlay_resolves_a_percentage_again_when_the_anchor_resizes() {
    use crate::overlay::OverlayAnchor;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &at(20.0, 0.0, 40.0, 20.0));
    apply(&mut c, vec![class_op(2, "translate-x-1/2")]);
    popup_below(&mut c, OverlayAnchor::Node(2));
    assert_eq!(shown_at(&c, 90).origin, point(px(40.0), px(20.0)));
    apply(&mut c, vec![style_op(2, &at(20.0, 0.0, 80.0, 20.0))]);
    c.commit();
    assert_eq!(shown_at(&c, 90).origin, point(px(60.0), px(20.0)));
}

#[test]
fn a_content_anchor_scales_its_translation_at_the_current_zoom() {
    use crate::overlay::OverlayAnchor;
    let mut c = beside_a_zoomed_anchor(1.0, OverlayAnchor::Content(4), |c| {
        add(c, 4, Tag::View, 2, &at(20.0, 30.0, 48.0, 24.0));
        apply(c, vec![class_op(4, "translate-x-1/2")]);
    });
    for (zoom, width) in [(2.0, 48.0), (2.0, 80.0), (0.5, 80.0)] {
        c.set_zoom(2, zoom);
        apply(&mut c, vec![style_op(4, &at(20.0, 30.0, width, 24.0))]);
        c.commit();
        let placed = c.overlay(c.key(8).unwrap()).unwrap().native_anchor.unwrap();
        let x = 30.0 + (20.0 + width / 2.0) * zoom;
        assert_eq!(
            placed.bounds,
            rect(x, 50.0 + 30.0 * zoom, width * zoom, 24.0 * zoom)
        );
    }
}

#[test]
fn an_open_overlay_follows_a_translation_bound_to_a_signal() {
    use crate::{element::Root, overlay::OverlayAnchor, prelude::*};

    #[component]
    fn Trigger() -> impl IntoElement {
        let moved = signal(false);
        view()
            .w(px(40.0))
            .h(px(20.0))
            .style_when(moved, |s| s.translate_x(px(8.0)))
            .on_press(move || moved.update(|v| *v = !*v))
    }

    let mut c = core();
    c.mount_root(&Root::of::<Trigger>());
    let id = super::views::root_host(&c.commit().unwrap());
    popup_below(&mut c, OverlayAnchor::Node(id));
    for x in [8.0, 0.0] {
        assert!(c.component_event(id, EventKind::Press, &EventPayload::None));
        c.commit();
        assert_eq!(shown_at(&c, 90).origin, point(px(x), px(20.0)));
    }
}

#[test]
fn a_rotation_bound_to_a_signal_does_not_refresh_the_anchor_pins() {
    use crate::{element::Root, overlay::OverlayAnchor, prelude::*};

    #[component]
    fn Trigger() -> impl IntoElement {
        let angle = signal(deg(15.0));
        view()
            .w(px(40.0))
            .h(px(20.0))
            .rotate(angle)
            .on_press(move || angle.set(deg(30.0)))
    }

    let mut c = core();
    c.mount_root(&Root::of::<Trigger>());
    let id = super::views::root_host(&c.commit().unwrap());
    popup_below(&mut c, OverlayAnchor::Node(id));
    let key = c.key(id).unwrap() as usize;
    let before = c.nodes[key].view_style.transform;
    let moves = c.anchor_moves;
    assert!(c.component_event(id, EventKind::Press, &EventPayload::None));
    c.commit();
    assert_ne!(c.nodes[key].view_style.transform, before);
    assert_eq!(c.anchor_moves, moves);
    assert_eq!(shown_at(&c, 90).origin, point(px(0.0), px(20.0)));
}

#[test]
fn a_beside_anchor_reuses_fixed_shifts_only_at_the_same_zoom_and_axis() {
    use crate::overlay::{OverlayAnchor, Placement};
    let anchor = OverlayAnchor::Beside { node: 4, edges: 6 };
    let mut c = beside_a_zoomed_anchor(1.0, anchor, |c| {
        add(c, 6, Tag::View, 2, &at(20.0, 30.0, 48.0, 24.0));
        add(c, 4, Tag::View, 6, &at(0.0, 0.0, 48.0, 24.0));
        apply(
            c,
            vec![
                class_op(6, "translate-x-2 translate-y-1"),
                class_op(4, "translate-x-1 translate-y-3"),
            ],
        );
    });
    // In content points, the trigger starts at (32, 46) and its wrapper
    // at (28, 34). Switching sides swaps which view gives each coordinate.
    for zoom in [1.0, 2.0, 0.5] {
        c.set_zoom(2, zoom);
        for (side, x, y) in [
            (Placement::Bottom, 32.0, 34.0),
            (Placement::Right, 28.0, 46.0),
            (Placement::Bottom, 32.0, 34.0),
        ] {
            apply(
                &mut c,
                vec![overlay_prop(8, crate::OverlayProp::Placement(side))],
            );
            c.commit();
            let placed = c.overlay(c.key(8).unwrap()).unwrap().native_anchor.unwrap();
            assert_eq!(
                placed.bounds,
                rect(30.0 + x * zoom, 50.0 + y * zoom, 48.0 * zoom, 24.0 * zoom)
            );
        }
    }
    // The rotation drops the trigger's whole translation, but the
    // wrapper's own path still gives the translated vertical edges.
    c.set_zoom(2, 1.0);
    let epoch = c.anchor_paths_epoch;
    for (transform, x) in [("rotate-45", 50.0), ("translate-x-1", 62.0)] {
        apply(&mut c, vec![class_op(4, transform)]);
        c.commit();
        let placed = c.overlay(c.key(8).unwrap()).unwrap().native_anchor.unwrap();
        assert_eq!(placed.bounds, rect(x, 84.0, 48.0, 24.0));
        assert_eq!(c.anchor_paths_epoch, epoch);
    }
}

#[test]
fn an_overlay_counts_each_translation_at_its_own_zoom() {
    use crate::overlay::OverlayAnchor;
    for anchor in [
        OverlayAnchor::Node(4),
        OverlayAnchor::Content(4),
        OverlayAnchor::Beside { node: 4, edges: 2 },
    ] {
        let mut c = beside_a_zoomed_anchor(1.0, anchor, |c| {
            add(c, 6, Tag::View, 2, &at(20.0, 30.0, 48.0, 24.0));
            add(c, 4, Tag::View, 6, &at(0.0, 0.0, 48.0, 24.0));
            apply(
                c,
                vec![
                    class_op(2, "translate-x-2 translate-y-2"),
                    class_op(6, "translate-x-2"),
                    class_op(4, "translate-x-2"),
                ],
            );
        });
        // The scroll view moves 8 points. The two views inside it each
        // move 8 content points, even as its zoom changes under the popup.
        for zoom in [1.0, 2.0, 0.5] {
            c.set_zoom(2, zoom);
            c.commit();
            // Beside takes the vertical edges from the scroll view itself.
            let (y, height) = match anchor {
                OverlayAnchor::Beside { .. } => (68.0, 300.0),
                _ => (58.0 + 30.0 * zoom, 24.0 * zoom),
            };
            let placed = c.overlay(c.key(8).unwrap()).unwrap().native_anchor.unwrap();
            assert_eq!(
                placed.bounds,
                rect(38.0 + 36.0 * zoom, y, 48.0 * zoom, height)
            );
        }
    }
}

/// A scroll view (2) 20 down with a header of 100, a section of 500 whose
/// heading (6) of 40 sticks 10 below the top, a wrapper (8) at (20, 10) in it
/// as large as the 48 by 24 trigger (10) it holds, and 2,000 more below.
fn sectioned_page() -> Core<FakeEngine> {
    use StyleValue::{Number, Str};
    let mut c = core();
    add(
        &mut c,
        2,
        Tag::Scroll,
        ROOT_ID,
        &at(0.0, 20.0, 320.0, 400.0),
    );
    add(&mut c, 3, Tag::View, 2, &[("height", Number(100.0))]);
    add(&mut c, 4, Tag::View, 2, &[("height", Number(500.0))]);
    let heading = [
        ("position", Str("sticky")),
        ("top", Number(10.0)),
        ("height", Number(40.0)),
        ("paddingLeft", Number(20.0)),
        ("paddingTop", Number(10.0)),
    ];
    add(&mut c, 6, Tag::View, 4, &heading);
    let wrapper = [("alignSelf", Str("flex-start"))];
    add(&mut c, 8, Tag::View, 6, &wrapper);
    let trigger = [("width", Number(48.0)), ("height", Number(24.0))];
    add(&mut c, 10, Tag::View, 8, &trigger);
    add(&mut c, 12, Tag::View, 2, &[("height", Number(2000.0))]);
    c.commit();
    c
}

#[test]
fn an_overlay_combines_translations_with_a_sticky_shift() {
    use crate::overlay::OverlayAnchor;
    let mut c = sectioned_page();
    apply(
        &mut c,
        vec![
            class_op(6, "translate-x-2 translate-y-3"),
            class_op(10, "translate-x-1 translate-y-4"),
        ],
    );
    popup_below(&mut c, OverlayAnchor::Beside { node: 10, edges: 8 });
    // The trigger moves right by 8 + 4. The wrapper's bottom moves down
    // by 12, both before and after the heading sticks.
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 0.0), (32.0, 166.0));
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 300.0), (32.0, 76.0));
    // Both paths go through the same sticky heading.
    apply(&mut c, vec![class_op(6, "translate-x-3 translate-y-1")]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 301.0), (36.0, 68.0));
}

#[test]
fn an_open_overlay_stays_beside_its_anchor_as_a_sticky_view_holds_it() {
    use crate::overlay::{OverlayAnchor, Placement};
    // The heading's top in the root view: in the flow, held 10 below the
    // scroll view's top, then pushed out by the end of its section.
    let heading = |y: f32| 20.0 + (100.0 - y).max(10.0).min(600.0 - 40.0 - y);
    let submenu = OverlayAnchor::Beside { node: 10, edges: 8 };
    for (anchor, placement, x, below) in [
        (OverlayAnchor::Node(8), Placement::Bottom, 20.0, 34.0),
        (OverlayAnchor::Content(8), Placement::Bottom, 20.0, 34.0),
        (submenu, Placement::Bottom, 20.0, 34.0),
        (submenu, Placement::Right, 68.0, 10.0),
    ] {
        let place = |c: &mut Core<FakeEngine>| {
            popup_below(c, anchor);
            let placement = crate::OverlayProp::Placement(placement);
            apply(c, vec![overlay_prop(90, placement)]);
            c.commit();
        };
        let mut c = sectioned_page();
        place(&mut c);
        for y in [0.0, 60.0, 90.0, 300.0, 550.0, 580.0, 300.0, 60.0] {
            assert_eq!(
                popup_after_scroll(&mut c, 2, 0.0, y),
                (x, heading(y) + below),
                "{anchor:?} {placement:?} at {y}"
            );
        }
        // Opened while the heading sticks, rather than before.
        let mut c = sectioned_page();
        c.set_scroll_offset(2, point(px(0.0), px(300.0)), u32::MAX);
        place(&mut c);
        assert_eq!(shown_at(&c, 90).origin, point(px(x), px(30.0 + below)));
        // `ref.measure()` tells where it is laid out, as before.
        assert_eq!(c.measure(8).unwrap().page, point(px(20.0), px(-170.0)));
    }
}

/// A scroll view kept at its end moves its content as that grows or shrinks, and
/// the popup goes with it in the same commit: by a plain view, and by one a
/// sticky view holds, which starts to stick 460 down.
#[test]
fn an_overlay_stays_by_its_anchor_as_a_view_kept_at_its_end_changes() {
    use StyleValue::{Number, Str};
    let sticky = [("position", Str("sticky")), ("top", Number(0.0))];
    for style in [&[][..], &sticky] {
        let mut c = core();
        add(
            &mut c,
            2,
            Tag::Scroll,
            ROOT_ID,
            &[("height", Number(200.0))],
        );
        add(&mut c, 4, Tag::View, 2, &[("height", Number(460.0))]);
        let trigger = [style, &[("height", Number(40.0))]].concat();
        add(&mut c, 10, Tag::View, 2, &trigger);
        add(&mut c, 6, Tag::View, 2, &[("height", Number(120.0))]);
        c.commit();
        popup_below(&mut c, crate::overlay::OverlayAnchor::Node(10));
        assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 420.0).1, 80.0);
        let held = !style.is_empty();
        for (last, y) in [
            (150.0, 10.0),
            (155.0, 5.0),
            (190.0, if held { 0.0 } else { -30.0 }),
            (130.0, 30.0),
        ] {
            apply(&mut c, vec![style_op(6, &[("height", Number(last))])]);
            for commit in ["that changes it", "after it"] {
                c.commit();
                let state = c.overlay(c.key(90).unwrap()).unwrap();
                let anchor = state.native_anchor.unwrap().bounds.origin.y.0;
                assert_eq!(anchor, y, "{last} tall, held: {held}, the commit {commit}");
            }
        }
    }
}

#[test]
fn an_overlay_beside_a_view_uses_its_separate_sticky_edges() {
    use crate::overlay::{OverlayAnchor, Placement};

    let mut c = sectioned_page();
    add(
        &mut c,
        14,
        Tag::View,
        ROOT_ID,
        &at(120.0, 180.0, 48.0, 24.0),
    );
    popup_below(&mut c, OverlayAnchor::Beside { node: 14, edges: 8 });
    // Below, it starts at the menu item's x and the sticky edges' bottom.
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 300.0), (120.0, 64.0));

    let placement = crate::OverlayProp::Placement(Placement::Right);
    apply(&mut c, vec![overlay_prop(90, placement)]);
    c.commit();
    // To the right, it starts at the sticky edges' right and the item's y.
    assert_eq!(shown_at(&c, 90).origin, point(px(68.0), px(180.0)));
}

#[test]
fn an_open_overlay_follows_changes_to_its_anchors_sticky_ancestors() {
    use StyleValue::{Number, Str};

    use crate::overlay::OverlayAnchor;
    let mut c = sectioned_page();
    let move_anchor = |parent| Op::Insert {
        parent,
        child: 8,
        before: None,
    };
    let heading_position = |position, top| {
        style_op(
            6,
            &[
                ("position", Str(position)),
                ("top", Number(top)),
                ("height", Number(40.0)),
                ("paddingLeft", Number(20.0)),
                ("paddingTop", Number(10.0)),
            ],
        )
    };
    add(
        &mut c,
        14,
        Tag::View,
        ROOT_ID,
        &at(120.0, 200.0, 48.0, 24.0),
    );
    apply(&mut c, vec![move_anchor(4)]);
    popup_below(&mut c, OverlayAnchor::Node(8));
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 105.0), (0.0, 79.0));

    apply(&mut c, vec![move_anchor(6)]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 110.0), (20.0, 64.0));

    apply(&mut c, vec![move_anchor(4)]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 115.0), (0.0, 69.0));

    apply(&mut c, vec![move_anchor(6)]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 120.0), (20.0, 64.0));
    apply(&mut c, vec![heading_position("relative", 0.0)]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 125.0), (20.0, 29.0));
    apply(&mut c, vec![heading_position("sticky", 10.0)]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 130.0), (20.0, 64.0));

    // Change only the pin while keeping the heading's laid-out frame.
    let heading = c.key(6).unwrap();
    let insets = c.nodes[heading as usize].rare().sticky.clone();
    c.set_sticky(heading, None);
    // Cache the inner view's ancestry while the heading is not sticky.
    let anchor = crate::OverlayProp::Anchor(OverlayAnchor::Node(10));
    apply(&mut c, vec![overlay_prop(90, anchor)]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 131.0), (20.0, 23.0));
    c.set_sticky(heading, insets);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 132.0), (20.0, 64.0));

    let anchor = crate::OverlayProp::Anchor(OverlayAnchor::Node(14));
    apply(&mut c, vec![overlay_prop(90, anchor)]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 135.0), (120.0, 224.0));
}

#[test]
fn an_open_overlay_follows_an_attachment_that_moves_between_text_blocks() {
    use StyleValue::Number;

    use crate::overlay::OverlayAnchor;
    let mut c = sectioned_page();
    let dimensions = [("width", Number(21.0)), ("height", Number(12.0))];
    for (block, parent, attachment) in [(20, 6, 22), (24, 4, 26)] {
        add(&mut c, block, Tag::Text, parent, &[]);
        add(&mut c, attachment, Tag::View, block, &dimensions);
    }
    popup_below(&mut c, OverlayAnchor::Node(26));
    popup_after_scroll(&mut c, 2, 0.0, 110.0);

    // Swapping equally sized attachments leaves the text layout unchanged.
    let insert = |parent, child| Op::Insert {
        parent,
        child,
        before: None,
    };
    apply(&mut c, vec![insert(20, 26), insert(24, 22)]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 115.0), (20.0, 78.0));
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 80.0), (20.0, 88.0));
}

/// The `onPosition` events overlay 90 was told since the last ones taken.
fn told_positions(c: &mut Core<FakeEngine>) -> usize {
    told_positions_of(c, 90)
}

/// How often `onPosition` of overlay `id` was told since the last time.
fn told_positions_of(c: &mut Core<FakeEngine>, id: NodeId) -> usize {
    let mut events = Vec::new();
    c.take_events(&mut events);
    let told = |event: &crate::element::JsEvent| {
        matches!(
            event,
            crate::element::JsEvent::Event(of, EventKind::Position, _) if *of == id
        )
    };
    events.iter().filter(|event| told(event)).count()
}

#[test]
fn an_overlay_opened_with_the_first_sticky_view_is_told_one_place() {
    use StyleValue::{Number, Str};
    let mut c = core();
    add(
        &mut c,
        2,
        Tag::Scroll,
        ROOT_ID,
        &[("height", Number(400.0))],
    );
    add(&mut c, 3, Tag::View, 2, &[("height", Number(100.0))]);
    let heading = [("height", Number(40.0))];
    add(&mut c, 6, Tag::View, 2, &heading);
    add(&mut c, 12, Tag::View, 2, &[("height", Number(2000.0))]);
    c.set_scroll_offset(2, point(px(0.0), px(110.0)), u32::MAX);
    c.commit();
    told_positions(&mut c);
    // Nothing stuck until now; the heading does in the turn its popup opens.
    let sticky = [
        ("position", Str("sticky")),
        ("top", Number(0.0)),
        ("height", Number(40.0)),
    ];
    apply(&mut c, vec![style_op(6, &sticky)]);
    let create = Op::Create {
        id: 90,
        tag: Tag::Overlay,
    };
    let listen = Op::Listen {
        id: 90,
        event: EventKind::Position,
        enabled: true,
    };
    apply(&mut c, vec![create, listen]);
    let size = [("width", Number(30.0)), ("height", Number(16.0))];
    add(&mut c, 92, Tag::View, 90, &size);
    let anchor = crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(6));
    let margin = crate::OverlayProp::Margin(px(0.0));
    let (parent, child, before) = (ROOT_ID, 90, None);
    apply(
        &mut c,
        vec![
            overlay_prop(90, anchor),
            overlay_prop(90, margin),
            Op::Insert {
                parent,
                child,
                before,
            },
        ],
    );
    c.commit();
    assert_eq!(shown_at(&c, 90).origin.y, px(40.0));
    assert_eq!(told_positions(&mut c), 1);
}

/// Laid out in the commit that makes its anchor's heading stick, or let go,
/// the popup is where the heading is held then, and told of that place alone.
#[test]
fn an_overlay_laid_out_as_its_anchor_starts_to_stick_goes_where_it_is_held() {
    use StyleValue::Number;
    for listens in [false, true] {
        let mut c = sectioned_page();
        popup_below(&mut c, crate::overlay::OverlayAnchor::Node(10));
        if listens {
            apply(
                &mut c,
                vec![Op::Listen {
                    id: 90,
                    event: EventKind::Position,
                    enabled: true,
                }],
            );
        }
        assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 80.0), (20.0, 74.0));
        for (i, (above, y)) in [(70.0, 64.0), (100.0, 74.0), (70.0, 64.0)]
            .into_iter()
            .enumerate()
        {
            told_positions(&mut c);
            let height = [("height", Number(20.0 + i as f32))];
            apply(
                &mut c,
                vec![
                    style_op(3, &[("height", Number(above))]),
                    style_op(92, &height),
                ],
            );
            c.commit();
            assert_eq!(
                shown_at(&c, 90).origin,
                point(px(20.0), px(y)),
                "{listens} {i}"
            );
            assert_eq!(told_positions(&mut c), usize::from(listens), "{i}");
            let at = c.overlay(c.key(90).unwrap()).unwrap().native_anchor;
            assert_eq!(at.unwrap().bounds.bottom(), px(y), "{listens} {i}");
        }
    }
}

#[test]
fn an_overlay_by_a_view_that_does_not_stick_is_told_its_place_before_its_content() {
    let listen = |id, event| Op::Listen {
        id,
        event,
        enabled: true,
    };
    let mut c = sectioned_page();
    // The view after the section, with the heading stuck beside it.
    c.set_scroll_offset(2, point(px(0.0), px(400.0)), u32::MAX);
    popup_below(&mut c, crate::overlay::OverlayAnchor::Node(12));
    apply(
        &mut c,
        vec![
            listen(90, EventKind::Position),
            listen(92, EventKind::Layout),
        ],
    );
    c.take_events(&mut Vec::new());
    let size = [
        ("width", StyleValue::Number(30.0)),
        ("height", StyleValue::Number(18.0)),
    ];
    apply(&mut c, vec![style_op(92, &size)]);
    c.commit();
    let mut events = Vec::new();
    c.take_events(&mut events);
    let told: Vec<_> = (events.iter())
        .filter_map(|event| match event {
            crate::element::JsEvent::Event(id, kind, _) => Some((*id, *kind)),
            _ => None,
        })
        .collect();
    assert_eq!(told, [(90, EventKind::Position), (92, EventKind::Layout)]);
}

#[test]
fn a_layout_that_leaves_a_stuck_anchor_in_place_tells_the_platform_no_other_anchor() {
    let mut c = sectioned_page();
    popup_below(&mut c, crate::overlay::OverlayAnchor::Node(8));
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 200.0), (20.0, 64.0));
    // The header grows by 20, and what the popup shows by 2: the heading is
    // laid out lower and held where it was.
    let height = |height| [("height", StyleValue::Number(height))];
    apply(
        &mut c,
        vec![style_op(3, &height(120.0)), style_op(92, &height(18.0))],
    );
    let batch = c.commit().unwrap();
    assert_eq!(shown_at(&c, 90).origin, point(px(20.0), px(64.0)));
    let props = |item: &&MountItem| matches!(item, MountItem::ViewProps { id: 90, .. });
    assert_eq!(batch.items.iter().filter(props).count(), 0);
}

#[test]
fn a_hidden_overlay_keeps_its_anchor_path_and_refreshes_its_translations() {
    let mut c = sectioned_page();
    apply(&mut c, vec![class_op(12, "translate-x-2")]);
    popup_below(&mut c, crate::overlay::OverlayAnchor::Node(8));
    let (parent, child, before) = (ROOT_ID, 90, None);
    let epoch = c.anchor_paths_epoch;
    apply(&mut c, vec![Op::Remove { parent, child }]);
    c.commit();
    assert!(c.anchor_paths.borrow().contains(c.key(8).unwrap()));
    // Releasing a transformed view outside the path leaves it intact.
    apply(&mut c, vec![Op::Release { id: 12 }]);
    assert_eq!(c.anchor_paths_epoch, epoch);
    let insert = Op::Insert {
        parent,
        child,
        before,
    };
    apply(&mut c, vec![insert]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 110.0), (20.0, 64.0));
    assert_eq!(c.anchor_paths_epoch, epoch);

    // A fixed translation on the anchor can change while it is hidden.
    apply(&mut c, vec![class_op(8, "translate-x-1")]);
    c.commit();
    assert_eq!(shown_at(&c, 90).origin.x, px(24.0));
    let epoch = c.anchor_paths_epoch;
    apply(&mut c, vec![Op::Remove { parent, child }]);
    c.commit();
    apply(&mut c, vec![class_op(8, "translate-x-2")]);
    apply(
        &mut c,
        vec![Op::Insert {
            parent,
            child,
            before,
        }],
    );
    c.commit();
    assert_eq!(shown_at(&c, 90).origin.x, px(28.0));
    assert_eq!(c.anchor_paths_epoch, epoch);
}

#[test]
fn an_overlay_by_a_plain_row_keeps_no_rows_and_looks_again_only_for_other_ones() {
    let kept = |c: &Core<FakeEngine>| {
        let state = c.overlay(c.key(90).unwrap()).unwrap();
        state.kept_around_anchor()
    };
    let (mut c, _, _) = list_with_sticky_rows(&[0, 10]);
    let row = cell_showing(&c, 2, 3);
    popup_below(&mut c, crate::overlay::OverlayAnchor::Node(row));
    assert!(kept(&c).is_empty());
    let looked = c.anchor_paths_epoch;
    apply(&mut c, vec![prop_op(2, Prop::StickyOffset(px(5.0)))]);
    popup_after_scroll(&mut c, 2, 0.0, 100.0);
    assert_eq!(c.anchor_paths_epoch, looked, "the ranges only moved");
    apply(
        &mut c,
        vec![prop_op(2, Prop::StickyIndices(vec![0, 3, 10]))],
    );
    c.commit();
    assert_eq!(kept(&c), [c.key(row).unwrap()]);
}

#[test]
fn an_overlay_follows_a_view_that_stops_sticking_as_the_popup_is_laid_out() {
    use StyleValue::{Number, Str};
    let mut c = sectioned_page();
    popup_below(&mut c, crate::overlay::OverlayAnchor::Node(8));
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 110.0), (20.0, 64.0));
    let relative = [
        ("position", Str("relative")),
        ("top", Number(0.0)),
        ("height", Number(40.0)),
        ("paddingLeft", Number(20.0)),
        ("paddingTop", Number(10.0)),
    ];
    apply(
        &mut c,
        vec![
            style_op(6, &relative),
            style_op(92, &[("height", Number(18.0))]),
        ],
    );
    c.commit();
    assert_eq!(shown_at(&c, 90).origin.y, px(20.0 + 100.0 - 110.0 + 34.0));
}

#[test]
fn an_overlay_beside_a_view_takes_the_sideways_shift_of_its_edges() {
    use StyleValue::{Number, Str};

    use crate::overlay::OverlayAnchor;
    let mut c = core();
    // A view that scrolls sideways, 100 down, with one 80 wide in it that
    // stays at the left, and a row 30 down outside it.
    add(&mut c, 14, Tag::View, ROOT_ID, &at(0.0, 30.0, 10.0, 10.0));
    let scroll = at(0.0, 100.0, 300.0, 50.0);
    add(&mut c, 2, Tag::Scroll, ROOT_ID, &scroll);
    let horizontal = Prop::Horizontal(true);
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 2,
            prop: horizontal,
        }],
    );
    let edges = [
        ("position", Str("sticky")),
        ("left", Number(0.0)),
        ("width", Number(80.0)),
        ("height", Number(50.0)),
    ];
    add(&mut c, 4, Tag::View, 2, &edges);
    let rest = [("width", Number(1000.0)), ("flexShrink", Number(0.0))];
    add(&mut c, 6, Tag::View, 2, &rest);
    let beside = OverlayAnchor::Beside { node: 14, edges: 4 };
    popup_below(&mut c, beside);
    let right = crate::OverlayProp::Placement(crate::overlay::Placement::Right);
    apply(&mut c, vec![overlay_prop(90, right)]);
    c.commit();
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 0.0), (80.0, 30.0));
    assert_eq!(popup_after_scroll(&mut c, 2, 60.0, 0.0), (80.0, 30.0));
}

#[test]
fn switching_plain_anchors_skips_paths_when_only_a_sibling_moves() {
    use crate::overlay::OverlayAnchor::{Beside, Content, Node};
    for anchor in [Node(4), Content(4), Beside { node: 4, edges: 6 }] {
        let mut c = core();
        for id in [2, 4, 6, 8] {
            add(&mut c, id, Tag::View, ROOT_ID, &at(0.0, 10.0, 40.0, 20.0));
        }
        apply(&mut c, vec![class_op(8, "translate-x-2")]);
        popup_below(&mut c, Node(2));
        apply(
            &mut c,
            vec![overlay_prop(90, crate::OverlayProp::Anchor(anchor))],
        );
        c.commit();
        assert!(c.anchor_paths.borrow().is_empty(), "{anchor:?}");
        assert_eq!(shown_at(&c, 90).origin, point(px(0.0), px(30.0)));

        // A translation on the new anchor must still start tracking it.
        apply(&mut c, vec![class_op(4, "translate-x-2")]);
        c.commit();
        assert_eq!(shown_at(&c, 90).origin, point(px(8.0), px(30.0)));
    }
}

#[test]
fn changing_a_rotation_leaves_the_anchor_pins_alone() {
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &at(0.0, 10.0, 40.0, 20.0));
    apply(&mut c, vec![class_op(2, "rotate-45")]);
    popup_below(&mut c, crate::overlay::OverlayAnchor::Node(2));
    let moves = c.anchor_moves;
    apply(&mut c, vec![class_op(2, "rotate-90")]);
    c.commit();
    assert_eq!(c.anchor_moves, moves);
    assert_eq!(shown_at(&c, 90).origin, point(px(0.0), px(30.0)));

    // A translation does need a refresh, even when the path is unchanged.
    apply(&mut c, vec![class_op(2, "translate-x-2")]);
    c.commit();
    assert_eq!(shown_at(&c, 90).origin, point(px(8.0), px(30.0)));
}

#[test]
fn a_built_in_bar_does_not_make_overlays_look_for_sticky_views() {
    let (mut c, _) = super::built_in_scrollbars::scroll_view(true, None);
    popup_below(&mut c, crate::overlay::OverlayAnchor::Node(4));
    c.commit();
    let scroll = c.key(2).unwrap() as usize;
    let sent = &c.nodes[scroll].scroll.as_ref().unwrap().page_sticky;
    assert!(!sent.is_empty(), "the bar stays over the viewport");
    assert_eq!(c.pinning_scrolls, 0);
    assert!(c.anchor_paths.borrow().is_empty());
}

#[test]
fn an_overlay_follows_a_row_the_page_holds_across_a_sideways_scroll_view() {
    use StyleValue::Number;
    let mut c = core();
    // A page that scrolls down, a header of 100, a view that scrolls
    // sideways in it, and in that a list in the page's viewport.
    add(
        &mut c,
        2,
        Tag::Scroll,
        ROOT_ID,
        &[("height", Number(400.0))],
    );
    add(&mut c, 3, Tag::View, 2, &[("height", Number(100.0))]);
    add(&mut c, 4, Tag::Scroll, 2, &[("height", Number(1000.0))]);
    apply(
        &mut c,
        vec![
            Op::SetProp {
                id: 4,
                prop: Prop::Horizontal(true),
            },
            Op::Create {
                id: 5,
                tag: Tag::List,
            },
            style_op(5, &[("width", Number(320.0)), ("flexShrink", Number(0.0))]),
        ],
    );
    let list = [
        Prop::ListViewport(crate::ListViewport::Parent),
        Prop::EstimatedItemSize(px(50.0)),
        Prop::Count(20),
        Prop::StickyIndices(vec![0, 10]),
    ];
    let (parent, child, before) = (4, 5, None);
    apply(&mut c, list.map(|prop| Op::SetProp { id: 5, prop }).into());
    apply(
        &mut c,
        vec![Op::Insert {
            parent,
            child,
            before,
        }],
    );
    c.commit();
    let (mut next_id, mut cells) = (100, rustc_hash::FxHashMap::default());
    render_lists_binds(&mut c, &mut next_id, &mut cells, 50.0);
    c.commit();
    let cell = cells[&5][bound_slot(&c, 5, 0) as usize];
    popup_below(&mut c, crate::overlay::OverlayAnchor::Node(cell));
    // Row 0 is 100 down and held at the page's top from there.
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 60.0).1, 90.0);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 200.0).1, 50.0);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 60.0).1, 90.0);
}

/// Views moved at random between scroll views and sticky views, some of them
/// made sticky and not: `overlay_origin` checks, in tests, the sticky views it
/// kept against those around its anchor.
#[test]
fn an_open_overlay_keeps_no_stale_sticky_ancestors() {
    use StyleValue::{Number, Str};
    const VIEWS: [NodeId; 5] = [20, 22, 24, 26, 28];
    const TRIGGER: NodeId = 40;
    let mut held = 0;
    for seed in 1..=40_u32 {
        let mut state = seed;
        let mut random = |below: u32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) % below
        };
        let mut c = core();
        add(
            &mut c,
            2,
            Tag::Scroll,
            ROOT_ID,
            &[("height", Number(300.0))],
        );
        add(&mut c, 4, Tag::Scroll, 2, &[("height", Number(200.0))]);
        let mut parents = std::collections::HashMap::from([(4, 2)]);
        for (i, id) in VIEWS.into_iter().chain([TRIGGER]).enumerate() {
            let parent = if i % 2 == 0 { 2 } else { 4 };
            add(&mut c, id, Tag::View, parent, &[("height", Number(60.0))]);
            parents.insert(id, parent);
        }
        for parent in [2, 4] {
            add(
                &mut c,
                parent + 50,
                Tag::View,
                parent,
                &[("height", Number(900.0))],
            );
        }
        popup_below(&mut c, crate::overlay::OverlayAnchor::Node(TRIGGER));
        for _ in 0..60 {
            let view = VIEWS[random(5) as usize];
            match random(6) {
                // Moved, or taken out first and put in by the next commit.
                0..=2 => {
                    let child = if random(2) == 0 { TRIGGER } else { view };
                    let parent = [ROOT_ID, 2, 4, 20, 22, 24, 26, 28][random(8) as usize];
                    let mut around = Some(parent);
                    while around.is_some_and(|id| id != child) {
                        around = around.and_then(|id| parents.get(&id).copied());
                    }
                    // Not into itself.
                    if around.is_none() {
                        let last = parents.insert(child, parent).unwrap();
                        if random(2) == 0 {
                            let parent = last;
                            apply(&mut c, vec![Op::Remove { parent, child }]);
                            if random(2) == 0 {
                                c.commit();
                            }
                        }
                        let before = None;
                        apply(
                            &mut c,
                            vec![Op::Insert {
                                parent,
                                child,
                                before,
                            }],
                        );
                    }
                }
                3 => {
                    let position = ["sticky", "relative"][random(2) as usize];
                    let style = [
                        ("position", Str(position)),
                        ("top", Number(0.0)),
                        ("height", Number(60.0)),
                    ];
                    apply(&mut c, vec![style_op(view, &style)]);
                }
                4 => {
                    // The popup too, laid out in the commit of the next steps.
                    let height = Number(40.0 + random(60) as f32);
                    for id in [TRIGGER, 92] {
                        apply(&mut c, vec![style_op(id, &[("height", height)])]);
                    }
                }
                _ => {
                    let scroll = [2, 4][random(2) as usize];
                    let y = random(400) as f32;
                    c.set_scroll_offset(scroll, point(px(0.0), px(y)), u32::MAX);
                }
            }
            // Several changes in some commits.
            if random(3) > 0 {
                c.commit();
                let anchor = c.key(TRIGGER).unwrap();
                let mut around = Vec::new();
                c.anchor_path(anchor, |_, pin| around.extend(pin));
                held += usize::from(c.pinned_shift(&around, None).is_some());
            }
        }
    }
    assert!(held > 200, "the trigger was held {held} times");
}

#[test]
fn an_open_overlay_follows_a_header_items_root_view_boundary() {
    use StyleValue::Number;

    use crate::{HeaderSlot, overlay::OverlayAnchor};
    let mut c = sectioned_page();
    let (normal, large) = crate::NO_NATIVE_HEADER;
    c.set_header_heights(normal, large);
    add(
        &mut c,
        20,
        Tag::Stack,
        6,
        &[("width", Number(200.0)), ("height", Number(50.0))],
    );
    add(&mut c, 22, Tag::Screen, 20, &[]);
    add(&mut c, 24, Tag::HeaderItem, 22, &[]);
    let header_slot = |slot| prop_op(24, Prop::HeaderSlot(slot));
    apply(&mut c, vec![header_slot(HeaderSlot::Header)]);
    add(
        &mut c,
        26,
        Tag::View,
        24,
        &[("width", Number(48.0)), ("height", Number(20.0))],
    );
    c.commit();
    popup_below(&mut c, OverlayAnchor::Node(26));
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 120.0), (20.0, 84.0));

    apply(&mut c, vec![header_slot(HeaderSlot::Title)]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 121.0), (0.0, 20.0));
    apply(&mut c, vec![header_slot(HeaderSlot::Header)]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 122.0), (20.0, 84.0));
}

#[test]
fn an_overlay_goes_beside_an_anchor_held_at_the_end_sideways_or_zoomed() {
    use StyleValue::{Number, Str};

    use crate::overlay::OverlayAnchor;
    // A bar of 40 held at the bottom of a scroll view of 400 until its place
    // 600 down comes in.
    let mut c = core();
    let page = [("height", Number(400.0))];
    add(&mut c, 2, Tag::Scroll, ROOT_ID, &page);
    add(&mut c, 3, Tag::View, 2, &[("height", Number(600.0))]);
    let bar = [
        ("position", Str("sticky")),
        ("bottom", Number(0.0)),
        ("height", Number(40.0)),
    ];
    add(&mut c, 4, Tag::View, 2, &bar);
    add(&mut c, 6, Tag::View, 2, &[("height", Number(900.0))]);
    c.commit();
    popup_below(&mut c, OverlayAnchor::Node(4));
    for (y, bottom) in [(0.0, 400.0), (200.0, 400.0), (240.0, 400.0), (300.0, 340.0)] {
        assert_eq!(popup_after_scroll(&mut c, 2, 0.0, y), (0.0, bottom), "{y}");
    }

    // A column held at the left of a horizontal scroll view.
    let mut c = core();
    let row = [("height", Number(100.0)), ("flexDirection", Str("row"))];
    add(&mut c, 2, Tag::Scroll, ROOT_ID, &row);
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 2,
            prop: Prop::Horizontal(true),
        }],
    );
    add(&mut c, 3, Tag::View, 2, &[("width", Number(50.0))]);
    let column = [
        ("position", Str("sticky")),
        ("left", Number(0.0)),
        ("width", Number(60.0)),
        ("height", Number(30.0)),
    ];
    add(&mut c, 4, Tag::View, 2, &column);
    add(&mut c, 6, Tag::View, 2, &[("width", Number(1000.0))]);
    c.commit();
    popup_below(&mut c, OverlayAnchor::Node(4));
    for (x, left) in [(0.0, 50.0), (30.0, 20.0), (400.0, 0.0)] {
        assert_eq!(popup_after_scroll(&mut c, 2, x, 0.0), (left, 30.0), "{x}");
    }

    // A scroll view in a zoomed one: held twice as far on screen.
    let mut c = core();
    add(&mut c, 2, Tag::Scroll, ROOT_ID, &page);
    add(&mut c, 4, Tag::Scroll, 2, &[("height", Number(150.0))]);
    add(&mut c, 5, Tag::View, 4, &[("height", Number(50.0))]);
    let bar = [
        ("position", Str("sticky")),
        ("top", Number(5.0)),
        ("height", Number(20.0)),
    ];
    add(&mut c, 6, Tag::View, 4, &bar);
    add(&mut c, 8, Tag::View, 4, &[("height", Number(900.0))]);
    c.commit();
    popup_below(&mut c, OverlayAnchor::Node(6));
    c.set_zoom(2, 2.0);
    for (y, bottom) in [(0.0, 140.0), (30.0, 80.0), (300.0, 50.0)] {
        assert_eq!(popup_after_scroll(&mut c, 4, 0.0, y), (0.0, bottom), "{y}");
    }
}

#[test]
fn an_overlay_opened_as_its_sticky_anchor_moves_tells_one_place() {
    use StyleValue::Number;
    let mut c = sectioned_page();
    // In one turn the header grows, the page scrolls and a popup opens in
    // the heading, which would stick at the offset it had until now.
    apply(&mut c, vec![style_op(3, &[("height", Number(200.0))])]);
    c.set_scroll_offset(2, point(px(0.0), px(150.0)), u32::MAX);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 90,
                tag: Tag::Overlay,
            },
            Op::Listen {
                id: 90,
                event: EventKind::Position,
                enabled: true,
            },
        ],
    );
    let props = [
        crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(8)),
        crate::OverlayProp::Align(crate::overlay::Align::Start),
        crate::OverlayProp::Margin(px(0.0)),
    ];
    apply(&mut c, props.map(|prop| overlay_prop(90, prop)).into());
    let size = [("width", Number(30.0)), ("height", Number(16.0))];
    add(&mut c, 92, Tag::View, 90, &size);
    let insert = Op::Insert {
        parent: ROOT_ID,
        child: 90,
        before: None,
    };
    apply(&mut c, vec![insert]);
    c.commit();
    let mut events = Vec::new();
    c.take_events(&mut events);
    let positions: Vec<_> = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                crate::element::JsEvent::Event(_, EventKind::Position, _)
            )
        })
        .collect();
    assert_eq!(positions.len(), 1);
    let crate::element::JsEvent::Event(90, EventKind::Position, EventPayload::Map(payload)) =
        positions[0]
    else {
        panic!("expected the popup's position event");
    };
    let bottom = 20.0 + 200.0 - 150.0 + 34.0;
    assert!(payload.contains(&(
        "bounds",
        PayloadValue::Bounds(rect(20.0, bottom, 30.0, 16.0))
    )));
    assert!(payload.contains(&(
        "available",
        PayloadValue::Size(size_pt(320.0, 480.0 - bottom))
    )));
}

/// A list (2) of 100 rows of 50 whose rows `sticky` stick, and its cells by
/// slot.
fn list_with_sticky_rows(sticky: &[u32]) -> (Core<FakeEngine>, u32, Vec<u32>) {
    let mut c = core();
    let prop = |prop| Op::SetProp { id: 2, prop };
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::List,
            },
            style_op(2, &[("height", StyleValue::Number(400.0))]),
            prop(Prop::EstimatedItemSize(px(50.0))),
            prop(Prop::Count(100)),
            prop(Prop::StickyIndices(sticky.to_vec())),
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    c.commit();
    let (mut next_id, mut cells) = (100, Vec::new());
    render_binds(&mut c, &mut next_id, &mut cells, 50.0);
    c.commit();
    (c, next_id, cells)
}

#[test]
fn an_open_overlay_stays_beside_a_sticky_list_row_while_it_sticks() {
    use StyleValue::Number;

    use crate::overlay::OverlayAnchor;
    // Row 5, 250 down, sticks until row 15 pushes it out; row 6 scrolls.
    let sticky = |y: f32| (250.0 - y).max(0.0).min(750.0 - 50.0 - y);
    let plain = |y: f32| 300.0 - y;
    let rows: [(u32, &dyn Fn(f32) -> f32); 2] = [(5, &sticky), (6, &plain)];
    for (row, top) in rows {
        let (mut c, mut next_id, mut cells) = list_with_sticky_rows(&[5, 15]);
        let cell = cell_showing(&c, 2, row);
        let trigger = [("height", Number(20.0)), ("width", Number(60.0))];
        add(&mut c, 80, Tag::View, cell, &trigger);
        popup_below(&mut c, OverlayAnchor::Node(80));
        for y in [0.0, 200.0, 500.0, 710.0, 500.0, 200.0, 0.0] {
            // Kept inside the root view, at its top.
            let bottom = (top(y) + 20.0).max(0.0);
            // In the commit of the scroll, and once its rows are bound.
            let at = popup_after_scroll(&mut c, 2, 0.0, y);
            assert_eq!(at, (0.0, bottom), "row {row} at {y}");
            render_binds(&mut c, &mut next_id, &mut cells, 50.0);
            c.commit();
            let at = shown_at(&c, 90).origin;
            assert_eq!(at, point(px(0.0), px(bottom)), "row {row} at {y}, bound");
        }
    }
}

#[test]
fn a_translated_trigger_in_a_sticky_list_row_keeps_both_shifts() {
    let (mut c, _, _) = list_with_sticky_rows(&[5, 15]);
    let cell = cell_showing(&c, 2, 5);
    add(&mut c, 80, Tag::View, cell, &at(0.0, 0.0, 60.0, 20.0));
    popup_below(&mut c, crate::overlay::OverlayAnchor::Node(80));
    apply(&mut c, vec![class_op(80, "translate-x-2")]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 500.0), (8.0, 20.0));
    apply(&mut c, vec![class_op(80, "rotate-45")]);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 510.0), (0.0, 20.0));
}

#[test]
fn an_open_overlay_follows_changes_to_its_lists_sticky_indices() {
    use StyleValue::Number;

    use crate::overlay::OverlayAnchor;
    let (mut c, _, _) = list_with_sticky_rows(&[]);
    let cell = cell_showing(&c, 2, 5);
    let trigger = [("height", Number(20.0)), ("width", Number(60.0))];
    add(&mut c, 80, Tag::View, cell, &trigger);
    popup_below(&mut c, OverlayAnchor::Node(80));
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 260.0), (0.0, 10.0));

    for (indices, y) in [(vec![5], 20.0), (vec![], 10.0)] {
        apply(&mut c, vec![prop_op(2, Prop::StickyIndices(indices))]);
        c.commit();
        assert_eq!(shown_at(&c, 90).origin, point(px(0.0), px(y)));
    }
}

#[test]
fn an_overlay_follows_a_sticky_view_in_a_scroll_inside_a_mirrored_list() {
    use StyleValue::{Number, Str};

    use crate::overlay::OverlayAnchor;
    let mut c = core();
    let list = [("height", Number(100.0)), ("direction", Str("rtl"))];
    add(&mut c, 2, Tag::List, ROOT_ID, &list);
    apply(
        &mut c,
        vec![
            prop_op(2, Prop::Horizontal(true)),
            prop_op(2, Prop::EstimatedItemSize(px(320.0))),
            prop_op(2, Prop::Count(2)),
        ],
    );
    c.commit();
    let (mut next_id, mut cells) = (100, Vec::new());
    render_binds(&mut c, &mut next_id, &mut cells, 100.0);
    for cell in cells {
        apply(
            &mut c,
            vec![style_op(
                cell,
                &[("width", Number(320.0)), ("height", Number(100.0))],
            )],
        );
    }
    c.commit();
    let cell = cell_showing(&c, 2, 0);
    let scroll = [
        ("width", Number(320.0)),
        ("height", Number(100.0)),
        ("direction", Str("ltr")),
    ];
    add(&mut c, 4, Tag::Scroll, cell, &scroll);
    apply(&mut c, vec![prop_op(4, Prop::Horizontal(true))]);
    add(&mut c, 6, Tag::View, 4, &[("width", Number(100.0))]);
    let anchor = [
        ("position", Str("sticky")),
        ("left", Number(30.0)),
        ("width", Number(60.0)),
        ("height", Number(30.0)),
    ];
    add(&mut c, 8, Tag::View, 4, &anchor);
    add(&mut c, 10, Tag::View, 4, &[("width", Number(1000.0))]);
    c.commit();
    popup_below(&mut c, OverlayAnchor::Node(8));
    assert_eq!(popup_after_scroll(&mut c, 4, 90.0, 0.0), (30.0, 30.0));
    apply(&mut c, vec![class_op(8, "translate-x-2")]);
    assert_eq!(popup_after_scroll(&mut c, 4, 100.0, 0.0), (38.0, 30.0));
}

#[test]
fn an_overlay_leaves_out_a_shift_the_core_does_not_know() {
    use crate::overlay::OverlayAnchor;
    // An animated `top`: where the bar is held changes without the core.
    let mut c = core();
    let mut style = Box::<Style>::default();
    let mut patch = StylePatch::default();
    for (key, value) in [
        ("position", StyleValue::Str("sticky")),
        ("height", StyleValue::Number(30.0)),
    ] {
        patch.set(&mut style, key, value).unwrap();
    }
    style
        .animated
        .push((crate::animation::AnimationProp::StickyTop, 2));
    let mut ops = vec![
        Op::Animation(AnimationOp::CreateValue {
            node: 2,
            value: 40.0,
        }),
        Op::Create {
            id: 2,
            tag: Tag::Scroll,
        },
        style_op(2, &[("height", StyleValue::Number(400.0))]),
        Op::Insert {
            parent: ROOT_ID,
            child: 2,
            before: None,
        },
    ];
    ops.extend(child_view(3, 2, 100.0, &[]));
    ops.extend([
        Op::Create {
            id: 4,
            tag: Tag::View,
        },
        Op::SetStyle {
            id: 4,
            style,
            patch,
        },
        Op::Insert {
            parent: 2,
            child: 4,
            before: None,
        },
    ]);
    ops.extend(child_view(5, 2, 1000.0, &[]));
    apply(&mut c, ops);
    let batch = c.commit().unwrap();
    assert_eq!(sticky_offsets_of(&batch, 2), Some(vec![(4, Some(2))]));
    popup_below(&mut c, OverlayAnchor::Node(4));
    for (y, bottom) in [(0.0, 130.0), (80.0, 50.0), (120.0, 10.0)] {
        assert_eq!(popup_after_scroll(&mut c, 2, 0.0, y), (0.0, bottom), "{y}");
    }
}

#[test]
fn a_layout_leaves_an_open_overlay_where_a_sticky_view_holds_its_anchor() {
    use StyleValue::Number;
    let mut c = sectioned_page();
    popup_below(&mut c, crate::overlay::OverlayAnchor::Node(10));
    // The heading sticks 10 below the top, its trigger 10 further down.
    let held = (20.0, 20.0 + 10.0 + 10.0 + 24.0);
    assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 200.0), held);
    let moves = |batch: Option<MountBatch>| {
        let items = batch.map(|b| b.items).unwrap_or_default();
        items
            .iter()
            .filter(|item| matches!(item, MountItem::Frame { id: 90, .. }))
            .count()
    };
    // The heading is laid out elsewhere, and still sticks where it did.
    let epoch = c.anchor_paths_epoch;
    for height in [110.0, 120.0, 100.0] {
        apply(&mut c, vec![style_op(3, &[("height", Number(height))])]);
        assert_eq!(moves(c.commit()), 0, "{height}");
        let origin = shown_at(&c, 90).origin;
        assert_eq!((origin.x.0, origin.y.0), held, "{height}");
    }
    // Its range moved, which is no other pin around the trigger.
    assert_eq!(c.anchor_paths_epoch, epoch);
    // A popup of another size, and one whose heading no longer sticks.
    let size = [("width", Number(30.0)), ("height", Number(26.0))];
    apply(&mut c, vec![style_op(92, &size)]);
    assert_eq!(moves(c.commit()), 1);
    apply(&mut c, vec![style_op(3, &[("height", Number(300.0))])]);
    assert_eq!(moves(c.commit()), 1);
    let origin = shown_at(&c, 90).origin;
    assert_eq!(
        (origin.x.0, origin.y.0),
        (20.0, 20.0 + 300.0 - 200.0 + 34.0)
    );
}

/// [`sectioned_page`] with popup 90 below its trigger, and popup 94 below
/// that one, told of its places.
fn popup_of_a_popup() -> Core<FakeEngine> {
    use StyleValue::Number;
    let mut c = sectioned_page();
    popup_below(&mut c, crate::overlay::OverlayAnchor::Node(10));
    add(&mut c, 94, Tag::Overlay, ROOT_ID, &[]);
    let size = [("width", Number(30.0)), ("height", Number(16.0))];
    add(&mut c, 96, Tag::View, 94, &size);
    let anchor = crate::overlay::OverlayAnchor::Node(92);
    apply(
        &mut c,
        vec![
            overlay_prop(94, crate::OverlayProp::Anchor(anchor)),
            Op::Listen {
                id: 94,
                event: EventKind::Position,
                enabled: true,
            },
        ],
    );
    c
}

#[test]
fn a_layout_moves_an_overlay_the_way_nothing_holds_its_anchor() {
    use StyleValue::Str;
    let mut c = popup_of_a_popup();
    apply(&mut c, vec![style_op(8, &[("alignSelf", Str("flex-end"))])]);
    popup_after_scroll(&mut c, 2, 0.0, 200.0);
    let before = shown_at(&c, 94).origin;
    told_positions_of(&mut c, 94);
    // Both are laid out again, as large as they were.
    let mut size = c.viewport;
    size.width += px(30.0);
    c.set_viewport(size);
    apply(&mut c, vec![style_op(2, &at(0.0, 20.0, 350.0, 400.0))]);
    c.commit();
    assert_eq!(shown_at(&c, 94).origin.x.0, before.x.0 + 30.0);
    assert_eq!(told_positions_of(&mut c, 94), 1);
}

#[test]
fn a_layout_in_less_room_moves_an_overlay_by_a_held_anchor_at_once() {
    let mut c = popup_of_a_popup();
    popup_after_scroll(&mut c, 2, 0.0, 200.0);
    let (at, nested) = (shown_at(&c, 90), shown_at(&c, 94));
    told_positions_of(&mut c, 94);
    // No room below the trigger, which stays where it is.
    let mut size = c.viewport;
    size.height = at.bottom() - px(1.0);
    c.set_viewport(size);
    c.commit();
    assert!(shown_at(&c, 90).origin.y < at.origin.y);
    assert_ne!(shown_at(&c, 94).origin, nested.origin);
    assert_eq!(told_positions_of(&mut c, 94), 1);
}

#[test]
fn an_overlay_by_a_held_anchor_is_in_its_root_view_again_without_an_area() {
    let mut c = sectioned_page();
    popup_below(&mut c, crate::overlay::OverlayAnchor::Node(10));
    popup_after_scroll(&mut c, 2, 0.0, 200.0);
    let beyond = |c: &Core<FakeEngine>| c.overlay(c.key(90).unwrap()).unwrap().beyond_root;
    let area = Bounds {
        origin: Point::default(),
        size: c.viewport,
    };
    c.set_overlay_area(Some(area));
    c.commit();
    c.commit();
    assert!(beyond(&c));
    c.set_overlay_area(None);
    c.commit();
    assert!(!beyond(&c));
}

#[test]
fn an_overlay_beside_a_held_view_follows_its_own_padding() {
    use StyleValue::Number;

    use crate::overlay::{OverlayAnchor, Placement};
    let mut c = sectioned_page();
    popup_below(&mut c, OverlayAnchor::Beside { node: 10, edges: 6 });
    let right = crate::OverlayProp::Placement(Placement::Right);
    apply(&mut c, vec![overlay_prop(90, right)]);
    let (_, y) = popup_after_scroll(&mut c, 2, 0.0, 200.0);
    // Its first row, not its edge, stays level with the trigger, also while
    // the popup keeps its size.
    let size = |height: f32, top: f32, bottom: f32| {
        vec![
            style_op(92, &[("height", Number(height))]),
            style_op(
                90,
                &[
                    ("paddingTop", Number(top)),
                    ("paddingBottom", Number(bottom)),
                ],
            ),
        ]
    };
    for (top, bottom) in [(6.0, 0.0), (2.0, 4.0), (0.0, 6.0)] {
        apply(&mut c, size(10.0, top, bottom));
        c.commit();
        let popup = shown_at(&c, 90);
        assert_eq!((popup.size.height.0, popup.origin.y.0), (16.0, y - top));
    }
}

#[test]
fn an_open_overlay_does_not_stay_by_a_held_anchor_that_is_gone() {
    use StyleValue::Number;
    let mut c = sectioned_page();
    popup_below(&mut c, crate::overlay::OverlayAnchor::Node(10));
    popup_after_scroll(&mut c, 2, 0.0, 200.0);
    // Its trigger goes as the popup is laid out again, no larger than before.
    let (parent, child) = (8, 10);
    let size = [
        ("width", Number(30.0)),
        ("height", Number(16.0)),
        ("paddingTop", Number(2.0)),
    ];
    apply(
        &mut c,
        vec![Op::Remove { parent, child }, style_op(92, &size)],
    );
    c.commit();
    assert_eq!(shown_at(&c, 90).origin, Point::default());
}

#[test]
fn an_open_overlay_looks_for_pins_again_only_when_those_around_its_anchor_change() {
    let mut c = popup_by_a_list(&[0, 10], Some(Some(3)));
    let mut stick = |rows: &[u32]| {
        let before = c.anchor_paths_epoch;
        apply(&mut c, vec![prop_op(2, Prop::StickyIndices(rows.to_vec()))]);
        c.commit();
        c.anchor_paths_epoch != before
    };
    assert!(!stick(&[0, 2, 10]), "another row sticks");
    assert!(!stick(&[0]), "other rows no longer stick");
    assert!(stick(&[0, 3]), "the anchor's row sticks");
    assert!(!stick(&[1, 3]), "another row sticks beside it");
    assert!(stick(&[1]), "the anchor's row no longer sticks");
}

/// A list with sticky rows `sticky` (2), and the popup (90) of a trigger ten
/// views deep, as in an app's row: in the list's row `row`, or in the root view
/// beside the list for `Some(None)`; `None` opens no popup.
fn popup_by_a_list(sticky: &[u32], row: Option<Option<u32>>) -> Core<FakeEngine> {
    let (mut c, _, _) = list_with_sticky_rows(sticky);
    if let Some(row) = row {
        let parent = row.map_or(ROOT_ID, |row| cell_showing(&c, 2, row));
        popup_of_a_deep_trigger(&mut c, parent);
    }
    c.commit();
    c
}

/// Opens the popup (90) of a trigger (80) ten views down in `parent`.
fn popup_of_a_deep_trigger(c: &mut Core<FakeEngine>, mut parent: NodeId) {
    for id in (60..80).step_by(2) {
        add(c, id, Tag::View, parent, &[]);
        parent = id;
    }
    let trigger = [
        ("height", StyleValue::Number(20.0)),
        ("width", StyleValue::Number(60.0)),
    ];
    add(c, 80, Tag::View, parent, &trigger);
    popup_below(c, crate::overlay::OverlayAnchor::Node(80));
}

/// Prints the median time of `step`, given how many ran before it.
fn bench_steps(name: &str, c: &mut Core<FakeEngine>, step: impl Fn(&mut Core<FakeEngine>, u32)) {
    const STEPS: u32 = 2_000;
    let run = |c: &mut Core<FakeEngine>| {
        let start = std::time::Instant::now();
        for i in 0..STEPS {
            step(c, i);
        }
        start.elapsed() / STEPS
    };
    run(c);
    let mut runs: Vec<_> = (0..25).map(|_| run(c)).collect();
    runs.sort_unstable();
    eprintln!("{name}: {:?} a step", runs[runs.len() / 2]);
}

/// Measure placement after a scroll or layout, and the cost of tracking
/// transforms when there is no popup. Run with `--release -- --ignored
/// --nocapture --test-threads=1`.
#[test]
#[ignore]
fn bench_overlay_anchor_translations() {
    use StyleValue::{Number, Str};

    use crate::overlay::OverlayAnchor;

    let scroll = |c: &mut Core<FakeEngine>, i: u32| {
        c.set_scroll_offset(2, point(px(0.0), px(100.0 + (i % 40) as f32)), u32::MAX);
        std::hint::black_box(c.commit());
    };
    let mut c = sectioned_page();
    popup_below(&mut c, OverlayAnchor::Node(10));
    bench_steps("sticky", &mut c, scroll);

    let mut c = core();
    bench_steps("insert and release", &mut c, |c, _| {
        add(c, 2, Tag::View, ROOT_ID, &[]);
        std::hint::black_box(c.commit());
        apply(c, vec![Op::Release { id: 2 }]);
        std::hint::black_box(c.commit());
    });

    for (case, depth, translated, beside) in [
        ("elsewhere", 1, 0, false),
        ("one translation", 1, 1, false),
        ("five translations", 20, 5, false),
        ("twenty translations", 20, 20, false),
        ("twenty translations, beside", 20, 20, true),
    ] {
        let mut c = core();
        add(
            &mut c,
            2,
            Tag::Scroll,
            ROOT_ID,
            &[("height", Number(400.0))],
        );
        add(&mut c, 4, Tag::View, 2, &[("height", Number(200.0))]);
        let mut parent = 2;
        for i in 0..depth {
            let id = 10 + i * 2;
            add(&mut c, id, Tag::View, parent, &[]);
            if i < translated {
                apply(&mut c, vec![class_op(id, "translate-x-2")]);
            }
            parent = id;
        }
        add(
            &mut c,
            80,
            Tag::View,
            parent,
            &[("height", Number(20.0)), ("width", Number(40.0))],
        );
        add(&mut c, 82, Tag::View, 2, &[("height", Number(2000.0))]);
        add(&mut c, 96, Tag::View, ROOT_ID, &[]);
        let anchor = if beside {
            OverlayAnchor::Beside {
                node: 80,
                edges: parent,
            }
        } else {
            OverlayAnchor::Node(80)
        };
        popup_below(&mut c, anchor);
        let first = popup_after_scroll(&mut c, 2, 0.0, 100.0);
        let next = popup_after_scroll(&mut c, 2, 0.0, 101.0);
        assert_eq!(next, (first.0, first.1 - 1.0));
        if translated == 0 {
            bench_steps("plain", &mut c, scroll);
            apply(&mut c, vec![class_op(96, "translate-x-2")]);
            assert_eq!(popup_after_scroll(&mut c, 2, 0.0, 100.0), first);
        }
        bench_steps(case, &mut c, scroll);
        if translated == 5 {
            bench_steps("five translations, layout", &mut c, |c, i| {
                apply(
                    c,
                    vec![style_op(96, &[("height", Number(10.0 + (i % 2) as f32))])],
                );
                std::hint::black_box(c.commit());
            });
        }
    }

    // Alternate adding and removing a transform, one commit per step.
    let toggle = |c: &mut Core<FakeEngine>, i: u32| {
        let op = if i.is_multiple_of(2) {
            style_op(4, &[("transform", Str("translateX(8px)"))])
        } else {
            style_op(4, &[])
        };
        c.apply(op).unwrap();
        std::hint::black_box(c.commit());
    };
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &at(0.0, 0.0, 40.0, 20.0));
    add(&mut c, 4, Tag::View, ROOT_ID, &[]);
    c.commit();
    bench_steps("toggle, no popup", &mut c, toggle);
    popup_below(&mut c, OverlayAnchor::Node(2));
    let before = shown_at(&c, 90);
    let key = c.key(4).unwrap();
    for i in 0..2 {
        toggle(&mut c, i);
        let transform = &c.nodes[key as usize].view_style.transform;
        assert_eq!(transform.ops().is_empty(), i == 1);
        assert_eq!(shown_at(&c, 90), before);
    }
    bench_steps("toggle elsewhere", &mut c, toggle);
}

/// What one step of a list's scroll costs with a popup open.
///
/// `cargo test --release -p nsh-core --lib bench_scroll_beside_an_open_overlay
/// -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_scroll_beside_an_open_overlay() {
    for (name, sticky, row) in [
        ("no overlay", &[0, 10][..], None),
        ("outside the list", &[0, 10], Some(None)),
        ("in a row of a list without sticky rows", &[], Some(Some(3))),
        ("in a plain row", &[0, 10], Some(Some(3))),
        ("in a sticky row", &[0, 10], Some(Some(0))),
    ] {
        let mut c = popup_by_a_list(sticky, row);
        // Within what is rendered: the steps bind no rows.
        bench_steps(name, &mut c, |c, i| {
            let y = 100.0 + (i % 40) as f32;
            c.set_scroll_offset(2, point(px(0.0), px(y)), u32::MAX);
            std::hint::black_box(c.commit());
        });
    }
}

/// What a commit costs with a popup open that lays out a view beside the list
/// or scroll view its trigger is in, lays out what the popup shows, puts a view
/// in the page in place of another, moves where rows stick, makes the popup
/// anew, or opens and closes it.
///
/// `cargo test --release -p nsh-core --lib bench_commits_under_an_open_overlay
/// -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_commits_under_an_open_overlay() {
    use StyleValue::{Number, Str};
    let page = |position| {
        let mut c = core();
        add(
            &mut c,
            2,
            Tag::Scroll,
            ROOT_ID,
            &[("height", Number(400.0))],
        );
        let heading = [
            ("position", Str(position)),
            ("top", Number(0.0)),
            ("height", Number(40.0)),
        ];
        add(&mut c, 6, Tag::View, 2, &heading);
        add(&mut c, 12, Tag::View, 2, &[("height", Number(2000.0))]);
        popup_of_a_deep_trigger(&mut c, 6);
        c
    };
    let cases = [
        ("no overlay", popup_by_a_list(&[0, 10], None)),
        ("in a page without sticky views", page("relative")),
        ("outside the list", popup_by_a_list(&[0, 10], Some(None))),
        (
            "in a row of a list without sticky rows",
            popup_by_a_list(&[], Some(Some(3))),
        ),
        ("in a plain row", popup_by_a_list(&[0, 10], Some(Some(3)))),
        ("in a sticky row", popup_by_a_list(&[0, 10], Some(Some(0)))),
        ("in a sticky view", page("sticky")),
    ];
    for (name, mut c) in cases {
        add(&mut c, 96, Tag::View, ROOT_ID, &[("height", Number(10.0))]);
        c.set_scroll_offset(2, point(px(0.0), px(100.0)), u32::MAX);
        c.commit();
        let lay_out = |c: &mut Core<FakeEngine>, id, i| {
            let height = Number(10.0 + (i % 2) as f32);
            apply(c, vec![style_op(id, &[("height", height)])]);
            std::hint::black_box(c.commit());
        };
        bench_steps(&format!("{name}, layout"), &mut c, |c, i| lay_out(c, 96, i));
        bench_steps(&format!("{name}, insert"), &mut c, |c, i| {
            let (id, last) = (200_000 + i % 2 * 2, 200_002 - i % 2 * 2);
            if c.key(last).is_ok() {
                apply(c, vec![Op::Release { id: last }]);
            }
            add(c, id, Tag::View, ROOT_ID, &[("height", Number(10.0))]);
            std::hint::black_box(c.commit());
        });
        if name == "no overlay" {
            continue;
        }
        bench_steps(&format!("{name}, popup layout"), &mut c, |c, i| {
            lay_out(c, 92, i);
        });
        // The list's rows stick 1 further down and back.
        if c.nodes[c.key(2).unwrap() as usize].list.is_some() {
            bench_steps(&format!("{name}, other ranges"), &mut c, |c, i| {
                let prop = Prop::StickyOffset(Points((i % 2) as f32));
                apply(c, vec![Op::SetProp { id: 2, prop }]);
                std::hint::black_box(c.commit());
            });
        }
        bench_steps(&format!("{name}, new popup"), &mut c, |c, _| {
            apply(c, vec![Op::Release { id: 92 }, Op::Release { id: 90 }]);
            popup_below(c, crate::overlay::OverlayAnchor::Node(80));
        });
        bench_steps(&format!("{name}, open or close"), &mut c, |c, i| {
            let (parent, child) = (ROOT_ID, 90);
            let before = None;
            apply(
                c,
                vec![match i % 2 {
                    0 => Op::Remove { parent, child },
                    _ => Op::Insert {
                        parent,
                        child,
                        before,
                    },
                }],
            );
            std::hint::black_box(c.commit());
        });
    }
}

#[test]
fn overlays_with_a_cover_lay_that_view_over_the_anchor() {
    use StyleValue::Number;
    let mut c = core();
    // A trigger 80 × 30 at (40, 100).
    add(
        &mut c,
        2,
        Tag::View,
        ROOT_ID,
        &[
            ("marginLeft", Number(40.0)),
            ("marginTop", Number(100.0)),
            ("width", Number(80.0)),
            ("height", Number(30.0)),
        ],
    );
    // A list of three 20-point rows under 4 points of padding.
    add(&mut c, 8, Tag::Overlay, ROOT_ID, &[]);
    add(
        &mut c,
        10,
        Tag::View,
        8,
        &[("width", Number(100.0)), ("padding", Number(4.0))],
    );
    for id in [12, 14, 16] {
        add(&mut c, id, Tag::View, 10, &[("height", Number(20.0))]);
    }
    apply(
        &mut c,
        vec![
            overlay_prop(
                8,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
            ),
            overlay_prop(8, crate::OverlayProp::Cover(Some(14))),
        ],
    );
    let batch = c.commit().unwrap();
    // At the trigger's start, the second row (4, 24 in the list) with
    // its middle on the trigger's.
    assert_eq!(frame_of(&batch, 8), Some(rect(40.0, 81.0, 100.0, 68.0)));
    // A row added before it moves it in the list: it is found again.
    add(&mut c, 18, Tag::View, 10, &[("height", Number(20.0))]);
    apply(
        &mut c,
        vec![Op::Insert {
            parent: 10,
            child: 18,
            before: Some(12),
        }],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 8), Some(rect(40.0, 61.0, 100.0, 88.0)));
}

#[test]
fn overlays_beside_a_row_go_outside_the_menu_around_it() {
    use StyleValue::Number;
    let mut c = core();
    // A menu 100 wide at (20, 0) with 6 points of padding, a 20-tall row in
    // it.
    add(
        &mut c,
        2,
        Tag::View,
        ROOT_ID,
        &[
            ("marginLeft", Number(20.0)),
            ("width", Number(100.0)),
            ("padding", Number(6.0)),
            ("alignSelf", StyleValue::Str("flex-start")),
        ],
    );
    add(&mut c, 4, Tag::View, 2, &[("height", Number(20.0))]);
    add(&mut c, 8, Tag::Overlay, ROOT_ID, &[]);
    add(
        &mut c,
        10,
        Tag::View,
        8,
        &[("width", Number(40.0)), ("height", Number(30.0))],
    );
    apply(
        &mut c,
        vec![
            overlay_prop(
                8,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Beside {
                    node: 4,
                    edges: 2,
                }),
            ),
            overlay_prop(
                8,
                crate::OverlayProp::Placement(crate::overlay::Placement::Right),
            ),
            overlay_prop(8, crate::OverlayProp::Align(crate::overlay::Align::Start)),
            overlay_prop(8, crate::OverlayProp::Offset(crate::geometry::px(4.0))),
            // At the window's top edge: no snap margin to keep.
            overlay_prop(8, crate::OverlayProp::Margin(crate::geometry::px(0.0))),
        ],
    );
    let batch = c.commit().unwrap();
    // Past the menu's right edge (120) by the offset, level with the row
    // (6), not past the row's edge (114).
    assert_eq!(frame_of(&batch, 8), Some(rect(124.0, 6.0, 40.0, 30.0)));
}

#[test]
fn overlays_anchored_to_content_go_by_what_the_wrapper_draws() {
    use StyleValue::Number;
    let mut c = core();
    // Up to the window's edges: no snap margin.
    c.set_snap_to_window_margin(crate::geometry::px(0.0));
    // A wrapper the root stretches, around an 80 × 30 trigger.
    add(
        &mut c,
        2,
        Tag::View,
        ROOT_ID,
        &[("paddingTop", Number(50.0))],
    );
    add(&mut c, 4, Tag::View, 2, &[]);
    add(
        &mut c,
        6,
        Tag::View,
        4,
        &[
            ("width", Number(80.0)),
            ("height", Number(30.0)),
            ("alignSelf", StyleValue::Str("flex-start")),
        ],
    );
    add(&mut c, 8, Tag::Overlay, 2, &[]);
    add(
        &mut c,
        10,
        Tag::View,
        8,
        &[("width", Number(40.0)), ("height", Number(20.0))],
    );
    apply(
        &mut c,
        vec![overlay_prop(
            8,
            crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Content(4)),
        )],
    );
    let batch = c.commit().unwrap();
    // Centered below the trigger (0, 50, 80 × 30), not the 320-wide wrapper.
    assert_eq!(frame_of(&batch, 8), Some(rect(20.0, 80.0, 40.0, 20.0)));
    // Against the wrapper itself: centered on its width.
    apply(
        &mut c,
        vec![overlay_prop(
            8,
            crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(4)),
        )],
    );
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 8), Some(rect(140.0, 80.0, 40.0, 20.0)));
    // A trigger with padding and a border around its label: its whole box,
    // so the overlay's start lines up with the trigger's edge.
    add(
        &mut c,
        12,
        Tag::View,
        2,
        &[
            ("paddingLeft", Number(10.0)),
            ("paddingRight", Number(10.0)),
            ("borderWidth", Number(1.0)),
            ("alignSelf", StyleValue::Str("flex-start")),
        ],
    );
    add(
        &mut c,
        14,
        Tag::View,
        12,
        &[("width", Number(30.0)), ("height", Number(16.0))],
    );
    apply(
        &mut c,
        vec![
            overlay_prop(
                8,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Content(12)),
            ),
            overlay_prop(8, crate::OverlayProp::Align(crate::overlay::Align::Start)),
        ],
    );
    let batch = c.commit().unwrap();
    // The trigger (0, 80, 52 × 18) below the first one.
    assert_eq!(frame_of(&batch, 8), Some(rect(0.0, 98.0, 40.0, 20.0)));
    // A trigger 28 points tall, its 16-point label centered: below its
    // own bottom edge, not its label's.
    add(
        &mut c,
        16,
        Tag::View,
        2,
        &[
            ("height", Number(28.0)),
            ("justifyContent", StyleValue::Str("center")),
            ("alignSelf", StyleValue::Str("flex-start")),
        ],
    );
    add(
        &mut c,
        18,
        Tag::View,
        16,
        &[("width", Number(30.0)), ("height", Number(16.0))],
    );
    apply(
        &mut c,
        vec![overlay_prop(
            8,
            crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Content(16)),
        )],
    );
    let batch = c.commit().unwrap();
    // The trigger (0, 98, 30 × 28) below the second one.
    assert_eq!(frame_of(&batch, 8), Some(rect(0.0, 126.0, 40.0, 20.0)));
}

#[test]
fn a_tooltip_element_is_shown_as_it_is() {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(&mut c, 4, Tag::Text, ROOT_ID, &[]);
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: ROOT_ID,
                child: 4,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Tooltip(crate::overlay::TooltipContent::Node(4)),
            },
            // Shown whatever the pointer does.
            Op::SetProp {
                id: 2,
                prop: Prop::Tooltip(crate::overlay::TooltipContent::Node(4)),
            },
        ],
    );
    c.commit();
    let key = c.key(4).unwrap();
    let overlay = c.nodes[key as usize].parent;
    assert_eq!(c.nodes[overlay as usize].kind, Kind::Overlay);
    assert_eq!(c.nodes[c.nodes[overlay as usize].parent as usize].id, 2);
    // Another element in its place: the first leaves (still JS's).
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 8,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Tooltip(crate::overlay::TooltipContent::Node(8)),
            },
        ],
    );
    c.commit();
    assert_eq!(c.nodes[c.key(4).unwrap() as usize].parent, NO_KEY);
    // Released with the element.
    let made = c.overlay_state.tooltips[&2];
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
    c.commit();
    assert!(c.overlay_state.tooltips.is_empty());
    assert!(c.key(made.overlay).is_err());
}

#[test]
fn a_tooltip_element_that_is_a_hint_overlay_is_the_tooltip_itself() {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    // As `nsh-base`'s `Tooltip` makes it: a hint overlay, out of the tree.
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 4,
                tag: Tag::Overlay,
            },
            overlay_prop(
                4,
                crate::OverlayProp::Hint(Some(std::time::Duration::from_millis(300))),
            ),
            Op::SetProp {
                id: 2,
                prop: Prop::Tooltip(crate::overlay::TooltipContent::Node(4)),
            },
        ],
    );
    let wrapper = c.overlay_state.tooltips[&2].overlay;
    c.commit();
    let made = c.overlay_state.tooltips[&2];
    assert_eq!(made.overlay, 4);
    assert!(c.key(wrapper).is_err(), "the core's own overlay is gone");
    let key = c.key(4).unwrap();
    assert_eq!(c.nodes[c.nodes[key as usize].parent as usize].id, 2);
    // Another tooltip: it leaves the element, still JS's.
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 8,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Tooltip(crate::overlay::TooltipContent::Node(8)),
            },
        ],
    );
    c.commit();
    assert_eq!(c.nodes[c.key(4).unwrap() as usize].parent, NO_KEY);
    assert_ne!(c.overlay_state.tooltips[&2].overlay, 4);
}

#[test]
fn a_hint_tooltip_in_a_long_view_leaves_no_released_child() {
    // Enough children for a released one to be let go of later: the hint
    // the core made in the view gives way to the app's in the commit.
    for tag in [Tag::Text, Tag::View] {
        let mut c = core_on(crate::platform::Os::MacOs);
        add(&mut c, 2, tag, ROOT_ID, &[]);
        for i in 0..40 {
            add(&mut c, 100 + i, Tag::View, 2, &[]);
        }
        give_hint_tooltip(&mut c, 2, 300, std::time::Duration::ZERO);
        apply(
            &mut c,
            vec![
                Op::CreateText {
                    id: 302,
                    text: "Saves it".into(),
                },
                Op::Insert {
                    parent: 300,
                    child: 302,
                    before: None,
                },
            ],
        );
        let batch = c.commit().unwrap();
        assert_eq!(
            named_in(&batch, 2),
            Some(Some("Saves it".into())),
            "{tag:?}"
        );
        let key = c.key(2).unwrap();
        let children = &c.nodes[key as usize].children;
        assert_eq!(children.len(), 41, "{tag:?}: its own and the tooltip");
        assert!(children.iter().all(|&k| c.own_child(key, k)), "{tag:?}");
    }
}

#[test]
fn a_tooltip_names_no_element_with_text_or_says_more_than_text() {
    use StyleValue::Number;
    let mut c = core();
    // A button with its own text: the tooltip is a hint, not its name.
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(&mut c, 4, Tag::Text, 2, &[]);
    apply(
        &mut c,
        vec![
            Op::CreateText {
                id: 6,
                text: "Save".into(),
            },
            Op::Insert {
                parent: 4,
                child: 6,
                before: None,
            },
        ],
    );
    give_tooltip(&mut c, 2, 20, "Save the file");
    // An icon-only button whose tooltip holds an image too.
    add(&mut c, 8, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 30,
                tag: Tag::View,
            },
            Op::Create {
                id: 32,
                tag: Tag::Image,
            },
            Op::Create {
                id: 34,
                tag: Tag::Text,
            },
            Op::CreateText {
                id: 36,
                text: "Open".into(),
            },
            Op::Insert {
                parent: 34,
                child: 36,
                before: None,
            },
            Op::Insert {
                parent: 30,
                child: 32,
                before: None,
            },
            Op::Insert {
                parent: 30,
                child: 34,
                before: None,
            },
            Op::SetProp {
                id: 8,
                prop: Prop::Tooltip(crate::overlay::TooltipContent::Node(30)),
            },
        ],
    );
    c.commit();
    for id in [2, 8] {
        let key = c.key(id).unwrap();
        assert_eq!(
            c.nodes[key as usize]
                .props
                .as_ref()
                .and_then(|p| p.accessibility.label.clone()),
            None,
            "{id} has no name from its tooltip"
        );
    }
}

#[test]
fn a_tooltip_that_is_a_hint_overlay_names_by_the_text_inside_it() {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    // As `nsh-base`'s `Tooltip` makes it: a hint overlay, its text inside.
    give_hint_tooltip(&mut c, 2, 4, std::time::Duration::from_millis(300));
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 6,
                tag: Tag::Text,
            },
            Op::CreateText {
                id: 8,
                text: "Bold".into(),
            },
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
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(named_in(&batch, 2), Some(Some("Bold".into())));
}

#[test]
fn a_tooltip_shows_for_the_focus_the_keyboard_moved_only() {
    use StyleValue::Number;

    use crate::{platform::InputModality, tailwind::state::FOCUSED};
    let mut c = core_on(crate::platform::Os::Windows);
    // A trigger with a tooltip (2), and a view with none (8).
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(&mut c, 8, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    give_tooltip(&mut c, 2, 4, "Saves it");
    c.commit();
    assert!(!tooltip_shown(&c, 2));
    // A press gives the trigger the focus (a click, or the app's
    // `focus()` after one): no hint for that focus.
    c.set_input_modality(InputModality::Pointer);
    c.set_states(2, FOCUSED);
    c.commit();
    assert!(!tooltip_shown(&c, 2), "a press's focus shows no hint");
    // A key typed with the focus where it is shows the focus, not the
    // hint: only a move decides.
    c.set_input_modality(InputModality::Keyboard);
    c.commit();
    assert!(focus_visible(&c, 2));
    assert!(!tooltip_shown(&c, 2), "a key alone shows no hint");
    // Tab to the next view, and Shift+Tab back: the keyboard's focus
    // shows it at once, as the platforms report the move (the view it
    // reaches first).
    c.set_states(8, FOCUSED);
    c.set_states(2, 0);
    c.commit();
    assert!(!tooltip_shown(&c, 2));
    c.set_states(2, FOCUSED);
    c.set_states(8, 0);
    let batch = c.commit().unwrap();
    assert!(tooltip_shown(&c, 2), "the keyboard's focus shows it");
    assert_eq!(texts_of(&batch), ["Saves it"]);
    // A press elsewhere takes the focus and hides it; a press back on the
    // trigger shows none.
    c.set_input_modality(InputModality::Pointer);
    c.set_states(8, FOCUSED);
    c.set_states(2, 0);
    c.commit();
    assert!(!tooltip_shown(&c, 2));
    c.set_states(2, FOCUSED);
    c.set_states(8, 0);
    c.commit();
    assert!(!tooltip_shown(&c, 2));
}

/// One unrelated tooltip beside a large tree: the tree's mount and moves
/// must not scan its subtrees once per node only because the tooltip exists.
/// `cargo test --release -p nsh-core --lib bench_overlay_tree_mount_and_move
/// -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_overlay_tree_mount_and_move() {
    const DEPTH: u32 = 6;
    const CONTAINER: NodeId = 900_000;
    const MOVED_TO: NodeId = 900_002;
    const FIRST: NodeId = 100_000;
    for rows in [2_000u32, 4_000] {
        let mut mounts = Vec::new();
        let mut moves = Vec::new();
        for _ in 0..5 {
            let mut c = toolbar_core(&[2]);
            give_tooltip(&mut c, 2, 4, "Unrelated");
            add(&mut c, CONTAINER, Tag::View, ROOT_ID, &[]);
            add(&mut c, MOVED_TO, Tag::View, ROOT_ID, &[]);
            c.commit();

            let ops = deep_rows_ops(rows, DEPTH, CONTAINER, FIRST);
            let start = std::time::Instant::now();
            apply(&mut c, ops);
            c.commit().unwrap();
            mounts.push(start.elapsed());

            let mut moving = Vec::new();
            for row in 0..rows {
                let id = FIRST + row * DEPTH;
                moving.push(Op::Remove {
                    parent: CONTAINER,
                    child: id,
                });
                moving.push(Op::Insert {
                    parent: MOVED_TO,
                    child: id,
                    before: None,
                });
            }
            let start = std::time::Instant::now();
            apply(&mut c, moving);
            c.commit().unwrap();
            moves.push(start.elapsed());
        }
        eprintln!(
            "{rows} rows x depth {DEPTH}, one tooltip: mount {:?}, move {:?}",
            mounts.iter().min().unwrap(),
            moves.iter().min().unwrap()
        );
    }
}

#[test]
fn a_tooltip_shows_at_once_after_the_pointer_left_one_it_showed() {
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = toolbar_core(&[2, 8, 14]);
    give_tooltip(&mut c, 2, 4, "Move");
    give_tooltip(&mut c, 8, 10, "Pen");
    give_tooltip(&mut c, 14, 16, "Text");
    c.commit();
    let mouse = EventPayload::Mouse(crate::MouseEvent::default());
    let wait = |c: &mut Core<FakeEngine>, ms: u64| {
        clock.advance_to(crate::time::now() + std::time::Duration::from_millis(ms));
        c.run_component_tasks();
        c.commit();
    };
    // The pointer rests on the first tool: its tooltip shows after its
    // delay.
    c.component_event(2, EventKind::MouseEnter, &mouse);
    wait(&mut c, 499);
    assert!(!tooltip_shown(&c, 2));
    wait(&mut c, 1);
    assert!(tooltip_shown(&c, 2));
    // It moves on to the next tool: that one's shows at once.
    c.component_event(2, EventKind::MouseLeave, &mouse);
    c.component_event(8, EventKind::MouseEnter, &mouse);
    c.commit();
    assert!(!tooltip_shown(&c, 2));
    assert!(tooltip_shown(&c, 8), "at once after one the pointer showed");
    // Off the toolbar for a moment, then on the third: still at once.
    c.component_event(8, EventKind::MouseLeave, &mouse);
    wait(&mut c, 299);
    assert!(!tooltip_shown(&c, 8));
    c.component_event(14, EventKind::MouseEnter, &mouse);
    c.commit();
    assert!(tooltip_shown(&c, 14), "within the grace period");
    // Back to the tool it just left: at once too.
    c.component_event(14, EventKind::MouseLeave, &mouse);
    c.component_event(14, EventKind::MouseEnter, &mouse);
    c.commit();
    assert!(tooltip_shown(&c, 14));
    // Away for the whole grace period: the next waits its delay again.
    c.component_event(14, EventKind::MouseLeave, &mouse);
    wait(&mut c, 300);
    c.component_event(2, EventKind::MouseEnter, &mouse);
    wait(&mut c, 499);
    assert!(!tooltip_shown(&c, 2), "the grace period is over");
    wait(&mut c, 1);
    assert!(tooltip_shown(&c, 2));
    // The pointer comes to a tool inside another whose tooltip it shows
    // (it left none): at once, and the outer one's gives way to it (only
    // the innermost hovered tooltip shows).
    let inner = 20;
    add(
        &mut c,
        inner,
        Tag::View,
        2,
        &[("height", StyleValue::Number(10.0))],
    );
    give_tooltip(&mut c, inner, 22, "Inner");
    c.commit();
    c.component_event(inner, EventKind::MouseEnter, &mouse);
    c.commit();
    assert!(
        tooltip_shown(&c, inner),
        "while one the pointer showed is up"
    );
    assert!(!tooltip_shown(&c, 2), "the innermost alone shows");
}

/// A popup opened against a tool with no press on it (a shortcut, hover or
/// the app opens it) and the tool's tooltip: the tooltip would cover it.
#[test]
fn a_popup_and_its_views_tooltip_do_not_show_together() {
    use crate::overlay::OverlayAnchor;

    const TOOL: NodeId = 2;
    const POPUP: NodeId = 30;
    let mouse = EventPayload::Mouse(crate::MouseEvent::default());
    let popup_shown = |c: &Core<FakeEngine>| {
        let key = c.key(POPUP).ok();
        key.and_then(|k| c.overlay(k))
            .is_some_and(|s| s.host.is_some())
    };
    // How the popup names the tool: its anchor, or the trigger of one placed
    // against something else.
    for prop in [
        crate::OverlayProp::Anchor(OverlayAnchor::Node(TOOL)),
        crate::OverlayProp::Trigger(Some(Some(TOOL))),
    ] {
        let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        let mut c = toolbar_core(&[TOOL, 8]);
        // The keyboard's focus shows a tooltip there, not on macOS.
        c.set_environment(crate::element::Environment {
            os: crate::platform::Os::Windows,
            idiom: crate::platform::Idiom::Desktop,
            ..crate::element::Environment::default()
        });
        give_tooltip(&mut c, TOOL, 4, "Move");
        give_tooltip(&mut c, 8, 10, "Pen");
        c.commit();
        let wait = |c: &mut Core<FakeEngine>, ms: u64| {
            clock.advance_to(crate::time::now() + std::time::Duration::from_millis(ms));
            c.run_component_tasks();
            c.commit();
        };
        let open = |c: &mut Core<FakeEngine>| {
            apply(
                c,
                vec![
                    Op::Create {
                        id: POPUP,
                        tag: Tag::Overlay,
                    },
                    overlay_prop(POPUP, prop),
                    Op::Insert {
                        parent: ROOT_ID,
                        child: POPUP,
                        before: None,
                    },
                ],
            );
            c.commit();
            assert!(popup_shown(c), "{prop:?}");
        };
        let close = |c: &mut Core<FakeEngine>| {
            apply(
                c,
                vec![
                    Op::Remove {
                        parent: ROOT_ID,
                        child: POPUP,
                    },
                    Op::Release { id: POPUP },
                ],
            );
            c.commit();
        };

        // It opens while the tooltip waits: the tooltip never shows.
        c.component_event(TOOL, EventKind::MouseEnter, &mouse);
        wait(&mut c, 300);
        open(&mut c);
        wait(&mut c, 1000);
        assert!(!tooltip_shown(&c, TOOL), "{prop:?}: the delay ran out");
        // Nor once it closed, with the pointer still there.
        close(&mut c);
        wait(&mut c, 1000);
        assert!(!tooltip_shown(&c, TOOL), "{prop:?}: closed");

        // It opens with the tooltip up: the tooltip hides in that commit.
        c.component_event(TOOL, EventKind::MouseLeave, &mouse);
        wait(&mut c, 1000);
        c.component_event(TOOL, EventKind::MouseEnter, &mouse);
        wait(&mut c, 500);
        assert!(tooltip_shown(&c, TOOL), "{prop:?}: the pointer came anew");
        open(&mut c);
        assert!(!tooltip_shown(&c, TOOL), "{prop:?}: up as it opened");

        // Another tool's tooltip is not in its way.
        c.component_event(TOOL, EventKind::MouseLeave, &mouse);
        c.component_event(8, EventKind::MouseEnter, &mouse);
        wait(&mut c, 500);
        assert!(tooltip_shown(&c, 8), "{prop:?}: another tool's");
        close(&mut c);

        c.component_event(8, EventKind::MouseLeave, &mouse);
        wait(&mut c, 1000);

        // One open elsewhere comes to the tool as its tooltip waits.
        apply(
            &mut c,
            vec![
                Op::Create {
                    id: POPUP,
                    tag: Tag::Overlay,
                },
                overlay_prop(POPUP, crate::OverlayProp::Anchor(OverlayAnchor::Node(8))),
                Op::Insert {
                    parent: ROOT_ID,
                    child: POPUP,
                    before: None,
                },
            ],
        );
        c.commit();
        c.component_event(TOOL, EventKind::MouseEnter, &mouse);
        wait(&mut c, 300);
        apply(&mut c, vec![overlay_prop(POPUP, prop)]);
        c.commit();
        wait(&mut c, 1000);
        assert!(!tooltip_shown(&c, TOOL), "{prop:?}: it moved there");
        close(&mut c);
        c.component_event(TOOL, EventKind::MouseLeave, &mouse);

        // The keyboard's focus shows one too, until the popup it opens.
        c.set_input_modality(crate::platform::InputModality::Keyboard);
        c.set_states(TOOL, crate::tailwind::state::FOCUSED);
        c.commit();
        assert!(tooltip_shown(&c, TOOL), "{prop:?}: the focus shows it");
        open(&mut c);
        assert!(!tooltip_shown(&c, TOOL), "{prop:?}: the focus stays");
    }
}

/// A row with a tooltip and an item in it with its own: only the innermost
/// shows. The row's waits while the pointer is on the item, and comes back
/// when the pointer returns to the row.
#[test]
fn only_the_innermost_tooltip_shows() {
    use StyleValue::Number;
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = core_on(crate::platform::Os::Linux);
    add(
        &mut c,
        2,
        Tag::View,
        ROOT_ID,
        &[
            ("marginTop", Number(100.0)),
            ("width", Number(300.0)),
            ("height", Number(40.0)),
        ],
    );
    add(
        &mut c,
        4,
        Tag::View,
        2,
        &[("width", Number(80.0)), ("height", Number(40.0))],
    );
    add(
        &mut c,
        6,
        Tag::View,
        4,
        &[("width", Number(20.0)), ("height", Number(20.0))],
    );
    // One at a time: the core's own ids for a tooltip's overlay come per commit.
    give_tooltip(&mut c, 2, 10, "The row");
    c.commit();
    give_tooltip(&mut c, 4, 14, "The tab");
    c.commit();
    give_tooltip(&mut c, 6, 18, "The close");
    c.commit();
    assert_eq!(c.overlay_state.tooltips.len(), 3);
    let rest = |c: &mut Core<FakeEngine>| {
        clock.advance_to(crate::time::now() + std::time::Duration::from_millis(600));
        c.run_component_tasks();
        c.commit()
    };
    // Which tooltip is up: its hint overlay's own state (the element's `tooltip`, `CoreTooltip`).
    let shown = |c: &Core<FakeEngine>| -> Vec<String> {
        [(2, "The row"), (4, "The tab"), (6, "The close")]
            .iter()
            .filter(|(on, _)| {
                c.overlay_state
                    .tooltips
                    .get(on)
                    .and_then(|t| c.key(t.overlay).ok())
                    .and_then(|k| c.overlay(k))
                    .is_some_and(|s| s.hint_shown())
            })
            .map(|(_, t)| t.to_string())
            .collect()
    };
    let mouse = EventPayload::Mouse(crate::MouseEvent::default());
    // The pointer comes over the row, then onto the tab inside it.
    c.component_event(2, EventKind::MouseEnter, &mouse);
    c.component_event(4, EventKind::MouseEnter, &mouse);
    rest(&mut c);
    assert_eq!(
        shown(&c),
        ["The tab"],
        "the tab's alone, never the row's with it"
    );
    // Back onto the row (the tab left; the row never did): the row's comes once the pointer rests.
    c.component_event(4, EventKind::MouseLeave, &mouse);
    rest(&mut c);
    assert_eq!(shown(&c), ["The row"]);
    // Leaving the row hides its tooltip.
    c.component_event(2, EventKind::MouseLeave, &mouse);
    c.commit();
    assert!(shown(&c).is_empty());
    // Out-of-order MouseEnter across three levels (4, then 2, then 6):
    // hovered_anchors records [4, 2, 6], yet leaving 6 must still return to
    // the topological innermost ancestor (4), then leaving 4 returns to 2.
    c.component_event(4, EventKind::MouseEnter, &mouse);
    c.component_event(2, EventKind::MouseEnter, &mouse);
    rest(&mut c);
    assert_eq!(
        shown(&c),
        ["The tab"],
        "outer MouseEnter does not show over an already-hovered inner tooltip"
    );
    c.component_event(6, EventKind::MouseEnter, &mouse);
    rest(&mut c);
    assert_eq!(
        shown(&c),
        ["The close"],
        "innermost child wins over both outer ancestors"
    );
    c.component_event(6, EventKind::MouseLeave, &mouse);
    rest(&mut c);
    assert_eq!(
        shown(&c),
        ["The tab"],
        "leaving the innermost returns to the middle ancestor regardless of enter order"
    );
    c.component_event(4, EventKind::MouseLeave, &mouse);
    rest(&mut c);
    assert_eq!(
        shown(&c),
        ["The row"],
        "leaving the middle ancestor returns to the outermost"
    );
    c.component_event(2, EventKind::MouseLeave, &mouse);
    c.commit();
    assert!(shown(&c).is_empty());
}

/// A row with a tooltip holds a view whose item has its own. The pointer
/// rests on the item, then the view around the item hides (or goes) with
/// the pointer where it was: the item's tooltip no longer listens to the
/// pointer, so no leave ever comes from it, and the row's tooltip comes
/// back as when the pointer left the item.
#[test]
fn a_tooltip_comes_back_when_the_hovered_item_inside_hides() {
    use StyleValue::{Number, Str};
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = core_on(crate::platform::Os::MacOs);
    add(
        &mut c,
        2,
        Tag::View,
        ROOT_ID,
        &[
            ("marginTop", Number(100.0)),
            ("width", Number(300.0)),
            ("height", Number(40.0)),
        ],
    );
    let wrapper = [("width", Number(80.0)), ("height", Number(40.0))];
    add(&mut c, 4, Tag::View, 2, &wrapper);
    add(
        &mut c,
        6,
        Tag::View,
        4,
        &[("width", Number(20.0)), ("height", Number(20.0))],
    );
    give_tooltip(&mut c, 2, 10, "The row");
    c.commit();
    give_tooltip(&mut c, 6, 18, "The item");
    c.commit();
    let rest = |c: &mut Core<FakeEngine>| {
        clock.advance_to(crate::time::now() + std::time::Duration::from_millis(600));
        c.run_component_tasks();
        c.commit()
    };
    let mouse = EventPayload::Mouse(crate::MouseEvent::default());
    // The pointer comes over the row and rests on the item.
    c.component_event(2, EventKind::MouseEnter, &mouse);
    c.component_event(6, EventKind::MouseEnter, &mouse);
    rest(&mut c);
    assert!(tooltip_shown(&c, 6));
    assert!(!tooltip_shown(&c, 2));
    // The view around the item hides, the pointer still on the row.
    apply(
        &mut c,
        vec![style_op(
            4,
            &[
                ("width", Number(80.0)),
                ("height", Number(40.0)),
                ("display", Str("none")),
            ],
        )],
    );
    c.commit();
    assert!(!tooltip_shown(&c, 6), "hidden with its item");
    assert!(
        hint_watched(&c, &[6]).is_empty(),
        "a hidden item hears no pointer"
    );
    // The leave the platform no longer sends for it changes nothing.
    c.component_event(6, EventKind::MouseLeave, &mouse);
    rest(&mut c);
    assert!(
        tooltip_shown(&c, 2),
        "the row's comes back once the pointer rests"
    );
    // Leaving the row hides it.
    c.component_event(2, EventKind::MouseLeave, &mouse);
    c.commit();
    assert!(!tooltip_shown(&c, 2));
    // Shown again: the item's gives way to nothing stale, and the row's
    // gives way to it.
    apply(&mut c, vec![style_op(4, &wrapper)]);
    c.commit();
    c.component_event(2, EventKind::MouseEnter, &mouse);
    c.component_event(6, EventKind::MouseEnter, &mouse);
    rest(&mut c);
    assert!(tooltip_shown(&c, 6));
    assert!(!tooltip_shown(&c, 2));
    // The view around the item goes with the pointer on it: the same.
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: 2,
                child: 4,
            },
            Op::Release { id: 4 },
            Op::Release { id: 6 },
        ],
    );
    c.commit();
    rest(&mut c);
    assert!(
        tooltip_shown(&c, 2),
        "the row's comes back after its item went"
    );
    assert_eq!(c.overlay_state.hovered_anchors.len(), 1);
}

#[test]
fn a_tooltip_binds_no_key_and_leaves_escape_as_it_is_without_one() {
    use crate::{keymap::KeyMatch, platform::InputModality, tailwind::state::FOCUSED};
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    // A search field (8) and the button that closes it (2): the button
    // took the place of the one that opened the search, under the pointer.
    let mut c = escape_tooltip_core();
    let mut mounted = None;
    c.set_input_modality(InputModality::Pointer);
    c.set_states(8, FOCUSED);
    commit_keymap(&mut c, &mut mounted);
    assert_eq!(escape_match(&mounted, false, false), KeyMatch::None);
    // The pointer's tooltip binds nothing: an Escape nothing takes goes on
    // to the platform as without it.
    rest_pointer(&mut c, &clock, 2, &mut mounted);
    assert!(tooltip_shown(&c, 2));
    assert_eq!(escape_match(&mounted, false, false), KeyMatch::None);
    assert_eq!(escape_match(&mounted, true, false), KeyMatch::None);
    // The field's Escape is the field's on the first press, and the
    // tooltip stays: it follows the pointer only.
    apply(&mut c, vec![app_escape(true)]);
    commit_keymap(&mut c, &mut mounted);
    assert_eq!(escape_match(&mounted, true, false), KeyMatch::Fire(1));
    assert!(!fire_binding(&mut c, 1), "JS's binding goes on to JS");
    commit_keymap(&mut c, &mut mounted);
    assert!(tooltip_shown(&c, 2), "Escape is not the tooltip's");
}

#[test]
fn a_tooltip_on_a_view_a_click_focused_binds_no_key() {
    use crate::{keymap::KeyMatch, platform::InputModality, tailwind::state::FOCUSED};
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = escape_tooltip_core();
    let mut mounted = None;
    // A click focused the button; its tooltip is the resting pointer's.
    c.set_input_modality(InputModality::Pointer);
    c.set_states(2, FOCUSED);
    commit_keymap(&mut c, &mut mounted);
    rest_pointer(&mut c, &clock, 2, &mut mounted);
    assert!(tooltip_shown(&c, 2));
    assert_eq!(escape_match(&mounted, false, true), KeyMatch::None);
    apply(&mut c, vec![app_escape(true)]);
    commit_keymap(&mut c, &mut mounted);
    assert_eq!(escape_match(&mounted, false, true), KeyMatch::Fire(1));
    assert!(!fire_binding(&mut c, 1));
    commit_keymap(&mut c, &mut mounted);
    assert!(tooltip_shown(&c, 2));
}

#[test]
fn a_tooltip_the_keyboard_focus_shows_binds_no_key() {
    use crate::{keymap::KeyMatch, platform::InputModality, tailwind::state::FOCUSED};
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = escape_tooltip_core();
    let mut mounted = None;
    commit_keymap(&mut c, &mut mounted);
    // Tab brings the focus to the button: its tooltip shows at once, until
    // the focus leaves.
    c.set_input_modality(InputModality::Keyboard);
    c.set_states(2, FOCUSED);
    commit_keymap(&mut c, &mut mounted);
    assert!(tooltip_shown(&c, 2));
    assert_eq!(escape_match(&mounted, false, true), KeyMatch::None);
    apply(&mut c, vec![app_escape(true)]);
    commit_keymap(&mut c, &mut mounted);
    assert_eq!(escape_match(&mounted, false, true), KeyMatch::Fire(1));
    assert!(!fire_binding(&mut c, 1));
    commit_keymap(&mut c, &mut mounted);
    assert!(tooltip_shown(&c, 2), "Escape is not the tooltip's");
    c.set_states(2, 0);
    c.set_states(8, FOCUSED);
    commit_keymap(&mut c, &mut mounted);
    assert!(!tooltip_shown(&c, 2), "the focus leaving hides it");
}

#[test]
fn escape_closes_a_popup_on_the_first_press_with_a_tooltip_up() {
    use crate::keymap::KeyMatch;
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = escape_tooltip_core();
    let mut mounted = None;
    // A popup listening to `onCancel` at the field.
    add(&mut c, 20, Tag::Overlay, 8, &[]);
    apply(
        &mut c,
        vec![
            overlay_prop(
                20,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(8)),
            ),
            Op::Listen {
                id: 20,
                event: EventKind::Cancel,
                enabled: true,
            },
        ],
    );
    commit_keymap(&mut c, &mut mounted);
    assert_eq!(
        escape_match(&mounted, false, false),
        KeyMatch::Fire(overlay::ESCAPE_BINDING)
    );
    rest_pointer(&mut c, &clock, 2, &mut mounted);
    assert!(tooltip_shown(&c, 2));
    js_events(&mut c);
    assert!(fire_binding(&mut c, overlay::ESCAPE_BINDING));
    commit_keymap(&mut c, &mut mounted);
    let events = js_events(&mut c);
    assert!(
        events.contains(&(20, EventKind::Cancel, EventPayload::None)),
        "the first Escape is the popup's: {events:?}"
    );
}

#[test]
fn a_tooltip_whose_delay_never_ends_takes_no_part_in_the_grace_period() {
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = toolbar_core(&[2, 8]);
    give_tooltip(&mut c, 2, 4, "Move");
    give_hint_tooltip(&mut c, 8, 10, crate::overlay::HINT_ENDLESS);
    c.commit();
    let mouse = EventPayload::Mouse(crate::MouseEvent::default());
    let wait = |c: &mut Core<FakeEngine>, ms: u64| {
        clock.advance_to(crate::time::now() + std::time::Duration::from_millis(ms));
        c.run_component_tasks();
        c.commit();
    };
    c.component_event(2, EventKind::MouseEnter, &mouse);
    wait(&mut c, 500);
    assert!(tooltip_shown(&c, 2));
    // Moving on within the grace period: an endless delay still waits.
    c.component_event(2, EventKind::MouseLeave, &mouse);
    c.component_event(8, EventKind::MouseEnter, &mouse);
    c.commit();
    assert!(!tooltip_shown(&c, 8), "an endless delay never ends");
    wait(&mut c, 1000);
    assert!(!tooltip_shown(&c, 8));
}

#[test]
fn a_dialog_in_a_scroll_view_s_content_is_made_wherever_it_opens() {
    // A dialog's modal shows over everything, not at its place in the
    // content: it is made beside a row in view, and in a row far down
    // that is not made yet, with the views around it.
    let mut c = core();
    let mut ops = vec![
        Op::Create {
            id: 2,
            tag: Tag::Scroll,
        },
        style_op(2, &[("height", StyleValue::Number(100.0))]),
        Op::Insert {
            parent: ROOT_ID,
            child: 2,
            before: None,
        },
    ];
    ops.extend(child_view(4, 2, 50.0, &[]));
    ops.extend(child_view(6, 2, 1000.0, &[]));
    ops.extend(child_view(8, 2, 50.0, &[]));
    apply(&mut c, ops);
    let batch = c.commit().unwrap();
    assert!(created_in(&batch).contains(&4));
    assert!(!created_in(&batch).contains(&8));
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 10,
                tag: Tag::Modal,
            },
            Op::Insert {
                parent: 4,
                child: 10,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert!(created_in(&batch).contains(&10));
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 12,
                tag: Tag::Modal,
            },
            Op::Insert {
                parent: 8,
                child: 12,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    let made = created_in(&batch);
    assert!(made.contains(&8) && made.contains(&12), "{made:?}");
}

#[test]
fn overlays_with_a_cover_follow_its_size_changing() {
    use StyleValue::Number;
    let mut c = Core::new(FakeEngine::default(), size_pt(1920.0, 1080.0));
    c.set_tokens(crate::element::tokens::sample());
    // A slot 1904 × 464 at (8, 608), under a pane 600 tall.
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(600.0))]);
    add(
        &mut c,
        4,
        Tag::View,
        ROOT_ID,
        &[("flexGrow", Number(1.0)), ("padding", Number(8.0))],
    );
    add(&mut c, 6, Tag::View, 4, &[("flexGrow", Number(1.0))]);
    // A view over it whose size the app sets once the slot's is known.
    add(&mut c, 8, Tag::Overlay, ROOT_ID, &[]);
    add(
        &mut c,
        10,
        Tag::View,
        8,
        &[("width", Number(0.0)), ("height", Number(0.0))],
    );
    apply(
        &mut c,
        vec![
            overlay_prop(
                8,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(6)),
            ),
            overlay_prop(8, crate::OverlayProp::Cover(Some(10))),
        ],
    );
    c.commit();
    let resize = |c: &mut Core<FakeEngine>, w: f32, h: f32| {
        apply(
            c,
            vec![style_op(10, &[("width", Number(w)), ("height", Number(h))])],
        );
        c.commit();
        c.measure(10).map(|m| Bounds {
            origin: m.page,
            size: m.frame.size,
        })
    };
    // As large as the slot: on it, not where its former 0 × 0 frame put it.
    assert_eq!(
        resize(&mut c, 1904.0, 464.0),
        Some(rect(8.0, 608.0, 1904.0, 464.0))
    );
    // Taller: its middle on the slot's, kept inside the window and 8
    // points off its bottom edge (the snap margin).
    assert_eq!(
        resize(&mut c, 1888.0, 720.0),
        Some(rect(8.0, 352.0, 1888.0, 720.0))
    );
    // Back: on the slot again, not where its former height put it.
    assert_eq!(
        resize(&mut c, 1904.0, 464.0),
        Some(rect(8.0, 608.0, 1904.0, 464.0))
    );
}

#[test]
fn an_overlay_leaves_escape_to_focused_content_that_captures_it() {
    use crate::{KeyCapture, keymap::Keystroke, tailwind::state::FOCUSED};
    // #2424: an editor in a popover takes Escape first; the overlay binds
    // it again once the focus leaves the editor or the rule drops it.
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    add(&mut c, 4, Tag::Overlay, 2, &[]);
    add(&mut c, 6, Tag::View, 4, &[]);
    add(&mut c, 8, Tag::View, 6, &[]);
    add(&mut c, 10, Tag::View, 4, &[]);
    apply(
        &mut c,
        vec![
            overlay_prop(
                4,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
            ),
            Op::Listen {
                id: 4,
                event: EventKind::Cancel,
                enabled: true,
            },
        ],
    );
    let escape_bound = |c: &mut Core<FakeEngine>| -> Option<bool> {
        let batch = c.commit()?;
        batch.items.iter().rev().find_map(|i| match i {
            MountItem::Keymap(k) => {
                Some(k.bindings().iter().any(|b| b.id == overlay::ESCAPE_BINDING))
            }
            _ => None,
        })
    };
    assert_eq!(escape_bound(&mut c), Some(true));

    let escape = Keystroke::parse_with("escape", false).unwrap();
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 6,
            prop: Prop::KeyCapture(KeyCapture::keys([escape])),
        }],
    );
    // No focus in the editor yet: the overlay keeps Escape.
    assert_ne!(escape_bound(&mut c), Some(false));

    c.set_states(8, FOCUSED);
    assert_eq!(escape_bound(&mut c), Some(false), "the editor's");

    // The focus on another view of the overlay: Escape cancels again.
    c.set_states(8, 0);
    c.set_states(10, FOCUSED);
    assert_eq!(escape_bound(&mut c), Some(true));

    c.set_states(10, 0);
    c.set_states(8, FOCUSED);
    assert_eq!(escape_bound(&mut c), Some(false));
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 6,
            prop: Prop::KeyCapture(KeyCapture::None),
        }],
    );
    assert_eq!(escape_bound(&mut c), Some(true), "the rule dropped it");

    // Back still cancels the overlay while the content takes Escape.
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 6,
            prop: Prop::KeyCapture(KeyCapture::All),
        }],
    );
    assert_eq!(escape_bound(&mut c), Some(false));
    js_events(&mut c);
    assert!(c.overlay_cancel(ROOT_ID, true));
    let events = js_events(&mut c);
    assert!(
        events.contains(&(4, EventKind::Cancel, EventPayload::None)),
        "{events:?}"
    );
}

#[test]
fn an_escape_only_overlay_hears_escape_and_leaves_back_to_what_is_under_it() {
    // A toast stack's overlay (escape only) over a popover's: Escape is the
    // stack's, back goes past it to the popover; with the popover gone the
    // root no longer listens to back, and Escape is still bound.
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    add(&mut c, 4, Tag::Overlay, 2, &[]);
    add(&mut c, 6, Tag::Overlay, 2, &[]);
    let anchored = |id| {
        overlay_prop(
            id,
            crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
        )
    };
    let cancels = |id, enabled| Op::Listen {
        id,
        event: EventKind::Cancel,
        enabled,
    };
    apply(
        &mut c,
        vec![
            anchored(4),
            cancels(4, true),
            anchored(6),
            cancels(6, true),
            overlay_prop(6, crate::OverlayProp::EscapeOnly(true)),
        ],
    );
    let escape_bound = |c: &mut Core<FakeEngine>| -> Option<bool> {
        let batch = c.commit()?;
        batch.items.iter().rev().find_map(|i| match i {
            MountItem::Keymap(k) => {
                Some(k.bindings().iter().any(|b| b.id == overlay::ESCAPE_BINDING))
            }
            _ => None,
        })
    };
    let cancelled = |c: &mut Core<FakeEngine>| -> Vec<NodeId> {
        js_events(c)
            .into_iter()
            .filter(|e| e.1 == EventKind::Cancel)
            .map(|e| e.0)
            .collect()
    };
    let root_hears_back = |c: &Core<FakeEngine>| {
        let root = c.key(ROOT_ID).unwrap();
        c.nodes[root as usize]
            .mounted_events()
            .contains(EventKind::BackPress)
    };
    assert_eq!(escape_bound(&mut c), Some(true));
    assert!(root_hears_back(&c), "the popover hears back");
    js_events(&mut c);
    assert!(c.overlay_cancel(ROOT_ID, false));
    assert_eq!(cancelled(&mut c), [6], "Escape is the stack's");
    assert!(c.component_event(ROOT_ID, EventKind::BackPress, &EventPayload::None));
    c.commit();
    assert_eq!(cancelled(&mut c), [4], "back goes past the stack");

    apply(&mut c, vec![cancels(4, false)]);
    c.commit();
    assert!(
        !root_hears_back(&c),
        "only the stack left: back is not listened to"
    );
    assert!(!c.overlay_cancel(ROOT_ID, true));
    assert!(c.overlay_cancel(ROOT_ID, false), "Escape still is");
    assert_eq!(cancelled(&mut c), [6]);

    apply(
        &mut c,
        vec![overlay_prop(6, crate::OverlayProp::EscapeOnly(false))],
    );
    c.commit();
    assert!(root_hears_back(&c), "back again once it hears it");
    assert!(c.overlay_cancel(ROOT_ID, true));
    assert_eq!(cancelled(&mut c), [6]);
}

#[test]
fn an_overlay_on_its_way_out_leaves_escape_and_back_to_what_is_under_it() {
    // A popup closing over another (its exit running) is still shown, but
    // Escape and back go to the one under it; with both closing, nothing
    // takes them.
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    add(&mut c, 4, Tag::Overlay, 2, &[]);
    add(&mut c, 6, Tag::Overlay, 4, &[]);
    let anchored = |id| {
        overlay_prop(
            id,
            crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
        )
    };
    let cancels = |id| Op::Listen {
        id,
        event: EventKind::Cancel,
        enabled: true,
    };
    apply(
        &mut c,
        vec![anchored(4), cancels(4), anchored(6), cancels(6)],
    );
    let escape_bound = |c: &mut Core<FakeEngine>| -> Option<bool> {
        let batch = c.commit()?;
        batch.items.iter().rev().find_map(|i| match i {
            MountItem::Keymap(k) => {
                Some(k.bindings().iter().any(|b| b.id == overlay::ESCAPE_BINDING))
            }
            _ => None,
        })
    };
    let closing = |id, closing| overlay_prop(id, crate::OverlayProp::Closing(closing));
    assert_eq!(escape_bound(&mut c), Some(true));
    js_events(&mut c);
    assert!(c.overlay_cancel(ROOT_ID, true));
    assert!(js_events(&mut c).contains(&(6, EventKind::Cancel, EventPayload::None)));

    apply(&mut c, vec![closing(6, true)]);
    assert!(c.overlay_cancel(ROOT_ID, true));
    let events = js_events(&mut c);
    assert!(
        events.contains(&(4, EventKind::Cancel, EventPayload::None))
            && !events.iter().any(|e| e.0 == 6),
        "the one under it: {events:?}"
    );

    apply(&mut c, vec![closing(4, true)]);
    assert_eq!(
        escape_bound(&mut c),
        Some(false),
        "both leaving: no binding"
    );
    assert!(!c.overlay_cancel(ROOT_ID, true), "nor back");

    apply(&mut c, vec![closing(6, false)]);
    assert_eq!(escape_bound(&mut c), Some(true), "taken back");
    js_events(&mut c);
    assert!(c.overlay_cancel(ROOT_ID, true));
    assert!(js_events(&mut c).contains(&(6, EventKind::Cancel, EventPayload::None)));
}

#[test]
fn an_overlay_on_its_way_out_leaves_presses_outside_and_secondary_clicks() {
    use StyleValue::Number;
    // A popup closing over another (its exit running) is still shown, but it
    // neither hears `onPressOutside` nor turns a secondary click outside it
    // into a dismiss; with both closing, the root drops `onPressOutside` and
    // touches too.
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(&mut c, 3, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(&mut c, 4, Tag::Overlay, 2, &[]);
    add(&mut c, 6, Tag::Overlay, 4, &[]);
    let anchored = |id| {
        overlay_prop(
            id,
            crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
        )
    };
    let press_outside = |id| Op::Listen {
        id,
        event: EventKind::PressOutside,
        enabled: true,
    };
    let closing = |id, closing| overlay_prop(id, crate::OverlayProp::Closing(closing));
    let events_for = |batch: &crate::mount::MountBatch, target: NodeId| {
        batch.items.iter().rev().find_map(|i| match i {
            MountItem::Events { id, events } if *id == target => Some(*events),
            _ => None,
        })
    };
    let click = crate::ContextMenuEvent::new(
        point(px(10.0), px(10.0)),
        point(px(10.0), px(60.0)),
        Default::default(),
        Some(crate::PointerType::Mouse),
    );
    apply(
        &mut c,
        vec![anchored(4), press_outside(4), anchored(6), press_outside(6)],
    );
    let batch = c.commit().unwrap();
    assert!(events_for(&batch, ROOT_ID).is_some_and(|e| e.contains(EventKind::PressOutside)));
    assert!(c.closes_on_press_outside(4));
    assert!(c.closes_on_press_outside(6));

    apply(&mut c, vec![closing(6, true)]);
    let batch = c.commit();
    assert!(
        !c.closes_on_press_outside(6),
        "closing overlay does not dismiss"
    );
    assert!(
        c.closes_on_press_outside(4),
        "open overlay under it still dismisses"
    );
    let batch = batch.expect("closing overlay updates its mounted events");
    assert!(
        events_for(&batch, 6).is_some_and(|e| !e.contains(EventKind::PressOutside)),
        "closing overlay drops mounted PressOutside"
    );
    assert!(
        events_for(&batch, ROOT_ID).is_none_or(|e| e.contains(EventKind::PressOutside)),
        "root still watches for the open overlay"
    );
    let pressed = c.context_menu_presses_outside(3, &click);
    assert_eq!(
        pressed.iter().map(|&(id, _)| id).collect::<Vec<_>>(),
        vec![4],
        "only the open overlay hears a secondary click outside"
    );

    apply(&mut c, vec![closing(4, true)]);
    let batch = c.commit().unwrap();
    assert!(!c.closes_on_press_outside(4));
    assert!(
        events_for(&batch, ROOT_ID).is_some_and(|e| !e.contains(EventKind::PressOutside)),
        "both leaving: root drops PressOutside"
    );
    assert!(
        events_for(&batch, ROOT_ID).is_some_and(|e| !e.contains(EventKind::Touch)),
        "both leaving: root drops Touch"
    );
    assert!(
        c.context_menu_presses_outside(3, &click).is_empty(),
        "both leaving: secondary click is no press outside"
    );
    js_events(&mut c);
    c.component_event(ROOT_ID, EventKind::Touch, &touch_down(vec![3, ROOT_ID]));
    assert!(
        js_events(&mut c).is_empty(),
        "both leaving: primary touch raises no PressOutside"
    );

    apply(&mut c, vec![closing(6, false)]);
    let batch = c.commit().unwrap();
    assert!(c.closes_on_press_outside(6), "taken back");
    assert!(events_for(&batch, 6).is_some_and(|e| e.contains(EventKind::PressOutside)));
    assert!(events_for(&batch, ROOT_ID).is_some_and(|e| e.contains(EventKind::PressOutside)));
    let pressed = c.context_menu_presses_outside(3, &click);
    assert_eq!(
        pressed.iter().map(|&(id, _)| id).collect::<Vec<_>>(),
        vec![6]
    );
}

#[test]
fn overlays_keep_the_snap_margin_from_the_window_unless_they_set_one() {
    use StyleValue::Number;
    let place = |margin: Option<f32>, snap: Option<f32>| {
        let mut c = core();
        if let Some(snap) = snap {
            c.set_snap_to_window_margin(crate::geometry::px(snap));
        }
        add(
            &mut c,
            2,
            Tag::View,
            ROOT_ID,
            &[("width", Number(20.0)), ("height", Number(20.0))],
        );
        add(&mut c, 8, Tag::Overlay, ROOT_ID, &[]);
        add(
            &mut c,
            10,
            Tag::View,
            8,
            &[("width", Number(40.0)), ("height", Number(30.0))],
        );
        let mut props = vec![overlay_prop(
            8,
            crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
        )];
        if let Some(margin) = margin {
            props.push(overlay_prop(
                8,
                crate::OverlayProp::Margin(crate::geometry::px(margin)),
            ));
        }
        apply(&mut c, props);
        frame_of(&c.commit().unwrap(), 8).map(|f| f.origin.x.0)
    };
    // 8 points by default, the app's default, and an overlay's own margin.
    assert_eq!(place(None, None), Some(8.0));
    assert_eq!(place(None, Some(12.0)), Some(12.0));
    assert_eq!(place(Some(0.0), Some(12.0)), Some(0.0));
}

/// Sibling overlays opened in the same commit (such as a backdrop and popup
/// pair) keep their creation order even when recycled slab keys assign a lower
/// `Key` to the later overlay.
#[test]
fn sibling_overlays_preserve_creation_order_across_slab_key_reuse() {
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    // Allocate two placeholders and release them in ascending order so the slab
    // freelist hands out the higher key first and the lower key second.
    for id in [10, 11] {
        add(&mut c, id, Tag::View, 2, &[]);
    }
    c.commit();
    for id in [10, 11] {
        apply(
            &mut c,
            vec![
                Op::Remove {
                    parent: 2,
                    child: id,
                },
                Op::Release { id },
            ],
        );
    }
    c.commit();

    // Create backdrop (20) first, popup (21) second.
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 20,
                tag: Tag::Overlay,
            },
            Op::Create {
                id: 21,
                tag: Tag::Overlay,
            },
            Op::Insert {
                parent: 2,
                child: 20,
                before: None,
            },
            Op::Insert {
                parent: 2,
                child: 21,
                before: None,
            },
        ],
    );
    let backdrop_key = c.key(20).unwrap();
    let popup_key = c.key(21).unwrap();
    assert!(
        popup_key < backdrop_key,
        "expected slab reuse to assign popup a smaller Key than backdrop"
    );
    let batch = c.commit().unwrap();
    let mounted: Vec<NodeId> = batch
        .items
        .iter()
        .filter_map(|item| match item {
            MountItem::Insert {
                parent: ROOT_ID,
                child,
                ..
            } if *child == 20 || *child == 21 => Some(*child),
            _ => None,
        })
        .collect();
    assert_eq!(mounted, vec![20, 21]);
    let shown_ids: Vec<NodeId> = c
        .overlay_state
        .shown_overlays
        .iter()
        .map(|&k| c.nodes[k as usize].id)
        .collect();
    assert_eq!(shown_ids, vec![20, 21]);
}

/// Benchmarks for scroll culling reclaim amplification, overlay dormant scans &
/// teardown, positional + `space-y-*` updates, and `sync_relations` / release.
///
/// `cargo test --release -p nsh-core --lib core::tests::bench_cull_overlay_positional_relations -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_cull_overlay_positional_relations() {
    use std::time::Instant;

    eprintln!("struct sizes: Node={}B", std::mem::size_of::<Node>());

    fn bench_us<S>(
        label: &str,
        rounds: usize,
        mut setup: impl FnMut() -> S,
        mut run: impl FnMut(&mut S),
    ) {
        {
            let mut s = setup();
            run(&mut s);
        }
        let mut samples = Vec::with_capacity(rounds);
        for _ in 0..rounds {
            let mut s = setup();
            let start = Instant::now();
            run(&mut s);
            samples.push(start.elapsed().as_secs_f64() * 1e6);
        }
        samples.sort_by(|a, b| a.total_cmp(b));
        let median = samples[samples.len() / 2];
        let min = samples[0];
        eprintln!(
            "{label:<52} median={median:>11.1} us  min={min:>11.1} us  (n={})",
            samples.len()
        );
    }

    // 1a. Scroll culling with unreclaimable rows in a vertical column:
    // Each row has a nested card with 24 children + 1 Canvas (icon), simulating
    // rows containing <Button>/<Icon>. Scroll across 400 rows, then step 60 frames.
    let build_unreclaimable_scroll = |rows: u32, inner_views: u32, horizontal: bool| {
        let mut c = core();
        let mut ops = vec![
            Op::Create {
                id: 2,
                tag: Tag::Scroll,
            },
            style_op(
                2,
                &[
                    ("width", StyleValue::Number(320.0)),
                    ("height", StyleValue::Number(200.0)),
                ],
            ),
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ];
        if horizontal {
            ops.push(Op::SetProp {
                id: 2,
                prop: Prop::Horizontal(true),
            });
        }
        let wrapper_style: &[(&str, StyleValue)] = if horizontal {
            &[
                ("flexDirection", StyleValue::Str("row")),
                ("height", StyleValue::Number(200.0)),
                ("width", StyleValue::Number(rows as f32 * 40.0)),
            ]
        } else {
            &[
                ("width", StyleValue::Number(320.0)),
                ("height", StyleValue::Number(rows as f32 * 40.0)),
            ]
        };
        ops.push(Op::Create {
            id: 4,
            tag: Tag::View,
        });
        ops.push(style_op(4, wrapper_style));
        ops.push(Op::Insert {
            parent: 2,
            child: 4,
            before: None,
        });
        let mut next_id = 10u32;
        for _ in 0..rows {
            let row = next_id;
            next_id += 1;
            let row_style: &[(&str, StyleValue)] = if horizontal {
                &[
                    ("width", StyleValue::Number(40.0)),
                    ("height", StyleValue::Number(200.0)),
                ]
            } else {
                &[
                    ("width", StyleValue::Number(320.0)),
                    ("height", StyleValue::Number(40.0)),
                ]
            };
            ops.push(Op::Create {
                id: row,
                tag: Tag::View,
            });
            ops.push(style_op(row, row_style));
            ops.push(Op::Insert {
                parent: 4,
                child: row,
                before: None,
            });
            // Nested wrapper holding inner views + 1 Canvas (unreclaimable).
            let card = next_id;
            next_id += 1;
            ops.push(Op::Create {
                id: card,
                tag: Tag::View,
            });
            ops.push(style_op(
                card,
                &[
                    ("width", StyleValue::Number(36.0)),
                    ("height", StyleValue::Number(36.0)),
                ],
            ));
            ops.push(Op::Insert {
                parent: row,
                child: card,
                before: None,
            });
            for _ in 0..inner_views {
                let leaf = next_id;
                next_id += 1;
                ops.push(Op::Create {
                    id: leaf,
                    tag: Tag::View,
                });
                ops.push(style_op(
                    leaf,
                    &[
                        ("width", StyleValue::Number(10.0)),
                        ("height", StyleValue::Number(10.0)),
                    ],
                ));
                ops.push(Op::Insert {
                    parent: card,
                    child: leaf,
                    before: None,
                });
            }
            let icon = next_id;
            next_id += 1;
            ops.push(Op::Create {
                id: icon,
                tag: Tag::Canvas,
            });
            ops.push(style_op(
                icon,
                &[
                    ("width", StyleValue::Number(16.0)),
                    ("height", StyleValue::Number(16.0)),
                ],
            ));
            ops.push(Op::Insert {
                parent: card,
                child: icon,
                before: None,
            });
        }
        apply(&mut c, ops);
        // Materialize all rows once (simulates having scrolled down through the document),
        // then turn culling back on and jump far down so most rows are off-screen.
        c.set_content_culling(false);
        c.commit();
        c.set_content_culling(true);
        c.commit();
        let start_pos = (rows.saturating_sub(20)) as f32 * 40.0;
        let offset = if horizontal {
            point(Points(start_pos), Points::ZERO)
        } else {
            point(Points::ZERO, Points(start_pos))
        };
        c.set_scroll_offset(2, offset, 0);
        c.commit();
        (c, start_pos)
    };

    for &rows in &[200u32, 800] {
        bench_us(
            &format!("cull/scroll_unreclaimable_col/{rows}x24_60frames"),
            5,
            || build_unreclaimable_scroll(rows, 24, false),
            |(c, start_pos)| {
                for step in 1..=60u32 {
                    let y = (*start_pos - step as f32 * 4.0).max(0.0);
                    c.set_scroll_offset(2, point(Points::ZERO, Points(y)), 0);
                    c.commit();
                }
            },
        );
    }

    // 1b. Non-column scroll container with unreclaimable rows (pure reclaimable amplification).
    // Uses a row of wrapped blocks (non-monotonic y) so Column::Stacked does not apply.
    bench_us(
        "cull/scroll_unreclaimable_non_col/150x40_30frames",
        5,
        || {
            let mut c = core();
            let mut ops = vec![
                Op::Create {
                    id: 2,
                    tag: Tag::Scroll,
                },
                style_op(
                    2,
                    &[
                        ("width", StyleValue::Number(320.0)),
                        ("height", StyleValue::Number(200.0)),
                    ],
                ),
                Op::Insert {
                    parent: ROOT_ID,
                    child: 2,
                    before: None,
                },
                Op::Create {
                    id: 4,
                    tag: Tag::View,
                },
                style_op(
                    4,
                    &[
                        ("width", StyleValue::Number(320.0)),
                        ("height", StyleValue::Number(6000.0)),
                        ("flexDirection", StyleValue::Str("row")),
                        ("flexWrap", StyleValue::Str("wrap")),
                    ],
                ),
                Op::Insert {
                    parent: 2,
                    child: 4,
                    before: None,
                },
            ];
            let mut next_id = 10u32;
            for _ in 0..150u32 {
                let row = next_id;
                next_id += 1;
                ops.push(Op::Create {
                    id: row,
                    tag: Tag::View,
                });
                ops.push(style_op(
                    row,
                    &[
                        ("width", StyleValue::Number(160.0)),
                        ("height", StyleValue::Number(40.0)),
                    ],
                ));
                ops.push(Op::Insert {
                    parent: 4,
                    child: row,
                    before: None,
                });
                let mut cur = row;
                // 4-level deep container with 10 siblings per level + 1 Canvas at bottom.
                for _ in 0..4 {
                    let sub = next_id;
                    next_id += 1;
                    ops.push(Op::Create {
                        id: sub,
                        tag: Tag::View,
                    });
                    ops.push(style_op(
                        sub,
                        &[
                            ("width", StyleValue::Number(160.0)),
                            ("height", StyleValue::Number(40.0)),
                        ],
                    ));
                    ops.push(Op::Insert {
                        parent: cur,
                        child: sub,
                        before: None,
                    });
                    for _ in 0..9 {
                        let leaf = next_id;
                        next_id += 1;
                        ops.push(Op::Create {
                            id: leaf,
                            tag: Tag::Canvas,
                        });
                        ops.push(style_op(
                            leaf,
                            &[
                                ("width", StyleValue::Number(8.0)),
                                ("height", StyleValue::Number(8.0)),
                            ],
                        ));
                        ops.push(Op::Insert {
                            parent: cur,
                            child: leaf,
                            before: None,
                        });
                    }
                    cur = sub;
                }
                let icon = next_id;
                next_id += 1;
                ops.push(Op::Create {
                    id: icon,
                    tag: Tag::Canvas,
                });
                ops.push(style_op(
                    icon,
                    &[
                        ("width", StyleValue::Number(16.0)),
                        ("height", StyleValue::Number(16.0)),
                    ],
                ));
                ops.push(Op::Insert {
                    parent: cur,
                    child: icon,
                    before: None,
                });
            }
            apply(&mut c, ops);
            c.set_content_culling(false);
            c.commit();
            c.set_content_culling(true);
            c.set_scroll_offset(2, point(Points::ZERO, Points(2800.0)), 0);
            c.commit();
            c
        },
        |c| {
            for step in 1..=30u32 {
                c.set_scroll_offset(
                    2,
                    point(Points::ZERO, Points(2800.0 - step as f32 * 4.0)),
                    0,
                );
                c.commit();
            }
        },
    );

    // 1c. Horizontal monotonic scroll container (2,000 items, 60 scroll frames).
    bench_us(
        "cull/scroll_horizontal_col/2000_60frames",
        5,
        || build_unreclaimable_scroll(2_000, 2, true),
        |(c, start_pos)| {
            for step in 1..=60u32 {
                let x = (*start_pos - step as f32 * 4.0).max(0.0);
                c.set_scroll_offset(2, point(Points(x), Points::ZERO), 0);
                c.commit();
            }
        },
    );

    // 2. Overlay (Tooltip / Link Hint): unmount, unrelated insert/remove, layout, hover/focus.
    let build_dormant_hints = |n: u32| {
        let mut c = core();
        c.set_environment(crate::element::Environment {
            os: crate::platform::Os::MacOs,
            idiom: crate::platform::Idiom::Desktop,
            ..crate::element::Environment::default()
        });
        let mut parent = ROOT_ID;
        for depth in 0..8u32 {
            let id = 1_000_000 + depth * 2;
            add(&mut c, id, Tag::View, parent, &[]);
            parent = id;
        }
        // Unrelated sibling container for mutation benchmarks.
        add(&mut c, 900_000, Tag::View, ROOT_ID, &[]);
        for i in 0..n {
            let anchor = 10 + i * 4;
            let overlay = anchor + 1;
            add(
                &mut c,
                anchor,
                Tag::View,
                parent,
                &[("height", StyleValue::Number(16.0))],
            );
            apply(
                &mut c,
                vec![
                    Op::Create {
                        id: overlay,
                        tag: Tag::Overlay,
                    },
                    overlay_prop(
                        overlay,
                        crate::OverlayProp::Hint(Some(std::time::Duration::from_millis(300))),
                    ),
                    Op::Insert {
                        parent: anchor,
                        child: overlay,
                        before: None,
                    },
                ],
            );
        }
        c.commit();
        (c, parent)
    };

    for &n in &[1_000u32, 4_000] {
        bench_us(
            &format!("overlay/unmount_dormant_hints/{n}"),
            5,
            || build_dormant_hints(n),
            |(c, parent)| {
                for i in 0..n {
                    let anchor = 10 + i * 4;
                    let overlay = anchor + 1;
                    c.apply(Op::Remove {
                        parent: anchor,
                        child: overlay,
                    })
                    .unwrap();
                    c.apply(Op::Release { id: overlay }).unwrap();
                    c.apply(Op::Remove {
                        parent: *parent,
                        child: anchor,
                    })
                    .unwrap();
                    c.apply(Op::Release { id: anchor }).unwrap();
                }
                c.commit();
            },
        );

        bench_us(
            &format!("overlay/unrelated_insert_remove_50commits/{n}"),
            5,
            || build_dormant_hints(n),
            |(c, _)| {
                for step in 0..50u32 {
                    let id = 950_000 + step;
                    c.apply(Op::Create { id, tag: Tag::View }).unwrap();
                    c.apply(Op::Insert {
                        parent: 900_000,
                        child: id,
                        before: None,
                    })
                    .unwrap();
                    c.commit();
                    c.apply(Op::Remove {
                        parent: 900_000,
                        child: id,
                    })
                    .unwrap();
                    c.apply(Op::Release { id }).unwrap();
                    c.commit();
                }
            },
        );
    }

    // 3. Positional + space-y-*: batch mount and streaming tail append.
    for &n in &[1_000u32, 4_000] {
        bench_us(
            &format!("positional/space_y_batch_mount/{n}"),
            5,
            core,
            |c| {
                let mut ops = vec![
                    Op::Create {
                        id: 2,
                        tag: Tag::View,
                    },
                    class_op(2, "space-y-2"),
                    Op::Insert {
                        parent: ROOT_ID,
                        child: 2,
                        before: None,
                    },
                ];
                for i in 0..n {
                    let id = 10 + i;
                    ops.push(Op::Create { id, tag: Tag::View });
                    ops.push(class_op(
                        id,
                        "first:pt-0 last:pb-0 odd:bg-neutral-100 even:bg-white",
                    ));
                    ops.push(Op::Insert {
                        parent: 2,
                        child: id,
                        before: None,
                    });
                }
                apply(c, ops);
                c.commit();
            },
        );

        bench_us(
            &format!("positional/streaming_append_200_on_{n}"),
            5,
            || {
                let mut c = core();
                let mut ops = vec![
                    Op::Create {
                        id: 2,
                        tag: Tag::View,
                    },
                    class_op(2, "space-y-2"),
                    Op::Insert {
                        parent: ROOT_ID,
                        child: 2,
                        before: None,
                    },
                ];
                for i in 0..n {
                    let id = 10 + i;
                    ops.push(Op::Create { id, tag: Tag::View });
                    ops.push(class_op(id, "first:pt-0 last:pb-0 odd:bg-neutral-100"));
                    ops.push(Op::Insert {
                        parent: 2,
                        child: id,
                        before: None,
                    });
                }
                apply(&mut c, ops);
                c.commit();
                c
            },
            |c| {
                for i in 0..200u32 {
                    let id = 10 + n + i;
                    c.apply(Op::Create { id, tag: Tag::View }).unwrap();
                    c.apply(class_op(id, "first:pt-0 last:pb-0 odd:bg-neutral-100"))
                        .unwrap();
                    c.apply(Op::Insert {
                        parent: 2,
                        child: id,
                        before: None,
                    })
                    .unwrap();
                    c.commit();
                }
            },
        );
    }

    // 4. Relations: sync_relations O(R^2), release unrelated nodes, bulk unmount relators.
    let build_relators = |r: u32| {
        let mut c = core();
        add(&mut c, 2, Tag::View, ROOT_ID, &[]);
        add(&mut c, 3, Tag::View, ROOT_ID, &[]);
        for i in 0..r {
            let src = 10 + i * 2;
            let dst = src + 1;
            apply(
                &mut c,
                vec![
                    Op::Create {
                        id: src,
                        tag: Tag::View,
                    },
                    Op::Create {
                        id: dst,
                        tag: Tag::View,
                    },
                    Op::Insert {
                        parent: 2,
                        child: src,
                        before: None,
                    },
                    Op::Insert {
                        parent: 2,
                        child: dst,
                        before: None,
                    },
                    Op::SetProp {
                        id: src,
                        prop: Prop::Accessibility(AccessibilityProp::Controls(vec![
                            crate::element::ElementTarget::of_node(dst),
                        ])),
                    },
                ],
            );
        }
        c.commit();
        c
    };

    for &r in &[500u32, 2_000] {
        bench_us(
            &format!("relations/sync_relations_50commits/{r}"),
            5,
            || build_relators(r),
            |c| {
                for step in 0..50u32 {
                    c.apply(Op::SetProp {
                        id: 3,
                        prop: Prop::TestId(Some(format!("t{step}").into())),
                    })
                    .unwrap();
                    c.commit();
                }
            },
        );

        bench_us(
            &format!("relations/release_2000_unrelated_with_{r}"),
            5,
            || {
                let mut c = build_relators(r);
                for i in 0..2_000u32 {
                    let id = 100_000 + i;
                    c.apply(Op::Create { id, tag: Tag::View }).unwrap();
                    c.apply(Op::Insert {
                        parent: 3,
                        child: id,
                        before: None,
                    })
                    .unwrap();
                }
                c.commit();
                c
            },
            |c| {
                for i in 0..2_000u32 {
                    let id = 100_000 + i;
                    c.apply(Op::Remove {
                        parent: 3,
                        child: id,
                    })
                    .unwrap();
                    c.apply(Op::Release { id }).unwrap();
                }
                c.commit();
            },
        );

        bench_us(
            &format!("relations/bulk_unmount_relators/{r}"),
            5,
            || build_relators(r),
            |c| {
                for i in 0..r {
                    let src = 10 + i * 2;
                    let dst = src + 1;
                    c.apply(Op::Remove {
                        parent: 2,
                        child: src,
                    })
                    .unwrap();
                    c.apply(Op::Release { id: src }).unwrap();
                    c.apply(Op::Remove {
                        parent: 2,
                        child: dst,
                    })
                    .unwrap();
                    c.apply(Op::Release { id: dst }).unwrap();
                }
                c.commit();
            },
        );
    }
}

#[test]
fn an_overlay_closing_from_js_passes_escape_back_and_presses_outside_through() {
    // `<Overlay closing>` (an app's own popup kept mounted for its exit
    // animation) decodes to the same prop as `nsh-base`'s popups use: while
    // set, Escape/back and presses outside are not its.
    use crate::js::host::{HostCx, HostProps};
    let mut cx = HostCx::for_element(Tag::Overlay);
    let decode = |cx: &mut HostCx, v: bool| {
        <Prop as HostProps>::decode("closing", &HostTestValue::Bool(v), cx)
            .expect("an overlay prop")
            .expect("a value")
    };
    let on = decode(&mut cx, true);
    assert_eq!(on, Prop::Overlay(crate::OverlayProp::Closing(true)));
    let off = decode(&mut cx, false);
    assert!(
        crate::js::host::declarations().contains("closing?: boolean;"),
        "typed for TSX"
    );

    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    add(&mut c, 4, Tag::Overlay, 2, &[]);
    apply(
        &mut c,
        vec![
            overlay_prop(
                4,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
            ),
            Op::Listen {
                id: 4,
                event: EventKind::Cancel,
                enabled: true,
            },
            Op::Listen {
                id: 4,
                event: EventKind::PressOutside,
                enabled: true,
            },
        ],
    );
    c.commit();
    assert!(c.closes_on_press_outside(4));
    assert!(c.overlay_cancel(ROOT_ID, true));
    js_events(&mut c);

    apply(&mut c, vec![Op::SetProp { id: 4, prop: on }]);
    c.commit();
    assert!(
        !c.closes_on_press_outside(4),
        "presses outside pass through"
    );
    assert!(
        !c.overlay_cancel(ROOT_ID, true),
        "Escape and back pass through"
    );
    assert!(js_events(&mut c).is_empty());

    apply(&mut c, vec![Op::SetProp { id: 4, prop: off }]);
    c.commit();
    assert!(c.closes_on_press_outside(4), "back to hearing them");
    assert!(c.overlay_cancel(ROOT_ID, true));
}

/// A chat list is long enough that taking one row out leaves its key in
/// `children` until the detach flush, while `Release` has already freed the
/// slab slot. Opening a quote (an overlay) walks those children before the
/// flush. That walk used to panic with `invalid key`.
#[test]
fn overlay_walk_skips_a_released_child_still_listed() {
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    add(&mut c, 4, Tag::Overlay, 2, &[]);
    // Nested, so the overlay's own count does not end the walk before the
    // children. It stays: the released row is a plain view.
    add(&mut c, 6, Tag::Overlay, 4, &[]);
    let views: Vec<NodeId> = (0..40).map(|i| 8 + i * 2).collect();
    for id in &views {
        add(&mut c, *id, Tag::View, 4, &[]);
    }
    c.commit();

    let overlay = c.key(4).unwrap();
    assert!(
        c.nodes[overlay as usize].subtree_overlays > 1,
        "the walk must enter the children"
    );
    assert!(c.nodes[overlay as usize].children.len() > 32);
    let released = views[10];
    let stale = c.key(released).unwrap();
    assert_ne!(
        c.nodes[overlay as usize].children.last().copied(),
        Some(stale),
        "a tail detach is removed at once"
    );
    c.apply(Op::Release { id: released }).unwrap();
    // No commit: a commit flushes the stale keys first, which hides the bug.
    assert!(c.key(released).is_err(), "the slab key is freed");
    assert!(
        c.nodes[overlay as usize].detached_children,
        "the key stays listed until the flush"
    );
    assert!(c.nodes[overlay as usize].children.contains(&stale));
    assert!(!c.own_child(overlay, stale));

    c.overlay_state.hosts_dirty = false;
    c.queue_overlays_in(overlay, true);
    c.queue_overlays_in(c.key(2).unwrap(), true);
    c.sync_overlays();
}

/// [`FakeEngine`] that keeps a text to its line limit.
#[derive(Default)]
struct ClampingEngine;

impl TextEngine for ClampingEngine {
    /// The characters of each paragraph and the line limit.
    type Prepared = (Vec<usize>, u32);

    fn prepare(&self, text: &AttributedText) -> (Vec<usize>, u32) {
        let paragraphs = text.text.split('\n').map(|p| p.chars().count());
        (paragraphs.collect(), text.max_lines)
    }

    fn measure(&self, prepared: &(Vec<usize>, u32), max: Option<Points>) -> Size<Points> {
        let limit = prepared.1;
        let max = max.map(|m| m.0).filter(|m| *m > 0.0);
        let (mut width, mut lines) = (0.0f32, 0.0);
        for &chars in &prepared.0 {
            let w = chars as f32 * 8.0;
            let max = max.unwrap_or(f32::INFINITY);
            width = width.max(w.min(max));
            lines += (w / max).ceil().max(1.0);
        }
        let lines = if limit > 0 {
            lines.min(limit as f32)
        } else {
            lines
        };
        size_pt(width, lines * 16.0)
    }

    fn layout(&self, _: &(Vec<usize>, u32), _: Size<Points>) -> TextLayout {
        TextLayout(std::sync::Arc::new(()))
    }
}

/// The texts `batch` shows.
fn shown_texts(batch: Option<MountBatch>) -> Vec<String> {
    batch
        .iter()
        .flat_map(|b| &b.items)
        .filter_map(|i| match i {
            MountItem::Text { text, .. } => Some(text.text.clone()),
            _ => None,
        })
        .collect()
}

/// A text of node 2, `width` wide and `class`ed, in view 6, on a desktop.
fn clamped(class: &str, width: f32, idiom: crate::platform::Idiom) -> Core<AnyEngine> {
    clamped_in(class, width, idiom).0
}

/// [`clamped`], with its first batch.
fn clamped_in(
    class: &str,
    width: f32,
    idiom: crate::platform::Idiom,
) -> (Core<AnyEngine>, MountBatch) {
    let mut c = Core::any(ClampingEngine, Default::default());
    c.set_viewport(size_pt(400.0, 300.0));
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::Linux,
        idiom,
        ..crate::element::Environment::default()
    });
    for op in [
        Op::Create {
            id: 6,
            tag: Tag::View,
        },
        Op::Create {
            id: 2,
            tag: Tag::Text,
        },
        Op::SetProp {
            id: 2,
            prop: Prop::Class(format!("{class} w-[{width}px]").into()),
        },
        Op::CreateText {
            id: 4,
            text: "Quarterly report".into(),
        },
        Op::Insert {
            parent: 2,
            child: 4,
            before: None,
        },
        Op::Insert {
            parent: 6,
            child: 2,
            before: None,
        },
        Op::Insert {
            parent: ROOT_ID,
            child: 6,
            before: None,
        },
    ] {
        c.apply(op).unwrap();
    }
    let batch = c.commit().unwrap();
    (c, batch)
}

/// The pointer comes to text 2 (or leaves it) and rests past the delay.
fn rest_on(c: &mut Core<AnyEngine>, clock: &crate::time::Clock, kind: EventKind) {
    c.component_event(2, kind, &EventPayload::None);
    c.run_component_tasks();
    clock.advance_to(crate::time::now() + std::time::Duration::from_secs(2));
    c.run_component_tasks();
}

#[test]
fn a_cut_text_shows_all_of_itself_under_the_pointer() {
    use crate::platform::Idiom::Desktop;
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    // 16 characters of 8 points: 128 points.
    for class in ["truncate", "line-clamp-1", "truncate text-ellipsis"] {
        let mut c = clamped(class, 60.0, Desktop);
        let nodes = c.overlays.len();
        assert_eq!(
            nodes, 0,
            "{class}: nothing is made before the pointer comes"
        );
        rest_on(&mut c, &clock, EventKind::MouseEnter);
        assert_eq!(
            shown_texts(c.commit()),
            ["Quarterly report"],
            "{class}: the bubble shows the whole text"
        );
        rest_on(&mut c, &clock, EventKind::MouseLeave);
        c.commit();
        assert!(c.overlays.is_empty(), "{class}: released");
        // And again.
        rest_on(&mut c, &clock, EventKind::MouseEnter);
        assert_eq!(shown_texts(c.commit()), ["Quarterly report"], "{class}");
        // A press puts it away until the pointer comes again.
        c.component_event(2, EventKind::PressDown, &EventPayload::None);
        c.commit();
        assert_eq!(c.overlay_state.shown, 0, "{class}");
    }
    // Two lines are not enough for it either; three are.
    for (class, shows) in [("line-clamp-2", true), ("line-clamp-3", false)] {
        let mut c = clamped(class, 60.0, Desktop);
        rest_on(&mut c, &clock, EventKind::MouseEnter);
        assert_eq!(!c.overlays.is_empty(), shows, "{class}");
    }
}

#[test]
fn a_cut_text_that_comes_under_the_pointer_waits_for_a_move_but_not_a_drag() {
    use crate::{MouseButton, MouseEvent};
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mouse = |at_rest, pressed_button| {
        EventPayload::Mouse(MouseEvent {
            at_rest,
            pressed_button,
            ..Default::default()
        })
    };
    for (held, shown) in [(None, 1), (Some(MouseButton::Left), 0)] {
        let mut c = clamped("truncate", 60.0, crate::platform::Idiom::Desktop);
        // The platforms tell it no press, only that the move is a drag.
        for (kind, event) in [
            (EventKind::MouseEnter, mouse(true, None)),
            (EventKind::MouseMove, mouse(false, held)),
            (EventKind::MouseMove, mouse(false, None)),
        ] {
            c.component_event(2, kind, &event);
            clock.advance_to(crate::time::now() + std::time::Duration::from_secs(2));
            c.run_component_tasks();
            c.commit();
        }
        assert_eq!(c.overlay_state.shown, shown, "{held:?}");
    }
}

#[test]
fn only_a_text_that_can_be_cut_hears_the_pointer_for_it() {
    use crate::platform::Idiom::{Desktop, Terminal};
    for (class, idiom, hears) in [
        ("truncate", Desktop, true),
        ("line-clamp-3", Desktop, true),
        ("", Desktop, false),
        ("truncate text-clip", Desktop, false),
        ("truncate", Terminal, false),
    ] {
        let (mut c, batch) = clamped_in(class, 60.0, idiom);
        let events: Vec<_> = batch
            .items
            .iter()
            .filter_map(|i| match i {
                MountItem::Events { id: 2, events } => Some(*events),
                _ => None,
            })
            .collect();
        assert_eq!(events.len(), usize::from(hears), "{class}: told once");
        for events in events {
            assert!(events.contains(EventKind::MouseEnter), "{class}");
            assert!(events.contains(EventKind::MouseLeave), "{class}");
            assert!(!events.contains(EventKind::Touch), "{class}");
        }
        assert!(c.commit().is_none(), "{class}: nothing more to tell");
    }
}

#[test]
fn a_text_that_is_not_cut_shows_nothing_under_the_pointer() {
    use crate::platform::Idiom::{Desktop, Terminal};
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    for (class, width, idiom) in [
        // It fits, with room and exactly.
        ("truncate", 200.0, Desktop),
        ("truncate", 128.0, Desktop),
        // No limit; cut without an ellipsis.
        ("", 60.0, Desktop),
        ("line-clamp-1 text-clip", 60.0, Desktop),
        ("truncate", 60.0, Terminal),
    ] {
        let mut c = clamped(class, width, idiom);
        rest_on(&mut c, &clock, EventKind::MouseEnter);
        assert!(shown_texts(c.commit()).is_empty(), "{class} {width}");
        assert!(c.overlays.is_empty(), "{class} {width}");
    }
}

#[test]
fn a_cut_text_with_many_children_changes_under_the_pointer() {
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = clamped("truncate", 60.0, crate::platform::Idiom::Desktop);
    let append = |c: &mut Core<AnyEngine>, id: NodeId| {
        for op in [
            Op::CreateText {
                id,
                text: "x".into(),
            },
            Op::Insert {
                parent: 2,
                child: id,
                before: None,
            },
        ] {
            c.apply(op).unwrap();
        }
    };
    // Enough children for a released one to be let go of later.
    for i in 0..40 {
        append(&mut c, 100 + i * 2);
    }
    c.commit();
    rest_on(&mut c, &clock, EventKind::MouseEnter);
    c.commit();
    assert_eq!(c.overlay_state.shown, 1);
    assert_eq!(
        c.text_content(2),
        format!("Quarterly report{}", "x".repeat(40)),
        "the hint is no text of it"
    );
    // After the hint, which is not the last child when it goes.
    append(&mut c, 200);
    c.commit();
    assert!(c.overlays.is_empty());
    c.commit();
}

#[test]
fn the_next_cut_text_shows_at_once() {
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = clamped("truncate", 60.0, crate::platform::Idiom::Desktop);
    for op in [
        Op::Create {
            id: 10,
            tag: Tag::Text,
        },
        Op::SetProp {
            id: 10,
            prop: Prop::Class("truncate w-[60px]".into()),
        },
        Op::CreateText {
            id: 12,
            text: "Another long report".into(),
        },
        Op::Insert {
            parent: 10,
            child: 12,
            before: None,
        },
        Op::Insert {
            parent: 6,
            child: 10,
            before: None,
        },
    ] {
        c.apply(op).unwrap();
    }
    c.commit();
    rest_on(&mut c, &clock, EventKind::MouseEnter);
    assert_eq!(shown_texts(c.commit()), ["Quarterly report"]);
    // The pointer moves on to the next row, in one turn.
    c.component_event(2, EventKind::MouseLeave, &EventPayload::None);
    c.component_event(10, EventKind::MouseEnter, &EventPayload::None);
    c.run_component_tasks();
    assert_eq!(shown_texts(c.commit()), ["Another long report"]);
    assert_eq!(c.overlay_state.shown, 1);
    // And stays.
    c.commit();
    clock.advance_to(crate::time::now() + std::time::Duration::from_secs(2));
    c.run_component_tasks();
    c.commit();
    assert_eq!(c.overlay_state.shown, 1);
}

#[test]
fn newlines_at_the_end_are_nothing_cut() {
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    for (text, cut) in [("Report\n", false), ("Quarterly report\n", true)] {
        let mut c = clamped("line-clamp-1", 60.0, crate::platform::Idiom::Desktop);
        c.apply(Op::SetText {
            id: 4,
            text: text.into(),
        })
        .unwrap();
        c.commit();
        rest_on(&mut c, &clock, EventKind::MouseEnter);
        assert_eq!(!c.overlays.is_empty(), cut, "{text:?}");
    }
}

#[test]
fn a_hint_around_a_cut_text_shows_instead_of_its_text() {
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    // On the text itself, and on the view it is in.
    for owner in [2, 6] {
        let mut c = clamped("truncate", 60.0, crate::platform::Idiom::Desktop);
        for op in [
            Op::Create {
                id: 8,
                tag: Tag::View,
            },
            Op::SetProp {
                id: owner,
                prop: Prop::Tooltip(crate::overlay::TooltipContent::Node(8)),
            },
        ] {
            c.apply(op).unwrap();
        }
        c.commit();
        assert_eq!(c.overlays.len(), 1);
        rest_on(&mut c, &clock, EventKind::MouseEnter);
        c.commit();
        assert_eq!(c.overlays.len(), 1, "{owner}: the app's own only");
    }
}

#[test]
fn a_cut_texts_hint_goes_with_what_it_showed() {
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let shown = || {
        let mut c = clamped("truncate", 60.0, crate::platform::Idiom::Desktop);
        rest_on(&mut c, &clock, EventKind::MouseEnter);
        c.commit();
        assert_eq!(c.overlay_state.shown, 1);
        c
    };
    // The row took another item.
    let mut c = shown();
    c.apply(Op::SetText {
        id: 4,
        text: "Another long report".into(),
    })
    .unwrap();
    c.commit();
    assert!(c.overlays.is_empty());
    // The text went, with the pointer on it.
    let mut c = shown();
    c.apply(Op::Remove {
        parent: 6,
        child: 2,
    })
    .unwrap();
    c.apply(Op::Release { id: 2 }).unwrap();
    c.commit();
    assert!(c.overlays.is_empty());
    // It names nothing for screen readers: the text says it all.
    let c = shown();
    let key = c.key(2).unwrap();
    assert_eq!(
        c.nodes[key as usize]
            .props
            .as_ref()
            .and_then(|p| p.accessibility.label.clone()),
        None
    );
}
