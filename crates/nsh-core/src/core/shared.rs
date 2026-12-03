//! Shared elements (`sharedElement`, `View::shared_element`): a view that
//! leaves and a view that comes in the same commit carrying the same key
//! are one element moving. The new view starts at the frame the old one
//! showed at and moves to its own with its `sharedTransition` (a layout
//! animation of its frame alone, `layout_scope.rs`'s), natively, as
//! Compose's `sharedElement` and Framer Motion's `layoutId` do.
//!
//! The pair is found in the commit: the old view's frame is taken as it is
//! released (in the window, through the scroll views and list cells around
//! it, `follow.rs`'s walk), the new one's after this commit's layout. No
//! lookahead and no snapshot: both ends are live views the core laid out.
//! A source that does not show (a spare list cell, a view never laid out)
//! pairs with nothing, and the new view appears as it would without a key.
//! With reduced motion the new view is placed at once.
//!
//! A view keyed with `sharedBounds` (`View::shared_bounds`) is a container
//! whose content differs at its two ends (a card opening as its detail):
//! its bounds move the same way, and the content crossfades: the new view
//! fades in from the old one's corners to its own while the old one, when
//! it is the view taken out, fades out (a layout animation's delete phase)
//! moving onto the new bounds, as Compose's `sharedBounds` does.
//!
//! While it moves, the view draws above the views around it: it and each
//! view it is in up to the window's root go on top of their siblings (as
//! a `zIndex` above every other one would put them, through the same
//! native restacking on each platform), and go back to their places when
//! the move has settled. Views that clip it (a scroll view it is in, a
//! parent with `overflow: hidden`) still do.
//!
//! Nothing runs while no view carries a key: the keys are kept beside the
//! nodes, removing a view looks at them only while there is one, and the
//! commit returns at once on empty lists.

use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::{Core, Key, NO_KEY};
use crate::{
    LayoutAnimation, LayoutCurve, LayoutProperty, LayoutTransition, MountItem, NodeId,
    SharedElementPair, Transition, TransitionProps,
    element::task::{Action, Task, act_after},
    geometry::{Bounds, Points, point, px},
    style::ViewStyle,
    text::TextEngine,
};

/// The `zIndex` a moving shared element and the views it is in take: above
/// any an app gives, below the built-in scroll bars (`stack_rank`).
const LIFTED: i32 = i32::MAX - 1;

/// What a view that is a shared element holds.
#[derive(Debug, Default)]
pub(super) struct Shared {
    /// Its key; `None` while only its transition is set.
    key: Option<Arc<str>>,
    /// How it moves from where its pair showed; `None`: the default.
    transition: Option<LayoutTransition>,
    /// Keyed with `sharedBounds`: its content crossfades with its pair's.
    bounds: bool,
}

/// A keyed view taken out in this commit.
#[derive(Debug)]
struct Leaving {
    name: Arc<str>,
    /// Where it showed in the window.
    frame: Bounds<Points>,
    /// Its parent (key and id), where it moves to its pair's bounds.
    parent: (Key, NodeId),
    id: NodeId,
    /// Its style as mounted (corners for `sharedBounds`).
    style: Box<ViewStyle>,
}

/// A shared element's move when it has no `sharedTransition`.
pub(crate) const DEFAULT_SHARED_TRANSITION: LayoutTransition =
    LayoutTransition::new(crate::LayoutCurve::EaseInEaseOut, 300.0);

