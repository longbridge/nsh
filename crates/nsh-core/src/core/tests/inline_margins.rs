//! Margins of the views in a line of text: the line keeps a view's margin
//! box, which the view is placed in and shrinks to fit with.

use super::*;
use crate::{Prop, element::Registry, prelude::*};

pub(super) const TEXT: NodeId = 2;
pub(super) const VIEW: NodeId = 10;
pub(super) const LABEL: NodeId = 11;

pub(super) fn insert(parent: NodeId, child: NodeId) -> Op {
    Op::Insert {
        parent,
        child,
        before: None,
    }
}

pub(super) fn create(id: NodeId, tag: Tag, class: &str) -> [Op; 2] {
    [Op::Create { id, tag }, class_op(id, class)]
}

pub(super) fn raw(id: NodeId, text: &str) -> Op {
    Op::CreateText {
        id,
        text: text.into(),
    }
}

/// `<View class={around}><Text class={text}>{before}{view}{after}</Text></View>`,
/// the view holding `label` in a text of its own, or nothing where it is
/// empty. Characters are 5.5 wide and lines 12 tall (10 point text).
pub(super) fn paragraph<M: TextEngine + 'static>(
    engine: M,
    around: &str,
    text: &str,
    before: &str,
    view: &str,
    label: &str,
) -> (Core<M>, MountBatch) {
    paragraph_in(320.0, engine, around, text, before, view, label)
}

/// [`paragraph`] in a window `window` wide.
pub(super) fn paragraph_in<M: TextEngine + 'static>(
    window: f32,
    engine: M,
    around: &str,
    text: &str,
    before: &str,
    view: &str,
    label: &str,
) -> (Core<M>, MountBatch) {
    let mut c = Core::new(engine, size_pt(window, 480.0));
    c.set_tokens(crate::element::tokens::sample());
    let mut ops = Vec::new();
    ops.extend(create(1000, Tag::View, around));
    ops.extend(create(TEXT, Tag::Text, &format!("text-[10px] {text}")));
    ops.extend([raw(3, before), insert(TEXT, 3)]);
    ops.extend(create(VIEW, Tag::View, view));
    if !label.is_empty() {
        ops.extend(create(LABEL, Tag::Text, "text-[10px]"));
        ops.extend([raw(12, label), insert(LABEL, 12), insert(VIEW, LABEL)]);
    }
    ops.extend([
        insert(TEXT, VIEW),
        insert(1000, TEXT),
        insert(ROOT_ID, 1000),
    ]);
    apply(&mut c, ops);
    let batch = settled(&mut c);
    (c, batch)
}

pub(super) fn settled<M: TextEngine + 'static>(c: &mut Core<M>) -> MountBatch {
    let mut batch = c.commit().expect("something changed");
    while let Some(next) = c.commit() {
        batch.items.extend(next.items);
    }
    batch
}

