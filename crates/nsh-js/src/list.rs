//! The virtualized, recycling list: `<List>` (the `list` of `nsh:rt`) and
//! the rows of Rust components that lay out the app's items (`ListView`).
//!
//! Only rows near the viewport exist: the core decides which and asks for
//! cells (`Host::bind_list`, answered here without JS), and reuses them: a
//! recycled cell gets a new index, its item accessor follows. Positions,
//! columns, sticky headers and viewability are native.

use std::{
    cell::RefCell,
    ffi::{CStr, CString, c_int},
    ptr,
    rc::Rc,
};

use nsh_core::{
    Command, EventKind, NodeId, Op, Prop, Tag,
    geometry::{Percentage, Points},
    list_diff::ListDiff,
    selection::ListItemKey,
};
use rquickjs::qjs;
use rustc_hash::FxHashMap;

use crate::{
    dom,
    reactive::{self, arg},
};

type JsValue = qjs::JSValue;
type JsContext = qjs::JSContext;

const UNDEFINED: JsValue = qjs::JS_UNDEFINED;

/// The host props a list forwards as they are (`viewport` first: the
/// mode decides how the core takes the others).
const FORWARDED: &[&str] = &[
    "viewport",
    "style",
    "testID",
    "horizontal",
    "scrollbar",
    "refreshing",
    "onRefresh",
    "pullValue",
    "refreshIndicator",
    "onLoadMore",
    "onLoadMoreAtStart",
    "onScrollEnd",
    "scrollValue",
    "keyboardDismissMode",
    "numColumns",
    "inverted",
    "alignment",
    "maintainVisibleContentPosition",
    "stickyHeaderIndices",
    "stickyHeaderOffset",
    "contentStyle",
    "contentClass",
    "viewabilityConfig",
    "pagingEnabled",
    "snapToInterval",
    "snapToOffsets",
    "snapToAlignment",
    "decelerationRate",
    "scrollable",
    "bounces",
    "scrollsToTop",
    "smoothWheel",
    "wheelLineHeight",
    "contentInset",
    "scrollbarInset",
    "contentOffset",
    "keyboardShouldPersistTaps",
    "scrollEventThrottle",
    "disableIntervalMomentum",
    "onScroll",
    "onScrollDragStart",
    "onScrollDragEnd",
    "onMomentumStart",
    "onMomentumEnd",
];

/// The props the list itself uses: every other prop the app passes (the
/// test id, accessibility, classes, touch and layout events, ...) goes to
/// the scroll view as it would on a `<Scroll>`, as React Native's
/// `FlatList` passes the rest to its `ScrollView`.
const OWN: &[&str] = &[
    "each",
    "children",
    "ref",
    "keyExtractor",
    "estimatedItemSize",
    "loadMoreThreshold",
    "loadMoreAtStartThreshold",
    "initialScrollIndex",
    "initialScrollAtEnd",
    "onViewableItemsChange",
    "header",
    "footer",
    "empty",
    "separator",
];

/// What the app passes a Rust component's rows (`listItemsProps` of the
/// JS glue): the data and the rows; the component lays them out.
pub(crate) const ITEMS_PROPS: &[&str] = &[
    "each",
    "children",
    "keyExtractor",
    "stickyHeaderIndices",
    "initialScrollIndex",
    "initialScrollAtEnd",
    "onViewableItemsChange",
    "viewabilityConfig",
    "refreshing",
    "onRefresh",
    "onLoadMore",
    "loadMoreThreshold",
    "header",
    "footer",
    "empty",
];

struct Cell {
    node: JsValue,
    /// The index signal.
    index: JsValue,
    owner: u32,
}

struct ListData {
    props: JsValue,
    node: JsValue,
    /// The items memo (`props.each`), which the cells' items read.
    items: JsValue,
    /// How the items changed, for the core.
    diffs: Vec<Rc<ListDiff>>,
    /// The owner the list was made under: cells are made as its roots.
    owner: u32,
    /// Cells by slot.
    cells: Vec<Option<Cell>>,
    /// Owners of the header and footer cells.
    extras: Vec<u32>,
    /// The owner of the empty cell while it shows: disposed with the list
    /// (its root is not owned by the list's owner).
    empty: Option<u32>,
    /// The viewable range reported last, and the latest.
    reported: (i64, i64),
    latest: (i64, i64),
    /// A pending `minimumViewTime` timer's id.
    timer: Option<f64>,
}

/// The lists' part of a context's state: each list by its node id.
#[derive(Default)]
pub(crate) struct Lists {
    map: RefCell<FxHashMap<NodeId, Box<ListData>>>,
}

impl Lists {
    /// Frees the values the lists hold (the state is unregistered).
    pub(crate) fn free_all(&mut self, raw: *mut JsContext) {
        for (_, data) in self.map.borrow_mut().drain() {
            free_data(raw, *data);
        }
    }
}

fn free_data(cx: *mut JsContext, data: ListData) {
    // SAFETY: values the list owned.
    unsafe {
        qjs::JS_FreeValue(cx, data.props);
        qjs::JS_FreeValue(cx, data.node);
        qjs::JS_FreeValue(cx, data.items);
        for cell in data.cells.into_iter().flatten() {
            qjs::JS_FreeValue(cx, cell.node);
            qjs::JS_FreeValue(cx, cell.index);
        }
    }
}

fn lists<'a>(cx: *mut JsContext) -> &'a Lists {
    // SAFETY: a projection of the state's field, by shared reference.
    unsafe { &(*crate::state::state(cx)).lists }
}

fn get(cx: *mut JsContext, obj: JsValue, key: &str) -> JsValue {
    let k = CString::new(key).unwrap_or_default();
    // SAFETY: a property read of a live value.
    unsafe {
        if !qjs::JS_IsObject(obj) {
            return UNDEFINED;
        }
        qjs::JS_GetPropertyStr(cx, obj, k.as_ptr())
    }
}

fn has(cx: *mut JsContext, obj: JsValue, key: &str) -> bool {
    has_prop(cx, obj, key).unwrap_or(false)
}

fn has_prop(cx: *mut JsContext, obj: JsValue, key: &str) -> Result<bool, JsValue> {
    // SAFETY: as `get`.
    unsafe {
        if !qjs::JS_IsObject(obj) {
            return Ok(false);
        }
        let k = CString::new(key).unwrap_or_default();
        let atom = qjs::JS_NewAtom(cx, k.as_ptr());
        let r = qjs::JS_HasProperty(cx, obj, atom);
        qjs::JS_FreeAtom(cx, atom);
        if r < 0 {
            Err(qjs::JS_EXCEPTION)
        } else {
            Ok(r == 1)
        }
    }
}

fn length(cx: *mut JsContext, array: JsValue) -> i64 {
    let mut len: i64 = 0;
    // SAFETY: reads a live value's length (0 for non-arrays).
    unsafe {
        if !qjs::JS_IsArray(array) || qjs::JS_GetLength(cx, array, &mut len) != 0 {
            return 0;
        }
    }
    len
}

fn native(
    cx: *mut JsContext,
    f: unsafe extern "C" fn(
        *mut JsContext,
        JsValue,
        c_int,
        *mut JsValue,
        c_int,
        *mut JsValue,
    ) -> JsValue,
    length: c_int,
    data: &mut [JsValue],
) -> JsValue {
    // SAFETY: the function keeps dups of `data`.
    unsafe {
        qjs::JS_NewCFunctionData(
            cx,
            Some(f),
            length,
            0,
            data.len() as c_int,
            data.as_mut_ptr(),
        )
    }
}

/// `list(props)`: a virtualized list of `props.each`, rendering a row with
/// `props.children(item, index)` per cell.
pub(crate) unsafe extern "C" fn list(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    match render(cx, arg(argc, argv, 0)) {
        Ok(node) => reactive::finish_value(cx, node),
        Err(e) => e,
    }
}

/// Renders a list for `props` (borrowed); the list's node (owned).
pub(crate) fn render(cx: *mut JsContext, props: JsValue) -> Result<JsValue, JsValue> {
    let node = dom::create_element(cx, Tag::List)?;
    let id = dom::node_id(cx, node).expect("a node");
    // SAFETY: dups the list owns.
    let data = Box::new(ListData {
        props: unsafe { qjs::JS_DupValue(cx, props) },
        node: unsafe { qjs::JS_DupValue(cx, node) },
        items: UNDEFINED,
        diffs: Vec::new(),
        owner: reactive::current_owner(cx),
        cells: Vec::new(),
        extras: Vec::new(),
        empty: None,
        reported: (-1, -1),
        latest: (-1, -1),
        timer: None,
    });
    lists(cx).map.borrow_mut().insert(id, data);
    let fail = |e: JsValue| {
        // SAFETY: ours.
        unsafe { qjs::JS_FreeValue(cx, node) };
        e
    };
    // The items: cells move with theirs, and the core learns how they
    // changed (by identity: the common start and end stay), so
    // measurements follow their items.
    let list_id = qjs::JS_NewFloat64(id as f64);
    let func = native(cx, items_run, 1, &mut [list_id, props]);
    let items = reactive::memo(cx, func, false);
    let func = native(cx, splice_run, 0, &mut [node, items, list_id]);
    match lists(cx).map.borrow_mut().get_mut(&id) {
        Some(d) => d.items = items,
        // SAFETY: ours (the list went meanwhile).
        None => unsafe { qjs::JS_FreeValue(cx, items) },
    }
    let r = reactive::render_effect(cx, func);
    // SAFETY: the effect keeps its own value.
    unsafe { qjs::JS_FreeValue(cx, r) };
    // The forwarded props, the estimated size, the end threshold and the
    // host props passed on.
    let rest = rest_names(cx, props).map_err(fail)?;
    // SAFETY: a new array of the previous values.
    let prev = unsafe { qjs::JS_NewArray(cx) };
    let func = native(cx, forward_run, 0, &mut [node, props, prev, rest]);
    // SAFETY: the function keeps dups.
    unsafe {
        qjs::JS_FreeValue(cx, prev);
        qjs::JS_FreeValue(cx, rest);
    }
    let r = reactive::render_effect(cx, func);
    unsafe { qjs::JS_FreeValue(cx, r) };
    // Header and footer cells (always rendered), and the empty one.
    for (role, key) in [("header", "header"), ("footer", "footer")] {
        if has(cx, props, key) {
            let owner = extra_cell(cx, id, role, key).map_err(fail)?;
            if let Some(d) = lists(cx).map.borrow_mut().get_mut(&id) {
                d.extras.push(owner);
            }
        }
    }
    let items = lists(cx).map.borrow().get(&id).map(|d| d.items);
    if has(cx, props, "empty")
        && let Some(items) = items
    {
        // SAFETY: a placeholder for the empty cell's state (owner, node).
        let state = unsafe { qjs::JS_NewArray(cx) };
        let func = native(cx, empty_run, 0, &mut [node, props, state, items]);
        unsafe { qjs::JS_FreeValue(cx, state) };
        let r = reactive::render_effect(cx, func);
        unsafe { qjs::JS_FreeValue(cx, r) };
    }
    if has(cx, props, "onViewableItemsChange") {
        let mut data = [qjs::JS_NewFloat64(id as f64)];
        let on = native(cx, on_viewable, 1, &mut data);
        let r = dom::set_handler(cx, id, EventKind::ViewableItemsChange, on);
        unsafe { qjs::JS_FreeValue(cx, on) };
        r.map_err(fail)?;
    }
    let initial = get(cx, props, "initialScrollIndex");
    let at_end = get(cx, props, "initialScrollAtEnd");
    // SAFETY: these live values are read and released before queuing the op.
    let initial_command = unsafe {
        let command = if qjs::JS_ToBool(cx, at_end) > 0 {
            Some(Command::ScrollToEnd { animated: false })
        } else if qjs::JS_IsNumber(initial) {
            let mut index = 0f64;
            qjs::JS_ToFloat64(cx, &mut index, initial);
            Some(Command::ScrollToIndex {
                index: index.max(0.0) as u32,
                animated: false,
                view_position: Percentage(0.0),
                view_offset: Points::ZERO,
            })
        } else {
            None
        };
        qjs::JS_FreeValue(cx, initial);
        qjs::JS_FreeValue(cx, at_end);
        command
    };
    if let Some(command) = initial_command {
        dom::push_op(cx, Op::Command { id, command }).map_err(fail)?;
    }
    let ref_ = get(cx, props, "ref");
    // SAFETY: a live value, called untracked with the node.
    unsafe {
        if qjs::JS_IsFunction(cx, ref_) {
            let mut args = [node];
            let r = reactive::untracked_with(cx, || {
                qjs::JS_Call(cx, ref_, UNDEFINED, 1, args.as_mut_ptr())
            });
            qjs::JS_FreeValue(cx, ref_);
            if qjs::JS_IsException(r) {
                return Err(fail(r));
            }
            qjs::JS_FreeValue(cx, r);
        } else {
            qjs::JS_FreeValue(cx, ref_);
        }
    }
    // Gone with its owner: the cells and the binding.
    let cleanup = native(cx, dispose, 0, &mut [qjs::JS_NewFloat64(id as f64)]);
    let mut args = [cleanup];
    // SAFETY: registers the cleanup on the current owner.
    unsafe {
        let r = reactive::on_cleanup(cx, UNDEFINED, 1, args.as_mut_ptr());
        qjs::JS_FreeValue(cx, r);
        qjs::JS_FreeValue(cx, cleanup);
    }
    Ok(node)
}

