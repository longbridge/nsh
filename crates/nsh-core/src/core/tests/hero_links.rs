//! The hero links of `animation="shared"` pages (`ScreenConfig::hero_links`)
//! and pops the platform made itself (`Core::heroes_returned`).

use super::*;
use crate::{HeroLink, ScreenAnimation, SharedResize};

/// The links of the `ScreenConfig`s `batch` sends page `page`, in order.
fn links_sent(batch: &MountBatch, page: NodeId) -> Vec<Vec<HeroLink>> {
    batch
        .items
        .iter()
        .filter_map(|m| match m {
            MountItem::ScreenConfig { id, config } if *id == page => {
                Some(config.hero_links.clone())
            }
            _ => None,
        })
        .collect()
}

fn configs_sent(batch: &MountBatch) -> usize {
    batch
        .items
        .iter()
        .filter(|m| matches!(m, MountItem::ScreenConfig { .. }))
        .count()
}

fn commit(c: &mut Core<FakeEngine>, ops: Vec<Op>) -> MountBatch {
    apply(c, ops);
    c.commit().unwrap_or_default()
}

fn set(id: NodeId, prop: Prop) -> Op {
    Op::SetProp { id, prop }
}

fn view(id: NodeId, parent: NodeId, style: &[(&str, StyleValue)]) -> Vec<Op> {
    vec![
        Op::Create { id, tag: Tag::View },
        style_op(id, style),
        Op::Insert {
            parent,
            child: id,
            before: None,
        },
    ]
}

/// Pops page 5 as the app does: taken out and released with its photo.
fn pop_hero(c: &mut Core<FakeEngine>) -> MountBatch {
    commit(
        c,
        vec![
            Op::Remove {
                parent: 2,
                child: 5,
            },
            Op::Release { id: 6 },
            Op::Release { id: 5 },
        ],
    )
}

/// Whether `batch` moves the thumbnail 4 back from the hero's frame: any
/// frame of it, or a layout animation running one.
fn flies_back(batch: &MountBatch) -> bool {
    !frames_of(batch, 4).is_empty()
        || animated_frames(batch)
            .iter()
            .any(|&(id, transition)| id == 4 && transition.is_some())
}

#[test]
fn a_pushed_hero_page_links_its_hero_to_the_source_below_in_one_config() {
    let mut c = core();
    hero_scene(&mut c);
    let batch = push_hero(&mut c, ScreenAnimation::Shared);
    // One config, sent after layout, with the photo linked to the
    // thumbnail on the page below.
    assert_eq!(links_sent(&batch, 5), vec![vec![HeroLink::new(6, 4)]]);
    // The page below is no hero page: it has none.
    assert!(links_sent(&batch, 3).iter().all(Vec::is_empty));
}

#[test]
fn pages_without_the_hero_transition_have_no_links() {
    for animation in [ScreenAnimation::Default, ScreenAnimation::Fade] {
        let mut c = core();
        hero_scene(&mut c);
        let batch = push_hero(&mut c, animation);
        assert!(links_sent(&batch, 5).iter().all(Vec::is_empty));
    }
}

#[test]
fn leaving_the_hero_transition_drops_the_links_and_coming_back_restores_them() {
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    let batch = commit(
        &mut c,
        vec![set(
            5,
            Prop::Screen(ScreenProp::Animation(ScreenAnimation::Fade)),
        )],
    );
    assert_eq!(links_sent(&batch, 5), vec![vec![]]);
    let batch = commit(
        &mut c,
        vec![set(
            5,
            Prop::Screen(ScreenProp::Animation(ScreenAnimation::Shared)),
        )],
    );
    assert_eq!(links_sent(&batch, 5), vec![vec![HeroLink::new(6, 4)]]);
}

