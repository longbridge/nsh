//! The reactive graph: signals, memos, effects, owners and context, with
//! Solid 1.9's scheduling (`runUpdates`, the update and effect queues,
//! stale owners updated before their children).
//!
//! The graph is generic over a [`Host`]: what a value, a computation, an
//! equality, a cleanup and a context frame are, and how the graph is
//! reached. JS runs on it with QuickJS values and functions (`nsh-js`);
//! Rust components with Rust values and closures. Both share the algorithm
//! and its guarantees.
//!
//! Nodes live in an arena with generations; edges are two-way with back
//! indices, so unlinking is a swap-remove. Nothing here holds a reference
//! to the graph across a call into the host (a computation, an equality,
//! a cleanup, or freeing a value), which may re-enter the graph: every
//! function takes a [`Host`] handle and reaches the graph through it with
//! short borrows, and values leave their node before they are freed.

use std::rc::Rc;

/// No node (no listener, no owner).
pub const NONE: u32 = u32::MAX;
/// The owner of nodes made in a root that is never disposed: they are owned
/// by nothing.
pub const UNOWNED: u32 = u32::MAX - 1;
/// The current owner once the owner that was current is disposed while it
/// runs (a listener closing the view it belongs to, then going on): what is
/// made under it is disposed at once, since what it belongs to is gone (in a
/// run that cannot be stopped, at the round's end: `goes_with_run`). Its
/// slot is free to be reused, so the owner is never named by id again.
pub const DISPOSED: u32 = u32::MAX - 2;

/// Whether `owner` names a node (not [`NONE`], [`UNOWNED`] or
/// [`DISPOSED`]).
#[inline]
fn is_node(owner: u32) -> bool {
    owner < DISPOSED
}

/// Runs of computations in one flush before it counts as an infinite loop.
const MAX_RUNS: u64 = 1_000_000;

/// A node slot and the generation that occupies it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct SlotRef {
    id: u32,
    generation: u32,
}

/// No slot.
const NO_SLOT: SlotRef = SlotRef {
    id: NONE,
    generation: 0,
};

impl SlotRef {
    #[inline]
    fn new(id: u32, generation: u32) -> Self {
        Self { id, generation }
    }
}

/// Propagation state of a computation node.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DirtyState {
    Clean,
    Stale,
    Pending,
}

/// Lifecycle state of an arena slot.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lifecycle {
    /// Active node (signal, memo, effect, or root).
    Live,
    /// Mid-disposal (`clean_node` running): not live, not yet owned by its handle.
    Disposing,
    /// Disposed computation kept alive solely for its external handle (retains last value).
    Disposed,
    /// Slot returned to the arena free list (`kind == Kind::Free`).
    Free,
}

/// What a node is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A value that is written.
    Signal,
    /// A value computed from others, cached.
    Memo,
    /// A render effect (runs as soon as possible, before user effects).
    Effect,
    /// A user effect (after the render effects).
    UserEffect,
    /// An owner that runs nothing.
    Root,
    /// A freed slot.
    Free,
}

/// When a signal or memo counts as changed.
#[derive(Debug)]
pub enum Equals<C> {
    /// The host's default ([`Host::same`]).
    Default,
    /// Always (every write notifies).
    Never,
    /// The same truthiness ([`Host::truthy`]): a condition.
    Truthiness,
    /// The host's comparison `C` ([`Host::custom_changed`]).
    Custom(C),
}

/// What a graph stores and runs, and how its functions reach it.
///
/// # Safety
///
/// [`Host::graph`] returns the graph this handle names, and the
/// implementation guarantees that the graph's functions are its only users
/// while they hold the reference (each borrow is short and ends before the
/// next call into the host).
pub unsafe trait Host: Copy + 'static {
    /// A signal's or memo's value. Owned: [`Host::dup`] makes another
    /// reference, [`Host::free`] releases one.
    type Value;
    /// A computation's function.
    type Func;
    /// A custom comparison ([`Equals::Custom`]).
    type Equals;
    /// A function run when its owner runs again or is disposed.
    type Cleanup;
    /// A context frame's content (its key and value); dropping it releases
    /// them.
    type Context;
    /// The host's own state, kept in the graph ([`Graph::data`]).
    type Data;

    /// The graph.
    ///
    /// # Safety
    ///
    /// The caller holds no other reference to the graph.
    unsafe fn graph<'a>(self) -> &'a mut Graph<Self>;
    /// The value of a node that has none (JS: `undefined`).
    fn empty() -> Self::Value;
    /// Another reference to `v`.
    fn dup(self, v: &Self::Value) -> Self::Value;
    /// Releases `v` (may re-enter the graph).
    fn free(self, v: Self::Value);
    /// Another reference to `f`.
    fn dup_func(self, f: &Self::Func) -> Self::Func;
    /// Releases `f`.
    fn free_func(self, f: Self::Func);
    /// Another reference to `e`.
    fn dup_equals(self, e: &Self::Equals) -> Self::Equals;
    /// Releases `e`.
    fn free_equals(self, e: Self::Equals);
    /// Runs computation `f` with its previous value (owned): its next
    /// value, or `None` when it failed (the host keeps the error).
    fn call(self, f: &Self::Func, prev: Self::Value) -> Option<Self::Value>;
    /// Whether `a` and `b` are the same under [`Equals::Default`] (runs no
    /// user code).
    fn same(self, a: &Self::Value, b: &Self::Value) -> bool;
    /// `v`'s truthiness, for [`Equals::Truthiness`] (runs no user code).
    fn truthy(self, v: &Self::Value) -> bool;
    /// Whether `next` counts as a change from `prev` (owned) under `e`.
    fn custom_changed(self, e: &Self::Equals, prev: Self::Value, next: &Self::Value) -> bool;
    /// Runs and releases cleanup `f`.
    fn run_cleanup(self, f: Self::Cleanup);
    /// Releases cleanup `f` without running it (a teardown).
    fn free_cleanup(self, f: Self::Cleanup);
    /// A flush ran away (an effect keeps changing what it reads): keep the
    /// error to report.
    fn runaway(self);
    /// Debug builds: where the running code wrote a signal (a JS stack
    /// frame), for [`warn_write`] when the writer gave none.
    fn write_site(self) -> Option<String> {
        None
    }
}

/// A context frame set by a provider, and the frame it shadows.
pub struct Frame<H: Host> {
    /// The frame it shadows.
    pub parent: Option<Rc<Frame<H>>>,
    /// Its key and value.
    pub data: H::Context,
}

struct Node<H: Host> {
    kind: Kind,
    /// Bumped when the slot is reused: handles of the old node go stale.
    generation: u32,
    state: DirtyState,
    value: H::Value,
    func: Option<H::Func>,
    equals: Equals<H::Equals>,
    /// The exec round of the last run (`0`: never ran).
    updated_at: u64,
    /// (source, its index in the source's observers)
    sources: Vec<(u32, u32)>,
    /// (observer, its index in the observer's sources)
    observers: Vec<(u32, u32)>,
    /// The owner (for a root, the one it was made under: context and
    /// `runTop` look through it, but it does not own the root).
    owner: u32,
    /// The owner's generation when the node was made under it. A root
    /// outlives the owner it was made under (that owner does not own it):
    /// once the owner is freed its slot may name another node, which the
    /// root must not take for its owner in `runTop` ([`Graph::owner_of`]).
    owner_generation: u32,
    /// For a signal, the effect that keeps writing it what the effect reads
    /// ([`Graph::set_copied_by`]), or [`NONE`]. Made under the signal's own
    /// owner, so it names no other node while the signal lives. For a root,
    /// the first owner it goes with ([`dispose_with`]), or [`NONE`]. For a
    /// computation that runs, the one that ran around it, or [`NONE`]; only
    /// where runs go on ([`finishes_runs`]).
    linked: u32,
    /// Structural work to settle before this owner's computations start:
    /// a list moves or removes its cells before a row reads its data.
    /// [`NO_SLOT`] when there is none.
    prerequisite: SlotRef,
    owned: Vec<SlotRef>,
    cleanups: Vec<H::Cleanup>,
    context: Option<Rc<Frame<H>>>,
    /// Something outside the graph names the node (a JS object, a Rust
    /// handle): its slot is freed when that goes ([`Graph::drop_handle`]).
    handle: bool,
    /// Slot lifecycle (`Live` -> `Disposing` -> `Disposed`/`Free`).
    lifecycle: Lifecycle,
    /// Last run of this memo failed; orthogonal to `state` so upstream
    /// invalidation still propagates through it while direct reads retry.
    failed: bool,
    /// Monotonic run token of the latest started execution of this node.
    last_run: u64,
    /// Left dirty when runaway protection discarded its queue entry. The
    /// next write through one of its sources schedules it again. The bit is
    /// meaningful only for a dirty node; it is cleared when the node runs or
    /// is queued again.
    orphaned: bool,
    /// Some of what it reads is read for other props too ([`shared_reads`]).
    shares_reads: bool,
    /// Stopped until it is read ([`park`]).
    parked: bool,
    /// A cleanup was added to it or to something inside it, which may read
    /// the values it owns: they go last ([`Graph::mark_cleans`]).
    cleans: bool,
    /// Roots go with it: it has a list in [`Graph::companions`].
    accompanied: bool,
    /// Not `0` once [`Graph::mark_runs`] found that it, or something in it,
    /// runs. Only what the last exact look found has [`Graph::marks`].
    #[cfg(any(panic = "abort", test))]
    ran_around: u8,
}

impl<H: Host> Node<H> {
    fn new(kind: Kind, generation: u32) -> Self {
        debug_assert_ne!(kind, Kind::Free, "new nodes are allocated live");
        Node {
            kind,
            generation,
            state: DirtyState::Clean,
            value: H::empty(),
            func: None,
            equals: Equals::Default,
            updated_at: 0,
            sources: Vec::new(),
            observers: Vec::new(),
            owner: NONE,
            owner_generation: 0,
            linked: NONE,
            prerequisite: NO_SLOT,
            owned: Vec::new(),
            cleanups: Vec::new(),
            context: None,
            handle: false,
            lifecycle: Lifecycle::Live,
            failed: false,
            last_run: 0,
            orphaned: false,
            shares_reads: false,
            parked: false,
            cleans: false,
            accompanied: false,
            #[cfg(any(panic = "abort", test))]
            ran_around: 0,
        }
    }

    /// Makes a freed slot a new node in place, field by field: what the slot
    /// held went with [`Graph::free_slot`], so only what is left is written.
    /// The link lists keep their buffers, so steady-state reuse allocates
    /// nothing. Without `..`: a new field has to be reset here too.
    #[inline]
    fn reset(&mut self, new_kind: Kind, new_generation: u32) {
        debug_assert!(self.is_free(), "reusing a live slot");
        let Self {
            kind,
            generation,
            state,
            value: _,
            func,
            equals,
            updated_at,
            sources,
            observers,
            owner,
            owner_generation,
            linked,
            prerequisite,
            owned,
            cleanups,
            context,
            handle,
            lifecycle,
            failed,
            last_run,
            orphaned,
            shares_reads,
            parked,
            cleans,
            accompanied,
            #[cfg(any(panic = "abort", test))]
            ran_around,
        } = self;
        debug_assert!(!*accompanied, "a freed slot kept companions");
        debug_assert!(cleanups.is_empty(), "a freed slot kept cleanups");
        debug_assert!(
            func.is_none() && context.is_none() && matches!(equals, Equals::Default),
            "a freed slot kept what it held"
        );
        *kind = new_kind;
        *generation = new_generation;
        *updated_at = 0;
        reuse_list(sources);
        reuse_list(observers);
        *owner = NONE;
        *owner_generation = 0;
        *linked = NONE;
        *prerequisite = NO_SLOT;
        reuse_list(owned);
        reuse_list(cleanups);
        *last_run = 0;
        // These lie side by side: together they take a write or two.
        *state = DirtyState::Clean;
        *handle = false;
        *lifecycle = Lifecycle::Live;
        *failed = false;
        *orphaned = false;
        *shares_reads = false;
        *parked = false;
        *cleans = false;
        *accompanied = false;
        #[cfg(any(panic = "abort", test))]
        {
            *ran_around = 0;
        }
    }

    /// Marks a slot that holds nothing any more.
    #[inline]
    fn set_free(&mut self) {
        self.kind = Kind::Free;
        self.handle = false;
        self.lifecycle = Lifecycle::Free;
        self.state = DirtyState::Clean;
        self.orphaned = false;
    }

    #[inline]
    fn is_computation(&self) -> bool {
        matches!(self.kind, Kind::Memo | Kind::Effect | Kind::UserEffect)
    }

    #[inline]
    fn is_live(&self) -> bool {
        self.lifecycle == Lifecycle::Live
    }

    #[inline]
    fn is_disposed(&self) -> bool {
        self.lifecycle != Lifecycle::Live
    }

    #[inline]
    fn is_free(&self) -> bool {
        self.lifecycle == Lifecycle::Free
    }

    /// Before and after a run: it has not failed. None ever does where a
    /// panic aborts ([`finishes_runs`]).
    #[inline(always)]
    fn clear_failed(&mut self) {
        if !finishes_runs::<H>() {
            self.failed = false;
        }
    }

    /// Whether its last run failed.
    #[inline(always)]
    fn has_failed(&self) -> bool {
        !finishes_runs::<H>() && self.failed
    }
}

/// What a freed node held, released by [`Held::free`] once the graph is no
/// longer borrowed.
#[must_use]
pub struct Held<H: Host> {
    value: H::Value,
    func: Option<H::Func>,
    equals: Option<H::Equals>,
    cleanups: Vec<H::Cleanup>,
    context: Option<Rc<Frame<H>>>,
}

impl<H: Host> Held<H> {
    /// Releases what the node held.
    pub fn free(self, h: H) {
        h.free(self.value);
        if let Some(f) = self.func {
            h.free_func(f);
        }
        if let Some(e) = self.equals {
            h.free_equals(e);
        }
        // A node that was cleaned has none left.
        if !self.cleanups.is_empty() {
            for f in self.cleanups {
                h.free_cleanup(f);
            }
        }
        drop(self.context);
    }
}

/// A computation that gives an input its text, for [`Graph::edited`].
#[derive(Clone, Copy, Debug)]
pub struct TextBinding {
    /// The computation.
    pub id: u32,
    /// Its generation.
    pub generation: u32,
}

impl TextBinding {
    #[inline]
    fn slot(&self) -> SlotRef {
        SlotRef::new(self.id, self.generation)
    }
}

/// A binding whose text the user typed over ([`Graph::edited`]).
struct Edit {
    /// The input, by the host's name.
    input: u32,
    binding: TextBinding,
    /// What it reads was written since the edit.
    written: bool,
}

/// The owner or listener that was current before a run
/// ([`Graph::enter_owner`]), with its generation and run token.
#[derive(Clone, Copy, Debug)]
pub struct SavedOwner {
    id: u32,
    generation: u32,
    last_run: u64,
}

