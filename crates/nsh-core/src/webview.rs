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
/// them scroll it again (`scrolls`), in an engine without a setting for it.
/// The page's own scripts still scroll it.
///
/// A host may run it again at any time. A page that was told the same before
/// does nothing, unless it has come further without hearing of it: with its
/// scripts off a page calls no listener.
///
/// It runs in every page that loads, and each thing it does shows in the time
/// and the memory that takes. So Android gets only what holds a page still at
/// its size ([`HOLD`]), Windows and Linux what [`HOLD_ON`] puts around that.
#[doc(hidden)]
pub fn scroll_script(scrolls: bool) -> String {
    if cfg!(target_os = "android") {
        format!("({HOLD})({scrolls});")
    } else {
        format!("({HOLD_ON})({HOLD}, {scrolls});")
    }
}

/// Holds a page still and leaves it the sizes it has in a browser. The viewport
/// takes the `overflow` of the root element, or the body's when the root has
/// none and neither has containment: then the body is no box of its own, and
/// must not become one by a rule for the root. In every other page the body is a
/// box already. No style can tell these pages apart, so it looks at them as they
/// are: once the document is parsed, and when its style sheets have loaded.
///
/// Chromium goes through the whole page when a sheet comes, goes or changes. So
/// there is one whose rules stay as they are, and a look turns them by an
/// attribute of the two elements. They weigh three ids, so their `!important`
/// comes before those in the page's sheets; it is an id with a space, which no
/// element may have. They are in a `<style>` element, as a page that sets its
/// `adoptedStyleSheets` anew leaves that alone.
///
/// Most pages give their body no `overflow`, and the rule for the root is all
/// they get. The user can scroll such a page once one of its scripts gives the
/// body an `overflow` after the last look.
///
/// Android 8 came with Chromium 58: this keeps to the syntax it knows, and the
/// rules are in no cascade layer. And it has no regular expression: the first
/// one in a page brings half a megabyte of the engine's code into memory.
const HOLD: &str = r"function hold(scrolls, more) {
  let root = document.documentElement;
  // The parser has not begun, or it reads an XML document, which the browser shows in a page of its own.
  if (!root || !root.style) {
    return document.addEventListener('readystatechange', () => hold(scrolls, more), { once: true });
  }
  if (root.nshNoScroll) return root.nshNoScroll(scrolls);
  if (scrolls) return;
  // In that page `createElement` makes one that is drawn as text.
  const style = document.createElementNS('http://www.w3.org/1999/xhtml', 'style');
  style.textContent =
    'html:not(#no\\ id):not(#no\\ id):not(#no\\ id):not([nsh-overflow]) { overflow: hidden !important; }' +
    'body:not(#no\\ id):not(#no\\ id):not(#no\\ id)[nsh-overflow=visible] { overflow: visible !important; }' +
    'body:not(#no\\ id):not(#no\\ id):not(#no\\ id)[nsh-overflow=hidden] { overflow: hidden !important; }';
  let state;
  document.addEventListener('readystatechange', look);
  look();

  // It looks once in each state, by itself or, in a page without scripts, as the host runs this.
  function turn(to) {
    if (to === scrolls && (to || state === document.readyState)) return;
    scrolls = to;
    look();
  }

  function look() {
    const body = document.body;
    state = document.readyState;
    // First the page as it is without this.
    if (body) body.removeAttribute('nsh-overflow');
    if (more) more();
    if (scrolls) return style.remove();
    // The document may have another root than it had.
    root = document.documentElement;
    root.nshNoScroll = turn;
    if (!style.isConnected) root.appendChild(style);
    let value = body && 'visible';
    if (body && getComputedStyle(body).overflow !== 'visible') {
      value = overflowOf(body);
      if (value) body.setAttribute('nsh-overflow', value);
    }
    if (more) more(look, style, root, body, value);
  }

  // What a body with an `overflow` of its own gets.
  function overflowOf(body) {
    root.setAttribute('nsh-overflow', 'own');
    const of = getComputedStyle(root), its = getComputedStyle(body);
    // An old engine knows only the first.
    const boxed = (styles) => styles.contain !== 'none'
      || (styles.containerType || 'normal') !== 'normal'
      || (styles.contentVisibility || 'visible') !== 'visible';
    let value = 'hidden';
    // The viewport takes it.
    if (of.overflow === 'visible' && !boxed(of) && !boxed(its)) value = 'visible';
    // The user cannot scroll it.
    else if (its.overflowX === 'visible' || its.overflowX === 'clip') value = '';
    root.removeAttribute('nsh-overflow');
    return value;
  }
}";

/// Holds a page longer, and more kinds of pages:
///
/// - From the moment its body appears, before that is drawn.
/// - Where its policy refuses the `<style>`: the rules are in a constructed
///   sheet then.
/// - Against a later change of its `overflow`. Once the page is parsed, the
///   `style` attributes of both elements get `overflow-inline` and
///   `overflow-block`, which hardly any page sets there itself: what a page
///   reads and writes as `overflow` stays its own. They also come before a
///   cascade layer of the page's own. They wait for the parser, as it drops an
///   attribute of a late `<html>` or `<body>` tag that the element has already.
///   An `!important` that a script of the page sets there after the last look
///   lets the user scroll. Engines older than Chromium 135 and Safari 26 do not
///   know the two: there the body has the attribute.
const HOLD_ON: &str = r"function (hold, scrolls) {
  const undo = [];
  // Windows runs this before the parser begins.
  if (document.documentElement) hold(scrolls, more);
  else when(document, () => document.documentElement, () => hold(scrolls, more));

  // By the children of one node: to watch all that the parser adds costs much more.
  function when(parent, there, then) {
    new MutationObserver((_, observer) => {
      if (!there()) return;
      observer.disconnect();
      then();
    }).observe(parent, { childList: true });
  }

  // Undoes this before a look, and does it after one with what that found.
  function more(look, style, root, body, value) {
    while (undo.length) undo.pop()();
    if (!look) return;
    // The page's policy refuses it.
    if (!style.sheet) adopt(style.textContent);
    if (document.readyState === 'loading') {
      if (!body) when(root, () => document.body, look);
      return;
    }
    if ('overflowInline' in (root.style || {})) {
      for (const side of ['overflow-inline', 'overflow-block']) {
        set(root, side, 'hidden');
        if (value) set(body, side, value);
      }
    } else if (value) {
      body.setAttribute('nsh-overflow', value);
    }
  }

  function adopt(rules) {
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(rules);
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
    undo.push(() => {
      document.adoptedStyleSheets = document.adoptedStyleSheets.filter((other) => other !== sheet);
    });
  }

  function set(element, side, value) {
    const { style } = element;
    // One that the page sets stays: the sheet holds it.
    if (style.getPropertyValue(side)) return;
    style.setProperty(side, value, 'important');
    undo.push(() => {
      if (style.getPropertyValue(side) === value) style.removeProperty(side);
    });
  }
}";
