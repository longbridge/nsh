//! Shared elements in Rust components: the two ends in regions, one
//! released with what is in it as the other comes, pair as TSX's do
//! (`core/shared.rs`, `core/shared_layout.rs`).

use super::*;
use crate::{
    AccessibilityRole, LayoutTransition,
    element::{AnyElement, Component, Props, Root, Scope, Signal},
    geometry::rect,
    prelude::*,
};

const MOVE: Option<LayoutTransition> = Some(super::shared::DEFAULT_SHARED_TRANSITION);

/// A row of two 50-wide cells, the second one's content 20 lower (as
/// `shared_scene`): `closed` shows in the first while `open` is false,
/// `opened` in the second while it is true, each in a region of its own
/// (a card in a grid opening as its detail elsewhere). A press on the row
/// flips it.
fn two_cells(
    open: Signal<bool>,
    closed: fn() -> AnyElement,
    opened: fn() -> AnyElement,
) -> AnyElement {
    view()
        .flex_row()
        .h(px(100.0))
        .on_press(move |_: &()| open.update(|o| *o = !*o))
        .child(
            view()
                .w(px(50.0))
                .pt(px(10.0))
                .child(when(move || !open.get(), closed)),
        )
        .child(view().w(px(50.0)).pt(px(30.0)).child(when(open, opened)))
        .into_element()
}

/// A 20×20 card keyed `card` with `sharedBounds`, padded 2, holding a view
/// that fills it.
fn small_card() -> AnyElement {
    view()
        .w(px(20.0))
        .h(px(20.0))
        .p(px(2.0))
        .shared_bounds(Some("card".into()))
        .child(view().flex_1())
        .into_element()
}

/// The 40×40 card it opens as.
fn large_card() -> AnyElement {
    view()
        .w(px(40.0))
        .h(px(40.0))
        .shared_bounds(Some("card".into()))
        .into_element()
}

#[component]
fn OpeningCard() -> impl IntoElement {
    two_cells(signal(false), small_card, large_card)
}

/// [`OpeningCard`], the small card in a view of its own in the region.
#[component]
fn OpeningWrappedCard() -> impl IntoElement {
    two_cells(
        signal(false),
        || view().child(small_card()).into_element(),
        large_card,
    )
}

/// A 20×20 view keyed `photo` with `sharedElement`, holding a view that
/// fills it, opening as a 40×40 one.
#[component]
fn OpeningPhoto() -> impl IntoElement {
    two_cells(
        signal(false),
        || {
            view()
                .w(px(20.0))
                .h(px(20.0))
                .shared_element(Some("photo".into()))
                .child(view().flex_1())
                .into_element()
        },
        || {
            view()
                .w(px(40.0))
                .h(px(40.0))
                .shared_element(Some("photo".into()))
                .into_element()
        },
    )
}

/// A `sharedBounds` card holding a `sharedElement` photo, opening as a
/// larger card holding the photo and a caption over it.
#[component]
fn OpeningCardWithPhoto() -> impl IntoElement {
    two_cells(
        signal(false),
        || {
            view()
                .w(px(20.0))
                .h(px(20.0))
                .p(px(2.0))
                .shared_bounds(Some("card".into()))
                .child(view().flex_1().shared_element(Some("photo".into())))
                .into_element()
        },
        || {
            view()
                .w(px(40.0))
                .h(px(40.0))
                .p(px(4.0))
                .shared_bounds(Some("card".into()))
                .child(view().flex_1().shared_element(Some("photo".into())))
                .child(
                    view()
                        .absolute()
                        .left(px(0.0))
                        .bottom(px(0.0))
                        .w(px(10.0))
                        .h(px(4.0)),
                )
                .into_element()
        },
    )
}

/// The small card closing into nothing: no view comes with its key.
#[component]
fn ClosingCard() -> impl IntoElement {
    two_cells(signal(false), small_card, || view().into_element())
}

/// Places its `corner` slot styled and made a button: the fill goes in a
/// holder, and the button's role to the fill's one element.
#[derive(Default)]
struct Padded;

#[derive(Clone, PartialEq, Props)]
struct PaddedProps {
    corner: crate::element::Prop<Option<Slot>>,
}

impl Component for Padded {
    type Props = PaddedProps;
    type Event = NoEvent;

    fn view(props: PaddedProps, _: Scope<NoEvent>) -> impl IntoElement {
        view().child(
            props
                .corner
                .place(|c| c.p(px(0.0)).role(AccessibilityRole::Button)),
        )
    }
}

