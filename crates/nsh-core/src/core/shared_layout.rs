//! The content of a shared element following its bounds by its layout
//! (`SharedResize::Layout`, the default): the content is laid out once more,
//! at the size the element starts at, and each view in it moves from where
//! that layout puts it to where it ends, in the batch that moves the
//! element, with its curve. The platforms animate every frame of the move
//! natively, as they animate the element's own; the core does nothing per
//! frame. An image's frame moves with the rest, so its fit (`cover`,
//! `contain`) follows its size on each frame.
//!
//! A text is typeset at one width only: at the end it moves to, keeping
//! that size all the way, so its lines never break anew mid-move. It starts
//! where the other layout puts its box, by the edge its alignment holds
//! (left, center or right), and what does not fit the element's bounds
//! there shows as the element's `overflow` says.
//!
//! The layout at the other end is the content's own, at that size, as its
//! styles say: content that does not fit (bounds smaller than its minimum
//! sizes, or of no size) overflows as it would in a view of that size. The
//! copy laid out is apart from the tree ([`LayoutTree::copy_subtree`]): no
//! layout or cache of the views changes, and no frame is emitted for it.
//!
//! The old view of a `sharedBounds` pair notes its content when it is
//! taken out, and the layout nodes of the views released with it stay
//! until the commit pairs it: its content is copied and laid out at the
//! size it moves to only when it has a pair, and what stays goes in that
//! commit either way.

use super::*;
use crate::geometry::{px, rect, size};

/// Where a view of a shared element's content is anchored, when it keeps
/// its own size at the other end: a text, by the edge its alignment holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Anchor {
    Left,
    Center,
    Right,
}

/// A view in a shared element's content.
#[derive(Debug)]
pub(super) struct ContentView {
    pub(super) key: Key,
    pub(super) id: NodeId,
    /// Its layout node.
    layout: LayoutId,
    /// The view of the content it is in (its index), or none: in the
    /// shared element itself.
    parent: Option<u32>,
    /// It keeps the size it has (a text), anchored so.
    keeps: Option<Anchor>,
    /// Its frame now.
    pub(super) frame: Bounds<Points>,
}

/// A shared element's content and, once [`Core::copy_content`] made it, a
/// copy of its layout nodes ([`LayoutTree::copy_subtree`]).
#[derive(Debug)]
pub(super) struct Content {
    pub(super) views: Vec<ContentView>,
    /// The element's layout node.
    root: LayoutId,
    /// The layout nodes of the scroll views in it (sorted), with the size
    /// of their content boxes: each is laid out whole, as a leaf of that
    /// size ([`Core::copy_content`]).
    scrolls: Vec<(LayoutId, Size<Points>)>,
    /// Each layout node with its copy, parents first: the element's own
    /// first.
    copies: Vec<(LayoutId, LayoutId)>,
    /// The copies by their originals (sorted).
    index: Vec<(usize, LayoutId)>,
}

impl Content {
    /// The element's layout node.
    pub(super) fn root(&self) -> LayoutId {
        self.root
    }
}

impl<M: TextEngine> Core<M> {
    /// The content of shared element `key` and a copy of its layout, for
    /// [`Core::content_frames`] ([`Core::content_views`]).
    pub(super) fn shared_content(&mut self, key: Key, skip: &[Key]) -> Option<Content> {
        let mut content = self.content_views(key, skip)?;
        self.copy_content(&mut content);
        Some(content)
    }

