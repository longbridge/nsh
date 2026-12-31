//! Regression probes for batched reconciliation cleanup.
//! Counts protect the algorithm independently of machine speed/profile.

use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    time::Instant,
};

use super::*;
use crate::{
    element::{Root, Scope},
    prelude::*,
};

#[derive(Clone, Copy)]
struct Controls {
    rows: Signal<Vec<u32>>,
    detail: Signal<bool>,
}

thread_local! {
    static COUNT: Cell<u32> = const { Cell::new(0) };
    static CONTROLS: Cell<Option<Controls>> = const { Cell::new(None) };
    static DROPPED: Cell<u32> = const { Cell::new(0) };
    static HITS: Cell<u32> = const { Cell::new(0) };
    static LIFETIMES: RefCell<Vec<Weak<()>>> = const { RefCell::new(Vec::new()) };
}

thread_local! {
    /// What each [`Pulse`] that went read of its listeners in its cleanup.
    static HEARD_AT_CLEANUP: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
}

#[derive(Event)]
enum PulseEvent {
    Fired,
}

#[component]
fn Pulse(cx: Scope<PulseEvent>) -> impl IntoElement {
    crate::element::cleanup(move || {
        HEARD_AT_CLEANUP.with(|heard| heard.borrow_mut().push(cx.has_listeners()));
    });
    text("pulse").on_press(move || cx.emit(PulseEvent::Fired))
}

#[component]
fn Regions() -> impl IntoElement {
    let rows = signal((0..COUNT.with(Cell::get)).collect::<Vec<_>>());
    let detail = signal(true);
    CONTROLS.with(|saved| saved.set(Some(Controls { rows, detail })));
    view().child(each(
        rows,
        |row| *row,
        move |row, _| {
            let key = row.get_untracked();
            let draft = signal(format!("row {key}"));
            let lifetime = Rc::new(());
            LIFETIMES.with(|saved| saved.borrow_mut().push(Rc::downgrade(&lifetime)));
            cleanup(|| DROPPED.with(|count| count.set(count.get() + 1)));
            let press = lifetime.clone();
            let responder = lifetime.clone();
            view()
                .on_press(move || {
                    let _keep = &press;
                    HITS.with(|hits| hits.set(hits.get() + 1));
                })
                .on_responder_grant(move |_: &ResponderEvent| {
                    let _keep = &responder;
                })
                .child(text(move || format!("draft {key}: {}", draft.get())))
                .child(when(detail, move || {
                    let changed = lifetime.clone();
                    let event = lifetime.clone();
                    view()
                        .child(
                            input()
                                .test_id(&format!("field-{key}"))
                                .value(move || draft.get())
                                .on_change(move |value: &str| {
                                    let _keep = &changed;
                                    draft.set(value.to_owned());
                                }),
                        )
                        .child(pulse().0.on_event(move |_: &PulseEvent| {
                            let _keep = &event;
                            HITS.with(|hits| hits.set(hits.get() + 1));
                        }))
                }))
        },
    ))
}

fn mount(count: u32) -> (Core<FakeEngine>, NodeId, MountBatch) {
    COUNT.with(|saved| saved.set(count));
    DROPPED.with(|saved| saved.set(0));
    HITS.with(|saved| saved.set(0));
    LIFETIMES.with(|saved| saved.borrow_mut().clear());
    let mut c = core();
    c.mount_root(&Root::of::<Regions>());
    let batch = c.commit().unwrap();
    let host = super::views::root_host(&batch);
    (c, host, batch)
}

fn field(c: &Core<FakeEngine>, row: u32) -> NodeId {
    let test_id = format!("field-{row}");
    named(c, &test_id)
}

fn named(c: &Core<FakeEngine>, test_id: &str) -> NodeId {
    c.nodes
        .iter()
        .find(|(_, node)| {
            node.props
                .as_ref()
                .is_some_and(|props| props.test_id.as_deref() == Some(test_id))
        })
        .map(|(_, node)| node.id)
        .expect("the row's input")
}

fn change(c: &mut Core<FakeEngine>, update: impl FnOnce(Controls)) {
    let controls = CONTROLS.with(Cell::get).unwrap();
    {
        let _entered = c.components.runtime.enter();
        update(controls);
    }
}

fn resources(c: &Core<FakeEngine>) -> [usize; 6] {
    let mut counts = [
        c.components.owners.len(),
        c.components.regions.len(),
        0,
        0,
        0,
        0,
    ];
    for inst in c.components.instances.values() {
        counts[2] += inst.handlers.len();
        counts[3] += inst.event_handlers.len();
        counts[4] += inst.responders.len();
        counts[5] += inst.bound.len();
    }
    counts
}

#[test]
fn initial_regions_and_retained_keyed_rows_do_not_scan_host_bindings() {
    for count in [50, 100, 200, 400, 800] {
        let start = Instant::now();
        let (mut c, host, _) = mount(count);
        let work = c.components.cleanup_work;
        assert!(
            work.regions >= count as usize,
            "the fixture expands a region per row: {work:?}"
        );
        assert_eq!(
            (work.scans, work.entries),
            (0, 0),
            "initial population never releases a node: {work:?}"
        );
        assert!(
            resources(&c)[5] >= count as usize * 2,
            "the host has real bound inputs and texts"
        );
        eprintln!(
            "reconciliation initial rows={count} elapsed_us={} regions={} scans={} entries={} resources={:?}",
            start.elapsed().as_micros(),
            work.regions,
            work.scans,
            work.entries,
            resources(&c)
        );

        // Report a native edit and focus, then reorder retained rows. No
        // input is recreated or reset; subsequent events use its bindings.
        let input = field(&c, 0);
        c.set_states(input, crate::tailwind::state::FOCUSED);
        c.input_changed(input, "typed", 1);
        assert!(c.component_event(
            input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "typed".into(),
                count: 1
            }
        ));
        c.commit();
        change(&mut c, |controls| {
            controls.rows.update(|rows| rows.reverse())
        });
        let batch = c.commit().unwrap();
        assert_eq!(field(&c, 0), input);
        assert_eq!(c.focus.map(|(_, id)| id), Some(input));
        assert!(!batch.items.iter().any(|item| matches!(item,
            MountItem::Create { id, .. } | MountItem::Delete { id } | MountItem::InputValue { id, .. } if *id == input)));
        assert_eq!(
            (
                c.components.cleanup_work.scans,
                c.components.cleanup_work.entries
            ),
            (0, 0)
        );
        c.input_changed(input, "latest", 2);
        assert!(c.component_event(
            input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "latest".into(),
                count: 2
            }
        ));
        let batch = c.commit().unwrap();
        assert!(
            super::views::texts(&batch).contains(&"draft 0: latest".to_owned()),
            "a retained field still updates its own row after reordering"
        );

        // A genuine removal must still clean every kind of host record.
        let removed = field(&c, count - 1);
        let before = resources(&c);
        change(&mut c, |controls| {
            controls
                .rows
                .update(|rows| rows.retain(|row| *row < count / 2))
        });
        c.commit();
        let after = resources(&c);
        assert!(c.components.cleanup_work.scans > 0);
        assert!(
            after
                .iter()
                .zip(before)
                .all(|(after, before)| *after < before),
            "released records leave each collection: before={before:?}, after={after:?}"
        );
        assert!(c.key(removed).is_err());
        let hits = HITS.with(Cell::get);
        assert!(!c.component_event(removed, EventKind::Press, &EventPayload::None));
        assert!(!c.component_event(
            removed,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "stale".into(),
                count: 2
            }
        ));
        assert_eq!(HITS.with(Cell::get), hits);
        assert_eq!(DROPPED.with(Cell::get), count - count / 2);

        c.apply(Op::Remove {
            parent: ROOT_ID,
            child: host,
        })
        .unwrap();
        c.apply(Op::Release { id: host }).unwrap();
        c.commit();
        assert_eq!(resources(&c), [0; 6], "unmount releases host records");
        assert!(c.components.instances.is_empty());
        assert!(
            LIFETIMES.with(|saved| saved.borrow().iter().all(|life| life.upgrade().is_none())),
            "no stale handler, responder or component listener retains a row"
        );
        assert_eq!(DROPPED.with(Cell::get), count);
    }
}

