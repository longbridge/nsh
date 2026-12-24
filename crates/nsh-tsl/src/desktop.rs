//! `nsh/desktop` on ts-lite, the host side (`native:nsh-desktop`): what the
//! runtime (`runtime/desktop.ts`) tells the core of the main window, the
//! menus and the tray, and what the platform reports of them. Arguments
//! cross as JSON and are decoded with the core's decoders
//! ([`nsh_core::element::from_json`], the menus as nsh-js's
//! `desktop.rs` reads them). The items' functions stay in TypeScript,
//! keyed by the ids the menus carry; the platform's choices come back as
//! the root's [`EventKind::Menu`], given to the runtime's listener.
//!
//! One window (`docs/nsh-integration.md`): on a desktop, `mount` opens the
//! implicit first window around the app (nsh-js's `begin_implicit` /
//! `finish_implicit`: a modal node in the root, `OpenWindow` with
//! `implicit`), the main window, whose commands go to its node; elsewhere
//! (and before it opens) the root surface is the main window. Its state
//! and title bar are the environment's.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use nsh_core::{
    Command, EventKind, EventPayload, ImageSource, NodeId, Op, PayloadValue, ROOT_ID,
    desktop::{
        CloseReason, DesktopCommand, MenuAction, MenuItem, MenuRole, OpenWindow, QuitMode,
        QuitRequestOptions, Shortcut, Tray, TrayTitlePlacement, TrayTitleRun, WindowAttributes,
        WindowEvent, WindowMode, WindowOptions, WindowPlacement, WindowRequest, WindowState,
    },
    element::{from_json, to_json},
    geometry::{Bounds, Edges, Points, point},
    js::host::{HostCx, HostInput, HostValue},
    keymap::When,
    platform::{Environment, Idiom, Os},
};
use serde_json::{Value, json};
use ts_lite::{HostError, HostModule, Root, TsFunc, Vm};

use crate::{Json, Shared};

/// The runtime's listener: `(what, node, JSON)`, `what` one of `"menu"`
/// (the root's menu event), `"window"` (a window's event), `"state"` and
/// `"titleBar"` (the main window's, from the environment), `"app"`
/// (`Application`'s events: the root's quit request and reopen) and
/// `"quit"` (the app quits).
type Listener = TsFunc<(String, f64, String), ()>;

/// `nsh/desktop`'s part of [`Shared`].
#[derive(Default)]
pub(crate) struct Desktop {
    listener: Option<Root<Listener>>,
    /// The root listens to [`EventKind::Menu`].
    listening: bool,
    /// The node of the implicit first window, from `mount`'s start.
    main: Option<NodeId>,
    /// While `mount` renders into it: what the app set and asked of it,
    /// sent with its `OpenWindow` (nsh-js's `pending`).
    pending: Option<(WindowAttributes, Vec<WindowRequest>)>,
    /// `Application.on("quit")` has listeners: the engine tells the
    /// runtime as the app quits ([`crate::App::quit`]).
    pub(crate) quit_listeners: bool,
    /// The promises the quit listeners returned have not settled.
    pub(crate) quit_pending: bool,
}

/// The most items a menu has, submenus counted together (nsh-js's
/// `MAX_ARRAY_ITEMS`).
const MAX_ITEMS: u32 = 1 << 16;
/// The deepest submenus nest.
const MAX_DEPTH: u32 = 64;

/// Whether the platform has windows: the desktops, but not a terminal app.
fn windows_supported(env: &Environment) -> bool {
    env.os.is_desktop() && env.idiom != Idiom::Terminal
}

fn command(id: NodeId, command: DesktopCommand) -> Op {
    Op::Command {
        id,
        command: Command::Desktop(Box::new(command)),
    }
}

/// `json` parsed, `null` when empty.
fn parse(what: &str, json: &str) -> Result<Value, HostError> {
    if json.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(json).map_err(|e| HostError::type_error(format!("{what}: {e}")))
}