unsafe extern "C" fn dispose(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    let mut id = 0f64;
    // SAFETY: one data value, the list's id.
    unsafe { qjs::JS_ToFloat64(cx, &mut id, *data) };
    let Some(data) = lists(cx).map.borrow_mut().remove(&(id as NodeId)) else {
        return UNDEFINED;
    };
    for cell in data.cells.iter().flatten() {
        reactive::dispose_owner(cx, cell.owner);
    }
    for &owner in data.extras.iter().chain(&data.empty) {
        reactive::dispose_owner(cx, owner);
    }
    free_data(cx, *data);
    UNDEFINED
}

fn set(cx: *mut JsContext, node: JsValue, name: &str, value: JsValue) -> Result<(), JsValue> {
    let r = dom::set_prop_value(cx, node, name, value);
    // SAFETY: ours.
    unsafe { qjs::JS_FreeValue(cx, value) };
    r
}

/// A run of the items memo: the items, once the cells moved with theirs
/// (as the core moves them, and Rust lists' `move_rows`): otherwise each
/// shows the item now at its old index until it is bound again.
unsafe extern "C" fn items_run(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: two data values; values got are freed or returned.
    unsafe {
        let (list, props) = (*data, *data.add(1));
        let old = arg(argc, argv, 0);
        let next = get(cx, props, "each");
        if qjs::JS_IsException(next) {
            return next;
        }
        let (old_len, next_len) = (length(cx, old), length(cx, next));
        if old_len > 0 && !qjs::JS_IsStrictEqual(cx, old, next) {
            let max = old_len.min(next_len);
            // With a `keyExtractor`, rows are the same when their keys
            // are: apps that rebuild their rows (new objects, same keys)
            // keep the rows' measurements and the reader's place.
            let key_of = get(cx, props, "keyExtractor");
            let keyed = qjs::JS_IsFunction(cx, key_of);
            let key = |item: JsValue, i: i64| {
                let mut args = [qjs::JS_DupValue(cx, item), qjs::JS_NewFloat64(i as f64)];
                let k = qjs::JS_Call(cx, key_of, UNDEFINED, 2, args.as_mut_ptr());
                qjs::JS_FreeValue(cx, args[0]);
                k
            };
            let same = |i: i64, j: i64| {
                let a = qjs::JS_GetPropertyInt64(cx, old, i);
                let b = qjs::JS_GetPropertyInt64(cx, next, j);
                let mut s = qjs::JS_IsStrictEqual(cx, a, b);
                if !s && keyed {
                    let (ka, kb) = (key(a, i), key(b, j));
                    s = !qjs::JS_IsException(ka)
                        && !qjs::JS_IsException(kb)
                        && qjs::JS_IsStrictEqual(cx, ka, kb);
                    for k in [ka, kb] {
                        if qjs::JS_IsException(k) {
                            qjs::JS_FreeValue(cx, qjs::JS_GetException(cx));
                        } else {
                            qjs::JS_FreeValue(cx, k);
                        }
                    }
                }
                qjs::JS_FreeValue(cx, a);
                qjs::JS_FreeValue(cx, b);
                s
            };
            let mut start = 0;
            while start < max && same(start, start) {
                start += 1;
            }
            let mut end = 0;
            while end < max - start && same(old_len - 1 - end, next_len - 1 - end) {
                end += 1;
            }
            let removed = old_len - start - end;
            let inserted = next_len - start - end;
            let splice = || {
                ListDiff::splice(
                    old_len as u32,
                    start as u32,
                    removed as u32,
                    inserted as u32,
                )
            };
            // Rows on both sides of the change are matched by key: the rows
            // that stay keep their cells and measurements wherever they go
            // (one moved to the top, the rows it passed, a window of rows
            // that slides), and the viewport its rows.
            let diff = if removed > 0 && inserted > 0 {
                // The keys stay alive until they are compared: an object's
                // is its address, which a freed key's memory could reuse.
                let (mut atoms, mut held) = (Vec::new(), Vec::new());
                let mut keys = |array: JsValue, from: i64, to: i64| {
                    (from..to)
                        .map(|i| {
                            let item = qjs::JS_GetPropertyInt64(cx, array, i);
                            let k = if keyed {
                                key(item, i)
                            } else {
                                qjs::JS_DupValue(cx, item)
                            };
                            qjs::JS_FreeValue(cx, item);
                            let token = item_key(cx, k);
                            if qjs::JS_IsException(k) {
                                qjs::JS_FreeValue(cx, qjs::JS_GetException(cx));
                            } else {
                                held.push(k);
                            }
                            if let Some(ItemKey::Atom(atom)) = token {
                                atoms.push(atom);
                            }
                            token
                        })
                        .collect::<Vec<_>>()
                };
                let old_keys = keys(old, start, old_len - end);
                let next_keys = keys(next, start, next_len - end);
                let diff = ListDiff::new_partial(&old_keys, &next_keys)
                    .map(|d| d.widened(start as u32, end as u32));
                for atom in atoms {
                    qjs::JS_FreeAtom(cx, atom);
                }
                for k in held {
                    qjs::JS_FreeValue(cx, k);
                }
                diff.unwrap_or_else(splice)
            } else {
                splice()
            };
            let diff = Rc::new(diff);
            qjs::JS_FreeValue(cx, key_of);
            if removed > 0 || inserted > 0 {
                let mut id = 0f64;
                qjs::JS_ToFloat64(cx, &mut id, list);
                let indices: Vec<JsValue> =
                    match lists(cx).map.borrow_mut().get_mut(&(id as NodeId)) {
                        Some(d) => {
                            d.diffs.push(Rc::clone(&diff));
                            d.cells
                                .iter()
                                .flatten()
                                .map(|c| qjs::JS_DupValue(cx, c.index))
                                .collect()
                        }
                        None => Vec::new(),
                    };
                // Where each cell's row is now (a removed row's cell keeps
                // its index until it is bound), found for all the cells in
                // one pass over the runs: after a sort there is a run per row.
                let olds: Vec<Option<u32>> = indices
                    .iter()
                    .map(|&index| {
                        reactive::peek_number(cx, index)
                            .filter(|&i| i >= 0.0)
                            .map(|i| i as u32)
                    })
                    .collect();
                let news = new_indices_of(&diff, &olds);
                for ((index, old), new) in indices.into_iter().zip(olds).zip(news) {
                    if let (Some(old), Some(new)) = (old, new)
                        && new != old
                    {
                        reactive::set_signal(cx, index, qjs::JS_NewFloat64(new as f64));
                    }
                    qjs::JS_FreeValue(cx, index);
                }
            }
        }
        next
    }
}

/// The new index of each of `olds` (old row indices) under `diff`, `None`
/// for a row removed or no row: [`ListDiff::new_index`] for them all in one
/// pass over the runs, O(runs + olds × log olds) instead of O(runs × olds).
fn new_indices_of(diff: &ListDiff, olds: &[Option<u32>]) -> Vec<Option<u32>> {
    let mut out = vec![None; olds.len()];
    let mut sorted: Vec<(u32, usize)> = olds
        .iter()
        .enumerate()
        .filter_map(|(n, old)| Some(((*old)?, n)))
        .collect();
    if sorted.is_empty() {
        return out;
    }
    sorted.sort_unstable();
    let mut at = 0;
    for run in &diff.runs {
        if let Some(from) = run.from() {
            let start = sorted.partition_point(|&(old, _)| old < from);
            for &(old, n) in &sorted[start..] {
                if old >= from + run.len() {
                    break;
                }
                out[n] = Some(at + old - from);
            }
        }
        at += run.len();
    }
    out
}

/// What `===` compares a row's key by, where it can be looked up: a string
/// by its atom (one per content), an object by identity (its address: the
/// key must stay alive while it is compared), a number by its value. Other
/// keys (a symbol, `NaN`) are never found again: such rows change as one
/// splice, as before.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ItemKey {
    Atom(qjs::JSAtom),
    Object(usize),
    Number(u64),
}

/// `key`'s [`ItemKey`] (borrowed; an atom made is the caller's).
fn item_key(cx: *mut JsContext, key: JsValue) -> Option<ItemKey> {
    // SAFETY: inline tag and pointer reads of a live value, an atom made of
    // a string (owned by the caller) or a pending exception cleared.
    unsafe {
        if qjs::JS_IsObject(key) {
            return Some(ItemKey::Object(qjs::JS_VALUE_GET_PTR(key) as usize));
        }
        if qjs::JS_IsString(key) {
            let atom = qjs::JS_ValueToAtom(cx, key);
            if atom != qjs::JS_ATOM_NULL {
                return Some(ItemKey::Atom(atom));
            }
            qjs::JS_FreeValue(cx, qjs::JS_GetException(cx));
            return None;
        }
        if qjs::JS_IsNumber(key) {
            let mut n = 0f64;
            qjs::JS_ToFloat64(cx, &mut n, key);
            // `===`: NaN is no row's key twice; 0 and -0 are one.
            return (!n.is_nan()).then(|| ItemKey::Number(if n == 0.0 { 0 } else { n.to_bits() }));
        }
    }
    None
}