#[test]
fn removing_and_replacing_nested_regions_keeps_resource_counts_at_a_plateau() {
    let (mut c, _, _) = mount(80);
    let full = resources(&c);
    let mut empty = None;
    for _ in 0..8 {
        let old_input = field(&c, 0);
        change(&mut c, |controls| controls.detail.set(false));
        c.commit();
        let counts = resources(&c);
        assert!(counts[2] < full[2] && counts[3] < full[3] && counts[5] < full[5]);
        assert_eq!(
            *empty.get_or_insert(counts),
            counts,
            "hidden-region records reach a plateau"
        );
        assert!(c.key(old_input).is_err());
        assert!(!c.component_event(
            old_input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "stale".into(),
                count: 1
            }
        ));
        change(&mut c, |controls| controls.detail.set(true));
        c.commit();
        assert_eq!(
            resources(&c),
            full,
            "reopening retains no old bindings/listeners"
        );
        assert_ne!(field(&c, 0), old_input);
    }
}

#[test]
fn simultaneous_region_removals_scan_each_host_once_and_scale_linearly() {
    let mut measured = Vec::new();
    for count in [200, 400] {
        let (mut c, _, _) = mount(count);
        let before = c.components.cleanup_work;
        change(&mut c, |controls| controls.detail.set(false));
        c.commit();
        let after = c.components.cleanup_work;
        let scans = after.scans - before.scans;
        let entries = after.entries - before.entries;
        assert!(after.regions - before.regions >= count as usize);
        assert_eq!(scans, 1, "all removing regions belong to one host");
        assert!(
            entries >= count as usize,
            "the cleanup scanned real bindings/listeners"
        );
        eprintln!(
            "reconciliation remove rows={count} regions={} scans={scans} entries={entries}",
            after.regions - before.regions
        );
        measured.push(entries);
    }
    assert!(
        measured[1] * 2 <= measured[0] * 5,
        "doubling rows stays within 2.5x cleanup work: {measured:?}"
    );
}

#[test]
fn an_event_looks_only_at_its_nodes_handlers() {
    // Every row has handlers on its nodes, all in the one host's view: an
    // event on one row's input finds that input's handlers without going
    // through the other rows' (a layout event per block of a long rich
    // text document went through every block's).
    let mut visits = Vec::new();
    for count in [50, 200, 800] {
        let (mut c, _, _) = mount(count);
        assert!(
            resources(&c)[2] >= count as usize * 2,
            "the rows' handlers are in the view"
        );
        let input = field(&c, count / 2);
        let before = c.components.handler_visits.get();
        assert!(c.component_event(
            input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "typed".into(),
                count: 1
            }
        ));
        visits.push(c.components.handler_visits.get() - before);
    }
    assert!(visits[0] > 0, "the input's own handlers are looked at");
    assert!(
        visits.iter().all(|v| *v == visits[0]),
        "the same work whatever the number of rows: {visits:?}"
    );
}

thread_local! {
    static SLOT_SHOWN: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
    static SLOT_PLACED: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
    static SLOT_SWAP: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
}

#[derive(Clone, PartialEq, Props)]
struct SlottedProps {
    body: crate::element::Prop<Option<Slot>>,
}

#[component]
fn Slotted(props: SlottedProps) -> impl IntoElement {
    let shown = signal(false);
    let placed = signal(true);
    SLOT_SHOWN.with(|saved| saved.set(Some(shown)));
    SLOT_PLACED.with(|saved| saved.set(Some(placed)));
    view()
        .child(when(placed, move || {
            props.body.place(|slot| {
                slot.w(move || px(120.0))
                    .on_press(|| HITS.with(|hits| hits.set(hits.get() + 1)))
            })
        }))
        .child(when(shown, || text(move || "temporary")))
}

#[component]
fn SlotRoot() -> impl IntoElement {
    let swap = signal(false);
    let draft = signal(String::new());
    SLOT_SWAP.with(|saved| saved.set(Some(swap)));
    view().child(slotted().0.fill(
        "body",
        dynamic(move || {
            input()
                .key(if swap.get() { "new" } else { "old" })
                .test_id("slotted-input")
                .value(move || draft.get())
                .on_change(move |value: &str| draft.set(value.to_owned()))
        }),
    ))
}

