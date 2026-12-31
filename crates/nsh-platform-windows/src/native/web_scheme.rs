//! The URL schemes a web view serves from the app
//! ([`nsh_core::web_resource`]) on WebView2.
//!
//! WebView2 registers custom schemes on the environment as it is made
//! (`ICoreWebView2EnvironmentOptions4::SetCustomSchemeRegistrations`), and
//! the registrations hold for its browser process: every environment that
//! shares that process (the same profile folder) must be made with the same
//! ones, or it fails. The app's web views share one profile folder, so the
//! folder's registrations are the schemes its web views asked for before its
//! first environment in the process was made: a web view adds its schemes
//! with its first props ([`want`]), and making the environment fixes them
//! ([`fix`]). The views of one mount get their props before any of them
//! starts the environment (they start on the next frame), so a page's web
//! views register together. A scheme first asked for once the environment is
//! made is not registered, and a warning says so: its web view's filter
//! still gets the requests of images (tested on Windows 11, from `https`
//! pages too, its URLs as written), but `fetch` and XHR never reach it, and
//! its pages stay refused ([`registered`]).
//!
//! Each scheme is registered with an authority, as secure and with every
//! origin allowed (`HasAuthorityComponent`, `TreatAsSecure`,
//! `AllowedOrigins` `*`). Without an authority WebView2 gives the scheme's
//! URLs an opaque origin and `TreatAsSecure` does nothing: pages can load
//! them as images but never `fetch` them, and `https`
//! pages cannot read them at all (mixed content). With one, its URLs are
//! read like `https` ones, from pages of any origin but an opaque one
//! (HTML without a base URL), whose requests WebView2 never lets through.
//! The price is the URL's form: Chromium parses the scheme like `http`, so
//! `scheme:name/rest` reaches the handler as `scheme://name/rest`, its first
//! segment a host in lower case, while `scheme://host/path` reaches it as
//! written. The portable form is the latter (`nsh_core::web_resource`).
//!
//! Each web view watches the requests of its own schemes
//! (`WebResourceRequested` with a `scheme:*` filter) and passes them to its
//! handler; the requests of a scheme it does not serve match no filter of
//! its own and fail. A request is held, on the UI thread, through a deferral
//! until it is answered: an answer the app gives on the UI thread completes
//! it at once, one given on another thread is posted to the UI thread
//! ([`UiThread::invoke`]). WebView2 tells no handler when a page stops
//! needing a request, so a web view's requests are cancelled when a new
//! document starts loading in it (`ContentLoading`: the old document is
//! gone; only the requests made before its navigation started, so none of
//! the new document's) and when it goes (dropping its [`SchemeServer`]).
//! A request names no document, so one the old page makes while the
//! navigation is under way is cancelled only with the next document or the
//! web view, never with a new page's request by mistake.
//!
//! An answer is an HTTP 200 response with its `Content-Type`,
//! `Content-Length` and, as `Access-Control-Allow-Origin`, the page's own
//! origin ([`reader_origin`]: a frame of another site cannot read it), whose
//! bytes WebView2 reads where the app's answer holds them
//! ([`BytesStream`]). The page is known when WebView2 reports its document
//! ([`Pages`]), which can be after its first requests: one whose `Origin` is
//! that of the page a navigation goes to is answered once WebView2 reports
//! the new document or the end of the navigation. WebView2 has no way to
//! fail a request with a network error, so a failed or cancelled request is
//! answered 404: an image fails to load, and a `fetch` resolves with a
//! response that is not `ok`.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use nsh_core::web_resource::{
    WebResource, WebResourceCancel, WebResourceRequest, WebUrlScheme, reader_origin,
};
use webview2_com::{
    ContentLoadingEventHandler, CoreWebView2CustomSchemeRegistration,
    CoreWebView2EnvironmentOptions,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE,
        COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL, ICoreWebView2, ICoreWebView2_22,
        ICoreWebView2CustomSchemeRegistration, ICoreWebView2Deferral, ICoreWebView2Environment,
        ICoreWebView2EnvironmentOptions, ICoreWebView2WebResourceRequest,
        ICoreWebView2WebResourceRequestedEventArgs, ICoreWebView2WebResourceResponse,
    },
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    WebResourceRequestedEventHandler, take_pwstr,
};
use windows::{
    Win32::{
        Foundation::{
            E_NOTIMPL, S_OK, STG_E_ACCESSDENIED, STG_E_INVALIDFUNCTION, STG_E_INVALIDPOINTER,
        },
        System::Com::{
            ISequentialStream_Impl, IStream, IStream_Impl, LOCKTYPE, STATFLAG, STATSTG, STGC,
            STGM_READ, STGTY_STREAM, STREAM_SEEK, STREAM_SEEK_CUR, STREAM_SEEK_END,
            STREAM_SEEK_SET,
        },
    },
    core::{HRESULT, HSTRING, Interface, PWSTR, Ref, implement, w},
};

