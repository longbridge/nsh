//! `<Presence>`: keeps the children an app removes mounted while they
//! animate out, and gives the ones it adds a first frame to animate in from.
//!
//! The children it shows are a memo's value, an array of nodes the parent's
//! insert reconciles as any other: a child that leaves stays in that array,
//! in its place, until its exit ran, then the memo runs again without it.
//! Each child's phase reaches the core as `Prop::Presence`: a new child
//! (after the first render) starts in `Starting` (`data-starting-style`)
//! for one display frame, a removed one is `Ending` (`data-ending-style`;
//! `EndingOutOfFlow` with `outOfFlow`, which the layout takes out of its
//! parent's flow at its last frame) for as long as the core says its
//! transitions and finite keyframe animation then run
//! (`Command::TransitionTime`, `transition::settle_time`). A child that comes
//! back while it leaves (the same node: a row `Each` keeps, or the
//! children of `when`, rendered once while they show or leave) is taken
//! back, its transitions running back. Under reduced motion, or for raw
//! text, children come and go at once.
//!
//! What it keeps is in `Dom::presences`, by key, so that the timers and
//! the core's answers that end a phase find it (or find it gone) without
//! holding it; the owner it was made under frees it.

use std::{ffi::c_int, ptr};

use nsh_core::{Command, NodeId, Op, PresencePhase, Prop};
use rquickjs::qjs;

use super::{
    JsContext, JsValue, UNDEFINED, dom, free_values, item_memo, materialize, memoize_run,
    new_array, node_ptr, resolve, same,
};
use crate::reactive::{self, arg};

/// How long a child shows its starting look when no display frame comes
/// first (a hidden window), in milliseconds.
const FIRST_FRAME_MS: f64 = 50.0;

/// A number value for a key, an id or a generation.
fn num(n: u32) -> JsValue {
    qjs::JS_NewFloat64(f64::from(n))
}

/// The number [`num`] made.
fn to_u32(cx: *mut JsContext, v: JsValue) -> u32 {
    let mut n = 0f64;
    // SAFETY: a conversion of a live value (a number here).
    unsafe { qjs::JS_ToFloat64(cx, &mut n, v) };
    n as u32
}

/// What one `<Presence>` keeps.
pub(super) struct PresenceState {
    /// Its children as shown, leaving ones in their place.
    shown: Vec<Child>,
    /// A signal its memo reads: set when a child's exit ends.
    version: JsValue,
    /// How many times `version` was set.
    versions: u32,
    /// The owner it was made under, where `when`'s children render.
    owner: u32,
    /// `when`'s children while they show or leave: their root owner and
    /// what they rendered as (owned).
    content: Option<(u32, JsValue)>,
    /// Its memo ran once: children there from the start show at once.
    rendered: bool,
    /// The number of the next phase a child enters; a timer or an answer
    /// of an older one finds a newer phase and does nothing.
    generation: u32,
}

struct Child {
    /// Its node (owned).
    node: JsValue,
    id: NodeId,
    text: bool,
    phase: Phase,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Present,
    /// In its starting look until change `generation` ends.
    Starting(u32),
    /// Leaving, gone when change `generation` ends.
    Ending(u32),
}

impl PresenceState {
    /// Frees what it owns (no JS runs from here on, or the caller let go of
    /// every borrow of the renderer).
    fn free(self, cx: *mut JsContext) {
        free_values(cx, self.shown.into_iter().map(|c| c.node).collect());
        // SAFETY: values it owned.
        unsafe { qjs::JS_FreeValue(cx, self.version) };
        if let Some((root, value)) = self.content {
            reactive::dispose_owner(cx, root);
            // SAFETY: a value it owned.
            unsafe { qjs::JS_FreeValue(cx, value) };
        }
    }
}

