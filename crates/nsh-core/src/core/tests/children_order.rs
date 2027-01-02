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
            Root::of::<FillsSlotPassedOn>(),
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
fn FillsSlotPassedOn() -> impl IntoElement {
    view().child(PassesSlot::element(LabeledProps::default()).fill("label", kids()))
}

#[test]
fn a_region_stays_before_a_slot_passed_on() {
    stays_before_what_rust_passes(Root::of::<FillsSlotPassedOn>);
}

/// What fills a slot passed on leaves with the region that passes it on.
#[test]
fn a_slot_passed_on_leaves_and_comes_back() {
    let mut wrong = Wrong::default();
    for passed in [Passed::Dynamic, Passed::Each] {
        PASSED.with(|s| s.set(passed));
        let mut c = core();
        c.mount_root(&Root::of::<FillsSlotPassedOn>());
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

/// The slot, then the children.
#[component]
fn SlotAndChildren(props: PanelProps) -> impl IntoElement {
    let label = props.label;
    view()
        .test_id("row")
        .child(when(|| true, move || label.place(|s| s)))
        .child(view().test_id("next"))
        .child(props.children)
}

/// Passes its slot on to a [`SlotAndChildren`]: as its slot while [`PASSES`],
/// and as its child while [`GATE`] is open, which then has it.
#[component]
fn PassesSlotTwice(props: LabeledProps) -> impl IntoElement {
    let label = props.label;
    let passes = signal(true);
    PASSES.with(|s| s.set(Some(passes)));
    let gate = signal(false);
    GATE.with(|s| s.set(Some(gate)));
    view().child(
        SlotAndChildren::element(PanelProps::default())
            .fill(
                "label",
                when(move || passes.get(), move || label.place(|s| s)),
            )
            .child(when(move || gate.get(), move || label.place(|s| s))),
    )
}

#[component]
fn FillsSlotPassedTwice() -> impl IntoElement {
    view().child(PassesSlotTwice::element(LabeledProps::default()).fill("label", kids()))
}

/// Passed on to one component as its slot and as its child, what fills a slot
/// joins the children again each time it is a child again.
#[test]
fn a_slot_passed_on_as_a_child_too_comes_back() {
    let mut wrong = Wrong::default();
    for passed in [Passed::Dynamic, Passed::Each] {
        PASSED.with(|s| s.set(passed));
        let mut c = core();
        c.mount_root(&Root::of::<FillsSlotPassedTwice>());
        let _ = c.commit();
        let gate = |on: bool| GATE.with(Cell::get).unwrap().set(on);
        let pass = |on: bool| PASSES.with(Cell::get).unwrap().set(on);
        let mut check = |c: &Core<FakeEngine>, step: &str, expected: &str| {
            wrong.check(c, format!("{passed:?}: {step}"), expected);
        };
        check(&c, "its slot", "kid-0 next");
        for round in 0..3 {
            write(&mut c, || gate(true));
            check(&c, &format!("a child, {round}"), "next kid-0");
            write(&mut c, || gate(false));
        }
        write(&mut c, || pass(false));
        write(&mut c, || gate(true));
        check(&c, "a child alone", "next kid-0");
        write(&mut c, || set_kids(&[0, 1]));
        check(&c, "one more", "next kid-0 kid-1");
        write(&mut c, || gate(false));
        check(&c, "nowhere", "next");
        write(&mut c, || pass(true));
        check(&c, "its slot again", "kid-0 kid-1 next");
        write(&mut c, || set_kids(&[1]));
        check(&c, "one out", "kid-1 next");
    }
    wrong.finish();
}

#[component]
fn SlotAlone(props: LabeledProps) -> impl IntoElement {
    let label = props.label;
    view().child(when(|| true, move || label.place(|s| s)))
}

/// Passes its slot on to a [`SlotAlone`] while [`GATE`] is open, and to a
/// [`LabeledPager`] as the first of its rows while [`PASSES`], with [`LINES`]
/// rows after it.
#[component]
fn PassesSlotToTwo(props: LabeledProps) -> impl IntoElement {
    let label = props.label;
    let gate = signal(false);
    GATE.with(|s| s.set(Some(gate)));
    let (passes, lines) = (signal(true), signal(1));
    PASSES.with(|s| s.set(Some(passes)));
    LINES.with(|s| s.set(Some(lines)));
    let rows = each(
        move || (u32::from(!passes.get())..lines.get() + 1).collect::<Vec<_>>(),
        |&i| i,
        move |i, _| match i.get_untracked() {
            0 => label.place(|s| s).into_element(),
            i => view().test_id(&format!("row-{i}")).into_element(),
        },
    );
    view()
        .child(SlotAlone::element(LabeledProps::default()).fill(
            "label",
            when(move || gate.get(), move || label.place(|s| s)),
        ))
        .child(LabeledPager::element(LabeledProps::default()).fill("label", rows))
}

#[component]
fn FillsSlotPassedToTwo() -> impl IntoElement {
    view().child(PassesSlotToTwo::element(LabeledProps::default()).fill("label", kids()))
}

/// What fills a slot passed on to two components shows in neither once both
/// let go of it, whichever had it last.
#[test]
fn a_slot_passed_on_to_two_leaves_both() {
    PASSED.with(|s| s.set(Passed::Dynamic));
    let mut wrong = Wrong::default();
    let mut c = core();
    c.mount_root(&Root::of::<FillsSlotPassedToTwo>());
    let _ = c.commit();
    let gate = |on: bool| GATE.with(Cell::get).unwrap().set(on);
    wrong.check(
        &c,
        "a row".into(),
        "previous page-0 page-1 kid-0 row-1 next",
    );
    write(&mut c, || gate(true));
    wrong.check(
        &c,
        "the other's".into(),
        "previous page-0 page-1 row-1 next",
    );
    // The rows change while the slot's own stays, and then it goes.
    write(&mut c, || LINES.with(Cell::get).unwrap().set(2));
    write(&mut c, || PASSES.with(Cell::get).unwrap().set(false));
    write(&mut c, || gate(false));
    let rows = "previous page-0 page-1 row-1 row-2 next";
    wrong.check(&c, "neither's".into(), rows);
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
    let mut c = create_js::<C>(children);
    let _ = c.commit();
    c
}

/// [`mount_js`], with more to come before the commit that mounts it.
fn create_js<C: Component>(children: &[NodeId]) -> Core<FakeEngine> {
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

/// As [`Shell`], with pages after the children.
#[component]
fn ShellPagesAfter(props: GroupProps) -> impl IntoElement {
    shell().child(props.children).child(pages(0))
}

/// Passes the children on to a component that places them one by one, with
/// pages after them.
#[component]
fn EachPagesAfter(props: GroupProps) -> impl IntoElement {
    only_each().child(props.children).child(pages(0))
}

#[component]
fn OnlyEach(props: GroupProps) -> impl IntoElement {
    view().children_each(props.children, |child, _| child)
}

/// As [`EachPagesAfter`], with the pages first.
#[component]
fn EachPagesFirst(props: GroupProps) -> impl IntoElement {
    only_each().child(pages(1)).child(props.children)
}

/// The component the children are passed on to one by one shows while its
/// number of pages is even.
#[component]
fn EachToOneThatGoes(props: GroupProps) -> impl IntoElement {
    let pages = signal(0u32);
    PAGES.with(|s| s.set(Some(pages)));
    let children = props.children;
    view().child(when(
        move || pages.get().is_multiple_of(2),
        move || only_each().children_each(children, |child, _| child),
    ))
}

/// Shows each of its children when its number of pages is 3.
#[component]
fn EachShownAtThree(props: GroupProps) -> impl IntoElement {
    let pages = signal(0u32);
    PAGES.with(|s| s.set(Some(pages)));
    view().children_each(props.children, move |child, _| {
        when(move || pages.get() == 3, move || child)
    })
}

#[component]
fn EachToShownAtThree(props: GroupProps) -> impl IntoElement {
    each_shown_at_three().children_each(props.children, |child, _| child)
}

/// Shows its children when its number of pages is 3, or until then.
fn at_three(props: GroupProps, shown: bool) -> impl IntoElement {
    let pages = signal(0u32);
    PAGES.with(|s| s.set(Some(pages)));
    let children = props.children;
    view().child(when(move || (pages.get() == 3) == shown, move || children))
}

#[component]
fn ShownAtThree(props: GroupProps) -> impl IntoElement {
    at_three(props, true)
}

#[component]
fn GoneAtThree(props: GroupProps) -> impl IntoElement {
    at_three(props, false)
}

#[component]
fn EachToOneShownAtThree(props: GroupProps) -> impl IntoElement {
    shown_at_three().children_each(props.children, |child, _| child)
}

#[component]
fn EachToOneGoneAtThree(props: GroupProps) -> impl IntoElement {
    gone_at_three().children_each(props.children, |child, _| child)
}

/// Its children in a view of their own, as [`at_three`].
#[component]
fn RowAtThree(props: GroupProps) -> impl IntoElement {
    let pages = signal(0u32);
    PAGES.with(|s| s.set(Some(pages)));
    let children = props.children;
    view().child(when(
        move || pages.get() == 3,
        move || view().test_id("row").child(children),
    ))
}

/// Passes its children on, as [`at_three`].
#[component]
fn PassesAtThree(props: GroupProps) -> impl IntoElement {
    let pages = signal(0u32);
    PAGES.with(|s| s.set(Some(pages)));
    let children = props.children;
    view().child(when(
        move || pages.get() == 3,
        move || shell().child(children),
    ))
}

#[component]
fn EachToRowAtThree(props: GroupProps) -> impl IntoElement {
    row_at_three().children_each(props.children, |child, _| child)
}

#[component]
fn EachToPassesAtThree(props: GroupProps) -> impl IntoElement {
    passes_at_three().children_each(props.children, |child, _| child)
}

thread_local! {
    static SLOTS_SHOWN: std::cell::Cell<Option<Signal<u32>>> = const { std::cell::Cell::new(None) };
}

/// Shows its slot when the pages of the component around it are 3: by
/// itself, in a view and in another component.
#[component]
fn SlotAtThree(props: LabeledProps) -> impl IntoElement {
    let pages = SLOTS_SHOWN.with(std::cell::Cell::get).expect("pages");
    let label = props.label;
    view().child(when(move || pages.get() == 3, move || label.place(|s| s)))
}

#[component]
fn SlotRowAtThree(props: LabeledProps) -> impl IntoElement {
    let pages = SLOTS_SHOWN.with(std::cell::Cell::get).expect("pages");
    let label = props.label;
    view().child(when(
        move || pages.get() == 3,
        move || view().test_id("row").child(label.place(|s| s)),
    ))
}

#[component]
fn SlotPassedAtThree(props: LabeledProps) -> impl IntoElement {
    let pages = SLOTS_SHOWN.with(std::cell::Cell::get).expect("pages");
    let label = props.label;
    view().child(when(
        move || pages.get() == 3,
        move || shell().child(label.place(|s| s)),
    ))
}

fn slot_pages() {
    let pages = signal(0u32);
    PAGES.with(|s| s.set(Some(pages)));
    SLOTS_SHOWN.with(|s| s.set(Some(pages)));
}

/// Each of its children in the slot of a component that shows it later.
#[component]
fn FillsAtThree(props: GroupProps) -> impl IntoElement {
    slot_pages();
    view().children_each(props.children, |child, _| {
        SlotAtThree::element(LabeledProps::default()).fill("label", child)
    })
}

#[component]
fn FillsRowAtThree(props: GroupProps) -> impl IntoElement {
    slot_pages();
    view().children_each(props.children, |child, _| {
        SlotRowAtThree::element(LabeledProps::default()).fill("label", child)
    })
}

#[component]
fn FillsPassedAtThree(props: GroupProps) -> impl IntoElement {
    slot_pages();
    view().children_each(props.children, |child, _| {
        SlotPassedAtThree::element(LabeledProps::default()).fill("label", child)
    })
}

/// As [`EachPagesFirst`], one component further in.
#[component]
fn DeeperPagesFirst(props: GroupProps) -> impl IntoElement {
    passes_to_only_each().child(pages(1)).child(props.children)
}

#[component]
fn PassesToOnlyEach(props: GroupProps) -> impl IntoElement {
    only_each().child(props.children)
}

/// Components `A` on node 2 and `B` on node 20 with these children, and the
/// pages of each.
fn mount_two<A: Component, B: Component>(
    first: &[NodeId],
    second: &[NodeId],
) -> (Core<FakeEngine>, [Option<Signal<u32>>; 2]) {
    let mut c = core();
    let mut registry = Registry::new();
    registry.register::<A>();
    registry.register::<B>();
    c.set_components(registry);
    let hosts = [
        (2, std::any::type_name::<A>(), first),
        (20, std::any::type_name::<B>(), second),
    ];
    let pages = hosts.map(|(host, component, children)| {
        PAGES.with(|p| p.set(None));
        let mut ops = vec![
            Op::Create {
                id: host,
                tag: Tag::View,
            },
            Op::SetProp {
                id: host,
                prop: crate::Prop::Component(component.into()),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: host,
                before: None,
            },
        ];
        for &child in children {
            // (Into this one alone.)
            ops.extend(js_child(child, None).into_iter().take(2));
            ops.push(Op::Insert {
                parent: host,
                child,
                before: None,
            });
        }
        apply(&mut c, ops);
        let _ = c.commit();
        PAGES.with(Cell::get)
    });
    (c, pages)
}

/// JS moves a child of `A` to `B`, both mounted, as the pages of one, the
/// other or both change in the same commit: compared with the two mounted so.
fn moves_to_a_mounted_component<A: Component, B: Component>(wrong: &mut Vec<String>) {
    let name = |name: &'static str| name.rsplit("::").next().unwrap();
    let show = |c: &Core<FakeEngine>| {
        let [first, second] = [2, 20].map(|host| within(c, host).join(" "));
        format!("[{first}] [{second}]")
    };
    for (first, second) in [
        (None, None),
        (Some(3), None),
        (None, Some(3)),
        (Some(3), Some(1)),
    ] {
        for taken_out in [false, true] {
            let set = |c: &mut Core<FakeEngine>, pages: [Option<Signal<u32>>; 2]| {
                write(c, || {
                    for (pages, count) in pages.into_iter().zip([first, second]) {
                        if let (Some(pages), Some(count)) = (pages, count) {
                            pages.set(count);
                        }
                    }
                })
            };
            let (mut c, pages) = mount_two::<A, B>(&[4, 6], &[8]);
            if taken_out {
                apply(&mut c, vec![js_removes(4)]);
            }
            apply(
                &mut c,
                vec![Op::Insert {
                    parent: 20,
                    child: 4,
                    before: Some(8),
                }],
            );
            set(&mut c, pages);
            let mut shown = show(&c);
            let (mut fresh, pages) = mount_two::<A, B>(&[6], &[4, 8]);
            set(&mut fresh, pages);
            let mut expected = show(&fresh);
            // What each has is what it shows: the next commit goes by that.
            for (c, all) in [(&mut c, &mut shown), (&mut fresh, &mut expected)] {
                apply(c, js_child(10, Some(6)));
                let _ = c.commit();
                apply(
                    c,
                    vec![Op::Insert {
                        parent: 20,
                        child: 6,
                        before: Some(4),
                    }],
                );
                let _ = c.commit();
                *all += &format!(", then {}", show(c));
            }
            if shown != expected {
                wrong.push(format!(
                    "{} to {}, pages {first:?} {second:?}, taken out {taken_out}: {shown}, not {expected}",
                    name(std::any::type_name::<A>()),
                    name(std::any::type_name::<B>()),
                ));
            }
        }
    }
}

/// A child that leaves a component placing its children one by one, for
/// another one mounted already: what the first passed it on to has it until
/// its region runs, which neither goes before it nor takes it out of the
/// second (nor shows it, as a row's own region first does then), and the second does not take it for one that left.
#[test]
fn a_child_moved_to_another_mounted_component_shows_there() {
    let mut wrong = Vec::new();
    macro_rules! moves {
        ($($from:ident to $($to:ident)+;)+) => {
            $($(moves_to_a_mounted_component::<$from, $to>(&mut wrong);)+)+
        };
    }
    moves! {
        OnlyEach to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach ShellsEach EachToWraps;
        NestedEachPager to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach;
        ShellsEach to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach;
        EachToWraps to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach;
        EachToEach to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach NestedEachPager ShellsEach EachToWraps;
        EachToDeeper to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach;
        EachToOneThatGoes to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach;
        EachToShownAtThree to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach;
        EachToOneShownAtThree to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach;
        EachToOneGoneAtThree to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach;
        EachToRowAtThree to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach;
        EachToPassesAtThree to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach;
        FillsAtThree to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach;
        FillsRowAtThree to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach;
        FillsPassedAtThree to Shell ShellPagesAfter EachPagesAfter EachPagesFirst WrapsEach EachToEach;
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The pages before children passed on to a component that places them one by
/// one go before a child put back in the commit they change in.
#[test]
fn a_region_before_children_passed_on_goes_before_one_put_back() {
    pages_go_before_one_put_back::<EachPagesFirst>();
    pages_go_before_one_put_back::<DeeperPagesFirst>();
}

fn pages_go_before_one_put_back<A: Component>() {
    let (mut c, [pages, _]) = mount_two::<A, Shell>(&[4, 6], &[]);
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
    write(&mut c, || pages.unwrap().set(3));
    assert_eq!(
        within(&c, 2),
        ["page-0", "page-1", "page-2", "kid-4", "kid-6"]
    );
}

/// A child that left a component out of the tree stays where it is as that
/// component starts its view again, with the one it is the root of.
#[test]
fn a_child_that_left_a_component_out_of_the_tree_stays_as_it_comes_back() {
    let (mut c, _) = mount_two::<EachToEach, Shell>(&[8, 10], &[]);
    let insert = |parent, child| Op::Insert {
        parent,
        child,
        before: None,
    };
    let create = Op::Create {
        id: 60,
        tag: Tag::View,
    };
    apply(&mut c, vec![create, insert(ROOT_ID, 60), insert(60, 2)]);
    let _ = c.commit();
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: ROOT_ID,
                child: 60,
            },
            Op::Release { id: 60 },
        ],
    );
    let _ = c.commit();
    apply(&mut c, vec![insert(20, 8)]);
    let _ = c.commit();
    assert_eq!(within(&c, 20), ["kid-8"]);
    apply(&mut c, vec![insert(ROOT_ID, 2)]);
    let _ = c.commit();
    assert_eq!(within(&c, 20), ["kid-8"]);
    assert_eq!(within(&c, 2), ["kid-10"]);
}

/// Shows none of its children.
#[component]
fn Collapsed(props: GroupProps) -> impl IntoElement {
    let children = props.children;
    view().child(when(|| false, move || children))
}

#[component]
fn EachToCollapsed(props: GroupProps) -> impl IntoElement {
    collapsed().children_each(props.children, |child, _| child)
}

/// JS moves child 8 twice, in a commit each, as the component it left first
/// waits out of the tree and still has an element for it: neither that one,
/// released in the second commit, nor the one it left next takes it out of
/// where it is.
#[test]
fn a_child_that_left_two_components_stays_in_the_third() {
    stays_in_the_third::<OnlyEach>(true);
    // (Passed on to one that shows none, it is in no view there.)
    stays_in_the_third::<EachToCollapsed>(false);
}

fn stays_in_the_third<Second: Component>(shown: bool) {
    for released_first in [true, false] {
        let mut c = core();
        let mut registry = Registry::new();
        registry.register::<Second>();
        registry.register::<WrapsEach>();
        registry.register::<Shell>();
        c.set_components(registry);
        let insert = |parent, child| Op::Insert {
            parent,
            child,
            before: None,
        };
        let mut ops = Vec::new();
        for (id, component) in [
            (2, std::any::type_name::<Shell>()),
            (6, std::any::type_name::<WrapsEach>()),
            (20, std::any::type_name::<Second>()),
            (22, std::any::type_name::<Shell>()),
        ] {
            ops.push(Op::Create { id, tag: Tag::View });
            ops.push(Op::SetProp {
                id,
                prop: crate::Prop::Component(component.into()),
            });
        }
        ops.extend(js_child(8, None).into_iter().take(2));
        ops.extend([insert(6, 8), insert(2, 6)]);
        ops.extend([2, 20, 22].map(|host| insert(ROOT_ID, host)));
        apply(&mut c, ops);
        let _ = c.commit();
        apply(
            &mut c,
            vec![
                Op::Remove {
                    parent: ROOT_ID,
                    child: 2,
                },
                Op::Release { id: 2 },
            ],
        );
        let _ = c.commit();
        apply(&mut c, vec![insert(20, 8)]);
        let _ = c.commit();
        assert_eq!(within(&c, 20).contains(&"kid-8".into()), shown);
        let mut ops = vec![Op::Release { id: 6 }, insert(22, 8)];
        if !released_first {
            ops.reverse();
        }
        apply(&mut c, ops);
        let _ = c.commit();
        assert_eq!(within(&c, 20), [""; 0], "released first: {released_first}");
        assert_eq!(
            within(&c, 22),
            ["kid-8"],
            "released first: {released_first}"
        );
    }
}

#[test]
fn a_child_released_as_it_leaves_leaves_no_work_for_later_commits() {
    let mut c = mount_js::<WrapsEach>(&[4, 6]);
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: 2,
                child: 4,
            },
            Op::Release { id: 4 },
        ],
    );
    assert!(!c.components.child_away);
    let _ = c.commit();
    assert!(within(&c, 2).contains(&"kid-6".into()));
    assert!(!within(&c, 2).contains(&"kid-4".into()));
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