/// The nodes and the scheduler's state.
pub struct Graph<H: Host> {
    nodes: Vec<Node<H>>,
    /// The freed slots, by the kind of node they held: one is reused for the
    /// same kind first. Values may go after all else ([`Self::kept`]), and a
    /// slot that went from kind to kind would get room for the lists of each.
    free: [Vec<u32>; Kind::Free as usize],
    listener: u32,
    owner: u32,
    /// The innermost running computation ([`NONE`] outside any run,
    /// [`DISPOSED`] once it was disposed while it ran).
    running: u32,
    /// Solid's `Updates`: computations to run in this round (`None`: not
    /// in a round).
    updates: Option<Vec<u32>>,
    /// Solid's `Effects`.
    effects: Option<Vec<u32>>,
    /// Emptied `updates`/`effects` queues kept for the next round, so a
    /// round allocates no queue of its own ([`Graph::queue`]).
    spare: Vec<Vec<u32>>,
    /// An owner that is being cleaned has a cleanup somewhere in it
    /// ([`Node::cleans`]): what goes until it is clean leaves its values in
    /// [`Self::kept`].
    holds: bool,
    /// The values kept for the cleanups still to run ([`clean_node`]): one
    /// stack, so an owner allocates no list.
    kept: Vec<SlotRef>,
    /// Where a run cannot be unwound ([`finishes_runs`]): what went
    /// while a computation ran, its values readable until the round ends
    /// ([`dispose_during_run`]).
    #[cfg(any(panic = "abort", test))]
    let_go: Vec<SlotRef>,
    /// The run token of the computation that ran innermost when
    /// [`Graph::mark_runs`] last marked what is around those that run.
    /// Before the first time it is no run's.
    #[cfg(any(panic = "abort", test))]
    marked_run: u64,
    /// That look was exact: only what has [`Self::marks`] now holds a run.
    #[cfg(any(panic = "abort", test))]
    marked_exactly: bool,
    /// The mark of the last exact look, `1` before the first.
    #[cfg(any(panic = "abort", test))]
    marks: u8,
    /// The runs let go. Boxed, as nearly always none: the wider graph of
    /// these in place made a write slower on the web.
    #[cfg(any(panic = "abort", test))]
    gone_runs: Option<Box<GoneRuns<H>>>,
    exec: u64,
    runs: u64,
    /// Monotonic per-run counter used to ignore superseded failure rollbacks.
    run_seq: u64,
    /// The generation a slot added at the end starts at: above every
    /// generation of the slots [`Graph::compact`] dropped, so a handle of a
    /// dropped node never names the node made in its place.
    floor: u32,
    /// Roots disposed with an owner other than the one they were made
    /// under, by that owner, each with its generation ([`dispose_with`]).
    companions: rustc_hash::FxHashMap<u32, Vec<SlotRef>>,
    /// The bindings of inputs that show what the user typed rather than what
    /// the binding gave ([`Graph::edited`]). An edit the app accepts leaves
    /// it, so it is nearly always empty, and holds a few at most: a write
    /// that changes nothing and a computation's run look at it only when it
    /// is not.
    edits: Vec<Edit>,
    /// Debug builds: the owners of the component bodies running (innermost
    /// last), for [`warn_write`].
    #[cfg(debug_assertions)]
    bodies: Vec<u32>,
    /// Debug builds: signals already warned about ([`warn_write`]).
    #[cfg(debug_assertions)]
    warned: rustc_hash::FxHashSet<(u32, u32)>,
    /// Debug builds: write sites already warned about ([`warn_write`]).
    #[cfg(debug_assertions)]
    warned_sites: rustc_hash::FxHashSet<(bool, String)>,
    /// Debug builds: where effects were made, with their generation
    /// ([`effect_at`]).
    #[cfg(debug_assertions)]
    effect_sites: rustc_hash::FxHashMap<u32, (u32, &'static std::panic::Location<'static>)>,
    /// Whether an event handler's batch ([`handler_batch`]) runs its body
    /// as the outermost round: [`flush`] may run what it queued so far.
    flushable: bool,
    /// The host's own state.
    pub data: H::Data,
}

impl<H: Host> Graph<H> {
    /// An empty graph with the host's state `data`.
    pub fn new(data: H::Data) -> Self {
        Graph {
            nodes: Vec::new(),
            free: Default::default(),
            listener: NONE,
            owner: NONE,
            running: NONE,
            updates: None,
            effects: None,
            #[cfg(debug_assertions)]
            bodies: Vec::new(),
            #[cfg(debug_assertions)]
            warned: Default::default(),
            #[cfg(debug_assertions)]
            warned_sites: Default::default(),
            #[cfg(debug_assertions)]
            effect_sites: Default::default(),
            flushable: false,
            spare: Vec::new(),
            holds: false,
            kept: Vec::new(),
            #[cfg(any(panic = "abort", test))]
            let_go: Vec::new(),
            #[cfg(any(panic = "abort", test))]
            marked_run: u64::MAX,
            #[cfg(any(panic = "abort", test))]
            marked_exactly: false,
            #[cfg(any(panic = "abort", test))]
            marks: 1,
            #[cfg(any(panic = "abort", test))]
            #[cfg(any(panic = "abort", test))]
            gone_runs: None,
            exec: 1,
            runs: 0,
            run_seq: 0,
            floor: 1,
            companions: rustc_hash::FxHashMap::default(),
            edits: Vec::new(),
            data,
        }
    }

    /// Slot `id`, if it lies within the arena. Because `alloc` enforces
    /// `self.nodes.len() <= DISPOSED as usize`, sentinel ids ([`NONE`],
    /// [`UNOWNED`], [`DISPOSED`]) and compacted ids fail in one bounds check.
    #[inline]
    fn slot(&self, id: u32) -> Option<&Node<H>> {
        self.nodes.get(id as usize)
    }

    #[inline]
    fn slot_mut(&mut self, id: u32) -> Option<&mut Node<H>> {
        self.nodes.get_mut(id as usize)
    }

    /// Whether `slot` still holds the same allocated node (including a
    /// `Disposed` computation retained for its handle).
    #[inline]
    fn has_slot(&self, slot: SlotRef) -> bool {
        self.slot(slot.id)
            .is_some_and(|n| !n.is_free() && n.generation == slot.generation)
    }

    /// Whether `slot` still holds the same live (not disposed) node.
    #[inline]
    fn is_live_slot(&self, slot: SlotRef) -> bool {
        self.slot(slot.id)
            .is_some_and(|n| n.is_live() && n.generation == slot.generation)
    }

    fn alloc(&mut self, kind: Kind) -> u32 {
        let id = self.free[kind as usize]
            .pop()
            .or_else(|| self.free.iter_mut().find_map(Vec::pop));
        match id {
            Some(id) => {
                // Reset in place: the link lists keep their room, so a slot
                // reused by a node of the same shape allocates nothing.
                let n = &mut self.nodes[id as usize];
                let generation = n.generation.wrapping_add(1).max(1);
                n.reset(kind, generation);
                id
            }
            None => {
                assert!(self.nodes.len() < DISPOSED as usize, "reactive graph full");
                self.nodes.push(Node::new(kind, self.floor));
                (self.nodes.len() - 1) as u32
            }
        }
    }

    /// Gives back the slots a large tree used once it is gone: drops the
    /// free slots at the end of the arena, then lets the arena's spare
    /// room go. Freed slots are reused lowest first from then on, so those
    /// near the end empty out and go at the next compaction. Call when no
    /// round runs (the engine does when it is idle); a no-op otherwise.
    pub fn compact(&mut self) {
        if self.updates.is_some() || self.effects.is_some() || self.free.iter().all(Vec::is_empty) {
            return;
        }
        while let Some(n) = self.nodes.last() {
            if !n.is_free() {
                break;
            }
            self.floor = self.floor.max(n.generation.wrapping_add(1).max(1));
            self.nodes.pop();
        }
        let len = self.nodes.len() as u32;
        for free in &mut self.free {
            free.retain(|&id| id < len);
            // `alloc` pops from the end: the lowest ids go first.
            free.sort_unstable_by(|a, b| b.cmp(a));
            shrink_spare(free);
        }
        shrink_spare(&mut self.nodes);
    }

    /// A new signal holding `value` (owned), compared by `equals`, named by
    /// a handle (freed with [`Graph::drop_handle`]).
    pub fn signal(&mut self, value: H::Value, equals: Equals<H::Equals>) -> u32 {
        let id = self.alloc(Kind::Signal);
        let n = &mut self.nodes[id as usize];
        let old = std::mem::replace(&mut n.value, value);
        n.equals = equals;
        n.handle = true;
        // A new node's value is empty: nothing to release.
        drop(old);
        id
    }

    /// A new signal holding `value` (owned), compared by `equals`, owned by
    /// the current owner: disposed with it (with no owner, it lives as long
    /// as the graph).
    pub fn owned_signal(&mut self, value: H::Value, equals: Equals<H::Equals>) -> u32 {
        // Snapshot the live owner before `alloc` so a freed/compacted owner
        // cannot panic OOB, alias `id == owner`, or leak children.
        let owner = self
            .slot(self.owner)
            .filter(|n| n.is_live())
            .map(|n| SlotRef::new(self.owner, n.generation));
        let id = self.alloc(Kind::Signal);
        let n = &mut self.nodes[id as usize];
        let child = SlotRef::new(id, n.generation);
        let old = std::mem::replace(&mut n.value, value);
        n.equals = equals;
        drop(old);
        if let Some(owner) = owner {
            n.owner = owner.id;
            n.owner_generation = owner.generation;
            self.nodes[owner.id as usize].owned.push(child);
        }
        id
    }

    /// Makes a computation running `func` under the current owner, with
    /// first value `value`; it has not run yet ([`update_computation`]).
    pub fn computation(&mut self, kind: Kind, func: H::Func, value: H::Value) -> u32 {
        let owner = self.slot(self.owner).filter(|n| n.is_live()).map(|n| {
            (
                SlotRef::new(self.owner, n.generation),
                n.context.clone(),
                n.prerequisite,
            )
        });
        let id = self.alloc(kind);
        let n = &mut self.nodes[id as usize];
        let child = SlotRef::new(id, n.generation);
        n.func = Some(func);
        let old = std::mem::replace(&mut n.value, value);
        drop(old);
        n.state = DirtyState::Stale;
        if let Some((owner, context, prerequisite)) = owner {
            n.owner = owner.id;
            n.owner_generation = owner.generation;
            n.context = context;
            n.prerequisite = prerequisite;
            self.nodes[owner.id as usize].owned.push(child);
        }
        id
    }

    /// A new root owner under the current owner (context passes through
    /// it; the current owner does not own it).
    pub fn root(&mut self) -> u32 {
        let current = self.owner;
        let live_parent = self.slot(current).filter(|n| n.is_live()).map(|n| {
            (
                SlotRef::new(current, n.generation),
                n.context.clone(),
                n.prerequisite,
            )
        });
        let id = self.alloc(Kind::Root);
        let n = &mut self.nodes[id as usize];
        if let Some((parent, context, prerequisite)) = live_parent {
            n.owner = parent.id;
            n.owner_generation = parent.generation;
            n.context = context;
            n.prerequisite = prerequisite;
        } else if current == UNOWNED {
            n.owner = UNOWNED;
        }
        id
    }

    /// Queued computations made under the current owner settle `memo` first.
    /// The list's memo lives outside its cells; nested lists inherit the
    /// outer cell's prerequisite before installing their own.
    pub(crate) fn prerequisite(&mut self, memo: u32) {
        let Some(node) = self.slot(memo).filter(|n| n.is_live()) else {
            return;
        };
        let prerequisite = SlotRef::new(memo, node.generation);
        let owner = self.owner;
        if let Some(node) = self.slot_mut(owner).filter(|n| n.is_live()) {
            node.prerequisite = prerequisite;
        }
    }

    /// The context frames owner `owner` sees, innermost first (none for
    /// [`NONE`], [`UNOWNED`] and [`DISPOSED`]).
    pub fn context_of(&self, owner: u32) -> Option<Rc<Frame<H>>> {
        self.slot(owner).and_then(|n| n.context.clone())
    }

    /// The context frames the current owner sees, innermost first. Under
    /// [`DISPOSED`] these are what the innermost run saw that was let go and
    /// goes on.
    pub fn context(&self) -> Option<Rc<Frame<H>>> {
        // No node has that id: asked only then, a read under a live owner
        // pays nothing.
        let Some(n) = self.slot(self.owner) else {
            #[cfg(any(panic = "abort", test))]
            return self.find_gone_context();
            #[cfg(not(any(panic = "abort", test)))]
            return None;
        };
        n.context.clone()
    }

    #[cfg(any(panic = "abort", test))]
    #[cold]
    #[inline(never)]
    fn find_gone_context(&self) -> Option<Rc<Frame<H>>> {
        self.gone_context()
    }

    #[cfg(any(panic = "abort", test))]
    #[inline(always)]
    fn gone_context(&self) -> Option<Rc<Frame<H>>> {
        // A live run inside that one, under an owner that is gone, sees none.
        if self.owner != DISPOSED || self.running != DISPOSED {
            return None;
        }
        let innermost = self.gone_runs.as_ref()?.innermost()?;
        if innermost.hides {
            return None;
        }
        innermost.context.clone()
    }

    /// Sets a context frame on the current owner: it and what is made under
    /// it from now on see `data`. Returns the frame it replaced, to drop
    /// once the graph is no longer borrowed (`None` without an owner, and
    /// `data` comes back).
    pub fn provide(&mut self, data: H::Context) -> Result<Option<Rc<Frame<H>>>, H::Context> {
        let Some(n) = self.slot_mut(self.owner).filter(|n| n.is_live()) else {
            return Err(data);
        };
        let parent = n.context.clone();
        let frame = Rc::new(Frame { parent, data });
        Ok(n.context.replace(frame))
    }

    /// Whether handle (`id`, `generation`) still names its node; `mask`
    /// keeps the bits of the generation a handle holds.
    pub fn live(&self, id: u32, generation: u32, mask: u32) -> bool {
        self.slot(id)
            .is_some_and(|n| !n.is_free() && n.generation & mask == generation & mask)
    }

    /// The slots in use and all slots (freed ones are reused).
    pub fn slots(&self) -> (usize, usize) {
        (
            self.nodes.len() - self.free.iter().map(Vec::len).sum::<usize>(),
            self.nodes.len(),
        )
    }

    /// Node `id`'s generation (for a handle), or `0` once its slot was compacted.
    pub fn generation(&self, id: u32) -> u32 {
        self.slot(id).map_or(0, |n| n.generation)
    }

    /// The owner of node `id`, or [`NONE`] once `id` or the owner slot it
    /// named was freed, compacted, or reused by another generation.
    pub fn parent(&self, id: u32) -> u32 {
        self.owner_of(id)
    }

    /// Node `id`'s owner for `runTop`, or [`NONE`] once the slot it named
    /// was freed (a root whose owner went: the slot may name another node
    /// now, maybe one under the root itself, which would close the walk up
    /// the owners into a loop).
    fn owner_of(&self, id: u32) -> u32 {
        let Some(n) = self.slot(id).filter(|n| !n.is_free()) else {
            return NONE;
        };
        let owner = n.owner;
        if !is_node(owner) {
            return owner;
        }
        if self.has_slot(SlotRef::new(owner, n.owner_generation)) {
            owner
        } else {
            NONE
        }
    }

    /// Node `id`'s kind.
    pub fn kind(&self, id: u32) -> Kind {
        self.slot(id).map_or(Kind::Free, |n| n.kind)
    }

    /// Whether node `id` was disposed.
    pub fn disposed(&self, id: u32) -> bool {
        self.slot(id).is_none_or(Node::is_disposed)
    }

    /// Whether computation `id` is to run again before its value is
    /// current (what it reads changed, here or upstream).
    pub(crate) fn outdated(&self, id: u32) -> bool {
        self.slot(id).is_some_and(|n| n.state != DirtyState::Clean)
    }