use crate::window::UiThread;

/// The schemes the environments of one profile folder register.
#[derive(Default)]
struct Registrations {
    /// The schemes its web views asked for: those its environments
    /// register once fixed.
    wanted: BTreeSet<String>,
    /// Its first environment was made: no scheme can be added.
    fixed: bool,
    /// The schemes asked for too late, already warned about.
    warned: BTreeSet<String>,
}

impl Registrations {
    /// Adds `schemes` to those wanted; returns those that came after the
    /// registrations were fixed and were not reported yet.
    fn want<'a>(&mut self, schemes: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let mut late = Vec::new();
        for scheme in schemes {
            if !self.fixed {
                self.wanted.insert(scheme.to_owned());
            } else if !self.wanted.contains(scheme) && self.warned.insert(scheme.to_owned()) {
                late.push(scheme.to_owned());
            }
        }
        late
    }

    /// The schemes the environments register: those wanted until the first
    /// is made, the same ones afterwards.
    fn fix(&mut self) -> Vec<String> {
        self.fixed = true;
        self.wanted.iter().cloned().collect()
    }
}

/// The registrations, by profile folder. Process-wide: environments of the
/// same folder made on different threads share one browser process.
static REGISTRATIONS: Mutex<BTreeMap<String, Registrations>> = Mutex::new(BTreeMap::new());

/// Runs `f` on the registrations of profile `folder`.
fn registrations<R>(folder: &str, f: impl FnOnce(&mut Registrations) -> R) -> R {
    let mut all = REGISTRATIONS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = all.get_mut(folder) {
        return f(r);
    }
    f(all.entry(folder.to_owned()).or_default())
}

/// Adds the schemes a web view of profile `folder` serves to those its
/// environment registers (with the web view's first props). A scheme that
/// comes after the environment was made cannot be registered any more: it
/// is reported once.
pub(super) fn want(folder: &str, schemes: &[WebUrlScheme]) {
    if schemes.is_empty() {
        return;
    }
    let late = registrations(folder, |r| r.want(schemes.iter().map(WebUrlScheme::scheme)));
    for scheme in late {
        log::warn!(
            target: "js",
            "web view: WebView2 registers the URL schemes of the app's first web views; `{scheme}:` came later, so pages load its URLs only as images, not with fetch or XMLHttpRequest, and it opens no pages"
        );
    }
}

/// Those of `schemes` the environment of profile `folder`, already made,
/// registers. WebView2 hands a page of any other to the system, which asks
/// for an app to open it.
pub(super) fn registered(folder: &str, schemes: &[WebUrlScheme]) -> Vec<WebUrlScheme> {
    registrations(folder, |r| {
        schemes
            .iter()
            .filter(|s| r.wanted.contains(s.scheme()))
            .cloned()
            .collect()
    })
}

/// The options the environment of profile `folder` is made with: its URL
/// schemes, fixed from now on. `None` when there are none (WebView2's
/// defaults).
pub(super) fn environment_options(folder: &str) -> Option<ICoreWebView2EnvironmentOptions> {
    options(&registrations(folder, Registrations::fix))
}

/// Environment options registering `schemes`; `None` when there are none.
fn options(schemes: &[String]) -> Option<ICoreWebView2EnvironmentOptions> {
    if schemes.is_empty() {
        return None;
    }
    let registrations = schemes
        .iter()
        .map(|scheme| {
            let registration = CoreWebView2CustomSchemeRegistration::new(scheme.clone());
            // SAFETY: sets the values of a registration only this thread
            // holds.
            unsafe {
                registration.set_allowed_origins(vec!["*".to_owned()]);
                // Without both, `fetch` never reads the scheme and `https`
                // pages read nothing of it (see the module's docs).
                registration.set_has_authority_component(true);
                registration.set_treat_as_secure(true);
            }
            Some(ICoreWebView2CustomSchemeRegistration::from(registration))
        })
        .collect();
    let options = CoreWebView2EnvironmentOptions::default();
    // SAFETY: sets the value of options only this thread holds.
    unsafe { options.set_scheme_registrations(registrations) };
    Some(options.into())
}

