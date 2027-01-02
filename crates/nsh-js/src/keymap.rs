//! `nsh/keymap`: app-level keyboard shortcuts.
//!
//! `keymap.bind("mod+k", handler)` parses the keystroke natively
//! (`nsh_core::keymap`) and keeps the handler. After a turn that changed
//! them the surface's whole table goes to the platform (`Prop::Keymap` on
//! the root). The platform decides on the spot whether a key fires a binding
//! and consumes it, then reports the binding's id with the root's
//! `KeyCommand` event, which runs the handler here: the main thread never
//! waits for JS.
//!
//! A binding made while a component renders (or an effect runs) is undone
//! with it; one made by a module's top-level code is undone when hot
//! module replacement runs that module again (`hot::undo_on_rerun`).

use std::{
    cell::{Cell, RefCell},
    sync::Arc,
};

use nsh_core::{
    EventKind, NodeId, Op, Prop, ROOT_ID,
    actions::ActionKeymap,
    keymap::{KeyBinding, KeyBindings, Keystroke, OverFocused, When, apple_keys},
};
use rquickjs::qjs;

use crate::{
    modules::{Export, Item, Ts},
    reactive::NONE_OWNER,
    web::js::{self, Args, Ctx, R, Raw, UNDEFINED, V, closure, native, type_error},
};

/// What a binding runs.
struct Handler {
    /// The keystroke as the app wrote it (what the handler gets): its own
    /// string, so that none is copied.
    text: V,
    /// The implicit first window a `forFocus` binding was made in while it
    /// rendered: the one it fires in once it opens ([`first_window_opened`]).
    first_window: Option<NodeId>,
    handler: V,
    /// The binding made before it in the same call.
    before: Option<u32>,
}

/// How a binding fires: `keymap.bind`'s options.
#[derive(Clone, Copy, Default)]
struct Options {
    when: When,
    repeat: bool,
    pass_through: bool,
    for_focus: bool,
    /// What it takes from the focused control (`overFocused`).
    over_focused: OverFocused,
    /// Where it fires; `None`: the current window, or every window in the
    /// app root.
    scope: Option<Scope>,
}

/// `keymap.bind`'s `scope`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Every window.
    App,
    /// The window the binding is made in.
    Window,
}

/// A context's bindings, oldest first.
#[derive(Default)]
pub(crate) struct Keymap {
    /// By who makes each ([`maker`]).
    bindings: RefCell<KeyBindings<(u32, u32), Handler>>,
    /// The last number given to a maker with no owner or an action handler.
    next: Cell<u32>,
    /// The root listens to [`on_key_command`].
    listening: Cell<bool>,
    /// An action's keystroke or handler came or went since the last table.
    actions_changed: Cell<bool>,
    /// The view or component whose event handler runs.
    event_view: Cell<Option<NodeId>>,
    /// The action keymap: the platform's defaults and the app's tables
    /// (made on first use).
    actions: RefCell<Option<ActionKeymap>>,
    /// `onAction` handlers, oldest first.
    handlers: RefCell<Vec<ActionHandler>>,
    /// The keystrokes of the action keymap at the last table, by `id -
    /// ACTION_IDS`. It only grows, so one has the same id in every table.
    action_keys: RefCell<Vec<Keystroke>>,
}

/// An `onAction` handler.
struct ActionHandler {
    id: u32,
    name: String,
    handler: V,
}

/// The first id of the bindings sent for actions (`keymap.bind`'s own ids
/// stay below it).
const ACTION_IDS: u32 = 1 << 30;

impl Keymap {
    /// Frees the handlers (the state is unregistered).
    pub(crate) fn free_all(&self) {
        self.bindings.take();
        self.handlers.borrow_mut().clear();
    }
}

/// Runs `f`, the handler of an event of node `view`: a `forFocus` binding it
/// makes is of that view's window.
pub(crate) fn in_event_of<T>(cx: Ctx, view: NodeId, f: impl FnOnce() -> T) -> T {
    struct Restore<'a>(&'a Cell<Option<NodeId>>, Option<NodeId>);
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            self.0.set(self.1);
        }
    }
    let at = &keymap(cx).event_view;
    let _restore = Restore(at, at.replace(Some(view)));
    f()
}

