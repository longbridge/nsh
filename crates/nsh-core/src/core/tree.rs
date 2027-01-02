//! Inserting, detaching and releasing nodes.

use super::*;

impl<M: TextEngine> Core<M> {
    /// Puts loose run `child_id` in text block or span `parent` without a
    /// node when it is the only child there; false when it cannot.
    pub(super) fn fold_run(
        &mut self,
        parent: Key,
        parent_id: NodeId,
        child_id: NodeId,
        before: Option<NodeId>,
    ) -> bool {
        let node = &self.nodes[parent as usize];
        if before.is_some()
            || node.kind != Kind::Text
            || !node.children.is_empty()
            || self.folded.contains_key(&parent)
            || self.components.slot_hosts.contains_key(&parent_id)
        {
            return false;
        }
        let Some(run) = self.runs.get_mut(&child_id) else {
            return false;
        };
        // Moved from another block (no Remove first).
        let from = std::mem::replace(&mut run.block, parent);
        if from != NO_KEY {
            self.folded.remove(&from);
            self.mark_text_block(from);
        }
        self.folded.insert(parent, child_id);
        self.mark_text_block(parent);
        true
    }

    /// Takes run `id` out of its block, keeping it without a node.
    pub(super) fn unfold_run(&mut self, id: NodeId) {
        let Some(run) = self.runs.get_mut(&id) else {
            return;
        };
        let block = std::mem::replace(&mut run.block, NO_KEY);
        if block != NO_KEY {
            self.folded.remove(&block);
            self.mark_text_block(block);
        }
    }

    /// Warns, once per place (the component whose view it is in, else the
    /// view), that string `child` put in view `parent` is not shown: text
    /// shows in a `Text`. An empty string (a placeholder JS keeps) is
    /// fine.
    #[cfg(debug_assertions)]
    pub(super) fn warn_text_outside_text(&mut self, parent: Key, child: Key) {
        let text = self.nodes[child as usize].text.trim();
        if text.is_empty() {
            return;
        }
        let parent_id = self.nodes[parent as usize].id;
        let component = self.component_name_of(parent_id);
        let site: Box<str> = match component {
            Some(name) => name.into(),
            None => format!("view {parent_id}").into(),
        };
        if self.text_outside_warned.contains(&site) {
            return;
        }
        let text: String = text.chars().take(40).collect();
        match component {
            Some(name) => log::warn!(
                target: "js",
                "\"{text}\" in <{name}> is not shown: <{name}> puts its children in a view, and text shows only in a <Text> (`<Text>{text}</Text>`)"
            ),
            None => log::warn!(
                target: "js",
                "\"{text}\" in view {parent_id} is not shown: text shows only in a <Text> (`<Text>{text}</Text>`)"
            ),
        }
        self.text_outside_warned.insert(site);
    }

    /// Gives run `id` its node, in its block if it is in one (for any use
    /// other than holding text as a block's only child). Remove it from
    /// `runs` during allocation so the quota counts it only once, and
    /// restore it on failure so its block keeps its text.
    pub(super) fn materialize_run(&mut self, id: NodeId) -> Result<(), ApplyError> {
        let Some(run) = self.runs.remove(&id) else {
            return Ok(());
        };
        let key = match self.alloc(id, Kind::RawText) {
            Ok(key) => key,
            Err(e) => {
                self.runs.insert(id, run);
                return Err(e);
            }
        };
        self.nodes[key as usize].text = run.text;
        if run.block != NO_KEY {
            self.folded.remove(&run.block);
            let parent = self.nodes[run.block as usize].id;
            let _ = self.insert(parent, id, None);
        }
        Ok(())
    }

    /// The text of the run text block or span `key` holds without a node.
    pub(super) fn folded_text(&self, key: Key) -> Option<&str> {
        if self.folded.is_empty() {
            return None;
        }
        let id = self.folded.get(&key)?;
        self.runs.get(id).map(|r| r.text.as_str())
    }

    pub(super) fn insert(
        &mut self,
        parent_id: NodeId,
        child_id: NodeId,
        before: Option<NodeId>,
    ) -> Result<(), ApplyError> {
        self.insert_with_mode::<false>(parent_id, child_id, before)
    }

    /// Inserts a row of the active reorder batch. Its logical and layout
    /// child vectors already have their final order, so only the node-level
    /// work and the native move of an insert remain.
    pub(super) fn insert_in_reorder_batch(
        &mut self,
        parent_id: NodeId,
        child_id: NodeId,
        before: Option<NodeId>,
    ) -> Result<(), ApplyError> {
        // Applying the rows used to be one op each: culling still sees the
        // same kind of activity, though the vector moves are batched.
        self.cull_epoch += 1;
        if let Ok(parent) = self.key(parent_id) {
            self.invalidate_column(parent);
        }
        self.insert_with_mode::<true>(parent_id, child_id, before)?;
        // Its corners follow its new parent's, as applying an Insert op does.
        if let Ok(key) = self.key(child_id)
            && self.nodes[key as usize].rare().parent_corners
        {
            self.mark(key, dirty::VIEW);
        }
        Ok(())
    }

