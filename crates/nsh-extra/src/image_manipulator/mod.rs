//! `ImageManipulator` (feature `image_manipulator`): an image's bytes
//! cropped, scaled, rotated and flipped, and encoded again as a JPEG or a
//! PNG, before the app uploads or keeps it (a photo taken, an image
//! picked, a file read).
//!
//! [`manipulate`] decodes the image (JPEG, PNG, GIF's first frame, WebP)
//! with its EXIF orientation applied, so it starts as it shows; runs the
//! request's actions in order ([`ImageAction`]); and encodes the result
//! ([`ImageFormat`]), without the source's metadata. It runs in Rust, the
//! same on every platform (the `image` crate), and the JS face runs it on
//! the runtime's blocking threads (inline on the web, which has none), so
//! the engine goes on meanwhile. Its result is a [`PickedFile`], which JS
//! gets as `Picker.pickImages` gives an image (`PickedImage`).
//!
//! Sources and results are bounded: at most [`MAX_SOURCE_BYTES`] of
//! bytes, [`MAX_PIXELS`] decoded, sides of at most [`MAX_DIMENSION`], and
//! [`MAX_ACTIONS`] actions.

mod js;

use std::{fmt, io::Cursor};

use image::{DynamicImage, ImageDecoder, ImageReader, Limits, imageops::FilterType};
use nsh_core::{
    ImageData,
    geometry::{DevicePixels, Percentage},
    picker::{DEFAULT_QUALITY, PickedFile},
};

pub(crate) use self::js::ImageManipulator;

/// The most bytes of a source image.
pub const MAX_SOURCE_BYTES: usize = 64 * 1024 * 1024;

/// The most pixels of a decoded image (the source's and each step's).
pub const MAX_PIXELS: u64 = 100_000_000;

/// The longest side of an image, in pixels.
pub const MAX_DIMENSION: i32 = 16_384;

/// The most actions of one request.
pub const MAX_ACTIONS: usize = 32;

/// A clockwise rotation by quarter turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Rotation {
    /// 90°.
    Quarter,
    /// 180°.
    Half,
    /// 270° (90° counterclockwise).
    ThreeQuarters,
}

impl Rotation {
    /// The rotation by `degrees` clockwise: a multiple of 90 (negative
    /// turns counterclockwise); `None` for others. 0 and 360 turn nothing,
    /// also `None`.
    pub fn from_degrees(degrees: i32) -> Option<Self> {
        match degrees.rem_euclid(360) {
            90 => Some(Rotation::Quarter),
            180 => Some(Rotation::Half),
            270 => Some(Rotation::ThreeQuarters),
            _ => None,
        }
    }
}

/// The axis an image is mirrored across.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FlipAxis {
    /// Left and right swap.
    Horizontal,
    /// Top and bottom swap.
    Vertical,
}

/// One step of a request, run in order on the image as the steps before
/// left it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ImageAction {
    /// Scales the image to `width` × `height` pixels; with one of them
    /// `None`, the other side follows the image's aspect ratio.
    Resize {
        /// The new width; `None`: as the aspect ratio gives.
        width: Option<DevicePixels>,
        /// The new height; `None`: as the aspect ratio gives.
        height: Option<DevicePixels>,
    },
    /// Keeps the rectangle at `x`, `y` (from the top left) of `width` ×
    /// `height` pixels, which lies within the image.
    Crop {
        /// Its left edge.
        x: DevicePixels,
        /// Its top edge.
        y: DevicePixels,
        /// Its width.
        width: DevicePixels,
        /// Its height.
        height: DevicePixels,
    },
    /// Rotates the image clockwise.
    Rotate(Rotation),
    /// Mirrors the image.
    Flip(FlipAxis),
}

/// The encoding of a result.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ImageFormat {
    /// A JPEG of [`ManipulateRequest::quality`], without transparency
    /// (transparent pixels are composited over black).
    #[default]
    Jpeg,
    /// A PNG, lossless, with transparency.
    Png,
}

impl ImageFormat {
    /// Its media type.
    pub fn mime(self) -> &'static str {
        match self {
            ImageFormat::Jpeg => "image/jpeg",
            ImageFormat::Png => "image/png",
        }
    }
}

