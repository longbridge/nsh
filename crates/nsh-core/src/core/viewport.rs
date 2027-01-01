//! Resizing, kept text, viewport, scrolling, list keys and event queues.

use rustc_hash::FxHashSet;

use super::*;

impl<M: TextEngine> Core<M> {
    /// A burst of resizes began (`true`) or ended. Meanwhile only text near
    /// the screen is measured and laid out at new widths: what is far from
    /// it keeps its height, and catches up in the commit after the end. A
    /// window's drag gets its frames from what the user sees; a long page
    /// has far more text than the screen shows.
    ///
    /// Ending one drops every text's typesetting state, what texts kept for
    /// the next width included ([`Core::take_text_kept`]).
    pub fn set_resizing(&mut self, resizing: bool) {
        self.window_resizing = resizing;
        self.sync_resizing();
    }

    /// Returns whether any strict ancestor of `key` currently freezes its
    /// children during a live resize drag.
    pub(super) fn has_frozen_ancestor(&self, key: Key) -> bool {
        if self.frozen_nodes.is_empty() {
            return false;
        }
        let mut cur = self.nodes[key as usize].parent;
        while cur != NO_KEY {
            if self.nodes[cur as usize].children_frozen() {
                return true;
            }
            cur = self.nodes[cur as usize].parent;
        }
        false
    }

    pub(super) fn unfreeze_node(&mut self, key: Key) {
        self.nodes[key as usize].set_children_frozen(false);
        if let Some(layout) = self.nodes[key as usize].layout {
            self.layout.set_freeze_children(layout, false);
        }
        if self.nodes[key as usize].kind == Kind::View
            && !self.nodes[key as usize].view_style.overflow_hidden
        {
            self.mark(key, dirty::VIEW);
        }
        self.needs_layout = true;
        self.resize_settling = true;
    }

    fn sync_frozen_subtrees(&mut self) {
        let freeze_active = self.drag_resizes > 0 && self.layout.grid().is_none();
        if freeze_active && self.frozen_nodes.is_empty() {
            // Never freeze a container enclosing the active drag responder.
            let mut excluded = FxHashSet::default();
            if let Some(resp_id) = self.components.touch.responder_node()
                && let Ok(mut cur) = self.key(resp_id)
            {
                while cur != NO_KEY {
                    excluded.insert(cur);
                    cur = self.nodes[cur as usize].parent;
                }
            }

            let explicit: Vec<(NodeId, Key)> = self
                .freeze_candidates
                .iter()
                .filter_map(|&id| {
                    let key = self.key(id).ok()?;
                    let node = &self.nodes[key as usize];
                    (node.created
                        && node.kind != Kind::Text
                        && node.layout.is_some()
                        && !node.frame.origin.x.0.is_nan()
                        && !self.displays_none(key)
                        && !excluded.contains(&key))
                    .then_some((id, key))
                })
                .collect();
            let explicit_keys: FxHashSet<Key> = explicit.iter().map(|&(_, key)| key).collect();
            let mut non_leaf_explicit = FxHashSet::default();
            for &(_, key) in &explicit {
                let mut cur = self.nodes[key as usize].parent;
                while cur != NO_KEY {
                    if explicit_keys.contains(&cur) {
                        non_leaf_explicit.insert(cur);
                    }
                    cur = self.nodes[cur as usize].parent;
                }
            }

            let mut to_freeze: Vec<(NodeId, Key)> = explicit
                .into_iter()
                .filter(|&(_, key)| !non_leaf_explicit.contains(&key))
                .collect();
            let mut queued_keys: FxHashSet<Key> = to_freeze.iter().map(|&(_, key)| key).collect();

            for (raw_key, node) in self.nodes.iter() {
                let key = raw_key as Key;
                if matches!(node.kind, Kind::Scroll | Kind::List)
                    && node.created
                    && node.layout.is_some()
                    && !node.frame.origin.x.0.is_nan()
                    && !excluded.contains(&key)
                    && !self.displays_none(key)
                    && queued_keys.insert(key)
                {
                    to_freeze.push((node.id, key));
                }
            }

            // Skip any node that already has a strict ancestor in `to_freeze`.
            for (id, key) in to_freeze {
                let mut covered = false;
                let mut cur = self.nodes[key as usize].parent;
                while cur != NO_KEY {
                    if queued_keys.contains(&cur) {
                        covered = true;
                        break;
                    }
                    cur = self.nodes[cur as usize].parent;
                }
                if covered {
                    continue;
                }
                self.nodes[key as usize].set_children_frozen(true);
                self.frozen_nodes.insert(id);
                if let Some(layout) = self.nodes[key as usize].layout {
                    self.layout.set_freeze_children(layout, true);
                }
                if self.nodes[key as usize].kind == Kind::View
                    && !self.nodes[key as usize].view_style.overflow_hidden
                {
                    self.mark(key, dirty::VIEW);
                }
            }
        } else if !freeze_active && !self.frozen_nodes.is_empty() {
            let frozen = std::mem::take(&mut self.frozen_nodes);
            for id in frozen {
                if let Ok(key) = self.key(id) {
                    self.unfreeze_node(key);
                }
            }
            if !self.culling.is_empty() {
                self.cull_dirty = true;
            }
        }
    }