/// A request the app has not answered yet.
struct Pending {
    /// The [`SchemeServer`] it came to.
    server: u64,
    args: ICoreWebView2WebResourceRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    env: ICoreWebView2Environment,
    /// The origin whose scripts may read the answer ([`reader_origin`]);
    /// `None` for a document or an image shown as it is, asked for while a
    /// navigation is under way: whose page it is of is not known.
    origin: Option<String>,
    /// The request waits for the page to be known ([`settle`]), with the
    /// app's answer once it came.
    waits: bool,
    answer: Option<Option<WebResource>>,
    cancel: WebResourceCancel,
}

/// Whose scripts read what a web view's schemes serve.
struct Pages {
    /// The origin of the page shown ([`shown_origin`]), taken when it came:
    /// a request then costs no URL to read.
    shown: String,
    /// The navigation under way: its id and the origin of the page it goes
    /// to.
    next: Option<(u64, String)>,
}

/// Whether a request of `asks` (its `Origin` header) waits for the
/// navigation to `next`: `shown` is not its page, the next one may be.
fn waits(asks: Option<&str>, shown: &str, next: &str) -> bool {
    asks.is_some_and(|asks| asks != shown && next == asks)
}

/// The origin of the page `webview` shows ([`reader_origin`]).
fn shown_origin(webview: &ICoreWebView2) -> String {
    let mut page = PWSTR::null();
    // SAFETY: a WebView2 getter on the live web view; the string is taken
    // over.
    let page = unsafe { webview.Source(&mut page).map(|()| take_pwstr(page)) };
    reader_origin(&page.unwrap_or_default())
}

/// Takes the page `webview` shows now, and answers the requests of server
/// `server` that waited for it.
fn settle(server: u64, webview: Option<&ICoreWebView2>, pages: &RefCell<Pages>) {
    let Some(webview) = webview else {
        return;
    };
    let origin = shown_origin(webview);
    pages.borrow_mut().shown.clone_from(&origin);
    let answered: Vec<Pending> = PENDING.with(|pending| {
        let mut pending = pending.borrow_mut();
        for p in pending
            .values_mut()
            .filter(|p| p.server == server && p.waits)
        {
            p.waits = false;
            p.origin = Some(origin.clone());
        }
        pending
            .extract_if(|_, p| !p.waits && p.answer.is_some())
            .map(|(_, p)| p)
            .collect()
    });
    for mut p in answered {
        let answer = p.answer.take().flatten();
        p.finish(answer.as_ref());
    }
}

impl Pending {
    /// Ends the request with `answer` (`None`: it failed).
    fn finish(self, answer: Option<&WebResource>) {
        let cors = match &self.origin {
            Some(origin) => format!("Access-Control-Allow-Origin: {origin}\r\nVary: Origin"),
            None => "Vary: Origin".to_owned(),
        };
        let response = match answer {
            Some(resource) => response(
                &self.env,
                Some(resource.bytes.clone()),
                200,
                "OK",
                &format!(
                    "Content-Type: {}\r\nContent-Length: {}\r\n{cors}",
                    resource.mime_type_or_default(),
                    resource.bytes.len()
                ),
            ),
            None => response(&self.env, None, 404, "Not Found", &cors),
        };
        // SAFETY: WebView2 calls on the held event, on its thread.
        unsafe {
            match response {
                Ok(response) => {
                    if let Err(err) = self.args.SetResponse(&response) {
                        log::debug!("web view: cannot answer a URL scheme request: {err}");
                    }
                }
                Err(err) => log::debug!("web view: cannot make a URL scheme response: {err}"),
            }
            // A page that went may have ended the event already.
            let _ = self.deferral.Complete();
        }
    }
}

thread_local! {
    /// The requests under way, by id.
    static PENDING: RefCell<HashMap<u64, Pending>> = RefCell::default();
}

/// Ids of requests and servers.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Serves a web view's schemes ([`serve`]) until dropped, with the web
/// view: its requests under way are then cancelled.
pub(super) struct SchemeServer {
    id: u64,
    webview: ICoreWebView2,
    requested: i64,
    starting: i64,
    loading: i64,
    completed: i64,
}

