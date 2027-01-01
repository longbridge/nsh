//! Image views: loading (`asset:/`, files, HTTP; `data:` URIs and `blob:`
//! URLs, whose bytes the source carries), decoding into
//! Direct2D bitmaps, drawing with the resize mode, tint, blur and
//! placeholder.
//!
//! Loads go through the core's shared loader and decoded images
//! ([`nsh_core::image::Images`], `docs/dev/images.md`): one read per source
//! in flight, reads and decodes on their own pools, the encoded bytes and
//! failures remembered, and pictures kept in the process's image budget,
//! leased by the views that show them. An image decodes at the size its
//! view shows it ([`Want`]: the size bucket covering its box in device
//! pixels, never above its natural size nor [`MAX_DIMENSION`] a side):
//! with WIC (COM initialized on each decoding thread) for PNG / JPEG /
//! BMP / TIFF / ICO / HEIF / WebP when a codec is installed, shrunk by
//! WIC's scaler and oriented from EXIF metadata (an icon's frame that fits:
//! [`icon_frame`]); GIF and WebP animations, and what WIC cannot read, with
//! the `image` crate (WebP with the feature `webp`: without it only WIC reads
//! one). A view that grows past its bucket loads the next one.
//! SVG images (sniffed from their bytes) are drawn by [`nsh_core::svg`] at
//! the bucket's size; their picture keeps their intrinsic size in points,
//! which they are laid out with and report. Canvases draw them as their
//! rasterized bitmap ([`load_bitmap`]).
//!
//! A [`Frame`] keeps its pixels (premultiplied BGRA) and makes its Direct2D
//! bitmap when first drawn, on each UI thread that draws it (a bitmap is a
//! device resource, and each UI thread has its own device: after a device
//! loss [`crate::gfx::generation`] changes, and when every window on the
//! thread hides [`crate::gfx::trim`] drops the thread's cached bitmaps, so
//! the bitmap is made again from the pixels on the next draw). The bitmap
//! counts in its picture's entry once made
//! ([`nsh_core::image::MemoryCache::add_cost`]; once, however many threads
//! made one) and goes with it: evicting a picture releases its bitmaps on
//! every thread that holds one. Bitmaps are
//! 96 DPI, so one image pixel is one point; a file named `…@2x.png` (or a
//! source with a declared size) has its natural size scaled accordingly,
//! as on iOS.
//!
//! Animated GIF and WebP images decode every frame with
//! [`nsh_core::image::animation`] (composited, with its delay, as browsers
//! and iOS time them: under 20ms, 100ms; ones too large to keep decoded
//! stream at the size shown) and play their loop count. A view advances its frames with a thread
//! timer at each frame's delay, not on the frame ticker (a 10 fps GIF need
//! not keep the ticker running at the display's rate), measured on the
//! monotonic clock so delays do not drift. Playback pauses when the view
//! was not drawn since its last frame change (it is hidden, off a stack's
//! top screen, removed, or the window is minimized) and resumes, on the
//! frame it was, when it is drawn again. `onLoad` comes once per load.
//!
//! `blurRadius` is a Direct2D Gaussian blur at draw time, in points, with
//! a hard border so the edges stay opaque. `tintColor` draws the color
//! through the image's alpha (a color matrix). The `placeholder` shows until
//! the image arrives (and stays on error); an image that had to load then
//! fades in over `fadeDuration` (default 0, as iOS).

use std::{
    any::Any,
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc, LazyLock, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::LocalKey,
    time::{Duration, Instant},
};

pub use nsh_core::image::loader::AssetBase;
use nsh_core::{
    Command, EventKind, EventPayload, ImageData, ImageOptions, ImageSource, NodeId, ObjectPosition,
    PayloadValue, ResizeMode,
    geometry::{DevicePixels, Points, Size, size},
    image::{
        DiskCache, Frames, Images, Key, Lease, Natural, Request, Target, Want,
        animation::{self, Animation},
        loader::{Context, Priority, Ticket, loader},
    },
};
use rustc_hash::FxHashMap;
use windows::{
    Win32::{
        Foundation::{
            E_FAIL, HWND, WINCODEC_ERR_COMPONENTINITIALIZEFAILURE, WINCODEC_ERR_COMPONENTNOTFOUND,
        },
        Graphics::{
            Direct2D::{
                CLSID_D2D1ColorMatrix, CLSID_D2D1GaussianBlur,
                Common::{
                    D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BORDER_MODE_HARD,
                    D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D1_PIXEL_FORMAT,
                },
                D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_PROPERTIES1,
                D2D1_COLORMATRIX_PROP_COLOR_MATRIX, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE,
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION, D2D1_INTERPOLATION_MODE,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_PROPERTY_TYPE_ENUM,
                D2D1_PROPERTY_TYPE_FLOAT, D2D1_PROPERTY_TYPE_MATRIX_5X4, ID2D1Bitmap1,
                ID2D1CommandList, ID2D1DeviceContext, ID2D1Effect, ID2D1Image,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Imaging::{
                CLSID_WICImagingFactory, GUID_WICPixelFormat8bppGray, GUID_WICPixelFormat24bppBGR,
                GUID_WICPixelFormat24bppRGB, GUID_WICPixelFormat32bppBGR,
                GUID_WICPixelFormat32bppPBGRA, GUID_WICPixelFormat32bppRGB, IWICBitmapDecoder,
                IWICBitmapFrameDecode, IWICBitmapSource, IWICImagingFactory,
                WICBitmapInterpolationModeFant, WICBitmapTransformFlipHorizontal,
                WICBitmapTransformFlipVertical, WICBitmapTransformOptions,
                WICBitmapTransformRotate90, WICBitmapTransformRotate180,
                WICBitmapTransformRotate270, WICConvertBitmapSource,
                WICDecodeMetadataCacheOnDemand,
            },
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
                StructuredStorage::{PROPVARIANT, PropVariantClear},
            },
            Variant::{VT_I2, VT_I4, VT_INT, VT_UI1, VT_UI2, VT_UI4, VT_UINT},
        },
        UI::WindowsAndMessaging::{KillTimer, SetTimer},
    },
    core::{Error, GUID, HRESULT, Interface, w},
};
use windows_numerics::Matrix3x2;

use crate::{
    geom::Mat4,
    render::{DrawCx, rect_f},
    surface::Surface,
    view::{NshView, ViewState},
    window::UiThread,
};

/// The longest side of a decoded image, in pixels: larger images are
/// scaled down as they decode (every Direct3D 10+ device draws bitmaps
/// this big, and one this size already takes 256 MB).
const MAX_DIMENSION: u32 = 8192;

/// The most a still image WIC does not read takes decoded by the `image`
/// crate: over a photo of 200 megapixels. A file tells its size in a few
/// bytes, and the decoder makes all of it.
pub(crate) const MAX_STILL_BYTES: u64 = 1 << 30;

/// Reads `asset:/…` files for the engine (fonts), on the engine thread.
pub(crate) struct AssetReader(pub(crate) Option<AssetBase>);

impl nsh_engine::Assets for AssetReader {
    fn read(&self, uri: &str) -> Result<Vec<u8>, String> {
        if !uri.starts_with("asset:/") {
            return Err(format!("not an asset URI: {uri}"));
        }
        let context = Context {
            asset_base: self.0.clone(),
            ..Context::default()
        };
        match context.resolve(uri) {
            Some(location) => {
                nsh_core::image::loader::read_now(&location, &context).map(|b| b.to_vec())
            }
            None => Err(format!("{uri}: no asset location configured")),
        }
    }

    fn base(&self) -> Option<AssetBase> {
        self.0.clone()
    }
}

/// The disk cache of what this surface's images download (`None`: none).
pub(crate) fn set_disk_cache(surface: &Surface, cache: Option<DiskCache>) {
    *surface.image_cache.borrow_mut() = cache;
}

/// Where this surface's images resolve `asset:/` URIs.
pub(crate) fn set_asset_base(surface: &Rc<Surface>, base: Option<AssetBase>) {
    *surface.asset_base.borrow_mut() = base;
}

/// What a load of `uri` for `surface` goes through: its asset base and,
/// for remote images, its disk cache (`asset:/` URIs, served by the dev
/// server during development, change as the app does: never kept).
/// Surfaces here keep no access policy: redirects are allowed anywhere
/// but from `https` down to `http`, as before.
fn context(surface: &Surface, uri: &str) -> Context {
    let remote = uri.starts_with("http://") || uri.starts_with("https://");
    Context {
        asset_base: surface.asset_base.borrow().clone(),
        read_asset: None,
        access: surface.native.access(),
        media_files: surface.media_files.borrow().clone(),
        disk: remote
            .then(|| surface.image_cache.borrow().clone())
            .flatten(),
        transport: None,
    }
}

/// Decoded pixels: premultiplied BGRA, rows packed.
struct Pixels {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl Pixels {
    /// Straight RGBA (the `image` crate's) as premultiplied BGRA.
    fn from_rgba(rgba: image::RgbaImage) -> Pixels {
        let (width, height) = rgba.dimensions();
        let mut data = rgba.into_raw();
        premultiply_bgra(&mut data);
        Pixels {
            width,
            height,
            data,
        }
    }
}

/// Converts straight RGBA pixels to premultiplied BGRA in place.
fn premultiply_bgra(data: &mut [u8]) {
    let mul = |c: u8, a: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
    for px in data.as_chunks_mut::<4>().0 {
        let (r, g, b, a) = (px[0], px[1], px[2], px[3]);
        px[0] = mul(b, a);
        px[1] = mul(g, a);
        px[2] = mul(r, a);
    }
}

thread_local! {
    /// This UI thread's Direct2D bitmaps by frame, with the device
    /// generation each was made in.
    static BITMAPS: RefCell<FxHashMap<u64, (u64, ID2D1Bitmap1)>> = RefCell::default();
}

/// One decoded image (or frame): its pixels, and its Direct2D bitmap on
/// the UI threads that drew it.
pub(crate) struct Frame {
    pixels: Pixels,
    /// Names its bitmap in [`BITMAPS`].
    id: u64,
    /// The decoded entry it belongs to, which its bitmap counts in (set
    /// once it is loaded).
    key: OnceLock<Key>,
    /// It has a bitmap (or had one, released since).
    drawn: AtomicBool,
    /// The UI threads holding a bitmap of it: the cache is shared by the
    /// process, so frames may be drawn on several threads, each with its
    /// own [`BITMAPS`].
    bitmap_threads: Mutex<Vec<UiThread>>,
    /// Its bitmap's bytes were added to its entry's cost.
    counted: AtomicBool,
}

impl Frame {
    fn new(pixels: Pixels) -> Arc<Frame> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Arc::new(Frame {
            pixels,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            key: OnceLock::new(),
            drawn: AtomicBool::new(false),
            bitmap_threads: Mutex::new(Vec::new()),
            counted: AtomicBool::new(false),
        })
    }

    /// A frame of premultiplied BGRA pixels, rows packed.
    #[cfg(test)]
    pub(crate) fn from_bgra(width: u32, height: u32, data: Vec<u8>) -> Arc<Frame> {
        Frame::new(Pixels {
            width,
            height,
            data,
        })
    }

    /// Its size in pixels (one point each, at 96 DPI).
    pub(crate) fn size(&self) -> (u32, u32) {
        (self.pixels.width, self.pixels.height)
    }

    /// Its pixels: premultiplied BGRA, rows packed.
    pub(crate) fn data(&self) -> &[u8] {
        &self.pixels.data
    }

    /// Its bitmap on `dc`'s device, made on first use and again after a
    /// device loss or [`crate::gfx::trim`] (UI thread).
    pub(crate) fn bitmap(&self, dc: &ID2D1DeviceContext) -> Option<ID2D1Bitmap1> {
        let generation = crate::gfx::generation();
        let made = BITMAPS.with_borrow(|b| {
            b.get(&self.id)
                .filter(|(g, _)| *g == generation)
                .map(|(_, b)| b.clone())
        });
        if made.is_some() {
            return made;
        }
        let p = &self.pixels;
        if p.data.is_empty() {
            // The bitmap was all it had ([`Self::bitmap_alone`]).
            return None;
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        let size = D2D_SIZE_U {
            width: p.width,
            height: p.height,
        };
        // SAFETY: `data` holds `height` rows of `width * 4` bytes.
        let made =
            unsafe { dc.CreateBitmap(size, Some(p.data.as_ptr().cast()), p.width * 4, &props) };
        match made {
            Ok(b) => {
                BITMAPS.with_borrow_mut(|m| m.insert(self.id, (generation, b.clone())));
                {
                    let ui = UiThread::current();
                    let mut threads = self
                        .bitmap_threads
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if !threads.contains(&ui) {
                        threads.push(ui);
                    }
                }
                self.drawn.store(true, Ordering::Relaxed);
                // The GPU copy counts in the budget, once: one made again
                // after a device loss replaces the lost one.
                if let Some(key) = self.key.get()
                    && !self.counted.swap(true, Ordering::Relaxed)
                {
                    images().memory().add_cost(key, p.data.len() as isize);
                }
                Some(b)
            }
            Err(e) => {
                log::warn!(
                    "image: cannot create a {}x{} bitmap: {e}",
                    p.width,
                    p.height
                );
                None
            }
        }
    }

    /// A frame of the bitmap this one has on this UI thread, without its
    /// pixels: it draws until the device is lost. `None` before it was drawn
    /// here.
    fn bitmap_alone(&self) -> Option<Arc<Frame>> {
        let generation = crate::gfx::generation();
        let made = BITMAPS.with_borrow(|b| b.get(&self.id).cloned())?;
        if made.0 != generation {
            return None;
        }
        let frame = Frame::new(Pixels {
            data: Vec::new(),
            ..self.pixels
        });
        BITMAPS.with_borrow_mut(|b| b.insert(frame.id, made));
        frame
            .bitmap_threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(UiThread::current());
        frame.drawn.store(true, Ordering::Relaxed);
        Some(frame)
    }

    /// Releases its bitmaps, each on the UI thread that holds it (any
    /// thread; a frame drawn again makes it again).
    fn release(&self) {
        if self.drawn.swap(false, Ordering::Relaxed) {
            let id = self.id;
            let threads = std::mem::take(
                &mut *self
                    .bitmap_threads
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()),
            );
            for ui in threads {
                ui.invoke(move || {
                    BITMAPS.with_borrow_mut(|m| m.remove(&id));
                });
            }
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        self.release();
    }
}

/// A decoded image.
#[derive(Clone)]
struct Picture {
    /// The image, or an animation's first frame.
    frame: Arc<Frame>,
    animation: Option<Arc<Animation<Arc<Frame>>>>,
    /// Its own size (an SVG's in points: what it lays out at and reports,
    /// whatever its file name says), whatever size it was decoded at.
    natural: Natural,
}

impl Picture {
    fn still(pixels: Pixels, natural: Natural) -> Picture {
        Picture {
            frame: Frame::new(pixels),
            animation: None,
            natural,
        }
    }

    /// Its frames kept decoded: the image, every frame of its animation, or
    /// the first frame of one that streams.
    fn frames(&self) -> &[Arc<Frame>] {
        match self.animation.as_deref().map(Animation::cached) {
            Some(frames) if !frames.is_empty() => frames,
            _ => std::slice::from_ref(&self.frame),
        }
    }

    /// Bytes its pixels take (4 per pixel, every frame; a stream's frames
    /// held and its decoder's memory); each bitmap adds as much once made.
    fn cost(&self) -> usize {
        match self.animation.as_deref().filter(|a| a.streams()) {
            Some(a) => self.frame.pixels.data.len() * a.held_frames() + a.other_bytes(),
            None => self.frames().iter().map(|f| f.pixels.data.len()).sum(),
        }
    }

    /// It is kept as `key`: its bitmaps count there.
    fn adopt(&self, key: &Key) {
        for frame in self.frames() {
            let _ = frame.key.set(key.clone());
        }
    }

    /// Releases its bitmaps (it was evicted).
    fn release(&self) {
        for frame in self.frames() {
            frame.release();
        }
    }
}

/// The size an image of `size` pixels decodes at to have its longest side
/// `longest` pixels long (0: its own): never larger than it is, nor than
/// [`MAX_DIMENSION`] a side.
fn scaled(size: (u32, u32), longest: u32) -> (u32, u32) {
    let (w, h) = size;
    let side = w.max(h);
    let limit = match longest {
        0 => MAX_DIMENSION,
        l => l.min(MAX_DIMENSION),
    };
    if side <= limit {
        return size;
    }
    let f = limit as f64 / side as f64;
    (
        ((w as f64 * f).round() as u32).max(1),
        ((h as f64 * f).round() as u32).max(1),
    )
}

/// A decoded frame as what a view draws (any thread).
fn frame(rgba: image::RgbaImage) -> Arc<Frame> {
    Frame::new(Pixels::from_rgba(rgba))
}

/// Decodes the frames of a GIF or WebP at `longest` ([`animation::decode`]:
/// kept decoded, or streamed when too large to keep); `None` when it is a
/// still image.
fn animation(
    bytes: &[u8],
    format: image::ImageFormat,
    longest: u32,
) -> Result<Option<Picture>, String> {
    let Some(decoded) = animation::decode(bytes, format, longest, true, frame)? else {
        return Ok(None);
    };
    let (w, h) = decoded.natural;
    Ok(Some(Picture {
        frame: decoded.first,
        animation: decoded.animation.map(Arc::new),
        natural: Natural::Pixels(w, h),
    }))
}

thread_local! {
    /// This thread's WIC factory (COM is initialized on the thread first).
    static WIC: Option<IWICImagingFactory> = {
        // SAFETY: initializes COM on this (decoding) thread, which never
        // uninitializes it; a thread already initialized fails harmlessly.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // SAFETY: CoCreateInstance with a valid CLSID.
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| log::warn!("image: no WIC factory: {e}"))
            .ok()
    };
}

/// The EXIF orientation (1..=8) stored on `frame`, or `1` when the format or
/// file carries none (or an out-of-range value).
///
/// Queries WIC's container-agnostic `System.Photo.Orientation` policy first
/// (JPEG, TIFF, HEIF, WebP, etc.), then falls back to the raw EXIF IFD tag
/// paths for codecs that expose EXIF blocks without the photo policy.
pub(crate) fn exif_orientation(frame: &IWICBitmapFrameDecode) -> u16 {
    // SAFETY: COM calls on the live WIC frame decoder; every `PROPVARIANT`
    // populated by `GetMetadataByName` is cleared with `PropVariantClear`.
    unsafe {
        let Ok(reader) = frame.GetMetadataQueryReader() else {
            return 1;
        };
        for query in [
            w!("System.Photo.Orientation"),
            w!("/app1/ifd/{ushort=274}"),
            w!("/ifd/{ushort=274}"),
        ] {
            let mut prop = PROPVARIANT::default();
            if reader.GetMetadataByName(query, &mut prop).is_ok() {
                let raw = &*prop.Anonymous.Anonymous;
                let value = match raw.vt {
                    VT_UI2 => Some(raw.Anonymous.uiVal),
                    VT_UI1 => Some(u16::from(raw.Anonymous.bVal)),
                    VT_UI4 => u16::try_from(raw.Anonymous.ulVal).ok(),
                    VT_UINT => u16::try_from(raw.Anonymous.uintVal).ok(),
                    VT_I2 => u16::try_from(raw.Anonymous.iVal).ok(),
                    VT_I4 => u16::try_from(raw.Anonymous.lVal).ok(),
                    VT_INT => u16::try_from(raw.Anonymous.intVal).ok(),
                    _ => None,
                };
                let _ = PropVariantClear(&mut prop);
                if let Some(orientation @ 1..=8) = value {
                    return orientation;
                }
            }
        }
        1
    }
}

/// The `IWICBitmapFlipRotator` transform that brings an image with EXIF
/// `orientation` (1..=8) upright, or `None` when it is already upright.
///
/// WIC applies the flip before the clockwise rotation.
pub(crate) fn exif_transform(orientation: u16) -> Option<WICBitmapTransformOptions> {
    let combine = |a: WICBitmapTransformOptions, b: WICBitmapTransformOptions| {
        WICBitmapTransformOptions(a.0 | b.0)
    };
    match orientation {
        2 => Some(WICBitmapTransformFlipHorizontal),
        3 => Some(WICBitmapTransformRotate180),
        4 => Some(WICBitmapTransformFlipVertical),
        // EXIF 5 (transpose): flip horizontally, then rotate 270° CW (90° CCW).
        5 => Some(combine(
            WICBitmapTransformRotate270,
            WICBitmapTransformFlipHorizontal,
        )),
        6 => Some(WICBitmapTransformRotate90),
        // EXIF 7 (transverse): flip horizontally, then rotate 90° CW.
        7 => Some(combine(
            WICBitmapTransformRotate90,
            WICBitmapTransformFlipHorizontal,
        )),
        8 => Some(WICBitmapTransformRotate270),
        _ => None,
    }
}

/// Whether EXIF `orientation` swaps width and height (90°/270° turns: 5..=8).
pub(crate) fn exif_swaps_axes(orientation: u16) -> bool {
    matches!(orientation, 5..=8)
}

/// Whether `format` is a known non-alpha, non-indexed WIC pixel format that
/// `IWICBitmapScaler` (`WICBitmapInterpolationModeFant`) scales directly.
///
/// Indexed formats are excluded because their palettes can carry alpha entries;
/// alpha formats are excluded because scaling before premultiplication darkens
/// transparent edges.
pub(crate) fn is_opaque_wic_format(format: &GUID) -> bool {
    [
        GUID_WICPixelFormat24bppBGR,
        GUID_WICPixelFormat24bppRGB,
        GUID_WICPixelFormat32bppBGR,
        GUID_WICPixelFormat32bppRGB,
        GUID_WICPixelFormat8bppGray,
    ]
    .contains(format)
}

/// Whether `bytes` are an icon (ICO or CUR) of several images: one picture at
/// several sizes.
fn has_icon_sizes(bytes: &[u8]) -> bool {
    matches!(bytes, [0, 0, 1 | 2, 0, low, high, ..] if [*low, *high] != [1, 0])
}

/// The size of each image of an icon, read from the bytes: from its own
/// header, as the icon's directory cannot say one above 256. `None` for one
/// that is not readable, or is not what the directory says.
fn icon_sizes(bytes: &[u8]) -> impl Iterator<Item = Option<(u32, u32)>> + '_ {
    let size = move |entry: usize| {
        let entry = bytes.get(entry..)?.first_chunk::<16>()?;
        let at = u32::from_le_bytes(*entry.last_chunk()?) as usize;
        let header = bytes.get(at..)?.first_chunk::<24>()?;
        let field = |i: usize| [header[i], header[i + 1], header[i + 2], header[i + 3]];
        let (w, h) = if header.starts_with(b"\x89PNG\r\n\x1a\n") {
            (u32::from_be_bytes(field(16)), u32::from_be_bytes(field(20)))
        } else if field(0) == [40, 0, 0, 0] {
            // A bitmap: its height counts the mask below it.
            let height = i32::from_le_bytes(field(8)) / 2;
            (u32::from_le_bytes(field(4)), u32::try_from(height).ok()?)
        } else {
            return None;
        };
        let listed = |side: u32, byte: u8| side > 0 && byte == u8::try_from(side).unwrap_or(0);
        (listed(w, entry[0]) && listed(h, entry[1])).then_some((w, h))
    };
    let count = match bytes {
        [_, _, _, _, low, high, ..] => u16::from_le_bytes([*low, *high]) as usize,
        _ => 0,
    };
    (0..count).map(move |i| size(6 + 16 * i))
}

