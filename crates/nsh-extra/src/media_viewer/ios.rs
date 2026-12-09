//! The viewer on iOS: Quick Look's `QLPreviewController`, presented over
//! the surface's top controller (`nsh_platform_ios::presenting_controller`)
//! on the main thread. Its data source and delegate is one object of this
//! module's (`PreviewSource`), which hands Quick Look the files as file
//! URLs and answers the viewer once the user dismisses it. The controller
//! holds its data source weakly, so the shown source is kept until then.

use std::cell::RefCell;

use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_ui_kit::UIViewController;
use tokio::sync::oneshot;

use super::{ViewerError, ViewerRequest};

#[link(name = "QuickLook", kind = "framework")]
unsafe extern "C" {}

type Answer = oneshot::Sender<Result<(), ViewerError>>;

pub(crate) struct SourceIvars {
    /// The files' paths.
    files: Vec<String>,
    /// Answered once, when the user dismisses the viewer.
    answer: RefCell<Option<Answer>>,
}

define_class!(
    /// The data source and delegate of one viewer.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SourceIvars]
    pub(crate) struct PreviewSource;

    unsafe impl NSObjectProtocol for PreviewSource {}

    impl PreviewSource {
        #[unsafe(method(numberOfPreviewItemsInPreviewController:))]
        fn count(&self, _controller: &AnyObject) -> isize {
            self.ivars().files.len() as isize
        }

        #[unsafe(method_id(previewController:previewItemAtIndex:))]
        fn item(&self, _controller: &AnyObject, index: isize) -> Option<Retained<NSURL>> {
            self.url(index)
        }

        #[unsafe(method(previewControllerDidDismiss:))]
        fn did_dismiss(&self, _controller: &AnyObject) {
            self.finish(Ok(()));
        }
    }
);

impl PreviewSource {
    fn new(mtm: MainThreadMarker, files: Vec<String>, answer: Answer) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SourceIvars {
            files,
            answer: RefCell::new(Some(answer)),
        });
        // SAFETY: `NSObject`'s designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    /// The file URL of the file at `index`.
    fn url(&self, index: isize) -> Option<Retained<NSURL>> {
        let path = self.ivars().files.get(usize::try_from(index).ok()?)?;
        Some(NSURL::fileURLWithPath(&NSString::from_str(path)))
    }

    /// Answers the viewer once and lets the source go.
    fn finish(&self, result: Result<(), ViewerError>) {
        if let Some(answer) = self.ivars().answer.borrow_mut().take() {
            let _ = answer.send(result);
        }
        SHOWN.with_borrow_mut(|shown| shown.take());
    }
}

thread_local! {
    /// The source of the viewer shown (main thread).
    static SHOWN: RefCell<Option<Retained<PreviewSource>>> = const { RefCell::new(None) };
}

fn controller_class() -> Option<&'static AnyClass> {
    AnyClass::get(c"QLPreviewController")
}

pub(super) async fn available() -> bool {
    controller_class().is_some()
}

pub(super) async fn show(request: ViewerRequest) -> Result<(), ViewerError> {
    let (answer, answered) = oneshot::channel();
    let files: Vec<String> = request
        .files
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let index = request.index;
    let shown = nsh_core::element::run_on_main_thread(move || present(files, index, answer)).await;
    match shown {
        Ok(Ok(())) => {}
        Ok(Err(error)) => return Err(error),
        Err(error) => {
            return Err(ViewerError::failed(format!(
                "media viewer: the viewer cannot be shown: {error}"
            )));
        }
    }
    answered
        .await
        .unwrap_or_else(|_| Err(ViewerError::failed("media viewer: the viewer went away")))
}

/// Presents a viewer of `files` at `index` over the surface. Main thread.
fn present(files: Vec<String>, index: usize, answer: Answer) -> Result<(), ViewerError> {
    let mtm = MainThreadMarker::new().expect("the viewer is presented on the main thread");
    if SHOWN.with_borrow(Option::is_some) {
        return Err(ViewerError::failed("media viewer: a viewer already shows"));
    }
    let class = controller_class()
        .ok_or_else(|| ViewerError::unavailable("media viewer: Quick Look is missing"))?;
    let top: Retained<UIViewController> = nsh_platform_ios::presenting_controller(mtm)
        .ok_or_else(|| ViewerError::failed("media viewer: there is no window to show it over"))?;
    let source = PreviewSource::new(mtm, files, answer);
    // SAFETY: Quick Look's documented initializer and properties; the
    // source answers the data source's and the delegate's methods, and is
    // kept in `SHOWN` while the controller holds it weakly.
    let controller: Retained<UIViewController> = unsafe {
        let controller: Retained<UIViewController> = msg_send![class, new];
        let _: () = msg_send![&controller, setDataSource: &*source];
        let _: () = msg_send![&controller, setDelegate: &*source];
        let _: () = msg_send![&controller, setCurrentPreviewItemIndex: index as isize];
        controller
    };
    SHOWN.with_borrow_mut(|shown| *shown = Some(source));
    top.presentViewController_animated_completion(&controller, true, None);
    Ok(())
}
