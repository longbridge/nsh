//! A flex container whose main size comes from its content and is marked
//! with `Prop::IntrinsicFlexFraction`: its items flex by the largest
//! fraction any of them needs (CSS Flexbox §9.9.1), so equal shares are each
//! as wide as the widest item; unmarked, the items' contributions add up.

use StyleValue::{Number, Str};

use super::*;

type Styles<'a> = &'a [(&'a str, StyleValue<'a>)];

/// An item that shares its row equally and can narrow below its content.
const SHARE: Styles<'static> = &[("flex", Number(1.0)), ("minWidth", Number(0.0))];

/// The container (3) in a parent (2) styled `parent`, holding items (10,
/// 11, …) styled as given, each holding a box (20, 21, …) of the size
/// given: the container's frame and its items' frames after one commit.
fn lay(
    marked: bool,
    parent: Styles<'_>,
    container: Styles<'_>,
    items: &[(Styles<'_>, f32, f32)],
) -> (Bounds<Points>, Vec<Bounds<Points>>) {
    let mut c = core();
    let mut ops = vec![
        Op::Create {
            id: 2,
            tag: Tag::View,
        },
        style_op(2, parent),
        Op::Create {
            id: 3,
            tag: Tag::View,
        },
        style_op(3, container),
    ];
    if marked {
        ops.push(Op::SetProp {
            id: 3,
            prop: Prop::IntrinsicFlexFraction(true),
        });
    }
    for (i, &(style, width, height)) in items.iter().enumerate() {
        let (item, content) = (10 + i as NodeId, 20 + i as NodeId);
        ops.extend([
            Op::Create {
                id: item,
                tag: Tag::View,
            },
            style_op(item, style),
            Op::Create {
                id: content,
                tag: Tag::View,
            },
            style_op(
                content,
                &[("width", Number(width)), ("height", Number(height))],
            ),
            Op::Insert {
                parent: item,
                child: content,
                before: None,
            },
            Op::Insert {
                parent: 3,
                child: item,
                before: None,
            },
        ]);
    }
    for (parent, child) in [(2, 3), (ROOT_ID, 2)] {
        ops.push(Op::Insert {
            parent,
            child,
            before: None,
        });
    }
    apply(&mut c, ops);
    let batch = c.commit().unwrap();
    let frame = |id| frame_of(&batch, id).unwrap_or_default();
    let items = (0..items.len()).map(|i| frame(10 + i as NodeId)).collect();
    (frame(3), items)
}

/// A row in a column that does not stretch it: its width is its content's.
const FITS: Styles<'static> = &[("alignItems", Str("flex-start"))];
const ROW: Styles<'static> = &[("flexDirection", Str("row"))];

/// Each frame's `(x, width)`.
fn spans(frames: &[Bounds<Points>]) -> Vec<(f32, f32)> {
    frames
        .iter()
        .map(|f| (f.origin.x.0, f.size.width.0))
        .collect()
}

fn row(marked: bool, container: Styles<'_>, items: &[(Styles<'_>, f32)]) -> (f32, Vec<(f32, f32)>) {
    let items: Vec<_> = items.iter().map(|&(s, w)| (s, w, 10.0)).collect();
    let (frame, items) = lay(marked, FITS, container, &items);
    (frame.size.width.0, spans(&items))
}

#[test]
fn equal_shares_are_each_as_wide_as_the_widest_item() {
    let items = [(SHARE, 10.0), (SHARE, 30.0), (SHARE, 20.0)];
    // Unmarked, each share is the average: the second item's 30 does not fit.
    assert_eq!(
        row(false, ROW, &items),
        (60.0, vec![(0.0, 20.0), (20.0, 20.0), (40.0, 20.0)])
    );
    assert_eq!(
        row(true, ROW, &items),
        (90.0, vec![(0.0, 30.0), (30.0, 30.0), (60.0, 30.0)])
    );
}

#[test]
fn gaps_padding_and_borders_add_to_the_shares() {
    let container: Styles<'_> = &[
        ("flexDirection", Str("row")),
        ("columnGap", Number(4.0)),
        ("paddingLeft", Number(5.0)),
        ("paddingRight", Number(7.0)),
        ("borderLeftWidth", Number(1.0)),
    ];
    let items = [(SHARE, 10.0), (SHARE, 30.0), (SHARE, 20.0)];
    assert_eq!(
        row(true, container, &items),
        (111.0, vec![(6.0, 30.0), (40.0, 30.0), (74.0, 30.0)])
    );
}

