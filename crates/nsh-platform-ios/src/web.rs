//! `<webview>`: a `WKWebView`. WebKit is loaded on first use (`dlopen`)
//! rather than linked, so apps without web views do not pay for it at
//! launch.

use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, c_void},
    ptr::NonNull,
    rc::Rc,
    sync::OnceLock,
};

use block2::RcBlock;
use nsh_core::{
    Color, EventKind, EventMask, EventPayload, JsonValue, NodeId, PayloadValue, WebProps,
    WebSource,
    platform::Lifecycle,
    web_resource::{AppPage, WebUrlScheme},
    webview::{WebViewOperation, WebViewRequest},
};
use nsh_engine::EngineControl;
use nsh_platform_apple::{
    web_dialog::{WebDialog, WebDialogs},
    web_download, web_frame,
    web_scheme::{self, SchemeServer},
};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::{Allocated, Retained, Weak},
    runtime::{AnyClass, AnyObject, Bool},
};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSObject, NSObjectProtocol, NSString, NSTimer, NSURL, NSURLErrorCancelled, NSURLErrorDomain,
    ns_string,
};
use objc2_ui_kit::{UIColor, UIScrollView, UIView, UIViewAutoresizing};
use rustc_hash::FxHashSet;

use crate::{native_view::NshView, system::Dialogs, target::EventTarget};

/// Lets pages talk to the app: `window.nsh.postMessage(data)`. Only the page
/// itself, not its frames ([`web_frame::posted_by_page`]).
const BRIDGE: &str = "window.nsh = window.nsh || { postMessage: function (data) { window.webkit.messageHandlers.nsh.postMessage(String(data)); } };";

fn webkit() -> bool {
    static LOADED: OnceLock<bool> = OnceLock::new();
    *LOADED.get_or_init(|| {
        let path = c"/System/Library/Frameworks/WebKit.framework/WebKit";
        // SAFETY: loads a system framework; the handle is never closed.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY) };
        if handle.is_null() {
            log::error!("cannot load WebKit");
        }
        !handle.is_null()
    })
}

fn class(name: &CStr) -> &'static AnyClass {
    AnyClass::get(name).expect("WebKit class")
}

pub(crate) struct WebIvars {
    id: NodeId,
    control: EngineControl,
    /// What the app may show (its `webview` capability).
    access: std::sync::Arc<nsh_engine::Access>,
    /// WebKit's transfers, reported to and directed by the core (which
    /// owns their destinations and lifecycle).
    download: Rc<web_download::Transport>,
    /// The view listens for `Download` or `DownloadPending`.
    events_downloads: Cell<bool>,
    /// The core asked the view to hold downloads (`defer_downloads`).
    defer_downloads: Cell<bool>,
    /// The web view's `allowOrigin` and `allowNavigation`.
    limits: Rc<web_download::WebLimits>,
    /// The page of a URL scheme the web view serves that the app itself
    /// opened last, if it did: its pages may link to each other.
    app_page: RefCell<AppPage>,
    /// Where the surface's keyboard is, for a page that is not `scrollable`.
    keyboard: Rc<KeyboardEdge>,
    navigation: Cell<Option<usize>>,
    /// Only these navigations may report an expected policy interruption.
    downloading: RefCell<FxHashSet<usize>>,
    evaluations: Rc<nsh_platform_apple::web_evaluation::Evaluations>,
    /// The page's dialogs in a row.
    asked: Rc<WebDialogs>,
    /// The surface's alerts, the page's among them.
    dialogs: Dialogs,
    target: objc2::rc::Weak<EventTarget>,
}

