//! A list's rows under a layout animation (`LayoutAnimation.configureNext`
//! before its items change), as UIKit's batch updates and React Native's
//! lists animate them: the rows already shown slide to their new places and
//! a row that comes in appears in its own.
//!
//! Two things in the list's commit would otherwise defeat that. The core
//! scrolls the list to keep what shows in place (`ScrollBy`: an inverted
//! list keeping its distance from the end as a row arrives at the bottom, a
//! list keeping its visible rows as rows arrive above them), and the
//! platforms apply a scroll at once: the rows, whose frames in the content
//! need not change, jump with it. And cells are recycled: the one a new row
//! takes had its frame at another row's place, which the platforms would
//! animate it from.
//!
//! So, while a turn's layout animation moves frames, each list's commit
//! leads a run of frames that apply at once (an empty layout animation, as
//! `layout_scope.rs` scopes them): the rows that stay at where they showed
//! when the turn began, moved by what the core scrolled the list since, so
//! the scroll leaves them where they were on screen; and the cells placed
//! for another row (or for the first time) at their new place, with their
//! content. After the scroll, the turn's animation leads the rows' new
//! frames, which they slide to. The platforms know nothing of it: they
//! animate each frame with the layout animation before it, from where the
//! view shows. A turn is the engine's (`Core::begin_mount_turn`), whose
//! commits reach the platform as one batch.
//!
//! What such a cell showed before was never at its new place: what is taken
//! out of it goes at once too, rather than fade out there under the
//! animation's `delete`.
//!
//! A list virtualized against a view around it (`parent_viewport.rs`) leaves
//! the scrolling to that view, and leads the cells placed for another row
//! only. A layout animation scoped to a node (`layout_scope.rs`) skips those
//! cells too: they are where their row is, not coming from another's place.

use rustc_hash::{FxHashMap, FxHashSet};

use super::{Core, Key, NO_KEY};
use crate::{
    LayoutAnimation, MountItem, NodeId,
    geometry::{Bounds, Points},
    ops::CellSlot,
    text::TextEngine,
};

/// What this turn's layout animation needs to know about lists.
#[derive(Default)]
pub(super) struct ListMotion {
    /// The turn's layout animation, while it moves frames or fades out what
    /// goes.
    layout: Option<LayoutAnimation>,
    /// Where each cell was when the turn began (when its list was first
    /// updated in it).
    start: FxHashMap<Key, Bounds<Points>>,
    /// How far the core scrolled each list in the turn, along its axis.
    scrolled: FxHashMap<Key, f32>,
    /// The cells placed for another row in the turn: they stay put.
    appeared: FxHashSet<Key>,
    /// The views taken out of a cell in the commit, each with that cell.
    taken_out: Vec<(NodeId, Key)>,
    /// The parent the last view was taken out of in the commit, and the view
    /// around that parent, each with the cell it shows in: until another
    /// view, maybe one around them, changes its place.
    pub(super) taken_from: Option<[(Key, Option<Key>); 2]>,
}

impl ListMotion {
    /// Whether the turn has a layout animation that lists' rows take part in.
    pub(super) fn active(&self) -> bool {
        self.layout.is_some()
    }

    /// A list placed `placed`: the cells that show another row than they
    /// did stay put for the rest of the turn.
    pub(super) fn appear(&mut self, placed: &Placed) {
        self.appeared.extend(placed.new.iter().copied());
    }

    /// The cells placed for another row in the turn.
    pub(super) fn appeared(&self) -> &FxHashSet<Key> {
        &self.appeared
    }
}

/// A list's cells placed in this round ([`Core::move_list_cells`]).
#[derive(Default)]
pub(super) struct Placed {
    /// Cells that show the row they showed: they slide.
    pub(super) kept: Vec<Key>,
    /// Cells placed for another row, or for the first time: they appear.
    pub(super) new: Vec<Key>,
}

impl<M: TextEngine> Core<M> {
    /// A turn of commits begins: what lists noted of the last one is done.
    pub(super) fn reset_list_motion(&mut self) {
        let motion = &mut self.list_motion;
        motion.layout = None;
        motion.start.clear();
        motion.scrolled.clear();
        motion.appeared.clear();
        motion.taken_out.clear();
        motion.taken_from = None;
    }

    /// The commit animates its layout with `animation`.
    pub(super) fn note_list_motion(&mut self, animation: LayoutAnimation) {
        self.list_motion.layout =
            (animation.update.is_some() || animation.delete.is_some()).then_some(animation);
    }

