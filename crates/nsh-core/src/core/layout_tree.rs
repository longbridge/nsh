//! The core's layout tree: Taffy's algorithms (flexbox, grid, block, out of
//! flow) run over nodes the core keeps, through Taffy's low-level traits,
//! as `TaffyTree` runs them over its own (`TaffyView`, which this follows
//! call for call). What the core does differently is its own:
//!
//! - **dirty marking goes up to the root, always.** `TaffyTree::mark_dirty`
//!   stops at the first node whose cache is already empty, taking its
//!   ancestors for dirty too; a node of a `display: none` subtree or an
//!   absolutely positioned one always has an empty cache while the nodes
//!   above keep theirs, so a change there was never laid out.
//! - **no hoisted children.** Taffy records, on each containing block, the
//!   absolutely positioned nodes it laid out, for its rounding pass alone;
//!   the core rounds layouts itself (`core::rounded`), so nothing is kept,
//!   and nothing can go stale.
//! - **no rounding**: [`LayoutTree::unrounded_layout`] is what the
//!   algorithms computed.
//! - **relayout boundaries.** A change inside a node whose size its content
//!   cannot change (out-of-flow with definite size/insets, or an in-flow flex
//!   item whose main and cross sizes do not depend on its descendants — fixed
//!   points, percentages of a definite ancestor, `flex-1` / definite flex basis
//!   with non-content minimum, or stretched cross size in a single-line
//!   definite flex container, without baseline alignment or aspect ratio:
//!   [`LayoutTree::is_boundary`]) dirties nothing above it:
//!   [`LayoutTree::relayout_boundaries`] lays its subtree out again with what
//!   its parent gave it last time, updates its own scrollable overflow when
//!   overflow is contained on that axis (a scroll view or `overflow: hidden`),
//!   and only when what its parent reads differs is its parent laid out again.
//!   A large page with values changing often costs what changes, not what the
//!   page is.
//! - **leaves that measure as before.** A leaf whose content changed (its
//!   text) dirties nothing when it measures the same for every input the
//!   layout asked of it since its cache was last cleared
//!   ([`LayoutTree::measures_as_before`]): every layout above was computed
//!   from those answers alone, so all of them stand. A price that keeps its
//!   width, a wrapped paragraph that keeps its lines, cost their text. An
//!   answer whose scrollable overflow alone changed, inside the leaf's box,
//!   is the same to every layout above ([`answers_alike`]): a label
//!   stretched across a column whose text grows or shrinks within it, and a
//!   text a scroll view makes as it comes near, measured for real where it
//!   was estimated, cost no layout either.
//! - **holders laid out through.** A holder of the app's JSX in a Rust
//!   component's tree (a slot's, a render's: [`LayoutTree::set_holder`])
//!   that nothing styles and holds one node is not a box of its own: that
//!   node is laid out in its place, an item of the holder's parent, so the
//!   app's `flex: 1`, `alignSelf` or `margin-left: auto` on it act in the
//!   component's layout as on a child of its own. The holder takes the
//!   node's box, and the node sits at its origin
//!   ([`LayoutPartialTree::set_unrounded_layout`]): its native view stays
//!   the holder's child, with the frame it would have as the parent's.
//! - **layouts cached by what they read of the parent's size.** Taffy keys
//!   a node's layout by its parent's size, which the node reads only for
//!   percentages of its own size and, across, of its padding, border and
//!   margins ([`reads_parent`]). Each row of a column whose height changed
//!   (a row above it grew, a text a scroll view makes measured for real)
//!   missed its cache, and all of them were laid out again; keyed without
//!   the sides of its parent it does not read, a row keeps its layout.
//! - **in a terminal, layouts cached by what they read of the boxes around
//!   them.** A box there is laid out by the lines, the padding and the
//!   surfaces it is in, which a color alone changes. Each layout tells which
//!   of that it read ([`terminal_layout::Reads`]), itself or in a box in it,
//!   and is cached by that part ([`terminal_layout::Around`]): a panel that
//!   loses its line dirties itself and those above it, and of the boxes in it
//!   only the ones that read the line find no layout to stand.

use std::{
    cell::Cell,
    collections::hash_map::Entry,
    hash::{Hash, Hasher},
    num::NonZeroU8,
    rc::Rc,
};

use rustc_hash::{FxHashMap, FxHasher};
use taffy::{
    AlignItems, AlignSelf, AvailableSpace, BlockContext, BoxGenerationMode, BoxSizing, CacheTree,
    CompactLength, Contain, ContainingBlockClaims, CoreStyle, DetailedGridInfo, DetailedLayoutInfo,
    Dimension, Direction, Display, FlexDirection, FlexWrap, FlexboxItemStyle, Layout,
    LayoutBlockContainer, LayoutContainingBlock, LayoutFlexboxContainer, LayoutGridContainer,
    LayoutInput, LayoutOutput, LayoutPartialTree, LengthPercentage, LengthPercentageAuto, Line,
    MaybeMath, MaybeResolve, NodeId, Overflow, Point, Position, Rect, RequestedAxis, ResolveOrZero,
    RunMode, Size, SizingMode, Style, TraversePartialTree, TraverseTree, compute_block_layout,
    compute_cached_layout, compute_flexbox_layout, compute_grid_layout, compute_hidden_layout,
    compute_oof_layout, compute_root_layout,
};

use super::{
    layout_cache::{CACHE_SIZE, LayoutCache, Place, TERMINAL_CACHE_SIZE, Widths},
    terminal_layout::{self, Around, Grid, Look, Reads, Role},
};
use crate::{Color, chunked_slab::Slab};

/// Frame-staleness state of a [`LayoutNode`] in a single byte (matching the
/// size of the previous `bool`). Original pre-move locations live in
/// [`LayoutTree::moved_origins`] only while a node is [`Stale::Moved`].
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Stale {
    Clean,
    Moved,
    #[default]
    Dirty,
}

/// Incremental layout summary for a large plain fixed-width LTR auto-height
/// `Column` flex container ([`LayoutTree::column_plans`]).
struct ColumnPlan {
    children_len: usize,
    child_index: FxHashMap<NodeId, usize>,
    dirty_children: Vec<NodeId>,
    known_width: f32,
    content_width: f32,
    parent_width: Option<f32>,
    align_items: AlignItems,
    definite_height: bool,
    insets_y: f32,
    overflow_bottom_delta: f32,
    gap_y: f32,
    last_output: LayoutOutput,
}

const COLUMN_PLAN_MIN: usize = 64;
const COLUMN_PLAN_MAX_DIRTY: usize = 16;

/// A node: its style, place in the tree, cache and layout, and what
/// measures it when it is a leaf.
struct LayoutNode<C> {
    /// Shared with the nodes styled alike ([`LayoutTree::share`]): most of
    /// a page's views are laid out with one of a few styles, and a style is
    /// large.
    style: Rc<Style>,
    /// The set of [`LayoutTree::shared`] its style was put in when it got
    /// it, or [`NOT_SHARED`]: where to find the cache's hold on a style no
    /// other node has ([`LayoutTree::own_style`]).
    shared_set: u8,
    /// How many of its last restyles in a row gave it a style no node had
    /// ([`OWN_AFTER`]): a node restyled anew each time (an animated `left`)
    /// keeps its later styles to itself, and shares again every
    /// [`SHARE_EVERY`] restyles.
    misses: u8,
    /// Whether its style reads its parent's width and height
    /// ([`reads_parent`]): its cached layouts are keyed by those it reads
    /// only.
    reads_parent: ReadsParent,
    /// What the layouts of it since its cache was last cleared read of what is
    /// around it: its cached layouts are keyed by that too. Off a terminal,
    /// whether its parent's width was known, whatever it was
    /// (`compute_flex_layout`); in one, what it or a box in it read of the
    /// boxes around it ([`terminal_layout::Around`]).
    reads: Reads,
    /// What only a terminal's layout keeps of it ([`Terminal`]): boxed,
    /// as off a terminal no node has one.
    terminal: Option<Box<Terminal>>,
    /// In a terminal a control has no border and some nodes are left out
    /// ([`LayoutTree::set_role`]). Kept inline: every text has one off a
    /// terminal too.
    role: Role,
    parent: Link,
    /// The list a cell is a row of: a cell is laid out apart, a root
    /// ([`LayoutTree::set_host`]).
    host: Link,
    children: Vec<NodeId>,
    cache: LayoutCache,
    unrounded: Layout,
    detailed: DetailedLayoutInfo,
    /// What measures a leaf: boxed, as only leaves have one and it is
    /// large.
    context: Option<Box<C>>,
    /// The core's node it lays out ([`LayoutTree::set_tag`]).
    tag: Tag,
    /// The widths of a text it is laid out for, as a view in its line.
    fitted: Fitted,
    /// What its parent's last full layout gave it and what it gave back:
    /// what a boundary is laid out again with, and compared to, and what
    /// its cache answers that layout with while it stands
    /// ([`LayoutCache::get`]), so the output is kept once.
    last: Option<(LayoutInput, LayoutOutput)>,
    /// It is a boundary waiting in [`LayoutTree::dirty_boundaries`].
    queued: bool,
    /// A holder of the app's JSX ([`LayoutTree::set_holder`]).
    holder: bool,
    /// Its style is a view's that nothing styles ([`unstyled`]); kept for
    /// holders only.
    unstyled: bool,
    /// What the core marks it as, in bits ([`mark`]): kept in one byte,
    /// as a node is large and one more field makes it larger.
    marks: u8,
    /// Its layout, its style or its children changed, or a node's under it
    /// did, since the core last emitted its frame
    /// ([`LayoutTree::mark_stale`]); a stale node's ancestors are stale.
    stale: Stale,
    /// Whether an ancestor's baseline alignment can read its first baseline,
    /// maintained incrementally ([`LayoutTree::sync_aligned`]).
    aligned: Aligned,
    /// Detached children wait in [`Self::children`] until compacted in one
    /// pass ([`LayoutTree::flush_detached`]).
    detached_children: bool,
    /// A leaf's answers to the inputs the layout asked of it since its
    /// cache was last cleared, each once: what the layouts above it were
    /// computed from. `None` once there were more than [`MEASURED`] to keep.
    measured: Option<Vec<(LayoutInput, LayoutOutput)>>,
}

/// What the core marks a layout node as, in bits (`LayoutNode::marks`).
mod mark {
    /// A box of its own even as an unstyled holder of one node
    /// ([`super::LayoutTree::set_boxed`]).
    pub(super) const BOXED: u8 = 1;
    /// A flex container whose main size from its content is what its items
    /// need to flex by their largest flex fraction
    /// ([`super::LayoutTree::set_flex_fraction`]).
    pub(super) const FLEX_FRACTION: u8 = 2;
    /// In a terminal, flipped each time a node only becomes a surface or stops
    /// being one. Its layouts are cached by it, so those it had before stand
    /// again once it flips back.
    pub(super) const OTHER_SURFACE: u8 = 4;
    /// In a terminal, a root that was laid out.
    pub(super) const ROOT: u8 = 8;
    /// In a terminal, for a node that is in no other one and was, or has one in
    /// it that was: one more than the index of what it left in
    /// [`super::Colors::taken_out`].
    pub(super) const TAKEN_OUT: u8 = 0xf0;
}

/// What the layouts of a node that was taken out of the tree read of where it
/// was, and are not cached by.
#[derive(Clone, Copy, Default, PartialEq)]
struct Left {
    /// The color behind it ([`LayoutTree::backdrop`]).
    behind: Option<Color>,
    /// How the node it was in laid it out.
    lies: terminal_layout::Lies,
}

/// What the core knows of a node that its style does not say, for a
/// terminal's layout.
#[derive(Default)]
struct Terminal {
    /// In a terminal, the border and padding its last full layout gave it
    /// ([`terminal_layout::Insets`]).
    insets: terminal_layout::Insets,
    /// In a terminal, whether its last full layout laid it out as its
    /// accessibility label (an icon button whose icon is left out), and
    /// how.
    labelled: terminal_layout::Labelled,
}

/// How many answers of a leaf [`LayoutNode::measured`] keeps: a layout asks
/// a few (its sizes under a measuring pass and the final one); more come of
/// many layouts at other sizes (a window resized), and are not worth
/// measuring again.
const MEASURED: usize = 8;

/// What a [`LayoutTree`] keeps of the colors in it.
#[derive(Default)]
struct Colors {
    /// The fills ([`Role::fill`]) nodes have, each with how many: a new
    /// color none of them looks otherwise over moves no box
    /// ([`LayoutTree::set_role`]).
    fills: FxHashMap<u32, usize>,
    /// In a terminal, what the nodes that are in none now left
    /// ([`mark::TAKEN_OUT`]), each with how many left it: a layout reads more of
    /// what it is in than it is cached by, so they are compared once they are
    /// in one again ([`LayoutTree::placed`]). Until then the color behind them
    /// is the one they were laid out over. Few, as the rows of a table all
    /// leave the same.
    taken_out: Vec<(Left, usize)>,
}

/// From this many boxes in a recolored one, the fills in the tree are looked
/// at first ([`LayoutTree::fills_change`]).
const MANY_BOXES: usize = 64;

/// With more fills than this in the tree (a heat map), the boxes in a
/// recolored one are looked at rather than all fills.
const MANY_FILLS: usize = 16;

impl<C> LayoutNode<C> {
    fn new(style: Rc<Style>, context: Option<C>) -> Self {
        LayoutNode {
            reads_parent: reads_parent(&style),
            reads: Reads::default(),
            style,
            shared_set: NOT_SHARED,
            misses: 0,
            terminal: None,
            role: Role::default(),
            parent: Link::NONE,
            host: Link::NONE,
            children: Vec::new(),
            cache: LayoutCache::new(),
            unrounded: Layout::new(),
            stale: Stale::Dirty,
            detailed: DetailedLayoutInfo::None,
            context: context.map(Box::new),
            tag: Tag::NONE,
            fitted: Fitted::NEVER,
            last: None,
            queued: false,
            holder: false,
            unstyled: false,
            marks: 0,
            aligned: Aligned::Edges,
            detached_children: false,
            measured: Some(Vec::new()),
        }
    }

    fn role(&self) -> Role {
        self.role
    }

    fn insets(&self) -> terminal_layout::Insets {
        self.terminal
            .as_ref()
            .map_or_else(Default::default, |t| t.insets)
    }

    fn terminal(&mut self) -> &mut Terminal {
        self.terminal.get_or_insert_with(Default::default)
    }

    /// Clears its cached layouts, and so what they were computed from.
    fn clear_cache(&mut self) {
        self.cache.clear();
        self.reads = Reads::default();
        // `None` (tracking given up) tracks again; a kept buffer keeps its
        // capacity.
        self.measured.get_or_insert_with(Vec::new).clear();
    }
}

/// The layout nodes of a core, each with a context `C` its leaves are
/// measured with.
pub(crate) struct LayoutTree<C> {
    nodes: Slab<LayoutNode<C>>,
    /// Boundaries a change inside made dirty, to lay out again.
    dirty_boundaries: Vec<NodeId>,
    /// The Cell grid of a terminal surface: laid out in Cells there
    /// ([`terminal_layout`]).
    grid: Option<Grid>,
    /// What a leaf is measured with in a terminal: the algorithm resolves
    /// its sizes and insets in Cells itself ([`terminal_layout::compute`]).
    plain: Style,
    /// Bounded 4-way set-associative cache of recently used styles, lazily
    /// allocated on the first non-default style ([`LayoutTree::share`]).
    shared: Vec<SharedSet>,
    /// The style of an unstyled view (`crate::style::unstyled_layout()`),
    /// shared directly on node creation and by text-only nodes.
    default_style: Rc<Style>,
    /// Whether what measures a leaf stands for a replaced element of CSS, an
    /// image ([`LayoutTree::set_replaced`]).
    replaced: fn(&C) -> bool,
    /// How many nodes currently in the tree have `align-items: baseline` or
    /// `align-self: baseline`: when 0, baseline alignment updates are skipped.
    baseline_nodes: u32,
    /// The colors a terminal's layout is told apart by: boxed, as off a
    /// terminal there are none. The tree is a field of the core, and one more
    /// word in it takes the fields after it off the 16 bytes that loads of two
    /// words at once want: 4 instructions more for each row a scroll looks at.
    colors: Box<Colors>,
    /// Whether a node was ever given an `aspectRatio`: until then no flex
    /// container looks for items with one.
    ratios: bool,
    /// How many layouts were computed rather than taken from a cache
    /// ([`crate::WorkCounts::layouts`]).
    pub(super) computed: u64,
    /// How many layouts were asked of the cache, computed or not
    /// ([`crate::WorkCounts::layout_cache_hits`]).
    pub(super) lookups: u64,
    /// Original pre-move `unrounded.location` values for nodes currently in
    /// [`Stale::Moved`]. Cleared on [`Self::mark_stale`], [`Self::emitted`],
    /// [`Self::remove`], and [`Self::set_grid`].
    moved_origins: FxHashMap<NodeId, Point<f32>>,
    /// Incremental plans for large eligible `Column` containers.
    column_plans: FxHashMap<NodeId, ColumnPlan>,
}

/// Number of sets in [`LayoutTree::shared`]: 128 sets × 4 ways = 512 cached
/// styles (8 KiB table, lazily allocated on the first non-default style).
const SHARED_SETS: usize = 128;
/// Associativity per set: 4 × 16 bytes = one 64-byte cache line, ordered
/// most-recently-used first.
const SHARED_WAYS: usize = 4;

type SharedSet = [Option<(u64, Rc<Style>)>; SHARED_WAYS];

/// [`LayoutNode::shared_set`] of a style not put in [`LayoutTree::shared`].
const NOT_SHARED: u8 = u8::MAX;
const _: () = assert!(SHARED_SETS <= NOT_SHARED as usize);
/// Restyles in a row to styles no node had after which a node alone in its
/// style keeps the next ones to itself ([`LayoutTree::set_style`]): three,
/// so a node that made a style others then took, or toggles to a style of
/// its own and back (hover), still shares.
const OWN_AFTER: u8 = 3;
/// A node keeping its styles to itself tries [`LayoutTree::shared`] again
/// once in this many restyles, so one that settles on a common style shares
/// it again.
const SHARE_EVERY: u8 = 64;

fn key(node: NodeId) -> usize {
    usize::from(node)
}

/// A node or none in four bytes, where an `Option<NodeId>` takes sixteen:
/// every node keeps its parent's.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Link(u32);

impl Link {
    const NONE: Link = Link(u32::MAX);

    fn to(node: NodeId) -> Self {
        let key = u32::try_from(key(node)).expect("fewer layout nodes than u32::MAX");
        assert!(key != u32::MAX, "fewer layout nodes than u32::MAX");
        Link(key)
    }

    fn get(self) -> Option<NodeId> {
        (self != Link::NONE).then(|| NodeId::from(self.0 as usize))
    }
}

/// A node of the core or none in four bytes, as [`Link`].
#[derive(Clone, Copy, PartialEq, Eq)]
struct Tag(u32);

impl Tag {
    const NONE: Tag = Tag(u32::MAX);

    fn to(key: u32) -> Self {
        debug_assert!(key != u32::MAX, "no node of the core");
        Tag(key)
    }

    fn get(self) -> Option<u32> {
        (self != Tag::NONE).then_some(self.0)
    }
}

/// The content widths of a text that a view in its line is laid out for, in
/// four bytes, as every node has one:
///
/// - below zero, `-0.0` too: all widths from that number on, without its sign
/// - [`Self::ANY`]: all widths
/// - else only that width, `NAN` for a text that has none yet. The last bit says
///   whether it cuts the view, which else has a share of it.
#[derive(Clone, Copy)]
pub(crate) struct Fitted(f32);

impl Fitted {
    /// It is laid out for something else than a text.
    pub(crate) const NEVER: Fitted = Fitted(f32::NEG_INFINITY);

    /// It is the same in any width, so none makes it fit.
    pub(crate) const ANY: Fitted = Fitted(f32::from_bits(0xffc0_0000));

    /// Of a view laid out in `width`, whose content takes `needs` of any that
    /// is no less, or infinitely much: `cut` there, or given a share.
    pub(crate) fn new(width: Option<f32>, needs: f32, cut: bool) -> Self {
        Fitted(if needs.is_finite() {
            -needs.max(0.0)
        } else {
            f32::from_bits(Self::even(width) | cut as u32)
        })
    }

    /// `width` without its last bit, less than any layout tells apart.
    fn even(width: Option<f32>) -> u32 {
        width.unwrap_or(f32::NAN).to_bits() & !1
    }

    /// What the view takes of a text's `width` where it is laid out for that,
    /// infinitely much if it is for no other.
    pub(crate) fn needs_in(self, width: Option<f32>) -> Option<f32> {
        if self.0.is_sign_negative() {
            let needs = -self.0;
            if needs.is_nan() {
                return Some(f32::INFINITY);
            }
            return (needs.is_finite() && width.is_none_or(|w| needs <= w)).then_some(needs);
        }
        (self.0.to_bits() & !1 == Self::even(width)).then_some(f32::INFINITY)
    }

    /// Whether the one width it is laid out for gives it a share.
    pub(crate) fn is_share(self) -> bool {
        self.0.is_sign_positive() && self.0.to_bits() & 1 == 0
    }

    /// Whether the one width it is laid out for cuts it.
    pub(crate) fn cut(self) -> bool {
        self.0.is_sign_positive() && self.0.to_bits() & 1 == 1
    }
}

