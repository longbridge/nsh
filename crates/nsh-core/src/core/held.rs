//! A change of a list's data lays out the rows that show in its commit,
//! and the rows out of sight in the next display frame.
//!
//! The runtime's lists keep about a viewport of rows rendered on each side
//! of the viewport. New ones bind over later frames
//! ([`Core::take_paced_list_binds`]), but a change of the items (a filter,
//! a sort, new objects for the same keys) writes into every cell at once,
//! and laying out the ones nobody sees took about half of the core's part
//! of the frame of the tap (T-H0234). Each cell is a layout root of its
//! own, so theirs waits: the cell stays dirty in the layout tree and is
//! hidden, as a cell whose bind waits is ([`super::list::Slot::ready`]).
//! JS ran for it already, so what it shows next is consistent with the
//! rest of the app.
//!
//! A held cell that comes into sight is laid out in the commit that brings
//! it there, in another round (`ListState::held_shows`): a scroll, a scroll
//! command, rows above it that turned out shorter than estimated. The
//! others are laid out in the next display frame's turn, nearest the
//! viewport first, within `pace.rs`'s time. One turn takes them all when it
//! can: each further commit has a cost of its own (T-15732).
//!
//! Nothing waits when a command comes with the change that may need the row
//! now (a measurement, a reveal, a focus, which a hidden view does not
//! take: any but a scroll), when the rows move under a layout animation or
//! are on a terminal's grid, nor under a test driver, whose steps reach every row
//! ([`Core::set_content_culling`]).

use super::{Command, Core, Key, NO_KEY, pace};
use crate::{text::TextEngine, time::Instant};

/// Changed cells out of sight before their layouts wait: a row or two that
/// changed on its own costs less than hiding and showing it again.
const HOLD_AFTER: usize = 4;

/// The list cells whose layout waits, and the turn's share of it.
#[derive(Debug, Default)]
pub(super) struct Held {
    /// The lists with such cells (bound to an item or free).
    lists: Vec<Key>,
    /// One came into sight in this round: another round lays it out.
    pub(super) shown: bool,
    /// The next commit sends every view again ([`Core::remount`]): none
    /// waits.
    pub(super) remounts: bool,
    /// This turn lays out those that waited when it began.
    due: bool,
    /// When the turn began laying them out.
    started: Option<Instant>,
}

impl Held {
    /// Nothing that waits is laid out before the next display frame's turn.
    pub(super) fn wait(&mut self) {
        self.due = false;
    }

    /// Whether the turn lays out one more that waited. The first always:
    /// each turn gets on.
    pub(super) fn take(&mut self) -> bool {
        if !self.due {
            return false;
        }
        match self.started {
            None => self.started = Some(Instant::now()),
            Some(started) => self.due = pace::UNTIMED || started.elapsed() < pace::PACE_TIME,
        }
        self.due
    }
}

impl<M: TextEngine> Core<M> {
    /// Whether cells bound to an item wait for their layout.
    pub(super) fn has_held_layouts(&self) -> bool {
        self.held.lists.iter().any(|&key| {
            (self.nodes.get(key as usize))
                .and_then(|n| n.list.as_ref())
                .is_some_and(|list| list.has_held())
        })
    }

    /// The start of a turn: what waits is laid out in it.
    pub(super) fn reset_held(&mut self) {
        let nodes = &self.nodes;
        self.held.lists.retain(|&key| {
            (nodes.get(key as usize))
                .and_then(|n| n.list.as_ref())
                .is_some_and(|list| list.slots.iter().any(|s| s.held))
        });
        self.held.started = None;
        self.held.due = self.has_held_layouts();
    }

    /// Whether the layout of changed cells out of sight may wait.
    fn may_hold(&self) -> bool {
        !self.held.remounts
            && self.culls_content
            && self.layout.grid().is_none()
            && !self.list_motion.active()
            && self.scoped_layout.is_empty()
            && self.measure_cache.resizing.is_none()
            && self.components.measures.is_empty()
            && (self.commands.iter()).all(|(_, c)| {
                matches!(
                    c,
                    Command::ScrollTo { .. }
                        | Command::ScrollToIndex { .. }
                        | Command::ScrollToEnd { .. }
                )
            })
    }

    /// Before a round's layout: asks for one when cells that waited are to
    /// be laid out in it.
    pub(super) fn release_held(&mut self) {
        if !self.held.lists.is_empty()
            && (self.held.due || !self.may_hold())
            && self.has_held_layouts()
        {
            self.needs_layout = true;
        }
    }

    /// The changed cells of list `key` whose layout may wait, nearest the
    /// viewport first, each with whether it waited already for an item it
    /// is bound to.
    pub(super) fn cells_to_hold(&self, key: Key) -> Vec<(Key, bool)> {
        if !self.may_hold() {
            return Vec::new();
        }
        let list = self.nodes[key as usize].list.as_ref().expect("list");
        let dirty = |cell: Key| {
            (self.nodes.get(cell as usize))
                .and_then(|n| n.layout)
                .is_some_and(|layout| self.layout.dirty(layout))
        };
        let changed = list.slots.iter().filter(|s| dirty(s.cell)).count();
        let holding = self.held.lists.contains(&key);
        if changed == 0 || (!holding && changed < HOLD_AFTER) {
            return Vec::new();
        }
        let cells: Vec<_> = (list.out_of_sight().into_iter())
            .map(|slot| &list.slots[slot as usize])
            .filter(|s| dirty(s.cell))
            .map(|s| (s.cell, s.waits_for_layout()))
            .collect();
        if !holding && cells.len() < HOLD_AFTER {
            return Vec::new();
        }
        cells
    }

    /// Cells `held` of list `key`, and no others of it, wait for their
    /// layout.
    pub(super) fn set_held(&mut self, key: Key, held: &[Key]) {
        let known = self.held.lists.contains(&key);
        if held.is_empty() && !known {
            return;
        }
        let list = self.nodes[key as usize].list.as_mut().expect("list");
        for s in &mut list.slots {
            s.held = held.contains(&s.cell);
        }
        if held.is_empty() {
            self.held.lists.retain(|&k| k != key);
        } else if !known {
            self.held.lists.push(key);
        }
    }

    /// Whether `key` is in a cell whose layout waits.
    pub(super) fn in_held_cell(&self, mut key: Key) -> bool {
        if self.held.lists.is_empty() {
            return false;
        }
        while key != NO_KEY {
            let node = &self.nodes[key as usize];
            if self.held.lists.contains(&node.parent)
                && let Some(list) =
                    (self.nodes.get(node.parent as usize)).and_then(|parent| parent.list.as_ref())
                && list.slots.iter().any(|s| s.held && s.cell == key)
            {
                return true;
            }
            key = node.parent;
        }
        false
    }
}