/// What to do with an image.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ManipulateRequest {
    /// The steps, in order; none encodes the image again as it shows.
    pub actions: Vec<ImageAction>,
    /// The result's encoding.
    pub format: ImageFormat,
    /// A JPEG's quality, from 0 (smallest) to 1 (best).
    pub quality: Percentage,
    /// The result's file name, its extension made to match the format;
    /// `None`: `image`.
    pub name: Option<String>,
}

impl Default for ManipulateRequest {
    fn default() -> Self {
        Self {
            actions: Vec::new(),
            format: ImageFormat::Jpeg,
            quality: DEFAULT_QUALITY,
            name: None,
        }
    }
}

impl ManipulateRequest {
    /// A request without steps that encodes a JPEG of the default
    /// quality.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `action` after those given before.
    pub fn action(mut self, action: ImageAction) -> Self {
        self.actions.push(action);
        self
    }

    /// Encodes the result as `format`.
    pub fn format(mut self, format: ImageFormat) -> Self {
        self.format = format;
        self
    }

    /// Encodes a JPEG of `quality`.
    pub fn quality(mut self, quality: Percentage) -> Self {
        self.quality = quality;
        self
    }

    /// Names the result `name`.
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Checks what can be checked before the image is decoded: at most
    /// [`MAX_ACTIONS`] actions, sizes from 1 to [`MAX_DIMENSION`], a crop
    /// at no negative edge, a quality from 0 to 1.
    pub(crate) fn check(&self) -> Result<(), ImageError> {
        if self.actions.len() > MAX_ACTIONS {
            return Err(ImageError::invalid(format!(
                "image: at most {MAX_ACTIONS} actions"
            )));
        }
        let side = |name: &str, value: DevicePixels| {
            if (1..=MAX_DIMENSION).contains(&value.0) {
                Ok(())
            } else {
                Err(ImageError::invalid(format!(
                    "image: `{name}` must be from 1 to {MAX_DIMENSION}"
                )))
            }
        };
        for action in &self.actions {
            match *action {
                ImageAction::Resize { width, height } => {
                    if width.is_none() && height.is_none() {
                        return Err(ImageError::invalid(
                            "image: `resize` needs a `width` or a `height`",
                        ));
                    }
                    width.map_or(Ok(()), |w| side("width", w))?;
                    height.map_or(Ok(()), |h| side("height", h))?;
                }
                ImageAction::Crop {
                    x,
                    y,
                    width,
                    height,
                } => {
                    if x.0 < 0 || y.0 < 0 {
                        return Err(ImageError::invalid(
                            "image: a crop's `x` and `y` are not negative",
                        ));
                    }
                    side("width", width)?;
                    side("height", height)?;
                }
                ImageAction::Rotate(_) | ImageAction::Flip(_) => {}
            }
        }
        if !(0.0..=1.0).contains(&self.quality.0) {
            return Err(ImageError::invalid("image: `quality` must be from 0 to 1"));
        }
        Ok(())
    }
}

/// Why an image was not manipulated.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImageError {
    /// The request is not one (sizes out of range, a crop outside the
    /// image): the JS face's `RangeError`.
    Invalid(String),
    /// The bytes are no image this decodes, or too large.
    Unsupported(String),
    /// Encoding failed.
    Failed(String),
}

impl ImageError {
    fn invalid(message: impl Into<String>) -> Self {
        ImageError::Invalid(message.into())
    }

