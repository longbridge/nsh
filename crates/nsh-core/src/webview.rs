//! A web view's downloads: the files its page saves, where an app chooses
//! they go, and the transport every platform speaks.
//!
//! An app that listens for [`crate::EventKind::DownloadPending`]
//! ([`crate::element::WebView::on_download_pending`]) chooses every
//! download's destination itself: the platform holds the transfer and
//! reports it as a [`WebDownloadPending`], whose
//! [`accept`](WebDownloadPending::accept) and
//! [`cancel`](WebDownloadPending::cancel) decide it. An app that listens
//! for [`crate::EventKind::Download`] alone ([`crate::element::WebView::on_download`])
//! has its downloads written into the app's data directory
//! (`downloads/<id>/<filename>`). With neither listener the platform keeps
//! its own behavior.
//!
//! A destination is a [`DownloadDestination`]: an absolute path whose
//! parent directory exists. It refuses an existing file unless
//! [`DownloadDestination::overwrite`] says to replace it. The core writes a
//! private staging directory beside the destination (its leaf does not
//! exist until the engine creates it) and publishes the file atomically
//! only when the transfer finishes, so a failed, cancelled or interrupted
//! download never replaces or corrupts a file at the destination; only the
//! private directory is removed, and only after the platform said its
//! writer stopped.
//!
//! Platforms are transports: they report offers, progress and ends
//! ([`DownloadOffer`], [`DownloadProgress`], [`DownloadEnd`]) and carry out
//! [`WebViewOperation`]s ([`crate::Command::WebViewRequest`]), answering
//! each with [`crate::EventKind::WebViewReply`] and [`reply`]. The state
//! machine, the timeouts, the destination checks, the files and the
//! app-facing events live in [`downloads`], on the engine thread; the disk
//! work runs on a thread of its own.
//!
//! [`WebDownload`] reports an automatic or accepted download's life and
//! [`WebDownload::cancel`] cancels one that is under way. A download a
//! platform cannot own is reported as failed with
//! `ERR_NSH_DOWNLOAD_DISCARDED`.

use std::path::PathBuf;

use crate::{EventPayload, JsonValue};

pub mod downloads;

pub(crate) use downloads::DownloadHandle;
pub use downloads::{
    CancelReason, DownloadDestination, WebDownload, WebDownloadPending, WebDownloadSource,
    WebDownloadState,
};
#[doc(hidden)]
pub use downloads::{
    DownloadCleanup, DownloadEnd, DownloadOffer, DownloadOutcome, DownloadProgress, download_end,
    download_offer, download_progress,
};

/// What a web view is asked to do ([`crate::Command::WebViewRequest`]).
///
/// A platform answers each with [`crate::EventKind::WebViewReply`]:
/// `StartDownload` once it accepted the staging path and its transfer
/// continued, `CancelDownload` only after its writer stopped.
#[doc(hidden)]
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebViewOperation {
    /// Writes the download `id` into `staging` (a file that does not
    /// exist yet, inside a private directory the core made; its parent
    /// exists).
    StartDownload {
        /// The download ([`WebDownloadPending::id`]).
        id: String,
        /// The file to create and fill.
        staging: PathBuf,
    },
    /// Stops the download `id`: a held transfer is discarded, a running
    /// one stops writing. The answer comes when writing stopped.
    CancelDownload {
        /// The download.
        id: String,
    },
}

/// A request on a web view, carrying the core's request id so the
/// platform's reply names it ([`crate::EventKind::WebViewReply`]).
#[doc(hidden)]
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebViewRequest {
    /// The request's id, assigned by the core.
    pub id: u64,
    /// What to do.
    pub operation: WebViewOperation,
}

impl Default for WebViewRequest {
    fn default() -> Self {
        Self {
            id: 0,
            operation: WebViewOperation::CancelDownload { id: String::new() },
        }
    }
}

/// The event payload answering [`WebViewRequest`] `id` with `result`
/// ([`crate::EventKind::WebViewReply`]).
#[doc(hidden)]
pub fn reply(id: u64, result: Result<JsonValue, String>) -> EventPayload {
    let value = match result {
        Ok(value) => serde_json::json!({ "id": id, "ok": true, "value": value }),
        Err(error) => serde_json::json!({ "id": id, "ok": false, "error": error }),
    };
    EventPayload::Json(value)
}

