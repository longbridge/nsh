//! OLE file, promised-file, inline-image, web-link and text drop destinations,
//! using the surface's retained hit-test tree.
use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    io::Read,
    mem::ManuallyDrop,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use nsh_core::{
    EventKind, EventPayload, FileContents, FileDropEffect, MouseButton, MouseEvent, NodeId, Point,
    Points, ROOT_ID,
    image::ImageData,
    keymap::Modifiers,
    picker::{FilePickRequest, MAX_PICKED_FILE_BYTES, PickedFile, finish_files},
};
use windows::{
    Win32::{
        Foundation::{FILETIME, GlobalFree, HGLOBAL, HWND, POINT, POINTL, S_FALSE},
        Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar},
        Graphics::Gdi::ScreenToClient,
        System::{
            Com::{
                DVASPECT_CONTENT, FORMATETC, IDataObject, IStream, STATFLAG_NONAME, STATSTG,
                STGMEDIUM, STGMEDIUM_0, STREAM_SEEK_SET, TYMED, TYMED_FILE, TYMED_HGLOBAL,
                TYMED_ISTREAM,
            },
            DataExchange::RegisterClipboardFormatW,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{
                CF_DIB, CF_DIBV5, CF_HDROP, CF_TEXT, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY,
                DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl, RegisterDragDrop,
                ReleaseStgMedium, RevokeDragDrop,
            },
            SystemServices::{
                MK_CONTROL, MK_LBUTTON, MK_MBUTTON, MK_RBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LWIN, VK_RWIN},
            Shell::{
                CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORA, CFSTR_FILEDESCRIPTORW, CFSTR_INETURLA,
                CFSTR_INETURLW, CFSTR_PERFORMEDDROPEFFECT, DragQueryFileW, FD_ATTRIBUTES,
                FD_FILESIZE, FD_WRITESTIME, FILEDESCRIPTORA, FILEDESCRIPTORW, HDROP,
            },
        },
    },
    core::{PCWSTR, Ref, Result, implement},
};

use crate::{input, surface::Surface, view::NshView};

/// `MK_ALT` (oleidl.h): OLE's drag callbacks give Alt the bit the mouse
/// messages give the first X button.
const MK_ALT: u32 = 0x20;

/// `FILE_ATTRIBUTE_DIRECTORY` (winnt.h): directory bit in
/// `FILEDESCRIPTOR::dwFileAttributes`.
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

/// Storage media queried and accepted for `CFSTR_FILECONTENTS`.
const PROMISED_TYMEDS: [TYMED; 3] = [TYMED_ISTREAM, TYMED_HGLOBAL, TYMED_FILE];

/// The modifier keys of a drag callback's `keys`, OLE's state at that very
/// move or release. It has no bit for the Windows key, which is asked for
/// (of the system: the source's thread hears the keys, not this one).
fn modifiers(keys: MODIFIERKEYS_FLAGS) -> Modifiers {
    // SAFETY: a plain state query.
    let down = |vk: u16| unsafe { GetAsyncKeyState(vk.into()) } < 0;
    Modifiers {
        ctrl: keys.0 & MK_CONTROL.0 != 0,
        alt: keys.0 & MK_ALT != 0,
        shift: keys.0 & MK_SHIFT.0 != 0,
        cmd: down(VK_LWIN.0) || down(VK_RWIN.0),
        alt_graph: false,
    }
}

/// The button a drag callback's `keys` say the drag is held with.
fn button(keys: MODIFIERKEYS_FLAGS) -> Option<MouseButton> {
    [
        (MK_LBUTTON, MouseButton::Left),
        (MK_RBUTTON, MouseButton::Right),
        (MK_MBUTTON, MouseButton::Middle),
    ]
    .into_iter()
    .find(|(key, _)| keys.0 & key.0 != 0)
    .map(|(_, button)| button)
}

/// Where a drag was let go, in the window's coordinates, and the modifier
/// keys held then.
#[derive(Clone, Copy, Debug)]
struct DropAt {
    position: Point<Points>,
    modifiers: Modifiers,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Offered {
    uris: Vec<String>,
    mime_types: Vec<String>,
    links: Vec<String>,
}

impl Offered {
    fn is_empty(&self) -> bool {
        self.uris.is_empty() && self.mime_types.is_empty() && self.links.is_empty()
    }

    fn clear(&mut self) {
        self.uris.clear();
        self.mime_types.clear();
        self.links.clear();
    }

    /// Its entry on a destination, of a source that allows `allowed`.
    fn drag_payload(&self, allowed: DROPEFFECT) -> EventPayload {
        let moves = allowed.contains(DROPEFFECT_MOVE);
        if self.links.is_empty() && self.mime_types.is_empty() && !moves {
            return EventPayload::FileDrop(self.uris.clone());
        }
        let mut contents = FileContents::new(Vec::new(), self.mime_types.clone(), None)
            .with_uris(self.uris.clone())
            .with_links(self.links.clone());
        // A copy alone goes without saying.
        if moves {
            if allowed.contains(DROPEFFECT_COPY) {
                contents.allowed_effects.push(FileDropEffect::Copy);
            }
            contents.allowed_effects.push(FileDropEffect::Move);
        }
        EventPayload::FileContents(Box::new(contents))
    }

    fn drop_payload(self, at: DropAt) -> EventPayload {
        if self.links.is_empty() && self.mime_types.is_empty() {
            EventPayload::FileDropAt {
                uris: self.uris,
                page_position: at.position,
                modifiers: at.modifiers,
            }
        } else {
            EventPayload::FileContents(Box::new(
                FileContents::new(Vec::new(), self.mime_types, Some(at.position))
                    .with_uris(self.uris)
                    .with_links(self.links)
                    .with_modifiers(at.modifiers),
            ))
        }
    }
}

#[derive(Default)]
pub(crate) struct State {
    target: RefCell<Option<NshView>>,
    /// Where `target` last heard the drag is (`onFileDragOver`): OLE
    /// repeats `DragOver` while a drag rests.
    over: Cell<Option<MouseEvent>>,
    destinations: RefCell<Destinations>,
    /// The windows a destination is registered on: the main window's and
    /// those of the app's own (`<Window>`), each taking drops for the
    /// views it shows.
    registered: RefCell<Vec<HWND>>,
    offered: Cell<bool>,
    /// The effects the drag's source allows, as OLE last said.
    allowed: Cell<DROPEFFECT>,
    payload: RefCell<Offered>,
    /// Whether the drag offers text ([`offers_text`]), asked of `data` once
    /// it is over a place only text could go.
    text: Cell<Option<bool>>,
    data: RefCell<Option<IDataObject>>,
    /// Whether `target` takes the drag's text rather than its files and
    /// links: it hears where the drag is, and no entry of files.
    takes_text: Cell<bool>,
}

#[derive(Default)]
struct Destinations {
    /// The views that take drops, by id (a table that follows the views
    /// alive, not every id made), with whether each takes text.
    enabled: nsh_core::id_table::IdTable<bool>,
    /// How many take text.
    text: usize,
}

impl Destinations {
    fn add(&mut self, id: NodeId, text: bool) {
        let before = self.enabled.insert(id as usize, text) == Some(true);
        self.text = self.text + usize::from(text) - usize::from(before);
    }

    fn remove(&mut self, id: NodeId) {
        if self.enabled.contains(id as usize) && self.enabled.remove(id as usize) == Some(true) {
            self.text -= 1;
        }
    }

    fn count(&self) -> usize {
        self.enabled.len()
    }
}

pub(crate) fn events_changed(surface: &Rc<Surface>, view: &NshView) {
    let (files, text) = {
        let state = view.state();
        (
            state.events.contains(EventKind::FileDrop),
            state.events.contains(EventKind::TextDrop),
        )
    };
    if files || text {
        surface
            .file_drop
            .destinations
            .borrow_mut()
            .add(view.id(), text);
        register(surface, ROOT_ID, surface.hwnd());
        for id in crate::app_window::ids(surface) {
            if let Some(hwnd) = crate::app_window::hwnd_of(surface, id) {
                register(surface, id, hwnd);
            }
        }
    } else {
        deleted(surface, view.id());
    }
}

/// A window of the app's own opened: it takes drops too while views listen.
pub(crate) fn window_opened(surface: &Rc<Surface>, id: NodeId, hwnd: HWND) {
    if surface.file_drop.destinations.borrow().count() > 0 {
        register(surface, id, hwnd);
    }
}

/// A window of the app's own is about to be destroyed.
pub(crate) fn window_closing(surface: &Surface, hwnd: HWND) {
    let mut registered = surface.file_drop.registered.borrow_mut();
    if let Some(index) = registered.iter().position(|h| *h == hwnd) {
        registered.swap_remove(index);
        revoke(hwnd);
    }
}

/// Registers a destination on `hwnd`, the window showing `window`'s tree
/// (`ROOT_ID`: the main window's), unless it has one.
fn register(surface: &Rc<Surface>, window: NodeId, hwnd: HWND) {
    if hwnd.is_invalid() || surface.file_drop.registered.borrow().contains(&hwnd) {
        return;
    }
    let destination: IDropTarget = Destination {
        surface: Rc::downgrade(surface),
        window,
        hwnd,
    }
    .into();
    // SAFETY: mounted views and OLE destinations belong to the window's
    // UI thread. OLE retains the interface until RevokeDragDrop.
    match unsafe { RegisterDragDrop(hwnd, &destination) } {
        Ok(()) => surface.file_drop.registered.borrow_mut().push(hwnd),
        Err(error) => log::warn!("Could not register file drop destination: {error}"),
    }
}

fn revoke(hwnd: HWND) {
    // SAFETY: the registration belongs to this live HWND on this thread.
    if let Err(error) = unsafe { RevokeDragDrop(hwnd) } {
        log::warn!("Could not revoke file drop destination: {error}");
    }
}

pub(crate) fn deleted(surface: &Surface, id: NodeId) {
    surface.file_drop.destinations.borrow_mut().remove(id);
    if surface
        .file_drop
        .target
        .borrow()
        .as_ref()
        .is_some_and(|v| v.id() == id)
    {
        set_target(surface, None);
    }
    if surface.file_drop.destinations.borrow().count() == 0 {
        reset(surface);
    }
}

/// Ends the active drag target when it lives inside a removed or covered subtree,
/// without discarding OLE's drag offer or sibling drop destinations.
pub(crate) fn invalidate_subtree(surface: &Surface, view: &NshView) {
    let matches = surface
        .file_drop
        .target
        .borrow()
        .as_ref()
        .is_some_and(|target| crate::input::holds(view, target));
    if matches {
        set_target(surface, None);
    }
}

pub(crate) fn reset(surface: &Surface) {
    for hwnd in std::mem::take(&mut *surface.file_drop.registered.borrow_mut()) {
        revoke(hwnd);
    }
    *surface.file_drop.destinations.borrow_mut() = Destinations::default();
    forget_offer(surface);
}

/// The drag is over: nothing of it is offered any more.
fn forget_offer(surface: &Surface) {
    surface.file_drop.offered.set(false);
    surface.file_drop.allowed.set(DROPEFFECT_NONE);
    surface.file_drop.text.set(None);
    surface.file_drop.data.take();
    surface.file_drop.payload.borrow_mut().clear();
    set_target(surface, None);
    surface.file_drop.takes_text.set(false);
}

fn set_target(surface: &Surface, next: Option<NshView>) {
    let previous = {
        let mut current = surface.file_drop.target.borrow_mut();
        if current.as_ref().map(NshView::id) == next.as_ref().map(NshView::id) {
            return;
        }
        std::mem::replace(&mut *current, next.clone())
    };
    surface.file_drop.over.set(None);
    if let Some(previous) = previous
        && previous.state().events.contains(EventKind::FileDragLeave)
    {
        surface.event(previous.id(), EventKind::FileDragLeave, EventPayload::None);
    }
    if let Some(next) = next
        && !surface.file_drop.takes_text.get()
        && next.state().events.contains(EventKind::FileDragEnter)
    {
        let payload = surface
            .file_drop
            .payload
            .borrow()
            .drag_payload(surface.file_drop.allowed.get());
        surface.event(next.id(), EventKind::FileDragEnter, payload);
    }
}

/// `onFileDragOver` of the drag's target, if it listens, with the drag at
/// `(x, y)` (root coordinates): when it moved in the view or a modifier key
/// changed since the last one.
fn over(surface: &Surface, (x, y): (f32, f32), keys: MODIFIERKEYS_FLAGS) {
    let target = surface.file_drop.target.borrow().clone();
    let Some(view) = target.filter(|v| v.state().events.contains(EventKind::FileDragOver)) else {
        return;
    };
    let event = input::mouse_at(&view, (x, y), modifiers(keys), button(keys));
    if nsh_core::input::file_drag_moved(&surface.file_drop.over, event) {
        surface.event(
            view.id(),
            EventKind::FileDragOver,
            EventPayload::Mouse(event),
        );
    }
}

/// The effect the cursor shows over a destination that chose `chosen`
/// (`fileDropEffect`), of those the source allows: a copy or a move.
fn shown_effect(chosen: Option<FileDropEffect>, allowed: DROPEFFECT) -> DROPEFFECT {
    let moves = chosen == Some(FileDropEffect::Move) || !allowed.contains(DROPEFFECT_COPY);
    if moves && allowed.contains(DROPEFFECT_MOVE) {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    }
}

/// What a drop answers a source that allows `allowed` where the cursor
/// showed `shown`: never a move, which has the source delete the files the
/// app is about to move itself.
fn told_effect(shown: DROPEFFECT, allowed: DROPEFFECT) -> DROPEFFECT {
    if shown == DROPEFFECT_MOVE && !allowed.contains(DROPEFFECT_COPY) {
        DROPEFFECT_NONE
    } else if shown == DROPEFFECT_MOVE {
        DROPEFFECT_COPY
    } else {
        shown
    }
}

/// Says in the data of a drag shown as a move that nothing was moved
/// (`CFSTR_PERFORMEDDROPEFFECT`), for a source that reads that rather than
/// what the drop answered. A source that takes no data hears the answer alone.
fn tell_unmoved(data: &IDataObject) {
    let Some(format) = url_format(CFSTR_PERFORMEDDROPEFFECT) else {
        return;
    };
    // SAFETY: the block is written while locked, and belongs to the data
    // object once it took it (`frelease`), else to this function.
    unsafe {
        let Ok(block) = GlobalAlloc(GMEM_MOVEABLE, size_of::<u32>()) else {
            return;
        };
        let value = GlobalLock(block).cast::<u32>();
        if value.is_null() {
            let _ = GlobalFree(Some(block));
            return;
        }
        value.write(DROPEFFECT_NONE.0);
        let _ = GlobalUnlock(block);
        let medium = STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: block },
            pUnkForRelease: ManuallyDrop::new(None),
        };
        if data.SetData(&format, &medium, true).is_err() {
            let _ = GlobalFree(Some(block));
        }
    }
}

fn update(
    surface: &Surface,
    place: Place,
    keys: MODIFIERKEYS_FLAGS,
    point: &POINTL,
    effect: *mut DROPEFFECT,
) {
    if effect.is_null() {
        set_target(surface, None);
        return;
    }
    // SAFETY: OLE supplies an in/out effect pointer for this callback.
    let allowed = unsafe { *effect };
    let copy_allowed = allowed.contains(DROPEFFECT_COPY);
    let drop = &surface.file_drop;
    drop.allowed.set(allowed);
    let texts = copy_allowed && drop.destinations.borrow().text != 0;
    let files_allowed = copy_allowed || allowed.contains(DROPEFFECT_MOVE);
    let at = (files_allowed && drop.offered.get() || texts)
        .then(|| client_points(surface, place, point))
        .flatten();
    let files = at
        .filter(|_| files_allowed && drop.offered.get())
        .and_then(|(x, y)| input::file_drop_target(surface, place.window, x, y))
        .and_then(|view| {
            let chosen = view.state().props.file_drop_effect;
            // A view that chose no effect takes copies only.
            (copy_allowed || chosen.is_some()).then(|| (shown_effect(chosen, allowed), view))
        });
    let shown = files.as_ref().map_or(DROPEFFECT_COPY, |(shown, _)| *shown);
    let files = files.map(|(_, view)| view);
    let takes_text = files.is_none() && texts && at.is_some() && holds_text(surface);
    let target = files.or_else(|| {
        at.filter(|_| takes_text)
            .and_then(|(x, y)| input::text_drop_target(surface, place.window, x, y))
    });
    drop.takes_text.set(takes_text);
    // SAFETY: checked above; the effect is returned synchronously to OLE.
    unsafe {
        *effect = if target.is_some() {
            shown
        } else {
            DROPEFFECT_NONE
        }
    };
    set_target(surface, target);
    if let Some(at) = at {
        over(surface, at, keys);
    }
}

/// OLE's drag point (`point`, screen pixels) in the window's client area,
/// in points: the root coordinates pointer input and hit testing use.
fn client_points(surface: &Surface, place: Place, point: &POINTL) -> Option<(f32, f32)> {
    let mut client = POINT {
        x: point.x,
        y: point.y,
    };
    // SAFETY: the surface owns the destination HWND; client is writable.
    unsafe { ScreenToClient(place.hwnd, &mut client) }
        .as_bool()
        .then(|| {
            // As the window's pointer input scales ([`crate::window`]).
            let scale = if place.window == ROOT_ID {
                surface.scale()
            } else {
                crate::window::dpi(place.hwnd) as f32 / 96.0
            };
            (client.x as f32 / scale, client.y as f32 / scale)
        })
}

fn format_with(clipboard_format: u16, lindex: i32, tymed: TYMED) -> FORMATETC {
    FORMATETC {
        cfFormat: clipboard_format,
        dwAspect: DVASPECT_CONTENT.0,
        lindex,
        tymed: tymed.0 as u32,
        ..Default::default()
    }
}

fn format_with_tymed(clipboard_format: u16, tymed: TYMED) -> FORMATETC {
    format_with(clipboard_format, -1, tymed)
}

fn format(clipboard_format: u16) -> FORMATETC {
    format_with_tymed(clipboard_format, TYMED_HGLOBAL)
}

fn registered_cf(name: PCWSTR) -> Option<u16> {
    // SAFETY: a plain registration of a constant clipboard format name.
    let id = unsafe { RegisterClipboardFormatW(name) };
    u16::try_from(id).ok().filter(|&id| id != 0)
}

fn url_format(name: PCWSTR) -> Option<FORMATETC> {
    registered_cf(name).map(format)
}

fn has_format(data: &IDataObject, format: &FORMATETC) -> bool {
    // SAFETY: QueryGetData checks availability without reading data.
    unsafe { data.QueryGetData(format) }.is_ok()
}

fn has_url(data: &IDataObject) -> bool {
    [CFSTR_INETURLW, CFSTR_INETURLA]
        .into_iter()
        .any(|name| url_format(name).is_some_and(|f| has_format(data, &f)))
}

fn has_promised_descriptor(data: &IDataObject) -> bool {
    [CFSTR_FILEDESCRIPTORW, CFSTR_FILEDESCRIPTORA]
        .into_iter()
        .any(|name| registered_cf(name).is_some_and(|cf| has_format(data, &format(cf))))
}

fn has_promised_contents(data: &IDataObject) -> bool {
    let Some(cf) = registered_cf(CFSTR_FILECONTENTS) else {
        return false;
    };
    // Probe lindex 0 and -1 with each storage medium separately: standard OLE
    // virtual-file sources may require lindex 0 or -1 and compare tymed strictly.
    for lindex in [0, -1] {
        for tymed in PROMISED_TYMEDS {
            if has_format(data, &format_with(cf, lindex, tymed)) {
                return true;
            }
        }
    }
    false
}

/// Queries whether the drag advertises OLE virtual/promised files via
/// `QueryGetData` only, without calling `GetData`.
fn has_promised_files(data: &IDataObject) -> bool {
    has_promised_descriptor(data) && has_promised_contents(data)
}

/// Whether `name` is a Windows Internet Shortcut (`.url`, case-insensitive)
/// such as the promised file Chromium/Edge attach to dragged web links.
fn is_url_shortcut_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".url")
}

/// Whether `group` consists solely of `.url` shortcut descriptors.
fn is_url_shortcut_group(group: &PromisedGroup) -> bool {
    !group.items.is_empty()
        && group
            .items
            .iter()
            .all(|item| is_url_shortcut_name(&item.name))
}

/// Whether a drag advertising promised files should be treated as a promised
/// file drag on `DragEnter`. When no web link is offered, this stays purely
/// `QueryGetData`-based. When a web link is also offered (as in Chromium/Edge
/// link drags that pair `UniformResourceLocatorW` with a `<Title>.url`
/// shortcut), this inspects only `CFSTR_FILEDESCRIPTOR*` metadata (never
/// `CFSTR_FILECONTENTS`) and skips `.url`-only groups so the drag still enters
/// and drops as a web link.
fn offers_non_shortcut_promised(data: &IDataObject, web_link: Option<bool>) -> bool {
    let has_web_link = web_link.unwrap_or_else(|| {
        has_url(data)
            .then(|| url_text(data))
            .flatten()
            .as_deref()
            .and_then(nsh_core::platform::web_link)
            .is_some()
    });
    if !has_web_link {
        return true;
    }
    let limit = FilePickRequest::new(true, 0).limit.max(1) as usize;
    match read_promised_descriptors(data, limit) {
        Some(group) => !group.items.is_empty() && !is_url_shortcut_group(&group),
        // Source deferred descriptor rendering until drop; accept tentatively.
        None => true,
    }
}