    /// What went wrong, in words.
    pub fn message(&self) -> &str {
        match self {
            ImageError::Invalid(m) | ImageError::Unsupported(m) | ImageError::Failed(m) => m,
        }
    }
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for ImageError {}

/// The image in `bytes` as `request` says: decoded upright, its actions
/// run in order, encoded as its format. Blocks while it decodes and
/// encodes: off the engine thread, run it with
/// [`blocking`](nsh_core::element::blocking).
pub fn manipulate(bytes: &[u8], request: &ManipulateRequest) -> Result<PickedFile, ImageError> {
    request.check()?;
    let mut image = decode(bytes)?;
    for action in &request.actions {
        image = apply(image, *action)?;
    }
    let encoded = encode(&image, request.format, request.quality)?;
    let name = request.name.as_deref().unwrap_or("image");
    let mut file = PickedFile::new(name, request.format.mime(), ImageData::new(encoded));
    file.size = nsh_core::geometry::Size {
        width: DevicePixels(image.width() as i32),
        height: DevicePixels(image.height() as i32),
    };
    Ok(file)
}

/// The image in `bytes`, its orientation applied, within the limits.
fn decode(bytes: &[u8]) -> Result<DynamicImage, ImageError> {
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(ImageError::Unsupported(format!(
            "image: a source has at most {MAX_SOURCE_BYTES} bytes"
        )));
    }
    let unsupported = |e: &dyn fmt::Display| ImageError::Unsupported(format!("image: {e}"));
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| unsupported(&e))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION as u32);
    limits.max_image_height = Some(MAX_DIMENSION as u32);
    // Four bytes per pixel, and as much again for a conversion.
    limits.max_alloc = Some(MAX_PIXELS * 8);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| unsupported(&e))?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(ImageError::Unsupported(format!(
            "image: an image has at most {MAX_PIXELS} pixels"
        )));
    }
    let orientation = decoder.orientation().ok();
    let mut image = DynamicImage::from_decoder(decoder).map_err(|e| unsupported(&e))?;
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    Ok(image)
}

/// `image` after `action`.
fn apply(image: DynamicImage, action: ImageAction) -> Result<DynamicImage, ImageError> {
    let (w, h) = (image.width(), image.height());
    Ok(match action {
        ImageAction::Resize { width, height } => {
            let side = |v: Option<DevicePixels>| v.map(|v| v.0 as u32);
            let (width, height) = match (side(width), side(height)) {
                (Some(width), Some(height)) => (width, height),
                (Some(width), None) => (width, scaled(h, width, w)),
                (None, Some(height)) => (scaled(w, height, h), height),
                (None, None) => (w, h),
            };
            if u64::from(width) * u64::from(height) > MAX_PIXELS {
                return Err(ImageError::invalid(format!(
                    "image: an image has at most {MAX_PIXELS} pixels"
                )));
            }
            if (width, height) == (w, h) {
                image
            } else {
                image.resize_exact(width, height, FilterType::CatmullRom)
            }
        }
        ImageAction::Crop {
            x,
            y,
            width,
            height,
        } => {
            let (x, y, cw, ch) = (x.0 as u32, y.0 as u32, width.0 as u32, height.0 as u32);
            if u64::from(x) + u64::from(cw) > u64::from(w)
                || u64::from(y) + u64::from(ch) > u64::from(h)
            {
                return Err(ImageError::invalid(format!(
                    "image: the crop {cw}×{ch} at {x},{y} is not within the {w}×{h} image"
                )));
            }
            image.crop_imm(x, y, cw, ch)
        }
        ImageAction::Rotate(Rotation::Quarter) => image.rotate90(),
        ImageAction::Rotate(Rotation::Half) => image.rotate180(),
        ImageAction::Rotate(Rotation::ThreeQuarters) => image.rotate270(),
        ImageAction::Flip(FlipAxis::Horizontal) => image.fliph(),
        ImageAction::Flip(FlipAxis::Vertical) => image.flipv(),
    })
}

/// `side` scaled as `to` is to `from`, rounded, at least 1 and at most
/// [`MAX_DIMENSION`].
fn scaled(side: u32, to: u32, from: u32) -> u32 {
    let value = (f64::from(side) * f64::from(to) / f64::from(from.max(1))).round();
    (value as u32).clamp(1, MAX_DIMENSION as u32)
}

/// `image` encoded as `format`.
fn encode(
    image: &DynamicImage,
    format: ImageFormat,
    quality: Percentage,
) -> Result<Vec<u8>, ImageError> {
    let failed = |e: image::ImageError| ImageError::Failed(format!("image: cannot encode: {e}"));
    let mut bytes = Vec::new();
    match format {
        ImageFormat::Png => image
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .map_err(failed)?,
        ImageFormat::Jpeg => {
            let quality = (quality.0 * 100.0).round().clamp(1.0, 100.0) as u8;
            let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality);
            image
                .to_rgb8()
                .write_with_encoder(encoder)
                .map_err(failed)?;
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests;
