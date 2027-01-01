//! Views a scroll view culled, in a view that is put somewhere else.

use super::*;

fn insert(parent: NodeId, child: NodeId) -> Op {
    Op::Insert {
        parent,
        child,
        before: None,
    }
}

fn scroll_view(id: NodeId, parent: NodeId) -> Vec<Op> {
    vec![
        Op::Create {
            id,
            tag: Tag::Scroll,
        },
        style_op(id, &[("height", StyleValue::Number(100.0))]),
        insert(parent, id),
    ]
}

/// Commits until nothing waits.
fn settle(c: &mut Core<FakeEngine>) {
    for _ in 0..200 {
        c.commit();
        if !c.has_paced_mounts() {
            return;
        }
    }
    panic!("views still wait");
}

fn scroll_to(c: &mut Core<FakeEngine>, id: NodeId, y: f32) {
    c.set_scroll_offset(id, point(Points::ZERO, Points(y)), 0);
    settle(c);
}

fn is_made(c: &Core<FakeEngine>, id: NodeId) -> bool {
    c.nodes[c.key(id).unwrap() as usize].created
}

/// How many of the 40 rows of `culled_rows(40, 50.0)` have a native view.
fn rows_made(c: &Core<FakeEngine>) -> usize {
    (0..40).filter(|i| is_made(c, 10 + 2 * i)).count()
}

#[test]
fn a_new_view_is_made_when_its_parent_leaves_the_scroll_view_at_once() {
    for commit_between in [false, true] {
        let mut c = core();
        let mut ops = scroll_view(2, ROOT_ID);
        ops.extend(child_view(4, 2, 50.0, &[]));
        apply(&mut c, ops);
        c.commit();
        apply(&mut c, child_view(6, 4, 10.0, &[]));
        if commit_between {
            c.commit();
        }
        apply(&mut c, vec![insert(ROOT_ID, 4)]);
        let batch = c.commit().unwrap();
        assert!(is_made(&c, 6), "commit between: {commit_between}");
        assert_eq!(created_in(&batch).contains(&6), !commit_between);
    }
}

#[test]
fn views_culled_in_a_part_moved_out_of_the_scroll_view_are_made() {
    // Culled from the start, and given up as they scrolled away.
    for y in [0.0, 1900.0] {
        let mut c = culled_rows(40, 50.0);
        scroll_to(&mut c, 2, y);
        assert!(rows_made(&c) < 20);
        apply(&mut c, vec![insert(ROOT_ID, 4)]);
        settle(&mut c);
        assert_eq!(rows_made(&c), 40, "moved from {y}");
    }
}

#[test]
fn a_part_taken_out_and_put_back_outside_is_made() {
    let mut c = culled_rows(40, 50.0);
    // Deeper, too: the mark is on every view around what is culled.
    apply(&mut c, child_view(5, 2, 2000.0, &[]));
    apply(&mut c, vec![insert(5, 4)]);
    settle(&mut c);
    apply(
        &mut c,
        vec![Op::Remove {
            parent: 2,
            child: 5,
        }],
    );
    settle(&mut c);
    let before = rows_made(&c);
    assert!(before < 20);
    apply(&mut c, vec![insert(ROOT_ID, 5)]);
    settle(&mut c);
    assert_eq!(rows_made(&c), 40);
}

#[test]
fn another_scroll_view_takes_over_what_was_culled() {
    let mut c = culled_rows(40, 50.0);
    apply(&mut c, scroll_view(3, ROOT_ID));
    settle(&mut c);
    apply(&mut c, vec![insert(3, 4)]);
    settle(&mut c);
    // It culls them as the first did, and makes them as it scrolls.
    assert!(rows_made(&c) < 20, "{}", rows_made(&c));
    assert!(!is_made(&c, 10 + 2 * 39));
    scroll_to(&mut c, 3, 1900.0);
    assert!(is_made(&c, 10 + 2 * 39));
}

