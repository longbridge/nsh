//! Web views: WebKitGTK 6.0, opened on first use (`webkit`, feature `webview`).
//!
//! A `WebKitWebView` is a GTK widget like any other: hosted in its node's
//! view and filling it ([`fill`]), it is drawn inside the view's snapshot
//! (WebKit appends the page as a render node), so it stacks, clips and
//! fades with nsh's content as text fields and videos do. Views mounted
//! after it, modals and their scrim, dialogs, toasts and the development
//! overlays draw over it; `overflow: hidden` ancestors clip it, opacity
//! and transforms apply to it, hidden screens unmap it (WebKit then
//! throttles the page), and a departing screen's `gtk::WidgetPaintable`
//! holds its last frame. No composition surface (a separate window, as
//! WebView2 on Windows) is needed. GTK's picking ignores nsh's clipping,
//! so pointer events that GTK would send to the clipped-off part of a page
//! are kept from it (`crate::input`).
//!
//! As on iOS and macOS, pages talk to the app through
//! `window.nsh.postMessage(data)` (a script message handler,
//! `onMessage`), and `postMessage()` dispatches a `message` event on the
//! page's `window`. Events are the iOS ones: `onLoadStart` and
//! `onNavigationStateChange` when a navigation starts, `onLoad` and
//! `onNavigationStateChange` when it finishes, `onError` when it fails
//! (not for cancelled ones), with WebKit's error page left out.
//!
//! Navigations are decided natively (`decide-policy`) from the app's
//! `webview` capability, never by asking JS. WebKitGTK does not say which
//! frame a navigation is for, so the capability applies to the
//! navigations of frames too (an `iframe` of a host that is not granted
//! stays empty), where iOS and macOS only check the main frame's.
//! Responses WebKit cannot show are refused rather than downloaded.
//!
//! A download is a transport: WebKit holds it without a destination and
//! the core hears its offer (`DownloadOffer`), chooses the staging path
//! (`StartDownload`) or cancels it. This backend never picks a destination,
//! publishes a file or removes one; it only writes where the core says
//! and reports the writer's end.
//!
//! Props: `injectedJavaScriptBeforeContentLoaded` and `injectedJavaScript`
//! are user scripts of the top frame (at the document's start and end);
//! `javaScriptEnabled` is WebKit's `enable-javascript-markup` (the page's
//! own scripts; injected ones still run, as with WebKit on Apple
//! platforms); `scrollable: false` is a script that hides the top
//! document's overflow ([`webview::scroll_script`]; inner scrollable
//! elements still scroll, as with iOS's scroll view), and wheels over such
//! a page go to the scroll views around it; `allowsBackForwardNavigationGestures` is
//! `enable-back-forward-navigation-gestures` (touchpad swipes); the user
//! agent is WebKit's `user-agent` setting. Pages follow the app's color
//! scheme (`prefers-color-scheme`) through GTK's settings, which the
//! surface sets from it (`crate::system`).
//!
//! Website data (cookies, local storage, IndexedDB, the cache) is kept per
//! app id, in a `NetworkSession` of the app's own:
//! `$XDG_DATA_HOME/<app id>/webkit` and `$XDG_CACHE_HOME/<app id>/webkit`
//! (cookies in `cookies.sqlite` there), as the Windows backend keeps a
//! WebView2 profile per app id. The session lives as long as one of the
//! app's web views does, and WebKit's network process with it: an app
//! that has closed its last web view, such as one left running in the
//! tray, doesn't keep that process. The next web view starts a new one,
//! which reads the data from disk; only session cookies (those without an
//! expiry, which WebKit keeps in memory) end with it, as when a browser
//! is closed.
//! An `incognito` web view has an ephemeral `NetworkSession` of its own
//! instead, made with it: its data stays in memory and goes with it.
//!
//! The URL schemes the app serves (`WebView::url_scheme`) are registered on
//! the web context and answered per web view (`super::web_scheme`).
//!
//! Keys: a focused page gets them first. Escape the page does not use
//! comes back to the window, where it leaves the page as it leaves a text
//! field (`crate::navigation`). Alt+Left, the Back key and the mouse's
//! back button go back in the page's history when it has one, else back
//! in the app; Alt+Right, the Forward key and the forward button go
//! forward in the page (WebKitGTK treats arrows as used, so Alt+Left
//! would never reach the window).

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, OnceLock},
};

use gtk4::{self as gtk, gdk, glib, prelude::*};
use nsh_core::{
    Command, EventKind, EventPayload, JsonValue, PayloadValue, WebProps, WebSource,
    web_resource::{AppPage, WebUrlScheme},
    webview::{
        self, DownloadEnd, DownloadOffer, DownloadOutcome, WebDownloadSource, WebViewOperation,
        WebViewRequest,
    },
};
use nsh_engine::{Access, EngineControl};

use super::{
    Emitter, UNSCROLLABLE, error, fill_sized,
    webkit::{
        Download, LoadEvent, NavigationPolicyDecision, NetworkSession, PolicyDecisionType,
        ResponsePolicyDecision, URIRequest, URIResponse, UserContentManager,
        UserMediaPermissionRequest, UserScriptInjectionTime, WebView,
    },
};
use crate::{decor::rgba, surface::Surface, view::NshView};

/// Lets pages talk to the app: `window.nsh.postMessage(data)`, which posts to
/// the script message handler `handler`. WebKit gives every frame of a page
/// its handlers and does not name the frame that posts, so `handler` is a name
/// no page can guess ([`handler_name`]) and WebKit does not list. Only this
/// script knows it: it runs in the page alone. It also runs once in a window:
/// WebKit runs it again when the page calls `document.open()`, with what the
/// page replaced by then, which could read the name for a frame to use later.
fn bridge(handler: &str) -> String {
    format!(
        "(function () {{ 'use strict'; if ('__nshBridge' in window) return; \
         Object.defineProperty(window, '__nshBridge', {{ value: true }}); \
         const handler = window.webkit.messageHandlers.{handler}, \
         post = handler.postMessage.bind(handler), string = String; \
         window.nsh = {{ postMessage: function (data) {{ post(string(data)); }} }}; }})();"
    )
}

/// The `handler` of [`bridge`], with 128 random bits: one for the process, as
/// no page reads it and GLib keeps the name of every signal connected to.
fn handler_name() -> Result<&'static str, String> {
    static NAME: OnceLock<Result<String, String>> = OnceLock::new();
    let name = NAME.get_or_init(|| {
        use std::{fmt::Write, io::Read};
        let mut bytes = [0u8; 16];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut random| random.read_exact(&mut bytes))
            .map_err(|err| format!("no random numbers for the web view: {err}"))?;
        Ok(bytes.iter().fold("nsh".to_owned(), |mut name, byte| {
            let _ = write!(name, "{byte:02x}");
            name
        }))
    });
    name.as_deref().map_err(Clone::clone)
}

/// What loads a page into its web view.
type PendingLoad = Box<dyn FnOnce(&WebView)>;

/// What a web view's signal handlers share.
pub(super) struct Shared {
    emitter: Emitter,
    /// The engine's control, captured when the view was made: the internal
    /// download events (offers, ends, replies) go through it, so a writer's
    /// stop confirmation still reaches the core after the surface (and this
    /// view) is gone. UI events keep [`Self::emit`]'s surface-bound
    /// lifetime.
    control: Option<EngineControl>,
    /// Async callbacks may outlive this view or the engine it belonged to.
    live: Cell<bool>,
    /// What the app may show (its `webview` capability); `None`: nothing
    /// is known about the app, so nothing is refused.
    access: Option<Arc<Access>>,
    /// The current navigation failed (WebKit still finishes it).
    failed: Cell<bool>,
    /// The core asked this view to hold downloads (`defer_downloads`);
    /// an app listener asks for the same.
    defer_downloads: Cell<bool>,
    /// The web view's `allowOrigin`, from its latest props.
    allow_origin: RefCell<Option<nsh_core::access::WebOrigin>>,
    /// The web view's `allowNavigation`, from its latest props.
    allow_navigation: RefCell<Option<nsh_core::access::WebHosts>>,
    /// The URL schemes it serves, from the props it was made with.
    url_schemes: Vec<WebUrlScheme>,
    /// The page of one of them the app itself opened last, if it did: its
    /// pages may link to each other.
    app_page: RefCell<AppPage>,
    /// Downloads WebKit started for this page, by their id.
    downloads: RefCell<HashMap<String, Rc<DownloadState>>>,
    /// The id the next download is reported with.
    next_download: Cell<u64>,
    /// The page's `evaluate` requests (set once the page is made).
    evaluations: std::cell::OnceCell<Rc<super::web_evaluation::Evaluations>>,
    /// The latest load, until the web view can show it ([`WebHost::load`]).
    pending: RefCell<Option<PendingLoad>>,
    /// The first page is still pending: no web process runs yet.
    unstarted: Cell<bool>,
    /// `scrollable`, once it changed while a page was there.
    scrolls: Cell<Option<bool>>,
}

