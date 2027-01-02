//! Scroll views keep what they show in place through a resize, as a
//! browser's scroll anchoring does. A narrower window wraps the text above
//! the viewport onto more lines, so at the same offset other content shows.
//!
//! Before a layout that follows a change of the viewport (one resize, or
//! each commit of a burst and the one that ends it, when the text that
//! waited catches up all at once) every plain vertical scroll view scrolled
//! past its start notes the first view it shows; after the layout it scrolls
//! by as much as that view moved, in the same batch. Lists anchor their own
//! rows (`ListState::measured`), and so do the lists virtualized against a
//! scroll view. A row keeps its start there, so a vertical list also notes the
//! first view it shows inside the row its viewport's start cuts
//! ([`RowAnchor`]): in a row taller than the viewport, that is what is read.
//!
//! A separate window or a modal that changes size does so for its own scroll
//! views only, each noted as the layout reaches it.
//!
//! A change of the UI scale is a resize too, for which the views are noted as
//! it comes (`Core::keep_scrolled`). The platform is not at the view's offset
//! then, so it gets the offset itself, moved by as much.

use super::*;

/// The view a scroll view keeps in place, where it was in its content before
/// this commit's layout rounds began.
pub(super) struct ResizeAnchor {
    pub(super) view: Key,
    anchor: Key,
    at: f32,
    applied_by: f32,
    /// The scrolls sent to the view when this was noted (`ScrollState::issued`),
    /// and the one of its offset: once there are more, the app scrolled it.
    issued: u32,
    /// Noted by a change of the UI scale.
    rescaled: bool,
    /// The platform gets the view's offset with this layout, after such a
    /// change ([`Core::send_kept_scrolls`]).
    unsent: bool,
    /// For such a change: the ids of the view and its anchor, which can go
    /// before the layout, and the offset at the new scale.
    ids: (NodeId, NodeId),
    pub(super) offset: (f32, f32),
}

/// The view a list keeps in place inside the row its viewport's start cuts.
pub(super) struct RowAnchor {
    list: Key,
    /// `NO_KEY` once there is nothing to keep.
    cell: Key,
    anchor: Key,
    /// The anchor's id: its key can go to another view before the layout.
    id: NodeId,
    /// Where it was in the cell.
    at: f32,
}

impl ResizeAnchor {
    /// What scroll view `view` keeps through a change of the UI scale: its
    /// `offset`, and the view it shows with its id and place (`NO_KEY` for none).
    pub(super) fn rescaled(
        view: Key,
        node: &Node,
        scroll: &ScrollState,
        offset: (f32, f32),
        (anchor, id, at): (Key, NodeId, f32),
    ) -> Self {
        Self {
            view,
            anchor,
            at,
            applied_by: 0.0,
            issued: scroll.issued.wrapping_add(1),
            rescaled: true,
            unsent: true,
            ids: (node.id, id),
            offset,
        }
    }
}

/// Frees the anchors of a commit before its batch is converted to another UI
/// scale, beside itself. Out of line: with the drop in `Core::commit_items`,
/// its loop over each mounted item is compiled to more instructions.
#[cold]
#[inline(never)]
pub(super) fn free(_: Vec<ResizeAnchor>) {}

/// A command scrolls list `key`: it no longer keeps what it showed. The note
/// stays, without its cell, so that no later round makes another.
#[cold]
#[inline(never)]
pub(super) fn forget_row_anchor(anchors: &mut [RowAnchor], key: Key) {
    if let Some(a) = anchors.iter_mut().find(|a| a.list == key) {
        a.cell = NO_KEY;
    }
}

impl<M: TextEngine> Core<M> {
    /// What the scroll views show now, from where the last commit put it.
    pub(super) fn resize_anchors(&self) -> Vec<ResizeAnchor> {
        self.nodes
            .iter()
            .filter_map(|(view, node)| self.note_anchor(view as Key, node))
            .collect()
    }

    /// Notes what scroll view `key` shows as the layout of its resized window
    /// or modal first reaches it in a commit, before new frames go to it and
    /// to what is in it. One the walk does not reach is not noted.
    /// Out of line: the walk goes over every view.
    #[cold]
    #[inline(never)]
    pub(super) fn anchor_before_frames(&mut self, key: Key) {
        if self.in_resized_root(key)
            && self.resized_anchors.iter().all(|a| a.view != key)
            && !self.scrolled_in_batch(key)
            && let Some(anchor) = self.note_anchor(key, &self.nodes[key as usize])
        {
            self.resized_anchors.push(anchor);
        }
        if self.nodes[key as usize].list.is_some()
            && self.in_resized_root(key)
            && self.row_anchors.iter().all(|a| a.list != key)
            && let Some(anchor) = self.note_row_anchor(key)
        {
            self.row_anchors.push(anchor);
        }
    }

