//! Elements that change: [`dynamic`], [`when`] and [`each`] (TS:
//! `{() => …}`, `<If>`, `<Each>`).
//!
//! Each is a region of its parent's children and a binding: when what it
//! reads changes, its elements are made again (a [`when`]'s only when its
//! condition flips; an [`each`]'s only for the rows that came, keeping the
//! others) and the core reconciles the region's nodes alone.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    hash::Hash,
    rc::Rc,
};

use super::{
    AnyElement, ElNode, IntoElement, IntoReactive, Owner, Reactive, ReadSignal, SharedString,
    Signal, SignalEquals, builder::ElKind, cleanup, computed, create_root, signal, signal_with,
    untracked,
};
use crate::{Tag, element::caught};

/// What a region shows, and how it changes.
#[derive(Clone)]
pub(crate) enum Region {
    /// Made again whenever what it read changes.
    Dynamic(Rc<dyn Fn() -> Vec<AnyElement>>),
    /// One branch or the other, made again when the condition flips.
    If {
        when: Reactive<bool>,
        then: Rc<dyn Fn() -> Vec<AnyElement>>,
        otherwise: Option<Rc<dyn Fn() -> Vec<AnyElement>>>,
    },
    /// A row per item, by key.
    Each(Rc<dyn EachRows>),
    /// A view, or its fallback once something under it failed.
    Catch {
        view: Rc<dyn Fn() -> Vec<AnyElement>>,
        fallback: Rc<dyn Fn(super::ComponentError, Reset) -> Vec<AnyElement>>,
    },
}

/// An element of a region's new run.
pub(crate) enum RegionElement {
    /// Made in this run, with the owner its bindings belong to: the run's,
    /// or its row's. (Boxed: a run of an [`each`] is mostly rows kept, and
    /// the list of them is made on every update.)
    Made { owner: Owner, element: Box<ElNode> },
    /// The element of this key stays as it is: of a row of an [`each`] that
    /// was there before.
    Kept(SharedString),
}

impl RegionElement {
    fn made(owner: Owner, element: AnyElement) -> Self {
        Self::Made {
            owner,
            element: Box::new(element.0),
        }
    }

    /// Whether it can still be applied: the run that made it was not
    /// replaced, nor its row disposed, before the core applied it (a
    /// listener that flips a branch there and back queues both runs; what
    /// the first made, its props too, went with it).
    pub(crate) fn applies(&self) -> bool {
        match self {
            Self::Made { owner, .. } => owner.is_live(),
            Self::Kept(_) => true,
        }
    }
}

/// An owner of its own for a run of a region, under its binding: what the
/// run makes (signals, the listeners and bindings of its elements, tasks)
/// is its and goes when the region runs again or goes, while the binding
/// stays, as an [`each`]'s rows are theirs. A node of a replaced run keeps
/// its handlers until the core reconciles the region, in the commit; an
/// event already queued for it then finds its listener's owner gone.
fn run_owner() -> Owner {
    let (owner, ()) = create_root(|| ());
    cleanup(move || owner.dispose());
    owner
}

impl Region {
    /// Tells an [`each`] region whether a scroll view may cull its rows.
    /// The core decides while expanding top-down; JS's `<Each>` cannot
    /// know this when its elements are made bottom-up.
    pub(crate) fn set_row_culling(&self, culling: bool) {
        if let Region::Each(rows) = self {
            rows.set_culling(culling);
        }
    }

