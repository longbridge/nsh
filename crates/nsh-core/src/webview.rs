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
/// is parsed, and when its style sheets have loaded. It doesn't follow later
/// changes.
///
/// A host may run it again at any time. A page that was told the same before
/// does nothing, unless it has come further without hearing of it: with its
/// scripts off a page calls no listener.
///
/// Chromium goes through the whole page when a sheet comes, goes or changes. So
/// there is one, whose rules fit most pages and stay as they are: a look turns
/// them by an attribute of the two elements. They weigh nine ids, so their
/// `!important` comes before those in the page's sheets; it is an id with a
/// space, which no element may have.
///
/// A constructed sheet has the rules, as no policy of the page refuses it. But a
/// page can drop it, by setting its `adoptedStyleSheets` anew. So once the page
/// is parsed, the `style` attributes of both elements hold it too; these also
/// come before a layer of the page's own. They get `overflow-inline` and
/// `overflow-block`, which hardly any page sets there itself: what a page reads
/// and writes as `overflow` stays its own. They wait for the parser: it drops an
/// attribute of a late `<html>` or `<body>` tag that the element has already. An
/// `!important` that a script of the page sets there after the last look lets
/// the user scroll.
///
/// Engines older than Chromium 135 and Safari 26 do not know these two. There a
/// `<style>` element has the rules, which such a page leaves alone, and the
/// constructed sheet only if the page's policy refuses the element. It is an SVG
/// one, which styles the whole page too: Chromium gives an HTML `<style>` a
/// `load` event, in a task of its own that the page's `load` waits for.
///
/// Android 8 came with Chromium 58: the script keeps to the syntax it knows, and
/// the rules are in no cascade layer.
#[doc(hidden)]
pub fn scroll_script(scrolls: bool) -> String {
    format!("({SCROLL_SCRIPT})({scrolls});")
}

const SCROLL_SCRIPT: &str = r"function (scrolls) {
  // By a symbol, as a form of the page may have any name.
  const key = Symbol.for('nsh.noScroll');
  const hold = document[key] = document[key] || { scrolls: true, sides: [] };
  // It looks once in each state, by itself or, without scripts of its own, as the host runs this.
  if (hold.scrolls === scrolls && (scrolls || hold.state === document.readyState)) return;
  hold.scrolls = scrolls;
  hold.state = document.readyState;
  const most = ':not(#no\\ id)'.repeat(9);
  const rules = `
    html${most}:not([nsh-overflow]) { overflow: hidden !important; }
    body${most}:not([nsh-overflow]) { overflow: visible !important; }
    body${most}[nsh-overflow=hidden] { overflow: hidden !important; }`;
  const put = (logical) => {
    if (!logical && !hold.sheet) {
      if (!hold.element) {
        // The page's `load` would wait for that of an HTML one.
        hold.element = document.createElementNS('http://www.w3.org/2000/svg', 'style');
        hold.element.textContent = rules;
      }
      const element = hold.element;
      if (!element.isConnected) document.documentElement.appendChild(element);
      if (element.sheet || !document.adoptedStyleSheets) return;
      // The page's policy refuses it, or it is no `<style>` in a document of another kind.
      element.remove();
    }
    if (!hold.sheet) {
      hold.sheet = new CSSStyleSheet();
      hold.sheet.replaceSync(rules);
    }
    const sheets = document.adoptedStyleSheets;
    if (!sheets.includes(hold.sheet)) document.adoptedStyleSheets = [...sheets, hold.sheet];
  };
  const take = () => {
    const { element, sheet } = hold;
    if (element) element.remove();
    if (sheet) document.adoptedStyleSheets = document.adoptedStyleSheets.filter((other) => other !== sheet);
    if (document.body) document.body.removeAttribute('nsh-overflow');
  };
  const set = (element, side, value) => {
    const style = element.style;
    // One that the page sets stays: the sheet holds it.
    if (style.getPropertyValue(side)) return;
    style.setProperty(side, value, 'important');
    hold.sides.push([style, side, value]);
  };
  // The style that an element has without the rules.
  const own = (element) => {
    element.setAttribute('nsh-overflow', 'own');
    return getComputedStyle(element);
  };
  const look = () => {
    const root = document.documentElement, body = document.body;
    hold.state = document.readyState;
    for (const [style, side, value] of hold.sides.splice(0)) {
      if (style.getPropertyValue(side) === value) style.removeProperty(side);
    }
    if (hold.scrolls) return take();
    // Whether the engine knows `overflow-inline` and `overflow-block`.
    const logical = 'overflowInline' in (root.style || {});
    put(logical);
    let [x, y, inline, block] = ['visible', 'visible', 'visible', 'visible'];
    if (body) {
      const styles = [own(body)];
      if (styles[0].overflow !== 'visible') {
        styles.push(own(root));
        // Whether the viewport takes the body's.
        const taken = styles[1].overflow === 'visible'
          && styles.every(({ contain, containerType = 'normal', contentVisibility = 'visible' }) =>
            contain === 'none' && containerType === 'normal' && contentVisibility === 'visible');
        if (!taken) {
          [x, y, inline, block] = ['overflowX', 'overflowY', 'overflowInline', 'overflowBlock']
            .map((side) => (styles[0][side] || '').replace(/auto|scroll/, 'hidden'));
        }
        root.removeAttribute('nsh-overflow');
      }
      // Without the attribute it gets `visible`; with `clip` it keeps its own.
      if (x === 'hidden') body.setAttribute('nsh-overflow', 'hidden');
      else if (x === 'visible' && y === 'visible') body.removeAttribute('nsh-overflow');
    }
    if (logical && document.readyState !== 'loading') {
      set(root, 'overflow-inline', 'hidden');
      set(root, 'overflow-block', 'hidden');
      if (body) {
        set(body, 'overflow-inline', inline);
        set(body, 'overflow-block', block);
      }
    }
  };
  // One listener, though the script runs at each change of `scrollable`.
  document.removeEventListener('readystatechange', hold.look);
  document.addEventListener('readystatechange', hold.look = look);
  // A document of another kind than HTML may have no body.
  if (document.body || document.readyState !== 'loading') return look();
  // The body is a child of the root: to watch all that the parser adds costs much more.
  const wait = (_, observer) => {
    if (!document.body) return observer.observe(document.documentElement || document, { childList: true });
    observer.disconnect();
    look();
  };
  wait(null, new MutationObserver(wait));
}";
