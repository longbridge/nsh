//! Lists in their parent's viewport (`viewport="parent"`,
//! [`crate::ListViewport::Parent`]): no scroll view of their own, laid out
//! at their full length, virtualized against the scroll view around them.
//!
//! The mode is fixed when the list's native view is made (a change in the
//! batch that makes it still counts). The list then mounts as a plain view
//! that clips its cells, and its Taffy node gets a child of its own, the
//! spacer, as long as its content: the list's padding, border and size
//! limits work as in a browser, and the scroll view around it covers it in
//! its content size.
//!
//! The view it is virtualized against ([`Outer`]) is the nearest scroll
//! view (a `Scroll` or a list of its own) around it on its axis, stopping
//! at root views (screens, modals, overlays, header items, accessories),
//! which are its viewport when there is none. It is found again when views
//! are inserted or moved in a tree with such lists, and the scroll view
//! keeps its lists ([`super::ScrollState`]'s `dependents`), which its
//! scrolls mark for an update. Each update reads where the list starts in
//! the view's content (frames summed up to it, plus the list's border and
//! padding) and feeds [`super::list::ListState`] the view's offset less it.
//!
//! Scrolls the lists ask of their view (anchoring, `scrollToIndex`,
//! `scrollToEnd`) are summed per view and sent once at the end of the
//! commit, counted with the view's other scrolls: platforms report how
//! many they applied, and the view replays the rest over a stale report
//! (as lists do theirs, `ListState::reported`).
//!
//! Lists of their own pay nothing for any of this: every step is reached
//! only through a list in parent mode, and a plain scroll view checks an
//! empty list of dependents.

use super::{
    Core, Key, Kind, NO_KEY, ScrollState, dirty,
    list::{Outer, PendingScroll, StickyRange, ignored, push_pending, replay},
    prop_bit, scroll_axis_range, scroll_to_offset,
};
use crate::{
    ListViewport,
    geometry::Points,
    mount::{MountItem, ScrollBehavior, StickyCell, ViewKind},
    ops::{Command, EventKind},
    text::TextEngine,
};

/// The scrolls a scroll view's parent-viewport lists asked of it in the
/// current commit, sent at its end.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) struct Asked {
    /// This offset was requested by a keyboard document edge.
    pub(super) key: bool,
    /// A scroll to this offset (main axis), animated or not.
    to: Option<(f32, bool)>,
    /// Then by this much.
    by: f32,
}

/// Declared main-axis scroll range `(min, max)` of an outer scroll view or
/// list (`None` before its viewport has been laid out).
pub(super) fn scroll_bounds(node: &super::Node) -> Option<(f32, f32)> {
    if let Some(own) = node.list.as_ref() {
        return Some(own.offset_limits());
    }
    let scroll = node.scroll.as_ref()?;
    let inset = scroll.behavior.content_inset;
    let (lead, trail, viewport, content) = if scroll.horizontal {
        (
            inset.left,
            inset.right,
            node.frame.size.width,
            scroll.content.map(|c| c.width),
        )
    } else {
        (
            inset.top,
            inset.bottom,
            node.frame.size.height,
            scroll.content.map(|c| c.height),
        )
    };
    if viewport.0.is_nan() {
        return None;
    }
    // Before the content is measured it counts as the viewport, unzoomed.
    let (content, zoom) = match content {
        Some(content) => (content, scroll.zoom),
        None => (viewport, 1.0),
    };
    Some(scroll_axis_range(
        Some(content),
        viewport,
        lead,
        trail,
        zoom,
    ))
}

/// How far from where it was sent a scroll may end and still count as
/// landed: platforms round the offsets of the scroll and of each `ScrollBy`
/// during it to device pixels.
const LANDING_SLACK: f32 = 2.0;

/// Where the last `ScrollTo` sent to a scroll view lands: the `ScrollBy`s
/// after it move a running animation's end along with the content.
#[derive(Debug)]
pub(super) struct Landing {
    /// Its number in [`super::ScrollState::issued`].
    issued: u32,
    /// Whether a report showed it applied.
    applied: bool,
    /// Where it goes along the main axis, with the `ScrollBy`s known to be
    /// applied.
    to: f32,
    /// The later ones, by their numbers.
    shifts: Vec<(u32, f32)>,
}

impl Landing {
    pub(super) fn new(issued: u32, to: f32) -> Self {
        Self {
            issued,
            applied: false,
            to,
            shifts: Vec::new(),
        }
    }

    /// The platform applied the first `count` scrolls the core issued.
    pub(super) fn applied(&mut self, count: u32) {
        self.applied |= self.issued <= count;
        let to = &mut self.to;
        self.shifts.retain(|&(n, by)| {
            if n <= count {
                *to += by;
            }
            n > count
        });
    }
}