/// How a view shows its children ([`Shows`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// One by one in a view.
    Each,
    /// One by one in a view, each in a view of its own.
    EachWrapped,
    /// One by one in the content of a component.
    EachInShell,
    /// Together in a view.
    All,
    /// Together in the content of a component.
    AllInShell,
    /// Together, where the region is.
    Bare,
    /// Together and by a view, in another region there.
    InWhen,
    /// Together, in a region in another region there.
    InWhens,
    Not,
}

/// What of a view shows them each of its two ways in turn.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Turns {
    /// One region, which runs again.
    Region,
    /// A `when` for each way: as one closes the other opens.
    Whens,
    /// The same, the second way first.
    WhensBack,
}

thread_local! {
    static SHOWS: Cell<([Way; 2], Turns, bool, u32)> =
        const { Cell::new(([Way::Each; 2], Turns::Region, false, 0)) };
}

/// Shows its children in one of two ways, by whether the pages are odd, as
/// [`SHOWS`] says: the ways, how it turns from one to the other, whether it
/// does in the content of a component, and the pages at first.
#[component]
fn Shows(props: GroupProps) -> impl IntoElement {
    fn show(way: Way, kids: &Children) -> AnyElement {
        let kids = *kids;
        match way {
            Way::Each => view()
                .test_id("each")
                .children_each(kids, |child, _| child)
                .into_element(),
            Way::EachWrapped => view()
                .test_id("each")
                .children_each(kids, |child, _| view().test_id("own").child(child))
                .into_element(),
            Way::EachInShell => shell().children_each(kids, |child, _| child).into_element(),
            Way::All => view().test_id("all").child(kids).into_element(),
            Way::AllInShell => shell().child(kids).into_element(),
            Way::Bare => kids.into_element(),
            Way::InWhen => when(
                || true,
                move || vec![view().test_id("by").into_element(), kids.into_element()],
            )
            .into_element(),
            Way::InWhens => when(|| true, move || when(|| true, move || kids)).into_element(),
            Way::Not => view().test_id("not").into_element(),
        }
    }
    let ([even, odd], turns, in_shell, at_first) = SHOWS.with(Cell::get);
    let pages = signal(at_first);
    PAGES.with(|s| s.set(Some(pages)));
    let kids = props.children;
    let is_odd = move || pages.get() % 2 == 1;
    let (evens, odds) = (kids, kids);
    let regions = match turns {
        Turns::Region => vec![dynamic(move || {
            vec![show(if is_odd() { odd } else { even }, &kids)]
        })],
        Turns::Whens | Turns::WhensBack => {
            let mut whens = vec![
                when(move || !is_odd(), move || show(even, &evens)).into_element(),
                when(is_odd, move || show(odd, &odds)).into_element(),
            ];
            if turns == Turns::WhensBack {
                whens.reverse();
            }
            whens
        }
    };
    if in_shell {
        shell()
            .children(regions)
            .child(view().test_id("tail"))
            .into_element()
    } else {
        view()
            .test_id("row")
            .children(regions)
            .child(view().test_id("tail"))
            .into_element()
    }
}