#[test]
fn cleanup_keeps_slots_and_adopted_bindings_and_retires_replaced_targets() {
    HITS.with(|hits| hits.set(0));
    let mut c = core();
    c.mount_root(&Root::of::<SlotRoot>());
    c.commit().unwrap();
    let old = named(&c, "slotted-input");
    let adopted_host = c
        .adopted_hosts(old, old)
        .0
        .expect("slot's handlers target its app element");
    let shown = SLOT_SHOWN.with(Cell::get).unwrap();
    for value in [true, false, true, false] {
        {
            let _entered = c.components.runtime.enter();
            shown.set(value);
        }
        c.commit();
        assert_eq!(named(&c, "slotted-input"), old);
        assert_eq!(c.adopted_hosts(old, old).0, Some(adopted_host));
        assert!(c.component_event(old, EventKind::Press, &EventPayload::None));
    }
    assert_eq!(
        HITS.with(Cell::get),
        4,
        "slot handlers survive removing neighboring regions"
    );
    assert!(c.components.cleanup_work.scans > 0);
    c.input_changed(old, "kept", 1);
    assert!(c.component_event(
        old,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "kept".into(),
            count: 1
        }
    ));
    c.commit();
    let swap = SLOT_SWAP.with(Cell::get).unwrap();
    {
        let _entered = c.components.runtime.enter();
        swap.set(true);
    }
    c.commit();
    let new = named(&c, "slotted-input");
    assert_ne!(old, new);
    assert!(c.key(old).is_err());
    assert_eq!(c.adopted_hosts(new, new).0, Some(adopted_host));
    assert!(!c.component_event(old, EventKind::Press, &EventPayload::None));
    assert!(c.component_event(new, EventKind::Press, &EventPayload::None));
    assert_eq!(
        HITS.with(Cell::get),
        5,
        "only the current target hears the slot's handler"
    );
    // Removing Part::Slot leaves its app-owned native input alive. The
    // release generation must still trigger cleanup and restore correctly.
    let placed = SLOT_PLACED.with(Cell::get).unwrap();
    let before = c.components.cleanup_work.scans;
    for _ in 0..4 {
        {
            let _entered = c.components.runtime.enter();
            placed.set(false);
        }
        c.commit();
        assert!(
            c.key(new).is_ok(),
            "unplacing a slot does not delete the app's input"
        );
        assert_eq!(c.adopted_hosts(new, new).0, None);
        let hits = HITS.with(Cell::get);
        c.component_event(new, EventKind::Press, &EventPayload::None);
        assert_eq!(
            HITS.with(Cell::get),
            hits,
            "an unplaced slot's handler no longer receives input events"
        );
        {
            let _entered = c.components.runtime.enter();
            placed.set(true);
        }
        c.commit();
        assert_eq!(named(&c, "slotted-input"), new);
        assert_eq!(c.adopted_hosts(new, new).0, Some(adopted_host));
        assert!(c.component_event(new, EventKind::Press, &EventPayload::None));
        assert_eq!(HITS.with(Cell::get), hits + 1);
    }
    assert!(c.components.cleanup_work.scans > before);
    assert!(
        c.components.released_hosts.is_empty(),
        "no cleanup escapes the patch boundary"
    );
}

thread_local! {
    static NATIVE_COUNT: Cell<Option<Signal<usize>>> = const { Cell::new(None) };
}

#[component]
fn RecycledRegions() -> impl IntoElement {
    let count = signal(3_usize);
    NATIVE_COUNT.with(|saved| saved.set(Some(count)));
    list(
        move || count.get(),
        |at| {
            let row = at.index();
            let draft = signal(format!("native {row}"));
            view()
                .h(px(80.0))
                // Static bound children are released by expand_root when the
                // cell renders empty; they are outside the nested region.
                .child(text(move || draft.get()))
                .child(
                    input()
                        .test_id(&format!("cell-input-{row}"))
                        .value(move || draft.get())
                        .on_change(move |value: &str| draft.set(value.to_owned())),
                )
                .child(when(|| true, move || text(move || draft.get())))
        },
    )
    .estimated_item_size(px(80.0))
    .size_full()
}

#[test]
fn shrinking_and_reexpanding_native_cells_releases_static_child_bindings() {
    let mut c = core();
    c.mount_root(&Root::of::<RecycledRegions>());
    c.commit().unwrap();
    let full = resources(&c);
    let count = NATIVE_COUNT.with(Cell::get).unwrap();
    let mut empty = None;
    for _ in 0..12 {
        let old_input = named(&c, "cell-input-0");
        {
            let _entered = c.components.runtime.enter();
            count.set(0);
        }
        c.commit();
        let counts = resources(&c);
        assert_eq!(
            *empty.get_or_insert(counts),
            counts,
            "blank native cells retain a stable set of records"
        );
        for (&host, inst) in &c.components.instances {
            assert!(
                inst.bound
                    .keys()
                    .all(|id| *id == host || c.key(*id).is_ok()),
                "a cell must forget static bindings whose nodes were released"
            );
        }
        assert!(c.key(old_input).is_err());
        assert!(!c.component_event(
            old_input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "stale".into(),
                count: 1
            }
        ));
        {
            let _entered = c.components.runtime.enter();
            count.set(3);
        }
        c.commit();
        assert_eq!(
            resources(&c),
            full,
            "rebound native cells retain no earlier row's bindings"
        );
        let input = named(&c, "cell-input-0");
        assert_ne!(input, old_input);
        c.input_changed(input, "current", 1);
        assert!(c.component_event(
            input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "current".into(),
                count: 1
            }
        ));
        let batch = c.commit().unwrap();
        assert!(
            super::views::texts(&batch)
                .iter()
                .any(|text| text == "current")
        );
        assert!(c.components.released_hosts.is_empty());
    }
}

// A slot or fill moved between two sibling regions in one commit: the
// placeholder leaving second must not take its node away.
mod slot_moves {
    use super::*;

    #[derive(Clone, Copy)]
    struct SwapControls {
        left: Signal<bool>,
    }

    thread_local! {
        static SWAP: Cell<Option<SwapControls>> = const { Cell::new(None) };
    }

    #[derive(Clone, PartialEq, Props)]
    struct SwapProps {
        caret: crate::element::Prop<Option<Slot>>,
    }

    /// Two sibling regions: the caret slot is placed in the first while
    /// `left` is on, in the second otherwise.
    #[component]
    fn CaretSwap(props: SwapProps) -> impl IntoElement {
        let left = signal(true);
        SWAP.with(|saved| saved.set(Some(SwapControls { left })));
        let half = move |mine: bool| {
            let caret = props.caret;
            dynamic(move || {
                let row = view().test_id(if mine { "left" } else { "right" });
                if left.get() == mine {
                    row.slot(caret.get(), |s| s.p_2()).into_element()
                } else {
                    row.into_element()
                }
            })
        };
        view().child(half(true)).child(half(false))
    }

    /// The Rust fill: `CaretSwap`'s caret passed from a Rust parent.
    #[component]
    fn FilledSwapTop() -> impl IntoElement {
        caret_swap().caret(view().test_id("caret").child(text("CARET")))
    }

    fn flip(c: &mut Core<FakeEngine>, left: bool) {
        let controls = SWAP.with(Cell::get).unwrap();
        {
            let _entered = c.components.runtime.enter();
            controls.left.set(left);
        }
        c.commit();
    }

