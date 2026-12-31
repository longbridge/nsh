//! The app's icon in the system tray on Linux (`DesktopCommand::SetTray`,
//! `nsh/desktop`'s `Tray`): a StatusNotifierItem on the session bus, with
//! its menu as a `com.canonical.dbusmenu` object, through GIO. Plasma,
//! Waybar, Quickshell and most panels host such items (GNOME with the
//! AppIndicator extension); the panel's `org.kde.StatusNotifierWatcher`
//! is told about the item, again whenever a watcher appears (a panel that
//! starts after the app, or restarts).
//!
//! - The icon is sent as pixels (`IconPixmap`, ARGB32 in network byte
//!   order) at a few sizes, so no icon theme is needed. It loads through the
//!   image pipeline, off the main thread: the item shows once it has. An
//!   SVG is a template, as on macOS and Windows: painted white when the
//!   system is dark, black when light (panels don't say their color), and
//!   painted again when the portal's `color-scheme` changes.
//! - A primary click is `Activate`: the app's `onClick`, or, without one,
//!   `ItemIsMenu` asks the panel to open the menu instead. On X11, the click
//!   reports `bounds` estimated from `Activate(x, y)` (or the pointer when a
//!   panel sends `(0, 0)`) and the monitor's panel struts; on Wayland it is
//!   `None`. The menu's items are chosen through `Event(id, "clicked")` and
//!   reported as the menu bar's are ([`crate::chrome::choose`]). A panel asking
//!   `AboutToShow` for the root gets its reply after the app's menu-open
//!   handler has run.
//! - Before a click, a panel on Wayland hands over an XDG activation token
//!   (`ProvideXdgActivationToken`): it is kept for the app's next window
//!   activation ([`crate::window::give_activation_token`]), so a window the
//!   app shows or focuses in answer comes to the front; without one (X11, a
//!   panel that gives none) the window is presented as before.
//! - The title is `XAyatanaLabel` (the AppIndicator extension), its runs'
//!   text without their colors: panels that show it (GNOME's AppIndicator
//!   extension, Unity, MATE, Budgie) draw it right of the icon, whatever
//!   `title_placement` says; the others show the icon alone.
//! - In a Flatpak sandbox the item goes by the unique name of a session bus
//!   connection of its own, not `org.kde.StatusNotifierItem-{pid}-{n}`: the
//!   bus proxy lets an app own only names under its id, and the sandbox's
//!   pid is the same small number in most apps, so such names collide.
//!   Closing the connection takes the name off the bus, which is how hosts
//!   learn the item is gone. The app still needs
//!   `--talk-name=org.kde.StatusNotifierWatcher` to reach the watcher.

use std::{cell::RefCell, rc::Weak, sync::Arc};

use gtk4::{gdk, gio, glib, prelude::*};
use nsh_core::{
    EventKind, EventPayload, PayloadValue, ROOT_ID,
    desktop::{MenuItem, MenuLabels, MenuRole, Tray},
};

use crate::surface::Surface;

const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";
const MENU_INTERFACE: &str = "com.canonical.dbusmenu";
/// The sizes the icon is sent at, in pixels: panels pick the nearest.
const SIDES: [u32; 3] = [16, 24, 32];

const XML: &str = r#"<node>
  <interface name="org.kde.StatusNotifierItem">
    <property name="Category" type="s" access="read"/>
    <property name="Id" type="s" access="read"/>
    <property name="Title" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="IconName" type="s" access="read"/>
    <property name="IconPixmap" type="a(iiay)" access="read"/>
    <property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
    <property name="ItemIsMenu" type="b" access="read"/>
    <property name="XAyatanaLabel" type="s" access="read"/>
    <property name="XAyatanaLabelGuide" type="s" access="read"/>
    <property name="Menu" type="o" access="read"/>
    <method name="ContextMenu"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
    <method name="Activate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
    <method name="SecondaryActivate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
    <method name="Scroll"><arg name="delta" type="i" direction="in"/><arg name="orientation" type="s" direction="in"/></method>
    <method name="ProvideXdgActivationToken"><arg name="token" type="s" direction="in"/></method>
    <signal name="NewTitle"/>
    <signal name="NewIcon"/>
    <signal name="NewToolTip"/>
    <signal name="NewStatus"><arg name="status" type="s"/></signal>
    <signal name="XAyatanaNewLabel"><arg name="label" type="s"/><arg name="guide" type="s"/></signal>
  </interface>
  <interface name="com.canonical.dbusmenu">
    <property name="Version" type="u" access="read"/>
    <property name="TextDirection" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="IconThemePath" type="as" access="read"/>
    <method name="GetLayout">
      <arg name="parentId" type="i" direction="in"/>
      <arg name="recursionDepth" type="i" direction="in"/>
      <arg name="propertyNames" type="as" direction="in"/>
      <arg name="revision" type="u" direction="out"/>
      <arg name="layout" type="(ia{sv}av)" direction="out"/>
    </method>
    <method name="GetGroupProperties">
      <arg name="ids" type="ai" direction="in"/>
      <arg name="propertyNames" type="as" direction="in"/>
      <arg name="properties" type="a(ia{sv})" direction="out"/>
    </method>
    <method name="GetProperty">
      <arg name="id" type="i" direction="in"/>
      <arg name="name" type="s" direction="in"/>
      <arg name="value" type="v" direction="out"/>
    </method>
    <method name="Event">
      <arg name="id" type="i" direction="in"/>
      <arg name="eventId" type="s" direction="in"/>
      <arg name="data" type="v" direction="in"/>
      <arg name="timestamp" type="u" direction="in"/>
    </method>
    <method name="EventGroup">
      <arg name="events" type="a(isvu)" direction="in"/>
      <arg name="idErrors" type="ai" direction="out"/>
    </method>
    <method name="AboutToShow">
      <arg name="id" type="i" direction="in"/>
      <arg name="needUpdate" type="b" direction="out"/>
    </method>
    <method name="AboutToShowGroup">
      <arg name="ids" type="ai" direction="in"/>
      <arg name="updatesNeeded" type="ai" direction="out"/>
      <arg name="idErrors" type="ai" direction="out"/>
    </method>
    <signal name="ItemsPropertiesUpdated">
      <arg name="updatedProps" type="a(ia{sv})"/>
      <arg name="removedProps" type="a(ias)"/>
    </signal>
    <signal name="LayoutUpdated">
      <arg name="revision" type="u"/>
      <arg name="parent" type="i"/>
    </signal>
  </interface>
