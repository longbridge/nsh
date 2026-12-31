//! Mounting without a native view for nodes that only position children.
//!
//! A plain container that draws nothing, takes no events and sets nothing
//! but its frame still costs a backend one native view: created, inserted,
//! placed and recorded in the first frame's display list. [`Flattener`]
//! rewrites a [`MountBatch`] so such nodes ("flat" nodes) get no view at all:
//! their children are inserted into the nearest real ancestor (the "host")
//! at the summed offset of the flat nodes between them, in tree order.
//!
//! A node is flat when it is created as [`ViewKind::View`], is first
//! inserted under another `View` (real or flat), and the batch that creates
//! it has no item about it other than `Create`, `Insert`, `Remove`,
//! `Delete`, `Frame`, `Overflow` and `TreeOrder`. Anything else about a flat
//! node in a later batch (a style, events, props, a command) promotes it at
//! the start of that batch: its view is created and put in its place at the
//! frames of the batch before, and its real descendants move under it. The
//! batch's own items follow, so the frames it changes move from where the
//! views are, as one move each: under a layout animation a view moved after
//! its frame started animating would lose that animation. A move under a
//! parent that is not a `View` promotes the node where the move is.
//! Promotion is one way, and moves views: a platform keeps the focus of a
//! moved view.
//!
//! A node holding a `MenuButton`'s native button is real, or promoted when
//! the button is mounted later: Android's `Box.addChildrenForAccessibility`
//! hides that button's siblings from screen readers, as they are the content
//! it stands for. In the host it would hide the page's other views.
//!
//! Hit testing needs nothing: a flat node has no handlers, so a press falls
//! through to the host as it did through the container. Its `Overflow` area
//! is kept, not sent, and does not promote it (a child mounting outside it
//! must not move the views around a focused field, #5929): its views are
//! the host's children, so the host finds a touch on them inside its bounds,
//! and outside them through its own area, which takes in the flat node's.
//! A promoted node gets the area it last had. Nodes created while
//! a layout animation for insertions is active stay real, so they animate as
//! one view.
//!
//! A flat node that a layout animation moves takes its views along. The core
//! may send such a view a frame of its own in the same batch, at once: moved
//! by a fraction of a device pixel, it rounds to another place or size in
//! its parent. A view has one move, which that frame would end, so the move
//! goes there instead ([`Flattener::sync_frame`]). A frame that changes by
//! more is a change of the content, and stays at once, as does the start of a
//! view's own move (a shared element is placed where its move starts, at once,
//! then sent to where it ends). That start can be as near as rounding: it is
//! sent once the end follows ([`Flattener::start_apart`]).
//!
//! A page a batch deletes leaves its stack before the batch's own items: what
//! is in it is deleted ahead of it, and the platform would not know yet to
//! keep that for the page's way out. A stack that goes with its pages plays
//! none. The logical tree has the page until its own items come: an insert
//! that names it goes before what follows it there.
//!
//! The batch the core produced is the logical tree; only the platform sees
//! the rewritten one. Design and measurements: longbridge/nsh-docs
//! `dev/android.md`, "Fewer views".

use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    geometry::{Bounds, Point, Points, Size},
    mount::{MountBatch, MountItem, ViewKind},
    ops::NodeId,
    platform::MENU_BUTTON_COMPONENT,
    props::LayoutAnimation,
};

/// The furthest a side of a view goes by rounding anew (points): a device
/// pixel, at one or more a point.
const ROUNDING: f32 = 1.0;

#[derive(Debug)]
struct Node {
    kind: ViewKind,
    flat: bool,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
    frame: Option<Bounds<Points>>,
    /// While flat, the `Overflow` area last mounted for it, sent if it is
    /// promoted. While real, the frame last sent for it, in its host's
    /// coordinates.
    last: Option<Bounds<Points>>,
    /// Where that frame is in the rewritten batch it went out in, when a flat
    /// node took the view along under a layout animation, with [`ROUNDED`]
    /// once it was rounded anew there, else [`NOT_CARRIED`]. In a later batch
    /// no frame of the view is there until another is sent, which sets this
    /// again.
    carried: u32,
    /// The batch being rewritten deletes it.
    deleting: bool,
    /// A page the platform took out already ([`Flattener::take_out`]).
    out: bool,
}

