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