#[test]
fn a_part_moved_in_a_page_kept_out_waits_for_the_page() {
    for scrolls in [true, false] {
        let mut c = culled_rows(40, 50.0);
        apply(&mut c, child_view(5, ROOT_ID, 2000.0, &[]));
        settle(&mut c);
        apply(
            &mut c,
            vec![Op::Remove {
                parent: ROOT_ID,
                child: 5,
            }],
        );
        settle(&mut c);
        let before = rows_made(&c);
        apply(&mut c, vec![insert(5, 4)]);
        settle(&mut c);
        assert_eq!(rows_made(&c), before, "made while the page is out");
        apply(&mut c, vec![insert(if scrolls { 2 } else { ROOT_ID }, 5)]);
        settle(&mut c);
        if scrolls {
            assert!(rows_made(&c) < 20);
            scroll_to(&mut c, 2, 1900.0);
            assert!(is_made(&c, 10 + 2 * 39));
        } else {
            assert_eq!(rows_made(&c), 40);
        }
    }
}

#[test]
fn views_culled_in_a_part_moved_into_a_cell_are_paced() {
    // Another list's cells leave nothing waiting; the part goes in one of
    // them, whose list shows some of its rows.
    let (mut c, _, _) = paced_cells();
    settle(&mut c);
    let mut ops = scroll_view(3, ROOT_ID);
    ops.extend(child_view(5, 3, 4000.0, &[]));
    for i in 0..400 {
        ops.extend(child_view(10_000 + i, 5, 10.0, &[]));
    }
    apply(&mut c, ops);
    settle(&mut c);
    let made = |c: &Core<FakeEngine>| (0..400).filter(|i| is_made(c, 10_000 + i)).count();
    assert!(made(&c) < 100);
    apply(&mut c, vec![insert(100, 5)]);
    c.commit();
    assert!(c.has_paced_mounts() && made(&c) < 400, "{}", made(&c));
    settle(&mut c);
    assert_eq!(made(&c), 400);
}

#[test]
fn placeholders_in_a_part_moved_out_ask_for_their_rows() {
    let mut c = core();
    let mut ops = scroll_view(2, ROOT_ID);
    ops.extend(child_view(4, 2, 2000.0, &[]));
    ops.extend(child_view(6, 4, 1900.0, &[]));
    ops.extend([
        Op::Create {
            id: 8,
            tag: Tag::View,
        },
        Op::Placeholder { id: 8 },
        insert(4, 8),
    ]);
    apply(&mut c, ops);
    settle(&mut c);
    let asked = |c: &Core<FakeEngine>| c.nodes[c.key(8).unwrap() as usize].row_asked;
    assert!(!asked(&c));
    apply(&mut c, vec![insert(ROOT_ID, 4)]);
    settle(&mut c);
    assert!(asked(&c));
}

#[test]
fn only_a_part_that_holds_culled_views_is_looked_through_when_moved() {
    let marked = |c: &Core<FakeEngine>, id: NodeId| {
        c.nodes[c.key(id).unwrap() as usize].prop_bits & prop_bit::HOLDS_CULLED != 0
    };
    // Rows are culled as they are put in and made by the same commit. The
    // long column is walked by ranges.
    for (rows, height) in [(4, 50.0), (80, 2.0)] {
        let mut c = culled_rows(rows, height);
        settle(&mut c);
        assert!((0..rows).all(|i| is_made(&c, 10 + 2 * i)));
        assert!(!marked(&c, 4), "{rows} rows");
        // One that is culled marks it again, and it holds none once made.
        let far = [("marginTop", StyleValue::Number(1000.0))];
        apply(&mut c, child_view(7, 4, 10.0, &far));
        settle(&mut c);
        assert!(!is_made(&c, 7) && marked(&c, 4), "{rows} rows");
        apply(&mut c, vec![style_op(7, &[])]);
        settle(&mut c);
        assert!(is_made(&c, 7) && !marked(&c, 4), "{rows} rows");
    }
}

