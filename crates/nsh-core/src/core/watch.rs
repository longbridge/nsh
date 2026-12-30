//! The views' watches of scroll views they did not make (`element::watch`):
//! their targets resolved and changes delivered, once per commit round; and
//! their watches of the order of elements, put in tree order in the round
//! they were invalidated in, or in which a node moved inside the subtree
//! their elements share; and their watches of where elements are,
//! measured at the end of every round.

use std::rc::Rc;

use rustc_hash::FxHashSet;

use super::{Core, Key, NO_KEY, Positional, prop_bit};
use crate::{
    Measurement, NodeId, TextEngine,
    element::{
        ElementRef, RefTarget, ScrollEvent, caught, untracked,
        watch::{
            FocusHandler, MeasureHandler, Order, OrderElements, OrderHandler, ScalePlace,
            ScrollHandler, Watches, shown_bit,
        },
    },
    geometry::{Points, Size},
};

/// An order watch due to be looked at, taken out of the executor's list so
/// its elements and handler run with no borrow held.
struct Due {
    id: u32,
    elements: OrderElements,
    handler: OrderHandler,
    placement: bool,
    container: Option<NodeId>,
}

/// A watch as one round sees it, taken out of the executor's list so its
/// target and handler run with no borrow held.
struct Seen {
    id: u32,
    target: Rc<dyn Fn() -> Option<NodeId>>,
    handler: ScrollHandler,
    last: Option<ScrollEvent>,
}

/// A focus watch as one round sees it, taken out of the executor's list.
struct SeenFocus {
    id: u32,
    target: Rc<dyn Fn() -> Option<NodeId>>,
    handler: FocusHandler,
    last: Option<bool>,
}

/// What a watch watches, resolved whenever the core looks.
type WatchTarget = Rc<dyn Fn() -> Option<NodeId>>;

/// A measure watch as one round sees it, taken out of the executor's list.
pub(super) struct SeenMeasure {
    id: u32,
    target: WatchTarget,
    handler: MeasureHandler,
    last: Option<(Measurement, Size<Points>)>,
}

impl<M: TextEngine> Core<M> {
    /// Resolves the watches' targets and runs those whose target moved, was
    /// laid out again or was found; whether a handler ran (another round
    /// sends what it changed).
    pub(super) fn sync_watches(&mut self) -> bool {
        let ordered = self.sync_orders();
        let focused = self.sync_focus_watches();
        let measured = self.sync_measure_watches();
        let shown = self.sync_shown_watches();
        self.sync_scroll_watches() || ordered || focused || measured || shown
    }

    /// Tells the watches of how elements show, their direction and their
    /// scale, when one may have changed.
    fn sync_shown_watches(&mut self) -> bool {
        let watches = &self.components.executor.watches;
        let dirty = std::mem::take(&mut watches.borrow_mut().shown_dirty);
        if dirty == 0 {
            #[cfg(test)]
            {
                self.check_scales_not_marked();
                self.check_anchor_scales();
            }
            return false;
        }
        let directed = dirty & shown_bit::DIRECTION != 0 && self.sync_direction_watches();
        // Until something is zoomed each scale is 1, which every watch knows.
        let scaled = dirty & shown_bit::SCALE != 0
            && self.components.executor.watches.borrow().scales.zoomed
            && {
                let watched = self.sync_scale_watches();
                self.sync_anchor_scales() || watched
            };
        directed || scaled
    }

    /// The scale any watched element shows at may have changed: the scale
    /// watches look at the end of the round.
    pub(super) fn scales_changed(&mut self) {
        let mut watches = self.components.executor.watches.borrow_mut();
        // Before the first zoom each is 1, wherever it is.
        if watches.scales.zoomed {
            watches.shown_dirty |= shown_bit::SCALE;
            watches.scales.mark_all();
        }
    }

    /// `key`, with an element in it whose scale is watched, came to its
    /// parent: what moves that parent moves the element from now on.
    #[inline(never)]
    pub(super) fn scale_watched_linked(&mut self, key: Key) {
        self.note_scale_watched(self.nodes[key as usize].parent);
        // Unless it left one before in this round, it was in none.
        self.scale_watched_moves(key, (0, false));
    }

