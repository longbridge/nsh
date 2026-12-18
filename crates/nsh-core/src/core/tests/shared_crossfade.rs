//! `sharedBounds` crossfades: when both ends fill their bounds with an
//! opaque background, what is behind them never comes through while they
//! crossfade; otherwise both fade.

use super::*;
use crate::transition::Live;

/// The gallery's shared bounds card, its cards filled with `fill`: a box
/// (2) holding two rows of album cards (`row(4, ..)`, `row(6, ..)`), each
/// card keyed `card-N` and holding a label.
fn album_row(id: NodeId, cards: [(NodeId, u32); 2], fill: StyleValue<'static>) -> Vec<Op> {
    use StyleValue::{Number, Str};
    let mut ops = vec![
        Op::Create { id, tag: Tag::View },
        style_op(id, &[("flexDirection", Str("row")), ("gap", Number(8.0))]),
    ];
    for (card, n) in cards {
        ops.extend([
            Op::Create {
                id: card,
                tag: Tag::View,
            },
            style_op(
                card,
                &[
                    ("height", Number(72.0)),
                    ("flexGrow", Number(1.0)),
                    ("flexBasis", Number(0.0)),
                    ("borderRadius", Number(18.0)),
                    ("backgroundColor", fill),
                ],
            ),
            Op::SetProp {
                id: card,
                prop: Prop::SharedBounds(Some(format!("card-{n}").into())),
            },
            Op::Create {
                id: card + 1,
                tag: Tag::View,
            },
            style_op(card + 1, &[("height", Number(16.0))]),
            Op::Insert {
                parent: card,
                child: card + 1,
                before: None,
            },
            Op::Insert {
                parent: id,
                child: card,
                before: None,
            },
        ]);
    }
    ops.push(Op::Insert {
        parent: 2,
        child: id,
        before: None,
    });
    ops
}

fn album_box(c: &mut Core<FakeEngine>, fill: StyleValue<'static>) -> MountBatch {
    use StyleValue::Number;
    let mut ops = vec![
        Op::Create {
            id: 2,
            tag: Tag::View,
        },
        style_op(
            2,
            &[
                ("width", Number(324.0)),
                ("height", Number(232.0)),
                ("gap", Number(8.0)),
            ],
        ),
        Op::Insert {
            parent: 1,
            child: 2,
            before: None,
        },
    ];
    ops.extend(album_row(4, [(10, 1), (12, 2)], fill));
    ops.extend(album_row(6, [(14, 3), (16, 4)], fill));
    apply(c, ops);
    c.commit().unwrap()
}

/// Opens card `n` (`card`, in `row`): both rows go and the detail (20)
/// comes in the box.
fn open_detail(c: &mut Core<FakeEngine>, n: u32, fill: StyleValue<'static>) -> MountBatch {
    use StyleValue::Number;
    let mut ops = vec![
        Op::Remove {
            parent: 2,
            child: 4,
        },
        Op::Remove {
            parent: 2,
            child: 6,
        },
    ];
    for id in [4, 10, 11, 12, 13, 6, 14, 15, 16, 17] {
        ops.push(Op::Release { id });
    }
    ops.extend([
        Op::Create {
            id: 20,
            tag: Tag::View,
        },
        style_op(
            20,
            &[
                ("flex", Number(1.0)),
                ("borderRadius", Number(6.0)),
                ("backgroundColor", fill),
            ],
        ),
        Op::SetProp {
            id: 20,
            prop: Prop::SharedBounds(Some(format!("card-{n}").into())),
        },
        Op::Create {
            id: 21,
            tag: Tag::View,
        },
        style_op(21, &[("height", Number(27.0))]),
        Op::Insert {
            parent: 20,
            child: 21,
            before: None,
        },
        Op::Insert {
            parent: 2,
            child: 20,
            before: None,
        },
    ]);
    apply(c, ops);
    c.commit().unwrap()
}

/// The views of a few batches as a desktop backend animates them (the
/// `Live` its views run): styles, style transitions and removals faded
/// out by the batch's layout animation.
#[derive(Default)]
struct Desktop {
    views: rustc_hash::FxHashMap<NodeId, (Box<crate::ViewStyle>, Live, Bounds<Points>)>,
}

