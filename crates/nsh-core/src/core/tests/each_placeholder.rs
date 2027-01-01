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
fn grouped_placeholders_skip_clean_groups_and_track_rendered_siblings() {
    let mut c = core();
    let mut ops = vec![
        Op::Create {
            id: 2,
            tag: Tag::Scroll,
        },
        style_op(
            2,
            &[
                ("width", StyleValue::Number(320.0)),
                ("height", StyleValue::Number(400.0)),
            ],
        ),
        Op::Insert {
            parent: ROOT_ID,
            child: 2,
            before: None,
        },
        Op::Create {
            id: 4,
            tag: Tag::View,
        },
        style_op(4, &[("width", StyleValue::Number(320.0))]),
        Op::Insert {
            parent: 2,
            child: 4,
            before: None,
        },
    ];
    let mut rendered = Vec::new();
    for i in 0..8u32 {
        let id = 10 + i * 2;
        rendered.push(id);
        ops.push(Op::Create { id, tag: Tag::View });
        ops.push(style_op(id, &[("height", StyleValue::Number(30.0))]));
        ops.push(Op::Insert {
            parent: 4,
            child: id,
            before: None,
        });
    }
    let mut placeholders = Vec::new();
    for i in 0..200u32 {
        let id = 100 + i * 2;
        placeholders.push(id);
        ops.push(Op::Create { id, tag: Tag::View });
        ops.push(Op::Placeholder { id });
        ops.push(Op::Insert {
            parent: 4,
            child: id,
            before: None,
        });
    }
    apply(&mut c, ops);
    while c.commit().is_some() {}
    let parent_key = c.key(4).unwrap();
    let ph199_id = placeholders[199];
    let ph199_key = c.key(ph199_id).unwrap();
    let ph199_layout = c.nodes[ph199_key as usize].layout.unwrap();
    let group = c.placeholder_groups.get(&parent_key).unwrap();
    assert_eq!(group.items.len(), 200);
    assert_eq!(group.rendered_children.len(), 8);
    assert!(!group.dirty);
    assert_eq!(group.unsettled, 0);
    assert!(!c.nodes[ph199_key as usize].row_asked);
    assert_eq!(c.layout.unrounded_layout(ph199_layout).size.height, 30.0);

    // Growing a rendered sibling dirties the group and resizes placeholders.
    apply(
        &mut c,
        rendered
            .iter()
            .map(|&id| style_op(id, &[("height", StyleValue::Number(60.0))]))
            .collect(),
    );
    while c.commit().is_some() {}
    assert_eq!(c.layout.unrounded_layout(ph199_layout).size.height, 60.0);

    // Removing rendered siblings and making one absolute asks for placeholders.
    let mut ops: Vec<Op> = rendered[1..]
        .iter()
        .map(|&id| Op::Remove {
            parent: 4,
            child: id,
        })
        .collect();
    ops.push(style_op(
        rendered[0],
        &[("position", StyleValue::Str("absolute"))],
    ));
    apply(&mut c, ops);
    while c.commit().is_some() {}
    assert!(c.asked_rows.contains(&ph199_id));
}

