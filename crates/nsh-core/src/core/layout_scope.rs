//! Layout animations of one node's change (`Command::LayoutAnimation` sent
//! to a node rather than the root, Rust's `ElementRef::animate_layout`): a
//! region that grows or shrinks (`nsh/base`'s reveals) animates the frames
//! that its change moves, and the rest of the commit (a list that updates,
//! live data) changes at once, as it would without the animation.
//!
//! The platforms animate the frames that follow a `MountItem::LayoutAnimation`
//! in the batch, until the next one (`MountItem::LayoutAnimation`'s docs),
//! so the scope is mounted data without a platform knowing about it: before
//! the batch is handed out, the frames are split into runs, each led by the
//! layout animation it takes (an empty one where it takes none).
//!
//! The frames a node's change moves: the node's own and those of its
//! subtree; those of the children of its ancestors (its siblings and theirs,
//! which a change of its size pushes along); and those of the children of a
//! view moved that way that changed size too (a `flex-1` sibling's content).
//! Frames are relative to the parent, so a view that only moved does not
//! move its children. A view that gained or lost a child in that commit
//! does not carry the change into its content: its children moved because
//! of that (a list that updates under a header that collapses), not
//! because of the scoped node. A list's cell that takes another row in that
//! commit (`list_motion.rs`) appears at its place. So does a view put back
//! into the tree with what is in it (a reveal's content, out while the
//! region was closed): the frames they have are from before they left, and
//! what changed since is not this change's doing (#8703). Insertions and
//! removals are not scoped: a scoped animation animates frames only (its
//! `update`). A commit that also
//! animates its whole layout (a layout animation at the root) animates
//! every frame with that one.
//!
//! A view that follows another one (`follow.rs`) moving to another element
//! scopes its own frame alone (and its subtree's): what changes around it
//! in that commit is not its doing.

use super::{Core, Key, NO_KEY};
use crate::{LayoutAnimation, LayoutCurve, LayoutTransition, MountItem, NodeId, text::TextEngine};

/// A node whose change animates the frames it moves, with `transition`.
struct Scope {
    /// `NO_KEY` when it was put back in this commit, or is in a view that
    /// was: nothing in it animates.
    key: Key,
    /// Its ancestors, nearest first, from the parent of the outermost view
    /// put back; none when it animates its own frame alone.
    ancestors: Vec<Key>,
    transition: LayoutTransition,
}

/// A set of nodes, a bit each: many rows can come back in one commit, and
/// every frame of it asks for its node and those around it.
#[derive(Default)]
pub(super) struct Keys(pub(super) Vec<u64>);

impl Keys {
    fn insert(&mut self, key: Key) {
        let word = key as usize / 64;
        if word >= self.0.len() {
            self.0.resize(word + 1, 0);
        }
        self.0[word] |= 1 << (key % 64);
    }

    fn remove(&mut self, key: Key) {
        if let Some(bits) = self.0.get_mut(key as usize / 64) {
            *bits &= !(1 << (key % 64));
        }
    }

    #[inline]
    fn contains(&self, key: Key) -> bool {
        (self.0.get(key as usize / 64)).is_some_and(|bits| bits >> (key % 64) & 1 != 0)
    }
}

impl<M: TextEngine> Core<M> {
    /// Whether a layout animation the app asks for plays. With reduced
    /// motion the layout changes at once, on every platform; only what
    /// makes room for the software keyboard still moves along with it, as
    /// the system goes on sliding that in.
    pub(super) fn layout_animates(&self, animation: &LayoutAnimation) -> bool {
        !self.class_env.reduce_motion
            || animation
                .update
                .is_some_and(|t| t.curve == LayoutCurve::Keyboard)
    }

    /// Node `id`'s change animates the frames it moves in the next commit
    /// with `transition`.
    pub(super) fn scope_layout_animation(&mut self, id: NodeId, transition: LayoutTransition) {
        self.scoped_layout.push((id, transition, false));
    }

    /// Node `id`'s own frame (and its subtree's) animates in the next
    /// commit with `transition`, and nothing it moves.
    pub(super) fn scope_frame_animation(&mut self, id: NodeId, transition: LayoutTransition) {
        self.scoped_layout.push((id, transition, true));
    }

    /// The frame of `key` changes in this commit, and its size with it when
    /// `resized`: noted while a scoped layout animation waits.
    #[inline]
    pub(super) fn note_resized(&mut self, key: Key, resized: bool) {
        if resized && !self.scoped_layout.is_empty() {
            self.resized.push(key);
        }
    }

    /// Node `key` lost a child in this commit: noted while a scoped layout
    /// animation waits.
    #[inline]
    pub(super) fn note_restructured(&mut self, key: Key) {
        if !self.scoped_layout.is_empty() {
            self.restructured.push(key);
        }
    }

    /// The nodes put back into the tree in this commit: those noted, but
    /// the ones that showed until it (it took them out and inserted them
    /// elsewhere), which move from where they were. In a buffer kept from
    /// commit to commit, which [`Self::end_put_back`] takes back.
    fn take_put_back(&mut self) -> Keys {
        let mut keys = std::mem::take(&mut self.put_back_keys);
        if self.put_back.is_empty() {
            return keys;
        }
        // Not those released since: their keys may be other nodes' now.
        for &id in &self.put_back {
            if let Ok(key) = self.key(id) {
                keys.insert(key);
            }
        }
        for item in &self.mount {
            if let MountItem::Remove { id } = item
                && let Ok(key) = self.key(*id)
            {
                keys.remove(key);
            }
        }
        keys
    }