/// Whether a scroll view's sticky ranges hold a view or row in place: its
/// built-in bar, which stays over the viewport, is not one.
pub(super) fn holds_any(ranges: &[StickyRange]) -> bool {
    ranges.iter().any(|range| !range.pinned)
}

impl<M: TextEngine> Core<M> {
    /// Whether scroll view `id`, at rest at `offset` (`onScrollEnd`), is
    /// where the last `ScrollTo` sent it, or where the user took it. `None`
    /// without one, or while the end can be that of a scroll before it.
    pub(super) fn scroll_landed(
        &self,
        id: crate::NodeId,
        offset: crate::Point<Points>,
    ) -> Option<bool> {
        let node = &self.nodes[self.key(id).ok()? as usize];
        let scroll = node.scroll.as_ref()?;
        let landing = scroll.landing.as_ref().filter(|l| l.applied)?;
        let at = if scroll.horizontal {
            offset.x.0
        } else {
            offset.y.0
        };
        let bounds = scroll_bounds(node);
        let landed = |to: f32| (at - clamp_bounds(to, bounds)).abs() <= LANDING_SLACK;
        // A `ScrollBy` on its way may have reached the platform or not.
        let mut to = landing.to;
        Some(
            landed(to)
                || landing.shifts.iter().any(|&(_, by)| {
                    to += by;
                    landed(to)
                }),
        )
    }
}

fn clamp_bounds(offset: f32, bounds: Option<(f32, f32)>) -> f32 {
    match bounds {
        Some((min, max)) => offset.clamp(min, max),
        None => offset,
    }
}

impl Asked {
    /// Where `at` ends up with the asked scroll applied.
    pub(super) fn target(&self, at: f32, bounds: Option<(f32, f32)>) -> f32 {
        match self.to {
            Some((to, _)) => clamp_bounds(to + self.by, bounds),
            None => at + self.by,
        }
    }

    /// Whether it goes to an offset, not only by some.
    pub(super) fn is_absolute(&self) -> bool {
        self.to.is_some()
    }

    /// Where `at` shows once the instant asked scroll is applied: an
    /// animated scroll not applied yet has not moved the content.
    pub(super) fn shown(&self, at: f32, bounds: Option<(f32, f32)>) -> f32 {
        match self.to {
            Some((to, false)) => clamp_bounds(to + self.by, bounds),
            _ => at + self.by,
        }
    }

    /// Whether the asked scroll is only by `ahead`, which the offset of its
    /// view already has ([`super::ScrollState::ahead`]).
    pub(super) fn is_ahead(&self, ahead: f32) -> bool {
        self.to.is_none() && self.by == ahead
    }

    /// Accumulated unclamped target of an instant outer `ScrollTo`, if one is
    /// queued (for reconciling an outer list's logical offset after its bounds
    /// refresh in a later layout round).
    pub(super) fn instant_target(&self) -> Option<f32> {
        match self.to {
            Some((to, false)) => Some(to + self.by),
            _ => None,
        }
    }
}

/// What a parent-viewport list is virtualized against in this update, in the
/// points of the view's content: what shows of it at a zoom of 2 is half the
/// view's size.
#[derive(Debug, Clone, Copy)]
pub(super) struct OuterInput {
    /// The view.
    pub(super) view: Key,
    /// The view's zoom: what is asked of it is in the points it scrolls by.
    pub(super) zoom: f32,
    /// Where the list's content starts in the view's content.
    pub(super) start: f32,
    /// The offset the view's scrolls go to, its pending scrolls included.
    pub(super) offset: f32,
    /// Its viewport's size.
    pub(super) viewport: f32,
    /// The earliest offset it scrolls to (negative under a leading inset).
    pub(super) min: f32,
    /// The furthest it scrolls.
    pub(super) max: f32,
    /// None of the scrolls issued to it is pending.
    pub(super) settled: bool,
    /// Where the cells start in the list: its border and padding, along
    /// the main and the cross axis.
    pub(super) inset: (f32, f32),
    /// The cross size of the list's content box.
    pub(super) cross: f32,
}

/// The layout style of a list's spacer: `len` along its main axis.
fn spacer_style(horizontal: bool, len: f32) -> taffy::Style {
    let len = taffy::Dimension::length(len.max(0.0));
    taffy::Style {
        size: if horizontal {
            taffy::Size {
                width: len,
                height: taffy::Dimension::auto(),
            }
        } else {
            taffy::Size {
                width: taffy::Dimension::auto(),
                height: len,
            }
        },
        flex_shrink: 0.0,
        ..Default::default()
    }
}

/// The main-axis offset a plain scroll view's lists virtualize against:
/// the reported one with every scroll not applied yet (an animated one's
/// target included, so the rows it goes to render) and the ones asked
/// this commit. What shows meanwhile is `Core::content_offset`'s.
fn scroll_offset(node: &super::Node) -> f32 {
    let scroll = node.scroll.as_ref().expect("scroll");
    let reported = if scroll.horizontal {
        scroll.offset.0
    } else {
        scroll.offset.1 - scroll.ahead
    };
    let at = replay(reported, &scroll.pending);
    scroll
        .asked
        .as_ref()
        .map_or(at, |asked| asked.target(at, scroll_bounds(node)))
}

