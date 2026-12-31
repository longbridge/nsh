//! Unit tests and micro-benchmark for O(1) in-place Rust `each()` placeholder
//! materialization.

use std::{cell::Cell, time::Instant};

use super::*;
use crate::{element::Root, prelude::*};

thread_local! {
    static ITEM_CLONES: Cell<usize> = const { Cell::new(0) };
    static ITEMS_READS: Cell<usize> = const { Cell::new(0) };
}

#[derive(Debug, PartialEq, Eq)]
struct TrackedItem {
    id: u32,
    title: String,
    subtitle: String,
}

impl TrackedItem {
    fn new(id: u32) -> Self {
        Self {
            id,
            title: format!("Item {id}"),
            subtitle: format!("Subtitle for row {id}"),
        }
    }
}

impl Clone for TrackedItem {
    fn clone(&self) -> Self {
        ITEM_CLONES.with(|n| n.set(n.get() + 1));
        Self {
            id: self.id,
            title: self.title.clone(),
            subtitle: self.subtitle.clone(),
        }
    }
}

#[derive(Clone, Copy)]
struct TrackedControls {
    items: Signal<Vec<TrackedItem>>,
    show: Signal<bool>,
}

thread_local! {
    static TRACKED_COUNT: Cell<u32> = const { Cell::new(0) };
    static TRACKED_WITH_EDGES: Cell<bool> = const { Cell::new(false) };
    static TRACKED_CONTROLS: Cell<Option<TrackedControls>> = const { Cell::new(None) };
    static TRACKED_MADE: Cell<usize> = const { Cell::new(0) };
    static TRACKED_DISPOSED: Cell<usize> = const { Cell::new(0) };
}

#[component]
fn TrackedList() -> impl IntoElement {
    let count = TRACKED_COUNT.with(Cell::get);
    let with_edges = TRACKED_WITH_EDGES.with(Cell::get);
    let items = signal((0..count).map(TrackedItem::new).collect::<Vec<_>>());
    let show = signal(true);
    TRACKED_CONTROLS.with(|c| c.set(Some(TrackedControls { items, show })));

    let list_view = move || {
        let mut col = view().test_id("list-col");
        if with_edges {
            col = col.child(view().test_id("header").h(px(20.0)));
        }
        col = col.child(each(
            move || {
                ITEMS_READS.with(|n| n.set(n.get() + 1));
                items.get()
            },
            |item| item.id,
            move |item, index| {
                let id = item.with_untracked(|it| it.id);
                TRACKED_MADE.with(|n| n.set(n.get() + 1));
                cleanup(|| TRACKED_DISPOSED.with(|n| n.set(n.get() + 1)));
                view()
                    .test_id(&format!("row-{id}"))
                    .h(px(44.0))
                    .child(text(move || {
                        let idx = index.get();
                        item.with(|it| format!("{idx}:{} ({})", it.title, it.subtitle))
                    }))
            },
        ));
        if with_edges {
            col = col.child(view().test_id("footer").h(px(20.0)));
        }
        col
    };

    scroll().size_full().child(when(show, list_view))
}

fn find_scroll(c: &Core<FakeEngine>) -> NodeId {
    c.nodes
        .iter()
        .find_map(|(_, n)| (n.kind == Kind::Scroll).then_some(n.id))
        .expect("scroll view")
}

fn find_by_test_id(c: &Core<FakeEngine>, test_id: &str) -> Option<NodeId> {
    c.nodes.iter().find_map(|(_, n)| {
        n.props
            .as_ref()
            .is_some_and(|p| p.test_id.as_deref() == Some(test_id))
            .then_some(n.id)
    })
}

fn logical_children_ids(c: &Core<FakeEngine>, parent: NodeId) -> Vec<NodeId> {
    let key = c.key(parent).expect("parent key");
    c.nodes[key as usize]
        .children
        .iter()
        .map(|&k| c.nodes[k as usize].id)
        .collect()
}

fn layout_children_ids(c: &Core<FakeEngine>, parent: NodeId) -> Vec<NodeId> {
    let key = c.key(parent).expect("parent key");
    let layout = c.nodes[key as usize].layout.expect("parent layout");
    c.layout
        .children(layout)
        .iter()
        .map(|&l| {
            c.nodes
                .iter()
                .find_map(|(_, n)| (n.layout == Some(l)).then_some(n.id))
                .expect("layout node belongs to a Core node")
        })
        .collect()
}

fn child_test_ids(c: &Core<FakeEngine>, parent: NodeId) -> Vec<Option<String>> {
    let key = c.key(parent).expect("parent key");
    c.nodes[key as usize]
        .children
        .iter()
        .map(|&k| {
            c.nodes[k as usize]
                .props
                .as_ref()
                .and_then(|p| p.test_id.as_deref().map(str::to_owned))
        })
        .collect()
}

fn node_text(c: &Core<FakeEngine>, id: NodeId) -> String {
    let key = c.key(id).expect("node key");
    let mut out = String::new();
    let mut stack = vec![key];
    while let Some(k) = stack.pop() {
        let n = &c.nodes[k as usize];
        if let Some(run_id) = c.folded.get(&k)
            && let Some(run) = c.runs.get(run_id)
        {
            out.push_str(&run.text);
        }
        if matches!(n.kind, Kind::Text | Kind::RawText) {
            out.push_str(&n.text);
        }
        for &child in n.children.iter().rev() {
            stack.push(child);
        }
    }
    out
}

fn mount_tracked(count: u32, with_edges: bool) -> (Core<FakeEngine>, NodeId, NodeId) {
    TRACKED_COUNT.with(|c| c.set(count));
    TRACKED_WITH_EDGES.with(|e| e.set(with_edges));
    TRACKED_MADE.with(|n| n.set(0));
    TRACKED_DISPOSED.with(|n| n.set(0));
    ITEMS_READS.with(|n| n.set(0));
    ITEM_CLONES.with(|n| n.set(0));

    let mut c = core();
    c.mount_root(&Root::of::<TrackedList>());
    while c.commit().is_some() {}
    let scroll = find_scroll(&c);
    let col = find_by_test_id(&c, "list-col").expect("list-col");
    (c, scroll, col)
}

/// Scrolling and materializing placeholders in a 1,000-row Rust `each()` must
/// NEVER re-run the `items` getter, must perform ZERO `T::clone()` calls, and
/// must swap nodes in place with zero reorder plans, shifts, or host sweeps.
#[test]
fn placeholder_materialization_does_not_reread_items_or_clone_or_shift() {
    for with_edges in [false, true] {
        let (mut c, scroll, col) = mount_tracked(1_000, with_edges);
        assert_eq!(
            ITEMS_READS.with(Cell::get),
            1,
            "initial mount reads items once (with_edges={with_edges})"
        );
        let initial_made = TRACKED_MADE.with(Cell::get);
        assert_eq!(
            initial_made, 32,
            "only the first EAGER_ROWS rows should be materialized initially"
        );

        // Reset counters after initial mount.
        ITEM_CLONES.with(|n| n.set(0));
        c.components.reorder_batch_plans.set(0);
        c.components.placing_work.set(0);
        c.components.shift_work.set(0);
        c.components.cleanup_work = Default::default();

        // Scroll down in several steps to materialize placeholders in batches.
        for step in 1..=10 {
            let y = step as f32 * 440.0;
            c.set_scroll_offset(scroll, point(px(0.0), px(y)), u32::MAX);
            while c.commit().is_some() {}
        }

        let after_made = TRACKED_MADE.with(Cell::get);
        assert!(
            after_made > initial_made + 50,
            "scrolling should have materialized many placeholders (made={after_made})"
        );
        assert_eq!(
            ITEMS_READS.with(Cell::get),
            1,
            "items getter must NOT re-run on placeholder materialization (with_edges={with_edges})"
        );
        assert_eq!(
            ITEM_CLONES.with(Cell::get),
            0,
            "zero TrackedItem::clone() calls during placeholder materialization (with_edges={with_edges})"
        );
        assert_eq!(
            c.components.reorder_batch_plans.get(),
            0,
            "in-place swap must not run reorder_batch_plans"
        );
        assert_eq!(
            c.components.shift_work.get(),
            0,
            "in-place swap must not shift parent.children"
        );
        assert_eq!(
            c.components.cleanup_work.scans, 0,
            "replacing bare placeholders must not trigger host-wide binding sweeps"
        );

        // Verify logical children and layout children stay in exact 1:1 sync.
        let logical = logical_children_ids(&c, col);
        let layout = layout_children_ids(&c, col);
        assert_eq!(logical, layout);
        let expected_len = 1_000 + if with_edges { 2 } else { 0 };
        assert_eq!(logical.len(), expected_len);
        if with_edges {
            let ids = child_test_ids(&c, col);
            assert_eq!(ids.first().and_then(|s| s.as_deref()), Some("header"));
            assert_eq!(ids.last().and_then(|s| s.as_deref()), Some("footer"));
        }
        // Verify a materialized row in the middle has exact text and index.
        let row_80 = find_by_test_id(&c, "row-80").expect("row 80 materialized");
        assert_eq!(node_text(&c, row_80), "80:Item 80 (Subtitle for row 80)");
    }
}

