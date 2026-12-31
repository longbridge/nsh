//! A region a component's view puts before its children, or before a slot,
//! stays before them, whenever the children, the slot's content and the
//! region's nodes come and go: `nsh/base`'s `Pagination`, whose pages are
//! before the app's children.

use std::cell::Cell;

use super::*;
use crate::{
    element::{Children, Props, Registry, Root, Slot},
    prelude::*,
};

thread_local! {
    static PAGES: Cell<Option<Signal<u32>>> = const { Cell::new(None) };
    static KIDS: Cell<Option<Signal<Vec<u32>>>> = const { Cell::new(None) };
    static PASSED: Cell<Passed> = const { Cell::new(Passed::Element) };
}

/// How [`kids`] makes its content.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Passed {
    Element,
    Dynamic,
    Each,
    When,
}

#[derive(Clone, PartialEq, Props)]
struct GroupProps {
    children: Children,
}

#[derive(Clone, PartialEq, Props)]
struct LabeledProps {
    label: crate::element::Prop<Option<Slot>>,
}

/// As many views as [`PAGES`] says.
fn pages(at_first: u32) -> AnyElement {
    let pages = signal(at_first);
    PAGES.with(|s| s.set(Some(pages)));
    dynamic(move || {
        (0..pages.get())
            .map(|i| view().test_id(&format!("page-{i}")).into_element())
            .collect::<Vec<_>>()
    })
    .into_element()
}

/// Pages, then the children.
#[component]
fn Pager(props: GroupProps) -> impl IntoElement {
    view()
        .test_id("row")
        .child(view().test_id("previous"))
        .child(pages(2))
        .child(props.children)
        .child(view().test_id("next"))
}

/// Pages, then a slot.
#[component]
fn LabeledPager(props: LabeledProps) -> impl IntoElement {
    view()
        .test_id("row")
        .child(view().test_id("previous"))
        .child(pages(2))
        .child(props.label.place(|s| s))
        .child(view().test_id("next"))
}

/// Passes its children on to a [`Pager`] one by one.
#[component]
fn PassesEach(props: GroupProps) -> impl IntoElement {
    pager().children_each(props.children, |child, _| child)
}

/// Pages, none at first, then the children one by one.
#[component]
fn EachPager(props: GroupProps) -> impl IntoElement {
    view()
        .test_id("row")
        .child(pages(0))
        .children_each(props.children, |child, _| child)
}

/// Its children in a row.
#[component]
fn Shell(props: GroupProps) -> impl IntoElement {
    view().test_id("row").child(props.children)
}

/// [`EachPager`], in the content of another component.
#[component]
fn NestedEachPager(props: GroupProps) -> impl IntoElement {
    shell()
        .child(pages(3))
        .children_each(props.children, |child, _| child)
}

fn kid(i: u32) -> impl IntoElement {
    view().test_id(&format!("kid-{i}"))
}

/// Content that follows [`KIDS`], as [`PASSED`] says.
fn kids() -> AnyElement {
    let kids = signal(vec![0u32]);
    KIDS.with(|s| s.set(Some(kids)));
    match PASSED.with(Cell::get) {
        Passed::Element => kid(0).into_element(),
        Passed::Dynamic => dynamic(move || {
            kids.get()
                .into_iter()
                .map(|i| kid(i).into_element())
                .collect::<Vec<_>>()
        })
        .into_element(),
        Passed::Each => each(kids, |&i| i, |i, _| kid(i.get_untracked())).into_element(),
        Passed::When => when(move || !kids.get().is_empty(), || kid(0)).into_element(),
    }
}

/// Gives a [`Pager`] its children.
#[component]
fn PassesChildren() -> impl IntoElement {
    view().child(pager().child(kids()))
}

/// Fills the slot of a [`LabeledPager`].
#[component]
fn FillsSlot() -> impl IntoElement {
    view().child(LabeledPager::element(LabeledProps::default()).fill("label", kids()))
}

