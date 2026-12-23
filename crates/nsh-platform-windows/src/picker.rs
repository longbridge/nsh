//! `Picker.pickImages`: the shell's file open dialog (`IFileOpenDialog`),
//! owned by the surface's window and filtered to the image formats NSH takes.
//! It runs on a thread of its own (a single-threaded COM apartment), so the
//! surface's message loop never waits in it. The picked files are read and
//! prepared as the request says ([`nsh_core::picker::prepare_image`]: WIC
//! applies EXIF orientation, scales down to `max_dimension`, encodes PNG as
//! PNG and other formats as JPEG of `quality`, with an `image`-crate fallback
//! for GIF and WebP when no WIC codec is installed) and go to the engine in
//! one root `Pick` event.

use std::{io::Cursor, path::PathBuf, rc::Rc};

use image::{ImageDecoder, metadata::Orientation};
use nsh_core::{
    EventKind, EventPayload, ImageData, ROOT_ID,
    geometry::{DevicePixels, Percentage, Size},
    picker::{PickRequest, PickedFile, PickedSource},
};
use windows::{
    Win32::{
        Foundation::HWND,
        Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_ContainerFormatBmp, GUID_ContainerFormatGif,
            GUID_ContainerFormatIco, GUID_ContainerFormatJpeg, GUID_ContainerFormatPng,
            GUID_ContainerFormatTiff, GUID_ContainerFormatWebp, GUID_ContainerFormatWmp,
            GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat32bppBGRA,
            GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
            WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant, WICConvertBitmapSource,
            WICDecodeMetadataCacheOnDemand,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STREAM_SEEK_END,
                STREAM_SEEK_SET,
                StructuredStorage::{IPropertyBag2, PROPBAG2},
            },
            Variant::{VARIANT, VT_R4},
        },
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
            FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog, SHCreateMemStream,
            SIGDN_FILESYSPATH,
        },
    },
    core::{GUID, HSTRING, Interface, PCWSTR, PWSTR},
};

use crate::surface::Surface;

/// The extensions the dialog offers.
const EXTENSIONS: [&str; 12] = [
    "jpg", "jpeg", "jpe", "png", "gif", "webp", "heic", "heif", "avif", "tif", "tiff", "bmp",
];

/// Shows the dialog for pick `id`.
pub(crate) fn pick_images(surface: &Rc<Surface>, id: u32, request: PickRequest) {
    let mut control = None;
    surface.control(|c| control = Some(c.clone()));
    let Some(control) = control else { return };
    // A window handle is an address the other thread only hands to the
    // dialog as its owner (null when no window of the surface is visible).
    let owner = crate::presenting::window_for(surface).map_or(0, |h| h.0 as isize);
    let spawned = std::thread::Builder::new()
        .name("nsh-picker".into())
        .spawn(move || {
            let _cover = crate::headless::cover_thread();
            let paths = open(HWND(owner as *mut _), &request).unwrap_or_else(|e| {
                log::warn!("the file dialog failed: {e}");
                Vec::new()
            });
            let files = prepare_files(&paths, &request);
            control.dispatch_event(ROOT_ID, EventKind::Pick, EventPayload::Picked { id, files });
        });
    if let Err(e) = spawned {
        log::warn!("cannot show the file dialog: {e}");
    }
}

/// The paths picked in the dialog; none when it was cancelled.
fn open(owner: HWND, request: &PickRequest) -> windows::core::Result<Vec<PathBuf>> {
    // SAFETY: COM initialized for this thread, which owns the dialog until
    // it returns; the filter strings outlive the call that reads them.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let mut options = dialog.GetOptions()? | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM;
            if request.multiple() {
                options |= FOS_ALLOWMULTISELECT;
            }
            dialog.SetOptions(options)?;
            // No label of NSH's own: the filter shows its patterns.
            let pattern = EXTENSIONS
                .iter()
                .map(|e| format!("*.{e}"))
                .collect::<Vec<_>>()
                .join(";");
            let pattern = HSTRING::from(pattern);
            let spec = [COMDLG_FILTERSPEC {
                pszName: PCWSTR(pattern.as_ptr()),
                pszSpec: PCWSTR(pattern.as_ptr()),
            }];
            dialog.SetFileTypes(&spec)?;
            let owner = (!owner.is_invalid()).then_some(owner);
            if dialog.Show(owner).is_err() {
                // Cancelled.
                return Ok(Vec::new());
            }
            let items = dialog.GetResults()?;
            let mut paths = Vec::new();
            for i in 0..items.GetCount()? {
                let item = items.GetItemAt(i)?;
                let path = item.GetDisplayName(SIGDN_FILESYSPATH)?;
                if let Ok(text) = path.to_string() {
                    paths.push(PathBuf::from(text));
                }
                CoTaskMemFree(Some(path.0 as *const _));
            }
            Ok(paths)
        })();
        CoUninitialize();
        result
    }
}

/// Runs `f` with a thread-local-free WIC imaging factory under a balanced COM
/// MTA initialization. Every WIC object created in `f` drops before
/// `CoUninitialize`.
fn with_wic<T>(f: impl FnOnce(Option<&IWICImagingFactory>) -> T) -> T {
    // SAFETY: initializes COM on this thread when needed; balanced below only
    // if this call succeeded (`S_OK` or `S_FALSE`), after `wic` and all objects
    // derived from it drop.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let result = {
        let wic: Option<IWICImagingFactory> =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok();
        f(wic.as_ref())
    };
    if com {
        // SAFETY: every COM object created inside `result`'s block has dropped.
        unsafe { CoUninitialize() };
    }
    result
}

/// Reads and prepares the picked image files at `paths`, in order, up to
/// `request.limit`. Files that cannot be read or prepared are logged and
/// skipped.
fn prepare_files(paths: &[PathBuf], request: &PickRequest) -> Vec<PickedFile> {
    if paths.is_empty() {
        return Vec::new();
    }
    with_wic(|wic| {
        paths
            .iter()
            .take(request.limit.max(1) as usize)
            .filter_map(|path| {
                let bytes = std::fs::read(path)
                    .inspect_err(|e| log::warn!("cannot read the picked {}: {e}", path.display()))
                    .ok()?;
                let name = path.file_name()?.to_string_lossy().into_owned();
                let mut file = prepare_with_wic(wic, bytes, &name, request)?;
                file.last_modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
                Some(file)
            })
            .collect()
    })
}

