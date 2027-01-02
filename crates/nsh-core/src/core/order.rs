//! Native order, ranked children and restacking.

use super::*;

/// The made views of some parents in native order, which are taken out one by
/// one ([`Core::put_below_there`]).
#[derive(Default)]
struct Siblings {
    /// The views of each parent, then [`NO_KEY`].
    order: Vec<Key>,
    /// Where in `order` a parent's view is.
    at: rustc_hash::FxHashMap<(Key, Key), usize>,
    /// For each place in `order`, itself or a later one, up to the first a
    /// view in its parent goes below, and up to the first a root does (a
    /// screen, a modal). The [`NO_KEY`] at the end of a parent is one.
    next: [Vec<usize>; 2],
}

impl Siblings {
    /// The first place from `at` that a root (`root`) or another view goes
    /// below. The places passed on the way are shortened for the next time.
    /// `looked` hears of each.
    fn next(&mut self, root: bool, mut at: usize, looked: impl Fn(usize)) -> usize {
        let next = &mut self.next[usize::from(root)];
        while next[at] != at {
            looked(1);
            next[at] = next[next[at]];
            at = next[at];
        }
        at
    }

    /// No other view goes below the one at `at` any more.
    fn take_out(&mut self, at: usize) {
        for next in &mut self.next {
            if next[at] == at {
                next[at] = at + 1;
            }
        }
    }
}

impl<M: TextEngine> Core<M> {
    pub(super) fn is_ancestor(&self, ancestor: Key, mut key: Key) -> bool {
        while key != NO_KEY {
            if key == ancestor {
                return true;
            }
            key = self.nodes[key as usize].parent;
        }
        false
    }

    /// The native sibling `child` goes below: native views are stacked by
    /// `zIndex`, then in tree order. A list in its parent's viewport keeps
    /// its sticky cells on top.
    pub(super) fn native_before(&mut self, parent: Key, child: Key) -> Option<NodeId> {
        self.flush_detached_node(parent);
        let (pos, looked) = position_from_ends(&self.nodes[parent as usize].children, &child)?;
        self.placing(looked);
        self.native_before_at(parent, child, pos)
    }

    /// [`Self::native_before`] for `child` at `pos` among its siblings.
    /// When none of them is stacked apart, the next made sibling.
    ///
    /// A view in its parent never goes below a sibling the platform places
    /// elsewhere (a screen, a modal, a header item, an input accessory):
    /// that sibling is not among the parent's native subviews, so the
    /// platform would add the view on top of the others instead.
    pub(super) fn native_before_at(
        &mut self,
        parent: Key,
        child: Key,
        pos: usize,
    ) -> Option<NodeId> {
        self.native_before_at_hint(parent, child, pos, None)
    }