impl<M: TextEngine> Core<M> {
    /// `viewport` of list `key`: switches its mode while its native view
    /// is not sent yet; later, warns once and keeps it.
    pub(super) fn set_list_viewport(&mut self, key: Key, mode: ListViewport) {
        let node = &self.nodes[key as usize];
        let Some(list) = node.list.as_ref() else {
            return;
        };
        let parent = mode == ListViewport::Parent;
        if list.parent == parent {
            return;
        }
        let id = node.id;
        let (created, layout) = (node.created, node.layout);
        // A list that was a component's view before it took its kind may
        // have its first `Create` among the items until they go.
        // Other views' wait for the end of the round: it is one pass then.
        if (self.retags.as_deref()).is_some_and(|r| r.unmade.contains_key(&id)) {
            self.drop_retagged();
        }
        let create = created.then(|| {
            self.mount
                .iter()
                .position(|m| matches!(m, MountItem::Create { id: c, .. } if *c == id))
        });
        if create == Some(None) {
            // Made in an earlier batch.
            let list = self.nodes[key as usize].list.as_mut().expect("list");
            if list.warned & ignored::VIEWPORT == 0 {
                list.warned |= ignored::VIEWPORT;
                log::warn!(
                    target: "js",
                    "List {id}: `viewport` is fixed when the list is made; the change is ignored (render a new list)"
                );
            }
            return;
        }
        let layout = layout.expect("list layout");
        let list = self.nodes[key as usize].list.as_mut().expect("list");
        let watched = list.watches_scroll_ownership();
        list.set_parent(parent);
        let watched_changed = watched != list.watches_scroll_ownership();
        self.mark_relations_dirty();
        // Switching modes changes whether the list watches the scroll
        // lifecycle itself.
        if watched_changed {
            self.mark(key, dirty::EVENTS);
        }
        let list = self.nodes[key as usize].list.as_mut().expect("list");
        if parent {
            let len = list.content_len();
            let spacer = self.layout.new_leaf(spacer_style(list.horizontal, len));
            self.layout.add_child(layout, spacer);
            list.spacer = Some((spacer, len));
            self.parent_lists.push(key);
            self.outer_moved = true;
        } else {
            if let Some((spacer, _)) = list.spacer.take() {
                self.layout.remove(spacer);
            }
            self.parent_lists.retain(|&k| k != key);
            self.forget_outer(key);
        }
        self.layout.mark_dirty(layout);
        self.needs_layout = true;
        if let Some(Some(at)) = create {
            let kind = if parent {
                ViewKind::View
            } else {
                ViewKind::Scroll
            };
            self.mount[at] = MountItem::Create { id, kind };
            // Parent mode clips its cells; a scroll view gets its config.
            let refreshing = self.nodes[key as usize]
                .scroll
                .as_ref()
                .is_some_and(|s| s.refreshing);
            let flags = match (parent, refreshing) {
                // Its children are read in screen order (`ViewProps::screen_order`).
                (true, _) => dirty::VIEW | dirty::VIEW_PROPS,
                (false, false) => dirty::VIEW | dirty::SCROLL,
                (false, true) => dirty::VIEW | dirty::SCROLL | dirty::REFRESHING,
            };
            self.mark(key, flags);
            self.tell_direction(key);
            self.smooth_stale |= !parent && self.smooth_windows;
        }
        if parent {
            self.warn_ignored(key);
        }
    }

    /// Gives list `key`'s spacer its content length (and its axis, with
    /// `axis`); a change lays the page out again in this commit.
    pub(super) fn sync_spacer(&mut self, key: Key, axis: bool) {
        let Some(list) = self.nodes[key as usize].list.as_mut() else {
            return;
        };
        let Some((spacer, len)) = list.spacer else {
            return;
        };
        let new = list.content_len();
        if new == len && !axis {
            return;
        }
        list.spacer = Some((spacer, new));
        self.layout
            .set_style(spacer, spacer_style(list.horizontal, new));
        self.needs_layout = true;
        self.extent_changed = true;
    }