/// A run of the items effect: tells the core how the items changed and
/// their count.
unsafe extern "C" fn splice_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: three data values; values got are freed.
    unsafe {
        let (node, items, list) = (*data, *data.add(1), *data.add(2));
        let next = qjs::JS_Call(cx, items, UNDEFINED, 0, ptr::null_mut());
        if qjs::JS_IsException(next) {
            return next;
        }
        let len = length(cx, next);
        qjs::JS_FreeValue(cx, next);
        let mut id = 0f64;
        qjs::JS_ToFloat64(cx, &mut id, list);
        let diffs = lists(cx)
            .map
            .borrow_mut()
            .get_mut(&(id as NodeId))
            .map(|d| std::mem::take(&mut d.diffs))
            .unwrap_or_default();
        if let Some(id) = dom::node_id(cx, node) {
            for diff in diffs {
                let prop = Prop::ListDiff(diff);
                if let Err(e) = dom::push_op(cx, Op::SetProp { id, prop }) {
                    return e;
                }
            }
        }
        if let Err(e) = set(cx, node, "count", qjs::JS_NewFloat64(len as f64)) {
            return e;
        }
        UNDEFINED
    }
}

/// A run of the forwarding effect: sends the props that changed.
unsafe extern "C" fn forward_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: four data values; the array keeps dups of the values.
    unsafe {
        let (node, props, prev, rest) = (*data, *data.add(1), *data.add(2), *data.add(3));
        let names = FORWARDED.iter().map(|&n| (n, n)).chain([
            ("estimatedItemSize", "estimatedItemSize"),
            ("loadMoreThreshold", "loadMoreThreshold"),
            ("loadMoreAtStartThreshold", "loadMoreAtStartThreshold"),
        ]);
        let mut at = 0;
        for (wire, key) in names {
            if let Err(e) = forward(cx, node, props, prev, at, wire, key) {
                return e;
            }
            at += 1;
        }
        for i in 0..length(cx, rest) {
            let name = qjs::JS_GetPropertyInt64(cx, rest, i);
            let s = qjs::JS_ToCString(cx, name);
            qjs::JS_FreeValue(cx, name);
            if s.is_null() {
                return qjs::JS_EXCEPTION;
            }
            let result = match CStr::from_ptr(s).to_str() {
                Ok(key) => forward(cx, node, props, prev, at, key, key),
                Err(_) => Ok(()),
            };
            qjs::JS_FreeCString(cx, s);
            if let Err(e) = result {
                return e;
            }
            at += 1;
        }
        UNDEFINED
    }
}

/// Sends prop `wire` of the list (`props[key]`) when it changed from the
/// value kept at `prev[at]`.
fn forward(
    cx: *mut JsContext,
    node: JsValue,
    props: JsValue,
    prev: JsValue,
    at: u32,
    wire: &str,
    key: &str,
) -> Result<(), JsValue> {
    let mut value = get(cx, props, key);
    // SAFETY: inline checks and reads of live values; `prev` keeps the
    // value, the old one is freed.
    unsafe {
        if qjs::JS_IsException(value) {
            return Err(value);
        }
        if qjs::JS_IsUndefined(value) || qjs::JS_IsNull(value) {
            value = match wire {
                "estimatedItemSize" => qjs::JS_NewFloat64(50.0),
                "loadMoreThreshold" | "loadMoreAtStartThreshold" => qjs::JS_NewFloat64(1.0),
                _ => value,
            };
        }
        let old = qjs::JS_GetPropertyUint32(cx, prev, at);
        let first = qjs::JS_IsUndefined(old)
            && !matches!(
                wire,
                "estimatedItemSize" | "loadMoreThreshold" | "loadMoreAtStartThreshold"
            );
        let result = if qjs::JS_IsStrictEqual(cx, old, value) || first && qjs::JS_IsUndefined(value)
        {
            Ok(())
        } else {
            dom::set_prop_with_prev(cx, node, wire, value, old)
        };
        qjs::JS_FreeValue(cx, old);
        qjs::JS_SetPropertyUint32(cx, prev, at, value);
        result
    }
}

/// The names of the props in `props` (borrowed) the list passes on to its
/// scroll view (all but its own and the ones it forwards by name), as an
/// array (owned). Read once: compiled JSX gives a list the same props for
/// its whole life, their values change behind getters.
fn rest_names(cx: *mut JsContext, props: JsValue) -> Result<JsValue, JsValue> {
    // SAFETY: a new array; an enumeration of a live object's own names,
    // freed after use.
    unsafe {
        let out = qjs::JS_NewArray(cx);
        if !qjs::JS_IsObject(props) {
            return Ok(out);
        }
        let mut tab: *mut qjs::JSPropertyEnum = ptr::null_mut();
        let mut len: u32 = 0;
        if qjs::JS_GetOwnPropertyNames(
            cx,
            &mut tab,
            &mut len,
            props,
            (qjs::JS_GPN_STRING_MASK | qjs::JS_GPN_ENUM_ONLY) as c_int,
        ) != 0
        {
            qjs::JS_FreeValue(cx, out);
            return Err(qjs::JS_EXCEPTION);
        }
        let mut n = 0;
        for j in 0..len as usize {
            let name = qjs::JS_AtomToString(cx, (*tab.add(j)).atom);
            let s = qjs::JS_ToCString(cx, name);
            let pass = !s.is_null()
                && CStr::from_ptr(s)
                    .to_str()
                    .is_ok_and(|name| !OWN.contains(&name) && !FORWARDED.contains(&name));
            if !s.is_null() {
                qjs::JS_FreeCString(cx, s);
            }
            if pass {
                qjs::JS_SetPropertyUint32(cx, out, n, name);
                n += 1;
            } else {
                qjs::JS_FreeValue(cx, name);
            }
        }
        qjs::JS_FreePropertyEnum(cx, tab, len);
        Ok(out)
    }
}

/// A list slot's value: a component is called, an element used as is.
unsafe extern "C" fn slot_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: two data values (props, key); values got are freed.
    unsafe {
        let (props, key) = (*data, *data.add(1));
        let Some(key) = dom::string_arg(cx, key) else {
            return qjs::JS_EXCEPTION;
        };
        let value = get(cx, props, &key);
        slot(cx, value)
    }
}

/// `value` (owned) as a list slot renders it.
fn slot(cx: *mut JsContext, value: JsValue) -> JsValue {
    // `<If>` and `<Each>` are memos: called here, untracked, the slot would
    // keep their first value; the insert tracks them.
    let (signal, memo) = reactive::signal_kind(cx, value);
    // SAFETY: an inline check; a component is called untracked.
    unsafe {
        if qjs::JS_IsFunction(cx, value) && dom::node_id(cx, value).is_none() && !signal && !memo {
            let mut args = [qjs::JS_NewObject(cx)];
            let r = reactive::untracked_with(cx, || {
                qjs::JS_Call(cx, value, UNDEFINED, 1, args.as_mut_ptr())
            });
            qjs::JS_FreeValue(cx, args[0]);
            qjs::JS_FreeValue(cx, value);
            return r;
        }
    }
    value
}

/// A cell of role `role` (`header`, `footer`) showing `props[key]`, made as
/// a root under the list's owner; returns the root.
fn extra_cell(cx: *mut JsContext, id: NodeId, role: &str, key: &str) -> Result<u32, JsValue> {
    let (props, list, owner) = {
        let map = lists(cx).map.borrow();
        let d = &map[&id];
        (d.props, d.node, d.owner)
    };
    let (root, r) = reactive::with_root_under(cx, owner, || -> Result<(), JsValue> {
        let cell = dom::create_element(cx, Tag::Cell)?;
        let guard = Guard(cx, cell);
        set(cx, cell, "slot", new_string(cx, role))?;
        dom::insert_node(cx, list, cell, None)?;
        let key = new_string(cx, key);
        let reader = native(cx, slot_run, 0, &mut [props, key]);
        // SAFETY: ours.
        unsafe { qjs::JS_FreeValue(cx, key) };
        let r = dom::insert_value_at(cx, cell, reader, None);
        unsafe { qjs::JS_FreeValue(cx, reader) };
        drop(guard);
        r
    });
    r.map(|()| root)
}

/// A JS value freed when dropped.
struct Guard(*mut JsContext, JsValue);

impl Guard {
    fn into_raw(self) -> JsValue {
        let value = self.1;
        std::mem::forget(self);
        value
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // SAFETY: ours.
        unsafe { qjs::JS_FreeValue(self.0, self.1) };
    }
}

fn new_string(cx: *mut JsContext, s: &str) -> JsValue {
    // SAFETY: a new string.
    unsafe { qjs::JS_NewStringLen(cx, s.as_ptr().cast(), s.len() as _) }
}

/// The empty cell's effect: shown while there are no items. Its state is
/// an array: [owner, cell node].
unsafe extern "C" fn empty_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: four data values; values got are freed.
    unsafe {
        let (list, props, state, items) = (*data, *data.add(1), *data.add(2), *data.add(3));
        let each = qjs::JS_Call(cx, items, UNDEFINED, 0, ptr::null_mut());
        if qjs::JS_IsException(each) {
            return each;
        }
        let empty = length(cx, each) == 0;
        qjs::JS_FreeValue(cx, each);
        let shown = length(cx, state) > 0;
        if empty && !shown {
            let Some(id) = dom::node_id(cx, list) else {
                return UNDEFINED;
            };
            let owner = lists(cx).map.borrow().get(&id).map(|d| d.owner);
            let Some(owner) = owner else {
                return UNDEFINED;
            };
            let mut cell_node = UNDEFINED;
            let (root, r) = reactive::untracked_with(cx, || {
                reactive::with_root_under(cx, owner, || -> Result<(), JsValue> {
                    let cell = dom::create_element(cx, Tag::Cell)?;
                    cell_node = cell;
                    set(cx, cell, "slot", new_string(cx, "empty"))?;
                    dom::insert_node(cx, list, cell, None)?;
                    let key = new_string(cx, "empty");
                    let reader = native(cx, slot_run, 0, &mut [props, key]);
                    qjs::JS_FreeValue(cx, key);
                    let r = dom::insert_value_at(cx, cell, reader, None);
                    qjs::JS_FreeValue(cx, reader);
                    r
                })
            });
            if let Some(d) = lists(cx).map.borrow_mut().get_mut(&id) {
                d.empty = Some(root);
            }
            qjs::JS_SetPropertyUint32(cx, state, 0, qjs::JS_NewFloat64(root as f64));
            qjs::JS_SetPropertyUint32(cx, state, 1, cell_node);
            if let Err(e) = r {
                return e;
            }
        } else if !empty && shown {
            let owner = qjs::JS_GetPropertyUint32(cx, state, 0);
            let cell = qjs::JS_GetPropertyUint32(cx, state, 1);
            let mut root = 0f64;
            qjs::JS_ToFloat64(cx, &mut root, owner);
            if let Some(id) = dom::node_id(cx, list)
                && let Some(d) = lists(cx).map.borrow_mut().get_mut(&id)
            {
                d.empty = None;
            }
            reactive::dispose_owner(cx, root as u32);
            let r = dom::remove_node(cx, list, cell);
            qjs::JS_FreeValue(cx, cell);
            qjs::JS_FreeValue(cx, owner);
            qjs::JS_SetPropertyStr(cx, state, c"length".as_ptr(), qjs::JS_NewFloat64(0.0));
            if let Err(e) = r {
                return e;
            }
        }
        UNDEFINED
    }
}

