//! `cargo test --release -p nsh-base --lib bench_data_table_copy -- --ignored --nocapture --test-threads=1`
//! A: selection_text, B: batched row/column, R: the equivalent production range.
//! R is a reference, not the candidate: it uses write_tsv instead of write_to.

use std::{hint::black_box, time::Instant};

use nsh_core::{ApproxTextEngine, Core, MountItem, element::Root, prelude::*};

use super::{COPY_ROWS, Dt, Selection};
use crate::data_table::{
    ColumnFixed, DataTableCellPosition, DataTableCellRange, DataTableColumn, DataTableEvent,
    DataTableProps, DataTableRows, data::Cell,
};

const ORDERS: [[usize; 3]; 6] = [
    [0, 1, 2],
    [2, 1, 0],
    [1, 2, 0],
    [0, 2, 1],
    [2, 0, 1],
    [1, 0, 2],
];
const ROUNDS: usize = 2 * ORDERS.len();
type CopyText = fn(&Dt) -> Option<String>;

// Only the two branches under test. Keep write_cell's raw field semantics,
// including separators on either side of the supplied window.
fn batched(dt: &Dt) -> Option<String> {
    let st = dt.st.borrow();
    let (rows, columns) = match &st.selection {
        Selection::Row(row) => (*row..*row + 1, st.columns.order()),
        Selection::Column(def) => (0..dt.row_count().min(COPY_ROWS), std::slice::from_ref(def)),
        _ => unreachable!(),
    };
    let start = dt.props.data_start.get_untracked() as usize;
    let mut text = String::new();
    dt.props.data.with_untracked(|data| {
        for (i, row) in rows.enumerate() {
            if i > 0 {
                text.push('\n');
            }
            let at = row.checked_sub(start).filter(|&at| at < data.len());
            for (j, &def) in columns.iter().enumerate() {
                if j > 0 {
                    text.push('\t');
                }
                if let Some(at) = at
                    && let Some(column) = st.defs.get(def)
                {
                    data.cell(at, &column.key, def).write_to(&mut text);
                }
            }
        }
    });
    Some(text)
}

fn median(mut samples: [f64; ROUNDS]) -> f64 {
    samples.sort_unstable_by(f64::total_cmp);
    (samples[ROUNDS / 2 - 1] + samples[ROUNDS / 2]) / 2.0
}

fn compare(dt: &Dt, name: &str, selection: Selection) {
    let rows = dt.row_count();
    let pos = |row: usize, def: usize| DataTableCellPosition::new(row as u32, def as u32);
    let (first, last, fields) = match selection {
        Selection::Column(def) => (pos(0, def), pos(rows - 1, def), rows.min(COPY_ROWS)),
        Selection::Row(row) => {
            let st = dt.st.borrow();
            let order = st.columns.order();
            (
                pos(row, order[0]),
                pos(row, *order.last().unwrap()),
                order.len(),
            )
        }
        _ => unreachable!(),
    };
    let range = Selection::Range(DataTableCellRange::new(first, last));
    let paths: [(Selection, CopyText); 3] = [
        (selection, Dt::selection_text),
        (selection, batched),
        (range, Dt::selection_text),
    ];
    // These fields need no TSV quoting. Check actual bytes before timing,
    // not just lengths, and check the cap even if all paths agree.
    dt.st.borrow_mut().selection = selection;
    let expected = dt.selection_text().unwrap();
    let separator = if matches!(selection, Selection::Row(_)) {
        '\t'
    } else {
        '\n'
    };
    assert_eq!(expected.split(separator).count(), fields, "{name}");
    for (sel, copy) in paths {
        dt.st.borrow_mut().selection = sel;
        assert!(
            copy(dt).unwrap().as_bytes() == expected.as_bytes(),
            "{name} {sel:?}"
        );
    }
    let bytes = expected.len();
    drop(expected);

    // Warm one batch, then use every ordering twice. Only string construction
    // and drop are timed, not changing selection, mounting or clipboard I/O.
    let iterations = (32_768 / fields).clamp(1, 4096);
    let sample = |index: usize| {
        let (sel, copy) = paths[index];
        dt.st.borrow_mut().selection = sel;
        let copy = black_box(copy);
        let start = Instant::now();
        for _ in 0..iterations {
            drop(black_box(copy(black_box(dt))));
        }
        start.elapsed().as_secs_f64() * 1e9 / iterations as f64
    };
    let mut times = [[0.0; ROUNDS]; 3];
    for path in 0..3 {
        sample(path);
    }
    for (round, order) in ORDERS.into_iter().cycle().take(ROUNDS).enumerate() {
        for path in order {
            times[path][round] = sample(path);
        }
    }
    let [a, b, r] = times;
    let ratios = std::array::from_fn(|i| b[i] / a[i]);
    let wins = ratios.iter().filter(|&&ratio| ratio < 1.0).count();
    println!(
        "{name} rows={rows} fields={fields} bytes={bytes} n={iterations} \
         median_ns A={:.1} B={:.1} R={:.1} paired_B/A={:.3} B_faster={wins}/{ROUNDS}",
        median(a),
        median(b),
        median(r),
        median(ratios)
    );
}

