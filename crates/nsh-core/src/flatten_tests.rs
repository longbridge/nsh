use super::*;
use crate::{
    geometry::{Size, bounds},
    ops::{EventMask, ROOT_ID, SharedResize},
    platform::MENU_BUTTON_COMPONENT,
    props::{LayoutAnimation, LayoutCurve, LayoutTransition},
};

fn frame(x: f32, y: f32, w: f32, h: f32) -> Bounds<Points> {
    bounds(
        Point {
            x: Points(x),
            y: Points(y),
        },
        Size {
            width: Points(w),
            height: Points(h),
        },
    )
}

fn create(id: NodeId, kind: ViewKind) -> MountItem {
    MountItem::Create { id, kind }
}

fn insert(parent: NodeId, child: NodeId, before: Option<NodeId>) -> MountItem {
    MountItem::Insert {
        parent,
        child,
        before,
    }
}

fn place(id: NodeId, x: f32, y: f32) -> MountItem {
    MountItem::Frame {
        id,
        frame: frame(x, y, 10.0, 10.0),
    }
}

fn run(f: &mut Flattener, items: Vec<MountItem>) -> Vec<MountItem> {
    let mut batch = MountBatch { items };
    f.rewrite(&mut batch);
    batch.items
}

/// A compact form of the rewritten items, to compare against.
fn show(items: &[MountItem]) -> Vec<String> {
    items
        .iter()
        .map(|i| match i {
            MountItem::Create { id, .. } => format!("create {id}"),
            MountItem::Insert {
                parent,
                child,
                before,
            } => match before {
                Some(b) => format!("insert {child} in {parent} below {b}"),
                None => format!("insert {child} in {parent}"),
            },
            MountItem::Remove { id } => format!("remove {id}"),
            MountItem::Delete { id } => format!("delete {id}"),
            MountItem::Frame { id, frame } => {
                format!("frame {id} {} {}", frame.origin.x.0, frame.origin.y.0)
            }
            MountItem::Events { id, .. } => format!("events {id}"),
            MountItem::Overflow { id, extent } => match extent {
                Some(e) => format!(
                    "overflow {id} {} {} {} {}",
                    e.origin.x.0, e.origin.y.0, e.size.width.0, e.size.height.0
                ),
                None => format!("overflow {id} none"),
            },
            MountItem::TreeOrder(order) => format!("order {order:?}"),
            _ => "other".into(),
        })
        .collect()
}

/// Root ← 2 (View, real: under the root) ← 3 (flat) ← 4, 5 (Text).
fn mount_row(f: &mut Flattener) -> Vec<String> {
    show(&run(
        f,
        vec![
            create(2, ViewKind::View),
            create(3, ViewKind::View),
            create(4, ViewKind::Text),
            create(5, ViewKind::Text),
            // Bottom-up, as the core mounts a new subtree.
            insert(3, 4, None),
            insert(3, 5, None),
            insert(2, 3, None),
            insert(ROOT_ID, 2, None),
            place(2, 0.0, 0.0),
            place(3, 20.0, 30.0),
            place(4, 1.0, 2.0),
            place(5, 3.0, 4.0),
        ],
    ))
}

#[test]
fn layout_only_node_gets_no_view_and_children_go_to_the_host_at_its_offset() {
    let mut f = Flattener::new();
    assert_eq!(
        mount_row(&mut f),
        [
            "create 2",
            "create 4",
            "create 5",
            "insert 4 in 2",
            "insert 5 in 2",
            "insert 2 in 1",
            "frame 2 0 0",
            "frame 4 21 32",
            "frame 5 23 34",
        ]
    );
    assert!(f.is_flat(3));
    assert!(!f.is_flat(2));
}

#[test]
fn a_flat_node_moving_re_places_its_views() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    assert_eq!(
        show(&run(&mut f, vec![place(3, 0.0, 100.0)])),
        ["frame 4 1 102", "frame 5 3 104"]
    );
    // A size change alone moves nothing.
    assert_eq!(
        show(&run(
            &mut f,
            vec![MountItem::Frame {
                id: 3,
                frame: frame(0.0, 100.0, 50.0, 50.0),
            }]
        )),
        Vec::<String>::new()
    );
}