    /// `id`'s parent in the native tree, `None` when it is not in it.
    fn parent_of(c: &Core<FakeEngine>, id: NodeId) -> Option<NodeId> {
        let key = c.key(id).ok()?;
        let parent = c.nodes[key as usize].parent;
        (parent != NO_KEY).then(|| c.nodes[parent as usize].id)
    }

    /// `id` is in the tree under `ancestor` (a test id's node).
    fn within(c: &Core<FakeEngine>, id: NodeId, ancestor: NodeId) -> bool {
        let mut at = parent_of(c, id);
        while let Some(p) = at {
            if p == ancestor {
                return true;
            }
            at = parent_of(c, p);
        }
        false
    }

    fn assert_caret(c: &Core<FakeEngine>, caret: NodeId, side: &str, round: usize) {
        let side = named(c, side);
        assert!(
            parent_of(c, caret).is_some(),
            "round {round}: the caret is in the tree"
        );
        assert!(
            within(c, caret, side),
            "round {round}: the caret is in its region"
        );
    }

    #[test]
    fn a_fill_moved_between_sibling_regions_survives_either_release_order() {
        let mut c = core();
        c.mount_root(&Root::of::<FilledSwapTop>());
        c.commit().unwrap();
        let caret = named(&c, "caret");
        assert_caret(&c, caret, "left", 0);
        // Either direction is one order of the two regions' runs: the
        // placeholder that leaves must not unplace the fill the other
        // just placed.
        for round in 1..8 {
            let left = round % 2 == 1;
            flip(&mut c, left);
            assert_caret(&c, caret, if left { "left" } else { "right" }, round);
        }
    }

    #[test]
    fn a_js_slot_moved_between_sibling_regions_survives_either_release_order() {
        let mut c = core();
        let mut registry = Registry::new();
        registry.register::<CaretSwap>();
        c.set_components(registry);
        for op in [
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: crate::ops::Prop::Component(std::any::type_name::<CaretSwap>().into()),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
            // The caret JS passes, as `<CaretSwap caret={<View/>} />` does.
            Op::Create {
                id: 4,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 4,
                prop: crate::ops::Prop::ComponentSlot("caret".into()),
            },
            Op::Insert {
                parent: 2,
                child: 4,
                before: None,
            },
            // A slot reads as passed while it holds something.
            Op::Create {
                id: 6,
                tag: Tag::View,
            },
            Op::Insert {
                parent: 4,
                child: 6,
                before: None,
            },
        ] {
            c.apply(op).unwrap();
        }
        c.commit().unwrap();
        assert_caret(&c, 4, "left", 0);
        for round in 1..8 {
            let left = round % 2 == 1;
            flip(&mut c, left);
            assert_caret(&c, 4, if left { "left" } else { "right" }, round);
        }
        // The caret leaves: its placement versions leave with it, and the
        // styled wrapper its place made never entered them.
        c.apply(Op::Remove {
            parent: 2,
            child: 4,
        })
        .unwrap();
        c.commit().unwrap();
        assert!(
            c.components.slot_placements.is_empty(),
            "no slot placement entries outlive their nodes: {:?}",
            c.components.slot_placements
        );
    }
}

#[test]
fn single_node_removal_cleans_only_released_records_independent_of_live_count() {
    let mut entries_per_size = Vec::new();
    for count in [50_u32, 800_u32] {
        let (mut c, host, _) = mount(count);
        let before_resources = resources(&c);
        let before_regions = c.components.instances[&host].regions.len();
        let before_work = c.components.cleanup_work;

        change(&mut c, |controls| {
            controls.rows.update(|rows| {
                rows.pop();
            });
        });
        c.commit();

        let after_work = c.components.cleanup_work;
        let scans = after_work.scans - before_work.scans;
        let entries = after_work.entries - before_work.entries;
        assert_eq!(scans, 1, "removing one row cleans the host once");
        entries_per_size.push(entries);

        let after_resources = resources(&c);
        assert!(
            after_resources
                .iter()
                .zip(before_resources)
                .all(|(after, before)| *after < before),
            "every per-host collection shrinks on single-row removal: before={before_resources:?} after={after_resources:?}"
        );
        assert_eq!(
            c.components.instances[&host].regions.len(),
            before_regions - 1,
            "removing one row removes its nested region from host.regions in O(1)"
        );
        assert_eq!(DROPPED.with(Cell::get), 1);

        // Surviving rows keep working (bindings, handlers, event listeners).
        let surviving = field(&c, 0);
        c.input_changed(surviving, "still-live", 1);
        assert!(c.component_event(
            surviving,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "still-live".into(),
                count: 1
            }
        ));
        let batch = c.commit().unwrap();
        assert!(
            super::views::texts(&batch).contains(&"draft 0: still-live".to_owned()),
            "surviving row bindings remain intact"
        );
    }
    assert_eq!(
        entries_per_size[0], entries_per_size[1],
        "cleanup work for removing one row must be O(released), independent of live row count: {entries_per_size:?}"
    );
}