/// See [`Node::carried`].
const NOT_CARRIED: u32 = u32::MAX;

/// See [`Node::carried`].
const ROUNDED: u32 = 1 << 31;

/// Why a view is sent a frame ([`Flattener::sync_frame`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cause {
    /// It is put in its host.
    Placed,
    /// The core sent it one.
    Own,
    /// A flat node around it moved.
    Along,
}

impl Node {
    fn forget_child(&mut self, id: NodeId) {
        if let Some(at) = last_position(&self.children, id) {
            self.children.remove(at);
        }
    }

    /// What its frame is in: its parent. A modal's root is placed against its
    /// window, not its parent (#5904).
    fn within(&self) -> Option<NodeId> {
        self.parent.filter(|_| self.kind != ViewKind::Modal)
    }

    /// The frame a flat node's move gave the view in the batch being
    /// rewritten to `out`.
    fn carried_frame<'a>(
        &self,
        id: NodeId,
        out: &'a mut [MountItem],
    ) -> Option<&'a mut Bounds<Points>> {
        match out.get_mut((self.carried & !ROUNDED) as usize) {
            Some(MountItem::Frame { id: at, frame }) if *at == id => Some(frame),
            _ => None,
        }
    }

    /// Take `placed` into the move a flat node gave the view, if the view
    /// only rounds anew there (module docs).
    fn round_anew(&mut self, id: NodeId, placed: Bounds<Points>, out: &mut [MountItem]) -> bool {
        if !self.last.is_some_and(|last| rounds_to(last, placed)) {
            return false;
        }
        let Some(frame) = self.carried_frame(id, out) else {
            return false;
        };
        *frame = placed;
        self.last = Some(placed);
        self.carried |= ROUNDED;
        true
    }

    /// Whether it was rounded anew in the batch being rewritten to `out`.
    fn rounded(&self, id: NodeId, out: &mut [MountItem]) -> bool {
        self.carried != NOT_CARRIED
            && self.carried & ROUNDED != 0
            && self.carried_frame(id, out).is_some()
    }
}

/// What a batch says of a node ([`Flattener::plan`]).
#[derive(Debug, Default)]
struct Mention {
    /// Created in the batch, as this kind.
    created: Option<ViewKind>,
    /// Inserted somewhere already: only the first place decides.
    inserted: bool,
    /// First inserted where a flat node can be.
    fits: bool,
    /// An item other than those a flat node takes is about it.
    needs_view: bool,
}

/// What [`Flattener::plan`] reads in a batch.
struct Plan {
    /// The nodes it creates that can be flat.
    flat: FxHashSet<NodeId>,
    /// The flat nodes of before that need a view now, once each: an item other
    /// than those a flat node takes is about them, or a `MenuButton`'s native
    /// button goes into them (module docs).
    promoted: Vec<NodeId>,
    /// What it deletes that is not known yet: it creates that too.
    passing: FxHashSet<NodeId>,
    /// The pages it deletes.
    pages: Vec<NodeId>,
}

/// Keeps the logical tree of one root's views and rewrites its batches so
/// layout-only nodes get no native view (module docs).
#[derive(Debug, Default)]
pub struct Flattener {
    nodes: FxHashMap<NodeId, Node>,
    /// Whether the batch being rewritten animates the frames that follow.
    animates: bool,
    /// Whether one of its flat nodes took a view along under a layout
    /// animation: until then no frame rounds a move anew.
    carries: bool,
    /// The views whose own frame rounded a move anew since the layout
    /// animation was last turned off: for a shared element, where the moves
    /// that follow start ([`Flattener::start_apart`]).
    rounded: Vec<NodeId>,
    /// Kept for [`Flattener::real_descendants`], so that moving a flat node
    /// allocates nothing.
    views: Vec<NodeId>,
    /// [`Plan::promoted`] of the batch before, kept for its allocation.
    promoted: Vec<NodeId>,
    /// So is [`Plan::pages`].
    pages: Vec<NodeId>,
}

impl Flattener {
    /// A flattener that knows no views yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `id` is mounted without a native view.
    pub fn is_flat(&self, id: NodeId) -> bool {
        self.nodes.get(&id).is_some_and(|n| n.flat)
    }