impl<C> LayoutTree<C> {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        LayoutTree {
            nodes: Slab::with_capacity(capacity),
            dirty_boundaries: Vec::new(),
            grid: None,
            plain: Style::DEFAULT,
            shared: Vec::new(),
            default_style: Rc::new(crate::style::unstyled_layout()),
            replaced: |_| false,
            baseline_nodes: 0,
            colors: Box::default(),
            ratios: false,
            computed: 0,
            lookups: 0,
            moved_origins: FxHashMap::default(),
            column_plans: FxHashMap::default(),
        }
    }

    /// Tells the leaves that are replaced elements by what measures them:
    /// their height gives them a width, and content does not enlarge one past
    /// its `aspectRatio`.
    pub(crate) fn set_replaced(&mut self, replaced: fn(&C) -> bool) {
        self.replaced = replaced;
    }

    /// `style`, shared with nodes styled alike via a bounded 4-way
    /// set-associative cache: rows of a list, cells of a table and runs of
    /// text repeat a bounded set of layout styles.
    pub(crate) fn share(&mut self, style: Style) -> Rc<Style> {
        self.share_in(style).0
    }

    /// [`Self::share`], with the set of [`Self::shared`] the style is in
    /// ([`NOT_SHARED`] for the default style) and whether it was there.
    ///
    /// Inlined, as a call copies the style once more.
    #[inline(always)]
    fn share_in(&mut self, style: Style) -> (Rc<Style>, u8, bool) {
        if *self.default_style == style {
            return (self.default_style.clone(), NOT_SHARED, true);
        }
        let hash = hash_taffy_style(&style);
        if self.shared.is_empty() {
            self.shared = vec![[const { None }; SHARED_WAYS]; SHARED_SETS];
        }
        let index = (hash as usize) & (SHARED_SETS - 1);
        let at = index as u8;
        let set = &mut self.shared[index];
        for i in 0..SHARED_WAYS {
            let Some((h, ref s)) = set[i] else {
                // Entries stay packed at the front of the set, so the first
                // empty slot ends the search.
                let rc = Rc::new(style);
                set[i] = Some((hash, rc.clone()));
                set[..=i].rotate_right(1);
                return (rc, at, false);
            };
            if h == hash && **s == style {
                let rc = s.clone();
                if i > 0 {
                    set[..=i].rotate_right(1);
                }
                return (rc, at, true);
            }
        }
        // Evict the least-recently-used way (at the end) and insert at front.
        let rc = Rc::new(style);
        set[SHARED_WAYS - 1] = Some((hash, rc.clone()));
        set.rotate_right(1);
        (rc, at, false)
    }

    /// Whether `node` is the only node with its style, letting go of the
    /// cache's hold on it.
    fn own_style(&mut self, node: NodeId) -> bool {
        let n = &mut self.nodes[key(node)];
        match Rc::strong_count(&n.style) {
            1 => true,
            2 if n.shared_set != NOT_SHARED => {
                let set = &mut self.shared[n.shared_set as usize];
                let Some(i) = set
                    .iter()
                    .position(|e| e.as_ref().is_some_and(|(_, s)| Rc::ptr_eq(s, &n.style)))
                else {
                    // Evicted: the other holder is another node.
                    return false;
                };
                // Keep the entries packed at the front of the set.
                set[i] = None;
                set[i..].rotate_left(1);
                n.shared_set = NOT_SHARED;
                true
            }
            _ => false,
        }
    }

    fn insert(&mut self, style: Style, context: Option<C>, children: &[NodeId]) -> NodeId {
        if has_baseline(&style) {
            self.baseline_nodes += 1;
        }
        self.ratios |= style.aspect_ratio.is_some();
        let (style, shared_set, _) = self.share_in(style);
        let mut node = LayoutNode::new(style, context);
        node.shared_set = shared_set;
        node.children = children.to_vec();
        let id = NodeId::from(self.nodes.insert(node));
        for &child in children {
            self.nodes[key(child)].parent = Link::to(id);
            self.placed(child);
        }
        if !children.is_empty() && self.baseline_nodes > 0 {
            self.sync_children_aligned(id);
        }
        id
    }

    /// A new detached node using [`Self::default_style`] without scanning [`Self::shared`].
    pub(crate) fn new_default_leaf(&mut self, context: Option<C>) -> NodeId {
        debug_assert!(!has_baseline(&self.default_style));
        let node = LayoutNode::new(self.default_style.clone(), context);
        NodeId::from(self.nodes.insert(node))
    }

    /// A new detached node.
    pub(crate) fn new_leaf(&mut self, style: Style) -> NodeId {
        self.insert(style, None, &[])
    }

    /// A new detached node measured with `context`.
    pub(crate) fn new_leaf_with_context(&mut self, style: Style, context: C) -> NodeId {
        self.insert(style, Some(context), &[])
    }

    /// A new detached node holding `children` (detached nodes).
    pub(crate) fn new_with_children(&mut self, style: Style, children: &[NodeId]) -> NodeId {
        self.insert(style, None, children)
    }

    /// The Cell grid of a terminal surface, if it is one.
    pub(crate) fn grid(&self) -> Option<Grid> {
        self.grid.filter(|_| Grid::SUPPORTED)
    }

    /// Whether `node`'s last layout in a terminal laid it out as its
    /// accessibility label in place of its content (an icon button whose
    /// icon is left out), and how; `No` off a terminal.
    pub(crate) fn labelled(&self, node: NodeId) -> terminal_layout::Labelled {
        if self.grid().is_some() {
            self.nodes[key(node)]
                .terminal
                .as_ref()
                .map_or(terminal_layout::Labelled::No, |t| t.labelled)
        } else {
            terminal_layout::Labelled::No
        }
    }

    /// Lays out in a terminal's Cells from now on ([`terminal_layout`]),
    /// or in points with `None`: every node is laid out again. Returns
    /// whether it changed.
    pub(crate) fn set_grid(&mut self, grid: Option<Grid>) -> bool {
        if self.grid == grid {
            return false;
        }
        self.grid = grid;
        self.colors.taken_out.clear();
        for (_, n) in self.nodes.iter_mut() {
            n.clear_cache();
            n.marks &= !(mark::TAKEN_OUT | mark::ROOT);
            n.stale = Stale::Dirty;
            n.last = None;
        }
        self.moved_origins.clear();
        self.column_plans.clear();
        true
    }

    /// The room a list laid out in a terminal leaves its scroll bar across
    /// its cells, in points: a column (a row when horizontal) when it shows
    /// its indicator, as a scroll view's content does
    /// ([`terminal_layout::bar_room`]); none elsewhere.
    pub(crate) fn list_bar_room(&self, node: NodeId, horizontal: bool) -> f32 {
        let Some(grid) = self.grid() else {
            return 0.0;
        };
        let n = &self.nodes[key(node)];
        let own = n.unrounded;
        let parent = n.parent.get().map(|p| {
            let p = &self.nodes[key(p)];
            (p.insets(), p.unrounded.size.width)
        });
        terminal_layout::list_bar_room(n.role(), own, parent, horizontal, grid)
    }

    /// What the core knows of `node` (`Core::grid_role`): in a terminal a
    /// control has no border and what a terminal cannot show is left out.
    /// Returns whether its layout changed.
    pub(crate) fn set_role(&mut self, node: NodeId, role: Role) -> bool {
        if !Grid::SUPPORTED {
            return false;
        }
        let n = &mut self.nodes[key(node)];
        let old = n.role();
        if old == role {
            return false;
        }
        n.role = role;
        // A new one may hold a box that was laid out elsewhere.
        let (laid_out, empty) = (n.last.is_some(), n.children.is_empty());
        if old.fill != role.fill {
            self.add_fill(role.fill);
            self.drop_fill(old.fill);
        }
        let Some(grid) = self.grid() else {
            return false;
        };
        if !laid_out && empty {
            self.role_changed(node, false);
            return true;
        }
        let behind = self.backdrop(node).unwrap_or(grid.page);
        let recolored = Role {
            fill: role.fill,
            border_color: role.border_color,
            ..old
        };
        let look = |role| terminal_layout::look(role, &self.nodes[key(node)].style, behind);
        let (looked, looks) = (look(old), look(role));
        let mut changed = !laid_out || recolored != role || self.moved_by(node, looked, looks);
        if changed {
            let surface_only = laid_out && recolored == role && looked.but_for_surface(looks);
            self.role_changed(node, surface_only);
        }
        // An opaque fill is what the boxes in it are told apart from.
        let under = |fill| match terminal_layout::opaque(fill) {
            true => fill,
            false => behind,
        };
        let (was, now) = (under(old.fill), under(role.fill));
        if was != now {
            changed |= self.backdrop_changed(node, was, now);
        }
        changed
    }

    /// Counts a node's fill among [`Colors::fills`].
    fn add_fill(&mut self, fill: Color) {
        if !fill.is_transparent() {
            *self.colors.fills.entry(fill.0).or_default() += 1;
        }
    }

    /// Takes a node's fill out of [`Colors::fills`].
    fn drop_fill(&mut self, fill: Color) {
        if !fill.is_transparent()
            && let Entry::Occupied(mut nodes) = self.colors.fills.entry(fill.0)
        {
            *nodes.get_mut() -= 1;
            if *nodes.get() == 0 {
                nodes.remove();
            }
        }
    }

    /// `node` is to be laid out again for its role. A role decides its
    /// parent's borders too (a box of text). `surface_only`: it only became a
    /// surface or stopped being one, so it keeps its layouts as the other.
    fn role_changed(&mut self, node: NodeId, surface_only: bool) {
        let parent = self.nodes[key(node)].parent.get();
        if surface_only && let Some(parent) = parent {
            self.nodes[key(node)].marks ^= mark::OTHER_SURFACE;
            self.mark_stale(node);
            self.mark_dirty(parent);
            return;
        }
        self.mark_dirty(parent.unwrap_or(node));
        self.mark_dirty(node);
    }

    /// Whether `node`, laid out as it looked, may lie elsewhere, or a box in it
    /// or next to it, as it looks now. Most boxes do not by being a surface
    /// (a table's rows over another page): one of no insets that finds no line
    /// to reach.
    fn moved_by(&self, node: NodeId, looked: Look, looks: Look) -> bool {
        if looked == looks {
            return false;
        }
        let n = &self.nodes[key(node)];
        !looked.but_for_surface(looks)
            || terminal_layout::surface_moves(n.role(), &n.style)
            || n.cache.places().any(Around::has_edge)
            || self.near_line(node)
            || n.children.iter().any(|&child| {
                let n = self.nodes.get(key(self.laid_out(child)));
                n.is_some_and(|n| n.role().control)
            })
            || (self.layout_parent(node)).is_some_and(|parent| self.reads_surfaces(parent))
    }

    /// Whether a box around `node` has a line it may reach as a band: what its
    /// own layouts do not read.
    fn near_line(&self, node: NodeId) -> bool {
        let mut at = node;
        while let Some(parent) = self.layout_parent(at) {
            let n = &self.nodes[key(parent)];
            if let Some(line) = n.insets().line(&n.style) {
                return line;
            }
            at = parent;
        }
        // Where it is put next is not known yet.
        self.nodes[key(at)].marks & mark::TAKEN_OUT != 0
    }

    /// Whether `node` is laid out by which of its children are surfaces: in a
    /// row, or where it may reach a line, as a row of bands does.
    fn reads_surfaces(&self, node: NodeId) -> bool {
        let n = &self.nodes[key(node)];
        is_row(n.style.flex_direction) || n.cache.places().any(Around::has_edge)
    }

    /// The boxes in `node` lie over the color `now` instead of `was`, up to
    /// those over another opaque fill: the ones that look otherwise there
    /// are to be laid out again. Returns whether any is.
    fn backdrop_changed(&mut self, node: NodeId, was: Color, now: Color) -> bool {
        let mut changed = Vec::new();
        let mut around = vec![node];
        // The rows of a table have few fills: the last answer is most
        // often the next one's too.
        let mut last = None;
        let mut seen = 0;
        while let Some(parent) = around.pop() {
            // Many boxes have few fills: none is looked at if none of these
            // looks otherwise.
            let few = seen < MANY_BOXES;
            seen += self.nodes[key(parent)].children.len();
            if few && seen >= MANY_BOXES && !self.fills_change(was, now) {
                return false;
            }
            for &child in &self.nodes[key(parent)].children {
                // One detached waits among them ([`Self::flush_detached`]).
                let Some(n) = self.nodes.get(key(child)) else {
                    continue;
                };
                if n.parent.get() != Some(parent) {
                    continue;
                }
                let role = n.role();
                if !role.fill.is_transparent() {
                    let asked = (role.fill, terminal_layout::dot(role, &n.style));
                    let (looked, looks) = match last {
                        Some((of, looks)) if of == asked => looks,
                        _ => {
                            let look = |over| terminal_layout::look(role, &n.style, over);
                            (look(was), look(now))
                        }
                    };
                    last = Some((asked, (looked, looks)));
                    if looked != looks && self.moved_by(child, looked, looks) {
                        changed.push((child, looked.but_for_surface(looks)));
                    }
                }
                if !terminal_layout::opaque(role.fill) && !n.children.is_empty() {
                    around.push(child);
                }
            }
        }
        for &(node, surface_only) in &changed {
            self.role_changed(node, surface_only);
        }
        !changed.is_empty()
    }

    /// Whether a box with one of the tree's fills may look otherwise over
    /// `now` than over `was`: not told of more than [`MANY_FILLS`].
    fn fills_change(&self, was: Color, now: Color) -> bool {
        // Alone in its fill, the box that is `now` lies over none. The page is
        // no box.
        let page = self.grid().is_some_and(|grid| grid.page == now);
        self.colors.fills.len() > MANY_FILLS
            || (self.colors.fills.iter()).any(|(&fill, &nodes)| {
                (fill != now.0 || nodes > 1 || page)
                    && !terminal_layout::looks_the_same(Color(fill), was, now)
            })
    }

    /// The nearest opaque fill around `node`, or around where the node it is
    /// in was taken out.
    fn backdrop(&self, node: NodeId) -> Option<Color> {
        let mut at = node;
        while let Some(parent) = self.parent(at) {
            let fill = self.nodes[key(parent)].role().fill;
            if terminal_layout::opaque(fill) {
                return Some(fill);
            }
            at = parent;
        }
        self.left(at)?.behind
    }

    /// The nearest opaque fill from `node` outwards.
    fn behind_children(&self, node: NodeId) -> Option<Color> {
        let fill = self.nodes[key(node)].role().fill;
        if terminal_layout::opaque(fill) {
            return Some(fill);
        }
        self.backdrop(node)
    }

    /// What `node` left where it was taken out.
    fn left(&self, node: NodeId) -> Option<Left> {
        let at = usize::from(self.nodes[key(node)].marks >> mark::TAKEN_OUT.trailing_zeros());
        let (left, _) = self.colors.taken_out.get(at.checked_sub(1)?)?;
        Some(*left)
    }

    /// Notes what `node` left, in place of what it did before. Returns false
    /// where there is no room for it.
    fn set_left(&mut self, node: NodeId, left: Option<Left>) -> bool {
        const SHIFT: u32 = mark::TAKEN_OUT.trailing_zeros();
        const MOST: usize = (mark::TAKEN_OUT >> SHIFT) as usize;
        let marks = &mut self.nodes[key(node)].marks;
        let before = usize::from(*marks >> SHIFT);
        *marks &= !mark::TAKEN_OUT;
        if let Some((_, nodes)) = before
            .checked_sub(1)
            .and_then(|at| self.colors.taken_out.get_mut(at))
        {
            *nodes -= 1;
        }
        let Some(left) = left else {
            return true;
        };
        let mut free = None;
        for (at, (other, nodes)) in self.colors.taken_out.iter().enumerate() {
            if *nodes > 0 && *other == left {
                free = Some(at);
                break;
            }
            if *nodes == 0 {
                free = Some(at);
            }
        }
        let at = free.unwrap_or(self.colors.taken_out.len());
        if at == MOST {
            return false;
        }
        if at == self.colors.taken_out.len() {
            self.colors.taken_out.push((left, 0));
        }
        let (other, nodes) = &mut self.colors.taken_out[at];
        *other = left;
        *nodes += 1;
        *marks |= (at as u8 + 1) << SHIFT;
        true
    }

    /// The widths of a text that `node` is laid out for, none while it is
    /// [`Self::dirty`].
    #[inline]
    pub(crate) fn fitted(&self, node: NodeId) -> Option<Fitted> {
        let n = &self.nodes[key(node)];
        (!n.cache.is_empty()).then_some(n.fitted)
    }

    /// Notes them for `node` once it is laid out, and returns its
    /// [`Self::unrounded_layout`].
    #[inline]
    pub(crate) fn set_fitted(&mut self, node: NodeId, fitted: Fitted) -> &Layout {
        let n = &mut self.nodes[key(node)];
        n.fitted = fitted;
        &n.unrounded
    }

    /// `node` is about to be taken out of `parent`: notes what it leaves, if it
    /// or a node in it may have been laid out there.
    fn note_taken_out(&mut self, node: NodeId, parent: NodeId) {
        let n = &self.nodes[key(node)];
        if self.grid().is_none() || (n.last.is_none() && n.children.is_empty()) {
            return;
        }
        let left = Left {
            behind: self.behind_children(parent),
            lies: terminal_layout::lies(&n.style, &self.nodes[key(parent)].style),
        };
        if !self.set_left(node, Some(left)) {
            self.forget_layouts(node);
        }
    }

    /// `node` is in another one now. In a terminal its layouts read more of
    /// that than they are cached by: how it lays its children out, and the
    /// color behind them, which the boxes in them read too. Those that would
    /// be others here go.
    fn placed(&mut self, node: NodeId) {
        let Some(grid) = self.grid() else {
            return;
        };
        let n = &mut self.nodes[key(node)];
        let Some(to) = n.parent.get() else {
            return;
        };
        let root = n.marks & mark::ROOT != 0;
        n.marks &= !mark::ROOT;
        let laid_out = root || n.last.is_some();
        let Some(left) = self.left(node) else {
            // Laid out in one that is gone, or as a root.
            if laid_out {
                self.forget_layouts(node);
            }
            return;
        };
        self.set_left(node, None);
        // What it is in may be new, and be put in another one only now: then
        // what it has in it was laid out over the page.
        let mut top = to;
        while let Some(parent) = self.parent(top) {
            top = parent;
        }
        let n = &self.nodes[key(top)];
        if n.marks & (mark::TAKEN_OUT | mark::ROOT) == 0
            && (n.last.is_some() || !self.set_left(top, Some(Left::default())))
        {
            // Not known either.
            self.forget_layouts(top);
            self.set_left(top, Some(Left::default()));
            return;
        }
        let was = left.behind.unwrap_or(grid.page);
        let now = self.behind_children(to).unwrap_or(grid.page);
        let lies = terminal_layout::lies(&self.nodes[key(node)].style, &self.nodes[key(to)].style);
        let node = self.laid_out(node);
        let n = &self.nodes[key(node)];
        let role = n.role();
        let look = |behind| terminal_layout::look(role, &n.style, behind);
        if terminal_layout::reads_siblings(role, &n.style)
            || left.lies.scrolled != lies.scrolled
            || (left.lies.spans != lies.spans && n.cache.places().any(Around::has_edge))
            || (was != now && self.moved_by(node, look(was), look(now)))
        {
            self.nodes[key(node)].clear_cache();
        }
        if was != now && !terminal_layout::opaque(role.fill) {
            self.backdrop_changed(node, was, now);
        }
    }

    /// Clears the cached layouts of `node` and all in it.
    fn forget_layouts(&mut self, node: NodeId) {
        let mut nodes = vec![node];
        while let Some(node) = nodes.pop() {
            if let Some(n) = self.nodes.get_mut(key(node)) {
                n.clear_cache();
                nodes.extend_from_slice(&n.children);
            }
        }
    }

    /// Records that `node` lays out the core's node `tag`.
    pub(crate) fn set_tag(&mut self, node: NodeId, tag: u32) {
        self.nodes[key(node)].tag = Tag::to(tag);
    }

    /// Frees `node`, detaching it from its parent; its children are left
    /// without one.
    pub(crate) fn remove(&mut self, node: NodeId) {
        if let Some(parent) = self.nodes[key(node)].parent.get()
            && !self.nodes[key(parent)].detached_children
        {
            // Once, as in `remove_child`: a child is in its parent once.
            let children = &mut self.nodes[key(parent)].children;
            if children.last() == Some(&node) {
                children.pop();
            } else if let Some((at, _)) = super::position_from_ends(children, &node) {
                children.remove(at);
            }
            if self.baseline_nodes > 0 && self.through(parent) {
                self.sync_children_aligned(parent);
            }
            self.mark_dirty(parent);
        }
        if self.nodes[key(node)].queued {
            self.dirty_boundaries.retain(|&b| b != node);
        }
        self.moved_origins.remove(&node);
        self.column_plans.remove(&node);
        let link = Link::to(node);
        if self.nodes[key(node)].marks & mark::TAKEN_OUT != 0 {
            self.set_left(node, None);
        }
        let removed = self.nodes.remove(key(node));
        self.drop_fill(removed.role.fill);
        if has_baseline(&removed.style) {
            self.baseline_nodes -= 1;
        }
        for child in removed.children {
            let Some(child_node) = self.nodes.get_mut(key(child)) else {
                continue;
            };
            if child_node.parent != link {
                continue;
            }
            child_node.parent = Link::NONE;
            if child_node.aligned == Aligned::Baseline
                || (self.baseline_nodes > 0 && self.through(child))
            {
                self.sync_aligned(child);
            }
        }
    }

    /// Whether `node` is out of the layout: `display: none`, or left out
    /// in a terminal ([`terminal_layout::LeftOut`]).
    pub(crate) fn displays_none(&self, node: NodeId) -> bool {
        let n = &self.nodes[key(node)];
        n.style.display == Display::None
            || (self.grid().is_some() && terminal_layout::left_out(&n.style, n.role().left_out))
    }

    /// `node`'s style.
    pub(crate) fn style(&self, node: NodeId) -> &Style {
        &self.nodes[key(node)].style
    }

    /// Records that `cell`, laid out apart (a root), is a row of `list`: in
    /// a terminal it keeps the padding its list's box reached across (a
    /// select's options in their popup's panel). Its cache is cleared when
    /// that changes.
    pub(crate) fn set_host(&mut self, cell: NodeId, list: NodeId) {
        let n = &mut self.nodes[key(cell)];
        if n.host != Link::to(list) {
            n.host = Link::to(list);
            n.clear_cache();
        }
    }

    /// Records that `node` holds the app's JSX in a Rust component's tree:
    /// unstyled and holding one node, it is laid out through (the module's
    /// docs).
    pub(crate) fn set_holder(&mut self, node: NodeId) {
        let n = &mut self.nodes[key(node)];
        if n.holder {
            return;
        }
        n.holder = true;
        n.unstyled = unstyled(&n.style);
        n.clear_cache();
        if self.baseline_nodes > 0 && self.through(node) {
            self.sync_children_aligned(node);
        }
        if let Some(parent) = self.nodes[key(node)].parent.get() {
            self.mark_dirty_from(parent, Some(node));
        }
    }

    /// Sizes the main axis of `node`, a flex container, from its items'
    /// largest flex fraction where its content gives that size
    /// ([`crate::Prop::IntrinsicFlexFraction`], [`flex_fraction_size`]).
    /// Returns whether that changed.
    pub(crate) fn set_flex_fraction(&mut self, node: NodeId, on: bool) -> bool {
        let n = &mut self.nodes[key(node)];
        if (n.marks & mark::FLEX_FRACTION != 0) == on {
            return false;
        }
        n.marks ^= mark::FLEX_FRACTION;
        self.mark_dirty(node);
        true
    }

    /// Keeps `node` a box of its own ([`mark::BOXED`]) even while it is a holder
    /// that nothing styles and holds one node: a component's root whose
    /// one child is its own and fills it (`flex: 1`), which laid out in the
    /// root's place would fill the root's parent instead
    /// ([`crate::Prop::OwnBox`]). Returns whether that changed.
    pub(crate) fn set_boxed(&mut self, node: NodeId, boxed: bool) -> bool {
        if (self.nodes[key(node)].marks & mark::BOXED != 0) == boxed {
            return false;
        }
        let was_through = self.baseline_nodes > 0 && self.through(node);
        let n = &mut self.nodes[key(node)];
        n.marks ^= mark::BOXED;
        n.clear_cache();
        let parent = n.parent.get();
        if self.baseline_nodes > 0 && was_through != self.through(node) {
            self.sync_children_aligned(node);
        }
        if let Some(parent) = parent {
            self.mark_dirty(parent);
        }
        true
    }

    /// Computes whether `node`'s first baseline can be read by an ancestor's
    /// baseline alignment from its [`Self::layout_parent`]: `node` is in flow
    /// and displayed, and either that parent aligns it by `baseline` in a flex
    /// row or grid container, or that parent's own baseline is read further up
    /// without layout containment suppressing propagation.
    fn compute_aligned(&self, node: NodeId) -> Aligned {
        if self.baseline_nodes == 0 {
            return Aligned::Edges;
        }
        let Some(parent) = self.layout_parent(node) else {
            return Aligned::Edges;
        };
        let child_style = &self.nodes[key(node)].style;
        if child_style.position.is_out_of_flow() || child_style.display == Display::None {
            return Aligned::Edges;
        }
        let parent_node = &self.nodes[key(parent)];
        let parent_style = &parent_node.style;
        let align = child_style.align_self.unwrap_or(parent_style.align_items);
        if aligns_items_by_baseline(parent_style) && is_baseline(align) {
            return Aligned::Baseline;
        }
        if parent_style.contain.suppresses_baseline() {
            return Aligned::Edges;
        }
        parent_node.aligned
    }

    /// Updates `node`'s [`LayoutNode::aligned`] and propagates any change down
    /// its children, clearing cached layouts only for nodes entering
    /// [`Aligned::Baseline`] (whose cached [`Aligned::Edges`] layouts had no
    /// first baseline). Returns whether `node`'s children were synced.
    fn sync_aligned(&mut self, node: NodeId) -> bool {
        let next = self.compute_aligned(node);
        let prev = std::mem::replace(&mut self.nodes[key(node)].aligned, next);
        if prev != next {
            if next == Aligned::Baseline {
                self.nodes[key(node)].clear_cache();
            }
            self.sync_children_aligned(node);
            true
        } else if self.through(node) {
            // A pass-through holder's own style has no `align-self`, while the
            // child laid out in its place may: reach past the holder even when
            // the holder's own `aligned` stayed `Edges`.
            self.sync_children_aligned(node);
            true
        } else {
            false
        }
    }

    fn sync_children_aligned(&mut self, parent: NodeId) {
        if self.nodes[key(parent)].detached_children {
            self.flush_detached(parent);
        }
        let len = self.nodes[key(parent)].children.len();
        for i in 0..len {
            let child = self.nodes[key(parent)].children[i];
            self.sync_aligned(child);
        }
    }

    /// How many layout nodes there are.
    #[cfg(test)]
    pub(crate) fn node_count(&self) -> usize {
        self.nodes.len()
    }

    #[cfg(test)]
    pub(crate) fn assert_aligned_invariants(&self) {
        let expected_count = self
            .nodes
            .iter()
            .filter(|(_, n)| has_baseline(&n.style))
            .count();
        assert_eq!(
            self.baseline_nodes as usize, expected_count,
            "baseline_nodes drift"
        );
        for (idx, n) in self.nodes.iter() {
            let id = NodeId::from(idx);
            let mut expected = Aligned::Edges;
            let mut cur = id;
            while let Some(parent) = self.layout_parent(cur) {
                let child_style = &self.nodes[key(cur)].style;
                if child_style.position.is_out_of_flow() || child_style.display == Display::None {
                    break;
                }
                let parent_style = &self.nodes[key(parent)].style;
                let align = child_style.align_self.unwrap_or(parent_style.align_items);
                if aligns_items_by_baseline(parent_style) && is_baseline(align) {
                    expected = Aligned::Baseline;
                    break;
                }
                if parent_style.contain.suppresses_baseline() {
                    break;
                }
                cur = parent;
            }
            assert_eq!(n.aligned, expected, "aligned mismatch on layout node {idx}");
        }
    }

    /// Whether `node` is a holder laid out through: what its parent lays
    /// out in its place is its one child.
    fn through(&self, node: NodeId) -> bool {
        let n = &self.nodes[key(node)];
        n.holder && n.unstyled && n.marks & mark::BOXED == 0 && n.children.len() == 1
    }

    /// What is laid out in `node`'s place: `node`, or the node the holders
    /// it is are laid out through.
    fn laid_out(&self, mut node: NodeId) -> NodeId {
        while self.through(node) {
            node = self.nodes[key(node)].children[0];
        }
        node
    }

    /// The node whose layout lays `node` out: its parent, above the holders
    /// laid out through.
    fn layout_parent(&self, node: NodeId) -> Option<NodeId> {
        let mut parent = self.nodes[key(node)].parent.get()?;
        while self.through(parent) {
            parent = self.nodes[key(parent)].parent.get()?;
        }
        Some(parent)
    }

    /// Replaces `node`'s style: its own size may change, so its parent is
    /// laid out again (whether it is a boundary or not). The style it has
    /// already changes nothing (a restyle that only changed colors), and
    /// no layout is needed for it: returns whether the style changed.
    /// A node whose last [`OWN_AFTER`] restyles were to styles no node had,
    /// and that is alone in its style, keeps the new one to itself: a node
    /// restyled every frame (an animated `left`) would otherwise hash each
    /// style and evict a shared one from [`Self::shared`] for a style no
    /// other node will have.
    pub(crate) fn set_style(&mut self, node: NodeId, style: Style) -> bool {
        let n = &self.nodes[key(node)];
        if *n.style == style {
            return false;
        }
        let misses = n.misses;
        let (style, shared_set, misses) = if (OWN_AFTER..SHARE_EVERY).contains(&misses)
            && self.own_style(node)
            && *self.default_style != style
        {
            (Rc::new(style), NOT_SHARED, misses + 1)
        } else {
            let (style, set, hit) = self.share_in(style);
            let misses = match (hit, misses) {
                (true, _) => 0,
                (false, SHARE_EVERY..) => OWN_AFTER,
                (false, m) => m + 1,
            };
            (style, set, misses)
        };
        self.apply_shared_style(node, style);
        let n = &mut self.nodes[key(node)];
        n.shared_set = shared_set;
        n.misses = misses;
        true
    }

    /// Lays `node` out in `direction`. Its style is not compared with the
    /// new one, as in [`Self::set_style`]: they differ there alone.
    pub(crate) fn set_direction(&mut self, node: NodeId, direction: taffy::Direction) {
        let style = &self.nodes[key(node)].style;
        if style.direction != direction {
            let mut style = Style::clone(style);
            style.direction = direction;
            let (style, shared_set, _) = self.share_in(style);
            self.apply_shared_style(node, style);
            self.nodes[key(node)].shared_set = shared_set;
        }
    }

    /// Replaces `node`'s style with an already-shared `Rc<Style>`, fast-pathing
    /// pointer equality and skipping `Self::shared` scans.
    pub(crate) fn set_style_shared(&mut self, node: NodeId, style: Rc<Style>) -> bool {
        let current = &self.nodes[key(node)].style;
        if Rc::ptr_eq(current, &style) || **current == *style {
            return false;
        }
        self.apply_shared_style(node, style);
        let n = &mut self.nodes[key(node)];
        n.shared_set = NOT_SHARED;
        n.misses = 0;
        true
    }

    fn apply_shared_style(&mut self, node: NodeId, style: Rc<Style>) {
        self.mark_stale(node);
        if !self.column_plans.is_empty() {
            self.column_plans.remove(&node);
        }
        let was_through = self.through(node);
        let (had_baseline, has_baseline_now, new_unstyled, children_baseline_changed) = {
            let n = &self.nodes[key(node)];
            let old = &n.style;
            let had = has_baseline(old);
            let has = has_baseline(&style);
            let new_unstyled = n.holder && unstyled(&style);
            let children_changed = if self.baseline_nodes > 0 || has {
                aligns_items_by_baseline(old) != aligns_items_by_baseline(&style)
                    || is_baseline(old.align_items) != is_baseline(style.align_items)
                    || old.contain.suppresses_baseline() != style.contain.suppresses_baseline()
            } else {
                false
            };
            (had, has, new_unstyled, children_changed)
        };
        if has_baseline_now && !had_baseline {
            self.baseline_nodes += 1;
        } else if had_baseline && !has_baseline_now {
            self.baseline_nodes -= 1;
        }
        let n = &mut self.nodes[key(node)];
        if n.holder {
            n.unstyled = new_unstyled;
        }
        n.reads_parent = reads_parent(&style);
        self.ratios |= style.aspect_ratio.is_some();
        n.style = style;
        n.clear_cache();
        if self.baseline_nodes > 0 || had_baseline {
            let synced_children = self.sync_aligned(node);
            if !synced_children && (children_baseline_changed || was_through != self.through(node))
            {
                self.sync_children_aligned(node);
            }
        }
        if let Some(parent) = self.nodes[key(node)].parent.get() {
            self.mark_dirty_from(parent, Some(node));
        }
    }

    /// Replaces what measures `node`.
    pub(crate) fn set_node_context(&mut self, node: NodeId, context: Option<C>) {
        let n = &mut self.nodes[key(node)];
        match (&mut n.context, context) {
            // Kept where it is: a leaf's context changes with its content.
            (Some(old), Some(new)) => **old = new,
            (old, new) => *old = new.map(Box::new),
        }
        self.mark_dirty(node);
    }

    pub(crate) fn get_node_context(&self, node: NodeId) -> Option<&C> {
        self.nodes[key(node)].context.as_deref()
    }

    pub(crate) fn get_node_context_mut(&mut self, node: NodeId) -> Option<&mut C> {
        self.nodes[key(node)].context.as_deref_mut()
    }

    pub(crate) fn try_get_node_context_mut(&mut self, node: NodeId) -> Option<&mut C> {
        self.nodes.get_mut(key(node))?.context.as_deref_mut()
    }

    pub(crate) fn parent(&self, node: NodeId) -> Option<NodeId> {
        self.nodes[key(node)].parent.get()
    }

    /// How many children `node` has.
    pub(crate) fn children_len(&self, node: NodeId) -> usize {
        debug_assert!(!self.nodes[key(node)].detached_children);
        self.nodes[key(node)].children.len()
    }

    /// `node`'s children, in order.
    pub(crate) fn children(&self, node: NodeId) -> &[NodeId] {
        debug_assert!(!self.nodes[key(node)].detached_children);
        &self.nodes[key(node)].children
    }

    /// Appends `child` (detached) to `parent`'s children.
    pub(crate) fn add_child(&mut self, parent: NodeId, child: NodeId) {
        self.flush_detached(parent);
        let index = self.nodes[key(parent)].children.len();
        self.insert_child_at_index(parent, index, child);
    }

    /// Inserts `child` (detached) into `parent` at `index`.
    pub(crate) fn insert_child_at_index(&mut self, parent: NodeId, index: usize, child: NodeId) {
        self.flush_detached(parent);
        let was_through = self.baseline_nodes > 0 && self.through(parent);
        self.nodes[key(child)].parent = Link::to(parent);
        self.nodes[key(parent)].children.insert(index, child);
        if self.baseline_nodes > 0 {
            if was_through {
                self.sync_children_aligned(parent);
            } else {
                self.sync_aligned(child);
            }
        }
        self.column_plans.remove(&parent);
        self.mark_dirty(parent);
        self.mark_stale(child);
        self.placed(child);
    }

    /// Replaces `old_child` at `index` in `parent` with detached `new_child`
    /// in place without shifting `parent`'s children vector.
    pub(crate) fn replace_child_at_index(
        &mut self,
        parent: NodeId,
        index: usize,
        old_child: NodeId,
        new_child: NodeId,
    ) {
        debug_assert!(!self.nodes[key(parent)].detached_children);
        debug_assert_eq!(self.nodes[key(parent)].children[index], old_child);
        let was_through = self.baseline_nodes > 0 && self.through(parent);
        self.note_taken_out(old_child, parent);
        self.nodes[key(old_child)].parent = Link::NONE;
        self.nodes[key(new_child)].parent = Link::to(parent);
        self.nodes[key(parent)].children[index] = new_child;
        if self.nodes[key(old_child)].aligned == Aligned::Baseline
            || (self.baseline_nodes > 0 && self.through(old_child))
        {
            self.sync_aligned(old_child);
        }
        if self.baseline_nodes > 0 {
            if was_through || self.through(parent) {
                self.sync_children_aligned(parent);
            } else {
                self.sync_aligned(new_child);
            }
        }
        self.column_plans.remove(&parent);
        self.mark_dirty(parent);
        self.mark_stale(new_child);
        self.placed(new_child);
    }

    /// Replaces `parent`'s children with `children`, already the ones it
    /// has in another order plus detached ones joining it. One dirty mark
    /// covers the reorder; the children joining it are made stale as they
    /// are placed.
    pub(crate) fn replace_children(&mut self, parent: NodeId, children: &[NodeId]) {
        let mut joining = Vec::new();
        let terminal = self.grid().is_some();
        for &child in children {
            let link = &mut self.nodes[key(child)].parent;
            if terminal && *link != Link::to(parent) {
                joining.push(child);
            }
            *link = Link::to(parent);
        }
        let node = &mut self.nodes[key(parent)];
        node.detached_children = false;
        node.children.clear();
        node.children.extend_from_slice(children);
        // The children joining it were detached, aligned by their edges; and
        // a new child count can start or stop `parent` being laid out
        // through, which moves its children's layout parent. Syncing every
        // child covers both, as `insert_child_at_index` does one at a time.
        if self.baseline_nodes > 0 {
            self.sync_children_aligned(parent);
        }
        self.column_plans.remove(&parent);
        self.mark_dirty(parent);
        for child in joining {
            self.placed(child);
        }
    }

    /// Detaches `child` from `parent`.
    pub(crate) fn remove_child(&mut self, parent: NodeId, child: NodeId) {
        if self.nodes[key(parent)].detached_children {
            self.detach_child_deferred(parent, child);
            return;
        }
        // Once: a child is in its parent once. Check the tail first (reverse
        // removals pop in O(1)) and otherwise search from both ends.
        let children = &mut self.nodes[key(parent)].children;
        if children.last() == Some(&child) {
            children.pop();
        } else if let Some((at, _)) = super::position_from_ends(children, &child) {
            children.remove(at);
        }
        self.note_taken_out(child, parent);
        self.nodes[key(child)].parent = Link::NONE;
        if self.nodes[key(child)].aligned == Aligned::Baseline
            || (self.baseline_nodes > 0 && self.through(child))
        {
            self.sync_aligned(child);
        }
        if self.baseline_nodes > 0 && self.through(parent) {
            self.sync_children_aligned(parent);
        }
        self.column_plans.remove(&parent);
        self.mark_dirty(parent);
    }

    /// Detaches `child` from `parent` without shifting `parent`'s children
    /// vector yet: [`Self::flush_detached`] compacts all detached children in
    /// one linear pass before anything reads `parent`'s children.
    pub(crate) fn detach_child_deferred(&mut self, parent: NodeId, child: NodeId) {
        self.note_taken_out(child, parent);
        self.nodes[key(child)].parent = Link::NONE;
        if self.nodes[key(child)].aligned == Aligned::Baseline
            || (self.baseline_nodes > 0 && self.through(child))
        {
            self.sync_aligned(child);
        }
        let parent_node = &mut self.nodes[key(parent)];
        if !parent_node.detached_children {
            parent_node.detached_children = true;
            self.column_plans.remove(&parent);
            self.mark_dirty(parent);
        }
    }

    /// Compacts `parent`'s children vector after deferred detaches.
    pub(crate) fn flush_detached(&mut self, parent: NodeId) {
        if !self.nodes[key(parent)].detached_children {
            return;
        }
        self.nodes[key(parent)].detached_children = false;
        let link = Link::to(parent);
        let mut children = std::mem::take(&mut self.nodes[key(parent)].children);
        children.retain(|&c| self.nodes.get(key(c)).is_some_and(|n| n.parent == link));
        self.nodes[key(parent)].children = children;
        if self.baseline_nodes > 0 && self.through(parent) {
            self.sync_children_aligned(parent);
        }
        self.column_plans.remove(&parent);
        self.mark_dirty(parent);
    }

    /// Something in `node` changed (its children, what measures it):
    /// clears the cached layouts of `node` and of every node above it up to
    /// the root (never stopping at a node whose cache is already empty: see
    /// the module's docs), or up to the first boundary on the way, `node`
    /// included, which is queued to be laid out again on its own.
    pub(crate) fn mark_dirty(&mut self, node: NodeId) {
        self.mark_dirty_from(node, None);
    }

    fn mark_dirty_from(&mut self, node: NodeId, mut prev: Option<NodeId>) {
        if prev.is_none() {
            self.mark_stale(node);
            if !self.column_plans.is_empty() {
                self.column_plans.remove(&node);
            }
        } else {
            self.mark_stale(node);
        }
        let mut at = Some(node);
        while let Some(cur) = at {
            if !self.column_plans.is_empty()
                && let Some(child) = prev
                && let Some(plan) = self.column_plans.get_mut(&cur)
                && !plan.dirty_children.contains(&child)
            {
                plan.dirty_children.push(child);
                if plan.dirty_children.len() > COLUMN_PLAN_MAX_DIRTY {
                    self.column_plans.remove(&cur);
                }
            }
            self.nodes[key(cur)].clear_cache();
            if self.is_boundary(cur) {
                let n = &mut self.nodes[key(cur)];
                if !n.queued {
                    n.queued = true;
                    self.dirty_boundaries.push(cur);
                }
                return;
            }
            prev = Some(cur);
            at = self.nodes[key(cur)].parent.get();
        }
    }

    /// Sets `node`'s unrounded layout; a changed one makes it stale, keeping
    /// [`Stale::Moved`] when only `location` changed so the core can emit a
    /// pure translation without walking its subtree.
    pub(crate) fn set_unrounded(&mut self, node: NodeId, layout: Layout) {
        let n = &mut self.nodes[key(node)];
        if n.unrounded == layout {
            return;
        }
        if n.stale != Stale::Dirty && layout_box_eq(&n.unrounded, &layout) {
            if n.stale == Stale::Clean {
                let prev = n.unrounded.location;
                self.moved_origins.insert(node, prev);
                n.stale = Stale::Moved;
            }
            n.unrounded.location = layout.location;
            let parent = n.parent.get();
            if let Some(parent) = parent {
                self.mark_stale(parent);
            }
            return;
        }
        n.unrounded = layout;
        self.mark_stale(node);
    }

    /// Shifts a clean or moved child's vertical position without walking
    /// ancestors; caller invokes [`Self::mark_stale`] on the container once.
    pub(super) fn shift_child_y(&mut self, child: NodeId, new_y: f32) {
        let n = &mut self.nodes[key(child)];
        if n.unrounded.location.y == new_y {
            return;
        }
        if n.stale == Stale::Clean {
            let prev = n.unrounded.location;
            self.moved_origins.insert(child, prev);
            n.stale = Stale::Moved;
        }
        n.unrounded.location.y = new_y;
    }

    /// Whether `node` only translated since it was last emitted.
    #[inline]
    pub(crate) fn is_moved(&self, node: NodeId) -> bool {
        self.nodes[key(node)].stale == Stale::Moved
    }

    /// Original pre-move `unrounded.location` if `node` only translated since
    /// it was last emitted.
    pub(crate) fn moved_from(&self, node: NodeId) -> Option<Point<f32>> {
        (self.nodes[key(node)].stale == Stale::Moved)
            .then(|| self.moved_origins.get(&node).copied())
            .flatten()
    }

    /// `node`'s frame, and those of the nodes above it, are to be emitted
    /// again: something about it changed. All the way up, never stopping at
    /// a stale node: one the core's walks do not reach (a view not made yet,
    /// a list's cell) stays stale under emitted ones.
    pub(crate) fn mark_stale(&mut self, node: NodeId) {
        let has_moved = !self.moved_origins.is_empty();
        let mut at = Some(node);
        while let Some(node) = at {
            let n = &mut self.nodes[key(node)];
            if has_moved && n.stale == Stale::Moved {
                self.moved_origins.remove(&node);
            }
            n.stale = Stale::Dirty;
            at = n.parent.get();
        }
    }

    /// Whether nothing in `node`'s subtree changed since
    /// [`LayoutTree::emitted`] was last called on it.
    pub(crate) fn stale(&self, node: NodeId) -> bool {
        self.nodes[key(node)].stale != Stale::Clean
    }

    #[cfg(test)]
    pub(super) fn has_column_plan(&self, node: NodeId) -> bool {
        self.column_plans.contains_key(&node)
    }

    /// The core emitted `node`'s frame (and goes on to its children).
    pub(crate) fn emitted(&mut self, node: NodeId) {
        let n = &mut self.nodes[key(node)];
        if n.stale == Stale::Moved {
            self.moved_origins.remove(&node);
        }
        n.stale = Stale::Clean;
    }

    /// Whether what changes inside `node` cannot change what its parent's
    /// layout takes from it, so that layout stands:
    ///
    /// - Out of flow (`position: absolute` / `fixed`) with definite size or
    ///   opposite insets on both axes and non-intrinsic min/max bounds.
    /// - In flow (`position: relative`, so it is a containing block for any
    ///   absolute descendants) in a flex container (`Display::Flex`), with no
    ///   `aspect_ratio` and no ancestor reading its baseline (`Aligned::Edges`),
    ///   where neither axis reads its descendants:
    ///   - Main axis: `flex_basis: auto` with definite `size` (or definite
    ///     `flex_basis`, such as `flex-1`'s `0`, when its parent has a definite
    ///     box), non-intrinsic `max_size`, and a non-content `min_size`
    ///     (definite length/percentage, scroll/hidden overflow, or unused
    ///     `auto` when `flex_shrink == 0`, `max_size: auto`, `flex_basis: auto`,
    ///     and definite `size`).
    ///   - Cross axis: definite `size`, or stretched (`align: stretch`/`normal`,
    ///     `size: auto`, non-auto cross margins) inside a single-line (`NoWrap`)
    ///     flex container with a definite box, plus non-intrinsic min/max bounds.
    ///
    /// Percentages, definite non-auto bases (`flex-1`), and stretched cross
    /// sizes require the parent (inductively up to a fixed-size ancestor or
    /// definite root) to have a definite box on both axes so it is never
    /// measured intrinsically (`ComputeSize`) from its children. What `node`
    /// gives back that its outer size does not fix (propagated overflow,
    /// baselines, margins) is checked after ([`LayoutTree::relayout_boundaries`]).
    pub(crate) fn is_boundary(&self, node: NodeId) -> bool {
        // A terminal's sizes follow content, explicit or not.
        if self.grid().is_some() {
            return false;
        }
        let n = &self.nodes[key(node)];
        if n.last.is_none() || n.aligned != Aligned::Edges || self.through(node) {
            return false;
        }
        // Roots are laid out by their own root pass, not as boundaries.
        if self.layout_parent(node).is_none() {
            return false;
        }
        self.has_definite_box(node, MAX_DEFINITE_DEPTH)
    }

    /// Whether `node`'s border-box size on both axes is completely determined
    /// without reading `node`'s descendants (and without an ancestor measuring
    /// `node`'s intrinsic size from its descendants).
    fn has_definite_box(&self, node: NodeId, depth: usize) -> bool {
        if depth == 0 {
            return false;
        }
        let n = &self.nodes[key(node)];
        let style = &n.style;
        let Some((input, _)) = &n.last else {
            return false;
        };
        if style.display == Display::None || style.aspect_ratio.is_some() {
            return false;
        }
        let Some(parent) = self.layout_parent(node) else {
            // Layout root (`ROOT`, `Screen`, `Modal`, `Overlay`, `Cell`, etc.):
            // definite on each axis when its own size is fixed points, or a
            // percentage against definite available space from its root layout.
            let def_w = matches!(input.available_space.width, AvailableSpace::Definite(_));
            let def_h = matches!(input.available_space.height, AvailableSpace::Definite(_));
            return is_definite_dim(style.size.width.into_raw(), def_w)
                && is_definite_dim(style.size.height.into_raw(), def_h)
                && is_non_intrinsic_bound(style.min_size.width.into_raw(), def_w)
                && is_non_intrinsic_bound(style.min_size.height.into_raw(), def_h)
                && is_non_intrinsic_bound(style.max_size.width.into_raw(), def_w)
                && is_non_intrinsic_bound(style.max_size.height.into_raw(), def_h);
        };
        // Out of flow (`position: absolute` or `fixed`): does not participate
        // in its containing block's intrinsic sizing.
        if style.position.is_out_of_flow() {
            return is_definite_oof(style);
        }
        // In flow: require `position: relative` so `node` is a containing block
        // for any `position: absolute` descendants (`position: static` would
        // trap dirty marks of absolute descendants laid out by an ancestor).
        if style.position != taffy::Position::Relative {
            return false;
        }
        let parent_style = &self.nodes[key(parent)].style;
        if parent_style.display != Display::Flex {
            return false;
        }
        // Fast path 1: fixed points both ways without walking ancestors.
        if is_definite_in_flex(style, parent_style, false) {
            return true;
        }
        // Fast path 2: cannot be definite even with a definite parent.
        if !is_definite_in_flex(style, parent_style, true) {
            return false;
        }
        self.has_definite_box(parent, depth - 1)
    }

    /// What measures the leaf `node` changed (its text, say): whether it
    /// measures with `measure` as it did for every input the layout asked of
    /// it since its cache was last cleared, so that every layout above it
    /// stands and nothing needs laying out again. When it does not, or it
    /// was asked too much to tell, the caller marks it dirty
    /// ([`LayoutTree::mark_dirty`]). A leaf never asked (new, or dirty
    /// already) measures as before: nothing was computed from it.
    /// Whether `node`'s size follows from its style alone both ways: fixed
    /// points, or a percentage of a parent sized in fixed points that way,
    /// without an ancestor reading its baseline. What it contains, such as
    /// its text, then never changes what its parent's layout takes from it.
    pub(crate) fn sized_by_style(&self, node: NodeId) -> bool {
        let n = &self.nodes[key(node)];
        let Some(parent) = n.parent.get() else {
            return false;
        };
        let parent = &self.nodes[key(parent)].style;
        let style = &n.style;
        let tag = |d: taffy::Dimension| d.into_raw().tag();
        let axis = |own: taffy::Dimension, of: taffy::Dimension| {
            tag(own) == taffy::CompactLength::LENGTH_TAG
                || (tag(own) == taffy::CompactLength::PERCENT_TAG
                    && tag(of) == taffy::CompactLength::LENGTH_TAG)
        };
        n.last.is_some()
            && style.display != Display::None
            && axis(style.size.width, parent.size.width)
            && axis(style.size.height, parent.size.height)
            && n.aligned == Aligned::Edges
    }

    /// Whether `node` has a recorded full layout and at least one recorded
    /// leaf measurement since its cache was last cleared.
    pub(crate) fn has_measured(&self, node: NodeId) -> bool {
        let n = &self.nodes[key(node)];
        n.last.is_some() && n.measured.as_ref().is_some_and(|m| !m.is_empty())
    }

    /// Whether an ancestor's baseline alignment can read `node`'s first
    /// baseline.
    pub(crate) fn aligned(&self, node: NodeId) -> Aligned {
        self.nodes[key(node)].aligned
    }

    pub(crate) fn measures_as_before<M>(&mut self, node: NodeId, mut measure: M) -> bool
    where
        M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
    {
        let plain = self.grid().is_some();
        let n = &mut self.nodes[key(node)];
        let Some(measured) = &n.measured else {
            return false;
        };
        let aligned = if plain || n.context.is_none() {
            Aligned::Edges
        } else {
            n.aligned
        };
        let style = if plain { &self.plain } else { &n.style };
        measured.iter().all(|(input, output)| {
            let aligned = if input.run_mode == RunMode::PerformLayout {
                aligned
            } else {
                Aligned::Edges
            };
            let now = measure(*input, node, n.context.as_deref_mut(), style, aligned);
            answers_alike(output, &now, input, style)
        })
    }

    /// Whether `node` has no cached layout: it changed, or something in it
    /// did, since it was last laid out.
    pub(crate) fn dirty(&self, node: NodeId) -> bool {
        self.nodes[key(node)].cache.is_empty()
    }

    /// Calls `f` with each node under `root` (itself too) that has a
    /// context and whose cached layouts are gone: the leaves a layout of
    /// `root` is going to measure. A clean node's subtree is skipped, as
    /// the layout skips it.
    pub(crate) fn each_dirty_context(&self, root: NodeId, mut f: impl FnMut(NodeId, &C)) {
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            let Some(n) = self.nodes.get(key(node)) else {
                continue;
            };
            if !n.cache.is_empty() {
                continue;
            }
            if let Some(cx) = n.context.as_deref() {
                f(node, cx);
            }
            stack.extend(n.children.iter().rev().copied());
        }
    }

    /// `node`'s layout as the algorithms computed it, relative to its
    /// parent, unrounded.
    pub(crate) fn unrounded_layout(&self, node: NodeId) -> &Layout {
        &self.nodes[key(node)].unrounded
    }

    /// Whether `node` starts at the very top of its layout root: neither it
    /// nor anything around it is placed further down or up.
    pub(crate) fn starts_at_top(&self, mut node: NodeId) -> bool {
        loop {
            let n = &self.nodes[key(node)];
            if n.unrounded.location.y != 0.0 {
                return false;
            }
            match n.parent.get() {
                Some(parent) => node = parent,
                None => return true,
            }
        }
    }

    /// The boundaries [`Self::relayout_boundaries`] is going to lay out.
    pub(crate) fn dirty_boundaries(&self) -> &[NodeId] {
        &self.dirty_boundaries
    }

    /// The waiting boundary around `node` whose layout reaches it: no node
    /// between the two has a layout cached, which would answer in its place,
    /// and none is `fixed`, which the root lays out.
    fn laid_out_by(&self, node: NodeId) -> Option<NodeId> {
        let mut n = &self.nodes[key(node)];
        while let Some(parent) = n.parent.get() {
            let around = &self.nodes[key(parent)];
            if !around.queued && !around.cache.is_empty() || n.style.position == Position::Fixed {
                return None;
            }
            if around.queued {
                return Some(parent);
            }
            n = around;
        }
        None
    }

    /// Whether `node` is inside `around`.
    fn is_inside(&self, node: NodeId, around: NodeId) -> bool {
        let mut at = self.nodes[key(node)].parent.get();
        while let Some(node) = at {
            if node == around {
                return true;
            }
            at = self.nodes[key(node)].parent.get();
        }
        false
    }

    /// Lays out the boundaries a change inside made dirty, each with what
    /// its parent gave it last time; one whose parent-visible output stands
    /// ([`boundary_output_stands`]: size, baselines, margins, and any
    /// propagated scrollable overflow) updates its own `scrollable_overflow_rect`
    /// and leaves its parent's layout standing, another dirties its parent, as
    /// a change of its own would. Returns the tags of those laid out on their
    /// own: their subtrees' frames (and scroll content sizes) are new, nothing
    /// else's is.
    pub(crate) fn relayout_boundaries<M>(&mut self, measure: M) -> Vec<u32>
    where
        M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
    {
        let mut relaid = Vec::new();
        if self.dirty_boundaries.is_empty() {
            return relaid;
        }
        // Boundaries that those inside them dirtied, each inside the one
        // before it, and those that one around them is going to lay out.
        let (mut dirtied, mut covered) = (Vec::new(), Vec::new());
        let mut view = View {
            tree: self,
            measure,
            around: Around::default(),
            reads: Cell::default(),
            nest: 0,
        };
        loop {
            // The last one queued, but one that was dirtied from inside only
            // once the next is not in it as well: that could dirty it again.
            let next = view.tree.dirty_boundaries.last();
            let node = match dirtied.last() {
                Some(&around) if !next.is_some_and(|&n| view.tree.is_inside(n, around)) => {
                    dirtied.pop()
                }
                _ => view.tree.dirty_boundaries.pop(),
            };
            let Some(node) = node else {
                if covered.is_empty() {
                    break;
                }
                view.tree.dirty_boundaries.append(&mut covered);
                continue;
            };
            // Laid out now, it would be again in the box the one around it
            // then gives it. After that one, its cache answers. One around
            // it that was only dirtied from inside gives it the same box.
            if view.tree.nodes[key(node)].last.is_some()
                && let Some(around) = view.tree.laid_out_by(node)
                && !dirtied.contains(&around)
            {
                if view.tree.is_boundary(node) {
                    covered.push(node);
                } else {
                    view.tree.nodes[key(node)].queued = false;
                }
                continue;
            }
            let n = &mut view.tree.nodes[key(node)];
            n.queued = false;
            // Hidden since, with what is around it, by a layout after the
            // change it was queued for: that layout stands. Dirtying its
            // parent laid out the boundary around a hidden row again for
            // each of the row's cells.
            if n.last.is_none() {
                continue;
            }
            let parent = n.parent.get();
            // Moved or restyled since: no longer one on its own.
            if !view.tree.is_boundary(node) {
                if let Some(parent) = parent {
                    view.tree.mark_dirty(parent);
                }
                continue;
            }
            let (input, before) = view.tree.nodes[key(node)].last.clone().expect("laid out");
            view.nest = view.nest_around(node);
            let after = view.compute_child_layout(node, input, None);
            if boundary_output_stands(&before, &after, &input, &view.tree.nodes[key(node)].style) {
                if view.tree.nodes[key(node)]
                    .unrounded
                    .scrollable_overflow_rect
                    != after.scrollable_overflow_rect
                {
                    view.tree.nodes[key(node)]
                        .unrounded
                        .scrollable_overflow_rect = after.scrollable_overflow_rect;
                    view.tree.mark_stale(node);
                }
                relaid.extend(view.tree.nodes[key(node)].tag.get());
            } else if let Some(parent) = parent {
                let waiting = view.tree.dirty_boundaries.len();
                view.tree.mark_dirty_from(parent, Some(node));
                // At most one, unless it waits already.
                dirtied.extend(view.tree.dirty_boundaries.drain(waiting..));
            }
        }
        relaid
    }

    /// The extent `node` would take along one axis (`vertical`, else
    /// horizontal) with its max size that way at `cap` instead of its own,
    /// in as much space as `cap` that way, the other way as its parent's
    /// last full layout gave it: a measuring
    /// pass, after which its style and cache are what they were and no
    /// layout has changed (what it measured in the nodes under it stays in
    /// their caches, answers for their own styles). `None` before it was
    /// laid out.
    pub(crate) fn extent_capped<M>(
        &mut self,
        node: NodeId,
        vertical: bool,
        cap: f32,
        measure: M,
    ) -> Option<f32>
    where
        M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
    {
        let n = &mut self.nodes[key(node)];
        let (mut input, _) = n.last.clone()?;
        let mut style = Style::clone(&n.style);
        let max = taffy::LengthPercentageAuto::length(cap);
        // The space too: an absolutely placed box's parent gives it the
        // space clamped by its own max size, and an auto size never grows
        // past the space it is given.
        let space = AvailableSpace::Definite(cap);
        if vertical {
            style.max_size.height = max;
            input.known_dimensions.height = None;
            input.available_space.height = space;
            input.axis = RequestedAxis::Vertical;
        } else {
            style.max_size.width = max;
            input.known_dimensions.width = None;
            input.available_space.width = space;
            input.axis = RequestedAxis::Horizontal;
        }
        input.run_mode = RunMode::ComputeSize;
        input.sizing_mode = SizingMode::InherentSize;
        // Its own style, cache and recorded answers are put back: what is
        // computed with the other style is kept nowhere.
        let reads = std::mem::replace(&mut n.reads_parent, reads_parent(&style));
        let own = std::mem::replace(&mut n.style, Rc::new(style));
        let cache = std::mem::replace(&mut n.cache, LayoutCache::new());
        let measured = n.measured.take();
        let mut view = View {
            tree: self,
            measure,
            around: Around::default(),
            reads: Cell::default(),
            nest: 0,
        };
        view.nest = view.nest_around(node);
        view.around_first(node);
        let output = view.compute_child_layout(node, input, None);
        let n = &mut self.nodes[key(node)];
        n.reads_parent = reads;
        n.style = own;
        n.cache = cache;
        n.measured = measured;
        Some(if vertical {
            output.size.height
        } else {
            output.size.width
        })
    }

    /// A detached copy of the subtree under `node`, to lay out at another
    /// size ([`Self::layout_copy`]) without touching the original's layouts
    /// or caches: the same styles (shared), holders laid out through as
    /// they are, and leaves measured with `copy` of their contexts. A node
    /// `leaf` gives a context for is copied as a leaf measured with it,
    /// without what is under it. Returns each original with its copy,
    /// `node` first, parents before their children. The copies have no
    /// tags: no walk of the core's reaches them, and they are freed with
    /// [`Self::remove_copy`].
    pub(crate) fn copy_subtree(
        &mut self,
        node: NodeId,
        mut copy: impl FnMut(&C) -> C,
        mut leaf: impl FnMut(NodeId) -> Option<C>,
    ) -> Vec<(NodeId, NodeId)> {
        let mut pairs: Vec<(NodeId, NodeId)> = Vec::new();
        // (original, the copy of its parent)
        let mut pending = vec![(node, None::<NodeId>)];
        while let Some((original, parent)) = pending.pop() {
            let n = &self.nodes[key(original)];
            let as_leaf = leaf(original);
            let is_leaf = as_leaf.is_some();
            let context = as_leaf.or_else(|| n.context.as_deref().map(&mut copy));
            let mut c = LayoutNode::new(n.style.clone(), context);
            c.role = n.role;
            let fill = n.role.fill;
            c.holder = n.holder;
            c.unstyled = n.unstyled;
            c.marks = n.marks & !(mark::TAKEN_OUT | mark::ROOT);
            c.aligned = n.aligned;
            // What its parent gave the root: its copy is laid out with it
            // ([`Self::layout_copy`]).
            if parent.is_none() {
                c.last = n.last.clone();
            }
            // Nothing above the copies reads what they answer.
            c.measured = None;
            if has_baseline(&c.style) {
                self.baseline_nodes += 1;
            }
            let children = n.children.len();
            self.add_fill(fill);
            let id = NodeId::from(self.nodes.insert(c));
            if let Some(parent) = parent {
                self.nodes[key(id)].parent = Link::to(parent);
                self.nodes[key(parent)].children.push(id);
            }
            pairs.push((original, id));
            if is_leaf {
                continue;
            }
            let n = &self.nodes[key(original)];
            // A child still waiting to be compacted away is not one.
            let link = Link::to(original);
            let start = pending.len();
            pending.extend(
                n.children
                    .iter()
                    .filter(|&&child| self.nodes.get(key(child)).is_some_and(|c| c.parent == link))
                    .map(|&child| (child, Some(id))),
            );
            debug_assert!(pending.len() - start <= children);
            // Popped in their order.
            pending[start..].reverse();
        }
        pairs
    }

    /// Lays out the copy `node` ([`Self::copy_subtree`]) at `size` (its
    /// border box), with what its original's parent gave it otherwise: its
    /// subtree's layouts are read with [`Self::unrounded_layout`].
    pub(crate) fn layout_copy<M>(&mut self, node: NodeId, size: Size<f32>, measure: M)
    where
        M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
    {
        let parent_size = self.nodes[key(node)]
            .last
            .as_ref()
            .map_or(Size::NONE, |(input, _)| input.parent_size);
        let input = LayoutInput {
            run_mode: RunMode::PerformLayout,
            sizing_mode: SizingMode::InherentSize,
            axis: RequestedAxis::Both,
            known_dimensions: size.map(Some),
            known_dimensions_are_definite: Size {
                width: true,
                height: true,
            },
            parent_size,
            available_space: size.map(AvailableSpace::Definite),
            vertical_margins_are_collapsible: taffy::Line::FALSE,
        };
        let mut view = View {
            tree: self,
            measure,
            around: Around::default(),
            reads: Cell::default(),
            nest: 0,
        };
        view.around_first(node);
        view.compute_child_layout(node, input, None);
    }

    /// Frees the copies of [`Self::copy_subtree`].
    pub(crate) fn remove_copy(&mut self, pairs: &[(NodeId, NodeId)]) {
        // Parents first: a child's parent is gone, so removing it marks
        // nothing dirty.
        for &(_, copy) in pairs {
            self.remove(copy);
        }
    }

    /// Lays out the tree under `root` within `available`, measuring leaves
    /// with `measure` (`taffy::TaffyTree::compute_layout_with_measure`'s).
    pub(crate) fn compute_layout_with_measure<M>(
        &mut self,
        root: NodeId,
        available: Size<AvailableSpace>,
        measure: M,
    ) where
        M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
    {
        let mut view = View {
            tree: self,
            measure,
            around: Around::default(),
            reads: Cell::default(),
            // A window that fits its content, or a horizontal list's cell.
            nest: u8::from(available.width == AvailableSpace::MaxContent),
        };
        view.around_first(root);
        compute_root_layout(&mut view, root, available);
    }

    /// Lays out `root` within `available` at definite `width`, restoring its
    /// own `style` afterward so an auto-width root capped by `max-width` gives
    /// percentage-sized descendants a definite containing width.
    pub(crate) fn compute_layout_with_width<M>(
        &mut self,
        root: NodeId,
        width: f32,
        available: Size<AvailableSpace>,
        measure: M,
    ) where
        M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
    {
        let restyled = self.restyle(root, |style| {
            style.size.width = Dimension::length(width);
        });
        let mut view = View {
            tree: self,
            measure,
            around: Around::default(),
            reads: Cell::default(),
            nest: 0,
        };
        view.around_first(root);
        compute_root_layout(&mut view, root, available);
        self.restore_style(restyled);
    }

    /// Whether the view that the boxes of `node` show has percentages of the
    /// width around them ([`Self::fix_percentages`]).
    pub(crate) fn has_shares(&self, node: NodeId) -> bool {
        let n = &self.nodes[key(self.laid_out(node))];
        // Most have none: what it reads of its parent says so, but for its
        // inset.
        n.reads_parent.width == ReadsWidth::Share && has_shares(&n.style)
            || is_percent(n.style.inset.left.into_raw())
            || is_percent(n.style.inset.right.into_raw())
    }

    /// Lays the box of `node` out with its percentages of a width being of
    /// what the boxes it is in leave of `width`, the one around them all,
    /// until [`Self::restore_style`]. These boxes take their width from
    /// `node`, which leaves its percentages nothing to be of. `None` where
    /// `node` has none of them ([`has_shares`]), they change nothing
    /// ([`kept_width`]), or they are of another width (`node` is out of the
    /// flow, or one of the boxes has a width of its own).
    pub(crate) fn fix_percentages(&mut self, node: NodeId, width: f32) -> Option<Restyled> {
        let node = self.laid_out(node);
        let n = &self.nodes[key(node)];
        if !has_shares(&n.style) || n.style.position.is_out_of_flow() {
            return None;
        }
        let room = self.room_in(n.parent.get()?, width)?;
        // Unless it still has the width that another one around it made it.
        if let Some(kept) = kept_width(&n.style, room)
            && (n.cache.is_empty() || n.unrounded.size.width == kept)
        {
            return None;
        }
        let restyled = self.restyle(node, |style| resolve_percentages(style, room));
        // Laid out around it in another width before, or in none.
        let mut around = self.nodes[key(node)].parent.get();
        while let Some(node) = around {
            let n = &mut self.nodes[key(node)];
            n.clear_cache();
            around = n.parent.get();
        }
        Some(restyled)
    }

    /// What laying out `node`, a view in a line of text, asks of it.
    #[inline]
    pub(crate) fn inline_box(&self, node: NodeId) -> InlineBox<'_> {
        let n = &self.nodes[key(node)];
        let margined = if n.holder {
            &self.nodes[key(self.laid_out(node))]
        } else {
            n
        };
        InlineBox {
            style: &n.style,
            has_margin: margined.style.margin != Rect::zero(),
            reads_width: n.reads_parent.width(),
            takes_share: n.reads_parent.width == ReadsWidth::Share,
        }
    }

    /// The margin of the box of `node`, a view in a line of text, in that
    /// text's content `width`: on whole device pixels (`ratio` of them per
    /// point), so that what its line keeps for it is where it is placed. An
    /// `auto` one is none, as an `inline-block`'s.
    pub(crate) fn inline_margin(
        &self,
        node: NodeId,
        width: Option<f32>,
        ratio: Size<f32>,
    ) -> InlineMargin {
        let shown = self.laid_out(node);
        let inside = shown != node;
        if self.displays_none(node) || self.displays_none(shown) {
            return InlineMargin {
                kept: Rect::zero(),
                laid_x: 0.0,
                inside,
            };
        }
        let style = &self.nodes[key(shown)].style;
        let margin = style.margin.resolve_or_zero(width, |_, _| 0.0);
        let laid_x = margin.horizontal_axis_sum();
        if let Some(grid) = self.grid() {
            let kept = terminal_layout::inline_margin(grid, style, width);
            return InlineMargin {
                kept,
                // Only that of the root itself is taken in points.
                laid_x: if inside {
                    kept.horizontal_axis_sum()
                } else {
                    laid_x
                },
                inside,
            };
        }
        // Both sides together are rounded once: two half pixels take one.
        let sides = |before: f32, after: f32, ratio: f32| {
            let whole = |side: f32| {
                let side = side * ratio;
                side == side as i32 as f32
            };
            if whole(before) && whole(after) {
                return (before, after);
            }
            let first = super::text_measure::round(before, ratio);
            (
                first,
                super::text_measure::round(before + after, ratio) - first,
            )
        };
        let (left, right) = sides(margin.left, margin.right, ratio.width);
        let (top, bottom) = sides(margin.top, margin.bottom, ratio.height);
        InlineMargin {
            kept: Rect {
                left,
                right,
                top,
                bottom,
            },
            laid_x,
            inside,
        }
    }

    /// Keeps `margin` ([`Self::inline_margin`]) as that of `node`'s last
    /// layout, in place of what laying it out as a root made of it: a holder
    /// is then as large as the view it shows, without that one's margins.
    #[inline(never)]
    pub(crate) fn set_inline_margin(&mut self, node: NodeId, margin: InlineMargin) {
        let size = if margin.inside {
            self.unrounded_layout(self.laid_out(node)).size
        } else {
            self.unrounded_layout(node).size
        };
        let layout = &mut self.nodes[key(node)].unrounded;
        if layout.margin != margin.kept || layout.size != size {
            (layout.margin, layout.size) = (margin.kept, size);
            self.mark_stale(node);
        }
    }

    /// Whether the width of the box of `node` can come from what is in it: it,
    /// or a box around it that it takes its width from, is as wide as its
    /// content. In a grid, whose columns seldom are, it is taken not to be.
    pub(crate) fn width_from_content(&self, node: NodeId) -> bool {
        // A root with no width of its own (a view in a line of text, a popup)
        // is laid out to fit its content.
        self.sized_by_content(node, true, false)
    }

    /// Whether what is in the box of `node` changes nothing in its width.
    pub(crate) fn width_from_outside(&self, node: NodeId) -> bool {
        !self.sized_by_content(node, true, true)
    }

    /// Whether the box of `node`, or one it takes its width from, is as wide as
    /// its content; `root` and `grid` where that is a root with no width of its
    /// own or an item of a grid.
    fn sized_by_content(&self, node: NodeId, root: bool, grid: bool) -> bool {
        let mut n = &self.nodes[key(node)];
        while !is_length(n.style.size.width.into_raw()) {
            let Some(parent) = n.parent.get() else {
                return root;
            };
            let parent = &self.nodes[key(parent)];
            if grid && parent.style.display == Display::Grid {
                return true;
            }
            // Stretched also where nothing is said of it, but not between
            // margins that take what is left.
            let stretched = !is_row(parent.style.flex_direction)
                && !n.style.margin.left.is_auto()
                && !n.style.margin.right.is_auto()
                && !n.style.position.is_out_of_flow()
                && is_stretch(n.style.align_self.unwrap_or(parent.style.align_items));
            if !stretched && hugs(&n.style, &parent.style) {
                return true;
            }
            n = parent;
        }
        false
    }

    /// Whether the box of `node`, or one it takes its width from, is as wide as
    /// its content whatever is around it, up to its maximum: unlike for
    /// [`Self::width_from_content`], not where it is stretched by default, nor
    /// where it is as wide as its root.
    pub(crate) fn hugs_content(&self, node: NodeId) -> bool {
        self.sized_by_content(node, false, false)
    }

    /// Whether the maximum width of the box of `node` is a percentage that
    /// keeps it in the width around it.
    #[inline]
    pub(crate) fn has_percent_maximum(&self, node: NodeId) -> bool {
        let n = &self.nodes[key(self.laid_out(node))];
        let max = n.style.max_size.width.into_raw();
        is_percent(max) && max.value() <= 1.0
    }

    /// What `node` and the boxes it is in leave of `width`, the one around
    /// them all, to what is in `node`. `None` where one of them has a width
    /// or a minimum of its own, which its `aspectRatio` makes of a height too,
    /// or is a grid, whose columns have theirs.
    fn room_in(&self, node: NodeId, width: f32) -> Option<f32> {
        let n = &self.nodes[key(node)];
        if n.style.display == Display::Grid {
            return None;
        }
        let width = match n.parent.get() {
            Some(parent) => self.room_in(parent, width)?,
            None => width,
        };
        let style = &n.style;
        let none = |_, _| 0.0;
        let around = Size {
            width: Some(width),
            height: None,
        };
        let shaped =
            |size: Size<Option<f32>>| size.maybe_apply_aspect_ratio(style.aspect_ratio).width;
        let own = shaped(style.size.maybe_resolve(around, none));
        let min = shaped(style.min_size.maybe_resolve(around, none));
        let max = shaped(style.max_size.maybe_resolve(around, none));
        if !style.size.width.is_auto() || own.is_some() || min.is_some_and(|min| min > 0.0) {
            return None;
        }
        let margin = style.margin.resolve_or_zero(Some(width), none);
        let insets = style.padding.resolve_or_zero(Some(width), none)
            + style.border.resolve_or_zero(Some(width), none);
        let insets = insets.horizontal_axis_sum();
        let room = width - margin.horizontal_axis_sum() - insets;
        let max = max.map(|max| match style.box_sizing {
            BoxSizing::BorderBox => max - insets,
            BoxSizing::ContentBox => max,
        });
        Some(max.map_or(room, |max| room.min(max)).max(0.0))
    }

    /// Lays `node` out with what `change` makes of its style until
    /// [`Self::restore_style`].
    fn restyle(&mut self, node: NodeId, change: impl FnOnce(&mut Style)) -> Restyled {
        let n = &mut self.nodes[key(node)];
        let mut style = Style::clone(&n.style);
        change(&mut style);
        let reads_parent = std::mem::replace(&mut n.reads_parent, reads_parent(&style));
        let style = std::mem::replace(&mut n.style, Rc::new(style));
        n.clear_cache();
        Restyled {
            node,
            style,
            reads_parent,
        }
    }

    /// Gives a node its own style back once it is laid out.
    pub(crate) fn restore_style(&mut self, own: Restyled) {
        let Restyled {
            node,
            style,
            reads_parent,
        } = own;
        let n = &mut self.nodes[key(node)];
        n.reads_parent = reads_parent;
        n.style = style;
        // Keep `cache.laid_out` so `dirty(node)` stays false, while dropping
        // the other style's answers so later passes under this one cannot hit
        // them.
        n.last = None;
        n.measured = None;
        n.cache.clear_measures();
    }
}