    /// Applies the combined window-resize and drag-resize state to
    /// `measure_cache.resizing`, settling deferred text once both end.
    pub(super) fn sync_resizing(&mut self) {
        self.sync_frozen_subtrees();
        let resizing = self.window_resizing || self.drag_resizes > 0;
        if resizing == self.measure_cache.resizing.is_some() {
            return;
        }
        if resizing {
            self.resizing_commit = self.resizing_commit.wrapping_add(1).max(1);
            self.measure_cache.resizing = Some(self.resizing_commit);
            return;
        }
        self.measure_cache.resizing = None;
        self.measure_cache.clear_prepared();
        self.measure_cache.kept.clear();
        let keys: Vec<(Key, LayoutId)> = self
            .nodes
            .iter()
            .filter_map(|(key, node)| Some((key as Key, node.layout?)))
            .collect();
        for (key, layout) in keys {
            let Some(LeafContext::Text(cx)) = self.layout.get_node_context_mut(layout) else {
                continue;
            };
            cx.prepared = None;
            cx.kept = false;
            if let Some(field) = &mut cx.field {
                field.prepared = None;
            }
            if std::mem::take(&mut cx.held) {
                self.layout.mark_dirty(layout);
                self.needs_layout = true;
                self.resize_settling = true;
                self.queue_text(key);
            }
        }
    }

    /// Whether a commit since the last call kept a text's typesetting state
    /// past the commit: it laid the text out at another width than its last
    /// layout, whatever changed it (the window, or the app itself, as a
    /// sidebar's drag or an animated width does), so a burst of width
    /// changes is under way. Each width of the burst then re-breaks the
    /// text's lines from that state instead of typesetting it again.
    ///
    /// Whoever drives the core lets the state go once the widths settle
    /// ([`Core::release_kept_text`]), or a long page's typesetting stays in
    /// memory: only the end of a burst of resizes ([`Core::set_resizing`])
    /// drops it otherwise. The engine lets it go a short quiet gap after the
    /// last commit this returned true for; a core driven directly (a test, a
    /// benchmark) keeps it until its driver does.
    pub fn take_text_kept(&mut self) -> bool {
        std::mem::take(&mut self.measure_cache.kept_by_commit)
    }

    /// Lets go of the typesetting state texts kept for a burst of width
    /// changes ([`Core::take_text_kept`]). It changes no layout: a text laid
    /// out at another width after it is typeset again. Meant for between
    /// bursts of resizes, which keep every text's state until they end.
    pub fn release_kept_text(&mut self) {
        if self.measure_cache.kept.is_empty() {
            return;
        }
        let mut kept = std::mem::take(&mut self.measure_cache.kept);
        for layout in kept.drain(..) {
            // Its node may be gone, and the id another text's since.
            if let Some(LeafContext::Text(cx)) = self.layout.try_get_node_context_mut(layout)
                && std::mem::take(&mut cx.kept)
            {
                cx.prepared = None;
            }
        }
        if kept.capacity() > MeasureCache::<M::Prepared>::PREPARED_SCRATCH_CAP {
            kept.shrink_to(MeasureCache::<M::Prepared>::PREPARED_SCRATCH_CAP);
        }
        self.measure_cache.kept = kept;
    }

