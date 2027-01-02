//! The stops of Tab beside the focus have views wherever they are.

use super::*;
use crate::tailwind::state::FOCUSED;

/// A tree built by hand: what the walk of `tab_beside.rs` is checked against.
struct Built {
    core: Core<FakeEngine>,
    next: NodeId,
    /// Every view in the app's order, whether a field or another stop.
    order: Vec<(NodeId, Option<bool>)>,
}

impl Built {
    fn new() -> Self {
        let mut built = Self {
            core: core(),
            next: 2,
            order: Vec::new(),
        };
        // What Tab comes to past the end.
        built.field(ROOT_ID);
        built
    }

    fn add(&mut self, parent: NodeId, tag: Tag, height: Option<f32>) -> NodeId {
        let id = self.next;
        self.next += 2;
        let mut ops = vec![Op::Create { id, tag }];
        if let Some(height) = height {
            ops.push(style_op(id, &[("height", StyleValue::Number(height))]));
        }
        ops.push(Op::Insert {
            parent,
            child: id,
            before: None,
        });
        apply(&mut self.core, ops);
        self.order.push((id, None));
        id
    }

    fn field(&mut self, parent: NodeId) -> NodeId {
        let id = self.add(parent, Tag::Input, Some(40.0));
        self.order.last_mut().unwrap().1 = Some(true);
        id
    }

    fn press(&mut self, id: NodeId) {
        self.press_any(id);
        let at = self.order.iter().position(|(i, _)| *i == id).unwrap();
        self.order[at].1 = Some(false);
    }

    /// [`Self::press`] for a view that is not in [`Self::order`].
    fn press_any(&mut self, id: NodeId) {
        let op = Op::Listen {
            id,
            event: EventKind::Press,
            enabled: true,
        };
        apply(&mut self.core, vec![op]);
    }

    fn settle(&mut self) {
        for _ in 0..200 {
            self.core.commit();
            if !self.core.has_paced_mounts() {
                return;
            }
        }
        panic!("views still wait");
    }

    fn focus(&mut self, id: NodeId) {
        self.core.set_states(id, FOCUSED);
        self.settle();
    }

    fn blur(&mut self, id: NodeId) {
        self.core.set_states(id, 0);
        self.settle();
    }

    fn scroll(&mut self, id: NodeId, y: f32) {
        self.core
            .set_scroll_offset(id, point(Points::ZERO, Points(y)), 0);
        self.settle();
    }

    fn made(&self, id: NodeId) -> bool {
        self.core.nodes[self.core.key(id).unwrap() as usize].created
    }

    /// The nearest stop beside `id` and the nearest field, on one side.
    fn beside(&self, id: NodeId, forward: bool) -> [Option<NodeId>; 2] {
        let at = self.order.iter().position(|(i, _)| *i == id).unwrap();
        let side: Vec<_> = if forward {
            self.order[at + 1..].iter().collect()
        } else {
            self.order[..at].iter().rev().collect()
        };
        let find = |field_only: bool| {
            (side.iter())
                .find(|(_, stop)| *stop == Some(true) || (!field_only && *stop == Some(false)))
                .map(|(id, _)| *id)
        };
        [find(false), find(true)]
    }
}

#[test]
fn the_fields_beside_the_focus_are_made_and_nothing_between_them() {
    let mut b = Built::new();
    let form = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.field(form);
    let gap = b.add(form, Tag::View, Some(3000.0));
    let section = b.add(form, Tag::View, None);
    let middle = b.field(section);
    let rest = b.add(form, Tag::View, Some(3000.0));
    let last = b.field(form);
    b.settle();
    assert!(!b.made(middle) && !b.made(last));
    b.focus(first);
    assert!(b.made(middle), "the next field");
    assert!(!b.made(rest) && !b.made(last), "what is past it waits");
    // Tab gets there and the platform scrolls it into view.
    b.blur(first);
    b.focus(middle);
    b.scroll(form, 3000.0);
    assert!(b.made(last));
    // What the scroll view gave up stays so.
    assert!(!b.made(gap) || b.made(first));
}