#[test]
fn nested_component_event_listeners_preserve_order_and_track_has_listeners() {
    thread_local! {
        static ORDER: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
        static LISTENED_SNAPSHOT: Cell<Option<bool>> = const { Cell::new(None) };
        static ATTACH: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
        static SHOW_SECOND: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
    }

    #[derive(Clone, PartialEq, Props)]
    struct ProbeProps {
        tag: crate::element::Prop<u32>,
    }

    #[component]
    fn EventProbe(props: ProbeProps, cx: Scope<PulseEvent>) -> impl IntoElement {
        let tag = props.tag.get_untracked();
        view().test_id(&format!("probe-{tag}")).on_press(move || {
            LISTENED_SNAPSHOT.with(|s| s.set(Some(cx.has_listeners())));
            cx.emit(PulseEvent::Fired);
        })
    }

    #[component]
    fn EventOrderHost() -> impl IntoElement {
        let attach = signal(true);
        let show_second = signal(true);
        ATTACH.with(|s| s.set(Some(attach)));
        SHOW_SECOND.with(|s| s.set(Some(show_second)));
        view()
            .child(dynamic(move || {
                let mut probe = event_probe().tag(1).0.key("p1");
                if attach.get() {
                    probe = probe
                        .on_event(|_: &PulseEvent| ORDER.with(|o| o.borrow_mut().push(10)))
                        .on_event(|_: &PulseEvent| ORDER.with(|o| o.borrow_mut().push(20)));
                }
                probe
            }))
            .child(when(show_second, || {
                event_probe()
                    .tag(2)
                    .0
                    .on_event(|_: &PulseEvent| ORDER.with(|o| o.borrow_mut().push(30)))
            }))
    }

    ORDER.with(|o| o.borrow_mut().clear());
    LISTENED_SNAPSHOT.with(|s| s.set(None));
    let mut c = core();
    c.mount_root(&Root::of::<EventOrderHost>());
    c.commit().unwrap();

    let p1 = named(&c, "probe-1");
    let p2 = named(&c, "probe-2");
    assert!(c.component_event(p1, EventKind::Press, &EventPayload::None));
    c.commit();
    assert_eq!(LISTENED_SNAPSHOT.with(Cell::get), Some(true));
    assert_eq!(ORDER.with(|o| o.borrow().clone()), vec![10, 20]);

    // Removing the sibling nested component keeps p1's listeners and order intact.
    let show_second = SHOW_SECOND.with(Cell::get).unwrap();
    {
        let _entered = c.components.runtime.enter();
        show_second.set(false);
    }
    c.commit();
    assert!(c.key(p2).is_err());

    ORDER.with(|o| o.borrow_mut().clear());
    assert!(c.component_event(p1, EventKind::Press, &EventPayload::None));
    c.commit();
    assert_eq!(LISTENED_SNAPSHOT.with(Cell::get), Some(true));
    assert_eq!(ORDER.with(|o| o.borrow().clone()), vec![10, 20]);

    // Remaking p1 without listeners clears `has_listeners` on the new instance
    // and forgets the replaced instance's listeners.
    let attach = ATTACH.with(Cell::get).unwrap();
    {
        let _entered = c.components.runtime.enter();
        attach.set(false);
    }
    c.commit();
    assert!(c.key(p1).is_err());
    let p1 = named(&c, "probe-1");
    ORDER.with(|o| o.borrow_mut().clear());
    assert!(c.component_event(p1, EventKind::Press, &EventPayload::None));
    c.commit();
    assert_eq!(LISTENED_SNAPSHOT.with(Cell::get), Some(false));
    assert!(ORDER.with(|o| o.borrow().is_empty()));

    // Remaking p1 with listeners restores `has_listeners` and order.
    {
        let _entered = c.components.runtime.enter();
        attach.set(true);
    }
    c.commit();
    let p1 = named(&c, "probe-1");
    assert!(c.component_event(p1, EventKind::Press, &EventPayload::None));
    c.commit();
    assert_eq!(LISTENED_SNAPSHOT.with(Cell::get), Some(true));
    assert_eq!(ORDER.with(|o| o.borrow().clone()), vec![10, 20]);
}

/// What a [`Listening`] shows its listened components in.
#[derive(Clone, Copy, Debug)]
enum Shown {
    View,
    When,
    Each,
    Dynamic,
    List,
    Modal,
    Window,
    /// The listened component is the view's root.
    Root,
    /// Passed on to another component as its content.
    Content,
}

thread_local! {
    static SHOWN: Cell<Shown> = const { Cell::new(Shown::View) };
}

fn heard_pulse() -> AnyElement {
    pulse().0.on_event(|_: &PulseEvent| {}).into_element()
}

#[component]
fn Listening() -> impl IntoElement {
    let yes = signal(true);
    match SHOWN.with(Cell::get) {
        Shown::View => view().child(heard_pulse()).into_element(),
        Shown::When => view().child(when(yes, heard_pulse)).into_element(),
        Shown::Each => view()
            .child(each(|| vec![1, 2, 3], |row| *row, |_, _| heard_pulse()))
            .into_element(),
        Shown::Dynamic => view()
            .child(dynamic(move || yes.get().then(heard_pulse)))
            .into_element(),
        Shown::List => list(3_usize, |_| view().h(px(20.0)).child(heard_pulse()))
            .h(px(200.0))
            .into_element(),
        Shown::Modal => modal().child(heard_pulse()).into_element(),
        Shown::Window => crate::element::desktop::window()
            .id("nested")
            .content(heard_pulse)
            .into_element(),
        Shown::Root => heard_pulse(),
        Shown::Content => passing().child(heard_pulse()).into_element(),
    }
}

#[derive(Clone, PartialEq, Props)]
struct PassingProps {
    children: Children,
}

#[component]
fn Passing(props: PassingProps) -> impl IntoElement {
    view().child(props.children)
}

/// The hosts the core's views listen to, in order.
fn heard_hosts(c: &Core<FakeEngine>) -> Vec<NodeId> {
    let mut hosts: Vec<_> = c
        .components
        .instances
        .values()
        .flat_map(|inst| inst.event_handlers.nodes())
        .collect();
    hosts.sort_unstable();
    hosts
}

fn desktop_core() -> Core<FakeEngine> {
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        ..Default::default()
    });
    c
}

/// A component that goes takes along the records of the nested components it
/// listened to, whatever it showed them in (#8712).
#[test]
fn a_released_view_leaves_no_listened_records() {
    thread_local! {
        static OPEN: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
        static IN_WINDOW: Cell<bool> = const { Cell::new(false) };
    }

    #[component]
    fn Opens() -> impl IntoElement {
        let open = signal(false);
        OPEN.with(|saved| saved.set(Some(open)));
        if IN_WINDOW.with(Cell::get) {
            view().child(
                crate::element::desktop::window()
                    .id("probe")
                    .open(open)
                    .content(listening),
            )
        } else {
            view().child(when(open, listening))
        }
    }

    for in_window in [true, false] {
        for shown in [
            Shown::View,
            Shown::When,
            Shown::Each,
            Shown::Dynamic,
            Shown::List,
            Shown::Modal,
            Shown::Window,
            Shown::Root,
            Shown::Content,
        ] {
            IN_WINDOW.with(|saved| saved.set(in_window));
            SHOWN.with(|saved| saved.set(shown));
            let mut c = desktop_core();
            c.mount_root(&Root::of::<Opens>());
            while c.commit().is_some() {}
            let set = |c: &mut Core<FakeEngine>, open| {
                {
                    let _entered = c.components.runtime.enter();
                    OPEN.with(Cell::get).unwrap().set(open);
                }
                while c.commit().is_some() {}
            };
            for cycle in 0..3 {
                set(&mut c, true);
                let listened = c.components.runtime.listened();
                assert!(!listened.is_empty(), "{shown:?} in_window={in_window}");
                assert_eq!(listened, heard_hosts(&c), "{shown:?}");
                HEARD_AT_CLEANUP.with(|heard| heard.borrow_mut().clear());
                set(&mut c, false);
                // Its listeners go after its cleanup, as when it goes alone.
                let heard = HEARD_AT_CLEANUP.with(|heard| heard.borrow().clone());
                assert!(!heard.is_empty(), "{shown:?} in_window={in_window}");
                assert!(
                    heard.iter().all(|&heard| heard),
                    "{shown:?} in_window={in_window}: {heard:?}"
                );
                let left = c.components.runtime.listened();
                assert!(
                    left.is_empty(),
                    "{shown:?} in_window={in_window} cycle={cycle}: {left:?}"
                );
            }
        }
    }
}

