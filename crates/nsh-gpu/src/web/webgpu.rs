//! WebGPU: each view's canvas is a surface of its own.

use std::sync::Arc;

use super::{Gpu, NO_WEBGPU, Runtime, Update};

/// What a view's frames are drawn into: its canvas.
pub(super) struct Surface(wgpu::Surface<'static>);

impl Surface {
    pub(super) fn new(gpu: &Gpu, canvas: web_sys::HtmlCanvasElement) -> Result<Self, &'static str> {
        match gpu
            .instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
        {
            Ok(surface) => Ok(Surface(surface)),
            Err(e) => {
                log::warn!("GPU views: no WebGPU context on the canvas ({e})");
                Err("Could not create a WebGPU context on the canvas")
            }
        }
    }

    /// Sizes the canvas; the format of its frames.
    pub(super) fn configure(
        &self,
        gpu: &Gpu,
        (width, height): (u32, u32),
    ) -> Result<wgpu::TextureFormat, &'static str> {
        let caps = self.0.get_capabilities(&gpu.adapter);
        let mut config = self
            .0
            .get_default_config(&gpu.adapter, width, height)
            .ok_or("No compatible WebGPU canvas configuration")?;
        // The canvas's preferred format comes first; the frame is 8-bit
        // RGBA or BGRA, as `GpuFrame::format` promises.
        if let Some(format) = caps.formats.iter().copied().find(|f| {
            matches!(
                f,
                wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
            )
        }) {
            config.format = format;
        }
        if caps
            .alpha_modes
            .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
        {
            config.alpha_mode = wgpu::CompositeAlphaMode::PreMultiplied;
        }
        self.0.configure(&gpu.device, &config);
        Ok(config.format)
    }

    /// The texture of the next frame.
    pub(super) fn texture(&self, _: &Gpu, _: (u32, u32)) -> wgpu::CurrentSurfaceTexture {
        self.0.get_current_texture()
    }

    /// Runs `draw`, a frame of the renderer `generation`. The browser
    /// validates it later, and its errors are logged.
    pub(super) fn draw<T>(
        &self,
        _: &Gpu,
        _: u64,
        draw: impl FnOnce() -> T,
    ) -> Result<T, wgpu::Error> {
        Ok(draw())
    }

    /// The browser composites the canvas itself.
    pub(super) fn presented(&self, _: &Gpu) {}
}

/// Runs a renderer's `prepare`. The browser validates it later, and its
/// errors are logged.
pub(super) fn checked<T>(_: &Gpu, draw: impl FnOnce() -> T) -> Result<T, wgpu::Error> {
    Ok(draw())
}

/// The browser calls back when the GPU is done.
pub(super) fn busy(_: &Gpu) -> bool {
    false
}

/// Opens the device: a high-performance adapter with all of its features
/// and limits.
pub(super) async fn open() -> Result<Gpu, String> {
    if !wgpu::util::is_browser_webgpu_supported().await {
        return Err(NO_WEBGPU.into());
    }
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::BROWSER_WEBGPU,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        })
        .await
        .map_err(|e| format!("no GPU adapter ({e})"))?;
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("nsh GPU views"),
            required_features: adapter.features(),
            required_limits: adapter.limits(),
            ..Default::default()
        })
        .await
        .map_err(|e| format!("no GPU device ({e})"))?;
    device.on_uncaptured_error(Arc::new(|e: wgpu::Error| {
        log::warn!("GPU views: {e}");
    }));
    Ok(Gpu {
        // Keep the drawing path behind the gate even with LTO.
        update: std::hint::black_box(Runtime::draw as fn(&'static Runtime, Update)),
        instance,
        adapter,
        device,
        queue,
    })
}