/// Answers the core's request for rows: `(slot, item index)` pairs. `None`
/// when `list` is not one of these lists.
pub(crate) fn bind(
    cx: *mut JsContext,
    list: NodeId,
    binds: &[(u32, u32)],
) -> Option<Result<(), ()>> {
    if !lists(cx).map.borrow().contains_key(&list) {
        return None;
    }
    let mut failed = false;
    reactive::batch_with(cx, || {
        for &(slot, index) in binds {
            let existing = {
                let map = lists(cx).map.borrow();
                let Some(d) = map.get(&list) else {
                    break;
                };
                d.cells
                    .get(slot as usize)
                    .and_then(|c| c.as_ref().map(|c| c.index))
            };
            match existing {
                Some(signal) => {
                    if reactive::peek_number(cx, signal) != Some(index as f64) {
                        reactive::set_signal(cx, signal, qjs::JS_NewFloat64(index as f64));
                    }
                }
                // The data shrank after the core asked for this row: a new
                // cell has no previous item to fall back on, so make none.
                // The core unbinds the slot once it sees the new count.
                None if !in_range(cx, list, index) => {}
                None => {
                    if let Err(e) = make_cell(cx, list, slot, index) {
                        // SAFETY: the pending exception is reported below.
                        let _ = e;
                        failed = true;
                    }
                }
            }
        }
    });
    let r = reactive::finish_value(cx, UNDEFINED);
    // SAFETY: an inline tag check.
    if unsafe { qjs::JS_IsException(r) } {
        failed = true;
    }
    // After the batch: the cells' new content is in the queue already.
    for &(slot, index) in binds {
        let node = lists(cx)
            .map
            .borrow()
            .get(&list)
            .and_then(|d| d.cells.get(slot as usize))
            .and_then(|c| c.as_ref().map(|c| c.node));
        if let Some(node) = node
            && set(cx, node, "cellIndex", qjs::JS_NewFloat64(index as f64)).is_err()
        {
            failed = true;
        }
    }
    Some(if failed { Err(()) } else { Ok(()) })
}

/// Whether `index` is within the list's current data.
fn in_range(cx: *mut JsContext, list: NodeId, index: u32) -> bool {
    let Some(items) = lists(cx).map.borrow().get(&list).map(|d| d.items) else {
        return false;
    };
    // SAFETY: the items getter, called untracked; the result is freed.
    let each = reactive::untracked_with(cx, || unsafe {
        qjs::JS_Call(cx, items, UNDEFINED, 0, ptr::null_mut())
    });
    let len = length(cx, each);
    unsafe { qjs::JS_FreeValue(cx, each) };
    (index as i64) < len
}

/// A new cell for `slot`, showing item `first`.
fn make_cell(cx: *mut JsContext, list: NodeId, slot: u32, first: u32) -> Result<(), JsValue> {
    // SAFETY: duplicate the list's owned JS handles before running user code
    // so mid-render list disposal cannot free props/items/list_node while this
    // call is still on the stack.
    let (props, items, list_node, owner) = {
        let map = lists(cx).map.borrow();
        let Some(d) = map.get(&list) else {
            return Ok(());
        };
        unsafe {
            (
                Guard(cx, qjs::JS_DupValue(cx, d.props)),
                Guard(cx, qjs::JS_DupValue(cx, d.items)),
                Guard(cx, qjs::JS_DupValue(cx, d.node)),
                d.owner,
            )
        }
    };
    let mut made = None;
    let (root, r) = reactive::with_root_under(cx, owner, || -> Result<(), JsValue> {
        let index = Guard(
            cx,
            reactive::new_signal(cx, qjs::JS_NewFloat64(first as f64)),
        );
        let item_fn = native(cx, item_run, 0, &mut [items.1, index.1]);
        let item = Guard(cx, reactive::memo(cx, item_fn, false));
        // The eager item memo can read a getter on `each[first]` that disposes the list.
        if !lists(cx).map.borrow().contains_key(&list) {
            return Ok(());
        }
        let cell = dom::create_element(cx, Tag::Cell)?;
        let index_val = index.into_raw();
        made = Some((cell, index_val));
        set(cx, cell, "slot", qjs::JS_NewFloat64(slot as f64))?;
        dom::insert_node(cx, list_node.1, cell, None)?;
        let children = Guard(cx, get(cx, props.1, "children"));
        if unsafe { qjs::JS_IsException(children.1) } {
            return Err(children.1);
        }
        if !lists(cx).map.borrow().contains_key(&list) {
            return Ok(());
        }
        let mut args = [item.1, index_val];
        // SAFETY: the row function, called untracked; values are freed.
        let content = Guard(
            cx,
            reactive::untracked_with(cx, || unsafe {
                qjs::JS_Call(cx, children.1, UNDEFINED, 2, args.as_mut_ptr())
            }),
        );
        drop(children);
        drop(item);
        if unsafe { qjs::JS_IsException(content.1) } {
            return Err(content.1);
        }
        // Rendering the row can dispose the list and free its state.
        if !lists(cx).map.borrow().contains_key(&list) {
            return Ok(());
        }
        let has_separator = has_prop(cx, props.1, "separator")?;
        if !lists(cx).map.borrow().contains_key(&list) {
            return Ok(());
        }
        if has_separator {
            // SAFETY: a placeholder for the separator once made.
            let holder = Guard(cx, unsafe { qjs::JS_NewArray(cx) });
            let owner = qjs::JS_NewFloat64(reactive::current_owner(cx) as f64);
            let list_id = qjs::JS_NewFloat64(list as f64);
            let between = Guard(
                cx,
                native(
                    cx,
                    separated_run,
                    0,
                    &mut [
                        content.1, props.1, index_val, holder.1, owner, items.1, list_id,
                    ],
                ),
            );
            dom::insert_value_at(cx, cell, between.1, None)
        } else {
            dom::insert_value_at(cx, cell, content.1, None)
        }
    });
    match made {
        Some((node, index)) => {
            let mut map = lists(cx).map.borrow_mut();
            match map.get_mut(&list) {
                Some(d) => {
                    let slot = slot as usize;
                    if d.cells.len() <= slot {
                        d.cells.resize_with(slot + 1, || None);
                    }
                    d.cells[slot] = Some(Cell {
                        node,
                        index,
                        owner: root,
                    });
                }
                None => {
                    drop(map);
                    // Dispose the cell's standalone reactive root so cleanups
                    // registered before disposal run and memos do not leak.
                    reactive::dispose_owner(cx, root);
                    // SAFETY: ours (the list went meanwhile).
                    unsafe {
                        qjs::JS_FreeValue(cx, node);
                        qjs::JS_FreeValue(cx, index);
                    }
                }
            }
        }
        None => {
            reactive::dispose_owner(cx, root);
        }
    }
    r
}

/// A cell's item: `items()[index()]`, or the last one past the end (the
/// data shrank before the core unbound the cell).
unsafe extern "C" fn item_run(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: two data values; values got are freed or returned.
    unsafe {
        let (items, index) = (*data, *data.add(1));
        let i = qjs::JS_Call(cx, index, UNDEFINED, 0, ptr::null_mut());
        let mut n = 0f64;
        qjs::JS_ToFloat64(cx, &mut n, i);
        qjs::JS_FreeValue(cx, i);
        let each = qjs::JS_Call(cx, items, UNDEFINED, 0, ptr::null_mut());
        let len = length(cx, each);
        let r = if n >= 0.0 && (n as i64) < len {
            qjs::JS_GetPropertyInt64(cx, each, n as i64)
        } else {
            qjs::JS_DupValue(cx, arg(argc, argv, 0))
        };
        qjs::JS_FreeValue(cx, each);
        r
    }
}

/// A row with a separator after it (before it in an inverted list), but
/// the last one.
unsafe extern "C" fn separated_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: seven data values; values got are freed or returned.
    unsafe {
        let (content, props, index, holder, items, list_val) = (
            *data,
            *data.add(1),
            *data.add(2),
            *data.add(3),
            *data.add(5),
            *data.add(6),
        );
        let mut list_id = 0f64;
        qjs::JS_ToFloat64(cx, &mut list_id, list_val);
        let list = list_id as NodeId;
        if !lists(cx).map.borrow().contains_key(&list) {
            return UNDEFINED;
        }
        let i = qjs::JS_Call(cx, index, UNDEFINED, 0, ptr::null_mut());
        let mut n = 0f64;
        qjs::JS_ToFloat64(cx, &mut n, i);
        qjs::JS_FreeValue(cx, i);
        let each = qjs::JS_Call(cx, items, UNDEFINED, 0, ptr::null_mut());
        if qjs::JS_IsException(each) {
            return each;
        }
        let len = length(cx, each);
        qjs::JS_FreeValue(cx, each);
        if !lists(cx).map.borrow().contains_key(&list) {
            return UNDEFINED;
        }
        let component = Guard(cx, get(cx, props, "separator"));
        if qjs::JS_IsException(component.1) {
            return component.1;
        }
        // The `separator` getter can dispose the list and destroy this cell's
        // owner; never re-enter a disposed owner or evaluate deferred content.
        if !lists(cx).map.borrow().contains_key(&list) {
            return UNDEFINED;
        }
        let shown = (n as i64) < len - 1
            && !qjs::JS_IsNull(component.1)
            && !qjs::JS_IsUndefined(component.1);
        if !shown {
            return qjs::JS_DupValue(cx, content);
        }
        let mut separator = qjs::JS_GetPropertyUint32(cx, holder, 0);
        if qjs::JS_IsUndefined(separator) {
            let mut owner = 0f64;
            qjs::JS_ToFloat64(cx, &mut owner, *data.add(4));
            drop(component);
            // The cached separator lives with the cell, not this rerunning
            // computation: so does what its getter makes (an `<If>`'s memo).
            separator = nsh_core::reactive::with_owner(reactive::Js(cx), owner as u32, || {
                let next = get(cx, props, "separator");
                if qjs::JS_IsException(next) {
                    return next;
                }
                if !lists(cx).map.borrow().contains_key(&list) {
                    qjs::JS_FreeValue(cx, next);
                    return UNDEFINED;
                }
                slot(cx, next)
            });
            if qjs::JS_IsException(separator) {
                return separator;
            }
            if !lists(cx).map.borrow().contains_key(&list) {
                qjs::JS_FreeValue(cx, separator);
                return UNDEFINED;
            }
            qjs::JS_SetPropertyUint32(cx, holder, 0, qjs::JS_DupValue(cx, separator));
        } else {
            drop(component);
        }
        let inverted = get(cx, props, "inverted");
        if qjs::JS_IsException(inverted) {
            qjs::JS_FreeValue(cx, separator);
            return inverted;
        }
        if !lists(cx).map.borrow().contains_key(&list) {
            qjs::JS_FreeValue(cx, inverted);
            qjs::JS_FreeValue(cx, separator);
            return UNDEFINED;
        }
        let inverted_now = reactive::untracked_with(cx, || qjs::JS_ToBool(cx, inverted) == 1);
        qjs::JS_FreeValue(cx, inverted);
        let mut pair = if inverted_now {
            [separator, qjs::JS_DupValue(cx, content)]
        } else {
            [qjs::JS_DupValue(cx, content), separator]
        };
        qjs::JS_NewArrayFrom(cx, 2, pair.as_mut_ptr())
    }
}