    /// Makes the region a binding under the current owner: `show` gets its
    /// elements now and each time they change.
    pub(crate) fn bind(&self, show: Rc<dyn Fn(Vec<RegionElement>)>) {
        match self {
            Region::Dynamic(f) => {
                let f = f.clone();
                super::reactive::render_effect(move || {
                    let owner = run_owner();
                    // `scope` keeps the binding tracking what `f` reads.
                    let elements = owner
                        .scope(|| f())
                        .into_iter()
                        .map(|element| RegionElement::made(owner, element))
                        .collect();
                    show(elements);
                });
            }
            Region::If {
                when,
                then,
                otherwise,
            } => {
                // The branch is made again only when the condition flips.
                let when = when.clone();
                let condition = computed(move || when.get());
                let (then, otherwise) = (then.clone(), otherwise.clone());
                super::reactive::render_effect(move || {
                    let branch = if condition.get() {
                        Some(&then)
                    } else {
                        otherwise.as_ref()
                    };
                    let owner = run_owner();
                    let elements =
                        untracked(|| owner.scope(|| branch.map(|f| f()).unwrap_or_default()))
                            .into_iter()
                            .map(|element| RegionElement::made(owner, element))
                            .collect();
                    show(elements);
                });
            }
            Region::Each(rows) => rows.clone().bind(show),
            Region::Catch { view, fallback } => {
                let (view, fallback) = (view.clone(), fallback.clone());
                let failed = signal_with(None::<super::ComponentError>, SignalEquals::Never);
                super::reactive::render_effect(move || {
                    let error = failed.get();
                    // The view is under the boundary, the fallback is not
                    // (what fails in it goes to the boundary above).
                    if error.is_none() {
                        super::reactive::register_boundary(failed);
                    }
                    // The run's owner is under the binding, where the
                    // boundary is: `boundary_of` finds it from there.
                    let owner = run_owner();
                    let elements = untracked(|| {
                        owner.scope(|| match error {
                            Some(error) => fallback(error, Reset(failed)),
                            None => view(),
                        })
                    })
                    .into_iter()
                    .map(|element| RegionElement::made(owner, element))
                    .collect();
                    show(elements);
                });
            }
        }
    }
}

/// What can be a region's elements: one element, none (`()`), an
/// `Option`, a `Vec` or an array of them.
pub trait IntoElements {
    /// As elements.
    fn into_elements(self) -> Vec<AnyElement>;
}

impl<T: IntoElement> IntoElements for T {
    fn into_elements(self) -> Vec<AnyElement> {
        vec![self.into_element()]
    }
}

impl<T: IntoElement> IntoElements for Option<T> {
    fn into_elements(self) -> Vec<AnyElement> {
        self.map(IntoElement::into_element).into_iter().collect()
    }
}

impl<T: IntoElement> IntoElements for Vec<T> {
    fn into_elements(self) -> Vec<AnyElement> {
        self.into_iter().map(IntoElement::into_element).collect()
    }
}

impl<T: IntoElement, const N: usize> IntoElements for [T; N] {
    fn into_elements(self) -> Vec<AnyElement> {
        self.into_iter().map(IntoElement::into_element).collect()
    }
}

impl IntoElements for () {
    fn into_elements(self) -> Vec<AnyElement> {
        Vec::new()
    }
}

fn region(region: Region) -> AnyElement {
    let mut node = super::ElNode::new(Tag::View);
    node.kind = ElKind::Region(region);
    AnyElement(node)
}

/// Elements made again whenever what `f` reads changes (TS: a child that is
/// a function, `{() => …}`). Prefer [`when`] for a choice and [`each`] for a
/// list: they keep what did not change.
pub fn dynamic<E: IntoElements>(f: impl Fn() -> E + 'static) -> AnyElement {
    region(Region::Dynamic(Rc::new(move || f().into_elements())))
}

/// `view`'s elements, or `fallback`'s once something under them failed (a
/// panic in a binding, a listener, an effect or a component's view, TS:
/// `<ErrorBoundary>`): the failed part goes, and the fallback shows the
/// error; its [`Reset`] makes the view again. What fails in the fallback
/// goes to the boundary above.
pub fn catch_error<E: IntoElements, F: IntoElements>(
    view: impl Fn() -> E + 'static,
    fallback: impl Fn(super::ComponentError, Reset) -> F + 'static,
) -> AnyElement {
    region(Region::Catch {
        view: Rc::new(move || view().into_elements()),
        fallback: Rc::new(move |error, reset| fallback(error, reset).into_elements()),
    })
}

