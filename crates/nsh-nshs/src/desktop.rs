//! `nsh/desktop` on nshs, the host side (`native:nsh-desktop`): what the
//! runtime tells the core of the app's windows (`runtime/windows.ts`), its
//! menus, tray and global shortcuts (`runtime/desktop.ts`) and the menus of
//! elements (`runtime/menus.ts`), and what the platform reports of them.
//! The values are read in place with the core's conversions
//! ([`crate::bridge`]), the menus as nsh-js's `desktop.rs` reads them. The
//! functions stay in TypeScript, keyed by the ids given here; the
//! platform's choices come back as the root's [`EventKind::Menu`].

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Weak, mpsc},
};

use nsh_core::{
    Command, EventKind, EventPayload, HeaderItem, HeaderItemContent, HeaderSystemItem, ImageSource,
    NodeId, Op, PayloadValue, Prop, ROOT_ID, ScreenProp,
    desktop::{
        DesktopCommand, Display, MenuAction, MenuBarMode, MenuItem, MenuRole, OpenWindow, Shortcut,
        Tray, TrayTitlePlacement, TrayTitleRun, WindowAttributes, WindowEvent, WindowFrame,
        WindowMode, WindowOptions, WindowPlacement, WindowRequest,
    },
    element::{
        JsError, JsIn, JsKind, JsOwned, JsRaw, JsValue, Thrown, codes, header::MenuLifetime,
    },
    geometry::{Edges, Points, point},
    js::host::{HostCx as DecodeCx, HostValue as _},
    keymap::When,
    platform::{ColorScheme, Environment, Idiom, Os},
};
use nshs::{AnyValue, GcRef as _, HostCx, HostError, HostModule, Root, TsFunc, TsValue as _};

use crate::{
    App, Shared,
    bridge::ValueHost,
    value::{Js, MAX_ITEMS, too_many},
};

/// The runtime's listener of the windows: `(what, node, value)`, `what` one
/// of `"state"`, `"titleBar"`, `"closePress"` and `"closed"` (a window's
/// events) and `"displays"`.
type WindowListener = TsFunc<(String, f64, AnyValue), ()>;
/// The runtime's listener of the root's menu events.
type MenuListener = TsFunc<(AnyValue,), ()>;
/// Told of a screen whose header menu the platform let go.
type ReleaseListener = TsFunc<(f64,), ()>;

/// `nsh/desktop`'s part of [`Shared`].
#[derive(Default)]
pub(crate) struct Desktop {
    windows: Option<Root<WindowListener>>,
    menus: Option<Root<MenuListener>>,
    releases: Option<Root<ReleaseListener>>,
    /// The root listens to [`EventKind::Menu`].
    listening: bool,
    /// The options `checkWindow` read last, for `openWindow`.
    checked: Option<WindowOptions>,
    /// The implicit first window while `mount` renders into it: what the
    /// app set and asked of it, sent with its `OpenWindow`.
    pending: Option<(NodeId, WindowAttributes, Vec<WindowRequest>)>,
    /// The last id given to an item, a tray's click or a global shortcut.
    last_id: u32,
    pub(crate) displays: Vec<Display>,
    /// The root surface is inside a page of the embedding app's
    /// ([`crate::Options::inline_root`]).
    pub(crate) inline_root: bool,
    lifetimes: Lifetimes,
}

/// The header menus the platform may still present, by screen.
#[derive(Default)]
struct Lifetimes {
    live: HashMap<NodeId, Vec<(u32, Weak<MenuLifetime>)>>,
    /// Told as the platform lets go of one (on any thread).
    released: Option<(Release, mpsc::Receiver<NodeId>)>,
}

/// Tells that a screen's menus went.
type Release = Arc<dyn Fn(NodeId) + Send + Sync>;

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

/// `v` read by `f` with a host for it: a `TypeError` with its message, or
/// what a getter threw.
fn reading<T>(
    shared: &Rc<RefCell<Shared>>,
    cx: &mut HostCx<'_>,
    v: AnyValue,
    f: impl for<'a> FnOnce(JsIn<'a>) -> Result<T, String>,
) -> Result<T, HostError> {
    let bridge = shared.borrow().bridge.clone();
    bridge.host(cx, |host| {
        f(JsIn::new(host, JsRaw([v.raw(), 0]))).map_err(|e| host.failed(&Thrown::Type(e)))
    })
}

/// `v` decoded by `T`'s conversion (the core's types).
fn decode<T: JsValue>(
    shared: &Rc<RefCell<Shared>>,
    cx: &mut HostCx<'_>,
    what: &str,
    v: AnyValue,
) -> Result<T, HostError> {
    reading(shared, cx, v, |v| {
        T::from_js(v).map_err(|e| format!("{what}: {}", e.0))
    })
}

/// `native:nsh-desktop`.
pub(crate) fn module(shared: &Rc<RefCell<Shared>>) -> HostModule {
    let module = HostModule::new("native:nsh-desktop");
    let module = window_natives(module, shared);
    menu_natives(module, shared)
}

