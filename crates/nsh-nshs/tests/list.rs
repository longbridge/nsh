//! `<List>` (`runtime/list.ts`): rows exist only in the cells the core asks
//! for, which follow their rows wherever they go.

mod common;

use common::Tree;
use nsh_core::{
    CellSlot, Command, EventKind, EventPayload, NodeId, Op, PayloadValue, Prop, list_diff::DiffRun,
    selection::ListItemKey,
};

struct Run {
    app: nsh_nshs::App,
    tree: Tree,
}

impl Run {
    fn start() -> (Run, Vec<Op>) {
        let _ = env_logger::builder().is_test(true).try_init();
        let path =
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/list.tsx").replace('\\', "/");
        let source = std::fs::read_to_string(&path).unwrap();
        let app = nsh_nshs::App::start(&path, &source).unwrap_or_else(|e| panic!("{e}"));
        let mut run = Run {
            app,
            tree: Tree::default(),
        };
        let ops = run.ops();
        (run, ops)
    }

    fn ops(&mut self) -> Vec<Op> {
        let mut ops = Vec::new();
        self.app.take_ops(&mut ops);
        let out = ops.iter().map(clone).collect();
        ops.into_iter().for_each(|op| self.tree.apply(op));
        out
    }

    fn press(&mut self, name: &str) -> Vec<Op> {
        let id = self.tree.ids[name];
        self.app
            .dispatch_event(id, EventKind::Press, &EventPayload::None);
        self.ops()
    }

    fn bind(&mut self, list: NodeId, binds: &[(u32, u32)]) {
        self.app.bind_list(list, binds);
        self.ops();
    }

    /// The cells of `list` in slot order: the row the core shows in each, and
    /// what it says.
    fn cells(&self, list: NodeId) -> Vec<(u32, u32, String)> {
        let mut cells: Vec<_> = self.tree.children[&list]
            .iter()
            .filter_map(|id| match self.tree.slots[id] {
                CellSlot::Item(slot) => Some((slot, self.tree.rows[id], self.tree.said(*id))),
                _ => None,
            })
            .collect();
        cells.sort();
        cells
    }

    fn slot(&self, list: NodeId, slot: CellSlot) -> Option<String> {
        let id = self.tree.children[&list]
            .iter()
            .find(|id| self.tree.slots[id] == slot)?;
        Some(self.tree.said(*id))
    }
}

/// The ops the test looks at (an op is not `Clone`).
fn clone(op: &Op) -> Op {
    match op {
        Op::SetProp { id, prop } => Op::SetProp {
            id: *id,
            prop: prop.clone(),
        },
        Op::Command { id, command } => Op::Command {
            id: *id,
            command: command.clone(),
        },
        Op::Insert {
            parent,
            child,
            before,
        } => Op::Insert {
            parent: *parent,
            child: *child,
            before: *before,
        },
        _ => Op::Release { id: 0 },
    }
}

fn runs(ops: &[Op]) -> Vec<DiffRun> {
    let mut diffs = ops.iter().filter_map(|op| match op {
        Op::SetProp {
            prop: Prop::ListDiff(diff),
            ..
        } => Some(diff.runs().to_vec()),
        _ => None,
    });
    let runs = diffs.next().unwrap_or_default();
    assert!(diffs.next().is_none(), "one diff");
    runs
}

fn count(ops: &[Op]) -> Option<u32> {
    ops.iter().find_map(|op| match op {
        Op::SetProp {
            prop: Prop::Count(n),
            ..
        } => Some(*n),
        _ => None,
    })
}

