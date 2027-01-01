//! Shortcut parsing and matching retain the shared native keymap rules.
use std::{
    cell::{Cell, RefCell},
    sync::Arc,
};

use nsh_core::{
    Op, Prop, ROOT_ID,
    actions::{Action, ActionError, ActionKeymap},
    element::{JsHost, PropError},
    js::host::HostInput,
    keymap::{KeyBinding, Keymap, Keystroke, OverFocused, When},
    platform::Os,
};

use super::{
    bindings::Bindings,
    values::{Args, Value},
};

/// The first id of the bindings `keymap.js` sends for actions (its
/// `ACTION_IDS`), as on native: the ids of `keymap.bind`'s handlers stay
/// below it, and those of Rust's own shortcuts start at `1 << 31`.
const ACTION_IDS: u32 = 1 << 30;

type ActionsFn = fn(&Bindings, u32, &Args) -> Result<Value, PropError>;

thread_local! {
    /// [`actions`], once [`link_actions`] ran.
    static ACTIONS: Cell<Option<ActionsFn>> = const { Cell::new(None) };
}

/// Links the action keymap and its default tables (`nsh_feature_keymap`).
pub(crate) fn link_actions() {
    // `black_box`: as in `nsh_feature_woff`, without it LTO calls the one
    // function the slot ever holds directly.
    ACTIONS.with(|slot| slot.set(Some(std::hint::black_box(actions as ActionsFn))));
}

/// The action keymap's calls (452 to 456). An app published without the
/// gate has no `onAction`, `load` or `keystrokesFor`: what it binds to an
/// action could run nothing.
pub(super) fn call_actions(host: &Bindings, op: u32, args: &Args) -> Result<Value, PropError> {
    match ACTIONS.with(Cell::get) {
        Some(actions) => actions(host, op, args),
        None => Ok(Value(0)),
    }
}

/// An app's action keymap.
struct Actions {
    keymap: ActionKeymap,
    /// The keystrokes that run an action at the root, with its name. `None`:
    /// not worked out since the last `load`. Registering an action only looks
    /// here, not through every default binding.
    roots: Option<Vec<(Keystroke, String)>>,
    /// The keystrokes sent for actions, by `id - ACTION_IDS`.
    keys: Vec<Keystroke>,
}

/// `keymap.js`'s calls on the action keymap. The last arguments: Apple's
/// conventions, and whether the app has called before; its first call makes
/// the keymap, with the defaults of the OS the browser runs on.
fn actions(host: &Bindings, op: u32, args: &Args) -> Result<Value, PropError> {
    thread_local! {
        // Here and not in `Bindings`, so that only the gate links it.
        static APP: RefCell<Option<Actions>> = const { RefCell::new(None) };
    }
    let apple = args.index(3)?.truthy();
    let made = args.index(4)?.truthy();
    APP.with_borrow_mut(|app| {
        if !made {
            *app = None;
        }
        let app = app.get_or_insert_with(|| Actions {
            keymap: ActionKeymap::defaults(Os::Web, apple),
            roots: None,
            keys: Vec::new(),
        });
        app.call(host, op, args)
    })
}