    /// [`Self::native_before_at`], optionally reusing a monotonically advancing
    /// cursor `next_anchor` across a forward walk of `parent`'s children (as in
    /// culling): `*slot` caches the next anchored rank-0 sibling index past
    /// `pos` (or `None` when none remains), keeping the walk O(N) even when an
    /// already-created sibling sits far ahead.
    pub(super) fn native_before_at_hint(
        &mut self,
        parent: Key,
        child: Key,
        pos: usize,
        next_anchor: Option<&mut Option<Option<usize>>>,
    ) -> Option<NodeId> {
        self.flush_detached_node(parent);
        // Paced cells can mount after the list has already raised its headers.
        if let Some(list) = &self.nodes[parent as usize].list
            && list.parent
            && !list.sent_sticky.is_empty()
        {
            return self.below_sticky(parent, child);
        }
        let z = self.nodes[child as usize].stack_rank();
        let in_parent = !self.nodes[child as usize].kind.is_root();
        // Another view in a stack is a component's that has yet to become
        // its screen, which is put in its place then (`Core::retag`).
        let among_screens = !in_parent && self.nodes[parent as usize].kind == Kind::Stack;
        let anchors = |n: &Node| {
            n.created
                && (n.kind.is_root() || !among_screens)
                && n.layout.is_some()
                && !n.is_overlay()
                && !(n.kind.is_root() && (in_parent || n.root.as_ref().is_some_and(|r| r.held)))
        };

        if z == (0, false) {
            let limit = {
                let p = &self.nodes[parent as usize];
                (p.created_end as usize).min(p.children.len())
            };
            if pos + 1 < limit {
                let children = &self.nodes[parent as usize].children;
                if in_parent && let Some(slot) = next_anchor {
                    match *slot {
                        Some(None) => {}
                        Some(Some(j)) if j > pos && j < children.len() => {
                            let n = &self.nodes[children[j] as usize];
                            if n.stack_rank() == (0, false) && anchors(n) {
                                return Some(n.id);
                            }
                            let found = children[pos + 1..limit].iter().enumerate().find_map(
                                |(off, &c)| {
                                    self.placing(1);
                                    let n = &self.nodes[c as usize];
                                    (n.stack_rank() == (0, false) && anchors(n))
                                        .then_some((pos + 1 + off, n.id))
                                },
                            );
                            *slot = Some(found.map(|(idx, _)| idx));
                            if let Some((_, id)) = found {
                                return Some(id);
                            }
                        }
                        _ => {
                            let found = children[pos + 1..limit].iter().enumerate().find_map(
                                |(off, &c)| {
                                    self.placing(1);
                                    let n = &self.nodes[c as usize];
                                    (n.stack_rank() == (0, false) && anchors(n))
                                        .then_some((pos + 1 + off, n.id))
                                },
                            );
                            *slot = Some(found.map(|(idx, _)| idx));
                            if let Some((_, id)) = found {
                                return Some(id);
                            }
                        }
                    }
                } else {
                    let next = children[pos + 1..limit].iter().find_map(|&c| {
                        self.placing(1);
                        let n = &self.nodes[c as usize];
                        (n.stack_rank() == (0, false) && anchors(n)).then_some(n.id)
                    });
                    if let Some(id) = next {
                        return Some(id);
                    }
                }
            }
            if self.tab_beside.has_far(parent)
                && let Some((_, id)) = self.far_after(parent, Some(pos), anchors)
            {
                return Some(id);
            }
            if self.nodes[parent as usize].has_ranked_children()
                && let Some(id) =
                    self.first_ranked_in_range(parent, child, (0, false), false, None, in_parent)
            {
                return Some(id);
            }
            return if !self.overlay_state.shown_overlays.is_empty() {
                self.first_overlay_in(parent)
            } else {
                None
            };
        }

        if z > (0, false) {
            if let Some(id) = self.first_ranked_in_range(parent, child, z, true, None, in_parent) {
                return Some(id);
            }
            return if !self.overlay_state.shown_overlays.is_empty() {
                self.first_overlay_in(parent)
            } else {
                None
            };
        }

        // Negative stack rank: first negative ranked sibling above `(z, pos)`,
        // else first rank-0 sibling from index 0, else earliest positive ranked sibling.
        if let Some(id) =
            self.first_ranked_in_range(parent, child, z, true, Some((0, false)), in_parent)
        {
            return Some(id);
        }
        let limit = {
            let p = &self.nodes[parent as usize];
            (p.created_end as usize).min(p.children.len())
        };
        if limit > 0 {
            let children = &self.nodes[parent as usize].children;
            if let Some(id) = children[..limit].iter().find_map(|&c| {
                self.placing(1);
                let n = &self.nodes[c as usize];
                (c != child && n.stack_rank() == (0, false) && anchors(n)).then_some(n.id)
            }) {
                return Some(id);
            }
        }
        if self.tab_beside.has_far(parent)
            && let Some((_, id)) = self.far_after(parent, None, anchors)
        {
            return Some(id);
        }
        if let Some(id) =
            self.first_ranked_in_range(parent, child, (0, false), false, None, in_parent)
        {
            return Some(id);
        }
        // Below the overlays shown in it, when it is a root view.
        if !self.overlay_state.shown_overlays.is_empty() {
            self.first_overlay_in(parent)
        } else {
            None
        }
    }