/// Out-of-order materialization (middle, end, near-start) followed by filter,
/// reverse, insert, delete, clear, and unmount keeps exact DOM/layout order
/// and disposes every materialized row owner without leaks.
#[test]
fn interleaved_materialization_and_mutations_preserve_order_and_dispose_owners() {
    let (mut c, _scroll, col) = mount_tracked(200, true);
    let offset = 1; // "header" is child 0

    // Materialize out-of-order placeholders: last (199), middle (100), early (32), 150.
    for &idx in &[199usize, 100, 32, 150] {
        let col_key = c.key(col).unwrap();
        let placeholder_key = c.nodes[col_key as usize].children[offset + idx];
        assert!(
            c.nodes[placeholder_key as usize].placeholder,
            "row {idx} should start as placeholder"
        );
        c.ask_row(placeholder_key);
        while c.commit().is_some() {}
    }

    assert_eq!(ITEMS_READS.with(Cell::get), 1);
    assert_eq!(TRACKED_MADE.with(Cell::get), 32 + 4);
    assert_eq!(TRACKED_DISPOSED.with(Cell::get), 0);

    // Check materialized rows sit at their exact slots and have exact indices.
    let ids = child_test_ids(&c, col);
    assert_eq!(ids[0].as_deref(), Some("header"));
    assert_eq!(ids[offset + 32].as_deref(), Some("row-32"));
    assert_eq!(ids[offset + 100].as_deref(), Some("row-100"));
    assert_eq!(ids[offset + 150].as_deref(), Some("row-150"));
    assert_eq!(ids[offset + 199].as_deref(), Some("row-199"));
    assert_eq!(ids[offset + 200].as_deref(), Some("footer"));
    assert_eq!(logical_children_ids(&c, col), layout_children_ids(&c, col));

    let row_199 = find_by_test_id(&c, "row-199").unwrap();
    assert_eq!(
        node_text(&c, row_199),
        "199:Item 199 (Subtitle for row 199)"
    );

    // Filter to even ids only (100 rows left) and reverse them.
    let controls = TRACKED_CONTROLS.with(Cell::get).unwrap();
    {
        let _entered = c.components.runtime.enter();
        controls.items.update(|list| {
            list.retain(|it| it.id % 2 == 0);
            list.reverse();
        });
    }
    while c.commit().is_some() {}

    // Odd rows among the 36 materialized rows were disposed:
    // 16 odd rows in 0..32 plus row 199 = 17 disposed.
    assert_eq!(TRACKED_DISPOSED.with(Cell::get), 17);
    assert_eq!(logical_children_ids(&c, col).len(), 102);
    assert_eq!(logical_children_ids(&c, col), layout_children_ids(&c, col));

    // Row 150 (was index 150) is now at index (198 - 150) / 2 = 24 in reversed even list!
    let row_150 = find_by_test_id(&c, "row-150").unwrap();
    assert_eq!(node_text(&c, row_150), "24:Item 150 (Subtitle for row 150)");

    // Materialize a still-pending row after the filter+reverse (e.g. index 50 -> id 98).
    let col_key = c.key(col).unwrap();
    let p_key = c.nodes[col_key as usize].children[offset + 50];
    assert!(c.nodes[p_key as usize].placeholder);
    c.ask_row(p_key);
    while c.commit().is_some() {}
    let row_98 =
        find_by_test_id(&c, "row-98").expect("row 98 materialized at its post-reverse index");
    assert_eq!(node_text(&c, row_98), "50:Item 98 (Subtitle for row 98)");

    // Clear items: every remaining materialized row must be disposed.
    {
        let _entered = c.components.runtime.enter();
        controls.items.set(Vec::new());
    }
    while c.commit().is_some() {}
    assert_eq!(
        TRACKED_DISPOSED.with(Cell::get),
        TRACKED_MADE.with(Cell::get),
        "clearing must dispose every materialized row owner"
    );
    assert_eq!(
        child_test_ids(&c, col),
        vec![Some("header".to_owned()), Some("footer".to_owned())]
    );

    // Repopulate, materialize one placeholder, then unmount the whole `when` branch.
    {
        let _entered = c.components.runtime.enter();
        controls
            .items
            .set((1000..1060).map(TrackedItem::new).collect());
    }
    while c.commit().is_some() {}
    let col_key = c.key(col).unwrap();
    let p_key = c.nodes[col_key as usize].children[offset + 45];
    assert!(c.nodes[p_key as usize].placeholder);
    c.ask_row(p_key);
    while c.commit().is_some() {}
    assert!(find_by_test_id(&c, "row-1045").is_some());

    {
        let _entered = c.components.runtime.enter();
        controls.show.set(false);
    }
    while c.commit().is_some() {}
    assert_eq!(
        TRACKED_DISPOSED.with(Cell::get),
        TRACKED_MADE.with(Cell::get),
        "unmounting must dispose every materialized row owner"
    );
}

/// Asking a placeholder whose row is removed by an `items` update before
/// `make_rust_rows` or in the same batch must not panic or leak owners.
#[test]
fn asking_removed_placeholder_is_ignored_cleanly() {
    let (mut c, _scroll, col) = mount_tracked(80, false);
    let controls = TRACKED_CONTROLS.with(Cell::get).unwrap();

    // Case 1: `ask_row` queued, then `items` removes that row before commit.
    let col_key = c.key(col).unwrap();
    let p50 = c.nodes[col_key as usize].children[50];
    assert!(c.nodes[p50 as usize].placeholder);
    c.ask_row(p50);
    {
        let _entered = c.components.runtime.enter();
        controls.items.update(|list| {
            list.retain(|it| it.id != 50);
        });
    }
    while c.commit().is_some() {}
    assert!(find_by_test_id(&c, "row-50").is_none());
    assert_eq!(logical_children_ids(&c, col).len(), 79);
    assert_eq!(logical_children_ids(&c, col), layout_children_ids(&c, col));

    // Case 2: Both `ask_row` and `items` removal happen inside a single batch.
    let col_key = c.key(col).unwrap();
    let p60 = c.nodes[col_key as usize].children[59]; // id 60 shifted to 59
    assert!(c.nodes[p60 as usize].placeholder);
    let ask_cb = c
        .rust_rows
        .remove(&c.nodes[p60 as usize].id)
        .expect("ask callback");
    {
        let _entered = c.components.runtime.enter();
        crate::element::batch(|| {
            ask_cb();
            controls.items.update(|list| {
                list.retain(|it| it.id != 60);
            });
        });
    }
    while c.commit().is_some() {}
    assert!(find_by_test_id(&c, "row-60").is_none());
    assert_eq!(logical_children_ids(&c, col).len(), 78);
    assert_eq!(logical_children_ids(&c, col), layout_children_ids(&c, col));

    // Unmount and confirm zero leaked owners.
    {
        let _entered = c.components.runtime.enter();
        controls.show.set(false);
    }
    while c.commit().is_some() {}
    assert_eq!(
        TRACKED_DISPOSED.with(Cell::get),
        TRACKED_MADE.with(Cell::get)
    );
}

#[derive(Clone, Copy)]
struct EdgeControls {
    items: Signal<Vec<u32>>,
    toggle: Signal<bool>,
    nested_extra: Signal<Vec<u32>>,
}

thread_local! {
    static EDGE_CONTROLS: Cell<Option<EdgeControls>> = const { Cell::new(None) };
    static EDGE_MADE: Cell<usize> = const { Cell::new(0) };
    static EDGE_DISPOSED: Cell<usize> = const { Cell::new(0) };
}