#[test]
fn a_field_that_comes_while_the_focus_stays_is_made() {
    let mut b = Built::new();
    let form = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.field(form);
    b.add(form, Tag::View, Some(3000.0));
    b.focus(first);
    let late = b.field(form);
    b.settle();
    assert!(b.made(late));
    // It goes, and the one after it is next.
    b.add(form, Tag::View, Some(3000.0));
    let later = b.field(form);
    b.settle();
    assert!(!b.made(later));
    apply(
        &mut b.core,
        vec![Op::Remove {
            parent: form,
            child: late,
        }],
    );
    apply(&mut b.core, vec![Op::Release { id: late }]);
    b.settle();
    assert!(b.made(later));
}

#[test]
fn a_field_that_comes_in_a_section_is_made() {
    let mut b = Built::new();
    let form = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.field(form);
    for _ in 0..100 {
        b.add(form, Tag::View, Some(50.0));
    }
    b.focus(first);
    let section = b.add(form, Tag::View, None);
    let row = b.add(section, Tag::View, None);
    let late = b.field(row);
    b.add(form, Tag::View, Some(50.0));
    b.settle();
    assert!(b.made(late));
}

#[test]
fn a_pressable_beside_the_focus_stays_while_the_user_scrolls_away() {
    let mut b = Built::new();
    let page = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.add(page, Tag::View, Some(40.0));
    b.press(first);
    let second = b.add(page, Tag::View, Some(40.0));
    b.press(second);
    let third = b.add(page, Tag::View, Some(40.0));
    b.press(third);
    b.add(page, Tag::View, Some(9000.0));
    // All stops have views as the focus comes.
    b.settle();
    assert!(b.made(third));
    b.focus(first);
    b.scroll(page, 8000.0);
    assert!(b.made(first) && b.made(second));
    assert!(!b.made(third), "only the one beside it");
    b.blur(first);
    b.scroll(page, 7000.0);
    assert!(!b.made(second), "the focus left");
}

#[test]
fn a_link_in_another_span_is_made_again_beside_the_focus() {
    let mut b = Built::new();
    let page = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.field(page);
    let text = b.add(page, Tag::Text, Some(40.0));
    let bold = b.add(text, Tag::Text, None);
    let link = b.add(bold, Tag::Text, None);
    b.press(link);
    b.add(page, Tag::View, Some(9000.0));
    // All stops have views as the focus comes and goes, until the text with
    // the link is out of sight.
    b.settle();
    b.focus(first);
    b.blur(first);
    assert!(b.made(text));
    b.scroll(page, 8000.0);
    assert!(!b.made(text));
    b.focus(first);
    assert!(b.made(text));
}

#[test]
fn disabled_and_hidden_stops_are_passed_over() {
    let mut b = Built::new();
    let form = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.field(form);
    b.add(form, Tag::View, Some(3000.0));
    let group = b.add(form, Tag::View, None);
    let off = b.field(group);
    let last = b.field(form);
    b.add(form, Tag::View, Some(3000.0));
    apply(
        &mut b.core,
        vec![Op::SetProp {
            id: group,
            prop: Prop::Native(NativeProp::Disabled(true)),
        }],
    );
    b.focus(first);
    assert!(!b.made(off) && b.made(last));
    // Enabled again, it is next.
    apply(
        &mut b.core,
        vec![Op::SetProp {
            id: group,
            prop: Prop::Native(NativeProp::Disabled(false)),
        }],
    );
    b.settle();
    assert!(b.made(off));
}

