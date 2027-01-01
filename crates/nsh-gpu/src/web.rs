//! GPU views on the web (`wasm32`): wgpu's WebGPU backend draws each view
//! into a `<canvas>` the page puts first among the view's children
//! (`nsh.js`, `op_gpu`), which the browser composites itself, with no copy.
//!
//! `wasm32-unknown-unknown` has no threads, so there is no render thread:
//! the device is requested asynchronously once (for the first view), views
//! mounted before it is ready wait for it, and the due views render inline on
//! a `requestAnimationFrame` callback. A [`crate::GpuWaker`] schedules one
//! such frame; [`crate::GpuFrame::on_gpu_done`] maps to
//! `GPUQueue.onSubmittedWorkDone`. The frame's format is the canvas's
//! preferred one, its alpha premultiplied.
//!
//! Built with the feature `webgl`, wgpu draws with WebGL 2 instead: the
//! runtime `nsh package` also links, for the browsers where WebGPU gives no
//! adapter. What differs is in `backend` (`web/webgpu.rs`, `web/webgl.rs`).
//!
//! The runtime is installed into the core ([`nsh_core::gpu::web::install`])
//! the first time the app makes a renderer source, so an app without GPU
//! renderers links none of this. Browsers without WebGPU (with `webgl`,
//! without WebGL 2) keep the views' own background and children. Log the device failure once per page and
//! report it once to each renderer, even one mounted later.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
};

use nsh_core::{
    JsonValue, NodeId,
    animation::AnimatedPropValue,
    gpu::{
        GpuSource,
        web::{ErrorSink, EventSink, WebGpuViews},
    },
    time::Instant,
};
use wasm_bindgen::{JsCast, closure::Closure};

use crate::{GpuContext, GpuEvent, GpuFrame, GpuFrameParts, GpuRenderer, GpuWaker, make_renderer};

#[cfg(not(feature = "webgl"))]
#[path = "web/webgpu.rs"]
mod backend;
#[cfg(feature = "webgl")]
#[path = "web/webgl.rs"]
mod backend;

/// A `requestAnimationFrame` callback.
type OnFrame = Closure<dyn FnMut(f64)>;

/// The page's GPU views.
struct Runtime {
    views: RefCell<HashMap<NodeId, View>>,
    gpu: RefCell<Device>,
    sink: RefCell<Option<EventSink>>,
    error_sink: RefCell<Option<ErrorSink>>,
    /// Views a [`GpuWaker`] woke since the last frame, with the generation
    /// of the renderer that woke them.
    woken: RefCell<Vec<(NodeId, u64)>>,
    /// Whether a `requestAnimationFrame` callback is pending.
    frame_requested: Cell<bool>,
    /// The `requestAnimationFrame` callback, made once.
    on_frame: RefCell<Option<OnFrame>>,
    /// Renderer generations: a waker of a replaced renderer does nothing.
    generation: Cell<u64>,
}

enum Device {
    Unrequested,
    Pending,
    Ready(Rc<Gpu>),
    /// No adapter or device: views draw nothing of their own.
    Unavailable,
}

/// Changes that need the drawing backend once its device is ready.
enum Update {
    Attach(NodeId),
    Resize(NodeId),
    Frame,
}

struct Gpu {
    update: fn(&'static Runtime, Update),
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    #[cfg(feature = "webgl")]
    shared: backend::Shared,
}

struct View {
    renderer: Option<Box<dyn GpuRenderer>>,
    /// A permanent setup error was already reported for this renderer.
    failed: bool,
    /// The error reported is its canvas, not configured at this size:
    /// the next size is tried.
    unfit: bool,
    generation: u64,
    prepared: bool,
    surface: Option<backend::Surface>,
    format: wgpu::TextureFormat,
    /// The canvas's size in device pixels, and pixels per point.
    size: (u32, u32),
    scale: f32,
    configured: bool,
    hidden: bool,
    dirty: bool,
    made: Instant,
}

impl View {
    fn animating(&self) -> bool {
        self.renderer.as_ref().is_some_and(|r| r.animating())
    }
}

thread_local! {
    static RUNTIME: &'static Runtime = Box::leak(Box::new(Runtime {
        views: RefCell::default(),
        gpu: RefCell::new(Device::Unrequested),
        sink: RefCell::default(),
        error_sink: RefCell::default(),
        woken: RefCell::default(),
        frame_requested: Cell::new(false),
        on_frame: RefCell::default(),
        generation: Cell::new(0),
    }));
}

/// Installs the runtime into the core (once).
pub(crate) fn install() {
    if nsh_core::gpu::web::runtime().is_none() {
        RUNTIME.with(|rt| nsh_core::gpu::web::install(*rt));
    }
}

