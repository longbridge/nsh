//! WebGPU: each view's canvas is a surface of its own.

use std::sync::Arc;

use super::{Backend, Gpu, NO_WEBGPU, Runtime, Surface, Update};

/// What a view's frames are drawn into: its canvas.
struct Canvas(wgpu::Surface<'static>);

struct WebGpu;

impl Backend for WebGpu {
    fn surface(
        &self,
        gpu: &Gpu,
        canvas: web_sys::HtmlCanvasElement,
    ) -> Result<Box<dyn Surface>, &'static str> {
        match gpu
            .instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
        {
            Ok(surface) => Ok(Box::new(Canvas(surface))),
            Err(e) => {
                log::warn!("GPU views: no WebGPU context on the canvas ({e})");
                Err("Could not create a WebGPU context on the canvas")
            }
        }
    }

    /// The browser validates it later, and its errors are logged.
    fn checked(&self, _: &Gpu, draw: &mut dyn FnMut()) -> Result<(), wgpu::Error> {
        draw();
        Ok(())
    }

    /// The browser calls back when the GPU is done.
    fn busy(&self, _: &Gpu) -> bool {
        false
    }

    fn lost(&self) -> bool {
        false
    }
}

impl Surface for Canvas {
    /// Sizes the canvas; the format of its frames.
    fn configure(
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
    fn texture(&self, _: &Gpu, _: (u32, u32)) -> wgpu::CurrentSurfaceTexture {
        self.0.get_current_texture()
    }

    /// The browser validates it later, and its errors are logged.
    fn draw(&self, _: &Gpu, _: u64, draw: &mut dyn FnMut()) -> Result<(), wgpu::Error> {
        draw();
        Ok(())
    }

    /// The browser composites the canvas itself.
    fn presented(&self, _: &Gpu) {}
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
        backend: Box::new(WebGpu),
    })
}