/// Runs `f`, the handler of a shortcut or a menu item that belongs to the
/// window of node `node` (a window's root node, the view a context menu is
/// on), or with `None` to the app (every window's): it reads that window's
/// color scheme, or for the app's, the focused window's, else the main
/// window's, as a view's handler reads the window of its view
/// ([`in_event_of`]).
pub(crate) fn in_window_of<T>(cx: Ctx, node: Option<NodeId>, f: impl FnOnce() -> T) -> T {
    let node = node
        .or_else(|| crate::window::focused_node(cx))
        .unwrap_or(ROOT_ID);
    in_event_of(cx, node, f)
}

/// The view whose event handler runs ([`in_event_of`]), if one does.
pub(crate) fn event_view(cx: Ctx) -> Option<NodeId> {
    keymap(cx).event_view.get()
}

/// Runs `f` on the action keymap, made with the platform's defaults first.
fn with_actions<T>(cx: Ctx, f: impl FnOnce(&mut ActionKeymap) -> T) -> T {
    let k = keymap(cx);
    let mut actions = k.actions.borrow_mut();
    let actions = actions.get_or_insert_with(|| {
        ActionKeymap::defaults(os(cx), crate::env::current(cx).apple_keyboard)
    });
    f(actions)
}

fn keymap<'a>(cx: Ctx) -> &'a Keymap {
    // SAFETY: a projection of the state's field, by shared reference.
    unsafe { &(*crate::state::state(cx)).keymap }
}

fn os(cx: Ctx) -> nsh_core::platform::Os {
    // SAFETY: the state's renderer, by shared reference.
    unsafe { &(*crate::state::state(cx)).dom }.os()
}

/// Whether shortcuts follow Apple's conventions here (`mod` is Command):
/// the app's OS, or for a browser the platform it runs on.
fn apple(cx: Ctx) -> bool {
    apple_keys(os(cx), crate::env::current(cx).apple_keyboard)
}

/// The `keymap` object.
fn make(cx: Ctx) -> Raw {
    let made = (|| -> R<V> {
        let obj = js::new_object(cx)?;
        let bind = js::function(cx, c"bind", bind, 3)?;
        js::define(cx, obj.raw(), "bind", bind, true)?;
        let label = js::function(cx, c"label", label, 1)?;
        js::define(cx, obj.raw(), "label", label, true)?;
        let keystrokes_for = js::function(cx, c"keystrokesFor", keystrokes_for, 1)?;
        js::define(cx, obj.raw(), "keystrokesFor", keystrokes_for, true)?;
        let load = js::function(cx, c"load", load, 1)?;
        js::define(cx, obj.raw(), "load", load, true)?;
        let on_action = js::function(cx, c"onAction", on_action, 2)?;
        js::define(cx, obj.raw(), "onAction", on_action, true)?;
        Ok(obj)
    })();
    made.map_or(qjs::JS_EXCEPTION, V::take)
}

/// The options: `when` (`undefined`, `"always"` or `"notEditing"`),
/// `repeat`, `passThrough`, `forFocus`, `overFocused` (a boolean or
/// `"pointer"`) and `scope` (`"app"` or `"window"`).
fn parse_options(cx: Ctx, options: Raw) -> R<Options> {
    if js::is_nullish(options) {
        return Ok(Options::default());
    }
    if !js::is_object(options) {
        return Err(type_error(cx, "keymap.bind: options must be an object"));
    }
    let repeat = js::to_bool(cx, js::get(cx, options, "repeat")?.raw());
    let pass_through = js::to_bool(cx, js::get(cx, options, "passThrough")?.raw());
    let for_focus = js::to_bool(cx, js::get(cx, options, "forFocus")?.raw());
    let over = js::get(cx, options, "overFocused")?;
    // SAFETY: an inline tag check.
    let over_focused = if !unsafe { qjs::JS_IsString(over.raw()) } {
        if js::to_bool(cx, over.raw()) {
            OverFocused::Always
        } else {
            OverFocused::Never
        }
    } else {
        match js::to_string(cx, over.raw())?.as_str() {
            "pointer" => OverFocused::Pointer,
            other => {
                return Err(type_error(
                    cx,
                    &format!(
                        "keymap.bind: overFocused must be a boolean or \"pointer\", not {other:?}"
                    ),
                ));
            }
        }
    };
    let scope = js::get(cx, options, "scope")?;
    let scope = if scope.is_undefined() {
        None
    } else {
        Some(match js::to_string(cx, scope.raw())?.as_str() {
            "app" => Scope::App,
            "window" => Scope::Window,
            other => {
                return Err(type_error(
                    cx,
                    &format!("keymap.bind: scope must be \"app\" or \"window\", not {other:?}"),
                ));
            }
        })
    };
    let value = js::get(cx, options, "when")?;
    if value.is_undefined() {
        return Ok(Options {
            when: When::Auto,
            repeat,
            pass_through,
            for_focus,
            over_focused,
            scope,
        });
    }
    let when = match js::to_string(cx, value.raw())?.as_str() {
        "always" => When::Always,
        "notEditing" => When::NotEditing,
        other => {
            return Err(type_error(
                cx,
                &format!("keymap.bind: when must be \"always\" or \"notEditing\", not {other:?}"),
            ));
        }
    };
    Ok(Options {
        when,
        repeat,
        pass_through,
        for_focus,
        over_focused,
        scope,
    })
}

