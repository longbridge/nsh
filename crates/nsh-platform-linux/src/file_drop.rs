//! GTK file-list, web-link and text drops, routed through the surface's existing hit testing.
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Once,
};

use gtk4::{self as gtk, gdk, glib, prelude::*};
use nsh_core::{
    EventKind, EventPayload, FileContents, MouseButton, MouseEvent, NodeId, keymap::Modifiers,
};

use crate::{input, surface::Surface, view::NshView};

const MOZ_URL_MIME: &str = "text/x-moz-url";
/// Enough UTF-16 bytes for a [`nsh_core::open_url::MAX_URL_LEN`] URL plus BOM
/// and line break without reading an unbounded title line.
const MOZ_URL_MAX_BYTES: usize = 2 * nsh_core::open_url::MAX_URL_LEN + 64;

#[derive(Clone, Debug, PartialEq, Eq, glib::Boxed)]
#[boxed_type(name = "NshMozUrl")]
struct MozUrl(String);

fn register_moz_url() {
    static REGISTERED: Once = Once::new();
    REGISTERED.call_once(|| {
        gdk::content_register_deserializer(
            MOZ_URL_MIME,
            MozUrl::static_type(),
            |deserializer, _: &mut Option<()>| deserialize_moz_url(deserializer),
        );
    });
}

fn deserialize_moz_url(deserializer: &gdk::ContentDeserializer) {
    let deserializer = deserializer.clone();
    let stream = deserializer.input_stream();
    let priority = deserializer.priority();
    let cancellable = deserializer.cancellable();
    stream.read_all_async(
        vec![0u8; MOZ_URL_MAX_BYTES],
        priority,
        cancellable.as_ref(),
        move |result| {
            // gdk4-rs adopts the deserializer with transfer full, while
            // `gdk_content_deserializer_return_*` hands GTK's own reference
            // to the idle that reports the result; give it one to release.
            let returned = deserializer.clone();
            match result {
                Ok((buf, len, None)) => {
                    let url = decode_moz_url(&buf[..len]).unwrap_or_default();
                    returned.set_value(MozUrl(url).to_value());
                    returned.return_success();
                }
                Ok((_, _, Some(err))) | Err((_, err)) => returned.return_error(err),
            }
            std::mem::forget(returned);
        },
    );
}

fn decode_moz_url(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let (le, body) = match bytes {
        [0xFF, 0xFE, rest @ ..] => (true, rest),
        [0xFE, 0xFF, rest @ ..] => (false, rest),
        _ => (true, bytes),
    };
    let (pairs, remainder) = body.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let first_line: Vec<u16> = pairs
        .iter()
        .map(|&pair| {
            if le {
                u16::from_le_bytes(pair)
            } else {
                u16::from_be_bytes(pair)
            }
        })
        .take_while(|&unit| unit != u16::from(b'\n') && unit != u16::from(b'\r') && unit != 0)
        .collect();
    let url = String::from_utf16(&first_line).ok()?;
    // A browser drags a local file link as `text/x-moz-url` too; keep it
    // for `split_value`, which sends it to the file list as a file manager
    // drop would.
    if is_file_url(&url) {
        return Some(url);
    }
    nsh_core::platform::web_link(&url)
}

fn is_file_url(url: &str) -> bool {
    url.get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file://"))
}

#[derive(Default)]
pub(crate) struct State {
    target: RefCell<Option<NshView>>,
    position: RefCell<Option<(glib::WeakRef<NshView>, f64, f64)>>,
    /// Where `target` last heard the drag is (`onFileDragOver`).
    over: Cell<Option<MouseEvent>>,
    /// The keyboard watched for modifier keys while a drag is over a view
    /// that hears them: a drag that rests moves nothing.
    keys: RefCell<Option<(gdk::Device, glib::SignalHandlerId)>>,
    dropped: RefCell<Option<Dropped>>,
    controllers: RefCell<Vec<(glib::WeakRef<NshView>, gtk::DropTarget)>>,
    destinations: RefCell<Destinations>,
    text: TextState,
    #[cfg(test)]
    sent: RefCell<Vec<(NodeId, EventKind, EventPayload)>>,
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
struct Dropped {
    uris: Vec<String>,
    links: Vec<String>,
}

impl Dropped {
    fn is_empty(&self) -> bool {
        self.uris.is_empty() && self.links.is_empty()
    }

    fn enter_payload(&self) -> EventPayload {
        if self.links.is_empty() {
            EventPayload::FileDrop(self.uris.clone())
        } else {
            EventPayload::FileContents(Box::new(
                FileContents::new(Vec::new(), Vec::new(), None)
                    .with_uris(self.uris.clone())
                    .with_links(self.links.clone()),
            ))
        }
    }

    fn drop_payload(self, x: f32, y: f32, modifiers: Modifiers) -> EventPayload {
        let page_position = nsh_core::prelude::point(nsh_core::Points(x), nsh_core::Points(y));
        if self.links.is_empty() {
            EventPayload::FileDropAt {
                uris: self.uris,
                page_position,
                modifiers,
            }
        } else {
            EventPayload::FileContents(Box::new(
                FileContents::new(Vec::new(), Vec::new(), Some(page_position))
                    .with_uris(self.uris)
                    .with_links(self.links)
                    .with_modifiers(modifiers),
            ))
        }
    }
}

/// What a view takes of a drag.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Takes {
    /// Files and web links ([`EventKind::FileDrop`]).
    files: bool,
    /// Text ([`EventKind::TextDrop`]).
    text: bool,
}

#[derive(Default)]
struct Destinations {
    /// The views that take drops, by id (a table that follows the views
    /// alive, not every id made).
    enabled: nsh_core::id_table::IdTable<Takes>,
    files: usize,
    text: usize,
}

impl Destinations {
    fn get(&self, id: NodeId) -> Takes {
        self.enabled.get(id as usize).copied().unwrap_or_default()
    }

    fn set(&mut self, id: NodeId, takes: Takes) {
        let before = self.get(id);
        self.files = self.files + usize::from(takes.files) - usize::from(before.files);
        self.text = self.text + usize::from(takes.text) - usize::from(before.text);
        if takes == Takes::default() {
            self.enabled.remove(id as usize);
        } else {
            self.enabled.insert(id as usize, takes);
        }
    }
}

pub(crate) fn events_changed(surface: &Rc<Surface>, view: &NshView) {
    let takes = {
        let events = &view.state().events;
        Takes {
            files: events.contains(EventKind::FileDrop),
            text: events.contains(EventKind::TextDrop),
        }
    };
    destination_changed(surface, view.id(), takes);
}

pub(crate) fn deleted(surface: &Rc<Surface>, id: NodeId) {
    destination_changed(surface, id, Takes::default());
}

#[inline]
fn destination_changed(surface: &Rc<Surface>, id: NodeId, takes: Takes) {
    // Most views take nothing and are not listed.
    let same = match surface
        .file_drop
        .destinations
        .borrow()
        .enabled
        .get(id as usize)
    {
        None => !(takes.files | takes.text),
        Some(before) => *before == takes,
    };
    if !same {
        set_destination(surface, id, takes);
    }
}

#[cold]
fn set_destination(surface: &Rc<Surface>, id: NodeId, takes: Takes) {
    let (before, files, text) = {
        let mut destinations = surface.file_drop.destinations.borrow_mut();
        let before = destinations.get(id);
        destinations.set(id, takes);
        (before, destinations.files, destinations.text)
    };
    let holds = |target: &RefCell<Option<NshView>>| {
        target.borrow().as_ref().is_some_and(|view| view.id() == id)
    };
    if before.files != takes.files {
        match (takes.files, files) {
            (true, 1) => install(surface),
            (false, 0) => remove_controllers(surface),
            _ => {}
        }
        if !takes.files && holds(&surface.file_drop.target) {
            set_target(surface, None);
        }
    }
    if before.text != takes.text {
        match (takes.text, text) {
            (true, 1) => {
                attach_text_to(surface, &surface.root);
                for (_, root) in crate::window::roots(surface) {
                    attach_text_to(surface, &root);
                }
            }
            (false, 0) => remove_text_controllers(surface),
            _ => {}
        }
        if !takes.text && holds(&surface.file_drop.text.target) {
            set_text_target(surface, None);
        }
    }
}