/// The record of a component JS made and listens to is JS's: it stays when
/// the view it was placed in goes.
#[test]
fn a_released_view_keeps_the_records_of_what_js_placed_in_it() {
    #[component]
    fn Around(props: PassingProps) -> impl IntoElement {
        view().child(heard_pulse()).child(props.children)
    }

    const AROUND: NodeId = 2;
    const INSIDE: NodeId = 4;
    let mut c = core();
    let mut registry = crate::element::Registry::new();
    registry.register::<Around>();
    registry.register::<Pulse>();
    c.set_components(registry);
    let host = |id, name: &str| Op::SetProp {
        id,
        prop: crate::Prop::Component(name.into()),
    };
    let insert = |parent, child| Op::Insert {
        parent,
        child,
        before: None,
    };
    apply(
        &mut c,
        vec![
            Op::Create {
                id: AROUND,
                tag: Tag::View,
            },
            host(AROUND, std::any::type_name::<Around>()),
            Op::Create {
                id: INSIDE,
                tag: Tag::View,
            },
            host(INSIDE, std::any::type_name::<Pulse>()),
            Op::SetListened {
                host: INSIDE,
                listened: true,
            },
            insert(AROUND, INSIDE),
            insert(ROOT_ID, AROUND),
        ],
    );
    while c.commit().is_some() {}
    assert_eq!(c.components.runtime.listened().len(), 2);
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: ROOT_ID,
                child: AROUND,
            },
            Op::Release { id: AROUND },
        ],
    );
    while c.commit().is_some() {}
    assert_eq!(c.components.runtime.listened(), [INSIDE]);
}

#[test]
fn slot_responders_follow_retarget_and_clear_on_unplace() {
    thread_local! {
        static RESP_PLACED: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
        static RESP_MULTI: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
    }

    #[derive(Clone, PartialEq, Props)]
    struct ResponderSlotProps {
        body: crate::element::Prop<Option<Slot>>,
    }

    #[component]
    fn ResponderSlot(props: ResponderSlotProps) -> impl IntoElement {
        let placed = signal(true);
        RESP_PLACED.with(|s| s.set(Some(placed)));
        view().child(when(placed, move || {
            props
                .body
                .place(|slot| slot.on_responder_grant(|_: &ResponderEvent| {}))
        }))
    }

    #[component]
    fn ResponderSlotRoot() -> impl IntoElement {
        let multi = signal(false);
        RESP_MULTI.with(|s| s.set(Some(multi)));
        view().child(responder_slot().0.fill(
            "body",
            dynamic(move || {
                if multi.get() {
                    vec![
                        view().test_id("slot-a").into_element(),
                        view().test_id("slot-b").into_element(),
                    ]
                } else {
                    vec![view().test_id("slot-only").into_element()]
                }
            }),
        ))
    }

    let mut c = core();
    c.mount_root(&Root::of::<ResponderSlotRoot>());
    c.commit().unwrap();

    // Single child: slot responder adopts `slot-only`.
    let only = named(&c, "slot-only");
    let host = c
        .adopted_hosts(only, only)
        .0
        .expect("single slot child is adopted");
    assert!(c.responder_el(host, only).is_some());
    assert_eq!(c.components.instances[&host].responders.len(), 1);

    // Switch to two children: slot retargets from `slot-only` to the holder.
    let multi = RESP_MULTI.with(Cell::get).unwrap();
    {
        let _entered = c.components.runtime.enter();
        multi.set(true);
    }
    c.commit();
    let slot_a = named(&c, "slot-a");
    let holder = c.nodes[c.nodes[c.key(slot_a).unwrap() as usize].parent as usize].id;
    assert!(c.responder_el(host, only).is_none());
    assert!(c.responder_el(host, holder).is_some());
    assert_eq!(c.components.instances[&host].responders.len(), 1);

    // Unplacing the slot removes the holder's responder even while `inst` was
    // taken out during `reconcile_region`.
    let placed = RESP_PLACED.with(Cell::get).unwrap();
    {
        let _entered = c.components.runtime.enter();
        placed.set(false);
    }
    c.commit();
    assert!(c.responder_el(host, holder).is_none());
    assert_eq!(c.components.instances[&host].responders.len(), 0);
}

