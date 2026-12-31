//! A video of the user's library, chosen in the system's picker
//! ([`pick_video`]): a [`PickedVideo`], whose bytes stay in a file.

use std::time::Duration;

use nsh_core::{
    element::{JsHost, JsIn, JsOwned, JsValue, PropError, TsTypes},
    geometry::{DevicePixels, Size},
    picker::{PickedFile, mime_for_file},
};

#[cfg(target_os = "android")]
use super::android_video as platform;
#[cfg(target_os = "ios")]
use super::ios_video as platform;
use super::{PhotosError, backend};

/// A video the user picked ([`pick_video`]).
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct PickedVideo {
    /// Its file, whose [`size`](PickedFile::size) is the video's in pixels
    /// as it shows (its orientation applied). The platform's
    /// [`data`](PickedFile::data) is a file mapped into memory: it goes
    /// with its last holder.
    pub file: PickedFile,
    /// How long it plays; zero when the file does not say (some recordings
    /// Android has).
    pub duration: Duration,
}

impl PickedVideo {
    /// The video `file`, `duration` long.
    pub fn new(file: PickedFile, duration: Duration) -> Self {
        Self { file, duration }
    }
}

impl JsValue for PickedVideo {
    fn ts_type(types: &mut TsTypes) -> String {
        let size = Size::<DevicePixels>::ts_type(types);
        types.declare("PickedVideo", |_| {
            format!(
                "/** A video the user picked (`Photos.pickVideo`). */\n\
                 export interface PickedVideo {{\n\
                 \x20 /** The video's file: its name, type (`video/quicktime`, `video/mp4`), size in bytes and bytes, which stay on disk. */\n\
                 \x20 file: File;\n\
                 \x20 /** Its size in pixels, as it shows (its orientation applied). */\n\
                 \x20 size: {size};\n\
                 \x20 /** How long it plays, in seconds; 0 when the file does not say. */\n\
                 \x20 duration: number;\n\
                 }}"
            )
        })
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        Err(value.expected("no value: a picked video is only returned"))
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        let file = &self.file;
        let owned = JsOwned::new(host, host.new_object()?);
        let object = owned.get().raw();
        let js_file = host.new_file(&file.data, &file.mime, &file.name, file.last_modified)?;
        host.set_field(object, "file", js_file)?;
        host.set_field(object, "size", file.size.to_js(host)?.into_raw())?;
        let duration = self.duration.as_secs_f64().to_js(host)?.into_raw();
        host.set_field(object, "duration", duration)?;
        Ok(owned)
    }
}

/// Shows the system's picker with the videos of the user's library and
/// resolves with the one the user chose, on iOS in a format every device
/// plays, on Android as it is; `None` when the user cancels. It needs
/// no access to the library: the app gets only what the user picks. A video
/// stored only in the cloud is downloaded, and converting or copying a long
/// one takes a while: the future resolves after the picker has closed. Dropping it then
/// cancels the read. Fails with [`UNAVAILABLE`](super::UNAVAILABLE) where
/// there is no such picker, with `ENOSPC` when the device has no room for the
/// copy, and otherwise mostly without a code. One picker shows at a time:
/// another asked meanwhile fails. In a task.
pub async fn pick_video() -> Result<Option<PickedVideo>, PhotosError> {
    let video = match backend() {
        Some(backend) => backend.pick_video().await,
        None => platform::pick_video().await,
    };
    match video {
        Ok(video) => Ok(video.map(|mut video| {
            let file = &mut video.file;
            if file.mime.is_empty() {
                file.mime = mime_for_file(&file.name, &file.data).into();
            }
            file.fill_in();
            video
        })),
        Err(error) => {
            log::warn!("no video picked: {error}");
            Err(error)
        }
    }
}

/// Where NSH shows no picker of videos.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod platform {
    use super::{PhotosError, PickedVideo};

    pub(super) async fn pick_video() -> Result<Option<PickedVideo>, PhotosError> {
        Err(PhotosError::unavailable(
            "there is no picker of the photo library's videos here",
        ))
    }
}
