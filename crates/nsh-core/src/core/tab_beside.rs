//! The stops of Tab on either side of the keyboard focus have their views.
//!
//! A platform's Tab moves among the views that exist, and its main thread
//! never waits for the core. Content culling (`cull.rs`) and pacing
//! (`pace.rs`) leave views out of sight unmade, so without this Tab would go
//! past a field further down a long form, to whatever is made after it.
//! While a view has the focus, the core makes the next and the previous stop
//! in the app's tree wherever they are, and keeps them: the one Tab reaches
//! scrolls into view, which makes what is around it, and the stops beside it
//! are made in turn. The rows of a list on either side of the focus are kept
//! the same way ([`Core::sync_kept`]).
//!
//! Only these are made, with the views around them: not what lies between.
//! A field is a stop on every platform; whether a pressable or a link is one
//! depends on the platform. So on each side the nearest stop of any kind is
//! made, and the nearest field past it.
//!
//! Each commit with a focus asks whether there is anything to do, so the
//! tree is walked only when the focus moved or what it would find changed,
//! and only while a stop may have no view or a row is not rendered.
//!
//! A view made far down a long column must not make each scroll look at all
//! the rows before it: it is noted ([`Far`]) instead of counted among those
//! culling has made there, until culling comes to it.

use super::{Core, Key, Kind, NO_KEY, cull::COLUMN_MIN, measure::Nodes};
use crate::{MountItem, NodeId, ops::EventKind, tailwind::state, text::TextEngine};

/// The most rows of an `<Each>` asked for in a row that hold no stop: a row
/// says what it holds once it is rendered, and a long `<Each>` of texts must
/// not render all of them.
const ROWS_ASKED: u8 = 4;

/// The most stops noted before they are looked at.
const NEW_MAX: usize = 64;

/// How many views of a part that is put elsewhere are asked whether one is a stop.
const PUT_MAX: u32 = 64;

/// What [`Core`] keeps to have the stops beside the focus made.
#[derive(Debug, Default)]
pub(super) struct TabBeside {
    /// Stops that came since the last look, mostly to get their views in the
    /// same commit.
    new: Vec<(Key, NodeId)>,
    /// One came and got its view. It may be nearer to the focus than those
    /// kept, which matters once culling gives a stop up.
    came: bool,
    /// The inputs that may have no view, once each at most after it grows.
    fields: Vec<(Key, NodeId)>,
    /// Another stop may have no view.
    others: bool,
    /// What was found beside the focus may have changed.
    stale: bool,
    /// The focus or [`Self::stale`] changed since the last look: what a
    /// commit asks before anything else.
    pub(super) due: bool,
    /// The focus [`Self::kept`] is beside.
    focus: Option<NodeId>,
    /// The stops beside the focus: scrolling away leaves them made, and one
    /// that goes makes way for the next. The rows asked for too.
    pub(super) kept: Vec<NodeId>,
    /// How many rows were asked for, by the view around them and whether
    /// from before them: with the focus it was for, when that is in there.
    asked: rustc_hash::FxHashMap<(NodeId, bool), (Option<NodeId>, u8)>,
    /// The views made in long columns.
    far: Vec<Far>,
}

/// A view made in `parent`, a parent of [`COLUMN_MIN`] children or more,
/// that neither its `created_end` nor its `Column` counts.
#[derive(Debug, Clone, Copy)]
struct Far {
    parent: Key,
    child: Key,
    id: NodeId,
    /// Where it is among its siblings, or was.
    at: usize,
}

impl TabBeside {
    /// Whether `child`, made, is not counted by its parent.
    #[inline]
    pub(super) fn is_far(&self, parent: Key, child: Key) -> bool {
        !self.far.is_empty() && self.find_far(parent, Some(child))
    }

    /// Whether `parent` has made children it does not count.
    #[inline]
    pub(super) fn has_far(&self, parent: Key) -> bool {
        !self.far.is_empty() && self.find_far(parent, None)
    }

    /// Whether what was found may change before it is looked for again:
    /// another focus looks for its own, and so does what is stale.
    #[inline]
    pub(super) fn watches(&self) -> bool {
        self.focus.is_some() && !self.stale
    }

