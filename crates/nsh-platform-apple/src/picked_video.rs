//! A picked video on macOS and iOS: its bytes, which stay in a file, and what
//! AVFoundation reads of it, its size and its duration.

use std::{io, path::Path, time::Duration};

use nsh_core::{
    ImageData,
    geometry::{DevicePixels, Size},
    picker::{PickedFile, mime_for_file},
};
use objc2::{
    msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject},
};
use objc2_core_foundation::{CGAffineTransform, CGSize};
use objc2_foundation::{NSArray, NSString, NSURL};

use crate::{
    audio::{CMTime, av_foundation},
    unnamed_files::UnnamedCopy,
};

/// The video at `path` as the file `name`, and its duration. The bytes are
/// those of a copy without a name, mapped: they do not count as the process's
/// memory, and the copy goes with the last holder of them, or with the
/// process. The file at `path` may go once this returns. Runs on any thread
/// but the main one, as it reads the file.
pub fn prepare(path: &Path, name: &str) -> io::Result<(PickedFile, Duration)> {
    let (size, duration) = autoreleasepool(|_| measure(path))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "it is not a video"))?;
    let data = ImageData::new(UnnamedCopy::of(path)?);
    let mime = mime_for_file(name, &data);
    let mut file = PickedFile::new(name, mime, data);
    file.size = size;
    Ok((file, duration))
}

/// The size of the video at `path` as it shows, and its duration; `None` when
/// AVFoundation finds no video in it.
fn measure(path: &Path) -> Option<(Size<DevicePixels>, Duration)> {
    if !av_foundation() {
        return None;
    }
    let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
    let class = AnyClass::get(c"AVURLAsset")?;
    // `AVMediaTypeVideo`.
    let video = NSString::from_str("vide");
    // SAFETY: AVFoundation's documented API, whose properties load as they
    // are read, on any thread.
    let (natural, transform, duration) = unsafe {
        let asset: Retained<AnyObject> =
            msg_send![class, URLAssetWithURL: &*url, options: Option::<&AnyObject>::None];
        let tracks: Retained<NSArray<AnyObject>> = msg_send![&asset, tracksWithMediaType: &*video];
        let track = tracks.firstObject()?;
        let natural: CGSize = msg_send![&track, naturalSize];
        let transform: CGAffineTransform = msg_send![&track, preferredTransform];
        let duration: CMTime = msg_send![&asset, duration];
        (natural, transform, duration)
    };
    Some((shown(natural, transform), duration.duration()?))
}

/// The size of frames of `natural` size once `transform` turned them upright.
fn shown(natural: CGSize, transform: CGAffineTransform) -> Size<DevicePixels> {
    let CGAffineTransform { a, b, c, d, .. } = transform;
    let side = |x: f64, y: f64| {
        DevicePixels(((x * natural.width).abs() + (y * natural.height).abs()).round() as i32)
    };
    Size::new(side(a, c), side(b, d))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1.5 seconds of 64 × 48 frames turned by 90°, as a phone held upright
    /// films.
    const PORTRAIT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/portrait.mov");

    #[test]
    fn a_video_is_measured_as_it_shows() {
        let (file, duration) = prepare(Path::new(PORTRAIT), "IMG_0042.MOV").unwrap();
        assert_eq!((file.size.width.0, file.size.height.0), (48, 64));
        assert_eq!(duration, Duration::from_millis(1500));
        assert_eq!(file.name, "IMG_0042.MOV");
        assert_eq!(file.mime, "video/quicktime");
        let bytes = std::fs::read(PORTRAIT).unwrap();
        assert_eq!(file.len, bytes.len() as u64);
        assert_eq!(file.data.bytes(), bytes);
    }

    #[test]
    fn what_is_no_video_fails() {
        let error = prepare(
            Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")),
            "clip.mov",
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
