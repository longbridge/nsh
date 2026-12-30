//! `open_path`: a file of the app's own in Quick Look
//! (`QLPreviewController`), over the app, which iOS has in place of a file's
//! default app: it shows documents, images, media and text, names what it
//! cannot show, and hands the file to other apps from its share button.
//! QuickLook is loaded on first use (`dlopen`), as WebKit is.

use std::{cell::RefCell, path::Path, sync::OnceLock};

use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_ui_kit::{UIView, UIViewController};

fn quick_look() -> bool {
    static LOADED: OnceLock<bool> = OnceLock::new();
    *LOADED.get_or_init(|| {
        let path = c"/System/Library/Frameworks/QuickLook.framework/QuickLook";
        // SAFETY: loads a system framework; the handle is never closed.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY) };
        if handle.is_null() {
            log::error!("cannot load QuickLook");
        }
        !handle.is_null()
    })
}

thread_local! {
    /// The sources of the previews shown (a preview holds its data source
    /// and delegate weakly).
    static SHOWN: RefCell<Vec<Retained<Preview>>> = const { RefCell::new(Vec::new()) };
}

pub(crate) struct PreviewIvars {
    url: Retained<NSURL>,
}

define_class!(
    /// The data source and the delegate of one preview, of one file.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PreviewIvars]
    pub(crate) struct Preview;

    unsafe impl NSObjectProtocol for Preview {}

    impl Preview {
        #[unsafe(method(numberOfPreviewItemsInPreviewController:))]
        fn count(&self, _controller: &AnyObject) -> isize {
            1
        }

        /// The file's URL, which QuickLook makes a `QLPreviewItem`.
        #[unsafe(method_id(previewController:previewItemAtIndex:))]
        fn item(&self, _controller: &AnyObject, _index: isize) -> Retained<NSURL> {
            self.ivars().url.clone()
        }

        #[unsafe(method(previewControllerDidDismiss:))]
        fn did_dismiss(&self, _controller: &AnyObject) {
            self.forget();
        }
    }
);

impl Preview {
    /// Its preview is closed, or was never shown.
    fn forget(&self) {
        let this: *const Self = self;
        SHOWN.with_borrow_mut(|shown| shown.retain(|p| !std::ptr::eq(&**p, this)));
    }
}

const NOT_SHOWN: &str = "the file preview cannot be shown";

/// Shows the file at `path` over `view`'s window. `answer` hears once: when
/// it shows, or why it does not.
pub(crate) fn open(path: &Path, view: &UIView, answer: impl FnOnce(Result<(), String>) + 'static) {
    let (preview, controller) = match make(path, MainThreadMarker::from(view)) {
        Ok(made) => made,
        Err(error) => return answer(Err(error)),
    };
    SHOWN.with_borrow_mut(|shown| shown.push(preview.clone()));
    crate::presenting::present_settled(view, controller, move |shown| {
        if shown {
            return answer(Ok(()));
        }
        log::warn!("{NOT_SHOWN}");
        preview.forget();
        answer(Err(NOT_SHOWN.to_owned()));
    });
}

/// The preview of the file at `path`, and its data source.
fn make(
    path: &Path,
    mtm: MainThreadMarker,
) -> Result<(Retained<Preview>, Retained<UIViewController>), String> {
    if !path.is_file() {
        return Err(format!("`{}` is no file", path.display()));
    }
    let class = quick_look()
        .then(|| AnyClass::get(c"QLPreviewController"))
        .flatten()
        .ok_or(NOT_SHOWN)?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let preview = Preview::alloc(mtm).set_ivars(PreviewIvars { url });
    // SAFETY: `NSObject`'s initializer.
    let preview: Retained<Preview> = unsafe { msg_send![super(preview), init] };
    // SAFETY: QuickLook's documented API, sent dynamically: a view
    // controller whose data source and delegate `Preview` implements.
    let controller: Retained<UIViewController> = unsafe {
        let controller: Retained<AnyObject> = msg_send![class, new];
        let () = msg_send![&controller, setDataSource: &*preview];
        let () = msg_send![&controller, setDelegate: &*preview];
        Retained::cast_unchecked(controller)
    };
    controller.setOverrideUserInterfaceStyle(crate::system::appearance());
    Ok((preview, controller))
}