#[test]
#[ignore = "release microbenchmark for component event_handlers/responders/forget_released"]
fn bench_component_event_handlers_and_forget_released() {
    #[derive(Clone, Copy)]
    struct BenchControls {
        rows: Signal<Vec<u32>>,
        ephemeral: Signal<bool>,
    }

    thread_local! {
        static BENCH_COUNT: Cell<u32> = const { Cell::new(0) };
        static BENCH_CTRL: Cell<Option<BenchControls>> = const { Cell::new(None) };
    }

    #[component]
    fn BenchHost() -> impl IntoElement {
        let count = BENCH_COUNT.with(Cell::get);
        let rows = signal((0..count).collect::<Vec<_>>());
        let ephemeral = signal(true);
        BENCH_CTRL.with(|saved| saved.set(Some(BenchControls { rows, ephemeral })));
        view()
            .child(when(ephemeral, || text("ephemeral")))
            .child(each(
                rows,
                |row| *row,
                move |row, _| {
                    let key = row.get_untracked();
                    view()
                        .on_press(|| {
                            HITS.with(|h| h.set(h.get() + 1));
                        })
                        .on_responder_grant(|_: &ResponderEvent| {})
                        .child(text(move || format!("item {key}")))
                        .child(pulse().0.test_id(&format!("pulse-{key}")).on_event(
                            |_: &PulseEvent| {
                                HITS.with(|h| h.set(h.get() + 1));
                            },
                        ))
                },
            ))
    }

    let median_us = |mut samples: Vec<f64>| -> f64 {
        samples.sort_by(|a, b| a.total_cmp(b));
        samples[samples.len() / 2]
    };

    for count in [4_000_u32, 10_000_u32] {
        BENCH_COUNT.with(|c| c.set(count));
        HITS.with(|h| h.set(0));
        let mut c = core();
        let t0 = Instant::now();
        c.mount_root(&Root::of::<BenchHost>());
        let batch = c.commit().unwrap();
        let mount_us = t0.elapsed().as_secs_f64() * 1e6;
        let host = super::views::root_host(&batch);
        let ctrl = BENCH_CTRL.with(Cell::get).unwrap();

        // 1. Delete 1 sibling node (toggling `ephemeral` true -> false) while `count` live
        //    children remain with event_handlers, responders, handlers, and bindings.
        let iters = if count <= 4_000 { 15 } else { 5 };
        let mut delete_sibling_samples = Vec::with_capacity(iters);
        for _ in 0..iters {
            {
                let _entered = c.components.runtime.enter();
                ctrl.ephemeral.set(true);
            }
            c.commit();
            let t = Instant::now();
            {
                let _entered = c.components.runtime.enter();
                ctrl.ephemeral.set(false);
            }
            c.commit();
            delete_sibling_samples.push(t.elapsed().as_secs_f64() * 1e6);
        }

        // 2. Pop 1 row from the `each` region (end-to-end row deletion).
        let mut pop_row_samples = Vec::with_capacity(iters);
        for _ in 0..iters {
            let t = Instant::now();
            {
                let _entered = c.components.runtime.enter();
                ctrl.rows.update(|r| {
                    r.pop();
                });
            }
            c.commit();
            pop_row_samples.push(t.elapsed().as_secs_f64() * 1e6);
        }

        // 3. Emit events & look up responders on tail nodes (worst-case for flat Vec).
        let sample_hosts: Vec<NodeId> = (0..200)
            .map(|i| {
                let idx = (count as usize - iters - 200) + i;
                named(&c, &format!("pulse-{idx}"))
            })
            .collect();
        let responder_nodes: Vec<NodeId> = c
            .components
            .owners
            .iter()
            .filter_map(|(&id, &owner)| {
                (owner == host && c.responder_el(host, id).is_some()).then_some(id)
            })
            .take(200)
            .collect();

        let hits_before = HITS.with(Cell::get);
        let t_emit = Instant::now();
        {
            let _entered = c.components.runtime.enter();
            for &target in &sample_hosts {
                c.route_emit(target, Box::new(PulseEvent::Fired));
            }
        }
        let emit_us = t_emit.elapsed().as_secs_f64() * 1e6;
        assert_eq!(
            HITS.with(Cell::get),
            hits_before + sample_hosts.len() as u32
        );

        let t_resp = Instant::now();
        let mut found = 0usize;
        for _ in 0..50 {
            for &id in &responder_nodes {
                if c.responder_el(host, id).is_some() {
                    found += 1;
                }
            }
        }
        let resp_us = t_resp.elapsed().as_secs_f64() * 1e6;
        assert_eq!(found, 50 * responder_nodes.len());

        eprintln!(
            "BENCH n={count} mount_us={mount_us:.1} delete_1_sibling_us={:.1} pop_1_row_us={:.1} emit_200_us={emit_us:.1} responder_10k_us={resp_us:.1}",
            median_us(delete_sibling_samples),
            median_us(pop_row_samples),
        );
    }
}

/// The members of the group around, which each adds itself to.
#[derive(Clone, Copy)]
struct Members(Signal<Vec<u32>>);

