//! The node table of a surface: every live node by id, in a vector indexed
//! by [`NodeId`] (core hands out small, dense ids). A node owns its
//! [`ViewState`]; its [`NshView`] widget reads that state through a shared
//! handle and is, for now, the adapter the rest of the backend draws and
//! hit-tests with.

use std::{cell::RefCell, rc::Rc};

use nsh_core::NodeId;

use crate::view::{NshView, ViewState};

/// One live node.
pub(crate) struct Node {
    /// Its state, shared with [`Node::view`].
    // Read once the table owns drawing (stage 3 on).
    #[allow(dead_code)]
    pub(crate) state: Rc<RefCell<ViewState>>,
    /// The widget that shows it.
    pub(crate) view: NshView,
}

/// Every live node of a surface (the root included), indexed by id.
#[derive(Default)]
pub(crate) struct NodeTable {
    nodes: Vec<Option<Node>>,
    len: usize,
}

impl NodeTable {
    /// Adds (or replaces) node `id` shown by `view`.
    pub(crate) fn insert(&mut self, id: NodeId, view: NshView) -> Option<NshView> {
        let i = id as usize;
        if i >= self.nodes.len() {
            self.nodes.resize_with(i + 1, || None);
        }
        let node = Node {
            state: view.state_handle(),
            view,
        };
        let old = self.nodes[i].replace(node);
        if old.is_none() {
            self.len += 1;
        }
        old.map(|n| n.view)
    }

    /// Removes node `id`, returning its view.
    pub(crate) fn remove(&mut self, id: &NodeId) -> Option<NshView> {
        let old = self.nodes.get_mut(*id as usize)?.take();
        if old.is_some() {
            self.len -= 1;
        }
        old.map(|n| n.view)
    }

    /// Node `id`.
    pub(crate) fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id as usize)?.as_ref()
    }

    /// The view of node `id`.
    pub(crate) fn get(&self, id: &NodeId) -> Option<&NshView> {
        self.node(*id).map(|n| &n.view)
    }

    #[allow(dead_code)] // Used by tests and later stages.
    pub(crate) fn contains_key(&self, id: &NodeId) -> bool {
        self.node(*id).is_some()
    }

    #[allow(dead_code)] // Used by tests and later stages.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    #[allow(dead_code)] // Used by tests and later stages.
    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Every live node's view, in id order.
    #[allow(dead_code)] // Used by tests and later stages.
    pub(crate) fn values(&self) -> impl Iterator<Item = &NshView> {
        self.nodes.iter().flatten().map(|n| &n.view)
    }

    /// Every live node with its id, in id order.
    #[allow(dead_code)] // Used by tests and later stages.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (NodeId, &NshView)> {
        self.nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| n.as_ref().map(|n| (i as NodeId, &n.view)))
    }

    /// Removes every node, returning them.
    pub(crate) fn drain(&mut self) -> impl Iterator<Item = (NodeId, NshView)> + '_ {
        self.len = 0;
        self.nodes
            .drain(..)
            .enumerate()
            .filter_map(|(i, n)| n.map(|n| (i as NodeId, n.view)))
    }
}

impl std::ops::Index<&NodeId> for NodeTable {
    type Output = NshView;

    fn index(&self, id: &NodeId) -> &NshView {
        self.get(id).expect("no node with this id")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::ViewKind;

    #[test]
    fn insert_remove_and_iterate_by_id() {
        crate::gtk_test::run(|| {
            let mut t = NodeTable::default();
            let a = NshView::new(5, ViewKind::View);
            t.insert(5, a.clone());
            t.insert(2, NshView::new(2, ViewKind::View));
            assert_eq!(t.len(), 2);
            assert!(t.get(&5).is_some_and(|v| *v == a));
            assert!(Rc::ptr_eq(&t.node(5).unwrap().state, &a.state_handle()));
            assert_eq!(t.iter().map(|(i, _)| i).collect::<Vec<_>>(), [2, 5]);
            assert!(t.remove(&5).is_some());
            assert!(t.remove(&5).is_none());
            assert!(!t.contains_key(&5));
            assert_eq!(t.drain().count(), 1);
            assert!(t.is_empty());
        });
    }
}