#[test]
fn anything_beyond_a_frame_keeps_a_new_node_real() {
    let mut f = Flattener::new();
    let out = show(&run(
        &mut f,
        vec![
            create(2, ViewKind::View),
            create(3, ViewKind::View),
            MountItem::Events {
                id: 3,
                events: EventMask::default(),
            },
            insert(2, 3, None),
            insert(ROOT_ID, 2, None),
        ],
    ));
    assert_eq!(
        out,
        [
            "create 2",
            "create 3",
            "events 3",
            "insert 3 in 2",
            "insert 2 in 1"
        ]
    );
    assert!(!f.is_flat(3));
}

/// The parts of a `MenuButton` in `parent`: the box `id` around the app's
/// content (`id + 1`) and the system's button over it (`id + 2`).
fn menu_button(parent: NodeId, id: NodeId) -> Vec<MountItem> {
    vec![
        create(id, ViewKind::View),
        create(id + 1, ViewKind::Text),
        insert(id, id + 1, None),
        create(id + 2, ViewKind::Native),
        component(id + 2, MENU_BUTTON_COMPONENT),
        insert(id, id + 2, None),
        insert(parent, id, None),
    ]
}

fn component(id: NodeId, name: &str) -> MountItem {
    MountItem::Component {
        id,
        name: name.into(),
    }
}

#[test]
fn the_box_around_a_menu_button_stays_real() {
    let mut f = Flattener::new();
    let mut items = vec![create(2, ViewKind::View), create(3, ViewKind::View)];
    items.extend(menu_button(3, 10));
    items.extend(menu_button(3, 20));
    items.extend([
        create(4, ViewKind::Text),
        insert(3, 4, None),
        insert(2, 3, None),
        insert(ROOT_ID, 2, None),
    ]);
    let out = show(&run(&mut f, items));
    // Each button is in a box of its own, with the content it stands for,
    // not in the host beside the page's other views.
    for (id, inside) in [(10, [11, 12]), (20, [21, 22])] {
        assert!(!f.is_flat(id));
        assert!(out.contains(&format!("insert {id} in 2")), "{out:?}");
        for view in inside {
            assert!(out.contains(&format!("insert {view} in {id}")), "{out:?}");
        }
    }
    assert!(out.contains(&"insert 4 in 2".into()), "{out:?}");
    // A box holding other views only is flat as ever.
    assert!(f.is_flat(3));
}

#[test]
fn a_box_around_another_component_is_flat() {
    let mut f = Flattener::new();
    run(
        &mut f,
        vec![
            create(2, ViewKind::View),
            create(3, ViewKind::View),
            create(4, ViewKind::Native),
            component(4, "com.example.map"),
            insert(3, 4, None),
            insert(2, 3, None),
            insert(ROOT_ID, 2, None),
        ],
    );
    assert!(f.is_flat(3));
}

#[test]
fn a_menu_button_mounted_later_promotes_the_flat_box_around_it() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    let out = show(&run(
        &mut f,
        vec![
            create(6, ViewKind::Native),
            component(6, MENU_BUTTON_COMPONENT),
            insert(3, 6, None),
        ],
    ));
    assert_eq!(
        out,
        [
            "create 3",
            "insert 3 in 2",
            "frame 3 20 30",
            "insert 4 in 3",
            "frame 4 1 2",
            "insert 5 in 3",
            "frame 5 3 4",
            "create 6",
            "other",
            "insert 6 in 3",
        ]
    );
}

#[test]
fn a_flat_node_several_items_are_about_is_promoted_once() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    let events = || MountItem::Events {
        id: 3,
        events: EventMask::default(),
    };
    let mut items = vec![events(), events()];
    items.extend([
        create(6, ViewKind::Native),
        component(6, MENU_BUTTON_COMPONENT),
        insert(3, 6, None),
    ]);
    let out = show(&run(&mut f, items));
    assert_eq!(out.iter().filter(|item| *item == "create 3").count(), 1);
    // Nor does the next batch.
    let out = show(&run(&mut f, vec![events()]));
    assert_eq!(out, ["events 3"]);
}