    /// Whether a view that is put somewhere may change it. While all stops
    /// have views nothing is noted ([`Core::gave_up_stops`] has them looked
    /// for).
    #[inline]
    pub(super) fn misses_moves(&self, placeholders: bool) -> bool {
        self.watches() && (self.others || !self.fields.is_empty() || placeholders)
    }

    /// Whether a stop came that was not looked at, or culling gave one up.
    #[inline]
    pub(super) fn has_news(&self) -> bool {
        self.due || !self.new.is_empty()
    }

    /// The next commit with a focus looks for the stops beside it again.
    #[inline]
    pub(super) fn goes_stale(&mut self) {
        (self.stale, self.due) = (true, true);
    }

    /// Node `id` is released: another may take its key.
    #[inline]
    pub(super) fn released(&mut self, key: Key, id: NodeId) {
        if !self.far.is_empty() || self.kept.contains(&id) {
            self.forget(key, id);
        }
    }

    #[cold]
    #[inline(never)]
    fn forget(&mut self, key: Key, id: NodeId) {
        self.far.retain(|f| f.child != key && f.parent != key);
        if self.kept.contains(&id) {
            self.goes_stale();
        }
    }

    /// Mostly there is none: out of line for the loops that ask.
    #[cold]
    #[inline(never)]
    fn find_far(&self, parent: Key, child: Option<Key>) -> bool {
        (self.far.iter()).any(|f| f.parent == parent && child.is_none_or(|child| f.child == child))
    }
}

/// Whether node `id` is at `key` and has no view: a span, whose text has none.
fn is_unmade(nodes: &Nodes, (key, id): (Key, NodeId)) -> bool {
    let Some(mut node) = nodes.get(key as usize).filter(|n| n.id == id) else {
        return false;
    };
    while node.layout.is_none()
        && let Some(around) = nodes.get(node.parent as usize)
    {
        node = around;
    }
    !node.created
}

/// What a view is to Tab.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// An input: a stop on every platform.
    Field,
    /// A pressable, a link, a web view or a `focusable` view.
    Other,
}

/// What a walk from the focus to one side found.
#[derive(Default)]
struct Found {
    other: Option<Key>,
    field: Option<Key>,
    row: Option<Key>,
}

/// What a walk has left to look at.
#[derive(Clone, Copy)]
enum Left {
    /// A view and what it holds; whether a view around it is disabled.
    View(Key, bool),
    /// A view whose content was looked at.
    Itself(Key, bool),
    /// The children of a view from an index on: up, or down from before it.
    Children(Key, usize, bool),
}

impl super::Node {
    /// Whether it is pressed or `focusable`: a stop of Tab on some platform.
    /// An input or a web view is one too, but culling never gives those up.
    #[inline]
    pub(super) fn is_stop_but_input(&self) -> bool {
        self.events.contains(EventKind::Press)
            || (self.props.as_ref()).is_some_and(|p| p.focusable == Some(true))
    }
}

impl<M: TextEngine> Core<M> {
    /// Node `key` became a stop of Tab. In a call, for the long functions
    /// that apply what every node gets.
    #[inline(never)]
    pub(super) fn note_tab_stop(&mut self, key: Key) {
        let node = &self.nodes[key as usize];
        if node.created {
            self.tab_beside.came = true;
            return;
        }
        let stop = (key, node.id);
        // Once for the listener, once as the part it is in is put in the page.
        if self.tab_beside.new.iter().rev().take(8).any(|&s| s == stop) {
            return;
        }
        if node.kind != Kind::Input && self.tab_beside.others && self.focus.is_none() {
            // The next focus looks for its stops, whatever came.
            self.tab_beside.goes_stale();
            return;
        }
        if node.kind == Kind::Input {
            let fields = &mut self.tab_beside.fields;
            if fields.len() == fields.capacity() {
                fields.retain(|&field| is_unmade(&self.nodes, field));
                fields.sort_unstable();
                fields.dedup();
                // Not again for each one that comes while most of them stay.
                fields.reserve(fields.len().max(16));
            }
            fields.push(stop);
        }
        if self.tab_beside.new.len() == NEW_MAX {
            self.look_at_new_stops();
        }
        self.tab_beside.new.push(stop);
    }