/// Frees every presence's values when the renderer goes.
pub(super) fn free_all(
    raw: *mut JsContext,
    presences: &mut rustc_hash::FxHashMap<u32, PresenceState>,
) {
    for (_, state) in presences.drain() {
        free_values(raw, state.shown.into_iter().map(|c| c.node).collect());
        // SAFETY: values the renderer owned; no JS runs from here on (the
        // roots of `when`'s children go with the graph).
        unsafe { qjs::JS_FreeValue(raw, state.version) };
        if let Some((_, value)) = state.content {
            // SAFETY: a value the renderer owned, as above.
            unsafe { qjs::JS_FreeValue(raw, value) };
        }
    }
}

/// `Presence({ when, outOfFlow, children })`: its children, each kept
/// mounted while it animates out after it was removed, and in its starting
/// look for the first frame after it was added. With `when`, its children
/// while `when` is truthy and while they leave after.
pub(crate) unsafe extern "C" fn presence(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
) -> JsValue {
    let props = arg(argc, argv, 0);
    // SAFETY: an inline check of a borrowed value.
    let props = if unsafe { qjs::JS_IsObject(props) } {
        props
    } else {
        UNDEFINED
    };
    let with_when = has(cx, props, c"when");
    // Its children, read in a memo of their own: the presence's memo runs
    // again when an exit ends, which must not make them again.
    let children = if with_when || !has(cx, props, c"children") {
        UNDEFINED
    } else {
        match children_memo(cx, props) {
            Ok(v) => v,
            Err(e) => return e,
        }
    };
    let presences = &dom(cx).presences;
    let key = dom(cx).next_presence.get().wrapping_add(1);
    dom(cx).next_presence.set(key);
    // SAFETY: a new number value.
    let version = reactive::new_signal(cx, num(0));
    presences.borrow_mut().insert(
        key,
        PresenceState {
            shown: Vec::new(),
            version,
            versions: 0,
            owner: reactive::current_owner(cx),
            content: None,
            rendered: false,
            generation: 0,
        },
    );
    // Freed with the owner it was made under.
    // SAFETY: new values; the functions keep dups of `data`.
    unsafe {
        let mut data = [num(key)];
        let cleanup = qjs::JS_NewCFunctionData(cx, Some(presence_free), 0, 0, 1, data.as_mut_ptr());
        if !qjs::JS_IsException(cleanup) {
            reactive::add_cleanup(cx, cleanup);
        }
        let mut data = [num(key), props, children];
        let run = qjs::JS_NewCFunctionData(cx, Some(presence_run), 0, 0, 3, data.as_mut_ptr());
        qjs::JS_FreeValue(cx, children);
        if qjs::JS_IsException(run) {
            return run;
        }
        let view = reactive::memo(cx, run, false);
        reactive::finish_value(cx, view)
    }
}

/// Whether `props` (borrowed) has property `name`.
fn has(cx: *mut JsContext, props: JsValue, name: &std::ffi::CStr) -> bool {
    // SAFETY: an inline check, an atom freed after use.
    unsafe {
        if !qjs::JS_IsObject(props) {
            return false;
        }
        let atom = qjs::JS_NewAtom(cx, name.as_ptr());
        let r = qjs::JS_HasProperty(cx, props, atom);
        qjs::JS_FreeAtom(cx, atom);
        r == 1
    }
}

/// A memo of `props.children` (borrowed) under the running owner (owned),
/// as Solid's `children()`: a lone child is read through the getter, which
/// makes it, so the getter runs (and makes it again) only when what it
/// reads changes; a function among them gets a memo of its own.
fn children_memo(cx: *mut JsContext, props: JsValue) -> Result<JsValue, JsValue> {
    let mut data = [props];
    // SAFETY: the function keeps a dup of `props`.
    let run =
        unsafe { qjs::JS_NewCFunctionData(cx, Some(children_run), 0, 0, 1, data.as_mut_ptr()) };
    // SAFETY: an inline check.
    if unsafe { qjs::JS_IsException(run) } {
        return Err(run);
    }
    Ok(reactive::memo(cx, run, false))
}