    /// Whether `id` is a live memo that needs updating before its value is
    /// read (stale, pending, or failed on its last run).
    #[inline]
    pub(crate) fn needs_update(&self, id: u32) -> bool {
        self.slot(id).is_some_and(|n| {
            n.kind == Kind::Memo && n.is_live() && (n.state != DirtyState::Clean || n.has_failed())
        })
    }

    /// Node `id`'s generation when it has observers to notify after a write.
    #[inline]
    pub(crate) fn observed_generation(&self, id: u32) -> Option<u32> {
        let n = self.slot(id)?;
        (!n.observers.is_empty()).then_some(n.generation)
    }

    /// Node `id`'s value (untracked; a disposed memo keeps its last one).
    pub fn value(&self, id: u32) -> &H::Value {
        &self.nodes[id as usize].value
    }

    pub(crate) fn value_mut(&mut self, id: u32) -> &mut H::Value {
        &mut self.nodes[id as usize].value
    }

    /// Replaces node `id`'s value with `value`, without notifying: the old
    /// one, to change and write back ([`write`]).
    pub fn replace_value(&mut self, id: u32, value: H::Value) -> H::Value {
        match self.slot_mut(id) {
            Some(n) if !n.is_free() => std::mem::replace(&mut n.value, value),
            _ => value,
        }
    }

    /// Node `id`'s function, if it has one.
    #[doc(hidden)]
    pub fn func(&self, id: u32) -> Option<&H::Func> {
        self.slot(id)?.func.as_ref()
    }

    /// Node `id`'s custom comparison, if it has one.
    pub fn custom_equals(&self, id: u32) -> Option<&H::Equals> {
        match &self.slot(id)?.equals {
            Equals::Custom(e) => Some(e),
            _ => None,
        }
    }

    /// Node `id`'s comparison.
    pub fn set_equals(&mut self, id: u32, equals: Equals<H::Equals>) -> Equals<H::Equals> {
        match self.slot_mut(id) {
            Some(n) if !n.is_free() => std::mem::replace(&mut n.equals, equals),
            _ => equals,
        }
    }

    /// Marks node `id` as named by a handle.
    pub fn set_handle(&mut self, id: u32) {
        if let Some(n) = self.slot_mut(id)
            && !n.is_free()
        {
            n.handle = true;
        }
    }

    /// Whether node `id`'s handle owns what the node holds: it is freed with
    /// the handle ([`Self::drop_handle`]), as a signal, a parked memo
    /// ([`park`]) or a disposed computation is. Any other live computation
    /// belongs to its owner and outlives its handle, so what it holds is not
    /// the handle's (a garbage collector must not count it among the
    /// handle's children); so does one being disposed, until that ends
    /// ([`dispose`] frees it then).
    pub fn held_by_handle(&self, id: u32) -> bool {
        self.slot(id).is_some_and(|n| match n.lifecycle {
            Lifecycle::Live => n.kind == Kind::Signal || n.parked,
            Lifecycle::Disposed => true,
            Lifecycle::Disposing | Lifecycle::Free => false,
        })
    }

    /// The handle of node `id` went: what it owns ([`Self::held_by_handle`])
    /// is freed now (what the node held comes back, to free once the graph is
    /// no longer borrowed).
    pub fn drop_handle(&mut self, id: u32) -> Option<Held<H>> {
        let n = self.slot_mut(id)?;
        if n.is_free() || !n.handle {
            return None;
        }
        n.handle = false;
        if self.held_by_handle(id) {
            self.unlink_observers(id);
            Some(self.release(id))
        } else {
            None
        }
    }

    /// The current owner.
    pub fn owner(&self) -> u32 {
        self.owner
    }

    /// Sets the current owner; returns the previous one.
    pub fn set_owner(&mut self, owner: u32) -> u32 {
        std::mem::replace(&mut self.owner, owner)
    }

    /// Makes `owner` current for a run (or [`NONE`] if `owner` names a dead
    /// slot, so reusing that slot inside the run cannot adopt later children);
    /// returns the previous owner, to put back with [`Self::leave_owner`].
    pub fn enter_owner(&mut self, owner: u32) -> SavedOwner {
        let next = if !is_node(owner) || self.is_live_owner(owner) {
            owner
        } else {
            NONE
        };
        let previous = std::mem::replace(&mut self.owner, next);
        self.save(previous)
    }

    /// Puts back the owner [`Self::enter_owner`] saved: [`DISPOSED`] if it
    /// was disposed meanwhile (its slot may name another node now).
    pub fn leave_owner(&mut self, saved: SavedOwner) {
        self.owner = self.kept(saved, DISPOSED);
    }

    /// `id` with its generation and run token, to tell after a run whether
    /// its slot still holds that same execution ([`Self::kept`]).
    fn save(&self, id: u32) -> SavedOwner {
        let (generation, last_run) = self.slot(id).map_or((0, 0), |n| (n.generation, n.last_run));
        SavedOwner {
            id,
            generation,
            last_run,
        }
    }

    /// The node `saved` names, or `gone` if it was disposed or superseded by
    /// a newer run since it was saved.
    fn kept(&self, saved: SavedOwner, gone: u32) -> u32 {
        if !is_node(saved.id) {
            return saved.id;
        }
        match self.slot(saved.id) {
            Some(n)
                if n.is_live()
                    && n.generation == saved.generation
                    && n.last_run == saved.last_run =>
            {
                saved.id
            }
            _ => gone,
        }
    }

    /// The current listener (what reads track into).
    pub fn listener(&self) -> u32 {
        self.listener
    }

    /// Sets the current listener; returns the previous one.
    pub fn set_listener(&mut self, listener: u32) -> u32 {
        std::mem::replace(&mut self.listener, listener)
    }

    /// Makes `listener` current for a run; returns the previous listener,
    /// to put back with [`Self::leave_listener`].
    fn enter_listener(&mut self, listener: u32) -> SavedOwner {
        let previous = std::mem::replace(&mut self.listener, listener);
        self.save(previous)
    }

    /// Puts back the listener [`Self::enter_listener`] saved: [`NONE`] if
    /// it was disposed meanwhile. Its slot may hold another computation by
    /// then, which the rest of the disposed one's run would track into.
    fn leave_listener(&mut self, saved: SavedOwner) {
        self.listener = self.kept(saved, NONE);
    }

    /// Makes `id` the running computation; returns the previous one with its
    /// generation, to put back with [`Self::leave_running`].
    #[inline]
    fn enter_running(&mut self, id: u32) -> SlotRef {
        let previous = std::mem::replace(&mut self.running, id);
        let generation = self.slot(previous).map_or(0, |n| n.generation);
        SlotRef::new(previous, generation)
    }

    /// Puts back the running computation [`Self::enter_running`] saved:
    /// [`DISPOSED`] if it was disposed meanwhile.
    #[inline]
    fn leave_running(&mut self, saved: SlotRef) {
        self.running = if !is_node(saved.id) || self.is_live_slot(saved) {
            saved.id
        } else {
            DISPOSED
        };
    }

    /// Whether the innermost running computation was disposed while it ran.
    #[inline]
    pub(crate) fn running_disposed(&self) -> bool {
        self.running == DISPOSED
    }

    /// Whether a live owner owns what runs now.
    pub fn has_owner(&self) -> bool {
        self.is_live_owner(self.owner)
    }

    /// Whether node `id` is a live owner (not disposed).
    pub fn is_live_owner(&self, id: u32) -> bool {
        self.slot(id).is_some_and(Node::is_live)
    }

    /// Adds cleanup `f` to the current owner; gives it back without one
    /// (and under [`DISPOSED`], where the host runs it at once).
    pub fn on_cleanup(&mut self, f: H::Cleanup) -> Result<(), H::Cleanup> {
        let Some(n) = self.slot_mut(self.owner).filter(|n| n.is_live()) else {
            return Err(f);
        };
        n.cleanups.push(f);
        if !n.cleans {
            self.mark_cleans(self.owner);
        }
        Ok(())
    }

    /// Notes on node `id` and on the owners around it, which go with it,
    /// that a cleanup in there may read their values. An owner is marked for
    /// as long as it lives, so one that is marked has marked those around it.
    #[inline(never)]
    fn mark_cleans(&mut self, mut id: u32) {
        while let Some(n) = self.slot_mut(id) {
            if n.cleans {
                return;
            }
            n.cleans = true;
            // Nothing owns a root. What disposes it is the owner it goes
            // with, or a cleanup, whose owner that cleanup marked.
            id = if n.kind == Kind::Root {
                n.linked
            } else {
                n.owner
            };
        }
    }

    /// Marks every computation that runs, and the owners around each
    /// ([`Node::ran_around`]). As with [`Self::mark_cleans`] a mark stays, so
    /// the owners around a run are walked once in their life, and what has no
    /// mark holds no run. What has one may only have held a run before: an
    /// `exact` look marks all of them anew, for the first such owner that
    /// goes in a run. `false` where what runs around the innermost
    /// one is not known: a run does not put back what ran around it, so one
    /// that ran again inside its own run leads to what ran it then.
    #[cfg(any(panic = "abort", test))]
    #[inline(never)]
    fn mark_runs(&mut self, exact: bool) -> bool {
        if exact {
            if self.marks == u8::MAX {
                // Old marks would pass for new ones from here on.
                for n in &mut self.nodes {
                    n.ran_around = n.ran_around.min(1);
                }
                self.marks = 1;
            }
            self.marks += 1;
        }
        let mark = if exact { self.marks } else { 1 };
        let (mut run, mut token) = (self.running, u64::MAX);
        let mut innermost = 0;
        while run != NONE {
            // What runs around a run began before it. One that began later
            // ran again inside this one, or has a slot used again since.
            let Some(n) = self
                .slot(run)
                .filter(|n| n.last_run != 0 && n.last_run < token && n.is_computation())
            else {
                return false;
            };
            token = n.last_run;
            if innermost == 0 {
                innermost = token;
            }
            let next = n.linked;
            if n.ran_around < mark {
                self.mark_around(run, mark);
            }
            run = next;
        }
        // What runs around a run stays for as long as it lasts, and so do the
        // marks, also where one of those runs again inside it and the way
        // there is lost.
        self.marked_run = innermost;
        self.marked_exactly = exact;
        true
    }

    /// Whether [`Self::mark_runs`] marked what is around those that run now.
    #[cfg(any(panic = "abort", test))]
    fn knows_runs(&self) -> bool {
        self.slot(self.running)
            .is_some_and(|n| n.last_run == self.marked_run)
    }

    /// Marks node `id` and the owners around it, up to one that has `mark`.
    #[cfg(any(panic = "abort", test))]
    #[cold]
    #[inline(never)]
    fn mark_around(&mut self, mut id: u32, mark: u8) {
        while let Some(n) = self.slot_mut(id).filter(|n| n.ran_around < mark) {
            n.ran_around = mark;
            id = self.around(id);
        }
    }

    /// The owner around node `id`, for a root the first that it goes with
    /// ([`dispose_with`]). Any others keep their values for cleanups
    /// ([`Self::mark_cleans`]), so for a run too ([`free_kept_from`]).
    #[cfg(any(panic = "abort", test))]
    fn around(&self, id: u32) -> u32 {
        match self.slot(id) {
            Some(n) if n.kind == Kind::Root && n.linked != NONE => n.linked,
            _ => self.owner_of(id),
        }
    }

    /// Removes from owner `id` the first cleanup `matches` accepts, which
    /// then never runs: what it was to undo ended by itself.
    pub fn remove_cleanup(
        &mut self,
        id: u32,
        matches: impl Fn(&H::Cleanup) -> bool,
    ) -> Option<H::Cleanup> {
        let cleanups = &mut self.slot_mut(id)?.cleanups;
        let at = cleanups.iter().position(matches)?;
        Some(cleanups.remove(at))
    }

    /// The number of cleanups node `id` holds.
    #[cfg(test)]
    pub(crate) fn cleanup_count(&self, id: u32) -> usize {
        self.slot(id).map_or(0, |n| n.cleanups.len())
    }

    /// Whether a round is running (its end reports errors).
    pub fn in_round(&self) -> bool {
        self.updates.is_some()
    }

    /// Whether effects are being collected (a new user effect waits for
    /// them).
    pub fn collecting_effects(&self) -> bool {
        self.effects.is_some()
    }

    /// A round ended: the runaway count starts over.
    pub fn reset_runs(&mut self) {
        // A write made while the aborted round unwound can dirty another
        // computation after protection has already fired. Mark what is still
        // dirty once the round is over so those writes are recoverable too.
        if self.runs > MAX_RUNS {
            for n in &mut self.nodes {
                if n.is_computation() && n.is_live() && n.state != DirtyState::Clean {
                    n.orphaned = true;
                }
            }
        }
        self.runs = 0;
    }

    /// Queues user effect `id` after the render effects of the round.
    pub fn queue_effect(&mut self, id: u32) {
        match &mut self.effects {
            Some(q) => q.push(id),
            None => {
                let mut q = self.queue();
                q.push(id);
                self.effects = Some(q);
            }
        }
    }

    fn queue_update(&mut self, id: u32) {
        match &mut self.updates {
            Some(q) => q.push(id),
            None => {
                let mut q = self.queue();
                q.push(id);
                self.updates = Some(q);
            }
        }
    }

    /// An empty queue, from the spare ones when there is one.
    #[inline]
    fn queue(&mut self) -> Vec<u32> {
        self.spare.pop().unwrap_or_default()
    }

    /// Keeps queue `q` for a later round, unless it is large (a burst
    /// should not pin its room) or enough are kept already.
    ///
    /// `MAX_QUEUE` sits above the queue one write to a signal with a
    /// thousand observers fills, so steady fan-out reuses its queue instead
    /// of freeing and regrowing it on every write.
    #[inline]
    fn recycle(&mut self, q: Option<Vec<u32>>) {
        const MAX_QUEUE: usize = 4096;
        const MAX_SPARE: usize = 8;
        if let Some(mut q) = q
            && q.capacity() != 0
            && q.capacity() <= MAX_QUEUE
            && self.spare.len() < MAX_SPARE
        {
            q.clear();
            self.spare.push(q);
        }
    }

    /// Opens a new, empty `updates` queue, keeping the one it replaces.
    fn open_updates(&mut self) {
        let q = self.queue();
        let old = self.updates.replace(q);
        self.recycle(old);
    }

    /// Opens a new, empty `effects` queue, keeping the one it replaces.
    fn open_effects(&mut self) {
        let q = self.queue();
        let old = self.effects.replace(q);
        self.recycle(old);
    }

    /// Puts back the `updates` phase a nested round took
    /// (`run_top`, [`read`]), keeping the queue that round left.
    fn restore_updates(&mut self, saved: Option<Vec<u32>>) {
        let inner = std::mem::replace(&mut self.updates, saved);
        self.recycle(inner);
    }

    fn track(&mut self, id: u32) {
        let l = self.listener;
        if !is_node(l) {
            return;
        }
        // Only a live computation takes sources: it unlinks them before its
        // slot is freed (when it runs again or is disposed). One disposed
        // during its own run stays the listener until the run returns; one
        // disposed in a nested run is not put back (`leave_listener`), as
        // its slot may hold another node by then.
        let Some(n) = self.slot(l) else {
            return;
        };
        if !n.is_live() || !n.is_computation() {
            return;
        }
        // Repeated reads of the same source make one edge.
        if n.sources.last().is_some_and(|&(s, _)| s == id) {
            return;
        }
        let back = n.sources.len() as u32;
        let slot = self.nodes[id as usize].observers.len() as u32;
        self.nodes[l as usize].sources.push((id, slot));
        self.nodes[id as usize].observers.push((l, back));
    }