/// Exercises rows that produce:
/// - 0 elements (`id % 4 == 0`)
/// - 2 elements (`id % 4 == 1`)
/// - a `when()` dynamic region (`id % 4 == 2`)
/// - a nested `each()` region (`id % 4 == 3`)
#[component]
fn EdgeCaseList() -> impl IntoElement {
    let items = signal((0u32..80).collect::<Vec<_>>());
    let toggle = signal(true);
    let nested_extra = signal(vec![0u32, 1]);
    EDGE_CONTROLS.with(|c| {
        c.set(Some(EdgeControls {
            items,
            toggle,
            nested_extra,
        }))
    });

    scroll()
        .size_full()
        .child(view().test_id("edge-col").child(each(
            items,
            |id| *id,
            move |id, _| {
                let id = id.get_untracked();
                EDGE_MADE.with(|n| n.set(n.get() + 1));
                cleanup(|| EDGE_DISPOSED.with(|n| n.set(n.get() + 1)));
                match id % 4 {
                    0 => Vec::<AnyElement>::new(),
                    1 => vec![
                        view()
                            .test_id(&format!("multi-{id}-a"))
                            .h(px(44.0))
                            .into_element(),
                        view()
                            .test_id(&format!("multi-{id}-b"))
                            .h(px(44.0))
                            .into_element(),
                    ],
                    2 => vec![
                        when(toggle, move || {
                            view().test_id(&format!("when-{id}")).h(px(44.0))
                        })
                        .into_element(),
                    ],
                    _ => vec![each(
                        nested_extra,
                        |sub| *sub,
                        move |sub, _| {
                            let sub = sub.get_untracked();
                            view().test_id(&format!("nested-{id}-{sub}")).h(px(44.0))
                        },
                    )],
                }
            },
        )))
}

/// Edge cases: 0-element rows, multi-element rows, `when()` rows, and nested
/// `each()` rows materializing as placeholders, plus subsequent updates to the
/// inner regions whose anchors pointed to a later placeholder that materialized.
#[test]
fn edge_cases_empty_multi_dynamic_and_nested_each_placeholders() {
    EDGE_MADE.with(|n| n.set(0));
    EDGE_DISPOSED.with(|n| n.set(0));

    let mut c = core();
    c.mount_root(&Root::of::<EdgeCaseList>());
    while c.commit().is_some() {}
    let col = find_by_test_id(&c, "edge-col").expect("edge-col");
    let controls = EDGE_CONTROLS.with(Cell::get).unwrap();
    let initial_placeholders = {
        let col_key = c.key(col).unwrap();
        c.nodes[col_key as usize]
            .children
            .iter()
            .filter(|&&k| c.nodes[k as usize].placeholder)
            .count()
    };
    assert_eq!(
        initial_placeholders, 48,
        "rows 32..80 should all start as placeholders below the 960pt culling window"
    );

    // Find all remaining placeholders in `edge-col` and materialize rows 40..48
    // (covering 0-element, 2-element, `when`, and nested `each` rows in order,
    // including replacing the placeholder directly AFTER a `when` and nested `each`).
    for target_row in 40u32..48 {
        // Locate the current placeholder corresponding to `target_row` by walking
        // the remaining placeholders (before materializing 40..48, placeholders
        // start right after the eager rows' expanded nodes).
        let col_key = c.key(col).unwrap();
        let placeholders: Vec<Key> = c.nodes[col_key as usize]
            .children
            .iter()
            .copied()
            .filter(|&k| c.nodes[k as usize].placeholder)
            .collect();
        // Since we materialize 40, 41, ..., 47 in order while 32..40 remain
        // placeholders, index `40 - 32 = 8` is always the next target!
        let p_key = placeholders[8];
        let _ = target_row;
        c.ask_row(p_key);
        while c.commit().is_some() {}
    }

    assert_eq!(logical_children_ids(&c, col), layout_children_ids(&c, col));

    // Verify all expected nodes exist in exact order among `edge-col`'s children.
    let present: Vec<String> = child_test_ids(&c, col).into_iter().flatten().collect();
    let expected_slice = [
        "multi-41-a",
        "multi-41-b",
        "when-42",
        "nested-43-0",
        "nested-43-1",
        "multi-45-a",
        "multi-45-b",
        "when-46",
        "nested-47-0",
        "nested-47-1",
    ];
    let start = present
        .iter()
        .position(|s| s == "multi-41-a")
        .expect("multi-41-a present");
    assert_eq!(
        &present[start..start + expected_slice.len()],
        &expected_slice[..],
        "0-element, 2-element, when(), and nested each() rows must land in exact order"
    );

    // Now mutate BOTH the `when()` toggle AND the nested `each()` items!
    // Their anchors previously pointed at placeholder 43/44/47/48 which were
    // replaced; verify they re-insert in the exact same positions!
    {
        let _entered = c.components.runtime.enter();
        controls.toggle.set(false);
        controls.nested_extra.set(vec![0, 1, 2]);
    }
    while c.commit().is_some() {}
    {
        let _entered = c.components.runtime.enter();
        controls.toggle.set(true);
    }
    while c.commit().is_some() {}

    assert_eq!(logical_children_ids(&c, col), layout_children_ids(&c, col));
    let present_after: Vec<String> = child_test_ids(&c, col).into_iter().flatten().collect();
    let expected_after = [
        "multi-41-a",
        "multi-41-b",
        "when-42",
        "nested-43-0",
        "nested-43-1",
        "nested-43-2",
        "multi-45-a",
        "multi-45-b",
        "when-46",
        "nested-47-0",
        "nested-47-1",
        "nested-47-2",
    ];
    let start = present_after
        .iter()
        .position(|s| s == "multi-41-a")
        .expect("multi-41-a present after region updates");
    assert_eq!(
        &present_after[start..start + expected_after.len()],
        &expected_after[..],
        "inner regions whose trailing placeholder materialized must keep valid anchors"
    );

    // Clear all items and verify every materialized row owner is disposed.
    {
        let _entered = c.components.runtime.enter();
        controls.items.set(Vec::new());
    }
    while c.commit().is_some() {}
    assert_eq!(EDGE_DISPOSED.with(Cell::get), EDGE_MADE.with(Cell::get));
    assert!(logical_children_ids(&c, col).is_empty());
}

/// Micro-benchmark for Rust `each()` placeholder materialization in a scroll
/// view: 3,000 and 10,000 rows, materializing 25 batches of 20 placeholders
/// each.
///
/// Run with:
/// `cargo test --release -p nsh-core --lib bench_rust_each_placeholder_materialize -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_rust_each_placeholder_materialize() {
    println!(
        "rust each placeholder materialization (25 batches x 20 rows): total ms | us/batch | us/row | items_reads | clones | plans | shifts"
    );
    for rows in [3_000u32, 10_000u32] {
        let (mut c, _scroll, col) = mount_tracked(rows, false);
        assert_eq!(ITEMS_READS.with(Cell::get), 1);

        ITEM_CLONES.with(|n| n.set(0));
        c.components.reorder_batch_plans.set(0);
        c.components.shift_work.set(0);
        c.components.cleanup_work = Default::default();

        let batches = 25usize;
        let batch_size = 20usize;
        let start_row = 100usize;
        let start = Instant::now();
        let mut materialized = 0usize;

        for b in 0..batches {
            let base = start_row + b * batch_size;
            let col_key = c.key(col).unwrap();
            let keys: Vec<Key> = (base..base + batch_size)
                .map(|i| c.nodes[col_key as usize].children[i])
                .collect();
            for k in keys {
                if c.nodes[k as usize].placeholder {
                    c.ask_row(k);
                    materialized += 1;
                }
            }
            while c.commit().is_some() {}
        }

        let elapsed = start.elapsed();
        let total_ms = elapsed.as_secs_f64() * 1e3;
        let us_per_batch = elapsed.as_secs_f64() * 1e6 / batches as f64;
        let us_per_row = elapsed.as_secs_f64() * 1e6 / materialized.max(1) as f64;
        println!(
            "{rows:>6} rows ({materialized:>3} rows) | {total_ms:>8.2} ms | {us_per_batch:>8.1} us/batch | {us_per_row:>6.2} us/row | reads={} | clones={} | plans={} | shifts={}",
            ITEMS_READS.with(Cell::get),
            ITEM_CLONES.with(Cell::get),
            c.components.reorder_batch_plans.get(),
            c.components.shift_work.get(),
        );
        assert_eq!(materialized, batches * batch_size);
        assert_eq!(ITEMS_READS.with(Cell::get), 1);
        assert_eq!(ITEM_CLONES.with(Cell::get), 0);
        assert_eq!(c.components.reorder_batch_plans.get(), 0);
        assert_eq!(c.components.shift_work.get(), 0);
    }
}

thread_local! {
    static WINDOW: Cell<Option<Signal<std::ops::Range<usize>>>> = const { Cell::new(None) };
}

/// The rows of a window over a long list, each placed where it is in the
/// list (`position: absolute`), as a virtualized view places its rows.
#[component]
fn AbsoluteRows() -> impl IntoElement {
    let window = signal(0..60usize);
    WINDOW.with(|w| w.set(Some(window)));
    scroll().size_full().child(
        view()
            .test_id("rows")
            .relative()
            .h(px(1_000.0 * 20.0))
            .child(each(
                move || window.get().collect::<Vec<_>>(),
                |row: &usize| *row,
                |row, _| {
                    let row = row.get_untracked();
                    view()
                        .test_id(&format!("row-{row}"))
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(row as f32 * 20.0))
                        .h(px(20.0))
                },
            )),
    )
}

