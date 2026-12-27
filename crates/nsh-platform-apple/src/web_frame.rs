//! Which frame of a `WKWebView`'s page is asking the app for something,
//! shared by the macOS and iOS backends.
//!
//! WebKit checks a frame's navigations against nothing of the app's, so a
//! page may show a third party's document in an `<iframe>`, and WebKit asks
//! the web view's handlers for that document as it does for the page.

use objc2::{msg_send, rc::Retained, runtime::AnyObject};
use objc2_foundation::NSString;

/// Whether a `WKScriptMessage` comes from the page itself. A script message
/// handler answers every frame, also where the script that calls it is
/// injected into the page only.
pub fn posted_by_page(message: &AnyObject) -> bool {
    // SAFETY: WebKit's documented WKScriptMessage and WKFrameInfo getters.
    unsafe {
        let frame: Retained<AnyObject> = msg_send![message, frameInfo];
        msg_send![&frame, isMainFrame]
    }
}

/// Whether `frame` (a `WKFrameInfo`) of the page at `page` (its
/// `WKSecurityOrigin`) may capture the camera or the microphone, once the app
/// is granted them: the page itself, a frame of the page's own origin, and
/// one at an origin `allows` says the web view may show.
pub fn may_capture(page: &AnyObject, frame: &AnyObject, allows: impl Fn(&str) -> bool) -> bool {
    // SAFETY: WebKit's documented WKFrameInfo getters.
    let own: Retained<AnyObject> = unsafe {
        if msg_send![frame, isMainFrame] {
            return true;
        }
        msg_send![frame, securityOrigin]
    };
    let Some(own) = origin(&own) else {
        log::warn!(target: "js", "web view media capture is refused for a frame without an origin");
        return false;
    };
    let allowed = origin(page).as_ref() == Some(&own) || allows(&own);
    if !allowed {
        log::warn!(target: "js", "web view media capture is refused for a frame of {own}, which the web view may not show");
    }
    allowed
}

/// `scheme://host[:port]` of a `WKSecurityOrigin`; `None` for an opaque one
/// (a sandboxed frame's).
fn origin(origin: &AnyObject) -> Option<String> {
    // SAFETY: WebKit's documented WKSecurityOrigin getters.
    let (scheme, host, port): (Retained<NSString>, Retained<NSString>, isize) = unsafe {
        (
            msg_send![origin, protocol],
            msg_send![origin, host],
            msg_send![origin, port],
        )
    };
    let scheme = scheme.to_string();
    // The port is 0 where it is the scheme's own.
    let port = if port == 0 {
        String::new()
    } else {
        format!(":{port}")
    };
    (!scheme.is_empty()).then(|| format!("{scheme}://{host}{port}"))
}
