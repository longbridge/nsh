//! Where views are: measuring a node for `ref.measure()`, scrolling one
//! into view (`ref.reveal()`), and the areas descendants cover
//! outside their parents' bounds, which platforms hit-test
//! ([`MountItem::Overflow`]).

use std::{cell::RefCell, cmp::Reverse, sync::Arc};

use super::{
    Core, Key, Kind, NO_KEY, Node, ScrollState,
    list::{ListState, StickyRange},
    pointer_bit, scroll_axis_range, scroll_end_offset, scroll_to_offset,
};
use crate::{
    EventPayload, HeaderSlot, JsonValue, PayloadValue,
    chunked_slab::Slab,
    geometry::{Bounds, Point, Points, Size, point, rect},
    mount::MountItem,
    ops::{Command, NodeId, RevealOptions, ScrollAlignment},
    platform::Os,
    props::EdgeInsets,
    tailwind::state,
    text::TextEngine,
};

/// The offset that places the range `start..start + len` of a scroll
/// view's content in its `viewport` as `align` says, from `offset`. For
/// `Nearest` the viewport is what the content `inset` before and after leaves.
fn aligned(
    start: f32,
    len: f32,
    viewport: f32,
    offset: f32,
    align: ScrollAlignment,
    inset: (Points, Points),
) -> f32 {
    match align {
        ScrollAlignment::Start => start,
        ScrollAlignment::Center => start + (len - viewport) / 2.0,
        ScrollAlignment::End => start + len - viewport,
        // CSSOM View's "determine the scroll-into-view position".
        ScrollAlignment::Nearest => {
            let (lead, trail) = (inset.0.0, inset.1.0);
            let (start, viewport) = (start - lead, (viewport - lead - trail).max(0.0));
            let before = start < offset;
            let after = start + len > offset + viewport;
            if before == after {
                offset
            } else if before == (len <= viewport) {
                start
            } else {
                start + len - viewport
            }
        }
    }
}

/// What views cover, by its edges, in the points of the view around them.
#[derive(Clone, Copy)]
struct Covered {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

/// The least room that the area around a view which moves out of it gets for
/// the next steps ([`Covered::make_room`]).
const ROOM: f32 = 256.0;

impl Covered {
    /// Taken in, it changes nothing.
    const NOTHING: Self = Self {
        left: f32::INFINITY,
        top: f32::INFINITY,
        right: f32::NEG_INFINITY,
        bottom: f32::NEG_INFINITY,
    };

    /// `node`'s own box, in its points.
    #[inline]
    fn own(node: &Node) -> Self {
        let size = node.frame.size;
        let (right, bottom) = (size.width.0, size.height.0);
        Self {
            left: 0.0,
            top: 0.0,
            right,
            bottom,
        }
    }

    /// Takes in what `child` covers with its box at `at`: that with its hit
    /// slop, and the area of its descendants. Nothing for one that is not
    /// laid out: no comparison with NaN holds.
    #[inline(always)]
    fn take(&mut self, child: &Node, at: Point<Points>) {
        let (x, y, size, slop) = (at.x.0, at.y.0, child.frame.size, child.hit_slop());
        let (left, top) = (x - slop.left.0, y - slop.top.0);
        let right = x + size.width.0 + slop.right.0;
        let bottom = y + size.height.0 + slop.bottom.0;
        if right > left && bottom > top {
            self.left = self.left.min(left);
            self.top = self.top.min(top);
            self.right = self.right.max(right);
            self.bottom = self.bottom.max(bottom);
        }
        if let Some(e) = child.rare.as_ref().and_then(|r| r.overflow) {
            self.left = self.left.min(x + e.origin.x.0);
            self.top = self.top.min(y + e.origin.y.0);
            self.right = self.right.max(x + e.origin.x.0 + e.size.width.0);
            self.bottom = self.bottom.max(y + e.origin.y.0 + e.size.height.0);
        }
    }

    #[inline(always)]
    fn union(&mut self, other: &Self) {
        self.left = self.left.min(other.left);
        self.top = self.top.min(other.top);
        self.right = self.right.max(other.right);
        self.bottom = self.bottom.max(other.bottom);
    }

    #[inline]
    fn shifted(self, by: Point<Points>) -> Self {
        Self {
            left: self.left + by.x.0,
            top: self.top + by.y.0,
            right: self.right + by.x.0,
            bottom: self.bottom + by.y.0,
        }
    }

    /// On each side where it reaches out of `now`, makes it reach twice as
    /// far out of the view's `own` box. A view that is dragged out step by
    /// step so changes the areas of all the views around it a few times only.
    fn make_room(&mut self, now: &Self, own: &Self) {
        let room = |grows: bool, out: f32| if grows { out.max(ROOM) } else { 0.0 };
        self.left -= room(self.left < now.left, own.left - self.left);
        self.top -= room(self.top < now.top, own.top - self.top);
        self.right += room(self.right > now.right, self.right - own.right);
        self.bottom += room(self.bottom > now.bottom, self.bottom - own.bottom);
    }

    /// Whether it reaches out of `of`.
    #[inline]
    fn exceeds(&self, of: &Self) -> bool {
        self.left < of.left - OVERFLOW_EPSILON
            || self.top < of.top - OVERFLOW_EPSILON
            || self.right > of.right + OVERFLOW_EPSILON
            || self.bottom > of.bottom + OVERFLOW_EPSILON
    }

    #[inline]
    fn bounds(&self) -> Bounds<Points> {
        rect(
            self.left,
            self.top,
            self.right - self.left,
            self.bottom - self.top,
        )
    }
}

/// Whether `node` was laid out: its frame is a place in its parent.
#[inline]
fn has_frame(node: &super::Node) -> bool {
    (node.created || node.culled) && node.layout.is_some() && valid(&node.frame)
}

/// Where a view is, from the last layout (`ref.measure()`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measurement {
    /// The frame relative to the parent view, as `onLayout` reports it.
    pub frame: Bounds<Points>,
    /// The top left corner in the coordinates of the root view the view is
    /// in (the surface, or the modal it is shown in): those of touches'
    /// `pageX` / `pageY` (`pagePosition`). Scroll offsets and zoom scales of the scroll
    /// views and lists around it are applied; transforms are not.
    pub page: Point<Points>,
}

impl Measurement {
    /// The JS object `ref.measure()` resolves to.
    pub(crate) fn to_json(self) -> JsonValue {
        serde_json::json!({
            "bounds": {
                "origin": { "x": self.frame.origin.x.0, "y": self.frame.origin.y.0 },
                "size": { "width": self.frame.size.width.0, "height": self.frame.size.height.0 },
            },
            "pagePosition": { "x": self.page.x.0, "y": self.page.y.0 },
        })
    }
}

/// Where a list's viewport starts among its rows
/// (`ref.measureScrollPosition()`), as GPUI's `ListOffset`: the row there
/// and how far into it, along the list's axis from the side item 0 is on
/// (the top, the bottom of an inverted list). Scrolling the list to row
/// `index` with a view offset of `-offset` puts the viewport's start back
/// there, wherever the list's sizes still are estimates.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[non_exhaustive]
pub struct ListScrollPosition {
    /// The first item of the row the viewport starts in (`0` while it
    /// starts in the header or before it).
    pub index: u32,
    /// How far past the row's start the viewport starts: negative before
    /// the first row, past the row's size in the gap after it.
    pub offset: Points,
}

impl ListScrollPosition {
    /// The JS object `ref.measureScrollPosition()` resolves to.
    pub(crate) fn to_json(self) -> JsonValue {
        serde_json::json!({ "index": self.index, "offset": self.offset.0 })
    }
}

/// Descendants reaching less than this far out of a view do not count
/// (rounding).
const OVERFLOW_EPSILON: f32 = 0.5;

/// Minimum child count before [`Core::find_hit_child`] builds a cached
/// monotonic [`HitColumn`] index; smaller parents are scanned linearly.
const HIT_COLUMN_MIN: usize = 64;

/// Maximum ranked children sorted on the stack in [`Core::find_ranked_hit_child`]
/// without heap allocation.
const RANKED_STACK_CAP: usize = 32;

/// Cached hit-testing indices for large parents, valid for one
/// `(cull_epoch, hit_epoch)` pair.
pub(super) struct HitColumns {
    epoch: (u64, u64),
    by_parent: rustc_hash::FxHashMap<Key, Arc<HitColumn>>,
}

impl Default for HitColumns {
    fn default() -> Self {
        Self {
            epoch: (u64::MAX, u64::MAX),
            by_parent: rustc_hash::FxHashMap::default(),
        }
    }
}

enum HitColumn {
    /// Plain children are not monotonically ordered along either axis (or
    /// contain large unclipped subtrees): fall back to reverse linear scan.
    Walked {
        ranked_pos: Option<Vec<Key>>,
        ranked_neg: Option<Vec<Key>>,
    },
    /// Plain (`stack_rank == (0, false)`) hittable children with valid frames
    /// are monotonically ordered by hit-interval start along one axis.
    /// `max_ends[i] = max_{j <= i} ends[j]`, so both `starts` and `max_ends`
    /// are non-decreasing and binary search narrows candidates to `lo..hi`.
    Stacked {
        horizontal: bool,
        plain: Vec<Key>,
        starts: Vec<f32>,
        max_ends: Vec<f32>,
        ranked_pos: Option<Vec<Key>>,
        ranked_neg: Option<Vec<Key>>,
    },
}

impl super::Node {
    fn clips_hits(&self) -> bool {
        self.view_style.overflow_hidden
            || matches!(self.kind, Kind::Scroll | Kind::List | Kind::Stack)
    }

    /// Whether nothing in the node is hit at `p` (its coordinates): `p` is
    /// outside the bounds of a node that clips, or outside its `clipPath`,
    /// which cuts the node itself too.
    fn cuts_off(&self, p: Point<Points>) -> bool {
        let size = self.frame.size;
        let inside = p.x.0 >= 0.0 && p.y.0 >= 0.0 && p.x < size.width && p.y < size.height;
        (!inside && self.clips_hits()) || self.clip_path_cuts(p)
    }

    fn clip_path_cuts(&self, p: Point<Points>) -> bool {
        (self.view_style.clip_path()).is_some_and(|c| !c.contains(self.frame.size, p))
    }

    fn hit_slop(&self) -> EdgeInsets {
        self.props
            .as_ref()
            .map_or(EdgeInsets::default(), |p| p.hit_slop)
    }
}

/// What a view a passed-on pointer is looked for in takes of the
/// `pointerEvents` around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Around {
    /// No `none`.
    Open = 0,
    /// The `none` of a view inside the element the pointer is passed on
    /// into.
    None = 1,
    /// It is that element: neither its own value nor those around it count.
    Top = 2,
}

/// How a pointer meets a node ([`Core::pointer_hit`]).
struct PointerHit<'a> {
    node: &'a super::Node,
    /// The node itself is hit.
    own: bool,
    /// What its children take of it; `None` when they are not looked into.
    children: Option<Around>,
    /// The point in its content (its scroll offset and zoom undone).
    inner: Point<Points>,
}

#[inline]
pub(super) fn valid(r: &Bounds<Points>) -> bool {
    // False when either is NaN: one comparison looks at both.
    let ordered = |a: Points, b: Points| a.0 <= b.0 || a.0 > b.0;
    ordered(r.origin.x, r.origin.y) && ordered(r.size.width, r.size.height)
}

/// Where node `n` is in its parent, zero before it has a frame.
#[inline(always)]
fn own_origin(n: &Node) -> (f32, f32) {
    if n.layout.is_some() && valid(&n.frame) {
        (n.frame.origin.x.0, n.frame.origin.y.0)
    } else {
        unplaced_origin()
    }
}

/// Whether `node` is a list that puts its rows from its other end: the core
/// does not know where on screen they are.
fn mirrored_list(node: &Node) -> bool {
    (node.list.as_ref()).is_some_and(|l| l.horizontal && l.mirrored)
}

/// Out of the way of the nodes that have a frame.
#[cold]
#[inline(never)]
fn unplaced_origin() -> (f32, f32) {
    (0.0, 0.0)
}

/// The core's nodes, with the page origins measured from them.
///
/// [`Core::measure`] walks up a view's ancestors, adding frames and the
/// scroll offsets and zooms of the scroll views around it, and checks that
/// the walk ends at the tree's root. A commit answering many `measure()`
/// calls, or a pointer passed on into a deep tree, would walk the same
/// ancestors again for each. Instead each node's way to its page is
/// remembered (`PageOrigin`), so the first measurement under an ancestor
/// pays for the walk and later ones read their parent's.
///
/// Everything that way depends on is in the nodes (frames, parents, kinds,
/// scroll and list state) or is `Core::header_heights`. Any mutable
/// borrow of the nodes ([`DerefMut`](std::ops::DerefMut)) moves the epoch
/// on, as does [`Nodes::invalidate_pages`]; remembered origins of an older
/// epoch are not read. That makes the cache correct for every change
/// without each place that moves a view knowing about it, at the cost of
/// forgetting it on changes that move nothing.
pub(super) struct Nodes {
    slab: Slab<super::Node>,
    /// Moved on by every mutable borrow of `slab`.
    epoch: u64,
    /// Indexed by key; grown when a node is measured.
    pages: RefCell<Vec<PageOrigin>>,
}

/// How far what has `place` was drawn from where it is laid out, for the views
/// measured next: most are moved by the same view, or by none.
#[derive(Default)]
pub(super) struct Mover {
    place: Place,
    /// Zero too where the core does not know it.
    shift: (f32, f32),
}

/// How a node's position becomes a page position, as of `epoch`: a point
/// `p` added to the node's frame origin (as the walk up from a
/// descendant has it) is at `scale * p + offset` in its root view.
#[derive(Clone, Copy, Default)]
struct PageOrigin {
    /// 0: never worked out (the nodes' epoch starts at 1).
    epoch: u64,
    scale: f32,
    offset: (f32, f32),
    place: Place,
}

impl PageOrigin {
    /// A copy, read field by field as it was written: one wide read of what
    /// was just written in parts waits for all of them.
    #[inline(always)]
    fn read(&self) -> Self {
        Self {
            epoch: 0,
            scale: self.scale,
            offset: self.offset,
            place: self.place,
        }
    }