#[test]
fn the_stops_beside_any_focus_are_made_in_random_trees() {
    let mut seed = 0x9e37_79b9u32;
    let mut random = move |below: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % below
    };
    let mut unmade_before = 0;
    for _ in 0..60 {
        let mut b = Built::new();
        let outer = b.add(ROOT_ID, Tag::Scroll, Some(200.0));
        let mut parents = vec![outer, outer, ROOT_ID];
        for _ in 0..40 {
            // Under the last views, so that the order is the tree's.
            let depth = random(parents.len() as u32) as usize;
            parents.truncate(depth.max(1) + 1);
            let parent = *parents.last().unwrap();
            // Put after everything: only in a view that is last itself.
            if !is_last(&b.core, parent) {
                continue;
            }
            match random(8) {
                0 | 1 => {
                    b.field(parent);
                }
                2 => {
                    let id = b.add(parent, Tag::View, Some(40.0));
                    b.press(id);
                }
                3 => parents.push(b.add(parent, Tag::View, None)),
                4 => parents.push(b.add(parent, Tag::Scroll, Some(150.0))),
                5 => {
                    let id = b.add(parent, Tag::View, None);
                    b.press(id);
                    parents.push(id);
                }
                _ => {
                    b.add(parent, Tag::View, Some(200.0 + random(2000) as f32));
                }
            }
        }
        b.settle();
        let stops: Vec<_> = (b.order.iter())
            .filter(|(_, stop)| stop.is_some())
            .map(|(id, _)| *id)
            .collect();
        for _ in 0..stops.len().min(12) {
            let id = stops[random(stops.len() as u32) as usize];
            if !b.made(id) {
                continue;
            }
            let wanted: Vec<_> = [true, false]
                .into_iter()
                .flat_map(|forward| b.beside(id, forward))
                .flatten()
                .collect();
            unmade_before += wanted.iter().filter(|&&id| !b.made(id)).count();
            b.focus(id);
            for &at in &wanted {
                assert!(b.made(at), "{at} beside {id} in {:?}", b.order);
            }
            b.scroll(outer, random(8000) as f32);
            for &at in &wanted {
                assert!(b.made(at), "{at} beside {id} after a scroll");
            }
            b.blur(id);
        }
    }
    assert!(unmade_before > 100, "{unmade_before} had to be made");
}

#[test]
fn a_stop_that_hides_or_takes_no_focus_makes_way_for_the_next() {
    let hide = |id, hidden: bool| {
        let display = if hidden { "none" } else { "flex" };
        style_op(id, &[("display", StyleValue::Str(display))])
    };
    let focusable = |id, focusable| Op::SetProp {
        id,
        prop: Prop::Focusable(focusable),
    };
    let mut b = Built::new();
    let form = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.field(form);
    b.add(form, Tag::View, Some(3000.0));
    let section = b.add(form, Tag::View, None);
    b.field(section);
    b.add(form, Tag::View, Some(3000.0));
    let second = b.field(form);
    b.add(form, Tag::View, Some(3000.0));
    let third = b.field(form);
    b.settle();
    b.focus(first);
    assert!(!b.made(second));
    apply(&mut b.core, vec![hide(section, true)]);
    b.settle();
    assert!(b.made(second) && !b.made(third));
    apply(&mut b.core, vec![focusable(second, Some(false))]);
    b.settle();
    assert!(b.made(third));
}

#[test]
fn from_the_last_stop_the_first_is_next() {
    let mut b = Built::new();
    let first = b.order[0].0;
    let page = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    for _ in 0..2 {
        b.add(page, Tag::View, Some(3000.0));
        b.field(page);
    }
    b.add(page, Tag::View, Some(3000.0));
    let last = b.field(page);
    b.settle();
    assert!(!b.made(last));
    b.focus(first);
    assert!(b.made(last), "Shift+Tab from the first one");
}

/// The native order of `parent`'s children, as the mount items put it.
#[derive(Default)]
struct Native(std::collections::HashMap<NodeId, Vec<NodeId>>);

impl Native {
    fn take(&mut self, batch: Option<MountBatch>) {
        for item in batch.into_iter().flat_map(|b| b.items) {
            match item {
                MountItem::Insert {
                    parent,
                    child,
                    before,
                } => {
                    self.0.values_mut().for_each(|c| c.retain(|&i| i != child));
                    let children = self.0.entry(parent).or_default();
                    let at = before.map_or(children.len(), |b| {
                        children.iter().position(|&i| i == b).expect("a sibling")
                    });
                    children.insert(at, child);
                }
                MountItem::Remove { id } | MountItem::Delete { id } => {
                    self.0.values_mut().for_each(|c| c.retain(|&i| i != id));
                }
                _ => {}
            }
        }
    }
}