native! {
    /// `label(keystroke)`: the keystroke as hints show it here (`⇧⌘L`,
    /// `Ctrl+Shift+L`).
    fn label(cx, _this, args) {
        let text = js::to_string(cx, args.get(0))?;
        let keystroke = Keystroke::parse_with(&text, apple(cx))
            .map_err(|e| type_error(cx, &format!("keymap.label: {e}")))?;
        let ctrl = crate::env::current(cx).ctrl_for_command;
        js::string(cx, &keystroke.pressed(ctrl).label(os(cx), apple(cx)))
    }
}

native! {
    /// `keystrokesFor(action)`: the keystrokes that run the action at the
    /// root, in the order they were bound.
    fn keystrokes_for(cx, _this, args) {
        let name = js::to_string(cx, args.get(0))?;
        let keys = with_actions(cx, |a| a.keystrokes_for(&name, &[]));
        let items = keys
            .iter()
            .map(|key| js::string(cx, &key.to_string()))
            .collect::<R<Vec<V>>>()?;
        js::new_array(cx, items)
    }
}

native! {
    /// `bind(keystroke, handler, options?)` or `bind({ keystroke: handler },
    /// options?)`: returns a function that removes the bindings.
    fn bind(cx, _this, args) {
        let first = args.get(0);
        // `bind(keystroke, action | null, { context })`: a binding of the
        // action keymap.
        // SAFETY: an inline tag check.
        let second = args.get(1);
        if !js::is_object(first)
            && unsafe { qjs::JS_IsString(second) || qjs::JS_IsNull(second) }
        {
            return bind_action(cx, first, second, args.get(2));
        }
        let (pairs, options) = if js::is_object(first) && !js::is_function(cx, first) {
            (js::entries(cx, first, Ok)?, args.get(1))
        } else if js::is_nullish(first) {
            return Err(type_error(
                cx,
                "keymap.bind: expected a keystroke (\"mod+k\") or an object of keystrokes and handlers",
            ));
        } else {
            // SAFETY: a live value; the result is checked, then owned.
            let text = V::checked(cx, unsafe { qjs::JS_ToString(cx, first) })?;
            (vec![(text, V::dup(cx, args.get(1)))], args.get(2))
        };
        let options = parse_options(cx, options)?;
        let current = crate::window::keymap_window(cx);
        let window = match (options.scope, current) {
            (Some(Scope::App), _) => None,
            (Some(Scope::Window), crate::window::KeymapWindow::Window(id)) => Some(id),
            (Some(Scope::Window), crate::window::KeymapWindow::Surface) => None,
            // The app root is not a window: an explicit window scope there
            // is a mistake, not an app-wide binding.
            (Some(Scope::Window), crate::window::KeymapWindow::None) => {
                return Err(type_error(
                    cx,
                    "keymap.bind: scope \"window\" needs a window: bind it in a component inside <Window>, or use scope \"app\"",
                ));
            }
            (None, crate::window::KeymapWindow::Window(id)) => Some(id),
            (
                None,
                crate::window::KeymapWindow::Surface | crate::window::KeymapWindow::None,
            ) if !options.for_focus => None,
            // The focus of a window stays while another has the keyboard,
            // whose keys are not that focus' own.
            (None, _) => crate::window::focus_window(cx, keymap(cx).event_view.get()),
        };
        let first_window = (options.for_focus && options.scope.is_none() && window.is_none())
            .then(|| crate::window::rendering_first_window(cx))
            .flatten();
        let (os, apple) = (os(cx), apple(cx));
        let by = maker(cx);
        let bindings = &keymap(cx).bindings;
        let mut last = None;
        for (text, handler) in pairs {
            // With one that cannot be bound none of them is.
            let keystroke = js::with_usv_str(cx, text.raw(), |text| {
                bindable(cx, text, handler.raw(), os, apple)
            });
            let keystroke = keystroke
                .unwrap_or(Err(js::Throw))
                .inspect_err(|_| unbind(cx, last))?;
            let binding = KeyBinding {
                window,
                ..KeyBinding::new(0, keystroke, options.when, options.repeat)
                    .passing_through(options.pass_through)
                    .focus_keys(options.for_focus)
                    .over_focused(options.over_focused)
            };
            let runs = Handler { text, first_window, handler, before: last };
            last = Some(bindings.borrow_mut().bind(by, binding, runs));
        }
        changed(cx);
        // Taken as they are undone: the same ids come back when their owner
        // binds these again.
        let last = Cell::new(last);
        let unbind = closure(cx, Vec::new(), move |cx, _, _| {
            unbind(cx, last.take());
            Ok(V::undefined())
        })?;
        undo_with_owner(cx, &unbind);
        Ok(unbind)
    }
}