    /// `key`, with an element in it whose scale is watched, comes, moves or
    /// goes, and was at `place`. Whether that changes a scale is known at the
    /// end of the round: mostly it goes for good, as a row does, and its
    /// watches with it, or comes back to where it was, in another order.
    #[inline(never)]
    pub(super) fn scale_watched_moves(&mut self, key: Key, place: ScalePlace) {
        let mut watches = self.components.executor.watches.borrow_mut();
        watches
            .scales
            .moved
            .push((self.nodes[key as usize].id, place));
        watches.shown_dirty |= shown_bit::SCALE;
    }

    /// Where view `key` is, as far as the scale of what is in it goes.
    pub(super) fn scale_place(&self, key: Key) -> ScalePlace {
        let node = &self.nodes[key as usize];
        let around = self.nodes.get(node.parent as usize).map_or(0, |n| n.id);
        (around, node.is_overlay() || self.own_root_view(key))
    }

    /// Whether what is in view `key`, which was at `place` as the round began,
    /// may show at another scale by its move. Both places are compared as they
    /// are now. What `key` was in may itself show otherwise than it did, but
    /// then its zoom changed, or it or a view around it moved: that is noted
    /// too, and compares unequal for the outermost of them.
    fn scale_moved(&self, key: Key, place: ScalePlace) -> bool {
        let now = self.scale_place(key);
        now != place && (now.1 != place.1 || self.scale_inside(now.0) != self.scale_inside(place.0))
    }

    /// The scale a view shows at in view `id`; `None` out of the tree, where a
    /// zoom around it counts for nothing.
    fn scale_inside(&self, id: NodeId) -> Option<f32> {
        let key = self.key(id).ok()?;
        let zoom = (self.nodes[key as usize].scroll.as_ref()).map_or(1.0, |scroll| scroll.zoom);
        self.shown_in_tree(key).map(|scale| scale * zoom)
    }

    /// Has all scale watches look when a view of `ScaleWatches::moved` is
    /// still there, and where the scale is another: which of them are in it is
    /// not known.
    pub(super) fn settle_scale_moved(&mut self) {
        let (released, mut moved) = {
            let scales = &mut self.components.executor.watches.borrow_mut().scales;
            (
                std::mem::take(&mut scales.released),
                std::mem::take(&mut scales.moved),
            )
        };
        // Where each was as the round began. No node is written here: that
        // would have the page origins of all worked out again.
        moved.sort_by_key(|&(id, _)| id);
        moved.dedup_by_key(|&mut (id, _)| id);
        let elsewhere = moved.iter().any(|&(id, place)| {
            self.key(id)
                .is_ok_and(|key| released || self.scale_moved(key, place))
        });
        if elsewhere {
            self.scales_changed();
        }
    }

    /// Notes on `key` and on what it is in that a scale watch follows an
    /// element there. Everything around a noted node is noted already. A
    /// note stays when the watch ends: a later move then looks once more
    /// than it has to.
    pub(super) fn note_scale_watched(&mut self, mut key: Key) {
        while key != NO_KEY && self.nodes[key as usize].prop_bits & prop_bit::SCALE_WATCHED == 0 {
            let node = &mut self.nodes[key as usize];
            node.prop_bits |= prop_bit::SCALE_WATCHED;
            key = node.parent;
        }
    }

    /// A changed signal requests another commit round, which applies the
    /// dependent component bindings before this mount batch is sent.
    fn sync_direction_watches(&mut self) -> bool {
        let watches = self.components.executor.watches.borrow();
        if watches.directions.is_empty() {
            return false;
        }
        let _entered = self.components.runtime.enter();
        let updates: Vec<_> = watches
            .directions
            .iter()
            .filter_map(|watch| {
                let rtl = watch
                    .target
                    .node()
                    .and_then(|id| self.key(id).ok())
                    .map(|key| self.nodes[key as usize].rtl);
                let before = untracked(|| watch.rtl.try_get())?;
                (before != rtl).then_some((watch.rtl, rtl))
            })
            .collect();
        drop(watches);
        let changed = !updates.is_empty();
        for (signal, rtl) in updates {
            signal.try_set(rtl);
        }
        changed
    }

    /// Each scale watch that has nothing to look at knows its scale.
    #[cfg(test)]
    fn check_scales_not_marked(&self) {
        let watches = self.components.executor.watches.borrow();
        for target in watches.scales.refs() {
            if watches.scales.zoomed && !target.scale_marked() {
                let scale = self.scale_of(target);
                for watch in target.scales().iter() {
                    assert_eq!(watch.last, scale, "a scale changed unmarked");
                }
            }
        }
    }