    fn unlink_sources(&mut self, id: u32) {
        while let Some((src, slot)) = self.nodes[id as usize].sources.pop() {
            let obs = &mut self.nodes[src as usize].observers;
            let Some(last) = obs.pop() else { continue };
            if (slot as usize) < obs.len() {
                obs[slot as usize] = last;
                self.nodes[last.0 as usize].sources[last.1 as usize].1 = slot;
            }
        }
    }

    #[inline]
    fn unlink_observers(&mut self, id: u32) {
        while let Some((o, slot)) = self.nodes[id as usize].observers.pop() {
            let srcs = &mut self.nodes[o as usize].sources;
            let Some(last) = srcs.pop() else { continue };
            if (slot as usize) < srcs.len() {
                srcs[slot as usize] = last;
                self.nodes[last.0 as usize].observers[last.1 as usize].1 = slot;
            }
        }
    }

    /// Keeps the signals owner `id` made next to one [`dispose_owned`] kept,
    /// as it does. Nothing runs in between, so the owner needs no look for
    /// each.
    #[inline(always)]
    fn keep_signals(&mut self, id: u32) {
        while let Some(&child) = self.nodes[id as usize].owned.last() {
            match self.slot(child.id) {
                Some(n)
                    if n.kind == Kind::Signal
                        && !n.handle
                        && n.is_live()
                        && n.generation == child.generation => {}
                _ => return,
            }
            self.unlink_observers(child.id);
            self.nodes[id as usize].owned.pop();
            self.kept.push(child);
        }
    }

    /// Frees slot `id`: what it held, to be freed by the caller once no
    /// borrow of the graph is live.
    #[inline(always)]
    fn release(&mut self, id: u32) -> Held<H> {
        let n = &mut self.nodes[id as usize];
        let cleanups = if n.cleanups.is_empty() {
            Vec::new()
        } else {
            std::mem::take(&mut n.cleanups)
        };
        let held = Held {
            value: std::mem::replace(&mut n.value, H::empty()),
            func: n.func.take(),
            equals: match std::mem::replace(&mut n.equals, Equals::Default) {
                Equals::Custom(e) => Some(e),
                _ => None,
            },
            cleanups,
            context: n.context.take(),
        };
        self.free_slot(id);
        held
    }

    /// [`Graph::release`] for a node that holds only its value.
    #[inline(always)]
    fn release_value(&mut self, id: u32) -> (H::Value, Equals<H::Equals>) {
        self.unlink_observers(id);
        let n = &mut self.nodes[id as usize];
        debug_assert!(n.func.is_none() && n.context.is_none() && n.cleanups.is_empty());
        debug_assert!(matches!(n.kind, Kind::Signal | Kind::Memo) && !n.accompanied);
        let value = std::mem::replace(&mut n.value, H::empty());
        let equals = std::mem::replace(&mut n.equals, Equals::Default);
        self.free[n.kind as usize].push(id);
        n.set_free();
        (value, equals)
    }

    /// Gives slot `id`, which holds nothing any more, back to the arena.
    #[inline]
    fn free_slot(&mut self, id: u32) {
        let n = &mut self.nodes[id as usize];
        self.free[n.kind as usize].push(id);
        n.set_free();
        if n.accompanied {
            self.leave_companions(id);
        }
    }

    /// Lets what goes with slot `id`, which is freed, stay. Apart, so the
    /// nodes without any do not pay for the look.
    #[cold]
    #[inline(never)]
    fn leave_companions(&mut self, id: u32) {
        self.nodes[id as usize].accompanied = false;
        self.companions.remove(&id);
    }

    /// Solid's `markDownstream`.
    fn mark_downstream(&mut self, id: u32) {
        if self.slot(id).is_none() {
            return;
        }
        let mut i = 0;
        while i < self.nodes[id as usize].observers.len() {
            let o = self.nodes[id as usize].observers[i].0;
            i += 1;
            let n = &self.nodes[o as usize];
            if n.is_disposed() {
                continue;
            }
            let clean = n.state == DirtyState::Clean;
            let orphaned = !clean && n.orphaned;
            let kind = n.kind;
            let observed = !n.observers.is_empty();
            if clean || orphaned {
                if clean {
                    self.nodes[o as usize].state = DirtyState::Pending;
                }
                if kind == Kind::Memo {
                    self.queue_update(o);
                } else {
                    self.queue_effect(o);
                }
                if orphaned {
                    self.nodes[o as usize].orphaned = false;
                }
                if observed {
                    self.mark_downstream(o);
                }
            }
        }
    }

    /// Frees every value the graph holds, for a teardown (no host code runs
    /// from here on but releasing).
    pub fn free_all(&mut self, h: H) {
        for n in &mut self.nodes {
            if n.is_free() {
                continue;
            }
            h.free(std::mem::replace(&mut n.value, H::empty()));
            if let Some(f) = n.func.take() {
                h.free_func(f);
            }
            if let Equals::Custom(e) = std::mem::replace(&mut n.equals, Equals::Default) {
                h.free_equals(e);
            }
            for f in n.cleanups.drain(..) {
                h.free_cleanup(f);
            }
            n.context = None;
            n.accompanied = false;
            n.set_free();
        }
        self.companions.clear();
        self.edits.clear();
        #[cfg(any(panic = "abort", test))]
        {
            self.let_go.clear();
            self.gone_runs = None;
        }
    }

    /// Makes live root `root` go with live owner `owner` ([`dispose_with`]).
    fn add_companion(&mut self, root: u32, owner: u32) {
        if !self.is_live_owner(root) || !self.is_live_owner(owner) || root == owner {
            return;
        }
        let entry = SlotRef::new(root, self.nodes[root as usize].generation);
        let n = &mut self.nodes[root as usize];
        let first = n.linked == NONE;
        #[cfg(any(panic = "abort", test))]
        let ran_around = n.ran_around;
        if first {
            n.linked = owner;
        }
        // `linked` names the first owner only, for a cleanup the root gets
        // later: any other is marked now.
        if n.cleans || !first {
            self.mark_cleans(owner);
        }
        #[cfg(any(panic = "abort", test))]
        if ran_around != 0 {
            self.mark_around(owner, 1);
            self.marked_exactly = false;
        }
        self.nodes[owner as usize].accompanied = true;
        let list = self.companions.entry(owner).or_default();
        // Those that went on their own are dropped as the list grows.
        if list.len() == list.capacity() {
            let nodes = &self.nodes;
            list.retain(|entry| {
                nodes
                    .get(entry.id as usize)
                    .is_some_and(|n| n.is_live() && n.generation == entry.generation)
            });
        }
        list.push(entry);
    }

    /// The user typed into `input`, over the text its `bindings` give. A
    /// write that leaves a value as it was runs nothing again, so the graph
    /// alone would never tell the input to go back to that text. From now on
    /// it does ([`Self::take_rewritten`]) once something a binding reads is
    /// written, whatever is written, or the binding runs again and gives the
    /// same text. A run that gives another one ends the watch: that text
    /// goes to the input as any change does.
    ///
    /// An input nothing is written for keeps what the user typed: the app may
    /// take the edit later, or never.
    pub fn edited(&mut self, input: u32, bindings: &[TextBinding]) {
        // What was written before this edit was written without it: the
        // watch of the edit before starts over. Those of bindings that went
        // go too.
        let mut edits = std::mem::take(&mut self.edits);
        edits.retain(|e| e.input != input && self.is_live_slot(e.binding.slot()));
        let answered = bindings.iter().filter(|b| self.is_answered(b));
        edits.extend(answered.map(|&binding| Edit {
            input,
            binding,
            written: false,
        }));
        self.edits = edits;
    }

    /// Whether a write can be told to be for the text of `binding`: not when
    /// it reads nothing, nor when it reads for other props too
    /// ([`shared_reads`]). What the user typed is then left as it is.
    fn is_answered(&self, binding: &TextBinding) -> bool {
        self.is_live_slot(binding.slot())
            && self
                .slot(binding.id)
                .is_some_and(|n| !n.sources.is_empty() && !n.shares_reads)
    }

    /// `binding` gives `input` its text in place of one that went, as a
    /// spread makes the binding again on each of its runs. An edit over the
    /// old one's text is over the new one's when that is the `same`; another
    /// text has replaced what the user typed.
    pub fn rebound(&mut self, input: u32, binding: TextBinding, same: bool) {
        if self.edits.is_empty() {
            return;
        }
        let answered = self.is_answered(&binding);
        let mut edits = std::mem::take(&mut self.edits);
        edits.retain_mut(|e| {
            if e.input != input || self.is_live_slot(e.binding.slot()) {
                return true;
            }
            e.binding = binding;
            same && (e.written || answered)
        });
        self.edits = edits;
    }

    /// Whether `binding` still gives a text.
    pub fn is_bound(&self, binding: TextBinding) -> bool {
        self.is_live_slot(binding.slot())
    }

    /// Computation `slot`, which was to run again, goes before it did (the
    /// spread that owns it runs again first): what it reads was written all
    /// the same.
    #[cold]
    fn gone_unrun(&mut self, slot: SlotRef) {
        let Some(i) = self.edits.iter().position(|e| e.binding.slot() == slot) else {
            return;
        };
        if self.reads(slot.id, |_, n| n.state == DirtyState::Stale) {
            self.edits[i].written = true;
        }
    }

    /// Whether some input is watched ([`Self::edited`]).
    pub fn has_edits(&self) -> bool {
        !self.edits.is_empty()
    }

    /// Whether [`Self::take_rewritten`] has inputs to give.
    pub fn has_rewritten(&self) -> bool {
        self.edits.iter().any(|e| e.written)
    }

    /// The inputs that go back from what the user typed to what their
    /// bindings give ([`Self::edited`]), each with its binding. Each is given
    /// once.
    pub fn take_rewritten(&mut self) -> Vec<(u32, TextBinding)> {
        if !self.has_rewritten() {
            return Vec::new();
        }
        let (written, waiting): (Vec<_>, _) = std::mem::take(&mut self.edits)
            .into_iter()
            .partition(|e| e.written);
        self.edits = waiting;
        written
            .into_iter()
            .filter(|e| self.is_live_slot(e.binding.slot()))
            .map(|e| (e.input, e.binding))
            .collect()
    }

    /// Effect `effect` writes signal `id` what it reads, whenever that
    /// changes: a component's own signal of a prop its parent bound. What
    /// reads the signal reads, through it, what the effect reads.
    pub(crate) fn set_copied_by(&mut self, id: u32, effect: u32) {
        if let Some(n) = self.slot_mut(id)
            && !n.is_free()
        {
            n.linked = effect;
        }
    }

    /// Whether `is` holds for computation `from` or for a node it reads,
    /// directly or through what it reads. A computation that reads for other
    /// props too ([`shared_reads`]) is not looked at, nor what it reads.
    fn reads(&self, from: u32, is: impl Fn(u32, &Node<H>) -> bool) -> bool {
        let mut seen = rustc_hash::FxHashSet::default();
        let mut stack = vec![from];
        while let Some(at) = stack.pop() {
            let Some(n) = self.slot(at) else {
                continue;
            };
            if n.shares_reads {
                continue;
            }
            if is(at, n) {
                return true;
            }
            for &(source, _) in &n.sources {
                let Some(s) = self.slot(source) else {
                    continue;
                };
                let through = if s.is_computation() {
                    source
                } else if is(source, s) {
                    return true;
                } else {
                    s.linked
                };
                if is_node(through) && seen.insert(through) {
                    stack.push(through);
                }
            }
        }
        false
    }
}

/// Empties a freed slot's list for its next node, letting a large room go
/// (one huge former node should not pin it in a slot reused by small ones).
fn reuse_list<T>(v: &mut Vec<T>) {
    const KEEP: usize = 64;
    // Nearly always so, and to clear a list of cleanups is a call.
    if !v.is_empty() {
        v.clear();
    }
    if v.capacity() > KEEP {
        v.shrink_to(KEEP);
    }
}

/// Lets `v`'s room go when it is more than twice what it holds (and more
/// than a small arena's), keeping a quarter more for growth. In line: a call
/// made [`free_kept_from`] slower for rows that go.
#[inline(always)]
fn shrink_spare<T>(v: &mut Vec<T>) {
    const SMALL: usize = 1024;
    if v.capacity() > SMALL && v.capacity() > 2 * v.len() {
        v.shrink_to((v.len() + v.len() / 4).max(SMALL));
    }
}

/// The graph of `h`, for one short borrow.
#[inline]
fn g<'a, H: Host>(h: H) -> &'a mut Graph<H> {
    // SAFETY: every borrow in this module is short and ends before the next
    // call into the host, as `Host`'s contract requires.
    unsafe { h.graph() }
}

/// Solid's `runUpdates`: runs `f`, then the queued computations and
/// effects (unless a round is running already: they join it). `init` (a
/// root, `runWithOwner`): what `f` makes runs at once rather than queued;
/// only effects wait for the end.
pub fn run_updates<H: Host, R>(h: H, init: bool, f: impl FnOnce() -> R) -> R {
    let Some(wait) = begin_updates(h, init) else {
        return f();
    };
    let r = f();
    end_updates(h, wait);
    r
}

/// The start of a [`run_updates`] round, out of line so the generic
/// function is little more than its closure (one per closure, hundreds in
/// all): `None` inside a running round, else whether the effects wait for
/// an outer round.
#[inline(never)]
pub(crate) fn begin_updates<H: Host>(h: H, init: bool) -> Option<bool> {
    let graph = g(h);
    if graph.updates.is_some() {
        return None;
    }
    if !init {
        graph.open_updates();
    }
    let wait = if graph.effects.is_some() {
        true
    } else {
        graph.open_effects();
        false
    };
    graph.exec += 1;
    Some(wait)
}

/// The end of a [`run_updates`] round.
#[inline(never)]
pub(crate) fn end_updates<H: Host>(h: H, wait: bool) {
    complete_updates(h, wait);
    if !wait {
        // The round ended: the runaway count starts over. The JS host also
        // resets it when a call returns; Rust components make no such call.
        let graph = g(h);
        graph.reset_runs();
        #[cfg(any(panic = "abort", test))]
        if !graph.let_go.is_empty() {
            free_let_go(h);
        }
    }
}

/// Solid's `completeUpdates`. Solid runs the effects in a new round, whose
/// end runs the effects that round queued, and so on: here that recursion
/// is a loop (the same order), so an effect that keeps changing what it
/// reads ends in the runaway error, not in a stack overflow.
fn complete_updates<H: Host>(h: H, wait: bool) {
    if g(h).holds {
        return apart(h, || complete_updates(h, wait));
    }
    let mut graph = run_queued_updates(h);
    if wait {
        return;
    }
    loop {
        let effects = graph.effects.take().unwrap_or_default();
        if effects.is_empty() {
            graph.recycle(Some(effects));
            break;
        }
        // `run_updates(false, || run_effects(..))` at the end of a round:
        // no round runs, and the effects were taken.
        graph.open_updates();
        graph.open_effects();
        graph.exec += 1;
        run_effects(h, &effects);
        g(h).recycle(Some(effects));
        graph = run_queued_updates(h);
    }
}

/// Runs the computations queued in the round, and ends it. Returns the graph,
/// which the caller goes on with: to look it up again costs an empty batch
/// more than all else here.
fn run_queued_updates<'a, H: Host>(h: H) -> &'a mut Graph<H> {
    let mut i = 0;
    let mut graph = g(h);
    while let Some(next) = graph.updates.as_ref().and_then(|q| q.get(i).copied()) {
        i += 1;
        let runs = count_run(h);
        if runs {
            run_queued(h, next);
        }
        graph = g(h);
        if !runs {
            break;
        }
    }
    let q = graph.updates.take();
    graph.recycle(q);
    graph
}