    /// What the lists show inside their cut rows, before a resize's layout.
    #[cold]
    #[inline(never)]
    pub(super) fn note_row_anchors(&mut self) {
        let mut anchors = std::mem::take(&mut self.row_anchors);
        anchors.extend((self.lists.iter()).filter_map(|&key| self.note_row_anchor(key)));
        self.row_anchors = anchors;
    }

    fn note_row_anchor(&self, key: Key) -> Option<RowAnchor> {
        let node = &self.nodes[key as usize];
        // The lists virtualized against it, in its rows, scroll it by what
        // they measure.
        if !node.scroll.as_ref()?.dependents.is_empty() {
            return None;
        }
        let (cell, into) = node.list.as_ref()?.cut_cell()?;
        let (anchor, y) = self.first_shown(cell, node, into)?;
        // At the row's start, it stays where that does.
        if y == 0.0 {
            return None;
        }
        Some(RowAnchor {
            list: key,
            cell,
            anchor,
            id: self.nodes[anchor as usize].id,
            at: self.laid_out_y(cell, anchor)?.0,
        })
    }

    /// Measures the row list `key` keeps a view of in place, if it is to be:
    /// returns how far to scroll, as `ListState::measured` does.
    ///
    /// It finds the row itself: handed those `Core::update_list` measures, that
    /// loop is compiled to more instructions for each of them.
    #[cold]
    #[inline(never)]
    pub(super) fn keep_in_row(&mut self, key: Key) -> f32 {
        let Some(i) = self.row_anchors.iter().position(|a| a.list == key) else {
            return 0.0;
        };
        let RowAnchor {
            cell,
            anchor,
            id,
            at,
            ..
        } = self.row_anchors[i];
        let node = &self.nodes[key as usize];
        let list = node.list.as_ref().expect("list");
        let slot = list.slots.iter().find(|slot| slot.cell == cell);
        let Some(index) = slot.and_then(|slot| list.item_to_measure(slot)) else {
            return 0.0;
        };
        // Waiting for its render, the cell is not measured in this round.
        if self.awaiting_renders.binary_search(&cell).is_ok() {
            return 0.0;
        }
        // Hidden at the new width, it is nowhere.
        let y = (self.nodes.get(anchor as usize))
            .filter(|node| node.id == id && !self.displays_none(anchor))
            .and_then(|_| self.laid_out_y(cell, anchor));
        let Some((y, height)) = y else {
            self.row_anchors[i].cell = NO_KEY;
            return 0.0;
        };
        // A later round of the commit goes on from here.
        self.row_anchors[i].at = y;
        let list = self.nodes[key as usize].list.as_mut().expect("list");
        list.measured_cut(index, height, y - at)
    }

    /// Where the last layout put view `key` in `cell`, if it is still inside,
    /// and how high the cell is: a list measures its cells before their views
    /// get their frames. From the pixels the two boxes' edges are on, which is
    /// what the frames between them add up to, without rounding each of those.
    pub(super) fn laid_out_y(&self, cell: Key, key: Key) -> Option<(f32, f32)> {
        let mut at = key;
        while at != cell {
            at = self.nodes.get(at as usize)?.parent;
        }
        let ratio = self.frame_ratio().height;
        let edges_of = |key: Key| {
            let layout = self.nodes.get(key as usize)?.layout?;
            let l = self.layout.unrounded_layout(layout);
            let y = self.layout_origin(layout).y + l.location.y;
            Some(edges(y, l.size.height, ratio))
        };
        let ((start, end), (y, _)) = (edges_of(cell)?, edges_of(key)?);
        let points = |pixels: f64| (pixels / f64::from(ratio)) as f32;
        Some((points(y - start), points(end - start)))
    }

    /// Whether an earlier round of this commit sent the view an app's scroll:
    /// `ScrollState::offset` is where it was before that until the platform
    /// reports it.
    fn scrolled_in_batch(&self, key: Key) -> bool {
        let node = &self.nodes[key as usize];
        node.scroll.as_ref().is_some_and(|s| s.target.is_some())
            && self.mount.iter().any(|item| {
                matches!(item, MountItem::Command { id, command: Command::ScrollTo { .. } }
                    if *id == node.id)
            })
    }