/// The keystroke `text` that runs `handler`, if it can be bound.
fn bindable(
    cx: Ctx,
    text: &str,
    handler: Raw,
    os: nsh_core::platform::Os,
    apple: bool,
) -> R<Keystroke> {
    let keystroke = Keystroke::parse_with(text, apple)
        .map_err(|e| type_error(cx, &format!("keymap.bind: {e}")))?;
    if let Some(why) = keystroke.reserved(os) {
        return Err(type_error(
            cx,
            &format!("keymap.bind: {text:?} cannot be bound: {why}"),
        ));
    }
    if !js::is_function(cx, handler) {
        return Err(type_error(
            cx,
            &format!("keymap.bind: the handler of {text:?} is not a function"),
        ));
    }
    Ok(keystroke)
}

/// The implicit first window `id` opened: the `forFocus` bindings made in it
/// while it rendered are its own.
pub(crate) fn first_window_opened(cx: Ctx, id: NodeId) {
    let mut bindings = keymap(cx).bindings.borrow_mut();
    let made_in_it = bindings
        .iter()
        .filter(|(_, _, runs)| runs.first_window == Some(id));
    let ids: Vec<u32> = made_in_it.map(|(binding, ..)| binding.id).collect();
    for binding in ids {
        bindings.update(binding, |b| b.in_window(id));
    }
    drop(bindings);
    changed(cx);
}

/// `bind(keystroke, action | null, { context? })`.
fn bind_action(cx: Ctx, keys: Raw, action: Raw, options: Raw) -> R<V> {
    let keys = js::to_string(cx, keys)?;
    let action = if js::is_nullish(action) {
        None
    } else {
        let name = js::to_string(cx, action)?;
        Some(
            nsh_core::actions::Action::new(&name)
                .map_err(|e| type_error(cx, &format!("keymap.bind: {e}")))?,
        )
    };
    let context = if js::is_nullish(options) {
        None
    } else {
        let context = js::get(cx, options, "context")?;
        if js::is_nullish(context.raw()) {
            None
        } else {
            Some(js::to_string(cx, context.raw())?)
        }
    };
    with_actions(cx, |a| a.bind(&keys, action, context.as_deref()))
        .map_err(|e| type_error(cx, &format!("keymap.bind: {e}")))?;
    actions_changed(cx);
    Ok(V::undefined())
}

native! {
    /// `load(json)`: loads a keymap table (a JSON string or the value) over
    /// the defaults and the tables loaded before.
    fn load(cx, _this, args) {
        let value = args.get(0);
        // SAFETY: an inline tag check.
        let json = if unsafe { qjs::JS_IsString(value) } {
            js::to_string(cx, value)?
        } else {
            json_stringify(cx, value)?
        };
        with_actions(cx, |a| a.load_json(&json))
            .map_err(|e| type_error(cx, &format!("keymap.load: {e}")))?;
        actions_changed(cx);
        Ok(V::undefined())
    }
}

native! {
    /// `onAction(name, handler)`: runs `handler` when a key runs the action;
    /// returns a function that removes it.
    fn on_action(cx, _this, args) {
        let name = js::to_string(cx, args.get(0))?;
        nsh_core::actions::Action::new(&name)
            .map_err(|e| type_error(cx, &format!("keymap.onAction: {e}")))?;
        let handler = args.get(1);
        if !js::is_function(cx, handler) {
            return Err(type_error(cx, "keymap.onAction: the handler is not a function"));
        }
        let k = keymap(cx);
        let id = k.next.get() + 1;
        k.next.set(id);
        k.handlers.borrow_mut().push(ActionHandler {
            id,
            name,
            handler: V::dup(cx, handler),
        });
        actions_changed(cx);
        let remove = closure(cx, Vec::new(), move |cx, _, _| {
            let gone: Vec<ActionHandler> = keymap(cx)
                .handlers
                .borrow_mut()
                .extract_if(.., |h| h.id == id)
                .collect();
            if !gone.is_empty() {
                drop(gone);
                actions_changed(cx);
            }
            Ok(V::undefined())
        })?;
        undo_with_owner(cx, &remove);
        Ok(remove)
    }
}