#[test]
fn direct_children_of_unknown_or_non_view_parents_stay_real() {
    let mut f = Flattener::new();
    run(
        &mut f,
        vec![
            create(2, ViewKind::View),
            create(3, ViewKind::Scroll),
            create(4, ViewKind::View),
            insert(ROOT_ID, 2, None),
            insert(2, 3, None),
            insert(3, 4, None),
        ],
    );
    assert!(!f.is_flat(2));
    assert!(!f.is_flat(4));
}

#[test]
fn a_later_style_promotes_the_flat_node_in_place() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    let out = show(&run(
        &mut f,
        vec![MountItem::Events {
            id: 3,
            events: EventMask::default(),
        }],
    ));
    assert_eq!(
        out,
        [
            "create 3",
            "insert 3 in 2",
            "frame 3 20 30",
            "insert 4 in 3",
            "frame 4 1 2",
            "insert 5 in 3",
            "frame 5 3 4",
            "events 3",
        ]
    );
    assert!(!f.is_flat(3));
}

fn overflow(id: NodeId, extent: Option<Bounds<Points>>) -> MountItem {
    MountItem::Overflow { id, extent }
}

/// #5929: a child mounting outside a flat node (a button overhanging the
/// box around a focused field) moves no view: the flat node keeps its area
/// and stays flat, so the field is not taken out of its parent.
#[test]
fn a_child_overhanging_a_flat_node_keeps_it_flat() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    let out = show(&run(
        &mut f,
        vec![
            create(6, ViewKind::View),
            insert(3, 6, None),
            MountItem::Frame {
                id: 6,
                frame: frame(-12.0, 0.0, 44.0, 44.0),
            },
            MountItem::Events {
                id: 6,
                events: EventMask::default(),
            },
            overflow(3, Some(frame(-12.0, 0.0, 44.0, 44.0))),
        ],
    ));
    assert_eq!(
        out,
        ["create 6", "insert 6 in 2", "frame 6 8 30", "events 6"]
    );
    assert!(f.is_flat(3));
    // Back inside: still no item about 3.
    let out = show(&run(&mut f, vec![overflow(3, None)]));
    assert!(out.is_empty(), "{out:?}");
    assert!(f.is_flat(3));
}

#[test]
fn an_area_in_the_creating_batch_keeps_a_new_node_flat() {
    let mut f = Flattener::new();
    let mut items = vec![
        create(2, ViewKind::View),
        create(3, ViewKind::View),
        create(4, ViewKind::Text),
        insert(3, 4, None),
        insert(2, 3, None),
        insert(ROOT_ID, 2, None),
        place(2, 0.0, 0.0),
        place(3, 20.0, 30.0),
        place(4, -5.0, 2.0),
    ];
    items.push(overflow(3, Some(frame(-5.0, 0.0, 15.0, 12.0))));
    items.push(overflow(2, Some(frame(15.0, 0.0, 15.0, 42.0))));
    let out = show(&run(&mut f, items));
    assert!(f.is_flat(3));
    assert!(!out.iter().any(|i| i.starts_with("overflow 3")), "{out:?}");
    assert!(
        out.contains(&"overflow 2 15 0 15 42".to_string()),
        "{out:?}"
    );
}

#[test]
fn a_promoted_node_gets_the_area_it_kept() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    run(
        &mut f,
        vec![overflow(3, Some(frame(-4.0, 0.0, 14.0, 10.0)))],
    );
    let out = show(&run(
        &mut f,
        vec![MountItem::Events {
            id: 3,
            events: EventMask::default(),
        }],
    ));
    assert_eq!(
        out,
        [
            "create 3",
            "insert 3 in 2",
            "frame 3 20 30",
            "overflow 3 -4 0 14 10",
            "insert 4 in 3",
            "frame 4 1 2",
            "insert 5 in 3",
            "frame 5 3 4",
            "events 3",
        ]
    );
    // Real now: its areas go through.
    let out = show(&run(&mut f, vec![overflow(3, None)]));
    assert_eq!(out, ["overflow 3 none"]);
}

