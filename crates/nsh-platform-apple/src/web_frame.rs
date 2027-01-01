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

/// Who a dialog of a page is from ([`asker`]).
pub(crate) enum Asker {
    /// A web page or frame of this origin (`https://example.com`).
    Web(String),
    /// The app's own page: inline HTML, a file, a scheme the app serves.
    App,
}

/// Who `frame` (a `WKFrameInfo`) is, to name its dialog by. `None` for a
/// frame without an origin (a sandboxed `data:` one): what it asks would
/// pass for the page's or the app's.
pub(crate) fn asker(frame: &AnyObject) -> Option<Asker> {
    // SAFETY: WebKit's documented WKFrameInfo and NSURLRequest getters.
    let (main, own, url) = unsafe {
        let own: Retained<AnyObject> = msg_send![frame, securityOrigin];
        let request: Option<Retained<AnyObject>> = msg_send![frame, request];
        let url: Option<Retained<AnyObject>> = request.and_then(|r| msg_send![&*r, URL]);
        let url: Option<Retained<NSString>> = url.and_then(|u| msg_send![&*u, absoluteString]);
        let main: bool = msg_send![frame, isMainFrame];
        (main, origin(&own), url.map(|u| u.to_string()))
    };
    // A sandboxed frame has no origin of its own, but its page's URL.
    own.as_deref()
        .and_then(web_origin)
        .or_else(|| web_origin(url.as_deref()?))
        .map(Asker::Web)
        .or_else(|| (main || own.is_some()).then_some(Asker::App))
}

/// `scheme://host[:port]` of an `http:` or `https:` URL.
fn web_origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    // Without a user name, which can look like the host.
    let host = host.rsplit('@').next()?;
    (matches!(scheme, "http" | "https") && !host.is_empty()).then(|| format!("{scheme}://{host}"))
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

#[cfg(test)]
mod tests {
    use super::web_origin;

    #[test]
    fn only_a_web_page_has_an_origin_to_show() {
        for (url, origin) in [
            ("https://example.com", Some("https://example.com")),
            ("http://localhost:80/a?b#c", Some("http://localhost:80")),
            ("https://example.com?b", Some("https://example.com")),
            ("https://bank.com@evil.com/", Some("https://evil.com")),
            ("about:srcdoc", None),
            ("data:text/html,https://bank.com", None),
            ("file:///a/b", None),
            ("app://host/a", None),
        ] {
            assert_eq!(web_origin(url).as_deref(), origin, "{url}");
        }
    }
}