    /// `key` is taken out: the focus or a stop beside it may go with it.
    /// Asked for while that matters ([`TabBeside::watches`]).
    #[inline(never)]
    pub(super) fn tab_beside_left(&mut self, key: Key) {
        let held = |id: NodeId| {
            let mut k = self.key(id).unwrap_or(NO_KEY);
            while k != NO_KEY && k != key {
                k = self.nodes[k as usize].parent;
            }
            k == key
        };
        let beside = &self.tab_beside;
        let node = &self.nodes[key as usize];
        let mut ids = beside.focus.iter().chain(&beside.kept);
        // For a link, the text it is in was kept.
        let left = node.layout.is_none()
            || if node.children.is_empty() {
                // Most views hold nothing: no way up from each stop.
                ids.any(|&id| id == node.id)
            } else {
                ids.any(|&id| held(id))
            };
        if left {
            self.tab_beside.goes_stale();
        }
    }

    /// `key` is put in `parent` (`moved`: from another place): the focus or a
    /// stop beside it may be in it, or a stop that is beside the focus now.
    /// Nobody asks again once that one is given up there. Asked for while that
    /// matters ([`TabBeside::misses_moves`]).
    #[inline(never)]
    pub(super) fn tab_beside_put(&mut self, key: Key, parent: Key, moved: bool) {
        if !moved && self.nodes[parent as usize].parent == NO_KEY && parent != self.root {
            // Of a part that is built before it is put in the page: then.
            return;
        }
        let node = &self.nodes[key as usize];
        if node.placeholder {
            // Rows that an `<Each>` adds far away do not start a walk: one
            // beside the focus is asked for by the next.
            if moved {
                self.tab_beside.goes_stale();
            }
            return;
        }
        let mut new = Vec::new();
        let left = &mut { PUT_MAX };
        // A large part is not gone through: it likely holds one. Its stops
        // came just now or while it was nowhere, unless it had a place.
        let holds = if moved {
            self.may_hold_stop::<false>(node, key, left, &mut new)
        } else {
            self.may_hold_stop::<true>(node, key, left, &mut new)
        };
        if holds {
            self.tab_beside.goes_stale();
        } else {
            for stop in new {
                self.note_tab_stop(stop);
            }
        }
    }

    /// Whether `node`, at `key`, is or holds a stop or the focus, as far as
    /// `left` more views tell. With `APART`, a stop that never had a view goes
    /// to `new` instead.
    fn may_hold_stop<const APART: bool>(
        &self,
        node: &super::Node,
        key: Key,
        left: &mut u32,
        new: &mut Vec<Key>,
    ) -> bool {
        if *left == 0
            || node.placeholder
            || node.states & (state::FOCUSED | state::FOCUS_WITHIN) != 0
        {
            return true;
        }
        if node.input.is_some() || node.kind == Kind::WebView || node.is_stop_but_input() {
            if !APART || node.created || node.culled || node.layout.is_none() {
                return true;
            }
            new.push(key);
        }
        *left -= 1;
        // One taken out just now may still be listed, or its key be gone.
        (node.children.iter()).any(|&child| {
            let Some(n) = (self.nodes.get(child as usize)).filter(|n| n.parent == key) else {
                return false;
            };
            // Most views hold nothing and are no stop: without a call.
            if n.children.is_empty()
                && self.passes_by(n)
                && n.states & (state::FOCUSED | state::FOCUS_WITHIN) == 0
                && *left > 0
            {
                *left -= 1;
                return false;
            }
            self.may_hold_stop::<APART>(n, child, left, new)
        })
    }

    /// Whether one of the stops that came since the last look has no view.
    #[inline(never)]
    fn look_at_new_stops(&mut self) -> bool {
        let beside = &mut self.tab_beside;
        let mut unmade = false;
        for stop in beside.new.drain(..) {
            if is_unmade(&self.nodes, stop) {
                unmade = true;
                beside.others |= self.nodes[stop.0 as usize].kind != Kind::Input;
            } else {
                beside.came = true;
            }
        }
        if unmade {
            beside.goes_stale();
        }
        unmade
    }

    /// Culling and pacing of a round are through: the stops that came have
    /// their views or wait, and what was given up is. Asks for one more round
    /// if a stop beside the focus is left without a view.
    #[inline(never)]
    pub(super) fn end_tab_beside(&mut self) {
        if !self.culls_content {
            return;
        }
        let unmade = self.look_at_new_stops();
        self.cull_made |= self.tab_beside.due && (unmade || !self.notes_made_beside());
    }