/// What tries a [`catch_error`]'s view again (TS: the fallback's `reset`).
#[derive(Clone, Copy)]
pub struct Reset(Signal<Option<super::ComponentError>>);

impl Reset {
    /// Makes the view again, in place of the fallback.
    pub fn reset(&self) {
        self.0.set(None);
    }
}

/// `then`'s elements while a condition holds, else `otherwise`'s (TS: `<If
/// when={…} else={…}>`), made by [`when`]. A branch is made when the
/// condition flips to it, and what it made goes when it flips away.
pub struct If {
    when: Reactive<bool>,
    then: Rc<dyn Fn() -> Vec<AnyElement>>,
    otherwise: Option<Rc<dyn Fn() -> Vec<AnyElement>>>,
}

impl If {
    /// `otherwise` while the condition does not hold (TS: `else={…}`).
    pub fn otherwise<E: IntoElements>(mut self, otherwise: impl Fn() -> E + 'static) -> Self {
        self.otherwise = Some(Rc::new(move || otherwise().into_elements()));
        self
    }
}

/// `then`'s elements while `condition` (a value, a signal or a closure)
/// holds (TS: `<If when={…}>`); [`If::otherwise`] adds what shows while it
/// does not (TS: `else={…}`). A branch is made when the condition flips to
/// it, and what it made goes when it flips away.
///
/// GPUI has no counterpart: its views render again on every change, so a
/// branch there is decided in each render, with `FluentBuilder::when` /
/// `when_else` (NSH's [`super::FluentBuilder`] is that, decided once). NSH's
/// components run once (`docs/dev/reactive-components.md`), so what comes
/// and goes is a region bound to its condition: this one, named after TSX's
/// `<If when>`, its other branch `otherwise` as `else` is a keyword.
pub fn when<E: IntoElements>(
    condition: impl IntoReactive<bool>,
    then: impl Fn() -> E + 'static,
) -> If {
    If {
        when: condition.into_reactive(),
        then: Rc::new(move || then().into_elements()),
        otherwise: None,
    }
}

impl IntoElement for If {
    fn into_element(self) -> AnyElement {
        region(Region::If {
            when: self.when,
            then: self.then,
            otherwise: self.otherwise,
        })
    }
}

/// A row per item of a list, identified by key (TS: `<Each of={…}
/// key="id">{(item, index) => …}</Each>`), made by [`each`].
pub struct Each;

/// A row per item of `items` (a value, a signal or a closure), each made by
/// `row(item, index)` and known by `key(item)` (TS: `<Each of={…}
/// key="id">{(item, index) => …}</Each>`). A row is made when its key comes
/// and goes with it; one that stays keeps its nodes and bindings, and gets
/// its item and index as signals that follow it.
pub fn each<T, K, E>(
    items: impl IntoReactive<Vec<T>>,
    key: impl Fn(&T) -> K + 'static,
    row: impl Fn(ReadSignal<T>, ReadSignal<usize>) -> E + 'static,
) -> AnyElement
where
    T: Clone + PartialEq + 'static,
    K: Hash + Eq + Clone + 'static,
    E: IntoElements,
{
    region(Region::Each(Rc::new(Rows {
        items: items.into_reactive(),
        key: Box::new(key),
        row: Box::new(move |item, index| row(item, index).into_elements()),
        state: RefCell::new(Vec::new()),
        by_id: RefCell::new(HashMap::new()),
        distinct: Cell::new(true),
        next: Cell::new(0),
        owner: Cell::new(Owner::detached()),
        version: Cell::new(None),
        culling: Cell::new(true),
    })))
}

/// The rows of an [`Each`], with their type erased.
pub(crate) trait EachRows {
    /// Binds the rows (see [`Region::bind`]).
    fn bind(self: Rc<Self>, show: Rc<dyn Fn(Vec<RegionElement>)>);