impl Shared {
    fn emit(&self, kind: EventKind, payload: impl FnOnce() -> EventPayload) {
        if self.live.get() {
            self.emitter.emit(kind, payload);
        }
    }

    /// Reports a transport event to the core, whether or not the app
    /// listens for it: the core decides what the app hears. The node may
    /// be gone already (teardown); the captured control still delivers it.
    fn report(&self, kind: EventKind, payload: EventPayload) {
        self.dispatch(kind, payload);
    }

    /// Answers a [`Command::WebViewRequest`] `id`: its value, or the
    /// error. Sent even when nothing listens: the core is waiting. A
    /// teardown cancellation is answered too, so the core knows the
    /// native writer stopped before it removes anything.
    fn reply(&self, id: u64, result: Result<JsonValue, String>) {
        self.dispatch(EventKind::WebViewReply, webview::reply(id, result));
    }

    /// Sends an internal download event (offer, end, reply) to the core.
    /// The engine control was captured with this view: it outlives the
    /// surface, so the last stop acknowledgement is not lost when the view
    /// is disposed (the core then cleans its staging directory). UI events
    /// keep [`Self::emit`] and drop with the surface.
    fn dispatch(&self, kind: EventKind, payload: EventPayload) {
        if let Some(control) = &self.control {
            control.dispatch_event(self.emitter.id, kind, payload);
        } else if let Some(surface) = self.emitter.surface.upgrade() {
            // No engine ran when the view was made: the surface may still
            // take the event (a test host, for instance).
            surface.event(self.emitter.id, kind, payload);
        }
    }

    /// Whether this page's downloads are wanted at all: the core's
    /// `defer_downloads` prop (the Rust `onDownload`/`onDownloadPending`
    /// builders set it) or an app listener for either lifecycle event. The
    /// core decides which mode applies; without either, WebKit's default
    /// (nothing written) stands.
    fn offers_downloads(&self) -> bool {
        self.defer_downloads.get()
            || self.emitter.listens(EventKind::DownloadPending)
            || self.emitter.listens(EventKind::Download)
    }
}

/// A download WebKit holds for a page: reported to the core, which
/// chooses its staging path or cancels it.
///
/// WebKit creates the destination file itself; nothing is written before
/// the core's `StartDownload`. This backend keeps no file policy of its
/// own: the core stages, publishes and cleans up.
struct DownloadState {
    download: Download,
    /// Handlers on `download`, disconnected when it ends.
    handlers: RefCell<Vec<glib::SignalHandlerId>>,
    /// The id its events use.
    id: String,
    /// Whether the offer was reported (WebKit asks once).
    offered: Cell<bool>,
    /// The `StartDownload` request (its core id) waiting for WebKit to
    /// create the destination file.
    starting: Cell<Option<u64>>,
    /// The `CancelDownload` request (its core id) waiting for the writer
    /// to stop, so it is answered only then.
    cancelling: Cell<Option<u64>>,
    /// WebKit created the destination: the transfer writes.
    started: Cell<bool>,
    /// WebKit reported its end: nothing is answered or reported twice.
    ended: Cell<bool>,
}

impl DownloadState {
    /// Stops listening (so the download's handlers do not keep this for
    /// ever).
    fn disconnect(&self) {
        for id in self.handlers.borrow_mut().drain(..) {
            self.download.disconnect(id);
        }
    }

    /// Stops the transfer for teardown, keeping its callbacks connected
    /// until WebKit reports that writing stopped (a pending core request
    /// is answered then).
    fn cancel_for_cleanup(&self) {
        // CancelDownload may already precede Delete in the same mount batch.
        // A second WebKit cancel can deliver an IPC reply after its download client was retired.
        if !self.ended.get() && self.cancelling.get().is_none() {
            self.download.cancel();
        }
    }
}

/// A web view: the page filling its node's view.
pub(super) struct WebHost {
    web: WebView,
    content: UserContentManager,
    /// The app's network session (cookies, downloads).
    session: NetworkSession,
    /// What the handlers share (replies, downloads).
    shared: Rc<Shared>,
    /// Handlers on `web` (disconnected when the host goes).
    handlers: Vec<glib::SignalHandlerId>,
    /// The session's `download-started` handler: this view's downloads.
    download_started: Option<glib::SignalHandlerId>,
    /// The script message handler, on `content`.
    message: Option<glib::SignalHandlerId>,
    /// The props applied (`None` before the first).
    props: Option<WebProps>,
    /// WebKit's own background (white), for views without an opaque one.
    default_background: gdk::RGBA,
    /// Serves the URL schemes of the first props while the web view is
    /// here (held for its drop).
    _schemes: Option<super::web_scheme::SchemeServer>,
}

impl WebHost {
    /// Makes the page with its first props: `incognito` gives it an
    /// ephemeral network session of its own, and it serves the app's URL
    /// schemes.
    pub(super) fn new(surface: &Rc<Surface>, view: &NshView, p: &WebProps) -> Result<Self, String> {
        let incognito = p.incognito;
        // Internal download events must outlive this view, so capture the
        // engine's handle now, while the app that mounts the view runs.
        let mut control = None;
        surface.control(|c| control = Some(c.clone()));
        let shared = Rc::new(Shared {
            emitter: Emitter {
                surface: Rc::downgrade(surface),
                view: view.downgrade(),
                id: view.id(),
            },
            control,
            live: Cell::new(true),
            access: surface.native.access.borrow().clone(),
            failed: Cell::new(false),
            defer_downloads: Cell::new(p.defer_downloads),
            allow_origin: RefCell::new(p.allow_origin.clone()),
            allow_navigation: RefCell::new(p.allow_navigation.clone()),
            url_schemes: p.url_schemes.clone(),
            app_page: RefCell::default(),
            downloads: RefCell::default(),
            next_download: Cell::new(0),
            evaluations: std::cell::OnceCell::new(),
            pending: RefCell::default(),
            unstarted: Cell::new(false),
            scrolls: Cell::new(None),
        });
        let content = UserContentManager::new()?;
        let handler = handler_name()?;
        content.register_script_message_handler(handler);
        let session = if incognito {
            NetworkSession::new_ephemeral()?
        } else {
            session(&surface.native.app_id.borrow())?
        };
        let web = WebView::new(&session, &content)?;
        // WebKitGTK's inspector reaches the page in development hosts only,
        // never in packaged apps.
        if let Some(settings) = web.settings() {
            settings.set_enable_developer_extras(cfg!(feature = "dev"));
        }
        let schemes = super::web_scheme::serve(&web, &p.url_schemes);
        let _ = shared
            .evaluations
            .set(super::web_evaluation::Evaluations::new(&web, {
                // The core waits for every reply: it goes through the engine's
                // control, as download replies do.
                let shared = Rc::downgrade(&shared);
                Box::new(move |kind, payload| {
                    if let Some(shared) = shared.upgrade() {
                        shared.dispatch(kind, payload);
                    }
                })
            }));
        let default_background = web.background_color();
        let download_started = {
            let shared = shared.clone();
            let page = web.clone();
            session.connect_download_started(move |download| {
                // Every page of the app hears the app's session: only the
                // page that started it answers for it.
                if download.web_view().is_some_and(|view| view == page) {
                    started_download(&shared, download);
                }
            })
        };
        let message = {
            let shared = shared.clone();
            content.connect_script_message_received(handler, move |data| {
                shared.emit(EventKind::Message, || {
                    EventPayload::Map(vec![("data", PayloadValue::Str(data))])
                });
            })
        };
        let mut handlers = vec![
            decide_policy(&web, &shared),
            permission_request(&web, &shared),
            load_changed(&web, &shared),
            load_failed(&web, &shared),
            web.connect_web_process_terminated({
                let shared = shared.clone();
                move |reason| {
                    log::warn!(target: "js", "web view: the page's process ended ({reason:?})");
                    if let Some(evaluations) = shared.evaluations.get() {
                        evaluations.process_terminated();
                    }
                    // The app keeps running; the page comes back on its next reload.
                    shared.emit(EventKind::Error, || {
                        EventPayload::Map(vec![
                            (
                                "message",
                                PayloadValue::Str(format!(
                                    "The web content process terminated ({reason:?})"
                                )),
                            ),
                            (
                                "code",
                                PayloadValue::Str(
                                    nsh_core::element::codes::WEBVIEW_TERMINATED.into(),
                                ),
                            ),
                        ])
                    });
                }
            }),
        ];
        handlers.push(web.connect_map({
            let shared = shared.clone();
            move |web| load_when_sized(web, &shared)
        }));
        history_keys(&web, surface);
        presses(&web, surface, view.id());
        fill_sized(view, web.upcast_ref());
        Ok(WebHost {
            web,
            content,
            session,
            shared,
            handlers,
            download_started: Some(download_started),
            message: Some(message),
            props: None,
            default_background,
            _schemes: schemes,
        })
    }