/// The margins of a view in a line of text ([`LayoutTree::inline_margin`]).
#[derive(Clone, Copy)]
pub(crate) struct InlineMargin {
    /// What its line keeps for them.
    pub(crate) kept: Rect<f32>,
    /// What laying it out takes of its width for them: not on whole pixels,
    /// nor on Cells.
    pub(crate) laid_x: f32,
    /// They are of the view a holder shows, whose box is laid out around
    /// them.
    pub(crate) inside: bool,
}

/// A view in a line of text ([`LayoutTree::inline_box`]).
pub(crate) struct InlineBox<'a> {
    pub(crate) style: &'a Style,
    /// Its box sets a margin. One that sets none has a zero one in its
    /// layout too.
    pub(crate) has_margin: bool,
    /// It has percentages of the width around it.
    pub(crate) reads_width: bool,
    /// They make it another size also where its content fits in that width:
    /// not a maximum of all of it.
    pub(crate) takes_share: bool,
}

/// A node that is laid out with another style than its own, which is kept
/// here ([`LayoutTree::restore_style`]).
#[must_use]
pub(crate) struct Restyled {
    node: NodeId,
    style: Rc<Style>,
    reads_parent: ReadsParent,
}

/// Whether `style` has percentages of a width that boxes which take theirs
/// from it leave nothing to be of. A maximum of all the width is not one: it
/// is kept to where these boxes are, which costs a layout only where they are
/// wider than what is around them. Nor is a minimum of none of it.
fn has_shares(style: &Style) -> bool {
    let sides = |r: Rect<CompactLength>| {
        [r.left, r.right, r.top, r.bottom]
            .into_iter()
            .any(is_percent)
    };
    let max = style.max_size.width.into_raw();
    let min = style.min_size.width.into_raw();
    is_percent(max) && max.value() != 1.0
        || is_percent(min) && min.value() > 0.0
        || is_percent(style.size.width.into_raw())
        || is_percent(style.inset.left.into_raw())
        || is_percent(style.inset.right.into_raw())
        || sides(style.padding.map(|v| v.into_raw()))
        || sides(style.margin.map(|v| v.into_raw()))
}