/// The shared elements, kept beside the nodes (few views carry one).
#[derive(Debug, Default)]
pub(super) struct SharedElements {
    /// The views that carry a key or a transition.
    pub(super) views: FxHashMap<Key, Shared>,
    /// Keyed views taken out in this commit, with where they showed.
    leaving: Vec<Leaving>,
    /// Views keyed in this commit (made with a key, or given one).
    entering: Vec<(Key, NodeId)>,
    /// The views lifted above their siblings while a shared element moves:
    /// their own `zIndex` and how many moves lift them.
    lifted: FxHashMap<Key, (NodeId, i32, u32)>,
    /// The moves running, by the moving view: the views each lifts, and
    /// the timer that sets them back when it settles.
    moving: FxHashMap<NodeId, Move>,
    /// The pages with an `ios={{ zoomTransition }}` key.
    pub(super) zooming: Vec<Key>,
    /// Of those, the ones whose source may have changed in this commit
    /// (and pages whose shared elements across the stack changed).
    pub(super) zoom_changed: Vec<Key>,
    /// Keys keyed, re-keyed or let go in this commit: the pages showing a
    /// view of one may pair differently with the pages below.
    pub(super) names_changed: Vec<Arc<str>>,
    /// The pages last sent with shared elements across their stack, and
    /// those pairs.
    pub(super) sent: FxHashMap<Key, Vec<SharedElementPair>>,
}

/// A shared element moving: what it lifts until its timer fires.
#[derive(Debug)]
struct Move {
    lifts: Vec<Key>,
    _settled: Task<()>,
}

impl<M: TextEngine> Core<M> {
    /// The view `key` is the shared element `shared` (its bounds alone,
    /// its content crossfading, when `bounds`), or none.
    pub(super) fn set_shared_element(&mut self, key: Key, shared: Option<Arc<str>>, bounds: bool) {
        let Some(shared) = shared else {
            if let Some(s) = self.shared.views.get_mut(&key)
                && s.bounds == bounds
            {
                let old = s.key.take();
                if let Some(old) = old {
                    self.shared_name_changed(&old);
                    if !self.shared.zooming.is_empty() {
                        self.zoom_sources_changed(&old);
                    }
                }
                let Some(s) = self.shared.views.get_mut(&key) else {
                    return;
                };
                s.bounds = false;
                if s.transition.is_none() {
                    self.shared.views.remove(&key);
                }
            }
            return;
        };
        let s = self.shared.views.entry(key).or_default();
        s.bounds = bounds;
        if s.key.as_ref() != Some(&shared) {
            let old = s.key.replace(shared.clone());
            let id = self.nodes[key as usize].id;
            self.shared.entering.push((key, id));
            if let Some(old) = &old {
                self.shared_name_changed(old);
            }
            self.shared_name_changed(&shared);
            if !self.shared.zooming.is_empty() {
                if let Some(old) = old {
                    self.zoom_sources_changed(&old);
                }
                self.zoom_sources_changed(&shared);
            }
        }
    }

    /// How the shared element `key` moves from its pair's frame.
    pub(super) fn set_shared_transition(&mut self, key: Key, transition: Option<LayoutTransition>) {
        match transition {
            Some(t) => self.shared.views.entry(key).or_default().transition = Some(t),
            None => {
                if let Some(s) = self.shared.views.get_mut(&key) {
                    s.transition = None;
                    if s.key.is_none() {
                        self.shared.views.remove(&key);
                    }
                }
            }
        }
    }

    /// View `key` is taken out of its parent: where the shared elements
    /// in its subtree show is noted for views coming with their keys in
    /// this commit.
    pub(super) fn shared_leaving(&mut self, key: Key) {
        let mut pending = vec![key];
        while let Some(k) = pending.pop() {
            pending.extend_from_slice(&self.nodes[k as usize].children);
            let Some(name) = self.shared.views.get(&k).and_then(|s| s.key.clone()) else {
                continue;
            };
            // The pages it paired with (or the one it joins) pair again.
            self.shared_name_changed(&name);
            if let Some(frame) = self.window_frame(k) {
                let node = &self.nodes[k as usize];
                let id = node.id;
                let parent = (
                    node.parent,
                    self.nodes.get(node.parent as usize).map_or(id, |p| p.id),
                );
                let style = self.mounted_view_style(k);
                self.shared.leaving.push(Leaving {
                    name,
                    frame,
                    parent,
                    id,
                    style,
                });
            }
        }
    }

    /// View `key` is put in a parent: the pages its shared elements show
    /// on pair again at the end of the commit.
    pub(super) fn shared_joining(&mut self, key: Key) {
        let mut pending = vec![key];
        while let Some(k) = pending.pop() {
            pending.extend_from_slice(&self.nodes[k as usize].children);
            if let Some(name) = self.shared.views.get(&k).and_then(|s| s.key.clone()) {
                self.shared_name_changed(&name);
            }
        }
    }