    /// Marks the text within a screen's height of the screen, from where
    /// the last commit put the views, for this commit of a resize. A text
    /// it finds after waiting catches up now.
    ///
    /// Ancestor `<Scroll>` views narrow the window to their own viewport
    /// with one viewport of overscan; non-scroll `overflow_hidden` views
    /// clip to their own bounds; `fixed_view` nodes reset to the root
    /// viewport window.
    pub(super) fn mark_near_screen(&mut self) {
        self.resizing_commit = self.resizing_commit.wrapping_add(1).max(1);
        self.measure_cache.resizing = Some(self.resizing_commit);
        let (width, height) = (self.viewport.width.0, self.viewport.height.0);
        let root_clip = (-width, -height, 2.0 * width, 2.0 * height);
        let mut stack = vec![(self.root, 0.0f32, 0.0f32, root_clip)];
        while let Some((key, x, y, clip)) = stack.pop() {
            let node = &self.nodes[key as usize];
            let frame = node.frame;
            let (mut x, mut y) = (x, y);
            let mut child_clip = if node.fixed_view { root_clip } else { clip };
            // Not placed yet, or of no size around what overflows it: no
            // telling, so it counts as near.
            // (`Bounds::UNSET` is NaN.)
            if !frame.origin.x.0.is_nan() {
                x += frame.origin.x.0;
                y += frame.origin.y.0;
                let (w, h) = (frame.size.width.0, frame.size.height.0);
                let sized = w > 0.0 && h > 0.0;
                if sized {
                    let (cl, ct, cr, cb) = child_clip;
                    if x + w < cl || x > cr || y + h < ct || y > cb {
                        continue;
                    }
                    if node.scroll.is_some() {
                        child_clip = (
                            cl.max(x - w),
                            ct.max(y - h),
                            cr.min(x + 2.0 * w),
                            cb.min(y + 2.0 * h),
                        );
                    } else if node.view_style.overflow_hidden {
                        child_clip = (cl.max(x), ct.max(y), cr.min(x + w), cb.min(y + h));
                    }
                    if child_clip.0 >= child_clip.2 || child_clip.1 >= child_clip.3 {
                        continue;
                    }
                }
            }
            if let Some(scroll) = node.scroll.as_deref() {
                x -= scroll.offset.0;
                y -= scroll.offset.1;
            }
            if !node.children_frozen() {
                stack.extend(node.children.iter().map(|&child| (child, x, y, child_clip)));
            }
            if let Some(layout) = node.layout
                && let Some(LeafContext::Text(cx)) = self.layout.get_node_context_mut(layout)
            {
                cx.near_screen = self.resizing_commit;
                if std::mem::take(&mut cx.held) {
                    self.layout.mark_dirty(layout);
                    self.queue_text(key);
                }
            }
        }
    }

    /// Changes the size of the root view.
    pub fn set_viewport(&mut self, viewport: Size<Points>) {
        if viewport != self.viewport {
            self.viewport = viewport;
            self.resize_settling = true;
            let root = self.nodes[self.root as usize].layout.expect("root layout");
            self.layout.set_style(root, root_style(viewport));
            self.needs_layout = true;
            // Restyles what follows the window's size (`apply_environment`).
            self.components_viewport(viewport);
        }
    }

    /// The platform scrolled a scroll view or list to `(x, y)`, having
    /// applied `applied` of the scrolls the core issued to it
    /// (`MountItem::ScrollBy` and `Command::ScrollTo` of lists).
    pub fn set_scroll_offset(&mut self, id: NodeId, offset: Point<Points>, applied: u32) {
        let (x, y) = (offset.x.0, offset.y.0);
        let Ok(key) = self.key(id) else { return };
        let coalesce = !self.pace.waiting.is_empty();
        let node = &mut self.nodes[key as usize];
        let horizontal = node.scroll.as_ref().is_some_and(|s| s.horizontal);
        let mut dependents = false;
        let mut moved = false;
        if let Some(scroll) = node.scroll.as_mut() {
            moved = scroll.offset != (x, y);
            // A scroll the core sent is a jump, not the user's motion.
            let issued = scroll.target.is_some_and(|(n, _)| n <= applied);
            scroll.step = match issued {
                true => (0.0, 0.0),
                false => (x - scroll.offset.0, y - scroll.offset.1),
            };
            scroll.offset = (x, y);
            if issued {
                scroll.target = None;
            }
            if let Some(landing) = scroll.landing.as_mut() {
                landing.applied(applied);
            }
            if !scroll.pending.is_empty() {
                scroll.pending.retain(|&(n, _)| n > applied);
            }
            scroll.ahead = 0.0;
            if !scroll.dependents.is_empty() {
                dependents = true;
            }
        }
        if let Some(list) = node.list.as_mut() {
            list.reported_scroll(if horizontal { x } else { y }, applied, coalesce);
        }
        if moved {
            self.edge_reported(key, applied);
        }
        self.cull_moved(key);
        if dependents {
            self.dependents_dirty(key);
        }
        // Views that follow an element in what it scrolls go with it
        // (`follow.rs`).
        self.follow_changed |= moved && !self.followers.is_empty();
        // A link's hint placed where the pointer came over it would be left
        // behind by the content (`Core::overlay_scrolled`).
        if moved && !self.overlays.is_empty() {
            self.overlay_scrolled(key);
        }
    }

