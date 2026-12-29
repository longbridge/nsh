//! The video picker on iOS: `PHPickerViewController` with the library's
//! videos, over the surface that asked. It runs out of the app's process and
//! hands over only what the user picks, so the app needs no access to the
//! library. The video comes in the most compatible representation (H.264
//! for HEVC, which the system converts once the user has picked), as
//! `Picker.pickImages` asks for images. The provider's file goes when its
//! handler returns: `nsh_platform_apple::picked_video` keeps a copy without
//! a name.
//!
//! One picker shows at a time, and every pick is answered once, also when
//! the picker cannot be shown or other code dismisses it.

use std::cell::{Cell, RefCell};

use nsh_core::{ROOT_ID, prelude::*};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyClass, AnyObject},
};
use objc2_foundation::{NSArray, NSObject, NSObjectProtocol};
use objc2_ui_kit::UIViewController;
use tokio::sync::oneshot;

use super::{
    PhotosError, PickedVideo,
    ios_picker::{COMPATIBLE, SentProvider, load_file},
};
use crate::ios_present::{WATCH_MS, later, present};

/// How many frames the picker has to show (10 seconds): UIKit presents it
/// once the process that draws it answers, which takes over a second in a
/// simulator.
const MAX_LOOKS: u32 = 600;

/// What the picker answered: the video's item, `None` when cancelled.
type Picked = Result<Option<SentProvider>, PhotosError>;

pub(super) async fn pick_video() -> Result<Option<PickedVideo>, PhotosError> {
    let (answer, picked) = oneshot::channel();
    run_on_main_thread(move || start(answer))
        .await
        .map_err(|error| PhotosError::failed(format!("the picker cannot be shown: {error}")))??;
    let provider = picked
        .await
        .map_err(|_| PhotosError::failed("the picker went away without an answer"))??;
    let Some(provider) = provider else {
        return Ok(None);
    };
    let (file, duration) = load_file(&provider, "public.movie", "video", |path, name| {
        nsh_platform_apple::picked_video::prepare(path, &name)
    })
    .await?;
    Ok(Some(PickedVideo::new(file, duration)))
}

nsh_core::pooled_thread_local! {
    /// The delegate of the picker shown (a picker holds its delegate
    /// weakly).
    static SHOWN: RefCell<Option<Retained<VideoDelegate>>> = const { RefCell::new(None) };
}

pub(crate) struct VideoIvars {
    answer: RefCell<Option<oneshot::Sender<Picked>>>,
    picker: Retained<UIViewController>,
    /// The picker is on its way to the screen (`ios_present`).
    waiting: Cell<bool>,
}

define_class!(
    /// The delegate of one video picker: hands what the user picked over.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = VideoIvars]
    pub(crate) struct VideoDelegate;

    unsafe impl NSObjectProtocol for VideoDelegate {}

    impl VideoDelegate {
        /// `PHPickerViewControllerDelegate`'s one method: no results when
        /// the user cancels.
        #[unsafe(method(picker:didFinishPicking:))]
        fn did_finish(&self, picker: &UIViewController, results: &NSArray<AnyObject>) {
            // The picker stays until it is dismissed.
            picker.dismissViewControllerAnimated_completion(true, None);
            self.finish(Ok(results.firstObject().map(|result| {
                // SAFETY: `PHPickerResult`'s documented property.
                SentProvider(unsafe { msg_send![&result, itemProvider] })
            })));
        }

        /// The sheet was swiped down.
        #[unsafe(method(presentationControllerDidDismiss:))]
        fn did_dismiss(&self, _controller: &AnyObject) {
            self.finish(Ok(None));
        }
    }
);

impl VideoDelegate {
    /// Answers the pick once and lets the delegate and its picker go.
    fn finish(&self, picked: Picked) {
        let Some(answer) = self.ivars().answer.take() else {
            return;
        };
        drop(answer.send(picked));
        // Dropped after the borrow, as it may be the last hold on `self`.
        drop(SHOWN.with_borrow_mut(Option::take));
    }

    /// Whether the picker shows, or is on its way to the screen.
    fn up(&self) -> bool {
        let ivars = self.ivars();
        ivars.waiting.get() || ivars.picker.presentingViewController().is_some()
    }