fn window_natives(module: HostModule, shared: &Rc<RefCell<Shared>>) -> HostModule {
    let s = shared.clone();
    let module = module.func("windowsSupported", move || {
        windows_supported(&s.borrow().env)
    });
    let s = shared.clone();
    let module = module.func("isDesktop", move || s.borrow().env.os.is_desktop());
    let s = shared.clone();
    let module = module.func("desktopOs", move || s.borrow().env.os.name().to_owned());
    let s = shared.clone();
    // Whether the platform props `name` (`ios`, `desktop`, …) are this
    // platform's.
    let module = module.func("platformApplies", move |name: String| {
        let env = s.borrow().env;
        if name == "desktop" {
            env.desktop()
        } else {
            name == env.os.name()
        }
    });
    let s = shared.clone();
    let module = module.func("inlineRoot", move || s.borrow().desktop.inline_root);
    let s = shared.clone();
    let module = module.func("displayList", move |cx: &mut HostCx| {
        let (bridge, displays) = {
            let s = s.borrow();
            (s.bridge.clone(), s.desktop.displays.clone())
        };
        bridge.host(cx, |host| to_value(host, &displays))
    });
    let s = shared.clone();
    // The options `options` of a window `what` opens (`open` are open
    // already), checked: its id. `openWindow` opens it.
    let module = module.func(
        "checkWindow",
        move |cx: &mut HostCx,
              what: String,
              options: AnyValue,
              open: f64|
              -> Result<String, HostError> {
            let refused = |cx: &mut HostCx<'_>, error: JsError| {
                use nsh_core::element::IntoThrown as _;
                let bridge = s.borrow().bridge.clone();
                bridge.host(cx, |host| host.failed(&error.into_thrown()))
            };
            if !windows_supported(&s.borrow().env) {
                let error = JsError::Error(format!(
                    "{what}: windows of the app's own open on the desktops (`isAvailable`)"
                ))
                .with_code(codes::UNAVAILABLE);
                return Err(refused(cx, error));
            }
            let options: WindowOptions = decode(&s, cx, &what, options)?;
            let checked =
                s.borrow()
                    .access
                    .check_window(options.kind, &options.attributes, open as usize);
            if let Err(message) = checked {
                let error = JsError::access_denied(
                    format!("{what}: {message}"),
                    "windows",
                    options.id.clone(),
                );
                return Err(refused(cx, error));
            }
            let id = options.id.clone();
            s.borrow_mut().desktop.checked = Some(options);
            Ok(id)
        },
    );
    let s = shared.clone();
    // Opens the window checked last around node `id`: its parent's id
    // (`""`: none), and its color scheme ([`scheme_name`]).
    let module = module.func("openWindow", move |id: f64| -> Vec<String> {
        let mut s = s.borrow_mut();
        let Some(options) = s.desktop.checked.take() else {
            return vec![String::new(), String::new()];
        };
        let scheme = scheme_name(&options.attributes);
        let parent = options.parent.as_deref().unwrap_or_default().to_owned();
        let mut open = OpenWindow::default();
        open.options = options;
        s.ops.push(command(
            id as NodeId,
            DesktopCommand::OpenWindow(Box::new(open)),
        ));
        vec![parent, scheme]
    });
    let s = shared.clone();
    let module = module.func("beginMainWindow", move |id: f64| {
        s.borrow_mut().desktop.pending =
            Some((id as NodeId, WindowAttributes::default(), Vec::new()));
    });
    let s = shared.clone();
    let module = module.func("dropMainWindow", move || {
        s.borrow_mut().desktop.pending = None;
    });
    let s = shared.clone();
    // Opens the implicit first window around node `id`, with what the app
    // set and asked while it rendered.
    let module = module.func("openMainWindow", move |id: f64| {
        let mut s = s.borrow_mut();
        let Some((_, attributes, requests)) = s.desktop.pending.take() else {
            return;
        };
        let mut options = WindowOptions::default();
        options.id = "main".to_owned();
        options.attributes = attributes;
        // It is not a window of the app's own for `capabilities.windows`.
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
    let s = shared.clone();
    // Sets `value`'s attributes on window `id`: the color scheme they give it
    // ([`scheme_name`]).
    let module = module.func(
        "setWindowAttributes",
        move |cx: &mut HostCx,
              id: f64,
              value: AnyValue,
              what: String|
              -> Result<String, HostError> {
            let attributes: WindowAttributes = decode(&s, cx, &what, value)?;
            if attributes.is_empty() {
                return Ok(String::new());
            }
            let scheme = scheme_name(&attributes);
            let id = id as NodeId;
            let mut s = s.borrow_mut();
            match &mut s.desktop.pending {
                Some((pending, opens_with, _)) if *pending == id => opens_with.merge(&attributes),
                _ => s.ops.push(command(
                    id,
                    DesktopCommand::SetAttributes(Box::new(attributes)),
                )),
            }
            Ok(scheme)
        },
    );
    let s = shared.clone();
    // `WindowRef`'s request `name` with `argument`, of window `id` while it
    // is open.
    let module = module.func(
        "windowRequest",
        move |cx: &mut HostCx,
              id: f64,
              name: String,
              argument: AnyValue,
              open: bool|
              -> Result<(), HostError> {
            let request = window_request(&s, cx, &name, argument)?;
            if !open {
                return Ok(());
            }
            let id = id as NodeId;
            let mut s = s.borrow_mut();
            match &mut s.desktop.pending {
                Some((pending, _, requests)) if *pending == id => requests.push(request),
                _ => s.ops.push(command(id, DesktopCommand::Request(request))),
            }
            Ok(())
        },
    );
    let s = shared.clone();
    module.func(
        "setWindowListener",
        move |cx: &mut HostCx, f: WindowListener| {
            s.borrow_mut().desktop.windows = Some(Root::new(cx, &f));
        },
    )
}

/// The color scheme `attributes` give a window, for the runtime: `"light"`,
/// `"dark"`, `"app"` (the app's) or `""` (they do not say).
fn scheme_name(attributes: &WindowAttributes) -> String {
    match attributes.color_scheme {
        None => "",
        Some(None) => "app",
        Some(Some(ColorScheme::Light)) => "light",
        Some(Some(ColorScheme::Dark)) => "dark",
    }
    .to_owned()
}

/// `WindowRef`'s request `name` with its argument `v`.
fn window_request(
    s: &Rc<RefCell<Shared>>,
    cx: &mut HostCx<'_>,
    name: &str,
    v: AnyValue,
) -> Result<WindowRequest, HostError> {
    let what = format!("WindowRef.{name}");
    Ok(match name {
        "show" => WindowRequest::Show,
        "hide" => WindowRequest::Hide,
        "focus" => WindowRequest::Focus,
        "minimize" => WindowRequest::Minimize,
        "restore" => WindowRequest::Restore,
        "setMode" => WindowRequest::SetMode(decode::<WindowMode>(s, cx, &what, v)?),
        "setBounds" => WindowRequest::SetBounds(reading(s, cx, v, |v| {
            window_frame(v).map_err(|e| format!("{what}: {e}"))
        })?),
        "setPlacement" => WindowRequest::SetPlacement(decode::<WindowPlacement>(s, cx, &what, v)?),
        "center" => {
            let display = reading(s, cx, v, |v| {
                let display = v.field("display").map_err(|e| e.0)?;
                if display.get().is_nullish() {
                    return Ok(None);
                }
                JsValue::from_js(display.get())
                    .map(Some)
                    .map_err(|e| format!("{what}: {}", e.0))
            })?;
            WindowRequest::Center { display }
        }
        "requestAttention" => {
            let critical = reading(s, cx, v, |v| Ok(flag(v, "critical")?.unwrap_or(false)))?;
            WindowRequest::RequestAttention { critical }
        }
        _ => return Err(HostError::type_error(format!("no {what}"))),
    })
}

/// `setBounds`' `{ origin?, size?, animated? }`.
fn window_frame(v: JsIn<'_>) -> Result<WindowFrame, String> {
    if v.kind() != JsKind::Object {
        return Err("takes { origin?, size?, animated? }".into());
    }
    let number = |object: &str, key: &str| -> Result<Option<Points>, String> {
        let object = v.field(object).map_err(|e| e.0)?;
        if object.get().kind() != JsKind::Object {
            return Ok(None);
        }
        let n = object.get().field(key).map_err(|e| e.0)?.get().as_number();
        Ok(n.filter(|n| n.is_finite()).map(|n| Points(n as f32)))
    };
    Ok(WindowFrame {
        x: number("origin", "x")?,
        y: number("origin", "y")?,
        width: number("size", "width")?.filter(|w| w.0 > 0.0),
        height: number("size", "height")?.filter(|h| h.0 > 0.0),
        animated: flag(v, "animated")?,
    })
}

/// `value` as the app's (`undefined` when its conversion fails).
fn to_value<T: JsValue>(host: &ValueHost, value: &T) -> AnyValue {
    value.to_js(host).map_or(AnyValue::UNDEFINED, |v| {
        AnyValue::from_raw(v.into_raw().0[0])
    })
}

/// A `TitleBarArea`.
fn title_bar_value(host: &ValueHost, area: &Edges<Points>) -> AnyValue {
    host.with_cx(|cx| {
        let fields = [
            ("height", area.top),
            ("left", area.left),
            ("right", area.right),
        ]
        .map(|(name, v)| (name, AnyValue::number(cx, v.0.into())));
        AnyValue::object(cx, &fields)
    })
}

/// The root's menu event as an object (`id`, `closed`, `registered` and a
/// tray click's `bounds`).
fn menu_value(host: &ValueHost, payload: &EventPayload) -> AnyValue {
    let EventPayload::Map(fields) = payload else {
        return host.with_cx(|cx| AnyValue::object(cx, &[]));
    };
    let fields: Vec<(&str, AnyValue)> = fields
        .iter()
        .filter_map(|(key, value)| {
            let value = match value {
                PayloadValue::Number(n) => host.with_cx(|cx| AnyValue::number(cx, *n)),
                PayloadValue::Bool(b) => host.with_cx(|cx| AnyValue::bool(cx, *b)),
                PayloadValue::Bounds(b) => to_value(host, b),
                _ => return None,
            };
            Some((*key, value))
        })
        .collect();
    host.with_cx(|cx| AnyValue::object(cx, &fields))
}

impl App {
    /// Gives `nsh/desktop` event `kind` of node `id`; `false` when it is
    /// not one of its events.
    pub(crate) fn desktop_event(
        &mut self,
        id: NodeId,
        kind: EventKind,
        payload: &EventPayload,
    ) -> bool {
        match (kind, payload) {
            (EventKind::Menu, _) if id == ROOT_ID => {
                let listener = self.shared.borrow().desktop.menus.as_ref().map(Root::get);
                if let Some(listener) = listener {
                    self.call_with(|host| {
                        let event = menu_value(host, payload);
                        move |cx: &mut HostCx<'_>| listener.call(cx, (event,))
                    });
                }
            }
            (EventKind::Window, EventPayload::Window(event)) => {
                self.window_event(id, event);
            }
            _ => return false,
        }
        true
    }

    fn window_event(&mut self, id: NodeId, event: &WindowEvent) {
        let what = match event {
            WindowEvent::State(_) => "state",
            WindowEvent::TitleBar(_) => "titleBar",
            WindowEvent::ClosePress { .. } => "closePress",
            WindowEvent::Closed { .. } => "closed",
            // The root's: `Application`'s listeners hear them from the core.
            WindowEvent::QuitRequest | WindowEvent::Reopen => return,
        };
        self.tell_windows(what, id, |host| match event {
            WindowEvent::State(state) => to_value(host, &**state),
            WindowEvent::TitleBar(area) => title_bar_value(host, area),
            WindowEvent::ClosePress { reason } => to_value(host, reason),
            WindowEvent::Closed { cause } => to_value(host, cause),
            _ => AnyValue::UNDEFINED,
        });
    }

    fn tell_windows(
        &mut self,
        what: &'static str,
        id: NodeId,
        value: impl FnOnce(&ValueHost) -> AnyValue,
    ) {
        let listener = self.shared.borrow().desktop.windows.as_ref().map(Root::get);
        let Some(listener) = listener else {
            return;
        };
        self.call_with(|host| {
            let value = value(host);
            move |cx: &mut HostCx<'_>| listener.call(cx, (what.to_owned(), f64::from(id), value))
        });
    }

    /// The displays the platform reports (`displays()`).
    pub fn set_displays(&mut self, displays: &[Display]) {
        {
            let mut s = self.shared.borrow_mut();
            if s.desktop.displays == displays {
                return;
            }
            s.desktop.displays = displays.to_vec();
        }
        let displays = displays.to_vec();
        self.tell_windows("displays", ROOT_ID, |host| to_value(host, &displays));
    }

    /// The header menus the platform let go of: their functions go.
    pub(crate) fn release_menus(&mut self) {
        let screens: Vec<NodeId> = match &self.shared.borrow().desktop.lifetimes.released {
            Some((_, released)) => released.try_iter().collect(),
            None => return,
        };
        for screen in screens {
            let listener = self
                .shared
                .borrow()
                .desktop
                .releases
                .as_ref()
                .map(Root::get);
            if let Some(listener) = listener {
                self.call_with(|_| {
                    move |cx: &mut HostCx<'_>| listener.call(cx, (f64::from(screen),))
                });
            }
        }
    }
}

// ----- menus -----

fn menu_natives(module: HostModule, shared: &Rc<RefCell<Shared>>) -> HostModule {
    let s = shared.clone();
    // Sets the application menu (`which` is `"app"`) or the Dock's
    // (`"dock"`; `null`: none): its functions, as `[id, function, …]`.
    let module = module.func(
        "setMenu",
        move |cx: &mut HostCx, which: String, items: AnyValue| -> Result<AnyValue, HostError> {
            let (menu, functions) = if nullish(items) {
                (None, Vec::new())
            } else {
                let (menu, functions) = read_menu(&s, cx, items)?;
                (Some(menu), functions)
            };
            let mut s = s.borrow_mut();
            if menu.is_some() {
                listen(&mut s);
            }
            s.ops.push(command(
                ROOT_ID,
                if which == "dock" {
                    DesktopCommand::SetDockMenu(menu)
                } else {
                    DesktopCommand::SetMenu(menu)
                },
            ));
            Ok(functions_value(cx, &functions))
        },
    );
    let s = shared.clone();
    let module = module.func(
        "popupMenu",
        move |cx: &mut HostCx,
              target: f64,
              items: AnyValue,
              at: AnyValue|
              -> Result<AnyValue, HostError> {
            let (items, functions) = read_menu(&s, cx, items)?;
            let at = reading(&s, cx, at, |at| {
                if at.kind() != JsKind::Object {
                    return Ok(None);
                }
                let number = |key| -> Result<Points, String> {
                    let n = at.field(key).map_err(|e| e.0)?.get().as_number();
                    Ok(Points(n.unwrap_or(f64::NAN) as f32))
                };
                Ok(Some(point(number("x")?, number("y")?)))
            })?;
            let mut s = s.borrow_mut();
            listen(&mut s);
            s.ops.push(command(
                target as NodeId,
                DesktopCommand::PopupMenu { items, at },
            ));
            Ok(functions_value(cx, &functions))
        },
    );
    let s = shared.clone();
    let module = module.func(
        "performRole",
        move |cx: &mut HostCx, role: AnyValue| -> Result<(), HostError> {
            let role = reading(&s, cx, role, |v| {
                v.as_string()
                    .as_deref()
                    .and_then(MenuRole::from_name)
                    .ok_or_else(|| {
                        "Menu.perform: expected a menu role (\"copy\", \"paste\", …)".into()
                    })
            })?;
            let mut s = s.borrow_mut();
            if s.env.os.is_desktop() {
                s.ops
                    .push(command(ROOT_ID, DesktopCommand::PerformMenuRole(role)));
            }
            Ok(())
        },
    );
    let s = shared.clone();
    let module = module.func(
        "setMenuBarMode",
        move |cx: &mut HostCx, mode: AnyValue| -> Result<(), HostError> {
            let mode = reading(&s, cx, mode, |v| {
                MenuBarMode::from_js(v).map_err(|_| {
                    "Menu.setMenuBar: the mode is \"shown\" or \"autoHide\"".to_owned()
                })
            })?;
            s.borrow_mut()
                .ops
                .push(command(ROOT_ID, DesktopCommand::SetMenuBar(mode)));
            Ok(())
        },
    );
    let s = shared.clone();
    // Sets the tray (nullish: none): its click's id (0: none), then its
    // functions, as `setMenu`'s.
    let module = module.func(
        "setTray",
        move |cx: &mut HostCx, options: AnyValue| -> Result<AnyValue, HostError> {
            let (tray, click, functions) = if nullish(options) {
                (None, 0, Vec::new())
            } else {
                let (tray, functions) = read_with(&s, cx, options, |menus, v| menus.tray(v))?;
                let click = tray.click;
                (Some(tray), click, functions)
            };
            let mut s = s.borrow_mut();
            if tray.is_some() {
                listen(&mut s);
            }
            s.ops.push(command(ROOT_ID, DesktopCommand::SetTray(tray)));
            let click = AnyValue::number(cx, f64::from(click));
            let functions = functions_value(cx, &functions);
            Ok(AnyValue::array(cx, &[click, functions]))
        },
    );
    let module = shortcut_natives(module, shared);
    let s = shared.clone();
    let module = module.func(
        "setMenuListener",
        move |cx: &mut HostCx, f: MenuListener| {
            s.borrow_mut().desktop.menus = Some(Root::new(cx, &f));
        },
    );
    let s = shared.clone();
    // Sets `name` of element `id` (`contextMenu`, `headerLeftItems` or
    // `headerRightItems`): the functions, a list per menu, each its
    // lifetime (0: the prop's) then `id, function, …`.
    let module = module.func(
        "setNodeMenu",
        move |cx: &mut HostCx,
              id: f64,
              name: String,
              value: AnyValue|
              -> Result<AnyValue, HostError> {
            let id = id as NodeId;
            let (prop, menus) = if name == "contextMenu" {
                if nullish(value) {
                    (Prop::ContextMenu(None), Vec::new())
                } else {
                    let (items, functions) = read_with(&s, cx, value, |menus, v| {
                        menus.items(v).map_err(|e| format!("nsh: contextMenu: {e}"))
                    })?;
                    (Prop::ContextMenu(Some(items)), vec![(0, functions)])
                }
            } else {
                let (items, menus) = header_items(&s, cx, id, &name, value)?;
                let prop = if name == "headerLeftItems" {
                    ScreenProp::HeaderLeftItems(items)
                } else {
                    ScreenProp::HeaderRightItems(items)
                };
                (Prop::Screen(prop), menus)
            };
            let mut s = s.borrow_mut();
            listen(&mut s);
            s.ops.push(Op::SetProp { id, prop });
            let lists: Vec<AnyValue> = menus
                .iter()
                .map(|(lifetime, functions)| {
                    let mut list = vec![AnyValue::number(cx, f64::from(*lifetime))];
                    for (id, f) in functions {
                        list.push(AnyValue::number(cx, f64::from(*id)));
                        list.push(*f);
                    }
                    AnyValue::array(cx, &list)
                })
                .collect();
            Ok(AnyValue::array(cx, &lists))
        },
    );
    let s = shared.clone();
    // The lifetimes of screen `id`'s header menus the platform still has.
    let module = module.func("liveMenus", move |id: f64| -> Vec<f64> {
        let mut s = s.borrow_mut();
        let live = &mut s.desktop.lifetimes.live;
        let Some(menus) = live.get_mut(&(id as NodeId)) else {
            return Vec::new();
        };
        menus.retain(|(_, token)| token.strong_count() != 0);
        menus.iter().map(|(id, _)| f64::from(*id)).collect()
    });
    let s = shared.clone();
    module.func(
        "setMenuReleaseListener",
        move |cx: &mut HostCx, f: ReleaseListener| {
            s.borrow_mut().desktop.releases = Some(Root::new(cx, &f));
        },
    )
}

fn shortcut_natives(module: HostModule, shared: &Rc<RefCell<Shared>>) -> HostModule {
    let s = shared.clone();
    // The keystroke `v` of `GlobalShortcut`'s `name`, as the same one is
    // always written.
    let module = module.func(
        "shortcutKey",
        move |cx: &mut HostCx, name: String, v: AnyValue| -> Result<String, HostError> {
            let mac = s.borrow().env.os == Os::MacOs;
            reading(&s, cx, v, |v| {
                let text = v.as_string().ok_or_else(|| {
                    format!(
                        "nsh/desktop: GlobalShortcut.{name} takes a keystroke such as \"mod+shift+k\""
                    )
                })?;
                Shortcut::parse(&text, mac)
                    .map(|s| format!("{s:?}"))
                    .map_err(|e| format!("nsh/desktop: GlobalShortcut.{name}: {e}"))
            })
        },
    );
    let s = shared.clone();
    // Asks for `shortcut` (checked): its id, which the platform reports
    // whether it took, then each press.
    let module = module.func(
        "registerShortcut",
        move |shortcut: String| -> Result<f64, HostError> {
            let mut s = s.borrow_mut();
            let shortcut = Shortcut::parse(&shortcut, s.env.os == Os::MacOs)
                .map_err(|e| HostError::type_error(e.to_string()))?;
            let id = next_id(&mut s);
            listen(&mut s);
            s.ops.push(command(
                ROOT_ID,
                DesktopCommand::RegisterGlobalShortcut { id, shortcut },
            ));
            Ok(f64::from(id))
        },
    );
    let s = shared.clone();
    module.func("unregisterShortcut", move |id: f64| {
        s.borrow_mut().ops.push(command(
            ROOT_ID,
            DesktopCommand::UnregisterGlobalShortcut(id as u32),
        ));
    })
}

fn nullish(v: AnyValue) -> bool {
    v.is(&AnyValue::UNDEFINED) || v.is(&AnyValue::NULL)
}

fn next_id(s: &mut Shared) -> u32 {
    s.desktop.last_id += 1;
    s.desktop.last_id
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

/// Menu items' functions, by id.
type Functions = Vec<(u32, AnyValue)>;

/// The functions of several menus, by their owners' ids.
type MenuFunctions = Vec<(u32, Functions)>;

fn functions_value(cx: &mut HostCx<'_>, functions: &Functions) -> AnyValue {
    let mut list = Vec::with_capacity(functions.len() * 2);
    for (id, f) in functions {
        list.push(AnyValue::number(cx, f64::from(*id)));
        list.push(*f);
    }
    AnyValue::array(cx, &list)
}

/// `v` read by `f`, and the functions of the menus in it.
fn read_with<T>(
    shared: &Rc<RefCell<Shared>>,
    cx: &mut HostCx<'_>,
    v: AnyValue,
    f: impl FnOnce(&mut Decoder<'_>, JsIn<'_>) -> Result<T, String>,
) -> Result<(T, Functions), HostError> {
    reading(shared, cx, v, |v| {
        let mut decoder = Decoder {
            shared,
            mac: shared.borrow().env.os == Os::MacOs,
            functions: Vec::new(),
            depth: 0,
            budget: MAX_ITEMS,
        };
        let out = f(&mut decoder, v)?;
        Ok((out, decoder.functions))
    })
}

/// The menu `items`, its inline sections expanded, and its functions.
fn read_menu(
    shared: &Rc<RefCell<Shared>>,
    cx: &mut HostCx<'_>,
    items: AnyValue,
) -> Result<(Arc<[MenuItem]>, Functions), HostError> {
    read_with(shared, cx, items, |menus, v| {
        let items = menus.items(v).map_err(|e| format!("nsh/desktop: {e}"))?;
        Ok(MenuItem::with_inline_expanded(&items).into())
    })
}

/// Property `key`, if it is a string.
fn string(v: JsIn<'_>, key: &str) -> Result<Option<String>, String> {
    let v = v.field(key).map_err(|e| e.0)?;
    let v = v.get();
    Ok(match v.kind() {
        JsKind::Undefined | JsKind::Null => None,
        JsKind::String => v.as_string(),
        _ => Some(v.describe()),
    })
}

/// Property `key` as a boolean, if it is set.
fn flag(v: JsIn<'_>, key: &str) -> Result<Option<bool>, String> {
    if v.kind() != JsKind::Object {
        return Ok(None);
    }
    let v = v.field(key).map_err(|e| e.0)?;
    Ok((!v.get().is_nullish()).then(|| truthy(v.get())))
}

fn truthy(v: JsIn<'_>) -> bool {
    match v.kind() {
        JsKind::Undefined | JsKind::Null => false,
        JsKind::Bool => v.as_bool().unwrap_or(false),
        JsKind::Number => v.as_number().is_some_and(|n| n != 0.0 && !n.is_nan()),
        JsKind::String => v.as_string().is_some_and(|s| !s.is_empty()),
        _ => true,
    }
}

/// The value itself, for the host.
fn any(v: &JsOwned<'_>) -> AnyValue {
    AnyValue::from_raw(v.get().raw().0[0])
}

/// Reads menus (nsh-js's `desktop.rs` `Decoder`).
struct Decoder<'s> {
    shared: &'s Rc<RefCell<Shared>>,
    mac: bool,
    functions: Functions,
    /// The submenus the item being read is in.
    depth: u32,
    /// The items left to read, submenus counted together.
    budget: usize,
}

impl Decoder<'_> {
    fn items(&mut self, list: JsIn<'_>) -> Result<Vec<MenuItem>, String> {
        let Some(len) = list.array_len().map_err(|e| e.0)? else {
            return Err("a menu is an array of items".into());
        };
        if self.depth > MAX_DEPTH {
            return Err("submenus nested too deeply".into());
        }
        self.budget = take_len(len, self.budget)?;
        self.depth += 1;
        let mut out = Vec::new();
        for i in 0..len {
            let v = list.index(i).map_err(|e| e.0)?;
            out.extend(self.item(v.get())?);
        }
        self.depth -= 1;
        Ok(out)
    }

    /// The id of function `key` of `v` (0: it has none).
    fn function(&mut self, v: JsIn<'_>, key: &str) -> Result<u32, String> {
        let f = v.field(key).map_err(|e| e.0)?;
        if f.get().kind() != JsKind::Function {
            return Ok(0);
        }
        let id = next_id(&mut self.shared.borrow_mut());
        self.functions.push((id, any(&f)));
        Ok(id)
    }

    /// `v`'s `icon`, as `<Image>`'s `src` takes it (a `blob:` URL's bytes
    /// go with it); `None` without one.
    fn icon(&self, v: JsIn<'_>) -> Result<Option<ImageSource>, String> {
        let icon = v.field("icon").map_err(|e| e.0)?;
        if icon.get().is_nullish() || icon.get().as_string().is_some_and(|s| s.is_empty()) {
            return Ok(None);
        }
        let value = any(&icon);
        let source = HostCx::current(|cx| {
            ImageSource::decode(&Js(value.read(cx)), &mut DecodeCx::default())
        })
        .flatten();
        let mut source = source.ok_or("an item's `icon` is a URL or an imported image")?;
        if let Some((uri, data)) = self.shared.borrow_mut().web.image_blob(&source.uri) {
            source.uri = uri;
            source.data = Some(data);
        }
        Ok(Some(source.inline()))
    }

    /// One item; `None` for items that are nothing (`null`, `false`: a
    /// condition left them out).
    fn item(&mut self, v: JsIn<'_>) -> Result<Option<MenuItem>, String> {
        if v.kind() != JsKind::Object {
            return if truthy(v) {
                Err("a menu item is an object".into())
            } else {
                Ok(None)
            };
        }
        if string(v, "type")?.as_deref() == Some("separator") {
            return Ok(Some(MenuItem::Separator));
        }
        let label = string(v, "label")?;
        let enabled = !flag(v, "disabled")?.unwrap_or(false);
        let icon = self.icon(v)?;
        let symbol = string(v, "symbol")?;
        let submenu = v.field("submenu").map_err(|e| e.0)?;
        if !submenu.get().is_nullish() {
            let items = self.items(submenu.get())?;
            return Ok(Some(MenuItem::Submenu {
                label: label.ok_or("a submenu needs a label")?,
                enabled,
                items,
                icon,
                symbol,
                subtitle: None,
                inline: flag(v, "inline")?.unwrap_or(false),
            }));
        }
        let role = match string(v, "role")? {
            Some(name) => Some(
                MenuRole::from_name(&name).ok_or_else(|| format!("unknown menu role `{name}`"))?,
            ),
            None => None,
        };
        if label.is_none() && role.is_none() {
            return Err("a menu item needs a label or a role".into());
        }
        let shortcut = match string(v, "shortcut")? {
            Some(text) => Some(Shortcut::parse(&text, self.mac).map_err(|e| e.to_string())?),
            None => role.and_then(|r| r.shortcut(self.mac)),
        };
        let when = match string(v, "when")?.as_deref() {
            None | Some("always") => When::Always,
            Some("auto") => When::Auto,
            Some("notEditing") => When::NotEditing,
            Some(other) => {
                return Err(format!(
                    "when must be \"always\", \"auto\" or \"notEditing\", not {other:?}"
                ));
            }
        };
        Ok(Some(MenuItem::Action(MenuAction {
            id: self.function(v, "onSelect")?,
            label: label.unwrap_or_default(),
            shortcut,
            enabled,
            checked: flag(v, "checked")?,
            role,
            when,
            icon,
            symbol,
            destructive: flag(v, "destructive")?.unwrap_or(false),
            subtitle: None,
        })))
    }

    /// The tray `v`.
    fn tray(&mut self, v: JsIn<'_>) -> Result<Tray, String> {
        if v.kind() != JsKind::Object {
            return Err("nsh/desktop: Tray.set takes an object or null".into());
        }
        let mut tray = Tray::default();
        tray.icon = self.icon(v).map_err(|_| {
            "nsh/desktop: the tray's `icon` is a URL or an imported image".to_owned()
        })?;
        tray.title = tray_title(v.field("title").map_err(|e| e.0)?.get())?;
        tray.title_placement = match string(v, "titlePlacement")?.as_deref() {
            None | Some("right") => TrayTitlePlacement::Right,
            Some("left") => TrayTitlePlacement::Left,
            Some(_) => {
                return Err(
                    "nsh/desktop: the tray's `titlePlacement` is \"right\" or \"left\"".into(),
                );
            }
        };
        tray.tooltip = string(v, "tooltip")?.unwrap_or_default();
        let menu = v.field("menu").map_err(|e| e.0)?;
        if !menu.get().is_nullish() {
            let items = self
                .items(menu.get())
                .map_err(|e| format!("nsh/desktop: {e}"))?;
            tray.menu = MenuItem::with_inline_expanded(&items).into();
        }
        tray.click = self.function(v, "onClick")?;
        tray.menu_open = self.function(v, "onMenuOpen")?;
        Ok(tray)
    }

    /// One header item; `None` for items that are nothing.
    fn header_item(&mut self, v: JsIn<'_>) -> Result<Option<HeaderItem>, String> {
        if v.kind() != JsKind::Object {
            return if truthy(v) {
                Err("a header item is an object".into())
            } else {
                Ok(None)
            };
        }
        let system = string(v, "systemItem")?
            .map(|name| {
                header_system_item(&name).ok_or_else(|| format!("unknown systemItem `{name}`"))
            })
            .transpose()?;
        let symbol = string(v, "symbol")?.map(Into::into);
        let label_field: Option<Arc<str>> = string(v, "label")?.map(Into::into);
        let title = string(v, "title")?.map(Into::into);
        let content = match (system, symbol, label_field.clone(), title) {
            (Some(item), None, _, None) => HeaderItemContent::SystemItem(item),
            (None, Some(name), _, None) => HeaderItemContent::Symbol(name),
            (None, Some(symbol), _, Some(title)) => {
                HeaderItemContent::SymbolTitle { symbol, title }
            }
            (None, None, Some(text), None) => HeaderItemContent::Label(text),
            (_, None, _, Some(_)) => return Err("a header item's title needs a symbol".into()),
            _ => {
                return Err(
                    "a header item needs exactly one of systemItem, symbol, or label".into(),
                );
            }
        };
        let label = match &content {
            HeaderItemContent::Label(_) => None,
            _ => label_field,
        };
        let badge = v.field("badge").map_err(|e| e.0)?;
        let badge = match badge.get().kind() {
            JsKind::Undefined | JsKind::Null => None,
            JsKind::String => badge.get().as_string().map(Into::into),
            _ => return Err("a header item's badge is a string (`\"\"`: a dot)".into()),
        };
        let menu = v.field("menu").map_err(|e| e.0)?;
        let menu = if menu.get().is_nullish() {
            None
        } else {
            Some(self.items(menu.get())?)
        };
        let press = if menu.is_none() {
            self.function(v, "onPress")?
        } else {
            0
        };
        Ok(Some(
            HeaderItem::from_parts(
                string(v, "key")?.map(Into::into),
                content,
                label,
                flag(v, "disabled")?.unwrap_or(false),
                press,
                menu,
            )
            .with_shares_background(flag(v, "sharesBackground")?.unwrap_or(true))
            .with_badge(badge),
        ))
    }
}