    /// The page and what its requests share: a command is carried out and a
    /// request answered with these, outside the hosts' borrow (WebKit may call back at once).
    pub(super) fn request_target(&self) -> (WebView, Rc<Shared>) {
        (self.web.clone(), self.shared.clone())
    }

    /// The page's `evaluate` requests and whether it runs scripts (to call
    /// outside the hosts' borrow).
    pub(super) fn evaluations(&self) -> Option<(Rc<super::web_evaluation::Evaluations>, bool)> {
        let scripts = self.props.as_ref().is_none_or(|p| p.javascript_enabled);
        Some((self.shared.evaluations.get()?.clone(), scripts))
    }

    pub(super) fn set(&mut self, view: &NshView, p: &WebProps) {
        let web = &self.web;
        self.shared.defer_downloads.set(p.defer_downloads);
        // Before the source loads: it applies to that navigation.
        *self.shared.allow_origin.borrow_mut() = p.allow_origin.clone();
        *self.shared.allow_navigation.borrow_mut() = p.allow_navigation.clone();
        let old = self.props.take();
        let first = old.is_none();
        let old = old.unwrap_or_default();
        let scripts_changed = first
            || p.injected_js != old.injected_js
            || p.injected_js_before != old.injected_js_before;
        let scrolls_changed = first || p.scrollable != old.scrollable;
        if scripts_changed || scrolls_changed {
            self.content.remove_all_scripts();
            let add = |source: &str, time| self.content.add_script(source, time);
            // It has a name: the host was made with it.
            if let Ok(handler) = handler_name() {
                add(&bridge(handler), UserScriptInjectionTime::Start);
            }
            if !p.scrollable {
                add(
                    &webview::scroll_script(false),
                    UserScriptInjectionTime::Start,
                );
            }
            if let Some(js) = &p.injected_js_before {
                add(js, UserScriptInjectionTime::Start);
            }
            if let Some(js) = &p.injected_js {
                add(js, UserScriptInjectionTime::End);
            }
        }
        if scrolls_changed {
            if p.scrollable {
                web.remove_css_class(UNSCROLLABLE);
            } else {
                web.add_css_class(UNSCROLLABLE);
            }
            // The page that is there; before the first one a script would
            // start the web process too early ([`WebHost::load`]).
            if web.uri().is_some() {
                web.evaluate_javascript(&webview::scroll_script(p.scrollable), |_| {});
                self.shared.scrolls.set(Some(p.scrollable));
            }
        }
        if let Some(settings) = web.settings() {
            settings.set_user_agent(p.user_agent.as_deref());
            settings.set_enable_javascript_markup(p.javascript_enabled);
            settings.set_enable_back_forward_navigation_gestures(p.back_forward_gestures);
        }
        // An opaque background of the view shows until the page paints
        // (and behind pages without one of their own), as on Windows.
        let background = view.state().style.background_color;
        if background.to_f64().3 >= 1.0 {
            web.set_background_color(&rgba(background));
        } else {
            web.set_background_color(&self.default_background);
        }
        // Scripts apply to pages loaded from now on: load again.
        if first || p.source != old.source || scripts_changed {
            self.load(&p.source);
        }
        self.props = Some(p.clone());
    }
}

impl WebHost {
    /// Loads `source`, once the web view is mapped and has a size. The
    /// first load starts the page's web process with the size the view has
    /// then. At 0 × 0 WebKit's compositor may begin a frame before the real
    /// size reaches it, and never ends that one (`renderLayerTree` leaves
    /// its state in progress when the viewport is empty): the page loads
    /// and runs, but the view stays blank for good, whatever happens to it
    /// later. A widget is mapped before its first allocation.
    fn load(&self, source: &WebSource) {
        let source = source.clone();
        if !matches!(source, WebSource::None) {
            self.shared.unstarted.set(self.web.uri().is_none());
        }
        let shared = self.shared.clone();
        *self.shared.pending.borrow_mut() = Some(Box::new(move |web| load(web, &shared, &source)));
        load_when_sized(&self.web, &self.shared);
    }
}

fn sized(web: &WebView) -> bool {
    web.is_mapped() && web.width() > 0 && web.height() > 0
}

/// Loads the pending page if the web view can show it now, on a later
/// frame if it is mapped but not allocated yet, else once it is mapped.
fn load_when_sized(web: &WebView, shared: &Rc<Shared>) {
    let run = |web: &WebView, shared: &Shared| {
        let load = shared.pending.borrow_mut().take();
        if let Some(load) = load {
            shared.unstarted.set(false);
            load(web);
        }
    };
    if sized(web) {
        run(web, shared);
    } else if web.is_mapped() && shared.pending.borrow().is_some() {
        let shared = Rc::downgrade(shared);
        web.add_tick_callback(move |web, _| {
            let Some(shared) = shared.upgrade().filter(|s| s.live.get()) else {
                return glib::ControlFlow::Break;
            };
            if sized(web) {
                run(web, &shared);
            } else if web.is_mapped() {
                return glib::ControlFlow::Continue;
            }
            glib::ControlFlow::Break
        });
    }
}

fn load(web: &WebView, shared: &Shared, source: &WebSource) {
    // Without a source the page, which `load()` may have opened, stays.
    if *source != WebSource::None {
        *shared.app_page.borrow_mut() = AppPage::shown(source, &shared.url_schemes);
    }
    match source {
        WebSource::Uri(uri) => web.load_uri(uri),
        WebSource::Html { html, base_url } => web.load_html(html, base_url.as_deref()),
        WebSource::None => {}
    }
}

impl Drop for WebHost {
    fn drop(&mut self) {
        if let Some(evaluations) = self.shared.evaluations.get() {
            evaluations.dispose();
        }
        self.shared.live.set(false);
        // A removal animation may keep the view on screen a little longer:
        // it shows the page as it was, without loading or reporting.
        self.web.stop_loading();
        for id in self.handlers.drain(..) {
            self.web.disconnect(id);
        }
        if let Some(id) = self.download_started.take() {
            self.session.disconnect(id);
        }
        // Downloads of this page still under way: their native writers are
        // cancelled, and their callbacks stay connected until WebKit
        // reports the write stopped: a `CancelDownload` already waiting is
        // answered then, and nothing else (the core owns the staging
        // directory).
        let downloads = std::mem::take(&mut *self.shared.downloads.borrow_mut());
        for download in downloads.into_values() {
            download.cancel_for_cleanup();
        }
        if let Some(id) = self.message.take() {
            self.content.disconnect(id);
        }
        if let Ok(handler) = handler_name() {
            self.content.unregister_script_message_handler(handler);
        }
    }
}

/// `reload()`, `goBack()`, `goForward()`, `stopLoading()`,
/// `injectJavaScript()`, `postMessage()` and `load()`.
pub(super) fn command(web: &WebView, shared: &Rc<Shared>, command: &Command) {
    // Before the first page: a script would run in the blank page that one
    // replaces, and like a reload start the web process before the view has
    // a size ([`WebHost::load`]).
    if shared.unstarted.get() && !matches!(command, Command::Load(_)) {
        if matches!(command, Command::StopLoading) {
            shared.pending.borrow_mut().take();
        }
        return;
    }
    let script = match command {
        Command::InjectJavaScript(js) => Some(js.clone()),
        Command::PostMessage(data) => Some(post_message(data)),
        _ => None,
    };
    match (command, script) {
        (_, Some(js)) => {
            web.evaluate_javascript(&js, |result| {
                // Scripts whose value cannot be returned still ran.
                if let Err(err) = result {
                    log::debug!("web view: script: {err}");
                }
            })
        }
        (Command::Reload, _) => web.reload(),
        (Command::GoBack, _) => web.go_back(),
        (Command::GoForward, _) => web.go_forward(),
        (Command::StopLoading, _) => web.stop_loading(),
        (Command::Load(load), _) => {
            // Only this request carries the headers; WebKit makes its
            // subresources' and later navigations' requests itself.
            let Ok(request) = URIRequest::new(&load.src) else {
                return;
            };
            if let Some(headers) = request.http_headers() {
                for (name, value) in &load.headers {
                    headers.append(name, value);
                }
            }
            *shared.app_page.borrow_mut() = AppPage::opened(&load.src, &shared.url_schemes);
            *shared.pending.borrow_mut() = Some(Box::new(move |web| web.load_request(&request)));
            load_when_sized(web, shared);
        }
        _ => {}
    }
}