/// `json` decoded by `T`'s conversion (the core's types).
fn decode<T: nsh_core::element::JsValue>(what: &str, json: &str) -> Result<T, HostError> {
    from_json(&parse(what, json)?).map_err(|e| HostError::type_error(format!("{what}: {}", e.0)))
}

/// `native:nsh-desktop`.
pub(crate) fn module(shared: &Rc<RefCell<Shared>>) -> HostModule {
    let module = HostModule::new("native:nsh-desktop");
    let s = shared.clone();
    let module = module.func("windowsSupported", move || {
        windows_supported(&s.borrow().env)
    });
    let s = shared.clone();
    let module = module.func("isDesktop", move || s.borrow().env.os.is_desktop());
    // The implicit first window around the app's root content, node `id`
    // (a modal in the root), where there are windows: `mount` begins it
    // before it renders (what the app sets and asks of the main window
    // meanwhile is kept) and opens it after. `false` elsewhere, where the
    // content stays in the root surface.
    let s = shared.clone();
    let module = module.func("beginMainWindow", move |id: f64| -> bool {
        let mut s = s.borrow_mut();
        if !windows_supported(&s.env) {
            return false;
        }
        s.desktop.main = Some(id as NodeId);
        s.desktop.pending = Some((WindowAttributes::default(), Vec::new()));
        true
    });
    let s = shared.clone();
    let module = module.func("openMainWindow", move |id: f64| {
        let mut s = s.borrow_mut();
        let Some((attributes, requests)) = s.desktop.pending.take() else {
            return;
        };
        let mut options = WindowOptions::default();
        options.id = "main".to_owned();
        options.attributes = attributes;
        let mut open = OpenWindow::default();
        open.implicit = true;
        open.options = options;
        let id = id as NodeId;
        s.ops
            .push(command(id, DesktopCommand::OpenWindow(Box::new(open))));
        for request in requests {
            s.ops.push(command(id, DesktopCommand::Request(request)));
        }
    });
    // The main window's node: the implicit window's, or the root's.
    let s = shared.clone();
    let module = module.func("mainWindowNode", move || {
        f64::from(s.borrow().desktop.main.unwrap_or(ROOT_ID))
    });
    let s = shared.clone();
    let module = module.func("windowStateJson", move || {
        state_value(s.borrow().env.window_state.as_ref()).to_string()
    });
    let s = shared.clone();
    let module = module.func("titleBarJson", move || {
        title_bar_value(&s.borrow().env.title_bar).to_string()
    });
    let s = shared.clone();
    let module = module.func(
        "setAttributes",
        move |id: f64, json: String| -> Result<(), HostError> {
            let attributes: WindowAttributes = decode("WindowRef.set", &json)?;
            let mut s = s.borrow_mut();
            let opening = s.desktop.main == Some(id as NodeId);
            if let (true, Some((pending, _))) = (opening, s.desktop.pending.as_mut()) {
                pending.merge(&attributes);
                return Ok(());
            }
            if !attributes.is_empty() {
                s.ops.push(command(
                    id as NodeId,
                    DesktopCommand::SetAttributes(Box::new(attributes)),
                ));
            }
            Ok(())
        },
    );
    let s = shared.clone();
    let module = module.func(
        "request",
        move |id: f64, name: String, json: String| -> Result<(), HostError> {
            let request = window_request(&name, &json)?;
            let mut s = s.borrow_mut();
            let opening = s.desktop.main == Some(id as NodeId);
            if let (true, Some((_, requests))) = (opening, s.desktop.pending.as_mut()) {
                requests.push(request);
                return Ok(());
            }
            s.ops
                .push(command(id as NodeId, DesktopCommand::Request(request)));
            Ok(())
        },
    );
    let s = shared.clone();
    let module = module.func("setMenu", move |json: String| -> Result<(), HostError> {
        let mut s = s.borrow_mut();
        if !s.env.os.is_desktop() {
            return Ok(());
        }
        let menu = if json.is_empty() {
            None
        } else {
            Some(menu(&parse("Menu.setApplicationMenu", &json)?, s.env.os)?)
        };
        listen(&mut s);
        s.ops.push(command(ROOT_ID, DesktopCommand::SetMenu(menu)));
        Ok(())
    });
    let s = shared.clone();
    let module = module.func(
        "popupMenu",
        move |json: String, at: String| -> Result<(), HostError> {
            let mut s = s.borrow_mut();
            let items = menu(&parse("Menu.popup", &json)?, s.env.os)?;
            let at = parse("Menu.popup", &at)?;
            let at = at.is_object().then(|| {
                let n = |key: &str| at.get(key).and_then(Value::as_f64).unwrap_or(0.0) as f32;
                point(Points(n("x")), Points(n("y")))
            });
            listen(&mut s);
            s.ops
                .push(command(ROOT_ID, DesktopCommand::PopupMenu { items, at }));
            Ok(())
        },
    );
    let s = shared.clone();
    let module = module.func("setTray", move |json: String| -> Result<(), HostError> {
        let mut s = s.borrow_mut();
        if !s.env.os.is_desktop() {
            return Ok(());
        }
        let tray = if json.is_empty() {
            None
        } else {
            Some(tray(&parse("Tray.set", &json)?, s.env.os)?)
        };
        listen(&mut s);
        s.ops.push(command(ROOT_ID, DesktopCommand::SetTray(tray)));
        Ok(())
    });
    let s = shared.clone();
    let module = module.func(
        "application",
        move |name: String, json: String| -> Result<(), HostError> {
            // The runtime's own: what `Application.on` listens to.
            let flag = || json == "true";
            match name.as_str() {
                "listenQuit" => {
                    s.borrow_mut().desktop.quit_listeners = flag();
                    return Ok(());
                }
                "quitPending" => {
                    s.borrow_mut().desktop.quit_pending = flag();
                    return Ok(());
                }
                // While the app listens, the platform's quit requests come
                // to it (the root's `WindowEvent::QuitRequest`).
                "listenQuitRequest" => {
                    let command_of = DesktopCommand::SetQuitOnRequest(!flag());
                    s.borrow_mut().ops.push(command(ROOT_ID, command_of));
                    return Ok(());
                }
                _ => {}
            }
            let command_of = match name.as_str() {
                "quit" => DesktopCommand::Quit,
                "restart" => DesktopCommand::Restart,
                "cancelQuitRequest" => DesktopCommand::CancelQuitRequest,
                "setQuitMode" => DesktopCommand::SetQuitMode(
                    QuitMode::from_json(&parse("Application.setQuitMode", &json)?).map_err(
                        |e| HostError::type_error(format!("Application.setQuitMode: {e}")),
                    )?,
                ),
                "setQuitRequestOptions" => {
                    DesktopCommand::SetQuitRequestOptions(decode::<QuitRequestOptions>(
                        "Application.setQuitRequestOptions",
                        &json,
                    )?)
                }
                _ => return Err(HostError::type_error(format!("Application.{name}"))),
            };
            s.borrow_mut().ops.push(command(ROOT_ID, command_of));
            Ok(())
        },
    );
    let s = shared.clone();
    module.func(
        "setDesktopListener",
        move |cx: &mut ts_lite::HostCx, f: Listener| {
            s.borrow_mut().desktop.listener = Some(Root::new(cx, &f));
        },
    )
}