#[test]
fn a_part_around_one_that_holds_culled_views_stays_marked() {
    // 4 holds none itself: what is culled is in 5, first and last of its
    // children are made.
    let mut c = core();
    let mut ops = scroll_view(2, ROOT_ID);
    ops.extend(child_view(4, 2, 2000.0, &[]));
    ops.extend(child_view(5, 4, 2000.0, &[]));
    for i in 0..40 {
        ops.extend(child_view(10 + 2 * i, 5, 50.0, &[]));
    }
    ops.extend(child_view(
        6,
        4,
        10.0,
        &[("marginTop", StyleValue::Number(-1990.0))],
    ));
    apply(&mut c, ops);
    settle(&mut c);
    assert!(is_made(&c, 6) && rows_made(&c) < 20);
    apply(&mut c, vec![insert(ROOT_ID, 4)]);
    settle(&mut c);
    assert_eq!(rows_made(&c), 40);
}

#[test]
fn a_part_of_which_only_the_ends_are_made_stays_marked() {
    // A pinned first row is made wherever the scroll view is; the longer
    // column is walked by ranges.
    for rows in [40, 100] {
        let mut c = culled_rows(rows, 50.0);
        let pinned = [
            ("height", StyleValue::Number(50.0)),
            ("position", StyleValue::Str("sticky")),
            ("top", StyleValue::Number(0.0)),
        ];
        apply(&mut c, vec![style_op(10, &pinned)]);
        scroll_to(&mut c, 2, rows as f32 * 50.0 - 100.0);
        assert!(is_made(&c, 10) && is_made(&c, 10 + 2 * (rows - 1)));
        assert!(!is_made(&c, 30));
        apply(&mut c, vec![insert(ROOT_ID, 4)]);
        settle(&mut c);
        assert!((0..rows).all(|i| is_made(&c, 10 + 2 * i)), "{rows} rows");
    }
}

#[test]
fn a_column_made_as_the_view_it_was_moved_to_comes_near_keeps_its_order() {
    // The rows are made by the walk that makes the view around them, when
    // what culling noted of their column no longer holds.
    let mut c = core();
    let mut ops = scroll_view(2, ROOT_ID);
    ops.extend(child_view(3, 2, 1400.0, &[]));
    for i in 0..70 {
        ops.extend(child_view(100 + i, 3, 20.0, &[]));
    }
    ops.extend(child_view(4, 2, 5000.0, &[]));
    ops.extend(child_view(5, 2, 1400.0, &[]));
    apply(&mut c, ops);
    settle(&mut c);
    scroll_to(&mut c, 2, 20.0);
    assert!(is_made(&c, 100) && !is_made(&c, 169) && !is_made(&c, 5));
    apply(
        &mut c,
        vec![
            style_op(3, &[("transform", StyleValue::Str("scale(1.1)"))]),
            insert(5, 3),
        ],
    );
    settle(&mut c);
    scroll_to(&mut c, 2, 5000.0);
    assert!((100..170).all(|id| is_made(&c, id)));
    apply(&mut c, child_view(200, 3, 20.0, &[]));
    apply(
        &mut c,
        vec![Op::Insert {
            parent: 3,
            child: 200,
            before: Some(140),
        }],
    );
    let batch = c.commit().unwrap();
    let last = (batch.items.iter().rev()).find_map(|i| match i {
        MountItem::Insert { child, before, .. } if *child == 200 => Some(*before),
        _ => None,
    });
    assert_eq!(last, Some(Some(140)));
}

#[test]
fn a_part_put_in_a_page_kept_out_while_nothing_is_culled_is_made() {
    let mut c = culled_rows(40, 50.0);
    apply(&mut c, child_view(5, ROOT_ID, 500.0, &[]));
    apply(&mut c, scroll_view(3, 5));
    settle(&mut c);
    let out = |parent, child| Op::Remove { parent, child };
    apply(&mut c, vec![out(2, 4), out(ROOT_ID, 5)]);
    settle(&mut c);
    c.set_content_culling(false);
    apply(&mut c, vec![insert(3, 4)]);
    settle(&mut c);
    apply(&mut c, vec![insert(ROOT_ID, 5)]);
    settle(&mut c);
    assert_eq!(rows_made(&c), 40);
}

