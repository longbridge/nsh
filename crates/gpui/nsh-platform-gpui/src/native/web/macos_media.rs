//! What a page's `getUserMedia` gets on macOS: what the app's
//! `webview.media` capability grants, as in NSH's own macOS backend. wry's
//! `WKUIDelegate` grants every request, so [`UiDelegate`] stands before it
//! and answers those itself; every other call goes on to wry's.

use nsh_core::access::WebMedia;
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

        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn media_capture(
            &self,
            _web: &AnyObject,
            _origin: &AnyObject,
            _frame: &AnyObject,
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
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(UiIvars { next, allows });
        // SAFETY: `NSObject`'s initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// Answers the capture requests of `web` (a `WKWebView` wry just made) with
/// `allows`, for as long as the delegate returned is kept.
pub(super) fn answer(
    mtm: MainThreadMarker,
    web: &AnyObject,
    allows: impl Fn(WebMedia) -> bool + 'static,
) -> Retained<UiDelegate> {
    // SAFETY: WebKit's documented `WKWebView.UIDelegate`, on the main thread;
    // the web view holds it weakly.
    unsafe {
        let next: Option<Retained<AnyObject>> = msg_send![web, UIDelegate];
        let delegate = UiDelegate::new(mtm, next, Box::new(allows));
        let _: () = msg_send![web, setUIDelegate: &*delegate];
        delegate
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use objc2::sel;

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
            let ask = |kind: isize| {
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
                    requestMediaCapturePermissionForOrigin: &*any,
                    initiatedByFrame: &*any,
                    r#type: kind,
                    decisionHandler: &*decide
                ];
                answers.take()
            };
            assert_eq!([ask(0), ask(1), ask(2)], [[1], [1], [1]]);
            let delegate = answer(mtm, &web, |media| media == WebMedia::Microphone);
            assert_eq!([ask(0), ask(1), ask(2)], [[2], [1], [2]]);

            // The rest is still wry's.
            assert!(delegate.respondsToSelector(sel!(nshTestOpenPanel)));
            assert!(!delegate.respondsToSelector(sel!(nshTestNoSuchMethod)));
            let answered: isize = msg_send![&*delegate, nshTestOpenPanel];
            assert_eq!(answered, 42);
        }
    }
}