pub(super) fn frame(batch: &MountBatch, id: NodeId) -> (f32, f32, f32, f32) {
    let f = batch
        .items
        .iter()
        .rev()
        .find_map(|i| match i {
            MountItem::Frame { id: at, frame, .. } if *at == id => Some(*frame),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no frame of {id}: {:?}", batch.items));
    (f.origin.x.0, f.origin.y.0, f.size.width.0, f.size.height.0)
}

/// What the line keeps for the view.
fn kept(batch: &MountBatch) -> (f32, f32) {
    let a = batch
        .items
        .iter()
        .rev()
        .find_map(|i| match i {
            MountItem::Text { id: TEXT, text, .. } => Some(text.attachments[0]),
            _ => None,
        })
        .expect("the text is sent");
    (a.width.0, a.height.0)
}

/// #8874: the margins of a view in a text sized by its content widen the
/// text, and take nothing from the view.
#[test]
fn horizontal_margins_widen_the_text_and_not_narrow_the_view() {
    let view = |margin: &str| {
        let (_, batch) = paragraph(
            crate::ApproxTextEngine,
            "items-start",
            "",
            "ab",
            &format!("flex-row max-w-[240px] {margin}"),
            "hello world",
        );
        (
            frame(&batch, TEXT).2,
            frame(&batch, VIEW),
            frame(&batch, LABEL).2,
            kept(&batch),
        )
    };
    let (text, plain, label, box_) = view("");
    assert_eq!(box_, (plain.2, plain.3));
    let (x, y, width, height) = plain;
    for (margin, left, right) in [
        ("mx-2", 8.0, 8.0),
        ("ml-2", 8.0, 0.0),
        ("mr-3", 0.0, 12.0),
        ("-ml-1", -4.0, 0.0),
        ("mx-auto", 0.0, 0.0),
    ] {
        assert_eq!(
            view(margin),
            (
                text + left + right,
                (x + left, y, width, height),
                label,
                (width + left + right, height)
            ),
            "{margin}"
        );
    }
}

/// Margins between device pixels are kept, placed and taken from the width
/// the view has as the same whole pixels: it loses no part of one.
#[test]
fn margins_between_pixels_do_not_narrow_the_view() {
    for margin in ["mx-[4.2px]", "mx-[4.3px]", "ml-[0.4px] mr-[7.7px]"] {
        let label = |margin: &str| {
            let (_, batch) = paragraph(
                crate::ApproxTextEngine,
                "items-start",
                "",
                "ab",
                margin,
                "hello world",
            );
            frame(&batch, LABEL).2
        };
        assert_eq!(label(margin), label(""), "{margin}");
    }
}

/// A view with more content than the line has room for wraps it beside its
/// margins, on a line of its own after the text before it.
#[test]
fn a_view_wraps_its_content_beside_its_margins() {
    let (_, batch) = paragraph(
        crate::ApproxTextEngine,
        "",
        "w-[200px]",
        "some words",
        "ml-2 mr-3 my-1",
        &"xxx ".repeat(20),
    );
    let (x, y, width, height) = frame(&batch, VIEW);
    assert_eq!((x, width), (8.0, 180.0));
    // The line before it, then its margin.
    assert_eq!(y, 12.0 + 4.0);
    assert!(height > 12.0, "wrapped: {height}");
    assert_eq!(kept(&batch), (200.0, height + 8.0));
    assert_eq!(frame(&batch, TEXT).3, 12.0 + height + 8.0);
}

/// Vertical margins make the line taller: a box stands on it by its bottom
/// margin, a view with text by the baseline of that text.
#[test]
fn vertical_margins_make_the_line_taller() {
    let at = |view: &str, label: &str| {
        let (_, batch) = paragraph(crate::ApproxTextEngine, "", "", "ab", view, label);
        (frame(&batch, VIEW), kept(&batch), frame(&batch, TEXT).3)
    };
    // Natural lines have an ascent of 12 and no descent.
    assert_eq!(
        at("w-5 h-5 mt-1 mb-2", ""),
        ((11.0, 4.0, 20.0, 20.0), (20.0, 32.0), 32.0)
    );
    let (plain, _, line) = at("", "hi");
    assert_eq!((plain.1, line), (0.0, 12.0));
    // Raised by nothing: its text stays on the line's baseline, and its
    // margins reach past the line above and below.
    let (view, kept, line) = at("mt-1 mb-2", "hi");
    assert_eq!((view.1, view.3), (4.0, plain.3));
    assert_eq!((kept.1, line), (plain.3 + 12.0, 24.0));
}

/// From right to left `ms-*` is the margin on the right.
#[test]
fn logical_margins_follow_the_direction() {
    let at = |direction: &str, margin: &str| {
        let (mut c, mut batch) = paragraph(
            FakeEngine::default(),
            "",
            "",
            "ab",
            &format!("w-5 h-3 {margin}"),
            "",
        );
        if direction == "rtl" {
            let rtl = [("direction", StyleValue::Str("rtl"))];
            apply(&mut c, vec![style_op(1000, &rtl)]);
            batch.items.extend(settled(&mut c).items);
        }
        (frame(&batch, VIEW).0, kept(&batch).0)
    };
    let (ltr, _) = at("ltr", "");
    let (rtl, _) = at("rtl", "");
    assert_eq!(at("ltr", "ms-2 me-4"), (ltr + 8.0, 44.0));
    assert_eq!(at("rtl", "ms-2 me-4"), (rtl + 16.0, 44.0));
    assert_eq!(at("rtl", "ml-2 mr-4"), (rtl + 8.0, 44.0));
}

/// A margin that moves from one side to the other leaves the text as it is
/// and moves the view.
#[test]
fn a_margin_that_changes_sides_moves_the_view() {
    let (mut c, batch) = paragraph(
        crate::ApproxTextEngine,
        "",
        "",
        "ab",
        "w-5 h-5 ml-2 mt-1",
        "",
    );
    assert_eq!(frame(&batch, VIEW), (19.0, 4.0, 20.0, 20.0));
    for (class, x, y) in [
        ("w-5 h-5 mr-2 mt-1", 11.0, 4.0),
        ("w-5 h-5 mr-2 mb-1", 11.0, 0.0),
        ("w-5 h-5 ml-2 mb-1", 19.0, 0.0),
        ("w-5 h-5", 11.0, 0.0),
    ] {
        apply(&mut c, vec![class_op(VIEW, class)]);
        let batch = settled(&mut c);
        assert_eq!(frame(&batch, VIEW), (x, y, 20.0, 20.0), "{class}");
    }
}

/// Margins a view gets later widen the text sized by it, as if it had them
/// from the start, and taken off it is as it was.
#[test]
fn margins_that_change_widen_the_text_too() {
    let view = "flex-row max-w-[240px]";
    for before in ["", "ab"] {
        let shown = |margin: &str| {
            paragraph(
                crate::ApproxTextEngine,
                "items-start",
                "",
                before,
                &format!("{view} {margin}"),
                "hello world",
            )
        };
        let frames = |batch: &MountBatch| [TEXT, VIEW, LABEL].map(|id| frame(batch, id));
        let (mut c, mut sent) = shown("");
        for margin in ["mx-2", "ml-3 mr-1", "mx-6", "ml-1", ""] {
            apply(&mut c, vec![class_op(VIEW, &format!("{view} {margin}"))]);
            // Frames that stay are not sent again.
            sent.items.extend(settled(&mut c).items);
            assert_eq!(
                frames(&sent),
                frames(&shown(margin).1),
                "{before:?} {margin:?}"
            );
        }
    }
}

/// Percentages are of the text's width, also as it changes.
#[test]
fn percentage_margins_are_of_the_texts_width() {
    let (mut c, batch) = paragraph(
        crate::ApproxTextEngine,
        "",
        "w-[200px]",
        "ab",
        "w-5 h-3 ml-[10%] mr-[5%]",
        "",
    );
    assert_eq!((frame(&batch, VIEW).0, kept(&batch).0), (31.0, 50.0));
    apply(&mut c, vec![class_op(TEXT, "text-[10px] w-[100px]")]);
    let batch = settled(&mut c);
    assert_eq!((frame(&batch, VIEW).0, kept(&batch).0), (21.0, 35.0));
    // Swapped, the text stays as it is.
    apply(&mut c, vec![class_op(VIEW, "w-5 h-3 ml-[5%] mr-[10%]")]);
    assert_eq!(frame(&settled(&mut c), VIEW).0, 16.0);
}

/// `display: none` leaves its margins out too.
#[test]
fn a_view_out_of_the_layout_keeps_no_margins() {
    let (mut c, batch) = paragraph(
        crate::ApproxTextEngine,
        "items-start",
        "",
        "ab",
        "w-5 h-5 m-2",
        "",
    );
    assert_eq!(kept(&batch), (36.0, 36.0));
    apply(&mut c, vec![class_op(VIEW, "w-5 h-5 m-2 hidden")]);
    assert_eq!(kept(&settled(&mut c)), (0.0, 0.0));
    apply(&mut c, vec![class_op(VIEW, "w-5 h-5 m-2")]);
    let batch = settled(&mut c);
    assert_eq!(kept(&batch), (36.0, 36.0));
    assert_eq!(frame(&batch, VIEW), (19.0, 8.0, 20.0, 20.0));
}

/// In a terminal margins are whole Cells.
#[test]
fn margins_are_cells_in_a_terminal() {
    let mut c = core();
    c.set_environment(crate::element::Environment {
        cell: Some(size_pt(8.0, 16.0)),
        ..Default::default()
    });
    let mut ops = Vec::new();
    ops.extend(create(TEXT, Tag::Text, ""));
    ops.extend([raw(3, "ab"), insert(TEXT, 3)]);
    ops.extend(create(VIEW, Tag::View, "ml-2 mr-6"));
    ops.extend(create(LABEL, Tag::Text, ""));
    ops.extend([
        raw(12, "xy"),
        insert(LABEL, 12),
        insert(VIEW, LABEL),
        insert(TEXT, VIEW),
        insert(ROOT_ID, TEXT),
    ]);
    apply(&mut c, ops);
    let batch = settled(&mut c);
    // One Cell, its two characters, then two.
    assert_eq!(kept(&batch).0, 40.0);
    let (x, _, width, _) = frame(&batch, VIEW);
    assert_eq!((x, width), (24.0, 16.0));
}

/// Its own box only holds the one with the margins, which is laid out in
/// its place.
#[component]
fn HeldBadge() -> impl IntoElement {
    view().child(
        view()
            .w(px(30.0))
            .h(px(20.0))
            .ml(px(8.0))
            .mr(px(4.0))
            .mt(px(2.0)),
    )
}

#[component]
fn Badge() -> impl IntoElement {
    view()
        .w(px(30.0))
        .h(px(20.0))
        .ml(px(8.0))
        .mr(px(4.0))
        .mt(px(2.0))
}

#[component]
fn FractionalBadge() -> impl IntoElement {
    let label = text("hello world").text_size(px(10.0));
    view().child(view().ml(px(4.2)).mr(px(4.2)).child(label))
}

#[component]
fn HiddenBadge() -> impl IntoElement {
    view().child(view().w(px(30.0)).h(px(20.0)).ml(px(8.0)).hidden())
}

/// The margins of what a component draws count once, whichever box the
/// layout gives them to.
#[test]
fn a_components_margins_count_once() {
    fn of<C: crate::element::Component>(
        around: &str,
    ) -> (Core<crate::ApproxTextEngine>, MountBatch) {
        let mut c = Core::new(crate::ApproxTextEngine, size_pt(320.0, 480.0));
        c.set_tokens(crate::element::tokens::sample());
        let mut registry = Registry::new();
        registry.register::<C>();
        c.set_components(registry);
        let mut ops = Vec::new();
        ops.extend(create(1000, Tag::View, around));
        ops.extend(create(TEXT, Tag::Text, "text-[10px]"));
        // Rust's nodes have the odd ids.
        ops.extend([raw(4, "ab"), insert(TEXT, 4)]);
        ops.push(Op::Create {
            id: VIEW,
            tag: Tag::View,
        });
        ops.push(Op::SetProp {
            id: VIEW,
            prop: Prop::Component(std::any::type_name::<C>().into()),
        });
        ops.extend([
            insert(TEXT, VIEW),
            insert(1000, TEXT),
            insert(ROOT_ID, 1000),
        ]);
        apply(&mut c, ops);
        let batch = settled(&mut c);
        (c, batch)
    }
    for around in ["", "items-start"] {
        for (_, batch) in [of::<Badge>(around), of::<HeldBadge>(around)] {
            assert_eq!(kept(&batch), (42.0, 22.0), "{around:?}");
            assert_eq!(frame(&batch, VIEW), (19.0, 2.0, 30.0, 20.0), "{around:?}");
        }
        // The same as with the box in the text itself.
        let (_, batch) = of::<FractionalBadge>(around);
        let (_, plain) = paragraph(
            crate::ApproxTextEngine,
            around,
            "",
            "ab",
            "mx-[4.2px]",
            "hello world",
        );
        assert_eq!(kept(&batch), kept(&plain), "{around:?}");
        assert_eq!(frame(&batch, VIEW), frame(&plain, VIEW), "{around:?}");
        let (_, batch) = of::<HiddenBadge>(around);
        assert_eq!(kept(&batch), (0.0, 0.0), "{around:?}");
    }
}

/// Negative vertical margins take room from the line, not the view's text
/// from the baseline.
#[test]
fn negative_vertical_margins_keep_the_text_on_the_baseline() {
    // The label is as tall as the line, whose ascent is 12: on its baseline
    // the view is at the top, or a top margin below it.
    for (view, top) in [
        ("", 0.0),
        ("-mb-2", 0.0),
        ("-mt-5", 0.0),
        ("-mt-4 -mb-1", 0.0),
        ("-my-1", 0.0),
        ("mt-2 -mb-3", 8.0),
    ] {
        let (_, batch) = paragraph(crate::ApproxTextEngine, "", "", "ab", view, "hi");
        assert_eq!(frame(&batch, VIEW).1, top, "{view}");
    }
}

/// A view that wraps beside margins between pixels fills its line, and no
/// pixel more.
#[test]
fn a_view_that_wraps_beside_margins_between_pixels_fits_the_line() {
    for margin in ["mx-[4.3px]", "mx-[5%]", "ml-[0.5px] mr-[0.4px]"] {
        let (_, batch) = paragraph(
            crate::ApproxTextEngine,
            "",
            "w-[203px]",
            "ab",
            margin,
            &"xxx ".repeat(20),
        );
        assert_eq!(kept(&batch).0, 203.0, "{margin}");
    }
}