    #[inline(always)]
    fn write(&mut self, page: Self, epoch: u64) {
        self.epoch = epoch;
        self.scale = page.scale;
        self.offset = page.offset;
        self.place = page.place;
    }
}

/// What a [`PageOrigin`] says about the views from a node up to its page, in
/// the room one flag takes, so that a page where nothing moves need not be
/// walked to know that:
///
/// - bit 0: the node hangs from the main tree's root ([`Core::in_tree`]);
/// - bit 1: it is in a row of a mirrored list, whose place on screen the
///   core does not know;
/// - bits 3 and up: one more than the key of the innermost view that may be
///   drawn away from where it is laid out ([`Core::may_move`]), 0 for none
///   (no tree has the 2^29 nodes that would not fit);
/// - bit 2: another view around that one may be too.
#[derive(Clone, Copy, Default)]
struct Place(u32);

impl Place {
    #[inline]
    fn in_tree(self) -> bool {
        self.0 & 1 != 0
    }

    /// Nothing around it moves it.
    #[inline]
    fn still(self) -> bool {
        self.0 <= 1
    }

    #[inline]
    fn mirrored(self) -> bool {
        self.0 & 2 != 0
    }

    #[inline]
    fn in_mirrored_row(self) -> Self {
        Self(self.0 | 2)
    }

    /// The same, in view `key` that may move.
    #[inline]
    fn moved_by(self, key: Key) -> Self {
        Self((key + 1) << 3 | ((self.0 > 3) as u32) << 2 | self.0 & 3)
    }

    #[inline]
    fn mover(self) -> Option<Key> {
        (self.0 >> 3).checked_sub(1)
    }

    /// The one view that may move it, its place being known.
    #[inline]
    fn only_mover(self) -> Option<Key> {
        if self.0 & 6 == 0 { self.mover() } else { None }
    }

    /// Whether only [`Self::mover`] may move it.
    #[inline]
    fn moved_once(self) -> bool {
        self.0 & 4 == 0
    }
}

impl Nodes {
    pub(super) fn new(slab: Slab<super::Node>) -> Self {
        Self {
            slab,
            epoch: 1,
            pages: RefCell::new(Vec::new()),
        }
    }

    /// Forgets the page origins: what they depend on outside the nodes
    /// changed (the native header).
    pub(super) fn invalidate_pages(&mut self) {
        self.epoch += 1;
    }

    /// Projecting data alone (e.g. moving `data-drag-over` between rows)
    /// moves no view. Any restyle that follows still goes through DerefMut.
    pub(super) fn set_data(&mut self, key: Key, data: Box<[&'static str]>) {
        self.slab[key as usize].set_rare(data, |r| &mut r.data);
    }

    /// What overlay `key` goes by, to change it: no page origin depends on
    /// it, so those remembered stay.
    pub(super) fn overlay_mut(&mut self, key: Key) -> Option<&mut super::overlay::OverlayState> {
        (self.slab.get_mut(key as usize)?.root.as_mut())
            .and_then(|root| root.overlay.as_deref_mut())
    }

    /// Makes room at once for the pages of `keys` and of what is right in
    /// them, which are measured next, unless growing once would do.
    pub(super) fn reserve_pages(&self, keys: impl Iterator<Item = Key>) {
        let Some(last) = keys.max() else {
            return;
        };
        let pages = &mut *self.pages.borrow_mut();
        if last as usize >= pages.capacity() * 2 {
            let len = last as usize + 1;
            let room = (len + len / 64).min(self.slab.len()).max(len);
            pages.reserve_exact(room - pages.len());
        }
    }

    /// Makes room for `len` pages. It doubles, but not far past the nodes
    /// there are: that room would stay empty. Where keys go higher than
    /// that, as many views are gone, it grows by an eighth.
    #[cold]
    fn grow_pages(&self, pages: &mut Vec<PageOrigin>, len: usize) {
        if pages.capacity() < len {
            let most = self.slab.len() + self.slab.len() / 8;
            let room = if len > most {
                len + len / 8
            } else {
                (pages.capacity() * 2).clamp(len, most)
            };
            pages.reserve_exact(room - pages.len());
        }
        pages.resize(len, PageOrigin::default());
    }

    /// Sets the frame of node `key` to another; the one before. Its page
    /// origin is remembered with that of any node in it, so when it is not, no
    /// remembered one is stale.
    pub(super) fn replace_frame(&mut self, key: Key, frame: Bounds<Points>) -> Bounds<Points> {
        let node = &mut self.slab[key as usize];
        if (self.pages.get_mut().get(key as usize)).is_some_and(|page| page.epoch == self.epoch) {
            self.epoch += 1;
        }
        std::mem::replace(&mut node.frame, frame)
    }
}

/// Which views are around the anchors looked up: one bit for the keys that
/// share it, as cheap to note as to look for. It may take another view for one
/// of them, and the overlays then look again for nothing.
#[derive(Debug, Default)]
pub(super) struct AnchorPaths([u64; 8]);

impl AnchorPaths {
    fn bit(key: Key) -> (usize, u64) {
        (key as usize / 64 % 8, 1 << (key % 64))
    }

    pub(super) fn insert(&mut self, key: Key) {
        let (word, bit) = Self::bit(key);
        self.0[word] |= bit;
    }

    pub(super) fn contains(&self, key: Key) -> bool {
        let (word, bit) = Self::bit(key);
        self.0[word] & bit != 0
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0 == [0; 8]
    }

    fn clear(&mut self) {
        self.0 = [0; 8];
    }
}

/// A view styled sticky or list row `key` (node `cell`) that the scroll view
/// `view` may hold in place: `NO_KEY` while the view has no sticky range
/// ([`Core::anchor_path`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Pin {
    pub(super) key: Key,
    cell: NodeId,
    view: Key,
}

impl std::ops::Deref for Nodes {
    type Target = Slab<super::Node>;

    fn deref(&self) -> &Self::Target {
        &self.slab
    }
}

impl std::ops::DerefMut for Nodes {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // A change to any node may move views: remembered origins are stale.
        self.epoch += 1;
        &mut self.slab
    }
}

/// What a press passed on into an element takes
/// ([`crate::element::ElementRef::press_at`]), with the point in it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum PressTarget {
    /// A view that hears presses: it gets `onPress`.
    Press(NodeId, Point<Points>),
    /// An input: it takes the focus and the caret, as a pointer's press
    /// on it would (#6965).
    Input(NodeId, Point<Points>),
}

#[cfg(test)]
impl PressTarget {
    /// The view that takes the press.
    pub(super) fn node(self) -> NodeId {
        match self {
            Self::Press(node, _) | Self::Input(node, _) => node,
        }
    }
}

impl<M: TextEngine> Core<M> {
    /// A pointer passed on into a view starts inside the zooms around it.
    /// Undo those here. [`Self::pointer_hit`] handles any zoom inside it.
    fn pointer_in_view(&self, key: Key, page: Point<Points>) -> Option<Point<Points>> {
        let (bounds, scale) = self.shown(key)?;
        Some((page - bounds.origin) / scale)
    }

    /// The view a pointer pressing at `page` (in the root view `id` is in)
    /// would press inside `id`, with the last layout: the innermost,
    /// topmost one there that hears presses or is an input, and the point
    /// in it. `id`'s own `pointerEvents` and those around it do not count:
    /// the component asking lies a hit layer of its own over it.
    pub(super) fn press_target(&self, id: NodeId, page: Point<Points>) -> Option<PressTarget> {
        let key = self.key(id).ok()?;
        self.press_target_in(key, self.pointer_in_view(key, page)?, Around::Top)
    }

    fn press_target_in(&self, key: Key, p: Point<Points>, around: Around) -> Option<PressTarget> {
        let hit = self.pointer_hit(key, p, around)?;
        if let Some(around) = hit.children
            && let Some(found) = self.find_hit_child(key, hit.node, hit.inner, |child| {
                let origin = self.nodes[child as usize].frame.origin;
                let at = point(hit.inner.x - origin.x, hit.inner.y - origin.y);
                self.press_target_in(child, at, around)
            })
        {
            return Some(found);
        }
        let node = hit.node;
        if !hit.own {
            return None;
        }
        // One that takes no focus (disabled, `focusable={false}`) lets the
        // press through to the views behind, as its own press would do nothing.
        if node.kind == Kind::Input {
            let focusable = node.props.as_ref().and_then(|p| p.focusable);
            return (focusable != Some(false) && !self.disabled_in_tree(key))
                .then_some(PressTarget::Input(node.id, p));
        }
        node.mounted_events()
            .contains(crate::EventKind::Press)
            .then_some(PressTarget::Press(node.id, p))
    }