// --- Viewability ------------------------------------------------------------------

unsafe extern "C" fn on_viewable(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    let mut id = 0f64;
    // SAFETY: one data value (the list id); the event's fields are read.
    unsafe { qjs::JS_ToFloat64(cx, &mut id, *data) };
    let id = id as NodeId;
    let event = arg(argc, argv, 0);
    let read = |key: &str| {
        let v = get(cx, event, key);
        let mut n = -1f64;
        // SAFETY: converting a live value; freed after.
        unsafe {
            qjs::JS_ToFloat64(cx, &mut n, v);
            qjs::JS_FreeValue(cx, v);
        }
        n as i64
    };
    let latest = (read("first"), read("last"));
    let props = {
        let mut map = lists(cx).map.borrow_mut();
        let Some(d) = map.get_mut(&id) else {
            return UNDEFINED;
        };
        d.latest = latest;
        // SAFETY: a dup for the reads below.
        unsafe { qjs::JS_DupValue(cx, d.props) }
    };
    let config = get(cx, props, "viewabilityConfig");
    let wait = get(cx, config, "minimumViewTime");
    let mut ms = 0f64;
    // SAFETY: values got are freed.
    unsafe {
        qjs::JS_ToFloat64(cx, &mut ms, wait);
        qjs::JS_FreeValue(cx, wait);
        qjs::JS_FreeValue(cx, config);
        qjs::JS_FreeValue(cx, props);
    }
    if ms.is_nan() || ms <= 0.0 {
        return report(cx, id);
    }
    // Reported once the range stayed `minimumViewTime`.
    let previous = lists(cx)
        .map
        .borrow_mut()
        .get_mut(&id)
        .and_then(|d| d.timer.take());
    let timers = |name: &CStr, args: &mut [JsValue]| -> JsValue {
        // SAFETY: calls a global timer function; values are freed.
        unsafe {
            let global = qjs::JS_GetGlobalObject(cx);
            let f = qjs::JS_GetPropertyStr(cx, global, name.as_ptr());
            let r = qjs::JS_Call(cx, f, UNDEFINED, args.len() as c_int, args.as_mut_ptr());
            qjs::JS_FreeValue(cx, f);
            qjs::JS_FreeValue(cx, global);
            r
        }
    };
    if let Some(timer) = previous {
        let r = timers(c"clearTimeout", &mut [qjs::JS_NewFloat64(timer)]);
        unsafe { qjs::JS_FreeValue(cx, r) };
    }
    let fire = native(cx, report_later, 0, &mut [qjs::JS_NewFloat64(id as f64)]);
    let timer = timers(c"setTimeout", &mut [fire, qjs::JS_NewFloat64(ms)]);
    let mut t = 0f64;
    // SAFETY: values made here are freed.
    unsafe {
        qjs::JS_FreeValue(cx, fire);
        qjs::JS_ToFloat64(cx, &mut t, timer);
        qjs::JS_FreeValue(cx, timer);
    }
    if let Some(d) = lists(cx).map.borrow_mut().get_mut(&id) {
        d.timer = Some(t);
    }
    UNDEFINED
}

unsafe extern "C" fn report_later(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    let mut id = 0f64;
    // SAFETY: one data value (the list id).
    unsafe { qjs::JS_ToFloat64(cx, &mut id, *data) };
    if let Some(d) = lists(cx).map.borrow_mut().get_mut(&(id as NodeId)) {
        d.timer = None;
    }
    report(cx, id as NodeId)
}

/// Calls `onViewableItemsChange` with the items now viewable and those
/// that changed, unless the range is the one reported last.
fn report(cx: *mut JsContext, id: NodeId) -> JsValue {
    let (props, items, (first, last), (prev_first, prev_last)) = {
        let mut map = lists(cx).map.borrow_mut();
        let Some(d) = map.get_mut(&id) else {
            return UNDEFINED;
        };
        if d.latest == d.reported {
            return UNDEFINED;
        }
        let r = (
            // SAFETY: a dup for the reads below.
            unsafe { qjs::JS_DupValue(cx, d.props) },
            unsafe { qjs::JS_DupValue(cx, d.items) },
            d.latest,
            d.reported,
        );
        d.reported = d.latest;
        r
    };
    let each = reactive::untracked_with(cx, || unsafe {
        qjs::JS_Call(cx, items, UNDEFINED, 0, ptr::null_mut())
    });
    // SAFETY: `items` was duped above; free it before returning early on error.
    unsafe { qjs::JS_FreeValue(cx, items) };
    if unsafe { qjs::JS_IsException(each) } {
        unsafe { qjs::JS_FreeValue(cx, props) };
        return each;
    }
    let key_of = get(cx, props, "keyExtractor");
    let len = length(cx, each);
    // SAFETY: tokens are new objects; values got are freed or moved.
    let token = |index: i64, viewable: bool| -> JsValue {
        unsafe {
            let item = qjs::JS_GetPropertyInt64(cx, each, index);
            let key = named_key(cx, key_of, item, index);
            let o = qjs::JS_NewObject(cx);
            qjs::JS_SetPropertyStr(cx, o, c"item".as_ptr(), item);
            qjs::JS_SetPropertyStr(cx, o, c"key".as_ptr(), key);
            qjs::JS_SetPropertyStr(cx, o, c"index".as_ptr(), qjs::JS_NewFloat64(index as f64));
            qjs::JS_SetPropertyStr(
                cx,
                o,
                c"isViewable".as_ptr(),
                if viewable {
                    qjs::JS_TRUE
                } else {
                    qjs::JS_FALSE
                },
            );
            o
        }
    };
    let mut viewable = Vec::new();
    let mut changed = Vec::new();
    if first >= 0 {
        for i in first..=last.min(len - 1) {
            viewable.push(token(i, true));
            if i < prev_first || i > prev_last {
                changed.push(token(i, true));
            }
        }
    }
    if prev_first >= 0 {
        for i in prev_first..=prev_last.min(len - 1) {
            if i < first || i > last {
                changed.push(token(i, false));
            }
        }
    }
    // SAFETY: the info object takes the arrays; the handler is called and
    // values are freed.
    unsafe {
        let info = qjs::JS_NewObject(cx);
        let mut v = viewable;
        let mut c = changed;
        qjs::JS_SetPropertyStr(
            cx,
            info,
            c"viewableItems".as_ptr(),
            qjs::JS_NewArrayFrom(cx, v.len() as c_int, v.as_mut_ptr()),
        );
        qjs::JS_SetPropertyStr(
            cx,
            info,
            c"changed".as_ptr(),
            qjs::JS_NewArrayFrom(cx, c.len() as c_int, c.as_mut_ptr()),
        );
        let handler = get(cx, props, "onViewableItemsChange");
        let mut args = [info];
        let r = if qjs::JS_IsFunction(cx, handler) {
            qjs::JS_Call(cx, handler, UNDEFINED, 1, args.as_mut_ptr())
        } else {
            UNDEFINED
        };
        for v in [handler, info, each, key_of, props] {
            qjs::JS_FreeValue(cx, v);
        }
        r
    }
}

/// The key item `item` at `index` goes by in the events that name items
/// (`onViewableItemsChange`'s tokens, `onSelectionChange`'s ends): the
/// list's `keyExtractor`'s (`key_of`), else the item's `key` or `id`, else
/// its index, as a string. `item` is borrowed; the result is the caller's
/// (an exception when `keyExtractor` throws).
///
/// # Safety
///
/// `key_of` and `item` are live values of `cx`.
unsafe fn named_key(cx: *mut JsContext, key_of: JsValue, item: JsValue, index: i64) -> JsValue {
    // SAFETY: the caller's live values; values got are freed or returned.
    unsafe {
        if qjs::JS_IsFunction(cx, key_of) {
            let mut args = [item, qjs::JS_NewFloat64(index as f64)];
            return qjs::JS_Call(cx, key_of, UNDEFINED, 2, args.as_mut_ptr());
        }
        let mut k = get(cx, item, "key");
        if qjs::JS_IsUndefined(k) || qjs::JS_IsNull(k) {
            qjs::JS_FreeValue(cx, k);
            k = get(cx, item, "id");
        }
        if qjs::JS_IsUndefined(k) || qjs::JS_IsNull(k) {
            qjs::JS_FreeValue(cx, k);
            k = qjs::JS_NewFloat64(index as f64);
        }
        let s = qjs::JS_ToString(cx, k);
        qjs::JS_FreeValue(cx, k);
        s
    }
}

/// What row `index` of list `list` is called ([`named_key`]): where a
/// selection across the list's items starts and ends
/// (`onSelectionChange`'s `anchor` and `focus`).
/// [`ListItemKey::NotMine`] for a list that is not the runtime's;
/// [`ListItemKey::Failed`] for a row past the items or a key that is
/// neither a string nor a number. `Err` when reading the items or
/// `keyExtractor` threw: the exception is pending, for the caller to
/// report.
pub(crate) fn row_key(cx: *mut JsContext, list: NodeId, index: u32) -> Result<ListItemKey, ()> {
    let Some((props, items)) = lists(cx)
        .map
        .borrow()
        .get(&list)
        .map(|d| (d.props, d.items))
    else {
        return Ok(ListItemKey::NotMine);
    };
    let index = i64::from(index);
    // SAFETY: the list's values are duplicated before the calls, which may
    // run JS that drops the list; values got are freed.
    unsafe {
        let props = qjs::JS_DupValue(cx, props);
        let items = qjs::JS_DupValue(cx, items);
        let each = reactive::untracked_with(cx, || {
            qjs::JS_Call(cx, items, UNDEFINED, 0, ptr::null_mut())
        });
        let key = if qjs::JS_IsException(each) || index >= length(cx, each) {
            UNDEFINED
        } else {
            let key_of = get(cx, props, "keyExtractor");
            let item = qjs::JS_GetPropertyInt64(cx, each, index);
            let key = reactive::untracked_with(cx, || named_key(cx, key_of, item, index));
            qjs::JS_FreeValue(cx, item);
            qjs::JS_FreeValue(cx, key_of);
            key
        };
        let named = if qjs::JS_IsException(each) || qjs::JS_IsException(key) {
            Err(())
        } else if qjs::JS_IsString(key) || qjs::JS_IsNumber(key) {
            Ok(dom::string_arg(cx, key).map_or(ListItemKey::Failed, ListItemKey::Named))
        } else {
            Ok(ListItemKey::Failed)
        };
        for v in [key, each, items, props] {
            qjs::JS_FreeValue(cx, v);
        }
        named
    }
}