#[test]
#[ignore = "micro-benchmark"]
fn bench_50k_row_growth_translate_placeholders() {
    use std::time::Instant;

    let mut c = core();
    c.set_viewport(size_pt(320.0, 800.0));
    let mut ops = vec![
        Op::Create {
            id: 2,
            tag: Tag::Scroll,
        },
        style_op(
            2,
            &[
                ("width", StyleValue::Number(320.0)),
                ("height", StyleValue::Number(800.0)),
            ],
        ),
        Op::Insert {
            parent: ROOT_ID,
            child: 2,
            before: None,
        },
        Op::Create {
            id: 4,
            tag: Tag::View,
        },
        style_op(4, &[("width", StyleValue::Number(320.0))]),
        Op::Insert {
            parent: 2,
            child: 4,
            before: None,
        },
    ];
    let n = 50_000u32;
    let mut first_row = 0u32;
    for i in 0..n {
        let id = 10 + i * 2;
        if i == 5 {
            first_row = id;
        }
        ops.push(Op::Create { id, tag: Tag::View });
        ops.push(style_op(id, &[("height", StyleValue::Number(20.0))]));
        ops.push(Op::Insert {
            parent: 4,
            child: id,
            before: None,
        });
    }
    apply(&mut c, ops);
    while c.commit().is_some() {}

    for step in 0..2u32 {
        let h = 20.0 + ((step + 1) % 2) as f32 * 10.0;
        apply(
            &mut c,
            vec![style_op(first_row, &[("height", StyleValue::Number(h))])],
        );
        c.commit().unwrap();
    }
    let t0 = Instant::now();
    for step in 0..10u32 {
        let h = 20.0 + ((step + 1) % 2) as f32 * 10.0;
        apply(
            &mut c,
            vec![style_op(first_row, &[("height", StyleValue::Number(h))])],
        );
        c.commit().unwrap();
    }
    let grow_us = t0.elapsed().as_secs_f64() * 1e6 / 10.0;

    // 5,000 placeholders + 20 rendered rows inside a scroll view, unrelated relayout commit.
    let mut pc = core();
    pc.set_viewport(size_pt(320.0, 800.0));
    let mut pops = vec![
        Op::Create {
            id: 2,
            tag: Tag::Scroll,
        },
        style_op(
            2,
            &[
                ("width", StyleValue::Number(320.0)),
                ("height", StyleValue::Number(800.0)),
            ],
        ),
        Op::Insert {
            parent: ROOT_ID,
            child: 2,
            before: None,
        },
        Op::Create {
            id: 3,
            tag: Tag::View,
        },
        style_op(3, &[("width", StyleValue::Number(320.0))]),
        Op::Insert {
            parent: 2,
            child: 3,
            before: None,
        },
        Op::Create {
            id: 4,
            tag: Tag::View,
        },
        style_op(4, &[("height", StyleValue::Number(20.0))]),
        Op::Insert {
            parent: ROOT_ID,
            child: 4,
            before: None,
        },
    ];
    for i in 0..20u32 {
        let id = 10 + i * 2;
        pops.push(Op::Create { id, tag: Tag::View });
        pops.push(style_op(id, &[("height", StyleValue::Number(40.0))]));
        pops.push(Op::Insert {
            parent: 3,
            child: id,
            before: None,
        });
    }
    for i in 0..5_000u32 {
        let id = 100 + i * 2;
        pops.push(Op::Create { id, tag: Tag::View });
        pops.push(Op::Placeholder { id });
        pops.push(Op::Insert {
            parent: 3,
            child: id,
            before: None,
        });
    }
    apply(&mut pc, pops);
    while pc.commit().is_some() {}

    for step in 0..2u32 {
        let h = 20.0 + ((step + 1) % 2) as f32 * 5.0;
        apply(
            &mut pc,
            vec![style_op(4, &[("height", StyleValue::Number(h))])],
        );
        pc.commit().unwrap();
    }
    let t1 = Instant::now();
    for step in 0..20u32 {
        let h = 20.0 + ((step + 1) % 2) as f32 * 5.0;
        apply(
            &mut pc,
            vec![style_op(4, &[("height", StyleValue::Number(h))])],
        );
        pc.commit().unwrap();
    }
    let ph_us = t1.elapsed().as_secs_f64() * 1e6 / 20.0;

    eprintln!(
        "bench_50k_row_growth_translate_placeholders: grow_50k={grow_us:.1}us/frame placeholders_5k={ph_us:.1}us/commit"
    );
}

fn placeholder(c: &mut Core<FakeEngine>, id: NodeId, class: &str) {
    c.apply(Op::Create { id, tag: Tag::View }).unwrap();
    c.apply(Op::Placeholder { id }).unwrap();
    if !class.is_empty() {
        c.apply(class_op(id, class)).unwrap();
    }
}

fn make_row(c: &mut Core<FakeEngine>, id: NodeId, class: &str) {
    c.apply(Op::Create { id, tag: Tag::View }).unwrap();
    if !class.is_empty() {
        c.apply(class_op(id, class)).unwrap();
    }
    c.apply(style_op(id, &[("height", StyleValue::Number(44.0))]))
        .unwrap();
}