/// Attaches a file-drop controller to a window's root view when any view in the
/// surface listens to `onFileDrop`, and a text-drop one when any takes text.
pub(crate) fn attach(surface: &Rc<Surface>, root: &NshView) {
    if surface.file_drop.destinations.borrow().files != 0 {
        attach_to(surface, root);
    }
    if surface.file_drop.destinations.borrow().text != 0 {
        attach_text_to(surface, root);
    }
}

fn install(surface: &Rc<Surface>) {
    attach_to(surface, &surface.root);
    for (_, root) in crate::window::roots(surface) {
        attach_to(surface, &root);
    }
}

fn attach_to(surface: &Rc<Surface>, root: &NshView) {
    let mut controllers = surface.file_drop.controllers.borrow_mut();
    controllers.retain(|(r, _)| r.upgrade().is_some());
    if controllers
        .iter()
        .any(|(r, _)| r.upgrade().as_ref() == Some(root))
    {
        return;
    }
    register_moz_url();
    // Wayland compositors may pre-select Move for a file-manager drag before
    // we answer; a Copy-only target then never matches and GTK rejects the
    // whole drag. Take both and prefer Copy (see `action`).
    // FileList comes first so drags offering both `text/uri-list` and
    // `text/x-moz-url` keep using FileList; Chromium anchor drags offer only
    // `text/x-moz-url` (never `text/plain`).
    let controller = gtk::DropTarget::new(
        glib::Type::INVALID,
        gdk::DragAction::COPY | gdk::DragAction::MOVE,
    );
    controller.set_types(&[gdk::FileList::static_type(), MozUrl::static_type()]);
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    controller.set_preload(true);
    let weak = Rc::downgrade(surface);
    let weak_root = root.downgrade();
    controller.connect_enter(move |controller, x, y| {
        let (Some(surface), Some(root)) = (weak.upgrade(), weak_root.upgrade()) else {
            return gdk::DragAction::empty();
        };
        *surface.file_drop.dropped.borrow_mut() = controller.value().as_ref().map(split_value);
        action(update(&surface, &root, x, y), offered(controller))
    });
    // Preloading is asynchronous: report a stationary drag as soon as its
    // list arrives. Leave/reset clears position; an old controller must
    // also not deliver into a replacement app's new drag.
    let weak = Rc::downgrade(surface);
    controller.connect_value_notify(move |controller| {
        if let Some(surface) = weak.upgrade() {
            preloaded(&surface, controller, controller.value());
        }
    });
    let weak = Rc::downgrade(surface);
    let weak_root = root.downgrade();
    controller.connect_motion(move |controller, x, y| {
        let (Some(surface), Some(root)) = (weak.upgrade(), weak_root.upgrade()) else {
            return gdk::DragAction::empty();
        };
        action(update(&surface, &root, x, y), offered(controller))
    });
    let weak = Rc::downgrade(surface);
    controller.connect_leave(move |_| {
        if let Some(surface) = weak.upgrade() {
            clear(&surface);
        }
    });
    let weak = Rc::downgrade(surface);
    let weak_root = root.downgrade();
    controller.connect_drop(move |_, value, x, y| {
        let (Some(surface), Some(root)) = (weak.upgrade(), weak_root.upgrade()) else {
            return false;
        };
        let dropped = split_value(value);
        let modifiers = held(&root);
        drop_in(&surface, &root, x as f32, y as f32, modifiers, dropped)
    });
    root.add_controller(controller.clone());
    controllers.push((root.downgrade(), controller));
    drop(controllers);
    raise_text_controller(surface, root);
}

/// Moves the drag to `x`, `y` in `root`: whether a view there takes drops.
/// Negotiation accepts while the list is loading and refuses once a preloaded
/// list has neither local files nor web links; entry always carries items.
fn update(surface: &Rc<Surface>, root: &NshView, x: f64, y: f64) -> bool {
    *surface.file_drop.position.borrow_mut() = Some((root.downgrade(), x, y));
    let target = input::file_drop_target_in(root, x as f32, y as f32);
    let (accepts, ready) = match surface.file_drop.dropped.borrow().as_ref() {
        None => (target.is_some(), false),
        Some(dropped) => {
            let has_items = !dropped.is_empty();
            (target.is_some() && has_items, has_items)
        }
    };
    set_target(surface, if ready { target } else { None });
    if hears_over(surface) {
        watch_keys(surface, root);
        over(surface, root, x as f32, y as f32, held(root));
    }
    accepts
}

/// The keyboard whose modifier keys a drag over `root` is held with. A drag
/// event carries none.
fn keyboard(root: &NshView) -> Option<gdk::Device> {
    root.display().default_seat()?.keyboard()
}

/// The modifier keys held now, as far as GDK knows: on Wayland a client
/// without the keyboard focus hears none, and GDK keeps the ones it last
/// heard (Super held to move the focus to the file manager, say), so without
/// the focus there are none.
fn held(root: &NshView) -> Modifiers {
    let display = root.display();
    if display.type_().name() == "GdkWaylandDisplay" && !has_keyboard_focus() {
        return Modifiers::default();
    }
    keyboard(root).map_or_else(Modifiers::default, |keyboard| {
        input::modifiers(keyboard.modifier_state())
    })
}

/// Whether a window of this process has the keyboard focus.
fn has_keyboard_focus() -> bool {
    gtk::Window::list_toplevels().iter().any(|w| {
        w.downcast_ref::<gtk::Window>()
            .is_some_and(|w| w.is_active())
    })
}

fn hears_over(surface: &Surface) -> bool {
    surface
        .file_drop
        .target
        .borrow()
        .as_ref()
        .is_some_and(|view| view.state().events.contains(EventKind::FileDragOver))
}

/// Tells the drag's target of the modifier keys as they change, until the
/// drag is over ([`clear`]).
fn watch_keys(surface: &Rc<Surface>, root: &NshView) {
    let mut keys = surface.file_drop.keys.borrow_mut();
    if keys.is_some() {
        return;
    }
    let Some(keyboard) = keyboard(root) else {
        return;
    };
    let weak = Rc::downgrade(surface);
    let handler = keyboard.connect_modifier_state_notify(move |_| {
        let Some(surface) = weak.upgrade() else {
            return;
        };
        let at = surface.file_drop.position.borrow().clone();
        if let Some((root, x, y)) = at
            && let Some(root) = root.upgrade()
        {
            over(&surface, &root, x as f32, y as f32, held(&root));
        }
    });
    *keys = Some((keyboard, handler));
}

/// `onFileDragOver` of the drag's target, if it listens, with the drag at
/// `(x, y)` in `root`: when it moved in the view or a modifier key
/// changed since the last one.
fn over(surface: &Surface, root: &NshView, x: f32, y: f32, modifiers: Modifiers) {
    let target = surface.file_drop.target.borrow().clone();
    let Some(view) = target.filter(|v| v.state().events.contains(EventKind::FileDragOver)) else {
        return;
    };
    // GDK does not say which button holds a drag: a drag is the primary's.
    let event = input::mouse_at(root, &view, (x, y), modifiers, Some(MouseButton::Left));
    if nsh_core::input::file_drag_moved(&surface.file_drop.over, event) {
        emit(
            surface,
            view.id(),
            EventKind::FileDragOver,
            EventPayload::Mouse(event),
        );
    }
}

fn offered(controller: &gtk::DropTarget) -> gdk::DragAction {
    controller
        .current_drop()
        .map_or(gdk::DragAction::COPY, |drop| drop.actions())
}

/// The action to answer with: Copy whenever the drag allows it, so the source
/// keeps its files. Move only when the compositor already chose it; answering
/// Copy and Move then lets it renegotiate to Copy.
fn action(accepts: bool, offered: gdk::DragAction) -> gdk::DragAction {
    if !accepts {
        gdk::DragAction::empty()
    } else if offered.contains(gdk::DragAction::COPY) {
        gdk::DragAction::COPY
    } else if offered.contains(gdk::DragAction::MOVE) {
        gdk::DragAction::MOVE
    } else {
        gdk::DragAction::empty()
    }
}

