//! The renderer compiled JSX runs on: the natives of `nsh:rt` (internal:
//! only the bundler's JSX output imports it) and the parts of `nsh` built
//! on them (`context`, `mount`).
//!
//! A node is a JS object of a native class holding its id and what keeps
//! the tree alive: a parent holds its children's objects and a node holds
//! its event handlers, and the GC mark reports both, so the tree, the
//! handlers and whatever they capture are one heap the QuickJS collector
//! sees. The root view (id 1) is held by the renderer. A node nothing
//! refers to any more is collected and its native view released (a removed
//! node may be inserted again while JS holds it).
//!
//! Every change becomes an [`Op`] pushed straight into the host's op
//! queue. Dynamic children are kept by a
//! render effect whose value is the array of nodes it inserted, reconciled
//! with Solid's `reconcileArrays` against the parent's children, which the
//! renderer mirrors.
//!
//! Re-entrancy: freeing a JS value can finalize a node, whose finalizer
//! updates the renderer (`nodes`, the op queue). The renderer is only ever
//! reached by shared reference with short `RefCell` borrows, none held
//! across a call into JS, an allocation of a JS value or a free of one.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    ffi::{CStr, c_int, c_void},
    ptr,
    rc::Rc,
};

use nsh_core::{EventKind, NodeId, Op, Tag, decl, platform::Os, reactive::TextBinding};
use rquickjs::{Ctx, Value, qjs};
use rustc_hash::FxHashMap;

use crate::{
    host::Shared,
    modules::{Export, Ts},
    reactive::{self, arg},
};

type JsValue = qjs::JSValue;
type JsContext = qjs::JSContext;

const UNDEFINED: JsValue = qjs::JS_UNDEFINED;
/// No parent.
pub(crate) const DETACHED: NodeId = 0;
/// The surface's root view.
const ROOT: NodeId = 1;
/// How deep nested arrays and accessors are unwrapped (and menus nested).
pub(crate) const MAX_DEPTH: u32 = 64;
/// Most array items the runtime reads natively from one value of the app's,
/// nested arrays counted together: one place's children, an `<Each>` list,
/// a menu with its submenus, a tray's title, `Animated.sequence` /
/// `parallel` / `stagger`'s animations, `split`'s keys, a navigation
/// stack's routes (and screens), a native component's names, a pan's
/// touches, a canvas call's arguments. Arrays the renderer makes itself
/// ([`own_items`]) are not the app's. Each index is read natively, where
/// the time budget cannot interrupt, and a sparse array is as long as it
/// says: without a
/// bound `new Array(2 ** 32 - 1)` held the engine thread for billions of
/// reads, and an array holding itself (`a.fill(a)`) multiplies its length
/// at each level of nesting.
pub(crate) const MAX_ARRAY_ITEMS: u32 = 1 << 20;

/// The renderer's part of a context's state.
pub(crate) struct Dom {
    shared: Rc<Shared>,
    classes: Classes,
    /// The next id JS gives a node (even: the core gives odd ones).
    next_id: Cell<NodeId>,
    /// Live nodes by `id >> 1` (the root is 0); weak: a node's object owns
    /// its data.
    nodes: RefCell<nsh_core::id_table::IdTable<*mut NodeData>>,
    /// The root view's object (owned).
    root: Cell<JsValue>,
    inline_root: bool,
    /// The platform: `ios={{…}}` / `android={{…}}` / `web={{…}}` props
    /// apply on it only.
    os: Cell<Os>,
    /// Desktop behavior applies (`desktop={{…}}`; `Environment::desktop`).
    desktop: Cell<bool>,
    /// The layout direction sent to the root (`None`: nothing mounted yet).
    rtl: Cell<Option<bool>>,
    /// The `onDismiss` handlers of dialogs the app removed, kept until the
    /// platform reports their dismissal, oldest first (owned): an app
    /// removes a dialog in `onOpenChange` or `onCancel`, and the platform reports
    /// `onDismiss` once it has gone (after its animation).
    dismissed: RefCell<Vec<(NodeId, JsValue)>>,
    /// Transition callbacks of a JS-popped page, not the page or its children.
    departing: RefCell<Vec<DepartingPage>>,
    /// How many dialog nodes are alive: a removal looks for their
    /// `onDismiss` handlers only when some are.
    dialogs: Cell<usize>,
    /// Pages with a reactive transition, in the stacks of this surface.
    page_animations: RefCell<BTreeMap<NodeId, PageAnimation>>,
    /// Whether the user's language is written right to left.
    env_rtl: Cell<bool>,
    /// The tags (bits by `Tag as u32`; 63: the root) text was put in
    /// without being shown, each reported once.
    unshown_text: Cell<u64>,
    /// `<Each>` leaves new rows past its first as placeholders, which the
    /// core asks it to render as they come near (`Host::set_lazy_rows`).
    pub(crate) lazy_rows: Cell<bool>,
    /// The effects that give inputs their `value`, by input, in the order
    /// they were made: what an edit watches ([`edited`]).
    texts: RefCell<FxHashMap<NodeId, Vec<TextBinding>>>,
    /// Layered host-element prop values for nodes that have attributes or
    /// spreads before a later spread ([`FLAG_HAS_LAYERS`]).
    layers: RefCell<FxHashMap<NodeId, PropLayers>>,
    /// The placeholders of rows not rendered yet and the each objects
    /// whose they are (not owned: a row taken out of its `each`, or the
    /// object's finalizer, takes its entry out).
    pending_rows: RefCell<FxHashMap<NodeId, JsValue>>,
    /// How many `<Window>` scenes the app root declared while it mounted,
    /// open or not (reset by `mount`): one that starts closed is still the
    /// app's window, not a plain root.
    declared_windows: Cell<u32>,
    /// The node data of a template's instance being made, by template
    /// index (empty between instances; kept for its capacity).
    template_nodes: Cell<Vec<*mut NodeData>>,
    /// `(...sources) => props` for a [`merge`] with function sources, made
    /// the first time one is merged (owned).
    merge_live: Cell<Option<JsValue>>,
    /// The atoms of [`ELEMENT_PROPS`] (owned).
    element_atoms: [qjs::JSAtom; ELEMENT_PROPS.len()],
    /// The atoms of [`STATE_FIELDS`], only held (owned).
    state_atoms: [qjs::JSAtom; STATE_FIELDS.len()],
    /// Pre-interned `"ref"` and `"value"` atoms for zero-conversion layer checks (owned).
    ref_atom: qjs::JSAtom,
    value_atom: qjs::JSAtom,
    /// Active render-slot pass mode (`SLOT_OFF`, `SLOT_ARMING`,
    /// `SLOT_RECYCLING`, `SLOT_DRAINING`).
    slot_mode: Cell<u8>,
    /// True when the active render-slot pass encountered a non-plain node/prop
    /// or exceeded [`MAX_SLOT_NODES`].
    slot_disarmed: Cell<bool>,
    /// True while `begin_recycle` frees old children so `node_finalize`
    /// harvests unreferenced plain nodes into `recycle_pool` and leaves
    /// externally referenced nodes intact.
    harvesting: Cell<bool>,
    /// True while freeing descendants of a recycled static template root so
    /// their IDs are NOT pushed to `releases` (they stay owned by the pool).
    suppress_releases: Cell<bool>,
    /// Nodes created/adopted so far in the active render-slot pass.
    slot_nodes: Cell<u16>,
    /// Persistent pool reused across render-slot passes.
    recycle_pool: RefCell<RecyclePool>,
    /// Side-table metadata for nodes inside tracked plain render slots,
    /// keeping `NodeData` the same size for every view in every app.
    recycle_meta: RefCell<FxHashMap<NodeId, RecycleMeta>>,
}

#[derive(Clone, Copy)]
struct Classes {
    node: qjs::JSClassID,
    each: qjs::JSClassID,
    each_handle: qjs::JSClassID,
    shown: qjs::JSClassID,
    context: qjs::JSClassID,
    template: qjs::JSClassID,
}

struct DepartingPage {
    id: NodeId,
    start: JsValue,
    end: JsValue,
}

impl DepartingPage {
    fn free(self, cx: *mut JsContext) {
        // SAFETY: owned duplicates, released outside the renderer borrow.
        unsafe {
            qjs::JS_FreeValue(cx, self.start);
            qjs::JS_FreeValue(cx, self.end);
        }
    }
}

struct NodeData {
    id: NodeId,
    /// A text node.
    text: bool,
    /// An element's tag (`None`: a text node or the root).
    tag: Option<Tag>,
    /// A screen's callback for when the user popped it natively (owned).
    popped: JsValue,
    /// The parent in the mirror (`null`: detached). Always symmetric with the
    /// parent's `first_child`..`last_child` intrusive list, including during
    /// arbitrary-order GC finalization.
    parent_ptr: *mut NodeData,
    /// First and last child in the mirror (`null`: empty). Each linked child's
    /// JS object (`(*child).object`) has one refcount owned by this parent.
    first_child: *mut NodeData,
    last_child: *mut NodeData,
    /// Previous and next sibling in `parent_ptr`'s child list (`null`: end or
    /// detached).
    prev_sibling: *mut NodeData,
    next_sibling: *mut NodeData,
    /// Event handlers (owned).
    handlers: Vec<(EventKind, JsValue)>,
    /// Touch and responder handlers, by `touch::TOUCH_PROPS` index (owned).
    touch: Vec<(u8, JsValue)>,
    /// Has a `panActivation`: becomes the responder when the platform
    /// activates its pan, and is not asked before.
    pan_gated: bool,
    /// It was given a `contextMenu`, whose functions go with it.
    context_menu: bool,
    /// The keys its platform props (`ios={{…}}`, …) last set, each with
    /// whether a base prop has set the same name since: an unchanged
    /// platform key is skipped only while nothing else wrote over it.
    platform_keys: Vec<(Box<str>, bool)>,
    /// Values of props that may hold native animation nodes (`style`,
    /// `pan`, ...), kept alive with the view (owned).
    retained: Vec<(std::borrow::Cow<'static, str>, JsValue)>,
    /// The first of the functions Rust keeps for the view (0: none), as
    /// the functions' table numbers them (`classes::new_view_callback`).
    functions: u32,
    /// A `<Scroll>`'s content container (`contentStyle` /
    /// `contentClass`), one of its children that takes the others
    /// ([`DETACHED`]: none).
    content: NodeId,
    /// When this node is a pending `<Each>` placeholder, its current index in
    /// `EachData::rows` (kept in sync by `each_run`), giving O(1) lookup in
    /// `render_pending` without a second per-`<Each>` hash map.
    placeholder_row: u32,
    /// A Rust component's view or one of its slots (`component`,
    /// `componentSlot`): the component places what is put in it, text in
    /// a text of its own maybe.
    places: bool,
    /// Render-slot recycling flags (`FLAG_*`); packs into struct padding so
    /// `NodeData` does not grow for nodes outside tracked render slots.
    recycle_flags: u8,
    /// The node's object (not owned: the data goes with it).
    object: JsValue,
    /// The owner it was made under (`reactive::owner_handle`): its
    /// listeners' failures go to that owner's error boundary.
    owner: (u32, u32),
}

/// Maximum number of nodes inside a render slot (`holder` excluded) eligible
/// for view recycling. Larger subtrees disarm onto the untracked `main` path.
pub(crate) const MAX_SLOT_NODES: usize = 64;

/// Render-slot lifecycle states stored on `Renders` entries (`components.rs`).
pub(crate) const SLOT_STATE_UNTESTED: i32 = 0;
pub(crate) const SLOT_STATE_RECYCLING: i32 = 1;
pub(crate) const SLOT_STATE_DISABLED: i32 = 2;

/// Render-slot pass mode on [`Dom::slot_mode`].
const SLOT_OFF: u8 = 0;
const SLOT_ARMING: u8 = 1;
const SLOT_RECYCLING: u8 = 2;
/// Disarmed mid-recycling: `recycle_pool` stays active to finish reconciling
/// `core_children` parents at `end_recycle`, while new nodes skip adoption and
/// tracking.
const SLOT_DRAINING: u8 = 3;

/// Active render-slot update pass chosen by [`prepare_slot_update`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotPass {
    Untracked,
    Arming,
    Recycling,
}

/// Created inside a tracked plain render slot (Render #2+) as a plain `View`,
/// `Text`, raw text node, or recyclable static template root.
const FLAG_TRACKS: u8 = 1 << 0;
/// Permanently ineligible for recycling (events, focus, transitions, refs,
/// imperative methods, component/placeholder nodes).
const FLAG_NO_RECYCLE: u8 = 1 << 1;
/// Has an entry in `Dom::recycle_meta`.
const FLAG_HAS_META: u8 = 1 << 2;
/// Adopted from `RecyclePool` during the current pass; cleared at `end_recycle`.
const FLAG_ADOPTED: u8 = 1 << 3;
/// Descendant of a harvested static template root whose ID stays owned by
/// `RecyclePool::templates` (never pushed to `shared.releases` on finalize,
/// even when QuickJS defers child finalization via `gc_zero_ref_count_list`).
const FLAG_SUPPRESS_RELEASE: u8 = 1 << 4;
/// Interior child of an intact recyclable static template: plain for
/// `check_slot_subtree` while excluded from standalone harvesting.
const FLAG_TEMPLATE_CHILD: u8 = 1 << 5;
/// Has an entry in `Dom::layers`.
const FLAG_HAS_LAYERS: u8 = 1 << 6;
/// A static, non-Proxy topmost spread mounted on this node with no dynamic
/// lower spreads and pruned every non-colliding entry from `Dom::layers`.
/// Any key absent from `Dom::layers` can take the unlayered fast path.
const FLAG_LAYERS_SEALED: u8 = 1 << 7;

struct LayerEntry {
    atom: qjs::JSAtom,
    slot: u16,
    owner: u32,
    value: JsValue,
}

/// Ordered prop values by JSX source layer for one host element that has
/// dynamic attributes or multiple spreads before a later spread.
///
/// Stored as a single flat `Vec<LayerEntry>` (one heap allocation per layered
/// node instead of one `Vec` per prop key). Entries with `value == UNDEFINED`
/// act as explicit-layer placeholders so `Layer::TopOnly` knows a lower layer
/// owns that key even while it currently evaluates to `undefined`.
#[derive(Default)]
struct PropLayers {
    entries: Vec<LayerEntry>,
    /// True when any lower spread is a function or Proxy whose key set may
    /// grow after mount; `Layer::TopOnly` then records every written key so a
    /// lower spread gaining that key later stays underneath.
    dynamic_lower: bool,
}

impl PropLayers {
    fn free_all(self, raw: *mut JsContext) {
        for entry in self.entries {
            // SAFETY: atoms and values owned by this table.
            unsafe {
                qjs::JS_FreeAtom(raw, entry.atom);
                qjs::JS_FreeValue(raw, entry.value);
            }
        }
    }

    fn free_all_rt(self, rt: *mut qjs::JSRuntime) {
        for entry in self.entries {
            // SAFETY: atoms and values owned by this table.
            unsafe {
                qjs::JS_FreeAtomRT(rt, entry.atom);
                qjs::JS_FreeValueRT(rt, entry.value);
            }
        }
    }

    fn mark(&self, rt: *mut qjs::JSRuntime, mark: qjs::JS_MarkFunc) {
        for entry in &self.entries {
            // SAFETY: live JS values owned by this table.
            unsafe { qjs::JS_MarkValue(rt, entry.value, mark) };
        }
    }

    #[inline]
    fn has(&self, atom: qjs::JSAtom) -> bool {
        self.entries.iter().any(|e| e.atom == atom)
    }

    /// Highest-slot defined entry for `atom`: `(slot, value, owner)`.
    #[inline]
    fn winning(&self, atom: qjs::JSAtom) -> Option<(u16, JsValue, u32)> {
        let mut best: Option<(u16, JsValue, u32)> = None;
        for e in &self.entries {
            if e.atom == atom
                && !unsafe { qjs::JS_IsUndefined(e.value) }
                && best.is_none_or(|(slot, _, _)| e.slot > slot)
            {
                best = Some((e.slot, e.value, e.owner));
            }
        }
        best
    }
}

/// Precedence mode for [`spread_props`].
#[derive(Clone, Copy)]
enum SpreadMode {
    /// Unlayered spread (no preceding attributes or spreads).
    Plain,
    /// Single spread after static attributes only: fallback values live in a
    /// plain JS object with zero `Dom::layers` allocation.
    Fallbacks(JsValue),
    /// General layered spread (`Dom::layers`).
    Layered(Layer),
}

/// Which precedence layer a host prop write belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layer {
    /// Explicit layer index `0..` (records every written key).
    Explicit(u16),
    /// Topmost spread with no earlier spreads (`-1`): only interacts with
    /// keys already recorded by earlier explicit attributes.
    TopOnly,
}

const LAYER_NONE: c_int = 0;
const LAYER_TOP_ONLY: c_int = 1;

fn parse_layer(cx: *mut JsContext, value: JsValue) -> Option<Layer> {
    let mut n: i32 = 0;
    // SAFETY: inline check and conversion of an optional integer argument.
    if unsafe { qjs::JS_IsNumber(value) && qjs::JS_ToInt32(cx, &mut n, value) == 0 } {
        if n < 0 {
            Some(Layer::TopOnly)
        } else {
            Some(Layer::Explicit(n as u16))
        }
    } else {
        None
    }
}

fn encode_layer(layer: Option<Layer>) -> c_int {
    match layer {
        None => LAYER_NONE,
        Some(Layer::TopOnly) => LAYER_TOP_ONLY,
        Some(Layer::Explicit(n)) => 2 + c_int::from(n),
    }
}

fn decode_layer(code: c_int) -> Option<Layer> {
    match code {
        LAYER_NONE => None,
        LAYER_TOP_ONLY => Some(Layer::TopOnly),
        n if n >= 2 => Some(Layer::Explicit((n - 2) as u16)),
        _ => None,
    }
}

fn layer_slot(layer: Layer) -> u16 {
    match layer {
        Layer::Explicit(n) => n,
        Layer::TopOnly => u16::MAX,
    }
}

/// Maximum byte length of a primitive string kept in [`PropScalar::Str`] or
/// [`RecycleMeta::Text`].
const MAX_TRACKED_STR: usize = 256;

/// Pure Rust copy of a short primitive prop value, compared on recycled
/// render-slot nodes without retaining any QuickJS values.
#[derive(Clone, PartialEq, Eq)]
enum PropScalar {
    None,
    Null,
    Bool(bool),
    Num(u64),
    Str(Box<str>),
}

/// A prop currently set on a render-slot node, marked `written` when a
/// recycled render sets it again so omitted props can be reset at the end.
struct TrackedProp {
    name: std::borrow::Cow<'static, str>,
    scalar: PropScalar,
    written: bool,
    /// True when the current pass skipped re-emitting this prop because its
    /// scalar matched the previous render (needed if `disqualify_node` runs).
    skipped: bool,
}

/// Side-table metadata for nodes eligible for render-slot recycling.
enum RecycleMeta {
    Element(Vec<TrackedProp>),
    Text(Box<str>),
    Template(Rc<nsh_core::Template>),
}

/// Plain element ID harvested from a render slot's previous render.
struct RecycledElement {
    id: NodeId,
    tracked: Vec<TrackedProp>,
}

/// Raw text node ID harvested from a render slot's previous render.
struct RecycledText {
    id: NodeId,
    last_text: Option<Box<str>>,
}

/// Intact static `Packed::Ops` template root ID harvested for reuse as a unit.
struct RecycledTemplate {
    root_id: NodeId,
    template: Rc<nsh_core::Template>,
}

/// Old core child range `[kids_start..kids_end)` in [`RecyclePool::old_kids_arena`]
/// and O(1) deduplication flag for [`RecyclePool::touched_parents`].
#[derive(Clone, Copy)]
struct CoreParent {
    kids_start: u32,
    kids_end: u32,
    touched: bool,
}

/// Persistent pure-Rust pool of harvested node IDs (no `JsValue`s) reused
/// across render-slot recycling passes (`Renders::render`).
#[derive(Default)]
struct RecyclePool {
    /// Length of `shared.ops` at the start of the pass (for `disqualify_node`).
    ops_start: usize,
    /// Number of nodes/templates harvested during `begin_recycle`.
    harvested: usize,
    views: VecDeque<RecycledElement>,
    text_elems: VecDeque<RecycledElement>,
    texts: VecDeque<RecycledText>,
    templates: VecDeque<RecycledTemplate>,
    /// Element `NodeId`s adopted during this pass (looked up via `d.by_id` at
    /// `end_recycle` so nodes dropped before return never dangle).
    adopted: Vec<NodeId>,
    /// `NodeId`s retired by `disqualify_node` to release at `end_recycle`.
    unused_ids: Vec<NodeId>,
    /// Contiguous arena storing old child `NodeId` slices for `core_children`.
    old_kids_arena: Vec<NodeId>,
    /// Known core parents in this render slot before/during the pass.
    core_children: FxHashMap<NodeId, CoreParent>,
    /// Old core parent for each child unlinked from a harvested parent.
    core_parent: FxHashMap<NodeId, NodeId>,
    /// `(child_id, old_parent_id)` in deterministic pre-order of harvesting.
    unlinked: Vec<(NodeId, NodeId)>,
    touched_parents: Vec<NodeId>,
    /// Reusable scratch vectors for child-order reconciliation.
    scratch_new_kids: Vec<NodeId>,
    scratch_cur: Vec<NodeId>,
}

impl RecyclePool {
    fn clear_for_reuse(&mut self) {
        const CAP: usize = 128;
        self.ops_start = 0;
        self.harvested = 0;
        self.views.clear();
        if self.views.capacity() > CAP {
            self.views.shrink_to_fit();
        }
        self.text_elems.clear();
        if self.text_elems.capacity() > CAP {
            self.text_elems.shrink_to_fit();
        }
        self.texts.clear();
        if self.texts.capacity() > CAP {
            self.texts.shrink_to_fit();
        }
        self.templates.clear();
        if self.templates.capacity() > CAP {
            self.templates.shrink_to_fit();
        }
        self.adopted.clear();
        if self.adopted.capacity() > CAP {
            self.adopted.shrink_to_fit();
        }
        self.unused_ids.clear();
        if self.unused_ids.capacity() > CAP {
            self.unused_ids.shrink_to_fit();
        }
        self.old_kids_arena.clear();
        if self.old_kids_arena.capacity() > CAP * 2 {
            self.old_kids_arena.shrink_to_fit();
        }
        self.core_children.clear();
        if self.core_children.capacity() > CAP * 2 {
            self.core_children.shrink_to_fit();
        }
        self.core_parent.clear();
        if self.core_parent.capacity() > CAP * 2 {
            self.core_parent.shrink_to_fit();
        }
        self.unlinked.clear();
        if self.unlinked.capacity() > CAP * 2 {
            self.unlinked.shrink_to_fit();
        }
        self.touched_parents.clear();
        if self.touched_parents.capacity() > CAP {
            self.touched_parents.shrink_to_fit();
        }
        self.scratch_new_kids.clear();
        if self.scratch_new_kids.capacity() > CAP {
            self.scratch_new_kids.shrink_to_fit();
        }
        self.scratch_cur.clear();
        if self.scratch_cur.capacity() > CAP {
            self.scratch_cur.shrink_to_fit();
        }
    }
}

fn intern_prop_name(name: &str) -> std::borrow::Cow<'static, str> {
    use std::borrow::Cow;
    match name {
        "class" => Cow::Borrowed("class"),
        "style" => Cow::Borrowed("style"),
        "testID" => Cow::Borrowed("testID"),
        "numberOfLines" => Cow::Borrowed("numberOfLines"),
        "ellipsizeMode" => Cow::Borrowed("ellipsizeMode"),
        "accessible" => Cow::Borrowed("accessible"),
        "accessibilityLabel" => Cow::Borrowed("accessibilityLabel"),
        "accessibilityRole" => Cow::Borrowed("accessibilityRole"),
        "accessibilityState" => Cow::Borrowed("accessibilityState"),
        "accessibilityHint" => Cow::Borrowed("accessibilityHint"),
        "accessibilityValue" => Cow::Borrowed("accessibilityValue"),
        "accessibilityDescription" => Cow::Borrowed("accessibilityDescription"),
        "accessibilityLevel" => Cow::Borrowed("accessibilityLevel"),
        "accessibilityElementsHidden" => Cow::Borrowed("accessibilityElementsHidden"),
        "importantForAccessibility" => Cow::Borrowed("importantForAccessibility"),
        "disabled" => Cow::Borrowed("disabled"),
        "copyText" => Cow::Borrowed("copyText"),
        "classList" => Cow::Borrowed("classList"),
        "allowFontScaling" => Cow::Borrowed("allowFontScaling"),
        "maxFontSizeMultiplier" => Cow::Borrowed("maxFontSizeMultiplier"),
        "adjustsFontSizeToFit" => Cow::Borrowed("adjustsFontSizeToFit"),
        "minimumFontScale" => Cow::Borrowed("minimumFontScale"),
        "elevation" => Cow::Borrowed("elevation"),
        "backdropMaterial" => Cow::Borrowed("backdropMaterial"),
        "focusable" => Cow::Borrowed("focusable"),
        "selectable" => Cow::Borrowed("selectable"),
        other => Cow::Owned(other.to_owned()),
    }
}

/// The renderer of `cx`.
#[inline]
fn dom<'a>(cx: *mut JsContext) -> &'a Dom {
    // SAFETY: a projection of the state's field; the renderer is only ever
    // reached by shared reference.
    unsafe { &(*crate::state::state(cx)).dom }
}

/// The most values a canvas may record ([`Limits::max_canvas_ops`]).
///
/// [`Limits::max_canvas_ops`]: nsh_core::js::Limits::max_canvas_ops
pub(crate) fn max_canvas_ops(cx: *mut JsContext) -> usize {
    dom(cx).shared.limits.max_canvas_ops
}

/// Whether a plain app root mounts in the host surface.
pub(crate) fn inline_root(cx: *mut JsContext) -> bool {
    dom(cx).inline_root
}

/// Starts counting the app root's `<Window>` declarations.
pub(crate) fn reset_declared_windows(cx: *mut JsContext) {
    dom(cx).declared_windows.set(0);
}

/// The app root declared a `<Window>` (open or not).
pub(crate) fn note_declared_window(cx: *mut JsContext) {
    let d = dom(cx);
    d.declared_windows.set(d.declared_windows.get() + 1);
}

/// How many `<Window>` scenes the app root declared while it mounted.
pub(crate) fn declared_windows(cx: *mut JsContext) -> u32 {
    dom(cx).declared_windows.get()
}

/// The node data an object holds, or null for other values.
#[inline]
fn node_ptr(cx: *mut JsContext, v: JsValue) -> *mut NodeData {
    // SAFETY: reads the opaque pointer only for objects of the node class.
    unsafe { qjs::JS_GetOpaque(v, dom(cx).classes.node) as *mut NodeData }
}

/// Whether two values are the same object.
#[inline]
pub(crate) fn same_object(a: JsValue, b: JsValue) -> bool {
    same(a, b)
}

/// Whether two values are the same object.
#[inline]
fn same(a: JsValue, b: JsValue) -> bool {
    // SAFETY: inline tag and pointer reads.
    unsafe {
        qjs::JS_VALUE_GET_TAG(a) == qjs::JS_TAG_OBJECT
            && qjs::JS_VALUE_GET_TAG(b) == qjs::JS_TAG_OBJECT
            && qjs::JS_VALUE_GET_PTR(a) == qjs::JS_VALUE_GET_PTR(b)
    }
}

#[inline]
fn ptr_of(v: JsValue) -> usize {
    // SAFETY: inline pointer read.
    unsafe { qjs::JS_VALUE_GET_PTR(v) as usize }
}

fn throw_type(cx: *mut JsContext, message: &str) -> JsValue {
    let message = std::ffi::CString::new(message).unwrap_or_default();
    // SAFETY: throws on a live context; `%s` keeps the message literal.
    unsafe { qjs::JS_ThrowTypeError(cx, c"%s".as_ptr(), message.as_ptr()) }
}

/// The length of the app's array `array` (borrowed, checked to be one),
/// read once, for a native loop over its items: `None` (an exception
/// pending) when reading it threw or it is longer than [`MAX_ARRAY_ITEMS`].
pub(crate) fn checked_len(cx: *mut JsContext, array: JsValue) -> Option<u32> {
    take_len(cx, array, &mut { MAX_ARRAY_ITEMS })
}

/// The length of array `array` (borrowed, checked to be one), read once
/// and taken from `budget` (the items left of [`MAX_ARRAY_ITEMS`] for the
/// value being read); `None` when reading it threw or it is longer than
/// what is left (an exception is pending either way).
pub(crate) fn take_len(cx: *mut JsContext, array: JsValue, budget: &mut u32) -> Option<u32> {
    let mut len: i64 = 0;
    // SAFETY: a length read of a live value.
    if unsafe { qjs::JS_GetLength(cx, array, &mut len) } != 0 {
        return None;
    }
    let len = len.max(0);
    if len > i64::from(*budget) {
        let message = std::ffi::CString::new(format!(
            "nsh: arrays of more than {MAX_ARRAY_ITEMS} items in all cannot be read \
             (one says it has {len})"
        ))
        .unwrap_or_default();
        // SAFETY: throws on a live context; `%s` keeps the message literal.
        unsafe { qjs::JS_ThrowRangeError(cx, c"%s".as_ptr(), message.as_ptr()) };
        return None;
    }
    let len = len as u32;
    *budget -= len;
    Some(len)
}

/// A JS value's string (`ToString`), or `None` when that throws.
pub(crate) fn string_arg(cx: *mut JsContext, v: JsValue) -> Option<String> {
    to_string(cx, v)
}

/// A JS value's string (`ToString`), or `None` when that throws.
fn to_string(cx: *mut JsContext, v: JsValue) -> Option<String> {
    with_str(cx, v, str::to_owned)
}

/// `f` with a JS value's string (`ToString`), borrowed; `None` when that
/// throws.
pub(crate) fn with_str<R>(cx: *mut JsContext, v: JsValue, f: impl FnOnce(&str) -> R) -> Option<R> {
    // SAFETY: a live value; the C string is freed after `f`.
    unsafe {
        let mut len = 0usize;
        let p = qjs::JS_ToCStringLen(cx, &mut len, v);
        if p.is_null() {
            return None;
        }
        let r = f(&String::from_utf8_lossy(std::slice::from_raw_parts(
            p.cast::<u8>(),
            len,
        )));
        qjs::JS_FreeCString(cx, p);
        Some(r)
    }
}

/// `f` with the name of property key `atom`, borrowed (all of it: a NUL
/// in a name does not end it); `None` when making it threw.
fn with_atom_str<R>(cx: *mut JsContext, atom: qjs::JSAtom, f: impl FnOnce(&str) -> R) -> Option<R> {
    let mut len: qjs::size_t = 0;
    // SAFETY: a live atom; the C string is freed after `f`.
    unsafe {
        let p = qjs::JS_AtomToCStringLen(cx, &mut len, atom);
        if p.is_null() {
            return None;
        }
        let r = f(&String::from_utf8_lossy(std::slice::from_raw_parts(
            p.cast::<u8>(),
            len as usize,
        )));
        qjs::JS_FreeCString(cx, p);
        Some(r)
    }
}

impl Dom {
    pub(crate) fn new(raw: *mut JsContext, shared: Rc<Shared>) -> rquickjs::Result<Dom> {
        // SAFETY: registering classes on the context's runtime.
        let classes = unsafe {
            let rt = qjs::JS_GetRuntime(raw);
            let class = |name: &'static CStr,
                         finalizer: qjs::JSClassFinalizer,
                         gc_mark: qjs::JSClassGCMark,
                         call: qjs::JSClassCall| {
                let mut id: qjs::JSClassID = 0;
                qjs::JS_NewClassID(rt, &mut id);
                let def = qjs::JSClassDef {
                    class_name: name.as_ptr(),
                    finalizer,
                    gc_mark,
                    call,
                    exotic: ptr::null_mut(),
                };
                if qjs::JS_NewClass(rt, id, &def) < 0 {
                    return Err(rquickjs::Error::Allocation);
                }
                Ok(id)
            };
            let classes = Classes {
                node: class(c"Node", Some(node_finalize), Some(node_mark), None)?,
                each: class(c"EachRows", Some(each_finalize), Some(each_mark), None)?,
                each_handle: class(
                    c"Each",
                    Some(each_handle_finalize),
                    Some(each_handle_mark),
                    Some(each_call),
                )?,
                shown: class(c"Shown", Some(shown_finalize), Some(shown_mark), None)?,
                template: class(
                    c"Template",
                    Some(template_finalize),
                    Some(template_mark),
                    None,
                )?,
                context: class(
                    c"Context",
                    Some(context_finalize),
                    Some(context_mark),
                    Some(context_call),
                )?,
            };
            // Calls of a context or `<Each>` handle are function calls.
            qjs::JS_SetClassProto(raw, classes.context, qjs::JS_GetFunctionProto(raw));
            qjs::JS_SetClassProto(raw, classes.each_handle, qjs::JS_GetFunctionProto(raw));
            // A node's methods send commands to its view.
            let proto = qjs::JS_NewObject(raw);
            if qjs::JS_IsException(proto) {
                return Err(rquickjs::Error::Exception);
            }
            for (name, length, ..) in NODE_METHODS {
                let mut data = [qjs::JS_NewStringLen(
                    raw,
                    name.as_ptr().cast(),
                    name.len() as _,
                )];
                if qjs::JS_IsException(data[0]) {
                    qjs::JS_FreeValue(raw, proto);
                    return Err(rquickjs::Error::Exception);
                }
                let f = qjs::JS_NewCFunctionData(
                    raw,
                    Some(node_method),
                    *length,
                    0,
                    1,
                    data.as_mut_ptr(),
                );
                qjs::JS_FreeValue(raw, data[0]);
                if qjs::JS_IsException(f) {
                    qjs::JS_FreeValue(raw, proto);
                    return Err(rquickjs::Error::Exception);
                }
                let cname = std::ffi::CString::new(*name).unwrap_or_default();
                if qjs::JS_SetPropertyStr(raw, proto, cname.as_ptr(), f) < 0 {
                    qjs::JS_FreeValue(raw, proto);
                    return Err(rquickjs::Error::Exception);
                }
            }
            qjs::JS_SetClassProto(raw, classes.node, proto);
            classes
        };
        Ok(Dom {
            shared,
            classes,
            next_id: Cell::new(2),
            nodes: RefCell::new(nsh_core::id_table::IdTable::new()),
            root: Cell::new(UNDEFINED),
            inline_root: nsh_core::element::inline_root(),
            os: Cell::new(Os::Ios),
            desktop: Cell::new(false),
            rtl: Cell::new(None),
            env_rtl: Cell::new(false),
            unshown_text: Cell::new(0),
            dismissed: RefCell::new(Vec::new()),
            departing: RefCell::new(Vec::new()),
            dialogs: Cell::new(0),
            page_animations: RefCell::new(BTreeMap::new()),
            lazy_rows: Cell::new(false),
            texts: RefCell::new(FxHashMap::default()),
            layers: RefCell::new(FxHashMap::default()),
            pending_rows: RefCell::new(FxHashMap::default()),
            declared_windows: Cell::new(0),
            template_nodes: Cell::new(Vec::new()),
            merge_live: Cell::new(None),
            // SAFETY: interns static ASCII names; freed in `free_all`.
            element_atoms: ELEMENT_PROPS.map(|name| unsafe {
                qjs::JS_NewAtomLen(raw, name.as_ptr().cast(), name.len() as _)
            }),
            // SAFETY: as above.
            state_atoms: STATE_FIELDS.map(|name| unsafe {
                qjs::JS_NewAtomLen(raw, name.as_ptr().cast(), name.len() as _)
            }),
            // SAFETY: interns static ASCII names; freed in `free_all`.
            ref_atom: unsafe { qjs::JS_NewAtomLen(raw, c"ref".as_ptr(), 3) },
            value_atom: unsafe { qjs::JS_NewAtomLen(raw, c"value".as_ptr(), 5) },
            slot_mode: Cell::new(SLOT_OFF),
            slot_disarmed: Cell::new(false),
            harvesting: Cell::new(false),
            suppress_releases: Cell::new(false),
            slot_nodes: Cell::new(0),
            recycle_pool: RefCell::new(RecyclePool::default()),
            recycle_meta: RefCell::new(FxHashMap::default()),
        })
    }

    /// Frees the values the renderer holds (the state is unregistered).
    pub(crate) fn free_all(&mut self, raw: *mut JsContext) {
        // SAFETY: the renderer's own value; no JS runs from here on.
        unsafe { qjs::JS_FreeValue(raw, self.root.replace(UNDEFINED)) };
        if let Some(f) = self.merge_live.take() {
            // SAFETY: as above.
            unsafe { qjs::JS_FreeValue(raw, f) };
        }
        for atom in std::mem::take(&mut self.element_atoms) {
            // SAFETY: made in `new`; the null atom it leaves needs no free.
            unsafe { qjs::JS_FreeAtom(raw, atom) };
        }
        for atom in std::mem::take(&mut self.state_atoms) {
            // SAFETY: as above.
            unsafe { qjs::JS_FreeAtom(raw, atom) };
        }
        unsafe {
            qjs::JS_FreeAtom(raw, self.ref_atom);
            qjs::JS_FreeAtom(raw, self.value_atom);
        }
        self.ref_atom = 0;
        self.value_atom = 0;
        for page in self.departing.take() {
            page.free(raw);
        }
        for (_, v) in self.dismissed.take() {
            // SAFETY: values the renderer owned.
            unsafe { qjs::JS_FreeValue(raw, v) };
        }
        for (_, layers) in self.layers.take() {
            layers.free_all(raw);
        }
        self.slot_mode.set(SLOT_OFF);
        self.slot_disarmed.set(false);
        self.harvesting.set(false);
        self.suppress_releases.set(false);
        self.slot_nodes.set(0);
        *self.recycle_pool.get_mut() = RecyclePool::default();
        self.recycle_meta.get_mut().clear();
    }

    /// The platform `ios={{…}}` / `android={{…}}` / `web={{…}}` props are
    /// for, and whether `desktop={{…}}` props apply.
    pub(crate) fn set_platform(&self, os: Os, desktop: bool) {
        self.os.set(os);
        self.desktop.set(desktop);
    }

    /// The platform the app runs on.
    pub(crate) fn os(&self) -> Os {
        self.os.get()
    }

    /// Queues the release of a collected animation node or composite (from
    /// a finalizer).
    pub(crate) fn queue_animation_release(&self, op: nsh_core::animation::AnimationOp) {
        self.shared.animation_releases.borrow_mut().push(op);
    }

    /// The surface's layout direction (sent once something is mounted).
    pub(crate) fn set_direction(&self, rtl: bool) {
        self.env_rtl.set(rtl);
        if self.rtl.get().is_some_and(|sent| sent != rtl) {
            self.send_direction();
        }
    }

    fn send_direction(&self) {
        let rtl = self.env_rtl.get();
        self.rtl.set(Some(rtl));
        self.shared.ops.borrow_mut().push(Op::SetProp {
            id: ROOT,
            prop: nsh_core::Prop::LayoutDirection(rtl),
        });
    }

    /// An element update starts: the ops it queues until [`Dom::end_prop_run`]
    /// are the props it wrote, which [`nsh_core::Core::apply_run`] applies as
    /// one.
    pub(crate) fn begin_prop_run(&self) {
        let queued = self.shared.ops.borrow().len();
        self.shared.prop_runs.borrow_mut().begin(queued);
    }

    /// The innermost element update ends.
    pub(crate) fn end_prop_run(&self) {
        let queued = self.shared.ops.borrow().len();
        self.shared.prop_runs.borrow_mut().end(queued);
    }

    /// Queues `op`; `Err` (with a thrown error) over the VM's limit.
    fn push(&self, cx: *mut JsContext, op: Op) -> Result<(), JsValue> {
        let mut ops = self.shared.ops.borrow_mut();
        if ops.len() >= self.shared.limits.max_op_values {
            drop(ops);
            return Err(self.stop(
                cx,
                format!(
                    "the app made more than {} changes at once and was stopped",
                    self.shared.limits.max_op_values
                ),
            ));
        }
        ops.push(op);
        Ok(())
    }

    /// The id for a new JS node; `Err` (with a thrown error, the VM
    /// stopped) once the even `u32` ids are used up. Ids are never reused,
    /// so only an app that keeps recreating its views reaches this.
    fn next_id(&self, cx: *mut JsContext) -> Result<NodeId, JsValue> {
        let id = self.next_id.get();
        // 0 is never handed out: the counter is parked there once it runs out.
        if id == 0 {
            return Err(self.stop(
                cx,
                "the app created more than 2147483647 views and was stopped: NSH node ids \
                 ran out. A list or insert is probably recreating its views on every frame"
                    .to_string(),
            ));
        }
        self.next_id.set(id.checked_add(2).unwrap_or(0));
        Ok(id)
    }

    /// Stops the VM for `reason` and throws it as a `RangeError`.
    fn stop(&self, cx: *mut JsContext, reason: String) -> JsValue {
        self.shared.stop(reason.clone());
        // SAFETY: throws on a live context.
        unsafe {
            let message = std::ffi::CString::new(reason).unwrap_or_default();
            qjs::JS_ThrowRangeError(cx, c"%s".as_ptr(), message.as_ptr())
        }
    }

    /// The live node `id`, or null. Only that node: JS's ids are even and
    /// index `nodes` halved, so an odd id (a Rust component's node, whose
    /// late events reach JS once the component no longer has it) would
    /// otherwise find the JS node one below it.
    fn by_id(&self, id: NodeId) -> *mut NodeData {
        let p = self
            .nodes
            .borrow()
            .get((id >> 1) as usize)
            .copied()
            .unwrap_or(ptr::null_mut());
        // SAFETY: a live node's data, read briefly.
        if p.is_null() || unsafe { (*p).id } != id {
            return ptr::null_mut();
        }
        p
    }
}

/// The methods of nodes (`ref` objects): each sends a command to the
/// node's view, in order with the ops before it. Name, `length`, signature
/// and documentation (declared on the refs of `declarations::REFS`).
pub(crate) const NODE_METHODS: &[(&str, c_int, &str, &str)] = &[
    (
        "focus",
        0,
        decl!("(): void"),
        decl!(
            "Focuses an `<Input>` (shows the keyboard), or gives a view that takes presses the keyboard focus where Tab stops at it (macOS, the web), as Tab does: `focus:` styles, `onFocus`. A view `focusable={false}`, disabled or hidden stays unfocused."
        ),
    ),
    (
        "blur",
        0,
        decl!("(): void"),
        decl!("Unfocuses an `<Input>`, or takes the keyboard focus off a view that takes presses."),
    ),
    (
        "clearSelection",
        0,
        decl!("(): void"),
        decl!(
            "Clears the selection of a `selectable` view, or of the selectable texts inside the view: the highlight goes and the selectable view hears `onSelectionChange` with `\"\"`."
        ),
    ),
    (
        "selectAll",
        0,
        decl!("(): void"),
        decl!(
            "Selects all the text of the `selectable` view this view is or is inside, as the selection menu's Select All does: the texts are highlighted (on phones with the handles and the edit menu) and the selectable view hears `onSelectionChange`."
        ),
    ),
    (
        "setSelection",
        2,
        decl!("(start: number, end?: number): void"),
        decl!("Inputs: selects `start..end` (UTF-16 units; a caret without `end`)."),
    ),
    (
        "insertText",
        1,
        decl!("(text: string): void"),
        decl!(
            "Inputs: inserts `text` in place of the selection as the user's edit: `maxLength` and the line rules apply, `onChange` reports it, and it is one step of the input's undo history where the platform keeps one (a new `value` is not). With `pasteBehavior=\"report\"`, a paste the app allows or rewrites in `onPaste` goes in this way."
        ),
    ),
    (
        "commitComposition",
        0,
        decl!("(): void"),
        decl!(
            "Inputs: ends the input method's composition as the user's commit would: what it composed stays, and a `value` set while the user composed applies now rather than at an end the user may never reach. A chat's send button calls it with the empty value it sets. Nothing happens when no composition is in progress."
        ),
    ),
    (
        "command",
        2,
        decl!("(name: string, args?: unknown): void"),
        decl!(
            "Calls command `name` of a registered native component (`nativeComponent` of `nsh`) with `args` (any JSON value)."
        ),
    ),
    (
        "scrollTo",
        1,
        decl!("(options: { x?: number; y?: number; animated?: boolean }): void"),
        decl!("Scrolls a `<Scroll>` or `List` to an offset."),
    ),
    (
        "zoomTo",
        1,
        decl!("(options: { scale: number; x?: number; y?: number; animated?: boolean }): void"),
        decl!(
            "A zoomable `<Scroll>` (`maximumZoomScale` above `minimumZoomScale`): zooms to `scale` (clamped to the limits), with the content point (`x`, `y`) (unzoomed points) in the middle of the viewport, or around the middle. E.g. double tap to zoom in on the tapped point."
        ),
    ),
    (
        "scrollToOffset",
        1,
        decl!("(options: { offset: number; animated?: boolean }): void"),
        decl!("`List`: scrolls to a content offset along the list's axis."),
    ),
    (
        "scrollToIndex",
        1,
        decl!(
            "(options: { index: number; animated?: boolean; viewPosition?: number; viewOffset?: number }): void"
        ),
        decl!(
            "`List`: scrolls item `index` into view. `viewPosition` places it: 0 at the start of the viewport (default), 0.5 in the middle, 1 at the end; `viewOffset` shifts it further. Resolved natively with the current (measured or estimated) item sizes."
        ),
    ),
    (
        "scrollToEnd",
        1,
        decl!("(options?: { animated?: boolean }): void"),
        decl!("`List`: scrolls to the end of the content (the start of an inverted list)."),
    ),
    (
        "measure",
        0,
        decl!("(): Promise<{ bounds: Bounds; pagePosition: Point } | null>"),
        decl!(
            "Where the view is once this turn's changes are laid out: `bounds` its frame in its parent (as `onLayout`), `pagePosition` its top left corner in the root view it is in (the surface, or its modal), the coordinates of touches' `pageX` / `pageY`: `event.pageX - m.pagePosition.x` is a touch's position in the view. Scroll offsets and zoom scales of the scroll views and lists around it are applied, transforms (animations included) are not. `null` when the view is not in the tree."
        ),
    ),
    (
        "measureScrollPosition",
        0,
        decl!("(): Promise<{ index: number; offset: number } | null>"),
        decl!(
            "`List`: where its viewport starts among its rows once this turn's changes are laid out, as the list lays them out (measured rows at their sizes, the others at their estimates): `index` the first item of the row there, `offset` how far past the row's start (negative in a header before the first row). Read it as the list scrolls (`onScroll`) to keep a reading position; `scrollToIndex({ index, viewOffset: -offset })` puts the viewport's start back there, in a list made anew too. Along the list's axis from the side item 0 is on (the bottom of an inverted list). `null` for a list without items."
        ),
    ),
    (
        "animateLayout",
        1,
        decl!("(transition?: LayoutAnimationAnimation): void"),
        decl!(
            "Animates the frames this view's change moves in this turn, with `transition` (a phase of `LayoutAnimation.configureNext`: `type`, `duration`, `delay`, `springDamping`, a physical spring's `stiffness` / `damping` / `mass`, `bezier`; easing in and out over 300 ms without one): its own frame and its subtree's, its siblings' and its ancestors' siblings' that it pushes, and the content of those that it resizes. The rest of the turn (a list that updates, live data) changes at once, as it would without it, and a view that gains or loses children does not carry the change into them. Insertions and removals are not animated. A `LayoutAnimation.configureNext` in the same turn animates every frame instead. E.g. a header that collapses over a list that keeps updating."
        ),
    ),
    (
        "reveal",
        1,
        decl!("(options?: RevealOptions): void"),
        decl!(
            "Scrolls the `<Scroll>`s around the view, innermost first, so it shows, once this turn's changes are laid out: `vertical` places it along vertical scroll views (`\"start\"` by default), `horizontal` along horizontal ones (`\"nearest\"` by default), `\"nearest\"` moving only what it must; `animated` defaults to `true`. `\"start\"` and `\"end\"` are physical (top / bottom, left / right). Each scroll view stops at its content's ends, past them by its `contentInset`. An unknown alignment throws a `TypeError`. A `List` keeps its own: use its `scrollToIndex`."
        ),
    ),
    (
        "reload",
        0,
        decl!("(): void"),
        decl!("`WebView`: reloads the page."),
    ),
    (
        "goBack",
        0,
        decl!("(): void"),
        decl!("`WebView`: goes back in its history."),
    ),
    (
        "goForward",
        0,
        decl!("(): void"),
        decl!("`WebView`: goes forward in its history."),
    ),
    (
        "stopLoading",
        0,
        decl!("(): void"),
        decl!("`WebView`: stops loading."),
    ),
    (
        "evaluate",
        2,
        decl!(
            "(script: string, options?: { timeout?: number }): Promise<{ value: null | boolean | number | string | unknown[] | { [key: string]: unknown } }>"
        ),
        decl!(
            "`WebView`: runs `script` in the page and resolves with its result, `{ value }`: the script's completion value, or what a Promise it returns settles to, as JSON (`null`, booleans, finite numbers, strings, arrays, plain objects). Rejects with `code` `ERR_NSH_WEBVIEW_SCRIPT` when the script throws, its Promise rejects or its value is not JSON; `ERR_NSH_WEBVIEW_ABORTED` when the page navigates or the web view goes away first; `ETIMEDOUT` after `options.timeout` milliseconds (30 000 by default); `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` where `WebView.evaluateAvailable()` resolves `false`. The value comes from the page: check it before trusting it."
        ),
    ),
    (
        "injectJavaScript",
        1,
        decl!("(script: string): void"),
        decl!("`WebView`: runs JavaScript in the page."),
    ),
    (
        "postMessage",
        1,
        decl!("(data: string): void"),
        decl!("`WebView`: sends `data` to the page (a `message` event on `window`)."),
    ),
    (
        "sendInput",
        1,
        decl!(
            "(input: { type: \"click\"; x: number; y: number } | { type: \"text\"; text: string } | { type: \"key\"; key: \"Enter\" | \"Tab\" | \"Escape\" | \"Backspace\" }): void"
        ),
        decl!(
            "`WebView`: gives the page input as the user's own, so its events are trusted (`isTrusted`), which `injectJavaScript` cannot do: a click at a point of the viewport in CSS pixels (as `getBoundingClientRect()` reports), text typed into what has the page's focus, or a key. A click's events can still be on their way when the next call starts: let it settle (a frame or so) before typing after it. It takes the keyboard focus for the web view. Needs `\"webview\": { \"input\": true }` in `nsh.json`'s capabilities, also when the app declares none. macOS only for now; elsewhere it does nothing (`WebView.inputAvailable()` tells)."
        ),
    ),
    (
        "load",
        1,
        decl!("(options: { src: string; headers?: Record<string, string> }): void"),
        decl!(
            "`WebView`: loads `src`, sending `headers` with the page's own request only, not with its images, scripts or other subresources, its later navigations or reloads; e.g. `Authorization` for a signed-in page, without putting the token in the URL. The page then shows as with `src` (a later change of the `src` prop loads that instead). Its host must be one `webview.hosts` allows, else nothing loads. A header whose name is not an HTTP token or whose value holds a line break throws. Header values are not logged. macOS, iOS, Android, Windows, Linux and the GPUI backend send them; the browser backend has no way to and does nothing."
        ),
    ),
    (
        "seek",
        1,
        decl!("(seconds: number): void"),
        decl!("`Video`: jumps to `seconds`."),
    ),
];

/// A node method: `this` is the node, data the method's name.
unsafe extern "C" fn node_method(
    cx: *mut JsContext,
    this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: one data value (the name); arguments are borrowed; values
    // made here are freed.
    let Some(name) = to_string(cx, unsafe { *data }) else {
        return qjs::JS_EXCEPTION;
    };
    if name == "evaluate" {
        return crate::components::evaluate(
            cx,
            node_id(cx, this),
            arg(argc, argv, 0),
            arg(argc, argv, 1),
        );
    }
    let Some(id) = node_id(cx, this) else {
        return throw_type(cx, "nsh: not a node");
    };
    let this_ptr = node_ptr(cx, this);
    if !this_ptr.is_null() {
        // Imperative methods may observe or mutate node state; never recycle it.
        if let Err(e) = disqualify_node(cx, this_ptr) {
            return e;
        }
    }
    if name == "measure" {
        return crate::components::measure(cx, id);
    }
    if name == "measureScrollPosition" {
        return crate::components::measure_scroll_position(cx, id);
    }
    let a0 = arg(argc, argv, 0);
    let number = |v: JsValue| -> JsValue {
        let mut n = 0f64;
        unsafe { qjs::JS_ToFloat64(cx, &mut n, v) };
        qjs::JS_NewFloat64(n)
    };
    let field = |obj: JsValue, key: &CStr| -> JsValue {
        unsafe {
            if qjs::JS_IsObject(obj) {
                qjs::JS_GetPropertyStr(cx, obj, key.as_ptr())
            } else {
                UNDEFINED
            }
        }
    };
    let (command, argument) = unsafe {
        match name.as_str() {
            "setSelection" => {
                let o = qjs::JS_NewObject(cx);
                let start = number(a0);
                let a1 = arg(argc, argv, 1);
                let end = if qjs::JS_IsUndefined(a1) {
                    start
                } else {
                    number(a1)
                };
                qjs::JS_SetPropertyStr(cx, o, c"start".as_ptr(), start);
                qjs::JS_SetPropertyStr(cx, o, c"end".as_ptr(), end);
                ("setSelection", o)
            }
            "command" => {
                let o = qjs::JS_NewObject(cx);
                qjs::JS_SetPropertyStr(cx, o, c"name".as_ptr(), qjs::JS_DupValue(cx, a0));
                qjs::JS_SetPropertyStr(
                    cx,
                    o,
                    c"args".as_ptr(),
                    qjs::JS_DupValue(cx, arg(argc, argv, 1)),
                );
                ("native", o)
            }
            "scrollToOffset" => {
                let o = qjs::JS_NewObject(cx);
                let offset = field(a0, c"offset");
                qjs::JS_SetPropertyStr(cx, o, c"x".as_ptr(), qjs::JS_DupValue(cx, offset));
                qjs::JS_SetPropertyStr(cx, o, c"y".as_ptr(), offset);
                qjs::JS_SetPropertyStr(cx, o, c"animated".as_ptr(), field(a0, c"animated"));
                ("scrollTo", o)
            }
            // The phase `update` of a layout animation sent to this node.
            "animateLayout" => {
                let o = qjs::JS_NewObject(cx);
                let update = if qjs::JS_IsObject(a0) {
                    qjs::JS_DupValue(cx, a0)
                } else {
                    qjs::JS_NewObject(cx)
                };
                qjs::JS_SetPropertyStr(cx, o, c"update".as_ptr(), update);
                ("layoutAnimation", o)
            }
            "scrollToEnd" if qjs::JS_IsUndefined(a0) => ("scrollToEnd", qjs::JS_NewObject(cx)),
            other => (
                NODE_METHODS
                    .iter()
                    .find(|(n, ..)| *n == other)
                    .map_or("", |(n, ..)| *n),
                qjs::JS_DupValue(cx, a0),
            ),
        }
    };
    // SAFETY: a context reference for the decoder, which takes `argument`.
    let js_cx = unsafe { Ctx::from_raw(std::ptr::NonNull::new_unchecked(cx)) };
    let value = unsafe { Value::from_raw(js_cx, argument) };
    match crate::protocol::decode_command(command, value) {
        Ok(Some(command)) => {
            let d = dom(cx);
            if matches!(command, nsh_core::Command::LayoutAnimation(_)) {
                d.shared.has_layout_animation.set(true);
            }
            d.push(cx, Op::Command { id, command })
                .err()
                .unwrap_or(UNDEFINED)
        }
        Ok(None) => UNDEFINED,
        Err(rquickjs::Error::Exception) => qjs::JS_EXCEPTION,
        Err(e) => throw_type(cx, &format!("nsh: {name}: {e}")),
    }
}

/// Makes the root view's object (after the state is installed).
pub(crate) fn init(raw: *mut JsContext) -> rquickjs::Result<()> {
    let root = new_node(raw, ROOT, false, None);
    // SAFETY: inline tag check.
    if unsafe { qjs::JS_IsException(root) } {
        return Err(rquickjs::Error::Exception);
    }
    dom(raw).root.set(root);
    Ok(())
}

/// Fast-path node allocation without active render-slot pool tracking.
fn new_node_plain_with_flags(
    cx: *mut JsContext,
    d: &Dom,
    id: NodeId,
    text: bool,
    tag: Option<Tag>,
    recycle_flags: u8,
) -> JsValue {
    if tag == Some(Tag::Modal) {
        d.dialogs.set(d.dialogs.get() + 1);
    }
    let data = Box::into_raw(Box::new(NodeData {
        id,
        text,
        tag,
        popped: UNDEFINED,
        touch: Vec::new(),
        pan_gated: false,
        context_menu: false,
        platform_keys: Vec::new(),
        retained: Vec::new(),
        functions: 0,
        parent_ptr: ptr::null_mut(),
        first_child: ptr::null_mut(),
        last_child: ptr::null_mut(),
        prev_sibling: ptr::null_mut(),
        next_sibling: ptr::null_mut(),
        handlers: Vec::new(),
        content: DETACHED,
        placeholder_row: 0,
        places: false,
        recycle_flags,
        object: UNDEFINED,
        owner: reactive::owner_handle(cx),
    }));
    // SAFETY: a registered class; the opaque is the boxed data, freed by
    // the finalizer.
    let obj = unsafe {
        let obj = qjs::JS_NewObjectClass(cx, d.classes.node as _);
        if qjs::JS_IsException(obj) {
            if tag == Some(Tag::Modal) {
                d.dialogs.set(d.dialogs.get() - 1);
            }
            drop(Box::from_raw(data));
            return obj;
        }
        qjs::JS_SetOpaque(obj, data as *mut c_void);
        (*data).object = obj;
        obj
    };
    let index = (id >> 1) as usize;
    d.nodes.borrow_mut().insert(index, data);
    if tag == Some(Tag::Screen) && reactive::has_owner(cx) {
        let mut id = qjs::JS_NewFloat64(id as f64);
        // SAFETY: one numeric data value, copied into the cleanup.
        let cleanup = unsafe { qjs::JS_NewCFunctionData(cx, Some(screen_gone), 0, 0, 1, &mut id) };
        reactive::add_cleanup(cx, cleanup);
    }
    obj
}

/// Cold-path node allocation while a render-slot pass is active.
#[cold]
fn new_node_in_slot(
    cx: *mut JsContext,
    d: &Dom,
    id: NodeId,
    text: bool,
    tag: Option<Tag>,
) -> JsValue {
    let is_plain = text || matches!(tag, Some(Tag::View | Tag::Text));
    let flags = if !is_plain {
        disarm_active_slot(d);
        FLAG_NO_RECYCLE
    } else if matches!(d.slot_mode.get(), SLOT_ARMING | SLOT_RECYCLING) && bump_slot_nodes(d, 1) {
        FLAG_TRACKS
    } else {
        0
    };
    let obj = new_node_plain_with_flags(cx, d, id, text, tag, flags);
    if !unsafe { qjs::JS_IsException(obj) } && d.slot_mode.get() == SLOT_RECYCLING {
        d.recycle_pool.borrow_mut().core_children.insert(
            id,
            CoreParent {
                kids_start: 0,
                kids_end: 0,
                touched: false,
            },
        );
    }
    obj
}

/// A new node object for id `id` (owned).
#[inline]
fn new_node(cx: *mut JsContext, id: NodeId, text: bool, tag: Option<Tag>) -> JsValue {
    let d = dom(cx);
    if d.slot_mode.get() == SLOT_OFF {
        return new_node_plain_with_flags(cx, d, id, text, tag, 0);
    }
    new_node_in_slot(cx, d, id, text, tag)
}

unsafe extern "C" fn screen_gone(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    let mut id = 0f64;
    // SAFETY: new_node supplied the screen id as the sole data value.
    unsafe { qjs::JS_ToFloat64(cx, &mut id, *data) };
    dom(cx).page_animations.borrow_mut().remove(&(id as NodeId));
    crate::desktop::clear_screen(cx, id as NodeId);
    UNDEFINED
}

unsafe extern "C" fn context_menu_gone(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    let mut id = 0f64;
    // SAFETY: set_prop supplied the view id as the sole data value.
    unsafe { qjs::JS_ToFloat64(cx, &mut id, *data) };
    crate::desktop::clear_header(cx, id as NodeId, crate::desktop::Handlers::ContextMenu);
    UNDEFINED
}

/// Logs `message` with the VM's warnings (once), as a host prop's.
pub(crate) fn warn(cx: *mut JsContext, message: String) {
    dom(cx).shared.warnings.borrow_mut().warn(message);
}

/// Logs what `warnings` collected, with the VM's (each once).
pub(crate) fn merge_warnings(cx: *mut JsContext, warnings: crate::protocol::Warnings) {
    dom(cx).shared.warnings.borrow_mut().merge(warnings);
}

/// Node `id`'s object (owned), or `null` once JS let it go.
pub(crate) fn node_value(cx: *mut JsContext, id: NodeId) -> JsValue {
    let p = dom(cx).by_id(id);
    if p.is_null() {
        return qjs::JS_NULL;
    }
    // SAFETY: live node data (it leaves the table when its object is
    // finalized); the object is live while it is there.
    unsafe { qjs::JS_DupValue(cx, (*p).object) }
}

/// The id of node object `v`, if it is one.
pub(crate) fn node_id(cx: *mut JsContext, v: JsValue) -> Option<NodeId> {
    let p = node_ptr(cx, v);
    // SAFETY: live node data.
    (!p.is_null()).then(|| unsafe { (*p).id })
}

/// Keeps `value` (borrowed; objects only) alive with node `node` under
/// `key`, replacing what it kept there: the animated values a view reads.
pub(crate) fn retain(cx: *mut JsContext, node: JsValue, key: &'static str, value: JsValue) {
    let p = node_ptr(cx, node);
    if !p.is_null() {
        retain_in(cx, p, key.into(), value);
    }
}

/// Reads or moves the head of the functions Rust keeps for node `id`
/// (`NodeData::functions`); `None` with no such node, or with the renderer
/// going. `f` runs no JS.
pub(crate) fn kept_functions<R>(
    cx: *mut JsContext,
    id: NodeId,
    f: impl FnOnce(&mut u32) -> R,
) -> Option<R> {
    let state = crate::state::state(cx);
    if state.is_null() {
        return None;
    }
    // SAFETY: a projection of the live state's renderer.
    let p = unsafe { &(*state).dom }.by_id(id);
    // SAFETY: live node data, read by no one else until `f` returns.
    (!p.is_null()).then(|| f(unsafe { &mut (*p).functions }))
}

/// Whether the value the node keeps under `key` is an animated value.
fn retains_animated(cx: *mut JsContext, p: *mut NodeData, key: &str) -> bool {
    // SAFETY: live node data; the reader gets its own reference, so no
    // borrow is held while it reads (a getter may run JS).
    let kept = unsafe {
        (*p).retained
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| qjs::JS_DupValue(cx, *v))
    };
    let Some(kept) = kept else {
        return false;
    };
    // SAFETY: a context reference for the reader, which owns `kept`.
    let kept =
        unsafe { Value::from_raw(Ctx::from_raw(std::ptr::NonNull::new_unchecked(cx)), kept) };
    crate::protocol::animated_value(&kept).is_some()
}

fn retain_in(
    cx: *mut JsContext,
    p: *mut NodeData,
    key: std::borrow::Cow<'static, str>,
    value: JsValue,
) {
    // SAFETY: live node data; the node owns a dup; the old one is freed
    // after the borrow ends (its finalizer may run).
    let old = unsafe {
        let retained = &mut (*p).retained;
        let old = retained
            .iter()
            .position(|(k, _)| *k == key)
            .map(|i| retained.remove(i).1);
        if qjs::JS_IsObject(value) {
            retained.push((key, qjs::JS_DupValue(cx, value)));
        }
        old
    };
    if let Some(old) = old {
        // SAFETY: the value the node owned.
        unsafe { qjs::JS_FreeValue(cx, old) };
    }
}

/// Replaces the animated-value JS handles retained for `node`'s `style`
/// prop: empty for plain styles so plain style objects are never pinned and
/// `NodeData::retained` does not even allocate.
fn retain_style(cx: *mut JsContext, p: *mut NodeData, animated: &[Value<'_>]) {
    // SAFETY: live node data; no JS runs while mutating `retained`. New
    // handles are dup'd before old ones are freed so an animated value kept
    // across style updates never transiently drops to refcount 0.
    let old = unsafe {
        let retained = &mut (*p).retained;
        if retained.is_empty() && animated.is_empty() {
            return;
        }
        let mut old = Vec::new();
        let mut i = 0;
        while i < retained.len() {
            if retained[i].0 == "style" {
                old.push(retained.swap_remove(i).1);
            } else {
                i += 1;
            }
        }
        for v in animated {
            let raw = v.as_raw();
            if qjs::JS_IsObject(raw)
                && !retained
                    .iter()
                    .any(|(k, kept)| *k == "style" && same(*kept, raw))
            {
                retained.push((
                    std::borrow::Cow::Borrowed("style"),
                    qjs::JS_DupValue(cx, raw),
                ));
            }
        }
        old
    };
    if !old.is_empty() {
        free_values(cx, old);
    }
}

/// The host's shared state.
pub(crate) fn shared(cx: *mut JsContext) -> Rc<Shared> {
    dom(cx).shared.clone()
}

/// A copy of the own enumerable properties of `values` (borrowed), later
/// ones winning, getters kept: a new object (owned).
pub(crate) fn merge_values(cx: *mut JsContext, values: &mut [JsValue]) -> JsValue {
    merge_copy(cx, values.len() as c_int, values.as_mut_ptr())
}

/// The surface's root node (borrowed).
pub(crate) fn root_value(cx: *mut JsContext) -> JsValue {
    dom(cx).root.get()
}

/// Queues `op` (for the components' glue).
pub(crate) fn push_op(cx: *mut JsContext, op: Op) -> Result<(), JsValue> {
    dom(cx).push(cx, op)
}

/// An element update starts ([`end_prop_run`] ends it).
pub(crate) fn begin_prop_run(cx: *mut JsContext) {
    dom(cx).begin_prop_run();
}

/// The innermost element update ends: its ops are one run of props.
pub(crate) fn end_prop_run(cx: *mut JsContext) {
    dom(cx).end_prop_run();
}

/// A new host element (owned).
pub(crate) fn create_element(cx: *mut JsContext, tag: Tag) -> Result<JsValue, JsValue> {
    let id = next_id(cx)?;
    dom(cx).push(cx, Op::Create { id, tag })?;
    Ok(new_node(cx, id, false, Some(tag)))
}

/// Disarms the active render-slot pass when a non-plain node/prop is seen or
/// [`MAX_SLOT_NODES`] is exceeded.
#[inline]
fn disarm_active_slot(d: &Dom) {
    match d.slot_mode.get() {
        SLOT_ARMING => {
            d.slot_mode.set(SLOT_OFF);
            d.slot_disarmed.set(true);
        }
        SLOT_RECYCLING => {
            d.slot_mode.set(SLOT_DRAINING);
            d.slot_disarmed.set(true);
        }
        _ => {}
    }
}

/// Advances the active render-slot node counter by `add`; disarms and returns
/// `false` once [`MAX_SLOT_NODES`] is exceeded.
#[inline]
fn bump_slot_nodes(d: &Dom, add: usize) -> bool {
    let next = d.slot_nodes.get().saturating_add(add as u16);
    d.slot_nodes.set(next);
    if usize::from(next) > MAX_SLOT_NODES {
        disarm_active_slot(d);
        return false;
    }
    true
}

/// Drops what recycling tracked of a view that goes.
#[cold]
#[inline(never)]
fn forget_recycle_meta(d: &Dom, id: NodeId) {
    d.recycle_meta.borrow_mut().remove(&id);
    maybe_shrink_recycle_meta(d);
}

/// Shrinks `d.recycle_meta` when all tracked slots have disarmed or unmounted,
/// or after heavy slot churn leaves excess hashbrown capacity.
fn maybe_shrink_recycle_meta(d: &Dom) {
    let mut meta = d.recycle_meta.borrow_mut();
    if meta.is_empty() {
        if meta.capacity() > 0 {
            *meta = FxHashMap::default();
        }
    } else if meta.capacity() > meta.len().max(64) * 4 {
        meta.shrink_to_fit();
    }
}

/// Result of inspecting a render slot's existing subtree in O(min(N, 65))
/// with zero heap allocation.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotCheck {
    Empty,
    Plain(usize),
    Reject,
}

#[inline]
unsafe fn node_is_plain_for_slot(p: *mut NodeData) -> bool {
    // SAFETY: caller guarantees `p` is live `NodeData`.
    unsafe {
        ((*p).recycle_flags & FLAG_NO_RECYCLE == 0)
            && ((*p).text || matches!((*p).tag, Some(Tag::View | Tag::Text)))
            && !(*p).places
            && !(*p).pan_gated
            && !(*p).context_menu
            && (*p).functions == 0
            && (*p).content == DETACHED
            && (*p).handlers.is_empty()
            && (*p).touch.is_empty()
            && (*p).platform_keys.is_empty()
            && (*p).retained.is_empty()
    }
}

/// Walks `hp`'s descendants (excluding `hp` itself) up to [`MAX_SLOT_NODES`]
/// via intrusive links without allocating.
fn check_slot_subtree_ptr(hp: *mut NodeData) -> SlotCheck {
    // SAFETY: `hp` and its linked subtree are live `NodeData`.
    unsafe {
        let mut cur = (*hp).first_child;
        if cur.is_null() {
            return SlotCheck::Empty;
        }
        let mut count = 0usize;
        while !cur.is_null() {
            count += 1;
            if count > MAX_SLOT_NODES || !node_is_plain_for_slot(cur) {
                return SlotCheck::Reject;
            }
            if !(*cur).first_child.is_null() {
                cur = (*cur).first_child;
            } else {
                while cur != hp && (*cur).next_sibling.is_null() {
                    cur = (*cur).parent_ptr;
                }
                if cur == hp || cur.is_null() {
                    break;
                }
                cur = (*cur).next_sibling;
            }
        }
        SlotCheck::Plain(count)
    }
}

/// Clears tracking flags and removes `recycle_meta` entries for `root` and all
/// its descendants without allocating.
unsafe fn purge_node_subtree_meta(d: &Dom, root: *mut NodeData) {
    if root.is_null() {
        return;
    }
    let mut removed_any = false;
    let mut cur = root;
    // SAFETY: caller guarantees `root` and its descendants are live `NodeData`.
    unsafe {
        let stop_parent = (*root).parent_ptr;
        loop {
            let flags = (*cur).recycle_flags;
            if flags & (FLAG_TRACKS | FLAG_HAS_META | FLAG_ADOPTED) != 0 {
                if flags & FLAG_HAS_META != 0 {
                    d.recycle_meta.borrow_mut().remove(&(*cur).id);
                    removed_any = true;
                }
                (*cur).recycle_flags &= !(FLAG_TRACKS | FLAG_HAS_META | FLAG_ADOPTED);
            }
            if !(*cur).first_child.is_null() {
                cur = (*cur).first_child;
            } else {
                while cur != root && (*cur).next_sibling.is_null() {
                    cur = (*cur).parent_ptr;
                }
                if cur == root || cur == stop_parent || cur.is_null() {
                    break;
                }
                cur = (*cur).next_sibling;
            }
        }
    }
    if removed_any {
        maybe_shrink_recycle_meta(d);
    }
}

/// Detaches all current children of `parent` via [`take_out`] without calling
/// `touch::terminate` yet. When an active responder was inside `parent`, keeps
/// the detached children alive for [`finish_detached_children`] after the
/// replacement subtree mounts; otherwise frees them immediately so old and new
/// subtrees do not overlap in memory.
pub(crate) fn detach_children_deferred(
    cx: *mut JsContext,
    parent: JsValue,
    terminated: &mut Option<Box<crate::touch::Terminated>>,
) -> Result<Vec<JsValue>, JsValue> {
    let p = node_ptr(cx, parent);
    if p.is_null() || unsafe { (*p).first_child.is_null() } {
        return Ok(Vec::new());
    }
    let children = dup_children(cx, p);
    for &child in &children {
        if let Err(e) = take_out(cx, parent, child, terminated) {
            free_values(cx, children);
            return Err(e);
        }
    }
    if terminated.is_none() {
        free_values(cx, children);
        return Ok(Vec::new());
    }
    Ok(children)
}

/// Runs deferred `touch::terminate` after the slot's replacement content is
/// mounted (or after a throw) and releases `old_children`.
pub(crate) fn finish_detached_children(
    cx: *mut JsContext,
    old_children: Vec<JsValue>,
    terminated: Option<Box<crate::touch::Terminated>>,
    result: Result<(), JsValue>,
) -> Result<(), JsValue> {
    let res = crate::touch::terminate(cx, terminated, result);
    free_values(cx, old_children);
    res
}

/// Silently detaches and releases any partial children inside `parent` during
/// error cleanup without invoking user JS or clobbering the caller's exception.
pub(crate) fn discard_children_silent(cx: *mut JsContext, parent: JsValue) {
    let p = node_ptr(cx, parent);
    if p.is_null() || unsafe { (*p).first_child.is_null() } {
        return;
    }
    let d = dom(cx);
    // SAFETY: `p` and its linked subtree are live.
    unsafe { purge_node_subtree_meta(d, p) };
    let children = dup_children(cx, p);
    let mut ignored = None;
    for &child in &children {
        let _ = take_out(cx, parent, child, &mut ignored);
    }
    // SAFETY: drop any secondary op-limit error so caller restores primary exc.
    unsafe {
        if qjs::JS_HasException(cx) {
            let dropped = qjs::JS_GetException(cx);
            qjs::JS_FreeValue(cx, dropped);
        }
    }
    free_values(cx, children);
}

/// Starts an arming render-slot pass (Render #2 of a bounded plain slot).
pub(crate) fn begin_arming(cx: *mut JsContext) {
    let d = dom(cx);
    d.slot_mode.set(SLOT_ARMING);
    d.slot_disarmed.set(false);
    d.slot_nodes.set(0);
}

/// Finishes an arming render-slot pass and returns the slot's next state.
pub(crate) fn end_arming(cx: *mut JsContext, holder: JsValue) -> i32 {
    let d = dom(cx);
    d.slot_mode.set(SLOT_OFF);
    let disarmed = d.slot_disarmed.replace(false);
    d.slot_nodes.set(0);
    let hp = node_ptr(cx, holder);
    if hp.is_null() {
        return SLOT_STATE_DISABLED;
    }
    if !disarmed {
        match check_slot_subtree_ptr(hp) {
            SlotCheck::Plain(_) => return SLOT_STATE_RECYCLING,
            SlotCheck::Empty => return SLOT_STATE_UNTESTED,
            SlotCheck::Reject => {}
        }
    }
    // SAFETY: `hp` is live `NodeData`.
    unsafe { purge_node_subtree_meta(d, hp) };
    SLOT_STATE_DISABLED
}

/// Aborts an arming render-slot pass after the render function threw.
pub(crate) fn abort_arming(cx: *mut JsContext, holder: JsValue) {
    let d = dom(cx);
    d.slot_mode.set(SLOT_OFF);
    d.slot_disarmed.set(false);
    d.slot_nodes.set(0);
    discard_children_silent(cx, holder);
}

/// Prepares an existing render slot for an update pass, disarming non-plain or
/// oversized (`> 64`-node) slots onto the untracked path immediately. The old
/// children stay in `holder` except in a recycling pass: the caller shows the
/// new content over them once it is made ([`replace_children`]).
pub(crate) fn prepare_slot_update(
    cx: *mut JsContext,
    holder: JsValue,
    state: i32,
) -> (SlotPass, i32) {
    if state == SLOT_STATE_DISABLED {
        return (SlotPass::Untracked, SLOT_STATE_DISABLED);
    }
    let d = dom(cx);
    let hp = node_ptr(cx, holder);
    if hp.is_null() {
        return (SlotPass::Untracked, SLOT_STATE_DISABLED);
    }
    // SAFETY: `hp` is live `NodeData`.
    let hp_id = unsafe { (*hp).id };
    let blocked = d.shared.has_layout_animation.get()
        || d.slot_mode.get() != SLOT_OFF
        || crate::touch::has_active_under(cx, hp_id);
    if blocked {
        if state == SLOT_STATE_RECYCLING {
            // SAFETY: `hp` is live `NodeData`.
            unsafe { purge_node_subtree_meta(d, hp) };
        }
        return (SlotPass::Untracked, SLOT_STATE_UNTESTED);
    }
    match check_slot_subtree_ptr(hp) {
        SlotCheck::Empty => (SlotPass::Untracked, SLOT_STATE_UNTESTED),
        SlotCheck::Reject => {
            if state == SLOT_STATE_RECYCLING {
                // SAFETY: `hp` is live `NodeData`.
                unsafe { purge_node_subtree_meta(d, hp) };
            }
            (SlotPass::Untracked, SLOT_STATE_DISABLED)
        }
        SlotCheck::Plain(_) if state == SLOT_STATE_UNTESTED => {
            begin_arming(cx);
            (SlotPass::Arming, SLOT_STATE_RECYCLING)
        }
        SlotCheck::Plain(_) => {
            begin_recycle_inner(cx, d, hp, hp_id);
            (SlotPass::Recycling, SLOT_STATE_RECYCLING)
        }
    }
}

#[cfg(test)]
pub(crate) fn clear_children(cx: *mut JsContext, parent: JsValue) -> Result<(), JsValue> {
    let mut terminated = None;
    let old = detach_children_deferred(cx, parent, &mut terminated)?;
    finish_detached_children(cx, old, terminated, Ok(()))
}

/// Whether a Tailwind class string uses interaction states, group/peer
/// markers, selection, transitions, or keyframe animations that belong to a
/// single mounted view and must not be recycled across items.
fn class_forbids_recycle(s: &str) -> bool {
    for token in s.split_ascii_whitespace() {
        let mut parts = token.split(':');
        let Some(last) = parts.next_back() else {
            continue;
        };
        for variant in parts {
            if matches!(
                variant,
                "hover"
                    | "active"
                    | "focus"
                    | "focus-visible"
                    | "focus-within"
                    | "selection"
                    | "data-dragging"
            ) || variant.starts_with("group-hover")
                || variant.starts_with("group-active")
                || variant.starts_with("group-focus")
                || variant.starts_with("peer-")
            {
                return true;
            }
        }
        let util = last.strip_prefix('!').unwrap_or(last);
        if matches!(
            util,
            "group" | "peer" | "transition" | "select-text" | "select-all" | "select-auto"
        ) || util.starts_with("group/")
            || util.starts_with("peer/")
            || util.starts_with("duration-")
            || util.starts_with("delay-")
            || util.starts_with("ease-")
            || (util.starts_with("transition-") && util != "transition-none")
            || (util.starts_with("animate-") && util != "animate-none")
        {
            return true;
        }
    }
    false
}

/// Whether a decoded style uses transitions, animations, interactive glass,
/// user-select, or animated values that must not be recycled across items.
fn style_forbids_recycle(
    style: &nsh_core::Style,
    patch: &nsh_core::StylePatch,
    has_animated: bool,
) -> bool {
    use nsh_core::{StyleDecl, StyleKey};
    has_animated
        || style.view.transition.is_some()
        || style.view.animation.is_some()
        || style.view.glass_interactive
        || patch.decls().iter().any(|d| {
            matches!(
                d,
                StyleDecl::Set(
                    StyleKey::TransitionProperty
                        | StyleKey::TransitionDuration
                        | StyleKey::TransitionDelay
                        | StyleKey::TransitionTimingFunction
                        | StyleKey::AnimationName
                        | StyleKey::AnimationDuration
                        | StyleKey::AnimationDelay
                        | StyleKey::AnimationTimingFunction
                        | StyleKey::AnimationIterationCount
                        | StyleKey::AnimationFrameRate
                        | StyleKey::UserSelect,
                    _
                )
            )
        })
}

/// Whether a host prop forbids recycling this node across render-slot items.
fn prop_forbids_recycle(cx: *mut JsContext, name: &str, value: JsValue) -> bool {
    if matches!(
        name,
        "component"
            | "componentSlot"
            | "componentRender"
            | "contextMenu"
            | "headerLeftItems"
            | "headerRightItems"
            | "panActivation"
            | "pan"
            | "pinch"
            | "rotation"
            | "scrollValue"
            | "pullValue"
            | "stickyHeaderOffset"
            | "uniforms"
            | "tooltip"
            | "dragPreview"
            | "canDrop"
            | "dragValue"
            | "ripple"
            | "sharedElement"
            | "sharedBounds"
            | "sharedScope"
            | "sharedTransition"
            | "sharedResize"
            | "captureKeys"
            | "windowDrag"
            | "windowControl"
            | "windowResize"
            | "nativeID"
            | "scrollEdgeElement"
            | "accessibilityLiveRegion"
            | "importantForAccessibility"
            | "accessibilityActiveDescendant"
            | "accessibilityControls"
            | "accessibilityDescribedBy"
            | "contentStyle"
            | "contentClass"
            | "ios"
            | "android"
            | "macos"
            | "windows"
            | "desktop"
            | "web"
    ) || name.starts_with('$')
        || nsh_core::js::host::style_patch_prop(name).is_some()
        || crate::touch::touch_prop(name).is_some()
    {
        return true;
    }
    if name == "focusable" {
        // SAFETY: inline tag checks on borrowed `value`.
        return unsafe {
            !qjs::JS_IsUndefined(value) && !qjs::JS_IsNull(value) && qjs::JS_ToBool(cx, value) != 0
        };
    }
    if name == "selectable" {
        // SAFETY: inline check on borrowed `value`.
        return unsafe { qjs::JS_ToBool(cx, value) == 1 };
    }
    if name == "class" {
        // SAFETY: inline tag check.
        return unsafe { qjs::JS_IsString(value) }
            && with_str(cx, value, class_forbids_recycle) == Some(true);
    }
    if name == "classList" {
        // SAFETY: inline tag check.
        if !unsafe { qjs::JS_IsObject(value) } {
            return false;
        }
        let Ok(keys) = OwnKeys::of(cx, value) else {
            return true;
        };
        for atom in keys.atoms() {
            if with_atom_str(cx, atom, class_forbids_recycle) == Some(true) {
                return true;
            }
        }
        return false;
    }
    if name.len() > 2
        && name.starts_with("on")
        && name.as_bytes()[2].is_ascii_uppercase()
        && EventKind::from_handler(name).is_some()
    {
        // SAFETY: inline function check on borrowed `value`.
        return unsafe { qjs::JS_IsFunction(cx, value) };
    }
    false
}

/// Checks once at `pack()` time whether a static `Packed::Ops` template uses
/// only stateless plain properties safe to reuse across render-slot items.
fn template_is_recyclable(template: &nsh_core::Template) -> bool {
    use nsh_core::{AccessibilityProp, KeyCapture, LiveRegion, Prop, overlay::TooltipContent};
    let mut ok = true;
    template.for_each_op(0, |op| {
        if !ok {
            return;
        }
        match op {
            Op::SetStyle { style, patch, .. } => {
                if style_forbids_recycle(&style, &patch, false) {
                    ok = false;
                }
            }
            Op::SetProp { prop, .. } => {
                let forbidden = match prop {
                    Prop::Class(c) => class_forbids_recycle(&c),
                    Prop::ClassList(list) => list.iter().any(|c| class_forbids_recycle(c)),
                    Prop::Focusable(Some(true)) | Prop::SelectableView(true) => true,
                    Prop::SharedElement(Some(_))
                    | Prop::SharedBounds(Some(_))
                    | Prop::SharedScope(Some(_))
                    | Prop::SharedTransition(Some(_))
                    | Prop::SharedResize(_)
                    | Prop::NativeId(Some(_))
                    | Prop::Ripple(Some(_))
                    | Prop::WindowDrag(Some(_))
                    | Prop::WindowControl(Some(_))
                    | Prop::WindowResize(Some(_))
                    | Prop::ScrollEdgeElement(Some(_))
                    | Prop::DragValue(Some(_))
                    | Prop::DragPreview(Some(_))
                    | Prop::CanDrop(Some(_)) => true,
                    Prop::KeyCapture(k) => k != KeyCapture::None,
                    Prop::Accessibility(AccessibilityProp::LiveRegion(r)) => r != LiveRegion::None,
                    Prop::Accessibility(
                        AccessibilityProp::Important(..)
                        | AccessibilityProp::ActiveDescendant(..)
                        | AccessibilityProp::Controls(..)
                        | AccessibilityProp::DescribedBy(..),
                    ) => true,
                    Prop::Tooltip(t) => t != TooltipContent::None,
                    _ => false,
                };
                if forbidden {
                    ok = false;
                }
            }
            _ => {}
        }
    });
    ok
}

/// Clears `RecycleMeta::Template` and marks `p` non-recyclable if a pristine
/// static template root is mutated.
#[cold]
fn taint_template_root(d: &Dom, p: *mut NodeData) {
    // SAFETY: live `NodeData`; short borrows.
    unsafe {
        if (*p).recycle_flags & FLAG_HAS_META != 0 {
            let id = (*p).id;
            let is_tpl = matches!(
                d.recycle_meta.borrow().get(&id),
                Some(RecycleMeta::Template(_))
            );
            if is_tpl {
                d.recycle_meta.borrow_mut().remove(&id);
                (*p).recycle_flags &= !(FLAG_HAS_META | FLAG_TRACKS);
                (*p).recycle_flags |= FLAG_NO_RECYCLE;
                disarm_active_slot(d);
                maybe_shrink_recycle_meta(d);
            }
        }
    }
}

/// Builds a temporary primitive `JsValue` from a tracked [`PropScalar`] so
/// `disqualify_node` can replay skipped props onto the replacement node.
fn scalar_to_js(cx: *mut JsContext, scalar: &PropScalar) -> Option<(JsValue, bool)> {
    match scalar {
        PropScalar::None => None,
        PropScalar::Null => Some((qjs::JS_NULL, false)),
        PropScalar::Bool(b) => Some((if *b { qjs::JS_TRUE } else { qjs::JS_FALSE }, false)),
        PropScalar::Num(bits) => Some((qjs::JS_NewFloat64(f64::from_bits(*bits)), false)),
        PropScalar::Str(s) => {
            // SAFETY: allocates a new JS string owned by the caller.
            let v = unsafe { qjs::JS_NewStringLen(cx, s.as_ptr().cast(), s.len() as _) };
            Some((v, true))
        }
    }
}

/// Marks `p` permanently ineligible for recycling and disarms any active
/// render-slot pass. If `p` was adopted from the active `RecyclePool`, swaps
/// it to a fresh `NodeId` and replays props already written in this pass so
/// stateful/transitioning/focused properties never attach to a previous item's
/// native view.
fn disqualify_node(cx: *mut JsContext, p: *mut NodeData) -> Result<(), JsValue> {
    let d = dom(cx);
    disarm_active_slot(d);
    // SAFETY: caller guarantees live `NodeData`.
    let flags = unsafe { (*p).recycle_flags };
    if flags & FLAG_ADOPTED == 0 {
        unsafe {
            if flags & FLAG_HAS_META != 0 {
                d.recycle_meta.borrow_mut().remove(&(*p).id);
                maybe_shrink_recycle_meta(d);
            }
            (*p).recycle_flags =
                ((*p).recycle_flags & !(FLAG_TRACKS | FLAG_HAS_META)) | FLAG_NO_RECYCLE;
        }
        return Ok(());
    }
    // Adopted in the current pass: move `p` to a fresh native NodeId.
    let (old_id, tag, obj, has_child, parent_id) = unsafe {
        let parent_id = (!(*p).parent_ptr.is_null()).then(|| (*(*p).parent_ptr).id);
        (
            (*p).id,
            (*p).tag.unwrap_or(Tag::View),
            (*p).object,
            !(*p).first_child.is_null(),
            parent_id,
        )
    };
    let tracked = if flags & FLAG_HAS_META != 0 {
        let removed = match d.recycle_meta.borrow_mut().remove(&old_id) {
            Some(RecycleMeta::Element(v)) => v,
            _ => Vec::new(),
        };
        maybe_shrink_recycle_meta(d);
        removed
    } else {
        Vec::new()
    };
    unsafe {
        (*p).recycle_flags =
            ((*p).recycle_flags & !(FLAG_ADOPTED | FLAG_TRACKS | FLAG_HAS_META)) | FLAG_NO_RECYCLE;
    }
    let new_id = next_id(cx)?;
    if flags & FLAG_HAS_LAYERS != 0 {
        let mut layers = d.layers.borrow_mut();
        if let Some(entry) = layers.remove(&old_id) {
            layers.insert(new_id, entry);
        }
    }
    {
        let mut nodes = d.nodes.borrow_mut();
        nodes.remove((old_id >> 1) as usize);
        nodes.insert((new_id >> 1) as usize, p);
    }
    // SAFETY: `p` is live and now exclusively mapped at `new_id`.
    unsafe { (*p).id = new_id };
    let ops_start = {
        let mut pool = d.recycle_pool.borrow_mut();
        if let Some(pos) = pool.adopted.iter().position(|&id| id == old_id) {
            pool.adopted.swap_remove(pos);
        }
        pool.unused_ids.push(old_id);
        pool.core_children.insert(
            new_id,
            CoreParent {
                kids_start: 0,
                kids_end: 0,
                touched: has_child,
            },
        );
        if has_child {
            pool.touched_parents.push(new_id);
        }
        if let Some(pid) = parent_id
            && let Some(cp) = pool.core_children.get_mut(&pid)
            && !cp.touched
        {
            cp.touched = true;
            pool.touched_parents.push(pid);
        }
        pool.ops_start
    };
    d.push(cx, Op::Create { id: new_id, tag })?;
    // Replay scalar props that were skipped earlier in this pass so `new_id`
    // matches before cloning non-skipped ops emitted to `old_id`.
    for tp in tracked {
        if tp.written
            && tp.skipped
            && let Some((val, needs_free)) = scalar_to_js(cx, &tp.scalar)
        {
            let r = set_prop(cx, obj, p, &tp.name, val, UNDEFINED);
            if needs_free {
                // SAFETY: string allocated by `scalar_to_js`.
                unsafe { qjs::JS_FreeValue(cx, val) };
            }
            r?;
        }
    }
    let replay: Vec<Op> = {
        let ops = d.shared.ops.borrow();
        let start = ops_start.min(ops.len());
        ops[start..]
            .iter()
            .filter_map(|op| match op {
                Op::SetStyle {
                    id, style, patch, ..
                } if *id == old_id => Some(Op::SetStyle {
                    id: new_id,
                    style: style.clone(),
                    patch: patch.clone(),
                }),
                Op::SetProp { id, prop } if *id == old_id => Some(Op::SetProp {
                    id: new_id,
                    prop: prop.clone(),
                }),
                Op::Listen { id, event, enabled } if *id == old_id => Some(Op::Listen {
                    id: new_id,
                    event: *event,
                    enabled: *enabled,
                }),
                _ => None,
            })
            .collect()
    };
    for op in replay {
        d.push(cx, op)?;
    }
    Ok(())
}

/// Unlinks `hp`'s children into the persistent [`RecyclePool`] and drops
/// `hp`'s ownership while `harvesting` is enabled so `node_finalize` harvests
/// unreferenced plain nodes and leaves externally held JS elements intact.
fn begin_recycle_inner(cx: *mut JsContext, d: &Dom, hp: *mut NodeData, hp_id: NodeId) {
    let mut inline_direct = [(0 as NodeId, UNDEFINED); 8];
    let mut inline_len = 0usize;
    let mut spill_direct: Vec<(NodeId, JsValue)> = Vec::new();
    let ops_start = d.shared.ops.borrow().len();
    {
        let mut pool = d.recycle_pool.borrow_mut();
        pool.clear_for_reuse();
        pool.ops_start = ops_start;
        let kids_start = pool.old_kids_arena.len() as u32;
        // SAFETY: `hp` and its linked children are live `NodeData`.
        unsafe {
            while !(*hp).first_child.is_null() {
                let child = (*hp).first_child;
                let cid = (*child).id;
                let cobj = (*child).object;
                unlink_node(child);
                pool.old_kids_arena.push(cid);
                if inline_len < inline_direct.len() {
                    inline_direct[inline_len] = (cid, cobj);
                    inline_len += 1;
                } else {
                    spill_direct.push((cid, cobj));
                }
            }
        }
        let kids_end = pool.old_kids_arena.len() as u32;
        let touched = kids_end > kids_start;
        pool.core_children.insert(
            hp_id,
            CoreParent {
                kids_start,
                kids_end,
                touched,
            },
        );
        if touched {
            pool.touched_parents.push(hp_id);
        }
    }
    if d.dialogs.get() > 0 {
        for &(_, cobj) in &inline_direct[..inline_len] {
            keep_dismissals(cx, cobj);
        }
        for &(_, cobj) in &spill_direct {
            keep_dismissals(cx, cobj);
        }
    }
    d.harvesting.set(true);
    for &(cid, cobj) in inline_direct[..inline_len]
        .iter()
        .chain(spill_direct.iter())
    {
        {
            let mut pool = d.recycle_pool.borrow_mut();
            pool.core_parent.insert(cid, hp_id);
            pool.unlinked.push((cid, hp_id));
        }
        // SAFETY: parent ownership transferred above; if no other JS reference
        // exists, `node_finalize` harvests eligible plain nodes.
        unsafe { qjs::JS_FreeValue(cx, cobj) };
    }
    d.harvesting.set(false);
    d.slot_mode.set(SLOT_RECYCLING);
    d.slot_disarmed.set(false);
    d.slot_nodes.set(0);
}

#[cfg(test)]
pub(crate) fn begin_recycle(cx: *mut JsContext, holder: JsValue) -> Result<(), JsValue> {
    let d = dom(cx);
    let hp = node_ptr(cx, holder);
    if hp.is_null() {
        return Ok(());
    }
    // SAFETY: `hp` is live `NodeData`.
    let hp_id = unsafe { (*hp).id };
    if d.shared.has_layout_animation.get()
        || d.slot_mode.get() != SLOT_OFF
        || crate::touch::has_active_under(cx, hp_id)
    {
        clear_children(cx, holder)?;
        return Ok(());
    }
    begin_recycle_inner(cx, d, hp, hp_id);
    Ok(())
}

/// Resets any previously set props on recycled element `p` that were omitted
/// during the new render pass.
fn reset_unwritten_props(cx: *mut JsContext, p: *mut NodeData) -> Result<(), JsValue> {
    let d = dom(cx);
    // SAFETY: `p` is live (checked by caller via `d.by_id`).
    let (obj, id, flags) = unsafe { ((*p).object, (*p).id, (*p).recycle_flags) };
    if flags & FLAG_HAS_META == 0 {
        return Ok(());
    }
    let names: Vec<std::borrow::Cow<'static, str>> = {
        let meta = d.recycle_meta.borrow();
        let Some(RecycleMeta::Element(props)) = meta.get(&id) else {
            return Ok(());
        };
        if !props.iter().any(|prop| !prop.written) {
            return Ok(());
        }
        props
            .iter()
            .filter(|prop| !prop.written)
            .map(|prop| prop.name.clone())
            .collect()
    };
    for name in names {
        apply_prop(cx, obj, &name, UNDEFINED, UNDEFINED)?;
    }
    Ok(())
}

/// Releases all IDs left un-adopted in `pool` into `shared.releases` (emitted
/// after all ops in `Host::move_ops`).
fn release_pool_leftovers(d: &Dom, pool: &mut RecyclePool) {
    let mut releases = d.shared.releases.borrow_mut();
    releases.extend(pool.unused_ids.drain(..));
    releases.extend(pool.views.drain(..).map(|e| e.id));
    releases.extend(pool.text_elems.drain(..).map(|e| e.id));
    releases.extend(pool.texts.drain(..).map(|t| t.id));
    for tpl in pool.templates.drain(..) {
        for i in 0..tpl.template.len() {
            releases.push(tpl.root_id + 2 * i as NodeId);
        }
    }
}

/// Returns a warmed [`RecyclePool`] back to `d.recycle_pool` for reuse.
fn return_pool(d: &Dom, mut pool: RecyclePool) {
    pool.clear_for_reuse();
    let mut slot = d.recycle_pool.borrow_mut();
    if slot.core_children.capacity() == 0 {
        *slot = pool;
    }
}

/// Finishes a component render-slot recycling pass: resets omitted props on
/// adopted elements, removes unused old nodes, reconciles changed child orders,
/// releases un-adopted node IDs, and returns `(next_slot_state, result)`.
pub(crate) fn end_recycle_slot(cx: *mut JsContext, holder: JsValue) -> (i32, Result<(), JsValue>) {
    let d = dom(cx);
    d.slot_mode.set(SLOT_OFF);
    d.harvesting.set(false);
    let disarmed = d.slot_disarmed.replace(false);
    d.slot_nodes.set(0);
    let mut pool = std::mem::take(&mut *d.recycle_pool.borrow_mut());
    if pool.core_children.is_empty() {
        return_pool(d, pool);
        return (SLOT_STATE_UNTESTED, Ok(()));
    }
    let harvested = pool.harvested;
    // Told once the pass is complete: its handler may read the slot again.
    let mut terminated = None;
    let result = (|| -> Result<(), JsValue> {
        for &id in &pool.adopted {
            let p = d.by_id(id);
            if p.is_null() {
                continue;
            }
            // SAFETY: live `NodeData`.
            unsafe { (*p).recycle_flags &= !FLAG_ADOPTED };
            reset_unwritten_props(cx, p)?;
        }
        for &(child_id, old_parent_id) in &pool.unlinked {
            if !pool.core_parent.contains_key(&child_id) {
                continue;
            }
            let cp = d.by_id(child_id);
            let js_parent_id = if cp.is_null() {
                None
            } else {
                // SAFETY: live node data.
                let pp = unsafe { (*cp).parent_ptr };
                (!pp.is_null()).then(|| unsafe { (*pp).id })
            };
            if js_parent_id == Some(old_parent_id) {
                continue;
            }
            let pushed = d.push(
                cx,
                Op::Remove {
                    parent: old_parent_id,
                    child: child_id,
                },
            );
            if js_parent_id.is_none() && crate::touch::following(cx) {
                let released =
                    crate::touch::on_removed(cx, child_id, pushed.is_ok(), &mut terminated);
                pushed.and(released)?;
            } else {
                pushed?;
            }
        }
        for i in 0..pool.touched_parents.len() {
            let parent_id = pool.touched_parents[i];
            let pp = d.by_id(parent_id);
            if pp.is_null() {
                continue;
            }
            pool.scratch_new_kids.clear();
            // SAFETY: live node data in the mirror.
            unsafe {
                let mut cur = (*pp).first_child;
                while !cur.is_null() {
                    pool.scratch_new_kids.push((*cur).id);
                    cur = (*cur).next_sibling;
                }
            }
            pool.scratch_cur.clear();
            if let Some(cp_meta) = pool.core_children.get(&parent_id) {
                let slice =
                    &pool.old_kids_arena[cp_meta.kids_start as usize..cp_meta.kids_end as usize];
                for &cid in slice {
                    let cp = d.by_id(cid);
                    // SAFETY: live node data.
                    if !cp.is_null() && unsafe { (*cp).parent_ptr == pp } {
                        pool.scratch_cur.push(cid);
                    }
                }
            }
            if pool.scratch_cur == pool.scratch_new_kids {
                continue;
            }
            let mut cur_end = pool.scratch_cur.len();
            let mut anchor: Option<NodeId> = None;
            for k in (0..pool.scratch_new_kids.len()).rev() {
                let want = pool.scratch_new_kids[k];
                if cur_end > 0 && pool.scratch_cur[cur_end - 1] == want {
                    cur_end -= 1;
                    anchor = Some(want);
                    continue;
                }
                d.push(
                    cx,
                    Op::Insert {
                        parent: parent_id,
                        child: want,
                        before: anchor,
                    },
                )?;
                if let Some(pos) = pool.scratch_cur[..cur_end].iter().position(|&x| x == want) {
                    pool.scratch_cur.remove(pos);
                    cur_end -= 1;
                }
                pool.scratch_cur.insert(cur_end, want);
                anchor = Some(want);
            }
        }
        Ok(())
    })();
    release_pool_leftovers(d, &mut pool);
    return_pool(d, pool);
    let hp = node_ptr(cx, holder);
    let next_state = if hp.is_null() {
        SLOT_STATE_DISABLED
    } else if result.is_ok() && !disarmed && harvested > 0 {
        match check_slot_subtree_ptr(hp) {
            SlotCheck::Plain(_) => SLOT_STATE_RECYCLING,
            SlotCheck::Empty => SLOT_STATE_UNTESTED,
            SlotCheck::Reject => {
                // SAFETY: `hp` is live `NodeData`.
                unsafe { purge_node_subtree_meta(d, hp) };
                SLOT_STATE_DISABLED
            }
        }
    } else {
        // SAFETY: `hp` is live `NodeData`.
        unsafe { purge_node_subtree_meta(d, hp) };
        if !hp.is_null() && unsafe { (*hp).first_child.is_null() } {
            SLOT_STATE_UNTESTED
        } else {
            SLOT_STATE_DISABLED
        }
    };
    let res = crate::touch::terminate(cx, terminated, result);
    (
        if res.is_ok() {
            next_state
        } else {
            SLOT_STATE_DISABLED
        },
        res,
    )
}

#[cfg(test)]
pub(crate) fn end_recycle(cx: *mut JsContext, holder: JsValue) -> Result<(), JsValue> {
    end_recycle_slot(cx, holder).1
}

/// Cleans up an active render-slot recycling pass after the render function
/// threw, returning any detached responder for [`finish_detached_children`]
/// once the caller restores its pending exception.
pub(crate) fn abort_recycle_deferred(cx: *mut JsContext) -> Option<Box<crate::touch::Terminated>> {
    let d = dom(cx);
    d.slot_mode.set(SLOT_OFF);
    d.harvesting.set(false);
    d.slot_disarmed.set(false);
    d.slot_nodes.set(0);
    let mut pool = std::mem::take(&mut *d.recycle_pool.borrow_mut());
    if pool.core_children.is_empty() {
        return_pool(d, pool);
        return None;
    }
    for &parent_id in &pool.touched_parents {
        let pp = d.by_id(parent_id);
        if pp.is_null() {
            continue;
        }
        // SAFETY: live node data; purge meta and unlink each child before
        // freeing its parent-owned reference (harvesting is off).
        unsafe { purge_node_subtree_meta(d, pp) };
        let mut kids = Vec::new();
        let mut extra_removes = Vec::new();
        unsafe {
            while !(*pp).first_child.is_null() {
                let child = (*pp).first_child;
                let cid = (*child).id;
                let obj = (*child).object;
                if !pool.core_parent.contains_key(&cid) {
                    extra_removes.push(cid);
                }
                unlink_node(child);
                kids.push(obj);
            }
        }
        for cid in extra_removes {
            let _ = d.push(
                cx,
                Op::Remove {
                    parent: parent_id,
                    child: cid,
                },
            );
        }
        free_values(cx, kids);
    }
    let mut terminated = None;
    for &(child_id, old_parent_id) in &pool.unlinked {
        if !pool.core_parent.contains_key(&child_id) {
            continue;
        }
        let pushed = d.push(
            cx,
            Op::Remove {
                parent: old_parent_id,
                child: child_id,
            },
        );
        if crate::touch::following(cx) {
            let _ = crate::touch::on_removed(cx, child_id, pushed.is_ok(), &mut terminated);
        }
        if pushed.is_err() {
            break;
        }
    }
    // SAFETY: drop any secondary op-limit exception so caller restores primary exc.
    unsafe {
        if qjs::JS_HasException(cx) {
            let dropped = qjs::JS_GetException(cx);
            qjs::JS_FreeValue(cx, dropped);
        }
    }
    release_pool_leftovers(d, &mut pool);
    return_pool(d, pool);
    terminated
}

#[cfg(test)]
pub(crate) fn abort_recycle(cx: *mut JsContext) -> Result<(), JsValue> {
    let terminated = abort_recycle_deferred(cx);
    crate::touch::terminate(cx, terminated, Ok(()))
}

#[cold]
fn adopt_element_cold(cx: *mut JsContext, d: &Dom, tag: Tag) -> Result<JsValue, JsValue> {
    if !matches!(tag, Tag::View | Tag::Text) {
        disarm_active_slot(d);
        return create_element(cx, tag);
    }
    if !bump_slot_nodes(d, 1) {
        return create_element(cx, tag);
    }
    let adopted = {
        let mut pool = d.recycle_pool.borrow_mut();
        let elem = match tag {
            Tag::View => pool.views.pop_front(),
            Tag::Text => pool.text_elems.pop_front(),
            _ => None,
        };
        elem.map(|mut elem| {
            for prop in &mut elem.tracked {
                prop.written = false;
                prop.skipped = false;
            }
            pool.adopted.push(elem.id);
            elem
        })
    };
    if let Some(elem) = adopted {
        let has_meta = !elem.tracked.is_empty();
        let flags = FLAG_TRACKS | FLAG_ADOPTED | if has_meta { FLAG_HAS_META } else { 0 };
        let obj = new_node_plain_with_flags(cx, d, elem.id, false, Some(tag), flags);
        // SAFETY: inline tag check.
        if unsafe { qjs::JS_IsException(obj) } {
            d.shared.releases.borrow_mut().push(elem.id);
            return Err(obj);
        }
        if has_meta {
            d.recycle_meta
                .borrow_mut()
                .insert(elem.id, RecycleMeta::Element(elem.tracked));
        }
        return Ok(obj);
    }
    // Budget was already accounted for above; allocate fresh tracked element.
    let id = next_id(cx)?;
    d.push(cx, Op::Create { id, tag })?;
    let obj = new_node_plain_with_flags(cx, d, id, false, Some(tag), FLAG_TRACKS);
    if !unsafe { qjs::JS_IsException(obj) } {
        d.recycle_pool.borrow_mut().core_children.insert(
            id,
            CoreParent {
                kids_start: 0,
                kids_end: 0,
                touched: false,
            },
        );
    }
    Ok(obj)
}

/// Adopts a matching plain host element (`View` or `Text`) from the active
/// [`RecyclePool`], or creates a new one when none is available.
#[inline]
fn adopt_or_create_element(cx: *mut JsContext, tag: Tag) -> Result<JsValue, JsValue> {
    let d = dom(cx);
    if d.slot_mode.get() == SLOT_RECYCLING {
        return adopt_element_cold(cx, d, tag);
    }
    create_element(cx, tag)
}

/// Pure scalar snapshot of `v` (borrowed) without running user JS or retaining
/// any QuickJS value.
fn prop_scalar(cx: *mut JsContext, v: JsValue) -> PropScalar {
    // SAFETY: tag checks and primitive reads run no JS.
    unsafe {
        if qjs::JS_IsNull(v) {
            return PropScalar::Null;
        }
        if qjs::JS_IsBool(v) {
            return PropScalar::Bool(qjs::JS_VALUE_GET_BOOL(v));
        }
        if qjs::JS_IsNumber(v) {
            let mut n = 0.0f64;
            qjs::JS_ToFloat64(cx, &mut n, v);
            return PropScalar::Num(n.to_bits());
        }
        if qjs::JS_IsString(v) {
            let mut len = 0usize;
            let p = qjs::JS_ToCStringLen(cx, &mut len, v);
            if p.is_null() {
                return PropScalar::None;
            }
            let scalar = if len <= MAX_TRACKED_STR {
                let bytes = std::slice::from_raw_parts(p.cast::<u8>(), len);
                match std::str::from_utf8(bytes) {
                    Ok(s) if !s.starts_with("blob:") => PropScalar::Str(s.into()),
                    _ => PropScalar::None,
                }
            } else {
                PropScalar::None
            };
            qjs::JS_FreeCString(cx, p);
            return scalar;
        }
        PropScalar::None
    }
}

/// The tag of element `v`, if it is one.
pub(crate) fn node_tag(cx: *mut JsContext, v: JsValue) -> Option<Tag> {
    let p = node_ptr(cx, v);
    // SAFETY: live node data.
    if p.is_null() {
        None
    } else {
        unsafe { (*p).tag }
    }
}

struct PageAnimation {
    /// Identity only. The page's native pop callback keeps the entry alive.
    entry: usize,
    /// Weak handle to the memo owned by this page.
    memo: (u32, u32),
}

pub(crate) fn bind_page_animation(cx: *mut JsContext, node: JsValue, read: JsValue) {
    use nsh_core::reactive::{Equals, memo};
    let id = node_id(cx, node).expect("a screen");
    let slot = memo(
        reactive::Js::new(cx),
        read,
        UNDEFINED,
        Equals::Default,
        false,
    );
    // SAFETY: a short borrow of the graph.
    let generation = unsafe { reactive::graph(cx) }.generation(slot);
    dom(cx).page_animations.borrow_mut().insert(
        id,
        PageAnimation {
            entry: 0,
            memo: (slot, generation),
        },
    );
}

/// Bring only this entry's animation up to date. A stack state can be
/// shown more than once. A getter can run JS, so hold no borrow over it.
pub(crate) fn update_pop_animation(cx: *mut JsContext, entry: JsValue) {
    let (first, others) = {
        let bindings = dom(cx).page_animations.borrow();
        let mut memos = bindings
            .values()
            .filter(|a| a.entry == ptr_of(entry))
            .map(|a| a.memo);
        (memos.next(), memos.collect::<Vec<_>>())
    };
    for memo in first.into_iter().chain(others) {
        let slot = reactive::live_owner(cx, memo);
        if slot != reactive::NONE_OWNER {
            let value = reactive::untracked_with(cx, || {
                nsh_core::reactive::read(reactive::Js::new(cx), slot)
            });
            // SAFETY: the memo returned a dup.
            unsafe { qjs::JS_FreeValue(cx, value) };
        }
    }
}

/// Sets screen `v`'s callback for a native pop to `f` (borrowed).
pub(crate) fn set_popped(cx: *mut JsContext, v: JsValue, f: JsValue, entry: JsValue) {
    let p = node_ptr(cx, v);
    if p.is_null() {
        return;
    }
    // SAFETY: live node data; the node owns a dup; the old one is freed.
    unsafe {
        if let Some(a) = dom(cx).page_animations.borrow_mut().get_mut(&(*p).id) {
            a.entry = ptr_of(entry);
        }
        let old = std::mem::replace(&mut (*p).popped, qjs::JS_DupValue(cx, f));
        qjs::JS_FreeValue(cx, old);
    }
}

/// Take the native pop callback so its route removal won't retain callbacks again.
pub(crate) fn popped(cx: *mut JsContext, v: JsValue) -> JsValue {
    let p = node_ptr(cx, v);
    if p.is_null() {
        return UNDEFINED;
    }
    // SAFETY: transfer the live node's owned callback to the caller.
    unsafe { std::mem::replace(&mut (*p).popped, UNDEFINED) }
}

/// [`spread`] of `props` onto `node` without the keys `skip`.
pub(crate) fn spread_except(
    cx: *mut JsContext,
    node: JsValue,
    props: JsValue,
    skip: &[&str],
) -> Result<(), JsValue> {
    let func = if skip.is_empty() {
        let mut data = [node, props];
        // SAFETY: the function keeps dups of `data`.
        unsafe { qjs::JS_NewCFunctionData(cx, Some(spread_run), 1, 0, 2, data.as_mut_ptr()) }
    } else {
        let skip = skip_set(cx, skip)?;
        let mut data = [node, props, skip];
        // SAFETY: the function keeps dups of `data`; ours is freed.
        unsafe {
            let func = qjs::JS_NewCFunctionData(cx, Some(spread_run), 1, 1, 3, data.as_mut_ptr());
            qjs::JS_FreeValue(cx, skip);
            func
        }
    };
    let r = reactive::render_effect(cx, func);
    unsafe { qjs::JS_FreeValue(cx, r) };
    let r = reactive::finish_value(cx, UNDEFINED);
    if unsafe { qjs::JS_IsException(r) } {
        Err(r)
    } else {
        Ok(())
    }
}

/// The keys `keys` as the own properties of a new object with no
/// prototype (owned): a spread run looks each key it lists up there by
/// its atom, making no name and finding nothing inherited.
fn skip_set(cx: *mut JsContext, keys: &[&str]) -> Result<JsValue, JsValue> {
    // SAFETY: a new object and keys defined on it; every value made is
    // freed or taken.
    unsafe {
        let set = qjs::JS_NewObjectProto(cx, qjs::JS_NULL);
        if qjs::JS_IsException(set) {
            return Err(set);
        }
        for key in keys {
            // Through a string, decoded as UTF-8: `JS_NewAtomLen` can match
            // UTF-8 bytes to a Latin-1 atom of the same bytes.
            let name = new_string(cx, key);
            let atom = qjs::JS_ValueToAtom(cx, name);
            qjs::JS_FreeValue(cx, name);
            if atom == qjs::JS_ATOM_NULL {
                qjs::JS_FreeValue(cx, set);
                return Err(qjs::JS_EXCEPTION);
            }
            let defined = qjs::JS_DefinePropertyValue(
                cx,
                set,
                atom,
                qjs::JS_TRUE,
                qjs::JS_PROP_C_W_E as c_int,
            );
            qjs::JS_FreeAtom(cx, atom);
            if defined < 0 {
                qjs::JS_FreeValue(cx, set);
                return Err(qjs::JS_EXCEPTION);
            }
        }
        Ok(set)
    }
}

/// Sets prop `name` of `node` (borrowed values) to `value`.
pub(crate) fn set_prop_value(
    cx: *mut JsContext,
    node: JsValue,
    name: &str,
    value: JsValue,
) -> Result<(), JsValue> {
    apply_prop(cx, node, name, value, UNDEFINED)
}

/// Sets prop `name` of `node` from `prev` to `value` (borrowed values).
pub(crate) fn set_prop_with_prev(
    cx: *mut JsContext,
    node: JsValue,
    name: &str,
    value: JsValue,
    prev: JsValue,
) -> Result<(), JsValue> {
    apply_prop(cx, node, name, value, prev)
}

/// Sets node `id`'s handler of `event` to `f` (borrowed; not a function:
/// none).
pub(crate) fn set_handler(
    cx: *mut JsContext,
    id: NodeId,
    event: EventKind,
    f: JsValue,
) -> Result<(), JsValue> {
    let p = dom(cx).by_id(id);
    if p.is_null() {
        return Ok(());
    }
    set_event(cx, p, event, f)
}

/// Inserts `value` into `parent` before `marker` (as `insert`).
pub(crate) fn insert_value_at(
    cx: *mut JsContext,
    parent: JsValue,
    value: JsValue,
    marker: Option<JsValue>,
) -> Result<(), JsValue> {
    insert_value(cx, parent, value, marker)
}

/// Removes node `child` from `parent`.
pub(crate) fn remove_node(
    cx: *mut JsContext,
    parent: JsValue,
    child: JsValue,
) -> Result<(), JsValue> {
    remove_child(cx, parent, child)
}

/// Moves node `child` into `parent` before `before`.
pub(crate) fn insert_node(
    cx: *mut JsContext,
    parent: JsValue,
    child: JsValue,
    before: Option<JsValue>,
) -> Result<(), JsValue> {
    insert_before(cx, parent, child, before)
}

/// How many removed dialogs' `onDismiss` handlers wait for their dismissal
/// at most (a dialog removed before it was presented never gets one).
const MAX_DISMISSED: usize = 16;

fn next_id(cx: *mut JsContext) -> Result<NodeId, JsValue> {
    dom(cx).next_id(cx)
}

/// Sets the next JS node id (tests: reaching the end of the ids).
#[cfg(test)]
pub(crate) fn set_next_id(cx: *mut JsContext, id: NodeId) {
    dom(cx).next_id.set(id);
}

/// Sets `flags` on every descendant of `root` (excluding `root`). Used instead
/// of toggling `Dom` booleans across `JS_FreeValueRT`, because QuickJS defers
/// nested GC finalizers via `gc_zero_ref_count_list` until after the outer
/// finalizer returns.
unsafe fn mark_descendants(root: *mut NodeData, flags: u8, id_range: Option<(NodeId, NodeId)>) {
    let mut stack = Vec::new();
    // SAFETY: caller guarantees `root` and its intrusive child links are live.
    unsafe {
        let mut child = (*root).first_child;
        while !child.is_null() {
            stack.push(child);
            child = (*child).next_sibling;
        }
        while let Some(node) = stack.pop() {
            let cid = (*node).id;
            let in_range = id_range.is_none_or(|(start, end)| {
                cid > start && cid < end && (cid - start).is_multiple_of(2)
            });
            if in_range {
                (*node).recycle_flags |= flags;
            }
            let mut next = (*node).first_child;
            while !next.is_null() {
                stack.push(next);
                next = (*next).next_sibling;
            }
        }
    }
}

/// Moves a node that a render slot's pass freed into the `RecyclePool`:
/// whether it did. Apart from [`node_finalize`], which runs for every view
/// that goes and would set up the frame of all this each time.
///
/// # Safety
///
/// `p` is the live data of the node being finalized; it is freed when the
/// answer is `true`.
#[cold]
#[inline(never)]
unsafe fn harvest_node(rt: *mut qjs::JSRuntime, d: &Dom, p: *mut NodeData) -> bool {
    // SAFETY: `p` is live and unfinalized.
    let (id, flags, text, tag, places, context_menu, content, plain_vecs) = unsafe {
        (
            (*p).id,
            (*p).recycle_flags,
            (*p).text,
            (*p).tag,
            (*p).places,
            (*p).context_menu,
            (*p).content,
            (*p).handlers.is_empty()
                && (*p).touch.is_empty()
                && (*p).platform_keys.is_empty()
                && (*p).retained.is_empty()
                && (*p).functions == 0,
        )
    };
    // Case 1: intact recyclable static template root.
    if flags & (FLAG_NO_RECYCLE | FLAG_HAS_META) == FLAG_HAS_META && plain_vecs {
        let tpl = {
            let mut meta = d.recycle_meta.borrow_mut();
            match meta.get(&id) {
                Some(RecycleMeta::Template(_)) => match meta.remove(&id) {
                    Some(RecycleMeta::Template(t)) => Some(t),
                    _ => None,
                },
                _ => None,
            }
        };
        if let Some(template) = tpl {
            // SAFETY: live linked subtree; mark descendants before
            // freeing because QuickJS defers nested finalizers until
            // after this finalizer returns.
            let tpl_end = id + 2 * template.len() as NodeId;
            unsafe {
                if !(*p).parent_ptr.is_null() {
                    unlink_node(p);
                }
                mark_descendants(
                    p,
                    FLAG_NO_RECYCLE | FLAG_SUPPRESS_RELEASE,
                    Some((id, tpl_end)),
                );
                while !(*p).first_child.is_null() {
                    let child = (*p).first_child;
                    let child_obj = (*child).object;
                    unlink_node(child);
                    qjs::JS_FreeValueRT(rt, child_obj);
                }
            }
            let data = unsafe { Box::from_raw(p) };
            {
                let mut nodes = d.nodes.borrow_mut();
                let index = (data.id >> 1) as usize;
                if nodes.get(index) == Some(&p) {
                    nodes.remove(index);
                }
            }
            {
                let mut pool = d.recycle_pool.borrow_mut();
                pool.harvested += 1;
                pool.templates.push_back(RecycledTemplate {
                    root_id: data.id,
                    template,
                });
            }
            unsafe { qjs::JS_FreeValueRT(rt, data.popped) };
            return true;
        }
    }
    // Case 2: recyclable raw text node.
    if text && flags & (FLAG_TRACKS | FLAG_NO_RECYCLE) == FLAG_TRACKS {
        let last_text = if flags & FLAG_HAS_META != 0 {
            match d.recycle_meta.borrow_mut().remove(&id) {
                Some(RecycleMeta::Text(t)) => Some(t),
                _ => None,
            }
        } else {
            None
        };
        unsafe {
            if !(*p).parent_ptr.is_null() {
                unlink_node(p);
            }
        }
        let data = unsafe { Box::from_raw(p) };
        {
            let mut nodes = d.nodes.borrow_mut();
            let index = (data.id >> 1) as usize;
            if nodes.get(index) == Some(&p) {
                nodes.remove(index);
            }
        }
        {
            let mut pool = d.recycle_pool.borrow_mut();
            pool.harvested += 1;
            pool.texts.push_back(RecycledText {
                id: data.id,
                last_text,
            });
        }
        unsafe { qjs::JS_FreeValueRT(rt, data.popped) };
        return true;
    }
    // Case 3: recyclable plain stateless `View` or `Text` element.
    if !text
        && flags & (FLAG_TRACKS | FLAG_NO_RECYCLE) == FLAG_TRACKS
        && !places
        && !context_menu
        && content == DETACHED
        && plain_vecs
        && matches!(tag, Some(Tag::View | Tag::Text))
    {
        let tag = tag.expect("checked above");
        if flags & FLAG_HAS_LAYERS != 0
            && let Some(layers) = d.layers.borrow_mut().remove(&id)
        {
            layers.free_all_rt(rt);
        }
        let tracked = if flags & FLAG_HAS_META != 0 {
            match d.recycle_meta.borrow_mut().remove(&id) {
                Some(RecycleMeta::Element(v)) => v,
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let mut inline_objs = [UNDEFINED; 8];
        let mut inline_len = 0usize;
        let mut spill_objs: Vec<JsValue> = Vec::new();
        let data = {
            let mut pool = d.recycle_pool.borrow_mut();
            let kids_start = pool.old_kids_arena.len() as u32;
            unsafe {
                if !(*p).parent_ptr.is_null() {
                    unlink_node(p);
                }
                while !(*p).first_child.is_null() {
                    let child = (*p).first_child;
                    let cid = (*child).id;
                    let cobj = (*child).object;
                    unlink_node(child);
                    pool.old_kids_arena.push(cid);
                    pool.core_parent.insert(cid, id);
                    pool.unlinked.push((cid, id));
                    if inline_len < inline_objs.len() {
                        inline_objs[inline_len] = cobj;
                        inline_len += 1;
                    } else {
                        spill_objs.push(cobj);
                    }
                }
            }
            let kids_end = pool.old_kids_arena.len() as u32;
            let data = unsafe { Box::from_raw(p) };
            let touched = kids_end > kids_start;
            pool.core_children.insert(
                data.id,
                CoreParent {
                    kids_start,
                    kids_end,
                    touched,
                },
            );
            if touched {
                pool.touched_parents.push(data.id);
            }
            pool.harvested += 1;
            match tag {
                Tag::View => pool.views.push_back(RecycledElement {
                    id: data.id,
                    tracked,
                }),
                Tag::Text => pool.text_elems.push_back(RecycledElement {
                    id: data.id,
                    tracked,
                }),
                _ => unreachable!(),
            }
            data
        };
        {
            let mut nodes = d.nodes.borrow_mut();
            let index = (data.id >> 1) as usize;
            if nodes.get(index) == Some(&p) {
                nodes.remove(index);
            }
        }
        unsafe { qjs::JS_FreeValueRT(rt, data.popped) };
        // QuickJS's `gc_zero_ref_count_list` prepends nested finalizers
        // at the list head (LIFO); freeing children in reverse sibling
        // order makes QuickJS finalize them in exact pre-order.
        for &cobj in spill_objs
            .iter()
            .rev()
            .chain(inline_objs[..inline_len].iter().rev())
        {
            // SAFETY: child ownership transferred from `p`; recursively
            // harvests unreferenced plain children, leaves cached ones intact.
            unsafe { qjs::JS_FreeValueRT(rt, cobj) };
        }
        return true;
    }
    // Case 4: non-recyclable node — mark descendants ineligible for
    // harvesting (QuickJS defers nested finalizers) and fall through
    // to the normal finalizer so views and Rust-kept functions clean
    // up on one shared path.
    // SAFETY: `p` and its intrusive child links are live.
    unsafe { mark_descendants(p, FLAG_NO_RECYCLE, None) };
    false
}

unsafe extern "C" fn node_finalize(rt: *mut qjs::JSRuntime, obj: JsValue) {
    // SAFETY: the opaque of a node object is its boxed data.
    let p = unsafe { qjs::JS_GetOpaque(obj, qjs::JS_GetClassID(obj)) } as *mut NodeData;
    if p.is_null() {
        return;
    }
    let state = crate::state::of_runtime(rt);
    // During `begin_recycle`, unreferenced stateless nodes are harvested into
    // `RecyclePool` instead of being released; externally referenced nodes
    // never reach `node_finalize` and stay completely intact.
    if let Some(state) = state {
        // SAFETY: a projection of the live state's renderer; `p` is live and
        // unfinalized.
        let d = unsafe { &(*state).dom };
        if d.harvesting.get() && unsafe { harvest_node(rt, d, p) } {
            return;
        }
    }
    // Unlink from any live parent (possible during QuickJS cycle collection
    // when a child is finalized before its parent) and detach all remaining
    // children before freeing `p`, keeping the child list valid across each
    // `JS_FreeValueRT`.
    // SAFETY: every non-null link in the intrusive tree points to a live,
    // unfinalized `NodeData` because each node unlinks itself and detaches its
    // children before its own `Box<NodeData>` is dropped.
    unsafe {
        if !(*p).parent_ptr.is_null() {
            unlink_node(p);
        }
        while !(*p).first_child.is_null() {
            let child = (*p).first_child;
            let child_obj = (*child).object;
            unlink_node(child);
            qjs::JS_FreeValueRT(rt, child_obj);
        }
    }
    let data = unsafe { Box::from_raw(p) };
    let mut functions = None;
    if let Some(state) = state {
        // Before anything else is freed: a callback going with it would
        // look for the head of its view's functions. With no state, the
        // context frees them.
        if data.functions != 0 {
            // SAFETY: a projection of the live state's field.
            functions = Some(unsafe { &(*state).classes }.take_functions(data.functions));
        }
        // SAFETY: a projection of the live state's renderer.
        let d = unsafe { &(*state).dom };
        let index = (data.id >> 1) as usize;
        let mut nodes = d.nodes.borrow_mut();
        if nodes.get(index) == Some(&p) {
            nodes.remove(index);
        }
        drop(nodes);
        if data.recycle_flags & FLAG_HAS_META != 0 {
            forget_recycle_meta(d, data.id);
        }
        if data.recycle_flags & FLAG_HAS_LAYERS != 0
            && let Some(layers) = d.layers.borrow_mut().remove(&data.id)
        {
            layers.free_all_rt(rt);
        }
        if data.id != ROOT
            && !d.suppress_releases.get()
            && data.recycle_flags & FLAG_SUPPRESS_RELEASE == 0
        {
            // Not the op queue: a finalizer may run while it is borrowed.
            d.shared.releases.borrow_mut().push(data.id);
        }
        // Header bar handlers live as long as the page, a
        // context menu's as long as its view.
        if data.tag == Some(Tag::Screen) || data.context_menu {
            crate::desktop::clear_header_rt(rt, data.id);
        }
        if data.tag == Some(Tag::Modal) {
            d.dialogs.set(d.dialogs.get().saturating_sub(1));
        }
        if data.tag == Some(Tag::Input) {
            d.texts.borrow_mut().remove(&data.id);
        }
    }
    for v in data
        .handlers
        .into_iter()
        .map(|(_, v)| v)
        .chain(data.touch.into_iter().map(|(_, v)| v))
        .chain(data.retained.into_iter().map(|(_, v)| v))
    {
        unsafe { qjs::JS_FreeValueRT(rt, v) };
    }
    if let Some((first, rest)) = functions {
        // SAFETY: the references the functions' table owned.
        unsafe { qjs::JS_FreeValueRT(rt, first) };
        for v in rest {
            unsafe { qjs::JS_FreeValueRT(rt, v) };
        }
    }
    unsafe { qjs::JS_FreeValueRT(rt, data.popped) };
}

unsafe extern "C" fn node_mark(rt: *mut qjs::JSRuntime, obj: JsValue, mark: qjs::JS_MarkFunc) {
    // SAFETY: as in the finalizer; marking reads only.
    let p = unsafe { qjs::JS_GetOpaque(obj, qjs::JS_GetClassID(obj)) } as *const NodeData;
    if p.is_null() {
        return;
    }
    let data = unsafe { &*p };
    let mut cur = data.first_child;
    while !cur.is_null() {
        // SAFETY: every linked child is live during GC marking.
        unsafe {
            qjs::JS_MarkValue(rt, (*cur).object, mark);
            cur = (*cur).next_sibling;
        }
    }
    if data.tag == Some(Tag::Screen) || data.context_menu {
        crate::desktop::mark_header_rt(rt, data.id, mark);
    }
    for &(_, v) in &data.handlers {
        unsafe { qjs::JS_MarkValue(rt, v, mark) };
    }
    for v in data
        .touch
        .iter()
        .map(|&(_, v)| v)
        .chain(data.retained.iter().map(|&(_, v)| v))
    {
        unsafe { qjs::JS_MarkValue(rt, v, mark) };
    }
    if data.functions != 0 {
        crate::classes::mark_functions_rt(rt, data.functions, mark);
    }
    if data.recycle_flags & FLAG_HAS_LAYERS != 0
        && let Some(state) = crate::state::of_runtime(rt)
    {
        // SAFETY: live state's renderer during GC marking.
        let d = unsafe { &(*state).dom };
        if let Some(layers) = d.layers.borrow().get(&data.id) {
            layers.mark(rt, mark);
        }
    }
    unsafe { qjs::JS_MarkValue(rt, data.popped, mark) };
}

// --- The tree mirror ----------------------------------------------------------

/// Detaches `child` from its current parent's intrusive child list in O(1);
/// returns `true` when `child` was attached (its old parent owned a refcount).
///
/// # Safety
/// `child` and every non-null neighbor/parent pointer in its link chain must
/// point to live `NodeData` with no overlapping Rust references.
unsafe fn unlink_node(child: *mut NodeData) -> bool {
    // SAFETY: caller upholds live pointers with exclusive mutation of links.
    unsafe {
        let p = (*child).parent_ptr;
        if p.is_null() {
            return false;
        }
        let prev = (*child).prev_sibling;
        let next = (*child).next_sibling;
        if prev.is_null() {
            (*p).first_child = next;
        } else {
            (*prev).next_sibling = next;
        }
        if next.is_null() {
            (*p).last_child = prev;
        } else {
            (*next).prev_sibling = prev;
        }
        (*child).parent_ptr = ptr::null_mut();
        (*child).prev_sibling = ptr::null_mut();
        (*child).next_sibling = ptr::null_mut();
        true
    }
}

/// Inserts detached `child` into `parent` before `before` (`None`: at the end)
/// in O(1).
///
/// # Safety
/// `parent`, `child` (currently detached, `parent != child`), and any `before`
/// (currently attached to `parent`, `before != child`) must be live `NodeData`.
unsafe fn link_before(parent: *mut NodeData, child: *mut NodeData, before: Option<*mut NodeData>) {
    // SAFETY: caller upholds live, distinct pointers and parent membership.
    unsafe {
        (*child).parent_ptr = parent;
        match before {
            Some(b) => {
                let prev = (*b).prev_sibling;
                (*child).prev_sibling = prev;
                (*child).next_sibling = b;
                (*b).prev_sibling = child;
                if prev.is_null() {
                    (*parent).first_child = child;
                } else {
                    (*prev).next_sibling = child;
                }
            }
            None => {
                let prev = (*parent).last_child;
                (*child).prev_sibling = prev;
                (*child).next_sibling = ptr::null_mut();
                (*parent).last_child = child;
                if prev.is_null() {
                    (*parent).first_child = child;
                } else {
                    (*prev).next_sibling = child;
                }
            }
        }
    }
}

/// Snapshots `parent`'s children as owned `JsValue`s, in order.
fn dup_children(cx: *mut JsContext, parent: *mut NodeData) -> Vec<JsValue> {
    let mut out = Vec::new();
    if parent.is_null() {
        return out;
    }
    // SAFETY: live node data; `JS_DupValue` runs no JS or finalizers.
    unsafe {
        let mut cur = (*parent).first_child;
        while !cur.is_null() {
            out.push(qjs::JS_DupValue(cx, (*cur).object));
            cur = (*cur).next_sibling;
        }
    }
    out
}

/// The node after `child` in its parent (`None`: the last one, or not a
/// child), in O(1).
fn next_sibling(cx: *mut JsContext, child: JsValue) -> Option<JsValue> {
    let c = node_ptr(cx, child);
    if c.is_null() {
        return None;
    }
    // SAFETY: live node data; a non-null `next_sibling` points to a live node.
    let next = unsafe { (*c).next_sibling };
    (!next.is_null()).then(|| unsafe { (*next).object })
}

/// Whether `node` is `of` or one of its ancestors.
fn is_ancestor(cx: *mut JsContext, node: NodeId, of: NodeId) -> bool {
    if of == node && of != DETACHED {
        return true;
    }
    let mut at = dom(cx).by_id(of);
    while !at.is_null() {
        // SAFETY: live node data; `parent_ptr` points to a live parent or null.
        unsafe {
            if (*at).id == node {
                return true;
            }
            at = (*at).parent_ptr;
        }
    }
    false
}

/// Whether `node` is above `of` in the tree.
///
/// # Safety
/// `of` must be live `NodeData`.
unsafe fn is_above(node: *mut NodeData, of: *mut NodeData) -> bool {
    // SAFETY: every `parent_ptr` points to a live parent or is null.
    unsafe {
        let mut at = (*of).parent_ptr;
        while !at.is_null() && at != node {
            at = (*at).parent_ptr;
        }
        !at.is_null()
    }
}

/// Reports text put in an element of `tag` (`None`: the root), which does
/// not show it, once per tag: only a `<Text>` shows text. Text the source
/// holds is a compile error; this is a string an expression gives
/// (`<View>{name}</View>`).
#[cold]
fn report_unshown_text(cx: *mut JsContext, tag: Option<Tag>) {
    let d = dom(cx);
    let bit = 1u64 << tag.map_or(63, |t| t as u32);
    if d.unshown_text.get() & bit != 0 {
        return;
    }
    d.unshown_text.set(d.unshown_text.get() | bit);
    let place = match tag {
        None => "the root".to_owned(),
        Some(Tag::Cell) => "a <List> row".to_owned(),
        Some(tag) => format!("a <{tag:?}>"),
    };
    d.shared.warnings.borrow_mut().warn(format!(
        "a string in {place} is not shown: text shows in a <Text> (`<Text>{{name}}</Text>`)"
    ));
}

/// The tags text was put in unshown ([`report_unshown_text`]'s bits).
#[cfg(test)]
pub(crate) fn unshown_text_tags(cx: *mut JsContext) -> u64 {
    dom(cx).unshown_text.get()
}

/// Moves node `child` into `parent` before `before` (`None`: at the end).
fn insert_before(
    cx: *mut JsContext,
    parent: JsValue,
    child: JsValue,
    before: Option<JsValue>,
) -> Result<(), JsValue> {
    let parent = content_of(cx, parent, child);
    let (p, c) = (node_ptr(cx, parent), node_ptr(cx, child));
    if p.is_null() || c.is_null() {
        return Err(throw_type(cx, "nsh: not a node"));
    }
    if before.is_some_and(|b| same(b, child)) {
        return Ok(());
    }
    // Already there: no move.
    // SAFETY: live node data.
    if unsafe { (*c).parent_ptr == p } {
        let next = unsafe { (*c).next_sibling };
        let in_place = match before {
            None => next.is_null(),
            Some(b) => !next.is_null() && same(unsafe { (*next).object }, b),
        };
        if in_place {
            return Ok(());
        }
    }
    // SAFETY: live node data; `p` and `c` differ (no node is its own
    // parent: checked below), each reached briefly.
    let (parent_id, child_id) = unsafe { ((*p).id, (*c).id) };
    // A view without children, as most are when they go in, is above none.
    // SAFETY: live node data; `parent_ptr` points to a live parent or null.
    if c == p || unsafe { !(*c).first_child.is_null() && is_above(c, p) } {
        return Err(throw_type(cx, "nsh: a node cannot be inserted into itself"));
    }
    if unsafe { (*p).recycle_flags & FLAG_HAS_META != 0 } {
        taint_template_root(dom(cx), p);
    }
    // SAFETY: live node data, read briefly.
    if unsafe { (*c).text && !(*p).places && (*p).tag != Some(Tag::Text) } {
        report_unshown_text(cx, unsafe { (*p).tag });
    }
    let before_ptr = before
        .map(|b| node_ptr(cx, b))
        .filter(|&bp| !bp.is_null() && unsafe { (*bp).parent_ptr == p });
    let before_id = before_ptr.map(|bp| unsafe { (*bp).id });
    // Out of its current parent (the core moves the view itself); an attached
    // node transfers its parent-owned refcount without a dup/free pair.
    // SAFETY: `p`, `c` and any `before_ptr` are live and distinct (`c != p`
    // by `is_ancestor`, `before_ptr != c` by the early check above).
    let was_attached = unsafe { unlink_node(c) };
    if !was_attached {
        // SAFETY: a dup the parent owns from now on.
        let _ = unsafe { qjs::JS_DupValue(cx, child) };
    }
    unsafe { link_before(p, c, before_ptr) };
    if !was_attached {
        // SAFETY: the parent now owns the attached node.
        if unsafe { (*c).tag } == Some(Tag::Screen) {
            forget_transition(cx, child_id);
        }
        forget_dismissals(cx, child);
    }
    let d = dom(cx);
    if d.slot_mode.get() >= SLOT_RECYCLING && defer_recycle_insert(d, parent_id, child_id) {
        return Ok(());
    }
    d.push(
        cx,
        Op::Insert {
            parent: parent_id,
            child: child_id,
            before: before_id,
        },
    )
}

#[cold]
fn defer_recycle_insert(d: &Dom, parent_id: NodeId, child_id: NodeId) -> bool {
    let mut pool = d.recycle_pool.borrow_mut();
    if let Some(cp) = pool.core_children.get_mut(&parent_id) {
        if !cp.touched {
            cp.touched = true;
            pool.touched_parents.push(parent_id);
        }
        true
    } else {
        pool.core_parent.remove(&child_id);
        false
    }
}

/// Where `parent`'s child `child` lives: the content container of a
/// `<Scroll>` that has one (for any child but the container), else
/// `parent` (borrowed values).
fn content_of(cx: *mut JsContext, parent: JsValue, child: JsValue) -> JsValue {
    let p = node_ptr(cx, parent);
    // SAFETY: live node data, read briefly.
    if p.is_null() || unsafe { (*p).content } == DETACHED {
        return parent;
    }
    let content = unsafe { (*p).content };
    if node_id(cx, child) == Some(content) {
        return parent;
    }
    let cp = dom(cx).by_id(content);
    if !cp.is_null() && unsafe { (*cp).parent_ptr == p } {
        return unsafe { (*cp).object };
    }
    parent
}

/// The content container of `<Scroll>` `node` (borrowed), made on first
/// use: a view the scroll view's children move into, styled by
/// `contentStyle` / `contentClass` (React Native's
/// content container: `flexGrow: 1` with `justifyContent: "center"`
/// centers what is shorter than the viewport and still scrolls what is
/// longer). The browser runtime's renderer has its own
/// (`nsh-platform-web`'s `browser/dom.rs`): a change here goes there too.
fn scroll_content(cx: *mut JsContext, node: JsValue) -> Result<JsValue, JsValue> {
    let p = node_ptr(cx, node);
    // SAFETY: live node data, read briefly.
    let existing = unsafe { (*p).content };
    if existing != DETACHED {
        return Ok(content_of(cx, node, UNDEFINED));
    }
    let id = next_id(cx)?;
    dom(cx).push(cx, Op::Create { id, tag: Tag::View })?;
    let content = new_node(cx, id, false, Some(Tag::View));
    // The children so far move in, in order (dups held while they move).
    let children = dup_children(cx, p);
    let first = children.first().copied();
    let mut result = insert_before(cx, node, content, first);
    unsafe { (*p).content = id };
    for &child in &children {
        if result.is_ok() {
            result = insert_before(cx, content, child, None);
        }
    }
    free_values(cx, children);
    // The scroll view owns it now (as its child).
    unsafe { qjs::JS_FreeValue(cx, content) };
    result.map(|()| content_of(cx, node, UNDEFINED))
}

/// A state or part style prop's value (borrowed) as the core takes it:
/// its declarations, none when it has none.
fn part_style(
    cx: *mut JsContext,
    name: &str,
    value: JsValue,
) -> Result<Option<std::rc::Rc<nsh_core::StylePatch>>, JsValue> {
    // SAFETY: a context reference for the decoder, which reads a dup.
    let js_cx = unsafe { Ctx::from_raw(std::ptr::NonNull::new_unchecked(cx)) };
    let v = unsafe { Value::from_raw(js_cx, qjs::JS_DupValue(cx, value)) };
    let mut warnings = crate::protocol::Warnings::deferred();
    let patch = crate::protocol::style_patch(&v, &mut warnings);
    dom(cx).shared.warnings.borrow_mut().merge(warnings);
    match patch {
        Ok(patch) => Ok((!patch.is_empty()).then(|| std::rc::Rc::new(patch))),
        Err(rquickjs::Error::Exception) => Err(qjs::JS_EXCEPTION),
        Err(e) => Err(throw_type(cx, &format!("nsh: prop `{name}`: {e}"))),
    }
}

/// Removes node `child` (the caller holds it) from `parent` (nothing when it
/// is not a child), then tells a responder that went with it.
fn remove_child(cx: *mut JsContext, parent: JsValue, child: JsValue) -> Result<(), JsValue> {
    let mut terminated = None;
    let result = take_out(cx, parent, child, &mut terminated);
    crate::touch::terminate(cx, terminated, result)
}

/// [`remove_child`] running no app code: a responder that went with `child`
/// is left in `terminated`, for [`crate::touch::terminate`] once the caller's
/// whole change is done.
fn take_out(
    cx: *mut JsContext,
    parent: JsValue,
    child: JsValue,
    terminated: &mut Option<Box<crate::touch::Terminated>>,
) -> Result<(), JsValue> {
    let parent = content_of(cx, parent, child);
    let (p, c) = (node_ptr(cx, parent), node_ptr(cx, child));
    if p.is_null() || c.is_null() {
        return Ok(());
    }
    // SAFETY: live node data, reached briefly.
    if unsafe { (*c).parent_ptr } != p {
        return Ok(());
    }
    let d = dom(cx);
    if unsafe { (*p).recycle_flags & FLAG_HAS_META != 0 } {
        taint_template_root(d, p);
    }
    let (parent_id, child_id, owned) = unsafe { ((*p).id, (*c).id, (*c).object) };
    if d.slot_mode.get() >= SLOT_RECYCLING && defer_recycle_remove(cx, d, c, parent_id, owned) {
        return Ok(());
    }
    // SAFETY: the parent still owns the child. Only the visible page can
    // close, and a native dismissal has already taken its pop callback.
    if unsafe {
        (*c).tag == Some(Tag::Screen) && (*p).last_child == c && qjs::JS_IsFunction(cx, (*c).popped)
    } {
        keep_transition(cx, child_id);
    }
    unsafe { unlink_node(c) };
    if d.dialogs.get() > 0 {
        keep_dismissals(cx, child);
    }
    let mut result = d.push(
        cx,
        Op::Remove {
            parent: parent_id,
            child: child_id,
        },
    );
    if crate::touch::following(cx) {
        let released = crate::touch::on_removed(cx, child_id, result.is_ok(), terminated);
        result = result.and(released);
    }
    // Last: this may finalize the child.
    unsafe { qjs::JS_FreeValue(cx, owned) };
    result
}

#[cold]
fn defer_recycle_remove(
    cx: *mut JsContext,
    d: &Dom,
    c: *mut NodeData,
    parent_id: NodeId,
    owned: JsValue,
) -> bool {
    let deferred = {
        let mut pool = d.recycle_pool.borrow_mut();
        if let Some(cp) = pool.core_children.get_mut(&parent_id) {
            // SAFETY: `c` is attached to `p`; unlink and drop `p`'s owned refcount.
            unsafe { unlink_node(c) };
            if !cp.touched {
                cp.touched = true;
                pool.touched_parents.push(parent_id);
            }
            true
        } else {
            false
        }
    };
    if deferred {
        // SAFETY: `p` released its owned reference above; `harvesting` is false.
        unsafe { qjs::JS_FreeValue(cx, owned) };
    }
    deferred
}

// A native animation can outlive both the JS route and a QuickJS collection.
// Keep only its callbacks. As with dialogs, an offscreen removal may never
// start a transition, so bound the number of outstanding pages.
fn keep_transition(cx: *mut JsContext, id: NodeId) {
    let start = handler(cx, id, EventKind::TransitionStart);
    let end = handler(cx, id, EventKind::TransitionEnd);
    if start.is_none() && end.is_none() {
        return;
    }
    let evicted = {
        let mut pages = dom(cx).departing.borrow_mut();
        pages.push(DepartingPage {
            id,
            start: start.unwrap_or(UNDEFINED),
            end: end.unwrap_or(UNDEFINED),
        });
        (pages.len() > MAX_DISMISSED).then(|| pages.remove(0))
    };
    if let Some(page) = evicted {
        page.free(cx);
    }
}

pub(crate) fn forget_transition(cx: *mut JsContext, id: NodeId) {
    let page = {
        let mut pages = dom(cx).departing.borrow_mut();
        pages
            .iter()
            .position(|p| p.id == id)
            .map(|i| pages.remove(i))
    };
    if let Some(page) = page {
        page.free(cx);
    }
}

/// Hands the `onDismiss` handlers of the dialogs in detached subtree
/// `node` (borrowed) to the renderer, so a removed dialog still hears its
/// dismissal (after its animation). Done here, while no collection runs,
/// not in the node's finalizer: a finalizer run by QuickJS's cycle
/// collection must not keep a value of the cycle it frees (#1643).
fn keep_dismissals(cx: *mut JsContext, node: JsValue) {
    let p = node_ptr(cx, node);
    if p.is_null() {
        return;
    }
    // SAFETY: live node data, read briefly; the handler is dup'd.
    let (id, kept) = unsafe {
        let handler = ((*p).tag == Some(Tag::Modal))
            .then(|| {
                (*p).handlers
                    .iter()
                    .find(|&&(e, _)| e == EventKind::Dismiss)
            })
            .flatten()
            .map(|&(_, h)| qjs::JS_DupValue(cx, h));
        ((*p).id, handler)
    };
    let d = dom(cx);
    if let Some(handler) = kept {
        let freed = {
            let mut dismissed = d.dismissed.borrow_mut();
            let mut freed: Vec<JsValue> = Vec::new();
            if let Some(i) = dismissed.iter().position(|&(n, _)| n == id) {
                freed.push(dismissed.remove(i).1);
            }
            dismissed.push((id, handler));
            if dismissed.len() > MAX_DISMISSED {
                freed.push(dismissed.remove(0).1);
            }
            freed
        };
        // After the borrow: freeing may finalize nodes.
        free_values(cx, freed);
    }
    // Dups held while walking.
    let children = dup_children(cx, p);
    for &child in &children {
        keep_dismissals(cx, child);
    }
    free_values(cx, children);
}

/// Drops what [`keep_dismissals`] kept for the dialogs in subtree `node`
/// (borrowed), inserted again.
fn forget_dismissals(cx: *mut JsContext, node: JsValue) {
    let d = dom(cx);
    if d.dismissed.borrow().is_empty() {
        return;
    }
    let mut ids = Vec::new();
    collect_ids(cx, node, &mut ids);
    let freed: Vec<JsValue> = {
        let mut dismissed = d.dismissed.borrow_mut();
        let (gone, kept): (Vec<_>, Vec<_>) =
            dismissed.drain(..).partition(|(n, _)| ids.contains(n));
        *dismissed = kept;
        gone.into_iter().map(|(_, v)| v).collect()
    };
    free_values(cx, freed);
}

fn collect_ids(cx: *mut JsContext, node: JsValue, ids: &mut Vec<NodeId>) {
    fn walk(p: *mut NodeData, ids: &mut Vec<NodeId>) {
        // SAFETY: live node data, read only (no JS runs).
        unsafe {
            ids.push((*p).id);
            let mut child = (*p).first_child;
            while !child.is_null() {
                walk(child, ids);
                child = (*child).next_sibling;
            }
        }
    }
    let p = node_ptr(cx, node);
    if !p.is_null() {
        walk(p, ids);
    }
}

// --- Elements, text, props -----------------------------------------------------

/// The tag of host element `name`; an unknown one is a view (with a
/// warning).
fn tag_named(cx: *mut JsContext, name: &str) -> Tag {
    Tag::from_name(name).unwrap_or_else(|| {
        dom(cx)
            .shared
            .warnings
            .borrow_mut()
            .warn(format!("unknown element <{name}>, rendering it as <view>"));
        Tag::View
    })
}

/// `element(tag)`: a new host element (or one adopted from an active render-slot pool).
unsafe extern "C" fn element(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let Some(tag) = with_str(cx, arg(argc, argv, 0), |name| tag_named(cx, name)) else {
        return qjs::JS_EXCEPTION;
    };
    adopt_or_create_element(cx, tag).unwrap_or_else(|e| e)
}

#[cold]
fn text_node_in_slot(cx: *mut JsContext, d: &Dom, text: String) -> Result<JsValue, JsValue> {
    let mode = d.slot_mode.get();
    if matches!(mode, SLOT_ARMING | SLOT_RECYCLING) && bump_slot_nodes(d, 1) {
        if mode == SLOT_RECYCLING
            && let Some(t) = d.recycle_pool.borrow_mut().texts.pop_front()
        {
            let changed = t.last_text.as_deref() != Some(text.as_str());
            let stored = if text.len() > MAX_TRACKED_STR {
                None
            } else if changed {
                Some(Box::<str>::from(text.as_str()))
            } else {
                t.last_text
                    .or_else(|| Some(Box::<str>::from(text.as_str())))
            };
            if changed && let Err(e) = d.push(cx, Op::SetText { id: t.id, text }) {
                d.shared.releases.borrow_mut().push(t.id);
                return Err(e);
            }
            let flags = FLAG_TRACKS | if stored.is_some() { FLAG_HAS_META } else { 0 };
            let obj = new_node_plain_with_flags(cx, d, t.id, true, None, flags);
            // SAFETY: inline tag check.
            if unsafe { qjs::JS_IsException(obj) } {
                d.shared.releases.borrow_mut().push(t.id);
                return Err(obj);
            }
            if let Some(stored) = stored {
                d.recycle_meta
                    .borrow_mut()
                    .insert(t.id, RecycleMeta::Text(stored));
            }
            return Ok(obj);
        }
        let id = next_id(cx)?;
        let kept = (text.len() <= MAX_TRACKED_STR).then(|| Box::<str>::from(text.as_str()));
        d.push(cx, Op::CreateText { id, text })?;
        let flags = FLAG_TRACKS | if kept.is_some() { FLAG_HAS_META } else { 0 };
        let obj = new_node_plain_with_flags(cx, d, id, true, None, flags);
        if !unsafe { qjs::JS_IsException(obj) } {
            if let Some(kept) = kept {
                d.recycle_meta
                    .borrow_mut()
                    .insert(id, RecycleMeta::Text(kept));
            }
            if d.slot_mode.get() == SLOT_RECYCLING {
                d.recycle_pool.borrow_mut().core_children.insert(
                    id,
                    CoreParent {
                        kids_start: 0,
                        kids_end: 0,
                        touched: false,
                    },
                );
            }
        }
        return Ok(obj);
    }
    let id = next_id(cx)?;
    d.push(cx, Op::CreateText { id, text })?;
    let obj = new_node_plain_with_flags(cx, d, id, true, None, 0);
    if !unsafe { qjs::JS_IsException(obj) } && d.slot_mode.get() >= SLOT_RECYCLING {
        d.recycle_pool.borrow_mut().core_children.insert(
            id,
            CoreParent {
                kids_start: 0,
                kids_end: 0,
                touched: false,
            },
        );
    }
    Ok(obj)
}

/// A new text node showing `text` (or one adopted from an active render-slot pool).
fn text_node(cx: *mut JsContext, text: String) -> Result<JsValue, JsValue> {
    let d = dom(cx);
    if d.slot_mode.get() != SLOT_OFF {
        return text_node_in_slot(cx, d, text);
    }
    let id = next_id(cx)?;
    d.push(cx, Op::CreateText { id, text })?;
    Ok(new_node_plain_with_flags(cx, d, id, true, None, 0))
}

/// `text(value)`: a new text node.
unsafe extern "C" fn text(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let Some(s) = to_string(cx, arg(argc, argv, 0)) else {
        return qjs::JS_EXCEPTION;
    };
    text_node(cx, s).unwrap_or_else(|e| e)
}

/// `append(parent, child)`: a static child at the end.
unsafe extern "C" fn append(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let (parent, child) = (arg(argc, argv, 0), arg(argc, argv, 1));
    let result = if node_ptr(cx, child).is_null() {
        insert_value(cx, parent, child, None)
    } else {
        insert_before(cx, parent, child, None)
    };
    result.err().unwrap_or(UNDEFINED)
}

// --- Static templates ---------------------------------------------------------

/// A static subtree of `nsh:rt`'s `template` (the opaque of its object):
/// what the JSX compiler packed of host elements whose props and children
/// are all literals, `[tag, props, ...children]` (`props` an object or
/// `null`; a child a nested array, or a string: raw text), decoded on its
/// first instance.
struct TemplateData {
    /// The compiler's description (owned).
    desc: JsValue,
    /// What it decoded to (`None`: no instance yet).
    packed: Option<Packed>,
}

/// How a template's instances are made.
enum Packed {
    /// One [`Op::CreateTemplate`] of these nodes, decoded once, and whether
    /// its props are stateless and safe to recycle as a unit.
    Ops(Rc<nsh_core::Template>, bool),
    /// Node by node, as `element`, `prop`, `text` and `append` make
    /// them: the description holds what only they do (a prop
    /// [`packs`] leaves out, an animated style, an element other than a
    /// view or a text, text outside a text).
    Nodes,
}

unsafe extern "C" fn template_finalize(rt: *mut qjs::JSRuntime, obj: JsValue) {
    // SAFETY: the opaque of a template object is its boxed data.
    let p = unsafe { qjs::JS_GetOpaque(obj, qjs::JS_GetClassID(obj)) } as *mut TemplateData;
    if p.is_null() {
        return;
    }
    let data = unsafe { Box::from_raw(p) };
    // SAFETY: the description the template owned.
    unsafe { qjs::JS_FreeValueRT(rt, data.desc) };
}

unsafe extern "C" fn template_mark(rt: *mut qjs::JSRuntime, obj: JsValue, mark: qjs::JS_MarkFunc) {
    // SAFETY: as in the finalizer; marking reads only.
    let p = unsafe { qjs::JS_GetOpaque(obj, qjs::JS_GetClassID(obj)) } as *const TemplateData;
    if !p.is_null() {
        unsafe { qjs::JS_MarkValue(rt, (*p).desc, mark) };
    }
}

/// `template(desc)`: a static subtree the compiler packed (module-level:
/// one per subtree in the bundle), made with `clone`.
unsafe extern "C" fn template(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let desc = arg(argc, argv, 0);
    // SAFETY: an inline check of a borrowed value.
    if !unsafe { qjs::JS_IsArray(desc) } {
        return throw_type(cx, "nsh: a template is an array");
    }
    // SAFETY: a registered class owning its boxed data, which holds a dup
    // of the description.
    unsafe {
        let obj = qjs::JS_NewObjectClass(cx, dom(cx).classes.template as _);
        if qjs::JS_IsException(obj) {
            return obj;
        }
        let data = TemplateData {
            desc: qjs::JS_DupValue(cx, desc),
            packed: None,
        };
        qjs::JS_SetOpaque(obj, Box::into_raw(Box::new(data)) as *mut c_void);
        obj
    }
}

/// `clone(template)`: a new detached instance of a template, its root
/// node.
unsafe extern "C" fn clone(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let t = arg(argc, argv, 0);
    // SAFETY: reads the opaque pointer only for objects of the template
    // class. `t` is the caller's, alive through this call: decoding may run
    // JS but cannot free its data.
    let p = unsafe { qjs::JS_GetOpaque(t, dom(cx).classes.template) } as *mut TemplateData;
    if p.is_null() {
        return throw_type(cx, "nsh: not a template");
    }
    let desc = unsafe { (*p).desc };
    if unsafe { (*p).packed.is_none() } {
        let packed = match pack(cx, desc) {
            Ok(packed) => packed,
            Err(e) => return e,
        };
        unsafe { (*p).packed = Some(packed) };
    }
    // SAFETY: as above.
    let packed = match unsafe { &(*p).packed } {
        Some(Packed::Ops(template, recyclable)) => Some((template.clone(), *recyclable)),
        _ => None,
    };
    match packed {
        Some((template, recyclable)) => instantiate(cx, template, recyclable),
        None => build(cx, desc, 0),
    }
    .unwrap_or_else(|e| e)
}

/// Decodes a template's description (borrowed) once for all its
/// instances.
fn pack(cx: *mut JsContext, desc: JsValue) -> Result<Packed, JsValue> {
    let mut template = nsh_core::Template::new();
    let mut budget = MAX_ARRAY_ITEMS;
    Ok(
        if pack_node(cx, desc, None, &mut template, &mut budget, 0)? {
            let recyclable = template_is_recyclable(&template);
            Packed::Ops(Rc::new(template), recyclable)
        } else {
            Packed::Nodes
        },
    )
}

/// A property of `desc` (borrowed), owned; `Err` when reading threw.
fn item(cx: *mut JsContext, desc: JsValue, i: u32) -> Result<JsValue, JsValue> {
    // SAFETY: a property read of a live value.
    let v = unsafe { qjs::JS_GetPropertyUint32(cx, desc, i) };
    // SAFETY: an inline tag check.
    if unsafe { qjs::JS_IsException(v) } {
        Err(v)
    } else {
        Ok(v)
    }
}

/// Adds node `desc` (borrowed) of a description under `parent` (its index
/// and tag); `false` when it holds what only node by node makes.
fn pack_node(
    cx: *mut JsContext,
    desc: JsValue,
    parent: Option<(u32, Tag)>,
    template: &mut nsh_core::Template,
    budget: &mut u32,
    depth: u32,
) -> Result<bool, JsValue> {
    if depth > MAX_DEPTH {
        return Ok(false);
    }
    // SAFETY: inline checks of a borrowed value.
    if unsafe { qjs::JS_IsString(desc) } {
        // Raw text shows in a text only; elsewhere `append` reports it.
        let Some((parent, Tag::Text)) = parent else {
            return Ok(false);
        };
        let text = to_string(cx, desc).ok_or(qjs::JS_EXCEPTION)?;
        template.push_text(parent, text);
        return Ok(true);
    }
    if !unsafe { qjs::JS_IsArray(desc) } {
        return Ok(false);
    }
    let len = take_len(cx, desc, budget).ok_or(qjs::JS_EXCEPTION)?;
    let name = item(cx, desc, 0)?;
    let tag = with_str(cx, name, Tag::from_name);
    // SAFETY: the value read.
    unsafe { qjs::JS_FreeValue(cx, name) };
    let tag = match tag.ok_or(qjs::JS_EXCEPTION)? {
        Some(tag @ (Tag::View | Tag::Text)) => tag,
        _ => return Ok(false),
    };
    let props = item(cx, desc, 1)?;
    let packed = pack_props(cx, props, tag);
    // SAFETY: the value read.
    unsafe { qjs::JS_FreeValue(cx, props) };
    let Some(props) = packed? else {
        return Ok(false);
    };
    let index = template.push_element(parent.map(|(p, _)| p), tag, props);
    for i in 2..len {
        let child = item(cx, desc, i)?;
        let packed = pack_node(cx, child, Some((index, tag)), template, budget, depth + 1);
        // SAFETY: the value read.
        unsafe { qjs::JS_FreeValue(cx, child) };
        if !packed? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether `set_prop` sets prop `name` of a `tag` element by its decoded
/// op alone, which a template can then send for every instance: not the
/// props its branches handle otherwise (refs, handlers, platform props,
/// part styles and classes, values kept with the view...).
fn packs(name: &str, tag: Tag) -> bool {
    !(matches!(
        name,
        "children"
            | "ref"
            | "component"
            | "componentSlot"
            | "ios"
            | "android"
            | "macos"
            | "windows"
            | "desktop"
            | "web"
            | "contentStyle"
            | "contentClass"
            | "tooltip"
            | "dragPreview"
            | "canDrop"
            | "contextMenu"
            | "headerLeftItems"
            | "headerRightItems"
            | "panActivation"
            | "pan"
            | "pinch"
            | "rotation"
            | "scrollValue"
            | "pullValue"
            | "stickyHeaderOffset"
            | "uniforms"
    ) || name.starts_with('$')
        || (name.len() > 2 && name.starts_with("on") && name.as_bytes()[2].is_ascii_uppercase())
        || nsh_core::js::host::style_patch_prop(name).is_some()
        || nsh_core::js::host::part_class_prop(name, Some(tag)).is_some()
        || crate::touch::touch_prop(name).is_some())
}

/// The props of a `tag` element of a description (`props`, borrowed),
/// decoded as `set_prop` decodes them; `None` when one is not
/// [`packs`]'s or its style is animated.
fn pack_props(
    cx: *mut JsContext,
    props: JsValue,
    tag: Tag,
) -> Result<Option<Vec<nsh_core::TemplateProp>>, JsValue> {
    use nsh_core::TemplateProp;
    let mut out = Vec::new();
    // SAFETY: inline tag checks.
    if unsafe { qjs::JS_IsNull(props) || qjs::JS_IsUndefined(props) } {
        return Ok(Some(out));
    }
    if !unsafe { qjs::JS_IsObject(props) } {
        return Ok(None);
    }
    let keys = OwnKeys::of(cx, props)?;
    // SAFETY: a context reference for the decoders, which read the values.
    let js_cx = unsafe { Ctx::from_raw(std::ptr::NonNull::new_unchecked(cx)) };
    for atom in keys.atoms() {
        let packed = with_atom_str(cx, atom, |name| -> Result<bool, JsValue> {
            if !packs(name, tag) {
                return Ok(false);
            }
            // SAFETY: a property read of a live object.
            let value = unsafe { qjs::JS_GetProperty(cx, props, atom) };
            if unsafe { qjs::JS_IsException(value) } {
                return Err(value);
            }
            // SAFETY: takes the value read.
            let v = unsafe { Value::from_raw(js_cx.clone(), value) };
            // Decoding may run JS (getters): no borrow is held meanwhile.
            let mut warnings = crate::protocol::Warnings::deferred();
            // `Ok(None)`: the prop sends nothing; `Err(())`: not packed.
            let decoded = if name == "style" {
                crate::protocol::decode_style_prop(&v, &mut warnings).map(
                    |(style, patch, animated)| {
                        if animated.is_empty() {
                            Ok(Some(TemplateProp::Style(style, patch)))
                        } else {
                            Err(())
                        }
                    },
                )
            } else {
                crate::protocol::decode_prop(DETACHED, Some(tag), name, v, &mut warnings).map(
                    |op| match op {
                        Some(Op::SetProp { prop, .. }) => Ok(Some(TemplateProp::Prop(prop))),
                        Some(_) => Err(()),
                        None => Ok(None),
                    },
                )
            };
            dom(cx).shared.warnings.borrow_mut().merge(warnings);
            match decoded {
                Ok(Ok(prop)) => {
                    out.extend(prop);
                    Ok(true)
                }
                Ok(Err(())) => Ok(false),
                Err(rquickjs::Error::Exception) => Err(qjs::JS_EXCEPTION),
                Err(e) => Err(throw_type(cx, &format!("nsh: prop `{name}`: {e}"))),
            }
        })
        .unwrap_or(Err(qjs::JS_EXCEPTION))?;
        if !packed {
            return Ok(None);
        }
    }
    Ok(Some(out))
}

#[cold]
fn instantiate_in_slot(
    cx: *mut JsContext,
    d: &Dom,
    template: Rc<nsh_core::Template>,
    recyclable: bool,
) -> Result<JsValue, JsValue> {
    if !recyclable {
        disarm_active_slot(d);
    }
    let mode = d.slot_mode.get();
    let track_tpl = recyclable
        && matches!(mode, SLOT_ARMING | SLOT_RECYCLING)
        && bump_slot_nodes(d, template.len());
    if track_tpl && mode == SLOT_RECYCLING {
        let adopted = {
            let mut pool = d.recycle_pool.borrow_mut();
            pool.templates
                .iter()
                .position(|t| Rc::ptr_eq(&t.template, &template))
                .and_then(|pos| pool.templates.remove(pos))
        };
        if let Some(tpl) = adopted {
            let mut nodes = d.template_nodes.take();
            let mut root = UNDEFINED;
            for (i, (parent, tag)) in tpl.template.nodes().enumerate() {
                let nid = tpl.root_id + 2 * i as NodeId;
                let flags = if parent.is_none() {
                    FLAG_TRACKS | FLAG_HAS_META
                } else {
                    FLAG_TEMPLATE_CHILD
                };
                let obj = new_node_plain_with_flags(cx, d, nid, tag.is_none(), tag, flags);
                let p = node_ptr(cx, obj);
                if p.is_null() {
                    nodes.clear();
                    d.template_nodes.set(nodes);
                    d.suppress_releases.set(true);
                    // SAFETY: `root` is an owned object or undefined.
                    unsafe { qjs::JS_FreeValue(cx, root) };
                    d.suppress_releases.set(false);
                    let mut releases = d.shared.releases.borrow_mut();
                    for j in 0..tpl.template.len() {
                        releases.push(tpl.root_id + 2 * j as NodeId);
                    }
                    return Err(obj);
                }
                match parent {
                    // SAFETY: live, distinct node data; parent owns child ref.
                    Some(parent) => unsafe { link_before(nodes[parent as usize], p, None) },
                    None => root = obj,
                }
                nodes.push(p);
            }
            nodes.clear();
            d.template_nodes.set(nodes);
            d.recycle_meta
                .borrow_mut()
                .insert(tpl.root_id, RecycleMeta::Template(tpl.template));
            return Ok(root);
        }
    }
    let id = next_id(cx)?;
    for _ in 1..template.len() {
        next_id(cx)?;
    }
    d.push(
        cx,
        Op::CreateTemplate {
            id,
            template: template.clone(),
        },
    )?;
    let root_flags = if track_tpl {
        FLAG_TRACKS | FLAG_HAS_META
    } else if recyclable {
        0
    } else {
        FLAG_NO_RECYCLE
    };
    let child_flags = if recyclable {
        FLAG_TEMPLATE_CHILD
    } else {
        FLAG_NO_RECYCLE
    };
    let mut nodes = d.template_nodes.take();
    let mut root = UNDEFINED;
    for (i, (parent, tag)) in template.nodes().enumerate() {
        let flags = if parent.is_none() {
            root_flags
        } else {
            child_flags
        };
        let obj = new_node_plain_with_flags(cx, d, id + 2 * i as NodeId, tag.is_none(), tag, flags);
        let p = node_ptr(cx, obj);
        if p.is_null() {
            nodes.clear();
            d.template_nodes.set(nodes);
            // SAFETY: `root` is an owned object or undefined.
            unsafe { qjs::JS_FreeValue(cx, root) };
            return Err(obj);
        }
        match parent {
            // SAFETY: live, distinct node data; parent owns child ref.
            Some(parent) => unsafe { link_before(nodes[parent as usize], p, None) },
            None => root = obj,
        }
        nodes.push(p);
    }
    if track_tpl {
        d.recycle_meta
            .borrow_mut()
            .insert(id, RecycleMeta::Template(template));
    }
    nodes.clear();
    d.template_nodes.set(nodes);
    Ok(root)
}

/// A new instance of `template`: one op for the core, and the nodes'
/// objects linked as `append` links them (owned root).
fn instantiate(
    cx: *mut JsContext,
    template: Rc<nsh_core::Template>,
    recyclable: bool,
) -> Result<JsValue, JsValue> {
    let d = dom(cx);
    if d.slot_mode.get() != SLOT_OFF {
        return instantiate_in_slot(cx, d, template, recyclable);
    }
    // Ids are handed out two apart, so the instance's are `id + 2 * i`.
    let id = next_id(cx)?;
    for _ in 1..template.len() {
        next_id(cx)?;
    }
    d.push(
        cx,
        Op::CreateTemplate {
            id,
            template: template.clone(),
        },
    )?;
    let root_flags = if recyclable { 0 } else { FLAG_NO_RECYCLE };
    let child_flags = if recyclable {
        FLAG_TEMPLATE_CHILD
    } else {
        FLAG_NO_RECYCLE
    };
    let mut nodes = d.template_nodes.take();
    let mut root = UNDEFINED;
    for (i, (parent, tag)) in template.nodes().enumerate() {
        let flags = if parent.is_none() {
            root_flags
        } else {
            child_flags
        };
        let obj = new_node_plain_with_flags(cx, d, id + 2 * i as NodeId, tag.is_none(), tag, flags);
        let p = node_ptr(cx, obj);
        if p.is_null() {
            nodes.clear();
            d.template_nodes.set(nodes);
            // SAFETY: `root` is an owned object or undefined.
            unsafe { qjs::JS_FreeValue(cx, root) };
            return Err(obj);
        }
        match parent {
            // SAFETY: live, distinct node data (the parent came first, the
            // node is new and detached); the parent takes the new object's
            // reference, as `insert_before` takes a dup.
            Some(parent) => unsafe { link_before(nodes[parent as usize], p, None) },
            None => root = obj,
        }
        nodes.push(p);
    }
    nodes.clear();
    d.template_nodes.set(nodes);
    Ok(root)
}

/// A new instance of description `desc` (borrowed) made node by node, as
/// compiled code without templates makes it: the element and its props,
/// its children, then their appends (owned root).
fn build(cx: *mut JsContext, desc: JsValue, depth: u32) -> Result<JsValue, JsValue> {
    if depth > MAX_DEPTH {
        return Err(throw_type(cx, "nsh: a template nests too deep"));
    }
    // SAFETY: inline checks of a borrowed value.
    if unsafe { qjs::JS_IsString(desc) } {
        let text = to_string(cx, desc).ok_or(qjs::JS_EXCEPTION)?;
        return text_node(cx, text);
    }
    if !unsafe { qjs::JS_IsArray(desc) } {
        return Err(throw_type(
            cx,
            "nsh: a template's node is an array or a string",
        ));
    }
    let len = checked_len(cx, desc).ok_or(qjs::JS_EXCEPTION)?;
    let name = item(cx, desc, 0)?;
    let tag = with_str(cx, name, |name| tag_named(cx, name));
    // SAFETY: the value read.
    unsafe { qjs::JS_FreeValue(cx, name) };
    let node = adopt_or_create_element(cx, tag.ok_or(qjs::JS_EXCEPTION)?)?;
    let filled = fill(cx, node, desc, len, depth);
    if let Err(e) = filled {
        // SAFETY: the node made here.
        unsafe { qjs::JS_FreeValue(cx, node) };
        return Err(e);
    }
    Ok(node)
}

/// Sets the props of `node` and appends its children, from description
/// `desc` of `len` items (all borrowed).
fn fill(
    cx: *mut JsContext,
    node: JsValue,
    desc: JsValue,
    len: u32,
    depth: u32,
) -> Result<(), JsValue> {
    let props = item(cx, desc, 1)?;
    let set = (|| {
        let keys = OwnKeys::of(cx, props)?;
        for atom in keys.atoms() {
            // SAFETY: a property read of a live object.
            let value = unsafe { qjs::JS_GetProperty(cx, props, atom) };
            if unsafe { qjs::JS_IsException(value) } {
                return Err(value);
            }
            let r = with_atom_str(cx, atom, |name| {
                apply_prop(cx, node, name, value, UNDEFINED)
            })
            .unwrap_or(Err(qjs::JS_EXCEPTION));
            // SAFETY: the value read.
            unsafe { qjs::JS_FreeValue(cx, value) };
            r?;
        }
        Ok(())
    })();
    // SAFETY: the value read.
    unsafe { qjs::JS_FreeValue(cx, props) };
    set?;
    let mut children = Vec::with_capacity(len.saturating_sub(2) as usize);
    let made = (|| {
        for i in 2..len {
            let child = item(cx, desc, i)?;
            let made = build(cx, child, depth + 1);
            // SAFETY: the value read.
            unsafe { qjs::JS_FreeValue(cx, child) };
            children.push(made?);
        }
        Ok(())
    })();
    let mut result = made;
    for child in children {
        if result.is_ok() {
            result = insert_before(cx, node, child, None);
        }
        // SAFETY: the child made here (its parent holds a dup).
        unsafe { qjs::JS_FreeValue(cx, child) };
    }
    result
}

/// Tracks and applies prop `name` of node `node` to `value` (all borrowed),
/// taking a zero-overhead fast path outside tracked render slots.
fn apply_prop(
    cx: *mut JsContext,
    node: JsValue,
    name: &str,
    value: JsValue,
    prev: JsValue,
) -> Result<(), JsValue> {
    let p = node_ptr(cx, node);
    if p.is_null() {
        return Err(throw_type(cx, "nsh: not a node"));
    }
    // A write of a name a platform prop set: the platform prop sets it again
    // even when unchanged (`platform_props` marks its own writes fresh).
    // SAFETY: live node data.
    let platform_keys = unsafe { &mut (*p).platform_keys };
    if !platform_keys.is_empty()
        && let Some(entry) = platform_keys.iter_mut().find(|(key, _)| **key == *name)
    {
        entry.1 = true;
    }
    // SAFETY: live node data.
    if unsafe { (*p).recycle_flags & (FLAG_TRACKS | FLAG_HAS_META) == 0 } {
        return set_prop(cx, node, p, name, value, prev).map(|_| ());
    }
    apply_tracked_prop(cx, node, p, name, value, prev)
}

#[cold]
fn apply_tracked_prop(
    cx: *mut JsContext,
    node: JsValue,
    p: *mut NodeData,
    name: &str,
    value: JsValue,
    prev: JsValue,
) -> Result<(), JsValue> {
    let d = dom(cx);
    taint_template_root(d, p);
    // SAFETY: live node data (`taint_template_root` may have updated flags).
    let (id, flags) = unsafe { ((*p).id, (*p).recycle_flags) };
    let track = flags & (FLAG_TRACKS | FLAG_NO_RECYCLE) == FLAG_TRACKS
        && !matches!(name, "children" | "ref")
        && !followed(cx, name, value);
    if !track {
        if flags & (FLAG_TRACKS | FLAG_NO_RECYCLE) == FLAG_TRACKS
            && !matches!(name, "children" | "ref")
            && prop_forbids_recycle(cx, name, value)
        {
            disqualify_node(cx, p)?;
        }
        return set_prop(cx, node, p, name, value, prev).map(|_| ());
    }
    // SAFETY: inline tag check.
    if unsafe { qjs::JS_IsUndefined(value) } {
        let was_tracked = if flags & FLAG_HAS_META != 0 {
            let mut meta = d.recycle_meta.borrow_mut();
            if let Some(RecycleMeta::Element(props)) = meta.get_mut(&id) {
                match props.iter().position(|tp| *tp.name == *name) {
                    Some(i) => {
                        props.swap_remove(i);
                        true
                    }
                    None => false,
                }
            } else {
                false
            }
        } else {
            false
        };
        if !was_tracked {
            return Ok(());
        }
        return set_prop(cx, node, p, name, value, prev).map(|_| ());
    }
    let scalar = prop_scalar(cx, value);
    if scalar != PropScalar::None && flags & FLAG_HAS_META != 0 {
        let unchanged = d.recycle_meta.borrow_mut().get_mut(&id).is_some_and(|m| {
            let RecycleMeta::Element(props) = m else {
                return false;
            };
            props
                .iter_mut()
                .find(|tp| *tp.name == *name)
                .is_some_and(|tp| {
                    if tp.scalar == scalar {
                        tp.written = true;
                        tp.skipped = true;
                        true
                    } else {
                        false
                    }
                })
        });
        if unchanged {
            return Ok(());
        }
    }
    if prop_forbids_recycle(cx, name, value) {
        disqualify_node(cx, p)?;
        return set_prop(cx, node, p, name, value, prev).map(|_| ());
    }
    let applied = set_prop(cx, node, p, name, value, prev)?;
    // `set_prop` may have disqualified `p` (e.g. a transitioning `style`).
    if applied && unsafe { (*p).recycle_flags & (FLAG_TRACKS | FLAG_NO_RECYCLE) == FLAG_TRACKS } {
        let cur_id = unsafe { (*p).id };
        let mut meta = d.recycle_meta.borrow_mut();
        let entry = meta
            .entry(cur_id)
            .or_insert_with(|| RecycleMeta::Element(Vec::new()));
        if let RecycleMeta::Element(props) = entry {
            if let Some(tp) = props.iter_mut().find(|tp| *tp.name == *name) {
                tp.scalar = scalar;
                tp.written = true;
                tp.skipped = false;
            } else {
                props.push(TrackedProp {
                    name: intern_prop_name(name),
                    scalar,
                    written: true,
                    skipped: false,
                });
            }
        }
        unsafe { (*p).recycle_flags |= FLAG_HAS_META };
    }
    Ok(())
}

/// Sets prop `name` of node `node` (`p`) to `value` (all borrowed): an event
/// handler, the platform props, the ref, or a host prop the core decodes.
/// A prop of a branch here other than the decoded op's is one templates
/// leave to this path ([`packs`]). Returns `Ok(true)` when the node or core
/// received it and `Ok(false)` when `decode_prop` ignored it.
fn set_prop(
    cx: *mut JsContext,
    node: JsValue,
    p: *mut NodeData,
    name: &str,
    value: JsValue,
    prev: JsValue,
) -> Result<bool, JsValue> {
    // SAFETY: live node data (`apply_prop` checked `p`).
    let id = unsafe { (*p).id };
    match name {
        "children" => return Ok(false),
        "ref" => {
            apply_ref(cx, value, node)?;
            return Ok(false);
        }
        // SAFETY: live node data.
        "component" | "componentSlot" => {
            unsafe {
                (*p).places = true;
                (*p).recycle_flags |= FLAG_NO_RECYCLE;
            }
            let d = dom(cx);
            if d.slot_mode.get() != SLOT_OFF {
                disarm_active_slot(d);
            }
        }
        "ios" | "android" | "macos" | "windows" | "desktop" | "web" => {
            return platform_props(cx, node, name, value, prev).map(|()| false);
        }
        "contentStyle" | "contentClass" if unsafe { (*p).tag } == Some(Tag::Scroll) => {
            let content = scroll_content(cx, node)?;
            let name = if name == "contentStyle" {
                "style"
            } else {
                "class"
            };
            return apply_prop(cx, content, name, value, prev).map(|()| true);
        }
        "tooltip" | "dragPreview" if followed(cx, name, value) => {
            return bind_prop_with(cx, node, name, value).map(|()| false);
        }
        _ => {}
    }
    if name == "contextMenu" {
        // A bound prop's effect can run again without replacing the menu.
        // Register once with the owner that made the view instead.
        // SAFETY: live node data.
        let had_menu = unsafe { std::mem::replace(&mut (*p).context_menu, true) };
        if !had_menu {
            let owner = owner_of_node(cx, id);
            if owner != reactive::NONE_OWNER {
                let mut id = qjs::JS_NewFloat64(id as f64);
                // SAFETY: only the numeric id, never the view, goes into the cleanup.
                let cleanup = unsafe {
                    qjs::JS_NewCFunctionData(cx, Some(context_menu_gone), 0, 0, 1, &mut id)
                };
                reactive::with_owner(cx, owner, || reactive::add_cleanup(cx, cleanup));
            }
        }
        return crate::desktop::set_context_menu(cx, id, value).map(|()| true);
    }
    if name == "headerLeftItems" || name == "headerRightItems" {
        return crate::desktop::set_header_items(cx, id, name == "headerLeftItems", value)
            .map(|()| true);
    }
    if let Some(prop) = nsh_core::js::host::style_patch_prop(name) {
        let prop = prop(part_style(cx, name, value)?);
        return dom(cx).push(cx, Op::SetProp { id, prop }).map(|()| true);
    }
    // SAFETY: live node data.
    if let Some(prop) = nsh_core::js::host::part_class_prop(name, unsafe { (*p).tag }) {
        // SAFETY: an inline tag check.
        let names: Box<str> = if unsafe { qjs::JS_IsString(value) } {
            string_arg(cx, value).unwrap_or_default().into()
        } else {
            Box::default()
        };
        return dom(cx)
            .push(
                cx,
                Op::SetProp {
                    id,
                    prop: prop(names),
                },
            )
            .map(|()| true);
    }
    if let Some(prop) = crate::touch::touch_prop(name) {
        return set_touch(cx, p, prop, value).map(|()| true);
    }
    if name == "panActivation" {
        // SAFETY: live node data; an inline check of a borrowed value.
        unsafe { (*p).pan_gated = qjs::JS_IsObject(value) };
    }
    if name.len() > 2
        && name.starts_with("on")
        && name.as_bytes()[2].is_ascii_uppercase()
        && let Some(event) = EventKind::from_handler(name)
    {
        return set_event(cx, p, event, value).map(|()| true);
    }
    if name == "style" {
        // SAFETY: a context reference for the decoder, which reads `value`.
        let js_cx = unsafe { Ctx::from_raw(std::ptr::NonNull::new_unchecked(cx)) };
        let v = unsafe { Value::from_raw(js_cx, qjs::JS_DupValue(cx, value)) };
        // Decoding may run JS (getters): no borrow is held meanwhile.
        let mut warnings = crate::protocol::Warnings::deferred();
        let decoded = crate::protocol::decode_style_prop(&v, &mut warnings);
        dom(cx).shared.warnings.borrow_mut().merge(warnings);
        return match decoded {
            Ok((style, patch, animated)) => {
                if unsafe { (*p).recycle_flags & (FLAG_TRACKS | FLAG_NO_RECYCLE) == FLAG_TRACKS }
                    && style_forbids_recycle(&style, &patch, !animated.is_empty())
                {
                    disqualify_node(cx, p)?;
                }
                let id = unsafe { (*p).id };
                // Keep only the animated-value handles actually referenced by
                // this style, releasing any previous style's handles.
                retain_style(cx, p, &animated);
                dom(cx)
                    .push(cx, Op::SetStyle { id, style, patch })
                    .map(|()| true)
            }
            Err(rquickjs::Error::Exception) => Err(qjs::JS_EXCEPTION),
            Err(e) => Err(throw_type(cx, &format!("nsh: prop `{name}`: {e}"))),
        };
    }
    // Native animation nodes these props use (a shader's `uniforms`
    // hold them inside), and a `tooltip`'s or `dragPreview`'s element, stay
    // alive with the view.
    let mut retained_prop = name == "panActivation";
    if let Some(&key) = [
        "pan",
        "pinch",
        "rotation",
        "scrollValue",
        "pullValue",
        "stickyHeaderOffset",
        "uniforms",
        "tooltip",
        "dragPreview",
    ]
    .iter()
    .find(|k| **k == name)
    {
        retain_in(cx, p, key.into(), value);
        retained_prop = true;
    }
    // A native component's prop may be an animated value (an object): kept
    // under its own name until the prop changes or the view goes. Whether
    // the value it replaces was one is read from what the node kept, so the
    // binding goes whoever sets the prop (`nsh:rt`'s `prop` passes no
    // previous value).
    let was_bound = name.starts_with('$') && {
        retained_prop = true;
        let bound = retains_animated(cx, p, name);
        retain_in(cx, p, name.to_owned().into(), value);
        bound
    };
    // SAFETY: a context reference for the decoder, which reads `value`.
    let js_cx = unsafe { Ctx::from_raw(std::ptr::NonNull::new_unchecked(cx)) };
    let v = unsafe { Value::from_raw(js_cx, qjs::JS_DupValue(cx, value)) };
    // Decoding may run JS (getters): no borrow is held meanwhile.
    let mut warnings = crate::protocol::Warnings::deferred();
    // SAFETY: live node data.
    let tag = unsafe { (*p).tag };
    let mut decoded = crate::protocol::decode_prop(id, tag, name, v, &mut warnings);
    dom(cx).shared.warnings.borrow_mut().merge(warnings);
    if let Ok(Some(Op::SetProp { prop, .. })) = &mut decoded {
        // A `blob:` URL's bytes are in this VM: they go with the source.
        crate::web::blob::resolve_image_source(cx, prop);
        if tag == Some(nsh_core::Tag::Video) {
            crate::web::blob::resolve_video_source(cx, prop);
        }
    }
    // A native component's prop that was an animated value and is not any
    // more is unbound first (its new value is sent, not kept for later).
    if was_bound
        && let Ok(Some(Op::SetProp {
            prop: nsh_core::Prop::ComponentProp(key, _),
            ..
        })) = &decoded
    {
        dom(cx).push(
            cx,
            Op::SetProp {
                id,
                prop: nsh_core::Prop::ComponentPropBinding(key.clone(), None),
            },
        )?;
    }
    match decoded {
        Ok(Some(op)) => dom(cx).push(cx, op).map(|()| true),
        // A rule taken back leaves the view as it starts: nothing to reset.
        Ok(None) => unset_prop(cx, id, name, prev).map(|()| retained_prop),
        Err(rquickjs::Error::Exception) => Err(qjs::JS_EXCEPTION),
        Err(e) => Err(throw_type(cx, &format!("nsh: prop `{name}`: {e}"))),
    }
}

/// What [`set_prop`] sends for a value that sets nothing. A `captureKeys`
/// that no longer names keys takes back the ones set before: a view starts
/// with no rule, so with nothing set before there is none to take back.
/// Out of line, so that the other props do not pay for it.
#[cold]
#[inline(never)]
fn unset_prop(cx: *mut JsContext, id: NodeId, name: &str, prev: JsValue) -> Result<(), JsValue> {
    // SAFETY: an inline check of a borrowed value.
    if unsafe { qjs::JS_IsUndefined(prev) } || name != "captureKeys" {
        return Ok(());
    }
    let prop = nsh_core::Prop::KeyCapture(nsh_core::KeyCapture::None);
    dom(cx).push(cx, Op::SetProp { id, prop })
}

/// The props whose value is an element, shown aside from the children.
/// Reading one builds it (`tooltip={<Tooltip>…</Tooltip>}` is a getter in a
/// props object), so what reads a whole props object in one effect (a
/// component's props, a list's, a spread) leaves these to a binding of
/// their own, as an attribute of a host element has ([`bind_element`]):
/// read with the others, the element would be built again each time any of
/// them changed, and a `Tooltip` on screen would go with the one replaced.
const ELEMENT_PROPS: [&str; 2] = ["tooltip", "dragPreview"];

/// The fields of `accessibilityState`, which decoding one looks up by name.
/// Most are not there, and the atom of a name nothing else in the app uses
/// would be made and freed again at each lookup, for each view.
const STATE_FIELDS: [&str; 10] = [
    "disabled", "selected", "checked", "busy", "expanded", "pressed", "current", "hasPopup",
    "invalid", "required",
];

/// Whether prop `name` is one of [`ELEMENT_PROPS`].
pub(crate) fn takes_element(name: &str) -> bool {
    ELEMENT_PROPS.contains(&name)
}

/// Whether `set_prop` follows `value` (borrowed) of prop `name` with a
/// bound prop of its own: an element prop given by a function (in a
/// development bundle a component's element is its hot proxy's memo). That
/// binding goes when the computation that set the prop runs again, so such
/// a value is set again on every run, even unchanged.
fn followed(cx: *mut JsContext, name: &str, value: JsValue) -> bool {
    // SAFETY: an inline check of a borrowed value.
    takes_element(name) && unsafe { qjs::JS_IsFunction(cx, value) } && node_ptr(cx, value).is_null()
}

/// Has element prop `name` of `node` follow `props[name]` (all borrowed;
/// `props` may be a function giving them, a spread's) in a render effect of
/// its own, which owns the element read. The effect is the view's owner's,
/// not the running one's: that one runs again for the other props, which
/// must leave the element as it is.
fn bind_element(
    cx: *mut JsContext,
    node: JsValue,
    name: &str,
    props: JsValue,
) -> Result<(), JsValue> {
    bind_element_at(cx, node, name, props, None)
}

fn bind_element_at(
    cx: *mut JsContext,
    node: JsValue,
    name: &str,
    props: JsValue,
    layer: Option<Layer>,
) -> Result<(), JsValue> {
    let owner = node_id(cx, node).map_or(reactive::NONE_OWNER, |id| owner_of_node(cx, id));
    if let Some(layer) = layer {
        let k = new_string(cx, name);
        let mut data = [node, k, props];
        // SAFETY: the function keeps dups of `data`; ours (`k`) is freed.
        let func = unsafe {
            let f = qjs::JS_NewCFunctionData(
                cx,
                Some(bind_element_layered_run),
                1,
                encode_layer(Some(layer)),
                3,
                data.as_mut_ptr(),
            );
            qjs::JS_FreeValue(cx, k);
            f
        };
        let r = reactive::with_owner(cx, owner, || {
            let v = reactive::render_effect(cx, func);
            unsafe { qjs::JS_FreeValue(cx, v) };
            reactive::finish_value(cx, UNDEFINED)
        });
        return if unsafe { qjs::JS_IsException(r) } {
            Err(r)
        } else {
            Ok(())
        };
    }
    let get = prop_reader(cx, props, name);
    let r = reactive::with_owner(cx, owner, || bind_prop_with(cx, node, name, get));
    // SAFETY: ours; the effect keeps a dup.
    unsafe { qjs::JS_FreeValue(cx, get) };
    r
}

/// A run of a layered element-prop binding (`tooltip`, `dragPreview`): sets
/// `layer` while `props` has `name`, and unsets `layer` when `props` drops it
/// so any lower layer's element is restored.
unsafe extern "C" fn bind_element_layered_run(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
    magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: three data values (node, key string, props/source); every owned
    // value and atom is freed.
    unsafe {
        let (node, key, source) = (*data, *data.add(1), *data.add(2));
        let prev = arg(argc, argv, 0);
        let Some(layer) = decode_layer(magic) else {
            return UNDEFINED;
        };
        let called = qjs::JS_IsFunction(cx, source);
        let obj = if called {
            let o = qjs::JS_Call(cx, source, UNDEFINED, 0, ptr::null_mut());
            if qjs::JS_IsException(o) {
                return o;
            }
            o
        } else {
            source
        };
        let atom = qjs::JS_ValueToAtom(cx, key);
        if atom == 0 {
            if called {
                qjs::JS_FreeValue(cx, obj);
            }
            return qjs::JS_EXCEPTION;
        }
        let has = if qjs::JS_IsObject(obj) {
            qjs::JS_HasProperty(cx, obj, atom)
        } else {
            0
        };
        if has < 0 {
            qjs::JS_FreeAtom(cx, atom);
            if called {
                qjs::JS_FreeValue(cx, obj);
            }
            return qjs::JS_EXCEPTION;
        }
        let p = node_ptr(cx, node);
        let res = if has > 0 {
            let next = qjs::JS_GetProperty(cx, obj, atom);
            if qjs::JS_IsException(next) {
                Err(next)
            } else {
                let handled = if p.is_null() {
                    Ok(false)
                } else {
                    layered_set_atom(cx, node, p, atom, next, layer)
                };
                let set = match handled {
                    Ok(true) => Ok(()),
                    Ok(false) => {
                        let same = qjs::JS_IsStrictEqual(cx, prev, next);
                        if same && !is_followed_atom(cx, dom(cx), atom, next) {
                            Ok(())
                        } else {
                            with_atom_str(cx, atom, |name| apply_prop(cx, node, name, next, prev))
                                .unwrap_or(Err(qjs::JS_EXCEPTION))
                        }
                    }
                    Err(e) => Err(e),
                };
                match set {
                    Ok(()) => Ok(next),
                    Err(e) => {
                        qjs::JS_FreeValue(cx, next);
                        Err(e)
                    }
                }
            }
        } else {
            let handled = if p.is_null() {
                Ok(false)
            } else {
                layered_unset_atom(cx, node, p, atom, layer)
            };
            let unset = match handled {
                Ok(true) => Ok(()),
                Ok(false) if qjs::JS_IsUndefined(prev) => Ok(()),
                Ok(false) => {
                    with_atom_str(cx, atom, |name| apply_prop(cx, node, name, UNDEFINED, prev))
                        .unwrap_or(Err(qjs::JS_EXCEPTION))
                }
                Err(e) => Err(e),
            };
            unset.map(|()| UNDEFINED)
        };
        qjs::JS_FreeAtom(cx, atom);
        if called {
            qjs::JS_FreeValue(cx, obj);
        }
        match res {
            Ok(v) => v,
            Err(e) => e,
        }
    }
}

/// [`bind_element`] once for an effect that keeps the values it set in an
/// array (`prev`): the first time `props` have the prop (they may gain it
/// later: `{...props()}`), `prev[at]` telling the later runs. Nothing is
/// made for props without one.
pub(crate) fn bind_element_once(
    cx: *mut JsContext,
    node: JsValue,
    props: JsValue,
    (name, atom): (&str, qjs::JSAtom),
    prev: JsValue,
    at: u32,
) -> Result<(), JsValue> {
    // SAFETY: an array of ours, which has `undefined` or `true` here (neither
    // is freed); a check of live props.
    unsafe {
        if qjs::JS_IsBool(qjs::JS_GetPropertyUint32(cx, prev, at)) {
            return Ok(());
        }
        let has = qjs::JS_HasProperty(cx, props, atom);
        if has < 0 {
            return Err(qjs::JS_EXCEPTION);
        }
        // Set without one too: with a hole here the array would no longer be
        // a fast one for QuickJS, and every other prop's value slower to
        // reach.
        let bound = if has > 0 { qjs::JS_TRUE } else { UNDEFINED };
        qjs::JS_SetPropertyUint32(cx, prev, at, bound);
        if has == 0 {
            return Ok(());
        }
    }
    bind_element(cx, node, name, props)
}

/// Sets the handler of `event` on node `p` to `value` (borrowed; not a
/// function: none) and tells the core whether the node listens.
fn set_event(
    cx: *mut JsContext,
    p: *mut NodeData,
    event: EventKind,
    value: JsValue,
) -> Result<(), JsValue> {
    // SAFETY: live node data; an inline check, then a dup the node owns.
    let id = unsafe { (*p).id };
    let handler =
        unsafe { qjs::JS_IsFunction(cx, value) }.then(|| unsafe { qjs::JS_DupValue(cx, value) });
    let handlers = unsafe { &mut (*p).handlers };
    let at = handlers.iter().position(|&(e, _)| e == event);
    let (was, old) = match (at, handler) {
        (Some(i), Some(h)) => (true, Some(std::mem::replace(&mut handlers[i].1, h))),
        (Some(i), None) => (true, Some(handlers.remove(i).1)),
        (None, Some(h)) => {
            handlers.push((event, h));
            (false, None)
        }
        (None, None) => (false, None),
    };
    let now = handler.is_some();
    let pushed = if was != now {
        dom(cx).push(
            cx,
            Op::Listen {
                id,
                event,
                enabled: now,
            },
        )
    } else {
        Ok(())
    };
    if let Some(old) = old {
        unsafe { qjs::JS_FreeValue(cx, old) };
    }
    pushed
}

/// Sets touch handler `prop` of node `p` to `value` (borrowed; not a
/// function: none); the view listens to touches while it has any.
fn set_touch(
    cx: *mut JsContext,
    p: *mut NodeData,
    prop: u8,
    value: JsValue,
) -> Result<(), JsValue> {
    // SAFETY: live node data; an inline check, then a dup the node owns.
    let id = unsafe { (*p).id };
    let handler =
        unsafe { qjs::JS_IsFunction(cx, value) }.then(|| unsafe { qjs::JS_DupValue(cx, value) });
    let touch = unsafe { &mut (*p).touch };
    let before = !touch.is_empty();
    let old = touch
        .iter()
        .position(|&(i, _)| i == prop)
        .map(|at| touch.remove(at).1);
    if let Some(h) = handler {
        touch.push((prop, h));
    }
    let after = !touch.is_empty();
    let pushed = if before != after {
        dom(cx).push(
            cx,
            Op::Listen {
                id,
                event: EventKind::Touch,
                enabled: after,
            },
        )
    } else {
        Ok(())
    };
    if let Some(old) = old {
        unsafe { qjs::JS_FreeValue(cx, old) };
    }
    pushed
}

/// Node `id`'s touch handler `prop` (owned), if it has one.
pub(crate) fn touch_handler(cx: *mut JsContext, id: NodeId, prop: u8) -> Option<JsValue> {
    let p = dom(cx).by_id(id);
    if p.is_null() {
        return None;
    }
    // SAFETY: live node data; a dup of the handler.
    unsafe { &(*p).touch }
        .iter()
        .find(|&&(i, _)| i == prop)
        .map(|&(_, h)| unsafe { qjs::JS_DupValue(cx, h) })
}

/// Whether node `id` has touch handler `prop`.
pub(crate) fn touch_handler_exists(cx: *mut JsContext, id: NodeId, prop: u8) -> bool {
    let p = dom(cx).by_id(id);
    // SAFETY: live node data.
    !p.is_null() && unsafe { &(*p).touch }.iter().any(|&(i, _)| i == prop)
}

/// Whether node `id` has any touch handler.
pub(crate) fn listens_to_touches(cx: *mut JsContext, id: NodeId) -> bool {
    let p = dom(cx).by_id(id);
    // SAFETY: live node data.
    !p.is_null() && !unsafe { &(*p).touch }.is_empty()
}

/// Whether node `id` waits for its pan (`panActivation`).
pub(crate) fn pan_gated(cx: *mut JsContext, id: NodeId) -> bool {
    let p = dom(cx).by_id(id);
    // SAFETY: live node data.
    !p.is_null() && unsafe { (*p).pan_gated }
}

/// The closest of node `id` and its ancestors that `is` accepts.
pub(crate) fn closest(
    cx: *mut JsContext,
    id: NodeId,
    is: impl Fn(NodeId) -> bool,
) -> Option<NodeId> {
    let mut at = dom(cx).by_id(id);
    while !at.is_null() {
        // SAFETY: live node data; `parent_ptr` points to a live parent or null.
        unsafe {
            if is((*at).id) {
                return Some((*at).id);
            }
            at = (*at).parent_ptr;
        }
    }
    None
}

/// Whether `node` is `of` or an ancestor of it.
pub(crate) fn is_ancestor_of(cx: *mut JsContext, node: NodeId, of: NodeId) -> bool {
    is_ancestor(cx, node, of)
}

/// The own enumerable string keys of an object (none for other values),
/// as QuickJS lists them; the table goes with this.
pub(crate) struct OwnKeys {
    cx: *mut JsContext,
    tab: *mut qjs::JSPropertyEnum,
    len: u32,
}

impl OwnKeys {
    /// `Err` (an exception pending) when listing threw (a Proxy's
    /// `ownKeys`, or the descriptor reads the enumerable filter makes).
    pub(crate) fn of(cx: *mut JsContext, obj: JsValue) -> Result<OwnKeys, JsValue> {
        let mut keys = OwnKeys {
            cx,
            tab: ptr::null_mut(),
            len: 0,
        };
        // SAFETY: an inline tag check.
        if !unsafe { qjs::JS_IsObject(obj) } {
            return Ok(keys);
        }
        // SAFETY: a listing of a live object; when it throws it leaves the
        // table null and empty, which dropping `keys` frees as nothing.
        if unsafe {
            qjs::JS_GetOwnPropertyNames(
                cx,
                &mut keys.tab,
                &mut keys.len,
                obj,
                (qjs::JS_GPN_STRING_MASK | qjs::JS_GPN_ENUM_ONLY) as c_int,
            )
        } < 0
        {
            return Err(qjs::JS_EXCEPTION);
        }
        Ok(keys)
    }

    /// How many keys there are.
    pub(crate) fn len(&self) -> usize {
        self.len as usize
    }

    /// The keys' atoms (the table's), in the order listed.
    pub(crate) fn atoms(&self) -> impl Iterator<Item = qjs::JSAtom> + '_ {
        // SAFETY: the table has `len` entries.
        (0..self.len as usize).map(|i| unsafe { (*self.tab.add(i)).atom })
    }
}

impl Drop for OwnKeys {
    fn drop(&mut self) {
        // SAFETY: the table QuickJS listed (null and empty when none).
        unsafe { qjs::JS_FreePropertyEnum(self.cx, self.tab, self.len) }
    }
}

/// `ios={{…}}` / `android={{…}}` / `macos={{…}}` / `windows={{…}}` /
/// `web={{…}}` / `desktop={{…}}`: the props of this platform only, each set (or cleared)
/// on its own. Desktop props apply on the desktop OSes and in
/// desktop-class browsers.
fn platform_props(
    cx: *mut JsContext,
    node: JsValue,
    name: &str,
    value: JsValue,
    prev: JsValue,
) -> Result<(), JsValue> {
    let dom = dom(cx);
    let applies = match name {
        "desktop" => dom.desktop.get(),
        other => other == dom.os.get().name(),
    };
    if !applies {
        return Ok(());
    }
    // Keys are compared and read by atom: a name is made only to set it.
    let next_keys = OwnKeys::of(cx, value)?;
    let prev_keys = OwnKeys::of(cx, prev)?;
    let get = |obj: JsValue, atom: qjs::JSAtom| -> JsValue {
        // SAFETY: an inline tag check, then a property read of a live
        // object.
        unsafe {
            if !qjs::JS_IsObject(obj) {
                return UNDEFINED;
            }
            qjs::JS_GetProperty(cx, obj, atom)
        }
    };
    let p = node_ptr(cx, node);
    // Every `windows.` name is made in this one buffer.
    let mut windows_name = String::new();
    let mut set = |atom: qjs::JSAtom, value: JsValue, old: JsValue| {
        // An unchanged value is set again only when [`followed`], which only
        // a function can be, or when a base prop of the same name wrote over
        // it, as in `style={{ padding: t() }} ios={{ style, testID: t() }}`:
        // otherwise an unchanged `style` object is not decoded and sent
        // again when another key changes.
        // SAFETY: inline checks of borrowed values.
        let same = unsafe { qjs::JS_IsStrictEqual(cx, old, value) };
        with_atom_str(cx, atom, |key| {
            let full = if name == "windows" {
                windows_name.clear();
                windows_name.push_str("windows.");
                windows_name.push_str(key);
                windows_name.as_str()
            } else {
                key
            };
            // SAFETY: live node data (`set_prop` checked the node).
            let keys = unsafe { &mut (*p).platform_keys };
            let at = keys.iter().position(|(k, _)| **k == *full);
            let shadowed = at.is_none_or(|i| keys[i].1);
            if same && !shadowed && !followed(cx, key, value) {
                return Ok(());
            }
            apply_prop(cx, node, full, value, old)?;
            // SAFETY: as above; `set_prop` may have marked the entry.
            let keys = unsafe { &mut (*p).platform_keys };
            match (at, unsafe { qjs::JS_IsUndefined(value) }) {
                (Some(i), true) => {
                    keys.swap_remove(i);
                }
                (Some(i), false) => keys[i].1 = false,
                (None, true) => {}
                (None, false) => keys.push((full.into(), false)),
            }
            Ok(())
        })
        .unwrap_or(Err(qjs::JS_EXCEPTION))
    };
    // SAFETY: checks and frees of the values got.
    unsafe {
        for atom in prev_keys.atoms() {
            if !next_keys.atoms().any(|a| a == atom) {
                let old = get(prev, atom);
                if qjs::JS_IsException(old) {
                    return Err(old);
                }
                let r = set(atom, UNDEFINED, old);
                qjs::JS_FreeValue(cx, old);
                r?;
            }
        }
        for atom in next_keys.atoms() {
            let v = get(value, atom);
            if qjs::JS_IsException(v) {
                return Err(v);
            }
            let old = get(prev, atom);
            if qjs::JS_IsException(old) {
                qjs::JS_FreeValue(cx, v);
                return Err(old);
            }
            let r = set(atom, v, old);
            qjs::JS_FreeValue(cx, v);
            qjs::JS_FreeValue(cx, old);
            r?;
        }
    }
    Ok(())
}

/// Whether `(atom, value)` is a followed element prop (`tooltip` / `dragPreview`
/// holding a function) without converting `atom` to UTF-8.
#[inline]
unsafe fn is_followed_atom(cx: *mut JsContext, d: &Dom, atom: qjs::JSAtom, value: JsValue) -> bool {
    (unsafe { qjs::JS_IsFunction(cx, value) }) && d.element_atoms.contains(&atom)
}

/// Applies a write to `atom` from `layer` without converting `atom` to a
/// UTF-8 string unless an actual prop write or followed-element binding runs.
/// Returns `Ok(true)` when the write was tracked by `Dom::layers`, or
/// `Ok(false)` for `ref` or `Layer::TopOnly` on a key that no lower layer has
/// registered (so the caller takes the unlayered fast path without allocating).
///
/// # Safety
///
/// `node` and `value` are live borrowed values; `p` is `node`'s live
/// `NodeData`; `atom` is a live atom.
unsafe fn layered_set_atom(
    cx: *mut JsContext,
    node: JsValue,
    p: *mut NodeData,
    atom: qjs::JSAtom,
    value: JsValue,
    layer: Layer,
) -> Result<bool, JsValue> {
    let d = dom(cx);
    if atom == d.ref_atom {
        return Ok(false);
    }
    // SAFETY: `p` is live on the JS thread.
    let id = unsafe { (*p).id };
    if unsafe { is_followed_atom(cx, d, atom, value) } {
        if layer == Layer::TopOnly {
            let tracked = d
                .layers
                .borrow()
                .get(&id)
                .is_some_and(|l| l.dynamic_lower || l.has(atom));
            if !tracked {
                return Ok(false);
            }
        }
        let r = with_atom_str(cx, atom, |name| {
            bind_prop_with_layer(cx, node, name, value, Some(layer))
        })
        .unwrap_or(Err(qjs::JS_EXCEPTION));
        return r.map(|()| true);
    }
    let is_undef = unsafe { qjs::JS_IsUndefined(value) };
    if is_undef && layer == Layer::TopOnly {
        return unsafe { layered_unset_atom(cx, node, p, atom, layer) };
    }
    let slot = layer_slot(layer);
    let owner = if unsafe { (*p).tag == Some(Tag::Input) } && atom == d.value_atom {
        // SAFETY: short read of the current reactive owner on the JS thread.
        unsafe { reactive::graph(cx) }.owner()
    } else {
        0
    };
    enum Action {
        Done,
        /// Apply borrowed `value` (from caller) over owned `old`.
        ApplyCurrent {
            old: JsValue,
        },
        /// Apply owned `next` (restored from lower layer) over owned `old`.
        ApplyRestored {
            next: JsValue,
            old: JsValue,
        },
    }
    let (action, replaced) = {
        let mut map = d.layers.borrow_mut();
        let layers = match layer {
            Layer::TopOnly => {
                let Some(layers) = map.get_mut(&id) else {
                    return Ok(false);
                };
                if !layers.dynamic_lower && !layers.has(atom) {
                    return Ok(false);
                }
                layers
            }
            Layer::Explicit(_) => {
                // SAFETY: live node data on the JS thread; keep node recyclable.
                let flags = unsafe { (*p).recycle_flags };
                if flags & FLAG_LAYERS_SEALED != 0 {
                    let Some(layers) = map.get_mut(&id) else {
                        return Ok(false);
                    };
                    if !layers.has(atom) {
                        return Ok(false);
                    }
                    layers
                } else {
                    unsafe { (*p).recycle_flags = flags | FLAG_HAS_LAYERS };
                    map.entry(id).or_default()
                }
            }
        };
        let mut prev_win: Option<(u16, JsValue, u32)> = None;
        let mut existing_idx: Option<usize> = None;
        for (idx, e) in layers.entries.iter().enumerate() {
            if e.atom == atom {
                if e.slot == slot {
                    existing_idx = Some(idx);
                }
                if !unsafe { qjs::JS_IsUndefined(e.value) }
                    && prev_win.is_none_or(|(win_slot, _, _)| e.slot > win_slot)
                {
                    prev_win = Some((e.slot, e.value, e.owner));
                }
            }
        }
        if is_undef {
            // `Explicit` layer writing `undefined`: keep a placeholder entry so
            // `has(atom)` stays true for `TopOnly`, and restore a lower winner
            // if this slot was previously winning.
            if let Some(idx) = existing_idx {
                let entry = &mut layers.entries[idx];
                let old_val = std::mem::replace(&mut entry.value, UNDEFINED);
                entry.owner = 0;
                if prev_win.is_some_and(|(win_slot, _, _)| win_slot == slot) {
                    let next_val = layers.winning(atom).map(|(_, v, _)| v).unwrap_or(UNDEFINED);
                    let next_dup = unsafe { qjs::JS_DupValue(cx, next_val) };
                    (
                        Action::ApplyRestored {
                            next: next_dup,
                            old: old_val,
                        },
                        None,
                    )
                } else {
                    (Action::Done, Some(old_val))
                }
            } else {
                // SAFETY: duped atom is freed with `PropLayers`.
                let owned_atom = unsafe { qjs::JS_DupAtom(cx, atom) };
                layers.entries.push(LayerEntry {
                    atom: owned_atom,
                    slot,
                    owner: 0,
                    value: UNDEFINED,
                });
                (Action::Done, None)
            }
        } else {
            let val_dup = unsafe { qjs::JS_DupValue(cx, value) };
            let mut replaced = if let Some(idx) = existing_idx {
                let entry = &mut layers.entries[idx];
                entry.owner = owner;
                Some(std::mem::replace(&mut entry.value, val_dup))
            } else {
                // SAFETY: duped atom is freed with `PropLayers`.
                let owned_atom = unsafe { qjs::JS_DupAtom(cx, atom) };
                layers.entries.push(LayerEntry {
                    atom: owned_atom,
                    slot,
                    owner,
                    value: val_dup,
                });
                None
            };
            let is_top = prev_win.is_none_or(|(win_slot, _, _)| slot >= win_slot);
            if is_top {
                let prev_val = prev_win.map(|(_, v, _)| v).unwrap_or(UNDEFINED);
                let same = unsafe { qjs::JS_IsStrictEqual(cx, prev_val, value) };
                if same {
                    (Action::Done, replaced)
                } else {
                    let old_owned = if prev_win.is_some_and(|(win_slot, _, _)| win_slot == slot) {
                        replaced.take().unwrap_or(UNDEFINED)
                    } else {
                        unsafe { qjs::JS_DupValue(cx, prev_val) }
                    };
                    (Action::ApplyCurrent { old: old_owned }, replaced)
                }
            } else {
                (Action::Done, replaced)
            }
        }
    };
    if let Some(old) = replaced {
        unsafe { qjs::JS_FreeValue(cx, old) };
    }
    let res = match action {
        Action::Done => Ok(()),
        Action::ApplyCurrent { old } => {
            let r = with_atom_str(cx, atom, |name| apply_prop(cx, node, name, value, old))
                .unwrap_or(Err(qjs::JS_EXCEPTION));
            unsafe { qjs::JS_FreeValue(cx, old) };
            r
        }
        Action::ApplyRestored { next, old } => {
            let same = unsafe { qjs::JS_IsStrictEqual(cx, old, next) };
            let r = if same && !unsafe { is_followed_atom(cx, d, atom, next) } {
                Ok(())
            } else {
                with_atom_str(cx, atom, |name| apply_prop(cx, node, name, next, old))
                    .unwrap_or(Err(qjs::JS_EXCEPTION))
            };
            unsafe {
                qjs::JS_FreeValue(cx, next);
                qjs::JS_FreeValue(cx, old);
            }
            r
        }
    };
    res.map(|()| true)
}

/// Removes `layer`'s claim on `atom`, restoring the highest remaining lower
/// layer's value (or `undefined`) when `layer` was the winner.
///
/// # Safety
///
/// `node` is a live borrowed value; `p` is `node`'s live `NodeData`; `atom` is
/// a live atom.
unsafe fn layered_unset_atom(
    cx: *mut JsContext,
    node: JsValue,
    p: *mut NodeData,
    atom: qjs::JSAtom,
    layer: Layer,
) -> Result<bool, JsValue> {
    let d = dom(cx);
    if atom == d.ref_atom {
        return Ok(false);
    }
    // SAFETY: `p` is live on the JS thread.
    let id = unsafe { (*p).id };
    let slot = layer_slot(layer);
    let outcome = {
        let mut map = d.layers.borrow_mut();
        let Some(layers) = map.get_mut(&id) else {
            return Ok(false);
        };
        let Some(pos) = layers
            .entries
            .iter()
            .position(|e| e.atom == atom && e.slot == slot)
        else {
            return Ok(layer != Layer::TopOnly || layers.dynamic_lower || layers.has(atom));
        };
        let prev_win_slot = layers.winning(atom).map(|(s, _, _)| s);
        let removed_entry = layers.entries.swap_remove(pos);
        // SAFETY: owned atom from `LayerEntry`.
        unsafe { qjs::JS_FreeAtom(cx, removed_entry.atom) };
        let removed = removed_entry.value;
        let next = if prev_win_slot == Some(slot) {
            let v = layers.winning(atom).map(|(_, v, _)| v).unwrap_or(UNDEFINED);
            Some(unsafe { qjs::JS_DupValue(cx, v) })
        } else {
            None
        };
        (removed, next)
    };
    let (removed, next) = outcome;
    let res = if let Some(next_val) = next {
        let same = unsafe { qjs::JS_IsStrictEqual(cx, removed, next_val) };
        let r = if same && !unsafe { is_followed_atom(cx, d, atom, next_val) } {
            Ok(())
        } else {
            with_atom_str(cx, atom, |name| {
                apply_prop(cx, node, name, next_val, removed)
            })
            .unwrap_or(Err(qjs::JS_EXCEPTION))
        };
        unsafe { qjs::JS_FreeValue(cx, next_val) };
        r
    } else {
        Ok(())
    };
    unsafe { qjs::JS_FreeValue(cx, removed) };
    res.map(|()| true)
}

/// `prop(node, name, value, layer?)`: a static prop.
unsafe extern "C" fn prop(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let (node, key, value) = (arg(argc, argv, 0), arg(argc, argv, 1), arg(argc, argv, 2));
    if argc >= 4
        && let Some(layer) = parse_layer(cx, arg(argc, argv, 3))
    {
        let p = node_ptr(cx, node);
        if !p.is_null() {
            let atom = unsafe { qjs::JS_ValueToAtom(cx, key) };
            if atom == 0 {
                return qjs::JS_EXCEPTION;
            }
            let r = match unsafe { layered_set_atom(cx, node, p, atom, value, layer) } {
                Ok(true) => Ok(()),
                Ok(false) => with_atom_str(cx, atom, |name| {
                    apply_prop(cx, node, name, value, UNDEFINED)
                })
                .unwrap_or(Err(qjs::JS_EXCEPTION)),
                Err(e) => Err(e),
            };
            unsafe { qjs::JS_FreeAtom(cx, atom) };
            return r.err().unwrap_or(UNDEFINED);
        }
    }
    with_str(cx, key, |name| apply_prop(cx, node, name, value, UNDEFINED))
        .unwrap_or(Err(qjs::JS_EXCEPTION))
        .err()
        .unwrap_or(UNDEFINED)
}

/// A prop `name` of `node` following `get()` (all borrowed).
pub(crate) fn bind_prop_with(
    cx: *mut JsContext,
    node: JsValue,
    name: &str,
    get: JsValue,
) -> Result<(), JsValue> {
    bind_prop_with_layer(cx, node, name, get, None)
}

/// A prop `name` of `node` following `get()` at an optional precedence `layer`
/// (all borrowed).
fn bind_prop_with_layer(
    cx: *mut JsContext,
    node: JsValue,
    name: &str,
    get: JsValue,
    layer: Option<Layer>,
) -> Result<(), JsValue> {
    let name = unsafe { qjs::JS_NewStringLen(cx, name.as_ptr().cast(), name.len() as _) };
    let r = match layer {
        Some(layer) => {
            let layer_arg = match layer {
                Layer::TopOnly => qjs::JS_NewFloat64(-1.0),
                Layer::Explicit(n) => qjs::JS_NewFloat64(f64::from(n)),
            };
            let mut args = [node, name, get, layer_arg];
            // SAFETY: borrowed arguments, as `bindProp` takes them.
            unsafe { bind_prop(cx, UNDEFINED, 4, args.as_mut_ptr()) }
        }
        None => {
            let mut args = [node, name, get];
            // SAFETY: borrowed arguments, as `bindProp` takes them.
            unsafe { bind_prop(cx, UNDEFINED, 3, args.as_mut_ptr()) }
        }
    };
    unsafe { qjs::JS_FreeValue(cx, name) };
    if unsafe { qjs::JS_IsException(r) } {
        Err(r)
    } else {
        Ok(())
    }
}

/// `bindProp(node, name, get, layer?)`: a prop following `get()`.
unsafe extern "C" fn bind_prop(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let mut data = [arg(argc, argv, 0), arg(argc, argv, 1), arg(argc, argv, 2)];
    let layer = if argc >= 4 {
        parse_layer(cx, arg(argc, argv, 3))
    } else {
        None
    };
    // SAFETY: the function keeps dups of `data`.
    let func = unsafe {
        qjs::JS_NewCFunctionData(
            cx,
            Some(bind_prop_run),
            1,
            encode_layer(layer),
            3,
            data.as_mut_ptr(),
        )
    };
    let effect = reactive::render_effect_node(cx, func);
    if let Some(input) = input_id(cx, data[0])
        && with_str(cx, data[1], |name| name == "value") == Some(true)
    {
        keep_text(cx, input, text_binding(cx, effect), false);
    }
    reactive::finish_value(cx, UNDEFINED)
}

/// The id of `node` (borrowed) when it is an `<Input>`.
#[inline]
fn input_id(cx: *mut JsContext, node: JsValue) -> Option<NodeId> {
    let p = node_ptr(cx, node);
    // SAFETY: a live node's data, read briefly.
    (!p.is_null() && unsafe { (*p).tag } == Some(Tag::Input)).then(|| unsafe { (*p).id })
}

/// Effect `effect` as what gives a text: its runs return the text.
pub(crate) fn text_binding(cx: *mut JsContext, effect: u32) -> TextBinding {
    // SAFETY: a short borrow of the graph.
    let generation = unsafe { reactive::graph(cx) }.generation(effect);
    TextBinding {
        id: effect,
        generation,
    }
}

/// `binding` gives input `input` its `value`, in place of the one that went
/// with a run of a spread, if any ([`spread_text`]); `same` when it gave the
/// text that one gave.
fn keep_text(cx: *mut JsContext, input: NodeId, binding: TextBinding, same: bool) {
    // SAFETY: a short borrow of the graph.
    let graph = unsafe { reactive::graph(cx) };
    let mut texts = dom(cx).texts.borrow_mut();
    let bindings = texts.entry(input).or_default();
    bindings.retain(|binding| graph.is_bound(*binding));
    bindings.push(binding);
    graph.rebound(input, binding, same);
}

/// The user typed into input `id`: from here on, its own handler first, a
/// write of what its `value` reads, if it is bound, puts it back to that
/// `value`, one that changes nothing too.
pub(crate) fn edited(cx: *mut JsContext, id: NodeId) {
    if let Some(bindings) = dom(cx).texts.borrow().get(&id) {
        watch_texts(cx, id, bindings);
    }
}

/// From here on, a write of what one of `bindings` reads gives node `id` its
/// text again ([`rewrite_texts`]), whether it changes the text or not
/// ([`nsh_core::reactive::Graph::edited`]).
pub(crate) fn watch_texts(cx: *mut JsContext, id: NodeId, bindings: &[TextBinding]) {
    // SAFETY: a short borrow of the graph.
    unsafe { reactive::graph(cx) }.edited(id, bindings);
    dom(cx).shared.watches_texts.set(true);
}

/// Sends the texts [`watch_texts`] watches again, where what they read was
/// written since and left them as they were: their effects had nothing to
/// send. The core compares an input's with what was typed. Whether some are
/// still watched.
pub(crate) fn rewrite_texts(cx: *mut JsContext) -> Result<bool, JsValue> {
    // SAFETY: a short borrow of the graph.
    let rewritten = unsafe { reactive::graph(cx) }.take_rewritten();
    let mut result = Ok(());
    for (id, binding) in rewritten {
        let p = dom(cx).by_id(id);
        if p.is_null() {
            continue;
        }
        // SAFETY: a live node's object and the value its live effect holds,
        // each kept by a dup for the call; what is made is freed.
        let set = unsafe {
            let node = qjs::JS_DupValue(cx, (*p).object);
            let value = qjs::JS_DupValue(cx, *reactive::graph(cx).value(binding.id));
            let set = if (*p).tag != Some(Tag::Input) {
                // The host of a Rust component, which has it as a prop.
                crate::components::rewrite_prop(cx, id, node, binding.id, value)
            } else if (*p).recycle_flags & FLAG_HAS_LAYERS != 0 {
                let d = dom(cx);
                let winning = d
                    .layers
                    .borrow()
                    .get(&id)
                    .and_then(|l| l.winning(d.value_atom))
                    .map(|(_, v, owner)| (qjs::JS_DupValue(cx, v), owner));
                if let Some((w, owner)) = winning {
                    let r = if owner == binding.id {
                        apply_prop(cx, node, "value", w, UNDEFINED)
                    } else {
                        Ok(())
                    };
                    qjs::JS_FreeValue(cx, w);
                    r
                } else {
                    apply_prop(cx, node, "value", value, UNDEFINED)
                }
            } else {
                apply_prop(cx, node, "value", value, UNDEFINED)
            };
            qjs::JS_FreeValue(cx, value);
            qjs::JS_FreeValue(cx, node);
            set
        };
        result = result.and(set);
    }
    // SAFETY: as above.
    result.map(|()| unsafe { reactive::graph(cx) }.has_edits())
}

/// A run of a bound prop: `prev` in, the new value out (kept by the graph).
unsafe extern "C" fn bind_prop_run(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
    magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: three data values (`bind_prop`).
    let (node, name, get) = unsafe { (*data, *data.add(1), *data.add(2)) };
    let prev = arg(argc, argv, 0);
    let next = unsafe { qjs::JS_Call(cx, get, UNDEFINED, 0, ptr::null_mut()) };
    if unsafe { qjs::JS_IsException(next) } {
        return next;
    }
    if let Some(layer) = decode_layer(magic) {
        let p = node_ptr(cx, node);
        let sealed_unlayered = !p.is_null()
            && unsafe { (*p).recycle_flags & (FLAG_LAYERS_SEALED | FLAG_HAS_LAYERS) }
                == FLAG_LAYERS_SEALED;
        if !sealed_unlayered && !p.is_null() {
            let same = unsafe { qjs::JS_IsStrictEqual(cx, prev, next) };
            if same
                && !unsafe { qjs::JS_IsUndefined(prev) }
                && !unsafe { qjs::JS_IsFunction(cx, next) }
            {
                return next;
            }
            let atom = unsafe { qjs::JS_ValueToAtom(cx, name) };
            if atom == 0 {
                unsafe { qjs::JS_FreeValue(cx, next) };
                return qjs::JS_EXCEPTION;
            }
            let set = match unsafe { layered_set_atom(cx, node, p, atom, next, layer) } {
                Ok(true) => Ok(()),
                Ok(false) => {
                    if same && !unsafe { is_followed_atom(cx, dom(cx), atom, next) } {
                        Ok(())
                    } else {
                        with_str(cx, name, |n| apply_prop(cx, node, n, next, prev))
                            .unwrap_or(Err(qjs::JS_EXCEPTION))
                    }
                }
                Err(e) => Err(e),
            };
            unsafe { qjs::JS_FreeAtom(cx, atom) };
            return match set {
                Ok(()) => next,
                Err(e) => {
                    unsafe { qjs::JS_FreeValue(cx, next) };
                    e
                }
            };
        }
    }
    // An unchanged value is set again only when [`followed`], which only
    // a function can be: no other needs the name read.
    // SAFETY: inline checks of live values.
    let same = unsafe { qjs::JS_IsStrictEqual(cx, prev, next) };
    if same && !unsafe { qjs::JS_IsFunction(cx, next) } {
        return next;
    }
    let set = with_str(cx, name, |name| {
        if same && !followed(cx, name, next) {
            Ok(())
        } else {
            apply_prop(cx, node, name, next, prev)
        }
    });
    match set.unwrap_or(Err(qjs::JS_EXCEPTION)) {
        Ok(()) => next,
        Err(e) => {
            unsafe { qjs::JS_FreeValue(cx, next) };
            e
        }
    }
}

/// `spread(node, props, skip?, layerOrFallbacks?)`: every prop of `props` (an
/// object, possibly with getters), followed; but `children`, which the element's
/// own children render, and those `skip` (an object) has as keys, which
/// attributes written after the spread set (the compiler passes them). One
/// effect follows them all, but an element ([`ELEMENT_PROPS`]), which gets its
/// own. When the 4th argument is an object, it holds static fallback values for
/// attributes before the spread; when it is an integer, it selects a precedence
/// layer in `Dom::layers`.
unsafe extern "C" fn spread(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let skip = arg(argc, argv, 2);
    let extra = arg(argc, argv, 3);
    let has_skip = unsafe { qjs::JS_IsObject(skip) };
    let (layer, has_fallbacks) = if argc >= 4 {
        if let Some(l) = parse_layer(cx, extra) {
            (Some(l), false)
        } else if unsafe { qjs::JS_IsObject(extra) } {
            (None, true)
        } else {
            (None, false)
        }
    } else {
        (None, false)
    };
    let mut data = [arg(argc, argv, 0), arg(argc, argv, 1), UNDEFINED, UNDEFINED];
    let mut data_len = 2usize;
    let mut magic = encode_layer(layer) << 2;
    if has_skip {
        data[data_len] = skip;
        data_len += 1;
        magic |= 1;
    }
    if has_fallbacks {
        data[data_len] = extra;
        data_len += 1;
        magic |= 2;
    }
    // SAFETY: the function keeps dups of `data[..data_len]`; [`spread_run`]
    // reads `skip` when magic bit 0 is set and `fallbacks` when bit 1 is set.
    let func = unsafe {
        qjs::JS_NewCFunctionData(
            cx,
            Some(spread_run),
            1,
            magic,
            data_len as c_int,
            data.as_mut_ptr(),
        )
    };
    let r = reactive::render_effect(cx, func);
    unsafe { qjs::JS_FreeValue(cx, r) };
    reactive::finish_value(cx, UNDEFINED)
}

/// A run of a spread: the previous values (an object) in, the new ones
/// out.
unsafe extern "C" fn spread_run(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
    magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: two data values (`spread`), plus optional `skip` (bit 0) and
    // `fallbacks` (bit 1); every value got is freed.
    unsafe {
        let (node, source) = (*data, *data.add(1));
        // A spread that changes (`{...props()}`) is a function returning
        // the props: called here, so the run follows what it reads.
        let called = qjs::JS_IsFunction(cx, source);
        let props = if called {
            let props = qjs::JS_Call(cx, source, UNDEFINED, 0, ptr::null_mut());
            if qjs::JS_IsException(props) {
                return props;
            }
            props
        } else {
            source
        };
        let mut idx = 2usize;
        let skip = if magic & 1 != 0 {
            let v = *data.add(idx);
            idx += 1;
            Some(v)
        } else {
            None
        };
        let mode = if magic & 2 != 0 {
            SpreadMode::Fallbacks(*data.add(idx))
        } else if let Some(layer) = decode_layer(magic >> 2) {
            SpreadMode::Layered(layer)
        } else {
            SpreadMode::Plain
        };
        let next = spread_props(
            cx,
            node,
            source,
            props,
            called,
            skip,
            mode,
            arg(argc, argv, 0),
        );
        if called {
            qjs::JS_FreeValue(cx, props);
        }
        next
    }
}

/// Sets `props`' (borrowed; what the function `source` gave when `called`,
/// else `source`) values on `node` that differ from `prev`'s, and unsets
/// those `prev` had that the props no longer have; returns the new values
/// (an object). An element prop bound on its own has `node` itself there,
/// which no source gives as its own.
///
/// # Safety
///
/// Live values.
#[allow(clippy::too_many_arguments)]
unsafe fn spread_props(
    cx: *mut JsContext,
    node: JsValue,
    source: JsValue,
    props: JsValue,
    called: bool,
    skip: Option<JsValue>,
    mode: SpreadMode,
    prev: JsValue,
) -> JsValue {
    // SAFETY: per the contract; every value got is freed.
    unsafe {
        let next = qjs::JS_NewObject(cx);
        if qjs::JS_IsException(next) {
            return next;
        }
        let p_node = node_ptr(cx, node);
        if matches!(mode, SpreadMode::Layered(Layer::Explicit(_)))
            && (called || qjs::JS_IsProxy(props))
            && !p_node.is_null()
        {
            (*p_node).recycle_flags |= FLAG_HAS_LAYERS;
            dom(cx)
                .layers
                .borrow_mut()
                .entry((*p_node).id)
                .or_default()
                .dynamic_lower = true;
        }
        if !qjs::JS_IsObject(props) {
            if called && let Err(e) = unset_gone(cx, node, p_node, prev, next, mode) {
                qjs::JS_FreeValue(cx, next);
                return e;
            }
            if matches!(mode, SpreadMode::Layered(Layer::TopOnly))
                && !called
                && !qjs::JS_IsObject(prev)
                && !p_node.is_null()
            {
                seal_non_colliding_layers(cx, dom(cx), p_node, props);
            }
            return next;
        }
        let mut tab: *mut qjs::JSPropertyEnum = ptr::null_mut();
        let mut len: u32 = 0;
        // A Proxy's `ownKeys` (or the descriptor reads the enumerable filter
        // makes) can throw: the run fails with it rather than leaving it
        // pending behind a value.
        if qjs::JS_GetOwnPropertyNames(
            cx,
            &mut tab,
            &mut len,
            props,
            (qjs::JS_GPN_STRING_MASK | qjs::JS_GPN_ENUM_ONLY) as c_int,
        ) < 0
        {
            qjs::JS_FreeValue(cx, next);
            return qjs::JS_EXCEPTION;
        }
        let d = dom(cx);
        let layer = match mode {
            SpreadMode::Layered(l) => Some(l),
            SpreadMode::Plain | SpreadMode::Fallbacks(_) => None,
        };
        let effective_mode = match mode {
            SpreadMode::Layered(Layer::TopOnly) => {
                if !p_node.is_null() && ((*p_node).recycle_flags & FLAG_HAS_LAYERS != 0) {
                    SpreadMode::Layered(Layer::TopOnly)
                } else {
                    SpreadMode::Plain
                }
            }
            SpreadMode::Layered(Layer::Explicit(n)) => {
                if !p_node.is_null()
                    && ((*p_node).recycle_flags & (FLAG_LAYERS_SEALED | FLAG_HAS_LAYERS))
                        == FLAG_LAYERS_SEALED
                {
                    SpreadMode::Plain
                } else {
                    if len > 0 && !qjs::JS_IsObject(prev) && !p_node.is_null() {
                        (*p_node).recycle_flags |= FLAG_HAS_LAYERS;
                        d.layers
                            .borrow_mut()
                            .entry((*p_node).id)
                            .or_default()
                            .entries
                            .reserve(len as usize);
                    }
                    SpreadMode::Layered(Layer::Explicit(n))
                }
            }
            other => other,
        };
        // `children` is never read: a getter that builds the content, which
        // the element's own children or the component render (a read here
        // would build it once more on every run, and make this effect track
        // it).
        let children = qjs::JS_NewAtom(cx, c"children".as_ptr());
        let input = input_id(cx, node).map(|id| (id, d.value_atom));
        let elements = d.element_atoms;
        // The element props first left to a binding in this run. Bound at its
        // end, once nothing can fail any more (a failed run's values are
        // dropped, and the next one would bind them again) and what the
        // previous run set there itself is unset (a binding takes it that
        // nothing is).
        let mut unbound = [false; ELEMENT_PROPS.len()];
        let mut failed = None;
        for i in 0..len as usize {
            let atom = (*tab.add(i)).atom;
            if atom == children {
                continue;
            }
            // Nor are left-out keys. Looked up by atom in an object of ours
            // with plain values: the lookup cannot throw.
            if let Some(skip) = skip
                && qjs::JS_GetOwnProperty(cx, ptr::null_mut(), skip, atom) > 0
            {
                continue;
            }
            if let Some((input, value)) = input
                && atom == value
            {
                if let Err(e) = spread_text(cx, node, input, props, prev, next, layer) {
                    failed = Some(e);
                    break;
                }
                continue;
            }
            // An element is left to a binding of its own. Not one a function
            // gives as a plain value: that is of this call of it, as the
            // handlers beside it are, and the binding would call it again.
            if let Some(element) = elements.iter().position(|&a| a == atom) {
                if is_marked(cx, prev, atom, node) {
                    if qjs::JS_SetProperty(cx, next, atom, qjs::JS_DupValue(cx, node)) < 0 {
                        failed = Some(qjs::JS_EXCEPTION);
                        break;
                    }
                    continue;
                }
                let own = if called {
                    is_getter(cx, props, atom)
                } else {
                    Ok(true)
                };
                match own {
                    Ok(true) => {
                        unbound[element] = true;
                        continue;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        failed = Some(e);
                        break;
                    }
                }
            }
            let v = qjs::JS_GetProperty(cx, props, atom);
            if qjs::JS_IsException(v) {
                failed = Some(v);
                break;
            }
            let old = if qjs::JS_IsObject(prev) {
                qjs::JS_GetProperty(cx, prev, atom)
            } else {
                UNDEFINED
            };
            if qjs::JS_IsException(old) {
                qjs::JS_FreeValue(cx, v);
                failed = Some(old);
                break;
            }
            let r = match effective_mode {
                SpreadMode::Layered(l) if !p_node.is_null() => {
                    match layered_set_atom(cx, node, p_node, atom, v, l) {
                        Ok(true) => Ok(()),
                        Ok(false) => {
                            let same = qjs::JS_IsStrictEqual(cx, old, v);
                            if same && !is_followed_atom(cx, d, atom, v) {
                                Ok(())
                            } else {
                                with_atom_str(cx, atom, |name| apply_prop(cx, node, name, v, old))
                                    .unwrap_or(Err(qjs::JS_EXCEPTION))
                            }
                        }
                        Err(e) => Err(e),
                    }
                }
                SpreadMode::Fallbacks(fb) if qjs::JS_IsUndefined(v) => {
                    apply_fallback_undefined(cx, d, node, atom, fb, old)
                }
                _ => {
                    // An unchanged value is set again only when [`followed`],
                    // which only a function can be: no other needs its name made.
                    let same = qjs::JS_IsStrictEqual(cx, old, v);
                    if same && !qjs::JS_IsFunction(cx, v) {
                        Ok(())
                    } else {
                        with_atom_str(cx, atom, |name| {
                            if same && !followed(cx, name, v) {
                                Ok(())
                            } else {
                                apply_prop(cx, node, name, v, old)
                            }
                        })
                        .unwrap_or(Err(qjs::JS_EXCEPTION))
                    }
                }
            };
            qjs::JS_FreeValue(cx, old);
            if let Err(e) = r {
                qjs::JS_FreeValue(cx, v);
                failed = Some(e);
                break;
            }
            // Takes `v`; a setter inherited from `Object.prototype` can
            // throw.
            if qjs::JS_SetProperty(cx, next, atom, v) < 0 {
                failed = Some(qjs::JS_EXCEPTION);
                break;
            }
        }
        qjs::JS_FreeAtom(cx, children);
        qjs::JS_FreePropertyEnum(cx, tab, len);
        // What a function or a Proxy gives can lose keys between runs (an
        // object's keys stay): those it no longer has are unset.
        if failed.is_none()
            && (called || qjs::JS_IsProxy(props))
            && let Err(e) = unset_gone(cx, node, p_node, prev, next, mode)
        {
            failed = Some(e);
        }
        for (i, name) in ELEMENT_PROPS.iter().enumerate() {
            if !unbound[i] || failed.is_some() {
                continue;
            }
            if qjs::JS_SetProperty(cx, next, elements[i], qjs::JS_DupValue(cx, node)) < 0 {
                failed = Some(qjs::JS_EXCEPTION);
            } else if let Err(e) = bind_element_at(cx, node, name, source, layer) {
                failed = Some(e);
            }
        }
        if failed.is_none()
            && matches!(mode, SpreadMode::Layered(Layer::TopOnly))
            && !called
            && !qjs::JS_IsProxy(props)
            && !qjs::JS_IsObject(prev)
            && !p_node.is_null()
        {
            seal_non_colliding_layers(cx, d, p_node, props);
        }
        match failed {
            Some(e) => {
                qjs::JS_FreeValue(cx, next);
                e
            }
            None => next,
        }
    }
}

/// Prunes non-colliding entries from `Dom::layers` once a static, non-Proxy
/// topmost spread has mounted with no dynamic lower spreads, and marks the
/// node with [`FLAG_LAYERS_SEALED`]. Any key owned by a single lower layer and
/// absent from `props` can never be shadowed, so subsequent updates take the
/// unlayered fast path with zero `Dom::layers` overhead.
unsafe fn seal_non_colliding_layers(cx: *mut JsContext, d: &Dom, p: *mut NodeData, props: JsValue) {
    // SAFETY: live `NodeData` on the JS thread.
    let (id, flags) = unsafe { ((*p).id, (*p).recycle_flags) };
    if flags & FLAG_LAYERS_SEALED != 0 {
        return;
    }
    if flags & FLAG_HAS_LAYERS == 0 {
        unsafe { (*p).recycle_flags = flags | FLAG_LAYERS_SEALED };
        return;
    }
    let is_obj = unsafe { qjs::JS_IsObject(props) };
    let mut map = d.layers.borrow_mut();
    let Some(layers) = map.get_mut(&id) else {
        unsafe { (*p).recycle_flags = (flags & !FLAG_HAS_LAYERS) | FLAG_LAYERS_SEALED };
        return;
    };
    if layers.dynamic_lower {
        return;
    }
    let mut i = 0;
    while i < layers.entries.len() {
        let atom = layers.entries[i].atom;
        let count = layers.entries.iter().filter(|e| e.atom == atom).count();
        let in_props =
            is_obj && unsafe { qjs::JS_GetOwnProperty(cx, ptr::null_mut(), props, atom) } > 0;
        if count == 1 && !in_props {
            let removed = layers.entries.swap_remove(i);
            // SAFETY: owned atom and value from `LayerEntry`.
            unsafe {
                qjs::JS_FreeAtom(cx, removed.atom);
                qjs::JS_FreeValue(cx, removed.value);
            }
        } else {
            i += 1;
        }
    }
    if layers.entries.is_empty() {
        map.remove(&id);
        unsafe { (*p).recycle_flags = (flags & !FLAG_HAS_LAYERS) | FLAG_LAYERS_SEALED };
    } else {
        unsafe { (*p).recycle_flags = flags | FLAG_LAYERS_SEALED };
    }
}

/// Cold helper for a static-fallback spread receiving `undefined` for `atom`:
/// restores `fallbacks[atom]` when previously overridden, skips on initial
/// mount, or unsets normally when `atom` is not in `fallbacks`.
#[cold]
unsafe fn apply_fallback_undefined(
    cx: *mut JsContext,
    d: &Dom,
    node: JsValue,
    atom: qjs::JSAtom,
    fb: JsValue,
    old: JsValue,
) -> Result<(), JsValue> {
    unsafe {
        if qjs::JS_GetOwnProperty(cx, ptr::null_mut(), fb, atom) > 0 {
            if qjs::JS_IsUndefined(old) {
                return Ok(());
            }
            let fb_val = qjs::JS_GetProperty(cx, fb, atom);
            if qjs::JS_IsException(fb_val) {
                return Err(fb_val);
            }
            let r = if qjs::JS_IsStrictEqual(cx, old, fb_val)
                && !is_followed_atom(cx, d, atom, fb_val)
            {
                Ok(())
            } else {
                with_atom_str(cx, atom, |name| apply_prop(cx, node, name, fb_val, old))
                    .unwrap_or(Err(qjs::JS_EXCEPTION))
            };
            qjs::JS_FreeValue(cx, fb_val);
            r
        } else if qjs::JS_IsUndefined(old) {
            Ok(())
        } else {
            with_atom_str(cx, atom, |name| apply_prop(cx, node, name, UNDEFINED, old))
                .unwrap_or(Err(qjs::JS_EXCEPTION))
        }
    }
}

/// The `value` of `props` (borrowed), the text of input `input` (`node`), for
/// a run of a spread that had `prev`'s values (an object of ours, or nothing)
/// and gives `next`'s (ours). An effect of its own follows it, as it follows
/// one written as an attribute: what the other props read has no part in the
/// text, which goes over what the user types when what it reads is written
/// ([`edited`]). The effect goes with the run, so the text it gave last is
/// kept in `next`, for the next run to compare.
///
/// # Safety
///
/// Live values.
unsafe fn spread_text(
    cx: *mut JsContext,
    node: JsValue,
    input: NodeId,
    props: JsValue,
    prev: JsValue,
    next: JsValue,
    layer: Option<Layer>,
) -> Result<(), JsValue> {
    // SAFETY: per the contract; `prev` and `next` hold plain values, so
    // reading them cannot throw; what is read is freed or taken, and the
    // function keeps dups of `data`.
    unsafe {
        let last = if qjs::JS_IsObject(prev) {
            qjs::JS_GetPropertyStr(cx, prev, c"value".as_ptr())
        } else {
            UNDEFINED
        };
        if qjs::JS_SetPropertyStr(cx, next, c"value".as_ptr(), qjs::JS_DupValue(cx, last)) < 0 {
            qjs::JS_FreeValue(cx, last);
            return Err(qjs::JS_EXCEPTION);
        }
        let mut data = [node, props, next];
        let func = qjs::JS_NewCFunctionData(
            cx,
            Some(spread_text_run),
            1,
            encode_layer(layer),
            3,
            data.as_mut_ptr(),
        );
        let effect = reactive::render_effect_node(cx, func);
        let text = qjs::JS_GetPropertyStr(cx, next, c"value".as_ptr());
        let same = qjs::JS_IsStrictEqual(cx, last, text);
        qjs::JS_FreeValue(cx, text);
        qjs::JS_FreeValue(cx, last);
        keep_text(cx, input, text_binding(cx, effect), same);
        Ok(())
    }
}

/// A run of [`spread_text`]'s effect: the text out (kept by the graph).
unsafe extern "C" fn spread_text_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: three data values (`spread_text`); every value got is freed or
    // taken.
    unsafe {
        let (node, props, next) = (*data, *data.add(1), *data.add(2));
        let text = qjs::JS_GetPropertyStr(cx, props, c"value".as_ptr());
        if qjs::JS_IsException(text) {
            return text;
        }
        let last = qjs::JS_GetPropertyStr(cx, next, c"value".as_ptr());
        let set = if let Some(layer) = decode_layer(magic) {
            let p = node_ptr(cx, node);
            let value_atom = dom(cx).value_atom;
            let handled = if p.is_null() {
                Ok(false)
            } else {
                layered_set_atom(cx, node, p, value_atom, text, layer)
            };
            match handled {
                Ok(true) => Ok(()),
                Ok(false) => {
                    if qjs::JS_IsStrictEqual(cx, last, text) {
                        Ok(())
                    } else {
                        apply_prop(cx, node, "value", text, last)
                    }
                }
                Err(e) => Err(e),
            }
        } else if qjs::JS_IsStrictEqual(cx, last, text) {
            Ok(())
        } else {
            apply_prop(cx, node, "value", text, last)
        };
        qjs::JS_FreeValue(cx, last);
        let kept = set.and_then(|()| {
            let kept =
                qjs::JS_SetPropertyStr(cx, next, c"value".as_ptr(), qjs::JS_DupValue(cx, text));
            if kept < 0 {
                Err(qjs::JS_EXCEPTION)
            } else {
                Ok(())
            }
        });
        match kept {
            Ok(()) => text,
            Err(e) => {
                qjs::JS_FreeValue(cx, text);
                e
            }
        }
    }
}

/// Whether `kept` (a spread's values, ours, or nothing) has `node` itself
/// for prop `atom`: the mark of an element prop bound on its own.
///
/// # Safety
///
/// Live values and atom.
unsafe fn is_marked(cx: *mut JsContext, kept: JsValue, atom: qjs::JSAtom, node: JsValue) -> bool {
    // SAFETY: per the contract; what is read is freed.
    unsafe {
        if !qjs::JS_IsObject(kept) {
            return false;
        }
        let v = qjs::JS_GetProperty(cx, kept, atom);
        let marked = qjs::JS_IsStrictEqual(cx, v, node);
        qjs::JS_FreeValue(cx, v);
        marked
    }
}

/// Whether `props` (borrowed, an object) have `atom` as a getter of their
/// own; `Err` (an exception pending) when a Proxy's trap threw.
///
/// # Safety
///
/// Live values and atom.
unsafe fn is_getter(
    cx: *mut JsContext,
    props: JsValue,
    atom: qjs::JSAtom,
) -> Result<bool, JsValue> {
    // SAFETY: per the contract; descriptor values are freed.
    unsafe {
        let mut desc = qjs::JSPropertyDescriptor {
            flags: 0,
            value: UNDEFINED,
            getter: UNDEFINED,
            setter: UNDEFINED,
        };
        // Below zero the descriptor was not filled in: nothing to free.
        match qjs::JS_GetOwnProperty(cx, &mut desc, props, atom) {
            r if r < 0 => return Err(qjs::JS_EXCEPTION),
            0 => return Ok(false),
            _ => {}
        }
        qjs::JS_FreeValue(cx, desc.value);
        qjs::JS_FreeValue(cx, desc.getter);
        qjs::JS_FreeValue(cx, desc.setter);
        Ok(desc.flags & ACCESSOR != 0)
    }
}

/// Unsets on `node` the props a spread's previous run set (`prev`, an
/// object of ours, or nothing) that its new run (`next`, ours) did not. An
/// element prop bound on its own stays bound: its binding reads that it is
/// gone.
///
/// # Safety
///
/// Live values.
unsafe fn unset_gone(
    cx: *mut JsContext,
    node: JsValue,
    p_node: *mut NodeData,
    prev: JsValue,
    next: JsValue,
    mode: SpreadMode,
) -> Result<(), JsValue> {
    // SAFETY: per the contract; `prev` and `next` hold plain values, so
    // listing and reading them cannot throw; what is read is freed.
    unsafe {
        if !qjs::JS_IsObject(prev) {
            return Ok(());
        }
        let mut tab: *mut qjs::JSPropertyEnum = ptr::null_mut();
        let mut len: u32 = 0;
        if qjs::JS_GetOwnPropertyNames(
            cx,
            &mut tab,
            &mut len,
            prev,
            qjs::JS_GPN_STRING_MASK as c_int,
        ) < 0
        {
            return Err(qjs::JS_EXCEPTION);
        }
        let d = dom(cx);
        let mut r = Ok(());
        for i in 0..len as usize {
            let atom = (*tab.add(i)).atom;
            if qjs::JS_GetOwnProperty(cx, ptr::null_mut(), next, atom) > 0 {
                continue;
            }
            let old = qjs::JS_GetProperty(cx, prev, atom);
            if qjs::JS_IsStrictEqual(cx, old, node) {
                if qjs::JS_SetProperty(cx, next, atom, qjs::JS_DupValue(cx, old)) < 0 {
                    r = Err(qjs::JS_EXCEPTION);
                }
            } else {
                match mode {
                    SpreadMode::Layered(layer) if !p_node.is_null() => {
                        match layered_unset_atom(cx, node, p_node, atom, layer) {
                            Ok(true) => {}
                            Ok(false) if qjs::JS_IsUndefined(old) => {}
                            Ok(false) => {
                                r = with_atom_str(cx, atom, |name| {
                                    apply_prop(cx, node, name, UNDEFINED, old)
                                })
                                .unwrap_or(Err(qjs::JS_EXCEPTION));
                            }
                            Err(e) => r = Err(e),
                        }
                    }
                    SpreadMode::Fallbacks(fb) if !qjs::JS_IsUndefined(old) => {
                        r = apply_fallback_undefined(cx, d, node, atom, fb, old);
                    }
                    _ if !qjs::JS_IsUndefined(old) => {
                        r = with_atom_str(cx, atom, |name| {
                            apply_prop(cx, node, name, UNDEFINED, old)
                        })
                        .unwrap_or(Err(qjs::JS_EXCEPTION));
                    }
                    _ => {}
                }
            }
            qjs::JS_FreeValue(cx, old);
            if r.is_err() {
                break;
            }
        }
        qjs::JS_FreePropertyEnum(cx, tab, len);
        r
    }
}

// --- Children -------------------------------------------------------------------

/// What a child value renders as.
enum Item {
    Node(JsValue),
    Text(String),
}

/// Context passed through [`resolve_with_mount`] when resolving directly for
/// a [`ShownData`] slot, so an `<Each>` inside a sibling array can record its
/// direct mount offset for O(1) in-place lazy row replacement.
struct EachResolve {
    parent: NodeId,
    shown: JsValue,
    /// `EachData` pointers already visited in this resolve pass (detecting the
    /// same `<Each>` shown twice in one slot).
    seen: Vec<usize>,
}

/// Collects what `value` (borrowed) renders as into `out` (node values
/// borrowed from `keep`, which owns what calls returned). Functions are
/// called (tracked by the running computation).
fn resolve(
    cx: *mut JsContext,
    value: JsValue,
    out: &mut Vec<Item>,
    keep: &mut Vec<JsValue>,
    depth: u32,
) -> Result<(), JsValue> {
    resolve_within(cx, value, out, keep, depth, &mut { MAX_ARRAY_ITEMS }, None)
}

/// [`resolve`] recording direct `<Each>` mounts into `mount`.
fn resolve_with_mount(
    cx: *mut JsContext,
    value: JsValue,
    out: &mut Vec<Item>,
    keep: &mut Vec<JsValue>,
    depth: u32,
    mount: &mut EachResolve,
) -> Result<(), JsValue> {
    resolve_within(
        cx,
        value,
        out,
        keep,
        depth,
        &mut { MAX_ARRAY_ITEMS },
        Some(mount),
    )
}

/// [`resolve`] with `budget` array items left to read.
fn resolve_within(
    cx: *mut JsContext,
    value: JsValue,
    out: &mut Vec<Item>,
    keep: &mut Vec<JsValue>,
    depth: u32,
    budget: &mut u32,
    mut mount: Option<&mut EachResolve>,
) -> Result<(), JsValue> {
    if depth > MAX_DEPTH {
        return Err(throw_type(cx, "nsh: children nested too deeply"));
    }
    // SAFETY: inline tag checks and reads of live values; returned values
    // are kept in `keep` (freed by the caller).
    unsafe {
        let tag = qjs::JS_VALUE_GET_TAG(value);
        if tag == qjs::JS_TAG_UNDEFINED || tag == qjs::JS_TAG_NULL || tag == qjs::JS_TAG_BOOL {
            return Ok(());
        }
        if qjs::JS_IsString(value) || qjs::JS_IsNumber(value) || tag == qjs::JS_TAG_BIG_INT {
            let Some(s) = to_string(cx, value) else {
                return Err(qjs::JS_EXCEPTION);
            };
            out.push(Item::Text(s));
            return Ok(());
        }
        if !node_ptr(cx, value).is_null() {
            out.push(Item::Node(value));
            return Ok(());
        }
        if !each_handle(cx, value).is_null() {
            return resolve_each(cx, value, out, keep, depth, budget, mount);
        }
        if qjs::JS_IsFunction(cx, value) {
            let r = qjs::JS_Call(cx, value, UNDEFINED, 0, ptr::null_mut());
            if qjs::JS_IsException(r) {
                return Err(r);
            }
            keep.push(r);
            return resolve_within(cx, r, out, keep, depth + 1, budget, mount);
        }
        if qjs::JS_IsArray(value) {
            let Some(len) = take_len(cx, value, budget) else {
                return Err(qjs::JS_EXCEPTION);
            };
            for i in 0..len {
                let item = qjs::JS_GetPropertyUint32(cx, value, i);
                if qjs::JS_IsException(item) {
                    return Err(item);
                }
                keep.push(item);
                resolve_within(cx, item, out, keep, depth + 1, budget, mount.as_deref_mut())?;
            }
            return Ok(());
        }
    }
    dom(cx)
        .shared
        .warnings
        .borrow_mut()
        .warn("a child that is not an element, text, array or function is not rendered".into());
    Ok(())
}

/// Resolves an `Each` handle directly from Rust without constructing an
/// intermediate JS Array.
fn resolve_each(
    cx: *mut JsContext,
    each_val: JsValue,
    out: &mut Vec<Item>,
    keep: &mut Vec<JsValue>,
    depth: u32,
    budget: &mut u32,
    mount: Option<&mut EachResolve>,
) -> Result<(), JsValue> {
    let Some(rows_obj) = subscribe_each(cx, each_val)? else {
        return Ok(());
    };
    let p = each_data(cx, rows_obj);
    if p.is_null() {
        unsafe { qjs::JS_FreeValue(cx, rows_obj) };
        return Ok(());
    }
    match mount {
        Some(ctx) if ctx.parent != DETACHED => {
            let key = p as usize;
            if ctx.seen.contains(&key) {
                mark_each_shared(cx, p);
            } else {
                ctx.seen.push(key);
                set_each_direct_mount(cx, p, ctx.parent, ctx.shown, out.len());
            }
        }
        _ => mark_each_shared(cx, p),
    }
    // Snapshot row outputs before recursing: a non-node row or a later sibling
    // function could mutate `(*p).rows`.
    let outputs: Vec<JsValue> = unsafe {
        (*p).rows
            .iter()
            .map(|r| qjs::JS_DupValue(cx, r.output))
            .collect()
    };
    unsafe { qjs::JS_FreeValue(cx, rows_obj) };
    out.reserve(outputs.len());
    keep.reserve(outputs.len());
    for item in outputs {
        keep.push(item);
        if !node_ptr(cx, item).is_null() {
            out.push(Item::Node(item));
        } else {
            resolve_within(cx, item, out, keep, depth + 1, budget, None)?;
        }
    }
    Ok(())
}

/// Turns items into node values (owned): text becomes new text nodes,
/// except a lone text over a lone text node `reuse`, which is updated.
fn materialize(
    cx: *mut JsContext,
    items: Vec<Item>,
    reuse: Option<JsValue>,
) -> Result<Vec<JsValue>, JsValue> {
    let reuse = reuse.filter(|&n| {
        let p = node_ptr(cx, n);
        // SAFETY: live node data.
        !p.is_null() && unsafe { (*p).text }
    });
    if let (Some(node), [Item::Text(_)]) = (reuse, items.as_slice()) {
        let Some(Item::Text(text)) = items.into_iter().next() else {
            unreachable!()
        };
        let p = node_ptr(cx, node);
        let d = dom(cx);
        // SAFETY: a live text node's data.
        let id = unsafe {
            let id = (*p).id;
            if (*p).recycle_flags & FLAG_TRACKS != 0 {
                if text.len() <= MAX_TRACKED_STR {
                    (*p).recycle_flags |= FLAG_HAS_META;
                    d.recycle_meta
                        .borrow_mut()
                        .insert(id, RecycleMeta::Text(text.clone().into()));
                } else if (*p).recycle_flags & FLAG_HAS_META != 0 {
                    (*p).recycle_flags &= !FLAG_HAS_META;
                    d.recycle_meta.borrow_mut().remove(&id);
                }
            }
            id
        };
        d.push(cx, Op::SetText { id, text })?;
        return Ok(vec![unsafe { qjs::JS_DupValue(cx, node) }]);
    }
    let mut nodes = Vec::with_capacity(items.len());
    for item in items {
        match item {
            // SAFETY: a dup of a live node.
            Item::Node(v) => nodes.push(unsafe { qjs::JS_DupValue(cx, v) }),
            Item::Text(text) => match text_node(cx, text) {
                Ok(v) => nodes.push(v),
                Err(e) => {
                    free_values(cx, nodes);
                    return Err(e);
                }
            },
        }
    }
    Ok(nodes)
}

fn free_values(cx: *mut JsContext, values: Vec<JsValue>) {
    for v in values {
        // SAFETY: owned values.
        unsafe { qjs::JS_FreeValue(cx, v) };
    }
}

/// Whether `value` holds a function (directly or in nested arrays): its
/// children change over time.
fn is_dynamic(cx: *mut JsContext, value: JsValue, depth: u32) -> bool {
    is_dynamic_within(cx, value, depth, &mut { MAX_ARRAY_ITEMS })
}

/// [`is_dynamic`] with `budget` array items left to read.
fn is_dynamic_within(cx: *mut JsContext, value: JsValue, depth: u32, budget: &mut u32) -> bool {
    // SAFETY: inline checks and reads of live values, each freed.
    unsafe {
        if qjs::JS_IsFunction(cx, value) {
            return true;
        }
        if depth > MAX_DEPTH || !qjs::JS_IsArray(value) {
            return false;
        }
        // Too long (or a throwing length): not dynamic; rendering it
        // reports the error.
        let Some(len) = take_len(cx, value, budget) else {
            qjs::JS_FreeValue(cx, qjs::JS_GetException(cx));
            return false;
        };
        for i in 0..len {
            let item = qjs::JS_GetPropertyUint32(cx, value, i);
            let dynamic = is_dynamic_within(cx, item, depth + 1, budget);
            qjs::JS_FreeValue(cx, item);
            if dynamic {
                return true;
            }
        }
    }
    false
}

/// The nodes a dynamic insert currently shows in its parent (owned).
/// Kept in Rust rather than a QuickJS Array so every update avoids `own_items`
/// and `set_shown` FFI round-trips.
struct ShownData {
    nodes: Vec<JsValue>,
}

unsafe extern "C" fn shown_finalize(rt: *mut qjs::JSRuntime, obj: JsValue) {
    // SAFETY: the opaque of a shown object is its boxed data.
    let p = unsafe { qjs::JS_GetOpaque(obj, qjs::JS_GetClassID(obj)) } as *mut ShownData;
    if p.is_null() {
        return;
    }
    let data = unsafe { Box::from_raw(p) };
    for v in data.nodes {
        // SAFETY: values the shown list owned.
        unsafe { qjs::JS_FreeValueRT(rt, v) };
    }
}

unsafe extern "C" fn shown_mark(rt: *mut qjs::JSRuntime, obj: JsValue, mark: qjs::JS_MarkFunc) {
    // SAFETY: as in the finalizer; marking reads only.
    let p = unsafe { qjs::JS_GetOpaque(obj, qjs::JS_GetClassID(obj)) } as *const ShownData;
    if p.is_null() {
        return;
    }
    let data = unsafe { &*p };
    for &v in &data.nodes {
        unsafe { qjs::JS_MarkValue(rt, v, mark) };
    }
}

fn new_shown(cx: *mut JsContext) -> JsValue {
    // SAFETY: a registered class owning its boxed data.
    unsafe {
        let obj = qjs::JS_NewObjectClass(cx, dom(cx).classes.shown as _);
        if qjs::JS_IsException(obj) {
            return obj;
        }
        qjs::JS_SetOpaque(
            obj,
            Box::into_raw(Box::new(ShownData { nodes: Vec::new() })) as *mut c_void,
        );
        obj
    }
}

#[inline]
fn shown_data(cx: *mut JsContext, shown: JsValue) -> *mut ShownData {
    // SAFETY: reads the opaque pointer only for objects of the shown class.
    unsafe { qjs::JS_GetOpaque(shown, dom(cx).classes.shown) as *mut ShownData }
}

/// Inserts `value` (borrowed) into `parent` before `marker`: once for a
/// static value, kept up to date by a render effect for a dynamic one.
fn insert_value(
    cx: *mut JsContext,
    parent: JsValue,
    value: JsValue,
    marker: Option<JsValue>,
) -> Result<(), JsValue> {
    if !each_handle(cx, value).is_null() || is_dynamic(cx, value, 0) {
        return insert_dynamic(cx, parent, value, marker, new_shown(cx));
    }
    let mut items = Vec::new();
    let mut keep = Vec::new();
    let resolved = resolve(cx, value, &mut items, &mut keep, 0);
    let result = resolved.and_then(|()| {
        let nodes = materialize(cx, items, None)?;
        let mut result = Ok(());
        for &n in &nodes {
            result = insert_before(cx, parent, n, marker);
            if result.is_err() {
                break;
            }
        }
        free_values(cx, nodes);
        result
    });
    free_values(cx, keep);
    result
}

/// [`insert_value`] of what changes over time: an `<Each>`, a function or an
/// array holding one. `shown` (owned) holds what the insert shows now, which
/// its effects update.
fn insert_dynamic(
    cx: *mut JsContext,
    parent: JsValue,
    value: JsValue,
    marker: Option<JsValue>,
    shown: JsValue,
) -> Result<(), JsValue> {
    let marker = marker.unwrap_or(UNDEFINED);
    let r = if !each_handle(cx, value).is_null() {
        insert_effect(cx, insert_each_run, [parent, marker, value, shown])
    } else if unsafe { qjs::JS_IsFunction(cx, value) } {
        insert_effect(cx, insert_run, [parent, marker, value, shown])
    } else {
        insert_items(cx, parent, marker, value, shown)
    };
    unsafe { qjs::JS_FreeValue(cx, shown) };
    r?;
    // A throw in the effect is the round's error.
    let r = reactive::finish_value(cx, UNDEFINED);
    if unsafe { qjs::JS_IsException(r) } {
        Err(r)
    } else {
        Ok(())
    }
}

/// Shows `value` in `parent`, a render slot's holder, in place of all its
/// children. A node that is there already (the app keeps its elements) stays:
/// taken out and put back, it would lose its focus and a finger on it. What
/// goes is as [`detach_children_deferred`] leaves it.
pub(crate) fn replace_children(
    cx: *mut JsContext,
    parent: JsValue,
    value: JsValue,
    old: &mut Vec<JsValue>,
    terminated: &mut Option<Box<crate::touch::Terminated>>,
) -> Result<(), JsValue> {
    let p = node_ptr(cx, parent);
    if !each_handle(cx, value).is_null() || is_dynamic(cx, value, 0) {
        let shown = new_shown(cx);
        let sp = shown_data(cx, shown);
        if !sp.is_null() {
            // SAFETY: new shown data, which owns the children's dups.
            unsafe { (*sp).nodes = dup_children(cx, p) };
        }
        return insert_dynamic(cx, parent, value, None, shown);
    }
    let mut items = Vec::new();
    let mut keep = Vec::new();
    let result = resolve(cx, value, &mut items, &mut keep, 0).and_then(|()| {
        let stays = items.iter().any(|item| match item {
            // SAFETY: a live node's data.
            Item::Node(v) => unsafe { (*node_ptr(cx, *v)).parent_ptr == p },
            Item::Text(_) => false,
        });
        if !stays {
            *old = detach_children_deferred(cx, parent, terminated)?;
        }
        let nodes = materialize(cx, items, None)?;
        let result = if stays {
            let shown = dup_children(cx, p);
            let result = reconcile(cx, parent, &shown, &nodes, None, terminated);
            if terminated.is_some() {
                *old = shown;
            } else {
                free_values(cx, shown);
            }
            result
        } else {
            (nodes.iter()).try_for_each(|&n| insert_before(cx, parent, n, None))
        };
        free_values(cx, nodes);
        result
    });
    free_values(cx, keep);
    result
}

/// The text node that is all `parent` shows, if it is one (owned).
pub(crate) fn lone_text(cx: *mut JsContext, parent: JsValue) -> Option<JsValue> {
    let p = node_ptr(cx, parent);
    // SAFETY: live node data; the child's object is dup'ed.
    unsafe {
        let child = p.as_ref()?.first_child;
        let only = !child.is_null() && (*child).text && (*child).next_sibling.is_null();
        if !only {
            return None;
        }
        if (*child).recycle_flags & (FLAG_TRACKS | FLAG_HAS_META | FLAG_ADOPTED) != 0 {
            purge_node_subtree_meta(dom(cx), child);
        }
        Some(qjs::JS_DupValue(cx, (*child).object))
    }
}

/// Shows `value` in `parent` in place of its [`lone_text`] `node`, which
/// takes the new text if `value` is one.
pub(crate) fn update_lone_text(
    cx: *mut JsContext,
    parent: JsValue,
    node: JsValue,
    value: JsValue,
) -> Result<(), JsValue> {
    // SAFETY: inline tag checks on borrowed `value`.
    let tag = unsafe { qjs::JS_VALUE_GET_TAG(value) };
    let is_primitive_text =
        unsafe { qjs::JS_IsString(value) || qjs::JS_IsNumber(value) || tag == qjs::JS_TAG_BIG_INT };
    let pp = node_ptr(cx, parent);
    let p = node_ptr(cx, node);
    // SAFETY: `p` and `pp` are live `NodeData` pointers when non-null.
    let still_child = !p.is_null() && !pp.is_null() && unsafe { (*p).parent_ptr == pp };
    if is_primitive_text && still_child && unsafe { (*p).text } {
        let Some(text) = to_string(cx, value) else {
            return Err(qjs::JS_EXCEPTION);
        };
        let id = unsafe { (*p).id };
        return dom(cx).push(cx, Op::SetText { id, text });
    }
    if still_child {
        remove_child(cx, parent, node)?;
    }
    insert_value_at(cx, parent, value, None)
}

/// A render effect of an insert running `run` with `data` (borrowed:
/// the parent, the marker, the value and the [`ShownData`] of the nodes shown).
fn insert_effect(
    cx: *mut JsContext,
    run: unsafe extern "C" fn(
        *mut JsContext,
        JsValue,
        c_int,
        *mut JsValue,
        c_int,
        *mut JsValue,
    ) -> JsValue,
    mut data: [JsValue; 4],
) -> Result<(), JsValue> {
    // SAFETY: the function keeps dups of `data`.
    let func = unsafe { qjs::JS_NewCFunctionData(cx, Some(run), 0, 0, 4, data.as_mut_ptr()) };
    if unsafe { qjs::JS_IsException(func) } {
        return Err(func);
    }
    let r = reactive::render_effect(cx, func);
    unsafe { qjs::JS_FreeValue(cx, r) };
    Ok(())
}

/// The insert of an array holding functions (`items`, borrowed): each
/// function gets a memo of its own, so a change in one runs only that one
/// and the others' nodes stay (not made again), and one render effect
/// shows them all. A function alone in it is inserted as it would be
/// outside an array ([`insert_run`]).
fn insert_items(
    cx: *mut JsContext,
    parent: JsValue,
    marker: JsValue,
    items: JsValue,
    shown: JsValue,
) -> Result<(), JsValue> {
    if let Some(func) = lone_function(cx, items) {
        let r = insert_effect(cx, insert_run, [parent, marker, func, shown]);
        unsafe { qjs::JS_FreeValue(cx, func) };
        return r;
    }
    let memos = memoize_run(cx, items);
    let r = insert_effect(
        cx,
        insert_items_run,
        [parent, marker, memos.unwrap_or(items), shown],
    );
    if let Some(memos) = memos {
        unsafe { qjs::JS_FreeValue(cx, memos) };
    }
    r
}

/// The function (owned) that is all array `items` holds, in arrays of its
/// own or not: what a component gives that shows only its children
/// (`<>{props.children}</>`). The effect of an array would call the
/// functions of an array it gives itself, and so make them all again when
/// any one changes. Not an `<Each>`, whose rows the array's effect shows.
fn lone_function(cx: *mut JsContext, items: JsValue) -> Option<JsValue> {
    // SAFETY: reads of live values; `at` is owned.
    unsafe {
        let mut at = qjs::JS_DupValue(cx, items);
        for _ in 0..=MAX_DEPTH {
            if qjs::JS_IsFunction(cx, at)
                && node_ptr(cx, at).is_null()
                && each_handle(cx, at).is_null()
            {
                return Some(at);
            }
            let mut len: i64 = 0;
            if !qjs::JS_IsArray(at) || qjs::JS_GetLength(cx, at, &mut len) != 0 || len != 1 {
                break;
            }
            let only = qjs::JS_GetPropertyUint32(cx, at, 0);
            qjs::JS_FreeValue(cx, at);
            at = only;
        }
        qjs::JS_FreeValue(cx, at);
        // What reading it threw, if anything: rendering it reports that.
        qjs::JS_FreeValue(cx, qjs::JS_GetException(cx));
    }
    None
}

/// Whether `v` is a function that [`memoize_run`] should wrap in an
/// `item_memo`: an `EachRows` whose rows are static nodes is already backed by
/// its own `rows_memo` and resolves directly from Rust without a JS Array.
fn needs_item_memo(cx: *mut JsContext, v: JsValue) -> bool {
    if unsafe { !qjs::JS_IsFunction(cx, v) } || !node_ptr(cx, v).is_null() {
        return false;
    }
    let hp = each_handle(cx, v);
    if !hp.is_null() {
        // SAFETY: live handle; `rows` is owned by `hp`.
        let ep = each_data(cx, unsafe { (*hp).rows });
        return !ep.is_null() && each_has_dynamic_row(cx, ep);
    }
    true
}

/// For an array of children holding functions, a copy with a memo for each
/// function (owned), made under the running owner; `None` otherwise.
fn memoize_run(cx: *mut JsContext, value: JsValue) -> Option<JsValue> {
    // One function has no sibling to keep: what shows the array calls it.
    memoize_items(cx, value, 2)
}

/// [`memoize_run`] of an array of at least `min` items. The functions of
/// the arrays in it (a component that returns a fragment gives one) get
/// memos too: one effect shows them all, so a function left as it is there
/// would run again, and make its nodes again, when any other one changes.
fn memoize_items(cx: *mut JsContext, value: JsValue, min: usize) -> Option<JsValue> {
    match memoize_within(cx, value, min, 0, &mut { MAX_ARRAY_ITEMS }) {
        Ok(memos) => memos,
        Err(()) => {
            // Left as it is, and rendering it reports the error.
            // SAFETY: frees the pending exception, if any.
            unsafe { qjs::JS_FreeValue(cx, qjs::JS_GetException(cx)) };
            None
        }
    }
}

/// [`memoize_items`] with `budget` array items left to read; `Err` when the
/// arrays are too long or too deep to render.
fn memoize_within(
    cx: *mut JsContext,
    value: JsValue,
    min: usize,
    depth: u32,
    budget: &mut u32,
) -> Result<Option<JsValue>, ()> {
    // SAFETY: a type check of a live value.
    if unsafe { !qjs::JS_IsArray(value) } {
        return Ok(None);
    }
    if depth > MAX_DEPTH {
        return Err(());
    }
    let mut items = array_items_within(cx, value, budget).ok_or(())?;
    // Beside another item, a function in an array has a sibling even when it
    // is alone there.
    let min = if items.len() > 1 { 1 } else { min };
    let mut changed = false;
    for i in 0..items.len() {
        let v = items[i];
        // SAFETY: a type check of a live value.
        if unsafe { qjs::JS_IsArray(v) } {
            match memoize_within(cx, v, min, depth + 1, budget) {
                Ok(Some(memos)) => {
                    items[i] = memos;
                    // SAFETY: the copy holds what it needs of `v`.
                    unsafe { qjs::JS_FreeValue(cx, v) };
                    changed = true;
                }
                Ok(None) => {}
                Err(()) => {
                    free_values(cx, items);
                    return Err(());
                }
            }
        } else if items.len() >= min && needs_item_memo(cx, v) {
            items[i] = item_memo(cx, v);
            changed = true;
        }
    }
    if !changed {
        free_values(cx, items);
        return Ok(None);
    }
    Ok(Some(new_array(cx, items)))
}

/// A memo of `func` (owned), one function of an array of children, made
/// under the running owner (owned; an exception value when it throws).
fn item_memo(cx: *mut JsContext, func: JsValue) -> JsValue {
    let mut data = [func];
    // SAFETY: the function keeps a dup of `func`, which is then freed.
    let run = unsafe { qjs::JS_NewCFunctionData(cx, Some(item_run), 0, 0, 1, data.as_mut_ptr()) };
    unsafe { qjs::JS_FreeValue(cx, func) };
    if unsafe { qjs::JS_IsException(run) } {
        return run;
    }
    // The memo takes the function.
    reactive::memo(cx, run, false)
}

/// A run of an [`item_memo`]: calls its function, and gives a function it
/// returns (an `<If>` whose branch is an expression returns one) a memo of
/// its own, under this one. Called by the array's effect instead, that
/// function would run again, and make its nodes again, whenever any other
/// item of the array changes; called by this memo, a change in what it
/// reads would run this function again too (a component's `children`
/// getter: the component made again).
unsafe extern "C" fn item_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: one data value (`item_memo`).
    let r = unsafe { qjs::JS_Call(cx, *data, UNDEFINED, 0, ptr::null_mut()) };
    // SAFETY: inline checks of a live value.
    if unsafe { !qjs::JS_IsException(r) && qjs::JS_IsFunction(cx, r) } && node_ptr(cx, r).is_null()
    {
        return item_memo(cx, r);
    }
    // An array holding functions (a component's `children` shown beside a
    // branch of its own, `{cond ? a : b}{props.children}`): each gets a memo
    // too, as `insert_run` gives them, or the array's effect would call
    // them all, and make their nodes again, when any one of them changes.
    // Even a lone one: this memo's own siblings are shown by that effect.
    // Not the outputs of an `<Each>`'s rows: the rows own memos of the
    // functions they render (`own_row_output`), which the effect reads.
    if unsafe { qjs::JS_IsArray(r) }
        && each_handle(cx, unsafe { *data }).is_null()
        && let Some(memos) = memoize_items(cx, r, 1)
    {
        // SAFETY: the copy holds what it needs of `r`.
        unsafe { qjs::JS_FreeValue(cx, r) };
        return memos;
    }
    r
}

/// `insert(parent, value, marker)`: children before `marker` (or at the
/// end).
unsafe extern "C" fn insert(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let marker = arg(argc, argv, 2);
    let marker = (!node_ptr(cx, marker).is_null()).then_some(marker);
    insert_value(cx, arg(argc, argv, 0), arg(argc, argv, 1), marker)
        .err()
        .unwrap_or(UNDEFINED)
}

/// The values of the app's array `array` (owned), empty for other values;
/// `None` (an exception pending) when its length throws or is longer than
/// [`MAX_ARRAY_ITEMS`].
fn array_items(cx: *mut JsContext, array: JsValue) -> Option<Vec<JsValue>> {
    array_items_within(cx, array, &mut { MAX_ARRAY_ITEMS })
}

/// [`array_items`] with `budget` array items left to read.
fn array_items_within(
    cx: *mut JsContext,
    array: JsValue,
    budget: &mut u32,
) -> Option<Vec<JsValue>> {
    // SAFETY: a type check of a live value.
    if unsafe { !qjs::JS_IsArray(array) } {
        return Some(Vec::new());
    }
    // The length is read once: a proxy's could change between reads.
    let len = take_len(cx, array, budget)?;
    // SAFETY: reads of a live array.
    Some(
        (0..len)
            .map(|i| unsafe { qjs::JS_GetPropertyUint32(cx, array, i) })
            .collect(),
    )
}

/// The values of array `array` (owned), empty for other values: for arrays
/// the renderer made itself (what a place shows), as long as what they
/// hold.
fn own_items(cx: *mut JsContext, array: JsValue) -> Vec<JsValue> {
    let mut out = Vec::new();
    // SAFETY: reads of a live array.
    unsafe {
        if !qjs::JS_IsArray(array) {
            return out;
        }
        let mut len: i64 = 0;
        if qjs::JS_GetLength(cx, array, &mut len) != 0 {
            qjs::JS_FreeValue(cx, qjs::JS_GetException(cx));
            return out;
        }
        for i in 0..len.max(0) as u32 {
            out.push(qjs::JS_GetPropertyUint32(cx, array, i));
        }
    }
    out
}

/// A new array of `values` (taken).
fn new_array(cx: *mut JsContext, mut values: Vec<JsValue>) -> JsValue {
    // SAFETY: the array takes the values.
    unsafe { qjs::JS_NewArrayFrom(cx, values.len() as c_int, values.as_mut_ptr()) }
}

/// A run of a dynamic insert of a function: calls it, tracked by this
/// effect. A function it returns (what a component whose root is an
/// `<If>` returns) gets a render effect of its own under this one, as
/// Solid's `insertExpression` does: a change in what that function reads
/// runs only it, never this one, which would call the expression again
/// and make the component again. An array holding functions gets an
/// effect of its own likewise ([`insert_items`]): a component's
/// `children` getter makes every node of the array, and a change in one
/// of its functions (an `<If>`, a ternary) must run only that one, not
/// the getter.
unsafe extern "C" fn insert_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: four data values (`insert_effect`).
    let (parent, marker, value, shown) =
        unsafe { (*data, *data.add(1), *data.add(2), *data.add(3)) };
    // SAFETY: a dup of a live value; the call's result replaces it.
    let mut value = unsafe { qjs::JS_DupValue(cx, value) };
    if unsafe { qjs::JS_IsFunction(cx, value) } && node_ptr(cx, value).is_null() {
        let r = unsafe { qjs::JS_Call(cx, value, UNDEFINED, 0, ptr::null_mut()) };
        unsafe { qjs::JS_FreeValue(cx, value) };
        if unsafe { qjs::JS_IsException(r) } {
            return r;
        }
        value = r;
        if !each_handle(cx, value).is_null() {
            let nested = insert_effect(cx, insert_each_run, [parent, marker, value, shown]);
            unsafe { qjs::JS_FreeValue(cx, value) };
            return nested.err().unwrap_or(UNDEFINED);
        }
        if unsafe { qjs::JS_IsFunction(cx, value) } && node_ptr(cx, value).is_null() {
            // The nested effect shows what the function gives, in this
            // insert's place; it goes when this effect runs again.
            let nested = insert_effect(cx, insert_run, [parent, marker, value, shown]);
            unsafe { qjs::JS_FreeValue(cx, value) };
            return nested.err().unwrap_or(UNDEFINED);
        }
    }
    let r = if unsafe { qjs::JS_IsArray(value) } && is_dynamic(cx, value, 0) {
        insert_items(cx, parent, marker, value, shown)
    } else {
        show(cx, parent, marker, value, shown)
    };
    unsafe { qjs::JS_FreeValue(cx, value) };
    r.err().unwrap_or(UNDEFINED)
}

/// A run of the effect of a direct `<Each>`: reads its rows from Rust memory
/// without building or scanning an intermediate QuickJS Array, and records its
/// direct mount so lazy row rendering can replace placeholders in place.
unsafe extern "C" fn insert_each_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: four data values (`insert_effect`).
    let (parent, marker, rows_obj, shown) =
        unsafe { (*data, *data.add(1), *data.add(2), *data.add(3)) };
    let r = show_each(cx, parent, marker, rows_obj, shown);
    r.err().unwrap_or(UNDEFINED)
}

/// Reconciles `handle` (an `Each` handle) directly into `parent` before
/// `marker`, updating `shown` in Rust.
fn show_each(
    cx: *mut JsContext,
    parent: JsValue,
    marker: JsValue,
    handle: JsValue,
    shown: JsValue,
) -> Result<(), JsValue> {
    let Some(rows_obj) = subscribe_each(cx, handle)? else {
        let marker = (!node_ptr(cx, marker).is_null()).then_some(marker);
        return reconcile_shown_borrowed(cx, parent, marker, shown, &[]);
    };
    let p = each_data(cx, rows_obj);
    if p.is_null() {
        unsafe { qjs::JS_FreeValue(cx, rows_obj) };
        let marker = (!node_ptr(cx, marker).is_null()).then_some(marker);
        return reconcile_shown_borrowed(cx, parent, marker, shown, &[]);
    }
    // Fast path: every row output is already a DOM `Node` (or placeholder).
    let mut new_borrowed = Vec::with_capacity(unsafe { (*p).rows.len() });
    let mut all_nodes = true;
    // SAFETY: live `EachData`; `node_ptr` runs no JS or finalizers.
    for row in unsafe { &(*p).rows } {
        if !node_ptr(cx, row.output).is_null() {
            new_borrowed.push(row.output);
        } else {
            all_nodes = false;
            break;
        }
    }
    if all_nodes {
        let parent_id = node_id(cx, parent).unwrap_or(DETACHED);
        if parent_id != DETACHED {
            set_each_direct_mount(cx, p, parent_id, shown, 0);
        } else {
            mark_each_shared(cx, p);
        }
        let marker = (!node_ptr(cx, marker).is_null()).then_some(marker);
        let result = reconcile_shown_borrowed(cx, parent, marker, shown, &new_borrowed);
        unsafe { qjs::JS_FreeValue(cx, rows_obj) };
        return result;
    }
    drop(new_borrowed);
    // General path: some row returned `null`, text, an array, or a function.
    // Snapshot owned outputs before calling `is_dynamic` or `resolve`.
    let outputs: Vec<JsValue> = unsafe {
        (*p).rows
            .iter()
            .map(|r| qjs::JS_DupValue(cx, r.output))
            .collect()
    };
    if outputs.iter().any(|&v| is_dynamic(cx, v, 0)) {
        mark_each_shared(cx, p);
        unsafe { qjs::JS_FreeValue(cx, rows_obj) };
        let arr = new_array(cx, outputs);
        // The rows own memos of the functions they render
        // (`own_row_output`): the effect reads them, with no memos of its
        // own (`insert_items`).
        let r = insert_effect(cx, insert_items_run, [parent, marker, arr, shown]);
        unsafe { qjs::JS_FreeValue(cx, arr) };
        return r;
    }
    let parent_id = node_id(cx, parent).unwrap_or(DETACHED);
    if parent_id != DETACHED {
        set_each_direct_mount(cx, p, parent_id, shown, 0);
    } else {
        mark_each_shared(cx, p);
    }
    unsafe { qjs::JS_FreeValue(cx, rows_obj) };
    let marker = (!node_ptr(cx, marker).is_null()).then_some(marker);
    let mut items = Vec::with_capacity(outputs.len());
    let mut keep = outputs;
    let mut budget = MAX_ARRAY_ITEMS;
    let initial_len = keep.len();
    for i in 0..initial_len {
        let v = keep[i];
        if !node_ptr(cx, v).is_null() {
            items.push(Item::Node(v));
        } else if let Err(e) = resolve_within(cx, v, &mut items, &mut keep, 0, &mut budget, None) {
            free_values(cx, keep);
            return Err(e);
        }
    }
    let reuse = shown_lone_node(cx, shown);
    let lone_text = matches!(items.as_slice(), [Item::Text(_)]);
    let new = match materialize(cx, items, reuse.filter(|_| lone_text)) {
        Ok(new) => new,
        Err(e) => {
            free_values(cx, keep);
            return Err(e);
        }
    };
    free_values(cx, keep);
    reconcile_shown(cx, parent, marker, shown, new)
}

/// A run of the effect of [`insert_items`]: shows the array, its functions
/// called (tracked by this effect).
unsafe extern "C" fn insert_items_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: four data values (`insert_effect`).
    let (parent, marker, items, shown) =
        unsafe { (*data, *data.add(1), *data.add(2), *data.add(3)) };
    show(cx, parent, marker, items, shown)
        .err()
        .unwrap_or(UNDEFINED)
}

/// The lone node currently held by `shown`, if it holds exactly one.
fn shown_lone_node(cx: *mut JsContext, shown: JsValue) -> Option<JsValue> {
    let sp = shown_data(cx, shown);
    if sp.is_null() {
        return None;
    }
    // SAFETY: live shown data, read briefly.
    match unsafe { (*sp).nodes.as_slice() } {
        [only] => Some(*only),
        _ => None,
    }
}

/// Shows `value` (borrowed; its functions are called) in `parent` before
/// `marker` in place of the nodes `shown` holds, which then holds the new
/// ones.
fn show(
    cx: *mut JsContext,
    parent: JsValue,
    marker: JsValue,
    value: JsValue,
    shown: JsValue,
) -> Result<(), JsValue> {
    let marker = (!node_ptr(cx, marker).is_null()).then_some(marker);
    let mut items = Vec::new();
    let mut keep = Vec::new();
    let mut mount = EachResolve {
        parent: node_id(cx, parent).unwrap_or(DETACHED),
        shown,
        seen: Vec::new(),
    };
    if let Err(e) = resolve_with_mount(cx, value, &mut items, &mut keep, 0, &mut mount) {
        free_values(cx, keep);
        return Err(e);
    }
    // A lone text node shown again as text is updated in place.
    let reuse = shown_lone_node(cx, shown);
    let lone_text = matches!(items.as_slice(), [Item::Text(_)]);
    let new = match materialize(cx, items, reuse.filter(|_| lone_text)) {
        Ok(new) => new,
        Err(e) => {
            free_values(cx, keep);
            return Err(e);
        }
    };
    free_values(cx, keep);
    reconcile_shown(cx, parent, marker, shown, new)
}

/// Reconciles `parent` from `shown`'s current nodes to owned `new`, then
/// replaces `shown`'s nodes with `new`, tells a responder that was removed
/// and frees the old ones.
fn reconcile_shown(
    cx: *mut JsContext,
    parent: JsValue,
    marker: Option<JsValue>,
    shown: JsValue,
    new: Vec<JsValue>,
) -> Result<(), JsValue> {
    let sp = shown_data(cx, shown);
    let old = if !sp.is_null() {
        // SAFETY: live shown data; taken before `reconcile` so no borrow is
        // held across DOM mutations or finalizers.
        std::mem::take(unsafe { &mut (*sp).nodes })
    } else {
        Vec::new()
    };
    let mut terminated = None;
    let result = match (old.as_slice(), new.as_slice()) {
        // Most runs show their first nodes, or a lone text updated in place:
        // nothing to compare.
        ([], _) => new
            .iter()
            .try_for_each(|&node| insert_before(cx, parent, node, marker)),
        (&[a], &[b]) if same(a, b) => Ok(()),
        _ => reconcile(cx, parent, &old, &new, marker, &mut terminated),
    };
    // The old nodes are freed after the reconcile: a node it removes stays
    // alive until then, and until its handler ran.
    match result {
        Ok(()) => {
            if !sp.is_null() {
                // SAFETY: live shown data; updated before freeing `old`.
                unsafe { (*sp).nodes = new };
            } else {
                free_values(cx, new);
            }
            if terminated.is_some() {
                let result = crate::touch::terminate(cx, terminated, Ok(()));
                free_values(cx, old);
                return result;
            }
            free_values(cx, old);
            Ok(())
        }
        Err(e) => {
            if !sp.is_null() {
                unsafe { (*sp).nodes = old };
            } else {
                free_values(cx, old);
            }
            let result = crate::touch::terminate(cx, terminated, Err(e));
            free_values(cx, new);
            result
        }
    }
}

/// Like [`reconcile_shown`], taking borrowed `new` nodes and skipping dup/free
/// pairs for the unchanged prefix and suffix in `shown`.
fn reconcile_shown_borrowed(
    cx: *mut JsContext,
    parent: JsValue,
    marker: Option<JsValue>,
    shown: JsValue,
    new: &[JsValue],
) -> Result<(), JsValue> {
    let sp = shown_data(cx, shown);
    let mut old = if !sp.is_null() {
        std::mem::take(unsafe { &mut (*sp).nodes })
    } else {
        Vec::new()
    };
    let mut terminated = None;
    let result = reconcile(cx, parent, &old, new, marker, &mut terminated);
    if sp.is_null() {
        let result = crate::touch::terminate(cx, terminated, result);
        free_values(cx, old);
        return result;
    }
    if result.is_err() {
        unsafe { (*sp).nodes = old };
        return crate::touch::terminate(cx, terminated, result);
    }
    let mut pre = 0usize;
    let min_len = old.len().min(new.len());
    while pre < min_len && same(old[pre], new[pre]) {
        pre += 1;
    }
    let mut old_end = old.len();
    let mut new_end = new.len();
    while old_end > pre && new_end > pre && same(old[old_end - 1], new[new_end - 1]) {
        old_end -= 1;
        new_end -= 1;
    }
    let freed = if pre == old.len() && pre == new.len() {
        Vec::new()
    } else if pre == old.len() && old_end == old.len() {
        old.reserve(new_end - pre);
        for &v in &new[pre..new_end] {
            // SAFETY: live node borrowed from `EachData::rows`.
            old.push(unsafe { qjs::JS_DupValue(cx, v) });
        }
        Vec::new()
    } else if new_end == pre && old_end == old.len() {
        old.drain(pre..).collect()
    } else {
        // SAFETY: `splice` moves removed values into `freed` and then inserts
        // dup'd replacements before `freed` is released, so moved nodes never
        // drop to refcount 0 mid-update.
        let replacement = new[pre..new_end]
            .iter()
            .map(|&v| unsafe { qjs::JS_DupValue(cx, v) });
        old.splice(pre..old_end, replacement).collect()
    };
    // SAFETY: live shown data; restored before the handler and before freeing
    // any removed nodes.
    unsafe { (*sp).nodes = old };
    let result = crate::touch::terminate(cx, terminated, Ok(()));
    free_values(cx, freed);
    result
}

/// Solid's `reconcileArrays`: changes `parent`'s children from `old` to
/// `new` (the nodes of one insert, before `marker`) with few moves. Runs no
/// app code: a removed responder is left in `terminated` ([`take_out`]).
fn reconcile(
    cx: *mut JsContext,
    parent: JsValue,
    old: &[JsValue],
    new: &[JsValue],
    marker: Option<JsValue>,
    terminated: &mut Option<Box<crate::touch::Terminated>>,
) -> Result<(), JsValue> {
    let a = old;
    let b = new;
    let b_len = b.len();
    let (mut a_start, mut b_start) = (0usize, 0usize);
    let (mut a_end, mut b_end) = (a.len(), b_len);
    let after = match a.last() {
        Some(&last) => next_sibling(cx, last).or(marker),
        None => marker,
    };
    let mut map: Option<FxHashMap<usize, usize>> = None;
    while a_start < a_end || b_start < b_end {
        if a_start < a_end && b_start < b_end && same(a[a_start], b[b_start]) {
            a_start += 1;
            b_start += 1;
            continue;
        }
        while a_end > a_start && b_end > b_start && same(a[a_end - 1], b[b_end - 1]) {
            a_end -= 1;
            b_end -= 1;
        }
        if a_end == a_start {
            // Appends, before the first node of the placed tail. (Solid
            // takes the sibling after `b[b_start - 1]`, but a node kept
            // in place below can sit there.)
            let node = if b_end < b_len { Some(b[b_end]) } else { after };
            while b_start < b_end {
                insert_before(cx, parent, b[b_start], node)?;
                b_start += 1;
            }
        } else if b_end == b_start {
            // Removals.
            while a_start < a_end {
                if map
                    .as_ref()
                    .is_none_or(|m| !m.contains_key(&ptr_of(a[a_start])))
                {
                    take_out(cx, parent, a[a_start], terminated)?;
                }
                a_start += 1;
            }
        } else if same(a[a_start], b[b_end - 1]) && same(b[b_start], a[a_end - 1]) {
            // A swap.
            a_end -= 1;
            let node = next_sibling(cx, a[a_end]);
            let first_next = next_sibling(cx, a[a_start]);
            insert_before(cx, parent, b[b_start], first_next)?;
            b_start += 1;
            a_start += 1;
            b_end -= 1;
            insert_before(cx, parent, b[b_end], node)?;
        } else {
            let map = map.get_or_insert_with(|| {
                let mut m =
                    FxHashMap::with_capacity_and_hasher(b_end - b_start, Default::default());
                for (i, &v) in b.iter().enumerate().take(b_end).skip(b_start) {
                    m.insert(ptr_of(v), i);
                }
                m
            });
            match map.get(&ptr_of(a[a_start])).copied() {
                Some(index) if b_start < index && index < b_end => {
                    let mut i = a_start;
                    let mut sequence = 1;
                    loop {
                        i += 1;
                        if !(i < a_end && i < b_end) {
                            break;
                        }
                        match map.get(&ptr_of(a[i])) {
                            Some(&t) if t == index + sequence => sequence += 1,
                            _ => break,
                        }
                    }
                    if sequence > index - b_start {
                        let node = a[a_start];
                        while b_start < index {
                            insert_before(cx, parent, b[b_start], Some(node))?;
                            b_start += 1;
                        }
                    } else {
                        // Replaces a[a_start] with b[b_start]; a node that
                        // comes again later stays (it is moved then, not
                        // removed and inserted: the core would remake its
                        // view).
                        insert_before(cx, parent, b[b_start], Some(a[a_start]))?;
                        if !map.contains_key(&ptr_of(a[a_start])) {
                            take_out(cx, parent, a[a_start], terminated)?;
                        }
                        b_start += 1;
                        a_start += 1;
                    }
                }
                Some(_) => a_start += 1,
                None => {
                    take_out(cx, parent, a[a_start], terminated)?;
                    a_start += 1;
                }
            }
        }
    }
    Ok(())
}

// --- Components and control flow ------------------------------------------------

/// `merge(...sources)`: a new object with the own enumerable properties of
/// each source, later ones winning; getters stay getters (props spread
/// into a component stay live). A source may be a function returning the
/// object (a spread that changes, `{...props()}`): the props are then
/// [`merge_live`]'s.
unsafe extern "C" fn merge(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    // SAFETY: inline tag checks of borrowed arguments.
    if (0..argc.max(0) as usize).any(|i| unsafe { qjs::JS_IsFunction(cx, *argv.add(i)) }) {
        return merge_live(cx, argc, argv);
    }
    merge_copy(cx, argc, argv)
}

/// [`merge`] of objects (borrowed arguments): a copy of their own
/// enumerable properties, getters kept.
fn merge_copy(cx: *mut JsContext, argc: c_int, argv: *mut JsValue) -> JsValue {
    // SAFETY: property reads and definitions on live objects; descriptor
    // values are freed after use.
    unsafe {
        let target = qjs::JS_NewObject(cx);
        for i in 0..argc.max(0) as usize {
            let source = *argv.add(i);
            if !qjs::JS_IsObject(source) {
                continue;
            }
            let mut tab: *mut qjs::JSPropertyEnum = ptr::null_mut();
            let mut len: u32 = 0;
            if qjs::JS_GetOwnPropertyNames(
                cx,
                &mut tab,
                &mut len,
                source,
                (qjs::JS_GPN_STRING_MASK | qjs::JS_GPN_SYMBOL_MASK | qjs::JS_GPN_ENUM_ONLY)
                    as c_int,
            ) != 0
            {
                qjs::JS_FreeValue(cx, target);
                return qjs::JS_EXCEPTION;
            }
            let copied = (0..len as usize)
                .try_for_each(|j| copy_property(cx, target, source, (*tab.add(j)).atom));
            qjs::JS_FreePropertyEnum(cx, tab, len);
            if copied.is_err() {
                qjs::JS_FreeValue(cx, target);
                return qjs::JS_EXCEPTION;
            }
        }
        target
    }
}

/// [`merge`] of sources some of which are functions returning an object
/// (borrowed arguments): props that call those functions on every read, so
/// a spread that changes (`{...props()}`, `{...p.inner}`) is followed as
/// Solid's `mergeProps` follows it. The props have the own enumerable
/// properties of the sources, the last that has one winning, as `merge`'s
/// copy has; which properties there are is read on every access too. An
/// own property is a getter reading through, so a `merge` or `split` of
/// these props keeps them live.
fn merge_live(cx: *mut JsContext, argc: c_int, argv: *mut JsValue) -> JsValue {
    let state = dom(cx);
    let make = match state.merge_live.get() {
        Some(made) => made,
        None => {
            const SOURCE: &str = "(call) => (...sources) => {\n\
                const own = Object.prototype.propertyIsEnumerable;\n\
                const read = (source) => { const value = typeof source === \"function\" ? call(source) : source; return value !== null && typeof value === \"object\" ? value : undefined; };\n\
                const find = (key) => { for (let i = sources.length - 1; i >= 0; i--) { const value = read(sources[i]); if (value !== undefined && own.call(value, key)) return value; } };\n\
                const get = (key) => { const value = find(key); return value === undefined ? undefined : value[key]; };\n\
                return new Proxy(Object.create(null), {\n\
                  get: (_, key) => get(key),\n\
                  has: (_, key) => find(key) !== undefined,\n\
                  ownKeys() { const keys = new Set(); for (const source of sources) { const value = read(source); if (value !== undefined) for (const key of Reflect.ownKeys(value)) if (own.call(value, key)) keys.add(key); } return [...keys]; },\n\
                  getOwnPropertyDescriptor: (_, key) => find(key) === undefined ? undefined : { get: () => get(key), enumerable: true, configurable: true },\n\
                });\n\
              }\0";
            // SAFETY: a NUL-terminated script evaluated in the context.
            let f = unsafe {
                qjs::JS_Eval(
                    cx,
                    SOURCE.as_ptr().cast(),
                    (SOURCE.len() - 1) as _,
                    c"<nsh:merge>".as_ptr(),
                    qjs::JS_EVAL_TYPE_GLOBAL as c_int,
                )
            };
            // SAFETY: an inline tag check.
            if unsafe { qjs::JS_IsException(f) } {
                return f;
            }
            let mut call = [reactive::new_function(cx, c"", call_source, 1)];
            // SAFETY: a borrowed argument; both functions are ours.
            let f = unsafe {
                let make = qjs::JS_Call(cx, f, UNDEFINED, 1, call.as_mut_ptr());
                qjs::JS_FreeValue(cx, call[0]);
                qjs::JS_FreeValue(cx, f);
                make
            };
            // SAFETY: an inline tag check.
            if unsafe { qjs::JS_IsException(f) } {
                return f;
            }
            state.merge_live.set(Some(f));
            f
        }
    };
    // SAFETY: borrowed arguments, passed on as they are; the result is
    // owned.
    unsafe { qjs::JS_Call(cx, make, UNDEFINED, argc, argv) }
}

/// `source()`, the object of props a source of [`merge_live`]'s gives, for
/// the one that is read.
unsafe extern "C" fn call_source(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let source = arg(argc, argv, 0);
    // SAFETY: a borrowed function, called with nothing.
    reactive::shared_reads_with(cx, || unsafe {
        qjs::JS_Call(cx, source, UNDEFINED, 0, ptr::null_mut())
    })
}

/// The flags of an accessor's descriptor. A Proxy's (its
/// `getOwnPropertyDescriptor` trap's, as [`merge_live`]'s props give) marks
/// one with the `HAS_GET` / `HAS_SET` flags of a definition, not `GETSET`.
const ACCESSOR: c_int =
    (qjs::JS_PROP_GETSET | qjs::JS_PROP_HAS_GET | qjs::JS_PROP_HAS_SET) as c_int;

/// Defines `source`'s own property `atom` on `target` as it is: a getter
/// stays a getter (props keep following what they read). A property gone
/// since it was listed is skipped; `Err` (an exception pending) when
/// reading or defining it threw (a Proxy's `getOwnPropertyDescriptor`).
///
/// # Safety
///
/// Live objects and atom.
unsafe fn copy_property(
    cx: *mut JsContext,
    target: JsValue,
    source: JsValue,
    atom: qjs::JSAtom,
) -> Result<(), ()> {
    // SAFETY: per the contract; descriptor values are freed after use.
    unsafe {
        let mut desc = qjs::JSPropertyDescriptor {
            flags: 0,
            value: UNDEFINED,
            getter: UNDEFINED,
            setter: UNDEFINED,
        };
        // Below zero the descriptor was not filled in: nothing to free.
        match qjs::JS_GetOwnProperty(cx, &mut desc, source, atom) {
            r if r < 0 => return Err(()),
            0 => return Ok(()),
            _ => {}
        }
        let flags = if desc.flags & ACCESSOR != 0 {
            qjs::JS_PROP_HAS_GET | qjs::JS_PROP_HAS_SET
        } else {
            qjs::JS_PROP_HAS_VALUE | qjs::JS_PROP_HAS_WRITABLE | qjs::JS_PROP_WRITABLE
        } | qjs::JS_PROP_HAS_ENUMERABLE
            | qjs::JS_PROP_ENUMERABLE
            | qjs::JS_PROP_HAS_CONFIGURABLE
            | qjs::JS_PROP_CONFIGURABLE;
        let defined = qjs::JS_DefineProperty(
            cx,
            target,
            atom,
            desc.value,
            desc.getter,
            desc.setter,
            flags as c_int,
        );
        qjs::JS_FreeValue(cx, desc.value);
        qjs::JS_FreeValue(cx, desc.getter);
        qjs::JS_FreeValue(cx, desc.setter);
        if defined < 0 { Err(()) } else { Ok(()) }
    }
}

/// `split(props, keys)`: `[picked, rest]`, the props named in `keys` and
/// the others, getters kept (a component passing the rest on).
pub(crate) unsafe extern "C" fn split(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let (source, keys) = (arg(argc, argv, 0), arg(argc, argv, 1));
    // SAFETY: reads and definitions on live objects; what is made is
    // returned or freed, the atoms of `names` on every path.
    unsafe {
        let free_names = |names: Vec<qjs::JSAtom>| {
            for atom in names {
                qjs::JS_FreeAtom(cx, atom);
            }
        };
        let mut names = Vec::new();
        if qjs::JS_IsArray(keys) {
            // Read natively: a sparse array is as long as it says.
            let Some(n) = checked_len(cx, keys) else {
                return qjs::JS_EXCEPTION;
            };
            for i in 0..n {
                // A getter on the array or a key's `toString` can throw.
                let k = qjs::JS_GetPropertyUint32(cx, keys, i);
                if qjs::JS_IsException(k) {
                    free_names(names);
                    return k;
                }
                let atom = qjs::JS_ValueToAtom(cx, k);
                qjs::JS_FreeValue(cx, k);
                if atom == qjs::JS_ATOM_NULL {
                    free_names(names);
                    return qjs::JS_EXCEPTION;
                }
                names.push(atom);
            }
        }
        // Looked up once per property of `source`: sorted, so neither count
        // multiplies the other.
        names.sort_unstable();
        let picked = qjs::JS_NewObject(cx);
        let rest = qjs::JS_NewObject(cx);
        let mut copied = Ok(());
        if qjs::JS_IsException(picked) || qjs::JS_IsException(rest) {
            copied = Err(());
        } else if qjs::JS_IsObject(source) {
            let mut tab: *mut qjs::JSPropertyEnum = ptr::null_mut();
            let mut len: u32 = 0;
            let flags = (qjs::JS_GPN_STRING_MASK | qjs::JS_GPN_SYMBOL_MASK | qjs::JS_GPN_ENUM_ONLY)
                as c_int;
            // A Proxy's `ownKeys` (or the descriptor reads the enumerable
            // filter makes) can throw: nothing is listed then.
            if qjs::JS_GetOwnPropertyNames(cx, &mut tab, &mut len, source, flags) < 0 {
                copied = Err(());
            } else {
                copied = (0..len as usize).try_for_each(|j| {
                    let atom = (*tab.add(j)).atom;
                    let target = if names.binary_search(&atom).is_ok() {
                        picked
                    } else {
                        rest
                    };
                    copy_property(cx, target, source, atom)
                });
                qjs::JS_FreePropertyEnum(cx, tab, len);
            }
        }
        free_names(names);
        if copied.is_err() {
            qjs::JS_FreeValue(cx, picked);
            qjs::JS_FreeValue(cx, rest);
            return qjs::JS_EXCEPTION;
        }
        let mut items = [picked, rest];
        qjs::JS_NewArrayFrom(cx, 2, items.as_mut_ptr())
    }
}

/// `component(Comp, props)`: renders a component (untracked).
unsafe extern "C" fn component(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let (comp, props) = (arg(argc, argv, 0), arg(argc, argv, 1));
    let mut args = [props];
    // SAFETY: a borrowed function and argument.
    reactive::untracked_with(cx, || unsafe {
        qjs::JS_Call(cx, comp, UNDEFINED, 1, args.as_mut_ptr())
    })
}

/// `cond(when, then, otherwise)`: what `then()` renders while `when()` is
/// truthy, else what `otherwise()` renders (each branch rendered once per
/// change of truthiness, under its own owner).
unsafe extern "C" fn cond(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let args = [arg(argc, argv, 0), arg(argc, argv, 1), arg(argc, argv, 2)];
    cond_with(cx, args, false)
}

/// [`cond`] of `[when, then, otherwise]` (borrowed). `tracked`: the
/// branches are readers of props ([`prop_reader`]), whose getters hold the
/// app's expression as written, so a branch is made again when what that
/// expression reads changes. The compiler's branches are untracked: it
/// gives an expression in one a function of its own.
fn cond_with(cx: *mut JsContext, args: [JsValue; 3], tracked: bool) -> JsValue {
    let [when, then, otherwise] = args;
    // SAFETY: a dup the memo owns.
    let when = unsafe { qjs::JS_DupValue(cx, when) };
    let condition = reactive::memo(cx, when, true);
    let mut data = [condition, then, otherwise];
    // SAFETY: the function keeps dups of `data`; `condition` is ours.
    let func = unsafe {
        let f = qjs::JS_NewCFunctionData(
            cx,
            Some(cond_run),
            0,
            c_int::from(tracked),
            3,
            data.as_mut_ptr(),
        );
        qjs::JS_FreeValue(cx, condition);
        f
    };
    let branch = reactive::memo(cx, func, false);
    reactive::finish_value(cx, branch)
}

/// `cond(when, then)` (borrowed values): `then()` while `when()` is truthy,
/// nothing otherwise (owned; an exception value when it throws).
pub(crate) fn cond_value(cx: *mut JsContext, when: JsValue, then: JsValue) -> JsValue {
    cond_with(cx, [when, then, UNDEFINED], false)
}

unsafe extern "C" fn cond_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    tracked: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: three data values (`cond_with`).
    let (condition, then, otherwise) = unsafe { (*data, *data.add(1), *data.add(2)) };
    let c = unsafe { qjs::JS_Call(cx, condition, UNDEFINED, 0, ptr::null_mut()) };
    if unsafe { qjs::JS_IsException(c) } {
        return c;
    }
    let truthy = unsafe { qjs::JS_ToBool(cx, c) } == 1;
    unsafe { qjs::JS_FreeValue(cx, c) };
    let branch = if truthy { then } else { otherwise };
    if !unsafe { qjs::JS_IsFunction(cx, branch) } {
        return UNDEFINED;
    }
    // SAFETY: a live function, kept by this one's data.
    let render = || unsafe { qjs::JS_Call(cx, branch, UNDEFINED, 0, ptr::null_mut()) };
    if tracked != 0 {
        render()
    } else {
        reactive::untracked_with(cx, render)
    }
}

/// A key rows are matched by: objects by identity, primitives by value.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Object(usize),
    Text(Box<str>),
    Number(u64),
    Other(i32, i64),
}

impl Key {
    fn of(cx: *mut JsContext, v: JsValue) -> Key {
        // SAFETY: inline reads of a live value.
        unsafe {
            let tag = qjs::JS_VALUE_GET_TAG(v);
            if tag == qjs::JS_TAG_OBJECT {
                Key::Object(ptr_of(v))
            } else if qjs::JS_IsString(v) {
                Key::Text(to_string(cx, v).unwrap_or_default().into())
            } else if qjs::JS_IsNumber(v) {
                let mut n = 0f64;
                qjs::JS_ToFloat64(cx, &mut n, v);
                // SameValueZero: -0 is 0, NaN is NaN.
                let n = if n == 0.0 {
                    0.0
                } else if n.is_nan() {
                    f64::NAN
                } else {
                    n
                };
                Key::Number(n.to_bits())
            } else {
                Key::Other(tag, qjs::JS_VALUE_GET_INT(v) as i64)
            }
        }
    }
}

/// Whether `k` equals `row`'s key under SameValueZero (`JS_IsStrictEqual` plus
/// `NaN == NaN`), comparing QuickJS strings directly without `JS_ToCStringLen`.
#[inline]
fn key_matches_row(cx: *mut JsContext, row: &Row, k: JsValue) -> bool {
    // SAFETY: live values; strict equality runs no JS.
    if unsafe { qjs::JS_IsStrictEqual(cx, row.key_value, k) } {
        return true;
    }
    if row.key == Key::Number(f64::NAN.to_bits()) && unsafe { qjs::JS_IsNumber(k) } {
        let mut n = 0f64;
        unsafe { qjs::JS_ToFloat64(cx, &mut n, k) };
        return n.is_nan();
    }
    false
}

/// How many rows an `<Each>` renders as it is made wherever they are: a
/// short one is never lazy, and a long one's first rows need no request.
const EAGER_ROWS: usize = 32;

/// Sentinel for an empty slot in [`each_run`]'s flat linked-list key buckets.
const NO_ROW: u32 = u32::MAX;

/// A row of `each`.
struct Row {
    key: Key,
    /// The key value (owned: an object key stays alive while it names the
    /// row).
    key_value: JsValue,
    /// Signals of the row's item and index (owned); a pending row's item
    /// and index themselves.
    item: JsValue,
    index: JsValue,
    /// The row's owner.
    owner: u32,
    /// What the row rendered, or its placeholder (owned).
    output: JsValue,
    /// Not rendered yet: the id of its placeholder ([`Op::Placeholder`]),
    /// in [`Dom::pending_rows`]; 0 once rendered.
    placeholder: NodeId,
}

/// Where an `<Each>`'s outputs are currently mounted directly so lazy row
/// rendering can replace placeholders in place without bumping `version` or
/// reconciling every row.
enum EachMount {
    /// Not yet mounted via a direct [`ShownData`] slot.
    None,
    /// Mounted solely in one [`ShownData`] slot at `offset`.
    Direct {
        parent: NodeId,
        shown: JsValue,
        offset: usize,
    },
    /// Consumed indirectly (`each_call`, multiple mounts, or dynamic function
    /// row outputs): lazy renders must bump `version`.
    Shared,
}

struct EachData {
    rows: Vec<Row>,
    /// Reusable flat linked-list `next` array for middle-slice key matching.
    scratch_next: Vec<u32>,
    /// The render function (owned), for the rows rendered later.
    render: JsValue,
    /// Read by what shows the rows, bumped only when pending rows cannot be
    /// replaced in place (a signal, owned).
    version: JsValue,
    /// Direct mount slot for O(1) in-place lazy placeholder replacement.
    mount: EachMount,
    /// The rows' memo and its error boundary's handle: what rows rendered
    /// later are owned under.
    owner: u32,
    boundary: (u32, u32),
    /// Runs of the rows' memo that changed row structure: what it returns.
    runs: u32,
}

/// The callable JS object returned by `each(...)`. Kept separate from
/// [`EachData`] so `EachHandle -> {rows_memo, rows}` and `rows_memo -> rows`
/// stays a strict DAG with no GC cycles.
struct EachHandle {
    rows: JsValue,
    rows_memo: JsValue,
}

unsafe extern "C" fn each_finalize(rt: *mut qjs::JSRuntime, obj: JsValue) {
    // SAFETY: the opaque of an each object is its boxed data.
    let p = unsafe { qjs::JS_GetOpaque(obj, qjs::JS_GetClassID(obj)) } as *mut EachData;
    if p.is_null() {
        return;
    }
    let data = unsafe { Box::from_raw(p) };
    if let Some(state) = crate::state::of_runtime(rt) {
        // SAFETY: a projection of the live state's renderer.
        let d = unsafe { &(*state).dom };
        let mut pending = d.pending_rows.borrow_mut();
        for row in data.rows.iter().filter(|r| r.placeholder != 0) {
            if pending.get(&row.placeholder).is_some_and(|&e| same(e, obj)) {
                pending.remove(&row.placeholder);
            }
        }
    }
    for row in data.rows {
        for v in [row.key_value, row.item, row.index, row.output] {
            unsafe { qjs::JS_FreeValueRT(rt, v) };
        }
    }
    if let EachMount::Direct { shown, .. } = data.mount {
        unsafe { qjs::JS_FreeValueRT(rt, shown) };
    }
    unsafe {
        qjs::JS_FreeValueRT(rt, data.render);
        qjs::JS_FreeValueRT(rt, data.version);
    }
}

unsafe extern "C" fn each_mark(rt: *mut qjs::JSRuntime, obj: JsValue, mark: qjs::JS_MarkFunc) {
    // SAFETY: as in the finalizer; marking reads only.
    let p = unsafe { qjs::JS_GetOpaque(obj, qjs::JS_GetClassID(obj)) } as *const EachData;
    if p.is_null() {
        return;
    }
    let data = unsafe { &*p };
    for row in &data.rows {
        for v in [row.key_value, row.item, row.index, row.output] {
            unsafe { qjs::JS_MarkValue(rt, v, mark) };
        }
    }
    if let EachMount::Direct { shown, .. } = data.mount {
        unsafe { qjs::JS_MarkValue(rt, shown, mark) };
    }
    unsafe {
        qjs::JS_MarkValue(rt, data.render, mark);
        qjs::JS_MarkValue(rt, data.version, mark);
    }
}

unsafe extern "C" fn each_handle_finalize(rt: *mut qjs::JSRuntime, obj: JsValue) {
    // SAFETY: the opaque of an each handle is its boxed `EachHandle`.
    let p = unsafe { qjs::JS_GetOpaque(obj, qjs::JS_GetClassID(obj)) } as *mut EachHandle;
    if p.is_null() {
        return;
    }
    let handle = unsafe { Box::from_raw(p) };
    unsafe {
        qjs::JS_FreeValueRT(rt, handle.rows);
        qjs::JS_FreeValueRT(rt, handle.rows_memo);
    }
}

unsafe extern "C" fn each_handle_mark(
    rt: *mut qjs::JSRuntime,
    obj: JsValue,
    mark: qjs::JS_MarkFunc,
) {
    // SAFETY: as in the finalizer; marking reads only.
    let p = unsafe { qjs::JS_GetOpaque(obj, qjs::JS_GetClassID(obj)) } as *const EachHandle;
    if p.is_null() {
        return;
    }
    let handle = unsafe { &*p };
    unsafe {
        qjs::JS_MarkValue(rt, handle.rows, mark);
        qjs::JS_MarkValue(rt, handle.rows_memo, mark);
    }
}

/// Fallback call when an `<Each>` handle is called as a JS function (e.g.
/// inside a `<Provider>`, `<ErrorBoundary>`, or JS code): subscribes to
/// `rows_memo` and `version`, marks the mount shared, and returns a JS Array of
/// current row outputs.
unsafe extern "C" fn each_call(
    cx: *mut JsContext,
    func: JsValue,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _flags: c_int,
) -> JsValue {
    let rows_obj = match subscribe_each(cx, func) {
        Ok(Some(rows_obj)) => rows_obj,
        Ok(None) => return new_array(cx, Vec::new()),
        Err(e) => return e,
    };
    let p = each_data(cx, rows_obj);
    if p.is_null() {
        unsafe { qjs::JS_FreeValue(cx, rows_obj) };
        return new_array(cx, Vec::new());
    }
    mark_each_shared(cx, p);
    // SAFETY: live `EachData`; outputs are dup'd into the returned JS Array.
    let outputs: Vec<JsValue> = unsafe {
        (*p).rows
            .iter()
            .map(|r| qjs::JS_DupValue(cx, r.output))
            .collect()
    };
    unsafe { qjs::JS_FreeValue(cx, rows_obj) };
    new_array(cx, outputs)
}

#[inline]
fn each_data(cx: *mut JsContext, rows: JsValue) -> *mut EachData {
    // SAFETY: the opaque of an each rows object.
    unsafe { qjs::JS_GetOpaque(rows, dom(cx).classes.each) as *mut EachData }
}

#[inline]
fn each_handle(cx: *mut JsContext, handle: JsValue) -> *mut EachHandle {
    // SAFETY: the opaque of an each handle object.
    unsafe { qjs::JS_GetOpaque(handle, dom(cx).classes.each_handle) as *mut EachHandle }
}

/// Whether `v` (borrowed) is a live `<Each>` handle returned by [`each`].
pub(crate) fn is_each(cx: *mut JsContext, v: JsValue) -> bool {
    !each_handle(cx, v).is_null()
}

/// Subscribes the running computation to `handle`'s `rows_memo` and `version`
/// signal, returning an owned dup of its `EachRows` object when live.
fn subscribe_each(cx: *mut JsContext, handle: JsValue) -> Result<Option<JsValue>, JsValue> {
    let hp = each_handle(cx, handle);
    if hp.is_null() {
        return Ok(None);
    }
    // SAFETY: live handle; dup values before calling into reactive/JS.
    let (rows_memo, rows_obj) = unsafe {
        (
            qjs::JS_DupValue(cx, (*hp).rows_memo),
            qjs::JS_DupValue(cx, (*hp).rows),
        )
    };
    let r = unsafe { qjs::JS_Call(cx, rows_memo, UNDEFINED, 0, ptr::null_mut()) };
    unsafe { qjs::JS_FreeValue(cx, rows_memo) };
    if unsafe { qjs::JS_IsException(r) } {
        unsafe { qjs::JS_FreeValue(cx, rows_obj) };
        return Err(r);
    }
    unsafe { qjs::JS_FreeValue(cx, r) };
    let p = each_data(cx, rows_obj);
    if p.is_null() {
        unsafe { qjs::JS_FreeValue(cx, rows_obj) };
        return Ok(None);
    }
    let version = unsafe { qjs::JS_DupValue(cx, (*p).version) };
    let r = unsafe { qjs::JS_Call(cx, version, UNDEFINED, 0, ptr::null_mut()) };
    unsafe { qjs::JS_FreeValue(cx, version) };
    if unsafe { qjs::JS_IsException(r) } {
        unsafe { qjs::JS_FreeValue(cx, rows_obj) };
        return Err(r);
    }
    unsafe { qjs::JS_FreeValue(cx, r) };
    Ok(Some(rows_obj))
}

fn set_each_direct_mount(
    cx: *mut JsContext,
    p: *mut EachData,
    parent_id: NodeId,
    shown: JsValue,
    offset: usize,
) {
    // SAFETY: live `EachData`; any displaced `shown` is freed after mutating.
    let displaced = unsafe {
        match &mut (*p).mount {
            EachMount::None => {
                (*p).mount = EachMount::Direct {
                    parent: parent_id,
                    shown: qjs::JS_DupValue(cx, shown),
                    offset,
                };
                None
            }
            EachMount::Direct {
                parent: cur_parent,
                shown: cur_shown,
                offset: cur_offset,
            } if *cur_parent == parent_id && same(*cur_shown, shown) => {
                *cur_offset = offset;
                None
            }
            EachMount::Direct { .. } => {
                match std::mem::replace(&mut (*p).mount, EachMount::Shared) {
                    EachMount::Direct { shown, .. } => Some(shown),
                    _ => None,
                }
            }
            EachMount::Shared => None,
        }
    };
    if let Some(old_shown) = displaced {
        unsafe { qjs::JS_FreeValue(cx, old_shown) };
    }
}

fn mark_each_shared(cx: *mut JsContext, p: *mut EachData) {
    // SAFETY: live `EachData`; any displaced `shown` is freed after mutating.
    let displaced = unsafe {
        match std::mem::replace(&mut (*p).mount, EachMount::Shared) {
            EachMount::Direct { shown, .. } => Some(shown),
            EachMount::None | EachMount::Shared => None,
        }
    };
    if let Some(old_shown) = displaced {
        unsafe { qjs::JS_FreeValue(cx, old_shown) };
    }
}

/// Whether any row of `p` currently has a dynamic (function or array of
/// functions) output.
fn each_has_dynamic_row(cx: *mut JsContext, p: *mut EachData) -> bool {
    // SAFETY: live `EachData`; snapshot non-node outputs before `is_dynamic`.
    let non_nodes: Vec<JsValue> = unsafe {
        (*p).rows
            .iter()
            .filter(|r| node_ptr(cx, r.output).is_null())
            .map(|r| qjs::JS_DupValue(cx, r.output))
            .collect()
    };
    let dynamic = non_nodes.iter().any(|&v| is_dynamic(cx, v, 0));
    free_values(cx, non_nodes);
    dynamic
}

/// `each(list, render, key)`: `render(item, index)` for each item of
/// `list()` (both accessors), one row per key (`key(item, index)`, the
/// index for `key` `"index"`, or the item itself) kept while the key
/// stays. With lazy rows ([`Dom::lazy_rows`]) a new row past the first
/// [`EAGER_ROWS`] is a placeholder until the core asks for it
/// ([`render_rows`]).
pub(crate) unsafe extern "C" fn each(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let version = reactive::new_signal(cx, qjs::JS_NewFloat64(0.0));
    if unsafe { qjs::JS_IsException(version) } {
        return version;
    }
    // SAFETY: a new object of the each class owning its boxed data.
    let rows = unsafe {
        let obj = qjs::JS_NewObjectClass(cx, dom(cx).classes.each as _);
        if qjs::JS_IsException(obj) {
            // Out of memory: nothing holds the signal, so it goes now.
            qjs::JS_FreeValue(cx, version);
            return obj;
        }
        let data = EachData {
            rows: Vec::new(),
            scratch_next: Vec::new(),
            render: qjs::JS_DupValue(cx, arg(argc, argv, 1)),
            version,
            mount: EachMount::None,
            owner: 0,
            boundary: (0, 0),
            runs: 0,
        };
        qjs::JS_SetOpaque(obj, Box::into_raw(Box::new(data)) as *mut c_void);
        obj
    };
    // The rows go with the owner `each` is called under.
    let mut cleanup_data = [rows];
    let cleanup = unsafe {
        qjs::JS_NewCFunctionData(cx, Some(each_dispose), 0, 0, 1, cleanup_data.as_mut_ptr())
    };
    let mut args = [cleanup];
    let r = unsafe { reactive::on_cleanup(cx, UNDEFINED, 1, args.as_mut_ptr()) };
    unsafe {
        qjs::JS_FreeValue(cx, r);
        qjs::JS_FreeValue(cx, cleanup);
    }
    let mut data = [
        arg(argc, argv, 0),
        arg(argc, argv, 1),
        arg(argc, argv, 2),
        rows,
    ];
    let func = unsafe { qjs::JS_NewCFunctionData(cx, Some(each_run), 0, 0, 4, data.as_mut_ptr()) };
    let rows_memo = reactive::memo(cx, func, false);
    // SAFETY: a new callable handle owning `rows` and `rows_memo`.
    let handle = unsafe {
        let obj = qjs::JS_NewObjectClass(cx, dom(cx).classes.each_handle as _);
        if qjs::JS_IsException(obj) || qjs::JS_IsException(rows_memo) {
            // Out of memory: nothing will own them, so they go now.
            qjs::JS_FreeValue(cx, rows);
            qjs::JS_FreeValue(cx, rows_memo);
            if qjs::JS_IsException(obj) {
                return obj;
            }
            qjs::JS_FreeValue(cx, obj);
            return qjs::JS_EXCEPTION;
        }
        let h = EachHandle { rows, rows_memo };
        qjs::JS_SetOpaque(obj, Box::into_raw(Box::new(h)) as *mut c_void);
        obj
    };
    reactive::finish_value(cx, handle)
}

/// Disposes a row (taken).
fn dispose_row(cx: *mut JsContext, row: Row) {
    if row.placeholder == 0 {
        reactive::dispose_owner(cx, row.owner);
    } else {
        dom(cx).pending_rows.borrow_mut().remove(&row.placeholder);
    }
    for v in [row.key_value, row.item, row.index, row.output] {
        // SAFETY: values the row owned.
        unsafe { qjs::JS_FreeValue(cx, v) };
    }
}

unsafe extern "C" fn each_dispose(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: one data value (`each`).
    let p = each_data(cx, unsafe { *data });
    if !p.is_null() {
        let (rows, old_shown) = unsafe {
            let old_shown = match std::mem::replace(&mut (*p).mount, EachMount::None) {
                EachMount::Direct { shown, .. } => Some(shown),
                EachMount::None | EachMount::Shared => None,
            };
            (std::mem::take(&mut (*p).rows), old_shown)
        };
        for row in rows {
            dispose_row(cx, row);
        }
        if let Some(old_shown) = old_shown {
            unsafe { qjs::JS_FreeValue(cx, old_shown) };
        }
    }
    UNDEFINED
}

/// Records a pending placeholder node's current index in `EachData::rows`.
#[inline]
fn set_placeholder_row(cx: *mut JsContext, node: JsValue, row_idx: usize) {
    let np = node_ptr(cx, node);
    if !np.is_null() {
        // SAFETY: live placeholder node data, updated briefly.
        unsafe { (*np).placeholder_row = row_idx as u32 };
    }
}

/// The placeholder of a row of `rows` (borrowed) not rendered yet at `row_idx`,
/// and its id (owned).
fn placeholder(
    cx: *mut JsContext,
    rows: JsValue,
    row_idx: usize,
) -> Result<(JsValue, NodeId), JsValue> {
    let node = create_element(cx, Tag::View)?;
    let np = node_ptr(cx, node);
    let id = if !np.is_null() {
        // SAFETY: freshly created live node data.
        unsafe {
            (*np).placeholder_row = row_idx as u32;
            (*np).recycle_flags = FLAG_NO_RECYCLE;
            (*np).id
        }
    } else {
        DETACHED
    };
    if let Err(e) = push_op(cx, Op::Placeholder { id }) {
        // SAFETY: ours.
        unsafe { qjs::JS_FreeValue(cx, node) };
        return Err(e);
    }
    dom(cx).pending_rows.borrow_mut().insert(id, rows);
    Ok((node, id))
}

/// Updates a reused row's item and index signals (or raw pending values).
#[inline]
fn update_reused_row(cx: *mut JsContext, row: &mut Row, item: JsValue, i: usize) {
    if row.placeholder != 0 {
        // SAFETY: live values; skip dup/free when item is identical.
        if !unsafe { qjs::JS_IsStrictEqual(cx, row.item, item) } {
            let old_item = std::mem::replace(&mut row.item, unsafe { qjs::JS_DupValue(cx, item) });
            unsafe { qjs::JS_FreeValue(cx, old_item) };
        }
        row.index = qjs::JS_NewFloat64(i as f64);
    } else {
        if !unsafe { qjs::JS_IsStrictEqual(cx, reactive::peek(cx, row.item), item) } {
            reactive::set_signal(cx, row.item, unsafe { qjs::JS_DupValue(cx, item) });
        }
        let index = qjs::JS_NewFloat64(i as f64);
        if !unsafe { qjs::JS_IsStrictEqual(cx, reactive::peek(cx, row.index), index) } {
            reactive::set_signal(cx, row.index, index);
        }
    }
}

/// What a row keeps as its output (owned; takes `output`), made under the
/// row's root: a function that makes nodes (an `<If>` whose branch is an
/// expression, a component's `children` shown by one) gets an
/// [`item_memo`], and so does each function of an array, at any depth.
/// Whoever calls such a function owns the nodes it makes: called by the
/// parent's effect, or by memos the parent made anew on each structural
/// run, it would make them again whenever a row came or went or a sibling
/// of the list changed. The parent reads these memos as they are
/// ([`item_run`], [`show_each`]). Nodes, and `<Each>` handles, whose rows
/// own their outputs, stay as they are.
fn own_row_output(cx: *mut JsContext, output: JsValue, depth: u32) -> JsValue {
    // SAFETY: inline checks of a live value.
    if unsafe { qjs::JS_IsFunction(cx, output) } {
        if node_ptr(cx, output).is_null() && each_handle(cx, output).is_null() {
            return item_memo(cx, output);
        }
        return output;
    }
    if !is_dynamic(cx, output, depth) {
        return output;
    }
    let Some(items) = array_items(cx, output) else {
        // Too long: left as it is, and rendering it reports the error.
        // SAFETY: frees the pending exception.
        unsafe { qjs::JS_FreeValue(cx, qjs::JS_GetException(cx)) };
        return output;
    };
    // SAFETY: the copy holds what it needs of `output`.
    unsafe { qjs::JS_FreeValue(cx, output) };
    let items = items
        .into_iter()
        .map(|v| own_row_output(cx, v, depth + 1))
        .collect();
    new_array(cx, items)
}

/// Creates a new row (placeholder when lazy past [`EAGER_ROWS`], otherwise
/// rendered eagerly); takes ownership of `key_value`.
#[allow(clippy::too_many_arguments)]
fn create_each_row(
    cx: *mut JsContext,
    rows: JsValue,
    render: JsValue,
    item: JsValue,
    i: usize,
    key: Key,
    key_value: JsValue,
    lazy: bool,
) -> Result<Row, JsValue> {
    if lazy && i >= EAGER_ROWS {
        match placeholder(cx, rows, i) {
            Ok((output, ph_id)) => Ok(Row {
                key,
                key_value,
                item: unsafe { qjs::JS_DupValue(cx, item) },
                index: qjs::JS_NewFloat64(i as f64),
                owner: 0,
                output,
                placeholder: ph_id,
            }),
            Err(e) => {
                unsafe { qjs::JS_FreeValue(cx, key_value) };
                Err(e)
            }
        }
    } else {
        let item_signal = reactive::new_signal(cx, item);
        let index_signal = reactive::new_signal(cx, qjs::JS_NewFloat64(i as f64));
        let (owner, output) = reactive::with_root(cx, || {
            let mut args = [item_signal, index_signal];
            // SAFETY: call of the live render function.
            let output = unsafe { qjs::JS_Call(cx, render, UNDEFINED, 2, args.as_mut_ptr()) };
            own_row_output(cx, output, 0)
        });
        let row = Row {
            key,
            key_value,
            item: item_signal,
            index: index_signal,
            owner,
            output: UNDEFINED,
            placeholder: 0,
        };
        if unsafe { qjs::JS_IsException(output) } {
            dispose_row(cx, row);
            Err(output)
        } else {
            Ok(Row { output, ..row })
        }
    }
}

/// The rows' memo: keys the items, keeps the rows of the keys that stay
/// (using common-prefix/suffix fast paths and flat linked-list key buckets for
/// the changed middle), renders the new ones (or makes their placeholders);
/// returns its structural run count so updates that only touch item signals do
/// not re-run reconciliation.
unsafe extern "C" fn each_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: four data values (`each`).
    let (list, render, key_fn, rows) = unsafe { (*data, *data.add(1), *data.add(2), *data.add(3)) };
    let items = unsafe { qjs::JS_Call(cx, list, UNDEFINED, 0, ptr::null_mut()) };
    if unsafe { qjs::JS_IsException(items) } {
        return items;
    }
    let items_v = array_items(cx, items);
    unsafe { qjs::JS_FreeValue(cx, items) };
    let Some(items_v) = items_v else {
        return qjs::JS_EXCEPTION;
    };
    let keyed = unsafe { qjs::JS_IsFunction(cx, key_fn) };
    // SAFETY: a borrowed value, read when it is a string.
    let by_index = !keyed
        && unsafe { qjs::JS_IsString(key_fn) }
        && to_string(cx, key_fn).as_deref() == Some("index");
    let lazy = dom(cx).lazy_rows.get();
    {
        let p = each_data(cx, rows);
        // SAFETY: live data, reached briefly.
        unsafe {
            (*p).owner = reactive::current_owner(cx);
            (*p).boundary = reactive::owner_handle(cx);
        }
    }
    let result = reactive::untracked_with(cx, || {
        let p = each_data(cx, rows);
        let (mut old, mut scratch_next) = unsafe {
            (
                std::mem::take(&mut (*p).rows),
                std::mem::take(&mut (*p).scratch_next),
            )
        };
        let old_len = old.len();
        let new_len = items_v.len();
        let mut failed: Option<JsValue> = None;
        let (new_rows, structure_changed) = if by_index {
            // `key="index"`: every row `0..min(old_len, new_len)` keeps its
            // key and position; no hash map needed.
            let keep = old_len.min(new_len);
            if new_len < old_len {
                for row in old.drain(new_len..) {
                    dispose_row(cx, row);
                }
            }
            for (i, (row, &item)) in old.iter_mut().zip(&items_v[..keep]).enumerate() {
                update_reused_row(cx, row, item, i);
            }
            if new_len > old_len {
                old.reserve(new_len - old_len);
                if lazy && new_len > EAGER_ROWS {
                    let lazy_new = new_len - old_len.max(EAGER_ROWS);
                    dom(cx).pending_rows.borrow_mut().reserve(lazy_new);
                }
                for (i, &item) in items_v.iter().enumerate().skip(old_len) {
                    let kv = qjs::JS_NewFloat64(i as f64);
                    let key = Key::Number((i as f64).to_bits());
                    match create_each_row(cx, rows, render, item, i, key, kv, lazy) {
                        Ok(row) => old.push(row),
                        Err(e) => {
                            failed = Some(e);
                            break;
                        }
                    }
                }
            }
            (old, old_len != new_len)
        } else {
            // 1. Common prefix fast path: match keys in place without hashing
            //    or allocating `Box<str>` for string keys.
            let mut start = 0usize;
            let mut first_unmatched_kv: Option<JsValue> = None;
            while start < old_len && start < new_len {
                let item = items_v[start];
                if keyed {
                    let mut args = [item, qjs::JS_NewFloat64(start as f64)];
                    // SAFETY: call of borrowed key function with live values.
                    let k = unsafe { qjs::JS_Call(cx, key_fn, UNDEFINED, 2, args.as_mut_ptr()) };
                    if unsafe { qjs::JS_IsException(k) } {
                        failed = Some(k);
                        break;
                    }
                    if key_matches_row(cx, &old[start], k) {
                        unsafe { qjs::JS_FreeValue(cx, k) };
                        update_reused_row(cx, &mut old[start], item, start);
                        start += 1;
                    } else {
                        first_unmatched_kv = Some(k);
                        break;
                    }
                } else if key_matches_row(cx, &old[start], item) {
                    update_reused_row(cx, &mut old[start], item, start);
                    start += 1;
                } else {
                    break;
                }
            }

            if failed.is_some() {
                for row in old.drain(start..) {
                    dispose_row(cx, row);
                }
                (old, true)
            } else if start == old_len && start == new_len {
                // Every row matched in place: zero allocations, zero map work,
                // and no DOM reconciliation needed.
                (old, false)
            } else if start == new_len {
                // Pure truncation at the end.
                for row in old.drain(new_len..) {
                    dispose_row(cx, row);
                }
                (old, true)
            } else if start == old_len {
                // Initial mount (`old_len == 0`) or pure append at the end.
                old.reserve(new_len - old_len);
                if lazy && new_len > EAGER_ROWS {
                    let lazy_new = new_len - old_len.max(EAGER_ROWS);
                    dom(cx).pending_rows.borrow_mut().reserve(lazy_new);
                }
                for (i, &item) in items_v.iter().enumerate().skip(old_len) {
                    let kv = if keyed {
                        let mut args = [item, qjs::JS_NewFloat64(i as f64)];
                        let k =
                            unsafe { qjs::JS_Call(cx, key_fn, UNDEFINED, 2, args.as_mut_ptr()) };
                        if unsafe { qjs::JS_IsException(k) } {
                            failed = Some(k);
                            break;
                        }
                        k
                    } else {
                        unsafe { qjs::JS_DupValue(cx, item) }
                    };
                    let key = Key::of(cx, kv);
                    match create_each_row(cx, rows, render, item, i, key, kv, lazy) {
                        Ok(row) => old.push(row),
                        Err(e) => {
                            failed = Some(e);
                            break;
                        }
                    }
                }
                (old, true)
            } else {
                // Unmatched items remain on both sides: evaluate remaining key
                // functions in index order, trim the common suffix, and match
                // only the changed middle with flat linked-list buckets.
                let mut rem_kvs = if keyed {
                    let mut kvs = Vec::with_capacity(new_len - start);
                    if let Some(k) = first_unmatched_kv.take() {
                        kvs.push(k);
                    }
                    for (i, &item) in items_v.iter().enumerate().skip(start + 1) {
                        let mut args = [item, qjs::JS_NewFloat64(i as f64)];
                        let k =
                            unsafe { qjs::JS_Call(cx, key_fn, UNDEFINED, 2, args.as_mut_ptr()) };
                        if unsafe { qjs::JS_IsException(k) } {
                            failed = Some(k);
                            break;
                        }
                        kvs.push(k);
                    }
                    kvs
                } else {
                    Vec::new()
                };

                if failed.is_some() {
                    free_values(cx, rem_kvs);
                    for row in old.drain(start..) {
                        dispose_row(cx, row);
                    }
                    (old, true)
                } else {
                    // 2. Common suffix fast path.
                    let max_end = (old_len - start).min(new_len - start);
                    let mut end = 0usize;
                    while end < max_end {
                        let old_idx = old_len - 1 - end;
                        let new_idx = new_len - 1 - end;
                        let kv = if keyed {
                            rem_kvs[new_idx - start]
                        } else {
                            items_v[new_idx]
                        };
                        if key_matches_row(cx, &old[old_idx], kv) {
                            end += 1;
                        } else {
                            break;
                        }
                    }
                    let old_end = old_len - end;
                    let new_end = new_len - end;
                    let old_mid_len = old_end - start;
                    let new_mid_len = new_end - start;

                    // 3. Match the changed middle with flat linked-list buckets
                    //    borrowing `&Key` from `old` (zero `Key` clones, zero
                    //    per-key `Vec<usize>` heap allocations).
                    let (mut new_mid_keys, matched) = if old_mid_len > 0 && new_mid_len > 0 {
                        let mut keys = Vec::with_capacity(new_mid_len);
                        for j in 0..new_mid_len {
                            let kv = if keyed {
                                rem_kvs[j]
                            } else {
                                items_v[start + j]
                            };
                            keys.push(Key::of(cx, kv));
                        }
                        scratch_next.clear();
                        scratch_next.resize(old_mid_len, NO_ROW);
                        let mut head: FxHashMap<&Key, u32> =
                            FxHashMap::with_capacity_and_hasher(old_mid_len, Default::default());
                        for local_i in (0..old_mid_len).rev() {
                            let k = &old[start + local_i].key;
                            scratch_next[local_i] =
                                head.insert(k, local_i as u32).unwrap_or(NO_ROW);
                        }
                        let mut m = Vec::with_capacity(new_mid_len);
                        for key in &keys {
                            let found = match head.get_mut(key) {
                                Some(first) if *first != NO_ROW => {
                                    let idx = *first;
                                    *first = scratch_next[idx as usize];
                                    idx
                                }
                                _ => NO_ROW,
                            };
                            m.push(found);
                        }
                        (keys, m)
                    } else {
                        (Vec::new(), Vec::new())
                    };

                    // 4. Assemble prefix + middle + suffix into `new_rows`.
                    let mut old_iter = old.into_iter();
                    let mut new_rows = Vec::with_capacity(new_len);
                    new_rows.extend(old_iter.by_ref().take(start));

                    if old_mid_len == 0 {
                        // Pure middle/front insertion (e.g. prepend).
                        for (j, &item) in items_v[start..new_end].iter().enumerate() {
                            let i = start + j;
                            let kv = if keyed {
                                std::mem::replace(&mut rem_kvs[j], UNDEFINED)
                            } else {
                                unsafe { qjs::JS_DupValue(cx, item) }
                            };
                            let key = Key::of(cx, kv);
                            match create_each_row(cx, rows, render, item, i, key, kv, lazy) {
                                Ok(row) => new_rows.push(row),
                                Err(e) => {
                                    failed = Some(e);
                                    break;
                                }
                            }
                        }
                    } else if new_mid_len == 0 {
                        // Pure middle/front deletion.
                        for row in old_iter.by_ref().take(old_mid_len) {
                            dispose_row(cx, row);
                        }
                    } else {
                        let mut mid_old: Vec<Option<Row>> =
                            old_iter.by_ref().take(old_mid_len).map(Some).collect();
                        for j in 0..new_mid_len {
                            let i = start + j;
                            let item = items_v[i];
                            let m = matched[j];
                            if m != NO_ROW {
                                let mut row = mid_old[m as usize].take().expect("matched once");
                                update_reused_row(cx, &mut row, item, i);
                                if row.placeholder != 0 {
                                    set_placeholder_row(cx, row.output, i);
                                }
                                new_rows.push(row);
                            } else {
                                let kv = if keyed {
                                    std::mem::replace(&mut rem_kvs[j], UNDEFINED)
                                } else {
                                    unsafe { qjs::JS_DupValue(cx, item) }
                                };
                                let key = std::mem::replace(&mut new_mid_keys[j], Key::Other(0, 0));
                                match create_each_row(cx, rows, render, item, i, key, kv, lazy) {
                                    Ok(row) => new_rows.push(row),
                                    Err(e) => {
                                        failed = Some(e);
                                        break;
                                    }
                                }
                            }
                        }
                        for row in mid_old.into_iter().flatten() {
                            dispose_row(cx, row);
                        }
                    }

                    if failed.is_some() {
                        for row in old_iter {
                            dispose_row(cx, row);
                        }
                    } else {
                        let shifted = old_end != new_end;
                        for (k, mut row) in old_iter.enumerate() {
                            let i = new_end + k;
                            update_reused_row(cx, &mut row, items_v[i], i);
                            if shifted && row.placeholder != 0 {
                                set_placeholder_row(cx, row.output, i);
                            }
                            new_rows.push(row);
                        }
                    }

                    free_values(cx, rem_kvs);
                    (new_rows, true)
                }
            }
        };

        let p = each_data(cx, rows);
        // SAFETY: live data, reached briefly.
        let runs = unsafe {
            (*p).rows = new_rows;
            (*p).scratch_next = scratch_next;
            if structure_changed || failed.is_some() || (*p).runs == 0 {
                (*p).runs = (*p).runs.wrapping_add(1);
            }
            (*p).runs
        };
        failed.unwrap_or(qjs::JS_NewFloat64(runs as f64))
    });
    free_values(cx, items_v);
    result
}

enum PendingError {
    /// The row's render function threw (exception pending), with its boundary.
    Render((u32, u32)),
    /// An in-place DOM op failed (e.g. `max_op_values` exceeded); the taken
    /// exception value is held here so `batch_with` finishes cleanly before
    /// re-throwing.
    Dom(JsValue),
}

/// Renders the rows whose placeholders the core would make now
/// (`JsEvent::Rows`), in one batch: rows mounted directly in a [`ShownData`]
/// replace their placeholders in place in O(1); any others bump `version` once
/// at the end. A row's failure goes to the error boundary around its `<Each>`;
/// `Err` (pending) when none catches it.
pub(crate) fn render_rows(cx: *mut JsContext, ids: &[NodeId]) -> Result<(), JsValue> {
    // The each objects and the placeholders of theirs asked for.
    let mut groups: Vec<(JsValue, Vec<NodeId>)> = Vec::new();
    {
        let mut pending = dom(cx).pending_rows.borrow_mut();
        for &id in ids {
            let Some(each) = pending.remove(&id) else {
                continue;
            };
            match groups.iter_mut().find(|(e, _)| same(*e, each)) {
                Some((_, ids)) => ids.push(id),
                None => groups.push((each, vec![id])),
            }
        }
    }
    for (each, _) in &groups {
        // SAFETY: kept alive while its rows render.
        unsafe { qjs::JS_DupValue(cx, *each) };
    }
    // Failures with the boundaries that may catch them, taken at once so
    // the other rows render.
    let mut failures = Vec::new();
    let mut dom_error: Option<JsValue> = None;
    reactive::batch_with(cx, || {
        'groups: for (each, ids) in &groups {
            let mut needs_reconcile = false;
            for &id in ids {
                match render_pending(cx, *each, id) {
                    Ok(reconcile_needed) => needs_reconcile |= reconcile_needed,
                    Err(PendingError::Render(boundary)) => {
                        // SAFETY: the exception pending, taken.
                        failures.push((unsafe { qjs::JS_GetException(cx) }, boundary));
                    }
                    Err(PendingError::Dom(e)) => {
                        dom_error = Some(e);
                        break 'groups;
                    }
                }
            }
            if needs_reconcile {
                let p = each_data(cx, *each);
                if !p.is_null() {
                    // SAFETY: live data; the signal is the each object's.
                    let version = unsafe { (*p).version };
                    let n = reactive::peek_number(cx, version).unwrap_or(0.0);
                    reactive::set_signal(cx, version, qjs::JS_NewFloat64(n + 1.0));
                }
            }
        }
    });
    free_values(cx, groups.into_iter().map(|(each, _)| each).collect());
    let r = reactive::finish_value(cx, UNDEFINED);
    if unsafe { qjs::JS_IsException(r) } {
        if let Some(e) = dom_error {
            unsafe { qjs::JS_FreeValue(cx, e) };
        }
        free_values(cx, failures.into_iter().map(|(e, _)| e).collect());
        return Err(r);
    }
    if let Some(e) = dom_error {
        free_values(cx, failures.into_iter().map(|(f, _)| f).collect());
        // SAFETY: re-throws the captured DOM exception.
        return Err(unsafe { qjs::JS_Throw(cx, e) });
    }
    let mut uncaught = None;
    for (e, boundary) in failures {
        if uncaught.is_some() {
            // SAFETY: ours; the first one uncaught is pending.
            unsafe { qjs::JS_FreeValue(cx, e) };
            continue;
        }
        // SAFETY: the throw takes the exception.
        let thrown = unsafe { qjs::JS_Throw(cx, e) };
        if !reactive::catch_pending(cx, boundary) {
            uncaught = Some(thrown);
        }
    }
    uncaught.map_or(Ok(()), Err)
}

/// Locates the index of pending placeholder `id` in `d.rows` in O(1) via the
/// placeholder node's `placeholder_row` slot in `Dom::nodes`.
#[inline]
fn pending_row_index(cx: *mut JsContext, d: &EachData, id: NodeId) -> Option<usize> {
    let np = dom(cx).by_id(id);
    if np.is_null() {
        return None;
    }
    // SAFETY: live placeholder node data, read briefly.
    let idx = unsafe { (*np).placeholder_row as usize };
    d.rows
        .get(idx)
        .is_some_and(|r| r.placeholder == id)
        .then_some(idx)
}

/// Renders the row of `each` (borrowed) whose placeholder is `id`, if it
/// is still there; returns `Ok(false)` when the placeholder was replaced in
/// place in O(1), `Ok(true)` when the caller should bump `version` to reconcile,
/// or `Err` on failure.
fn render_pending(cx: *mut JsContext, each: JsValue, id: NodeId) -> Result<bool, PendingError> {
    let p = each_data(cx, each);
    if p.is_null() {
        return Ok(false);
    }
    // SAFETY: live data, reached briefly; O(1) lookup via `placeholder_row`.
    let (item, index, render, owner, boundary) = unsafe {
        let d = &*p;
        let Some(row_idx) = pending_row_index(cx, d, id) else {
            return Ok(false);
        };
        let row = &d.rows[row_idx];
        (
            qjs::JS_DupValue(cx, row.item),
            qjs::JS_DupValue(cx, row.index),
            qjs::JS_DupValue(cx, d.render),
            d.owner,
            d.boundary,
        )
    };
    let item_signal = reactive::new_signal(cx, item);
    let index_signal = reactive::new_signal(cx, index);
    // SAFETY: dups the signals hold their own of.
    unsafe {
        qjs::JS_FreeValue(cx, item);
        qjs::JS_FreeValue(cx, index);
    }
    let (root, output) = reactive::untracked_with(cx, || {
        reactive::with_root_under(cx, owner, || {
            let mut args = [item_signal, index_signal];
            // SAFETY: a call of the live render function.
            let output = unsafe { qjs::JS_Call(cx, render, UNDEFINED, 2, args.as_mut_ptr()) };
            own_row_output(cx, output, 0)
        })
    });
    unsafe { qjs::JS_FreeValue(cx, render) };
    let failed = unsafe { qjs::JS_IsException(output) };
    // The row as it is now: what the render ran may have changed the rows.
    let p = each_data(cx, each);
    // SAFETY: live data, reached briefly; what it held is freed after.
    let replaced = unsafe {
        (!failed && !p.is_null())
            .then(|| pending_row_index(cx, &*p, id))
            .flatten()
            .map(|row_idx| {
                let d = &mut *p;
                let row = &mut d.rows[row_idx];
                row.placeholder = 0;
                row.owner = root;
                let old_item = std::mem::replace(&mut row.item, item_signal);
                let old_index = std::mem::replace(&mut row.index, index_signal);
                let old_output = std::mem::replace(&mut row.output, output);
                let mount = match d.mount {
                    EachMount::Direct {
                        parent,
                        shown,
                        offset,
                    } => Some((parent, shown, offset)),
                    EachMount::None | EachMount::Shared => None,
                };
                (row_idx, old_item, old_index, old_output, mount)
            })
    };
    match replaced {
        Some((row_idx, old_item, old_index, old_placeholder, mount)) => {
            // Free the old raw item/index values immediately; keep
            // `old_placeholder` alive across in-place DOM replacement.
            unsafe {
                qjs::JS_FreeValue(cx, old_item);
                qjs::JS_FreeValue(cx, old_index);
            }
            let replaced_in_place =
                try_replace_placeholder_in_place(cx, mount, row_idx, old_placeholder, output);
            unsafe { qjs::JS_FreeValue(cx, old_placeholder) };
            match replaced_in_place {
                Ok(true) => Ok(false),
                Ok(false) => Ok(true),
                Err(_) => Err(PendingError::Dom(unsafe { qjs::JS_GetException(cx) })),
            }
        }
        None => {
            reactive::dispose_owner(cx, root);
            // SAFETY: ours (the output an exception value when it failed).
            unsafe {
                qjs::JS_FreeValue(cx, item_signal);
                qjs::JS_FreeValue(cx, index_signal);
                if !failed {
                    qjs::JS_FreeValue(cx, output);
                }
            }
            if failed {
                Err(PendingError::Render(boundary))
            } else {
                Ok(false)
            }
        }
    }
}

/// Replaces `old_placeholder` with detached single node `new_output` directly
/// in `parent` and `shown` in O(1); returns `Ok(true)` if handled in place,
/// `Ok(false)` if the caller should bump `version` to reconcile, or `Err` on a
/// DOM op limit error.
fn try_replace_placeholder_in_place(
    cx: *mut JsContext,
    mount: Option<(NodeId, JsValue, usize)>,
    row_idx: usize,
    old_placeholder: JsValue,
    new_output: JsValue,
) -> Result<bool, JsValue> {
    let Some((parent_id, shown, offset)) = mount else {
        return Ok(false);
    };
    let out_p = node_ptr(cx, new_output);
    // Only single freshly-detached DOM nodes swap in place; nulls, text,
    // arrays, functions, or already-attached nodes fall back to reconcile.
    if out_p.is_null() || unsafe { !(*out_p).parent_ptr.is_null() } {
        return Ok(false);
    }
    let parent_ptr = dom(cx).by_id(parent_id);
    if parent_ptr.is_null() {
        return Ok(false);
    }
    let parent_val = unsafe { (*parent_ptr).object };
    let actual_parent = content_of(cx, parent_val, old_placeholder);
    let actual_parent_ptr = node_ptr(cx, actual_parent);
    let old_p = node_ptr(cx, old_placeholder);
    if old_p.is_null()
        || actual_parent_ptr.is_null()
        || unsafe { (*old_p).parent_ptr != actual_parent_ptr }
    {
        return Ok(false);
    }
    let sp = shown_data(cx, shown);
    let Some(shown_idx) = offset.checked_add(row_idx) else {
        return Ok(false);
    };
    let shown_matches = !sp.is_null()
        && unsafe {
            let nodes = &(*sp).nodes;
            nodes
                .get(shown_idx)
                .is_some_and(|&n| same(n, old_placeholder))
        };
    if !shown_matches {
        return Ok(false);
    }
    let next = next_sibling(cx, old_placeholder);
    remove_child(cx, parent_val, old_placeholder)?;
    insert_before(cx, parent_val, new_output, next)?;
    // SAFETY: `shown_idx` is in bounds and `new_output` is live (`EachData`
    // owns a refcount); free the displaced refcount after replacing.
    let displaced = unsafe {
        let nodes = &mut (*sp).nodes;
        std::mem::replace(&mut nodes[shown_idx], qjs::JS_DupValue(cx, new_output))
    };
    unsafe { qjs::JS_FreeValue(cx, displaced) };
    Ok(true)
}

// --- Context ----------------------------------------------------------------------

/// A context's default value (owned).
struct ContextData {
    default: JsValue,
}

unsafe extern "C" fn context_finalize(rt: *mut qjs::JSRuntime, obj: JsValue) {
    // SAFETY: the opaque of a context object is its boxed data.
    let p = unsafe { qjs::JS_GetOpaque(obj, qjs::JS_GetClassID(obj)) } as *mut ContextData;
    if !p.is_null() {
        let data = unsafe { Box::from_raw(p) };
        unsafe { qjs::JS_FreeValueRT(rt, data.default) };
    }
}

unsafe extern "C" fn context_mark(rt: *mut qjs::JSRuntime, obj: JsValue, mark: qjs::JS_MarkFunc) {
    // SAFETY: as in the finalizer.
    let p = unsafe { qjs::JS_GetOpaque(obj, qjs::JS_GetClassID(obj)) } as *const ContextData;
    if !p.is_null() {
        unsafe { qjs::JS_MarkValue(rt, (*p).default, mark) };
    }
}

/// Calling a context: its nearest provided value, else the default.
unsafe extern "C" fn context_call(
    cx: *mut JsContext,
    func: JsValue,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _flags: c_int,
) -> JsValue {
    if let Some(v) = reactive::lookup(cx, func) {
        return v;
    }
    // SAFETY: the opaque of a context object.
    let p = unsafe { qjs::JS_GetOpaque(func, dom(cx).classes.context) } as *const ContextData;
    if p.is_null() {
        return UNDEFINED;
    }
    unsafe { qjs::JS_DupValue(cx, (*p).default) }
}

/// Gives context `kept` the default of context `from` (development
/// updates keep a context's identity).
pub(crate) fn set_context_default(cx: *mut JsContext, kept: JsValue, from: JsValue) {
    let class = dom(cx).classes.context;
    // SAFETY: the opaques of context objects; the old default is freed.
    unsafe {
        let (k, f) = (
            qjs::JS_GetOpaque(kept, class) as *mut ContextData,
            qjs::JS_GetOpaque(from, class) as *const ContextData,
        );
        if k.is_null() || f.is_null() || std::ptr::eq(k, f) {
            return;
        }
        let old = std::mem::replace(&mut (*k).default, qjs::JS_DupValue(cx, (*f).default));
        qjs::JS_FreeValue(cx, old);
    }
}

/// `context(default)`: a context, read by calling it; `<Ctx.Provider
/// value={…}>` provides a value to what it renders.
pub(crate) unsafe extern "C" fn context(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    // SAFETY: a new object of the context class owning its boxed data; the
    // provider function keeps a dup of it.
    unsafe {
        let obj = qjs::JS_NewObjectClass(cx, dom(cx).classes.context as _);
        if qjs::JS_IsException(obj) {
            return obj;
        }
        let data = Box::new(ContextData {
            default: qjs::JS_DupValue(cx, arg(argc, argv, 0)),
        });
        qjs::JS_SetOpaque(obj, Box::into_raw(data) as *mut c_void);
        let mut fdata = [obj];
        let provider = qjs::JS_NewCFunctionData(cx, Some(provider), 1, 0, 1, fdata.as_mut_ptr());
        if qjs::JS_IsException(provider)
            || qjs::JS_SetPropertyStr(cx, obj, c"Provider".as_ptr(), provider) < 0
        {
            qjs::JS_FreeValue(cx, obj);
            return qjs::JS_EXCEPTION;
        }
        obj
    }
}

/// A provider component: `{ value, children }`.
unsafe extern "C" fn provider(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: one data value (`context`); the function keeps dups.
    let mut fdata = [unsafe { *data }, arg(argc, argv, 0)];
    let func =
        unsafe { qjs::JS_NewCFunctionData(cx, Some(provider_run), 0, 0, 2, fdata.as_mut_ptr()) };
    let rendered = reactive::render_effect(cx, func);
    reactive::finish_value(cx, rendered)
}

/// The provider's owner: sets the value, then renders the children under it
/// (so functions among them run with the value in reach). Two memos: one
/// reads the children, one flattens what they give, so a function among them
/// that changes does not read the children, and make its siblings, again.
unsafe extern "C" fn provider_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: two data values (`provider`); values got are freed.
    let (key, props) = unsafe { (*data, *data.add(1)) };
    reactive::untracked_with(cx, || unsafe {
        let value = qjs::JS_GetPropertyStr(cx, props, c"value".as_ptr());
        if qjs::JS_IsException(value) {
            return value;
        }
        reactive::provide(cx, key, value);
        qjs::JS_FreeValue(cx, value);
        let children = children_memo(cx, props);
        if qjs::JS_IsException(children) {
            return children;
        }
        let mut fdata = [children];
        let func = qjs::JS_NewCFunctionData(cx, Some(children_run), 0, 0, 1, fdata.as_mut_ptr());
        qjs::JS_FreeValue(cx, children);
        reactive::memo(cx, func, false)
    })
}

/// A memo of `props.children` (owned), made under the owner that set a
/// context for them (an `ErrorBoundary`, a `Loading`, a provider, a
/// `<Window>` off the desktops): it reads them, so that owner does not run
/// again, which would set the context again on top of itself.
pub(crate) fn children_memo(cx: *mut JsContext, props: JsValue) -> JsValue {
    let mut data = [props];
    // SAFETY: the function keeps a dup of the props; the memo takes it.
    let func =
        unsafe { qjs::JS_NewCFunctionData(cx, Some(read_children), 0, 0, 1, data.as_mut_ptr()) };
    if unsafe { qjs::JS_IsException(func) } {
        return func;
    }
    reactive::memo(cx, func, false)
}

/// A run of a [`children_memo`]. Tracked: a lone child's getter holds the
/// app's expression as written (`{items().map(..)}`), with no effect of its
/// own, so it is read again when what it reads changes. A function among
/// the children gets a memo of its own here, so that it runs under the
/// context too, and a change in it makes none of its siblings again.
///
/// A getter that throws keeps the memo's last value, and its error goes to
/// the boundary above: a memo that fails runs again when it is read, and
/// the children would render twice.
unsafe extern "C" fn read_children(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: one data value (`children_memo`); values got are owned.
    unsafe {
        let owner = reactive::owner_handle(cx);
        let children = qjs::JS_GetPropertyStr(cx, *data, c"children".as_ptr());
        if qjs::JS_IsException(children) {
            reactive::fail_running(cx, owner);
            return qjs::JS_DupValue(cx, arg(argc, argv, 0));
        }
        if qjs::JS_IsFunction(cx, children) && node_ptr(cx, children).is_null() {
            return item_memo(cx, children);
        }
        match memoize_items(cx, children, 1) {
            Some(memos) => {
                qjs::JS_FreeValue(cx, children);
                memos
            }
            None => children,
        }
    }
}

/// Unwraps children: functions called (tracked), arrays flattened.
unsafe extern "C" fn children_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: one data value.
    let children = unsafe { *data };
    let mut items = Vec::new();
    let mut keep = Vec::new();
    let resolved = resolve(cx, children, &mut items, &mut keep, 0);
    // Text stays text (the insert makes its nodes); nodes are kept.
    let out = resolved.map(|()| {
        items
            .into_iter()
            .map(|item| match item {
                // SAFETY: a dup for the array.
                Item::Node(v) => unsafe { qjs::JS_DupValue(cx, v) },
                Item::Text(t) => unsafe {
                    qjs::JS_NewStringLen(cx, t.as_ptr().cast(), t.len() as _)
                },
            })
            .collect::<Vec<_>>()
    });
    free_values(cx, keep);
    match out {
        Ok(values) => new_array(cx, values),
        Err(e) => e,
    }
}

// --- Mounting -----------------------------------------------------------------------

/// `mount(App, props)`: renders `App` into the surface; returns a function
/// that removes it.
pub(crate) unsafe extern "C" fn mount(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let d = dom(cx);
    if d.rtl.get().is_none() {
        d.send_direction();
    }
    let (app, props) = (arg(argc, argv, 0), arg(argc, argv, 1));
    // A hot update running the module again keeps what it mounted.
    if let Some(dispose) = crate::hot::reuse(cx, app, props) {
        return dispose;
    }
    let root = d.root.get();
    let windowed = {
        let env = crate::env::current(cx);
        !d.inline_root && env.os.is_desktop() && env.idiom != nsh_core::platform::Idiom::Terminal
    };
    // Dups of the root's children for the dispose function.
    let before = dup_children(cx, node_ptr(cx, root));
    let (owner, result) = reactive::with_root(
        cx,
        || -> Result<Option<crate::window::Implicit>, JsValue> {
            // A standalone desktop app root is a host: its content is top-level
            // `<Window>` scenes, each with a root of its own. A released
            // app that returns views instead is the content of its first
            // window, as it was the main window's before: the runtime
            // opens that window (`main`) around it, unless the root turns
            // out to declare windows of its own.
            let mut implicit = if windowed {
                Some(crate::window::begin_implicit(cx)?)
            } else {
                None
            };
            reset_declared_windows(cx);
            // The first window's node joins the app root before the root
            // renders: what the root inserts, and the effects its dynamics
            // make, go into it rather than the invisible host. A root that
            // declares windows keeps the node as their home, unopened.
            let joined = match implicit.as_ref() {
                Some(implicit) => insert_value(cx, root, implicit.node, None),
                None => Ok(()),
            };
            if let Err(e) = joined {
                if let Some(implicit) = implicit.take() {
                    crate::window::discard_implicit(cx, implicit);
                }
                return Err(e);
            }
            let props = if unsafe { qjs::JS_IsObject(props) } {
                unsafe { qjs::JS_DupValue(cx, props) }
            } else {
                unsafe { qjs::JS_NewObject(cx) }
            };
            let mut args = [props];
            let out = reactive::untracked_with(cx, || unsafe {
                qjs::JS_Call(cx, app, UNDEFINED, 1, args.as_mut_ptr())
            });
            unsafe { qjs::JS_FreeValue(cx, props) };
            if unsafe { qjs::JS_IsException(out) } {
                if let Some(implicit) = implicit.take() {
                    crate::window::discard_implicit(cx, implicit);
                }
                return Err(out);
            }
            let parent = implicit.as_ref().map_or(root, |implicit| implicit.node);
            let r = insert_value(cx, parent, out, None);
            unsafe { qjs::JS_FreeValue(cx, out) };
            if let Err(e) = r {
                if let Some(implicit) = implicit.take() {
                    crate::window::discard_implicit(cx, implicit);
                }
                return Err(e);
            }
            Ok(implicit)
        },
    );
    let implicit = match result {
        Ok(implicit) => implicit,
        Err(e) => {
            free_values(cx, before);
            reactive::dispose_owner(cx, owner);
            return e;
        }
    };
    if let Some(implicit) = implicit {
        if declared_windows(cx) > 0 {
            // The root declares the app's windows: they live in its node,
            // which stays unopened. The old model's main window was not
            // one of an app's windows either.
            if let Err(e) = crate::window::forget_implicit(cx, implicit) {
                free_values(cx, before);
                reactive::dispose_owner(cx, owner);
                return e;
            }
        } else {
            // Views and text, or nothing: the main window a released app
            // rendered in, opened around its content.
            crate::window::finish_implicit(cx, implicit, owner);
        }
    }
    let mut data = [qjs::JS_NewFloat64(owner as f64), new_array(cx, before)];
    // SAFETY: the function keeps dups of `data`.
    let dispose =
        unsafe { qjs::JS_NewCFunctionData(cx, Some(unmount), 0, 0, 2, data.as_mut_ptr()) };
    unsafe { qjs::JS_FreeValue(cx, data[1]) };
    crate::hot::rendered(cx, app, dispose);
    reactive::finish_value(cx, dispose)
}

unsafe extern "C" fn unmount(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: two data values (`mount`).
    let (owner, before) = unsafe { (*data, *data.add(1)) };
    let mut id = 0f64;
    unsafe { qjs::JS_ToFloat64(cx, &mut id, owner) };
    reactive::dispose_owner(cx, id as u32);
    let before = own_items(cx, before);
    let root = dom(cx).root.get();
    let current = dup_children(cx, node_ptr(cx, root));
    let mut result = UNDEFINED;
    for &c in &current {
        if !before.iter().any(|&b| same(b, c))
            && let Err(e) = remove_child(cx, root, c)
        {
            result = e;
            break;
        }
    }
    free_values(cx, current);
    free_values(cx, before);
    result
}

/// `setup(tailwind, theme, appearance, statusBar, app)`: the app's Tailwind
/// theme and the theme of the Rust components (JSON strings, or null), its
/// appearance (`"light"` / `"dark"`, or null), the status bar's default
/// (`nsh.json` `"statusBar"` as a JSON string, or null) and what `appInfo()`
/// reports (JSON, or null), before anything renders.
unsafe extern "C" fn setup(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let app = arg(argc, argv, 4);
    // SAFETY: an inline tag check.
    if unsafe { qjs::JS_IsString(app) }
        && let Some(json) = string_arg(cx, app)
    {
        crate::env::set_app_info(cx, &json);
    }
    let root = dom(cx).root.get();
    for (i, name) in ["tailwindTheme", "uiTheme"].into_iter().enumerate() {
        let v = arg(argc, argv, i);
        // SAFETY: an inline tag check.
        if unsafe { qjs::JS_IsString(v) }
            && let Err(e) = apply_prop(cx, root, name, v, UNDEFINED)
        {
            return e;
        }
    }
    // The core makes the theme's tokens when the op above reaches it, after
    // this turn; the first render, in this turn, reads them already.
    let theme = arg(argc, argv, 1);
    // SAFETY: an inline tag check.
    if unsafe { qjs::JS_IsString(theme) }
        && let Some(json) = string_arg(cx, theme)
    {
        crate::env::take_theme(cx, &json);
    }
    // What this runtime cannot read (a newer NSH's) is left out.
    let status_bar = arg(argc, argv, 3);
    // SAFETY: an inline tag check.
    let status_bar = (unsafe { qjs::JS_IsString(status_bar) })
        .then(|| string_arg(cx, status_bar))
        .flatten()
        .and_then(|json| serde_json::from_str(&json).ok())
        .map(|v| nsh_core::StatusBarSetting::from_json(&v));
    if let Some(setting) = status_bar
        && let Err(e) = push_op(
            cx,
            Op::Command {
                id: nsh_core::ROOT_ID,
                command: nsh_core::Command::SetStatusBar(setting),
            },
        )
    {
        return e;
    }
    let appearance =
        crate::env::parse_appearance(&string_arg(cx, arg(argc, argv, 2)).unwrap_or_default());
    match appearance {
        Some(a) => crate::env::set_appearance(cx, a),
        None => UNDEFINED,
    }
}

// --- Events ---------------------------------------------------------------------

/// The handler node `id` has for `event` (owned), if any.
pub(crate) fn handler(cx: *mut JsContext, id: NodeId, event: EventKind) -> Option<JsValue> {
    let d = dom(cx);
    let p = d.by_id(id);
    // A detached page may still be reachable from JS after its closing end.
    // SAFETY: a non-null lookup is a live node on the JS thread.
    if matches!(event, EventKind::TransitionStart | EventKind::TransitionEnd)
        && (p.is_null() || unsafe { (*p).parent_ptr.is_null() })
    {
        let pages = d.departing.borrow();
        let page = pages.iter().find(|p| p.id == id)?;
        let value = if event == EventKind::TransitionStart {
            page.start
        } else {
            page.end
        };
        // SAFETY: the renderer owns the callback through the closing end.
        return unsafe { qjs::JS_IsFunction(cx, value).then(|| qjs::JS_DupValue(cx, value)) };
    }
    if p.is_null() {
        // A removed dialog's dismissal: its handler, given away (owned).
        if event != EventKind::Dismiss {
            return None;
        }
        let mut dismissed = d.dismissed.borrow_mut();
        let i = dismissed.iter().position(|&(n, _)| n == id)?;
        return Some(dismissed.remove(i).1);
    }
    if event == EventKind::Dismiss {
        // A removed dialog still alive: what was kept for it goes.
        let kept = {
            let mut dismissed = d.dismissed.borrow_mut();
            dismissed
                .iter()
                .position(|&(n, _)| n == id)
                .map(|i| dismissed.remove(i).1)
        };
        if let Some(v) = kept {
            // SAFETY: a value the renderer owned, freed after the borrow.
            unsafe { qjs::JS_FreeValue(cx, v) };
        }
    }
    // SAFETY: live node data; a dup of the handler.
    unsafe { &(*p).handlers }
        .iter()
        .find(|&&(e, _)| e == event)
        .map(|&(_, h)| unsafe { qjs::JS_DupValue(cx, h) })
}

// --- The primitives as components -----------------------------------------------------

/// A component rendering host element `tag` with its props (children too
/// when `children`): what `nsh`'s `View`, `WebView`, ...
/// are as values. Their tags are made in place by the compiler; this is
/// the path of `<C />` where `C` holds one.
pub(crate) fn host_component(cx: *mut JsContext, tag: &str, children: bool) -> JsValue {
    let name = new_string(cx, tag);
    let mut data = [
        name,
        if children {
            qjs::JS_TRUE
        } else {
            qjs::JS_FALSE
        },
    ];
    // SAFETY: the function keeps dups of `data`; ours is freed.
    unsafe {
        let f = qjs::JS_NewCFunctionData(cx, Some(render_host), 1, 0, 2, data.as_mut_ptr());
        qjs::JS_FreeValue(cx, name);
        f
    }
}

fn new_string(cx: *mut JsContext, s: &str) -> JsValue {
    // SAFETY: a new string.
    unsafe { qjs::JS_NewStringLen(cx, s.as_ptr().cast(), s.len() as _) }
}

unsafe extern "C" fn render_host(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    let props = arg(argc, argv, 0);
    // SAFETY: two data values (`host_component`).
    let (tag, children) = unsafe { (*data, qjs::JS_ToBool(cx, *data.add(1)) == 1) };
    let Some(tag) = string_arg(cx, tag).and_then(|t| Tag::from_name(&t)) else {
        return UNDEFINED;
    };
    let node = match adopt_or_create_element(cx, tag) {
        Ok(node) => node,
        Err(e) => return e,
    };
    let r = spread_except(cx, node, props, &[]).and_then(|()| {
        if !children {
            return Ok(());
        }
        let reader = prop_reader(cx, props, "children");
        let r = insert_value_at(cx, node, reader, None);
        // SAFETY: ours.
        unsafe { qjs::JS_FreeValue(cx, reader) };
        r
    });
    match r {
        Ok(()) => reactive::finish_value(cx, node),
        Err(e) => {
            // SAFETY: ours.
            unsafe { qjs::JS_FreeValue(cx, node) };
            e
        }
    }
}

/// A function returning `props[key]` when called (owned). `props` may be a
/// function giving them, called each time.
pub(crate) fn prop_reader(cx: *mut JsContext, props: JsValue, key: &str) -> JsValue {
    let k = new_string(cx, key);
    let mut data = [props, k];
    // SAFETY: the function keeps dups of `data`; ours is freed.
    unsafe {
        let f = qjs::JS_NewCFunctionData(cx, Some(read_prop), 0, 0, 2, data.as_mut_ptr());
        qjs::JS_FreeValue(cx, k);
        f
    }
}

unsafe extern "C" fn read_prop(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: two data values (props, key); the atom and the props a
    // function gave are freed.
    unsafe {
        if qjs::JS_IsFunction(cx, *data) {
            let props = qjs::JS_Call(cx, *data, UNDEFINED, 0, ptr::null_mut());
            if qjs::JS_IsException(props) {
                return props;
            }
            let v = read_key(cx, props, *data.add(1));
            qjs::JS_FreeValue(cx, props);
            return v;
        }
        read_key(cx, *data, *data.add(1))
    }
}

/// `props[key]` (both borrowed), undefined for non-objects.
///
/// # Safety
///
/// Live values.
unsafe fn read_key(cx: *mut JsContext, props: JsValue, key: JsValue) -> JsValue {
    // SAFETY: per the contract; the atom is freed.
    unsafe {
        if !qjs::JS_IsObject(props) {
            return UNDEFINED;
        }
        let key = qjs::JS_ValueToAtom(cx, key);
        if key == qjs::JS_ATOM_NULL {
            return qjs::JS_EXCEPTION;
        }
        let v = qjs::JS_GetProperty(cx, props, key);
        qjs::JS_FreeAtom(cx, key);
        v
    }
}

/// The global `If` (`<If when else>` called as a component: the compiler
/// compiles the tag itself to `cond`).
unsafe extern "C" fn if_component(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let props = arg(argc, argv, 0);
    let args = [
        prop_reader(cx, props, "when"),
        prop_reader(cx, props, "children"),
        prop_reader(cx, props, "else"),
    ];
    let r = cond_with(cx, args, true);
    for v in args {
        // SAFETY: `cond_with` keeps dups of what it uses; ours are freed.
        unsafe { qjs::JS_FreeValue(cx, v) };
    }
    r
}

/// The global `Each` (`<Each of key>` called as a component: the compiler
/// compiles the tag itself to `each`).
unsafe extern "C" fn each_component(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let props = arg(argc, argv, 0);
    // SAFETY: values got are owned; `each` keeps dups of what it uses.
    unsafe {
        let mut args = [
            prop_reader(cx, props, "of"),
            qjs::JS_GetPropertyStr(cx, props, c"children".as_ptr()),
            qjs::JS_GetPropertyStr(cx, props, c"key".as_ptr()),
        ];
        let r = if args[1..].iter().any(|v| qjs::JS_IsException(*v)) {
            qjs::JS_EXCEPTION
        } else {
            each(cx, UNDEFINED, 3, args.as_mut_ptr())
        };
        for v in args {
            qjs::JS_FreeValue(cx, v);
        }
        r
    }
}

/// The owner node `id` was made under, if it is still live: what is
/// rendered into the node later sees that owner's context.
pub(crate) fn owner_of_node(cx: *mut JsContext, id: NodeId) -> u32 {
    let p = dom(cx).by_id(id);
    if p.is_null() {
        return reactive::NONE_OWNER;
    }
    // SAFETY: live node data.
    reactive::live_owner(cx, unsafe { (*p).owner })
}

/// Hands the pending exception of a listener of node `id` to the error
/// boundary the node was made under: whether one caught it (else it stays
/// pending, as before).
pub(crate) fn catch_listener_failure(cx: *mut JsContext, id: NodeId) -> bool {
    let p = dom(cx).by_id(id);
    if p.is_null() {
        return false;
    }
    // SAFETY: live node data.
    let owner = unsafe { (*p).owner };
    reactive::catch_pending(cx, owner)
}

// --- Error boundaries -------------------------------------------------------------

/// `ErrorBoundary({ fallback, children })`: its children, or its fallback
/// once something under them failed (a component's body, a binding, an
/// effect, a listener). A function `fallback` is called with the thrown
/// value and what renders the children again (`fallback(error, reset)`),
/// whatever parameters it declares; any other fallback (an element) is
/// shown as is. What fails in the fallback goes to the
/// boundary above.
///
/// A memo shows one or the other, reading the boundary's signal (`[error]`
/// while failed): the children render in a memo of their own under it,
/// whose context names the signal (`reactive::boundary_key`), so failures
/// under it reach the boundary; the outer memo running again disposes it.
pub(crate) unsafe extern "C" fn error_boundary(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let failed = reactive::new_signal(cx, UNDEFINED);
    let mut data = [failed, arg(argc, argv, 0)];
    // SAFETY: the function keeps dups of `data`; ours is freed.
    let func =
        unsafe { qjs::JS_NewCFunctionData(cx, Some(boundary_run), 0, 0, 2, data.as_mut_ptr()) };
    unsafe { qjs::JS_FreeValue(cx, failed) };
    if unsafe { qjs::JS_IsException(func) } {
        return func;
    }
    let view = reactive::memo(cx, func, false);
    reactive::finish_value(cx, view)
}

/// A run of an `ErrorBoundary`'s memo: the fallback while its signal holds
/// an error, else a memo rendering the children.
unsafe extern "C" fn boundary_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: two data values (`error_boundary`); values got are freed.
    let (failed, props) = unsafe { (*data, *data.add(1)) };
    let state = unsafe { qjs::JS_Call(cx, failed, UNDEFINED, 0, ptr::null_mut()) };
    if unsafe { qjs::JS_IsException(state) } {
        return state;
    }
    // SAFETY: inline checks; values got are owned.
    unsafe {
        if !qjs::JS_IsArray(state) {
            qjs::JS_FreeValue(cx, state);
            let mut fdata = [failed, props];
            let func =
                qjs::JS_NewCFunctionData(cx, Some(boundary_view), 0, 0, 2, fdata.as_mut_ptr());
            if qjs::JS_IsException(func) {
                return func;
            }
            return reactive::memo(cx, func, false);
        }
        let error = qjs::JS_GetPropertyUint32(cx, state, 0);
        qjs::JS_FreeValue(cx, state);
        reactive::untracked_with(cx, || {
            let fallback = qjs::JS_GetPropertyStr(cx, props, c"fallback".as_ptr());
            if !qjs::JS_IsFunction(cx, fallback) || !node_ptr(cx, fallback).is_null() {
                qjs::JS_FreeValue(cx, error);
                return fallback;
            }
            // Every function is called with what failed and the reset,
            // whatever its parameters say (`(...args) => …` and defaults
            // count none): one that takes no arguments returns its element
            // all the same.
            let mut rdata = [failed];
            let reset =
                qjs::JS_NewCFunctionData(cx, Some(boundary_reset), 0, 0, 1, rdata.as_mut_ptr());
            let mut args = [error, reset];
            let r = qjs::JS_Call(cx, fallback, UNDEFINED, 2, args.as_mut_ptr());
            for v in [fallback, error, reset] {
                qjs::JS_FreeValue(cx, v);
            }
            r
        })
    }
}

/// The owner of an `ErrorBoundary`'s children: names the boundary in its
/// context, then renders them.
unsafe extern "C" fn boundary_view(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: two data values (`boundary_run`).
    let (failed, props) = unsafe { (*data, *data.add(1)) };
    reactive::provide(cx, reactive::boundary_key(cx), failed);
    children_memo(cx, props)
}

/// An `ErrorBoundary`'s `reset`: renders its children again.
unsafe extern "C" fn boundary_reset(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: one data value (`boundary_run`).
    reactive::set_signal(cx, unsafe { *data }, UNDEFINED);
    reactive::finish_value(cx, UNDEFINED)
}

// --- Loading boundaries ---------------------------------------------------------------

/// `Loading({ fallback, children })`: its children, or its fallback while a
/// resource made under them loads its first value.
///
/// A signal counts the first loads the boundary waits for: the children
/// render at once in a memo whose context names it
/// (`reactive::loading_key`), so a resource made under them adds itself
/// (`resource::hold_boundary`) and goes when its first load ends or it is
/// disposed. A second memo shows the fallback while the count is above 0,
/// then the children; once shown they stay (it stops reading the count).
pub(crate) unsafe extern "C" fn loading(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let count = reactive::new_signal(cx, qjs::JS_NewFloat64(0.0));
    let props = arg(argc, argv, 0);
    let mut data = [count, props];
    // SAFETY: the functions keep dups of their data; ours are freed.
    unsafe {
        let func = qjs::JS_NewCFunctionData(cx, Some(loading_view), 0, 0, 2, data.as_mut_ptr());
        if qjs::JS_IsException(func) {
            qjs::JS_FreeValue(cx, count);
            return func;
        }
        let view = reactive::memo(cx, func, false);
        let shown = qjs::JS_NewObject(cx);
        let mut rdata = [count, props, view, shown];
        let func = qjs::JS_NewCFunctionData(cx, Some(loading_run), 0, 0, 4, rdata.as_mut_ptr());
        for v in [count, view, shown] {
            qjs::JS_FreeValue(cx, v);
        }
        if qjs::JS_IsException(func) {
            return func;
        }
        let out = reactive::memo(cx, func, false);
        reactive::finish_value(cx, out)
    }
}

/// The owner of a `Loading`'s children: names the boundary's count in its
/// context, then renders them.
unsafe extern "C" fn loading_view(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: two data values (`loading`).
    let (count, props) = unsafe { (*data, *data.add(1)) };
    reactive::provide(cx, reactive::loading_key(cx), count);
    children_memo(cx, props)
}

/// A run of a `Loading`'s memo: the fallback while first loads run, else
/// the children's memo (for good, once shown).
unsafe extern "C" fn loading_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: four data values (`loading`); values got are owned.
    let (count, props, view, shown) = unsafe { (*data, *data.add(1), *data.add(2), *data.add(3)) };
    unsafe {
        let done = qjs::JS_GetPropertyStr(cx, shown, c"done".as_ptr());
        let done_already = qjs::JS_ToBool(cx, done) > 0;
        qjs::JS_FreeValue(cx, done);
        if !done_already {
            let n = qjs::JS_Call(cx, count, UNDEFINED, 0, ptr::null_mut());
            if qjs::JS_IsException(n) {
                return n;
            }
            let mut waiting = 0.0;
            qjs::JS_ToFloat64(cx, &mut waiting, n);
            qjs::JS_FreeValue(cx, n);
            if waiting > 0.0 {
                // Made once: a count going from 2 to 1 keeps the fallback.
                let made = qjs::JS_GetPropertyStr(cx, shown, c"made".as_ptr());
                let made_already = qjs::JS_ToBool(cx, made) > 0;
                qjs::JS_FreeValue(cx, made);
                if made_already {
                    return qjs::JS_GetPropertyStr(cx, shown, c"fallback".as_ptr());
                }
                let made = reactive::untracked_with(cx, || {
                    let fallback = qjs::JS_GetPropertyStr(cx, props, c"fallback".as_ptr());
                    if !qjs::JS_IsFunction(cx, fallback) || !node_ptr(cx, fallback).is_null() {
                        return fallback;
                    }
                    let r = qjs::JS_Call(cx, fallback, UNDEFINED, 0, ptr::null_mut());
                    qjs::JS_FreeValue(cx, fallback);
                    r
                });
                if qjs::JS_IsException(made) {
                    return made;
                }
                qjs::JS_SetPropertyStr(cx, shown, c"fallback".as_ptr(), qjs::JS_DupValue(cx, made));
                qjs::JS_SetPropertyStr(cx, shown, c"made".as_ptr(), qjs::JS_TRUE);
                return made;
            }
            qjs::JS_SetPropertyStr(cx, shown, c"done".as_ptr(), qjs::JS_TRUE);
        }
        // The children's own memo: it updates what it shows.
        qjs::JS_DupValue(cx, view)
    }
}

/// The globals of the renderer: `If` and `Each`, the control flow tags no
/// app imports.
pub(crate) fn install_globals(cx: *mut JsContext) -> rquickjs::Result<()> {
    // SAFETY: the global object is ours to free; it takes the functions.
    unsafe {
        let global = qjs::JS_GetGlobalObject(cx);
        let result = (|| {
            for (name, func) in [
                (c"If", if_component as reactive::Native),
                (c"Each", each_component as reactive::Native),
            ] {
                let f = reactive::new_function(cx, name, func, 1);
                if qjs::JS_IsException(f)
                    || qjs::JS_SetPropertyStr(cx, global, name.as_ptr(), f) < 0
                {
                    return Err(rquickjs::Error::Exception);
                }
            }
            Ok(())
        })();
        qjs::JS_FreeValue(cx, global);
        result
    }
}

/// Gives `node` (borrowed) to ref `target` (borrowed): a signal is set to
/// it, a function called with it (untracked). False for other values,
/// which the compiled code assigns the node to (`ref={el}` with `let el`,
/// `ref={refs.input}`).
pub(crate) fn apply_ref(
    cx: *mut JsContext,
    target: JsValue,
    node: JsValue,
) -> Result<bool, JsValue> {
    let p = node_ptr(cx, node);
    if !p.is_null() {
        disqualify_node(cx, p)?;
    }
    match reactive::signal_kind(cx, target) {
        (true, _) => {
            // SAFETY: a dup the signal takes.
            reactive::set_signal(cx, target, unsafe { qjs::JS_DupValue(cx, node) });
            return Ok(true);
        }
        (_, true) => {
            return Err(throw_type(
                cx,
                "a ref cannot be a memo, which is read-only: give a signal, a function or a variable",
            ));
        }
        _ if !each_handle(cx, target).is_null() => {
            return Err(throw_type(
                cx,
                "a ref cannot be a memo, which is read-only: give a signal, a function or a variable",
            ));
        }
        _ => {}
    }
    // SAFETY: a borrowed function, called untracked with the node.
    if unsafe { !qjs::JS_IsFunction(cx, target) } {
        return Ok(false);
    }
    let mut args = [node];
    let r = reactive::untracked_with(cx, || unsafe {
        qjs::JS_Call(cx, target, UNDEFINED, 1, args.as_mut_ptr())
    });
    if unsafe { qjs::JS_IsException(r) } {
        return Err(r);
    }
    unsafe { qjs::JS_FreeValue(cx, r) };
    Ok(true)
}

/// `ref(target, node, name)`: what compiled `ref={…}` calls with the
/// element (or a component's ref): [`apply_ref`], whether it took the
/// node. With `name`, the binding the ref names cannot be assigned (a
/// `const`, an import), so a target that takes no node is an error.
unsafe extern "C" fn ref_(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let (target, node, name) = (arg(argc, argv, 0), arg(argc, argv, 1), arg(argc, argv, 2));
    match apply_ref(cx, target, node) {
        Ok(true) => qjs::JS_TRUE,
        Ok(false) if unsafe { qjs::JS_IsString(name) } => {
            let name = to_string(cx, name).unwrap_or_default();
            throw_type(
                cx,
                &format!(
                    "ref={{{name}}}: `{name}` cannot be assigned (a const or an import) and is neither \
                     a signal nor a function: declare it with `let`, or give a signal or a function"
                ),
            )
        }
        Ok(false) => qjs::JS_FALSE,
        Err(e) => e,
    }
}

/// The exports of `nsh:rt`.
pub(crate) const RT_EXPORTS: &[crate::modules::Item] = &[
    ("element", Export::Function(element, 1), Ts::Internal),
    ("text", Export::Function(text, 1), Ts::Internal),
    ("append", Export::Function(append, 2), Ts::Internal),
    ("insert", Export::Function(insert, 3), Ts::Internal),
    ("prop", Export::Function(prop, 3), Ts::Internal),
    ("bindProp", Export::Function(bind_prop, 3), Ts::Internal),
    ("spread", Export::Function(spread, 2), Ts::Internal),
    ("component", Export::Function(component, 2), Ts::Internal),
    ("cond", Export::Function(cond, 3), Ts::Internal),
    ("each", Export::Function(each, 3), Ts::Internal),
    ("merge", Export::Function(merge, 2), Ts::Internal),
    ("list", Export::Function(crate::list::list, 1), Ts::Internal),
    ("setup", Export::Function(setup, 4), Ts::Internal),
    (
        "i18n",
        Export::Function(crate::i18n::setup, 1),
        Ts::Internal,
    ),
    ("font", Export::Function(font, 2), Ts::Internal),
    ("metaUrl", Export::Function(meta_url, 1), Ts::Internal),
    ("template", Export::Function(template, 1), Ts::Internal),
    ("clone", Export::Function(clone, 1), Ts::Internal),
    ("ref", Export::Function(ref_, 3), Ts::Internal),
    (
        "target",
        Export::Function(crate::env::set_target, 1),
        Ts::Internal,
    ),
];

/// `metaUrl(path)`: what `import.meta.url` of the app's module `path`
/// (relative to the app's directory, or an absolute filesystem path for a
/// module outside it) compiles to. Absolute filesystem paths become `file:`
/// URLs on native hosts; relative paths resolve against `${pluginDir}` as a
/// `file:` URL where the host has one (a local or packaged desktop app, or
/// `nsh test`), else the page's URL (the web), else `asset:/`, whose relative
/// URLs the app's assets resolve (packaged mobile apps, devices on the dev
/// server).
unsafe extern "C" fn meta_url(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let Some(path) = string_arg(cx, arg(argc, argv, 0)) else {
        return qjs::JS_EXCEPTION;
    };
    #[cfg(not(target_arch = "wasm32"))]
    let located = dom(cx)
        .shared
        .system_paths
        .borrow()
        .plugin_dir
        .clone()
        .and_then(|dir| url::Url::from_directory_path(dir).ok());
    // A page has no directory of its own on disk.
    #[cfg(target_arch = "wasm32")]
    let located = None;
    let base = located
        .or_else(|| crate::web::web(cx).base_url.clone())
        .or_else(|| url::Url::parse("asset:/").ok());
    let url = nsh_core::module_url::resolve(&path, base.as_ref(), !cfg!(target_arch = "wasm32"));
    match crate::web::js::string(cx, &url) {
        Ok(v) => v.take(),
        Err(_) => qjs::JS_EXCEPTION,
    }
}

/// `font(uri, family)`: what `import Inter from "./Inter.ttf"` evaluates
/// to (its family); the host registers the font before the first frame.
unsafe extern "C" fn font(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let (uri, family) = (arg(argc, argv, 0), arg(argc, argv, 1));
    let Some(uri) = string_arg(cx, uri) else {
        return qjs::JS_EXCEPTION;
    };
    dom(cx).shared.fonts.borrow_mut().push(uri);
    // SAFETY: a new reference for the caller.
    unsafe { qjs::JS_DupValue(cx, family) }
}

#[cfg(test)]
mod tests {
    use nsh_core::{
        Command, EventKind, EventPayload, NodeId, Op, ROOT_ID, StatusBarSetting, StatusBarStyle,
    };

    use super::ELEMENT_PROPS;
    use crate::Host;

    /// A VM out of memory while an instance of a template is being made
    /// fails the call, as any allocation does; it does not dereference the
    /// node that could not be made. The template is wide, so the allocation
    /// that fails first is a node's object, not the array holding the
    /// instances.
    #[test]
    fn a_template_instance_that_runs_out_of_memory_stops_the_vm() {
        let host = Host::with_options(crate::HostOptions {
            limits: nsh_core::js::Limits {
                memory_bytes: 4 << 20,
                ..nsh_core::js::Limits::default()
            },
            ..crate::HostOptions::default()
        })
        .unwrap();
        let _ = host.eval_source(
            r#"
            import { template, clone } from "nsh:rt";
            const leaves = Array.from({ length: 64 }, () => ["view", null]);
            const t = template(["view", null, ...leaves]);
            const kept = [];
            for (;;) kept.push(clone(t));
            "#,
        );
        assert!(host.fatal().is_some());
    }

    /// A VM out of memory while a native object holding JS values is being
    /// made (an `each`, its handle, a context, a resource, a signal, an
    /// animation node) fails the call and keeps none of those values: the
    /// runtime is then freed without finding live objects (#6940). The
    /// starting reserve is swept so the failing allocation lands on each
    /// step of the calls in turn.
    #[test]
    fn natives_that_run_out_of_memory_leave_nothing_behind() {
        for reserve in 0..48 {
            let host = Host::with_options(crate::HostOptions {
                limits: nsh_core::js::Limits {
                    memory_bytes: 4 << 20,
                    ..nsh_core::js::Limits::default()
                },
                ..crate::HostOptions::default()
            })
            .unwrap();
            let r = host.eval_source(&format!(
                r#"
                import {{ each }} from "nsh:rt";
                import {{ context, signal, resource, Animated, AnimatedValue }} from "nsh";
                const pad = new Uint8Array({pad});
                const kept = [pad];
                const list = () => [1];
                const render = () => null;
                for (;;) {{
                    kept.push(each(list, render, "index"));
                    kept.push(context({{ a: 1 }}));
                    kept.push(signal({{ b: 2 }}));
                    kept.push(resource(() => 1, async () => 2));
                    const v = new AnimatedValue(0);
                    kept.push(v, Animated.add(v, v), Animated.timing(v, {{ toValue: 1 }}));
                }}
                "#,
                pad = reserve * 8
            ));
            assert!(host.fatal().is_some(), "reserve {reserve}: {r:?}");
            drop(host);
        }
    }

    #[test]
    fn inline_root_keeps_its_window_ref_after_opening_a_detached_main() {
        use nsh_core::platform::{Environment, Idiom, Os};

        let context = nsh_core::element::EngineContext::default().with_inline_root();
        let _context = context.enter();
        let host = Host::new().unwrap();
        host.set_environment(&Environment {
            os: Os::MacOs,
            idiom: Idiom::Desktop,
            ..Environment::default()
        });
        host.eval_source(
            r#"
            import { mount } from "nsh";
            import { currentWindow, Window } from "nsh/desktop";
            import { element } from "nsh:rt";
            mount(() => {
                const surface = currentWindow();
                Window.open(() => null, { id: "main" });
                if (currentWindow() !== surface) {
                    throw new Error("the detached main window replaced the inline root's ref");
                }
                return element("view");
            });
            "#,
        )
        .unwrap();
    }

    #[test]
    fn setup_only_sets_the_status_bar_from_a_json_string() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { setup } from "nsh:rt";
            setup(null, null, null, null, '{"name":"Status bar test"}');
            setup(null, null, null, '{"foreground":"light","hidden":true}');
            "#,
        )
        .unwrap();

        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        let settings: Vec<_> = ops
            .into_iter()
            .filter_map(|op| match op {
                Op::Command {
                    id,
                    command: Command::SetStatusBar(setting),
                } => Some((id, setting)),
                _ => None,
            })
            .collect();
        assert_eq!(
            settings,
            [(
                ROOT_ID,
                StatusBarSetting::from(StatusBarStyle::Light).hidden(true)
            )]
        );
    }

    /// `<Loading>` shows its fallback while a resource under it (nested
    /// boundaries: the nearest one) loads its first value, its children
    /// once every first load ended, and keeps them on a refetch; a pending
    /// resource that goes lets its boundary go.
    #[test]
    fn loading_shows_its_fallback_until_first_loads_end() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount, resource, signal, Loading } from "nsh";
            import { element, insert, text, component, cond } from "nsh:rt";
            const loads = {};
            const later = (name) => resource(() => new Promise((resolve) => { loads[name] = resolve; }));
            globalThis.loads = loads;
            globalThis.innerShown = signal(true);
            const Card = (name) => {
                const r = later(name);
                globalThis[name] = r;
                const t = element("text");
                insert(t, () => `${name}:${r() ?? ""}`);
                return t;
            };
            mount(() => {
                const v = element("view");
                insert(v, component(Loading, {
                    fallback: () => text("outer loading"),
                    get children() {
                        const box = element("view");
                        insert(box, Card("a"));
                        insert(box, component(Loading, {
                            fallback: text("inner loading"),
                            get children() {
                                return cond(() => innerShown(), () => Card("b"));
                            },
                        }));
                        return box;
                    },
                }));
                return v;
            });
            "#,
        )
        .unwrap();
        let shown = |host: &Host| ops(host, false);
        // Both boundaries show their fallback; the children (view 4, with
        // `a`'s text 6 and `b`'s text 12) are built, not inserted.
        assert_eq!(
            shown(&host),
            [
                "create 2 View",
                "create 4 View",
                "create 6 Text",
                "text 8 \"a:\"",
                "insert 8 into 6",
                "insert 6 into 4",
                "text 10 \"inner loading\"",
                "create 12 Text",
                "text 14 \"b:\"",
                "insert 14 into 12",
                "insert 10 into 4",
                "text 16 \"outer loading\"",
                "insert 16 into 2",
                "insert 2 into 1",
            ]
        );
        // `a` loads: the outer boundary shows its children; `b` waits on
        // the inner one only.
        host.eval_source(r#"loads.a("1");"#).unwrap();
        assert_eq!(
            shown(&host),
            ["set text 8 \"a:1\"", "remove 16 from 2", "insert 4 into 2"]
        );
        // `b` goes while pending: the inner boundary stops waiting.
        host.eval_source("innerShown.set(false);").unwrap();
        assert_eq!(shown(&host), ["remove 10 from 4"]);
        // A refetch shows no fallback again.
        host.eval_source("a.refetch();").unwrap();
        assert!(shown(&host).is_empty());
        host.eval_source(r#"loads.a("2");"#).unwrap();
        assert_eq!(shown(&host), ["set text 8 \"a:2\""]);
    }

    /// The ops since the last call, one line each (`Release` and the root's
    /// layout direction left out unless `all`).
    fn ops(host: &Host, all: bool) -> Vec<String> {
        let mut out = Vec::new();
        out.extend(host.take_ops().ops);
        format_ops(out, all)
    }

    /// `ops` of the ops `out`.
    fn format_ops(out: Vec<Op>, all: bool) -> Vec<String> {
        out.into_iter()
            .filter(|op| {
                all || !matches!(
                    op,
                    Op::Release { .. }
                        | Op::SetProp {
                            prop: nsh_core::Prop::LayoutDirection(_),
                            ..
                        }
                )
            })
            .map(|op| match op {
                Op::Create { id, tag } => format!("create {id} {tag:?}"),
                Op::CreateText { id, text } => format!("text {id} {text:?}"),
                Op::SetText { id, text } => format!("set text {id} {text:?}"),
                Op::Insert {
                    parent,
                    child,
                    before,
                } => match before {
                    Some(b) => format!("insert {child} into {parent} before {b}"),
                    None => format!("insert {child} into {parent}"),
                },
                Op::Remove { parent, child } => format!("remove {child} from {parent}"),
                Op::Release { id } => format!("release {id}"),
                Op::Listen { id, event, enabled } => format!("listen {id} {event:?} {enabled}"),
                Op::SetStyle { id, .. } => format!("style {id}"),
                other => format!("{other:?}"),
            })
            .collect()
    }

    /// The text JS reported with `report(value)` (a text node).
    fn reported(host: &Host) -> Vec<String> {
        let mut out = Vec::new();
        out.extend(host.take_ops().ops);
        out.into_iter()
            .filter_map(|op| match op {
                Op::CreateText { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    const REPORT: &str = r#"
        import { text } from "nsh:rt";
        const report = (v) => text(JSON.stringify(v));
    "#;

    #[test]
    fn the_reactive_api() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import {{ signal, computed, effect, batch, untracked, cleanup }} from "nsh";
            const log = [];
            const n = signal(1);
            const double = computed(() => n() * 2);
            effect(() => {{
                log.push(`effect ${{double()}} ${{untracked(() => n())}}`);
                cleanup(() => log.push("cleanup"));
            }});
            n.set(2);
            n.update((x) => x + 1);
            batch(() => {{ n.set(10); n.set(4); }});
            log.push(typeof n, typeof double, "set" in n, "set" in double);
            report(log);
            "#
        ))
        .unwrap();
        assert_eq!(
            reported(&host),
            [
                r#"["effect 2 1","cleanup","effect 4 2","cleanup","effect 6 3","cleanup","effect 8 4","function","function",true,false]"#
            ]
        );
    }

    #[test]
    fn a_signals_methods_passed_on_their_own_write_it() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import {{ signal }} from "nsh";
            const n = signal(1);
            const other = signal(0);
            const {{ set, update }} = n;
            [5].forEach(n.set);
            const first = n();
            update((x) => x + 1);
            const second = n();
            set.call(other, 9);
            const proto = Object.getPrototypeOf(n);
            let thrown = "";
            try {{ Reflect.get(proto, "set", proto)(1); }} catch (e) {{ thrown = e.message; }}
            report([first, second, n(), other(), n.set === n.set, n.set === other.set, n.set.name, thrown]);
            "#
        ))
        .unwrap();
        assert_eq!(
            reported(&host),
            [r#"[5,6,9,0,true,false,"set","not a live signal"]"#]
        );
    }

    /// nsh#1325: an entry that mounts after an `await` gets one root after
    /// hot updates, also when an earlier run's `await` finishes late.
    #[test]
    fn hot_updates_replace_an_entry_mount_made_after_an_await() {
        let host = Host::new().unwrap();
        // `run` resolves when the test says so: the entry's `await`.
        host.eval_source(
            r#"
            import "nsh:hot";
            import { mount } from "nsh";
            import { element } from "nsh:rt";
            globalThis.waits = [];
            const entry = (label) => (module, exports, require) => {
                const App = __nsh_hot.component("main", "App", () => element(label), label);
                new Promise((r) => waits.push(r)).then(() => mount(App));
            };
            globalThis.entry = entry;
            __nsh_hot.define("main", entry("view"), false);
            __nsh_hot.start("main", {});
            waits.shift()();
            "#,
        )
        .unwrap();
        let first = ops(&host, false);
        assert_eq!(
            first.iter().filter(|o| o.ends_with("into 1")).count(),
            1,
            "{first:?}"
        );
        // An update: the previous root goes before the new run mounts.
        host.eval_source(r#"__nsh_hot.update({ main: entry("text") }); waits.shift()();"#)
            .unwrap();
        let second = ops(&host, false);
        assert_eq!(
            second.iter().filter(|o| o.starts_with("remove")).count(),
            1,
            "{second:?}"
        );
        assert_eq!(
            second.iter().filter(|o| o.ends_with("into 1")).count(),
            1,
            "{second:?}"
        );
        // Two updates before either `await` finishes: the late one of the
        // superseded run replaces nothing it should keep.
        host.eval_source(
            r#"
            __nsh_hot.update({ main: entry("view") });
            __nsh_hot.update({ main: entry("text") });
            waits.shift()();
            waits.shift()();
            "#,
        )
        .unwrap();
        let third = ops(&host, false);
        let inserted = third.iter().filter(|o| o.ends_with("into 1")).count();
        let removed = third.iter().filter(|o| o.starts_with("remove")).count();
        assert_eq!(inserted - removed, 0, "{third:?}");
    }

    /// An effect a module's top-level code made has no owner: the next run
    /// of the module disposes it, so the old version stops reacting.
    #[test]
    fn hot_updates_dispose_the_effects_a_module_made_at_its_top_level() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import "nsh:hot";
            import {{ effect, signal }} from "nsh";
            globalThis.count = signal(0);
            globalThis.log = [];
            globalThis.report = report;
            const entry = (version) => (module, exports, require) => {{
                effect(() => log.push(version + count()));
            }};
            globalThis.entry = entry;
            __nsh_hot.define("main", entry("a"), false);
            __nsh_hot.start("main", {{}});
            "#
        ))
        .unwrap();
        host.eval_source(
            r#"__nsh_hot.update({ main: entry("b") }); count.set(1); globalThis.report(log);"#,
        )
        .unwrap();
        // The old version's effect does not run for the write.
        assert_eq!(reported(&host), [r#"["a0","b0","b1"]"#]);
    }

    /// A module with computeds of `count` at its top level, for the tests of
    /// what those of an earlier run do: `start(shown)` runs it, then
    /// `edit(version)` runs it again.
    const COMPUTEDS: &str = r#"
        import "nsh:hot";
        import { computed, mount, signal } from "nsh";
        import { append, element, insert, text } from "nsh:rt";
        const count = signal(0);
        const log = [];
        const main = (version) => () => {
            const double = computed(() => {
                log.push(`${version} ${count()}`);
                return count() * 2;
            });
            const label = computed(() => `${version}: ${double()}`);
            if (version === "bad") throw new Error("half-way");
            globalThis.label ??= label;
            // A signal at the top level keeps the value the first run gave it.
            const kept = __nsh_hot.keep("main", "kept", "same", signal({ double }));
            const show = (value) => () => {
                const t = element("text");
                insert(t, value);
                return t;
            };
            const Same = __nsh_hot.component("main", "Same", show(() => `same ${double()}`), "same");
            const Edited = __nsh_hot.component(
                "main", "Edited", show(() => `edited ${kept().double()}`), version);
            if (globalThis.shown) {
                mount(Same);
                mount(Edited);
            }
        };
        globalThis.count = count;
        globalThis.report = () => text(JSON.stringify(log.splice(0)));
        globalThis.log = log;
        globalThis.start = (shown) => {
            globalThis.shown = shown;
            __nsh_hot.define("main", main("a"), false);
            __nsh_hot.start("main", {});
        };
        globalThis.edit = (version) => __nsh_hot.update({ main: main(version) });
    "#;

    /// A computed a module's top-level code made has no owner either: the
    /// next run of the module stops it, unless something follows it.
    #[test]
    fn hot_updates_stop_the_computeds_a_module_made_at_its_top_level() {
        let host = Host::new().unwrap();
        host.eval_source(COMPUTEDS).unwrap();
        host.eval_source(r#"start(false); try { edit("bad"); } catch {} edit("b"); report();"#)
            .unwrap();
        assert_eq!(reported(&host), [r#"["a 0","bad 0","b 0"]"#]);
        host.eval_source("count.set(1); report();").unwrap();
        assert_eq!(reported(&host), [r#"["b 1"]"#]);
        // What still holds the first one (a timer) reads what it is now.
        host.eval_source("log.push(label()); report();").unwrap();
        assert_eq!(reported(&host), [r#"["a 1","a: 2"]"#]);
    }

    /// A component whose code did not change keeps the computed it reads, and
    /// so does one that reads it from a signal kept across the update.
    #[test]
    fn hot_updates_keep_the_computeds_that_are_still_read() {
        let host = Host::new().unwrap();
        host.eval_source(COMPUTEDS).unwrap();
        host.eval_source(r#"start(true); edit("b");"#).unwrap();
        texts(&host);
        host.eval_source("count.set(1);").unwrap();
        assert_eq!(texts(&host), ["set edited 2", "set same 2"]);
    }

    /// A resource stops loading as a computed stops, and loads again when it
    /// is read.
    #[test]
    fn hot_updates_stop_the_resources_a_module_made_at_its_top_level() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import "nsh:hot";
            import {{ resource, signal }} from "nsh";
            const id = signal(0);
            const log = [];
            const main = (version) => () => {{
                const user = resource(() => id() + 1, (n, {{ signal }}) => {{
                    log.push(version + n);
                    signal.addEventListener("abort", () => log.push(version + n + " aborted"));
                    return new Promise((loaded) => (globalThis.loaded = () => loaded(version + n)));
                }});
                globalThis.user ??= user;
            }};
            globalThis.id = id;
            globalThis.log = log;
            globalThis.report = () => report(log.splice(0));
            globalThis.edit = (version) => __nsh_hot.update({{ main: main(version) }});
            __nsh_hot.define("main", main("a"), false);
            __nsh_hot.start("main", {{}});
            "#
        ))
        .unwrap();
        host.eval_source(r#"edit("b"); id.set(1); report();"#)
            .unwrap();
        assert_eq!(
            reported(&host),
            [r#"["a1","b1","a1 aborted","b1 aborted","b2"]"#]
        );
        host.eval_source("log.push(user.loading()); loaded();")
            .unwrap();
        host.eval_source("log.push(user()); report();").unwrap();
        assert_eq!(reported(&host), [r#"["a2",true,"a2"]"#]);
    }

    /// What earlier runs computed goes with them, a store that holds its own
    /// computeds too.
    #[test]
    fn hot_updates_leave_no_computeds_behind() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import "nsh:hot";
            import { computed, resource, signal } from "nsh";
            const count = signal(0);
            const main = () => () => {
                class Store {
                    factor = signal(2);
                    double = computed(() => count() * this.factor());
                    items = resource(count, () => this);
                }
                new Store();
            };
            globalThis.edit = () => __nsh_hot.update({ main: main() });
            __nsh_hot.define("main", main(), false);
            __nsh_hot.start("main", {});
            "#,
        )
        .unwrap();
        let nodes = || {
            host.collect_garbage();
            // SAFETY: no JS runs meanwhile.
            host.with_raw(|cx| unsafe { crate::reactive::graph(cx) }.slots().0)
        };
        host.eval_source("edit(); edit();").unwrap();
        let before = nodes();
        host.eval_source("for (let i = 0; i < 10; i++) edit();")
            .unwrap();
        assert_eq!(nodes(), before);
    }

    #[test]
    fn mounting_props_events_and_text_updates() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount, signal } from "nsh";
            import { element, insert, prop, bindProp, append } from "nsh:rt";
            const count = signal(0);
            mount(() => {
                const v = element("view");
                prop(v, "onPress", () => count.update((c) => c + 1));
                bindProp(v, "accessibilityLabel", () => (count() > 1 ? "many" : "few"));
                const t = element("text");
                insert(t, () => count());
                append(v, t);
                return v;
            });
            "#,
        )
        .unwrap();
        assert_eq!(
            ops(&host, false),
            [
                "create 2 View",
                "listen 2 Press true",
                "SetProp { id: 2, prop: Accessibility(Label(Some(\"few\"))) }",
                "create 4 Text",
                "text 6 \"0\"",
                "insert 6 into 4",
                "insert 4 into 2",
                "insert 2 into 1",
            ]
        );
        host.dispatch_event(2, EventKind::Press, &EventPayload::None);
        assert_eq!(ops(&host, false), ["set text 6 \"1\""]);
        host.dispatch_event(2, EventKind::Press, &EventPayload::None);
        assert_eq!(
            ops(&host, false),
            [
                "SetProp { id: 2, prop: Accessibility(Label(Some(\"many\"))) }",
                "set text 6 \"2\""
            ]
        );
    }

    /// The texts made since the last call.
    fn texts(host: &Host) -> Vec<String> {
        texts_and_element(host).0
    }

    /// The texts made since the last call, and the last text element made.
    fn texts_and_element(host: &Host) -> (Vec<String>, Option<nsh_core::NodeId>) {
        let mut out = Vec::new();
        out.extend(host.take_ops().ops);
        let element = out.iter().rev().find_map(|op| match op {
            Op::Create {
                id,
                tag: nsh_core::Tag::Text,
            } => Some(*id),
            _ => None,
        });
        let texts = out
            .into_iter()
            .filter_map(|op| match op {
                Op::CreateText { text, .. } => Some(text),
                Op::SetText { text, .. } => Some(format!("set {text}")),
                _ => None,
            })
            .collect();
        (texts, element)
    }

    const BOUNDARY: &str = r#"
        import { mount, signal, ErrorBoundary } from "nsh";
        import { element, insert, text, prop, component } from "nsh:rt";
        const n = signal(0);
        globalThis.n = n;
        globalThis.failBody = false;
        const Risky = () => {
            if (globalThis.failBody) throw new Error("body");
            const t = element("text");
            prop(t, "onPress", () => { throw new Error("press"); });
            insert(t, () => {
                if (n() == 1) throw new Error("binding");
                return `n${n()}`;
            });
            return t;
        };
        const boundary = (children, label) => component(ErrorBoundary, {
            fallback: (error, reset) => {
                globalThis.reset = () => { n.set(0); reset(); };
                if (label == "inner") throw new Error(`fallback of ${error.message}`);
                return text(`${label} caught ${error.message}`);
            },
            get children() { return children(); },
        });
    "#;

    /// A failure under an `ErrorBoundary` (a binding, a component's body,
    /// a listener) shows its fallback in place of what failed; `reset()`
    /// renders the children again.
    #[test]
    fn error_boundaries_catch_and_reset() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{BOUNDARY}
            mount(() => {{
                const v = element("view");
                insert(v, text("before"));
                insert(v, boundary(() => component(Risky, {{}}), "outer"));
                return v;
            }});
            "#
        ))
        .unwrap();
        assert_eq!(texts(&host), ["before", "n0"]);
        // A binding fails: the boundary shows its fallback, nothing throws.
        assert!(host.eval_script("fail.js", "n.set(1)").is_ok());
        assert_eq!(texts(&host), ["outer caught binding"]);
        host.eval_script("reset.js", "reset()").unwrap();
        let (shown, element) = texts_and_element(&host);
        assert_eq!(shown, ["n0"]);
        // A listener fails.
        host.dispatch_event(element.unwrap(), EventKind::Press, &EventPayload::None);
        assert_eq!(texts(&host), ["outer caught press"]);
        // The body fails when rendered again.
        host.eval_script("body.js", "failBody = true; reset()")
            .unwrap();
        assert_eq!(texts(&host), ["outer caught body"]);
    }

    #[test]
    fn reentrant_memo_failure_still_routes_to_its_error_boundary() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{BOUNDARY}
            import {{ computed, untracked }} from "nsh";
            const s = signal(0);
            globalThis.s = s;
            const Reentrant = () => {{
                const m = computed(() => {{
                    const v = s();
                    if (v === 1) {{
                        s.set(2);
                        untracked(m);
                        throw new Error("binding");
                    }}
                    return v;
                }});
                const t = element("text");
                insert(t, () => "v" + m());
                return t;
            }};
            mount(() => {{
                const v = element("view");
                insert(v, boundary(() => component(Reentrant, {{}}), "outer"));
                return v;
            }});
            "#
        ))
        .unwrap();
        assert_eq!(texts(&host), ["v0"]);
        assert!(host.eval_script("reenter.js", "s.set(1)").is_ok());
        assert_eq!(texts(&host), ["set v2", "outer caught binding"]);
    }

    /// A function fallback is called with the error and the reset whatever
    /// parameters it declares (`(...args)` and defaults count none); an
    /// element is shown as is.
    #[test]
    fn a_function_fallback_gets_the_error_whatever_it_declares() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount, signal, ErrorBoundary } from "nsh";
            import { element, insert, text, component } from "nsh:rt";
            const fail = signal(false);
            globalThis.fail = fail;
            const Risky = () => {
                const t = element("text");
                insert(t, () => { if (fail()) throw new Error("boom"); return "ok"; });
                return t;
            };
            mount(() => {
                const v = element("view");
                insert(v, component(ErrorBoundary, {
                    fallback: (...args) => text(`rest ${args[0].message} ${typeof args[1]}`),
                    get children() { return component(Risky, {}); },
                }));
                insert(v, component(ErrorBoundary, {
                    fallback: (error = new Error("none")) => text(`default ${error.message}`),
                    get children() { return component(Risky, {}); },
                }));
                insert(v, component(ErrorBoundary, {
                    // An element, as compiled JSX passes one: made when read.
                    get fallback() { return text("element"); },
                    get children() { return component(Risky, {}); },
                }));
                return v;
            });
            "#,
        )
        .unwrap();
        assert_eq!(texts(&host), ["ok", "ok", "ok"]);
        host.eval_script("fail.js", "fail.set(true)").unwrap();
        assert_eq!(
            texts(&host),
            ["rest boom function", "default boom", "element"]
        );
    }

    /// A failure in a fallback goes to the boundary above; with no
    /// boundary, the failure throws as before.
    #[test]
    fn error_boundaries_nest() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{BOUNDARY}
            mount(() => {{
                const v = element("view");
                insert(v, boundary(() => boundary(() => component(Risky, {{}}), "inner"), "outer"));
                return v;
            }});
            "#
        ))
        .unwrap();
        assert_eq!(texts(&host), ["n0"]);
        // The inner boundary's fallback throws: the outer one shows that.
        host.eval_script("fail.js", "n.set(1)").unwrap();
        assert_eq!(texts(&host), ["outer caught fallback of binding"]);

        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{BOUNDARY}
            mount(() => component(Risky, {{}}));
            "#
        ))
        .unwrap();
        assert_eq!(texts(&host), ["n0"]);
        assert!(host.eval_script("fail.js", "n.set(1)").is_err());
    }

    #[test]
    fn control_flow_and_keyed_rows() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount, signal } from "nsh";
            import { element, insert, text, cond, each } from "nsh:rt";
            const show = signal(true);
            const items = signal([{ id: "a" }, { id: "b" }, { id: "c" }]);
            globalThis.toggle = () => show.update((s) => !s);
            globalThis.reorder = () => items.set([{ id: "c" }, { id: "a" }, { id: "d" }]);
            mount(() => {
                const v = element("view");
                insert(v, cond(() => show(), () => text("on"), () => text("off")));
                insert(v, each(() => items(), (item, index) => {
                    const t = element("text");
                    insert(t, () => `${item().id}${index()}`);
                    return t;
                }, (item) => item.id));
                return v;
            });
            "#,
        )
        .unwrap();
        let first = ops(&host, false);
        assert!(first.contains(&"text 4 \"on\"".to_owned()), "{first:?}");
        host.eval_script("toggle.js", "toggle()").unwrap();
        assert_eq!(
            ops(&host, false),
            [
                "text 18 \"off\"",
                "remove 4 from 2",
                "insert 18 into 2 before 6"
            ]
        );
        // `b` goes, `c` moves first, `d` is new; `a` and `c` show their new
        // indexes in place.
        host.eval_script("reorder.js", "reorder()").unwrap();
        assert_eq!(
            ops(&host, false),
            [
                "create 20 Text",
                "text 22 \"d2\"",
                "insert 22 into 20",
                "insert 14 into 2 before 6",
                "remove 10 from 2",
                "insert 20 into 2",
                "set text 16 \"c0\"",
                "set text 8 \"a1\"",
            ]
        );
    }

    /// A component whose root is an `<If>`, shown by a dynamic child: the
    /// condition flipping shows the other branch and leaves the
    /// component, and the expression that made it, as they are (Solid's
    /// nested render effect).
    #[test]
    fn a_components_root_condition_does_not_make_it_again() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import {{ mount, signal }} from "nsh";
            import {{ element, insert, cond, component }} from "nsh:rt";
            const on = signal(false);
            const made = [];
            globalThis.toggle = () => on.update((v) => !v);
            globalThis.count = () => report(made);
            function Panel() {{
                made.push("panel");
                return cond(() => on(), () => text("zoomed"), () => text("inline"));
            }}
            mount(() => {{
                const v = element("view");
                insert(v, () => {{ made.push("expression"); return component(Panel, {{}}); }});
                return v;
            }});
            "#
        ))
        .unwrap();
        host.eval_script("toggle.js", "toggle(); toggle(); toggle(); count()")
            .unwrap();
        let texts = reported(&host);
        assert_eq!(
            texts.last().map(String::as_str),
            Some(r#"["expression","panel"]"#),
            "{texts:?}"
        );
    }

    /// `key="index"` keeps rows by position: changed strings update their
    /// rows in place; a key function gets the index too.
    #[test]
    fn rows_keyed_by_index() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount, signal } from "nsh";
            import { element, insert, each } from "nsh:rt";
            const lines = signal(["a"]);
            globalThis.stream = (v) => lines.set(v);
            const render = (item) => {
                const t = element("text");
                insert(t, () => item());
                return t;
            };
            mount(() => {
                const v = element("view");
                insert(v, each(() => lines(), render, "index"));
                const w = element("view");
                insert(w, each(() => lines(), render, (item, i) => i));
                insert(v, w);
                return v;
            });
            "#,
        )
        .unwrap();
        ops(&host, false);
        host.eval_script("stream.js", "stream(['ab'])").unwrap();
        assert_eq!(
            ops(&host, false),
            ["set text 6 \"ab\"", "set text 12 \"ab\""]
        );
        host.eval_script("stream.js", "stream(['ab', 'c'])")
            .unwrap();
        let grown = ops(&host, false);
        assert_eq!(
            grown.iter().filter(|l| l.starts_with("create")).count(),
            2,
            "{grown:?}"
        );
        assert!(!grown.iter().any(|l| l.starts_with("remove")), "{grown:?}");
    }

    /// Lazy rows: past the first 32, new rows are placeholders until the
    /// core asks for them; asked, they render in their places, and the
    /// array's changes move and drop rows rendered and waiting alike.
    #[test]
    fn lazy_rows_render_when_asked() {
        let host = Host::new().unwrap();
        host.set_lazy_rows(true);
        host.eval_source(
            r#"
            import { mount, signal } from "nsh";
            import { element, insert, each } from "nsh:rt";
            const items = signal(Array.from({ length: 40 }, (_, i) => `r${i}`));
            globalThis.update = (f) => items.set(f(items()));
            mount(() => {
                const v = element("view");
                insert(v, each(() => items(), (item) => {
                    const t = element("text");
                    insert(t, () => item());
                    return t;
                }));
                return v;
            });
            "#,
        )
        .unwrap();
        let made = ops(&host, false);
        let placeholders: Vec<NodeId> = made
            .iter()
            .filter_map(|l| {
                l.strip_prefix("Placeholder { id: ")
                    .and_then(|r| r.strip_suffix(" }"))
                    .map(|id| id.parse().unwrap())
            })
            .collect();
        assert_eq!(placeholders.len(), 8, "{made:?}");
        assert!(made.iter().any(|l| l.ends_with("\"r31\"")));
        assert!(!made.iter().any(|l| l.ends_with("\"r32\"")));
        // Two asked for: rendered in their placeholders' places.
        host.deliver(nsh_core::element::JsEvent::Rows(vec![
            placeholders[0],
            placeholders[1],
        ]));
        let rendered = ops(&host, false);
        assert!(
            rendered.iter().any(|l| l.ends_with("\"r32\"")),
            "{rendered:?}"
        );
        assert!(rendered.iter().any(|l| l.ends_with("\"r33\"")));
        assert!(!rendered.iter().any(|l| l.ends_with("\"r34\"")));
        for p in &placeholders[..2] {
            assert!(
                rendered
                    .iter()
                    .any(|l| l.starts_with(&format!("remove {p} from"))),
                "{rendered:?}"
            );
        }
        // r39 (waiting) to the front, r32 (rendered) out: r39 stays a
        // placeholder, moved; nothing is rendered again.
        host.eval_script(
            "update.js",
            "update((a) => [a[39], ...a.slice(0, 32), ...a.slice(33, 39)])",
        )
        .unwrap();
        let changed = ops(&host, false);
        assert!(
            changed
                .iter()
                .any(|l| l.starts_with(&format!("insert {} into", placeholders[7]))),
            "{changed:?}"
        );
        assert!(
            !changed.iter().any(|l| l.starts_with("text ")),
            "{changed:?}"
        );
        assert!(changed.iter().any(|l| l.starts_with("remove ")));
        // Asked for at the front: rendered there; a row gone is ignored.
        host.deliver(nsh_core::element::JsEvent::Rows(vec![
            placeholders[7],
            placeholders[0],
        ]));
        let rendered = ops(&host, false);
        assert!(
            rendered.iter().any(|l| l.ends_with("\"r39\"")),
            "{rendered:?}"
        );
        assert_eq!(
            rendered.iter().filter(|l| l.starts_with("text ")).count(),
            1
        );
    }

    /// Rows of repeated values (keyed by value, by index and by a key
    /// function) end up in the array's order: equal keys match in order,
    /// and the reconcile anchors appends on nodes in place.
    #[test]
    fn rows_with_duplicate_keys_follow_the_array() {
        use std::collections::HashMap;

        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount, signal } from "nsh";
            import { element, insert, each } from "nsh:rt";
            const values = signal([]);
            globalThis.show = (v) => values.set(v);
            const render = (item) => {
                const t = element("text");
                insert(t, () => String(item()));
                return t;
            };
            mount(() => {
                const v = element("view");
                for (const key of [undefined, "index", (item) => item]) {
                    const w = element("view");
                    insert(w, each(() => values(), render, key));
                    insert(v, w);
                }
                return v;
            });
            "#,
        )
        .unwrap();
        // The tree the ops build: children per parent, the text of text
        // nodes.
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut texts: HashMap<u32, String> = HashMap::new();
        let apply = |children: &mut HashMap<u32, Vec<u32>>, texts: &mut HashMap<u32, String>| {
            let mut out = Vec::new();
            out.extend(host.take_ops().ops);
            for op in out {
                match op {
                    Op::CreateText { id, text } | Op::SetText { id, text } => {
                        texts.insert(id, text);
                    }
                    Op::Insert {
                        parent,
                        child,
                        before,
                    } => {
                        let list = children.entry(parent).or_default();
                        list.retain(|&c| c != child);
                        let at = before
                            .and_then(|b| list.iter().position(|&c| c == b))
                            .unwrap_or(list.len());
                        list.insert(at, child);
                    }
                    Op::Remove { parent, child } => {
                        children.entry(parent).or_default().retain(|&c| c != child);
                    }
                    _ => {}
                }
            }
        };
        apply(&mut children, &mut texts);
        let root = children[&1][0];
        let lists = children[&root].clone();
        assert_eq!(lists.len(), 3);
        let history: &[&[u32]] = &[
            &[1],
            &[2, 1],
            &[3, 2, 1],
            &[2, 3, 2, 1],
            &[1, 2, 3, 2, 1],
            &[2, 1, 2, 3, 2],
            &[2, 2, 1, 2, 3],
            &[3, 2, 2, 2, 1],
            &[1, 3, 1, 3, 2],
            &[],
            &[4, 4, 4],
            &[5, 4, 5, 4],
        ];
        // Then arrays of up to 8 values out of 4, pseudo-random.
        let mut seed = 7u32;
        let mut next = move |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        let random: Vec<Vec<u32>> = (0..300)
            .map(|_| (0..next(9)).map(|_| next(4)).collect())
            .collect();
        for values in history
            .iter()
            .copied()
            .chain(random.iter().map(Vec::as_slice))
        {
            let list = values.iter().map(u32::to_string).collect::<Vec<_>>();
            host.eval_script("show.js", &format!("show([{}])", list.join(",")))
                .unwrap();
            apply(&mut children, &mut texts);
            for &w in &lists {
                let shown: Vec<_> = children
                    .get(&w)
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                    .iter()
                    .map(|row| texts[&children[row][0]].clone())
                    .collect();
                assert_eq!(shown, list, "rows of {w}");
            }
        }
    }

    /// A run of dynamic children (one insert): a change in one leaves the
    /// others' nodes alone (`<Text>{spans()}{tail()}</Text>`).
    #[test]
    fn dynamic_siblings_run_alone() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import {{ mount, signal }} from "nsh";
            import {{ element, insert }} from "nsh:rt";
            const words = signal(["a"]);
            let tails = 0;
            globalThis.grow = () => words.update((w) => [...w, "b"]);
            globalThis.check = () => report(tails);
            const tail = () => {{ tails++; return element("view"); }};
            mount(() => {{
                const t = element("text");
                insert(t, [() => words().map((w) => text(w)), () => tail()]);
                return t;
            }});
            "#
        ))
        .unwrap();
        ops(&host, false);
        host.eval_script("grow.js", "grow()").unwrap();
        assert_eq!(
            ops(&host, false),
            [
                "text 8 \"a\"",
                "text 10 \"b\"",
                "remove 4 from 2",
                "insert 8 into 2 before 6",
                "insert 10 into 2 before 6"
            ]
        );
        host.eval_script("check.js", "check()").unwrap();
        assert_eq!(reported(&host), ["1"]);
    }

    /// So do dynamic children in nested arrays (components beside each other
    /// that return fragments): a change in one fragment makes nothing of
    /// another again, whether the fragments are among the children as they
    /// are, given by a function there, or in a fragment of their own.
    #[test]
    fn dynamic_children_of_sibling_fragments_run_alone() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import {{ cleanup, mount, signal }} from "nsh";
            import {{ component, cond, element, insert }} from "nsh:rt";
            const shown = signal(false);
            const open = signal(true);
            const log = [];
            globalThis.toggle = () => shown.update((v) => !v);
            globalThis.close = () => open.set(false);
            globalThis.check = () => report(log.splice(0));
            const Card = () => [() => cond(() => shown(), () => text("card"))];
            const Field = (props) => {{
                log.push(`make ${{props.name}}`);
                cleanup(() => log.push(`drop ${{props.name}}`));
                return text(props.name);
            }};
            const Ticket = (props) => [
                () => cond(() => open(), () => component(Field, {{ name: props.name }})),
            ];
            const card = () => component(Card, {{}});
            const ticket = (name) => component(Ticket, {{ name }});
            mount(() => {{
                const root = element("view");
                for (const children of [
                    [card(), ticket("plain")],
                    [card(), () => ticket("given")],
                    [[card(), [ticket("nested")]]],
                ]) {{
                    const v = element("view");
                    insert(v, children);
                    insert(root, v);
                }}
                return root;
            }});
            check();
            "#
        ))
        .unwrap();
        assert_eq!(
            reported(&host).last().map(String::as_str),
            Some(r#"["make plain","make given","make nested"]"#)
        );
        host.eval_script("toggle.js", "toggle(); toggle(); toggle(); check()")
            .unwrap();
        assert_eq!(reported(&host).last().map(String::as_str), Some("[]"));
        // Each still follows what it reads itself.
        host.eval_script("close.js", "close(); check()").unwrap();
        assert_eq!(
            reported(&host).last().map(String::as_str),
            Some(r#"["drop plain","drop given","drop nested"]"#)
        );
    }

    /// So do the children of a component that shows only them
    /// (`<>{props.children}</>`): the `children` getter is alone in its
    /// fragment, but what it gives has siblings of its own.
    #[test]
    fn dynamic_children_of_a_lone_getter_run_alone() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import {{ cleanup, mount, signal }} from "nsh";
            import {{ component, cond, element, insert }} from "nsh:rt";
            const shown = signal(false);
            const open = signal(true);
            const log = [];
            globalThis.toggle = () => shown.update((v) => !v);
            globalThis.close = () => open.set(false);
            globalThis.check = () => report(log.splice(0));
            const Group = (props) => [() => props.children];
            const Field = () => {{
                log.push("make");
                cleanup(() => log.push("drop"));
                return text("field");
            }};
            mount(() => {{
                const v = element("view");
                insert(v, component(Group, {{
                    get children() {{
                        return [
                            () => cond(() => shown(), () => text("card")),
                            () => cond(() => open(), () => component(Field, {{}})),
                        ];
                    }},
                }}));
                return v;
            }});
            check();
            "#
        ))
        .unwrap();
        assert_eq!(
            reported(&host).last().map(String::as_str),
            Some(r#"["make"]"#)
        );
        host.eval_script("toggle.js", "toggle(); toggle(); toggle(); check()")
            .unwrap();
        assert_eq!(reported(&host).last().map(String::as_str), Some("[]"));
        // It still follows what it reads itself.
        host.eval_script("close.js", "close(); check()").unwrap();
        assert_eq!(
            reported(&host).last().map(String::as_str),
            Some(r#"["drop"]"#)
        );
    }

    /// A function alone in a fragment is shown as one outside it: an array it
    /// gives again, changed in place, shows the change, and one that throws
    /// runs once.
    #[test]
    fn a_function_alone_in_a_fragment_runs_as_a_bare_one() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{BOUNDARY}
            const items = signal(["a"], {{ equals: false }});
            let runs = 0;
            globalThis.push = () => {{
                const list = items();
                list.push("b");
                items.set(list);
            }};
            const Bad = () => {{
                const t = element("text");
                insert(t, [() => {{
                    runs++;
                    throw new Error("bad");
                }}]);
                return t;
            }};
            mount(() => {{
                const v = element("view");
                const t = element("text");
                insert(t, [[() => items()]]);
                insert(v, t);
                insert(v, boundary(() => component(Bad, {{}}), "outer"));
                insert(v, text("runs " + runs));
                return v;
            }});
            "#
        ))
        .unwrap();
        assert_eq!(texts(&host), ["a", "outer caught bad", "runs 1"]);
        host.eval_script("push.js", "push()").unwrap();
        assert_eq!(texts(&host), ["a", "b"]);
    }

    /// Children too deep or too many to read are an error, not a hang, with
    /// a function among them as without: an array holding itself twice
    /// doubles at each level.
    #[test]
    fn dynamic_children_in_an_array_holding_itself_are_an_error() {
        let host = Host::new().unwrap();
        let error = host
            .eval_source(
                r#"
                import { mount } from "nsh";
                import { element, insert } from "nsh:rt";
                mount(() => {
                    const v = element("view");
                    const children = [() => null];
                    children.push(children, children);
                    insert(v, children);
                    return v;
                });
                "#,
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("nested too deeply"), "{error}");
    }

    /// `contentStyle` moves a scroll view's children into a view
    /// it styles, whatever order props and children come in.
    #[test]
    fn scroll_content_container() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount, signal } from "nsh";
            import { element, insert, prop, append, text } from "nsh:rt";
            const show = signal(false);
            globalThis.toggle = () => show.update((s) => !s);
            mount(() => {
                const v = element("view");
                const s = element("scroll");
                prop(s, "contentStyle", { flexGrow: 1 });
                append(s, text("a"));
                insert(s, () => (show() ? text("b") : null));
                append(v, s);
                const t = element("scroll");
                append(t, text("c"));
                prop(t, "contentClass", "grow");
                append(v, t);
                return v;
            });
            "#,
        )
        .unwrap();
        let first = ops(&host, false);
        for line in [
            "create 4 Scroll",
            "create 6 View",
            "insert 6 into 4",
            "style 6",
            "insert 8 into 6",
            "insert 12 into 10",
            "create 14 View",
            "insert 14 into 10 before 12",
            "insert 12 into 14",
        ] {
            assert!(first.contains(&line.to_owned()), "{line}: {first:?}");
        }
        host.eval_script("toggle.js", "toggle()").unwrap();
        assert_eq!(ops(&host, false), ["text 16 \"b\"", "insert 16 into 6"]);
    }

    /// The primitives and the globals `If` / `Each` as values: what
    /// `<C />` calls when `C` holds one.
    #[test]
    fn primitives_and_control_flow_are_components() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount, signal, View, Text, Image } from "nsh";
            import { component } from "nsh:rt";
            const show = signal(true);
            globalThis.toggle = () => show.update((s) => !s);
            if (typeof Image.getSize !== "function" || typeof Image.prefetch !== "function") {
                throw new Error("Image carries its functions");
            }
            mount(() => component(View, {
                testID: "box",
                get children() {
                    return [
                        component(If, {
                            get when() { return show(); },
                            get children() { return component(Text, { children: "on" }); },
                            get else() { return component(Image, { src: "x" }); },
                        }),
                        component(Each, { of: ["a", "b"], children: (item) => component(Text, { get children() { return item(); } }) }),
                    ];
                },
            }));
            "#,
        )
        .unwrap();
        let first = ops(&host, false);
        for line in ["create 2 View", "create 4 Text", "text 6 \"on\""] {
            assert!(first.contains(&line.to_owned()), "{line}: {first:?}");
        }
        assert!(first.iter().any(|l| l.contains("TestId")), "{first:?}");
        assert!(first.iter().any(|l| l.contains("\"b\"")), "{first:?}");
        host.eval_script("toggle.js", "toggle()").unwrap();
        let toggled = ops(&host, false);
        assert!(toggled.iter().any(|l| l.ends_with("Image")), "{toggled:?}");
    }

    #[test]
    fn contexts_reach_what_providers_render() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import {{ context, mount }} from "nsh";
            import {{ component }} from "nsh:rt";
            const Theme = context("light");
            const seen = [Theme()];
            const Child = () => {{ seen.push(Theme()); return null; }};
            mount(() => component(Theme.Provider, {{
                value: "dark",
                get children() {{ return [component(Child, {{}}), () => component(Child, {{}})]; }},
            }}));
            report(seen);
            "#
        ))
        .unwrap();
        assert_eq!(reported(&host), [r#"["light","dark","dark"]"#]);
    }

    /// A provider's child is made once: a sibling that changes (a condition
    /// beside it, as a Dialog's children through its insets provider) does
    /// not call the child's function again, which would make it anew.
    #[test]
    fn a_providers_child_is_not_made_again_when_a_sibling_changes() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import {{ context, mount, signal }} from "nsh";
            import {{ component }} from "nsh:rt";
            const Theme = context("light");
            const on = signal(false);
            const made = [];
            globalThis.toggle = () => on.update((v) => !v);
            globalThis.count = () => report(made);
            const Child = () => {{ made.push(Theme()); return null; }};
            mount(() => component(Theme.Provider, {{
                value: "dark",
                get children() {{ return [() => (on() ? "on" : "off"), () => component(Child, {{}})]; }},
            }}));
            "#
        ))
        .unwrap();
        host.eval_script("toggle.js", "toggle(); toggle(); toggle(); count()")
            .unwrap();
        let texts = reported(&host);
        assert_eq!(
            texts.last().map(String::as_str),
            Some(r#"["dark"]"#),
            "{texts:?}"
        );
    }

    /// So is a child in what a function among the children gives: each
    /// function in it gets a memo of its own too.
    #[test]
    fn a_providers_child_in_a_functions_result_is_not_made_again() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import {{ context, mount, signal }} from "nsh";
            import {{ component }} from "nsh:rt";
            const Theme = context("light");
            const on = signal(false);
            const made = [];
            globalThis.toggle = () => on.update((v) => !v);
            globalThis.count = () => report(made);
            const Child = () => {{ made.push(Theme()); return null; }};
            mount(() => component(Theme.Provider, {{
                value: "dark",
                get children() {{
                    return () => [() => (on() ? "on" : "off"), () => component(Child, {{}})];
                }},
            }}));
            "#
        ))
        .unwrap();
        host.eval_script("toggle.js", "toggle(); toggle(); toggle(); count()")
            .unwrap();
        let texts = reported(&host);
        assert_eq!(
            texts.last().map(String::as_str),
            Some(r#"["dark"]"#),
            "{texts:?}"
        );
    }

    /// A lone child is read again under the context set once for it: setting
    /// it again on each run would stack a frame per run, which every lookup
    /// walks and whose drop recurses. A list down to one function runs it
    /// under the boundary as well.
    #[test]
    fn a_lone_child_read_many_times_keeps_one_context() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import {{ context, mount, signal, ErrorBoundary, Loading }} from "nsh";
            import {{ component }} from "nsh:rt";
            const Theme = context("light");
            const n = signal(0);
            const seen = [];
            const props = () => ({{
                value: "dark",
                fallback: (error) => text(`caught ${{error?.message}}`),
                get children() {{
                    const value = n();
                    return [value].map((v) => () => {{
                        if (v < 0) throw new Error("item");
                        if (v % 50000 === 0) seen.push(`${{v}} ${{Theme()}}`);
                        return null;
                    }});
                }},
            }});
            mount(() => [ErrorBoundary, Loading, Theme.Provider].map((C) => component(C, props())));
            globalThis.run = () => {{ for (let i = 1; i <= 100000; i++) n.set(i); report(seen); }};
            globalThis.fail = () => n.set(-1);
            "#
        ))
        .unwrap();
        host.eval_script("run.js", "run()").unwrap();
        assert_eq!(
            reported(&host),
            [concat!(
                r#"["0 light","0 light","0 dark","50000 light","50000 light","50000 dark","#,
                r#""100000 light","100000 light","100000 dark"]"#
            )]
        );
        // Without a boundary above, the two others throw out of the write.
        assert!(host.eval_script("fail.js", "fail()").is_err());
        assert_eq!(texts(&host), ["caught item"]);
    }

    /// A lone child that throws under providers is rendered once: a memo that
    /// failed runs again for each reader, which nested providers double each
    /// time. The error goes to the boundary, or out of `mount` without one.
    #[test]
    fn a_providers_child_that_throws_is_rendered_once() {
        for boundary in [true, false] {
            let host = Host::new().unwrap();
            let result = host.eval_source(&format!(
                r#"{REPORT}
                import {{ context, mount, ErrorBoundary, Loading }} from "nsh";
                import {{ component }} from "nsh:rt";
                const Theme = context("light");
                let runs = 0;
                globalThis.count = () => report(runs);
                const provide = (depth) => component(depth % 2 ? Theme.Provider : Loading, {{
                    value: "dark",
                    get children() {{
                        if (depth) return provide(depth - 1);
                        runs++;
                        throw new Error("child");
                    }},
                }});
                mount(() => {boundary}
                    ? component(ErrorBoundary, {{
                        fallback: (error) => text(`caught ${{error.message}}`),
                        get children() {{ return provide(5); }},
                    }})
                    : provide(5));
                "#
            ));
            assert_eq!(result.is_ok(), boundary, "{result:?}");
            let shown = texts(&host);
            assert_eq!(shown.iter().any(|t| t == "caught child"), boundary);
            host.eval_script("count.js", "count()").unwrap();
            assert_eq!(texts(&host), ["1"], "boundary: {boundary}");
        }
    }

    #[test]
    fn evaluate_rejects_wrong_arguments_and_receivers() {
        let host = Host::new().unwrap();
        host.eval_source(&format!(r#"{REPORT}
            import {{ element }} from "nsh:rt";
            const web = element("webview");
            const results = [web.evaluate(42), web.evaluate.call(null, "1"), web.evaluate("1", 5), web.evaluate("1", {{ timeout: -1 }})];
            report(results.every(value => value instanceof Promise));
            Promise.all(results.map(value => value.catch(error => error.name))).then(report);
            globalThis.keep = web;
        "#)).unwrap();
        host.run_jobs();
        assert_eq!(
            reported(&host),
            [
                "true",
                r#"["TypeError","TypeError","TypeError","RangeError"]"#
            ]
        );
    }

    #[test]
    fn node_methods_send_commands() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { element } from "nsh:rt";
            const s = element("scroll");
            s.scrollTo({ y: 10, animated: false });
            s.scrollToIndex({ index: 3 });
            const i = element("input");
            i.focus();
            i.setSelection(2);
            i.insertText("pasted");
            i.commitComposition();
            // A view that takes presses: the platforms move the keyboard
            // focus to it, as Tab does.
            const v = element("view");
            v.focus();
            v.blur();
            // The frames its change moves, with its own transition.
            v.animateLayout({ type: "bezier", bezier: [0.3, 0, 0, 1], duration: 200 });
            v.animateLayout();
            globalThis.keep = [s, i, v];
            "#,
        )
        .unwrap();
        let commands: Vec<String> = ops(&host, false)
            .into_iter()
            .filter(|o| o.starts_with("Command"))
            .collect();
        assert_eq!(
            commands,
            [
                "Command { id: 2, command: ScrollTo { x: 0pt, y: 10pt, animated: false } }",
                "Command { id: 2, command: ScrollToIndex { index: 3, animated: true, view_position: 0%, view_offset: 0pt } }",
                "Command { id: 4, command: Focus }",
                "Command { id: 4, command: SetSelection { start: 2, end: 2 } }",
                "Command { id: 4, command: InsertText(\"pasted\") }",
                "Command { id: 4, command: CommitComposition }",
                "Command { id: 6, command: Focus }",
                "Command { id: 6, command: Blur }",
                "Command { id: 6, command: LayoutAnimation(LayoutAnimation { create: None, update: Some(LayoutTransition { curve: Bezier([0.3, 0.0, 0.0, 1.0]), property: Opacity, duration_ms: 200.0, delay_ms: 0.0 }), delete: None }) }",
                "Command { id: 6, command: LayoutAnimation(LayoutAnimation { create: None, update: Some(LayoutTransition { curve: EaseInEaseOut, property: Opacity, duration_ms: 300.0, delay_ms: 0.0 }), delete: None }) }",
            ]
        );
    }

    #[test]
    fn component_prop_unbinds_when_set_to_a_value() {
        let host = Host::new().unwrap();
        // `prop` passes no previous value: the node knows it was bound.
        host.eval_source(
            r#"
            import { element, prop } from "nsh:rt";
            import { AnimatedValue } from "nsh";
            const n = element("native");
            prop(n, "component", "com.example.thing");
            prop(n, "$progress", new AnimatedValue(0));
            prop(n, "$progress", 0.5);
            prop(n, "$progress", 0.75);
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        let props: Vec<_> = ops
            .iter()
            .filter_map(|o| match o {
                Op::SetProp {
                    prop: nsh_core::Prop::ComponentPropBinding(name, node),
                    ..
                } if &**name == "progress" => Some(format!("bind {}", node.is_some())),
                Op::SetProp {
                    prop: nsh_core::Prop::ComponentProp(name, value),
                    ..
                } if &**name == "progress" => Some(format!("{value:?}")),
                _ => None,
            })
            .collect();
        assert_eq!(
            props,
            [
                "bind true",
                "bind false",
                "Some(Number(0.5))",
                "Some(Number(0.75))"
            ],
            "{ops:?}"
        );
    }

    #[test]
    fn component_prop_keeps_its_node() {
        use nsh_core::animation::AnimationOp;
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { element, prop } from "nsh:rt";
            import { AnimatedValue } from "nsh";
            globalThis.keep = (() => {
                const n = element("native");
                prop(n, "component", "com.example.thing");
                prop(n, "$progress", new AnimatedValue(0).mul(2));
                return n;
            })();
            "#,
        )
        .unwrap();
        let mut first = Vec::new();
        first.extend(host.take_ops().ops);
        assert!(
            first.iter().any(|o| matches!(
                o,
                Op::SetProp {
                    prop: nsh_core::Prop::ComponentPropBinding(name, Some(_)), .. } if &**name == "progress"
            )),
            "{first:?}"
        );
        // Only the element holds the derived node (and, through it, its value).
        host.collect_garbage();
        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        assert!(
            !ops.iter()
                .any(|o| matches!(o, Op::Animation(AnimationOp::Release { .. }))),
            "{ops:?}"
        );
        // The element goes, and its nodes with it.
        host.eval_script("drop.js", "keep = undefined").unwrap();
        host.collect_garbage();
        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        assert!(
            ops.iter()
                .any(|o| matches!(o, Op::Animation(AnimationOp::Release { .. }))),
            "{ops:?}"
        );
    }

    /// A `tooltip` given by a memo (a component's element in a development
    /// bundle: its hot proxy's) is the element the memo gives, and follows it.
    #[test]
    fn a_tooltip_given_by_a_memo_follows_it() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { computed, signal } from "nsh";
            import { element, prop } from "nsh:rt";
            const tips = [element("view"), element("view")];
            const shown = signal(0);
            prop(element("view"), "tooltip", computed(() => tips[shown()]));
            shown.set(1);
            "#,
        )
        .unwrap();
        assert_eq!(tooltips(&host), ["Node(2)", "Node(4)"]);
    }

    /// A tooltip memo stays followed after another prop of its spread
    /// changed, which leaves it alone, and when what a bound prop reads
    /// changed and gave the same memo: that sets the memo's element again
    /// (the core keeps it as it is).
    #[test]
    fn a_tooltip_memo_is_followed_after_what_set_it_ran_again() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { computed, signal } from "nsh";
            import { bindProp, element, spread } from "nsh:rt";
            const tips = [element("view"), element("view")];
            const shown = signal(0);
            const id = signal("a");
            const tip = computed(() => tips[shown()]);
            spread(element("view"), {
                get testID() { return id(); },
                get tooltip() { return tip; },
            });
            bindProp(element("view"), "tooltip", () => (id(), tip));
            id.set("b");
            shown.set(1);
            "#,
        )
        .unwrap();
        assert_eq!(
            tooltips(&host),
            ["Node(2)", "Node(2)", "Node(2)", "Node(4)", "Node(4)"]
        );
    }

    /// Layered host props keep later spreads winning across earlier updates,
    /// restore earlier static/dynamic values when a later spread drops a key,
    /// call function spreads once per run, and keep `ref` and element props
    /// independent.
    #[test]
    fn layered_host_spreads_preserve_order_restores_closures_refs_and_elements() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { signal } from "nsh";
            import { bindProp, element, prop, spread } from "nsh:rt";

            // 1. Dynamic attr before spread: earlier update must not overwrite
            //    the later spread and must not re-read unrelated getters.
            const early = signal("e1");
            let restReads = 0;
            const rest = {
              testID: "from-rest",
              get accessibilityLabel() { restReads++; return "lbl"; },
            };
            const v1 = element("view");
            bindProp(v1, "testID", () => early(), 0);
            spread(v1, rest, undefined, -1);
            const readsAfterMount = restReads;
            early.set("e2");
            if (restReads !== readsAfterMount) throw new Error("rest getter re-read");

            // 2. Static fallback before dynamic spread: dropping a key restores it.
            const dyn = signal({ testID: "override" });
            const v2 = element("view");
            prop(v2, "testID", "base", 0);
            spread(v2, () => dyn(), undefined, -1);
            dyn.set({});

            // 3. Multiple spreads: earlier update must not overwrite later spread;
            //    later spread dropping a key restores earlier spread's latest value.
            const s1 = signal({ testID: "a1" });
            const s2 = signal({ testID: "b1" });
            const v3 = element("view");
            spread(v3, () => s1(), undefined, 0);
            spread(v3, () => s2(), undefined, 1);
            s1.set({ testID: "a2" });
            s2.set({});

            // 4. Function spread with closure state: called once per run so
            //    both handlers share closure state.
            let gestureCalls = 0;
            let seen;
            const gesture = () => {
              gestureCalls++;
              let state;
              return {
                onFocus: () => { state = "begun"; },
                onPress: () => { seen = state; },
              };
            };
            const v4 = element("view");
            prop(v4, "testID", "g", 0);
            spread(v4, () => gesture(), undefined, -1);
            if (gestureCalls !== 1) throw new Error("gesture calls: " + gestureCalls);
            globalThis.__v4 = v4;
            globalThis.__seen = () => seen;

            // 5. Tooltip before dynamic spread is built once and restored if overridden & dropped.
            let tipBuilt = 0;
            const open = signal(false);
            const tip = (() => { tipBuilt++; return element("view"); })();
            const v5 = element("view");
            prop(v5, "tooltip", tip, 0);
            spread(v5, () => (open() ? { accessibilityLabel: "open" } : { accessibilityLabel: "closed" }), undefined, -1);
            open.set(true);
            open.set(false);
            open.set(true);
            if (tipBuilt !== 1) throw new Error("tip built: " + tipBuilt);
            "#,
        )
        .unwrap();
        let ops = host.take_ops().ops;
        let ids_for = |target: nsh_core::NodeId| -> Vec<Option<String>> {
            ops.iter()
                .filter_map(|o| match o {
                    Op::SetProp {
                        id,
                        prop: nsh_core::Prop::TestId(val),
                    } if *id == target => Some(val.as_ref().map(|s| s.to_string())),
                    _ => None,
                })
                .collect()
        };
        // v1=2, v2=4, v3=6
        assert_eq!(
            ids_for(2),
            vec![Some("e1".into()), Some("from-rest".into())],
            "v1: early update did not overwrite rest"
        );
        assert_eq!(
            ids_for(4),
            vec![
                Some("base".into()),
                Some("override".into()),
                Some("base".into())
            ],
            "v2: dropping key restored static base"
        );
        assert_eq!(
            ids_for(6),
            vec![Some("a1".into()), Some("b1".into()), Some("a2".into())],
            "v3: s1 update suppressed while s2 owned key, then restored a2 when s2 dropped it"
        );
    }

    /// A later `undefined` counts as not given (both on mount and on update),
    /// a `merge` wrapper dropping a key restores the inner fallback, a function
    /// `tooltip` stays in its layer when its signals change, and an `<Input>`
    /// bound before a spread rewrites its text after the spread drops `value`.
    #[test]
    fn layered_host_spreads_handle_undefined_wrappers_function_tooltips_and_controlled_input() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { signal } from "nsh";
            import { bindProp, element, merge, prop, spread } from "nsh:rt";

            // 1. Mount with `{ testID: undefined }` keeps earlier static "base".
            const a1 = signal({ testID: undefined });
            const v1 = element("view");
            prop(v1, "testID", "base", 0);
            spread(v1, () => a1(), undefined, -1);

            // 2. Update from `{ testID: "x" }` to `{ testID: undefined }` restores "base".
            const a2 = signal({ testID: "x" });
            const v2 = element("view");
            prop(v2, "testID", "base", 0);
            spread(v2, () => a2(), undefined, -1);
            a2.set({ testID: undefined });

            // 3. Earlier dynamic attr starts at `undefined`, later spread sets "x",
            //    earlier updates to "late" (must not overwrite), later updates to
            //    `{ testID: undefined }` (must restore "late").
            const early3 = signal(undefined);
            const a3 = signal({ testID: "x" });
            const v3 = element("view");
            bindProp(v3, "testID", () => early3(), 0);
            spread(v3, () => a3(), undefined, -1);
            early3.set("late");
            a3.set({ testID: undefined });

            // 4. `<Box {...over()} />` where `Box = (props) => <View testID="inner" {...props} />`:
            //    dropping `testID` from `over()` restores "inner".
            const over4 = signal({ testID: "outer" });
            const boxProps = merge(() => over4());
            const v4 = element("view");
            prop(v4, "testID", "inner", 0);
            spread(v4, boxProps, undefined, -1);
            over4.set({});

            // 5. `<View tooltip={tip} {...over()} />` with `tip` a function:
            //    updating `tip` while `over()` sets a tooltip must not overwrite it;
            //    dropping `over().tooltip` restores `tip`'s latest tooltip.
            const tipLabel = signal("tip-1");
            const tip = () => {
              const t = element("view");
              prop(t, "testID", tipLabel());
              return t;
            };
            const spreadTip = element("view");
            prop(spreadTip, "testID", "spread-tip");
            const over5 = signal({ tooltip: spreadTip });
            const v5 = element("view");
            prop(v5, "tooltip", tip, 0);
            spread(v5, () => over5(), undefined, -1);
            tipLabel.set("tip-2");
            globalThis.__dropTip = () => over5.set({});

            // 6. `<Input value={a()} {...over()} />`: once the spread gives no `value`,
            //    user types, and `a` is set to the value it already has -> text is put back.
            const val6 = signal("keep");
            const over6 = signal({ value: "from-spread" });
            const v6 = element("input");
            prop(v6, "onChange", () => val6.set("keep"));
            bindProp(v6, "value", () => val6(), 0);
            spread(v6, () => over6(), undefined, -1);
            over6.set({});
            "#,
        )
        .unwrap();

        let ops = host.take_ops().ops;
        let ids_for = |target: nsh_core::NodeId| -> Vec<Option<String>> {
            ops.iter()
                .filter_map(|o| match o {
                    Op::SetProp {
                        id,
                        prop: nsh_core::Prop::TestId(val),
                    } if *id == target => Some(val.as_ref().map(|s| s.to_string())),
                    _ => None,
                })
                .collect()
        };
        let tooltips_for =
            |ops: &[Op], target: nsh_core::NodeId| -> Vec<nsh_core::overlay::TooltipContent> {
                ops.iter()
                    .filter_map(|o| match o {
                        Op::SetProp {
                            id,
                            prop: nsh_core::Prop::Tooltip(val),
                        } if *id == target => Some(val.clone()),
                        _ => None,
                    })
                    .collect()
            };

        // v1=2, v2=4, v3=6, v4=8, spreadTip=10, v5=12, tip1=14, tip2=16, v6=18
        assert_eq!(
            ids_for(2),
            vec![Some("base".into())],
            "v1: mount with undefined in spread keeps base"
        );
        assert_eq!(
            ids_for(4),
            vec![Some("base".into()), Some("x".into()), Some("base".into())],
            "v2: update from x to undefined restores base"
        );
        assert_eq!(
            ids_for(6),
            vec![Some("x".into()), Some("late".into())],
            "v3: earlier dynamic starting at undefined tracks TopOnly and restores on undefined"
        );
        assert_eq!(
            ids_for(8),
            vec![
                Some("inner".into()),
                Some("outer".into()),
                Some("inner".into()),
            ],
            "v4: Box wrapper dropping testID restores inner"
        );
        // v5 tooltip: tip-1 (14) on mount, then spreadTip (10) from over5;
        // updating tipLabel created tip-2 (16) but MUST NOT set tooltip(16) while over5 owns it.
        use nsh_core::overlay::TooltipContent;
        assert_eq!(
            tooltips_for(&ops, 12),
            vec![TooltipContent::Node(14), TooltipContent::Node(10)],
            "v5: reactive function tooltip update must not overwrite spread tooltip"
        );

        // Now drop over5's tooltip -> restores tip-2 (16).
        host.eval_source("__dropTip();").unwrap();
        let drop_ops = host.take_ops().ops;
        assert_eq!(
            tooltips_for(&drop_ops, 12),
            vec![TooltipContent::Node(16)],
            "v5: dropping spread tooltip restores latest tip-2"
        );

        // User types into input v6 (id=18); onChangeText writes `val6` to its
        // unchanged value `"keep"` -> rewrite_texts puts `"keep"` back.
        host.dispatch_event(
            18,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "keep!".into(),
                count: 1,
            },
        );
        let rewrite_ops = host.take_ops().ops;
        let rewritten_values: Vec<String> = rewrite_ops
            .iter()
            .filter_map(|o| match o {
                Op::SetProp {
                    id,
                    prop: nsh_core::Prop::Value(val),
                } if *id == 18 => Some(val.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            rewritten_values,
            vec!["keep".to_string()],
            "v6: writing unchanged signal value after spread drops value puts text back"
        );
    }

    /// Every prop the spec types as an element is one of [`ELEMENT_PROPS`].
    #[test]
    fn element_props_are_those_the_spec_types_as_elements() {
        use nsh_core::js::host::HostProps;
        let mut specs = Vec::new();
        <nsh_core::Prop as HostProps>::specs(&mut Default::default(), &mut specs);
        let mut names: Vec<&str> = specs
            .iter()
            .filter(|s| s.ts.contains("JSX.Element"))
            .map(|s| s.name)
            .collect();
        names.sort_unstable();
        let mut ours = ELEMENT_PROPS;
        ours.sort_unstable();
        assert_eq!(names, ours);
    }

    /// The elements among a spread's props are built once each, whatever its
    /// other props do: one is built again when what it reads itself changed,
    /// is gone when it gives none, and goes with the view.
    #[test]
    fn a_spread_builds_an_element_again_only_for_what_it_reads() {
        let host = Host::new().unwrap();
        host.eval_source(
            &[
                REPORT,
                r#"
            import { cleanup, signal } from "nsh";
            import { cond, element, insert, spread } from "nsh:rt";
            const id = signal("a");
            const tip = signal("first");
            const shown = signal(true);
            // What was built, and how many of those are not let go yet.
            const built = [];
            let live = 0;
            const build = (name) => {
                built.push(name);
                live++;
                cleanup(() => live--);
                return element("view");
            };
            const props = {
                get tooltip() { return tip() ? build(tip()) : undefined; },
                get dragPreview() { return build("preview"); },
                get testID() { return id(); },
            };
            // `<If when={shown()}><View {...props} /></If>`.
            insert(element("view"), cond(() => shown(), () => {
                const v = element("view");
                spread(v, props);
                return v;
            }));
            id.set("b");
            id.set("c");
            tip.set("second");
            id.set("d");
            built.push(live);
            tip.set("");
            built.push(live);
            tip.set("third");
            shown.set(false);
            built.push(live);
            tip.set("fourth");
            report(built);
            "#,
            ]
            .concat(),
        )
        .unwrap();
        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        // The parent is 2, the view 4, then what is built.
        assert_eq!(
            tooltips_of(&ops),
            ["Node(6)", "Node(10)", "None", "Node(12)"]
        );
        let previews: Vec<_> = ops
            .iter()
            .filter_map(|o| match o {
                Op::SetProp {
                    prop: nsh_core::Prop::DragPreview(content),
                    ..
                } => Some(*content),
                _ => None,
            })
            .collect();
        assert_eq!(previews, [Some(8)]);
        assert!(
            ops.iter().any(|o| matches!(
                o,
                Op::CreateText { text, .. }
                    if text == r#"["first","preview","second",2,1,"third",0]"#
            )),
            "{ops:?}"
        );
    }

    /// A spread of what an expression gives (`{...(on() ? rest : {})}`) keeps
    /// the element of a getter too, and loses it with the props. What the
    /// expression builds itself is of that call of it, as the handlers it
    /// gives with it are: it is called once a run, and its element goes for
    /// a getter that gives none.
    #[test]
    fn a_spread_of_a_function_keeps_the_element_a_getter_gives() {
        let host = Host::new().unwrap();
        host.eval_source(
            &[
                REPORT,
                r#"
            import { signal } from "nsh";
            import { element, spread } from "nsh:rt";
            const id = signal("a");
            const on = signal(true);
            let built = 0;
            const rest = {
                get testID() { return id(); },
                get tooltip() { built++; return element("view"); },
            };
            spread(element("view"), () => (on() ? rest : {}));
            id.set("b");
            on.set(false);
            on.set(true);
            id.set("c");
            let calls = 0;
            const tip = element("view");
            spread(element("view"), () => (calls++, { testID: id(), tooltip: tip }));
            id.set("d");
            const own = signal(true);
            spread(element("view"), () => (own() ? { tooltip: tip } : { get tooltip() {} }));
            own.set(false);
            report([built, calls]);
            "#,
            ]
            .concat(),
        )
        .unwrap();
        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        assert_eq!(
            tooltips_of(&ops),
            ["Node(4)", "None", "Node(6)", "Node(8)", "Node(8)", "None"]
        );
        assert!(
            ops.iter()
                .any(|o| matches!(o, Op::CreateText { text, .. } if text == "[2,2]")),
            "{ops:?}"
        );
    }

    /// A spread whose other prop throws builds no element for the run that
    /// failed, and one, not one more, once it gives its props.
    #[test]
    fn a_failed_spread_run_leaves_no_element_behind() {
        let host = Host::new().unwrap();
        host.eval_source(
            &[
                REPORT,
                r#"
            import { signal } from "nsh";
            import { element, spread } from "nsh:rt";
            const id = signal("bad");
            let built = 0;
            const props = {
                get tooltip() { built++; return element("view"); },
                get testID() {
                    if (id() === "bad") throw new Error("no");
                    return id();
                },
            };
            const log = [];
            const attempt = (f) => {
                try { f(); } catch { log.push("threw"); }
                log.push(built);
            };
            attempt(() => spread(element("view"), props));
            attempt(() => id.set("a"));
            attempt(() => id.set("bad"));
            attempt(() => id.set("b"));
            report(log);
            "#,
            ]
            .concat(),
        )
        .unwrap();
        assert_eq!(reported(&host), [r#"["threw",0,1,"threw",1,1]"#]);
    }

    /// A `tooltip` that is no element shows nothing. Text, given as it is
    /// or by a function, and numbers also warn: the type lets them through.
    /// The falsy values `cond && <Tooltip>…</Tooltip>` gives while `cond`
    /// is falsy stay quiet.
    #[test]
    fn a_tooltip_that_is_no_element_shows_nothing_and_text_warns() {
        const WARNING: &str = "`tooltip` takes an element: text goes in a `Tooltip` of `nsh/base`";
        for (value, warns) in [
            (r#""Save""#, true),
            (r#"() => "Save""#, true),
            ("42", true),
            ("false", false),
            (r#""""#, false),
            ("0", false),
            ("null", false),
            ("undefined", false),
        ] {
            let host = Host::new().unwrap();
            host.eval_source(&format!(
                r#"
                import {{ element, prop }} from "nsh:rt";
                prop(element("view"), "tooltip", {value});
                "#
            ))
            .unwrap();
            let set = tooltips(&host);
            assert!(set.iter().all(|t| t == "None"), "{value}: {set:?}");
            assert_eq!(host.warned(WARNING), warns, "{value}");
        }
    }

    /// The tooltips the ops since the last call set.
    fn tooltips(host: &Host) -> Vec<String> {
        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        tooltips_of(&ops)
    }

    /// The tooltips `ops` set.
    fn tooltips_of(ops: &[Op]) -> Vec<String> {
        ops.iter()
            .filter_map(|o| match o {
                Op::SetProp {
                    prop: nsh_core::Prop::Tooltip(content),
                    ..
                } => Some(format!("{content:?}")),
                _ => None,
            })
            .collect()
    }

    /// `split` throws what a Proxy trap, an item getter or a key's
    /// `toString` threw (nothing left pending behind a value), and still
    /// keeps getters lazy and enumerable symbols.
    #[test]
    fn split_throws_what_reading_its_arguments_threw() {
        let host = Host::new().unwrap();
        host.eval_source(
            &[
                REPORT,
                r#"
            import { split } from "nsh";
            const log = [];
            const thrower = (message) => () => { throw new Error(message); };
            const fail = (what, f) => {
                try { f(); log.push(`${what} returned`); }
                catch (e) { log.push(`${what}: ${e.message}`); }
            };
            fail("ownKeys", () => split(new Proxy({ a: 1 }, { ownKeys: thrower("ownKeys") }), ["a"]));
            fail("listed", () => split(
                new Proxy({ a: 1 }, { getOwnPropertyDescriptor: thrower("listed") }),
                ["a"],
            ));
            // Listed fine, thrown when copied.
            let calls = 0;
            fail("copied", () => split(new Proxy({ a: 1, b: 2 }, {
                getOwnPropertyDescriptor(target, key) {
                    if (++calls > 2) throw new Error("copied");
                    return Reflect.getOwnPropertyDescriptor(target, key);
                },
            }), ["a"]));
            fail("key", () => split({ a: 1 }, ["a", { toString: thrower("key") }]));
            const keys = ["a"];
            Object.defineProperty(keys, 1, { get: thrower("item"), enumerable: true });
            fail("item", () => split({ a: 1 }, keys));
            let reads = 0;
            const sym = Symbol("s");
            const props = { get a() { reads++; return 1; }, b: 2, [sym]: 3 };
            Object.defineProperty(props, "hidden", { value: 4, enumerable: false });
            const [picked, rest] = split(props, ["a", sym]);
            log.push(
                reads,
                typeof Object.getOwnPropertyDescriptor(picked, "a").get,
                picked[sym],
                Object.keys(rest).join(),
                "hidden" in rest,
                picked.a,
                reads,
            );
            report(log);
            "#,
            ]
            .concat(),
        )
        .unwrap();
        assert_eq!(
            reported(&host),
            [
                r#"["ownKeys: ownKeys","listed: listed","copied: copied","key: key","item: item",0,"function",3,"b",false,1,1]"#
            ]
        );
    }

    /// A spread run fails with what listing the props (a Proxy trap) or
    /// keeping their values (a setter on `Object.prototype`) threw, and the
    /// next spread runs as usual.
    #[test]
    fn spread_throws_what_listing_or_keeping_its_props_threw() {
        let host = Host::new().unwrap();
        host.eval_source(
            &[
                REPORT,
                r#"
            import { element, spread } from "nsh:rt";
            const log = [];
            const thrower = (message) => () => { throw new Error(message); };
            const fail = (what, f) => {
                try { f(); log.push(`${what} returned`); }
                catch (e) { log.push(`${what}: ${e.message}`); }
            };
            fail("ownKeys", () => spread(
                element("view"),
                new Proxy({ testID: "a" }, { ownKeys: thrower("ownKeys") }),
            ));
            fail("listed", () => spread(
                element("view"),
                new Proxy({ testID: "a" }, { getOwnPropertyDescriptor: thrower("listed") }),
            ));
            Object.defineProperty(Object.prototype, "testID", {
                set: thrower("setter"),
                configurable: true,
            });
            fail("setter", () => spread(element("view"), { testID: "a" }));
            delete Object.prototype.testID;
            fail("plain", () => spread(element("view"), { testID: "a" }));
            report(log);
            "#,
            ]
            .concat(),
        )
        .unwrap();
        assert_eq!(
            reported(&host),
            [r#"["ownKeys: ownKeys","listed: listed","setter: setter","plain returned"]"#]
        );
    }

    /// A component's spread never reads the keys it leaves out (`Video`
    /// renders no children, so `children` stays unread on every run), and a
    /// spread's key is its whole name: one with a NUL in it is not `testID`.
    #[test]
    fn spread_leaves_its_keys_out_unread_and_names_keys_whole() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { signal, Video } from "nsh";
            import { component, element, spread } from "nsh:rt";
            const id = signal("a");
            let reads = 0;
            component(Video, {
                get children() { reads++; return element("view"); },
                get testID() { return id(); },
            });
            spread(element("view"), { "testID\u0000x": "b" });
            id.set("c");
            if (reads !== 0) throw new Error(`children read ${reads} times`);
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        let ids: Vec<String> = ops
            .into_iter()
            .filter_map(|o| match o {
                Op::SetProp {
                    prop: nsh_core::Prop::TestId(id),
                    ..
                } => Some(format!("{id:?}")),
                _ => None,
            })
            .collect();
        assert_eq!(ids, [r#"Some("a")"#, r#"Some("c")"#]);
    }

    /// A host element's spread never reads `children`, a getter that builds
    /// the content: the element's own children render it. Read by the spread
    /// too, it would be built once more on every run, and dropped.
    #[test]
    fn spread_leaves_children_to_the_element() {
        let host = Host::new().unwrap();
        host.eval_source(
            &[
                REPORT,
                r#"
            import { signal, View } from "nsh";
            import { component, element, insert, spread } from "nsh:rt";
            const id = signal("a");
            const reads = [];
            const make = (name) => ({
                get children() { reads.push(`${name} children`); return element("view"); },
                get testID() { reads.push(`${name} ${id()}`); return id(); },
            });
            // `<View {...props}>{props.children}</View>`, and `<C {...props} />`
            // where `C` holds `View`.
            const props = make("element");
            const v = element("view");
            spread(v, props);
            insert(v, () => props.children);
            component(View, make("value"));
            // The spreads run again.
            id.set("b");
            report(reads);
            "#,
            ]
            .concat(),
        )
        .unwrap();
        assert_eq!(
            reported(&host),
            [concat!(
                r#"["element a","element children","value a","value children","#,
                r#""element b","value b"]"#
            )]
        );
    }

    /// A function source of `merge` (a spread that changes, `{...props()}`)
    /// is read on every access, its keys too, and what reads the props
    /// follows what it reads; a `merge` or `split` of those props reads
    /// through them.
    #[test]
    fn merge_reads_function_sources_on_every_access() {
        let host = Host::new().unwrap();
        host.eval_source(
            &[
                REPORT,
                r#"
            import { computed, signal, split } from "nsh";
            import { merge } from "nsh:rt";
            const log = [];
            const items = signal(0);
            const extra = signal(false);
            const props = merge(
                { label: "base", n: -1 },
                () => (extra() ? { n: items(), more: 1 } : { n: items() }),
                { get last() { return items() * 10; } },
            );
            const n = computed(() => props.n);
            log.push(n(), props.label, props.last, "more" in props, Object.keys(props).join());
            items.set(2);
            extra.set(true);
            log.push(n(), props.last, "more" in props, Object.keys(props).join());
            const again = merge(props, { x: 1 });
            const [picked, rest] = split(props, ["n"]);
            items.set(3);
            log.push(again.n, again.x, picked.n, rest.more, Object.keys(rest).join());
            // A function giving no object adds nothing.
            log.push(merge(() => null, { a: 1 }).a, "a" in merge(() => 5));
            report(log);
            "#,
            ]
            .concat(),
        )
        .unwrap();
        assert_eq!(
            reported(&host),
            [
                r#"[0,"base",0,false,"label,n,last",2,20,true,"label,n,more,last",3,1,3,1,"label,more,last",1,false]"#
            ]
        );
    }

    /// A host element's spread of a function follows what the function
    /// reads, and unsets the props it no longer gives.
    #[test]
    fn spread_of_a_function_follows_it() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { signal } from "nsh";
            import { element, spread } from "nsh:rt";
            const id = signal("a");
            const shown = signal(true);
            spread(element("view"), () => (shown() ? { testID: id() } : {}));
            id.set("b");
            shown.set(false);
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        let ids: Vec<String> = ops
            .into_iter()
            .filter_map(|o| match o {
                Op::SetProp {
                    prop: nsh_core::Prop::TestId(id),
                    ..
                } => Some(format!("{id:?}")),
                _ => None,
            })
            .collect();
        assert_eq!(ids, [r#"Some("a")"#, r#"Some("b")"#, "None"]);
    }

    /// A prop set after a spread wins over the spread's value of it, also
    /// once the spread ran again for another of its props: in JSX the later
    /// attribute wins whatever order the effects run in.
    #[test]
    fn a_prop_after_a_spread_wins_after_the_spread_ran_alone() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { signal } from "nsh";
            import { bindProp, element, spread } from "nsh:rt";
            const label = signal("");
            const bold = signal(false);
            const props = {
              get testID() { return bold() ? "b" : "a"; },
              get accessibilityLabel() { return label(); },
            };
            const v = element("view");
            spread(v, props, { testID: 1 });
            bindProp(v, "testID", () => `own ${props.testID}`);
            label.set("x");
            bold.set(true);
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        let last = ops.into_iter().rev().find_map(|o| match o {
            Op::SetProp {
                prop: nsh_core::Prop::TestId(id),
                ..
            } => Some(id),
            _ => None,
        });
        assert_eq!(last, Some(Some("own b".into())));
    }

    /// The user makes the text of input 2 `text`, its edit `count`.
    fn edit(host: &Host, text: &str, count: u32) {
        let text = text.into();
        host.dispatch_event(
            2,
            EventKind::ChangeText,
            &EventPayload::Text { text, count },
        );
    }

    /// The `value`s input 2 was given since the last call.
    fn values(host: &Host) -> Vec<String> {
        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        ops.into_iter()
            .filter_map(|op| match op {
                Op::SetProp {
                    id: 2,
                    prop: nsh_core::Prop::Value(text),
                } => Some(text),
                _ => None,
            })
            .collect()
    }

    /// A write that leaves a signal as it was runs no effect, so none sends
    /// the `value` it gives; the input the user typed into is given it all
    /// the same, once, for a write after the edit.
    #[test]
    fn an_edited_input_is_given_its_value_for_a_write_that_changes_nothing() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { signal } from "nsh";
            import { bindProp, element, prop } from "nsh:rt";
            globalThis.code = signal("12");
            const input = element("input");
            bindProp(input, "value", () => code());
            prop(input, "onChange", ({ value }) => { if (value !== "later") code.set("12"); });
            "#,
        )
        .unwrap();
        assert_eq!(values(&host), ["12"]);
        let write = || host.eval_script("write.js", "code.set('12')").unwrap();
        write();
        assert!(!host.has_pending_ops(), "no one typed");
        edit(&host, "12a", 1);
        assert!(host.has_pending_ops());
        assert_eq!(values(&host), ["12"]);
        assert!(!host.has_pending_ops());
        write();
        assert!(values(&host).is_empty(), "it shows the value already");
        // Its handler leaves this edit for later: a write then answers it.
        edit(&host, "later", 2);
        assert!(!host.has_pending_ops());
        write();
        assert_eq!(values(&host), ["12"]);
        // The write for an edit does not answer the one after it.
        edit(&host, "12b", 3);
        edit(&host, "later", 4);
        assert!(values(&host).is_empty());
        write();
        assert_eq!(values(&host), ["12"]);
    }

    /// The `captureKeys` rules sent since the last call, each as whether it
    /// names no keys.
    fn key_captures(host: &Host) -> Vec<bool> {
        let mut ops = Vec::new();
        for op in host.take_ops().ops {
            match op {
                Op::CreateTemplate { id, template } => {
                    assert!(template.for_each_op(id, |op| ops.push(op)));
                }
                op => ops.push(op),
            }
        }
        ops.into_iter()
            .filter_map(|op| match op {
                Op::SetProp {
                    prop: nsh_core::Prop::KeyCapture(rule),
                    ..
                } => Some(rule.is_none()),
                _ => None,
            })
            .collect()
    }

    /// A view starts with no key capture rule, so a `captureKeys` that names
    /// none sends nothing until there is one to take back.
    #[test]
    fn a_view_without_a_key_capture_rule_is_not_sent_one_that_names_no_keys() {
        let host = Host::new().unwrap();
        let rules = || key_captures(&host);
        host.eval_source(
            r#"
            import { signal } from "nsh";
            import { bindProp, clone, element, prop, spread, template } from "nsh:rt";
            for (const none of [undefined, null, false]) {
                prop(element("view"), "captureKeys", none);
                bindProp(element("view"), "captureKeys", () => none);
                spread(element("view"), { captureKeys: none });
                clone(template(["view", { captureKeys: none }]));
            }
            globalThis.keys = signal(false);
            bindProp(element("view"), "captureKeys", () => keys());
            "#,
        )
        .unwrap();
        assert_eq!(rules(), [] as [bool; 0]);
        for (script, sent) in [("keys.set(['down'])", false), ("keys.set(undefined)", true)] {
            host.eval_script("write.js", script).unwrap();
            assert_eq!(rules(), [sent], "{script}");
        }
    }

    /// `"none"` is a rule of its own: it replaces a list set before it, also in
    /// the first run of a spread, which has no previous value.
    #[test]
    fn a_spread_capture_keys_none_replaces_a_static_list() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { clone, element, prop, spread, template } from "nsh:rt";
            const set = element("view");
            prop(set, "captureKeys", ["down"]);
            spread(set, { captureKeys: "none" });
            spread(clone(template(["view", { captureKeys: ["down"] }])), { captureKeys: "none" });
            "#,
        )
        .unwrap();
        assert_eq!(key_captures(&host), [false, true, false, true]);
    }

    /// An input (node 2) that `props`, an expression, are spread on, which
    /// read the signals `code` ("12") and `hint`.
    fn spread_input(props: &str) -> Host {
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"
            import {{ batch, signal, split }} from "nsh";
            import {{ element, merge, spread }} from "nsh:rt";
            globalThis.batch = batch;
            globalThis.code = signal("12");
            globalThis.hint = signal("Code");
            const getters = () => ({{
                get value() {{ return code(); }},
                get placeholder() {{ return hint(); }},
            }});
            const read = () => ({{ value: code(), placeholder: hint() }});
            spread(element("input"), {props});
            "#
        ))
        .unwrap();
        assert_eq!(values(&host), ["12"], "{props}");
        host
    }

    /// However an input's `value` comes among other props (an object's
    /// getter, one a function gives, a `merge` or a `split` that reads
    /// through either), a write of what it reads gives it to the input the
    /// user typed into again, and a write of what another prop reads does
    /// not.
    #[test]
    fn an_edited_input_is_given_the_value_of_its_spread() {
        for props in [
            "getters()",
            "getters",
            "merge(getters, { maxLength: 9 })",
            "split(merge(getters, { maxLength: 9 }), ['maxLength'])[1]",
            "merge(() => ({ get value() { return code(); } }), { get placeholder() { return hint(); } })",
        ] {
            let host = spread_input(props);
            for (count, (script, given)) in [
                ("hint.set('a')", None),
                ("hint.set('a')", None),
                ("code.set('12')", Some("12")),
                ("hint.set('b'); code.set('12')", Some("12")),
                (
                    "batch(() => { hint.set('c'); code.set('12'); })",
                    Some("12"),
                ),
                (
                    "batch(() => { code.set('12'); hint.set('d'); })",
                    Some("12"),
                ),
                // Another text goes to it by itself, once.
                (
                    "batch(() => { code.set('34'); hint.set('e'); })",
                    Some("34"),
                ),
                ("code.set('12')", Some("12")),
            ]
            .into_iter()
            .enumerate()
            {
                edit(&host, "12a", count as u32);
                assert!(values(&host).is_empty(), "nothing was written");
                host.eval_script("write.js", script).unwrap();
                assert_eq!(values(&host), Vec::from_iter(given), "{props}, {script}");
                assert!(!host.has_pending_ops(), "{props}, {script}");
            }
            // A spread that runs again leaves nothing of the runs before.
            host.with_raw(|cx| {
                assert_eq!(super::dom(cx).texts.borrow()[&2].len(), 1, "{props}");
            });
        }
    }

    /// A function that reads all the props it gives when it is called: which
    /// of them a write is for cannot be told, and what the user typed stays
    /// until the text is another one.
    #[test]
    fn a_function_that_reads_its_props_at_once_does_not_give_an_input_its_value_back() {
        for props in [
            "read",
            "merge(read, { maxLength: 9 })",
            "split(merge(read, { maxLength: 9 }), ['maxLength'])[1]",
        ] {
            let host = spread_input(props);
            for (count, (script, given)) in [
                ("hint.set('a')", None),
                ("hint.set('a')", None),
                ("code.set('12')", None),
                ("batch(() => { code.set('12'); hint.set('b'); })", None),
                ("code.set('34')", Some("34")),
            ]
            .into_iter()
            .enumerate()
            {
                edit(&host, "12a", count as u32);
                host.eval_script("write.js", script).unwrap();
                assert_eq!(values(&host), Vec::from_iter(given), "{props}, {script}");
            }
        }
    }

    /// A text field written in Rust.
    #[derive(Default)]
    struct Field;

    #[derive(Clone, PartialEq, nsh_core::prelude::Props)]
    struct FieldProps {
        #[prop(default)]
        value: nsh_core::element::Prop<String>,
        #[prop(default)]
        length: nsh_core::element::Prop<u32>,
        #[prop(default)]
        locked: nsh_core::element::Prop<bool>,
    }

    #[derive(nsh_core::prelude::Event)]
    enum FieldEvent {
        Change,
    }

    impl nsh_core::prelude::Component for Field {
        type Props = FieldProps;
        type Event = FieldEvent;

        fn view(
            props: FieldProps,
            cx: nsh_core::prelude::Scope<FieldEvent>,
        ) -> impl nsh_core::prelude::IntoElement {
            nsh_core::element::input()
                .value(props.value)
                .on_change(move |_: &str| cx.emit(FieldEvent::Change))
        }
    }

    /// The user typed into an input in a component: a text or a number the
    /// app gives the component is given again for a write of what it reads,
    /// that one alone, though it stayed as it was.
    #[test]
    fn a_component_typed_into_is_given_a_text_again_for_a_write_that_changes_nothing() {
        let mut registry = nsh_core::element::Registry::ui_set("test/field");
        registry.register::<Field>();
        let host = Host::with_options(crate::HostOptions {
            ui_sets: vec![registry],
            ..crate::HostOptions::default()
        })
        .unwrap();
        host.eval_source(
            r#"
            import { mount, signal } from "nsh";
            import { Field } from "test/field";
            globalThis.code = signal("12");
            globalThis.length = signal(4);
            globalThis.locked = signal(false);
            mount(() => Field({
                get value() { return code(); },
                get length() { return length(); },
                get locked() { return locked(); },
                onChange() {},
            }));
            "#,
        )
        .unwrap();
        let given = || -> Vec<(NodeId, &'static str)> {
            let mut ops = Vec::new();
            ops.extend(host.take_ops().ops);
            ops.into_iter()
                .filter_map(|op| match op {
                    Op::SetProp {
                        id,
                        prop: nsh_core::Prop::RustProp(name, _),
                    } => Some((id, name)),
                    _ => None,
                })
                .collect()
        };
        let write = |script| host.eval_script("write.js", script).unwrap();
        let first = given();
        let field = first[0].0;
        let named = |names: &[&'static str]| names.iter().map(|n| (field, *n)).collect::<Vec<_>>();
        assert_eq!(first, named(&["value", "length", "locked"]));
        write("code.set('12')");
        assert!(given().is_empty(), "no one typed");

        let typed = || host.deliver(nsh_core::element::JsEvent::Typed { host: field });
        typed();
        assert!(given().is_empty(), "nothing was written since");
        write("code.set('12')");
        assert!(host.has_pending_ops());
        assert_eq!(given(), named(&["value"]));
        write("code.set('12')");
        assert!(given().is_empty(), "it was given again already");

        typed();
        write("locked.set(false)");
        assert!(given().is_empty(), "no input shows a boolean");
        write("length.set(4)");
        assert_eq!(given(), named(&["length"]));
        // A write that changes it gives it once, as before anyone typed.
        write("code.set('3')");
        assert_eq!(given(), named(&["value"]));
        write("code.set('3')");
        assert!(given().is_empty());
    }

    /// A bound prop reads its name once in a run that sets the value (an
    /// unchanged tooltip memo is set again: [`followed`]) and not at all in
    /// one whose value is unchanged.
    #[test]
    fn a_bound_prop_reads_its_name_once_per_run_that_sets_it() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { computed, signal } from "nsh";
            import { bindProp, element } from "nsh:rt";
            let tooltipReads = 0;
            let labelReads = 0;
            const tooltip = { toString() { tooltipReads++; return "tooltip"; } };
            const label = { toString() { labelReads++; return "accessibilityLabel"; } };
            const tip = computed(() => element("view"));
            const id = signal(0);
            bindProp(element("view"), tooltip, () => (id(), tip));
            bindProp(element("view"), label, () => (id(), "same"));
            id.set(1);
            id.set(2);
            if (tooltipReads !== 3 || labelReads !== 1) {
                throw new Error(`names read ${tooltipReads} and ${labelReads} times`);
            }
            "#,
        )
        .unwrap();
        assert_eq!(tooltips(&host).len(), 3);
    }

    /// Platform props clear the keys gone first, then set every key there,
    /// each by its whole name (a NUL in one does not end it), and Windows'
    /// own props go by their `windows.` names.
    #[test]
    fn platform_props_clear_keys_gone_first_and_name_keys_whole() {
        use nsh_core::platform::{Environment, Idiom, Os};

        let ids = |host: &Host| -> Vec<String> {
            let mut ops = Vec::new();
            ops.extend(host.take_ops().ops);
            ops.into_iter()
                .filter_map(|o| match o {
                    Op::SetProp {
                        prop: nsh_core::Prop::TestId(id),
                        ..
                    } => Some(format!("testID {id:?}")),
                    Op::SetProp {
                        prop: nsh_core::Prop::NativeId(id),
                        ..
                    } => Some(format!("nativeID {id:?}")),
                    Op::SetProp {
                        prop: nsh_core::Prop::WindowsBackdrop(b),
                        ..
                    } => Some(format!("backdrop {}", b.is_some())),
                    _ => None,
                })
                .collect()
        };

        let host = Host::new().unwrap();
        host.set_environment(&Environment {
            os: Os::Ios,
            idiom: Idiom::Phone,
            ..Environment::default()
        });
        host.eval_source(
            r#"
            import { signal } from "nsh";
            import { bindProp, element } from "nsh:rt";
            const p = signal({ nativeID: "n", testID: "t", "testID\u0000x": "x" });
            bindProp(element("view"), "ios", () => p());
            p.set({ testID: "u" });
            "#,
        )
        .unwrap();
        assert_eq!(
            ids(&host),
            [
                r#"nativeID Some("n")"#,
                r#"testID Some("t")"#,
                "nativeID None",
                r#"testID Some("u")"#,
            ]
        );

        let host = Host::new().unwrap();
        host.set_environment(&Environment {
            os: Os::Windows,
            idiom: Idiom::Desktop,
            ..Environment::default()
        });
        host.eval_source(
            r#"
            import { signal } from "nsh";
            import { bindProp, element } from "nsh:rt";
            const w = signal({ backdrop: { material: "blur" } });
            bindProp(element("view"), "windows", () => w());
            w.set({});
            "#,
        )
        .unwrap();
        assert_eq!(ids(&host), ["backdrop true", "backdrop false"]);
    }

    /// The ops of `ops` with each `CreateTemplate` expanded into the ops
    /// it stands for, as `ops` formats them, sorted: the per-op path sends
    /// the same ones in another order (inserts as it goes).
    fn expanded(host: &Host) -> Vec<String> {
        let mut out = Vec::new();
        out.extend(host.take_ops().ops);
        expand(out)
    }

    fn expand(out: Vec<Op>) -> Vec<String> {
        let mut flat = Vec::new();
        for op in out {
            match op {
                Op::CreateTemplate { id, template } => {
                    assert!(template.for_each_op(id, |op| flat.push(op)));
                }
                op => flat.push(op),
            }
        }
        let mut lines = format_ops(flat, false);
        lines.sort();
        lines
    }

    /// A packed template's instance is one op whose nodes are the ones
    /// `element`, `prop`, `text` and `append` make, ids included, and
    /// its nodes go with it when JS lets go of it.
    #[test]
    fn template_instances_are_what_their_ops_make() {
        const DESC: &str = r#"["view", { testID: "card", class: "flex-1", style: { padding: 8, flexDirection: "row" } },
            ["text", { numberOfLines: 2 }, "Hi ", "there"], ["view", null]]"#;
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"
            import {{ mount }} from "nsh";
            import {{ template, clone, element, append }} from "nsh:rt";
            const t = template({DESC});
            mount(() => {{
                const a = clone(t), b = clone(t);
                const root = element("view");
                append(root, a);
                append(root, b);
                return root;
            }});
            "#
        ))
        .unwrap();
        let mut sent = Vec::new();
        sent.extend(host.take_ops().ops);
        let templates: Vec<_> = sent
            .iter()
            .filter_map(|op| match op {
                Op::CreateTemplate { id, template } => Some((*id, template.len())),
                _ => None,
            })
            .collect();
        assert_eq!(templates, [(2, 5), (12, 5)], "{sent:?}");
        let by_template = expand(sent);

        let by_ops = Host::new().unwrap();
        by_ops
            .eval_source(
                r#"
            import { mount } from "nsh";
            import { element, prop, text, append } from "nsh:rt";
            const make = () => {
                const v = element("view");
                prop(v, "testID", "card");
                prop(v, "class", "flex-1");
                prop(v, "style", { padding: 8, flexDirection: "row" });
                const t = element("text");
                prop(t, "numberOfLines", 2);
                const a = text("Hi "), b = text("there");
                append(t, a);
                append(t, b);
                const w = element("view");
                append(v, t);
                append(v, w);
                return v;
            };
            mount(() => {
                const a = make(), b = make();
                const root = element("view");
                append(root, a);
                append(root, b);
                return root;
            });
            "#,
            )
            .unwrap();
        assert_eq!(by_template, expanded(&by_ops));

        // Unmounted and collected: every node of both instances goes.
        let gone = Host::new().unwrap();
        gone.eval_source(&format!(
            r#"
            import {{ template, clone }} from "nsh:rt";
            const t = template({DESC});
            clone(t);
            "#
        ))
        .unwrap();
        gone.collect_garbage();
        let mut released: Vec<String> = ops(&gone, true)
            .into_iter()
            .filter(|op| op.starts_with("release"))
            .collect();
        released.sort();
        assert_eq!(
            released,
            [
                "release 10",
                "release 2",
                "release 4",
                "release 6",
                "release 8"
            ]
        );
    }

    /// A template holding what only setting props one by one does (a
    /// handler here) makes its instances node by node, as compiled code
    /// without templates does: the same ops in the same order.
    #[test]
    fn templates_with_handlers_make_their_nodes_one_by_one() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount } from "nsh";
            import { template, clone } from "nsh:rt";
            globalThis.pressed = 0;
            const t = template(["view", { testID: "a", onPress: () => globalThis.pressed++ }, ["text", null, "x"]]);
            mount(() => clone(t));
            "#,
        )
        .unwrap();
        assert_eq!(
            ops(&host, false),
            [
                "create 2 View",
                "SetProp { id: 2, prop: TestId(Some(\"a\")) }",
                "listen 2 Press true",
                "create 4 Text",
                "text 6 \"x\"",
                "insert 6 into 4",
                "insert 4 into 2",
                "insert 2 into 1",
            ]
        );
        host.dispatch_event(2, EventKind::Press, &EventPayload::None);
    }

    #[test]
    fn unchanged_style_object_is_not_sent_again() {
        use nsh_core::platform::{Environment, Idiom, Os};

        let styles = |host: &Host| {
            let mut ops = Vec::new();
            ops.extend(host.take_ops().ops);
            ops.iter()
                .filter(|o| matches!(o, Op::SetStyle { .. }))
                .count()
        };

        // A platform prop skips its unchanged keys, as a spread does: the
        // same style object is not sent again, a new one is.
        let host = Host::new().unwrap();
        host.set_environment(&Environment {
            os: Os::Ios,
            idiom: Idiom::Phone,
            ..Environment::default()
        });
        host.eval_source(
            r#"
            import { signal } from "nsh";
            import { bindProp, element } from "nsh:rt";
            const s = { padding: 4 };
            const p = signal({ style: s, testID: "a" });
            globalThis.p = p;
            globalThis.s = s;
            bindProp(element("view"), "ios", () => p());
            bindProp(element("scroll"), "ios", () => ({ contentStyle: p().style }));
            "#,
        )
        .unwrap();
        assert_eq!(styles(&host), 2);
        host.eval_script("same.js", "p.set({ style: s, testID: 'b' });")
            .unwrap();
        assert_eq!(styles(&host), 0, "the same style object is not sent again");
        host.eval_script("new.js", "p.set({ style: { padding: 8 }, testID: 'b' });")
            .unwrap();
        assert_eq!(styles(&host), 2, "a new style object is sent");
        host.eval_script("gone.js", "p.set({ testID: 'b' });")
            .unwrap();
        assert_eq!(styles(&host), 2, "a removed style is cleared");

        // A base prop of the same name wrote over the platform one: the
        // platform prop sets its unchanged object again, and still wins.
        let host = Host::new().unwrap();
        host.set_environment(&Environment {
            os: Os::Ios,
            idiom: Idiom::Phone,
            ..Environment::default()
        });
        host.eval_source(
            r#"
            import { signal } from "nsh";
            import { bindProp, element } from "nsh:rt";
            const t = signal(0.1);
            globalThis.t = t;
            const ios = { opacity: 0.9 };
            const n = element("view");
            bindProp(n, "style", () => ({ opacity: t() }));
            bindProp(n, "ios", () => ({ style: ios, testID: "x" + t() }));
            "#,
        )
        .unwrap();
        let last = |host: &Host| {
            let mut ops = Vec::new();
            ops.extend(host.take_ops().ops);
            ops.iter().rev().find_map(|o| match o {
                Op::SetStyle { style, .. } => Some(style.view.opacity),
                _ => None,
            })
        };
        assert_eq!(last(&host), Some(0.9));
        host.eval_script("t.js", "t.set(0.2);").unwrap();
        assert_eq!(last(&host), Some(0.9), "the platform style wins again");
        host.eval_script("t2.js", "t.set(0.3);").unwrap();
        assert_eq!(last(&host), Some(0.9), "and again");

        // `prop` knows no previous value: each call is sent, and
        // `undefined` clears.
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { element, prop } from "nsh:rt";
            const n = element("view");
            const s = { padding: 4 };
            prop(n, "style", s);
            prop(n, "style", s);
            prop(n, "style", undefined);
            prop(n, "style", undefined);
            "#,
        )
        .unwrap();
        assert_eq!(styles(&host), 4);
    }

    #[test]
    fn collected_nodes_are_released() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { element, append } from "nsh:rt";
            (() => {
                const v = element("view");
                append(v, element("text"));
            })();
            globalThis.keep = element("view");
            "#,
        )
        .unwrap();
        // Unreferenced at once: released with the first batch.
        let first = ops(&host, true);
        assert_eq!(&first[first.len() - 2..], ["release 2", "release 4"]);
        host.collect_garbage();
        assert!(ops(&host, true).is_empty(), "the kept view stays");
    }

    #[test]
    fn context_menu_capturing_a_parent_collects_after_unmount() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount } from "nsh";
            import { append, element, prop } from "nsh:rt";
            // Make the tree outside the mount owner so only GC can break the cycle.
            (() => {
                const ref = { current: element("view") };
                const child = element("view");
                append(ref.current, child);
                prop(child, "contextMenu", [{ label: "Copy", onSelect: () => ref.current }]);
                globalThis.dispose = mount(() => ref.current);
            })();
            "#,
        )
        .unwrap();
        ops(&host, true);
        host.eval_script("unmount.js", "dispose()").unwrap();
        host.collect_garbage();
        let mut released = ops(&host, true);
        released.retain(|op| op.starts_with("release "));
        released.sort();
        assert_eq!(released, ["release 2", "release 4"]);
    }

    #[test]
    fn context_menu_follows_the_view_owner_not_the_updating_effect() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { effect, mount, signal } from "nsh";
            import { element, prop } from "nsh:rt";
            const tick = signal(0);
            const dispose = mount(() => {
                const view = globalThis.kept = element("view");
                const bind = () => {
                    const onSelect = () => view;
                    prop(view, "contextMenu", [{ label: "Copy", onSelect }]);
                    return new WeakRef(onSelect);
                };
                effect(() => {
                    if (tick()) return;
                    for (const clear of [undefined, []]) {
                        const old = bind();
                        prop(view, "contextMenu", clear);
                        if (old.deref()) throw Error("kept cleared menu");
                    }
                    const old = bind();
                    globalThis.current = bind();
                    if (old.deref()) throw Error("kept replaced menu");
                });
                return view;
            });
            tick.set(1);
            if (!current.deref()) throw Error("lost active menu");
            dispose();
            if (current.deref()) throw Error("kept disposed menu");
            "#,
        )
        .unwrap();
    }

    #[test]
    fn header_items_capturing_their_screen_collect() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { element, prop } from "nsh:rt";
            (() => {
                const page = element("screen");
                const items = [{ label: "Done", onPress: () => page }];
                prop(page, "headerLeftItems", items);
                prop(page, "headerRightItems", items);
            })();
            "#,
        )
        .unwrap();
        ops(&host, true);
        host.collect_garbage();
        assert_eq!(ops(&host, true), ["release 2"]);
    }

    #[test]
    fn bytecode_imports_native_modules() {
        let bytecode = crate::compile_bytecode(
            r#"import { signal } from "nsh"; import { text } from "nsh:rt"; const s = signal(7); text(String(s()));"#,
            false,
        )
        .unwrap();
        let host = Host::new().unwrap();
        host.eval_bytecode(&bytecode).unwrap();
        assert_eq!(reported(&host), ["7"]);
        // Names are checked when the module links.
        let bytecode = crate::compile_bytecode(r#"import { nope } from "nsh";"#, false).unwrap();
        let err = Host::new().unwrap().eval_bytecode(&bytecode).unwrap_err();
        assert!(err.message.contains("nope"), "{err}");
    }

    /// A cyclic parent-child tree (children's handlers capturing parent and
    /// siblings) collects cleanly under QuickJS cycle GC regardless of
    /// finalization order, and a child still referenced outside stays alive
    /// and detached.
    #[test]
    fn cyclic_parent_child_tree_collects_cleanly() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { append, element, prop } from "nsh:rt";
            (() => {
                const parent = element("view");
                const c1 = element("view");
                const c2 = element("view");
                const c3 = element("view");
                append(parent, c1);
                append(parent, c2);
                append(parent, c3);
                // Cycle through handlers back to parent and siblings.
                prop(c1, "onPress", () => [parent, c2, c3]);
                prop(c2, "onPress", () => [parent, c1]);
                prop(parent, "onPress", () => c3);
                // Keep c3 alive externally while parent/c1/c2 are an unreachable cycle.
                globalThis.survivor = c3;
            })();
            globalThis.reattach = () => {
                const fresh = element("view");
                append(fresh, globalThis.survivor);
                globalThis.fresh = fresh;
            };
            "#,
        )
        .unwrap();
        ops(&host, true);
        host.collect_garbage();
        let released = ops(&host, true);
        // parent (2), c1 (4), c2 (6) released; survivor c3 (8) stays alive.
        assert!(released.contains(&"release 2".to_owned()), "{released:?}");
        assert!(released.contains(&"release 4".to_owned()), "{released:?}");
        assert!(released.contains(&"release 6".to_owned()), "{released:?}");
        assert!(!released.contains(&"release 8".to_owned()), "{released:?}");
        // Re-inserting the detached survivor into a fresh parent works cleanly.
        host.eval_script("reattach.js", "reattach()").unwrap();
        let reattached = ops(&host, false);
        assert!(
            reattached.iter().any(|l| l.starts_with("insert 8 into ")),
            "{reattached:?}"
        );
    }

    /// Helper that replays `Op`s into a `(parent -> children, id -> text)` tree.
    fn replay_tree(
        host: &Host,
        children: &mut std::collections::HashMap<NodeId, Vec<NodeId>>,
        texts: &mut std::collections::HashMap<NodeId, String>,
    ) -> Vec<NodeId> {
        let mut out = Vec::new();
        out.extend(host.take_ops().ops);
        let mut placeholders = Vec::new();
        for op in out {
            match op {
                Op::Placeholder { id } => placeholders.push(id),
                Op::CreateText { id, text } | Op::SetText { id, text } => {
                    texts.insert(id, text);
                }
                Op::Insert {
                    parent,
                    child,
                    before,
                } => {
                    for list in children.values_mut() {
                        list.retain(|&c| c != child);
                    }
                    let list = children.entry(parent).or_default();
                    let at = before
                        .and_then(|b| list.iter().position(|&c| c == b))
                        .unwrap_or(list.len());
                    list.insert(at, child);
                }
                Op::Remove { parent, child } => {
                    children.entry(parent).or_default().retain(|&c| c != child);
                }
                _ => {}
            }
        }
        placeholders
    }

    fn row_texts(
        parent: NodeId,
        children: &std::collections::HashMap<NodeId, Vec<NodeId>>,
        texts: &std::collections::HashMap<NodeId, String>,
    ) -> Vec<String> {
        children
            .get(&parent)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|&n| {
                if let Some(t) = texts.get(&n) {
                    t.clone()
                } else if let Some(inner) = children.get(&n).and_then(|c| c.first()) {
                    texts
                        .get(inner)
                        .cloned()
                        .unwrap_or_else(|| format!("node:{n}"))
                } else {
                    format!("ph:{n}")
                }
            })
            .collect()
    }

    /// Lazy rows replace placeholders in place across scroll content containers,
    /// sibling offsets (including dynamically resized siblings), non-node
    /// outputs (null, string, fragment, `<If>`), pending updates before render,
    /// re-entrant list mutation during render, and error boundaries.
    #[test]
    fn lazy_rows_in_place_and_fallback_edge_cases() {
        use std::collections::HashMap;

        // 1. Scroll with contentClass + trailing footer + pending update before render
        //    + reverse/adjacent placeholder delivery.
        let host = Host::new().unwrap();
        host.set_lazy_rows(true);
        host.eval_source(
            r#"
            import { mount, signal } from "nsh";
            import { append, element, insert, prop, text, each } from "nsh:rt";
            const items = signal(Array.from({ length: 38 }, (_, i) => ({ id: `k${i}`, v: i })));
            globalThis.bump = () => items.set(items().map((x, i) => i === 35 ? { id: x.id, v: 999 } : x));
            globalThis.prepend = () => items.set([{ id: "head", v: -1 }, ...items()]);
            mount(() => {
                const s = element("scroll");
                prop(s, "contentClass", "p-4");
                const footer = text("footer");
                append(s, footer);
                insert(s, each(() => items(), (item, index) => {
                    const t = element("text");
                    insert(t, () => `${item().id}:${item().v}@${index()}`);
                    return t;
                }, (x) => x.id), footer);
                return s;
            });
            "#,
        )
        .unwrap();
        let mut children = HashMap::new();
        let mut texts = HashMap::new();
        let ph = replay_tree(&host, &mut children, &mut texts);
        assert_eq!(ph.len(), 6); // indices 32..38
        let scroll = children[&1][0];
        let content = children[&scroll][0];
        assert_eq!(children[&content].len(), 39); // 38 rows + footer

        // Update pending row 35's item before it renders, then prepend a row so
        // every placeholder's index shifts by +1.
        host.eval_script("bump.js", "bump(); prepend();").unwrap();
        let ph2 = replay_tree(&host, &mut children, &mut texts);
        assert!(ph2.is_empty());
        assert_eq!(children[&content].len(), 40);

        // Render placeholders in reverse and adjacent order: original 37, 35, 34.
        host.deliver(nsh_core::element::JsEvent::Rows(vec![ph[5], ph[3], ph[2]]));
        replay_tree(&host, &mut children, &mut texts);
        let rendered = row_texts(content, &children, &texts);
        assert_eq!(rendered[0], "head:-1@0");
        assert_eq!(rendered[35], "k34:34@35");
        assert_eq!(rendered[36], "k35:999@36");
        assert_eq!(rendered[38], "k37:37@38");
        assert_eq!(rendered[39], "footer");

        // 2. Dynamic sibling before `<Each>` shifting offset + non-node lazy outputs
        //    (null, fragment, cond).
        let host = Host::new().unwrap();
        host.set_lazy_rows(true);
        host.eval_source(
            r#"
            import { mount, signal } from "nsh";
            import { cond, element, insert, text, each } from "nsh:rt";
            const headers = signal(["h0"]);
            const items = signal(Array.from({ length: 36 }, (_, i) => i));
            globalThis.growHeader = () => headers.set(["h0", "h1"]);
            mount(() => {
                const v = element("view");
                insert(v, [
                    () => headers().map((h) => text(h)),
                    each(() => items(), (item) => {
                        const n = item();
                        if (n === 32) return null;
                        if (n === 33) return [text("f0"), text("f1")];
                        if (n === 34) return cond(() => true, () => text("cond34"));
                        const t = element("text");
                        insert(t, () => `r${n}`);
                        return t;
                    }),
                ]);
                return v;
            });
            "#,
        )
        .unwrap();
        let mut children = HashMap::new();
        let mut texts = HashMap::new();
        let ph = replay_tree(&host, &mut children, &mut texts);
        assert_eq!(ph.len(), 4); // 32, 33, 34, 35
        let view = children[&1][0];
        // Shift offset by growing the header sibling before rendering placeholders.
        host.eval_script("grow.js", "growHeader()").unwrap();
        replay_tree(&host, &mut children, &mut texts);
        // First render single-node row 35 in place at the shifted offset.
        host.deliver(nsh_core::element::JsEvent::Rows(vec![ph[3]]));
        replay_tree(&host, &mut children, &mut texts);
        let rows = row_texts(view, &children, &texts);
        assert_eq!(&rows[0..2], ["h0", "h1"]);
        assert_eq!(rows.last().map(String::as_str), Some("r35"));
        // Now render null (32), fragment (33), and cond (34) via fallback reconcile.
        host.deliver(nsh_core::element::JsEvent::Rows(vec![ph[0], ph[1], ph[2]]));
        replay_tree(&host, &mut children, &mut texts);
        let rows = row_texts(view, &children, &texts);
        assert_eq!(&rows[0..2], ["h0", "h1"]);
        assert_eq!(&rows[34..], ["f0", "f1", "cond34", "r35"]);

        // 3. Re-entrant list mutation inside lazy render + error boundary routing.
        let host = Host::new().unwrap();
        host.set_lazy_rows(true);
        host.eval_source(
            r#"
            import { mount, signal, ErrorBoundary } from "nsh";
            import { component, element, insert, text, each } from "nsh:rt";
            const items = signal(Array.from({ length: 35 }, (_, i) => i));
            mount(() => {
                const v = element("view");
                insert(v, component(ErrorBoundary, {
                    fallback: (err) => text(`caught:${err.message}`),
                    get children() {
                        const inner = element("view");
                        insert(inner, each(() => items(), (item) => {
                            const n = item();
                            if (n === 32) {
                                // Re-entrantly drop row 32 during its own render.
                                items.set(items().filter((x) => x !== 32));
                            }
                            if (n === 33) {
                                throw new Error("lazy-boom");
                            }
                            const t = element("text");
                            insert(t, () => `ok${n}`);
                            return t;
                        }));
                        return inner;
                    },
                }));
                return v;
            });
            "#,
        )
        .unwrap();
        let mut children = HashMap::new();
        let mut texts = HashMap::new();
        let ph = replay_tree(&host, &mut children, &mut texts);
        assert_eq!(ph.len(), 3); // 32, 33, 34
        // Re-entrant drop of row 32 while rendering it succeeds cleanly.
        host.deliver(nsh_core::element::JsEvent::Rows(vec![ph[0], ph[2]]));
        replay_tree(&host, &mut children, &mut texts);
        let view = children[&1][0];
        let inner = children[&view][0];
        let rows = row_texts(inner, &children, &texts);
        assert!(!rows.contains(&"ok32".to_owned()), "{rows:?}");
        assert_eq!(rows.last().map(String::as_str), Some("ok34"));
        // Row 33 throws -> caught by ErrorBoundary.
        host.deliver(nsh_core::element::JsEvent::Rows(vec![ph[1]]));
        replay_tree(&host, &mut children, &mut texts);
        assert_eq!(row_texts(view, &children, &texts), ["caught:lazy-boom"]);
    }

    /// A row whose `<If>` branch is an expression (the branch gives a
    /// function that makes the nodes) makes them once, whether the row was
    /// made with the list or later in place of its placeholder: rows that
    /// come after leave them (`own_row_output`).
    #[test]
    fn a_rows_branch_expression_is_made_once() {
        use std::collections::HashMap;

        let host = Host::new().unwrap();
        host.set_lazy_rows(true);
        host.eval_source(&format!(
            r#"{REPORT}
            import {{ mount, signal }} from "nsh";
            import {{ cond, element, insert, each }} from "nsh:rt";
            const items = signal(Array.from({{ length: 34 }}, (_, i) => i));
            const made = [];
            globalThis.add = () => items.set([...items(), items().length]);
            globalThis.check = () => report(Array.from(items(), (n) => made[n] ?? 0).join(""));
            mount(() => {{
                const v = element("view");
                insert(v, each(() => items(), (item) => {{
                    const n = item();
                    return cond(() => true, () => () => {{
                        made[n] = (made[n] ?? 0) + 1;
                        return element("view");
                    }});
                }}));
                return v;
            }});
            "#
        ))
        .unwrap();
        let mut children = HashMap::new();
        let mut texts = HashMap::new();
        let ph = replay_tree(&host, &mut children, &mut texts);
        assert_eq!(ph.len(), 2); // rows 32 and 33
        host.deliver(nsh_core::element::JsEvent::Rows(vec![ph[1]]));
        replay_tree(&host, &mut children, &mut texts);
        host.eval_script("add.js", "add(); add();").unwrap();
        replay_tree(&host, &mut children, &mut texts);
        host.eval_script("check.js", "check()").unwrap();
        // Rows 32, 34 and 35 are placeholders still.
        assert_eq!(reported(&host), [format!("\"{}0100\"", "1".repeat(32))]);
    }

    /// The parent of an `<Each>` whose rows render functions reads the memos
    /// the rows own (`own_row_output`) as they are, whether the list is in
    /// a run of children (`item_run`), alone in its parent (`show_each`) or
    /// read straight by the parent's effect (`resolve_each`, rows that came
    /// after mount): the same reactive nodes, none made per row by the
    /// parent.
    #[test]
    fn a_lists_parent_reads_the_memos_its_rows_own_as_they_are() {
        let slots_in_use = |alone: bool, later: bool| {
            let host = Host::new().unwrap();
            host.eval_source(&format!(
                r#"
                import {{ mount, signal }} from "nsh";
                import {{ cond, each, element, insert, text }} from "nsh:rt";
                const rows = Array.from({{ length: 100 }}, (_, i) => i);
                const items = signal({initial});
                const other = signal(false);
                globalThis.change = () => {{
                    items.set(rows);
                    items.set([...items(), items().length]);
                    other.set(!other());
                }};
                mount(() => {{
                    const v = element("view");
                    const list = each(() => items(), () => cond(() => true, () => element("view")));
                    {insert};
                    return v;
                }});
                "#,
                initial = if later { "[]" } else { "rows" },
                insert = if alone {
                    "insert(v, list)"
                } else {
                    r#"insert(v, [list, () => (other() ? text("other") : null)])"#
                },
            ))
            .unwrap();
            host.eval_script("change.js", "change()").unwrap();
            host.collect_garbage();
            // SAFETY: the host's state; no JS runs meanwhile.
            host.with_raw(|cx| unsafe { crate::reactive::graph(cx) }.slots().0)
        };
        let read_by_the_effect = slots_in_use(false, true);
        let in_a_run = slots_in_use(false, false);
        let alone = slots_in_use(true, false);
        assert!(
            in_a_run.abs_diff(read_by_the_effect) < 10,
            "{in_a_run} vs {read_by_the_effect}"
        );
        assert!(
            alone.abs_diff(read_by_the_effect) < 10,
            "{alone} vs {read_by_the_effect}"
        );
    }

    /// Tests `<Each>` prefix/suffix fast paths (same-key update without
    /// structural ops, append, truncate, prepend, middle splice, swap, reverse,
    /// full clear), throwing `key_fn` recovery, and direct `each()()` / shared
    /// handle fallback.
    #[test]
    fn each_fast_paths_key_fn_recovery_and_shared_handle() {
        use std::collections::HashMap;

        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import {{ mount, signal }} from "nsh";
            import {{ element, insert, each }} from "nsh:rt";
            let failAt = -1;
            let renders = 0;
            const items = signal([
                {{ id: "a", v: 1 }},
                {{ id: "b", v: 2 }},
                {{ id: "c", v: 3 }},
                {{ id: "d", v: 4 }},
            ]);
            globalThis.setItems = (next) => items.set(next);
            globalThis.updateOne = (idx, v) =>
                items.set(items().map((x, i) => (i === idx ? {{ ...x, v }} : x)));
            globalThis.setFailAt = (n) => {{ failAt = n; }};
            globalThis.reportRenders = () => report(renders);
            mount(() => {{
                const v = element("view");
                insert(v, each(() => items(), (item, index) => {{
                    renders++;
                    const t = element("text");
                    insert(t, () => `${{item().id}}=${{item().v}}@${{index()}}`);
                    return t;
                }}, (x, i) => {{
                    if (i === failAt) throw new Error("bad-key");
                    return x.id;
                }}));
                return v;
            }});
            "#
        ))
        .unwrap();
        let mut children = HashMap::new();
        let mut texts = HashMap::new();
        replay_tree(&host, &mut children, &mut texts);
        let view = children[&1][0];
        assert_eq!(
            row_texts(view, &children, &texts),
            ["a=1@0", "b=2@1", "c=3@2", "d=4@3"]
        );

        // Same keys in same order, 1 item updated: zero DOM insert/remove ops,
        // zero new row renders, only 1 text update.
        host.eval_script("same.js", "updateOne(1, 20)").unwrap();
        let same_ops = ops(&host, false);
        assert_eq!(same_ops.len(), 1, "{same_ops:?}");
        assert!(same_ops[0].contains("\"b=20@1\""), "{same_ops:?}");
        host.eval_script("renders.js", "reportRenders()").unwrap();
        assert_eq!(reported(&host), ["4"]);

        // Append, prepend, middle insert, middle delete, reverse, clear, repopulate.
        let steps: &[(&str, &[&str])] = &[
            (
                r#"setItems([{ id: "a", v: 1 }, { id: "b", v: 20 }, { id: "c", v: 3 }, { id: "d", v: 4 }, { id: "e", v: 5 }])"#,
                &["a=1@0", "b=20@1", "c=3@2", "d=4@3", "e=5@4"],
            ),
            (
                r#"setItems([{ id: "z", v: 0 }, { id: "a", v: 1 }, { id: "b", v: 20 }, { id: "c", v: 3 }, { id: "d", v: 4 }, { id: "e", v: 5 }])"#,
                &["z=0@0", "a=1@1", "b=20@2", "c=3@3", "d=4@4", "e=5@5"],
            ),
            (
                r#"setItems([{ id: "z", v: 0 }, { id: "a", v: 1 }, { id: "x", v: 9 }, { id: "b", v: 20 }, { id: "c", v: 3 }, { id: "d", v: 4 }, { id: "e", v: 5 }])"#,
                &[
                    "z=0@0", "a=1@1", "x=9@2", "b=20@3", "c=3@4", "d=4@5", "e=5@6",
                ],
            ),
            (
                r#"setItems([{ id: "z", v: 0 }, { id: "a", v: 1 }, { id: "c", v: 3 }, { id: "d", v: 4 }, { id: "e", v: 5 }])"#,
                &["z=0@0", "a=1@1", "c=3@2", "d=4@3", "e=5@4"],
            ),
            (
                r#"setItems([{ id: "e", v: 5 }, { id: "d", v: 4 }, { id: "c", v: 3 }, { id: "a", v: 1 }, { id: "z", v: 0 }])"#,
                &["e=5@0", "d=4@1", "c=3@2", "a=1@3", "z=0@4"],
            ),
            ("setItems([])", &[]),
            (
                r#"setItems([{ id: "p", v: 7 }, { id: "q", v: 8 }, { id: "r", v: 9 }])"#,
                &["p=7@0", "q=8@1", "r=9@2"],
            ),
        ];
        // Re-sync texts map with b=20@1 from the previous step.
        texts.values_mut().for_each(|t| {
            if t == "b=2@1" {
                *t = "b=20@1".to_owned();
            }
        });
        for (code, expected) in steps {
            host.eval_script("step.js", code).unwrap();
            replay_tree(&host, &mut children, &mut texts);
            assert_eq!(row_texts(view, &children, &texts), *expected, "{code}");
        }

        // Throwing key_fn at index 2 (after prefix 0 matches, index 1 differs),
        // then recovering with the surviving prefix length (1 item) so `runs`
        // must still reconcile `shown` down from 3 to 1.
        assert!(
            host.eval_script(
                "throw.js",
                r#"setFailAt(2); setItems([{ id: "p", v: 7 }, { id: "new", v: 1 }, { id: "r", v: 9 }])"#
            )
            .is_err()
        );
        replay_tree(&host, &mut children, &mut texts);
        host.eval_script(
            "recover.js",
            r#"setFailAt(-1); setItems([{ id: "p", v: 7 }])"#,
        )
        .unwrap();
        replay_tree(&host, &mut children, &mut texts);
        assert_eq!(row_texts(view, &children, &texts), ["p=7@0"]);

        // Direct JS call `each()()` returns a JS array of row outputs cleanly.
        let host = Host::new().unwrap();
        host.eval_source(&format!(
            r#"{REPORT}
            import {{ signal }} from "nsh";
            import {{ element, each }} from "nsh:rt";
            const s = signal([1, 2, 3]);
            const rows = each(() => s(), () => element("view"));
            const len1 = rows().length;
            s.set([1, 2, 3, 4, 5]);
            const len2 = rows().length;
            report([len1, len2]);
            "#
        ))
        .unwrap();
        assert_eq!(reported(&host), ["[3,5]"]);

        // Calling `each()()` after mounting downgrades `mount` to `Shared`, so
        // lazy row renders still update both the mounted tree and JS callers.
        let host = Host::new().unwrap();
        host.set_lazy_rows(true);
        host.eval_source(
            r#"
            import { mount, signal } from "nsh";
            import { element, insert, each, ref } from "nsh:rt";
            const items = signal(Array.from({ length: 36 }, (_, i) => `x${i}`));
            let handle;
            mount(() => {
                const v = element("view");
                handle = each(() => items(), (item) => {
                    const t = element("text");
                    insert(t, () => item());
                    return t;
                });
                insert(v, handle);
                return v;
            });
            // Indirect read downgrades the handle to Shared.
            handle();
            // `ref` rejects `<Each>` handles just like read-only memos.
            let refErr = "";
            try {
                ref(handle, element("view"));
            } catch (e) {
                refErr = String(e);
            }
            globalThis.__refErr = refErr;
            "#,
        )
        .unwrap();
        let mut children = HashMap::new();
        let mut texts = HashMap::new();
        let ph = replay_tree(&host, &mut children, &mut texts);
        assert_eq!(ph.len(), 4);
        let view = children[&1][0];
        host.deliver(nsh_core::element::JsEvent::Rows(vec![ph[2]]));
        replay_tree(&host, &mut children, &mut texts);
        assert_eq!(row_texts(view, &children, &texts)[34], "x34");
        host.eval_script(
            "check-ref.js",
            r#"if (!globalThis.__refErr.includes("read-only")) throw new Error(globalThis.__refErr);"#,
        )
        .unwrap();
    }

    /// A finger goes down on view `id`, which takes the touches.
    fn hold(host: &Host, id: NodeId) {
        use nsh_core::{TouchEvent, TouchPhase, TouchPoint};

        host.dispatch_event(
            id,
            EventKind::Touch,
            &EventPayload::Touch(Box::new(TouchEvent {
                phase: TouchPhase::Start,
                timestamp: 0.0,
                modifiers: Default::default(),
                activated: None,
                points: vec![TouchPoint {
                    id: 1,
                    target: id,
                    path: vec![id],
                    page: Default::default(),
                    location: Default::default(),
                    changed: true,
                    pointer_type: nsh_core::PointerType::Touch,
                    pressure: 0.5,
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    coalesced: Vec::new(),
                    eraser: false,
                    barrel: false,
                }],
            })),
        );
    }

    /// The held row of a list leaves it, and the row's `onResponderTerminate`
    /// changes and reads the list, or what holds it, again: the update that
    /// removed the row still shows its own rows, then the handler's. The
    /// cases ending in `control` only change the state.
    #[test]
    fn a_removed_responder_may_read_the_list_again() {
        use std::collections::HashMap;

        // What makes the children, what the handler does, and the texts of
        // the children after it.
        let each = "each(() => list(), (item) => row(item()))";
        let show_each = format!("rows = {each}; insert(root, rows);");
        let show_memo =
            format!("body = computed(() => (open() ? {each} : null)); insert(root, () => body());");
        let show_array = "insert(root, () => list().map(row));";
        let make = "for (let i = 0; i < 100; i++) kept.push(text('made ' + i));";
        let cases: [(&str, &str, String, &[&str]); 9] = [
            ("control", &show_each, "list.set([]);".into(), &[]),
            ("handle", &show_each, "list.set([]); rows();".into(), &[]),
            (
                "handle, other rows",
                &show_each,
                "list.set(['X', 'D', 'Y']); rows();".into(),
                &["X", "D", "Y"],
            ),
            (
                "handle, then new nodes",
                &show_each,
                format!("list.set(['X', 'Y']); rows(); {make}"),
                &["X", "Y"],
            ),
            ("array", show_array, "list.set([]); list();".into(), &[]),
            (
                "array, other rows",
                show_array,
                "list.set(['X', 'D', 'Y']); kept.push(list().map(row));".into(),
                &["X", "D", "Y"],
            ),
            ("memo control", &show_memo, "open.set(false);".into(), &[]),
            (
                "memo",
                &show_memo,
                "open.set(false); if (body()) log.push('still open');".into(),
                &[],
            ),
            (
                "memo, then new nodes",
                &show_memo,
                format!("open.set(false); body(); {make}"),
                &[],
            ),
        ];
        for (name, show, handler, expected) in &cases {
            // A change of every row, and one that keeps a row in the middle.
            for (first, next) in [
                ("'A'", "'C', 'D', 'E', 'F'"),
                ("'A', 'D', 'B'", "'C', 'D', 'E', 'F'"),
            ] {
                let mut host = Host::new().unwrap();
                let errors = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
                let seen = errors.clone();
                host.set_error_handler(Box::new(move |e| {
                    seen.borrow_mut().push(e.message.clone())
                }));
                host.eval_source(&format!(
                    r#"
                    import {{ mount, signal, computed }} from "nsh";
                    import {{ append, each, element, insert, spread, text }} from "nsh:rt";
                    const list = signal([{first}]);
                    const open = signal(true);
                    const log = globalThis.log = [];
                    const kept = globalThis.kept = [];
                    let rows, body;
                    const row = (name) => {{
                        const v = element("text");
                        append(v, text(name));
                        spread(v, {{
                            onStartShouldSetResponder: () => true,
                            onResponderTerminate: () => {{ log.push(name); {handler} }},
                        }});
                        return v;
                    }};
                    globalThis.change = () => list.set([{next}]);
                    mount(() => {{
                        const root = element("view");
                        {show}
                        return root;
                    }});
                    "#
                ))
                .unwrap();
                let (mut children, mut texts) = (HashMap::new(), HashMap::new());
                replay_tree(&host, &mut children, &mut texts);
                let root = children[&1][0];
                hold(&host, children[&root][0]);
                let changed = host.eval_script("change.js", "change()");
                assert!(changed.is_ok(), "{name}: {changed:?}");
                replay_tree(&host, &mut children, &mut texts);
                assert_eq!(row_texts(root, &children, &texts), *expected, "{name}");
                assert!(
                    host.eval_script("log.js", "log.join() === 'A'").unwrap(),
                    "{name}: the handler ran once"
                );
                assert!(errors.borrow().is_empty(), "{name}: {:?}", errors.borrow());
                // Only rows were ever put in the view.
                let unshown = host.with_raw(super::unshown_text_tags);
                assert_eq!(unshown, 0, "{name}");
                // The list goes on as any.
                if !show.starts_with("body") {
                    host.eval_script("change.js", "change()").unwrap();
                    replay_tree(&host, &mut children, &mut texts);
                    assert_eq!(
                        row_texts(root, &children, &texts),
                        ["C", "D", "E", "F"],
                        "{name}"
                    );
                }
            }
        }
    }

    /// What the `onResponderTerminate` of a removed view does comes after the
    /// update that removed it: one that throws does not leave the update half
    /// done, one of an update that fails runs all the same, and the update is
    /// not made again when what the handler read changes.
    #[test]
    fn a_removed_responder_hears_of_it_after_the_update() {
        use std::collections::HashMap;

        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount, signal } from "nsh";
            import { append, element, insert, spread, text } from "nsh:rt";
            const names = signal(["A"]);
            const read = signal(0);
            let made = 0;
            const inside = signal(false);
            const log = globalThis.log = [];
            const row = (name) => {
                made++;
                const v = element("view");
                append(v, text(name));
                spread(v, {
                    onStartShouldSetResponder: () => true,
                    onResponderTerminate: () => {
                        log.push(name + read());
                        throw new Error("terminate threw");
                    },
                });
                return v;
            };
            globalThis.change = (next) => names.set(next);
            globalThis.nest = () => inside.set(true);
            globalThis.rowsMadeByRead = () => {
                const before = made;
                read.set(read() + 1);
                return made - before;
            };
            mount(() => {
                const root = element("view");
                insert(root, () => (inside() ? [row("Z"), root] : names().map(row)));
                return root;
            });
            "#,
        )
        .unwrap();
        let (mut children, mut texts) = (HashMap::new(), HashMap::new());
        replay_tree(&host, &mut children, &mut texts);
        let root = children[&1][0];

        hold(&host, children[&root][0]);
        let error = host
            .eval_script("change.js", "change(['B', 'C', 'D'])")
            .unwrap_err();
        assert!(error.to_string().contains("terminate threw"), "{error}");
        replay_tree(&host, &mut children, &mut texts);
        assert_eq!(row_texts(root, &children, &texts), ["B", "C", "D"]);
        // The update does not follow what the handler read.
        assert!(
            host.eval_script("read.js", "rowsMadeByRead() === 0")
                .unwrap()
        );
        host.eval_script("change.js", "change(['E', 'F'])").unwrap();
        replay_tree(&host, &mut children, &mut texts);
        assert_eq!(row_texts(root, &children, &texts), ["E", "F"]);

        // The update's own error is the one reported.
        hold(&host, children[&root][0]);
        let error = host.eval_script("nest.js", "nest()").unwrap_err();
        assert!(
            error.to_string().contains("inserted into itself"),
            "{error}"
        );
        assert!(
            host.eval_script("log.js", "log.join() === 'A0,E1'")
                .unwrap()
        );
    }

    /// Release microbenchmark for DOM sibling ops, `<Each>` mount/update/clear/
    /// reorder, and lazy row batch rendering (`cargo test --release -p nsh-js
    /// --lib bench_dom_each -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn bench_dom_each() {
        use std::time::Instant;

        // 1. Mount N rows before a trailing sentinel, then update 1 item (same keys),
        //    append 1 row, prepend 1 row, swap 2 middle rows, reverse all N rows,
        //    and clear all N rows.
        for n in [2_000usize, 10_000] {
            let host = Host::new().unwrap();
            let t0 = Instant::now();
            host.eval_source(&format!(
                r#"
                import {{ mount, signal }} from "nsh";
                import {{ append, element, insert, text, each }} from "nsh:rt";
                const items = signal(Array.from({{ length: {n} }}, (_, i) => ({{ id: "k" + i, v: i }})));
                globalThis.updateOne = () => {{
                    const a = items().slice();
                    a[{mid}] = {{ id: a[{mid}].id, v: a[{mid}].v + 1 }};
                    items.set(a);
                }};
                globalThis.appendOne = () => {{
                    const a = items();
                    items.set([...a, {{ id: "extra" + a.length, v: a.length }}]);
                }};
                globalThis.prependOne = () => {{
                    const a = items();
                    items.set([{{ id: "pre" + a.length, v: -a.length }}, ...a]);
                }};
                globalThis.swapMid = () => {{
                    const a = items().slice();
                    const tmp = a[{mid}];
                    a[{mid}] = a[{mid} + 1];
                    a[{mid} + 1] = tmp;
                    items.set(a);
                }};
                globalThis.reverseAll = () => items.set(items().slice().reverse());
                globalThis.clearAll = () => items.set([]);
                mount(() => {{
                    const v = element("view");
                    const after = text("footer");
                    append(v, after);
                    insert(v, each(() => items(), (item) => {{
                        const t = element("text");
                        insert(t, () => String(item().v));
                        return t;
                    }}, (x) => x.id), after);
                    return v;
                }});
                "#,
                mid = n / 2,
            ))
            .unwrap();
            let mount_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let mut drain = Vec::new();
            drain.extend(host.take_ops().ops);

            let t1 = Instant::now();
            for _ in 0..10 {
                host.eval_script("u.js", "updateOne()").unwrap();
                drain.extend(host.take_ops().ops);
            }
            let update_one_ms = t1.elapsed().as_secs_f64() * 1000.0 / 10.0;

            let t2 = Instant::now();
            for _ in 0..10 {
                host.eval_script("a.js", "appendOne()").unwrap();
                drain.extend(host.take_ops().ops);
            }
            let append_one_ms = t2.elapsed().as_secs_f64() * 1000.0 / 10.0;

            let t3 = Instant::now();
            for _ in 0..5 {
                host.eval_script("p.js", "prependOne()").unwrap();
                drain.extend(host.take_ops().ops);
            }
            let prepend_one_ms = t3.elapsed().as_secs_f64() * 1000.0 / 5.0;

            let t4 = Instant::now();
            for _ in 0..10 {
                host.eval_script("s.js", "swapMid()").unwrap();
                drain.extend(host.take_ops().ops);
            }
            let swap_mid_ms = t4.elapsed().as_secs_f64() * 1000.0 / 10.0;

            let t5 = Instant::now();
            host.eval_script("r.js", "reverseAll()").unwrap();
            drain.extend(host.take_ops().ops);
            let reverse_ms = t5.elapsed().as_secs_f64() * 1000.0;

            let t6 = Instant::now();
            host.eval_script("c.js", "clearAll()").unwrap();
            drain.extend(host.take_ops().ops);
            let clear_ms = t6.elapsed().as_secs_f64() * 1000.0;

            println!(
                "eager n={n}: mount={mount_ms:.2}ms update_one={update_one_ms:.3}ms append_one={append_one_ms:.3}ms prepend_one={prepend_one_ms:.3}ms swap_mid={swap_mid_ms:.3}ms reverse={reverse_ms:.2}ms clear={clear_ms:.2}ms"
            );
        }

        // 2. Unkeyed (by item object) n=10_000 incremental update & append (isolates
        //    Rust diff + FFI cost without JS key_fn call overhead).
        {
            let n = 10_000usize;
            let host = Host::new().unwrap();
            host.eval_source(&format!(
                r#"
                import {{ mount, signal }} from "nsh";
                import {{ element, insert, each }} from "nsh:rt";
                const items = signal(Array.from({{ length: {n} }}, (_, i) => ({{ v: i }})));
                globalThis.updateOne = () => {{
                    const a = items().slice();
                    a[{mid}] = {{ v: a[{mid}].v + 1 }};
                    items.set(a);
                }};
                globalThis.appendOne = () => {{
                    const a = items();
                    items.set([...a, {{ v: a.length }}]);
                }};
                mount(() => {{
                    const v = element("view");
                    insert(v, each(() => items(), (item) => {{
                        const t = element("text");
                        insert(t, () => String(item().v));
                        return t;
                    }}));
                    return v;
                }});
                "#,
                mid = n / 2,
            ))
            .unwrap();
            let mut drain = Vec::new();
            drain.extend(host.take_ops().ops);
            let t1 = Instant::now();
            for _ in 0..10 {
                host.eval_script("u.js", "updateOne()").unwrap();
                drain.extend(host.take_ops().ops);
            }
            let update_one_ms = t1.elapsed().as_secs_f64() * 1000.0 / 10.0;
            let t2 = Instant::now();
            for _ in 0..10 {
                host.eval_script("a.js", "appendOne()").unwrap();
                drain.extend(host.take_ops().ops);
            }
            let append_one_ms = t2.elapsed().as_secs_f64() * 1000.0 / 10.0;
            println!(
                "unkeyed n={n}: update_one={update_one_ms:.3}ms append_one={append_one_ms:.3}ms"
            );
        }

        // 3. Lazy `<Each>`: mount N rows (32 eager, N-32 placeholders), deliver
        //    25 batches of 20 placeholders near the middle, then clear all N rows.
        for n in [2_000usize, 10_000, 50_000] {
            let host = Host::new().unwrap();
            host.set_lazy_rows(true);
            let t0 = Instant::now();
            host.eval_source(&format!(
                r#"
                import {{ mount, signal }} from "nsh";
                import {{ append, element, insert, text, each }} from "nsh:rt";
                const items = signal(Array.from({{ length: {n} }}, (_, i) => ({{ id: "k" + i, v: i }})));
                globalThis.clearAll = () => items.set([]);
                mount(() => {{
                    const v = element("view");
                    const after = text("footer");
                    append(v, after);
                    insert(v, each(() => items(), (item) => {{
                        const t = element("text");
                        insert(t, () => String(item().v));
                        return t;
                    }}, (x) => x.id), after);
                    return v;
                }});
                "#
            ))
            .unwrap();
            let mount_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let mut ops_buf = Vec::new();
            ops_buf.extend(host.take_ops().ops);
            let placeholders: Vec<NodeId> = ops_buf
                .iter()
                .filter_map(|op| match *op {
                    Op::Placeholder { id } => Some(id),
                    _ => None,
                })
                .collect();
            assert_eq!(placeholders.len(), n - super::EAGER_ROWS);
            let batches = 25usize;
            let batch_size = 20usize;
            // Pick batches near the middle of the list (worst case for linear Vec).
            let base = placeholders.len() / 2;
            let t1 = Instant::now();
            for b in 0..batches {
                let start = base + b * batch_size;
                let slice = placeholders[start..start + batch_size].to_vec();
                host.deliver(nsh_core::element::JsEvent::Rows(slice));
                ops_buf.extend(host.take_ops().ops);
            }
            let scroll_total_ms = t1.elapsed().as_secs_f64() * 1000.0;
            let per_batch_ms = scroll_total_ms / batches as f64;
            let t2 = Instant::now();
            host.eval_script("c.js", "clearAll()").unwrap();
            ops_buf.extend(host.take_ops().ops);
            let clear_ms = t2.elapsed().as_secs_f64() * 1000.0;
            println!(
                "lazy n={n}: mount={mount_ms:.2}ms scroll_25x20={scroll_total_ms:.2}ms ({per_batch_ms:.3}ms/batch) clear={clear_ms:.2}ms"
            );
        }
    }

    #[test]
    fn plain_style_does_not_retain_js_objects() {
        let host = Host::new().unwrap();
        host.eval_source(
            r##"
            import { element, prop } from "nsh:rt";
            const n = element("view");
            prop(n, "style", {
                padding: 8,
                backgroundColor: "#112233",
                transform: [{ translateX: 4 }],
                translate: [2, 3],
            });
            prop(n, "style", [{ padding: 4 }, { margin: 8 }]);
            globalThis.node = n;
            "##,
        )
        .unwrap();
        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        let id = ops
            .iter()
            .find_map(|o| match *o {
                Op::Create { id, .. } => Some(id),
                _ => None,
            })
            .unwrap();
        let (len, cap) = host.with_raw(|raw| {
            let p = super::dom(raw).by_id(id);
            assert!(!p.is_null());
            // SAFETY: live node data inspected in test.
            unsafe { ((*p).retained.len(), (*p).retained.capacity()) }
        });
        assert_eq!(len, 0, "plain styles must not retain JS objects");
        assert_eq!(cap, 0, "plain styles must not allocate NodeData::retained");

        // Repeated plain style updates must be freed immediately by QuickJS
        // reference counting without needing cycle GC.
        host.eval_source(
            r#"
            import { prop } from "nsh:rt";
            globalThis.churnStyles = (n) => {
                for (let i = 0; i < n; i++) {
                    prop(globalThis.node, "style", { padding: i % 16, opacity: 0.9 });
                }
            };
            churnStyles(1);
            "#,
        )
        .unwrap();
        ops.extend(host.take_ops().ops);
        let before = host.object_count();
        host.eval_script("churn.js", "churnStyles(1000);").unwrap();
        ops.extend(host.take_ops().ops);
        let after = host.object_count();
        assert!(
            after <= before + 10,
            "plain styles leaked JS objects without GC: {before} -> {after}"
        );
    }

    #[test]
    fn animated_style_retains_handles_until_replaced_or_unmounted() {
        use nsh_core::animation::AnimationOp;

        let host = Host::new().unwrap();
        host.eval_source(
            r##"
            import { AnimatedValue, signal } from "nsh";
            import { bindProp, element, prop } from "nsh:rt";
            const n = element("view");
            globalThis.node = n;
            prop(n, "style", [
                { opacity: new AnimatedValue(0.5), color: new AnimatedValue(0).interpolate({
                    inputRange: [0, 1],
                    outputRange: ["#111111", "#222222"],
                }) },
                {
                    opacity: new AnimatedValue(1),
                    backgroundColor: new AnimatedValue(0).interpolate({
                        inputRange: [0, 1],
                        outputRange: ["#000000", "#ffffff"],
                    }),
                    borderColor: new AnimatedValue(0).interpolate({
                        inputRange: [0, 1],
                        outputRange: ["#333333", "#444444"],
                    }),
                    transform: [{ translateX: new AnimatedValue(0) }],
                    translate: [new AnimatedValue(0), 10],
                    scale: new AnimatedValue(1),
                },
            ]);
            const showExtra = signal(true);
            globalThis.showExtra = showExtra;
            const b = element("view");
            globalThis.boundNode = b;
            bindProp(b, "style", () => {
                if (showExtra() === "plain") {
                    return { padding: 12 };
                }
                return { opacity: new AnimatedValue(0.8) };
            });
            "##,
        )
        .unwrap();
        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        let ids: Vec<_> = ops
            .iter()
            .filter_map(|o| match *o {
                Op::Create { id, .. } => Some(id),
                _ => None,
            })
            .collect();
        let id = ids[0];
        let bound_id = ids[1];
        let releases = |ops: &[Op]| {
            ops.iter()
                .filter(|o| matches!(o, Op::Animation(AnimationOp::Release { .. })))
                .count()
        };
        let initial_releases = releases(&ops);
        // Force GC: the overwritten `opacity` AnimatedValue is released
        // (either immediately by refcounting or during GC), while all 7 bound
        // animated handles on `n` and 1 on `b` stay alive.
        host.collect_garbage();
        ops.clear();
        ops.extend(host.take_ops().ops);
        assert_eq!(
            initial_releases + releases(&ops),
            1,
            "only the overwritten animated value should be released: {ops:?}"
        );
        let retained_len = host.with_raw(|raw| {
            let p = super::dom(raw).by_id(id);
            // SAFETY: live node data inspected in test.
            unsafe { (*p).retained.len() }
        });
        assert_eq!(
            retained_len, 7,
            "all 7 bound animated handles must be retained"
        );

        // Replacing the bound style with a plain style releases its animated handle.
        host.eval_script("plain.js", r#"showExtra.set("plain");"#)
            .unwrap();
        ops.clear();
        ops.extend(host.take_ops().ops);
        let plain_releases = releases(&ops);
        host.collect_garbage();
        ops.clear();
        ops.extend(host.take_ops().ops);
        assert!(
            plain_releases + releases(&ops) >= 1,
            "switching to plain style must release the bound animated handle: {ops:?}"
        );
        let retained_after = host.with_raw(|raw| {
            let p = super::dom(raw).by_id(bound_id);
            // SAFETY: live node data inspected in test.
            unsafe { (*p).retained.len() }
        });
        assert_eq!(
            retained_after, 0,
            "plain style must clear previous style retentions"
        );

        // Unmounting a node with an animated style releases its animated handle.
        host.eval_source(
            r#"
            import { AnimatedValue } from "nsh";
            import { element, prop } from "nsh:rt";
            {
                const temp = element("view");
                prop(temp, "style", { opacity: new AnimatedValue(0.5) });
            }
            "#,
        )
        .unwrap();
        ops.clear();
        ops.extend(host.take_ops().ops);
        let unmount_releases = releases(&ops);
        host.collect_garbage();
        ops.clear();
        ops.extend(host.take_ops().ops);
        assert!(
            unmount_releases + releases(&ops) >= 1,
            "collecting a node must release its retained animated style handles: {ops:?}"
        );
    }

    /// Micro-benchmark for plain style retention, unhandled event dispatch, and
    /// touch event cycles (`cargo test --release -p nsh-js --lib
    /// bench_style_retention_and_events -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn bench_style_retention_and_events() {
        use std::time::Instant;

        use nsh_core::{
            MouseEvent, PointerType, TouchEvent, TouchPhase, TouchPoint,
            geometry::{point, px},
        };

        // 1. Mount 5,000 styled views and inspect QuickJS heap_usage().
        {
            let host = Host::new().unwrap();
            let t0 = Instant::now();
            host.eval_source(
                r##"
                import { mount } from "nsh";
                import { append, element, prop } from "nsh:rt";
                mount(() => {
                    const root = element("view");
                    for (let i = 0; i < 5000; i++) {
                        const v = element("view");
                        prop(v, "style", {
                            padding: 8,
                            margin: 4,
                            backgroundColor: "#112233",
                            borderRadius: 6,
                            opacity: 0.9,
                        });
                        append(root, v);
                    }
                    return root;
                });
                "##,
            )
            .unwrap();
            let mount_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let mut ops = Vec::new();
            ops.extend(host.take_ops().ops);
            let (bytes_before_gc, objs_before_gc) = host.heap_usage();
            host.collect_garbage();
            let (bytes_after_gc, objs_after_gc) = host.heap_usage();
            println!(
                "5000 styled views: mount={mount_ms:.2}ms heap_before_gc=({bytes_before_gc}B, {objs_before_gc} objs) heap_after_gc=({bytes_after_gc}B, {objs_after_gc} objs)"
            );
        }

        // 2. Dispatch 10,000 unhandled MouseMove events.
        {
            let host = Host::new().unwrap();
            host.eval_source(
                r#"
                import { element } from "nsh:rt";
                globalThis.v = element("view");
                "#,
            )
            .unwrap();
            let mut ops = Vec::new();
            ops.extend(host.take_ops().ops);
            let id = ops
                .iter()
                .find_map(|o| match *o {
                    Op::Create { id, .. } => Some(id),
                    _ => None,
                })
                .unwrap();
            let payload = EventPayload::Mouse(MouseEvent::new(
                point(px(12.0), px(34.0)),
                point(px(112.0), px(134.0)),
                Default::default(),
                None,
            ));
            let (bytes_before, objs_before) = host.heap_usage();
            let t0 = Instant::now();
            for _ in 0..10_000 {
                host.dispatch_event(id, EventKind::MouseMove, &payload);
            }
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let (bytes_after, objs_after) = host.heap_usage();
            println!(
                "10000 unhandled mousemove: {elapsed_ms:.2}ms ({:.2}us/ev) objs={objs_before}->{objs_after} bytes={bytes_before}->{bytes_after}",
                elapsed_ms * 1000.0 / 10_000.0,
            );
        }

        // 3. Dispatch 10,000 touch move events (no GC between dispatches).
        {
            let host = Host::new().unwrap();
            host.eval_source(
                r#"
                import { element, spread } from "nsh:rt";
                const v = element("view");
                globalThis.moves = 0;
                spread(v, {
                    onTouchMove: (e) => {
                        if (e.nativeEvent !== e) throw new Error("nativeEvent mismatch");
                        globalThis.moves += 1;
                    },
                });
                globalThis.v = v;
                "#,
            )
            .unwrap();
            let mut ops = Vec::new();
            ops.extend(host.take_ops().ops);
            let id = ops
                .iter()
                .find_map(|o| match *o {
                    Op::Create { id, .. } => Some(id),
                    _ => None,
                })
                .unwrap();
            let touch_payload = |phase: TouchPhase, x: f32, t: f64| {
                EventPayload::Touch(Box::new(TouchEvent {
                    phase,
                    timestamp: t,
                    modifiers: Default::default(),
                    activated: None,
                    points: vec![TouchPoint {
                        id: 1,
                        target: id,
                        path: vec![id],
                        page: point(px(x), px(20.0)),
                        location: point(px(x), px(20.0)),
                        changed: true,
                        pointer_type: PointerType::Touch,
                        pressure: 0.5,
                        tilt_x: 0.0,
                        tilt_y: 0.0,
                        coalesced: Vec::new(),
                        eraser: false,
                        barrel: false,
                    }],
                }))
            };
            host.dispatch_event(
                id,
                EventKind::Touch,
                &touch_payload(TouchPhase::Start, 0.0, 0.0),
            );
            host.dispatch_event(
                id,
                EventKind::Touch,
                &touch_payload(TouchPhase::Move, 1.0, 1.0),
            );
            let (bytes_before, objs_before) = host.heap_usage();
            let t0 = Instant::now();
            for i in 0..10_000 {
                let p = touch_payload(TouchPhase::Move, i as f32, i as f64);
                host.dispatch_event(id, EventKind::Touch, &p);
            }
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let (bytes_after, objs_after) = host.heap_usage();
            host.dispatch_event(
                id,
                EventKind::Touch,
                &touch_payload(TouchPhase::End, 0.0, 10_001.0),
            );
            println!(
                "10000 touch moves (no GC): {elapsed_ms:.2}ms ({:.2}us/ev) objs={objs_before}->{objs_after} bytes={bytes_before}->{bytes_after}",
                elapsed_ms * 1000.0 / 10_000.0,
            );
        }
    }

    /// Micro-benchmark for the prop name paths: static props, bound props, a
    /// spread whose values mostly stay the same, a component's spread with
    /// a key left out, and platform props (`cargo test --release -p nsh-js
    /// --lib bench_prop_names -- --ignored --nocapture`). It uses only `nsh`
    /// and `nsh:rt`, so the same function runs on a base without borrowed
    /// names for a before/after comparison.
    #[test]
    #[ignore]
    fn bench_prop_names() {
        use std::time::Instant;

        use nsh_core::platform::{Environment, Idiom, Os};

        const PRELUDE: &str = r#"
            import { signal, Video } from "nsh";
            import { bindProp, component, element, prop, spread } from "nsh:rt";
            const n = signal(0);
            const press = () => {};
            const runs = () => { for (let i = 1; i <= 5000; i++) n.set(i); };
        "#;
        let cases: [(&str, &str); 5] = [
            (
                "prop: 3 static props x 5,000 views",
                r#"
                globalThis.run = () => {
                    for (let i = 0; i < 5000; i++) {
                        const v = element("view");
                        prop(v, "testID", "a");
                        prop(v, "nativeID", "b");
                        prop(v, "onPress", press);
                    }
                };
                "#,
            ),
            (
                "bindProp: 4 changed + 4 unchanged handlers x 5,000 runs",
                r#"
                const v = element("view");
                bindProp(v, "testID", () => `t${n()}`);
                bindProp(v, "nativeID", () => `n${n()}`);
                bindProp(v, "accessibilityLabel", () => `l${n()}`);
                bindProp(v, "accessibilityHint", () => `h${n()}`);
                bindProp(v, "onPress", () => (n(), press));
                bindProp(v, "onLongPress", () => (n(), press));
                bindProp(v, "onPressIn", () => (n(), press));
                bindProp(v, "onPressOut", () => (n(), press));
                globalThis.run = runs;
                "#,
            ),
            (
                "spread: 1 changed of 10 keys x 5,000 runs",
                r#"
                spread(element("view"), {
                    get testID() { return `t${n()}`; },
                    nativeID: "n",
                    accessibilityLabel: "l",
                    accessibilityHint: "h",
                    onPress: press,
                    onLongPress: press,
                    onPressIn: press,
                    onPressOut: press,
                    onFocus: press,
                    onBlur: press,
                });
                globalThis.run = runs;
                "#,
            ),
            (
                "component spread (children left out): 1 changed of 8 keys x 5,000 runs",
                r#"
                component(Video, {
                    get children() { return null; },
                    get testID() { return `t${n()}`; },
                    nativeID: "n",
                    accessibilityLabel: "l",
                    accessibilityHint: "h",
                    onPress: press,
                    onLongPress: press,
                    onPressIn: press,
                });
                globalThis.run = runs;
                "#,
            ),
            (
                "ios={{4 keys}} x 5,000 runs",
                r#"
                bindProp(element("view"), "ios", () => ({
                    testID: `t${n()}`,
                    nativeID: "n",
                    accessibilityLabel: "l",
                    accessibilityHint: "h",
                }));
                globalThis.run = runs;
                "#,
            ),
        ];
        for (label, setup) in cases {
            let host = Host::new().unwrap();
            host.set_environment(&Environment {
                os: Os::Ios,
                idiom: Idiom::Phone,
                ..Environment::default()
            });
            host.eval_source(&[PRELUDE, setup].concat()).unwrap();
            let mut ops = Vec::new();
            ops.extend(host.take_ops().ops);
            let t0 = Instant::now();
            host.eval_source("globalThis.run();").unwrap();
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            ops.clear();
            ops.extend(host.take_ops().ops);
            println!("{label}: {ms:.2}ms ({} ops)", ops.len());
        }
    }

    #[test]
    fn meta_url_in_vm_round_trips_through_new_url_and_file_url_to_path() {
        let host = Host::new().unwrap();
        let (input, expected_file, expected_sibling) = if cfg!(windows) {
            (
                "D:/my app/tests/foo.test.ts",
                r"D:\my app\tests\foo.test.ts",
                r"D:\my app\tests\sibling.ts",
            )
        } else {
            (
                "/tmp/my app/tests/foo.test.ts",
                "/tmp/my app/tests/foo.test.ts",
                "/tmp/my app/tests/sibling.ts",
            )
        };
        let source = format!(
            r#"
            import {{ metaUrl }} from "nsh:rt";
            import {{ fileURLToPath }} from "url";
            const url = metaUrl({input});
            if (!url.startsWith("file:///")) {{
                throw new Error("expected file URL, got: " + url);
            }}
            const resolved = fileURLToPath(url);
            if (resolved !== {expected_file}) {{
                throw new Error("expected " + {expected_file} + ", got: " + resolved);
            }}
            const sibling = new URL("./sibling.ts", url);
            const siblingPath = fileURLToPath(sibling);
            if (siblingPath !== {expected_sibling}) {{
                throw new Error("expected " + {expected_sibling} + ", got: " + siblingPath);
            }}
            "#,
            input = serde_json::to_string(input).unwrap(),
            expected_file = serde_json::to_string(expected_file).unwrap(),
            expected_sibling = serde_json::to_string(expected_sibling).unwrap(),
        );
        host.eval_source(&source).unwrap();
    }

    #[test]
    fn render_slot_recycles_plain_nodes_resets_omitted_props_and_frees_styles() {
        use nsh_core::{AccessibilityProp, Prop};

        use super::{JsContext, JsValue, Tag, qjs};

        let global_holder = |cx: *mut JsContext| -> JsValue {
            // SAFETY: reads `globalThis.holder` on a live context and frees the global handle.
            unsafe {
                let global = qjs::JS_GetGlobalObject(cx);
                let holder = qjs::JS_GetPropertyStr(cx, global, c"holder".as_ptr());
                qjs::JS_FreeValue(cx, global);
                holder
            }
        };

        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount } from "nsh";
            import { append, clone, element, prop, ref as applyRef, template } from "nsh:rt";

            const badge = template(["view", { class: "badge" }, ["text", null, "VIP"]]);
            const holder = element("view");
            prop(holder, "componentRender", "renderCell\u001fcell:0");
            mount(() => holder);
            globalThis.holder = holder;
            globalThis.weakStyle = null;
            globalThis.capturedRef = null;

            globalThis.mountFirst = () => {
                const box = element("view");
                prop(box, "class", "same");
                prop(box, "testID", "only-a");
                prop(box, "accessible", true);
                prop(box, "accessibilityElementsHidden", true);
                const styleObj = { padding: 4 };
                globalThis.weakStyle = new WeakRef(styleObj);
                prop(box, "style", styleObj);
                const label = element("text");
                append(label, "Row 0");
                append(box, label);
                append(box, clone(badge));
                append(holder, box);
            };

            globalThis.renderNext = (labelText) => {
                const box = element("view");
                prop(box, "class", "same");
                prop(box, "accessible", true);
                const label = element("text");
                append(label, labelText);
                append(box, label);
                append(box, clone(badge));
                append(holder, box);
            };

            globalThis.renderNonRecyclable = () => {
                const box = element("view");
                applyRef((n) => { globalThis.capturedRef = n; }, box);
                const input = element("input");
                prop(input, "value", "typed");
                append(box, input);
                append(holder, box);
            };

            globalThis.renderThrow = () => {
                const box = element("view");
                append(holder, box);
                throw new Error("boom");
            };
            "#,
        )
        .unwrap();
        let _ = host.take_ops();

        // 1. Initial render inside a render slot records tracked props without
        //    retaining plain style objects.
        host.with_raw(super::begin_arming);
        host.eval_script("init.js", "mountFirst()").unwrap();
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert_eq!(super::end_arming(cx, h), super::SLOT_STATE_RECYCLING);
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        let _ = host.take_ops();

        host.collect_garbage();
        assert!(
            host.eval_script("gc.js", "globalThis.weakStyle.deref() === undefined")
                .unwrap(),
            "tracked render-slot props must not retain plain JS style objects"
        );

        // 2. Re-rendering the same shape reuses elements, text, and static
        //    templates with 0 creates/inserts/removes/releases, skips unchanged
        //    scalars, and resets omitted props without disturbing kept props.
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert!(super::begin_recycle(cx, h).is_ok());
            // SAFETY: owned property read from `global_holder`.
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        host.eval_script("r1.js", "renderNext('Row 1')").unwrap();
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert!(super::end_recycle(cx, h).is_ok());
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        host.collect_garbage();
        let pass1 = host.take_ops();
        assert!(
            !pass1.ops.iter().any(|op| matches!(
                op,
                Op::Create { .. }
                    | Op::CreateText { .. }
                    | Op::CreateTemplate { .. }
                    | Op::Insert { .. }
                    | Op::Remove { .. }
                    | Op::Release { .. }
            )),
            "unexpected tree churn ops: {:?}",
            pass1.ops
        );
        assert!(
            !pass1.ops.iter().any(|op| matches!(
                op,
                Op::SetProp {
                    prop: Prop::Class(_),
                    ..
                }
            )),
            "unchanged class scalar should skip Op::SetProp: {:?}",
            pass1.ops
        );
        assert!(
            pass1.ops.iter().any(|op| matches!(
                op,
                Op::SetProp {
                    prop: Prop::TestId(None),
                    ..
                }
            )),
            "omitted testID should reset: {:?}",
            pass1.ops
        );
        assert!(
            pass1.ops.iter().any(|op| matches!(op, Op::SetStyle { .. })),
            "omitted style should reset: {:?}",
            pass1.ops
        );
        assert!(
            pass1.ops.iter().any(|op| matches!(
                op,
                Op::SetProp {
                    prop: Prop::Accessibility(AccessibilityProp::Hidden(false)),
                    ..
                }
            )),
            "omitted accessibilityElementsHidden should reset to false: {:?}",
            pass1.ops
        );
        assert!(
            !pass1.ops.iter().any(|op| matches!(
                op,
                Op::SetProp {
                    prop: Prop::Accessibility(AccessibilityProp::Accessible(_)),
                    ..
                }
            )),
            "unchanged accessible=true should skip Op::SetProp: {:?}",
            pass1.ops
        );
        assert!(
            pass1
                .ops
                .iter()
                .any(|op| matches!(op, Op::SetText { text, .. } if text == "Row 1")),
            "text should update to Row 1: {:?}",
            pass1.ops
        );

        // 3. Re-rendering with unchanged text and scalar props emits 0 ops.
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert!(super::begin_recycle(cx, h).is_ok());
            // SAFETY: owned property read from `global_holder`.
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        host.eval_script("r2.js", "renderNext('Row 1')").unwrap();
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert!(super::end_recycle(cx, h).is_ok());
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        host.collect_garbage();
        let pass2 = host.take_ops();
        assert!(pass2.ops.is_empty(), "expected 0 ops, got {:?}", pass2.ops);

        // 4. `ref`-captured nodes and stateful `<Input>` elements disarm the
        //    slot and are never recycled across slot renders.
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert!(super::begin_recycle(cx, h).is_ok());
            // SAFETY: owned property read from `global_holder`.
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        host.eval_script("r3.js", "renderNonRecyclable()").unwrap();
        host.with_raw(|cx| {
            let h = global_holder(cx);
            let (next_state, res) = super::end_recycle_slot(cx, h);
            assert!(res.is_ok());
            assert_eq!(next_state, super::SLOT_STATE_DISABLED);
            assert!(super::dom(cx).recycle_meta.borrow().is_empty());
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        let pass3 = host.take_ops();
        let first_input = pass3
            .ops
            .iter()
            .find_map(|op| match op {
                Op::Create {
                    id,
                    tag: Tag::Input,
                } => Some(*id),
                _ => None,
            })
            .expect("created first input");

        host.with_raw(|cx| {
            let h = global_holder(cx);
            let mut term = None;
            let (pass, next_state) = super::prepare_slot_update(cx, h, super::SLOT_STATE_DISABLED);
            assert_eq!(pass as u8, super::SlotPass::Untracked as u8);
            assert_eq!(next_state, super::SLOT_STATE_DISABLED);
            let old = super::detach_children_deferred(cx, h, &mut term)
                .ok()
                .unwrap();
            assert!(super::finish_detached_children(cx, old, term, Ok(())).is_ok());
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        host.eval_script(
            "r4.js",
            "globalThis.capturedRef = null; renderNonRecyclable()",
        )
        .unwrap();
        host.collect_garbage();
        let pass4 = host.take_ops();
        let second_input = pass4
            .ops
            .iter()
            .find_map(|op| match op {
                Op::Create {
                    id,
                    tag: Tag::Input,
                } => Some(*id),
                _ => None,
            })
            .expect("created fresh second input");
        assert_ne!(
            first_input, second_input,
            "stateful <Input> must not recycle"
        );
        assert!(
            pass4
                .ops
                .iter()
                .any(|op| matches!(op, Op::Release { id } if *id == first_input)),
            "previous <Input> should release: {:?}",
            pass4.ops
        );

        // 5. A throw mid-render aborts recycling cleanly and leaves the holder
        //    ready for subsequent renders.
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert!(super::clear_children(cx, h).is_ok());
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        host.with_raw(super::begin_arming);
        host.eval_script("rearm.js", "renderNext('Armed')").unwrap();
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert_eq!(super::end_arming(cx, h), super::SLOT_STATE_RECYCLING);
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        let _ = host.take_ops();

        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert!(super::begin_recycle(cx, h).is_ok());
            // SAFETY: owned property read from `global_holder`.
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        assert!(host.eval_script("throw.js", "renderThrow()").is_err());
        host.with_raw(|cx| assert!(super::abort_recycle(cx).is_ok()));
        let aborted = host.take_ops();
        assert!(
            aborted.ops.iter().any(|op| matches!(op, Op::Remove { .. })),
            "abort_recycle must remove old children: {:?}",
            aborted.ops
        );

        host.with_raw(super::begin_arming);
        host.eval_script("recover.js", "renderNext('Recovered')")
            .unwrap();
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert_eq!(super::end_arming(cx, h), super::SLOT_STATE_RECYCLING);
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        let recovered = host.take_ops();
        assert!(
            recovered
                .ops
                .iter()
                .any(|op| matches!(op, Op::CreateText { text, .. } if text == "Recovered")),
            "holder should mount cleanly after abort: {:?}",
            recovered.ops
        );
    }

    /// Adopting a recycled cell into either a static-fallback spread or a
    /// layered spread preserves props just set (never resets `class` to `""`),
    /// keeps the render slot in `SLOT_STATE_RECYCLING` across repeated renders,
    /// clears `Dom::layers` when layered nodes are harvested, and re-keys
    /// `Dom::layers` if an adopted layered node is later disqualified.
    #[test]
    fn render_slot_recycles_layered_and_static_fallback_spread_cells() {
        use nsh_core::{AccessibilityProp, Prop};

        use super::{JsContext, JsValue, qjs};

        let global_holder = |cx: *mut JsContext| -> JsValue {
            // SAFETY: reads `globalThis.holder` on a live context.
            unsafe {
                let global = qjs::JS_GetGlobalObject(cx);
                let holder = qjs::JS_GetPropertyStr(cx, global, c"holder".as_ptr());
                qjs::JS_FreeValue(cx, global);
                holder
            }
        };

        let host = Host::new().unwrap();
        let mut slot_root: Option<u32> = None;
        let run_in_slot = |host: &Host, slot_root: &mut Option<u32>, code: &str| {
            let src = format!("{code}\0");
            host.with_raw(|cx| {
                let (root, val) = crate::reactive::with_root(cx, || unsafe {
                    qjs::JS_Eval(
                        cx,
                        src.as_ptr().cast(),
                        code.len() as _,
                        c"slot.js".as_ptr(),
                        qjs::JS_EVAL_TYPE_GLOBAL as _,
                    )
                });
                let is_exc = unsafe { qjs::JS_IsException(val) };
                unsafe { qjs::JS_FreeValue(cx, val) };
                *slot_root = Some(root);
                assert!(!is_exc, "slot render threw: {code}");
            });
        };
        let dispose_slot = |host: &Host, slot_root: &mut Option<u32>| {
            if let Some(root) = slot_root.take() {
                host.with_raw(|cx| crate::reactive::dispose_owner(cx, root));
            }
        };
        host.eval_source(
            r#"
            import { mount, signal } from "nsh";
            import { append, bindProp, element, prop, spread } from "nsh:rt";

            const holder = element("view");
            prop(holder, "componentRender", "renderCell\u001fcell:layered");
            mount(() => holder);
            globalThis.holder = holder;

            const P = { accessibilityLabel: "b" };
            const fbPlain = { class: "p-2" };
            const fbCell = { class: "p-1" };
            const dynCls = signal("p-2");

            globalThis.renderPlain = () => {
                const box = element("view");
                prop(box, "class", "p-1");
                prop(box, "testID", "plain");
                append(holder, box);
            };

            globalThis.renderFallbackCell = (labelText) => {
                const box = element("view");
                prop(box, "class", "p-1");
                spread(box, P, undefined, fbCell);
                const t = element("text");
                append(t, labelText);
                append(box, t);
                append(holder, box);
            };

            globalThis.renderFallbackOverPlain = () => {
                const box = element("view");
                prop(box, "class", "p-2");
                spread(box, P, undefined, fbPlain);
                append(holder, box);
            };

            globalThis.renderLayeredOverPlain = () => {
                const box = element("view");
                bindProp(box, "class", () => dynCls(), 0);
                spread(box, P, undefined, -1);
                append(holder, box);
            };

            globalThis.renderLayeredWithText = (labelText) => {
                const box = element("view");
                bindProp(box, "class", () => dynCls(), 0);
                spread(box, P, undefined, -1);
                const t = element("text");
                append(t, labelText);
                append(box, t);
                append(holder, box);
            };

            globalThis.renderLayeredThenDisqualify = () => {
                const box = element("view");
                bindProp(box, "class", () => dynCls(), 0);
                prop(box, "onPress", () => {});
                spread(box, () => P, undefined, -1);
                append(holder, box);
            };
            "#,
        )
        .unwrap();
        let _ = host.take_ops();

        // 1. Arm with a plain cell (`<View class="p-1" testID="plain" />`),
        //    then recycle into a layered cell (`<View class={dynCls()} {...P} />`)
        //    and a static-fallback cell (`<View class="p-2" {...P} />`).
        //    Adopted node must emit `Class("p-2")`, `Label("b")`, `TestId(None)`,
        //    and MUST NOT emit `Class("")`.
        host.with_raw(super::begin_arming);
        run_in_slot(&host, &mut slot_root, "renderPlain()");
        host.with_raw(|cx| {
            let h = global_holder(cx);
            let st = super::end_arming(cx, h);
            unsafe { qjs::JS_FreeValue(cx, h) };
            assert_eq!(st, super::SLOT_STATE_RECYCLING);
        });
        let _ = host.take_ops();

        for pass in ["layered1.js", "fallback1.js"] {
            let call = if pass == "layered1.js" {
                "renderLayeredOverPlain()"
            } else {
                "renderFallbackOverPlain()"
            };
            // Re-seed plain cell first so every pass adopts a plain cell.
            dispose_slot(&host, &mut slot_root);
            host.with_raw(|cx| {
                let h = global_holder(cx);
                let ok = super::begin_recycle(cx, h).is_ok();
                unsafe { qjs::JS_FreeValue(cx, h) };
                assert!(ok);
            });
            run_in_slot(&host, &mut slot_root, "renderPlain()");
            host.with_raw(|cx| {
                let h = global_holder(cx);
                let (state, res) = super::end_recycle_slot(cx, h);
                unsafe { qjs::JS_FreeValue(cx, h) };
                assert!(res.is_ok());
                assert_eq!(state, super::SLOT_STATE_RECYCLING);
            });
            let _ = host.take_ops();

            dispose_slot(&host, &mut slot_root);
            host.with_raw(|cx| {
                let h = global_holder(cx);
                let ok = super::begin_recycle(cx, h).is_ok();
                unsafe { qjs::JS_FreeValue(cx, h) };
                assert!(ok);
            });
            run_in_slot(&host, &mut slot_root, call);
            host.with_raw(|cx| {
                let h = global_holder(cx);
                let (state, res) = super::end_recycle_slot(cx, h);
                unsafe { qjs::JS_FreeValue(cx, h) };
                assert!(res.is_ok());
                assert_eq!(
                    state,
                    super::SLOT_STATE_RECYCLING,
                    "{pass} must stay recyclable"
                );
            });
            host.collect_garbage();
            let batch = host.take_ops();
            assert!(
                batch.ops.iter().any(|op| matches!(
                    op,
                    Op::SetProp {
                        prop: Prop::Class(c),
                        ..
                    } if c.as_ref() == "p-2"
                )),
                "{pass}: expected Class(\"p-2\"), got {:?}",
                batch.ops
            );
            assert!(
                !batch.ops.iter().any(|op| matches!(
                    op,
                    Op::SetProp {
                        prop: Prop::Class(c),
                        ..
                    } if c.is_empty()
                )),
                "{pass}: adopted cell must not reset class to empty: {:?}",
                batch.ops
            );
            assert!(
                batch.ops.iter().any(|op| matches!(
                    op,
                    Op::SetProp {
                        prop: Prop::Accessibility(AccessibilityProp::Label(Some(l))),
                        ..
                    } if l.as_ref() == "b"
                )),
                "{pass}: expected Label(\"b\"), got {:?}",
                batch.ops
            );
            assert!(
                batch.ops.iter().any(|op| matches!(
                    op,
                    Op::SetProp {
                        prop: Prop::TestId(None),
                        ..
                    }
                )),
                "{pass}: expected omitted testID reset, got {:?}",
                batch.ops
            );
        }

        // 2. Repeated renders of `<View class="p-1" {...P}><Text>{n}</Text></View>`
        //    (both static-fallback and layered forms) keep reusing the slot with
        //    zero create/remove/release churn and only `SetText` ops.
        for (name, fn_name) in [
            ("fallback", "renderFallbackCell"),
            ("layered", "renderLayeredWithText"),
        ] {
            dispose_slot(&host, &mut slot_root);
            host.with_raw(|cx| {
                let h = global_holder(cx);
                let ok = super::clear_children(cx, h).is_ok();
                unsafe { qjs::JS_FreeValue(cx, h) };
                assert!(ok);
            });
            host.collect_garbage();
            host.with_raw(super::begin_arming);
            run_in_slot(&host, &mut slot_root, &format!("{fn_name}('Item 0')"));
            host.with_raw(|cx| {
                let h = global_holder(cx);
                let st = super::end_arming(cx, h);
                unsafe { qjs::JS_FreeValue(cx, h) };
                assert_eq!(
                    st,
                    super::SLOT_STATE_RECYCLING,
                    "{name}: initial arm must enter recycling"
                );
            });
            let _ = host.take_ops();

            for i in 1..=20 {
                dispose_slot(&host, &mut slot_root);
                host.with_raw(|cx| {
                    let h = global_holder(cx);
                    let ok = super::begin_recycle(cx, h).is_ok();
                    unsafe { qjs::JS_FreeValue(cx, h) };
                    assert!(ok);
                });
                run_in_slot(&host, &mut slot_root, &format!("{fn_name}('Item {i}')"));
                host.with_raw(|cx| {
                    let h = global_holder(cx);
                    let (state, res) = super::end_recycle_slot(cx, h);
                    unsafe { qjs::JS_FreeValue(cx, h) };
                    assert!(res.is_ok());
                    assert_eq!(
                        state,
                        super::SLOT_STATE_RECYCLING,
                        "{name} pass {i} must stay in recycling"
                    );
                });
                host.collect_garbage();
                let step = host.take_ops();
                assert!(
                    !step.ops.iter().any(|op| matches!(
                        op,
                        Op::Create { .. }
                            | Op::CreateText { .. }
                            | Op::Insert { .. }
                            | Op::Remove { .. }
                            | Op::Release { .. }
                    )),
                    "{name} pass {i}: unexpected tree churn {:?}",
                    step.ops
                );
                assert!(
                    step.ops.iter().any(
                        |op| matches!(op, Op::SetText { text, .. } if text == &format!("Item {i}"))
                    ),
                    "{name} pass {i}: expected SetText('Item {i}'), got {:?}",
                    step.ops
                );
            }
        }

        // 3. Disqualifying an adopted layered node (e.g. `onPress` after a
        //    layered prop) re-keys `Dom::layers` to the fresh `NodeId` and
        //    leaves no stale entry for the old id.
        dispose_slot(&host, &mut slot_root);
        host.with_raw(|cx| {
            let h = global_holder(cx);
            let ok = super::begin_recycle(cx, h).is_ok();
            unsafe { qjs::JS_FreeValue(cx, h) };
            assert!(ok);
        });
        run_in_slot(&host, &mut slot_root, "renderLayeredThenDisqualify()");
        host.with_raw(|cx| {
            let h = global_holder(cx);
            let (state, res) = super::end_recycle_slot(cx, h);
            let layers_len = super::dom(cx).layers.borrow().len();
            unsafe { qjs::JS_FreeValue(cx, h) };
            assert!(res.is_ok());
            assert_eq!(state, super::SLOT_STATE_DISABLED);
            assert_eq!(layers_len, 1);
        });
        dispose_slot(&host, &mut slot_root);
        host.with_raw(|cx| {
            let h = global_holder(cx);
            let ok = super::clear_children(cx, h).is_ok();
            unsafe { qjs::JS_FreeValue(cx, h) };
            assert!(ok);
        });
        host.collect_garbage();
        host.with_raw(|cx| {
            assert!(
                super::dom(cx).layers.borrow().is_empty(),
                "clearing disqualified layered node must free its re-keyed Dom::layers entry"
            );
        });
    }

    #[test]
    fn render_slot_forbids_stateful_events_transitions_images_and_externally_held_nodes() {
        use nsh_core::Prop;

        use super::{JsContext, JsValue, NodeData, Tag, qjs};

        // Ensure `recycle_flags: u8` stays packed inside `NodeData` padding
        // relative to the baseline layout before recycling flags were added.
        #[allow(dead_code)]
        struct BaselineNodeData {
            id: super::NodeId,
            text: bool,
            tag: Option<Tag>,
            popped: JsValue,
            parent_ptr: *mut NodeData,
            first_child: *mut NodeData,
            last_child: *mut NodeData,
            prev_sibling: *mut NodeData,
            next_sibling: *mut NodeData,
            handlers: Vec<(EventKind, JsValue)>,
            touch: Vec<(u8, JsValue)>,
            pan_gated: bool,
            context_menu: bool,
            platform_keys: Vec<(Box<str>, bool)>,
            retained: Vec<(std::borrow::Cow<'static, str>, JsValue)>,
            functions: u32,
            content: super::NodeId,
            placeholder_row: u32,
            places: bool,
            object: JsValue,
            owner: (u32, u32),
        }
        assert_eq!(
            std::mem::size_of::<NodeData>(),
            std::mem::size_of::<BaselineNodeData>()
        );

        let global_holder = |cx: *mut JsContext| -> JsValue {
            // SAFETY: reads `globalThis.holder` on a live context.
            unsafe {
                let global = qjs::JS_GetGlobalObject(cx);
                let holder = qjs::JS_GetPropertyStr(cx, global, c"holder".as_ptr());
                qjs::JS_FreeValue(cx, global);
                holder
            }
        };

        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount } from "nsh";
            import { append, element, prop } from "nsh:rt";

            const holder = element("view");
            prop(holder, "componentRender", "renderCell\u001fcell:0");
            mount(() => holder);
            globalThis.holder = holder;
            globalThis.cached = null;

            globalThis.renderPress = () => {
                const v = element("view");
                prop(v, "onPress", () => {});
                append(holder, v);
            };
            globalThis.renderFocusable = () => {
                const v = element("view");
                prop(v, "focusable", true);
                append(holder, v);
            };
            globalThis.renderLayout = () => {
                const v = element("view");
                prop(v, "onLayout", () => {});
                append(holder, v);
            };
            globalThis.renderImage = () => {
                const img = element("image");
                prop(img, "src", "https://example.invalid/a.png");
                append(holder, img);
            };
            globalThis.renderTransitionClass = () => {
                const v = element("view");
                prop(v, "class", "transition-colors duration-1000 bg-red-500");
                append(holder, v);
            };
            globalThis.renderTransitionStyle = () => {
                const v = element("view");
                prop(v, "style", { transitionProperty: "opacity" });
                append(holder, v);
            };
            globalThis.renderImportantA11y = () => {
                const v = element("view");
                prop(v, "accessible", true);
                prop(v, "importantForAccessibility", "no-hide-descendants");
                append(holder, v);
            };
            globalThis.renderPlain = (cls) => {
                const v = element("view");
                prop(v, "class", cls);
                append(holder, v);
            };
            globalThis.renderGainTransition = () => {
                const v = element("view");
                prop(v, "class", "p-1");
                prop(v, "style", { transitionProperty: "background-color" });
                append(holder, v);
            };
            globalThis.renderCached = () => {
                if (!globalThis.cached) {
                    const box = element("view");
                    const label = element("text");
                    append(label, "KeepMe");
                    append(box, label);
                    globalThis.cached = box;
                }
                append(holder, globalThis.cached);
            };
            "#,
        )
        .unwrap();
        let _ = host.take_ops();

        // Each forbidden case must disarm immediately (zero `recycle_meta` kept),
        // create a fresh NodeId on update, and release the old one.
        for (name, call, tag) in [
            ("onPress", "renderPress()", Tag::View),
            ("focusable", "renderFocusable()", Tag::View),
            ("onLayout", "renderLayout()", Tag::View),
            ("image", "renderImage()", Tag::Image),
            ("transition-class", "renderTransitionClass()", Tag::View),
            ("transition-style", "renderTransitionStyle()", Tag::View),
            ("important-a11y", "renderImportantA11y()", Tag::View),
        ] {
            host.with_raw(super::begin_arming);
            host.eval_script("init.js", call).unwrap();
            host.with_raw(|cx| {
                let h = global_holder(cx);
                assert_eq!(
                    super::end_arming(cx, h),
                    super::SLOT_STATE_DISABLED,
                    "{name}: arming must immediately disarm non-plain subtree"
                );
                assert!(
                    super::dom(cx).recycle_meta.borrow().is_empty(),
                    "{name}: disarmed slot must keep zero recycle_meta"
                );
                unsafe { qjs::JS_FreeValue(cx, h) };
            });
            let first = host.take_ops();
            let first_id = first
                .ops
                .iter()
                .find_map(|op| match op {
                    Op::Create { id, tag: t } if *t == tag => Some(*id),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{name}: missing first Create"));

            host.with_raw(|cx| {
                let h = global_holder(cx);
                assert!(super::begin_recycle(cx, h).is_ok());
                unsafe { qjs::JS_FreeValue(cx, h) };
            });
            host.eval_script("next.js", call).unwrap();
            host.with_raw(|cx| {
                let h = global_holder(cx);
                let (next_state, res) = super::end_recycle_slot(cx, h);
                assert!(res.is_ok());
                assert_eq!(next_state, super::SLOT_STATE_DISABLED);
                unsafe { qjs::JS_FreeValue(cx, h) };
            });
            host.collect_garbage();
            let second = host.take_ops();
            let second_id = second
                .ops
                .iter()
                .find_map(|op| match op {
                    Op::Create { id, tag: t } if *t == tag => Some(*id),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{name}: recycled instead of creating fresh node"));
            assert_ne!(first_id, second_id, "{name}: must not reuse NodeId");
            assert!(
                second
                    .ops
                    .iter()
                    .any(|op| matches!(op, Op::Release { id } if *id == first_id)),
                "{name}: must release previous NodeId: {:?}",
                second.ops
            );

            // Clear holder between cases.
            host.with_raw(|cx| {
                let h = global_holder(cx);
                assert!(super::clear_children(cx, h).is_ok());
                unsafe { qjs::JS_FreeValue(cx, h) };
            });
            host.collect_garbage();
            let _ = host.take_ops();
        }

        // Externally cached element survives `begin_recycle` -> `end_recycle`
        // untouched with its children intact, and zero harvest disarms tracking.
        host.with_raw(super::begin_arming);
        host.eval_script("cache0.js", "renderCached()").unwrap();
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert_eq!(super::end_arming(cx, h), super::SLOT_STATE_RECYCLING);
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        let cache0 = host.take_ops();
        let cached_id = cache0
            .ops
            .iter()
            .find_map(|op| match op {
                Op::Create { id, tag: Tag::View } => Some(*id),
                _ => None,
            })
            .expect("created cached view");
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert!(super::begin_recycle(cx, h).is_ok());
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        host.eval_script("cache1.js", "renderCached()").unwrap();
        host.with_raw(|cx| {
            let h = global_holder(cx);
            let (next_state, res) = super::end_recycle_slot(cx, h);
            assert!(res.is_ok());
            assert_eq!(
                next_state,
                super::SLOT_STATE_DISABLED,
                "zero-harvest cached element must disarm further tracking"
            );
            assert!(super::dom(cx).recycle_meta.borrow().is_empty());
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        host.collect_garbage();
        let cache1 = host.take_ops();
        assert!(
            !cache1
                .ops
                .iter()
                .any(|op| matches!(op, Op::Release { id } if *id == cached_id)),
            "externally held node must not be released: {:?}",
            cache1.ops
        );
        assert!(
            !cache1
                .ops
                .iter()
                .any(|op| matches!(op, Op::Remove { parent, .. } if *parent == cached_id)),
            "externally held node must keep its children: {:?}",
            cache1.ops
        );

        // `disqualify_node`: adopt a plain view with `class="p-1"`, skip `class`
        // on re-render, then add `style={{ transitionProperty: ... }}` — must
        // swap to a fresh NodeId, replay skipped `class="p-1"` on it, release
        // the old NodeId, and disarm the slot.
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert!(super::clear_children(cx, h).is_ok());
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        host.collect_garbage();
        let _ = host.take_ops();

        host.with_raw(super::begin_arming);
        host.eval_script("dq0.js", "renderPlain('p-1')").unwrap();
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert_eq!(super::end_arming(cx, h), super::SLOT_STATE_RECYCLING);
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        let dq0 = host.take_ops();
        let old_id = dq0
            .ops
            .iter()
            .find_map(|op| match op {
                Op::Create { id, tag: Tag::View } => Some(*id),
                _ => None,
            })
            .expect("created plain view");

        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert!(super::begin_recycle(cx, h).is_ok());
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        host.eval_script("dq1.js", "renderGainTransition()")
            .unwrap();
        host.with_raw(|cx| {
            let h = global_holder(cx);
            let (next_state, res) = super::end_recycle_slot(cx, h);
            assert!(res.is_ok());
            assert_eq!(next_state, super::SLOT_STATE_DISABLED);
            assert!(super::dom(cx).recycle_meta.borrow().is_empty());
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        host.collect_garbage();
        let dq1 = host.take_ops();
        let new_id = dq1
            .ops
            .iter()
            .find_map(|op| match op {
                Op::Create { id, tag: Tag::View } => Some(*id),
                _ => None,
            })
            .expect("disqualify_node must create fresh NodeId");
        assert_ne!(old_id, new_id);
        assert!(
            dq1.ops.iter().any(|op| matches!(
                op,
                Op::SetProp {
                    id,
                    prop: Prop::Class(c),
                } if *id == new_id && &**c == "p-1"
            )),
            "disqualify_node must replay skipped class prop onto new_id={new_id}: {:?}",
            dq1.ops
        );
        assert!(
            dq1.ops
                .iter()
                .any(|op| matches!(op, Op::Release { id } if *id == old_id)),
            "disqualify_node must release old_id={old_id}: {:?}",
            dq1.ops
        );

        // `has_layout_animation` bypasses harvesting and clears children.
        host.with_raw(|cx| {
            super::dom(cx).shared.has_layout_animation.set(true);
            let h = global_holder(cx);
            assert!(super::begin_recycle(cx, h).is_ok());
            assert_eq!(super::dom(cx).slot_mode.get(), super::SLOT_OFF);
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        host.eval_script("la.js", "renderPlain('p-2')").unwrap();
        host.with_raw(|cx| {
            let h = global_holder(cx);
            assert!(super::end_recycle(cx, h).is_ok());
            unsafe { qjs::JS_FreeValue(cx, h) };
        });
        let la_ops = host.take_ops();
        assert!(
            la_ops
                .ops
                .iter()
                .any(|op| matches!(op, Op::Create { tag: Tag::View, .. })),
            "has_layout_animation must skip recycling pool: {:?}",
            la_ops.ops
        );
    }

    #[test]
    fn begin_recycle_terminates_active_responder_at_top_and_nested() {
        use nsh_core::{
            EventPayload, PointerType, TouchEvent, TouchPhase, TouchPoint,
            geometry::{point, px},
        };

        use super::{JsContext, JsValue, qjs};

        let global_holder = |cx: *mut JsContext| -> JsValue {
            // SAFETY: reads `globalThis.holder` on a live context.
            unsafe {
                let global = qjs::JS_GetGlobalObject(cx);
                let holder = qjs::JS_GetPropertyStr(cx, global, c"holder".as_ptr());
                qjs::JS_FreeValue(cx, global);
                holder
            }
        };

        for nested in [false, true] {
            let host = Host::new().unwrap();
            host.eval_source(&format!(
                r#"
                import {{ mount }} from "nsh";
                import {{ append, element, prop, spread }} from "nsh:rt";
                const holder = element("view");
                prop(holder, "componentRender", "renderCell\u001fcell:0");
                mount(() => holder);
                globalThis.holder = holder;
                globalThis.log = [];
                globalThis.mountResp = (label) => {{
                    const resp = element("view");
                    resp.label = label;
                    spread(resp, {{
                        onStartShouldSetResponder: () => true,
                        onResponderGrant: () => globalThis.log.push("grant:" + label),
                        onResponderRelease: () => globalThis.log.push("release:" + label),
                        onResponderTerminate: () => {{
                            globalThis.log.push("terminate:" + label + ":mounted=" + globalThis.currentMounted);
                        }},
                    }});
                    globalThis.currentMounted = label;
                    if ({nested}) {{
                        const wrap = element("view");
                        append(wrap, resp);
                        append(holder, wrap);
                    }} else {{
                        append(holder, resp);
                    }}
                }};
                "#
            ))
            .unwrap();
            let _ = host.take_ops();

            // Render #1 mounts the responder.
            host.eval_script("r0.js", "mountResp('a')").unwrap();
            let ops0 = host.take_ops();
            let resp_id = ops0
                .ops
                .iter()
                .find_map(|op| match op {
                    Op::Listen {
                        id,
                        event: EventKind::Touch,
                        enabled: true,
                    } => Some(*id),
                    _ => None,
                })
                .expect("responder listens to touch");

            // Finger goes down and becomes responder.
            let touch_down = EventPayload::Touch(Box::new(TouchEvent {
                phase: TouchPhase::Start,
                timestamp: 10.0,
                modifiers: Default::default(),
                activated: None,
                points: vec![TouchPoint {
                    id: 1,
                    target: resp_id,
                    path: vec![resp_id],
                    location: point(px(5.0), px(5.0)),
                    page: point(px(5.0), px(5.0)),
                    changed: true,
                    pointer_type: PointerType::Touch,
                    pressure: 0.5,
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    coalesced: Vec::new(),
                    eraser: false,
                    barrel: false,
                }],
            }));
            host.dispatch_event(resp_id, EventKind::Touch, &touch_down);
            assert!(
                host.eval_script("g.js", "globalThis.log.join('|') === 'grant:a'")
                    .unwrap(),
                "nested={nested}: expected grant:a"
            );

            // Re-render while finger is down via `prepare_slot_update` +
            // `finish_detached_children`: `onResponderTerminate` runs AFTER
            // the replacement `b` is mounted (`#8754`).
            let (old_children, terminated) = host.with_raw(|cx| {
                let h = global_holder(cx);
                let mut term = None;
                let (pass, _next_state) =
                    super::prepare_slot_update(cx, h, super::SLOT_STATE_UNTESTED);
                assert_eq!(pass as u8, super::SlotPass::Untracked as u8);
                assert_eq!(super::dom(cx).slot_mode.get(), super::SLOT_OFF);
                // The caller takes the old content out before it inserts.
                let old = super::detach_children_deferred(cx, h, &mut term)
                    .ok()
                    .unwrap();
                unsafe { qjs::JS_FreeValue(cx, h) };
                (old, term)
            });
            assert!(
                host.eval_script("mid.js", "globalThis.log.join('|') === 'grant:a'")
                    .unwrap(),
                "nested={nested}: onResponderTerminate must not fire before new content mounts"
            );
            host.eval_script("r1.js", "mountResp('b')").unwrap();
            host.with_raw(|cx| {
                assert!(
                    super::finish_detached_children(cx, old_children, terminated, Ok(())).is_ok()
                )
            });
            assert!(
                host.eval_script(
                    "t.js",
                    "globalThis.log.join('|') === 'grant:a|terminate:a:mounted=b'"
                )
                .unwrap(),
                "nested={nested}: expected terminate:a after b mounted"
            );
        }
    }

    #[test]
    fn slot_state_machine_disarms_hover_ref_mixed_and_oversized_while_recycling_41_plain_nodes() {
        use super::{JsContext, JsValue, SlotPass, qjs};

        let global_holder = |cx: *mut JsContext| -> JsValue {
            // SAFETY: reads `globalThis.holder` on a live context.
            unsafe {
                let global = qjs::JS_GetGlobalObject(cx);
                let holder = qjs::JS_GetPropertyStr(cx, global, c"holder".as_ptr());
                qjs::JS_FreeValue(cx, global);
                holder
            }
        };

        let run_slot_render = |host: &Host, state: i32, js_call: &str| -> (SlotPass, i32) {
            let (pass, mut next_state, old_children, terminated) = host.with_raw(|cx| {
                let h = global_holder(cx);
                let mut term = None;
                let (pass, next_state) = super::prepare_slot_update(cx, h, state);
                let mut old = Vec::new();
                if pass != SlotPass::Recycling {
                    old = super::detach_children_deferred(cx, h, &mut term)
                        .ok()
                        .unwrap();
                }
                unsafe { qjs::JS_FreeValue(cx, h) };
                (pass, next_state, old, term)
            });
            host.eval_script("slot.js", js_call).unwrap();
            host.with_raw(|cx| {
                let h = global_holder(cx);
                match pass {
                    SlotPass::Arming => {
                        next_state = super::end_arming(cx, h);
                        assert!(
                            super::finish_detached_children(cx, old_children, terminated, Ok(()))
                                .is_ok()
                        );
                    }
                    SlotPass::Recycling => {
                        let (s, res) = super::end_recycle_slot(cx, h);
                        assert!(res.is_ok());
                        next_state = s;
                    }
                    SlotPass::Untracked => {
                        assert!(
                            super::finish_detached_children(cx, old_children, terminated, Ok(()))
                                .is_ok()
                        );
                    }
                }
                unsafe { qjs::JS_FreeValue(cx, h) };
            });
            (pass, next_state)
        };

        // 1. Pre-check rejects `<View onPress>`, `let el; <View ref={el}>`,
        //    component host (`component`), mixed plain+pressable, and > 64-node
        //    plain subtrees BEFORE Render #2 even starts arming (`0` meta capacity,
        //    and mixed cells allocate exact 1x NodeIds with zero ID theft).
        for (name, call, expected_creates) in [
            ("onPress", "renderPress()", 1usize),
            ("unassigned-let-ref", "renderLetRef()", 1),
            ("component-host", "renderComponentHost()", 1),
            ("mixed-plain-and-press", "renderMixed()", 2),
            ("oversized-65-plain", "renderManyPlain(65)", 65),
        ] {
            let host = Host::new().unwrap();
            host.eval_source(
                r#"
                import { mount } from "nsh";
                import { append, element, prop, ref as applyRef } from "nsh:rt";
                const holder = element("view");
                prop(holder, "componentRender", "renderCell\u001fcell:0");
                mount(() => holder);
                globalThis.holder = holder;
                let refSlot;
                globalThis.renderPress = () => {
                    const v = element("view");
                    prop(v, "onPress", () => {});
                    append(holder, v);
                };
                globalThis.renderLetRef = () => {
                    refSlot = undefined;
                    const v = element("view");
                    applyRef(refSlot, v) || (refSlot = v);
                    append(holder, v);
                };
                globalThis.renderComponentHost = () => {
                    const v = element("view");
                    prop(v, "component", "nsh_base::button::Button");
                    append(holder, v);
                };
                globalThis.renderMixed = () => {
                    const press = element("view");
                    prop(press, "onPress", () => {});
                    const plain = element("view");
                    prop(plain, "class", "px-1");
                    append(holder, press);
                    append(holder, plain);
                };
                globalThis.renderManyPlain = (n) => {
                    const root = element("view");
                    for (let i = 1; i < n; i++) {
                        append(root, element("view"));
                    }
                    append(holder, root);
                };
                "#,
            )
            .unwrap();
            let _ = host.take_ops();

            // Render #1 (untracked).
            host.eval_script("r1.js", call).unwrap();
            let _ = host.take_ops();

            // Render #2 must reject before arming.
            let (pass2, state2) = run_slot_render(&host, super::SLOT_STATE_UNTESTED, call);
            let _ = host.take_ops();
            assert_eq!(
                pass2 as u8,
                SlotPass::Untracked as u8,
                "{name}: Render #2 must stay Untracked"
            );
            assert_eq!(state2, super::SLOT_STATE_DISABLED, "{name}: must disarm");
            host.with_raw(|cx| {
                assert_eq!(
                    super::dom(cx).recycle_meta.borrow().capacity(),
                    0,
                    "{name}: recycle_meta must stay unallocated"
                );
            });

            // Render #3+ stays Untracked and creates exact `expected_creates` nodes (no ID theft).
            let (pass3, state3) = run_slot_render(&host, state2, call);
            assert_eq!(pass3 as u8, SlotPass::Untracked as u8);
            assert_eq!(state3, super::SLOT_STATE_DISABLED);
            let ops3 = host.take_ops();
            let creates = ops3
                .ops
                .iter()
                .filter(|op| matches!(op, Op::Create { .. }))
                .count();
            assert_eq!(
                creates, expected_creates,
                "{name}: unexpected Create count (ID theft?)"
            );
        }

        // 2. Dynamic `hover:` and `transition-colors` abort on the root node
        //    during Render #2 arming, keep `recycle_meta` at 0 capacity, and
        //    run Render #3+ completely untracked.
        for (name, cls) in [
            ("hover", "hover:bg-zinc-100 px-2"),
            ("transition", "transition-colors duration-150 bg-zinc-100"),
        ] {
            let host = Host::new().unwrap();
            host.eval_source(&format!(
                r#"
                import {{ mount }} from "nsh";
                import {{ append, element, prop }} from "nsh:rt";
                const holder = element("view");
                prop(holder, "componentRender", "renderCell\u001fcell:0");
                mount(() => holder);
                globalThis.holder = holder;
                globalThis.renderStyled = (label) => {{
                    const v = element("view");
                    prop(v, "class", {cls:?});
                    const t = element("text");
                    append(t, label);
                    append(v, t);
                    append(holder, v);
                }};
                "#
            ))
            .unwrap();
            let _ = host.take_ops();

            host.eval_script("r1.js", "renderStyled('a')").unwrap();
            let _ = host.take_ops();

            let (pass2, state2) =
                run_slot_render(&host, super::SLOT_STATE_UNTESTED, "renderStyled('b')");
            assert_eq!(pass2 as u8, SlotPass::Arming as u8);
            assert_eq!(
                state2,
                super::SLOT_STATE_DISABLED,
                "{name}: Render #2 arming must disarm"
            );
            host.with_raw(|cx| {
                assert_eq!(
                    super::dom(cx).recycle_meta.borrow().capacity(),
                    0,
                    "{name}: child <Text> must not allocate recycle_meta after root aborted"
                );
            });

            let (pass3, state3) = run_slot_render(&host, state2, "renderStyled('c')");
            assert_eq!(pass3 as u8, SlotPass::Untracked as u8);
            assert_eq!(state3, super::SLOT_STATE_DISABLED);
        }

        // 3. 41 plain views + `<Text>` + raw text (43 <= 64 nodes) arms on
        //    Render #2 and recycles all 43 nodes with 0 Create/Release on Render #3+.
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { mount } from "nsh";
            import { append, element, prop } from "nsh:rt";
            const holder = element("view");
            prop(holder, "componentRender", "renderCell\u001fcell:0");
            mount(() => holder);
            globalThis.holder = holder;
            globalThis.render41 = (label) => {
                const root = element("view");
                prop(root, "class", "flex-row");
                for (let i = 0; i < 40; i++) {
                    const chip = element("view");
                    prop(chip, "class", "px-1");
                    append(root, chip);
                }
                const t = element("text");
                append(t, label);
                append(root, t);
                append(holder, root);
            };
            "#,
        )
        .unwrap();
        let _ = host.take_ops();

        host.eval_script("r1.js", "render41('row-0')").unwrap();
        let _ = host.take_ops();

        let (pass2, state2) =
            run_slot_render(&host, super::SLOT_STATE_UNTESTED, "render41('row-1')");
        assert_eq!(pass2 as u8, SlotPass::Arming as u8);
        assert_eq!(state2, super::SLOT_STATE_RECYCLING);
        let _ = host.take_ops();

        let (pass3, state3) = run_slot_render(&host, state2, "render41('row-2')");
        assert_eq!(pass3 as u8, SlotPass::Recycling as u8);
        assert_eq!(state3, super::SLOT_STATE_RECYCLING);
        host.collect_garbage();
        let ops3 = host.take_ops();
        assert!(
            !ops3.ops.iter().any(|op| matches!(
                op,
                Op::Create { .. }
                    | Op::CreateText { .. }
                    | Op::Insert { .. }
                    | Op::Remove { .. }
                    | Op::Release { .. }
            )),
            "41-view plain cell should recycle all 43 nodes with 0 churn: {:?}",
            ops3.ops
        );
        assert!(
            ops3.ops
                .iter()
                .any(|op| matches!(op, Op::SetText { text, .. } if text == "row-2")),
            "expected text update to row-2: {:?}",
            ops3.ops
        );
    }

    /// Functions Rust keeps of a prop's data.
    #[derive(Clone)]
    struct Kept(Vec<std::rc::Rc<dyn nsh_core::element::CallbackHandle>>);

    impl PartialEq for Kept {
        fn eq(&self, _: &Self) -> bool {
            false
        }
    }

    impl nsh_core::element::JsValue for Kept {
        fn ts_type(_: &mut nsh_core::element::TsTypes) -> String {
            "(() => unknown)[]".into()
        }

        fn from_js(
            value: nsh_core::element::JsIn<'_>,
        ) -> Result<Self, nsh_core::element::PropError> {
            let mut kept = Vec::new();
            for i in 0..value.array_len()?.unwrap_or(0) {
                kept.extend(value.host().callback(value.index(i)?.get().raw()));
            }
            Ok(Kept(kept))
        }

        fn to_js<'a>(
            &self,
            host: &'a dyn nsh_core::element::JsHost,
        ) -> Result<nsh_core::element::JsOwned<'a>, nsh_core::element::PropError> {
            Ok(nsh_core::element::JsOwned::new(host, host.undefined()))
        }
    }

    /// A component given functions in a prop's data.
    #[derive(Default)]
    struct Keeper;

    #[derive(Clone, PartialEq, nsh_core::prelude::Props)]
    struct KeeperProps {
        #[prop(default)]
        items: nsh_core::element::Prop<Option<Kept>>,
    }

    impl nsh_core::prelude::Component for Keeper {
        type Props = KeeperProps;
        type Event = nsh_core::prelude::NoEvent;

        fn view(
            _: KeeperProps,
            _: nsh_core::prelude::Scope<Self::Event>,
        ) -> impl nsh_core::prelude::IntoElement {
            nsh_core::prelude::view()
        }
    }

    fn keeper_host() -> Host {
        let mut registry = nsh_core::element::Registry::ui_set("test/keeper");
        registry.register::<Keeper>();
        let host = Host::with_options(crate::HostOptions {
            ui_sets: vec![registry],
            ..Default::default()
        })
        .unwrap();
        host.with_raw(|raw| {
            // SAFETY: the host owns the live context for this closure.
            let cx = unsafe { rquickjs::Ctx::from_raw(std::ptr::NonNull::new_unchecked(raw)) };
            crate::reactive::install_globals(&cx);
        });
        // A component whose owner is gone, as one closed.
        host.eval_source(
            r#"
            import { Keeper } from "test/keeper";
            globalThis.closed = (props) => {
                let node;
                __nsh_reactive.createRoot(dispose => { node = Keeper(props); dispose(); });
                return node;
            };
            "#,
        )
        .unwrap();
        host
    }

    /// What Rust keeps of `ops`' props, as the core does: by node.
    fn kept_of(ops: Vec<Op>) -> Vec<(NodeId, Kept)> {
        let mut kept = Vec::new();
        for op in ops {
            if let Op::SetProp {
                id,
                prop: nsh_core::Prop::RustProp(_, Some(value)),
            } = op
            {
                kept.extend(value.take::<Option<Kept>>().flatten().map(|v| (id, v)));
            }
        }
        kept
    }

    /// What the function `handle` keeps returns, as a string; `None` once
    /// it is gone.
    fn call_kept(host: &Host, handle: &dyn nsh_core::element::CallbackHandle) -> Option<String> {
        host.with_raw(|cx| {
            let call = crate::classes::host_outside_calls(cx);
            let f = crate::web::js::V::own(cx, crate::classes::from_raw(handle.value(&call)?));
            let r = crate::web::js::call(cx, f.raw(), super::UNDEFINED, &[]).ok()?;
            crate::web::js::to_string(cx, r.raw()).ok()
        })
    }

    /// A render the core asked for before the component's node was collected
    /// comes with a function that is gone: nothing is rendered, and the value
    /// made for it goes too.
    #[test]
    fn rendering_with_a_function_that_is_gone_keeps_nothing() {
        let host = keeper_host();
        host.eval_source(
            r#"
            (() => { const node = closed({ items: [() => node] }); })();
            "#,
        )
        .unwrap();
        let kept = kept_of(host.take_ops().ops);
        let (node, func) = (kept[0].0, kept[0].1.0[0].clone());
        host.collect_garbage();
        assert!(call_kept(&host, &*func).is_none(), "the node is collected");
        let render = |call| {
            host.deliver(nsh_core::element::JsEvent::Render {
                host: node,
                prop: "$data",
                key: "a".into(),
                value: std::rc::Rc::new(vec![1.0f64, 2.0]),
                inline: false,
                func: Some(func.clone()),
                call,
            });
        };
        render(true);
        render(false);
        host.collect_garbage();
        let (_, before) = host.heap_usage();
        for _ in 0..100 {
            render(true);
            render(false);
        }
        host.collect_garbage();
        assert_eq!(host.heap_usage().1, before);
    }
}