fn swap_row(c: &mut Core<FakeEngine>, slot: usize, old: NodeId, new: NodeId) {
    assert!(c.replace_placeholder_node_in_place(2, old, new, slot, &mut 0));
}

#[test]
fn settled_swaps_apply_position_and_spacing_without_scanning_siblings() {
    for (parent, class, width) in [
        ("space-y-2", "odd:opacity-50", 640.0),
        (
            "@container w-full space-y-2",
            "odd:opacity-50 @md:w-16",
            64.0,
        ),
    ] {
        let mut c = core();
        c.set_viewport(size_pt(640.0, 480.0));
        view_with_classes(&mut c, 2, parent);
        apply(&mut c, add_root_node(3, Tag::Overlay));
        for id in 10..210 {
            placeholder(&mut c, id, "odd:opacity-50");
            c.insert(2, id, None).unwrap();
        }
        while c.commit().is_some() {}
        c.components.position_work.set(0);
        for i in 0..40 {
            make_row(&mut c, 300 + i, class);
            swap_row(&mut c, i as usize, 10 + i, 300 + i);
        }
        assert!(!c.overlay_state.hosts_dirty && !c.overlay_state.listeners_dirty);
        while c.commit().is_some() {}
        assert_eq!(c.components.position_work.get(), 0);
        for i in 0..40 {
            let row = &c.nodes[c.key(300 + i).unwrap() as usize];
            assert_eq!(
                row.position_used,
                Core::<FakeEngine>::position_at(i as usize, 200)
            );
            assert_eq!(row.view_style.opacity, if i % 2 == 0 { 0.5 } else { 1.0 });
            assert_eq!(row.frame.origin.y, px(i as f32 * 52.0));
            assert_eq!(row.frame.size.width, px(width));
        }
    }
}

fn replacement_parent(c: &mut Core<FakeEngine>, parent: &str, rtl: bool) {
    view_with_classes(c, 2, parent);
    if parent.contains("group") {
        c.set_prop(2, crate::ops::Prop::ProjectedData((&["open"][..]).into()))
            .unwrap();
    }
    if rtl {
        c.apply(style_op(2, &[("direction", StyleValue::Str("rtl"))]))
            .unwrap();
    }
}

const COMBINED: &str = "odd:opacity-50 group-data-open:w-16 @xs:p-2 rtl:pb-4";

/// Count class resolutions after creation, including cache hits. The position
/// should be available to any restyle caused by joining the parent.
#[test]
fn settled_swaps_share_the_arrival_restyle() {
    for (parent, class, rtl, rows, slot, expected) in [
        (
            "@container w-full",
            "odd:opacity-50 @xs:w-16",
            false,
            50,
            1,
            1,
        ),
        (
            "group",
            "odd:opacity-50 group-data-open:w-16",
            false,
            50,
            1,
            1,
        ),
        ("", "odd:opacity-50 rtl:w-16", true, 50, 1, 1),
        ("@container group w-full", COMBINED, true, 50, 1, 1),
        ("@container group w-full", COMBINED, false, 50, 1, 1),
        ("", "odd:opacity-50", false, 1, 0, 0),
        ("", "last:opacity-50", false, 1, 0, 0),
        ("", "odd:opacity-50", false, 50, 1, 1),
        ("", "odd:opacity-50", true, 50, 1, 1),
        // Out of the tree it was styled as an only child: odd, first and
        // last. What its classes read of that still holds here.
        ("", "odd:opacity-50", false, 50, 2, 0),
        ("", "last:opacity-50", false, 50, 49, 0),
    ] {
        let mut c = core();
        c.set_viewport(size_pt(640.0, 480.0));
        replacement_parent(&mut c, parent, rtl);
        for id in 10..10 + rows {
            placeholder(&mut c, id, "odd:opacity-50");
            c.insert(2, id, None).unwrap();
        }
        while c.commit().is_some() {}
        make_row(&mut c, 100, class);
        c.components.position_work.set(0);
        let before = c.work_counts();
        swap_row(&mut c, slot, 10 + slot as u32, 100);
        while c.commit().is_some() {}
        let work = c.work_counts().since(before);
        let row = &c.nodes[c.key(100).unwrap() as usize];
        let count = work.style_cache_hits + work.style_cache_misses;
        assert_eq!(
            count, expected,
            "{parent} {class} rtl={rtl} rows={rows} slot={slot}"
        );
        assert_eq!(
            row.position_used,
            Core::<FakeEngine>::position_at(slot, rows as usize)
        );
        assert_eq!(row.view_style.opacity, if slot == 1 { 1.0 } else { 0.5 });
        assert_eq!(c.components.position_work.get(), 0);
        if class.contains("w-16") {
            assert_eq!(row.frame.size.width, px(64.0));
        }
        if class == COMBINED {
            let padding = c.layout.unrounded_layout(row.layout.unwrap()).padding;
            assert_eq!(padding.top, 8.0);
            assert_eq!(padding.bottom, if rtl { 16.0 } else { 8.0 });
        }
    }
}