impl Drop for SchemeServer {
    fn drop(&mut self) {
        // SAFETY: WebView2 calls on the live web view, on its thread; a
        // closed one refuses them harmlessly.
        unsafe {
            let _ = self.webview.remove_WebResourceRequested(self.requested);
            let _ = self.webview.remove_NavigationStarting(self.starting);
            let _ = self.webview.remove_ContentLoading(self.loading);
            let _ = self.webview.remove_NavigationCompleted(self.completed);
        }
        cancel_pending(self.id, u64::MAX);
    }
}

/// Cancels and fails the requests of server `server` under way that were
/// made before request id `before`.
fn cancel_pending(server: u64, before: u64) {
    // `try_with`: a server dropped as its thread ends may find the requests
    // gone already.
    let gone: Vec<Pending> = PENDING
        .try_with(|pending| {
            pending
                .borrow_mut()
                .extract_if(|&id, p| p.server == server && id < before)
                .map(|(_, p)| p)
                .collect()
        })
        .unwrap_or_default();
    for p in gone {
        p.cancel.cancel();
        p.finish(None);
    }
}

/// Asks for `WebResourceRequested` for the requests `filter` matches, those
/// of iframes too, where the runtime can tell them (the older filter misses
/// some of theirs).
pub(super) fn watch(webview: &ICoreWebView2, filter: &HSTRING) -> windows::core::Result<()> {
    let all = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
    // SAFETY: WebView2 calls on the live web view, on its thread.
    unsafe {
        match webview.cast::<ICoreWebView2_22>() {
            Ok(webview) => webview.AddWebResourceRequestedFilterWithRequestSourceKinds(
                filter,
                all,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            ),
            Err(_) => webview.AddWebResourceRequestedFilter(filter, all),
        }
    }
}

/// Serves `schemes` to `webview`'s pages; `None` when there is nothing to
/// serve. `own` answers a request to one of them itself, before the app is
/// asked, and says whether it did (the document of HTML whose base URL is of
/// a scheme).
pub(super) fn serve(
    webview: &ICoreWebView2,
    env: &ICoreWebView2Environment,
    schemes: &[WebUrlScheme],
    own: impl Fn(&ICoreWebView2WebResourceRequestedEventArgs) -> bool + 'static,
) -> Option<SchemeServer> {
    if schemes.is_empty() {
        return None;
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let served = schemes.to_vec();
    let env = env.clone();
    let ui = UiThread::current();
    let pages = Rc::new(RefCell::new(Pages {
        shown: shown_origin(webview),
        next: None,
    }));
    let readers = pages.clone();
    let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
        if let Some(args) = args {
            start(id, &served, &own, &env, ui, &readers, args);
        }
        Ok(())
    }));
    // The first request id after the last navigation started: the
    // requests before it are the old page's. Cancelling only those when the
    // new document loads keeps the new one's, should any come before
    // WebView2 reports it. A request carries no document of its own
    // (`WebResourceRequested` names none), so one the old page makes while
    // the navigation is under way is not told apart from the new page's:
    // it stays until it is answered, the next document loads or the web
    // view goes, rather than risk failing a request the new page needs.
    let started = Rc::new(Cell::new(0));
    let starting = NavigationStartingEventHandler::create(Box::new({
        let (started, pages) = (started.clone(), pages.clone());
        move |_, args| {
            started.set(NEXT_ID.load(Ordering::Relaxed));
            let next = args.and_then(|args| {
                let (mut nav, mut uri) = (0, PWSTR::null());
                // SAFETY: WebView2 getters on the live event; the string is
                // taken over.
                let uri = unsafe {
                    args.NavigationId(&mut nav).ok()?;
                    args.Uri(&mut uri).ok()?;
                    take_pwstr(uri)
                };
                Some((nav, reader_origin(&uri)))
            });
            pages.borrow_mut().next = next;
            Ok(())
        }
    }));
    let loading = ContentLoadingEventHandler::create(Box::new({
        let pages = pages.clone();
        move |webview, args| {
            // A new document replaces the page: what the old one asked for
            // is no longer needed.
            cancel_pending(id, started.get());
            let mut nav = 0;
            // SAFETY: a WebView2 getter on the live event.
            let known = args.is_some_and(|args| unsafe { args.NavigationId(&mut nav) }.is_ok());
            // The app may already have asked for another page.
            pages
                .borrow_mut()
                .next
                .take_if(|(id, _)| !known || *id == nav);
            settle(id, webview.as_ref(), &pages);
            Ok(())
        }
    }));
    // A navigation that ended with no new document: the page stays.
    let completed = NavigationCompletedEventHandler::create(Box::new(move |webview, args| {
        let mut nav = 0;
        // SAFETY: a WebView2 getter on the live event.
        let known = args.is_some_and(|args| unsafe { args.NavigationId(&mut nav) }.is_ok());
        let last = pages
            .borrow_mut()
            .next
            .take_if(|(id, _)| known && *id == nav);
        if last.is_some() {
            settle(id, webview.as_ref(), &pages);
        }
        Ok(())
    }));
    let mut server = SchemeServer {
        id,
        webview: webview.clone(),
        requested: 0,
        starting: 0,
        loading: 0,
        completed: 0,
    };
    for scheme in schemes {
        let filter = HSTRING::from(format!("{}:*", scheme.scheme()));
        if let Err(err) = watch(webview, &filter) {
            log::warn!(
                "web view: cannot serve the URL scheme `{}`: {err}",
                scheme.scheme()
            );
        }
    }
    // SAFETY: WebView2 calls on the live web view, on its thread; the
    // handlers own what they use.
    unsafe {
        if let Err(err) = webview.add_WebResourceRequested(&handler, &mut server.requested) {
            log::warn!("web view: cannot serve URL schemes: {err}");
        }
        let _ = webview.add_NavigationStarting(&starting, &mut server.starting);
        let _ = webview.add_ContentLoading(&loading, &mut server.loading);
        let _ = webview.add_NavigationCompleted(&completed, &mut server.completed);
    }
    Some(server)
}