/// The header items `value` of screen `id` (`ios.headerLeftItems` or
/// `ios.headerRightItems`, `name`), and their functions, by the lifetime of
/// the item's menu.
fn header_items(
    shared: &Rc<RefCell<Shared>>,
    cx: &mut HostCx<'_>,
    id: NodeId,
    name: &str,
    value: AnyValue,
) -> Result<(Vec<HeaderItem>, MenuFunctions), HostError> {
    if nullish(value) {
        return Ok((Vec::new(), Vec::new()));
    }
    let (read, _) = read_with(shared, cx, value, |menus, v| {
        let len = v
            .array_len()
            .map_err(|e| e.0)?
            .ok_or_else(|| format!("nsh: ios.{name} is an array of items"))?;
        let mut out = Vec::new();
        for i in 0..len {
            let item = v.index(i).map_err(|e| e.0)?;
            let item = menus
                .header_item(item.get())
                .map_err(|e| format!("nsh: ios.{name}: {e}"))?;
            let functions = std::mem::take(&mut menus.functions);
            if let Some(item) = item {
                out.push((item, functions));
            }
        }
        Ok(out)
    })?;
    let mut s = shared.borrow_mut();
    let (mut items, mut functions) = (Vec::new(), Vec::new());
    for (mut item, own) in read {
        if !own.is_empty() {
            let mut lifetime = 0;
            if item.menu.is_some() {
                lifetime = next_id(&mut s);
                item.menu_lifetime = Some(menu_lifetime(&mut s, id, lifetime));
            }
            functions.push((lifetime, own));
        }
        items.push(item);
    }
    Ok((items, functions))
}

