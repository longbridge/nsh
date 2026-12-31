//! What draws one item, then another ([`Renderer::render_into`], a table's
//! cells): its views are updated in place, unless the focus, a press or a
//! finger is in them.

use std::cell::RefCell;

use super::*;
use crate::{
    TouchEvent, TouchPhase, TouchPoint,
    element::{Renderer, Root, SignalEquals, input, signal_with},
    geometry::point,
    prelude::*,
    tailwind::state::FOCUSED,
};

thread_local! {
    static ITEM: Cell<Option<Signal<u32>>> = const { Cell::new(None) };
    /// How often its content was made.
    static DRAWN: Cell<u64> = const { Cell::new(0) };
    /// The items whose handlers ran.
    static HEARD: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

fn heard() -> Vec<u32> {
    HEARD.with(RefCell::take)
}

/// Shows an item: a button and what follows touches, beside a text field
/// for item 5.
#[component]
fn DrawnItem() -> impl IntoElement {
    let item = signal_with(12u32, SignalEquals::Never);
    ITEM.set(Some(item));
    let render = Renderer::new(|&item: &u32| {
        let hear = move || HEARD.with_borrow_mut(|heard| heard.push(item));
        view()
            .children((item == 5).then(|| input().test_id("field")))
            .child(view().test_id("button").on_press(hear))
            .child(
                view()
                    .test_id("touched")
                    .on_touch(move |_: &TouchEvent| hear()),
            )
    });
    view()
        .child(Renderer::render_into(view(), move || {
            let item = item.get();
            DRAWN.set(DRAWN.get() + 1);
            Some((
                render.clone(),
                "cell".into(),
                item.into(),
                item,
                DRAWN.get(),
            ))
        }))
        .child(view().test_id("outside").on_press(|| {}))
}

fn named(c: &Core<FakeEngine>, test_id: &str) -> NodeId {
    let is = |node: &Node| {
        (node.props.as_ref()).is_some_and(|props| props.test_id.as_deref() == Some(test_id))
    };
    (c.nodes.iter())
        .find(|(_, node)| is(node))
        .map(|(_, node)| node.id)
        .unwrap()
}

fn shown() -> Core<FakeEngine> {
    let mut c = core();
    c.mount_root(&Root::of::<DrawnItem>());
    c.commit().unwrap();
    heard();
    c
}

fn show(c: &mut Core<FakeEngine>, item: u32) {
    let shown = ITEM.get().unwrap();
    {
        let _entered = c.components.runtime.enter();
        shown.set(item);
    }
    // (Nothing to mount when the views only take other listeners.)
    c.commit();
}

fn press(c: &mut Core<FakeEngine>, id: NodeId, kinds: &[EventKind]) {
    for &kind in kinds {
        c.component_event(id, kind, &EventPayload::None);
    }
}

#[test]
fn another_item_takes_the_views_of_the_last_one() {
    let mut c = shown();
    let button = named(&c, "button");
    show(&mut c, 27);
    assert_eq!(named(&c, "button"), button);
    press(&mut c, button, &[EventKind::PressDown, EventKind::PressUp]);
    press(&mut c, button, &[EventKind::Press]);
    assert_eq!(heard(), [27]);
    // The focus and a press elsewhere.
    let outside = named(&c, "outside");
    c.set_states(outside, FOCUSED);
    press(&mut c, outside, &[EventKind::PressDown]);
    show(&mut c, 42);
    show(&mut c, 57);
    assert_eq!(named(&c, "button"), button);
}

#[test]
fn a_press_ends_with_the_item_it_began_on() {
    let mut c = shown();
    let pressed = named(&c, "button");
    // The platform is asked for what tells of a press in progress.
    let key = c.key(pressed).unwrap();
    assert!(c.nodes[key as usize].events.contains(EventKind::PressDown));
    assert!(c.nodes[key as usize].events.contains(EventKind::PressUp));
    press(&mut c, pressed, &[EventKind::PressDown]);
    show(&mut c, 27);
    assert_ne!(named(&c, "button"), pressed);
    press(&mut c, pressed, &[EventKind::PressUp, EventKind::Press]);
    assert_eq!(heard(), [0; 0]);
    // Over: the next item takes the views again.
    let now = named(&c, "button");
    show(&mut c, 42);
    assert_eq!(named(&c, "button"), now);
    press(&mut c, now, &[EventKind::Press]);
    assert_eq!(heard(), [42]);
}

/// An item shown and replaced, or drawn again, before the commit: the views
/// shown are still those of the one before.
#[test]
fn runs_before_the_commit_are_told_from_what_is_shown() {
    let write = |c: &mut Core<FakeEngine>, items: [u32; 2]| {
        let (shown, drawn) = (ITEM.get().unwrap(), DRAWN.get());
        for item in items {
            let _entered = c.components.runtime.enter();
            shown.set(item);
        }
        assert_eq!(DRAWN.get(), drawn + 2);
        c.commit();
    };
    let mut c = shown();
    let button = named(&c, "button");
    press(&mut c, button, &[EventKind::PressDown]);
    write(&mut c, [27, 27]);
    assert_ne!(named(&c, "button"), button);
    // Item 5 held a draft: not what is shown last, nor what comes.
    show(&mut c, 5);
    let field = named(&c, "field");
    c.input_changed(field, "draft", 1);
    let button = named(&c, "button");
    write(&mut c, [27, 42]);
    assert_ne!(named(&c, "button"), button);
    // Back where it was: nothing left.
    let button = named(&c, "button");
    press(&mut c, button, &[EventKind::PressDown]);
    write(&mut c, [27, 42]);
    assert_eq!(named(&c, "button"), button);
}

#[test]
fn the_focus_does_not_go_to_another_item() {
    // Told before the commit that shows the item, and in it.
    for committed in [true, false] {
        let mut c = shown();
        let button = named(&c, "button");
        c.set_states(button, FOCUSED);
        if committed {
            c.commit();
        }
        show(&mut c, 27);
        let now = named(&c, "button");
        assert_ne!(now, button);
        assert!(c.key(button).is_err());
        show(&mut c, 42);
        assert_eq!(named(&c, "button"), now);
    }
}

/// One finger on view `touched`.
fn touch(phase: TouchPhase, touched: NodeId) -> EventPayload {
    EventPayload::Touch(Box::new(TouchEvent {
        phase,
        timestamp: 0.0,
        modifiers: Default::default(),
        activated: None,
        points: vec![TouchPoint {
            id: 7,
            target: touched,
            path: match phase {
                TouchPhase::Start => vec![touched],
                _ => Vec::new(),
            },
            page: point(px(1.0), px(1.0)),
            location: point(px(1.0), px(1.0)),
            changed: true,
            pointer_type: crate::PointerType::Touch,
            pressure: 0.5,
            tilt_x: 0.0,
            tilt_y: 0.0,
            coalesced: Vec::new(),
            eraser: false,
            barrel: false,
        }],
    }))
}

#[test]
fn a_finger_moves_on_the_item_it_went_down_on() {
    let mut c = shown();
    let touched = named(&c, "touched");
    let touch = |phase| touch(phase, touched);
    c.component_event(ROOT_ID, EventKind::Touch, &touch(TouchPhase::Start));
    assert_eq!(heard(), [12]);
    show(&mut c, 27);
    assert_ne!(named(&c, "touched"), touched);
    c.component_event(ROOT_ID, EventKind::Touch, &touch(TouchPhase::Move));
    c.component_event(ROOT_ID, EventKind::Touch, &touch(TouchPhase::End));
    assert_eq!(heard(), [0; 0]);
    let now = named(&c, "touched");
    show(&mut c, 42);
    assert_eq!(named(&c, "touched"), now);
}

thread_local! {
    /// What [`DrawnKind`] draws for an item.
    static KIND: Cell<fn(u32) -> AnyElement> = const { Cell::new(|_| view().into_element()) };
}

#[component]
fn DrawnKind() -> impl IntoElement {
    let item = signal_with(12u32, SignalEquals::Never);
    ITEM.set(Some(item));
    let render = Renderer::new(|&item: &u32| KIND.get()(item));
    Renderer::render_into(view(), move || {
        let item = item.get();
        DRAWN.set(DRAWN.get() + 1);
        Some((
            render.clone(),
            "cell".into(),
            item.into(),
            item,
            DRAWN.get(),
        ))
    })
}

fn drawn(kind: fn(u32) -> AnyElement) -> Core<FakeEngine> {
    KIND.set(kind);
    let mut c = core();
    c.mount_root(&Root::of::<DrawnKind>());
    c.commit().unwrap();
    c
}

/// Whether `kind`'s view `held` stays for the next item, untouched and after
/// `hold` gave it something of its item's.
fn taken_over(
    kind: fn(u32) -> AnyElement,
    hold: impl FnOnce(&mut Core<FakeEngine>, NodeId),
) -> [bool; 2] {
    let mut c = drawn(kind);
    let stays = |c: &mut Core<FakeEngine>, item| {
        let before = named(c, "held");
        show(c, item);
        named(c, "held") == before
    };
    let untouched = stays(&mut c, 27);
    let id = named(&c, "held");
    hold(&mut c, id);
    // Drawn again for its own item, it keeps what it holds.
    assert!(stays(&mut c, 27));
    let held = stays(&mut c, 42);
    // Nothing is left of it: the views go on from item to item.
    assert!(stays(&mut c, 57));
    [untouched, held]
}

#[test]
fn only_views_that_hold_something_are_made_anew() {
    let input_cell = |_| input().test_id("held").into_element();
    assert_eq!(
        taken_over(input_cell, |c, id| drop(c.input_changed(id, "draft", 1))),
        [true, false]
    );
    assert_eq!(
        taken_over(input_cell, |c, id| c.input_composing(id, Some("ni"))),
        [true, false]
    );
    let selectable = |_| text("AAPL").select_text().test_id("held").into_element();
    assert_eq!(
        taken_over(selectable, |c, id| c.set_kept(&[id])),
        [true, false]
    );
    let scrolled = |_| scroll().test_id("held").into_element();
    assert_eq!(
        taken_over(scrolled, |c, id| {
            c.set_scroll_offset(id, point(px(0.0), px(8.0)), 0);
        }),
        [true, false]
    );
    // A listener or a transition alone holds nothing.
    let pressed = |_| {
        let button = view().test_id("held").transition_colors();
        button.on_press(|| {}).on_long_press(|| {}).into_element()
    };
    assert_eq!(
        taken_over(pressed, |c, id| press(c, id, &[EventKind::PressDown])),
        [true, false]
    );
}

#[test]
fn a_native_component_is_taken_over_until_it_has_more_than_its_props() {
    let reported = |c: &mut Core<FakeEngine>, id| press(c, id, &[EventKind::NativeEvent]);
    let chart = |item| {
        let row = serde_json::json!(item);
        native("chart")
            .prop("row", row)
            .test_id("held")
            .into_element()
    };
    assert_eq!(taken_over(chart, reported), [true, false]);
    let told = |c: &mut Core<FakeEngine>, id| {
        let command = Command::Native {
            name: "zoomTo".into(),
            args: serde_json::json!(2),
        };
        c.apply(Op::Command { id, command }).unwrap();
    };
    assert_eq!(taken_over(chart, told), [true, false]);
    let gpu = |_| gpu_view().test_id("held").into_element();
    assert_eq!(taken_over(gpu, reported), [true, false]);
    let clip = |item| {
        let url = format!("https://example.com/{item}.mp4");
        crate::element::video(url).test_id("held").into_element()
    };
    let sought = |c: &mut Core<FakeEngine>, id| {
        let command = Command::Seek(3.0);
        c.apply(Op::Command { id, command }).unwrap();
    };
    assert_eq!(taken_over(clip, sought), [true, false]);
    let page = |item| {
        let url = format!("https://example.com/{item}");
        web_view(url).test_id("held").into_element()
    };
    let focused = |c: &mut Core<FakeEngine>, id| c.set_states(id, FOCUSED);
    assert_eq!(taken_over(page, focused), [true, false]);
}

#[test]
fn a_pan_ends_with_the_item_it_began_on() {
    // Only its end is listened to: the core asks for its start.
    let panned = |_| {
        let end = |_: &crate::element::PanEvent| {};
        view().test_id("held").on_pan_end(end).into_element()
    };
    let c = drawn(panned);
    let key = c.key(named(&c, "held")).unwrap();
    assert!(c.nodes[key as usize].events.contains(EventKind::PanStart));
    let start = |c: &mut Core<FakeEngine>, id| press(c, id, &[EventKind::PanStart]);
    assert_eq!(taken_over(panned, start), [true, false]);
    let over =
        |c: &mut Core<FakeEngine>, id| press(c, id, &[EventKind::PanStart, EventKind::PanEnd]);
    assert_eq!(taken_over(panned, over), [true, true]);
}

#[test]
fn an_unedited_input_shows_the_text_of_the_next_item() {
    let mut c = drawn(|item| {
        let field = input().test_id("held");
        match item {
            29 => field.value("own".to_owned()).into_element(),
            42 => field.into_element(),
            _ => field.default_value(format!("row {item}")).into_element(),
        }
    });
    for (item, value) in [
        (12, "row 12"),
        (27, "row 27"),
        (42, ""),
        (57, "row 57"),
        (29, "own"),
        (31, "row 31"),
        (29, "own"),
        (42, ""),
    ] {
        show(&mut c, item);
        let key = c.key(named(&c, "held")).unwrap();
        let input = c.nodes[key as usize].input.as_ref().unwrap();
        assert_eq!(input.value, value, "item {item}");
    }
}

/// Another item's look shows at once, the same item's new one eases.
#[test]
fn a_transition_does_not_run_from_one_item_to_another() {
    thread_local! {
        static RED: Cell<bool> = const { Cell::new(false) };
    }
    let mut c = drawn(|item| {
        let color = match item % 2 == 1 || RED.get() {
            true => rgb(0xff0000),
            false => rgb(0x00ff00),
        };
        view()
            .test_id("held")
            .transition_colors()
            .bg(color)
            .text_color(color)
            .child(text("AAPL").test_id("name"))
            .into_element()
    });
    let changes = |c: &mut Core<FakeEngine>, item| {
        let ids = [named(c, "held"), named(c, "name")];
        let write = |c: &mut Core<FakeEngine>| {
            let _entered = c.components.runtime.enter();
            ITEM.get().unwrap().set(item);
        };
        write(c);
        let batch = c.commit().map(|b| b.items).unwrap_or_default();
        assert_eq!(ids, [named(c, "held"), named(c, "name")]);
        ids.map(|of| {
            (batch.iter())
                .filter_map(|m| match m {
                    MountItem::ViewStyle { id, style } if *id == of => {
                        // It keeps one either way.
                        let transition = style.transition.unwrap();
                        Some(if transition.run_ms() + transition.delay > 0.0 {
                            "eases"
                        } else {
                            "still"
                        })
                    }
                    MountItem::Text { id, .. } if *id == of => Some("text"),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(changes(&mut c, 27), [vec!["still"], vec!["still", "text"]]);
    // The same look: nothing goes out for it.
    assert_eq!(changes(&mut c, 29), [vec![""; 0], vec![]]);
    // The platform has the text's style without its time already.
    assert_eq!(changes(&mut c, 30), [vec!["still"], vec!["text"]]);
    // The item itself changes: a transition runs, the text's too, which gets
    // its whole style once.
    RED.set(true);
    assert_eq!(changes(&mut c, 30), [vec!["eases"], vec!["eases", "text"]]);
    RED.set(false);
    assert_eq!(changes(&mut c, 30), [vec!["eases"], vec!["text"]]);
    assert_eq!(changes(&mut c, 31), [vec!["still"], vec!["still", "text"]]);
}

#[test]
fn a_long_press_is_of_the_item_it_began_on() {
    let pressed = |_| view().test_id("held").on_long_press(|| {}).into_element();
    // It takes no taps from the row.
    let c = drawn(pressed);
    let key = c.key(named(&c, "held")).unwrap();
    assert!(!crate::input::has_tap(c.nodes[key as usize].events));
    let down = |c: &mut Core<FakeEngine>, id| c.set_states(id, crate::tailwind::state::PRESSED);
    assert_eq!(taken_over(pressed, down), [true, false]);
    let lifted = |c: &mut Core<FakeEngine>, id| {
        down(c, id);
        c.set_states(id, 0);
    };
    assert_eq!(taken_over(pressed, lifted), [true, true]);
}

/// A view outside the items eases in the commit that shows another one.
#[test]
fn a_text_outside_the_items_keeps_its_transition() {
    thread_local! {
        static ALERT: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
    }
    #[component]
    fn Labelled() -> impl IntoElement {
        let alert = signal(false);
        ALERT.set(Some(alert));
        view().child(DrawnKind::element(())).child(
            text("status")
                .test_id("label")
                .transition_colors()
                .text_color(move || match alert.get() {
                    true => rgb(0xff0000),
                    false => rgb(0x00ff00),
                }),
        )
    }
    KIND.set(|_| view().test_id("held").into_element());
    let mut c = core();
    c.mount_root(&Root::of::<Labelled>());
    c.commit().unwrap();
    let label = named(&c, "label");
    {
        let _entered = c.components.runtime.enter();
        ALERT.get().unwrap().set(true);
        ITEM.get().unwrap().set(27);
    }
    let batch = c.commit().unwrap();
    let of_label: Vec<_> = (batch.items.iter())
        .filter(|m| {
            matches!(m, MountItem::ViewStyle { id, .. } | MountItem::Text { id, .. } if *id == label)
        })
        .collect();
    assert!(matches!(of_label[..], [MountItem::Text { .. }]));
}