#[test]
fn a_promotion_comes_before_the_frames_a_layout_animation_moves() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    // The photo (4) moves and its row (3) takes events after that frame:
    // the row is promoted first, its views at the frames they had, so the
    // platform animates 4 once, in its new host.
    let out = show(&run(
        &mut f,
        vec![
            MountItem::LayoutAnimation(Default::default()),
            MountItem::Frame {
                id: 4,
                frame: frame(1.0, 2.0, 40.0, 10.0),
            },
            MountItem::Events {
                id: 3,
                events: EventMask::default(),
            },
        ],
    ));
    assert_eq!(
        out,
        [
            "create 3",
            "insert 3 in 2",
            "frame 3 20 30",
            "insert 4 in 3",
            "frame 4 1 2",
            "insert 5 in 3",
            "frame 5 3 4",
            "other",
            "frame 4 1 2",
            "events 3",
        ]
    );
    assert!(!f.is_flat(3));
}

/// `frame {id} {x} {y} {h}` of each frame, with the animation it takes.
fn moves(items: &[MountItem]) -> Vec<String> {
    let mut animated = false;
    let mut out = Vec::new();
    for item in items {
        match item {
            MountItem::LayoutAnimation(a) => animated = a.update.is_some(),
            MountItem::Frame { id, frame } => out.push(format!(
                "frame {id} {} {} {}{}",
                frame.origin.x.0,
                frame.origin.y.0,
                frame.size.height.0,
                if animated { " animated" } else { "" }
            )),
            _ => {}
        }
    }
    out
}

fn animation(update: bool) -> MountItem {
    MountItem::LayoutAnimation(LayoutAnimation {
        update: update.then(|| LayoutTransition::new(LayoutCurve::EaseOut, 300.0)),
        ..Default::default()
    })
}

fn place_high(id: NodeId, x: f32, y: f32, h: f32) -> MountItem {
    MountItem::Frame {
        id,
        frame: frame(x, y, 10.0, h),
    }
}

#[test]
fn a_view_rounded_anew_goes_on_moving_with_its_flat_node() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    // The row (3) moves by a fraction of a pixel more: its views round to
    // other heights and places, which the core does not animate (#8628).
    let out = run(
        &mut f,
        vec![
            animation(true),
            place(3, 20.0, 100.0),
            animation(false),
            place_high(4, 1.0, 2.0, 10.5),
            place_high(5, 3.0, 4.5, 10.0),
            // What follows still applies at once.
            place(2, 0.0, 1.0),
        ],
    );
    assert_eq!(
        moves(&out),
        [
            "frame 4 21 102 10.5 animated",
            "frame 5 23 104.5 10 animated",
            "frame 2 0 1 10",
        ]
    );
    // Only in the batch that moves it.
    let out = run(&mut f, vec![place_high(4, 1.0, 2.0, 10.0)]);
    assert_eq!(moves(&out), ["frame 4 21 102 10"]);
}

#[test]
fn a_flat_node_rounded_anew_in_a_moving_one_moves_its_views_with_it() {
    let mut f = Flattener::new();
    // 2 (real) ← 3 (flat) ← 6 (flat) ← 4.
    run(
        &mut f,
        vec![
            create(2, ViewKind::View),
            create(3, ViewKind::View),
            create(6, ViewKind::View),
            create(4, ViewKind::Text),
            insert(6, 4, None),
            insert(3, 6, None),
            insert(2, 3, None),
            insert(ROOT_ID, 2, None),
            place(2, 0.0, 0.0),
            place(3, 0.0, 30.0),
            place(6, 0.0, 5.0),
            place(4, 0.0, 1.0),
        ],
    );
    let out = run(
        &mut f,
        vec![
            animation(true),
            place(3, 0.0, 100.0),
            animation(false),
            place(6, 0.0, 5.5),
        ],
    );
    assert_eq!(moves(&out), ["frame 4 0 106.5 10 animated"]);
}