</node>"#;

/// A menu entry as dbusmenu numbers it (the root is 0).
struct Entry {
    /// The parent's number.
    parent: i32,
    /// Its properties.
    props: glib::Variant,
    /// The action's id (0: none) and role, for a chosen item.
    action: Option<(u32, Option<MenuRole>)>,
}

/// Requests for the same opening share one trip to the engine. Keep
/// the invocations on the GTK thread, sending only the generation back.
struct Opening {
    generation: u64,
    revision: u32,
    requests: Vec<gio::DBusMethodInvocation>,
}

impl Opening {
    fn reply(self, revision: u32) {
        for request in self.requests {
            let reply = show_reply(&request.method_name(), self.revision != revision);
            request.return_value(Some(&reply));
        }
    }
}

/// The tray, while the app has one.
struct Shown {
    surface: Weak<Surface>,
    bus: gio::DBusConnection,
    registrations: Vec<gio::RegistrationId>,
    /// The well-known name owned for the item; `None` when it goes by `bus`'s
    /// unique name ([`sandboxed`]), and `bus` is its own, closed with it.
    owner: Option<gio::OwnerId>,
    /// Stops watching for the tray's watcher.
    unwatch: Box<dyn FnOnce()>,
    name: String,
    title: String,
    tooltip: String,
    /// The tray's title as text (`XAyatanaLabel`): the panel draws it right
    /// of the icon, in its own color.
    label: String,
    click: u32,
    menu_open: u32,
    available: Option<bool>,
    registered: bool,
    publication: u64,
    request: u64,
    opening: Option<Opening>,
    /// `IconPixmap`'s value: empty until the icon has loaded.
    pixmaps: Vec<(i32, i32, Vec<u8>)>,
    /// The loaded icon before painting, per side, if it is a template: it
    /// is painted again when the system's scheme changes.
    templates: Vec<(u32, Vec<u8>)>,
    /// The menu, to number it again in another language.
    menu: Arc<[MenuItem]>,
    /// The menu, numbered: entry `n` is `entries[n - 1]`.
    entries: Vec<Entry>,
    revision: u32,
    /// Bumped by each `SetTray`: a late icon load of an earlier tray is
    /// dropped.
    generation: u64,
}

impl Shown {
    /// Shows `menu`, its role items labelled as `labels` say. The new
    /// revision, when the panel has to read the menu again.
    fn set_menu(&mut self, menu: Arc<[MenuItem]>, labels: &MenuLabels) -> Option<u32> {
        let entries = number(&menu, labels);
        let changed = !same_layout(&self.entries, &entries);
        (self.menu, self.entries) = (menu, entries);
        changed.then(|| {
            self.revision += 1;
            self.revision
        })
    }
}

// A failed publication has no Shown. Keep subscriptions alive until the
// owner removes the icon, even when the bus itself is unavailable.
#[derive(Default)]
struct Observation {
    surface: Weak<Surface>,
    handlers: [u32; 2],
    reported: Option<bool>,
}

impl Observation {
    fn bind(&mut self, surface: &std::rc::Rc<Surface>, tray: &Tray) -> bool {
        let handlers = [tray.unavailable, tray.available];
        let changed_owner = !std::ptr::eq(self.surface.as_ptr(), surface.as_ref());
        let attached = handlers
            .iter()
            .zip(self.handlers)
            .any(|(&new, old)| new != 0 && old == 0);
        if changed_owner || self.reported.is_some_and(|v| handlers[usize::from(v)] == 0) {
            self.reported = None;
        }
        self.surface = std::rc::Rc::downgrade(surface);
        self.handlers = handlers;
        changed_owner || attached
    }
}

fn report(value: bool) {
    let target = OBSERVATION.with(|state| {
        let mut state = state.borrow_mut();
        let id = state.handlers[usize::from(value)];
        if id == 0 {
            state.reported = None;
            return None;
        }
        if state.reported.replace(value) == Some(value) {
            return None;
        }
        Some((state.surface.upgrade()?, id))
    });
    if let Some((surface, id)) = target {
        notify(&surface, id);
    }
}

