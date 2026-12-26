//! In-process native view capture and offscreen surface hosting.

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use nsh_engine::App;
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSBitmapFormat, NSBitmapImageFileType, NSBitmapImageRep,
    NSBitmapImageRepPropertyKey, NSColorSpace, NSDeviceRGBColorSpace, NSView, NSWindow,
    NSWindowStyleMask,
};
use objc2_foundation::{NSDate, NSDictionary, NSPoint, NSRect, NSRunLoop, NSSize};

use crate::{AppOptions, AppView};

/// Renders `window`'s content view in process (`cacheDisplayInRect:`) into an
/// [`NSBitmapImageRep`], ordering sublayers by `zPosition` and hiding masked
/// shader children for the shot.
pub(crate) fn bitmap(
    window: &NSWindow,
    pixels: Option<(u32, u32)>,
) -> Result<Retained<NSBitmapImageRep>, String> {
    let view = window.contentView().ok_or("the window has no content")?;
    view.layoutSubtreeIfNeeded();
    if let Some(layer) = view.layer() {
        crate::surface::quiet(|| order_by_z(&layer));
    }
    let bounds = view.bounds();
    let rep = if let Some((width, height)) = pixels {
        // SAFETY: AppKit owns the interleaved premultiplied RGBA allocation;
        // no external planes are supplied and the buffer is retagged as sRGB.
        let rep = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                width as isize,
                height as isize,
                8,
                4,
                true,
                false,
                NSDeviceRGBColorSpace,
                NSBitmapFormat::empty(),
                width as isize * 4,
                32,
            )
        };
        let rep = rep.ok_or("cannot allocate native RGBA bitmap")?;
        let rep = rep
            .bitmapImageRepByRetaggingWithColorSpace(&NSColorSpace::sRGBColorSpace())
            .ok_or("cannot tag native RGBA bitmap as sRGB")?;
        rep.setSize(NSSize::new(bounds.size.width, bounds.size.height));
        rep
    } else {
        view.bitmapImageRepForCachingDisplayInRect(bounds)
            .ok_or("cannot make a bitmap of the window")?
    };
    // An in-process picture draws masked layers whole: the children of effects
    // (shown through their shader's frames) stay out of it.
    let hidden = crate::shader::hide_masked(window);
    view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
    hidden.iter().for_each(|view| view.setHidden(false));
    Ok(rep)
}

/// Encodes an [`NSBitmapImageRep`] as PNG bytes.
pub(crate) fn png(rep: &NSBitmapImageRep) -> Result<Vec<u8>, String> {
    let properties = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::new();
    // SAFETY: an empty property dictionary is valid for PNG encoding.
    let data =
        unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &properties) };
    Ok(data.ok_or("cannot encode the picture")?.to_vec())
}

/// Orders the sublayers of `layer` and its sublayers by their `zPosition`
/// (keeping their order where it is equal), as Core Animation composites
/// them: `cacheDisplayInRect:` draws sublayers in their order and ignores
/// `zPosition`, so a decoration added before a layer it is above (a
/// border's stroke before a gradient) would look covered in the shot. The
/// window looks the same either way.
pub(crate) fn order_by_z(layer: &objc2_quartz_core::CALayer) {
    // SAFETY: the main thread reads the layer tree, which nothing else
    // changes meanwhile.
    let Some(sublayers) = (unsafe { layer.sublayers() }) else {
        return;
    };
    let layers: Vec<Retained<objc2_quartz_core::CALayer>> = sublayers.to_vec();
    let sorted = layers
        .windows(2)
        .all(|w| w[0].zPosition() <= w[1].zPosition());
    if !sorted {
        let mut by_z = layers.clone();
        by_z.sort_by(|a, b| a.zPosition().total_cmp(&b.zPosition()));
        for (i, l) in by_z.iter().enumerate() {
            layer.insertSublayer_atIndex(l, i as u32);
        }
    }
    for l in &layers {
        order_by_z(l);
    }
}