    /// View `key` is released: forgotten.
    pub(super) fn shared_released(&mut self, key: Key) {
        // A page released after the shared element it zoomed from (in the
        // same commit) has no options left to send: its key is freed.
        self.shared.zooming.retain(|&k| k != key);
        self.shared.zoom_changed.retain(|&k| k != key);
        self.shared.sent.remove(&key);
        if let Some(name) = self.shared.views.remove(&key).and_then(|s| s.key) {
            self.shared_name_changed(&name);
            if !self.shared.zooming.is_empty() {
                self.zoom_sources_changed(&name);
            }
        }
        // A move it was making ends with it: its timer goes with its node.
        if !self.shared.moving.is_empty() {
            let id = self.nodes[key as usize].id;
            self.settle_shared(id);
        }
    }

    /// Pairs the views keyed in this commit with those released, starting
    /// each at its pair's frame. After the commit's rounds, before scoped
    /// frames are split.
    pub(super) fn pair_shared_elements(&mut self) {
        if self.shared.entering.is_empty() {
            self.shared.leaving.clear();
            return;
        }
        if self.shared.leaving.is_empty() {
            self.shared.entering.clear();
            return;
        }
        let entering = std::mem::take(&mut self.shared.entering);
        let mut leaving = std::mem::take(&mut self.shared.leaving);
        let reduce = self.class_env.reduce_motion;
        for (key, id) in entering {
            let Ok(k) = self.key(id) else { continue };
            if k != key {
                continue;
            }
            let Some(s) = self.shared.views.get(&key) else {
                continue;
            };
            let Some(name) = s.key.as_ref() else { continue };
            let Some(at) = leaving.iter().position(|l| &l.name == name) else {
                continue;
            };
            let transition = s.transition.unwrap_or(DEFAULT_SHARED_TRANSITION);
            let bounds = s.bounds;
            let Leaving {
                frame: from,
                parent: old_parent,
                id: old,
                style: old_style,
                ..
            } = leaving.swap_remove(at);
            if reduce {
                continue;
            }
            let node = &self.nodes[key as usize];
            let target = node.frame;
            if !node.created || !valid(&target) {
                continue;
            }
            let parent = node.parent;
            let Some(origin) = (if parent == NO_KEY || parent == self.root {
                Some(point(px(0.0), px(0.0)))
            } else {
                self.window_frame_unclipped(parent).map(|b| b.origin)
            }) else {
                continue;
            };
            let start = Bounds {
                origin: point(from.origin.x - origin.x, from.origin.y - origin.y),
                size: from.size,
            };
            if start == target {
                continue;
            }
            // Its frames in the batch give way to the move: it starts at
            // its pair's at once, then moves to its own.
            self.mount
                .retain(|m| !matches!(m, MountItem::Frame { id: f, .. } if *f == id));
            self.mount.extend([
                MountItem::LayoutAnimation(LayoutAnimation::default()),
                MountItem::Frame { id, frame: start },
                MountItem::LayoutAnimation(LayoutAnimation {
                    update: Some(transition),
                    ..LayoutAnimation::default()
                }),
                MountItem::Frame { id, frame: target },
                MountItem::LayoutAnimation(LayoutAnimation::default()),
            ]);
            if bounds {
                // Where the old view goes in its parent (as laid out now):
                // onto the new one's bounds.
                let old_target = self.in_parent(
                    old_parent,
                    Bounds {
                        origin: point(origin.x + target.origin.x, origin.y + target.origin.y),
                        size: target.size,
                    },
                );
                self.crossfade(key, id, old, old_target, &old_style, transition);
            }
            self.lift_shared(key, id, &transition);
        }
    }

