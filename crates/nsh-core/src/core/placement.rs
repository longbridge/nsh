//! The nodes that lead to what the placement watches follow
//! ([`Positional::PLACEMENT`](super::Positional)): each lists its marked
//! children, so the way down from what moved reads no other child.

use rustc_hash::FxHashMap;

use super::{Key, NO_KEY};

/// A marked node's place among its parent's marked children, and the first
/// of its own.
#[derive(Clone, Copy)]
pub(super) struct Mark {
    pub(super) first: Key,
    pub(super) next: Key,
    before: Key,
}

impl Default for Mark {
    fn default() -> Self {
        Self {
            first: NO_KEY,
            next: NO_KEY,
            before: NO_KEY,
        }
    }
}

/// The marked children of the marked nodes: each marked node has an entry.
/// One with a parent is in that parent's list, and the parent is marked.
#[derive(Default)]
pub(super) struct PlacementMarks(FxHashMap<Key, Mark>);

impl PlacementMarks {
    pub(super) fn get(&self, key: Key) -> Mark {
        self.0.get(&key).copied().unwrap_or_default()
    }

    /// Adds `key`, in no list, with `first` as its only marked child, itself
    /// in no list so far.
    pub(super) fn add(&mut self, key: Key, first: Key) {
        let mark = Mark {
            first,
            ..Mark::default()
        };
        self.0.insert(key, mark);
    }

    /// Forgets where `key` was, in case its parent went with its list.
    pub(super) fn leave(&mut self, key: Key) {
        if let Some(mark) = self.0.get_mut(&key) {
            (mark.before, mark.next) = (NO_KEY, NO_KEY);
        }
    }

    /// Puts `child`, in no list, in that of `parent`.
    pub(super) fn link(&mut self, parent: Key, child: Key) {
        let Some(mark) = self.0.get_mut(&parent) else {
            return;
        };
        let next = std::mem::replace(&mut mark.first, child);
        if let Some(mark) = self.0.get_mut(&child) {
            (mark.before, mark.next) = (NO_KEY, next);
        }
        if next != NO_KEY
            && let Some(next) = self.0.get_mut(&next)
        {
            next.before = child;
        }
    }

    /// Takes `child` out of the list of `parent`, which it is in.
    pub(super) fn unlink(&mut self, parent: Key, child: Key) {
        let Some(mark) = self.0.get_mut(&child) else {
            return;
        };
        let (before, next) = (mark.before, mark.next);
        (mark.before, mark.next) = (NO_KEY, NO_KEY);
        if before == NO_KEY {
            if let Some(parent) = self.0.get_mut(&parent) {
                parent.first = next;
            }
        } else if let Some(before) = self.0.get_mut(&before) {
            before.next = next;
        }
        if next != NO_KEY
            && let Some(next) = self.0.get_mut(&next)
        {
            next.before = before;
        }
    }

    /// Forgets `key`, in no list. Its children, if any, are in none after.
    pub(super) fn remove(&mut self, key: Key) {
        self.0.remove(&key);
    }
}
