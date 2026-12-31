//! What a page's `getUserMedia` gets on macOS: what the app's
//! `webview.media` capability grants, and a frame of another origin only where
//! the web view may show it, as in NSH's own macOS backend. wry's
//! `WKUIDelegate` grants every request, so [`UiDelegate`] stands before it
//! and answers those itself; every other call goes on to wry's.

use nsh_core::access::WebMedia;
use nsh_platform_apple::web_frame;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, Sel},
};

pub(super) struct UiIvars {
    /// wry's delegate, which stays wry's to keep: WebKit holds it weakly.
    next: Option<Retained<AnyObject>>,
    /// Whether the app is granted a capture now.
    allows: Box<dyn Fn(WebMedia) -> bool>,
    /// Whether the web view may show an origin now.
    shows: Box<dyn Fn(&str) -> bool>,
}

define_class!(
    /// A web view's `WKUIDelegate`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = UiIvars]
    #[name = "NshGpuiWebUiDelegate"]
    pub(super) struct UiDelegate;

    unsafe impl NSObjectProtocol for UiDelegate {}

    impl UiDelegate {
        #[unsafe(method(respondsToSelector:))]
        fn responds(&self, selector: Sel) -> bool {
            // SAFETY: `NSObject`'s documented method, on live objects.
            unsafe {
                let own: bool = msg_send![super(self), respondsToSelector: selector];
                own || self
                    .ivars()
                    .next
                    .as_ref()
                    .is_some_and(|next| msg_send![&**next, respondsToSelector: selector])
            }
        }

        #[unsafe(method(forwardingTargetForSelector:))]
        fn forward(&self, _selector: Sel) -> *mut AnyObject {
            // The delegate lives as long as `self`, which WebKit is calling.
            self.ivars()
                .next
                .as_ref()
                .map_or(std::ptr::null_mut(), |next| {
                    Retained::as_ptr(next).cast_mut()
                })
        }

        /// WebKit's origin is the page's, also when a frame asks.
        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn media_capture(
            &self,
            _web: &AnyObject,
            page: &AnyObject,
            frame: &AnyObject,
            kind: isize,
            decide: &block2::Block<dyn Fn(isize)>,
        ) {
            // WKMediaCaptureTypeCamera = 0, Microphone = 1, CameraAndMicrophone = 2.
            let wanted: &[WebMedia] = match kind {
                0 => &[WebMedia::Camera],
                1 => &[WebMedia::Microphone],
                _ => &[WebMedia::Camera, WebMedia::Microphone],
            };
            let granted = wanted.iter().all(|m| (self.ivars().allows)(*m));
            if !granted {
                log::warn!(target: "js", "web view media capture is not granted: add it to capabilities.webview.media");
            }
            let granted = granted && web_frame::may_capture(page, frame, &self.ivars().shows);
            // WKPermissionDecisionGrant = 1, Deny = 2.
            decide.call((if granted { 1 } else { 2 },));
        }
    }
);