    /// The scale the element carrying `target` shows at.
    fn scale_of(&self, target: &RefTarget) -> f32 {
        let key = target.node().and_then(|id| self.key(id).ok());
        key.map_or(1.0, |key| self.shown_scale(key))
    }

    /// Tells the scale watches of the refs marked of a scale other than the
    /// one they know; whether one ran. Out of line: most commits have none.
    #[inline(never)]
    fn sync_scale_watches(&mut self) -> bool {
        self.settle_scale_moved();
        #[cfg(test)]
        self.check_scales_not_marked();
        let watches = self.components.executor.watches.clone();
        let marked = {
            let mut watches = watches.borrow_mut();
            watches.shown_dirty &= !shown_bit::SCALE;
            watches.scales.take_marked()
        };
        // All first: a note makes the page origins below stale.
        for target in &marked {
            target.unmark_scale();
            if !target.scales().is_empty()
                && let Some(id) = target.node()
                && let Ok(key) = self.key(id)
            {
                self.note_scale_watched(key);
            }
        }
        let mut changed = Vec::new();
        for target in &marked {
            let scale = self.scale_of(target);
            for watch in target.scales().iter_mut() {
                if std::mem::replace(&mut watch.last, scale) != scale {
                    changed.push((watch.id, watch.handler.clone(), scale));
                }
            }
        }
        if changed.is_empty() {
            return false;
        }
        // The oldest first, whatever happened to them first.
        changed.sort_unstable_by_key(|&(id, ..)| id);
        // A handler may end watches, its own too, and add some: none is
        // borrowed here, and a new one is looked at in the next round.
        let _entered = self.components.runtime.enter();
        let mut ran = false;
        for (id, handler, scale) in changed {
            // Ended by an earlier handler: it hears nothing more.
            if !watches.borrow().scales.has(id) {
                continue;
            }
            if let Err(message) = caught(|| handler(scale)) {
                log::error!(target: "js", "a scale watch failed: {message}");
            }
            self.apply_actions();
            ran = true;
        }
        ran
    }

    /// Measures the measure watches' elements and tells the handlers of
    /// those found or moved since they last looked; whether one ran.
    fn sync_measure_watches(&mut self) -> bool {
        self.measure_ran.clear();
        if self
            .components
            .executor
            .watches
            .borrow()
            .measures
            .is_empty()
        {
            return false;
        }
        let watches = self.components.executor.watches.clone();
        // The buffer of the last round, emptied: no allocation per round.
        let mut seen = std::mem::take(&mut self.measure_seen);
        seen.extend(watches.borrow().measures.iter().map(|w| SeenMeasure {
            id: w.id,
            target: w.target.clone(),
            handler: w.handler.clone(),
            last: w.last,
        }));
        let _entered = self.components.runtime.enter();
        let mut ran = false;
        for w in seen.drain(..) {
            // Removed by an earlier handler of this round (its owner went):
            // it hears nothing more, and its target, which may read what
            // went with that owner, is not asked.
            if !watches.borrow().measures.iter().any(|k| k.id == w.id) {
                continue;
            }
            let now = untracked(|| (w.target)()).and_then(|id| self.measure_in_root(id));
            if now == w.last {
                continue;
            }
            if let Some(kept) = watches
                .borrow_mut()
                .measures
                .iter_mut()
                .find(|k| k.id == w.id)
            {
                kept.last = now;
            }
            // Gone or not laid out: nothing to place, and the next element
            // found is heard.
            let Some((measurement, root)) = now else {
                continue;
            };
            if let Err(message) = caught(|| (w.handler)(&measurement, root)) {
                log::error!(target: "js", "a measure watch failed: {message}");
            }
            self.apply_actions();
            self.measure_ran.push(w.id);
            match self.measure_runs.iter_mut().find(|(id, _)| *id == w.id) {
                Some((_, runs)) => *runs += 1,
                None => self.measure_runs.push((w.id, 1)),
            }
            ran = true;
        }
        self.measure_seen = seen;
        ran
    }