    /// Replaces an uncreated `RowPlaceholder` node (`old_id`) in `parent_id`
    /// with a single detached node (`new_id`) at the same slot in both
    /// `parent.children` and `layout.children` in O(1), without shifting child
    /// vectors or deferring a detach compaction. Returns `false` when any
    /// precondition does not hold so the caller falls back to general insert
    /// and release.
    pub(super) fn replace_placeholder_node_in_place(
        &mut self,
        parent_id: NodeId,
        old_id: NodeId,
        new_id: NodeId,
        slot: usize,
        parent_offset: &mut usize,
    ) -> bool {
        let (Ok(parent), Ok(old_key), Ok(new_key)) =
            (self.key(parent_id), self.key(old_id), self.key(new_id))
        else {
            return false;
        };
        if old_key == self.root || new_key == self.root {
            return false;
        }
        self.flush_detached_node(parent);
        if (!self.runs.is_empty() || !self.folded.is_empty())
            && (self.folded.contains_key(&parent)
                || self.runs.contains_key(&old_id)
                || self.runs.contains_key(&new_id))
        {
            return false;
        }
        let parent_layout = {
            let p = &self.nodes[parent as usize];
            if p.kind == Kind::Text
                || p.list.is_some()
                || p.rare().shader.as_ref().is_some_and(|s| {
                    matches!(
                        s.role,
                        crate::shader::ShaderRole::Screen
                            | crate::shader::ShaderRole::ScreenTransition
                    )
                })
            {
                return false;
            }
            let Some(layout) = p.layout else {
                return false;
            };
            layout
        };
        let old_layout = {
            let old = &self.nodes[old_key as usize];
            if old.parent != parent
                || !old.placeholder
                || old.kind != Kind::View
                || old.created
                || old.inline
                || old.is_layout_root()
                || old.is_overlay()
                || old.stack_rank() != (0, false)
                || !old.children.is_empty()
                || old.rare.is_some()
                || old.root.is_some()
                || old.scroll.is_some()
                || old.list.is_some()
                || old.input.is_some()
                || old.class_props.is_some()
                || old.reads_ch
                || old.states != 0
                || old.positional.has(Positional::PLACEMENT)
            {
                return false;
            }
            let Some(layout) = old.layout else {
                return false;
            };
            layout
        };
        let new_layout = {
            let new = &self.nodes[new_key as usize];
            if new.parent != NO_KEY
                || new.created
                || new.inline
                || new.is_layout_root()
                || new.is_overlay()
                || new.stack_rank() != (0, false)
                || matches!(
                    new.kind,
                    Kind::InputAccessory | Kind::HeaderItem | Kind::Modal | Kind::RawText
                )
            {
                return false;
            }
            let Some(layout) = new.layout else {
                return false;
            };
            layout
        };
        let Some(depth) = self.depth_outside(new_key, parent) else {
            return false;
        };
        let max = MAX_TREE_DEPTH as u32;
        if depth + self.nodes[new_key as usize].height > max
            && depth + self.count_heights(new_key) > max
        {
            return false;
        }
        let pos = {
            let children = &self.nodes[parent as usize].children;
            let hint = slot.saturating_add(*parent_offset);
            if children.get(hint) == Some(&old_key) {
                hint
            } else if let Some((found, looked)) = position_from_ends(children, &old_key) {
                self.placing(looked);
                *parent_offset = found.saturating_sub(slot);
                found
            } else {
                return false;
            }
        };
        let layout_pos = {
            let layout_children = self.layout.children(parent_layout);
            if layout_children.get(pos) == Some(&old_layout) {
                pos
            } else if let Some((found, looked)) = position_near(layout_children, &old_layout, pos) {
                self.placing(looked);
                found
            } else {
                return false;
            }
        };

        // Tear down the replaced placeholder without deferring a detach pass.
        let old = &self.nodes[old_key as usize];
        debug_assert!(self.is_element_child(old_key));
        debug_assert_eq!(old.subtree_overlays, 0);
        let old_watched = old.overlay_watched;
        let old_spaced = old.spaced();
        let old_u = old.unreclaimable_count as i32;
        let old_n = old.reclaim_nodes as i32;
        if old.row_asked && self.take_placeholder_from_earlier_commit(old_id) {
            self.resize_settling = true;
        }
        if !self.shared.views.is_empty() {
            self.shared_leaving(old_key);
        }
        if !self.shared.returned.is_empty() {
            self.hero_marks_spent(old_key);
        }
        if !self.pictured.is_empty() {
            self.unlinked_from.push(parent_id);
        }
        if !self.overlay_state.tooltips.is_empty() {
            self.tooltip_released(old_id);
        }
        if !self.shared.views.is_empty()
            || !self.shared.zooming.is_empty()
            || !self.shared.lifted.is_empty()
            || !self.shared.heroes.is_empty()
            || !self.shared.returned.is_empty()
            || !self.shared.scopes.is_empty()
        {
            self.shared_released(old_key);
        }
        if !self.relators.is_empty() {
            self.release_relator(old_key);
        }
        if self
            .shared_passes
            .as_ref()
            .is_some_and(|(k, ..)| *k == old_key)
        {
            self.shared_passes = None;
        }
        let anchored = self.has_explicit_anchors();
        if old_watched != 0 || anchored {
            self.release_overlay_listeners(old_id, old_watched);
        }
        self.rust_rows.remove(&old_id);
        self.group_readers_linked(old_key, false);
        self.anchor_path_changed(old_key);
        self.nodes[old_key as usize].parent = NO_KEY;

        // Swap the slot in place in both logical and layout child vectors.
        self.cull_epoch += 1;
        self.invalidate_column(parent);
        self.selected_texts_changed(parent);
        self.nodes[parent as usize].children[pos] = new_key;
        let styled_dark = self.styled_dark(new_key);
        let new = &mut self.nodes[new_key as usize];
        new.parent = parent;
        let marked = new.positional.has(Positional::PLACEMENT);
        // The row is new; an element that came into it may not be.
        let scale_watched = new.overlay_watched & overlay::watch::SCALE != 0;
        self.note_arrival(parent, marked);
        if scale_watched {
            self.scale_watched_linked(new_key);
        }
        self.drag_inserted(parent, new_key, NO_KEY);
        let group_readers = self.group_readers_linked(new_key, true);
        self.layout
            .replace_child_at_index(parent_layout, layout_pos, old_layout, new_layout);
        self.needs_layout = true;

        let _ = self.nodes.remove(old_key as usize);
        self.tab_beside.released(old_key, old_id);
        self.slots.remove(old_id as usize);
        self.layout.remove(old_layout);
        self.components.owners.remove(&old_id);
        self.forget_node_extras(old_id, true);

        // Apply the new child's attachment bookkeeping (mirroring `insert_with_mode`).
        self.set_hidden_in_text(new_key, false);
        if let Some(retags) = self.retags.as_deref_mut() {
            retags.invalidate_parent(parent);
        }
        let new = &self.nodes[new_key as usize];
        let child_overlays = new.subtree_overlays;
        let more_u = new.unreclaimable_count as i32 - old_u;
        let more_n = new.reclaim_nodes as i32 - old_n;
        if child_overlays > 0 {
            self.adjust_subtree_overlays(parent, child_overlays as i32);
            self.queue_subtree_overlays(new_key);
        }
        if more_u != 0 || more_n != 0 {
            self.adjust_reclaim_ancestors(parent, more_u, more_n);
        }
        if self.modal_count > 0 {
            self.modals_dirty = true;
            if !self.overlay_state.shown_overlays.is_empty() {
                self.dirty_overlay_watch();
            }
        }
        if anchored {
            self.note_explicit_anchor_id(new_id, false);
        }
        self.raise_heights(new_key);
        self.key_content_changed(parent);
        self.sync_rank(new_key, Some(pos));
        self.tree_order_changed |= self.track_tree_order;
        self.tab_places_stale = true;
        if self.nodes[new_key as usize].states & crate::tailwind::state::FOCUS_WITHIN != 0 {
            self.focus_moved = true;
        }
        if self.ch_readers > 0 {
            self.ch_changed(new_key);
        }
        if self.font_sized_readers > 0 {
            self.font_sized_changed(new_key);
        }
        self.status_bars_moved |= !self.status_bar_nodes.is_empty();
        self.outer_moved |= !self.parent_lists.is_empty() && self.may_hold_page_list(new_key);
        self.sticky_changed |= !self.sticky_nodes.is_empty();
        // In a settled list the row takes the margin its placeholder had;
        // otherwise spacing is looked at with the siblings that moved.
        let list = &self.nodes[parent as usize];
        let spaces = list.class_props.as_ref().is_some_and(|p| p.space.is_some());
        let settled = !list.positional.has(Positional::SPACING)
            && !list.positional.has(Positional::QUEUED)
            && !self.nodes[new_key as usize].spaced()
            && (!spaces || self.is_element_child(new_key));
        if !settled {
            self.queue_spacing(parent, new_key, None);
        }
        let position = self.child_replaced_in_place(parent, old_key, new_key, pos);
        // Once linked, any class resolution sees the new direction, groups
        // and containers together. Descendants still need their own updates.
        let mut styled = self.update_direction(new_key);
        self.window_scheme_moved(new_key, styled_dark);
        if self.nodes[parent as usize]
            .rare()
            .child_perspective
            .is_some()
        {
            self.mark(new_key, dirty::VIEW | dirty::ANIMATION);
        }
        self.take_from(new_key, parent);
        if group_readers {
            styled |= self.groups_changed(new_key, parent, styled);
        }
        if !self.containers.is_empty() || self.left_containers > 0 {
            styled |= self.container_moved(new_key, NO_KEY, styled);
        }
        if settled && old_spaced && !styled {
            self.restyle(new_key);
            styled = true;
        }
        if let Some(bits) = position {
            self.apply_position(new_key, bits, styled);
        }
        if self.pointer_none_classes > 0 {
            self.pointer_events_moved(parent);
        }
        if self.nodes[parent as usize].created
            && !{
                let scope = self.cull_scope(parent);
                self.hold_back(scope, new_key)
            }
        {
            self.ensure_created(new_key);
            self.note_created_child(parent, new_key, pos);
            let before = self.native_before_at(parent, new_key, pos);
            self.mount.push(MountItem::Insert {
                parent: parent_id,
                child: new_id,
                before,
            });
            if let Some(root) = self.nodes[new_key as usize].root.as_mut() {
                root.held = false;
            }
        }
        if self.nodes[new_key as usize].rare().parent_corners {
            self.mark(new_key, dirty::VIEW);
        }
        true
    }