/// Rows with a field in each are never given up: scrolled through the first
/// half, then to the end, so that only the middle is culled.
fn made_at_both_ends() -> Core<FakeEngine> {
    let rows = 200;
    let mut c = culled_rows(rows, 50.0);
    for i in 0..rows {
        apply(
            &mut c,
            vec![
                Op::Create {
                    id: 5000 + i,
                    tag: Tag::Input,
                },
                insert(10 + 2 * i, 5000 + i),
            ],
        );
    }
    let half = rows as f32 * 25.0;
    let mut y = 0.0;
    while y < half {
        scroll_to(&mut c, 2, y);
        y += 100.0;
    }
    // A little up, so that nothing culled is near, then about the end until
    // the rows far away are looked at no more.
    let end = rows as f32 * 50.0 - 100.0;
    for up in [0.0, 200.0, 400.0, 200.0, 0.0, 3.0, 0.0, 3.0, 0.0] {
        scroll_to(&mut c, 2, end - up);
    }
    c
}

#[test]
fn a_page_of_which_only_the_middle_is_culled_is_not_gone_through_again() {
    let mut c = made_at_both_ends();
    let page = c.key(4).unwrap();
    assert!(is_made(&c, 10) && is_made(&c, 408));
    let culled = |c: &Core<FakeEngine>| (0..200).filter(|i| !is_made(c, 10 + 2 * i)).count();
    assert!(culled(&c) > 0);
    assert!(c.keeps_mark(page, c.cull_witness[&page]));
    // Only what is near is looked at, not the rows up to the culled ones.
    c.components.scroll_work.set(0);
    for n in 0..10 {
        scroll_to(&mut c, 2, 9900.0 - 3.0 * (n % 2) as f32);
    }
    let work = c.components.scroll_work.get();
    assert!(work < 10 * 40, "{work} looked at");
    // Up through the rest: the mark goes with the last culled row.
    let mut y = 9900.0;
    while y > 0.0 {
        scroll_to(&mut c, 2, y);
        let marked = c.nodes[page as usize].prop_bits & prop_bit::HOLDS_CULLED != 0;
        assert_eq!(marked, culled(&c) > 0, "at {y}");
        y -= 70.0;
    }
    assert_eq!(culled(&c), 0);
    assert!(!c.cull_witness.contains_key(&page));
}

#[test]
fn a_page_of_which_only_the_middle_is_culled_is_made_when_moved_out() {
    let mut c = made_at_both_ends();
    apply(&mut c, vec![insert(ROOT_ID, 4)]);
    settle(&mut c);
    assert!((0..200).all(|i| is_made(&c, 10 + 2 * i)));
}

#[test]
fn what_was_noted_of_a_released_page_says_nothing_of_the_next() {
    let mut c = made_at_both_ends();
    let page = c.key(4).unwrap();
    let row = c.cull_witness[&page];
    let rows = (0..200).map(|i| Op::Release { id: 10 + 2 * i });
    apply(&mut c, rows.chain([Op::Release { id: 4 }]).collect());
    settle(&mut c);
    scroll_to(&mut c, 2, 0.0);
    // Their keys go to other views: culled rows of a long page, after a short
    // one that is all made.
    let mut ops = child_view(9000, 2, 100.0, &[]);
    ops.extend(child_view(9001, 9000, 10.0, &[]));
    ops.extend(child_view(8000, 2, 15_000.0, &[]));
    for i in 0..300 {
        ops.extend(child_view(8001 + i, 8000, 50.0, &[]));
    }
    apply(&mut c, ops);
    settle(&mut c);
    let page = c.key(9000).unwrap();
    assert!(is_made(&c, 9001));
    assert!(c.nodes[row as usize].culled && c.nodes[row as usize].parent != page);
    c.cull_witness.insert(page, row);
    c.nodes[page as usize].prop_bits |= prop_bit::HOLDS_CULLED;
    c.hold_none(&[page]);
    assert_eq!(c.nodes[page as usize].prop_bits & prop_bit::HOLDS_CULLED, 0);
    assert!(!c.cull_witness.contains_key(&page));
}

