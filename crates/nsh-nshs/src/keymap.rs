//! `keymap` (`nsh`) on nshs: the host side of `runtime/keymap.ts`. As on
//! nsh-js (`nsh-js/src/keymap.rs`), the keystrokes are parsed and labelled
//! by the core (`nsh_core::keymap`), the action keymap is the core's
//! [`ActionKeymap`], and every change sends the surface's whole table to
//! the core (`Prop::Keymap` on the root); the platform reports the binding
//! that fired with the root's `onKeyCommand`, which `runtime/keymap.ts`
//! listens to. The handlers stay in TypeScript, keyed by the ids given
//! here.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use nsh_core::{
    NodeId, Op, Prop, ROOT_ID,
    actions::{Action, ActionKeymap},
    keymap::{KeyBinding, Keystroke, OverFocused, When, apple_keys},
    platform::Environment,
};
use nshs::{HostError, HostModule};
use serde_json::{Value, json};

use crate::{Json, Shared};

/// A binding made by `keymap.bind(keystroke, handler)`.
struct Binding {
    id: u32,
    keystroke: Keystroke,
    options: Options,
    /// The window it fires in, as its root node (`None`: any).
    window: Option<NodeId>,
}

/// How a binding fires: `keymap.bind`'s options.
#[derive(Clone, Copy)]
struct Options {
    when: When,
    repeat: bool,
    pass_through: bool,
    for_focus: bool,
    over_focused: OverFocused,
    /// Where it fires (`None`: in the window it is bound in, if any).
    scope: Option<Scope>,
}

/// `keymap.bind`'s `scope`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    App,
    Window,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            when: When::Auto,
            repeat: false,
            pass_through: false,
            for_focus: false,
            over_focused: OverFocused::Never,
            scope: None,
        }
    }
}

/// An `onAction` handler (its function stays in TypeScript).
struct ActionHandler {
    id: u32,
    name: String,
}

/// The keymap's part of [`Shared`].
#[derive(Default)]
pub(crate) struct Keymap {
    /// Oldest first.
    bindings: Vec<Binding>,
    /// The last id given.
    next: u32,
    /// The action keymap: the platform's defaults and the app's tables
    /// (made on first use).
    actions: Option<ActionKeymap>,
    /// Oldest first.
    handlers: Vec<ActionHandler>,
    /// The keystrokes sent for actions, by `id - ACTION_IDS`.
    action_keys: Vec<Keystroke>,
}

/// The first id of the bindings sent for actions (`keymap.bind`'s own ids
/// stay below it), as on nsh-js.
const ACTION_IDS: u32 = 1 << 30;

fn error(message: impl std::fmt::Display) -> HostError {
    HostError::type_error(message.to_string())
}

/// Whether shortcuts follow Apple's conventions (`mod` is Command).
fn apple(env: &Environment) -> bool {
    apple_keys(env.os, env.apple_keyboard)
}

impl Keymap {
    /// The action keymap, made with the platform's defaults first.
    fn actions(&mut self, env: &Environment) -> &mut ActionKeymap {
        self.actions
            .get_or_insert_with(|| ActionKeymap::defaults(env.os, env.apple_keyboard))
    }

    /// The table for the core: the keystrokes of root actions with a
    /// handler, then the bindings.
    fn table(&mut self, env: &Environment) -> nsh_core::keymap::Keymap {
        // Contexts come from the focus chain; until elements carry them,
        // only root bindings (no context) fire here (as on nsh-js).
        self.action_keys = if self.handlers.is_empty() {
            Vec::new()
        } else {
            let handlers = std::mem::take(&mut self.handlers);
            let actions = self.actions(env);
            let keys = actions
                .keystrokes()
                .into_iter()
                .filter(|key| {
                    actions
                        .resolve(key, &[])
                        .is_some_and(|action| handlers.iter().any(|h| h.name == action.name()))
                })
                .collect();
            self.handlers = handlers;
            keys
        };
        let mut table: Vec<KeyBinding> = self
            .action_keys
            .iter()
            .enumerate()
            .map(|(i, key)| KeyBinding::new(ACTION_IDS + i as u32, *key, When::Auto, false))
            .collect();
        table.extend(self.bindings.iter().map(|b| {
            let binding = KeyBinding::new(b.id, b.keystroke, b.options.when, b.options.repeat)
                .passing_through(b.options.pass_through)
                .focus_keys(b.options.for_focus)
                .over_focused(b.options.over_focused);
            match b.window {
                Some(window) => binding.in_window(window),
                None => binding,
            }
        }));
        nsh_core::keymap::Keymap::new(table)
    }
}

/// Sends the table to the core.
fn send(s: &mut Shared) {
    let env = s.env;
    let table = s.keymap.table(&env);
    s.ops.push(Op::SetProp {
        id: ROOT_ID,
        prop: Prop::Keymap(Arc::new(table)),
    });
}