#[test]
fn restyled_replacement_still_updates_its_descendants() {
    let mut c = core();
    c.set_viewport(size_pt(640.0, 480.0));
    replacement_parent(&mut c, "@container group w-full", true);
    for id in [10, 11] {
        placeholder(&mut c, id, "odd:opacity-50");
        c.insert(2, id, None).unwrap();
    }
    while c.commit().is_some() {}
    make_row(&mut c, 20, COMBINED);
    c.set_prop(20, crate::ops::Prop::PassPosition(true))
        .unwrap();
    views_in(
        &mut c,
        &[
            (21, 20, "odd:opacity-50"),
            (22, 20, "group-data-open:w-8"),
            (23, 20, "@xs:w-12"),
        ],
    );
    swap_row(&mut c, 1, 11, 20);
    while c.commit().is_some() {}
    let node = |id| &c.nodes[c.key(id).unwrap() as usize];
    assert_eq!(node(21).view_style.opacity, 1.0);
    assert_eq!(
        node(21).position_used,
        Core::<FakeEngine>::position_at(1, 2)
    );
    assert_eq!(node(22).frame.size.width, px(32.0));
    assert_eq!(node(23).frame.size.width, px(48.0));
}

/// A menu's component draws nothing and is no sibling to space from: once it
/// takes the last place, the row before it is the last.
#[test]
fn a_menu_replacing_the_last_row_takes_the_margin_before_it() {
    let mut c = core();
    view_with_classes(&mut c, 2, "space-y-2");
    make_row(&mut c, 10, "");
    placeholder(&mut c, 11, "");
    for id in [10, 11] {
        c.insert(2, id, None).unwrap();
    }
    while c.commit().is_some() {}
    let spaced = |c: &Core<FakeEngine>| c.nodes[c.key(10).unwrap() as usize].spaced();
    assert!(spaced(&c));
    c.create(12, Tag::Native).unwrap();
    c.set_prop(
        12,
        crate::ops::Prop::Component(crate::platform::CONTEXT_MENU_COMPONENT.into()),
    )
    .unwrap();
    assert!(!c.is_element_child(c.key(12).unwrap()));
    swap_row(&mut c, 1, 11, 12);
    while c.commit().is_some() {}
    assert!(!spaced(&c));
}

#[test]
fn replaced_tail_and_appended_row_settle_together() {
    let mut c = core();
    view_with_classes(&mut c, 2, "");
    placeholder(&mut c, 10, "");
    c.insert(2, 10, None).unwrap();
    c.commit();
    // The first positional row must establish the parent's position cache.
    make_row(&mut c, 11, "only:opacity-50");
    swap_row(&mut c, 0, 10, 11);
    c.commit();
    let opacity =
        |c: &Core<FakeEngine>, id| c.nodes[c.key(id).unwrap() as usize].view_style.opacity;
    assert_eq!(opacity(&c, 11), 0.5);
    placeholder(&mut c, 12, "");
    c.insert(2, 12, None).unwrap();
    c.commit();
    assert_eq!(opacity(&c, 11), 1.0);
    placeholder(&mut c, 13, "");
    c.insert(2, 13, None).unwrap();
    for (slot, old) in [(1, 12), (2, 13)] {
        make_row(&mut c, old + 10, "last:opacity-50");
        swap_row(&mut c, slot, old, old + 10);
    }
    c.commit();
    assert_eq!(opacity(&c, 22), 1.0);
    assert_eq!(opacity(&c, 23), 0.5);
}