#[test]
fn what_was_noted_of_pages_that_are_gone_is_dropped() {
    let mut c = made_at_both_ends();
    let page = c.key(4).unwrap();
    c.cull_witness.clear();
    let mut gone = Key::MAX - 1;
    while c.cull_witness.len() < c.cull_witness.capacity() {
        c.cull_witness.insert(gone, gone);
        gone -= 1;
    }
    c.hold_none(&[page]);
    assert_eq!(c.cull_witness.len(), 1);
    assert!(c.cull_witness.contains_key(&page));
}

#[test]
fn a_short_page_loses_its_mark_with_its_last_culled_row() {
    for rows in [1, 7, 8, 9, 20] {
        let mut c = core();
        let mut ops = scroll_view(2, ROOT_ID);
        ops.extend(child_view(4, 2, 300.0 * rows as f32, &[]));
        for i in 0..rows {
            ops.extend(child_view(10 + 2 * i, 4, 300.0, &[]));
            // Made once, it is never given up.
            ops.push(Op::Create {
                id: 5000 + i,
                tag: Tag::Input,
            });
            ops.push(insert(10 + 2 * i, 5000 + i));
        }
        apply(&mut c, ops);
        settle(&mut c);
        let page = c.key(4).unwrap() as usize;
        let check = |c: &Core<FakeEngine>, at: u32| {
            // A row or the field in it.
            let culled = (0..rows)
                .filter(|i| !is_made(c, 10 + 2 * i) || !is_made(c, 5000 + i))
                .count();
            let marked = c.nodes[page].prop_bits & prop_bit::HOLDS_CULLED != 0;
            assert_eq!(marked, culled > 0, "{rows} rows, at row {at}");
            assert!(rows > 8 || c.cull_witness.is_empty());
            culled
        };
        assert_eq!(check(&c, 0) > 0, rows > 1);
        // The ends first, so that only the middle is culled.
        for at in std::iter::once(rows - 1).chain(0..rows) {
            scroll_to(&mut c, 2, 300.0 * at as f32);
            scroll_to(&mut c, 2, 300.0 * at as f32 + 1.0);
            check(&c, at);
        }
        assert_eq!(check(&c, rows), 0);
        // Moved out and back it is any made view: nothing is marked again.
        apply(&mut c, vec![insert(ROOT_ID, 4)]);
        settle(&mut c);
        apply(&mut c, vec![insert(2, 4)]);
        settle(&mut c);
        assert_eq!(check(&c, rows), 0);
    }
}