fn emit(surface: &Surface, id: NodeId, kind: EventKind, payload: EventPayload) {
    #[cfg(test)]
    surface
        .file_drop
        .sent
        .borrow_mut()
        .push((id, kind, payload.clone()));
    surface.event(id, kind, payload);
}

fn set_target(surface: &Surface, target: Option<NshView>) {
    let mut current = surface.file_drop.target.borrow_mut();
    if current.as_ref().map(NshView::id) == target.as_ref().map(NshView::id) {
        return;
    }
    surface.file_drop.over.set(None);
    if let Some(previous) = current.take()
        && previous.state().events.contains(EventKind::FileDragLeave)
    {
        emit(
            surface,
            previous.id(),
            EventKind::FileDragLeave,
            EventPayload::None,
        );
    }
    if let Some(next) = &target
        && next.state().events.contains(EventKind::FileDragEnter)
        && let Some(payload) = surface
            .file_drop
            .dropped
            .borrow()
            .as_ref()
            .filter(|dropped| !dropped.is_empty())
            .map(Dropped::enter_payload)
    {
        emit(surface, next.id(), EventKind::FileDragEnter, payload);
    }
    *current = target;
}

fn preloaded(surface: &Rc<Surface>, controller: &gtk::DropTarget, value: Option<gtk::glib::Value>) {
    let active = surface
        .file_drop
        .controllers
        .borrow()
        .iter()
        .any(|(_, c)| c == controller);
    let pos = surface.file_drop.position.borrow().clone();
    if active
        && let Some((weak_root, x, y)) = pos
        && let Some(root) = weak_root.upgrade()
    {
        *surface.file_drop.dropped.borrow_mut() = value.as_ref().map(split_value);
        update(surface, &root, x, y);
    }
}

fn split_value(value: &gtk::glib::Value) -> Dropped {
    let mut dropped = Dropped::default();
    if let Ok(files) = value.get::<gdk::FileList>() {
        for file in files.files() {
            classify_file_entry(
                file.uri().to_string(),
                file.path().is_some_and(|path| path.is_absolute()),
                &mut dropped,
            );
        }
    } else if let Ok(moz) = value.get::<&MozUrl>() {
        let local = is_file_url(&moz.0)
            && gtk::gio::File::for_uri(&moz.0)
                .path()
                .is_some_and(|path| path.is_absolute());
        classify_file_entry(moz.0.clone(), local, &mut dropped);
    }
    dropped
}

fn classify_file_entry(uri: String, has_absolute_path: bool, dropped: &mut Dropped) {
    if let Some(link) = nsh_core::platform::web_link(&uri) {
        dropped.links.push(link);
    } else if has_absolute_path {
        dropped.uris.push(uri);
    }
}

fn clear(surface: &Surface) {
    if let Some((keyboard, handler)) = surface.file_drop.keys.take() {
        keyboard.disconnect(handler);
    }
    *surface.file_drop.position.borrow_mut() = None;
    *surface.file_drop.dropped.borrow_mut() = None;
    set_target(surface, None);
}

fn remove_controllers(surface: &Surface) {
    clear(surface);
    for (root, controller) in surface.file_drop.controllers.borrow_mut().drain(..) {
        if let Some(root) = root.upgrade() {
            root.remove_controller(&controller);
        }
    }
    set_target(surface, None);
}

pub(crate) fn reset(surface: &Surface) {
    remove_controllers(surface);
    remove_text_controllers(surface);
    *surface.file_drop.destinations.borrow_mut() = Destinations::default();
}

/// The plain text a drag offers, by preference. GDK names X11's text targets
/// by these too.
const TEXT_MIMES: [&str; 2] = ["text/plain;charset=utf-8", "text/plain"];
const HTML_MIME: &str = "text/html";
/// The most read of a drag's text or HTML, as of a dropped file: another app
/// writes it.
const TEXT_MAX_BYTES: usize = nsh_core::picker::MAX_PICKED_FILE_BYTES as usize;

/// Drags of text ([`EventKind::TextDrop`]). They have a controller of their
/// own: a [`gtk::DropTarget`] reads one type of a drag, and text comes with
/// its HTML.
#[derive(Default)]
struct TextState {
    /// The view the drag is over, which hears where it is
    /// ([`EventKind::FileDragOver`]) if it listens.
    target: RefCell<Option<NshView>>,
    over: Cell<Option<MouseEvent>>,
    controllers: RefCell<Vec<(glib::WeakRef<NshView>, gtk::DropTargetAsync)>>,
}

/// What a drag with text in it offers beside the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextOffer {
    Text,
    /// A web link too: a view around the point that takes links gets it.
    Link,
}

/// Whether a drag of `formats` can be taken as text. A file manager offers
/// its files' paths as text too: a list of files is none, unless a browser
/// names a link with it.
fn text_offer(formats: &gdk::ContentFormats) -> Option<TextOffer> {
    let has = |mime: &str| formats.contain_mime_type(mime);
    if !TEXT_MIMES.iter().any(|mime| has(mime)) && !has(HTML_MIME) {
        return None;
    }
    if has(MOZ_URL_MIME) {
        return Some(TextOffer::Link);
    }
    let files = formats
        .clone()
        .union_deserialize_types()
        .contains_type(gdk::FileList::static_type());
    (!files).then_some(TextOffer::Text)
}

fn attach_text_to(surface: &Rc<Surface>, root: &NshView) {
    let mut controllers = surface.file_drop.text.controllers.borrow_mut();
    controllers.retain(|(r, _)| r.upgrade().is_some());
    if controllers
        .iter()
        .any(|(r, _)| r.upgrade().as_ref() == Some(root))
    {
        return;
    }
    let controller = gtk::DropTargetAsync::new(
        None,
        // Both, as for files: a compositor may have chosen Move already.
        gdk::DragAction::COPY | gdk::DragAction::MOVE,
    );
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    controller.connect_accept(|_, drop| text_offer(&drop.formats()).is_some());
    let moved = {
        let weak = Rc::downgrade(surface);
        let weak_root = root.downgrade();
        move |_: &gtk::DropTargetAsync, drop: &gdk::Drop, x: f64, y: f64| {
            let (Some(surface), Some(root)) = (weak.upgrade(), weak_root.upgrade()) else {
                return gdk::DragAction::empty();
            };
            let Some(offer) = text_offer(&drop.formats()) else {
                return gdk::DragAction::empty();
            };
            action(
                text_over(&surface, &root, x as f32, y as f32, offer),
                drop.actions(),
            )
        }
    };
    controller.connect_drag_enter(moved.clone());
    controller.connect_drag_motion(moved);
    let weak = Rc::downgrade(surface);
    controller.connect_drag_leave(move |_, _| {
        if let Some(surface) = weak.upgrade() {
            set_text_target(&surface, None);
        }
    });
    let weak = Rc::downgrade(surface);
    let weak_root = root.downgrade();
    controller.connect_drop(move |_, drop, x, y| {
        let (Some(surface), Some(root)) = (weak.upgrade(), weak_root.upgrade()) else {
            return false;
        };
        set_text_target(&surface, None);
        let (x, y) = (x as f32, y as f32);
        let Some(view) =
            text_offer(&drop.formats()).and_then(|offer| text_target_in(&root, x, y, offer))
        else {
            return false;
        };
        let action = action(true, drop.actions());
        if action.is_empty() {
            return false;
        }
        let (weak, view, drop) = (Rc::downgrade(&surface), view.downgrade(), drop.clone());
        glib::spawn_future_local(async move {
            let html = read_drop_text(&drop, &[HTML_MIME])
                .await
                .unwrap_or_default();
            let text = read_drop_text(&drop, &TEXT_MIMES).await.unwrap_or_default();
            let taken = match (weak.upgrade(), view.upgrade()) {
                (Some(surface), Some(view)) => deliver_text(&surface, &view, text, html, x, y),
                _ => false,
            };
            drop.finish(text_outcome(taken, action));
        });
        true
    });
    root.add_controller(controller.clone());
    controllers.push((root.downgrade(), controller));
}