/// Who makes a binding now: the current owner, which makes it again each
/// time it runs. Without one (an event handler, a module's top level) nobody
/// makes it again: each call is another.
fn maker(cx: Ctx) -> (u32, u32) {
    let owner = crate::reactive::owner_handle(cx);
    if owner.0 != NONE_OWNER {
        return owner;
    }
    let k = keymap(cx);
    k.next.set(k.next.get() + 1);
    (NONE_OWNER, k.next.get())
}

/// Undoes binding `last` and those made before it in the same call.
fn unbind(cx: Ctx, mut last: Option<u32>) {
    let bindings = &keymap(cx).bindings;
    while let Some(id) = last {
        // The handler is freed with no borrow held.
        let undone = bindings.borrow_mut().undo(id);
        last = undone.and_then(|runs| runs.before);
    }
    changed(cx);
}

/// The function undoing a binding runs when the current owner (a
/// component, an effect) goes, or, at a module's top level, when hot
/// module replacement runs the module again.
pub(crate) fn undo_with_owner(cx: Ctx, unbind: &V) {
    if crate::reactive::has_owner(cx) {
        let mut f = unbind.raw();
        // SAFETY: one borrowed argument; the result is a new reference.
        let r = unsafe { crate::reactive::on_cleanup(cx, UNDEFINED, 1, &mut f) };
        drop(V::own(cx, r));
    } else {
        crate::hot::undo_on_rerun(cx, unbind.clone_ref());
    }
}

/// A binding came, went or changed: [`send`] runs as the turn's ops are
/// taken.
fn changed(cx: Ctx) {
    crate::dom::shared(cx).keymap_changed.set(true);
}

/// [`changed`], for an action's keystroke or handler.
fn actions_changed(cx: Ctx) {
    keymap(cx).actions_changed.set(true);
    changed(cx);
}

/// Sends the table to the platform, if it is another than the last one.
pub(crate) fn send(cx: Ctx) -> R<()> {
    let k = keymap(cx);
    if !(k.bindings.borrow_mut().settle() | k.actions_changed.take()) {
        return Ok(());
    }
    let bindings = k.bindings.borrow();
    let own = bindings.iter().map(|(&binding, ..)| binding);
    let mut table = Vec::with_capacity(own.size_hint().1.unwrap_or_default());
    // The keystrokes whose root action has a handler. Contexts come from
    // the focus chain; until elements carry them, only root bindings (no
    // context) fire here.
    let handlers = k.handlers.borrow();
    if !handlers.is_empty() {
        with_actions(cx, |a| {
            let keys = a.keystrokes();
            for (id, &key) in (ACTION_IDS..).zip(&keys) {
                let action = a.resolve(&key, &[]);
                if action.is_some_and(|action| handlers.iter().any(|h| h.name == action.name())) {
                    table.push(KeyBinding::new(id, key, When::Auto, false));
                }
            }
            k.action_keys.replace(keys);
        });
    }
    table.extend(own);
    let listening = !table.is_empty() || !handlers.is_empty();
    drop((handlers, bindings));
    if listening != k.listening.replace(listening) {
        let on = if listening {
            js::function(cx, c"onKeyCommand", on_key_command, 1)?
        } else {
            V::undefined()
        };
        crate::dom::set_handler(cx, ROOT_ID, EventKind::KeyCommand, on.raw())
            .map_err(|_| js::Throw)?;
    }
    let op = Op::SetProp {
        id: ROOT_ID,
        prop: Prop::Keymap(Arc::new(nsh_core::keymap::Keymap::new(table))),
    };
    crate::dom::push_op(cx, op).map_err(|_| js::Throw)
}