    /// Handles a scroll key for `id`. Native desktops request vertical
    /// Home and End before moving; the core can expose the destination with
    /// its rows. For keys the platform already moved, a list follows End
    /// while its estimates settle, or releases the earlier key target.
    pub fn key_scrolled(&mut self, id: NodeId, key_move: crate::scroll::KeyMove) {
        let Ok(key) = self.key(id) else { return };
        let env = &self.components.environment;
        if env.os.is_desktop() && env.platform.is_none() {
            if self.key_edge(key, key_move) {
                return;
            }
            self.cancel_key_edge(key);
            if key_move != crate::scroll::KeyMove::End {
                self.cancel_list_keys(key);
                return;
            }
        }
        if !self.nodes[key as usize]
            .list
            .as_ref()
            .is_some_and(|l| l.follows_end_key())
        {
            return;
        }
        if key_move == crate::scroll::KeyMove::End {
            self.queue_list_key(key, Command::ScrollToEnd { animated: true });
            return;
        }
        self.cancel_list_keys(key);
    }

    pub(super) fn queue_list_key(&mut self, key: Key, command: Command) {
        let node = &mut self.nodes[key as usize];
        let id = node.id;
        let list = node.list.as_mut().expect("list");
        let mut commands = self.commands.iter().filter(|(to, _)| *to == id);
        let queued = commands.clone().count() as u32;
        // A held key continues to follow its target, including across queues.
        let repeat = match list.key_scrolls.last() {
            Some(&n) => n + 1 == queued && commands.next_back().is_some_and(|(_, c)| *c == command),
            None => {
                queued == 0 && matches!(command, Command::ScrollToEnd { .. }) && list.follows_end()
            }
        };
        if !repeat {
            list.key_scrolls.push(queued);
            self.commands.push((id, command));
        }
    }

    pub(super) fn cancel_list_keys(&mut self, key: Key) {
        let node = &mut self.nodes[key as usize];
        let id = node.id;
        let Some(list) = node.list.as_mut() else {
            return;
        };
        list.unpin();
        let ends = std::mem::take(&mut list.key_scrolls);
        // The latest first, so the places of the earlier ones hold.
        for &n in ends.iter().rev() {
            let at = self
                .commands
                .iter()
                .enumerate()
                .filter(|(_, (to, _))| *to == id)
                .nth(n as usize)
                .map(|(at, _)| at);
            if let Some(at) = at {
                self.commands.remove(at);
            }
        }
    }

    /// Keeps the rows of virtual lists that hold `nodes` rendered, out of
    /// the render window too, until the next call: the ends of a text
    /// selection across a list's rows, whose texts must outlive scrolling
    /// away (a recycled cell would show another row). Replaces the last
    /// call's; none releases them. The rows holding the keyboard focus or
    /// an open overlay are kept anyway ([`Core::sync_kept`]).
    pub fn set_kept(&mut self, nodes: &[NodeId]) {
        self.selection_kept.clear();
        self.selection_kept.extend_from_slice(nodes);
        self.sync_kept();
    }