#[test]
fn a_shared_element_in_a_moving_flat_node_keeps_its_own_move() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    // It is placed at its pair's frame, which can be as near as rounding,
    // and moves from there (`core/shared.rs`).
    let out = run(
        &mut f,
        vec![
            animation(true),
            place(3, 20.0, 100.0),
            animation(false),
            place(4, 1.0, 2.5),
            animation(true),
            place(4, 1.0, 2.0),
        ],
    );
    assert_eq!(
        moves(&out),
        [
            // Taken for rounding until its own move is known: the start at once
            // below ends this one.
            "frame 4 21 102.5 10 animated",
            "frame 5 23 104 10 animated",
            "frame 4 21 102.5 10",
            "frame 4 21 102 10 animated",
        ]
    );
}

#[test]
fn shared_elements_that_start_together_keep_their_own_moves() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    // Both start before either moves, and the first says how its content
    // follows the frame after it: its start is not that frame.
    let out = run(
        &mut f,
        vec![
            animation(true),
            place(3, 20.0, 100.0),
            animation(false),
            place(4, 1.0, 2.5),
            place(5, 3.0, 4.5),
            MountItem::FrameContent {
                id: 4,
                resize: SharedResize::Clip,
                size: Size::default(),
            },
            animation(true),
            place(4, 1.0, 2.0),
            place(5, 3.0, 4.0),
        ],
    );
    let content = out
        .iter()
        .position(|i| matches!(i, MountItem::FrameContent { .. }));
    let (before, after) = out.split_at(content.unwrap());
    // Each start is placed once, with the other.
    assert_eq!(
        moves(before)[2..],
        ["frame 4 21 102.5 10", "frame 5 23 104.5 10"]
    );
    assert_eq!(
        moves(after),
        ["frame 4 21 102 10 animated", "frame 5 23 104 10 animated"]
    );
}

#[test]
fn the_last_of_a_long_list_is_found_from_the_end() {
    for len in 0..40 {
        let ids: Vec<NodeId> = (0..len).map(|i| i % 11).collect();
        for id in 0..12 {
            assert_eq!(
                last_position(&ids, id),
                ids.iter().rposition(|c| *c == id),
                "{id} in {len}"
            );
        }
    }
}

#[test]
fn a_view_that_changes_in_a_moving_flat_node_changes_at_once() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    // Not by rounding: a row that gained one above it (#1952).
    let out = run(
        &mut f,
        vec![
            animation(true),
            place(3, 20.0, 100.0),
            animation(false),
            place(4, 1.0, 22.0),
        ],
    );
    assert_eq!(
        moves(&out),
        [
            "frame 4 21 102 10 animated",
            "frame 5 23 104 10 animated",
            "frame 4 21 122 10",
        ]
    );
}

#[test]
fn inserts_keep_tree_order_among_the_hosts_views() {
    // 2 (real) ← [6 (Text), 3 (flat) ← [4, 5], 7 (Text)].
    let mut f = Flattener::new();
    run(
        &mut f,
        vec![
            create(2, ViewKind::View),
            create(3, ViewKind::View),
            create(4, ViewKind::Text),
            create(6, ViewKind::Text),
            create(7, ViewKind::Text),
            insert(ROOT_ID, 2, None),
            insert(2, 6, None),
            insert(2, 3, None),
            insert(2, 7, None),
            insert(3, 4, None),
        ],
    );
    assert!(f.is_flat(3));
    // A new last child of the flat node goes below 7, the next real view.
    let out = show(&run(
        &mut f,
        vec![create(5, ViewKind::Text), insert(3, 5, None)],
    ));
    assert_eq!(out, ["create 5", "insert 5 in 2 below 7"]);
    // Before 4: below 4.
    let out = show(&run(
        &mut f,
        vec![create(8, ViewKind::Text), insert(3, 8, Some(4))],
    ));
    assert_eq!(out, ["create 8", "insert 8 in 2 below 4"]);
}