    pub(super) fn insert_with_mode<const IN_REORDER_BATCH: bool>(
        &mut self,
        parent_id: NodeId,
        child_id: NodeId,
        before: Option<NodeId>,
    ) -> Result<(), ApplyError> {
        let parent = self.key(parent_id)?;
        self.flush_detached_node(parent);
        if !self.runs.is_empty() || !self.folded.is_empty() {
            if self.fold_run(parent, parent_id, child_id, before) {
                return Ok(());
            }
            self.materialize_run(child_id)?;
            if let Some(b) = before {
                self.materialize_run(b)?;
            }
            if let Some(&run) = self.folded.get(&parent) {
                self.materialize_run(run)?;
            }
        }
        let child = self.key(child_id)?;
        let node = &self.nodes[child as usize];
        let (child_kind, old_parent) = (node.kind, node.parent);
        // A page pushed in this commit may grow its heroes out of the page
        // below (`pair_heroes`); its `animation` may come after.
        if child_kind == Kind::Screen {
            self.shared.pushed.push(child);
        }
        // A hero page put back with a view it is in looks for its links.
        if !self.shared.hero_detached.is_empty() {
            self.hero_pages_inserted();
        }
        // A source put back (or moved here) may be one again.
        if !self.shared.heroes.is_empty() {
            self.hero_source_inserted(child);
        }
        if old_parent != NO_KEY {
            self.input_bar_moves(child);
            self.note_move(old_parent, parent);
        }
        let styled_dark = self.styled_dark(child);
        let mut before = before.map(|b| self.key(b)).transpose()?;
        // Appended below the built-in bar, which stays on top.
        if before.is_none()
            && let Some((bar, _)) = self.nodes[parent as usize]
                .scroll
                .as_ref()
                .and_then(|s| s.bar.as_ref())
            && let Ok(bar) = self.key(*bar)
            && bar != child
        {
            before = Some(bar);
        }
        self.selected_texts_changed(parent);
        let Some(depth) = self
            .depth_outside(child, parent)
            .filter(|_| child != self.root)
        else {
            return Err(ApplyError::Cycle(child_id));
        };
        let max = MAX_TREE_DEPTH as u32;
        if depth + self.nodes[child as usize].height > max {
            // What left the child since may have made it shallower.
            if depth + self.count_heights(child) > max {
                return Err(ApplyError::TooDeep(MAX_TREE_DEPTH));
            }
        }
        if self.nodes[parent as usize]
            .rare()
            .shader
            .as_ref()
            .is_some_and(|s| {
                matches!(
                    s.role,
                    crate::shader::ShaderRole::Screen | crate::shader::ShaderRole::ScreenTransition
                )
            })
        {
            // It takes no space, so a child lays out in nothing: the
            // surface is what it draws through.
            log::warn!(
                target: "js",
                "node {child_id} in screen effect {parent_id}: a screen effect or transition has no children"
            );
        }
        if let Some(b) = before
            && (b == child || self.nodes[b as usize].parent != parent)
        {
            return Err(ApplyError::BadAnchor(self.nodes[b as usize].id));
        }

        // Detach from the current position. A native view that stays visible
        // is moved by the insert below, so only emit a remove when the new
        // parent has no native view.
        let parent_created = self.nodes[parent as usize].created;
        // A modal moving into a hidden view leaves its native place below
        // (`hold_hidden_modal`): whether it has one to leave.
        debug_assert_eq!(old_parent, self.nodes[child as usize].parent);
        let was_attached = old_parent != NO_KEY
            && child_kind == Kind::Modal
            && self.nodes[child as usize].created
            && self.nodes[old_parent as usize].created
            && !self.nodes[child as usize]
                .root
                .as_ref()
                .is_some_and(|r| r.held);
        self.list_motion.taken_from = None;
        if old_parent != NO_KEY {
            if old_parent != parent {
                self.anchor_path_changed(child);
            }
            self.unlink_inner(
                child,
                !parent_created,
                IN_REORDER_BATCH,
                old_parent != parent,
            );
        }
        if (self.tab_beside).misses_moves(!self.placeholders.is_empty()) {
            self.tab_beside_put(child, parent, old_parent != NO_KEY);
        }

        let p = &self.nodes[parent as usize];
        // Inside a block or a span (not inside an attachment: its children
        // are its own layout's).
        let inline = p.kind == Kind::Text && !self.nodes[child as usize].fixed_view;
        // A string in a view shows nothing: said in debug builds, where
        // it is cheap to look, never in a release.
        #[cfg(debug_assertions)]
        if matches!(p.kind, Kind::View | Kind::Scroll | Kind::Cell) && child_kind == Kind::RawText {
            self.warn_text_outside_text(parent, child);
        }
        let p = &self.nodes[parent as usize];
        let pos = if IN_REORDER_BATCH {
            let batch = self.reorder_batch.as_ref().expect("reorder batch");
            debug_assert_eq!(batch.parent, parent);
            *batch.positions.get(&child).expect("batched reorder child")
        } else {
            match before {
                Some(b) => {
                    let (pos, looked) =
                        position_from_ends(&p.children, &b).expect("anchor is a child");
                    self.placing(looked);
                    pos
                }
                None => p.children.len(),
            }
        };
        self.set_inline(child, inline);
        if !inline {
            // An attachment hidden with its span leaves the text: shown
            // where it goes (in a text, its block decides again).
            self.set_hidden_in_text(child, false);
        }
        let node = &mut self.nodes[child as usize];
        node.parent = parent;
        // Among its siblings it shows at the scale it did.
        let scale_watched =
            old_parent != parent && node.overlay_watched & overlay::watch::SCALE != 0;
        if old_parent == NO_KEY {
            let marked = node.positional.has(Positional::PLACEMENT);
            self.note_arrival(parent, marked);
        }
        if scale_watched {
            self.scale_watched_linked(child);
        }
        self.drag_inserted(parent, child, old_parent);
        self.group_readers_linked(child, true);
        if child_kind == Kind::Overlay {
            // Its logical parent changed: find its keyboard override again.
            self.key_ancestry_dirty = true;
        }
        let prev_last = if self.nodes[parent as usize]
            .class_props
            .as_ref()
            .is_some_and(|p| p.space.is_some())
        {
            self.nodes[parent as usize]
                .children
                .iter()
                .rev()
                .copied()
                .find(|&c| self.is_element_child(c))
        } else {
            None
        };
        let is_tail_append = !IN_REORDER_BATCH
            && before.is_none()
            && old_parent != parent
            && !self.nodes[parent as usize].detached_children;
        if !IN_REORDER_BATCH {
            let child_created_rank0 = {
                let c = &self.nodes[child as usize];
                c.created && c.stack_rank() == (0, false)
            };
            self.shifting(self.nodes[parent as usize].children.len() - pos);
            let p = &mut self.nodes[parent as usize];
            p.children.insert(pos, child);
            if pos < p.created_end as usize {
                p.created_end = p.created_end.saturating_add(1);
            }
            if child_created_rank0 {
                p.created_end = p.created_end.max(pos as u32 + 1);
            }
            if let Some(retags) = self.retags.as_deref_mut() {
                retags.invalidate_parent(parent);
            }
            self.invalidate_column(parent);
        }
        if !is_tail_append
            && self.nodes[parent as usize]
                .positional
                .has(Positional::CHILDREN)
        {
            self.positional_parents.remove(&parent);
        }
        let child_overlays = self.nodes[child as usize].subtree_overlays;
        if child_overlays > 0 {
            self.adjust_subtree_overlays(parent, child_overlays as i32);
            self.queue_subtree_overlays(child);
            if inline || old_parent != NO_KEY {
                self.dirty_overlay_hints();
            }
        } else if inline && !self.overlay_state.explicit_anchors.is_empty() {
            self.dirty_overlay_hints();
        }
        // As `opaque_overlay` tells.
        let c = &self.nodes[child as usize];
        if c.created || !c.is_overlay() {
            let (u, n) = (c.unreclaimable_count as i32, c.reclaim_nodes as i32);
            self.adjust_reclaim_ancestors(parent, u, n);
        }
        if self.modal_count > 0 {
            self.modals_dirty = true;
            if child_kind == Kind::Modal || !self.overlay_state.shown_overlays.is_empty() {
                self.dirty_overlay_watch();
            }
        }
        self.raise_heights(child);
        self.key_content_changed(parent);
        self.sync_rank(child, Some(pos));
        self.tree_order_changed |= self.track_tree_order;
        self.tab_places_stale = true;
        if self.nodes[child as usize].states & crate::tailwind::state::FOCUS_WITHIN != 0 {
            // The focus moved with it: the views around it now.
            self.focus_moved = true;
        }
        self.ch_changed(child);
        self.font_sized_changed(child);
        self.status_bars_moved |= !self.status_bar_nodes.is_empty();
        self.outer_moved |= !self.parent_lists.is_empty() && self.may_hold_page_list(child);
        self.sticky_changed |= !self.sticky_nodes.is_empty();
        self.update_direction(child);
        self.window_scheme_moved(child, styled_dark);
        if self.nodes[parent as usize]
            .rare()
            .child_perspective
            .is_some()
        {
            self.mark(child, dirty::VIEW | dirty::ANIMATION);
        }
        // It takes what the views here pass on, as CSS styles a node where
        // it is: what differs from what it took where it was is made again.
        self.take_from(child, parent);
        self.groups_changed(child, parent, false);
        if !self.containers.is_empty() || self.left_containers > 0 {
            self.container_moved(child, old_parent, false);
        }
        let child_node = &self.nodes[child as usize];
        if child_node
            .classes
            .as_ref()
            .is_some_and(|c| c.deps() & crate::tailwind::deps::POSITION != 0)
            // A view passing its position on reads it for its children.
            || (child_node.positional.has(Positional::PASS)
                && child_node.positional.has(Positional::CHILDREN))
        {
            self.reads_positions(parent);
        }
        if self.nodes[parent as usize]
            .positional
            .has(Positional::CHILDREN)
        {
            self.queue_positions(parent);
        }
        self.queue_spacing(parent, child, prev_last);
        if self.pointer_none_classes > 0 {
            self.pointer_events_moved(parent);
        }

        if inline {
            if self.nodes[child as usize].placeholder {
                self.ask_row(child);
            }
            self.mark_text_block(parent);
            return Ok(());
        }
        // A cell joining a list: register its slot and derive its style
        // from the list orientation.
        if self.nodes[parent as usize].list.is_some() {
            if let Some(slot) = self.nodes[child as usize].slot {
                self.nodes[parent as usize]
                    .list
                    .as_mut()
                    .expect("list")
                    .add_slot_cell(slot, child);
            }
            self.sync_layout_style(child);
        }
        if child_kind == Kind::InputAccessory {
            self.accessory_attached(child, true);
        }
        if child_kind == Kind::HeaderItem {
            self.mark(parent, dirty::SCREEN);
        }
        if let Some(child_layout) = self.nodes[child as usize].layout {
            // List cells, screens, modals and header items stay independent
            // layout roots.
            if !IN_REORDER_BATCH
                && self.nodes[parent as usize].list.is_none()
                && !self.nodes[child as usize].is_layout_root()
            {
                let index = self.layout_index_at(parent, pos);
                let parent_layout = self.nodes[parent as usize]
                    .layout
                    .expect("block parent has layout");
                self.layout
                    .insert_child_at_index(parent_layout, index as usize, child_layout);
            }
            self.needs_layout = true;
            // A dialog opening in content a scroll view has not made yet
            // makes the views around it: it shows over everything.
            let parent_created = parent_created
                || (child_kind == Kind::Modal
                    && self.nodes[parent as usize].culled
                    && self.uncull(parent));
            // An overlay's native view goes to its root view
            // (`sync_overlays`).
            if parent_created
                && !self.nodes[child as usize].is_overlay()
                && !self.hold_back_in(parent, child)
            {
                // By the nodes' own ids (the ops may name an alias).
                let id = self.nodes[child as usize].id;
                if self.ensure_created(child) && old_parent == NO_KEY {
                    self.put_back.push(id);
                }
                self.note_created_child(parent, child, pos);
                if child_kind == Kind::Modal && self.hold_hidden_modal(child) {
                    if was_attached {
                        self.mount.push(MountItem::Remove { id });
                    }
                    return Ok(());
                }
                let before = self.native_before_at(parent, child, pos);
                self.mount.push(MountItem::Insert {
                    parent: self.nodes[parent as usize].id,
                    child: id,
                    before,
                });
                if let Some(root) = self.nodes[child as usize].root.as_mut() {
                    root.held = false;
                }
            }
        }
        let mut keys = self.components.executor.keys.borrow_mut();
        if keys.has_tracked_hosts()
            && (!self.nodes[child as usize].children.is_empty()
                || keys.tracks_host(self.nodes[child as usize].id))
        {
            keys.tree_changed = true;
        }
        Ok(())
    }