    /// Whether the rows are inside content a scroll view may cull.
    fn set_culling(&self, culling: bool);
    /// The live materialized rows, including those whose output has no
    /// root. Read from the rows themselves: rows that go no longer count
    /// toward placeholder estimates.
    fn materialized_rows(&self) -> usize;
}

/// What makes a row's elements from its item and index.
type RowFn<T> = Box<dyn Fn(ReadSignal<T>, ReadSignal<usize>) -> Vec<AnyElement>>;

struct Rows<T: 'static, K> {
    items: Reactive<Vec<T>>,
    key: Box<dyn Fn(&T) -> K>,
    row: RowFn<T>,
    /// The live rows, in order.
    state: RefCell<Vec<Row<T, K>>>,
    /// Where each live row is in `state`, by its row id: materializing one
    /// is constant-time even when a batch asks for many rows.
    by_id: RefCell<HashMap<u64, usize>>,
    /// Whether the rows' keys are known to differ from each other: a row
    /// whose key comes in its place again is then the row of that key,
    /// found without a map of them all ([`Rows::update`]).
    distinct: Cell<bool>,
    /// The id of the next row made (its elements' keys).
    next: Cell<u64>,
    /// The owner of the rows' update effect: a row materialized later is
    /// rooted as if it were made there, seeing the same context and error
    /// boundary as one made eagerly.
    owner: Cell<Owner>,
    /// Bumped when the rows or their materialization changed; the output
    /// effect reads it and projects them without keying the items again.
    version: Cell<Option<Signal<u64>>>,
    /// Whether the rows are inside content a scroll view may cull: only
    /// those rows wait as placeholders. The core knows this while it
    /// expands the view top-down; rows outside render eagerly from the
    /// first projection.
    culling: Cell<bool>,
}

struct Row<T: 'static, K> {
    id: u64,
    key: K,
    state: RowState<T>,
}

enum RowState<T: 'static> {
    /// Waiting for the core to need it: its item and index themselves, and
    /// its placeholder element until its first output.
    Pending(Box<PendingRow<T>>),
    Materialized(MaterializedRow<T>),
}

struct PendingRow<T: 'static> {
    item: T,
    index: usize,
    element: Option<AnyElement>,
    /// Its placeholder's reconciliation key, formatted once for the row.
    placeholder_key: SharedString,
}

struct MaterializedRow<T: 'static> {
    item: Signal<T>,
    index: Signal<usize>,
    owner: Owner,
    output: RowOutput,
}

enum RowOutput {
    /// Made, not handed to the core yet.
    Fresh(Vec<AnyElement>),
    /// The keys of the elements handed to the core.
    Emitted(Box<[SharedString]>),
}

impl<T, K> Row<T, K> {
    fn dispose(self) {
        if let RowState::Materialized(row) = self.state {
            row.owner.dispose();
        }
    }
}

/// How many rows made in one update are looked for among the others, each
/// key compared with every other, to know the keys still differ; past it
/// the next update finds out with its map.
const MADE_COMPARED: usize = 8;

/// How many rows an `each` renders as it is made wherever they are, as
/// TSX's `<Each>` does: a short one is never lazy, and a long one's first
/// rows need no request.
const EAGER_ROWS: usize = 32;

/// The key of a row's `i`th element: unique to the row, whatever its key.
fn element_key(id: u64, i: usize) -> SharedString {
    format!("\u{1}{id}.{i}").into()
}

/// The key of a row's placeholder: never one of its materialized elements',
/// so the placeholder is released and the row's own elements take its place.
fn placeholder_key(id: u64) -> SharedString {
    format!("\u{1}{id}.pending").into()
}