    /// Whether the stops beside the focus all have views and nothing is to be
    /// given up: they are kept from now on.
    fn notes_made_beside(&mut self) -> bool {
        let Some((focus, id)) = self.focus else {
            return true;
        };
        if self.tab_beside.focus != Some(id)
            || self.nodes.get(focus as usize).is_none_or(|n| n.id != id)
        {
            return false;
        }
        let Some((fields, others)) = self.may_miss_stops() else {
            return false;
        };
        let mut kept = Vec::new();
        for forward in [true, false] {
            let found = self.stops_beside(focus, forward, fields, others);
            if found.row.is_some() {
                return false;
            }
            for key in found.other.into_iter().chain(found.field) {
                let node = &self.nodes[key as usize];
                if !node.created {
                    return false;
                }
                kept.push(node.id);
            }
        }
        let beside = &mut self.tab_beside;
        if !beside.far.is_empty() && beside.kept.iter().any(|id| !kept.contains(id)) {
            return false;
        }
        beside.kept = kept;
        (beside.stale, beside.due, beside.came) = (false, false, false);
        true
    }

    /// Whether a stop is in span `key`, or in one in it.
    #[inline(never)]
    pub(super) fn span_holds_stop(&self, key: Key) -> bool {
        self.nodes[key as usize].children.iter().any(|&child| {
            self.nodes[child as usize].is_stop_but_input() || self.span_holds_stop(child)
        })
    }

    /// Culling gave up a stop, or a text with a link.
    #[inline(never)]
    pub(super) fn gave_up_stops(&mut self) {
        if self.tab_beside.others && !self.tab_beside.came {
            return;
        }
        self.tab_beside.others = true;
        self.tab_beside.came = false;
        // While all had views, nobody noted which are beside the focus, which
        // may also come back to the view that had it. One that came since the
        // last look is not noted either.
        self.tab_beside.goes_stale();
    }

    /// Makes the stops of Tab on either side of the focus. Asked for
    /// when that may have changed ([`TabBeside::due`]).
    #[inline(never)]
    pub(super) fn sync_tab_beside(&mut self) {
        let focus = self
            .focus
            .filter(|&(key, id)| self.nodes.get(key as usize).is_some_and(|n| n.id == id));
        let id = focus.map(|(_, id)| id);
        self.look_at_new_stops();
        self.tab_beside.due = false;
        if id == self.tab_beside.focus && !self.tab_beside.stale {
            return;
        }
        self.tab_beside.focus = id;
        self.tab_beside.kept.clear();
        // Everything has its view with culling off, and in a terminal.
        if let Some((key, _)) = focus
            && self.culls_content
            && self.layout.grid().is_none()
        {
            self.tab_beside.stale = false;
            self.tab_beside.came = false;
            self.make_tab_beside(key);
        }
        if !self.tab_beside.far.is_empty() {
            self.give_up_far();
        }
    }

    /// Whether inputs and other stops may be without a view, unless all have
    /// one and no row is left to render.
    fn may_miss_stops(&mut self) -> Option<(bool, bool)> {
        let fields = &mut self.tab_beside.fields;
        while let Some(&last) = fields.last()
            && !is_unmade(&self.nodes, last)
        {
            fields.pop();
        }
        let fields = !fields.is_empty();
        let others = self.tab_beside.others;
        (fields || others || !self.placeholders.is_empty()).then_some((fields, others))
    }

    #[inline(never)]
    fn make_tab_beside(&mut self, focus: Key) {
        let Some((fields, others)) = self.may_miss_stops() else {
            return;
        };
        for forward in [true, false] {
            let found = self.stops_beside(focus, forward, fields, others);
            if let Some(row) = found.row
                && self.asks_row_beside(row, forward, focus)
            {
                self.tab_beside.kept.push(self.nodes[row as usize].id);
                self.ask_row(row);
            }
            for key in found.other.into_iter().chain(found.field) {
                self.make_far(key);
                self.tab_beside.kept.push(self.nodes[key as usize].id);
            }
        }
    }