/// An item's maximum holds it narrower than the others' shares, and a
/// minimum above its content sets the fraction.
#[test]
fn minimums_and_maximums_clamp_the_shares() {
    let capped: Styles<'_> = &[
        ("flex", Number(1.0)),
        ("minWidth", Number(0.0)),
        ("maxWidth", Number(25.0)),
    ];
    let floored: Styles<'_> = &[("flex", Number(1.0)), ("minWidth", Number(40.0))];
    let items = [(SHARE, 10.0), (capped, 30.0), (floored, 20.0)];
    assert_eq!(
        row(true, ROW, &items),
        (105.0, vec![(0.0, 40.0), (40.0, 25.0), (65.0, 40.0)])
    );
}

/// The specification's own example: a basis of 100 with content of 200
/// grows by half the fraction it needs, twice over: the container is 150
/// and the item 125 in it.
#[test]
fn a_grow_factor_below_one_applies_twice() {
    let half: Styles<'_> = &[
        ("flexGrow", Number(0.5)),
        ("flexShrink", Number(1.0)),
        ("flexBasis", Number(100.0)),
        ("minWidth", Number(0.0)),
    ];
    assert_eq!(
        row(true, ROW, &[(half, 200.0)]),
        (150.0, vec![(0.0, 125.0)])
    );
}

/// An item that neither grows nor shrinks keeps its own width and does not
/// set the others' shares.
#[test]
fn an_inflexible_item_keeps_its_width() {
    let none: Styles<'_> = &[("flex", Str("none")), ("width", Number(32.0))];
    let items = [(none, 16.0), (SHARE, 10.0), (SHARE, 30.0)];
    assert_eq!(
        row(true, ROW, &items),
        (92.0, vec![(0.0, 32.0), (32.0, 30.0), (62.0, 30.0)])
    );
}

#[test]
fn right_to_left_shares_are_mirrored() {
    let container: Styles<'_> = &[("flexDirection", Str("row")), ("direction", Str("rtl"))];
    let items = [(SHARE, 10.0), (SHARE, 30.0), (SHARE, 20.0)];
    assert_eq!(
        row(true, container, &items),
        (90.0, vec![(60.0, 30.0), (30.0, 30.0), (0.0, 30.0)])
    );
}

/// Hidden and absolutely positioned items take no share.
#[test]
fn items_out_of_the_lines_take_no_share() {
    let hidden: Styles<'_> = &[("flex", Number(1.0)), ("display", Str("none"))];
    let placed: Styles<'_> = &[("flex", Number(1.0)), ("position", Str("absolute"))];
    let items = [
        (SHARE, 10.0),
        (hidden, 100.0),
        (SHARE, 30.0),
        (placed, 100.0),
    ];
    let (width, spans) = row(true, ROW, &items);
    assert_eq!(width, 60.0);
    assert_eq!((spans[0], spans[2]), ((0.0, 30.0), (30.0, 30.0)));
}

/// A wrapping row wider than the room wraps to it, as unmarked: no
/// narrower than its widest item, the items in lines of their own.
#[test]
fn a_wrapping_row_wraps_to_the_room() {
    let parent: Styles<'_> = &[("alignItems", Str("flex-start")), ("width", Number(50.0))];
    let container: Styles<'_> = &[("flexDirection", Str("row")), ("flexWrap", Str("wrap"))];
    let auto: Styles<'_> = &[("flex", Str("auto"))];
    let items = [(auto, 10.0, 10.0), (auto, 30.0, 10.0), (auto, 20.0, 10.0)];
    for marked in [false, true] {
        let (frame, items) = lay(marked, parent, container, &items);
        assert_eq!((frame.size.width.0, frame.size.height.0), (50.0, 20.0));
        assert_eq!(spans(&items), vec![(0.0, 15.0), (15.0, 35.0), (0.0, 50.0)]);
        assert_eq!(items[2].origin.y.0, 10.0);
    }
}

/// A column whose height comes from its content shares it the same way.
#[test]
fn a_column_shares_its_height_by_the_tallest_item() {
    let parent: Styles<'_> = &[
        ("flexDirection", Str("row")),
        ("alignItems", Str("flex-start")),
    ];
    let share: Styles<'_> = &[("flex", Number(1.0)), ("minHeight", Number(0.0))];
    let items = [(share, 10.0, 10.0), (share, 10.0, 30.0)];
    let (frame, items) = lay(true, parent, &[], &items);
    assert_eq!(frame.size.height.0, 60.0);
    let heights: Vec<_> = items
        .iter()
        .map(|f| (f.origin.y.0, f.size.height.0))
        .collect();
    assert_eq!(heights, vec![(0.0, 30.0), (30.0, 30.0)]);
}