/// Keeps a row's elements, of the keys `elements`, where they are, in
/// `out`. Out of line, as [`show_row`]: [`Rows::update`] is made for every
/// item and key type.
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn keep_row(out: &mut Vec<RegionElement>, elements: &[SharedString]) {
    out.extend(elements.iter().cloned().map(RegionElement::Kept));
}

/// Adds the elements a new row `id`, of `owner`, made to `out`; their keys.
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn show_row(
    out: &mut Vec<RegionElement>,
    id: u64,
    owner: Owner,
    elements: Vec<AnyElement>,
) -> Box<[SharedString]> {
    elements
        .into_iter()
        .enumerate()
        .map(|(i, mut element)| {
            let key = element_key(id, i);
            element.0.key = Some(key.clone());
            out.push(RegionElement::made(owner, element));
            key
        })
        .collect()
}

/// Writes `value` to `signal` unless it holds an equal one, which a write
/// would only compare and drop: a row that stays is mostly as it was.
fn follow<V: PartialEq + 'static>(signal: Signal<V>, value: V) {
    if !signal.with_untracked(|held| *held == value) {
        signal.set(value);
    }
}

/// Follows a kept row's item and index. A pending row writes its cached
/// values in place; a materialized row's bindings hear only real changes.
fn follow_row<T: Clone + PartialEq + 'static, K>(
    row: &mut Row<T, K>,
    item: T,
    index: usize,
    follow_index: bool,
) {
    match &mut row.state {
        RowState::Pending(pending) => {
            pending.item = item;
            pending.index = index;
        }
        RowState::Materialized(row) => {
            follow(row.item, item);
            if follow_index {
                follow(row.index, index);
            }
        }
    }
}

impl<T: Clone + PartialEq + 'static, K: Hash + Eq + Clone + 'static> EachRows for Rows<T, K> {
    fn set_culling(&self, culling: bool) {
        if self.culling.replace(culling) && !culling {
            self.drain_pending();
        }
    }

    fn materialized_rows(&self) -> usize {
        self.state
            .borrow()
            .iter()
            .filter(|row| matches!(row.state, RowState::Materialized(_)))
            .count()
    }

    fn bind(self: Rc<Self>, show: Rc<dyn Fn(Vec<RegionElement>)>) {
        let version = signal(0u64);
        self.version.set(Some(version));
        // The rows go with the region's owner.
        let rows = self.clone();
        cleanup(move || {
            for row in rows.state.take() {
                row.dispose();
            }
        });
        // Key the items when they change (TSX's rows memo), then show their
        // projection in this same run: a row's own binding patches follow the
        // elements of rows the run made, as they did before lazy rows.
        let updates = self.clone();
        let changed = show.clone();
        super::reactive::render_effect(move || {
            let items = updates.items.get();
            updates.owner.set(Owner::current());
            untracked(|| Rows::update(&updates, items));
            let owner = Owner::current();
            let out = untracked(|| updates.project(owner));
            changed(out);
        });
        // Pending rows render later. Project them without keying the items
        // again (TSX's outputs memo); row updates above show themselves.
        let outputs = self.clone();
        super::reactive::render_effect(move || {
            if version.get() == 0 {
                return;
            }
            let owner = Owner::current();
            let out = untracked(|| outputs.project(owner));
            show(out);
        });
    }
}