    /// The node whose view stands for `id`, for lookups by node id outside
    /// batches (an anchor, bounds): `id` itself when it has a view; for a
    /// flat node its host, with the node's origin in the host and its size.
    pub fn resolve(&self, id: NodeId) -> (NodeId, Option<Point<Points>>, Option<Size<Points>>) {
        let Some(node) = self.nodes.get(&id).filter(|n| n.flat) else {
            return (id, None, None);
        };
        let Some(parent) = node.parent else {
            return (id, None, None);
        };
        let host = self.host(parent);
        let offset = self.offset(node.within());
        let frame = node.frame.unwrap_or_default();
        let at = Point {
            x: Points(offset.x.0 + frame.origin.x.0),
            y: Points(offset.y.0 + frame.origin.y.0),
        };
        (host, Some(at), Some(frame.size))
    }

    /// Rewrite `batch` in place for the platform.
    pub fn rewrite(&mut self, batch: &mut MountBatch) {
        let Plan {
            flat,
            promoted,
            passing,
            pages,
        } = self.plan(&batch.items);
        self.animates = false;
        self.carries = false;
        self.rounded.clear();
        let items = std::mem::take(&mut batch.items);
        // A page taken out may be an item more.
        let mut out = Vec::with_capacity(items.len() + pages.len());
        // Before the batch's own items (module docs).
        for &id in &promoted {
            self.promote(id, &mut out);
        }
        self.promoted = promoted;
        for &id in &pages {
            self.take_out(id, &mut out);
        }
        self.pages = pages;
        for item in items {
            self.apply(item, &flat, &passing, &mut out);
        }
        batch.items = out;
    }

    /// Reads the batch ahead: one look at every item, as every batch pays for
    /// it. Marks the nodes it deletes.
    fn plan(&mut self, items: &[MountItem]) -> Plan {
        let mut promoted = std::mem::take(&mut self.promoted);
        promoted.clear();
        let mut passing: FxHashSet<NodeId> = FxHashSet::default();
        let mut pages = std::mem::take(&mut self.pages);
        pages.clear();
        let mut mentions: FxHashMap<NodeId, Mention> = FxHashMap::default();
        let mut buttons: FxHashSet<NodeId> = FxHashSet::default();
        let nodes = &mut self.nodes;
        let mut needs_view =
            |nodes: &FxHashMap<NodeId, Node>, mentions: &mut FxHashMap<_, Mention>, id| {
                let mention = mentions.entry(id).or_default();
                if !std::mem::replace(&mut mention.needs_view, true)
                    && nodes.get(&id).is_some_and(|node| node.flat)
                {
                    promoted.push(id);
                }
            };
        let mut animating_inserts = false;
        for item in items {
            match item {
                MountItem::Component { id, name } if **name == *MENU_BUTTON_COMPONENT => {
                    buttons.insert(*id);
                }
                MountItem::Create { id, kind } => {
                    mentions.entry(*id).or_default().created = Some(*kind);
                }
                MountItem::Insert { parent, child, .. } => {
                    let mention = mentions.entry(*child).or_default();
                    if std::mem::replace(&mut mention.inserted, true)
                        || mention.created != Some(ViewKind::View)
                        || animating_inserts
                    {
                        continue;
                    }
                    let parent_kind = mentions
                        .get(parent)
                        .and_then(|m| m.created)
                        .or_else(|| nodes.get(parent).map(|n| n.kind));
                    if parent_kind == Some(ViewKind::View)
                        && let Some(mention) = mentions.get_mut(child)
                    {
                        mention.fits = true;
                    }
                }
                MountItem::LayoutAnimation(animation) => {
                    animating_inserts = animation.create.is_some();
                }
                MountItem::Delete { id } => {
                    if let Some(node) = nodes.get_mut(id) {
                        node.deleting = true;
                        if node.kind == ViewKind::Screen {
                            pages.push(*id);
                        }
                    } else {
                        passing.insert(*id);
                    }
                }
                MountItem::Remove { .. }
                | MountItem::Frame { .. }
                | MountItem::Overflow { .. }
                | MountItem::TreeOrder(_) => {}
                other => {
                    if let Some(id) = subject(other) {
                        needs_view(nodes, &mut mentions, id);
                    }
                }
            }
        }
        if !buttons.is_empty() {
            for item in items {
                if let MountItem::Insert { parent, child, .. } = item
                    && buttons.contains(child)
                {
                    needs_view(nodes, &mut mentions, *parent);
                }
            }
        }
        let flat = mentions
            .into_iter()
            .filter(|(_, m)| m.fits && !m.needs_view)
            .map(|(id, _)| id)
            .collect();
        Plan {
            flat,
            promoted,
            passing,
            pages,
        }
    }