/// The root's `onKeyCommand(id)`: runs the binding's handler with
/// `{ keystroke }` (as written; one object, as every event).
unsafe extern "C" fn on_key_command(
    cx: Ctx,
    _this: Raw,
    argc: std::ffi::c_int,
    argv: *mut Raw,
) -> Raw {
    // SAFETY: QuickJS passes `argc` live arguments.
    let args = unsafe { Args::new(argc, argv) };
    let run = || -> R<V> {
        let id = js::to_number(cx, args.get(0))? as u32;
        if id >= ACTION_IDS {
            return run_action(cx, id - ACTION_IDS);
        }
        let found = {
            let bindings = keymap(cx).bindings.borrow();
            let found = bindings.get(id);
            found.map(|(binding, _, runs)| {
                (
                    runs.handler.clone_ref(),
                    runs.text.clone_ref(),
                    binding.window,
                )
            })
        };
        // A binding removed since the platform matched it.
        let Some((handler, text, window)) = found else {
            return Ok(V::undefined());
        };
        let event = js::new_object(cx)?;
        js::define(cx, event.raw(), "keystroke", text, true)?;
        // The root's event: the handler reads the scheme of the window the
        // binding fires in, the focused one for one of every window's.
        in_window_of(cx, window, || {
            js::call(cx, handler.raw(), UNDEFINED, &[event.raw()])
        })
    };
    run().map_or(qjs::JS_EXCEPTION, V::take)
}

/// Runs the handlers of the action the `index`th action keystroke runs,
/// newest first, with `{ action, args, keystroke }`.
fn run_action(cx: Ctx, index: u32) -> R<V> {
    let k = keymap(cx);
    let Some(key) = k.action_keys.borrow().get(index as usize).copied() else {
        return Ok(V::undefined());
    };
    let Some(action) = with_actions(cx, |a| a.resolve(&key, &[]).cloned()) else {
        return Ok(V::undefined());
    };
    let handler = k
        .handlers
        .borrow()
        .iter()
        .rev()
        .find(|h| h.name == action.name())
        .map(|h| h.handler.clone_ref());
    let Some(handler) = handler else {
        return Ok(V::undefined());
    };
    let event = js::new_object(cx)?;
    js::define(
        cx,
        event.raw(),
        "action",
        js::string(cx, action.name())?,
        true,
    )?;
    let args = match action.args() {
        Some(args) => json_parse(cx, &args.to_string())?,
        None => V::undefined(),
    };
    js::define(cx, event.raw(), "args", args, true)?;
    js::define(
        cx,
        event.raw(),
        "keystroke",
        js::string(cx, &key.to_string())?,
        true,
    )?;
    // Every window's keystroke: the focused window's scheme.
    in_window_of(cx, None, || {
        js::call(cx, handler.raw(), UNDEFINED, &[event.raw()])
    })
}

fn json_parse(cx: Ctx, text: &str) -> R<V> {
    let mut bytes = text.as_bytes().to_vec();
    let len = bytes.len();
    bytes.push(0);
    // SAFETY: a NUL-terminated buffer of `len` bytes.
    V::checked(cx, unsafe {
        qjs::JS_ParseJSON(cx, bytes.as_ptr().cast(), len as _, c"<keymap>".as_ptr())
    })
}

fn json_stringify(cx: Ctx, value: Raw) -> R<String> {
    // SAFETY: a borrowed value; the result is a new reference.
    let text = V::checked(cx, unsafe {
        qjs::JS_JSONStringify(cx, value, UNDEFINED, UNDEFINED)
    })?;
    js::to_string(cx, text.raw())
}

/// `nsh/keymap`'s exports.
pub(crate) const EXPORTS: &[Item] = &[(
    "keymap",
    Export::Value(make),
    Ts::value(
        "The app's keyboard shortcuts: `keymap.bind(\"mod+k\", openSearch)`.",
        "Keymap",
    ),
)];

/// `nsh/keymap`'s types.
pub(crate) const TYPES: &str = r#"/** A section of a keymap table (`keymap.load`). */
export interface KeymapSection {
  /** The focus chain predicate (`"Editor"`, `"Select && open"`); none: the root. */
  context?: string;
  /** Keystrokes and the action each runs: a name, `[name, args]`, or `null` to unbind. */
  bindings: Record<string, string | [string, unknown] | null>;
}

/** What an action handler gets. */
export interface ActionEvent {
  /** The action's name (`"editor::Rename"`). */
  action: string;
  /** Its arguments from the keymap, if any. */
  args?: any;
  /** The keystroke that ran it. */
  keystroke: string;
}