    /// Whether to ask for `row`, the first on the way from `focus` that is
    /// not rendered, to see whether it holds a stop ([`ROWS_ASKED`]). Each
    /// focus in the rows starts anew: they hold stops.
    fn asks_row_beside(&mut self, row: Key, forward: bool, focus: Key) -> bool {
        let around = self.nodes[row as usize].parent;
        let mut within = focus;
        while within != NO_KEY && within != around {
            within = self.nodes[within as usize].parent;
        }
        let from = (within == around).then(|| self.nodes[focus as usize].id);
        let id = self.nodes[around as usize].id;
        let mut asked = std::mem::take(&mut self.tab_beside.asked);
        if asked.len() == asked.capacity() {
            // Before it grows: those gone.
            asked.retain(|&(each, _), _| self.key(each).is_ok());
        }
        let (by, count) = asked.entry((id, forward)).or_default();
        if from.is_some() && *by != from {
            (*by, *count) = (from, 0);
        }
        let asks = *count < ROWS_ASKED;
        *count += u8::from(asks);
        self.tab_beside.asked = asked;
        asks
    }

    /// Makes `key`, a stop beside the focus, and the views around it that
    /// have no view, before this round lays out and sends what changed.
    fn make_far(&mut self, key: Key) {
        let mut chain = Vec::new();
        let mut k = key;
        while k != NO_KEY && !self.nodes[k as usize].created {
            // What came inside a view that waits is marked as waiting too only
            // once it is laid out. Others show elsewhere, or have no view.
            let node = &self.nodes[k as usize];
            if !node.culled && (node.layout.is_none() || node.is_overlay() || node.is_layout_root())
            {
                return;
            }
            chain.push(k);
            k = self.nodes[k as usize].parent;
        }
        let waits = chain
            .last()
            .is_some_and(|&top| self.nodes[top as usize].culled);
        if k == NO_KEY || !waits {
            return;
        }
        if let Some(input) = self.nodes[key as usize].input.as_mut() {
            // Made for Tab to go to, it does not take the focus itself.
            input.config.auto_focus = false;
        }
        // The round goes on: what is made needs none of its own.
        let cull_made = self.cull_made;
        for &child in chain.iter().rev() {
            if self.nodes[child as usize].created {
                continue;
            }
            let parent = self.nodes[child as usize].parent;
            self.flush_detached_node(parent);
            let children = &self.nodes[parent as usize].children;
            let at = (children.len() >= COLUMN_MIN)
                .then(|| super::position_from_ends(children, &child))
                .flatten();
            let Some((at, _)) = at else {
                self.make_culled(parent, child);
                continue;
            };
            // Culling's columns stand: it is not in them.
            let walking = std::mem::replace(&mut self.cull_walking, true);
            self.ensure_created(child);
            self.cull_walking = walking;
            let before = self.native_before_at(parent, child, at);
            let (parent_id, id) = (
                self.nodes[parent as usize].id,
                self.nodes[child as usize].id,
            );
            self.mount.push(MountItem::Insert {
                parent: parent_id,
                child: id,
                before,
            });
            let far = &mut self.tab_beside.far;
            far.retain(|f| f.child != child);
            far.push(Far {
                parent,
                child,
                id,
                at,
            });
        }
        self.cull_made = cull_made;
    }

    /// The focus moved on from some of the views made for Tab: they are given
    /// up again. One with an input stays, as culling leaves it too.
    #[inline(never)]
    fn give_up_far(&mut self) {
        let holders = self.view_holders();
        let held = self.holder_ancestors(&holders);
        let kept: Vec<_> = (self.tab_beside.kept.iter())
            .filter_map(|&id| self.key(id).ok())
            .collect();
        let beside = self.holder_ancestors(&kept);
        let mut far = std::mem::take(&mut self.tab_beside.far);
        far.retain(|f| {
            let node = self.nodes.get(f.child as usize);
            let Some(node) = node.filter(|n| n.id == f.id && n.parent == f.parent && n.created)
            else {
                return false;
            };
            if node.unreclaimable_count > 0 || beside.contains(&f.child) {
                return true;
            }
            // Culling has not come to it since, or it would be counted; where
            // it has no column, it looks at all children itself.
            if self.in_column(f.parent) && self.reclaimable_fast(f.child, &held, &holders) {
                let walking = std::mem::replace(&mut self.cull_walking, true);
                self.reclaim(f.child);
                self.cull_walking = walking;
            } else {
                let children = &self.nodes[f.parent as usize].children;
                if let Some((at, _)) = super::position_near(children, &f.child, f.at) {
                    self.note_created_child(f.parent, f.child, at);
                }
                self.invalidate_column(f.parent);
                self.cull_epoch += 1;
                self.cull_dirty = true;
            }
            false
        });
        self.tab_beside.far = far;
    }