/// A region that places the children runs again, or another one places them
/// as it closes: they are all there, where a view made so has them, whatever
/// JS did to them in that commit.
#[test]
fn children_stay_as_another_run_places_them() {
    use Way::*;
    let ways = [
        Each,
        EachWrapped,
        EachInShell,
        All,
        AllInShell,
        Bare,
        InWhen,
        Not,
    ];
    let mut wrong = Vec::new();
    for turns in [Turns::Region, Turns::Whens, Turns::WhensBack] {
        for in_shell in [false, true] {
            for (even, odd) in ways.into_iter().flat_map(|a| ways.map(|b| (a, b))) {
                let shows = |pages| SHOWS.with(|s| s.set(([even, odd], turns, in_shell, pages)));
                shows(0);
                let mut kids: Vec<NodeId> = vec![1000, 1002, 1004];
                let mut c = mount_js::<Shows>(&kids);
                let back = |child, before| Op::Insert {
                    parent: 2,
                    child,
                    before,
                };
                let steps: [(&str, u32, Vec<Op>, &[NodeId]); 8] = [
                    ("turned", 1, vec![], &[1000, 1002, 1004]),
                    ("turned back", 2, vec![], &[1000, 1002, 1004]),
                    ("turned twice", 4, vec![], &[1000, 1002, 1004]),
                    ("one left", 5, vec![js_removes(1002)], &[1000, 1004]),
                    (
                        "one joined",
                        6,
                        js_child(1006, Some(1004)),
                        &[1000, 1006, 1004],
                    ),
                    (
                        "one moved",
                        7,
                        vec![js_removes(1000), back(1000, None)],
                        &[1006, 1004, 1000],
                    ),
                    (
                        "no turn, one left",
                        7,
                        vec![js_removes(1004)],
                        &[1006, 1000],
                    ),
                    (
                        "no turn, one joined",
                        7,
                        js_child(1008, None),
                        &[1006, 1000, 1008],
                    ),
                ];
                for (step, pages, ops, after) in steps {
                    apply(&mut c, ops);
                    write(&mut c, || set_pages(pages));
                    kids = after.to_vec();
                    let signal = PAGES.with(Cell::get);
                    shows(pages);
                    let fresh = mount_js::<Shows>(&kids);
                    PAGES.with(|s| s.set(signal));
                    let (got, expected) = (within(&c, 2), within(&fresh, 2));
                    if got != expected {
                        wrong.push(format!(
                            "{turns:?} {even:?} {odd:?} in_shell {in_shell}: {step}\n  got      {}\n  expected {}",
                            got.join(" "),
                            expected.join(" ")
                        ));
                        break;
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Rows by [`KIDS`], of which the one with key 0 shows the children, as
/// [`SHOWS`]' first way says, and the others a view of their own.
#[component]
fn RowsAround(props: GroupProps) -> impl IntoElement {
    let ([way, _], _, in_shell, _) = SHOWS.with(Cell::get);
    let rows = signal(vec![0u32]);
    KIDS.with(|s| s.set(Some(rows)));
    let kids = props.children;
    let rows = each(
        rows,
        |&i| i,
        move |i, _| {
            let i = i.get_untracked();
            match way {
                _ if i != 0 => view().test_id(&format!("row-{i}")).into_element(),
                Way::Bare => kids.into_element(),
                Way::InWhen => when(|| true, move || kids).into_element(),
                Way::InWhens => when(|| true, move || when(|| true, move || kids)).into_element(),
                _ => view().test_id("all").child(kids).into_element(),
            }
        },
    );
    if in_shell {
        shell()
            .child(rows)
            .child(view().test_id("tail"))
            .into_element()
    } else {
        view()
            .test_id("row")
            .child(rows)
            .child(view().test_id("tail"))
            .into_element()
    }
}

/// The row of an `each` that is the children, or a region with them, keeps
/// them and its place as rows come, go and move around it.
#[test]
fn children_stay_in_a_row_that_stays() {
    let mut wrong = Vec::new();
    for way in [Way::Bare, Way::InWhen, Way::InWhens, Way::All] {
        for in_shell in [false, true] {
            SHOWS.with(|s| s.set(([way; 2], Turns::Region, in_shell, 0)));
            let mut c = mount_js::<RowsAround>(&[4, 6]);
            let steps: [&[u32]; 9] = [
                &[0, 1],
                &[2, 0, 1],
                &[3, 2, 0, 1, 5],
                &[0, 3, 2, 1, 5],
                &[1, 5, 3, 0],
                &[7, 0],
                &[0],
                &[8, 9, 0, 10],
                &[10, 0, 8],
            ];
            for rows in steps {
                write(&mut c, || set_kids(rows));
                let mut expected = Vec::new();
                for &i in rows {
                    match i {
                        0 if way == Way::All => {
                            expected.extend(["all", "kid-4", "kid-6"].map(String::from))
                        }
                        0 => expected.extend(["kid-4", "kid-6"].map(String::from)),
                        _ => expected.push(format!("row-{i}")),
                    }
                }
                expected.push("tail".into());
                let mut got = within(&c, 2);
                got.retain(|id| id != "row");
                if got != expected {
                    wrong.push(format!(
                        "{way:?}, in_shell {in_shell}: {rows:?}\n  got      {}\n  expected {}",
                        got.join(" "),
                        expected.join(" ")
                    ));
                }
            }
            // And JS's changes after that: the children go before the row
            // that follows now.
            let mut check = |c: &Core<FakeEngine>, expected: &str| {
                let mut got = within(c, 2);
                got.retain(|id| id != "row" && id != "all");
                if got.join(" ") != expected {
                    wrong.push(format!(
                        "{way:?}, in_shell {in_shell}: expected {expected}\n  got      {}",
                        got.join(" ")
                    ));
                }
            };
            apply(&mut c, js_child(8, Some(6)));
            write(&mut c, || set_kids(&[10, 0, 11]));
            apply(&mut c, vec![js_removes(4)]);
            let _ = c.commit();
            check(&c, "row-10 kid-8 kid-6 row-11 tail");
            apply(&mut c, js_child(10, None));
            let _ = c.commit();
            check(&c, "row-10 kid-8 kid-6 kid-10 row-11 tail");
            write(&mut c, || set_kids(&[10, 0, 12, 11]));
            apply(&mut c, js_child(12, None));
            let _ = c.commit();
            check(&c, "row-10 kid-8 kid-6 kid-10 kid-12 row-12 row-11 tail");
            write(&mut c, || set_kids(&[0]));
            apply(&mut c, js_child(14, None));
            let _ = c.commit();
            check(&c, "kid-8 kid-6 kid-10 kid-12 kid-14 tail");
            // All of them out, and some in again.
            apply(&mut c, [8, 6, 10, 12, 14].map(js_removes).into());
            let _ = c.commit();
            write(&mut c, || set_kids(&[0, 13]));
            apply(&mut c, js_child(16, None));
            let _ = c.commit();
            check(&c, "kid-16 row-13 tail");
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// Rows by [`KIDS`], of which the one with key 0 is a region with another in
/// it, which shows a view while the pages are odd.
#[component]
fn RowsAroundRegions(_props: GroupProps) -> impl IntoElement {
    let rows = signal(vec![0u32]);
    KIDS.with(|s| s.set(Some(rows)));
    let pages = signal(0u32);
    PAGES.with(|s| s.set(Some(pages)));
    let rows = each(
        rows,
        |&i| i,
        move |i, _| match i.get_untracked() {
            0 => when(
                || true,
                move || when(move || pages.get() % 2 == 1, || view().test_id("late")),
            )
            .into_element(),
            i => view().test_id(&format!("row-{i}")).into_element(),
        },
    );
    view()
        .test_id("row")
        .child(rows)
        .child(view().test_id("tail"))
}

/// What a region in a row that stays shows later goes before the row that
/// follows then, not the one that did as the row was made.
#[test]
fn a_region_in_a_row_that_stays_shows_before_what_follows_now() {
    for (rows, expected) in [
        (&[0, 1][..], "late row-1 tail"),
        (&[0, 2, 1], "late row-2 row-1 tail"),
        (&[3, 0, 2], "row-3 late row-2 tail"),
        (&[3, 0], "row-3 late tail"),
    ] {
        let mut c = mount_js::<RowsAroundRegions>(&[]);
        write(&mut c, || set_kids(&[0, 1]));
        write(&mut c, || set_kids(rows));
        write(&mut c, || set_pages(1));
        assert_eq!(within(&c, 2).join(" "), expected, "{rows:?}");
    }
}

/// Rows by [`KIDS`]: the one with key 0 shows a view and the children while
/// the pages are odd, the one with key 1 always shows the children.
#[component]
fn RowsThatTurn(props: GroupProps) -> impl IntoElement {
    let rows = signal(vec![0u32, 1]);
    KIDS.with(|s| s.set(Some(rows)));
    let pages = signal(0u32);
    PAGES.with(|s| s.set(Some(pages)));
    let kids = props.children;
    let rows = each(
        rows,
        |&i| i,
        move |i, _| match i.get_untracked() {
            0 => when(
                move || pages.get() % 2 == 1,
                move || vec![view().test_id("by").into_element(), kids.into_element()],
            )
            .into_element(),
            1 => kids.into_element(),
            i => view().test_id(&format!("row-{i}")).into_element(),
        },
    );
    view()
        .test_id("row")
        .child(rows)
        .child(view().test_id("tail"))
}

/// The children go from a row to a region in the row before it, which has
/// what follows it from when they were there: with none of them, looking for
/// that must come to an end.
#[test]
fn children_turn_from_a_row_to_the_region_before_it() {
    let many: Vec<NodeId> = (2..42).map(|i| i * 2).collect();
    for kids in [&[][..], &[4, 6], &many] {
        for (from, to, before, after) in [
            (&[0, 1][..], &[0, 2][..], "", "row-2 "),
            (&[9, 0, 1], &[9, 0, 2], "row-9 ", "row-2 "),
            (&[9, 0, 1, 3], &[9, 0], "row-9 ", ""),
        ] {
            let mut c = mount_js::<RowsThatTurn>(kids);
            write(&mut c, || set_kids(from));
            write(&mut c, || {
                set_pages(1);
                set_kids(to);
            });
            let shown: String = kids.iter().map(|k| format!("kid-{k} ")).collect();
            assert_eq!(
                within(&c, 2).join(" "),
                format!("{before}by {shown}{after}tail")
            );
            apply(&mut c, js_child(100, None));
            write(&mut c, || set_kids(from));
            write(&mut c, || set_kids(to));
            assert_eq!(
                within(&c, 2).join(" "),
                format!("{before}by {shown}kid-100 {after}tail")
            );
        }
    }
}

#[derive(Clone, PartialEq, Props)]
struct RowsProps {
    items: crate::element::Items,
}

/// A list whose rows are in a component, or in a view while the pages are odd.
#[component]
fn RowsInTurn(props: RowsProps) -> impl IntoElement {
    let pages = signal(0u32);
    PAGES.with(|s| s.set(Some(pages)));
    view().flex_1().child(dynamic(move || {
        let odd = pages.get() % 2 == 1;
        vec![view().flex_1().list(
            props.items,
            |list| list,
            move |row, _| {
                if odd {
                    view().test_id("own").child(row).into_element()
                } else {
                    shell().child(row).into_element()
                }
            },
        )]
    }))
}

/// What JS made for a row stays in it as the row is made again around it.
#[test]
fn a_list_row_made_again_keeps_what_it_holds() {
    let mut c = mount_js::<EachPager>(&[]);
    let mut registry = Registry::new();
    registry.register::<RowsInTurn>();
    c.set_components(registry);
    let set = |id, prop| Op::SetProp { id, prop };
    let insert = |parent, child| Op::Insert {
        parent,
        child,
        before: None,
    };
    let name = std::any::type_name::<RowsInTurn>();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 30,
                tag: Tag::View,
            },
            set(30, crate::Prop::Component(name.into())),
            Op::Create {
                id: 32,
                tag: Tag::List,
            },
            set(32, crate::Prop::ComponentSlot("items".into())),
            insert(30, 32),
            insert(ROOT_ID, 30),
            Op::Create {
                id: 40,
                tag: Tag::View,
            },
            set(40, crate::Prop::Slot(crate::CellSlot::Item(0))),
            Op::Create {
                id: 42,
                tag: Tag::View,
            },
            set(42, crate::Prop::TestId(Some("kid-42".into()))),
            insert(40, 42),
            insert(32, 40),
        ],
    );
    let _ = c.commit();
    assert_eq!(within(&c, 32), ["row", "kid-42"]);
    for (pages, row) in [(1, "own"), (2, "row"), (3, "own"), (5, "own")] {
        write(&mut c, || set_pages(pages));
        assert_eq!(within(&c, 32), [row, "kid-42"], "{pages} pages");
    }
}

/// Children JS makes while they show.
#[derive(Clone, PartialEq, Props)]
struct LazyGroupProps {
    #[prop(lazy)]
    children: crate::element::Prop<Children>,
}

/// Shows its children one by one while the pages are even.
#[component]
fn Folds(props: LazyGroupProps) -> impl IntoElement {
    let pages = signal(0);
    PAGES.with(|s| s.set(Some(pages)));
    view().test_id("row").child(when(
        move || pages.get().is_multiple_of(2),
        move || view().children_each(props.children.get(), |child, _| child),
    ))
}

/// JS hears that lazy children placed one by one are not any more, as it does
/// of those placed together, and makes them again as they are.
#[test]
fn lazy_children_one_by_one_go_as_their_region_closes() {
    let mut c = mount_js::<Folds>(&[]);
    let wanted = |c: &mut Core<FakeEngine>| {
        let mut events = Vec::new();
        c.take_events(&mut events);
        let wanted = events.into_iter().filter_map(|event| match event {
            crate::element::JsEvent::Children { host: 2, wanted } => Some(wanted),
            _ => None,
        });
        wanted.collect::<Vec<_>>()
    };
    assert_eq!(wanted(&mut c), [true], "mounted");
    apply(&mut c, js_child(4, None));
    let _ = c.commit();
    assert_eq!(within(&c, 2), ["kid-4"]);
    write(&mut c, || set_pages(1));
    assert_eq!(wanted(&mut c), [false], "closed");
    apply(&mut c, vec![js_removes(4)]);
    let _ = c.commit();
    write(&mut c, || set_pages(2));
    assert_eq!(wanted(&mut c), [true], "open again");
    apply(&mut c, js_child(6, None));
    let _ = c.commit();
    assert_eq!(within(&c, 2), ["kid-6"]);
}

/// How the row of [`RowsAroundSlot`] with key 0 places the slot.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PlacedAs {
    /// The slot's own element, with nothing set on it.
    Plain,
    /// With a style.
    Styled,
    /// In a region of the row's own.
    When,
    /// By [`crate::element::Prop::place`], which makes a region.
    Place,
}

thread_local! {
    /// How the slot is placed, and whether in another component's content.
    static PLACED_AS: Cell<(PlacedAs, bool)> = const { Cell::new((PlacedAs::Plain, false)) };
}

/// Rows by [`KIDS`], none at first: the one with key 0 is the slot, as
/// [`PLACED_AS`] says, the one with key 20 is [`pages`], and the others are a
/// view of their own.
#[component]
fn RowsAroundSlot(props: LabeledProps) -> impl IntoElement {
    let (placed_as, in_shell) = PLACED_AS.with(Cell::get);
    let rows = signal(Vec::<u32>::new());
    KIDS.with(|s| s.set(Some(rows)));
    let label = props.label;
    let slot = move || label.get_untracked().expect("a slot").element();
    let rows = each(
        rows,
        |&i| i,
        move |i, _| match (i.get_untracked(), placed_as) {
            (0, PlacedAs::Plain) => slot().into_element(),
            (0, PlacedAs::Styled) => slot().p_2().into_element(),
            (0, PlacedAs::When) => when(|| true, slot).into_element(),
            (0, PlacedAs::Place) => label.place(|s| s),
            (20, _) => pages(0),
            (i, _) => view().test_id(&format!("row-{i}")).into_element(),
        },
    );
    let tail = view().test_id("tail");
    if in_shell {
        shell().child(rows).child(tail).into_element()
    } else {
        view().child(rows).child(tail).into_element()
    }
}

/// Fills the slot of a [`RowsAroundSlot`] with pages.
#[component]
fn FillsRowsAroundSlot(_props: GroupProps) -> impl IntoElement {
    view().child(RowsAroundSlot::element(LabeledProps::default()).fill("label", pages(1)))
}

/// A [`RowsAroundSlot`], whose slot JS fills (holder 4, with `page-0` in it)
/// or Rust.
fn mount_rows_around_slot(by_js: bool, placed_as: PlacedAs, in_shell: bool) -> Core<FakeEngine> {
    PLACED_AS.with(|s| s.set((placed_as, in_shell)));
    if !by_js {
        return mount_js::<FillsRowsAroundSlot>(&[]);
    }
    let mut c = mount_js::<RowsAroundSlot>(&[]);
    js_fills_slot(&mut c);
    c
}

/// JS fills slot `label` of the component: holder 4, with `page-0` in it.
fn js_fills_slot(c: &mut Core<FakeEngine>) {
    let create = |id| Op::Create { id, tag: Tag::View };
    let insert = |parent, child| Op::Insert {
        parent,
        child,
        before: None,
    };
    let set = |id, prop| Op::SetProp { id, prop };
    let ops = vec![
        create(4),
        set(4, crate::Prop::ComponentSlot("label".into())),
        create(6),
        set(6, crate::Prop::TestId(Some("page-0".into()))),
        insert(4, 6),
        insert(2, 4),
    ];
    apply(c, ops);
    let _ = c.commit();
}

/// What a [`RowsAroundSlot`] shows, and how many rows that stayed it lost.
fn around_slot(c: &Core<FakeEngine>) -> (String, usize) {
    let mut ids = within(c, 2);
    ids.retain(|id| id != "row");
    (ids.join(" "), c.components.kept_rows_gone.take())
}

/// What it should show with `rows` and `count` pages in the slot.
fn expected_around_slot(rows: &[u32], count: u32) -> String {
    let mut ids = Vec::new();
    for &i in rows {
        match i {
            0 => ids.extend((0..count).map(|i| format!("page-{i}"))),
            _ => ids.push(format!("row-{i}")),
        }
    }
    ids.push("tail".into());
    ids.join(" ")
}

/// The row of an `each` that is a slot itself keeps what fills the slot, and
/// its place, as rows come, go and move around it.
#[test]
fn a_slot_stays_in_a_row_that_stays() {
    let mut wrong = Vec::new();
    for (by_js, placed_as, in_shell) in [
        (false, PlacedAs::Plain, false),
        (false, PlacedAs::Plain, true),
        (false, PlacedAs::Styled, false),
        (false, PlacedAs::Styled, true),
        (true, PlacedAs::Plain, false),
        (true, PlacedAs::Styled, false),
        (true, PlacedAs::When, false),
        (true, PlacedAs::Place, false),
    ] {
        let mut c = mount_rows_around_slot(by_js, placed_as, in_shell);
        let mut check = |c: &Core<FakeEngine>, step: &str, expected: String| {
            let (got, gone) = around_slot(c);
            if got != expected || gone != 0 {
                wrong.push(format!(
                    "by_js {by_js}, {placed_as:?}, in_shell {in_shell}: {step}, {gone} kept rows \
                     gone\n  got      {got}\n  expected {expected}"
                ));
            }
        };
        let steps: [&[u32]; 10] = [
            &[0],
            &[0, 1],
            &[2, 0, 1],
            &[3, 2, 0, 1, 5],
            &[0, 3, 2, 1, 5],
            &[1, 5, 3, 0],
            &[7, 0],
            &[0],
            &[8, 9, 0, 10],
            &[10, 0, 8],
        ];
        for (step, rows) in steps.into_iter().enumerate() {
            write(&mut c, || set_kids(rows));
            // What fills it grows and shrinks in its place.
            let count = if by_js { 1 } else { [1, 3, 0, 2][step % 4] };
            if !by_js {
                write(&mut c, || set_pages(count));
            }
            check(&c, &format!("{rows:?}"), expected_around_slot(rows, count));
        }
        // (A region in the row that has the slot is not told that it left.)
        if by_js && matches!(placed_as, PlacedAs::Plain | PlacedAs::Styled) {
            // Taken out by JS, the slot's node is not put back by the row it
            // was in, and nothing goes before it.
            write(&mut c, || set_kids(&[11, 20, 0, 12]));
            apply(&mut c, vec![js_removes(4)]);
            let _ = c.commit();
            check(&c, "taken out", "row-11 row-12 tail".into());
            // (Rows that stay where they were are not matched again.)
            write(&mut c, || set_kids(&[11, 20, 0, 12, 14]));
            check(&c, "a row added", "row-11 row-12 row-14 tail".into());
            write(&mut c, || set_kids(&[11, 20, 0, 12]));
            check(&c, "and gone", "row-11 row-12 tail".into());
            write(&mut c, || set_kids(&[13, 11, 20, 0, 12]));
            check(&c, "rows after", "row-13 row-11 row-12 tail".into());
            write(&mut c, || set_pages(2));
            let pages = "row-13 row-11 page-0 page-1 row-12 tail";
            check(&c, "pages after", pages.into());
            // Put back, it shows in a row made since, and goes with that one.
            let back = Op::Insert {
                parent: 2,
                child: 4,
                before: None,
            };
            apply(&mut c, vec![back]);
            let _ = c.commit();
            write(&mut c, || set_kids(&[12]));
            write(&mut c, || set_kids(&[12, 0]));
            check(&c, "put back", "row-12 page-0 tail".into());
            write(&mut c, || set_kids(&[12]));
            check(&c, "gone", "row-12 tail".into());
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Rows by [`KIDS`], those with key 0 and 30 the slot itself, then the slot
/// again while [`GATE`] is open.
#[component]
fn SlotTwice(props: LabeledProps) -> impl IntoElement {
    let rows = signal(Vec::<u32>::new());
    KIDS.with(|s| s.set(Some(rows)));
    let gate = signal(false);
    GATE.with(|s| s.set(Some(gate)));
    let label = props.label;
    let slot = move || label.get_untracked().expect("a slot").element();
    view()
        .child(each(
            rows,
            |&i| i,
            move |i, _| match i.get_untracked() {
                0 | 30 => slot().into_element(),
                i => view().test_id(&format!("row-{i}")).into_element(),
            },
        ))
        .child(when(move || gate.get(), slot))
        .child(view().test_id("tail"))
}

/// Fills the slot of a [`SlotTwice`].
#[component]
fn FillsSlotTwice(_props: GroupProps) -> impl IntoElement {
    view().child(SlotTwice::element(LabeledProps::default()).fill("label", pages(1)))
}

/// A row that is a slot and stays does not take back what a newer place of
/// the slot shows, in a region after the rows or in a row added later.
#[test]
fn a_row_that_stays_leaves_its_slot_to_a_newer_place() {
    for by_js in [false, true] {
        let mount = || {
            let mut c = if by_js {
                let mut c = mount_js::<SlotTwice>(&[]);
                js_fills_slot(&mut c);
                c
            } else {
                mount_js::<FillsSlotTwice>(&[])
            };
            // (Now that something fills the slot: it is none before.)
            write(&mut c, || set_kids(&[0]));
            c
        };
        let open = |is| GATE.with(Cell::get).unwrap().set(is);
        let shows = |c: &Core<FakeEngine>, expected: &str| {
            let (got, gone) = around_slot(c);
            assert_eq!((got.as_str(), gone), (expected, 0), "by_js {by_js}");
        };

        let mut c = mount();
        shows(&c, "page-0 tail");
        write(&mut c, || open(true));
        shows(&c, "page-0 tail");
        write(&mut c, || set_kids(&[0, 1]));
        shows(&c, "row-1 page-0 tail");
        write(&mut c, || set_kids(&[2, 0, 1]));
        shows(&c, "row-2 row-1 page-0 tail");

        let mut c = mount();
        write(&mut c, || set_kids(&[0, 1, 30]));
        shows(&c, "row-1 page-0 tail");
        write(&mut c, || set_kids(&[0, 1, 30, 2]));
        shows(&c, "row-1 page-0 row-2 tail");

        // (The place that took it from the first row is gone by then.)
        let mut c = mount();
        write(&mut c, || open(true));
        write(&mut c, || open(false));
        write(&mut c, || set_kids(&[0, 1, 30]));
        shows(&c, "row-1 page-0 tail");
        write(&mut c, || set_kids(&[0, 1, 30, 2]));
        shows(&c, "row-1 page-0 row-2 tail");
    }
}

thread_local! {
    /// What the row of [`SlotInRows`] with key 0 is, and whether the rows are
    /// another component's content.
    static SLOT_ROW: Cell<(usize, bool)> = const { Cell::new((0, false)) };
}

/// Rows by [`KIDS`]: the one with key 0 has the slot in a region in it, the
/// one with key 100 the children, every third one a region.
#[component]
fn SlotInRows(props: SlottedGroupProps) -> impl IntoElement {
    let (shape, in_shell) = SLOT_ROW.with(Cell::get);
    let rows = signal(vec![0u32]);
    KIDS.with(|s| s.set(Some(rows)));
    let (label, kids) = (props.label, props.children);
    let rows = each(
        rows,
        |&i| i,
        move |i, _| match (i.get_untracked(), shape) {
            (0, 0) => label.place(|s| s),
            (0, 1) => when(|| true, move || label.place(|s| s)).into_element(),
            (0, 2) => {
                when(|| true, move || when(|| true, move || label.place(|s| s))).into_element()
            }
            (0, _) => when(
                || true,
                move || vec![view().test_id("in").into_element(), label.place(|s| s)],
            )
            .into_element(),
            (100, _) => when(|| true, move || kids).into_element(),
            (i, _) if i % 3 == 0 => {
                when(|| true, move || view().test_id(&format!("row-{i}"))).into_element()
            }
            (i, _) => view().test_id(&format!("row-{i}")).into_element(),
        },
    );
    let tail = view().test_id("tail");
    if in_shell {
        shell().child(rows).child(tail).into_element()
    } else {
        view().child(rows).child(tail).into_element()
    }
}

#[derive(Clone, PartialEq, Props)]
struct SlottedGroupProps {
    label: crate::element::Prop<Option<Slot>>,
    children: Children,
}

/// Fills the slot of a [`SlotInRows`] with pages, and passes the children on.
#[component]
fn FillsSlotInRows(props: GroupProps) -> impl IntoElement {
    view().child(
        SlotInRows::element(SlottedGroupProps::default())
            .fill("label", pages(1))
            .child(props.children),
    )
}

/// What [`SlotInRows`] shows of `rows`.
fn slot_in_rows_shown(shape: usize, rows: &[u32], pages: u32, kids: &[NodeId]) -> Vec<String> {
    let mut shown = Vec::new();
    for &i in rows {
        match i {
            0 => {
                shown.extend((shape == 3).then(|| "in".to_string()));
                shown.extend((0..pages).map(|i| format!("page-{i}")));
            }
            100 => shown.extend(kids.iter().map(|k| format!("kid-{k}"))),
            _ => shown.push(format!("row-{i}")),
        }
    }
    shown.push("tail".into());
    shown
}

/// What fills a slot placed in a region in a row stays in that row's place as
/// rows come, go and move around it.
#[test]
fn a_slot_in_a_region_in_a_row_stays_in_its_place() {
    let mut wrong = Vec::new();
    for shape in 0..4 {
        for in_shell in [false, true] {
            SLOT_ROW.with(|s| s.set((shape, in_shell)));
            let kids = [4, 6];
            let mut c = mount_js::<FillsSlotInRows>(&kids);
            let steps: [(&[u32], u32); 12] = [
                (&[0, 1], 1),
                (&[2, 0, 1], 2),
                (&[3, 2, 0, 1, 5], 2),
                (&[3, 2, 0, 1, 5, 7], 0),
                (&[0, 3, 2, 1, 5], 3),
                (&[1, 5, 3, 0], 3),
                (&[1, 5, 3, 0, 6, 8], 1),
                (&[100, 0, 8], 2),
                (&[100, 0, 8, 3], 2),
                (&[3, 0, 100], 1),
                (&[3, 0, 100, 1], 1),
                (&[0], 2),
            ];
            for (rows, count) in steps {
                write(&mut c, || set_kids(rows));
                write(&mut c, || set_pages(count));
                let expected = slot_in_rows_shown(shape, rows, count, &kids);
                let mut got = within(&c, 2);
                got.retain(|id| id != "row");
                if got != expected {
                    wrong.push(format!(
                        "shape {shape}, in_shell {in_shell}: {rows:?}\n  got      {}\n  expected {}",
                        got.join(" "),
                        expected.join(" ")
                    ));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// JS takes what fills a slot out of a [`SlotInRows`] and changes what is
/// around it in the same commit: a child it appends shows, and the slot's
/// content goes as the rows move.
#[test]
fn a_slot_taken_out_as_what_is_around_it_changes_goes_alone() {
    let mut wrong = Vec::new();
    for shape in 0..4 {
        SLOT_ROW.with(|s| s.set((shape, false)));
        let mut check = |c: &Core<FakeEngine>, step: &str, rows: &[u32], pages, kids: &[NodeId]| {
            let expected = slot_in_rows_shown(shape, rows, pages, kids);
            let got = within(c, 2);
            if got != expected {
                wrong.push(format!(
                    "shape {shape}: {step}\n  got      {}\n  expected {}",
                    got.join(" "),
                    expected.join(" ")
                ));
            }
        };
        // The children were put before the slot by a change of the rows.
        let mount = || {
            let mut c = create_js::<SlotInRows>(&[]);
            js_fills_slot(&mut c);
            write(&mut c, || set_kids(&[100, 3, 0]));
            write(&mut c, || set_kids(&[3, 100, 0]));
            c
        };

        let mut c = mount();
        check(&c, "filled", &[3, 100, 0], 1, &[]);
        let mut ops = vec![js_removes(4)];
        ops.extend(js_child(8, None));
        apply(&mut c, ops);
        let _ = c.commit();
        check(&c, "out, and a child", &[3, 100, 0], 0, &[8]);
        apply(&mut c, js_child(10, None));
        let _ = c.commit();
        check(&c, "and another child", &[3, 100, 0], 0, &[8, 10]);

        let mut c = mount();
        apply(&mut c, vec![js_removes(4)]);
        write(&mut c, || set_kids(&[0, 100, 6]));
        check(&c, "out, and other rows", &[0, 100, 6], 0, &[]);
        apply(&mut c, js_child(8, None));
        let _ = c.commit();
        check(&c, "then a child", &[0, 100, 6], 0, &[8]);
    }
    assert!(
        wrong.is_empty(),
        "{} wrong steps\n\n{}",
        wrong.len(),
        wrong.join("\n\n")
    );
}

/// A view made again by a region, as [`KIDS`] says: more views, then the slot
/// and the children, each in a region, in a view or a component.
#[component]
fn SlotRedrawn(props: SlottedGroupProps) -> impl IntoElement {
    let (_, in_shell) = SLOT_ROW.with(Cell::get);
    let rows = signal(vec![1u32]);
    KIDS.with(|s| s.set(Some(rows)));
    let (label, kids) = (props.label, props.children);
    view().child(dynamic(move || {
        let row = |i: u32| view().test_id(&format!("row-{i}"));
        let mut content: Vec<AnyElement> = rows
            .get()
            .into_iter()
            .map(|i| row(i).into_element())
            .collect();
        content.push(when(|| true, move || label.place(|s| s)).into_element());
        content.push(view().test_id("between").into_element());
        content.push(when(|| true, move || kids).into_element());
        content.push(view().test_id("tail").into_element());
        vec![if in_shell {
            shell().children(content).into_element()
        } else {
            view().children(content).into_element()
        }]
    }))
}

#[component]
fn FillsSlotRedrawn(props: GroupProps) -> impl IntoElement {
    view().child(
        SlotRedrawn::element(SlottedGroupProps::default())
            .fill("label", pages(1))
            .child(props.children),
    )
}

/// The views before a region with a slot, or with the children, show as the
/// view they are in is made again.
#[test]
fn views_before_a_slot_in_a_region_come_and_go() {
    for in_shell in [false, true] {
        SLOT_ROW.with(|s| s.set((0, in_shell)));
        let mut c = mount_js::<FillsSlotRedrawn>(&[4, 6]);
        let steps: [(&[u32], u32); 7] = [
            (&[1], 1),
            (&[1, 2], 2),
            (&[3, 1, 2], 2),
            (&[3], 0),
            (&[], 3),
            (&[1, 2, 3], 3),
            (&[2, 3, 1], 1),
        ];
        for (rows, count) in steps {
            write(&mut c, || set_kids(rows));
            write(&mut c, || set_pages(count));
            let mut expected: Vec<String> = rows.iter().map(|i| format!("row-{i}")).collect();
            expected.extend((0..count).map(|i| format!("page-{i}")));
            expected.extend(["between", "kid-4", "kid-6", "tail"].map(String::from));
            let mut got = within(&c, 2);
            got.retain(|id| id != "row");
            assert_eq!(got, expected, "in_shell {in_shell}, rows {rows:?}");
        }
    }
}

/// The children one by one, each row with the slot after its child: the last
/// row has what fills it.
#[component]
fn SlotAfterEach(props: SlottedGroupProps) -> impl IntoElement {
    let label = props.label;
    view().children_each(props.children, move |child, _| {
        when(
            || true,
            move || vec![child.into_element(), label.place(|s| s)],
        )
    })
}

#[component]
fn FillsSlotAfterEach(props: GroupProps) -> impl IntoElement {
    view().child(
        SlotAfterEach::element(SlottedGroupProps::default())
            .fill("label", pages(1))
            .child(props.children),
    )
}

/// A child JS takes out and puts back where it was, in one commit, shows again
/// in a row that stays before a slot.
#[test]
fn a_child_put_back_shows_in_rows_with_a_slot() {
    for kids in [&[4, 6][..], &[4]] {
        for child in kids {
            let mut c = mount_js::<FillsSlotAfterEach>(kids);
            let before = kids.iter().copied().find(|k| k > child);
            for _ in 0..2 {
                c.apply(Op::Remove {
                    parent: 2,
                    child: *child,
                })
                .unwrap();
                c.apply(Op::Insert {
                    parent: 2,
                    child: *child,
                    before,
                })
                .unwrap();
                let _ = c.commit();
                let mut expected: Vec<String> = kids.iter().map(|k| format!("kid-{k}")).collect();
                expected.push("page-0".into());
                assert_eq!(within(&c, 2), expected, "of {kids:?}, {child}");
            }
        }
    }
}

#[derive(Clone, PartialEq, Props)]
struct TwoSlotsProps {
    label: crate::element::Prop<Option<Slot>>,
    other: crate::element::Prop<Option<Slot>>,
    children: Children,
}

/// Rows by [`KIDS`], none at first: the one with key 0 is slot `label` itself, the one with
/// key 30 has slot `other`, in a region in it or itself ([`SLOT_ROW`]), the one with key 100 the
/// children. A region after them has `label` instead while [`LENT`] says so.
#[component]
fn SlotLentByRow(props: TwoSlotsProps) -> impl IntoElement {
    let (shape, in_shell) = SLOT_ROW.with(Cell::get);
    let (rows, lent) = (signal(Vec::<u32>::new()), signal(false));
    KIDS.with(|s| s.set(Some(rows)));
    LENT.with(|s| s.set(Some(lent)));
    let (label, other, kids) = (props.label, props.other, props.children);
    let slot = move || label.get_untracked().expect("a slot").element();
    let rows = each(
        rows,
        |&i| i,
        move |i, _| match i.get_untracked() {
            0 => slot().into_element(),
            30 if shape == 1 => {
                let other = other.get_untracked().expect("a slot");
                other.element().into_element()
            }
            30 => when(|| true, move || other.place(|s| s)).into_element(),
            100 => when(|| true, move || kids).into_element(),
            i => view().test_id(&format!("row-{i}")).into_element(),
        },
    );
    let lent = when(move || lent.get(), slot);
    let tail = view().test_id("tail");
    if in_shell {
        shell().child(rows).child(lent).child(tail).into_element()
    } else {
        view().child(rows).child(lent).child(tail).into_element()
    }
}

thread_local! {
    /// Whether the region after the rows of a [`SlotLentByRow`] has the slot.
    static LENT: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
}

#[component]
fn FillsSlotLentByRow(props: GroupProps) -> impl IntoElement {
    view().child(
        SlotLentByRow::element(TwoSlotsProps::default())
            .fill("label", view().test_id("label"))
            .fill("other", pages(1))
            .child(props.children),
    )
}

/// What fills a slot comes back to the row that is the slot once the place
/// that had it since is gone, also as the list leaves the rows that stay
/// before another slot, or the children, alone. What goes before it then
/// goes before it later too.
#[test]
fn a_slot_comes_back_to_its_row_before_another_slot() {
    let mut wrong = Vec::new();
    let firsts: [&[u32]; 6] = [
        &[0, 30],
        &[0, 100],
        &[0, 30, 100],
        &[30, 0],
        &[100, 0],
        &[1, 0, 2, 30],
    ];
    for (shape, in_shell) in [(0, false), (0, true), (1, false), (1, true)] {
        for first in firsts {
            for more in [&[5u32][..], &[5, 6, 7, 8]] {
                SLOT_ROW.with(|s| s.set((shape, in_shell)));
                let mut c = mount_js::<FillsSlotLentByRow>(&[4, 6]);
                write(&mut c, || set_kids(first));
                for on in [true, false] {
                    write(&mut c, || LENT.with(Cell::get).expect("mounted").set(on));
                }
                let rows = [first, more].concat();
                write(&mut c, || set_kids(&rows));
                for count in [1, 3] {
                    write(&mut c, || set_pages(count));
                    let mut expected = Vec::new();
                    for &i in &rows {
                        match i {
                            0 => expected.push("label".to_string()),
                            30 => expected.extend((0..count).map(|i| format!("page-{i}"))),
                            100 => expected.extend(["kid-4", "kid-6"].map(String::from)),
                            _ => expected.push(format!("row-{i}")),
                        }
                    }
                    expected.push("tail".into());
                    let mut got = within(&c, 2);
                    got.retain(|id| id != "row");
                    if got != expected {
                        wrong.push(format!(
                            "shape {shape}, in_shell {in_shell}: {rows:?}, {count} pages\n  \
                             got      {}\n  expected {}",
                            got.join(" "),
                            expected.join(" ")
                        ));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

thread_local! {
    /// The rows of the region in the first row of a [`SlotInRowRegion`].
    static INNER: Cell<Option<Signal<Vec<u32>>>> = const { Cell::new(None) };
}

/// Its children one by one, in place of the one with id 4 a region of rows by
/// [`INNER`]: 30 has slot `other` in a region, the others are views. Then, by
/// [`KIDS`], one more such region as row 50, slot `label` as rows 0 (itself)
/// and 10 (in a region), and views. While [`LENT`] says so a region after
/// them has `label` instead.
#[component]
fn SlotInRowRegion(props: TwoSlotsProps) -> impl IntoElement {
    let (_, in_shell) = SLOT_ROW.with(Cell::get);
    let (rows, inner) = (signal(Vec::<u32>::new()), signal(vec![30u32]));
    let lent = signal(false);
    KIDS.with(|s| s.set(Some(rows)));
    INNER.with(|s| s.set(Some(inner)));
    LENT.with(|s| s.set(Some(lent)));
    let (label, other) = (props.label, props.other);
    let slot = move || label.get_untracked().expect("a slot").element();
    let region = move || {
        each(
            inner,
            |&i| i,
            move |i, _| match i.get_untracked() {
                30 => when(|| true, move || other.place(|s| s)).into_element(),
                i => view().test_id(&format!("in-{i}")).into_element(),
            },
        )
        .into_element()
    };
    let rows = each(
        rows,
        |&i| i,
        move |i, _| match i.get_untracked() {
            0 => slot().into_element(),
            10 => when(|| true, slot).into_element(),
            50 => region(),
            i => view().test_id(&format!("row-{i}")).into_element(),
        },
    );
    let kids = move |child: Child, _| {
        if format!("{child:?}").contains("Js(4,") {
            region()
        } else {
            child.into_element()
        }
    };
    let lent = when(move || lent.get(), slot);
    let tail = view().test_id("tail");
    if in_shell {
        let all = shell().children_each(props.children, kids);
        all.child(rows).child(lent).child(tail).into_element()
    } else {
        let all = view().children_each(props.children, kids);
        all.child(rows).child(lent).child(tail).into_element()
    }
}

#[component]
fn FillsSlotInRowRegion(props: GroupProps) -> impl IntoElement {
    view().child(
        SlotInRowRegion::element(TwoSlotsProps::default())
            .fill("label", view().test_id("label"))
            .fill("other", view().test_id("other"))
            .child(props.children),
    )
}

/// A region in a row that stays may place a row of its own by what left since:
/// the rows put it where it goes, also with a slot among them.
#[test]
fn rows_that_stay_around_a_slot_are_put_in_order() {
    let mut wrong = Vec::new();
    for in_shell in [false, true] {
        let mut check = |c: &Core<FakeEngine>, step: &str, expected: &str| {
            let mut got = within(c, 2);
            got.retain(|id| id != "row");
            let got = got.join(" ");
            if got != expected {
                wrong.push(format!(
                    "in_shell {in_shell}, {step}\n  got      {got}\n  expected {expected}"
                ));
            }
        };
        let set_inner = |rows: &[u32]| {
            INNER.with(Cell::get).expect("mounted").set(rows.to_vec());
        };
        SLOT_ROW.with(|s| s.set((0, in_shell)));

        // The child after the region leaves as the region gets a row.
        let mut c = mount_js::<FillsSlotInRowRegion>(&[4, 6]);
        check(&c, "mounted", "other kid-6 tail");
        {
            let _entered = c.components.runtime.enter();
            set_inner(&[30, 5]);
        }
        apply(&mut c, vec![js_removes(6)]);
        let _ = c.commit();
        check(&c, "a child left", "other in-5 tail");

        // The slot after the region is elsewhere as the region gets a row.
        for (slot, step) in [(0, "slot itself"), (10, "slot in a region")] {
            let mut c = mount_js::<FillsSlotInRowRegion>(&[]);
            write(&mut c, || set_kids(&[50, slot, 1]));
            check(&c, step, "other label row-1 tail");
            write(&mut c, || LENT.with(Cell::get).expect("mounted").set(true));
            check(&c, step, "other row-1 label tail");
            write(&mut c, || set_inner(&[30, 5]));
            write(&mut c, || set_kids(&[50, slot, 1, 2]));
            check(&c, step, "other in-5 row-1 row-2 label tail");
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Where a [`LinesBeforeSlot`] has its lines and the slot.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LinesAt {
    /// Both straight in the view.
    View,
    /// Each a row of one `each`.
    Rows,
    /// Each in a region of a row of its own.
    RegionsInRows,
    /// The lines in a region in one, the slot a row of an `each` after it.
    Regions,
}

thread_local! {
    static LINES: Cell<Option<Signal<u32>>> = const { Cell::new(None) };
    static SHOWN: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
    static LINES_AT: Cell<LinesAt> = const { Cell::new(LinesAt::View) };
}

/// As many lines as [`LINES`] says, the slot, a row and a tail, then the slot
/// again while [`GATE`] is open: at once if something fills the slot, else
/// once [`SHOWN`] is set. The slot is asked for untracked, so what places it
/// does not run as it is filled or emptied.
#[component]
fn LinesBeforeSlot(props: LabeledProps) -> impl IntoElement {
    let shape = LINES_AT.with(Cell::get);
    let rows = signal(match shape {
        LinesAt::Rows | LinesAt::RegionsInRows => vec![0, 1, 2],
        LinesAt::View | LinesAt::Regions => vec![1, 2],
    });
    KIDS.with(|s| s.set(Some(rows)));
    let gate = signal(false);
    GATE.with(|s| s.set(Some(gate)));
    let count = signal(1);
    LINES.with(|s| s.set(Some(count)));
    let lines = move || {
        dynamic(move || {
            (0..count.get())
                .map(|i| view().test_id(&format!("line-{i}")).into_element())
                .collect::<Vec<_>>()
        })
    };
    let label = props.label;
    let slot = move || label.get_untracked().map(|slot| slot.element());
    let rows = move || {
        each(
            rows,
            |&i| i,
            move |i, _| match i.get_untracked() {
                0 if shape == LinesAt::RegionsInRows => when(|| true, lines).into_element(),
                0 => lines().into_element(),
                1 if shape == LinesAt::RegionsInRows => when(|| true, slot).into_element(),
                1 => slot().expect("a slot").into_element(),
                i => view().test_id(&format!("row-{i}")).into_element(),
            },
        )
    };
    let content = move || {
        let content = match shape {
            LinesAt::View => view()
                .child(lines())
                .child(slot())
                .child(view().test_id("row-2")),
            LinesAt::Rows | LinesAt::RegionsInRows => view().child(rows()),
            LinesAt::Regions => view().child(when(|| true, lines)).child(rows()),
        };
        content
            .child(view().test_id("tail"))
            .child(when(move || gate.get(), slot))
    };
    if slot().is_some() {
        return content();
    }
    let shown = signal(false);
    SHOWN.with(|s| s.set(Some(shown)));
    view().child(when(move || shown.get(), content))
}

/// Fills the slot of a [`LinesBeforeSlot`] with pages.
#[component]
fn FillsLinesBeforeSlot(_props: GroupProps) -> impl IntoElement {
    view().child(LinesBeforeSlot::element(LabeledProps::default()).fill("label", pages(1)))
}

/// A region before a slot puts what comes later in its place when what filled
/// the slot is gone, or is in a newer place of the slot.
#[test]
fn a_region_keeps_its_place_as_the_slot_after_it_goes() {
    let set_lines = |n| LINES.with(Cell::get).unwrap().set(n);
    let open = |is| GATE.with(Cell::get).unwrap().set(is);
    let mut wrong = Vec::new();
    for at in [
        LinesAt::View,
        LinesAt::Rows,
        LinesAt::RegionsInRows,
        LinesAt::Regions,
    ] {
        for (by_js, at_once) in [(true, true), (true, false), (false, false)] {
            LINES_AT.with(|s| s.set(at));
            let mount = || {
                let mut c = match (by_js, at_once) {
                    (true, true) => create_js::<LinesBeforeSlot>(&[]),
                    (true, false) => mount_js::<LinesBeforeSlot>(&[]),
                    _ => mount_js::<FillsLinesBeforeSlot>(&[]),
                };
                if by_js {
                    js_fills_slot(&mut c);
                }
                if !at_once {
                    write(&mut c, || SHOWN.with(Cell::get).unwrap().set(true));
                }
                c
            };
            let mut check = |c: &Core<FakeEngine>, step: &str, expected: &str| {
                let (got, gone) = around_slot(c);
                if got != expected || gone != 0 {
                    wrong.push(format!(
                        "{at:?}, by_js {by_js}, at_once {at_once}: {step}, {gone} kept rows gone\n  \
                         got      {got}\n  expected {expected}"
                    ));
                }
            };

            let mut c = mount();
            check(&c, "filled", "line-0 page-0 row-2 tail");
            if by_js {
                apply(&mut c, vec![js_removes(4)]);
                let _ = c.commit();
            } else {
                write(&mut c, || set_pages(0));
            }
            check(&c, "emptied", "line-0 row-2 tail");
            write(&mut c, || set_lines(3));
            check(&c, "more lines", "line-0 line-1 line-2 row-2 tail");
            write(&mut c, || set_lines(0));
            write(&mut c, || set_lines(2));
            check(&c, "new lines", "line-0 line-1 row-2 tail");
            if at != LinesAt::View {
                let rows: &[u32] = if at == LinesAt::Regions {
                    &[1, 2, 3]
                } else {
                    &[0, 1, 2, 3]
                };
                write(&mut c, || set_kids(rows));
                check(&c, "a row added", "line-0 line-1 row-2 row-3 tail");
                write(&mut c, || set_lines(3));
                check(&c, "and a line", "line-0 line-1 line-2 row-2 row-3 tail");
            } else if !by_js {
                write(&mut c, || set_pages(2));
                check(&c, "filled again", "line-0 line-1 page-0 page-1 row-2 tail");
                write(&mut c, || set_lines(3));
                let lines = "line-0 line-1 line-2 page-0 page-1 row-2 tail";
                check(&c, "and a line", lines);
            }

            let mut c = mount();
            write(&mut c, || open(true));
            check(&c, "moved", "line-0 row-2 tail page-0");
            write(&mut c, || set_lines(2));
            check(&c, "a line after", "line-0 line-1 row-2 tail page-0");
            write(&mut c, || set_lines(0));
            write(&mut c, || set_lines(1));
            check(&c, "a new line", "line-0 row-2 tail page-0");
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The row after the slot of a [`LinesInLazyRows`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum RowAfter {
    One,
    Two,
    Region,
}

thread_local! {
    static ROW_AFTER: Cell<RowAfter> = const { Cell::new(RowAfter::One) };
}

/// Forty rows in a scroll view: lines ([`LINES`]) in row 30, the slot in row 31
/// (or with the lines, at [`LinesAt::View`]), and a [`RowAfter`] after it, the
/// first of those that wait as placeholders. After the rows, the slot again
/// while [`GATE`] is open. Shown once [`SHOWN`] is set.
#[component]
fn LinesInLazyRows(props: LabeledProps) -> impl IntoElement {
    let at = LINES_AT.with(Cell::get);
    let row_after = ROW_AFTER.with(Cell::get);
    let gate = signal(false);
    GATE.with(|s| s.set(Some(gate)));
    let shown = signal(false);
    SHOWN.with(|s| s.set(Some(shown)));
    let count = signal(1);
    LINES.with(|s| s.set(Some(count)));
    let lines = move || {
        dynamic(move || {
            (0..count.get())
                .map(|i| view().test_id(&format!("line-{i}")).into_element())
                .collect::<Vec<_>>()
        })
        .into_element()
    };
    let label = props.label;
    let slot = move || {
        let slot = label.get_untracked().expect("a slot");
        slot.element().into_element()
    };
    let after = |i: &str| view().test_id(&format!("after{i}")).h(px(20.0));
    let rows = move || {
        each(
            || (0..40).collect::<Vec<u32>>(),
            |&i| i,
            move |i, _| {
                let row = match (i.get_untracked(), at) {
                    (30, LinesAt::View) => view().h(px(20.0)).into_element(),
                    (30, LinesAt::Rows) => lines(),
                    (30, _) => when(|| true, lines).into_element(),
                    (31, LinesAt::View) => {
                        when(|| true, move || vec![lines(), slot()]).into_element()
                    }
                    (31, LinesAt::RegionsInRows) => when(|| true, slot).into_element(),
                    (31, _) => slot(),
                    (32, _) => match row_after {
                        RowAfter::One => after("").into_element(),
                        RowAfter::Two => {
                            return vec![after("-0").into_element(), after("-1").into_element()];
                        }
                        RowAfter::Region => when(|| true, move || after("")).into_element(),
                    },
                    _ => view().h(px(20.0)).into_element(),
                };
                vec![row]
            },
        )
    };
    let content = move || {
        let content = view().child(rows()).child(when(move || gate.get(), slot));
        scroll().test_id("scroll").h(px(100.0)).child(content)
    };
    view().child(when(move || shown.get(), content))
}

/// Fills the slot of a [`LinesInLazyRows`] with pages.
#[component]
fn FillsLinesInLazyRows(_props: GroupProps) -> impl IntoElement {
    view().child(LinesInLazyRows::element(LabeledProps::default()).fill("label", pages(1)))
}

/// A region before a row whose slot is gone puts what comes later before the
/// row that takes the place of the placeholder after them.
#[test]
fn a_region_before_a_slot_that_left_follows_the_placeholder_after_it() {
    let set_lines = |n| LINES.with(Cell::get).unwrap().set(n);
    let mut wrong = Vec::new();
    let ways = [(true, false), (true, true), (false, false), (false, true)];
    for at in [
        LinesAt::View,
        LinesAt::Rows,
        LinesAt::RegionsInRows,
        LinesAt::Regions,
    ] {
        for row_after in [RowAfter::One, RowAfter::Two, RowAfter::Region] {
            for (by_js, moved) in ways {
                LINES_AT.with(|s| s.set(at));
                ROW_AFTER.with(|s| s.set(row_after));
                let mut c = if by_js {
                    let mut c = create_js::<LinesInLazyRows>(&[]);
                    js_fills_slot(&mut c);
                    c
                } else {
                    mount_js::<FillsLinesInLazyRows>(&[])
                };
                write(&mut c, || SHOWN.with(Cell::get).unwrap().set(true));
                let after = match row_after {
                    RowAfter::Two => "after-0 after-1",
                    _ => "after",
                };
                let mut check = |c: &Core<FakeEngine>, step: &str, expected: &str| {
                    let mut got = within(c, 2);
                    got.retain(|id| id != "scroll");
                    let got = got.join(" ");
                    let moved = moved && step != "filled";
                    let expected = format!("{expected}{}", if moved { " page-0" } else { "" });
                    if got != expected {
                        wrong.push(format!(
                            "{at:?}, {row_after:?} after, by_js {by_js}, moved {moved}: {step}\n  \
                         got      {got}\n  expected {expected}"
                        ));
                    }
                };
                check(&c, "filled", "line-0 page-0");
                if moved {
                    write(&mut c, || GATE.with(Cell::get).unwrap().set(true));
                } else if by_js {
                    apply(&mut c, vec![js_removes(4)]);
                    let _ = c.commit();
                } else {
                    write(&mut c, || set_pages(0));
                }
                // The lines go before the placeholder now.
                write(&mut c, || set_lines(2));
                check(&c, "emptied", "line-0 line-1");
                let scroll = c.nodes.iter().find_map(|(_, node)| {
                    let id = node.props.as_deref()?.test_id.as_deref()?;
                    (id == "scroll").then_some(node.id)
                });
                let end = point(Points::ZERO, Points(560.0));
                c.set_scroll_offset(scroll.expect("the scroll view"), end, 0);
                while c.commit().is_some() {}
                check(&c, "the row made", &format!("line-0 line-1 {after}"));
                write(&mut c, || set_lines(3));
                check(&c, "a line", &format!("line-0 line-1 line-2 {after}"));
                write(&mut c, || set_lines(0));
                write(&mut c, || set_lines(1));
                check(&c, "a new line", &format!("line-0 {after}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Rows by [`KIDS`], the first with lines ([`LINES`]) last in it: after rows by
/// [`INNER`], with the slot the row after it, or else before the slot.
#[component]
fn LinesLastInRow(props: LabeledProps) -> impl IntoElement {
    let slot_is_row = LINES_AT.with(Cell::get) == LinesAt::Rows;
    let rows = signal(if slot_is_row {
        vec![0, 1, 2]
    } else {
        vec![0, 2]
    });
    KIDS.with(|s| s.set(Some(rows)));
    let inner = signal(vec![0u32]);
    INNER.with(|s| s.set(Some(inner)));
    let count = signal(1);
    LINES.with(|s| s.set(Some(count)));
    let lines = move || {
        dynamic(move || {
            (0..count.get())
                .map(|i| view().test_id(&format!("line-{i}")).into_element())
                .collect::<Vec<_>>()
        })
        .into_element()
    };
    let label = props.label;
    let slot = move || {
        label
            .get_untracked()
            .expect("a slot")
            .element()
            .into_element()
    };
    let rows = each(
        rows,
        |&i| i,
        move |i, _| match i.get_untracked() {
            0 if slot_is_row => each(
                inner,
                |&i| i,
                move |i, _| match i.get_untracked() {
                    0 => lines(),
                    i => view().test_id(&format!("in-{i}")).into_element(),
                },
            )
            .into_element(),
            0 => when(|| true, move || vec![lines(), slot()]).into_element(),
            1 => slot(),
            i => view().test_id(&format!("row-{i}")).into_element(),
        },
    );
    view().child(rows).child(view().test_id("tail"))
}

/// The lines stay in their row once the slot after them is gone, as rows come
/// after it.
#[test]
fn lines_last_in_a_row_stay_in_it_as_the_slot_after_them_goes() {
    let set_lines = |n| LINES.with(Cell::get).unwrap().set(n);
    let mut wrong = Vec::new();
    let mut check = |c: &Core<FakeEngine>, step: &str, expected: &str| {
        let got = around_slot(c).0;
        if got != expected {
            wrong.push(format!("{step}\n  got      {got}\n  expected {expected}"));
        }
    };
    let mount = |at| {
        LINES_AT.with(|s| s.set(at));
        let mut c = create_js::<LinesLastInRow>(&[]);
        js_fills_slot(&mut c);
        c
    };
    let take_out = |c: &mut Core<FakeEngine>| {
        apply(c, vec![js_removes(4)]);
        let _ = c.commit();
    };

    let mut c = mount(LinesAt::Rows);
    check(&c, "the slot a row", "line-0 page-0 row-2 tail");
    take_out(&mut c);
    write(&mut c, || INNER.with(Cell::get).unwrap().set(vec![5, 0]));
    check(&c, "a row before the lines", "in-5 line-0 row-2 tail");
    write(&mut c, || set_kids(&[0, 1, 2, 3]));
    write(&mut c, || set_lines(2));
    check(
        &c,
        "a row more, a line",
        "in-5 line-0 line-1 row-2 row-3 tail",
    );
    write(&mut c, || set_kids(&[0, 1, 4, 2, 3]));
    write(&mut c, || set_lines(3));
    check(
        &c,
        "a row after, a line",
        "in-5 line-0 line-1 line-2 row-4 row-2 row-3 tail",
    );

    let mut c = mount(LinesAt::RegionsInRows);
    check(&c, "the slot in the row", "line-0 page-0 row-2 tail");
    take_out(&mut c);
    write(&mut c, || set_lines(2));
    check(&c, "a line", "line-0 line-1 row-2 tail");
    write(&mut c, || set_kids(&[0, 3, 2]));
    write(&mut c, || set_lines(3));
    check(
        &c,
        "a row after, a line",
        "line-0 line-1 line-2 row-3 row-2 tail",
    );
    assert!(
        wrong.is_empty(),
        "{} wrong steps\n\n{}",
        wrong.len(),
        wrong.join("\n\n")
    );
}

#[derive(Clone, PartialEq, Props)]
struct PanelProps {
    label: crate::element::Prop<Option<Slot>>,
    children: Children,
}

/// Lines, the children and the slot itself, once [`SHOWN`] is set.
#[component]
fn Panel(props: PanelProps) -> impl IntoElement {
    let count = signal(1);
    LINES.with(|s| s.set(Some(count)));
    let shown = signal(false);
    SHOWN.with(|s| s.set(Some(shown)));
    let PanelProps { label, children } = props;
    view().child(when(
        move || shown.get(),
        move || {
            view()
                .child(dynamic(move || {
                    (0..count.get())
                        .map(|i| view().test_id(&format!("line-{i}")).into_element())
                        .collect::<Vec<_>>()
                }))
                .child(children)
                .child(label.get_untracked().expect("a slot").element())
        },
    ))
}

/// A [`Panel`] with the rows [`KIDS`] says (9: none), whose slot is this one's.
/// Each change of them makes another.
#[component]
fn PassesSlotOn(props: LabeledProps) -> impl IntoElement {
    let rows = signal(Vec::<u32>::new());
    KIDS.with(|s| s.set(Some(rows)));
    let label = props.label;
    view().child(dynamic(move || {
        let rows = rows.get();
        if rows.is_empty() {
            return Vec::new();
        }
        let slot = label.get_untracked().expect("a slot").element();
        let rows = rows
            .into_iter()
            .filter(|&i| i != 9)
            .map(|i| view().test_id(&format!("row-{i}")).into_element());
        let panel = Panel::element(PanelProps::default()).fill("label", slot);
        vec![panel.children(rows.collect::<Vec<_>>()).into_element()]
    }))
}

/// Fills the slot of a [`PassesSlotOn`] with pages.
#[component]
fn FillsPassedSlot(_props: GroupProps) -> impl IntoElement {
    view().child(PassesSlotOn::element(LabeledProps::default()).fill("label", pages(1)))
}

/// What comes before a slot its component passed on goes before it, also once
/// JS took its node out.
#[test]
fn what_is_before_a_slot_passed_on_keeps_its_place() {
    let set_lines = |n| LINES.with(Cell::get).unwrap().set(n);
    for by_js in [false, true] {
        let mut c = if by_js {
            let mut c = mount_js::<PassesSlotOn>(&[]);
            js_fills_slot(&mut c);
            c
        } else {
            mount_js::<FillsPassedSlot>(&[])
        };
        let panel_with = |c: &mut Core<FakeEngine>, rows: &[u32]| {
            write(c, || set_kids(rows));
            write(c, || SHOWN.with(Cell::get).unwrap().set(true));
        };
        let shows = |c: &Core<FakeEngine>, expected: &str| {
            assert_eq!(around_slot(c).0, expected, "by_js {by_js}");
        };
        panel_with(&mut c, &[1]);
        shows(&c, "line-0 row-1 page-0");
        panel_with(&mut c, &[1, 2]);
        shows(&c, "line-0 row-1 row-2 page-0");
        write(&mut c, || set_lines(2));
        shows(&c, "line-0 line-1 row-1 row-2 page-0");
        panel_with(&mut c, &[9]);
        shows(&c, "line-0 page-0");
        write(&mut c, || set_lines(2));
        shows(&c, "line-0 line-1 page-0");
        if by_js {
            apply(&mut c, vec![js_removes(4)]);
            let _ = c.commit();
            shows(&c, "line-0 line-1");
            write(&mut c, || set_lines(3));
            shows(&c, "line-0 line-1 line-2");
        }
    }
}
