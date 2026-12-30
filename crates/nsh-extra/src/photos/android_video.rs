//! The video picker on Android: the system's Photo Picker with the library's
//! videos, or a document picker for videos where a device has none, started
//! for a result (`nsh::activity`). It hands over only what the user picks, so
//! the app needs no permission. The picker's answer lasts no longer than the
//! app, and names a file of another app: `nsh::picked_video` keeps a copy
//! without a name. The video comes as it is, in the format it was taken in.
//! One picker shows at a time.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use nsh::{
    activity::{self, ActivityError, ActivityResult},
    picked_video,
};
use nsh_core::{element::io_code, prelude::*};

use super::{PhotosError, PickedVideo};

/// The picker's answer to come.
type Started = Pin<Box<dyn Future<Output = Result<ActivityResult, ActivityError>> + Send>>;

/// A picker is showing.
static SHOWING: AtomicBool = AtomicBool::new(false);

/// The picker, until it is answered or nobody waits for it.
struct Showing;

impl Showing {
    fn begin() -> Option<Self> {
        (!SHOWING.swap(true, Ordering::AcqRel)).then(|| Self)
    }
}

impl Drop for Showing {
    fn drop(&mut self) {
        SHOWING.store(false, Ordering::Release);
    }
}

/// Ends the copy of the picked video when dropped.
#[derive(Default)]
struct Copying(Arc<AtomicBool>);

impl Drop for Copying {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub(super) async fn pick_video() -> Result<Option<PickedVideo>, PhotosError> {
    let showing = Showing::begin()
        .ok_or_else(|| PhotosError::failed("the picker is already showing for another video"))?;
    let answered = nsh::with_env(|env| {
        let intent = picked_video::intent(env)?;
        let started: Started = Box::pin(activity::start_for_result(env, &intent));
        Ok(started)
    })
    .map_err(|error| PhotosError::failed(format!("the picker cannot be shown: {error}")))?;
    let answer = match answered.await {
        Ok(answer) if answer.code == activity::RESULT_OK => answer.data,
        Ok(_) => return Ok(None),
        Err(ActivityError::NotFound) => {
            return Err(PhotosError::unavailable(
                "no app that picks videos is installed",
            ));
        }
        Err(error) => {
            return Err(PhotosError::failed(format!(
                "the picker cannot be shown: {error}"
            )));
        }
    };
    drop(showing);
    let answer = answer.ok_or_else(|| PhotosError::failed("the picker gave no video"))?;
    let copying = Copying::default();
    let cancelled = copying.0.clone();
    let (file, duration) = blocking(move || picked_video::prepare(answer.as_obj(), &cancelled))
        .await
        .map_err(|error| PhotosError::failed(format!("the video cannot be read: {error}")))?
        .map_err(|error| PhotosError {
            code: io_code(&error).map(Into::into),
            message: format!("the video cannot be read: {error}"),
        })?;
    Ok(Some(PickedVideo::new(file, duration)))
}