    /// The rounds of a commit stopped while measure watches still ran:
    /// those that ran in the last round and in an earlier one of the
    /// commit (each placing moved what it measures again) take the current
    /// layout as what they last saw, without hearing it, so a later commit
    /// does not run the rounds again unless something else moves them. A
    /// watch that ran for the first time in the last round heard a move
    /// that something else made, and keeps it to hear in the next commit.
    pub(super) fn settle_measure_watches(&mut self) {
        let restless = |id: u32| {
            self.measure_ran.contains(&id)
                && self
                    .measure_runs
                    .iter()
                    .any(|&(of, runs)| of == id && runs > 1)
        };
        if !self.measure_ran.iter().any(|&id| restless(id)) {
            return;
        }
        let watches = self.components.executor.watches.clone();
        let targets: Vec<(u32, WatchTarget)> = watches
            .borrow()
            .measures
            .iter()
            .filter(|w| restless(w.id))
            .map(|w| (w.id, w.target.clone()))
            .collect();
        self.measure_ran.clear();
        let _entered = self.components.runtime.enter();
        for (id, target) in targets {
            let now = untracked(|| target()).and_then(|node| self.measure_in_root(node));
            if let Some(kept) = watches
                .borrow_mut()
                .measures
                .iter_mut()
                .find(|k| k.id == id)
            {
                kept.last = now;
            }
        }
        log::warn!(
            "views placed by where they are kept moving for {} rounds of a commit",
            super::MAX_VIRTUAL_ROUNDS
        );
    }

    /// Tells the focus watches whose element the focus came into or left
    /// since they last looked; whether a handler ran. Nothing to do unless
    /// the focus moved or a watch has not found its element yet.
    fn sync_focus_watches(&mut self) -> bool {
        let watches = self.components.executor.watches.clone();
        let moved = std::mem::take(&mut self.focus_within_changed);
        if watches.borrow().focus.is_empty() || !moved && !watches.borrow().focus_unresolved() {
            return false;
        }
        let seen: Vec<SeenFocus> = watches
            .borrow()
            .focus
            .iter()
            .filter(|w| moved || w.last.is_none())
            .map(|w| SeenFocus {
                id: w.id,
                target: w.target.clone(),
                handler: w.handler.clone(),
                last: w.last,
            })
            .collect();
        let _entered = self.components.runtime.enter();
        let mut ran = false;
        let leaving = seen.iter().filter(|watch| watch.last == Some(true));
        let entering = seen.iter().filter(|watch| watch.last != Some(true));
        for w in leaving.chain(entering) {
            // An element gone from the tree (removed, or the ref on none)
            // holds no focus: one gone with the focus inside is left, and
            // the ref's next element starts from outside, so the focus
            // coming into it is heard. One never found stays unfound.
            let now = match untracked(|| (w.target)()) {
                Some(node) => self.has_focus_within(node),
                None if w.last.is_some() => false,
                None => continue,
            };
            if let Some(kept) = watches.borrow_mut().focus.iter_mut().find(|k| k.id == w.id) {
                kept.last = Some(now);
            }
            // Found for the first time: what holds is where it starts, not
            // a move (a watch made while the focus is inside hears it
            // leave, not come).
            if w.last.is_none_or(|last| last == now) {
                continue;
            }
            if let Err(message) = caught(|| (w.handler)(now)) {
                log::error!(target: "js", "a focus watch failed: {message}");
            }
            self.apply_actions();
            ran = true;
        }
        ran
    }

    /// Notes that a node moved from parent `from` to parent `to`, for the
    /// order watches to look at at the end of the round.
    pub(super) fn note_move(&mut self, from: Key, to: Key) {
        let moved = &mut self.components.moved;
        for key in [from, to] {
            let id = self.nodes[key as usize].id;
            // A keyed reorder moves its rows within one parent: noted once.
            if moved.last() != Some(&id) {
                moved.push(id);
            }
        }
    }

    /// Notes that node `key` leaves its parent, for the order watches that
    /// follow their elements out of the tree.
    #[inline]
    pub(super) fn note_departure(&mut self, key: Key) {
        let node = &self.nodes[key as usize];
        let parent = node.parent;
        if parent == NO_KEY {
            return;
        }
        if node.positional.has(Positional::PLACEMENT) {
            let id = node.id;
            self.unlink_placement(key);
            self.components.placement_roots.push(id);
        }
        if self.components.placement_counts.watches.get() > 0 {
            self.note_relinked(parent);
        }
    }