thread_local! {
    static OBSERVATION: RefCell<Observation> = RefCell::default();
    static TRAY: RefCell<Option<Shown>> = const { RefCell::new(None) };
    static GENERATION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Shows, changes or removes (`None`) the app's tray icon.
pub(crate) fn set(surface: &std::rc::Rc<Surface>, tray: Option<&Tray>) {
    let generation = GENERATION.with(|g| {
        g.set(g.get() + 1);
        g.get()
    });
    let Some(tray) = tray else {
        remove();
        return;
    };
    let refresh = OBSERVATION.with(|state| state.borrow_mut().bind(surface, tray));
    let (app_id, app_name) = crate::notifications::app();
    let update = TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let shown = t.as_mut()?;
        if !std::ptr::eq(shown.surface.as_ptr(), surface.as_ref())
            && let Some(opening) = shown.opening.take()
        {
            opening.reply(shown.revision);
        }
        shown.surface = std::rc::Rc::downgrade(surface);
        shown.menu_open = tray.menu_open;
        let probe = refresh.then(|| {
            (
                shown.bus.clone(),
                shown.publication,
                shown.registered,
                shown.available,
            )
        });
        shown.tooltip = tray.tooltip.clone();
        shown.label = label(tray);
        let revision = shown.set_menu(tray.menu.clone(), &surface.chrome.labels.borrow());
        shown.generation = generation;
        Some((
            std::mem::replace(&mut shown.click, tray.click),
            revision,
            probe,
        ))
    });
    if let Some((previous, revision, probe)) = update {
        if let Some((bus, publication, registered, known)) = probe {
            if registered {
                query_host(&bus, publication);
            } else if let Some(value) = known {
                report(value);
            }
        }
        if let Some(args) = item_is_menu_changed(previous, tray.click) {
            emit(
                ITEM_PATH,
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                Some(args),
            );
        }
        emit(ITEM_PATH, ITEM_INTERFACE, "NewToolTip", None);
        let label = TRAY.with(|t| t.borrow().as_ref().map(|s| s.label.clone()));
        emit(
            ITEM_PATH,
            ITEM_INTERFACE,
            "XAyatanaNewLabel",
            Some((label.unwrap_or_default(), "").to_variant()),
        );
        menu_changed(revision);
    } else {
        let bus = if sandboxed() {
            own_bus()
        } else {
            gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        };
        let bus = match bus {
            Ok(bus) => bus,
            Err(e) => {
                log::warn!("nsh: no session bus for the tray icon: {e}");
                report(false);
                return;
            }
        };
        let Some(shown) = publish(&bus, surface, tray, generation, &app_id, &app_name) else {
            report(false);
            return;
        };
        TRAY.with(|t| *t.borrow_mut() = Some(shown));
    }
    load_icon(surface, tray, generation);
}

/// The labels of `surface`'s role items changed, with the language it shows.
pub(crate) fn relabel(surface: &Surface) {
    let revision = TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let shown = t.as_mut()?;
        if !std::ptr::eq(shown.surface.as_ptr(), surface) {
            return None;
        }
        shown.set_menu(shown.menu.clone(), &surface.chrome.labels.borrow())
    });
    menu_changed(revision);
}

/// Tells the panel to read the menu's new `revision`, if it has one.
fn menu_changed(revision: Option<u32>) {
    if let Some(revision) = revision {
        emit(
            MENU_PATH,
            MENU_INTERFACE,
            "LayoutUpdated",
            Some((revision, 0i32).to_variant()),
        );
    }
}

/// Whether the app runs in a Flatpak sandbox.
fn sandboxed() -> bool {
    std::path::Path::new("/.flatpak-info").exists()
}

/// A new connection to the session bus, not shared with the rest of the
/// app: its unique name is the item's and leaves the bus when it closes.
fn own_bus() -> Result<gio::DBusConnection, glib::Error> {
    let address =
        gio::dbus_address_get_for_bus_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    gio::DBusConnection::for_address_sync(
        &address,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
            | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        gio::Cancellable::NONE,
    )
}

/// Registers the item and its menu on `bus` and owns its name (or, in a
/// sandbox, goes by `bus`'s unique name).
fn publish(
    bus: &gio::DBusConnection,
    surface: &std::rc::Rc<Surface>,
    tray: &Tray,
    generation: u64,
    app_id: &str,
    app_name: &str,
) -> Option<Shown> {
    let info = gio::DBusNodeInfo::for_xml(XML).ok()?;
    let mut registrations = Vec::new();
    for (path, interface) in [(ITEM_PATH, ITEM_INTERFACE), (MENU_PATH, MENU_INTERFACE)] {
        let interface = info.lookup_interface(interface)?;
        let registration = bus
            .register_object(path, &interface)
            .method_call(|_, _, _, interface, method, params, invocation| {
                let reply = match interface {
                    Some(MENU_INTERFACE) => {
                        if opens_root(method, &params) && prepare_menu(&invocation) {
                            return;
                        }
                        menu_call(method, &params)
                    }
                    _ => item_call(method, &params),
                };
                invocation.return_value(reply.as_ref());
            })
            .property(|_, _, _, interface, property| match interface {
                MENU_INTERFACE => menu_property(property),
                _ => item_property(property),
            })
            .build();
        match registration {
            Ok(id) => registrations.push(id),
            Err(e) => {
                log::warn!("nsh: cannot publish the tray icon: {e}");
                registrations
                    .into_iter()
                    .for_each(|id| drop(bus.unregister_object(id)));
                return None;
            }
        }
    }
    // The name hosts know the item by; it disappears with the process (in a
    // sandbox, with the connection).
    let (name, owner) = match sandboxed().then(|| bus.unique_name()).flatten() {
        Some(unique) => (unique.to_string(), None),
        None => {
            let name = format!(
                "org.kde.StatusNotifierItem-{}-{generation}",
                std::process::id()
            );
            let owner = gio::bus_own_name_on_connection(
                bus,
                &name,
                gio::BusNameOwnerFlags::NONE,
                |_, _| {},
                |_, name| log::warn!("nsh: lost the tray icon's bus name {name}"),
            );
            (name, Some(owner))
        }
    };
    // Registers with every watcher that appears, the one there now first.
    let signals = bus.subscribe_to_signal(
        Some(WATCHER),
        None,
        None,
        Some(WATCHER_PATH),
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            if matches!(
                signal.signal_name,
                "StatusNotifierHostRegistered" | "StatusNotifierHostUnregistered"
            ) || (signal.signal_name == "PropertiesChanged"
                && signal
                    .parameters
                    .try_child_value(0)
                    .is_some_and(|v| v.str() == Some(WATCHER)))
            {
                query_host(signal.connection, generation);
            }
        },
    );
    let watched = name.clone();
    let watcher = gio::bus_watch_name_on_connection(
        bus,
        WATCHER,
        gio::BusNameWatcherFlags::NONE,
        move |bus, _, _| register(&bus, &watched, generation),
        move |_, _| {
            if let Some(ticket) = next_request(generation, Some(false)) {
                availability(ticket, false);
            }
        },
    );
    let title = if app_name.is_empty() {
        app_id.to_owned()
    } else {
        app_name.to_owned()
    };
    Some(Shown {
        surface: std::rc::Rc::downgrade(surface),
        bus: bus.clone(),
        registrations,
        owner,
        unwatch: Box::new(move || {
            drop(signals);
            gio::bus_unwatch_name(watcher)
        }),
        name,
        title,
        tooltip: tray.tooltip.clone(),
        label: label(tray),
        click: tray.click,
        menu_open: tray.menu_open,
        available: None,
        registered: false,
        publication: generation,
        request: 0,
        opening: None,
        pixmaps: Vec::new(),
        templates: Vec::new(),
        menu: tray.menu.clone(),
        entries: number(&tray.menu, &surface.chrome.labels.borrow()),
        revision: 1,
        generation,
    })
}