/// Tells the core the root hears the menus' choices, once.
fn listen(s: &mut Shared) {
    if s.desktop.listening {
        return;
    }
    s.desktop.listening = true;
    s.ops.push(Op::Listen {
        id: ROOT_ID,
        event: EventKind::Menu,
        enabled: true,
    });
}

/// `WindowRef`'s request `name` with its argument `json`.
fn window_request(name: &str, json: &str) -> Result<WindowRequest, HostError> {
    let what = format!("WindowRef.{name}");
    Ok(match name {
        "show" => WindowRequest::Show,
        "hide" => WindowRequest::Hide,
        "focus" => WindowRequest::Focus,
        "close" => WindowRequest::Close,
        "minimize" => WindowRequest::Minimize,
        "restore" => WindowRequest::Restore,
        "setMode" => WindowRequest::SetMode(decode::<WindowMode>(&what, json)?),
        "setBounds" => WindowRequest::SetBounds(decode(&what, json)?),
        "setPlacement" => WindowRequest::SetPlacement(decode::<WindowPlacement>(&what, json)?),
        "center" => {
            let options = parse(&what, json)?;
            let display = match options.get("display") {
                None | Some(Value::Null) => None,
                Some(d) => Some(
                    from_json(d).map_err(|e| HostError::type_error(format!("{what}: {}", e.0)))?,
                ),
            };
            WindowRequest::Center { display }
        }
        "requestAttention" => {
            let options = parse(&what, json)?;
            let critical = options
                .get("critical")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            WindowRequest::RequestAttention { critical }
        }
        _ => return Err(HostError::type_error(format!("no {what}"))),
    })
}