#[test]
fn a_long_column_keeps_its_order_and_its_cost_around_a_stop_made_far_away() {
    let mut seed = 7u32;
    let mut random = move |below: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (seed >> 16) % below
    };
    for round in 0..30 {
        let mut c = core();
        let mut native = Native::default();
        let mut ops = vec![
            Op::Create {
                id: 2,
                tag: Tag::Scroll,
            },
            style_op(2, &[("height", StyleValue::Number(200.0))]),
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ];
        ops.extend(child_view(4, 2, 40.0, &[]));
        apply(&mut c, ops);
        apply(
            &mut c,
            vec![style_op(4, &[("height", StyleValue::Str("auto"))])],
        );
        // 300 rows, some of them stops or ranked above the others.
        let mut next = 10;
        let mut stops = Vec::new();
        for i in 0..300 {
            let raised = [("zIndex", StyleValue::Number(1.0))];
            let style: &[_] = if random(40) == 0 { &raised } else { &[] };
            apply(&mut c, child_view(next, 4, 40.0, style));
            if i == 0 || random(60) == 0 {
                let mut ops = vec![Op::Listen {
                    id: next,
                    event: EventKind::Press,
                    enabled: true,
                }];
                if random(2) == 0 {
                    // A field in the row, which then stays made.
                    ops = child_view(next + 1, next, 20.0, &[]);
                    ops[0] = Op::Create {
                        id: next + 1,
                        tag: Tag::Input,
                    };
                }
                apply(&mut c, ops);
                stops.push(next);
            }
            next += 2;
        }
        let mut focus = None;
        for step in 0..60 {
            match random(6) {
                0 => {
                    if let Some(id) = focus.take() {
                        c.set_states(id, 0);
                    }
                    let id = stops[random(stops.len() as u32) as usize];
                    if step % 3 != 0 && c.nodes[c.key(id).unwrap() as usize].created {
                        c.set_states(id, FOCUSED);
                        focus = Some(id);
                    }
                }
                1 => {
                    // A row comes somewhere.
                    let children = &c.nodes[c.key(4).unwrap() as usize].children;
                    let before = children[random(children.len() as u32) as usize];
                    let before = Some(c.nodes[before as usize].id);
                    let mut ops = child_view(next, 4, 40.0, &[]);
                    ops[2] = Op::Insert {
                        parent: 4,
                        child: next,
                        before,
                    };
                    apply(&mut c, ops);
                    next += 2;
                }
                2 if stops.len() > 2 => {
                    // A stop goes, and a row put in may take its place.
                    let id = stops.swap_remove(random(stops.len() as u32) as usize);
                    if focus == Some(id) {
                        focus = None;
                    }
                    let inner = c.key(id + 1).is_ok();
                    let mut ops = vec![
                        Op::Remove {
                            parent: 4,
                            child: id,
                        },
                        Op::Release { id },
                    ];
                    if inner {
                        ops.push(Op::Release { id: id + 1 });
                    }
                    ops.extend(child_view(next, 4, 40.0, &[]));
                    apply(&mut c, ops);
                    next += 2;
                }
                _ => {
                    let y = random(12_000) as f32;
                    c.set_scroll_offset(2, point(Points::ZERO, Points(y)), 0);
                }
            }
            native.take(c.commit());
            native.take(c.commit());
            let parent = &c.nodes[c.key(4).unwrap() as usize];
            let mut made: Vec<_> = (parent.children.iter())
                .map(|&k| &c.nodes[k as usize])
                .filter(|n| n.created)
                .collect();
            made.sort_by_key(|n| n.stack_rank());
            let made: Vec<_> = made.iter().map(|n| n.id).collect();
            assert_eq!(native.0[&4], made, "round {round}, step {step}");
            // What the viewport shows, twice its height around, and stops.
            assert!(made.len() < 100, "{} made", made.len());
        }
    }
}

/// Whether nothing comes after the end of `id` in the tree.
fn is_last(c: &Core<FakeEngine>, id: NodeId) -> bool {
    let mut key = c.key(id).unwrap();
    while c.nodes[key as usize].parent != NO_KEY {
        let parent = c.nodes[key as usize].parent;
        if c.nodes[parent as usize].children.last() != Some(&key) {
            return false;
        }
        key = parent;
    }
    true
}

impl Built {
    /// A form with fields 3,000 pt from each other.
    fn far_fields<const N: usize>(&mut self) -> (NodeId, [NodeId; N]) {
        let form = self.add(ROOT_ID, Tag::Scroll, Some(100.0));
        let fields = std::array::from_fn(|_| {
            let field = self.field(form);
            self.add(form, Tag::View, Some(3000.0));
            field
        });
        self.settle();
        (form, fields)
    }