/// Navigations stay within the app's `webview` capability and the app's own
/// pages ([`AppPage`]); responses WebKit cannot show are not downloaded.
fn decide_policy(web: &WebView, shared: &Rc<Shared>) -> glib::SignalHandlerId {
    let shared = shared.clone();
    web.connect_decide_policy(move |decision, kind| match kind {
        PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction => {
            let url = decision
                .downcast_ref::<NavigationPolicyDecision>()
                .and_then(|d| d.request())
                .and_then(|r| r.uri())
                .unwrap_or_default();
            if shared
                .app_page
                .borrow()
                .allows(shared.access.as_deref(), &url)
                || allows(
                    shared.access.as_deref(),
                    shared.allow_origin.borrow().as_ref(),
                    shared.allow_navigation.borrow().as_ref(),
                    &url,
                )
            {
                // WebKit's own handling: it loads (a new window opens
                // nothing, as there is no `create` handler).
                return false;
            }
            decision.ignore();
            let shown = nsh_core::access::shown_url(&url);
            log::warn!(target: "js", "web view navigation to {shown} is not granted");
            let message = format!("navigation to {url} is not granted");
            shared.emit(EventKind::Error, || {
                EventPayload::Map(vec![
                    ("message", PayloadValue::Str(message)),
                    (
                        "code",
                        PayloadValue::Str(nsh_core::element::codes::ACCESS_DENIED.into()),
                    ),
                    ("url", PayloadValue::Str(url)),
                ])
            });
            true
        }
        PolicyDecisionType::Response => match decision.downcast_ref::<ResponsePolicyDecision>() {
            Some(response) if is_download(response) => {
                if shared.offers_downloads() {
                    // WebKit hands it to the session's downloads, which
                    // hold it for the core's decision.
                    decision.download();
                } else {
                    // Nothing listens: refused like a page WebKit cannot
                    // show, so nothing goes to the system's Downloads.
                    response.ignore();
                }
                true
            }
            Some(response) if !response.is_mime_type_supported() => {
                response.ignore();
                true
            }
            _ => false,
        },
        _ => false,
    })
}

/// Whether a response is a file to save: the main resource's, of a type
/// WebKit cannot show or sent as an attachment.
fn is_download(decision: &ResponsePolicyDecision) -> bool {
    if !decision.is_main_frame_main_resource() {
        return false;
    }
    if !decision.is_mime_type_supported() {
        return true;
    }
    decision
        .response()
        .and_then(|response| response.http_headers())
        .and_then(|headers| headers.content_disposition())
        .is_some_and(|(kind, _)| kind.eq_ignore_ascii_case("attachment"))
}

/// The page's `getUserMedia` gets what the app's `webview.media` grants, and
/// so do its frames: [`decide_policy`] holds those to the hosts the web view
/// may show, and WebKit does not say which one asks. WebKit's other permission
/// requests keep its own handling.
fn permission_request(web: &WebView, shared: &Rc<Shared>) -> glib::SignalHandlerId {
    use nsh_core::access::WebMedia;
    let allows = |media| {
        shared
            .access
            .as_deref()
            .is_some_and(|a| a.allows_web_media(media))
    };
    let (microphone, camera) = (allows(WebMedia::Microphone), allows(WebMedia::Camera));
    if (microphone || camera)
        && let Some(settings) = web.settings()
    {
        settings.set_enable_media_stream(true);
    }
    web.connect_permission_request(move |request| {
        let Some(media) = request.downcast_ref::<UserMediaPermissionRequest>() else {
            return false;
        };
        let granted = !media.is_for_display_device()
            && (!media.is_for_audio_device() || microphone)
            && (!media.is_for_video_device() || camera);
        if granted {
            super::webkit::answer_permission(request, true);
        } else {
            log::warn!(target: "js", "web view media capture is not granted: add it to capabilities.webview.media");
            super::webkit::answer_permission(request, false);
        }
        true
    })
}

/// Whether the app may show `url` in a web view (`access`: its
/// capabilities, `None` when unknown; `origin`: the web view's
/// `allowOrigin`; `hosts`: its `allowNavigation`, which only narrows).
fn allows(
    access: Option<&Access>,
    origin: Option<&nsh_core::access::WebOrigin>,
    hosts: Option<&nsh_core::access::WebHosts>,
    url: &str,
) -> bool {
    if hosts.is_some_and(|h| !h.allows(url)) {
        return false;
    }
    let Some(access) = access else { return true };
    match url {
        "" => true,
        // A frame's inline document (`srcdoc`): the page's own content.
        "about:srcdoc" => access.allows_webviews(),
        _ => access.allows_webview_with(url, origin),
    }
}

fn load_changed(web: &WebView, shared: &Rc<Shared>) -> glib::SignalHandlerId {
    let shared = shared.clone();
    web.connect_load_changed(move |web, event| match event {
        LoadEvent::Started => {
            shared.failed.set(false);
            if let Some(evaluations) = shared.evaluations.get() {
                evaluations.navigated();
            }
            shared.emit(EventKind::LoadStart, || navigation_state(web, true));
            shared.emit(EventKind::NavigationStateChange, || {
                navigation_state(web, true)
            });
        }
        // WebKit may take the page from the history as it was: it runs no
        // script then, and has not heard of a change made meanwhile. Any
        // other page has: it does not look at its styles again.
        LoadEvent::Committed => {
            if let Some(scrolls) = shared.scrolls.get() {
                let script = webview::scroll_script(scrolls);
                web.evaluate_javascript(
                    &format!("if ((document.nshNoScroll?.scrolls ?? true) !== {scrolls}) {script}"),
                    |_| {},
                );
            }
        }
        // A failed navigation finishes too: it was reported as an error.
        LoadEvent::Finished if !shared.failed.get() => {
            shared.emit(EventKind::Load, || navigation_state(web, false));
            shared.emit(EventKind::NavigationStateChange, || {
                navigation_state(web, false)
            });
        }
        _ => {}
    })
}

fn load_failed(web: &WebView, shared: &Rc<Shared>) -> glib::SignalHandlerId {
    let shared = shared.clone();
    web.connect_load_failed(move |err| {
        shared.failed.set(true);
        // Stopped, replaced by another navigation, or a response refused
        // above: not errors.
        let cancelled = super::webkit::is_cancelled_load(err);
        if !cancelled {
            let message = err.message().to_owned();
            shared.emit(EventKind::Error, || error(message));
        }
        // The app shows failures itself: no WebKit error page.
        true
    })
}

/// Answers a [`Command::WebViewRequest`] for `web`, whose handlers share
/// `shared`: the id comes back in the reply
/// ([`EventKind::WebViewReply`]) on the node the request arrived at.
pub(super) fn web_request(web: &WebView, shared: &Rc<Shared>, request: &WebViewRequest) {
    let id = request.id;
    match &request.operation {
        WebViewOperation::StartDownload {
            id: download,
            staging,
        } => {
            start_download(shared, download, id, staging);
        }
        WebViewOperation::CancelDownload { id: download } => {
            cancel_download(shared, download, id);
        }
        // A newer core's operation: answered, never left waiting.
        _ => {
            let _ = web;
            shared.reply(id, Err("unsupported web view operation".into()));
        }
    }
}

