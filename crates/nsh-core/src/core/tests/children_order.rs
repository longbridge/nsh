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
    static PASSES: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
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

/// A slot in a region of its first row, with a row after it.
#[component]
fn LabeledRows(props: LabeledProps) -> impl IntoElement {
    let label = props.label;
    view().test_id("row").child(each(
        || [0u32, 1],
        |&i| i,
        move |i, _| {
            if i.get_untracked() == 0 {
                when(|| true, move || label.place(|s| s)).into_element()
            } else {
                view().test_id("next").into_element()
            }
        },
    ))
}

/// Fills the slot of a [`LabeledRows`].
#[component]
fn FillsRowSlot() -> impl IntoElement {
    view().child(LabeledRows::element(LabeledProps::default()).fill("label", kids()))
}

/// Many views in a slot: those that go are only marked in the row's children
/// until they are compacted, and the rest of the fill is placed before that.
#[test]
fn many_views_in_a_slot_come_and_go() {
    let mut wrong = Wrong::default();
    let roots = [
        ("slot", Root::of::<FillsSlot>(), "previous page-0 page-1 "),
        ("slot in a row", Root::of::<FillsRowSlot>(), ""),
        (
            "slot passed on",
            Root::of::<FillsPassedSlot>(),
            "previous page-0 page-1 ",
        ),
    ];
    for (name, root, before) in roots {
        for passed in [Passed::Dynamic, Passed::Each] {
            PASSED.with(|s| s.set(passed));
            let mut c = core();
            c.mount_root(&root);
            let _ = c.commit();
            let all: Vec<u32> = (0..60).collect();
            let without = |gone: &[u32]| -> Vec<u32> {
                all.iter().copied().filter(|i| !gone.contains(i)).collect()
            };
            let steps = [
                ("all in", all.clone()),
                ("the last out", without(&[59])),
                ("the last back", all.clone()),
                ("the first and one amid out", without(&[0, 30])),
                ("both back", all.clone()),
                ("the first out, a new one last", {
                    let mut kids = without(&[0]);
                    kids.push(60);
                    kids
                }),
                ("half out", (0..30).collect()),
                ("all out", Vec::new()),
                ("all back", all.clone()),
            ];
            for (step, kids) in steps {
                write(&mut c, || set_kids(&kids));
                let shown: String = kids.iter().map(|i| format!("kid-{i} ")).collect();
                wrong.check(
                    &c,
                    format!("{name}, {passed:?}: {step}"),
                    &format!("{before}{shown}next"),
                );
            }
        }
    }
    wrong.finish();
}

/// Passes its slot on to a [`LabeledPager`], while [`PASSES`].
#[component]
fn PassesSlot(props: LabeledProps) -> impl IntoElement {
    let label = props.label;
    let passes = signal(true);
    PASSES.with(|s| s.set(Some(passes)));
    view().child(LabeledPager::element(LabeledProps::default()).fill(
        "label",
        when(move || passes.get(), move || label.place(|s| s)),
    ))
}

/// Fills a slot that is passed on.
#[component]
fn FillsPassedSlot() -> impl IntoElement {
    view().child(PassesSlot::element(LabeledProps::default()).fill("label", kids()))
}

#[test]
fn a_region_stays_before_a_slot_passed_on() {
    stays_before_what_rust_passes(Root::of::<FillsPassedSlot>);
}

/// What fills a slot passed on leaves with the region that passes it on.
#[test]
fn a_slot_passed_on_leaves_and_comes_back() {
    let mut wrong = Wrong::default();
    for passed in [Passed::Dynamic, Passed::Each] {
        PASSED.with(|s| s.set(passed));
        let mut c = core();
        c.mount_root(&Root::of::<FillsPassedSlot>());
        let _ = c.commit();
        let pass = |on: bool| PASSES.with(Cell::get).unwrap().set(on);
        let mut check = |c: &Core<FakeEngine>, step: &str, kids: &str| {
            let expected = format!("previous page-0 page-1 {kids}next");
            wrong.check(c, format!("{passed:?}: {step}"), &expected);
        };
        write(&mut c, || set_kids(&[0, 1]));
        check(&c, "one more", "kid-0 kid-1 ");
        write(&mut c, || pass(false));
        check(&c, "not passed on", "");
        write(&mut c, || set_kids(&[1, 2]));
        check(&c, "changed meanwhile", "");
        write(&mut c, || pass(true));
        check(&c, "passed on again", "kid-1 kid-2 ");
        write(&mut c, || set_kids(&[2]));
        check(&c, "one out", "kid-2 ");
    }
    wrong.finish();
}