/// The frame of an icon to show `longest` pixels long: the smallest at least
/// that long, or the largest when none is (or `longest` is 0), as on Apple
/// platforms. WIC lists an icon's frames in an order of its own, neither the
/// file's nor by size; of two the same size the one with more colors is
/// first, and wins here. With it its size, and the icon's own, its largest
/// frame's.
///
/// Opening a frame costs more than reading `bytes`, so they say which size to
/// look for, and the first frame of that size ends the search.
fn icon_frame(
    decoder: &IWICBitmapDecoder,
    bytes: &[u8],
    longest: u32,
) -> windows::core::Result<(IWICBitmapFrameDecode, [(u32, u32); 2])> {
    let side = |(w, h): (u32, u32)| w.max(h);
    let fitter = |best, next| {
        if fits_better(side(next), side(best), longest) {
            next
        } else {
            best
        }
    };
    let larger = |a, b| if side(b) > side(a) { b } else { a };
    let mut count = 0;
    let listed = icon_sizes(bytes)
        .inspect(|_| count += 1)
        .try_fold(None, |found, size| {
            let size = size?;
            let (best, largest) = found.unwrap_or((size, size));
            Some(Some((fitter(best, size), larger(largest, size))))
        })
        .flatten();
    let mut best: Option<((u32, u32), IWICBitmapFrameDecode)> = None;
    let mut largest = (0, 0);
    // SAFETY: COM calls on a live decoder and its frames.
    unsafe {
        if listed.is_none() {
            count = decoder.GetFrameCount()?;
        }
        for i in 0..count {
            // A damaged frame leaves the others to show.
            let Ok(frame) = decoder.GetFrame(i) else {
                continue;
            };
            let mut size = (0, 0);
            if frame.GetSize(&mut size.0, &mut size.1).is_err() {
                continue;
            }
            if let Some((wanted, largest)) = listed
                && side(size) == side(wanted)
            {
                return Ok((frame, [size, largest]));
            }
            // Only for an icon whose bytes and frames disagree.
            largest = larger(largest, size);
            if best
                .as_ref()
                .is_none_or(|(best, _)| fits_better(side(size), side(*best), longest))
            {
                best = Some((size, frame));
            }
        }
        let (size, frame) = match best {
            Some(best) => best,
            None => {
                let frame = decoder.GetFrame(0)?;
                let mut size = (0, 0);
                frame.GetSize(&mut size.0, &mut size.1)?;
                (size, frame)
            }
        };
        Ok((frame, [size, largest]))
    }
}

/// Whether an icon's frame `side` pixels long shows better than one `best`
/// long at `longest` pixels (0: the largest does).
fn fits_better(side: u32, best: u32, longest: u32) -> bool {
    let fits = |side: u32| longest > 0 && side >= longest;
    match (fits(side), fits(best)) {
        (true, true) => side < best,
        (false, false) => side > best,
        (fits, _) => fits,
    }
}

/// Decodes the first frame of an encoded image (an icon's that fits) with
/// WIC, as premultiplied BGRA with EXIF orientation applied, its longest side
/// at most `longest` pixels (0: its own; WIC's scaler shrinks it).
fn decode_wic(bytes: &[u8], longest: u32) -> windows::core::Result<Picture> {
    WIC.with(|wic| {
        let wic = wic
            .as_ref()
            .ok_or_else(|| Error::new(E_FAIL, "no WIC factory"))?;
        // SAFETY: COM calls on live objects of this thread; the stream
        // reads `bytes`, which outlive every object made from it here.
        unsafe {
            let stream = wic.CreateStream()?;
            stream.InitializeFromMemory(bytes)?;
            let decoder = wic.CreateDecoderFromStream(
                &stream,
                std::ptr::null(),
                WICDecodeMetadataCacheOnDemand,
            )?;
            let (frame, (raw_w, raw_h), icon_size) = if has_icon_sizes(bytes) {
                let (frame, [size, largest]) = icon_frame(&decoder, bytes, longest)?;
                (frame, size, Some(largest))
            } else {
                let frame = decoder.GetFrame(0)?;
                let (mut w, mut h) = (0, 0);
                frame.GetSize(&mut w, &mut h)?;
                (frame, (w, h), None)
            };
            if raw_w == 0 || raw_h == 0 {
                return Err(Error::new(E_FAIL, "empty image"));
            }
            let orientation = exif_orientation(&frame);
            let swaps = exif_swaps_axes(orientation);
            let (w, h) = if swaps {
                (raw_h, raw_w)
            } else {
                (raw_w, raw_h)
            };
            let (tw, th) = scaled((w, h), longest);
            let (raw_tw, raw_th) = if swaps { (th, tw) } else { (tw, th) };
            let needs_scale = (raw_tw, raw_th) != (raw_w, raw_h);
            // Scaling happens before the flip-rotator (in the raw frame's axes,
            // so 90°/270° rotations transpose only the scaled pixels).
            //
            // Known opaque formats scale directly on `frame` before the
            // 32bppPBGRA conversion so codecs such as JPEG can downscale
            // natively via `IWICBitmapSourceTransform` (DCT downscaling) and
            // only the scaled pixels are converted. Alpha and indexed formats
            // convert to premultiplied 32bppPBGRA before scaling so
            // transparent edges do not darken.
            let mut source: IWICBitmapSource = if needs_scale {
                let opaque = frame
                    .GetPixelFormat()
                    .is_ok_and(|format| is_opaque_wic_format(&format));
                if opaque {
                    let scaler = wic.CreateBitmapScaler()?;
                    scaler.Initialize(&frame, raw_tw, raw_th, WICBitmapInterpolationModeFant)?;
                    WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &scaler)?
                } else {
                    let converted = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &frame)?;
                    let scaler = wic.CreateBitmapScaler()?;
                    scaler.Initialize(
                        &converted,
                        raw_tw,
                        raw_th,
                        WICBitmapInterpolationModeFant,
                    )?;
                    scaler.cast()?
                }
            } else {
                WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &frame)?
            };
            if let Some(transform) = exif_transform(orientation) {
                let rotator = wic.CreateBitmapFlipRotator()?;
                rotator.Initialize(&source, transform)?;
                source = rotator.cast()?;
            }
            let (mut out_w, mut out_h) = (0, 0);
            source.GetSize(&mut out_w, &mut out_h)?;
            let stride = out_w * 4;
            let mut data = vec![0u8; stride as usize * out_h as usize];
            source.CopyPixels(std::ptr::null(), stride, &mut data)?;
            let pixels = Pixels {
                width: out_w,
                height: out_h,
                data,
            };
            let (w, h) = icon_size.unwrap_or((w, h));
            Ok(Picture::still(pixels, Natural::Pixels(w, h)))
        }
    })
}

/// Reads an image's oriented pixel size from its header via WIC without
/// decoding pixels, using a local WIC factory so callers on UI threads never
/// retain TLS COM objects across `OleUninitialize`. `None` when WIC cannot
/// read the image, or has no codec for the pixels of its container.
fn wic_size(bytes: &[u8]) -> Option<(u32, u32)> {
    // SAFETY: initializes COM on this thread when needed; balanced below if it
    // succeeded (`S_OK` or `S_FALSE`), after all local COM objects drop.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let size = read_wic_size(bytes);
    if com {
        // SAFETY: every COM object created in `read_wic_size` has dropped.
        unsafe { CoUninitialize() };
    }
    size
}

fn read_wic_size(bytes: &[u8]) -> Option<(u32, u32)> {
    // SAFETY: COM is initialized on this thread; `bytes` outlives the WIC
    // stream and decoder, and all COM objects drop before returning.
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let (frame, (w, h)) = if has_icon_sizes(bytes) {
            let (frame, [size, _]) = icon_frame(&decoder, bytes, 0).ok()?;
            (frame, size)
        } else {
            let frame = decoder.GetFrame(0).ok()?;
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h).ok()?;
            (frame, (w, h))
        };
        // The HEIF extension reads the size of an image whose pixels need an
        // extension of their own, which may not be installed.
        if let Some(heif) = Heif::of(bytes)
            && !heif.has_decoder()
        {
            return None;
        }
        if w == 0 || h == 0 {
            return None;
        }
        if exif_swaps_axes(exif_orientation(&frame)) {
            Some((h, w))
        } else {
            Some((w, h))
        }
    }
}

/// The images in a HEIF container, by the codec of their pixels. Windows
/// decodes them with extensions of the Microsoft Store: one for the container
/// and one for the codec.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Heif {
    Heic,
    Avif,
}

impl Heif {
    fn of(bytes: &[u8]) -> Option<Heif> {
        // Every ISO media file starts with this box: spares the others the
        // sniffing.
        if bytes.get(4..8) != Some(b"ftyp") {
            return None;
        }
        match nsh_core::picker::sniff(bytes)? {
            "image/heic" => Some(Heif::Heic),
            "image/avif" => Some(Heif::Avif),
            _ => None,
        }
    }

    /// Whether Windows lists a decoder for its codec (COM is initialized on
    /// this thread). Without the feature `media`, which links Media
    /// Foundation, it does not say: a decode tells.
    fn has_decoder(self) -> bool {
        #[cfg(feature = "media")]
        {
            use windows::Win32::Media::MediaFoundation::{MFVideoFormat_AV1, MFVideoFormat_HEVC};
            /// Looked for once: Windows takes milliseconds, and may stall for
            /// longer. An extension installed later is found by the decode a
            /// `false` leads to.
            static FOUND: [OnceLock<bool>; 2] = [OnceLock::new(), OnceLock::new()];
            *FOUND[self as usize].get_or_init(|| {
                has_video_decoder(match self {
                    Heif::Heic => MFVideoFormat_HEVC,
                    Heif::Avif => MFVideoFormat_AV1,
                })
            })
        }
        #[cfg(not(feature = "media"))]
        false
    }

    /// Why an image of it did not decode, when `error` says that Windows
    /// lacks a codec.
    fn missing(self, error: &Error) -> Option<&'static str> {
        /// `MF_E_TOPO_CODEC_NOT_FOUND`: the container was read, and its
        /// pixels have no codec.
        const CODEC_NOT_FOUND: HRESULT = HRESULT(0xC00D_5212_u32 as i32);
        let missing = [
            WINCODEC_ERR_COMPONENTNOTFOUND,
            WINCODEC_ERR_COMPONENTINITIALIZEFAILURE,
            CODEC_NOT_FOUND,
        ];
        missing.contains(&error.code()).then_some(match self {
            Heif::Heic => {
                "HEIC images need the HEIF Image Extensions and the HEVC Video Extensions \
                 from the Microsoft Store"
            }
            Heif::Avif => {
                "AVIF images need the HEIF Image Extensions and the AV1 Video Extension \
                 from the Microsoft Store"
            }
        })
    }
}

/// Whether a Media Foundation decoder takes video of `subtype`.
#[cfg(feature = "media")]
fn has_video_decoder(subtype: GUID) -> bool {
    use windows::Win32::{
        Media::MediaFoundation::{
            IMFActivate, MFMediaType_Video, MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_ALL,
            MFT_REGISTER_TYPE_INFO, MFTEnumEx,
        },
        System::Com::CoTaskMemFree,
    };
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype,
    };
    let (mut found, mut count) = (std::ptr::null_mut::<Option<IMFActivate>>(), 0);
    // SAFETY: the out-pointers are live; on success the array holds `count`
    // references, each released once here before the array is freed.
    unsafe {
        let listed = MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_ALL,
            Some(&input),
            None,
            &mut found,
            &mut count,
        );
        if listed.is_err() || found.is_null() {
            return false;
        }
        for i in 0..count as usize {
            drop(found.add(i).read());
        }
        CoTaskMemFree(Some(found.cast()));
    }
    count > 0
}

/// The natural size of encoded `bytes` from their header, as displayed
/// (EXIF orientations 5–8 turn it a quarter); an SVG's, parsed. `None` when
/// only a decode can tell: WIC does not read it, nor does the `image` crate
/// as far as its header says.
fn info_size(bytes: &[u8]) -> Option<Natural> {
    if nsh_core::svg::sniff(bytes) {
        return Natural::of(bytes);
    }
    // GIF logical screen dimensions come from the container header, whereas
    // WIC frame 0 reports only the first frame's sub-rectangle.
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Natural::of(bytes);
    }
    if let Some((w, h)) = wic_size(bytes) {
        return Some(Natural::Pixels(w, h));
    }
    // What the `image` crate decodes. A header can be read of images nothing
    // here decodes, which have no size to report.
    animation::format(bytes)?;
    Natural::of(bytes)
}

/// Draws an SVG, its longest side `longest` pixels, as premultiplied BGRA.
fn decode_svg(bytes: &[u8], longest: u32) -> Result<Picture, String> {
    let raster = nsh_core::svg::rasterize(bytes, longest.max(1)).map_err(|e| e.to_string())?;
    let mut data = raster.pixels;
    for px in data.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let pixels = Pixels {
        width: raster.width,
        height: raster.height,
        data,
    };
    Ok(Picture::still(pixels, Natural::Vector(raster.size)))
}

/// The size `onLoad` and `Image.getSize` report: pixels, or an SVG's whole
/// points.
fn reported_size(natural: Natural) -> Size<DevicePixels> {
    match natural {
        Natural::Vector(points) => nsh_core::svg::reported_size(points),
        Natural::Pixels(w, h) => size(DevicePixels(w as i32), DevicePixels(h as i32)),
    }
}

/// Decodes an encoded image at `target` (a decoding thread): SVG with the
/// shared rasterizer, GIF and WebP with the `image` crate (every frame of
/// animations; WebP with the feature `webp`), others with WIC first.
fn decode(bytes: &[u8], target: &Target) -> Result<Picture, String> {
    let longest = target.longest;
    if nsh_core::svg::sniff(bytes) {
        return decode_svg(bytes, longest);
    }
    if target.frames == Frames::All
        && let Some(format) = animation::format(bytes)
    {
        match animation(bytes, format, longest) {
            Ok(Some(picture)) => return Ok(picture),
            Ok(None) => {}
            Err(e) => log::debug!("image: not decoded as an animation: {e}"),
        }
    }
    let error = match decode_wic(bytes, longest) {
        Ok(picture) => return Ok(picture),
        Err(e) => e,
    };
    let wic_error = error.message();
    // WIC's alone too.
    if let Some(heif) = Heif::of(bytes) {
        return Err(match heif.missing(&error) {
            Some(missing) => format!("{wic_error}; {missing}"),
            None => wic_error,
        });
    }
    // Without `webp` a WebP is WIC's alone, and this Windows has no codec
    // for it.
    #[cfg(not(feature = "webp"))]
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Err(format!(
            "{wic_error}; WebP images need the Windows runtime's feature `webp`, which it was \
             built without, or a WebP codec in Windows"
        ));
    }
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("{wic_error}; {e}"))?
        .into_decoder()
        .map_err(|e| format!("{wic_error}; {e}"))?;
    if image::ImageDecoder::total_bytes(&decoder) > MAX_STILL_BYTES {
        return Err(format!("{wic_error}; the image is too large"));
    }
    let orientation = image::ImageDecoder::orientation(&mut decoder)
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image =
        image::DynamicImage::from_decoder(decoder).map_err(|e| format!("{wic_error}; {e}"))?;
    image.apply_orientation(orientation);
    let (w, h) = (image.width(), image.height());
    let image = match scaled((w, h), longest) {
        s if s == (w, h) => image,
        (tw, th) => image.thumbnail(tw, th),
    };
    Ok(Picture::still(
        Pixels::from_rgba(image.into_rgba8()),
        Natural::Pixels(w, h),
    ))
}

/// A pixel buffer ([`ImageSrc::rgba`](nsh_core::element::ImageSrc::rgba)),
/// taken as it is: no decode, at its own size.
fn from_rgba((w, h, rgba): (u32, u32, &[u8])) -> Result<Picture, String> {
    let rgba = image::RgbaImage::from_raw(w, h, rgba.to_vec()).ok_or("RGBA of the wrong size")?;
    Ok(Picture::still(
        Pixels::from_rgba(rgba),
        Natural::Pixels(w, h),
    ))
}

/// The process's decoded images, in the core's budget.
fn images() -> &'static Images<Picture> {
    static IMAGES: LazyLock<Images<Picture>> = LazyLock::new(|| {
        Images::with_on_evict(
            nsh_core::image::budget(),
            |bytes: &ImageData, target: &Target| {
                let picture = match bytes.rgba() {
                    Some(rgba) => from_rgba(rgba)?,
                    None => decode(bytes, target)?,
                };
                let cost = picture.cost();
                Ok((picture.clone(), picture.natural, cost))
            },
            // Its bitmaps go with it (a canvas still drawing one of its
            // frames makes that bitmap again, uncounted).
            Picture::release,
        )
    });
    &IMAGES
}

/// Called with a load's picture (and the lease that keeps it) or error.
type Done = Box<dyn FnOnce(Result<(Picture, Lease), String>)>;

/// Called with a download's bytes so far and its size (0: unknown).
type Progress = Box<dyn Fn(u64, u64)>;

/// UI-thread callbacks by id.
type Waiting<T> = RefCell<FxHashMap<u64, T>>;

thread_local! {
    /// This UI thread's side of the loads running: their callbacks
    /// (`Box<dyn FnOnce(T)>`) and progress listeners, by id. A load's
    /// result returns to the thread that started it, even though the
    /// loader and its cache are shared by the process.
    static WAITING: Waiting<Box<dyn Any>> = RefCell::default();
    static PROGRESS: Waiting<Rc<dyn Fn(u64, u64)>> = RefCell::default();
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

fn next_id() -> u64 {
    NEXT.with(|n| {
        n.set(n.get() + 1);
        n.get()
    })
}

/// Keeps `f` on the calling UI thread as callback `id`; the function
/// returned runs it there from any thread (posted, also from that thread),
/// unless it was forgotten ([`Load`]'s drop). Call it on the UI thread
/// that owns `f`, never from a worker.
pub(crate) fn on_main<T: Send + 'static>(
    f: impl FnOnce(T) + 'static,
) -> (u64, impl FnOnce(T) + Send) {
    let id = next_id();
    let ui = UiThread::current();
    let f: Box<dyn FnOnce(T)> = Box::new(f);
    WAITING.with_borrow_mut(|w| w.insert(id, Box::new(f) as Box<dyn Any>));
    let run = move |value: T| {
        ui.invoke(move || {
            let f = WAITING.with_borrow_mut(|w| w.remove(&id));
            if let Some(f) = f.and_then(|f| f.downcast::<Box<dyn FnOnce(T)>>().ok()) {
                f(value);
            }
        });
    };
    (id, run)
}

/// A load running for a view: dropping it gives up (and cancels the load
/// when nobody else waits for it).
pub(crate) struct Load {
    ticket: Option<Ticket>,
    /// Its callback and progress listener.
    ids: (u64, u64),
}

impl Load {
    /// Lets it run to its end, callback included.
    pub(crate) fn detach(mut self) {
        if let Some(ticket) = self.ticket.take() {
            ticket.detach();
        }
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        if self.ticket.is_some() {
            forget(&WAITING, self.ids.0);
            forget(&PROGRESS, self.ids.1);
        }
    }
}

/// Drops callback `id` of `table`, outside the table's borrow: what it holds
/// may drop another [`Load`]. Never panics, as [`Load`]'s drop must not: a
/// thread that is ending may have dropped the table and its callbacks
/// already, and one dropped while the table is borrowed goes from the message
/// loop.
fn forget<T: 'static>(table: &'static LocalKey<Waiting<T>>, id: u64) {
    let callback = table.try_with(|t| t.try_borrow_mut().map(|mut t| t.remove(&id)));
    if let Ok(Err(_)) = callback {
        UiThread::current().invoke(move || forget(table, id));
    }
}

fn unbundled_check(request: Request, key: &Key) -> Option<(Request, String)> {
    (matches!(
        &request.location,
        nsh_core::image::loader::Location::File(_)
    ) && key.source != request.location.key())
    .then(|| (request, key.source.clone()))
}

/// Loads `source` at `want` for `surface`; `done` runs on the calling UI
/// thread (the surface's).
/// Returns the load while it runs, `None` when `done` already ran (in
/// memory, or a source that cannot load).
///
/// A cached picture is handed over before this returns: callers must not
/// hold a borrow of view state that `done` takes.
fn fetch(
    surface: &Surface,
    source: &ImageSource,
    want: Want,
    frames: Frames,
    priority: Priority,
    progress: Option<Progress>,
    done: Done,
) -> Option<Load> {
    let (load, check) = fetch_inner(surface, source, want, frames, priority, progress, done);
    if let Some((request, current_source)) = check
        && let Some(ticket) = images().revalidate(&request, &current_source, None)
    {
        ticket.detach();
    }
    load
}

fn fetch_inner(
    surface: &Surface,
    source: &ImageSource,
    want: Want,
    frames: Frames,
    priority: Priority,
    progress: Option<Progress>,
    done: Done,
) -> (Option<Load>, Option<(Request, String)>) {
    let context = context(surface, &source.uri);
    let Some(location) = context.locate(source) else {
        done(Err(format!("unsupported image source `{}`", source.uri)));
        return (None, None);
    };
    let listener = next_id();
    let ui = surface.ui_thread();
    let progress = progress.map(|p| {
        PROGRESS.with_borrow_mut(|m| m.insert(listener, Rc::from(p)));
        Arc::new(move |loaded: u64, total: u64| {
            ui.invoke(move || {
                if let Some(p) = PROGRESS.with_borrow(|m| m.get(&listener).cloned()) {
                    p(loaded, total);
                }
            });
        }) as nsh_core::image::loader::Progress
    });
    let request = Request {
        location,
        context,
        declared: source.size,
        want,
        frames,
        priority,
        progress,
    };
    // In memory: here and now, as the callers expect.
    if let Some((decoded, key, lease)) = images().cached_keyed(&request) {
        PROGRESS.with_borrow_mut(|p| p.remove(&listener));
        // Decoded for `getSize`, it may not know its key yet.
        decoded.value.adopt(&key);
        let check = unbundled_check(request, &key);
        done(Ok((decoded.value, lease)));
        return (None, check);
    }
    let (id, done) = on_main(move |result| {
        PROGRESS.with_borrow_mut(|p| p.remove(&listener));
        done(result);
    });
    let ticket = images().load_keyed(
        request,
        Box::new(move |result| {
            done(result.map(|(decoded, key, lease)| {
                decoded.value.adopt(&key);
                (decoded.value, lease)
            }))
        }),
    );
    (
        Some(Load {
            ticket: Some(ticket),
            ids: (id, listener),
        }),
        None,
    )
}

/// A menu item's icon, as decoded (at least as large as it shows).
pub(crate) struct MenuIcon {
    pub(crate) frame: Arc<Frame>,
    /// An SVG: a template, painted in the menu's text color.
    pub(crate) template: bool,
}

/// Loads a menu item's icon off the main thread, at `scale` pixels per
/// point; `done` runs on the main thread, before this returns when the
/// icon is in memory. Dropping the load gives up.
pub(crate) fn load_menu_icon(
    surface: &Surface,
    source: &ImageSource,
    scale: f32,
    done: impl FnOnce(Result<MenuIcon, String>) + 'static,
) -> Option<Load> {
    let done = move |result: Result<(Picture, Lease), String>| {
        done(result.map(|(picture, _)| MenuIcon {
            template: matches!(picture.natural, Natural::Vector(_)),
            frame: picture.frame,
        }));
    };
    fetch(
        surface,
        &source.at_pixel_ratio(scale),
        nsh_core::desktop::menu_icon::want(scale),
        Frames::First,
        Priority::Visible,
        None,
        Box::new(done),
    )
}

/// An image a canvas draws: its pixels, and how many of them make one unit
/// of the image's own size (what `drawImage`'s source rectangle and its
/// default size are in).
#[derive(Clone)]
pub(crate) struct CanvasBitmap {
    pub(crate) frame: Arc<Frame>,
    /// 1 for a bitmap decoded whole, whose units are its pixels; an SVG's
    /// pixels per point, as it was rasterized.
    pub(crate) scale: f32,
    /// True when the source is an SVG, which re-rasterizes on display DPI changes.
    pub(crate) vector: bool,
}

