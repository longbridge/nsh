//! WebKitGTK 6.0, loaded the first time a web view is made.
//!
//! Linking `webkit6` puts WebKitGTK, JavaScriptCore, ICU and libsoup in
//! every host's start-up, whether or not the app shows a page: about
//! 10-12 MB of RSS, 4.5 MB of it private relocated pages, and a few
//! milliseconds of the dynamic loader. As GStreamer is for sounds
//! (`crate::gst`), WebKitGTK is opened with `dlopen` instead, the first
//! time a page is made: its C functions are looked up once ([`api`]) and
//! its objects are wrapped here as GObjects of their registered types, so
//! signals and properties go through GObject as with any widget.
//!
//! Nothing from Rust is loaded on the side: the host's GTK and the page's
//! WebKitGTK share the one GTK in the process, so the host's own types
//! (`NshView`) are registered once. A machine without WebKitGTK gets an
//! error naming the library, and the view shows the placeholder of a
//! runtime built without web views.

use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    ptr,
    sync::OnceLock,
};

use gtk4::{
    self as gtk,
    glib::{self, object::ObjectType, translate::*},
};

type Ptr = *mut c_void;
type GType = glib::ffi::GType;

/// WebKitGTK's library (6.0 is ABI 4).
const WEBKIT: &str = "libwebkitgtk-6.0.so.4";

macro_rules! api {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        /// WebKitGTK's functions used.
        #[allow(non_snake_case)]
        pub(crate) struct Api {
            $(pub(crate) $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
            _library: libloading::Library,
        }

        impl Api {
            fn load() -> Result<Api, String> {
                // SAFETY: WebKitGTK runs nothing on load that needs anything
                // from us; GTK is already in the process.
                let library = unsafe { libloading::Library::new(WEBKIT) }.map_err(|e| {
                    format!(
                        "WebKitGTK 6.0 is not installed: {WEBKIT} could not be loaded ({e}); \
                         install it (libwebkitgtk-6.0-4) to show web pages"
                    )
                })?;
                $(
                    // SAFETY: the signature is the C declaration's.
                    let $name = unsafe {
                        *library
                            .get(concat!(stringify!($name), "\0").as_bytes())
                            .map_err(|e| format!("{WEBKIT} has no `{}`: {e}", stringify!($name)))?
                    };
                )*
                Ok(Api { $($name,)* _library: library })
            }
        }
    };
}

api! {
    webkit_web_view_get_type: fn() -> GType;
    webkit_user_content_manager_get_type: fn() -> GType;
    webkit_network_session_get_type: fn() -> GType;
    webkit_settings_get_type: fn() -> GType;
    webkit_web_view_load_uri: fn(Ptr, *const c_char);
    webkit_web_view_load_html: fn(Ptr, *const c_char, *const c_char);
    webkit_web_view_reload: fn(Ptr);
    webkit_web_view_stop_loading: fn(Ptr);
    webkit_web_view_go_back: fn(Ptr);
    webkit_web_view_go_forward: fn(Ptr);
    webkit_web_view_can_go_back: fn(Ptr) -> c_int;
    webkit_web_view_can_go_forward: fn(Ptr) -> c_int;
    webkit_web_view_get_uri: fn(Ptr) -> *const c_char;
    webkit_web_view_get_title: fn(Ptr) -> *const c_char;
    webkit_web_view_get_settings: fn(Ptr) -> Ptr;
    webkit_user_content_manager_new: fn() -> Ptr;
    webkit_network_session_new_ephemeral: fn() -> Ptr;
}

/// WebKitGTK, loaded once; the error says what is missing.
pub(crate) fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(Api::load).as_ref().map_err(Clone::clone)
}

/// The loaded library's functions; only called once a wrapper exists,
/// which needs [`api`] to have succeeded.
fn loaded() -> &'static Api {
    api().expect("WebKitGTK is loaded before any of its objects exists")
}