    /// Culling came to the children of `parent` from `first` to `last`, and
    /// noted those that are made.
    #[inline(never)]
    pub(super) fn far_reached(&mut self, parent: Key, first: usize, last: usize) {
        let mut far = std::mem::take(&mut self.tab_beside.far);
        far.retain_mut(|f| {
            if f.parent != parent {
                return true;
            }
            let children = &self.nodes[parent as usize].children;
            let Some((at, _)) = super::position_near(children, &f.child, f.at) else {
                return false;
            };
            // Near by for the next one that looks for it.
            f.at = at;
            let reached = (first..last).contains(&at);
            if reached {
                self.note_created_child(parent, f.child, at);
            }
            !reached
        });
        self.tab_beside.far = far;
    }

    /// The first made view among those `parent` does not count that
    /// `anchors`, past its child `after`, or of all.
    #[inline(never)]
    pub(super) fn far_after(
        &self,
        parent: Key,
        after: Option<usize>,
        anchors: impl Fn(&super::Node) -> bool,
    ) -> Option<(usize, NodeId)> {
        let children = &self.nodes[parent as usize].children;
        if after.is_some_and(|after| after + 1 >= children.len()) {
            // Put at the end: nothing to search for.
            return None;
        }
        (self.tab_beside.far.iter())
            .filter(|f| f.parent == parent)
            .filter_map(|f| {
                let node = self.nodes.get(f.child as usize)?;
                (node.id == f.id && node.stack_rank() == (0, false) && anchors(node))
                    .then(|| super::position_near(children, &f.child, f.at))
                    .flatten()
                    .map(|(at, _)| (at, f.id))
            })
            .filter(|&(at, _)| after.is_none_or(|after| at > after))
            .min()
    }

    /// The stops nearest to `focus` in the app's tree, after it (`forward`)
    /// or before it, in its dialog or window (those of
    /// [`Self::tab_neighbor`], and links as the texts they are in), from its
    /// other end on past the end. `fields`, `others`: whether any without a
    /// view may be left to look for.
    fn stops_beside(&self, focus: Key, forward: bool, fields: bool, others: bool) -> Found {
        let mut found = Found::default();
        // The next one last.
        let mut left: Vec<Left> = Vec::new();
        if forward {
            self.look_in(focus, None, true, false, &mut left);
        }
        let mut around = focus;
        let mut wrapped = false;
        loop {
            while let Some(next) = left.pop() {
                let (key, disabled) = match next {
                    Left::Children(parent, at, disabled) => {
                        let children = &self.nodes[parent as usize].children;
                        let (at, rest) = if forward {
                            (at, (at + 1 < children.len()).then_some(at + 1))
                        } else {
                            (at - 1, (at > 1).then_some(at - 1))
                        };
                        if let Some(rest) = rest {
                            left.push(Left::Children(parent, rest, disabled));
                        }
                        let node = &self.nodes[children[at] as usize];
                        // Most views hold nothing and are no stop.
                        if node.children.is_empty() && self.passes_by(node) {
                            continue;
                        }
                        (children[at], disabled)
                    }
                    Left::View(key, disabled) => (key, disabled),
                    Left::Itself(key, disabled) => {
                        if !disabled && self.note_found(key, &mut found, fields) {
                            return found;
                        }
                        continue;
                    }
                };
                if key == focus {
                    return found;
                }
                let node = &self.nodes[key as usize];
                if node.kind == Kind::Modal
                    || node.view_style.hidden
                    || (node.kind == Kind::Overlay
                        && self.overlay(key).is_none_or(|o| o.host.is_none()))
                    || node.layout.is_some_and(|l| self.layout.displays_none(l))
                {
                    continue;
                }
                if node.placeholder {
                    if found.row.is_none() && found.other.is_none() && !node.row_asked {
                        found.row = Some(key);
                    }
                    if !fields && !others {
                        return found;
                    }
                    continue;
                }
                let disabled = disabled || node.states & state::DISABLED != 0;
                if forward {
                    if !disabled && self.note_found(key, &mut found, fields) {
                        return found;
                    }
                } else {
                    // It comes before all it holds.
                    left.push(Left::Itself(key, disabled));
                }
                self.look_in(key, None, forward, disabled, &mut left);
            }
            if wrapped {
                return found;
            }
            // On to what is beside the view around it.
            let node = &self.nodes[around as usize];
            if node.kind == Kind::Modal || node.parent == NO_KEY {
                // From the other end, up to the focus.
                wrapped = true;
                self.look_in(around, None, forward, false, &mut left);
                continue;
            }
            let parent = node.parent;
            if !forward {
                left.push(Left::Itself(parent, false));
            }
            self.look_in(parent, Some(around), forward, false, &mut left);
            around = parent;
        }
    }

