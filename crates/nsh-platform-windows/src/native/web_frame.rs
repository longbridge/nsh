//! Which frame of a WebView2 page asks for the camera or the microphone, as
//! `nsh_platform_apple::web_frame` answers it for a `WKWebView`.
//!
//! WebView2 names the page's origin in every `PermissionRequested`, also
//! when an `<iframe>` of another site asks, and the event names no frame. So
//! every frame is listened to on its own ([`watch`]), from the page's down
//! to the innermost: a frame hears its own request before the page does, and
//! answers it from the document it shows.
//!
//! WebView2 also keeps an answer in the browser profile unless told not to
//! ([`answer`]), and a kept one lets every frame of the page's origin
//! capture without asking anyone, in later runs too.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::Rc,
};

use nsh_core::access::WebMedia;
use webview2_com::{
    FrameChildFrameCreatedEventHandler, FrameContentLoadingEventHandler, FrameCreatedEventHandler,
    FrameNavigationStartingEventHandler, FramePermissionRequestedEventHandler,
    GetNonDefaultPermissionSettingsCompletedHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_KIND_CAMERA,
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, COREWEBVIEW2_PERMISSION_STATE_ALLOW,
        COREWEBVIEW2_PERMISSION_STATE_DEFAULT, COREWEBVIEW2_PERMISSION_STATE_DENY, ICoreWebView2,
        ICoreWebView2_4, ICoreWebView2_13, ICoreWebView2Frame, ICoreWebView2Frame2,
        ICoreWebView2Frame3, ICoreWebView2Frame7, ICoreWebView2PermissionRequestedEventArgs,
        ICoreWebView2PermissionRequestedEventArgs3, ICoreWebView2PermissionSettingCollectionView,
        ICoreWebView2Profile4,
    },
    SetPermissionStateCompletedHandler, take_pwstr,
};
use windows::core::{HSTRING, Interface, PWSTR, Result};

/// Whether a frame that asks for a medium gets it.
type Decide = Rc<dyn Fn(WebMedia, &Frame) -> bool>;

/// The document a frame shows.
#[derive(Debug, Default, PartialEq)]
enum Document {
    /// The empty one it was made with, or the first `about:blank` in it:
    /// its parent's.
    #[default]
    Initial,
    /// The one at a URL.
    At(String),
    /// Not known: it captures nothing.
    Unknown,
}

/// A frame of the page.
#[derive(Default)]
pub(super) struct Frame {
    /// The frame around it; `None` in the page itself.
    parent: Option<Rc<Frame>>,
    document: RefCell<Document>,
    /// The navigation under way, and where it goes.
    pending: RefCell<Option<(u64, String)>>,
}

impl Frame {
    fn new(parent: Option<Rc<Frame>>) -> Rc<Frame> {
        Rc::new(Frame {
            parent,
            ..Frame::default()
        })
    }

    /// Navigation `id` goes to `url` (again, after a redirect).
    fn starts(&self, id: u64, url: String) {
        *self.pending.borrow_mut() = Some((id, url));
    }

    /// Navigation `id` put its document in the frame.
    fn loads(&self, id: u64) {
        let url = self
            .pending
            .borrow_mut()
            .take_if(|pending| pending.0 == id)
            .map(|(_, url)| url);
        let mut document = self.document.borrow_mut();
        *document = match url {
            // Only what is around the frame can have put it there. A later
            // one may also come from the document it replaces, which it then
            // belongs to.
            Some(url) if url == "about:blank" && *document == Document::Initial => {
                Document::Initial
            }
            Some(url) if url == "about:blank" => Document::Unknown,
            Some(url) => Document::At(url),
            None => Document::Unknown,
        };
    }

    /// Whether the frame's document may capture, where `allows` says so of a
    /// URL. A document without an origin of its own has that of a frame
    /// around it, so none of those may be one that captures nothing.
    pub(super) fn captures(&self, allows: &dyn Fn(&str) -> bool) -> bool {
        let mut inherits = false;
        let mut at = Some(self);
        while let Some(frame) = at {
            match &*frame.document.borrow() {
                Document::At(url) if url != "about:srcdoc" => {
                    if !allows(url) {
                        return false;
                    }
                    if !inherits {
                        return true;
                    }
                }
                Document::At(_) | Document::Initial => inherits = true,
                Document::Unknown => return false,
            }
            at = frame.parent.as_deref();
        }
        true
    }

    /// The document's URL, for messages.
    pub(super) fn url(&self) -> String {
        match &*self.document.borrow() {
            Document::At(url) => url.clone(),
            Document::Initial => "about:blank".to_owned(),
            Document::Unknown => "an unknown document".to_owned(),
        }
    }
}

