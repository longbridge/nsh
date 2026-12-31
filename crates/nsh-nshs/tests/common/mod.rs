//! The nodes an app's ops make, for tests.
#![allow(dead_code, reason = "each test uses its part")]

use std::collections::{HashMap, HashSet};

use nsh_core::{CellSlot, EventKind, NodeId, Op, Prop};

/// The nodes as the ops make them.
#[derive(Default)]
pub(crate) struct Tree {
    pub(crate) children: HashMap<NodeId, Vec<NodeId>>,
    pub(crate) parent: HashMap<NodeId, NodeId>,
    pub(crate) text: HashMap<NodeId, String>,
    pub(crate) alive: HashSet<NodeId>,
    pub(crate) pressable: Vec<NodeId>,
    /// The views' `testID`s.
    pub(crate) ids: HashMap<String, NodeId>,
    /// The lists' cells: what each is for, and the row it shows.
    pub(crate) slots: HashMap<NodeId, CellSlot>,
    pub(crate) rows: HashMap<NodeId, u32>,
}

impl Tree {
    pub(crate) fn apply(&mut self, op: Op) {
        self.follow(&op);
    }

    pub(crate) fn follow(&mut self, op: &Op) {
        match *op {
            Op::CreateTemplate { id, ref template } => {
                assert!(template.for_each_op(id, |op| self.apply(op)));
            }
            Op::Create { id, .. } => assert!(self.alive.insert(id)),
            Op::CreateText { id, ref text } => {
                assert!(self.alive.insert(id));
                self.text.insert(id, text.clone());
            }
            Op::SetText { id, ref text } => {
                assert!(self.alive.contains(&id));
                self.text.insert(id, text.clone());
            }
            Op::SetProp { id, ref prop } => {
                assert!(id == 1 || self.alive.contains(&id));
                match prop {
                    Prop::TestId(Some(name)) => drop(self.ids.insert(name.to_string(), id)),
                    Prop::Slot(slot) => drop(self.slots.insert(id, *slot)),
                    Prop::CellIndex(row) => drop(self.rows.insert(id, *row)),
                    _ => {}
                }
            }
            Op::SetStyle { id, .. } => {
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

    pub(crate) fn words(&self, id: NodeId, out: &mut Vec<String>) {
        out.extend(self.text.get(&id).cloned());
        for &child in self.children.get(&id).into_iter().flatten() {
            self.words(child, out);
        }
    }

    /// The nodes in the tree under `id`.
    pub(crate) fn count(&self, id: NodeId) -> usize {
        let children = self.children.get(&id).into_iter().flatten();
        children.map(|&c| 1 + self.count(c)).sum()
    }

    /// The text under `id`.
    pub(crate) fn said(&self, id: NodeId) -> String {
        let mut words = Vec::new();
        self.words(id, &mut words);
        words.concat()
    }
}

/// The ops `app` has made, with those templates stand for in their place.
pub(crate) fn take(app: &mut nsh_nshs::App) -> Vec<Op> {
    let mut sent = Vec::new();
    app.take_ops(&mut sent);
    let mut ops = Vec::new();
    for op in sent {
        match op {
            Op::CreateTemplate { id, template } => {
                assert!(template.for_each_op(id, |op| ops.push(op)));
            }
            op => ops.push(op),
        }
    }
    ops
}

/// Event `name` of a Rust component, without data.
struct ComponentEvent(&'static str);

impl nsh_core::element::EventToJs for ComponentEvent {
    fn name(&self) -> &'static str {
        self.0
    }

    fn data_js<'a>(
        &self,
        host: &'a dyn nsh_core::element::JsHost,
    ) -> Result<nsh_core::element::JsOwned<'a>, nsh_core::element::PropError> {
        Ok(nsh_core::element::JsOwned::new(host, host.undefined()))
    }
}

/// Component `host` sends event `name`.
pub(crate) fn component_event(app: &mut nsh_nshs::App, host: NodeId, name: &'static str) {
    app.deliver(nsh_core::element::JsEvent::Component {
        host,
        event: Box::new(ComponentEvent(name)),
    });
}

/// A running app and the tree its ops made.
pub(crate) struct Ui {
    pub(crate) app: nsh_nshs::App,
    pub(crate) tree: Tree,
    /// The ops of the last [`Ui::drain`].
    pub(crate) ops: Vec<Op>,
    /// What the app threw and did not catch.
    pub(crate) errors: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
}

impl Ui {
    /// The app `tests/fixtures/<fixture>`, rendered.
    pub(crate) fn start(fixture: &str) -> Self {
        Self::start_with(fixture, nsh_nshs::Options::default())
    }

    pub(crate) fn start_with(fixture: &str, options: nsh_nshs::Options<'_>) -> Self {
        let path =
            format!("{}/tests/fixtures/{fixture}", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let source = std::fs::read_to_string(&path).unwrap();
        Self::with(options, |options| {
            nsh_nshs::App::start_options(&path, &source, options)
        })
    }

    /// The app `start` starts, with `options` telling its errors.
    pub(crate) fn with(
        options: nsh_nshs::Options<'_>,
        start: impl FnOnce(nsh_nshs::Options<'_>) -> Result<nsh_nshs::App, nsh_nshs::Error>,
    ) -> Self {
        let _ = env_logger::builder().is_test(true).try_init();
        let errors: std::rc::Rc<std::cell::RefCell<Vec<String>>> = Default::default();
        let heard = errors.clone();
        let options = nsh_nshs::Options {
            on_error: Some(std::rc::Rc::new(move |e| {
                heard.borrow_mut().push(e.to_owned());
            })),
            ..options
        };
        let app = start(options).unwrap_or_else(|e| panic!("{e}"));
        let mut ui = Self {
            app,
            tree: Tree::default(),
            ops: Vec::new(),
            errors,
        };
        ui.drain();
        ui
    }

    /// Applies the ops queued.
    pub(crate) fn drain(&mut self) {
        self.ops.clear();
        self.app.take_ops(&mut self.ops);
        for op in &self.ops {
            self.tree.follow(op);
        }
    }

    /// The texts shown, in order.
    pub(crate) fn texts(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.tree.words(1, &mut out);
        out
    }

    /// The node of the shown text `text`.
    pub(crate) fn text_node(&self, text: &str) -> NodeId {
        fn find(tree: &Tree, id: NodeId, text: &str) -> Option<NodeId> {
            if tree.text.get(&id).is_some_and(|t| t == text) {
                return Some(id);
            }
            tree.children
                .get(&id)?
                .iter()
                .find_map(|&c| find(tree, c, text))
        }
        find(&self.tree, 1, text).unwrap_or_else(|| panic!("no {text:?} in {:?}", self.texts()))
    }

    /// Sends the pressable element around the shown text `text` a press.
    pub(crate) fn press(&mut self, text: &str) {
        let mut at = self.text_node(text);
        while !self.tree.pressable.contains(&at) {
            at = self.tree.parent[&at];
        }
        self.app
            .dispatch_event(at, EventKind::Press, &nsh_core::EventPayload::None);
        self.drain();
    }
}