impl Desktop {
    fn play(&mut self, batch: &MountBatch) {
        let mut current = crate::LayoutAnimation::default();
        for item in &batch.items {
            match item {
                MountItem::LayoutAnimation(a) => current = *a,
                MountItem::ViewStyle { id, style } => {
                    let mut style = style.clone();
                    let view = self
                        .views
                        .entry(*id)
                        .or_insert_with(|| (style.clone(), Live::default(), Bounds::default()));
                    if let Some(restyle) = crate::transition::restyle(&view.0, &mut style, false) {
                        view.1.restyle(restyle);
                    }
                    view.0 = style;
                }
                MountItem::Remove { id } => {
                    if let (Some(t), Some(view)) = (current.delete, self.views.get_mut(id)) {
                        view.1.disappear(t);
                    }
                }
                _ => {}
            }
        }
    }

    /// The opacity `id` draws with at `now` (ms since the batch).
    fn opacity(&mut self, id: NodeId, now: f64) -> f32 {
        let (style, live, frame) = self.views.get_mut(&id).expect("a view");
        live.step(now, frame, style);
        style.opacity * live.opacity()
    }

    /// How much of what is behind two views drawn one over the other
    /// shows through at `now`.
    fn through(&mut self, a: NodeId, b: NodeId, now: f64) -> f32 {
        (1.0 - self.opacity(a, now)) * (1.0 - self.opacity(b, now))
    }
}

/// Plays `batch` on the native views, which views fading out stay in.
fn play(tree: &mut rustc_hash::FxHashMap<NodeId, Vec<NodeId>>, batch: &MountBatch) {
    play_fading(tree, batch);
}

const OPAQUE: StyleValue<'static> = StyleValue::Str("#3366ff");

