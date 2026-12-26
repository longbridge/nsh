//! Shows a popover without waiting for a compositor that does not place it.
//!
//! GDK presents a popup on Wayland by dispatching the popup's own event queue
//! until its first `configure` came (`gdk_wayland_surface_present_popup`),
//! and serves nothing else meanwhile. sway sends none for a window in its
//! scratchpad, and tells the client nothing else of that either.
//!
//! sway's popups come from wlroots, which configures one at the end of the
//! turn of its event loop that took the popup's first commit, if at all. So
//! there the compositor is asked whether it is done: a `wl_display.sync` on
//! that same queue is answered in GDK's loop, and a few answers in a row
//! without a `configure` tell that none comes. The popup is then hidden, as
//! GDK does itself for `popup_done`, which ends the loop. A placed popup
//! costs one request more, and no wait.
//!
//! Only there: other compositors answer for hidden windows too, and may do
//! so late. Mutter's popup waits for the last frame of its parent, which the
//! GPU may still draw, while it answers a `sync` at once.

use std::{
    cell::{Cell, OnceCell},
    ffi::{CStr, c_char, c_int, c_void},
    ptr,
};

use gtk4::{self as gtk, gdk, glib, glib::translate::IntoGlib, prelude::*};

type Proxy = c_void;

/// `WL_DISPLAY_SYNC`.
const SYNC: u32 = 0;

/// The answers without a `configure` after which none comes. The first may
/// have left before the popup's commit and the second in the turn that took
/// it, before the `configure`; the others are to be sure.
const ANSWERS: u32 = 5;

/// A global of wlroots' own, not in Mutter, KWin, niri or COSMIC. sway hides
/// it from a sandboxed app (a Flatpak), whose popups GDK goes on waiting for.
const WLROOTS: &CStr = c"zwlr_export_dmabuf_manager_v1";

/// What this needs of libwayland and GDK, both loaded with GTK.
#[derive(Clone, Copy)]
struct Api {
    callback_interface: *const c_void,
    create_wrapper: unsafe extern "C" fn(*mut Proxy) -> *mut Proxy,
    destroy_wrapper: unsafe extern "C" fn(*mut Proxy),
    set_queue: unsafe extern "C" fn(*mut Proxy, *mut c_void),
    /// libwayland 1.23 and later.
    queue: Option<unsafe extern "C" fn(*mut Proxy) -> *mut c_void>,
    request: unsafe extern "C" fn(*mut Proxy, u32, *const c_void, u32, u32, ...) -> *mut Proxy,
    version: unsafe extern "C" fn(*mut Proxy) -> u32,
    add_listener: unsafe extern "C" fn(*mut Proxy, *const Listener, *mut c_void) -> c_int,
    destroy: unsafe extern "C" fn(*mut Proxy),
    dispatch_pending: unsafe extern "C" fn(*mut Proxy, *mut c_void) -> c_int,
    wl_display: unsafe extern "C" fn(*mut gdk::ffi::GdkDisplay) -> *mut Proxy,
    wl_surface: unsafe extern "C" fn(*mut gdk::ffi::GdkSurface) -> *mut Proxy,
}

/// `wl_callback_listener`.
#[repr(C)]
struct Listener {
    done: unsafe extern "C" fn(*mut c_void, *mut Proxy, u32),
}

static LISTENER: Listener = Listener { done: answered };

impl Api {
    /// `None` for a `display` whose popups need no asking. An app has one.
    fn get(display: &gdk::Display) -> Option<Api> {
        thread_local! {
            static API: OnceCell<Option<Api>> = const { OnceCell::new() };
        }
        API.with(|api| *api.get_or_init(|| Api::load(display)))
    }

    fn load(display: &gdk::Display) -> Option<Api> {
        /// The function `name` as a `T`. Not through `dlopen`, which takes
        /// longer for GTK than a popup takes to open.
        unsafe fn sym<T: Copy>(name: &CStr) -> Option<T> {
            // SAFETY: the caller names a function of type `T`.
            unsafe {
                let p = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
                (!p.is_null()).then(|| std::mem::transmute_copy::<*mut c_void, T>(&p))
            }
        }
        if !display.backend().is_wayland() {
            return None;
        }
        // SAFETY: libwayland's and GDK's own signatures; the libraries stay
        // loaded.
        unsafe {
            let has: unsafe extern "C" fn(*mut gdk::ffi::GdkDisplay, *const c_char) -> c_int =
                sym(c"gdk_wayland_display_query_registry")?;
            if has(display.as_ptr(), WLROOTS.as_ptr()) == 0 {
                return None;
            }
            Some(Api {
                callback_interface: sym(c"wl_callback_interface")?,
                create_wrapper: sym(c"wl_proxy_create_wrapper")?,
                destroy_wrapper: sym(c"wl_proxy_wrapper_destroy")?,
                set_queue: sym(c"wl_proxy_set_queue")?,
                queue: sym(c"wl_proxy_get_queue"),
                request: sym(c"wl_proxy_marshal_flags")?,
                version: sym(c"wl_proxy_get_version")?,
                add_listener: sym(c"wl_proxy_add_listener")?,
                destroy: sym(c"wl_proxy_destroy")?,
                dispatch_pending: sym(c"wl_display_dispatch_queue_pending")?,
                wl_display: sym(c"gdk_wayland_display_get_wl_display")?,
                wl_surface: sym(c"gdk_wayland_surface_get_wl_surface")?,
            })
        }
    }