/// The width of `style`, where it is a length that the percentages in `style`
/// leave as it is, be they of `room` or of a box that takes its width from it.
fn kept_width(style: &Style, room: f32) -> Option<f32> {
    let none = |_, _| 0.0;
    let sides = |r: Rect<CompactLength>| {
        [r.left, r.right, r.top, r.bottom]
            .into_iter()
            .any(is_percent)
    };
    let width = style.size.width.maybe_resolve(None, none)?;
    let max = style.max_size.width.into_raw();
    if is_percent(max) && (max.value() < 1.0 || max.value() * room < width) {
        return None;
    }
    let min = style.min_size.width.into_raw();
    if is_percent(min) && min.value() > 0.0 {
        // That box is as wide as this one only without a margin, and with a
        // width that is all of this one's.
        let margin = style.margin.resolve_or_zero(Some(room), none);
        if min.value() > 1.0
            || min.value() * room > width
            || margin.horizontal_axis_sum() != 0.0
            || style.box_sizing != BoxSizing::BorderBox
        {
            return None;
        }
    }
    let apart = sides(style.padding.map(|v| v.into_raw()))
        || sides(style.margin.map(|v| v.into_raw()))
        || is_percent(style.inset.left.into_raw())
        || is_percent(style.inset.right.into_raw());
    (!apart).then_some(width)
}

/// Makes the percentages of a width in `style` lengths, of `width`.
fn resolve_percentages(style: &mut Style, width: f32) {
    let none = |_, _| 0.0;
    let auto = |v: LengthPercentageAuto| {
        v.maybe_resolve(width, none)
            .map_or(v, LengthPercentageAuto::length)
    };
    let size = style.size.width;
    style.size.width = size
        .maybe_resolve(width, none)
        .map_or(size, Dimension::length);
    style.min_size.width = auto(style.min_size.width);
    style.max_size.width = auto(style.max_size.width);
    style.padding = style.padding.map(|v| {
        v.maybe_resolve(width, none)
            .map_or(v, LengthPercentage::length)
    });
    style.margin = style.margin.map(auto);
    style.inset.left = auto(style.inset.left);
    style.inset.right = auto(style.inset.right);
}

/// Taffy's flexbox, with a container's main size as CSS's shrink-to-fit
/// has it. In definite space Taffy adds up the items' flex bases, so an
/// item with `flex: 1` counts for nothing, however much content it holds:
/// a row sized by it ends up narrower than the width its items' heights
/// were measured at (#927), and a column inside a row that doesn't stretch
/// it ends up shorter than its items, which paint past it (#1614). The
/// container's main size is its max-content size, up to that space.
///
/// Nor does Taffy hold a base to the item's maximum there: a column around a
/// `maxHeight` came out taller than the row it is in had been measured with
/// (#7750). Where an item has one, the bases count up to the max-content
/// size, which does. There, Taffy takes the margins of an item that grows or
/// shrinks out of its maximum, and leaves out the basis of one that grows and
/// does not shrink, so a container with either is left as it was.
///
/// A container whose own style gives its main size, as a dialog's or a page's
/// does, is that size whatever its items are, and their percentages are of it
/// (#9274): Taffy lays it out as it is.
///
/// `around` is [`View::nest`] while `node`'s parent is laid out.
fn compute_flex_layout<C, M>(
    view: &mut View<'_, C, M>,
    node: NodeId,
    mut inputs: LayoutInput,
    around: u8,
) -> LayoutOutput
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    let n = view.node(node);
    let vertical = !is_row(n.style.flex_direction);
    // A container whose width comes from its content measures its items in
    // the space it was offered, where a percentage of that width is not
    // known yet: padding and margins count as nothing and `width: "50%"` as
    // the content's own. Laying the items out resolves them, so text wraps
    // to more lines and padding takes room, but the container kept the
    // height measured without them and the items paint past it. In the same
    // way, when an item that cannot narrow (a wide table, a scroll of code)
    // makes a column wider than the space, its other items are laid out at
    // the wider width, where text wraps to fewer lines, and leave a gap
    // below them (#4182). As in CSS, the width is worked out first and the
    // items are laid out again at it. Its parent asks for that width too, so
    // the answer comes from the cache.
    //
    // So are images in a column, at any width: one stretched to it is as
    // tall as its proportions make it there. The width comes from their
    // natural sizes then, not from a height they grow or shrink to.
    let images = if vertical && inputs.known_dimensions.width.is_none() {
        view.images_in(node)
    } else {
        Images::NONE
    };
    let image = images.natural();
    if inputs.axis == RequestedAxis::Horizontal {
        // An image or an `aspectRatio` that takes a percentage of the height
        // has its width from it.
        if image
            && !images.read_height()
            && n.style.aspect_ratio.is_none()
            && inputs.known_dimensions.height.take().is_some()
        {
            // The cache keys a layout by the space only where the size is
            // not known: this one must not depend on it.
            inputs.available_space.height = AvailableSpace::MaxContent;
        }
    } else if inputs.known_dimensions.width.is_none() {
        let own = n.style.size.width.into_raw();
        let known = inputs.parent_size.width.is_some();
        let mut reads_width = false;
        if !is_definite_dim(own, known) {
            let (reads, from_height) = view.items_read_width(node);
            reads_width = reads && view.nest.max(2) - 1 + view.widths_in(node).under() <= WIDTHS_IN;
            // While the parent works out its own width, a height measured
            // here comes back as the known one it asks the width for, and an
            // image, or an `aspectRatio`, has the width its height gives: a
            // percentage applied to its height would narrow the parent. The
            // parent's own layout resolves it, at a known width.
            if from_height {
                let n = &mut view.tree.nodes[key(node)];
                n.reads = n.reads | Reads::PARENT;
                reads_width &= known;
            }
        }
        let space = inputs.available_space.width.into_option();
        // A column laid out without a width (a root) also settles it first
        // where an item takes its width from the height it is flexed to: the
        // column is as wide as the item is before flexing
        // (`View::ratio_cross_size`).
        let follows = vertical
            && view.tree.ratios
            && inputs.run_mode == RunMode::PerformLayout
            && view
                .child_ids(node)
                .any(|child| view.ratio_container(child).is_some());
        let settles = image || follows;
        if reads_width || settles || (vertical && space.is_some()) {
            let width = LayoutInput {
                run_mode: RunMode::ComputeSize,
                axis: RequestedAxis::Horizontal,
                ..inputs
            };
            // As the parent asks for it.
            let nest = std::mem::replace(&mut view.nest, around);
            let width = view.compute_child_layout(node, width, None).size.width;
            view.nest = nest;
            if reads_width {
                inputs.known_dimensions.width = Some(width);
                inputs.known_dimensions_are_definite.width = true;
            } else if settles || space.is_some_and(|space| width > space) {
                inputs.known_dimensions.width = Some(width);
            }
        }
    }
    let mut n = view.node(node);
    let (known, mut available) = if vertical {
        (
            inputs.known_dimensions.height,
            inputs.available_space.height,
        )
    } else {
        (inputs.known_dimensions.width, inputs.available_space.width)
    };
    // A marked container's main size, where not known, comes from its items'
    // largest flex fraction. Checked behind `known`, so a container of a
    // known size pays nothing for the mark.
    if known.is_none() && n.marks & mark::FLEX_FRACTION != 0 {
        if let Some(output) = flex_fraction_layout(view, node, &mut inputs, vertical) {
            return output;
        }
        n = view.node(node);
        available = if vertical {
            inputs.available_space.height
        } else {
            inputs.available_space.width
        };
    }
    // Measuring its content, Taffy leaves the container's own size out.
    let sized = || {
        let (own, parent) = if vertical {
            (n.style.size.height, inputs.parent_size.height)
        } else {
            (n.style.size.width, inputs.parent_size.width)
        };
        inputs.sizing_mode == SizingMode::InherentSize
            && is_definite_dim(own.into_raw(), parent.is_some())
    };
    let (mut grows, mut limited, mut understated) = (false, false, false);
    if known.is_none()
        && matches!(available, AvailableSpace::Definite(_))
        && n.style.flex_wrap == FlexWrap::NoWrap
        && !sized()
    {
        for child in view.child_ids(node) {
            let style = &view.node(child).style;
            grows |= style.flex_grow > 0.0;
            if style.display == Display::None || style.position.is_out_of_flow() {
                continue;
            }
            let basis = style.flex_basis;
            understated |= style.flex_grow > 0.0
                && style.flex_shrink == 0.0
                && !basis.is_auto()
                && basis != Dimension::length(0.0);
            let (max, margin) = (style.max_size, style.margin);
            let (main, cross, margins) = if vertical {
                (max.height, max.width, [margin.top, margin.bottom])
            } else {
                (max.width, max.height, [margin.left, margin.right])
            };
            // An `aspectRatio` carries a maximum over to the other side.
            if !main.is_auto() || (style.aspect_ratio.is_some() && !cross.is_auto()) {
                limited = true;
                understated |= (style.flex_grow > 0.0 || style.flex_shrink > 0.0)
                    && margins
                        .iter()
                        .any(|m| !m.is_auto() && *m != LengthPercentageAuto::length(0.0));
            }
        }
        limited &= !understated;
    }
    if let AvailableSpace::Definite(space) = available
        && (grows || limited)
    {
        let measuring = LayoutInput {
            run_mode: RunMode::ComputeSize,
            axis: if vertical {
                RequestedAxis::Vertical
            } else {
                RequestedAxis::Horizontal
            },
            ..inputs
        };
        let main = |size: Size<f32>| if vertical { size.height } else { size.width };
        let mut content_space = inputs.available_space;
        if vertical {
            content_space.height = AvailableSpace::MaxContent;
        } else {
            content_space.width = AvailableSpace::MaxContent;
        }
        let content = main(
            flexbox(
                view,
                node,
                LayoutInput {
                    available_space: content_space,
                    ..measuring
                },
            )
            .size,
        );
        // The bases count where they come to more than the content, or the
        // content to more than the space.
        let size = if limited && content <= space {
            content
        } else {
            let bases = main(flexbox(view, node, measuring).size);
            let bases = if limited { bases.min(content) } else { bases };
            bases.max(content.min(space))
        };
        let size = Some(size);
        if vertical {
            inputs.known_dimensions.height = size;
            // Percentages have nothing to be of in a height the content gives.
            inputs.known_dimensions_are_definite.height = grows;
        } else {
            inputs.known_dimensions.width = size;
            inputs.known_dimensions_are_definite.width = true;
        }
    }
    flexbox(view, node, inputs)
}

/// Lays a marked container whose main size is not known yet out at its
/// [`flex_fraction_size`] where it has one, `inputs` given that size. Out of
/// line, with all it reads here: only the few marked containers come here,
/// and the layout of every other one would pay for its frame and what it
/// keeps across the call (so the caller reads `inputs` again after it).
#[cold]
#[inline(never)]
fn flex_fraction_layout<C, M>(
    view: &mut View<'_, C, M>,
    node: NodeId,
    inputs: &mut LayoutInput,
    vertical: bool,
) -> Option<LayoutOutput>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    let size = flex_fraction_size(view, node, inputs, vertical)?;
    if vertical {
        inputs.known_dimensions.height = Some(size);
        // Percentages have nothing to be of in a height the content gives.
        inputs.known_dimensions_are_definite.height = false;
    } else {
        inputs.known_dimensions.width = Some(size);
        inputs.known_dimensions_are_definite.width = true;
    }
    Some(flexbox(view, node, *inputs))
}

/// The main size of a flex container marked to size it from its items'
/// largest flex fraction ([`LayoutTree::set_flex_fraction`]) where its style
/// and `inputs` leave that size to its content; `None` elsewhere, and for a
/// container with an `aspectRatio`, which Taffy sizes as it does any other.
///
/// Taffy adds up what its items' contents contribute, as browsers do, so in
/// a row sized to its content items that share it equally (`flex: 1`) each
/// get the average and the widest of them wraps. This is the size CSS
/// Flexbox gives such a container instead (§9.9.1): the items flex by the
/// largest fraction any of them needs, so equal shares are each as wide as
/// the widest item.
fn flex_fraction_size<C, M>(
    view: &mut View<'_, C, M>,
    node: NodeId,
    inputs: &LayoutInput,
    vertical: bool,
) -> Option<f32>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    let none = |_, _| 0.0;
    let style = view.node(node).style.clone();
    let of = inputs.parent_size;
    let inherent = inputs.sizing_mode == SizingMode::InherentSize;
    let main_of = if vertical { of.height } else { of.width };
    if style.aspect_ratio.is_some()
        || (inherent
            && along(style.size, vertical)
                .maybe_resolve(main_of, none)
                .is_some())
    {
        return None;
    }
    let insets = style.padding.resolve_or_zero(of.width, none)
        + style.border.resolve_or_zero(of.width, none);
    // The scroll bars' gutters, as Taffy reserves them: a vertical bar's
    // across the width, a horizontal one's across the height.
    let gutter = |overflow| match overflow {
        Overflow::Scroll => style.scrollbar_width,
        _ => 0.0,
    };
    let (width_insets, height_insets) = (
        insets.left + insets.right + gutter(style.overflow.y),
        insets.top + insets.bottom + gutter(style.overflow.x),
    );
    let (main_insets, cross_insets, cross_space) = if vertical {
        (height_insets, width_insets, inputs.available_space.width)
    } else {
        (width_insets, height_insets, inputs.available_space.height)
    };
    let shares = Shares {
        node,
        vertical,
        wrap: style.flex_wrap != FlexWrap::NoWrap,
        across: percents_across(&style, inputs),
        cross_space: cross_space.map_definite_value(|space| (space - cross_insets).max(0.0)),
        gap: if vertical {
            style.gap.height
        } else {
            style.gap.width
        }
        .resolve_or_zero(None, none),
    };
    let children: Vec<NodeId> = view.child_ids(node).collect();
    let (max_content, bases) = shares.size(view, &children, AvailableSpace::MaxContent);
    let available = if vertical {
        inputs.available_space.height
    } else {
        inputs.available_space.width
    };
    let content = match available {
        AvailableSpace::MaxContent => max_content,
        AvailableSpace::MinContent => shares.size(view, &children, AvailableSpace::MinContent).0,
        // As unmarked: its content's size up to the space, unless its items'
        // bases and minimums come to more.
        AvailableSpace::Definite(space) if space - main_insets < max_content => {
            bases.max(space - main_insets)
        }
        AvailableSpace::Definite(_) => max_content,
    };
    let mut size = content + main_insets;
    if inherent {
        let adjust = |v: Option<f32>| match style.box_sizing {
            BoxSizing::BorderBox => v,
            BoxSizing::ContentBox => v.maybe_add(main_insets),
        };
        let min = adjust(along(style.min_size, vertical).maybe_resolve(main_of, none));
        let max = adjust(along(style.max_size, vertical).maybe_resolve(main_of, none));
        size = size.maybe_clamp(min, max);
    }
    Some(size.max(main_insets))
}

/// The part of `size` along a container's main axis.
fn along<T>(size: Size<T>, vertical: bool) -> T {
    if vertical { size.height } else { size.width }
}

/// What [`flex_fraction_size`] lays a container's items out in.
struct Shares {
    node: NodeId,
    vertical: bool,
    wrap: bool,
    /// The container's inner size across, where known.
    across: Option<f32>,
    /// The space across its content box.
    cross_space: AvailableSpace,
    /// The gap between items along it.
    gap: f32,
}

/// An item of [`Shares`], along the container's main axis.
struct Share {
    /// Its flex base size (border box) and that less its padding and border.
    basis: f32,
    inner: f32,
    grow: f32,
    shrink: f32,
    /// Its used minimum and its maximum size.
    min: f32,
    max: Option<f32>,
    margins: f32,
    /// Its desired flex fraction.
    fraction: f32,
}