/// A run of [`children_memo`]: reads the children, tracked.
unsafe extern "C" fn children_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: one data value (`children_memo`); values got are owned.
    unsafe {
        let children = qjs::JS_GetPropertyStr(cx, *data, c"children".as_ptr());
        if qjs::JS_IsException(children) {
            return children;
        }
        if qjs::JS_IsFunction(cx, children) && node_ptr(cx, children).is_null() {
            return item_memo(cx, children);
        }
        match memoize_run(cx, children) {
            Some(memos) => {
                qjs::JS_FreeValue(cx, children);
                memos
            }
            None => children,
        }
    }
}

/// Property `name` of `props` (borrowed), read tracked: truthy.
fn truthy(cx: *mut JsContext, props: JsValue, name: &std::ffi::CStr) -> Result<bool, JsValue> {
    // SAFETY: a value got and freed.
    unsafe {
        if !qjs::JS_IsObject(props) {
            return Ok(false);
        }
        let v = qjs::JS_GetPropertyStr(cx, props, name.as_ptr());
        if qjs::JS_IsException(v) {
            return Err(v);
        }
        let t = qjs::JS_ToBool(cx, v) == 1;
        qjs::JS_FreeValue(cx, v);
        Ok(t)
    }
}

/// A run of a presence's memo: the nodes it shows now (an array, owned).
unsafe extern "C" fn presence_run(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: three data values (`presence`).
    let (key, props, children) = unsafe { (*data, *data.add(1), *data.add(2)) };
    let k = to_u32(cx, key);
    match run(cx, k, props, children) {
        Ok(v) => v,
        Err(e) => e,
    }
}