#[test]
fn commits_that_change_no_key_send_no_links() {
    use StyleValue::Number;
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    // A view on the page below changing every frame (a ticking label), and
    // the source itself moving: nothing about the pair changes.
    commit(
        &mut c,
        view(7, 3, &[("width", Number(10.0)), ("height", Number(10.0))]),
    );
    for i in 0..5 {
        let batch = commit(
            &mut c,
            vec![
                style_op(
                    7,
                    &[("width", Number(11.0 + i as f32)), ("height", Number(10.0))],
                ),
                style_op(
                    4,
                    &[
                        ("width", Number(40.0)),
                        ("height", Number(40.0)),
                        ("marginLeft", Number(10.0 + i as f32)),
                        ("marginTop", Number(20.0)),
                    ],
                ),
            ],
        );
        assert_eq!(configs_sent(&batch), 0, "commit {i}: {:?}", batch.items);
    }
    // An empty commit does nothing.
    assert!(c.commit().is_none_or(|b| configs_sent(&b) == 0));
}

#[test]
fn pages_pushed_and_popped_above_a_hero_page_send_it_nothing() {
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    // Another page over it: what its heroes go back into is the same.
    let batch = commit(
        &mut c,
        vec![
            Op::Create {
                id: 9,
                tag: Tag::Screen,
            },
            Op::Insert {
                parent: 2,
                child: 9,
                before: None,
            },
        ],
    );
    assert!(links_sent(&batch, 5).is_empty());
    let batch = commit(
        &mut c,
        vec![
            Op::Remove {
                parent: 2,
                child: 9,
            },
            Op::Release { id: 9 },
        ],
    );
    assert!(links_sent(&batch, 5).is_empty());
}

#[test]
fn a_page_put_between_links_its_view_instead() {
    use StyleValue::Number;
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    // A page with a view of the key goes in under the hero page: the
    // nearest page below is the one the hero goes back into.
    let mut ops = vec![Op::Create {
        id: 9,
        tag: Tag::Screen,
    }];
    ops.extend(view(
        10,
        9,
        &[("width", Number(30.0)), ("height", Number(30.0))],
    ));
    ops.extend([
        set(10, Prop::SharedElement(Some("photo".into()))),
        Op::Insert {
            parent: 2,
            child: 9,
            before: Some(5),
        },
    ]);
    let batch = commit(&mut c, ops);
    assert_eq!(links_sent(&batch, 5), vec![vec![HeroLink::new(6, 10)]]);
    // Gone again: back to the thumbnail.
    let batch = commit(
        &mut c,
        vec![
            Op::Remove {
                parent: 2,
                child: 9,
            },
            Op::Release { id: 10 },
            Op::Release { id: 9 },
        ],
    );
    assert_eq!(links_sent(&batch, 5), vec![vec![HeroLink::new(6, 4)]]);
}

#[test]
fn a_source_renamed_drops_the_link_and_named_back_restores_it() {
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    let batch = commit(
        &mut c,
        vec![set(4, Prop::SharedElement(Some("other".into())))],
    );
    assert_eq!(links_sent(&batch, 5), vec![vec![]]);
    let batch = commit(
        &mut c,
        vec![set(4, Prop::SharedElement(Some("photo".into())))],
    );
    assert_eq!(links_sent(&batch, 5), vec![vec![HeroLink::new(6, 4)]]);
    // Let go: no source.
    let batch = commit(&mut c, vec![set(4, Prop::SharedElement(None))]);
    assert_eq!(links_sent(&batch, 5), vec![vec![]]);
}

#[test]
fn a_source_released_drops_the_link() {
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    let batch = commit(
        &mut c,
        vec![
            Op::Remove {
                parent: 3,
                child: 4,
            },
            Op::Release { id: 4 },
        ],
    );
    assert_eq!(links_sent(&batch, 5), vec![vec![]]);
}