impl UiDelegate {
    fn new(
        mtm: MainThreadMarker,
        next: Option<Retained<AnyObject>>,
        allows: Box<dyn Fn(WebMedia) -> bool>,
        shows: Box<dyn Fn(&str) -> bool>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(UiIvars {
            next,
            allows,
            shows,
        });
        // SAFETY: `NSObject`'s initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// Answers the capture requests of `web` (a `WKWebView` wry just made) with
/// `allows`, and those of a frame of another origin than the page's with
/// `shows` too, for as long as the delegate returned is kept.
pub(super) fn answer(
    mtm: MainThreadMarker,
    web: &AnyObject,
    allows: impl Fn(WebMedia) -> bool + 'static,
    shows: impl Fn(&str) -> bool + 'static,
) -> Retained<UiDelegate> {
    // SAFETY: WebKit's documented `WKWebView.UIDelegate`, on the main thread;
    // the web view holds it weakly.
    unsafe {
        let next: Option<Retained<AnyObject>> = msg_send![web, UIDelegate];
        let delegate = UiDelegate::new(mtm, next, Box::new(allows), Box::new(shows));
        let _: () = msg_send![web, setUIDelegate: &*delegate];
        delegate
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use objc2::sel;
    use objc2_foundation::NSString;

    use super::*;

    define_class!(
        /// Stands for wry's delegate: grants every capture and has a method
        /// of its own.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "NshGpuiTestWryDelegate"]
        struct WryDelegate;

        impl WryDelegate {
            #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
            fn media_capture(
                &self,
                _web: &AnyObject,
                _origin: &AnyObject,
                _frame: &AnyObject,
                _kind: isize,
                decide: &block2::Block<dyn Fn(isize)>,
            ) {
                decide.call((1,));
            }

            #[unsafe(method(nshTestOpenPanel))]
            fn open_panel(&self) -> isize {
                42
            }
        }
    );

    define_class!(
        /// Stands for the `WKWebView`.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = RefCell<Option<Retained<AnyObject>>>]
        #[name = "NshGpuiTestWebView"]
        struct Web;

        impl Web {
            #[unsafe(method(UIDelegate))]
            fn delegate(&self) -> *mut AnyObject {
                self.ivars()
                    .borrow()
                    .as_ref()
                    .map_or(std::ptr::null_mut(), |d| Retained::as_ptr(d).cast_mut())
            }

            #[unsafe(method(setUIDelegate:))]
            fn set_delegate(&self, delegate: Option<&AnyObject>) {
                *self.ivars().borrow_mut() = delegate.map(objc2::Message::retain);
            }
        }
    );

    struct FrameIvars {
        main: bool,
        origin: [&'static str; 2],
    }

    define_class!(
        /// Stands for a `WKFrameInfo` and, as its own `securityOrigin`, for a
        /// `WKSecurityOrigin`.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = FrameIvars]
        #[name = "NshGpuiTestFrame"]
        struct Frame;

        impl Frame {
            #[unsafe(method(isMainFrame))]
            fn is_main(&self) -> bool {
                self.ivars().main
            }

            #[unsafe(method(securityOrigin))]
            fn security_origin(&self) -> *const AnyObject {
                std::ptr::from_ref(self).cast()
            }

            #[unsafe(method_id(protocol))]
            fn protocol(&self) -> Retained<NSString> {
                NSString::from_str(self.ivars().origin[0])
            }

            #[unsafe(method_id(host))]
            fn host(&self) -> Retained<NSString> {
                NSString::from_str(self.ivars().origin[1])
            }

            #[unsafe(method(port))]
            fn port(&self) -> isize {
                0
            }
        }
    );

    /// A frame at `scheme://host`, the page itself when `main`.
    fn frame(mtm: MainThreadMarker, main: bool, origin: [&'static str; 2]) -> Retained<Frame> {
        let this = Frame::alloc(mtm).set_ivars(FrameIvars { main, origin });
        // SAFETY: `NSObject`'s initializer.
        unsafe { msg_send![super(this), init] }
    }

    #[test]
    fn a_page_captures_only_what_the_app_is_granted() {
        // SAFETY: nothing here is bound to the main thread: plain objects
        // this test alone uses, on its own thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let web = Web::alloc(mtm).set_ivars(RefCell::default());
        // SAFETY: the initializers and methods of the classes above.
        unsafe {
            let web: Retained<Web> = msg_send![super(web), init];
            let wry: Retained<WryDelegate> =
                msg_send![super(WryDelegate::alloc(mtm).set_ivars(())), init];
            let _: () = msg_send![&web, setUIDelegate: &*wry];
            let page = frame(mtm, true, ["https", "page.example"]);
            let ask_from = |frame: &Frame, kind: isize| {
                let answers = Rc::new(RefCell::new(Vec::new()));
                let decide = block2::RcBlock::new({
                    let answers = answers.clone();
                    move |answer: isize| answers.borrow_mut().push(answer)
                });
                let delegate: Retained<AnyObject> = msg_send![&web, UIDelegate];
                let any = NSObject::new();
                let _: () = msg_send![
                    &delegate,
                    webView: &*any,
                    requestMediaCapturePermissionForOrigin: &*page,
                    initiatedByFrame: frame,
                    type: kind,
                    decisionHandler: &*decide
                ];
                answers.take()
            };
            let ask = |kind: isize| ask_from(&page, kind);
            assert_eq!([ask(0), ask(1), ask(2)], [[1], [1], [1]]);
            let delegate = answer(
                mtm,
                &web,
                |media| media == WebMedia::Microphone,
                |origin| origin == "https://listed.example",
            );
            assert_eq!([ask(0), ask(1), ask(2)], [[2], [1], [2]]);

            // A frame captures at the page's origin or one the web view may
            // show, and nothing the app is not granted. A sandboxed one has
            // no origin.
            for (origin, microphone) in [
                (["https", "page.example"], 1),
                (["https", "listed.example"], 1),
                (["https", "other.example"], 2),
                (["http", "page.example"], 2),
                (["", ""], 2),
            ] {
                let frame = frame(mtm, false, origin);
                let asked = [0, 1, 2].map(|kind| ask_from(&frame, kind));
                assert_eq!(asked, [[2], [microphone], [2]], "{origin:?}");
            }

            // The rest is still wry's.
            assert!(delegate.respondsToSelector(sel!(nshTestOpenPanel)));
            assert!(!delegate.respondsToSelector(sel!(nshTestNoSuchMethod)));
            let answered: isize = msg_send![&*delegate, nshTestOpenPanel];
            assert_eq!(answered, 42);
        }
    }
}