thread_local! {
    /// How many members each [`Member`] left behind.
    static LEFT: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// Leaves the group around it in its cleanup.
#[component]
fn Member() -> impl IntoElement {
    let Members(all) = use_context::<Members>().unwrap();
    effect(move || untracked(|| all.update(|all| all.push(1))));
    cleanup(move || {
        all.update(|all| {
            all.pop();
        });
        let left = untracked(|| all.with(|all| all.len()));
        LEFT.with(|log| log.borrow_mut().push(left));
    });
    text("member")
}

#[derive(Clone, PartialEq, Props)]
struct GroupProps {
    children: Children,
}

/// Has a signal its members write, and no cleanup of its own.
#[component]
fn Group(props: GroupProps) -> impl IntoElement {
    let all = signal(Vec::new());
    provide_context(Members(all));
    view()
        .child(text(move || format!("{}", all.with(|all| all.len()))))
        .child(props.children)
        .child(when(|| true, member))
}

/// Makes a member before the signal it writes.
#[component]
fn LateGroup() -> impl IntoElement {
    let body = view().child(member()).child(when(|| true, member));
    let all = signal(Vec::new());
    provide_context(Members(all));
    view()
        .child(text(move || format!("{}", all.with(|all| all.len()))))
        .child(body)
}

#[component]
fn Groups() -> impl IntoElement {
    let shown = signal(true);
    view()
        .on_press(move || shown.update(|shown| *shown = !*shown))
        .child(when(shown, || {
            group().child(member()).child(when(|| true, member))
        }))
        .child(when(shown, late_group))
}

/// The numbers members left since the last call, in order of size.
fn left() -> Vec<usize> {
    let mut left = LEFT.with(|log| std::mem::take(&mut *log.borrow_mut()));
    left.sort_unstable();
    left
}

/// Commits, and returns the views that hear a press.
fn commit_pressables(c: &mut Core<FakeEngine>) -> Vec<NodeId> {
    let batch = c.commit().unwrap();
    let pressable = |item: &MountItem| match item {
        MountItem::Events { id, events } if events.contains(EventKind::Press) => Some(*id),
        _ => None,
    };
    batch.items.iter().filter_map(pressable).collect()
}

/// Members leave their group by its signal as it goes: its children, those in
/// a `when` among them or beside them, and those made before the signal.
#[test]
fn members_of_a_group_that_goes_update_its_signal() {
    let mut c = core();
    c.mount_root(&Root::of::<Groups>());
    let host = commit_pressables(&mut c)[0];
    // Three members in the one group, two in the other.
    for _ in 0..2 {
        c.component_event(host, EventKind::Press, &EventPayload::None);
        let _ = c.commit();
        assert_eq!(left(), [0, 0, 1, 1, 2]);
        c.component_event(host, EventKind::Press, &EventPayload::None);
        let _ = c.commit();
        assert!(left().is_empty());
    }
}

/// Provides nothing.
#[component]
fn Plain(props: GroupProps) -> impl IntoElement {
    view().child(props.children)
}

#[component]
fn NestedGroups() -> impl IntoElement {
    let shown = signal(true);
    view()
        .on_press(move || shown.update(|shown| *shown = !*shown))
        .child(when(shown, || {
            group()
                .child(when(|| true, || group().child(member())))
                .child(when(|| true, || plain().child(member())))
        }))
}

/// A component that goes with the group around it, before the `when` that
/// made it, takes its own members along.
#[test]
fn members_of_groups_in_a_group_that_goes_update_their_signal() {
    let mut c = core();
    c.mount_root(&Root::of::<NestedGroups>());
    let host = commit_pressables(&mut c)[0];
    // Two members in either group.
    for _ in 0..2 {
        c.component_event(host, EventKind::Press, &EventPayload::None);
        let _ = c.commit();
        assert_eq!(left(), [0, 0, 1, 1]);
        c.component_event(host, EventKind::Press, &EventPayload::None);
        let _ = c.commit();
        assert!(left().is_empty());
    }
}

/// Shows its members only while it is open.
#[component]
fn Folder(props: GroupProps) -> impl IntoElement {
    let all = signal(Vec::new());
    provide_context(Members(all));
    let open = signal(true);
    view()
        .on_press(move || open.update(|open| *open = !*open))
        .child(when(open, move || props.children))
}

#[component]
fn FolderHost() -> impl IntoElement {
    let shown = signal(true);
    view()
        .on_press(move || shown.update(|shown| *shown = !*shown))
        .child(when(shown, || folder().child(when(|| true, member))))
}

/// What a group holds goes with the group, not with the region of it that
/// shows them.
#[test]
fn members_stay_while_their_group_hides_them() {
    let mut c = core();
    c.mount_root(&Root::of::<FolderHost>());
    let pressables = commit_pressables(&mut c);
    let [host, folder] = pressables[..] else {
        panic!("{pressables:?}");
    };
    for _ in 0..2 {
        c.component_event(folder, EventKind::Press, &EventPayload::None);
        let _ = c.commit();
        assert!(left().is_empty());
    }
    c.component_event(host, EventKind::Press, &EventPayload::None);
    let _ = c.commit();
    assert_eq!(left(), [0]);
}

/// A group in the view of another component.
#[component]
fn WrappedGroup(props: GroupProps) -> impl IntoElement {
    view().child(group().child(props.children))
}

#[component]
fn WrappedHost() -> impl IntoElement {
    let shown = signal(true);
    view()
        .on_press(move || shown.update(|shown| *shown = !*shown))
        .child(when(shown, || {
            wrapped_group().child(member()).child(when(
                || true,
                || wrapped_group().child(when(|| true, member)),
            ))
        }))
}

/// What a component gives a group in its view goes before the group, too.
#[test]
fn members_of_a_wrapped_group_that_goes_update_its_signal() {
    let mut c = core();
    c.mount_root(&Root::of::<WrappedHost>());
    let host = commit_pressables(&mut c)[0];
    // Two members in either group.
    for _ in 0..2 {
        c.component_event(host, EventKind::Press, &EventPayload::None);
        let _ = c.commit();
        assert_eq!(left(), [0, 0, 1, 1]);
        c.component_event(host, EventKind::Press, &EventPayload::None);
        let _ = c.commit();
        assert!(left().is_empty());
    }
}

/// Has groups in its view, one of them in another component's.
#[component]
fn Panel() -> impl IntoElement {
    view()
        .child(group().child(when(|| true, member)))
        .child(wrapped_group().child(when(|| true, member)))
}

#[component]
fn PanelHost() -> impl IntoElement {
    let shown = signal(true);
    view()
        .on_press(move || shown.update(|shown| *shown = !*shown))
        .child(plain().child(when(shown, panel)))
}

/// The same when the component whose view has the groups is itself placed in
/// a component another run made: it goes with its run, not with its place.
#[test]
fn members_in_a_component_placed_in_another_update_their_signal() {
    let mut c = core();
    c.mount_root(&Root::of::<PanelHost>());
    let host = commit_pressables(&mut c)[0];
    // Two members in either group.
    for _ in 0..2 {
        c.component_event(host, EventKind::Press, &EventPayload::None);
        let _ = c.commit();
        assert_eq!(left(), [0, 0, 1, 1]);
        c.component_event(host, EventKind::Press, &EventPayload::None);
        let _ = c.commit();
        assert!(left().is_empty());
    }
}

/// Logs 9 when it goes, and uses no group.
#[component]
fn Guest() -> impl IntoElement {
    cleanup(|| LEFT.with(|log| log.borrow_mut().push(9)));
    text("guest")
}

/// Has its children in a group only while it is open.
#[component]
fn Drawer(props: GroupProps) -> impl IntoElement {
    let open = signal(true);
    view()
        .on_press(move || open.update(|open| *open = !*open))
        .child(when(open, move || group().child(props.children)))
}

#[component]
fn DrawerHost() -> impl IntoElement {
    let shown = signal(true);
    view()
        .on_press(move || shown.update(|shown| *shown = !*shown))
        .child(when(shown, || {
            drawer().child(guest()).child(when(|| true, guest))
        }))
}

/// A group made around children it is given goes without them: they show in
/// the next one.
#[test]
fn children_outlive_a_group_made_around_them() {
    let mut c = core();
    c.mount_root(&Root::of::<DrawerHost>());
    let pressables = commit_pressables(&mut c);
    let [host, drawer] = pressables[..] else {
        panic!("{pressables:?}");
    };
    for _ in 0..2 {
        // The group's own member goes with it.
        c.component_event(drawer, EventKind::Press, &EventPayload::None);
        let _ = c.commit();
        assert_eq!(left(), [0]);
        c.component_event(drawer, EventKind::Press, &EventPayload::None);
        let _ = c.commit();
        assert!(left().is_empty());
    }
    c.component_event(host, EventKind::Press, &EventPayload::None);
    let _ = c.commit();
    assert_eq!(left(), [0, 9, 9]);
}

#[component]
fn DrawerOfMembersHost() -> impl IntoElement {
    let shown = signal(true);
    view()
        .on_press(move || shown.update(|shown| *shown = !*shown))
        .child(when(shown, || {
            folder().child(drawer().child(when(|| true, inner_member)))
        }))
}

/// A member of the group [`Drawer`] makes around it.
#[component]
fn InnerMember() -> impl IntoElement {
    member()
}

/// Such a group and what it was made around go together, when all of it does.
#[test]
fn members_in_a_group_made_around_them_update_its_signal() {
    let mut c = core();
    c.mount_root(&Root::of::<DrawerOfMembersHost>());
    let host = commit_pressables(&mut c)[0];
    // One member in the drawer's group, beside the group's own.
    for _ in 0..2 {
        c.component_event(host, EventKind::Press, &EventPayload::None);
        let _ = c.commit();
        assert_eq!(left(), [0, 1]);
        c.component_event(host, EventKind::Press, &EventPayload::None);
        let _ = c.commit();
        assert!(left().is_empty());
    }
}