    fn apply(
        &mut self,
        item: MountItem,
        flat: &FxHashSet<NodeId>,
        passing: &FxHashSet<NodeId>,
        out: &mut Vec<MountItem>,
    ) {
        match item {
            MountItem::Create { id, kind } => {
                let is_flat = flat.contains(&id);
                self.nodes.insert(
                    id,
                    Node {
                        kind,
                        flat: is_flat,
                        parent: None,
                        children: Vec::new(),
                        frame: None,
                        last: None,
                        carried: NOT_CARRIED,
                        deleting: passing.contains(&id),
                        out: false,
                    },
                );
                if !is_flat {
                    out.push(MountItem::Create { id, kind });
                }
            }
            MountItem::Insert {
                parent,
                child,
                before,
            } => self.insert(parent, child, before, out),
            MountItem::Remove { id } => {
                let mut out_already = false;
                if let Some(node) = self.nodes.get_mut(&id) {
                    out_already = std::mem::take(&mut node.out);
                    if let Some(parent) = node.parent.take()
                        && let Some(p) = self.nodes.get_mut(&parent)
                    {
                        p.forget_child(id);
                    }
                }
                if !out_already {
                    self.remove_views(id, out);
                }
            }
            MountItem::Delete { id } => {
                let Some(node) = self.nodes.remove(&id) else {
                    out.push(MountItem::Delete { id });
                    return;
                };
                // A released subtree's children need not leave their
                // parent's list one by one (quadratic for a large one): the
                // parent goes too.
                if let Some(parent) = node.parent.and_then(|p| self.nodes.get_mut(&p))
                    && !parent.deleting
                {
                    parent.forget_child(id);
                }
                for child in node.children {
                    let Some(c) = self.nodes.get_mut(&child) else {
                        continue;
                    };
                    c.parent = None;
                    // A view takes along what is in it. A flat node has
                    // none: what the batch keeps of its content leaves the
                    // host.
                    if node.flat && !c.deleting {
                        self.remove_views(child, out);
                    }
                }
                if !node.flat {
                    out.push(MountItem::Delete { id });
                }
            }
            MountItem::Frame { id, frame } => {
                let Some(node) = self.nodes.get_mut(&id) else {
                    out.push(MountItem::Frame { id, frame });
                    return;
                };
                let before = node.frame.replace(frame);
                if node.flat {
                    if before.map(|f| f.origin) != Some(frame.origin) {
                        let views = self.real_descendants(id);
                        for view in &views {
                            self.sync_frame(*view, Cause::Along, out);
                        }
                        self.views = views;
                    }
                } else {
                    let within = node.within();
                    self.place(id, frame, within, Cause::Own, out);
                }
            }
            MountItem::Overflow { id, extent } => match self.nodes.get_mut(&id) {
                Some(node) if node.flat => node.last = extent,
                _ => out.push(MountItem::Overflow { id, extent }),
            },
            MountItem::TreeOrder(mut order) => {
                order.retain(|id| !self.is_flat(*id));
                out.push(MountItem::TreeOrder(order));
            }
            MountItem::LayoutAnimation(animation) => {
                self.animates = animation.update.is_some();
                if !self.animates {
                    self.rounded.clear();
                }
                out.push(item);
            }
            // It is about the frame that follows, not the start of the move.
            MountItem::FrameContent { id, .. } if self.carries => {
                if self.nodes.get(&id).is_some_and(|n| n.rounded(id, out)) {
                    self.start_apart(id, out);
                }
                out.push(item);
            }
            // A flat node it names was promoted as the batch began.
            other => out.push(other),
        }
    }

