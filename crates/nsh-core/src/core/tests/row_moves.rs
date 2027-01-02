//! Rows lifted out of one `each` for another (`core/row_moves.rs`): the blocks of a
//! document that go into a list or come out of one.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use rustc_hash::FxHashMap;

use super::*;
use crate::{
    element::{__each_on, Root, RowShelf},
    prelude::*,
};

/// Two lists on a shelf, the second further in and in a view that can go.
#[derive(Clone)]
struct Lists {
    shelf: Rc<RowShelf<u32, u32>>,
    upper: Signal<Vec<u32>>,
    lower: Signal<Vec<u32>>,
    shown: Signal<bool>,
}

thread_local! {
    static LISTS: RefCell<Option<Lists>> = const { RefCell::new(None) };
    static MADE: Cell<u32> = const { Cell::new(0) };
    static GONE: Cell<u32> = const { Cell::new(0) };
    /// The items of the rows, by key: signals made in them.
    static ITEMS: RefCell<FxHashMap<u32, ReadSignal<u32>>> = RefCell::default();
}

fn row(item: ReadSignal<u32>, _: ReadSignal<usize>) -> impl IntoElement + use<> {
    MADE.set(MADE.get() + 1);
    cleanup(|| GONE.set(GONE.get() + 1));
    ITEMS.with_borrow_mut(|items| items.insert(item.get_untracked(), item));
    view()
        .test_id(&format!("row-{}", item.get_untracked()))
        .h(px(10.0))
}

#[component]
fn TwoLists() -> impl IntoElement {
    let lists = Lists {
        shelf: Rc::default(),
        upper: signal(vec![1, 2, 3]),
        lower: signal(vec![4]),
        shown: signal(true),
    };
    LISTS.set(Some(lists.clone()));
    let shelf = lists.shelf.clone();
    view()
        .child(view().child(__each_on(&lists.shelf, lists.upper, |key| *key, row)))
        .child(when(lists.shown, move || {
            view()
                .ps(px(20.0))
                .pt(px(5.0))
                .child(__each_on(&shelf, lists.lower, |key| *key, row))
        }))
}

fn mounted() -> (Core<FakeEngine>, Lists) {
    MADE.set(0);
    GONE.set(0);
    let mut c = core();
    c.mount_root(&Root::new::<TwoLists>(|| ()));
    c.commit().unwrap();
    (c, LISTS.take().unwrap())
}

fn view_of(c: &Core<FakeEngine>, test_id: &str) -> Option<NodeId> {
    c.nodes.iter().find_map(|(_, node)| {
        let props = node.props.as_ref()?;
        (props.test_id.as_deref() == Some(test_id)).then_some(node.id)
    })
}

/// Lifts the row of `key` out of the list it is in. Whether it was there.
fn lift(shelf: &RowShelf<u32, u32>, key: u32) -> bool {
    let item = ITEMS.with_borrow(|items| items[&key]);
    shelf.lift([(key, item)]).contains(&key)
}

/// Lifts row 2 of the upper list, which then goes, and has `then` change the
/// rest before the commit.
fn lifted(c: &mut Core<FakeEngine>, lists: &Lists, then: impl FnOnce()) -> MountBatch {
    {
        let _entered = c.components.runtime.enter();
        assert!(lift(&lists.shelf, 2));
        lists.upper.set(vec![1, 3]);
        then();
    }
    c.commit().unwrap()
}

fn animated(c: &mut Core<FakeEngine>) {
    let command = Command::LayoutAnimation(crate::LayoutAnimation {
        update: Some(crate::LayoutTransition::new(
            crate::LayoutCurve::EaseOut,
            200.0,
        )),
        ..Default::default()
    });
    apply(
        c,
        vec![Op::Command {
            id: ROOT_ID,
            command,
        }],
    );
}

/// The frames of `id` the batch gives, with whether each is animated.
fn frames(batch: &MountBatch, id: NodeId) -> Vec<(f32, f32, bool)> {
    let mut animates = false;
    let mut out = Vec::new();
    for item in &batch.items {
        match item {
            MountItem::LayoutAnimation(animation) => animates = animation.update.is_some(),
            MountItem::Frame { id: of, frame } if *of == id => {
                out.push((frame.origin.x.0, frame.origin.y.0, animates));
            }
            _ => {}
        }
    }
    out
}

fn deletes(batch: &MountBatch, id: NodeId) -> bool {
    (batch.items.iter()).any(|item| matches!(item, MountItem::Delete { id: of } if *of == id))
}