/// The options (JSON; `""`: none): `when` (`"always"` or `"notEditing"`),
/// `repeat`, `passThrough`, `forFocus`, `overFocused` (a boolean or
/// `"pointer"`) and `scope` (`"app"` or `"window"`).
fn parse_options(json: &str) -> Result<Options, HostError> {
    if json.is_empty() {
        return Ok(Options::default());
    }
    let value: Value =
        serde_json::from_str(json).map_err(|e| error(format!("keymap.bind: {e}")))?;
    if value.is_null() {
        return Ok(Options::default());
    }
    if !value.is_object() {
        return Err(error("keymap.bind: options must be an object"));
    }
    let field = |name: &str| value.get(name).cloned().unwrap_or(Value::Null);
    let truthy = |name: &str| nsh_core::js::host::HostInput::truthy(&Json(field(name)));
    let text = |v: &Value| match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let over = field("overFocused");
    let over_focused = match &over {
        Value::String(s) if s == "pointer" => OverFocused::Pointer,
        Value::String(other) => {
            return Err(error(format!(
                "keymap.bind: overFocused must be a boolean or \"pointer\", not {other:?}"
            )));
        }
        _ if truthy("overFocused") => OverFocused::Always,
        _ => OverFocused::Never,
    };
    let scope = match field("scope") {
        Value::Null => None,
        scope => Some(match text(&scope).as_str() {
            "app" => Scope::App,
            "window" => Scope::Window,
            other => {
                return Err(error(format!(
                    "keymap.bind: scope must be \"app\" or \"window\", not {other:?}"
                )));
            }
        }),
    };
    let when = match field("when") {
        Value::Null => When::Auto,
        when => match text(&when).as_str() {
            "always" => When::Always,
            "notEditing" => When::NotEditing,
            other => {
                return Err(error(format!(
                    "keymap.bind: when must be \"always\" or \"notEditing\", not {other:?}"
                )));
            }
        },
    };
    Ok(Options {
        when,
        repeat: truthy("repeat"),
        pass_through: truthy("passThrough"),
        for_focus: truthy("forFocus"),
        over_focused,
        scope,
    })
}