    /// Answers the pick of a picker that other code dismissed, which tells
    /// the delegate nothing.
    fn closed(&self) {
        self.finish(Err(PhotosError::failed(
            "the picker was closed without an answer",
        )));
    }
}

/// Answers the pick once its picker is gone without telling `delegate`.
fn watch(mtm: MainThreadMarker, delegate: Retained<VideoDelegate>) {
    later(mtm, WATCH_MS, move || {
        if delegate.ivars().answer.borrow().is_none() {
            return;
        }
        if delegate.up() {
            return watch(mtm, delegate);
        }
        // Gone, or going: what the delegate is still to hear answers first.
        later(mtm, WATCH_MS, move || delegate.closed());
    });
}

/// Whether a picker is showing. One that went away is answered now.
fn showing() -> bool {
    let Some(delegate) = SHOWN.with_borrow(Clone::clone) else {
        return false;
    };
    let up = delegate.up();
    if !up {
        delegate.closed();
    }
    up
}

/// Shows the picker, which sends `answer`, or fails when it cannot. Main
/// thread.
fn start(answer: oneshot::Sender<Picked>) -> Result<(), PhotosError> {
    if showing() {
        return Err(PhotosError::failed(
            "the picker is already showing for another video",
        ));
    }
    let mtm = MainThreadMarker::new().expect("the picker starts on the main thread");
    let top = nsh_platform_ios::presenting_controller(mtm)
        .ok_or_else(|| PhotosError::failed("there is no window to show the picker over"))?;
    let picker = make().ok_or_else(|| PhotosError::unavailable("PhotosUI cannot be loaded"))?;
    // The app's appearance, which NSH sets on the root view: a presented
    // controller takes its window's, not the root's.
    if let Some(root) = nsh_platform_ios::native_view(mtm, ROOT_ID) {
        picker.setOverrideUserInterfaceStyle(root.overrideUserInterfaceStyle());
    }
    let delegate = VideoDelegate::alloc(mtm).set_ivars(VideoIvars {
        answer: RefCell::new(Some(answer)),
        picker: picker.clone(),
        waiting: Cell::new(true),
    });
    // SAFETY: `NSObject`'s `init`, and the pickers' documented delegate
    // properties, whose methods the class has.
    let delegate: Retained<VideoDelegate> = unsafe {
        let delegate: Retained<VideoDelegate> = msg_send![super(delegate), init];
        let _: () = msg_send![&picker, setDelegate: &*delegate];
        if let Some(sheet) = picker.presentationController() {
            let _: () = msg_send![&sheet, setDelegate: &*delegate];
        }
        delegate
    };
    SHOWN.with_borrow_mut(|shown| *shown = Some(delegate.clone()));
    let window = top.viewIfLoaded().and_then(|view| view.window());
    present(picker, window, MAX_LOOKS, move |presented| {
        delegate.ivars().waiting.set(false);
        if presented {
            return watch(mtm, delegate);
        }
        delegate.finish(Err(PhotosError::failed(
            "the picker cannot be shown over the app's view",
        )));
    });
    Ok(())
}

/// The system's picker of one video.
fn make() -> Option<Retained<UIViewController>> {
    let config_class = AnyClass::get(c"PHPickerConfiguration")?;
    let filter_class = AnyClass::get(c"PHPickerFilter")?;
    let picker_class = AnyClass::get(c"PHPickerViewController")?;
    // SAFETY: PhotosUI's documented API (iOS 14), sent dynamically. A
    // configuration selects one item unless told otherwise.
    unsafe {
        let config: Retained<AnyObject> = msg_send![config_class, new];
        let filter: Retained<AnyObject> = msg_send![filter_class, videosFilter];
        let _: () = msg_send![&config, setFilter: &*filter];
        let _: () = msg_send![&config, setPreferredAssetRepresentationMode: COMPATIBLE];
        let picker: Allocated<AnyObject> = msg_send![picker_class, alloc];
        let picker: Option<Retained<AnyObject>> =
            msg_send![picker, initWithConfiguration: &*config];
        picker.map(|picker| Retained::cast_unchecked(picker))
    }
}