/// Fills the slot of a [`LabeledPager`] with a region it makes while [`PASSES`].
#[component]
fn FillsLater() -> impl IntoElement {
    let on = signal(false);
    PASSES.with(|s| s.set(Some(on)));
    let kids = signal(vec![0u32]);
    KIDS.with(|s| s.set(Some(kids)));
    let rows = move || each(kids, |&i| i, |i, _| kid(i.get_untracked())).into_element();
    view().child(LabeledPager::element(LabeledProps::default()).fill(
        "label",
        dynamic(move || on.get().then(rows).into_iter().collect::<Vec<_>>()),
    ))
}

/// A region made later in the region that fills a slot fills it too.
#[test]
fn a_region_made_in_a_slot_stays_in_it() {
    let mut wrong = Wrong::default();
    let mut c = core();
    c.mount_root(&Root::of::<FillsLater>());
    let _ = c.commit();
    let pass = |on: bool| PASSES.with(Cell::get).unwrap().set(on);
    let mut check = |c: &Core<FakeEngine>, step: &str, kids: &str| {
        let expected = format!("previous page-0 page-1 {kids}next");
        wrong.check(c, step.to_string(), &expected);
    };
    check(&c, "mounted", "");
    write(&mut c, || pass(true));
    check(&c, "made", "kid-0 ");
    write(&mut c, || set_kids(&[0, 1]));
    check(&c, "one more", "kid-0 kid-1 ");
    write(&mut c, || set_kids(&[2, 1]));
    check(&c, "one replaced", "kid-2 kid-1 ");
    write(&mut c, || pass(false));
    check(&c, "gone", "");
    wrong.finish();
}

/// Fills the slot of a [`LabeledPager`] with rows that each are a region.
#[component]
fn FillsRows() -> impl IntoElement {
    let kids = signal(Vec::new());
    KIDS.with(|s| s.set(Some(kids)));
    view().child(LabeledPager::element(LabeledProps::default()).fill(
        "label",
        each(
            kids,
            |&i| i,
            |i, _| when(|| true, move || kid(i.get_untracked())),
        ),
    ))
}