/// The test ids of what is in the row, in order.
fn row(c: &Core<FakeEngine>) -> String {
    let id = |key: u32| {
        let props = c.nodes[key as usize].props.as_deref();
        props.and_then(|p| p.test_id.as_deref()).unwrap_or("?")
    };
    let mut keys = c.nodes.iter().map(|(key, _)| key as u32);
    let row = keys.find(|&key| id(key) == "row").expect("the row");
    let children = c.nodes[row as usize].children.iter();
    children.map(|&key| id(key)).collect::<Vec<_>>().join(" ")
}

/// Runs `write` as the app would, and commits.
fn write(c: &mut Core<FakeEngine>, write: impl FnOnce()) {
    {
        let _entered = c.components.runtime.enter();
        write();
    }
    let _ = c.commit();
}

fn set_pages(count: u32) {
    PAGES.with(Cell::get).unwrap().set(count);
}

fn set_kids(kids: &[u32]) {
    KIDS.with(Cell::get).unwrap().set(kids.to_vec());
}

/// Every step whose order is wrong, so that one failure shows them all.
#[derive(Default)]
struct Wrong(Vec<String>);

impl Wrong {
    fn check(&mut self, c: &Core<FakeEngine>, step: String, expected: &str) {
        let got = row(c);
        if got != expected {
            self.0
                .push(format!("{step}\n  got      {got}\n  expected {expected}"));
        }
    }

    fn finish(self) {
        assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
    }
}

/// Mounts `root` with its content passed in each way, and changes the
/// content and the pages, apart and in one commit.
fn stays_before_what_rust_passes(root: fn() -> Root) {
    let mut wrong = Wrong::default();
    for passed in [Passed::Element, Passed::Dynamic, Passed::Each, Passed::When] {
        PASSED.with(|s| s.set(passed));
        let mut c = core();
        c.mount_root(&root());
        let _ = c.commit();
        let mut check = |c: &Core<FakeEngine>, step: &str, expected: &str| {
            wrong.check(c, format!("{passed:?}: {step}"), expected);
        };
        check(&c, "mounted", "previous page-0 page-1 kid-0 next");
        write(&mut c, || set_pages(3));
        check(
            &c,
            "a page more",
            "previous page-0 page-1 page-2 kid-0 next",
        );
        if passed == Passed::Element {
            continue;
        }
        write(&mut c, || set_kids(&[]));
        check(&c, "no child", "previous page-0 page-1 page-2 next");
        write(&mut c, || set_pages(1));
        check(&c, "fewer pages", "previous page-0 next");
        write(&mut c, || set_kids(&[0]));
        check(&c, "a child again", "previous page-0 kid-0 next");
        write(&mut c, || set_pages(2));
        check(&c, "then a page", "previous page-0 page-1 kid-0 next");
        if passed == Passed::When {
            continue;
        }
        write(&mut c, || {
            set_kids(&[1, 0]);
            set_pages(3);
        });
        check(
            &c,
            "a child first and a page",
            "previous page-0 page-1 page-2 kid-1 kid-0 next",
        );
        write(&mut c, || {
            set_kids(&[0]);
            set_pages(4);
        });
        check(
            &c,
            "that child gone and a page",
            "previous page-0 page-1 page-2 page-3 kid-0 next",
        );
    }
    wrong.finish();
}

#[test]
fn a_region_stays_before_the_children_rust_passes() {
    stays_before_what_rust_passes(Root::of::<PassesChildren>);
}

#[test]
fn a_region_stays_before_what_rust_fills_a_slot_with() {
    stays_before_what_rust_passes(Root::of::<FillsSlot>);
}

/// JS's component `name` on node 2, with `children`.
fn mount_js<C: Component>(children: &[NodeId]) -> Core<FakeEngine> {
    let mut c = core();
    let mut registry = Registry::new();
    registry.register::<C>();
    c.set_components(registry);
    let mut ops = vec![
        Op::Create {
            id: 2,
            tag: Tag::View,
        },
        Op::SetProp {
            id: 2,
            prop: crate::Prop::Component(std::any::type_name::<C>().into()),
        },
        Op::Insert {
            parent: ROOT_ID,
            child: 2,
            before: None,
        },
    ];
    ops.extend(children.iter().flat_map(|&id| js_child(id, None)));
    apply(&mut c, ops);
    let _ = c.commit();
    c
}