    /// Detaches `key` from its parent (Remove op).
    pub(super) fn detach(&mut self, key: Key) {
        self.detach_from_view(key, true);
    }

    /// [`Self::detach`], out of the native view it is in too when
    /// `emit_remove`.
    pub(super) fn detach_from_view(&mut self, key: Key, emit_remove: bool) {
        let old_parent = self.nodes[key as usize].parent;
        self.input_bar_moves(key);
        self.unlink(key, emit_remove);
        if (!self.containers.is_empty() || self.left_containers > 0) && old_parent != NO_KEY {
            self.container_detached(key, old_parent);
        }
        let mut keys = self.components.executor.keys.borrow_mut();
        if keys.has_tracked_hosts()
            && (!self.nodes[key as usize].children.is_empty()
                || keys.tracks_host(self.nodes[key as usize].id))
        {
            keys.tree_changed = true;
        }
    }

    /// A multiline input with a built-in bar beside it leaves its place:
    /// the bar goes, and is made again beside it where it goes.
    pub(super) fn input_bar_moves(&mut self, key: Key) {
        let node = &self.nodes[key as usize];
        if node.input.as_ref().is_some_and(|i| i.bar.is_some()) {
            self.release_scrollbar(key);
            self.scrollbars_pending.push(key);
        }
    }