/// The canvas of view `id` in this player, even when another uses the same id.
fn canvas(id: NodeId) -> Option<web_sys::HtmlCanvasElement> {
    let map = js_sys::Reflect::get(&wasm_bindgen::memory(), &"__nshGpuCanvases".into()).ok()?;
    let map: js_sys::Map = map.dyn_into().ok()?;
    map.get(&(id as f64).into()).dyn_into().ok()
}

/// The page calls this gate when it gives the first GPU view its canvas.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn nsh_feature_gpu() {
    RUNTIME.with(|rt| rt.request_device());
}

const NO_WEBGPU: &str = "this browser has no WebGPU (navigator.gpu)";
const NO_DEVICE: &str = "No GPU device is available";

/// The page can rule out WebGPU without downloading the drawing backend.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn nsh_gpu_unavailable() {
    RUNTIME.with(|rt| rt.unavailable(NO_WEBGPU));
}

/// Only the renderers waiting for this download failed. A new renderer
/// can try again, so leave the device unrequested.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn nsh_gpu_load_failed() {
    RUNTIME.with(|rt| rt.fail_views("Could not load the WebGPU module"));
}

impl Runtime {
    /// Requests the device once, for the first view.
    fn request_device(&'static self) {
        {
            let mut gpu = self.gpu.borrow_mut();
            if !matches!(*gpu, Device::Unrequested) {
                return;
            }
            *gpu = Device::Pending;
        }
        wasm_bindgen_futures::spawn_local(async move {
            match backend::open().await {
                Ok(gpu) => *self.gpu.borrow_mut() = Device::Ready(Rc::new(gpu)),
                Err(why) => return self.unavailable(&why),
            }
            let ids: Vec<NodeId> = self.views.borrow().keys().copied().collect();
            for id in ids {
                self.attach(id);
            }
            self.request_frame();
        });
    }

    fn ready(&self) -> Option<Rc<Gpu>> {
        match &*self.gpu.borrow() {
            Device::Ready(gpu) => Some(Rc::clone(gpu)),
            _ => None,
        }
    }

    /// Registration, props, size and visibility stay live while the side
    /// module loads. The device's first frame uses that current state.
    fn update(&'static self, change: Update) {
        if let Some(gpu) = self.ready() {
            (gpu.update)(self, change);
        }
    }

    fn draw(&'static self, change: Update) {
        match change {
            Update::Attach(id) => self.attach(id),
            Update::Resize(id) => {
                self.attach(id);
                self.render_now(id);
            }
            Update::Frame => {}
        }
        self.request_frame();
    }

    fn unavailable(&'static self, why: &str) {
        log::warn!("GPU views draw nothing on this page: {why}");
        *self.gpu.borrow_mut() = Device::Unavailable;
        self.fail_views(NO_DEVICE);
    }

    fn fail_views(&'static self, message: &'static str) {
        for (&id, view) in self.views.borrow_mut().iter_mut() {
            if !view.failed {
                self.fail(id, view, message);
            }
        }
    }

    /// Mounting may still hold the engine. Deliver after this turn, and
    /// only to the renderer that failed: a handler can replace other views.
    fn fail(&'static self, id: NodeId, view: &mut View, message: &'static str) {
        view.failed = true;
        let generation = view.generation;
        wasm_bindgen_futures::spawn_local(async move {
            let current = self
                .views
                .borrow()
                .get(&id)
                .is_some_and(|v| v.generation == generation);
            if current && let Some(sink) = &*self.error_sink.borrow() {
                sink(id, message.into());
            }
        });
    }

    /// Prepares view `id`'s renderer and makes its surface, once the device
    /// is ready and the page made its canvas.
    fn attach(&'static self, id: NodeId) {
        let mut views = self.views.borrow_mut();
        let Some(view) = views.get_mut(&id) else {
            return;
        };
        if view.failed && !view.unfit {
            return;
        }
        let Some(renderer) = view.renderer.as_mut() else {
            self.fail(id, view, "Could not create the GPU renderer");
            return;
        };
        let Some(gpu) = self.ready() else { return };
        if !view.prepared {
            let generation = view.generation;
            let waker = GpuWaker::new(move || wake(id, generation));
            let cx = GpuContext::new(&gpu.device, &gpu.queue)
                .with_origin(&gpu.adapter, &gpu.instance)
                .with_waker(waker);
            if let Err(e) = backend::checked(&gpu, || renderer.prepare(&cx)) {
                self.refuse(id, view, &e);
                return;
            }
            view.prepared = true;
            view.dirty = true;
        }
        if view.surface.is_none() && view.size.0 > 0 && view.size.1 > 0 {
            let Some(canvas) = canvas(id) else { return };
            match backend::Surface::new(&gpu, canvas) {
                Ok(surface) => {
                    view.surface = Some(surface);
                    view.configured = false;
                }
                Err(message) => {
                    self.fail(id, view, message);
                    return;
                }
            }
        }
        if let Some(surface) = &view.surface
            && !view.configured
            && view.size.0 > 0
            && view.size.1 > 0
        {
            match surface.configure(&gpu, view.size) {
                Ok(format) => {
                    view.format = format;
                    view.configured = true;
                    view.dirty = true;
                    if std::mem::take(&mut view.unfit) {
                        view.failed = false;
                    }
                }
                Err(message) => {
                    if !std::mem::replace(&mut view.unfit, true) {
                        self.fail(id, view, message);
                    }
                }
            }
        }
    }