// A single view gives the real controller its owner, signals and event
// context without building cells. Core catches panics in event handlers,
// so check completion outside the handler as well.
thread_local! {
    static FINISHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct CopyHost;

impl Component for CopyHost {
    type Props = DataTableProps;
    type Event = DataTableEvent;

    fn view(props: DataTableProps, cx: Scope<DataTableEvent>) -> impl IntoElement {
        let dt = Dt::new(props, cx);
        view().on(EventKind::Press, move |_: &EventPayload| {
            let start = dt.props.data_start.get_untracked() as usize;
            if dt.row_count() == 1 {
                compare(&dt, "indexed-row", Selection::Row(0));
            } else if start > 0 {
                // This field does need TSV quoting. Compare only A and B.
                for sel in [Selection::Row(start + 1), Selection::Column(3)] {
                    dt.st.borrow_mut().selection = sel;
                    let original = dt.selection_text().unwrap();
                    assert!(original.contains("line\r\n"));
                    assert!(batched(&dt).unwrap().as_bytes() == original.as_bytes());
                }
                compare(&dt, "window-column", Selection::Column(0));
                compare(&dt, "before-window", Selection::Row(start - 1));
                compare(&dt, "in-window", Selection::Row(start));
                compare(&dt, "after-window", Selection::Row(dt.row_count() - 1));
            } else {
                for (def, name) in ["text", "number", "bool", "missing"]
                    .into_iter()
                    .enumerate()
                {
                    compare(&dt, name, Selection::Column(def));
                }
                compare(&dt, "mixed-row", Selection::Row(0));
            }
            FINISHED.set(true);
        })
    }
}

fn run(make: impl Fn() -> DataTableProps + Send + Sync + 'static) {
    let mut core = Core::new(ApproxTextEngine, Size::new(px(320.0), px(160.0)));
    core.mount_root(&Root::new::<CopyHost>(make));
    let batch = core.commit().unwrap();
    let id = batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::Create { id, .. } if core.listens(*id, EventKind::Press) => Some(*id),
            _ => None,
        })
        .unwrap();
    FINISHED.set(false);
    core.component_event(id, EventKind::Press, &EventPayload::None);
    assert!(FINISHED.get(), "copy benchmark did not finish");
}

#[test]
#[ignore = "release microbenchmark"]
fn bench_data_table_copy() {
    for (total, start, loaded) in [
        (4, 0, 4),
        (1_000, 0, 1_000),
        (10_000, 0, 10_000),
        (100_000, 0, 100_000),
        (100_001, 0, 100_001),
        (100_001, 50_000, 120),
    ] {
        run(move || {
            let mut columns =
                ["text", "number", "bool", "missing", "hidden"].map(|key| DataTableColumn {
                    key: key.into(),
                    ..Default::default()
                });
            columns[1].fixed = ColumnFixed::Right;
            columns[4].hidden = true;
            let data = DataTableRows::new(loaded)
                .texts("text", (0..loaded).map(|i| format!("株{i}")))
                .numbers(
                    "number",
                    (0..loaded).map(|i| {
                        if i % 7 == 6 {
                            f64::NAN
                        } else {
                            i as f64 + 0.25
                        }
                    }),
                )
                .bools("bool", (0..loaded).map(|i| i % 2 == 0));
            let data = if start > 0 {
                data.texts("missing", ["", "line\r\nnext\t\"field\""])
            } else {
                data
            };
            DataTableProps {
                columns: Vec::from(columns).into(),
                data: data.into(),
                row_count: Some(total).into(),
                data_start: start.into(),
                ..Default::default()
            }
        });
    }
    for width in [1_000, 10_000, 100_000] {
        run(move || {
            let columns: Vec<_> = (0..width)
                .map(|i| DataTableColumn {
                    key: format!("c{i}").into(),
                    ..Default::default()
                })
                .collect();
            let row = (0..width)
                .map(|i| Cell::Text(format!("v{i}").into()))
                .collect();
            DataTableProps {
                columns: columns.into(),
                data: DataTableRows::from_arrays(vec![row]).into(),
                ..Default::default()
            }
        });
    }
}