    /// [`Core::keep_resize_anchors`] for the scroll views in resized windows
    /// and modals, beside those of a viewport resize that settles in a later
    /// round.
    #[cold]
    #[inline(never)]
    pub(super) fn keep_resized_roots(&mut self) {
        let mut anchors = std::mem::take(&mut self.resized_anchors);
        self.keep_resize_anchors(&mut anchors);
        self.resized_anchors = anchors;
    }

    #[cold]
    #[inline(never)]
    pub(super) fn forget_resized_roots(&mut self) {
        self.resized_roots.clear();
        self.resized_anchors.clear();
    }

    fn in_resized_root(&self, mut key: Key) -> bool {
        while key != NO_KEY {
            if self.resized_roots.contains(&key) {
                return true;
            }
            let node = &self.nodes[key as usize];
            if node.shows_apart() {
                break;
            }
            key = node.parent;
        }
        false
    }

    /// What `node` keeps in place through a resize, if it is a plain scroll
    /// view scrolled past its start. Inlined: [`Core::resize_anchors`] asks it
    /// of every view.
    #[inline(always)]
    fn note_anchor(&self, view: Key, node: &Node) -> Option<ResizeAnchor> {
        let scroll = node.scroll.as_deref()?;
        let plain = node.kind == Kind::Scroll && node.list.is_none();
        if !plain {
            return None;
        }
        let (anchor, at) = self.resize_anchor(view, node, scroll)?;
        Some(ResizeAnchor {
            view,
            anchor,
            at,
            applied_by: 0.0,
            issued: scroll.issued,
            rescaled: false,
            unsent: false,
            ids: (0, 0),
            offset: (0.0, 0.0),
        })
    }

    /// The view scroll view `view` keeps in place and where it is in the
    /// content.
    pub(super) fn resize_anchor(
        &self,
        view: Key,
        node: &Node,
        scroll: &ScrollState,
    ) -> Option<(Key, f32)> {
        let offset = scroll.offset.1;
        if scroll.horizontal || !scroll.dependents.is_empty() || offset <= 0.0 {
            return None;
        }
        self.first_shown(view, node, offset)
    }

    /// The first view shown at `offset` in scroll view `view` and where it
    /// is in the content: down through what the viewport's start cuts, to
    /// the first view wholly shown or the innermost one cut.
    fn first_shown(&self, view: Key, node: &Node, offset: f32) -> Option<(Key, f32)> {
        let mut found = None;
        let (mut parent, mut base) = (view, 0.0);
        let viewport_end = offset + node.frame.size.height.0;
        loop {
            let top = offset - base;
            let bottom = viewport_end - base;
            let next = self.nodes[parent as usize]
                .children
                .iter()
                .find_map(|&key| {
                    let node = &self.nodes[key as usize];
                    let (y, height) = (node.frame.origin.y.0, node.frame.size.height.0);
                    // `Bounds::UNSET` is NaN: not placed, or inside a text.
                    let shown = height > 0.0 && y + height > top && y < bottom;
                    // Hidden layout placeholders have no reading position to preserve.
                    (shown
                        && !node.view_style.hidden
                        && !node.is_layout_root()
                        && !self.is_out_of_flow(node))
                    .then(|| (key, y, node.scroll.is_some() || node.children.is_empty()))
                });
            let Some((key, y, innermost)) = next else {
                return found;
            };
            found = Some((key, base + y));
            if y >= top || innermost {
                return found;
            }
            parent = key;
            base += y;
        }
    }

    /// Whether `node` is placed apart from the flow: where it is says
    /// nothing of where the content around it went.
    fn is_out_of_flow(&self, node: &Node) -> bool {
        node.layout
            .is_some_and(|layout| self.layout.style(layout).position == Position::Absolute)
    }

    /// Where view `key` is in the content of scroll view `view`, if it is
    /// still inside.
    fn content_y(&self, view: Key, mut key: Key) -> Option<f32> {
        let mut y = 0.0;
        while key != view {
            let node = self.nodes.get(key as usize)?;
            if node.parent == NO_KEY {
                return None;
            }
            y += node.frame.origin.y.0;
            key = node.parent;
        }
        Some(y)
    }

    /// The scroll view of a [`ResizeAnchor::rescaled`], if it is there still.
    pub(super) fn kept_scroll(&mut self, kept: &ResizeAnchor) -> Option<&mut ScrollState> {
        let node = self.nodes.get_mut(kept.view as usize)?;
        (node.id == kept.ids.0).then_some(node.scroll.as_deref_mut()?)
    }