#[test]
fn opaque_shared_bounds_ends_never_let_the_back_through() {
    let mut c = core();
    let mut tree = rustc_hash::FxHashMap::default();
    let mut desktop = Desktop::default();
    let batch = album_box(&mut c, OPAQUE);
    play(&mut tree, &batch);
    desktop.play(&batch);

    let batch = open_detail(&mut c, 3, OPAQUE);
    play(&mut tree, &batch);
    desktop.play(&batch);
    // The old card is drawn over the detail, which shows at once beneath
    // it from the card's corners to its own.
    assert_eq!(tree[&2], vec![20, 14], "{:?}", batch.items);
    let styles: Vec<_> = batch
        .items
        .iter()
        .filter_map(|m| match m {
            MountItem::ViewStyle { id: 20, style } => Some(style.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(styles.len(), 2, "{styles:?}");
    assert_eq!(styles[0].opacity, 1.0);
    assert_eq!(styles[0].border_radius, px(18.0));
    let t = styles[1].transition.expect("a corner transition");
    assert!(t.properties.has(crate::TransitionProps::SHAPE));
    assert!(!t.properties.has(crate::TransitionProps::OPACITY));
    assert_eq!(styles[1].border_radius, px(6.0));
    // Through the move (300 ms): the old card dissolves into the detail,
    // and nothing behind the pair shows.
    let run = f64::from(super::shared::DEFAULT_SHARED_TRANSITION.duration_ms);
    for at in [0.0, 0.25, 0.5, 0.75, 1.0] {
        let now = at * run;
        let (old, new) = (desktop.opacity(14, now), desktop.opacity(20, now));
        assert!((1.0 - old) * (1.0 - new) < 1e-6, "{at}: {old} over {new}");
        assert_eq!(new, 1.0, "{at}");
        if at == 0.5 {
            assert!(
                (old - 0.5).abs() < 0.01,
                "the old card at half the move: {old}"
            );
        }
    }
}

/// Closing into card 1 lifts its row after the old view was put in the
/// box: the old view still goes over it, after every lift.
#[test]
fn an_opaque_old_view_goes_over_a_row_its_pair_lifts() {
    let mut c = core();
    let mut tree = rustc_hash::FxHashMap::default();
    let mut desktop = Desktop::default();
    let batch = album_box(&mut c, OPAQUE);
    play(&mut tree, &batch);
    desktop.play(&batch);
    let batch = open_detail(&mut c, 1, OPAQUE);
    play(&mut tree, &batch);
    desktop.play(&batch);
    c.run_component_tasks();

    let mut ops = vec![
        Op::Remove {
            parent: 2,
            child: 20,
        },
        Op::Release { id: 20 },
        Op::Release { id: 21 },
    ];
    ops.extend(album_row(30, [(32, 1), (34, 2)], OPAQUE));
    ops.extend(album_row(36, [(38, 3), (40, 4)], OPAQUE));
    apply(&mut c, ops);
    let batch = c.commit().unwrap();
    play(&mut tree, &batch);
    desktop.play(&batch);
    // Card 1's row is lifted to the top of the box, the detail over it.
    assert_eq!(tree[&2], vec![36, 30, 20], "{:?}", batch.items);
    let run = f64::from(super::shared::DEFAULT_SHARED_TRANSITION.duration_ms);
    for at in [0.0, 0.5, 1.0] {
        assert!(desktop.through(20, 32, at * run) < 1e-6, "{at}");
    }
}

/// Ends that let the back through crossfade both ways: the new one fades
/// in from transparent as the old one fades out.
#[test]
fn translucent_shared_bounds_ends_both_fade() {
    let half = StyleValue::Str("rgba(51, 102, 255, 0.5)");
    let mut c = core();
    album_box(&mut c, half);
    let batch = open_detail(&mut c, 3, half);
    let styles: Vec<_> = batch
        .items
        .iter()
        .filter_map(|m| match m {
            MountItem::ViewStyle { id: 20, style } => Some(style.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(styles.len(), 2, "{styles:?}");
    assert_eq!(styles[0].opacity, 0.0);
    assert!(
        styles[1]
            .transition
            .is_some_and(|t| t.properties.has(crate::TransitionProps::OPACITY))
    );
    // One opaque end is not enough either.
    let mut c = core();
    album_box(&mut c, OPAQUE);
    let batch = open_detail(&mut c, 3, half);
    assert!(
        batch
            .items
            .iter()
            .any(|m| matches!(m, MountItem::ViewStyle { id: 20, style } if style.opacity == 0.0))
    );
}

/// An old view whose nearest remaining holder does not hold its pair
/// goes over the pair in the nearest view holding both.
#[test]
fn an_opaque_old_view_goes_where_it_is_drawn_over_its_pair() {
    use StyleValue::Number;
    let mut c = core();
    let mut tree = rustc_hash::FxHashMap::default();
    // 2 holds a list (3) with the card (5) and a detail pane (4) beside it.
    let mut ops = Vec::new();
    for (id, parent) in [(2, 1), (3, 2), (4, 2)] {
        ops.extend([
            Op::Create { id, tag: Tag::View },
            style_op(id, &[("width", Number(150.0)), ("height", Number(200.0))]),
            Op::Insert {
                parent,
                child: id,
                before: None,
            },
        ]);
    }
    ops.extend([
        Op::Create {
            id: 5,
            tag: Tag::View,
        },
        style_op(
            5,
            &[
                ("width", Number(60.0)),
                ("height", Number(40.0)),
                ("backgroundColor", OPAQUE),
            ],
        ),
        Op::SetProp {
            id: 5,
            prop: Prop::SharedBounds(Some("card".into())),
        },
        Op::Insert {
            parent: 3,
            child: 5,
            before: None,
        },
    ]);
    apply(&mut c, ops);
    play(&mut tree, &c.commit().unwrap());
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: 3,
                child: 5,
            },
            Op::Release { id: 5 },
            Op::Create {
                id: 6,
                tag: Tag::View,
            },
            style_op(
                6,
                &[
                    ("width", Number(150.0)),
                    ("height", Number(120.0)),
                    ("backgroundColor", OPAQUE),
                ],
            ),
            Op::SetProp {
                id: 6,
                prop: Prop::SharedBounds(Some("card".into())),
            },
            Op::Insert {
                parent: 4,
                child: 6,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    play(&mut tree, &batch);
    // Over the pane the detail is in, at the card's place (0, 0 in 2).
    assert_eq!(tree[&2].last(), Some(&5), "{:?}", batch.items);
    assert!(!tree[&3].contains(&5));
    assert_eq!(
        frames_of(&batch, 5).first(),
        Some(&rect(0.0, 0.0, 60.0, 40.0))
    );
    // It shows at once beneath it.
    assert!(
        !batch
            .items
            .iter()
            .any(|m| matches!(m, MountItem::ViewStyle { id: 6, style } if style.opacity < 1.0))
    );
}