    /// Keeps the rows of lists rendered wherever they scroll while they
    /// hold what must outlive scrolling away: [`Core::set_kept`]'s nodes,
    /// the keyboard focus, open overlays (a row's menu or popover) and the
    /// source of a drag. A recycled cell would show another row, drop the
    /// focus, close the overlay and move the source's `dragging` state to
    /// another row (whether or not the drag shows a preview). Each list's kept rows are all that hold one; in a list in
    /// another list's row, both rows are kept. The rows on either side of
    /// the focus's are kept with it, so that the platform's Tab and
    /// Shift+Tab, which only reach views that exist, move on to the next
    /// row in the list rather than past it, however far the window lags
    /// (the row the focus reaches then scrolls into view, which renders
    /// the rows around it).
    pub(super) fn sync_kept(&mut self) {
        let mut holders = std::mem::take(&mut self.kept_scratch);
        holders.clear();
        holders.extend(
            self.selection_kept
                .iter()
                .filter_map(|&id| self.key(id).ok()),
        );
        let focus = self
            .focus
            .filter(|&(key, id)| self.nodes.get(key as usize).is_some_and(|n| n.id == id))
            .map(|(key, _)| key);
        holders.extend(focus);
        holders.extend(self.drag.source().and_then(|id| self.key(id).ok()));
        // A shown overlay is in `shown_overlays`: not every hint of a document.
        let at = holders.len();
        holders.extend(
            self.overlay_state
                .shown_overlays
                .iter()
                .copied()
                .filter(|&key| {
                    self.overlay(key)
                        .is_some_and(|o| o.host.is_some() && o.config.hint.is_none())
                }),
        );
        holders[at..].sort_unstable();
        let mut kept: Vec<(Key, u32)> = Vec::new();
        for &holder in &holders {
            let mut key = holder;
            // Up to each cell: an ancestor whose parent is a list holding
            // it in a slot.
            loop {
                let parent = self.nodes[key as usize].parent;
                if parent == NO_KEY {
                    break;
                }
                if let Some(list) = self.nodes[parent as usize].list.as_ref()
                    && let Some(index) = list
                        .slots
                        .iter()
                        .find(|s| s.cell == key)
                        .and_then(|s| s.index)
                {
                    kept.push((parent, index));
                    if focus == Some(holder) {
                        if index > 0 {
                            kept.push((parent, index - 1));
                        }
                        if index + 1 < list.count {
                            kept.push((parent, index + 1));
                        }
                    }
                }
                key = parent;
            }
        }
        self.kept_scratch = holders;
        if kept.is_empty() && self.kept_lists.is_empty() {
            return;
        }
        let mut lists: Vec<Key> = kept.iter().map(|&(list, _)| list).collect();
        lists.sort_unstable();
        lists.dedup();
        for &list in self.kept_lists.iter().filter(|l| !lists.contains(l)) {
            if let Some(state) = self
                .nodes
                .get_mut(list as usize)
                .and_then(|n| n.list.as_mut())
            {
                state.set_kept(Vec::new());
            }
        }
        for &list in &lists {
            let items = kept
                .iter()
                .filter(|&&(l, _)| l == list)
                .map(|&(_, i)| i)
                .collect();
            if let Some(state) = self.nodes[list as usize].list.as_mut() {
                state.set_kept(items);
            }
        }
        self.kept_lists = lists;
    }

    /// The platform scrolled the text of multiline input `id` to `offset`,
    /// its text `content` large in a `viewport` (reported while a built-in
    /// bar or a scroll watch follows it, `InputConfig::report_scroll`).
    pub fn set_input_scroll(
        &mut self,
        id: NodeId,
        offset: Point<Points>,
        content: Size<Points>,
        viewport: Size<Points>,
    ) {
        let Ok(key) = self.key(id) else { return };
        if let Some(input) = self.nodes[key as usize].input.as_mut() {
            input.scroll = Some(InputScroll {
                offset,
                content,
                viewport,
            });
        }
    }

    /// The platform zoomed scroll view `id` to `scale`: positive and
    /// finite, as a scale. Invalid reports are rejected.
    pub fn set_zoom(&mut self, id: NodeId, scale: f32) {
        if !(scale.is_finite() && scale > 0.0) {
            log::warn!("ignoring invalid zoom scale {scale} reported for {id}");
            return;
        }
        let Ok(key) = self.key(id) else { return };
        if let Some(scroll) = self.nodes[key as usize].scroll.as_mut() {
            scroll.zoom = scale;
        }
    }

    /// A registered native component reported its own size: it is laid out
    /// at it where its style leaves a dimension open.
    pub fn set_component_size(&mut self, id: NodeId, size: Size<Points>) {
        let Ok(key) = self.key(id) else { return };
        let Some(layout) = self.nodes[key as usize].layout else {
            return;
        };
        if let Some(LeafContext::Native(own)) = self.layout.get_node_context_mut(layout)
            && *own != Some(size)
        {
            *own = Some(size);
            self.layout.mark_dirty(layout);
            self.needs_layout = true;
        }
    }