    /// Unlinks `key` from its parent's children, layout and (optionally)
    /// native hierarchy.
    pub(super) fn unlink(&mut self, key: Key, emit_remove: bool) {
        // Stacks read the leaving page's animation. Send a pending change
        // before Remove or Delete, while its header and zoom source are
        // still attached. The regular dirty pass may find the page gone.
        let node = &self.nodes[key as usize];
        if node.created && node.dirty & dirty::SCREEN_ANIMATION != 0 {
            self.flush_detached_node(key);
            self.emit_screen_config(key);
            self.nodes[key as usize].dirty &= !(dirty::SCREEN | dirty::SCREEN_ANIMATION);
        }
        self.note_departure(key);
        if !self.lists.is_empty() {
            self.note_taken_out(key);
        }
        self.anchor_path_changed(key);
        if self.tab_beside.watches() && !self.tab_beside.kept.is_empty() {
            self.tab_beside_left(key);
        }
        self.unlink_inner(key, emit_remove, false, true)
    }

    pub(super) fn unlink_inner(
        &mut self,
        key: Key,
        emit_remove: bool,
        in_reorder_batch: bool,
        can_defer: bool,
    ) {
        /// Minimum child count before non-tail detaches defer vector compaction
        /// to one linear `retain` pass ([`Self::flush_detached_node`]).
        const DETACH_DEFER_MIN: usize = 32;

        // Where the shared elements it takes away show, while it does.
        if !self.shared.views.is_empty() {
            self.shared_leaving(key);
        }
        if !self.shared.returned.is_empty() {
            self.hero_marks_spent(key);
        }
        if self.nodes[key as usize].kind == Kind::Modal && self.nodes[key as usize].created {
            self.restoring_modal_focus = true;
        }
        let parent = self.nodes[key as usize].parent;
        self.selected_texts_changed(parent);
        let kind = self.nodes[key as usize].kind;
        let ranked = self.nodes[key as usize].stack_rank() != (0, false);
        let defer = !in_reorder_batch && can_defer && {
            let p = &self.nodes[parent as usize];
            p.list.is_none()
                && (p.detached_children
                    || (p.children.len() > DETACH_DEFER_MIN && p.children.last() != Some(&key)))
        };
        if !in_reorder_batch {
            if defer {
                let p = &mut self.nodes[parent as usize];
                if !p.detached_children {
                    p.detached_children = true;
                    self.detached_parents.push(parent);
                }
            } else {
                let p = &mut self.nodes[parent as usize];
                if p.children.last() == Some(&key) {
                    p.children.pop();
                    p.created_end = p.created_end.min(p.children.len() as u32);
                } else {
                    let (pos, _) = position_from_ends(&p.children, &key).expect("child of parent");
                    p.children.remove(pos);
                    if pos < p.created_end as usize {
                        p.created_end -= 1;
                    }
                }
                if ranked {
                    self.remove_ranked_child(parent, key);
                }
                if let Some(retags) = self.retags.as_deref_mut() {
                    retags.invalidate_parent(parent);
                }
            }
            self.invalidate_column(parent);
        }
        self.key_content_changed(parent);
        self.tree_order_changed |= self.track_tree_order;
        self.tab_places_stale = true;
        if let Some(list) = self.nodes[parent as usize].list.as_mut() {
            list.remove_cell(key);
        }
        if self.nodes[parent as usize]
            .positional
            .has(Positional::CHILDREN)
        {
            self.positional_parents.remove(&parent);
            self.queue_positions(parent);
        }
        let child_overlays = self.nodes[key as usize].subtree_overlays;
        if child_overlays > 0 {
            self.adjust_subtree_overlays(parent, -(child_overlays as i32));
        }
        if !self.opaque_overlay(key) {
            let (u, n) = {
                let c = &self.nodes[key as usize];
                (c.unreclaimable_count as i32, c.reclaim_nodes as i32)
            };
            self.adjust_reclaim_ancestors(parent, -u, -n);
        }
        let was_inline = self.nodes[key as usize].inline;
        self.group_readers_linked(key, false);
        // Not deferred, it is put back at once, and that says what changed.
        if can_defer && self.nodes[key as usize].overlay_watched & overlay::watch::SCALE != 0 {
            self.scale_watched_moves(key, self.scale_place(key));
        }
        if !self.window_schemes.is_empty() {
            self.taking_out(key);
        }
        self.nodes[key as usize].parent = NO_KEY;
        if child_overlays > 0 {
            self.queue_subtree_overlays(key);
        } else if was_inline && !self.overlay_state.explicit_anchors.is_empty() {
            self.dirty_overlay_hints();
        }
        if self.modal_count > 0 {
            self.modals_dirty = true;
            if kind == Kind::Modal || !self.overlay_state.shown_overlays.is_empty() {
                self.dirty_overlay_watch();
            }
        }
        if self.nodes[key as usize].states & crate::tailwind::state::FOCUS_WITHIN != 0 {
            // The focus left the views around it with it.
            self.focus_moved = true;
        }
        if self.nodes[parent as usize]
            .rare()
            .child_perspective
            .is_some()
        {
            // Without the perspective wherever it goes next.
            self.mark(key, dirty::VIEW | dirty::ANIMATION);
        }
        if !defer {
            self.queue_spacing(parent, NO_KEY, None);
        }
        if self.pointer_none_classes > 0 {
            self.pointer_events_left(parent, key);
        }
        self.groups_changed(key, parent, false);
        self.status_bars_moved |= !self.status_bar_nodes.is_empty();
        self.outer_moved |= !self.parent_lists.is_empty() && self.may_hold_page_list(key);
        self.sticky_changed |= !self.sticky_nodes.is_empty();
        if !self.pictured.is_empty() {
            self.unlinked_from.push(self.nodes[parent as usize].id);
        }
        let node = &self.nodes[key as usize];
        let (inline, layout, created, id) = (node.inline, node.layout, node.created, node.id);
        // Replaced by its row, of another size: the scroll views keep what
        // they show in place (`resize_anchor.rs`) when the placeholder was
        // committed in an earlier batch.
        if node.row_asked && self.take_placeholder_from_earlier_commit(id) {
            self.resize_settling = true;
        }
        if inline {
            self.mark_text_block(parent);
            return;
        }
        if kind == Kind::InputAccessory {
            self.accessory_attached(key, false);
        }
        if kind == Kind::HeaderItem {
            self.mark(parent, dirty::SCREEN);
        }
        if let Some(layout) = layout {
            if !in_reorder_batch
                && self.nodes[parent as usize].list.is_none()
                && !self.nodes[key as usize].is_layout_root()
            {
                let parent_layout = self.nodes[parent as usize]
                    .layout
                    .expect("block parent has layout");
                if defer {
                    self.layout.detach_child_deferred(parent_layout, layout);
                } else {
                    self.layout.remove_child(parent_layout, layout);
                }
            }
            self.needs_layout = true;
            // A held modal's native view is off already.
            let held = self.nodes[key as usize]
                .root
                .as_mut()
                .is_some_and(|r| std::mem::take(&mut r.held));
            if emit_remove
                && created
                && !held
                && self.nodes[parent as usize].created
                && !self.nodes[key as usize].is_overlay()
            {
                self.mount.push(MountItem::Remove { id });
                self.note_restructured(parent);
            }
        }
    }

