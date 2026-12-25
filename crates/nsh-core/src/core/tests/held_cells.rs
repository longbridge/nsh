//! Rows out of sight whose content changed are laid out a frame later
//! (`core/held.rs`), and never show blank or old.

use super::*;
use crate::StyleValue::Number;

/// List 2 of 1000 rows of 50 pt in 400 pt, all its cells rendered.
fn list(props: Vec<Prop>) -> (Core<FakeEngine>, Vec<NodeId>, u32) {
    let mut c = core();
    thousand_rows(&mut c);
    for prop in props {
        c.apply(Op::SetProp { id: 2, prop }).unwrap();
    }
    let (mut next_id, mut cells) = (100, Vec::new());
    c.commit();
    while render_binds(&mut c, &mut next_id, &mut cells, 50.0) > 0 {
        c.commit();
    }
    while c.commit().is_some() {}
    assert!(!c.has_paced_mounts());
    (c, cells, next_id)
}

/// Every cell's content changes to `height` points, as when the data does.
fn change(c: &mut Core<FakeEngine>, cells: &[NodeId], height: f32) {
    for &cell in cells {
        c.apply(style_op(cell, &[("height", Number(height))]))
            .unwrap();
    }
}

fn state(c: &Core<FakeEngine>) -> &list::ListState {
    c.nodes[c.key(2).unwrap() as usize].list.as_ref().unwrap()
}

fn waiting(c: &Core<FakeEngine>) -> usize {
    (state(c).slots.iter())
        .filter(|s| s.waits_for_layout())
        .count()
}

/// The viewport at `y` is covered by rows `height` tall, drawn, with no
/// gap: neither blank nor a row's old layout.
fn assert_covered(c: &Core<FakeEngine>, y: f32, height: f32) {
    let mut rows: Vec<(f32, f32)> = (state(c).slots.iter())
        .filter(|s| s.ready().is_some())
        .map(|s| {
            let node = &c.nodes[s.cell as usize];
            assert!(!node.spare, "a row in place is hidden");
            let f = node.frame;
            (f.origin.y.0, f.size.height.0)
        })
        .filter(|&(top, size)| top < y + 400.0 && top + size > y)
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut at = y;
    for (top, size) in rows {
        assert_eq!(size, height, "an old row at {top}");
        assert!(top <= at, "blank from {at} to {top}");
        at = top + size;
    }
    assert!(at >= y + 400.0, "blank from {at}");
}

/// What the platform reports after the list moved to `y`.
fn scroll(c: &mut Core<FakeEngine>, y: f32) {
    let applied = u32::MAX;
    c.set_scroll_offset(2, point(px(0.0), px(y)), applied);
    c.commit();
}

#[test]
fn a_change_lays_out_what_shows_and_the_rest_a_frame_later() {
    let (mut c, cells, _) = list(vec![]);
    c.begin_mount_turn();
    change(&mut c, &cells, 60.0);
    let before = c.work_counts().layouts;
    let batch = c.commit().unwrap();
    let tap = c.work_counts().layouts - before;
    assert_covered(&c, 0.0, 60.0);
    let held = waiting(&c);
    assert!(held > cells.len() / 2, "{held} of {}", cells.len());
    assert!(tap <= 2 * (cells.len() - held) as u64, "{tap} layouts");
    // Hidden, as cells whose bind waits, and those the taller rows free.
    let hidden = (cells.iter())
        .filter(|&&cell| hidden_in(&batch, cell) == (Some(true), Some(true)))
        .count();
    assert!(hidden >= held, "{hidden} of {held}");
    // The turn that changed them, and those between two frames, leave them.
    c.commit();
    c.begin_mount_turn();
    c.hold_paced_mounts();
    c.commit();
    assert_eq!(waiting(&c), held);
    assert!(c.has_paced_mounts());
    // The next frame's lays them out and shows them.
    c.begin_mount_turn();
    let batch = c.commit().unwrap();
    assert_eq!(waiting(&c), 0);
    assert!(!c.has_paced_mounts());
    let shown = (cells.iter())
        .filter(|&&cell| hidden_in(&batch, cell) == (Some(false), Some(false)))
        .count();
    assert_eq!(shown, held);
    assert!(c.commit().is_none());
}