/// The views looked at to place the rows of a slot grow with the rows, not
/// with their square: the slot is placed once for the rows that came.
#[test]
fn rows_of_regions_in_a_slot_are_placed_together() {
    let work = |rows: u32| {
        let mut c = core();
        c.mount_root(&Root::of::<FillsRows>());
        let _ = c.commit();
        let mut work = Vec::new();
        // All in, one in the middle out, and back.
        let all: Vec<u32> = (0..rows).collect();
        let most: Vec<u32> = (0..rows).filter(|&i| i != rows / 2).collect();
        for kids in [&all, &most, &all] {
            c.components.placing_work.set(0);
            write(&mut c, || set_kids(kids));
            work.push(c.components.placing_work.get());
            let shown: String = kids.iter().map(|i| format!("kid-{i} ")).collect();
            assert_eq!(row(&c), format!("previous page-0 page-1 {shown}next"));
        }
        work
    };
    let (few, many) = (work(100), work(400));
    for (few, many) in few.into_iter().zip(many) {
        assert!(
            many <= 5 * few.max(100),
            "{few} for 100 rows, {many} for 400"
        );
    }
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

/// Each of its children in a view of its own, between two others.
#[component]
fn WrapsEach(props: GroupProps) -> impl IntoElement {
    view()
        .test_id("row")
        .child(pages(1))
        .children_each(props.children, |child, _| {
            view()
                .child(view().test_id("before"))
                .child(child)
                .child(view().test_id("after"))
        })
}

/// Each of its children in a component of its own.
#[component]
fn ShellsEach(props: GroupProps) -> impl IntoElement {
    view()
        .test_id("row")
        .child(pages(1))
        .children_each(props.children, |child, _| {
            shell()
                .child(view().test_id("before"))
                .child(child)
                .child(view().test_id("after"))
        })
}

/// Each of its children in the slot of a component of its own.
#[component]
fn FillsEach(props: GroupProps) -> impl IntoElement {
    view()
        .test_id("row")
        .child(pages(1))
        .children_each(props.children, |child, _| {
            LabeledPager::element(LabeledProps::default()).fill("label", child)
        })
}

/// Passes its children on to a [`WrapsEach`], as they are.
#[component]
fn PassesToEach(props: GroupProps) -> impl IntoElement {
    wraps_each().child(props.children)
}

/// Passes its children on one by one to an [`EachPager`].
#[component]
fn EachToEach(props: GroupProps) -> impl IntoElement {
    each_pager().children_each(props.children, |child, _| child)
}

/// Passes its children on one by one to a [`WrapsEach`].
#[component]
fn EachToWraps(props: GroupProps) -> impl IntoElement {
    wraps_each().children_each(props.children, |child, _| child)
}

/// Passes its children on one by one to one that passes them on.
#[component]
fn EachToDeeper(props: GroupProps) -> impl IntoElement {
    root_each_pager().children_each(props.children, |child, _| child)
}

/// An [`EachPager`] is all of its view.
#[component]
fn RootEachPager(props: GroupProps) -> impl IntoElement {
    each_pager().child(props.children)
}

/// The child with id 6 is pages, the others as they are.
fn pages_or_it(child: Child) -> AnyElement {
    if format!("{child:?}").contains("Js(6,") {
        pages(1)
    } else {
        child.into_element()
    }
}

/// Its children one by one, one of them a region.
#[component]
fn PagesOrChild(props: GroupProps) -> impl IntoElement {
    view()
        .test_id("row")
        .children_each(props.children, |child, _| pages_or_it(child))
        .child(view().test_id("next"))
}

/// [`PagesOrChild`], in the content of another component.
#[component]
fn NestedPagesOrChild(props: GroupProps) -> impl IntoElement {
    shell()
        .children_each(props.children, |child, _| pages_or_it(child))
        .child(view().test_id("next"))
}

/// The test ids of `id`'s descendants, depth first.
fn within(c: &Core<FakeEngine>, id: NodeId) -> Vec<String> {
    fn walk(c: &Core<FakeEngine>, key: u32, out: &mut Vec<String>) {
        for &child in &c.nodes[key as usize].children {
            let props = c.nodes[child as usize].props.as_deref();
            out.extend(props.and_then(|p| p.test_id.as_deref()).map(String::from));
            walk(c, child, out);
        }
    }
    let mut out = Vec::new();
    walk(c, c.key(id).expect("the node"), &mut out);
    out
}

/// Takes children out and puts them back in one commit, each way JS can,
/// and compares what shows with a component mounted with the same children.
fn stays_when_put_back<C: Component>(wrong: &mut Wrong) {
    let insert = |child, before| Op::Insert {
        parent: 2,
        child,
        before,
    };
    // (What JS does, the children after.)
    let steps: [(&str, Vec<Op>, &[NodeId]); 10] = [
        (
            "the first",
            vec![js_removes(4), insert(4, Some(6))],
            &[4, 6, 8],
        ),
        ("the last", vec![js_removes(8), insert(8, None)], &[4, 6, 8]),
        (
            "to another place",
            vec![js_removes(4), insert(4, None)],
            &[6, 8, 4],
        ),
        (
            "all, in the order they left",
            vec![
                js_removes(4),
                js_removes(6),
                js_removes(8),
                insert(4, None),
                insert(6, None),
                insert(8, None),
            ],
            &[4, 6, 8],
        ),
        (
            "two, the later one first",
            vec![
                js_removes(8),
                js_removes(6),
                insert(8, None),
                insert(6, Some(8)),
            ],
            &[4, 6, 8],
        ),
        (
            "twice",
            vec![
                js_removes(8),
                insert(8, Some(4)),
                js_removes(8),
                insert(8, Some(6)),
            ],
            &[4, 8, 6],
        ),
        (
            "and out again, for good",
            vec![js_removes(4), insert(4, None), js_removes(4)],
            &[6, 8],
        ),
        (
            "and out again, with another one back",
            vec![
                js_removes(4),
                js_removes(8),
                insert(8, Some(6)),
                insert(4, None),
                js_removes(4),
            ],
            &[8, 6],
        ),
        (
            "with the one after it gone to a view of the app's",
            vec![
                Op::Create {
                    id: 50,
                    tag: Tag::View,
                },
                Op::Insert {
                    parent: ROOT_ID,
                    child: 50,
                    before: None,
                },
                js_removes(6),
                Op::Insert {
                    parent: 50,
                    child: 6,
                    before: None,
                },
                js_removes(4),
                insert(4, Some(8)),
            ],
            &[4, 8],
        ),
        (
            "twice, through a view of the app's",
            vec![
                js_removes(6),
                insert(6, Some(8)),
                Op::Create {
                    id: 20,
                    tag: Tag::View,
                },
                Op::Insert {
                    parent: 20,
                    child: 6,
                    before: None,
                },
                insert(6, Some(8)),
            ],
            &[4, 6, 8],
        ),
    ];
    let name = std::any::type_name::<C>().rsplit("::").next().unwrap();
    for (step, ops, kids) in steps {
        let expected = within(&mount_js::<C>(kids), 2).join(" ");
        let mut c = mount_js::<C>(&[4, 6, 8]);
        apply(&mut c, ops);
        let _ = c.commit();
        let got = within(&c, 2).join(" ");
        if got != expected {
            wrong.0.push(format!(
                "{name}: {step}\n  got      {got}\n  expected {expected}"
            ));
        }
        assert!(c.components.left_each.is_empty(), "{name}: {step}");
    }
}

/// The child's element in the view was kept, but the child was out of the
/// tree: it showed no more.
#[test]
fn a_child_taken_out_and_put_back_in_one_commit_stays() {
    let mut wrong = Wrong::default();
    stays_when_put_back::<Pager>(&mut wrong);
    stays_when_put_back::<EachPager>(&mut wrong);
    stays_when_put_back::<NestedEachPager>(&mut wrong);
    stays_when_put_back::<PassesEach>(&mut wrong);
    stays_when_put_back::<WrapsEach>(&mut wrong);
    stays_when_put_back::<ShellsEach>(&mut wrong);
    stays_when_put_back::<FillsEach>(&mut wrong);
    stays_when_put_back::<PassesToEach>(&mut wrong);
    stays_when_put_back::<RootEachPager>(&mut wrong);
    stays_when_put_back::<EachToEach>(&mut wrong);
    stays_when_put_back::<EachToWraps>(&mut wrong);
    stays_when_put_back::<EachToDeeper>(&mut wrong);
    wrong.finish();
}

/// Through another component that places its children one by one, and back.
#[test]
fn a_child_put_back_after_another_component_had_it_stays() {
    let mut c = mount_js::<WrapsEach>(&[4, 6]);
    let expected = within(&c, 2);
    let into = |parent, before| Op::Insert {
        parent,
        child: 4,
        before,
    };
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 20,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 20,
                prop: crate::Prop::Component(std::any::type_name::<WrapsEach>().into()),
            },
            into(20, None),
            into(2, Some(6)),
        ],
    );
    let _ = c.commit();
    assert_eq!(within(&c, 2), expected);
}