    /// Puts what the mount items put below a view whose items there go
    /// (`goes`, by view and item) below the next sibling there at that item
    /// that stays, and so the others in the same parent.
    ///
    /// Siblings keep their order while components render, so that is the
    /// next one in the order they have now which an item before put in, or
    /// an earlier batch. Going through the items from the last, each sibling
    /// is taken out of the order at the item that first put it in, which
    /// leaves the ones there: one pass, however many are looked for.
    pub(super) fn put_below_there(&mut self, goes: &impl Fn(NodeId, usize) -> bool) {
        let mut siblings = Siblings::default();
        let mut parents = rustc_hash::FxHashSet::default();
        let mut last = None;
        for i in 0..self.mount.len() {
            if let MountItem::Insert {
                parent,
                child,
                before: Some(b),
            } = self.mount[i]
                && last != Some(parent)
                && goes(b, i)
                && !goes(child, i)
            {
                if self.is_last_there(parent, child) {
                    self.set_before(i, None);
                    continue;
                }
                last = Some(parent);
                if parents.insert(parent)
                    && let Ok(key) = self.key(parent)
                {
                    self.add_siblings(key, &mut siblings);
                }
            }
        }
        if parents.is_empty() {
            return;
        }
        self.retagging(self.mount.len());
        // The items that put a sibling in first, or below a view not there.
        let mut puts = Vec::new();
        let mut put = vec![false; siblings.order.len()];
        for i in 0..self.mount.len() {
            let MountItem::Insert {
                parent,
                child,
                before,
            } = self.mount[i]
            else {
                continue;
            };
            if last != Some(parent) {
                if !parents.contains(&parent) {
                    continue;
                }
                last = Some(parent);
            }
            if goes(child, i) {
                continue;
            }
            let place = |id: NodeId| {
                let (parent, id) = (self.key(parent).ok()?, self.key(id).ok()?);
                siblings.at.get(&(parent, id)).copied()
            };
            // Below a sibling a later item takes away, too: it is not in
            // the order, and one put below it, before others put below the
            // next one that stays, would end up on the wrong side of them.
            let looks = before.is_some_and(|b| goes(b, i) || place(b).is_none());
            let at = place(child);
            if let Some(at) = at {
                let first = !std::mem::replace(&mut put[at], true);
                if first || looks {
                    puts.push((i, at, first, looks));
                }
            } else if looks {
                // It left its parent in a later item.
                self.set_before(i, None);
            }
        }
        for (i, at, first, looks) in puts.into_iter().rev() {
            if looks {
                let key = siblings.order[at];
                let root = self.nodes[key as usize].kind.is_root();
                let next = siblings.next(root, at + 1, |n| self.retagging(n));
                let next = siblings.order[next];
                let before = (next != NO_KEY).then(|| self.nodes[next as usize].id);
                self.set_before(i, before);
            }
            if first {
                siblings.take_out(at);
            }
        }
    }

    /// Whether no made view stands after `child` in `parent`, found without
    /// looking at the siblings: as the text before a tooltip in a row, it is
    /// put last, whatever was there at its item.
    fn is_last_there(&mut self, parent: NodeId, child: NodeId) -> bool {
        let (Ok(parent), Ok(child)) = (self.key(parent), self.key(child)) else {
            return false;
        };
        self.flush_detached_node(parent);
        let node = &self.nodes[parent as usize];
        parent != self.root
            && node.kind != Kind::Modal
            && node.list.is_none()
            && !node.has_ranked_children()
            && !self.tab_beside.has_far(parent)
            && (node.created_end as usize)
                .checked_sub(1)
                .is_some_and(|at| node.children.get(at) == Some(&child))
    }

    /// Mount item `i`, an insert, puts its view below `below`.
    fn set_before(&mut self, i: usize, below: Option<NodeId>) {
        if let MountItem::Insert { before, .. } = &mut self.mount[i] {
            *before = below;
        }
    }