/// A placeholder stands in the flow of its column for a row not made yet:
/// rows placed absolutely leave the column no flow to estimate them in, so
/// their placeholders would wait at its top, far from where their rows go,
/// and a window scrolled down the column would show none of those rows.
#[test]
fn placeholders_of_absolutely_placed_rows_ask_for_their_rows() {
    let mut c = core();
    c.mount_root(&Root::of::<AbsoluteRows>());
    while c.commit().is_some() {}
    let scroll = find_scroll(&c);
    let rows = find_by_test_id(&c, "rows").expect("rows");
    let window = WINDOW.with(Cell::get).expect("window");
    let placeholders = |c: &Core<FakeEngine>| {
        let key = c.key(rows).unwrap();
        c.nodes[key as usize]
            .children
            .iter()
            .filter(|&&k| c.nodes[k as usize].placeholder)
            .count()
    };
    assert_eq!(placeholders(&c), 0);
    // The window moves down the list with the scroll view.
    c.set_scroll_offset(scroll, point(px(0.0), px(500.0 * 20.0)), u32::MAX);
    {
        let _entered = c.components.runtime.enter();
        window.set(490..550);
    }
    while c.commit().is_some() {}
    assert_eq!(placeholders(&c), 0);
    for row in 490..550 {
        let id = find_by_test_id(&c, &format!("row-{row}"))
            .unwrap_or_else(|| panic!("row {row} is made"));
        assert_eq!(c.measure(id).unwrap().frame.origin.y, px(row as f32 * 20.0));
    }
}