impl Actions {
    fn call(&mut self, host: &Bindings, op: u32, args: &Args) -> Result<Value, PropError> {
        let Self {
            keymap,
            roots,
            keys,
        } = self;
        let text = |i: usize| args.index(i).map(|v| v.as_string().unwrap_or_default());
        let error = |e: ActionError| PropError(e.to_string());
        match op {
            // `load(json)`.
            452 => {
                keymap.load_json(&text(0)?).map_err(error)?;
                *roots = None;
            }
            // `bind(keystroke, action | null, context)`.
            453 => {
                let keystroke = text(0)?;
                let action = args.index(1)?.as_string();
                let context = args.index(2)?.as_string();
                action
                    .as_deref()
                    .map(Action::new)
                    .transpose()
                    .and_then(|action| keymap.bind(&keystroke, action, context.as_deref()))
                    .map_err(error)?;
                // The newest binding at the root decides. A key stays where it
                // is: a press matched before the new table is mounted still
                // comes with its old index.
                if context.is_none()
                    && let Some(roots) = roots
                {
                    let key = parse(&keystroke, args.index(3)?.truthy())?;
                    let at = roots.iter().position(|(k, _)| *k == key);
                    match (at, action) {
                        (Some(i), Some(name)) => roots[i].1 = name,
                        (Some(i), None) => _ = roots.remove(i),
                        (None, Some(name)) => roots.push((key, name)),
                        (None, None) => {}
                    }
                }
            }
            // `keystrokesFor(action)`.
            454 => {
                let keys = keymap.keystrokes_for(&text(0)?, &[]);
                let texts: Result<Vec<Value>, PropError> =
                    keys.iter().map(|k| Value::string(&k.to_string())).collect();
                return Value::array(texts?);
            }
            // The table of shortcuts, `(names, entries)`: the keystrokes whose
            // root action has one of the handlers named, then the entries of
            // 451. Contexts come from the focus chain; until elements carry
            // them, only root bindings fire, as on native.
            455 => {
                let list = args.index(0)?;
                let mut names = Vec::new();
                for i in 0..list.length()?.unwrap_or(0) {
                    let name = list.index(i)?.as_string().unwrap_or_default();
                    names.push(Action::new(&name).map_err(error)?);
                }
                names.sort_unstable_by(|a, b| a.name().cmp(b.name()));
                let roots = roots.get_or_insert_with(|| {
                    let named = |key: Keystroke| {
                        let action = keymap.resolve(&key, &[])?;
                        Some((key, action.name().to_owned()))
                    };
                    keymap.keystrokes().into_iter().filter_map(named).collect()
                });
                let handled: Vec<Keystroke> = roots
                    .iter()
                    .filter(|(_, action)| {
                        names
                            .binary_search_by(|n| n.name().cmp(action.as_str()))
                            .is_ok()
                    })
                    .map(|(key, _)| *key)
                    .collect();
                let bindings = (ACTION_IDS..)
                    .zip(&handled)
                    .map(|(id, key)| KeyBinding::new(id, *key, When::Auto, false))
                    .collect();
                send(host, bindings, args.index(1)?, args.index(3)?.truthy())?;
                *keys = handled;
            }
            // What the `i`th of them runs now: `[action, args, keystroke]`.
            _ => {
                let i = args.index(0)?.as_number().unwrap_or(0.0) as usize;
                if let Some(key) = keys.get(i)
                    && let Some(action) = keymap.resolve(key, &[])
                {
                    let given = match action.args() {
                        Some(args) => Value(host.json(args)?.0[0] as u32),
                        None => Value(0),
                    };
                    return Value::array([
                        Value::string(action.name())?,
                        given,
                        Value::string(&key.to_string())?,
                    ]);
                }
            }
        }
        Ok(Value(0))
    }
}

/// `label(text)` (450), and the whole table of shortcuts (451). `keymap.js`
/// checked the types and the options.
pub(super) fn call(host: &Bindings, op: u32, args: &Args) -> Result<Value, PropError> {
    let apple = args.index(1)?.truthy();
    let first = args.index(0)?;
    if op == 450 {
        let key = parse(&first.as_string().unwrap_or_default(), apple)?;
        return Value::string(&key.label(Os::Web, apple));
    }
    send(host, Vec::new(), first, apple)?;
    Ok(Value(0))
}

fn parse(text: &str, apple: bool) -> Result<Keystroke, PropError> {
    Keystroke::parse_with(text, apple).map_err(|e| PropError(e.to_string()))
}

/// Sends the table of shortcuts: `bindings`, then the `entries` of
/// `keymap.bind`'s handlers.
fn send(
    host: &Bindings,
    mut bindings: Vec<KeyBinding>,
    entries: &Value,
    apple: bool,
) -> Result<(), PropError> {
    for index in 0..entries.length()?.unwrap_or(0) {
        let entry = entries.index(index)?;
        let text = entry.index(0)?.as_string().unwrap_or_default();
        let id = entry.index(1)?.as_number().unwrap_or(0.0) as u32;
        let key = parse(&text, apple)?;
        if let Some(why) = key.reserved(Os::Web) {
            return Err(PropError(format!("{text:?} cannot be bound: {why}")));
        }
        let when = match entry.index(2)?.as_string().as_deref() {
            Some("always") => When::Always,
            Some("notEditing") => When::NotEditing,
            _ => When::Auto,
        };
        let over = entry.index(6)?;
        let over_focused = match over.as_string() {
            Some(_) => OverFocused::Pointer,
            None => OverFocused::from(over.truthy()),
        };
        let binding = KeyBinding::new(id, key, when, entry.index(3)?.truthy());
        bindings.push(
            binding
                .passing_through(entry.index(4)?.truthy())
                .focus_keys(entry.index(5)?.truthy())
                .over_focused(over_focused),
        );
    }
    host.ops.borrow_mut().push(Op::SetProp {
        id: ROOT_ID,
        prop: Prop::Keymap(Arc::new(Keymap::new(bindings))),
    });
    Ok(())
}