#[test]
fn cells_follow_their_rows() {
    let (mut run, first) = Run::start();
    let items = run.tree.ids["items"];
    assert!(run.cells(items).is_empty(), "no rows of its own accord");
    assert_eq!(count(&first), Some(100));
    assert_eq!(
        run.slot(items, CellSlot::Header).as_deref(),
        Some("header 100")
    );
    assert_eq!(run.slot(items, CellSlot::Footer).as_deref(), Some("many"));
    assert_eq!(run.slot(items, CellSlot::Empty), None);
    assert!(first.iter().any(|op| matches!(
        op,
        Op::Command { id, command: Command::ScrollToIndex { index: 3, .. } } if *id == items
    )));
    assert!(first.iter().any(|op| matches!(
        op,
        Op::SetProp { id, prop: Prop::EstimatedItemSize(n) } if *id == items && n.0 == 20.0
    )));

    run.bind(items, &[(0, 3), (1, 4), (2, 5)]);
    let said = |cells: Vec<(u32, u32, String)>| -> Vec<String> {
        cells.into_iter().map(|c| c.2).collect()
    };
    assert_eq!(
        said(run.cells(items)),
        ["3: item 3", "4: item 4", "5: item 5"]
    );
    // A cell given another row says its text: no new nodes.
    let nodes = run.tree.alive.len();
    run.bind(items, &[(0, 6)]);
    assert_eq!(run.cells(items)[0], (0, 6, "6: item 6".into()));
    assert_eq!(run.tree.alive.len(), nodes);

    // A row moved to the top takes its cell along.
    let ops = run.press("moveUp");
    assert_eq!(
        runs(&ops),
        [
            DiffRun::Moved { from: 5, len: 1 },
            DiffRun::Kept { from: 0, len: 5 },
            DiffRun::Kept { from: 6, len: 94 },
        ]
    );
    assert_eq!(
        said(run.cells(items)),
        ["6: item 6", "5: item 4", "0: item 5"]
    );
    // Rows made again with the same keys are the same rows.
    let ops = run.press("rebuild");
    assert_eq!(runs(&ops), []);
    assert_eq!(
        said(run.cells(items)),
        ["6: item 6!", "5: item 4!", "0: item 5!"]
    );
    // The first goes: its cell shows the row now there, and the others move.
    let ops = run.press("dropFirst");
    assert_eq!(count(&ops), Some(99));
    assert_eq!(
        said(run.cells(items)),
        ["5: item 6!", "4: item 4!", "0: item 0!"]
    );
    assert_eq!(
        run.slot(items, CellSlot::Header).as_deref(),
        Some("header 99")
    );

    // What rows are called.
    assert_eq!(
        run.app.list_item_key(items, 4),
        ListItemKey::Named("4".into())
    );
    assert_eq!(run.app.list_item_key(items, 1000), ListItemKey::Failed);
    assert_eq!(run.app.list_item_key(1, 0), ListItemKey::NotMine);

    run.press("clear");
    assert_eq!(run.slot(items, CellSlot::Empty).as_deref(), Some("nothing"));
    assert_eq!(run.slot(items, CellSlot::Footer).as_deref(), Some(""));
    // The core asks for rows gone meanwhile: no cell is made.
    run.bind(items, &[(7, 50)]);
    assert!(run.cells(items).iter().all(|c| c.0 != 7));
    run.press("fill");
    assert_eq!(run.slot(items, CellSlot::Empty), None);
    run.bind(items, &[(0, 0), (1, 1), (2, 2)]);
    assert_eq!(
        said(run.cells(items)),
        ["0: item 200", "1: item 201", "2: item 202"]
    );
    // A separator between rows, not after the last one.
    let separators: Vec<usize> = run.tree.children[&items]
        .iter()
        .filter(|id| matches!(run.tree.slots[id], CellSlot::Item(_)))
        .map(|id| run.tree.children[id].len())
        .collect();
    assert_eq!(separators.iter().sum::<usize>(), 5, "{separators:?}");

    let ops = run.press("jump");
    assert!(ops.iter().any(|op| matches!(
        op,
        Op::Command {
            command: Command::ScrollToIndex { index: 40, .. },
            ..
        }
    )));
}

#[test]
fn reports_what_shows_and_reads_only_that() {
    let (mut run, _) = Run::start();
    let items = run.tree.ids["items"];
    let lines = after(&run.tree, items);
    let view = |first: f64, last: f64| {
        EventPayload::Map(vec![
            ("first", PayloadValue::Number(first)),
            ("last", PayloadValue::Number(last)),
        ])
    };
    let on = EventKind::ViewableItemsChange;
    run.app.dispatch_event(items, on, &view(0.0, 2.0));
    run.app.dispatch_event(items, on, &view(0.0, 2.0));
    run.app.dispatch_event(items, on, &view(2.0, 3.0));
    // A million rows: only those asked for are read.
    run.bind(lines, &[(0, 0), (1, 999_999)]);
    assert_eq!(run.cells(lines)[1].2, "line 999999");
    run.press("report");
    let said = run.tree.said(run.tree.ids["note"]);
    assert_eq!(
        said,
        "rendered 0; reads 2; view 0,1,2 changed +0,+1,+2; view 2,3 changed +3,-0,-1"
    );
    // The snapshot tells what changed.
    let ops = run.press("grow");
    assert_eq!(
        runs(&ops),
        [
            DiffRun::Kept {
                from: 0,
                len: 1_000_000
            },
            DiffRun::Inserted { len: 10 },
        ]
    );
    run.press("report");
    let said = run.tree.said(run.tree.ids["note"]);
    assert_eq!(said, "rendered 0; reads 2");
}

/// The view after `id` in its parent.
fn after(tree: &Tree, id: NodeId) -> NodeId {
    let siblings = &tree.children[&tree.parent[&id]];
    siblings[siblings.iter().position(|&c| c == id).unwrap() + 1]
}
