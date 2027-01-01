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
        let op = Op::Listen {
            id,
            event: EventKind::Press,
            enabled: true,
        };
        apply(&mut self.core, vec![op]);
        let at = self.order.iter().position(|(i, _)| *i == id).unwrap();
        self.order[at].1 = Some(false);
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