/// Queries whether the drag offers an inline image format without calling
/// `GetData`, returning the MIME type that the drop will deliver.
fn offered_image_mime(data: &IDataObject) -> Option<&'static str> {
    for (cf, mime) in crate::system::image_drop_formats() {
        let Ok(cf) = u16::try_from(cf) else {
            continue;
        };
        if cf == 0 {
            continue;
        }
        // Query HGLOBAL and IStream separately: some drag sources compare
        // `FORMATETC.tymed` for equality rather than masking bits.
        if has_format(data, &format_with_tymed(cf, TYMED_HGLOBAL))
            || has_format(data, &format_with_tymed(cf, TYMED_ISTREAM))
        {
            return Some(mime);
        }
    }
    if has_format(data, &format(CF_DIBV5.0)) || has_format(data, &format(CF_DIB.0)) {
        return Some("image/png");
    }
    None
}

const MAX_URL_CHARS: usize = nsh_core::open_url::MAX_URL_LEN + 1;
const MAX_WIDE_URL_BYTES: usize = MAX_URL_CHARS * 2;
const MAX_ANSI_URL_BYTES: usize = MAX_URL_CHARS;

/// Releases an `IDataObject::GetData` medium on every exit path; `DragFinish`
/// must not be called on `CF_HDROP` mediums because `ReleaseStgMedium` owns
/// the handle.
struct OwnedMedium(STGMEDIUM);

impl Drop for OwnedMedium {
    fn drop(&mut self) {
        // SAFETY: this medium was obtained from IDataObject::GetData and is
        // released exactly once.
        unsafe { ReleaseStgMedium(&mut self.0) };
    }
}

struct LockedGlobal {
    handle: HGLOBAL,
    ptr: *const u8,
}

impl LockedGlobal {
    fn lock(handle: HGLOBAL) -> Option<Self> {
        if handle.is_invalid() {
            return None;
        }
        // SAFETY: `handle` is a valid HGLOBAL owned by the live STGMEDIUM.
        let ptr = unsafe { GlobalLock(handle) } as *const u8;
        (!ptr.is_null()).then_some(Self { handle, ptr })
    }

    fn size(&self) -> usize {
        // SAFETY: `handle` is locked and owned by the live STGMEDIUM.
        unsafe { GlobalSize(self.handle) }
    }

    fn bytes(&self, max_bytes: usize) -> &[u8] {
        let size = self.size().min(max_bytes);
        // SAFETY: `ptr` is non-null and valid for `size` bytes while locked.
        unsafe { std::slice::from_raw_parts(self.ptr, size) }
    }

    fn all_bytes(&self) -> &[u8] {
        self.bytes(self.size())
    }
}

impl Drop for LockedGlobal {
    fn drop(&mut self) {
        // GlobalUnlock returns 0 on success when the lock count reaches 0.
        // SAFETY: matches the GlobalLock call in `lock`.
        let _ = unsafe { GlobalUnlock(self.handle) };
    }
}

fn files(data: &IDataObject) -> Vec<String> {
    // SAFETY: a typed CF_HDROP request; `OwnedMedium` releases it on drop.
    let Ok(medium) = (unsafe { data.GetData(&format(CF_HDROP.0)) }) else {
        return Vec::new();
    };
    let medium = OwnedMedium(medium);
    let mut uris = Vec::new();
    if medium.0.tymed == TYMED_HGLOBAL.0 as u32 {
        // SAFETY: HGLOBAL is the active union member for this medium. Shell
        // reads the HDROP handle directly; ownership stays with STGMEDIUM.
        let drop = HDROP(unsafe { medium.0.u.hGlobal }.0);
        let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
        for index in 0..count {
            // SAFETY: querying a file from the returned CF_HDROP list.
            let length = unsafe { DragQueryFileW(drop, index, None) };
            let Some(capacity) = length.checked_add(1) else {
                continue;
            };
            let mut name = vec![0; capacity as usize];
            // SAFETY: the buffer includes room for the trailing NUL.
            let copied = unsafe { DragQueryFileW(drop, index, Some(&mut name)) };
            if copied != length || copied == 0 {
                continue;
            }
            let path = PathBuf::from(OsString::from_wide(&name[..copied as usize]));
            if path.is_absolute()
                && let Ok(uri) = url::Url::from_file_path(path)
                && uri
                    .host_str()
                    .is_none_or(|host| host.is_empty() || host.eq_ignore_ascii_case("localhost"))
            {
                uris.push(uri.into());
            }
        }
    }
    uris
}

fn decode_wide(bytes: &[u8]) -> Option<String> {
    let bounded = &bytes[..bytes.len().min(MAX_WIDE_URL_BYTES)];
    let mut units = Vec::new();
    for pair in bounded.as_chunks::<2>().0 {
        let unit = u16::from_le_bytes(*pair);
        if unit == 0 {
            if units.is_empty() {
                return None;
            }
            return String::from_utf16(&units).ok();
        }
        units.push(unit);
    }
    None
}

fn decode_ansi_bytes(slice: &[u8]) -> Option<String> {
    if slice.is_empty() {
        return None;
    }
    // SAFETY: `slice` is non-empty and bounded (< i32::MAX).
    let needed =
        unsafe { MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), slice, None) };
    if needed <= 0 {
        return None;
    }
    let mut wide = vec![0u16; needed as usize];
    // SAFETY: `wide` has the length returned by the sizing call above.
    let written = unsafe {
        MultiByteToWideChar(
            CP_ACP,
            MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
            slice,
            Some(&mut wide),
        )
    };
    if written <= 0 {
        return None;
    }
    String::from_utf16(&wide[..written as usize]).ok()
}

fn decode_ansi(bytes: &[u8]) -> Option<String> {
    let bounded = &bytes[..bytes.len().min(MAX_ANSI_URL_BYTES)];
    let end = bounded.iter().position(|&b| b == 0)?;
    decode_ansi_bytes(&bounded[..end])
}

fn decode_wide_name(units: &[u16]) -> Option<String> {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    if end == 0 {
        return None;
    }
    String::from_utf16(&units[..end]).ok()
}

fn decode_ansi_name(chars: &[i8]) -> Option<String> {
    let bytes: Vec<u8> = chars
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    decode_ansi_bytes(&bytes)
}

/// Reduces a promised descriptor's `cFileName` to a safe basename without
/// directory separators, drive prefixes, NULs, control characters, or `.`/`..`
/// traversal segments, falling back to `file-<ordinal>` when empty.
fn sanitize_promised_name(raw: &str, ordinal: usize) -> String {
    let before_nul = raw.split('\0').next().unwrap_or_default();
    let mut name = before_nul.rsplit(['/', '\\']).next().unwrap_or_default();
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        name = &name[2..];
    }
    let cleaned: String = name.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        format!("file-{ordinal}")
    } else {
        trimmed.to_owned()
    }
}

fn filetime_to_system_time(ft: FILETIME) -> Option<SystemTime> {
    // 100-nanosecond ticks between 1601-01-01 and 1970-01-01 UTC.
    const WINDOWS_TO_UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    let unix_ticks = ticks.checked_sub(WINDOWS_TO_UNIX_EPOCH_TICKS)?;
    let secs = unix_ticks / 10_000_000;
    let nanos = ((unix_ticks % 10_000_000) * 100) as u32;
    UNIX_EPOCH.checked_add(Duration::new(secs, nanos))
}

struct PromisedDescriptor {
    lindex: i32,
    name: String,
    declared_size: Option<u64>,
    last_modified: Option<SystemTime>,
}

struct PromisedGroup {
    items: Vec<PromisedDescriptor>,
    /// True only when the descriptor array's `cItems == 1`, enabling the
    /// single-item `lindex = -1` fallback.
    single_item: bool,
}

fn descriptor_count(bytes: &[u8], item_size: usize) -> Option<usize> {
    let header = bytes.get(..std::mem::size_of::<u32>())?;
    let c_items = u32::from_le_bytes(header.try_into().ok()?);
    let count = usize::try_from(c_items).ok()?;
    let required = count
        .checked_mul(item_size)
        .and_then(|n| n.checked_add(std::mem::size_of::<u32>()))?;
    (required <= bytes.len()).then_some(count)
}

struct RawDescriptor {
    flags: u32,
    attrs: u32,
    size_high: u32,
    size_low: u32,
    write_time: FILETIME,
}

fn build_promised_descriptor(
    lindex: i32,
    raw: RawDescriptor,
    decoded_name: Option<String>,
    ordinal: usize,
) -> Option<PromisedDescriptor> {
    if raw.flags & (FD_ATTRIBUTES.0 as u32) != 0 && raw.attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return None;
    }
    let decoded = decoded_name.unwrap_or_default();
    let name = sanitize_promised_name(&decoded, ordinal);
    let declared_size = (raw.flags & (FD_FILESIZE.0 as u32) != 0)
        .then(|| (u64::from(raw.size_high) << 32) | u64::from(raw.size_low));
    let last_modified = (raw.flags & (FD_WRITESTIME.0 as u32) != 0)
        .then(|| filetime_to_system_time(raw.write_time))
        .flatten();
    Some(PromisedDescriptor {
        lindex,
        name,
        declared_size,
        last_modified,
    })
}

fn parse_wide_descriptors(bytes: &[u8], limit: usize) -> Option<PromisedGroup> {
    let item_size = std::mem::size_of::<FILEDESCRIPTORW>();
    let count = descriptor_count(bytes, item_size)?;
    let mut items = Vec::new();
    for index in 0..count {
        if items.len() >= limit {
            break;
        }
        let Ok(lindex) = i32::try_from(index) else {
            break;
        };
        let offset = std::mem::size_of::<u32>() + index * item_size;
        // SAFETY: `descriptor_count` verified `4 + count * size_of::<FILEDESCRIPTORW>() <= bytes.len()`.
        // `read_unaligned` safely loads the packed struct at any alignment.
        let desc = unsafe {
            bytes
                .as_ptr()
                .add(offset)
                .cast::<FILEDESCRIPTORW>()
                .read_unaligned()
        };
        let raw_name = desc.cFileName;
        let raw = RawDescriptor {
            flags: desc.dwFlags,
            attrs: desc.dwFileAttributes,
            size_high: desc.nFileSizeHigh,
            size_low: desc.nFileSizeLow,
            write_time: desc.ftLastWriteTime,
        };
        if let Some(item) =
            build_promised_descriptor(lindex, raw, decode_wide_name(&raw_name), items.len() + 1)
        {
            items.push(item);
        }
    }
    Some(PromisedGroup {
        items,
        single_item: count == 1,
    })
}

fn parse_ansi_descriptors(bytes: &[u8], limit: usize) -> Option<PromisedGroup> {
    let item_size = std::mem::size_of::<FILEDESCRIPTORA>();
    let count = descriptor_count(bytes, item_size)?;
    let mut items = Vec::new();
    for index in 0..count {
        if items.len() >= limit {
            break;
        }
        let Ok(lindex) = i32::try_from(index) else {
            break;
        };
        let offset = std::mem::size_of::<u32>() + index * item_size;
        // SAFETY: `descriptor_count` verified `4 + count * size_of::<FILEDESCRIPTORA>() <= bytes.len()`.
        // `read_unaligned` safely loads the packed struct at any alignment.
        let desc = unsafe {
            bytes
                .as_ptr()
                .add(offset)
                .cast::<FILEDESCRIPTORA>()
                .read_unaligned()
        };
        let raw_name = desc.cFileName;
        let raw = RawDescriptor {
            flags: desc.dwFlags,
            attrs: desc.dwFileAttributes,
            size_high: desc.nFileSizeHigh,
            size_low: desc.nFileSizeLow,
            write_time: desc.ftLastWriteTime,
        };
        if let Some(item) =
            build_promised_descriptor(lindex, raw, decode_ansi_name(&raw_name), items.len() + 1)
        {
            items.push(item);
        }
    }
    Some(PromisedGroup {
        items,
        single_item: count == 1,
    })
}

fn read_hglobal_all<T>(
    data: &IDataObject,
    format: &FORMATETC,
    read: impl FnOnce(&[u8]) -> Option<T>,
) -> Option<T> {
    // SAFETY: a typed HGLOBAL request; `OwnedMedium` releases it on drop.
    let medium = OwnedMedium(unsafe { data.GetData(format) }.ok()?);
    if medium.0.tymed != TYMED_HGLOBAL.0 as u32 {
        return None;
    }
    // SAFETY: HGLOBAL is the active union member for this medium.
    let locked = LockedGlobal::lock(unsafe { medium.0.u.hGlobal })?;
    read(locked.all_bytes())
}

fn read_promised_descriptors(data: &IDataObject, limit: usize) -> Option<PromisedGroup> {
    registered_cf(CFSTR_FILEDESCRIPTORW)
        .and_then(|cf| read_hglobal_all(data, &format(cf), |b| parse_wide_descriptors(b, limit)))
        .or_else(|| {
            registered_cf(CFSTR_FILEDESCRIPTORA).and_then(|cf| {
                read_hglobal_all(data, &format(cf), |b| parse_ansi_descriptors(b, limit))
            })
        })
}

fn read_hglobal<T>(
    data: &IDataObject,
    format: &FORMATETC,
    max_bytes: usize,
    read: impl FnOnce(&[u8]) -> Option<T>,
) -> Option<T> {
    // SAFETY: a typed HGLOBAL request; `OwnedMedium` releases it on drop.
    let medium = OwnedMedium(unsafe { data.GetData(format) }.ok()?);
    if medium.0.tymed != TYMED_HGLOBAL.0 as u32 {
        return None;
    }
    // SAFETY: HGLOBAL is the active union member for this medium.
    let locked = LockedGlobal::lock(unsafe { medium.0.u.hGlobal })?;
    read(locked.bytes(max_bytes))
}

enum ReadMedium {
    Missing,
    TooLarge(u64),
    Bytes(Vec<u8>),
}

fn max_drop_bytes() -> usize {
    usize::try_from(MAX_PICKED_FILE_BYTES).unwrap_or(usize::MAX)
}

fn read_stream_bytes(stream: &IStream, max_bytes: usize, allow_empty: bool) -> ReadMedium {
    // Best-effort rewind in case the drag source leaves the cursor past 0.
    // SAFETY: `stream` is a live COM interface borrowed from the STGMEDIUM.
    let _ = unsafe { stream.Seek(0, STREAM_SEEK_SET, None) };
    let mut stat = STATSTG::default();
    // SAFETY: `stat` is writable; `STATFLAG_NONAME` allocates no name string.
    if unsafe { stream.Stat(&mut stat, STATFLAG_NONAME) }.is_ok() && stat.cbSize > max_bytes as u64
    {
        return ReadMedium::TooLarge(stat.cbSize);
    }
    let mut out = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let to_read = buf.len().min((max_bytes - out.len()).saturating_add(1)) as u32;
        let mut read = 0u32;
        // SAFETY: `buf` is writable for `to_read` bytes and `read` is writable.
        let hr = unsafe { stream.Read(buf.as_mut_ptr().cast(), to_read, Some(&mut read)) };
        if hr.is_err() {
            return ReadMedium::Missing;
        }
        if read == 0 {
            break;
        }
        let chunk = read as usize;
        if chunk > to_read as usize {
            return ReadMedium::Missing;
        }
        let Some(next) = out.len().checked_add(chunk) else {
            return ReadMedium::TooLarge(u64::MAX);
        };
        if next > max_bytes {
            return ReadMedium::TooLarge(next as u64);
        }
        out.extend_from_slice(&buf[..chunk]);
        if hr == S_FALSE {
            break;
        }
    }
    if out.is_empty() && !allow_empty {
        ReadMedium::Missing
    } else {
        ReadMedium::Bytes(out)
    }
}

fn read_file_bytes(path: &Path, max_bytes: usize) -> ReadMedium {
    let Ok(mut file) = std::fs::File::open(path) else {
        return ReadMedium::Missing;
    };
    let Ok(meta) = file.metadata() else {
        return ReadMedium::Missing;
    };
    if !meta.is_file() {
        return ReadMedium::Missing;
    }
    if meta.len() > max_bytes as u64 {
        return ReadMedium::TooLarge(meta.len());
    }
    let mut out = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let to_read = buf.len().min((max_bytes - out.len()).saturating_add(1));
        let read = match file.read(&mut buf[..to_read]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => return ReadMedium::Missing,
        };
        let Some(next) = out.len().checked_add(read) else {
            return ReadMedium::TooLarge(u64::MAX);
        };
        if next > max_bytes {
            return ReadMedium::TooLarge(next as u64);
        }
        out.extend_from_slice(&buf[..read]);
    }
    ReadMedium::Bytes(out)
}

fn read_promised_medium(
    medium: &OwnedMedium,
    declared_size: Option<u64>,
    max_bytes: usize,
) -> ReadMedium {
    if medium.0.tymed == TYMED_ISTREAM.0 as u32 {
        // SAFETY: `pstm` is the active union member for `TYMED_ISTREAM`.
        // Borrow inside `ManuallyDrop` so `ReleaseStgMedium` releases it.
        let Some(stream) = (unsafe { &*medium.0.u.pstm }).as_ref() else {
            return ReadMedium::Missing;
        };
        read_stream_bytes(stream, max_bytes, true)
    } else if medium.0.tymed == TYMED_HGLOBAL.0 as u32 {
        // SAFETY: `hGlobal` is the active union member for `TYMED_HGLOBAL`.
        let handle = unsafe { medium.0.u.hGlobal };
        if handle.is_invalid() {
            return ReadMedium::Missing;
        }
        if declared_size == Some(0) {
            return ReadMedium::Bytes(Vec::new());
        }
        // Check size before locking or copying so oversized drags do not allocate.
        // SAFETY: `handle` is valid and owned by the live `STGMEDIUM`.
        let size = unsafe { GlobalSize(handle) };
        if size == 0 {
            return ReadMedium::Bytes(Vec::new());
        }
        if declared_size.is_none() && size > max_bytes {
            return ReadMedium::TooLarge(size as u64);
        }
        let Some(locked) = LockedGlobal::lock(handle) else {
            return ReadMedium::Missing;
        };
        let len = match declared_size {
            // `GlobalSize` can be rounded up by the heap allocator; clamp to the
            // declared `FD_FILESIZE` (already verified `<= max_bytes`).
            Some(expected) => locked
                .size()
                .min(usize::try_from(expected).unwrap_or(usize::MAX)),
            None => {
                let len = locked.size();
                if len > max_bytes {
                    return ReadMedium::TooLarge(len as u64);
                }
                len
            }
        };
        ReadMedium::Bytes(locked.bytes(len).to_vec())
    } else if medium.0.tymed == TYMED_FILE.0 as u32 {
        // SAFETY: `lpszFileName` is the active union member for `TYMED_FILE`.
        let name = unsafe { medium.0.u.lpszFileName };
        if name.is_null() {
            return ReadMedium::Missing;
        }
        // SAFETY: `name` is a non-null NUL-terminated UTF-16 path valid while
        // `medium` stays alive before `ReleaseStgMedium`.
        let wide = unsafe { name.as_wide() };
        if wide.is_empty() {
            return ReadMedium::Missing;
        }
        let path = PathBuf::from(OsString::from_wide(wide));
        // `read_file_bytes` closes its `File` before returning, strictly before
        // `OwnedMedium` drops and `ReleaseStgMedium` may delete the file.
        read_file_bytes(&path, max_bytes)
    } else {
        ReadMedium::Missing
    }
}

fn read_promised_item_bytes(
    data: &IDataObject,
    contents_cf: u16,
    lindex: i32,
    allow_minus_one: bool,
    declared_size: Option<u64>,
    max_bytes: usize,
) -> ReadMedium {
    let indices: &[i32] = if allow_minus_one {
        &[lindex, -1]
    } else {
        &[lindex]
    };
    for &idx in indices {
        for tymed in PROMISED_TYMEDS {
            let fmt = format_with(contents_cf, idx, tymed);
            // SAFETY: request one medium type at a time; `OwnedMedium` releases it.
            let Ok(medium) = (unsafe { data.GetData(&fmt) }) else {
                continue;
            };
            let medium = OwnedMedium(medium);
            match read_promised_medium(&medium, declared_size, max_bytes) {
                ReadMedium::Missing => continue,
                other => return other,
            }
        }
    }
    ReadMedium::Missing
}

/// Reads promised virtual files on the UI thread during `IDropTarget::Drop`,
/// honoring `FilePickRequest::new(true, 0)` item limits and a total byte budget
/// of `max_bytes` across the drop. When `skip_url_shortcuts` is true (the drag
/// also carries a web link), a group consisting solely of `.url` shortcuts is
/// ignored without calling `GetData(CFSTR_FILECONTENTS)`.
fn read_promised_files(
    data: &IDataObject,
    max_bytes: usize,
    skip_url_shortcuts: bool,
) -> Vec<PickedFile> {
    let Some(contents_cf) = registered_cf(CFSTR_FILECONTENTS) else {
        return Vec::new();
    };
    let limit = FilePickRequest::new(true, 0).limit.max(1) as usize;
    let Some(group) = read_promised_descriptors(data, limit) else {
        return Vec::new();
    };
    if group.items.is_empty() || (skip_url_shortcuts && is_url_shortcut_group(&group)) {
        return Vec::new();
    }
    let mut remaining = max_bytes;
    let mut files = Vec::new();
    for desc in group.items {
        if let Some(size) = desc.declared_size
            && size > remaining as u64
        {
            let mut file = PickedFile::too_large(desc.name, "", size);
            file.last_modified = desc.last_modified;
            files.push(file);
            continue;
        }
        match read_promised_item_bytes(
            data,
            contents_cf,
            desc.lindex,
            group.single_item,
            desc.declared_size,
            remaining,
        ) {
            ReadMedium::Bytes(bytes) => {
                remaining = remaining.saturating_sub(bytes.len());
                let mut file = PickedFile::default();
                file.name = desc.name;
                file.size = nsh_core::picker::image_size(&bytes).unwrap_or_default();
                file.len = bytes.len() as u64;
                file.data = ImageData::from(bytes);
                file.last_modified = desc.last_modified;
                files.push(file);
            }
            ReadMedium::TooLarge(len) => {
                let mut file = PickedFile::too_large(desc.name, "", len);
                file.last_modified = desc.last_modified;
                files.push(file);
            }
            ReadMedium::Missing => {}
        }
    }
    files
}