    /// Shared element `key` (`id`) starts moving with `transition`: it and
    /// the views it is in go above their siblings until it settles.
    fn lift_shared(&mut self, key: Key, id: NodeId, transition: &LayoutTransition) {
        // A move it was still making gives way to this one.
        self.settle_shared(id);
        let mut lifts = Vec::new();
        let mut k = key;
        while k != NO_KEY && k != self.root {
            let node = &mut self.nodes[k as usize];
            let (node_id, parent) = (node.id, node.parent);
            let lifted = self
                .shared
                .lifted
                .entry(k)
                .or_insert((node_id, node.z_index, 0));
            lifted.2 += 1;
            lifts.push(k);
            if node.z_index != LIFTED {
                self.set_shared_z(k, LIFTED);
            }
            k = parent;
        }
        let ms = settle_ms(transition);
        let executor = self.components.executor.clone();
        let settled = act_after(
            &executor,
            id,
            std::time::Duration::from_secs_f32(ms / 1000.0),
            Action::SharedSettled(id),
        );
        self.shared.moving.insert(
            id,
            Move {
                lifts,
                _settled: settled,
            },
        );
    }

    /// Shared element `id` has settled (or moves again): the views it
    /// lifted go back among their siblings.
    pub(super) fn settle_shared(&mut self, id: NodeId) {
        let Some(m) = self.shared.moving.remove(&id) else {
            return;
        };
        for k in m.lifts {
            let Some(lifted) = self.shared.lifted.get_mut(&k) else {
                continue;
            };
            lifted.2 -= 1;
            if lifted.2 != 0 {
                continue;
            }
            let (node_id, z, _) = *lifted;
            self.shared.lifted.remove(&k);
            let node = &mut self.nodes[k as usize];
            // Released, or given another `zIndex` meanwhile: not ours.
            if node.id != node_id || node.z_index != LIFTED {
                continue;
            }
            self.set_shared_z(k, z);
        }
    }

    /// Gives `key` the `zIndex` `z` for a shared element's move, moving its
    /// native view only when that changes where it goes among its
    /// siblings: a view already on top (as most views a move lifts up to
    /// the window's root are) stays, as taking it out of its parent and
    /// putting it back costs the platform a pass over its whole subtree.
    fn set_shared_z(&mut self, key: Key, z: i32) {
        let parent = self.nodes[key as usize].parent;
        let placed = |core: &Self| (parent != NO_KEY).then(|| core.native_before(parent, key));
        let was = placed(self);
        self.nodes[key as usize].z_index = z;
        if placed(self) == was {
            self.rank_noted(key);
        } else {
            self.restack(key);
        }
    }

    /// `sharedBounds`: the new view `id` fades in from the old one's
    /// corners to its own while the old one `old` fades out moving to
    /// `old_target` (the new view's bounds in its parent), both with
    /// `transition`. The old one fades and moves only when it is the view
    /// taken out (it goes with its parent otherwise); its content keeps
    /// its layout, as its frame alone moves.
    fn crossfade(
        &mut self,
        key: Key,
        id: NodeId,
        old: NodeId,
        old_target: Option<Bounds<Points>>,
        old_style: &ViewStyle,
        transition: LayoutTransition,
    ) {
        let to = self.mounted_view_style(key);
        let mut start = to.clone();
        start.opacity = 0.0;
        start.border_radius = old_style.border_radius;
        start.corner_radius = old_style.corner_radius;
        start.transition = None;
        let mut end = to;
        end.transition = Some(style_transition(&transition));
        self.mount
            .retain(|m| !matches!(m, MountItem::ViewStyle { id: v, .. } if *v == id));
        self.mount.extend([
            MountItem::ViewStyle { id, style: start },
            MountItem::ViewStyle { id, style: end },
        ]);
        let Some(at) = self
            .mount
            .iter()
            .position(|m| matches!(m, MountItem::Remove { id: r } if *r == old))
        else {
            return;
        };
        // The layout animation the batch had there goes on after it.
        let before = self.mount[..at]
            .iter()
            .rev()
            .find_map(|m| match m {
                MountItem::LayoutAnimation(a) => Some(*a),
                _ => None,
            })
            .unwrap_or_default();
        // It moves onto the new bounds (an update) as it fades (a delete).
        let fade = LayoutAnimation {
            update: old_target.map(|_| transition).or(before.update),
            delete: Some(LayoutTransition {
                property: LayoutProperty::Opacity,
                ..transition
            }),
            ..before
        };
        self.mount
            .insert(at + 1, MountItem::LayoutAnimation(before));
        self.mount.splice(
            at..at,
            std::iter::once(MountItem::LayoutAnimation(fade))
                .chain(old_target.map(|frame| MountItem::Frame { id: old, frame })),
        );
    }