    /// Forgets the nodes put back, clearing in `keys` those alone: the
    /// buffer is as long as the tree is large. With no fewer of them than
    /// it has words, all of it: every bit set is one of theirs
    /// ([`Self::take_put_back`]).
    fn end_put_back(&mut self, mut keys: Keys) {
        if self.put_back.len() < keys.0.len() {
            for &id in &self.put_back {
                if let Ok(key) = self.key(id) {
                    keys.remove(key);
                }
            }
        } else {
            keys.0.fill(0);
        }
        self.put_back.clear();
        self.put_back_keys = keys;
    }

    /// Leads each run of frames in the batch with the layout animation it
    /// takes: a scope's for the frames its node moves, an empty one for
    /// the others. Nothing while no scope waits, or when the batch animates
    /// all of its layout already.
    pub(super) fn split_scoped_frames(&mut self) {
        if self.scoped_layout.is_empty() {
            self.put_back.clear();
            return;
        }
        let requested = std::mem::take(&mut self.scoped_layout);
        let mut resized = std::mem::take(&mut self.resized);
        let mut restructured = std::mem::take(&mut self.restructured);
        if self
            .mount
            .iter()
            .any(|m| matches!(m, MountItem::LayoutAnimation(_)))
        {
            resized.clear();
            self.resized = resized;
            restructured.clear();
            self.restructured = restructured;
            self.put_back.clear();
            return;
        }
        let put_back = self.take_put_back();
        let scopes: Vec<Scope> = requested
            .into_iter()
            .filter_map(|(id, transition, own)| {
                let mut key = self.key(id).ok()?;
                let mut ancestors = Vec::new();
                let mut k = key;
                while k != NO_KEY && !(own && self.put_back.is_empty()) {
                    let parent = self.nodes[k as usize].parent;
                    // In what is put back, only what that moves animates.
                    if put_back.contains(k) {
                        key = NO_KEY;
                        ancestors.clear();
                    }
                    if !own && parent != NO_KEY {
                        ancestors.push(parent);
                    }
                    k = parent;
                }
                Some(Scope {
                    key,
                    ancestors,
                    transition,
                })
            })
            .collect();
        // A view whose children changed does not carry a size change into
        // them: those that gained or lost a child are dropped from `resized`.
        let mut last = None;
        for item in &self.mount {
            // Rows put in one by one name the same parent, looked up once.
            if let MountItem::Insert { parent, .. } = item
                && last != Some(*parent)
                && let Ok(key) = self.key(*parent)
            {
                last = Some(*parent);
                restructured.push(key);
            }
        }
        restructured.sort_unstable();
        restructured.dedup();
        resized.retain(|k| restructured.binary_search(k).is_err());
        resized.sort_unstable();
        resized.dedup();
        if !scopes.is_empty() {
            let cells_appeared = !self.list_motion.appeared().is_empty();
            let mut items = std::mem::take(&mut self.mount).into_iter();
            let mut out = Vec::with_capacity(items.len() + 2);
            // What the platform animates the next frame with.
            let mut current = None;
            loop {
                let mut wanted = current;
                // The items are moved a run at a time, up to the next frame
                // that animates otherwise.
                let run = items.as_slice().iter().position(|item| {
                    let MountItem::Frame { id, .. } = item else {
                        return false;
                    };
                    wanted = self.key(*id).ok().and_then(|key| {
                        if cells_appeared && self.within(key, NO_KEY, self.list_motion.appeared()) {
                            return None;
                        }
                        scopes
                            .iter()
                            .find(|s| self.moves(s, key, &resized, &put_back))
                            .map(|s| s.transition)
                    });
                    wanted != current
                });
                let Some(run) = run else {
                    out.extend(items);
                    break;
                };
                out.extend(items.by_ref().take(run));
                out.push(MountItem::LayoutAnimation(LayoutAnimation {
                    update: wanted,
                    ..LayoutAnimation::default()
                }));
                out.extend(items.next());
                current = wanted;
            }
            // Close any open scoped run so a later commit merged into the same
            // engine frame (such as list cell binds) does not inherit it.
            if current.is_some() {
                out.push(MountItem::LayoutAnimation(LayoutAnimation::default()));
            }
            self.mount = out;
        }
        resized.clear();
        self.resized = resized;
        restructured.clear();
        self.restructured = restructured;
        self.end_put_back(put_back);
    }

    /// Whether `scope`'s change moves the frame of `key`: `key` is in its
    /// subtree, or reached from one of its ancestors' children through
    /// views that changed size and kept their children. Neither for a view
    /// put back into the tree in this commit, or one in it.
    fn moves(&self, scope: &Scope, key: Key, resized: &[Key], put_back: &Keys) -> bool {
        let mut k = key;
        // Every view between `key` and `k` changed size.
        let mut carried = true;
        loop {
            if k == scope.key {
                return true;
            }
            if put_back.contains(k) {
                return false;
            }
            let parent = self.nodes[k as usize].parent;
            if parent == NO_KEY {
                return false;
            }
            if carried && scope.ancestors.contains(&parent) {
                return true;
            }
            carried = carried && resized.binary_search(&parent).is_ok();
            k = parent;
        }
    }
}