/// [`OpeningCard`], the small card filling a [`Padded`]'s corner with a
/// `when` of the app's, alone or before a 10×10 view (`beside`).
fn card_in_slot(beside: bool) -> AnyElement {
    let open = signal(false);
    let card = move || when(move || !open.get(), small_card).into_element();
    let fill = if beside {
        when(true, move || {
            vec![card(), view().w(px(10.0)).h(px(10.0)).into_element()]
        })
        .into_element()
    } else {
        card()
    };
    view()
        .flex_row()
        .h(px(100.0))
        .on_press(move |_: &()| open.update(|o| *o = !*o))
        .child(
            view()
                .w(px(50.0))
                .pt(px(10.0))
                .child(Padded::element(PaddedProps::default()).fill("corner", fill)),
        )
        .child(
            view()
                .w(px(50.0))
                .pt(px(30.0))
                .child(when(open, large_card)),
        )
        .into_element()
}

#[component]
fn OpeningCardInSlot() -> impl IntoElement {
    card_in_slot(false)
}

#[component]
fn OpeningCardBesideAViewInSlot() -> impl IntoElement {
    card_in_slot(true)
}

fn children(c: &Core<FakeEngine>, parent: NodeId) -> Vec<NodeId> {
    let key = c.key(parent).unwrap();
    c.nodes[key as usize]
        .children
        .iter()
        .map(|&k| c.nodes[k as usize].id)
        .collect()
}

/// The frames of view `id` in `batch`, each with the layout animation it
/// runs with.
fn frames_of(batch: &MountBatch, id: NodeId) -> Vec<(Bounds<Points>, Option<LayoutTransition>)> {
    let mut current = None;
    let mut out = Vec::new();
    for item in &batch.items {
        match item {
            MountItem::LayoutAnimation(a) => current = a.update,
            MountItem::Frame { id: v, frame } if *v == id => out.push((*frame, current)),
            _ => {}
        }
    }
    out
}

fn deleted(batch: &MountBatch, id: NodeId) -> bool {
    batch
        .items
        .iter()
        .any(|m| matches!(m, MountItem::Delete { id: d } if *d == id))
}

/// Mounts `C` and returns the core, the row (its host) and its cells.
fn mount<C: Component>() -> (Core<FakeEngine>, NodeId, Vec<NodeId>)
where
    C::Props: Default,
{
    let mut c = core();
    c.mount_root(&Root::of::<C>());
    let batch = c.commit().unwrap();
    let host = super::views::root_host(&batch);
    let cells = children(&c, host);
    (c, host, cells)
}

/// The old card (`card`) fades out moving onto the new bounds with its
/// content (`inner`) laid out at the size it moves to, and both stay until
/// the move settles.
fn assert_fades_with_its_content(batch: &MountBatch, card: NodeId, inner: NodeId) {
    let at = batch
        .items
        .iter()
        .position(|m| matches!(m, MountItem::Remove { id } if *id == card))
        .expect("the old card is taken out after its fade");
    let moved = batch.items[..at]
        .iter()
        .rposition(|m| matches!(m, MountItem::Frame { id, .. } if *id == inner))
        .expect("its content moves");
    // From its own 16×16 to its layout at 40×40.
    assert!(matches!(
        batch.items[moved],
        MountItem::Frame { frame, .. } if frame == rect(2.0, 2.0, 36.0, 36.0)
    ));
    let fade = batch.items[..moved]
        .iter()
        .rev()
        .find_map(|m| match m {
            MountItem::LayoutAnimation(a) => Some(*a),
            _ => None,
        })
        .unwrap();
    assert!(fade.update.is_some() && fade.delete.is_some());
    assert!(!deleted(batch, card) && !deleted(batch, inner));
}

#[test]
fn an_old_shared_bounds_view_in_a_region_fades_with_its_content() {
    let (mut c, host, cells) = mount::<OpeningCard>();
    let card = children(&c, cells[0])[0];
    let inner = children(&c, card)[0];
    c.component_event(host, EventKind::Press, &EventPayload::None);
    let batch = c.commit().unwrap();
    assert_fades_with_its_content(&batch, card, inner);
    // The new card starts where the old one showed, (0, 10) in the window.
    let new = children(&c, cells[1])[0];
    assert_eq!(
        frames_of(&batch, new),
        vec![
            (rect(-50.0, 10.0, 20.0, 20.0), None),
            (rect(0.0, 30.0, 40.0, 40.0), MOVE)
        ]
    );
}