/// Has `decide` answer what the frames of `webview`'s pages ask to capture.
/// Once the result is false, one of them asks as the page does (a runtime
/// that does not say which frame asks): then the page may not capture either.
pub(super) fn watch(webview: &ICoreWebView2, decide: Decide) -> Result<Rc<Cell<bool>>> {
    let watched = Rc::new(Cell::new(true));
    let created = {
        let watched = watched.clone();
        FrameCreatedEventHandler::create(Box::new(move |_, args| {
            let heard = args.map_or(Ok(()), |args| {
                // SAFETY: a WebView2 call on the live event.
                listen(&unsafe { args.Frame()? }, None, &decide)
            });
            if let Err(err) = &heard {
                log::warn!(
                    "web view: this WebView2 runtime cannot tell which frame captures: {err}"
                );
                watched.set(false);
            }
            heard
        }))
    };
    // SAFETY: a WebView2 call on the live web view.
    unsafe {
        webview
            .cast::<ICoreWebView2_4>()?
            .add_FrameCreated(&created, &mut 0)?;
    }
    Ok(watched)
}

fn listen(frame: &ICoreWebView2Frame, parent: Option<Rc<Frame>>, decide: &Decide) -> Result<()> {
    let state = Frame::new(parent);
    // Until what it shows is followed.
    *state.document.borrow_mut() = Document::Unknown;
    let asked = {
        let (state, decide) = (state.clone(), decide.clone());
        FramePermissionRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let Some(media) = media(&args.cast()?)? else {
                return Ok(());
            };
            // SAFETY: a WebView2 call on the live event. The frames around
            // this one, and the page, do not hear it.
            unsafe { args.SetHandled(true)? };
            answer(&args.cast()?, decide(media, &state))
        }))
    };
    let starting = {
        let state = state.clone();
        FrameNavigationStartingEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let (mut id, mut url) = (0, PWSTR::null());
            // SAFETY: WebView2 calls on the live event; the string is taken
            // over.
            let url = unsafe {
                args.NavigationId(&mut id)?;
                args.Uri(&mut url)?;
                take_pwstr(url)
            };
            state.starts(id, url);
            Ok(())
        }))
    };
    let loading = {
        let state = state.clone();
        FrameContentLoadingEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut id = 0;
            // SAFETY: a WebView2 call on the live event.
            unsafe { args.NavigationId(&mut id)? };
            state.loads(id);
            Ok(())
        }))
    };
    let created = {
        let (state, decide) = (state.clone(), decide.clone());
        FrameChildFrameCreatedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            // SAFETY: as above.
            listen(&unsafe { args.Frame()? }, Some(state.clone()), &decide)
        }))
    };
    // SAFETY: WebView2 calls on the live frame, which drops the handlers when
    // it goes.
    unsafe {
        frame
            .cast::<ICoreWebView2Frame3>()?
            .add_PermissionRequested(&asked, &mut 0)?;
        // A runtime without it has a frame answer for those in it, which it
        // does not know: none captures.
        let Ok(nesting) = frame.cast::<ICoreWebView2Frame7>() else {
            return Ok(());
        };
        nesting.add_FrameCreated(&created, &mut 0)?;
        let navigating: ICoreWebView2Frame2 = frame.cast()?;
        navigating.add_NavigationStarting(&starting, &mut 0)?;
        navigating.add_ContentLoading(&loading, &mut 0)?;
    }
    *state.document.borrow_mut() = Document::Initial;
    Ok(())
}

/// The medium a permission is asked for; `None` for any other permission,
/// which keeps WebView2's own handling.
pub(super) fn media(args: &ICoreWebView2PermissionRequestedEventArgs) -> Result<Option<WebMedia>> {
    let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
    // SAFETY: a WebView2 call on the live event.
    unsafe { args.PermissionKind(&mut kind)? };
    Ok(media_of(kind))
}

fn media_of(kind: COREWEBVIEW2_PERMISSION_KIND) -> Option<WebMedia> {
    match kind {
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE => Some(WebMedia::Microphone),
        COREWEBVIEW2_PERMISSION_KIND_CAMERA => Some(WebMedia::Camera),
        _ => None,
    }
}

/// Answers this request alone: the next one asks again. A runtime that would
/// keep a grant, for the page's frames too, grants none.
pub(super) fn answer(
    args: &ICoreWebView2PermissionRequestedEventArgs,
    granted: bool,
) -> Result<()> {
    // SAFETY: WebView2 calls on the live event.
    unsafe {
        let once = args
            .cast::<ICoreWebView2PermissionRequestedEventArgs3>()
            .and_then(|args| args.SetSavesInProfile(false));
        if let (true, Err(err)) = (granted, &once) {
            log::warn!("web view: this WebView2 runtime cannot grant a capture once: {err}");
        }
        args.SetState(if granted && once.is_ok() {
            COREWEBVIEW2_PERMISSION_STATE_ALLOW
        } else {
            COREWEBVIEW2_PERMISSION_STATE_DENY
        })
    }
}

