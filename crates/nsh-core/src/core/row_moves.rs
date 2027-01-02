//! Rows that go from one `each` to another in a commit, with their views
//! (`element::RowShelf`): the blocks of a document that go into a list or
//! come out of one. Their elements are set aside as they are lifted and the
//! other list's region takes them, so the views, what they hold and their
//! native state stay. One no region took is released before the layout.
//!
//! Frames are relative to the parent, so a layout animation would have such a
//! view start from its old numbers in its new parent. It starts from where it
//! showed instead: its frame goes out twice, first at that place and at once,
//! then where it goes, under the animation.

use rustc_hash::{FxHashMap, FxHashSet};

use super::{Core, Key, NO_KEY, components::Expanded};
use crate::{
    Bounds, EventKind, FrameCarry, LayoutAnimation, MountItem, NodeId, Point, Points,
    element::{EventPayload, Owner, SharedString},
    text::TextEngine,
};

/// The element of a row lifted out of a region.
pub(super) struct Lifted {
    parent: NodeId,
    owner: Owner,
    element: Expanded,
    /// Where its view showed ([`Core::starts_at`]).
    from: Point<Points>,
}

#[derive(Default)]
pub(super) struct RowMoves {
    /// By the key of their element. A view's lists share one shelf.
    lifted: FxHashMap<(NodeId, SharedString), Lifted>,
    /// The views taken in this commit, with where each showed. Some may be
    /// gone again by its end.
    taken: FxHashMap<NodeId, Point<Points>>,
    /// The frames the views had that changed since one was taken.
    frames: FxHashMap<NodeId, Bounds<Points>>,
}

impl<M: TextEngine> Core<M> {
    /// Sets the element of a lifted row aside.
    pub(super) fn lift_row(
        &mut self,
        host: NodeId,
        parent: NodeId,
        owner: Owner,
        element: Expanded,
    ) {
        let key = self.key(element.id).unwrap_or(NO_KEY);
        let from = self.starts_at(key);
        let Some(name) = element.key.clone() else {
            return;
        };
        let lifted = Lifted {
            parent,
            owner,
            element,
            from,
        };
        self.row_moves.lifted.insert((host, name), lifted);
    }

    /// The element of key `key` lifted out of another region of `host`'s view.
    #[cold]
    pub(super) fn take_lifted_row(&mut self, host: NodeId, key: &SharedString) -> Option<Expanded> {
        if self.row_moves.lifted.is_empty() {
            return None;
        }
        let Lifted { element, from, .. } = self.row_moves.lifted.remove(&(host, key.clone()))?;
        self.row_moves.taken.insert(element.id, from);
        Some(element)
    }

    /// Releases the rows lifted that no region took. Whether there were any.
    pub(super) fn release_lifted_rows(&mut self) -> bool {
        let lifted = std::mem::take(&mut self.row_moves.lifted);
        let any = !lifted.is_empty();
        for ((host, _), row) in lifted {
            if let Some(mut inst) = self.components.instances.remove(&host) {
                self.match_children(row.parent, vec![row.element], Vec::new(), host, &mut inst);
                self.components.instances.insert(host, inst);
            }
            row.owner.dispose();
        }
        any
    }

    /// The frame of `key` changed from `old`: noted while a row moves.
    #[inline]
    pub(super) fn note_row_frame(&mut self, key: Key, old: Bounds<Points>) {
        if !self.row_moves.taken.is_empty() {
            let id = self.nodes[key as usize].id;
            self.row_moves.frames.entry(id).or_insert(old);
        }
    }

    /// Where the view `key` shows as the commit's layout animation starts: one
    /// that was there where it was, a new one where it is. From the view around
    /// it that has no frame (the window's), without what is scrolled.
    fn starts_at(&self, mut key: Key) -> Point<Points> {
        let mut at = Point::new(Points::ZERO, Points::ZERO);
        let has_frame = |frame: &&Bounds<Points>| !frame.origin.x.0.is_nan();
        while key != NO_KEY {
            let node = &self.nodes[key as usize];
            if let Some(from) = self.row_moves.taken.get(&node.id) {
                at.x.0 += from.x.0;
                at.y.0 += from.y.0;
                break;
            }
            let old = self.row_moves.frames.get(&node.id).filter(has_frame);
            let Some(frame) = old.or(Some(&node.frame)).filter(has_frame) else {
                break;
            };
            at.x.0 += frame.origin.x.0;
            at.y.0 += frame.origin.y.0;
            key = node.parent;
        }
        at
    }

    /// Gives the frames of the rows taken whose numbers are the same in
    /// their new parents, which the layout leaves out.
    pub(super) fn report_row_moves(&mut self) {
        if self.row_moves.taken.is_empty() {
            return;
        }
        let still: Vec<Key> = (self.row_moves.taken.keys())
            .filter(|id| !self.row_moves.frames.contains_key(id))
            .filter_map(|&id| self.key(id).ok())
            .collect();
        for key in still {
            let node = &self.nodes[key as usize];
            let (id, frame) = (node.id, node.frame);
            if node.events.contains(EventKind::Layout) {
                self.events.push(crate::element::JsEvent::Event(
                    id,
                    EventKind::Layout,
                    EventPayload::Layout(frame),
                ));
            }
            if node.created {
                self.mount.push(MountItem::Frame { id, frame });
            }
        }
    }

    /// Has the views of the rows taken start from where they showed, in the
    /// commit's layout animation.
    pub(super) fn start_row_moves(&mut self) {
        if self.row_moves.taken.is_empty() {
            return;
        }
        let animates = |item: &MountItem| matches!(item, MountItem::LayoutAnimation(animation) if animation.update.is_some());
        if !self.mount.iter().any(animates) {
            self.row_moves.taken.clear();
            self.row_moves.frames.clear();
            return;
        }
        let made: FxHashSet<NodeId> = (self.mount.iter())
            .filter_map(|item| match item {
                MountItem::Create { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        let mut starts = FxHashMap::default();
        for (&id, &from) in &self.row_moves.taken {
            // One made in this commit showed nowhere.
            let Some(key) = self.key(id).ok().filter(|_| !made.contains(&id)) else {
                continue;
            };
            let node = &self.nodes[key as usize];
            let around = self.starts_at(node.parent);
            let origin = Point::new(Points(from.x.0 - around.x.0), Points(from.y.0 - around.y.0));
            let old = self.row_moves.frames.get(&id).unwrap_or(&node.frame);
            starts.insert(id, Bounds::new(origin, old.size));
        }
        self.row_moves.taken.clear();
        self.row_moves.frames.clear();
        let mut animation = LayoutAnimation::default();
        let mut moves = Vec::with_capacity(self.mount.len() + 4 * starts.len());
        let mut out = Vec::with_capacity(self.mount.len() + 3 * starts.len());
        for item in std::mem::take(&mut self.mount) {
            match &item {
                MountItem::LayoutAnimation(next) => animation = *next,
                MountItem::Frame { id, .. } if animation.update.is_some() => {
                    if let Some(frame) = starts.remove(id) {
                        // One still on its way goes on from where it is.
                        moves.push(MountItem::FrameFrom {
                            id: *id,
                            from: *id,
                            by: FrameCarry {
                                side: None,
                                rates: [1.0; 4],
                            },
                        });
                        out.push(MountItem::LayoutAnimation(LayoutAnimation::default()));
                        out.push(MountItem::Frame { id: *id, frame });
                        out.push(MountItem::LayoutAnimation(animation));
                    }
                }
                _ => {}
            }
            out.push(item);
        }
        moves.append(&mut out);
        self.mount = moves;
    }
}