fn read_medium_bytes(
    data: &IDataObject,
    cf: u16,
    allow_stream: bool,
    max_bytes: usize,
) -> ReadMedium {
    let tymeds: &[TYMED] = if allow_stream {
        &[TYMED_HGLOBAL, TYMED_ISTREAM]
    } else {
        &[TYMED_HGLOBAL]
    };
    for &tymed in tymeds {
        let fmt = format_with_tymed(cf, tymed);
        // SAFETY: request one medium type at a time; `OwnedMedium` releases it.
        let Ok(medium) = (unsafe { data.GetData(&fmt) }) else {
            continue;
        };
        let medium = OwnedMedium(medium);
        if medium.0.tymed == TYMED_HGLOBAL.0 as u32 {
            // SAFETY: `hGlobal` is the active union member for `TYMED_HGLOBAL`.
            let handle = unsafe { medium.0.u.hGlobal };
            if handle.is_invalid() {
                continue;
            }
            // Check size before locking or copying so oversized drags do not allocate.
            // SAFETY: `handle` is valid and owned by the live `STGMEDIUM`.
            let size = unsafe { GlobalSize(handle) };
            if size == 0 {
                continue;
            }
            if size > max_bytes {
                return ReadMedium::TooLarge(size as u64);
            }
            let Some(locked) = LockedGlobal::lock(handle) else {
                continue;
            };
            let len = locked.size();
            if len == 0 {
                continue;
            }
            if len > max_bytes {
                return ReadMedium::TooLarge(len as u64);
            }
            return ReadMedium::Bytes(locked.bytes(len).to_vec());
        } else if allow_stream && medium.0.tymed == TYMED_ISTREAM.0 as u32 {
            // SAFETY: `pstm` is the active union member for `TYMED_ISTREAM`.
            // Borrow inside `ManuallyDrop` so `ReleaseStgMedium` releases it.
            let Some(stream) = (unsafe { &*medium.0.u.pstm }).as_ref() else {
                continue;
            };
            match read_stream_bytes(stream, max_bytes, false) {
                ReadMedium::Missing => continue,
                other => return other,
            }
        }
    }
    ReadMedium::Missing
}

fn local_file_url(raw: &str) -> Option<String> {
    if raw.len() > nsh_core::open_url::MAX_URL_LEN {
        return None;
    }
    let parsed = url::Url::parse(raw).ok()?;
    if parsed.scheme() != "file" {
        return None;
    }
    if !parsed
        .host_str()
        .is_none_or(|host| host.is_empty() || host.eq_ignore_ascii_case("localhost"))
    {
        return None;
    }
    let path = parsed.to_file_path().ok()?;
    if !path.is_absolute() {
        return None;
    }
    let uri: String = url::Url::from_file_path(path).ok()?.into();
    (uri.len() <= nsh_core::open_url::MAX_URL_LEN).then_some(uri)
}

fn is_readable_uri(uri: &str) -> bool {
    let Some(path) = nsh_core::access::file_url_path(uri) else {
        return false;
    };
    path.metadata().is_ok_and(|meta| !meta.is_file()) || std::fs::File::open(&path).is_ok()
}

fn fallback_stem(uris: &[String]) -> String {
    if uris.len() == 1
        && let Some(stem) = nsh_core::access::file_url_path(&uris[0]).and_then(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        && !stem.is_empty()
    {
        return stem;
    }
    "image-1".to_owned()
}

fn url_text(data: &IDataObject) -> Option<String> {
    url_format(CFSTR_INETURLW)
        .and_then(|f| read_hglobal(data, &f, MAX_WIDE_URL_BYTES, decode_wide))
        .or_else(|| {
            url_format(CFSTR_INETURLA)
                .and_then(|f| read_hglobal(data, &f, MAX_ANSI_URL_BYTES, decode_ansi))
        })
}

/// Classifies a drag's local file URLs and optional URL format string.
///
/// When `CF_HDROP` yields files, the drag's URL format usually names the same
/// item (such as an image dragged out of a browser), so only the files are
/// delivered (#3555). A browser dragging a local `file:` link delivers it in
/// `uris`, matching file manager drops.
fn classify(uris: Vec<String>, url: Option<&str>) -> Offered {
    if !uris.is_empty() {
        return Offered {
            uris,
            mime_types: Vec::new(),
            links: Vec::new(),
        };
    }
    if let Some(file_uri) = url.and_then(local_file_url) {
        return Offered {
            uris: vec![file_uri],
            mime_types: Vec::new(),
            links: Vec::new(),
        };
    }
    let links = url
        .and_then(nsh_core::platform::web_link)
        .into_iter()
        .collect();
    Offered {
        uris,
        mime_types: Vec::new(),
        links,
    }
}

fn classify_enter(offered_files: bool, uris: Vec<String>, url: Option<&str>) -> (bool, Offered) {
    if offered_files {
        (
            true,
            Offered {
                uris,
                mime_types: Vec::new(),
                links: Vec::new(),
            },
        )
    } else {
        let payload = classify(Vec::new(), url);
        (!payload.is_empty(), payload)
    }
}

fn read_enter(data: &IDataObject) -> (bool, Offered) {
    // Eligibility for CF_HDROP stays with QueryGetData; the filenames are
    // best effort, so a source whose CF_HDROP fails to render at entry is
    // still accepted. Only probe disk when promised files or an inline image
    // format are also offered, so regular Explorer drags do zero filesystem
    // checks.
    if has_format(data, &format(CF_HDROP.0)) {
        let uris = files(data);
        let promised_raw = has_promised_files(data);
        let image_mime = offered_image_mime(data);
        if !uris.is_empty() {
            if (!promised_raw && image_mime.is_none())
                || uris.iter().any(|uri| is_readable_uri(uri))
            {
                return (
                    true,
                    Offered {
                        uris,
                        mime_types: Vec::new(),
                        links: Vec::new(),
                    },
                );
            }
            if promised_raw && offers_non_shortcut_promised(data, None) {
                return (true, Offered::default());
            }
            if let Some(mime) = image_mime {
                return (
                    true,
                    Offered {
                        uris: Vec::new(),
                        mime_types: vec![mime.to_owned()],
                        links: Vec::new(),
                    },
                );
            }
            return (
                true,
                Offered {
                    uris,
                    mime_types: Vec::new(),
                    links: Vec::new(),
                },
            );
        }
        return if promised_raw && offers_non_shortcut_promised(data, None) {
            (true, Offered::default())
        } else if let Some(mime) = image_mime {
            (
                true,
                Offered {
                    uris: Vec::new(),
                    mime_types: vec![mime.to_owned()],
                    links: Vec::new(),
                },
            )
        } else {
            (true, Offered::default())
        };
    }

    let url = has_url(data).then(|| url_text(data)).flatten();
    let has_web_link = url
        .as_deref()
        .and_then(nsh_core::platform::web_link)
        .is_some();
    let promised_offered =
        has_promised_files(data) && offers_non_shortcut_promised(data, Some(has_web_link));
    let image_mime = (!promised_offered)
        .then(|| offered_image_mime(data))
        .flatten();
    if let Some(file_uri) = url.as_deref().and_then(local_file_url) {
        if (!promised_offered && image_mime.is_none()) || is_readable_uri(&file_uri) {
            return (
                true,
                Offered {
                    uris: vec![file_uri],
                    mime_types: Vec::new(),
                    links: Vec::new(),
                },
            );
        }
        if promised_offered {
            return (true, Offered::default());
        }
        return (
            true,
            Offered {
                uris: Vec::new(),
                mime_types: vec![image_mime.unwrap_or_default().to_owned()],
                links: Vec::new(),
            },
        );
    }
    if promised_offered {
        return (true, Offered::default());
    }
    if let Some(mime) = image_mime {
        return (
            true,
            Offered {
                uris: Vec::new(),
                mime_types: vec![mime.to_owned()],
                links: Vec::new(),
            },
        );
    }
    classify_enter(false, Vec::new(), url.as_deref())
}

/// [`offers_text`] of the drag over the window, asked once.
fn holds_text(surface: &Surface) -> bool {
    let drop = &surface.file_drop;
    if let Some(text) = drop.text.get() {
        return text;
    }
    let data = drop.data.borrow().clone();
    // Asking calls into the source's process, and COM can run a call to this
    // window meanwhile: nothing stays borrowed.
    let files = holds_files(drop.offered.get(), &drop.payload.borrow());
    let text = !files && data.is_some_and(|data| offers_text(&data));
    drop.text.set(Some(text));
    text
}

/// Whether the drag is one of files, which is never text, whatever else it
/// offers. A link or a picture beside the text goes to a view that takes
/// those, where there is one.
fn holds_files(offered: bool, payload: &Offered) -> bool {
    offered && (payload.is_empty() || !payload.uris.is_empty())
}

/// Whether the source offers text, asked with `QueryGetData` only.
fn offers_text(data: &IDataObject) -> bool {
    text_formats().into_iter().any(|cf| has_medium(data, cf))
}

/// The formats text comes in: Unicode, the system's code page, HTML.
fn text_formats() -> [u16; 3] {
    [CF_UNICODETEXT.0, CF_TEXT.0, html_cf()]
}

/// `HTML Format`, or 0 (no format) when it cannot be registered.
fn html_cf() -> u16 {
    u16::try_from(crate::system::html_format()).unwrap_or(0)
}

fn has_medium(data: &IDataObject, cf: u16) -> bool {
    cf != 0
        && (has_format(data, &format_with_tymed(cf, TYMED_HGLOBAL))
            || has_format(data, &format_with_tymed(cf, TYMED_ISTREAM)))
}

/// The text of a drop, and its HTML. Another app wrote them: each is read
/// up to `max_bytes`, and what does not decode is left out.
fn read_text(data: &IDataObject, max_bytes: usize) -> DropData {
    let read = |cf: u16| match read_medium_bytes(data, cf, true, max_bytes) {
        ReadMedium::Bytes(bytes) => Some(bytes),
        ReadMedium::TooLarge(len) => {
            log::warn!("windows: dropped text is not read: {len} bytes, past {max_bytes}");
            None
        }
        ReadMedium::Missing => None,
    };
    let html = Some(html_cf())
        .filter(|&cf| cf != 0)
        .and_then(read)
        .and_then(|bytes| nsh_core::platform::clipboard::cf_html_fragment(&bytes))
        .unwrap_or_default();
    let text = read(CF_UNICODETEXT.0)
        .map(|bytes| {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&pair| u16::from_le_bytes(pair))
                .take_while(|&unit| unit != 0)
                .collect();
            String::from_utf16_lossy(&units)
        })
        .or_else(|| {
            let bytes = read(CF_TEXT.0)?;
            decode_ansi_bytes(bytes.split(|&b| b == 0).next()?)
        })
        .unwrap_or_default();
    if text.is_empty() && html.is_empty() {
        DropData::Empty
    } else {
        DropData::Text { text, html }
    }
}

enum TakenImage {
    Ready {
        stem: String,
        mime: &'static str,
        bytes: Vec<u8>,
    },
    NeedsPng {
        stem: String,
        bmp_or_tiff: Vec<u8>,
    },
    TooLarge {
        stem: String,
        mime: &'static str,
        len: u64,
    },
}

enum DropData {
    Empty,
    Urls(Offered),
    Files(Vec<PickedFile>),
    Text {
        text: String,
        html: String,
    },
    Image {
        image: TakenImage,
        fallback: Option<Offered>,
    },
}

fn fallback_offered(
    hdrop_uris: Vec<String>,
    file_uri: Option<String>,
    url: Option<&str>,
) -> Option<Offered> {
    if !hdrop_uris.is_empty() {
        return Some(Offered {
            uris: hdrop_uris,
            mime_types: Vec::new(),
            links: Vec::new(),
        });
    }
    if let Some(file_uri) = file_uri {
        return Some(Offered {
            uris: vec![file_uri],
            mime_types: Vec::new(),
            links: Vec::new(),
        });
    }
    url.and_then(nsh_core::platform::web_link)
        .map(|link| Offered {
            uris: Vec::new(),
            mime_types: Vec::new(),
            links: vec![link],
        })
}

fn read_image(data: &IDataObject, stem: &str, max_bytes: usize) -> Option<TakenImage> {
    for (cf, advertised_mime) in crate::system::image_drop_formats() {
        let Ok(cf) = u16::try_from(cf) else {
            continue;
        };
        if cf == 0 {
            continue;
        }
        match read_medium_bytes(data, cf, true, max_bytes) {
            ReadMedium::Missing => {}
            ReadMedium::TooLarge(len) => {
                return Some(TakenImage::TooLarge {
                    stem: stem.to_owned(),
                    mime: advertised_mime,
                    len,
                });
            }
            ReadMedium::Bytes(bytes) => match nsh_core::picker::sniff(&bytes) {
                Some("image/bmp" | "image/tiff") => {
                    return Some(TakenImage::NeedsPng {
                        stem: stem.to_owned(),
                        bmp_or_tiff: bytes,
                    });
                }
                Some(mime) => {
                    return Some(TakenImage::Ready {
                        stem: stem.to_owned(),
                        mime,
                        bytes,
                    });
                }
                None => {}
            },
        }
    }
    for dib_cf in [CF_DIBV5.0, CF_DIB.0] {
        match read_medium_bytes(data, dib_cf, false, max_bytes) {
            ReadMedium::Missing => {}
            ReadMedium::TooLarge(len) => {
                return Some(TakenImage::TooLarge {
                    stem: stem.to_owned(),
                    mime: "image/png",
                    len,
                });
            }
            ReadMedium::Bytes(dib) => {
                if let Some(bmp) = crate::system::bmp_file(&dib) {
                    return Some(TakenImage::NeedsPng {
                        stem: stem.to_owned(),
                        bmp_or_tiff: bmp,
                    });
                }
            }
        }
    }
    None
}

fn read_drop(data: &IDataObject) -> DropData {
    read_drop_limited(data, max_drop_bytes())
}

fn read_drop_limited(data: &IDataObject, max_bytes: usize) -> DropData {
    let hdrop_uris = files(data);
    let promised_offered = has_promised_files(data);
    let image_offered = offered_image_mime(data).is_some();
    if !hdrop_uris.is_empty()
        && ((!promised_offered && !image_offered)
            || hdrop_uris.iter().any(|uri| is_readable_uri(uri)))
    {
        return DropData::Urls(Offered {
            uris: hdrop_uris,
            mime_types: Vec::new(),
            links: Vec::new(),
        });
    }

    let url = has_url(data).then(|| url_text(data)).flatten();
    let has_web_link = url
        .as_deref()
        .and_then(nsh_core::platform::web_link)
        .is_some();
    let file_uri = if hdrop_uris.is_empty() {
        url.as_deref().and_then(local_file_url)
    } else {
        None
    };
    if let Some(file_uri) = &file_uri
        && ((!promised_offered && !image_offered) || is_readable_uri(file_uri))
    {
        return DropData::Urls(Offered {
            uris: vec![file_uri.clone()],
            mime_types: Vec::new(),
            links: Vec::new(),
        });
    }

    if promised_offered {
        let promised = read_promised_files(data, max_bytes, has_web_link);
        if !promised.is_empty() {
            return DropData::Files(promised);
        }
    }

    let fallback = fallback_offered(hdrop_uris, file_uri, url.as_deref());
    if image_offered {
        let stem = fallback
            .as_ref()
            .filter(|offered| !offered.uris.is_empty())
            .map(|offered| fallback_stem(&offered.uris))
            .unwrap_or_else(|| "image-1".to_owned());
        if let Some(image) = read_image(data, &stem, max_bytes) {
            return DropData::Image { image, fallback };
        }
    }

    match fallback {
        Some(offered) => DropData::Urls(offered),
        None => DropData::Empty,
    }
}

fn build_files_payload(files: Vec<PickedFile>, at: DropAt) -> Option<EventPayload> {
    let request = FilePickRequest::new(true, 0);
    let files = finish_files(&request, files);
    if files.is_empty() {
        return None;
    }
    let mime_types = files.iter().map(|file| file.mime.clone()).collect();
    Some(EventPayload::FileContents(Box::new(
        FileContents::new(files, mime_types, Some(at.position)).with_modifiers(at.modifiers),
    )))
}

fn build_image_payload(
    image: TakenImage,
    fallback: Option<Offered>,
    at: DropAt,
) -> Option<EventPayload> {
    let request = FilePickRequest::new(true, 0);
    let file = match image {
        TakenImage::Ready { stem, mime, bytes } => {
            let ext = nsh_core::picker::extension(mime).unwrap_or("bin");
            PickedFile::new(format!("{stem}.{ext}"), mime, ImageData::from(bytes))
        }
        TakenImage::TooLarge { stem, mime, len } => {
            let ext = nsh_core::picker::extension(mime).unwrap_or("bin");
            PickedFile::too_large(format!("{stem}.{ext}"), mime, len)
        }
        TakenImage::NeedsPng { stem, bmp_or_tiff } => {
            let Some(png) = crate::system::image_to_png(&bmp_or_tiff) else {
                log::warn!("windows: dropped image could not be converted to PNG");
                return fallback.map(|offered| offered.drop_payload(at));
            };
            PickedFile::new(format!("{stem}.png"), "image/png", ImageData::from(png))
        }
    };
    let files = finish_files(&request, vec![file]);
    let mime_types = files.iter().map(|file| file.mime.clone()).collect();
    Some(EventPayload::FileContents(Box::new(
        FileContents::new(files, mime_types, Some(at.position)).with_modifiers(at.modifiers),
    )))
}

#[cfg(any(feature = "dev", test))]
fn split_dropped(uris: Vec<String>) -> std::result::Result<Offered, String> {
    let (uris, links) = nsh_core::platform::split_dropped_urls(uris)?;
    Ok(Offered {
        uris,
        mime_types: Vec::new(),
        links,
    })
}

#[cfg(any(feature = "dev", test))]
pub(crate) fn drop_uris(
    surface: &Surface,
    x: f32,
    y: f32,
    uris: Vec<String>,
) -> std::result::Result<(), String> {
    let Some(destination) = input::file_drop_target(surface, surface.input_root().id(), x, y)
    else {
        return Err("no view there listens to `onFileDrop`".into());
    };
    let offered = split_dropped(uris)?;
    if offered.is_empty() {
        return Err("no files or web links to drop".into());
    }
    *surface.file_drop.payload.borrow_mut() = offered.clone();
    set_target(surface, Some(destination.clone()));
    let at = DropAt {
        position: nsh_core::prelude::point(Points(x), Points(y)),
        modifiers: Modifiers::default(),
    };
    surface.event(
        destination.id(),
        EventKind::FileDrop,
        offered.drop_payload(at),
    );
    surface.file_drop.payload.borrow_mut().clear();
    set_target(surface, None);
    Ok(())
}

/// The window a destination takes drops for.
#[derive(Clone, Copy)]
struct Place {
    /// Its tree's root: `ROOT_ID` for the main window, else the dialog
    /// root of a window of the app's own.
    window: NodeId,
    hwnd: HWND,
}

#[implement(IDropTarget)]
struct Destination {
    surface: Weak<Surface>,
    window: NodeId,
    hwnd: HWND,
}

impl Destination {
    fn place(&self) -> Place {
        Place {
            window: self.window,
            hwnd: self.hwnd,
        }
    }
}