fn run(
    cx: *mut JsContext,
    key: u32,
    props: JsValue,
    children: JsValue,
) -> Result<JsValue, JsValue> {
    let Some((version, owner)) = dom(cx)
        .presences
        .borrow()
        .get(&key)
        // SAFETY: a dup of a live value.
        .map(|s| (unsafe { qjs::JS_DupValue(cx, s.version) }, s.owner))
    else {
        return Ok(new_array(cx, Vec::new()));
    };
    // Runs again when an exit ends.
    // SAFETY: calls (reads) the signal, frees what it got.
    unsafe {
        let v = qjs::JS_Call(cx, version, UNDEFINED, 0, ptr::null_mut());
        qjs::JS_FreeValue(cx, version);
        if qjs::JS_IsException(v) {
            return Err(v);
        }
        qjs::JS_FreeValue(cx, v);
    }
    let out_of_flow = truthy(cx, props, c"outOfFlow")?;
    // What it renders now (owned).
    // `when` falsy: its children leave, and their root goes once none shows.
    let mut hidden = false;
    let value = if has(cx, props, c"when") {
        if truthy(cx, props, c"when")? {
            content(cx, key, owner, props)?
        } else {
            hidden = true;
            UNDEFINED
        }
    } else {
        // SAFETY: a dup of a borrowed value.
        unsafe { qjs::JS_DupValue(cx, children) }
    };
    let mut items = Vec::new();
    let mut keep = Vec::new();
    let resolved = resolve(cx, value, &mut items, &mut keep, 0);
    // SAFETY: owned.
    unsafe { qjs::JS_FreeValue(cx, value) };
    let nodes = resolved.and_then(|()| materialize(cx, items, None));
    free_values(cx, keep);
    let nodes = nodes?;
    let reduced = crate::env::current(cx).reduce_motion;

    // Diffed with what shows, without calling JS while the state is
    // borrowed; what it lets go of is freed after.
    let mut phases: Vec<(NodeId, PresencePhase)> = Vec::new();
    let mut starts: Vec<(NodeId, u32)> = Vec::new();
    let mut exits: Vec<(NodeId, u32)> = Vec::new();
    let mut dropped: Vec<JsValue> = Vec::new();
    let shown: Vec<JsValue> = {
        let mut presences = dom(cx).presences.borrow_mut();
        let Some(state) = presences.get_mut(&key) else {
            drop(presences);
            free_values(cx, nodes);
            return Ok(new_array(cx, Vec::new()));
        };
        let mut old: Vec<Option<Child>> = std::mem::take(&mut state.shown)
            .into_iter()
            .map(Some)
            .collect();
        // Borrowed: each stays owned by its child, here or in `next`.
        let old_nodes: Vec<JsValue> = old.iter().flatten().map(|c| c.node).collect();
        let mut next: Vec<Child> = Vec::with_capacity(nodes.len().max(old.len()));
        for node in nodes {
            let was = old
                .iter()
                .position(|c| c.as_ref().is_some_and(|c| same(c.node, node)));
            if let Some(i) = was {
                let mut child = old[i].take().expect("a child found");
                dropped.push(node);
                if let Phase::Ending(_) = child.phase {
                    // Back before it went: its transitions run back.
                    child.phase = Phase::Present;
                    phases.push((child.id, PresencePhase::Present));
                }
                next.push(child);
                continue;
            }
            let p = node_ptr(cx, node);
            // SAFETY: live node data (`materialize` made only nodes).
            let (id, text) = unsafe { ((*p).id, (*p).text) };
            let mut child = Child {
                node,
                id,
                text,
                phase: Phase::Present,
            };
            if state.rendered && !reduced && !text {
                state.generation = state.generation.wrapping_add(1);
                child.phase = Phase::Starting(state.generation);
                phases.push((id, PresencePhase::Starting));
                starts.push((id, state.generation));
            }
            next.push(child);
        }
        // The children that left, each after the one it followed (or
        // first), in their order.
        let mut at = 0;
        for (i, child) in old.into_iter().enumerate() {
            let Some(mut child) = child else {
                // It stays: the ones that left after it follow it.
                if let Some(p) = next.iter().position(|c| same(c.node, old_nodes[i])) {
                    at = p + 1;
                }
                continue;
            };
            match child.phase {
                Phase::Ending(_) => {}
                _ if reduced || child.text => {
                    dropped.push(child.node);
                    continue;
                }
                _ => {
                    state.generation = state.generation.wrapping_add(1);
                    child.phase = Phase::Ending(state.generation);
                    phases.push((
                        child.id,
                        if out_of_flow {
                            PresencePhase::EndingOutOfFlow
                        } else {
                            PresencePhase::Ending
                        },
                    ));
                    exits.push((child.id, state.generation));
                }
            }
            next.insert(at, child);
            at += 1;
        }
        state.rendered = true;
        let shown = next
            .iter()
            // SAFETY: dups of live nodes for the array.
            .map(|c| unsafe { qjs::JS_DupValue(cx, c.node) })
            .collect();
        state.shown = next;
        shown
    };
    free_values(cx, dropped);
    // `when` falsy and nothing left to show (the last exit ended, which
    // runs this memo again, or the children went at once): their root goes.
    if hidden {
        release_content(cx, key);
    }
    for (id, phase) in phases {
        dom(cx).push(
            cx,
            Op::SetProp {
                id,
                prop: Prop::Presence(phase),
            },
        )?;
    }
    for (id, generation) in starts {
        let enter = settle_fn(cx, key, id, generation)?;
        // Its look from the next display frame, or a frame's time where
        // none comes, whichever is first.
        call_global(cx, c"requestAnimationFrame", enter, None);
        call_global(cx, c"setTimeout", enter, Some(FIRST_FRAME_MS));
        // SAFETY: owned.
        unsafe { qjs::JS_FreeValue(cx, enter) };
    }
    for (id, generation) in exits {
        wait_exit(cx, key, id, generation)?;
    }
    Ok(new_array(cx, shown))
}