    fn put(&mut self, parent: NodeId, child: NodeId, before: Option<NodeId>) {
        let op = Op::Insert {
            parent,
            child,
            before,
        };
        apply(&mut self.core, vec![op]);
        self.settle();
    }
}

#[test]
fn a_focus_that_moves_has_the_fields_beside_its_new_place_made() {
    let mut b = Built::new();
    let (form, [first, _, third, fourth, _]) = b.far_fields();
    b.focus(first);
    assert!(!b.made(third) && !b.made(fourth));
    b.put(form, first, Some(fourth));
    assert!(b.made(third) && b.made(fourth));
}

#[test]
fn a_field_beside_the_focus_that_moves_away_makes_way_for_the_next() {
    // Alone, and in a section around it.
    for around in [false, true] {
        let mut b = Built::new();
        let (form, [first, second, third, _]) = b.far_fields();
        let mut moved = second;
        if around {
            moved = b.add(form, Tag::View, None);
            b.put(form, moved, Some(third));
            b.put(moved, second, None);
        }
        b.focus(first);
        assert!(b.made(second) && !b.made(third));
        b.put(form, moved, None);
        assert!(b.made(third), "around: {around}");
    }
}

#[test]
fn a_field_beside_the_focus_that_turns_read_only_makes_way_for_the_next() {
    let mut b = Built::new();
    let (_, [first, second, third, _]) = b.far_fields();
    b.focus(first);
    assert!(!b.made(third));
    let op = Op::SetProp {
        id: second,
        prop: Prop::Readonly(true),
    };
    apply(&mut b.core, vec![op]);
    b.settle();
    assert!(b.made(third));
}

#[test]
fn a_pressable_put_beside_the_focus_stays_while_the_user_scrolls_away() {
    // From near the focus or far from it; moved at once, taken out first, or
    // put in a new view.
    for (far, out, wrap) in [
        (false, false, false),
        (false, true, false),
        (false, true, true),
        (true, false, false),
        (true, true, false),
        (true, true, true),
    ] {
        let mut b = Built::new();
        let page = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
        let button = |b: &mut Built| {
            let row = b.add(page, Tag::View, None);
            let id = b.add(row, Tag::View, Some(20.0));
            b.press(id);
            (row, id)
        };
        let (_, first) = button(&mut b);
        let (next, _) = button(&mut b);
        let near = button(&mut b);
        b.add(page, Tag::View, Some(9000.0));
        let away = button(&mut b);
        b.add(page, Tag::View, Some(9000.0));
        button(&mut b);
        b.settle();
        b.focus(first);
        let (row, id) = if far { away } else { near };
        assert_eq!(b.made(id), !far);
        if out {
            let op = Op::Remove {
                parent: page,
                child: row,
            };
            apply(&mut b.core, vec![op]);
            b.settle();
        }
        let op = |parent, child, before| Op::Insert {
            parent,
            child,
            before,
        };
        let ops = if wrap {
            let around = b.next;
            b.next += 2;
            vec![
                Op::Create {
                    id: around,
                    tag: Tag::View,
                },
                op(around, row, None),
                op(page, around, Some(next)),
            ]
        } else {
            vec![op(page, row, Some(next))]
        };
        apply(&mut b.core, ops);
        b.settle();
        b.scroll(page, 9000.0);
        assert!(b.made(id), "far: {far}, out: {out}, wrap: {wrap}");
    }
}

#[test]
fn a_pressable_that_comes_beside_the_focus_stays_while_the_user_scrolls_away() {
    let mut b = Built::new();
    let page = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.add(page, Tag::View, Some(40.0));
    b.press(first);
    let old = b.add(page, Tag::View, Some(40.0));
    b.press(old);
    b.add(page, Tag::View, Some(9000.0));
    b.settle();
    b.focus(first);
    let id = b.next;
    b.next += 2;
    let mut ops = child_view(id, page, 40.0, &[]);
    if let Some(Op::Insert { before, .. }) = ops.last_mut() {
        *before = Some(old);
    }
    apply(&mut b.core, ops);
    b.press_any(id);
    b.settle();
    b.scroll(page, 8000.0);
    assert!(b.made(id));
}