    /// View `key` is about to leave its parent: noted when it fades out and is
    /// in a list's cell, which the commit may give to another row.
    pub(super) fn note_taken_out(&mut self, key: Key) {
        let fades = |a: &Option<LayoutAnimation>| a.as_ref().is_some_and(|a| a.delete.is_some());
        let node = &self.nodes[key as usize];
        let (id, parent) = (node.id, node.parent);
        if !(fades(&self.layout_animation) || fades(&self.list_motion.layout))
            || !node.created
            || node.shows_apart()
        {
            self.list_motion.taken_from = None;
            return;
        }
        // Views that go together share their parent, or the view around it.
        let cell = match self.list_motion.taken_from {
            Some([(from, cell), _]) if from == parent => cell,
            last => {
                let node = &self.nodes[parent as usize];
                let around = match last {
                    Some([_, around]) if around.0 == node.parent => around,
                    _ => (node.parent, self.row_cell(node.parent)),
                };
                let cell = if matches!(node.slot, Some(CellSlot::Item(_))) {
                    Some(parent)
                } else if node.shows_apart() {
                    None
                } else {
                    around.1
                };
                self.list_motion.taken_from = Some([(parent, cell), around]);
                cell
            }
        };
        if let Some(cell) = cell {
            self.list_motion.taken_out.push((id, cell));
        }
    }

    /// What was taken out of cells that show another row elsewhere goes at
    /// once, not with the turn's layout animation. Those that go one after
    /// another share the animations around them, so that the platforms can
    /// take them out together (`detach_batch.rs`).
    pub(super) fn drop_left_rows(&mut self) {
        self.list_motion.taken_from = None;
        if self.list_motion.taken_out.is_empty() {
            return;
        }
        let mut left = std::mem::take(&mut self.list_motion.taken_out);
        if let Some(animation) = self.list_motion.layout.filter(|a| a.delete.is_some()) {
            let mut last = (NO_KEY, false);
            left.retain(|&(_, cell)| {
                if last.0 != cell {
                    last = (cell, self.left_its_place(cell));
                }
                last.1
            });
            if !left.is_empty() {
                left.sort_unstable();
                self.take_out_at_once(&mut left, animation);
            }
        }
        left.clear();
        self.list_motion.taken_out = left;
    }

    /// Takes the views `left` (sorted) out at once, and leaves the rest of
    /// the commit to the layout animations it has, `current` first.
    fn take_out_at_once(&mut self, left: &mut [(NodeId, Key)], mut current: LayoutAnimation) {
        let mut at_once = false;
        // Where a layout animation goes, and which.
        let mut switches = Vec::new();
        for (at, item) in self.mount.iter().enumerate() {
            let out = match item {
                MountItem::Remove { id } | MountItem::Delete { id } => {
                    left.binary_search_by_key(id, |&(id, _)| id).ok()
                }
                _ => None,
            };
            if let MountItem::LayoutAnimation(animation) = item {
                current = *animation;
                at_once = false;
            } else if let Some(out) = out {
                // Once it is out, deleting it animates nothing.
                let out = std::mem::replace(&mut left[out].1, NO_KEY) == NO_KEY;
                if !out && !at_once && current.delete.is_some() {
                    at_once = true;
                    switches.push((at, LayoutAnimation::default()));
                }
            } else if std::mem::take(&mut at_once) {
                switches.push((at, current));
            }
        }
        if at_once {
            switches.push((self.mount.len(), current));
        }
        // In one pass from the back: a list can take out many rows in one
        // turn, each apart from the next.
        let mut from = self.mount.len();
        let mut to = from + switches.len();
        self.mount
            .resize(to, MountItem::LayoutAnimation(LayoutAnimation::default()));
        for (at, animation) in switches.into_iter().rev() {
            while from > at {
                from -= 1;
                to -= 1;
                self.mount.swap(from, to);
            }
            to -= 1;
            self.mount[to] = MountItem::LayoutAnimation(animation);
        }
    }

    /// The cell of a list's row that `key` is, or shows in.
    fn row_cell(&self, mut key: Key) -> Option<Key> {
        while let Some(node) = self.nodes.get(key as usize) {
            if matches!(node.slot, Some(CellSlot::Item(_))) {
                return Some(key);
            }
            if node.shows_apart() {
                return None;
            }
            key = node.parent;
        }
        None
    }