    /// The view a page `screen` zooms from (`ios={{ zoomTransition }}`):
    /// the shared element `name` laid out outside `screen`, on the page
    /// nearest below it when several carry the key, or none.
    pub(super) fn shared_source(&self, name: &str, screen: Key) -> Option<NodeId> {
        self.shared_source_in(name, screen, false)
    }

    /// [`Self::shared_source`], only from the pages below `screen` in its
    /// stack when `below_only`.
    fn shared_source_in(&self, name: &str, screen: Key, below_only: bool) -> Option<NodeId> {
        let stack = self.nodes[screen as usize].parent;
        let below = |k: Key| -> Option<Option<usize>> {
            // The page it is on, and that page's place in `screen`'s
            // stack (`None`: another stack, ranked last).
            let mut k = k;
            let mut page = NO_KEY;
            while k != NO_KEY {
                if k == screen {
                    return None;
                }
                let n = &self.nodes[k as usize];
                if page == NO_KEY && n.kind == super::Kind::Screen {
                    page = k;
                }
                k = n.parent;
            }
            if page == NO_KEY || stack == NO_KEY || self.nodes[page as usize].parent != stack {
                return Some(None);
            }
            let children = &self.nodes[stack as usize].children;
            let at = children.iter().position(|&c| c == page)?;
            let top = children.iter().position(|&c| c == screen)?;
            Some((at < top).then_some(at))
        };
        self.shared
            .views
            .iter()
            .filter(|(_, s)| s.key.as_deref() == Some(name))
            .filter_map(|(&k, _)| {
                // Laid out (a view scrolled away still counts: the page
                // zooms back into it once the system scrolls it in).
                self.window_frame_unclipped(k)?;
                let rank = below(k)?;
                if below_only && rank.is_none() {
                    return None;
                }
                Some((rank, std::cmp::Reverse(k), k))
            })
            .max()
            .map(|(_, _, k)| self.nodes[k as usize].id)
    }

    /// Shared element `name` was keyed, re-keyed or let go: the pages
    /// showing it are paired again at the end of the commit.
    fn shared_name_changed(&mut self, name: &Arc<str>) {
        if !self.shared.names_changed.contains(name) {
            self.shared.names_changed.push(name.clone());
        }
    }

    /// The page (screen) view `key` is on, the nearest one around it.
    fn page_of(&self, key: Key) -> Option<Key> {
        let mut k = self.nodes[key as usize].parent;
        while k != NO_KEY {
            let n = &self.nodes[k as usize];
            if n.kind == super::Kind::Screen {
                return Some(k);
            }
            k = n.parent;
        }
        None
    }

    /// The shared elements page `screen` brings in over the pages below
    /// it in its stack: each of its own keyed views laid out, with the
    /// view of that key showing on the nearest page below.
    pub(super) fn shared_pairs(&self, screen: Key) -> Vec<SharedElementPair> {
        // Only a page with one below it in a stack brings any in.
        let stack = self.nodes[screen as usize].parent;
        if self.shared.views.is_empty()
            || stack == NO_KEY
            || self.nodes[stack as usize].kind != super::Kind::Stack
            || self.nodes[stack as usize].children.first() == Some(&screen)
        {
            return Vec::new();
        }
        let mut pairs: Vec<(Key, SharedElementPair)> = self
            .shared
            .views
            .iter()
            .filter_map(|(&k, s)| {
                let name = s.key.as_deref()?;
                if self.page_of(k)? != screen {
                    return None;
                }
                self.window_frame_unclipped(k)?;
                let from = self.shared_source_in(name, screen, true)?;
                Some((
                    k,
                    SharedElementPair {
                        from,
                        to: self.nodes[k as usize].id,
                    },
                ))
            })
            .collect();
        // By key: an order that stays the same across commits.
        pairs.sort_unstable_by_key(|&(k, _)| k);
        pairs.into_iter().map(|(_, p)| p).collect()
    }