    /// Takes a marked node that leaves its parent out of the parent's marked
    /// children ([`Self::lead_to_placement`]).
    #[inline]
    pub(super) fn unlink_placement(&mut self, key: Key) {
        let node = &self.nodes[key as usize];
        if node.positional.has(Positional::PLACEMENT) && node.parent != NO_KEY {
            let marks = &mut self.components.placement_marks;
            marks.unlink(node.parent, key);
        }
    }

    /// Marks a container and what is above it, so that marked nodes lead to
    /// it from wherever the tree changes ([`Self::dirty_moved_containers`]).
    fn mark_placement(&mut self, container: Key) {
        let node = &mut self.nodes[container as usize];
        if !node.positional.has(Positional::PLACEMENT) {
            node.positional |= Positional::PLACEMENT;
            let parent = node.parent;
            self.components.placement_marks.add(container, NO_KEY);
            self.lead_to_placement(parent, container);
        }
    }

    /// Puts marked node `below`, in no list, among the marked children of
    /// its parent `key`, and marks that and what is above it.
    fn lead_to_placement(&mut self, mut key: Key, mut below: Key) {
        while key != NO_KEY {
            let marks = &mut self.components.placement_marks;
            let node = &mut self.nodes[key as usize];
            if node.positional.has(Positional::PLACEMENT) {
                marks.link(key, below);
                return;
            }
            node.positional |= Positional::PLACEMENT;
            marks.add(key, below);
            below = std::mem::replace(&mut key, node.parent);
        }
    }

    /// Takes the mark off `key`, which leads to no container any more, and
    /// off what is above it as far as that led to none but through it.
    fn unmark_placement(&mut self, watches: &Watches, mut key: Key) {
        loop {
            self.unlink_placement(key);
            self.components.placement_marks.remove(key);
            let node = &mut self.nodes[key as usize];
            node.positional.remove(Positional::PLACEMENT);
            key = node.parent;
            if key == NO_KEY
                || self.components.placement_marks.get(key).first != NO_KEY
                || watches.is_container(self.nodes[key as usize].id)
            {
                return;
            }
        }
    }

    /// Notes that a node, `marked` or not ([`Positional::PLACEMENT`]), came
    /// into `parent` from another parent or from none: what an order watch
    /// knows to be out of the tree may be back, or a group may have moved
    /// out with it.
    #[inline]
    pub(super) fn note_arrival(&mut self, parent: Key, child: Key, marked: bool) {
        if marked {
            self.note_marked_arrival(parent, child);
        }
        // An item of a group that split can come back anywhere.
        if self.components.placement_counts.uncontained.get() > 0 {
            self.note_relinked(parent);
        }
    }

    #[cold]
    fn note_marked_arrival(&mut self, parent: Key, child: Key) {
        let id = self.nodes[child as usize].id;
        self.components.placement_roots.push(id);
        // A list it joins sets its place; one it starts takes it as it is.
        if !self.nodes[parent as usize]
            .positional
            .has(Positional::PLACEMENT)
        {
            self.components.placement_marks.leave(child);
        }
        self.lead_to_placement(parent, child);
    }

    fn note_relinked(&mut self, parent: Key) {
        let id = self.nodes[parent as usize].id;
        let relinked = &mut self.components.relinked;
        if relinked.last() != Some(&id) {
            relinked.push(id);
        }
    }