    /// The event queue of `proxy`, one of `display`.
    ///
    /// # Safety
    /// Both are live proxies.
    unsafe fn queue_of(&self, proxy: *mut Proxy, display: *mut Proxy) -> Option<*mut c_void> {
        // SAFETY: as the caller promises. Before 1.23 no call tells the
        // queue, but the releases that lack one are out, and all of them
        // start a proxy with `{ interface, implementation, id }`, its display
        // and its queue: five words, the id's padded.
        let queue = unsafe {
            match self.queue {
                Some(queue) => queue(proxy),
                None => {
                    let words = proxy.cast::<*mut c_void>();
                    if *words.add(3) != display {
                        return None;
                    }
                    *words.add(4)
                }
            }
        };
        (!queue.is_null()).then_some(queue)
    }
}

/// Follows the compositor's answers while a popup is presented.
struct Asked {
    api: Api,
    popup: gdk::Surface,
    /// `popup` still counts as mapped from before: GDK tells of one hidden
    /// from an idle.
    was_mapped: bool,
    /// The display, for requests answered on the popup's queue.
    display: *mut Proxy,
    /// The display itself, and the popup's queue.
    queue: (*mut Proxy, *mut c_void),
    /// The request not answered yet.
    callback: Cell<*mut Proxy>,
    answers: Cell<u32>,
    refused: Cell<bool>,
}

impl Asked {
    /// Asks along with the presentation of `popup`, which follows. `None`
    /// where the compositor is not known to leave one unanswered.
    fn new(popup: &gdk::Surface) -> Option<Box<Asked>> {
        let display = popup.display();
        let api = Api::get(&display)?;
        // SAFETY: a Wayland display and a surface of it, alive with `popup`.
        // The wrapper sends the display's requests, for answers on the
        // popup's queue.
        let (wrapper, queue) = unsafe {
            let display = (api.wl_display)(display.as_ptr());
            let surface = (api.wl_surface)(popup.as_ptr());
            if display.is_null() || surface.is_null() {
                return None;
            }
            let queue = api.queue_of(surface, display)?;
            let wrapper = (api.create_wrapper)(display);
            if wrapper.is_null() {
                return None;
            }
            (api.set_queue)(wrapper, queue);
            (wrapper, (display, queue))
        };
        let asked = Box::new(Asked {
            api,
            popup: popup.clone(),
            was_mapped: popup.is_mapped(),
            display: wrapper,
            queue,
            callback: Cell::new(ptr::null_mut()),
            answers: Cell::new(0),
            refused: Cell::new(false),
        });
        asked.ask();
        Some(asked)
    }

    fn ask(&self) {
        // SAFETY: `wl_display.sync`, whose answer finds `self`, boxed, until
        // the callback is destroyed: as it comes or with `self`.
        unsafe {
            let callback = (self.api.request)(
                self.display,
                SYNC,
                self.api.callback_interface,
                (self.api.version)(self.display),
                0,
                ptr::null_mut::<c_void>(),
            );
            if !callback.is_null() {
                (self.api.add_listener)(callback, &LISTENER, ptr::from_ref(self).cast_mut().cast());
            }
            self.callback.set(callback);
        }
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        // SAFETY: both are this one's own; no answer finds it from here on.
        unsafe {
            let callback = self.callback.replace(ptr::null_mut());
            if !callback.is_null() {
                (self.api.destroy)(callback);
            }
            (self.api.destroy_wrapper)(self.display);
        }
    }
}

/// `wl_callback.done`, in GDK's loop.
unsafe extern "C" fn answered(asked: *mut c_void, callback: *mut Proxy, _: u32) {
    // SAFETY: the one that asked, which destroys the callback as it goes.
    let asked = unsafe { &*asked.cast::<Asked>() };
    asked.callback.set(ptr::null_mut());
    // SAFETY: the callback answered, its one event.
    unsafe { (asked.api.destroy)(callback) };
    // The `configure` most often came along, right behind this answer.
    // SAFETY: GDK's queue, which GDK dispatches just now; libwayland allows
    // it from a handler.
    unsafe { (asked.api.dispatch_pending)(asked.queue.0, asked.queue.1) };
    // Configured.
    if asked.popup.is_mapped() && !asked.was_mapped {
        return;
    }
    asked.answers.set(asked.answers.get() + 1);
    if asked.answers.get() < ANSWERS {
        asked.ask();
    } else {
        asked.refused.set(true);
        asked.popup.hide();
    }
}

/// Pops `popover` up, or leaves it hidden and returns `false` where the
/// compositor does not place it now. It then never showed, and does not tell
/// that it closed.
pub(crate) fn present(popover: &gtk::Popover) -> bool {
    if popover.get_visible() {
        return true;
    }
    // Its surface, and with it the queue GDK waits on.
    WidgetExt::realize(popover);
    let asked = popover.surface().and_then(|s| Asked::new(&s));
    popover.popup();
    if !asked.is_some_and(|a| a.refused.get()) {
        return true;
    }
    without_closed(popover, || popover.set_visible(false));
    false
}

/// Runs `f` with no handler of `popover`'s `closed` signal called.
fn without_closed(popover: &gtk::Popover, f: impl FnOnce()) {
    use glib::gobject_ffi as g;

    let object = popover.as_ptr().cast::<g::GObject>();
    let mut blocked = Vec::new();
    // SAFETY: plain GObject calls on a live object, each handler found once:
    // a blocked one no longer matches.
    unsafe {
        let closed = g::g_signal_lookup(c"closed".as_ptr(), popover.type_().into_glib());
        loop {
            let handler = g::g_signal_handler_find(
                object,
                g::G_SIGNAL_MATCH_ID | g::G_SIGNAL_MATCH_UNBLOCKED,
                closed,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            if handler == 0 {
                break;
            }
            g::g_signal_handler_block(object, handler);
            blocked.push(handler);
        }
    }
    f();
    for handler in blocked {
        // SAFETY: blocked above; `f` disconnects none.
        unsafe { g::g_signal_handler_unblock(object, handler) };
    }
}