    /// How a pointer at `p` (`key`'s coordinates) meets `key`: `None` when
    /// neither it nor anything in it can be hit there. The `pointerEvents`
    /// above the element the pointer is passed on into do not count, though
    /// `class_pointer` has them (#8598).
    fn pointer_hit(&self, key: Key, p: Point<Points>, around: Around) -> Option<PointerHit<'_>> {
        use crate::props::PointerEvents;
        let node = &self.nodes[key as usize];
        let bits = node.pointer_bits;
        let set = node
            .props
            .as_deref()
            .map_or(PointerEvents::Auto, |p| p.pointer_events);
        // Whether it is hit itself, and what its children take of it.
        let (mut own, mut children) = (true, Some(Around::Open));
        // Most views say nothing of it, nor does one with `auto` that
        // inherits no `none`.
        let says = bits & (pointer_bit::NONE | pointer_bit::BOX_NONE | pointer_bit::BOX_ONLY);
        if (says | around as u8 != 0 || set != PointerEvents::Auto) && around != Around::Top {
            let none = bits & pointer_bit::OTHER == 0
                && (bits & pointer_bit::NONE != 0 || around == Around::None);
            let pointer = match set {
                PointerEvents::Auto if !none => pointer_bit::other(bits),
                PointerEvents::Auto if bits & pointer_bit::AUTO_INSIDE != 0 => {
                    PointerEvents::BoxNone
                }
                PointerEvents::Auto => return None,
                set => set,
            };
            if none {
                children = Some(Around::None);
            }
            match pointer {
                PointerEvents::None => return None,
                PointerEvents::BoxNone => own = false,
                PointerEvents::BoxOnly => children = None,
                PointerEvents::Auto => {}
            }
        }
        if node.layout.is_none()
            || !valid(&node.frame)
            || node.view_style.hidden
            || node.hidden_in_text
        {
            return None;
        }
        if node.children.is_empty() {
            children = None;
        }
        let size = node.frame.size;
        let inside = p.x.0 >= 0.0 && p.y.0 >= 0.0 && p.x < size.width && p.y < size.height;
        if (!inside && (children.is_none() || node.clips_hits())) || node.clip_path_cuts(p) {
            return None;
        }
        let inner = match node.scroll.as_deref() {
            Some(scroll) => {
                let (sx, sy) = self.content_offset(node, scroll);
                point(
                    Points((p.x.0 + sx) / scroll.zoom),
                    Points((p.y.0 + sy) / scroll.zoom),
                )
            }
            None => p,
        };
        Some(PointerHit {
            node,
            own: own && inside,
            children,
            inner,
        })
    }

    /// Whether view `key` shows in `root` at `page` with the last layout:
    /// neither a view around it ([`super::Node::cuts_off`]) nor its own
    /// `clipPath` cuts it off there. The caller checks the pointer is in
    /// `key`'s frame. What is around a root view or an overlay does not
    /// clip it.
    ///
    /// A view clips where it is drawn: one whose place on screen the core
    /// does not know ([`Self::drawn_shift`]) is taken to cut nothing off,
    /// rather than to refuse a pointer over what the user sees.
    pub(super) fn shows_at(&self, key: Key, page: Point<Points>, root: Key) -> bool {
        let mut k = key;
        loop {
            let node = &self.nodes[k as usize];
            let clips = (k != key && node.clips_hits()) || node.view_style.clip_path().is_some();
            if clips
                && valid(&node.frame)
                && let Some((dx, dy)) = self.drawn_shift(k)
            {
                let PageOrigin { scale, offset, .. } = self.page_origin(k);
                let p = point(
                    Points((page.x.0 - dx - offset.0) / scale),
                    Points((page.y.0 - dy - offset.1) / scale),
                );
                if node.clip_path_cuts(p) || (k != key && node.cuts_off(p)) {
                    return false;
                }
            }
            if node.is_overlay() {
                return self.root_view_of(k) == root;
            }
            if node.parent == NO_KEY || self.is_own_root_view(node) {
                return k == root;
            }
            k = node.parent;
        }
    }

    /// How far from where [`Self::measure`] places view `key` it is drawn,
    /// on its page: moved by its own and its ancestors' translations and by
    /// the scroll views that pin them (`position: sticky`, a list's sticky
    /// rows). `None` when that is no known translation: a scale, a rotation,
    /// an animated value, a row of a mirrored list.
    #[inline]
    fn drawn_shift(&self, key: Key) -> Option<(f32, f32)> {
        let place = self.page_origin(key).place;
        if place.still() {
            return Some((0.0, 0.0));
        }
        self.place_shift(place)
    }

    /// [`Self::drawn_shift`] of a view with `place`: each view from it up
    /// that may move.
    fn place_shift(&self, mut place: Place) -> Option<(f32, f32)> {
        if place.mirrored() {
            return None;
        }
        let (mut x, mut y) = (0.0, 0.0);
        while let Some(mover) = place.mover() {
            let node = &self.nodes[mover as usize];
            let scale = self.page_origin(mover).scale;
            let (dx, dy) = self.own_shift(mover, node, scale)?;
            x += dx;
            y += dy;
            if place.moved_once() {
                break;
            }
            place = self.page_origin(node.parent).place;
        }
        Some((x, y))
    }

    /// How far view `key` that may move (`node`, shown at `scale`) is moved
    /// by itself.
    #[inline]
    fn own_shift(&self, key: Key, node: &Node, scale: f32) -> Option<(f32, f32)> {
        let (mut x, mut y) = self.translation_of(node)?;
        if self.pinning_scrolls != 0 {
            let (px, py) = self.pin_shift(key)?;
            x += px;
            y += py;
        }
        Some((x * scale, y * scale))
    }

    /// Whether node `n` may be drawn away from where it is laid out: it has
    /// a transform, or a scroll view may pin it. `pinning_scrolls` changes
    /// only with a scroll view's ranges, so the nodes' epoch covers it.
    #[inline(always)]
    fn may_move(&self, n: &Node) -> bool {
        (n.view_style.0.as_ref()).is_some_and(|style| !style.transform.ops().is_empty())
            || (self.pinning_scrolls != 0
                && (n.kind == Kind::Cell || n.rare.as_ref().is_some_and(|r| r.sticky.is_some())))
    }

    /// What `node`'s transform moves it by, when it only does that.
    fn translation_of(&self, node: &super::Node) -> Option<(f32, f32)> {
        use crate::{animation::AnimationProp, transform::TransformKind as T};
        let Some(style) = node.view_style.0.as_ref() else {
            return Some((0.0, 0.0));
        };
        let ops = style.transform.ops();
        let animated = |(prop, _): &(AnimationProp, _)| matches!(prop, AnimationProp::Transform(_));
        if !ops.is_empty()
            && (node.rare.as_ref()).is_some_and(|rare| rare.animated.iter().any(animated))
        {
            return None;
        }
        let size = node.frame.size;
        let (mut x, mut y) = (0.0, 0.0);
        for op in ops {
            match op.kind {
                T::TranslateX => x += op.value,
                T::TranslateY => y += op.value,
                T::TranslateXFraction => x += op.value * size.width.0,
                T::TranslateYFraction => y += op.value * size.height.0,
                kind if op.value == kind.identity() => {}
                _ => return None,
            }
        }
        Some((x, y))
    }

    /// The scroll view and published range that can hold `key` in place.
    fn pin_range(&self, key: Key) -> Option<(&Node, &ScrollState, &StickyRange)> {
        let node = &self.nodes[key as usize];
        let view = if node.kind == Kind::Cell {
            // Its list's, or the one the list scrolls with, which may be
            // outside one that scrolls the other way.
            let list = self.nodes.get(node.parent as usize)?.list.as_ref()?;
            match (list.parent, &list.outer) {
                (false, _) => node.parent,
                (true, outer) => outer.as_ref().filter(|outer| outer.scrolls)?.view,
            }
        } else {
            node.rare().sticky.as_ref()?;
            self.sticky_scroller(key)?.0
        };
        let view = self.nodes.get(view as usize)?;
        let scroll = view.scroll.as_deref()?;
        let range = scroll.page_sticky.iter().find(|r| r.cell == node.id)?;
        Some((view, scroll, range))
    }

    /// How far the scroll view around sticky view or list row `key` holds it
    /// from where it is laid out. An animated inset or a mirrored horizontal
    /// list makes this shift unknown.
    #[inline(never)]
    fn pin_shift(&self, key: Key) -> Option<(f32, f32)> {
        match self.pin_range(key) {
            Some((view, scroll, range)) => self.range_shift(view, scroll, range),
            None => Some((0.0, 0.0)),
        }
    }

    /// [`Self::pin_shift`] of the view with sticky range `range` in `view`.
    #[inline]
    fn range_shift(
        &self,
        view: &Node,
        scroll: &ScrollState,
        range: &StickyRange,
    ) -> Option<(f32, f32)> {
        let horizontal = scroll.horizontal;
        if range.offset.is_some() || (horizontal && view.list.as_ref().is_some_and(|l| l.mirrored))
        {
            return None;
        }
        let (x, y) = self.content_offset(view, scroll);
        let along = Points(if horizontal { x } else { y });
        let by = crate::scroll::sticky_shift(along, Points(range.start), Points(range.end)).0;
        Some(if horizontal { (by, 0.0) } else { (0.0, by) })
    }

    /// The first `Some` `f` gives for the children of `key` (`node`) a pointer at
    /// `inner` (`key`'s content coordinates) can hit, topmost first, as the
    /// platform stacks them: the last of the highest
    /// [`super::Node::stack_rank`] (a sticky view above plain siblings of its
    /// `zIndex`).
    fn find_hit_child<T>(
        &self,
        key: Key,
        node: &super::Node,
        inner: Point<Points>,
        mut f: impl FnMut(Key) -> Option<T>,
    ) -> Option<T> {
        let has_ranked = node.has_ranked_children();
        if node.children.len() < HIT_COLUMN_MIN {
            if !has_ranked {
                return node
                    .children
                    .iter()
                    .rev()
                    .copied()
                    .filter(|&c| self.is_hittable_child(c))
                    .find_map(f);
            }
            if let Some(hit) = self.find_ranked_hit_child(key, true, &mut f) {
                return Some(hit);
            }
            if let Some(hit) = node
                .children
                .iter()
                .rev()
                .copied()
                .filter(|&c| {
                    let child = &self.nodes[c as usize];
                    !child.inline && !child.is_overlay() && child.stack_rank() == (0, false)
                })
                .find_map(&mut f)
            {
                return Some(hit);
            }
            return self.find_ranked_hit_child(key, false, &mut f);
        }

        // Large parent: reuse (or build once per layout/hit epoch) a cached
        // `HitColumn`, dropping the RefCell guard before invoking `f` so
        // nested large parents never double-borrow `hit_columns`.
        let col = self.hit_column_for(key);
        let (ranked_pos, ranked_neg) = match col.as_ref() {
            HitColumn::Walked {
                ranked_pos,
                ranked_neg,
            }
            | HitColumn::Stacked {
                ranked_pos,
                ranked_neg,
                ..
            } => (ranked_pos.as_deref(), ranked_neg.as_deref()),
        };

        // 1. Positive ranked children (`stack_rank > (0, false)`), topmost first.
        if has_ranked {
            if let Some(cached) = ranked_pos {
                if let Some(hit) = cached.iter().copied().find_map(&mut f) {
                    return Some(hit);
                }
            } else if let Some(hit) = self.find_ranked_hit_child(key, true, &mut f) {
                return Some(hit);
            }
        }

        // 2. Plain children (`stack_rank == (0, false)`), topmost (latest) first.
        match col.as_ref() {
            HitColumn::Stacked {
                horizontal,
                plain,
                starts,
                max_ends,
                ..
            } => {
                let coord = if *horizontal { inner.x.0 } else { inner.y.0 };
                if coord.is_nan() {
                    if let Some(hit) = plain.iter().rev().copied().find_map(&mut f) {
                        return Some(hit);
                    }
                } else {
                    // Widen slightly for IEEE-754 rounding between `coord - orig < size`
                    // and `orig + size`.
                    let eps = coord.abs() * 1e-5 + 1e-3;
                    let lo = max_ends.partition_point(|&me| me + eps < coord);
                    let hi = starts.partition_point(|&s| s <= coord + eps);
                    if lo < hi
                        && let Some(hit) = plain[lo..hi].iter().rev().copied().find_map(&mut f)
                    {
                        return Some(hit);
                    }
                }
            }
            HitColumn::Walked { .. } => {
                let node = &self.nodes[key as usize];
                if let Some(hit) = node
                    .children
                    .iter()
                    .rev()
                    .copied()
                    .filter(|&c| {
                        let child = &self.nodes[c as usize];
                        !child.inline
                            && !child.is_overlay()
                            && (!has_ranked || child.stack_rank() == (0, false))
                    })
                    .find_map(&mut f)
                {
                    return Some(hit);
                }
            }
        }

        // 3. Negative ranked children (`stack_rank < (0, false)`), topmost first.
        if has_ranked {
            if let Some(cached) = ranked_neg {
                if let Some(hit) = cached.iter().copied().find_map(&mut f) {
                    return Some(hit);
                }
            } else if let Some(hit) = self.find_ranked_hit_child(key, false, &mut f) {
                return Some(hit);
            }
        }

        None
    }

    fn is_hittable_child(&self, child: Key) -> bool {
        let node = &self.nodes[child as usize];
        !node.inline && !node.is_overlay()
    }

    /// Tests either the positive (`stack_rank > (0, false)`) or negative
    /// (`stack_rank < (0, false)`) half of `key`'s `ranked_children` topmost
    /// first without touching unranked siblings.
    fn find_ranked_hit_child<T>(
        &self,
        key: Key,
        positive: bool,
        f: &mut impl FnMut(Key) -> Option<T>,
    ) -> Option<T> {
        let node = &self.nodes[key as usize];
        let ranked = node.ranked_children();
        let in_half = |r: (i32, bool)| {
            if positive {
                r > (0, false)
            } else {
                r < (0, false)
            }
        };
        let mut stack_buf = [0 as Key; RANKED_STACK_CAP];
        let mut stack_len = 0usize;
        let mut heap_buf: Vec<Key> = Vec::new();
        let mut first_rank: Option<(i32, bool)> = None;
        let mut all_same_rank = true;

        for &c in ranked {
            let child = &self.nodes[c as usize];
            if child.inline || child.is_overlay() {
                continue;
            }
            let rank = child.stack_rank();
            if !in_half(rank) {
                continue;
            }
            match first_rank {
                None => first_rank = Some(rank),
                Some(r) if r != rank => all_same_rank = false,
                _ => {}
            }
            if heap_buf.is_empty() && stack_len < RANKED_STACK_CAP {
                stack_buf[stack_len] = c;
                stack_len += 1;
            } else {
                if heap_buf.is_empty() {
                    heap_buf.reserve(ranked.len());
                    heap_buf.extend_from_slice(&stack_buf[..stack_len]);
                }
                heap_buf.push(c);
            }
        }

        let len = if heap_buf.is_empty() {
            stack_len
        } else {
            heap_buf.len()
        };
        if len == 0 {
            return None;
        }
        let slice: &mut [Key] = if heap_buf.is_empty() {
            &mut stack_buf[..stack_len]
        } else {
            &mut heap_buf
        };
        if len == 1 {
            return f(slice[0]);
        }

        if node.ranked_ordered() {
            if !all_same_rank {
                slice.sort_by_key(|&c| self.nodes[c as usize].stack_rank());
            }
            return slice.iter().rev().copied().find_map(f);
        }

        // `ranked_children` is unordered: sort by rank first; if every rank is
        // distinct, sibling order cannot affect the result.
        slice.sort_by_key(|&c| self.nodes[c as usize].stack_rank());
        let has_tie = slice.windows(2).any(|w| {
            self.nodes[w[0] as usize].stack_rank() == self.nodes[w[1] as usize].stack_rank()
        });
        if !has_tie {
            return slice.iter().rev().copied().find_map(f);
        }

        // Equal ranks with unordered `ranked_children`: recover true sibling
        // order from `node.children` for just this half's ranked children.
        let mut ordered = Vec::with_capacity(len);
        for &c in &node.children {
            let child = &self.nodes[c as usize];
            if !child.inline && !child.is_overlay() && in_half(child.stack_rank()) {
                ordered.push(c);
            }
        }
        ordered.sort_by_key(|&c| self.nodes[c as usize].stack_rank());
        ordered.into_iter().rev().find_map(f)
    }

    fn hit_column_for(&self, key: Key) -> Arc<HitColumn> {
        let epoch = (self.cull_epoch, self.hit_epoch);
        {
            let mut cache = self.hit_columns.borrow_mut();
            if cache.epoch != epoch {
                cache.by_parent.clear();
                cache.epoch = epoch;
            } else if let Some(existing) = cache.by_parent.get(&key) {
                return Arc::clone(existing);
            }
        }
        let built = Arc::new(self.build_hit_column(key));
        let mut cache = self.hit_columns.borrow_mut();
        if cache.epoch == epoch {
            cache.by_parent.insert(key, Arc::clone(&built));
        }
        built
    }

    fn build_hit_column(&self, key: Key) -> HitColumn {
        let node = &self.nodes[key as usize];
        let (ranked_pos, ranked_neg) = if node.has_ranked_children() && !node.ranked_ordered() {
            let mut pos = Vec::new();
            let mut neg = Vec::new();
            for &c in &node.children {
                let child = &self.nodes[c as usize];
                if child.inline || child.is_overlay() {
                    continue;
                }
                let rank = child.stack_rank();
                if rank > (0, false) {
                    pos.push(c);
                } else if rank < (0, false) {
                    neg.push(c);
                }
            }
            pos.sort_by_key(|&c| self.nodes[c as usize].stack_rank());
            pos.reverse();
            neg.sort_by_key(|&c| self.nodes[c as usize].stack_rank());
            neg.reverse();
            (Some(pos), Some(neg))
        } else {
            (None, None)
        };

        let scroll_horizontal = node.scroll.as_deref().is_some_and(|s| s.horizontal);
        for horizontal in [scroll_horizontal, !scroll_horizontal] {
            if let Some((plain, starts, max_ends)) = self.try_build_hit_column_axis(key, horizontal)
            {
                return HitColumn::Stacked {
                    horizontal,
                    plain,
                    starts,
                    max_ends,
                    ranked_pos,
                    ranked_neg,
                };
            }
        }
        HitColumn::Walked {
            ranked_pos,
            ranked_neg,
        }
    }

    fn try_build_hit_column_axis(
        &self,
        parent: Key,
        horizontal: bool,
    ) -> Option<(Vec<Key>, Vec<f32>, Vec<f32>)> {
        let children = &self.nodes[parent as usize].children;
        let mut plain = Vec::with_capacity(children.len());
        let mut starts = Vec::with_capacity(children.len());
        let mut max_ends = Vec::with_capacity(children.len());
        let mut prev_start = f32::NEG_INFINITY;
        let mut prev_max_end = f32::NEG_INFINITY;
        let mut budget = children.len().saturating_mul(8).min(100_000);

        for &child in children {
            let c = &self.nodes[child as usize];
            if c.inline || c.is_overlay() || c.stack_rank() != (0, false) {
                continue;
            }
            let Some((s, e)) = self.hit_bounds_1d(child, horizontal, &mut budget)? else {
                continue;
            };
            if s < prev_start {
                return None;
            }
            prev_start = s;
            prev_max_end = prev_max_end.max(e);
            plain.push(child);
            starts.push(s);
            max_ends.push(prev_max_end);
        }
        Some((plain, starts, max_ends))
    }

    /// Exact 1D hit bounding interval `[start, end]` of `key` (and its
    /// unclipped hittable descendants) in its parent's coordinates along
    /// `horizontal`. Returns `None` to abort indexing (budget exceeded or
    /// non-clipping scroll container), `Some(None)` if `key` can never be hit.
    fn hit_bounds_1d(
        &self,
        key: Key,
        horizontal: bool,
        budget: &mut usize,
    ) -> Option<Option<(f32, f32)>> {
        let c = &self.nodes[key as usize];
        if c.layout.is_none() || !valid(&c.frame) {
            return Some(None);
        }
        let (orig, size) = if horizontal {
            (c.frame.origin.x.0, c.frame.size.width.0)
        } else {
            (c.frame.origin.y.0, c.frame.size.height.0)
        };
        if !orig.is_finite() || !size.is_finite() {
            return None;
        }
        let has_area = c.frame.size.width.0 > 0.0 && c.frame.size.height.0 > 0.0;
        let mut bounds = has_area.then_some((orig, orig + size));
        if c.clips_hits() || c.children.is_empty() {
            return Some(bounds);
        }
        if c.scroll.is_some() {
            return None;
        }
        for &gc in &c.children {
            let g = &self.nodes[gc as usize];
            if g.inline || g.is_overlay() {
                continue;
            }
            if *budget == 0 {
                return None;
            }
            *budget -= 1;
            if let Some((gs, ge)) = self.hit_bounds_1d(gc, horizontal, budget)? {
                let (ts, te) = (orig + gs, orig + ge);
                bounds = Some(match bounds {
                    Some((s, e)) => (s.min(ts), e.max(te)),
                    None => (ts, te),
                });
            }
        }
        Some(bounds)
    }

    /// The views a pointer at `p` (`key`'s coordinates) is over in `key`,
    /// innermost first, each with the point in it, as a platform picks
    /// them: the innermost, topmost view hit and the views around it.
    fn hover_path_in(
        &self,
        key: Key,
        p: Point<Points>,
        around: Around,
        path: &mut Vec<(Key, Point<Points>)>,
    ) -> bool {
        let Some(hit) = self.pointer_hit(key, p, around) else {
            return false;
        };
        let inner = hit.children.is_some_and(|around| {
            self.find_hit_child(key, hit.node, hit.inner, |child| {
                let origin = self.nodes[child as usize].frame.origin;
                let at = point(hit.inner.x - origin.x, hit.inner.y - origin.y);
                self.hover_path_in(child, at, around, path).then_some(())
            })
            .is_some()
        });
        if inner || hit.own {
            path.push((key, p));
        }
        inner || hit.own
    }

    /// Passes the pointers components passed on into their elements
    /// ([`crate::element::ElementRef::hover_at`]) with the last layout:
    /// the views that track hovers or hear the mouse under each are
    /// hovered, those it left hear so from the inside out, then those it
    /// came over from the outside in, then `onMouseMove` of the hovered
    /// ones, inside out.
    pub(super) fn pass_hovers(&mut self) {
        use crate::{EventKind, element::JsEvent};
        for (id, mouse, answer) in std::mem::take(&mut self.components.hovers) {
            let mut path = Vec::new();
            if let Some(mouse) = mouse
                && let Ok(key) = self.key(id)
                && let Some(at) = self.pointer_in_view(key, mouse.page_position)
            {
                self.hover_path_in(key, at, Around::Top, &mut path);
            }
            // The cursor the innermost view under the pointer sets, as a
            // platform picks it (#4971); an input's own is the text cursor.
            let cursor = path
                .iter()
                .map(|&(k, _)| {
                    let node = &self.nodes[k as usize];
                    match node.view_style.cursor {
                        crate::Cursor::Auto if node.kind == Kind::Input => crate::Cursor::Text,
                        cursor => cursor,
                    }
                })
                .find(|&c| c != crate::Cursor::Auto)
                .unwrap_or(crate::Cursor::Auto);
            answer.borrow_mut().deliver(cursor);
            let hovered: Vec<(Key, Point<Points>)> = path
                .into_iter()
                .filter(|&(k, _)| {
                    let n = &self.nodes[k as usize];
                    crate::input::hoverable(n.tracked, n.mounted_events())
                })
                .collect();
            let ids: Vec<NodeId> = hovered
                .iter()
                .map(|&(k, _)| self.nodes[k as usize].id)
                .collect();
            let old = match ids.is_empty() {
                true => self.passed_hovers.remove(&id),
                false => self.passed_hovers.insert(id, ids.clone()),
            }
            .unwrap_or_default();
            let event = |position: Point<Points>| {
                EventPayload::Mouse(crate::MouseEvent {
                    position,
                    ..mouse.unwrap_or_default()
                })
            };
            let (left, entered) = crate::input::hover_changes(&old, &ids);
            let (left, entered): (Vec<NodeId>, Vec<NodeId>) =
                (left.copied().collect(), entered.copied().collect());
            for node in left {
                let Ok(key) = self.key(node) else { continue };
                if !self.pass_state(key, state::HOVERED, false) {
                    continue;
                }
                if self.nodes[key as usize]
                    .mounted_events()
                    .contains(EventKind::MouseLeave)
                {
                    let position = mouse
                        .and_then(|m| self.pointer_in_view(key, m.page_position))
                        .unwrap_or_default();
                    self.events
                        .push(JsEvent::Event(node, EventKind::MouseLeave, event(position)));
                }
            }
            for node in entered {
                let Some(&(key, position)) = hovered
                    .iter()
                    .find(|&&(k, _)| self.nodes[k as usize].id == node)
                else {
                    continue;
                };
                self.pass_state(key, state::HOVERED, true);
                if self.nodes[key as usize]
                    .mounted_events()
                    .contains(EventKind::MouseEnter)
                {
                    self.events
                        .push(JsEvent::Event(node, EventKind::MouseEnter, event(position)));
                }
            }
            for &(key, position) in &hovered {
                let node = &self.nodes[key as usize];
                if node.mounted_events().contains(EventKind::MouseMove) {
                    self.events.push(JsEvent::Event(
                        node.id,
                        EventKind::MouseMove,
                        event(position),
                    ));
                }
            }
        }
    }

    /// Shows the pointers down that components passed on into their
    /// elements ([`crate::element::ElementRef::press_down_at`]) with the
    /// last layout: as on a platform, every view under the pointer that
    /// reads `active:` is pressed, while the pointer is over it.
    pub(super) fn pass_presses_down(&mut self) {
        for (id, page) in std::mem::take(&mut self.components.presses_down) {
            let Some(page) = page else {
                for node in self.passed_presses.remove(&id).unwrap_or_default() {
                    if let Ok(key) = self.key(node) {
                        self.pass_state(key, state::PRESSED, false);
                    }
                }
                continue;
            };
            let mut path = Vec::new();
            if let Ok(key) = self.key(id)
                && let Some(at) = self.pointer_in_view(key, page)
            {
                self.hover_path_in(key, at, Around::Top, &mut path);
            }
            let under: Vec<NodeId> = path
                .into_iter()
                .map(|(k, _)| &self.nodes[k as usize])
                .filter(|n| n.tracked & state::PRESSED != 0)
                .map(|n| n.id)
                .collect();
            let down = self
                .passed_presses
                .entry(id)
                .or_insert_with(|| under.clone())
                .clone();
            for node in down {
                if let Ok(key) = self.key(node) {
                    self.pass_state(key, state::PRESSED, under.contains(&node));
                }
            }
        }
    }

    /// Sets or clears `bit` (`HOVERED` or `PRESSED`) of the states passed on
    /// to `key`; whether it changed.
    fn pass_state(&mut self, key: Key, bit: u16, on: bool) -> bool {
        let node = &mut self.nodes[key as usize];
        let passed = u16::from(node.passed);
        let next = if on { passed | bit } else { passed & !bit } as u8;
        if next == node.passed {
            return false;
        }
        node.passed = next;
        self.states_changed(key);
        true
    }

    /// The text of node `id` and the nodes inside it, in tree order
    /// ([`crate::element::ElementRef::text_content`]): what `display:
    /// none` hides is left out, as is the hint a cut text shows itself in;
    /// empty when it is not in the tree.
    pub(super) fn text_content(&self, id: NodeId) -> String {
        let mut text = String::new();
        let Ok(key) = self.key(id) else {
            return text;
        };
        let mut stack = vec![key];
        while let Some(k) = stack.pop() {
            let node = &self.nodes[k as usize];
            if node.layout.is_some_and(|l| self.layout.displays_none(l))
                || self.is_cut_text_overlay(node.id)
            {
                continue;
            }
            if node.kind == Kind::RawText {
                text.push_str(&node.text);
            }
            if let Some(run) = self.folded_text(k) {
                text.push_str(run);
            }
            stack.extend(node.children.iter().rev().copied());
        }
        text
    }

    /// The content offset `scroll` shows with this commit: the platform's
    /// last report, plus the instant scrolls the core sent or queued which
    /// that report does not count yet. An animated scroll not applied yet
    /// has not moved the content; its movement is what the platform
    /// reports while it runs. The cross axis is the reported one. Uses
    /// `node.list` when `node` is a list (plain scroll views have `None`).
    pub(super) fn content_offset(
        &self,
        node: &super::Node,
        scroll: &super::ScrollState,
    ) -> (f32, f32) {
        let list = node.list.as_deref();
        // Nothing sent or queued is unreported, or the offset has it
        // already: what shows is the offset. A list keeps the scrolls it
        // issued in its own `pending`.
        if list.is_none_or(ListState::settled)
            && scroll.pending.is_empty()
            && (scroll.asked.as_ref()).is_none_or(|asked| asked.is_ahead(scroll.ahead))
        {
            return scroll.offset;
        }
        let reported = if scroll.horizontal {
            scroll.offset.0
        } else {
            scroll.offset.1 - scroll.ahead
        };
        let shown = match list.filter(|list| !list.parent) {
            Some(list) => list.shown_offset(reported),
            None => super::list::replay_shown(reported, &scroll.pending),
        };
        let shown = scroll.asked.as_ref().map_or(shown, |asked| {
            asked.shown(shown, super::parent_viewport::scroll_bounds(node))
        });
        if scroll.horizontal {
            (shown, scroll.offset.1)
        } else {
            (scroll.offset.0, shown)
        }
    }

    /// Whether view `key` is a root view of its own, so positions in it do
    /// not add its ancestors': modals, input accessories and the header
    /// items a native header places. A screen's drawn `header` slot (no
    /// native header, as on desktop) is a view in its screen.
    pub(super) fn own_root_view(&self, key: Key) -> bool {
        self.is_own_root_view(&self.nodes[key as usize])
    }

    /// [`Self::own_root_view`] of node `n`.
    fn is_own_root_view(&self, n: &Node) -> bool {
        match n.kind {
            Kind::Modal | Kind::InputAccessory => true,
            Kind::HeaderItem => {
                self.native_header()
                    || !n
                        .root
                        .as_ref()
                        .is_some_and(|r| r.slot == HeaderSlot::Header)
            }
            _ => false,
        }
    }

    /// The root view view `key`'s page position is in: a root view of its
    /// own (a modal, a view UIKit places), an overlay's host (a window's
    /// content, else the surface), or the surface.
    pub(super) fn root_view_of(&self, key: Key) -> Key {
        let mut k = key;
        while k != NO_KEY {
            if self.own_root_view(k) {
                break;
            }
            let n = &self.nodes[k as usize];
            if n.is_overlay() {
                return self
                    .overlay(k)
                    .and_then(|o| o.host)
                    .and_then(|host| self.key(host).ok())
                    .unwrap_or(self.root);
            }
            if n.parent == NO_KEY {
                break;
            }
            k = n.parent;
        }
        k
    }

    /// Where view `id` is, from the last layout; `None` when it is not in
    /// the tree or was never laid out.
    ///
    /// O(1) once its ancestors' origins are remembered for the nodes' epoch
    /// ([`Nodes`]); the first measurement after a change walks up to the
    /// first ancestor still remembered.
    pub fn measure(&self, id: NodeId) -> Option<Measurement> {
        self.measure_in_root(id).map(|(m, _)| m)
    }

    /// The box view `id` takes up in its root view: from where
    /// [`Self::measure`] places it, as large as the zoom of the scroll
    /// views around it shows it (`Measurement::frame` keeps the size it is
    /// laid out at). What is placed against the view goes by this.
    pub(super) fn shown_bounds(&self, id: NodeId) -> Option<Bounds<Points>> {
        self.shown(self.key(id).ok()?).map(|(bounds, _)| bounds)
    }

    /// Calls `f` with `key` and the views around it up to its root view, and
    /// the [`Pin`] of one a scroll view may hold in place: views styled
    /// sticky, and list rows with a sticky range.
    pub(super) fn anchor_path(&self, mut key: Key, mut f: impl FnMut(Key, Option<Pin>)) {
        loop {
            let node = &self.nodes[key as usize];
            let last = node.parent == NO_KEY || node.is_overlay() || self.own_root_view(key);
            let row = node.kind == Kind::Cell;
            let sticky = || (node.rare.as_ref()).is_some_and(|rare| rare.sticky.is_some());
            let pin = if !last && (row || sticky()) {
                let view = (self.pin_range(key))
                    .and_then(|(view, ..)| self.key(view.id).ok())
                    .unwrap_or(NO_KEY);
                let cell = node.id;
                (!row || view != NO_KEY).then_some(Pin { key, cell, view })
            } else {
                None
            };
            f(key, pin);
            if last {
                return;
            }
            key = node.parent;
        }
    }

    /// Something about `key` changed that says what is around an anchor in it
    /// or may hold it: its parent, its kind, whether it is styled sticky.
    /// Overlays look again if it is on the way up from one of their anchors,
    /// and nothing is kept once none is shown.
    pub(super) fn anchor_path_changed(&mut self, key: Key) {
        let paths = self.anchor_paths.get_mut();
        if !paths.is_empty()
            && (self.overlay_state.shown_overlays.is_empty() || paths.contains(key))
        {
            self.forget_anchor_paths();
        }
    }

    /// Overlays look for what may hold their anchors in place again.
    pub(super) fn forget_anchor_paths(&mut self) {
        self.anchor_paths_epoch += 1;
        self.anchor_paths.get_mut().clear();
    }

    /// How far the scroll views around them hold the rows and views `may_stick`,
    /// innermost first, from where they are laid out, in their root view;
    /// `None` when there are none. A shift [`Self::pin_shift`] does not know is
    /// left out.
    #[inline]
    pub(super) fn pinned_shift(&self, may_stick: &[Pin]) -> Option<Point<Points>> {
        if may_stick.is_empty() {
            return None;
        }
        let mut shift = Point::<Points>::default();
        for pin in may_stick {
            if let Some(view) = self.nodes.get(pin.view as usize)
                && let Some(scroll) = view.scroll.as_deref()
                && let Some(range) = scroll.page_sticky.iter().find(|r| r.cell == pin.cell)
                && let Some((x, y)) = self.range_shift(view, scroll, range)
                && (x, y) != (0.0, 0.0)
            {
                let scale = self.page_origin(pin.key).scale;
                shift.x += Points(x * scale);
                shift.y += Points(y * scale);
            }
        }
        Some(shift)
    }

    /// A drag also measures boxes outside the page cache. A frame change
    /// there advances the cull epoch but can leave the page epoch alone. Both
    /// only go up, so their sum changes with either; it is never 0.
    pub(super) fn drag_geometry_epoch(&self) -> u64 {
        self.nodes.epoch + self.cull_epoch
    }

    /// The box the pointer hits and the scale to get back to local points.
    /// Unlike a measurement, this follows translations and sticky pinning.
    /// `last` is handed from one to the next while nothing changes.
    #[inline(always)]
    pub(super) fn drag_bounds(
        &self,
        key: Key,
        node: &Node,
        last: &mut Mover,
    ) -> Option<(Bounds<Points>, f32)> {
        let (mut bounds, scale, place) = self.shown_in(key, node)?;
        if !place.still() {
            if last.place.0 != place.0 {
                last.place = place;
                last.shift = if place.only_mover() == Some(key) && self.pinning_scrolls == 0 {
                    self.transform_shift(node, scale)
                } else {
                    self.box_shift(place, node.parent, scale)
                };
            }
            bounds.origin.x.0 += last.shift.0;
            bounds.origin.y.0 += last.shift.1;
        }
        Some((bounds, scale))
    }

    /// The scale view `key` shows at in its root view.
    pub(super) fn shown_scale(&self, key: Key) -> f32 {
        self.page_origin(key).scale
    }

    /// The [`Self::drawn_shift`] of a view with `place` in `parent`, shown at
    /// `scale`, none where the core does not know it.
    #[inline(never)]
    fn box_shift(&self, place: Place, parent: Key, scale: f32) -> (f32, f32) {
        // Most often it is in one view with a transform.
        if self.pinning_scrolls == 0
            && let Some(mover) = place.only_mover()
        {
            let node = &self.nodes[mover as usize];
            let scale = if mover == parent && node.scroll.is_none() {
                scale
            } else {
                // Remembered with that of what is in it.
                self.nodes.pages.borrow()[mover as usize].scale
            };
            return self.transform_shift(node, scale);
        }
        self.place_shift_or_none(place)
    }

    #[inline(never)]
    fn place_shift_or_none(&self, place: Place) -> (f32, f32) {
        self.place_shift(place).unwrap_or_default()
    }

    /// How far its transform alone moves `node`, shown at `scale`; none when
    /// it does more than that.
    #[inline]
    fn transform_shift(&self, node: &Node, scale: f32) -> (f32, f32) {
        use crate::transform::TransformKind as T;
        // Most have one entry, which needs no sum.
        if let Some(style) = node.view_style.0.as_ref()
            && let [op] = style.transform.ops()
            && (node.rare.as_ref()).is_none_or(|rare| rare.animated.is_empty())
        {
            return match op.kind {
                T::TranslateX => (op.value * scale, 0.0),
                T::TranslateY => (0.0, op.value * scale),
                T::TranslateXFraction => (op.value * node.frame.size.width.0 * scale, 0.0),
                T::TranslateYFraction => (0.0, op.value * node.frame.size.height.0 * scale),
                _ => (0.0, 0.0),
            };
        }
        self.transform_sum(node, scale)
    }

    /// [`Self::transform_shift`] of any transform.
    #[inline(never)]
    fn transform_sum(&self, node: &Node, scale: f32) -> (f32, f32) {
        let (x, y) = self.translation_of(node).unwrap_or_default();
        (x * scale, y * scale)
    }

    /// [`Self::shown_bounds`] of node `key`, with the scale it shows at.
    pub(super) fn shown(&self, key: Key) -> Option<(Bounds<Points>, f32)> {
        let (bounds, scale, _) = self.shown_in(key, &self.nodes[key as usize])?;
        Some((bounds, scale))
    }

    #[inline(always)]
    fn shown_in(&self, key: Key, node: &Node) -> Option<(Bounds<Points>, f32, Place)> {
        if !has_frame(node) {
            return None;
        }
        let origin = self.page_origin(key);
        // Detached (not in the tree): no position.
        if !origin.place.in_tree() {
            return None;
        }
        let scale = origin.scale;
        let size = node.frame.size;
        Some((
            Bounds {
                origin: point(Points(origin.offset.0), Points(origin.offset.1)),
                size: Size {
                    width: size.width * scale,
                    height: size.height * scale,
                },
            },
            scale,
            origin.place,
        ))
    }

    /// [`Self::measure`], with the size of the root view its page position
    /// is in (a window's content, a modal, the surface), from the same
    /// layout: what a view placed by where it is in its window compares
    /// its place with.
    pub(super) fn measure_in_root(&self, id: NodeId) -> Option<(Measurement, Size<Points>)> {
        let key = self.key(id).ok()?;
        let node = &self.nodes[key as usize];
        if !has_frame(node) {
            return None;
        }
        let origin = self.page_origin(key);
        // Detached (not in the tree): no position.
        if !origin.place.in_tree() {
            return None;
        }
        let k = self.root_view_of(key);
        // The surface's root is the viewport; a modal's (a window's
        // content) is as large as its layout made it.
        let root = if k == self.root {
            self.viewport
        } else {
            self.nodes[k as usize]
                .layout
                .map_or(Size::default(), |layout| {
                    let s = self.rounded_layout(layout).size;
                    Size::new(Points(s.width), Points(s.height))
                })
        };
        Some((
            Measurement {
                frame: node.frame,
                page: point(Points(origin.offset.0), Points(origin.offset.1)),
            },
            root,
        ))
    }

    /// `key`'s [`PageOrigin`] for the nodes' current epoch.
    #[inline]
    fn page_origin(&self, key: Key) -> PageOrigin {
        if let Some(page) = self.nodes.pages.borrow().get(key as usize)
            && page.epoch == self.nodes.epoch
        {
            return page.read();
        }
        self.find_page_origin(key);
        self.nodes.pages.borrow()[key as usize].read()
    }

    /// Remembers the [`Self::page_origin`] of a node it is not remembered for.
    #[inline(never)]
    fn find_page_origin(&self, key: Key) {
        let pages = &mut *self.nodes.pages.borrow_mut();
        let node = &self.nodes[key as usize];
        if pages.len() <= key as usize {
            self.nodes.grow_pages(pages, key as usize + 1);
        }
        // Most often its parent's is, as that of the views beside it.
        if let Some(page) = pages.get(node.parent as usize)
            && page.epoch == self.nodes.epoch
        {
            let up = Some((&self.nodes[node.parent as usize], page.read()));
            let page = self.page_origin_in(key, node, up);
            pages[key as usize].write(page, self.nodes.epoch);
        } else {
            self.walk_page_origin(key, node, pages);
        }
    }

    /// Works the origin of `key` (`node`) out, with those of the ancestors not
    /// remembered yet, from the outermost down.
    #[inline(never)]
    fn walk_page_origin(&self, key: Key, node: &Node, pages: &mut Vec<PageOrigin>) {
        let epoch = self.nodes.epoch;
        // The nodes on the way up, each the parent of the one before. A
        // longer way ends at one worked out first.
        let mut way = [node; 8];
        let mut last = 0;
        let mut up = loop {
            let k = way[last].parent;
            if k == NO_KEY {
                break None;
            }
            let node = &self.nodes[k as usize];
            match pages.get(k as usize) {
                Some(page) if page.epoch == epoch => break Some((node, page.read())),
                Some(_) => {}
                None => self.nodes.grow_pages(pages, k as usize + 1),
            }
            if last + 1 == way.len() {
                self.walk_page_origin(k, node, pages);
                break Some((node, pages[k as usize].read()));
            }
            last += 1;
            way[last] = node;
        };
        for i in (0..=last).rev() {
            let node = way[i];
            let k = if i == 0 { key } else { way[i - 1].parent };
            let page = self.page_origin_in(k, node, up);
            pages[k as usize].write(page, epoch);
            up = Some((node, page));
        }
    }

    /// The [`PageOrigin`] of `key`, node `n`, from its parent and that one's
    /// (`up`, `None` without a parent). The step [`Self::measure`] takes up
    /// from `key`: a root view of its own (a modal, a view UIKit places)
    /// starts the page; otherwise its frame origin is added (spans and raw
    /// text have no view; text attachments are placed in their text block),
    /// an overlay is placed in its root view, and content in a scroll view is
    /// where it shows with this batch ([`Self::content_offset`]).
    #[inline(always)]
    fn page_origin_in(&self, key: Key, n: &Node, up: Option<(&Node, PageOrigin)>) -> PageOrigin {
        // Most are plain views in another.
        let may_start = n.fixed_view
            || matches!(
                n.kind,
                Kind::Modal | Kind::InputAccessory | Kind::HeaderItem | Kind::Overlay
            );
        if (may_start || up.is_none())
            && let Some(start) = self.page_start(key, n, up.map(|(_, up)| up.place))
        {
            return start;
        }
        let Some((parent, up)) = up else {
            return PageOrigin::default();
        };
        let (ox, oy) = own_origin(n);
        let place = if self.may_move(n) {
            up.place.moved_by(key)
        } else {
            up.place
        };
        let Some(scroll) = parent.scroll.as_deref() else {
            return PageOrigin {
                epoch: 0,
                scale: up.scale,
                offset: (up.scale * ox + up.offset.0, up.scale * oy + up.offset.1),
                place,
            };
        };
        let (zoom, (sx, sy)) = (scroll.zoom, self.content_offset(parent, scroll));
        PageOrigin {
            epoch: 0,
            scale: up.scale * zoom,
            offset: (
                up.scale * (ox * zoom - sx) + up.offset.0,
                up.scale * (oy * zoom - sy) + up.offset.1,
            ),
            place: if mirrored_list(parent) {
                place.in_mirrored_row()
            } else {
                place
            },
        }
    }

    /// The [`PageOrigin`] of a node that starts its page: a root view of its
    /// own, an overlay, one without a parent (whose [`Place`] is `up`).
    /// `None` for any other.
    #[inline(never)]
    fn page_start(&self, key: Key, n: &Node, up: Option<Place>) -> Option<PageOrigin> {
        let offset = if self.is_own_root_view(n) {
            (0.0, 0.0)
        } else if up.is_none() || n.is_overlay() {
            own_origin(n)
        } else {
            return None;
        };
        let in_tree = key == self.root || up.is_some_and(Place::in_tree);
        let place = Place(in_tree as u32);
        Some(PageOrigin {
            epoch: 0,
            scale: 1.0,
            offset,
            place: if self.may_move(n) {
                place.moved_by(key)
            } else {
                place
            },
        })
    }

    /// Inline attachments get their positions from their text's final layout.
    /// A reveal must make a culled text first, as other commands make their view,
    /// so its attachment can be measured before reveal expands into scrolls.
    pub(super) fn prepare_reveals(&mut self) {
        for index in 0..self.commands.len() {
            let (id, command) = &self.commands[index];
            if !matches!(command, Command::Reveal(_)) {
                continue;
            }
            let Ok(mut key) = self.key(*id) else {
                continue;
            };
            while key != NO_KEY {
                if let Some(block) = self.attachment_block(key) {
                    if !self.nodes[block as usize].created {
                        self.uncull(block);
                    }
                    break;
                }
                key = self.nodes[key as usize].parent;
            }
        }
    }

    /// The `ScrollTo` commands that bring view `id` into view, as
    /// `options` places it: one for each scroll view around it that has to
    /// move, innermost first, each from where the ones inside it end up.
    /// Lists and the root view's own scrolling are left alone. None when
    /// the view is not laid out. A scroll view in `projected` (the offsets
    /// earlier commands of the commit scroll it to, the last one last) is
    /// taken to be there.
    pub(super) fn reveal_scrolls(
        &self,
        id: NodeId,
        options: RevealOptions,
        projected: &[(NodeId, (f32, f32))],
    ) -> Vec<(NodeId, Command)> {
        let mut scrolls = Vec::new();
        if self.measure(id).is_none() {
            log::warn!("reveal: view {id} is not laid out");
            return scrolls;
        }
        let Ok(mut k) = self.key(id) else {
            return scrolls;
        };
        let size = self.nodes[k as usize].frame.size;
        let (mut x, mut y) = (0.0f32, 0.0f32);
        let (mut width, mut height) = (size.width.0, size.height.0);
        while k != NO_KEY {
            let n = &self.nodes[k as usize];
            if self.own_root_view(k) {
                break;
            }
            if n.layout.is_some() && valid(&n.frame) {
                x += n.frame.origin.x.0;
                y += n.frame.origin.y.0;
            }
            if n.is_overlay() || n.parent == NO_KEY {
                break;
            }
            let parent = &self.nodes[n.parent as usize];
            if let Some(scroll) = parent.scroll.as_deref() {
                (x, y) = (x * scroll.zoom, y * scroll.zoom);
                (width, height) = (width * scroll.zoom, height * scroll.zoom);
                let mut offset = scroll.offset;
                // A culled scroll view is made for its command.
                if parent.kind == Kind::Scroll && valid(&parent.frame) {
                    let viewport = parent.frame.size;
                    let inset = scroll.behavior.content_inset;
                    // The range the platforms scroll over: the zoomed content and its insets.
                    let content = (
                        scroll.content.map(|c| c.width),
                        scroll.content.map(|c| c.height),
                    );
                    let x_range = scroll_axis_range(
                        content.0,
                        viewport.width,
                        inset.left,
                        inset.right,
                        scroll.zoom,
                    );
                    let y_range = scroll_axis_range(
                        content.1,
                        viewport.height,
                        inset.top,
                        inset.bottom,
                        scroll.zoom,
                    );
                    let issued = projected
                        .iter()
                        .rfind(|(s, _)| *s == parent.id)
                        .map(|&(_, to)| to)
                        .or(scroll.target.map(|(_, to)| to));
                    if let Some((px, py)) = issued {
                        offset = (
                            px.clamp(x_range.0, x_range.1),
                            py.clamp(y_range.0, y_range.1),
                        );
                    }
                    // Unclamped when it stays: UIKit adds insets the core does not know.
                    let settle = |to: f32, at: f32, (least, most): (f32, f32)| {
                        if to == at { at } else { to.clamp(least, most) }
                    };
                    // The browser host keeps no room for the insets.
                    let clear = match self.components.environment.os {
                        Os::Web => Default::default(),
                        _ => inset,
                    };
                    let to = if scroll.horizontal {
                        let (at, align) = (offset.0, options.horizontal);
                        let clear = (clear.left, clear.right);
                        let to = aligned(x, width, viewport.width.0, at, align, clear);
                        (settle(to, at, x_range), offset.1)
                    } else {
                        let (at, align) = (offset.1, options.vertical);
                        let clear = (clear.top, clear.bottom);
                        let to = aligned(y, height, viewport.height.0, at, align, clear);
                        (offset.0, settle(to, at, y_range))
                    };
                    if to != offset {
                        scrolls.push((
                            parent.id,
                            Command::ScrollTo {
                                x: Points(to.0),
                                y: Points(to.1),
                                animated: options.animated,
                            },
                        ));
                        offset = to;
                    }
                }
                (x, y) = (x - offset.0, y - offset.1);
            }
            k = n.parent;
        }
        scrolls
    }

    /// The offset `command` scrolls scroll view `id` to, when it does.
    pub(super) fn scrolled_to(&self, id: NodeId, command: &Command) -> Option<(f32, f32)> {
        let node = &self.nodes[self.key(id).ok()? as usize];
        if node.kind != Kind::Scroll {
            return None;
        }
        let scroll = node.scroll.as_ref()?;
        match *command {
            Command::ScrollTo { x, y, .. } => Some(scroll_to_offset(scroll, (x.0, y.0))),
            Command::ScrollToEnd { .. } => scroll_end_offset(node),
            _ => None,
        }
    }

    /// Completes an input's `onCaretMove` payload from its platform: adds
    /// `pageBounds`, its `bounds` (in the input) moved by where the input is
    /// in its root view. The platforms know the caret in their text views,
    /// the core where the input is (`ref.measure()`'s `pagePosition`, with
    /// the scroll views around it).
    pub fn locate_caret(&self, id: NodeId, payload: &mut EventPayload) {
        if matches!(payload, EventPayload::None) {
            *payload = EventPayload::Map(Vec::new());
        }
        let EventPayload::Map(fields) = payload else {
            return;
        };
        if fields.iter().any(|(k, _)| *k == "pageBounds") {
            return;
        }
        // A platform that could not place the caret reports an empty one.
        let caret = match fields.iter().find(|(k, _)| *k == "bounds") {
            Some(&(_, PayloadValue::Bounds(caret))) => caret,
            _ => {
                fields.retain(|(k, _)| *k != "bounds");
                fields.push(("bounds", PayloadValue::Bounds(Bounds::default())));
                Bounds::default()
            }
        };
        fields.push((
            "pageBounds",
            PayloadValue::Bounds(self.page_bounds(id, caret)),
        ));
    }

    /// Completes a selectable view's `onSelectionChange` payload from its
    /// platform: adds `pageBounds`, its `bounds` (the selected text in the
    /// view) moved by where the view is in its root view, as
    /// [`Self::locate_caret`] does for a caret. A payload without `bounds`
    /// (nothing selected, an input's selection) stays as it is.
    pub fn locate_selection(&self, id: NodeId, payload: &mut EventPayload) {
        let EventPayload::Map(fields) = payload else {
            return;
        };
        if fields.iter().any(|(k, _)| *k == "pageBounds") {
            return;
        }
        if let Some(&(_, PayloadValue::Bounds(selected))) =
            fields.iter().find(|(k, _)| *k == "bounds")
        {
            fields.push((
                "pageBounds",
                PayloadValue::Bounds(self.page_bounds(id, selected)),
            ));
        }
    }

    /// `bounds` in view `id` moved by where the view is in its root view.
    fn page_bounds(&self, id: NodeId, bounds: Bounds<Points>) -> Bounds<Points> {
        let page = self.measure(id).map_or(Point::default(), |m| m.page);
        Bounds {
            origin: point(page.x + bounds.origin.x, page.y + bounds.origin.y),
            size: bounds.size,
        }
    }

    /// Whether `key` hangs from the main tree's root or a root view that
    /// does.
    pub(super) fn in_tree(&self, mut key: Key) -> bool {
        while key != NO_KEY {
            if key == self.root {
                return true;
            }
            key = self.nodes[key as usize].parent;
        }
        false
    }

    /// Answers `ref.measure()` call `call` on `id` (null when it is not
    /// laid out).
    pub(super) fn answer_measure(&mut self, id: NodeId, call: u32) {
        let value = self
            .measure(id)
            .map_or(JsonValue::Null, Measurement::to_json);
        self.settle(call, Ok(Box::new(value)));
    }

    /// Where list `id`'s viewport starts among its rows, from the last
    /// layout; `None` when it is no list in the tree, is not laid out or
    /// has no items.
    pub fn list_scroll_position(&self, id: NodeId) -> Option<ListScrollPosition> {
        let key = self.key(id).ok()?;
        let node = &self.nodes[key as usize];
        if !node.created || (key != self.root && !self.in_tree(key)) {
            return None;
        }
        let (index, offset) = node.list.as_ref()?.scroll_position()?;
        Some(ListScrollPosition {
            index,
            offset: Points(offset),
        })
    }

    /// Answers JS's `ref.measureScrollPosition()` call `call`.
    pub(super) fn answer_scroll_position(&mut self, id: NodeId, call: u32) {
        let value = self
            .list_scroll_position(id)
            .map_or(JsonValue::Null, ListScrollPosition::to_json);
        self.settle(call, Ok(Box::new(value)));
    }

    /// What the transform of `node` moves it by. `None` when that is not a
    /// known translation.
    #[inline]
    fn moved_by(&self, node: &Node) -> Option<Point<Points>> {
        let (dx, dy) = self.translation_of(node)?;
        (dx + dy)
            .is_finite()
            .then_some(point(Points(dx), Points(dy)))
    }

    /// [`Covered::take`] of a `child` with a transform: where it is laid out,
    /// where the transform shows it, and what is between. Few views have one,
    /// so the loop over a view's children keeps its registers.
    #[cold]
    #[inline(never)]
    fn take_moved(&self, mut area: Covered, child: &Node) -> Covered {
        let mut covered = Covered::NOTHING;
        covered.take(child, child.frame.origin);
        if let Some(by) = self.moved_by(child) {
            covered.left += by.x.0.min(0.0);
            covered.top += by.y.0.min(0.0);
            covered.right += by.x.0.max(0.0);
            covered.bottom += by.y.0.max(0.0);
        }
        area.union(&covered);
        area
    }

    /// Updates the area `key`'s descendants cover outside its bounds (its
    /// children's frames and areas are current), and mounts it when it
    /// changed; whether it did. The area takes in the descendants' hit
    /// slop, so a touch there reaches them through every view around, and
    /// where a translation shows them besides where they are laid out (a
    /// badge centered on a corner).
    /// Clipping views have none: what is outside is not drawn, and takes
    /// no touches.
    pub(super) fn update_overflow(&mut self, key: Key) -> bool {
        let node = &self.nodes[key as usize];
        if !node.created || key == self.root {
            return false;
        }
        let extent = if node.clips_hits() || !valid(&node.frame) || node.children.is_empty() {
            None
        } else {
            let own = Covered::own(node);
            let mut area = own;
            for &child in &node.children {
                let c = &self.nodes[child as usize];
                if c.is_layout_root() || c.layout.is_none() || !c.created {
                    continue;
                }
                if c.has_transform() {
                    area = self.take_moved(area, c);
                } else {
                    area.take(c, c.frame.origin);
                }
            }
            area.exceeds(&own).then(|| area.bounds())
        };
        let node = &mut self.nodes[key as usize];
        if node.rare().overflow == extent {
            return false;
        }
        node.set_rare(extent, |r| &mut r.overflow);
        let id = node.id;
        self.mount.push(MountItem::Overflow { id, extent });
        true
    }

    /// A child was made, reclaimed or changed its hit slop. Avoid scanning
    /// a whole column for each scroll step when its rows fit inside it.
    pub(super) fn queue_parent_overflow(&mut self, key: Key) {
        let child = &self.nodes[key as usize];
        let parent = child.parent;
        if !child.created || parent == NO_KEY || parent == self.root || child.is_layout_root() {
            return;
        }
        let node = &self.nodes[parent as usize];
        if !node.created || node.clips_hits() {
            return;
        }
        // An existing area may need to shrink even if the child fits now.
        if node.rare().overflow.is_none() {
            let own = Covered::own(node);
            let mut area = own;
            if child.has_transform() {
                area = self.take_moved(area, child);
            } else {
                area.take(child, child.frame.origin);
            }
            if !area.exceeds(&own) {
                return;
            }
        }
        self.pending_overflow
            .push(Reverse((node.height, parent, node.id)));
    }

    /// `key` has another transform: whether it keeps its native view, and the
    /// areas around it, which take in where it shows now. They only grow
    /// here, with some room for the next steps, so a view that moves costs no
    /// look at the others around it: the next layout works them out anew.
    pub(super) fn transform_changed(&mut self, key: Key) {
        let node = &self.nodes[key as usize];
        let moved = self.moved_by(node);
        // Nothing else that makes a view keep its native one has changed.
        if moved.is_some() == node.reclaim_self {
            self.sync_reclaim_self(key);
        }
        let Some(by) = moved else { return };
        let mut child = &self.nodes[key as usize];
        // What is to be taken in, in the points of the view around `child`.
        let mut covered = Covered::NOTHING;
        covered.take(child, child.frame.origin + by);
        let mut room = true;
        while child.created && !child.is_layout_root() {
            let parent = child.parent;
            if parent == NO_KEY || parent == self.root {
                return;
            }
            let node = &self.nodes[parent as usize];
            let now = match node.rare.as_ref().and_then(|r| r.overflow) {
                Some(area) => Covered {
                    left: area.left().0,
                    top: area.top().0,
                    right: area.right().0,
                    bottom: area.bottom().0,
                },
                None => Covered::own(node),
            };
            if !covered.exceeds(&now) || !node.created || node.clips_hits() {
                return;
            }
            let mut area = now;
            area.union(&covered);
            if std::mem::take(&mut room) {
                area.make_room(&now, &Covered::own(node));
            }
            covered = area.shifted(node.frame.origin + self.moved_by(node).unwrap_or_default());
            let (id, extent) = (node.id, Some(area.bounds()));
            self.nodes[parent as usize].set_rare(extent, |r| &mut r.overflow);
            self.mount.push(MountItem::Overflow { id, extent });
            child = &self.nodes[parent as usize];
        }
    }

    /// Children before parents (each parent's height exceeds its children's).
    /// Siblings then ask for one scan, and only a changed extent travels up.
    pub(super) fn flush_overflow(&mut self) {
        while let Some(entry @ Reverse((_, key, id))) = self.pending_overflow.pop() {
            if self.pending_overflow.peek() == Some(&entry)
                || self.nodes.get(key as usize).is_none_or(|n| n.id != id)
            {
                continue;
            }
            if self.update_overflow(key) {
                self.queue_parent_overflow(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Around, Core};
    use crate::{
        EventKind, StyleValue,
        geometry::{point, px, size_pt},
        ops::{NodeId, Op, ROOT_ID, Tag},
        style::{Style, StylePatch},
        text::ApproxTextEngine,
    };

    fn style_op(id: NodeId, props: &[(&str, StyleValue<'_>)]) -> Op {
        let mut style = Box::<Style>::default();
        let mut patch = StylePatch::default();
        for &(k, v) in props {
            patch.set(&mut style, k, v).unwrap();
        }
        Op::SetStyle { id, style, patch }
    }

    /// Two 100 pt siblings over each other's corner in view 2, with
    /// `zIndex` 0 and their pressed handlers, inserted in `order` (each
    /// sticky or not): the one a press there lands on, and whether view 2
    /// ranks its children.
    fn pressed(order: [(NodeId, bool); 2]) -> (NodeId, bool) {
        let mut c = Core::new(ApproxTextEngine, size_pt(320.0, 480.0));
        let mut ops = vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            style_op(
                2,
                &[
                    ("width", StyleValue::Number(200.0)),
                    ("height", StyleValue::Number(200.0)),
                ],
            ),
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ];
        for (id, sticky) in order {
            let position = if sticky { "sticky" } else { "absolute" };
            ops.extend([
                Op::Create { id, tag: Tag::View },
                style_op(
                    id,
                    &[
                        ("position", StyleValue::Str(position)),
                        ("top", StyleValue::Number(0.0)),
                        ("left", StyleValue::Number(0.0)),
                        ("width", StyleValue::Number(100.0)),
                        ("height", StyleValue::Number(100.0)),
                    ],
                ),
                Op::Listen {
                    id,
                    event: EventKind::Press,
                    enabled: true,
                },
                Op::Insert {
                    parent: 2,
                    child: id,
                    before: None,
                },
            ]);
        }
        for op in ops {
            c.apply(op).unwrap();
        }
        let _ = c.commit();
        let ranked = c.nodes[c.key(2).unwrap() as usize].has_ranked_children();
        let at = point(px(10.0), px(10.0));
        let hit = c.press_target(2, at).expect("a pressed view").node();
        (hit, ranked)
    }

    /// [`Core::measure`]'s page position as the uncached walk up finds it.
    fn walked(c: &Core<ApproxTextEngine>, id: NodeId) -> Option<(f32, f32)> {
        use super::{NO_KEY, valid};
        let key = c.key(id).ok()?;
        let node = &c.nodes[key as usize];
        if !(node.created || node.culled) || node.layout.is_none() || !valid(&node.frame) {
            return None;
        }
        if key != c.root && !c.in_tree(key) {
            return None;
        }
        let (mut x, mut y, mut k) = (0.0f32, 0.0f32, key);
        while k != NO_KEY {
            let n = &c.nodes[k as usize];
            if c.own_root_view(k) {
                break;
            }
            if n.layout.is_some() && valid(&n.frame) {
                x += n.frame.origin.x.0;
                y += n.frame.origin.y.0;
            }
            if n.is_overlay() || n.parent == NO_KEY {
                break;
            }
            let parent = &c.nodes[n.parent as usize];
            if let Some(scroll) = parent.scroll.as_deref() {
                let (sx, sy) = c.content_offset(parent, scroll);
                x = x * scroll.zoom - sx;
                y = y * scroll.zoom - sy;
            }
            k = n.parent;
        }
        Some((x, y))
    }

    /// Forty views in each other, more than one way up holds, some of them
    /// moved, half in a zoomed scroll view: whichever is measured first.
    #[test]
    fn a_hit_box_deep_in_the_tree_follows_every_move_around_it() {
        use StyleValue::Str;
        let mut c = Core::new(ApproxTextEngine, size_pt(320.0, 480.0));
        const LAST: NodeId = 41;
        let moved = |id: NodeId| id.is_multiple_of(7);
        for id in 2..=LAST {
            let tag = if id == 20 { Tag::Scroll } else { Tag::View };
            c.apply(Op::Create { id, tag }).unwrap();
            let mut style = vec![("height", StyleValue::Number(300.0))];
            style.push(("marginLeft", StyleValue::Number(1.0)));
            if moved(id) {
                style.push(("transform", Str("translateX(3px)")));
            }
            if id == 12 {
                style.push(("transform", Str("translateX(2px) translateY(50%)")));
            }
            c.apply(style_op(id, &style)).unwrap();
            c.apply(Op::Insert {
                parent: if id == 2 { ROOT_ID } else { id - 1 },
                child: id,
                before: None,
            })
            .unwrap();
        }
        c.commit();
        c.set_zoom(20, 2.0);
        let boxes = |c: &Core<ApproxTextEngine>, known: bool| {
            let mut mover = super::Mover::default();
            for id in (2..=LAST).rev().chain(2..=LAST) {
                let key = c.key(id).unwrap();
                let (shown, scale) = c
                    .drag_bounds(key, &c.nodes[key as usize], &mut mover)
                    .unwrap();
                let (mut x, mut y) = walked(c, id).unwrap();
                if known || id < 12 {
                    for around in (2..=id).filter(|&id| moved(id)) {
                        x += if around > 20 { 6.0 } else { 3.0 };
                    }
                    if id >= 12 {
                        (x, y) = (x + 2.0, y + 150.0);
                    }
                }
                assert_eq!((shown.origin.x.0, shown.origin.y.0), (x, y), "{id}");
                assert_eq!(scale, if id > 20 { 2.0 } else { 1.0 }, "{id}");
            }
        };
        boxes(&c, true);
        c.nodes.invalidate_pages();
        for id in [30, 9, LAST] {
            c.measure(id).unwrap();
        }
        boxes(&c, true);
        // Where a scaled view is drawn is not known: what is in it is hit
        // where it is laid out.
        let style = [
            ("height", StyleValue::Number(300.0)),
            ("marginLeft", StyleValue::Number(1.0)),
            ("transform", Str("scale(1.5)")),
        ];
        c.apply(style_op(12, &style)).unwrap();
        c.commit();
        boxes(&c, false);
    }

    /// Views made and measured one by one do not move the pages each time.
    #[test]
    fn remembered_pages_grow_by_more_than_one() {
        let mut c = Core::new(ApproxTextEngine, size_pt(320.0, 480.0));
        let mut rooms = std::collections::HashSet::new();
        for id in 2..=1000 {
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(Op::Insert {
                parent: ROOT_ID,
                child: id,
                before: None,
            })
            .unwrap();
            let key = c.key(id).unwrap();
            c.nodes.reserve_pages([key].into_iter());
            c.page_origin(key);
            rooms.insert(c.nodes.pages.borrow().capacity());
        }
        assert!(rooms.len() < 50, "{rooms:?}");
    }

    /// Nor do a few views with high keys, made after many that were never
    /// measured and are gone.
    #[test]
    fn remembered_pages_grow_by_more_than_one_past_the_nodes() {
        let mut c = Core::new(ApproxTextEngine, size_pt(320.0, 480.0));
        let all = 2..=1000;
        for id in all.clone() {
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(Op::Insert {
                parent: ROOT_ID,
                child: id,
                before: None,
            })
            .unwrap();
        }
        let mut keys: Vec<(super::Key, NodeId)> = all.map(|id| (c.key(id).unwrap(), id)).collect();
        keys.sort_unstable();
        let (gone, left) = keys.split_at(900);
        for &(_, id) in gone {
            c.apply(Op::Remove {
                parent: ROOT_ID,
                child: id,
            })
            .unwrap();
            c.apply(Op::Release { id }).unwrap();
        }
        assert!(c.nodes.len() < 150);
        let mut rooms = std::collections::HashSet::new();
        for &(key, _) in left {
            c.page_origin(key);
            rooms.insert(c.nodes.pages.borrow().capacity());
        }
        assert!(rooms.len() < 4, "{rooms:?}");
    }

    #[test]
    fn remembered_pages_take_little_more_room_than_the_nodes() {
        let mut c = Core::new(ApproxTextEngine, size_pt(320.0, 480.0));
        for id in 2..=300 {
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(Op::Insert {
                parent: ROOT_ID,
                child: id,
                before: None,
            })
            .unwrap();
        }
        c.commit();
        c.nodes.reserve_pages([40].into_iter());
        for id in 2..=300 {
            c.measure(id).unwrap();
            let room = c.nodes.pages.borrow().capacity();
            assert!(room <= c.nodes.len() + c.nodes.len() / 8, "{id}: {room}");
        }
    }

    /// Remembered page origins answer as the walk does after every kind of
    /// change that moves views: scroll reports, zooms, layout and moves in
    /// the tree, in nested scroll views, overlays and modals.
    #[test]
    fn remembered_page_origins_follow_scrolls_zooms_layout_and_moves() {
        let mut c = Core::new(ApproxTextEngine, size_pt(320.0, 480.0));
        let n = StyleValue::Number;
        type Style<'a> = &'a [(&'a str, StyleValue<'a>)];
        let views: [(NodeId, Tag, NodeId, Style<'_>); 9] = [
            (
                2,
                Tag::Scroll,
                ROOT_ID,
                &[("width", n(300.0)), ("height", n(400.0))],
            ),
            (
                3,
                Tag::View,
                2,
                &[
                    ("marginTop", n(20.0)),
                    ("marginLeft", n(10.0)),
                    ("height", n(1000.0)),
                ],
            ),
            (
                4,
                Tag::Scroll,
                3,
                &[("width", n(200.0)), ("height", n(300.0))],
            ),
            (
                5,
                Tag::View,
                4,
                &[("marginTop", n(30.0)), ("height", n(800.0))],
            ),
            (
                6,
                Tag::View,
                5,
                &[
                    ("marginTop", n(70.0)),
                    ("marginLeft", n(5.0)),
                    ("width", n(50.0)),
                    ("height", n(50.0)),
                ],
            ),
            (7, Tag::Overlay, 6, &[]),
            (
                8,
                Tag::View,
                7,
                &[
                    ("marginTop", n(3.0)),
                    ("width", n(10.0)),
                    ("height", n(10.0)),
                ],
            ),
            (9, Tag::Modal, ROOT_ID, &[]),
            (
                10,
                Tag::View,
                9,
                &[
                    ("marginTop", n(12.0)),
                    ("width", n(10.0)),
                    ("height", n(10.0)),
                ],
            ),
        ];
        for (id, tag, parent, style) in views {
            c.apply(Op::Create { id, tag }).unwrap();
            c.apply(style_op(id, style)).unwrap();
            c.apply(Op::Insert {
                parent,
                child: id,
                before: None,
            })
            .unwrap();
        }
        // Created, never inserted: detached.
        c.apply(Op::Create {
            id: 11,
            tag: Tag::View,
        })
        .unwrap();
        let _ = c.commit();
        let ids = [2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        let check = |c: &Core<ApproxTextEngine>, step: &str| {
            for id in ids {
                // Twice: the second reads what the first remembered.
                for _ in 0..2 {
                    let page = c.measure(id).map(|m| (m.page.x.0, m.page.y.0));
                    assert_eq!(page, walked(c, id), "view {id} {step}");
                }
            }
        };
        check(&c, "laid out");
        assert_eq!(c.measure(6).unwrap().page, point(px(15.0), px(120.0)));
        assert_eq!(c.measure(11), None);

        c.set_scroll_offset(2, point(px(0.0), px(100.0)), u32::MAX);
        check(&c, "after the outer scroll");
        assert_eq!(c.measure(6).unwrap().page, point(px(15.0), px(20.0)));
        c.set_scroll_offset(4, point(px(0.0), px(40.0)), u32::MAX);
        check(&c, "after the inner scroll");
        c.set_zoom(4, 2.0);
        check(&c, "after the zoom");
        assert_eq!(c.measure(6).unwrap().page, point(px(20.0), px(80.0)));

        // A layout change above the view moves it.
        c.apply(style_op(
            3,
            &[
                ("marginTop", n(60.0)),
                ("marginLeft", n(10.0)),
                ("height", n(1000.0)),
            ],
        ))
        .unwrap();
        let _ = c.commit();
        check(&c, "after the layout changed");

        // Moved out of the inner scroll view.
        c.apply(Op::Insert {
            parent: 3,
            child: 6,
            before: None,
        })
        .unwrap();
        let _ = c.commit();
        check(&c, "after the move");

        // The native header decides whether a header slot is a root view.
        c.set_header_heights(px(50.0), px(100.0));
        check(&c, "after the header changed");
    }

    /// `cargo test -p nsh-core --release bench_measure_deep_tree -- --ignored --nocapture`
    ///
    /// Measuring each of 200 leaves at the bottom of 40 nested views (with a
    /// scroll view every tenth), as a commit answering many `measure()`
    /// calls does.
    #[test]
    #[ignore = "benchmark"]
    fn bench_measure_deep_tree() {
        use std::hint::black_box;
        let mut c = Core::new(ApproxTextEngine, size_pt(320.0, 480.0));
        let mut parent = ROOT_ID;
        for depth in 0..40u32 {
            let id = 2 + depth;
            let tag = if depth % 10 == 0 {
                Tag::Scroll
            } else {
                Tag::View
            };
            c.apply(Op::Create { id, tag }).unwrap();
            c.apply(style_op(id, &[("paddingTop", StyleValue::Number(1.0))]))
                .unwrap();
            c.apply(Op::Insert {
                parent,
                child: id,
                before: None,
            })
            .unwrap();
            parent = id;
        }
        let leaves: Vec<NodeId> = (1000..1200).collect();
        for &id in &leaves {
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(style_op(id, &[("height", StyleValue::Number(2.0))]))
                .unwrap();
            c.apply(Op::Insert {
                parent,
                child: id,
                before: None,
            })
            .unwrap();
        }
        let _ = c.commit();
        assert!(c.measure(leaves[0]).is_some());
        let mut samples = [std::time::Duration::ZERO; 7];
        for sample in &mut samples {
            let start = std::time::Instant::now();
            for _ in 0..1000 {
                // A change between rounds: each round starts cold.
                c.set_header_heights(px(44.0), px(96.0));
                c.set_header_heights(px(45.0), px(96.0));
                for &id in &leaves {
                    black_box(black_box(&c).measure(black_box(id)));
                }
            }
            *sample = start.elapsed() / 1000;
        }
        samples.sort_unstable();
        eprintln!(
            "measure 200 leaves at depth 40: min / median {} / {} ns",
            samples[0].as_nanos(),
            samples[3].as_nanos(),
        );
    }

    /// A press goes to the view the platform draws on top: a sticky view
    /// above a plain sibling of its `zIndex` wherever it is in the tree,
    /// like the native stacking (`stack_rank`).
    #[test]
    fn presses_land_on_a_sticky_view_above_plain_siblings_of_its_z_index() {
        assert_eq!(pressed([(3, true), (4, false)]), (3, true));
        assert_eq!(pressed([(4, false), (3, true)]), (3, true));
    }

    /// Siblings never stacked apart are hit last first, without ranking.
    #[test]
    fn presses_land_on_the_last_of_plain_siblings() {
        assert_eq!(pressed([(3, false), (4, false)]), (4, false));
        assert_eq!(pressed([(4, false), (3, false)]), (3, false));
    }

    /// Reference implementation of [`Core::find_hit_child`] (full collect +
    /// stable sort by `stack_rank` + reverse), used to verify exact order
    /// equivalence across small, large, stacked, walked, nested, and unordered
    /// ranked layouts.
    fn ref_hit_order(c: &Core<ApproxTextEngine>, parent: super::Key) -> Vec<super::Key> {
        let mut children: Vec<super::Key> = c.nodes[parent as usize]
            .children
            .iter()
            .copied()
            .filter(|&k| {
                let ch = &c.nodes[k as usize];
                !ch.inline && !ch.is_overlay()
            })
            .collect();
        children.sort_by_key(|&k| c.nodes[k as usize].stack_rank());
        children.reverse();
        children
    }

    #[test]
    fn find_hit_child_matches_reference_across_ranked_stacked_walked_and_nested() {
        // 1. Large vertical scroll container (120 rows) with positive zIndex,
        //    negative zIndex, sticky headers (unordered ranked_children),
        //    unclipped overflowing descendant, and nested 80-child container.
        let mut c = Core::new(ApproxTextEngine, size_pt(400.0, 800.0));
        c.apply(Op::Create {
            id: 2,
            tag: Tag::Scroll,
        })
        .unwrap();
        c.apply(style_op(
            2,
            &[
                ("width", StyleValue::Number(400.0)),
                ("height", StyleValue::Number(800.0)),
            ],
        ))
        .unwrap();
        c.apply(Op::Insert {
            parent: ROOT_ID,
            child: 2,
            before: None,
        })
        .unwrap();

        for i in 0..120u32 {
            let id = 100 + i;
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(style_op(
                id,
                &[
                    ("width", StyleValue::Number(400.0)),
                    ("height", StyleValue::Number(20.0)),
                ],
            ))
            .unwrap();
            c.apply(Op::Listen {
                id,
                event: EventKind::Press,
                enabled: true,
            })
            .unwrap();
            c.apply(Op::Insert {
                parent: 2,
                child: id,
                before: None,
            })
            .unwrap();
        }

        // Unclipped overflowing descendant on row 10 sticking down into row 11..12.
        c.apply(Op::Create {
            id: 500,
            tag: Tag::View,
        })
        .unwrap();
        c.apply(style_op(
            500,
            &[
                ("position", StyleValue::Str("absolute")),
                ("left", StyleValue::Number(10.0)),
                ("top", StyleValue::Number(25.0)),
                ("width", StyleValue::Number(50.0)),
                ("height", StyleValue::Number(20.0)),
            ],
        ))
        .unwrap();
        c.apply(Op::Listen {
            id: 500,
            event: EventKind::Press,
            enabled: true,
        })
        .unwrap();
        c.apply(Op::Insert {
            parent: 110,
            child: 500,
            before: None,
        })
        .unwrap();

        // Nested large container (>= 64 children) inside row 5 to verify no
        // RefCell double-borrow when find_hit_child recurses.
        for j in 0..80u32 {
            let id = 1000 + j;
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(style_op(
                id,
                &[
                    ("position", StyleValue::Str("absolute")),
                    ("left", StyleValue::Number(j as f32 * 4.0)),
                    ("top", StyleValue::Number(0.0)),
                    ("width", StyleValue::Number(4.0)),
                    ("height", StyleValue::Number(20.0)),
                ],
            ))
            .unwrap();
            c.apply(Op::Listen {
                id,
                event: EventKind::Press,
                enabled: true,
            })
            .unwrap();
            c.apply(Op::Insert {
                parent: 105,
                child: id,
                before: None,
            })
            .unwrap();
        }

        // Add overlapping ranked children out of sibling order (negative,
        // positive, and tied sticky/zIndex) so `ranked_ordered` turns false.
        let ranked_specs: &[(NodeId, i32, bool, f32)] = &[
            (2000, 2, false, 60.0),
            (2001, -1, false, 60.0),
            (2002, 2, false, 60.0),
            (2003, -1, false, 60.0),
        ];
        for &(id, z, sticky, top) in ranked_specs {
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(style_op(
                id,
                &[
                    (
                        "position",
                        StyleValue::Str(if sticky { "sticky" } else { "absolute" }),
                    ),
                    ("left", StyleValue::Number(200.0)),
                    ("top", StyleValue::Number(top)),
                    ("width", StyleValue::Number(60.0)),
                    ("height", StyleValue::Number(20.0)),
                    ("zIndex", StyleValue::Number(z as f32)),
                ],
            ))
            .unwrap();
            c.apply(Op::Listen {
                id,
                event: EventKind::Press,
                enabled: true,
            })
            .unwrap();
            c.apply(Op::Insert {
                parent: 2,
                child: id,
                before: None,
            })
            .unwrap();
        }
        // Mark two rows sticky in descending order to force `ranked_ordered = false`.
        for idx in [80u32, 30u32] {
            c.apply(style_op(
                100 + idx,
                &[
                    ("position", StyleValue::Str("sticky")),
                    ("top", StyleValue::Number(0.0)),
                    ("width", StyleValue::Number(400.0)),
                    ("height", StyleValue::Number(20.0)),
                ],
            ))
            .unwrap();
        }
        let _ = c.commit();
        let scroll_key = c.key(2).unwrap();

        // Helper comparing `press_target` against brute-force reference order.
        let check_points = |c: &Core<ApproxTextEngine>, points: &[(f32, f32)]| {
            let ref_order = ref_hit_order(c, scroll_key);
            for &(x, y) in points {
                let p = point(px(x), px(y));
                let got = c.press_target(2, p);
                // Compute reference press target on `scroll_key` using `ref_order`.
                let hit = c.pointer_hit(scroll_key, p, Around::Top).unwrap();
                let expected = ref_order
                    .iter()
                    .copied()
                    .find_map(|child| {
                        let origin = c.nodes[child as usize].frame.origin;
                        let at = point(hit.inner.x - origin.x, hit.inner.y - origin.y);
                        c.press_target_in(child, at, Around::Open)
                    })
                    .or_else(|| {
                        let n = &c.nodes[scroll_key as usize];
                        (hit.own && n.mounted_events().contains(EventKind::Press))
                            .then_some(super::PressTarget::Press(n.id, p))
                    });
                assert_eq!(got, expected, "mismatch at ({x}, {y})");
            }
        };

        let sample_points = [
            (20.0, 5.0),    // row 0
            (20.0, 19.999), // row 0 bottom edge
            (20.0, 20.0),   // row 1 top edge
            (22.0, 105.0),  // nested 80-child container in row 5
            (220.0, 65.0),  // tied zIndex=2 (2002 must beat 2000)
            (20.0, 230.0),  // row 11 overlaps overflowing descendant 500 of row 10
            (20.0, 610.0),  // sticky row 30
            (20.0, 795.0),  // bottom of viewport
            (220.0, 70.0),  // inside row 3 + ranked 2000/2001/2002/2003
        ];
        check_points(&c, &sample_points);
        // Verify tied zIndex=2 picks the later sibling (2002), and overflowing
        // child 500 loses to later plain sibling row 11 (111) while still
        // winning if row 11 has pointerEvents: none.
        assert_eq!(
            c.press_target(2, point(px(220.0), px(65.0)))
                .unwrap()
                .node(),
            2002
        );
        assert_eq!(
            c.press_target(2, point(px(22.0), px(105.0)))
                .unwrap()
                .node(),
            1005
        );

        // Hide row 11 (`pointerEvents: none`) so overflowing child 500 from row 10 is hit!
        c.apply(Op::SetProp {
            id: 111,
            prop: crate::ops::Prop::PointerEvents(crate::props::PointerEvents::None),
        })
        .unwrap();
        let _ = c.commit();
        assert_eq!(
            c.press_target(2, point(px(20.0), px(230.0)))
                .unwrap()
                .node(),
            500
        );
        check_points(&c, &sample_points);

        // Mutate `overflow_hidden` on row 10 so child 500 is clipped out (`hit_epoch` invalidation).
        c.apply(style_op(
            110,
            &[
                ("width", StyleValue::Number(400.0)),
                ("height", StyleValue::Number(20.0)),
                ("overflow", StyleValue::Str("hidden")),
            ],
        ))
        .unwrap();
        let _ = c.commit();
        assert_eq!(c.press_target(2, point(px(20.0), px(230.0))), None);

        // Make row 3 (`y = 60..80`) non-pressable and remove positive zIndex
        // overlays so negative zIndex (-1) sibling 2003 beats 2001 (both behind plain rows).
        c.apply(Op::SetProp {
            id: 103,
            prop: crate::ops::Prop::PointerEvents(crate::props::PointerEvents::None),
        })
        .unwrap();
        c.apply(Op::SetProp {
            id: 2000,
            prop: crate::ops::Prop::PointerEvents(crate::props::PointerEvents::None),
        })
        .unwrap();
        c.apply(Op::SetProp {
            id: 2002,
            prop: crate::ops::Prop::PointerEvents(crate::props::PointerEvents::None),
        })
        .unwrap();
        let _ = c.commit();
        assert_eq!(
            c.press_target(2, point(px(220.0), px(65.0)))
                .unwrap()
                .node(),
            2003
        );
        check_points(&c, &sample_points);

        // Verify `> RANKED_STACK_CAP` (40 ranked children) heap spill path.
        for i in 0..40u32 {
            let id = 3000 + i;
            c.apply(Op::Create { id, tag: Tag::View }).unwrap();
            c.apply(style_op(
                id,
                &[
                    ("position", StyleValue::Str("absolute")),
                    ("left", StyleValue::Number(300.0)),
                    ("top", StyleValue::Number(100.0)),
                    ("width", StyleValue::Number(20.0)),
                    ("height", StyleValue::Number(20.0)),
                    ("zIndex", StyleValue::Number((i % 5 + 1) as f32)),
                ],
            ))
            .unwrap();
            c.apply(Op::Listen {
                id,
                event: EventKind::Press,
                enabled: true,
            })
            .unwrap();
            c.apply(Op::Insert {
                parent: 2,
                child: id,
                before: None,
            })
            .unwrap();
        }
        let _ = c.commit();
        // Highest zIndex is 5 (at i = 4, 9, ..., 39); last of those is 3039.
        assert_eq!(
            c.press_target(2, point(px(310.0), px(110.0)))
                .unwrap()
                .node(),
            3039
        );

        // Explicitly exercise the `ranked_ordered == false` tie-breaking path
        // (both in `build_hit_column` for a large parent and in
        // `find_ranked_hit_child` for a small parent) by forcing
        // `ranked_ordered = false` with tied positive and negative ranks.
        c.nodes[scroll_key as usize]
            .rare
            .as_deref_mut()
            .unwrap()
            .ranked_ordered = false;
        c.hit_epoch += 1;
        assert_eq!(
            c.press_target(2, point(px(310.0), px(110.0)))
                .unwrap()
                .node(),
            3039
        );
        check_points(&c, &sample_points);
    }

    /// `cargo test -p nsh-core --release bench_find_hit_child -- --ignored --nocapture`
    ///
    /// Hit-testing 120 pointer positions (one second at 120 Hz) inside a
    /// 10,000-row scroll container with ranked children (sticky / zIndex) or
    /// plain rows.
    #[test]
    #[ignore = "benchmark"]
    fn bench_find_hit_child() {
        use std::{hint::black_box, time::Instant};

        let n_rows = 10_000usize;
        let row_h = 40.0f32;
        let build = |mode: &str| -> Core<ApproxTextEngine> {
            let mut c = Core::new(ApproxTextEngine, size_pt(400.0, 800.0));
            c.apply(Op::Create {
                id: 2,
                tag: Tag::Scroll,
            })
            .unwrap();
            c.apply(style_op(
                2,
                &[
                    ("width", StyleValue::Number(400.0)),
                    ("height", StyleValue::Number(800.0)),
                ],
            ))
            .unwrap();
            c.apply(Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            })
            .unwrap();
            for i in 0..n_rows {
                let id = 100 + i as NodeId;
                c.apply(Op::Create { id, tag: Tag::View }).unwrap();
                c.apply(style_op(
                    id,
                    &[
                        ("width", StyleValue::Number(400.0)),
                        ("height", StyleValue::Number(row_h)),
                    ],
                ))
                .unwrap();
                c.apply(Op::Listen {
                    id,
                    event: EventKind::Press,
                    enabled: true,
                })
                .unwrap();
                c.apply(Op::Insert {
                    parent: 2,
                    child: id,
                    before: None,
                })
                .unwrap();
            }
            match mode {
                "1_sticky" => {
                    c.apply(style_op(
                        100,
                        &[
                            ("position", StyleValue::Str("sticky")),
                            ("top", StyleValue::Number(0.0)),
                            ("width", StyleValue::Number(400.0)),
                            ("height", StyleValue::Number(row_h)),
                        ],
                    ))
                    .unwrap();
                }
                "1_zindex" => {
                    let badge = 20_000;
                    c.apply(Op::Create {
                        id: badge,
                        tag: Tag::View,
                    })
                    .unwrap();
                    c.apply(style_op(
                        badge,
                        &[
                            ("position", StyleValue::Str("absolute")),
                            ("top", StyleValue::Number(0.0)),
                            ("left", StyleValue::Number(350.0)),
                            ("width", StyleValue::Number(40.0)),
                            ("height", StyleValue::Number(40.0)),
                            ("zIndex", StyleValue::Number(1.0)),
                        ],
                    ))
                    .unwrap();
                    c.apply(Op::Listen {
                        id: badge,
                        event: EventKind::Press,
                        enabled: true,
                    })
                    .unwrap();
                    c.apply(Op::Insert {
                        parent: 2,
                        child: badge,
                        before: None,
                    })
                    .unwrap();
                }
                "5_sticky_unordered" => {
                    // Mark several rows sticky in descending order so
                    // `ranked_ordered` becomes `false`.
                    for idx in [8000, 6000, 4000, 2000, 500] {
                        c.apply(style_op(
                            100 + idx,
                            &[
                                ("position", StyleValue::Str("sticky")),
                                ("top", StyleValue::Number(0.0)),
                                ("width", StyleValue::Number(400.0)),
                                ("height", StyleValue::Number(row_h)),
                            ],
                        ))
                        .unwrap();
                    }
                }
                "plain" => {}
                _ => unreachable!(),
            }
            let _ = c.commit();
            c
        };

        fn measure_median_us(mut f: impl FnMut()) -> f64 {
            // Warmup once
            f();
            let mut samples = [0.0f64; 7];
            for s in &mut samples {
                let t0 = Instant::now();
                f();
                *s = t0.elapsed().as_secs_f64() * 1e6;
            }
            samples.sort_by(|a, b| a.total_cmp(b));
            samples[samples.len() / 2]
        }

        for mode in ["1_sticky", "1_zindex", "5_sticky_unordered", "plain"] {
            let c = build(mode);
            let scroll_key = c.key(2).unwrap();
            let mut path = Vec::with_capacity(8);

            // 120 hover frames moving down across the first 120 rows (y inside viewport
            // via scroll offset = 0 for top 20 rows, repeating 6x across rows 1..19).
            let hover_us = measure_median_us(|| {
                for frame in 0..120usize {
                    let row = 1 + (frame % 19);
                    let y = row as f32 * row_h + 10.0;
                    path.clear();
                    let hit = black_box(&c).hover_path_in(
                        scroll_key,
                        point(px(100.0), px(y)),
                        Around::Top,
                        &mut path,
                    );
                    black_box(hit);
                    black_box(path.len());
                }
            });

            let press_us = measure_median_us(|| {
                for frame in 0..120usize {
                    let row = 1 + (frame % 19);
                    let y = row as f32 * row_h + 10.0;
                    let target = black_box(&c).press_target(2, point(px(100.0), px(y)));
                    black_box(target);
                }
            });

            eprintln!(
                "bench_find_hit_child [{mode}] 120x hover={hover_us:.1} us ({:.2} us/frame)  120x press={press_us:.1} us ({:.2} us/frame)",
                hover_us / 120.0,
                press_us / 120.0,
            );
        }
    }
}