/// Where the container's width does not come from its content (its own,
/// or its parent's stretch), the mark changes nothing.
#[test]
fn a_container_of_a_given_width_is_laid_out_as_unmarked() {
    let items = [
        (SHARE, 10.0, 10.0),
        (SHARE, 30.0, 10.0),
        (SHARE, 20.0, 10.0),
    ];
    let own: Styles<'_> = &[("flexDirection", Str("row")), ("width", Number(200.0))];
    let stretched: Styles<'_> = &[];
    for (parent, container) in [(FITS, own), (stretched, ROW)] {
        assert_eq!(
            lay(true, parent, container, &items),
            lay(false, parent, container, &items)
        );
    }
}

/// Marking a laid out container, and unmarking it, lays it out again.
#[test]
fn the_mark_changing_lays_the_container_out_again() {
    let mut c = core();
    let mut ops = vec![
        Op::Create {
            id: 2,
            tag: Tag::View,
        },
        style_op(2, FITS),
        Op::Create {
            id: 3,
            tag: Tag::View,
        },
        style_op(3, ROW),
    ];
    for (i, width) in [10.0, 30.0, 20.0].into_iter().enumerate() {
        let (item, content) = (10 + i as NodeId, 20 + i as NodeId);
        ops.extend([
            Op::Create {
                id: item,
                tag: Tag::View,
            },
            style_op(item, SHARE),
            Op::Create {
                id: content,
                tag: Tag::View,
            },
            style_op(
                content,
                &[("width", Number(width)), ("height", Number(10.0))],
            ),
            Op::Insert {
                parent: item,
                child: content,
                before: None,
            },
            Op::Insert {
                parent: 3,
                child: item,
                before: None,
            },
        ]);
    }
    for (parent, child) in [(2, 3), (ROOT_ID, 2)] {
        ops.push(Op::Insert {
            parent,
            child,
            before: None,
        });
    }
    apply(&mut c, ops);
    let width = |batch: &MountBatch| frame_of(batch, 3).map(|f| f.size.width.0);
    assert_eq!(width(&c.commit().unwrap()), Some(60.0));
    for (marked, expected) in [(true, 90.0), (false, 60.0)] {
        apply(
            &mut c,
            vec![Op::SetProp {
                id: 3,
                prop: Prop::IntrinsicFlexFraction(marked),
            }],
        );
        assert_eq!(width(&c.commit().unwrap()), Some(expected));
    }
}

/// In a room narrower than its content a row shrinks as unmarked: to the
/// room, but no narrower than its items' bases and minimums.
#[test]
fn a_row_in_a_narrower_room_shrinks_as_unmarked() {
    let shares = [
        (SHARE, 10.0, 10.0),
        (SHARE, 30.0, 10.0),
        (SHARE, 20.0, 10.0),
    ];
    let floored: Styles<'_> = &[("flex", Number(1.0)), ("minWidth", Number(30.0))];
    let held = [
        (floored, 10.0, 10.0),
        (floored, 30.0, 10.0),
        (floored, 20.0, 10.0),
    ];
    for (items, width) in [(&shares[..], 60.0), (&held[..], 90.0)] {
        let parent: Styles<'_> = &[("alignItems", Str("flex-start")), ("width", Number(60.0))];
        let marked = lay(true, parent, ROW, items);
        assert_eq!(marked, lay(false, parent, ROW, items));
        assert_eq!(marked.0.size.width.0, width);
    }
}

/// A column (3) in a row (2) that does not stretch it, of two items (10,
/// 11) sharing its height, each holding a wrapping row (20, 21) of two
/// boxes 40 wide: the column's frame and its items'.
fn lay_wrapping(
    marked: bool,
    column: Styles<'_>,
    item: Styles<'_>,
) -> (Bounds<Points>, Vec<Bounds<Points>>) {
    let mut c = core();
    let parent: Styles<'_> = &[
        ("flexDirection", Str("row")),
        ("alignItems", Str("flex-start")),
    ];
    let wrapping: Styles<'_> = &[("flexDirection", Str("row")), ("flexWrap", Str("wrap"))];
    let mut ops = vec![
        Op::Create {
            id: 2,
            tag: Tag::View,
        },
        style_op(2, parent),
        Op::Create {
            id: 3,
            tag: Tag::View,
        },
        style_op(3, column),
    ];
    if marked {
        ops.push(Op::SetProp {
            id: 3,
            prop: Prop::IntrinsicFlexFraction(true),
        });
    }
    for i in 0..2 {
        let (it, row) = (10 + i, 20 + i);
        ops.extend([
            Op::Create {
                id: it,
                tag: Tag::View,
            },
            style_op(it, item),
            Op::Create {
                id: row,
                tag: Tag::View,
            },
            style_op(row, wrapping),
        ]);
        for b in 0..2 {
            let id = 30 + 2 * i + b;
            ops.extend([
                Op::Create { id, tag: Tag::View },
                style_op(id, &[("width", Number(40.0)), ("height", Number(10.0))]),
                Op::Insert {
                    parent: row,
                    child: id,
                    before: None,
                },
            ]);
        }
        ops.extend([
            Op::Insert {
                parent: it,
                child: row,
                before: None,
            },
            Op::Insert {
                parent: 3,
                child: it,
                before: None,
            },
        ]);
    }
    for (parent, child) in [(2, 3), (ROOT_ID, 2)] {
        ops.push(Op::Insert {
            parent,
            child,
            before: None,
        });
    }
    apply(&mut c, ops);
    let batch = c.commit().unwrap();
    let frame = |id| frame_of(&batch, id).unwrap_or_default();
    (frame(3), vec![frame(10), frame(11)])
}