/// Runs `f`, which runs computations again, for a cleanup that wrote or read
/// something: they do not go with the owner being cleaned around it. What
/// one made before is freed before it runs, not once that owner is clean
/// ([`Graph::holds`]). So is what they dispose, also an owner around the one
/// being cleaned: the cleanups still to run there do not find its values.
#[cold]
#[inline(never)]
fn apart<H: Host, R>(h: H, f: impl FnOnce() -> R) -> R {
    struct Again<H: Host>(H);
    impl<H: Host> Drop for Again<H> {
        fn drop(&mut self) {
            g(self.0).holds = true;
        }
    }
    g(h).holds = false;
    let _again = Again(h);
    f()
}

/// Counts a run; false (with an error) once a flush runs away.
fn count_run<H: Host>(h: H) -> bool {
    let graph = g(h);
    graph.runs += 1;
    if graph.runs <= MAX_RUNS {
        return true;
    }
    graph.open_updates();
    // Keep collecting effects: `effects` is also how a nested memo read
    // knows that an outer round exists. If it became `None`, that read would
    // end as the outermost round, reset `runs`, and let the aborted flush
    // resume. Effects made after the abort run at once instead of joining a
    // queue this round discards.
    graph.open_effects();
    if graph.runs == MAX_RUNS + 1 {
        h.runaway();
    }
    false
}

/// Solid's `runEffects` with user effects after the render effects.
fn run_effects<H: Host>(h: H, effects: &[u32]) {
    for user in [false, true] {
        for &e in effects {
            let kind = g(h).kind(e);
            if (kind == Kind::UserEffect) == user && count_run(h) {
                run_queued(h, e);
            }
        }
    }
}

/// Settles list structure before queued work, not on direct memo updates.
/// A running handler or effect may remove its own row and still read its
/// memos before the queued structural update retires it.
fn run_queued<H: Host>(h: H, id: u32) {
    let graph = g(h);
    let Some(node) = graph.slot(id) else {
        return;
    };
    // It was read, and so ran, before its turn.
    if node.state == DirtyState::Clean {
        return;
    }
    let before = node.prerequisite;
    // Without one, as nearly always, `run_top` looks whether it is to run.
    if before != NO_SLOT {
        if !node.is_live() || !node.is_computation() {
            return;
        }
        let slot = SlotRef::new(id, node.generation);
        let last_run = node.last_run;
        settle_prerequisite(h, before);
        let graph = g(h);
        // Settling structure may retire/reuse this slot or run it already.
        if !graph.is_live_slot(slot) || graph.nodes[id as usize].last_run != last_run {
            return;
        }
    }
    run_top(h, id);
}

/// Solid's `runTop`: updates the node, its stale owners first.
fn run_top<H: Host>(h: H, id: u32) {
    let graph = g(h);
    let Some(node) = graph.slot(id) else {
        return;
    };
    if node.state == DirtyState::Clean || !node.is_live() || !node.is_computation() {
        return;
    }
    if node.state == DirtyState::Pending {
        return look_upstream(h, id, NONE);
    }
    let exec = graph.exec;
    // Owners needing an update run outermost first, then the node itself.
    // Usually none needs one, and the empty list allocates nothing.
    let mut ancestors = Vec::new();
    let mut at = graph.owner_of(id);
    while is_node(at) {
        let Some(n) = graph.slot(at) else {
            break;
        };
        if n.updated_at >= exec {
            break;
        }
        if n.state != DirtyState::Clean && n.is_computation() {
            ancestors.push(at);
        }
        at = graph.owner_of(at);
    }
    for node in ancestors.into_iter().rev().chain(std::iter::once(id)) {
        let Some(n) = g(h).slot(node) else {
            continue;
        };
        // A parked one waits for a read, also when it was queued before.
        if !n.is_live() || n.parked {
            continue;
        }
        if n.state == DirtyState::Stale {
            update_computation(h, node);
        } else if n.state == DirtyState::Pending {
            let updates = g(h).updates.take();
            run_updates(h, false, || look_upstream(h, node, id));
            g(h).restore_updates(updates);
        }
    }
}

/// Solid's `lookUpstream`: brings the stale memos `id` reads up to date.
fn look_upstream<H: Host>(h: H, id: u32, ignore: u32) {
    let Some(n) = g(h).slot_mut(id) else {
        return;
    };
    if n.is_free() {
        return;
    }
    n.state = DirtyState::Clean;
    n.orphaned = false;
    let slot = SlotRef::new(id, n.generation);
    let mut i = 0;
    loop {
        let graph = g(h);
        // A source's run let the node go (its slot may hold another).
        if !graph.has_slot(slot) {
            break;
        }
        let Some(&(source, _)) = graph.nodes[id as usize].sources.get(i) else {
            break;
        };
        i += 1;
        let Some(s) = graph.slot(source) else {
            continue;
        };
        if s.kind != Kind::Memo {
            continue;
        }
        if s.state == DirtyState::Stale {
            if source != ignore && s.updated_at < graph.exec {
                run_top(h, source);
            }
        } else if s.state == DirtyState::Pending {
            look_upstream(h, source, ignore);
        }
    }
}

/// Solid's `updateComputation`: cleans the node and runs it again.
pub fn update_computation<H: Host>(h: H, id: u32) {
    let slot = {
        let Some(n) = g(h).slot_mut(id) else {
            return;
        };
        if !n.is_live() {
            return;
        }
        let slot = SlotRef::new(id, n.generation);
        n.clear_failed();
        n.orphaned = false;
        n.parked = false;
        slot
    };
    clean_node(h, id);
    // A cleanup let the node go: nothing runs in its slot.
    let graph = g(h);
    if !graph.is_live_slot(slot) {
        return;
    }
    let exec = graph.exec;
    run_computation(h, id, exec);
}

/// Outer lists first, even when the inner list's own rows are unchanged:
/// its cell may be about to disappear with an outer row. Each prerequisite
/// was made outside the cells it precedes, so this chain is acyclic.
fn settle_prerequisite<H: Host>(h: H, before: SlotRef) {
    let graph = g(h);
    if !graph.is_live_slot(before) {
        return;
    }
    let outer = graph.nodes[before.id as usize].prerequisite;
    if outer != NO_SLOT {
        settle_prerequisite(h, outer);
    }
    let graph = g(h);
    if graph.is_live_slot(before) && graph.outdated(before.id) {
        let value = untracked(h, || read(h, before.id));
        h.free(value);
    }
}

/// Solid's `runComputation`.
fn run_computation<H: Host>(h: H, id: u32, time: u64) {
    let graph = g(h);
    let Some(n) = graph.slot(id) else {
        return;
    };
    let Some(func) = n.func.as_ref().map(|f| h.dup_func(f)) else {
        return;
    };
    let prev = h.dup(&n.value);
    let slot = SlotRef::new(id, n.generation);
    // Save the previous listener/owner before advancing `last_run` so a
    // re-entrant run of `id` captures the outer run's token and restores
    // `NONE`/`DISPOSED` when it returns.
    let listener = graph.enter_listener(id);
    let owner = graph.enter_owner(id);
    let running = graph.enter_running(id);
    graph.run_seq += 1;
    let run = graph.run_seq;
    let n = &mut graph.nodes[id as usize];
    n.clear_failed();
    n.last_run = run;
    #[cfg(any(panic = "abort", test))]
    {
        n.linked = running.id;
    }
    let result = h.call(&func, prev);
    h.free_func(func);
    let graph = g(h);
    graph.leave_listener(listener);
    graph.leave_owner(owner);
    graph.leave_running(running);
    // The run let the node go (its owner was disposed: a list letting a
    // cell's content go) and its slot was freed, maybe made another node
    // since: the result is no one's.
    // If this slot was made another node (or compacted away) OR a newer
    // re-entrant execution of this same node already started while `h.call`
    // was on the stack, discard this stale run's outcome without touching its
    // value, `failed`, or `owned`. A slot made another node starts with no
    // run, and no two runs share a token, so `last_run` tells both. A slot
    // that is only free still has the token: both ways on below look for that.
    if graph.slot(id).is_none_or(|n| n.last_run != run) {
        if let Some(next) = result {
            h.free(next);
        }
        return;
    }
    let Some(next) = result else {
        if graph.nodes[id as usize].is_free() {
            return;
        }
        // Keep `state == DirtyState::Clean` so dependency writes and
        // `mark_downstream` still propagate through this memo normally;
        // `failed` separately tells direct reads to retry.
        let is_memo = graph.nodes[id as usize].kind == Kind::Memo;
        if is_memo {
            let n = &mut graph.nodes[id as usize];
            let (owned, cleans) = (std::mem::take(&mut n.owned), n.cleans);
            let last = (!graph.holds).then(|| Holding::new(h, graph));
            graph.holds |= cleans;
            for c in owned.into_iter().rev() {
                dispose_owned(h, c, g(h).holds);
            }
            free_kept(last);
        }
        let graph = g(h);
        if !graph.has_slot(slot) {
            return;
        }
        let n = &mut graph.nodes[id as usize];
        // Only publish failure if no newer execution of this node has run
        // during child rollback (e.g. a cleanup writing a signal and reading it).
        if n.last_run == run {
            if is_memo && n.is_live() {
                n.failed = true;
            }
            n.updated_at = time;
        }
        return;
    };
    let n = &mut graph.nodes[id as usize];
    if !n.is_live() {
        // Disposed while running (its owner re-ran), its slot maybe free.
        #[cfg(any(panic = "abort", test))]
        return ended_disposed(h, id, time, next);
        #[cfg(not(any(panic = "abort", test)))]
        {
            h.free(next);
            return;
        }
    }
    if n.updated_at <= time {
        let first = n.updated_at == 0;
        let notify = !first && n.kind == Kind::Memo;
        n.clear_failed();
        n.updated_at = time;
        if notify {
            if !graph.edits.is_empty() {
                note_run(h, id, &next);
            }
            write(h, id, next);
        } else if first || graph.edits.is_empty() {
            // Every effect's run ends here: the node in hand is not looked
            // up again (`bench_reactive_updates`).
            let old = std::mem::replace(&mut n.value, next);
            h.free(old);
        } else {
            note_run(h, id, &next);
            let old = std::mem::replace(&mut g(h).nodes[id as usize].value, next);
            h.free(old);
        }
    } else {
        h.free(next);
    }
}

/// Computation `id` ran and gives `next`. When it is the binding of an input
/// the user typed into ([`Graph::edited`]): the same text again puts the
/// input back to it, another one has replaced what was typed.
#[cold]
#[inline(never)]
fn note_run<H: Host>(h: H, id: u32, next: &H::Value) {
    let at = |graph: &Graph<H>| {
        graph
            .edits
            .iter()
            .position(|e| e.binding.id == id && graph.is_live_slot(e.binding.slot()))
    };
    if at(g(h)).is_none() {
        return;
    }
    let same = !changed(h, id, next);
    // Looked up again: the comparison is the host's.
    let graph = g(h);
    let Some(i) = at(graph) else {
        return;
    };
    if same {
        graph.edits[i].written = true;
    } else {
        graph.edits.remove(i);
    }
}

/// Node `id` was written what it held already, which runs nothing again.
#[inline]
pub(crate) fn equal_write<H: Host>(h: H, id: u32) {
    if !g(h).edits.is_empty() {
        note_equal_write(h, id);
    }
}

/// [`equal_write`] while the user has typed over some binding's text: the
/// inputs whose bindings follow node `id` go back to it.
#[cold]
#[inline(never)]
fn note_equal_write<H: Host>(h: H, id: u32) {
    let graph = g(h);
    for i in 0..graph.edits.len() {
        let Edit {
            binding, written, ..
        } = graph.edits[i];
        if !written
            && graph.is_live_slot(binding.slot())
            && graph.reads(binding.id, |at, _| at == id)
        {
            graph.edits[i].written = true;
        }
    }
}

/// Whether `next` counts as a change from node `id`'s value.
fn changed<H: Host>(h: H, id: u32, next: &H::Value) -> bool {
    let Some(n) = g(h).slot(id) else {
        return false;
    };
    if n.is_free() {
        return false;
    }
    match &n.equals {
        Equals::Default => !h.same(&n.value, next),
        Equals::Never => true,
        Equals::Truthiness => h.truthy(&n.value) != h.truthy(next),
        Equals::Custom(e) => {
            let slot = SlotRef::new(id, n.generation);
            let (e, prev) = (h.dup_equals(e), h.dup(&n.value));
            let changed = h.custom_changed(&e, prev, next);
            h.free_equals(e);
            // The comparison may dispose the node and reuse its slot.
            changed && g(h).is_live_slot(slot)
        }
    }
}

/// Solid's `writeSignal`: takes `next` (owned).
pub fn write<H: Host>(h: H, id: u32, next: H::Value) {
    #[cfg(debug_assertions)]
    warn_write(h, id, None);
    if !changed(h, id, &next) {
        h.free(next);
        equal_write(h, id);
        return;
    }
    let (old, observed) = {
        let graph = g(h);
        let old = graph.replace_value(id, next);
        let observed = graph.observed_generation(id);
        (old, observed)
    };
    h.free(old);
    if let Some(generation) = observed {
        notify_after_write(h, id, generation);
    }
}

/// Notifies observers of `id` once its new value is in the graph and its old
/// value has been released, if the node of `generation` is still live.
#[inline(never)]
pub(crate) fn notify_after_write<H: Host>(h: H, id: u32, generation: u32) {
    if g(h).is_live_slot(SlotRef::new(id, generation)) {
        notify_observers(h, id);
    }
}

fn notify_observers<H: Host>(h: H, id: u32) {
    run_updates(h, false, || {
        let graph = g(h);
        if graph.slot(id).is_none() {
            return;
        }
        let mut i = 0;
        while i < graph.nodes[id as usize].observers.len() {
            let o = graph.nodes[id as usize].observers[i].0;
            i += 1;
            if graph.nodes[o as usize].is_disposed() {
                continue;
            }
            let n = &graph.nodes[o as usize];
            let clean = n.state == DirtyState::Clean;
            let orphaned = !clean && n.orphaned;
            let kind = n.kind;
            let observed = !n.observers.is_empty();
            if clean || orphaned {
                if kind == Kind::Memo {
                    graph.queue_update(o);
                } else {
                    graph.queue_effect(o);
                }
                if orphaned {
                    graph.nodes[o as usize].orphaned = false;
                }
                if observed {
                    graph.mark_downstream(o);
                }
            }
            graph.nodes[o as usize].state = DirtyState::Stale;
        }
    });
}