    /// Adds the views in `parent` to `siblings` in native order: those
    /// [`Self::native_before_at`] puts others below, and the made ones it
    /// does not.
    fn add_siblings(&mut self, parent: Key, siblings: &mut Siblings) {
        self.flush_detached_node(parent);
        let node = &self.nodes[parent as usize];
        let from = siblings.order.len();
        // The cells a list in its parent's viewport raised are on top.
        let raised: Vec<Key> = (node.list.iter())
            .filter(|list| list.parent)
            .flat_map(|list| &list.sent_sticky)
            .filter_map(|r| self.key(r.cell).ok())
            .filter(|&k| self.nodes[k as usize].parent == parent)
            .collect();
        let ranked = node.has_ranked_children();
        let limit = if ranked || !raised.is_empty() || self.tab_beside.has_far(parent) {
            node.children.len()
        } else {
            (node.created_end as usize).min(node.children.len())
        };
        let children = node.children[..limit].iter().copied();
        (siblings.order)
            .extend(children.filter(|k| self.nodes[*k as usize].created && !raised.contains(k)));
        if ranked {
            siblings.order[from..].sort_by_key(|&k| self.nodes[k as usize].stack_rank());
        }
        let cells = siblings.order.len();
        siblings.order.extend(&raised);
        let views = siblings.order.len();
        if parent == self.root || node.kind == Kind::Modal {
            let shown = self.overlay_state.shown_overlays.iter().copied();
            (siblings.order).extend(
                shown.filter(|&k| self.overlay(k).is_some_and(|o| o.host == Some(node.id))),
            );
        }
        for at in from..siblings.order.len() {
            let key = siblings.order[at];
            siblings.at.insert((parent, key), at);
            let n = &self.nodes[key as usize];
            let below = if at >= views {
                [true; 2]
            } else if n.layout.is_none() || n.is_overlay() || (at < cells && !raised.is_empty()) {
                [false; 2]
            } else if n.kind.is_root() {
                [false, !n.root.as_ref().is_some_and(|r| r.held)]
            } else {
                [true, node.kind != Kind::Stack]
            };
            for (next, there) in siblings.next.iter_mut().zip(below) {
                next.push(at + usize::from(!there));
            }
        }
        siblings.next.iter_mut().for_each(|n| n.push(n.len()));
        siblings.order.push(NO_KEY);
        self.retagging(siblings.order.len() - from);
    }

    /// Finds the earliest anchored sibling in `parent`'s `ranked_children`
    /// with minimal `stack_rank()` above `min_rank` (and strictly below
    /// `max_rank` when given). When `include_equal_after_child` is true, ties
    /// with `min_rank` that follow `child` in sibling order also qualify.
    pub(super) fn first_ranked_in_range(
        &mut self,
        parent: Key,
        child: Key,
        min_rank: (i32, bool),
        include_equal_after_child: bool,
        max_rank: Option<(i32, bool)>,
        in_parent: bool,
    ) -> Option<NodeId> {
        if !self.nodes[parent as usize].has_ranked_children() {
            return None;
        }
        let anchors = |n: &Node| {
            n.created
                && n.layout.is_some()
                && !n.is_overlay()
                && !(n.kind.is_root() && (in_parent || n.root.as_ref().is_some_and(|r| r.held)))
        };
        if include_equal_after_child {
            if !self.nodes[parent as usize].rare().ranked_ordered {
                self.ensure_ranked_order(parent);
            }
            let ranked = self.nodes[parent as usize].ranked_children();
            self.placing(ranked.len());
            let mut seen_child = false;
            let mut best: Option<((i32, bool), NodeId)> = None;
            for &c in ranked {
                if c == child {
                    seen_child = true;
                    continue;
                }
                let n = &self.nodes[c as usize];
                if !anchors(n) {
                    continue;
                }
                let rank = n.stack_rank();
                if max_rank.is_some_and(|hi| rank >= hi) {
                    continue;
                }
                if (rank > min_rank || (rank == min_rank && seen_child))
                    && best.is_none_or(|(b, _)| rank < b)
                {
                    best = Some((rank, n.id));
                }
            }
            debug_assert!(
                seen_child || self.nodes[child as usize].stack_rank() == (0, false),
                "ranked child missing from parent.ranked_children"
            );
            return best.map(|(_, id)| id);
        }

        let ordered = self.nodes[parent as usize].rare().ranked_ordered;
        let ranked = self.nodes[parent as usize].ranked_children();
        self.placing(ranked.len());
        let mut best: Option<((i32, bool), NodeId)> = None;
        let mut tied = false;
        for &c in ranked {
            if c == child {
                continue;
            }
            let n = &self.nodes[c as usize];
            if !anchors(n) {
                continue;
            }
            let rank = n.stack_rank();
            if rank <= min_rank || max_rank.is_some_and(|hi| rank >= hi) {
                continue;
            }
            match best {
                None => {
                    best = Some((rank, n.id));
                    tied = false;
                }
                Some((b, _)) if rank < b => {
                    best = Some((rank, n.id));
                    tied = false;
                }
                Some((b, _)) if rank == b => {
                    tied = true;
                }
                _ => {}
            }
        }
        let (best_rank, best_id) = best?;
        if ordered || !tied {
            return Some(best_id);
        }
        self.ensure_ranked_order(parent);
        let ranked = self.nodes[parent as usize].ranked_children();
        for &c in ranked {
            if c == child {
                continue;
            }
            let n = &self.nodes[c as usize];
            if anchors(n) && n.stack_rank() == best_rank {
                return Some(n.id);
            }
        }
        None
    }