    fn insert(
        &mut self,
        parent: NodeId,
        child: NodeId,
        before: Option<NodeId>,
        out: &mut Vec<MountItem>,
    ) {
        let parent_is_view = self.nodes.get(&parent).map(|n| n.kind) == Some(ViewKind::View);
        if self.is_flat(child) && !parent_is_view {
            self.promote(child, out);
        }
        let was_attached = self.nodes.get(&child).is_some_and(|c| c.parent.is_some());
        self.detach(child);
        if let Some(c) = self.nodes.get_mut(&child) {
            c.parent = Some(parent);
            c.out = false;
        }
        let Some(p) = self.nodes.get_mut(&parent) else {
            // A parent this flattener never saw created (the root, a
            // window's views): it and the child are real, as sent.
            out.push(MountItem::Insert {
                parent,
                child,
                before,
            });
            return;
        };
        let at = before
            .and_then(|b| p.children.iter().position(|c| *c == b))
            .unwrap_or(p.children.len());
        p.children.insert(at, child);
        let host = self.host(parent);
        if self.is_flat(host) {
            // Under a flat subtree not in the tree yet: its views go in when
            // it does, and leave where they were until then.
            if was_attached {
                self.remove_views(child, out);
            }
            return;
        }
        // Between real views the core's sibling is already the right one.
        let stands = |id| self.nodes.get(&id).is_none_or(|n| !n.flat && !n.out);
        let below = if host == parent && before.is_none_or(stands) {
            before
        } else {
            self.next_real_after(child, host)
        };
        let views = self.real_descendants(child);
        for view in &views {
            out.push(MountItem::Insert {
                parent: host,
                child: *view,
                before: below,
            });
            self.sync_frame(*view, Cause::Placed, out);
        }
        self.views = views;
    }

    /// Takes page `id`, which the batch deletes, out of its stack unless that
    /// goes too (module docs).
    fn take_out(&mut self, id: NodeId, out: &mut Vec<MountItem>) {
        let Some(at) = self.nodes.get(&id).and_then(|page| page.parent) else {
            return;
        };
        if self.nodes.get(&at).is_some_and(|stack| stack.deleting) {
            return;
        }
        if let Some(page) = self.nodes.get_mut(&id) {
            page.out = true;
        }
        out.push(MountItem::Remove { id });
    }

    /// Detach `id` from its logical parent's children.
    fn detach(&mut self, id: NodeId) {
        let Some(parent) = self.nodes.get_mut(&id).and_then(|n| n.parent.take()) else {
            return;
        };
        if let Some(p) = self.nodes.get_mut(&parent) {
            p.forget_child(id);
        }
    }

    fn remove_views(&mut self, id: NodeId, out: &mut Vec<MountItem>) {
        if !self.is_flat(id) {
            out.push(MountItem::Remove { id });
            return;
        }
        let views = self.real_descendants(id);
        out.extend(views.iter().map(|view| MountItem::Remove { id: *view }));
        self.views = views;
    }

    /// Give flat `id` its view: create it where it is and move its real
    /// descendants under it.
    fn promote(&mut self, id: NodeId, out: &mut Vec<MountItem>) {
        let moved = self.real_descendants(id);
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        node.flat = false;
        let kind = node.kind;
        let parent = node.parent;
        let overflow = node.last.take();
        out.push(MountItem::Create { id, kind });
        if let Some(parent) = parent {
            let host = self.host(parent);
            if !self.is_flat(host) {
                let below = self.next_real_after(id, host);
                out.push(MountItem::Insert {
                    parent: host,
                    child: id,
                    before: below,
                });
            }
        }
        self.sync_frame(id, Cause::Placed, out);
        if overflow.is_some() {
            out.push(MountItem::Overflow {
                id,
                extent: overflow,
            });
        }
        for view in &moved {
            out.push(MountItem::Insert {
                parent: id,
                child: *view,
                before: None,
            });
            self.sync_frame(*view, Cause::Placed, out);
        }
        self.views = moved;
    }

    /// The nearest real node at or above `id` (`id` itself when unknown).
    fn host(&self, mut id: NodeId) -> NodeId {
        while let Some(node) = self.nodes.get(&id) {
            match node.parent {
                Some(parent) if node.flat => id = parent,
                _ => break,
            }
        }
        id
    }

    /// The offset in its host of a frame that is in `at` ([`Node::within`]):
    /// the summed origins of the flat nodes between them.
    fn offset(&self, mut at: Option<NodeId>) -> Point<Points> {
        let mut x = 0.0;
        let mut y = 0.0;
        while let Some(p) = at {
            let Some(node) = self.nodes.get(&p) else {
                break;
            };
            if !node.flat {
                break;
            }
            if let Some(f) = node.frame {
                x += f.origin.x.0;
                y += f.origin.y.0;
            }
            at = node.parent;
        }
        Point {
            x: Points(x),
            y: Points(y),
        }
    }