/// A rectangle as the runtime reads it: `[x, y, width, height]`.
///
/// Flat: ts-lite's `JSON.parse` refuses `Bounds`, whose `size` it takes
/// for a getter (docs/nsh-integration.md).
fn rect(bounds: &Bounds<Points>) -> Value {
    json!([
        bounds.origin.x.0,
        bounds.origin.y.0,
        bounds.size.width.0,
        bounds.size.height.0
    ])
}

/// A window's state as the runtime reads it (`null` without one), its
/// rectangles flat ([`rect`]). No `display`: the displays are not there
/// yet.
fn state_value(state: Option<&WindowState>) -> Value {
    let Some(state) = state else {
        return Value::Null;
    };
    let mode = |m: &WindowMode| to_json(m).unwrap_or(Value::Null);
    json!({
        "mode": mode(&state.mode),
        "minimized": state.minimized,
        "visible": state.visible,
        "focused": state.focused,
        "bounds": rect(&state.bounds),
        "contentBounds": rect(&state.content_bounds),
        "placementMode": mode(&state.placement.mode),
        "placementBounds": rect(&state.placement.bounds),
        "scaleFactor": state.scale_factor,
    })
}

/// The root's menu event as the runtime reads it: `id`, `closed`,
/// `registered` and a tray click's `bounds` (flat, [`rect`]).
fn menu_value(payload: &EventPayload) -> Value {
    let mut out = serde_json::Map::new();
    if let EventPayload::Map(fields) = payload {
        for (key, value) in fields {
            let value = match value {
                PayloadValue::Number(n) => json!(n),
                PayloadValue::Bool(b) => json!(b),
                PayloadValue::Bounds(b) => rect(b),
                _ => continue,
            };
            out.insert((*key).to_owned(), value);
        }
    }
    Value::Object(out)
}

/// A `TitleBarArea`.
fn title_bar_value(area: &Edges<Points>) -> Value {
    json!({ "height": area.top.0, "left": area.left.0, "right": area.right.0 })
}

/// What the runtime's listener hears of event `kind` on node `id`, if it
/// is `nsh/desktop`'s: `(what, JSON)`, `what` as [`environment_changes`]'
/// for a window's state and title bar.
pub(crate) fn event(
    id: NodeId,
    kind: EventKind,
    payload: &EventPayload,
) -> Option<(&'static str, String)> {
    match (kind, payload) {
        (EventKind::Menu, _) if id == ROOT_ID => Some(("menu", menu_value(payload).to_string())),
        (EventKind::Window, EventPayload::Window(event)) => Some(match event.as_ref() {
            WindowEvent::State(state) => ("state", state_value(Some(state)).to_string()),
            WindowEvent::TitleBar(area) => ("titleBar", title_bar_value(area).to_string()),
            WindowEvent::ClosePress { reason } => (
                "window",
                json!({
                    "type": "closePress",
                    "reason": to_json::<CloseReason>(reason).unwrap_or(Value::Null),
                })
                .to_string(),
            ),
            WindowEvent::Closed { .. } => ("window", json!({ "type": "close" }).to_string()),
            // `Application`'s, the root's.
            WindowEvent::QuitRequest => ("app", json!({ "type": "quitRequest" }).to_string()),
            WindowEvent::Reopen => ("app", json!({ "type": "reopen" }).to_string()),
        }),
        _ => None,
    }
}