impl Shares {
    /// The size of the container's content along its main axis under
    /// `constraint` (max- or min-content), and what its items' hypothetical
    /// sizes, margins and gaps come to on one line (the widest of them when
    /// it wraps): no less than that is laid out in a smaller space.
    fn size<C, M>(
        &self,
        view: &mut View<'_, C, M>,
        children: &[NodeId],
        constraint: AvailableSpace,
    ) -> (f32, f32)
    where
        M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
    {
        let mut items: Vec<Share> = Vec::with_capacity(children.len());
        let mut widest = 0.0f32;
        for &child in children {
            let Some((share, contribution)) = self.share(view, child, constraint) else {
                continue;
            };
            widest = widest.max(contribution + share.margins);
            items.push(share);
        }
        let gaps = self.gap * items.len().saturating_sub(1) as f32;
        // On one line the items' bases add up; wrapping, each takes a line
        // of its own at the most.
        let based = items
            .iter()
            .map(|item| item.basis.maybe_min(item.max).max(item.min) + item.margins);
        let bases = match self.wrap {
            true => based.fold(0.0, f32::max),
            false => based.sum::<f32>() + gaps,
        };
        // Items in lines of their own wrap to the widest of them.
        if self.wrap && constraint == AvailableSpace::MinContent {
            return (widest, bases);
        }
        let mut chosen = items
            .iter()
            .map(|item| item.fraction)
            .fold(f32::NEG_INFINITY, f32::max);
        // No item, or none that can shrink below a basis it is above.
        if !chosen.is_finite() {
            chosen = 0.0;
        }
        let (grow, shrink) = items
            .iter()
            .fold((0.0, 0.0), |(g, s), item| (g + item.grow, s + item.shrink));
        if chosen > 0.0 && grow < 1.0 {
            chosen /= grow;
        } else if chosen < 0.0 && shrink < 1.0 {
            chosen *= shrink;
        }
        let size = items
            .iter()
            .map(|item| {
                let flexed = if chosen > 0.0 {
                    item.grow * chosen
                } else if chosen < 0.0 && item.shrink * item.inner > 0.0 {
                    item.shrink * item.inner * chosen
                } else {
                    0.0
                };
                (item.basis + flexed).maybe_min(item.max).max(item.min) + item.margins
            })
            .sum::<f32>()
            + gaps;
        (size, bases)
    }

    /// `child` as an item under `constraint` and its contribution (without
    /// margins); `None` where it is not laid out in the container's lines.
    /// Measured as Taffy measures items for the container's content size, so
    /// the layouts it asks for come from the cache.
    fn share<C, M>(
        &self,
        view: &mut View<'_, C, M>,
        child: NodeId,
        constraint: AvailableSpace,
    ) -> Option<(Share, f32)>
    where
        M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
    {
        let none = |_, _| 0.0;
        let vertical = self.vertical;
        let s = view.node(child).style.clone();
        if s.display == Display::None || s.position.is_out_of_flow() {
            return None;
        }
        // Percentages are of the container's width, unknown along a row.
        let width = if vertical { self.across } else { None };
        let insets = s.padding.resolve_or_zero(width, none) + s.border.resolve_or_zero(width, none);
        let margin = s.margin.resolve_or_zero(width, none);
        let (pb, cross_pb, margins, cross_margins) = if vertical {
            (
                insets.top + insets.bottom,
                insets.left + insets.right,
                margin.top + margin.bottom,
                margin.left + margin.right,
            )
        } else {
            (
                insets.left + insets.right,
                insets.top + insets.bottom,
                margin.left + margin.right,
                margin.top + margin.bottom,
            )
        };
        let sized = |v: Option<f32>, insets: f32| match s.box_sizing {
            BoxSizing::BorderBox => v,
            BoxSizing::ContentBox => v.maybe_add(insets),
        };
        let pref = sized(along(s.size, vertical).maybe_resolve(None, none), pb);
        let min = sized(along(s.min_size, vertical).maybe_resolve(None, none), pb);
        let max = sized(along(s.max_size, vertical).maybe_resolve(None, none), pb);
        // Across, as Taffy measures it: in the container's inner size where
        // known, else the space, less its margins and within its own
        // minimum and maximum.
        let cross_min = sized(
            along(s.min_size, !vertical).maybe_resolve(self.across, none),
            cross_pb,
        );
        let cross_max = sized(
            along(s.max_size, !vertical).maybe_resolve(self.across, none),
            cross_pb,
        );
        let cross_space = self
            .cross_space
            .map_definite_value(|space| (self.across.unwrap_or(space) - cross_margins).max(0.0))
            .maybe_clamp(cross_min, cross_max);
        let stretched = is_stretch(
            s.align_self
                .unwrap_or(view.node(self.node).style.align_items),
        );
        let cross = sized(
            along(s.size, !vertical).maybe_resolve(self.across, none),
            cross_pb,
        )
        .maybe_clamp(cross_min, cross_max)
        .or_else(|| stretched.then(|| cross_space.into_option()).flatten());
        let (known, parent, available) = if vertical {
            (
                Size {
                    width: cross,
                    height: None,
                },
                Size {
                    width: self.across,
                    height: None,
                },
                Size {
                    width: cross_space,
                    height: constraint,
                },
            )
        } else {
            (
                Size {
                    width: None,
                    height: cross,
                },
                Size {
                    width: None,
                    height: self.across,
                },
                Size {
                    width: constraint,
                    height: cross_space,
                },
            )
        };
        let measure = |view: &mut View<'_, C, M>, space: AvailableSpace| {
            let available = if vertical {
                Size {
                    height: space,
                    ..available
                }
            } else {
                Size {
                    width: space,
                    ..available
                }
            };
            let size = view
                .compute_child_layout(
                    child,
                    LayoutInput {
                        run_mode: RunMode::ComputeSize,
                        sizing_mode: SizingMode::ContentSize,
                        axis: if vertical {
                            RequestedAxis::Vertical
                        } else {
                            RequestedAxis::Horizontal
                        },
                        known_dimensions: known,
                        known_dimensions_are_definite: Size {
                            width: true,
                            height: true,
                        },
                        parent_size: parent,
                        available_space: available,
                        vertical_margins_are_collapsible: Line::FALSE,
                    },
                    None,
                )
                .size;
            if vertical { size.height } else { size.width }
        };
        // A basis of its content's size (a keyword, or a percentage of the
        // size being worked out) is measured under the constraint.
        let basis = match sized(s.flex_basis.maybe_resolve(None, none), pb) {
            Some(basis) => basis,
            None => match pref {
                Some(pref) if s.flex_basis.is_auto() => pref,
                _ => measure(view, constraint),
            },
        }
        .max(pb);
        let inner = basis - pb;
        let scrolls = if vertical { s.overflow.y } else { s.overflow.x }.is_scroll_container();
        // The automatic minimum: what its content cannot be narrower than.
        // No minimum or maximum makes it narrower than its padding and
        // border.
        let used_min = match min {
            Some(min) => min,
            None if scrolls => 0.0,
            None => measure(view, AvailableSpace::MinContent)
                .maybe_min(pref)
                .maybe_min(max),
        }
        .max(pb);
        // The larger of its content's size and its own (§9.9.3), no more
        // than its basis where it cannot grow and no less where it cannot
        // shrink.
        let content = measure(view, constraint).maybe_max(pref);
        let (grow, shrink) = (s.flex_grow, s.flex_shrink);
        let floor = (shrink == 0.0).then_some(basis);
        let ceiling = (grow == 0.0).then_some(basis);
        let contribution = content
            .maybe_min(max.maybe_min(ceiling).or(ceiling))
            .maybe_max(min.maybe_max(floor).or(floor))
            .max(used_min);
        let diff = contribution - basis;
        let fraction = if diff > 0.0 {
            if grow >= 1.0 {
                diff / grow
            } else {
                diff * grow
            }
        } else if diff < 0.0 {
            let scaled = shrink * inner;
            if scaled > 0.0 {
                diff / scaled
            } else {
                f32::NEG_INFINITY
            }
        } else {
            0.0
        };
        Some((
            Share {
                basis,
                inner,
                grow,
                shrink,
                min: used_min,
                max,
                margins,
                fraction,
            },
            contribution,
        ))
    }
}

/// Taffy's flexbox: [`Ratios`]' where an item has an `aspectRatio`.
fn flexbox<C, M>(view: &mut View<'_, C, M>, node: NodeId, inputs: LayoutInput) -> LayoutOutput
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    if view.tree.ratios
        && view.tree.grid().is_none()
        && view
            .child_ids(node)
            .any(|child| view.node(child).style.aspect_ratio.is_some())
    {
        view.tree.column_plans.remove(&node);
        return ratio_flexbox(view, node, inputs);
    }
    if view.tree.grid().is_none()
        && !view.tree.column_plans.is_empty()
        && let Some(out) = try_incremental_column(view, node, inputs)
    {
        return out;
    }
    let out = compute_flexbox_layout(view, node, inputs);
    if view.tree.grid().is_none()
        && inputs.run_mode == RunMode::PerformLayout
        && view.tree.nodes[key(node)].children.len() >= COLUMN_PLAN_MIN
    {
        maybe_build_column_plan(view, node, inputs, &out);
    }
    out
}

fn layout_box_eq(a: &Layout, b: &Layout) -> bool {
    a.order == b.order
        && a.size == b.size
        && a.scrollbar_size == b.scrollbar_size
        && a.border == b.border
        && a.padding == b.padding
        && a.margin == b.margin
        && a.scrollable_overflow_rect == b.scrollable_overflow_rect
}

fn column_container_eligible(style: &Style) -> Option<f32> {
    if style.display != Display::Flex
        || style.flex_direction != FlexDirection::Column
        || style.flex_wrap != FlexWrap::NoWrap
        || style.direction != Direction::Ltr
        || !style.size.height.is_auto()
        || !(style.min_size.height.is_auto()
            || style.min_size.height == LengthPercentageAuto::length(0.0))
        || !style.max_size.height.is_auto()
        || !matches!(
            style.justify_content,
            taffy::JustifyContent::NORMAL
                | taffy::JustifyContent::START
                | taffy::JustifyContent::FLEX_START
        )
        || is_baseline(style.align_items)
        || (style.overflow.x == Overflow::Scroll && style.scrollbar_width > 0.0)
        || (style.overflow.y == Overflow::Scroll && style.scrollbar_width > 0.0)
    {
        return None;
    }
    let gap = style.gap.height.into_raw();
    if gap.tag() != CompactLength::LENGTH_TAG {
        return None;
    }
    let gap_y = gap.value();
    if gap_y < 0.0 || !gap_y.is_finite() {
        return None;
    }
    Some(gap_y)
}

fn is_auto_or_length(raw: CompactLength) -> bool {
    raw.is_auto() || raw.tag() == CompactLength::LENGTH_TAG
}

fn column_child_eligible<C>(tree: &LayoutTree<C>, child: NodeId) -> bool {
    let n = &tree.nodes[key(child)];
    let s = &n.style;
    s.position == Position::Relative
        && s.display != Display::None
        && s.inset.left.is_auto()
        && s.inset.right.is_auto()
        && s.inset.top.is_auto()
        && s.inset.bottom.is_auto()
        && s.flex_grow == 0.0
        && s.flex_shrink == 0.0
        && s.flex_basis.is_auto()
        && s.aspect_ratio.is_none()
        && !n.reads_parent.height
        && !s.margin.top.is_auto()
        && !s.margin.bottom.is_auto()
        && s.min_size.height.into_raw().tag() == CompactLength::LENGTH_TAG
        && is_auto_or_length(s.size.height.into_raw())
        && is_auto_or_length(s.max_size.height.into_raw())
        && !s.align_self.is_some_and(is_baseline)
        && !tree.through(child)
        && n.last.is_some()
}

fn resolve_width_dim(
    raw: CompactLength,
    content_width: f32,
    box_add_x: f32,
) -> Option<Option<f32>> {
    if raw.is_auto() {
        Some(None)
    } else if raw.tag() == CompactLength::LENGTH_TAG {
        Some(Some(raw.value() + box_add_x))
    } else if raw.tag() == CompactLength::PERCENT_TAG {
        Some(Some(raw.value() * content_width + box_add_x))
    } else {
        None
    }
}

fn child_target_width_matches(
    style: &Style,
    parent_align_items: AlignItems,
    content_width: f32,
    margin: Rect<f32>,
    insets_x: f32,
    old_width: f32,
) -> bool {
    let box_add_x = if style.box_sizing == BoxSizing::ContentBox {
        insets_x
    } else {
        0.0
    };
    let Some(pref_w) = resolve_width_dim(style.size.width.into_raw(), content_width, box_add_x)
    else {
        return false;
    };
    let Some(min_w) = resolve_width_dim(style.min_size.width.into_raw(), content_width, box_add_x)
    else {
        return false;
    };
    let Some(max_w) = resolve_width_dim(style.max_size.width.into_raw(), content_width, box_add_x)
    else {
        return false;
    };
    let expected = if let Some(w) = pref_w {
        w.maybe_min(max_w).maybe_max(min_w).max(insets_x)
    } else if style.size.width.is_auto() {
        if style.margin.left.is_auto()
            || style.margin.right.is_auto()
            || !matches!(
                style.align_self.unwrap_or(parent_align_items),
                AlignItems::NORMAL | AlignItems::STRETCH
            )
        {
            return false;
        }
        (content_width - margin.horizontal_axis_sum())
            .max(0.0)
            .maybe_min(max_w)
            .maybe_max(min_w)
            .max(insets_x)
    } else {
        return false;
    };
    expected == old_width
}

fn resolve_column_child_height<C, M>(
    view: &mut View<'_, C, M>,
    child: NodeId,
    plan: &ColumnPlan,
    old_in: &LayoutInput,
    new_margin: Rect<f32>,
    new_insets_y: f32,
    old_width: f32,
) -> Option<(f32, bool)>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    let (min_h, max_h, pref_h) = {
        let style = &view.tree.nodes[key(child)].style;
        let box_add_y = if style.box_sizing == BoxSizing::ContentBox {
            new_insets_y
        } else {
            0.0
        };
        let min_raw = style.min_size.height.into_raw();
        let min_h = if min_raw.tag() == CompactLength::LENGTH_TAG {
            Some(min_raw.value() + box_add_y)
        } else {
            return None;
        };
        let max_raw = style.max_size.height.into_raw();
        let max_h = if max_raw.is_auto() {
            None
        } else if max_raw.tag() == CompactLength::LENGTH_TAG {
            Some(max_raw.value() + box_add_y)
        } else {
            return None;
        };
        let pref_raw = style.size.height.into_raw();
        let pref_h = if pref_raw.is_auto() {
            None
        } else if pref_raw.tag() == CompactLength::LENGTH_TAG {
            Some(pref_raw.value() + box_add_y)
        } else {
            return None;
        };
        (min_h, max_h, pref_h)
    };
    if let Some(h) = pref_h {
        let target_h = h.maybe_min(max_h).maybe_max(min_h).max(new_insets_y);
        return target_h.is_finite().then_some((target_h, true));
    }
    let measure_in = LayoutInput {
        run_mode: RunMode::ComputeSize,
        sizing_mode: SizingMode::ContentSize,
        axis: RequestedAxis::Vertical,
        known_dimensions: Size {
            width: Some(old_width),
            height: None,
        },
        known_dimensions_are_definite: Size {
            width: true,
            height: false,
        },
        parent_size: old_in.parent_size,
        available_space: Size {
            width: AvailableSpace::Definite(
                (plan.content_width - new_margin.horizontal_axis_sum()).max(0.0),
            ),
            height: AvailableSpace::MaxContent,
        },
        vertical_margins_are_collapsible: Line::FALSE,
    };
    let m = view.compute_child_layout(child, measure_in, None);
    if !m.size.height.is_finite() {
        return None;
    }
    let target_h = m
        .size
        .height
        .maybe_min(max_h)
        .maybe_max(min_h)
        .max(new_insets_y);
    target_h.is_finite().then_some((target_h, false))
}

#[inline(never)]
fn maybe_build_column_plan<C, M>(
    view: &mut View<'_, C, M>,
    node: NodeId,
    inputs: LayoutInput,
    out: &LayoutOutput,
) where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    let n = &view.tree.nodes[key(node)];
    if n.children.len() < COLUMN_PLAN_MIN || n.aligned != Aligned::Edges || view.tree.through(node)
    {
        view.tree.column_plans.remove(&node);
        return;
    }
    let Some(known_width) = inputs.known_dimensions.width else {
        view.tree.column_plans.remove(&node);
        return;
    };
    let Some(gap_y) = column_container_eligible(&n.style) else {
        view.tree.column_plans.remove(&node);
        return;
    };
    let none = |_, _| 0.0;
    let padding = n
        .style
        .padding
        .resolve_or_zero(inputs.parent_size.width, none);
    let border = n
        .style
        .border
        .resolve_or_zero(inputs.parent_size.width, none);
    let insets_x = padding.left + padding.right + border.left + border.right;
    let insets_y = padding.top + padding.bottom + border.top + border.bottom;
    let content_width = (known_width - insets_x).max(0.0);
    let overflow_bottom_delta = out.size.height - out.scrollable_overflow_rect.bottom();
    if !content_width.is_finite() || overflow_bottom_delta < 0.0 || overflow_bottom_delta > insets_y
    {
        view.tree.column_plans.remove(&node);
        return;
    }
    let mut child_index = FxHashMap::with_capacity_and_hasher(n.children.len(), Default::default());
    let mut sum_h = insets_y;
    for (idx, &child) in n.children.iter().enumerate() {
        if !column_child_eligible(view.tree, child) {
            view.tree.column_plans.remove(&node);
            return;
        }
        let cn = &view.tree.nodes[key(child)];
        let Some((_, ref last_out)) = cn.last else {
            view.tree.column_plans.remove(&node);
            return;
        };
        if last_out.scrollable_overflow_rect.bottom() > last_out.size.height
            || last_out.scrollable_overflow_rect.top() < 0.0
            || last_out.scrollable_overflow_rect.left() < 0.0
            || last_out.scrollable_overflow_rect.right() > last_out.size.width
        {
            view.tree.column_plans.remove(&node);
            return;
        }
        sum_h += cn.unrounded.size.height + cn.unrounded.margin.vertical_axis_sum();
        if idx > 0 {
            sum_h += gap_y;
        }
        child_index.insert(child, idx);
    }
    if (out.size.height - sum_h).abs() > 0.01 {
        view.tree.column_plans.remove(&node);
        return;
    }
    let children_len = n.children.len();
    let align_items = n.style.align_items;
    view.tree.column_plans.insert(
        node,
        ColumnPlan {
            children_len,
            child_index,
            dirty_children: Vec::new(),
            known_width,
            content_width,
            parent_width: inputs.parent_size.width,
            align_items,
            definite_height: inputs.known_dimensions_are_definite.height,
            insets_y,
            overflow_bottom_delta,
            gap_y,
            last_output: out.clone(),
        },
    );
}

#[inline(never)]
fn try_incremental_column<C, M>(
    view: &mut View<'_, C, M>,
    node: NodeId,
    inputs: LayoutInput,
) -> Option<LayoutOutput>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    let mut plan = view.tree.column_plans.remove(&node)?;
    let n = &view.tree.nodes[key(node)];
    let eligible = n.children.len() == plan.children_len
        && n.aligned == Aligned::Edges
        && !view.tree.through(node)
        && n.style.align_items == plan.align_items
        && column_container_eligible(&n.style) == Some(plan.gap_y)
        && inputs.known_dimensions.width == Some(plan.known_width)
        && (inputs.run_mode == RunMode::ComputeSize
            || inputs.known_dimensions_are_definite.height == plan.definite_height)
        && inputs.parent_size.width == plan.parent_width
        && plan.dirty_children.len() <= COLUMN_PLAN_MAX_DIRTY
        && !plan.dirty_children.is_empty();
    if !eligible {
        return None;
    }
    if inputs.run_mode == RunMode::ComputeSize && inputs.axis != RequestedAxis::Vertical {
        view.tree.column_plans.insert(node, plan);
        return None;
    }
    let mut dirty_entries: Vec<(usize, NodeId)> = Vec::with_capacity(plan.dirty_children.len());
    for &child in &plan.dirty_children {
        let &idx = plan.child_index.get(&child)?;
        if view.tree.nodes[key(node)].children.get(idx) != Some(&child)
            || !column_child_eligible(view.tree, child)
        {
            return None;
        }
        dirty_entries.push((idx, child));
    }
    dirty_entries.sort_unstable_by_key(|&(idx, _)| idx);

    let none = |_, _| 0.0;
    if inputs.run_mode == RunMode::ComputeSize {
        if inputs.known_dimensions.height.is_some() {
            return None;
        }
        let mut total_delta = 0.0f32;
        for &(_, child) in &dirty_entries {
            let (old_layout, old_in, new_margin, new_insets_y) = {
                let cn = &view.tree.nodes[key(child)];
                let old_layout = cn.unrounded;
                let (old_in, _) = cn.last.clone()?;
                let new_padding = cn
                    .style
                    .padding
                    .resolve_or_zero(Some(plan.content_width), none);
                let new_border = cn
                    .style
                    .border
                    .resolve_or_zero(Some(plan.content_width), none);
                let new_margin = cn
                    .style
                    .margin
                    .resolve_or_zero(Some(plan.content_width), none);
                if new_padding != old_layout.padding
                    || new_border != old_layout.border
                    || new_margin != old_layout.margin
                {
                    return None;
                }
                let insets_x = new_padding.horizontal_axis_sum() + new_border.horizontal_axis_sum();
                let insets_y = new_padding.vertical_axis_sum() + new_border.vertical_axis_sum();
                if !child_target_width_matches(
                    &cn.style,
                    plan.align_items,
                    plan.content_width,
                    new_margin,
                    insets_x,
                    old_layout.size.width,
                ) {
                    return None;
                }
                (old_layout, old_in, new_margin, insets_y)
            };
            let (target_h, _) = resolve_column_child_height(
                view,
                child,
                &plan,
                &old_in,
                new_margin,
                new_insets_y,
                old_layout.size.width,
            )?;
            total_delta += target_h - old_layout.size.height;
        }
        let new_h = (plan.last_output.size.height + total_delta).max(plan.insets_y);
        view.tree.column_plans.insert(node, plan);
        return Some(LayoutOutput::from_outer_size(Size {
            width: inputs.known_dimensions.width.unwrap_or(0.0),
            height: new_h,
        }));
    }

    // Pass 1: resolve target height for each dirty child and total container delta.
    let mut pending = Vec::with_capacity(dirty_entries.len());
    let mut total_delta = 0.0f32;
    for &(idx, child) in &dirty_entries {
        let (old_layout, old_in, new_margin, new_insets_y) = {
            let cn = &view.tree.nodes[key(child)];
            let old_layout = cn.unrounded;
            let (old_in, _) = cn.last.clone()?;
            let new_padding = cn
                .style
                .padding
                .resolve_or_zero(Some(plan.content_width), none);
            let new_border = cn
                .style
                .border
                .resolve_or_zero(Some(plan.content_width), none);
            let new_margin = cn
                .style
                .margin
                .resolve_or_zero(Some(plan.content_width), none);
            if new_padding != old_layout.padding
                || new_border != old_layout.border
                || new_margin != old_layout.margin
            {
                return None;
            }
            let insets_x = new_padding.horizontal_axis_sum() + new_border.horizontal_axis_sum();
            let insets_y = new_padding.vertical_axis_sum() + new_border.vertical_axis_sum();
            if !child_target_width_matches(
                &cn.style,
                plan.align_items,
                plan.content_width,
                new_margin,
                insets_x,
                old_layout.size.width,
            ) {
                return None;
            }
            (old_layout, old_in, new_margin, insets_y)
        };
        let (target_h, definite_h) = resolve_column_child_height(
            view,
            child,
            &plan,
            &old_in,
            new_margin,
            new_insets_y,
            old_layout.size.width,
        )?;
        total_delta += target_h - old_layout.size.height;
        pending.push((
            idx, child, old_layout, old_in, new_margin, target_h, definite_h,
        ));
    }

    let new_h = (plan.last_output.size.height + total_delta).max(plan.insets_y);
    if inputs.known_dimensions.height.is_some_and(|kh| kh != new_h) {
        return None;
    }
    let new_container_inner_h = (new_h - plan.insets_y).max(0.0);

    // Pass 2: run final PerformLayout for each dirty child against updated container height.
    let mut updates: Vec<(usize, NodeId, LayoutOutput, Layout)> = Vec::with_capacity(pending.len());
    let mut running_delta = 0.0f32;
    for (idx, child, old_layout, old_in, new_margin, target_h, definite_h) in pending {
        let final_in = LayoutInput {
            known_dimensions: Size {
                width: Some(old_layout.size.width),
                height: Some(target_h),
            },
            known_dimensions_are_definite: Size {
                width: old_in.known_dimensions_are_definite.width,
                height: plan.definite_height || definite_h,
            },
            parent_size: Size {
                width: old_in.parent_size.width,
                height: old_in.parent_size.height.map(|_| new_container_inner_h),
            },
            available_space: Size {
                width: old_in.available_space.width,
                height: AvailableSpace::Definite(
                    (new_container_inner_h - new_margin.vertical_axis_sum()).max(0.0),
                ),
            },
            ..old_in
        };
        let new_out = view.compute_child_layout(child, final_in, None);
        if new_out.size.width != old_layout.size.width
            || new_out.size.height != target_h
            || new_out.scrollable_overflow_rect.bottom() > new_out.size.height
            || new_out.scrollable_overflow_rect.top() < 0.0
            || new_out.scrollable_overflow_rect.left() < 0.0
            || new_out.scrollable_overflow_rect.right() > new_out.size.width
            || !new_out.size.height.is_finite()
        {
            return None;
        }
        let new_layout = Layout {
            location: Point {
                x: old_layout.location.x,
                y: old_layout.location.y + running_delta,
            },
            size: new_out.size,
            scrollbar_size: old_layout.scrollbar_size,
            border: old_layout.border,
            padding: old_layout.padding,
            margin: old_layout.margin,
            scrollable_overflow_rect: new_out.scrollable_overflow_rect,
            order: old_layout.order,
        };
        running_delta += new_out.size.height - old_layout.size.height;
        updates.push((idx, child, new_out, new_layout));
    }

    // Pass 3: apply dirty child layouts and shift trailing siblings in one pass.
    let children = std::mem::take(&mut view.tree.nodes[key(node)].children);
    let mut seg_delta = 0.0f32;
    for (u_i, &(idx, child, ref new_out, new_layout)) in updates.iter().enumerate() {
        let old_h = view.tree.nodes[key(child)].unrounded.size.height;
        view.tree.set_unrounded(child, new_layout);
        seg_delta += new_out.size.height - old_h;
        let next_idx = updates.get(u_i + 1).map_or(children.len(), |u| u.0);
        if seg_delta != 0.0 {
            for &sib in &children[idx + 1..next_idx] {
                let y = view.tree.nodes[key(sib)].unrounded.location.y;
                view.tree.shift_child_y(sib, y + seg_delta);
            }
        }
    }
    view.tree.nodes[key(node)].children = children;
    view.tree.mark_stale(node);

    let new_h = (plan.last_output.size.height + seg_delta).max(plan.insets_y);
    let mut new_out = plan.last_output.clone();
    new_out.size.height = new_h;
    let o = new_out.scrollable_overflow_rect;
    new_out.scrollable_overflow_rect = taffy::ScrollableOverflow::new(
        Rect {
            left: o.left(),
            right: o.right(),
            top: o.top(),
            bottom: (new_h - plan.overflow_bottom_delta).max(0.0),
        },
        o.is_reversed(),
    );
    plan.dirty_children.clear();
    plan.last_output = new_out.clone();
    view.tree.column_plans.insert(node, plan);
    Some(new_out)
}

/// [`flexbox`] of a container with an item that has an `aspectRatio`. Taffy
/// reads an item's style many times, so what such items need is compiled
/// apart: asked in the one flexbox it cost every item of every container.
#[inline(never)]
fn ratio_flexbox<C, M>(view: &mut View<'_, C, M>, node: NodeId, inputs: LayoutInput) -> LayoutOutput
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    let style = view.node(node).style.clone();
    let mut ratios = Ratios {
        view,
        flexed: Flexed {
            style,
            inputs,
            last: Cell::new((std::ptr::null(), ItemRatio::default())),
        },
    };
    compute_flexbox_layout(&mut ratios, node, inputs)
}

/// How many boxes inside each other may be laid out at a width worked out
/// first (`compute_flex_layout`). Each lays the ones in it out at a width of
/// its own, so the layouts would multiply with every level (a thread of
/// replies). Where more are inside each other, around a box and in it, none
/// of them is: they cost what they do without this, and a percentage of
/// their width counts for nothing in their height.
const WIDTHS_IN: u8 = 3;

/// How many boxes that take a percentage of the width are inside each other
/// around an image where its natural size gives them theirs, the innermost
/// ones. Each lays out what is in it at widths of its own, so with no limit
/// the layouts multiply with every level: a box with this many in it is laid
/// out as if no image was there.
const IMAGE_WIDTHS: u8 = 3;

/// What the images in a node do to its width ([`View::images_in`]), in one
/// byte of the node: two flags and, up to [`IMAGE_WIDTHS`], how many boxes
/// that take a percentage of the width are inside each other around one.
#[derive(Clone, Copy)]
pub(super) struct Images(NonZeroU8);

impl Images {
    const NONE: Self = Self(NonZeroU8::MIN);

    fn new(natural: bool, read_height: bool) -> Self {
        Self(Self::NONE.0 | (u8::from(natural) << 1) | (u8::from(read_height) << 2))
    }

    fn widths(self) -> u8 {
        self.0.get() >> 3
    }

    /// These and `other`, next to each other.
    fn with(self, other: Self) -> Self {
        let widths = self.widths().max(other.widths());
        let flags = (self.0 | other.0).get() & 6;
        Self(Self::NONE.0 | flags | (widths << 3))
    }