#[test]
fn replacement_registers_its_subtree_and_releases_an_explicit_anchor() {
    let mut c = core();
    c.create(2, Tag::View).unwrap();
    placeholder(&mut c, 3, "");
    c.insert(2, 3, None).unwrap();
    make_row(&mut c, 4, "");
    for (id, tag) in [(5, Tag::Input), (6, Tag::Overlay)] {
        c.apply(Op::Create { id, tag }).unwrap();
        c.insert(4, id, None).unwrap();
    }
    apply(&mut c, add_root_node(7, Tag::Overlay));
    c.apply(overlay_prop(
        7,
        crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(3)),
    ))
    .unwrap();
    // Drain creation work. Keep the parent detached so ensure_created cannot
    // queue the overlay on the replacement's behalf.
    while c.commit().is_some() {}
    let overlay = c.key(6).unwrap();
    assert!(c.overlay_state.queued.is_empty());
    assert!(!c.overlay_state.listeners_dirty);
    swap_row(&mut c, 0, 3, 4);
    assert!(c.overlay_state.listeners_dirty);
    assert!(c.overlay_state.queued.contains(&overlay));
    let parent = &c.nodes[c.key(2).unwrap() as usize];
    assert_eq!(parent.subtree_overlays, 1);
    assert_eq!(parent.unreclaimable_count, 1);
    assert_eq!(parent.reclaim_nodes, 3); // The uncreated overlay is opaque.
    c.insert(ROOT_ID, 2, None).unwrap();
    let batch = c.commit().unwrap();
    assert_eq!(c.overlay(overlay).unwrap().host, Some(ROOT_ID));
    assert!(inserts(&batch).contains(&(ROOT_ID, 6, None)));
}

#[test]
fn placeholder_edits_match_fresh_mounts() {
    use crate::ops::Prop;

    #[derive(Clone, Copy, Debug)]
    enum Row {
        Text,
        Pending,
        Plain,
        Styled,
        Wrapper,
    }
    use Row::*;
    const STYLE: &str = "first:mt-4 last:mb-4 odd:opacity-50 even:p-1 only:opacity-25";

    fn create(c: &mut Core<FakeEngine>, id: NodeId, row: Row, fixed: bool) {
        match row {
            Text => c
                .apply(Op::CreateText {
                    id,
                    text: String::new(),
                })
                .unwrap(),
            Pending => placeholder(c, id, if fixed { "h-11" } else { "" }),
            Plain => make_row(c, id, ""),
            Styled => make_row(c, id, STYLE),
            Wrapper => {
                make_row(c, id, "");
                c.set_prop(id, Prop::PassPosition(true)).unwrap();
                views_in(c, &[(id + 1, id, STYLE)]);
            }
        }
    }

    let mut seed = 0x9461_5eed_u64;
    let mut pick = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for list in 0..300 {
        // Offscreen placeholders keep a stable estimate for frame comparisons.
        // Visible placeholders can be requested at different stages of an edit.
        let fixed = list % 2 == 0;
        let mount = |space: &str| {
            let mut c = core();
            if fixed {
                apply(&mut c, add_root_node(4, Tag::Scroll));
                views_in(&mut c, &[(5, 4, "h-[2000px]"), (2, 4, space)]);
            } else {
                view_with_classes(&mut c, 2, space);
            }
            c
        };
        let mut space = "";
        let mut c = mount(space);
        let mut rows: Vec<(NodeId, Row)> = Vec::new();
        let mut id = 10;
        for step in 0..16 {
            for _ in 0..=pick(5) {
                id += 2;
                let index = pick(rows.len() + 1);
                match (pick(8), rows.get(index).copied()) {
                    (0, _) => {
                        space = ["", "space-y-2", "space-y-4"][pick(3)];
                        c.apply(class_op(2, space)).unwrap();
                    }
                    (1, Some((old, row))) => {
                        rows.remove(index);
                        c.release(old).unwrap();
                        if matches!(row, Wrapper) {
                            c.release(old + 1).unwrap();
                        }
                    }
                    (_, Some((old, Pending))) => {
                        let row = [Plain, Styled, Wrapper][pick(3)];
                        create(&mut c, id, row, fixed);
                        swap_row(&mut c, index, old, id);
                        rows[index] = (id, row);
                    }
                    _ => {
                        let row = [Text, Styled, Pending, Pending, Pending][pick(5)];
                        create(&mut c, id, row, fixed);
                        c.insert(2, id, rows.get(index).map(|r| r.0)).unwrap();
                        rows.insert(index, (id, row));
                    }
                }
            }
            while c.commit().is_some() {}
            let mut fresh = mount(space);
            for &(id, row) in &rows {
                create(&mut fresh, id, row, fixed);
                fresh.insert(2, id, None).unwrap();
            }
            while fresh.commit().is_some() {}
            for &(id, row) in &rows {
                if matches!(row, Text) {
                    continue;
                }
                for key in id..=id + u32::from(matches!(row, Wrapper)) {
                    let snapshot = |c: &Core<FakeEngine>| {
                        let n = &c.nodes[c.key(key).unwrap() as usize];
                        let style = c.layout.style(n.layout.unwrap());
                        let position = n.classes.as_ref().map(|_| n.position_used);
                        (
                            style.margin,
                            style.padding,
                            n.spaced(),
                            n.view_style.opacity,
                            position,
                            fixed.then_some(n.frame),
                        )
                    };
                    assert_eq!(
                        snapshot(&c),
                        snapshot(&fresh),
                        "list {list} step {step} node {key}: {rows:?}"
                    );
                }
            }
        }
    }
}