/// `nsh`'s `List` (its tags compile to `nsh:rt`'s `list`, the same
/// function).
pub(crate) const EXPORTS: &[crate::modules::Item] = &[(
    "List",
    crate::modules::Export::Function(list, 1),
    crate::modules::Ts::function(
        "A virtualized, recycling list on a native scroll view (or, with\n\
         `viewport=\"parent\"`, in the scroll view around it). Only rows near the\n\
         viewport exist; the native side decides which, and cells are reused.\n\
         Positions, columns, sticky headers and viewability are computed natively.\n\n\
         Rows are recycled: keep per-item state in your data (keyed by id), not in\n\
         signals created inside the row.",
        &["<T>(props: ListProps<T>): JSX.Element"],
    ),
)];

/// `List`'s types.
pub(crate) const TYPES: &str = r#"/** A component (`Header`) or an element (`<Header />`). */
export type ListSlot = (() => JSX.Element) | JSX.Element;

/** An item that became viewable or stopped being viewable. */
export interface ViewToken<T> {
  item: T;
  key: string;
  index: number;
  isViewable: boolean;
}

export interface ViewabilityConfig {
  /** How much of the viewport an item must cover to count as viewable, from 0 to 1. */
  viewAreaCoverageThreshold?: number;
  /** How much of an item must be visible, from 0 to 1. Without either threshold, any visible pixel counts. */
  itemVisibleThreshold?: number;
  /** Milliseconds items must stay viewable before they are reported. */
  minimumViewTime?: number;
}

/** A list's props: its own, and those of the scroll view it is (the test
 * id, accessibility, classes, touch and layout events, ...), which it
 * passes on as they are. */
export interface ListProps<T> extends Omit<ViewProps, "children" | "ref">, ScrollingHostProps, ListHostProps {
  each: readonly T[];
  /** Above the items, scrolling with them. */
  header?: ListSlot;
  /** Below the items, scrolling with them. */
  footer?: ListSlot;
  /** Shown instead of the items while `each` is empty. */
  empty?: ListSlot;
  /** Rendered between items (one column). */
  separator?: ListSlot;
  /** Scrolls to this item before the first frame. */
  initialScrollIndex?: number;
  /** Opens at the end before the first frame, following it while rows measure.
   * Short content stays at the top. Takes precedence over initialScrollIndex. */
  initialScrollAtEnd?: boolean;
  /** The item's key: changes are matched by it, so a row that moves keeps its cell (default: the item's
   * identity), and `onViewableItemsChange` tokens and the `anchor` and `focus` of a selectable view's
   * `onSelectionChange` name the item by it (default: `item.key`, `item.id`, or the index). */
  keyExtractor?: (item: T, index: number) => string;
  onViewableItemsChange?: (info: { viewableItems: ViewToken<T>[]; changed: ViewToken<T>[] }) => void;
  style?: StyleProp<ViewStyle>;
  /** Padding and gaps of the content as classes (`p-*`, `gap-*`);
   * `contentStyle` wins over them. */
  contentClass?: string;
  /** The id UI tests find the list's scroll view by (`nsh test`'s `id:`, XCUITest, UI Automator). */
  testID?: string;
  /** How close to the end (in viewports) `onLoadMore` fires; default 1. */
  loadMoreThreshold?: number;
  /** The start came within `loadMoreAtStartThreshold` viewports, after the
   * user or a scroll command moved the list: load what comes before the
   * first item (a chat's newer messages). Once per approach. */
  onLoadMoreAtStart?: () => void;
  /** How close to the start (in viewports) `onLoadMoreAtStart` fires; default 1. */
  loadMoreAtStartThreshold?: number;
  ref?: ListRef | ((node: ListRef) => void);
  /** Renders one row. Called once per recycled cell; `item` and `index`
   * change when the cell is reused for another item. */
  children: (item: () => T, index: () => number) => JSX.Element;
}

/** What an app passes to a Rust component that lays out a list of rows
 * (an `Items` prop): the data and the rows; the component decides the
 * layout. */
export type ListItemsProps<T> = Pick<ListProps<T>, "each" | "children" | "keyExtractor" | "stickyHeaderIndices" | "initialScrollIndex" | "initialScrollAtEnd" | "onViewableItemsChange" | "viewabilityConfig" | "refreshing" | "onRefresh" | "onLoadMore" | "loadMoreThreshold" | "header" | "footer" | "empty">;
"#;

#[cfg(test)]
mod tests {
    use nsh_core::{
        Op, Prop,
        list_diff::{DiffRun, ListDiff},
    };

    use crate::{Host, HostOptions};

    #[test]
    fn new_indices_of_matches_new_index() {
        let old: Vec<u32> = (0..50).collect();
        let mut new: Vec<u32> = old.iter().copied().filter(|k| k % 7 != 3).collect();
        new.reverse();
        new.extend([100, 101]);
        let diff = ListDiff::new(&old, &new).unwrap();
        let olds: Vec<Option<u32>> = [
            Some(3),
            None,
            Some(0),
            Some(49),
            Some(10),
            Some(3),
            Some(60),
        ]
        .into();
        let want: Vec<Option<u32>> = olds
            .iter()
            .map(|o| o.and_then(|o| diff.new_index(o)).map(|(n, _)| n))
            .collect();
        assert_eq!(super::new_indices_of(&diff, &olds), want);
    }