/// The script that keeps the user from scrolling the page it runs in, or lets
/// them scroll it again (`scrollable`), in an engine without a setting for it.
/// The page's own scripts still scroll it.
///
/// It leaves the page the sizes it has in a browser. The viewport takes the
/// `overflow` of the root element, or the body's when the root has none and
/// neither has containment: then the body is no box of its own, and must not
/// become one by a rule for the root. In every other page the body is a box
/// already. No style can tell these pages apart, so the script looks at them
/// as they are: when the body appears, before it is drawn, once the document
/// is parsed, and when its style sheets have loaded.
///
/// A host may run it again at any time. A page that was told the same before
/// does nothing, unless it has come further without hearing of it: with its
/// scripts off a page calls no listener.
///
/// Chromium goes through the whole page when a sheet comes, goes or changes. So
/// there is one whose rules stay as they are, and a look turns them by an
/// attribute of the two elements. They weigh three ids, so their `!important`
/// comes before those in the page's sheets; it is an id with a space, which no
/// element may have. The rules are in a `<style>` element, which a page that sets
/// its `adoptedStyleSheets` anew leaves alone, and only where the page's policy
/// refuses that in a constructed sheet.
///
/// Most pages give their body no `overflow`. On Android such a page gets the
/// rule for the root and nothing else, as an attribute more already shows in the
/// time it takes to load. The user can scroll it once one of its scripts gives
/// the body an `overflow` after the last look.
///
/// On Windows and Linux (`later`) such a change has no effect. Once the page is
/// parsed, the `style` attributes of both elements get `overflow-inline` and
/// `overflow-block`, which hardly any page sets there itself: what a page reads
/// and writes as `overflow` stays its own. They also come before a cascade layer
/// of the page's own. They wait for the parser, as it drops an attribute of a
/// late `<html>` or `<body>` tag that the element has already. An `!important`
/// that a script of the page sets there after the last look lets the user
/// scroll. Engines older than Chromium 135 and Safari 26 do not know the two:
/// there the body has the attribute.
///
/// Android 8 came with Chromium 58: the script keeps to the syntax it knows, and
/// the rules are in no cascade layer.
#[doc(hidden)]
pub fn scroll_script(scrolls: bool) -> String {
    let later = !cfg!(target_os = "android");
    format!("({SCROLL_SCRIPT})({scrolls}, {later});")
}

const SCROLL_SCRIPT: &str = r"function hold(scrolls, later) {
  // By a symbol, as the page may use any name.
  const key = Symbol.for('nsh.noScroll');
  let root = document.documentElement;
  // Windows runs this before the parser begins.
  if (!root) return when(document, () => document.documentElement, () => hold(scrolls, later));
  if (root[key]) return root[key](scrolls);
  if (scrolls) return;
  const most = ':not(#no\\ id)'.repeat(3);
  const style = document.createElement('style');
  style.textContent = `
    html${most}:not([nsh-overflow]) { overflow: hidden !important; }
    body${most}[nsh-overflow=visible] { overflow: visible !important; }
    body${most}[nsh-overflow=hidden] { overflow: hidden !important; }`;
  const sides = [];
  let sheet, state;
  document.addEventListener('readystatechange', look);
  look();
  // A document of another kind than HTML may have no body.
  if (!document.body && state === 'loading') when(root, () => document.body, look);

  // By the children of one node: to watch all that the parser adds costs much more.
  function when(parent, there, then) {
    new MutationObserver((_, observer) => {
      if (!there()) return;
      observer.disconnect();
      then();
    }).observe(parent, { childList: true });
  }

  // It looks once in each state, by itself or, in a page without scripts, as the host runs this.
  function turn(to) {
    if (to === scrolls && (to || state === document.readyState)) return;
    scrolls = to;
    look();
  }

  function look() {
    const body = document.body;
    state = document.readyState;
    for (const [element, side, value] of sides.splice(0)) {
      if (element.style.getPropertyValue(side) === value) element.style.removeProperty(side);
    }
    if (body) body.removeAttribute('nsh-overflow');
    if (scrolls) return take();
    put();
    // Most pages end here on Android.
    const plain = !body || getComputedStyle(body).overflow === 'visible';
    if (plain && !later) return;
    const value = plain ? 'visible' : overflowOf(body);
    const parsed = later && state !== 'loading', logical = parsed && 'overflowInline' in (root.style || {});
    if (logical) {
      for (const side of ['overflow-inline', 'overflow-block']) {
        set(root, side, 'hidden');
        if (body && value) set(body, side, value);
      }
    }
    if (body && value && (!plain || parsed && !logical)) body.setAttribute('nsh-overflow', value);
  }

  function put() {
    // The document may have another root than it had.
    root = document.documentElement;
    root[key] = turn;
    if (!sheet) {
      if (!style.isConnected) root.appendChild(style);
      if (style.sheet || !document.adoptedStyleSheets) return;
      // The page's policy refuses it, or it is no `<style>` in a document of another kind.
      style.remove();
      sheet = new CSSStyleSheet();
      sheet.replaceSync(style.textContent);
    }
    const sheets = document.adoptedStyleSheets;
    if (!sheets.includes(sheet)) document.adoptedStyleSheets = [...sheets, sheet];
  }

  function take() {
    style.remove();
    if (sheet) document.adoptedStyleSheets = document.adoptedStyleSheets.filter((other) => other !== sheet);
  }

  // What a body with an `overflow` of its own gets.
  function overflowOf(body) {
    root.setAttribute('nsh-overflow', 'own');
    const [of, its] = [root, body].map((element) => getComputedStyle(element));
    // Whether the viewport takes it.
    const taken = of.overflow === 'visible'
      && [of, its].every(({ contain, containerType = 'normal', contentVisibility = 'visible' }) =>
        contain === 'none' && containerType === 'normal' && contentVisibility === 'visible');
    // With `clip` the user cannot scroll it.
    const value = taken ? 'visible' : /visible|clip/.test(its.overflowX) ? '' : 'hidden';
    root.removeAttribute('nsh-overflow');
    return value;
  }

  function set(element, side, value) {
    // One that the page sets stays: the sheet holds it.
    if (element.style.getPropertyValue(side)) return;
    element.style.setProperty(side, value, 'important');
    sides.push([element, side, value]);
  }
}";