#[test]
fn a_row_goes_to_the_other_list_with_its_view() {
    let (mut c, lists) = mounted();
    let (made, view) = (MADE.get(), view_of(&c, "row-2").unwrap());
    let lower = lists.lower;
    let batch = lifted(&mut c, &lists, || lower.set(vec![4, 2]));
    assert_eq!(view_of(&c, "row-2"), Some(view));
    assert_eq!((MADE.get(), GONE.get()), (made, 0));
    assert!(!deletes(&batch, view));
    // Where it goes, once: nothing animates.
    assert_eq!(frames(&batch, view), [(20.0, 15.0, false)]);
    assert!(!(batch.items.iter()).any(|i| matches!(i, MountItem::LayoutAnimation(_))));
}

#[test]
fn a_row_goes_from_where_it_showed_when_the_layout_animates() {
    let (mut c, lists) = mounted();
    let view = view_of(&c, "row-2").unwrap();
    animated(&mut c);
    let lower = lists.lower;
    let batch = lifted(&mut c, &lists, || lower.set(vec![4, 2]));
    // It was 10 down. The view of the lower list goes from 30 down to 20, so
    // that is 20 up in it as the animation starts.
    assert_eq!(
        frames(&batch, view),
        [(0.0, -20.0, false), (20.0, 15.0, true)]
    );
}

#[test]
fn a_row_no_list_takes_goes() {
    let (mut c, lists) = mounted();
    let view = view_of(&c, "row-2").unwrap();
    let batch = lifted(&mut c, &lists, || {});
    assert!(deletes(&batch, view));
    assert_eq!(view_of(&c, "row-2"), None);
    assert_eq!(GONE.get(), 1);
}

#[test]
fn a_row_goes_with_the_list_that_took_it_in_the_same_commit() {
    let (mut c, lists) = mounted();
    let view = view_of(&c, "row-2").unwrap();
    animated(&mut c);
    {
        let _entered = c.components.runtime.enter();
        assert!(lift(&lists.shelf, 2));
        lists.upper.set(vec![1, 3]);
        lists.lower.set(vec![4, 2]);
    }
    let entered = c.components.runtime.enter();
    c.drain_views();
    drop(entered);
    assert_eq!(view_of(&c, "row-2"), Some(view));
    {
        let _entered = c.components.runtime.enter();
        lists.shown.set(false);
    }
    let batch = c.commit().unwrap();
    assert!(deletes(&batch, view));
    assert_eq!(view_of(&c, "row-2"), None);
    assert_eq!(GONE.get(), 2);
    assert!(frames(&batch, view).is_empty());
}

#[test]
fn a_row_taken_back_and_forth_in_one_commit_stays() {
    let (mut c, lists) = mounted();
    let view = view_of(&c, "row-2").unwrap();
    animated(&mut c);
    let (upper, lower, shelf) = (lists.upper, lists.lower, lists.shelf.clone());
    let batch = lifted(&mut c, &lists, || {
        lower.set(vec![4, 2]);
        assert!(lift(&shelf, 2));
        lower.set(vec![4]);
        upper.set(vec![1, 2, 3]);
    });
    assert_eq!(view_of(&c, "row-2"), Some(view));
    assert_eq!(GONE.get(), 0);
    assert!(!deletes(&batch, view));
}

#[test]
fn a_row_goes_on_to_other_lists_from_the_one_that_took_it() {
    let (mut c, lists) = mounted();
    let view = view_of(&c, "row-2").unwrap();
    let (upper, lower) = (lists.upper, lists.lower);
    lifted(&mut c, &lists, || lower.set(vec![4, 2]));
    // Back where it came from, in a commit of its own.
    {
        let _entered = c.components.runtime.enter();
        assert!(lift(&lists.shelf, 2));
        lower.set(vec![4]);
        upper.set(vec![2, 1, 3]);
    }
    let batch = c.commit().unwrap();
    assert_eq!(view_of(&c, "row-2"), Some(view));
    assert_eq!(GONE.get(), 0);
    assert!(!deletes(&batch, view));
    // Of the list that has it now, it stays when the other goes.
    {
        let _entered = c.components.runtime.enter();
        lists.shown.set(false);
    }
    c.commit().unwrap();
    assert_eq!(view_of(&c, "row-2"), Some(view));
    assert_eq!(GONE.get(), 1);
}

#[test]
fn a_row_that_is_gone_or_of_another_shelf_is_not_lifted() {
    let (mut c, lists) = mounted();
    let view = view_of(&c, "row-4").unwrap();
    {
        let _entered = c.components.runtime.enter();
        assert!(!lift(&RowShelf::default(), 2));
        lists.shown.set(false);
    }
    let batch = c.commit().unwrap();
    assert!(deletes(&batch, view));
    let _entered = c.components.runtime.enter();
    assert!(!lift(&lists.shelf, 4));
    assert!(lift(&lists.shelf, 2));
}