/// Prepares `bytes`, an image file named `name`, as `request` says using
/// `wic` when available.
fn prepare_with_wic(
    wic: Option<&IWICImagingFactory>,
    bytes: Vec<u8>,
    name: &str,
    request: &PickRequest,
) -> Option<PickedFile> {
    let source = Picked::new(wic, bytes, name)?;
    nsh_core::picker::prepare_image(source, name, request)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decoder {
    Wic,
    ImageCrate,
    HeaderOnly,
}

/// A picked image whose metadata has been probed without retaining any
/// self-referential COM stream pointing into `bytes`.
struct Picked<'a> {
    wic: Option<&'a IWICImagingFactory>,
    bytes: Vec<u8>,
    mime: &'static str,
    size: Size<DevicePixels>,
    decoder: Decoder,
}

impl<'a> Picked<'a> {
    fn new(wic: Option<&'a IWICImagingFactory>, bytes: Vec<u8>, name: &str) -> Option<Self> {
        if bytes.is_empty() {
            return None;
        }
        // GIF logical screen dimensions come from the container header, whereas
        // WIC frame 0 reports only the first frame's sub-rectangle.
        if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            let (mime, size) = probe_image_crate(&bytes, name)?;
            return Some(Self {
                wic,
                bytes,
                mime,
                size,
                decoder: Decoder::ImageCrate,
            });
        }
        if let Some(wic) = wic
            && let Some((mime, size)) = probe_wic(wic, &bytes, name)
        {
            return Some(Self {
                wic: Some(wic),
                bytes,
                mime,
                size,
                decoder: Decoder::Wic,
            });
        }
        if let Some((mime, size)) = probe_image_crate(&bytes, name) {
            return Some(Self {
                wic,
                bytes,
                mime,
                size,
                decoder: Decoder::ImageCrate,
            });
        }
        // Header-only fallback for formats whose optional Windows codec is not
        // installed (e.g. HEIC/HEIF/AVIF): `Current` keeps the original file,
        // while `Compatible` or scaling refuses to leak an unencoded file.
        if let Some(mime) = nsh_core::picker::sniff(&bytes)
            && let Some(size) = nsh_core::picker::image_size(&bytes)
            && size.width.0 > 0
            && size.height.0 > 0
        {
            return Some(Self {
                wic,
                bytes,
                mime,
                size,
                decoder: Decoder::HeaderOnly,
            });
        }
        None
    }
}

impl PickedSource for Picked<'_> {
    fn mime(&self) -> &str {
        self.mime
    }

    fn size(&self) -> Size<DevicePixels> {
        self.size
    }

    fn into_bytes(self) -> Option<ImageData> {
        Some(ImageData::new(self.bytes))
    }

    fn encode(
        self,
        png: bool,
        target: Size<DevicePixels>,
        quality: Percentage,
    ) -> Option<(Vec<u8>, Size<DevicePixels>)> {
        let target_w = u32::try_from(target.width.0).ok().filter(|&v| v > 0)?;
        let target_h = u32::try_from(target.height.0).ok().filter(|&v| v > 0)?;
        let wic = self.wic?;
        match self.decoder {
            Decoder::Wic => encode_wic(wic, &self.bytes, (target_w, target_h), png, quality),
            Decoder::ImageCrate => {
                encode_image_crate(wic, &self.bytes, (target_w, target_h), png, quality)
            }
            Decoder::HeaderOnly => {
                log::warn!(
                    "cannot convert picked {} image: no Windows codec available",
                    self.mime
                );
                None
            }
        }
    }
}

/// Probes `bytes` via WIC and returns its MIME type and EXIF-oriented pixel
/// size. All COM objects drop before returning.
fn probe_wic(
    wic: &IWICImagingFactory,
    bytes: &[u8],
    name: &str,
) -> Option<(&'static str, Size<DevicePixels>)> {
    // SAFETY: COM is initialized on this thread; `bytes` outlives the WIC
    // stream, decoder and frame, which all drop before this function returns.
    unsafe {
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let container = decoder.GetContainerFormat().ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut raw_w, mut raw_h) = (0, 0);
        frame.GetSize(&mut raw_w, &mut raw_h).ok()?;
        if raw_w == 0 || raw_h == 0 {
            return None;
        }
        let orientation = crate::image::exif_orientation(&frame);
        let (w, h) = if crate::image::exif_swaps_axes(orientation) {
            (raw_h, raw_w)
        } else {
            (raw_w, raw_h)
        };
        let size = Size::new(
            DevicePixels(i32::try_from(w).ok()?),
            DevicePixels(i32::try_from(h).ok()?),
        );
        let mime = mime_for_container(&container, bytes, name);
        Some((mime, size))
    }
}

/// Maps a WIC container format GUID to its media type. `HEIF` covers both HEIC
/// and AVIF, so those defer to header sniffing first.
fn mime_for_container(container: &GUID, bytes: &[u8], name: &str) -> &'static str {
    if *container == GUID_ContainerFormatJpeg {
        "image/jpeg"
    } else if *container == GUID_ContainerFormatPng {
        "image/png"
    } else if *container == GUID_ContainerFormatGif {
        "image/gif"
    } else if *container == GUID_ContainerFormatBmp {
        "image/bmp"
    } else if *container == GUID_ContainerFormatTiff {
        "image/tiff"
    } else if *container == GUID_ContainerFormatWebp {
        "image/webp"
    } else if *container == GUID_ContainerFormatWmp {
        "image/vnd.ms-photo"
    } else if *container == GUID_ContainerFormatIco {
        "image/x-icon"
    } else {
        nsh_core::picker::sniff(bytes)
            .or_else(|| nsh_core::picker::mime_for_name(name))
            .unwrap_or("application/octet-stream")
    }
}

/// Probes `bytes` using the `image` crate (for formats such as WebP when no
/// system WIC codec is installed).
fn probe_image_crate(bytes: &[u8], name: &str) -> Option<(&'static str, Size<DevicePixels>)> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let (raw_w, raw_h) = decoder.dimensions();
    if raw_w == 0 || raw_h == 0 {
        return None;
    }
    let orientation = decoder.orientation().ok();
    let swaps = matches!(
        orientation,
        Some(
            Orientation::Rotate90
                | Orientation::Rotate270
                | Orientation::Rotate90FlipH
                | Orientation::Rotate270FlipH
        )
    );
    let (w, h) = if swaps {
        (raw_h, raw_w)
    } else {
        (raw_w, raw_h)
    };
    let size = Size::new(
        DevicePixels(i32::try_from(w).ok()?),
        DevicePixels(i32::try_from(h).ok()?),
    );
    let mime = nsh_core::picker::sniff(bytes)
        .or_else(|| nsh_core::picker::mime_for_name(name))
        .unwrap_or("application/octet-stream");
    Some((mime, size))
}