/// WebKit reported a download of this page: held without a destination
/// (nothing is written) and reported to the core, which chooses the
/// staging path or cancels it.
fn started_download(shared: &Rc<Shared>, download: &Download) {
    let n = shared.next_download.get();
    shared.next_download.set(n + 1);
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let state = Rc::new(DownloadState {
        download: download.clone(),
        handlers: RefCell::default(),
        id: download_id(at, n),
        offered: Cell::new(false),
        starting: Cell::new(None),
        cancelling: Cell::new(None),
        started: Cell::new(false),
        ended: Cell::new(false),
    });
    shared
        .downloads
        .borrow_mut()
        .insert(state.id.clone(), state.clone());
    let mut handlers = Vec::new();
    {
        let shared = shared.clone();
        let state = state.clone();
        handlers.push(download.connect_decide_destination(move |download| {
            // `true` in every case: WebKit never chooses a destination of
            // its own (`~/Downloads`); the core picks one or cancels.
            if !state.offered.replace(true) {
                // A view being torn down offers nothing: the core has no
                // session for it, and nothing may be written.
                if shared.live.get() && shared.offers_downloads() {
                    let offer = offer_of(&state, download);
                    shared.report(EventKind::DownloadOffer, webview::download_offer(&offer));
                } else {
                    // Nothing holds it: nothing may be written.
                    state.ended.set(true);
                    state.disconnect();
                    shared.downloads.borrow_mut().remove(&state.id);
                    download.cancel();
                }
            }
            true
        }));
    }
    {
        let shared = shared.clone();
        let state = state.clone();
        handlers.push(download.connect_created_destination(move || {
            // The core's staging file exists now and WebKit writes it: its
            // `StartDownload` is answered, never a later completion.
            state.started.set(true);
            if let Some(request) = state.starting.take() {
                shared.reply(request, Ok(JsonValue::Null));
            }
        }));
    }
    {
        let shared = shared.clone();
        let state = state.clone();
        handlers.push(download.connect_failed(move |err| {
            let cancelled = super::webkit::is_cancelled_download(err);
            state.ended.set(true);
            state.disconnect();
            shared.downloads.borrow_mut().remove(&state.id);
            let starting = state.starting.take();
            let cancelling = state.cancelling.take();
            if let Some(request) = starting {
                // The transfer stopped before it could write: the start
                // fails with WebKit's error.
                shared.reply(
                    request,
                    Err(if cancelled {
                        "the download was cancelled".into()
                    } else {
                        err.message().to_owned()
                    }),
                );
                if let Some(request) = cancelling {
                    // A cancel was already waiting: writing stopped, so the
                    // core may clean its staging directory. The start's
                    // failure is settled above; no `DownloadEnd` follows.
                    shared.reply(request, Ok(JsonValue::Null));
                    return;
                }
                // The core settles the start's failure and then asks for the
                // stop the ended transfer already made: this end is that
                // acknowledgement, so its staging directory is cleaned.
                let end = DownloadEnd {
                    id: state.id.clone(),
                    outcome: DownloadOutcome::Failed {
                        code: teardown_code(&shared),
                        message: err.message().to_owned(),
                    },
                };
                shared.report(EventKind::DownloadEnd, webview::download_end(&end));
                return;
            }
            if let Some(request) = cancelling {
                // Native writing stopped: the core may now clean its staging
                // directory. A cancellation is settled by the core, so no
                // `DownloadEnd` follows.
                shared.reply(request, Ok(JsonValue::Null));
                return;
            }
            // No request is waiting: this is the transfer's own end. The
            // core settles what it had for the id, or drops an unknown one.
            let end = DownloadEnd {
                id: state.id.clone(),
                outcome: DownloadOutcome::Failed {
                    code: teardown_code(&shared),
                    message: err.message().to_owned(),
                },
            };
            shared.report(EventKind::DownloadEnd, webview::download_end(&end));
        }));
    }
    {
        let shared = shared.clone();
        let state = state.clone();
        handlers.push(download.connect_finished(move |download| {
            state.ended.set(true);
            state.disconnect();
            shared.downloads.borrow_mut().remove(&state.id);
            // A transfer the core asked to write finished, whether or not
            // `created-destination` was seen.
            let started = state.started.get() || state.starting.get().is_some();
            let starting = state.starting.take();
            let cancelling = state.cancelling.take();
            if let Some(request) = starting {
                shared.reply(request, Ok(JsonValue::Null));
            }
            if let Some(request) = cancelling {
                // A cancel arrived before the last bytes were taken: writing
                // has stopped, and the core settles `cancelled`.
                shared.reply(request, Ok(JsonValue::Null));
                return;
            }
            if !started {
                return;
            }
            // The staging file WebKit wrote: the core publishes it. Even
            // after the view went away the file is complete, and the core
            // still owns the staging directory it made.
            let bytes = download
                .destination()
                .and_then(|path| std::fs::metadata(path.as_str()).ok())
                .map_or(0, |meta| meta.len());
            let end = DownloadEnd {
                id: state.id.clone(),
                outcome: DownloadOutcome::Finished { bytes },
            };
            shared.report(EventKind::DownloadEnd, webview::download_end(&end));
        }));
    }
    *state.handlers.borrow_mut() = handlers;
}

/// Writes the download `id` at the core's staging path: WebKit creates
/// the leaf itself (it must not exist), inside the core's private
/// directory. The answer waits only for that file, never for the transfer.
fn start_download(shared: &Rc<Shared>, id: &str, request: u64, staging: &Path) {
    let Some(state) = shared.downloads.borrow().get(id).cloned() else {
        shared.reply(request, Err(format!("unknown download {id}")));
        return;
    };
    if state.ended.get() {
        shared.reply(request, Err(format!("download {id} already finished")));
        return;
    }
    if state.started.get() || state.starting.get().is_some() {
        shared.reply(request, Err(format!("download {id} already started")));
        return;
    }
    if state.cancelling.get().is_some() {
        shared.reply(request, Err(format!("download {id} is being cancelled")));
        return;
    }
    let destination = match staging_destination(staging) {
        Ok(destination) => destination,
        Err(error) => {
            // Nothing was set: the transfer stays held for the core's
            // cancellation (a lossy path would write another file).
            shared.reply(request, Err(error));
            return;
        }
    };
    state.starting.set(Some(request));
    // The core's leaf does not exist: WebKit creates it, inside the core's
    // private directory. Only the answer waits, never the transfer.
    state.download.set_allow_overwrite(false);
    state.download.set_destination(destination);
}

/// The path WebKitGTK may be given for a download's `staging` file.
///
/// WebKitGTK 6 takes an absolute path in the GLib file name encoding
/// (UTF-8): not a file URL, and not bytes. A path it cannot represent must
/// be refused here, or a lossy conversion would make WebKit write another
/// file than the core named. (The core's leaf is ASCII, but the destination
/// folder it stages in need not be UTF-8.)
fn staging_destination(staging: &Path) -> Result<&str, String> {
    if !staging.is_absolute() {
        return Err(format!(
            "the staging path {} is not absolute",
            staging.display()
        ));
    }
    staging
        .to_str()
        .filter(|path| !path.contains('\0'))
        .ok_or_else(|| {
            format!(
                "the staging path {} is not a UTF-8 path WebKitGTK can write",
                staging.display()
            )
        })
}

/// Stops download `id`: answered only once WebKit reports its writer
/// stopped, so the core may then clean the staging directory safely.
fn cancel_download(shared: &Rc<Shared>, id: &str, request: u64) {
    let Some(state) = shared.downloads.borrow().get(id).cloned() else {
        shared.reply(request, Err(format!("unknown download {id}")));
        return;
    };
    if state.ended.get() {
        shared.reply(request, Err(format!("download {id} already finished")));
        return;
    }
    if state.cancelling.get().is_some() {
        shared.reply(
            request,
            Err(format!("download {id} is already being cancelled")),
        );
        return;
    }
    // The answer waits for WebKit's `failed`/`finished`: only then has the
    // writer stopped, and only then may the core clean the staging path.
    state.cancelling.set(Some(request));
    state.download.cancel();
}

/// What the core hears about a download WebKit holds: the final URL, the
/// server's file name (made safe), the type and declared size, and the
/// method WebKit actually used. WebKit owns the bytes, so its source is
/// `Transfer`.
fn offer_of(state: &DownloadState, download: &Download) -> DownloadOffer {
    let response = download.response();
    let request = download.request();
    let url = response
        .as_ref()
        .and_then(|response| response.uri())
        .or_else(|| request.as_ref().and_then(|request| request.uri()))
        .unwrap_or_default();
    let suggested = response
        .as_ref()
        .and_then(|response| response.suggested_filename());
    DownloadOffer {
        id: state.id.clone(),
        filename: download_name(suggested.as_deref().unwrap_or_default(), &url),
        mime_type: response.as_ref().and_then(|response| response.mime_type()),
        bytes: response.as_ref().and_then(declared_bytes),
        method: request.as_ref().and_then(|request| request.http_method()),
        url,
        source: WebDownloadSource::Transfer,
    }
}

/// The size the response declares, when it describes the bytes the file
/// receives: a `Content-Encoding` other than `identity` makes
/// `Content-Length` the encoded body's size, not the file's.
fn declared_bytes(response: &URIResponse) -> Option<u64> {
    if response
        .http_headers()
        .and_then(|headers| headers.one("content-encoding"))
        .is_some_and(|encoding| !encoding.trim().eq_ignore_ascii_case("identity"))
    {
        return None;
    }
    let length = response.content_length();
    (length > 0).then_some(length)
}

/// A safe file name for a download: the server's suggested one, else the
/// URL's last segment.
fn download_name(suggested: &str, url: &str) -> String {
    if !suggested.trim().is_empty() {
        return file_name(suggested);
    }
    let path = url.split(['?', '#']).next().unwrap_or_default();
    file_name(path.rsplit('/').next().unwrap_or_default())
}

/// A safe id for a download: hex digits only, so it names a directory
/// without escaping it. Fixed widths, so no two differ only in where the
/// clock's digits end.
fn download_id(at: u128, n: u64) -> String {
    format!("{at:032x}{n:016x}")
}

/// The code a failed end carries once the view went away first (`None`
/// when the transfer failed on its own): the core still hears that
/// writing stopped, and only then may it remove the staging directory.
fn teardown_code(shared: &Shared) -> Option<String> {
    (!shared.live.get()).then(|| "ERR_NSH_DOWNLOAD_TEARDOWN".to_owned())
}