/// Loads the bitmap `uri` (`https://…`, `asset:/…`, a file path, `data:`)
/// for a canvas off the UI thread, at its natural size; `done` runs on
/// the surface's UI thread with the image (an animation's first frame). An
/// SVG is rasterized by the shared SVG renderer at `scale` pixels per
/// point (the canvas's), so that it stays sharp on the screen, and handed
/// over as its bitmap.
///
/// A cached image is handed over before this returns: callers must not
/// hold a borrow of view state that `done` takes.
pub(crate) fn load_bitmap(
    surface: &Rc<Surface>,
    uri: &str,
    scale: f32,
    done: impl FnOnce(Result<CanvasBitmap, String>) + 'static,
) {
    let done = move |result: Result<(Picture, Lease), String>| {
        done(result.map(|(p, _)| {
            // What it was decoded at over its own size.
            let vector = matches!(p.natural, Natural::Vector(_));
            let own = match p.natural {
                Natural::Vector(points) => points.width.0,
                Natural::Pixels(width, _) => width as f32,
            };
            let scale = if own > 0.0 {
                p.frame.size().0 as f32 / own
            } else {
                1.0
            };
            CanvasBitmap {
                frame: p.frame,
                scale,
                vector,
            }
        }))
    };
    let source = ImageSource {
        uri: uri.into(),
        size: None,
        scales: nsh_core::ImageScales::NONE,
        data: None,
    };
    // A canvas keeps the frame itself: the load runs to its end.
    if let Some(load) = fetch(
        surface,
        &source,
        Want::natural(scale.max(1.0)),
        Frames::First,
        Priority::Normal,
        None,
        Box::new(done),
    ) {
        load.detach();
    }
}

/// `Command::ImageInfo` (`Image.getSize`, `Image.prefetch`): reads the
/// image's bytes (into the loader's memory and disk caches) and reports its
/// size in pixels (an SVG's: its intrinsic size in points), from its
/// header when it says, else by decoding it.
pub(crate) fn command(surface: &Rc<Surface>, _id: NodeId, command: &Command) {
    let Command::ImageInfo { id, uri } = command else {
        return;
    };
    let request = *id;
    let key = surface.key();
    let report = move |result: Result<Natural, String>| {
        let Some(surface) = Surface::by_key(key) else {
            return;
        };
        let mut fields = vec![("id", PayloadValue::Number(request as f64))];
        match result {
            Ok(natural) => {
                let size = reported_size(natural);
                fields.push(("width", PayloadValue::Number(size.width.0 as f64)));
                fields.push(("height", PayloadValue::Number(size.height.0 as f64)));
            }
            Err(message) => fields.push(("error", PayloadValue::Str(message))),
        }
        surface.event(
            nsh_core::ROOT_ID,
            EventKind::ImageInfo,
            EventPayload::Map(fields),
        );
    };
    let context = context(surface, uri);
    let Some(location) = context.resolve(uri) else {
        report(Err(format!("unsupported image source `{uri}`")));
        return;
    };
    let (_, report) = on_main(report);
    let decode = Request {
        location: location.clone(),
        context: context.clone(),
        declared: None,
        want: Want::natural(1.0),
        frames: Frames::First,
        priority: Priority::Prefetch,
        progress: None,
    };
    // The header first; a decode only for what it cannot tell.
    loader()
        .read(
            location,
            &context,
            Priority::Prefetch,
            None,
            Box::new(move |bytes| {
                let bytes = match bytes {
                    Ok(bytes) => bytes,
                    Err(e) => return report(Err(e)),
                };
                // Bytes in memory arrive on the UI thread, where looking for
                // a codec could hold it up.
                let heif = Heif::of(&bytes).is_some();
                let answer = move || match info_size(&bytes) {
                    Some(natural) => report(Ok(natural)),
                    None => images()
                        .load(decode, Box::new(move |r| report(r.map(|(d, _)| d.natural))))
                        .detach(),
                };
                if heif {
                    loader().decode(Priority::Prefetch, answer).detach();
                } else {
                    answer();
                }
            }),
        )
        .detach();
}

/// A fade-in in progress.
#[derive(Debug, Clone, Copy)]
struct Fade {
    /// Frame time it started (seconds); set on the first frame.
    start: Option<f64>,
    /// Duration in seconds.
    duration: f64,
}

/// A picture an image view shows in place of its source's, and the source it
/// came from.
struct Previous {
    frame: Arc<Frame>,
    natural: Natural,
    /// Keeps the pixels, while they are there.
    _lease: Lease,
    source: Option<ImageSource>,
}

/// Whether `source` is a pixel buffer (`ImageSrc::rgba`): each is an image of
/// its own, never in memory when it is set, and often a frame of a live
/// picture.
fn is_pixels(source: Option<&ImageSource>) -> bool {
    source
        .and_then(|s| s.data.as_ref())
        .is_some_and(|d| d.rgba().is_some())
}

/// What an image view shows.
#[derive(Default)]
pub(crate) struct ImageState {
    source: Option<ImageSource>,
    mode: ResizeMode,
    options: ImageOptions,
    /// The source's picture, once loaded, and the lease that keeps it.
    image: Option<Picture>,
    lease: Lease,
    /// The source's load running (a first one, or a larger size).
    load: Option<Load>,
    /// The pixel buffer shown before this one, until this one is ready.
    previous: Option<Box<Previous>>,
    /// The first load of an earlier pixel buffer, and its generation: when
    /// buffers come faster than they load, it still gets to its end.
    earlier: Option<Box<(u64, ImageSource, Load)>>,
    /// Background stat check refreshing a cached unbundled file.
    refresh: Option<Ticket>,
    /// The source dimensions last reported via `onLoad` for this `generation`.
    reported_size: Option<Size<DevicePixels>>,
    /// The placeholder's picture, until the image shows.
    placeholder: Option<Picture>,
    placeholder_lease: Lease,
    placeholder_load: Option<Load>,
    /// Its loads wait for the view's first frame.
    deferred: bool,
    /// Bumped on every source change: older source loads are stale.
    generation: u64,
    /// Bumped on every placeholder change: older placeholder loads are stale.
    placeholder_epoch: u64,
    /// The image's opacity while it fades in.
    alpha: f32,
    fade: Option<Fade>,
    /// The source's animation, playing.
    playback: Option<Playback>,
    /// The surface's key and the view's node id: timers find the view
    /// again with them (and find nothing once it is gone).
    owner: (u64, NodeId),
    /// The display scale this view last requested a decode at (`0.0`: none yet).
    loaded_scale: Cell<f32>,
    /// Display DPI changed while an initial source load was still in flight.
    rescale_pending: bool,
    /// A draw-time scale mismatch queued a rescale on the UI thread.
    rescaling: Cell<bool>,
}

impl ImageState {
    /// The source changes to `next`: from one pixel buffer to another, what
    /// shows stays until the new one is ready, and so does the first load
    /// that would show something newer.
    fn keep_pixels(&mut self, next: Option<&ImageSource>) {
        if !is_pixels(next) || !is_pixels(self.source.as_ref()) {
            self.previous = None;
            self.earlier = None;
            return;
        }
        // Only its size is read from here on: the app's pixels go now.
        if let Some(source) = self.source.as_mut() {
            source.data = None;
        }
        if let Some(picture) = self.image.take() {
            self.previous = Some(Box::new(Previous {
                frame: picture.frame,
                natural: picture.natural,
                _lease: std::mem::take(&mut self.lease),
                source: self.source.take(),
            }));
        } else if self.earlier.is_none()
            && let (Some(source), Some(load)) = (self.source.take(), self.load.take())
        {
            self.earlier = Some(Box::new((self.generation, source, load)));
        }
        // What it draws with is enough: the next decode gets the memory of
        // its pixels.
        if let Some(previous) = self.previous.as_mut()
            && !previous.frame.data().is_empty()
            && let Some(frame) = previous.frame.bitmap_alone()
        {
            previous.frame = frame;
            previous._lease = Lease::none();
        }
    }

    /// The load of an earlier source ended: its picture shows until the
    /// source's is ready. Returns whether it does.
    fn loaded_earlier(
        &mut self,
        generation: u64,
        result: Result<(Picture, Lease), String>,
    ) -> bool {
        let Some(earlier) = self.earlier.take_if(|e| e.0 == generation) else {
            return false;
        };
        let Ok((picture, lease)) = result else {
            return false;
        };
        self.previous = Some(Box::new(Previous {
            frame: picture.frame,
            natural: picture.natural,
            _lease: lease,
            source: Some(earlier.1),
        }));
        true
    }
}

/// Where an animation is in its timeline: pure bookkeeping, in monotonic
/// time (µs).
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Timeline {
    /// The frame showing.
    frame: usize,
    /// When it ends; `None` until the first step after (re)starting, so a
    /// paused animation resumes on the frame it was.
    due: Option<i64>,
    /// Plays completed.
    played: u32,
}

impl Timeline {
    /// Whether it played its count (`plays`, 0: forever) and stopped.
    fn finished(&self, plays: u32) -> bool {
        plays > 0 && self.played >= plays
    }

    /// Advances to time `now` through frames of `delays` (ms);
    /// returns whether the frame changed and whether it plays on.
    fn advance(&mut self, delays: &[u32], plays: u32, now: i64) -> (bool, bool) {
        let len = delays.len();
        if len < 2 || self.finished(plays) {
            return (false, false);
        }
        let ms = |frame: usize| i64::from(delays[frame].max(1)) * 1000;
        let mut due = *self.due.get_or_insert(now + ms(self.frame));
        if now < due {
            return (false, true);
        }
        // Far behind (a stalled main loop): carry on from now rather than
        // racing through the frames missed.
        if now - due > 1_000_000 {
            due = now;
        }
        let mut changed = false;
        while now >= due {
            let mut next = self.frame + 1;
            if next == len {
                self.played += 1;
                if self.finished(plays) {
                    // Stays on its last frame, as browsers.
                    self.due = None;
                    return (changed, false);
                }
                next = 0;
            }
            self.frame = next;
            changed = true;
            due += ms(next);
        }
        self.due = Some(due);
        (changed, true)
    }
}

/// Microseconds on the monotonic clock.
fn monotonic() -> i64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as i64
}

thread_local! {
    /// What each running thread timer calls, by timer id.
    static TIMERS: RefCell<FxHashMap<usize, Box<dyn FnOnce()>>> = RefCell::default();
}

/// Calls `f` once after `wait`, from the thread's message loop; returns
/// the timer, to [`cancel`] it.
pub(crate) fn after(wait: Duration, f: impl FnOnce() + 'static) -> Option<usize> {
    let ms = wait.as_millis().clamp(1, u32::MAX as u128) as u32;
    // SAFETY: a thread timer (no window) with a callback of the right
    // signature; the message loop of this thread dispatches it.
    let id = unsafe { SetTimer(None, 0, ms, Some(timer_proc)) };
    if id == 0 {
        log::warn!("image: cannot start a timer");
        return None;
    }
    TIMERS.with(|t| t.borrow_mut().insert(id, Box::new(f)));
    Some(id)
}

/// Stops a timer of [`after`].
pub(crate) fn cancel(id: usize) {
    // SAFETY: a thread timer this thread made.
    let _ = unsafe { KillTimer(None, id) };
    let _ = TIMERS.try_with(|t| t.borrow_mut().remove(&id));
}

#[cfg(test)]
pub(crate) fn pending_timer_count() -> usize {
    TIMERS.with(|t| t.borrow().len())
}

unsafe extern "system" fn timer_proc(_: HWND, _: u32, id: usize, _: u32) {
    // Win32 timers repeat: this one is used once.
    // SAFETY: a thread timer this thread made.
    let _ = unsafe { KillTimer(None, id) };
    let f = TIMERS.with(|t| t.borrow_mut().remove(&id));
    if let Some(f) = f {
        f();
    }
}

/// An animation playing in a view.
struct Playback {
    animation: Arc<Animation<Arc<Frame>>>,
    timeline: Timeline,
    /// The timer of the next frame, while it plays.
    timer: Option<usize>,
    /// Bumped per timer: a timer that is not the latest is stale.
    serial: u64,
    /// The view was drawn since the frame last changed: it plays on.
    drawn: Cell<bool>,
    /// A drawing asked for playback to resume, which is on its way.
    resuming: Cell<bool>,
}

impl Playback {
    fn new(animation: Arc<Animation<Arc<Frame>>>) -> Playback {
        Playback {
            animation,
            timeline: Timeline::default(),
            timer: None,
            serial: 0,
            drawn: Cell::new(false),
            resuming: Cell::new(false),
        }
    }

    /// The frame to draw.
    fn frame(&self) -> Arc<Frame> {
        self.animation.frame(self.timeline.frame)
    }

    /// True when it waits for nothing: no timer, not finished.
    fn paused(&self) -> bool {
        let a = &self.animation;
        self.timer.is_none() && !self.timeline.finished(a.plays)
    }

    /// Advances to now; schedules the next frame (for the view `owner`)
    /// while it plays. Returns whether the frame changed.
    fn advance(&mut self, owner: (u64, NodeId)) -> bool {
        let now = monotonic();
        let a = &self.animation;
        let (changed, running) = self.timeline.advance(&a.delays, a.plays, now);
        if let Some(due) = self.timeline.due.filter(|_| running) {
            // Timers count whole milliseconds: one that fires early would
            // spin until the frame is due.
            let wait = Duration::from_millis(((due - now).max(0) as u64).div_ceil(1000));
            self.serial += 1;
            let serial = self.serial;
            self.timer = after(wait, move || step(owner, serial));
        }
        changed
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take() {
            cancel(timer);
        }
    }
}

/// The view `owner` names, while its surface and the view live.
fn owner_view(owner: (u64, NodeId)) -> Option<NshView> {
    Surface::by_key(owner.0)?.view(owner.1)
}

/// Plays the view's animation from where it is (it was drawn again).
fn resume(owner: (u64, NodeId)) {
    let Some(view) = owner_view(owner) else {
        return;
    };
    let mut s = view.state_mut();
    if let Some(p) = s.image.as_mut().and_then(|i| i.playback.as_mut()) {
        p.resuming.set(false);
        if p.paused() {
            p.advance(owner);
        }
    }
}

/// Timer `serial` of the view's next frame fired.
fn step(owner: (u64, NodeId), serial: u64) {
    let Some(view) = owner_view(owner) else {
        return;
    };
    let changed = {
        let mut s = view.state_mut();
        let Some(p) = s
            .image
            .as_mut()
            .and_then(|i| i.playback.as_mut())
            .filter(|p| p.serial == serial)
        else {
            return;
        };
        // It ran: Win32 forgot it.
        p.timer = None;
        if !p.drawn.get() {
            // Not drawn since the last frame: nobody sees it. It pauses
            // here, and drawing resumes it.
            p.timeline.due = None;
            return;
        }
        let changed = p.advance(owner);
        if changed {
            p.drawn.set(false);
        }
        changed
    };
    if changed {
        view.changed();
    }
}

/// Sets up an image view.
pub(crate) fn create(view: &NshView) {
    view.state_mut().image = Some(Box::default());
}

/// The size a window at `scale` shows an image in a box of `frame` at: the
/// box in device pixels, fitted by `mode`.
fn want_at(scale: f32, frame: Size<Points>, mode: ResizeMode) -> Want {
    Want {
        size: frame,
        scale,
        mode,
    }
}

/// The longest-side pixel target `picture` was decoded for (from its cache key
/// when adopted, falling back to its decoded pixel dimensions).
fn decoded_longest(picture: &Picture) -> u32 {
    picture
        .frame
        .key
        .get()
        .map(|k| k.longest)
        .filter(|&l| l > 0)
        .unwrap_or_else(|| {
            let (w, h) = picture.frame.size();
            w.max(h)
        })
}

/// Exact-size threshold matching `nsh_core::image::decoded`'s icon decode cap.
const EXACT_ICON_SIDE: u32 = 64;

/// Whether a picture decoded for `current` longest pixels should reload for a
/// new `target` longest-side requirement.
///
/// Normal layout resizes (`scale_changed == false`) only grow so shrinking
/// animations do not thrash decodes. Display DPI changes (`scale_changed ==
/// true`) also reload smaller targets for vectors (SVGs) and icon-sized images
/// so scaling down (e.g. 200% -> 125% or 100%) re-rasterizes 1:1 instead of
/// bilinearly resampling thin strokes.
fn should_reload(natural: Natural, current: u32, target: u32, scale_changed: bool) -> bool {
    if target > current {
        return true;
    }
    if !scale_changed || target == current || target == 0 {
        return false;
    }
    matches!(natural, Natural::Vector(_)) || target <= EXACT_ICON_SIDE
}

/// An image view's source changed.
pub(crate) fn set(
    surface: &Rc<Surface>,
    view: &NshView,
    source: Option<&ImageSource>,
    mode: ResizeMode,
    options: &ImageOptions,
) {
    let stays = {
        let mut s = view.state_mut();
        let id = s.id;
        let image = s.image.get_or_insert_with(Box::default);
        image.owner = (surface.key(), id);
        let same_source = image.source.as_ref() == source;
        let same_placeholder = image.options.placeholder == options.placeholder;
        let same_look = image.mode == mode && image.options == *options && image.fade.is_none();
        image.mode = mode;
        image.options = options.clone();
        if same_source && same_placeholder {
            drop(s);
            view.changed();
            // A new resize mode may show it larger.
            resized(surface, view);
            return;
        }
        if !same_source {
            image.keep_pixels(source);
            image.generation += 1;
            image.source = source.cloned();
            image.image = None;
            image.lease = Lease::none();
            image.load = None;
            image.refresh = None;
            image.reported_size = None;
            image.alpha = 1.0;
            image.fade = None;
            image.playback = None;
            image.loaded_scale.set(0.0);
            image.rescale_pending = false;
            image.rescaling.set(false);
        }
        if !same_placeholder {
            image.placeholder_epoch += 1;
            image.placeholder = None;
            image.placeholder_lease = Lease::none();
            image.placeholder_load = None;
        }
        same_look && image.image.is_none() && image.previous.is_some()
    };
    // The buffer before this one still shows as it did: nothing to draw yet.
    if !stays {
        view.changed();
    }
    let laid_out = {
        let frame = view.state().frame.size;
        frame.width.0 > 0.0 || frame.height.0 > 0.0
    };
    if laid_out {
        if let Some(image) = view.state_mut().image.as_mut() {
            image.deferred = false;
        }
        start(surface, view);
        return;
    }
    // A new view's frame comes after its source in the same batch: its
    // loads start once it has one (posted, so after the batch), so they
    // decode at the size it shows them.
    let owner = {
        let mut s = view.state_mut();
        let Some(image) = s.image.as_mut().filter(|i| !i.deferred) else {
            return;
        };
        image.deferred = true;
        image.owner
    };
    surface.ui_thread().invoke(move || {
        let (Some(surface), Some(view)) = (Surface::by_key(owner.0), owner_view(owner)) else {
            return;
        };
        let should_start = view
            .state_mut()
            .image
            .as_mut()
            .is_some_and(|i| std::mem::take(&mut i.deferred));
        if should_start {
            start(&surface, &view);
        }
    });
}