    /// These, in a box that takes a percentage of the width.
    fn nested(self) -> Self {
        let widths = (self.widths() + 1).min(IMAGE_WIDTHS);
        self.with(Self(Self::NONE.0 | (widths << 3)))
    }

    /// Whether one gives it its natural size: not one whose `width` or
    /// `height` is a percentage. Applied to the width it gives the boxes
    /// around it, that would narrow them again.
    fn natural(self) -> bool {
        self.0.get() & 2 != 0 && self.widths() < IMAGE_WIDTHS
    }

    /// Whether one, or a box with an `aspectRatio`, takes a percentage of
    /// its parent's height, and its width from it.
    fn read_height(self) -> bool {
        self.0.get() & 4 != 0
    }
}

/// What a node reads of its parent's size ([`reads_parent`]): in two bytes, as
/// every node has one.
#[derive(Clone, Copy)]
struct ReadsParent {
    width: ReadsWidth,
    height: bool,
}

/// Whether a node reads its parent's width.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadsWidth {
    No,
    /// Only as a maximum of all of it, which changes nothing where its content
    /// fits in that.
    AtMost,
    /// Any other way.
    Share,
}

impl ReadsParent {
    #[inline]
    fn width(self) -> bool {
        self.width != ReadsWidth::No
    }
}

/// Whether a node styled `style` reads its parent's width and its parent's
/// height: a percentage (or `calc`) in its size, minimum or maximum size
/// that way, and for the width in its padding, border or margins, which
/// resolve against the parent's width. Nothing else in a node's own layout
/// reads its parent's size: what it holds is laid out in its own, and where
/// it goes, its own inset included, its parent works out.
fn reads_parent(style: &Style) -> ReadsParent {
    let max = style.max_size.width.into_raw();
    let sides = |r: Rect<CompactLength>| {
        around_bits(r.left) | around_bits(r.right) | around_bits(r.top) | around_bits(r.bottom)
    };
    // All of them, with no branch for each: every style that is set comes here.
    let apart_from_maximum = around_bits(style.size.width.into_raw())
        | around_bits(style.min_size.width.into_raw())
        | sides(style.padding.map(|v| v.into_raw()))
        | sides(style.border.map(|v| v.into_raw()))
        | sides(style.margin.map(|v| v.into_raw()));
    let height = around_bits(style.size.height.into_raw())
        | around_bits(style.min_size.height.into_raw())
        | around_bits(style.max_size.height.into_raw());
    ReadsParent {
        width: if apart_from_maximum != 0 {
            ReadsWidth::Share
        } else if around_bits(max) == 0 {
            ReadsWidth::No
        } else if is_percent(max) && max.value() == 1.0 {
            ReadsWidth::AtMost
        } else {
            ReadsWidth::Share
        },
        height: height != 0,
    }
}

/// 0 where `v` is not of what is around the box: a length or `auto`, whose
/// tags differ in one bit.
#[inline(always)]
fn around_bits(v: CompactLength) -> usize {
    const BOTH: usize = CompactLength::LENGTH_TAG & CompactLength::AUTO_TAG;
    const EITHER: usize = CompactLength::LENGTH_TAG ^ CompactLength::AUTO_TAG;
    const { assert!(EITHER.is_power_of_two()) };
    (v.tag() & !EITHER) ^ BOTH
}

/// Whether a leaf that answered `was` to `input` and now answers `now`
/// leaves every layout computed from that answer standing: the same
/// answer, or one whose scrollable overflow alone changed, inside its
/// border box both times (a text's lines narrower or wider within the
/// width it is given). A box adds its overflow to its parent's only where
/// the overflow leaves the box (`compute_scrollable_overflow_contribution`
/// in Taffy), and a leaf's own overflow is read only by a scroll view's
/// extent, which no leaf has.
fn answers_alike(
    was: &LayoutOutput,
    now: &LayoutOutput,
    input: &LayoutInput,
    style: &Style,
) -> bool {
    if was == now {
        return true;
    }
    let mut same = now.clone();
    same.scrollable_overflow_rect = was.scrollable_overflow_rect;
    if same != *was {
        return false;
    }
    use taffy::ResolveOrZero as _;
    let border = style
        .border
        .resolve_or_zero(input.parent_size.width, |_, _| 0.0);
    let size = now.size;
    let inside = |o: taffy::ScrollableOverflow| {
        o.left() + border.left >= 0.0
            && o.top() + border.top >= 0.0
            && o.right() + border.left <= size.width
            && o.bottom() + border.top <= size.height
    };
    inside(was.scrollable_overflow_rect) && inside(now.scrollable_overflow_rect)
}

/// Whether an item styled `style` in a container styled `parent` has the same
/// size whatever is in either.
fn fixed(style: &Style, parent: &Style) -> bool {
    style.position.is_out_of_flow()
        || parent.display == Display::Flex && is_definite_in_flex(style, parent, false)
}

/// Whether an item styled `style` can be as wide as its content in a
/// container styled `parent` that is not.
fn hugs(style: &Style, parent: &Style) -> bool {
    if !style.size.width.is_auto() {
        return false;
    }
    if style.position.is_out_of_flow() {
        return true;
    }
    if parent.display != Display::Flex {
        return false;
    }
    if is_row(parent.flex_direction) {
        return style.flex_grow == 0.0 || is_auto(style.flex_basis.into_raw());
    }
    let align = style.align_self.unwrap_or(parent.align_items);
    align.keyword() != taffy::AlignItemsKeyword::Stretch
}

/// Maximum ancestor hops [`LayoutTree::has_definite_box`] walks when resolving
/// percentage, `flex-1` or stretched sizes against definite ancestors.
const MAX_DEFINITE_DEPTH: usize = 64;

fn is_length(v: taffy::CompactLength) -> bool {
    v.tag() == taffy::CompactLength::LENGTH_TAG
}

fn is_percent(v: taffy::CompactLength) -> bool {
    v.tag() == taffy::CompactLength::PERCENT_TAG
}

fn is_auto(v: taffy::CompactLength) -> bool {
    v.tag() == taffy::CompactLength::AUTO_TAG
}

fn is_definite_dim(v: taffy::CompactLength, parent_definite: bool) -> bool {
    is_length(v) || (is_percent(v) && parent_definite)
}

fn is_non_intrinsic_bound(v: taffy::CompactLength, parent_definite: bool) -> bool {
    is_auto(v) || is_definite_dim(v, parent_definite)
}

fn is_stretch(align: taffy::AlignItems) -> bool {
    matches!(
        align.keyword(),
        taffy::AlignItemsKeyword::Stretch | taffy::AlignItemsKeyword::Normal
    )
}

/// Whether an out-of-flow node (`position: absolute` or `fixed`) has a
/// definite border-box size on both axes against its containing block.
fn is_definite_oof(style: &Style) -> bool {
    let w = style.size.width.into_raw();
    let h = style.size.height.into_raw();
    let x_def = is_definite_dim(w, true)
        || (is_auto(w)
            && is_definite_dim(style.inset.left.into_raw(), true)
            && is_definite_dim(style.inset.right.into_raw(), true));
    let y_def = is_definite_dim(h, true)
        || (is_auto(h)
            && is_definite_dim(style.inset.top.into_raw(), true)
            && is_definite_dim(style.inset.bottom.into_raw(), true));
    x_def
        && y_def
        && is_non_intrinsic_bound(style.min_size.width.into_raw(), true)
        && is_non_intrinsic_bound(style.min_size.height.into_raw(), true)
        && is_non_intrinsic_bound(style.max_size.width.into_raw(), true)
        && is_non_intrinsic_bound(style.max_size.height.into_raw(), true)
}

/// Whether an in-flow flex item styled `style` inside a flex container styled
/// `parent` has its size and flex contributions on both axes determined without
/// reading its descendants, given whether `parent` has a definite box on both
/// axes (`parent_definite`).
fn is_definite_in_flex(style: &Style, parent: &Style, parent_definite: bool) -> bool {
    let vertical = matches!(
        parent.flex_direction,
        FlexDirection::Column | FlexDirection::ColumnReverse
    );
    let (size_main, size_cross) = if vertical {
        (style.size.height.into_raw(), style.size.width.into_raw())
    } else {
        (style.size.width.into_raw(), style.size.height.into_raw())
    };
    let (min_main, min_cross) = if vertical {
        (
            style.min_size.height.into_raw(),
            style.min_size.width.into_raw(),
        )
    } else {
        (
            style.min_size.width.into_raw(),
            style.min_size.height.into_raw(),
        )
    };
    let (max_main, max_cross) = if vertical {
        (
            style.max_size.height.into_raw(),
            style.max_size.width.into_raw(),
        )
    } else {
        (
            style.max_size.width.into_raw(),
            style.max_size.height.into_raw(),
        )
    };
    let overflow_main = if vertical {
        style.overflow.y
    } else {
        style.overflow.x
    };
    let basis = style.flex_basis.into_raw();

    // Main axis: flex base size, min-size (CSS Flexbox §4.5 automatic minimum
    // size), and max-size must not read the item's descendants.
    let basis_ok = if is_auto(basis) {
        is_definite_dim(size_main, parent_definite)
    } else {
        // A non-auto basis (e.g. `flex-1`'s `0` or a percentage basis) is safe
        // when the parent's own box is definite, so the parent is never
        // measured under `MaxContent`/`MinContent` where `flex-grow`/`shrink`
        // would inspect content sizes.
        parent_definite && is_definite_dim(basis, true)
    };
    if !basis_ok || !is_non_intrinsic_bound(max_main, parent_definite) {
        return false;
    }
    let min_main_explicit = is_definite_dim(min_main, parent_definite)
        || (is_auto(min_main)
            && matches!(
                overflow_main,
                taffy::Overflow::Hidden | taffy::Overflow::Scroll
            ));
    // Under CSS Flexbox §4.5, automatic minimum size is capped at the specified
    // main size (`flex_basis: auto` + definite `size_main`), so it cannot clamp
    // an item that neither shrinks nor has a `max-size` below that size.
    let min_main_unused = is_auto(min_main)
        && style.flex_shrink == 0.0
        && is_auto(max_main)
        && is_auto(basis)
        && is_definite_dim(size_main, parent_definite);
    if !(min_main_explicit || min_main_unused) {
        return false;
    }

    // Cross axis: definite length/percentage, or stretched in a single-line
    // flex container with a definite cross size and non-auto cross margins.
    if !is_non_intrinsic_bound(min_cross, parent_definite)
        || !is_non_intrinsic_bound(max_cross, parent_definite)
    {
        return false;
    }
    if is_definite_dim(size_cross, parent_definite) {
        return true;
    }
    let cross_margins_fixed = if vertical {
        !is_auto(style.margin.left.into_raw()) && !is_auto(style.margin.right.into_raw())
    } else {
        !is_auto(style.margin.top.into_raw()) && !is_auto(style.margin.bottom.into_raw())
    };
    parent_definite
        && parent.flex_wrap == FlexWrap::NoWrap
        && is_auto(size_cross)
        && is_stretch(style.align_self.unwrap_or(parent.align_items))
        && cross_margins_fixed
}

/// Whether a boundary that gave `was` to its parent's last full layout and now
/// gives `now` leaves its parent's layout standing: every field its parent reads
/// matches, and on each axis where its overflow propagates (`Overflow::Visible`),
/// its scrollable overflow either did not change or stayed inside its border box
/// both times.
fn boundary_output_stands(
    was: &LayoutOutput,
    now: &LayoutOutput,
    input: &LayoutInput,
    style: &Style,
) -> bool {
    if was == now {
        return true;
    }
    let mut same = now.clone();
    same.scrollable_overflow_rect = was.scrollable_overflow_rect;
    if same != *was {
        return false;
    }
    let was_o = was.scrollable_overflow_rect;
    let now_o = now.scrollable_overflow_rect;
    if was_o.is_reversed() != now_o.is_reversed() {
        return false;
    }
    use taffy::ResolveOrZero as _;
    let border = style
        .border
        .resolve_or_zero(input.parent_size.width, |_, _| 0.0);
    let size = now.size;
    let x_stands = style.overflow.x != taffy::Overflow::Visible
        || (was_o.left() == now_o.left() && was_o.right() == now_o.right())
        || (was_o.left() + border.left >= 0.0
            && was_o.right() + border.left <= size.width
            && now_o.left() + border.left >= 0.0
            && now_o.right() + border.left <= size.width);
    let y_stands = style.overflow.y != taffy::Overflow::Visible
        || (was_o.top() == now_o.top() && was_o.bottom() == now_o.bottom())
        || (was_o.top() + border.top >= 0.0
            && was_o.bottom() + border.top <= size.height
            && now_o.top() + border.top >= 0.0
            && now_o.bottom() + border.top <= size.height);
    x_stands && y_stands
}

/// Whether `style` is a view's that nothing styles: React Native's
/// defaults ([`crate::style::unstyled_layout`]), in either direction.
fn unstyled(style: &Style) -> bool {
    let mut plain = crate::style::unstyled_layout();
    plain.direction = style.direction;
    *style == plain
}

fn is_baseline(align: taffy::AlignItems) -> bool {
    align.keyword() == taffy::AlignItemsKeyword::Baseline
}

fn has_baseline(style: &Style) -> bool {
    is_baseline(style.align_items) || style.align_self.is_some_and(is_baseline)
}

fn aligns_items_by_baseline(style: &Style) -> bool {
    match style.display {
        Display::Flex => matches!(
            style.flex_direction,
            FlexDirection::Row | FlexDirection::RowReverse
        ),
        Display::Grid => true,
        _ => false,
    }
}

/// How a leaf is aligned in its layout context, which its measure is told:
/// only a leaf whose first baseline can be read by an ancestor's baseline
/// alignment gives its layout a baseline (a text's first line's), which
/// would be work wasted on any other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Aligned {
    /// By its baseline (`align-items: baseline`, `align-self: baseline`, on
    /// itself or an ancestor whose baseline comes from it).
    Baseline,
    /// By its edges or center: every other alignment.
    Edges,
}

/// The tree being laid out, with what measures its leaves: what Taffy's
/// algorithms run over.
struct View<'t, C, M> {
    tree: &'t mut LayoutTree<C>,
    measure: M,
    /// In a terminal, what the nodes being laid out read of the boxes around
    /// them (`terminal_layout::Tree::around`), and what they read of it.
    around: Around,
    reads: Cell<Reads>,
    /// While a node is laid out, 0 where its own width does not come from
    /// its content; else one more than how many boxes with items that read
    /// their width are inside each other around those items, the node
    /// included ([`Self::nest_in`]).
    nest: u8,
}

impl<C, M> View<'_, C, M>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    /// In a terminal, what is around `node`, the first one laid out.
    fn around_first(&mut self, node: NodeId) {
        if let Some(grid) = self.tree.grid() {
            if self.tree.parent(node).is_none() {
                self.tree.set_left(node, None);
                self.tree.nodes[key(node)].marks |= mark::ROOT;
            }
            self.around = terminal_layout::around_at(self, grid, node);
        }
    }

    /// What `node`'s layouts are cached by that its input does not tell.
    fn keyed_place(&self, node: NodeId) -> Place {
        match self.tree.grid() {
            Some(_) => {
                let n = self.node(node);
                (self.around.key(n.reads)).in_other_surface(n.marks & mark::OTHER_SURFACE != 0)
            }
            None => Place::new(self.keyed_nest(node).into()),
        }
    }

    fn node(&self, node: NodeId) -> &LayoutNode<C> {
        &self.tree.nodes[key(node)]
    }

    /// A column whose width comes from its content asks a stretched item for
    /// its height in all of the space offered. An image's height follows its
    /// width and gives the column its width back, so the image and the boxes
    /// around it filled that space. As in CSS, an item with an image in it
    /// is asked at the width its content gives it, here within that space.
    fn fit_image(&mut self, node: NodeId, inputs: &mut LayoutInput) {
        let Some(space) = inputs.known_dimensions.width else {
            return;
        };
        if inputs.run_mode == RunMode::ComputeSize
            && inputs.axis == RequestedAxis::Vertical
            && inputs.known_dimensions.height.is_none()
            && inputs.parent_size.width.is_none()
            && self.images_in(node).natural()
            && self.tree.layout_parent(node).is_some_and(|parent| {
                let style = &self.node(parent).style;
                style.display == Display::Flex
                    && !is_row(style.flex_direction)
                    && self.images_in(parent).natural()
            })
        {
            let mut content = *inputs;
            content.known_dimensions.width = None;
            content.axis = RequestedAxis::Horizontal;
            let width = self.compute_child_layout(node, content, None).size.width;
            inputs.known_dimensions.width = Some(width.min(space));
        }
    }

    /// The images `node`'s width may come from: itself, or those in it with
    /// no width in points on the way.
    fn images_in(&self, node: NodeId) -> Images {
        let n = self.node(node);
        let size = n.style.size;
        if self.tree.grid().is_some()
            || n.style.display == Display::None
            || size.width.into_raw().tag() == taffy::CompactLength::LENGTH_TAG
        {
            return Images::NONE;
        }
        if let Some(images) = n.cache.images.get() {
            return images;
        }
        let images = if n.context.as_deref().is_some_and(self.tree.replaced) {
            let percent = is_percent(size.width.into_raw()) || is_percent(size.height.into_raw());
            Images::new(!percent, n.reads_parent.height)
        } else {
            let ratio = n.style.aspect_ratio.is_some() && n.reads_parent.height;
            let mut images = Images::new(false, ratio);
            for child in self.child_ids(node) {
                let c = self.node(child);
                if !c.style.position.is_out_of_flow() {
                    let inner = self.images_in(child);
                    let nests = c.reads_parent.width() && c.context.is_none() && inner.natural();
                    images = images.with(if nests { inner.nested() } else { inner });
                    // A box that takes a percentage of the height gives it to
                    // the image in it, and has its width from there.
                    let from_height = inner.natural() && c.reads_parent.height;
                    images = images.with(Images::new(false, from_height));
                }
            }
            images
        };
        n.cache.images.set(Some(images));
        images
    }

    /// Measures the leaf `node` with `inputs` (with no style of its own
    /// when `plain`: a terminal's), recording the answer
    /// ([`LayoutNode::measured`]).
    fn measure_leaf(&mut self, node: NodeId, inputs: LayoutInput, plain: bool) -> LayoutOutput {
        let tree = &mut *self.tree;
        let n = &mut tree.nodes[key(node)];
        let aligned = if plain || inputs.run_mode != RunMode::PerformLayout || n.context.is_none() {
            Aligned::Edges
        } else {
            n.aligned
        };
        let style = if plain { &tree.plain } else { &n.style };
        let output = (self.measure)(inputs, node, n.context.as_deref_mut(), style, aligned);
        if let Some(measured) = &mut n.measured
            && !measured.iter().any(|(asked, _)| *asked == inputs)
        {
            if measured.len() < MEASURED {
                // A layout asks most leaves twice (a measuring pass, then
                // the final one): room for that, then for one more at a
                // time, not the four a growing `Vec` starts with.
                measured.reserve_exact(if measured.is_empty() { 2 } else { 1 });
                measured.push((inputs, output.clone()));
            } else {
                n.measured = None;
            }
        }
        output
    }

    /// The parent's size the layouts of node `n` are cached by for `input`:
    /// what it reads of it only (a terminal's layout reads all of it). It is
    /// laid out with all of it.
    fn keyed_parent(&self, n: &LayoutNode<C>, input: &LayoutInput) -> Size<Option<f32>> {
        let mut parent = input.parent_size;
        if self.tree.grid().is_none() {
            let reads = n.reads_parent;
            if !reads.width() {
                let known = n.reads.has(Reads::PARENT) && parent.width.is_some();
                parent.width = known.then_some(0.0);
            }
            if !reads.height {
                parent.height = None;
            }
        }
        parent
    }

    /// The items in `node` that read the width of the box they are in, the
    /// boxes inside each other counted up to [`WIDTHS_IN`]. What is in a
    /// node of a fixed size does not count ([`fixed`]): a change in there
    /// leaves the caches above it, and so this count. A node that is a
    /// relayout boundary only in a parent of a definite size (`flex: 1`)
    /// counts: the count matters for boxes sized by their content.
    fn widths_in(&self, node: NodeId) -> Widths {
        if let Some(found) = self.node(node).cache.widths_in.get() {
            return found;
        }
        let mut under = 0;
        for child in self.child_ids(node) {
            // A leaf, as most items are, has none in it: only its own gap,
            // of a row that is empty, counts.
            let c = self.node(child);
            if (!c.children.is_empty() || is_percent(c.style.gap.width.into_raw()))
                && !fixed(&c.style, &self.node(node).style)
            {
                let inner = self.widths_in(child);
                under = under.max(inner.under() + u8::from(inner.own()));
            }
        }
        let widths = Widths::new(self.items_read_width(node).0, under.min(WIDTHS_IN));
        self.node(node).cache.widths_in.set(Some(widths));
        widths
    }

    /// [`Self::nest`] while `node` is laid out, `around` being what it is
    /// while its parent is: asked only where it counts, and not at all where
    /// it is known to be 0 (`nested` false).
    fn nest_in(&self, node: NodeId, nested: bool, around: impl FnOnce() -> u8) -> u8 {
        let style = &self.node(node).style;
        let width = style.size.width.into_raw();
        // Neither in a nest nor as wide as its content ([`hugs`]).
        if is_length(width) || !nested && !is_auto(width) {
            return 0;
        }
        let (around, hugs) = match self.tree.layout_parent(node) {
            Some(parent) => {
                let parent = &self.node(parent).style;
                // Laid out as if nothing was around it.
                let around = if !nested || fixed(style, parent) {
                    0
                } else {
                    around()
                };
                (around, hugs(style, parent))
            }
            None => (around(), false),
        };
        if around == 0 && !hugs {
            return 0;
        }
        (around.max(1) + u8::from(self.widths_in(node).own())).min(WIDTHS_IN + 2)
    }

    /// [`Self::nest`] while the parent of `node` is laid out.
    fn nest_around(&self, node: NodeId) -> u8 {
        let parent = self.tree.layout_parent(node);
        parent.map_or(0, |parent| {
            self.nest_in(parent, true, || self.nest_around(parent))
        })
    }

    /// The part of [`Self::nest`] that `node`'s layouts are cached by: it
    /// changes nothing where no item reads the width of its box.
    fn keyed_nest(&self, node: NodeId) -> u8 {
        if self.nest == 0 || self.node(node).children.is_empty() {
            return 0;
        }
        let widths = self.widths_in(node);
        if widths.own() || widths.under() > 0 {
            self.nest
        } else {
            0
        }
    }

    /// Whether an item of `node` reads its width, and whether one that does
    /// has its width from its height: an image, or in a row what an
    /// `aspectRatio` sizes. In a row an item's `flexBasis` and the gap
    /// between two of them are widths too.
    fn items_read_width(&self, node: NodeId) -> (bool, bool) {
        let n = self.node(node);
        let row = is_row(n.style.flex_direction);
        let mut reads = row && is_percent(n.style.gap.width.into_raw());
        for child in self.child_ids(node) {
            let n = self.node(child);
            if (n.reads_parent.width() || row && is_percent(n.style.flex_basis.into_raw()))
                && !n.style.position.is_out_of_flow()
            {
                reads = true;
                if n.context.as_deref().is_some_and(self.tree.replaced)
                    || row && self.ratio_container(child).is_some()
                {
                    return (true, true);
                }
            }
        }
        (reads, false)
    }

    /// The flex container `node` is an item of, where the item's
    /// `aspectRatio` gives its cross size: `width` and `height` do not.
    fn ratio_container(&self, node: NodeId) -> Option<&Style> {
        let style = &self.node(node).style;
        style.aspect_ratio.filter(|r| *r > 0.0)?;
        if style.display == Display::None
            || style.position.is_out_of_flow()
            || self.tree.grid().is_some()
        {
            return None;
        }
        let parent = &self.node(self.tree.layout_parent(node)?).style;
        let cross = if is_row(parent.flex_direction) {
            style.size.height
        } else {
            style.size.width
        };
        (parent.display == Display::Flex && cross.is_auto() && flexing_sets_ratio(style, parent))
            .then_some(parent)
    }

    /// The cross size a flex container asks of `node`, its item, when the
    /// item's `aspectRatio` gives it: from the main size flexing gave the
    /// item (`flex: 1` in a row is as tall as it grew wide), as CSS does.
    /// Taffy asks for the size of the content there, so a box without any
    /// had no height. With it, the input to measure the content with where
    /// that may make it larger ([`Self::content_enlarges`]).
    ///
    /// A column whose own width comes from its items is measured first, and
    /// CSS measures them as they are before flexing: by the ratio of the
    /// `height` in their style, or else by their content.
    ///
    /// Asked again each time and not cached: it depends on the direction of
    /// the container, which the inputs do not tell.
    fn ratio_cross_size(
        &self,
        node: NodeId,
        inputs: &LayoutInput,
    ) -> Option<(Size<f32>, Option<LayoutInput>)> {
        let style = &self.node(node).style;
        let ratio = style.aspect_ratio?;
        if inputs.run_mode != RunMode::ComputeSize || inputs.sizing_mode != SizingMode::ContentSize
        {
            return None;
        }
        let row = match (inputs.known_dimensions, inputs.axis) {
            (
                Size {
                    width: Some(_),
                    height: None,
                },
                RequestedAxis::Vertical,
            ) => true,
            (
                Size {
                    width: None,
                    height: Some(_),
                },
                RequestedAxis::Horizontal,
            ) => false,
            _ => return None,
        };
        if is_row(self.ratio_container(node)?.flex_direction) != row {
            return None;
        }
        let parent = inputs.parent_size;
        let none = |_, _| 0.0;
        let insets = (style.padding.resolve_or_zero(parent.width, none)
            + style.border.resolve_or_zero(parent.width, none))
        .sum_axes();
        // The ratio is of the box `width` and `height` size.
        let edges = match style.box_sizing {
            BoxSizing::BorderBox => Size::ZERO,
            BoxSizing::ContentBox => insets,
        };
        let enlarged = self.content_enlarges(node, row).then_some(*inputs);
        if let Some(width) = inputs.known_dimensions.width {
            let height = (width - edges.width).max(0.0) / ratio + edges.height;
            return Some((Size { width, height }, enlarged));
        }
        let flexed = inputs.known_dimensions.height?;
        let wide = |height: f32| Size {
            width: (height - edges.height).max(0.0) * ratio + edges.width,
            height: flexed,
        };
        if parent.width.is_some() {
            return Some((wide(flexed), enlarged));
        }
        let resolve = |v: LengthPercentageAuto| v.maybe_resolve(parent.height, none);
        if let Some(height) = style.size.height.maybe_resolve(parent.height, none) {
            let height = height.maybe_clamp(
                resolve(style.min_size.height),
                resolve(style.max_size.height),
            );
            return Some((wide((height + edges.height).max(insets.height)), enlarged));
        }
        let mut content = *inputs;
        content.known_dimensions.height = None;
        Some((wide(insets.height), Some(content)))
    }

    /// Whether content larger than the cross size `node`'s `aspectRatio`
    /// gives makes it larger, in a row or a column: CSS's automatic minimum
    /// size, where `minHeight` (in a row) is written `auto`. An image and a
    /// box that clips have none. Nor is there one to measure where a child
    /// takes its size from the one the ratio gives: a percentage of it, or
    /// a share (`flex: 1`).
    fn content_enlarges(&self, node: NodeId, row: bool) -> bool {
        let replaced = |n: &LayoutNode<C>| n.context.as_deref().is_some_and(self.tree.replaced);
        let percent = |v: Dimension| v.into_raw().tag() == CompactLength::PERCENT_TAG;
        let n = self.node(node);
        let min = if row {
            n.style.min_size.height
        } else {
            n.style.min_size.width
        };
        let column = n.style.display == Display::Flex && !is_row(n.style.flex_direction);
        min.is_auto()
            && n.style.overflow.x == Overflow::Visible
            && n.style.overflow.y == Overflow::Visible
            && !replaced(n)
            && !self.child_ids(node).any(|child| {
                let child = self.node(child);
                !child.style.position.is_out_of_flow()
                    && if row {
                        percent(child.style.size.height)
                            || (column
                                && !child.style.flex_basis.is_auto()
                                && (child.style.flex_grow > 0.0 || percent(child.style.flex_basis)))
                    } else {
                        // A percentage width still leaves a box its content's
                        // minimum, and an image none.
                        replaced(child) && percent(child.style.size.width)
                    }
            })
    }

    /// The final layout of an item as tall as its `aspectRatio` makes it in
    /// a row: percentage heights in it are of that height, as in CSS. Taffy
    /// takes a height it asked the item for as one its content gave, which
    /// percentages have nothing to be of. (A width is always one they are
    /// of.)
    fn ratio_definite(&self, node: NodeId, inputs: &mut LayoutInput) {
        if inputs.run_mode == RunMode::PerformLayout
            && !inputs.known_dimensions_are_definite.height
            && self
                .ratio_container(node)
                .is_some_and(|parent| is_row(parent.flex_direction))
        {
            inputs.known_dimensions_are_definite.height = true;
        }
    }

    /// What both `compute_child_layout` and `compute_block_child_layout`
    /// run (`TaffyView::compute_child_layout`).
    fn compute_child_layout(
        &mut self,
        node: NodeId,
        mut inputs: LayoutInput,
        block: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        // An ancestor is `display: none`: hidden whatever its own display.
        if inputs.run_mode == RunMode::PerformHiddenLayout {
            self.tree.nodes[key(node)].last = None;
            return compute_hidden_layout(self, node);
        }
        self.fit_image(node, &mut inputs);
        let mut ratio = None;
        if self.node(node).style.aspect_ratio.is_some() {
            self.ratio_definite(node, &mut inputs);
            ratio = self.ratio_cross_size(node, &inputs);
            match ratio {
                Some((size, None)) => return LayoutOutput::from_outer_size(size),
                Some((_, Some(content))) => inputs = content,
                None => {}
            }
        }
        self.tree.lookups += 1;
        let output = compute_cached_layout(self, node, inputs, |view, node, _| {
            view.tree.computed += 1;
            if let Some(grid) = view.tree.grid() {
                if view.tree.displays_none(node) {
                    return compute_hidden_layout(view, node);
                }
                return terminal_layout::compute(view, node, inputs, grid);
            }
            let around = view.nest;
            let display = view.node(node).style.display;
            let has_children = !view.node(node).children.is_empty();
            // Nothing in a leaf asks for it.
            if has_children {
                view.nest = view.nest_in(node, around != 0, || around);
            }
            let mut output = match (display, has_children) {
                (Display::None, _) => compute_hidden_layout(view, node),
                (Display::Block, true) => compute_block_layout(view, node, inputs, block),
                (Display::FlowRoot, true) => compute_block_layout(view, node, inputs, None),
                (Display::Flex, true) => compute_flex_layout(view, node, inputs, around),
                (Display::Grid, true) => compute_grid_layout(view, node, inputs),
                (_, false) => view.measure_leaf(node, inputs, false),
                // `Display::GridLanes`, which exists once any crate in the
                // build turns on taffy's `grid_lanes` (#8052). Nothing in NSH
                // sets it.
                #[allow(unreachable_patterns)]
                (_, true) => compute_grid_layout(view, node, inputs),
            };
            // The out-of-flow nodes this one is the containing block of, in
            // full layout passes only, as Taffy's tree does.
            if inputs.run_mode == RunMode::PerformLayout {
                compute_oof_layout(view, node, &mut output);
            }
            view.nest = around;
            output
        });
        if inputs.run_mode == RunMode::PerformLayout {
            self.tree.nodes[key(node)].last = Some((inputs, output.clone()));
        }
        if let Some((size, _)) = ratio {
            let size = Size {
                width: size.width.max(output.size.width),
                height: size.height.max(output.size.height),
            };
            return LayoutOutput::from_outer_size(size);
        }
        output
    }
}

