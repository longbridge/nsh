//! WebGL 2, for the browsers without WebGPU.
//!
//! A WebGL context draws into one canvas and shares nothing with another,
//! and a page only has a few. So every view draws in turn into one canvas
//! the page never shows, and each frame is copied to its view's canvas, on
//! the GPU, as `nsh.js` does for shaders (`shaderGl`, `drawShader`).

use std::{
    cell::{Cell, RefCell},
    future::Future,
    pin::pin,
    rc::Rc,
    sync::Arc,
    task::{Context, Poll, Waker},
};

use wasm_bindgen::JsCast;

use super::{Backend, Gpu, Runtime, Surface, Update};

/// The canvas the views draw into.
struct Shared {
    canvas: web_sys::HtmlCanvasElement,
    context: web_sys::WebGl2RenderingContext,
    surface: wgpu::Surface<'static>,
    config: RefCell<wgpu::SurfaceConfiguration>,
    /// The longest side it can have, in pixels.
    longest: u32,
}

/// A view's canvas, which takes a copy of its frames.
struct Canvas {
    shared: Rc<Shared>,
    canvas: web_sys::HtmlCanvasElement,
    context: web_sys::CanvasRenderingContext2d,
    /// The renderer generation whose first frame was [`checked`]; none is 0.
    checked: Cell<u64>,
}

impl Backend for Rc<Shared> {
    fn surface(
        &self,
        _: &Gpu,
        canvas: web_sys::HtmlCanvasElement,
    ) -> Result<Box<dyn Surface>, &'static str> {
        let context = canvas
            .get_context("2d")
            .ok()
            .flatten()
            .and_then(|context| context.dyn_into().ok())
            .ok_or("Could not create a 2D context on the canvas")?;
        Ok(Box::new(Canvas {
            shared: Rc::clone(self),
            canvas,
            context,
            checked: Cell::new(0),
        }))
    }

    fn checked(&self, gpu: &Gpu, draw: &mut dyn FnMut()) -> Result<(), wgpu::Error> {
        checked(gpu, draw)
    }

    /// Whether the GPU has work left, once the callbacks of what it
    /// finished ran.
    fn busy(&self, gpu: &Gpu) -> bool {
        gpu.device
            .poll(wgpu::PollType::Poll)
            .is_ok_and(|status| !status.is_queue_empty())
    }

    fn lost(&self) -> bool {
        self.context.is_context_lost()
    }
}

impl Surface for Canvas {
    /// Sizes the canvas; the format of its frames. A view too large for the
    /// shared canvas shows none of them, rather than a part of one.
    fn configure(
        &self,
        _: &Gpu,
        (width, height): (u32, u32),
    ) -> Result<wgpu::TextureFormat, &'static str> {
        if width.max(height) > self.shared.longest {
            self.canvas.set_width(0);
            self.canvas.set_height(0);
            return Err("The GPU view is larger than WebGL 2 can draw");
        }
        self.canvas.set_width(width);
        self.canvas.set_height(height);
        // A frame replaces the one before, transparent pixels too. Sizing
        // the canvas reset its context: set here again, not on each frame.
        // The setter does not throw.
        let _ = self.context.set_global_composite_operation("copy");
        Ok(self.shared.config.borrow().format)
    }

    /// The texture of the next frame: the shared surface's, at this view's
    /// size, one [`Surface::configure`] took.
    fn texture(&self, gpu: &Gpu, (width, height): (u32, u32)) -> wgpu::CurrentSurfaceTexture {
        let Shared {
            surface, config, ..
        } = &*self.shared;
        let mut config = config.borrow_mut();
        if (config.width, config.height) != (width, height) {
            (config.width, config.height) = (width, height);
            surface.configure(&gpu.device, &config);
        }
        surface.get_current_texture()
    }

    /// Runs `draw`, a frame of the renderer `generation`: its first one is
    /// [`checked`], as a renderer may make its pipelines there.
    fn draw(&self, gpu: &Gpu, generation: u64, draw: &mut dyn FnMut()) -> Result<(), wgpu::Error> {
        if self.checked.get() == generation {
            draw();
            return Ok(());
        }
        checked(gpu, draw)?;
        self.checked.set(generation);
        Ok(())
    }

    /// Copies the frame just drawn, before another view draws over it.
    fn presented(&self, _: &Gpu) {
        if self
            .context
            .draw_image_with_html_canvas_element(&self.shared.canvas, 0.0, 0.0)
            .is_err()
        {
            log::warn!("GPU views: a frame could not be copied to its canvas");
        }
    }
}

/// Runs a renderer's `draw`, with what WebGL 2 lacks as an error: wgpu
/// validates here at once, itself (compute passes, storage buffers), and
/// translates the shaders as it makes a pipeline (an internal error).
fn checked(gpu: &Gpu, draw: &mut dyn FnMut()) -> Result<(), wgpu::Error> {
    let internal = gpu.device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    draw();
    let validation = ready(validation.pop());
    let internal = ready(internal.pop());
    validation.or(internal).map_or(Ok(()), Err)
}

/// The output of a future that never waits.
fn ready<T>(future: impl Future<Output = Option<T>>) -> Option<T> {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(output) => output,
        Poll::Pending => None,
    }
}

/// Opens the device, on the canvas the views share.
pub(super) async fn open() -> Result<Gpu, String> {
    const NO_WEBGL: &str = "this browser has no WebGPU nor WebGL 2";
    // Not an `OffscreenCanvas`: Firefox copies this one on the GPU.
    let canvas: web_sys::HtmlCanvasElement = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.create_element("canvas").ok())
        .and_then(|canvas| canvas.dyn_into().ok())
        .ok_or(NO_WEBGL)?;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::GL,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let surface = instance
        .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
        .map_err(|e| format!("{NO_WEBGL} ({e})"))?;
    // The context wgpu made on it.
    let context = canvas
        .get_context("webgl2")
        .ok()
        .flatten()
        .and_then(|context| context.dyn_into().ok())
        .ok_or(NO_WEBGL)?;
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        })
        .await
        .map_err(|e| format!("no WebGL 2 adapter ({e})"))?;
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("nsh GPU views"),
            required_features: adapter.features(),
            required_limits: adapter.limits(),
            ..Default::default()
        })
        .await
        .map_err(|e| format!("no WebGL 2 device ({e})"))?;
    device.on_uncaptured_error(Arc::new(|e: wgpu::Error| {
        log::warn!("GPU views: {e}");
    }));
    let mut config = surface
        .get_default_config(&adapter, 1, 1)
        .ok_or("no WebGL 2 canvas configuration")?;
    // 8-bit and not sRGB, as `GpuFrame::format` promises.
    config.format = wgpu::TextureFormat::Rgba8Unorm;
    // The first view configures it.
    (config.width, config.height) = (0, 0);
    let longest = device.limits().max_texture_dimension_2d;
    Ok(Gpu {
        update: std::hint::black_box(Runtime::draw as fn(&'static Runtime, Update)),
        instance,
        adapter,
        device,
        queue,
        backend: Box::new(Rc::new(Shared {
            canvas,
            context,
            surface,
            config: RefCell::new(config),
            longest,
        })),
    })
}