    /// `view`'s renderer needs more than WebGL 2 has: it draws no more,
    /// and the app can show something else.
    fn refuse(&'static self, id: NodeId, view: &mut View, error: &wgpu::Error) {
        log::warn!("GPU view {id}: its renderer cannot draw with WebGL 2: {error}");
        view.renderer = None;
        self.fail(id, view, "The GPU renderer cannot draw with WebGL 2");
    }

    fn request_frame(&'static self) {
        if self.frame_requested.get() {
            return;
        }
        let Some(window) = web_sys::window() else {
            return;
        };
        self.frame_requested.set(true);
        let mut on_frame = self.on_frame.borrow_mut();
        let callback = on_frame
            .get_or_insert_with(|| Closure::<dyn FnMut(f64)>::new(move |_now: f64| self.frame()));
        if window
            .request_animation_frame(callback.as_ref().unchecked_ref())
            .is_err()
        {
            self.frame_requested.set(false);
        }
    }

    /// Renders view `id` at once, when it can be: its canvas was just
    /// resized, which clears it, and the next animation frame would come
    /// after the browser painted it blank.
    fn render_now(&'static self, id: NodeId) {
        let Some(gpu) = self.ready() else { return };
        let mut out = Vec::new();
        {
            let mut views = self.views.borrow_mut();
            let Some(view) = views.get_mut(&id) else {
                return;
            };
            if view.hidden || !view.configured || !view.prepared {
                return;
            }
            match render(&gpu, view, &mut out) {
                Ok(true) => view.dirty = false,
                Ok(false) => view.configured = false,
                Err(e) => return self.refuse(id, view, &e),
            }
        }
        if !out.is_empty()
            && let Some(sink) = &*self.sink.borrow()
        {
            for event in out {
                sink(id, event.name, event.data);
            }
        }
    }

    /// A display frame: renders the views that are due.
    fn frame(&'static self) {
        self.frame_requested.set(false);
        let Some(gpu) = self.ready() else { return };
        let woken = std::mem::take(&mut *self.woken.borrow_mut());
        let mut events: Vec<(NodeId, GpuEvent)> = Vec::new();
        let mut again = false;
        {
            let mut views = self.views.borrow_mut();
            for (id, generation) in woken {
                if let Some(view) = views.get_mut(&id)
                    && view.generation == generation
                {
                    view.dirty = true;
                }
            }
            for (&id, view) in views.iter_mut() {
                if view.hidden || !view.configured || !view.prepared {
                    continue;
                }
                if !(view.dirty || view.animating()) {
                    continue;
                }
                let mut out = Vec::new();
                match render(&gpu, view, &mut out) {
                    Ok(true) => view.dirty = false,
                    Ok(false) => {
                        // The context was not ready: try again next frame.
                        view.configured = false;
                        again = true;
                    }
                    Err(e) => {
                        self.refuse(id, view, &e);
                        continue;
                    }
                }
                // Asked again: a renderer may start or stop animating as it
                // renders.
                again |= view.animating();
                events.extend(out.into_iter().map(|e| (id, e)));
            }
        }
        if !events.is_empty()
            && let Some(sink) = &*self.sink.borrow()
        {
            for (id, event) in events {
                sink(id, event.name, event.data);
            }
        }
        if again {
            let ids: Vec<NodeId> = self
                .views
                .borrow()
                .iter()
                .filter(|(_, v)| !v.configured && !v.failed)
                .map(|(id, _)| *id)
                .collect();
            for id in ids {
                self.attach(id);
            }
        }
        if again || backend::busy(&gpu) {
            self.request_frame();
        }
    }
}

/// Renders a frame of `view` into its canvas; `false` when the canvas had no
/// texture to give, an error when the renderer cannot draw at all
/// ([`backend::Surface::draw`]).
fn render(gpu: &Gpu, view: &mut View, events: &mut Vec<GpuEvent>) -> Result<bool, wgpu::Error> {
    let (Some(surface), Some(renderer)) = (view.surface.as_ref(), view.renderer.as_mut()) else {
        return Ok(true);
    };
    let texture = match surface.texture(gpu, view.size) {
        wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
        _ => return Ok(false),
    };
    let target = texture
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let on_gpu_done = surface.draw(gpu, view.generation, || {
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("nsh GPU view"),
            });
        let mut frame = GpuFrame::new(GpuFrameParts::new(
            &gpu.device,
            &gpu.queue,
            &target,
            view.format,
            view.size,
            view.scale,
            view.made.elapsed(),
            &mut encoder,
            events,
        ));
        renderer.render(&mut frame);
        let on_gpu_done = frame.take_on_gpu_done();
        gpu.queue.submit([encoder.finish()]);
        on_gpu_done
    })?;
    gpu.queue.present(texture);
    surface.presented(gpu);
    if !on_gpu_done.is_empty() {
        gpu.queue.on_submitted_work_done(move || {
            for done in on_gpu_done {
                done();
            }
        });
    }
    Ok(true)
}