#[test]
fn removing_and_deleting_a_flat_node_handles_its_views() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    assert_eq!(
        show(&run(&mut f, vec![MountItem::Remove { id: 3 }])),
        ["remove 4", "remove 5"]
    );
    // Back in, at the same offset.
    assert_eq!(
        show(&run(&mut f, vec![insert(2, 3, None)])),
        ["insert 4 in 2", "insert 5 in 2"]
    );
    assert_eq!(
        show(&run(
            &mut f,
            vec![
                MountItem::Delete { id: 4 },
                MountItem::Delete { id: 5 },
                MountItem::Delete { id: 3 },
            ]
        )),
        ["delete 4", "delete 5"]
    );
    assert!(!f.is_flat(3));
}

#[test]
fn moving_a_flat_node_under_a_non_view_promotes_it() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    let out = show(&run(
        &mut f,
        vec![
            create(9, ViewKind::Scroll),
            insert(2, 9, None),
            insert(9, 3, None),
        ],
    ));
    assert_eq!(
        out,
        [
            "create 9",
            "insert 9 in 2",
            "create 3",
            "insert 3 in 2 below 9",
            "frame 3 20 30",
            "insert 4 in 3",
            "frame 4 1 2",
            "insert 5 in 3",
            "frame 5 3 4",
            "insert 3 in 9",
        ]
    );
}

#[test]
fn nested_flat_nodes_sum_their_offsets() {
    let mut f = Flattener::new();
    let out = show(&run(
        &mut f,
        vec![
            create(2, ViewKind::View),
            create(3, ViewKind::View),
            create(4, ViewKind::View),
            create(5, ViewKind::Text),
            insert(ROOT_ID, 2, None),
            insert(2, 3, None),
            insert(3, 4, None),
            insert(4, 5, None),
            place(3, 10.0, 10.0),
            place(4, 5.0, 5.0),
            place(5, 1.0, 1.0),
        ],
    ));
    assert_eq!(
        out,
        [
            "create 2",
            "create 5",
            "insert 2 in 1",
            "insert 5 in 2",
            "frame 5 16 16"
        ]
    );
    assert_eq!(
        show(&run(&mut f, vec![MountItem::TreeOrder(vec![2, 3, 4, 5])])),
        ["order [2, 5]"]
    );
}

#[test]
fn a_flat_node_resolves_to_its_host_at_its_origin() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    let (view, at, size) = f.resolve(3);
    assert_eq!(view, 2);
    assert_eq!(at.map(|p| (p.x.0, p.y.0)), Some((20.0, 30.0)));
    assert_eq!(size.map(|s| s.width.0), Some(10.0));
    assert_eq!(f.resolve(4), (4, None, None));
}

#[test]
fn moving_a_view_into_a_detached_flat_node_takes_it_off_screen() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    run(&mut f, vec![MountItem::Remove { id: 3 }]);
    let out = show(&run(
        &mut f,
        vec![create(6, ViewKind::Text), insert(2, 6, None)],
    ));
    assert_eq!(out, ["create 6", "insert 6 in 2"]);
    assert_eq!(show(&run(&mut f, vec![insert(3, 6, None)])), ["remove 6"]);
}

#[test]
fn a_released_subtree_deletes_children_before_the_parent() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    assert_eq!(
        show(&run(
            &mut f,
            vec![
                MountItem::Delete { id: 4 },
                MountItem::Delete { id: 5 },
                MountItem::Delete { id: 3 },
                MountItem::Delete { id: 2 },
            ]
        )),
        ["delete 4", "delete 5", "delete 2"]
    );
    assert!(f.nodes.is_empty());
}

/// Root ← 2 (Stack) ← 3, 4 (pages); on 4 a box, 5, with a text, 6.
fn mount_pages(f: &mut Flattener) {
    run(
        f,
        vec![
            create(2, ViewKind::Stack),
            create(3, ViewKind::Screen),
            create(4, ViewKind::Screen),
            create(5, ViewKind::View),
            create(6, ViewKind::Text),
            insert(5, 6, None),
            insert(4, 5, None),
            insert(2, 3, None),
            insert(2, 4, None),
            insert(ROOT_ID, 2, None),
        ],
    );
}