#[test]
fn a_few_changed_rows_do_not_wait() {
    let (mut c, _, _) = list(vec![]);
    let cells = [10, 11, 12].map(|row| cell_showing(&c, 2, row));
    change(&mut c, &cells, 60.0);
    c.commit();
    assert_eq!(waiting(&c), 0);
    assert_eq!(c.measure(cells[0]).unwrap().frame.size.height, px(60.0));
}

#[test]
fn a_scroll_right_after_the_change_shows_the_new_rows() {
    let (mut c, cells, _) = list(vec![]);
    c.begin_mount_turn();
    change(&mut c, &cells, 60.0);
    c.commit();
    assert!(waiting(&c) > 0);
    // A slow step, then flings, within the turn that holds the rest.
    for y in [20.0, 90.0, 300.0, 560.0] {
        scroll(&mut c, y);
        assert_covered(&c, y, 60.0);
    }
}

#[test]
fn rows_that_came_out_shorter_are_filled_in_the_same_commit() {
    let (mut c, cells, _) = list(vec![]);
    c.begin_mount_turn();
    change(&mut c, &cells, 40.0);
    c.commit();
    assert_covered(&c, 0.0, 40.0);
    assert!(waiting(&c) > 0);
}

#[test]
fn a_scroll_command_with_the_change_lays_out_where_it_lands() {
    for apart in [false, true] {
        let (mut c, cells, _) = list(vec![]);
        c.begin_mount_turn();
        change(&mut c, &cells, 60.0);
        if apart {
            c.commit();
            assert!(waiting(&c) > 0);
        }
        c.apply(Op::Command {
            id: 2,
            command: Command::ScrollToIndex {
                index: 9,
                animated: false,
                view_position: crate::geometry::Percentage(0.0),
                view_offset: px(0.0),
            },
        })
        .unwrap();
        c.commit();
        let y = state(&c).offset;
        assert_covered(&c, y, 60.0);
        assert_eq!(row_laid_out_at(&c, y), (9, 0.0));
    }
}

#[test]
fn the_rows_in_view_stay_as_held_rows_above_are_measured() {
    let (mut c, mut cells, mut next_id) = list(vec![]);
    let mut platform = ScrollingPlatform::default();
    platform.content = 50_000.0;
    platform.y = 5000.0;
    c.set_scroll_offset(2, point(px(0.0), px(5000.0)), 0);
    platform.settle(&mut c, &mut next_id, &mut cells, &|_| 50.0);
    let at = row_laid_out_at(&c, platform.y);
    c.begin_mount_turn();
    change(&mut c, &cells, 60.0);
    for frame in 0..3 {
        if let Some(batch) = c.commit()
            && platform.apply(&batch, 2, 400.0)
        {
            c.set_scroll_offset(2, point(px(0.0), px(platform.y)), platform.applied);
        }
        assert_eq!(row_laid_out_at(&c, platform.y), at, "frame {frame}");
        assert_covered(&c, platform.y, 60.0);
        assert_eq!(waiting(&c) > 0, frame == 0);
        c.begin_mount_turn();
    }
    assert_eq!(waiting(&c), 0);
}

#[test]
fn a_filter_hands_cells_to_other_rows_without_showing_their_old_ones() {
    let (mut c, cells, _) = list(vec![]);
    c.begin_mount_turn();
    // Every row goes; the cells show the new rows at their indices.
    c.apply(Op::SetProp {
        id: 2,
        prop: Prop::Splice(0, 1000, 500),
    })
    .unwrap();
    change(&mut c, &cells, 60.0);
    c.commit();
    assert_covered(&c, 0.0, 60.0);
    assert!(waiting(&c) > 0);
    scroll(&mut c, 400.0);
    assert_covered(&c, 400.0, 60.0);
}

