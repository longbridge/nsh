//! `ImageManipulator`'s JS face (TS: `import { ImageManipulator } from
//! "nsh-extra"`), named as its TypeScript types (`ImageAction`,
//! `ManipulateOptions`).

use nsh_core::{geometry::Percentage, picker::PickedImage, prelude::*};

use super::{
    FlipAxis, ImageAction as Action, ImageError, ImageFormat, ManipulateRequest, Rotation,
};

/// Images cropped, scaled, rotated, flipped and encoded again as a JPEG or
/// a PNG, natively, on every platform.
#[module]
pub(crate) struct ImageManipulator;

#[module]
impl ImageManipulator {
    /// Decodes the image in `data` (JPEG, PNG, GIF, WebP; upright, as it
    /// shows), runs `actions` in order and resolves with the result as
    /// `Picker.pickImages` gives an image: its `File` (a JPEG unless
    /// `format` is `"png"`, without the source's metadata) and its size.
    /// Each action names one step: `{ resize: { width?, height? } }` (one
    /// side alone keeps the aspect ratio), `{ crop: { x, y, width, height
    /// } }`, `{ rotate: degrees }` (a multiple of 90, clockwise) or `{
    /// flip: "horizontal" | "vertical" }`. The work runs off the JS thread.
    /// Rejects with a `TypeError` for an action that names no step or
    /// several, a `RangeError` for sizes out of range (1 to 16384, a crop
    /// outside the image, more than 32 actions, a rotation that is not a
    /// multiple of 90, a quality outside 0 to 1), and an `Error` for bytes
    /// that are no image it decodes (or over 64 MiB, 100 megapixels).
    pub(crate) fn manipulate(
        data: Vec<u8>,
        actions: Option<Vec<ImageAction>>,
        options: Option<ManipulateOptions>,
    ) -> Result<Later<PickedImage>, JsError> {
        let request = request(actions.unwrap_or_default(), options.unwrap_or_default())?;
        Ok(Later::new(async move {
            #[cfg(not(target_arch = "wasm32"))]
            let result = nsh_core::element::blocking(move || super::manipulate(&data, &request))
                .await
                .map_err(|e| JsError::Error(format!("image: {e}")))?;
            #[cfg(target_arch = "wasm32")]
            let result = super::manipulate(&data, &request);
            result.map(PickedImage::new).map_err(to_js)
        }))
    }
}

fn to_js(error: ImageError) -> JsError {
    match error {
        ImageError::Invalid(message) => JsError::Range(message),
        other => JsError::Error(other.message().to_owned()),
    }
}

/// The request `actions` and `options` make, or why they make none.
fn request(
    actions: Vec<ImageAction>,
    options: ManipulateOptions,
) -> Result<ManipulateRequest, JsError> {
    let mut request = ManipulateRequest::new();
    if actions.len() > super::MAX_ACTIONS {
        return Err(JsError::Range(format!(
            "image: at most {} actions",
            super::MAX_ACTIONS
        )));
    }
    for action in actions {
        request.actions.extend(action.action()?);
    }
    if let Some(format) = options.format {
        request.format = match format {
            OutputFormat::Jpeg => ImageFormat::Jpeg,
            OutputFormat::Png => ImageFormat::Png,
        };
    }
    if let Some(quality) = options.quality {
        if !(0.0..=1.0).contains(&quality) {
            return Err(JsError::Range(
                "image: `quality` must be from 0 to 1".into(),
            ));
        }
        request.quality = Percentage(quality as f32);
    }
    request.name = options.name.filter(|name| !name.is_empty());
    request.check().map_err(to_js)?;
    Ok(request)
}

/// One step of `ImageManipulator.manipulate`: exactly one of its fields.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[prop(exact)]
pub(crate) struct ImageAction {
    /// Scales the image; one side alone keeps its aspect ratio.
    resize: Option<ResizeAction>,
    /// Keeps a rectangle of the image.
    crop: Option<CropAction>,
    /// Rotates the image clockwise by a multiple of 90 degrees (negative:
    /// counterclockwise).
    rotate: Option<f64>,
    /// Mirrors the image.
    flip: Option<Flip>,
}