define_class!(
    /// Navigation delegate and script message handler of one web view.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = WebIvars]
    pub(crate) struct WebHandler;

    unsafe impl NSObjectProtocol for WebHandler {}

    impl WebHandler {
        /// The delegate method of its scroll view, while the page is not
        /// `scrollable` ([`WebHost::hold_page`]).
        #[unsafe(method(scrollViewDidScroll:))]
        fn did_scroll(&self, scroll: &UIScrollView) {
            self.keep_in_page(scroll);
        }

        /// The scroll view's `contentSize` changed: a page shrinks after the
        /// view around it, which may leave it scrolled past its end.
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observed(
            &self,
            _path: Option<&NSString>,
            scroll: Option<&AnyObject>,
            _change: Option<&AnyObject>,
            _context: *mut c_void,
        ) {
            if let Some(scroll) = scroll.and_then(|scroll| scroll.downcast_ref::<UIScrollView>()) {
                self.keep_in_page(scroll);
            }
        }

        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive_message(&self, _controller: &AnyObject, message: &AnyObject) {
            if !web_frame::posted_by_page(message) {
                return;
            }
            // SAFETY: `body` of a WKScriptMessage.
            let body: Option<Retained<AnyObject>> = unsafe { msg_send![message, body] };
            let data = body.map(|b| describe(&b)).unwrap_or_default();
            self.send(EventKind::Message, EventPayload::Map(vec![("data", PayloadValue::Str(data))]));
        }

        /// Top-level navigations stay within the app's `webview` capability
        /// and the app's own pages ([`AppPage`]).
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_policy(&self, _web: &AnyObject, action: &AnyObject, decide: &block2::Block<dyn Fn(isize)>) {
            // SAFETY: WebKit's documented API (WKNavigationAction).
            let (main, url) = unsafe {
                let frame: Option<Retained<AnyObject>> = msg_send![action, targetFrame];
                // No target frame: a new window, which counts as top level.
                let main = frame.is_none_or(|f| msg_send![&*f, isMainFrame]);
                let request: Retained<AnyObject> = msg_send![action, request];
                let url: Option<Retained<AnyObject>> = msg_send![&request, URL];
                let url = url.map(|u| {
                    let s: Option<Retained<NSString>> = msg_send![&*u, absoluteString];
                    s.map(|s| s.to_string()).unwrap_or_default()
                });
                (main, url.unwrap_or_default())
            };
            // WKNavigationActionPolicyCancel = 0, Allow = 1.
            let allowed = !main
                || url.is_empty()
                || self
                    .ivars()
                    .app_page
                    .borrow()
                    .allows(Some(&self.ivars().access), &url)
                || self
                    .ivars()
                    .access
                    .allows_webview_in(
                        &url,
                        self.ivars().limits.origin.borrow().as_ref(),
                        self.ivars().limits.navigation.borrow().as_ref(),
                    );
            if !allowed {
                let shown = nsh_core::access::shown_url(&url);
                log::warn!(target: "js", "web view navigation to {shown} is not granted");
                self.send(
                    EventKind::Error,
                    EventPayload::Map(vec![
                        ("message", PayloadValue::Str(format!("navigation to {url} is not granted"))),
                        ("code", PayloadValue::Str(nsh_core::element::codes::ACCESS_DENIED.into())),
                        ("url", PayloadValue::Str(url)),
                    ]),
                );
            }
            // WKNavigationActionPolicyCancel = 0, Allow = 1, Download = 2.
            // A `download` link becomes a download when the app asks for
            // downloads (WebKit knows `shouldPerformDownload` on iOS 14.5
            // and later).
            let download = allowed && self.wants_download() && web_download::should_download(action);
            decide.call((if download { 2 } else { allowed as isize },));
        }

        /// What the page cannot show, or the server sends as an attachment,
        /// is downloaded when the app asks for downloads.
        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(
            &self,
            _web: &AnyObject,
            response: &AnyObject,
            decide: &block2::Block<dyn Fn(isize)>,
        ) {
            let download = self.wants_download() && web_download::is_download(response);
            if download && let Some(navigation) = self.ivars().navigation.get() {
                self.ivars().downloading.borrow_mut().insert(navigation);
            }
            // SAFETY: WKNavigationResponse's documented MIME support flag.
            let shows: Bool = unsafe { msg_send![response, canShowMIMEType] };
            // WKNavigationResponsePolicyCancel = 0, Allow = 1, Download = 2.
            decide.call((if download { 2 } else { shows.as_bool() as isize },));
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn action_download(&self, _web: &AnyObject, _action: &AnyObject, download: &AnyObject) {
            self.ivars().download.adopt(download);
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn response_download(
            &self,
            _web: &AnyObject,
            _response: &AnyObject,
            download: &AnyObject,
        ) {
            self.ivars().download.adopt(download);
        }

        /// The page's `getUserMedia` gets what the app's `webview.media`
        /// capability grants, and so do its frames the web view may show;
        /// the system still asks the user. WebKit's origin is the page's,
        /// also when a frame asks.
        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn media_capture(
            &self,
            _web: &AnyObject,
            page: &AnyObject,
            frame: &AnyObject,
            kind: isize,
            decide: &block2::Block<dyn Fn(isize)>,
        ) {
            use nsh_core::access::WebMedia;
            // WKMediaCaptureTypeCamera = 0, Microphone = 1, CameraAndMicrophone = 2.
            let wanted: &[WebMedia] = match kind {
                0 => &[WebMedia::Camera],
                1 => &[WebMedia::Microphone],
                _ => &[WebMedia::Camera, WebMedia::Microphone],
            };
            let granted = wanted.iter().all(|m| self.ivars().access.allows_web_media(*m));
            if !granted {
                log::warn!(target: "js", "web view media capture is not granted: add it to capabilities.webview.media");
            }
            let limits = &self.ivars().limits;
            let granted = granted
                && web_frame::may_capture(page, frame, |origin| {
                    self.ivars().access.allows_webview_in(
                        origin,
                        limits.origin.borrow().as_ref(),
                        limits.navigation.borrow().as_ref(),
                    )
                });
            // WKPermissionDecisionGrant = 1, Deny = 2.
            decide.call((if granted { 1 } else { 2 },));
        }

        /// `alert()`: the page goes on once the user closed it.
        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn run_alert(
            &self,
            web: &UIView,
            message: &NSString,
            frame: &AnyObject,
            complete: &block2::Block<dyn Fn()>,
        ) {
            self.show_dialog(WebDialog::alert(&self.ivars().asked, complete), web, message, None, frame);
        }

        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn run_confirm(
            &self,
            web: &UIView,
            message: &NSString,
            frame: &AnyObject,
            complete: &block2::Block<dyn Fn(Bool)>,
        ) {
            self.show_dialog(WebDialog::confirm(&self.ivars().asked, complete), web, message, None, frame);
        }

        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn run_prompt(
            &self,
            web: &UIView,
            message: &NSString,
            text: Option<&NSString>,
            frame: &AnyObject,
            complete: &block2::Block<dyn Fn(*mut NSString)>,
        ) {
            self.show_dialog(WebDialog::prompt(&self.ivars().asked, complete), web, message, text, frame);
        }

        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn did_start(&self, web: &AnyObject, navigation: Option<&AnyObject>) {
            self.leave_page();
            self.ivars().navigation.set(navigation.map(navigation_key));
            let state = navigation_state(web, true);
            self.send(EventKind::LoadStart, state.clone());
            self.send(EventKind::NavigationStateChange, state);
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn did_commit(&self, _web: &AnyObject, _navigation: Option<&AnyObject>) {
            // The page left could still ask until now.
            self.close_dialogs();
            self.ivars().asked.page_came();
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn process_terminated(&self, _web: &AnyObject) {
            self.close_dialogs();
            self.ivars().evaluations.process_terminated();
            // The app keeps running; the page comes back on its next reload.
            self.send(
                EventKind::Error,
                EventPayload::Map(vec![
                    (
                        "message",
                        PayloadValue::Str("The web content process terminated".into()),
                    ),
                    (
                        "code",
                        PayloadValue::Str(nsh_core::element::codes::WEBVIEW_TERMINATED.into()),
                    ),
                ]),
            );
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish(&self, web: &AnyObject, navigation: Option<&AnyObject>) {
            if let Some(navigation) = navigation {
                self.ivars().downloading.borrow_mut().remove(&navigation_key(navigation));
            }
            let state = navigation_state(web, false);
            self.send(EventKind::Load, state.clone());
            self.send(EventKind::NavigationStateChange, state);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail(&self, _web: &AnyObject, navigation: Option<&AnyObject>, error: &AnyObject) {
            self.failed(navigation, error);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_provisional(&self, _web: &AnyObject, navigation: Option<&AnyObject>, error: &AnyObject) {
            self.failed(navigation, error);
        }
    }
);

impl WebHandler {
    #[allow(clippy::too_many_arguments)]
    fn new(
        mtm: MainThreadMarker,
        id: NodeId,
        control: EngineControl,
        access: std::sync::Arc<nsh_engine::Access>,
        limits: Rc<web_download::WebLimits>,
        download: Rc<web_download::Transport>,
        evaluations: Rc<nsh_platform_apple::web_evaluation::Evaluations>,
        keyboard: Rc<KeyboardEdge>,
        dialogs: Dialogs,
        target: &Retained<EventTarget>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(WebIvars {
            id,
            control,
            access,
            download,
            events_downloads: Cell::new(false),
            defer_downloads: Cell::new(false),
            limits,
            app_page: RefCell::default(),
            keyboard,
            navigation: Cell::default(),
            downloading: RefCell::default(),
            evaluations,
            asked: Rc::default(),
            dialogs,
            target: objc2::rc::Weak::from_retained(target),
        });
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    /// WebKit makes room below the page for the keyboard and scrolls all of
    /// it to reveal the focused field, before the app has answered the
    /// keyboard: a page that is not `scrollable` would slide up and back in a
    /// web view the app ends above the keyboard. It stays within its own
    /// content, unless the keyboard covers the web view once the app has
    /// answered: there the field would stay hidden, and the user could not
    /// scroll to it ([`KeyboardEdge::settled`]).
    fn keep_in_page(&self, scroll: &UIScrollView) {
        let keyboard = &self.ivars().keyboard;
        if keyboard.covers(scroll) {
            return;
        }
        let (offset, kept) = (scroll.contentOffset(), in_page(scroll));
        if kept == offset {
            return;
        }
        // As far as the room for the keyboard goes: not a page that shrank.
        if offset.y > kept.y + 0.5 && offset.y <= furthest(scroll) + 0.5 {
            keyboard.hold(scroll, offset);
        }
        scroll.setContentOffset(kept);
        // WebKit scrolls within the keyboard's animation, which is added to
        // the offset set here: the page would still slide in from below.
        let layer = scroll.layer();
        for key in layer.animationKeys().into_iter().flatten() {
            if key.to_string().starts_with("bounds.origin") {
                layer.removeAnimationForKey(&key);
            }
        }
    }

    /// Shows a page's `dialog` over `web`'s window; cancelled for a web view
    /// the app took out.
    fn show_dialog(
        &self,
        dialog: WebDialog,
        web: &UIView,
        message: &NSString,
        text: Option<&NSString>,
        frame: &AnyObject,
    ) {
        let Some(request) = dialog.request(message, text, frame) else {
            return;
        };
        let ivars = self.ivars();
        if !(ivars.target.load()).is_some_and(|t| t.has_web(ivars.id, web)) {
            return;
        }
        crate::system::show_web_dialog(&request, dialog, ivars.id, web, &ivars.dialogs);
    }

    /// Takes the page's dialogs away, cancelled.
    fn close_dialogs(&self) {
        crate::system::close_web_dialogs(&self.ivars().dialogs, self.ivars().id);
    }

    /// The app loads something: what the page asked for ends.
    fn app_loads(&self) {
        self.ivars().asked.app_loads();
        self.leave_page();
    }

    /// Another page comes: what this one asked for ends.
    fn leave_page(&self) {
        self.close_dialogs();
        self.ivars().evaluations.navigated();
    }

    fn send(&self, event: EventKind, payload: EventPayload) {
        let ivars = self.ivars();
        ivars.control.dispatch_event(ivars.id, event, payload);
    }

    /// Whether this web view holds downloads for the core: the core asked
    /// it to (`defer_downloads`, from the Rust builders) or the app listens
    /// (`onDownload`, `onDownloadPending`). Otherwise the navigations stay
    /// as they were.
    fn wants_download(&self) -> bool {
        let ivars = self.ivars();
        ivars.events_downloads.get() || ivars.defer_downloads.get()
    }

    /// The events the app listens to changed.
    pub(crate) fn set_events(&self, events: EventMask) {
        self.ivars().events_downloads.set(
            events.contains(EventKind::Download) || events.contains(EventKind::DownloadPending),
        );
    }

    /// The core asked (or stopped asking) this view to hold downloads.
    pub(crate) fn set_defer_downloads(&self, defer: bool) {
        self.ivars().defer_downloads.set(defer);
    }

    /// The web view's `allowOrigin`: its next navigations are checked with it.
    pub(crate) fn set_allow_origin(&self, origin: Option<nsh_core::access::WebOrigin>) {
        *self.ivars().limits.origin.borrow_mut() = origin;
    }

    /// The web view's `allowNavigation`: its next navigations are checked
    /// with it.
    pub(crate) fn set_allow_navigation(&self, hosts: Option<nsh_core::access::WebHosts>) {
        *self.ivars().limits.navigation.borrow_mut() = hosts;
    }

    /// The app itself opens `page`: its next navigations are checked with it.
    fn set_app_page(&self, page: AppPage) {
        *self.ivars().app_page.borrow_mut() = page;
    }

    /// The host is going: WebKit stops writing its transfers.
    pub(crate) fn cancel_downloads(&self) {
        self.ivars().download.cancel_all();
    }

    /// Answers a [`WebViewOperation`] through `EventKind::WebViewReply`.
    pub(crate) fn web_request(&self, request: &WebViewRequest) {
        let ivars = self.ivars();
        let download = ivars.download.clone();
        match &request.operation {
            WebViewOperation::StartDownload { id, staging } => match download.start(id, staging) {
                // WebKit accepted the destination; the core publishes the
                // app's `started` and reports the completion as a
                // `DownloadEnd`.
                Ok(()) => self.reply(request.id, Ok(JsonValue::Null)),
                Err(error) => self.reply(request.id, Err(error)),
            },
            WebViewOperation::CancelDownload { id } => {
                // The reply is the core's permission to clean the staging
                // directory: it comes only once WebKit has stopped writing,
                // also after the view is released (the core's teardown
                // needs it).
                let control = ivars.control.clone();
                let node = ivars.id;
                let request_id = request.id;
                let result = download.cancel(id, move || {
                    control.dispatch_event(
                        node,
                        EventKind::WebViewReply,
                        nsh_core::webview::reply(request_id, Ok(JsonValue::Null)),
                    );
                });
                if let Err(error) = result {
                    self.reply(request.id, Err(error));
                }
            }
            // A newer core's operation: answer it rather than leave it
            // pending.
            _ => self.reply(
                request.id,
                Err("this iOS backend does not know the web view operation".into()),
            ),
        }
    }

    fn reply(&self, request: u64, result: Result<JsonValue, String>) {
        self.send(
            EventKind::WebViewReply,
            nsh_core::webview::reply(request, result),
        );
    }

    fn failed(&self, navigation: Option<&AnyObject>, error: &AnyObject) {
        let downloading = navigation.is_some_and(|navigation| {
            self.ivars()
                .downloading
                .borrow_mut()
                .remove(&navigation_key(navigation))
        });
        // SAFETY: NSError's documented domain and code, as on macOS.
        let (domain, code): (Retained<NSString>, isize) =
            unsafe { (msg_send![error, domain], msg_send![error, code]) };
        if ignore_navigation_error(&domain, code, downloading) {
            return;
        }
        // SAFETY: `localizedDescription` of an NSError.
        let message: Retained<NSString> = unsafe { msg_send![error, localizedDescription] };
        self.send(
            EventKind::Error,
            EventPayload::Map(vec![("message", PayloadValue::Str(message.to_string()))]),
        );
    }
}

fn navigation_key(navigation: &AnyObject) -> usize {
    navigation as *const AnyObject as usize
}

/// `{ url, title, loading, canGoBack, canGoForward }` of a WKWebView.
/// Whether a WebKit navigation error is a benign cancellation or download
/// handoff that should not surface as `onError`.
fn ignore_navigation_error(domain: &NSString, code: isize, downloading: bool) -> bool {
    // SAFETY: Foundation exports NSURLErrorDomain as an immutable NSString.
    (code == NSURLErrorCancelled && domain.isEqualToString(unsafe { NSURLErrorDomain }))
        || (downloading && code == 102 && domain.isEqualToString(ns_string!("WebKitErrorDomain")))
}

fn navigation_state(web: &AnyObject, loading: bool) -> EventPayload {
    // SAFETY: WKWebView getters.
    let (url, title, back, forward) = unsafe {
        let url: Option<Retained<NSURL>> = msg_send![web, URL];
        let title: Option<Retained<NSString>> = msg_send![web, title];
        let back: Bool = msg_send![web, canGoBack];
        let forward: Bool = msg_send![web, canGoForward];
        (url, title, back.as_bool(), forward.as_bool())
    };
    let url = url
        .and_then(|u| u.absoluteString())
        .map(|s| s.to_string())
        .unwrap_or_default();
    EventPayload::Map(vec![
        ("url", PayloadValue::Str(url)),
        (
            "title",
            PayloadValue::Str(title.map(|t| t.to_string()).unwrap_or_default()),
        ),
        ("loading", PayloadValue::Bool(loading)),
        ("canGoBack", PayloadValue::Bool(back)),
        ("canGoForward", PayloadValue::Bool(forward)),
    ])
}

fn describe(object: &AnyObject) -> String {
    // SAFETY: every NSObject has a description.
    let d: Retained<NSString> = unsafe { msg_send![object, description] };
    d.to_string()
}

/// A JS string literal for `s`.
fn js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The keyboard over a surface, as its web views have to know it: one for
/// all of them, which the mounter keeps up to date.
#[derive(Default)]
pub(crate) struct KeyboardEdge {
    /// Its top, in window coordinates, once the app has answered its last
    /// move; none while no keyboard shows.
    top: Cell<Option<CGFloat>>,
    /// The pages WebKit scrolled for it that stayed where they were
    /// ([`WebHandler::keep_in_page`]), and where to.
    held: RefCell<Vec<(Weak<UIScrollView>, CGPoint)>>,
}

impl KeyboardEdge {
    /// Whether it covers the end of `scroll`, a page's.
    fn covers(&self, scroll: &UIScrollView) -> bool {
        let Some(top) = self.top.get() else {
            return false;
        };
        let frame = scroll.convertRect_toView(scroll.bounds(), None);
        // To within a rounded point.
        frame.origin.y + frame.size.height > top + 0.5
    }

    fn hold(&self, scroll: &UIScrollView, to: CGPoint) {
        let mut held = self.held.borrow_mut();
        held.retain(|(s, _)| s.load().is_some_and(|s| !std::ptr::eq(&*s, scroll)));
        held.push((Weak::from_retained(&scroll.retain()), to));
    }

    /// The keyboard is at `top` (none: it hides) and the app has answered it:
    /// the pages it still covers go where WebKit scrolled them, through
    /// `scroll_to`, along with the keyboard.
    pub(crate) fn settled(&self, top: Option<CGFloat>, scroll_to: impl Fn(&UIScrollView, CGPoint)) {
        self.top.set(top);
        for (scroll, to) in self.held.take() {
            if let Some(scroll) = scroll.load().filter(|scroll| self.covers(scroll)) {
                scroll_to(&scroll, to);
            }
        }
    }
}

/// How far down `scroll` goes, with the room below its content.
fn furthest(scroll: &UIScrollView) -> CGFloat {
    scroll.contentSize().height + scroll.adjustedContentInset().bottom - scroll.bounds().size.height
}

/// Where `scroll` is, or the nearest place that shows its content alone: up
/// to its end above the home indicator, where WebKit scrolls a page without a
/// keyboard, but not into the room it adds below for one.
fn in_page(scroll: &UIScrollView) -> CGPoint {
    let (offset, inset) = (scroll.contentOffset(), scroll.adjustedContentInset());
    let (content, view) = (scroll.contentSize(), scroll.bounds().size);
    // WebKit's room for the keyboard is in the adjusted inset only. The safe
    // area's is 0 in a web view the app ends above the keyboard.
    let below = inset
        .bottom
        .min(scroll.contentInset().bottom + scroll.safeAreaInsets().bottom);
    let within = |at: CGFloat, start: CGFloat, end: CGFloat| at.min(end.max(-start)).max(-start);
    CGPoint::new(
        within(offset.x, inset.left, content.width - view.width),
        within(offset.y, inset.top, content.height - view.height + below),
    )
}

/// What a `WKWebView`'s configuration has of the first props of its
/// `<webview>`: it is read only when the web view is made. (So are the URL
/// schemes, but their server belongs to one web view.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kind {
    incognito: bool,
    zoomable: bool,
}

impl Kind {
    fn of(p: &WebProps) -> Self {
        Self {
            incognito: p.incognito,
            zoomable: p.zoomable,
        }
    }
}

/// Makes a `WKWebView` of `kind`, and the server of the app's URL `schemes`
/// to keep with it. iOS starts its web content process at once, and the GPU
/// and networking processes when no other web view keeps them running.
fn web_view(
    mtm: MainThreadMarker,
    kind: Kind,
    schemes: &[WebUrlScheme],
) -> Option<(Retained<AnyObject>, Option<SchemeServer>)> {
    // SAFETY: WebKit's documented API, sent dynamically.
    unsafe {
        let config: Retained<AnyObject> = msg_send![class(c"WKWebViewConfiguration"), new];
        // A phone's WKWebViewConfiguration answers `false` here, and a
        // page's `playsinline` does not help: the first frame of a video
        // the page plays takes the screen. The iPad, the Mac and the
        // other engines NSH embeds all play inline, so the iPhone does
        // too; a page whose own control asks for the whole screen gets it.
        let _: () = msg_send![&config, setAllowsInlineMediaPlayback: true];
        // A page's own full-screen control (`element.requestFullscreen`)
        // is off unless the configuration turns it on, and Safari has it
        // on: without it bilibili's player and every other page that asks
        // for the screen does nothing when its button is tapped. The
        // runtime runs on iOS 15.0, where the property is not there yet.
        let preferences: Retained<AnyObject> = msg_send![&config, preferences];
        let has_fullscreen: Bool =
            msg_send![&preferences, respondsToSelector: objc2::sel!(setElementFullscreenEnabled:)];
        if has_fullscreen.as_bool() {
            let _: () = msg_send![&preferences, setElementFullscreenEnabled: true];
        }
        if kind.incognito {
            let store: Retained<AnyObject> =
                msg_send![class(c"WKWebsiteDataStore"), nonPersistentDataStore];
            let _: () = msg_send![&config, setWebsiteDataStore: &*store];
        }
        // `zoomable`: pinch zoom past the page's viewport limits
        // (`user-scalable=no`, `maximum-scale`). WKWebView pinches
        // within them anyway.
        if kind.zoomable {
            let _: () = msg_send![&config, setIgnoresViewportScaleLimits: Bool::YES];
        }
        let server = web_scheme::serve(mtm, &config, schemes);
        let alloc: Allocated<AnyObject> = msg_send![class(c"WKWebView"), alloc];
        let web: Option<Retained<AnyObject>> = msg_send![alloc, initWithFrame: CGRect::new(CGPoint::ZERO, CGSize::ZERO), configuration: &*config];
        Some((web?, server))
    }
}

/// A `WKWebView` with nothing loaded, kept ready for the surface's next
/// `<webview>`: starting WebKit's processes takes most of the time until a
/// page shows, and they end with the last web view.
///
/// It is made when the surface's last web view goes, to take its place: an
/// app that never closes a page, or never shows one, has none, and none waits
/// beside a page that shows. It keeps WebKit's processes, so it goes too when
/// no web view takes it for a while ([`Self::WAIT`]), in the background and
/// under memory pressure.
#[derive(Default)]
pub(crate) struct SpareWeb {
    web: RefCell<Option<(Kind, Retained<AnyObject>)>>,
    /// Makes the next one, then ends it ([`Self::closed`]).
    timer: RefCell<Option<Retained<NSTimer>>>,
    /// How many web views the surface has.
    open: Cell<usize>,
    /// A view scrolled since the timer last looked.
    scrolled: Cell<bool>,
}

impl SpareWeb {
    /// How long after the last web view went the spare is made, in seconds:
    /// past the transition it went with.
    const DELAY: f64 = 0.5;

    /// How long no view has scrolled when the spare is made, in seconds.
    const STILL: f64 = 0.1;

    /// How long the spare waits for a web view to take it, in seconds.
    const WAIT: f64 = 10.0;

    /// The spare, for the web view that opens and takes it alone, if it is
    /// of `kind`. One of another kind goes, as does one on its way.
    fn take(&self, kind: Option<Kind>) -> Option<Retained<AnyObject>> {
        let spare = self.web.take();
        self.clear();
        spare
            .filter(|(made, _)| Some(*made) == kind)
            .map(|(_, web)| web)
    }

    /// A web view opened.
    fn opened(&self) {
        self.open.set(self.open.get() + 1);
    }

    /// A web view went. A spare of its `kind`, if one could take its place,
    /// follows the last one.
    fn closed(self: &Rc<Self>, kind: Option<Kind>) {
        self.open.set(self.open.get().saturating_sub(1));
        if let Some(kind) = kind
            && self.open.get() == 0
        {
            self.scrolled.set(false);
            self.make_in(Self::DELAY, kind);
        }
    }

    /// A view scrolled.
    pub(crate) fn scrolled(&self) {
        self.scrolled.set(true);
    }

    /// Makes a spare of `kind` in `seconds`, or once no view scrolls: it
    /// takes the main thread longer than a frame. In the background it makes
    /// none.
    fn make_in(self: &Rc<Self>, seconds: f64, kind: Kind) {
        self.after(seconds, move |spare, mtm| {
            if crate::surface::lifecycle(mtm) == Lifecycle::Background {
                return;
            }
            if spare.scrolled.take() {
                spare.make_in(Self::STILL, kind);
                return;
            }
            let web = web_view(mtm, kind, &[]);
            spare.web.replace(web.map(|(web, _)| (kind, web)));
            spare.after(Self::WAIT, |spare, _| spare.clear());
        });
    }

    /// Runs `then` in `seconds`, in place of what was to run, unless the
    /// surface is gone by then.
    fn after(self: &Rc<Self>, seconds: f64, then: impl Fn(&Rc<Self>, MainThreadMarker) + 'static) {
        let spare = Rc::downgrade(self);
        let run = RcBlock::new(move |_: NonNull<NSTimer>| {
            if let (Some(spare), Some(mtm)) = (spare.upgrade(), MainThreadMarker::new()) {
                then(&spare, mtm);
            }
        });
        // Scheduled in the run loop's default mode, which waits while a
        // finger scrolls.
        // SAFETY: the block runs on this run loop's thread, the main one.
        let timer =
            unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(seconds, false, &run) };
        if let Some(earlier) = self.timer.replace(Some(timer)) {
            earlier.invalidate();
        }
    }

    /// Lets go of the spare and its processes, or does not make the one on
    /// its way.
    pub(crate) fn clear(&self) {
        if let Some(timer) = self.timer.take() {
            timer.invalidate();
        }
        self.web.take();
    }
}

/// A web view: a `NshView` placed by the core, holding the WKWebView.
pub(crate) struct WebHost {
    pub(crate) view: Retained<NshView>,
    /// The WKWebView, made with the first props (`incognito` picks its
    /// website data store).
    web: Option<Retained<AnyObject>>,
    /// [`Self::make`] ran.
    made: bool,
    handler: Retained<WebHandler>,
    evaluations: Rc<nsh_platform_apple::web_evaluation::Evaluations>,
    /// Serves the URL schemes of the first props while the web view is
    /// here.
    schemes: Option<SchemeServer>,
    props: WebProps,
    /// The view's background, the page's until it paints.
    background: Cell<Color>,
    /// Whether the page is held within its content ([`Self::hold_page`]).
    holds_page: Cell<bool>,
    /// The `WKWebView`'s own background, kept while an opaque one of the
    /// view replaces it.
    own_background: RefCell<Option<Option<Retained<UIColor>>>>,
    /// The surface's web view made ahead.
    spare: Rc<SpareWeb>,
}

impl WebHost {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        mtm: MainThreadMarker,
        id: NodeId,
        control: EngineControl,
        access: std::sync::Arc<nsh_engine::Access>,
        keyboard: Rc<KeyboardEdge>,
        spare: Rc<SpareWeb>,
        dialogs: Dialogs,
        target: &Retained<EventTarget>,
    ) -> Self {
        let view = NshView::new(mtm);
        let evaluations = {
            let control = control.clone();
            nsh_platform_apple::web_evaluation::Evaluations::new(
                id,
                Box::new(move |id, kind, payload| control.dispatch_event(id, kind, payload)),
            )
        };
        // The transport's events are internal (the sink is the core): they
        // go to the node whether or not the app listens for them, and they
        // outlive this view (the engine handle keeps working after the host
        // is gone; the core's teardown needs them).
        let emit_control = control.clone();
        let emit: web_download::Emit = Rc::new(move |kind, payload| {
            emit_control.dispatch_event(id, kind, payload);
        });
        // A download's redirects are held to what its navigations are.
        let limits = Rc::new(web_download::WebLimits::default());
        let (grant, own) = (access.clone(), limits.clone());
        let allows: web_download::Allows = Rc::new(move |url: &str| {
            url.is_empty()
                || grant.allows_webview_in(
                    url,
                    own.origin.borrow().as_ref(),
                    own.navigation.borrow().as_ref(),
                )
        });
        let download = web_download::Transport::new(mtm, emit, allows);
        let handler = WebHandler::new(
            mtm,
            id,
            control,
            access,
            limits,
            download,
            evaluations.clone(),
            keyboard,
            dialogs,
            target,
        );
        Self {
            view,
            web: None,
            made: false,
            handler,
            evaluations,
            schemes: None,
            props: WebProps {
                // Forces the first `configure` to load.
                source: WebSource::Uri("".into()),
                ..WebProps::default()
            },
            spare,
            background: Cell::new(Color::default()),
            holds_page: Cell::new(false),
            own_background: RefCell::new(None),
        }
    }

    /// Whether `web` is its WKWebView.
    pub(crate) fn shows(&self, web: &UIView) -> bool {
        self.web
            .as_deref()
            .is_some_and(|w| std::ptr::addr_eq(w, web))
    }

    /// Watches where the page scrolls while it is not `scrollable`, to keep
    /// it there ([`WebHandler::keep_in_page`]); a scrollable page has nobody
    /// to call as it scrolls.
    fn hold_page(&self, hold: bool) {
        let Some(web) = &self.web else { return };
        if self.holds_page.replace(hold) == hold {
            return;
        }
        let handler = &*self.handler;
        // SAFETY: WebKit's documented scroll view and UIKit's and
        // Foundation's methods on it; the handler observes it exactly while
        // `holds_page`, which `drop` ends too.
        unsafe {
            let scroll: Retained<AnyObject> = msg_send![web, scrollView];
            let key = ns_string!("contentSize");
            let _: () = msg_send![&scroll, setDelegate: hold.then_some(handler)];
            if hold {
                let _: () = msg_send![
                    &scroll,
                    addObserver: handler,
                    forKeyPath: key,
                    options: 0usize,
                    context: std::ptr::null_mut::<c_void>()
                ];
            } else {
                let _: () = msg_send![&scroll, removeObserver: handler, forKeyPath: key];
            }
        }
    }

    /// The view's background is `color`.
    pub(crate) fn set_background(&self, color: Color) {
        if self.background.replace(color) != color {
            self.paint_background();
        }
    }

    /// `ref.focus()`: hands the page the hardware keyboard, whose keys go to
    /// what the page itself focused. Not again where it has it: WebKit's
    /// inner view is then the first responder. A web view needs no
    /// `focusable` for that; `focusable={false}` and `disabled`, its own or
    /// of a view around it, keep the keyboard out, as on the other platforms.
    pub(crate) fn focus(&self) {
        let Some(web) = &self.web else { return };
        if !self.view.takes_page_focus() {
            return;
        }
        // SAFETY: a `WKWebView` is a `UIView`.
        let ui: &UIView = unsafe { &*(Retained::as_ptr(web) as *const UIView) };
        if !holds_first_responder(ui) {
            ui.becomeFirstResponder();
        }
    }

    /// `ref.blur()`: takes the keyboard from the page, if it has it.
    pub(crate) fn blur(&self) {
        let Some(web) = &self.web else { return };
        // SAFETY: as in `focus`.
        let ui: &UIView = unsafe { &*(Retained::as_ptr(web) as *const UIView) };
        ui.endEditing(true);
    }

    /// An opaque background of the view shows until the page paints (and
    /// behind pages without one of their own), as on Windows, Linux and
    /// Android; with any other the `WKWebView` keeps its own.
    fn paint_background(&self) {
        let Some(web) = &self.web else { return };
        let (r, g, b, a) = self.background.get().to_f64();
        let color = (a >= 1.0).then(|| UIColor::colorWithRed_green_blue_alpha(r, g, b, 1.0));
        let mut own = self.own_background.borrow_mut();
        if color.is_none() && own.is_none() {
            return;
        }
        // SAFETY: a `WKWebView` is a `UIView`; `underPageBackgroundColor`
        // is there since iOS 15.0, the runtime's oldest, and `nil` gives it
        // and the scroll view's color back to WebKit.
        unsafe {
            let ui: &UIView = &*(Retained::as_ptr(web) as *const UIView);
            let scroll: Retained<AnyObject> = msg_send![web, scrollView];
            if own.is_none() {
                *own = Some(ui.backgroundColor());
            }
            ui.setOpaque(color.is_none());
            match &color {
                Some(color) => ui.setBackgroundColor(Some(color)),
                None => ui.setBackgroundColor(own.take().flatten().as_deref()),
            }
            let _: () = msg_send![&scroll, setBackgroundColor: color.as_deref()];
            let _: () = msg_send![web, setUnderPageBackgroundColor: color.as_deref()];
        }
    }

    /// Makes the WKWebView, or takes the surface's spare one: keeping its
    /// website data in memory only (a store of its own) when `incognito`,
    /// serving the app's URL schemes.
    fn make(&mut self, p: &WebProps) {
        self.made = true;
        if !webkit() {
            // No WKWebView: the app hears it and shows what it has instead.
            self.handler.send(
                EventKind::Error,
                EventPayload::Map(vec![
                    (
                        "message",
                        PayloadValue::Str("WebKit cannot be loaded".into()),
                    ),
                    (
                        "code",
                        PayloadValue::Str(nsh_core::element::codes::UNAVAILABLE.into()),
                    ),
                ]),
            );
            return;
        }
        let kind = Kind::of(p);
        // One with URL schemes of its own is always made anew.
        let web = match self.spare.take(p.url_schemes.is_empty().then_some(kind)) {
            Some(web) => web,
            None => {
                let made = web_view(self.handler.mtm(), kind, &p.url_schemes);
                let Some((web, schemes)) = made else { return };
                self.schemes = schemes;
                web
            }
        };
        let handler = &self.handler;
        // SAFETY: WebKit's documented API, sent dynamically; the handler
        // is unregistered when the host is dropped.
        unsafe {
            let config: Retained<AnyObject> = msg_send![&web, configuration];
            let content: Retained<AnyObject> = msg_send![&config, userContentController];
            let _: () = msg_send![&content, addScriptMessageHandler: &**handler, name: &*NSString::from_str("nsh")];
            let _: () = msg_send![&web, setNavigationDelegate: &**handler];
            let _: () = msg_send![&web, setUIDelegate: &**handler];
            // Safari's Web Inspector reaches the page in development hosts
            // only, never in packaged apps (iOS 16.4 on; earlier systems
            // have no switch).
            let responds: bool = msg_send![&web, respondsToSelector: objc2::sel!(setInspectable:)];
            if responds {
                let _: () = msg_send![&web, setInspectable: Bool::new(cfg!(feature = "dev"))];
            }
            let ui: &UIView = &*(Retained::as_ptr(&web) as *const UIView);
            ui.setAutoresizingMask(
                UIViewAutoresizing::FlexibleWidth | UIViewAutoresizing::FlexibleHeight,
            );
            ui.setFrame(self.view.bounds());
            self.view.addSubview(ui);
        }
        self.evaluations.set_web(Some(&web));
        self.web = Some(web);
        self.spare.opened();
        self.paint_background();
    }

    pub(crate) fn configure(&mut self, p: WebProps) {
        self.handler.set_defer_downloads(p.defer_downloads);
        // Before the source loads: it applies to that navigation.
        self.handler.set_allow_origin(p.allow_origin.clone());
        self.handler
            .set_allow_navigation(p.allow_navigation.clone());
        if !self.made {
            // The core keeps `incognito` and the URL schemes from changing
            // once it is made.
            self.make(&p);
        }
        let Some(web) = &self.web else {
            self.props = p;
            return;
        };
        if !p.javascript_enabled {
            self.evaluations.scripts_disabled();
        }
        // SAFETY: WebKit's documented API.
        unsafe {
            let scripts_changed = p.injected_js != self.props.injected_js
                || p.injected_js_before != self.props.injected_js_before
                || self.props.source == WebSource::Uri("".into());
            if scripts_changed {
                let config: Retained<AnyObject> = msg_send![web, configuration];
                let content: Retained<AnyObject> = msg_send![&config, userContentController];
                let _: () = msg_send![&content, removeAllUserScripts];
                let add = |source: &str, at_end: bool| {
                    let alloc: Allocated<AnyObject> = msg_send![class(c"WKUserScript"), alloc];
                    let script: Retained<AnyObject> = msg_send![
                        alloc,
                        initWithSource: &*NSString::from_str(source),
                        injectionTime: at_end as isize,
                        forMainFrameOnly: Bool::YES
                    ];
                    let _: () = msg_send![&content, addUserScript: &*script];
                };
                add(BRIDGE, false);
                if let Some(js) = &p.injected_js_before {
                    add(js, false);
                }
                if let Some(js) = &p.injected_js {
                    add(js, true);
                }
            }
            let ua = p.user_agent.as_deref().map(NSString::from_str);
            let _: () = msg_send![web, setCustomUserAgent: ua.as_deref()];
            let scroll: Retained<AnyObject> = msg_send![web, scrollView];
            let _: () = msg_send![&scroll, setScrollEnabled: Bool::new(p.scrollable)];
            self.hold_page(!p.scrollable);
            let _: () = msg_send![web, setAllowsBackForwardNavigationGestures: Bool::new(p.back_forward_gestures)];
            let config: Retained<AnyObject> = msg_send![web, configuration];
            let prefs: Retained<AnyObject> = msg_send![&config, defaultWebpagePreferences];
            let _: () =
                msg_send![&prefs, setAllowsContentJavaScript: Bool::new(p.javascript_enabled)];
            if p.source != self.props.source || scripts_changed {
                // Without a source the page, which `load()` may have opened,
                // stays.
                if p.source != WebSource::None {
                    self.handler.app_loads();
                    self.handler
                        .set_app_page(AppPage::shown(&p.source, &p.url_schemes));
                }
                match &p.source {
                    WebSource::Uri(uri) => {
                        if let Some(url) = NSURL::URLWithString(&NSString::from_str(uri)) {
                            let request: Retained<AnyObject> =
                                msg_send![class(c"NSURLRequest"), requestWithURL: &*url];
                            let _: Option<Retained<AnyObject>> =
                                msg_send![web, loadRequest: &*request];
                        }
                    }
                    WebSource::Html { html, base_url } => {
                        let base = base_url
                            .as_deref()
                            .and_then(|b| NSURL::URLWithString(&NSString::from_str(b)));
                        let _: Option<Retained<AnyObject>> = msg_send![web, loadHTMLString: &*NSString::from_str(html), baseURL: base.as_deref()];
                    }
                    WebSource::None => {}
                }
            }
        }
        self.props = p;
    }

    /// `reload()`, `goBack()`, `goForward()`, `stopLoading()`,
    /// `injectJavaScript()`, `postMessage()` and `load()`.
    pub(crate) fn command(&self, command: &nsh_core::Command) {
        if let nsh_core::Command::WebViewRequest(request) = command {
            self.handler.web_request(request);
            return;
        }
        match command {
            nsh_core::Command::Evaluate { request, script } => {
                self.evaluations
                    .start(*request, script, self.props.javascript_enabled);
                return;
            }
            nsh_core::Command::CancelEvaluate { request } => {
                self.evaluations.cancel(*request);
                return;
            }
            nsh_core::Command::Reload
            | nsh_core::Command::GoBack
            | nsh_core::Command::GoForward
            | nsh_core::Command::Load(_) => {
                self.handler.app_loads();
            }
            _ => {}
        }
        let Some(web) = &self.web else { return };
        let script = match command {
            nsh_core::Command::InjectJavaScript(js) => Some(js.clone()),
            nsh_core::Command::PostMessage(data) => Some(format!(
                "window.dispatchEvent(new MessageEvent('message', {{ data: {} }}));",
                js_string(data)
            )),
            _ => None,
        };
        // SAFETY: WebKit's documented API.
        unsafe {
            match (command, script) {
                (_, Some(js)) => {
                    let _: () = msg_send![web, evaluateJavaScript: &*NSString::from_str(&js), completionHandler: std::ptr::null::<AnyObject>()];
                }
                (nsh_core::Command::Reload, _) => {
                    let _: Option<Retained<AnyObject>> = msg_send![web, reload];
                }
                (nsh_core::Command::GoBack, _) => {
                    let _: Option<Retained<AnyObject>> = msg_send![web, goBack];
                }
                (nsh_core::Command::GoForward, _) => {
                    let _: Option<Retained<AnyObject>> = msg_send![web, goForward];
                }
                (nsh_core::Command::StopLoading, _) => {
                    let _: () = msg_send![web, stopLoading];
                }
                // Only this request carries the headers; WebKit makes its
                // subresources' and later navigations' requests itself.
                (nsh_core::Command::Load(load), _) => {
                    let Some(url) = NSURL::URLWithString(&NSString::from_str(&load.src)) else {
                        return;
                    };
                    let request: Retained<AnyObject> =
                        msg_send![class(c"NSMutableURLRequest"), requestWithURL: &*url];
                    for (name, value) in &load.headers {
                        let _: () = msg_send![
                            &request,
                            setValue: &*NSString::from_str(value),
                            forHTTPHeaderField: &*NSString::from_str(name)
                        ];
                    }
                    self.handler
                        .set_app_page(AppPage::opened(&load.src, &self.props.url_schemes));
                    let _: Option<Retained<AnyObject>> = msg_send![web, loadRequest: &*request];
                }
                _ => {}
            }
        }
    }
    /// The events the app listens to changed: downloads are held for the
    /// core while it listens for either download event.
    pub(crate) fn set_events(&self, events: EventMask) {
        self.handler.set_events(events);
    }

    /// Pauses what the page plays; it still shows.
    pub(crate) fn silence(&self) {
        let Some(web) = &self.web else { return };
        let done: Option<&block2::Block<dyn Fn()>> = None;
        // SAFETY: WKWebView's documented API (iOS 15); the handler is nullable.
        let _: () = unsafe { msg_send![web, pauseAllMediaPlaybackWithCompletionHandler: done] };
    }

    /// Carries out a web view request the core asked this view for.
    pub(crate) fn web_request(&self, request: &WebViewRequest) {
        self.handler.web_request(request);
    }
}

fn holds_first_responder(view: &UIView) -> bool {
    view.isFirstResponder()
        || view
            .subviews()
            .iter()
            .any(|child| holds_first_responder(&child))
}

impl Drop for WebHost {
    fn drop(&mut self) {
        self.hold_page(false);
        // A transfer still writing keeps the transport (and its events)
        // alive until WebKit confirms it stopped, so the core can clean its
        // staging directory afterwards.
        self.handler.cancel_downloads();
        self.handler.close_dialogs();
        self.evaluations.dispose();
        let Some(web) = &self.web else { return };
        // SAFETY: breaks the cycle web view -> controller -> handler.
        unsafe {
            let _: () = msg_send![web, setNavigationDelegate: std::ptr::null::<AnyObject>()];
            let _: () = msg_send![web, setUIDelegate: std::ptr::null::<AnyObject>()];
            let config: Retained<AnyObject> = msg_send![web, configuration];
            let content: Retained<AnyObject> = msg_send![&config, userContentController];
            let _: () =
                msg_send![&content, removeScriptMessageHandlerForName: &*NSString::from_str("nsh")];
        }
        let _ = &self.handler;
        // An app that closed one page is likely to open another.
        let plain = self.props.url_schemes.is_empty();
        self.spare.closed(plain.then(|| Kind::of(&self.props)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Kind = Kind {
        incognito: false,
        zoomable: false,
    };

    #[test]
    fn a_spare_web_view_follows_only_the_last_one_that_went() {
        let spare = Rc::new(SpareWeb::default());
        let on_its_way = || spare.timer.borrow().is_some();
        spare.opened();
        spare.opened();
        spare.closed(Some(PLAIN));
        assert!(!on_its_way(), "a page still shows");
        spare.closed(Some(PLAIN));
        assert!(on_its_way());
        // The page that opens before it is made has its place.
        assert!(spare.take(Some(PLAIN)).is_none());
        assert!(!on_its_way());
        // One with URL schemes of its own went last.
        spare.opened();
        spare.closed(None);
        assert!(!on_its_way());
    }

    #[test]
    fn a_spare_web_view_goes_to_a_page_of_its_kind_only() {
        let spare = SpareWeb::default();
        let made = || Retained::into_super(NSObject::new());
        for (kind, taken) in [
            (Some(PLAIN), true),
            (
                Some(Kind {
                    incognito: true,
                    ..PLAIN
                }),
                false,
            ),
            (None, false),
        ] {
            spare.web.replace(Some((PLAIN, made())));
            assert_eq!(spare.take(kind).is_some(), taken, "{kind:?}");
            assert!(spare.web.borrow().is_none(), "none stays beside a page");
        }
    }
}
