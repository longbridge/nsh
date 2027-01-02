//! Link Kit gate for `shader` and `gpu` (`nsh_feature_shader`).
//!
//! When built with both `shader` and `link-gates`, the real wgpu-backed
//! implementations (`shader_real`, `gpu_real`) and the naga compiler
//! (`nsh_core::shader::Shader::compile`) are reachable only through
//! [`enable_shader`]. A Link Kit runner calls `nsh_feature_shader` at startup;
//! `nsh package` aliases that symbol to a no-op for apps that use no shaders,
//! allowing the linker (`-dead_strip` / `--gc-sections` / `/OPT:REF`) to drop
//! wgpu and naga without recompiling Rust.

use std::{
    any::Any,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use nsh_core::{
    EventKind, EventPayload, JsonValue, NodeId,
    animation::{AnimatedPropValue, AnimationValue},
    geometry::{Points, Size},
    gpu::GpuSource,
    shader::{ShaderInput, ShaderLayer},
};

#[cfg(windows)]
use crate::shader_frame::SharedTexture;
use crate::{
    gpu_real,
    shader_frame::{Frame, PixelFormat, SizeChange},
    shader_real,
    vulkan_guard::VulkanGuard,
};

trait RendererOps: Send + Sync {
    fn as_any(&self) -> &(dyn Any + Send + Sync);
    fn on_pipeline_ready(&self, f: Box<dyn Fn() + Send + Sync + 'static>);
    fn compiling(&self) -> bool;
    fn wait_for_pipelines(&self, timeout: Duration) -> bool;
    fn format(&self) -> PixelFormat;
    fn when_done(&self, f: Box<dyn FnOnce() + Send + 'static>) -> bool;
    #[cfg(target_os = "android")]
    fn present_frames(&self);
}

impl RendererOps for shader_real::Renderer {
    fn as_any(&self) -> &(dyn Any + Send + Sync) {
        self
    }

    fn on_pipeline_ready(&self, f: Box<dyn Fn() + Send + Sync + 'static>) {
        self.on_pipeline_ready(f);
    }

    fn compiling(&self) -> bool {
        self.compiling()
    }

    fn wait_for_pipelines(&self, timeout: Duration) -> bool {
        self.wait_for_pipelines(timeout)
    }

    fn format(&self) -> PixelFormat {
        self.format()
    }

    fn when_done(&self, f: Box<dyn FnOnce() + Send + 'static>) -> bool {
        self.when_done(f)
    }

    #[cfg(target_os = "android")]
    fn present_frames(&self) {
        self.present_frames();
    }
}

/// What the views' threads ask of them: Android's backend moves them between
/// its engine and UI threads, the others keep them on one, where they need
/// not be `Send`.
#[cfg(target_os = "android")]
use Send as ViewThread;
#[cfg(not(target_os = "android"))]
trait ViewThread {}
#[cfg(not(target_os = "android"))]
impl<T: ?Sized> ViewThread for T {}

trait ShaderViewOps: ViewThread {
    fn set_layer(&mut self, layer: Option<Arc<ShaderLayer>>);
    fn set_input(
        &mut self,
        renderer: &dyn RendererOps,
        input: ShaderInput,
        picture: Option<(&[u8], u32, u32, u32)>,
    );
    fn set_input_from_frame(&mut self, renderer: &dyn RendererOps, input: ShaderInput) -> bool;
    fn has_input(&self, input: ShaderInput) -> bool;
    fn start_transition(&mut self, duration: Duration, now: Instant);
    fn reverse_transition(&mut self, now: Instant) -> bool;
    fn start_transition_backwards(&mut self, duration: Duration, now: Instant);
    fn has_transition(&self) -> bool;
    fn is_transitioning(&self, now: Instant) -> bool;
    fn transition_end(&self) -> Option<Instant>;
    fn transitioning(&mut self, now: Instant) -> bool;
    fn finish_transition(&mut self) -> bool;
    fn replaces_children(&mut self, now: Instant) -> bool;
    fn overflow(&self) -> Points;
    fn layer(&self) -> Option<&Arc<ShaderLayer>>;
    fn set_slot(&mut self, slot: u16, value: AnimationValue);
    fn set_size(&mut self, size: Size<Points>, scale: f32);
    fn update_size(&mut self, size: Size<Points>, scale: f32) -> SizeChange;
    fn is_collapsed(&self) -> bool;
    fn wants_frame(&self) -> bool;
    fn due(&self) -> bool;
    fn animates(&self) -> bool;
    fn compiling(&self) -> bool;
    fn pending(&self) -> bool;
    fn frame(&self) -> &Frame;
    #[cfg(any(target_vendor = "apple", windows))]
    fn show_on_surfaces(&mut self, on: bool);
    #[cfg(target_os = "android")]
    unsafe fn show_on_window(
        &mut self,
        renderer: &dyn RendererOps,
        window: Option<std::ptr::NonNull<std::ffi::c_void>>,
    ) -> bool;
    #[cfg(target_os = "android")]
    fn on_window(&self) -> bool;
    #[cfg(windows)]
    fn surface(&self) -> Option<SharedTexture>;
    #[cfg(target_vendor = "apple")]
    fn surface(&self) -> Option<&objc2_io_surface::IOSurfaceRef>;
    fn collect_frame(&mut self, renderer: &dyn RendererOps) -> bool;
    fn render(&mut self, renderer: &dyn RendererOps, now: Instant) -> bool;
    fn render_with_refusal(
        &mut self,
        renderer: &dyn RendererOps,
        now: Instant,
        refused: &mut dyn FnMut(u64),
    ) -> bool;
    fn take_first_frame(&mut self) -> Option<u64>;
}

fn real_renderer(renderer: &dyn RendererOps) -> &shader_real::Renderer {
    renderer
        .as_any()
        .downcast_ref::<shader_real::Renderer>()
        .expect("gated shader Renderer matches gated ShaderView")
}

impl ShaderViewOps for shader_real::ShaderView {
    fn set_layer(&mut self, layer: Option<Arc<ShaderLayer>>) {
        self.set_layer(layer);
    }

    fn set_input(
        &mut self,
        renderer: &dyn RendererOps,
        input: ShaderInput,
        picture: Option<(&[u8], u32, u32, u32)>,
    ) {
        self.set_input(real_renderer(renderer), input, picture);
    }

    fn set_input_from_frame(&mut self, renderer: &dyn RendererOps, input: ShaderInput) -> bool {
        self.set_input_from_frame(real_renderer(renderer), input)
    }

    fn has_input(&self, input: ShaderInput) -> bool {
        self.has_input(input)
    }

    fn start_transition(&mut self, duration: Duration, now: Instant) {
        self.start_transition(duration, now);
    }

    fn reverse_transition(&mut self, now: Instant) -> bool {
        self.reverse_transition(now)
    }

    fn start_transition_backwards(&mut self, duration: Duration, now: Instant) {
        self.start_transition_backwards(duration, now);
    }

    fn has_transition(&self) -> bool {
        self.has_transition()
    }

    fn is_transitioning(&self, now: Instant) -> bool {
        self.is_transitioning(now)
    }

    fn transition_end(&self) -> Option<Instant> {
        self.transition_end()
    }

    fn transitioning(&mut self, now: Instant) -> bool {
        self.transitioning(now)
    }

    fn finish_transition(&mut self) -> bool {
        self.finish_transition()
    }

    fn replaces_children(&mut self, now: Instant) -> bool {
        self.replaces_children(now)
    }

    fn overflow(&self) -> Points {
        self.overflow()
    }

    fn layer(&self) -> Option<&Arc<ShaderLayer>> {
        self.layer()
    }

    fn set_slot(&mut self, slot: u16, value: AnimationValue) {
        self.set_slot(slot, value);
    }

    fn set_size(&mut self, size: Size<Points>, scale: f32) {
        self.set_size(size, scale);
    }

    fn update_size(&mut self, size: Size<Points>, scale: f32) -> SizeChange {
        self.update_size(size, scale)
    }

    fn is_collapsed(&self) -> bool {
        self.is_collapsed()
    }

    fn wants_frame(&self) -> bool {
        self.wants_frame()
    }

    fn due(&self) -> bool {
        self.due()
    }

    fn animates(&self) -> bool {
        self.animates()
    }

    fn compiling(&self) -> bool {
        self.compiling()
    }

    fn pending(&self) -> bool {
        self.pending()
    }

    fn frame(&self) -> &Frame {
        self.frame()
    }

    #[cfg(any(target_vendor = "apple", windows))]
    fn show_on_surfaces(&mut self, on: bool) {
        self.show_on_surfaces(on);
    }

    #[cfg(target_os = "android")]
    unsafe fn show_on_window(
        &mut self,
        renderer: &dyn RendererOps,
        window: Option<std::ptr::NonNull<std::ffi::c_void>>,
    ) -> bool {
        // SAFETY: forwarded from `ShaderView::show_on_window`.
        unsafe { self.show_on_window(real_renderer(renderer), window) }
    }

    #[cfg(target_os = "android")]
    fn on_window(&self) -> bool {
        self.on_window()
    }

    #[cfg(windows)]
    fn surface(&self) -> Option<SharedTexture> {
        self.surface()
    }

    #[cfg(target_vendor = "apple")]
    fn surface(&self) -> Option<&objc2_io_surface::IOSurfaceRef> {
        self.surface()
    }

    fn collect_frame(&mut self, renderer: &dyn RendererOps) -> bool {
        self.collect_frame(real_renderer(renderer))
    }

    fn render(&mut self, renderer: &dyn RendererOps, now: Instant) -> bool {
        self.render(real_renderer(renderer), now)
    }

    fn render_with_refusal(
        &mut self,
        renderer: &dyn RendererOps,
        now: Instant,
        refused: &mut dyn FnMut(u64),
    ) -> bool {
        self.render_with_refusal(real_renderer(renderer), now, refused)
    }

    fn take_first_frame(&mut self) -> Option<u64> {
        self.take_first_frame()
    }
}

trait GpuViewsOps: ViewThread {
    fn on_ready(&self, f: Box<dyn Fn() + Send + Sync + 'static>);
    fn set(&mut self, id: NodeId, source: Option<GpuSource>);
    fn set_props(&mut self, id: NodeId, props: &[(Arc<str>, Option<JsonValue>)]);
    fn set_animated(&mut self, id: NodeId, name: &str, value: AnimatedPropValue);
    fn has(&self, id: NodeId) -> bool;
    fn set_hidden(&mut self, id: NodeId, hidden: bool);
    fn set_size(&mut self, id: NodeId, size: Size<Points>, scale: f32);
    #[cfg(any(target_vendor = "apple", windows))]
    fn show_on_surfaces(&mut self, id: NodeId, on: bool);
    #[cfg(target_vendor = "apple")]
    fn present_on_render_thread(&mut self, id: NodeId, presenter: Option<gpu::Presenter>);
    #[cfg(target_os = "android")]
    unsafe fn show_on_window(
        &mut self,
        id: NodeId,
        window: Option<(
            std::ptr::NonNull<std::ffi::c_void>,
            Box<dyn std::any::Any + Send>,
        )>,
    );
    fn remove(&mut self, id: NodeId);
    fn wants_frame(&self) -> bool;
    #[cfg(target_os = "macos")]
    fn has_unscheduled_change(&self) -> bool;
    #[cfg(target_os = "macos")]
    fn needs_clock(&self) -> bool;
    fn due_out_of_sight(&self) -> bool;
    fn tick(&mut self, f: &mut dyn FnMut(NodeId));
    fn take_events(&mut self) -> Vec<(NodeId, Arc<str>, JsonValue)>;
    fn take_view_events(&mut self) -> Vec<(NodeId, EventKind, EventPayload)>;
    fn with_frame(&self, id: NodeId, f: &mut dyn FnMut(&Frame));
    #[cfg(windows)]
    fn surface(&self, id: NodeId) -> Option<SharedTexture>;
    #[cfg(target_vendor = "apple")]
    fn with_surface(&self, id: NodeId, f: &mut dyn FnMut(&objc2_io_surface::IOSurfaceRef));
}

impl GpuViewsOps for gpu_real::GpuViews {
    fn on_ready(&self, f: Box<dyn Fn() + Send + Sync + 'static>) {
        self.on_ready(f);
    }

    fn set(&mut self, id: NodeId, source: Option<GpuSource>) {
        self.set(id, source);
    }

    fn set_props(&mut self, id: NodeId, props: &[(Arc<str>, Option<JsonValue>)]) {
        self.set_props(id, props);
    }

    fn set_animated(&mut self, id: NodeId, name: &str, value: AnimatedPropValue) {
        self.set_animated(id, name, value);
    }

    fn has(&self, id: NodeId) -> bool {
        self.has(id)
    }

    fn set_hidden(&mut self, id: NodeId, hidden: bool) {
        self.set_hidden(id, hidden);
    }

    fn set_size(&mut self, id: NodeId, size: Size<Points>, scale: f32) {
        self.set_size(id, size, scale);
    }

    #[cfg(any(target_vendor = "apple", windows))]
    fn show_on_surfaces(&mut self, id: NodeId, on: bool) {
        self.show_on_surfaces(id, on);
    }

    #[cfg(target_vendor = "apple")]
    fn present_on_render_thread(&mut self, id: NodeId, presenter: Option<gpu::Presenter>) {
        self.present_on_render_thread(id, presenter);
    }

    #[cfg(target_os = "android")]
    unsafe fn show_on_window(
        &mut self,
        id: NodeId,
        window: Option<(
            std::ptr::NonNull<std::ffi::c_void>,
            Box<dyn std::any::Any + Send>,
        )>,
    ) {
        // SAFETY: forwarded from `GpuViews::show_on_window`.
        unsafe { self.show_on_window(id, window) };
    }

    fn remove(&mut self, id: NodeId) {
        self.remove(id);
    }

    fn wants_frame(&self) -> bool {
        self.wants_frame()
    }

    #[cfg(target_os = "macos")]
    fn has_unscheduled_change(&self) -> bool {
        self.has_unscheduled_change()
    }

    #[cfg(target_os = "macos")]
    fn needs_clock(&self) -> bool {
        self.needs_clock()
    }

    fn due_out_of_sight(&self) -> bool {
        self.due_out_of_sight()
    }

    fn tick(&mut self, f: &mut dyn FnMut(NodeId)) {
        self.tick(f);
    }

    fn take_events(&mut self) -> Vec<(NodeId, Arc<str>, JsonValue)> {
        self.take_events()
    }

    fn take_view_events(&mut self) -> Vec<(NodeId, EventKind, EventPayload)> {
        self.take_view_events()
    }

    fn with_frame(&self, id: NodeId, f: &mut dyn FnMut(&Frame)) {
        let _ = self.with_frame(id, f);
    }

    #[cfg(windows)]
    fn surface(&self, id: NodeId) -> Option<SharedTexture> {
        self.surface(id)
    }

    #[cfg(target_vendor = "apple")]
    fn with_surface(&self, id: NodeId, f: &mut dyn FnMut(&objc2_io_surface::IOSurfaceRef)) {
        let _ = self.with_surface(id, f);
    }
}

type BoxedRenderer = Box<dyn RendererOps>;
type OpenRendererDone = Box<dyn FnOnce(Option<BoxedRenderer>) + Send + 'static>;

struct Gate {
    new_renderer: fn(PixelFormat, Option<Arc<VulkanGuard>>) -> Option<BoxedRenderer>,
    open_renderer: fn(PixelFormat, OpenRendererDone),
    no_gpu: fn() -> bool,
    new_shader_view: fn() -> Box<dyn ShaderViewOps>,
    new_gpu_views: fn(PixelFormat, Option<Arc<VulkanGuard>>) -> Box<dyn GpuViewsOps>,
}

static GATE: OnceLock<&'static Gate> = OnceLock::new();

static REAL_GATE: Gate = Gate {
    new_renderer: |format, guard| {
        shader_real::Renderer::new_with_vulkan_guard(format, guard)
            .map(|r| Box::new(r) as Box<dyn RendererOps>)
    },
    open_renderer: |format, done| {
        shader_real::Renderer::open(format, move |r| {
            done(r.map(|r| Box::new(r) as Box<dyn RendererOps>));
        });
    },
    no_gpu: shader_real::no_gpu,
    new_shader_view: || Box::new(shader_real::ShaderView::default()),
    new_gpu_views: |format, guard| {
        Box::new(gpu_real::GpuViews::new_with_vulkan_guard(format, guard))
    },
};

/// Installs the wgpu shader/GPU renderer and naga WGSL compiler behind the
/// `nsh_feature_shader` Link Kit gate.
pub fn enable_shader() {
    // `black_box` prevents LTO from devirtualizing the gate and pulling wgpu
    // or naga into binaries whose `nsh_feature_shader` points at a no-op.
    nsh_core::shader::install_compile(std::hint::black_box(
        nsh_core::shader::Shader::compile as nsh_core::shader::Compile,
    ));
    let _ = GATE.set(std::hint::black_box(&REAL_GATE));
}

/// Link-gated wrapper over `shader` / `shader_off`.
pub mod shader {
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    use nsh_core::{
        animation::AnimationValue,
        geometry::{Points, Size},
        shader::{ShaderInput, ShaderLayer},
    };

    use super::{GATE, RendererOps, ShaderViewOps};
    #[cfg(windows)]
    pub use crate::shader_frame::SharedTexture;
    pub use crate::shader_frame::{Frame, MAX_SIDE, PixelFormat, SizeChange};
    use crate::shader_off;
    pub(crate) use crate::shader_real::{
        NON_SAMPLER_BINDINGS, backend_order, instance, loses_bindings, power_preference, takes,
    };
    #[doc(hidden)]
    pub use crate::vulkan_guard::{ExitReason, PendingLookup, PreviousExit, VulkanGuard};

    /// This build compiles shader support; use [`linked`] to query whether the
    /// Link Kit kept `nsh_feature_shader`.
    pub const LINKED: bool = true;

    /// Whether the `nsh_feature_shader` Link Kit gate enabled shaders.
    #[doc(hidden)]
    pub fn linked() -> bool {
        GATE.get().is_some()
    }

    pub(crate) fn no_gpu() -> bool {
        GATE.get().is_some_and(|gate| (gate.no_gpu)())
    }

    /// The GPU device shader views render with.
    pub struct Renderer(Box<dyn RendererOps>);

    impl Renderer {
        /// Opens a GPU device, blocking; `None` when shaders were left out or
        /// no GPU is available.
        pub fn new(format: PixelFormat) -> Option<Renderer> {
            Self::new_with_vulkan_guard(format, None)
        }

        /// As [`Self::new`], consulting and updating Android's Vulkan crash guard.
        #[doc(hidden)]
        pub fn new_with_vulkan_guard(
            format: PixelFormat,
            vulkan_guard: Option<Arc<VulkanGuard>>,
        ) -> Option<Renderer> {
            match GATE.get() {
                Some(gate) => (gate.new_renderer)(format, vulkan_guard).map(Renderer),
                None => {
                    let _ = shader_off::Renderer::new(format);
                    None
                }
            }
        }

        /// Opens a GPU device off the main thread and calls `done`.
        pub fn open(format: PixelFormat, done: impl FnOnce(Option<Renderer>) + Send + 'static) {
            match GATE.get() {
                Some(gate) => {
                    (gate.open_renderer)(format, Box::new(move |r| done(r.map(Renderer))))
                }
                None => done(None),
            }
        }

        /// Registers `f` to run whenever a shader pipeline finishes compiling.
        pub fn on_pipeline_ready(&self, f: impl Fn() + Send + Sync + 'static) {
            self.0.on_pipeline_ready(Box::new(f));
        }

        /// Whether any shader pipeline is currently compiling.
        pub fn compiling(&self) -> bool {
            self.0.compiling()
        }

        /// Waits up to `timeout` for in-flight shader pipelines to finish.
        pub fn wait_for_pipelines(&self, timeout: Duration) -> bool {
            self.0.wait_for_pipelines(timeout)
        }

        /// The pixel format of rendered frames.
        pub fn format(&self) -> PixelFormat {
            self.0.format()
        }

        /// Registers `f` to run once submitted GPU work finishes.
        pub fn when_done(&self, f: impl FnOnce() + Send + 'static) -> bool {
            self.0.when_done(Box::new(f))
        }

        /// Presents queued frames on Android.
        #[cfg(target_os = "android")]
        pub fn present_frames(&self) {
            self.0.present_frames();
        }
    }

    enum ShaderViewInner {
        Off(shader_off::ShaderView),
        On(Box<dyn ShaderViewOps>),
    }

    /// A shader view's state on the main thread.
    pub struct ShaderView(ShaderViewInner);

    impl Default for ShaderView {
        fn default() -> Self {
            match GATE.get() {
                Some(gate) => Self(ShaderViewInner::On((gate.new_shader_view)())),
                None => Self(ShaderViewInner::Off(shader_off::ShaderView::default())),
            }
        }
    }

    impl ShaderView {
        /// Sets the shader layer mounted on this view.
        pub fn set_layer(&mut self, layer: Option<Arc<ShaderLayer>>) {
            match &mut self.0 {
                ShaderViewInner::Off(v) => v.set_layer(layer),
                ShaderViewInner::On(v) => v.set_layer(layer),
            }
        }

        /// Uploads a picture input for `input`.
        pub fn set_input(
            &mut self,
            renderer: &Renderer,
            input: ShaderInput,
            picture: Option<(&[u8], u32, u32, u32)>,
        ) {
            if let ShaderViewInner::On(v) = &mut self.0 {
                v.set_input(&*renderer.0, input, picture);
            }
        }

        /// Copies this view's last frame into `input`.
        pub fn set_input_from_frame(&mut self, renderer: &Renderer, input: ShaderInput) -> bool {
            match &mut self.0 {
                ShaderViewInner::Off(_) => false,
                ShaderViewInner::On(v) => v.set_input_from_frame(&*renderer.0, input),
            }
        }

        /// Whether `input` holds a picture.
        pub fn has_input(&self, input: ShaderInput) -> bool {
            match &self.0 {
                ShaderViewInner::Off(v) => v.has_input(input),
                ShaderViewInner::On(v) => v.has_input(input),
            }
        }

        /// Starts a forward transition of `duration`.
        pub fn start_transition(&mut self, duration: Duration, now: Instant) {
            match &mut self.0 {
                ShaderViewInner::Off(v) => v.start_transition(duration, now),
                ShaderViewInner::On(v) => v.start_transition(duration, now),
            }
        }

        /// Reverses a running transition.
        pub fn reverse_transition(&mut self, now: Instant) -> bool {
            match &mut self.0 {
                ShaderViewInner::Off(v) => v.reverse_transition(now),
                ShaderViewInner::On(v) => v.reverse_transition(now),
            }
        }

        /// Starts a backward transition of `duration`.
        pub fn start_transition_backwards(&mut self, duration: Duration, now: Instant) {
            match &mut self.0 {
                ShaderViewInner::Off(v) => v.start_transition_backwards(duration, now),
                ShaderViewInner::On(v) => v.start_transition_backwards(duration, now),
            }
        }

        /// Whether this view currently holds a transition clock.
        #[doc(hidden)]
        pub fn has_transition(&self) -> bool {
            match &self.0 {
                ShaderViewInner::Off(v) => v.has_transition(),
                ShaderViewInner::On(v) => v.has_transition(),
            }
        }

        /// Whether a transition is still in progress at `now`.
        #[doc(hidden)]
        pub fn is_transitioning(&self, now: Instant) -> bool {
            match &self.0 {
                ShaderViewInner::Off(v) => v.is_transitioning(now),
                ShaderViewInner::On(v) => v.is_transitioning(now),
            }
        }

        /// The instant when the current transition finishes.
        #[doc(hidden)]
        pub fn transition_end(&self) -> Option<Instant> {
            match &self.0 {
                ShaderViewInner::Off(v) => v.transition_end(),
                ShaderViewInner::On(v) => v.transition_end(),
            }
        }

        /// Advances the transition clock and reports whether it is still running.
        pub fn transitioning(&mut self, now: Instant) -> bool {
            match &mut self.0 {
                ShaderViewInner::Off(v) => v.transitioning(now),
                ShaderViewInner::On(v) => v.transitioning(now),
            }
        }

        /// Completes a running transition.
        #[doc(hidden)]
        pub fn finish_transition(&mut self) -> bool {
            match &mut self.0 {
                ShaderViewInner::Off(v) => v.finish_transition(),
                ShaderViewInner::On(v) => v.finish_transition(),
            }
        }

        /// Whether this shader hides its view's children at `now`.
        pub fn replaces_children(&mut self, now: Instant) -> bool {
            match &mut self.0 {
                ShaderViewInner::Off(v) => v.replaces_children(now),
                ShaderViewInner::On(v) => v.replaces_children(now),
            }
        }

        /// How far beyond the box this shader draws.
        pub fn overflow(&self) -> Points {
            match &self.0 {
                ShaderViewInner::Off(v) => v.overflow(),
                ShaderViewInner::On(v) => v.overflow(),
            }
        }

        /// The mounted shader layer, if any.
        pub fn layer(&self) -> Option<&Arc<ShaderLayer>> {
            match &self.0 {
                ShaderViewInner::Off(v) => v.layer(),
                ShaderViewInner::On(v) => v.layer(),
            }
        }

        /// Writes an animated uniform slot.
        pub fn set_slot(&mut self, slot: u16, value: AnimationValue) {
            match &mut self.0 {
                ShaderViewInner::Off(v) => v.set_slot(slot, value),
                ShaderViewInner::On(v) => v.set_slot(slot, value),
            }
        }

        /// Updates the view's box size and display scale.
        pub fn set_size(&mut self, size: Size<Points>, scale: f32) {
            match &mut self.0 {
                ShaderViewInner::Off(v) => v.set_size(size, scale),
                ShaderViewInner::On(v) => v.set_size(size, scale),
            }
        }

        /// Updates the view's box size and scale, returning how it changed.
        #[doc(hidden)]
        pub fn update_size(&mut self, size: Size<Points>, scale: f32) -> SizeChange {
            match &mut self.0 {
                ShaderViewInner::Off(v) => v.update_size(size, scale),
                ShaderViewInner::On(v) => v.update_size(size, scale),
            }
        }

        /// Whether the view is collapsed to zero pixels.
        #[doc(hidden)]
        pub fn is_collapsed(&self) -> bool {
            match &self.0 {
                ShaderViewInner::Off(v) => v.is_collapsed(),
                ShaderViewInner::On(v) => v.is_collapsed(),
            }
        }

        /// Whether this view wants a display frame.
        pub fn wants_frame(&self) -> bool {
            match &self.0 {
                ShaderViewInner::Off(v) => v.wants_frame(),
                ShaderViewInner::On(v) => v.wants_frame(),
            }
        }

        /// Whether this view has a frame due to render.
        pub fn due(&self) -> bool {
            match &self.0 {
                ShaderViewInner::Off(v) => v.due(),
                ShaderViewInner::On(v) => v.due(),
            }
        }

        /// Whether this shader animates over time.
        pub fn animates(&self) -> bool {
            match &self.0 {
                ShaderViewInner::Off(v) => v.animates(),
                ShaderViewInner::On(v) => v.animates(),
            }
        }

        /// Whether this view is waiting on pipeline compilation.
        pub fn compiling(&self) -> bool {
            match &self.0 {
                ShaderViewInner::Off(v) => v.compiling(),
                ShaderViewInner::On(v) => v.compiling(),
            }
        }

        /// Whether this view has a frame in flight on the GPU.
        pub fn pending(&self) -> bool {
            match &self.0 {
                ShaderViewInner::Off(v) => v.pending(),
                ShaderViewInner::On(v) => v.pending(),
            }
        }

        /// The last read-back frame.
        pub fn frame(&self) -> &Frame {
            match &self.0 {
                ShaderViewInner::Off(v) => v.frame(),
                ShaderViewInner::On(v) => v.frame(),
            }
        }

        /// Renders frames onto platform surfaces rather than reading back.
        #[cfg(any(target_vendor = "apple", windows))]
        pub fn show_on_surfaces(&mut self, on: bool) {
            match &mut self.0 {
                ShaderViewInner::Off(v) => v.show_on_surfaces(on),
                ShaderViewInner::On(v) => v.show_on_surfaces(on),
            }
        }

        /// Renders frames directly into an Android `ANativeWindow`.
        ///
        /// # Safety
        ///
        /// `window` must stay valid until it is replaced or the view dropped.
        #[cfg(target_os = "android")]
        pub unsafe fn show_on_window(
            &mut self,
            renderer: &Renderer,
            window: Option<std::ptr::NonNull<std::ffi::c_void>>,
        ) -> bool {
            match &mut self.0 {
                ShaderViewInner::Off(_) => false,
                // SAFETY: as the caller promises.
                ShaderViewInner::On(v) => unsafe { v.show_on_window(&*renderer.0, window) },
            }
        }

        /// Whether this view presents to an Android window.
        #[cfg(target_os = "android")]
        pub fn on_window(&self) -> bool {
            match &self.0 {
                ShaderViewInner::Off(v) => v.on_window(),
                ShaderViewInner::On(v) => v.on_window(),
            }
        }

        /// The Windows shared texture of the last collected frame.
        #[cfg(windows)]
        pub fn surface(&self) -> Option<SharedTexture> {
            match &self.0 {
                ShaderViewInner::Off(v) => v.surface(),
                ShaderViewInner::On(v) => v.surface(),
            }
        }

        /// The Apple IOSurface of the last collected frame.
        #[cfg(target_vendor = "apple")]
        pub fn surface(&self) -> Option<&objc2_io_surface::IOSurfaceRef> {
            match &self.0 {
                ShaderViewInner::Off(v) => v.surface(),
                ShaderViewInner::On(v) => v.surface(),
            }
        }

        /// Collects a completed frame without rendering a new one.
        pub fn collect_frame(&mut self, renderer: &Renderer) -> bool {
            match &mut self.0 {
                ShaderViewInner::Off(_) => false,
                ShaderViewInner::On(v) => v.collect_frame(&*renderer.0),
            }
        }

        /// Renders or collects a frame.
        pub fn render(&mut self, renderer: &Renderer, now: Instant) -> bool {
            match &mut self.0 {
                ShaderViewInner::Off(_) => false,
                ShaderViewInner::On(v) => v.render(&*renderer.0, now),
            }
        }

        /// Renders or collects a frame, reporting pipeline refusals.
        pub fn render_with_refusal(
            &mut self,
            renderer: &Renderer,
            now: Instant,
            refused: &mut dyn FnMut(u64),
        ) -> bool {
            match &mut self.0 {
                ShaderViewInner::Off(_) => false,
                ShaderViewInner::On(v) => v.render_with_refusal(&*renderer.0, now, refused),
            }
        }

        /// Takes the first-frame source revision, if newly drawn.
        pub fn take_first_frame(&mut self) -> Option<u64> {
            match &mut self.0 {
                ShaderViewInner::Off(v) => v.take_first_frame(),
                ShaderViewInner::On(v) => v.take_first_frame(),
            }
        }
    }
}

/// Link-gated wrapper over `gpu` / `gpu_off`.
pub mod gpu {
    use std::sync::Arc;

    use nsh_core::{
        EventKind, EventPayload, JsonValue, NodeId,
        animation::AnimatedPropValue,
        geometry::{Points, Size},
        gpu::GpuSource,
    };

    use super::{GATE, GpuViewsOps};
    #[cfg(windows)]
    use crate::shader_frame::SharedTexture;
    use crate::{
        gpu_off,
        shader_frame::{Frame, PixelFormat},
        vulkan_guard::VulkanGuard,
    };

    /// Apple: shows a view's frames from the render thread.
    #[cfg(target_vendor = "apple")]
    pub type Presenter = Box<dyn Fn(Option<&objc2_io_surface::IOSurfaceRef>) + Send>;

    enum GpuViewsInner {
        Off(gpu_off::GpuViews),
        On(Box<dyn GpuViewsOps>),
    }

    /// The GPU views of a surface.
    pub struct GpuViews(GpuViewsInner);

    impl GpuViews {
        /// Creates a surface's GPU view manager with read-back frames in `format`.
        pub fn new(format: PixelFormat) -> Self {
            Self::new_with_vulkan_guard(format, None)
        }

        /// As [`Self::new`], consulting and updating Android's Vulkan crash guard.
        #[doc(hidden)]
        pub fn new_with_vulkan_guard(
            format: PixelFormat,
            vulkan_guard: Option<Arc<VulkanGuard>>,
        ) -> Self {
            match GATE.get() {
                Some(gate) => Self(GpuViewsInner::On((gate.new_gpu_views)(
                    format,
                    vulkan_guard,
                ))),
                None => Self(GpuViewsInner::Off(gpu_off::GpuViews::new(format))),
            }
        }

        /// Registers `f` to wake the host when frames or events are ready.
        pub fn on_ready(&self, f: impl Fn() + Send + Sync + 'static) {
            match &self.0 {
                GpuViewsInner::Off(v) => v.on_ready(f),
                GpuViewsInner::On(v) => v.on_ready(Box::new(f)),
            }
        }

        /// Mounts or removes a GPU renderer for view `id`.
        pub fn set(&mut self, id: NodeId, source: Option<GpuSource>) {
            match &mut self.0 {
                GpuViewsInner::Off(v) => v.set(id, source),
                GpuViewsInner::On(v) => v.set(id, source),
            }
        }

        /// Sets JSON props on view `id`.
        pub fn set_props(&mut self, id: NodeId, props: &[(Arc<str>, Option<JsonValue>)]) {
            match &mut self.0 {
                GpuViewsInner::Off(v) => v.set_props(id, props),
                GpuViewsInner::On(v) => v.set_props(id, props),
            }
        }

        /// Updates an animated prop on view `id`.
        pub fn set_animated(&mut self, id: NodeId, name: &str, value: AnimatedPropValue) {
            match &mut self.0 {
                GpuViewsInner::Off(v) => v.set_animated(id, name, value),
                GpuViewsInner::On(v) => v.set_animated(id, name, value),
            }
        }

        /// Whether view `id` has a mounted GPU renderer.
        pub fn has(&self, id: NodeId) -> bool {
            match &self.0 {
                GpuViewsInner::Off(v) => v.has(id),
                GpuViewsInner::On(v) => v.has(id),
            }
        }

        /// Marks view `id` hidden or visible.
        pub fn set_hidden(&mut self, id: NodeId, hidden: bool) {
            match &mut self.0 {
                GpuViewsInner::Off(v) => v.set_hidden(id, hidden),
                GpuViewsInner::On(v) => v.set_hidden(id, hidden),
            }
        }

        /// Updates view `id`'s box size and display scale.
        pub fn set_size(&mut self, id: NodeId, size: Size<Points>, scale: f32) {
            match &mut self.0 {
                GpuViewsInner::Off(v) => v.set_size(id, size, scale),
                GpuViewsInner::On(v) => v.set_size(id, size, scale),
            }
        }

        /// Renders view `id`'s frames into platform surfaces.
        #[cfg(any(target_vendor = "apple", windows))]
        pub fn show_on_surfaces(&mut self, id: NodeId, on: bool) {
            match &mut self.0 {
                GpuViewsInner::Off(v) => v.show_on_surfaces(id, on),
                GpuViewsInner::On(v) => v.show_on_surfaces(id, on),
            }
        }

        /// Apple: presents view `id`'s surface frames directly from the render thread.
        #[cfg(target_vendor = "apple")]
        pub fn present_on_render_thread(&mut self, id: NodeId, presenter: Option<Presenter>) {
            match &mut self.0 {
                GpuViewsInner::Off(v) => v.present_on_render_thread(id, presenter),
                GpuViewsInner::On(v) => v.present_on_render_thread(id, presenter),
            }
        }

        /// Android: presents view `id`'s frames to an `ANativeWindow`.
        ///
        /// # Safety
        ///
        /// The window must stay valid while the value given with it lives.
        #[cfg(target_os = "android")]
        pub unsafe fn show_on_window(
            &mut self,
            id: NodeId,
            window: Option<(
                std::ptr::NonNull<std::ffi::c_void>,
                Box<dyn std::any::Any + Send>,
            )>,
        ) {
            match &mut self.0 {
                // SAFETY: as the caller promises.
                GpuViewsInner::Off(v) => unsafe { v.show_on_window(id, window) },
                // SAFETY: as the caller promises.
                GpuViewsInner::On(v) => unsafe { v.show_on_window(id, window) },
            }
        }

        /// Removes view `id`.
        pub fn remove(&mut self, id: NodeId) {
            match &mut self.0 {
                GpuViewsInner::Off(v) => v.remove(id),
                GpuViewsInner::On(v) => v.remove(id),
            }
        }

        /// Whether any GPU view wants a display frame.
        pub fn wants_frame(&self) -> bool {
            match &self.0 {
                GpuViewsInner::Off(v) => v.wants_frame(),
                GpuViewsInner::On(v) => v.wants_frame(),
            }
        }

        /// Whether a change still needs a call to [`Self::tick`].
        #[cfg(target_os = "macos")]
        #[doc(hidden)]
        pub fn has_unscheduled_change(&self) -> bool {
            match &self.0 {
                GpuViewsInner::Off(v) => v.has_unscheduled_change(),
                GpuViewsInner::On(v) => v.has_unscheduled_change(),
            }
        }

        /// Whether a view needs the frame clock.
        #[cfg(target_os = "macos")]
        #[doc(hidden)]
        pub fn needs_clock(&self) -> bool {
            match &self.0 {
                GpuViewsInner::Off(v) => v.needs_clock(),
                GpuViewsInner::On(v) => v.needs_clock(),
            }
        }

        /// Whether an off-screen GPU view has a frame due.
        pub fn due_out_of_sight(&self) -> bool {
            match &self.0 {
                GpuViewsInner::Off(v) => v.due_out_of_sight(),
                GpuViewsInner::On(v) => v.due_out_of_sight(),
            }
        }

        /// Drives due frames and calls `f` for each view with a new frame.
        pub fn tick(&mut self, mut f: impl FnMut(NodeId)) {
            match &mut self.0 {
                GpuViewsInner::Off(v) => v.tick(f),
                GpuViewsInner::On(v) => v.tick(&mut f),
            }
        }

        /// Takes renderer events emitted since the last call.
        pub fn take_events(&mut self) -> Vec<(NodeId, Arc<str>, JsonValue)> {
            match &mut self.0 {
                GpuViewsInner::Off(v) => v.take_events(),
                GpuViewsInner::On(v) => v.take_events(),
            }
        }

        /// Takes view-level lifecycle/error events.
        #[doc(hidden)]
        pub fn take_view_events(&mut self) -> Vec<(NodeId, EventKind, EventPayload)> {
            match &mut self.0 {
                GpuViewsInner::Off(v) => v.take_view_events(),
                GpuViewsInner::On(v) => v.take_view_events(),
            }
        }

        /// Calls `f` with view `id`'s last read-back frame.
        pub fn with_frame<T>(&self, id: NodeId, f: impl FnOnce(&Frame) -> T) -> Option<T> {
            match &self.0 {
                GpuViewsInner::Off(v) => v.with_frame(id, f),
                GpuViewsInner::On(v) => {
                    let mut f = Some(f);
                    let mut out = None;
                    v.with_frame(id, &mut |frame| {
                        if let Some(f) = f.take() {
                            out = Some(f(frame));
                        }
                    });
                    out
                }
            }
        }

        /// Windows: returns view `id`'s last shared texture.
        #[cfg(windows)]
        pub fn surface(&self, id: NodeId) -> Option<SharedTexture> {
            match &self.0 {
                GpuViewsInner::Off(v) => v.surface(id),
                GpuViewsInner::On(v) => v.surface(id),
            }
        }

        /// Apple: calls `f` with view `id`'s last IOSurface.
        #[cfg(target_vendor = "apple")]
        pub fn with_surface<T>(
            &self,
            id: NodeId,
            f: impl FnOnce(&objc2_io_surface::IOSurfaceRef) -> T,
        ) -> Option<T> {
            match &self.0 {
                GpuViewsInner::Off(v) => v.with_surface(id, f),
                GpuViewsInner::On(v) => {
                    let mut f = Some(f);
                    let mut out = None;
                    v.with_surface(id, &mut |surface| {
                        if let Some(f) = f.take() {
                            out = Some(f(surface));
                        }
                    });
                    out
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_gate_starts_disabled_and_enables_cleanly() {
        // Before enabling, the Link Kit gate behaves like a shader-off build.
        assert!(!shader::linked());
        assert!(shader::Renderer::new(PixelFormat::Rgba).is_none());
        let view = shader::ShaderView::default();
        assert!(!view.wants_frame());
        assert!(!view.compiling());
        assert!(nsh_core::shader::crossfade().is_none());

        // Enabling installs both the naga compiler and the wgpu renderer gate.
        enable_shader();
        assert!(shader::linked());
        let view = shader::ShaderView::default();
        assert!(!view.wants_frame());
        // `Shader::compile` via `install_compile` works once enabled.
        let compiled = nsh_core::shader::Shader::compile(
            "fn shade(uv: vec2f) -> vec4f { return vec4f(uv, 0.0, 1.0); }",
        );
        assert!(compiled.is_ok());
    }
}