impl ImageAction {
    /// The step this action names; `None` for a rotation by whole turns,
    /// which changes nothing.
    fn action(self) -> Result<Option<Action>, JsError> {
        let given = [
            self.resize.is_some(),
            self.crop.is_some(),
            self.rotate.is_some(),
            self.flip.is_some(),
        ];
        if given.iter().filter(|g| **g).count() != 1 {
            return Err(JsError::Type(
                "image: an action names one of `resize`, `crop`, `rotate` and `flip`".into(),
            ));
        }
        if let Some(resize) = self.resize {
            return Ok(Some(Action::Resize {
                width: resize.width,
                height: resize.height,
            }));
        }
        if let Some(crop) = self.crop {
            return Ok(Some(Action::Crop {
                x: crop.x,
                y: crop.y,
                width: crop.width,
                height: crop.height,
            }));
        }
        if let Some(degrees) = self.rotate {
            if degrees.fract() != 0.0 || degrees.abs() > 3600.0 || degrees % 90.0 != 0.0 {
                return Err(JsError::Range(
                    "image: `rotate` is a multiple of 90 degrees".into(),
                ));
            }
            return Ok(Rotation::from_degrees(degrees as i32).map(Action::Rotate));
        }
        Ok(Some(Action::Flip(match self.flip {
            Some(Flip::Vertical) => FlipAxis::Vertical,
            _ => FlipAxis::Horizontal,
        })))
    }
}

/// `resize`'s sizes: one or both, in pixels.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[prop(exact)]
pub(crate) struct ResizeAction {
    /// The new width (none: as the aspect ratio gives).
    width: Option<DevicePixels>,
    /// The new height (none: as the aspect ratio gives).
    height: Option<DevicePixels>,
}

/// `crop`'s rectangle, in pixels from the image's top left.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[prop(exact)]
pub(crate) struct CropAction {
    /// Its left edge.
    x: DevicePixels,
    /// Its top edge.
    y: DevicePixels,
    /// Its width.
    width: DevicePixels,
    /// Its height.
    height: DevicePixels,
}

/// The axis `flip` mirrors across.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum Flip {
    /// Left and right swap.
    #[prop(rename = "horizontal")]
    Horizontal,
    /// Top and bottom swap.
    #[prop(rename = "vertical")]
    Vertical,
}

/// The encoding of `ImageManipulator.manipulate`'s result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum OutputFormat {
    /// A JPEG of `quality`.
    #[prop(rename = "jpeg")]
    Jpeg,
    /// A lossless PNG, with transparency.
    #[prop(rename = "png")]
    Png,
}

/// How `ImageManipulator.manipulate` encodes its result.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[prop(exact)]
pub(crate) struct ManipulateOptions {
    /// `"jpeg"` (when not given) or `"png"`.
    format: Option<OutputFormat>,
    /// A JPEG's quality, from 0 (smallest) to 1 (best; 0.9 when not given).
    quality: Option<f64>,
    /// The result's file name, its extension made to match the format
    /// (`image.jpg` when not given).
    name: Option<String>,
}

#[cfg(test)]
pub(super) fn request_of(
    actions: Vec<ImageAction>,
    options: ManipulateOptions,
) -> Result<ManipulateRequest, JsError> {
    request(actions, options)
}

#[cfg(test)]
impl ImageAction {
    pub(super) fn rotate(degrees: f64) -> Self {
        Self {
            rotate: Some(degrees),
            ..Self::default()
        }
    }

    pub(super) fn both() -> Self {
        Self {
            rotate: Some(90.0),
            flip: Some(Flip::Vertical),
            ..Self::default()
        }
    }
}
