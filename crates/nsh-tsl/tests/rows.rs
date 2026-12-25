//! The rows of `<Each>` (`runtime/rt.ts`): moved with as few ops as it
//! takes, in the right order whatever changed, and freed once collected.

use std::collections::{HashMap, HashSet};

use nsh_core::{EventKind, EventPayload, NodeId, Op};

/// The nodes as the ops make them.
#[derive(Default)]
struct Tree {
    children: HashMap<NodeId, Vec<NodeId>>,
    parent: HashMap<NodeId, NodeId>,
    text: HashMap<NodeId, String>,
    alive: HashSet<NodeId>,
    pressable: Vec<NodeId>,
}

impl Tree {
    fn apply(&mut self, op: Op) {
        match op {
            Op::Create { id, .. } => assert!(self.alive.insert(id)),
            Op::CreateText { id, text } => {
                assert!(self.alive.insert(id));
                self.text.insert(id, text);
            }
            Op::SetText { id, text } => {
                assert!(self.alive.contains(&id));
                self.text.insert(id, text);
            }
            Op::SetStyle { id, .. } | Op::SetProp { id, .. } => {
                assert!(id == 1 || self.alive.contains(&id));
            }
            Op::Listen {
                id,
                event: EventKind::Press,
                enabled: true,
            } => self.pressable.push(id),
            Op::Insert {
                parent,
                child,
                before,
            } => {
                assert!(parent == 1 || self.alive.contains(&parent));
                assert!(self.alive.contains(&child));
                self.detach(child);
                let siblings = self.children.entry(parent).or_default();
                let at = before.map_or(siblings.len(), |b| {
                    siblings.iter().position(|&c| c == b).expect("a sibling")
                });
                siblings.insert(at, child);
                self.parent.insert(child, parent);
            }
            Op::Remove { parent, child } => {
                assert_eq!(self.parent.get(&child), Some(&parent));
                self.detach(child);
            }
            Op::Release { id } => {
                assert!(self.alive.remove(&id), "{id} freed twice");
                self.detach(id);
                self.text.remove(&id);
                for child in self.children.remove(&id).unwrap_or_default() {
                    self.parent.remove(&child);
                }
            }
            _ => {}
        }
    }

    fn detach(&mut self, child: NodeId) {
        if let Some(parent) = self.parent.remove(&child)
            && let Some(siblings) = self.children.get_mut(&parent)
        {
            siblings.retain(|&c| c != child);
        }
    }

    fn words(&self, id: NodeId, out: &mut Vec<String>) {
        out.extend(self.text.get(&id).cloned());
        for &child in self.children.get(&id).into_iter().flatten() {
            self.words(child, out);
        }
    }

    /// The nodes in the tree under `id`.
    fn count(&self, id: NodeId) -> usize {
        let children = self.children.get(&id).into_iter().flatten();
        children.map(|&c| 1 + self.count(c)).sum()
    }
}

#[test]
fn moved_and_freed() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rows.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_tsl::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let mut tree = Tree::default();
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops.drain(..).for_each(|op| tree.apply(op));
    let button = tree.pressable[0];
    for step in 1..=300 {
        app.dispatch_event(button, EventKind::Press, &EventPayload::None);
        app.take_ops(&mut ops);
        let moves = ops
            .iter()
            .filter(|op| matches!(op, Op::Insert { .. } | Op::Remove { .. }))
            .count();
        match step {
            1 => assert_eq!(moves, 2, "a swap: {ops:?}"),
            2 => assert_eq!(moves, 1, "the last first: {ops:?}"),
            4 => assert_eq!(moves, 9, "all removed: {ops:?}"),
            _ => {}
        }
        ops.drain(..).for_each(|op| tree.apply(op));
        let mut words = Vec::new();
        tree.words(1, &mut words);
        let from = words.iter().position(|w| w == "before").unwrap();
        let said = words[..from].concat();
        let rows = &words[from + 1..words.len() - 1];
        assert_eq!(rows.join(" "), said, "step {step}");
        assert_eq!(words.last().unwrap(), "after");
        if step % 10 == 0 {
            app.collect_garbage();
        }
    }
    app.collect_garbage();
    app.take_ops(&mut ops);
    assert!(ops.iter().any(|op| matches!(op, Op::Release { .. })));
    ops.drain(..).for_each(|op| tree.apply(op));
    // (What the last change let go may still be held until the next.)
    let (alive, shown) = (tree.alive.len(), tree.count(1));
    assert!(alive <= shown + 12, "{alive} alive, {shown} shown");
}