export interface KeyBindingOptions {
  /** When the binding fires while a text input (or a web view) has the
   * keyboard focus. By default it does unless the input uses the keystroke
   * itself: keys that type, move the caret or delete, and select all, cut,
   * copy, paste, undo, redo. `"always"`: in text inputs too.
   * `"notEditing"`: never while one has the focus. */
  when?: "always" | "notEditing";
  /** Fire again on the auto-repeats of a held key (default false: once until
   * the key is released). */
  repeat?: boolean;
  /** Let the key go on after the handler runs, as if nothing were bound
   * (default false: the platform consumes the key). A binding of `"tab"`
   * that closes a popup lets the focus move on as Tab moves it. */
  passThrough?: boolean;
  /** The keys of the view that has the keyboard focus (default false). A
   * plain Return or Space (Shift allowed) presses the focused control
   * (`onPress`), and other bindings of those keys give way to it; a
   * `forFocus` binding takes them first. Bind it while your view has the
   * focus (`onFocus`) and remove it as the focus leaves (`onBlur`): a tile
   * whose Space flips its switch and whose Return opens it. On the desktops
   * it fires only in that view's window, which keeps its focus while another
   * window has the keyboard. */
  forFocus?: boolean;
  /** What the binding takes from the control with the keyboard focus
   * (default false: a focused component's own binding of the keystroke and
   * its press win over the app's).
   *
   * `true`: come before the bindings of the views, to take a key a focused
   * component binds itself, as a query editor's mod+enter over the editor's
   * insert-line-below: bind it while that view has the focus (`onFocus`)
   * and remove it as the focus leaves (`onBlur`), so the component keeps
   * the key elsewhere.
   *
   * `"pointer"`: take Return and Space from a control that a pointer gave
   * the keyboard focus. A press can focus the control it lands on (on
   * Windows, as native buttons do), and a popup a press used gives the
   * focus back to its trigger (except on macOS and iOS, where a press
   * leaves the focus where it was): with this, the binding fires instead
   * of pressing that control again. A control the keyboard focused (Tab,
   * the arrows) still takes them, and text inputs keep their keys as
   * `when` says. A media player's Space plays and pauses after a click on
   * Mute: `keymap.bind("space", toggle, { when: "notEditing", overFocused:
   * "pointer" })`. */
  overFocused?: boolean | "pointer";
  /** Where the binding fires. By default it fires in the window it is bound
   * in (a component inside `<Window>`), and in every window when it is bound
   * in the app root (a `forFocus` binding: in the window of the view with
   * the focus). `"app"`: every window, even when bound inside one.
   * `"window"`: only the window it is bound in; binding it in the app root
   * is an error. */
  scope?: "app" | "window";
}

/** The app's keyboard shortcuts: on the desktops, the web, and iOS and
 * Android with a hardware keyboard. A keystroke is modifiers and a key joined by
 * `+`, in any case (lowercase is the recommended style; a capital letter is
 * the same key, not Shift): `"mod+k"`, `"ctrl+shift+p"`, `"alt+enter"`, `"escape"`,
 * `"f5"`, `"mod+plus"`. Modifiers: `mod` (`cmdorctrl`): Command on Apple
 * platforms (and in a browser on one), Control elsewhere, for the app's own shortcuts; `cmd`
 * (`command`, `meta`, `super`, `win`), `ctrl` (`control`), `alt` (`option`,
 * `opt`), `shift`. Keys: the character a key types on the US layout without
 * Shift (`k`, `1`, `/`, `[`; `"shift+/"` for `?`), `plus` (`=`), `minus`
 * (`-`), `space`, `enter`, `escape`, `tab`, `backspace`, `delete`, `insert`,
 * `up`, `down`, `left`, `right`, `home`, `end`, `pageup`, `pagedown`, `f1` to
 * `f24`; they match on any keyboard layout, and menu shortcuts
 * (`nsh/desktop`) take the same. The platform consumes a key that fires a
 * binding, unless the binding passes it through (`passThrough`); when several bindings have its keystroke, the newest that may
 * fire runs. */