impl<T: Clone + PartialEq + 'static, K: Hash + Eq + Clone + 'static> Rows<T, K> {
    /// The rows of `items`: the rows of keys that stay are kept (their item
    /// and index updated), new ones made or left pending, the others disposed.
    ///
    /// A list mostly changes at one place (a row's item, a row added at the
    /// end), so the rows are first passed in order, each kept while the key
    /// in its place is its own: no map, and nothing written for a row whose
    /// item is equal. Only from the first place whose key is another are
    /// the rows left looked up by key.
    fn update(rows: &Rc<Self>, items: Vec<T>) {
        let mut old = rows.state.take().into_iter();
        let mut new_rows = Vec::with_capacity(items.len());
        let mut items = items.into_iter().enumerate();
        // The first item that is not the row in its place, with its key.
        let mut first = None;
        // With a key twice among the rows, a map of them all decides which
        // row of that key stays, as it always did.
        let mut by_key = !rows.distinct.get();
        if !by_key {
            for (index, item) in items.by_ref() {
                let key = (rows.key)(&item);
                if old.as_slice().first().is_none_or(|row| row.key != key) {
                    first = Some((index, item, key));
                    by_key = true;
                    break;
                }
                let Some(mut row) = old.next() else { break };
                // (Its index is its place already.)
                follow_row(&mut row, item, index, false);
                new_rows.push(row);
            }
        }
        // Where the rows made are, as many as are compared with the others.
        let mut made = Vec::new();
        if by_key {
            let mut left: HashMap<K, Row<T, K>> = HashMap::default();
            for row in old.by_ref() {
                // The map holds the last row of a repeated key (the model
                // the random oracle checks). The row it replaces can never
                // be found again: dispose it now rather than leak its owner.
                if let Some(replaced) = left.insert(row.key.clone(), row) {
                    replaced.dispose();
                }
            }
            let rest = items.map(|(index, item)| {
                let key = (rows.key)(&item);
                (index, item, key)
            });
            let lazy = super::reactive::lazy_rows() && rows.culling.get();
            for (index, item, key) in first.into_iter().chain(rest) {
                // A key twice: the second is a row of its own.
                match left.remove(&key) {
                    Some(mut row) => {
                        follow_row(&mut row, item, index, true);
                        new_rows.push(row);
                    }
                    None => {
                        let id = rows.next.get();
                        rows.next.set(id + 1);
                        let row = if lazy && index >= EAGER_ROWS {
                            Self::pending(rows, id, index, item, key)
                        } else {
                            rows.materialized(id, index, item, key)
                        };
                        if made.len() <= MADE_COMPARED {
                            made.push(new_rows.len());
                        }
                        new_rows.push(row);
                    }
                }
            }
            for row in left.into_values() {
                row.dispose();
            }
        }
        // The items ended before the rows did.
        for row in old {
            row.dispose();
        }
        // The rows kept have keys that differ (they were in their places, or
        // came out of the map); a row made may have the key of any other.
        rows.distinct.set(
            made.len() <= MADE_COMPARED
                && made.iter().all(|&at| {
                    let key = &new_rows[at].key;
                    new_rows
                        .iter()
                        .enumerate()
                        .all(|(other, row)| other == at || row.key != *key)
                }),
        );
        rows.by_id.borrow_mut().clear();
        rows.by_id
            .borrow_mut()
            .extend(new_rows.iter().enumerate().map(|(at, row)| (row.id, at)));
        rows.state.replace(new_rows);
    }

    /// Renders every row still pending: nothing culls them any longer.
    /// Batched, the rows project together rather than once per row.
    fn drain_pending(&self) {
        let ids: Vec<u64> = self
            .state
            .borrow()
            .iter()
            .filter_map(|row| matches!(row.state, RowState::Pending(_)).then_some(row.id))
            .collect();
        if ids.is_empty() {
            return;
        }
        super::batch(|| {
            for id in ids {
                self.materialize(id);
            }
        });
    }

    /// A row rendered now, as `each` always made one before lazy rows.
    fn materialized(&self, id: u64, index: usize, item: T, key: K) -> Row<T, K> {
        let (owner, (item, index, elements)) = create_root(|| {
            let item = signal(item);
            let index = signal(index);
            let elements = (self.row)(item.read_only(), index.read_only());
            (item, index, elements)
        });
        Row {
            id,
            key,
            state: RowState::Materialized(MaterializedRow {
                item,
                index,
                owner,
                output: RowOutput::Fresh(elements),
            }),
        }
    }