/// Starts the loads `view` waits for: its source's, then its placeholder's
/// (not needed when the source is in memory).
fn start(surface: &Rc<Surface>, view: &NshView) {
    let scale = crate::app_window::window_showing(surface, view).1;
    let (generation, events, owner, source, frame, mode) = {
        let s = view.state();
        let (events, frame) = (s.events, s.frame.size);
        let Some(image) = s.image.as_ref() else {
            return;
        };
        image.loaded_scale.set(scale);
        let source = image
            .source
            .clone()
            .filter(|_| image.image.is_none() && image.load.is_none());
        (
            image.generation,
            events,
            image.owner,
            source,
            frame,
            image.mode,
        )
    };
    let id = owner.1;
    let want = want_at(scale, frame, mode);
    if let Some(source) = source {
        let progress = events.contains(EventKind::Progress).then(|| {
            Box::new(move |loaded: u64, total: u64| {
                let Some(surface) = Surface::by_key(owner.0) else {
                    return;
                };
                let current = surface.view(id).is_some_and(|v| {
                    v.state()
                        .image
                        .as_ref()
                        .is_some_and(|i| i.generation == generation)
                });
                if current {
                    surface.event(
                        id,
                        EventKind::Progress,
                        EventPayload::Map(vec![
                            ("loaded", PayloadValue::Number(loaded as f64)),
                            ("total", PayloadValue::Number(total as f64)),
                        ]),
                    );
                }
            }) as Progress
        });
        // Fades only what had to wait.
        let waited = Rc::new(Cell::new(false));
        let done = {
            let waited = waited.clone();
            move |result: Result<(Picture, Lease), String>| {
                if let Some(surface) = Surface::by_key(owner.0)
                    && let Some(view) = surface.view(id)
                {
                    loaded(&surface, &view, generation, result, waited.get());
                }
            }
        };
        let (load, check) = fetch_inner(
            surface,
            &source,
            want,
            Frames::All,
            Priority::Visible,
            progress,
            Box::new(done),
        );
        waited.set(true);
        if let Some(load) = load {
            if let Some(i) = view.state_mut().image.as_mut()
                && i.generation == generation
            {
                i.load = Some(load);
            }
            if events.contains(EventKind::LoadStart) {
                surface.event(id, EventKind::LoadStart, EventPayload::None);
            }
        } else if let Some((request, current_source)) = check {
            start_refresh(surface, view, generation, owner, request, current_source);
        }
    }
    let placeholder = view.state().image.as_ref().and_then(|i| {
        let wanted = i.image.is_none() && i.placeholder.is_none() && i.placeholder_load.is_none();
        i.options
            .placeholder
            .clone()
            .filter(|_| wanted)
            .map(|p| (i.placeholder_epoch, p))
    });
    if let Some((placeholder_epoch, placeholder)) = placeholder {
        let done = move |result: Result<(Picture, Lease), String>| {
            let Some(view) = owner_view(owner) else {
                return;
            };
            match result {
                Ok((picture, lease)) => {
                    let changed = if let Some(i) = view.state_mut().image.as_mut()
                        && i.placeholder_epoch == placeholder_epoch
                    {
                        i.placeholder_load = None;
                        if i.image.is_none() || i.fade.is_some() {
                            i.placeholder = Some(picture);
                            i.placeholder_lease = lease;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if changed {
                        view.changed();
                    }
                }
                Err(message) => {
                    if let Some(i) = view.state_mut().image.as_mut()
                        && i.placeholder_epoch == placeholder_epoch
                    {
                        i.placeholder_load = None;
                    }
                    log::warn!("image placeholder failed: {message}");
                }
            }
        };
        let load = fetch(
            surface,
            &placeholder,
            want,
            Frames::All,
            Priority::Visible,
            None,
            Box::new(done),
        );
        if let Some(load) = load
            && let Some(i) = view.state_mut().image.as_mut()
            && i.placeholder_epoch == placeholder_epoch
        {
            i.placeholder_load = Some(load);
        }
    }
}

/// `view`'s frame changed: an image now shown larger than it was decoded
/// loads the larger size, showing the smaller one meanwhile.
pub(crate) fn resized(surface: &Rc<Surface>, view: &NshView) {
    let scale = crate::app_window::window_showing(surface, view).1;
    reload_for_scale(surface, view, scale, false);
}

/// The window showing `view` changed display DPI (`WM_DPICHANGED`, moving
/// between monitors, or opening on a display with another scale): SVGs and
/// images whose target pixel bucket changed reload at the new scale without
/// blanking the current frame.
pub(crate) fn scale_changed(surface: &Rc<Surface>, view: &NshView) {
    let scale = crate::app_window::window_showing(surface, view).1;
    scale_changed_to(surface, view, scale);
}

fn scale_changed_to(surface: &Rc<Surface>, view: &NshView, scale: f32) {
    reload_for_scale(surface, view, scale, true);
}

fn reload_for_scale(surface: &Rc<Surface>, view: &NshView, scale: f32, scale_changed: bool) {
    let (main_reload, placeholder_reload) = {
        let mut s = view.state_mut();
        let frame = s.frame.size;
        let Some(image) = s.image.as_mut() else {
            return;
        };
        if image.deferred {
            return;
        }
        if scale_changed {
            image.loaded_scale.set(scale);
            image.rescaling.set(false);
        }
        let want = want_at(scale, frame, image.mode);
        let main_reload = match (&image.image, &image.source) {
            (Some(picture), Some(source)) => {
                // On a DPI change, drop any stale resize reload so rapid scale
                // transitions converge to the latest scale instead of staying
                // blocked behind an older in-flight decode.
                if scale_changed {
                    image.load = None;
                    image.rescale_pending = false;
                }
                if image.load.is_some() {
                    None
                } else {
                    let density = context(surface, &source.uri)
                        .locate(source)
                        .map_or(1.0, |l| l.density());
                    let longest = want.longest(picture.natural, density, source.size);
                    let current = decoded_longest(picture);
                    if should_reload(picture.natural, current, longest, scale_changed) {
                        image.loaded_scale.set(scale);
                        image.refresh = None;
                        Some((image.generation, image.owner, source.clone(), want))
                    } else {
                        None
                    }
                }
            }
            (None, Some(_)) if scale_changed && image.load.is_some() => {
                image.rescale_pending = true;
                None
            }
            _ => None,
        };
        let placeholder_reload = if scale_changed
            && (image.image.is_none() || image.fade.is_some())
            && let (Some(placeholder), Some(source)) =
                (&image.placeholder, &image.options.placeholder)
        {
            image.placeholder_load = None;
            let density = context(surface, &source.uri)
                .locate(source)
                .map_or(1.0, |l| l.density());
            let longest = want.longest(placeholder.natural, density, source.size);
            let current = decoded_longest(placeholder);
            if should_reload(placeholder.natural, current, longest, true) {
                Some((image.placeholder_epoch, image.owner, source.clone(), want))
            } else {
                None
            }
        } else {
            None
        };
        (main_reload, placeholder_reload)
    };
    if let Some((generation, owner, source, want)) = main_reload {
        let done = move |result: Result<(Picture, Lease), String>| {
            let Some(view) = owner_view(owner) else {
                return;
            };
            let mut s = view.state_mut();
            let Some(image) = s.image.as_mut().filter(|i| i.generation == generation) else {
                return;
            };
            image.load = None;
            let Ok((picture, lease)) = result else { return };
            // The same image, at the new pixel size: no new load events; an
            // animation plays on from the frame it was. A decode that cannot
            // play the same frames keeps the one playing (its frames are what
            // draws).
            if let Some(p) = image.playback.as_mut() {
                match picture.animation.clone() {
                    Some(a) if a.len() == p.animation.len() => p.animation = a,
                    _ => return,
                }
            }
            image.image = Some(picture);
            image.lease = lease;
            drop(s);
            view.changed();
        };
        let (load, check) = fetch_inner(
            surface,
            &source,
            want,
            Frames::All,
            Priority::Visible,
            None,
            Box::new(done),
        );
        if let Some(load) = load {
            if let Some(i) = view.state_mut().image.as_mut()
                && i.generation == generation
            {
                i.load = Some(load);
            }
        } else if let Some((request, current_source)) = check {
            start_refresh(surface, view, generation, owner, request, current_source);
        }
    }
    if let Some((placeholder_epoch, owner, source, want)) = placeholder_reload {
        let done = move |result: Result<(Picture, Lease), String>| {
            let Some(view) = owner_view(owner) else {
                return;
            };
            let mut s = view.state_mut();
            let Some(image) = s
                .image
                .as_mut()
                .filter(|i| i.placeholder_epoch == placeholder_epoch)
            else {
                return;
            };
            image.placeholder_load = None;
            let Ok((picture, lease)) = result else { return };
            if image.image.is_none() || image.fade.is_some() {
                image.placeholder = Some(picture);
                image.placeholder_lease = lease;
                drop(s);
                view.changed();
            }
        };
        let load = fetch(
            surface,
            &source,
            want,
            Frames::All,
            Priority::Visible,
            None,
            Box::new(done),
        );
        if let Some(load) = load
            && let Some(i) = view.state_mut().image.as_mut()
            && i.placeholder_epoch == placeholder_epoch
        {
            i.placeholder_load = Some(load);
        }
    }
}

fn start_refresh(
    surface: &Rc<Surface>,
    view: &NshView,
    generation: u64,
    owner: (u64, NodeId),
    request: Request,
    current_source: String,
) {
    if !view
        .state()
        .image
        .as_ref()
        .is_some_and(|i| i.generation == generation)
    {
        return;
    }
    let ui = surface.ui_thread();
    let refresh = images().revalidate(
        &request,
        &current_source,
        Some(Box::new(move |result| {
            let Ok((decoded, key, lease)) = result else {
                return;
            };
            decoded.value.adopt(&key);
            let picture = decoded.value;
            ui.invoke(move || {
                let (Some(surface), Some(view)) = (Surface::by_key(owner.0), owner_view(owner))
                else {
                    return;
                };
                refreshed(&surface, &view, generation, picture, lease);
            });
        })),
    );
    if let Some(i) = view.state_mut().image.as_mut()
        && i.generation == generation
    {
        i.refresh = refresh;
    }
}

/// Swaps a background-revalidated unbundled file into `view` without
/// replaying fade-in. Reports `onLoad` only when the replacement's reported
/// dimensions differ from the ones previously reported for this generation.
fn refreshed(
    surface: &Rc<Surface>,
    view: &NshView,
    generation: u64,
    picture: Picture,
    lease: Lease,
) {
    let (events, id, changed_size) = {
        let mut s = view.state_mut();
        let (events, id) = (s.events, s.id);
        let Some(image) = s.image.as_mut().filter(|i| i.generation == generation) else {
            return;
        };
        image.refresh = None;
        let new_size = reported_size(picture.natural);
        let changed_size = (image.reported_size != Some(new_size)).then_some(new_size);
        image.reported_size = Some(new_size);
        image.image = Some(picture.clone());
        image.lease = lease;
        image.playback = picture.animation.clone().map(Playback::new);
        let owner = image.owner;
        if let Some(p) = image.playback.as_mut() {
            p.advance(owner);
        }
        (events, id, changed_size)
    };
    view.changed();
    if let Some(size) = changed_size
        && events.contains(EventKind::Load)
    {
        surface.event(id, EventKind::Load, EventPayload::Image(size));
    }
    let scale = crate::app_window::window_showing(surface, view).1;
    reload_for_scale(surface, view, scale, false);
}

/// The source of `view` loaded (or failed); `waited`: it was not cached,
/// so it fades in (when the app asked for a fade).
fn loaded(
    surface: &Rc<Surface>,
    view: &NshView,
    generation: u64,
    result: Result<(Picture, Lease), String>,
    waited: bool,
) {
    let (events, id, fades, reported) = {
        let mut s = view.state_mut();
        let (events, id) = (s.events, s.id);
        let Some(image) = s.image.as_mut() else {
            return;
        };
        if image.generation != generation {
            let changed = image.loaded_earlier(generation, result);
            drop(s);
            if changed {
                view.changed();
            }
            return;
        }
        // A buffer replaces the one on screen at once, with no fade.
        let replaces = image.previous.take().is_some();
        image.earlier = None;
        image.load = None;
        image.refresh = None;
        let reported = match &result {
            Ok((picture, lease)) => {
                let size = reported_size(picture.natural);
                image.reported_size = Some(size);
                image.image = Some(picture.clone());
                image.lease = lease.clone();
                image.playback = picture.animation.clone().map(Playback::new);
                let owner = image.owner;
                if let Some(p) = image.playback.as_mut() {
                    p.advance(owner);
                }
                let ms = image.options.fade_ms.unwrap_or(0.0);
                image.alpha = 1.0;
                image.fade = None;
                if waited && !replaces && ms > 0.0 {
                    image.alpha = 0.0;
                    image.fade = Some(Fade {
                        start: None,
                        duration: f64::from(ms) / 1000.0,
                    });
                }
                // The image shows: the placeholder is no longer needed.
                if image.fade.is_none() {
                    image.placeholder_load = None;
                }
                Some(size)
            }
            Err(message) => {
                log::warn!("image failed: {message}");
                None
            }
        };
        (events, id, image.fade.is_some(), reported)
    };
    if fades {
        surface.on_draw_frame(move |surface, now| fade_tick(surface, id, generation, now));
    }
    view.changed();
    match (&result, reported) {
        (Ok(_), Some(size)) if events.contains(EventKind::Load) => {
            surface.event(id, EventKind::Load, EventPayload::Image(size));
        }
        (Err(message), _) if events.contains(EventKind::Error) => surface.event(
            id,
            EventKind::Error,
            EventPayload::Error {
                message: message.clone(),
            },
        ),
        _ => {}
    }
    if events.contains(EventKind::LoadEnd) {
        surface.event(id, EventKind::LoadEnd, EventPayload::None);
    }
    // It may have been laid out larger or moved to another DPI while it loaded.
    if result.is_ok() {
        let rescale = view
            .state_mut()
            .image
            .as_mut()
            .is_some_and(|i| std::mem::take(&mut i.rescale_pending));
        let scale = crate::app_window::window_showing(surface, view).1;
        reload_for_scale(surface, view, scale, rescale);
    }
}

/// Advances the fade-in of view `id`'s load `generation` to frame time
/// `now` (seconds); false once it is over.
fn fade_tick(surface: &Rc<Surface>, id: NodeId, generation: u64, now: f64) -> bool {
    let Some(view) = surface.view(id) else {
        return false;
    };
    let running = {
        let mut s = view.state_mut();
        let Some(image) = s.image.as_mut().filter(|i| i.generation == generation) else {
            return false;
        };
        let Some(fade) = image.fade.as_mut() else {
            return false;
        };
        let start = *fade.start.get_or_insert(now);
        let t = ((now - start) / fade.duration.max(1e-6)).min(1.0) as f32;
        image.alpha = t;
        if t >= 1.0 {
            image.fade = None;
        }
        t < 1.0
    };
    view.changed();
    running
}

/// The images a picture of `root` would miss, by URI: those of its shown
/// image views still loading (a first load or a larger size), waiting for
/// the view's first frame, or fading in. Views out of sight (hidden, or a
/// screen under the top one) are left out, as failed images are: the view
/// shows what it shows on error. A test's screenshot waits for none to be
/// left ([`crate::agent`]).
#[cfg(any(feature = "dev", test))]
pub(crate) fn loading(root: &NshView) -> Vec<String> {
    fn walk(view: &NshView, uris: &mut Vec<String>) {
        {
            let s = view.state();
            if s.style.hidden || s.concealed {
                return;
            }
            if let Some(image) = s.image.as_ref()
                && let Some(source) = &image.source
                && (image.deferred || image.load.is_some() || image.fade.is_some())
            {
                uris.push(source.uri.to_string());
            }
        }
        view.with_children(|children| {
            for child in children {
                walk(child, uris);
            }
        });
    }
    let mut uris = Vec::new();
    walk(root, &mut uris);
    uris
}

/// The natural size in points of a picture of `own` size loaded from
/// `source`: the size the source declares, an SVG's intrinsic size, or its
/// pixels over the file name's density.
fn natural(own: Natural, source: Option<&ImageSource>) -> (f32, f32) {
    if let Some(size) = source
        .and_then(|s| s.size)
        .map(|s| (s.width.0, s.height.0))
        .filter(|(w, h)| *w > 0.0 && *h > 0.0)
    {
        return size;
    }
    let d = source.map_or(1.0, |s| nsh_core::image::loader::density(&s.uri));
    let points = own.points(d);
    (points.width.0, points.height.0)
}

/// Where an image of natural size `natural` goes in a box of `bounds`
/// (x, y, width, height), as React Native fits it and `objectPosition` places it; it may extend past the
/// box (`cover`), which the view clips.
fn fit(
    mode: ResizeMode,
    position: ObjectPosition,
    natural: (f32, f32),
    bounds: (f32, f32),
) -> (f32, f32, f32, f32) {
    use nsh_core::geometry::{px, size};
    let r = mode.fit(
        size(px(natural.0), px(natural.1)),
        size(px(bounds.0), px(bounds.1)),
        position,
    );
    (r.origin.x.0, r.origin.y.0, r.size.width.0, r.size.height.0)
}

/// The 5x4 color matrix that paints `tint` through the alpha of its input
/// (rows: input red, green, blue, alpha, then the constant; columns:
/// output red, green, blue, alpha; on straight colors).
fn tint_matrix(tint: nsh_core::Color) -> [f32; 20] {
    let (r, g, b, a) = tint.to_f64();
    let mut m = [0.0f32; 20];
    m[15] = a as f32;
    m[16] = r as f32;
    m[17] = g as f32;
    m[18] = b as f32;
    m
}

/// The effects images are drawn through, made once per device.
struct Effects {
    generation: u64,
    tint: ID2D1Effect,
    blur: ID2D1Effect,
}

impl Effects {
    /// New effects of `dc`'s device, made in device generation `generation`.
    fn new(dc: &ID2D1DeviceContext, generation: u64) -> windows::core::Result<Self> {
        // SAFETY: COM calls on the live context; the properties are set with
        // values of their types.
        unsafe {
            let tint = dc.CreateEffect(&CLSID_D2D1ColorMatrix)?;
            let blur = dc.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &(D2D1_BORDER_MODE_HARD.0 as u32).to_ne_bytes(),
            )?;
            Ok(Self {
                generation,
                tint,
                blur,
            })
        }
    }
}

thread_local! {
    static EFFECTS: RefCell<Option<Effects>> = const { RefCell::new(None) };
}

/// Drops this UI thread's cached Direct2D image bitmaps while leaving
/// decoded CPU pixels in the shared cache (e.g. when [`crate::gfx::trim`]
/// releases GPU resources while all windows are hidden or minimized).
pub(crate) fn clear_bitmaps() {
    let dropped = BITMAPS
        .try_with(|b| std::mem::take(&mut *b.borrow_mut()))
        .ok();
    drop(dropped);
}

pub(crate) fn clear_thread_cache() {
    let dropped = EFFECTS.try_with(|e| e.borrow_mut().take()).ok();
    drop(dropped);
    clear_bitmaps();
}

#[cfg(test)]
pub(crate) fn bitmap_cache_stats() -> (usize, usize) {
    BITMAPS.with_borrow(|b| {
        let mut bytes = 0usize;
        for (_, bitmap) in b.values() {
            // SAFETY: COM call on a live Direct2D bitmap.
            let size = unsafe { bitmap.GetPixelSize() };
            bytes += size.width as usize * size.height as usize * 4;
        }
        (b.len(), bytes)
    })
}

/// True when `dc` records into a command list: what it draws is played back
/// later, through the effects as they are then.
fn recording(dc: &ID2D1DeviceContext) -> bool {
    // SAFETY: a COM call on the live context.
    unsafe { dc.GetTarget() }.is_ok_and(|t| t.cast::<ID2D1CommandList>().is_ok())
}

/// Runs `f` with tint and blur effects of `dc`'s device: the device's own,
/// their inputs unset after, or new ones while `dc` records. A command list
/// refers to the effects it draws through, so the shared ones, set again for
/// the next picture or unset, would change what it plays back (a leaving
/// screen's picture failed to draw, `D2DERR_INVALID_GRAPH_CONFIGURATION`).
fn with_effects<R>(dc: &ID2D1DeviceContext, f: impl FnOnce(&Effects) -> R) -> Option<R> {
    let generation = crate::gfx::generation();
    if recording(dc) {
        return match Effects::new(dc, generation) {
            Ok(effects) => Some(f(&effects)),
            Err(e) => {
                log::warn!("image: cannot create effects: {e}");
                None
            }
        };
    }
    EFFECTS.with(|cell| {
        let mut cell = cell.borrow_mut();
        if cell.as_ref().is_none_or(|e| e.generation != generation) {
            match Effects::new(dc, generation) {
                Ok(e) => *cell = Some(e),
                Err(e) => {
                    log::warn!("image: cannot create effects: {e}");
                    return None;
                }
            }
        }
        let effects = cell.as_ref()?;
        let out = f(effects);
        // The effects keep no image alive between draws.
        // SAFETY: COM calls on live effects.
        unsafe {
            effects.tint.SetInput(0, None, false);
            effects.blur.SetInput(0, None, false);
        }
        Some(out)
    })
}

/// The world-transform scale for a bitmap drawn through Direct2D effects.
fn effect_scale(frame: (f32, f32), bitmap: (f32, f32), dpi: f32) -> (f32, f32) {
    (frame.0 / bitmap.0 * dpi, frame.1 / bitmap.1 * dpi)
}

/// The Gaussian blur effect's deviation for a blur radius in points, under
/// the world-transform scale of [`effect_scale`]. A radius is twice the
/// deviation (GSK's and CSS's reading). The effect takes DIPs and applies the
/// context's DPI itself, which `scale`'s own DPI cancels on the way to the
/// screen.
fn effect_blur_sigma(radius: f32, scale: (f32, f32)) -> f32 {
    radius / 2.0 / scale.0.min(scale.1).max(1e-6)
}

/// For a 1:1 bitmap drawn under a pure 2D translation without blur, snaps the
/// destination origin to the device-pixel grid Direct2D's aliased clip uses
/// (`ceil(v - 0.5)`) so crisp SVG and icon strokes are not bilinearly smeared
/// across half-pixels at 100%, 125% or 150% DPI.
///
/// Returns the snapped `(x, y)` in view-local DIPs when 1:1 snapping applies.
fn snapped_1to1_origin(
    transform: Matrix3x2,
    (x, y, fw, fh): (f32, f32, f32, f32),
    (bw, bh): (f32, f32),
    scale: f32,
) -> Option<(f32, f32)> {
    const EPS: f32 = 1e-4;
    if !(scale > 0.0 && scale.is_finite()) {
        return None;
    }
    if (transform.M11 - 1.0).abs() > EPS
        || (transform.M22 - 1.0).abs() > EPS
        || transform.M12.abs() > EPS
        || transform.M21.abs() > EPS
    {
        return None;
    }
    if (fw * scale - bw).abs() > 0.01 || (fh * scale - bh).abs() > 0.01 {
        return None;
    }
    let ox_px = (transform.M31 + x) * scale;
    let oy_px = (transform.M32 + y) * scale;
    // Direct2D includes a pixel whose center is inside the clip (`k + 0.5 >=
    // edge`, so `k = ceil(edge - 0.5)`): the snapped bitmap lands on the same
    // pixels a `PushAxisAlignedClip(..., ALIASED)` keeps.
    let sx_px = (ox_px - 0.5).ceil();
    let sy_px = (oy_px - 0.5).ceil();
    Some((sx_px / scale - transform.M31, sy_px / scale - transform.M32))
}

/// Draws one picture with the view's mode, tint and blur.
fn draw_one(
    cx: &mut DrawCx<'_>,
    state: &ViewState,
    image: &ImageState,
    (frame, own): (&Frame, Natural),
    source: Option<&ImageSource>,
) {
    let (w, h) = (state.frame.size.width.0, state.frame.size.height.0);
    let (x, y, fw, fh) = fit(
        image.mode,
        image.options.position,
        natural(own, source),
        (w, h),
    );
    if fw <= 0.0 || fh <= 0.0 {
        return;
    }
    let Some(bitmap) = frame.bitmap(cx.dc) else {
        return;
    };
    let (bw, bh) = frame.size();
    let (bw, bh) = (bw as f32, bh as f32);
    let pixelated = image.options.rendering.is_pixelated();
    // Shrinking more than a 2× screen would: filtered like mipmaps.
    let interpolation: D2D1_INTERPOLATION_MODE = if bw > fw * cx.scale * 2.0 {
        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
    } else if pixelated && bw < fw * cx.scale {
        // Enlarged pixel art: sharp squares (`imageRendering`).
        D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
    } else {
        D2D1_INTERPOLATION_MODE_LINEAR
    };
    let blur = image.options.blur_radius.0.max(0.0);
    let tint = state.style.tint_color;
    let snapped = (blur <= 0.0 && !recording(cx.dc))
        .then(|| snapped_1to1_origin(cx.transform.to_3x2(), (x, y, fw, fh), (bw, bh), cx.scale))
        .flatten();
    if blur <= 0.0 && tint.is_none() {
        let (dst, interp) = match snapped {
            Some((sx, sy)) => (
                rect_f(sx, sy, bw / cx.scale, bh / cx.scale),
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            ),
            None => (rect_f(x, y, fw, fh), interpolation),
        };
        // SAFETY: a COM call on the live context with a bitmap of its
        // device.
        unsafe {
            cx.dc
                .DrawBitmap(&bitmap, Some(&dst), 1.0, interp, None, None)
        };
        return;
    }
    let saved = cx.transform;
    // Effects draw in the image's own pixels, one device pixel each whatever
    // the context's DPI: mapped onto the rectangle by the world transform.
    let (dx, dy, sx, sy, interp) = match snapped {
        Some((snap_x, snap_y)) => (
            snap_x,
            snap_y,
            1.0,
            1.0,
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
        ),
        None => {
            let (sx, sy) = effect_scale((fw, fh), (bw, bh), cx.scale);
            (x, y, sx, sy, interpolation)
        }
    };
    cx.set_transform(Mat4::new().translate(dx, dy).scale(sx, sy).then(&saved));
    if let Ok(input) = bitmap.cast::<ID2D1Image>() {
        let sigma = effect_blur_sigma(blur, (sx, sy));
        with_effects(cx.dc, |effects| {
            draw_through(cx.dc, effects, input, tint, sigma, interp);
        });
    }
    cx.set_transform(saved);
}

/// Draws `input` through `effects`: painted with `tint` through its alpha,
/// then blurred by deviation `sigma` when it is positive.
fn draw_through(
    dc: &ID2D1DeviceContext,
    effects: &Effects,
    mut input: ID2D1Image,
    tint: Option<nsh_core::Color>,
    sigma: f32,
    interpolation: D2D1_INTERPOLATION_MODE,
) {
    // SAFETY: COM calls on the live context and effects of its device; the
    // property values have their types' sizes.
    unsafe {
        if let Some(tint) = tint {
            let m = tint_matrix(tint);
            let bytes: Vec<u8> = m.iter().flat_map(|v| v.to_ne_bytes()).collect();
            let _ = effects.tint.SetValue(
                D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32,
                D2D1_PROPERTY_TYPE_MATRIX_5X4,
                &bytes,
            );
            effects.tint.SetInput(0, &input, true);
            match effects.tint.GetOutput() {
                Ok(out) => input = out,
                Err(_) => return,
            }
        }
        if sigma > 0.0 {
            let _ = effects.blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &sigma.to_ne_bytes(),
            );
            effects.blur.SetInput(0, &input, true);
            match effects.blur.GetOutput() {
                Ok(out) => input = out,
                Err(_) => return,
            }
        }
        dc.DrawImage(
            &input,
            None,
            None,
            interpolation,
            D2D1_COMPOSITE_MODE_SOURCE_OVER,
        );
    }
}

/// Draws an image view's picture.
pub(crate) fn draw(cx: &mut DrawCx<'_>, state: &ViewState) {
    let Some(image) = &state.image else { return };
    // Belt-and-suspenders: if an image view was moved across monitors/windows
    // or drawn at a scale other than the one it last decoded for, queue a
    // rescale once this draw pass releases the view borrow.
    if image.owner.0 != 0
        && cx.scale > 0.0
        && cx.scale.is_finite()
        && !recording(cx.dc)
        && image.load.is_none()
        && image.loaded_scale.get() > 0.0
        && (image.loaded_scale.get() - cx.scale).abs() > f32::EPSILON
        && !image.rescaling.replace(true)
    {
        let owner = image.owner;
        let draw_scale = cx.scale;
        UiThread::current().invoke(move || {
            let Some(surface) = Surface::by_key(owner.0) else {
                return;
            };
            let Some(view) = surface.view(owner.1) else {
                return;
            };
            if let Some(i) = view.state().image.as_ref() {
                i.rescaling.set(false);
            }
            scale_changed_to(&surface, &view, draw_scale);
        });
    }
    if let (None, Some(previous)) = (&image.image, &image.previous) {
        let shown = (&*previous.frame, previous.natural);
        draw_one(cx, state, image, shown, previous.source.as_ref());
        return;
    }
    let fading = image.fade.is_some();
    if let Some(placeholder) = &image.placeholder
        && (image.image.is_none() || fading)
    {
        let source = image.options.placeholder.as_ref();
        draw_one(
            cx,
            state,
            image,
            (&placeholder.frame, placeholder.natural),
            source,
        );
    }
    let Some(picture) = &image.image else { return };
    let frame = match &image.playback {
        Some(p) => {
            p.drawn.set(true);
            if p.paused() && !p.resuming.replace(true) {
                // Drawn again after it paused: resumes once this pass is
                // over (the view's state is borrowed while drawing).
                let owner = image.owner;
                // Drawing runs on the surface's UI thread.
                UiThread::current().invoke(move || resume(owner));
            }
            p.frame()
        }
        None => picture.frame.clone(),
    };
    let alpha = if fading { image.alpha } else { 1.0 };
    if alpha <= 0.0 {
        return;
    }
    if alpha < 1.0 {
        cx.push_opacity(alpha);
    }
    draw_one(
        cx,
        state,
        image,
        (&frame, picture.natural),
        image.source.as_ref(),
    );
    if alpha < 1.0 {
        cx.pop();
    }
}