    /// Finds the view each parent-viewport list is virtualized against
    /// (after views moved), keeps the scroll views' lists of them, and
    /// orders the lists outer ones first.
    pub(super) fn resolve_outer(&mut self) {
        self.outer_moved = false;
        for i in 0..self.parent_lists.len() {
            let key = self.parent_lists[i];
            let found = self.find_outer(key);
            let list = self.nodes[key as usize].list.as_mut().expect("list");
            let old = std::mem::replace(&mut list.outer, found);
            if old.map(|o| o.view) == found.map(|o| o.view) {
                continue;
            }
            list.dirty = true;
            // Its sticky cells go to the new view with ranges in its offsets.
            let had_sticky = !std::mem::take(&mut list.sent_sticky).is_empty();
            if let Some(old) = old
                && let Some(scroll) = self
                    .nodes
                    .get_mut(old.view as usize)
                    .and_then(|n| n.scroll.as_mut())
            {
                scroll.dependents.retain(|&k| k != key);
                if had_sticky {
                    self.sticky_views.push(old.view);
                }
            }
            if let Some(found) = found
                && found.scrolls
                && let Some(scroll) = self.nodes[found.view as usize].scroll.as_mut()
            {
                scroll.dependents.push(key);
            }
        }
        let nodes = &self.nodes;
        self.parent_lists.sort_by_key(|&k| {
            nodes[k as usize]
                .list
                .as_ref()
                .and_then(|l| l.outer)
                .map_or(0, |o| o.depth)
        });
    }

    /// The nearest scroll view around list `key` on its axis, else the root
    /// view it is in; `None` out of the tree.
    fn find_outer(&self, key: Key) -> Option<Outer> {
        let horizontal = self.nodes[key as usize].list.as_ref()?.horizontal;
        let mut depth = 0;
        let mut k = self.nodes[key as usize].parent;
        while k != NO_KEY {
            depth += 1;
            let n = &self.nodes[k as usize];
            if k == self.root || n.kind.is_root() {
                return Some(Outer {
                    view: k,
                    scrolls: false,
                    depth,
                });
            }
            let scrolls = match n.kind {
                Kind::Scroll => n
                    .scroll
                    .as_ref()
                    .is_some_and(|s| s.horizontal == horizontal),
                Kind::List => n
                    .list
                    .as_ref()
                    .is_some_and(|l| !l.parent && l.horizontal == horizontal),
                _ => false,
            };
            if scrolls {
                return Some(Outer {
                    view: k,
                    scrolls: true,
                    depth,
                });
            }
            k = n.parent;
        }
        None
    }

    /// Whether moving `key` can move a list in its parent's viewport: it is
    /// one, or a view with children (a text block holds no lists).
    pub(super) fn may_hold_page_list(&self, key: Key) -> bool {
        let node = &self.nodes[key as usize];
        node.list.as_ref().is_some_and(|l| l.parent)
            || (node.kind != Kind::Text && !node.children.is_empty())
    }

    /// List `key` leaves the view it was virtualized against.
    pub(super) fn forget_outer(&mut self, key: Key) {
        let Some(list) = self.nodes[key as usize].list.as_mut() else {
            return;
        };
        let had_sticky = !std::mem::take(&mut list.sent_sticky).is_empty();
        if let Some(outer) = list.outer.take()
            && let Some(scroll) = self
                .nodes
                .get_mut(outer.view as usize)
                .and_then(|n| n.scroll.as_mut())
        {
            scroll.dependents.retain(|&k| k != key);
            if had_sticky {
                self.sticky_views.push(outer.view);
            }
        }
    }

    /// The sticky cells of list `key`, in the viewport of `view`, changed
    /// from `old`: the cells that became sticky go on top of the list's
    /// other cells (the platforms keep the cells of a scroll view's own
    /// list on top), and the view's sticky cells are sent again.
    pub(super) fn page_sticky_changed(&mut self, key: Key, view: Key, old: &[StickyRange]) {
        let list = self.nodes[key as usize].list.as_ref().expect("list");
        let id = self.nodes[key as usize].id;
        let new: Vec<u32> = list
            .sent_sticky
            .iter()
            .map(|r| r.cell)
            .filter(|c| !old.iter().any(|o| o.cell == *c))
            .collect();
        for cell in new {
            self.mount.push(MountItem::Insert {
                parent: id,
                child: cell,
                before: None,
            });
        }
        self.sticky_views.push(view);
    }

    /// Where a cell inserted into list `key` in its parent's viewport goes:
    /// below its sticky cells.
    pub(super) fn below_sticky(&self, key: Key, child: Key) -> Option<crate::NodeId> {
        let list = self.nodes[key as usize].list.as_ref()?;
        let child = self.nodes[child as usize].id;
        list.sent_sticky.iter().map(|r| r.cell).find(|&c| {
            c != child
                && self.key(c).is_ok_and(|k| {
                    self.nodes[k as usize].parent == key && self.nodes[k as usize].created
                })
        })
    }