    /// A row left pending behind a lightweight placeholder. Its materializer
    /// owns only a weak rows reference: the core may keep it until the
    /// placeholder node is released without keeping the rows alive.
    fn pending(rows: &Rc<Self>, id: u64, index: usize, item: T, key: K) -> Row<T, K> {
        let weak = Rc::downgrade(rows);
        let materialize: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(rows) = weak.upgrade() {
                rows.materialize(id);
            }
        });
        let mut element = ElNode::new(Tag::View);
        element.row_placeholder = Some(materialize);
        Row {
            id,
            key,
            state: RowState::Pending(Box::new(PendingRow {
                item,
                index,
                element: Some(AnyElement(element)),
                placeholder_key: placeholder_key(id),
            })),
        }
    }

    /// The rows as elements for their region. Fresh rows are handed out once;
    /// rows already handed out are kept by key. Materializing a row therefore
    /// does not key the list again, as TSX's outputs memo does not.
    fn project(&self, owner: Owner) -> Vec<RegionElement> {
        let mut rows = self.state.borrow_mut();
        let mut out = Vec::with_capacity(rows.len());
        for row in rows.iter_mut() {
            match &mut row.state {
                RowState::Pending(pending) => {
                    let key = pending.placeholder_key.clone();
                    if let Some(mut element) = pending.element.take() {
                        element.0.key = Some(key.clone());
                        out.push(RegionElement::made(owner, element));
                    } else {
                        out.push(RegionElement::Kept(key));
                    }
                }
                RowState::Materialized(materialized) => {
                    if matches!(materialized.output, RowOutput::Fresh(_)) {
                        let fresh = std::mem::replace(
                            &mut materialized.output,
                            RowOutput::Emitted(Vec::new().into_boxed_slice()),
                        );
                        let RowOutput::Fresh(elements) = fresh else {
                            unreachable!("fresh row output")
                        };
                        let keys = show_row(&mut out, row.id, materialized.owner, elements);
                        materialized.output = RowOutput::Emitted(keys);
                    } else {
                        let RowOutput::Emitted(keys) = &materialized.output else {
                            unreachable!("emitted row output")
                        };
                        keep_row(&mut out, keys);
                    }
                }
            }
        }
        out
    }

    /// Renders pending row `id`, if it is still pending. The render may
    /// change the rows itself, so the row is found again afterwards and the
    /// owner of a stale render goes away.
    fn materialize(&self, id: u64) {
        let Some((item, index)) = ({
            let state = self.state.borrow();
            self.by_id.borrow().get(&id).and_then(|&at| {
                let row = state.get(at)?;
                if row.id != id {
                    return None;
                }
                match &row.state {
                    RowState::Pending(pending) => Some((pending.item.clone(), pending.index)),
                    RowState::Materialized(_) => None,
                }
            })
        }) else {
            return;
        };
        let owner = self.owner.get();
        let result = caught(|| {
            super::reactive::create_root_under(owner, || {
                let item = signal(item);
                let index = signal(index);
                let elements = (self.row)(item.read_only(), index.read_only());
                (item, index, elements)
            })
        });
        let (owner, (item, index, elements)) = match result {
            Ok(rendered) => rendered,
            Err(message) => {
                super::reactive::record_failure(owner, message);
                return;
            }
        };
        let mut state = self.state.borrow_mut();
        let at = self.by_id.borrow().get(&id).copied();
        let Some(row) = at.and_then(|at| {
            state
                .get_mut(at)
                .filter(|row| row.id == id && matches!(row.state, RowState::Pending(_)))
        }) else {
            drop(state);
            owner.dispose();
            return;
        };
        row.state = RowState::Materialized(MaterializedRow {
            item,
            index,
            owner,
            output: RowOutput::Fresh(elements),
        });
        drop(state);
        self.bump();
    }

    /// Notifies the output effect, while it lives.
    fn bump(&self) {
        if let Some(version) = self.version.get()
            && version.is_live()
        {
            version.update(|version| *version = version.wrapping_add(1));
        }
    }
}