/// A column's items are measured at the width they are laid out at: the
/// column's own, or their own maximum, or the column's maximum. Content
/// that wraps there is as tall as unmarked.
#[test]
fn a_column_measures_its_items_at_their_width() {
    let share: Styles<'_> = &[("flex", Number(1.0)), ("minHeight", Number(0.0))];
    let capped: Styles<'_> = &[
        ("flex", Number(1.0)),
        ("minHeight", Number(0.0)),
        ("maxWidth", Number(50.0)),
    ];
    for (column, item) in [
        (&[("width", Number(50.0))][..], share),
        (&[][..], capped),
        (&[("maxWidth", Number(50.0))][..], share),
    ] {
        let marked = lay_wrapping(true, column, item);
        assert_eq!(marked, lay_wrapping(false, column, item));
        assert_eq!(marked.0.size.height.0, 40.0);
        let heights: Vec<_> = marked.1.iter().map(|f| f.size.height.0).collect();
        assert_eq!(heights, vec![20.0, 20.0]);
    }
}

/// A column's items are measured within their own minimum and maximum
/// widths: an item wider than the column down to its maximum, and one held
/// wider than the column by its minimum.
#[test]
fn a_column_measures_its_items_within_their_minimum_and_maximum() {
    let column: Styles<'_> = &[("width", Number(50.0))];
    let capped: Styles<'_> = &[
        ("flex", Number(1.0)),
        ("minHeight", Number(0.0)),
        ("width", Number(100.0)),
        ("maxWidth", Number(50.0)),
    ];
    let held: Styles<'_> = &[
        ("flex", Number(1.0)),
        ("minHeight", Number(0.0)),
        ("minWidth", Number(90.0)),
    ];
    for (item, height) in [(capped, 40.0), (held, 20.0)] {
        let marked = lay_wrapping(true, column, item);
        assert_eq!(marked, lay_wrapping(false, column, item));
        assert_eq!(marked.0.size.height.0, height);
    }
}

/// A wrapping row in a room narrower than any of its items is as wide as
/// the widest, as unmarked.
#[test]
fn a_wrapping_row_is_no_narrower_than_its_widest_item() {
    let parent: Styles<'_> = &[("alignItems", Str("flex-start")), ("width", Number(15.0))];
    let row: Styles<'_> = &[("flexDirection", Str("row")), ("flexWrap", Str("wrap"))];
    let fixed: Styles<'_> = &[
        ("flexGrow", Number(0.0)),
        ("flexShrink", Number(0.0)),
        ("width", Number(32.0)),
    ];
    let items = [
        (fixed, 10.0, 10.0),
        (fixed, 10.0, 10.0),
        (fixed, 10.0, 10.0),
    ];
    let marked = lay(true, parent, row, &items);
    assert_eq!(marked, lay(false, parent, row, &items));
    assert_eq!(marked.0.size.width.0, 32.0);
}

/// An item's maximum below its padding leaves it as wide as its padding,
/// and its share no narrower: the row holds its items. (Unmarked, the row
/// is 16 or 26 wide and the items run past it.)
#[test]
fn an_item_is_no_narrower_than_its_padding() {
    let parent: Styles<'_> = &[("alignItems", Str("flex-start")), ("width", Number(15.0))];
    let padded: Styles<'_> = &[
        ("flex", Number(1.0)),
        ("minWidth", Number(0.0)),
        ("maxWidth", Number(8.0)),
        ("paddingLeft", Number(8.0)),
        ("paddingRight", Number(8.0)),
    ];
    for content in [0.0, 10.0] {
        let items = [
            (padded, content, 10.0),
            (padded, content, 10.0),
            (SHARE, content, 10.0),
        ];
        let (row, items) = lay(true, parent, ROW, &items);
        let widths: Vec<_> = items.iter().map(|b| b.size.width.0).collect();
        assert_eq!((row.size.width.0, widths), (32.0, vec![16.0, 16.0, 0.0]));
    }
}