/// A file name for a server's suggested one: its last component, without
/// separators or a leading dot, at most 200 bytes; `download` when nothing
/// is left.
fn file_name(suggested: &str) -> String {
    let last = suggested.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut name: String = last
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, ':' | '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{206f}')
        })
        .collect::<String>()
        .trim()
        .trim_start_matches('.')
        .to_owned();
    if name.len() > 200 {
        // Preserve a normal extension while shortening the stem on UTF-8
        // boundaries.
        let extension = name
            .rsplit_once('.')
            .map(|(_, ext)| format!(".{ext}"))
            .filter(|ext| ext.len() + name.chars().next().map_or(0, char::len_utf8) <= 200);
        if let Some(extension) = &extension {
            name.truncate(name.len() - extension.len());
        }
        let limit = 200 - extension.as_ref().map_or(0, String::len);
        while name.len() > limit {
            name.pop();
        }
        if let Some(extension) = extension {
            name.push_str(&extension);
        }
    }
    if name.is_empty() {
        "download".to_owned()
    } else {
        name
    }
}

/// `{ url, title, loading, canGoBack, canGoForward }` of a page.
fn navigation_state(web: &WebView, loading: bool) -> EventPayload {
    EventPayload::Map(vec![
        ("url", PayloadValue::Str(web.uri().unwrap_or_default())),
        ("title", PayloadValue::Str(web.title().unwrap_or_default())),
        ("loading", PayloadValue::Bool(loading)),
        ("canGoBack", PayloadValue::Bool(web.can_go_back())),
        ("canGoForward", PayloadValue::Bool(web.can_go_forward())),
    ])
}

/// Which way a history key or button goes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum History {
    Back,
    Forward,
}

/// The history key `key` with `modifiers` is, if it is one.
fn history_key(key: gdk::Key, modifiers: gdk::ModifierType) -> Option<History> {
    let mods = modifiers
        & (gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::SUPER_MASK);
    let alt = mods == gdk::ModifierType::ALT_MASK;
    match key {
        gdk::Key::Back if mods.is_empty() => Some(History::Back),
        gdk::Key::Forward if mods.is_empty() => Some(History::Forward),
        gdk::Key::Left | gdk::Key::KP_Left if alt => Some(History::Back),
        gdk::Key::Right | gdk::Key::KP_Right if alt => Some(History::Forward),
        _ => None,
    }
}

/// Goes `way` in the page's history, or back in the page's window when the
/// page has none: whether something took it.
fn go(web: &WebView, surface: &std::rc::Weak<Surface>, way: History) -> bool {
    match way {
        History::Back if web.can_go_back() => web.go_back(),
        History::Forward if web.can_go_forward() => web.go_forward(),
        History::Back => {
            let view = web
                .ancestor(NshView::static_type())
                .and_downcast::<NshView>();
            return surface.upgrade().zip(view).is_some_and(|(surface, view)| {
                let window = crate::window::root_of(&surface, &view).id();
                crate::navigation::go_back_in(&surface, window)
            });
        }
        History::Forward => return false,
    }
    true
}

/// Navigates `widget` (`WebKitWebView`) back or forward in its own history when
/// it can move that way.
#[cfg(feature = "dev")]
pub(crate) fn navigate_history(widget: &gtk::Widget, forward: bool) -> bool {
    let Some(web) = widget.downcast_ref::<WebView>() else {
        return false;
    };
    if forward {
        if web.can_go_forward() {
            web.go_forward();
            return true;
        }
    } else if web.can_go_back() {
        web.go_back();
        return true;
    }
    false
}