/// Solid's `readSignal`: brings a memo up to date, tracks, and returns
/// another reference to the value.
pub fn read<H: Host>(h: H, id: u32) -> H::Value {
    let graph = g(h);
    let Some(n) = graph.slot(id) else {
        return H::empty();
    };
    if n.is_live() {
        if n.kind == Kind::Memo && (n.state != DirtyState::Clean || n.has_failed()) {
            if graph.holds {
                return apart(h, || read(h, id));
            }
            let (slot, stale_or_failed, last) = (
                SlotRef::new(id, n.generation),
                n.state == DirtyState::Stale || n.has_failed(),
                h.dup(&n.value),
            );
            if stale_or_failed {
                update_computation(h, id);
            } else {
                let updates = g(h).updates.take();
                run_updates(h, false, || look_upstream(h, id, NONE));
                g(h).restore_updates(updates);
            }
            // Bringing it up to date let the memo go (what it read disposed its
            // owner, as a list lets a cell's content go) and freed its slot,
            // which another node may hold by now: the reader gets the memo's
            // last value, as a disposed memo keeps it, and nothing to track.
            let graph = g(h);
            if !graph.has_slot(slot) {
                return last;
            }
            if graph.nodes[id as usize].is_live() {
                graph.track(id);
            }
            let result = h.dup(&graph.nodes[id as usize].value);
            // Release `last` only after tracking and duplicating the new value so
            // re-entrant disposal/compaction in `Host::free` cannot invalidate `id`.
            h.free(last);
            return result;
        }
        graph.track(id);
        return h.dup(&graph.nodes[id as usize].value);
    }
    if n.is_free() {
        return H::empty();
    }
    h.dup(&n.value)
}

/// Solid's `cleanNode`: unlinks the node's sources, disposes what it owns
/// and runs its cleanups. Those, and the cleanups of what it owns, still read
/// the values it owns: signals (a host's that are owned,
/// [`Graph::owned_signal`]) go after them, and a memo, disposed before them,
/// keeps its last value until then, as one a handle names does.
///
/// When it goes with another owner, its values stay until that one is clean
/// ([`Graph::holds`]): a cleanup elsewhere in there may still use them. A
/// component's view goes with the run that made it, so one in a `when` among
/// the children of a group goes after the group, whose signals it may write.
#[inline]
fn clean_node<H: Host>(h: H, id: u32) {
    let graph = g(h);
    if graph.slot(id).is_none_or(Node::is_free) {
        return;
    }
    graph.unlink_sources(id);
    let n = &mut graph.nodes[id as usize];
    if n.owned.is_empty() && n.cleanups.is_empty() && !n.accompanied {
        n.state = DirtyState::Clean;
        return;
    }
    // It runs again. One that goes is not live by now.
    #[cfg(any(panic = "abort", test))]
    if n.is_live() {
        return clean_to_run(h, id);
    }
    clean_owner(h, id);
}

/// [`clean_owner`] for a computation that runs again, maybe inside another
/// run, which it may have made. Apart, so the rows that go do not pay for it.
#[cfg(any(panic = "abort", test))]
#[inline(never)]
fn clean_to_run<H: Host>(h: H, id: u32) {
    let graph = g(h);
    let n = &graph.nodes[id as usize];
    let (generation, owns) = (n.generation, !n.owned.is_empty() || n.accompanied);
    if graph.running != NONE
        && owns
        && !graph.holds
        && matches!(goes(graph, id, generation), Goes::DuringRun)
    {
        return clean_for_run(h, id);
    }
    clean_owner(h, id);
}

/// The rest of [`clean_node`], for a node that may own something or have
/// cleanups. Apart, so the many that do not pay nothing for it.
#[inline(never)]
fn clean_owner<H: Host>(h: H, id: u32) {
    let graph = g(h);
    let n = &graph.nodes[id as usize];
    let slot = SlotRef::new(id, n.generation);
    // Inside another owner that has cleanups to run, the values stay for
    // those too: it frees them. There are none with cleanups alone, as an
    // effect that runs again often has.
    let owns = !n.owned.is_empty() || n.accompanied;
    let mut last = (owns && !graph.holds).then(|| Holding::new(h, graph));
    if owns {
        graph.holds |= n.cleans;
    }
    if n.accompanied {
        dispose_companions(h, id);
    }
    // What runs here may let the node go (a cleanup disposing its owner),
    // and its slot may hold another node by the next step: that node's
    // children and cleanups are not this one's. A child that is still to go
    // may run again meanwhile and get its first cleanup, so `cleans` is read
    // for each.
    while let Some(n) = g(h)
        .slot_mut(id)
        .filter(|n| !n.is_free() && n.generation == slot.generation)
    {
        if let Some(child) = n.owned.pop() {
            let cleans = n.cleans;
            let graph = g(h);
            if cleans && !graph.holds {
                // A cleanup may have made the first one just now.
                if last.is_none() {
                    last = Some(Holding::new(h, graph));
                }
                graph.holds = true;
            }
            if dispose_owned(h, child, graph.holds) {
                g(h).keep_signals(id);
            }
        } else if let Some(f) = n.cleanups.pop() {
            h.run_cleanup(f);
        } else {
            n.state = DirtyState::Clean;
            break;
        }
    }
    free_kept(last);
}

/// The outermost owner is being cleaned. Ends [`Graph::holds`], also when a
/// value panics as it is dropped.
struct Holding<H: Host> {
    host: H,
    /// How many [`Graph::kept`] held before.
    from: usize,
}

impl<H: Host> Holding<H> {
    #[inline]
    fn new(host: H, graph: &Graph<H>) -> Self {
        let from = graph.kept.len();
        Self { host, from }
    }
}

impl<H: Host> Drop for Holding<H> {
    fn drop(&mut self) {
        g(self.host).holds = false;
    }
}

/// Disposes `child` for its owner. With `holds`, cleanups that may read the
/// owner's values run after this: a value stays in [`Graph::kept`] until
/// [`free_kept`]. In line in both callers: a call for each value would cost a
/// row's unmount more than the rest of what is done here. Returns whether it
/// kept a signal, and so ran nothing: [`Graph::keep_signals`] may follow.
#[inline(always)]
fn dispose_owned<H: Host>(h: H, child: SlotRef, holds: bool) -> bool {
    let graph = g(h);
    let Some(n) = graph.slot_mut(child.id) else {
        return false;
    };
    if !n.is_live() || n.generation != child.generation {
        return false;
    }
    match n.kind {
        // Nothing to clean: a signal has no sources, children or cleanups.
        Kind::Signal if !n.handle => {
            if holds {
                // Unlinked now, as a disposed memo is: what reads it outside
                // would run after the round, when it is gone.
                graph.unlink_observers(child.id);
                graph.kept.push(child);
            } else {
                free_value(h, child.id);
            }
            return holds;
        }
        // One whose last run failed may hold no value to keep.
        Kind::Memo if holds && !n.handle && !n.has_failed() => {
            n.handle = true;
            graph.kept.push(child);
        }
        _ => {}
    }
    dispose(h, child.id);
    false
}

/// Ends `last` and frees the values [`dispose_owned`] kept since it began.
/// Without one they stay for the owner around.
#[inline]
fn free_kept<H: Host>(last: Option<Holding<H>>) {
    let Some(last) = last else { return };
    let Holding { host: h, from } = last;
    // Not dropped, for one borrow instead of two.
    std::mem::forget(last);
    let graph = g(h);
    if graph.holds {
        graph.holds = false;
        if graph.kept.len() > from {
            free_kept_from(h, from);
        }
    }
}

/// The rest of [`free_kept`]. Apart, so an owner that kept nothing does not
/// pay for the loop.
#[inline(never)]
fn free_kept_from<H: Host>(h: H, from: usize) {
    let mut graph = g(h);
    // A cleanup let a run go that goes on, and may read these too.
    #[cfg(any(panic = "abort", test))]
    if !graph.let_go.is_empty() && graph.running != NONE {
        return leave_kept_from(h, from);
    }
    for at in from..graph.kept.len() {
        let value = graph.kept[at];
        if graph.has_slot(value) {
            // As [`free_value`], in line: a call for each value would cost
            // more than freeing them one by one did.
            let (value, equals) = graph.release_value(value.id);
            h.free(value);
            if let Equals::Custom(equals) = equals {
                h.free_equals(equals);
            }
            graph = g(h);
        }
    }
    graph.kept.truncate(from);
    // A large tree that went should not pin its room.
    shrink_spare(&mut graph.kept);
}

/// Leaves what was kept since `from` to the end of the round.
#[cfg(any(panic = "abort", test))]
#[cold]
#[inline(never)]
fn leave_kept_from<H: Host>(h: H, from: usize) {
    let graph = g(h);
    graph.let_go.extend(graph.kept.drain(from..));
}

/// Disposes the roots that go with owner `id`, the last added first. They go
/// before what it made, which their cleanups still find.
#[cold]
fn dispose_companions<H: Host>(h: H, id: u32) {
    let graph = g(h);
    graph.nodes[id as usize].accompanied = false;
    let companions = graph.companions.remove(&id).unwrap_or_default();
    for companion in companions.into_iter().rev() {
        if g(h).is_live_slot(companion) {
            #[cfg(any(panic = "abort", test))]
            if matches!(
                goes(g(h), companion.id, companion.generation),
                Goes::DuringRun
            ) {
                dispose_during_run(h, companion.id);
                continue;
            }
            dispose(h, companion.id);
        }
    }
}

/// Frees node `id`, which holds only its value: a signal, or a memo that is
/// disposed already. [`dispose`] without what neither needs.
fn free_value<H: Host>(h: H, id: u32) {
    let (value, equals) = g(h).release_value(id);
    h.free(value);
    if let Equals::Custom(equals) = equals {
        h.free_equals(equals);
    }
}

/// Disposes node `id`: cleans it, unlinks it and frees it (a node named by
/// a handle keeps its value until the handle goes).
pub fn dispose<H: Host>(h: H, id: u32) {
    let graph = g(h);
    let Some(n) = graph.slot_mut(id) else {
        return;
    };
    if !n.is_live() {
        return;
    }
    // Disposed before it is cleaned: what runs meanwhile (what it owns
    // going, its cleanups, a flush they start) neither tracks into it, runs
    // it again nor disposes it again. Each would leave links to its slot
    // once the slot is freed, or free the slot twice.
    let slot = SlotRef::new(id, n.generation);
    let to_run = n.state != DirtyState::Clean;
    n.lifecycle = Lifecycle::Disposing;
    if to_run && !graph.edits.is_empty() {
        graph.gone_unrun(slot);
    }
    // Code running under it goes on under no owner it could reuse the slot
    // of: what it makes from now on goes at once (its cleanups' too).
    if graph.owner == id {
        graph.owner = DISPOSED;
    }
    if graph.running == id {
        graph.running = DISPOSED;
    }
    clean_node(h, id);
    let graph = g(h);
    if !graph.has_slot(slot) {
        return;
    }
    graph.unlink_observers(id);
    let n = &mut graph.nodes[id as usize];
    if !n.handle {
        graph.release(id).free(h);
        return;
    }
    // Transition out of `Disposing` and drop the graph borrow before
    // releasing `func`/`context`, whose finalizers may call
    // `drop_handle(id)`.
    n.state = DirtyState::Clean;
    n.orphaned = false;
    n.lifecycle = Lifecycle::Disposed;
    let (func, context) = (n.func.take(), n.context.take());
    if let Some(f) = func {
        h.free_func(f);
    }
    drop(context);
}

/// Stops memo `id` if nothing follows it, and returns whether it did: for a
/// memo that was replaced, but that some code may still read.
///
/// A parked memo reacts to nothing. Reading it runs it again, so its reader
/// gets the current value, and it goes on from there. Until then its handle
/// owns it, as it owns a signal; one without a handle cannot be read any
/// more, and is disposed.
///
/// A memo that made a computation or a cleanup of its own goes on: they
/// would end with it, and may be in use although nothing follows the memo.
///
/// Nothing is parked while a computation runs: the memo may be the one
/// running, and what it reads next would link it to its sources again.
#[doc(hidden)]
pub fn park<H: Host>(h: H, id: u32) -> bool {
    let graph = g(h);
    let Some(n) = graph.slot(id) else {
        return false;
    };
    let idle = graph.running == NONE
        && n.kind == Kind::Memo
        && n.is_live()
        && !n.parked
        && n.observers.is_empty()
        && n.owned.is_empty()
        && n.cleanups.is_empty();
    if !idle {
        return false;
    }
    if n.handle {
        graph.unlink_sources(id);
        let n = &mut graph.nodes[id as usize];
        n.state = DirtyState::Stale;
        n.parked = true;
    } else {
        dispose(h, id);
    }
    true
}

/// Makes a memo of `func` under the current owner and runs it at once
/// (inside a round too: what is made while rendering reads it right away,
/// as in Solid without transitions). With `handle`, something outside the
/// graph names it and it keeps its value after it is disposed, until
/// [`Graph::drop_handle`]; without, it is freed when disposed.
pub fn memo<H: Host>(
    h: H,
    func: H::Func,
    value: H::Value,
    equals: Equals<H::Equals>,
    handle: bool,
) -> u32 {
    let graph = g(h);
    let gone = graph.owner == DISPOSED;
    let id = graph.computation(Kind::Memo, func, value);
    graph.nodes[id as usize].equals = equals;
    graph.nodes[id as usize].handle = handle;
    #[cfg(any(panic = "abort", test))]
    if gone && computation_goes_with_run(h, id) {
        update_computation(h, id);
        return id;
    }
    if gone {
        dispose(h, id);
    } else {
        update_computation(h, id);
    }
    id
}

/// Makes an effect of `func` under the current owner. A render effect runs
/// at once (inside a round too); a user effect after the render effects of
/// the round, or now outside one.
pub fn effect<H: Host>(h: H, kind: Kind, func: H::Func, value: H::Value) -> u32 {
    effect_at(h, kind, func, value, None)
}

/// [`effect`], recording in debug builds where it was made (`at`) before
/// it first runs, for [`warn_write`].
pub(crate) fn effect_at<H: Host>(
    h: H,
    kind: Kind,
    func: H::Func,
    value: H::Value,
    _at: Option<&'static std::panic::Location<'static>>,
) -> u32 {
    debug_assert!(matches!(kind, Kind::Effect | Kind::UserEffect));
    let graph = g(h);
    let gone = graph.owner == DISPOSED;
    let id = graph.computation(kind, func, value);
    #[cfg(debug_assertions)]
    if let Some(at) = _at
        && let Some(generation) = graph.slot(id).map(|n| n.generation)
    {
        graph.effect_sites.insert(id, (generation, at));
    }
    if gone {
        dispose(h, id);
    } else if kind == Kind::UserEffect && graph.effects.is_some() && graph.runs <= MAX_RUNS {
        graph.queue_effect(id);
    } else {
        // Once protection has fired, this round discards what is queued. A
        // user effect made while it unwinds must run now, as it did when the
        // abort closed the effect queue.
        update_computation(h, id);
    }
    id
}

/// Runs `f`, a function that gives several props, for one of them (props
/// merged from such a function call it for each one that is read). What `f`
/// itself reads, not the getters of the props it gives, it reads for all of
/// them: a write of it cannot be told to be for the one ([`Graph::edited`]).
pub fn shared_reads<H: Host, R>(h: H, f: impl FnOnce() -> R) -> R {
    let graph = g(h);
    let reader = graph.slot(graph.listener).map(|n| {
        let slot = SlotRef::new(graph.listener, n.generation);
        (slot, n.sources.len())
    });
    let r = f();
    if let Some((slot, before)) = reader {
        let graph = g(h);
        if graph.has_slot(slot) {
            let n = &mut graph.nodes[slot.id as usize];
            n.shares_reads |= n.sources.len() > before;
        }
    }
    r
}

/// Runs `f` with no listener (untracked).
pub fn untracked<H: Host, R>(h: H, f: impl FnOnce() -> R) -> R {
    let listener = enter_listener(h, NONE);
    let r = f();
    leave_listener(h, listener);
    r
}

/// Makes `listener` the graph's, returning the previous one (out of line
/// for the generic functions around closures).
#[inline(never)]
pub(crate) fn enter_listener<H: Host>(h: H, listener: u32) -> SavedOwner {
    g(h).enter_listener(listener)
}