/// A token the platform keeps as long as it may present menu `number` of
/// screen `id`.
fn menu_lifetime(s: &mut Shared, id: NodeId, number: u32) -> Arc<MenuLifetime> {
    let wake = s.wake.clone();
    let lifetimes = &mut s.desktop.lifetimes;
    let (notify, _) = lifetimes.released.get_or_insert_with(|| {
        let (tx, rx) = mpsc::channel();
        let notify = Arc::new(move |screen| {
            if tx.send(screen).is_ok()
                && let Some(wake) = &wake
            {
                wake();
            }
        });
        (notify, rx)
    });
    let token = Arc::new(MenuLifetime::new(id, notify));
    lifetimes
        .live
        .entry(id)
        .or_default()
        .push((number, Arc::downgrade(&token)));
    token
}

fn header_system_item(name: &str) -> Option<HeaderSystemItem> {
    Some(match name {
        "add" => HeaderSystemItem::Add,
        "done" => HeaderSystemItem::Done,
        "close" => HeaderSystemItem::Close,
        "edit" => HeaderSystemItem::Edit,
        "compose" => HeaderSystemItem::Compose,
        "search" => HeaderSystemItem::Search,
        "share" => HeaderSystemItem::Share,
        "trash" => HeaderSystemItem::Trash,
        "save" => HeaderSystemItem::Save,
        "cancel" => HeaderSystemItem::Cancel,
        _ => return None,
    })
}