#[test]
fn a_part_moved_while_what_left_it_is_still_listed_is_gone_through() {
    let mut b = Built::new();
    let page = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.add(page, Tag::View, Some(40.0));
    b.press(first);
    let part = b.add(page, Tag::View, None);
    let rows: Vec<_> = (0..40).map(|_| b.add(part, Tag::View, Some(1.0))).collect();
    b.settle();
    b.focus(first);
    // All in one commit: the part forgets its rows only after the move.
    let mut ops = Vec::new();
    for &child in &rows[..39] {
        ops.push(Op::Remove {
            parent: part,
            child,
        });
        ops.push(Op::Release { id: child });
    }
    ops.push(Op::Insert {
        parent: page,
        child: part,
        before: Some(first),
    });
    apply(&mut b.core, ops);
    b.settle();
    assert!(b.made(rows[39]));
}

#[test]
fn a_field_put_back_in_a_section_far_away_is_made() {
    let mut b = Built::new();
    let form = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.field(form);
    b.add(form, Tag::View, Some(3000.0));
    let section = b.add(form, Tag::View, None);
    b.add(section, Tag::View, Some(3000.0));
    let third = b.field(form);
    b.add(form, Tag::View, Some(3000.0));
    let second = b.field(form);
    b.add(form, Tag::View, Some(3000.0));
    b.field(form);
    b.settle();
    b.focus(first);
    assert!(b.made(third) && !b.made(second));
    let op = Op::Remove {
        parent: form,
        child: second,
    };
    apply(&mut b.core, vec![op]);
    b.settle();
    b.put(section, second, None);
    assert!(b.made(second));
}

#[test]
fn a_link_beside_the_focus_that_is_taken_out_makes_way_for_the_next_stop() {
    let mut b = Built::new();
    let page = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.add(page, Tag::View, Some(40.0));
    b.press(first);
    b.add(page, Tag::View, Some(3000.0));
    let text = b.add(page, Tag::Text, Some(40.0));
    let link = b.add(text, Tag::Text, None);
    b.press(link);
    b.add(page, Tag::View, Some(3000.0));
    let next = b.add(page, Tag::View, Some(40.0));
    b.press(next);
    b.add(page, Tag::View, Some(3000.0));
    b.settle();
    b.focus(first);
    assert!(b.made(text) && !b.made(next));
    let op = Op::Remove {
        parent: text,
        child: link,
    };
    apply(&mut b.core, vec![op]);
    b.settle();
    assert!(b.made(next));
}

#[test]
fn a_field_that_moves_while_the_focus_is_away_makes_way_for_the_next() {
    let mut b = Built::new();
    let (form, [first, second, third, _]) = b.far_fields();
    b.focus(first);
    assert!(!b.made(third));
    // It leaves and comes back before the next commit.
    b.core.set_states(first, 0);
    let op = Op::Insert {
        parent: form,
        child: second,
        before: None,
    };
    apply(&mut b.core, vec![op]);
    b.focus(first);
    assert!(b.made(third));
}

#[test]
fn a_pressable_that_comes_back_in_a_new_view_stays_while_the_user_scrolls_away() {
    let mut b = Built::new();
    let page = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let [first, next, moved] = std::array::from_fn(|_| {
        let id = b.add(page, Tag::View, Some(20.0));
        b.press(id);
        id
    });
    b.add(page, Tag::View, Some(9000.0));
    let last = b.add(page, Tag::View, Some(20.0));
    b.press(last);
    b.settle();
    b.focus(first);
    let op = Op::Remove {
        parent: page,
        child: moved,
    };
    apply(&mut b.core, vec![op]);
    b.settle();
    // The view around it is out of the tree for a commit.
    let around = b.next;
    b.next += 2;
    let op = Op::Create {
        id: around,
        tag: Tag::View,
    };
    apply(&mut b.core, vec![op]);
    b.put(around, moved, None);
    b.put(page, around, Some(next));
    b.scroll(page, 8900.0);
    assert!(b.made(moved));
}