    /// The native scroll view's own and nested lists' ranges, plus CSS
    /// sticky views. Remount replays the same data without restacking.
    pub(super) fn sticky_ranges(&self, view: Key) -> Vec<StickyRange> {
        let node = &self.nodes[view as usize];
        // A parent-viewport list mounts as a plain view. Its scroll view
        // receives these ranges through `dependents` below.
        if node.list.as_ref().is_some_and(|list| list.parent) {
            return Vec::new();
        }
        let Some(scroll) = node.scroll.as_ref().filter(|s| !s.behavior.zooms()) else {
            return Vec::new();
        };
        let mut all: Vec<StickyRange> = node
            .list
            .as_ref()
            .map(|l| l.sent_sticky.clone())
            .unwrap_or_default();
        for &d in &scroll.dependents {
            if let Some(list) = self.nodes[d as usize].list.as_ref() {
                all.extend_from_slice(&list.sent_sticky);
            }
        }
        // And its `position: sticky` views'.
        all.extend_from_slice(&scroll.view_sticky);
        // By cell, its built-in bar last: the platforms raise the cells in
        // this order, and the bar draws over the viewport, rows included.
        let bar = scroll.bar.as_ref().map(|b| b.0);
        all.sort_by_key(|r| (Some(r.cell) == bar, r.cell));
        all
    }

    /// Sends each view in `sticky_views` its sticky cells: its lists' in
    /// its viewport, its own when it is a list, and its sticky views'
    /// ([`super::sticky`]).
    pub(super) fn send_page_sticky(&mut self) {
        let mut views = std::mem::take(&mut self.sticky_views);
        views.sort_unstable();
        views.dedup();
        for view in views {
            let Some(node) = self.nodes.get(view as usize).filter(|node| node.created) else {
                continue;
            };
            let Some(scroll) = node.scroll.as_ref() else {
                continue;
            };
            let all = self.sticky_ranges(view);
            if all == scroll.page_sticky {
                continue;
            }
            let id = node.id;
            let cells = all
                .iter()
                .map(|r| StickyCell {
                    cell: r.cell,
                    start: Points(r.start),
                    end: Points(r.end),
                    offset: r.offset,
                    pinned: r.pinned,
                })
                .collect();
            let holds = usize::from(holds_any(&all));
            let others = self.holds_others(&scroll.page_sticky, &all);
            let sent = &mut (self.nodes[view as usize].scroll.as_mut())
                .expect("scroll")
                .page_sticky;
            let held = usize::from(holds_any(sent));
            *sent = all;
            self.pinning_scrolls = self.pinning_scrolls + holds - held;
            if others {
                self.forget_anchor_paths();
            }
            self.mount.push(MountItem::StickyCells { id, cells });
        }
    }

    /// Whether a view of `anchor_paths` can stick with only one of `before`
    /// and `after`, a scroll view's ranges: ranges that only move, and those
    /// of other views, leave what holds the overlays' anchors as it is.
    fn holds_others(&self, before: &[StickyRange], after: &[StickyRange]) -> bool {
        let cells = |ranges: &[StickyRange], cell| ranges.iter().any(|r| r.cell == cell);
        let paths = self.anchor_paths.borrow();
        if paths.is_empty()
            || before
                .iter()
                .map(|r| r.cell)
                .eq(after.iter().map(|r| r.cell))
        {
            return false;
        }
        (before.iter().chain(after)).any(|r| {
            self.key(r.cell).is_ok_and(|key| paths.contains(key))
                && cells(before, r.cell) != cells(after, r.cell)
        })
    }

    /// Node `key`, a view parent-viewport lists were virtualized against,
    /// is released with these lists: they find theirs again.
    pub(super) fn outer_released(&mut self, dependents: &[Key]) {
        for &d in dependents {
            if let Some(list) = self.nodes.get_mut(d as usize).and_then(|n| n.list.as_mut()) {
                list.outer = None;
                list.dirty = true;
            }
        }
        self.outer_moved = true;
    }