#[test]
fn how_far_a_transform_moves_a_view_is_told_alike_for_each_form() {
    use crate::animation::{AnimationOp, AnimationProp};
    let by = |i, value| (AnimationProp::Transform(i), value);
    let faded = (AnimationProp::Opacity, 7);
    // 7 goes from 0 to 5; nothing is known of 9.
    type Case<'a> = (&'a str, &'a [(AnimationProp, u32)], Option<(f32, f32)>);
    let cases: &[Case] = &[
        ("translateX(-4px)", &[], Some((4.0, 0.0))),
        ("translateY(4px)", &[], Some((0.0, 4.0))),
        ("translateX(10%)", &[], Some((8.0, 0.0))),
        ("translateY(-50%)", &[], Some((0.0, 20.0))),
        ("scale(1)", &[], Some((0.0, 0.0))),
        ("scale(1.1)", &[], None),
        ("translateX(4px) scale(1.1)", &[], None),
        (
            "translateX(4px) translateX(-2px) rotate(0deg)",
            &[],
            Some((6.0, 0.0)),
        ),
        ("translateX(4px)", &[faded], Some((4.0, 0.0))),
        ("translateX(4px)", &[by(0, 7)], Some((5.0, 0.0))),
        ("translateY(4px)", &[faded, by(0, 7)], Some((0.0, 5.0))),
        ("translateX(10%)", &[by(0, 7)], Some((400.0, 0.0))),
        ("translateY(10%)", &[by(0, 7)], Some((0.0, 200.0))),
        ("translateX(4px)", &[by(0, 9)], None),
        ("scale(1)", &[faded], Some((0.0, 0.0))),
        ("scale(1)", &[by(0, 7)], None),
        (
            "translateX(4px) translateY(3px)",
            &[by(0, 7), by(1, 7)],
            Some((5.0, 5.0)),
        ),
        (
            "translateX(4px) translateY(3px)",
            &[by(1, 7)],
            Some((4.0, 5.0)),
        ),
        ("translateX(4px) translateY(3px)", &[by(1, 9)], None),
        ("translateX(4px) scale(1)", &[by(1, 7)], None),
        ("translateX(4px) scale(1)", &[by(0, 7)], Some((5.0, 0.0))),
    ];
    for (list, animated, expected) in cases {
        let mut c = core();
        for op in [
            AnimationOp::CreateValue {
                node: 7,
                value: 0.0,
            },
            AnimationOp::Set {
                node: 7,
                value: 5.0,
            },
        ] {
            apply(&mut c, vec![Op::Animation(op)]);
        }
        let mut style = Box::<Style>::default();
        let mut patch = StylePatch::default();
        for (key, value) in [
            ("width", StyleValue::Number(80.0)),
            ("height", StyleValue::Number(40.0)),
            ("transform", StyleValue::Str(list)),
        ] {
            patch.set(&mut style, key, value).unwrap();
        }
        style.animated.extend(animated.iter().copied());
        apply(
            &mut c,
            vec![
                Op::Create {
                    id: 2,
                    tag: Tag::View,
                },
                Op::SetStyle {
                    id: 2,
                    style,
                    patch,
                },
                insert(ROOT_ID, 2),
            ],
        );
        c.commit();
        let reach = c.reach_of(c.key(2).unwrap());
        assert_eq!(reach, *expected, "{list}, {animated:?}");
    }
}

#[test]
fn a_part_of_a_size_not_known_yet_moves_a_view_no_one_knows_how_far() {
    for (list, expected) in [
        ("translateX(0%)", Some((0.0, 0.0))),
        ("translateX(10%)", None),
    ] {
        let mut c = core();
        let mut ops = child_view(2, ROOT_ID, 40.0, &[("transform", StyleValue::Str(list))]);
        ops.extend(child_view(3, 2, 10.0, &[]));
        apply(&mut c, ops);
        let key = c.key(2).unwrap();
        assert!(!c.nodes[key as usize].frame.size.width.0.is_finite());
        assert_eq!(c.reach_of(key), expected, "{list}");
    }
}