    /// The content of shared element `key`, with no copy of its layout
    /// yet ([`Core::copy_content`]): the views in it whose frames follow
    /// its layout, parents first. Not the views of `skip` (sorted), nor
    /// what is in them: shared elements moving in this commit, which move
    /// on their own. `None` in a terminal, where nothing moves.
    pub(super) fn content_views(&self, key: Key, skip: &[Key]) -> Option<Content> {
        if self.layout.grid().is_some() {
            return None;
        }
        let root = self.nodes[key as usize].layout?;
        let mut views = Vec::new();
        let mut scrolls = Vec::new();
        // (key, its layout node, the index of the view it is in)
        let mut pending: Vec<(Key, LayoutId, Option<u32>)> = Vec::new();
        // A scroll view moves whole (as one in it does, below).
        if self.nodes[key as usize].kind != Kind::Scroll {
            self.push_content_children(key, root, None, &mut pending);
        }
        while let Some((k, parent_layout, parent)) = pending.pop() {
            let node = &self.nodes[k as usize];
            let Some(layout) = node.layout else { continue };
            if !node.created
                || node.is_layout_root()
                || node.is_overlay()
                || node.decoration
                || node.rare().beside != NO_KEY
                || node.rare().follow.is_some()
                || !valid_frame(&node.frame)
                || skip.binary_search(&k).is_ok()
                // Laid out where the core walks it from: in the view it is
                // in, not in a containing block above it.
                || self.layout.parent(layout) != Some(parent_layout)
                || self.layout.style(layout).position == taffy::Position::Fixed
            {
                continue;
            }
            let keeps = match self.layout.get_node_context(layout) {
                Some(LeafContext::Text(t)) => Some(match t.text.align {
                    TextAlign::Left => Anchor::Left,
                    TextAlign::Center => Anchor::Center,
                    TextAlign::Right => Anchor::Right,
                    _ if t.text.rtl => Anchor::Right,
                    _ => Anchor::Left,
                }),
                _ => None,
            };
            let at = u32::try_from(views.len()).ok()?;
            views.push(ContentView {
                key: k,
                id: node.id,
                layout,
                parent,
                keeps,
                frame: node.frame,
            });
            // A list places its cells itself, and a text's spans have no
            // views. A scroll view moves whole: its content keeps its
            // layout and frames (what it scrolls past would not show,
            // and laying a long page out again is not free).
            let kind = node.kind;
            if kind == Kind::Scroll {
                let l = self.layout.unrounded_layout(layout);
                let (p, b) = (l.padding, l.border);
                let w = l.size.width - p.left - p.right - b.left - b.right;
                let h = l.size.height - p.top - p.bottom - b.top - b.bottom;
                scrolls.push((layout, size(px(w.max(0.0)), px(h.max(0.0)))));
            } else if kind.is_container() && kind != Kind::List {
                self.push_content_children(k, layout, Some(at), &mut pending);
            }
        }
        scrolls.sort_unstable_by_key(|&(l, _)| usize::from(l));
        Some(Content {
            views,
            root,
            scrolls,
            copies: Vec::new(),
            index: Vec::new(),
        })
    }

    /// Copies the layout nodes under `content`'s element, as they are now,
    /// for [`Core::content_frames`]: those of the views it holds, and of
    /// those released since it was noted that stay for it
    /// ([`Core::holds_shared_layout`]). Nothing when it has no views, or
    /// when its copy is made already.
    pub(super) fn copy_content(&mut self, content: &mut Content) {
        if content.views.is_empty() || !content.copies.is_empty() {
            return;
        }
        let scrolls = &content.scrolls;
        content.copies =
            self.layout
                .copy_subtree(content.root, LeafContext::copy_for_layout, |l: LayoutId| {
                    let at = scrolls
                        .binary_search_by_key(&usize::from(l), |&(s, _)| usize::from(s))
                        .ok()?;
                    Some(LeafContext::Native(Some(scrolls[at].1)))
                });
        content.index = content
            .copies
            .iter()
            .map(|&(l, c)| (usize::from(l), c))
            .collect();
        content.index.sort_unstable_by_key(|&(l, _)| l);
    }

    fn push_content_children(
        &self,
        key: Key,
        layout: LayoutId,
        at: Option<u32>,
        pending: &mut Vec<(Key, LayoutId, Option<u32>)>,
    ) {
        // Popped in their order.
        pending.extend(
            self.nodes[key as usize]
                .children
                .iter()
                .rev()
                .filter(|&&c| self.own_child(key, c))
                .map(|&c| (c, layout, at)),
        );
    }

    /// The frames of `content`'s views (their own frames' coordinates)
    /// with the element at `size`, from its copy laid out at that size; a
    /// view that keeps its size has it there, placed as its anchor says.
    /// `None` when the size is not a finite one.
    pub(super) fn content_frames(
        &mut self,
        content: &Content,
        size: Size<Points>,
    ) -> Option<Vec<Bounds<Points>>> {
        let &(_, root) = content.copies.first()?;
        let (w, h) = (size.width.0.max(0.0), size.height.0.max(0.0));
        if !(w.is_finite() && h.is_finite()) {
            return None;
        }
        // The texts it typesets keep nothing past this layout: their copies
        // go with it.
        let prepared = self.measure_cache.prepared_layouts.len();
        let measure = leaf_measure(&self.text_engine, &mut self.measure_cache);
        self.layout.layout_copy(
            root,
            taffy::Size {
                width: w,
                height: h,
            },
            measure,
        );
        self.measure_cache.prepared_layouts.truncate(prepared);
        let ratio = self.frame_ratio();
        let base = Origin::of(
            taffy::Point { x: 0.0, y: 0.0 },
            taffy::Size {
                width: w,
                height: h,
            },
            ratio,
        );
        // Where each view's layout is in the element's, as `emit_frames_in`
        // carries it down.
        let mut inner: Vec<Origin> = Vec::with_capacity(content.views.len());
        let mut frames = Vec::with_capacity(content.views.len());
        for v in &content.views {
            let origin = v.parent.map_or(base, |p| inner[p as usize]);
            let copy = content
                .index
                .binary_search_by_key(&usize::from(v.layout), |&(l, _)| l)
                .ok()
                .map(|at| content.index[at].1);
            let Some(copy) = copy else {
                // Not under the element's layout node: where it is.
                inner.push(origin);
                frames.push(v.frame);
                continue;
            };
            let unrounded = *self.layout.unrounded_layout(copy);
            let l = rounded(&unrounded, origin, ratio);
            let mut frame = rect(l.location.x, l.location.y, l.size.width, l.size.height);
            inner.push(Origin::of(
                taffy::Point {
                    x: origin.at.x + unrounded.location.x,
                    y: origin.at.y + unrounded.location.y,
                },
                unrounded.size,
                ratio,
            ));
            if let Some(anchor) = v.keeps {
                frame = keep_size(frame, v.frame.size, anchor);
            }
            frames.push(frame);
        }
        Some(frames)
    }