impl IDropTarget_Impl for Destination_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        if let Some(surface) = self.surface.upgrade() {
            let (offered, payload) = data.as_ref().map(read_enter).unwrap_or_default();
            surface.file_drop.offered.set(offered);
            surface.file_drop.text.set(None);
            *surface.file_drop.data.borrow_mut() = data.cloned();
            *surface.file_drop.payload.borrow_mut() = payload;
            update(&surface, self.place(), keys, point, effect);
        } else if !effect.is_null() {
            // SAFETY: OLE's callback output pointer.
            unsafe { *effect = DROPEFFECT_NONE };
        }
        Ok(())
    }

    fn DragOver(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        if let Some(surface) = self.surface.upgrade() {
            update(&surface, self.place(), keys, point, effect);
        } else if !effect.is_null() {
            // SAFETY: OLE's callback output pointer.
            unsafe { *effect = DROPEFFECT_NONE };
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if let Some(surface) = self.surface.upgrade() {
            forget_offer(&surface);
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        if let Some(surface) = self.surface.upgrade() {
            // Before the data is read, which a slow source holds up.
            let modifiers = modifiers(keys);
            update(&surface, self.place(), keys, point, effect);
            let moved = if effect.is_null() {
                false
            } else {
                // SAFETY: OLE's callback output pointer, which `update` wrote.
                unsafe {
                    let shown = *effect;
                    *effect = told_effect(shown, surface.file_drop.allowed.get());
                    shown == DROPEFFECT_MOVE
                }
            };
            let target = surface.file_drop.target.borrow().clone();
            let takes_text = surface.file_drop.takes_text.get();
            let dropped = match data.as_ref() {
                Some(data) if target.is_some() && takes_text => read_text(data, max_drop_bytes()),
                Some(data) if target.is_some() => read_drop(data),
                _ => DropData::Empty,
            };
            let at = client_points(&surface, self.place(), point).map(|(x, y)| DropAt {
                position: nsh_core::prelude::point(Points(x), Points(y)),
                modifiers,
            });
            if let Some(data) = data.as_ref()
                && moved
            {
                tell_unmoved(data);
            }
            let mut accepted = false;
            // Calling the source's GetData can reenter the UI thread.
            // A dialog or removal may have ended the hover in the meantime.
            if let Some(target) = target
                && surface.file_drop.target.borrow().as_ref() == Some(&target)
                && let Some(at) = at
            {
                match dropped {
                    DropData::Urls(offered) if !offered.is_empty() => {
                        accepted = true;
                        surface.event(target.id(), EventKind::FileDrop, offered.drop_payload(at));
                    }
                    DropData::Text { text, html } => {
                        accepted = true;
                        surface.event(
                            target.id(),
                            EventKind::TextDrop,
                            EventPayload::TextDrop(Box::new(nsh_core::TextDrop::new(
                                text,
                                html,
                                at.position,
                            ))),
                        );
                    }
                    DropData::Files(files) => {
                        if let Some(payload) = build_files_payload(files, at) {
                            accepted = true;
                            surface.event(target.id(), EventKind::FileDrop, payload);
                        }
                    }
                    DropData::Image {
                        image: image @ TakenImage::NeedsPng { .. },
                        fallback,
                    } => {
                        let mut control = None;
                        surface.control(|c| control = Some(c.clone()));
                        if let Some(control) = control {
                            let target_id = target.id();
                            let spawned = std::thread::Builder::new()
                                .name("nsh-file-drop".into())
                                .spawn(move || {
                                    let _cover = crate::headless::cover_thread();
                                    if let Some(payload) = build_image_payload(image, fallback, at)
                                    {
                                        control.dispatch_event(
                                            target_id,
                                            EventKind::FileDrop,
                                            payload,
                                        );
                                    }
                                });
                            match spawned {
                                Ok(_) => accepted = true,
                                Err(error) => {
                                    log::warn!(
                                        "cannot convert dropped image off UI thread: {error}"
                                    )
                                }
                            }
                        } else if let Some(payload) = build_image_payload(image, fallback, at) {
                            accepted = true;
                            surface.event(target.id(), EventKind::FileDrop, payload);
                        }
                    }
                    DropData::Image { image, fallback } => {
                        if let Some(payload) = build_image_payload(image, fallback, at) {
                            accepted = true;
                            surface.event(target.id(), EventKind::FileDrop, payload);
                        }
                    }
                    DropData::Urls(_) | DropData::Empty => {}
                }
            }
            if !accepted && !effect.is_null() {
                // SAFETY: OLE's callback output pointer.
                unsafe { *effect = DROPEFFECT_NONE };
            }
            forget_offer(&surface);
        } else if !effect.is_null() {
            // SAFETY: OLE's callback output pointer.
            unsafe { *effect = DROPEFFECT_NONE };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::ViewKind;

    use super::*;

    fn drop_at(x: f32, y: f32) -> DropAt {
        DropAt {
            position: nsh_core::prelude::point(Points(x), Points(y)),
            modifiers: Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
        }
    }

    #[test]
    fn a_resting_drag_tells_only_its_key_changes_and_the_button_is_never_the_drops() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(2, ViewKind::View);
        view.state_mut().events.set(EventKind::FileDragOver, true);
        set_target(&surface, Some(view));
        let keys = |bits: u32| MODIFIERKEYS_FLAGS(bits);
        over(&surface, (4.0, 6.0), keys(MK_LBUTTON.0));
        over(&surface, (4.0, 6.0), keys(MK_LBUTTON.0));
        over(&surface, (4.0, 6.0), keys(MK_LBUTTON.0 | MK_CONTROL.0));
        over(&surface, (4.0, 6.0), keys(MK_CONTROL.0));
        over(
            &surface,
            (5.0, 6.0),
            keys(MK_RBUTTON.0 | MK_ALT | MK_SHIFT.0),
        );
        let heard: Vec<_> = surface
            .take_events()
            .into_iter()
            .map(|(id, kind, payload)| {
                let EventPayload::Mouse(e) = payload else {
                    panic!("expected a mouse payload");
                };
                let m = e.modifiers;
                (
                    id,
                    kind,
                    e.page_position.x.0,
                    (m.ctrl, m.alt, m.shift),
                    e.pressed_button,
                )
            })
            .collect();
        let kind = EventKind::FileDragOver;
        assert_eq!(
            heard,
            [
                (2, kind, 4.0, (false, false, false), Some(MouseButton::Left)),
                (2, kind, 4.0, (true, false, false), Some(MouseButton::Left)),
                (2, kind, 5.0, (false, true, true), Some(MouseButton::Right)),
            ]
        );
    }

    #[test]
    fn removing_subtree_clears_active_drop_target_without_dropping_offer() {
        let surface = Surface::new(Default::default());
        let container = NshView::new(2, ViewKind::View);
        container.insert_before(&surface.root, None);
        let child = NshView::new(3, ViewKind::View);
        child.insert_before(&container, None);
        let sibling = NshView::new(4, ViewKind::View);
        sibling.insert_before(&surface.root, None);

        {
            let mut destinations = surface.file_drop.destinations.borrow_mut();
            destinations.add(child.id(), false);
            destinations.add(sibling.id(), false);
        }
        surface.file_drop.offered.set(true);
        set_target(&surface, Some(child));
        assert!(surface.file_drop.target.borrow().is_some());

        crate::input::removed(&surface, &container);
        assert!(surface.file_drop.target.borrow().is_none());
        assert!(surface.file_drop.offered.get());
        assert_eq!(surface.file_drop.destinations.borrow().count(), 2);
    }

    #[test]
    fn classify_prefers_files_over_links_and_filters_web_links() {
        let at = drop_at(12.0, 34.0);

        let files = vec![
            "file:///C:/docs/report.pdf".to_owned(),
            "file:///C:/images/cat.png".to_owned(),
        ];
        let with_files = classify(files.clone(), Some("https://example.com/cat.png"));
        assert_eq!(with_files.uris, files);
        assert!(with_files.links.is_empty());
        assert_eq!(
            with_files.drag_payload(DROPEFFECT_COPY),
            EventPayload::FileDrop(files.clone())
        );
        assert_eq!(
            with_files.drop_payload(at),
            EventPayload::FileDropAt {
                uris: files.clone(),
                page_position: at.position,
                modifiers: at.modifiers,
            }
        );

        let https_only = classify(Vec::new(), Some("https://Example.COM/a%20b.png?w=80"));
        assert!(https_only.uris.is_empty());
        assert_eq!(https_only.links, ["https://example.com/a%20b.png?w=80"]);
        assert_eq!(
            https_only.drag_payload(DROPEFFECT_COPY),
            EventPayload::FileContents(Box::new(
                FileContents::new(Vec::new(), Vec::new(), None)
                    .with_links(vec!["https://example.com/a%20b.png?w=80".to_owned()]),
            ))
        );

        let http_only = classify(Vec::new(), Some("http://example.org/docs"));
        assert!(http_only.uris.is_empty());
        assert_eq!(http_only.links, ["http://example.org/docs"]);
        assert_eq!(
            http_only.drop_payload(at),
            EventPayload::FileContents(Box::new(
                FileContents::new(Vec::new(), Vec::new(), Some(at.position))
                    .with_links(vec!["http://example.org/docs".to_owned()])
                    .with_modifiers(at.modifiers),
            ))
        );

        assert!(classify(Vec::new(), Some("javascript:alert(1)")).is_empty());
        assert!(classify(Vec::new(), Some("ftp://example.com/archive.zip")).is_empty());
        assert!(classify(Vec::new(), None).is_empty());

        let (accepted_files, files_payload) =
            classify_enter(true, files.clone(), Some("https://example.com/cat.png"));
        assert!(accepted_files);
        assert_eq!(files_payload.uris, files);
        assert!(files_payload.links.is_empty());

        let (accepted_delayed_files, delayed_files_payload) =
            classify_enter(true, Vec::new(), Some("https://example.com/cat.png"));
        assert!(accepted_delayed_files);
        assert!(delayed_files_payload.is_empty());

        let (accepted_link, link_payload) =
            classify_enter(false, Vec::new(), Some("https://example.com/page"));
        assert!(accepted_link);
        assert_eq!(link_payload.links, ["https://example.com/page"]);

        let (accepted_unread_url, unread_payload) = classify_enter(false, Vec::new(), None);
        assert!(!accepted_unread_url);
        assert!(unread_payload.is_empty());

        let (accepted_js, js_payload) =
            classify_enter(false, Vec::new(), Some("javascript:alert(1)"));
        assert!(!accepted_js);
        assert!(js_payload.is_empty());
    }

    #[test]
    fn decode_url_buffers_handles_wide_and_ansi() {
        let wide: Vec<u8> = "https://example.com/cat.png\0ignored"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            decode_wide(&wide).as_deref(),
            Some("https://example.com/cat.png")
        );
        let unterminated_wide: Vec<u8> = "https://example.com/cat.png"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode_wide(&unterminated_wide), None);
        assert_eq!(decode_wide(&[0, 0]), None);
        assert_eq!(decode_wide(&[0x00, 0xD8, 0x00, 0x00]), None);

        let max_wide: Vec<u8> = "a"
            .repeat(nsh_core::open_url::MAX_URL_LEN)
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            decode_wide(&max_wide).as_deref().map(str::len),
            Some(nsh_core::open_url::MAX_URL_LEN)
        );
        let over_wide: Vec<u8> = "a"
            .repeat(nsh_core::open_url::MAX_URL_LEN + 1)
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode_wide(&over_wide), None);

        assert_eq!(
            decode_ansi(b"http://example.org/page\0ignored").as_deref(),
            Some("http://example.org/page")
        );
        assert_eq!(decode_ansi(b"http://example.org/page"), None);
        assert_eq!(decode_ansi(b"\0"), None);

        let mut max_ansi = vec![b'a'; nsh_core::open_url::MAX_URL_LEN];
        max_ansi.push(0);
        assert_eq!(
            decode_ansi(&max_ansi).as_deref().map(str::len),
            Some(nsh_core::open_url::MAX_URL_LEN)
        );
        let mut over_ansi = vec![b'a'; nsh_core::open_url::MAX_URL_LEN + 1];
        over_ansi.push(0);
        assert_eq!(decode_ansi(&over_ansi), None);
    }

    #[test]
    fn split_dropped_separates_local_files_and_web_links() {
        let mixed = split_dropped(vec![
            "https://Example.COM/cat.png".to_owned(),
            "file:///C:/tmp/notes.pdf".to_owned(),
            "http://example.org/page".to_owned(),
            "file:///C:/tmp/photo.jpg".to_owned(),
        ])
        .unwrap();
        assert_eq!(
            mixed.uris,
            ["file:///C:/tmp/notes.pdf", "file:///C:/tmp/photo.jpg"]
        );
        assert_eq!(
            mixed.links,
            ["https://example.com/cat.png", "http://example.org/page"]
        );

        let err = split_dropped(vec!["javascript:alert(1)".to_owned()]).unwrap_err();
        assert!(err.contains("neither a local file"), "{err}");
        let err = split_dropped(vec!["ftp://example.com/file.zip".to_owned()]).unwrap_err();
        assert!(err.contains("neither a local file"), "{err}");
    }

    #[test]
    fn drag_enter_delivers_link_and_file_payloads() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let link_target = NshView::new(2, ViewKind::View);
        link_target
            .state_mut()
            .events
            .set(EventKind::FileDragEnter, true);
        let file_target = NshView::new(3, ViewKind::View);
        file_target
            .state_mut()
            .events
            .set(EventKind::FileDragEnter, true);

        *surface.file_drop.payload.borrow_mut() =
            classify(Vec::new(), Some("https://example.com/article"));
        set_target(&surface, Some(link_target));
        assert_eq!(
            surface.take_events(),
            vec![(
                2,
                EventKind::FileDragEnter,
                EventPayload::FileContents(Box::new(
                    FileContents::new(Vec::new(), Vec::new(), None)
                        .with_links(vec!["https://example.com/article".to_owned()]),
                )),
            )]
        );

        let uris = vec![
            "file:///C:/tmp/a.txt".to_owned(),
            "file:///C:/tmp/b.png".to_owned(),
        ];
        *surface.file_drop.payload.borrow_mut() = classify(uris.clone(), None);
        set_target(&surface, Some(file_target));
        assert_eq!(
            surface.take_events(),
            vec![(3, EventKind::FileDragEnter, EventPayload::FileDrop(uris))]
        );
    }

    #[test]
    fn drop_uris_delivers_links_and_rejects_non_web_urls() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let area = nsh_core::Bounds::new(
            Point::new(Points(0.0), Points(0.0)),
            nsh_core::Size::new(Points(200.0), Points(100.0)),
        );
        surface.root.state_mut().frame = area;
        let target = NshView::new(2, ViewKind::View);
        target.insert_before(&surface.root, None);
        {
            let mut state = target.state_mut();
            state.frame = area;
            state.events.set(EventKind::FileDragEnter, true);
            state.events.set(EventKind::FileDragLeave, true);
            state.events.set(EventKind::FileDrop, true);
        }

        show_drop_dialog(&surface, ROOT_ID, 1, false);
        let blocked = drop_uris(
            &surface,
            50.0,
            25.0,
            vec!["file:///C:/tmp/notes.pdf".to_owned()],
        );
        assert!(blocked.is_err());
        assert!(drag_events(&surface).is_empty());
        crate::system::command(&surface, ROOT_ID, &nsh_core::Command::CloseDialog(1));
        surface.take_events();

        drop_uris(
            &surface,
            50.0,
            25.0,
            vec![
                "https://example.com/cat.png".to_owned(),
                "file:///C:/tmp/notes.pdf".to_owned(),
            ],
        )
        .unwrap();
        let at = nsh_core::prelude::point(Points(50.0), Points(25.0));
        let uris = vec!["file:///C:/tmp/notes.pdf".to_owned()];
        let links = vec!["https://example.com/cat.png".to_owned()];
        assert_eq!(
            surface.take_events(),
            vec![
                (
                    2,
                    EventKind::FileDragEnter,
                    EventPayload::FileContents(Box::new(
                        FileContents::new(Vec::new(), Vec::new(), None)
                            .with_uris(uris.clone())
                            .with_links(links.clone()),
                    )),
                ),
                (
                    2,
                    EventKind::FileDrop,
                    EventPayload::FileContents(Box::new(
                        FileContents::new(Vec::new(), Vec::new(), Some(at))
                            .with_uris(uris)
                            .with_links(links),
                    )),
                ),
                (2, EventKind::FileDragLeave, EventPayload::None),
            ]
        );

        let err =
            drop_uris(&surface, 50.0, 25.0, vec!["javascript:alert(1)".to_owned()]).unwrap_err();
        assert!(err.contains("neither a local file"), "{err}");
        assert!(surface.take_events().is_empty());
    }

    const RED_1X1_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    const WHITE_1X1_JPEG: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00,
        0x01, 0x00, 0x01, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x03, 0x02, 0x02, 0x02, 0x02,
        0x02, 0x03, 0x02, 0x02, 0x02, 0x03, 0x03, 0x03, 0x03, 0x04, 0x06, 0x04, 0x04, 0x04, 0x04,
        0x04, 0x08, 0x06, 0x06, 0x05, 0x06, 0x09, 0x08, 0x0A, 0x0A, 0x09, 0x08, 0x09, 0x09, 0x0A,
        0x0C, 0x0F, 0x0C, 0x0A, 0x0B, 0x0E, 0x0B, 0x09, 0x09, 0x0D, 0x11, 0x0D, 0x0E, 0x0F, 0x10,
        0x10, 0x11, 0x10, 0x0A, 0x0C, 0x12, 0x13, 0x12, 0x10, 0x13, 0x0F, 0x10, 0x10, 0x10, 0xFF,
        0xC0, 0x00, 0x0B, 0x08, 0x00, 0x01, 0x00, 0x01, 0x01, 0x01, 0x11, 0x00, 0xFF, 0xC4, 0x00,
        0x14, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x09, 0xFF, 0xC4, 0x00, 0x14, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xDA, 0x00, 0x08,
        0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0xD2, 0xCF, 0x20, 0xFF, 0xD9,
    ];

    fn wide_nul(s: &str) -> Vec<u8> {
        s.encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    fn hdrop_bytes(paths: &[&str]) -> Vec<u8> {
        // DROPFILES header: pFiles (20), pt (0, 0), fNC (0), fWide (1).
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&20u32.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 12]);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        for path in paths {
            bytes.extend_from_slice(&wide_nul(path));
        }
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes
    }

    fn hglobal_medium(bytes: &[u8]) -> Result<STGMEDIUM> {
        use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc};
        // SAFETY: allocates a moveable HGLOBAL owned by the returned STGMEDIUM.
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }?;
        if !bytes.is_empty() {
            // SAFETY: `handle` is a valid non-empty HGLOBAL.
            let ptr = unsafe { GlobalLock(handle) } as *mut u8;
            if !ptr.is_null() {
                // SAFETY: `handle` has room for `bytes.len()` bytes.
                unsafe {
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
                    let _ = GlobalUnlock(handle);
                }
            }
        }
        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: windows::Win32::System::Com::STGMEDIUM_0 { hGlobal: handle },
            pUnkForRelease: std::mem::ManuallyDrop::new(None),
        })
    }

    fn stream_medium(bytes: &[u8]) -> Result<STGMEDIUM> {
        use windows::Win32::UI::Shell::SHCreateMemStream;
        let init = (!bytes.is_empty()).then_some(bytes);
        // SAFETY: `SHCreateMemStream` copies `init` (or makes an empty stream)
        // into an owned COM stream.
        let stream = unsafe { SHCreateMemStream(init) }.ok_or_else(|| {
            windows::core::Error::from_hresult(windows::Win32::Foundation::E_OUTOFMEMORY)
        })?;
        Ok(STGMEDIUM {
            tymed: TYMED_ISTREAM.0 as u32,
            u: windows::Win32::System::Com::STGMEDIUM_0 {
                pstm: std::mem::ManuallyDrop::new(Some(stream)),
            },
            pUnkForRelease: std::mem::ManuallyDrop::new(None),
        })
    }

    fn file_medium(path: &Path) -> Result<STGMEDIUM> {
        use std::os::windows::ffi::OsStrExt;

        use windows::{Win32::System::Com::CoTaskMemAlloc, core::PWSTR};

        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let byte_len = wide.len() * std::mem::size_of::<u16>();
        // SAFETY: `CoTaskMemAlloc` allocates a NUL-terminated path buffer owned
        // by `STGMEDIUM` and freed by `ReleaseStgMedium`.
        let raw = unsafe { CoTaskMemAlloc(byte_len) }.cast::<u16>();
        if raw.is_null() {
            return Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_OUTOFMEMORY,
            ));
        }
        // SAFETY: `raw` is non-null and holds `wide.len()` UTF-16 code units.
        unsafe { std::ptr::copy_nonoverlapping(wide.as_ptr(), raw, wide.len()) };
        Ok(STGMEDIUM {
            tymed: TYMED_FILE.0 as u32,
            u: windows::Win32::System::Com::STGMEDIUM_0 {
                lpszFileName: PWSTR(raw),
            },
            pUnkForRelease: std::mem::ManuallyDrop::new(None),
        })
    }

    fn unique_temp_path(tag: &str, ext: &str) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "nsh-file-drop-{tag}-{}-{id}.{ext}",
            std::process::id()
        ))
    }

    #[implement(IStream)]
    struct TrackingStream {
        bytes: Vec<u8>,
        pos: Cell<usize>,
        fail_stat: bool,
        fail_read: bool,
        chunk_limit: Option<usize>,
        dropped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Drop for TrackingStream {
        fn drop(&mut self) {
            self.dropped
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    impl windows::Win32::System::Com::ISequentialStream_Impl for TrackingStream_Impl {
        fn Read(
            &self,
            pv: *mut core::ffi::c_void,
            cb: u32,
            pcbread: *mut u32,
        ) -> windows::core::HRESULT {
            if self.fail_read {
                return windows::Win32::Foundation::E_FAIL;
            }
            if pv.is_null() {
                return windows::Win32::Foundation::STG_E_INVALIDPOINTER;
            }
            let pos = self.pos.get().min(self.bytes.len());
            let avail = self.bytes.len() - pos;
            let cap = self
                .chunk_limit
                .map_or(cb as usize, |limit| (cb as usize).min(limit));
            let count = avail.min(cap);
            if count > 0 {
                // SAFETY: caller provides a writable buffer of at least `cb >= count` bytes.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.bytes[pos..].as_ptr(),
                        pv.cast::<u8>(),
                        count,
                    );
                }
                self.pos.set(pos + count);
            }
            if !pcbread.is_null() {
                // SAFETY: caller provides a writable `u32` out pointer.
                unsafe { *pcbread = count as u32 };
            }
            if pos + count >= self.bytes.len() && count < cb as usize {
                S_FALSE
            } else {
                windows::Win32::Foundation::S_OK
            }
        }

        fn Write(
            &self,
            _pv: *const core::ffi::c_void,
            _cb: u32,
            _pcbwritten: *mut u32,
        ) -> windows::core::HRESULT {
            windows::Win32::Foundation::STG_E_ACCESSDENIED
        }
    }

    impl windows::Win32::System::Com::IStream_Impl for TrackingStream_Impl {
        fn Seek(
            &self,
            dlibmove: i64,
            dworigin: windows::Win32::System::Com::STREAM_SEEK,
            plibnewposition: *mut u64,
        ) -> Result<()> {
            let base = match dworigin {
                STREAM_SEEK_SET => 0u64,
                windows::Win32::System::Com::STREAM_SEEK_CUR => self.pos.get() as u64,
                windows::Win32::System::Com::STREAM_SEEK_END => self.bytes.len() as u64,
                _ => {
                    return Err(windows::core::Error::from_hresult(
                        windows::Win32::Foundation::STG_E_INVALIDFUNCTION,
                    ));
                }
            };
            let moved = base.checked_add_signed(dlibmove).ok_or_else(|| {
                windows::core::Error::from_hresult(
                    windows::Win32::Foundation::STG_E_INVALIDFUNCTION,
                )
            })?;
            self.pos.set(usize::try_from(moved).unwrap_or(usize::MAX));
            if !plibnewposition.is_null() {
                // SAFETY: caller provides a writable `u64` out pointer.
                unsafe { *plibnewposition = moved };
            }
            Ok(())
        }

        fn SetSize(&self, _libnewsize: u64) -> Result<()> {
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::STG_E_ACCESSDENIED,
            ))
        }

        fn CopyTo(
            &self,
            _pstm: Ref<IStream>,
            _cb: u64,
            _pcbread: *mut u64,
            _pcbwritten: *mut u64,
        ) -> Result<()> {
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_NOTIMPL,
            ))
        }

        fn Commit(&self, _grfcommitflags: &windows::Win32::System::Com::STGC) -> Result<()> {
            Ok(())
        }

        fn Revert(&self) -> Result<()> {
            Ok(())
        }

        fn LockRegion(
            &self,
            _liboffset: u64,
            _cb: u64,
            _dwlocktype: &windows::Win32::System::Com::LOCKTYPE,
        ) -> Result<()> {
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::STG_E_INVALIDFUNCTION,
            ))
        }

        fn UnlockRegion(&self, _liboffset: u64, _cb: u64, _dwlocktype: u32) -> Result<()> {
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::STG_E_INVALIDFUNCTION,
            ))
        }

        fn Stat(
            &self,
            pstatstg: *mut STATSTG,
            _grfstatflag: &windows::Win32::System::Com::STATFLAG,
        ) -> Result<()> {
            if self.fail_stat {
                return Err(windows::core::Error::from_hresult(
                    windows::Win32::Foundation::E_NOTIMPL,
                ));
            }
            if pstatstg.is_null() {
                return Err(windows::core::Error::from_hresult(
                    windows::Win32::Foundation::STG_E_INVALIDPOINTER,
                ));
            }
            // SAFETY: caller provides a writable `STATSTG` out pointer.
            unsafe {
                *pstatstg = STATSTG {
                    r#type: windows::Win32::System::Com::STGTY_STREAM.0 as u32,
                    cbSize: self.bytes.len() as u64,
                    ..STATSTG::default()
                };
            }
            Ok(())
        }

        fn Clone(&self) -> Result<IStream> {
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_NOTIMPL,
            ))
        }
    }

    fn tracked_stream_medium(
        bytes: Vec<u8>,
        fail_stat: bool,
        fail_read: bool,
        chunk_limit: Option<usize>,
        dropped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> STGMEDIUM {
        let stream: IStream = TrackingStream {
            bytes,
            pos: Cell::new(0),
            fail_stat,
            fail_read,
            chunk_limit,
            dropped,
        }
        .into();
        STGMEDIUM {
            tymed: TYMED_ISTREAM.0 as u32,
            u: windows::Win32::System::Com::STGMEDIUM_0 {
                pstm: std::mem::ManuallyDrop::new(Some(stream)),
            },
            pUnkForRelease: std::mem::ManuallyDrop::new(None),
        }
    }

    fn reg_cf(name: PCWSTR) -> u16 {
        // SAFETY: registers a constant clipboard format name.
        u16::try_from(unsafe { RegisterClipboardFormatW(name) }).unwrap()
    }

    #[derive(Clone)]
    struct MockEntry {
        cf: u16,
        tymed: TYMED,
        bytes: Vec<u8>,
    }

    #[derive(Clone)]
    enum MockCarrier {
        HGlobal(Vec<u8>),
        Stream(Vec<u8>),
        TrackedStream {
            bytes: Vec<u8>,
            fail_stat: bool,
            fail_read: bool,
            chunk_limit: Option<usize>,
            dropped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        },
        File(PathBuf),
        Error(windows::core::HRESULT),
    }

    #[derive(Clone)]
    struct MockFormat {
        cf: u16,
        lindex: i32,
        tymed: TYMED,
        carrier: MockCarrier,
    }

    impl MockFormat {
        fn hglobal(cf: u16, lindex: i32, bytes: Vec<u8>) -> Self {
            Self {
                cf,
                lindex,
                tymed: TYMED_HGLOBAL,
                carrier: MockCarrier::HGlobal(bytes),
            }
        }

        fn stream(cf: u16, lindex: i32, bytes: Vec<u8>) -> Self {
            Self {
                cf,
                lindex,
                tymed: TYMED_ISTREAM,
                carrier: MockCarrier::Stream(bytes),
            }
        }

        fn file(cf: u16, lindex: i32, path: PathBuf) -> Self {
            Self {
                cf,
                lindex,
                tymed: TYMED_FILE,
                carrier: MockCarrier::File(path),
            }
        }
    }

    type RequestLog = Rc<RefCell<Vec<(u16, i32)>>>;

    #[implement(IDataObject)]
    struct MockDataObject {
        /// The effect the destination said it performed, as `SetData` took it.
        performed: Cell<Option<u32>>,
        on_read: Cell<Option<Box<dyn FnOnce()>>>,
        formats: Vec<MockFormat>,
        get_data_calls: Rc<RefCell<Vec<u16>>>,
        get_data_requests: RequestLog,
    }

    impl MockDataObject {
        fn object(entries: Vec<MockEntry>) -> (IDataObject, Rc<RefCell<Vec<u16>>>) {
            let formats = entries
                .into_iter()
                .map(|entry| {
                    let carrier = if entry.tymed == TYMED_ISTREAM {
                        MockCarrier::Stream(entry.bytes)
                    } else {
                        MockCarrier::HGlobal(entry.bytes)
                    };
                    MockFormat {
                        cf: entry.cf,
                        lindex: -1,
                        tymed: entry.tymed,
                        carrier,
                    }
                })
                .collect();
            let calls = Rc::new(RefCell::new(Vec::new()));
            let requests = Rc::new(RefCell::new(Vec::new()));
            let obj = Self {
                performed: Cell::default(),
                on_read: Cell::default(),
                formats,
                get_data_calls: calls.clone(),
                get_data_requests: requests,
            };
            (obj.into(), calls)
        }

        fn from_formats(formats: Vec<MockFormat>) -> (IDataObject, RequestLog) {
            let calls = Rc::new(RefCell::new(Vec::new()));
            let requests = Rc::new(RefCell::new(Vec::new()));
            let obj = Self {
                performed: Cell::default(),
                on_read: Cell::default(),
                formats,
                get_data_calls: calls,
                get_data_requests: requests.clone(),
            };
            (obj.into(), requests)
        }

        fn find(&self, fmt: *const FORMATETC) -> Option<&MockFormat> {
            // SAFETY: caller supplies a valid FORMATETC pointer.
            let fmt = unsafe { fmt.as_ref()? };
            self.formats.iter().find(|entry| {
                entry.cf == fmt.cfFormat
                    && entry.lindex == fmt.lindex
                    && entry.tymed.0 as u32 == fmt.tymed
            })
        }

        fn has_other_lindex(&self, fmt: *const FORMATETC) -> bool {
            // SAFETY: caller supplies a valid FORMATETC pointer.
            let Some(fmt) = (unsafe { fmt.as_ref() }) else {
                return false;
            };
            self.formats
                .iter()
                .any(|entry| entry.cf == fmt.cfFormat && entry.tymed.0 as u32 == fmt.tymed)
        }
    }

    impl windows::Win32::System::Com::IDataObject_Impl for MockDataObject_Impl {
        fn GetData(&self, pformatetcin: *const FORMATETC) -> Result<STGMEDIUM> {
            let Some(entry) = self.find(pformatetcin) else {
                let hr = if self.has_other_lindex(pformatetcin) {
                    windows::Win32::Foundation::DV_E_LINDEX
                } else {
                    windows::Win32::Foundation::DV_E_FORMATETC
                };
                return Err(windows::core::Error::from_hresult(hr));
            };
            self.get_data_calls.borrow_mut().push(entry.cf);
            if let Some(on_read) = self.on_read.take() {
                on_read();
            }
            self.get_data_requests
                .borrow_mut()
                .push((entry.cf, entry.lindex));
            match &entry.carrier {
                MockCarrier::HGlobal(bytes) => hglobal_medium(bytes),
                MockCarrier::Stream(bytes) => stream_medium(bytes),
                MockCarrier::TrackedStream {
                    bytes,
                    fail_stat,
                    fail_read,
                    chunk_limit,
                    dropped,
                } => Ok(tracked_stream_medium(
                    bytes.clone(),
                    *fail_stat,
                    *fail_read,
                    *chunk_limit,
                    dropped.clone(),
                )),
                MockCarrier::File(path) => file_medium(path),
                MockCarrier::Error(hr) => Err(windows::core::Error::from_hresult(*hr)),
            }
        }

        fn GetDataHere(
            &self,
            _pformatetc: *const FORMATETC,
            _pmedium: *mut STGMEDIUM,
        ) -> Result<()> {
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_NOTIMPL,
            ))
        }

        fn QueryGetData(&self, pformatetc: *const FORMATETC) -> windows::core::HRESULT {
            if self.find(pformatetc).is_some() {
                windows::Win32::Foundation::S_OK
            } else if self.has_other_lindex(pformatetc) {
                windows::Win32::Foundation::DV_E_LINDEX
            } else {
                windows::Win32::Foundation::DV_E_FORMATETC
            }
        }

        fn GetCanonicalFormatEtc(
            &self,
            _pformatectin: *const FORMATETC,
            _pformatetcout: *mut FORMATETC,
        ) -> windows::core::HRESULT {
            windows::Win32::Foundation::DATA_S_SAMEFORMATETC
        }

        fn SetData(
            &self,
            format: *const FORMATETC,
            medium: *const STGMEDIUM,
            release: windows::core::BOOL,
        ) -> Result<()> {
            // SAFETY: the caller's format and medium, which becomes this
            // object's as `release` says.
            unsafe {
                if (*format).cfFormat != reg_cf(CFSTR_PERFORMEDDROPEFFECT) {
                    return Err(windows::core::Error::from_hresult(
                        windows::Win32::Foundation::E_NOTIMPL,
                    ));
                }
                let block = (*medium).u.hGlobal;
                self.performed.set(Some(*GlobalLock(block).cast::<u32>()));
                let _ = GlobalUnlock(block);
                if release.as_bool() {
                    let _ = GlobalFree(Some(block));
                }
            }
            Ok(())
        }

        fn EnumFormatEtc(
            &self,
            _dwdirection: u32,
        ) -> Result<windows::Win32::System::Com::IEnumFORMATETC> {
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_NOTIMPL,
            ))
        }

        fn DAdvise(
            &self,
            _pformatetc: *const FORMATETC,
            _advf: u32,
            _padvsink: Ref<windows::Win32::System::Com::IAdviseSink>,
        ) -> Result<u32> {
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::OLE_E_ADVISENOTSUPPORTED,
            ))
        }

        fn DUnadvise(&self, _dwconnection: u32) -> Result<()> {
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::OLE_E_ADVISENOTSUPPORTED,
            ))
        }

        fn EnumDAdvise(&self) -> Result<windows::Win32::System::Com::IEnumSTATDATA> {
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::OLE_E_ADVISENOTSUPPORTED,
            ))
        }
    }

    fn dib_rgb_1x1() -> Vec<u8> {
        let mut dib = vec![0u8; 44];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib[8..12].copy_from_slice(&1i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib[20..24].copy_from_slice(&4u32.to_le_bytes());
        dib[40..44].copy_from_slice(&[0x00, 0x00, 0xFF, 0x00]); // red, zero alpha byte
        dib
    }

    fn dibv5_1x1_alpha() -> Vec<u8> {
        let mut dib = vec![0u8; 124 + 4];
        dib[0..4].copy_from_slice(&124u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib[8..12].copy_from_slice(&1i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib[16..20].copy_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
        dib[20..24].copy_from_slice(&4u32.to_le_bytes());
        dib[40..44].copy_from_slice(&0x00FF_0000u32.to_le_bytes());
        dib[44..48].copy_from_slice(&0x0000_FF00u32.to_le_bytes());
        dib[48..52].copy_from_slice(&0x0000_00FFu32.to_le_bytes());
        dib[52..56].copy_from_slice(&0xFF00_0000u32.to_le_bytes());
        dib[56..60].copy_from_slice(&0x7352_4742u32.to_le_bytes()); // LCS_sRGB
        dib[124..128].copy_from_slice(&[0x10, 0x40, 0xC0, 0x80]);
        dib
    }

    #[test]
    fn local_file_url_canonicalizes_and_rejects_remote_hosts() {
        assert_eq!(
            local_file_url("file:///C:/tmp/a%20b.obj").as_deref(),
            Some("file:///C:/tmp/a%20b.obj")
        );
        assert_eq!(
            local_file_url("FILE:///C:/tmp/notes.pdf#page=2").as_deref(),
            Some("file:///C:/tmp/notes.pdf")
        );
        assert_eq!(
            local_file_url("file://localhost/C:/tmp/notes.pdf").as_deref(),
            Some("file:///C:/tmp/notes.pdf")
        );
        for rejected in [
            "file://attacker.com/share/evil.exe",
            "file:///relative",
            "javascript:alert(1)",
            "ftp://example.com/a.zip",
            "data:text/plain,hi",
        ] {
            assert_eq!(local_file_url(rejected), None, "{rejected}");
        }
        let too_long = format!(
            "file:///C:/{}.txt",
            "a".repeat(nsh_core::open_url::MAX_URL_LEN)
        );
        assert_eq!(local_file_url(&too_long), None);

        let local = classify(Vec::new(), Some("file:///C:/tmp/a%20b.obj"));
        assert_eq!(local.uris, ["file:///C:/tmp/a%20b.obj"]);
        assert!(local.links.is_empty());
        assert_eq!(
            local.drag_payload(DROPEFFECT_COPY),
            EventPayload::FileDrop(vec!["file:///C:/tmp/a%20b.obj".to_owned()])
        );
        assert!(classify(Vec::new(), Some("file://attacker.com/share/a.txt")).is_empty());
    }

    fn show_drop_dialog(surface: &Rc<Surface>, window: NodeId, id: u32, sheet: bool) {
        crate::system::show_dialog(
            surface,
            window,
            &nsh_core::AlertDialogRequest {
                id,
                title: Some("Confirm import".into()),
                message: Some("Choose an action to continue.".into()),
                buttons: vec![nsh_core::DialogButton {
                    text: "Cancel".into(),
                    style: nsh_core::DialogButtonStyle::Cancel,
                }],
                cancelable: true,
                sheet,
                input: None,
            },
        );
        assert!(crate::system::dialog_shown_in(surface, window));
    }

    fn destination(surface: &Rc<Surface>, window: NodeId, hwnd: HWND) -> (IDropTarget, POINTL) {
        let mut pt = POINT { x: 32, y: 32 };
        // SAFETY: a live test window and a writable client point.
        assert!(unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut pt) }.as_bool());
        let target = Destination {
            surface: Rc::downgrade(surface),
            window,
            hwnd,
        };
        (target.into(), POINTL { x: pt.x, y: pt.y })
    }

    fn listen(root: &NshView, id: NodeId) -> NshView {
        let area = crate::geom::rect(0., 0., 400., 300.);
        root.state_mut().frame = area;
        let view = NshView::new(id, ViewKind::View);
        view.insert_before(root, None);
        {
            let mut state = view.state_mut();
            state.frame = area;
            for kind in [
                EventKind::FileDragEnter,
                EventKind::FileDragOver,
                EventKind::FileDragLeave,
                EventKind::FileDrop,
            ] {
                state.events.set(kind, true);
            }
        }
        view
    }

    fn drag_events(surface: &Surface) -> Vec<(NodeId, EventKind)> {
        surface
            .take_events()
            .into_iter()
            .filter_map(|(id, kind, _)| {
                matches!(
                    kind,
                    EventKind::FileDragEnter
                        | EventKind::FileDragOver
                        | EventKind::FileDragLeave
                        | EventKind::FileDrop
                )
                .then_some((id, kind))
            })
            .collect()
    }

    #[test]
    fn a_dialog_blocks_drops_only_in_its_window_and_ends_the_hover() {
        use nsh_core::EventKind::{FileDragEnter, FileDragLeave, FileDragOver, FileDrop};
        let app = crate::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        let hwnd = crate::app_window::tests::open_test_window(surface, 7, None);
        listen(&surface.root, 2);
        listen(&crate::app_window::root_view(surface, 7).unwrap(), 8);
        let (main, a) = destination(surface, ROOT_ID, app.hwnd());
        let (other, b) = destination(surface, 7, hwnd);
        let (data, calls) = MockDataObject::object(vec![MockEntry {
            cf: reg_cf(windows::core::w!("PNG")),
            tymed: TYMED_HGLOBAL,
            bytes: RED_1X1_PNG.to_vec(),
        }]);
        surface.record_events();
        let mut effect = DROPEFFECT_COPY;
        // SAFETY: both destinations and the data object live on this thread.
        unsafe {
            main.DragEnter(&data, MK_LBUTTON, a, &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_COPY);
            assert_eq!(
                drag_events(surface),
                [(2, FileDragEnter), (2, FileDragOver)]
            );
            show_drop_dialog(surface, 7, 1, true);
            assert!(drag_events(surface).is_empty());
            show_drop_dialog(surface, ROOT_ID, 2, false);
            assert_eq!(drag_events(surface), [(2, FileDragLeave)]);
            main.DragOver(MK_LBUTTON, a, &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_NONE);
            assert!(drag_events(surface).is_empty());

            // The same drag may enter again when the alert closes.
            crate::system::command(surface, ROOT_ID, &nsh_core::Command::CloseDialog(2));
            effect = DROPEFFECT_COPY;
            {
                let _outer = crate::app_window::enter(surface, 7).unwrap();
                main.DragOver(MK_LBUTTON, a, &mut effect).unwrap();
                assert_eq!(effect, DROPEFFECT_COPY);
                assert_eq!(surface.input_root().id(), 7);
            }
            assert_eq!(
                drag_events(surface),
                [(2, FileDragEnter), (2, FileDragOver)]
            );
            main.DragLeave().unwrap();
            assert_eq!(drag_events(surface), [(2, FileDragLeave)]);

            other.DragEnter(&data, MK_LBUTTON, b, &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_NONE);
            effect = DROPEFFECT_COPY;
            other
                .Drop(&data, MODIFIERKEYS_FLAGS(0), b, &mut effect)
                .unwrap();
            assert_eq!(effect, DROPEFFECT_NONE);
            assert!(drag_events(surface).is_empty());
            assert!(
                calls.borrow().is_empty(),
                "blocked Drop must not render the image"
            );

            crate::system::command(surface, 7, &nsh_core::Command::CloseDialog(1));
            effect = DROPEFFECT_COPY;
            other.DragEnter(&data, MK_LBUTTON, b, &mut effect).unwrap();
            show_drop_dialog(surface, ROOT_ID, 3, false);
            other
                .Drop(&data, MODIFIERKEYS_FLAGS(0), b, &mut effect)
                .unwrap();
            assert_eq!(effect, DROPEFFECT_COPY);
            assert_eq!(
                drag_events(surface),
                [
                    (8, FileDragEnter),
                    (8, FileDragOver),
                    (8, FileDrop),
                    (8, FileDragLeave)
                ]
            );
        }
        crate::system::command(surface, ROOT_ID, &nsh_core::Command::CloseDialog(3));
        crate::app_window::close_all(surface);
    }

    /// A drag of one file from a source that allows `allowed`, entered,
    /// rested with Ctrl held and dropped on a view that chose `chosen`: the
    /// effects answered to the three, what the source's data says was
    /// performed, and the effects the view was told at entry.
    fn drag_of(
        chosen: Option<FileDropEffect>,
        allowed: DROPEFFECT,
    ) -> ([DROPEFFECT; 3], Option<u32>, Option<Vec<FileDropEffect>>) {
        use windows::core::Interface;

        let app = crate::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        let view = listen(&surface.root, 2);
        view.state_mut().props.file_drop_effect = chosen;
        let (main, at) = destination(surface, ROOT_ID, app.hwnd());
        let (data, _) = MockDataObject::object(vec![MockEntry {
            cf: reg_cf(CFSTR_INETURLW),
            tymed: TYMED_HGLOBAL,
            bytes: wide_nul("file:///C:/tmp/a.txt"),
        }]);
        surface.record_events();
        let mut effects = [allowed; 3];
        // SAFETY: the test owns the destination and data object on this thread.
        unsafe {
            main.DragEnter(&data, MK_LBUTTON, at, &mut effects[0])
                .unwrap();
            main.DragOver(MK_LBUTTON | MK_CONTROL, at, &mut effects[1])
                .unwrap();
            main.Drop(&data, MODIFIERKEYS_FLAGS(0), at, &mut effects[2])
                .unwrap();
        }
        let events = surface.take_events();
        let dropped = events
            .iter()
            .any(|(_, kind, _)| *kind == EventKind::FileDrop);
        assert_eq!(dropped, effects[0] != DROPEFFECT_NONE);
        let told = events.iter().find_map(|(_, kind, payload)| match payload {
            EventPayload::FileDrop(_) if *kind == EventKind::FileDragEnter => Some(Vec::new()),
            EventPayload::FileContents(c) if *kind == EventKind::FileDragEnter => {
                assert_eq!(c.uris, ["file:///C:/tmp/a.txt"]);
                Some(c.allowed_effects.clone())
            }
            _ => None,
        });
        let performed = data
            .cast_object_ref::<MockDataObject>()
            .unwrap()
            .performed
            .get();
        (effects, performed, told)
    }

    #[test]
    fn a_move_is_shown_where_chosen_and_never_told_to_the_source() {
        use FileDropEffect::{Copy, Move};
        const C: DROPEFFECT = DROPEFFECT_COPY;
        const M: DROPEFFECT = DROPEFFECT_MOVE;
        const N: DROPEFFECT = DROPEFFECT_NONE;
        let (both, none) = (C | M, Some(N.0));
        // Without a choice: copies, and no source that only moves.
        assert_eq!(drag_of(None, C), ([C, C, C], None, Some(vec![])));
        assert_eq!(
            drag_of(None, both),
            ([C, C, C], None, Some(vec![Copy, Move]))
        );
        assert_eq!(drag_of(None, M), ([N, N, N], None, None));
        assert_eq!(
            drag_of(Some(Copy), both),
            ([C, C, C], None, Some(vec![Copy, Move]))
        );
        assert_eq!(
            drag_of(Some(Move), both),
            ([M, M, C], none, Some(vec![Copy, Move]))
        );
        // The one the source allows, of either choice, and to the end.
        assert_eq!(drag_of(Some(Move), C), ([C, C, C], None, Some(vec![])));
        for chosen in [Copy, Move] {
            assert_eq!(
                drag_of(Some(chosen), M),
                ([M, M, N], none, Some(vec![Move])),
                "{chosen:?}"
            );
        }
    }

    #[test]
    fn a_new_choice_shows_at_the_next_update_of_a_resting_drag() {
        let app = crate::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        let view = listen(&surface.root, 2);
        let (main, at) = destination(surface, ROOT_ID, app.hwnd());
        let (data, _) = MockDataObject::object(vec![MockEntry {
            cf: reg_cf(CFSTR_INETURLW),
            tymed: TYMED_HGLOBAL,
            bytes: wide_nul("file:///C:/tmp/a.txt"),
        }]);
        let allowed = DROPEFFECT_COPY | DROPEFFECT_MOVE;
        let mut effect = allowed;
        // SAFETY: the test owns the destination and data object on this thread.
        unsafe {
            main.DragEnter(&data, MK_LBUTTON, at, &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_COPY);
            for (chosen, shown) in [
                (Some(FileDropEffect::Move), DROPEFFECT_MOVE),
                (Some(FileDropEffect::Copy), DROPEFFECT_COPY),
                (Some(FileDropEffect::Move), DROPEFFECT_MOVE),
                (None, DROPEFFECT_COPY),
            ] {
                view.state_mut().props.file_drop_effect = chosen;
                effect = allowed;
                main.DragOver(MK_LBUTTON, at, &mut effect).unwrap();
                assert_eq!(effect, shown, "{chosen:?}");
            }
            main.DragLeave().unwrap();
        }
    }

    #[test]
    fn a_dialog_opened_during_get_data_cancels_the_drop() {
        use windows::core::Interface;

        let app = crate::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        listen(&surface.root, 2);
        let (main, at) = destination(surface, ROOT_ID, app.hwnd());
        let (data, _) = MockDataObject::object(vec![MockEntry {
            cf: reg_cf(windows::core::w!("PNG")),
            tymed: TYMED_HGLOBAL,
            bytes: RED_1X1_PNG.to_vec(),
        }]);
        let mut effect = DROPEFFECT_COPY;
        // SAFETY: the test owns the destination and data object on this thread.
        unsafe {
            main.DragEnter(&data, MK_LBUTTON, at, &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_COPY);
            surface.record_events();
            let host = surface.clone();
            data.cast_object_ref::<MockDataObject>()
                .unwrap()
                .on_read
                .set(Some(Box::new(move || {
                    show_drop_dialog(&host, ROOT_ID, 1, false);
                })));
            main.Drop(&data, MODIFIERKEYS_FLAGS(0), at, &mut effect)
                .unwrap();
        }
        assert!(crate::system::dialog_shown_in(surface, ROOT_ID));
        assert_eq!(effect, DROPEFFECT_NONE);
        assert_eq!(drag_events(surface), [(2, EventKind::FileDragLeave)]);
        crate::system::command(surface, ROOT_ID, &nsh_core::Command::CloseDialog(1));
    }

    #[test]
    fn browser_file_url_drops_as_file_drop() {
        let cf_url_w = reg_cf(CFSTR_INETURLW);
        let (data, _) = MockDataObject::object(vec![MockEntry {
            cf: cf_url_w,
            tymed: TYMED_HGLOBAL,
            bytes: wide_nul("file:///C:/tmp/a%20b.obj"),
        }]);
        let (accepted, entered) = read_enter(&data);
        assert!(accepted);
        assert_eq!(entered.uris, ["file:///C:/tmp/a%20b.obj"]);
        assert!(entered.links.is_empty());
        assert_eq!(
            entered.drag_payload(DROPEFFECT_COPY),
            EventPayload::FileDrop(vec!["file:///C:/tmp/a%20b.obj".to_owned()])
        );

        let at = drop_at(10.0, 20.0);
        match read_drop(&data) {
            DropData::Urls(offered) => assert_eq!(
                offered.drop_payload(at),
                EventPayload::FileDropAt {
                    uris: vec!["file:///C:/tmp/a%20b.obj".to_owned()],
                    page_position: at.position,
                    modifiers: at.modifiers,
                }
            ),
            _ => panic!("expected file URLs drop"),
        }
    }

    #[test]
    fn inline_png_hglobal_and_istream_skip_getdata_on_enter_and_deliver_file() {
        let cf_png = reg_cf(windows::core::w!("PNG"));
        let at = drop_at(5.0, 6.0);
        for tymed in [TYMED_HGLOBAL, TYMED_ISTREAM] {
            let (data, calls) = MockDataObject::object(vec![MockEntry {
                cf: cf_png,
                tymed,
                bytes: RED_1X1_PNG.to_vec(),
            }]);
            let (accepted, entered) = read_enter(&data);
            assert!(accepted);
            assert!(entered.uris.is_empty());
            assert_eq!(entered.mime_types, ["image/png"]);
            assert!(calls.borrow().is_empty(), "DragEnter must not call GetData");

            let DropData::Image { image, fallback } = read_drop(&data) else {
                panic!("expected inline image drop");
            };
            assert!(fallback.is_none());
            let Some(EventPayload::FileContents(contents)) =
                build_image_payload(image, fallback, at)
            else {
                panic!("expected FileContents payload");
            };
            assert!(contents.uris.is_empty());
            assert!(contents.links.is_empty());
            assert_eq!(contents.mime_types, ["image/png"]);
            assert_eq!(contents.page_position, Some(at.position));
            assert_eq!(contents.modifiers, at.modifiers);
            assert_eq!(contents.files.len(), 1);
            let file = &contents.files[0];
            assert_eq!(file.name, "image-1.png");
            assert_eq!(file.mime, "image/png");
            assert_eq!(&*file.data, RED_1X1_PNG);
            assert_eq!(file.size.width.0, 1);
            assert_eq!(file.size.height.0, 1);
        }
    }

    #[test]
    fn inline_image_beats_web_link_and_invalid_bytes_fall_back_to_link() {
        let cf_jpeg = reg_cf(windows::core::w!("JPEG"));
        let cf_png = reg_cf(windows::core::w!("PNG"));
        let cf_url_w = reg_cf(CFSTR_INETURLW);
        let at = drop_at(1.0, 2.0);

        let (data, _) = MockDataObject::object(vec![
            MockEntry {
                cf: cf_jpeg,
                tymed: TYMED_HGLOBAL,
                bytes: WHITE_1X1_JPEG.to_vec(),
            },
            MockEntry {
                cf: cf_url_w,
                tymed: TYMED_HGLOBAL,
                bytes: wide_nul("https://example.com/photo.jpg"),
            },
        ]);
        let (accepted, entered) = read_enter(&data);
        assert!(accepted);
        assert_eq!(entered.mime_types, ["image/jpeg"]);
        assert!(entered.links.is_empty());

        let DropData::Image { image, fallback } = read_drop(&data) else {
            panic!("expected inline JPEG");
        };
        let Some(EventPayload::FileContents(contents)) = build_image_payload(image, fallback, at)
        else {
            panic!("expected FileContents");
        };
        assert!(contents.links.is_empty());
        assert_eq!(contents.files[0].name, "image-1.jpg");
        assert_eq!(contents.files[0].mime, "image/jpeg");

        // Invalid PNG bytes beside a valid web link fall back to the link on drop.
        let (corrupt, _) = MockDataObject::object(vec![
            MockEntry {
                cf: cf_png,
                tymed: TYMED_HGLOBAL,
                bytes: b"not really a png".to_vec(),
            },
            MockEntry {
                cf: cf_url_w,
                tymed: TYMED_HGLOBAL,
                bytes: wide_nul("https://example.com/page"),
            },
        ]);
        match read_drop(&corrupt) {
            DropData::Urls(offered) => {
                assert!(offered.uris.is_empty());
                assert_eq!(offered.links, ["https://example.com/page"]);
            }
            _ => panic!("expected link fallback"),
        }
    }

    #[test]
    fn dib_and_dibv5_convert_to_png_preserving_v5_alpha() {
        let at = drop_at(3.0, 4.0);
        let cases = [
            (CF_DIB.0, dib_rgb_1x1(), [255, 0, 0, 255]),
            (CF_DIBV5.0, dibv5_1x1_alpha(), [0xC0, 0x40, 0x10, 0x80]),
        ];
        for (cf, bytes, expected_rgba) in cases {
            let (data, calls) = MockDataObject::object(vec![MockEntry {
                cf,
                tymed: TYMED_HGLOBAL,
                bytes,
            }]);
            let (accepted, entered) = read_enter(&data);
            assert!(accepted);
            assert_eq!(entered.mime_types, ["image/png"]);
            assert!(calls.borrow().is_empty());

            let DropData::Image { image, fallback } = read_drop(&data) else {
                panic!("expected DIB image drop");
            };
            let Some(EventPayload::FileContents(contents)) =
                build_image_payload(image, fallback, at)
            else {
                panic!("expected FileContents");
            };
            let file = &contents.files[0];
            assert_eq!(file.name, "image-1.png");
            assert_eq!(file.mime, "image/png");
            assert!(file.data.starts_with(b"\x89PNG\r\n\x1a\n"));
            let decoded = image::load_from_memory(&file.data).unwrap().into_rgba8();
            assert_eq!(decoded.get_pixel(0, 0).0, expected_rgba);
        }
    }

    #[test]
    fn unreadable_hdrop_falls_back_to_image_with_stem_while_readable_keeps_uris() {
        let cf_png = reg_cf(windows::core::w!("PNG"));
        let at = drop_at(2.0, 2.0);

        let (unreadable, _) = MockDataObject::object(vec![
            MockEntry {
                cf: CF_HDROP.0,
                tymed: TYMED_HGLOBAL,
                bytes: hdrop_bytes(&[r"C:\nonexistent-nsh-drop\chat photo.bmp"]),
            },
            MockEntry {
                cf: cf_png,
                tymed: TYMED_HGLOBAL,
                bytes: RED_1X1_PNG.to_vec(),
            },
        ]);
        let (accepted, entered) = read_enter(&unreadable);
        assert!(accepted);
        assert!(entered.uris.is_empty());
        assert_eq!(entered.mime_types, ["image/png"]);
        let DropData::Image { image, fallback } = read_drop(&unreadable) else {
            panic!("expected inline image fallback");
        };
        let Some(EventPayload::FileContents(contents)) = build_image_payload(image, fallback, at)
        else {
            panic!("expected FileContents");
        };
        assert_eq!(contents.files[0].name, "chat photo.png");

        // Unreadable CF_HDROP beside corrupt inline image bytes preserves the URI.
        let (unreadable_corrupt, _) = MockDataObject::object(vec![
            MockEntry {
                cf: CF_HDROP.0,
                tymed: TYMED_HGLOBAL,
                bytes: hdrop_bytes(&[r"C:\nonexistent-nsh-drop\chat photo.bmp"]),
            },
            MockEntry {
                cf: cf_png,
                tymed: TYMED_HGLOBAL,
                bytes: b"not a valid png".to_vec(),
            },
        ]);
        match read_drop(&unreadable_corrupt) {
            DropData::Urls(offered) => {
                assert_eq!(
                    offered.uris,
                    ["file:///C:/nonexistent-nsh-drop/chat%20photo.bmp"]
                );
                assert!(offered.mime_types.is_empty());
                assert!(offered.links.is_empty());
            }
            _ => panic!("expected unreadable CF_HDROP URI fallback"),
        }

        let temp_path =
            std::env::temp_dir().join(format!("nsh-file-drop-readable-{}.png", std::process::id()));
        std::fs::write(&temp_path, RED_1X1_PNG).unwrap();
        let expected_uri: String = url::Url::from_file_path(&temp_path).unwrap().into();
        let (readable, _) = MockDataObject::object(vec![
            MockEntry {
                cf: CF_HDROP.0,
                tymed: TYMED_HGLOBAL,
                bytes: hdrop_bytes(&[&temp_path.to_string_lossy()]),
            },
            MockEntry {
                cf: cf_png,
                tymed: TYMED_HGLOBAL,
                bytes: RED_1X1_PNG.to_vec(),
            },
        ]);
        let (accepted, entered) = read_enter(&readable);
        assert!(accepted);
        assert_eq!(entered.uris, [expected_uri.as_str()]);
        assert!(entered.mime_types.is_empty());
        match read_drop(&readable) {
            DropData::Urls(offered) => {
                assert_eq!(offered.uris, [expected_uri]);
                assert!(offered.mime_types.is_empty());
            }
            _ => panic!("expected readable CF_HDROP URIs"),
        }
        let _ = std::fs::remove_file(temp_path);
    }

    #[test]
    fn oversized_image_medium_reports_too_large() {
        let cf_png = reg_cf(windows::core::w!("PNG"));
        let at = drop_at(0.0, 0.0);
        for tymed in [TYMED_HGLOBAL, TYMED_ISTREAM] {
            let (data, _) = MockDataObject::object(vec![MockEntry {
                cf: cf_png,
                tymed,
                bytes: RED_1X1_PNG.to_vec(),
            }]);
            let DropData::Image { image, fallback } = read_drop_limited(&data, 16) else {
                panic!("expected TooLarge image");
            };
            let Some(EventPayload::FileContents(contents)) =
                build_image_payload(image, fallback, at)
            else {
                panic!("expected FileContents");
            };
            assert_eq!(
                contents.files[0].status,
                nsh_core::picker::PickedStatus::TooLarge
            );
            assert!(contents.files[0].data.is_empty());
            assert!(contents.files[0].len > 16);
        }
    }

    fn descriptor_w(
        name: &str,
        attrs: Option<u32>,
        size: Option<u64>,
        write_time: Option<FILETIME>,
    ) -> FILEDESCRIPTORW {
        let mut desc = FILEDESCRIPTORW::default();
        let mut flags = 0u32;
        if let Some(attrs) = attrs {
            flags |= FD_ATTRIBUTES.0 as u32;
            desc.dwFileAttributes = attrs;
        }
        if let Some(size) = size {
            flags |= FD_FILESIZE.0 as u32;
            desc.nFileSizeHigh = (size >> 32) as u32;
            desc.nFileSizeLow = size as u32;
        }
        if let Some(ft) = write_time {
            flags |= FD_WRITESTIME.0 as u32;
            desc.ftLastWriteTime = ft;
        }
        desc.dwFlags = flags;
        let mut buf = [0u16; 260];
        for (dst, src) in buf.iter_mut().zip(name.encode_utf16().take(259)) {
            *dst = src;
        }
        desc.cFileName = buf;
        desc
    }

    fn descriptor_a(
        name: &[u8],
        attrs: Option<u32>,
        size: Option<u64>,
        write_time: Option<FILETIME>,
    ) -> FILEDESCRIPTORA {
        let mut desc = FILEDESCRIPTORA::default();
        let mut flags = 0u32;
        if let Some(attrs) = attrs {
            flags |= FD_ATTRIBUTES.0 as u32;
            desc.dwFileAttributes = attrs;
        }
        if let Some(size) = size {
            flags |= FD_FILESIZE.0 as u32;
            desc.nFileSizeHigh = (size >> 32) as u32;
            desc.nFileSizeLow = size as u32;
        }
        if let Some(ft) = write_time {
            flags |= FD_WRITESTIME.0 as u32;
            desc.ftLastWriteTime = ft;
        }
        desc.dwFlags = flags;
        let mut buf = [0i8; 260];
        for (dst, &src) in buf.iter_mut().zip(name.iter().take(259)) {
            *dst = src as i8;
        }
        desc.cFileName = buf;
        desc
    }

    fn fgd_w_bytes(items: &[FILEDESCRIPTORW]) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + std::mem::size_of_val(items));
        out.extend_from_slice(&(items.len() as u32).to_le_bytes());
        for item in items {
            // SAFETY: `FILEDESCRIPTORW` is `#[repr(C, packed(1))]` and zero-initialized,
            // with no uninitialized padding bytes.
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    std::ptr::from_ref(item).cast::<u8>(),
                    std::mem::size_of::<FILEDESCRIPTORW>(),
                )
            };
            out.extend_from_slice(bytes);
        }
        out
    }

    fn fgd_a_bytes(items: &[FILEDESCRIPTORA]) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + std::mem::size_of_val(items));
        out.extend_from_slice(&(items.len() as u32).to_le_bytes());
        for item in items {
            // SAFETY: `FILEDESCRIPTORA` is `#[repr(C, packed(1))]` and zero-initialized,
            // with no uninitialized padding bytes.
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    std::ptr::from_ref(item).cast::<u8>(),
                    std::mem::size_of::<FILEDESCRIPTORA>(),
                )
            };
            out.extend_from_slice(bytes);
        }
        out
    }

    #[test]
    fn promised_files_wide_and_ansi_deliver_single_and_multi_file_contents() {
        let cf_desc_w = reg_cf(CFSTR_FILEDESCRIPTORW);
        let cf_desc_a = reg_cf(CFSTR_FILEDESCRIPTORA);
        let cf_contents = reg_cf(CFSTR_FILECONTENTS);
        let at = drop_at(14.0, 28.0);

        // 2026-01-01T00:00:00Z in Win32 FILETIME (100ns ticks since 1601-01-01).
        let unix_secs = 1_767_225_600u64;
        let ticks = 116_444_736_000_000_000u64 + unix_secs * 10_000_000;
        let write_time = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };

        // Single-file FileGroupDescriptorW over TYMED_ISTREAM.
        let (single, calls) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w("notes.txt", None, Some(5), Some(write_time))]),
            ),
            MockFormat::stream(cf_contents, 0, b"hello".to_vec()),
        ]);
        let (accepted, entered) = read_enter(&single);
        assert!(accepted);
        assert!(entered.is_empty());
        assert!(
            calls.borrow().is_empty(),
            "DragEnter must not call GetData for promised files"
        );
        let DropData::Files(files) = read_drop(&single) else {
            panic!("expected promised files drop");
        };
        let Some(EventPayload::FileContents(contents)) = build_files_payload(files, at) else {
            panic!("expected FileContents payload");
        };
        assert!(contents.uris.is_empty());
        assert!(contents.links.is_empty());
        assert_eq!(contents.mime_types, ["text/plain"]);
        assert_eq!(contents.page_position, Some(at.position));
        assert_eq!(contents.modifiers, at.modifiers);
        assert_eq!(contents.files.len(), 1);
        assert_eq!(contents.files[0].name, "notes.txt");
        assert_eq!(contents.files[0].mime, "text/plain");
        assert_eq!(&*contents.files[0].data, b"hello");
        assert_eq!(contents.files[0].len, 5);
        assert_eq!(
            contents.files[0].status,
            nsh_core::picker::PickedStatus::Read
        );
        assert_eq!(
            contents.files[0].last_modified,
            Some(UNIX_EPOCH + Duration::from_secs(unix_secs))
        );

        // Multi-file FileGroupDescriptorW mixing TYMED_ISTREAM, TYMED_HGLOBAL (with
        // declared size clamping trailing bytes), TYMED_FILE, and a 0-byte file.
        let temp_file = unique_temp_path("promised-tymed-file", "png");
        std::fs::write(&temp_file, RED_1X1_PNG).unwrap();
        let (multi_w, calls_w) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[
                    descriptor_w("a.txt", None, Some(3), None),
                    descriptor_w("b.json", None, Some(2), None),
                    descriptor_w("c.png", None, None, None),
                    descriptor_w("empty.md", None, Some(0), None),
                ]),
            ),
            MockFormat::stream(cf_contents, 0, b"abc".to_vec()),
            MockFormat::hglobal(cf_contents, 1, b"{}\0\0\0\0".to_vec()),
            MockFormat::file(cf_contents, 2, temp_file.clone()),
            MockFormat::hglobal(cf_contents, 3, Vec::new()),
        ]);
        let (accepted, entered) = read_enter(&multi_w);
        assert!(accepted);
        assert!(entered.is_empty());
        assert!(calls_w.borrow().is_empty());
        let DropData::Files(files) = read_drop(&multi_w) else {
            panic!("expected multi-file promised drop");
        };
        // ReleaseStgMedium with null pUnkForRelease deletes the TYMED_FILE path
        // once our File handle has been closed.
        assert!(!temp_file.exists(), "TYMED_FILE should be released cleanly");
        let Some(EventPayload::FileContents(contents)) = build_files_payload(files, at) else {
            panic!("expected FileContents payload");
        };
        assert_eq!(contents.files.len(), 4);
        assert_eq!(
            contents.mime_types,
            [
                "text/plain",
                "application/json",
                "image/png",
                "text/markdown"
            ]
        );
        assert_eq!(contents.files[0].name, "a.txt");
        assert_eq!(&*contents.files[0].data, b"abc");
        assert_eq!(contents.files[1].name, "b.json");
        assert_eq!(&*contents.files[1].data, b"{}");
        assert_eq!(contents.files[2].name, "c.png");
        assert_eq!(&*contents.files[2].data, RED_1X1_PNG);
        assert_eq!(contents.files[2].size.width.0, 1);
        assert_eq!(contents.files[2].size.height.0, 1);
        assert_eq!(contents.files[3].name, "empty.md");
        assert!(contents.files[3].data.is_empty());
        assert_eq!(contents.files[3].len, 0);

        // Multi-file FileGroupDescriptorA fallback.
        let (multi_a, calls_a) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_a,
                -1,
                fgd_a_bytes(&[
                    descriptor_a(b"first.csv", None, Some(7), None),
                    descriptor_a(b"second.bin", None, None, None),
                ]),
            ),
            MockFormat::stream(cf_contents, 0, b"a,b\n1,2".to_vec()),
            MockFormat::hglobal(cf_contents, 1, vec![1, 2, 3, 4]),
        ]);
        let (accepted, entered) = read_enter(&multi_a);
        assert!(accepted);
        assert!(entered.is_empty());
        assert!(calls_a.borrow().is_empty());
        let DropData::Files(files) = read_drop(&multi_a) else {
            panic!("expected ANSI promised drop");
        };
        let Some(EventPayload::FileContents(contents)) = build_files_payload(files, at) else {
            panic!("expected FileContents payload");
        };
        assert_eq!(contents.files.len(), 2);
        assert_eq!(contents.files[0].name, "first.csv");
        assert_eq!(contents.files[0].mime, "text/csv");
        assert_eq!(&*contents.files[0].data, b"a,b\n1,2");
        assert_eq!(contents.files[1].name, "second.bin");
        assert_eq!(contents.files[1].mime, "application/octet-stream");
        assert_eq!(&*contents.files[1].data, &[1, 2, 3, 4]);
    }

    #[test]
    fn promised_single_item_falls_back_to_minus_one_lindex_and_multi_item_does_not() {
        let cf_desc_w = reg_cf(CFSTR_FILEDESCRIPTORW);
        let cf_contents = reg_cf(CFSTR_FILECONTENTS);
        let at = drop_at(4.0, 8.0);

        // Single-item source that serves CFSTR_FILECONTENTS only at lindex = -1.
        let (single, calls) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w("solo.txt", None, None, None)]),
            ),
            MockFormat::stream(cf_contents, -1, b"fallback-lindex".to_vec()),
        ]);
        let (accepted, entered) = read_enter(&single);
        assert!(accepted);
        assert!(entered.is_empty());
        assert!(calls.borrow().is_empty());

        let DropData::Files(files) = read_drop(&single) else {
            panic!("expected single-item lindex=-1 promised drop");
        };
        let Some(EventPayload::FileContents(contents)) = build_files_payload(files, at) else {
            panic!("expected FileContents payload");
        };
        assert_eq!(contents.files.len(), 1);
        assert_eq!(contents.files[0].name, "solo.txt");
        assert_eq!(&*contents.files[0].data, b"fallback-lindex");
        assert!(calls.borrow().contains(&(cf_contents, -1)));

        // Multi-item source must NOT fall back to lindex = -1 for missing item 1.
        let (multi, multi_calls) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[
                    descriptor_w("zero.txt", None, None, None),
                    descriptor_w("one.txt", None, None, None),
                ]),
            ),
            MockFormat::stream(cf_contents, 0, b"item0".to_vec()),
            MockFormat::stream(cf_contents, -1, b"wrong-item".to_vec()),
        ]);
        let DropData::Files(files) = read_drop(&multi) else {
            panic!("expected multi-item promised drop");
        };
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "zero.txt");
        assert!(!multi_calls.borrow().contains(&(cf_contents, -1)));
    }

    #[test]
    fn promised_files_precedence_and_deduplication() {
        let cf_desc_w = reg_cf(CFSTR_FILEDESCRIPTORW);
        let cf_contents = reg_cf(CFSTR_FILECONTENTS);
        let cf_png = reg_cf(windows::core::w!("PNG"));
        let cf_url_w = reg_cf(CFSTR_INETURLW);
        let at = drop_at(9.0, 12.0);

        // 1. Readable CF_HDROP beats promised files without reading descriptor/contents.
        let temp_path = unique_temp_path("precedence-readable", "txt");
        std::fs::write(&temp_path, b"disk").unwrap();
        let expected_uri: String = url::Url::from_file_path(&temp_path).unwrap().into();
        let (readable_hdrop, calls) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(CF_HDROP.0, -1, hdrop_bytes(&[&temp_path.to_string_lossy()])),
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w("virtual.txt", None, None, None)]),
            ),
            MockFormat::stream(cf_contents, 0, b"virtual".to_vec()),
        ]);
        let (accepted, entered) = read_enter(&readable_hdrop);
        assert!(accepted);
        assert_eq!(entered.uris, [expected_uri.as_str()]);
        assert!(entered.mime_types.is_empty());
        assert!(entered.links.is_empty());
        assert!(
            !calls
                .borrow()
                .iter()
                .any(|&(cf, _)| cf == cf_desc_w || cf == cf_contents)
        );
        match read_drop(&readable_hdrop) {
            DropData::Urls(offered) => assert_eq!(offered.uris, [expected_uri.as_str()]),
            _ => panic!("expected readable CF_HDROP to beat promised files"),
        }
        assert!(
            !calls
                .borrow()
                .iter()
                .any(|&(cf, _)| cf == cf_desc_w || cf == cf_contents)
        );

        // 2. Readable file: URL beats promised files.
        let (readable_url, url_calls) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(cf_url_w, -1, wide_nul(&expected_uri)),
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w("virtual.txt", None, None, None)]),
            ),
            MockFormat::stream(cf_contents, 0, b"virtual".to_vec()),
        ]);
        let (accepted, entered) = read_enter(&readable_url);
        assert!(accepted);
        assert_eq!(entered.uris, [expected_uri.as_str()]);
        match read_drop(&readable_url) {
            DropData::Urls(offered) => assert_eq!(offered.uris, [expected_uri.as_str()]),
            _ => panic!("expected readable file: URL to beat promised files"),
        }
        assert!(
            !url_calls
                .borrow()
                .iter()
                .any(|&(cf, _)| cf == cf_desc_w || cf == cf_contents)
        );
        let _ = std::fs::remove_file(&temp_path);

        // 3. Unreadable CF_HDROP + promised files -> delivers promised files only.
        let (unreadable_plus_promised, unread_calls) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                CF_HDROP.0,
                -1,
                hdrop_bytes(&[r"C:\nonexistent-nsh-drop\missing.txt"]),
            ),
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w("promised.txt", None, None, None)]),
            ),
            MockFormat::stream(cf_contents, 0, b"real-content".to_vec()),
        ]);
        let (accepted, entered) = read_enter(&unreadable_plus_promised);
        assert!(accepted);
        assert!(entered.is_empty());
        assert!(
            !unread_calls
                .borrow()
                .iter()
                .any(|&(cf, _)| cf == cf_desc_w || cf == cf_contents)
        );
        let DropData::Files(files) = read_drop(&unreadable_plus_promised) else {
            panic!("expected promised files over unreadable CF_HDROP");
        };
        let Some(EventPayload::FileContents(contents)) = build_files_payload(files, at) else {
            panic!("expected FileContents");
        };
        assert!(contents.uris.is_empty());
        assert!(contents.links.is_empty());
        assert_eq!(contents.files.len(), 1);
        assert_eq!(contents.files[0].name, "promised.txt");
        assert_eq!(&*contents.files[0].data, b"real-content");

        // 4. Promised files beat inline PNG and web link (no duplicates).
        let (promised_over_image_and_link, pil_calls) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w("doc.pdf", None, None, None)]),
            ),
            MockFormat::stream(cf_contents, 0, b"%PDF-1.7".to_vec()),
            MockFormat::hglobal(cf_png, -1, RED_1X1_PNG.to_vec()),
            MockFormat::hglobal(cf_url_w, -1, wide_nul("https://example.com/doc.pdf")),
        ]);
        let (accepted, entered) = read_enter(&promised_over_image_and_link);
        assert!(accepted);
        assert!(entered.is_empty());
        assert!(
            !pil_calls
                .borrow()
                .iter()
                .any(|&(cf, _)| cf == cf_contents || cf == cf_png),
            "DragEnter must not read CFSTR_FILECONTENTS or inline images"
        );
        let DropData::Files(files) = read_drop(&promised_over_image_and_link) else {
            panic!("expected promised files to beat inline image and web link");
        };
        let Some(EventPayload::FileContents(contents)) = build_files_payload(files, at) else {
            panic!("expected FileContents");
        };
        assert!(contents.uris.is_empty());
        assert!(contents.links.is_empty());
        assert_eq!(contents.mime_types, ["application/pdf"]);
        assert_eq!(contents.files.len(), 1);
        assert_eq!(contents.files[0].name, "doc.pdf");
        assert_eq!(&*contents.files[0].data, b"%PDF-1.7");
    }

    #[test]
    fn promised_files_enforce_size_limits_without_oversized_reads() {
        let cf_desc_w = reg_cf(CFSTR_FILEDESCRIPTORW);
        let cf_contents = reg_cf(CFSTR_FILECONTENTS);
        let at = drop_at(1.0, 1.0);

        // 1. FD_FILESIZE > limit records TooLarge without calling GetData(CFSTR_FILECONTENTS).
        let (declared_big, calls) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w("huge.pdf", None, Some(1024), None)]),
            ),
            MockFormat::stream(cf_contents, 0, vec![b'x'; 1024]),
        ]);
        let DropData::Files(files) = read_drop_limited(&declared_big, 16) else {
            panic!("expected TooLarge promised file");
        };
        assert!(
            !calls.borrow().iter().any(|&(cf, _)| cf == cf_contents),
            "FD_FILESIZE > limit must not call GetData(CFSTR_FILECONTENTS)"
        );
        let Some(EventPayload::FileContents(contents)) = build_files_payload(files, at) else {
            panic!("expected FileContents");
        };
        assert_eq!(contents.files.len(), 1);
        assert_eq!(contents.files[0].name, "huge.pdf");
        assert_eq!(contents.files[0].mime, "application/pdf");
        assert_eq!(contents.files[0].len, 1024);
        assert!(contents.files[0].data.is_empty());
        assert_eq!(
            contents.files[0].status,
            nsh_core::picker::PickedStatus::TooLarge
        );

        // 2. Streaming read without Stat > limit reports TooLarge without unbounded copies.
        let dropped = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (stream_big, _) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w("stream.txt", None, None, None)]),
            ),
            MockFormat {
                cf: cf_contents,
                lindex: 0,
                tymed: TYMED_ISTREAM,
                carrier: MockCarrier::TrackedStream {
                    bytes: vec![b'a'; 64],
                    fail_stat: true,
                    fail_read: false,
                    chunk_limit: Some(5),
                    dropped: dropped.clone(),
                },
            },
        ]);
        let DropData::Files(files) = read_drop_limited(&stream_big, 16) else {
            panic!("expected TooLarge from streaming read");
        };
        assert_eq!(dropped.load(std::sync::atomic::Ordering::Relaxed), 1);
        let Some(EventPayload::FileContents(contents)) = build_files_payload(files, at) else {
            panic!("expected FileContents");
        };
        assert_eq!(
            contents.files[0].status,
            nsh_core::picker::PickedStatus::TooLarge
        );
        assert!(contents.files[0].data.is_empty());
        assert!(contents.files[0].len > 16);

        // 3. HGLOBAL without FD_FILESIZE > limit reports TooLarge.
        let (hglobal_big, _) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w("mem.bin", None, None, None)]),
            ),
            MockFormat::hglobal(cf_contents, 0, vec![0xAB; 64]),
        ]);
        let DropData::Files(files) = read_drop_limited(&hglobal_big, 16) else {
            panic!("expected TooLarge from HGLOBAL");
        };
        let Some(EventPayload::FileContents(contents)) = build_files_payload(files, at) else {
            panic!("expected FileContents");
        };
        assert_eq!(
            contents.files[0].status,
            nsh_core::picker::PickedStatus::TooLarge
        );
        assert!(contents.files[0].data.is_empty());
        assert!(contents.files[0].len >= 64);

        // 4. TYMED_FILE without FD_FILESIZE > limit reports TooLarge and releases file.
        let big_file = unique_temp_path("oversized-tymed-file", "dat");
        std::fs::write(&big_file, vec![0xCD; 64]).unwrap();
        let (file_big, _) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w("disk.bin", None, None, None)]),
            ),
            MockFormat::file(cf_contents, 0, big_file.clone()),
        ]);
        let DropData::Files(files) = read_drop_limited(&file_big, 16) else {
            panic!("expected TooLarge from TYMED_FILE");
        };
        assert!(
            !big_file.exists(),
            "oversized TYMED_FILE should be released"
        );
        let Some(EventPayload::FileContents(contents)) = build_files_payload(files, at) else {
            panic!("expected FileContents");
        };
        assert_eq!(
            contents.files[0].status,
            nsh_core::picker::PickedStatus::TooLarge
        );
        assert!(contents.files[0].data.is_empty());
        assert_eq!(contents.files[0].len, 64);

        // 5. Total drop byte budget applies across multiple promised files:
        //    files exceeding remaining budget report TooLarge without consuming
        //    remaining capacity, while later smaller or 0-byte files still read.
        let (multi_budget, budget_calls) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[
                    descriptor_w("a.bin", None, Some(6), None),
                    descriptor_w("b-declared.bin", None, Some(6), None),
                    descriptor_w("c-stream.bin", None, None, None),
                    descriptor_w("d-fits.bin", None, Some(4), None),
                    descriptor_w("e-over.bin", None, Some(1), None),
                    descriptor_w("f-empty.txt", None, None, None),
                ]),
            ),
            MockFormat::stream(cf_contents, 0, vec![1u8; 6]),
            MockFormat::stream(cf_contents, 1, vec![2u8; 6]),
            MockFormat::stream(cf_contents, 2, vec![3u8; 6]),
            MockFormat::stream(cf_contents, 3, vec![4u8; 4]),
            MockFormat::stream(cf_contents, 4, vec![5u8; 1]),
            MockFormat::stream(cf_contents, 5, Vec::new()),
        ]);
        let DropData::Files(files) = read_drop_limited(&multi_budget, 10) else {
            panic!("expected multi-file budgeted promised files");
        };
        assert!(
            !budget_calls.borrow().contains(&(cf_contents, 1)),
            "declared size over remaining budget must not call GetData(CFSTR_FILECONTENTS)"
        );
        assert!(
            !budget_calls.borrow().contains(&(cf_contents, 4)),
            "declared size over exhausted budget must not call GetData(CFSTR_FILECONTENTS)"
        );
        let Some(EventPayload::FileContents(contents)) = build_files_payload(files, at) else {
            panic!("expected FileContents");
        };
        assert_eq!(contents.files.len(), 6);
        assert_eq!(
            contents.files[0].status,
            nsh_core::picker::PickedStatus::Read
        );
        assert_eq!(contents.files[0].len, 6);
        assert_eq!(
            contents.files[1].status,
            nsh_core::picker::PickedStatus::TooLarge
        );
        assert_eq!(contents.files[1].len, 6);
        assert_eq!(
            contents.files[2].status,
            nsh_core::picker::PickedStatus::TooLarge
        );
        assert_eq!(
            contents.files[3].status,
            nsh_core::picker::PickedStatus::Read
        );
        assert_eq!(contents.files[3].len, 4);
        assert_eq!(
            contents.files[4].status,
            nsh_core::picker::PickedStatus::TooLarge
        );
        assert_eq!(contents.files[4].len, 1);
        assert_eq!(
            contents.files[5].status,
            nsh_core::picker::PickedStatus::Read
        );
        assert_eq!(contents.files[5].len, 0);
    }

    #[test]
    fn chromium_link_drag_with_url_shortcut_promise_delivers_web_link() {
        let cf_desc_w = reg_cf(CFSTR_FILEDESCRIPTORW);
        let cf_contents = reg_cf(CFSTR_FILECONTENTS);
        let cf_url_w = reg_cf(CFSTR_INETURLW);
        let cf_png = reg_cf(windows::core::w!("PNG"));
        let at = drop_at(14.0, 22.0);
        let shortcut = b"[InternetShortcut]\r\nURL=https://example.com/article\r\n".to_vec();

        // 1. Chromium/Edge link drag: UniformResourceLocatorW + `<Title>.url`
        //    promised file -> enters and drops as `links`, never reading contents.
        let (chrome_link, calls) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w(
                    "Example Article.url",
                    None,
                    Some(shortcut.len() as u64),
                    None,
                )]),
            ),
            MockFormat::hglobal(cf_contents, 0, shortcut.clone()),
            MockFormat::hglobal(cf_url_w, -1, wide_nul("https://example.com/article")),
        ]);
        let (accepted, entered) = read_enter(&chrome_link);
        assert!(accepted);
        assert!(entered.uris.is_empty());
        assert!(entered.mime_types.is_empty());
        assert_eq!(entered.links, ["https://example.com/article"]);
        assert!(
            !calls.borrow().iter().any(|&(cf, _)| cf == cf_contents),
            "DragEnter must not read CFSTR_FILECONTENTS for a browser link drag"
        );
        match read_drop(&chrome_link) {
            DropData::Urls(offered) => {
                assert!(offered.uris.is_empty());
                assert_eq!(offered.links, ["https://example.com/article"]);
                let EventPayload::FileContents(contents) = offered.drop_payload(at) else {
                    panic!("expected FileContents link payload");
                };
                assert!(contents.files.is_empty());
                assert_eq!(contents.links, ["https://example.com/article"]);
            }
            _ => panic!("expected Chromium link drag to deliver web link, not .url file"),
        }
        assert!(
            !calls.borrow().iter().any(|&(cf, _)| cf == cf_contents),
            "Drop must not read CFSTR_FILECONTENTS for a .url-only browser link drag"
        );

        // 2. Uppercase `.URL` shortcut paired with an inline image and web link
        //    falls through the shortcut promise so the inline image wins over the link.
        let (linked_image, img_calls) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w("Docs.URL", None, None, None)]),
            ),
            MockFormat::hglobal(cf_contents, 0, shortcut.clone()),
            MockFormat::hglobal(cf_png, -1, RED_1X1_PNG.to_vec()),
            MockFormat::hglobal(cf_url_w, -1, wide_nul("https://example.com/docs")),
        ]);
        let (accepted, entered) = read_enter(&linked_image);
        assert!(accepted);
        assert_eq!(entered.mime_types, ["image/png"]);
        assert!(entered.links.is_empty());
        assert!(!img_calls.borrow().iter().any(|&(cf, _)| cf == cf_contents));
        match read_drop(&linked_image) {
            DropData::Image { image, .. } => match image {
                TakenImage::Ready { mime, .. } => assert_eq!(mime, "image/png"),
                _ => panic!("expected ready inline PNG"),
            },
            _ => panic!("expected inline image after ignoring .URL shortcut promise"),
        }
        assert!(!img_calls.borrow().iter().any(|&(cf, _)| cf == cf_contents));

        // 3. A promised group containing real files alongside a `.url` shortcut
        //    is not `.url`-only and stays a promised-file drop.
        let (mixed, _) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[
                    descriptor_w("report.pdf", None, None, None),
                    descriptor_w("Reference.url", None, None, None),
                ]),
            ),
            MockFormat::stream(cf_contents, 0, b"%PDF-1.7".to_vec()),
            MockFormat::stream(cf_contents, 1, shortcut.clone()),
            MockFormat::hglobal(cf_url_w, -1, wide_nul("https://example.com/report")),
        ]);
        let (accepted, entered) = read_enter(&mixed);
        assert!(accepted);
        assert!(entered.is_empty());
        let DropData::Files(files) = read_drop(&mixed) else {
            panic!("expected mixed promised group to deliver files");
        };
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["report.pdf", "Reference.url"]);

        // 4. A standalone `.url` promised file without a web link (e.g. dragged
        //    out of a ZIP archive) still delivers as a promised file.
        let (zip_url, zip_calls) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w("bookmark.url", None, None, None)]),
            ),
            MockFormat::stream(cf_contents, 0, shortcut.clone()),
        ]);
        let (accepted, entered) = read_enter(&zip_url);
        assert!(accepted);
        assert!(entered.is_empty());
        assert!(
            zip_calls.borrow().is_empty(),
            "non-link promised drag must make zero GetData calls on DragEnter"
        );
        let DropData::Files(files) = read_drop(&zip_url) else {
            panic!("expected standalone .url promised file to deliver in files");
        };
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "bookmark.url");
        assert_eq!(&*files[0].data, shortcut.as_slice());
    }

    #[test]
    fn promised_descriptor_validation_directory_skipping_limit_and_name_sanitization() {
        let cf_desc_w = reg_cf(CFSTR_FILEDESCRIPTORW);
        let cf_contents = reg_cf(CFSTR_FILECONTENTS);

        // Corrupt / truncated / cItems == 0 / overflow cItems.
        assert!(parse_wide_descriptors(&[], 100).is_none());
        assert!(parse_wide_descriptors(&[1, 0, 0], 100).is_none());
        let mut truncated = fgd_w_bytes(&[descriptor_w("a.txt", None, None, None)]);
        truncated.pop();
        assert!(parse_wide_descriptors(&truncated, 100).is_none());
        assert!(parse_wide_descriptors(&u32::MAX.to_le_bytes(), 100).is_none());
        let mut overflow = Vec::new();
        overflow.extend_from_slice(&(u32::MAX / 2).to_le_bytes());
        overflow.extend_from_slice(&[0u8; 64]);
        assert!(parse_wide_descriptors(&overflow, 100).is_none());
        assert!(parse_ansi_descriptors(&u32::MAX.to_le_bytes(), 100).is_none());

        let zero_items = parse_wide_descriptors(&0u32.to_le_bytes(), 100).unwrap();
        assert!(zero_items.items.is_empty());

        // Directory skipping preserves original lindex and skips GetData on directories.
        let (with_dirs, dir_calls) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[
                    descriptor_w("folder", Some(FILE_ATTRIBUTE_DIRECTORY), None, None),
                    descriptor_w(r"folder\..\..\secret.txt", None, None, None),
                    descriptor_w("nested", Some(FILE_ATTRIBUTE_DIRECTORY), None, None),
                    descriptor_w("..", None, None, None),
                    descriptor_w(r"C:\Windows\System32\calc.txt", None, None, None),
                    descriptor_w("C:drive-rel.log", None, None, None),
                    descriptor_w("C:", None, None, None),
                    descriptor_w("   ", None, None, None),
                    descriptor_w("dir/", None, None, None),
                ]),
            ),
            MockFormat::stream(cf_contents, 0, b"should-not-read-dir".to_vec()),
            MockFormat::stream(cf_contents, 1, b"1".to_vec()),
            MockFormat::stream(cf_contents, 3, b"3".to_vec()),
            MockFormat::stream(cf_contents, 4, b"4".to_vec()),
            MockFormat::stream(cf_contents, 5, b"5".to_vec()),
            MockFormat::stream(cf_contents, 6, b"6".to_vec()),
            MockFormat::stream(cf_contents, 7, b"7".to_vec()),
            MockFormat::stream(cf_contents, 8, b"8".to_vec()),
        ]);
        let DropData::Files(files) = read_drop(&with_dirs) else {
            panic!("expected promised files after skipping directories");
        };
        assert!(!dir_calls.borrow().contains(&(cf_contents, 0)));
        assert!(!dir_calls.borrow().contains(&(cf_contents, 2)));
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "secret.txt",
                "file-2",
                "calc.txt",
                "drive-rel.log",
                "file-5",
                "file-6",
                "file-7",
            ]
        );
        assert_eq!(sanitize_promised_name("ok\0ignored.txt", 1), "ok");
        assert_eq!(sanitize_promised_name("a\r\nb.txt", 1), "ab.txt");
        assert_eq!(sanitize_promised_name(".", 9), "file-9");
        assert_eq!(sanitize_promised_name("sub/..", 4), "file-4");

        // cItems cap against FilePickRequest::new(true, 0).limit (MAX_PICKED = 100).
        let limit = FilePickRequest::new(true, 0).limit as usize;
        let total = limit + 5;
        let descs: Vec<_> = (0..total)
            .map(|i| descriptor_w(&format!("f{i}.txt"), None, Some(1), None))
            .collect();
        let mut formats = vec![MockFormat::hglobal(cf_desc_w, -1, fgd_w_bytes(&descs))];
        for i in 0..total {
            formats.push(MockFormat::stream(cf_contents, i as i32, vec![b'x']));
        }
        let (many, many_calls) = MockDataObject::from_formats(formats);
        let DropData::Files(files) = read_drop(&many) else {
            panic!("expected capped promised files");
        };
        assert_eq!(files.len(), limit);
        assert!(
            many_calls
                .borrow()
                .iter()
                .filter(|&&(cf, _)| cf == cf_contents)
                .all(|&(_, idx)| (idx as usize) < limit)
        );
    }

    #[test]
    fn promised_files_partial_failure_keeps_readable_and_total_failure_falls_back() {
        let cf_desc_w = reg_cf(CFSTR_FILEDESCRIPTORW);
        let cf_desc_a = reg_cf(CFSTR_FILEDESCRIPTORA);
        let cf_contents = reg_cf(CFSTR_FILECONTENTS);
        let cf_png = reg_cf(windows::core::w!("PNG"));
        let cf_url_w = reg_cf(CFSTR_INETURLW);

        // 1. Partial read failure keeps readable items in order.
        let (partial, _) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[
                    descriptor_w("ok0.txt", None, None, None),
                    descriptor_w("fail1.txt", None, None, None),
                    descriptor_w("ok2.txt", None, None, None),
                ]),
            ),
            MockFormat::stream(cf_contents, 0, b"zero".to_vec()),
            MockFormat {
                cf: cf_contents,
                lindex: 1,
                tymed: TYMED_ISTREAM,
                carrier: MockCarrier::Error(windows::Win32::Foundation::E_FAIL),
            },
            MockFormat::hglobal(cf_contents, 2, b"two".to_vec()),
        ]);
        let DropData::Files(files) = read_drop(&partial) else {
            panic!("expected partial promised files");
        };
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].name, "ok0.txt");
        assert_eq!(&*files[0].data, b"zero");
        assert_eq!(files[1].name, "ok2.txt");
        assert_eq!(&*files[1].data, b"two");

        // 2. Corrupt FileGroupDescriptorW falls back to valid FileGroupDescriptorA.
        let (wide_corrupt_ansi_ok, _) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(cf_desc_w, -1, vec![0xFF, 0xFF, 0xFF, 0xFF]),
            MockFormat::hglobal(
                cf_desc_a,
                -1,
                fgd_a_bytes(&[descriptor_a(b"ansi.txt", None, None, None)]),
            ),
            MockFormat::stream(cf_contents, 0, b"ansi-ok".to_vec()),
        ]);
        let DropData::Files(files) = read_drop(&wide_corrupt_ansi_ok) else {
            panic!("expected FileGroupDescriptorA fallback");
        };
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "ansi.txt");
        assert_eq!(&*files[0].data, b"ansi-ok");

        // 3. Total promised failure falls back to inline PNG (over web link).
        let (fallback_image, _) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w(
                    "dir",
                    Some(FILE_ATTRIBUTE_DIRECTORY),
                    None,
                    None,
                )]),
            ),
            MockFormat::stream(cf_contents, 0, b"ignored".to_vec()),
            MockFormat::hglobal(cf_png, -1, RED_1X1_PNG.to_vec()),
            MockFormat::hglobal(cf_url_w, -1, wide_nul("https://example.com/fallback")),
        ]);
        match read_drop(&fallback_image) {
            DropData::Image { image, .. } => match image {
                TakenImage::Ready { mime, .. } => assert_eq!(mime, "image/png"),
                _ => panic!("expected ready PNG fallback"),
            },
            _ => panic!("expected inline image fallback when promised items are all directories"),
        }

        // 4. Total promised failure + corrupt PNG falls back to web link.
        let (fallback_link, _) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                cf_desc_w,
                -1,
                fgd_w_bytes(&[descriptor_w("broken.txt", None, None, None)]),
            ),
            MockFormat {
                cf: cf_contents,
                lindex: 0,
                tymed: TYMED_ISTREAM,
                carrier: MockCarrier::Error(windows::Win32::Foundation::E_FAIL),
            },
            MockFormat::hglobal(cf_png, -1, b"not png".to_vec()),
            MockFormat::hglobal(cf_url_w, -1, wide_nul("https://example.com/page")),
        ]);
        match read_drop(&fallback_link) {
            DropData::Urls(offered) => {
                assert!(offered.uris.is_empty());
                assert_eq!(offered.links, ["https://example.com/page"]);
            }
            _ => panic!("expected web link fallback"),
        }

        // 5. Total promised failure + unreadable CF_HDROP preserves the unreadable URI.
        let (fallback_uri, _) = MockDataObject::from_formats(vec![
            MockFormat::hglobal(
                CF_HDROP.0,
                -1,
                hdrop_bytes(&[r"C:\nonexistent-nsh-drop\kept.txt"]),
            ),
            MockFormat::hglobal(cf_desc_w, -1, 0u32.to_le_bytes().to_vec()),
            MockFormat::stream(cf_contents, 0, b"unused".to_vec()),
        ]);
        match read_drop(&fallback_uri) {
            DropData::Urls(offered) => {
                assert_eq!(offered.uris, ["file:///C:/nonexistent-nsh-drop/kept.txt"]);
                assert!(offered.links.is_empty());
            }
            _ => panic!("expected unreadable CF_HDROP URI fallback"),
        }
    }

    #[test]
    fn broken_dib_png_conversion_preserves_unreadable_uri_and_web_link_fallbacks() {
        let cf_url_w = reg_cf(CFSTR_INETURLW);
        let at = drop_at(7.0, 9.0);

        // Valid 40-byte BITMAPINFOHEADER that passes `bmp_file` wrapping into
        // `TakenImage::NeedsPng` but fails WIC/image PNG decoding.
        let mut broken_dib = vec![0u8; 40];
        broken_dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        broken_dib[14..16].copy_from_slice(&99u16.to_le_bytes());
        broken_dib[16..20].copy_from_slice(&99u32.to_le_bytes());

        // 1. Unreadable CF_HDROP URI + broken CF_DIB preserves the CF_HDROP URI.
        let (hdrop_dib, _) = MockDataObject::object(vec![
            MockEntry {
                cf: CF_HDROP.0,
                tymed: TYMED_HGLOBAL,
                bytes: hdrop_bytes(&[r"C:\nonexistent-nsh-drop\broken.bmp"]),
            },
            MockEntry {
                cf: CF_DIB.0,
                tymed: TYMED_HGLOBAL,
                bytes: broken_dib.clone(),
            },
        ]);
        let DropData::Image { image, fallback } = read_drop(&hdrop_dib) else {
            panic!("expected NeedsPng image drop");
        };
        assert_eq!(
            build_image_payload(image, fallback, at),
            Some(EventPayload::FileDropAt {
                uris: vec!["file:///C:/nonexistent-nsh-drop/broken.bmp".to_owned()],
                page_position: at.position,
                modifiers: at.modifiers,
            })
        );

        // 2. Unreadable file: URL + broken CF_DIB preserves the file: URL.
        let (file_url_dib, _) = MockDataObject::object(vec![
            MockEntry {
                cf: cf_url_w,
                tymed: TYMED_HGLOBAL,
                bytes: wide_nul("file:///C:/nonexistent-nsh-drop/link.bmp"),
            },
            MockEntry {
                cf: CF_DIB.0,
                tymed: TYMED_HGLOBAL,
                bytes: broken_dib.clone(),
            },
        ]);
        let DropData::Image { image, fallback } = read_drop(&file_url_dib) else {
            panic!("expected NeedsPng image drop");
        };
        assert_eq!(
            build_image_payload(image, fallback, at),
            Some(EventPayload::FileDropAt {
                uris: vec!["file:///C:/nonexistent-nsh-drop/link.bmp".to_owned()],
                page_position: at.position,
                modifiers: at.modifiers,
            })
        );

        // 3. Web link + broken CF_DIB preserves the web link.
        let (web_dib, _) = MockDataObject::object(vec![
            MockEntry {
                cf: cf_url_w,
                tymed: TYMED_HGLOBAL,
                bytes: wide_nul("https://example.com/broken.bmp"),
            },
            MockEntry {
                cf: CF_DIB.0,
                tymed: TYMED_HGLOBAL,
                bytes: broken_dib,
            },
        ]);
        let DropData::Image { image, fallback } = read_drop(&web_dib) else {
            panic!("expected NeedsPng image drop");
        };
        assert_eq!(
            build_image_payload(image, fallback, at),
            Some(EventPayload::FileContents(Box::new(
                FileContents::new(Vec::new(), Vec::new(), Some(at.position))
                    .with_links(vec!["https://example.com/broken.bmp".to_owned()])
                    .with_modifiers(at.modifiers),
            )))
        );
    }

    #[test]
    fn promised_stream_and_file_mediums_release_cleanly_on_all_paths() {
        let cf_desc_w = reg_cf(CFSTR_FILEDESCRIPTORW);
        let cf_contents = reg_cf(CFSTR_FILECONTENTS);

        // Success, Stat-based TooLarge, streaming TooLarge, and Read error all
        // release their IStream exactly once via ReleaseStgMedium.
        for (fail_stat, fail_read, bytes, limit, expect_files) in [
            (false, false, b"small".to_vec(), 32, true),
            (false, false, vec![b'x'; 64], 16, true),
            (true, false, vec![b'y'; 64], 16, true),
            (false, true, b"err".to_vec(), 32, false),
        ] {
            let dropped = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (data, _) = MockDataObject::from_formats(vec![
                MockFormat::hglobal(
                    cf_desc_w,
                    -1,
                    fgd_w_bytes(&[descriptor_w("tracked.txt", None, None, None)]),
                ),
                MockFormat {
                    cf: cf_contents,
                    lindex: 0,
                    tymed: TYMED_ISTREAM,
                    carrier: MockCarrier::TrackedStream {
                        bytes,
                        fail_stat,
                        fail_read,
                        chunk_limit: Some(4),
                        dropped: dropped.clone(),
                    },
                },
            ]);
            let drop = read_drop_limited(&data, limit);
            assert_eq!(matches!(drop, DropData::Files(_)), expect_files);
            assert_eq!(
                dropped.load(std::sync::atomic::Ordering::Relaxed),
                1,
                "IStream must be released exactly once"
            );
        }
    }

    /// A view in `root` that takes text and hears where it is.
    fn listen_text(root: &NshView, id: NodeId) -> NshView {
        let area = crate::geom::rect(0., 0., 400., 300.);
        root.state_mut().frame = area;
        let view = NshView::new(id, ViewKind::View);
        view.insert_before(root, None);
        {
            let mut state = view.state_mut();
            state.frame = area;
            for kind in [
                EventKind::TextDrop,
                EventKind::FileDragEnter,
                EventKind::FileDragOver,
                EventKind::FileDragLeave,
            ] {
                state.events.set(kind, true);
            }
        }
        view
    }

    /// Drags `entries` in and drops them: the effect of each, and what the
    /// views heard.
    fn drag_and_drop(
        surface: &Rc<Surface>,
        hwnd: HWND,
        entries: Vec<MockEntry>,
    ) -> (
        DROPEFFECT,
        DROPEFFECT,
        Vec<(NodeId, EventKind, EventPayload)>,
    ) {
        let (target, at) = destination(surface, ROOT_ID, hwnd);
        let (data, calls) = MockDataObject::object(entries);
        surface.take_events();
        let (mut over, mut dropped) = (DROPEFFECT_COPY, DROPEFFECT_COPY);
        // SAFETY: the destination and the data object live on this thread.
        unsafe {
            target.DragEnter(&data, MK_LBUTTON, at, &mut over).unwrap();
            assert!(
                !calls.borrow().iter().any(|cf| text_formats().contains(cf)),
                "text is not read before the drop"
            );
            target
                .Drop(&data, MODIFIERKEYS_FLAGS(0), at, &mut dropped)
                .unwrap();
        }
        (over, dropped, surface.take_events())
    }

    fn entry(cf: u16, bytes: impl Into<Vec<u8>>) -> MockEntry {
        MockEntry {
            cf,
            tymed: TYMED_HGLOBAL,
            bytes: bytes.into(),
        }
    }

    #[test]
    fn text_drops_with_its_html_on_the_view_that_takes_it() {
        use EventKind::{FileDragLeave, FileDragOver, FileDrop, TextDrop};
        let app = crate::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        let editor = listen_text(&surface.root, 2);
        events_changed(surface, &editor);
        surface.record_events();
        let html = nsh_core::platform::clipboard::cf_html("<b>h\u{e9}</b>");
        let text = || entry(CF_UNICODETEXT.0, wide_nul("h\u{e9}\r\nx"));
        let rich = || vec![text(), entry(html_cf(), html.clone())];
        let kinds = |events: &[(NodeId, EventKind, EventPayload)]| {
            events.iter().map(|e| (e.0, e.1)).collect::<Vec<_>>()
        };
        let dropped = |events: &[(NodeId, EventKind, EventPayload)]| {
            events.iter().find_map(|(_, _, payload)| match payload {
                EventPayload::TextDrop(d) => Some((d.text.clone(), d.html.clone())),
                _ => None,
            })
        };

        let (over, drop, events) = drag_and_drop(surface, app.hwnd(), rich());
        assert_eq!((over, drop), (DROPEFFECT_COPY, DROPEFFECT_COPY));
        // The release reports its keys: the button is up.
        let heard: Vec<_> = kinds(&events)
            .into_iter()
            .filter(|(_, kind)| *kind != FileDragOver)
            .collect();
        assert_eq!(heard, [(2, TextDrop), (2, FileDragLeave)]);
        assert!(events.iter().any(|e| e.1 == FileDragOver));
        assert_eq!(
            dropped(&events),
            Some(("h\u{e9}\r\nx".into(), "<b>h\u{e9}</b>".into()))
        );

        // The code page's text, when there is no other.
        let (_, _, events) =
            drag_and_drop(surface, app.hwnd(), vec![entry(CF_TEXT.0, *b"plain\0rest")]);
        assert_eq!(dropped(&events), Some(("plain".into(), String::new())));

        // Broken text and HTML drop nothing.
        let broken = vec![
            entry(CF_UNICODETEXT.0, [0u8, 0, 1]),
            entry(
                html_cf(),
                *b"Version:0.9\r\nStartFragment:9\r\nEndFragment:1\r\n",
            ),
        ];
        let (over, drop, events) = drag_and_drop(surface, app.hwnd(), broken);
        assert_eq!(over, DROPEFFECT_COPY);
        if dropped(&events).is_none() {
            assert_eq!(drop, DROPEFFECT_NONE);
        }

        // A link is text where nothing takes links, and files never are.
        let link = || {
            let mut entries = rich();
            entries.push(entry(
                reg_cf(CFSTR_INETURLW),
                wide_nul("https://example.com/"),
            ));
            entries
        };
        let (_, _, events) = drag_and_drop(surface, app.hwnd(), link());
        assert!(dropped(&events).is_some());
        let files = vec![text(), entry(CF_HDROP.0, hdrop_bytes(&["C:\\a.txt"]))];
        let (over, drop, events) = drag_and_drop(surface, app.hwnd(), files);
        assert_eq!((over, drop), (DROPEFFECT_NONE, DROPEFFECT_NONE));
        assert!(events.is_empty(), "{events:?}");

        // A view around it that takes links gets the link.
        surface.root.state_mut().events.set(FileDrop, true);
        let (_, _, events) = drag_and_drop(surface, app.hwnd(), link());
        assert_eq!(kinds(&events), [(ROOT_ID, FileDrop)]);
        surface.root.state_mut().events.set(FileDrop, false);

        // Disabled, it takes nothing.
        editor.state_mut().events.set(TextDrop, false);
        events_changed(surface, &editor);
        let (over, drop, events) = drag_and_drop(surface, app.hwnd(), rich());
        assert_eq!((over, drop), (DROPEFFECT_NONE, DROPEFFECT_NONE));
        assert!(events.is_empty(), "{events:?}");
    }

    #[test]
    fn dropped_text_past_the_limit_is_not_read() {
        let (data, _) = MockDataObject::object(vec![
            entry(CF_UNICODETEXT.0, wide_nul("four")),
            entry(
                html_cf(),
                nsh_core::platform::clipboard::cf_html(&"x".repeat(4096)),
            ),
        ]);
        assert!(matches!(read_text(&data, 4), DropData::Empty));
        let DropData::Text { text, html } = read_text(&data, 64) else {
            panic!("the text fits");
        };
        assert_eq!((text.as_str(), html.as_str()), ("four", ""));
    }
}