/// Puts back the listener [`enter_listener`] saved (out of line as it is).
#[inline(never)]
pub(crate) fn leave_listener<H: Host>(h: H, saved: SavedOwner) {
    g(h).leave_listener(saved)
}

/// Runs `f` as a component's body (its view function): in debug builds a
/// write there to a signal made outside the body is reported
/// ([`warn_write`]). Release builds run `f` as is.
pub fn component_body<H: Host, R>(h: H, f: impl FnOnce() -> R) -> R {
    #[cfg(debug_assertions)]
    {
        let owner = g(h).owner;
        g(h).bodies.push(owner);
        let r = f();
        g(h).bodies.pop();
        r
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = h;
        f()
    }
}

/// Debug builds: reports, once per signal, a write made while a tracked
/// effect runs or in a component body (to a signal the body did not make).
/// Such a write runs the graph again from inside a run: a value that
/// follows another is a `computed` or a `linked_signal`; a reaction to an
/// event belongs in its listener. Writes in `untracked` code are not
/// reported (a deliberate step, as a resource's load), nor a memo
/// publishing its new value: that write brings the memos it feeds up to
/// date, and only the signal written first is the app's.
#[cfg(debug_assertions)]
#[inline(never)]
pub(crate) fn warn_write<H: Host>(
    h: H,
    id: u32,
    at: Option<&'static std::panic::Location<'static>>,
) {
    let graph = g(h);
    let Some(node) = graph.slot(id) else {
        return;
    };
    if node.kind != Kind::Signal {
        return;
    }
    let in_effect = graph
        .slot(graph.listener)
        .is_some_and(|n| matches!(n.kind, Kind::Effect | Kind::UserEffect));
    let in_body = graph.listener == NONE
        && graph
            .bodies
            .last()
            .is_some_and(|&body| body == graph.owner && node.owner != body);
    if !in_effect && !in_body {
        return;
    }
    let generation = node.generation;
    if graph.warned.contains(&(id, generation)) {
        return;
    }
    let effect = in_effect
        .then(|| {
            let listener = graph.listener;
            let live = graph.slot(listener).map(|n| n.generation);
            graph
                .effect_sites
                .get(&listener)
                .filter(|(g, _)| Some(*g) == live)
                .map(|(_, at)| *at)
        })
        .flatten();
    // The JS stack is read only once a warning is due.
    let site = match at {
        Some(at) => Some(at.to_string()),
        None => h.write_site(),
    };
    let graph = g(h);
    graph.warned.insert((id, generation));
    // One warning per place: a write in a list's rows reports once.
    if let Some(site) = &site
        && !graph.warned_sites.insert((in_effect, site.clone()))
    {
        return;
    }
    let place = if in_effect {
        "an effect"
    } else {
        "a component body"
    };
    let made = effect.map_or(String::new(), |e| format!(" (effect made at {e})"));
    report_write(place, site.as_deref(), &made);
}

/// Debug builds: the warning of a signal written in `place` at `site` (also
/// of the graph an app on nshs has of its own).
#[cfg(debug_assertions)]
#[doc(hidden)]
pub fn report_write(place: &str, site: Option<&str>, made: &str) {
    let site = site.map_or(String::new(), |s| format!(" at {s}"));
    log::warn!(
        "a signal was written in {place}{site}{made}: it makes the graph run again from inside a \
         run. For a value that follows another use `computed` or `linked_signal` (TS: \
         `linkedSignal`); for a reaction to an event write it in the listener \
         (reported in debug builds only)"
    );
}

/// Runs `f` as one batch: its writes apply together at the end.
pub fn batch<H: Host, R>(h: H, f: impl FnOnce() -> R) -> R {
    run_updates(h, false, f)
}

/// Runs an event handler `f` as one batch ([`batch`]) that [`flush`] can
/// bring forward: a component API the handler reads sees the effects of
/// what it wrote before.
pub fn handler_batch<H: Host, R>(h: H, f: impl FnOnce() -> R) -> R {
    let Some(wait) = begin_updates(h, false) else {
        return f();
    };
    let was = std::mem::replace(&mut g(h).flushable, !wait);
    let r = f();
    g(h).flushable = was;
    end_updates(h, wait);
    r
}

/// [`handler_batch`] in two halves, for a host that ends the batch from
/// inside its own call frame: `None` inside a running round.
pub fn begin_handler_batch<H: Host>(h: H) -> Option<(bool, bool)> {
    let wait = begin_updates(h, false)?;
    let was = std::mem::replace(&mut g(h).flushable, !wait);
    Some((wait, was))
}

/// How many computations and effects the running round queued.
pub fn queued<H: Host>(h: H) -> usize {
    let graph = g(h);
    graph.updates.as_ref().map_or(0, Vec::len) + graph.effects.as_ref().map_or(0, Vec::len)
}

/// Ends what [`begin_handler_batch`] began.
pub fn end_handler_batch<H: Host>(h: H, (wait, was): (bool, bool)) {
    g(h).flushable = was;
    end_updates(h, wait);
}

/// Runs now what the running handler's batch ([`handler_batch`]) queued so
/// far (its computations, then its effects, as its end would) and goes on
/// batching the rest. Called before a component's API is read or called:
/// its state is what effects copy into it (a table's columns, from the
/// app's signals), and a handler that wrote those signals expects the API
/// to see the writes, as it did before handlers were batched. Does nothing
/// outside a handler's body (in an effect, a computation or a nested run).
pub fn flush<H: Host>(h: H) {
    let graph = g(h);
    if !graph.flushable || graph.listener != NONE || graph.running != NONE {
        return;
    }
    let pending = graph.updates.as_ref().is_some_and(|q| !q.is_empty())
        || graph.effects.as_ref().is_some_and(|q| !q.is_empty());
    if !pending {
        return;
    }
    graph.flushable = false;
    complete_updates(h, false);
    let graph = g(h);
    graph.open_updates();
    graph.open_effects();
    graph.exec += 1;
    graph.flushable = true;
}

/// Runs `f` under owner `owner` with no listener, as a root runs (what `f`
/// makes runs at once).
pub fn with_owner<H: Host, R>(h: H, owner: u32, f: impl FnOnce() -> R) -> R {
    let previous = enter_owner_untracked(h, owner);
    let r = run_updates(h, true, f);
    leave_owner_untracked(h, previous);
    r
}

/// The start of [`with_owner`]: `owner` current, no listener; what was
/// before, for [`leave_owner_untracked`].
#[inline(never)]
pub(crate) fn enter_owner_untracked<H: Host>(h: H, owner: u32) -> (SavedOwner, SavedOwner) {
    let graph = g(h);
    let previous_owner = graph.enter_owner(owner);
    let previous_listener = graph.enter_listener(NONE);
    (previous_owner, previous_listener)
}

/// The end of [`with_owner`]: the owner and listener before it back.
#[inline(never)]
pub(crate) fn leave_owner_untracked<H: Host>(
    h: H,
    (previous_owner, previous_listener): (SavedOwner, SavedOwner),
) {
    let graph = g(h);
    graph.leave_owner(previous_owner);
    graph.leave_listener(previous_listener);
}

/// Runs `f` in a new root owner under the current one (context passes
/// through it); returns the root and `f`'s result. The root is disposed
/// with [`dispose_owner`].
///
/// Under [`DISPOSED`] there is no root: `f` runs there too (what it makes
/// goes at once) and the root is `DISPOSED`, which disposing ignores.
pub fn with_root<H: Host, R>(h: H, f: impl FnOnce() -> R) -> (u32, R) {
    let id = new_root(h);
    (id, with_owner(h, id, f))
}

/// The root [`with_root`] runs under: a new one, or [`DISPOSED`].
#[inline(never)]
pub(crate) fn new_root<H: Host>(h: H) -> u32 {
    let graph = g(h);
    if graph.owner == DISPOSED {
        DISPOSED
    } else {
        graph.root()
    }
}

/// [`with_root`] as if run under `owner`: what is made later (a list's
/// rows) sees that owner's context.
pub fn with_root_under<H: Host, R>(h: H, owner: u32, f: impl FnOnce() -> R) -> (u32, R) {
    let graph = g(h);
    let live = graph.is_live_owner(owner);
    let previous = graph.enter_owner(if live { owner } else { NONE });
    let r = with_root(h, f);
    g(h).leave_owner(previous);
    r
}

/// Disposes root `root` with owner `owner` as well, before what `owner`
/// made: a root made under one owner, whose context it sees, that cannot
/// outlive another. Nothing when either is gone. The root may still go
/// first on its own.
pub(crate) fn dispose_with<H: Host>(h: H, root: u32, owner: u32) {
    g(h).add_companion(root, owner);
}