    /// Where list `key` is in the view it is virtualized against, and
    /// where that view is; `None` while the list or a view between them is
    /// not laid out.
    pub(super) fn outer_input(&mut self, key: Key) -> Option<OuterInput> {
        let node = &self.nodes[key as usize];
        let list = node.list.as_ref()?;
        let outer = list.outer?;
        let horizontal = list.horizontal;
        let l = self.rounded_layout(node.layout?);
        let (inset, cross) = if horizontal {
            (
                (l.border.left + l.padding.left, l.border.top + l.padding.top),
                l.size.height - l.border.top - l.border.bottom - l.padding.top - l.padding.bottom,
            )
        } else {
            (
                (l.border.top + l.padding.top, l.border.left + l.padding.left),
                l.size.width - l.border.left - l.border.right - l.padding.left - l.padding.right,
            )
        };
        let main = |x: Points, y: Points| if horizontal { x.0 } else { y.0 };
        let mut start = inset.0;
        let mut outer_anchors = false;
        let mut k = key;
        while k != outer.view {
            let n = &self.nodes[k as usize];
            let mut at = main(n.frame.origin.x, n.frame.origin.y);
            if at.is_nan() || n.parent == NO_KEY {
                return None;
            }
            if let Some(parent) = self.nodes[n.parent as usize].list.as_ref()
                && parent.horizontal == horizontal
            {
                let extent = match n.slot? {
                    super::CellSlot::Item(slot) => {
                        let index = parent.slots[slot as usize].ready()?;
                        parent.row_extent(index)
                    }
                    _ => main(n.frame.size.width, n.frame.size.height),
                };
                at -= parent.border_start;
                outer_anchors |= at < parent.offset && at + extent <= parent.offset;
            }
            start += at;
            k = n.parent;
        }
        let view = &self.nodes[outer.view as usize];
        let mut zoom = 1.0;
        let (offset, viewport, min, max, settled) = if !outer.scrolls {
            let size = if outer.view == self.root {
                self.viewport
            } else {
                let l = self.rounded_layout(view.layout?);
                crate::geometry::size_pt(l.size.width, l.size.height)
            };
            (0.0, main(size.width, size.height), 0.0, 0.0, true)
        } else {
            let scroll = view.scroll.as_ref()?;
            match view.list.as_ref() {
                Some(own) => {
                    let (min, max) = own.offset_limits();
                    (
                        own.offset,
                        own.viewport,
                        min,
                        max,
                        own.settled() && scroll.asked.is_none(),
                    )
                }
                None => {
                    let viewport = main(view.frame.size.width, view.frame.size.height);
                    let (min, max) = scroll_bounds(view)?;
                    zoom = scroll.zoom;
                    (
                        scroll_offset(view) / zoom,
                        viewport / zoom,
                        min / zoom,
                        max / zoom,
                        scroll.pending.is_empty() && scroll.asked.is_none(),
                    )
                }
            }
        };
        self.nodes[key as usize].list.as_mut()?.outer_anchors = outer_anchors;
        Some(OuterInput {
            view: outer.view,
            zoom,
            start,
            offset,
            viewport,
            min,
            max,
            settled,
            inset,
            cross: cross.max(0.0),
        })
    }

    /// A parent-viewport list asks its view to scroll to `to` (animated or
    /// not), then by `by`: summed with the other asks of the commit and
    /// sent at its end. The view's lists follow at once.
    pub(super) fn ask_outer(&mut self, view: Key, to: Option<(f32, bool)>, by: f32) {
        let node = &mut self.nodes[view as usize];
        let Some(scroll) = node.scroll.as_mut() else {
            // A root view: nothing scrolls.
            return;
        };
        if scroll.key_target().is_some() && to.is_none() {
            // Refining the edge already accounts for row-height changes.
            return;
        }
        let asked = match &mut scroll.asked {
            Some(asked) => asked,
            None => {
                self.outer_asked.push(view);
                scroll.asked.insert(Asked::default())
            }
        };
        if let Some(to) = to {
            *asked = Asked {
                key: false,
                to: Some(to),
                by: 0.0,
            };
        }
        asked.by += by;
        if let Some(own) = node.list.as_mut() {
            // A list of its own moves its window as for its own commands.
            match asked.to {
                Some((to, false)) => own.jump(own.clamped(to + asked.by)),
                _ => own.scroll_for_child(by),
            }
            own.dirty = true;
        }
        self.dependents_dirty(view);
    }

    /// Scrolls plain scroll view `view` down to `to` with this batch, and
    /// moves its offset there now: what culling makes next and the next
    /// layout should not wait for the platform's report. The scroll asked and
    /// the offset both have the distance, so it is noted as counted.
    pub(super) fn scroll_ahead(&mut self, view: Key, to: f32) {
        let Some(scroll) = self.nodes[view as usize].scroll.as_mut() else {
            return;
        };
        let by = to - scroll.offset.1;
        scroll.offset.1 = to;
        // An edge asked by a key takes no scroll beside its own.
        if scroll.key_target().is_none() {
            scroll.ahead += by;
        }
        self.ask_outer(view, None, by);
    }

    /// The lists virtualized against scroll view `view` update in the
    /// next round.
    pub(super) fn dependents_dirty(&mut self, view: Key) {
        let count = self.nodes[view as usize]
            .scroll
            .as_ref()
            .map_or(0, |s| s.dependents.len());
        for i in 0..count {
            let d = self.nodes[view as usize]
                .scroll
                .as_ref()
                .expect("scroll")
                .dependents[i];
            if let Some(list) = self.nodes[d as usize].list.as_mut() {
                list.dirty = true;
            }
        }
    }

    /// Sends the scrolls the lists asked of their views in this commit:
    /// growing content comes first (it is queued already), a scroll back
    /// goes before the view's content shrinks.
    pub(super) fn send_outer_scrolls(&mut self) {
        for view in std::mem::take(&mut self.outer_asked) {
            self.send_outer_scroll(view);
        }
    }