export interface Keymap {
  /** Runs `handler` when `keystroke` is pressed (it gets `{ keystroke }`,
   * the keystroke as written, in its case); returns a function that removes the binding. A binding made while a component renders is removed
   * with the component. Throws on an invalid keystroke, or one the platform
   * keeps (Command+Q, Command+H, Command+M, Control+Command+F on Apple
   * platforms; Control+Q, Alt+F4, F11 elsewhere). */
  bind(keystroke: string, handler: (e: { keystroke: string }) => void, options?: KeyBindingOptions): () => void;
  /** Binds each keystroke of `bindings` to its handler, which gets
   * `{ keystroke }` as written; returns a function that removes them all. */
  bind(bindings: Record<string, (e: { keystroke: string }) => void>, options?: KeyBindingOptions): () => void;
  /** Binds `keystroke` to the named action (`"editor::Rename"`) over the
   * defaults and the tables loaded before; `null` unbinds it. `context` is a
   * predicate on the focus chain (`"Editor"`, `"Editor && !read_only"`); none
   * binds it at the root. */
  bind(keystroke: string, action: string | null, options?: { context?: string }): void;
  /** Loads a keymap table (an array, or its JSON text) over the platform's
   * defaults and the tables loaded before: `[{ context?: "Editor",
   * bindings: { "mod+shift+r": "editor::Rename", "mod+]": ["editor::Indent", { levels: 1
   * }], "mod+shift+z": null } }]`. The same keystroke in the same context
   * rebinds it, `null` unbinds it. Throws on an invalid table, keeping none of it. */
  load(table: string | KeymapSection[]): void;
  /** Runs `handler` when a key runs the action `name`; returns a function
   * that removes it. A handler added while a component renders is removed
   * with the component; the newest handler of an action runs. */
  onAction(name: string, handler: (e: ActionEvent) => void): () => void;
  /** The keystrokes that run the action `name` (at the root, as `onAction`
   * handles it), in the order they were bound, as `ActionEvent.keystroke`
   * writes them (`"cmd+shift+k"`): the platform's defaults, the tables
   * loaded and the `bind` calls, an empty array when no key runs it. Pass
   * one to `label` to show it. */
  keystrokesFor(name: string): string[];
  /** `keystroke` as menus and hints show it where the app runs: `"⇧⌘L"` on
   * Apple platforms (and in a browser on one), `"Ctrl+Shift+L"` elsewhere,
   * for `"mod+shift+l"`; `"⌃⇧L"` in a macOS terminal that cannot report
   * Command, where Ctrl stands in for it. Throws on an invalid keystroke. */
  label(keystroke: string): string;
}
"#;

#[cfg(test)]
mod tests {
    use nsh_core::{EventPayload, PayloadValue};

    use super::*;
    use crate::Host;

    /// The ids in the table queued since the last call, if one was.
    fn table(host: &Host) -> Option<Vec<u32>> {
        let ops = host.take_ops().ops;
        ops.into_iter().rev().find_map(|op| match op {
            Op::SetProp {
                prop: Prop::Keymap(table),
                ..
            } => Some(table.bindings().iter().map(|b| b.id).collect()),
            _ => None,
        })
    }

    fn press(host: &Host, id: u32) {
        let id = EventPayload::Value(PayloadValue::Number(f64::from(id)));
        host.dispatch_event(ROOT_ID, EventKind::KeyCommand, &id);
    }

    #[test]
    fn a_shortcut_its_owner_binds_again_keeps_its_id() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { effect, keymap, signal } from "nsh";
            const count = signal(0);
            globalThis.heard = [];
            keymap.bind("f1", () => count.set(count() + 1));
            let undo;
            effect(() => {
                const n = count(), undone = undo;
                undo = keymap.bind("tab", () => heard.push(n), { repeat: n > 2 });
                // The one made before is undone already, not this one.
                undone?.();
            });
            globalThis.other = () => {
                undo();
                keymap.bind("tab", () => heard.push("other"), { repeat: true });
            };
            "#,
        )
        .unwrap();
        assert_eq!(table(&host), Some(vec![1, 2]));
        for _ in 0..2 {
            press(&host, 1);
            press(&host, 2);
            assert_eq!(table(&host), None, "the platform has this table");
        }
        // Another one, as it fires on repeats, then one of another owner.
        press(&host, 1);
        press(&host, 2);
        assert_eq!(table(&host), Some(vec![1, 3]));
        host.eval_source("other()").unwrap();
        press(&host, 3);
        assert_eq!(table(&host), Some(vec![1, 4]));
        press(&host, 4);
        host.eval_source(r#"if (heard.join() !== "1,2,other") throw Error(`heard ${heard}`);"#)
            .unwrap();
    }

    #[test]
    fn an_object_bound_again_keeps_its_ids() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { effect, keymap, signal } from "nsh";
            const count = signal(0);
            keymap.bind("f1", () => count.set(count() + 1));
            effect(() => {
                count();
                const digits = Array.from("0123456789", (key) => [`ctrl+${key}`, () => {}]);
                keymap.bind(Object.fromEntries(digits));
            });
            "#,
        )
        .unwrap();
        assert_eq!(table(&host), Some((1..=11).collect()));
        press(&host, 1);
        assert_eq!(table(&host), None, "the platform has this table");
    }
}