#[test]
fn a_button_that_comes_on_screen_is_looked_for_once_culling_gives_it_up() {
    let mut b = Built::new();
    let page = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.add(page, Tag::View, Some(20.0));
    b.press(first);
    let row = b.add(page, Tag::View, Some(20.0));
    b.add(page, Tag::View, Some(9000.0));
    let last = b.add(page, Tag::View, Some(20.0));
    b.press(last);
    b.settle();
    b.focus(first);
    // A look would fill it again.
    b.core.tab_beside.kept.clear();
    // In a part made before it is put there, as a table's cells are.
    let (around, id) = (b.next, b.next + 2);
    b.next += 4;
    let mut ops = vec![Op::Create {
        id: around,
        tag: Tag::View,
    }];
    ops.extend(child_view(id, around, 10.0, &[]));
    apply(&mut b.core, ops);
    b.press_any(id);
    let op = Op::Insert {
        parent: row,
        child: around,
        before: None,
    };
    apply(&mut b.core, vec![op]);
    b.settle();
    assert!(b.made(id));
    assert!(b.core.tab_beside.kept.is_empty());
    b.scroll(page, 8000.0);
    assert!(b.made(id));
    assert!(!b.core.tab_beside.kept.is_empty());
}

#[test]
fn a_view_that_is_pressed_later_is_looked_for_once_culling_gives_it_up() {
    let mut b = Built::new();
    let page = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.add(page, Tag::View, Some(20.0));
    b.press(first);
    let next = b.add(page, Tag::View, Some(20.0));
    b.add(page, Tag::View, Some(9000.0));
    let last = b.add(page, Tag::View, Some(20.0));
    b.press(last);
    b.settle();
    b.focus(first);
    assert!(b.made(next) && b.made(last));
    b.press_any(next);
    b.settle();
    b.scroll(page, 8000.0);
    assert!(b.made(next));
}

#[test]
fn a_stop_put_beside_the_focus_after_a_commit_without_a_place_is_made() {
    for tag in [Tag::View, Tag::Input] {
        let mut b = Built::new();
        let page = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
        let first = b.add(page, Tag::View, Some(20.0));
        b.press(first);
        b.add(page, Tag::View, Some(3000.0));
        let section = b.add(page, Tag::View, Some(20.0));
        b.add(page, Tag::View, Some(3000.0));
        let last = b.add(page, Tag::Input, Some(20.0));
        b.add(page, Tag::View, Some(3000.0));
        b.settle();
        b.focus(first);
        assert!(b.made(last) && !b.made(section));
        let id = b.next;
        b.next += 1;
        apply(&mut b.core, vec![Op::Create { id, tag }]);
        b.press_any(id);
        b.settle();
        let op = Op::Insert {
            parent: section,
            child: id,
            before: None,
        };
        apply(&mut b.core, vec![op]);
        b.settle();
        assert!(b.made(id));
    }
}

#[test]
fn a_row_not_rendered_yet_is_asked_for_as_it_moves_beside_the_focus() {
    let mut b = Built::new();
    let page = b.add(ROOT_ID, Tag::Scroll, Some(100.0));
    let first = b.add(page, Tag::View, Some(20.0));
    b.press(first);
    b.add(page, Tag::View, Some(3000.0));
    let last = b.add(page, Tag::View, Some(20.0));
    b.press(last);
    b.add(page, Tag::View, Some(3000.0));
    let field = b.field(page);
    b.add(page, Tag::View, Some(3000.0));
    let row = b.next;
    b.next += 2;
    let insert = |before| Op::Insert {
        parent: page,
        child: row,
        before,
    };
    let create = Op::Create {
        id: row,
        tag: Tag::View,
    };
    apply(
        &mut b.core,
        vec![create, Op::Placeholder { id: row }, insert(Some(field))],
    );
    b.settle();
    b.focus(first);
    let asked = |b: &Built| b.core.nodes[b.core.key(row).unwrap() as usize].row_asked;
    assert!(b.made(last) && !asked(&b));
    apply(&mut b.core, vec![insert(Some(last))]);
    b.settle();
    assert!(asked(&b));
}

#[test]
fn a_field_beside_the_focus_put_in_a_part_off_the_page_makes_way_for_the_next() {
    let mut b = Built::new();
    let (form, [first, second, third, _]) = b.far_fields();
    b.focus(first);
    assert!(b.made(second) && !b.made(third));
    let part = b.next;
    b.next += 2;
    let op = Op::Create {
        id: part,
        tag: Tag::View,
    };
    apply(&mut b.core, vec![op]);
    b.put(part, second, None);
    assert!(b.made(third));
    // It is the next one again once the part is put there.
    b.put(form, part, Some(third));
    assert!(b.made(second));
}