    /// Puts the elements of the order watches invalidated since in tree
    /// order and tells their handlers; whether one ran.
    fn sync_orders(&mut self) -> bool {
        let watches = self.components.executor.watches.clone();
        if !self.components.moved.is_empty() {
            let mut moved = std::mem::take(&mut self.components.moved);
            if !watches.borrow().orders.is_empty() {
                self.dirty_moved_orders(&watches.borrow(), &moved);
            }
            // The buffer is kept for the next round's moves.
            moved.clear();
            self.components.moved = moved;
        }
        if !self.components.relinked.is_empty() {
            let mut relinked = std::mem::take(&mut self.components.relinked);
            self.dirty_relinked_orders(&watches.borrow(), &relinked);
            relinked.clear();
            self.components.relinked = relinked;
        }
        if !self.components.placement_roots.is_empty() {
            let mut roots = std::mem::take(&mut self.components.placement_roots);
            self.dirty_moved_containers(&watches.borrow(), &roots);
            roots.clear();
            self.components.placement_roots = roots;
        }
        if !watches.borrow().take_pending() {
            return false;
        }
        let due: Vec<Due> = watches
            .borrow()
            .orders
            .iter()
            .filter(|o| o.dirty.replace(false))
            .map(|o| Due {
                id: o.id,
                elements: o.elements.clone(),
                handler: o.handler.clone(),
                placement: o.placement,
                container: o.container,
            })
            .collect();
        let _entered = self.components.runtime.enter();
        let mut ran = false;
        for Due {
            id,
            elements,
            handler,
            placement,
            container,
        } in due
        {
            let nodes: Vec<Option<NodeId>> = untracked(|| (elements)())
                .iter()
                .map(ElementRef::node)
                .collect();
            // Elements still below the container they shared are placed in
            // it: what is above or beside it changes nothing about them.
            let shared = container.and_then(|id| self.key(id).ok()).filter(|&at| {
                let mut found = nodes.iter().flatten().peekable();
                found.peek().is_some()
                    && found.all(|&id| self.key(id).is_ok_and(|key| self.is_ancestor(at, key)))
            });
            let left = shared.is_some_and(|at| !self.in_tree(at));
            let top = shared.unwrap_or(self.root);
            let paths = if left {
                vec![None; nodes.len()]
            } else {
                self.tree_paths(top, &nodes)
            };
            let out: Vec<bool> = nodes
                .iter()
                .zip(&paths)
                .map(|(node, path)| node.is_some() && path.is_none())
                .collect();
            // A group that left together keeps its container. If it split,
            // an item may come back anywhere.
            let followed_away = placement && out.contains(&true);
            let container = if followed_away {
                container.filter(|_| left)
            } else {
                self.common_ancestor(top, &paths)
            };
            watches
                .borrow_mut()
                .place_order(id, followed_away, container);
            if placement && let Some(key) = container.and_then(|id| self.key(id).ok()) {
                self.mark_placement(key);
            }
            let mut order: Vec<usize> = (0..nodes.len()).collect();
            // Stable: what is not in the tree keeps its place among itself.
            order.sort_by(|&a, &b| match (&paths[a], &paths[b]) {
                (Some(path), Some(other)) => path.cmp(other),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            });
            match caught(|| handler(&order, &out)) {
                Ok(false) => continue,
                Ok(true) => {}
                Err(message) => {
                    log::error!(target: "js", "an order watch failed: {message}");
                }
            }
            self.apply_actions();
            ran = true;
        }
        ran
    }

    /// Marks the order watches a move may have reordered: those whose
    /// elements' common ancestor is one of the parents nodes moved out of
    /// or into, or an ancestor of one. The order of nodes changes only
    /// among the children of a parent a node moved in or out of, so
    /// elements below none of those parents keep theirs.
    fn dirty_moved_orders(&self, watches: &Watches, moved: &[NodeId]) {
        // A parent gone since (released in the same round) leaves its
        // ancestors unknown: every watch looks again.
        let all = moved.iter().any(|&id| self.key(id).is_err());
        self.dirty_orders_above(watches, watches.orders.iter(), moved, all);
    }

    /// [`Self::dirty_moved_orders`] for the watches that follow their
    /// elements' placement, of the parents nodes left or came to. One
    /// released since is skipped: as it went, the parent it left was noted.
    /// A whole group that leaves with its container is found from what left
    /// ([`Self::dirty_moved_containers`]).
    fn dirty_relinked_orders(&self, watches: &Watches, relinked: &[NodeId]) {
        let placed = watches.orders.iter().filter(|o| o.placement);
        self.dirty_orders_above(watches, placed, relinked, false);
    }

    /// Marks the placement watches whose container went out of the tree or
    /// came back with one of `roots`. Marked nodes list their marked
    /// children, so this costs what the roots hold for the watches, however
    /// many watches or other views there are. A mark whose group has gone is
    /// taken off on the way.
    fn dirty_moved_containers(&mut self, watches: &Watches, roots: &[NodeId]) {
        // A root may be inside another, or have moved twice.
        let mut seen: FxHashSet<Key> = FxHashSet::default();
        for &id in roots {
            let Ok(root) = self.key(id) else {
                continue;
            };
            if seen.contains(&root)
                || !self.nodes[root as usize]
                    .positional
                    .has(Positional::PLACEMENT)
            {
                continue;
            }
            let in_tree = self.in_tree(root);
            let mut next = Some(root);
            while let Some(key) = next {
                let mut leads = true;
                if roots.len() == 1 || seen.insert(key) {
                    let id = self.nodes[key as usize].id;
                    let holds = watches.dirty_contained(id, Some(in_tree));
                    let first = self.components.placement_marks.get(key).first;
                    if first != NO_KEY {
                        next = Some(first);
                        continue;
                    }
                    leads = holds;
                }
                next = self.marked_after(root, key);
                if !leads {
                    self.unmark_placement(watches, key);
                }
            }
        }
    }