/// A page asked for a URL: one of `served`'s goes to its handler. Other
/// requests (those the web view's other filters watch) are left alone.
fn start(
    server: u64,
    served: &[WebUrlScheme],
    own: &impl Fn(&ICoreWebView2WebResourceRequestedEventArgs) -> bool,
    env: &ICoreWebView2Environment,
    ui: UiThread,
    pages: &RefCell<Pages>,
    args: ICoreWebView2WebResourceRequestedEventArgs,
) {
    // SAFETY: WebView2 calls on the event's live objects.
    let (request, url, method) = unsafe {
        let Ok(request) = args.Request() else {
            return;
        };
        let mut uri = PWSTR::null();
        if request.Uri(&mut uri).is_err() {
            return;
        }
        let url = take_pwstr(uri);
        let mut method = PWSTR::null();
        let method = match request.Method(&mut method) {
            Ok(()) => take_pwstr(method),
            Err(_) => "GET".to_owned(),
        };
        (request, url, method)
    };
    let Some(scheme) = scheme_of(&url) else {
        return;
    };
    let Some(handler) = served
        .iter()
        .find(|s| s.scheme().eq_ignore_ascii_case(scheme))
    else {
        return;
    };
    if own(&args) {
        return;
    }
    // Who asks matters only while a navigation is under way: any other
    // request is of the page shown, and costs nothing more to read.
    let going = pages.borrow().next.is_some();
    let asked = going.then(|| asked_by(&args, &request));
    let (origin, waits) = {
        let Pages { shown, next } = &*pages.borrow();
        match (asked, next) {
            (Some((asks, context)), Some((_, next))) => {
                // Scripts read neither the documents a frame or the web view
                // goes to (whose navigation would wait for itself) nor
                // images shown as they are.
                let read = context != COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT
                    && (context != COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE || asks.is_some());
                let waits = read && waits(asks.as_deref(), shown, next);
                (read.then(|| shown.clone()), waits)
            }
            _ => (Some(shown.clone()), false),
        }
    };
    // SAFETY: a WebView2 call on the live event: it stays open until the
    // deferral completes.
    let deferral = match unsafe { args.GetDeferral() } {
        Ok(deferral) => deferral,
        Err(err) => {
            log::debug!("web view: cannot hold a URL scheme request: {err}");
            return;
        }
    };
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let (request, cancel) = WebResourceRequest::new(url, method, move |answer| {
        if ui.is_current() {
            finish(id, answer);
        } else {
            ui.invoke(move || finish(id, answer));
        }
    });
    PENDING.with(|pending| {
        pending.borrow_mut().insert(
            id,
            Pending {
                server,
                args,
                deferral,
                env: env.clone(),
                origin,
                waits,
                answer: None,
                cancel,
            },
        )
    });
    handler.handle(request);
}