#[test]
fn a_page_leaves_its_stack_before_what_is_in_it_is_deleted() {
    let released = [6, 5, 4].map(|id| MountItem::Delete { id });
    let taken_out = [MountItem::Remove { id: 4 }];
    for items in [released.to_vec(), [&taken_out[..], &released].concat()] {
        let mut f = Flattener::new();
        mount_pages(&mut f);
        assert_eq!(
            show(&run(&mut f, items)),
            ["remove 4", "delete 6", "delete 5", "delete 4"]
        );
    }
}

#[test]
fn a_page_put_below_one_that_goes_is_below_the_page_over_that() {
    let mut f = Flattener::new();
    mount_pages(&mut f);
    run(
        &mut f,
        vec![create(7, ViewKind::Screen), insert(2, 7, None)],
    );
    let mut items = vec![create(8, ViewKind::Screen), insert(2, 8, Some(4))];
    items.extend([6, 5, 4].map(|id| MountItem::Delete { id }));
    assert_eq!(
        show(&run(&mut f, items)),
        [
            "remove 4",
            "create 8",
            "insert 8 in 2 below 7",
            "delete 6",
            "delete 5",
            "delete 4"
        ]
    );
    assert_eq!(f.nodes[&2].children, [3, 8, 7]);
}

#[test]
fn a_stack_deleted_with_its_pages_takes_none_out_first() {
    let mut f = Flattener::new();
    mount_pages(&mut f);
    let released = [3, 6, 5, 4, 2].map(|id| MountItem::Delete { id });
    assert_eq!(
        show(&run(&mut f, released.into())),
        ["delete 3", "delete 6", "delete 5", "delete 4", "delete 2"]
    );
}

#[test]
fn a_deleted_flat_node_takes_what_is_kept_of_it_out_of_the_host() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    // 5 is inserted elsewhere later.
    let deleted = [4, 3].map(|id| MountItem::Delete { id });
    assert_eq!(show(&run(&mut f, deleted.into())), ["delete 4", "remove 5"]);
    assert_eq!(
        show(&run(&mut f, vec![insert(2, 5, None)])),
        ["insert 5 in 2", "frame 5 3 4"]
    );
}

#[test]
fn a_flat_node_deleted_in_the_batch_that_creates_it_keeps_nothing() {
    let mut f = Flattener::new();
    mount_row(&mut f);
    let items = vec![
        create(6, ViewKind::View),
        create(7, ViewKind::Text),
        insert(6, 7, None),
        insert(2, 6, None),
        MountItem::Delete { id: 6 },
        MountItem::Delete { id: 7 },
    ];
    assert_eq!(
        show(&run(&mut f, items)),
        ["create 7", "insert 7 in 2", "delete 7"]
    );
}

#[test]
fn a_modal_under_a_flat_node_keeps_its_window_frame() {
    // A Sheet declared inside a row (a flat node at 20, 30): its modal root is
    // placed against the window, not the host, so the row's offset is not
    // added to it (#5904).
    let mut f = Flattener::new();
    mount_row(&mut f);
    assert_eq!(
        show(&run(
            &mut f,
            vec![
                create(6, ViewKind::Modal),
                create(7, ViewKind::Text),
                insert(6, 7, None),
                insert(3, 6, None),
                place(6, 0.0, 0.0),
                place(7, 1.0, 2.0),
            ],
        )),
        [
            "create 6",
            "create 7",
            "insert 7 in 6",
            "insert 6 in 2",
            "frame 6 0 0",
            "frame 7 1 2",
        ]
    );
    // The row moving leaves the modal where it is.
    assert_eq!(
        show(&run(&mut f, vec![place(3, 0.0, 100.0)])),
        ["frame 4 1 102", "frame 5 3 104"]
    );
}