/// The action a drop of text ends with. Never Move, which has the source
/// delete its text: the view may have put none of it in, as a read-only
/// editor does. No action tells the source to keep it.
fn text_outcome(taken: bool, action: gdk::DragAction) -> gdk::DragAction {
    if taken && action == gdk::DragAction::COPY {
        action
    } else {
        gdk::DragAction::empty()
    }
}

/// Puts `root`'s text controller before its file controller. GTK asks the one
/// added last first, and a [`gtk::DropTarget`] ends every drop of its formats,
/// taken or not: a link for the text of a view would be lost. The text
/// controller passes on what it does not take.
fn raise_text_controller(surface: &Surface, root: &NshView) {
    let text = &surface.file_drop.text;
    let controller = text
        .controllers
        .borrow()
        .iter()
        .find(|(r, _)| r.upgrade().as_ref() == Some(root))
        .map(|(_, controller)| controller.clone());
    if let Some(controller) = controller {
        set_text_target(surface, None);
        root.remove_controller(&controller);
        root.add_controller(controller);
    }
}

/// The closest view around `(x, y)` in `root` that takes dropped text. A
/// text input on the way keeps the drag, which GTK's own text widget takes,
/// and a link goes to a view that takes links, where there is one.
fn text_target_in(root: &NshView, x: f32, y: f32, offer: TextOffer) -> Option<NshView> {
    if offer == TextOffer::Link && input::file_drop_target_in(root, x, y).is_some() {
        return None;
    }
    input::text_drop_target_in(root, x, y)
}

/// Moves a drag of text to `(x, y)` in `root`: whether a view there takes it.
fn text_over(surface: &Surface, root: &NshView, x: f32, y: f32, offer: TextOffer) -> bool {
    let target = text_target_in(root, x, y, offer);
    set_text_target(surface, target.clone());
    let Some(view) = target else {
        return false;
    };
    if view.state().events.contains(EventKind::FileDragOver) {
        let event = input::mouse_at(root, &view, (x, y), held(root), Some(MouseButton::Left));
        if nsh_core::input::file_drag_moved(&surface.file_drop.text.over, event) {
            emit(
                surface,
                view.id(),
                EventKind::FileDragOver,
                EventPayload::Mouse(event),
            );
        }
    }
    true
}

fn set_text_target(surface: &Surface, target: Option<NshView>) {
    let text = &surface.file_drop.text;
    if text.target.borrow().as_ref().map(NshView::id) == target.as_ref().map(NshView::id) {
        return;
    }
    text.over.set(None);
    let previous = text.target.replace(target);
    if let Some(previous) = previous
        && previous.state().events.contains(EventKind::FileDragLeave)
    {
        emit(
            surface,
            previous.id(),
            EventKind::FileDragLeave,
            EventPayload::None,
        );
    }
}

/// Hands the text of a drop at `(x, y)` to `view`, unless the view went away
/// or stopped listening while the source wrote it.
fn deliver_text(
    surface: &Surface,
    view: &NshView,
    text: String,
    html: String,
    x: f32,
    y: f32,
) -> bool {
    let listens = surface.file_drop.destinations.borrow().get(view.id()).text
        && view.state().events.contains(EventKind::TextDrop);
    if !listens || (text.is_empty() && html.is_empty()) {
        return false;
    }
    let at = nsh_core::prelude::point(nsh_core::Points(x), nsh_core::Points(y));
    emit(
        surface,
        view.id(),
        EventKind::TextDrop,
        EventPayload::TextDrop(Box::new(nsh_core::TextDrop::new(text, html, at))),
    );
    true
}

/// What `drop` holds of the first of `mimes` it offers, as text.
async fn read_drop_text(drop: &gdk::Drop, mimes: &[&str]) -> Option<String> {
    let formats = drop.formats();
    if !mimes.iter().any(|mime| formats.contain_mime_type(mime)) {
        return None;
    }
    let (stream, _) = drop
        .read_future(mimes, glib::Priority::DEFAULT)
        .await
        .ok()?;
    let bytes = read_limited(&stream, TEXT_MAX_BYTES).await?;
    Some(crate::system::decode_html(&bytes))
}

/// All of `stream`, or `None` when it fails or holds more than `limit`.
async fn read_limited(stream: &gtk::gio::InputStream, limit: usize) -> Option<Vec<u8>> {
    let mut all = Vec::new();
    loop {
        let chunk = stream
            .read_bytes_future(64 * 1024, glib::Priority::DEFAULT)
            .await
            .ok()?;
        if chunk.is_empty() {
            return Some(all);
        }
        if all.len() + chunk.len() > limit {
            log::warn!("linux: dropped text is not read: past {limit} bytes");
            return None;
        }
        all.extend_from_slice(&chunk);
    }
}

fn remove_text_controllers(surface: &Surface) {
    for (root, controller) in surface.file_drop.text.controllers.borrow_mut().drain(..) {
        if let Some(root) = root.upgrade() {
            root.remove_controller(&controller);
        }
    }
    set_text_target(surface, None);
}

#[cfg(any(feature = "dev", test))]
pub(crate) fn drop_uris(
    surface: &Surface,
    x: f32,
    y: f32,
    uris: Vec<String>,
) -> Result<(), String> {
    let dropped = split_dropped(uris)?;
    let root = input::event_root(surface);
    if drop_in(surface, &root, x, y, Modifiers::default(), dropped) {
        Ok(())
    } else {
        Err("no view there listens to `onFileDrop`".into())
    }
}

#[cfg(any(feature = "dev", test))]
fn split_dropped(uris: Vec<String>) -> Result<Dropped, String> {
    let (uris, links) = nsh_core::platform::split_dropped_urls(uris)?;
    Ok(Dropped { uris, links })
}