    /// Send real `id`'s frame, if it has one ([`Flattener::place`]).
    #[inline(always)]
    fn sync_frame(&mut self, id: NodeId, cause: Cause, out: &mut Vec<MountItem>) {
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        if let Some(frame) = node.frame {
            self.place(id, frame, node.within(), cause, out);
        }
    }

    /// Send real `id`'s `frame`, which is in `within`, in its host's
    /// coordinates. One that is there already is not sent again, unless the
    /// core sent it, and one that only rounds anew goes in place of the frame a
    /// flat node's move gave the view in this batch (module docs).
    // This and `sync_frame` run for each view of a flat node that moves, where
    // calling them costs up to a tenth more instructions.
    #[inline(always)]
    fn place(
        &mut self,
        id: NodeId,
        frame: Bounds<Points>,
        within: Option<NodeId>,
        cause: Cause,
        out: &mut Vec<MountItem>,
    ) {
        let offset = self.offset(within);
        let placed = Bounds {
            origin: Point {
                x: Points(frame.origin.x.0 + offset.x.0),
                y: Points(frame.origin.y.0 + offset.y.0),
            },
            size: frame.size,
        };
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        if cause != Cause::Own && node.last == Some(placed) {
            return;
        }
        if self.animates && cause == Cause::Along {
            node.last = Some(placed);
            node.carried = out.len() as u32;
            self.carries = true;
            out.push(MountItem::Frame { id, frame: placed });
            return;
        }
        if self.carries && node.carried != NOT_CARRIED && cause != Cause::Placed {
            if !self.animates {
                if node.round_anew(id, placed, out) {
                    if cause == Cause::Own {
                        self.rounded.push(id);
                    }
                    return;
                }
            } else if node.rounded(id, out) {
                self.start_apart(id, out);
                if let Some(node) = self.nodes.get_mut(&id) {
                    node.last = Some(placed);
                }
                out.push(MountItem::Frame { id, frame: placed });
                return;
            }
        }
        node.last = Some(placed);
        node.carried = NOT_CARRIED;
        out.push(MountItem::Frame { id, frame: placed });
    }

    /// What was taken for rounding was where a move of `id`'s own starts: place
    /// it there at once, before that move. So were the views rounded with it,
    /// as the core turns the animation off for the starts of one move alone.
    #[cold]
    fn start_apart(&mut self, id: NodeId, out: &mut Vec<MountItem>) {
        if !self.rounded.contains(&id) {
            self.rounded.clear();
            self.rounded.push(id);
        }
        // The core sets the animation right after the starts, so usually
        // nothing has moved with it yet and it is the last item.
        let animation = match &out[..] {
            [
                ..,
                MountItem::LayoutAnimation(before),
                MountItem::LayoutAnimation(_),
            ] if before.update.is_none() => out.pop(),
            _ if self.animates => {
                let animation = out.iter().rev().find_map(|item| match item {
                    MountItem::LayoutAnimation(a) => Some(MountItem::LayoutAnimation(*a)),
                    _ => None,
                });
                out.push(MountItem::LayoutAnimation(LayoutAnimation::default()));
                animation
            }
            _ => None,
        };
        for id in self.rounded.drain(..) {
            let Some(node) = self.nodes.get_mut(&id) else {
                continue;
            };
            if node.rounded(id, out)
                && let Some(frame) = node.last
            {
                node.carried = NOT_CARRIED;
                out.push(MountItem::Frame { id, frame });
            }
        }
        out.extend(animation);
    }

    /// The views that stand for `id`, in tree order: its own, or for a flat
    /// node the topmost ones inside it. In [`Flattener::views`]' allocation,
    /// which the caller gives back.
    fn real_descendants(&mut self, id: NodeId) -> Vec<NodeId> {
        let mut views = std::mem::take(&mut self.views);
        views.clear();
        self.collect_real(id, &mut views);
        views
    }

    fn collect_real(&self, id: NodeId, views: &mut Vec<NodeId>) {
        match self.nodes.get(&id) {
            Some(node) if node.flat => {
                for child in &node.children {
                    self.collect_real(*child, views);
                }
            }
            _ => views.push(id),
        }
    }