    /// Sends what was asked of scroll view `view` so far in this commit
    /// (nothing when nothing was). An app's own `ScrollTo` calls it first,
    /// so the scrolls reach the output in the order the app asked them.
    pub(super) fn send_outer_scroll(&mut self, view: Key) {
        let batch = self.batches;
        let Some(node) = self.nodes.get_mut(view as usize) else {
            return;
        };
        let id = node.id;
        let Some(scroll) = node.scroll.as_mut() else {
            return;
        };
        let Some(asked) = scroll.asked.take() else {
            return;
        };
        let horizontal = scroll.horizontal;
        let content_item = scroll.content_item.filter(|&(b, _)| b == batch);
        let bounds = scroll_bounds(&self.nodes[view as usize]);
        let along = |v: f32| {
            if horizontal {
                (Points(v), Points::ZERO)
            } else {
                (Points::ZERO, Points(v))
            }
        };
        // Emit relative compensation before any `ScrollTo` so mount order
        // always matches issued sequence numbers: an instant `ScrollTo`
        // absorbs `asked.by` into one clamped jump, while an animated
        // `ScrollTo` starts from the compensated offset and lands at the
        // clamped `to + asked.by`.
        let (to, by) = match asked.to {
            Some((to, animated)) => (
                Some((clamp_bounds(to + asked.by, bounds), animated)),
                if animated { asked.by } else { 0.0 },
            ),
            None => (None, asked.by),
        };
        if by != 0.0 {
            let node = &mut self.nodes[view as usize];
            match node.list.as_mut() {
                Some(own) => own.issue_scroll_by(by),
                None => issue(node.scroll.as_mut().expect("scroll"), PendingScroll::By(by)),
            }
            let (dx, dy) = along(by);
            let item = MountItem::ScrollBy { id, dx, dy };
            let before = (by < 0.0)
                .then_some(content_item)
                .flatten()
                .and_then(|(_, i)| {
                    let start = i.max(self.after_mounted_scroll(id));
                    let at = self.mount.get(start..)?.iter().position(
                        |m| matches!(m, MountItem::ScrollContent { id: c, .. } if *c == id),
                    )?;
                    Some(start + at)
                });
            match before {
                Some(at) => self.mount.insert(at, item),
                None => self.mount.push(item),
            }
        }
        if let Some((to, animated)) = to {
            let node = &mut self.nodes[view as usize];
            match node.list.as_mut() {
                Some(own) => {
                    if !animated {
                        own.jump(to);
                    }
                    own.issue_scroll_to(to, animated);
                }
                None => issue(
                    node.scroll.as_mut().expect("scroll"),
                    PendingScroll::To {
                        offset: to,
                        animated,
                    },
                ),
            }
            let (x, y) = along(to);
            self.mount.push(MountItem::Command {
                id,
                command: Command::ScrollTo { x, y, animated },
            });
        }
        // Nothing is left to replay: the offset stands until the next report.
        if let Some(scroll) = self.nodes[view as usize].scroll.as_mut()
            && scroll.pending.is_empty()
        {
            scroll.ahead = 0.0;
        }
    }

    /// A plain scroll view `key` was sent a scroll of the core's (each one
    /// counts: platforms report how many they applied); its lists replay
    /// it over reports that predate it.
    pub(super) fn scroll_issued(&mut self, key: Key, scroll: PendingScroll) {
        let Some(state) = self.nodes[key as usize].scroll.as_mut() else {
            return;
        };
        issue(state, scroll);
        if !state.dependents.is_empty() {
            self.dependents_dirty(key);
        }
    }

    /// Notes a `ScrollTo` of scroll view `key` as it is mounted. The view
    /// goes where that puts it, not back to an edge, unless a key asked for
    /// one since.
    #[inline]
    pub(super) fn scroll_sent(&mut self, key: Key, at: (f32, f32), animated: bool) {
        let node = &mut self.nodes[key as usize];
        let ends = node.events.contains(EventKind::ScrollEnd);
        let Some(scroll) = node.scroll.as_deref_mut() else {
            return;
        };
        if scroll.asked.is_none() || scroll.key_target().is_none() {
            scroll.edge = None;
        }
        let offset = if scroll.horizontal { at.0 } else { at.1 };
        let issued = scroll.issued.wrapping_add(1);
        scroll.issued = issued;
        scroll.target = Some((issued, scroll_to_offset(scroll, at)));
        scroll.landing = ends.then(|| Box::new(Landing::new(issued, offset)));
        let dependents = !scroll.dependents.is_empty();
        if dependents || !scroll.pending.is_empty() {
            let to = PendingScroll::To { offset, animated };
            push_pending(&mut scroll.pending, issued, to);
        }
        if dependents {
            self.dependents_dirty(key);
        }
    }