#[test]
fn an_old_shared_bounds_view_in_a_view_of_a_region_fades_with_its_content() {
    let (mut c, host, cells) = mount::<OpeningWrappedCard>();
    let wrapper = children(&c, cells[0])[0];
    let card = children(&c, wrapper)[0];
    let inner = children(&c, card)[0];
    c.component_event(host, EventKind::Press, &EventPayload::None);
    let batch = c.commit().unwrap();
    assert_fades_with_its_content(&batch, card, inner);
    assert!(deleted(&batch, wrapper));
}

#[test]
fn a_shared_element_in_a_region_moves_from_where_the_old_one_showed() {
    let (mut c, host, cells) = mount::<OpeningPhoto>();
    let photo = children(&c, cells[0])[0];
    let inner = children(&c, photo)[0];
    c.component_event(host, EventKind::Press, &EventPayload::None);
    let batch = c.commit().unwrap();
    let new = children(&c, cells[1])[0];
    assert_eq!(
        frames_of(&batch, new),
        vec![
            (rect(-50.0, 10.0, 20.0, 20.0), None),
            (rect(0.0, 30.0, 40.0, 40.0), MOVE)
        ]
    );
    // Only `sharedBounds` keeps the old view while the new one moves.
    assert!(deleted(&batch, photo) && deleted(&batch, inner));
}

#[test]
fn a_shared_element_in_a_shared_bounds_view_of_a_region_moves_on_its_own() {
    let (mut c, host, cells) = mount::<OpeningCardWithPhoto>();
    let card = children(&c, cells[0])[0];
    let photo = children(&c, card)[0];
    c.component_event(host, EventKind::Press, &EventPayload::None);
    let batch = c.commit().unwrap();
    let new_card = children(&c, cells[1])[0];
    let new_photo = children(&c, new_card)[0];
    assert_eq!(
        frames_of(&batch, new_card),
        vec![
            (rect(-50.0, 10.0, 20.0, 20.0), None),
            (rect(0.0, 30.0, 40.0, 40.0), MOVE)
        ]
    );
    // It showed 2 in from the card, and starts there in the card as the
    // card starts.
    assert_eq!(
        frames_of(&batch, new_photo),
        vec![
            (rect(2.0, 2.0, 16.0, 16.0), None),
            (rect(4.0, 4.0, 32.0, 32.0), MOVE)
        ]
    );
    // The old card fades with the old photo in it.
    assert!(
        batch
            .items
            .iter()
            .any(|m| matches!(m, MountItem::Remove { id } if *id == card))
    );
    assert!(!deleted(&batch, card) && !deleted(&batch, photo));
}

/// A view in a card being released leaves a view no longer in the tree:
/// it was noted with the card, where it showed, and is not noted again
/// where it is in the card.
#[test]
fn a_shared_element_in_an_old_shared_bounds_view_of_a_region_is_noted_once() {
    let (mut c, host, _) = mount::<OpeningCardWithPhoto>();
    let noted = c.shared.noted_leaving;
    c.component_event(host, EventKind::Press, &EventPayload::None);
    c.commit().unwrap();
    // The card and its photo.
    assert_eq!(c.shared.noted_leaving - noted, 2);
}

/// The core's accessibility role of node `id`.
fn role(c: &Core<FakeEngine>, id: NodeId) -> AccessibilityRole {
    let key = c.key(id).unwrap();
    c.nodes[key as usize]
        .props
        .as_deref()
        .map_or(AccessibilityRole::None, |p| p.accessibility.role)
}

/// Whether `batch` sends view `id` its props.
fn props_sent(batch: &MountBatch, id: NodeId) -> bool {
    batch
        .items
        .iter()
        .any(|m| matches!(m, MountItem::ViewProps { id: v, .. } if *v == id))
}

/// The fill's one element is the card, in the node the component's view
/// wraps it in: the card fades with its content all the same, and the
/// holder goes with the fill, its slot's props with it (none sent to the
/// card on its way out).
#[test]
fn an_old_shared_bounds_view_filling_a_styled_slot_fades_with_its_content() {
    let (mut c, host, cells) = mount::<OpeningCardInSlot>();
    let padded = children(&c, cells[0])[0];
    let holder = children(&c, padded)[0];
    let card = children(&c, holder)[0];
    let inner = children(&c, card)[0];
    assert!(c.components.fill_holders.contains(&holder));
    assert_eq!(role(&c, card), AccessibilityRole::Button);
    c.component_event(host, EventKind::Press, &EventPayload::None);
    let batch = c.commit().unwrap();
    assert_fades_with_its_content(&batch, card, inner);
    assert!(deleted(&batch, holder));
    assert!(!c.components.fill_holders.contains(&holder));
    assert!(!c.components.slot_targets.contains_key(&holder));
    assert!(!props_sent(&batch, card));
}