/// The `Origin` header of `request` (those of scripts and `crossorigin`
/// images name one) and what it is for.
fn asked_by(
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    request: &ICoreWebView2WebResourceRequest,
) -> (Option<String>, COREWEBVIEW2_WEB_RESOURCE_CONTEXT) {
    let mut asks = PWSTR::null();
    let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
    // SAFETY: WebView2 getters on the event's live objects; the string is
    // taken over.
    unsafe {
        let asks = request
            .Headers()
            .and_then(|headers| headers.GetHeader(w!("Origin"), &mut asks))
            .ok()
            .map(|()| take_pwstr(asks));
        let _ = args.ResourceContext(&mut context);
        (asks, context)
    }
}

/// Answers the request `id`, if it is still under way.
fn finish(id: u64, answer: Option<WebResource>) {
    // `try_with`: the app may let a request go as its thread ends, once the
    // requests are gone.
    let ready = PENDING.try_with(|pending| {
        let mut pending = pending.borrow_mut();
        if let Some(waiting) = pending.get_mut(&id).filter(|p| p.waits) {
            waiting.answer = Some(answer);
            return None;
        }
        Some((pending.remove(&id)?, answer))
    });
    if let Ok(Some((pending, answer))) = ready {
        pending.finish(answer.as_ref());
    }
}

/// A response of `status` (`reason`) with `body` and `headers` (one per
/// line). WebView2 reads the body where it is ([`BytesStream`]).
pub(super) fn response(
    env: &ICoreWebView2Environment,
    body: Option<Arc<[u8]>>,
    status: i32,
    reason: &str,
    headers: &str,
) -> windows::core::Result<ICoreWebView2WebResourceResponse> {
    let stream = body.map(|bytes| IStream::from(BytesStream::new(bytes, 0)));
    // SAFETY: a WebView2 call on the live environment with a live stream.
    unsafe {
        env.CreateWebResourceResponse(
            stream.as_ref(),
            status,
            &HSTRING::from(reason),
            &HSTRING::from(headers),
        )
    }
}

/// A read-only stream over the bytes of an answer, which WebView2 reads
/// without their being copied into a stream of its own first (an answer is
/// often an image of megabytes). WebView2 may read it on threads of its
/// own: the position is behind a lock, and the bytes never change.
#[implement(IStream)]
struct BytesStream {
    bytes: Arc<[u8]>,
    /// The read position, which may be past the end (after a seek).
    position: Mutex<u64>,
}

impl BytesStream {
    fn new(bytes: Arc<[u8]>, position: u64) -> Self {
        Self {
            bytes,
            position: Mutex::new(position),
        }
    }

