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
//! Nothing runs while no view carries a key: the keys are kept beside the
//! nodes, removing a view looks at them only while there is one, and the
//! commit returns at once on empty lists.

use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::{Core, Key, NO_KEY};
use crate::{
    LayoutAnimation, LayoutTransition, MountItem, NodeId,
    geometry::{Bounds, Points, point, px},
    text::TextEngine,
};

/// What a view that is a shared element holds.
#[derive(Debug, Default)]
pub(super) struct Shared {
    /// Its key; `None` while only its transition is set.
    key: Option<Arc<str>>,
    /// How it moves from where its pair showed; `None`: the default.
    transition: Option<LayoutTransition>,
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
    leaving: Vec<(Arc<str>, Bounds<Points>)>,
    /// Views keyed in this commit (made with a key, or given one).
    entering: Vec<(Key, NodeId)>,
}

impl<M: TextEngine> Core<M> {
    /// The view `key` is the shared element `shared`, or none.
    pub(super) fn set_shared_element(&mut self, key: Key, shared: Option<Arc<str>>) {
        let Some(shared) = shared else {
            if let Some(s) = self.shared.views.get_mut(&key) {
                s.key = None;
                if s.transition.is_none() {
                    self.shared.views.remove(&key);
                }
            }
            return;
        };
        let s = self.shared.views.entry(key).or_default();
        if s.key.as_ref() != Some(&shared) {
            s.key = Some(shared);
            let id = self.nodes[key as usize].id;
            self.shared.entering.push((key, id));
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
            if let Some(frame) = self.window_frame(k) {
                self.shared.leaving.push((name, frame));
            }
        }
    }

    /// View `key` is released: forgotten.
    pub(super) fn shared_released(&mut self, key: Key) {
        self.shared.views.remove(&key);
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
            let Some(at) = leaving.iter().position(|(l, _)| l == name) else {
                continue;
            };
            let transition = s.transition.unwrap_or(DEFAULT_SHARED_TRANSITION);
            let (_, from) = leaving.swap_remove(at);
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
        }
    }

    /// Where `key` shows in the window: `None` when it does not (not laid
    /// out, a spare list cell, scrolled out of its viewport).
    fn window_frame(&self, key: Key) -> Option<Bounds<Points>> {
        self.window_frame_in(key, true)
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

/// A frame layout gave (not NaN, as before the first layout).
fn valid(r: &Bounds<Points>) -> bool {
    !(r.origin.x.0.is_nan()
        || r.origin.y.0.is_nan()
        || r.size.width.0.is_nan()
        || r.size.height.0.is_nan())
}