/// The value `when`'s children rendered as (owned): rendered under a root
/// of their own the first time, and kept while they show or leave, so that
/// `when` turning truthy again while they leave takes the same nodes back.
fn content(cx: *mut JsContext, key: u32, owner: u32, props: JsValue) -> Result<JsValue, JsValue> {
    if let Some((_, value)) = dom(cx)
        .presences
        .borrow()
        .get(&key)
        .and_then(|s| s.content.as_ref())
    {
        // SAFETY: a dup of a live value.
        return Ok(unsafe { qjs::JS_DupValue(cx, *value) });
    }
    let (root, value) = reactive::with_root_under(cx, owner, || children_memo(cx, props));
    let value = match value {
        Ok(v) => v,
        Err(e) => {
            reactive::dispose_owner(cx, root);
            return Err(e);
        }
    };
    let mut presences = dom(cx).presences.borrow_mut();
    let Some(state) = presences.get_mut(&key) else {
        drop(presences);
        reactive::dispose_owner(cx, root);
        return Ok(value);
    };
    // SAFETY: a dup the state keeps.
    state.content = Some((root, unsafe { qjs::JS_DupValue(cx, value) }));
    Ok(value)
}

/// Calls global function `name` with `f` (borrowed) and, if given, a
/// number; without the function (a host with no frames or timers), calls
/// `f` now.
fn call_global(cx: *mut JsContext, name: &std::ffi::CStr, f: JsValue, number: Option<f64>) {
    // SAFETY: values got are freed; a failed call's exception is dropped,
    // the cap below never depending on it.
    unsafe {
        let global = qjs::JS_GetGlobalObject(cx);
        let g = qjs::JS_GetPropertyStr(cx, global, name.as_ptr());
        qjs::JS_FreeValue(cx, global);
        let r = if qjs::JS_IsFunction(cx, g) {
            let mut args = [f, qjs::JS_NewFloat64(number.unwrap_or(0.0))];
            let n = if number.is_some() { 2 } else { 1 };
            qjs::JS_Call(cx, g, UNDEFINED, n, args.as_mut_ptr())
        } else {
            qjs::JS_Call(cx, f, UNDEFINED, 0, ptr::null_mut())
        };
        qjs::JS_FreeValue(cx, g);
        if qjs::JS_IsException(r) {
            qjs::JS_FreeValue(cx, qjs::JS_GetException(cx));
        } else {
            qjs::JS_FreeValue(cx, r);
        }
    }
}

/// Waits for the exit of child `id` (change `generation`): asks the core
/// how long its transitions run with its ending look, then ends it after
/// that long.
fn wait_exit(cx: *mut JsContext, key: u32, id: NodeId, generation: u32) -> Result<(), JsValue> {
    let call = crate::components::next_call(cx);
    dom(cx).push(
        cx,
        Op::Command {
            id,
            command: Command::TransitionTime { call },
        },
    )?;
    let promise = crate::components::promise(cx, call);
    // SAFETY: new values; the function keeps dups of `data`.
    unsafe {
        if qjs::JS_IsException(promise) {
            return Err(promise);
        }
        let mut data = [num(key), num(id), num(generation)];
        let wait = qjs::JS_NewCFunctionData(cx, Some(exit_wait), 1, 0, 3, data.as_mut_ptr());
        if qjs::JS_IsException(wait) {
            qjs::JS_FreeValue(cx, promise);
            return Err(wait);
        }
        let then = qjs::JS_GetPropertyStr(cx, promise, c"then".as_ptr());
        let mut args = [wait];
        let r = qjs::JS_Call(cx, then, promise, 1, args.as_mut_ptr());
        for v in [then, wait, promise] {
            qjs::JS_FreeValue(cx, v);
        }
        if qjs::JS_IsException(r) {
            return Err(r);
        }
        qjs::JS_FreeValue(cx, r);
    }
    Ok(())
}

/// The core's answer to an exit's `TransitionTime` (milliseconds): ends it
/// that long after.
unsafe extern "C" fn exit_wait(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    let mut ms = 0f64;
    // SAFETY: a number argument (0 for another value), three data values.
    unsafe {
        if qjs::JS_ToFloat64(cx, &mut ms, arg(argc, argv, 0)) != 0 {
            qjs::JS_FreeValue(cx, qjs::JS_GetException(cx));
            ms = 0.0;
        }
        let mut ids = [0u32; 3];
        for (i, id) in ids.iter_mut().enumerate() {
            *id = to_u32(cx, *data.add(i));
        }
        let Ok(end) = settle_fn(cx, ids[0], ids[1], ids[2]) else {
            return qjs::JS_EXCEPTION;
        };
        let ms = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
        call_global(cx, c"setTimeout", end, Some(ms));
        qjs::JS_FreeValue(cx, end);
    }
    UNDEFINED
}