#[test]
fn a_hero_keyed_on_a_page_already_on_top_is_linked_when_it_comes() {
    use StyleValue::Number;
    let mut c = core();
    hero_scene(&mut c);
    // The page first, its photo later (an image that loads).
    let batch = commit(
        &mut c,
        vec![
            Op::Create {
                id: 5,
                tag: Tag::Screen,
            },
            set(
                5,
                Prop::Screen(ScreenProp::Animation(ScreenAnimation::Shared)),
            ),
            Op::Insert {
                parent: 2,
                child: 5,
                before: None,
            },
        ],
    );
    assert!(links_sent(&batch, 5).iter().all(Vec::is_empty));
    // Keyed before it is placed, as JSX makes views.
    let batch = commit(
        &mut c,
        vec![
            Op::Create {
                id: 6,
                tag: Tag::View,
            },
            style_op(6, &[("width", Number(200.0)), ("height", Number(200.0))]),
            set(6, Prop::SharedElement(Some("photo".into()))),
            Op::Insert {
                parent: 5,
                child: 6,
                before: None,
            },
        ],
    );
    assert_eq!(links_sent(&batch, 5), vec![vec![HeroLink::new(6, 4)]]);
    // Its hero let go: none.
    let batch = commit(
        &mut c,
        vec![
            Op::Remove {
                parent: 5,
                child: 6,
            },
            Op::Release { id: 6 },
        ],
    );
    assert_eq!(links_sent(&batch, 5), vec![vec![]]);
}

#[test]
fn a_source_in_another_scope_is_not_linked() {
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    let batch = commit(&mut c, vec![set(3, Prop::SharedScope(Some("a".into())))]);
    assert_eq!(links_sent(&batch, 5), vec![vec![]]);
    // The hero page names the same scope: linked again.
    let batch = commit(&mut c, vec![set(5, Prop::SharedScope(Some("a".into())))]);
    assert_eq!(links_sent(&batch, 5), vec![vec![HeroLink::new(6, 4)]]);
}

#[test]
fn reduced_motion_links_nothing() {
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    c.set_class_environment(crate::tailwind::ClassEnvironment {
        reduce_motion: true,
        ..Default::default()
    });
    let batch = c.commit().unwrap();
    assert_eq!(links_sent(&batch, 5), vec![vec![]]);
    c.set_class_environment(crate::tailwind::ClassEnvironment::default());
    let batch = c.commit().unwrap();
    assert_eq!(links_sent(&batch, 5), vec![vec![HeroLink::new(6, 4)]]);
}

#[test]
fn a_link_carries_the_sources_bounds_and_both_resize_modes() {
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    let batch = commit(
        &mut c,
        vec![
            set(4, Prop::SharedBounds(Some("photo".into()))),
            set(4, Prop::SharedResize(SharedResize::Clip)),
            set(6, Prop::SharedResize(SharedResize::Scale)),
        ],
    );
    let mut link = HeroLink::new(6, 4);
    link.bounds = true;
    link.source_resize = SharedResize::Clip;
    link.hero_resize = SharedResize::Scale;
    assert_eq!(links_sent(&batch, 5), vec![vec![link]]);
    // A resize mode changing alone sends them again.
    let batch = commit(
        &mut c,
        vec![set(6, Prop::SharedResize(SharedResize::Layout))],
    );
    link.hero_resize = SharedResize::Layout;
    assert_eq!(links_sent(&batch, 5), vec![vec![link]]);
}

#[test]
fn a_hero_inside_a_linked_hero_is_left_out_and_links_stack_by_size() {
    use StyleValue::Number;
    let mut c = core();
    hero_scene(&mut c);
    // Below: a title (100×20) inside the thumbnail, a badge (10×10).
    let mut ops = view(20, 4, &[("width", Number(30.0)), ("height", Number(5.0))]);
    ops.push(set(20, Prop::SharedElement(Some("title".into()))));
    ops.extend(view(
        21,
        3,
        &[("width", Number(10.0)), ("height", Number(10.0))],
    ));
    ops.push(set(21, Prop::SharedElement(Some("badge".into()))));
    commit(&mut c, ops);
    push_hero(&mut c, ScreenAnimation::Shared);
    // Above: the title inside the photo, the badge on its own.
    let mut ops = view(22, 6, &[("width", Number(100.0)), ("height", Number(20.0))]);
    ops.push(set(22, Prop::SharedElement(Some("title".into()))));
    ops.extend(view(
        23,
        5,
        &[("width", Number(50.0)), ("height", Number(50.0))],
    ));
    ops.push(set(23, Prop::SharedElement(Some("badge".into()))));
    let batch = commit(&mut c, ops);
    // The title moves inside the photo; the badge ends smaller than the
    // photo, so it goes under it.
    assert_eq!(
        links_sent(&batch, 5),
        vec![vec![HeroLink::new(23, 21), HeroLink::new(6, 4)]]
    );
}