    /// Whether `c`, listed in `parent`'s children, is still its child. Until
    /// [`Self::flush_detached_node`] compacts them, a deferred detach
    /// ([`Self::unlink_inner`]) leaves the entries of children taken out,
    /// or released (their keys freed), in the list: walks over the children
    /// that can run before that flush (while Remove / Release / Create ops
    /// are applied) skip them.
    pub(super) fn own_child(&self, parent: Key, c: Key) -> bool {
        self.nodes
            .get(c as usize)
            .is_some_and(|n| n.parent == parent)
    }

    /// Compacts `parent`'s logical, ranked, and layout child vectors after
    /// deferred detaches in one linear pass.
    pub(super) fn flush_detached_node(&mut self, parent: Key) {
        let Some(node) = self.nodes.get_mut(parent as usize) else {
            return;
        };
        if !node.detached_children {
            return;
        }
        node.detached_children = false;
        self.forget_child_order(parent);
        let node = &mut self.nodes[parent as usize];
        let layout = node.layout;
        let mut children = std::mem::take(&mut node.children);
        let mut kept = 0u32;
        let mut created_end = 0u32;
        children.retain(|&c| {
            if let Some(n) = self.nodes.get(c as usize)
                && n.parent == parent
            {
                kept += 1;
                if n.created && n.stack_rank() == (0, false) {
                    created_end = kept;
                }
                true
            } else {
                false
            }
        });
        let node = &mut self.nodes[parent as usize];
        node.children = children;
        node.created_end = created_end;
        if let Some(rare) = node.rare.as_deref_mut()
            && !rare.ranked_children.is_empty()
        {
            let mut ranked = std::mem::take(&mut rare.ranked_children);
            ranked.retain(|&c| {
                self.nodes
                    .get(c as usize)
                    .is_some_and(|n| n.parent == parent && n.stack_rank() != (0, false))
            });
            let rare = self.nodes[parent as usize]
                .rare
                .as_deref_mut()
                .expect("rare");
            if ranked.is_empty() {
                rare.ranked_ordered = true;
            }
            rare.ranked_children = ranked;
        }
        self.hit_epoch += 1;
        if let Some(parent_layout) = layout {
            self.layout.flush_detached(parent_layout);
        }
        if let Some(retags) = self.retags.as_deref_mut() {
            retags.invalidate_parent(parent);
        }
        self.queue_spacing(parent, NO_KEY, None);
    }