    /// Rebuilds `parent`'s `ranked_children` in sibling order in one linear
    /// pass over `parent.children`.
    pub(super) fn ensure_ranked_order(&mut self, parent: Key) {
        let len = self.nodes[parent as usize].children.len();
        self.placing(len);
        let cap = self.nodes[parent as usize].ranked_children().len();
        let mut ordered = Vec::with_capacity(cap);
        for &c in &self.nodes[parent as usize].children {
            if self.nodes[c as usize].stack_rank() != (0, false) {
                ordered.push(c);
            }
        }
        let rare = self.nodes[parent as usize].rare_mut();
        rare.ranked_children = ordered;
        rare.ranked_ordered = true;
    }

    /// Updates `parent.created_end` after `child` at `pos` becomes created.
    pub(super) fn note_created_child(&mut self, parent: Key, child: Key, pos: usize) {
        let c = &self.nodes[child as usize];
        if c.created && c.stack_rank() == (0, false) {
            let p = &mut self.nodes[parent as usize];
            p.created_end = p.created_end.max(pos as u32 + 1);
        }
    }

    /// Keeps `key`'s parent's [`Rare::ranked_children`] in sync with `key`'s
    /// current [`Node::stack_rank`].
    pub(super) fn sync_rank(&mut self, key: Key, hint_pos: Option<usize>) {
        self.hit_epoch += 1;
        let node = &self.nodes[key as usize];
        let parent = node.parent;
        if parent == NO_KEY {
            return;
        }
        let ranked = node.stack_rank() != (0, false);
        let created = node.created;
        if self.track_tree_order
            && !self.z_restacked
            && node.z_index != 0
            && !shared::is_lifted(node.z_index)
            && !node.decoration
        {
            // From now on the native order may differ from the tree's.
            self.z_restacked = true;
            self.tree_order_changed = true;
        }
        if ranked {
            let children_len = self.nodes[parent as usize].children.len();
            let at_tail = hint_pos.is_some_and(|p| p + 1 == children_len)
                || self.nodes[parent as usize].children.last() == Some(&key);
            let at_head = hint_pos == Some(0);
            let rare = self.nodes[parent as usize].rare_mut();
            if rare.ranked_children.contains(&key) {
                return;
            }
            if rare.ranked_children.is_empty() {
                rare.ranked_children.push(key);
                rare.ranked_ordered = true;
            } else if at_tail {
                rare.ranked_children.push(key);
            } else if at_head && rare.ranked_children.len() <= 32 {
                rare.ranked_children.insert(0, key);
            } else {
                rare.ranked_children.push(key);
                rare.ranked_ordered = false;
            }
        } else {
            self.remove_ranked_child(parent, key);
            if created {
                let p = &mut self.nodes[parent as usize];
                p.created_end = match hint_pos {
                    Some(pos) => p.created_end.max(pos as u32 + 1),
                    None => p.children.len() as u32,
                };
            }
        }
    }