/// The title's runs as one text, for `XAyatanaLabel` (which has no colors).
fn label(tray: &Tray) -> String {
    tray.title.iter().map(|run| run.text.as_str()).collect()
}

// A menu refresh changes generation but keeps the same D-Bus publication.
// Ignore replies from a previous watcher, property read or removed icon.
fn next_request(publication: u64, registered: Option<bool>) -> Option<(u64, u64)> {
    TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let shown = t.as_mut().filter(|s| s.publication == publication)?;
        if let Some(value) = registered {
            shown.registered = value;
            shown.available = None;
        } else if !shown.registered || OBSERVATION.with(|s| s.borrow().handlers == [0, 0]) {
            return None;
        }
        shown.request += 1;
        Some((publication, shown.request))
    })
}

fn notify(surface: &Surface, id: u32) {
    if id != 0 {
        surface.event(
            ROOT_ID,
            EventKind::Menu,
            EventPayload::Map(vec![("id", PayloadValue::Number(f64::from(id)))]),
        );
    }
}

fn availability(ticket: (u64, u64), value: bool) {
    let current = TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let Some(s) = t.as_mut().filter(|s| (s.publication, s.request) == ticket) else {
            return false;
        };
        s.available = Some(value);
        true
    });
    if current {
        report(value);
    }
}

fn query_host(bus: &gio::DBusConnection, publication: u64) {
    let Some(ticket) = next_request(publication, None) else {
        return;
    };
    bus.call(
        Some(WATCHER),
        WATCHER_PATH,
        "org.freedesktop.DBus.Properties",
        "Get",
        Some(&(WATCHER, "IsStatusNotifierHostRegistered").to_variant()),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        2000,
        gio::Cancellable::NONE,
        move |reply| {
            let active = reply
                .ok()
                .and_then(|v| v.get::<(glib::Variant,)>())
                .and_then(|(v,)| v.get::<bool>())
                .unwrap_or(false);
            availability(ticket, active);
        },
    );
}

fn register(bus: &gio::DBusConnection, name: &str, publication: u64) {
    let Some(ticket) = next_request(publication, Some(false)) else {
        return;
    };
    let connection = bus.clone();
    bus.call(
        Some(WATCHER),
        WATCHER_PATH,
        WATCHER,
        "RegisterStatusNotifierItem",
        Some(&(name,).to_variant()),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        5000,
        gio::Cancellable::NONE,
        move |result| {
            if let Err(e) = result {
                log::warn!("nsh: the tray's watcher refused the icon: {e}");
                availability(ticket, false);
                return;
            }
            let current = TRAY.with(|t| {
                let mut t = t.borrow_mut();
                let Some(s) = t.as_mut().filter(|s| (s.publication, s.request) == ticket) else {
                    return false;
                };
                s.registered = true;
                true
            });
            if current {
                query_host(&connection, publication);
            }
        },
    );
}

/// Removes the icon only when this surface owns it.
pub(crate) fn clear(surface: &Surface) {
    let owns = OBSERVATION
        .try_with(|s| std::ptr::eq(s.borrow().surface.as_ptr(), surface))
        .unwrap_or(false);
    if owns {
        remove();
    }
}

fn remove() {
    OBSERVATION.with(|s| *s.borrow_mut() = Observation::default());
    let Some(shown) = TRAY.with(|t| t.borrow_mut().take()) else {
        return;
    };
    if let Some(opening) = shown.opening {
        opening.reply(shown.revision);
    }
    for id in shown.registrations {
        let _ = shown.bus.unregister_object(id);
    }
    (shown.unwatch)();
    // Hosts drop an item whose name leaves the bus.
    match shown.owner {
        Some(owner) => gio::bus_unown_name(owner),
        None => shown.bus.close(gio::Cancellable::NONE, |result| {
            if let Err(e) = result {
                log::warn!("nsh: cannot close the tray icon's bus connection: {e}");
            }
        }),
    }
    let _ = shown.name;
}