#[cfg(test)]
thread_local! {
    /// Tests: runs end as where a panic aborts ([`finishes_runs`]).
    pub(crate) static FINISHES_RUNS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a computation disposed while it runs goes on to its end
/// ([`dispose_during_run`]): one in Rust cannot be stopped where a panic
/// aborts. One in JS throws there as elsewhere.
#[inline(always)]
pub(crate) fn finishes_runs<H: Host>() -> bool {
    use std::any::TypeId;
    #[cfg(not(test))]
    let aborts = cfg!(panic = "abort");
    #[cfg(test)]
    let aborts = FINISHES_RUNS.get();
    aborts && TypeId::of::<H>() == TypeId::of::<crate::element::reactive::Rust>()
}

/// What disposing an owner comes to ([`goes`]).
#[cfg(any(panic = "abort", test))]
enum Goes {
    /// Nothing: its slot is free or holds another node.
    Gone,
    Now,
    /// It disposes a computation that runs and goes on
    /// ([`dispose_during_run`]).
    DuringRun,
}

/// What disposing node (`id`, `generation`) comes to. Once a computation that
/// runs was disposed, every other that goes stays too until the round ends:
/// what runs may read any of them. One call that answers all of it, also
/// whether a handle still names its node: a list lets many rows go.
#[cfg(any(panic = "abort", test))]
#[inline(never)]
fn goes<H: Host>(graph: &mut Graph<H>, id: u32, generation: u32) -> Goes {
    if !graph.live(id, generation, u32::MAX) {
        Goes::Gone
    } else if finishes_runs::<H>()
        && graph.running != NONE
        && (!graph.let_go.is_empty() || runs_within(graph, id))
    {
        Goes::DuringRun
    } else {
        Goes::Now
    }
}

/// The rest of [`goes`]: whether `id` is, or is around, one of the
/// computations that run.
#[cfg(any(panic = "abort", test))]
#[inline(always)]
fn runs_within<H: Host>(graph: &mut Graph<H>, id: u32) -> bool {
    if let (Some(n), Some(r)) = (graph.slot(id), graph.slot(graph.running)) {
        if r.linked == NONE {
            // One computation runs, and made what goes or was made beside
            // it: a list's memo lets a row go. Nothing makes a root around
            // a run go with what the run made.
            let made_by = (n.owner, n.owner_generation);
            if (made_by == (graph.running, r.generation)
                || made_by == (r.owner, r.owner_generation))
                && r.last_run != 0
                && id != graph.running
            {
                return false;
            }
        }
        if r.last_run == graph.marked_run && n.ran_around == 0 {
            return false;
        }
    }
    looks_for_runs(graph, id)
}

/// The rest of [`runs_within`], for the first row that goes in a run, and for
/// one that something ran in before.
#[cfg(any(panic = "abort", test))]
#[cold]
#[inline(never)]
fn looks_for_runs<H: Host>(graph: &mut Graph<H>, id: u32) -> bool {
    let mark = |graph: &Graph<H>| graph.slot(id).map_or(0, |n| n.ran_around);
    if !graph.knows_runs() {
        let marked = mark(graph) != 0;
        if !graph.mark_runs(false) {
            // What runs is not known: what goes stays, to be safe.
            return true;
        }
        if !marked {
            // Only what runs now can have marked it, as when a row lets
            // itself go: no exact look is needed.
            return mark(graph) != 0;
        }
    }
    mark(graph) != 0
        && (!(graph.marked_exactly || graph.mark_runs(true)) || mark(graph) == graph.marks)
}

/// A run that goes on although its computation went ([`keep_for_run`]).
#[cfg(any(panic = "abort", test))]
struct GoneRun<H: Host> {
    computation: SlotRef,
    /// Its token ([`Node::last_run`]), which no two runs share.
    run: u64,
    /// The computation that runs around it, or [`NONE`].
    around: u32,
    context: Option<Rc<Frame<H>>>,
    /// The computation's function: each of its runs keeps it, and its node
    /// until that goes. So whether this run ended is seen here, and
    /// [`run_computation`] pays nothing to tell.
    func: Option<std::rc::Weak<dyn crate::element::reactive::Compute>>,
    /// The runs of the computation there were, with this one.
    runs: usize,
    /// A run inside this one may have gone that is not known.
    hides: bool,
}

#[cfg(any(panic = "abort", test))]
impl<H: Host> GoneRun<H> {
    /// The run that goes on of computation `n`, in slot `id`.
    #[inline(always)]
    fn of(id: u32, n: &Node<H>) -> Self {
        let func = rust_func(n);
        Self {
            computation: SlotRef::new(id, n.generation),
            run: n.last_run,
            around: n.linked,
            context: n.context.clone(),
            func: func.map(Rc::downgrade),
            runs: func.map_or(1, |f| Rc::strong_count(f) - 1).max(1),
            hides: false,
        }
    }

    /// Known once the computation went: it does not run again then, and its
    /// node, which keeps the function too, is not counted.
    #[inline(always)]
    fn ended(&self) -> bool {
        let runs = self.func.as_ref().map_or(0, |f| f.strong_count());
        runs < self.runs
    }
}

#[cfg(any(panic = "abort", test))]
fn rust_func<H: Host>(n: &Node<H>) -> Option<&crate::element::reactive::Func> {
    (n.func.as_ref()? as &dyn std::any::Any).downcast_ref()
}

/// How many runs of live computation `n` go on ([`GoneRun::func`]).
#[cfg(any(panic = "abort", test))]
fn runs_of<H: Host>(n: &Node<H>) -> usize {
    rust_func(n).map_or(0, |f| Rc::strong_count(f) - 1)
}

/// The runs that go on although their computation went. Its room stays for the
/// next round: letting a run go then takes no memory.
#[cfg(any(panic = "abort", test))]
struct GoneRuns<H: Host> {
    /// The innermost last, and with them some that ended since
    /// ([`GoneRun::ended`]).
    runs: Vec<GoneRun<H>>,
    /// The runs noted by each [`note_gone_runs`] whose owner is being cleaned.
    noted: Vec<u64>,
    /// The runs [`note_gone_runs`] looked at so far.
    passed: Vec<u64>,
    /// The innermost run as [`note_gone_runs`] last found no live one around
    /// it. None comes back, so while this is the innermost it finds the same
    /// again: the rest of a list that goes with a run it stopped need not ask.
    /// Of no other run that says anything: some may have been hidden
    /// ([`GoneRun::hides`]).
    none_live_around: u64,
}

#[cfg(any(panic = "abort", test))]
impl<H: Host> GoneRuns<H> {
    fn new() -> Self {
        Self {
            runs: Vec::new(),
            noted: Vec::new(),
            passed: Vec::new(),
            none_live_around: 0,
        }
    }

    #[inline(always)]
    fn innermost(&self) -> Option<&GoneRun<H>> {
        self.runs.iter().rfind(|gone| !gone.ended())
    }
}

/// Whether nothing is left to note for `id`: it is not around the one run that
/// may be live ([`GoneRuns::none_live_around`]).
#[cfg(any(panic = "abort", test))]
fn has_no_run_to_note<H: Host>(graph: &Graph<H>, id: u32) -> bool {
    let Some(gone_runs) = graph.gone_runs.as_ref() else {
        return false;
    };
    let live = |n: &&Node<H>| n.is_live() && n.is_computation() && n.last_run > 0;
    match graph.slot(graph.running).filter(live) {
        Some(n) => n.last_run == gone_runs.none_live_around && !is_around(graph, id, graph.running),
        None => gone_runs
            .innermost()
            .is_some_and(|gone| gone.run == gone_runs.none_live_around),
    }
}

/// Notes the runs that `id` is around, with the context each saw, for what is
/// left of them once `id` was cleaned. Returns where those noted now begin,
/// for [`drop_gone_runs`].
#[cfg(any(panic = "abort", test))]
fn note_gone_runs<H: Host>(graph: &mut Graph<H>, id: u32) -> usize {
    let mut all = graph
        .gone_runs
        .take()
        .unwrap_or_else(|| Box::new(GoneRuns::new()));
    let gone_runs = &mut *all;
    let from = gone_runs.noted.len();
    gone_runs.passed.clear();
    // The innermost run, and whether any around it is live.
    let (mut innermost, mut live_around) = (0, false);
    let (mut at, mut inner) = (graph.running, u64::MAX);
    while at != NONE {
        // Runs further out are older: not so for one that ran again inside
        // its own run, nor for a slot used again since.
        let node = graph
            .slot(at)
            .filter(|n| n.is_live() && n.is_computation() && 0 < n.last_run && n.last_run < inner);
        if let Some(n) = node {
            let (run, around) = (n.last_run, n.linked);
            if innermost == 0 {
                innermost = run;
            } else {
                live_around = true;
            }
            if is_around(graph, id, at)
                && let Err(place) = gone_runs.runs.binary_search_by_key(&run, |gone| gone.run)
            {
                gone_runs.runs.insert(place, GoneRun::of(at, n));
                gone_runs.noted.push(run);
            }
            gone_runs.passed.push(run);
            (at, inner) = (around, run);
            continue;
        }
        // It went before, and may have no node any more: its note says what
        // is around it. Without one, what runs from there out to the next
        // that has one is not known, and finds no context if it goes. That
        // is so for a run inside which its computation, live still, ran again.
        let passed = &gone_runs.passed;
        let again = graph
            .slot(at)
            .is_some_and(|n| n.is_live() && usize::from(passed.contains(&n.last_run)) < runs_of(n));
        let older = gone_runs.runs.partition_point(|gone| gone.run < inner);
        let mut older = gone_runs.runs[..older].iter_mut();
        let Some(gone) = older.rfind(|gone| !gone.ended()) else {
            live_around = true;
            break;
        };
        if innermost == 0 {
            innermost = gone.run;
        }
        gone.hides |= at != DISPOSED && (at != gone.computation.id || again);
        (at, inner) = (gone.around, gone.run);
    }
    if !live_around {
        gone_runs.none_live_around = innermost;
    }
    graph.gone_runs = Some(all);
    from
}

/// Takes off the runs that ended, and of those noted since `from` before an
/// owner was cleaned the ones whose computation did not go: a root made under
/// it need not go with it ([`is_around`]), and the owner itself may be about
/// to run again. Of a live one, nothing would tell when the noted run ends.
#[cfg(any(panic = "abort", test))]
fn drop_gone_runs<H: Host>(h: H, from: usize) {
    let graph = g(h);
    let Some(mut gone_runs) = graph.gone_runs.take() else {
        return;
    };
    let GoneRuns { runs, noted, .. } = &mut *gone_runs;
    let since = noted.get(from..).unwrap_or_default();
    let over = |gone: &GoneRun<H>| {
        gone.ended() || since.contains(&gone.run) && graph.is_live_slot(gone.computation)
    };
    // Nearly always none: asked first, that takes none of what follows.
    let over: Option<Vec<_>> = runs
        .iter()
        .any(over)
        .then(|| runs.extract_if(.., |gone| over(gone)).collect());
    noted.truncate(from);
    graph.gone_runs = Some(gone_runs);
    // Dropped with the graph no longer borrowed: a context may run any code,
    // which is not what the run around this one reads.
    if let Some(over) = over {
        untracked(h, || drop(over));
    }
}

/// Node `id` was disposed while it ran (its owner ran again), and gives
/// `next`: no one's, but on its first run where runs go on
/// ([`finishes_runs`]). What made it reads it. Where its slot is free the
/// value is no one's then too: a free slot holds nothing.
#[cfg(any(panic = "abort", test))]
#[cold]
#[inline(never)]
fn ended_disposed<H: Host>(h: H, id: u32, time: u64, next: H::Value) {
    let n = &mut g(h).nodes[id as usize];
    let next = if !n.is_free() && n.updated_at == 0 && finishes_runs::<H>() {
        n.updated_at = time;
        std::mem::replace(&mut n.value, next)
    } else {
        next
    };
    h.free(next);
}

/// Whether `id` is `run` or an owner around it, or one that a root around it
/// goes with ([`dispose_with`]). Of several that a root goes with this finds
/// the first; the others keep their values for cleanups
/// ([`Graph::mark_cleans`]), so for the run too ([`free_kept_from`]).
#[cfg(any(panic = "abort", test))]
#[inline(always)]
fn is_around<H: Host>(graph: &Graph<H>, id: u32, run: u32) -> bool {
    if id == run {
        return true;
    }
    // Nearly always: a list's memo lets go a row made by it, or beside it.
    // Nothing makes a root around a run go with what the run made.
    if let (Some(n), Some(r)) = (graph.slot(id), graph.slot(run)) {
        let made_by = (n.owner, n.owner_generation);
        if made_by == (run, r.generation) || made_by == (r.owner, r.owner_generation) {
            return false;
        }
    }
    let mut at = graph.owner_of(run);
    // Roots made to go with each other lead round: what goes stays then.
    let mut left = graph.nodes.len();
    while is_node(at) && at != id && left > 0 {
        at = match graph.slot(at) {
            Some(n) if n.kind == Kind::Root && n.linked != NONE => n.linked,
            _ => graph.owner_of(at),
        };
        left -= 1;
    }
    at == id || left == 0
}

/// Disposes `id` where the run it stops cannot be unwound: the rest of the
/// run still reads what went, whose values stay until the round ends (so a
/// handler that reads on finds them too). Nothing else changes: cleanups run
/// now, and nothing runs again.
#[cfg(any(panic = "abort", test))]
#[cold]
#[inline(never)]
fn dispose_during_run<H: Host>(h: H, id: u32) {
    let graph = g(h);
    let first = graph.let_go.is_empty();
    if let Some(n) = graph.slot_mut(id)
        && n.is_live()
        && !n.handle
        && matches!(n.kind, Kind::Signal | Kind::Memo)
    {
        // As [`dispose_owned`] keeps what an owner made.
        n.handle = true;
        let slot = SlotRef::new(id, n.generation);
        graph.let_go.push(slot);
    }
    keep_for_run(h, id, first, || dispose(h, id));
}

/// [`clean_owner`] for one that a run goes on in.
#[cfg(any(panic = "abort", test))]
#[cold]
#[inline(never)]
fn clean_for_run<H: Host>(h: H, id: u32) {
    keep_for_run(h, id, g(h).let_go.is_empty(), || clean_owner(h, id));
}

/// Runs `f`, which cleans owner `id`: the values that go stay until the round
/// ends, and the runs within it still see their context. `first` of the round:
/// [`runs_within`] looked then, and found one.
#[cfg(any(panic = "abort", test))]
#[cold]
#[inline(never)]
fn keep_for_run<H: Host>(h: H, id: u32, first: bool, f: impl FnOnce()) {
    let graph = g(h);
    if first && let Some(run) = only_outermost_run_within(graph, id) {
        return keep_for_outermost_run(h, run, f);
    }
    let noted = (!has_no_run_to_note(graph, id)).then(|| note_gone_runs(graph, id));
    keep_values(h, f);
    if let Some(noted) = noted {
        drop_gone_runs(h, noted);
    }
}

/// The outermost run, if `id` is around that one alone and all that run are
/// known. [`runs_within`] found one in `id`: the outermost if no other is.
#[cfg(any(panic = "abort", test))]
#[inline(never)]
fn only_outermost_run_within<H: Host>(graph: &Graph<H>, id: u32) -> Option<u32> {
    let (mut at, mut inner) = (graph.running, u64::MAX);
    loop {
        // Runs further out are older, as in [`note_gone_runs`].
        let n = graph.slot(at).filter(|n| {
            n.is_live() && n.is_computation() && 0 < n.last_run && n.last_run < inner
        })?;
        if n.linked == NONE {
            debug_assert!(is_around(graph, id, at));
            return Some(at);
        }
        if is_around(graph, id, at) {
            return None;
        }
        (at, inner) = (n.linked, n.last_run);
    }
}

/// [`keep_for_run`] for what nearly always goes: `run`, the first of the
/// round, with no run around it ([`only_outermost_run_within`]). Then there is
/// nothing to look for. Apart, as every row that goes with it takes
/// [`keep_for_run`].
#[cfg(any(panic = "abort", test))]
#[cold]
#[inline(never)]
fn keep_for_outermost_run<H: Host>(h: H, run: u32, f: impl FnOnce()) {
    let graph = g(h);
    let gone = GoneRun::of(run, &graph.nodes[run as usize]);
    let (computation, token) = (gone.computation, gone.run);
    // The innermost run if it is this one or the next inside it: no live one
    // is around it once this one went ([`GoneRuns::none_live_around`]).
    let innermost = graph
        .slot(graph.running)
        .filter(|n| graph.running == run || n.linked == run)
        .map_or(0, |n| n.last_run);
    let gone_runs = graph
        .gone_runs
        .get_or_insert_with(|| Box::new(GoneRuns::new()));
    // Any still there ended, and waits for the end of the round.
    debug_assert!(gone_runs.runs.last().is_none_or(|last| last.run < token));
    gone_runs.runs.push(gone);
    keep_values(h, f);
    let graph = g(h);
    let live = graph.is_live_slot(computation);
    let Some(gone_runs) = &mut graph.gone_runs else {
        return;
    };
    if !live {
        gone_runs.none_live_around = innermost;
        return;
    }
    // It did not go, as in [`drop_gone_runs`].
    let at = gone_runs.runs.iter().position(|gone| gone.run == token);
    let gone = at.map(|at| gone_runs.runs.remove(at));
    untracked(h, || drop(gone));
}

/// Runs `f` and leaves the values that go to the end of the round.
#[cfg(any(panic = "abort", test))]
#[inline(always)]
fn keep_values<H: Host>(h: H, f: impl FnOnce()) {
    let graph = g(h);
    let from = graph.kept.len();
    let held = std::mem::replace(&mut graph.holds, true);
    // Also where nothing is kept: a run goes on ([`goes`]).
    if graph.let_go.is_empty() {
        graph.let_go.push(NO_SLOT);
    }
    f();
    let graph = g(h);
    graph.holds = held;
    graph.let_go.extend(graph.kept.drain(from..));
}

/// Leaves node `id`, made by what goes on after its owner was disposed, to
/// the end of the round; `false` where nothing runs, or a run is stopped.
#[cfg(any(panic = "abort", test))]
pub(crate) fn goes_with_run<H: Host>(h: H, id: u32) -> bool {
    let graph = g(h);
    let goes = graph.running != NONE && finishes_runs::<H>();
    if goes {
        let generation = graph.generation(id);
        graph.let_go.push(SlotRef::new(id, generation));
    }
    goes
}

/// [`goes_with_run`] for a computation, which was made under no owner and so
/// saw no context: it gets that of the run. Apart, as what makes a memo is hot
/// and this is not.
#[cfg(any(panic = "abort", test))]
#[inline(never)]
fn computation_goes_with_run<H: Host>(h: H, id: u32) -> bool {
    let goes = goes_with_run(h, id);
    if goes {
        let graph = g(h);
        let context = graph.gone_context();
        if let (Some(_), Some(n)) = (&context, graph.slot_mut(id)) {
            n.context = context;
        }
    }
    goes
}

/// The round ended: with it goes what [`keep_for_run`] kept, the values
/// last, for the cleanups of what a run made after it was let go. A run that
/// began outside any round may still go on around this one, and leaves it to
/// the next.
#[cfg(any(panic = "abort", test))]
#[cold]
#[inline(never)]
fn free_let_go<H: Host>(h: H) {
    if g(h).running != NONE {
        return;
    }
    let mut gone = std::mem::take(&mut g(h).let_go);
    for &made in gone.iter().rev() {
        let memo = |n: &&mut Node<H>| {
            n.kind == Kind::Memo && n.is_live() && n.generation == made.generation
        };
        let Some(n) = g(h).slot_mut(made.id).filter(memo) else {
            continue;
        };
        // Its value stays too: one made before it may read it when a cleanup
        // of those still to go writes what that one reads.
        n.handle = true;
        dispose(h, made.id);
    }
    for &value in &gone {
        let same = |n: &&Node<H>| !n.is_free() && n.generation == value.generation;
        match g(h).slot(value.id).filter(same) {
            Some(n) if n.is_live() => dispose(h, value.id),
            Some(_) => free_value(h, value.id),
            None => {}
        }
    }
    // Its room is for the next round, unless a cleanup let more go meanwhile.
    gone.clear();
    shrink_spare(&mut gone);
    let graph = g(h);
    if graph.let_go.capacity() == 0 {
        graph.let_go = gone;
    }
    if graph.gone_runs.is_some() {
        free_gone_runs(h);
    }
}

/// The rest of [`free_let_go`]: nothing runs any more.
#[cfg(any(panic = "abort", test))]
#[inline(never)]
fn free_gone_runs<H: Host>(h: H) {
    // Nearly always one was let go, and [`note_gone_runs`] looked at none.
    if let Some(gone_runs) = &mut g(h).gone_runs
        && gone_runs.passed.is_empty()
        && gone_runs.runs.len() <= 1
    {
        let gone = gone_runs.runs.pop();
        return drop(gone);
    }
    let take = |graph: &mut Graph<H>| Some(std::mem::take(&mut graph.gone_runs.as_mut()?.runs));
    let mut runs = take(g(h)).unwrap_or_default();
    // Each is dropped with the graph no longer borrowed.
    runs.drain(..).for_each(drop);
    shrink_spare(&mut runs);
    if let Some(gone_runs) = &mut g(h).gone_runs {
        if gone_runs.runs.capacity() == 0 {
            gone_runs.runs = runs;
        }
        gone_runs.noted.clear();
        gone_runs.passed.clear();
        shrink_spare(&mut gone_runs.passed);
    }
}

/// Disposes owner `id`, untracked.
pub fn dispose_owner<H: Host>(h: H, id: u32) {
    #[cfg(any(panic = "abort", test))]
    {
        let generation = g(h).generation(id);
        dispose_named(h, id, generation);
    }
    #[cfg(not(any(panic = "abort", test)))]
    untracked(h, || dispose(h, id));
}

/// [`dispose_owner`] for the node a handle names, if it still does.
#[cfg(any(panic = "abort", test))]
pub(crate) fn dispose_named<H: Host>(h: H, id: u32, generation: u32) {
    match goes(g(h), id, generation) {
        Goes::Gone => {}
        Goes::Now => untracked(h, || dispose(h, id)),
        Goes::DuringRun => untracked(h, || dispose_during_run(h, id)),
    }
}

#[cfg(test)]
mod tests;