    /// Removes `child` from `parent`'s [`Rare::ranked_children`] if present.
    pub(super) fn remove_ranked_child(&mut self, parent: Key, child: Key) {
        let Some(rare) = self.nodes[parent as usize].rare.as_deref_mut() else {
            return;
        };
        if rare.ranked_children.is_empty() {
            return;
        }
        self.hit_epoch += 1;
        let Some(rare) = self.nodes[parent as usize].rare.as_deref_mut() else {
            return;
        };
        if rare.ranked_children.last() == Some(&child) {
            rare.ranked_children.pop();
        } else if let Some(i) = rare.ranked_children.iter().position(|&c| c == child) {
            if rare.ranked_children.len() <= 64 {
                rare.ranked_children.remove(i);
            } else {
                rare.ranked_children.swap_remove(i);
                rare.ranked_ordered = false;
            }
        }
        if rare.ranked_children.is_empty() {
            rare.ranked_ordered = true;
        }
    }

    /// `key`'s `zIndex` changed: moves its native view among its siblings.
    pub(super) fn restack(&mut self, key: Key) {
        self.sync_rank(key, None);
        let node = &self.nodes[key as usize];
        let (parent, id) = (node.parent, node.id);
        if parent == NO_KEY
            || !node.created
            || node.layout.is_none()
            || node.inline
            || node.is_overlay()
        {
            return;
        }
        let p = &self.nodes[parent as usize];
        if !p.created || p.list.is_some() {
            return;
        }
        let parent_id = p.id;
        let before = self.native_before(parent, key);
        // Paint order changes, the tree's does not: a backend that takes Tab
        // in its native order needs the tree's again to correct it (#6276).
        self.tree_order_changed |= self.track_tree_order;
        self.mount.push(MountItem::Insert {
            parent: parent_id,
            child: id,
            before,
        });
    }

    /// `allowFontScaling` / `maxFontSizeMultiplier` changed on `key`.
    pub(super) fn font_settings_changed(&mut self, key: Key) {
        match self.nodes[key as usize].kind {
            Kind::Text => {
                self.mark_text_block(key);
                self.font_sized_changed(key);
            }
            Kind::Input => {
                self.measure_input(key);
                self.mark(key, dirty::INPUT);
            }
            _ => {}
        }
    }

    /// Where the child at `pos` among `parent`'s children goes among the
    /// children of `parent`'s layout node: before the layout node of the
    /// next sibling that has one (the layout node's children are those
    /// siblings', in order), or after them all. Looks at the siblings next
    /// to it and at the layout children near `pos`, not at every sibling
    /// before it: views inserted before the one after a list's rows, or
    /// before the first of a chat's messages, look at a few of them each.
    pub(super) fn layout_index_at(&self, parent: Key, pos: usize) -> u32 {
        let node = &self.nodes[parent as usize];
        let layout = node.layout.expect("block parent has layout");
        let next = node.children[pos + 1..]
            .iter()
            .inspect(|_| self.placing(1))
            .find_map(|&c| {
                let c = &self.nodes[c as usize];
                c.layout.filter(|_| !c.is_layout_root())
            });
        let index = match next {
            // As many layout children are before it as siblings with one
            // are: at most `pos`, fewer by those without one.
            Some(next) => match position_near(self.layout.children(layout), &next, pos) {
                Some((index, looked)) => {
                    self.placing(looked);
                    index
                }
                None => {
                    debug_assert!(false, "a sibling's layout node is its parent's child");
                    self.render_index(parent, pos) as usize
                }
            },
            None => self.layout.children_len(layout),
        };
        debug_assert!(
            pos + 1 != node.children.len() || index as u32 == self.rendering_before(parent, pos),
            "the layout node's children are its rendering children"
        );
        index as u32
    }

    /// The rendering siblings before `pos` among `parent`'s children,
    /// counted: what [`Self::layout_index_at`] finds without counting them.
    /// Looks at each of them ([`Components::placing_work`]).
    pub(super) fn render_index(&self, parent: Key, pos: usize) -> u32 {
        self.placing(pos);
        self.rendering_before(parent, pos)
    }

    /// [`Self::render_index`] uncounted, for the check of debug builds.
    pub(super) fn rendering_before(&self, parent: Key, pos: usize) -> u32 {
        self.nodes[parent as usize].children[..pos]
            .iter()
            .map(|&c| &self.nodes[c as usize])
            .filter(|c| c.layout.is_some() && !c.is_layout_root())
            .count() as u32
    }
}