/// Forgets what the profile at `folder`, which `webview` uses, keeps about
/// the camera and the microphone, once a process: NSH 0.11 and earlier had it
/// keep each answer. `done` runs once they are gone (or stay): one that goes
/// while a page asks can leave its request without an answer.
pub(super) fn forget_saved(
    webview: &ICoreWebView2,
    folder: String,
    done: impl FnOnce() + 'static,
) -> Result<()> {
    let done = Rc::new(Done(Some(Box::new(done))));
    thread_local!(static FORGOTTEN: RefCell<HashSet<String>> = RefCell::default());
    if !FORGOTTEN.with_borrow_mut(|folders| folders.insert(folder)) {
        return Ok(());
    }
    // SAFETY: WebView2 calls on the live web view and what it returns.
    unsafe {
        let profile: ICoreWebView2Profile4 =
            webview.cast::<ICoreWebView2_13>()?.Profile()?.cast()?;
        let of = profile.clone();
        let saved = GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(
            move |result, settings| {
                result?;
                settings.map_or(Ok(()), |settings| forget(&of, &settings, &done))
            },
        ));
        profile.GetNonDefaultPermissionSettings(&saved)
    }
}

/// Runs its function when the last request that holds it has ended, answered
/// or not.
struct Done(Option<Box<dyn FnOnce()>>);

impl Drop for Done {
    fn drop(&mut self) {
        if let Some(done) = self.0.take() {
            done();
        }
    }
}

/// # Safety
///
/// `profile` and `settings` are live, on their thread.
unsafe fn forget(
    profile: &ICoreWebView2Profile4,
    settings: &ICoreWebView2PermissionSettingCollectionView,
    done: &Rc<Done>,
) -> Result<()> {
    // SAFETY: the caller's.
    unsafe {
        let mut count = 0;
        settings.Count(&mut count)?;
        for index in 0..count {
            let setting = settings.GetValueAtIndex(index)?;
            let (mut kind, mut origin) = (COREWEBVIEW2_PERMISSION_KIND::default(), PWSTR::null());
            setting.PermissionKind(&mut kind)?;
            if media_of(kind).is_none() {
                continue;
            }
            setting.PermissionOrigin(&mut origin)?;
            let done = done.clone();
            profile.SetPermissionState(
                kind,
                &HSTRING::from(take_pwstr(origin)),
                COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
                &SetPermissionStateCompletedHandler::create(Box::new(move |result| {
                    drop(done);
                    result
                })),
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(frame: &Frame, id: u64, url: &str) {
        frame.starts(id, url.to_owned());
        frame.loads(id);
    }

    fn own(frame: &Frame) -> bool {
        frame.captures(&|url| url.starts_with("https://own.test/"))
    }

    #[test]
    fn a_frame_captures_by_its_own_document() {
        let frame = Frame::new(None);
        // Before anything loads it is the page's, also while a page is
        // under way.
        frame.starts(1, "https://third.test/".to_owned());
        assert!(own(&frame));
        frame.loads(1);
        assert!(!own(&frame));
        // One it is only on its way to does not count, nor does one that
        // another navigation overtook.
        frame.starts(2, "https://own.test/".to_owned());
        assert!(!own(&frame));
        frame.starts(3, "https://third.test/2".to_owned());
        frame.loads(2);
        assert!(!own(&frame));
        // A redirect goes elsewhere under the same id.
        frame.starts(4, "https://own.test/".to_owned());
        frame.starts(4, "https://third.test/".to_owned());
        frame.loads(4);
        assert!(!own(&frame));
        show(&frame, 5, "https://own.test/call");
        assert!(own(&frame));
    }

    #[test]
    fn a_document_without_an_origin_has_its_parents() {
        for (url, page) in [
            ("about:blank", true),
            ("about:srcdoc", true),
            ("data:,x", false),
        ] {
            let frame = Frame::new(None);
            show(&frame, 1, url);
            assert_eq!(own(&frame), page, "{url}");
            for (around, captures) in [("https://own.test/", page), ("https://third.test/", false)]
            {
                let parent = Frame::new(None);
                show(&parent, 1, around);
                let frame = Frame::new(Some(parent.clone()));
                show(&frame, 2, url);
                assert_eq!(own(&frame), captures, "{url} in {around}");
                let inner = Frame::new(Some(frame));
                assert_eq!(own(&inner), captures, "in {url} in {around}");
            }
        }
        // A third party's frame that blanks itself is still the third
        // party's: another of its frames can run scripts in it.
        let frame = Frame::new(None);
        show(&frame, 1, "https://third.test/");
        show(&frame, 2, "about:blank");
        assert!(!own(&frame));
        // The page's own document in a third party's frame is the page's.
        let inner = Frame::new(Some(frame));
        show(&inner, 3, "https://own.test/");
        assert!(own(&inner));
    }
}