/// Run with `cargo test --release -p nsh-core --lib bench_each_placeholder_replace -- --ignored --nocapture`.
#[test]
#[ignore]
fn bench_each_placeholder_replace() {
    let odd = "odd:opacity-50";
    let responsive = "odd:opacity-50 @md:p-2";
    for (rows, parent, class, batch, overlays) in [
        (1, "", odd, 1, 0),
        (50, "@container w-full", "odd:opacity-50 @xs:w-16", 1, 0),
        (50, "@container w-full", "odd:opacity-50 @xs:w-16", 10, 0),
        (50, "group", "odd:opacity-50 group-data-open:w-16", 10, 0),
        (50, "", "odd:opacity-50 rtl:w-16", 10, 0),
        (50, "@container group w-full", COMBINED, 10, 0),
        (50, "", odd, 1, 0),
        (2000, "", odd, 1, 0),
        (2000, "", "last:opacity-50", 1, 0),
        (2000, "space-y-2", odd, 1, 0),
        (2000, "space-y-2", odd, 10, 0),
        (2000, "", "", 1, 0),
        (2000, "@container space-y-2", responsive, 10, 0),
        (5000, "space-y-2", odd, 40, 200),
    ] {
        let mut samples = Vec::new();
        for round in 0..7 {
            let mut c = core();
            replacement_parent(&mut c, parent, class.contains("rtl:"));
            for id in 10..10 + overlays {
                apply(&mut c, add_root_node(id, Tag::Overlay));
            }
            for id in 1000..1000 + rows {
                placeholder(&mut c, id, class);
                c.insert(2, id, None).unwrap();
            }
            while c.commit().is_some() {}

            let start = Instant::now();
            for i in 0..rows.min(40) {
                make_row(&mut c, 10000 + i, class);
                swap_row(&mut c, i as usize, 1000 + i, 10000 + i);
                if (i + 1) % batch == 0 {
                    while c.commit().is_some() {}
                }
            }
            let elapsed = start.elapsed();
            if round >= 2 {
                samples.push(elapsed / (rows.min(40) / batch));
            }
        }
        samples.sort_unstable();
        println!(
            "{rows} rows, {parent} {class}, {batch}/commit, {overlays} overlays: {:?}/commit",
            samples[2]
        );
    }
}