impl<C, M> terminal_layout::Tree for View<'_, C, M>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    fn style(&self, node: NodeId) -> &Style {
        &self.node(node).style
    }

    fn role(&self, node: NodeId) -> Role {
        self.node(node).role()
    }

    fn child_count(&self, node: NodeId) -> usize {
        self.node(node).children.len()
    }

    fn child(&self, node: NodeId, index: usize) -> NodeId {
        self.tree.laid_out(self.node(node).children[index])
    }

    fn is_root(&self, node: NodeId) -> bool {
        self.node(node).parent.get().is_none()
    }

    fn measures(&self, node: NodeId) -> bool {
        self.node(node).context.is_some()
    }

    fn measure(&mut self, node: NodeId, inputs: LayoutInput) -> LayoutOutput {
        self.measure_leaf(node, inputs, true)
    }

    fn layout(&mut self, node: NodeId, inputs: LayoutInput) -> LayoutOutput {
        let (around, before) = (self.around, self.reads.take());
        // With nothing around there is nothing to hand through a holder.
        let mut held = false;
        if around != Around::default()
            && let Some(grid) = self.tree.grid()
        {
            held = (self.node(node).parent.get()).is_some_and(|p| self.tree.through(p));
            self.around = terminal_layout::in_holders(self, grid, node, around);
        }
        let output = View::compute_child_layout(self, node, inputs, None);
        self.around = around;
        // Those of the layouts it was answered from the cache with too.
        let reads = self.node(node).reads.of_child();
        let reads = if held { reads.in_holder() } else { reads };
        self.reads.set(before | reads);
        output
    }

    fn place(&mut self, node: NodeId, layout: &Layout) {
        LayoutPartialTree::set_unrounded_layout(self, node, layout);
    }

    fn through(&self, node: NodeId) -> bool {
        self.tree.through(node)
    }

    fn around(&self) -> Around {
        self.around
    }

    fn set_around(&mut self, around: Around) {
        self.around = around;
    }

    fn note(&self, reads: Reads) {
        self.reads.set(self.reads.get() | reads.of_child());
    }

    fn take_reads(&mut self) -> Reads {
        self.reads.take()
    }

    fn has_read(&mut self, node: NodeId, reads: Reads) {
        let n = &mut self.tree.nodes[key(node)];
        n.reads = n.reads | reads;
    }

    fn insets(&self, node: NodeId) -> terminal_layout::Insets {
        self.node(node).insets()
    }

    fn set_insets(&mut self, node: NodeId, insets: terminal_layout::Insets) {
        let n = &mut self.tree.nodes[key(node)];
        if n.insets() != insets {
            n.terminal().insets = insets;
        }
    }

    fn set_labelled(&mut self, node: NodeId, labelled: terminal_layout::Labelled) {
        let n = &mut self.tree.nodes[key(node)];
        if n.terminal.is_some() || labelled != terminal_layout::Labelled::No {
            n.terminal().labelled = labelled;
        }
    }

    fn page(&self) -> crate::Color {
        self.tree.grid().map_or(crate::Color::BLACK, |g| g.page)
    }

    fn backdrop(&self, node: NodeId) -> Option<crate::Color> {
        self.tree.backdrop(node)
    }

    fn placed(&self, node: NodeId) -> Layout {
        *self.tree.unrounded_layout(node)
    }

    fn parent(&self, node: NodeId) -> Option<NodeId> {
        self.tree.parent(node)
    }

    fn host(&self, node: NodeId) -> Option<NodeId> {
        self.node(node).host.get()
    }
}

impl<C, M> TraversePartialTree for View<'_, C, M>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    type ChildIter<'a>
        = ChildIds<'a, C>
    where
        Self: 'a;

    fn child_ids(&self, parent: NodeId) -> Self::ChildIter<'_> {
        ChildIds {
            tree: self.tree,
            children: self.node(parent).children.iter(),
        }
    }

    fn child_count(&self, parent: NodeId) -> usize {
        self.node(parent).children.len()
    }

    fn get_child_id(&self, parent: NodeId, index: usize) -> NodeId {
        self.tree.laid_out(self.node(parent).children[index])
    }
}

/// The children a node lays out: its own, each through the holders it is
/// ([`LayoutTree::laid_out`]).
struct ChildIds<'a, C> {
    tree: &'a LayoutTree<C>,
    children: std::slice::Iter<'a, NodeId>,
}

impl<C> Iterator for ChildIds<'_, C> {
    type Item = NodeId;

    fn next(&mut self) -> Option<NodeId> {
        self.children.next().map(|&child| self.tree.laid_out(child))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.children.size_hint()
    }
}

impl<C, M> TraverseTree for View<'_, C, M> where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput
{
}

impl<C, M> LayoutPartialTree for View<'_, C, M>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    type CoreContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;

    // `Style`'s default, Taffy's `DefaultCheapStr` with `std`.
    type CustomIdent = String;

    fn get_core_container_style(&self, node: NodeId) -> Self::CoreContainerStyle<'_> {
        &self.node(node).style
    }

    fn set_unrounded_layout(&mut self, node: NodeId, layout: &Layout) {
        // Laid out in the place of the holders around it: the outermost
        // takes its box where it was placed, each holder inside it and the
        // node itself sit at the origin of the one around them.
        let mut node = node;
        let mut own = *layout;
        while let Some(parent) = self.tree.nodes[key(node)].parent.get()
            && self.tree.through(parent)
        {
            own.location = taffy::Point::ZERO;
            self.tree.set_unrounded(node, own);
            node = parent;
            own = Layout {
                location: layout.location,
                size: layout.size,
                ..Layout::with_order(layout.order)
            };
        }
        self.tree.set_unrounded(node, own);
    }

    fn resolve_calc_value(&self, _: taffy::CalcHandle, _: f32) -> f32 {
        0.0
    }

    fn compute_child_layout(&mut self, node: NodeId, inputs: LayoutInput) -> LayoutOutput {
        View::compute_child_layout(self, node, inputs, None)
    }
}

impl<C, M> LayoutContainingBlock for View<'_, C, M>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    type OofItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_oof_item_style(&self, node: NodeId) -> Self::OofItemStyle<'_> {
        &self.node(node).style
    }

    // Kept for Taffy's rounding pass alone, which the core does not run.
    fn clear_hoisted_children(&mut self, _: NodeId) {}

    fn add_hoisted_children(&mut self, _: NodeId, _: &[NodeId]) {}

    fn get_detailed_layout_info(&self, node: NodeId) -> &DetailedLayoutInfo {
        &self.node(node).detailed
    }
}

impl<C, M> CacheTree for View<'_, C, M>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    fn cache_get(&self, node: NodeId, input: &LayoutInput) -> Option<LayoutOutput> {
        let n = &self.tree.nodes[key(node)];
        // Changed since, as most nodes a layout reaches are: nothing to key.
        if n.cache.is_empty() {
            return None;
        }
        let full = input.run_mode == RunMode::PerformLayout;
        if full && !n.cache.is_laid_out() {
            return None;
        }
        // The output of its last full layout is kept once, in `last`, and
        // answers full layouts only.
        let last = n
            .last
            .as_ref()
            .filter(|_| full)
            .map(|(given, output)| (given, self.keyed_parent(n, given), output));
        let parent = self.keyed_parent(n, input);
        n.cache.get(input, parent, self.keyed_place(node), last)
    }

    fn cache_store(&mut self, node: NodeId, input: &LayoutInput, output: LayoutOutput) {
        // Keyed once it is laid out, which tells what it reads.
        let parent = self.keyed_parent(self.node(node), input);
        let place = self.keyed_place(node);
        let most = match self.tree.grid() {
            Some(_) => TERMINAL_CACHE_SIZE,
            None => CACHE_SIZE,
        };
        let cache = &mut self.tree.nodes[key(node)].cache;
        cache.store(input, parent, place, output, most);
    }

    fn cache_clear(&mut self, node: NodeId) {
        self.tree.nodes[key(node)].clear_cache();
    }
}

impl<C, M> LayoutBlockContainer for View<'_, C, M>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    type BlockContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type BlockItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_block_container_style(&self, node: NodeId) -> Self::BlockContainerStyle<'_> {
        &self.node(node).style
    }

    fn get_block_child_style(&self, child: NodeId) -> Self::BlockItemStyle<'_> {
        &self.node(child).style
    }

    fn compute_block_child_layout(
        &mut self,
        node: NodeId,
        inputs: LayoutInput,
        block: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        View::compute_child_layout(self, node, inputs, block)
    }
}

fn is_row(direction: FlexDirection) -> bool {
    matches!(direction, FlexDirection::Row | FlexDirection::RowReverse)
}

/// Whether `item`'s `aspectRatio` may take its cross size from the main
/// size it is flexed to in `container`. Not in a column where it stretches:
/// CSS makes the line as wide as the item's content there. Nor in a column
/// where nothing but its content says how tall it is: the ratio then takes
/// the height from the width.
fn flexing_sets_ratio(item: &Style, container: &Style) -> bool {
    let align = item.align_self.unwrap_or(container.align_items);
    let stretched = matches!(align, AlignItems::STRETCH | AlignItems::NORMAL)
        && !item.margin.left.is_auto()
        && !item.margin.right.is_auto();
    let sized = !item.flex_basis.is_auto() || !item.size.height.is_auto();
    is_row(container.flex_direction) || (!stretched && sized)
}

/// Whether a minimum size is none.
fn unset(min: LengthPercentageAuto) -> bool {
    min.is_auto() || min == LengthPercentageAuto::length(0.0)
}

/// Whether the cross size of a flex item is its main size by its
/// `aspectRatio` and nothing else: it is to follow the size the item is
/// flexed to ([`View::ratio_cross_size`]), where Taffy would take it from
/// the `width` (in a row) its style asks for. With a minimum or maximum
/// across, which the ratio carries over to the main size, or a percentage
/// that may have nothing to be of, it is left to Taffy.
fn ratio_follows_flexing(style: &Style, container: &Style) -> bool {
    let row = is_row(container.flex_direction);
    let (main, cross, min, max, of) = if row {
        (
            style.size.width,
            style.size.height,
            style.min_size.height,
            style.max_size.height,
            container.size.width,
        )
    } else {
        (
            style.size.height,
            style.size.width,
            style.min_size.width,
            style.max_size.width,
            container.size.height,
        )
    };
    let length = |v: Dimension| v.into_raw().tag() == CompactLength::LENGTH_TAG;
    let percent = main.into_raw().tag() == CompactLength::PERCENT_TAG;
    (length(main) || (percent && length(of)))
        && flexing_sets_ratio(style, container)
        && cross.is_auto()
        && unset(min)
        && max.is_auto()
}

/// The size across of a flex item with an `aspectRatio`, held to its minimum
/// and maximum, where the ratio gives the size along. CSS takes that from the
/// width (in a column) they leave, and Taffy from the one the style asks for,
/// so `width: 640, maxWidth: "100%"` made a column as tall as if the item
/// were 640 wide. `None` where there is nothing to hold, or where something
/// else has a say in the size along: a `flexBasis` in points, or an `auto`
/// minimum.
///
/// `inputs` is what `container` is laid out with.
fn ratio_held(item: &Style, container: &Style, inputs: &LayoutInput) -> Option<f32> {
    let (main, floor, cross, min, max) = if is_row(container.flex_direction) {
        (
            item.size.width,
            item.min_size.width,
            item.size.height,
            item.min_size.height,
            item.max_size.height,
        )
    } else {
        (
            item.size.height,
            item.min_size.height,
            item.size.width,
            item.min_size.width,
            item.max_size.width,
        )
    };
    if max.is_auto() && unset(min) || cross.is_auto() || !main.is_auto() || floor.is_auto() {
        return None;
    }
    // `flex: 1` has a basis of 0, which leaves how tall a column is to the
    // ratio.
    let basis = item.flex_basis.into_raw();
    if is_length(basis) && basis.value() != 0.0 {
        return None;
    }
    let percent =
        is_percent(cross.into_raw()) || is_percent(min.into_raw()) || is_percent(max.into_raw());
    // Taffy knows some of these sizes where `percents_across` does not, such
    // as one that the container's own ratio gives.
    let of = if percent {
        Some(percents_across(container, inputs)?)
    } else {
        None
    };
    let none = |_, _| 0.0;
    let (min, max) = (min.maybe_resolve(of, none), max.maybe_resolve(of, none));
    cross.maybe_resolve(of, none).maybe_clamp(min, max)
}

/// What percentages of the size across the flex container laid out with
/// `inputs` are of in its items, as Taffy has it: `None` where neither
/// `inputs` nor a size of its own gives that.
fn percents_across(container: &Style, inputs: &LayoutInput) -> Option<f32> {
    let row = is_row(container.flex_direction);
    let none = |_, _| 0.0;
    let of = inputs.parent_size;
    let (padding, border) = (&container.padding, &container.border);
    let edges = if row {
        [padding.top, padding.bottom, border.top, border.bottom]
    } else {
        [padding.left, padding.right, border.left, border.right]
    };
    let mut insets = 0.0;
    for edge in edges {
        insets += edge.resolve_or_zero(of.width, none);
    }
    // The scroll bar's gutter, as Taffy reserves it.
    let scrolls = if row {
        container.overflow.x
    } else {
        container.overflow.y
    };
    let gutter = if scrolls == Overflow::Scroll {
        container.scrollbar_width
    } else {
        0.0
    };
    let (known, definite) = if row {
        (
            inputs.known_dimensions.height,
            inputs.known_dimensions_are_definite.height,
        )
    } else {
        (
            inputs.known_dimensions.width,
            inputs.known_dimensions_are_definite.width,
        )
    };
    let outer = match known {
        Some(known) => definite.then_some(known),
        None if inputs.sizing_mode == SizingMode::InherentSize => {
            let (size, min, max, of) = if row {
                (
                    container.size.height,
                    container.min_size.height,
                    container.max_size.height,
                    of.height,
                )
            } else {
                (
                    container.size.width,
                    container.min_size.width,
                    container.max_size.width,
                    of.width,
                )
            };
            let (min, max) = (min.maybe_resolve(of, none), max.maybe_resolve(of, none));
            let size = size.maybe_resolve(of, none).maybe_clamp(min, max);
            match container.box_sizing {
                BoxSizing::BorderBox => size,
                BoxSizing::ContentBox => size.maybe_add(insets),
            }
        }
        None => None,
    };
    outer.map(|outer| (outer - insets - gutter).max(0.0))
}

/// The tree as Taffy's flexbox sees it while it lays out a container with an
/// item that has an `aspectRatio` ([`FlexItemStyle`]).
struct Ratios<'v, 't, C, M> {
    view: &'v mut View<'t, C, M>,
    flexed: Flexed,
}

/// The flex container [`Ratios`] is for.
struct Flexed {
    style: Rc<Style>,
    /// What it is laid out with.
    inputs: LayoutInput,
    /// The last style of an item with an `aspectRatio` that was read, and what
    /// came of it. Taffy reads each several times, and items are often styled
    /// alike.
    last: Cell<(*const Style, ItemRatio)>,
}

/// What Taffy gets of a flex item's `aspectRatio`.
#[derive(Clone, Copy, Default)]
struct ItemRatio {
    /// `None` where [`ratio_follows_flexing`] applies it later.
    ratio: Option<f32>,
    /// The size across it is taken of, where a minimum or a maximum has a say
    /// in it ([`ratio_held`]).
    held: Option<f32>,
}

impl Flexed {
    fn ratio(&self, item: &Style) -> ItemRatio {
        let (last, ratio) = self.last.get();
        if std::ptr::eq(last, item) {
            return ratio;
        }
        let ratio = if ratio_follows_flexing(item, &self.style) {
            ItemRatio::default()
        } else {
            ItemRatio {
                ratio: item.aspect_ratio,
                held: ratio_held(item, &self.style, &self.inputs),
            }
        };
        self.last.set((item, ratio));
        ratio
    }
}

/// A flex item's style as Taffy's flexbox reads it.
struct FlexItemStyle<'a> {
    style: &'a Style,
    /// Its container, for an item with an `aspectRatio`.
    flexed: Option<&'a Flexed>,
}

impl FlexItemStyle<'_> {
    /// Its container and the size held for it, worked out where Taffy asks:
    /// most of what it reads does not.
    #[inline]
    fn held(&self) -> Option<(&Flexed, f32)> {
        let flexed = self.flexed?;
        Some((flexed, flexed.ratio(self.style).held?))
    }
}

impl CoreStyle for FlexItemStyle<'_> {
    type CustomIdent = <Style as CoreStyle>::CustomIdent;

    fn box_generation_mode(&self) -> BoxGenerationMode {
        self.style.box_generation_mode()
    }
    fn is_block(&self) -> bool {
        self.style.is_block()
    }
    fn is_compressible_replaced(&self) -> bool {
        self.style.is_compressible_replaced()
    }
    fn is_replaced(&self) -> bool {
        self.style.is_replaced()
    }
    fn box_sizing(&self) -> BoxSizing {
        self.style.box_sizing()
    }
    fn direction(&self) -> Direction {
        self.style.direction()
    }
    fn overflow(&self) -> Point<Overflow> {
        self.style.overflow()
    }
    fn scrollbar_width(&self) -> f32 {
        self.style.scrollbar_width()
    }
    fn position(&self) -> Position {
        self.style.position()
    }
    fn inset(&self) -> Rect<LengthPercentageAuto> {
        self.style.inset()
    }
    fn is_containing_block(&self) -> ContainingBlockClaims {
        self.style.is_containing_block()
    }
    fn size(&self) -> Size<Dimension> {
        let mut size = self.style.size;
        if let Some((flexed, held)) = self.held() {
            if is_row(flexed.style.flex_direction) {
                size.height = Dimension::length(held);
            } else {
                size.width = Dimension::length(held);
            }
        }
        size
    }
    fn min_size(&self) -> Size<LengthPercentageAuto> {
        self.style.min_size()
    }
    /// Without the maximum across where Taffy would carry it over to the size
    /// along: the held size has it in it.
    fn max_size(&self) -> Size<LengthPercentageAuto> {
        let mut max = self.style.max_size;
        if let Some((flexed, _)) = self.held() {
            let (along, across) = if is_row(flexed.style.flex_direction) {
                (max.width, &mut max.height)
            } else {
                (max.height, &mut max.width)
            };
            if along.is_auto() {
                *across = along;
            }
        }
        max
    }
    fn aspect_ratio(&self) -> Option<f32> {
        self.flexed?.ratio(self.style).ratio
    }
    fn margin(&self) -> Rect<LengthPercentageAuto> {
        self.style.margin()
    }
    fn padding(&self) -> Rect<LengthPercentage> {
        self.style.padding()
    }
    fn border(&self) -> Rect<LengthPercentage> {
        self.style.border()
    }
    fn contain(&self) -> Contain {
        self.style.contain()
    }
}

impl FlexboxItemStyle for FlexItemStyle<'_> {
    fn flex_basis(&self) -> Dimension {
        self.style.flex_basis()
    }
    fn flex_grow(&self) -> f32 {
        self.style.flex_grow()
    }
    fn flex_shrink(&self) -> f32 {
        self.style.flex_shrink()
    }
    fn align_self(&self) -> Option<AlignSelf> {
        self.style.align_self()
    }
}

impl<C, M> LayoutFlexboxContainer for View<'_, C, M>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    type FlexboxContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type FlexboxItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_flexbox_container_style(&self, node: NodeId) -> Self::FlexboxContainerStyle<'_> {
        &self.node(node).style
    }

    fn get_flexbox_child_style(&self, child: NodeId) -> Self::FlexboxItemStyle<'_> {
        &self.node(child).style
    }
}

impl<C, M> TraversePartialTree for Ratios<'_, '_, C, M>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    type ChildIter<'a>
        = ChildIds<'a, C>
    where
        Self: 'a;

    fn child_ids(&self, parent: NodeId) -> Self::ChildIter<'_> {
        self.view.child_ids(parent)
    }

    fn child_count(&self, parent: NodeId) -> usize {
        self.view.child_count(parent)
    }

    fn get_child_id(&self, parent: NodeId, index: usize) -> NodeId {
        self.view.get_child_id(parent, index)
    }
}

impl<C, M> LayoutPartialTree for Ratios<'_, '_, C, M>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    type CoreContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;

    type CustomIdent = String;

    fn get_core_container_style(&self, node: NodeId) -> Self::CoreContainerStyle<'_> {
        self.view.get_core_container_style(node)
    }

    fn set_unrounded_layout(&mut self, node: NodeId, layout: &Layout) {
        self.view.set_unrounded_layout(node, layout);
    }

    fn resolve_calc_value(&self, value: taffy::CalcHandle, basis: f32) -> f32 {
        self.view.resolve_calc_value(value, basis)
    }

    fn compute_child_layout(&mut self, node: NodeId, inputs: LayoutInput) -> LayoutOutput {
        self.view.compute_child_layout(node, inputs, None)
    }
}

impl<C, M> LayoutFlexboxContainer for Ratios<'_, '_, C, M>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    type FlexboxContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type FlexboxItemStyle<'a>
        = FlexItemStyle<'a>
    where
        Self: 'a;

    fn get_flexbox_container_style(&self, node: NodeId) -> Self::FlexboxContainerStyle<'_> {
        &self.view.node(node).style
    }

    fn get_flexbox_child_style(&self, child: NodeId) -> Self::FlexboxItemStyle<'_> {
        let style = &self.view.node(child).style;
        FlexItemStyle {
            style,
            flexed: style.aspect_ratio.is_some().then_some(&self.flexed),
        }
    }
}

impl<C, M> LayoutGridContainer for View<'_, C, M>
where
    M: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style, Aligned) -> LayoutOutput,
{
    type GridContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type GridItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_grid_container_style(&self, node: NodeId) -> Self::GridContainerStyle<'_> {
        &self.node(node).style
    }

    fn get_grid_child_style(&self, child: NodeId) -> Self::GridItemStyle<'_> {
        &self.node(child).style
    }

    fn set_detailed_grid_info(&mut self, node: NodeId, info: DetailedGridInfo) {
        self.tree.nodes[key(node)].detailed = DetailedLayoutInfo::Grid(Box::new(info));
    }
}