#[test]
fn pinned_rows_are_laid_out_at_once() {
    let (mut c, mut cells, mut next_id) = list(vec![Prop::StickyIndices(vec![0, 60])]);
    scroll(&mut c, 2000.0);
    while render_binds(&mut c, &mut next_id, &mut cells, 50.0) > 0 {
        c.commit();
    }
    while c.commit().is_some() {}
    let pinned = cell_showing(&c, 2, 0);
    c.begin_mount_turn();
    change(&mut c, &cells, 60.0);
    c.commit();
    assert!(waiting(&c) > 0);
    assert_eq!(c.measure(pinned).unwrap().frame.size.height, px(60.0));
    assert!(!c.nodes[c.key(pinned).unwrap() as usize].spare);
}

#[test]
fn an_inverted_list_shows_the_new_rows_at_its_end() {
    let (mut c, cells, _) = list(vec![Prop::Inverted(true)]);
    let end = |c: &Core<FakeEngine>| state(c).content_len() - 400.0;
    let y = end(&c);
    scroll(&mut c, y);
    c.begin_mount_turn();
    change(&mut c, &cells, 60.0);
    c.commit();
    assert!(waiting(&c) > 0);
    assert_covered(&c, state(&c).offset, 60.0);
    let y = state(&c).offset - 300.0;
    scroll(&mut c, y);
    assert_covered(&c, state(&c).offset, 60.0);
}

#[test]
fn a_measurement_and_a_test_driver_wait_for_nothing() {
    let (mut c, cells, _) = list(vec![]);
    c.begin_mount_turn();
    change(&mut c, &cells, 60.0);
    c.commit();
    assert!(waiting(&c) > 0);
    c.apply(Op::Command {
        id: cells[12],
        command: Command::Measure { call: 7 },
    })
    .unwrap();
    c.commit();
    assert_eq!(waiting(&c), 0);
    assert_eq!(c.measure(cells[12]).unwrap().frame.size.height, px(60.0));

    c.set_content_culling(false);
    change(&mut c, &cells, 70.0);
    c.commit();
    assert_eq!(waiting(&c), 0);
}

#[test]
fn a_focus_with_the_change_finds_its_row_shown() {
    let (mut c, cells, _) = list(vec![]);
    let row = cell_showing(&c, 2, 9);
    c.begin_mount_turn();
    change(&mut c, &cells, 60.0);
    c.apply(Op::Command {
        id: row,
        command: Command::Focus,
    })
    .unwrap();
    c.commit();
    assert_eq!(waiting(&c), 0);
    assert!(!c.nodes[c.key(row).unwrap() as usize].spare);
}

#[test]
fn a_held_text_leaves_nothing_to_the_node_that_takes_its_key() {
    let (mut c, cells, _) = list(vec![]);
    let cell = cell_showing(&c, 2, 12);
    let text = 9000;
    c.apply(Op::Create {
        id: text,
        tag: Tag::Text,
    })
    .unwrap();
    c.apply(Op::Insert {
        parent: cell,
        child: text,
        before: None,
    })
    .unwrap();
    c.commit();
    c.begin_mount_turn();
    change(&mut c, &cells, 60.0);
    c.apply(style_op(text, &[("fontSize", Number(20.0))]))
        .unwrap();
    c.commit();
    assert!(waiting(&c) > 0);
    let key = c.key(text).unwrap();
    assert!(c.pending_text.contains(&key));
    // The text goes, and an input in sight takes its key.
    c.apply(Op::Remove {
        parent: cell,
        child: text,
    })
    .unwrap();
    c.apply(Op::Release { id: text }).unwrap();
    c.apply(Op::Create {
        id: 9001,
        tag: Tag::Input,
    })
    .unwrap();
    assert_eq!(c.key(9001).unwrap(), key);
    c.apply(Op::Insert {
        parent: ROOT_ID,
        child: 9001,
        before: None,
    })
    .unwrap();
    let batch = c.commit().unwrap();
    assert!(!(batch.items.iter()).any(|i| matches!(i, MountItem::Text { id: 9001, .. })));
}