/// History keys and mouse buttons over the page, before WebKit sees them
/// (it keeps arrow keys, used or not).
fn history_keys(web: &WebView, surface: &Rc<Surface>) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(surface);
    keys.connect_key_pressed(move |keys, key, _, modifiers| {
        let taken = keys
            .widget()
            .and_downcast::<WebView>()
            .zip(history_key(key, modifiers))
            .is_some_and(|(web, way)| go(&web, &weak, way));
        if taken {
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    web.add_controller(keys);
    let buttons = gtk::GestureClick::new();
    // Any button: only the back (8) and forward (9) ones are taken.
    buttons.set_button(0);
    buttons.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(surface);
    buttons.connect_pressed(move |gesture, _, _, _| {
        let way = match gesture.current_button() {
            8 => History::Back,
            9 => History::Forward,
            _ => return,
        };
        if let Some(web) = gesture.widget().and_downcast::<WebView>()
            && go(&web, &weak, way)
        {
            gesture.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    web.add_controller(buttons);
}

/// A press in the page goes to WebKit, never through NSH's picking:
/// report it, so the overlays watching presses that the web view is
/// outside of (an open menu) hear `onPressOutside`, as for a press on any
/// other view. Watches only (capture phase, nothing claimed).
fn presses(web: &WebView, surface: &Rc<Surface>, id: nsh_core::NodeId) {
    let presses = gtk::GestureClick::new();
    presses.set_button(0);
    presses.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(surface);
    presses.connect_pressed(move |gesture, _, x, y| {
        let Some(surface) = weak.upgrade() else {
            return;
        };
        let page = gesture
            .widget()
            .and_then(|web| {
                web.compute_point(
                    &surface.root,
                    &gtk::graphene::Point::new(x as f32, y as f32),
                )
            })
            .map_or((0.0, 0.0), |p| (p.x(), p.y()));
        let page = nsh_core::prelude::point(nsh_core::Points(page.0), nsh_core::Points(page.1));
        surface.control(|c| c.press_on_native(id, page));
    });
    web.add_controller(presses);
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

/// The script `postMessage(data)` runs in the page.
fn post_message(data: &str) -> String {
    format!(
        "window.dispatchEvent(new MessageEvent('message', {{ data: {} }}));",
        js_string(data)
    )
}

/// Where web views of app `app_id` keep their data and cache.
fn folders(app_id: &str) -> (PathBuf, PathBuf) {
    let app = if app_id.is_empty() { "nsh" } else { app_id };
    // An id is a reverse domain name: keep it a single folder name.
    let app: String = app
        .chars()
        .map(|c| if c == '/' || c == '\0' { '_' } else { c })
        .collect();
    let app = if app == "." || app == ".." {
        "nsh".to_owned()
    } else {
        app
    };
    (
        glib::user_data_dir().join(&app).join("webkit"),
        glib::user_cache_dir().join(&app).join("webkit"),
    )
}

thread_local! {
    /// Network sessions by app id: one network process (and one set of
    /// cookies and storage) serves every web view of an app. Weak: each
    /// web view holds its session, which ends with the app's last one.
    static SESSIONS: RefCell<HashMap<String, glib::WeakRef<NetworkSession>>> = RefCell::default();
}

/// The network session of app `app_id`.
fn session(app_id: &str) -> Result<NetworkSession, String> {
    shared_session(app_id, || {
        let (data, cache) = folders(app_id);
        if let Err(err) = std::fs::create_dir_all(&data) {
            log::warn!("web view: cannot create {}: {err}", data.display());
        }
        let session = NetworkSession::new(data.to_str(), cache.to_str())?;
        // Cookies outlive the app, as other website data does.
        session.persist_cookies(&data.join("cookies.sqlite").to_string_lossy());
        Ok(session)
    })
}

/// The session app `app_id`'s web views use, else the one `new` makes.
fn shared_session(
    app_id: &str,
    new: impl FnOnce() -> Result<NetworkSession, String>,
) -> Result<NetworkSession, String> {
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        if let Some(session) = sessions.get(app_id).and_then(|weak| weak.upgrade()) {
            return Ok(session);
        }
        let session = new()?;
        sessions.insert(app_id.to_owned(), session.downgrade());
        Ok(session)
    })
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use nsh_core::{MountItem, NativeProps, ROOT_ID, ViewKind};
    use nsh_engine::Capabilities;

    use super::*;
    use crate::native::Host;

    #[test]
    fn escapes_js_strings() {
        assert_eq!(js_string("a\"b\\c\nd\u{1}"), r#""a\"b\\c\nd\u0001""#);
        assert_eq!(
            post_message("hi #1"),
            r#"window.dispatchEvent(new MessageEvent('message', { data: "hi #1" }));"#
        );
    }

    #[test]
    fn names_folders() {
        let (data, cache) = folders("com.example.app");
        assert!(data.ends_with("com.example.app/webkit"), "{data:?}");
        assert!(cache.ends_with("com.example.app/webkit"), "{cache:?}");
        assert!(folders("a/b").0.ends_with("a_b/webkit"));
        assert!(folders("..").0.ends_with("nsh/webkit"));
        assert!(folders("").0.ends_with("nsh/webkit"));
    }

    #[test]
    fn web_views_share_a_session_that_ends_with_the_last() {
        crate::gtk_test::run(|| {
            let ephemeral = || NetworkSession::new_ephemeral();
            let first = match shared_session("sessions.test", ephemeral) {
                Ok(first) => first,
                Err(err) => {
                    eprintln!("{err}: skipped");
                    return;
                }
            };
            let content = UserContentManager::new().unwrap();
            let web = WebView::new(&first, &content).unwrap();
            let ended = first.downgrade();
            drop(first);
            // A second web view of the app gets the first one's session.
            let second = shared_session("sessions.test", ephemeral).unwrap();
            assert_eq!(web.network_session().as_ref(), Some(&second));
            drop(second);
            drop(web);
            // Nothing holds it once its last web view is gone, so WebKit
            // ends its network process.
            assert!(ended.upgrade().is_none());
        });
    }

    /// #8282: a sandboxed frame reaches WebKit's message handler as the page
    /// does, and what it posts is not taken for the page's. The page cannot
    /// read what tells them apart.
    #[test]
    fn hears_the_page_and_not_its_frames() {
        crate::gtk_test::run(|| {
            let content = match UserContentManager::new() {
                Ok(content) => content,
                Err(err) => {
                    eprintln!("{err}: skipped");
                    return;
                }
            };
            let handler = handler_name().unwrap();
            assert_eq!(handler.len(), 35);
            assert!(content.register_script_message_handler(handler));
            content.add_script(&bridge(handler), UserScriptInjectionTime::Start);
            let heard = Rc::new(RefCell::new(Vec::new()));
            content.connect_script_message_received(handler, {
                let heard = heard.clone();
                move |message| heard.borrow_mut().push(message)
            });
            let session = NetworkSession::new_ephemeral().unwrap();
            let web = WebView::new(&session, &content).unwrap();
            // The page posts once its frame has tried to. It opens its document
            // again first, which runs the script again, and tells what both
            // saw: neither may see the handler's name.
            web.load_html(
                "<!doctype html><script>const seen = [String(nsh.postMessage)];\
                 const messageHandlers = new Proxy({}, { get: (_, name) => {\
                 seen.push(name); return { postMessage() {} } } });\
                 Object.defineProperty(webkit.__proto__, 'messageHandlers', { get: () => messageHandlers });\
                 window.String = Reflect.apply = (...a) => seen.push(JSON.stringify(a));\
                 Function.prototype.bind = function () { seen.push('bound'); return this };\
                 addEventListener('message', (e) => {\
                 document.open(); document.write('<html></html>'); document.close();\
                 nsh.postMessage(e.data + ' ' + seen.join()) })</script>\
                 <iframe sandbox='allow-scripts' srcdoc=\"<script>\
                 const all = window.webkit.messageHandlers, names = Reflect.ownKeys(all);\
                 for (const name in all) names.push(name);\
                 for (const name of ['nsh', ...names]) { try { all[name].postMessage('forged') } catch {} }\
                 parent.postMessage('bridge ' + typeof window.nsh + ' [' + names.map(String) + ']', '*')\
                 </script>\"></iframe>",
                None,
            );
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            let context = glib::MainContext::default();
            while heard.borrow().is_empty() {
                assert!(std::time::Instant::now() < end, "the page never posted");
                context.iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let heard = heard.borrow();
            assert_eq!(heard.len(), 1, "{heard:?}");
            assert!(heard[0].starts_with("bridge undefined [] "), "{heard:?}");
            assert!(!heard[0].contains(handler), "{heard:?}");
        });
    }

    /// What `script` gives in the page, as text. It may fail while another
    /// page takes the place of the one there.
    fn ask(web: &WebView, script: &str) -> Option<String> {
        let told = Rc::new(RefCell::new(None));
        let answer = told.clone();
        web.evaluate_javascript(script, move |result| {
            let result = result.inspect_err(|err| eprintln!("{err}"));
            *answer.borrow_mut() = Some(result.ok().flatten());
        });
        assert!(crate::gtk_test::wait_until(|| told.borrow().is_some()));
        told.take().flatten()
    }

    /// `scrollable: false` keeps only the user from scrolling a page: its
    /// scripts read the sizes and scroll what they do without it.
    #[test]
    fn a_page_the_user_cannot_scroll_keeps_its_size() {
        const READ: &str = "(() => {\
             const { documentElement: root, body } = document;\
             const told = [];\
             for (const scroller of [window, body]) {\
             scroller.scrollTo(30, 40);\
             told.push(scrollX, scrollY, body.scrollLeft, body.scrollTop);\
             scroller.scrollTo(0, 0); }\
             return [inline, root.scrollWidth, root.scrollHeight, body.scrollWidth, ...told].join(' '); })()";
        const STYLES: &str = "[document.documentElement, document.body].filter(Boolean)\
             .map((element) => getComputedStyle(element).overflow).join(', ')";
        // In any order: what the page sets while it is held goes to the end.
        const OWN: &str = "[document.documentElement, document.body]\
             .map((element) => element.style.cssText.split(/; */).sort().join('; ')).join(', ')";
        crate::gtk_test::run(|| {
            if let Err(err) = UserContentManager::new() {
                eprintln!("{err}: skipped");
                return;
            }
            let session = NetworkSession::new_ephemeral().unwrap();
            let show = |scrolls: bool, page: &str| {
                let content = UserContentManager::new().unwrap();
                if !scrolls {
                    let script = webview::scroll_script(false);
                    content.add_script(&script, UserScriptInjectionTime::Start);
                }
                let web = WebView::new(&session, &content).unwrap();
                if page.starts_with("data:") {
                    web.load_uri(page);
                } else {
                    web.load_html(page, None);
                }
                web
            };
            let open = |scrolls: bool, page: &str| {
                let web = show(scrolls, page);
                let loaded = Rc::new(Cell::new(false));
                web.connect_load_changed({
                    let loaded = loaded.clone();
                    move |_, event| loaded.set(event == LoadEvent::Finished)
                });
                assert!(crate::gtk_test::wait_until(|| loaded.get()));
                web
            };
            // While it loads too, as one that waits for a script at its end.
            let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = server.local_addr().unwrap();
            let page =
                format!("<!doctype html><p>Text</p><script src='http://{address}'></script>");
            let web = show(false, &page);
            let state = "document.querySelector('p') && document.readyState";
            assert!(crate::gtk_test::wait_until(
                || ask(&web, state).as_deref() == Some("loading")
            ));
            assert_eq!(ask(&web, STYLES).as_deref(), Some("hidden, visible"));

            // A document without a body, and one that sets what the script does.
            for (page, held) in [
                (
                    "data:image/svg+xml,\
                     <svg xmlns='http://www.w3.org/2000/svg' width='3000' height='4000'/>",
                    "hidden",
                ),
                (
                    "<!doctype html><html style='overflow-block: hidden'><p>Text</p>",
                    "hidden, visible",
                ),
            ] {
                let (free, fixed) = (open(true, page), open(false, page));
                assert_eq!(ask(&fixed, STYLES).as_deref(), Some(held), "{page}");
                for web in [&free, &fixed] {
                    let set = "document.documentElement.style.overflowInline = 'scroll'";
                    web.evaluate_javascript(set, |_| {});
                }
                fixed.evaluate_javascript(&webview::scroll_script(true), |_| {});
                assert_eq!(ask(&fixed, STYLES), ask(&free, STYLES), "{page}");
            }

            for (style, held) in [
                ("", "hidden, visible"),
                ("body { overflow: auto }", "hidden, visible"),
                ("html body { overflow: auto !important }", "hidden, visible"),
                ("html { overflow-y: scroll }", "hidden, visible"),
                ("html, body { overflow: auto }", "hidden, hidden"),
                ("html, body { overflow-x: hidden }", "hidden, hidden"),
                ("body { overflow: auto; contain: layout }", "hidden, hidden"),
                // An `!important` that comes before those in the script's sheet.
                (
                    "@layer { html { overflow: auto !important } }",
                    "hidden, visible",
                ),
                (
                    "</style><html style='overflow: auto !important'>",
                    "hidden, visible",
                ),
                (
                    "</style><html style='--shown: auto; overflow: var(--shown)'>",
                    "hidden, visible",
                ),
                (
                    "html { overflow: hidden }</style><body style='overflow: auto'>",
                    "hidden, hidden",
                ),
            ] {
                let page = format!(
                    "<!doctype html><style>html, body {{ height: 100%; margin: 0 }} {style}</style>\
                     <div style='width: 3000px; height: 4000px'></div>\
                     <script>var inline = document.documentElement.scrollWidth</script>"
                );
                let (free, fixed) = (open(true, &page), open(false, &page));
                assert_eq!(ask(&fixed, STYLES).as_deref(), Some(held), "{style}");
                assert_eq!(ask(&fixed, READ), ask(&free, READ), "{style}");
                // The page can take the sheet away and set styles of its own.
                // Turned back on, it has those again.
                for set in [
                    "",
                    "document.documentElement.style.overflowX = 'clip'",
                    // A dialog that puts back what it found.
                    "for (const { style } of [document.documentElement, document.body]) {\
                     const own = style.overflow; style.overflow = 'hidden'; style.overflow = own; }",
                    "document.documentElement.style.overflow = 'auto'",
                    "document.documentElement.style.setProperty('overflow-y', 'auto', 'important')",
                ] {
                    fixed.evaluate_javascript(&webview::scroll_script(false), |_| {});
                    let held = ask(&fixed, STYLES);
                    for web in [&free, &fixed] {
                        let script = format!("document.adoptedStyleSheets = []; {set}");
                        web.evaluate_javascript(&script, |_| {});
                    }
                    if !set.contains("important") {
                        assert_eq!(ask(&fixed, STYLES), held, "{style}: {set}");
                    }
                    // The script looks at the page more than once.
                    for scrolls in [false, true] {
                        fixed.evaluate_javascript(&webview::scroll_script(scrolls), |_| {});
                    }
                    assert_eq!(ask(&fixed, STYLES), ask(&free, STYLES), "{style}: {set}");
                    assert_eq!(ask(&fixed, OWN), ask(&free, OWN), "{style}: {set}");
                }
            }
        });
    }

    /// WebKit keeps a page the user leaves as it is, with its scripts, for
    /// when they come back.
    #[test]
    fn a_page_from_the_history_follows_scrollable() {
        crate::gtk_test::run(|| {
            if let Err(err) = UserContentManager::new() {
                eprintln!("{err}: skipped");
                return;
            }
            let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = server.local_addr().unwrap();
            std::thread::spawn(move || {
                for client in server.incoming().flatten() {
                    let _ = (&client).read(&mut [0; 4096]);
                    let page = "<!doctype html><p>Text</p>";
                    let _ = write!(
                        &client,
                        "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\n\
                         content-length: {}\r\nconnection: close\r\n\r\n{page}",
                        page.len()
                    );
                }
            });
            let surface = crate::gtk_test::surface();
            let set = |scrollable| {
                let source = WebSource::Uri(format!("http://{address}/first").into());
                let props = NativeProps::WebView(Box::new(WebProps {
                    source,
                    scrollable,
                    ..Default::default()
                }));
                crate::gtk_test::apply(&surface, &[MountItem::NativeProps { id: 2, props }]);
            };
            let made = [
                MountItem::Create {
                    id: 2,
                    kind: ViewKind::WebView,
                },
                MountItem::Insert {
                    parent: ROOT_ID,
                    child: 2,
                    before: None,
                },
                MountItem::Frame {
                    id: 2,
                    frame: crate::gtk_test::frame(0.0, 0.0, 100.0, 100.0),
                },
            ];
            crate::gtk_test::apply(&surface, &made);
            set(false);
            let window = crate::gtk_test::show(&surface);
            let web = match surface.native.hosts.borrow().get(&2) {
                Some(Host::Web(Some(host))) => host.web.clone(),
                _ => panic!("no web view"),
            };
            // Which page, whether it was left and came back, and its style.
            let state = "[location.pathname, window.left, document.readyState,\
                 getComputedStyle(document.documentElement).overflow].join(' ')";
            let shows = |what: &str| {
                let mut last = None;
                let shown = crate::gtk_test::wait_until(|| {
                    last = ask(&web, state);
                    last.as_deref() == Some(what)
                });
                assert!(shown, "{last:?} is not {what:?}");
                web.evaluate_javascript("window.left = 'left'", |_| {});
            };
            shows("/first  complete hidden");
            web.load_uri(&format!("http://{address}/second"));
            shows("/second  complete hidden");
            set(true);
            shows("/second left complete visible");
            web.go_back();
            shows("/first left complete visible");
            set(false);
            web.go_forward();
            shows("/second left complete hidden");
            window.destroy();
        });
    }

    #[test]
    fn decides_navigations() {
        let caps =
            |json: &str| Capabilities::from_json(&serde_json::from_str(json).unwrap()).unwrap();
        let access = Access {
            declared: caps(r#"{ "webview": { "hosts": ["example.com"] } }"#),
            granted: None,
        };
        assert!(allows(None, None, None, "https://anything.test/"));
        assert!(allows(Some(&access), None, None, "https://example.com/a"));
        assert!(!allows(Some(&access), None, None, "https://other.test/"));
        assert!(allows(Some(&access), None, None, "about:blank"));
        assert!(allows(Some(&access), None, None, "about:srcdoc"));
        assert!(allows(Some(&access), None, None, ""));
        // `allowNavigation` only narrows, even with no capabilities known.
        let hosts = nsh_core::access::WebHosts::parse(&["127.0.0.1"]).unwrap();
        assert!(allows(None, None, Some(&hosts), "http://127.0.0.1:8001/"));
        assert!(!allows(
            None,
            None,
            Some(&hosts),
            "http://127.0.0.1.evil.test/"
        ));
        assert!(!allows(
            Some(&access),
            None,
            Some(&hosts),
            "https://example.com/a"
        ));
        assert!(allows(Some(&access), None, Some(&hosts), "about:blank"));
        let none = Access {
            declared: caps("{}"),
            granted: None,
        };
        assert!(!allows(Some(&none), None, None, "about:blank"));
        assert!(!allows(Some(&none), None, None, "about:srcdoc"));
    }

    #[test]
    fn reads_history_keys() {
        use gdk::ModifierType as M;
        assert_eq!(
            history_key(gdk::Key::Left, M::ALT_MASK),
            Some(History::Back)
        );
        assert_eq!(
            history_key(gdk::Key::KP_Right, M::ALT_MASK),
            Some(History::Forward)
        );
        assert_eq!(history_key(gdk::Key::Back, M::empty()), Some(History::Back));
        assert_eq!(history_key(gdk::Key::Left, M::empty()), None);
        assert_eq!(
            history_key(gdk::Key::Left, M::ALT_MASK | M::SHIFT_MASK),
            None
        );
        // Lock keys and mouse buttons held do not count.
        assert_eq!(
            history_key(gdk::Key::Left, M::ALT_MASK | M::LOCK_MASK),
            Some(History::Back)
        );
    }
    #[test]
    fn names_download_file_names_safely() {
        assert_eq!(file_name("report.pdf"), "report.pdf");
        assert_eq!(file_name("../../etc/passwd"), "passwd");
        assert_eq!(file_name(r"..\..\boot.ini"), "boot.ini");
        assert_eq!(file_name(".profile"), "profile");
        assert_eq!(file_name("a\u{0}b\u{7}.txt"), "ab.txt");
        assert_eq!(file_name("   "), "download");
        assert_eq!(file_name(""), "download");
        assert_eq!(file_name("/"), "download");
        assert_eq!(file_name("报告.pdf"), "报告.pdf");
        let long = format!("{}.gz", "é".repeat(400));
        let name = file_name(&long);
        assert!(name.len() <= 200, "{} bytes", name.len());
        assert!(name.ends_with(".gz"), "{name}");
        assert_eq!(file_name("invoice\u{202e}fdp.exe"), "invoicefdp.exe");
    }

    #[test]
    fn names_download_directories_without_traversal() {
        let id = download_id(0x1234_5678_9abc_def0, 42);
        assert!(!id.is_empty());
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(id, download_id(0x1234_5678_9abc_def0, 43));
        assert_ne!(id, download_id(0x1234_5678_9abc_def1, 42));
        assert_eq!(Path::new(&id).components().count(), 1);
    }

    #[test]
    fn refuses_staging_paths_webkit_cannot_name() {
        assert_eq!(
            staging_destination(Path::new("/tmp/.nsh-download-1/x.bin")),
            Ok("/tmp/.nsh-download-1/x.bin")
        );
        assert!(staging_destination(Path::new("downloads/x.bin")).is_err());
        // A NUL would end the C string: never a path WebKit could write.
        assert!(staging_destination(Path::new("/tmp/a\0b")).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let not_utf8 = std::ffi::OsStr::from_bytes(b"/tmp/\xff/x.bin");
            assert!(staging_destination(Path::new(not_utf8)).is_err());
        }
    }

    #[test]
    fn names_downloads_from_the_url_when_the_server_suggests_nothing() {
        assert_eq!(
            download_name("", "https://example.test/files/report.pdf?token=1#page"),
            "report.pdf"
        );
        assert_eq!(download_name("", "https://example.test/"), "download");
        assert_eq!(
            download_name("../../etc/passwd", "https://example.test/"),
            "passwd"
        );
        assert_eq!(download_name("", "https://example.test/a/b/"), "download");
    }
}