/// Deterministic hash of a [`taffy::Style`] consistent with `PartialEq`
/// (`a == b` implies `hash_taffy_style(a) == hash_taffy_style(b)`).
fn hash_taffy_style(s: &Style) -> u64 {
    #[inline]
    fn f32_bits(v: f32) -> u32 {
        if v == 0.0 { 0 } else { v.to_bits() }
    }
    #[inline]
    fn compact_bits(c: taffy::CompactLength) -> u64 {
        let v = c.value().to_bits();
        let v = if v == 0x8000_0000 { 0 } else { v };
        (c.tag() as u64) | ((v as u64) << 32)
    }
    #[inline]
    fn align_items_bits(a: taffy::AlignItems) -> u64 {
        (a.keyword as u64) | ((a.safety as u64) << 4)
    }
    #[inline]
    fn opt_align_items_bits(a: Option<taffy::AlignSelf>) -> u64 {
        match a {
            None => 0,
            Some(v) => 1 | (align_items_bits(v) << 1),
        }
    }
    #[inline]
    fn align_content_bits(a: taffy::AlignContent) -> u64 {
        (a.keyword as u64) | ((a.safety as u64) << 4)
    }
    #[inline]
    fn overflow_bits(o: taffy::Overflow) -> u64 {
        match o {
            taffy::Overflow::Visible => 0,
            taffy::Overflow::Clip => 1,
            taffy::Overflow::Hidden => 2,
            taffy::Overflow::Scroll => 3,
        }
    }
    fn hash_track(h: &mut FxHasher, t: &taffy::TrackSizingFunction) {
        h.write_u64(compact_bits(t.min.into_raw()));
        h.write_u64(compact_bits(t.max.into_raw()));
    }
    fn hash_template(h: &mut FxHasher, tracks: &[taffy::GridTemplateComponent<String>]) {
        h.write_usize(tracks.len());
        for c in tracks {
            match c {
                taffy::GridTemplateComponent::Single(t) => {
                    h.write_u8(0);
                    hash_track(h, t);
                }
                taffy::GridTemplateComponent::Repeat(r) => {
                    h.write_u8(1);
                    match r.count {
                        taffy::RepetitionCount::AutoFill => h.write_u32(0),
                        taffy::RepetitionCount::AutoFit => h.write_u32(1),
                        taffy::RepetitionCount::Count(n) => h.write_u32(2 | ((n as u32) << 2)),
                    }
                    h.write_usize(r.tracks.len());
                    for t in &r.tracks {
                        hash_track(h, t);
                    }
                    h.write_usize(r.line_names.len());
                    for names in &r.line_names {
                        h.write_usize(names.len());
                        for name in names {
                            name.hash(h);
                        }
                    }
                }
            }
        }
    }
    fn hash_placement(h: &mut FxHasher, p: &taffy::GridPlacement<String>) {
        match p {
            taffy::GridPlacement::Auto => h.write_u8(0),
            taffy::GridPlacement::Line(line) => {
                h.write_u8(1);
                h.write_i16(line.as_i16());
            }
            taffy::GridPlacement::NamedLine(name, idx) => {
                h.write_u8(2);
                name.hash(h);
                h.write_i16(*idx);
            }
            taffy::GridPlacement::Span(n) => {
                h.write_u8(3);
                h.write_u16(*n);
            }
            taffy::GridPlacement::NamedSpan(name, n) => {
                h.write_u8(4);
                name.hash(h);
                h.write_u16(*n);
            }
        }
    }

    let display = match s.display {
        Display::Block => 0u64,
        Display::FlowRoot => 1,
        Display::Flex => 2,
        Display::Grid => 3,
        Display::None => 4,
        // `GridLanes`, with taffy's `grid_lanes`.
        #[allow(unreachable_patterns)]
        _ => 5,
    };
    let box_sizing = match s.box_sizing {
        taffy::BoxSizing::BorderBox => 0u64,
        taffy::BoxSizing::ContentBox => 1,
    };
    let direction = match s.direction {
        taffy::Direction::Ltr => 0u64,
        taffy::Direction::Rtl => 1,
    };
    let contain = u64::from(s.contain.contains(taffy::Contain::LAYOUT))
        | (u64::from(s.contain.contains(taffy::Contain::PAINT)) << 1);
    let position = match s.position {
        taffy::Position::Static => 0u64,
        taffy::Position::Relative => 1,
        taffy::Position::Absolute => 2,
        taffy::Position::Fixed => 3,
        taffy::Position::Sticky => 4,
    };
    let text_align = match s.text_align {
        taffy::TextAlign::Auto => 0u64,
        taffy::TextAlign::LegacyLeft => 1,
        taffy::TextAlign::LegacyRight => 2,
        taffy::TextAlign::LegacyCenter => 3,
    };
    let flex_direction = match s.flex_direction {
        FlexDirection::Row => 0u64,
        FlexDirection::Column => 1,
        FlexDirection::RowReverse => 2,
        FlexDirection::ColumnReverse => 3,
    };
    let flex_wrap = match s.flex_wrap {
        FlexWrap::NoWrap => 0u64,
        FlexWrap::Wrap => 1,
        FlexWrap::WrapReverse => 2,
        // `Balance` and `BalanceReverse`, with taffy's `flexbox_balance`.
        #[allow(unreachable_patterns)]
        _ => 3,
    };
    let grid_auto_flow = match s.grid_auto_flow {
        taffy::GridAutoFlow::Row => 0u64,
        taffy::GridAutoFlow::Column => 1,
        taffy::GridAutoFlow::RowDense => 2,
        taffy::GridAutoFlow::ColumnDense => 3,
    };

    let flags = display
        | (u64::from(s.item_is_table) << 3)
        | (u64::from(s.item_is_replaced) << 4)
        | (u64::from(s.item_is_compressible_replaced) << 5)
        | (box_sizing << 6)
        | (direction << 7)
        | (overflow_bits(s.overflow.x) << 8)
        | (overflow_bits(s.overflow.y) << 10)
        | (contain << 12)
        | (position << 14)
        | (text_align << 17)
        | (flex_direction << 19)
        | (flex_wrap << 21)
        | (grid_auto_flow << 24)
        | (align_items_bits(s.align_items) << 26)
        | (align_items_bits(s.justify_items) << 32)
        | (align_content_bits(s.align_content) << 38)
        | (align_content_bits(s.justify_content) << 44)
        | (opt_align_items_bits(s.align_self) << 50)
        | (opt_align_items_bits(s.justify_self) << 57);

    let mut h = FxHasher::default();
    h.write_u64(flags);
    h.write_u64((f32_bits(s.flex_grow) as u64) | ((f32_bits(s.flex_shrink) as u64) << 32));
    h.write_u32(f32_bits(s.scrollbar_width));
    match s.aspect_ratio {
        None => h.write_u8(0),
        Some(v) => {
            h.write_u8(1);
            h.write_u32(f32_bits(v));
        }
    }

    h.write_u64(compact_bits(s.size.width.into_raw()));
    h.write_u64(compact_bits(s.size.height.into_raw()));
    h.write_u64(compact_bits(s.min_size.width.into_raw()));
    h.write_u64(compact_bits(s.min_size.height.into_raw()));
    h.write_u64(compact_bits(s.max_size.width.into_raw()));
    h.write_u64(compact_bits(s.max_size.height.into_raw()));
    h.write_u64(compact_bits(s.gap.width.into_raw()));
    h.write_u64(compact_bits(s.gap.height.into_raw()));
    h.write_u64(compact_bits(s.flex_basis.into_raw()));

    h.write_u64(compact_bits(s.inset.left.into_raw()));
    h.write_u64(compact_bits(s.inset.right.into_raw()));
    h.write_u64(compact_bits(s.inset.top.into_raw()));
    h.write_u64(compact_bits(s.inset.bottom.into_raw()));

    h.write_u64(compact_bits(s.margin.left.into_raw()));
    h.write_u64(compact_bits(s.margin.right.into_raw()));
    h.write_u64(compact_bits(s.margin.top.into_raw()));
    h.write_u64(compact_bits(s.margin.bottom.into_raw()));

    h.write_u64(compact_bits(s.padding.left.into_raw()));
    h.write_u64(compact_bits(s.padding.right.into_raw()));
    h.write_u64(compact_bits(s.padding.top.into_raw()));
    h.write_u64(compact_bits(s.padding.bottom.into_raw()));

    h.write_u64(compact_bits(s.border.left.into_raw()));
    h.write_u64(compact_bits(s.border.right.into_raw()));
    h.write_u64(compact_bits(s.border.top.into_raw()));
    h.write_u64(compact_bits(s.border.bottom.into_raw()));

    // Fast path: non-grid styles leave all grid fields empty / auto.
    let has_grid = !s.grid_template_rows.is_empty()
        || !s.grid_template_columns.is_empty()
        || !s.grid_auto_rows.is_empty()
        || !s.grid_auto_columns.is_empty()
        || s.grid_template_areas.is_some()
        || !s.grid_template_column_names.is_empty()
        || !s.grid_template_row_names.is_empty()
        || !matches!(s.grid_row.start, taffy::GridPlacement::Auto)
        || !matches!(s.grid_row.end, taffy::GridPlacement::Auto)
        || !matches!(s.grid_column.start, taffy::GridPlacement::Auto)
        || !matches!(s.grid_column.end, taffy::GridPlacement::Auto);
    if has_grid {
        hash_template(&mut h, &s.grid_template_rows);
        hash_template(&mut h, &s.grid_template_columns);
        h.write_usize(s.grid_auto_rows.len());
        for t in &s.grid_auto_rows {
            hash_track(&mut h, t);
        }
        h.write_usize(s.grid_auto_columns.len());
        for t in &s.grid_auto_columns {
            hash_track(&mut h, t);
        }
        if let Some(areas) = &s.grid_template_areas {
            h.write_u8(1);
            h.write_u16(areas.row_count);
            h.write_u16(areas.column_count);
            h.write_usize(areas.areas.len());
            for a in &areas.areas {
                a.name.hash(&mut h);
                h.write_u16(a.row_start);
                h.write_u16(a.row_end);
                h.write_u16(a.column_start);
                h.write_u16(a.column_end);
            }
        } else {
            h.write_u8(0);
        }
        h.write_usize(s.grid_template_column_names.len());
        for names in &s.grid_template_column_names {
            h.write_usize(names.len());
            for name in names {
                name.hash(&mut h);
            }
        }
        h.write_usize(s.grid_template_row_names.len());
        for names in &s.grid_template_row_names {
            h.write_usize(names.len());
            for name in names {
                name.hash(&mut h);
            }
        }
        hash_placement(&mut h, &s.grid_row.start);
        hash_placement(&mut h, &s.grid_row.end);
        hash_placement(&mut h, &s.grid_column.start);
        hash_placement(&mut h, &s.grid_column.end);
    }

    let mut x = h.finish();
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use rustc_hash::FxHashSet;
    use taffy::{
        AlignItems, AvailableSpace, Dimension, Display, FlexDirection, GridPlacement,
        JustifyContent, LayoutInput, LayoutOutput, LengthPercentage, LengthPercentageAuto, Line,
        Overflow, Point, Rect, Size, Style,
    };

    use super::{LayoutTree, SHARED_SETS, SHARED_WAYS, hash_taffy_style};

    fn distinct_row_styles(count: usize) -> Vec<Style> {
        (0..count)
            .map(|i| {
                let n = (i + 1) as f32;
                Style {
                    display: Display::Flex,
                    flex_direction: if i % 2 == 0 {
                        FlexDirection::Row
                    } else {
                        FlexDirection::Column
                    },
                    size: Size {
                        width: Dimension::length(40.0 + n * 4.0),
                        height: Dimension::length(20.0 + (i % 5) as f32 * 4.0),
                    },
                    padding: Rect {
                        left: LengthPercentage::length(n),
                        right: LengthPercentage::length(n),
                        top: LengthPercentage::length(2.0),
                        bottom: LengthPercentage::length(2.0),
                    },
                    margin: Rect {
                        left: LengthPercentageAuto::length((i % 3) as f32 * 2.0),
                        right: LengthPercentageAuto::length(0.0),
                        top: LengthPercentageAuto::length(0.0),
                        bottom: LengthPercentageAuto::length(0.0),
                    },
                    gap: Size {
                        width: LengthPercentage::length((i % 4) as f32 * 4.0),
                        height: LengthPercentage::length(0.0),
                    },
                    align_items: if i % 3 == 0 {
                        AlignItems::CENTER
                    } else {
                        AlignItems::STRETCH
                    },
                    justify_content: if i % 4 == 0 {
                        JustifyContent::SPACE_BETWEEN
                    } else {
                        JustifyContent::FLEX_START
                    },
                    flex_grow: if i % 5 == 0 { 1.0 } else { 0.0 },
                    ..Style::DEFAULT
                }
            })
            .collect()
    }

    /// A column laid out as a root without a width of its own is as wide as
    /// its item before flexing, and the item as its `aspectRatio` makes it
    /// from the height it is flexed to (Chrome's sizes).
    #[test]
    fn a_root_column_is_as_wide_as_its_item_before_flexing() {
        let mut tree = LayoutTree::<()>::with_capacity(0);
        let item = tree.new_leaf(Style {
            display: Display::Flex,
            flex_grow: 1.0,
            size: Size {
                width: Dimension::auto(),
                height: Dimension::length(100.0),
            },
            min_size: Size {
                width: LengthPercentageAuto::length(0.0),
                height: LengthPercentageAuto::length(0.0),
            },
            aspect_ratio: Some(2.0),
            ..Style::DEFAULT
        });
        let root = tree.new_with_children(
            Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::FLEX_START,
                size: Size {
                    width: Dimension::auto(),
                    height: Dimension::length(200.0),
                },
                ..Style::DEFAULT
            },
            &[item],
        );
        let space = Size {
            width: AvailableSpace::MaxContent,
            height: AvailableSpace::MaxContent,
        };
        tree.compute_layout_with_measure(root, space, |input, _, _, style, _| {
            taffy::compute_leaf_layout(input, style, |_, _| 0.0, |_, _| Size::ZERO)
        });
        let size = |node| tree.unrounded_layout(node).size;
        assert_eq!((size(root).width, size(root).height), (200.0, 200.0));
        assert_eq!((size(item).width, size(item).height), (400.0, 200.0));
    }

    /// The size of an item styled `item`, alone in a root styled `around`.
    fn size_in(around: Style, item: Style) -> (f32, f32) {
        let mut tree = LayoutTree::<()>::with_capacity(0);
        let item = tree.new_leaf(item);
        let root = tree.new_with_children(around, &[item]);
        let space = Size {
            width: AvailableSpace::MaxContent,
            height: AvailableSpace::MaxContent,
        };
        tree.compute_layout_with_measure(root, space, |input, _, _, style, _| {
            taffy::compute_leaf_layout(input, style, |_, _| 0.0, |_, _| Size::ZERO)
        });
        let size = tree.unrounded_layout(item).size;
        (size.width, size.height)
    }

    /// The minimum of an item with an `aspectRatio` is a percentage of what
    /// the scroll bar of the column it is in leaves of its width.
    #[test]
    fn a_minimum_across_is_of_what_a_scroll_bar_leaves() {
        let item = Style {
            size: Size {
                width: Dimension::length(20.0),
                height: Dimension::auto(),
            },
            min_size: Size {
                width: LengthPercentageAuto::percent(0.5),
                height: LengthPercentageAuto::length(0.0),
            },
            aspect_ratio: Some(1.0),
            ..Style::DEFAULT
        };
        let column = Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            overflow: Point {
                x: Overflow::Hidden,
                y: Overflow::Scroll,
            },
            scrollbar_width: 10.0,
            size: Size {
                width: Dimension::length(100.0),
                height: Dimension::length(200.0),
            },
            ..Style::DEFAULT
        };
        assert_eq!(size_in(column, item), (45.0, 45.0));
    }

    /// The maximum of an item with an `aspectRatio` holds where only the
    /// ratio of the row it is in gives what it is a percentage of.
    #[test]
    fn a_maximum_across_holds_in_a_row_with_a_ratio() {
        let item = Style {
            size: Size {
                width: Dimension::auto(),
                height: Dimension::length(200.0),
            },
            min_size: Size::zero(),
            max_size: Size {
                width: LengthPercentageAuto::auto(),
                height: LengthPercentageAuto::percent(0.5),
            },
            flex_basis: Dimension::percent(0.25),
            aspect_ratio: Some(1.0),
            ..Style::DEFAULT
        };
        let row = Style {
            display: Display::Flex,
            size: Size {
                width: Dimension::length(100.0),
                height: Dimension::auto(),
            },
            aspect_ratio: Some(1.0),
            ..Style::DEFAULT
        };
        assert_eq!(size_in(row, item), (25.0, 50.0));
    }

    /// A marked row's scroll bar takes its gutter beside the items' shares.
    #[test]
    fn a_marked_row_keeps_its_scroll_bars_gutter() {
        let mut tree = LayoutTree::<()>::with_capacity(0);
        let share = |min: f32| Style {
            flex_grow: 1.0,
            flex_basis: Dimension::length(0.0),
            min_size: Size {
                width: LengthPercentageAuto::length(min),
                height: LengthPercentageAuto::auto(),
            },
            ..Style::DEFAULT
        };
        let items = [tree.new_leaf(share(20.0)), tree.new_leaf(share(30.0))];
        let row = Style {
            display: Display::Flex,
            overflow: Point {
                x: Overflow::Hidden,
                y: Overflow::Scroll,
            },
            scrollbar_width: 10.0,
            ..Style::DEFAULT
        };
        let root = tree.new_with_children(row, &items);
        assert!(tree.set_flex_fraction(root, true));
        let space = Size {
            width: AvailableSpace::MaxContent,
            height: AvailableSpace::MaxContent,
        };
        tree.compute_layout_with_measure(root, space, |input, _, _, style, _| {
            taffy::compute_leaf_layout(input, style, |_, _| 0.0, |_, _| Size::ZERO)
        });
        let width = |node| tree.unrounded_layout(node).size.width;
        assert_eq!(
            (width(root), width(items[0]), width(items[1])),
            (70.0, 30.0, 30.0)
        );
    }

    #[test]
    fn layout_node_size() {
        // A node's style is shared, not kept in it ([`super::LayoutTree::share`]).
        let node = std::mem::size_of::<super::LayoutNode<u64>>();
        eprintln!("LayoutNode {node} B");
        assert!(node <= 420, "LayoutNode grew to {node} bytes");
    }

    #[test]
    fn hash_taffy_style_consistency_and_neg_zero() {
        let pos = Style {
            flex_grow: 0.0,
            flex_shrink: 0.0,
            scrollbar_width: 0.0,
            aspect_ratio: Some(0.0),
            padding: Rect::length(0.0),
            ..Style::DEFAULT
        };
        let neg = Style {
            flex_grow: -0.0,
            flex_shrink: -0.0,
            scrollbar_width: -0.0,
            aspect_ratio: Some(-0.0),
            padding: Rect::length(-0.0),
            ..Style::DEFAULT
        };
        // Direct f32 fields treat -0.0 == 0.0 in PartialEq, so hashes must match.
        let pos_f32_only = Style {
            padding: Rect::length(0.0),
            ..pos.clone()
        };
        let neg_f32_only = Style {
            padding: Rect::length(0.0),
            ..neg.clone()
        };
        assert_eq!(pos_f32_only, neg_f32_only);
        assert_eq!(
            hash_taffy_style(&pos_f32_only),
            hash_taffy_style(&neg_f32_only)
        );
        // Normalized CompactLength zeroes also hash identically.
        assert_eq!(hash_taffy_style(&pos), hash_taffy_style(&neg));

        // Grid fields participate in the hash.
        let grid_a = Style {
            display: Display::Grid,
            grid_row: Line {
                start: GridPlacement::Line(1.into()),
                end: GridPlacement::Span(2),
            },
            ..Style::DEFAULT
        };
        let grid_b = Style {
            display: Display::Grid,
            grid_row: Line {
                start: GridPlacement::Line(2.into()),
                end: GridPlacement::Span(2),
            },
            ..Style::DEFAULT
        };
        assert_ne!(grid_a, grid_b);
        assert_ne!(hash_taffy_style(&grid_a), hash_taffy_style(&grid_b));
    }

    #[test]
    fn share_deduplicates_repeating_row_styles_and_stays_bounded() {
        for style_count in [11usize, 32, 64] {
            let mut tree = LayoutTree::<()>::with_capacity(0);
            let templates = distinct_row_styles(style_count);
            let mut first_row: Vec<Rc<Style>> = Vec::with_capacity(style_count);
            let mut ptrs: FxHashSet<*const Style> = FxHashSet::default();

            for row in 0..3_000 {
                for (i, tpl) in templates.iter().enumerate() {
                    let shared = tree.share(tpl.clone());
                    assert_eq!(*shared, *tpl);
                    ptrs.insert(Rc::as_ptr(&shared));
                    if row == 0 {
                        first_row.push(shared);
                    } else if style_count <= 32 {
                        assert!(
                            Rc::ptr_eq(&shared, &first_row[i]),
                            "expected style {i} on row {row} to reuse shared Rc"
                        );
                    }
                }
            }
            // For 11 and 32 styles, every single style across all 3,000 rows
            // shares one Rc allocation. For 64 styles, at most a tiny handful
            // of sets can exceed 4 ways, still saving >99% of allocations.
            if style_count <= 32 {
                assert_eq!(ptrs.len(), style_count);
            } else {
                assert!(
                    ptrs.len() <= style_count * 4,
                    "expected high sharing for {style_count} styles, got {} unique Rcs",
                    ptrs.len()
                );
            }
        }

        // Bounded memory: cycling through far more unique transient styles than
        // cache capacity must evict old entries rather than leaking them.
        let mut tree = LayoutTree::<()>::with_capacity(0);
        let cap = SHARED_SETS * SHARED_WAYS;
        let mut weaks = Vec::new();
        for i in 0..(cap * 8) {
            let style = Style {
                size: Size {
                    width: Dimension::length((i + 1) as f32),
                    height: Dimension::auto(),
                },
                ..Style::DEFAULT
            };
            let rc = tree.share(style);
            weaks.push(Rc::downgrade(&rc));
        }
        let retained = weaks.iter().filter(|w| w.upgrade().is_some()).count();
        assert!(
            retained <= cap,
            "cache retained {retained} styles, exceeding cap {cap}"
        );
    }

    #[test]
    fn restyling_a_node_alone_in_its_style_keeps_it_out_of_the_shared_cache() {
        let styles = distinct_row_styles(64);
        let mut tree = LayoutTree::<()>::with_capacity(1);
        let node = tree.new_leaf(styles[0].clone());
        // Restyled anew every time (an animated `left`): after three misses
        // the node keeps its styles to itself and stops filling the cache.
        for (i, style) in styles[1..].iter().enumerate() {
            assert!(tree.set_style(node, style.clone()));
            let own = &tree.nodes[super::key(node)].style;
            assert_eq!(**own, *style);
            if i >= usize::from(super::OWN_AFTER) {
                assert_eq!(Rc::strong_count(own), 1, "restyle {i} is the node's own");
            }
        }
        // The creation style and the first two restyles' stay; the third's
        // was let go of on the fourth.
        let cached = tree.shared.iter().flatten().flatten().count();
        assert_eq!(cached, 3);
    }

    #[test]
    fn restyling_alike_nodes_to_one_style_still_shares_it() {
        let styles = distinct_row_styles(2);
        let mut tree = LayoutTree::<()>::with_capacity(100);
        let nodes: Vec<_> = (0..100).map(|_| tree.new_leaf(styles[0].clone())).collect();
        for &node in &nodes {
            assert!(tree.set_style(node, styles[1].clone()));
        }
        let first = tree.nodes[super::key(nodes[0])].style.clone();
        for &node in &nodes {
            assert!(Rc::ptr_eq(&tree.nodes[super::key(node)].style, &first));
        }
        // Toggling between a style of its own (hover) and the common one
        // shares the common one every time.
        let hover = distinct_row_styles(3).pop().unwrap();
        for _ in 0..3 {
            for &node in &nodes {
                assert!(tree.set_style(node, hover.clone()));
                assert!(tree.set_style(node, styles[1].clone()));
                assert!(Rc::ptr_eq(&tree.nodes[super::key(node)].style, &first));
            }
        }
    }

    /// A row hidden after its cells changed (a table's, scrolled out of
    /// its rows): the box around the rows is laid out once, not again for
    /// each cell waiting to be.
    #[test]
    fn hiding_a_row_of_changed_cells_lays_out_the_box_around_it_once() {
        let placed = |width: f32, height: f32, display| Style {
            display,
            position: taffy::Position::Absolute,
            size: Size {
                width: Dimension::length(width),
                height: Dimension::length(height),
            },
            ..Style::DEFAULT
        };
        let mut tree = LayoutTree::<()>::with_capacity(0);
        let root = tree.new_leaf(placed(100.0, 100.0, Display::Flex));
        let rows = tree.new_leaf(placed(100.0, 100.0, Display::Flex));
        tree.insert_child_at_index(root, 0, rows);
        let mut cells = Vec::new();
        for at in 0..4 {
            let row = tree.new_leaf(placed(100.0, 20.0, Display::Flex));
            tree.insert_child_at_index(rows, at, row);
            for at in 0..5 {
                let cell = tree.new_leaf(placed(20.0, 20.0, Display::Flex));
                tree.insert_child_at_index(row, at, cell);
                cells.push((row, cell));
            }
        }
        let space = Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        };
        let measure = |_: LayoutInput, _, _: Option<&mut ()>, style: &Style, _| {
            LayoutOutput::from_outer_size(Size {
                width: style.size.width.into_raw().value(),
                height: style.size.height.into_raw().value(),
            })
        };
        tree.compute_layout_with_measure(root, space, measure);

        let row = cells[0].0;
        for &(_, cell) in cells.iter().filter(|(of, _)| *of == row) {
            tree.mark_dirty(cell);
        }
        tree.set_style(row, placed(100.0, 20.0, Display::None));
        let before = tree.computed;
        tree.relayout_boundaries(measure);
        // The box, and the row in it that is hidden now.
        assert_eq!(tree.computed - before, 2);
        assert_eq!(tree.unrounded_layout(cells[0].1).size, Size::zero());

        tree.set_style(row, placed(100.0, 20.0, Display::Flex));
        tree.relayout_boundaries(measure);
        for &(_, cell) in &cells {
            let size = tree.unrounded_layout(cell).size;
            assert_eq!((size.width, size.height), (20.0, 20.0));
        }
    }

    /// A list that grows with the rows in it changed: each row is laid out
    /// once, whichever of them changed first.
    #[test]
    fn a_boundary_inside_another_is_laid_out_once_in_either_order() {
        let placed = |bottom: LengthPercentageAuto, height: f32| Style {
            display: Display::Flex,
            position: taffy::Position::Absolute,
            inset: Rect {
                left: LengthPercentageAuto::length(0.0),
                right: LengthPercentageAuto::length(0.0),
                top: LengthPercentageAuto::length(0.0),
                bottom,
            },
            size: Size {
                width: Dimension::auto(),
                height: Dimension::length(height),
            },
            ..Style::DEFAULT
        };
        let auto = LengthPercentageAuto::auto();
        let measure = |_: LayoutInput, _, _: Option<&mut ()>, _: &Style, _| {
            LayoutOutput::from_outer_size(Size {
                width: 10.0,
                height: 10.0,
            })
        };
        let computed = |rows_first: bool| {
            let mut tree = LayoutTree::<()>::with_capacity(0);
            let root = tree.new_leaf(Style {
                size: Size {
                    width: Dimension::length(100.0),
                    height: Dimension::length(100.0),
                },
                ..Style::DEFAULT
            });
            let around = tree.new_leaf(placed(auto, 100.0));
            tree.insert_child_at_index(root, 0, around);
            let list = tree.new_leaf(placed(auto, 100.0));
            tree.insert_child_at_index(around, 0, list);
            let (mut rows, mut texts) = (Vec::new(), Vec::new());
            for at in 0..4 {
                let row = tree.new_leaf(placed(auto, 20.0));
                tree.insert_child_at_index(list, at, row);
                let text = tree.new_leaf(Style::DEFAULT);
                tree.insert_child_at_index(row, 0, text);
                rows.push(row);
                texts.push(text);
            }
            let space = Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(100.0),
            };
            tree.compute_layout_with_measure(root, space, measure);
            if rows_first {
                texts.iter().for_each(|&text| tree.mark_dirty(text));
            }
            // Wider, so that each row is given another box.
            let mut wider = placed(auto, 100.0);
            wider.inset.right = auto;
            wider.size.width = Dimension::length(200.0);
            tree.set_style(list, wider);
            if !rows_first {
                texts.iter().for_each(|&text| tree.mark_dirty(text));
            }
            assert_eq!(tree.dirty_boundaries().len(), 5);
            let before = tree.computed;
            tree.relayout_boundaries(measure);
            let widths: Vec<f32> = rows
                .iter()
                .map(|&row| tree.unrounded_layout(row).size.width)
                .collect();
            assert_eq!(widths, [200.0; 4]);
            tree.computed - before
        };
        // What is around the list, the list, and four for each row and its
        // text. Four more if the rows were laid out before the list as well.
        assert_eq!([computed(true), computed(false)], [18; 2]);
    }

    /// Cells whose texts grow out of them, in rows as tall as their cells:
    /// the list around them is laid out once for all of them. When it
    /// changed as well it is the first or the last to wait, and as the last
    /// it is laid out before the cells, whose rows still answer from their
    /// caches, and again after them.
    #[test]
    fn a_boundary_that_several_inside_it_dirty_is_laid_out_once() {
        let sized = |width: f32, height: f32| Style {
            display: Display::Flex,
            position: taffy::Position::Relative,
            flex_shrink: 0.0,
            size: Size {
                width: Dimension::length(width),
                height: Dimension::length(height),
            },
            ..Style::DEFAULT
        };
        let measure = |input: LayoutInput, _, _: Option<&mut ()>, _: &Style, _| {
            LayoutOutput::from_outer_size(input.known_dimensions.map(|known| known.unwrap_or(10.0)))
        };
        let computed = |rows: usize, list_first: Option<bool>| {
            let mut tree = LayoutTree::<()>::with_capacity(0);
            let root = tree.new_leaf(sized(100.0, 100.0));
            let list = tree.new_leaf(Style {
                flex_direction: FlexDirection::Column,
                ..sized(100.0, 100.0)
            });
            tree.insert_child_at_index(root, 0, list);
            let mut texts = Vec::new();
            for at in 0..rows {
                let row = tree.new_leaf(Style {
                    display: Display::Flex,
                    position: taffy::Position::Relative,
                    ..Style::DEFAULT
                });
                tree.insert_child_at_index(list, at, row);
                let cell = tree.new_leaf(sized(20.0, 10.0));
                tree.insert_child_at_index(row, 0, cell);
                let text = tree.new_leaf(sized(10.0, 10.0));
                tree.insert_child_at_index(cell, 0, text);
                texts.push(text);
            }
            let space = Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(100.0),
            };
            tree.compute_layout_with_measure(root, space, measure);
            if list_first == Some(true) {
                tree.mark_dirty(list);
            }
            for &text in &texts {
                tree.set_style(text, sized(40.0, 10.0));
            }
            if list_first == Some(false) {
                tree.mark_dirty(list);
            }
            let waiting = rows + usize::from(list_first.is_some());
            assert_eq!(tree.dirty_boundaries().len(), waiting);
            let before = tree.computed;
            tree.relayout_boundaries(measure);
            for &text in &texts {
                assert_eq!(tree.unrounded_layout(text).size.width, 40.0);
            }
            tree.computed - before
        };
        for rows in [1, 4, 12] {
            let once = 7 * rows as u64 + 1;
            let counts = [None, Some(true), Some(false)].map(|list| computed(rows, list));
            assert_eq!(counts, [once, once, once + 1]);
        }
    }

    #[test]
    #[ignore = "micro-benchmark"]
    fn bench_layout_style_sharing() {
        let rows = 3_000usize;
        let per_row = 11usize;
        let templates = distinct_row_styles(per_row);
        let mut tree = LayoutTree::<()>::with_capacity(rows * per_row);
        let start = std::time::Instant::now();
        let mut ids = Vec::with_capacity(rows * per_row);
        for _ in 0..rows {
            for tpl in &templates {
                ids.push(tree.new_leaf(tpl.clone()));
            }
        }
        let elapsed = start.elapsed();
        let mut ptrs: FxHashSet<*const Style> = FxHashSet::default();
        for id in ids {
            ptrs.insert(Rc::as_ptr(&tree.nodes[super::key(id)].style));
        }
        eprintln!(
            "bench_layout_style_sharing: {} styles ({} rows x {} distinct) -> {} unique Rc<Style> in {:.2} ms",
            rows * per_row,
            rows,
            per_row,
            ptrs.len(),
            elapsed.as_secs_f64() * 1000.0,
        );
        assert_eq!(ptrs.len(), per_row);
    }
}