/// What changed of the main window between environments `old` and `new`:
/// `(what, JSON)` for the runtime's listener.
pub(crate) fn environment_changes(
    old: &Environment,
    new: &Environment,
) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if old.window_state != new.window_state {
        out.push(("state", state_value(new.window_state.as_ref()).to_string()));
    }
    if old.title_bar != new.title_bar {
        out.push(("titleBar", title_bar_value(&new.title_bar).to_string()));
    }
    out
}

/// Gives the runtime's listener `what` of node `id`.
pub(crate) fn call(
    vm: &mut Vm,
    shared: &Rc<RefCell<Shared>>,
    what: &str,
    id: NodeId,
    json: String,
) {
    let Some(listener) = shared.borrow_mut().desktop.listener.take() else {
        return;
    };
    let result = listener.call(vm, (what.to_owned(), f64::from(id), json));
    shared.borrow_mut().desktop.listener = Some(listener);
    if let Err(e) = result {
        log::error!(target: "js", "uncaught in `nsh/desktop`: {e}");
    }
    if let Err(e) = vm.run_microtasks() {
        log::error!(target: "js", "uncaught: {e}");
    }
}

// ----- menus -----

/// The menu `list` (the runtime's JSON: an item's `onSelect` is its id,
/// `select`), its inline sections expanded.
fn menu(list: &Value, os: Os) -> Result<Arc<[MenuItem]>, HostError> {
    let mut decoder = Decoder {
        mac: os == Os::MacOs,
        depth: 0,
        budget: MAX_ITEMS,
    };
    let items = decoder
        .items(list)
        .map_err(|e| HostError::type_error(format!("nsh/desktop: {e}")))?;
    Ok(MenuItem::with_inline_expanded(&items).into())
}

/// Reads menus (nsh-js's `desktop.rs` `Decoder`, over JSON).
struct Decoder {
    mac: bool,
    /// The submenus the item being read is in.
    depth: u32,
    /// The items left to read, submenus counted together.
    budget: u32,
}

impl Decoder {
    fn items(&mut self, list: &Value) -> Result<Vec<MenuItem>, String> {
        let Value::Array(list) = list else {
            return Err("a menu is an array of items".into());
        };
        if self.depth > MAX_DEPTH {
            return Err("submenus nested too deeply".into());
        }
        let len = u32::try_from(list.len()).unwrap_or(u32::MAX);
        if len > self.budget {
            return Err("a menu has too many items".into());
        }
        self.budget -= len;
        self.depth += 1;
        let out: Result<Vec<_>, _> = list.iter().map(|v| self.item(v)).collect();
        self.depth -= 1;
        Ok(out?.into_iter().flatten().collect())
    }