/// Loads the icon at [`SIDES`], then shows it.
fn load_icon(surface: &std::rc::Rc<Surface>, tray: &Tray, generation: u64) {
    let Some(source) = &tray.icon else {
        return;
    };
    let loaded = std::rc::Rc::new(RefCell::new(Vec::new()));
    for side in SIDES {
        let loaded = loaded.clone();
        let source_uri = source.uri.clone();
        crate::image::load_icon(surface, source, side, move |result| {
            let (texture, template) = match result {
                Ok(loaded) => loaded,
                Err(e) => {
                    log::warn!("nsh: the tray's icon {source_uri} did not load: {e}");
                    return;
                }
            };
            let mut loaded = loaded.borrow_mut();
            loaded.push((side, template, canvas(&texture, side)));
            if loaded.len() < SIDES.len() {
                return;
            }
            let mut canvases = std::mem::take(&mut *loaded);
            canvases.sort_by_key(|c| c.0);
            let dark = crate::system::system_dark();
            let pixmaps = canvases
                .iter()
                .map(|(side, template, square)| pixmap(square, dark, *template, *side))
                .collect();
            let templates = canvases
                .into_iter()
                .filter(|(_, template, _)| *template)
                .map(|(side, _, square)| (side, square))
                .collect();
            let current = TRAY.with(|t| {
                let mut t = t.borrow_mut();
                match t.as_mut() {
                    Some(shown) if shown.generation == generation => {
                        shown.pixmaps = pixmaps;
                        shown.templates = templates;
                        true
                    }
                    _ => false,
                }
            });
            if current {
                emit(ITEM_PATH, ITEM_INTERFACE, "NewIcon", None);
            }
        });
    }
}

/// The system's scheme changed: a template icon is painted again, in the
/// new color, from the pixels it loaded with (a bitmap keeps its colors).
pub(crate) fn scheme_changed() {
    let dark = crate::system::system_dark();
    let repainted = TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let Some(shown) = t.as_mut() else {
            return false;
        };
        if shown.templates.is_empty() {
            return false;
        }
        shown.pixmaps = shown
            .templates
            .iter()
            .map(|(side, square)| pixmap(square, dark, true, *side))
            .collect();
        true
    });
    if repainted {
        emit(ITEM_PATH, ITEM_INTERFACE, "NewIcon", None);
    }
}

/// `texture` fitted and centered in `side` × `side` pixels, as menu icons
/// are: BGRA, premultiplied.
fn canvas(texture: &gdk::Texture, side: u32) -> Vec<u8> {
    let mut downloader = gdk::TextureDownloader::new(texture);
    downloader.set_format(gdk::MemoryFormat::B8g8r8a8Premultiplied);
    let (bytes, stride) = downloader.download_bytes();
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    let mut packed = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        packed.extend_from_slice(&bytes[y * stride..y * stride + width * 4]);
    }
    nsh_core::desktop::menu_icon::canvas(&packed, width as u32, height as u32, side)
}

/// A [`canvas`] as an `IconPixmap` entry: a template painted white when
/// `dark`, black when not; ARGB32, unpremultiplied, in network byte order.
fn pixmap(square: &[u8], dark: bool, template: bool, side: u32) -> (i32, i32, Vec<u8>) {
    let mut square = square.to_vec();
    if template {
        let color = if dark {
            nsh_core::Color::rgba(255, 255, 255, 255)
        } else {
            nsh_core::Color::rgba(0, 0, 0, 255)
        };
        nsh_core::desktop::menu_icon::tint(&mut square, color);
    }
    let mut data = Vec::with_capacity(square.len());
    for &[b, g, r, a] in square.as_chunks::<4>().0 {
        let un = |c: u8| match a {
            0 => 0,
            _ => ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8,
        };
        data.extend_from_slice(&[a, un(r), un(g), un(b)]);
    }
    (side as i32, side as i32, data)
}

fn emit(path: &str, interface: &str, signal: &str, args: Option<glib::Variant>) {
    let bus = TRAY.with(|t| t.borrow().as_ref().map(|s| s.bus.clone()));
    if let Some(bus) = bus {
        let _ = bus.emit_signal(None, path, interface, signal, args.as_ref());
    }
}

// --- StatusNotifierItem -------------------------------------------------------------------

fn item_is_menu_changed(previous: u32, click: u32) -> Option<glib::Variant> {
    let is_menu = click == 0;
    if (previous == 0) == is_menu {
        return None;
    }
    let changed = glib::VariantDict::new(None);
    changed.insert("ItemIsMenu", is_menu);
    Some(glib::Variant::tuple_from_iter([
        ITEM_INTERFACE.to_variant(),
        changed.end(),
        Vec::<String>::new().to_variant(),
    ]))
}

fn item_property(name: &str) -> glib::Variant {
    TRAY.with(|t| {
        let t = t.borrow();
        let Some(s) = t.as_ref() else {
            return "".to_variant();
        };
        let pixmaps = || s.pixmaps.clone().to_variant();
        match name {
            "Category" => "ApplicationStatus".to_variant(),
            "Id" => crate::notifications::app().0.to_variant(),
            "Title" => s.title.to_variant(),
            "Status" => "Active".to_variant(),
            "IconName" => "".to_variant(),
            "IconPixmap" => pixmaps(),
            "ToolTip" => {
                let text = if s.tooltip.is_empty() {
                    s.title.clone()
                } else {
                    s.tooltip.clone()
                };
                ("", Vec::<(i32, i32, Vec<u8>)>::new(), text, "").to_variant()
            }
            "ItemIsMenu" => (s.click == 0).to_variant(),
            "XAyatanaLabel" => s.label.to_variant(),
            "XAyatanaLabelGuide" => "".to_variant(),
            "Menu" => glib::variant::ObjectPath::try_from(MENU_PATH.to_owned())
                .expect("a valid path")
                .to_variant(),
            _ => "".to_variant(),
        }
    })
}