fn drop_in(
    surface: &Surface,
    root: &NshView,
    x: f32,
    y: f32,
    modifiers: Modifiers,
    dropped: Dropped,
) -> bool {
    let Some(destination) = input::file_drop_target_in(root, x, y) else {
        clear(surface);
        return false;
    };
    if dropped.is_empty() {
        clear(surface);
        return false;
    }
    *surface.file_drop.dropped.borrow_mut() = Some(dropped.clone());
    set_target(surface, Some(destination.clone()));
    emit(
        surface,
        destination.id(),
        EventKind::FileDrop,
        dropped.drop_payload(x, y, modifiers),
    );
    clear(surface);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gtk_test;

    fn listening_surface() -> (Rc<Surface>, gtk::DropTarget) {
        let surface = gtk_test::surface();
        surface.root.state_mut().frame = gtk_test::frame(0.0, 0.0, 100.0, 100.0);
        surface
            .root
            .state_mut()
            .events
            .set(EventKind::FileDrop, true);
        surface
            .root
            .state_mut()
            .events
            .set(EventKind::FileDragEnter, true);
        install(&surface);
        let controller = surface.file_drop.controllers.borrow()[0].1.clone();
        (surface, controller)
    }

    #[test]
    fn a_resting_drag_tells_only_its_key_changes() {
        gtk_test::run(|| {
            let (surface, controller) = listening_surface();
            surface
                .root
                .state_mut()
                .events
                .set(EventKind::FileDragOver, true);
            let files =
                gdk::FileList::from_array(&[gtk::gio::File::for_path("/tmp/a.txt")]).to_value();
            // Nothing before the files are known: entry comes first.
            assert!(update(&surface, &surface.root, 10.0, 20.0));
            assert!(surface.file_drop.sent.borrow().is_empty());
            preloaded(&surface, &controller, Some(files.clone()));
            assert!(update(&surface, &surface.root, 10.0, 20.0));
            assert!(surface.file_drop.keys.borrow().is_some());
            let ctrl = Modifiers {
                ctrl: true,
                ..Modifiers::default()
            };
            over(&surface, &surface.root, 10.0, 20.0, ctrl);
            over(&surface, &surface.root, 10.0, 20.0, ctrl);
            over(&surface, &surface.root, 11.0, 20.0, ctrl);
            assert!(drop_in(
                &surface,
                &surface.root,
                11.0,
                20.0,
                ctrl,
                split_value(&files),
            ));
            assert!(surface.file_drop.keys.borrow().is_none());
            let heard: Vec<_> = surface
                .file_drop
                .sent
                .take()
                .into_iter()
                .map(|(_, kind, payload)| match payload {
                    EventPayload::Mouse(e) => (kind, Some((e.page_position.x.0, e.modifiers.ctrl))),
                    EventPayload::FileDropAt {
                        page_position,
                        modifiers,
                        ..
                    } => (kind, Some((page_position.x.0, modifiers.ctrl))),
                    _ => (kind, None),
                })
                .collect();
            assert_eq!(
                heard,
                [
                    (EventKind::FileDragEnter, None),
                    (EventKind::FileDragOver, Some((10.0, false))),
                    (EventKind::FileDragOver, Some((10.0, true))),
                    (EventKind::FileDragOver, Some((11.0, true))),
                    (EventKind::FileDrop, Some((11.0, true))),
                ]
            );
            reset(&surface);
        });
    }

    /// Keys held as the focus left stay in GDK's state on Wayland, where
    /// their release goes to another client.
    #[test]
    #[ignore = "requires sway and wtype"]
    fn keys_of_a_lost_focus_are_not_held_on_wayland() {
        const NAME: &str = "file_drop::tests::keys_of_a_lost_focus_are_not_held_on_wayland";
        if let Some(log) = gtk_test::in_sway(NAME) {
            assert!(log.contains("[checked]"), "{log}");
            return;
        }
        gtk::init().expect("a Wayland display");
        let surface = gtk_test::surface();
        let window = gtk_test::show(&surface);
        // The seat has a keyboard, and so a focus, while wtype runs.
        let mut keys = std::process::Command::new("wtype")
            .args(["-M", "ctrl", "-s", "3000", "-m", "ctrl"])
            .spawn()
            .expect("wtype runs");
        assert!(gtk_test::wait_until(|| held(&surface.root).ctrl));
        assert!(window.is_active());
        let left = std::process::Command::new("swaymsg")
            .args(["workspace", "elsewhere"])
            .status();
        assert!(left.is_ok_and(|s| s.success()));
        assert!(gtk_test::wait_until(|| !window.is_active()));
        assert_eq!(held(&surface.root), Modifiers::default());
        let _ = keys.wait();
        eprintln!("[checked]");
    }

    #[test]
    fn preload_finishes_a_stationary_drag_but_not_a_left_or_reset_drag() {
        gtk_test::run(|| {
            let (surface, controller) = listening_surface();
            let files = gdk::FileList::from_array(&[
                gtk::gio::File::for_path("/tmp/a b.png"),
                gtk::gio::File::for_uri("https://example.com/remote.png"),
            ])
            .to_value();
            assert!(update(&surface, &surface.root, 10.0, 10.0));
            assert!(surface.file_drop.target.borrow().is_none());
            preloaded(&surface, &controller, Some(files.clone()));
            assert_eq!(
                surface.file_drop.target.borrow().as_ref().map(NshView::id),
                Some(nsh_core::ROOT_ID)
            );
            assert_eq!(
                surface.file_drop.dropped.borrow().as_ref(),
                Some(&Dropped {
                    uris: vec!["file:///tmp/a%20b.png".into()],
                    links: vec!["https://example.com/remote.png".into()],
                })
            );
            assert_eq!(
                *surface.file_drop.sent.borrow(),
                [(
                    nsh_core::ROOT_ID,
                    EventKind::FileDragEnter,
                    EventPayload::FileContents(Box::new(
                        FileContents::new(Vec::new(), Vec::new(), None)
                            .with_uris(vec!["file:///tmp/a%20b.png".into()])
                            .with_links(vec!["https://example.com/remote.png".into()]),
                    )),
                )]
            );
            clear(&surface);
            preloaded(&surface, &controller, Some(files.clone()));
            assert!(surface.file_drop.target.borrow().is_none());
            assert!(surface.file_drop.dropped.borrow().is_none());
            update(&surface, &surface.root, 10.0, 10.0);
            reset(&surface);
            preloaded(&surface, &controller, Some(files.clone()));
            assert!(surface.file_drop.dropped.borrow().is_none());
            // A new app may already be dragging when the old controller notifies.
            install(&surface);
            update(&surface, &surface.root, 10.0, 10.0);
            preloaded(&surface, &controller, Some(files));
            assert!(surface.file_drop.target.borrow().is_none());
            assert!(surface.file_drop.dropped.borrow().is_none());
            reset(&surface);
        });
    }

    #[test]
    fn link_only_drag_is_accepted_and_delivered_as_file_contents() {
        gtk_test::run(|| {
            let (surface, controller) = listening_surface();
            surface
                .root
                .state_mut()
                .events
                .set(EventKind::FileDragLeave, true);
            let files = gdk::FileList::from_array(&[gtk::gio::File::for_uri(
                "https://Example.COM/article",
            )])
            .to_value();

            assert!(update(&surface, &surface.root, 20.0, 30.0));
            assert!(surface.file_drop.target.borrow().is_none());
            preloaded(&surface, &controller, Some(files.clone()));
            assert_eq!(
                surface.file_drop.target.borrow().as_ref().map(NshView::id),
                Some(nsh_core::ROOT_ID)
            );
            assert!(update(&surface, &surface.root, 20.0, 30.0));
            assert_eq!(
                action(true, gdk::DragAction::COPY | gdk::DragAction::LINK),
                gdk::DragAction::COPY
            );
            assert!(drop_in(
                &surface,
                &surface.root,
                20.0,
                30.0,
                Modifiers::default(),
                split_value(&files),
            ));
            assert_eq!(
                *surface.file_drop.sent.borrow(),
                [
                    (
                        nsh_core::ROOT_ID,
                        EventKind::FileDragEnter,
                        EventPayload::FileContents(Box::new(
                            FileContents::new(Vec::new(), Vec::new(), None)
                                .with_links(vec!["https://example.com/article".into()]),
                        )),
                    ),
                    (
                        nsh_core::ROOT_ID,
                        EventKind::FileDrop,
                        EventPayload::FileContents(Box::new(
                            FileContents::new(
                                Vec::new(),
                                Vec::new(),
                                Some(nsh_core::prelude::point(
                                    nsh_core::Points(20.0),
                                    nsh_core::Points(30.0),
                                )),
                            )
                            .with_links(vec!["https://example.com/article".into()]),
                        )),
                    ),
                    (
                        nsh_core::ROOT_ID,
                        EventKind::FileDragLeave,
                        EventPayload::None,
                    ),
                ]
            );
            assert!(surface.file_drop.target.borrow().is_none());
            assert!(surface.file_drop.dropped.borrow().is_none());
            reset(&surface);
        });
    }

    #[test]
    fn mixed_files_and_links_keep_each_fields_order_and_drop_other_schemes() {
        gtk_test::run(|| {
            let (surface, controller) = listening_surface();
            let files = gdk::FileList::from_array(&[
                gtk::gio::File::for_path("/tmp/report.pdf"),
                gtk::gio::File::for_uri("https://alpha.example/one"),
                gtk::gio::File::for_uri("ftp://files.example/archive.tar.gz"),
                gtk::gio::File::for_path("/tmp/photo.jpg"),
                gtk::gio::File::for_uri("javascript:alert(1)"),
                gtk::gio::File::for_uri("http://beta.example/two"),
            ])
            .to_value();

            let expected_uris = vec![
                "file:///tmp/report.pdf".to_owned(),
                "file:///tmp/photo.jpg".to_owned(),
            ];
            let expected_links = vec![
                "https://alpha.example/one".to_owned(),
                "http://beta.example/two".to_owned(),
            ];

            assert!(update(&surface, &surface.root, 12.0, 34.0));
            preloaded(&surface, &controller, Some(files.clone()));
            assert_eq!(
                surface.file_drop.dropped.borrow().as_ref(),
                Some(&Dropped {
                    uris: expected_uris.clone(),
                    links: expected_links.clone(),
                })
            );
            assert!(drop_in(
                &surface,
                &surface.root,
                12.0,
                34.0,
                Modifiers::default(),
                split_value(&files),
            ));
            assert_eq!(
                *surface.file_drop.sent.borrow(),
                [
                    (
                        nsh_core::ROOT_ID,
                        EventKind::FileDragEnter,
                        EventPayload::FileContents(Box::new(
                            FileContents::new(Vec::new(), Vec::new(), None)
                                .with_uris(expected_uris.clone())
                                .with_links(expected_links.clone()),
                        )),
                    ),
                    (
                        nsh_core::ROOT_ID,
                        EventKind::FileDrop,
                        EventPayload::FileContents(Box::new(
                            FileContents::new(
                                Vec::new(),
                                Vec::new(),
                                Some(nsh_core::prelude::point(
                                    nsh_core::Points(12.0),
                                    nsh_core::Points(34.0),
                                )),
                            )
                            .with_uris(expected_uris)
                            .with_links(expected_links),
                        )),
                    ),
                ]
            );
            reset(&surface);
        });
    }

    #[test]
    fn drag_with_only_unacceptable_schemes_is_refused() {
        gtk_test::run(|| {
            let (surface, controller) = listening_surface();
            let files = gdk::FileList::from_array(&[
                gtk::gio::File::for_uri("ftp://example.com/archive.zip"),
                gtk::gio::File::for_uri("javascript:alert(1)"),
            ])
            .to_value();

            assert!(update(&surface, &surface.root, 10.0, 10.0));
            preloaded(&surface, &controller, Some(files.clone()));
            assert!(surface.file_drop.target.borrow().is_none());
            assert!(!update(&surface, &surface.root, 10.0, 10.0));
            assert!(!drop_in(
                &surface,
                &surface.root,
                10.0,
                10.0,
                Modifiers::default(),
                split_value(&files),
            ));
            assert!(surface.file_drop.sent.borrow().is_empty());
            reset(&surface);
        });
    }

    #[test]
    fn decode_moz_url_handles_utf16_with_and_without_bom_title_and_rejects_other_schemes() {
        let utf16le =
            |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_le_bytes).collect() };
        let utf16be =
            |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_be_bytes).collect() };

        assert_eq!(
            decode_moz_url(&utf16le("https://Example.COM/page?a=1\nExample Page")).as_deref(),
            Some("https://example.com/page?a=1")
        );

        let mut with_le_bom = vec![0xFF, 0xFE];
        with_le_bom.extend(utf16le("http://example.org/docs\r\nDocs"));
        assert_eq!(
            decode_moz_url(&with_le_bom).as_deref(),
            Some("http://example.org/docs")
        );

        let mut with_be_bom = vec![0xFE, 0xFF];
        with_be_bom.extend(utf16be("https://example.com/be\nTitle"));
        assert_eq!(
            decode_moz_url(&with_be_bom).as_deref(),
            Some("https://example.com/be")
        );

        assert_eq!(
            decode_moz_url(&utf16le("https://example.com/nul\0")).as_deref(),
            Some("https://example.com/nul")
        );

        assert_eq!(
            decode_moz_url(&utf16le("file:///tmp/a%20b.obj\nLocal")).as_deref(),
            Some("file:///tmp/a%20b.obj")
        );

        for rejected in [
            "javascript:alert(1)\nBookmarklet",
            "ftp://example.com/a.zip\nArchive",
        ] {
            assert_eq!(decode_moz_url(&utf16le(rejected)), None, "{rejected}");
        }

        assert_eq!(decode_moz_url(&[]), None);
        assert_eq!(decode_moz_url(b"https://example.com"), None);
        assert_eq!(decode_moz_url(&[0x00, 0xD8]), None);
    }

    #[test]
    fn moz_url_boxed_value_and_drop_target_formats_follow_priority_and_reject_plain_text() {
        gtk_test::run(|| {
            let (surface, controller) = listening_surface();

            assert_eq!(
                controller.types().as_slice(),
                [gdk::FileList::static_type(), MozUrl::static_type()]
            );
            let target_formats = controller.formats().expect("drop target formats");
            let match_for = |mimes: &[&str]| {
                let offered = gdk::ContentFormats::new(mimes).union_deserialize_types();
                target_formats.match_type(&offered)
            };
            assert_eq!(
                match_for(&["text/uri-list", MOZ_URL_MIME, "text/plain"]),
                gdk::FileList::static_type()
            );
            assert_eq!(
                match_for(&[MOZ_URL_MIME, "text/plain", "text/html"]),
                MozUrl::static_type()
            );
            assert_eq!(match_for(&["text/plain", "text/html"]), glib::Type::INVALID);

            let local = MozUrl("file:///tmp/a%20b.obj".into()).to_value();
            assert_eq!(
                split_value(&local),
                Dropped {
                    uris: vec!["file:///tmp/a%20b.obj".into()],
                    links: Vec::new(),
                }
            );

            let valid = MozUrl("https://Example.COM/chrome-link".into()).to_value();
            assert_eq!(
                split_value(&valid),
                Dropped {
                    uris: Vec::new(),
                    links: vec!["https://example.com/chrome-link".into()],
                }
            );
            assert!(update(&surface, &surface.root, 14.0, 28.0));
            preloaded(&surface, &controller, Some(valid.clone()));
            assert_eq!(
                surface.file_drop.target.borrow().as_ref().map(NshView::id),
                Some(nsh_core::ROOT_ID)
            );
            assert!(update(&surface, &surface.root, 14.0, 28.0));
            assert!(drop_in(
                &surface,
                &surface.root,
                14.0,
                28.0,
                Modifiers::default(),
                split_value(&valid),
            ));
            assert_eq!(
                surface.file_drop.sent.take(),
                [
                    (
                        nsh_core::ROOT_ID,
                        EventKind::FileDragEnter,
                        EventPayload::FileContents(Box::new(
                            FileContents::new(Vec::new(), Vec::new(), None)
                                .with_links(vec!["https://example.com/chrome-link".into()]),
                        )),
                    ),
                    (
                        nsh_core::ROOT_ID,
                        EventKind::FileDrop,
                        EventPayload::FileContents(Box::new(
                            FileContents::new(
                                Vec::new(),
                                Vec::new(),
                                Some(nsh_core::prelude::point(
                                    nsh_core::Points(14.0),
                                    nsh_core::Points(28.0),
                                )),
                            )
                            .with_links(vec!["https://example.com/chrome-link".into()]),
                        )),
                    ),
                ]
            );

            let rejected = MozUrl("javascript:alert(1)".into()).to_value();
            assert!(update(&surface, &surface.root, 14.0, 28.0));
            preloaded(&surface, &controller, Some(rejected.clone()));
            assert!(surface.file_drop.target.borrow().is_none());
            assert!(!update(&surface, &surface.root, 14.0, 28.0));
            assert!(!drop_in(
                &surface,
                &surface.root,
                14.0,
                28.0,
                Modifiers::default(),
                split_value(&rejected),
            ));
            assert!(surface.file_drop.sent.borrow().is_empty());
            reset(&surface);
        });
    }

    #[test]
    fn registered_moz_url_deserializer_reads_utf16_stream_into_boxed_value() {
        gtk_test::run(|| {
            register_moz_url();

            let deserialize = |payload: Vec<u8>| -> glib::Value {
                let stream =
                    gtk::gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(payload));
                let result = Rc::new(RefCell::new(None));
                let slot = result.clone();
                gdk::content_deserialize_async(
                    &stream,
                    MOZ_URL_MIME,
                    MozUrl::static_type(),
                    glib::Priority::DEFAULT,
                    gtk::gio::Cancellable::NONE,
                    move |res| {
                        *slot.borrow_mut() = Some(res);
                    },
                );
                assert!(
                    gtk_test::wait_until(|| result.borrow().is_some()),
                    "moz-url deserializer never finished"
                );
                result
                    .borrow_mut()
                    .take()
                    .unwrap()
                    .expect("moz-url deserialization succeeds")
            };

            let mut bytes = vec![0xFF, 0xFE];
            bytes.extend(
                "https://Example.COM/from-stream\nStream Title"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            );
            let value = deserialize(bytes);
            assert_eq!(
                split_value(&value),
                Dropped {
                    uris: Vec::new(),
                    links: vec!["https://example.com/from-stream".into()],
                }
            );

            let bad_bytes: Vec<u8> = "javascript:alert(1)\nBad"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            let bad_value = deserialize(bad_bytes);
            assert!(split_value(&bad_value).is_empty());
        });
    }

    #[test]
    fn gvfs_entries_with_absolute_paths_keep_their_uri_while_web_links_go_to_links() {
        let mut dropped = Dropped::default();
        classify_file_entry("file:///tmp/local.txt".into(), true, &mut dropped);
        classify_file_entry("smb://server/share/doc.pdf".into(), true, &mut dropped);
        classify_file_entry("sftp://host/home/notes.md".into(), true, &mut dropped);
        classify_file_entry(
            "https://example.com/dav/photo.png".into(),
            true,
            &mut dropped,
        );
        classify_file_entry(
            "ftp://example.com/unmounted.zip".into(),
            false,
            &mut dropped,
        );
        classify_file_entry("file://remote/a.txt".into(), false, &mut dropped);
        assert_eq!(
            dropped,
            Dropped {
                uris: vec![
                    "file:///tmp/local.txt".into(),
                    "smb://server/share/doc.pdf".into(),
                    "sftp://host/home/notes.md".into(),
                ],
                links: vec!["https://example.com/dav/photo.png".into()],
            }
        );
    }

    #[test]
    fn drop_uris_routes_files_and_links_and_rejects_other_schemes() {
        gtk_test::run(|| {
            let (surface, _) = listening_surface();

            assert_eq!(
                drop_uris(
                    &surface,
                    15.0,
                    25.0,
                    vec![
                        "https://Example.COM/cat.png?w=80#top".into(),
                        "file:///tmp/notes.pdf".into(),
                        "http://example.org/page".into(),
                        "file:///tmp/img.png".into(),
                    ],
                ),
                Ok(())
            );
            let expected_uris = vec![
                "file:///tmp/notes.pdf".to_owned(),
                "file:///tmp/img.png".to_owned(),
            ];
            let expected_links = vec![
                "https://example.com/cat.png?w=80#top".to_owned(),
                "http://example.org/page".to_owned(),
            ];
            assert_eq!(
                surface.file_drop.sent.take(),
                [
                    (
                        nsh_core::ROOT_ID,
                        EventKind::FileDragEnter,
                        EventPayload::FileContents(Box::new(
                            FileContents::new(Vec::new(), Vec::new(), None)
                                .with_uris(expected_uris.clone())
                                .with_links(expected_links.clone()),
                        )),
                    ),
                    (
                        nsh_core::ROOT_ID,
                        EventKind::FileDrop,
                        EventPayload::FileContents(Box::new(
                            FileContents::new(
                                Vec::new(),
                                Vec::new(),
                                Some(nsh_core::prelude::point(
                                    nsh_core::Points(15.0),
                                    nsh_core::Points(25.0),
                                )),
                            )
                            .with_uris(expected_uris)
                            .with_links(expected_links),
                        )),
                    ),
                ]
            );

            assert_eq!(
                drop_uris(&surface, 5.0, 6.0, vec!["file:///tmp/local.txt".into()]),
                Ok(())
            );
            assert_eq!(
                surface.file_drop.sent.take(),
                [
                    (
                        nsh_core::ROOT_ID,
                        EventKind::FileDragEnter,
                        EventPayload::FileDrop(vec!["file:///tmp/local.txt".into()]),
                    ),
                    (
                        nsh_core::ROOT_ID,
                        EventKind::FileDrop,
                        EventPayload::FileDropAt {
                            uris: vec!["file:///tmp/local.txt".into()],
                            page_position: nsh_core::prelude::point(
                                nsh_core::Points(5.0),
                                nsh_core::Points(6.0),
                            ),
                            modifiers: Modifiers::default(),
                        },
                    ),
                ]
            );

            assert_eq!(
                drop_uris(&surface, 7.0, 8.0, vec!["https://example.com/only".into()]),
                Ok(())
            );
            assert_eq!(
                surface.file_drop.sent.take(),
                [
                    (
                        nsh_core::ROOT_ID,
                        EventKind::FileDragEnter,
                        EventPayload::FileContents(Box::new(
                            FileContents::new(Vec::new(), Vec::new(), None)
                                .with_links(vec!["https://example.com/only".into()]),
                        )),
                    ),
                    (
                        nsh_core::ROOT_ID,
                        EventKind::FileDrop,
                        EventPayload::FileContents(Box::new(
                            FileContents::new(
                                Vec::new(),
                                Vec::new(),
                                Some(nsh_core::prelude::point(
                                    nsh_core::Points(7.0),
                                    nsh_core::Points(8.0),
                                )),
                            )
                            .with_links(vec!["https://example.com/only".into()]),
                        )),
                    ),
                ]
            );

            for rejected in ["javascript:alert(1)", "ftp://example.com/a.bin"] {
                let err = drop_uris(&surface, 10.0, 10.0, vec![rejected.into()]).unwrap_err();
                assert!(err.contains("neither a local file"), "{err}");
            }
            assert!(surface.file_drop.sent.borrow().is_empty());
            reset(&surface);
        });
    }

    #[test]
    fn answers_copy_when_offered_and_move_only_when_preselected() {
        use gdk::DragAction as A;
        assert_eq!(action(true, A::COPY | A::MOVE | A::ASK), A::COPY);
        assert_eq!(action(true, A::COPY), A::COPY);
        // Wayland: the compositor pre-selected Move before we answered.
        assert_eq!(action(true, A::MOVE), A::MOVE);
        assert_eq!(action(true, A::LINK), A::empty());
        assert_eq!(action(false, A::COPY | A::MOVE), A::empty());
    }

    #[test]
    fn a_drop_of_text_never_ends_with_move() {
        use gdk::DragAction as A;
        let end = |taken, offered| text_outcome(taken, action(true, offered));
        assert_eq!(end(true, A::COPY), A::COPY);
        assert_eq!(end(true, A::COPY | A::MOVE), A::COPY);
        // The compositor chose Move, or the source offers nothing else.
        assert_eq!(end(true, A::MOVE), A::empty());
        assert_eq!(end(false, A::MOVE), A::empty());
        assert_eq!(end(false, A::COPY), A::empty());
    }

    #[test]
    fn attaches_and_hit_tests_in_a_secondary_window_root() {
        gtk_test::run(|| {
            let surface = gtk_test::surface();
            let window_root = NshView::new(2, nsh_core::ViewKind::View);
            window_root.state_mut().frame = gtk_test::frame(0.0, 0.0, 100.0, 100.0);
            window_root
                .state_mut()
                .events
                .set(EventKind::FileDrop, true);
            window_root
                .state_mut()
                .events
                .set(EventKind::FileDragEnter, true);

            // No listeners registered yet: `attach` does nothing.
            attach(&surface, &window_root);
            assert!(surface.file_drop.controllers.borrow().is_empty());

            // Registering a listener installs on `surface.root`, and `attach`
            // adds a controller to the secondary `<Window>` root without duplicating.
            events_changed(&surface, &window_root);
            attach(&surface, &window_root);
            attach(&surface, &window_root);
            assert_eq!(surface.file_drop.controllers.borrow().len(), 2);

            let window_controller = surface.file_drop.controllers.borrow()[1].1.clone();
            let files =
                gdk::FileList::from_array(&[gtk::gio::File::for_path("/tmp/doc.txt")]).to_value();

            // `surface.root` itself does not accept drops, but `window_root` does.
            assert!(!update(&surface, &surface.root, 10.0, 10.0));
            assert!(update(&surface, &window_root, 10.0, 10.0));
            preloaded(&surface, &window_controller, Some(files));
            assert_eq!(
                surface.file_drop.target.borrow().as_ref().map(NshView::id),
                Some(2)
            );
            assert!(drop_in(
                &surface,
                &window_root,
                10.0,
                10.0,
                Modifiers::default(),
                Dropped {
                    uris: vec!["file:///tmp/doc.txt".into()],
                    links: Vec::new(),
                },
            ));
            assert_eq!(
                *surface.file_drop.sent.borrow(),
                [
                    (
                        2,
                        EventKind::FileDragEnter,
                        EventPayload::FileDrop(vec!["file:///tmp/doc.txt".into()]),
                    ),
                    (
                        2,
                        EventKind::FileDrop,
                        EventPayload::FileDropAt {
                            uris: vec!["file:///tmp/doc.txt".into()],
                            page_position: nsh_core::prelude::point(
                                nsh_core::Points(10.0),
                                nsh_core::Points(10.0),
                            ),
                            modifiers: Modifiers::default(),
                        },
                    ),
                ]
            );

            reset(&surface);
            assert!(surface.file_drop.controllers.borrow().is_empty());
        });
    }

    fn formats(mimes: &[&str]) -> gdk::ContentFormats {
        gdk::ContentFormats::new(mimes)
    }

    fn text_drop(text: &str, html: &str, x: f32, y: f32) -> EventPayload {
        EventPayload::TextDrop(Box::new(nsh_core::TextDrop::new(
            text.into(),
            html.into(),
            nsh_core::prelude::point(nsh_core::Points(x), nsh_core::Points(y)),
        )))
    }

    #[test]
    fn a_drag_is_text_unless_it_lists_files() {
        gtk_test::run(|| {
            assert_eq!(
                text_offer(&formats(&["text/plain", "text/html"])),
                Some(TextOffer::Text)
            );
            assert_eq!(
                text_offer(&formats(&["text/plain;charset=utf-8"])),
                Some(TextOffer::Text)
            );
            assert_eq!(text_offer(&formats(&["text/html"])), Some(TextOffer::Text));
            // A file manager gives its files' paths as text too.
            assert_eq!(text_offer(&formats(&["text/uri-list", "text/plain"])), None);
            assert_eq!(
                text_offer(&formats(&[MOZ_URL_MIME, "text/uri-list", "text/plain"])),
                Some(TextOffer::Link)
            );
            assert_eq!(text_offer(&formats(&[MOZ_URL_MIME])), None);
            assert_eq!(text_offer(&formats(&["image/png"])), None);
        });
    }

    /// The root takes files; 2 in it takes text and hears where it is; 3 in
    /// 2 is a text input.
    fn text_surface() -> (Rc<Surface>, NshView) {
        let (surface, _) = listening_surface();
        let editor = NshView::new(2, nsh_core::ViewKind::View);
        editor.insert_before(&surface.root, None::<&NshView>);
        editor.state_mut().frame = gtk_test::frame(0.0, 0.0, 50.0, 100.0);
        for kind in [
            EventKind::TextDrop,
            EventKind::FileDragOver,
            EventKind::FileDragLeave,
        ] {
            editor.state_mut().events.set(kind, true);
        }
        events_changed(&surface, &editor);
        let field = NshView::new(3, nsh_core::ViewKind::Input);
        field.insert_before(&editor, None::<&NshView>);
        field.state_mut().frame = gtk_test::frame(0.0, 0.0, 50.0, 10.0);
        (surface, editor)
    }

    #[test]
    fn text_goes_to_the_closest_view_that_takes_it() {
        gtk_test::run(|| {
            let (surface, editor) = text_surface();
            let root = surface.root.clone();
            assert_eq!(surface.file_drop.text.controllers.borrow().len(), 1);
            assert!(text_over(&surface, &root, 10.0, 20.0, TextOffer::Text));
            assert!(text_over(&surface, &root, 10.0, 20.0, TextOffer::Text));
            assert!(text_over(&surface, &root, 12.0, 20.0, TextOffer::Text));
            // Outside it nothing listens, and a text input is GTK's.
            assert!(!text_over(&surface, &root, 70.0, 20.0, TextOffer::Text));
            assert!(!text_over(&surface, &root, 10.0, 5.0, TextOffer::Text));
            // A link goes to the root, which takes links.
            assert!(!text_over(&surface, &root, 10.0, 20.0, TextOffer::Link));
            surface
                .root
                .state_mut()
                .events
                .set(EventKind::FileDrop, false);
            assert!(text_over(&surface, &root, 10.0, 20.0, TextOffer::Link));
            set_text_target(&surface, None);
            let heard: Vec<_> = surface
                .file_drop
                .sent
                .take()
                .into_iter()
                .map(|(id, kind, payload)| match payload {
                    EventPayload::Mouse(e) => (id, kind, e.page_position.x.0),
                    _ => (id, kind, 0.0),
                })
                .collect();
            assert_eq!(
                heard,
                [
                    (2, EventKind::FileDragOver, 10.0),
                    (2, EventKind::FileDragOver, 12.0),
                    (2, EventKind::FileDragLeave, 0.0),
                    (2, EventKind::FileDragOver, 10.0),
                    (2, EventKind::FileDragLeave, 0.0),
                ]
            );

            let html = "<b>hi</b>";
            assert!(deliver_text(
                &surface,
                &editor,
                "hi".into(),
                html.into(),
                10.0,
                20.0
            ));
            assert!(!deliver_text(
                &surface,
                &editor,
                String::new(),
                String::new(),
                1.0,
                1.0
            ));
            assert_eq!(
                surface.file_drop.sent.take(),
                [(2, EventKind::TextDrop, text_drop("hi", html, 10.0, 20.0))]
            );
            // Disabled while the source wrote: nothing arrives.
            editor.state_mut().events.set(EventKind::TextDrop, false);
            events_changed(&surface, &editor);
            assert!(surface.file_drop.text.controllers.borrow().is_empty());
            assert!(!text_over(&surface, &root, 10.0, 20.0, TextOffer::Text));
            assert!(!deliver_text(
                &surface,
                &editor,
                "hi".into(),
                String::new(),
                1.0,
                1.0
            ));
            assert!(surface.file_drop.sent.borrow().is_empty());
            reset(&surface);
        });
    }

    #[test]
    fn the_text_controller_is_asked_before_the_file_one() {
        gtk_test::run(|| {
            for text_first in [true, false] {
                let surface = gtk_test::surface();
                let root = surface.root.clone();
                let kinds = [EventKind::TextDrop, EventKind::FileDrop];
                let order = if text_first { [0, 1] } else { [1, 0] };
                for (id, i) in (2..).zip(order) {
                    let view = NshView::new(id, nsh_core::ViewKind::View);
                    view.insert_before(&root, None::<&NshView>);
                    view.state_mut().events.set(kinds[i], true);
                    events_changed(&surface, &view);
                }
                let asked: Vec<_> = root
                    .observe_controllers()
                    .iter::<glib::Object>()
                    .filter_map(|c| {
                        let c = c.ok()?;
                        (c.is::<gtk::DropTargetAsync>() || c.is::<gtk::DropTarget>())
                            .then(|| c.is::<gtk::DropTargetAsync>())
                    })
                    .collect();
                assert_eq!(asked, [true, false], "text first: {text_first}");
                reset(&surface);
            }
        });
    }

    #[test]
    fn dropped_text_is_read_up_to_a_limit() {
        gtk_test::run(|| {
            let read = |bytes: &'static [u8], limit| {
                let stream = gtk::gio::MemoryInputStream::from_bytes(&glib::Bytes::from(bytes));
                glib::MainContext::default()
                    .block_on(async move { read_limited(stream.upcast_ref(), limit).await })
            };
            assert_eq!(read(b"", 4).as_deref(), Some(&b""[..]));
            assert_eq!(read(b"four", 4).as_deref(), Some(&b"four"[..]));
            assert_eq!(read(b"fives", 4), None);
        });
    }
}