    /// Whether the turn took `cell`, or a cell around it, from where it was:
    /// for another row, or out of sight.
    fn left_its_place(&self, mut cell: Key) -> bool {
        loop {
            let Some(node) = self.nodes.get(cell as usize) else {
                return false;
            };
            let motion = &self.list_motion;
            if motion.appeared.contains(&cell)
                && (motion.start.get(&cell)).is_none_or(|start| start.origin != node.frame.origin)
            {
                return true;
            }
            if let Some(CellSlot::Item(slot)) = node.slot
                && let Some(list) =
                    (self.nodes.get(node.parent as usize)).and_then(|p| p.list.as_ref())
                && (list.slots.get(slot as usize)).is_some_and(|s| s.ready().is_none())
            {
                return true;
            }
            match self.row_cell(node.parent) {
                Some(around) => cell = around,
                None => return false,
            }
        }
    }

    /// Notes where `cells` are before their list places them, the first
    /// time the turn sees them.
    pub(super) fn note_cell_starts(&mut self, cells: impl IntoIterator<Item = Key>) {
        for cell in cells {
            if cell == u32::MAX {
                continue;
            }
            let frame = self.nodes[cell as usize].frame;
            self.list_motion.start.entry(cell).or_insert(frame);
        }
    }

    /// List `list` (node `id`) placed `placed` and scrolled by `scrolled`
    /// along its axis in this round: the frames that slide and the ones
    /// that apply at once, around the list's `ScrollBy`.
    pub(super) fn move_list_cells(
        &mut self,
        list: Key,
        id: NodeId,
        horizontal: bool,
        scrolled: f32,
        placed: Placed,
    ) {
        let Some(layout) = self.list_motion.layout else {
            return;
        };
        let motion = &mut self.list_motion;
        // Without an `update` every frame applies at once as it is.
        if layout.update.is_none() {
            return;
        }
        let total = {
            let s = motion.scrolled.entry(list).or_insert(0.0);
            *s += scrolled;
            *s
        };
        let (new, kept): (Vec<Key>, Vec<Key>) = placed
            .kept
            .into_iter()
            .chain(placed.new)
            .partition(|c| motion.appeared.contains(c));
        // Rows placed at another row's place show their content there too.
        let mut instant: FxHashSet<NodeId> = FxHashSet::default();
        if !new.is_empty() {
            let cells: FxHashSet<Key> = new.iter().copied().collect();
            for item in &self.mount {
                if let MountItem::Frame { id: f, .. } = *item
                    && let Ok(key) = self.key(f)
                    && self.within(key, list, &cells)
                {
                    instant.insert(f);
                }
            }
        }
        if scrolled == 0.0 && instant.is_empty() {
            return;
        }
        let sliding: FxHashSet<NodeId> = if scrolled == 0.0 {
            FxHashSet::default()
        } else {
            kept.iter().map(|&c| self.nodes[c as usize].id).collect()
        };
        let mut at_once = vec![MountItem::LayoutAnimation(LayoutAnimation::default())];
        let mut slide = vec![MountItem::LayoutAnimation(layout)];
        // The new rows' content, in its order.
        self.mount.retain(|item| match *item {
            MountItem::Frame { id, frame } if instant.contains(&id) => {
                at_once.push(MountItem::Frame { id, frame });
                false
            }
            MountItem::Frame { id, .. } => !sliding.contains(&id),
            _ => true,
        });
        if scrolled != 0.0 {
            for &cell in &kept {
                let node = &self.nodes[cell as usize];
                let to = node.frame;
                let start = self.list_motion.start.get(&cell).copied();
                let Some(mut from) = start.filter(|s| !s.size.width.0.is_nan()) else {
                    at_once.push(MountItem::Frame {
                        id: node.id,
                        frame: to,
                    });
                    continue;
                };
                if horizontal {
                    from.origin.x.0 += total;
                } else {
                    from.origin.y.0 += total;
                }
                at_once.push(MountItem::Frame {
                    id: node.id,
                    frame: from,
                });
                if from != to {
                    slide.push(MountItem::Frame {
                        id: node.id,
                        frame: to,
                    });
                }
            }
        }
        let at = self
            .mount
            .iter()
            .rposition(|m| matches!(m, MountItem::ScrollBy { id: s, .. } if *s == id))
            .filter(|_| scrolled != 0.0);
        match at {
            Some(at) => {
                self.mount.splice(at + 1..at + 1, slide);
                self.mount.splice(at..at, at_once);
            }
            None => {
                self.mount.extend(at_once);
                self.mount.extend(slide);
            }
        }
    }

    /// Whether `key` is one of `cells` of list `list`, or inside one.
    pub(super) fn within(&self, mut key: Key, list: Key, cells: &FxHashSet<Key>) -> bool {
        while key != NO_KEY && key != list {
            if cells.contains(&key) {
                return true;
            }
            key = self.nodes[key as usize].parent;
        }
        false
    }
}