/// The tray's `title`: an array of `{ text, color? }`, `text` a string and
/// `color` a CSS color.
/// What is left of `budget`, the items that may be read, after an array of
/// `len`.
fn take_len(len: usize, budget: usize) -> Result<usize, String> {
    budget.checked_sub(len).ok_or_else(|| too_many(len))
}

fn tray_title(list: JsIn<'_>) -> Result<Vec<TrayTitleRun>, String> {
    const SHAPE: &str =
        "nsh/desktop: the tray's `title` is an array of `{ text, color? }`, `text` a string";
    if list.is_nullish() {
        return Ok(Vec::new());
    }
    let len = list.array_len().map_err(|e| e.0)?.ok_or(SHAPE)?;
    take_len(len, MAX_ITEMS)?;
    let mut runs = Vec::new();
    for i in 0..len {
        let v = list.index(i).map_err(|e| e.0)?;
        if v.get().kind() != JsKind::Object {
            return Err(SHAPE.into());
        }
        let text = v.get().field("text").map_err(|e| e.0)?.get().as_string();
        let mut run = TrayTitleRun::new(text.ok_or(SHAPE)?);
        if let Some(color) = string(v.get(), "color")? {
            run.color = Some(color.parse().map_err(|_| {
                format!("nsh/desktop: the tray's title color `{color}` is not a CSS color")
            })?);
        }
        runs.push(run);
    }
    Ok(runs)
}