/// A region before the children puts its nodes in while the first child is
/// out and back, before the region of the children runs.
#[test]
fn a_region_fills_as_the_child_after_it_is_put_back() {
    let mut wrong = Wrong::default();
    for nested in [false, true] {
        let mut c = if nested {
            mount_js::<NestedEachPager>(&[4, 6])
        } else {
            mount_js::<EachPager>(&[4, 6])
        };
        apply(
            &mut c,
            vec![
                js_removes(4),
                Op::Insert {
                    parent: 2,
                    child: 4,
                    before: Some(6),
                },
            ],
        );
        write(&mut c, || set_pages(4));
        wrong.check(
            &c,
            format!("nested: {nested}"),
            "page-0 page-1 page-2 page-3 kid-4 kid-6",
        );
    }
    wrong.finish();
}

/// The region of a row is made while the child after it is out and back: it
/// goes before that child, then and in later commits.
#[test]
fn a_region_of_a_row_stays_before_the_child_put_back_after_it() {
    let mut wrong = Wrong::default();
    for nested in [false, true] {
        let mut c = if nested {
            mount_js::<NestedPagesOrChild>(&[4])
        } else {
            mount_js::<PagesOrChild>(&[4])
        };
        // A row of pages, before a child that is out and back.
        apply(&mut c, vec![js_removes(4)]);
        apply(&mut c, js_child(6, None));
        apply(
            &mut c,
            vec![Op::Insert {
                parent: 2,
                child: 4,
                before: None,
            }],
        );
        let _ = c.commit();
        wrong.check(&c, format!("nested: {nested}"), "page-0 kid-4 next");
        write(&mut c, || set_pages(3));
        wrong.check(
            &c,
            format!("nested: {nested}, more pages"),
            "page-0 page-1 page-2 kid-4 next",
        );
    }
    wrong.finish();
}

/// A nested component's own region goes past a child that left the
/// component passing it on: it is among the nested one's children until the
/// region that passed it on runs again.
#[test]
fn a_region_of_a_nested_component_passes_over_a_child_that_left() {
    let mut c = mount_js::<EachToEach>(&[4, 6]);
    apply(&mut c, vec![js_removes(4)]);
    write(&mut c, || set_pages(2));
    assert_eq!(row(&c), "page-0 page-1 kid-6");
}