/// Decodes, scales (in raw axes before rotating), applies EXIF orientation and
/// encodes `bytes` via WIC.
fn encode_wic(
    wic: &IWICImagingFactory,
    bytes: &[u8],
    (target_w, target_h): (u32, u32),
    png: bool,
    quality: Percentage,
) -> Option<(Vec<u8>, Size<DevicePixels>)> {
    // SAFETY: COM is initialized on this thread; `bytes` outlives the WIC
    // stream and decoder, and all COM objects drop before returning.
    unsafe {
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut raw_w, mut raw_h) = (0, 0);
        frame.GetSize(&mut raw_w, &mut raw_h).ok()?;
        if raw_w == 0 || raw_h == 0 {
            return None;
        }
        let orientation = crate::image::exif_orientation(&frame);
        let swaps = crate::image::exif_swaps_axes(orientation);
        let (raw_tw, raw_th) = if swaps {
            (target_h, target_w)
        } else {
            (target_w, target_h)
        };
        let needs_scale = (raw_tw, raw_th) != (raw_w, raw_h);
        let opaque = frame
            .GetPixelFormat()
            .is_ok_and(|format| crate::image::is_opaque_wic_format(&format));

        // Scale in the raw frame's axes before the flip-rotator so 90°/270°
        // rotations transpose only the scaled pixels. Opaque formats scale
        // directly (allowing native DCT downscaling in JPEG codecs), while
        // alpha and indexed formats convert to premultiplied 32bppPBGRA first
        // so transparent edges do not darken.
        let mut source: IWICBitmapSource = if needs_scale {
            if opaque {
                let scaler = wic.CreateBitmapScaler().ok()?;
                scaler
                    .Initialize(&frame, raw_tw, raw_th, WICBitmapInterpolationModeFant)
                    .ok()?;
                scaler.cast().ok()?
            } else {
                let converted =
                    WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &frame).ok()?;
                let scaler = wic.CreateBitmapScaler().ok()?;
                scaler
                    .Initialize(&converted, raw_tw, raw_th, WICBitmapInterpolationModeFant)
                    .ok()?;
                scaler.cast().ok()?
            }
        } else {
            frame.cast().ok()?
        };
        if let Some(transform) = crate::image::exif_transform(orientation) {
            let rotator = wic.CreateBitmapFlipRotator().ok()?;
            rotator.Initialize(&source, transform).ok()?;
            source = rotator.cast().ok()?;
        }
        let (mut out_w, mut out_h) = (0, 0);
        source.GetSize(&mut out_w, &mut out_h).ok()?;
        if out_w == 0 || out_h == 0 {
            return None;
        }
        encode_wic_source(wic, &source, out_w, out_h, opaque, png, quality)
    }
}

/// Decodes `bytes` with the `image` crate (applying orientation and rendering
/// GIF frame 0 onto its full logical canvas), scales with WIC if needed and
/// encodes via WIC.
fn encode_image_crate(
    wic: &IWICImagingFactory,
    bytes: &[u8],
    (target_w, target_h): (u32, u32),
    png: bool,
    quality: Percentage,
) -> Option<(Vec<u8>, Size<DevicePixels>)> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let mut decoded = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(orientation) = orientation {
        decoded.apply_orientation(orientation);
    }
    let mut rgba = decoded.into_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let stride = w.checked_mul(4)?;
    // Convert straight RGBA to premultiplied 32bppPBGRA before scaling so
    // transparent edges do not darken.
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        let (r, g, b) = (px[0], px[1], px[2]);
        if a < 255 {
            px[0] = ((u32::from(b) * a + 127) / 255) as u8;
            px[1] = ((u32::from(g) * a + 127) / 255) as u8;
            px[2] = ((u32::from(r) * a + 127) / 255) as u8;
        } else {
            px[0] = b;
            px[2] = r;
        }
    }
    // SAFETY: COM is initialized on this thread; `rgba` outlives `bitmap` and
    // any scaler reading from it, and `encode_wic_source` consumes all pixels
    // before returning.
    unsafe {
        let bitmap = wic
            .CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppPBGRA, stride, rgba.as_raw())
            .ok()?;
        let source: IWICBitmapSource = if (w, h) != (target_w, target_h) {
            let scaler = wic.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(&bitmap, target_w, target_h, WICBitmapInterpolationModeFant)
                .ok()?;
            scaler.cast().ok()?
        } else {
            bitmap.cast().ok()?
        };
        let (mut out_w, mut out_h) = (0, 0);
        source.GetSize(&mut out_w, &mut out_h).ok()?;
        if out_w == 0 || out_h == 0 {
            return None;
        }
        encode_wic_source(wic, &source, out_w, out_h, false, png, quality)
    }
}