    /// Compacts all parents with deferred detaches.
    pub(super) fn flush_detached_all(&mut self) {
        if self.detached_parents.is_empty() {
            return;
        }
        let mut parents = std::mem::take(&mut self.detached_parents);
        for parent in parents.drain(..) {
            self.flush_detached_node(parent);
        }
        self.detached_parents = parents;
    }

    /// A page's or dialog's `statusBar`: changed in place while the node
    /// is in the tree (so it keeps its place among the others); its entry
    /// is added or removed by [`Core::sync_status_bars`].
    pub(super) fn set_status_bar(&mut self, key: Key, setting: Option<crate::StatusBarSetting>) {
        let Some(root) = self.nodes[key as usize].root.as_mut() else {
            return;
        };
        root.status_bar = setting;
        self.status_bar_changed(key);
    }

    /// A page's or dialog's `systemBarsHidden`, in the same entry as its
    /// `statusBar` ([`Core::set_status_bar`]).
    pub(super) fn set_system_bars_hidden(&mut self, key: Key, hidden: Option<bool>) {
        let Some(root) = self.nodes[key as usize].root.as_mut() else {
            return;
        };
        root.system_bars_hidden = hidden;
        self.status_bar_changed(key);
    }

    /// The entry of `key`'s `statusBar` and `systemBarsHidden` follows them:
    /// one while either is set.
    fn status_bar_changed(&mut self, key: Key) {
        let Some(root) = self.nodes[key as usize].root.as_mut() else {
            return;
        };
        let (setting, hidden) = (root.status_bar, root.system_bars_hidden);
        let set = (setting.is_some() || hidden.is_some()).then(|| setting.unwrap_or_default());
        let entry = root.status_bar_entry;
        match (set, entry) {
            (Some(s), Some(e)) => self.components.status_bars.set(e, s, hidden),
            (Some(_), None) => {
                if !self.status_bar_nodes.contains(&key) {
                    self.status_bar_nodes.push(key);
                }
                self.status_bars_moved = true;
            }
            (None, entry) => {
                if let Some(e) = entry {
                    self.components.status_bars.remove(e);
                    if let Some(root) = self.nodes[key as usize].root.as_mut() {
                        root.status_bar_entry = None;
                    }
                }
                self.status_bar_nodes.retain(|&k| k != key);
            }
        }
    }

    /// The `statusBar` of each screen and modal in the tree has an entry,
    /// added in the order they got their setting; the others have none
    /// (once per commit, after the tree changed).
    pub(super) fn sync_status_bars(&mut self) {
        if !std::mem::take(&mut self.status_bars_moved) {
            return;
        }
        for i in 0..self.status_bar_nodes.len() {
            let key = self.status_bar_nodes[i];
            let in_tree = self.is_ancestor(self.root, key);
            let Some(root) = self.nodes[key as usize].root.as_mut() else {
                continue;
            };
            let set = root.status_bar.is_some() || root.system_bars_hidden.is_some();
            match (in_tree, root.status_bar_entry, set) {
                (true, None, true) => {
                    let setting = root.status_bar.unwrap_or_default();
                    let entry = self
                        .components
                        .status_bars
                        .add(setting, root.system_bars_hidden);
                    root.status_bar_entry = Some(entry);
                }
                (false, Some(entry), _) => {
                    root.status_bar_entry = None;
                    self.components.status_bars.remove(entry);
                }
                _ => {}
            }
        }
    }

    fn release_overlay_listeners(&mut self, id: NodeId, watched_bits: u8) {
        if watched_bits & (overlay::watch::PRESS | overlay::watch::HOST | overlay::watch::BACK) != 0
        {
            self.dirty_overlay_watch();
        }
        if watched_bits & overlay::watch::HINT != 0 {
            self.dirty_overlay_hints();
        }
        self.note_explicit_anchor_id(id, false);
    }