/// A [`GpuWaker`] of view `id`'s renderer `generation`: a frame for it.
fn wake(id: NodeId, generation: u64) {
    RUNTIME.with(|rt| {
        rt.woken.borrow_mut().push((id, generation));
        rt.request_frame();
    });
}

impl WebGpuViews for Runtime {
    fn clear(&self) {
        // Keep the device and the generation counter: old wakers must
        // never target a new renderer with the same node id.
        self.views.take();
        self.woken.borrow_mut().clear();
    }

    fn set(&self, id: NodeId, source: Option<GpuSource>) {
        // SAFETY of `'static`: the runtime is leaked once per thread.
        let this: &'static Runtime = RUNTIME.with(|rt| *rt);
        let Some(source) = source else {
            this.views.borrow_mut().remove(&id);
            return;
        };
        let generation = this.generation.get() + 1;
        this.generation.set(generation);
        let renderer = make_renderer(&source);
        {
            let mut views = this.views.borrow_mut();
            let view = views.entry(id).or_insert_with(|| View {
                renderer: None,
                failed: false,
                unfit: false,
                generation,
                prepared: false,
                surface: None,
                format: wgpu::TextureFormat::Bgra8Unorm,
                size: (0, 0),
                scale: 1.0,
                configured: false,
                hidden: false,
                dirty: true,
                made: Instant::now(),
            });
            view.renderer = renderer;
            view.failed = false;
            view.unfit = false;
            view.generation = generation;
            view.prepared = false;
            view.made = Instant::now();
            view.dirty = true;
            // A failed device will never reach the drawing backend again.
            if matches!(*this.gpu.borrow(), Device::Unavailable) {
                this.fail(id, view, NO_DEVICE);
                return;
            }
        }
        this.update(Update::Attach(id));
    }

    fn set_props(&self, id: NodeId, props: &[(Arc<str>, Option<JsonValue>)]) {
        let this: &'static Runtime = RUNTIME.with(|rt| *rt);
        if let Some(view) = this.views.borrow_mut().get_mut(&id) {
            if let Some(renderer) = view.renderer.as_mut() {
                for (name, value) in props {
                    renderer.set_prop(name, value.as_ref());
                }
            }
            view.dirty = true;
        } else {
            return;
        }
        this.update(Update::Frame);
    }

    fn set_animated(&self, id: NodeId, name: &str, value: AnimatedPropValue) {
        let this: &'static Runtime = RUNTIME.with(|rt| *rt);
        if let Some(view) = this.views.borrow_mut().get_mut(&id) {
            if let Some(renderer) = view.renderer.as_mut() {
                match value {
                    AnimatedPropValue::Number(n) => renderer.set_animated_number(name, n),
                    // `0xAARRGGBB`, as the core's `rgba` takes `0xRRGGBBAA`.
                    AnimatedPropValue::Color(argb) => renderer
                        .set_animated_color(name, nsh_core::color::rgba(argb.rotate_left(8))),
                    #[allow(unreachable_patterns)]
                    _ => return,
                }
            }
            view.dirty = true;
        } else {
            return;
        }
        this.update(Update::Frame);
    }

    fn set_size(&self, id: NodeId, width: u32, height: u32, scale: f32) {
        let this: &'static Runtime = RUNTIME.with(|rt| *rt);
        if let Some(view) = this.views.borrow_mut().get_mut(&id) {
            if view.size != (width, height) {
                view.configured = false;
            }
            view.size = (width, height);
            view.scale = scale;
            view.dirty = true;
        } else {
            return;
        }
        this.update(Update::Resize(id));
    }

    fn set_hidden(&self, id: NodeId, hidden: bool) {
        let this: &'static Runtime = RUNTIME.with(|rt| *rt);
        if let Some(view) = this.views.borrow_mut().get_mut(&id) {
            view.hidden = hidden;
        }
        if !hidden {
            this.update(Update::Frame);
        }
    }

    fn set_event_sink(&self, sink: EventSink) {
        *self.sink.borrow_mut() = Some(sink);
    }

    fn set_error_sink(&self, sink: ErrorSink) {
        *self.error_sink.borrow_mut() = Some(sink);
    }
}