    fn first_real(&self, id: NodeId) -> Option<NodeId> {
        match self.nodes.get(&id) {
            Some(node) if node.flat => node.children.iter().find_map(|c| self.first_real(*c)),
            Some(node) if node.out => None,
            _ => Some(id),
        }
    }

    /// The first real view after `id`'s subtree among `host`'s views, the
    /// sibling to insert `id`'s views below (`None`: on top).
    fn next_real_after(&self, mut id: NodeId, host: NodeId) -> Option<NodeId> {
        loop {
            let parent = self.nodes.get(&id)?.parent?;
            let siblings = &self.nodes.get(&parent)?.children;
            // From the end: the usual case is a child just appended.
            let at = last_position(siblings, id)?;
            if let Some(found) = siblings[at + 1..].iter().find_map(|s| self.first_real(*s)) {
                return Some(found);
            }
            if parent == host {
                return None;
            }
            id = parent;
        }
    }
}

/// Where `id` is in `ids`, looked for from the end.
#[inline(always)]
fn last_position(ids: &[NodeId], id: NodeId) -> Option<usize> {
    if ids.len() < 8 {
        return ids.iter().rposition(|c| *c == id);
    }
    last_position_by_eights(ids, id)
}

/// [`last_position`] in a list that can have thousands of views: eight at a
/// time.
#[inline(never)]
fn last_position_by_eights(ids: &[NodeId], id: NodeId) -> Option<usize> {
    let mut end = ids.len();
    while let Some(start) = end.checked_sub(8) {
        if ids[start..end]
            .iter()
            .fold(false, |any, c| any | (*c == id))
        {
            break;
        }
        end = start;
    }
    ids[..end].iter().rposition(|c| *c == id)
}

/// Whether `b` is `a` but for the rounding of its sides ([`ROUNDING`]).
fn rounds_to(a: Bounds<Points>, b: Bounds<Points>) -> bool {
    let near = |a: Points, b: Points| (a.0 - b.0).abs() <= ROUNDING;
    near(a.left(), b.left())
        && near(a.top(), b.top())
        && near(a.right(), b.right())
        && near(a.bottom(), b.bottom())
}

/// The view an item is about, for the items that name one.
fn subject(item: &MountItem) -> Option<NodeId> {
    use MountItem as M;
    Some(match item {
        M::Create { id, .. }
        | M::TrackStates { id, .. }
        | M::ProjectStates { id, .. }
        | M::Remove { id }
        | M::Delete { id }
        | M::Frame { id, .. }
        | M::FrameFrom { id, .. }
        | M::FrameContent { id, .. }
        | M::Overflow { id, .. }
        | M::ViewStyle { id, .. }
        | M::Text { id, .. }
        | M::Events { id, .. }
        | M::Image { id, .. }
        | M::ScrollConfig { id, .. }
        | M::ScrollContent { id, .. }
        | M::ScrollBy { id, .. }
        | M::StickyCells { id, .. }
        | M::ScrollBehavior { id, .. }
        | M::Refreshing { id, .. }
        | M::Canvas { id, .. }
        | M::Shader { id, .. }
        | M::GpuView { id, .. }
        | M::ShaderTransition { id, .. }
        | M::NavShader { id, .. }
        | M::ShaderInput { id }
        | M::AnimationBindings { id, .. }
        | M::Gestures { id, .. }
        | M::ViewProps { id, .. }
        | M::AccessibilityLabel { id, .. }
        | M::Input { id, .. }
        | M::InputValue { id, .. }
        | M::InputContent { id, .. }
        | M::ScreenConfig { id, .. }
        | M::NativeProps { id, .. }
        | M::ModalConfig { id, .. }
        | M::Component { id, .. }
        | M::ComponentPropSlots { id, .. }
        | M::ComponentProps { id, .. }
        | M::Command { id, .. } => *id,
        M::Insert { child, .. } => *child,
        M::TreeOrder(_)
        | M::LayoutDirection { .. }
        // Not sent where views are flattened.
        | M::Directions(_)
        | M::Appearance { .. }
        | M::Keymap(_)
        | M::LayoutAnimation(_)
        | M::Animation(_) => return None,
    })
}

#[cfg(test)]
#[path = "flatten_tests.rs"]
mod tests;