    /// Warns once of each prop list `key` ignores in its parent's
    /// viewport: they are the scroll view's around it, or need a scroll
    /// view of the list's own.
    pub(super) fn warn_ignored(&mut self, key: Key) {
        let node = &self.nodes[key as usize];
        let Some(list) = node.list.as_ref().filter(|l| l.parent) else {
            return;
        };
        let mut bits = list.ignored;
        if [
            EventKind::Scroll,
            EventKind::ScrollEnd,
            EventKind::ScrollDragStart,
            EventKind::ScrollDragEnd,
            EventKind::MomentumStart,
            EventKind::MomentumEnd,
        ]
        .into_iter()
        .any(|e| node.events.contains(e))
        {
            bits |= ignored::ON_SCROLL;
        }
        if node.events.contains(EventKind::Refresh) {
            bits |= ignored::REFRESH;
        }
        if let Some(scroll) = node.scroll.as_ref() {
            if scroll.scroll_value.is_some() {
                bits |= ignored::SCROLL_VALUE;
            }
            if scroll.refreshing
                || scroll.pull_value.is_some()
                || scroll.behavior.refresh_indicator.is_some()
            {
                bits |= ignored::REFRESH;
            }
            // The app's refresh indicator counts as refresh above, and its
            // window's `smoothWheel` is none of its own.
            let behavior = ScrollBehavior {
                refresh_indicator: None,
                smooth_wheel: scroll.behavior.smooth_wheel
                    && node.prop_bits & prop_bit::OWN_SMOOTH_WHEEL != 0,
                ..scroll.behavior.clone()
            };
            if behavior != ScrollBehavior::default()
                || scroll.keyboard_dismiss != crate::ops::KeyboardDismissMode::None
            {
                bits |= ignored::BEHAVIOR;
            }
            if scroll.scrollbar != crate::ScrollbarSetting::Shown {
                bits |= ignored::SCROLLBAR;
            }
        }
        let new = bits & !list.warned;
        if new == 0 {
            return;
        }
        let id = node.id;
        self.nodes[key as usize].list.as_mut().expect("list").warned |= new;
        for (bit, what, why) in IGNORED {
            if new & bit != 0 {
                log::warn!(target: "js", "List {id} (viewport=\"parent\") ignores {what}: {why}");
            }
        }
    }
}

/// Counts a scroll sent to a plain scroll view, kept for its lists' replay
/// while it has any. One sent while it had a list may still be there after the
/// last one went, and is replayed until the platform reports it: so are those
/// sent after it.
fn issue(scroll: &mut ScrollState, pending: PendingScroll) {
    scroll.issued = scroll.issued.wrapping_add(1);
    if let Some((n, (x, y))) = scroll.target.as_mut() {
        *n = scroll.issued;
        if let PendingScroll::By(by) = pending {
            if scroll.horizontal {
                *x += by;
            } else {
                *y += by;
            }
        }
    }
    if let Some(landing) = scroll.landing.as_mut()
        && let PendingScroll::By(by) = pending
    {
        landing.shifts.push((scroll.issued, by));
    }
    if !scroll.dependents.is_empty() || !scroll.pending.is_empty() {
        push_pending(&mut scroll.pending, scroll.issued, pending);
    }
}

const AROUND: &str = "the scroll view around the list scrolls it";
const OWN: &str = "it needs a scroll view of its own (viewport=\"own\")";

/// What each [`ignored`] bit stands for, and why.
const IGNORED: [(u16, &str, &str); 8] = [
    (ignored::INVERTED, "`inverted`", OWN),
    (ignored::FOLLOW_END, "`maintainVisibleContentPosition`", OWN),
    (ignored::ALIGNMENT, "`alignment`", OWN),
    (
        ignored::ON_SCROLL,
        "`onScroll` and the other scroll events",
        AROUND,
    ),
    (ignored::SCROLL_VALUE, "`scrollValue`", AROUND),
    (
        ignored::REFRESH,
        "`refreshing`, `onRefresh`, `pullValue` and `refreshIndicator`",
        AROUND,
    ),
    (
        ignored::BEHAVIOR,
        "paging, snapping, `contentInset`, `scrollbarInset`, `contentOffset`, `bounces`, `scrollsToTop`, `smoothWheel`, `wheelMomentum`, `wheelLineHeight`, `scrollable` and `keyboardDismissMode`",
        AROUND,
    ),
    (ignored::SCROLLBAR, "`scrollbar`", AROUND),
];

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use crate::geometry::{rect, size_pt};

    /// The range a parent-viewport list clamps its outer scroll view to
    /// zooms with the content the platform scrolls over.
    #[test]
    fn scroll_bounds_zoom_content_before_adding_the_trailing_inset() {
        let inherited = Rc::new(super::super::Inherited::default());
        let mut node = super::super::Node::new(2, super::super::Kind::Scroll, &inherited);
        node.frame = rect(0.0, 0.0, 300.0, 300.0);
        let scroll = node.scroll.as_mut().expect("a scroll view");
        scroll.content = Some(size_pt(320.0, 1000.0));
        scroll.zoom = 2.0;
        scroll.behavior.content_inset.bottom = Points(50.0);

        // 1000 at scale 2, the bottom inset of 50, less the viewport's 300.
        assert_eq!(scroll_bounds(&node), Some((0.0, 1750.0)));
    }
}