glib::wrapper! {
    /// `WebKitWebView`.
    pub(crate) struct WebView(Object<gtk::ffi::GtkWidget>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;

    match fn {
        // SAFETY: only reached through a value of this type, which needs
        // the library loaded.
        type_ => || unsafe { (loaded().webkit_web_view_get_type)() },
    }
}

glib::wrapper! {
    /// `WebKitUserContentManager`.
    pub(crate) struct UserContentManager(Object<glib::gobject_ffi::GObject>);

    match fn {
        type_ => || unsafe { (loaded().webkit_user_content_manager_get_type)() },
    }
}

glib::wrapper! {
    /// `WebKitNetworkSession`.
    pub(crate) struct NetworkSession(Object<glib::gobject_ffi::GObject>);

    match fn {
        type_ => || unsafe { (loaded().webkit_network_session_get_type)() },
    }
}

glib::wrapper! {
    /// `WebKitSettings`.
    pub(crate) struct Settings(Object<glib::gobject_ffi::GObject>);

    match fn {
        type_ => || unsafe { (loaded().webkit_settings_get_type)() },
    }
}

fn c(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

/// A borrowed C string, `None` for null.
///
/// SAFETY: `p` is null or a valid NUL-terminated string.
unsafe fn string(p: *const c_char) -> Option<String> {
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

impl UserContentManager {
    pub(crate) fn new() -> Result<Self, String> {
        let api = api()?;
        // SAFETY: returns a new full reference.
        Ok(unsafe { from_glib_full((api.webkit_user_content_manager_new)() as *mut _) })
    }
}

impl NetworkSession {
    /// A session whose data stays in memory.
    pub(crate) fn new_ephemeral() -> Result<Self, String> {
        let api = api()?;
        // SAFETY: returns a new full reference.
        Ok(unsafe { from_glib_full((api.webkit_network_session_new_ephemeral)() as *mut _) })
    }
}

impl WebView {
    /// A page with `session` and `content` (construct-only properties).
    pub(crate) fn new(
        session: &NetworkSession,
        content: &UserContentManager,
    ) -> Result<Self, String> {
        api()?;
        Ok(glib::Object::builder()
            .property("network-session", session)
            .property("user-content-manager", content)
            .build())
    }

    fn raw(&self) -> Ptr {
        self.as_ptr() as Ptr
    }

    pub(crate) fn load_uri(&self, uri: &str) {
        let uri = c(uri);
        // SAFETY: a live view and a C string.
        unsafe { (loaded().webkit_web_view_load_uri)(self.raw(), uri.as_ptr()) }
    }

    pub(crate) fn load_html(&self, html: &str, base_uri: Option<&str>) {
        let html = c(html);
        let base = base_uri.map(c);
        // SAFETY: a live view, C strings, null for no base.
        unsafe {
            (loaded().webkit_web_view_load_html)(
                self.raw(),
                html.as_ptr(),
                base.as_ref().map_or(ptr::null(), |b| b.as_ptr()),
            )
        }
    }

    pub(crate) fn reload(&self) {
        // SAFETY: a live view.
        unsafe { (loaded().webkit_web_view_reload)(self.raw()) }
    }

    pub(crate) fn stop_loading(&self) {
        // SAFETY: a live view.
        unsafe { (loaded().webkit_web_view_stop_loading)(self.raw()) }
    }

    pub(crate) fn go_back(&self) {
        // SAFETY: a live view.
        unsafe { (loaded().webkit_web_view_go_back)(self.raw()) }
    }

    pub(crate) fn go_forward(&self) {
        // SAFETY: a live view.
        unsafe { (loaded().webkit_web_view_go_forward)(self.raw()) }
    }

    pub(crate) fn can_go_back(&self) -> bool {
        // SAFETY: a live view.
        unsafe { (loaded().webkit_web_view_can_go_back)(self.raw()) != 0 }
    }

    pub(crate) fn can_go_forward(&self) -> bool {
        // SAFETY: a live view.
        unsafe { (loaded().webkit_web_view_can_go_forward)(self.raw()) != 0 }
    }

    pub(crate) fn uri(&self) -> Option<String> {
        // SAFETY: a live view; the string is the view's.
        unsafe { string((loaded().webkit_web_view_get_uri)(self.raw())) }
    }

    pub(crate) fn title(&self) -> Option<String> {
        // SAFETY: a live view; the string is the view's.
        unsafe { string((loaded().webkit_web_view_get_title)(self.raw())) }
    }

    /// The view's settings (owned by the view).
    pub(crate) fn settings(&self) -> Option<Settings> {
        // SAFETY: a live view; the settings are borrowed from it.
        unsafe { from_glib_none((loaded().webkit_web_view_get_settings)(self.raw()) as *mut _) }
    }
}

impl Settings {
    pub(crate) fn set_user_agent(&self, agent: Option<&str>) {
        glib::prelude::ObjectExt::set_property(self, "user-agent", agent);
    }

    pub(crate) fn set_enable_javascript_markup(&self, on: bool) {
        glib::prelude::ObjectExt::set_property(self, "enable-javascript-markup", on);
    }

    pub(crate) fn set_enable_back_forward_navigation_gestures(&self, on: bool) {
        glib::prelude::ObjectExt::set_property(self, "enable-back-forward-navigation-gestures", on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::prelude::*;

    /// WebKitGTK is not in the process until a page is made, and a page
    /// made from the loaded library is a GTK widget with working settings.
    #[test]
    fn loads_webkit_on_first_use() {
        let mapped = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
        if !cfg!(feature = "webview") {
            assert!(
                !mapped.contains("libwebkitgtk-6.0"),
                "loaded before first use"
            );
        }
        if gtk::init().is_err() {
            eprintln!("no display: skipped");
            return;
        }
        let Ok(session) = NetworkSession::new_ephemeral() else {
            eprintln!("WebKitGTK missing: skipped");
            return;
        };
        let content = UserContentManager::new().unwrap();
        let web = WebView::new(&session, &content).unwrap();
        assert!(web.is::<gtk::Widget>());
        let settings = web.settings().expect("settings");
        settings.set_enable_javascript_markup(false);
        assert!(!settings.property::<bool>("enable-javascript-markup"));
        settings.set_user_agent(Some("nsh-test"));
        assert_eq!(
            settings.property::<Option<String>>("user-agent").as_deref(),
            Some("nsh-test")
        );
        assert!(!web.can_go_back() && !web.can_go_forward());
        web.load_html("<p>hi</p>", None);
        let mapped = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
        assert!(mapped.contains("libwebkitgtk-6.0"));
        let _ = (web.uri(), web.title());
    }
}