#[test]
fn a_popped_page_the_platform_returned_moves_no_source_back() {
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    // The platform followed the back gesture, moved the photo into the
    // thumbnail itself, then dismissed the page.
    c.heroes_returned(5);
    let batch = pop_hero(&mut c);
    assert!(!flies_back(&batch), "{:?}", batch.items);
    assert!(c.shared.returned.is_empty());
    // Nothing is lifted or waits to settle for it either.
    assert!(c.shared.lifted.is_empty());
    assert!(!batch.items.iter().any(|m| matches!(
        m,
        MountItem::ViewStyle { id: 4, .. }
            | MountItem::LayoutAnimation(LayoutAnimation {
                update: Some(_),
                ..
            })
    )));
}

#[test]
fn a_page_the_app_pops_still_moves_its_source_back() {
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    let batch = pop_hero(&mut c);
    assert!(flies_back(&batch));
    assert_eq!(
        frames_of(&batch, 4),
        vec![rect(0.0, 44.0, 200.0, 200.0), rect(10.0, 64.0, 40.0, 40.0)]
    );
}

#[test]
fn the_mark_is_spent_by_the_pop_it_was_for() {
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    c.heroes_returned(5);
    // Taken out but kept (a page the app holds on to), then pushed again.
    let batch = commit(
        &mut c,
        vec![Op::Remove {
            parent: 2,
            child: 5,
        }],
    );
    assert!(!flies_back(&batch));
    assert!(c.shared.returned.is_empty());
    commit(
        &mut c,
        vec![Op::Insert {
            parent: 2,
            child: 5,
            before: None,
        }],
    );
    // The app pops it this time: the thumbnail comes back from the photo.
    let batch = pop_hero(&mut c);
    assert!(flies_back(&batch));
}

#[test]
fn a_mark_outlives_commits_that_keep_the_page() {
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    c.heroes_returned(5);
    // Another task commits before the app takes the page out.
    commit(&mut c, vec![set(4, Prop::SharedResize(SharedResize::Clip))]);
    let batch = pop_hero(&mut c);
    assert!(!flies_back(&batch));
}

#[test]
fn a_release_drops_the_mark() {
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    c.heroes_returned(5);
    // Released without a removal of its own.
    commit(&mut c, vec![Op::Release { id: 6 }, Op::Release { id: 5 }]);
    assert!(c.shared.returned.is_empty());
}

#[test]
fn a_mark_for_no_live_hero_page_is_ignored() {
    let mut c = core();
    hero_scene(&mut c);
    // Not a page, not a hero page, no view at all.
    c.heroes_returned(4);
    c.heroes_returned(3);
    c.heroes_returned(999);
    assert!(c.shared.returned.is_empty());
    push_hero(&mut c, ScreenAnimation::Shared);
    // R6: the app takes the page out while the platform still follows the
    // back gesture for it. The core does not know: it moves the source
    // back (the platform drops that), and the mark coming after the page
    // is gone is ignored.
    let batch = pop_hero(&mut c);
    assert!(flies_back(&batch));
    c.heroes_returned(5);
    assert!(c.shared.returned.is_empty());
    assert!(c.commit().is_none_or(|b| !flies_back(&b)));
}

#[test]
fn a_mark_before_the_app_pops_two_pages_together_moves_nothing() {
    let mut c = core();
    hero_scene(&mut c);
    push_hero(&mut c, ScreenAnimation::Shared);
    c.heroes_returned(5);
    // Back to an empty stack: the source goes too.
    let batch = commit(
        &mut c,
        vec![
            Op::Remove {
                parent: 2,
                child: 5,
            },
            Op::Remove {
                parent: 2,
                child: 3,
            },
            Op::Release { id: 6 },
            Op::Release { id: 5 },
            Op::Release { id: 4 },
            Op::Release { id: 3 },
        ],
    );
    assert!(!flies_back(&batch));
    assert!(c.shared.returned.is_empty());
}