    #[test]
    fn initial_end_takes_precedence_and_false_preserves_the_index() {
        let host = Host::with_options(HostOptions::default()).unwrap();
        host.eval_source(r#"
            import { List } from "nsh";
            List({ each: [0], children: () => null, initialScrollAtEnd: true, initialScrollIndex: 0 });
            List({ each: [0], children: () => null, initialScrollAtEnd: false, initialScrollIndex: 7 });
            List({ each: [], children: () => null, initialScrollAtEnd: false });
        "#).unwrap();
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        let commands: Vec<_> = ops
            .into_iter()
            .filter_map(|op| match op {
                nsh_core::Op::Command { command, .. } => Some(command),
                _ => None,
            })
            .collect();
        assert!(matches!(
            commands.as_slice(),
            [
                nsh_core::Command::ScrollToEnd { animated: false },
                nsh_core::Command::ScrollToIndex {
                    index: 7,
                    animated: false,
                    ..
                },
            ]
        ));
    }

    #[test]
    fn cached_separators_keep_their_cell_owner() {
        let host = Host::with_options(HostOptions::default()).unwrap();
        host.with_raw(|raw| {
            // SAFETY: the host owns the live context for this closure.
            let cx = unsafe { rquickjs::Ctx::from_raw(std::ptr::NonNull::new_unchecked(raw)) };
            crate::reactive::install_globals(&cx);
        });
        host.eval_source(
            r#"
            import { List, signal, cleanup, effect } from "nsh";
            import { text } from "nsh:rt";
            const items = signal(["a", "b", "c", "d"].map(id => ({ id })));
            const color = signal("red");
            const state = globalThis.separators = { made: 0, cleaned: 0, colors: [], items, color };
            state.dispose = __nsh_reactive.createRoot(dispose => {
                List({
                    get each() { return items(); },
                    keyExtractor: item => item.id,
                    children: item => text(item().id),
                    separator: () => {
                        const id = state.made++;
                        cleanup(() => state.cleaned++);
                        effect(() => { state.colors[id] = color(); });
                        return text("-");
                    },
                });
                return dispose;
            });
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        let list = ops
            .iter()
            .find_map(|op| match op {
                nsh_core::Op::Create {
                    id,
                    tag: nsh_core::Tag::List,
                } => Some(*id),
                _ => None,
            })
            .unwrap();
        host.bind_list(list, &[(0, 0), (1, 1), (2, 2), (3, 3)]);
        let check = |source| {
            assert!(
                host.eval_script("separator-lifetime", source).unwrap(),
                "{source}"
            )
        };
        check("separators.made === 3 && separators.cleaned === 0");
        check(
            "separators.items.set(separators.items().map(item => ({...item}))); separators.cleaned === 0",
        );
        check("separators.color.set('blue'); separators.colors.join() === 'blue,blue,blue'");
        // Reordering and reusing a cell for the last row only hide its cached separator.
        check("separators.items.set([...separators.items()].reverse()); separators.cleaned === 0");
        host.bind_list(list, &[(0, 3), (1, 2), (2, 1), (3, 0)]);
        check("separators.made === 4 && separators.cleaned === 0");
        check("separators.items.set(separators.items().slice(0, 1)); separators.cleaned === 0");
        check(
            "separators.color.set('green'); separators.colors.join() === 'green,green,green,green'",
        );
        check(
            "separators.items.set(['a', 'b', 'c', 'd'].map(id => ({id}))); separators.made === 4",
        );
        host.bind_list(list, &[(0, 0), (1, 1), (2, 2), (3, 3)]);
        check("separators.made === 4 && separators.cleaned === 0");
        check("separators.dispose(); separators.cleaned === 4");
        check("separators.dispose(); separators.cleaned === 4");
        check(
            "separators.color.set('black'); separators.colors.join() === 'green,green,green,green'",
        );
    }

    #[test]
    fn binding_a_batch_stops_building_cells_after_the_list_is_disposed() {
        let host = Host::with_options(HostOptions::default()).unwrap();
        host.with_raw(|raw| {
            // SAFETY: the host owns the live context for this closure.
            let cx = unsafe { rquickjs::Ctx::from_raw(std::ptr::NonNull::new_unchecked(raw)) };
            crate::reactive::install_globals(&cx);
        });
        host.eval_source(
            r#"
            import { List } from "nsh";
            globalThis.builtRows = [];
            globalThis.cleanedRows = 0;
            __nsh_reactive.createRoot(dispose => {
                List({
                    each: ["first", "second"],
                    separator: () => null,
                    children: item => {
                        builtRows.push(item());
                        __nsh_reactive.onCleanup(() => { cleanedRows += 1; });
                        dispose();
                        return null;
                    },
                });
            });
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        let list = ops
            .into_iter()
            .find_map(|op| match op {
                Op::Create {
                    id,
                    tag: nsh_core::Tag::List,
                } => Some(id),
                _ => None,
            })
            .unwrap();
        host.bind_list(list, &[(0, 0), (1, 1)]);
        assert!(
            host.eval_script(
                "bind-disposed-list",
                "builtRows.join() === 'first' && cleanedRows === 1"
            )
            .unwrap()
        );
    }

    #[test]
    fn disposing_list_inside_children_getter_during_bind_stops_cleanly() {
        let host = Host::with_options(HostOptions::default()).unwrap();
        host.with_raw(|raw| {
            // SAFETY: the host owns the live context for this closure.
            let cx = unsafe { rquickjs::Ctx::from_raw(std::ptr::NonNull::new_unchecked(raw)) };
            crate::reactive::install_globals(&cx);
        });
        host.eval_source(
            r#"
            import { List } from "nsh";
            globalThis.getterCalls = 0;
            globalThis.built = 0;
            __nsh_reactive.createRoot(dispose => {
                List({
                    each: ["first", "second"],
                    get children() {
                        getterCalls += 1;
                        dispose();
                        return () => {
                            built += 1;
                            return null;
                        };
                    },
                });
            });
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        let list = ops
            .into_iter()
            .find_map(|op| match op {
                Op::Create {
                    id,
                    tag: nsh_core::Tag::List,
                } => Some(id),
                _ => None,
            })
            .unwrap();
        host.bind_list(list, &[(0, 0), (1, 1)]);
        assert!(
            host.eval_script(
                "bind-disposed-in-children-getter",
                "getterCalls === 1 && built === 0"
            )
            .unwrap()
        );
    }

    #[test]
    fn disposing_list_inside_eager_item_getter_builds_no_cell() {
        let host = Host::with_options(HostOptions::default()).unwrap();
        host.with_raw(|raw| {
            // SAFETY: the host owns the live context for this closure.
            let cx = unsafe { rquickjs::Ctx::from_raw(std::ptr::NonNull::new_unchecked(raw)) };
            crate::reactive::install_globals(&cx);
        });
        host.eval_source(
            r#"
            import { List } from "nsh";
            globalThis.childrenGetterCalls = 0;
            globalThis.built = 0;
            __nsh_reactive.createRoot(dispose => {
                const items = ["a", "b"];
                Object.defineProperty(items, 0, {
                    configurable: true,
                    enumerable: true,
                    get() {
                        dispose();
                        return "a";
                    },
                });
                List({
                    each: items,
                    get children() {
                        childrenGetterCalls += 1;
                        return () => {
                            built += 1;
                            return null;
                        };
                    },
                });
            });
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        let list = ops
            .into_iter()
            .find_map(|op| match op {
                Op::Create {
                    id,
                    tag: nsh_core::Tag::List,
                } => Some(id),
                _ => None,
            })
            .unwrap();
        host.bind_list(list, &[(0, 0), (1, 1)]);
        let mut after_ops = Vec::new();
        host.take_ops(&mut after_ops);
        assert!(
            !after_ops.iter().any(|op| matches!(
                op,
                Op::Create {
                    tag: nsh_core::Tag::Cell,
                    ..
                }
            )),
            "eager item disposal must not create a Cell op: {after_ops:?}"
        );
        assert!(
            host.eval_script(
                "bind-disposed-in-item-getter",
                "childrenGetterCalls === 0 && built === 0"
            )
            .unwrap()
        );
    }

    #[test]
    fn recycled_separator_getter_disposing_list_does_not_run_factory_under_dead_owner() {
        let host = Host::with_options(HostOptions::default()).unwrap();
        host.with_raw(|raw| {
            // SAFETY: the host owns the live context for this closure.
            let cx = unsafe { rquickjs::Ctx::from_raw(std::ptr::NonNull::new_unchecked(raw)) };
            crate::reactive::install_globals(&cx);
        });
        host.eval_source(
            r#"
            import { List } from "nsh";
            globalThis.sepFactoryRuns = 0;
            globalThis.sepGets = 0;
            let disposeNow = false;
            __nsh_reactive.createRoot(dispose => {
                List({
                    each: ["first", "second"],
                    get separator() {
                        sepGets += 1;
                        if (disposeNow) dispose();
                        return () => {
                            sepFactoryRuns += 1;
                            return null;
                        };
                    },
                    children: () => null,
                });
            });
            globalThis.armDispose = () => { disposeNow = true; };
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        let list = ops
            .into_iter()
            .find_map(|op| match op {
                Op::Create {
                    id,
                    tag: nsh_core::Tag::List,
                } => Some(id),
                _ => None,
            })
            .unwrap();
        // Bind slot 0 to the last row (index 1): separator is not shown yet,
        // so holder stays empty.
        host.bind_list(list, &[(0, 1)]);
        assert!(
            host.eval_script("recycled-sep-before", "sepFactoryRuns === 0")
                .unwrap()
        );
        // Arm disposal in the separator getter, then recycle slot 0 to a
        // non-last row (index 0): the getter disposes the list and its cell
        // owner, so the separator factory must not run.
        assert!(
            host.eval_script("arm-sep-dispose", "armDispose(); true")
                .unwrap()
        );
        host.bind_list(list, &[(0, 0)]);
        assert!(
            host.eval_script("recycled-sep-after", "sepFactoryRuns === 0")
                .unwrap()
        );
    }

    #[test]
    fn separator_disposal_skips_deferred_content_factory_and_inverted_getter() {
        // Case A: first separator getter read disposes a newly created cell ->
        // deferred row content function must not run.
        {
            let host = Host::with_options(HostOptions::default()).unwrap();
            host.with_raw(|raw| {
                // SAFETY: the host owns the live context for this closure.
                let cx = unsafe { rquickjs::Ctx::from_raw(std::ptr::NonNull::new_unchecked(raw)) };
                crate::reactive::install_globals(&cx);
            });
            host.eval_source(
                r#"
                import { List } from "nsh";
                globalThis.deferredContentRuns = 0;
                __nsh_reactive.createRoot(dispose => {
                    List({
                        each: ["first", "second"],
                        get separator() {
                            dispose();
                            return () => null;
                        },
                        children: () => () => {
                            deferredContentRuns += 1;
                            return null;
                        },
                    });
                });
                "#,
            )
            .unwrap();
            let mut ops = Vec::new();
            host.take_ops(&mut ops);
            let list = ops
                .into_iter()
                .find_map(|op| match op {
                    Op::Create {
                        id,
                        tag: nsh_core::Tag::List,
                    } => Some(id),
                    _ => None,
                })
                .unwrap();
            host.bind_list(list, &[(0, 0)]);
            assert!(
                host.eval_script("no-deferred-content", "deferredContentRuns === 0")
                    .unwrap()
            );
        }

        // Case B: second separator read (inside with_owner) disposes -> factory
        // and inverted getter must not run.
        {
            let host = Host::with_options(HostOptions::default()).unwrap();
            host.with_raw(|raw| {
                // SAFETY: the host owns the live context for this closure.
                let cx = unsafe { rquickjs::Ctx::from_raw(std::ptr::NonNull::new_unchecked(raw)) };
                crate::reactive::install_globals(&cx);
            });
            host.eval_source(
                r#"
                import { List } from "nsh";
                globalThis.secondReadFactoryRuns = 0;
                globalThis.invertedReads = 0;
                let sepReads = 0;
                __nsh_reactive.createRoot(dispose => {
                    List({
                        each: ["first", "second"],
                        get inverted() {
                            invertedReads += 1;
                            return false;
                        },
                        get separator() {
                            sepReads += 1;
                            if (sepReads === 2) dispose();
                            return () => {
                                secondReadFactoryRuns += 1;
                                return null;
                            };
                        },
                        children: () => null,
                    });
                });
                "#,
            )
            .unwrap();
            let mut ops = Vec::new();
            host.take_ops(&mut ops);
            let list = ops
                .into_iter()
                .find_map(|op| match op {
                    Op::Create {
                        id,
                        tag: nsh_core::Tag::List,
                    } => Some(id),
                    _ => None,
                })
                .unwrap();
            assert!(
                host.eval_script("reset-inverted-b", "invertedReads = 0; true")
                    .unwrap()
            );
            host.bind_list(list, &[(0, 0)]);
            assert!(
                host.eval_script(
                    "second-read-dispose",
                    "secondReadFactoryRuns === 0 && invertedReads === 0"
                )
                .unwrap()
            );
        }

        // Case C: separator factory itself disposes -> inverted getter must not run.
        {
            let host = Host::with_options(HostOptions::default()).unwrap();
            host.with_raw(|raw| {
                // SAFETY: the host owns the live context for this closure.
                let cx = unsafe { rquickjs::Ctx::from_raw(std::ptr::NonNull::new_unchecked(raw)) };
                crate::reactive::install_globals(&cx);
            });
            host.eval_source(
                r#"
                import { List } from "nsh";
                globalThis.factoryInvertedReads = 0;
                __nsh_reactive.createRoot(dispose => {
                    List({
                        each: ["first", "second"],
                        get inverted() {
                            factoryInvertedReads += 1;
                            return false;
                        },
                        separator: () => {
                            dispose();
                            return null;
                        },
                        children: () => null,
                    });
                });
                "#,
            )
            .unwrap();
            let mut ops = Vec::new();
            host.take_ops(&mut ops);
            let list = ops
                .into_iter()
                .find_map(|op| match op {
                    Op::Create {
                        id,
                        tag: nsh_core::Tag::List,
                    } => Some(id),
                    _ => None,
                })
                .unwrap();
            assert!(
                host.eval_script("reset-inverted-c", "factoryInvertedReads = 0; true")
                    .unwrap()
            );
            host.bind_list(list, &[(0, 0)]);
            assert!(
                host.eval_script("factory-dispose", "factoryInvertedReads === 0")
                    .unwrap()
            );
        }
    }

    #[test]
    fn throwing_separator_has_trap_after_disposal_reports_error() {
        let mut host = Host::with_options(HostOptions::default()).unwrap();
        let errors = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let captured = errors.clone();
        host.set_error_handler(Box::new(move |err| {
            captured.borrow_mut().push(err.message.clone());
        }));
        host.with_raw(|raw| {
            // SAFETY: the host owns the live context for this closure.
            let cx = unsafe { rquickjs::Ctx::from_raw(std::ptr::NonNull::new_unchecked(raw)) };
            crate::reactive::install_globals(&cx);
        });
        host.eval_source(
            r#"
            import { List } from "nsh";
            globalThis.reported = 0;
            __nsh_reactive.createRoot(dispose => {
                const raw = {
                    each: ["first"],
                    children: () => null,
                };
                let trapOnSeparator = false;
                const props = new Proxy(raw, {
                    has(target, prop) {
                        if (prop === "separator" && trapOnSeparator) {
                            dispose();
                            throw new Error("separator has failed");
                        }
                        return prop in target;
                    },
                });
                List(props);
                trapOnSeparator = true;
            });
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        let list = ops
            .into_iter()
            .find_map(|op| match op {
                Op::Create {
                    id,
                    tag: nsh_core::Tag::List,
                } => Some(id),
                _ => None,
            })
            .unwrap();
        host.bind_list(list, &[(0, 0)]);
        let recorded = errors.borrow();
        assert!(
            recorded.iter().any(|m| m.contains("separator has failed")),
            "throwing has trap must report error: {recorded:?}"
        );
    }

    /// Binds the core asked for before the data shrank: a new cell past the
    /// end is not made (its row would read `undefined`), a recycled one keeps
    /// its last item, and the slot binds normally once the data grows again.
    #[test]
    fn binds_past_the_end_after_the_data_shrank_make_no_cell() {
        let host = Host::with_options(HostOptions::default()).unwrap();
        host.eval_source(
            r#"
            import { List, mount, signal } from "nsh";
            import { text } from "nsh:rt";
            const all = Array.from({ length: 6 }, (_, i) => ({ id: `r${i}` }));
            const items = signal(all);
            const state = globalThis.shrink = { all, items, made: 0, undef: 0 };
            mount(() => List({
                get each() { return items(); },
                keyExtractor: item => item.id,
                children: item => {
                    state.made++;
                    return text(() => {
                        const it = item();
                        if (it === undefined) { state.undef++; return ""; }
                        return it.id;
                    });
                },
            }));
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        let list = ops
            .iter()
            .find_map(|op| match op {
                Op::Create {
                    id,
                    tag: nsh_core::Tag::List,
                } => Some(*id),
                _ => None,
            })
            .unwrap();
        let check = |source| assert!(host.eval_script("shrink", source).unwrap(), "{source}");
        host.bind_list(list, &[(0, 0), (1, 1)]);
        check("shrink.made === 2");
        // Shrunk, then the core's pending binds arrive: slots 2..4 are new.
        check("shrink.items.set(shrink.all.slice(0, 2)); true");
        host.bind_list(list, &[(1, 1), (2, 2), (3, 3), (4, 4)]);
        check("shrink.made === 2 && shrink.undef === 0");
        // Cleared: a recycled cell past the end keeps its last item.
        check("shrink.items.set([]); true");
        host.bind_list(list, &[(0, 3), (1, 4)]);
        check("shrink.made === 2 && shrink.undef === 0");
        // Grown again: the skipped slots get cells and existing ones rebind.
        check("shrink.items.set(shrink.all); true");
        host.bind_list(list, &[(0, 0), (1, 1), (2, 2), (3, 3), (4, 4), (5, 5)]);
        check("shrink.made === 6 && shrink.undef === 0");
        // Scrolled: cells are reused for other rows, none made.
        host.bind_list(list, &[(0, 5), (1, 4)]);
        check("shrink.made === 6 && shrink.undef === 0");
    }

    /// A list's slots are its own: it makes each once and never passes
    /// them to its scroll view (as compiled JSX passes them: getters that
    /// make the slot's elements each time they are read).
    #[test]
    fn a_lists_slots_stay_with_the_list() {
        let host = Host::with_options(HostOptions::default()).unwrap();
        host.eval_source(
            "import { mount } from \"nsh\";\n\
             import { text } from \"nsh:rt\";\n\
             import { List } from \"nsh\";\n\
             mount(() => List({\n\
               each: [1, 2],\n\
               children: (n) => text(`Row ${n()}`),\n\
               get header() { return text(\"Head\"); },\n\
               get footer() { return text(\"Foot\"); },\n\
               get empty() { return text(\"None\"); },\n\
               get separator() { return () => text(\"-\"); },\n\
             }));",
        )
        .unwrap();
        for name in ["header", "footer", "empty", "separator"] {
            assert!(
                !host.warned(&format!("unsupported prop `{name}`")),
                "`{name}` went to the scroll view"
            );
        }
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        let made = |wanted: &str| {
            ops.iter()
                .filter(
                    |op| matches!(op, nsh_core::Op::CreateText { text, .. } if &**text == wanted),
                )
                .count()
        };
        assert_eq!((made("Head"), made("Foot")), (1, 1));
    }

    /// Rows rebuilt as new objects with the same keys are the same rows:
    /// appending one splices only the new row in.
    #[test]
    fn keyed_rows_rebuilt_with_the_same_keys_splice_only_the_new_row() {
        let host = Host::with_options(HostOptions::default()).unwrap();
        host.eval_source(
            r#"
            import { List, mount, signal } from "nsh";
            import { text } from "nsh:rt";
            const items = signal(["a", "b", "c"].map(id => ({ id })));
            globalThis.keyed = { items };
            mount(() => List({
                get each() { return items(); },
                keyExtractor: item => item.id,
                children: item => text(item().id),
            }));
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        ops.clear();
        assert!(
            host.eval_script(
                "keyed-append",
                "keyed.items.set([...keyed.items().map(i => ({...i})), {id: 'd'}]); true",
            )
            .unwrap()
        );
        host.take_ops(&mut ops);
        let diffs = diffs(&ops);
        assert_eq!(diffs.len(), 1, "{diffs:?}");
        assert_eq!(diffs[0].as_splice(), Some((3, 0, 1)), "{diffs:?}");
    }

    /// A window of rows that slides (the first dropped, one appended, rows
    /// rebuilt with the same keys) keeps every row it still shows, not one
    /// change over every row.
    #[test]
    fn a_sliding_window_of_keyed_rows_keeps_the_rows_it_shows() {
        let host = Host::with_options(HostOptions::default()).unwrap();
        host.eval_source(
            r#"
            import { List, mount, signal } from "nsh";
            import { text } from "nsh:rt";
            const items = signal(Array.from({ length: 240 }, (_, i) => ({ id: `r${i}` })));
            globalThis.window = { items, next: 240 };
            mount(() => List({
                get each() { return items(); },
                keyExtractor: item => item.id,
                children: item => text(item().id),
            }));
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        ops.clear();
        assert!(
            host.eval_script(
                "keyed-slide",
                "window.items.set([...window.items().slice(1).map(i => ({...i})), {id: `r${window.next++}`}]); true",
            )
            .unwrap()
        );
        host.take_ops(&mut ops);
        let diffs = diffs(&ops);
        assert_eq!(diffs.len(), 1, "{diffs:?}");
        assert_eq!(
            diffs[0].runs,
            [
                DiffRun::Kept { from: 1, len: 239 },
                DiffRun::Inserted { len: 1 }
            ],
        );
    }

    /// Keys that are new objects each time are never `===`: such rows are
    /// all new, however the engine reuses the memory of the keys it has
    /// read.
    #[test]
    fn keys_made_anew_as_objects_never_match() {
        let host = Host::with_options(HostOptions::default()).unwrap();
        host.eval_source(
            r#"
            import { List, mount, signal } from "nsh";
            import { text } from "nsh:rt";
            const items = signal(Array.from({ length: 240 }, (_, i) => ({ id: `r${i}` })));
            globalThis.window = { items, next: 240 };
            mount(() => List({
                get each() { return items(); },
                keyExtractor: item => ({ id: item.id }),
                children: item => text(item().id),
            }));
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        ops.clear();
        assert!(
            host.eval_script(
                "object-keys-slide",
                "window.items.set([...window.items().slice(1), {id: `r${window.next++}`}]); true",
            )
            .unwrap()
        );
        host.take_ops(&mut ops);
        let diffs = diffs(&ops);
        assert_eq!(diffs.len(), 1, "{diffs:?}");
        assert_eq!(diffs[0].as_splice(), Some((0, 240, 240)), "{diffs:?}");
    }

    /// A keyed row moved up is one move: the rows it passed stay, and the
    /// cells that show rows follow them to their new indices.
    #[test]
    fn a_keyed_row_moved_up_is_a_move() {
        let host = Host::with_options(HostOptions::default()).unwrap();
        host.eval_source(
            r#"
            import { List, mount, signal } from "nsh";
            import { text } from "nsh:rt";
            const items = signal(Array.from({ length: 12 }, (_, i) => ({ id: `r${i}` })));
            globalThis.moving = { items };
            mount(() => List({
                get each() { return items(); },
                keyExtractor: item => item.id,
                children: item => text(item().id),
            }));
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        ops.clear();
        assert!(
            host.eval_script(
                "keyed-move",
                "const rows = moving.items().map(i => ({...i})); \
                 rows.splice(2, 0, ...rows.splice(10, 1)); moving.items.set(rows); true",
            )
            .unwrap()
        );
        host.take_ops(&mut ops);
        let diffs = diffs(&ops);
        assert_eq!(diffs.len(), 1, "{diffs:?}");
        assert_eq!(
            diffs[0].runs,
            [
                DiffRun::Kept { from: 0, len: 2 },
                DiffRun::Moved { from: 10, len: 1 },
                DiffRun::Kept { from: 2, len: 8 },
                DiffRun::Kept { from: 11, len: 1 },
            ],
        );
    }

    #[test]
    fn list_reads_each_once_through_its_items_memo() {
        let host = Host::with_options(HostOptions::default()).unwrap();
        host.eval_source(
            r#"
            import { List, mount, signal } from "nsh";
            import { text } from "nsh:rt";
            const data = signal([{ id: "a" }, { id: "b" }, { id: "c" }]);
            const state = globalThis.memoCheck = { reads: 0, reports: [], data };
            mount(() => List({
                get each() { state.reads++; return data(); },
                keyExtractor: item => item.id,
                empty: () => text("empty"),
                separator: () => text("-"),
                onViewableItemsChange: info => state.reports.push(info),
                children: item => text(item().id),
            }));
            "#,
        )
        .unwrap();
        let mut ops = Vec::new();
        host.take_ops(&mut ops);
        let list = ops
            .iter()
            .find_map(|op| match op {
                Op::Create {
                    id,
                    tag: nsh_core::Tag::List,
                } => Some(*id),
                _ => None,
            })
            .unwrap();
        let check = |source| assert!(host.eval_script("memo-each", source).unwrap(), "{source}");
        check("memoCheck.reads === 1");
        host.bind_list(list, &[(0, 0), (1, 1), (2, 2)]);
        host.bind_list(list, &[(0, 2), (1, 1), (2, 0)]);
        check("memoCheck.reads === 1");
        for (first, last) in [(0, 1), (1, 2)] {
            host.dispatch_event(
                list,
                nsh_core::EventKind::ViewableItemsChange,
                &nsh_core::EventPayload::Map(vec![
                    ("first", nsh_core::PayloadValue::Number(first as f64)),
                    ("last", nsh_core::PayloadValue::Number(last as f64)),
                ]),
            );
        }
        check("memoCheck.reads === 1");
        check(
            "memoCheck.reports.length === 2 && memoCheck.reports[1].viewableItems.map(t => t.key).join(',') === 'b,c'",
        );
        check("memoCheck.data.set([{ id: 'x' }, { id: 'y' }]); memoCheck.reads === 2");
        host.bind_list(list, &[(0, 0), (1, 1)]);
        host.dispatch_event(
            list,
            nsh_core::EventKind::ViewableItemsChange,
            &nsh_core::EventPayload::Map(vec![
                ("first", nsh_core::PayloadValue::Number(0.0)),
                ("last", nsh_core::PayloadValue::Number(1.0)),
            ]),
        );
        check("memoCheck.reads === 2");
        check("memoCheck.reports[2].viewableItems.map(t => t.key).join(',') === 'x,y'");
        check("memoCheck.data.set([]); memoCheck.reads === 3");
    }

    fn diffs(ops: &[Op]) -> Vec<ListDiff> {
        ops.iter()
            .filter_map(|op| match op {
                Op::SetProp {
                    prop: Prop::ListDiff(diff),
                    ..
                } => Some((**diff).clone()),
                _ => None,
            })
            .collect()
    }
}