/// Long and short parents in each other: whatever is culled is marked all the
/// way up, and once nothing is, no mark is left.
#[test]
fn marks_in_nested_parts_go_with_the_last_culled_view_in_them() {
    for (sections, rows) in [(3, 2), (3, 12), (12, 2), (12, 12)] {
        let mut c = core();
        let mut ops = scroll_view(2, ROOT_ID);
        let row_height = 60.0;
        let section_height = row_height * rows as f32;
        let mut views = vec![4];
        ops.extend(child_view(4, 2, section_height * sections as f32, &[]));
        for s in 0..sections {
            // A view with one child around each section.
            let around = 1000 * (s + 1);
            ops.extend(child_view(around, 4, section_height, &[]));
            ops.extend(child_view(around + 1, around, section_height, &[]));
            views.extend([around, around + 1]);
            for i in 0..rows {
                let row = around + 10 + 2 * i;
                ops.extend(child_view(row, around + 1, row_height, &[]));
                ops.push(Op::Create {
                    id: row + 1,
                    tag: Tag::Input,
                });
                ops.push(insert(row, row + 1));
                views.extend([row, row + 1]);
            }
        }
        apply(&mut c, ops);
        settle(&mut c);
        let marked = |c: &Core<FakeEngine>, key: Key| {
            c.nodes[key as usize].prop_bits & prop_bit::HOLDS_CULLED != 0
        };
        let check = |c: &Core<FakeEngine>, y: f32| {
            let mut culled = 0;
            for &id in &views {
                let node = &c.nodes[c.key(id).unwrap() as usize];
                if node.culled {
                    culled += 1;
                    let mut key = node.parent;
                    while c.nodes[key as usize].created
                        && c.nodes[key as usize].kind != Kind::Scroll
                    {
                        assert!(marked(c, key), "{sections} of {rows}, at {y}: {id}");
                        key = c.nodes[key as usize].parent;
                    }
                }
                // No mark outlives what it is for, not even by one scroll.
                let holds = node
                    .children
                    .iter()
                    .any(|&child| c.nodes[child as usize].culled || marked(c, child));
                assert!(
                    holds || !marked(c, c.key(id).unwrap()),
                    "{sections} of {rows}, at {y}: {id} holds nothing"
                );
            }
            culled
        };
        let end = section_height * sections as f32 - 100.0;
        assert!(check(&c, 0.0) > 0);
        // The end first, so that what is culled is in the middle.
        for y in [end, 0.0] {
            scroll_to(&mut c, 2, y);
            check(&c, y);
        }
        let mut y = 0.0;
        while y < end {
            scroll_to(&mut c, 2, y);
            check(&c, y);
            y += 45.0;
        }
        scroll_to(&mut c, 2, end);
        assert_eq!(check(&c, end), 0);
        for &id in &views {
            assert!(
                !marked(&c, c.key(id).unwrap()),
                "{sections} of {rows}: {id}"
            );
        }
    }
}

#[test]
fn a_view_that_waits_twice_is_inserted_once() {
    // A waiting view that is moved is held back once more, wherever it is put.
    let (mut c, _, _) = paced_cells();
    let waiting = c.pace.waiting.clone();
    let moves = waiting.iter().map(|&(key, id)| {
        let parent = c.nodes[key as usize].parent;
        insert(c.nodes[parent as usize].id, id)
    });
    let moves = moves.collect();
    apply(&mut c, moves);
    assert!(c.pace.waiting.len() > waiting.len());
    let mut inserts = std::collections::HashMap::new();
    for _ in 0..200 {
        for item in c.commit().into_iter().flat_map(|b| b.items) {
            if let MountItem::Insert { child, .. } = item {
                *inserts.entry(child).or_insert(0) += 1;
            }
        }
        if !c.has_paced_mounts() {
            break;
        }
    }
    assert!(!c.has_paced_mounts());
    for (key, id) in waiting {
        assert!(c.nodes[key as usize].created, "{id}");
        assert_eq!(inserts.get(&id), Some(&1), "{id}");
    }
}

/// `prop_bit::CUT_BY_SHARE` is the bit of `OWN_SMOOTH_WHEEL`: a scroll view
/// that stays as it was is not taken for a text that may get wider.
#[test]
fn a_scroll_view_with_its_own_smooth_wheel_is_not_taken_for_a_cut_text() {
    let mut c = core();
    let mut ops = scroll_view(2, ROOT_ID);
    ops.push(Op::SetProp {
        id: 2,
        prop: Prop::Scroll(ScrollProp::SmoothWheel(Some(true))),
    });
    ops.extend(child_view(4, ROOT_ID, 50.0, &[]));
    apply(&mut c, ops);
    settle(&mut c);
    apply(
        &mut c,
        vec![style_op(4, &[("height", StyleValue::Number(80.0))])],
    );
    settle(&mut c);
    let scroll = &c.nodes[c.key(2).unwrap() as usize];
    assert!(scroll.prop_bits & prop_bit::OWN_SMOOTH_WHEEL != 0);
}