    /// Whether a walk has nothing to do at `node`, which holds nothing.
    #[inline]
    fn passes_by(&self, node: &super::Node) -> bool {
        node.input.is_none()
            && node.props.is_none()
            && !node.placeholder
            && !node.events.contains(EventKind::Press)
            && node.kind != Kind::WebView
    }

    /// Takes `key` into `found` if it is a stop; whether nothing is left to
    /// look for on this side.
    fn note_found(&self, key: Key, found: &mut Found, fields: bool) -> bool {
        match self.tab_stop(key) {
            Some(Stop::Field) => {
                found.field = Some(key);
                true
            }
            Some(Stop::Other) => {
                if found.other.is_none() {
                    // A span shows in the text it is in.
                    let mut view = key;
                    while self.nodes[view as usize].layout.is_none()
                        && self.nodes[view as usize].parent != NO_KEY
                    {
                        view = self.nodes[view as usize].parent;
                    }
                    found.other = Some(view);
                }
                !fields
            }
            None => false,
        }
    }

    /// What `key`, in no disabled view, is to Tab.
    fn tab_stop(&self, key: Key) -> Option<Stop> {
        let node = &self.nodes[key as usize];
        let focusable = node.props.as_ref().and_then(|p| p.focusable);
        if let Some(input) = node.input.as_ref() {
            // One that only shows its text is a stop on some platforms.
            return focusable.unwrap_or(true).then_some(
                if focusable == Some(true) || input.config.editable {
                    Stop::Field
                } else {
                    Stop::Other
                },
            );
        }
        focusable
            .unwrap_or(node.kind == Kind::WebView || node.events.contains(EventKind::Press))
            .then_some(Stop::Other)
    }

    /// Has a walk look at the children of `parent` next; with `from`, at
    /// those past that child.
    fn look_in(
        &self,
        parent: Key,
        from: Option<Key>,
        forward: bool,
        disabled: bool,
        left: &mut Vec<Left>,
    ) {
        let node = &self.nodes[parent as usize];
        let children = &node.children[..];
        if node.kind == Kind::Stack {
            // The page on top is the one shown.
            if from.is_none()
                && let Some(&top) = children.last()
            {
                left.push(Left::View(top, disabled));
            }
            return;
        }
        if let Some(list) = node.list.as_ref() {
            // A list's cells are not in their rows' order.
            let along = |k: Key| {
                let at = self.nodes[k as usize].frame.origin;
                if list.horizontal {
                    (at.x.0, at.y.0)
                } else {
                    (at.y.0, at.x.0)
                }
            };
            let mut cells = children.to_vec();
            cells.sort_by(|&a, &b| {
                let (a, b) = (along(a), along(b));
                let order = a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1));
                // The next one goes last.
                if forward { order.reverse() } else { order }
            });
            let past = from.and_then(|from| cells.iter().position(|&c| c == from));
            let cells = &cells[..past.unwrap_or(cells.len())];
            left.extend(cells.iter().map(|&cell| Left::View(cell, disabled)));
            return;
        }
        let at = from.and_then(|from| super::position_from_ends(children, &from));
        let at = match (at, forward) {
            (Some((at, _)), true) => at + 1,
            (Some((at, _)), false) => at,
            (None, true) => 0,
            (None, false) => children.len(),
        };
        if if forward { at < children.len() } else { at > 0 } {
            left.push(Left::Children(parent, at, disabled));
        }
    }
}
