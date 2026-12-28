//! Shortcut parsing and matching retain the shared native keymap rules.
use std::{any::Any, cell::Cell, sync::Arc};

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
/// `ACTION_IDS`); the ids of `keymap.bind`'s handlers stay below it.
const ACTION_IDS: u32 = 0xf000_0000;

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
        // A mistyped keystroke is still an error.
        None if op == 453 => {
            let text = args.index(0)?.as_string().unwrap_or_default();
            Keystroke::parse_with(&text, args.index(3)?.truthy())
                .map_err(|e| PropError(format!("keymap.bind: {e}")))?;
            Ok(Value(0))
        }
        None => Ok(Value(0)),
    }
}

/// An app's action keymap ([`Bindings::actions`]).
struct Actions {
    keymap: ActionKeymap,
    /// The keystrokes sent for actions, by `id - ACTION_IDS`.
    keys: Vec<Keystroke>,
}

/// `keymap.js`'s calls on the action keymap, made with the defaults of the
/// OS the browser runs on first. The last argument: Apple's conventions.
fn actions(host: &Bindings, op: u32, args: &Args) -> Result<Value, PropError> {
    let apple = args.index(3)?.truthy();
    let mut slot = host.actions.borrow_mut();
    let slot: &mut Box<dyn Any> = slot.get_or_insert_with(|| {
        Box::new(Actions {
            keymap: ActionKeymap::defaults(Os::Web, apple),
            keys: Vec::new(),
        })
    });
    let Some(Actions { keymap, keys }) = slot.downcast_mut() else {
        return Ok(Value(0));
    };
    let text = |i: usize| args.index(i).map(|v| v.as_string().unwrap_or_default());
    let strings = |keys: &[Keystroke]| {
        let texts: Result<Vec<Value>, PropError> =
            keys.iter().map(|k| Value::string(&k.to_string())).collect();
        Value::array(texts?)
    };
    let error = |of: &'static str| move |e: ActionError| PropError(format!("keymap.{of}: {e}"));
    match op {
        // `load(json)`.
        452 => {
            keymap.load_json(&text(0)?).map_err(error("load"))?;
        }
        // `bind(keystroke, action | null, context)`.
        453 => {
            let action = args.index(1)?.as_string();
            let action = action.map(|name| Action::new(&name)).transpose();
            let context = args.index(2)?.as_string();
            action
                .and_then(|action| {
                    keymap.bind(&text(0).unwrap_or_default(), action, context.as_deref())
                })
                .map_err(error("bind"))?;
        }
        // `keystrokesFor(action)`.
        454 => return strings(&keymap.keystrokes_for(&text(0)?, &[])),
        // The keystrokes whose root action has one of the handlers named.
        // Contexts come from the focus chain; until elements carry them,
        // only root bindings fire, as on native.
        455 => {
            let list = args.index(0)?;
            let mut names = Vec::new();
            for i in 0..list.length()?.unwrap_or(0) {
                let name = list.index(i)?.as_string().unwrap_or_default();
                names.push(Action::new(&name).map_err(error("onAction"))?);
            }
            *keys = keymap.keystrokes();
            keys.retain(|key| {
                keymap
                    .resolve(key, &[])
                    .is_some_and(|action| names.iter().any(|n| n.name() == action.name()))
            });
            return strings(keys);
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

pub(super) fn call(host: &Bindings, op: u32, args: &Args) -> Result<Value, PropError> {
    let apple = args.index(1)?.truthy();
    if op == 450 {
        let text = args
            .index(0)?
            .as_string()
            .ok_or_else(|| PropError("expected shortcut text".into()))?;
        let key = Keystroke::parse_with(&text, apple)
            .map_err(|e| PropError(format!("keymap.label: {e}")))?;
        return Value::string(&key.label(Os::Web, apple));
    }
    let entries = args.index(0)?;
    let mut bindings = Vec::new();
    for index in 0..entries.length()?.unwrap_or(0) {
        let entry = entries.index(index)?;
        let text = entry
            .index(0)?
            .as_string()
            .ok_or_else(|| PropError("expected shortcut text".into()))?;
        let id = entry
            .index(1)?
            .as_number()
            .ok_or_else(|| PropError("invalid shortcut ID".into()))? as u32;
        let key = Keystroke::parse_with(&text, apple)
            .map_err(|e| PropError(format!("keymap.bind: {e}")))?;
        if id < ACTION_IDS
            && let Some(why) = key.reserved(Os::Web)
        {
            return Err(PropError(format!(
                "keymap.bind: {text:?} cannot be bound: {why}"
            )));
        }
        let when = match entry.index(2)?.as_string().as_deref() {
            None => When::Auto,
            Some("always") => When::Always,
            Some("notEditing") => When::NotEditing,
            _ => {
                return Err(PropError(
                    "keymap.bind: when must be always or notEditing".into(),
                ));
            }
        };
        let over = entry.index(6)?;
        let over_focused = match over.as_string().as_deref() {
            None => OverFocused::from(over.truthy()),
            Some("pointer") => OverFocused::Pointer,
            _ => {
                return Err(PropError(
                    "keymap.bind: overFocused must be a boolean or pointer".into(),
                ));
            }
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
    Ok(Value(0))
}