    pub(super) fn release(&mut self, id: NodeId) -> Result<(), ApplyError> {
        if !self.runs.is_empty()
            && let Some(run) = self.runs.remove(&id)
        {
            if run.block != NO_KEY {
                self.folded.remove(&run.block);
                self.mark_text_block(run.block);
            }
            return Ok(());
        }
        let key = self.key(id)?;
        // Its run is orphaned like its children.
        if !self.folded.is_empty()
            && let Some(run) = self.folded.remove(&key)
            && let Some(run) = self.runs.get_mut(&run)
        {
            run.block = NO_KEY;
        }
        self.cancel_web_evaluations(id);
        self.webview_released(id);
        if key == self.root {
            return Ok(());
        }
        if self.nodes[key as usize].kind == Kind::Modal {
            self.forget_js_window(id);
        }
        // What the core made for its `tooltip` goes first, out of it.
        if !self.overlay_state.tooltips.is_empty() {
            self.tooltip_released(id);
        }
        self.hide_cut_text(id);
        // So does its drag preview; a drag of it goes on.
        if !self.drag.is_idle() || self.nodes[key as usize].events.contains(EventKind::Drop) {
            self.drag_released(id);
        }
        // So does its built-in bar.
        if self.nodes[key as usize].bar().is_some() {
            self.release_scrollbar(key);
        }
        if self.nodes[key as usize].parent != NO_KEY {
            // Deleting the view also detaches it natively.
            self.unlink(key, false);
        }
        // A view a shared element's move lifts can be released without a
        // key of its own (the row the moving view is in).
        if !self.shared.views.is_empty()
            || !self.shared.zooming.is_empty()
            || !self.shared.lifted.is_empty()
            || !self.shared.heroes.is_empty()
            || !self.shared.returned.is_empty()
            || !self.shared.scopes.is_empty()
        {
            self.shared_released(key);
        }
        // Out of the view it was virtualized against, before its key is
        // free for another node.
        let node = &self.nodes[key as usize];
        let watched_bits = node.overlay_watched;
        if node.list.as_ref().is_some_and(|l| l.parent) {
            self.forget_outer(key);
            self.parent_lists.retain(|&k| k != key);
        }
        self.release_overlay_listeners(id, watched_bits);
        // What it passed on is not another node's made with its key.
        if self.shared_passes.as_ref().is_some_and(|(k, ..)| *k == key) {
            self.shared_passes = None;
        }
        self.invalidate_column(key);
        self.invalidate_parent_column(key);
        self.forget_child_order(key);
        let node = self.nodes.remove(key as usize);
        self.tab_beside.released(key, id);
        // Its children, orphaned below, keep what it kept.
        let kept_scheme = if self.taken_out_schemes.is_empty() {
            None
        } else {
            self.taken_out_schemes.remove(&key)
        };
        self.ch_readers -= usize::from(node.reads_ch);
        self.font_sized_readers -= usize::from(node.rare().canvas_font_size.is_some());
        self.left_containers -= usize::from(node.left_container());
        self.slots.remove(id as usize);
        if node.rare().parent_corners {
            self.parent_cornered.remove(&id);
        }
        if node.class_props.as_ref().and_then(|c| c.pointer_events)
            == Some(crate::props::PointerEvents::None)
        {
            self.pointer_none_classes -= 1;
        }
        if node.kind == Kind::List {
            self.lists.retain(|&k| k != key);
        }
        if node.rare().sticky.is_some() {
            self.sticky_nodes.retain(|&k| k != key);
            self.sticky_changed = true;
        }
        if node.rare().follow.is_some() {
            self.release_follower(key);
        }
        if node.positional.has(Positional::CHILDREN) {
            self.positional_parents.remove(&key);
        }
        if !self.relators.is_empty() {
            self.release_relator(key);
        }
        if let Some(scroll) = node.scroll.as_ref() {
            self.pinning_scrolls -=
                usize::from(super::parent_viewport::holds_any(&scroll.page_sticky));
            if !scroll.dependents.is_empty() {
                self.outer_released(&scroll.dependents);
            }
            if scroll.asked.is_some() {
                self.outer_asked.retain(|&k| k != key);
            }
            if scroll.edge.is_some() {
                self.edge_pinned.retain(|&k| k != key);
            }
            self.sticky_views.retain(|&k| k != key);
            self.sticky_scrollers.retain(|&k| k != key);
        }
        if let Some((spacer, _)) = node.list.as_ref().and_then(|l| l.spacer) {
            self.layout.remove(spacer);
        }
        if node.kind == Kind::Text {
            self.attachment_blocks.retain(|&k| k != key);
        }
        if let Some(root) = node.root.as_ref() {
            self.resized_roots.retain(|&k| k != key);
            if let Some(slot) = root.root_slot {
                self.remove_root_slot(slot, node.kind == Kind::Modal);
            }
        }
        if let Some(state) = node.root.as_ref().and_then(|r| r.overlay.as_deref()) {
            self.overlay_released(key, state);
        }
        if let Some(root) = node.root.as_ref()
            && (root.status_bar.is_some() || root.system_bars_hidden.is_some())
        {
            if let Some(entry) = root.status_bar_entry {
                self.components.status_bars.remove(entry);
            }
            self.status_bar_nodes.retain(|&k| k != key);
        }
        self.orientation_pages.retain(|&(k, _)| k != key);
        if node.positional.has(Positional::PLACEMENT)
            && self.components.placement_counts.watches.get() > 0
        {
            // The elements inside live on by themselves, if they do.
            self.components
                .executor
                .watches
                .borrow()
                .dirty_contained(id);
        }
        // Children are released by their own ops (the whole subtree became
        // unreachable in JS); orphan them so they never point at a dead key.
        let mut around_anchor = false;
        for &c in &node.children {
            if let Some(child) = self.nodes.get_mut(c as usize)
                && child.parent == key
            {
                child.parent = NO_KEY;
                if let Some(scheme) = kept_scheme {
                    self.taken_out_schemes.insert(c, scheme);
                }
                around_anchor |= self.anchor_paths.get_mut().contains(c);
            }
        }
        if node.overlay_watched & overlay::watch::SCALE != 0 {
            self.components
                .executor
                .watches
                .borrow_mut()
                .scales
                .released = true;
            // A child that stays is out of the tree now.
            for &child in &node.children {
                let watched = self.nodes.get(child as usize);
                if watched.is_some_and(|n| n.overlay_watched & overlay::watch::SCALE != 0) {
                    self.scale_watched_moves(child, (0, false));
                }
            }
        }
        if around_anchor {
            self.forget_anchor_paths();
        }
        if node.states & crate::tailwind::state::FOCUS_WITHIN != 0 {
            // The focus went with it, or is inside a child no longer in
            // it.
            self.focus_moved = true;
        }
        if let Some(layout) = node.layout {
            self.layout.remove(layout);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if node.kind == Kind::Video {
            self.release_video(node.id);
        }
        if node.created {
            self.mount.push(MountItem::Delete { id });
        }
        Ok(())
    }
}