/// An [`AppView`] hosted in a borderless `NSWindow` that is never ordered on
/// screen, for in-process offscreen bitmap and PNG capture without popping a
/// window over foreground apps or intercepting input.
///
/// The backing window is attached solely so AppKit and `NshView` treat the
/// subtree as mounted in a window and inherit the display's backing scale;
/// dropping `OffscreenSurface` stops the engine and closes the window.
pub struct OffscreenSurface {
    view: Rc<AppView>,
    window: Retained<NSWindow>,
}

impl OffscreenSurface {
    /// Creates an offscreen surface on the main thread without activating the
    /// application or ordering any window onto the screen.
    pub fn new(mtm: MainThreadMarker, options: AppOptions) -> Self {
        let _app = NSApplication::sharedApplication(mtm);
        let width = options.size.0.max(1) as f64;
        let height = options.size.1.max(1) as f64;
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height));
        // SAFETY: borderless buffered window created on the main thread and
        // owned until `Drop` closes it.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: Rust ownership releases the window rather than AppKit's close
        // autorelease.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setHasShadow(false);
        window.setIgnoresMouseEvents(true);
        let view = AppView::new(mtm, options);
        window.setContentView(Some(&view.view()));
        Self { view, window }
    }

    /// Loads an app into the underlying [`AppView`].
    pub fn load(&self, app: impl Into<App>) {
        self.view.load(app.into());
    }

    /// The underlying [`AppView`].
    pub fn app(&self) -> &Rc<AppView> {
        &self.view
    }

    /// The root `NSView` hosted in the offscreen window.
    pub fn view(&self) -> Retained<NSView> {
        self.view.view()
    }

    /// The never-ordered-on-screen backing `NSWindow`.
    pub fn window(&self) -> &NSWindow {
        &self.window
    }

    /// Runs the current main `NSRunLoop` in short slices for `duration` so
    /// pending engine commits and layout passes settle.
    pub fn pump(&self, duration: Duration) {
        let deadline = Instant::now() + duration;
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let step = remaining.min(Duration::from_millis(20));
            let until = NSDate::dateWithTimeIntervalSinceNow(step.as_secs_f64());
            NSRunLoop::currentRunLoop().runUntilDate(&until);
        }
    }

    /// Pumps the main `NSRunLoop` until `ready` returns `true` for the root
    /// view or `timeout` elapses, returning whether `ready` succeeded.
    pub fn wait_until(&self, timeout: Duration, mut ready: impl FnMut(&NSView) -> bool) -> bool {
        let root = self.view.view();
        let deadline = Instant::now() + timeout;
        while !ready(&root) {
            if Instant::now() >= deadline {
                return false;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let step = remaining.min(Duration::from_millis(20));
            let until = NSDate::dateWithTimeIntervalSinceNow(step.as_secs_f64());
            NSRunLoop::currentRunLoop().runUntilDate(&until);
        }
        true
    }

    /// Captures the surface in process into an [`NSBitmapImageRep`].
    ///
    /// Pass `scale = None` to use the display's native backing scale, or
    /// `Some(scale)` (for example `Some(2.0)`) for an explicit pixel density.
    pub fn capture_bitmap(&self, scale: Option<f32>) -> Result<Retained<NSBitmapImageRep>, String> {
        let pixels = match scale {
            None => None,
            Some(scale) if scale.is_finite() && scale > 0.0 => {
                let bounds = self.view.view().bounds();
                let width = (bounds.size.width * f64::from(scale)).round().max(1.0) as u32;
                let height = (bounds.size.height * f64::from(scale)).round().max(1.0) as u32;
                Some((width, height))
            }
            Some(_) => return Err("capture scale must be finite and positive".into()),
        };
        bitmap(&self.window, pixels)
    }

    /// Captures the surface in process and encodes it as PNG bytes.
    pub fn capture_png(&self, scale: Option<f32>) -> Result<Vec<u8>, String> {
        let rep = self.capture_bitmap(scale)?;
        png(&rep)
    }
}

impl Drop for OffscreenSurface {
    fn drop(&mut self) {
        self.view.stop();
        self.window.close();
    }
}