    /// What `onScroll` reports for scroll view `id`, if it listens to it:
    /// the minimum milliseconds between events, the content size (zoomed),
    /// the viewport size and the zoom scale.
    pub fn scroll_listener(&self, id: NodeId) -> Option<(f32, Size<Points>, Size<Points>, f32)> {
        let node = &self.nodes[self.key(id).ok()? as usize];
        if !node.events.contains(EventKind::Scroll) {
            return None;
        }
        let scroll = node.scroll.as_ref()?;
        let frame = node.frame.size;
        let content = scroll.content.unwrap_or(frame);
        let z = scroll.zoom;
        Some((scroll.event_throttle_ms, content * z, frame, z))
    }

    /// Moves list render requests produced by the last commit into `out`:
    /// what must bind before the frame shows (cells whose item moved, cells
    /// in the viewport and just ahead of it). The rest of the overscan
    /// waits ([`Core::take_paced_list_binds`]).
    ///
    /// The core binds the components' own lists itself. What a commit that
    /// ran out of rounds left of theirs stays queued for the next one, and
    /// `out` gets the list with no cells to bind, so that the caller commits
    /// again.
    pub fn take_list_binds(&mut self, out: &mut Vec<ListBind>) {
        if self.list_binds.is_empty() {
            return;
        }
        if !self.components.has_virtual_lists() {
            out.append(&mut self.list_binds);
            return;
        }
        let components = &self.components;
        self.list_binds.retain_mut(|bind| {
            let own = components.is_virtual_list(bind.list);
            out.push(ListBind {
                list: bind.list,
                binds: if own {
                    Vec::new()
                } else {
                    std::mem::take(&mut bind.binds)
                },
            });
            own
        });
    }

    /// Whether lists have overscan cells waiting to bind.
    pub fn has_paced_list_binds(&self) -> bool {
        !self.paced_lists.is_empty()
    }

    /// Hands out up to `cells` of the overscan cells waiting to bind, one
    /// per list in turn (a nested list is not starved by its parent), each
    /// list's nearest its leading edge first. The lists served last wait
    /// behind the others for the next call, so a budget smaller than the
    /// busy lists still reaches each in turn. What a list assigns now is
    /// what waits: cells it left or whose items went are never handed out,
    /// and lists gone or with nothing waiting are dropped.
    pub fn take_paced_list_binds(&mut self, cells: usize, out: &mut Vec<ListBind>) {
        let mut left = cells;
        let mut lists = std::mem::take(&mut self.paced_lists);
        let mut one = std::mem::take(&mut self.paced_scratch);
        let start = out.len();
        // The lists the last pass served and kept: the front of `lists`.
        let mut served = 0;
        while left > 0 && !lists.is_empty() {
            served = 0;
            lists.retain(|&id| {
                let Some(list) = self
                    .key(id)
                    .ok()
                    .and_then(|key| self.nodes[key as usize].list.as_mut())
                else {
                    return false;
                };
                if left == 0 {
                    return list.has_paced();
                }
                one.clear();
                left -= list.take_paced(1, &mut one);
                if let Some((slot, index)) = one.pop() {
                    match out[start..].iter_mut().find(|b| b.list == id) {
                        Some(bind) => bind.binds.push((slot, index)),
                        None => out.push(ListBind {
                            list: id,
                            binds: vec![(slot, index)],
                        }),
                    }
                }
                let keep = list.has_paced();
                served += usize::from(keep);
                keep
            });
        }
        self.work.list_binds += (cells - left) as u64;
        // Those not reached this time go first next time.
        lists.rotate_left(served);
        self.paced_lists = lists;
        self.paced_scratch = one;
    }

    /// Whether events wait for [`Core::take_events`].
    pub fn has_events(&self) -> bool {
        !self.events.is_empty()
    }

    /// Moves what the core hands JS (events it raised, such as
    /// `onLoadMore` and `onLayout`, Rust components' events, calls'
    /// results) into `out`, in order.
    pub fn take_events(&mut self, out: &mut Vec<crate::element::JsEvent>) {
        if !self.asked_rows.is_empty() {
            let rows = std::mem::take(&mut self.asked_rows);
            self.events.push(crate::element::JsEvent::Rows(rows));
        }
        out.append(&mut self.events);
        // The caller hands them to JS before the next commit: what waits for
        // the app's answer to them runs there ([`crate::element::after_answer`]).
        self.components.executor.hand_answers();
    }

    /// Whether the next commit runs closures that waited for the app's
    /// answer to events taken already ([`crate::element::after_answer`]):
    /// the engine commits again rather than leave them for later input.
    pub fn has_due_answers(&self) -> bool {
        self.components.executor.has_due_answers() || !self.rust_asked.is_empty()
    }
}