    /// Takes what the scroll views keep through a change of the UI scale
    /// ([`Core::keep_scrolled`]) as the anchors of this commit, once its
    /// renders made and released their views.
    #[cold]
    #[inline(never)]
    pub(super) fn take_kept_scrolls(&mut self) -> Vec<ResizeAnchor> {
        let mut kept = self.ui_scaled.kept.take().unwrap_or_default();
        kept.retain_mut(|k| {
            let anchor = self.nodes.get(k.anchor as usize);
            if anchor.is_none_or(|n| n.id != k.ids.1) {
                k.anchor = NO_KEY;
            }
            // Reports since are of where the old scale left the platform.
            let scroll = self.kept_scroll(k);
            scroll.map(|s| s.offset = k.offset).is_some()
        });
        kept
    }

    /// Scrolls by as much as the anchors moved from their pre-commit positions,
    /// applying incremental deltas against the live offset so other writes in
    /// the same commit (such as [`Core::keep_edge_pins`]) stay in sync with
    /// emitted `ScrollBy` items. After a change of the UI scale
    /// [`Core::send_kept_scrolls`] sends the first of them.
    pub(super) fn keep_resize_anchors(&mut self, anchors: &mut [ResizeAnchor]) {
        for entry in anchors {
            let Some(y) = self
                .content_y(entry.view, entry.anchor)
                .filter(|y| !y.is_nan())
            else {
                continue;
            };
            let node = &self.nodes[entry.view as usize];
            let viewport = node.frame.size.height.0;
            let Some(scroll) = node.scroll.as_deref() else {
                continue;
            };
            if !entry.unsent && scroll.issued != entry.issued {
                // The app scrolled the view in an earlier round.
                continue;
            }
            let content = scroll.content.map_or(0.0, |c| c.height.0);
            let current = scroll.offset.1;
            let want_total = y - entry.at;
            let want_total = if want_total.abs() < 0.01 {
                0.0
            } else {
                want_total
            };
            let desired_delta = want_total - entry.applied_by;
            // The platform holds an offset it gets whole to the content, with
            // insets the core does not know.
            let end = match entry.rescaled {
                true => f32::INFINITY,
                false => content - viewport,
            };
            let to = (current + desired_delta).min(end).max(0.0);
            let delta = to - current;
            if delta == 0.0 || (entry.applied_by == 0.0 && delta.abs() < 0.01) {
                continue;
            }
            entry.applied_by += delta;
            if !entry.unsent {
                self.scroll_ahead(entry.view, to);
            } else if let Some(scroll) = self.kept_scroll(entry) {
                scroll.offset.1 = to;
            }
        }
    }

    /// A view pinned to an edge is at it by its offset (`edge_pin.rs`), which
    /// a change of the UI scale sends whole.
    #[cold]
    #[inline(never)]
    pub(super) fn take_pinned_scrolls(&mut self, anchors: &[ResizeAnchor]) {
        for entry in anchors {
            if let Some(scroll) = self.kept_scroll(entry) {
                scroll.asked = scroll.asked.take().filter(|a| a.is_absolute());
                scroll.ahead = 0.0;
            }
        }
    }

    /// Where [`Core::send_kept_scrolls`] is going to scroll the views.
    #[cold]
    #[inline(never)]
    pub(super) fn kept_offsets(&mut self, anchors: &[ResizeAnchor]) -> Vec<(NodeId, (f32, f32))> {
        let offset = |k| self.kept_scroll(k).map(|s| (k.ids.0, s.offset));
        anchors.iter().filter_map(offset).collect()
    }

    /// Scrolls the views a change of the UI scale left elsewhere on the
    /// platform to their offsets, with what the layout moved them by.
    #[cold]
    #[inline(never)]
    pub(super) fn send_kept_scrolls(&mut self, anchors: &mut [ResizeAnchor]) {
        self.mount.reserve(anchors.len());
        for entry in anchors {
            entry.unsent = false;
            let (key, id) = (entry.view, entry.ids.0);
            let Some(scroll) = self.kept_scroll(entry) else {
                continue;
            };
            let at = scroll.offset;
            // As for the app's commands, a culled view is made for it.
            if !self.nodes[key as usize].created {
                if !self.uncull(key) {
                    continue;
                }
                self.flush_dirty();
            }
            self.scroll_sent(key, at, false);
            let (x, y, animated) = (Points(at.0), Points(at.1), false);
            let command = Command::ScrollTo { x, y, animated };
            self.mount.push(MountItem::Command { id, command });
        }
    }
}