/// The card leaves a holder that keeps a view: the slot's props go from
/// the holder to that view, its one element now, once the card is
/// released (none sent to the card, which fades with its content).
#[test]
fn a_styled_slot_gives_its_props_to_what_an_old_shared_bounds_view_leaves() {
    let (mut c, host, cells) = mount::<OpeningCardBesideAViewInSlot>();
    let padded = children(&c, cells[0])[0];
    let holder = children(&c, padded)[0];
    let [card, beside] = children(&c, holder)[..] else {
        panic!("the card and the view beside it");
    };
    let inner = children(&c, card)[0];
    // Two elements: the props stay on the holder.
    assert_eq!(role(&c, holder), AccessibilityRole::Button);
    assert_eq!(role(&c, beside), AccessibilityRole::None);
    c.component_event(host, EventKind::Press, &EventPayload::None);
    let batch = c.commit().unwrap();
    assert_fades_with_its_content(&batch, card, inner);
    assert_eq!(role(&c, beside), AccessibilityRole::Button);
    assert_eq!(role(&c, holder), AccessibilityRole::None);
    assert!(props_sent(&batch, beside) && !props_sent(&batch, card));
}

#[test]
fn an_old_shared_bounds_view_in_a_region_with_no_pair_goes_at_once() {
    let (mut c, host, cells) = mount::<ClosingCard>();
    let card = children(&c, cells[0])[0];
    let inner = children(&c, card)[0];
    let nodes = c.layout.node_count();
    c.component_event(host, EventKind::Press, &EventPayload::None);
    let batch = c.commit().unwrap();
    assert!(deleted(&batch, card) && deleted(&batch, inner));
    // Its layout's copy goes with the commit: the two views' nodes go, the
    // empty view in the second cell comes.
    assert_eq!(c.layout.node_count(), nodes - 2 + 1);
}

thread_local! {
    /// [`ReleasedRows`]: 0, no view carries a key; 1, a view beside the
    /// rows does; 2, each row does.
    static KEYED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// 100 rows (a view holding a text) in one `when`, shown and hidden by a
/// press, as [`KEYED`] says.
#[component]
fn ReleasedRows() -> impl IntoElement {
    let shown = signal(true);
    let keyed = KEYED.with(std::cell::Cell::get);
    view()
        .on_press(move |_: &()| shown.update(|s| *s = !*s))
        .child(
            view()
                .h(px(10.0))
                .shared_element((keyed == 1).then(|| "beside".into())),
        )
        .child(when(shown, move || {
            (0..100)
                .map(|i| {
                    view()
                        .h(px(20.0))
                        .p(px(2.0))
                        .shared_element((keyed == 2).then(|| format!("row-{i}").into()))
                        .child(view().flex_1().child(text("row")))
                })
                .collect::<Vec<_>>()
        }))
}

/// `cargo test --release -p nsh-core --lib bench_region_release -- --ignored --nocapture`:
/// a `when` of 100 rows hidden (the event and the commit that releases
/// them), with no key, a key beside them and a key on each row.
#[test]
#[ignore = "a benchmark; run it in release with --ignored --nocapture"]
fn bench_region_release() {
    use std::time::{Duration, Instant};
    println!("µs releasing 100 rows of a region: median (best) of 1000 | mount items");
    for (keyed, label) in [(0, "no key"), (1, "key beside"), (2, "keyed rows")] {
        KEYED.with(|k| k.set(keyed));
        let mut c = core();
        c.mount_root(&Root::of::<ReleasedRows>());
        let batch = c.commit().unwrap();
        let host = super::views::root_host(&batch);
        let mut times = Vec::new();
        let mut items = 0;
        for round in 0..1100 {
            let start = Instant::now();
            c.component_event(host, EventKind::Press, &EventPayload::None);
            let batch = c.commit();
            // The first 100 warm up.
            if round >= 100 {
                times.push(start.elapsed());
            }
            items = batch.map_or(0, |b| b.items.len());
            // Shown again for the next round.
            c.component_event(host, EventKind::Press, &EventPayload::None);
            c.commit();
        }
        times.sort();
        let us = |d: Duration| d.as_secs_f64() * 1e6;
        println!(
            "{label:<10} | {:>8.1} ({:>8.1}) | {items:>5}",
            us(times[times.len() / 2]),
            us(times[0])
        );
    }
    KEYED.with(|k| k.set(0));
}