    /// The marked node below `root` to go to after `key` and all in it.
    fn marked_after(&self, root: Key, mut key: Key) -> Option<Key> {
        while key != root {
            let next = self.components.placement_marks.get(key).next;
            if next != NO_KEY {
                return Some(next);
            }
            key = self.nodes[key as usize].parent;
        }
        None
    }

    /// Marks those of `orders` whose container is one of `parents` or above
    /// one, or all of them.
    fn dirty_orders_above<'a>(
        &self,
        watches: &Watches,
        orders: impl Iterator<Item = &'a Order>,
        parents: &[NodeId],
        all: bool,
    ) {
        // Room for most trees: growing it costs more than the walk.
        let mut above: FxHashSet<Key> = FxHashSet::with_capacity_and_hasher(28, Default::default());
        for &id in parents {
            let Ok(mut key) = self.key(id) else {
                continue;
            };
            // What is in the set already has its ancestors in it too.
            while key != NO_KEY && above.insert(key) {
                key = self.nodes[key as usize].parent;
            }
        }
        for order in orders {
            if order.dirty.get() {
                continue;
            }
            let reached = all
                || order
                    .container
                    .and_then(|id| self.key(id).ok())
                    .is_none_or(|key| above.contains(&key));
            if reached {
                watches.dirty_order(order);
            }
        }
    }

    /// The node the paths ([`Self::tree_paths`]) of elements below `top` all
    /// go through last: their nearest common ancestor (an element itself,
    /// when it is the only one); `None` when none is below it.
    fn common_ancestor(&self, top: Key, paths: &[Option<Vec<u32>>]) -> Option<NodeId> {
        let mut present = paths.iter().flatten();
        let first = present.next()?;
        let shared = present.fold(first.len(), |len, path| {
            first[..len]
                .iter()
                .zip(path)
                .take_while(|(a, b)| a == b)
                .count()
        });
        let mut key = top;
        for &at in &first[..shared] {
            key = *self.nodes[key as usize].children.get(at as usize)?;
        }
        Some(self.nodes[key as usize].id)
    }

    /// For each of `nodes`, its index and its ancestors' among their parents'
    /// children, from below `top` down: what orders nodes as the tree does.
    /// `None` for one that is not `top` or below it.
    fn tree_paths(&self, top: Key, nodes: &[Option<NodeId>]) -> Vec<Option<Vec<u32>>> {
        let mut paths: Vec<Option<Vec<u32>>> = Vec::with_capacity(nodes.len());
        let mut last_parent = NO_KEY;
        for node in nodes {
            let key = node.and_then(|id| self.key(id).ok());
            let parent = key.map_or(NO_KEY, |key| self.nodes[key as usize].parent);
            let path = key.and_then(|key| {
                if parent == NO_KEY || parent != last_parent || key == top {
                    return self.tree_path(top, key);
                }
                // A sibling of the last one takes the same way.
                let mut path = paths.last()?.clone()?;
                *path.last_mut()? = self.child_index(parent, key)?;
                Some(path)
            });
            paths.push(path);
            last_parent = parent;
        }
        paths
    }

    fn tree_path(&self, top: Key, mut key: Key) -> Option<Vec<u32>> {
        // Room for most trees: growing it costs more than the walk.
        let mut path = Vec::with_capacity(16);
        while key != top {
            let parent = self.nodes[key as usize].parent;
            if parent == NO_KEY {
                return None;
            }
            path.push(self.child_index(parent, key)?);
            key = parent;
        }
        path.reverse();
        Some(path)
    }

    fn child_index(&self, parent: Key, key: Key) -> Option<u32> {
        let children = &self.nodes[parent as usize].children;
        children.iter().position(|&c| c == key).map(|at| at as u32)
    }

    /// Resolves the scroll watches' targets and runs those whose target
    /// moved, was laid out again or was found; whether a handler ran.
    fn sync_scroll_watches(&mut self) -> bool {
        let watches = self.components.executor.watches.clone();
        let seen: Vec<Seen> = watches
            .borrow()
            .list
            .iter()
            .map(|w| Seen {
                id: w.id,
                target: w.target.clone(),
                handler: w.handler.clone(),
                last: w.last,
            })
            .collect();
        if seen.is_empty() {
            return self.sync_watched_inputs(Vec::new());
        }
        let _entered = self.components.runtime.enter();
        let mut ran = false;
        let mut inputs = Vec::new();
        for w in seen {
            let node = untracked(|| (w.target)()).unwrap_or(0);
            if self.is_multiline_input(node) {
                inputs.push(node);
            }
            let now = self.scroll_report(node);
            if now == w.last {
                continue;
            }
            Self::note_watch(&watches, w.id, now);
            if let Some(event) = now {
                if let Err(message) = caught(|| (w.handler)(&event)) {
                    log::error!(target: "js", "a scroll watch failed: {message}");
                }
                self.apply_actions();
                ran = true;
            }
        }
        self.sync_watched_inputs(inputs) || ran
    }

    /// Whether `id` is a multiline input.
    fn is_multiline_input(&self, id: NodeId) -> bool {
        self.key(id)
            .ok()
            .and_then(|key| self.nodes[key as usize].input.as_ref())
            .is_some_and(|input| input.config.multiline)
    }

    /// The multiline inputs scroll watches follow now are `inputs`: their
    /// platforms report how far their text scrolls, as for a built-in bar
    /// (`InputConfig::report_scroll`), and those no watch follows any more
    /// stop. Nothing is reported for an input nothing follows, so its
    /// scrolling costs no report. Whether a config changed (another round
    /// sends it).
    pub(super) fn sync_watched_inputs(&mut self, mut inputs: Vec<NodeId>) -> bool {
        inputs.sort_unstable();
        inputs.dedup();
        if inputs == self.watched_inputs {
            return false;
        }
        let before = std::mem::replace(&mut self.watched_inputs, inputs);
        let mut changed = false;
        let (gone, came) = (
            before
                .iter()
                .filter(|id| self.watched_inputs.binary_search(id).is_err()),
            self.watched_inputs
                .iter()
                .filter(|id| before.binary_search(id).is_err()),
        );
        let flips: Vec<(NodeId, bool)> = gone
            .map(|&id| (id, false))
            .chain(came.map(|&id| (id, true)))
            .collect();
        for (id, watched) in flips {
            let Ok(key) = self.key(id) else { continue };
            let Some(input) = self.nodes[key as usize].input.as_mut() else {
                continue;
            };
            input.watched = watched;
            if !watched && input.bar.is_none() {
                // What it last reported goes stale once it reports nothing.
                input.scroll = None;
            }
            self.mark(key, super::dirty::INPUT);
            changed = true;
        }
        changed
    }

    /// Records what watch `id` reported, if it is still there.
    fn note_watch(
        watches: &std::cell::RefCell<crate::element::watch::Watches>,
        id: u32,
        last: Option<ScrollEvent>,
    ) {
        if let Some(w) = watches.borrow_mut().list.iter_mut().find(|w| w.id == id) {
            w.last = last;
        }
    }

    /// What `on_scroll` would report of scroll view (or list) `id` now, or
    /// of a multiline input whose platform reports its scrolling; none for
    /// a node that is not one, or not made yet.
    pub(super) fn scroll_report(&self, id: NodeId) -> Option<ScrollEvent> {
        let node = &self.nodes[self.key(id).ok()? as usize];
        if !node.created {
            return None;
        }
        if let Some(input) = node.input.as_ref() {
            let s = input.scroll?;
            return Some(ScrollEvent {
                offset: s.offset,
                content_size: s.content,
                size: s.viewport,
                zoom_scale: 1.0,
            });
        }
        let scroll = node.scroll.as_ref()?;
        let frame = node.frame.size;
        let content = scroll.content.unwrap_or(frame);
        let (x, y) = scroll.offset;
        Some(ScrollEvent {
            offset: crate::geometry::point(crate::geometry::px(x), crate::geometry::px(y)),
            content_size: content * scroll.zoom,
            size: frame,
            zoom_scale: scroll.zoom,
        })
    }
}