    /// Screen `key`'s options went out with `pairs`.
    pub(super) fn shared_pairs_sent(&mut self, key: Key, pairs: &[SharedElementPair]) {
        if pairs.is_empty() {
            if !self.shared.sent.is_empty() {
                self.shared.sent.remove(&key);
            }
        } else {
            self.shared.sent.insert(key, pairs.to_vec());
        }
    }

    /// Keys changed in this commit (or keyed views taken out): the pages
    /// showing one, and those sent with pairs before (checked on every
    /// commit while there are any: a source may have scrolled away, or a
    /// page come between), whose pairs differ now send their options
    /// again (with the zoom sources, after layout).
    pub(super) fn shared_pages_changed(&mut self) {
        let names = std::mem::take(&mut self.shared.names_changed);
        let mut pages: Vec<Key> = self.shared.sent.keys().copied().collect();
        for (&k, s) in &self.shared.views {
            if s.key.as_ref().is_some_and(|n| names.contains(n))
                && let Some(page) = self.page_of(k)
                && !pages.contains(&page)
            {
                pages.push(page);
            }
        }
        for page in pages {
            let node = &self.nodes[page as usize];
            if !node.created || node.root.is_none() {
                continue;
            }
            let pairs = self.shared_pairs(page);
            if self.shared.sent.get(&page).map_or(&[][..], |p| &p[..]) == &pairs[..] {
                continue;
            }
            self.resend_screen_config(page);
        }
    }

    /// Screen `k` (live, mounted) sends its options again, in place of
    /// any it sent earlier in the batch.
    fn resend_screen_config(&mut self, k: Key) {
        let id = self.nodes[k as usize].id;
        if let Some(config) = self.screen_config(k) {
            self.shared_pairs_sent(k, &config.shared_elements);
            self.mount
                .retain(|m| !matches!(m, MountItem::ScreenConfig { id: s, .. } if *s == id));
            self.mount.push(MountItem::ScreenConfig {
                id,
                config: Box::new(config),
            });
        }
    }

    /// Shared element `name` was keyed, re-keyed or let go: the pages
    /// zooming from that key send their options again.
    pub(super) fn zoom_sources_changed(&mut self, name: &str) {
        let pages: Vec<Key> = self
            .shared
            .zooming
            .iter()
            .copied()
            .filter(|&k| {
                self.nodes[k as usize]
                    .root
                    .as_ref()
                    .is_some_and(|r| r.zoom_transition.as_deref() == Some(name))
            })
            .collect();
        for k in pages {
            if !self.shared.zoom_changed.contains(&k) {
                self.shared.zoom_changed.push(k);
            }
        }
    }

    /// The pages whose zoom source may have changed in this commit send
    /// their options again: after layout, so a view keyed in this commit
    /// is placed (and mounted earlier in the batch).
    pub(super) fn send_zoom_sources(&mut self) {
        for k in std::mem::take(&mut self.shared.zoom_changed) {
            // Only live pages are zooming: a key of a released one may be
            // free.
            if !self.shared.zooming.contains(&k) || !self.nodes[k as usize].created {
                continue;
            }
            self.resend_screen_config(k);
        }
    }

    /// Where `key` shows in the window: `None` when it does not (not laid
    /// out, a spare list cell, scrolled out of its viewport).
    fn window_frame(&self, key: Key) -> Option<Bounds<Points>> {
        self.window_frame_in(key, true)
    }