thread_local! {
    static GATE: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
}

/// Its children one by one, each as `show` makes it, the one with id 6 only
/// while [`GATE`] is open.
fn gated_by(children: Children, show: fn(Child) -> AnyElement) -> impl IntoElement {
    let gate = signal(false);
    GATE.with(|s| s.set(Some(gate)));
    view()
        .test_id("row")
        .children_each(children, move |child, _| {
            let gated = format!("{child:?}").contains("Js(6,");
            when(move || !gated || gate.get(), move || show(child))
        })
        .child(view().test_id("tail"))
}

#[component]
fn Gated(props: GroupProps) -> impl IntoElement {
    gated_by(props.children, IntoElement::into_element)
}

/// The same, each in a view of its own.
#[component]
fn GatedWraps(props: GroupProps) -> impl IntoElement {
    gated_by(props.children, |child| view().child(child).into_element())
}

/// The same, each in a component of its own.
#[component]
fn GatedShells(props: GroupProps) -> impl IntoElement {
    gated_by(props.children, |child| shell().child(child).into_element())
}

/// Passes its children on one by one to a [`Gated`].
#[component]
fn EachToGated(props: GroupProps) -> impl IntoElement {
    gated().children_each(props.children, |child, _| child)
}

/// Passes its children on one by one to a [`GatedWraps`].
#[component]
fn EachToGatedWraps(props: GroupProps) -> impl IntoElement {
    gated_wraps().children_each(props.children, |child, _| child)
}

/// Passes its children on one by one to a [`GatedShells`].
#[component]
fn EachToGatedShells(props: GroupProps) -> impl IntoElement {
    gated_shells().children_each(props.children, |child, _| child)
}

/// Passes its children on one by one, twice, to a [`Gated`].
#[component]
fn EachToEachToGated(props: GroupProps) -> impl IntoElement {
    each_to_gated().children_each(props.children, |child, _| child)
}

/// The gate opens in the commit the child behind it leaves in, for no
/// parent or for a view of the app's, with and without another child out
/// and back.
fn stays_gone_as_the_gate_opens<C: Component>(wrong: &mut Wrong) {
    let name = std::any::type_name::<C>().rsplit("::").next().unwrap();
    let insert = |parent, child, before| Op::Insert {
        parent,
        child,
        before,
    };
    for (another_moves, to_the_app) in [(false, false), (true, false), (false, true), (true, true)]
    {
        let mut c = mount_js::<C>(&[4, 6, 8]);
        let mut ops = vec![
            Op::Create {
                id: 50,
                tag: Tag::View,
            },
            insert(ROOT_ID, 50, None),
            js_removes(6),
        ];
        if to_the_app {
            ops.push(insert(50, 6, None));
        }
        if another_moves {
            ops.extend([js_removes(8), insert(2, 8, Some(4))]);
        }
        apply(&mut c, ops);
        let kids = if another_moves {
            ["kid-8", "kid-4"]
        } else {
            ["kid-4", "kid-8"]
        };
        let there: &[&str] = if to_the_app { &["kid-6"] } else { &[] };
        // (The second finds what the first left behind.)
        for commit in 1..=2 {
            write(&mut c, || GATE.with(Cell::get).unwrap().set(true));
            let mut got = within(&c, 2);
            got.retain(|id| id != "row");
            let app = within(&c, 50);
            if got != [kids[0], kids[1], "tail"] || app != there {
                wrong.0.push(format!(
                    "{name}, another moves: {another_moves}, to the app: {to_the_app}, \
                     commit {commit}\n  got      {got:?}, the app's {app:?}\n  \
                     expected {kids:?}, the app's {there:?}"
                ));
            }
        }
    }
}

/// The nested component has the child until the region that passed it on
/// runs: its own region, run before, showed it, and there it stayed.
#[test]
fn a_child_that_left_is_not_shown_by_a_region_of_a_nested_component() {
    let mut wrong = Wrong::default();
    stays_gone_as_the_gate_opens::<Gated>(&mut wrong);
    stays_gone_as_the_gate_opens::<EachToGated>(&mut wrong);
    stays_gone_as_the_gate_opens::<EachToGatedWraps>(&mut wrong);
    stays_gone_as_the_gate_opens::<EachToGatedShells>(&mut wrong);
    stays_gone_as_the_gate_opens::<EachToEachToGated>(&mut wrong);
    wrong.finish();
}