/// A function ending change `generation` of child `id` of presence
/// `key` (owned).
fn settle_fn(
    cx: *mut JsContext,
    key: u32,
    id: NodeId,
    generation: u32,
) -> Result<JsValue, JsValue> {
    // SAFETY: new values; the function keeps dups of `data`.
    unsafe {
        let mut data = [num(key), num(id), num(generation)];
        let f = qjs::JS_NewCFunctionData(cx, Some(settle), 0, 0, 3, data.as_mut_ptr());
        if qjs::JS_IsException(f) {
            Err(f)
        } else {
            Ok(f)
        }
    }
}

/// Ends change `generation` of a child, if it is still that child's: its
/// starting look gives way to its own, or, leaving, it goes.
unsafe extern "C" fn settle(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    let mut ids = [0u32; 3];
    // SAFETY: three number data values.
    for (i, id) in ids.iter_mut().enumerate() {
        *id = to_u32(cx, unsafe { *data.add(i) });
    }
    let [key, id, generation] = ids;
    let mut entered = false;
    let mut gone = None;
    let mut version = None;
    {
        let mut presences = dom(cx).presences.borrow_mut();
        let Some(state) = presences.get_mut(&key) else {
            return UNDEFINED;
        };
        let Some(i) = state.shown.iter().position(|c| c.id == id) else {
            return UNDEFINED;
        };
        match state.shown[i].phase {
            Phase::Starting(g) if g == generation => {
                state.shown[i].phase = Phase::Present;
                entered = true;
            }
            Phase::Ending(g) if g == generation => {
                gone = Some(state.shown.remove(i).node);
                state.versions = state.versions.wrapping_add(1);
                // SAFETY: a dup of a live value.
                version = Some((
                    unsafe { qjs::JS_DupValue(cx, state.version) },
                    state.versions,
                ));
            }
            _ => {}
        }
    }
    if entered
        && let Err(e) = dom(cx).push(
            cx,
            Op::SetProp {
                id,
                prop: Prop::Presence(PresencePhase::Present),
            },
        )
    {
        return e;
    }
    if let Some(node) = gone {
        // Its phase goes with it: inserted again later, it is a new child.
        let _ = dom(cx).push(
            cx,
            Op::SetProp {
                id,
                prop: Prop::Presence(PresencePhase::Present),
            },
        );
        // SAFETY: owned.
        unsafe { qjs::JS_FreeValue(cx, node) };
    }
    if let Some((signal, n)) = version {
        reactive::set_signal(cx, signal, num(n));
        // SAFETY: ours, freed.
        unsafe { qjs::JS_FreeValue(cx, signal) };
    }
    reactive::finish_value(cx, UNDEFINED)
}

/// `when`'s children rendered, all of them gone and `when` falsy (the
/// caller's): their root goes, and `when` turning truthy again renders
/// them anew.
fn release_content(cx: *mut JsContext, key: u32) {
    let content = {
        let mut presences = dom(cx).presences.borrow_mut();
        let Some(state) = presences.get_mut(&key) else {
            return;
        };
        if !state.shown.is_empty() || state.content.is_none() {
            return;
        }
        state.content.take()
    };
    if let Some((root, value)) = content {
        reactive::dispose_owner(cx, root);
        // SAFETY: owned.
        unsafe { qjs::JS_FreeValue(cx, value) };
    }
}

/// The cleanup of the owner a presence was made under: frees it.
unsafe extern "C" fn presence_free(
    cx: *mut JsContext,
    _this: JsValue,
    _argc: c_int,
    _argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: one number data value.
    let key = to_u32(cx, unsafe { *data });
    let state = dom(cx).presences.borrow_mut().remove(&key);
    if let Some(state) = state {
        state.free(cx);
    }
    UNDEFINED
}