#[test]
fn placeholder_replace_defers_spacing_and_guards_overlay_dirties() {
    use crate::{
        StyleValue,
        ops::{Op, Prop, Tag},
        style::{Style, StylePatch},
    };

    let make_style_op = |id: NodeId, pairs: &[(&str, StyleValue<'_>)]| {
        let mut style = Box::<Style>::default();
        let mut patch = StylePatch::default();
        for &(k, v) in pairs {
            patch.set(&mut style, k, v).unwrap();
        }
        Op::SetStyle { id, style, patch }
    };

    let mut c = core();
    let parent_id: NodeId = 2;
    let overlay_host_id: NodeId = 3;
    let overlay_id: NodeId = 4;
    let count = 200u32;

    // Parent with `space-y-2` (class) and 200 placeholders; unrelated overlay beside it.
    let mut ops = vec![
        Op::Create {
            id: overlay_host_id,
            tag: Tag::View,
        },
        Op::Insert {
            parent: ROOT_ID,
            child: overlay_host_id,
            before: None,
        },
        Op::Create {
            id: overlay_id,
            tag: Tag::Overlay,
        },
        Op::Insert {
            parent: overlay_host_id,
            child: overlay_id,
            before: None,
        },
        Op::Create {
            id: parent_id,
            tag: Tag::View,
        },
        Op::SetProp {
            id: parent_id,
            prop: Prop::Class("space-y-2".into()),
        },
        Op::Insert {
            parent: ROOT_ID,
            child: parent_id,
            before: None,
        },
    ];
    let mut placeholders = Vec::with_capacity(count as usize);
    for i in 0..count {
        let id = 10 + i;
        placeholders.push(id);
        ops.push(Op::Create { id, tag: Tag::View });
        ops.push(Op::Placeholder { id });
        ops.push(Op::SetProp {
            id,
            prop: Prop::Class("odd:opacity-50".into()),
        });
        ops.push(Op::Insert {
            parent: parent_id,
            child: id,
            before: None,
        });
    }
    for op in ops {
        c.apply(op).unwrap();
    }
    while c.commit().is_some() {}

    // Clear dirties and check replacing 40 placeholders with plain rows.
    assert!(!c.overlay_state.hosts_dirty);
    assert!(!c.overlay_state.listeners_dirty);
    c.components.position_work.set(0);

    let parent_key = c.key(parent_id).unwrap();
    for (i, &old_id) in placeholders.iter().take(40).enumerate() {
        let new_id = 1_000 + i as NodeId;
        c.apply(Op::Create {
            id: new_id,
            tag: Tag::View,
        })
        .unwrap();
        c.apply(Op::SetProp {
            id: new_id,
            prop: Prop::Class("odd:opacity-50".into()),
        })
        .unwrap();
        c.apply(make_style_op(
            new_id,
            &[("height", StyleValue::Number(44.0))],
        ))
        .unwrap();
        let mut offset = 0usize;
        assert!(c.replace_placeholder_node_in_place(parent_id, old_id, new_id, i, &mut offset));
        assert!(
            !c.overlay_state.hosts_dirty,
            "plain placeholder replace must not dirty overlay hosts"
        );
        assert!(
            !c.overlay_state.listeners_dirty,
            "plain placeholder replace must not dirty overlay listeners"
        );
        // Spacing must be deferred to `flush_positions`, not computed synchronously per row.
        assert_eq!(
            c.components.position_work.get(),
            0,
            "replace_placeholder_node_in_place must queue spacing instead of scanning synchronously"
        );
        assert!(
            c.nodes[parent_key as usize]
                .positional
                .has(Positional::SPACING)
        );
    }
    while c.commit().is_some() {}

    // After flush_positions, every replaced row has exact `space-y-2` margin and `odd:` opacity.
    let first_new = c.key(1_000).unwrap();
    let second_new = c.key(1_001).unwrap();
    let third_new = c.key(1_002).unwrap();
    assert_eq!(
        c.nodes[first_new as usize].frame.origin.y,
        px(0.0),
        "first row has no space-y margin"
    );
    assert!(
        c.nodes[first_new as usize].view_style.opacity < 0.6,
        "first row (CSS 1st / odd child) receives odd:opacity-50"
    );
    assert!(
        (c.nodes[second_new as usize].view_style.opacity - 1.0).abs() < 1e-4,
        "second row (CSS 2nd / even child) keeps opacity 1.0"
    );
    assert!(
        c.nodes[third_new as usize].view_style.opacity < 0.6,
        "third row (CSS 3rd / odd child) receives odd:opacity-50"
    );
    assert_eq!(
        c.nodes[second_new as usize].frame.origin.y,
        px(52.0),
        "second row receives space-y-2 (8pt) top margin"
    );
    assert_eq!(
        c.nodes[third_new as usize].frame.origin.y,
        px(104.0),
        "third row receives space-y-2 (8pt) top margin"
    );
    // Settled 1:1 element list updates each replaced row's position in O(1)
    // without scanning any siblings.
    assert_eq!(
        c.components.position_work.get(),
        0,
        "settled 1:1 element list must update replaced rows without scanning siblings"
    );
    for i in 0..40usize {
        let k = c.key(1_000 + i as NodeId).unwrap();
        assert_eq!(
            c.nodes[k as usize].position_used,
            Core::<FakeEngine>::position_at(i, count as usize),
            "replaced row {i} must carry exact position_used"
        );
    }

    // Replacing a placeholder with a row holding an overlay AND an unreclaimable Input
    // must propagate `subtree_overlays`, `unreclaimable_count`, `reclaim_nodes`, and queue the overlay.
    let parent_before_overlays = c.nodes[parent_key as usize].subtree_overlays;
    let parent_before_unrec = c.nodes[parent_key as usize].unreclaimable_count;
    let parent_before_nodes = c.nodes[parent_key as usize].reclaim_nodes;
    let rich_row_id: NodeId = 2_000;
    let rich_input_id: NodeId = 2_001;
    let rich_overlay_id: NodeId = 2_002;
    for op in [
        Op::Create {
            id: rich_row_id,
            tag: Tag::View,
        },
        Op::Create {
            id: rich_input_id,
            tag: Tag::Input,
        },
        Op::Insert {
            parent: rich_row_id,
            child: rich_input_id,
            before: None,
        },
        Op::Create {
            id: rich_overlay_id,
            tag: Tag::Overlay,
        },
        Op::Insert {
            parent: rich_row_id,
            child: rich_overlay_id,
            before: None,
        },
    ] {
        c.apply(op).unwrap();
    }
    let rich_row_key = c.key(rich_row_id).unwrap();
    let expected_overlay_delta = c.nodes[rich_row_key as usize].subtree_overlays;
    let expected_unrec_delta = c.nodes[rich_row_key as usize].unreclaimable_count;
    let expected_nodes_delta = c.nodes[rich_row_key as usize].reclaim_nodes;
    assert_eq!(expected_overlay_delta, 1);
    assert!(expected_unrec_delta >= 1);

    let mut offset = 0usize;
    assert!(c.replace_placeholder_node_in_place(
        parent_id,
        placeholders[40],
        rich_row_id,
        40,
        &mut offset
    ));
    assert_eq!(
        c.nodes[parent_key as usize].subtree_overlays,
        parent_before_overlays + expected_overlay_delta
    );
    assert_eq!(
        c.nodes[parent_key as usize].unreclaimable_count,
        parent_before_unrec + expected_unrec_delta
    );
    assert_eq!(
        c.nodes[parent_key as usize].reclaim_nodes,
        parent_before_nodes + expected_nodes_delta - 1
    );
    assert!(
        c.overlay_state
            .queued
            .contains(&c.key(rich_overlay_id).unwrap()),
        "overlay inside replacement row must be queued"
    );
    while c.commit().is_some() {}
    assert!(
        c.nodes[c.key(rich_overlay_id).unwrap() as usize]
            .root
            .as_ref()
            .and_then(|r| r.overlay.as_deref())
            .is_some()
    );
    // Explicit anchor targeting the replacement row still wakes listeners.
    let anchor_overlay_id: NodeId = 2_003;
    let target_ph = placeholders[41];
    c.apply(Op::Create {
        id: anchor_overlay_id,
        tag: Tag::Overlay,
    })
    .unwrap();
    c.apply(Op::SetProp {
        id: anchor_overlay_id,
        prop: Prop::Overlay(crate::ops::OverlayProp::Anchor(
            crate::overlay::OverlayAnchor::Node(target_ph),
        )),
    })
    .unwrap();
    c.apply(Op::Insert {
        parent: overlay_host_id,
        child: anchor_overlay_id,
        before: None,
    })
    .unwrap();
    while c.commit().is_some() {}
    let replacement_id: NodeId = 2_004;
    c.apply(Op::Create {
        id: replacement_id,
        tag: Tag::View,
    })
    .unwrap();
    let mut offset = 0usize;
    assert!(c.replace_placeholder_node_in_place(
        parent_id,
        target_ph,
        replacement_id,
        41,
        &mut offset
    ));
    assert!(
        c.overlay_state.listeners_dirty,
        "replacing an explicit overlay anchor must dirty overlay listeners"
    );
    while c.commit().is_some() {}
}

/// `cargo test --release -p nsh-core --lib bench_each_placeholder_spacing_and_overlays -- --ignored --nocapture --test-threads=1`
#[test]
#[ignore]
fn bench_each_placeholder_spacing_and_overlays() {
    use crate::{
        StyleValue,
        ops::{Op, Prop, Tag},
        style::{Style, StylePatch},
    };

    let make_style_op = |id: NodeId, pairs: &[(&str, StyleValue<'_>)]| {
        let mut style = Box::<Style>::default();
        let mut patch = StylePatch::default();
        for &(k, v) in pairs {
            patch.set(&mut style, k, v).unwrap();
        }
        Op::SetStyle { id, style, patch }
    };

    let rows = 5_000u32;
    let overlays = 200u32;
    let materialize = 40usize;
    let mut samples = Vec::new();
    for round in 0..7 {
        let mut c = core();
        let host_id: NodeId = 2;
        let parent_id: NodeId = 3;
        c.apply(Op::Create {
            id: host_id,
            tag: Tag::View,
        })
        .unwrap();
        c.apply(Op::Insert {
            parent: ROOT_ID,
            child: host_id,
            before: None,
        })
        .unwrap();
        for i in 0..overlays {
            let oid = 10 + i;
            c.apply(Op::Create {
                id: oid,
                tag: Tag::Overlay,
            })
            .unwrap();
            c.apply(Op::Insert {
                parent: host_id,
                child: oid,
                before: None,
            })
            .unwrap();
        }
        c.apply(Op::Create {
            id: parent_id,
            tag: Tag::View,
        })
        .unwrap();
        c.apply(Op::SetProp {
            id: parent_id,
            prop: Prop::Class("space-y-2".into()),
        })
        .unwrap();
        c.apply(Op::Insert {
            parent: ROOT_ID,
            child: parent_id,
            before: None,
        })
        .unwrap();
        for i in 0..rows {
            let id = 1_000 + i;
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(Op::Placeholder { id }).unwrap();
            c.apply(Op::SetProp {
                id,
                prop: Prop::Class("odd:opacity-50".into()),
            })
            .unwrap();
            c.apply(Op::Insert {
                parent: parent_id,
                child: id,
                before: None,
            })
            .unwrap();
        }
        while c.commit().is_some() {}

        let start = Instant::now();
        let mut offset = 0usize;
        for i in 0..materialize {
            let old_id = 1_000 + i as NodeId;
            let new_id = 100_000 + i as NodeId;
            c.apply(Op::Create {
                id: new_id,
                tag: Tag::View,
            })
            .unwrap();
            c.apply(Op::SetProp {
                id: new_id,
                prop: Prop::Class("odd:opacity-50".into()),
            })
            .unwrap();
            c.apply(make_style_op(
                new_id,
                &[("height", StyleValue::Number(44.0))],
            ))
            .unwrap();
            assert!(c.replace_placeholder_node_in_place(parent_id, old_id, new_id, i, &mut offset));
        }
        while c.commit().is_some() {}
        let elapsed = start.elapsed();
        if round >= 2 {
            samples.push(elapsed);
        }
    }
    samples.sort_unstable();
    let median_us = samples[samples.len() / 2].as_secs_f64() * 1e6;
    println!(
        "bench_each_placeholder_spacing_and_overlays (5000 rows, 200 overlays, 40 replaces): median {median_us:.1} us (min {:.1} us)",
        samples[0].as_secs_f64() * 1e6
    );
}

#[test]
fn placeholder_replace_positional_edge_cases() {
    use crate::{
        StyleValue,
        ops::{Op, Prop, Tag},
        style::{Style, StylePatch},
    };

    let make_style_op = |id: NodeId, pairs: &[(&str, StyleValue<'_>)]| {
        let mut style = Box::<Style>::default();
        let mut patch = StylePatch::default();
        for &(k, v) in pairs {
            patch.set(&mut style, k, v).unwrap();
        }
        Op::SetStyle { id, style, patch }
    };

    // 1. Parent starts with non-positional placeholders only; first replaced row
    //    introduces `odd:`, and the next settled commit updates in O(1) (`position_work == 0`).
    {
        let mut c = core();
        let parent_id: NodeId = 2;
        c.apply(Op::Create {
            id: parent_id,
            tag: Tag::View,
        })
        .unwrap();
        c.apply(Op::SetProp {
            id: parent_id,
            prop: Prop::Class("space-y-2".into()),
        })
        .unwrap();
        c.apply(Op::Insert {
            parent: ROOT_ID,
            child: parent_id,
            before: None,
        })
        .unwrap();
        for i in 0..10u32 {
            let id = 10 + i;
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(Op::Placeholder { id }).unwrap();
            c.apply(Op::SetProp {
                id,
                prop: Prop::Class("h-5".into()),
            })
            .unwrap();
            c.apply(Op::Insert {
                parent: parent_id,
                child: id,
                before: None,
            })
            .unwrap();
        }
        while c.commit().is_some() {}

        let r0: NodeId = 100;
        c.apply(Op::Create {
            id: r0,
            tag: Tag::View,
        })
        .unwrap();
        c.apply(Op::SetProp {
            id: r0,
            prop: Prop::Class("odd:opacity-50".into()),
        })
        .unwrap();
        c.apply(make_style_op(r0, &[("height", StyleValue::Number(20.0))]))
            .unwrap();
        let mut off = 0;
        assert!(c.replace_placeholder_node_in_place(parent_id, 10, r0, 0, &mut off));
        while c.commit().is_some() {}
        assert!(c.nodes[c.key(r0).unwrap() as usize].view_style.opacity < 0.6);

        // Now parent is settled with `settled_len == element_count == 10`.
        c.components.position_work.set(0);
        let r2: NodeId = 102;
        c.apply(Op::Create {
            id: r2,
            tag: Tag::View,
        })
        .unwrap();
        c.apply(Op::SetProp {
            id: r2,
            prop: Prop::Class("odd:opacity-50".into()),
        })
        .unwrap();
        c.apply(make_style_op(r2, &[("height", StyleValue::Number(20.0))]))
            .unwrap();
        assert!(c.replace_placeholder_node_in_place(parent_id, 12, r2, 2, &mut off));
        while c.commit().is_some() {}
        assert_eq!(c.components.position_work.get(), 0);
        assert!(c.nodes[c.key(r2).unwrap() as usize].view_style.opacity < 0.6);
        assert_eq!(
            c.nodes[c.key(r2).unwrap() as usize].frame.origin.y,
            px(56.0)
        );
    }

    // 2. Non-element `RawText` child makes `settled_len != element_count`;
    //    slot 1 is element index 0 (`first:` + `odd:`).
    {
        let mut c = core();
        let parent_id: NodeId = 2;
        c.apply(Op::Create {
            id: parent_id,
            tag: Tag::View,
        })
        .unwrap();
        c.apply(Op::Insert {
            parent: ROOT_ID,
            child: parent_id,
            before: None,
        })
        .unwrap();
        c.apply(Op::CreateText {
            id: 10,
            text: String::new(),
        })
        .unwrap();
        c.apply(Op::Insert {
            parent: parent_id,
            child: 10,
            before: None,
        })
        .unwrap();
        for i in 0..3u32 {
            let id = 11 + i;
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(Op::Placeholder { id }).unwrap();
            c.apply(Op::SetProp {
                id,
                prop: Prop::Class("first:opacity-50".into()),
            })
            .unwrap();
            c.apply(Op::Insert {
                parent: parent_id,
                child: id,
                before: None,
            })
            .unwrap();
        }
        while c.commit().is_some() {}

        let r0: NodeId = 200;
        c.apply(Op::Create {
            id: r0,
            tag: Tag::View,
        })
        .unwrap();
        c.apply(Op::SetProp {
            id: r0,
            prop: Prop::Class("first:opacity-50".into()),
        })
        .unwrap();
        let mut off = 0;
        assert!(c.replace_placeholder_node_in_place(parent_id, 11, r0, 1, &mut off));
        while c.commit().is_some() {}
        let k = c.key(r0).unwrap();
        assert!(
            c.nodes[k as usize].view_style.opacity < 0.6,
            "slot 1 after RawText must be element index 0 (first:)"
        );
        assert_eq!(
            c.nodes[k as usize].position_used,
            Core::<FakeEngine>::position_at(0, 3)
        );
    }

    // 3. Same-commit tail append + replace old-last + replace newly-appended tail.
    {
        let mut c = core();
        let parent_id: NodeId = 2;
        c.apply(Op::Create {
            id: parent_id,
            tag: Tag::View,
        })
        .unwrap();
        c.apply(Op::SetProp {
            id: parent_id,
            prop: Prop::Class("space-y-2".into()),
        })
        .unwrap();
        c.apply(Op::Insert {
            parent: ROOT_ID,
            child: parent_id,
            before: None,
        })
        .unwrap();
        for i in 0..4u32 {
            let id = 10 + i;
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(Op::Placeholder { id }).unwrap();
            c.apply(Op::SetProp {
                id,
                prop: Prop::Class("h-5 last:opacity-50".into()),
            })
            .unwrap();
            c.apply(Op::Insert {
                parent: parent_id,
                child: id,
                before: None,
            })
            .unwrap();
        }
        while c.commit().is_some() {}

        // Append placeholder 14, then replace both old-last (13) and new-last (14) before commit.
        c.apply(Op::Create {
            id: 14,
            tag: Tag::View,
        })
        .unwrap();
        c.apply(Op::Placeholder { id: 14 }).unwrap();
        c.apply(Op::SetProp {
            id: 14,
            prop: Prop::Class("h-5 last:opacity-50".into()),
        })
        .unwrap();
        c.apply(Op::Insert {
            parent: parent_id,
            child: 14,
            before: None,
        })
        .unwrap();

        let r3: NodeId = 300;
        let r4: NodeId = 301;
        for id in [r3, r4] {
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(Op::SetProp {
                id,
                prop: Prop::Class("last:opacity-50".into()),
            })
            .unwrap();
            c.apply(make_style_op(id, &[("height", StyleValue::Number(20.0))]))
                .unwrap();
        }
        let mut off = 0;
        assert!(c.replace_placeholder_node_in_place(parent_id, 13, r3, 3, &mut off));
        assert!(c.replace_placeholder_node_in_place(parent_id, 14, r4, 4, &mut off));
        while c.commit().is_some() {}

        let k3 = c.key(r3).unwrap();
        let k4 = c.key(r4).unwrap();
        assert!((c.nodes[k3 as usize].view_style.opacity - 1.0).abs() < 1e-4);
        assert!(c.nodes[k4 as usize].view_style.opacity < 0.6);
        assert!(c.nodes[k3 as usize].spaced());
        assert!(!c.nodes[k4 as usize].spaced());
        assert_eq!(c.nodes[k3 as usize].frame.origin.y, px(84.0));
        assert_eq!(c.nodes[k4 as usize].frame.origin.y, px(112.0));
    }
}

/// Differential check across random lists of placeholders, rows, non-element
/// `RawText` children, `PassPosition` wrappers, positional classes
/// (`first:`, `last:`, `odd:`, `even:`, `only:`), and `space-y-*`, comparing
/// every committed frame against mounting the exact same list from scratch.
#[test]
fn placeholder_replace_matches_fresh_mount_across_random_lists() {
    use crate::{
        StyleValue,
        ops::{Op, Prop, Tag},
        style::{Style, StylePatch},
    };

    const CLASSES: &[&str] = &[
        "",
        "odd:opacity-50",
        "even:opacity-50",
        "first:opacity-50",
        "last:opacity-50",
        "only:opacity-50",
        "first:mt-4 last:mb-4 odd:opacity-50 even:p-1 only:opacity-25",
    ];
    const SIZED_PLACEHOLDER_CLASSES: &[&str] = &[
        "h-5",
        "h-5 odd:opacity-50",
        "h-5 even:opacity-50",
        "h-5 first:opacity-50",
        "h-5 last:opacity-50",
        "h-5 only:opacity-50",
        "h-5 first:mt-4 last:mb-4 odd:opacity-50 even:p-1 only:opacity-25",
    ];
    const SPACES: &[&str] = &["", "space-y-2", "space-y-4"];

    #[derive(Clone)]
    enum ChildModel {
        RawText {
            id: NodeId,
        },
        Placeholder {
            id: NodeId,
            class: &'static str,
        },
        Row {
            id: NodeId,
            class: &'static str,
            height: f32,
            pass_child: Option<(NodeId, &'static str)>,
        },
    }

    impl ChildModel {
        fn id(&self) -> NodeId {
            match *self {
                Self::RawText { id } | Self::Placeholder { id, .. } | Self::Row { id, .. } => id,
            }
        }
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn range(&mut self, n: usize) -> usize {
            (self.next() as usize) % n
        }
    }

    let make_style_op = |id: NodeId, pairs: &[(&str, StyleValue<'_>)]| {
        let mut style = Box::<Style>::default();
        let mut patch = StylePatch::default();
        for &(k, v) in pairs {
            patch.set(&mut style, k, v).unwrap();
        }
        Op::SetStyle { id, style, patch }
    };

    let apply_create = |c: &mut Core<FakeEngine>, item: &ChildModel| match *item {
        ChildModel::RawText { id } => {
            c.apply(Op::CreateText {
                id,
                text: String::new(),
            })
            .unwrap();
        }
        ChildModel::Placeholder { id, class } => {
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(Op::Placeholder { id }).unwrap();
            if !class.is_empty() {
                c.apply(Op::SetProp {
                    id,
                    prop: Prop::Class(class.into()),
                })
                .unwrap();
            }
        }
        ChildModel::Row {
            id,
            class,
            height,
            pass_child,
        } => {
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            if !class.is_empty() {
                c.apply(Op::SetProp {
                    id,
                    prop: Prop::Class(class.into()),
                })
                .unwrap();
            }
            c.apply(make_style_op(id, &[("height", StyleValue::Number(height))]))
                .unwrap();
            if let Some((child_id, child_class)) = pass_child {
                c.apply(Op::SetProp {
                    id,
                    prop: Prop::PassPosition(true),
                })
                .unwrap();
                c.apply(Op::Create {
                    id: child_id,
                    tag: Tag::View,
                })
                .unwrap();
                c.apply(Op::SetProp {
                    id: child_id,
                    prop: Prop::Class(child_class.into()),
                })
                .unwrap();
                c.apply(make_style_op(
                    child_id,
                    &[("height", StyleValue::Number(10.0))],
                ))
                .unwrap();
                c.apply(Op::Insert {
                    parent: id,
                    child: child_id,
                    before: None,
                })
                .unwrap();
            }
        }
    };

    let mut rng = Rng(0x9461_5eed_cafe_beef);
    let mut frames_checked = 0usize;

    for list_idx in 0..300usize {
        let mut c = core();
        let scroll_id: NodeId = 4;
        let spacer_id: NodeId = 5;
        let parent_id: NodeId = 2;
        // Half the lists place `parent` off-screen in a scroll view with
        // fixed-height placeholders so `frame` matches bit-for-bit; the other
        // half keep bare placeholders on-screen so `row_asked` / `size_placeholders`
        // paths are also exercised while checking exact margin/padding/opacity/position.
        let fixed_frames = list_idx % 2 == 0;
        let ph_classes = if fixed_frames {
            SIZED_PLACEHOLDER_CLASSES
        } else {
            CLASSES
        };
        let mut space = SPACES[rng.range(SPACES.len())];
        let mount_parent = if fixed_frames {
            c.apply(Op::Create {
                id: scroll_id,
                tag: Tag::Scroll,
            })
            .unwrap();
            c.apply(make_style_op(
                scroll_id,
                &[("height", StyleValue::Number(300.0))],
            ))
            .unwrap();
            c.apply(Op::Insert {
                parent: ROOT_ID,
                child: scroll_id,
                before: None,
            })
            .unwrap();
            c.apply(Op::Create {
                id: spacer_id,
                tag: Tag::View,
            })
            .unwrap();
            c.apply(make_style_op(
                spacer_id,
                &[("height", StyleValue::Number(2000.0))],
            ))
            .unwrap();
            c.apply(Op::Insert {
                parent: scroll_id,
                child: spacer_id,
                before: None,
            })
            .unwrap();
            scroll_id
        } else {
            ROOT_ID
        };
        c.apply(Op::Create {
            id: parent_id,
            tag: Tag::View,
        })
        .unwrap();
        if !space.is_empty() {
            c.apply(Op::SetProp {
                id: parent_id,
                prop: Prop::Class(space.into()),
            })
            .unwrap();
        }
        c.apply(Op::Insert {
            parent: mount_parent,
            child: parent_id,
            before: None,
        })
        .unwrap();

        let mut next_id: NodeId = 10;
        let mut model: Vec<ChildModel> = Vec::new();
        let initial_len = rng.range(12);
        for _ in 0..initial_len {
            let id = next_id;
            next_id += 1;
            let item = match rng.range(6) {
                0 => ChildModel::RawText { id },
                1..=3 => ChildModel::Placeholder {
                    id,
                    class: ph_classes[rng.range(ph_classes.len())],
                },
                _ => {
                    let pass_child = if rng.range(4) == 0 {
                        let cid = next_id;
                        next_id += 1;
                        Some((cid, CLASSES[1 + rng.range(CLASSES.len() - 1)]))
                    } else {
                        None
                    };
                    ChildModel::Row {
                        id,
                        class: CLASSES[rng.range(CLASSES.len())],
                        height: if fixed_frames {
                            20.0
                        } else {
                            16.0 + (rng.range(3) as f32) * 8.0
                        },
                        pass_child,
                    }
                }
            };
            apply_create(&mut c, &item);
            c.apply(Op::Insert {
                parent: parent_id,
                child: item.id(),
                before: None,
            })
            .unwrap();
            model.push(item);
        }
        while c.commit().is_some() {}

        for step in 0..16usize {
            let ops_in_commit = 1 + rng.range(5);
            let mut offset = 0usize;
            for _ in 0..ops_in_commit {
                let action = rng.range(10);
                match action {
                    // Replace a placeholder in place (most frequent).
                    0..=4 => {
                        let ph_indices: Vec<usize> = model
                            .iter()
                            .enumerate()
                            .filter_map(|(i, m)| {
                                matches!(m, ChildModel::Placeholder { .. }).then_some(i)
                            })
                            .collect();
                        if !ph_indices.is_empty() {
                            let idx = ph_indices[rng.range(ph_indices.len())];
                            let old_id = model[idx].id();
                            let new_id = next_id;
                            next_id += 1;
                            let pass_child = if rng.range(5) == 0 {
                                let cid = next_id;
                                next_id += 1;
                                Some((cid, CLASSES[1 + rng.range(CLASSES.len() - 1)]))
                            } else {
                                None
                            };
                            let item = ChildModel::Row {
                                id: new_id,
                                class: CLASSES[rng.range(CLASSES.len())],
                                height: if fixed_frames {
                                    20.0
                                } else {
                                    16.0 + (rng.range(3) as f32) * 8.0
                                },
                                pass_child,
                            };
                            apply_create(&mut c, &item);
                            assert!(
                                c.replace_placeholder_node_in_place(
                                    parent_id,
                                    old_id,
                                    new_id,
                                    idx,
                                    &mut offset
                                ),
                                "list {list_idx} step {step}: expected in-place replace at {idx}"
                            );
                            model[idx] = item;
                        }
                    }
                    // Tail append (placeholder or row or raw text).
                    5..=6 if model.len() < 20 => {
                        let id = next_id;
                        next_id += 1;
                        let item = match rng.range(5) {
                            0 => ChildModel::RawText { id },
                            1..=3 => ChildModel::Placeholder {
                                id,
                                class: ph_classes[rng.range(ph_classes.len())],
                            },
                            _ => ChildModel::Row {
                                id,
                                class: CLASSES[rng.range(CLASSES.len())],
                                height: if fixed_frames {
                                    20.0
                                } else {
                                    16.0 + (rng.range(3) as f32) * 8.0
                                },
                                pass_child: None,
                            },
                        };
                        apply_create(&mut c, &item);
                        c.apply(Op::Insert {
                            parent: parent_id,
                            child: item.id(),
                            before: None,
                        })
                        .unwrap();
                        model.push(item);
                    }
                    // Insert before a random existing child.
                    7 if !model.is_empty() && model.len() < 20 => {
                        let idx = rng.range(model.len());
                        let before_id = model[idx].id();
                        let id = next_id;
                        next_id += 1;
                        let item = if rng.range(2) == 0 {
                            ChildModel::Placeholder {
                                id,
                                class: ph_classes[rng.range(ph_classes.len())],
                            }
                        } else {
                            ChildModel::Row {
                                id,
                                class: CLASSES[rng.range(CLASSES.len())],
                                height: 20.0,
                                pass_child: None,
                            }
                        };
                        apply_create(&mut c, &item);
                        c.apply(Op::Insert {
                            parent: parent_id,
                            child: item.id(),
                            before: Some(before_id),
                        })
                        .unwrap();
                        model.insert(idx, item);
                    }
                    // Remove a random child.
                    8 if !model.is_empty() => {
                        let idx = rng.range(model.len());
                        let removed = model.remove(idx);
                        c.apply(Op::Remove {
                            parent: parent_id,
                            child: removed.id(),
                        })
                        .unwrap();
                        c.apply(Op::Release { id: removed.id() }).unwrap();
                        if let ChildModel::Row {
                            pass_child: Some((cid, _)),
                            ..
                        } = removed
                        {
                            c.apply(Op::Release { id: cid }).unwrap();
                        }
                    }
                    // Toggle parent's `space-y-*` class.
                    9 => {
                        space = SPACES[rng.range(SPACES.len())];
                        c.apply(Op::SetProp {
                            id: parent_id,
                            prop: Prop::Class(space.into()),
                        })
                        .unwrap();
                    }
                    _ => {}
                }
            }
            while c.commit().is_some() {}

            // Mount the exact same list fresh and compare every child.
            let mut fresh = core();
            let fresh_mount_parent = if fixed_frames {
                fresh
                    .apply(Op::Create {
                        id: scroll_id,
                        tag: Tag::Scroll,
                    })
                    .unwrap();
                fresh
                    .apply(make_style_op(
                        scroll_id,
                        &[("height", StyleValue::Number(300.0))],
                    ))
                    .unwrap();
                fresh
                    .apply(Op::Insert {
                        parent: ROOT_ID,
                        child: scroll_id,
                        before: None,
                    })
                    .unwrap();
                fresh
                    .apply(Op::Create {
                        id: spacer_id,
                        tag: Tag::View,
                    })
                    .unwrap();
                fresh
                    .apply(make_style_op(
                        spacer_id,
                        &[("height", StyleValue::Number(2000.0))],
                    ))
                    .unwrap();
                fresh
                    .apply(Op::Insert {
                        parent: scroll_id,
                        child: spacer_id,
                        before: None,
                    })
                    .unwrap();
                scroll_id
            } else {
                ROOT_ID
            };
            fresh
                .apply(Op::Create {
                    id: parent_id,
                    tag: Tag::View,
                })
                .unwrap();
            if !space.is_empty() {
                fresh
                    .apply(Op::SetProp {
                        id: parent_id,
                        prop: Prop::Class(space.into()),
                    })
                    .unwrap();
            }
            fresh
                .apply(Op::Insert {
                    parent: fresh_mount_parent,
                    child: parent_id,
                    before: None,
                })
                .unwrap();
            for item in &model {
                apply_create(&mut fresh, item);
                fresh
                    .apply(Op::Insert {
                        parent: parent_id,
                        child: item.id(),
                        before: None,
                    })
                    .unwrap();
            }
            while fresh.commit().is_some() {}

            frames_checked += 1;
            let same_bounds = |a: crate::geometry::Bounds<Points>,
                               b: crate::geometry::Bounds<Points>| {
                a.origin.x.0.to_bits() == b.origin.x.0.to_bits()
                    && a.origin.y.0.to_bits() == b.origin.y.0.to_bits()
                    && a.size.width.0.to_bits() == b.size.width.0.to_bits()
                    && a.size.height.0.to_bits() == b.size.height.0.to_bits()
            };
            let elem_count = model
                .iter()
                .filter(|m| !matches!(m, ChildModel::RawText { .. }))
                .count();
            let mut elem_idx = 0usize;
            for (idx, item) in model.iter().enumerate() {
                let is_elem = !matches!(item, ChildModel::RawText { .. });
                let my_elem_idx = if is_elem {
                    let i = elem_idx;
                    elem_idx += 1;
                    i
                } else {
                    0
                };
                let expected_bits = Core::<FakeEngine>::position_at(my_elem_idx, elem_count);
                let id = item.id();
                let k = c.key(id).unwrap();
                let fk = fresh.key(id).unwrap();
                let n = &c.nodes[k as usize];
                let fn_ = &fresh.nodes[fk as usize];
                if let (Some(nl), Some(fnl)) = (n.layout, fn_.layout) {
                    let ns = c.layout.style(nl);
                    let fns = fresh.layout.style(fnl);
                    assert_eq!(
                        ns.margin, fns.margin,
                        "list {list_idx} step {step} child {idx} (id {id}): margin mismatch (space={space:?})"
                    );
                    assert_eq!(
                        ns.padding, fns.padding,
                        "list {list_idx} step {step} child {idx} (id {id}): padding mismatch (space={space:?})"
                    );
                }
                if fixed_frames {
                    assert!(
                        same_bounds(n.frame, fn_.frame),
                        "list {list_idx} step {step} child {idx} (id {id}): frame {:?} != {:?} (space={space:?})",
                        n.frame,
                        fn_.frame
                    );
                }
                assert!(
                    (n.view_style.opacity - fn_.view_style.opacity).abs() < 1e-4,
                    "list {list_idx} step {step} child {idx} (id {id}): opacity {} != {} (space={space:?})",
                    n.view_style.opacity,
                    fn_.view_style.opacity
                );
                assert_eq!(
                    n.spaced(),
                    fn_.spaced(),
                    "list {list_idx} step {step} child {idx} (id {id}): spaced mismatch"
                );
                let reads_own_pos = n
                    .classes
                    .as_ref()
                    .is_some_and(|cl| cl.deps() & crate::tailwind::deps::POSITION != 0);
                if reads_own_pos {
                    assert_eq!(
                        n.position_used, expected_bits,
                        "list {list_idx} step {step} child {idx} (id {id}): position_used mismatch"
                    );
                    assert_eq!(
                        n.position_used, fn_.position_used,
                        "list {list_idx} step {step} child {idx} (id {id}): position_used vs fresh mismatch"
                    );
                } else if n.position_used != 0 {
                    // A `PassPosition` wrapper without positional classes caches
                    // its own bits unless a later `space-*` restyle clears them to 0.
                    assert_eq!(
                        n.position_used, expected_bits,
                        "list {list_idx} step {step} child {idx} (id {id}): stale cached position_used"
                    );
                }
                if let ChildModel::Row {
                    pass_child: Some((cid, _)),
                    ..
                } = *item
                {
                    let ck = c.key(cid).unwrap();
                    let fck = fresh.key(cid).unwrap();
                    let cn = &c.nodes[ck as usize];
                    let fcn = &fresh.nodes[fck as usize];
                    assert_eq!(
                        cn.frame, fcn.frame,
                        "list {list_idx} step {step} child {idx} pass_child {cid}: frame mismatch"
                    );
                    assert!(
                        (cn.view_style.opacity - fcn.view_style.opacity).abs() < 1e-4,
                        "list {list_idx} step {step} child {idx} pass_child {cid}: opacity mismatch"
                    );
                    assert_eq!(
                        cn.position_used, fcn.position_used,
                        "list {list_idx} step {step} child {idx} pass_child {cid}: position_used mismatch"
                    );
                }
            }
        }
    }
    assert_eq!(frames_checked, 300 * 16);
}

/// `cargo test --release -p nsh-core --lib bench_each_placeholder_single_replace -- --ignored --nocapture --test-threads=1`
#[test]
#[ignore]
fn bench_each_placeholder_single_replace() {
    use crate::{
        StyleValue,
        ops::{Op, Prop, Tag},
        style::{Style, StylePatch},
    };

    let make_style_op = |id: NodeId, pairs: &[(&str, StyleValue<'_>)]| {
        let mut style = Box::<Style>::default();
        let mut patch = StylePatch::default();
        for &(k, v) in pairs {
            patch.set(&mut style, k, v).unwrap();
        }
        Op::SetStyle { id, style, patch }
    };

    let cases: &[(&str, u32, &str, &str, usize, usize)] = &[
        ("50 rows odd:, 1/commit", 50, "", "odd:opacity-50", 1, 40),
        (
            "2000 rows odd:, 1/commit",
            2_000,
            "",
            "odd:opacity-50",
            1,
            40,
        ),
        (
            "2000 rows last:, 1/commit",
            2_000,
            "",
            "last:opacity-50",
            1,
            40,
        ),
        (
            "2000 rows odd: + space-y-2, 1/commit",
            2_000,
            "space-y-2",
            "odd:opacity-50",
            1,
            40,
        ),
        (
            "2000 rows odd: + space-y-2, 10/commit",
            2_000,
            "space-y-2",
            "odd:opacity-50",
            10,
            4,
        ),
        ("2000 plain rows, 1/commit", 2_000, "", "", 1, 40),
    ];

    for &(label, rows, parent_class, row_class, per_commit, commits) in cases {
        let mut samples = Vec::new();
        for round in 0..7 {
            let mut c = core();
            let parent_id: NodeId = 2;
            c.apply(Op::Create {
                id: parent_id,
                tag: Tag::View,
            })
            .unwrap();
            if !parent_class.is_empty() {
                c.apply(Op::SetProp {
                    id: parent_id,
                    prop: Prop::Class(parent_class.into()),
                })
                .unwrap();
            }
            c.apply(Op::Insert {
                parent: ROOT_ID,
                child: parent_id,
                before: None,
            })
            .unwrap();
            for i in 0..rows {
                let id = 1_000 + i;
                c.apply(Op::Create { id, tag: Tag::View }).unwrap();
                c.apply(Op::Placeholder { id }).unwrap();
                if !row_class.is_empty() {
                    c.apply(Op::SetProp {
                        id,
                        prop: Prop::Class(row_class.into()),
                    })
                    .unwrap();
                }
                c.apply(Op::Insert {
                    parent: parent_id,
                    child: id,
                    before: None,
                })
                .unwrap();
            }
            while c.commit().is_some() {}

            let start = Instant::now();
            let mut offset = 0usize;
            for step in 0..commits {
                for j in 0..per_commit {
                    let idx = step * per_commit + j;
                    let old_id = 1_000 + idx as NodeId;
                    let new_id = 100_000 + idx as NodeId;
                    c.apply(Op::Create {
                        id: new_id,
                        tag: Tag::View,
                    })
                    .unwrap();
                    if !row_class.is_empty() {
                        c.apply(Op::SetProp {
                            id: new_id,
                            prop: Prop::Class(row_class.into()),
                        })
                        .unwrap();
                    }
                    c.apply(make_style_op(
                        new_id,
                        &[("height", StyleValue::Number(44.0))],
                    ))
                    .unwrap();
                    assert!(c.replace_placeholder_node_in_place(
                        parent_id,
                        old_id,
                        new_id,
                        idx,
                        &mut offset
                    ));
                }
                while c.commit().is_some() {}
            }
            let elapsed = start.elapsed();
            if round >= 2 {
                samples.push(elapsed.as_secs_f64() * 1e6 / commits as f64);
            }
        }
        samples.sort_by(|a, b| a.total_cmp(b));
        println!(
            "bench_each_placeholder_single_replace [{label}]: median {:.1} us/commit (min {:.1} us)",
            samples[samples.len() / 2],
            samples[0]
        );
    }
}