fn item_call(method: &str, params: &glib::Variant) -> Option<glib::Variant> {
    if method == "ProvideXdgActivationToken" {
        if let Some((token,)) = params.get::<(String,)>() {
            crate::window::give_activation_token(token);
        }
    } else if method == "Activate" {
        let activate_xy = params.get::<(i32, i32)>();
        let (surface, click) = TRAY.with(|t| {
            t.borrow()
                .as_ref()
                .map_or((Weak::new(), 0), |s| (s.surface.clone(), s.click))
        });
        if click != 0
            && let Some(surface) = surface.upgrade()
        {
            let mut payload = vec![("id", PayloadValue::Number(f64::from(click)))];
            if let Some(bounds) = crate::x11::tray_click_bounds(activate_xy) {
                payload.push(("bounds", PayloadValue::Bounds(bounds)));
            }
            surface.event(ROOT_ID, EventKind::Menu, EventPayload::Map(payload));
        }
    }
    // `ContextMenu`: hosts open the menu themselves; `Scroll`,
    // `SecondaryActivate`: nothing to do.
    None
}

// --- dbusmenu -----------------------------------------------------------------------------

/// Rebinding actions does not change what the panel caches.
fn same_layout(before: &[Entry], after: &[Entry]) -> bool {
    before.len() == after.len()
        && before
            .iter()
            .zip(after)
            .all(|(a, b)| a.parent == b.parent && a.props == b.props)
}