#[cfg(test)]
impl ImageState {
    /// An image state showing a loaded, opaque white SVG of `points` at
    /// `pixels` square (as one decoded for the display's scale).
    pub(crate) fn loaded_for_test(pixels: u32, points: f32) -> ImageState {
        use nsh_core::geometry::{px, size};
        let data = vec![255u8; (pixels * pixels * 4) as usize];
        let picture = Picture::still(
            Pixels {
                width: pixels,
                height: pixels,
                data,
            },
            Natural::Vector(size(px(points), px(points))),
        );
        ImageState {
            image: Some(picture),
            alpha: 1.0,
            ..ImageState::default()
        }
    }

    /// Whether a decoded picture is still retained on this image view.
    pub(crate) fn has_picture_for_test(&self) -> bool {
        self.image.is_some()
    }
}

/// Simulates an asynchronous image decode finishing on `view` through the
/// production [`loaded`] completion path (unit tests only).
#[cfg(test)]
pub(crate) fn finish_load_for_test(
    surface: &Rc<Surface>,
    view: &NshView,
    pixels: u32,
    points: f32,
    bgra: [u8; 4],
) {
    use nsh_core::geometry::{px, size};
    let generation = view.state().image.as_ref().map_or(0, |i| i.generation);
    let mut data = Vec::with_capacity((pixels * pixels * 4) as usize);
    for _ in 0..(pixels * pixels) {
        data.extend_from_slice(&bgra);
    }
    let picture = Picture::still(
        Pixels {
            width: pixels,
            height: pixels,
            data,
        },
        Natural::Vector(size(px(points), px(points))),
    );
    loaded(
        surface,
        view,
        generation,
        Ok((picture, Lease::default())),
        false,
    );
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use nsh_core::image::loader::{Location, resolve};

    use super::*;

    /// A load under way, as its view holds it, whose callback and progress
    /// listener own `held`.
    fn load_holding<H: Clone + 'static>(held: H) -> Load {
        let listener = next_id();
        let kept = held.clone();
        PROGRESS.with_borrow_mut(|p| {
            p.insert(
                listener,
                Rc::new(move |_, _| {
                    let _ = &kept;
                }),
            )
        });
        let (id, _) = on_main(move |()| drop(held));
        Load {
            ticket: Some(Ticket::done()),
            ids: (id, listener),
        }
    }

    #[test]
    fn a_load_dropped_as_its_thread_ends_does_not_panic() {
        /// Gives up its load when the callback that owns it goes.
        struct Owner(Option<Load>, std::sync::mpsc::Sender<(bool, bool)>);
        impl Drop for Owner {
            fn drop(&mut self) {
                let load = self.0.take();
                let gone = WAITING.try_with(|_| ()).is_err();
                // Caught here: a panic while a thread's values are dropped
                // ends the process.
                let dropped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(load)));
                let _ = self.1.send((gone, dropped.is_ok()));
            }
        }

        let (send, dropped) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let owner = Owner(Some(load_holding(())), send);
            // Never called: it goes with the thread's table.
            let _ = on_main(move |()| drop(owner));
        })
        .join()
        .unwrap();
        assert_eq!(
            dropped.recv(),
            Ok((true, true)),
            "(the callbacks were gone, the load dropped without a panic)"
        );
    }

    #[test]
    fn a_load_dropped_while_the_callbacks_are_borrowed_is_forgotten_later() {
        std::thread::spawn(|| {
            let held = Rc::new(());
            let load = load_holding(held.clone());
            assert_eq!(Rc::strong_count(&held), 3);
            WAITING.with_borrow(|_| PROGRESS.with_borrow(|_| drop(load)));
            pump_ui_messages();
            assert_eq!(Rc::strong_count(&held), 1, "a callback was kept");
        })
        .join()
        .unwrap();
    }

    #[test]
    fn deferred_source_change_and_placeholder_epoch_races() {
        use nsh_core::{
            MountItem, ViewKind,
            image::{Budget, MemoryCache},
        };

        let surface = Surface::new(Default::default());
        surface.mounter.borrow_mut().apply(
            &surface,
            &MountItem::Create {
                id: 2,
                kind: ViewKind::Image,
            },
        );
        let view = surface.view(2).unwrap();
        let source = |uri: &str| ImageSource {
            uri: uri.into(),
            ..Default::default()
        };
        let red = decoded(
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="#f00"/></svg>"##,
            64,
        )
        .unwrap();
        let budget = Budget::new(0);
        let cache = MemoryCache::<u8, ()>::new(&budget);
        let pump_ui = || {
            let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
            // SAFETY: dispatching messages posted to this test thread's queue.
            unsafe {
                while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                    &mut msg,
                    None,
                    0,
                    0,
                    windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
                )
                .as_bool()
                {
                    let _ = windows::Win32::UI::WindowsAndMessaging::TranslateMessage(&msg);
                    windows::Win32::UI::WindowsAndMessaging::DispatchMessageW(&msg);
                }
            }
        };

        // 1. Replacing `src` while the view is still 0x0 (deferred) must still
        //    start loading the replacement source once the deferred callback runs.
        let replacement = ImageSource {
            uri: "data:image/svg+xml;nsh-key=race-deferred-second".into(),
            data: Some(nsh_core::ImageData::new(
                br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#0f0"/></svg>"##
                    .to_vec(),
            )),
            ..Default::default()
        };
        set(
            &surface,
            &view,
            Some(&source("asset:/deferred-first.svg")),
            ResizeMode::Contain,
            &ImageOptions::default(),
        );
        assert!(view.state().image.as_ref().unwrap().deferred);
        set(
            &surface,
            &view,
            Some(&replacement),
            ResizeMode::Contain,
            &ImageOptions::default(),
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while view.state().image.as_ref().unwrap().image.is_none()
            && std::time::Instant::now() < deadline
        {
            pump_ui();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            view.state().image.as_ref().unwrap().image.is_some(),
            "deferred load must start the latest source even after src changed while 0x0"
        );

        // 2. Placeholder epoch is independent of source generation, and a late
        //    placeholder arriving during an active fade settles placeholder_load.
        view.state_mut().frame.size = nsh_core::geometry::size(Points(64.0), Points(64.0));
        let late_ph = ImageSource {
            uri: "data:image/svg+xml;nsh-key=race-late-ph".into(),
            data: Some(nsh_core::ImageData::new(
                br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#888"/></svg>"##
                    .to_vec(),
            )),
            ..Default::default()
        };
        let fade_options = ImageOptions {
            placeholder: Some(late_ph),
            fade_ms: Some(200.0),
            ..Default::default()
        };
        set(
            &surface,
            &view,
            Some(&source("asset:/slow-fade.svg")),
            ResizeMode::Contain,
            &fade_options,
        );
        let src_gen = view.state().image.as_ref().unwrap().generation;
        assert!(
            view.state()
                .image
                .as_ref()
                .unwrap()
                .placeholder_load
                .is_some()
        );
        let other_ph_options = ImageOptions {
            placeholder: Some(source("asset:/other-ph.svg")),
            fade_ms: Some(200.0),
            ..Default::default()
        };
        let ph_epoch_before = view.state().image.as_ref().unwrap().placeholder_epoch;
        set(
            &surface,
            &view,
            Some(&source("asset:/slow-fade.svg")),
            ResizeMode::Contain,
            &other_ph_options,
        );
        assert_eq!(view.state().image.as_ref().unwrap().generation, src_gen);
        assert!(view.state().image.as_ref().unwrap().placeholder_epoch > ph_epoch_before);

        set(
            &surface,
            &view,
            Some(&source("asset:/slow-fade-2.svg")),
            ResizeMode::Contain,
            &fade_options,
        );
        let gen2 = view.state().image.as_ref().unwrap().generation;
        loaded(
            &surface,
            &view,
            gen2,
            Ok((red, cache.insert(1, (), 16))),
            true,
        );
        assert!(view.state().image.as_ref().unwrap().fade.is_some());
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while view
            .state()
            .image
            .as_ref()
            .unwrap()
            .placeholder_load
            .is_some()
            && std::time::Instant::now() < deadline
        {
            pump_ui();
            std::thread::sleep(Duration::from_millis(5));
        }
        let s = view.state();
        let img = s.image.as_ref().unwrap();
        assert!(
            img.placeholder_load.is_none(),
            "late placeholder during fade must clear placeholder_load"
        );
        assert!(
            img.placeholder.is_some(),
            "late placeholder during fade still populates the fade underlay"
        );
        drop(s);

        // 3. A failing async placeholder load also clears placeholder_load on matching epoch.
        let bad_ph = ImageSource {
            uri: "data:image/svg+xml;nsh-key=race-bad-ph".into(),
            data: Some(nsh_core::ImageData::new(b"not an image".to_vec())),
            ..Default::default()
        };
        set(
            &surface,
            &view,
            Some(&source("asset:/bad-ph-src.svg")),
            ResizeMode::Contain,
            &ImageOptions {
                placeholder: Some(bad_ph),
                ..Default::default()
            },
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while view
            .state()
            .image
            .as_ref()
            .unwrap()
            .placeholder_load
            .is_some()
            && std::time::Instant::now() < deadline
        {
            pump_ui();
            std::thread::sleep(Duration::from_millis(5));
        }
        let s = view.state();
        let img = s.image.as_ref().unwrap();
        assert!(
            img.placeholder_load.is_none(),
            "failed placeholder load must clear placeholder_load"
        );
        assert!(img.placeholder.is_none());
    }

    /// Where `uri` resolves on Windows, as a path (`None`: not a file).
    fn file(uri: &str, base: Option<&AssetBase>) -> Option<PathBuf> {
        match resolve(uri, base)? {
            Location::File(path) => Some(path),
            _ => None,
        }
    }

    #[test]
    fn resolves_windows_paths() {
        let dir = AssetBase::Directory("C:\\app\\assets".into());
        let http = AssetBase::Http("http://10.0.0.2:8080/assets/".into());
        assert_eq!(
            file("asset:/img/a.png", Some(&dir)),
            Some(PathBuf::from("C:\\app\\assets").join("img/a.png"))
        );
        assert!(matches!(
            resolve("asset:/a.png", Some(&http)),
            Some(Location::Url(url)) if url == "http://10.0.0.2:8080/assets/a.png"
        ));
        assert!(resolve("asset:/a.png", None).is_none());
        assert_eq!(
            file("file:///C:/Users/a%20b.png", None),
            Some("C:\\Users\\a b.png".into())
        );
        assert_eq!(
            file("file://localhost/D:/x.png", None),
            Some("D:\\x.png".into())
        );
        assert_eq!(
            file("file://server/share/x.png", None),
            Some("\\\\server\\share\\x.png".into())
        );
        assert_eq!(
            file("C:\\Users\\a.png", None),
            Some("C:\\Users\\a.png".into())
        );
        assert_eq!(file("c:/a.png", None), Some("c:/a.png".into()));
        assert_eq!(
            file("\\\\server\\share\\a.png", None),
            Some("\\\\server\\share\\a.png".into())
        );
        assert!(resolve("relative.png", None).is_none());
        assert!(resolve("C:relative.png", None).is_none());
    }

    #[test]
    fn premultiplies() {
        let mut px = [255, 128, 0, 255, 255, 255, 255, 128, 10, 20, 30, 0];
        premultiply_bgra(&mut px);
        assert_eq!(px, [0, 128, 255, 255, 128, 128, 128, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn scales_to_the_size_shown() {
        assert_eq!(scaled((100, 50), 0), (100, 50));
        assert_eq!(scaled((100, 50), 512), (100, 50), "never enlarged");
        assert_eq!(scaled((4000, 3000), 512), (512, 384));
        assert_eq!(scaled((16384, 4096), 0), (8192, 2048));
        assert_eq!(scaled((16384, 4096), 10_000), (8192, 2048));
        assert_eq!(scaled((10, 100_000), 0), (1, 8192));
    }

    /// `bytes` decoded with its longest side `longest` pixels (0: its own).
    fn decoded(bytes: &[u8], longest: u32) -> Result<Picture, String> {
        let target = Target {
            natural: Natural::of(bytes),
            longest,
            frames: Frames::All,
        };
        decode(bytes, &target)
    }

    #[test]
    fn decodes_with_wic() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/gallery/logo@2x.png");
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let picture = decoded(&bytes, 0).unwrap();
        let p = &picture.frame.pixels;
        assert_eq!(picture.natural, Natural::Pixels(p.width, p.height));
        assert_eq!(p.data.len(), (p.width * p.height * 4) as usize);
        // Premultiplied: no channel above its alpha.
        assert!(
            p.data
                .as_chunks::<4>()
                .0
                .iter()
                .all(|c| c[0] <= c[3] && c[1] <= c[3] && c[2] <= c[3])
        );
        // Shrunk by WIC's scaler, its own size kept.
        let small = decoded(&bytes, 16).unwrap();
        let (w, h) = small.frame.size();
        assert_eq!(w.max(h), 16);
        assert_eq!(small.natural, picture.natural);
        assert_eq!(small.cost(), (w * h * 4) as usize);
    }

    /// A `side` × `side` PNG of the color of its size.
    fn icon_png(side: u32) -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(side, side, image::Rgba([side as u8, 0, 0, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        png.into_inner()
    }

    /// A `side` × `side` icon bitmap of `bits` (4 or 32) per pixel: its
    /// header, a palette when it has one, its pixels (blue of the size at
    /// 32 bits, 0x40 green at 4) and an all-opaque mask.
    fn icon_bmp(side: u32, bits: u16) -> Vec<u8> {
        let mut out = Vec::new();
        for value in [40, side, 2 * side] {
            out.extend(value.to_le_bytes());
        }
        out.extend(1u16.to_le_bytes());
        out.extend(bits.to_le_bytes());
        out.extend([0; 24]);
        if bits == 4 {
            out.extend([0, 0x40, 0, 0].repeat(16));
            out.extend(vec![0; ((side * 4).div_ceil(32) * 4 * side) as usize]);
        } else {
            out.extend([side as u8, 0, 0, 255].repeat((side * side) as usize));
        }
        out.extend(vec![0; (side.div_ceil(32) * 4 * side) as usize]);
        out
    }

    /// An ICO of `(side, bits per pixel, encoded image)` entries, in that
    /// order.
    fn icon_file(entries: &[(u32, u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0, 0, 1, 0, entries.len() as u8, 0];
        let mut offset = 6 + 16 * entries.len();
        for (side, bits, data) in entries {
            // 256 is written as 0.
            let colors = if *bits == 4 { 16 } else { 0 };
            out.extend([*side as u8, *side as u8, colors, 0, 1, 0]);
            out.extend(bits.to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((offset as u32).to_le_bytes());
            offset += data.len();
        }
        for (.., data) in entries {
            out.extend(data);
        }
        out
    }

    #[test]
    fn a_multi_size_icon_shows_the_image_that_fits() {
        for sides in [
            [16, 32, 48, 256],
            [256, 48, 32, 16],
            [32, 256, 16, 48],
            [48, 16, 256, 32],
        ] {
            for png in [true, false] {
                let entries = sides.map(|side| {
                    let data = if png {
                        icon_png(side)
                    } else {
                        icon_bmp(side, 32)
                    };
                    (side, 32, data)
                });
                let icon = icon_file(&entries);
                let label = format!("{sides:?}, PNG: {png}");
                assert_eq!(info_size(&icon), Some(Natural::Pixels(256, 256)), "{label}");
                // The size asked for, and the entry it is made from.
                for (longest, from) in [
                    (12, 16),
                    (16, 16),
                    (24, 32),
                    (32, 32),
                    (40, 48),
                    (64, 256),
                    (0, 256),
                ] {
                    let picture = decoded(&icon, longest).unwrap();
                    let label = format!("{label}, at {longest}");
                    let side = if longest == 0 { 256 } else { longest };
                    assert_eq!(picture.frame.size(), (side, side), "{label}");
                    assert_eq!(picture.natural, Natural::Pixels(256, 256), "{label}");
                    let color = picture.frame.pixels.data[if png { 2 } else { 0 }];
                    assert_eq!(color, from as u8, "{label}");
                }
            }
        }
    }

    #[test]
    fn an_icon_whose_directory_misleads_still_shows_the_image_that_fits() {
        // The directory writes 512 as it does 256.
        let large = icon_file(&[256, 512, 16].map(|side| (side, 32, icon_png(side))));
        assert!(icon_sizes(&large).eq([256, 512, 16].map(|side| Some((side, side)))));
        assert_eq!(info_size(&large), Some(Natural::Pixels(512, 512)));
        for longest in [16, 256, 400] {
            let picture = decoded(&large, longest).unwrap();
            assert_eq!(picture.natural, Natural::Pixels(512, 512), "at {longest}");
            assert_eq!(picture.frame.size(), (longest, longest));
        }

        // A size the image does not have, and an image that is damaged.
        let sides = [16, 48, 32];
        let icon = icon_file(&sides.map(|side| (side, 32, icon_png(side))));
        let mut wrong = icon.clone();
        wrong[6..8].copy_from_slice(&[200, 200]);
        let mut damaged = icon.clone();
        let first = 6 + 16 * sides.len();
        damaged[first..first + 8].fill(0);
        for (bytes, label) in [(&wrong, "wrong"), (&damaged, "damaged")] {
            assert_eq!(icon_sizes(bytes).next(), Some(None), "{label}");
            let picture = decoded(bytes, 32).unwrap();
            assert_eq!(picture.natural, Natural::Pixels(48, 48), "{label}");
            assert_eq!(picture.frame.pixels.data[2], 32, "{label}");
        }

        // Cut anywhere, it neither panics nor reads past the end.
        for end in 0..icon.len() {
            icon_sizes(&icon[..end]).for_each(drop);
        }
    }

    #[test]
    fn an_icon_prefers_full_color_to_a_palette_the_same_size() {
        for depths in [[4, 32], [32, 4]] {
            let icon = icon_file(&depths.map(|bits| (16, bits, icon_bmp(16, bits))));
            for longest in [0, 16] {
                let picture = decoded(&icon, longest).unwrap();
                assert_eq!(
                    picture.frame.pixels.data[..4],
                    [16, 0, 0, 255],
                    "{depths:?}"
                );
            }
        }
    }

    /// The boxes of a HEIF image of `size` that say so, its pixels of the
    /// codec `codec` (which its brand names too), and no pixels.
    fn heif(brand: &[u8; 4], codec: &[u8; 4], (width, height): (u32, u32)) -> Vec<u8> {
        fn boxed(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
            let body = parts.concat();
            let mut out = (body.len() as u32 + 8).to_be_bytes().to_vec();
            out.extend(kind);
            out.extend(body);
            out
        }
        const PLAIN: &[u8] = &[0; 4];
        let ispe = boxed(
            b"ispe",
            &[PLAIN, &width.to_be_bytes(), &height.to_be_bytes()],
        );
        let ipma = boxed(b"ipma", &[PLAIN, &[0, 0, 0, 1, 0, 1, 1, 0x81]]);
        let iprp = boxed(b"iprp", &[&boxed(b"ipco", &[&ispe]), &ipma]);
        let infe = boxed(b"infe", &[&[2, 0, 0, 0, 0, 1, 0, 0], codec, &[0]]);
        let meta = boxed(
            b"meta",
            &[
                PLAIN,
                &boxed(b"hdlr", &[PLAIN, PLAIN, b"pict", &[0; 13]]),
                &boxed(b"pitm", &[PLAIN, &[0, 1]]),
                &boxed(b"iinf", &[PLAIN, &[0, 1], &infe]),
                &iprp,
            ],
        );
        [boxed(b"ftyp", &[brand, PLAIN, b"mif1", brand]), meta].concat()
    }

    #[test]
    fn an_image_windows_has_no_codec_for_has_no_size() {
        // H.266, which no extension of Windows' decodes, and a PSD: the
        // header says a size, and nothing shows them.
        let vvc = heif(b"vvic", b"vvc1", (640, 480));
        let mut psd = b"8BPS\0\x01\0\0\0\0\0\0\0\x03".to_vec();
        psd.extend([0, 0, 1, 0xe0, 0, 0, 2, 0x80, 0, 8, 0, 3]);
        for bytes in [&vvc, &psd] {
            assert_eq!(Natural::of(bytes), Some(Natural::Pixels(640, 480)));
            assert!(decoded(bytes, 0).is_err());
            assert_eq!(info_size(bytes), None);
        }
        let error = decoded(&vvc, 0).err().unwrap();
        assert!(error.contains("HEIF Image Extensions"), "{error}");
        assert!(!error.contains("not supported"), "{error}");
    }

    #[test]
    fn a_missing_heif_codec_is_named() {
        let heic = Heif::of(&heif(b"heic", b"hvc1", (4, 2))).unwrap();
        let avif = Heif::of(&heif(b"avif", b"av01", (4, 2))).unwrap();
        assert_eq!((heic, avif), (Heif::Heic, Heif::Avif));
        // No extension for the container, or none for the pixels.
        for code in [0x8898_2f50_u32, 0x8898_2f8b, 0xc00d_5212] {
            let error = Error::from_hresult(HRESULT(code as i32));
            assert!(heic.missing(&error).unwrap().contains("HEVC"), "{code:x}");
            assert!(avif.missing(&error).unwrap().contains("AV1"), "{code:x}");
        }
        // A damaged file: MF_E_INVALID_FILE_FORMAT.
        let damaged = Error::from_hresult(HRESULT(0xc00d_36be_u32 as i32));
        assert_eq!(heic.missing(&damaged), None);
        // A PNG and a movie are neither.
        assert_eq!(Heif::of(&icon_png(4)), None);
        assert_eq!(Heif::of(b"\0\0\0\x10ftypisom\0\0\0\0"), None);
    }

    #[test]
    fn exif_orientation_transform_and_axis_mapping() {
        assert_eq!(exif_transform(0), None);
        assert_eq!(exif_transform(1), None);
        assert_eq!(exif_transform(2), Some(WICBitmapTransformFlipHorizontal));
        assert_eq!(exif_transform(3), Some(WICBitmapTransformRotate180));
        assert_eq!(exif_transform(4), Some(WICBitmapTransformFlipVertical));
        assert_eq!(
            exif_transform(5),
            Some(WICBitmapTransformOptions(
                WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0
            ))
        );
        assert_eq!(exif_transform(6), Some(WICBitmapTransformRotate90));
        assert_eq!(
            exif_transform(7),
            Some(WICBitmapTransformOptions(
                WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0
            ))
        );
        assert_eq!(exif_transform(8), Some(WICBitmapTransformRotate270));
        assert_eq!(exif_transform(9), None);

        for o in 0..=9 {
            assert_eq!(exif_swaps_axes(o), (5..=8).contains(&o));
        }
    }

    /// Encodes 24bpp BGR pixels as a JPEG via WIC and inserts a standard EXIF
    /// APP1 Orientation tag (`orientation`, in little- or big-endian TIFF).
    fn encode_jpeg_with_exif(
        width: u32,
        height: u32,
        bgr: &[u8],
        orientation: u16,
        big_endian: bool,
    ) -> Vec<u8> {
        use windows::Win32::{
            Graphics::Imaging::{
                GUID_ContainerFormatJpeg, GUID_WICPixelFormat24bppBGR, WICBitmapEncoderNoCache,
            },
            System::Com::{STREAM_SEEK_END, STREAM_SEEK_SET, StructuredStorage::IPropertyBag2},
            UI::Shell::SHCreateMemStream,
        };

        let jpeg = WIC.with(|wic| {
            let wic = wic.as_ref().expect("WIC factory");
            // SAFETY: COM calls on live WIC objects; `bgr` holds `height`
            // rows of `width * 3` bytes.
            unsafe {
                let stream = SHCreateMemStream(None).expect("mem stream");
                let encoder = wic
                    .CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())
                    .expect("JPEG encoder");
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
                let mut fmt = GUID_WICPixelFormat24bppBGR;
                frame.SetPixelFormat(&mut fmt).expect("pixel format");
                assert_eq!(fmt, GUID_WICPixelFormat24bppBGR);
                frame
                    .WritePixels(height, width * 3, bgr)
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
        });
        assert!(jpeg.starts_with(&[0xFF, 0xD8]), "valid JPEG SOI");

        // Build a 36-byte APP1 EXIF segment (2-byte marker + 34-byte payload).
        let mut app1 = Vec::with_capacity(36);
        app1.extend_from_slice(&[0xFF, 0xE1, 0x00, 0x22]);
        app1.extend_from_slice(b"Exif\0\0");
        if big_endian {
            app1.extend_from_slice(b"MM");
            app1.extend_from_slice(&42u16.to_be_bytes());
            app1.extend_from_slice(&8u32.to_be_bytes());
            app1.extend_from_slice(&1u16.to_be_bytes());
            app1.extend_from_slice(&0x0112u16.to_be_bytes());
            app1.extend_from_slice(&3u16.to_be_bytes());
            app1.extend_from_slice(&1u32.to_be_bytes());
            app1.extend_from_slice(&orientation.to_be_bytes());
            app1.extend_from_slice(&[0, 0]);
            app1.extend_from_slice(&0u32.to_be_bytes());
        } else {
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
        }
        assert_eq!(app1.len(), 36);

        // Insert right after JFIF APP0 when present, otherwise after SOI.
        let insert_at = if jpeg.len() >= 6 && jpeg[2] == 0xFF && jpeg[3] == 0xE0 {
            4 + u16::from_be_bytes([jpeg[4], jpeg[5]]) as usize
        } else {
            2
        };
        let mut out = Vec::with_capacity(jpeg.len() + app1.len());
        out.extend_from_slice(&jpeg[..insert_at]);
        out.extend_from_slice(&app1);
        out.extend_from_slice(&jpeg[insert_at..]);
        out
    }

    /// Builds a 64x32 upright 4-quadrant test image stored in the raw pixel
    /// layout of EXIF `orientation` (1..=8), encoded as JPEG with that tag.
    ///
    /// Upright visual quadrants (64 wide x 32 tall):
    ///   TL = Red, TR = Green, BL = Blue, BR = Yellow.
    fn oriented_quadrant_jpeg(orientation: u16, big_endian: bool) -> Vec<u8> {
        const W: u32 = 64;
        const H: u32 = 32;
        let visual = |vx: u32, vy: u32| -> [u8; 3] {
            // BGR order for 24bppBGR.
            match (vx < W / 2, vy < H / 2) {
                (true, true) => [0, 0, 255],     // TL: Red
                (false, true) => [0, 255, 0],    // TR: Green
                (true, false) => [255, 0, 0],    // BL: Blue
                (false, false) => [0, 255, 255], // BR: Yellow
            }
        };
        let (raw_w, raw_h) = if exif_swaps_axes(orientation) {
            (H, W)
        } else {
            (W, H)
        };
        let mut bgr = Vec::with_capacity((raw_w * raw_h * 3) as usize);
        for sy in 0..raw_h {
            for sx in 0..raw_w {
                let (vx, vy) = match orientation {
                    1 => (sx, sy),
                    2 => (W - 1 - sx, sy),
                    3 => (W - 1 - sx, H - 1 - sy),
                    4 => (sx, H - 1 - sy),
                    5 => (sy, sx),
                    6 => (W - 1 - sy, sx),
                    7 => (W - 1 - sy, H - 1 - sx),
                    8 => (sy, H - 1 - sx),
                    _ => (sx, sy),
                };
                bgr.extend_from_slice(&visual(vx, vy));
            }
        }
        encode_jpeg_with_exif(raw_w, raw_h, &bgr, orientation, big_endian)
    }

    fn assert_quadrants_upright(picture: &Picture, label: &str) {
        let p = &picture.frame.pixels;
        let at = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * p.width + x) * 4) as usize;
            p.data[i..i + 4].try_into().unwrap()
        };
        let near = |px: [u8; 4], expected: [u8; 4], corner: &str| {
            for c in 0..4 {
                assert!(
                    px[c].abs_diff(expected[c]) <= 24,
                    "{label} {corner}: got BGRA {px:?}, expected ~{expected:?}"
                );
            }
        };
        let (qx1, qx2) = (p.width / 4, p.width * 3 / 4);
        let (qy1, qy2) = (p.height / 4, p.height * 3 / 4);
        near(at(qx1, qy1), [0, 0, 255, 255], "TL(Red)");
        near(at(qx2, qy1), [0, 255, 0, 255], "TR(Green)");
        near(at(qx1, qy2), [255, 0, 0, 255], "BL(Blue)");
        near(at(qx2, qy2), [0, 255, 255, 255], "BR(Yellow)");
    }

    #[test]
    fn decode_wic_applies_exif_orientation_for_all_eight_values() {
        for orientation in 1..=8u16 {
            let jpeg = oriented_quadrant_jpeg(orientation, false);

            // Header size probe matches oriented natural dimensions.
            assert_eq!(
                info_size(&jpeg),
                Some(Natural::Pixels(64, 32)),
                "info_size for orientation {orientation}"
            );

            // Full-resolution WIC decode.
            let full = decode_wic(&jpeg, 0).expect("decode_wic full");
            assert_eq!(
                full.natural,
                Natural::Pixels(64, 32),
                "natural size for orientation {orientation}"
            );
            assert_eq!(
                full.frame.size(),
                (64, 32),
                "decoded size for orientation {orientation}"
            );
            assert_quadrants_upright(&full, &format!("orientation {orientation} full"));

            // Downscaled WIC decode (exercises Scaler -> FlipRotator).
            let half = decode_wic(&jpeg, 32).expect("decode_wic half");
            assert_eq!(
                half.natural,
                Natural::Pixels(64, 32),
                "scaled natural size for orientation {orientation}"
            );
            assert_eq!(
                half.frame.size(),
                (32, 16),
                "scaled decoded size for orientation {orientation}"
            );
            assert_quadrants_upright(&half, &format!("orientation {orientation} half"));
        }

        // Big-endian EXIF TIFF header ("MM") works identically.
        let be_jpeg = oriented_quadrant_jpeg(6, true);
        assert_eq!(info_size(&be_jpeg), Some(Natural::Pixels(64, 32)));
        let be = decode_wic(&be_jpeg, 0).expect("decode_wic big-endian EXIF 6");
        assert_eq!(be.natural, Natural::Pixels(64, 32));
        assert_eq!(be.frame.size(), (64, 32));
        assert_quadrants_upright(&be, "orientation 6 big-endian");

        // Out-of-range orientation value falls back cleanly to identity.
        let invalid = oriented_quadrant_jpeg(9, false);
        assert_eq!(info_size(&invalid), Some(Natural::Pixels(64, 32)));
        let decoded_invalid = decode_wic(&invalid, 0).expect("decode_wic out-of-range");
        assert_eq!(decoded_invalid.natural, Natural::Pixels(64, 32));
        assert_eq!(decoded_invalid.frame.size(), (64, 32));
        assert_quadrants_upright(&decoded_invalid, "orientation 9 fallback");
    }

    #[test]
    fn decode_wic_applies_exif_orientation_for_tiff() {
        // Minimal Baseline uncompressed 2x4 RGB little-endian TIFF with
        // Orientation = 6 (90° CW -> visual 4x2: top [R, R, G, G], bottom [B, B, Y, Y]).
        let mut tiff = Vec::with_capacity(164);
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        let entry = |buf: &mut Vec<u8>, tag: u16, ty: u16, count: u32, val: u32| {
            buf.extend_from_slice(&tag.to_le_bytes());
            buf.extend_from_slice(&ty.to_le_bytes());
            buf.extend_from_slice(&count.to_le_bytes());
            buf.extend_from_slice(&val.to_le_bytes());
        };
        tiff.extend_from_slice(&10u16.to_le_bytes());
        entry(&mut tiff, 256, 4, 1, 2); // ImageWidth = 2
        entry(&mut tiff, 257, 4, 1, 4); // ImageLength = 4
        entry(&mut tiff, 258, 3, 3, 134); // BitsPerSample -> [8, 8, 8] at offset 134
        entry(&mut tiff, 259, 3, 1, 1); // Compression = uncompressed
        entry(&mut tiff, 262, 3, 1, 2); // PhotometricInterpretation = RGB
        entry(&mut tiff, 273, 4, 1, 140); // StripOffsets = 140
        entry(&mut tiff, 274, 3, 1, 6); // Orientation = 6 (Rotate 90 CW)
        entry(&mut tiff, 277, 3, 1, 3); // SamplesPerPixel = 3
        entry(&mut tiff, 278, 4, 1, 4); // RowsPerStrip = 4
        entry(&mut tiff, 279, 4, 1, 24); // StripByteCounts = 2 * 4 * 3
        tiff.extend_from_slice(&0u32.to_le_bytes()); // Next IFD = 0
        assert_eq!(tiff.len(), 134);
        for bps in [8u16, 8, 8] {
            tiff.extend_from_slice(&bps.to_le_bytes());
        }
        assert_eq!(tiff.len(), 140);
        // Stored 2x4 RGB pixels:
        // row 0: [G, Y], row 1: [G, Y], row 2: [R, B], row 3: [R, B]
        let (r, g, b, y) = ([255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]);
        for px in [g, y, g, y, r, b, r, b] {
            tiff.extend_from_slice(&px);
        }
        assert_eq!(tiff.len(), 164);

        assert_eq!(info_size(&tiff), Some(Natural::Pixels(4, 2)));
        let pic = decode_wic(&tiff, 0).expect("decode_wic TIFF orientation 6");
        assert_eq!(pic.natural, Natural::Pixels(4, 2));
        assert_eq!(pic.frame.size(), (4, 2));
        let p = &pic.frame.pixels;
        let at = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * p.width + x) * 4) as usize;
            p.data[i..i + 4].try_into().unwrap()
        };
        // Exact lossless BGRA pixels after 90° CW rotation.
        assert_eq!(at(0, 0), [0, 0, 255, 255]); // TL: Red
        assert_eq!(at(3, 0), [0, 255, 0, 255]); // TR: Green
        assert_eq!(at(0, 1), [255, 0, 0, 255]); // BL: Blue
        assert_eq!(at(3, 1), [0, 255, 255, 255]); // BR: Yellow
    }

    /// Reads the native WIC pixel format GUID reported by frame 0 of `bytes`.
    fn wic_frame_pixel_format(bytes: &[u8]) -> GUID {
        WIC.with(|wic| {
            let wic = wic.as_ref().expect("WIC factory");
            // SAFETY: COM calls on live WIC objects of this thread; `bytes`
            // outlive the stream, decoder and frame.
            unsafe {
                let stream = wic.CreateStream().expect("WIC stream");
                stream.InitializeFromMemory(bytes).expect("stream init");
                let decoder = wic
                    .CreateDecoderFromStream(
                        &stream,
                        std::ptr::null(),
                        WICDecodeMetadataCacheOnDemand,
                    )
                    .expect("WIC decoder");
                let frame = decoder.GetFrame(0).expect("WIC frame 0");
                frame.GetPixelFormat().expect("frame pixel format")
            }
        })
    }

    fn png_crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    /// Inserts a PNG `tRNS` transparency chunk for a truecolor RGB PNG before
    /// the first `IDAT` chunk.
    fn insert_rgb_trns_chunk(png: &[u8], rgb: [u16; 3]) -> Vec<u8> {
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "valid PNG signature");
        assert_eq!(png[25], 2, "expected truecolor RGB PNG");
        assert_eq!(png_crc32(b"IEND"), 0xAE42_6082);
        let mut pos = 8usize;
        while pos + 12 <= png.len() {
            let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
            let chunk_type = &png[pos + 4..pos + 8];
            if chunk_type == b"IDAT" {
                break;
            }
            pos += 12 + len;
        }
        assert!(pos + 8 <= png.len() && &png[pos + 4..pos + 8] == b"IDAT");

        let mut body = Vec::with_capacity(10);
        body.extend_from_slice(b"tRNS");
        for sample in rgb {
            body.extend_from_slice(&sample.to_be_bytes());
        }
        let crc = png_crc32(&body);

        let mut out = Vec::with_capacity(png.len() + 18);
        out.extend_from_slice(&png[..pos]);
        out.extend_from_slice(&6u32.to_be_bytes());
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc.to_be_bytes());
        out.extend_from_slice(&png[pos..]);
        out
    }

    #[test]
    fn is_opaque_wic_format_classifies_opaque_alpha_and_indexed_formats() {
        use windows::Win32::Graphics::Imaging::{
            GUID_WICPixelFormat8bppIndexed, GUID_WICPixelFormat32bppBGRA,
            GUID_WICPixelFormat32bppRGBA, GUID_WICPixelFormat64bppRGBA,
        };

        for opaque in [
            GUID_WICPixelFormat24bppBGR,
            GUID_WICPixelFormat24bppRGB,
            GUID_WICPixelFormat32bppBGR,
            GUID_WICPixelFormat32bppRGB,
            GUID_WICPixelFormat8bppGray,
        ] {
            assert!(is_opaque_wic_format(&opaque), "expected opaque: {opaque:?}");
        }
        for non_opaque in [
            GUID_WICPixelFormat32bppBGRA,
            GUID_WICPixelFormat32bppRGBA,
            GUID_WICPixelFormat32bppPBGRA,
            GUID_WICPixelFormat64bppRGBA,
            GUID_WICPixelFormat8bppIndexed,
            GUID::default(),
        ] {
            assert!(
                !is_opaque_wic_format(&non_opaque),
                "expected non-opaque: {non_opaque:?}"
            );
        }
    }

    #[test]
    fn decode_wic_downscales_opaque_jpeg_and_exif_rotated_jpeg() {
        const W: u32 = 256;
        const H: u32 = 128;
        let visual = |vx: u32, vy: u32| -> [u8; 3] {
            // BGR order for 24bppBGR.
            match (vx < W / 2, vy < H / 2) {
                (true, true) => [0, 0, 255],     // TL: Red
                (false, true) => [0, 255, 0],    // TR: Green
                (true, false) => [255, 0, 0],    // BL: Blue
                (false, false) => [0, 255, 255], // BR: Yellow
            }
        };

        // Upright 256x128 JPEG downscaled 4x to 64x32.
        let mut upright_bgr = Vec::with_capacity((W * H * 3) as usize);
        for y in 0..H {
            for x in 0..W {
                upright_bgr.extend_from_slice(&visual(x, y));
            }
        }
        let upright_jpeg = encode_jpeg_with_exif(W, H, &upright_bgr, 1, false);
        let fmt = wic_frame_pixel_format(&upright_jpeg);
        assert_eq!(fmt, GUID_WICPixelFormat24bppBGR);
        assert!(is_opaque_wic_format(&fmt));

        let upright = decode_wic(&upright_jpeg, 64).expect("downscale opaque JPEG");
        assert_eq!(upright.natural, Natural::Pixels(W, H));
        assert_eq!(upright.frame.size(), (64, 32));
        assert_quadrants_upright(&upright, "opaque JPEG 256x128 -> 64x32");
        assert!(
            upright
                .frame
                .pixels
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| px[3] == 255),
            "downscaled opaque JPEG must remain fully opaque"
        );

        // EXIF orientation 6 (90° CW, swaps axes): stored as 128x256 raw,
        // downscaled to 32x64 raw before rotation to 64x32 upright.
        let mut rot6_bgr = Vec::with_capacity((W * H * 3) as usize);
        for sy in 0..W {
            for sx in 0..H {
                rot6_bgr.extend_from_slice(&visual(W - 1 - sy, sx));
            }
        }
        let rot6_jpeg = encode_jpeg_with_exif(H, W, &rot6_bgr, 6, false);
        assert_eq!(
            wic_frame_pixel_format(&rot6_jpeg),
            GUID_WICPixelFormat24bppBGR
        );

        let rot6 = decode_wic(&rot6_jpeg, 64).expect("downscale EXIF 6 JPEG");
        assert_eq!(rot6.natural, Natural::Pixels(W, H));
        assert_eq!(rot6.frame.size(), (64, 32));
        assert_quadrants_upright(&rot6, "opaque JPEG EXIF 6 256x128 -> 64x32");
        assert!(
            rot6.frame
                .pixels
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| px[3] == 255),
            "downscaled EXIF 6 JPEG must remain fully opaque"
        );
    }

    #[test]
    fn decode_wic_downscales_opaque_grayscale_image() {
        let gray =
            image::GrayImage::from_fn(64, 32, |x, _| image::Luma([if x < 32 { 60 } else { 200 }]));
        let mut png = std::io::Cursor::new(Vec::new());
        gray.write_to(&mut png, image::ImageFormat::Png)
            .expect("encode 8bppGray PNG");
        let png = png.into_inner();

        let fmt = wic_frame_pixel_format(&png);
        assert_eq!(fmt, GUID_WICPixelFormat8bppGray);
        assert!(is_opaque_wic_format(&fmt));

        let pic = decode_wic(&png, 32).expect("downscale 8bppGray PNG");
        assert_eq!(pic.natural, Natural::Pixels(64, 32));
        assert_eq!(pic.frame.size(), (32, 16));
        let p = &pic.frame.pixels;
        assert!(
            p.data
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| px[0] == px[1] && px[1] == px[2] && px[3] == 255),
            "8bppGray decode must produce opaque gray BGRA pixels"
        );
        let at = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * p.width + x) * 4) as usize;
            p.data[i..i + 4].try_into().unwrap()
        };
        assert_eq!(at(4, 8), [60, 60, 60, 255]);
        assert_eq!(at(27, 8), [200, 200, 200, 255]);
    }

    #[test]
    fn decode_wic_preserves_premultiplied_edges_for_rgba_and_trns_png() {
        let assert_no_dark_fringe = |pic: &Picture, label: &str| {
            assert_eq!(pic.natural, Natural::Pixels(64, 16), "{label}: natural");
            assert_eq!(pic.frame.size(), (32, 8), "{label}: scaled size");
            let p = &pic.frame.pixels;
            let at = |x: u32, y: u32| -> [u8; 4] {
                let i = ((y * p.width + x) * 4) as usize;
                p.data[i..i + 4].try_into().unwrap()
            };
            assert_eq!(at(2, 4), [255, 255, 255, 255], "{label}: opaque white");
            assert_eq!(at(28, 4), [0, 0, 0, 0], "{label}: transparent black");

            let mut semi_transparent = 0usize;
            for &px in p.data.as_chunks::<4>().0 {
                let [b, g, r, a] = px;
                assert!(
                    b <= a && g <= a && r <= a,
                    "{label}: invalid premultiplied BGRA {px:?}"
                );
                if a > 0 && a < 255 {
                    semi_transparent += 1;
                    assert!(
                        b.abs_diff(a) <= 1 && g.abs_diff(a) <= 1 && r.abs_diff(a) <= 1,
                        "{label}: transparent edge darkened in {px:?}"
                    );
                }
            }
            assert!(
                semi_transparent > 0,
                "{label}: expected semi-transparent pixels along boundary"
            );
        };

        // Standard 32bpp RGBA PNG: white on x < 31, transparent black on x >= 31.
        // Downscaling 64x16 -> 32x8 places destination column 15 across source
        // columns 30 (opaque white) and 31 (transparent black).
        let rgba = image::RgbaImage::from_fn(64, 16, |x, _| {
            if x < 31 {
                image::Rgba([255, 255, 255, 255])
            } else {
                image::Rgba([0, 0, 0, 0])
            }
        });
        let mut rgba_png = std::io::Cursor::new(Vec::new());
        rgba.write_to(&mut rgba_png, image::ImageFormat::Png)
            .expect("encode RGBA PNG");
        let rgba_png = rgba_png.into_inner();
        assert!(!is_opaque_wic_format(&wic_frame_pixel_format(&rgba_png)));
        let rgba_pic = decode_wic(&rgba_png, 32).expect("downscale RGBA PNG");
        assert_no_dark_fringe(&rgba_pic, "RGBA PNG");

        // Truecolor RGB PNG with a `tRNS` transparency chunk marking black
        // (0, 0, 0) as transparent. WIC exposes this frame as non-opaque so
        // scaling stays on the premultiplied path.
        let rgb = image::RgbImage::from_fn(64, 16, |x, _| {
            if x < 31 {
                image::Rgb([255, 255, 255])
            } else {
                image::Rgb([0, 0, 0])
            }
        });
        let mut rgb_png = std::io::Cursor::new(Vec::new());
        rgb.write_to(&mut rgb_png, image::ImageFormat::Png)
            .expect("encode RGB PNG");
        let rgb_png = rgb_png.into_inner();
        assert!(
            is_opaque_wic_format(&wic_frame_pixel_format(&rgb_png)),
            "plain RGB PNG without tRNS should decode as opaque"
        );
        let trns_png = insert_rgb_trns_chunk(&rgb_png, [0, 0, 0]);
        assert!(
            !is_opaque_wic_format(&wic_frame_pixel_format(&trns_png)),
            "RGB PNG with tRNS chunk must not be treated as opaque"
        );
        let trns_pic = decode_wic(&trns_png, 32).expect("downscale RGB+tRNS PNG");
        assert_no_dark_fringe(&trns_pic, "RGB+tRNS PNG");
    }

    const SVG_LOGO: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="24"><rect width="24" height="24" fill="#f00"/><rect x="24" width="24" height="24" fill="#00f" fill-opacity="0.5"/></svg>"##;

    #[test]
    fn svg_decodes_at_the_size_shown() {
        let picture = decoded(SVG_LOGO, 192).unwrap();
        assert_eq!(
            picture.natural,
            Natural::Vector(Size::new(Points(48.0), Points(24.0)))
        );
        let p = &picture.frame.pixels;
        assert_eq!((p.width, p.height), (192, 96), "four pixels a point");
        let at = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * p.width + x) * 4) as usize;
            p.data[i..i + 4].try_into().unwrap()
        };
        // Premultiplied BGRA, as Direct2D's bitmaps.
        assert_eq!(at(10, 10), [0, 0, 255, 255]);
        let [b, g, r, a] = at(150, 50);
        assert!((127..=128).contains(&a), "alpha {a}");
        assert_eq!((b, g, r), (a, 0, 0));
        let big = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="250"/>"#;
        assert_eq!(decoded(big, 2048).unwrap().frame.size(), (2048, 512));
        assert!(decoded(b"<svg xmlns=\"http://www.w3.org/2000/svg\"><rect", 64).is_err());
    }

    #[test]
    fn svg_size_is_in_points() {
        let source = ImageSource {
            uri: "asset:/logo@2x.svg".into(),
            size: None,
            scales: nsh_core::ImageScales::NONE,
            data: None,
        };
        let picture = decoded(SVG_LOGO, 192).unwrap();
        assert_eq!(natural(picture.natural, Some(&source)), (48.0, 24.0));
        // Fractions lay out as they are; reports round them.
        let odd = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10.5" height="10"/>"#;
        let odd = decoded(odd, 32).unwrap();
        let reported = reported_size(odd.natural);
        assert_eq!((reported.width.0, reported.height.0), (11, 10));
        assert_eq!(natural(odd.natural, None), (10.5, 10.0));
    }

    #[test]
    fn svg_tints_through_alpha() {
        // `tintColor` is a color matrix over the premultiplied pixels: the
        // SVG's alpha decides where the color shows.
        let picture = decoded(SVG_LOGO, 192).unwrap();
        let p = &picture.frame.pixels;
        let m = tint_matrix(nsh_core::Color::rgba(0, 255, 0, 255));
        let alpha = |x: u32, y: u32| p.data[((y * p.width + x) * 4 + 3) as usize];
        // Green of the input's alpha only.
        assert_eq!(&m[15..19], &[1.0, 0.0, 1.0, 0.0]);
        assert_eq!(alpha(10, 10), 255);
        assert_eq!(alpha(0, 0), 255);
        assert!(alpha(150, 50) < 255);
    }

    #[test]
    fn reads_densities() {
        let source = ImageSource {
            uri: "asset:/logo@2x.png".into(),
            size: None,
            scales: Default::default(),
            data: None,
        };
        assert_eq!(
            natural(Natural::Pixels(200, 100), Some(&source)),
            (100.0, 50.0)
        );
    }

    #[test]
    fn plays_animations() {
        let delays = [100, 50, 200];
        let mut t = Timeline::default();
        // The first step starts the clock.
        assert_eq!(t.advance(&delays, 0, 1_000_000), (false, true));
        assert_eq!(t.advance(&delays, 0, 1_099_000), (false, true));
        assert_eq!(t.advance(&delays, 0, 1_100_000), (true, true));
        assert_eq!(t.frame, 1);
        // A late step skips the frames it missed.
        assert_eq!(t.advance(&delays, 0, 1_400_000), (true, true));
        assert_eq!((t.frame, t.played), (0, 1));
        // Far behind: from now on.
        assert_eq!(t.advance(&delays, 0, 9_000_000), (true, true));
        assert_eq!((t.frame, t.due), (1, Some(9_050_000)));
    }

    #[test]
    fn stops_after_its_plays() {
        let delays = [100, 100];
        let mut t = Timeline::default();
        t.advance(&delays, 1, 0);
        assert_eq!(t.advance(&delays, 1, 100_000), (true, true));
        // The end of the only play: stays on the last frame.
        assert_eq!(t.advance(&delays, 1, 200_000), (false, false));
        assert_eq!(t.frame, 1);
        assert!(t.finished(1));
        assert_eq!(t.advance(&delays, 1, 900_000), (false, false));
        // One frame never plays.
        assert_eq!(Timeline::default().advance(&[100], 0, 0), (false, false));
    }

    #[test]
    fn decodes_animations() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/gallery");
        for (name, format) in [
            ("bounce.gif", image::ImageFormat::Gif),
            ("spinner.webp", image::ImageFormat::WebP),
        ] {
            // A WebP animates only with its decoder (the feature `webp`).
            if format == image::ImageFormat::WebP && cfg!(not(feature = "webp")) {
                continue;
            }
            let bytes = std::fs::read(dir.join(name)).unwrap();
            assert_eq!(animation::format(&bytes), Some(format));
            let picture = animation(&bytes, format, 0).unwrap().unwrap();
            let a = picture.animation.as_ref().unwrap();
            assert!(a.len() > 1, "{name}");
            assert!(a.delays.iter().all(|&d| d >= 20));
            assert!(Arc::ptr_eq(&picture.frame, &a.frame(0)));
            // Shrunk frame by frame, its own size kept.
            let small = animation(&bytes, format, 8).unwrap().unwrap();
            assert_eq!(small.natural, picture.natural);
            let (w, h) = small.frame.size();
            assert!(w.max(h) <= 8);
        }
    }

    // Without `webp` a WebP is WIC's: one frame where Windows has a codec
    // for it, else a failure naming the feature.
    #[cfg(not(feature = "webp"))]
    #[test]
    fn a_webp_is_left_to_wic_without_the_feature() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/gallery/spinner.webp");
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(animation::format(&bytes), None);
        match decoded(&bytes, 0) {
            Ok(picture) => assert!(picture.animation.is_none()),
            Err(e) => assert!(e.contains("feature `webp`"), "{e}"),
        }
    }

    #[test]
    fn large_animations_stream_at_the_size_shown() {
        // #2248: 20 frames of 800x800 take ~48.8 MiB, over the cache: they
        // stream at the size shown rather than shrinking to fit.
        use image::{Delay, Frame, codecs::gif::GifEncoder};
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            for i in 0..20u32 {
                let rgba = image::RgbaImage::from_fn(800, 800, |x, _| {
                    image::Rgba(if (x / 16 + i) % 2 == 0 {
                        [0, 0, 0, 255]
                    } else {
                        [255; 4]
                    })
                });
                let frame = Frame::from_parts(rgba, 0, 0, Delay::from_numer_denom_ms(100, 1));
                encoder.encode_frame(frame).unwrap();
            }
        }
        let picture = animation(&bytes, image::ImageFormat::Gif, 800)
            .unwrap()
            .unwrap();
        let a = picture.animation.as_ref().expect("still animates");
        assert!(a.streams());
        assert_eq!(a.len(), 20);
        assert!(picture.cost() <= animation::MAX_CACHED_BYTES);
        assert_eq!(picture.frame.size(), (800, 800));
        assert_eq!(picture.natural, Natural::Pixels(800, 800));
    }

    #[test]
    fn effect_transform_accounts_for_target_dpi() {
        let one_x = effect_scale((100.0, 50.0), (200.0, 100.0), 1.0);
        let two_x = effect_scale((100.0, 50.0), (200.0, 100.0), 2.0);
        assert_eq!(one_x, (0.5, 0.5));
        assert_eq!(two_x, (1.0, 1.0));

        // A radius of 10 is a deviation of 5 points at every DPI: the value
        // times the world scale, the DPI being the effect's own to apply.
        assert_eq!(effect_blur_sigma(10.0, one_x), 10.0);
        assert_eq!(effect_blur_sigma(10.0, two_x), 5.0);

        let stretched = effect_scale((100.0, 100.0), (200.0, 100.0), 2.0);
        assert_eq!(effect_blur_sigma(10.0, stretched), 5.0);
    }

    #[test]
    fn fits_images() {
        let n = (200.0, 100.0);
        let b = (100.0, 100.0);
        assert_eq!(
            fit(ResizeMode::Cover, ObjectPosition::CENTER, n, b),
            (-50.0, 0.0, 200.0, 100.0)
        );
        assert_eq!(
            fit(ResizeMode::Contain, ObjectPosition::CENTER, n, b),
            (0.0, 25.0, 100.0, 50.0)
        );
        assert_eq!(
            fit(ResizeMode::Stretch, ObjectPosition::CENTER, n, b),
            (0.0, 0.0, 100.0, 100.0)
        );
        // CSS's `object-fit: none` and `scale-down`.
        assert_eq!(
            fit(ResizeMode::Center, ObjectPosition::CENTER, n, b),
            (-50.0, 0.0, 200.0, 100.0)
        );
        assert_eq!(
            fit(ResizeMode::ScaleDown, ObjectPosition::CENTER, n, b),
            (0.0, 25.0, 100.0, 50.0)
        );
        for mode in [ResizeMode::Center, ResizeMode::ScaleDown] {
            assert_eq!(
                fit(mode, ObjectPosition::CENTER, n, (400.0, 400.0)),
                (100.0, 150.0, 200.0, 100.0)
            );
        }
        // `objectPosition`: a tall image covering its box shows its top.
        let top = ObjectPosition::parse("top").unwrap();
        assert_eq!(
            fit(ResizeMode::Cover, top, (100.0, 300.0), b),
            (0.0, 0.0, 100.0, 300.0)
        );
        let right = ObjectPosition::parse("right").unwrap();
        assert_eq!(
            fit(ResizeMode::Contain, right, (50.0, 100.0), b),
            (50.0, 0.0, 50.0, 100.0)
        );
    }

    #[test]
    fn tints_through_alpha() {
        let m = tint_matrix(nsh_core::Color::rgba(255, 0, 0, 255));
        // Red, of the input's alpha; nothing from its colors.
        assert_eq!(&m[15..19], &[1.0, 1.0, 0.0, 0.0]);
        assert!(m[..15].iter().all(|v| *v == 0.0));
    }

    #[test]
    fn a_recording_keeps_each_pictures_tint() {
        use windows::Win32::Graphics::Direct2D::{
            Common::{D2D_POINT_2U, D2D_RECT_U},
            D2D1_BITMAP_OPTIONS, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ,
            D2D1_BITMAP_OPTIONS_TARGET, D2D1_MAP_OPTIONS_READ,
        };
        use windows_numerics::Matrix3x2;
        let Ok(gfx) = crate::gfx::get() else {
            // No Direct3D device, not even WARP.
            return;
        };
        let dc = &gfx.dc;
        let props = |options: D2D1_BITMAP_OPTIONS| D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: options,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        let red = nsh_core::Color::rgba(255, 0, 0, 255);
        let blue = nsh_core::Color::rgba(0, 0, 255, 255);
        // SAFETY: COM calls on live objects of one device; `EndDraw`
        // follows each `BeginDraw`; the mapped memory is read before `Unmap`.
        unsafe {
            // An opaque 4 × 4 picture, drawn tinted red at the origin and
            // blue 10 points to the right, as two icons of a leaving screen.
            let white = [0xffu8; 4 * 4 * 4];
            let picture: ID2D1Image = dc
                .CreateBitmap(
                    D2D_SIZE_U {
                        width: 4,
                        height: 4,
                    },
                    Some(white.as_ptr().cast()),
                    16,
                    &props(D2D1_BITMAP_OPTIONS_NONE),
                )
                .unwrap()
                .cast()
                .unwrap();
            let list = dc.CreateCommandList().unwrap();
            dc.SetTarget(&list);
            dc.BeginDraw();
            for (tint, x) in [(red, 0.0), (blue, 10.0)] {
                dc.SetTransform(&Matrix3x2::translation(x, 0.0));
                with_effects(dc, |effects| {
                    draw_through(
                        dc,
                        effects,
                        picture.clone(),
                        Some(tint),
                        0.0,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                    );
                })
                .unwrap();
            }
            dc.SetTransform(&Matrix3x2::identity());
            dc.EndDraw(None, None).unwrap();
            dc.SetTarget(None);
            list.Close().unwrap();
            // Another picture drawn through the device's effects meanwhile,
            // as the window's next frame does.
            let size = D2D_SIZE_U {
                width: 16,
                height: 4,
            };
            let target = dc
                .CreateBitmap(size, None, 0, &props(D2D1_BITMAP_OPTIONS_TARGET))
                .unwrap();
            dc.SetTarget(&target);
            dc.BeginDraw();
            dc.Clear(None);
            with_effects(dc, |_| ()).unwrap();
            dc.DrawImage(
                &list,
                None,
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            // Played back after: an effect of the list without its input
            // failed the whole pass here.
            dc.EndDraw(None, None).unwrap();
            dc.SetTarget(None);
            let read = dc
                .CreateBitmap(
                    size,
                    None,
                    0,
                    &props(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW),
                )
                .unwrap();
            read.CopyFromBitmap(
                Some(&D2D_POINT_2U { x: 0, y: 0 }),
                &target,
                Some(&D2D_RECT_U {
                    left: 0,
                    top: 0,
                    right: 16,
                    bottom: 4,
                }),
            )
            .unwrap();
            let mapped = read.Map(D2D1_MAP_OPTIONS_READ).unwrap();
            // Row 1, column `x`.
            let px = |x: usize| {
                std::slice::from_raw_parts(mapped.bits.add(mapped.pitch as usize + x * 4), 4)
                    .to_vec()
            };
            // BGRA: each picture keeps the tint it was drawn with.
            let (left, right) = (px(1), px(11));
            read.Unmap().unwrap();
            assert_eq!(left, [0, 0, 255, 255]);
            assert_eq!(right, [255, 0, 0, 255]);
        }
    }

    #[test]
    fn trim_drops_cached_bitmaps_and_recreates_on_redraw() {
        use windows::Win32::Graphics::Direct2D::{
            Common::{D2D_POINT_2U, D2D_RECT_U},
            D2D1_BITMAP_OPTIONS, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ,
            D2D1_BITMAP_OPTIONS_TARGET, D2D1_MAP_OPTIONS_READ,
        };
        use windows_numerics::Matrix3x2;

        std::thread::spawn(|| {
            let Ok(gfx) = crate::gfx::get() else {
                return;
            };
            let surface = Surface::new(Default::default());

            // 32x32 bottom-up 32-bit uncompressed BGRA BMP (solid opaque green),
            // decoded via WIC so it runs even with `--no-default-features`.
            let (w, h) = (32u32, 32u32);
            let pixel_bytes = w * h * 4;
            let mut bmp = Vec::with_capacity(54 + pixel_bytes as usize);
            bmp.extend_from_slice(b"BM");
            bmp.extend_from_slice(&(54 + pixel_bytes).to_le_bytes());
            bmp.extend_from_slice(&0u32.to_le_bytes());
            bmp.extend_from_slice(&54u32.to_le_bytes());
            bmp.extend_from_slice(&40u32.to_le_bytes());
            bmp.extend_from_slice(&(w as i32).to_le_bytes());
            bmp.extend_from_slice(&(h as i32).to_le_bytes());
            bmp.extend_from_slice(&1u16.to_le_bytes());
            bmp.extend_from_slice(&32u16.to_le_bytes());
            bmp.extend_from_slice(&0u32.to_le_bytes());
            bmp.extend_from_slice(&pixel_bytes.to_le_bytes());
            bmp.extend_from_slice(&[0u8; 16]);
            for _ in 0..(w * h) {
                bmp.extend_from_slice(&[0, 255, 0, 255]);
            }
            assert_eq!(Natural::of(&bmp), Some(Natural::Pixels(w, h)));

            let source = ImageSource {
                uri: "data:image/bmp;nsh-key=trim-test-bmp".into(),
                data: Some(ImageData::new(bmp)),
                ..Default::default()
            };
            let ctx = context(&surface, &source.uri);
            let location = ctx.locate(&source).expect("memory image location");
            let request = Request {
                location,
                context: ctx,
                declared: source.size,
                want: Want::natural(1.0),
                frames: Frames::First,
                priority: Priority::Visible,
                progress: None,
            };

            let loaded_slot = Rc::new(RefCell::new(None));
            let slot = loaded_slot.clone();
            let _load = fetch(
                &surface,
                &source,
                Want::natural(1.0),
                Frames::First,
                Priority::Visible,
                None,
                Box::new(move |res| {
                    *slot.borrow_mut() = Some(res);
                }),
            );
            let pump_ui = || {
                let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
                // SAFETY: dispatching messages posted to this isolated test thread's queue.
                unsafe {
                    while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                        &mut msg,
                        None,
                        0,
                        0,
                        windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
                    )
                    .as_bool()
                    {
                        let _ = windows::Win32::UI::WindowsAndMessaging::TranslateMessage(&msg);
                        windows::Win32::UI::WindowsAndMessaging::DispatchMessageW(&msg);
                    }
                }
            };
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while loaded_slot.borrow().is_none() && std::time::Instant::now() < deadline {
                pump_ui();
                std::thread::sleep(Duration::from_millis(5));
            }
            let (picture, _lease) = loaded_slot
                .borrow_mut()
                .take()
                .expect("BMP image load completed")
                .expect("BMP image decoded");
            assert!(images().cached(&request).is_some());

            let white = Frame::from_bgra(16, 16, vec![255u8; 16 * 16 * 4]);
            let props = |options: D2D1_BITMAP_OPTIONS| D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: options,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let draw_pair = |gfx: &crate::gfx::Gfx, tint: nsh_core::Color| -> Option<Vec<u8>> {
                let bmp_gpu = picture.frame.bitmap(&gfx.dc)?;
                let white_gpu = white.bitmap(&gfx.dc)?;
                let target_size = D2D_SIZE_U {
                    width: 64,
                    height: 32,
                };
                // SAFETY: COM calls on live single-threaded graphics devices;
                // `EndDraw` follows `BeginDraw` and the readback stays mapped only while read.
                unsafe {
                    let target = gfx
                        .dc
                        .CreateBitmap(target_size, None, 0, &props(D2D1_BITMAP_OPTIONS_TARGET))
                        .ok()?;
                    gfx.dc.SetTarget(&target);
                    gfx.dc.BeginDraw();
                    gfx.dc.Clear(None);
                    gfx.dc.SetTransform(&Matrix3x2::identity());
                    gfx.dc.DrawBitmap(
                        &bmp_gpu,
                        Some(&rect_f(0.0, 0.0, 32.0, 32.0)),
                        1.0,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        None,
                        None,
                    );
                    gfx.dc.SetTransform(&Matrix3x2::translation(32.0, 0.0));
                    let white_img: ID2D1Image = white_gpu.cast().ok()?;
                    with_effects(&gfx.dc, |effects| {
                        draw_through(
                            &gfx.dc,
                            effects,
                            white_img,
                            Some(tint),
                            0.0,
                            D2D1_INTERPOLATION_MODE_LINEAR,
                        );
                    })?;
                    gfx.dc.SetTransform(&Matrix3x2::identity());
                    gfx.dc.EndDraw(None, None).ok()?;
                    gfx.dc.SetTarget(None);

                    let read = gfx
                        .dc
                        .CreateBitmap(
                            target_size,
                            None,
                            0,
                            &props(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW),
                        )
                        .ok()?;
                    read.CopyFromBitmap(
                        Some(&D2D_POINT_2U { x: 0, y: 0 }),
                        &target,
                        Some(&D2D_RECT_U {
                            left: 0,
                            top: 0,
                            right: 64,
                            bottom: 32,
                        }),
                    )
                    .ok()?;
                    let mapped = read.Map(D2D1_MAP_OPTIONS_READ).ok()?;
                    let mut out = Vec::with_capacity(64 * 32 * 4);
                    for row in 0..32usize {
                        let ptr = mapped.bits.add(row * mapped.pitch as usize);
                        out.extend_from_slice(std::slice::from_raw_parts(ptr, 64 * 4));
                    }
                    read.Unmap().ok()?;
                    Some(out)
                }
            };

            let initial = draw_pair(&gfx, nsh_core::Color::rgba(255, 0, 0, 255))
                .expect("initial draw with cached bitmaps");
            assert_eq!(
                &initial[(4 * 64 + 4) * 4..(4 * 64 + 4) * 4 + 4],
                &[0, 255, 0, 255]
            );
            assert_eq!(
                &initial[(4 * 64 + 36) * 4..(4 * 64 + 36) * 4 + 4],
                &[0, 0, 255, 255]
            );
            assert_eq!(bitmap_cache_stats(), (2, 32 * 32 * 4 + 16 * 16 * 4));
            assert!(picture.frame.counted.load(Ordering::Relaxed));
            assert_eq!(picture.frame.bitmap_threads.lock().unwrap().len(), 1);
            drop(gfx);

            crate::gfx::trim();
            assert!(crate::gfx::is_trimmed());
            assert_eq!(
                bitmap_cache_stats(),
                (0, 0),
                "gfx::trim() must drop cached image GPU BITMAPS"
            );
            assert!(
                images().cached(&request).is_some(),
                "decoded picture must remain in CPU image cache across gfx::trim()"
            );
            assert_eq!(picture.frame.data().len(), 32 * 32 * 4);

            // Restore: re-acquiring Gfx and drawing lazily recreates GPU bitmaps
            // from CPU pixels cleanly without re-decoding or duplicating thread records.
            let gfx = crate::gfx::get().expect("reacquire gfx after trim");
            assert!(!crate::gfx::is_trimmed());
            let restored = draw_pair(&gfx, nsh_core::Color::rgba(0, 0, 255, 255))
                .expect("restored draw recreates bitmaps");
            assert_eq!(
                &restored[(4 * 64 + 4) * 4..(4 * 64 + 4) * 4 + 4],
                &[0, 255, 0, 255]
            );
            assert_eq!(
                &restored[(4 * 64 + 36) * 4..(4 * 64 + 36) * 4 + 4],
                &[255, 0, 0, 255]
            );
            assert_eq!(bitmap_cache_stats(), (2, 32 * 32 * 4 + 16 * 16 * 4));
            assert_eq!(picture.frame.bitmap_threads.lock().unwrap().len(), 1);
            assert!(picture.frame.counted.load(Ordering::Relaxed));
            drop(gfx);

            // Repeated hide -> trim cycle drops recreated bitmaps again.
            crate::gfx::trim();
            assert_eq!(bitmap_cache_stats(), (0, 0));

            drop(_lease);
            drop(picture);
            drop(white);
            drop(surface);
        })
        .join()
        .expect("isolated image trim thread panicked");
    }

    #[test]
    fn snapped_1to1_origin_snaps_native_bitmaps_under_translation() {
        for (scale, fw, fh) in [
            (1.0_f32, 20.0_f32, 20.0_f32),
            (1.25, 16.0, 16.0),
            (1.5, 16.0, 12.0),
        ] {
            let bitmap = ((fw * scale).round(), (fh * scale).round());
            let t = Matrix3x2::translation(7.0, 9.0);
            let (sx, sy) = snapped_1to1_origin(t, (0.0, 0.0, fw, fh), bitmap, scale)
                .expect("a native-size bitmap snaps");
            let px = (sx + 7.0) * scale;
            let py = (sy + 9.0) * scale;
            assert!(
                (px - px.round()).abs() < 1e-3,
                "left edge lands on a whole device pixel at scale {scale}: {px}"
            );
            assert!(
                (py - py.round()).abs() < 1e-3,
                "top edge lands on a whole device pixel at scale {scale}: {py}"
            );
            assert!((bitmap.0 - fw * scale).abs() < 0.01);
            assert!((bitmap.1 - fh * scale).abs() < 0.01);
        }
        let t = Matrix3x2::translation(7.0, 9.0);
        // A bitmap that is not the destination's device pixels keeps the
        // existing interpolation: a 1× bitmap stretched on a 1.5× display, and
        // one a pixel short in one direction.
        assert!(snapped_1to1_origin(t, (0.0, 0.0, 16.0, 16.0), (16.0, 16.0), 1.5).is_none());
        assert!(snapped_1to1_origin(t, (0.0, 0.0, 16.0, 16.0), (24.0, 23.0), 1.5).is_none());
        // Scaled or rotated views stay on the existing path.
        let bitmap = (20.0, 20.0);
        let scaled = Matrix3x2 {
            M11: 0.5,
            M12: 0.0,
            M21: 0.0,
            M22: 0.5,
            M31: 0.0,
            M32: 0.0,
        };
        assert!(snapped_1to1_origin(scaled, (0.0, 0.0, 20.0, 20.0), bitmap, 1.0).is_none());
        let rotated = Matrix3x2 {
            M11: 1.0,
            M12: 0.1,
            M21: -0.1,
            M22: 1.0,
            M31: 0.0,
            M32: 0.0,
        };
        assert!(snapped_1to1_origin(rotated, (0.0, 0.0, 20.0, 20.0), bitmap, 1.0).is_none());
    }

    fn pump_ui_messages() {
        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        // SAFETY: dispatching messages posted to the calling test thread's queue.
        unsafe {
            while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                &mut msg,
                None,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
            )
            .as_bool()
            {
                let _ = windows::Win32::UI::WindowsAndMessaging::TranslateMessage(&msg);
                windows::Win32::UI::WindowsAndMessaging::DispatchMessageW(&msg);
            }
        }
    }

    fn wait_for_image_size(view: &NshView, expected: (u32, u32)) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if view
                .state()
                .image
                .as_ref()
                .and_then(|i| i.image.as_ref())
                .is_some_and(|p| p.frame.size() == expected)
            {
                return;
            }
            pump_ui_messages();
            std::thread::sleep(Duration::from_millis(5));
        }
        let actual = view
            .state()
            .image
            .as_ref()
            .and_then(|i| i.image.as_ref())
            .map(|p| p.frame.size());
        panic!("timed out waiting for SVG pixel size {expected:?}, got {actual:?}");
    }

    /// The source an `image()` of a buffer of one `pixel` repeated mounts.
    fn pixels_source(pixel: [u8; 4]) -> ImageSource {
        use nsh_core::{
            ApproxTextEngine, Core, MountItem,
            element::{ImageSrc, Root},
            prelude::*,
        };

        thread_local! {
            static SOURCE: RefCell<Option<ImageSrc>> = const { RefCell::new(None) };
        }
        #[component]
        fn TestImage() -> impl IntoElement {
            image(SOURCE.with_borrow_mut(|s| s.take().unwrap()))
        }
        SOURCE.set(Some(ImageSrc::rgba(4, 4, pixel.repeat(16))));
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(100.0), Points(100.0)));
        core.mount_root(&Root::of::<TestImage>());
        let batch = core.commit().unwrap();
        batch
            .items
            .into_iter()
            .find_map(|item| match item {
                MountItem::Image { source, .. } => source,
                _ => None,
            })
            .expect("an image")
    }

    #[test]
    fn a_pixel_buffer_shows_until_the_next_one_is_ready() {
        use nsh_core::{MountItem, ViewKind};

        if crate::gfx::get().is_err() {
            // No Direct3D device, not even WARP.
            return;
        }
        let surface = Surface::new(Default::default());
        surface.mounter.borrow_mut().apply(
            &surface,
            &MountItem::Create {
                id: 2,
                kind: ViewKind::Image,
            },
        );
        let view = surface.view(2).unwrap();
        view.state_mut().frame.size = nsh_core::geometry::size(Points(16.0), Points(16.0));
        // What the view draws in its middle: red, green, blue, alpha.
        let center = || {
            let drawn = crate::render::snapshot(&surface, 1.0, Some(&view)).unwrap();
            let at = ((drawn.height / 2 * drawn.width + drawn.width / 2) * 4) as usize;
            let [b, g, r, a] = drawn.data[at..at + 4].try_into().unwrap();
            [r, g, b, a]
        };
        let wait = |done: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !done() {
                assert!(Instant::now() < deadline, "the buffer never showed");
                pump_ui_messages();
                std::thread::sleep(Duration::from_millis(2));
            }
        };

        // The window behind the view.
        const NONE: [u8; 4] = [255; 4];
        const RED: [u8; 4] = [255, 0, 0, 255];
        const GREEN: [u8; 4] = [0, 255, 0, 255];
        const BLUE: [u8; 4] = [0, 0, 255, 255];
        let show = |source: &ImageSource, fade_ms: Option<f32>| {
            let options = ImageOptions {
                fade_ms,
                ..Default::default()
            };
            set(&surface, &view, Some(source), ResizeMode::Stretch, &options);
        };
        let generation = || view.state().image.as_ref().unwrap().generation;
        let settled = || {
            let s = view.state();
            let i = s.image.as_ref().unwrap();
            i.image.is_some() && i.previous.is_none() && i.earlier.is_none()
        };

        show(&pixels_source(RED), None);
        assert_eq!(center(), NONE);
        wait(&settled);
        assert_eq!(center(), RED);

        // The next buffer loads on another thread: the last one stays, and
        // the new one takes its place at once.
        show(&pixels_source(GREEN), Some(10_000.0));
        assert_eq!(center(), RED);
        let previous = |i: &ImageState| i.previous.as_ref().unwrap().frame.data().is_empty();
        assert!(
            previous(view.state().image.as_ref().unwrap()),
            "its bitmap is enough"
        );
        wait(&settled);
        assert_eq!(center(), GREEN);

        // Buffers that come faster than they load: the first of them still
        // gets to show, whatever came after it.
        show(&pixels_source(RED), None);
        let first = generation();
        show(&pixels_source(GREEN), None);
        show(&pixels_source(BLUE), None);
        assert_eq!(center(), GREEN);
        loaded(
            &surface,
            &view,
            first,
            Ok((from_rgba((4, 4, &RED.repeat(16))).unwrap(), Lease::none())),
            true,
        );
        assert_eq!(center(), RED);
        assert!(view.state().image.as_ref().unwrap().earlier.is_none());
        wait(&settled);
        assert_eq!(center(), BLUE);

        // One that fails leaves nothing behind.
        show(&pixels_source(RED), None);
        assert_eq!(center(), BLUE);
        let failed = Err("failed".to_owned());
        loaded(&surface, &view, generation(), failed, true);
        assert_eq!(center(), NONE);

        // Another image clears the view, as it always did.
        show(&pixels_source(RED), None);
        wait(&settled);
        let other = ImageSource {
            uri: "asset:/missing.png".into(),
            ..Default::default()
        };
        show(&other, None);
        assert_eq!(center(), NONE);
        show(&pixels_source(GREEN), None);
        assert_eq!(center(), NONE);
        wait(&settled);
        set(
            &surface,
            &view,
            None,
            ResizeMode::Stretch,
            &ImageOptions::default(),
        );
        assert_eq!(center(), NONE);
    }

    #[test]
    fn svg_image_re_rasterizes_on_dpi_scale_up_and_down() {
        use nsh_core::{Bounds, MountItem, ViewKind, geometry::point};

        std::thread::spawn(|| {
            let surface = Surface::new(Default::default());
            surface.resized((800, 600), 1.0);
            {
                let mut m = surface.mounter.borrow_mut();
                m.apply(
                    &surface,
                    &MountItem::Create {
                        id: 2,
                        kind: ViewKind::Image,
                    },
                );
                m.apply(
                    &surface,
                    &MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: 2,
                        before: None,
                    },
                );
                m.apply(
                    &surface,
                    &MountItem::Frame {
                        id: 2,
                        frame: Bounds::new(
                            point(Points(12.0), Points(10.0)),
                            size(Points(16.0), Points(16.0)),
                        ),
                    },
                );
            }
            let view = surface.view(2).unwrap();
            let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><rect x="4" y="4" width="16" height="16" fill="#000"/></svg>"##;
            let source = ImageSource {
                uri: "data:image/svg+xml;nsh-key=dpi-rescale-test-svg".into(),
                data: Some(ImageData::new(svg.to_vec())),
                ..Default::default()
            };
            set(&surface, &view, Some(&source), ResizeMode::Contain, &Default::default());
            wait_for_image_size(&view, (16, 16));

            // Scale up 100% -> 150% -> 200% with identical 16x16 pt layout frame.
            surface.resized((1200, 900), 1.5);
            wait_for_image_size(&view, (24, 24));

            surface.resized((1600, 1200), 2.0);
            wait_for_image_size(&view, (32, 32));

            // Scale down 200% -> 125% -> 100% must re-rasterize 1:1 instead of
            // keeping the 32x32 bitmap for bilinear downsampling.
            surface.resized((1000, 750), 1.25);
            wait_for_image_size(&view, (20, 20));

            surface.resized((800, 600), 1.0);
            wait_for_image_size(&view, (16, 16));

            // Rapid consecutive DPI jumps must drop obsolete in-flight reloads
            // and converge to the final display scale.
            surface.resized((1000, 750), 1.25);
            surface.resized((1200, 900), 1.5);
            surface.resized((1600, 1200), 2.0);
            wait_for_image_size(&view, (32, 32));
        })
        .join()
        .expect("svg dpi rescale thread panicked");
    }

    #[test]
    fn svg_image_uses_owning_app_window_scale() {
        use nsh_core::{Bounds, MountItem, ViewKind, geometry::point};

        std::thread::spawn(|| {
            let app = crate::app::AppView::new(None, Default::default()).unwrap();
            let surface = app.surface();
            surface.resized((800, 600), 1.0);
            let _hwnd = crate::app_window::tests::open_test_window(surface, 7, None);
            crate::app_window::tests::set_test_scale(surface, 7, 2.0);
            let win_root = surface.view(7).unwrap();

            {
                let mut m = surface.mounter.borrow_mut();
                m.apply(
                    surface,
                    &MountItem::Create {
                        id: 8,
                        kind: ViewKind::Image,
                    },
                );
                m.apply(
                    surface,
                    &MountItem::Frame {
                        id: 8,
                        frame: Bounds::new(
                            point(Points(0.0), Points(0.0)),
                            size(Points(16.0), Points(16.0)),
                        ),
                    },
                );
            }
            let view = surface.view(8).unwrap();
            view.insert_before(&win_root, None);

            let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><circle cx="12" cy="12" r="8" fill="#000"/></svg>"##;
            let source = ImageSource {
                uri: "data:image/svg+xml;nsh-key=app-window-scale-svg".into(),
                data: Some(ImageData::new(svg.to_vec())),
                ..Default::default()
            };
            set(surface, &view, Some(&source), ResizeMode::Contain, &Default::default());
            wait_for_image_size(&view, (32, 32));

            // Window scale changes on that AppWindow subtree directly.
            crate::app_window::tests::set_test_scale(surface, 7, 1.5);
            surface.scale_changed_in(&win_root, 1.5);
            wait_for_image_size(&view, (24, 24));

            crate::app_window::close_all(surface);
        })
        .join()
        .expect("app window svg scale thread panicked");
    }

    #[test]
    fn loading_lists_only_visible_pending_images() {
        use nsh_core::ViewKind;

        let root = NshView::new(0, ViewKind::View);
        let visible = NshView::new(2, ViewKind::Image);
        let hidden = NshView::new(3, ViewKind::Image);
        let concealed_box = NshView::new(4, ViewKind::View);
        let concealed = NshView::new(5, ViewKind::Image);
        let settled = NshView::new(6, ViewKind::Image);

        visible.insert_before(&root, None);
        hidden.insert_before(&root, None);
        concealed_box.insert_before(&root, None);
        concealed.insert_before(&concealed_box, None);
        settled.insert_before(&root, None);

        for (view, uri) in [
            (&visible, "asset:/visible.png"),
            (&hidden, "asset:/hidden.png"),
            (&concealed, "asset:/concealed.png"),
            (&settled, "asset:/settled.png"),
        ] {
            create(view);
            let mut s = view.state_mut();
            let image = s.image.as_mut().unwrap();
            image.source = Some(ImageSource {
                uri: uri.into(),
                ..Default::default()
            });
        }
        visible.state_mut().image.as_mut().unwrap().deferred = true;
        hidden.state_mut().style.hidden = true;
        hidden.state_mut().image.as_mut().unwrap().deferred = true;
        concealed_box.state_mut().concealed = true;
        concealed.state_mut().image.as_mut().unwrap().fade = Some(Fade {
            start: None,
            duration: 0.2,
        });

        assert_eq!(loading(&root), vec!["asset:/visible.png".to_owned()]);

        {
            let mut s = visible.state_mut();
            let image = s.image.as_mut().unwrap();
            image.deferred = false;
            image.fade = Some(Fade {
                start: None,
                duration: 0.2,
            });
        }
        assert_eq!(loading(&root), vec!["asset:/visible.png".to_owned()]);

        visible.state_mut().image.as_mut().unwrap().fade = None;
        assert!(loading(&root).is_empty());
    }

    #[test]
    fn overwritten_local_png_gif_and_scaled_image_swap_without_flash() {
        use std::{io::Write, time::UNIX_EPOCH};

        use nsh_core::{Bounds, MountItem, ViewKind, geometry::point};

        struct TempDir(std::path::PathBuf);
        impl TempDir {
            fn new(name: &str) -> Self {
                let dir = std::env::temp_dir()
                    .join(format!("nsh-win-image-{name}-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).unwrap();
                Self(dir)
            }
        }
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn write_at(path: &std::path::Path, bytes: &[u8], modified: std::time::SystemTime) {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(path)
                .unwrap();
            file.write_all(bytes).unwrap();
            file.flush().unwrap();
            file.set_modified(modified).unwrap();
        }

        fn two_frame_gif(first: [u8; 4], second: [u8; 4]) -> Vec<u8> {
            use image::{Delay, Frame, RgbaImage, codecs::gif::GifEncoder};
            let mut out = Vec::new();
            let mut encoder = GifEncoder::new(&mut out);
            let delay = Delay::from_numer_denom_ms(100, 1);
            let f1 =
                Frame::from_parts(RgbaImage::from_pixel(2, 2, image::Rgba(first)), 0, 0, delay);
            let f2 = Frame::from_parts(
                RgbaImage::from_pixel(2, 2, image::Rgba(second)),
                0,
                0,
                delay,
            );
            encoder.encode_frames([f1, f2]).unwrap();
            drop(encoder);
            out
        }

        fn first_pixel(view: &NshView) -> [u8; 4] {
            let s = view.state();
            let pic = s.image.as_ref().unwrap().image.as_ref().unwrap();
            let (w, h) = pic.frame.size();
            let idx = ((h / 2) * w + (w / 2)) as usize * 4;
            pic.frame.data()[idx..idx + 4].try_into().unwrap()
        }

        fn wait_until(mut predicate: impl FnMut() -> bool, what: &str) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !predicate() {
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                pump_ui_messages();
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        let handle = std::thread::spawn(|| {
            let dir = TempDir::new("overwrite-swap");
            let t1 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
            let t2 = t1 + Duration::from_secs(2);
            let options = ImageOptions {
                fade_ms: Some(250.0),
                ..Default::default()
            };
            let surface = Surface::new(Default::default());
            surface.resized((800, 600), 1.0);
            let make_image = |id: nsh_core::NodeId| {
                let mut m = surface.mounter.borrow_mut();
                m.apply(
                    &surface,
                    &MountItem::Create {
                        id,
                        kind: ViewKind::Image,
                    },
                );
                m.apply(
                    &surface,
                    &MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: id,
                        before: None,
                    },
                );
                m.apply(
                    &surface,
                    &MountItem::Frame {
                        id,
                        frame: Bounds::new(
                            point(Points(0.0), Points(0.0)),
                            size(Points(16.0), Points(16.0)),
                        ),
                    },
                );
                drop(m);
                surface.view(id).unwrap()
            };

            // 1. Overwritten local PNG: remounting hits cache synchronously
            //    with no fade and swaps to the new pixels once stat completes.
            let png_path = dir.0.join("swatch.png");
            write_at(
                &png_path,
                &nsh_core::image::rgba_png(4, 4, &[255, 0, 0, 255].repeat(16)),
                t1,
            );
            let png_src = ImageSource {
                uri: png_path.to_string_lossy().into_owned().into(),
                ..Default::default()
            };
            let png_v1 = make_image(2);
            set(
                &surface,
                &png_v1,
                Some(&png_src),
                ResizeMode::Contain,
                &options,
            );
            wait_until(
                || png_v1.state().image.as_ref().unwrap().image.is_some(),
                "initial png",
            );
            assert_eq!(first_pixel(&png_v1), [0, 0, 255, 255]);

            write_at(
                &png_path,
                &nsh_core::image::rgba_png(4, 4, &[0, 0, 255, 255].repeat(16)),
                t2,
            );
            let png_v2 = make_image(3);
            set(
                &surface,
                &png_v2,
                Some(&png_src),
                ResizeMode::Contain,
                &options,
            );
            {
                let s = png_v2.state();
                let img = s.image.as_ref().unwrap();
                assert!(
                    img.image.is_some(),
                    "remount must show cached PNG immediately"
                );
                assert!(
                    img.fade.is_none(),
                    "cached hit must not replay fadeDuration"
                );
                assert!(
                    img.refresh.is_some(),
                    "remount must revalidate overwritten PNG"
                );
            }
            assert_eq!(first_pixel(&png_v2), [0, 0, 255, 255]);
            wait_until(
                || first_pixel(&png_v2) == [255, 0, 0, 255],
                "revalidated png pixels",
            );
            assert!(png_v2.state().image.as_ref().unwrap().fade.is_none());
            assert!(png_v2.state().image.as_ref().unwrap().refresh.is_none());

            // 2. Overwritten animated GIF: swaps in the replacement animation
            //    and restarts playback cleanly without flashing.
            let gif_path = dir.0.join("anim.gif");
            write_at(
                &gif_path,
                &two_frame_gif([255, 0, 0, 255], [0, 255, 0, 255]),
                t1,
            );
            let gif_src = ImageSource {
                uri: gif_path.to_string_lossy().into_owned().into(),
                ..Default::default()
            };
            let gif_v1 = make_image(4);
            set(
                &surface,
                &gif_v1,
                Some(&gif_src),
                ResizeMode::Contain,
                &options,
            );
            wait_until(
                || gif_v1.state().image.as_ref().unwrap().image.is_some(),
                "initial gif",
            );
            assert!(gif_v1.state().image.as_ref().unwrap().playback.is_some());
            assert_eq!(first_pixel(&gif_v1), [0, 0, 255, 255]);

            write_at(
                &gif_path,
                &two_frame_gif([0, 0, 255, 255], [255, 255, 0, 255]),
                t2,
            );
            let gif_v2 = make_image(5);
            set(
                &surface,
                &gif_v2,
                Some(&gif_src),
                ResizeMode::Contain,
                &options,
            );
            assert!(gif_v2.state().image.as_ref().unwrap().image.is_some());
            assert!(gif_v2.state().image.as_ref().unwrap().fade.is_none());
            wait_until(
                || first_pixel(&gif_v2) == [255, 0, 0, 255],
                "revalidated gif pixels",
            );
            assert!(gif_v2.state().image.as_ref().unwrap().playback.is_some());
            assert!(gif_v2.state().image.as_ref().unwrap().fade.is_none());
            assert!(gif_v2.state().image.as_ref().unwrap().refresh.is_none());

            // 3. Cached local SVG overwritten before a DPI scale change:
            //    `scale_changed_to` serves the cached 2x picture immediately
            //    and swaps in the overwritten SVG via background refresh.
            let svg_path = dir.0.join("badge.svg");
            let svg_red = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#ff0000"/></svg>"##;
            let svg_blue = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#0000ff"/></svg>"##;
            write_at(&svg_path, svg_red, t1);
            let svg_src = ImageSource {
                uri: svg_path.to_string_lossy().into_owned().into(),
                ..Default::default()
            };
            let svg_v = make_image(6);
            set(
                &surface,
                &svg_v,
                Some(&svg_src),
                ResizeMode::Contain,
                &options,
            );
            wait_until(
                || svg_v.state().image.as_ref().unwrap().image.is_some(),
                "initial svg 1x",
            );
            assert_eq!(first_pixel(&svg_v), [0, 0, 255, 255]);

            let ctx = context(&surface, &svg_src.uri);
            let req_2x = Request {
                location: ctx.locate(&svg_src).unwrap(),
                context: ctx,
                declared: None,
                want: want_at(2.0, size(Points(16.0), Points(16.0)), ResizeMode::Contain),
                frames: Frames::All,
                priority: Priority::Visible,
                progress: None,
            };
            let (tx, rx) = std::sync::mpsc::channel();
            images()
                .load_keyed(
                    req_2x,
                    Box::new(move |r| {
                        let _ = tx.send(r);
                    }),
                )
                .detach();
            let (_decoded_2x, key_2x, _lease_2x) =
                rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
            assert_eq!(key_2x.longest, 32);

            write_at(&svg_path, svg_blue, t2);
            scale_changed_to(&surface, &svg_v, 2.0);
            assert!(svg_v.state().image.as_ref().unwrap().refresh.is_some());
            wait_until(
                || first_pixel(&svg_v) == [255, 0, 0, 255],
                "revalidated svg 2x pixels",
            );
            assert!(svg_v.state().image.as_ref().unwrap().refresh.is_none());
        });
        handle.join().unwrap();
    }

    #[test]
    fn replaced_local_png_reports_new_dimensions_without_duplicate_same_size_loads() {
        use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

        use nsh_core::{
            EventMask, MountItem, ViewKind,
            geometry::{Bounds, Points, point, size},
        };

        struct TempDir(std::path::PathBuf);
        impl TempDir {
            fn new(name: &str) -> Self {
                static N: AtomicU64 = AtomicU64::new(0);
                let dir = std::env::temp_dir().join(format!(
                    "nsh-win-img-{name}-{}-{}",
                    std::process::id(),
                    N.fetch_add(1, Ordering::Relaxed)
                ));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).unwrap();
                Self(dir)
            }
        }
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn write_at(path: &std::path::Path, bytes: &[u8], modified: SystemTime) {
            use std::io::Write as _;
            let mut file = std::fs::File::create(path).unwrap();
            file.write_all(bytes).unwrap();
            file.flush().unwrap();
            file.set_modified(modified).unwrap();
        }

        fn center_pixel(view: &NshView) -> [u8; 4] {
            let s = view.state();
            let pic = s.image.as_ref().unwrap().image.as_ref().unwrap();
            let (w, h) = pic.frame.size();
            let idx = ((h / 2) * w + (w / 2)) as usize * 4;
            pic.frame.data()[idx..idx + 4].try_into().unwrap()
        }

        fn wait_until(mut predicate: impl FnMut() -> bool, what: &str) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !predicate() {
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                pump_ui_messages();
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn load_sizes(surface: &Surface, id: NodeId) -> Vec<(i32, i32)> {
            surface
                .take_events()
                .into_iter()
                .filter_map(|(node, kind, payload)| match (node == id, kind, payload) {
                    (true, EventKind::Load, EventPayload::Image(s)) => {
                        Some((s.width.0, s.height.0))
                    }
                    _ => None,
                })
                .collect()
        }

        let handle = std::thread::spawn(|| {
            let dir = TempDir::new("replaced-dims");
            let t1 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
            let t2 = t1 + Duration::from_secs(86_400);
            let t3 = t2 + Duration::from_secs(86_400);
            let options = ImageOptions {
                fade_ms: Some(250.0),
                ..Default::default()
            };
            let surface = Surface::new(Default::default());
            surface.record_events();
            surface.resized((800, 600), 1.0);
            let make_image = |id: NodeId| {
                let mut mask = EventMask::default();
                mask.set(EventKind::Load, true);
                mask.set(EventKind::LoadEnd, true);
                let mut m = surface.mounter.borrow_mut();
                m.apply(
                    &surface,
                    &MountItem::Create {
                        id,
                        kind: ViewKind::Image,
                    },
                );
                m.apply(&surface, &MountItem::Events { id, events: mask });
                m.apply(
                    &surface,
                    &MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: id,
                        before: None,
                    },
                );
                m.apply(
                    &surface,
                    &MountItem::Frame {
                        id,
                        frame: Bounds::new(
                            point(Points(0.0), Points(0.0)),
                            size(Points(64.0), Points(64.0)),
                        ),
                    },
                );
                drop(m);
                surface.view(id).unwrap()
            };

            let png_path = dir.0.join("current.png");
            write_at(
                &png_path,
                &nsh_core::image::rgba_png(32, 32, &[255, 0, 0, 255].repeat(32 * 32)),
                t1,
            );
            let src = ImageSource {
                uri: png_path.to_string_lossy().into_owned().into(),
                ..Default::default()
            };

            // 1. Initial mount loads the 32x32 red PNG and reports 32x32.
            let v1 = make_image(2);
            set(&surface, &v1, Some(&src), ResizeMode::Contain, &options);
            wait_until(
                || v1.state().image.as_ref().unwrap().image.is_some(),
                "initial 32x32 png",
            );
            assert_eq!(center_pixel(&v1), [0, 0, 255, 255]);
            assert_eq!(load_sizes(&surface, 2), vec![(32, 32)]);

            // 2. Replace with a 160x32 blue PNG and remount: hits the 32x32
            //    cache synchronously without fading, then swaps to blue and
            //    reports the new 160x32 dimensions on the same mount.
            write_at(
                &png_path,
                &nsh_core::image::rgba_png(160, 32, &[0, 0, 255, 255].repeat(160 * 32)),
                t2,
            );
            let v2 = make_image(3);
            set(&surface, &v2, Some(&src), ResizeMode::Contain, &options);
            {
                let s = v2.state();
                let img = s.image.as_ref().unwrap();
                assert!(img.image.is_some(), "cached hit shows immediately");
                assert!(img.fade.is_none(), "cached hit must not fade");
                assert!(img.refresh.is_some(), "unbundled file must revalidate");
            }
            assert_eq!(load_sizes(&surface, 3), vec![(32, 32)]);
            wait_until(
                || center_pixel(&v2) == [255, 0, 0, 255],
                "revalidated 160x32 blue png",
            );
            assert!(v2.state().image.as_ref().unwrap().fade.is_none());
            assert!(v2.state().image.as_ref().unwrap().refresh.is_none());
            assert_eq!(load_sizes(&surface, 3), vec![(160, 32)]);

            // 3. Subsequent remount with unchanged file reports 160x32 once.
            let v3 = make_image(4);
            set(&surface, &v3, Some(&src), ResizeMode::Contain, &options);
            assert!(v3.state().image.as_ref().unwrap().fade.is_none());
            assert_eq!(load_sizes(&surface, 4), vec![(160, 32)]);
            std::thread::sleep(Duration::from_millis(80));
            pump_ui_messages();
            assert!(load_sizes(&surface, 4).is_empty());

            // 4. Same-dimension replacement (160x32 blue -> 160x32 green)
            //    swaps pixels silently without emitting a duplicate onLoad.
            write_at(
                &png_path,
                &nsh_core::image::rgba_png(160, 32, &[0, 255, 0, 255].repeat(160 * 32)),
                t3,
            );
            let v4 = make_image(5);
            set(&surface, &v4, Some(&src), ResizeMode::Contain, &options);
            assert_eq!(load_sizes(&surface, 5), vec![(160, 32)]);
            wait_until(
                || center_pixel(&v4) == [0, 255, 0, 255],
                "revalidated same-size green png",
            );
            assert!(v4.state().image.as_ref().unwrap().fade.is_none());
            assert!(load_sizes(&surface, 5).is_empty());
        });
        handle.join().unwrap();
    }
}