    /// `frame`, in the window, in the coordinates of `parent`'s children
    /// (its key and id: through its scroll offset and zoom when it
    /// scrolls): `None` once it is released or not laid out.
    fn in_parent(
        &self,
        (parent, id): (Key, NodeId),
        frame: Bounds<Points>,
    ) -> Option<Bounds<Points>> {
        if parent == NO_KEY || parent == self.root {
            return Some(frame);
        }
        let node = self.nodes.get(parent as usize)?;
        if node.id != id {
            return None;
        }
        let o = self.window_frame_unclipped(parent)?.origin;
        let (mut x, mut y) = (frame.origin.x.0 - o.x.0, frame.origin.y.0 - o.y.0);
        let mut size = frame.size;
        if let Some(scroll) = node.scroll.as_deref()
            && !node.list.as_ref().is_some_and(|l| l.parent)
        {
            let (dx, dy) = self.content_offset(scroll, node.list.as_deref());
            let z = if scroll.zoom > 0.0 { scroll.zoom } else { 1.0 };
            x = (x + dx) / z;
            y = (y + dy) / z;
            size.width = px(size.width.0 / z);
            size.height = px(size.height.0 / z);
        }
        Some(Bounds {
            origin: point(px(x), px(y)),
            size,
        })
    }

    /// Where `key`'s frame lies in the window, its viewports not cutting
    /// it (the coordinates its children are placed in).
    fn window_frame_unclipped(&self, key: Key) -> Option<Bounds<Points>> {
        self.window_frame_in(key, false)
    }

    fn window_frame_in(&self, key: Key, clip: bool) -> Option<Bounds<Points>> {
        let node = &self.nodes[key as usize];
        if !node.created || node.spare || !valid(&node.frame) {
            return None;
        }
        let mut frame = node.frame;
        let mut k = node.parent;
        // The window's root is at its origin.
        while k != NO_KEY && k != self.root {
            let n = &self.nodes[k as usize];
            if n.spare || !valid(&n.frame) {
                return None;
            }
            if let Some(scroll) = n.scroll.as_deref()
                && !n.list.as_ref().is_some_and(|l| l.parent)
            {
                let (x, y) = self.content_offset(scroll, n.list.as_deref());
                let z = scroll.zoom;
                frame.origin = point(px(frame.origin.x.0 * z - x), px(frame.origin.y.0 * z - y));
                frame.size.width = px(frame.size.width.0 * z);
                frame.size.height = px(frame.size.height.0 * z);
                if clip
                    && (frame.origin.x.0 + frame.size.width.0 <= 0.0
                        || frame.origin.y.0 + frame.size.height.0 <= 0.0
                        || frame.origin.x.0 >= n.frame.size.width.0
                        || frame.origin.y.0 >= n.frame.size.height.0)
                {
                    return None;
                }
            }
            // A cell's frame is where its list placed it.
            frame.origin += n.frame.origin;
            k = n.parent;
        }
        Some(frame)
    }
}

/// The style transition (opacity and corners) running as `t` does.
fn style_transition(t: &LayoutTransition) -> Transition {
    let (easing, spring) = match t.curve {
        LayoutCurve::Linear => ([0.0, 0.0, 1.0, 1.0], None),
        LayoutCurve::EaseIn => ([0.42, 0.0, 1.0, 1.0], None),
        LayoutCurve::EaseOut => ([0.0, 0.0, 0.58, 1.0], None),
        LayoutCurve::Bezier(b) => (b, None),
        LayoutCurve::Spring(s) => (Transition::EASE, Some(s)),
        _ => ([0.42, 0.0, 0.58, 1.0], None),
    };
    Transition {
        properties: TransitionProps(TransitionProps::OPACITY | TransitionProps::SHAPE),
        duration: t.run_ms(),
        delay: t.delay_ms,
        easing,
        spring,
    }
}

/// How long a move with `transition` lasts, in milliseconds, delay
/// included. A spring that never settles, or a curve timed by the
/// platform, lifts for its duration or a second.
fn settle_ms(transition: &LayoutTransition) -> f32 {
    let run = match transition.curve {
        LayoutCurve::Spring(spring) => spring.settle_ms(),
        _ => transition.duration_ms,
    };
    let run = if run > 0.0 && run.is_finite() {
        run
    } else {
        1000.0
    };
    transition.delay_ms.max(0.0) + run.min(10_000.0)
}

/// A frame layout gave (not NaN, as before the first layout).
fn valid(r: &Bounds<Points>) -> bool {
    !(r.origin.x.0.is_nan()
        || r.origin.y.0.is_nan()
        || r.size.width.0.is_nan()
        || r.size.height.0.is_nan())
}