    /// Frees `content`'s copy of its layout.
    pub(super) fn free_content(&mut self, content: Content) {
        if !content.copies.is_empty() {
            self.layout.remove_copy(&content.copies);
        }
    }

    /// Whether the layout node of a view being released stays for the old
    /// view of a `sharedBounds` pair this commit may pair: it is under one
    /// taken out in it, which is in no layout since.
    pub(super) fn holds_shared_layout(&self, layout: LayoutId) -> bool {
        !self.shared.held_roots.is_empty()
            && self.shared.held_roots.contains(&self.layout_top(layout))
    }

    /// Frees the layout node of a view being released, unless it stays
    /// for the old view of a `sharedBounds` pair until the commit pairs it
    /// ([`Core::holds_shared_layout`]).
    pub(super) fn free_layout(&mut self, layout: LayoutId) {
        if self.holds_shared_layout(layout) {
            self.shared.held.push(layout);
        } else {
            self.layout.remove(layout);
        }
    }

    /// The layout node `layout` of a view goes into `parent`'s while
    /// released views keep theirs for the old views of `sharedBounds`
    /// pairs. A view the app keeps out of a released one that stays (its
    /// layout node still in it) leaves that one. An old view placed again,
    /// or given a view, keeps nothing released under it: its layout
    /// children are its views' again.
    pub(super) fn shared_layout_placed(&mut self, layout: LayoutId, parent: Option<LayoutId>) {
        if let Some(p) = self.layout.parent(layout) {
            self.layout.remove_child(p, layout);
        }
        self.let_go_held(layout);
        if let Some(p) = parent {
            self.shared_layout_changes(p);
        }
    }

    /// The children of the layout node `layout` of a view change: if it is
    /// in an old view of a `sharedBounds` pair, what stays released under
    /// that one goes now, so that its layout children are its views'.
    pub(super) fn shared_layout_changes(&mut self, layout: LayoutId) {
        let top = self.layout_top(layout);
        self.let_go_held(top);
    }

    /// Frees what stays under `root`, if it is the layout node of an old
    /// view of a `sharedBounds` pair ([`Core::holds_shared_layout`]).
    fn let_go_held(&mut self, root: LayoutId) {
        let Some(at) = self.shared.held_roots.iter().position(|&r| r == root) else {
            return;
        };
        self.shared.held_roots.swap_remove(at);
        for l in std::mem::take(&mut self.shared.held) {
            if self.layout_top(l) == root {
                self.layout.remove(l);
            } else {
                self.shared.held.push(l);
            }
        }
    }

    fn layout_top(&self, layout: LayoutId) -> LayoutId {
        let mut top = layout;
        while let Some(parent) = self.layout.parent(top) {
            top = parent;
        }
        top
    }

    /// Frees the layout nodes that stayed for the old views of
    /// `sharedBounds` pairs, once this commit paired them (or found none).
    pub(super) fn free_held_layouts(&mut self) {
        self.shared.held_roots.clear();
        for l in std::mem::take(&mut self.shared.held) {
            self.layout.remove(l);
        }
    }
}

/// `frame`, sized `size`, placed where `frame` is by `anchor`'s edge.
fn keep_size(frame: Bounds<Points>, size: Size<Points>, anchor: Anchor) -> Bounds<Points> {
    let x = match anchor {
        Anchor::Left => frame.origin.x.0,
        Anchor::Center => frame.origin.x.0 + (frame.size.width.0 - size.width.0) / 2.0,
        Anchor::Right => frame.origin.x.0 + frame.size.width.0 - size.width.0,
    };
    Bounds {
        origin: crate::geometry::point(px(x), frame.origin.y),
        size,
    }
}

/// A frame layout gave (not NaN, as before the first layout).
fn valid_frame(r: &Bounds<Points>) -> bool {
    !(r.origin.x.0.is_nan()
        || r.origin.y.0.is_nan()
        || r.size.width.0.is_nan()
        || r.size.height.0.is_nan())
}