/// `native:nsh-keymap`: what `runtime/keymap.ts` asks the host.
pub(crate) fn module(shared: &Rc<RefCell<Shared>>) -> HostModule {
    let module = HostModule::new("native:nsh-keymap");
    // `label(keystroke)`: as hints show it here (`⇧⌘L`, `Ctrl+Shift+L`).
    let s = shared.clone();
    let module = module.func("label", move |text: String| -> Result<String, HostError> {
        let env = s.borrow().env;
        let keystroke = Keystroke::parse_with(&text, apple(&env))
            .map_err(|e| error(format!("keymap.label: {e}")))?;
        Ok(keystroke
            .pressed(env.ctrl_for_command)
            .label(env.os, apple(&env)))
    });
    // `keystrokesFor(action)`: a JSON array of the keystrokes running the
    // action at the root, in the order they were bound.
    let s = shared.clone();
    let module = module.func("keystrokesFor", move |name: String| -> String {
        let mut s = s.borrow_mut();
        let env = s.env;
        let keys = s.keymap.actions(&env).keystrokes_for(&name, &[]);
        Value::Array(keys.iter().map(|k| json!(k.to_string())).collect()).to_string()
    });
    // Binds the keystrokes of `keys` (a JSON array) with `options` (JSON,
    // `""`: none) in window `window` (0: at the app root): the id of the
    // first (the others follow it). Every one is checked before any is made.
    let s = shared.clone();
    let module = module.func(
        "bind",
        move |keys: String, options: String, window: f64| -> Result<f64, HostError> {
            let options = parse_options(&options)?;
            // (Negative: in a `<Window>` that is the app's one surface.)
            let one_surface = window < 0.0;
            let window = (window > 0.0).then_some(window as NodeId);
            let window = match options.scope {
                Some(Scope::App) => None,
                Some(Scope::Window) if window.is_none() && !one_surface => {
                    return Err(error(
                        "keymap.bind: scope \"window\" needs a window: bind it in a component \
                         inside <Window>, or use scope \"app\"",
                    ));
                }
                _ => window,
            };
            let keys: Vec<String> =
                serde_json::from_str(&keys).map_err(|e| error(format!("keymap.bind: {e}")))?;
            let mut s = s.borrow_mut();
            let (os, apple) = (s.env.os, apple(&s.env));
            let parsed = keys
                .iter()
                .map(|text| {
                    let keystroke = Keystroke::parse_with(text, apple)
                        .map_err(|e| error(format!("keymap.bind: {e}")))?;
                    match keystroke.reserved(os) {
                        Some(why) => Err(error(format!(
                            "keymap.bind: {text:?} cannot be bound: {why}"
                        ))),
                        None => Ok(keystroke),
                    }
                })
                .collect::<Result<Vec<Keystroke>, HostError>>()?;
            let k = &mut s.keymap;
            let first = k.next + 1;
            k.next += parsed.len() as u32;
            k.bindings.extend(
                parsed
                    .into_iter()
                    .enumerate()
                    .map(|(i, keystroke)| Binding {
                        id: first + i as u32,
                        keystroke,
                        options,
                        window,
                    }),
            );
            send(&mut s);
            Ok(f64::from(first))
        },
    );
    // The bindings with ids `first..first + count` are those of `window`.
    let s = shared.clone();
    let module = module.func("scopeTo", move |first: f64, count: f64, window: f64| {
        let ids = first as u32..(first + count) as u32;
        let mut s = s.borrow_mut();
        let mut found = false;
        for b in &mut s.keymap.bindings {
            if ids.contains(&b.id) {
                b.window = Some(window as NodeId);
                found = true;
            }
        }
        if found {
            send(&mut s);
        }
    });
    // The window binding `id` fires in, as its root node (0: any).
    let s = shared.clone();
    let module = module.func("windowOf", move |id: f64| -> f64 {
        (s.borrow().keymap.bindings.iter())
            .find(|b| f64::from(b.id) == id)
            .and_then(|b| b.window)
            .map_or(0.0, f64::from)
    });
    // Removes the bindings with ids `first..first + count` (once: later
    // calls find none).
    let s = shared.clone();
    let module = module.func("unbind", move |first: f64, count: f64| {
        let ids = first as u32..(first + count) as u32;
        let mut s = s.borrow_mut();
        let before = s.keymap.bindings.len();
        s.keymap.bindings.retain(|b| !ids.contains(&b.id));
        if s.keymap.bindings.len() != before {
            send(&mut s);
        }
    });
    // `bind(keystroke, action | null, { context })`: `action` and
    // `context` as JSON (`null`: none).
    let s = shared.clone();
    let module = module.func(
        "bindAction",
        move |keys: String, action: String, context: String| -> Result<(), HostError> {
            let action = match serde_json::from_str::<Value>(&action) {
                Ok(Value::String(name)) => {
                    Some(Action::new(&name).map_err(|e| error(format!("keymap.bind: {e}")))?)
                }
                _ => None,
            };
            let context = match serde_json::from_str::<Value>(&context) {
                Ok(Value::String(context)) => Some(context),
                Ok(Value::Null) | Err(_) => None,
                Ok(other) => Some(other.to_string()),
            };
            let mut s = s.borrow_mut();
            let env = s.env;
            s.keymap
                .actions(&env)
                .bind(&keys, action, context.as_deref())
                .map_err(|e| error(format!("keymap.bind: {e}")))?;
            send(&mut s);
            Ok(())
        },
    );
    // `load(json)`: a keymap table over the defaults and the tables
    // loaded before.
    let s = shared.clone();
    let module = module.func("load", move |json: String| -> Result<(), HostError> {
        let mut s = s.borrow_mut();
        let env = s.env;
        s.keymap
            .actions(&env)
            .load_json(&json)
            .map_err(|e| error(format!("keymap.load: {e}")))?;
        send(&mut s);
        Ok(())
    });
    // `onAction(name, ..)`: the handler's id.
    let s = shared.clone();
    let module = module.func("onAction", move |name: String| -> Result<f64, HostError> {
        Action::new(&name).map_err(|e| error(format!("keymap.onAction: {e}")))?;
        let mut s = s.borrow_mut();
        s.keymap.next += 1;
        let id = s.keymap.next;
        s.keymap.handlers.push(ActionHandler { id, name });
        send(&mut s);
        Ok(f64::from(id))
    });
    let s = shared.clone();
    let module = module.func("offAction", move |id: f64| {
        let mut s = s.borrow_mut();
        let before = s.keymap.handlers.len();
        s.keymap.handlers.retain(|h| f64::from(h.id) != id);
        if s.keymap.handlers.len() != before {
            send(&mut s);
        }
    });
    // What binding `id` the platform reported runs, when it is an action's:
    // `{ action, args?, keystroke }` as JSON, `""` when none (a binding of
    // `bind`, or an action no longer bound).
    let s = shared.clone();
    module.func("action", move |id: f64| -> String {
        if id < f64::from(ACTION_IDS) {
            return String::new();
        }
        let mut s = s.borrow_mut();
        let env = s.env;
        let index = (id - f64::from(ACTION_IDS)) as usize;
        let Some(key) = s.keymap.action_keys.get(index).copied() else {
            return String::new();
        };
        let Some(action) = s.keymap.actions(&env).resolve(&key, &[]).cloned() else {
            return String::new();
        };
        let mut event = json!({ "action": action.name(), "keystroke": key.to_string() });
        if let Some(args) = action.args() {
            event["args"] = args.clone();
        }
        event.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options() {
        assert!(matches!(parse_options("").unwrap().when, When::Auto));
        let o =
            parse_options(r#"{"when":"always","repeat":true,"overFocused":"pointer"}"#).unwrap();
        assert!(matches!(o.when, When::Always));
        assert!(o.repeat);
        assert_eq!(o.over_focused, OverFocused::Pointer);
        assert!(parse_options(r#"{"when":"never"}"#).is_err());
        assert!(parse_options(r#"{"scope":"everywhere"}"#).is_err());
        assert!(parse_options("3").is_err());
    }
}