    fn position(&self) -> std::sync::MutexGuard<'_, u64> {
        self.position.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl ISequentialStream_Impl for BytesStream_Impl {
    fn Read(&self, pv: *mut core::ffi::c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
        if pv.is_null() {
            return STG_E_INVALIDPOINTER;
        }
        let mut position = self.position();
        let start = usize::try_from(*position)
            .unwrap_or(usize::MAX)
            .min(self.bytes.len());
        let count = (self.bytes.len() - start).min(cb as usize);
        // SAFETY: the caller's buffer holds `cb` bytes, at least `count`,
        // and cannot overlap the bytes, which no caller is given.
        unsafe {
            std::ptr::copy_nonoverlapping(self.bytes[start..].as_ptr(), pv.cast(), count);
        }
        // Only what was read moves it: past the end it stays where a seek
        // put it.
        *position += count as u64;
        if !pcbread.is_null() {
            // SAFETY: the caller's out value, when it passes one.
            unsafe { *pcbread = count as u32 };
        }
        // Fewer bytes than asked for, or none, at the end: still a success.
        S_OK
    }

    fn Write(&self, _pv: *const core::ffi::c_void, _cb: u32, _pcbwritten: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for BytesStream_Impl {
    fn Seek(
        &self,
        dlibmove: i64,
        dworigin: STREAM_SEEK,
        plibnewposition: *mut u64,
    ) -> windows::core::Result<()> {
        let mut position = self.position();
        let base = match dworigin {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => *position,
            STREAM_SEEK_END => self.bytes.len() as u64,
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        // A position before the start is an error, as with any stream.
        let moved = base
            .checked_add_signed(dlibmove)
            .ok_or(STG_E_INVALIDFUNCTION)?;
        *position = moved;
        if !plibnewposition.is_null() {
            // SAFETY: the caller's out value, when it passes one.
            unsafe { *plibnewposition = moved };
        }
        Ok(())
    }

    fn SetSize(&self, _libnewsize: u64) -> windows::core::Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }

    fn CopyTo(
        &self,
        _pstm: Ref<IStream>,
        _cb: u64,
        _pcbread: *mut u64,
        _pcbwritten: *mut u64,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Commit(&self, _grfcommitflags: &STGC) -> windows::core::Result<()> {
        // Nothing is written, so nothing waits to be.
        Ok(())
    }

    fn Revert(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn LockRegion(
        &self,
        _liboffset: u64,
        _cb: u64,
        _dwlocktype: &LOCKTYPE,
    ) -> windows::core::Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn UnlockRegion(
        &self,
        _liboffset: u64,
        _cb: u64,
        _dwlocktype: u32,
    ) -> windows::core::Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn Stat(&self, pstatstg: *mut STATSTG, _grfstatflag: &STATFLAG) -> windows::core::Result<()> {
        if pstatstg.is_null() {
            return Err(STG_E_INVALIDPOINTER.into());
        }
        // SAFETY: the caller's out value. The stream has no name, so the
        // caller has nothing to free whatever `grfstatflag` asks.
        unsafe {
            *pstatstg = STATSTG {
                r#type: STGTY_STREAM.0 as u32,
                cbSize: self.bytes.len() as u64,
                grfMode: STGM_READ,
                ..Default::default()
            };
        }
        Ok(())
    }

    fn Clone(&self) -> windows::core::Result<IStream> {
        Ok(BytesStream::new(self.bytes.clone(), *self.position()).into())
    }
}

/// The scheme of `url` (before its first `:`), if it has one.
fn scheme_of(url: &str) -> Option<&str> {
    url.split_once(':')
        .map(|(scheme, _)| scheme)
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2EnvironmentOptions4;

    use super::*;

    #[test]
    fn registrations_are_fixed_when_the_environment_is_made() {
        let mut r = Registrations::default();
        assert!(r.want(["gallery", "app-image"]).is_empty());
        assert!(r.want(["gallery"]).is_empty());
        assert_eq!(r.fix(), ["app-image", "gallery"]);
        // Registered: nothing to report.
        assert!(r.want(["gallery"]).is_empty());
        // Too late, reported once.
        assert_eq!(r.want(["late", "gallery"]), ["late"]);
        assert!(r.want(["late"]).is_empty());
        assert_eq!(r.fix(), ["app-image", "gallery"]);
    }

    #[test]
    fn a_server_dropped_as_its_thread_ends_does_not_panic() {
        assert!(crate::native::runs_after_thread_value(&PENDING, || {
            cancel_pending(1, u64::MAX)
        }));
    }

    #[test]
    fn a_request_let_go_as_its_thread_ends_does_not_panic() {
        assert!(crate::native::runs_after_thread_value(&PENDING, || {
            finish(1, None)
        }));
    }

    #[test]
    fn a_request_of_the_next_page_waits_for_it() {
        let (old, new) = ("https://old.example", "https://new.example");
        assert!(waits(Some(new), old, new));
        // The page shown reads at once, also while it goes elsewhere.
        assert!(!waits(Some(old), old, new));
        assert!(!waits(Some(new), new, new));
        // A frame of another site, and a request that names no origin.
        assert!(!waits(Some("https://other.example"), old, new));
        assert!(!waits(None, old, new));
    }

    #[test]
    fn a_scheme_that_came_late_opens_no_pages() {
        let folder = "a_scheme_that_came_late_opens_no_pages";
        let scheme = |name| WebUrlScheme::new(name, |request| request.fail()).unwrap();
        let (first, late) = (scheme("app-assets"), scheme("late"));
        want(folder, std::slice::from_ref(&first));
        environment_options(folder);
        want(folder, std::slice::from_ref(&late));
        assert_eq!(registered(folder, &[first.clone(), late]), [first]);
    }

    #[test]
    fn no_schemes_keep_the_default_options() {
        assert!(options(&[]).is_none());
    }

    #[test]
    fn options_register_the_schemes_as_secure_for_every_origin() {
        let options = options(&["gallery".to_owned()]).unwrap();
        let options: ICoreWebView2EnvironmentOptions4 = options.cast().unwrap();
        let mut count = 0u32;
        let mut list = std::ptr::null_mut();
        // SAFETY: reads the registrations of options made above; the
        // registration is taken from the list, and the list and the strings
        // are freed below.
        unsafe {
            options
                .GetCustomSchemeRegistrations(&mut count, &mut list)
                .unwrap();
            assert_eq!(count, 1);
            let registration = std::ptr::read(list).unwrap();
            let mut name = PWSTR::null();
            registration.SchemeName(&mut name).unwrap();
            assert_eq!(take_pwstr(name), "gallery");
            let mut origins = std::ptr::null_mut();
            let mut origins_count = 0u32;
            registration
                .GetAllowedOrigins(&mut origins_count, &mut origins)
                .unwrap();
            assert_eq!(origins_count, 1);
            assert_eq!(take_pwstr(*origins), "*");
            let mut authority = windows::core::BOOL(0);
            registration.HasAuthorityComponent(&mut authority).unwrap();
            let mut secure = windows::core::BOOL(0);
            registration.TreatAsSecure(&mut secure).unwrap();
            assert!(authority.as_bool() && secure.as_bool());
            windows::Win32::System::Com::CoTaskMemFree(Some(origins as _));
            windows::Win32::System::Com::CoTaskMemFree(Some(list as _));
        }
    }

    #[test]
    fn streams_the_bytes_without_writing() {
        // WebView2 may read it on threads of its own.
        fn shared<T: Send + Sync>() {}
        shared::<BytesStream>();
        let stream: IStream = BytesStream::new(Arc::from(&b"hello world"[..]), 0).into();
        let mut buf = [0u8; 8];
        let mut read = 0u32;
        // SAFETY: COM calls on the stream made above with local buffers.
        unsafe {
            assert_eq!(
                stream.Read(buf.as_mut_ptr().cast(), 5, Some(&mut read)),
                S_OK
            );
            assert_eq!((read, &buf[..5]), (5, &b"hello"[..]));
            // The end: fewer bytes, then none.
            assert_eq!(
                stream.Read(buf.as_mut_ptr().cast(), 8, Some(&mut read)),
                S_OK
            );
            assert_eq!((read, &buf[..6]), (6, &b" world"[..]));
            assert_eq!(
                stream.Read(buf.as_mut_ptr().cast(), 8, Some(&mut read)),
                S_OK
            );
            assert_eq!(read, 0);

            let mut at = 0u64;
            stream.Seek(-5, STREAM_SEEK_END, Some(&mut at)).unwrap();
            assert_eq!(at, 6);
            let copy = stream.Clone().unwrap();
            stream.Seek(2, STREAM_SEEK_CUR, Some(&mut at)).unwrap();
            assert_eq!(at, 8);
            assert!(stream.Seek(-1, STREAM_SEEK_SET, None).is_err());
            // The clone keeps the position it was made at.
            copy.Read(buf.as_mut_ptr().cast(), 8, Some(&mut read))
                .ok()
                .unwrap();
            assert_eq!((read, &buf[..5]), (5, &b"world"[..]));
            // Past the end: nothing to read, and the position stays where
            // the seek put it.
            stream.Seek(100, STREAM_SEEK_SET, None).unwrap();
            assert_eq!(
                stream.Read(buf.as_mut_ptr().cast(), 8, Some(&mut read)),
                S_OK
            );
            assert_eq!(read, 0);
            stream.Seek(-95, STREAM_SEEK_CUR, Some(&mut at)).unwrap();
            assert_eq!(at, 5);

            let mut stat = STATSTG::default();
            stream
                .Stat(&mut stat, windows::Win32::System::Com::STATFLAG_NONAME)
                .unwrap();
            assert_eq!(
                (stat.r#type, stat.cbSize, stat.pwcsName.is_null()),
                (STGTY_STREAM.0 as u32, 11, true)
            );
            assert_eq!(
                stream.Write(buf.as_ptr().cast(), 1, None),
                STG_E_ACCESSDENIED
            );
            assert!(stream.SetSize(0).is_err());
        }
    }

    #[test]
    fn finds_the_scheme() {
        assert_eq!(scheme_of("gallery:logo"), Some("gallery"));
        assert_eq!(scheme_of("App-Image://x/1"), Some("App-Image"));
        assert_eq!(scheme_of("nothing"), None);
        assert_eq!(scheme_of(":x"), None);
    }
}