/// Numbers `items` for dbusmenu, depth first; `labels` has the labels of
/// role items without one.
fn number(items: &[MenuItem], labels: &MenuLabels) -> Vec<Entry> {
    fn walk(items: &[MenuItem], labels: &MenuLabels, parent: i32, out: &mut Vec<Entry>) {
        for item in items {
            let dict = glib::VariantDict::new(None);
            let mut action = None;
            let mut children: Option<&[MenuItem]> = None;
            match item {
                MenuItem::Separator => dict.insert("type", "separator"),
                MenuItem::Action(a) => {
                    if crate::chrome::unsupported(a.role) {
                        continue;
                    }
                    let label = match a.role {
                        Some(role) if a.label.is_empty() => labels.label(role),
                        _ => &a.label,
                    };
                    dict.insert("label", label.replace('_', "__"));
                    dict.insert("enabled", a.enabled);
                    if let Some(checked) = a.checked {
                        dict.insert("toggle-type", "checkmark");
                        dict.insert("toggle-state", i32::from(checked));
                    }
                    action = Some((a.id, a.role));
                }
                MenuItem::Submenu {
                    label,
                    enabled,
                    items,
                    ..
                } => {
                    dict.insert("label", label.replace('_', "__"));
                    dict.insert("enabled", *enabled);
                    dict.insert("children-display", "submenu");
                    children = Some(items);
                }
            }
            out.push(Entry {
                parent,
                props: dict.end(),
                action,
            });
            let number = out.len() as i32;
            if let Some(children) = children {
                walk(children, labels, number, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(items, labels, 0, &mut out);
    out
}

/// Entry `id`'s layout, `depth` levels of children deep (-1: all).
fn layout(entries: &[Entry], id: i32, depth: i32) -> glib::Variant {
    let props = match id {
        0 => {
            let dict = glib::VariantDict::new(None);
            dict.insert("children-display", "submenu");
            dict.end()
        }
        _ => entries
            .get(id as usize - 1)
            .map_or_else(|| glib::VariantDict::new(None).end(), |e| e.props.clone()),
    };
    let children: Vec<glib::Variant> = if depth == 0 {
        Vec::new()
    } else {
        entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.parent == id)
            .map(|(i, _)| layout(entries, i as i32 + 1, depth - 1).to_variant())
            .collect()
    };
    glib::Variant::tuple_from_iter([
        id.to_variant(),
        props,
        glib::Variant::array_from_iter_with_type(glib::VariantTy::VARIANT, children),
    ])
}

fn menu_property(name: &str) -> glib::Variant {
    match name {
        "Version" => 3u32.to_variant(),
        "TextDirection" => "ltr".to_variant(),
        "Status" => "normal".to_variant(),
        "IconThemePath" => Vec::<String>::new().to_variant(),
        _ => "".to_variant(),
    }
}

fn opens_root(method: &str, params: &glib::Variant) -> bool {
    match method {
        "AboutToShow" => params.get::<(i32,)>() == Some((0,)),
        "AboutToShowGroup" => params
            .get::<(Vec<i32>,)>()
            .is_some_and(|(ids,)| ids.contains(&0)),
        _ => false,
    }
}

fn show_reply(method: &str, changed: bool) -> glib::Variant {
    if method == "AboutToShow" {
        (changed,).to_variant()
    } else {
        let updated = if changed { vec![0i32] } else { Vec::new() };
        (updated, Vec::<i32>::new()).to_variant()
    }
}

/// Returns true if the reply is deferred until the handler's SetTray has
/// been applied. The main loop must keep servicing the engine meanwhile.
fn prepare_menu(request: &gio::DBusMethodInvocation) -> bool {
    TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let Some(shown) = t.as_mut() else {
            return false;
        };
        if let Some(opening) = &mut shown.opening {
            opening.requests.push(request.clone());
            return true;
        }
        let id = shown.menu_open;
        if id == 0 || shown.entries.is_empty() {
            return false;
        }
        let Some(surface) = shown.surface.upgrade() else {
            return false;
        };
        let generation = shown.generation;
        let mut sent = false;
        surface.control(|control| {
            sent = control.prepare_tray_menu(id, move || finish_menu(generation));
        });
        if sent {
            shown.opening = Some(Opening {
                generation,
                revision: shown.revision,
                requests: vec![request.clone()],
            });
        }
        sent
    })
}

fn finish_menu(generation: u64) {
    TRAY.with(|t| {
        let mut t = t.borrow_mut();
        // SetTray advances the tray generation even in the handler itself.
        // Match the opening so a late reply cannot finish a new tray's request.
        if let Some(shown) = t.as_mut()
            && let Some(opening) = shown.opening.take_if(|o| o.generation == generation)
        {
            opening.reply(shown.revision);
        }
    });
}

fn menu_call(method: &str, params: &glib::Variant) -> Option<glib::Variant> {
    match method {
        "GetLayout" => {
            let (parent, depth, _) = params.get::<(i32, i32, Vec<String>)>()?;
            TRAY.with(|t| {
                let t = t.borrow();
                let (entries, revision) = t
                    .as_ref()
                    .map_or((&[][..], 0), |s| (&s.entries[..], s.revision));
                Some(glib::Variant::tuple_from_iter([
                    revision.to_variant(),
                    layout(entries, parent, depth),
                ]))
            })
        }
        "GetGroupProperties" => {
            let (ids, _) = params.get::<(Vec<i32>, Vec<String>)>()?;
            TRAY.with(|t| {
                let t = t.borrow();
                let entries = t.as_ref().map_or(&[][..], |s| &s.entries[..]);
                let found = ids.into_iter().filter_map(|id| {
                    let e = entries.get(usize::try_from(id).ok()?.checked_sub(1)?)?;
                    Some(glib::Variant::tuple_from_iter([
                        id.to_variant(),
                        e.props.clone(),
                    ]))
                });
                let ty = glib::VariantTy::new("(ia{sv})").expect("a valid type");
                Some(glib::Variant::tuple_from_iter([
                    glib::Variant::array_from_iter_with_type(ty, found),
                ]))
            })
        }
        "GetProperty" => {
            let (id, name) = params.get::<(i32, String)>()?;
            let value = TRAY.with(|t| {
                let t = t.borrow();
                let e = t
                    .as_ref()?
                    .entries
                    .get(usize::try_from(id).ok()?.checked_sub(1)?)?;
                glib::VariantDict::new(Some(&e.props)).lookup_value(&name, None)
            });
            Some((value.unwrap_or_else(|| "".to_variant()),).to_variant())
        }
        "Event" => {
            let (id, event, _, _) = params.get::<(i32, String, glib::Variant, u32)>()?;
            if event == "clicked" {
                clicked(id);
            }
            None
        }
        "EventGroup" => {
            let events = params.child_value(0);
            for event in events.iter() {
                if let (Some(id), Some(name)) = (
                    event.child_value(0).get::<i32>(),
                    event.child_value(1).get::<String>(),
                ) && name == "clicked"
                {
                    clicked(id);
                }
            }
            Some((Vec::<i32>::new(),).to_variant())
        }
        "AboutToShow" | "AboutToShowGroup" => Some(show_reply(method, false)),
        _ => None,
    }
}

/// Entry `id` was chosen.
fn clicked(id: i32) {
    let found = TRAY.with(|t| {
        let t = t.borrow();
        let s = t.as_ref()?;
        let entry = s.entries.get(usize::try_from(id).ok()?.checked_sub(1)?)?;
        Some((s.surface.clone(), entry.action?))
    });
    let Some((surface, (action, role))) = found else {
        return;
    };
    // Out of the bus call: the app's function may change the tray.
    glib::idle_add_local_once(move || {
        if let Some(surface) = surface.upgrade() {
            crate::chrome::choose(&surface, action, role);
        }
    });
}

#[cfg(test)]
mod tests {
    use nsh_core::desktop::MenuAction;

    use super::*;

    fn action(id: u32, label: &str) -> MenuItem {
        MenuItem::Action(MenuAction {
            id,
            label: label.into(),
            shortcut: None,
            enabled: true,
            checked: None,
            role: None,
            when: nsh_core::keymap::When::Always,
            icon: None,
            symbol: None,
            destructive: false,
            subtitle: None,
        })
    }

    #[test]
    fn only_the_root_opens_the_tray_menu() {
        assert!(opens_root("AboutToShow", &(0i32,).to_variant()));
        assert!(!opens_root("AboutToShow", &(1i32,).to_variant()));
        assert!(opens_root(
            "AboutToShowGroup",
            &(vec![2i32, 0],).to_variant()
        ));
        assert!(!opens_root("AboutToShowGroup", &(vec![2i32],).to_variant()));
        assert_eq!(show_reply("AboutToShow", true), (true,).to_variant());
        assert_eq!(
            show_reply("AboutToShowGroup", true),
            (vec![0i32], Vec::<i32>::new()).to_variant()
        );
        assert_eq!(
            menu_call("AboutToShowGroup", &(vec![2i32],).to_variant()),
            Some((Vec::<i32>::new(), Vec::<i32>::new()).to_variant())
        );
    }

    #[test]
    fn layout_changes_ignore_rebound_actions() {
        let menu = |id, label| number(&[action(id, label)], &MenuLabels::default());
        let original = menu(1, "Open");
        assert!(same_layout(&original, &menu(2, "Open")));
        assert!(!same_layout(&original, &menu(1, "Close")));
        assert!(!same_layout(&original, &[]));
    }

    #[test]
    fn role_items_without_a_label_speak_the_app_s_language() {
        let role = |role, label: &str| match action(0, label) {
            MenuItem::Action(a) => MenuItem::Action(MenuAction {
                role: Some(role),
                ..a
            }),
            item => item,
        };
        let items = [
            role(MenuRole::Quit, ""),
            role(MenuRole::Quit, "Leave"),
            role(MenuRole::HideOthers, ""),
        ];
        let menu = |language| {
            let labels = MenuLabels::__for_language(language, false).unwrap();
            number(&items, &labels)
        };
        let labels = |entries: &[Entry]| -> Vec<String> {
            let label = |e: &Entry| glib::VariantDict::new(Some(&e.props)).lookup("label");
            entries.iter().filter_map(|e| label(e).unwrap()).collect()
        };
        let (english, chinese) = (menu("en"), menu("zh-CN"));
        assert_eq!(labels(&english), ["Quit", "Leave"]);
        assert_eq!(labels(&chinese), ["退出", "Leave"]);
        // The panel reads the menu again.
        assert!(!same_layout(&english, &chinese));
    }

    #[test]
    fn group_properties_obeys_dbusmenu_signature() {
        let args = (Vec::<i32>::new(), Vec::<String>::new()).to_variant();
        let response = menu_call("GetGroupProperties", &args).unwrap();
        assert_eq!(response.type_().as_str(), "(a(ia{sv}))");
    }

    #[test]
    fn property_reply_has_one_variant_box() {
        let args = (1i32, "label").to_variant();
        let response = menu_call("GetProperty", &args).unwrap();
        assert_eq!(response.type_().as_str(), "(v)");
        assert_eq!(
            response
                .child_value(0)
                .as_variant()
                .unwrap()
                .type_()
                .as_str(),
            "s"
        );
    }

    #[test]
    fn item_is_menu_only_changes_when_the_click_handler_appears_or_disappears() {
        assert!(item_is_menu_changed(0, 0).is_none());
        assert!(item_is_menu_changed(43, 44).is_none());
        for (previous, click, expected) in [(0, 43, false), (43, 0, true)] {
            let args = item_is_menu_changed(previous, click).unwrap();
            assert_eq!(args.type_().as_str(), "(sa{sv}as)");
            assert_eq!(args.child_value(0).str(), Some(ITEM_INTERFACE));
            let changed = glib::VariantDict::new(Some(&args.child_value(1)));
            assert_eq!(
                changed.lookup::<bool>("ItemIsMenu").unwrap(),
                Some(expected)
            );
            assert_eq!(args.child_value(2).n_children(), 0);
        }
    }

    #[test]
    fn the_panel_s_activation_token_serves_one_activation() {
        let now = std::time::Instant::now;
        item_call("ProvideXdgActivationToken", &("token-1",).to_variant());
        assert_eq!(
            crate::window::take_activation_token(now()).as_deref(),
            Some("token-1")
        );
        assert_eq!(crate::window::take_activation_token(now()), None);
        // A newer token replaces one not used yet.
        item_call("ProvideXdgActivationToken", &("token-2",).to_variant());
        item_call("ProvideXdgActivationToken", &("token-3",).to_variant());
        assert_eq!(
            crate::window::take_activation_token(now()).as_deref(),
            Some("token-3")
        );
        // Wrong arguments and empty tokens keep nothing.
        item_call("ProvideXdgActivationToken", &(1i32,).to_variant());
        item_call("ProvideXdgActivationToken", &("",).to_variant());
        assert_eq!(crate::window::take_activation_token(now()), None);
    }

    #[test]
    fn menus_number_depth_first_and_lay_out() {
        let items: Arc<[MenuItem]> = vec![
            action(7, "Open_File"),
            MenuItem::Separator,
            MenuItem::Submenu {
                label: "More".into(),
                enabled: true,
                items: vec![action(8, "Inner")],
                icon: None,
                symbol: None,
                subtitle: None,
                inline: false,
            },
        ]
        .into();
        let entries = number(&items, &MenuLabels::default());
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[3].parent, 3);
        assert_eq!(entries[3].action.map(|a| a.0), Some(8));
        let l = layout(&entries, 0, -1);
        assert_eq!(l.type_().as_str(), "(ia{sv}av)");
        assert_eq!(l.child_value(2).n_children(), 3);
        // Underscores are mnemonics in dbusmenu: kept literal.
        let label = glib::VariantDict::new(Some(&entries[0].props))
            .lookup_value("label", None)
            .unwrap();
        assert_eq!(label.get::<String>().unwrap(), "Open__File");
        // One level only.
        let shallow = layout(&entries, 0, 1);
        let sub = shallow.child_value(2).child_value(2).as_variant().unwrap();
        assert_eq!(sub.child_value(2).n_children(), 0);
    }
}