    /// One item; `None` for items that are nothing (`null`, `false`).
    fn item(&mut self, v: &Value) -> Result<Option<MenuItem>, String> {
        let Value::Object(o) = v else {
            return if Json(v.clone()).truthy() {
                Err("a menu item is an object".into())
            } else {
                Ok(None)
            };
        };
        let string = |key: &str| o.get(key).and_then(Value::as_str).map(str::to_owned);
        let flag = |key: &str| o.get(key).and_then(Value::as_bool);
        if string("type").as_deref() == Some("separator") {
            return Ok(Some(MenuItem::Separator));
        }
        let label = string("label");
        let enabled = !flag("disabled").unwrap_or(false);
        let icon = icon(o.get("icon"))?;
        let symbol = string("symbol");
        if let Some(submenu) = o.get("submenu").filter(|s| !s.is_null()) {
            let items = self.items(submenu);
            return Ok(Some(MenuItem::Submenu {
                label: label.ok_or("a submenu needs a label")?,
                enabled,
                items: items?,
                icon,
                symbol,
                inline: flag("inline").unwrap_or(false),
            }));
        }
        let role = match string("role") {
            Some(name) => Some(
                from_json::<MenuRole>(&Value::String(name.clone()))
                    .map_err(|_| format!("unknown menu role `{name}`"))?,
            ),
            None => None,
        };
        if label.is_none() && role.is_none() {
            return Err("a menu item needs a label or a role".into());
        }
        let shortcut = match string("shortcut") {
            Some(text) => Some(Shortcut::parse(&text, self.mac).map_err(|e| e.to_string())?),
            None => role.and_then(|r| r.shortcut(self.mac)),
        };
        let when = match string("when").as_deref() {
            None | Some("always") => When::Always,
            Some("auto") => When::Auto,
            Some("notEditing") => When::NotEditing,
            Some(other) => {
                return Err(format!(
                    "when must be \"always\", \"auto\" or \"notEditing\", not {other:?}"
                ));
            }
        };
        let id = o.get("select").and_then(Value::as_f64).unwrap_or(0.0) as u32;
        Ok(Some(MenuItem::Action(MenuAction {
            id,
            label: label.unwrap_or_default(),
            shortcut,
            enabled,
            checked: flag("checked"),
            role,
            when,
            icon,
            symbol,
            destructive: flag("destructive").unwrap_or(false),
            subtitle: None,
        })))
    }
}

/// An item's or the tray's `icon`, as `<Image>`'s `src` takes it; `None`
/// without one.
fn icon(v: Option<&Value>) -> Result<Option<ImageSource>, String> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(v) => <ImageSource as HostValue>::decode(&Json(v.clone()), &mut HostCx::default())
            .map(Some)
            .ok_or_else(|| "an `icon` is a URL or an imported image".into()),
    }
}

/// The tray `options` (the runtime's JSON: its menu's functions and its
/// click are ids, `click`).
fn tray(options: &Value, os: Os) -> Result<Tray, HostError> {
    let error = |e: String| HostError::type_error(format!("nsh/desktop: {e}"));
    let Value::Object(o) = options else {
        return Err(error("Tray.set takes an object or null".into()));
    };
    let mut tray = Tray::default();
    tray.icon = icon(o.get("icon"))
        .map_err(|_| error("the tray's `icon` is a URL or an imported image".into()))?;
    tray.tooltip = o
        .get("tooltip")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    tray.title = match o.get("title") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(runs)) => runs
            .iter()
            .map(|run| {
                let text = run.get("text").and_then(Value::as_str).ok_or_else(|| {
                    error("the tray's `title` is an array of `{ text, color? }`".into())
                })?;
                let mut out = TrayTitleRun::new(text);
                if let Some(color) = run.get("color").and_then(Value::as_str) {
                    out.color = Some(color.parse().map_err(|_| {
                        error(format!(
                            "the tray's title color `{color}` is not a CSS color"
                        ))
                    })?);
                }
                Ok(out)
            })
            .collect::<Result<_, HostError>>()?,
        Some(_) => {
            return Err(error(
                "the tray's `title` is an array of `{ text, color? }`".into(),
            ));
        }
    };
    tray.title_placement = match o.get("titlePlacement").and_then(Value::as_str) {
        None | Some("right") => TrayTitlePlacement::Right,
        Some("left") => TrayTitlePlacement::Left,
        Some(_) => {
            return Err(error(
                "the tray's `titlePlacement` is \"right\" or \"left\"".into(),
            ));
        }
    };
    tray.menu = match o.get("menu") {
        None | Some(Value::Null) => Arc::from([]),
        Some(list) => menu(list, os)?,
    };
    tray.click = o.get("click").and_then(Value::as_f64).unwrap_or(0.0) as u32;
    Ok(tray)
}