/// Encodes `source` (`width` × `height`) as a metadata-free PNG (straight
/// `32bppBGRA`) or JPEG (`24bppBGR` with `ImageQuality`, compositing alpha over
/// white when `!opaque`).
fn encode_wic_source(
    wic: &IWICImagingFactory,
    source: &IWICBitmapSource,
    width: u32,
    height: u32,
    opaque: bool,
    png: bool,
    quality: Percentage,
) -> Option<(Vec<u8>, Size<DevicePixels>)> {
    let out_size = Size::new(
        DevicePixels(i32::try_from(width).ok()?),
        DevicePixels(i32::try_from(height).ok()?),
    );
    // SAFETY: COM is initialized on this thread; pixel buffers are sized with
    // checked arithmetic to hold all `height` rows, and every COM object drops
    // before returning.
    unsafe {
        let stream = SHCreateMemStream(None)?;
        if png {
            let stride = width.checked_mul(4)?;
            let len = (stride as usize).checked_mul(height as usize)?;
            let converted = WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, source).ok()?;
            let mut pixels = Vec::new();
            pixels.try_reserve_exact(len).ok()?;
            pixels.resize(len, 0);
            converted
                .CopyPixels(std::ptr::null(), stride, &mut pixels)
                .ok()?;

            let encoder = wic
                .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())
                .ok()?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache).ok()?;
            let mut frame = None;
            encoder
                .CreateNewFrame(&mut frame, std::ptr::null_mut())
                .ok()?;
            let frame = frame?;
            frame.Initialize(None::<&IPropertyBag2>).ok()?;
            frame.SetSize(width, height).ok()?;
            let mut fmt = GUID_WICPixelFormat32bppBGRA;
            frame.SetPixelFormat(&mut fmt).ok()?;
            if fmt != GUID_WICPixelFormat32bppBGRA {
                return None;
            }
            frame.WritePixels(height, stride, &pixels).ok()?;
            frame.Commit().ok()?;
            encoder.Commit().ok()?;
        } else {
            let stride = width.checked_mul(3)?;
            let len = (stride as usize).checked_mul(height as usize)?;
            let mut bgr = Vec::new();
            bgr.try_reserve_exact(len).ok()?;
            if opaque {
                let converted =
                    WICConvertBitmapSource(&GUID_WICPixelFormat24bppBGR, source).ok()?;
                bgr.resize(len, 0);
                converted
                    .CopyPixels(std::ptr::null(), stride, &mut bgr)
                    .ok()?;
            } else {
                let bgra_stride = width.checked_mul(4)?;
                let bgra_len = (bgra_stride as usize).checked_mul(height as usize)?;
                let converted =
                    WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, source).ok()?;
                let mut pbgra = Vec::new();
                pbgra.try_reserve_exact(bgra_len).ok()?;
                pbgra.resize(bgra_len, 0);
                converted
                    .CopyPixels(std::ptr::null(), bgra_stride, &mut pbgra)
                    .ok()?;
                for px in pbgra.as_chunks::<4>().0 {
                    let bg = 255 - px[3];
                    bgr.push(px[0].saturating_add(bg));
                    bgr.push(px[1].saturating_add(bg));
                    bgr.push(px[2].saturating_add(bg));
                }
            }

            let encoder = wic
                .CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())
                .ok()?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache).ok()?;
            let mut frame = None;
            let mut props: Option<IPropertyBag2> = None;
            encoder.CreateNewFrame(&mut frame, &mut props).ok()?;
            let frame = frame?;
            if let Some(ref bag) = props {
                let mut prop_name: Vec<u16> = "ImageQuality\0".encode_utf16().collect();
                let desc = PROPBAG2 {
                    pstrName: PWSTR(prop_name.as_mut_ptr()),
                    ..Default::default()
                };
                let mut val = VARIANT::default();
                let inner = &mut *val.Anonymous.Anonymous;
                inner.vt = VT_R4;
                inner.Anonymous.fltVal = quality.0.clamp(0.0, 1.0);
                if let Err(e) = bag.Write(1, &desc, &val) {
                    log::warn!("cannot set WIC JPEG ImageQuality: {e}");
                }
            }
            frame.Initialize(props.as_ref()).ok()?;
            frame.SetSize(width, height).ok()?;
            let mut fmt = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut fmt).ok()?;
            if fmt != GUID_WICPixelFormat24bppBGR {
                return None;
            }
            frame.WritePixels(height, stride, &bgr).ok()?;
            frame.Commit().ok()?;
            encoder.Commit().ok()?;
        }

        let mut size = 0u64;
        stream.Seek(0, STREAM_SEEK_END, Some(&raw mut size)).ok()?;
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let byte_len = u32::try_from(size).ok().filter(|&n| n > 0)?;
        let mut out = Vec::new();
        out.try_reserve_exact(byte_len as usize).ok()?;
        out.resize(byte_len as usize, 0);
        let mut read = 0u32;
        stream
            .Read(out.as_mut_ptr().cast(), byte_len, Some(&raw mut read))
            .ok()
            .ok()?;
        if read == 0 {
            return None;
        }
        out.truncate(read as usize);
        Some((out, out_size))
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::picker::PickFormat;
    use windows::Win32::Graphics::Imaging::{
        GUID_ContainerFormatBmp, GUID_ContainerFormatTiff, GUID_WICPixelFormat32bppBGRA,
    };

    use super::*;

    fn px(w: i32, h: i32) -> Size<DevicePixels> {
        Size::new(DevicePixels(w), DevicePixels(h))
    }

    fn encode_wic_bytes(
        container: &GUID,
        format: &GUID,
        width: u32,
        height: u32,
        bpp: u32,
        pixels: &[u8],
    ) -> Vec<u8> {
        with_wic(|wic| {
            let wic = wic.expect("WIC factory");
            // SAFETY: COM initialized by `with_wic`; `pixels` holds `height`
            // rows of `width * bpp` bytes.
            unsafe {
                let stream = SHCreateMemStream(None).expect("mem stream");
                let encoder = wic
                    .CreateEncoder(container, std::ptr::null())
                    .expect("encoder");
                encoder
                    .Initialize(&stream, WICBitmapEncoderNoCache)
                    .expect("encoder init");
                let mut frame = None;
                encoder
                    .CreateNewFrame(&mut frame, std::ptr::null_mut())
                    .expect("new frame");
                let frame = frame.expect("frame");
                frame
                    .Initialize(None::<&IPropertyBag2>)
                    .expect("frame init");
                frame.SetSize(width, height).expect("frame size");
                let mut fmt = *format;
                frame.SetPixelFormat(&mut fmt).expect("pixel format");
                assert_eq!(fmt, *format);
                frame
                    .WritePixels(height, width * bpp, pixels)
                    .expect("write pixels");
                frame.Commit().expect("frame commit");
                encoder.Commit().expect("encoder commit");
                let mut size = 0u64;
                stream
                    .Seek(0, STREAM_SEEK_END, Some(&raw mut size))
                    .expect("seek end");
                stream.Seek(0, STREAM_SEEK_SET, None).expect("seek start");
                let mut out = vec![0u8; size as usize];
                let mut read = 0u32;
                stream
                    .Read(out.as_mut_ptr().cast(), size as u32, Some(&raw mut read))
                    .ok()
                    .expect("read stream");
                out.truncate(read as usize);
                out
            }
        })
    }

    fn insert_exif_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
        assert!(jpeg.starts_with(&[0xFF, 0xD8]));
        let mut app1 = Vec::with_capacity(36);
        app1.extend_from_slice(&[0xFF, 0xE1, 0x00, 0x22]);
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(b"II");
        app1.extend_from_slice(&42u16.to_le_bytes());
        app1.extend_from_slice(&8u32.to_le_bytes());
        app1.extend_from_slice(&1u16.to_le_bytes());
        app1.extend_from_slice(&0x0112u16.to_le_bytes());
        app1.extend_from_slice(&3u16.to_le_bytes());
        app1.extend_from_slice(&1u32.to_le_bytes());
        app1.extend_from_slice(&orientation.to_le_bytes());
        app1.extend_from_slice(&[0, 0]);
        app1.extend_from_slice(&0u32.to_le_bytes());

        let mut out = Vec::with_capacity(jpeg.len() + app1.len());
        out.extend_from_slice(&jpeg[..2]);
        out.extend_from_slice(&app1);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    fn decode_bgra_and_orientation(bytes: &[u8]) -> (u32, u32, u16, Vec<u8>) {
        with_wic(|wic| {
            let wic = wic.expect("WIC factory");
            // SAFETY: COM initialized by `with_wic`; `bytes` outlives COM objects.
            unsafe {
                let stream = wic.CreateStream().expect("stream");
                stream.InitializeFromMemory(bytes).expect("init stream");
                let decoder = wic
                    .CreateDecoderFromStream(
                        &stream,
                        std::ptr::null(),
                        WICDecodeMetadataCacheOnDemand,
                    )
                    .expect("decoder");
                let frame = decoder.GetFrame(0).expect("frame");
                let orientation = crate::image::exif_orientation(&frame);
                let converted =
                    WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, &frame).expect("convert");
                let (mut w, mut h) = (0, 0);
                converted.GetSize(&mut w, &mut h).expect("size");
                let stride = w * 4;
                let mut data = vec![0u8; (stride * h) as usize];
                converted
                    .CopyPixels(std::ptr::null(), stride, &mut data)
                    .expect("copy pixels");
                (w, h, orientation, data)
            }
        })
    }

    fn sample_pixel_rgb(bgra: &[u8], width: u32, x: u32, y: u32) -> (u8, u8, u8) {
        let i = ((y * width + x) * 4) as usize;
        (bgra[i + 2], bgra[i + 1], bgra[i])
    }

    fn sample_pixel_bgra(bgra: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * width + x) * 4) as usize;
        [bgra[i], bgra[i + 1], bgra[i + 2], bgra[i + 3]]
    }

    fn textured_bgr(width: u32, height: u32) -> Vec<u8> {
        let mut bgr = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                let r = (((x * 37) ^ (y * 17)) & 0xFF) as u8;
                let g = ((x * 13 + y * 53) & 0xFF) as u8;
                let b = ((x.wrapping_mul(y) ^ 0xA5) & 0xFF) as u8;
                bgr.extend_from_slice(&[b, g, r]);
            }
        }
        bgr
    }

    /// Four high-contrast solid quadrants (raw image space):
    /// top-left red, top-right green, bottom-left blue, bottom-right yellow.
    fn quadrant_bgr(width: u32, height: u32) -> Vec<u8> {
        let mut bgr = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                let color = match (x < width / 2, y < height / 2) {
                    (true, true) => [0, 0, 255],
                    (false, true) => [0, 255, 0],
                    (true, false) => [255, 0, 0],
                    (false, false) => [0, 255, 255],
                };
                bgr.extend_from_slice(&color);
            }
        }
        bgr
    }

    fn is_dominant(rgb: (u8, u8, u8), expected: (u8, u8, u8)) -> bool {
        let dr = rgb.0.abs_diff(expected.0);
        let dg = rgb.1.abs_diff(expected.1);
        let db = rgb.2.abs_diff(expected.2);
        dr < 45 && dg < 45 && db < 45
    }

    /// Minimal GIF89a with a larger logical screen than its single image frame.
    fn subrect_gif(canvas_w: u16, canvas_h: u16, x: u16, y: u16, w: u16, h: u16) -> Vec<u8> {
        let mut gif = Vec::new();
        gif.extend_from_slice(b"GIF89a");
        gif.extend_from_slice(&canvas_w.to_le_bytes());
        gif.extend_from_slice(&canvas_h.to_le_bytes());
        gif.push(0x80); // Global Color Table, 2 colors.
        gif.push(0); // Background index 0.
        gif.push(0); // Aspect ratio.
        // Color 0: red, color 1: blue.
        gif.extend_from_slice(&[255, 0, 0, 0, 0, 255]);
        // Image descriptor for the sub-rectangle.
        gif.push(0x2C);
        gif.extend_from_slice(&x.to_le_bytes());
        gif.extend_from_slice(&y.to_le_bytes());
        gif.extend_from_slice(&w.to_le_bytes());
        gif.extend_from_slice(&h.to_le_bytes());
        gif.push(0x00); // No local color table.
        // LZW min code size = 2; emit a clear code before each pixel so the
        // dictionary never grows past 3-bit codes.
        let count = (w as usize) * (h as usize);
        gif.push(2);
        let mut codes = Vec::with_capacity(count * 2 + 2);
        for _ in 0..count {
            codes.push(4u8); // clear
            codes.push(1u8); // color 1 (blue)
        }
        codes.push(4u8); // clear
        codes.push(5u8); // EOI
        let mut bits = 0u32;
        let mut nbits = 0u8;
        let mut payload = Vec::new();
        for code in codes {
            bits |= u32::from(code) << nbits;
            nbits += 3;
            while nbits >= 8 {
                payload.push(bits as u8);
                bits >>= 8;
                nbits -= 8;
            }
        }
        if nbits > 0 {
            payload.push(bits as u8);
        }
        for chunk in payload.chunks(255) {
            gif.push(chunk.len() as u8);
            gif.extend_from_slice(chunk);
        }
        gif.push(0); // Block terminator.
        gif.push(0x3B); // Trailer.
        gif
    }

    fn minimal_heic_bytes(width: u32, height: u32) -> Vec<u8> {
        fn box_bytes(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(8 + payload.len());
            out.extend_from_slice(&(8u32 + payload.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(payload);
            out
        }
        let ftyp = box_bytes(b"ftyp", b"heic\x00\x00\x00\x00heic");
        let mut ispe_payload = Vec::with_capacity(12);
        ispe_payload.extend_from_slice(&[0, 0, 0, 0]);
        ispe_payload.extend_from_slice(&width.to_be_bytes());
        ispe_payload.extend_from_slice(&height.to_be_bytes());
        let ispe = box_bytes(b"ispe", &ispe_payload);
        let ipco = box_bytes(b"ipco", &ispe);
        let iprp = box_bytes(b"iprp", &ipco);
        let mut meta_payload = Vec::with_capacity(4 + iprp.len());
        meta_payload.extend_from_slice(&[0, 0, 0, 0]);
        meta_payload.extend_from_slice(&iprp);
        let meta = box_bytes(b"meta", &meta_payload);
        let mut out = Vec::with_capacity(ftyp.len() + meta.len());
        out.extend_from_slice(&ftyp);
        out.extend_from_slice(&meta);
        out
    }

    #[test]
    fn keeps_compatible_jpeg_and_png_without_reencoding() {
        let jpeg = encode_wic_bytes(
            &GUID_ContainerFormatJpeg,
            &GUID_WICPixelFormat24bppBGR,
            16,
            12,
            3,
            &textured_bgr(16, 12),
        );
        let png = encode_wic_bytes(
            &GUID_ContainerFormatPng,
            &GUID_WICPixelFormat32bppBGRA,
            10,
            8,
            4,
            &vec![255; 10 * 8 * 4],
        );
        let request = PickRequest::default();
        with_wic(|wic| {
            let jpeg_file =
                prepare_with_wic(wic, jpeg.clone(), "photo.jpeg", &request).expect("jpeg");
            assert_eq!(jpeg_file.mime, "image/jpeg");
            assert_eq!(jpeg_file.name, "photo.jpeg");
            assert_eq!(jpeg_file.size, px(16, 12));
            assert_eq!(&jpeg_file.data[..], jpeg.as_slice());

            let png_file = prepare_with_wic(wic, png.clone(), "icon.png", &request).expect("png");
            assert_eq!(png_file.mime, "image/png");
            assert_eq!(png_file.name, "icon.png");
            assert_eq!(png_file.size, px(10, 8));
            assert_eq!(&png_file.data[..], png.as_slice());
        });
    }

    #[test]
    fn reports_exif_oriented_size_when_kept_and_rotates_upright_when_reencoded() {
        let (w, h) = (32, 64);
        let raw_jpeg = encode_wic_bytes(
            &GUID_ContainerFormatJpeg,
            &GUID_WICPixelFormat24bppBGR,
            w,
            h,
            3,
            &quadrant_bgr(w, h),
        );
        let red = (255, 0, 0);
        let green = (0, 255, 0);
        let blue = (0, 0, 255);
        let yellow = (255, 255, 0);
        let cases = [
            // (orientation, expected_w, expected_h, TL, TR, BL, BR)
            (1, 32, 64, red, green, blue, yellow),
            (2, 32, 64, green, red, yellow, blue),
            (3, 32, 64, yellow, blue, green, red),
            (4, 32, 64, blue, yellow, red, green),
            (5, 64, 32, red, blue, green, yellow),
            (6, 64, 32, blue, red, yellow, green),
            (7, 64, 32, yellow, green, blue, red),
            (8, 64, 32, green, yellow, red, blue),
        ];

        with_wic(|wic| {
            for (orientation, exp_w, exp_h, tl, tr, bl, br) in cases {
                let oriented = insert_exif_orientation(&raw_jpeg, orientation);

                // Kept: reports oriented size and retains original bytes.
                let kept =
                    prepare_with_wic(wic, oriented.clone(), "pic.jpg", &PickRequest::default())
                        .expect("kept");
                assert_eq!(kept.size, px(exp_w as i32, exp_h as i32));
                assert_eq!(&kept.data[..], oriented.as_slice());

                // Scaled: rotates pixels upright and strips EXIF orientation.
                let mut scale_req = PickRequest::default();
                scale_req.max_dimension = Some(DevicePixels(32));
                let scaled =
                    prepare_with_wic(wic, oriented.clone(), "pic.jpg", &scale_req).expect("scaled");
                let (sw, sh) = if exp_w > exp_h { (32, 16) } else { (16, 32) };
                assert_eq!(scaled.mime, "image/jpeg");
                assert_eq!(scaled.size, px(sw as i32, sh as i32));
                let (dw, dh, out_ori, bgra) = decode_bgra_and_orientation(&scaled.data);
                assert_eq!((dw, dh, out_ori), (sw, sh, 1));
                let (x0, x1) = (2, sw - 3);
                let (y0, y1) = (2, sh - 3);
                assert!(
                    is_dominant(sample_pixel_rgb(&bgra, dw, x0, y0), tl),
                    "orientation {orientation} scaled TL got {:?}",
                    sample_pixel_rgb(&bgra, dw, x0, y0)
                );
                assert!(
                    is_dominant(sample_pixel_rgb(&bgra, dw, x1, y0), tr),
                    "orientation {orientation} scaled TR got {:?}",
                    sample_pixel_rgb(&bgra, dw, x1, y0)
                );
                assert!(
                    is_dominant(sample_pixel_rgb(&bgra, dw, x0, y1), bl),
                    "orientation {orientation} scaled BL got {:?}",
                    sample_pixel_rgb(&bgra, dw, x0, y1)
                );
                assert!(
                    is_dominant(sample_pixel_rgb(&bgra, dw, x1, y1), br),
                    "orientation {orientation} scaled BR got {:?}",
                    sample_pixel_rgb(&bgra, dw, x1, y1)
                );

                // Quality-only re-encode: same oriented size, upright pixels, EXIF stripped.
                let mut qual_req = PickRequest::default();
                qual_req.quality = Some(Percentage(0.95));
                let reenc =
                    prepare_with_wic(wic, oriented, "pic.jpg", &qual_req).expect("reencoded");
                assert_eq!(reenc.size, px(exp_w as i32, exp_h as i32));
                let (dw, dh, out_ori, _) = decode_bgra_and_orientation(&reenc.data);
                assert_eq!((dw, dh, out_ori), (exp_w, exp_h, 1));
            }
        });
    }

    #[test]
    fn scales_png_keeping_png_format_and_transparency() {
        let (w, h) = (40u32, 20u32);
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                if x < w / 2 {
                    // Pure transparent on the left half.
                    bgra[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
                } else {
                    // Bright red with semi-transparency on the right half.
                    bgra[i..i + 4].copy_from_slice(&[0, 0, 255, 128]);
                }
            }
        }
        let png = encode_wic_bytes(
            &GUID_ContainerFormatPng,
            &GUID_WICPixelFormat32bppBGRA,
            w,
            h,
            4,
            &bgra,
        );
        with_wic(|wic| {
            // Quality alone does not re-encode PNG.
            let mut qual_req = PickRequest::default();
            qual_req.quality = Some(Percentage(0.4));
            let kept =
                prepare_with_wic(wic, png.clone(), "sprite.png", &qual_req).expect("kept png");
            assert_eq!(&kept.data[..], png.as_slice());

            // maxDimension scales PNG and keeps PNG format and straight alpha.
            let mut scale_req = PickRequest::default();
            scale_req.max_dimension = Some(DevicePixels(20));
            let scaled = prepare_with_wic(wic, png, "sprite.png", &scale_req).expect("scaled png");
            assert_eq!(scaled.mime, "image/png");
            assert_eq!(scaled.name, "sprite.png");
            assert_eq!(scaled.size, px(20, 10));
            let (dw, dh, _, out) = decode_bgra_and_orientation(&scaled.data);
            assert_eq!((dw, dh), (20, 10));
            let left = sample_pixel_bgra(&out, dw, 2, 5);
            assert_eq!(left[3], 0, "transparent side stayed transparent");
            let right = sample_pixel_bgra(&out, dw, 17, 5);
            assert!(
                right[3] >= 120 && right[3] <= 136,
                "alpha preserved: {right:?}"
            );
            assert!(
                right[2] > 230 && right[1] < 20 && right[0] < 20,
                "straight RGB preserved without darkening: {right:?}"
            );
        });
    }

    #[test]
    fn reencodes_jpeg_honoring_quality() {
        let (w, h) = (128u32, 96u32);
        let jpeg = encode_wic_bytes(
            &GUID_ContainerFormatJpeg,
            &GUID_WICPixelFormat24bppBGR,
            w,
            h,
            3,
            &textured_bgr(w, h),
        );
        with_wic(|wic| {
            let mut low_req = PickRequest::default();
            low_req.quality = Some(Percentage(0.2));
            let low = prepare_with_wic(wic, jpeg.clone(), "tex.jpg", &low_req).expect("low");

            let mut high_req = PickRequest::default();
            high_req.quality = Some(Percentage(0.95));
            let high = prepare_with_wic(wic, jpeg, "tex.jpg", &high_req).expect("high");

            assert_eq!(low.mime, "image/jpeg");
            assert_eq!(high.mime, "image/jpeg");
            assert_eq!(low.size, px(w as i32, h as i32));
            assert_eq!(high.size, px(w as i32, h as i32));
            assert!(
                low.data.len() < high.data.len(),
                "expected quality 0.2 ({}) < quality 0.95 ({})",
                low.data.len(),
                high.data.len()
            );
        });
    }

    #[test]
    fn converts_bmp_and_tiff_in_compatible_mode_and_keeps_in_current_mode() {
        let bmp = encode_wic_bytes(
            &GUID_ContainerFormatBmp,
            &GUID_WICPixelFormat24bppBGR,
            24,
            12,
            3,
            &quadrant_bgr(24, 12),
        );
        // Transparent TIFF: left half transparent, right half solid blue.
        let (tw, th) = (24u32, 12u32);
        let mut tiff_bgra = vec![0u8; (tw * th * 4) as usize];
        for y in 0..th {
            for x in 0..tw {
                let i = ((y * tw + x) * 4) as usize;
                if x < tw / 2 {
                    tiff_bgra[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
                } else {
                    tiff_bgra[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
                }
            }
        }
        let tiff = encode_wic_bytes(
            &GUID_ContainerFormatTiff,
            &GUID_WICPixelFormat32bppBGRA,
            tw,
            th,
            4,
            &tiff_bgra,
        );

        with_wic(|wic| {
            let compatible = PickRequest::default();
            let bmp_jpg =
                prepare_with_wic(wic, bmp.clone(), "scan.bmp", &compatible).expect("bmp->jpg");
            assert_eq!(bmp_jpg.mime, "image/jpeg");
            assert_eq!(bmp_jpg.name, "scan.jpg");
            assert_eq!(bmp_jpg.size, px(24, 12));
            assert!(bmp_jpg.data.starts_with(&[0xFF, 0xD8]));

            let tiff_jpg =
                prepare_with_wic(wic, tiff.clone(), "layer.tif", &compatible).expect("tiff->jpg");
            assert_eq!(tiff_jpg.mime, "image/jpeg");
            assert_eq!(tiff_jpg.name, "layer.jpg");
            assert_eq!(tiff_jpg.size, px(24, 12));
            let (dw, _, _, decoded) = decode_bgra_and_orientation(&tiff_jpg.data);
            let transparent_side = sample_pixel_rgb(&decoded, dw, 3, 6);
            assert!(
                is_dominant(transparent_side, (255, 255, 255)),
                "transparent TIFF must composite over white, got {transparent_side:?}"
            );
            let blue_side = sample_pixel_rgb(&decoded, dw, 20, 6);
            assert!(
                is_dominant(blue_side, (0, 0, 255)),
                "opaque side preserved, got {blue_side:?}"
            );

            let mut current = PickRequest::default();
            current.format = PickFormat::Current;
            let kept_bmp =
                prepare_with_wic(wic, bmp.clone(), "scan.bmp", &current).expect("kept bmp");
            assert_eq!(kept_bmp.mime, "image/bmp");
            assert_eq!(kept_bmp.name, "scan.bmp");
            assert_eq!(&kept_bmp.data[..], bmp.as_slice());

            current.max_dimension = Some(DevicePixels(12));
            let scaled_bmp = prepare_with_wic(wic, bmp, "scan.bmp", &current).expect("scaled bmp");
            assert_eq!(scaled_bmp.mime, "image/jpeg");
            assert_eq!(scaled_bmp.name, "scan.jpg");
            assert_eq!(scaled_bmp.size, px(12, 6));
        });
    }

    #[test]
    fn gif_keeps_logical_size_and_scales_subframe_gif_to_jpeg() {
        let gif = subrect_gif(40, 20, 8, 4, 16, 12);
        with_wic(|wic| {
            let kept = prepare_with_wic(wic, gif.clone(), "anim.gif", &PickRequest::default())
                .expect("kept gif");
            assert_eq!(kept.mime, "image/gif");
            assert_eq!(kept.size, px(40, 20));
            assert_eq!(&kept.data[..], gif.as_slice());

            let mut scale_req = PickRequest::default();
            scale_req.max_dimension = Some(DevicePixels(20));
            let scaled = prepare_with_wic(wic, gif, "anim.gif", &scale_req).expect("scaled gif");
            assert_eq!(scaled.mime, "image/jpeg");
            assert_eq!(scaled.name, "anim.jpg");
            assert_eq!(scaled.size, px(20, 10));
            assert!(scaled.data.starts_with(&[0xFF, 0xD8]));
            let (dw, dh, _, out) = decode_bgra_and_orientation(&scaled.data);
            assert_eq!((dw, dh), (20, 10));
            let inside = sample_pixel_rgb(&out, dw, 8, 5);
            let outside = sample_pixel_rgb(&out, dw, 1, 1);
            assert!(
                is_dominant(inside, (0, 0, 255)),
                "subrect GIF inside pixel got {inside:?}, outside got {outside:?}"
            );
            assert!(
                is_dominant(outside, (255, 255, 255)),
                "subrect GIF outside pixel got {outside:?}, inside got {inside:?}"
            );
        });
    }

    #[cfg(feature = "webp")]
    #[test]
    fn image_crate_fallback_scales_webp_without_wic_codec() {
        let (w, h) = (32u32, 16u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                if x < w / 2 {
                    rgba[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
                } else {
                    rgba[i..i + 4].copy_from_slice(&[0, 255, 0, 255]);
                }
            }
        }
        let mut webp = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut webp)
            .encode(&rgba, w, h, image::ExtendedColorType::Rgba8)
            .expect("encode webp");

        with_wic(|wic| {
            let wic = wic.expect("WIC factory");
            let probed = probe_image_crate(&webp, "shot.webp").expect("probe webp");
            assert_eq!(probed, ("image/webp", px(32, 16)));
            let source = Picked {
                wic: Some(wic),
                bytes: webp,
                mime: probed.0,
                size: probed.1,
                decoder: Decoder::ImageCrate,
            };
            let mut req = PickRequest::default();
            req.max_dimension = Some(DevicePixels(16));
            let file = nsh_core::picker::prepare_image(source, "shot.webp", &req).expect("scaled");
            assert_eq!(file.mime, "image/jpeg");
            assert_eq!(file.name, "shot.jpg");
            assert_eq!(file.size, px(16, 8));
            let (dw, dh, _, out) = decode_bgra_and_orientation(&file.data);
            assert_eq!((dw, dh), (16, 8));
            assert!(is_dominant(
                sample_pixel_rgb(&out, dw, 2, 4),
                (255, 255, 255)
            ));
            assert!(is_dominant(sample_pixel_rgb(&out, dw, 13, 4), (0, 255, 0)));
        });
    }

    #[test]
    fn handles_missing_codec_heic_gracefully_and_rejects_corrupt_bytes() {
        let heic = minimal_heic_bytes(400, 300);
        with_wic(|wic| {
            // `Current` keeps the original HEIC bytes with its header size.
            let mut current = PickRequest::default();
            current.format = PickFormat::Current;
            let kept =
                prepare_with_wic(wic, heic.clone(), "IMG_1.HEIC", &current).expect("kept heic");
            assert_eq!(kept.mime, "image/heic");
            assert_eq!(kept.name, "IMG_1.HEIC");
            assert_eq!(kept.size, px(400, 300));
            assert_eq!(&kept.data[..], heic.as_slice());

            // `Compatible` requires conversion; without a HEIC codec it returns None
            // rather than leaking an unencoded HEIC.
            assert!(prepare_with_wic(wic, heic, "IMG_1.HEIC", &PickRequest::default()).is_none());

            // Corrupt bytes are always rejected.
            assert!(
                prepare_with_wic(
                    wic,
                    b"not an image at all".to_vec(),
                    "bad.jpg",
                    &PickRequest::default()
                )
                .is_none()
            );
            assert!(
                prepare_with_wic(wic, Vec::new(), "empty.png", &PickRequest::default()).is_none()
            );
        });
    }

    #[test]
    fn prepare_files_respects_limit_preserves_order_and_last_modified() {
        let dir = std::env::temp_dir().join(format!("nsh-win-picker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let a = dir.join("first.bmp");
        let bad = dir.join("bad.png");
        let b = dir.join("second.png");
        let c = dir.join("third.jpg");
        let bmp = encode_wic_bytes(
            &GUID_ContainerFormatBmp,
            &GUID_WICPixelFormat24bppBGR,
            10,
            10,
            3,
            &quadrant_bgr(10, 10),
        );
        let png = encode_wic_bytes(
            &GUID_ContainerFormatPng,
            &GUID_WICPixelFormat32bppBGRA,
            8,
            6,
            4,
            &[255; 8 * 6 * 4],
        );
        let jpeg = encode_wic_bytes(
            &GUID_ContainerFormatJpeg,
            &GUID_WICPixelFormat24bppBGR,
            12,
            8,
            3,
            &textured_bgr(12, 8),
        );
        std::fs::write(&a, &bmp).expect("write a");
        std::fs::write(&bad, b"garbage").expect("write bad");
        std::fs::write(&b, &png).expect("write b");
        std::fs::write(&c, &jpeg).expect("write c");

        let req = PickRequest::new(true, 3);
        let files = prepare_files(&[a, bad, b, c], &req);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(files.len(), 2);
        assert_eq!(
            (files[0].name.as_str(), files[0].mime.as_str()),
            ("first.jpg", "image/jpeg")
        );
        assert_eq!(
            (files[1].name.as_str(), files[1].mime.as_str()),
            ("second.png", "image/png")
        );
        assert!(files[0].last_modified.is_some());
        assert!(files[1].last_modified.is_some());
    }

    #[test]
    fn dialog_extensions_cover_all_supported_image_formats() {
        let mut expected = [
            "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "avif", "tif", "tiff", "bmp",
            "jpe",
        ];
        let mut actual = EXTENSIONS;
        expected.sort_unstable();
        actual.sort_unstable();
        assert_eq!(actual, expected);
    }
}