fn js_child(id: NodeId, before: Option<NodeId>) -> Vec<Op> {
    vec![
        Op::Create { id, tag: Tag::View },
        Op::SetProp {
            id,
            prop: crate::Prop::TestId(Some(format!("kid-{id}").into())),
        },
        Op::Insert {
            parent: 2,
            child: id,
            before,
        },
    ]
}

fn js_removes(child: NodeId) -> Op {
    Op::Remove { parent: 2, child }
}

fn stays_before_what_js_passes<C: Component>(wrong: &mut Wrong) {
    for at_mount in [true, false] {
        let mut check = |c: &Core<FakeEngine>, step: &str, expected: &str| {
            let name = std::any::type_name::<C>().rsplit("::").next().unwrap();
            wrong.check(c, format!("{name}, {at_mount}: {step}"), expected);
        };
        let mut c = mount_js::<C>(if at_mount { &[4] } else { &[] });
        if !at_mount {
            apply(&mut c, js_child(4, None));
            let _ = c.commit();
        }
        check(&c, "mounted", "previous page-0 page-1 kid-4 next");
        write(&mut c, || set_pages(3));
        check(
            &c,
            "a page more",
            "previous page-0 page-1 page-2 kid-4 next",
        );
        apply(&mut c, js_child(6, Some(4)));
        write(&mut c, || set_pages(4));
        check(
            &c,
            "a child first and a page",
            "previous page-0 page-1 page-2 page-3 kid-6 kid-4 next",
        );
        apply(&mut c, vec![js_removes(6)]);
        let _ = c.commit();
        write(&mut c, || set_pages(5));
        check(
            &c,
            "that child gone, then a page",
            "previous page-0 page-1 page-2 page-3 page-4 kid-4 next",
        );
        // In one commit: another child in the place of the first.
        apply(&mut c, vec![js_removes(4)]);
        apply(&mut c, js_child(8, None));
        write(&mut c, || set_pages(6));
        check(
            &c,
            "the child replaced and a page",
            "previous page-0 page-1 page-2 page-3 page-4 page-5 kid-8 next",
        );
    }
}

#[test]
fn a_region_stays_before_the_children_js_passes() {
    let mut wrong = Wrong::default();
    stays_before_what_js_passes::<Pager>(&mut wrong);
    stays_before_what_js_passes::<PassesEach>(&mut wrong);
    wrong.finish();
}

/// The child the region goes before is out of the parent already, and its
/// place among the children not yet: both go in one commit.
#[test]
fn a_region_fills_as_the_child_after_it_is_replaced() {
    let mut c = mount_js::<EachPager>(&[4]);
    apply(&mut c, vec![js_removes(4)]);
    apply(&mut c, js_child(6, None));
    write(&mut c, || set_pages(1));
    assert_eq!(row(&c), "page-0 kid-6");
}

/// In another component's content too, where the child that left is among
/// that component's children until the region that passed it on runs again:
/// the pages already there stay where they are.
#[test]
fn a_child_replaced_moves_no_page_in_a_nested_component() {
    let mut c = mount_js::<NestedEachPager>(&[4, 6]);
    apply(&mut c, vec![js_removes(4)]);
    apply(&mut c, js_child(8, Some(6)));
    {
        let _entered = c.components.runtime.enter();
        set_pages(4);
    }
    let batch = c.commit().expect("changes");
    assert_eq!(row(&c), "page-0 page-1 page-2 page-3 kid-8 kid-6");
    let inserts = batch
        .items
        .iter()
        .filter(|item| matches!(item, MountItem::Insert { .. }));
    assert_eq!(inserts.count(), 2, "the new page and the new child");
}