#[cfg(test)]
mod template_tests {
    use super::*;

    /// A 1×1 opaque red pixel, as an SVG template's stroke renders.
    fn red() -> gdk::Texture {
        let bytes = glib::Bytes::from_static(&[0, 0, 255, 255]);
        gdk::MemoryTexture::new(1, 1, gdk::MemoryFormat::B8g8r8a8Premultiplied, &bytes, 4).upcast()
    }

    #[test]
    fn template_is_painted_bitmap_kept() {
        let square = canvas(&red(), 1);
        assert_eq!(pixmap(&square, true, true, 1).2, vec![255, 255, 255, 255]);
        assert_eq!(pixmap(&square, false, true, 1).2, vec![255, 0, 0, 0]);
        assert_eq!(pixmap(&square, true, false, 1).2, vec![255, 255, 0, 0]);
        assert_eq!(pixmap(&square, false, false, 1).2, vec![255, 255, 0, 0]);
    }

    #[test]
    fn label_joins_the_title_runs_text() {
        use nsh_core::desktop::{Tray, TrayTitleRun};
        let run = |text: &str| {
            let mut run = TrayTitleRun::default();
            run.text = text.into();
            run.color = Some("#d92d20".parse().unwrap());
            run
        };
        let mut tray = Tray::default();
        assert_eq!(label(&tray), "");
        tray.title = vec![run("AAPL "), run("+1.33%")];
        assert_eq!(label(&tray), "AAPL +1.33%");
    }
}
