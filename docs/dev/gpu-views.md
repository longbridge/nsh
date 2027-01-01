# GPU views

A GPU view (`gpuView(name, spec)` from `nsh`, the `gpuview` host element; Rust `nsh_core::element::gpu_view()`) is a
view whose box a renderer of the app's own draws with wgpu, every frame it needs one, over the view's background and
under its children. It is for what neither `Canvas` (recorded by JS, replayed by the platform's 2D API) nor `Shader`
(one fragment function, no buffers of its own) can draw at the display's rate: drawings of many primitives, 3D scenes,
simulations. The module docs of `crates/nsh-gpu/src/lib.rs` (the app's API), `crates/nsh-core/src/gpu.rs` (the core's
handle) and `crates/nsh-engine/src/gpu.rs` (the runtime) are the reference; this page is the overview.

## The pieces

- **`nsh-gpu`** is what an app's crate depends on: the `GpuRenderer` trait (`prepare`, `set_prop`,
  `set_animated_number` / `set_animated_color`, `animating`, `render`), `GpuContext` (device, queue, original
  adapter and instance, cloneable `GpuWaker` via `waker()`), `GpuFrame` (device, queue, target view, format, pixel size, scale, time, encoder, `emit`,
  `on_gpu_done`), and the registration: `GpuRegistry::gpu_renderer(name, make)` on a UI
  set's `Registry` (from its `#[native_module]` function), `GpuViewExt::renderer(make)` on a Rust `gpu_view()`. It
  re-exports `wgpu` so the app's code and NSH's runtime use one version. Native and WebGPU runtimes lend
  the same adapter and instance that created the shared device to each renderer in `prepare`. A context
  built with `GpuContext::new(device, queue)` alone returns `None` from `adapter()` and `instance()`.
- **The core** never names wgpu. A renderer's factory is a `GpuSource` (`Arc<dyn Any + Send + Sync>`, equal by
  identity). `Tag::GpuView` / `Kind::GpuView` is a container view (background, border, children) with native
  component state: `Prop::Component(name)` resolves the name in the engine's merged registry
  (`Registry::registered_gpu_renderer`), `Prop::GpuRenderer` takes a Rust element's source. The platform gets
  `MountItem::GpuView { id, source }` after the view's `Create`, then its own props as a native component's
  (`ComponentProps`, `ComponentPropSlots` for animated values); a new source resends all props. A name nothing
  registered logs a warning and the view draws nothing of its own. The core reports that failure at commit,
  after the listener is installed, unless a different renderer replaced it first.
- **JS**: `gpuView(name, spec)` (`platform_modules.rs`, beside `nativeComponent`) returns a component taking the view
  props, children, the renderer's props (`spec.props`, plain or animated values) and its events (`spec.events` as
  `on<Name>`). Its declaration is generated with the module's.
- **Failure**: `onError({ message })` (Rust `GpuView::on_error`) uses `EventKind::Error`, never a renderer's
  `NativeEvent`. A renderer declaring an `error` event or its own `onError` prop still owns that name.
  The view reports one error per renderer if the GPU, renderer or WebGPU canvas fails to start, or if
  a native renderer panics. Driver diagnostics stay in the log. The render thread wakes the host even
  without a frame. Only the current renderer can deliver the error; the browser checks the generation
  after mount, when the engine is free again.
  A hidden view, an absent window or a busy frame target is not an error. Android can replace a refused
  window, so the renderer waits for the new window without reporting a failure. Device loss after startup
  does not trigger this event. GPUI does not draw GPU views or report rendering errors.
- **The runtime** (`nsh_engine::gpu::GpuViews`, feature `shader`; `gpu_off.rs` without it) is one per surface. The first
  view starts a render thread that opens the device (the default adapter on Windows Direct3D 12 so it matches the
  window's Direct3D 11 device for shared textures, otherwise a high-performance adapter; the shaders' backend order and
  Android `VulkanGuard`, all of the
  adapter's features except the experimental ones, its limits with `max_non_sampler_bindings` cut to 65,536, as Direct3D
  12 allocates a descriptor heap of that size up front; no backend validation layer, in debug builds too: Direct3D
  12's is process-wide and would take the shaders' device away) and owns the renderers. The main thread sends it
  commands (source, props, animated values, size, visibility) and, on its frame clock, asks for the frames due
  (`tick`): a view whose renderer animates, or that changed. An animated value's command names its prop with the
  string the view made the first time (`Names`, at most 64, gone with the view), not one made per frame. Each view
  renders into a `FrameTarget` (`frames.rs`, the shaders' frame targets), whose lock is held only to pick a destination
  and to submit, never while the renderer encodes. A view with no destination free (the GPU is behind) waits for the
  next tick: the main thread never waits for the GPU or a renderer. Events the renderer emits come back with
  `take_view_events` and reach the view's `NativeEvent` listeners. A surface left without views closes its device after a
  while and gives its memory back; the next view opens another, so a renderer never relies on an earlier one's device.
  Renderers that are driven by external threads (such as a media clock or off-screen producer) clone
  [`GpuContext::waker`] in `prepare` and call `GpuWaker::wake()` to schedule a single frame on demand without setting
  `animating() == true`; multiple wakes before the next render coalesce into
  one host wake-up (`GpuViews::on_ready`, gated by each backend's `ticking` flag so running clocks avoid extra
  main-thread hops), and per-renderer generation counters invalidate stale wakers on replacement, removal or drop.
  Callbacks registered via `GpuFrame::on_gpu_done` run via `wgpu::Queue::on_submitted_work_done`, and the render thread
  polls with bounded exponential backoff while any are pending (until all complete or the device is lost) so they fire
  even after the display clock pauses.

## Renderers that panic

A renderer is the app's code on a thread it shares with the surface's other views, so the runtime catches a panic in
each of its callbacks (its factory, its methods, its drop, its `on_gpu_done` callbacks) and logs it. A renderer that
panicked in a method is dropped and its waker does nothing more: the view usually keeps its last frame and asks for no
other until it is given a new renderer, and the other views go on. Call a renderer only through `RenderView::call`. Should
the render thread itself end, `wants_frame` and `due_out_of_sight` are `false`, so no backend's frame clock keeps
running for it. On the web a panic ends the page's engine.

## External wake and completion callbacks

- **Wake path per platform**: `GpuWaker::wake()` sets `external_dirty` (`SeqCst` swap) and `due` (`SeqCst` store); only
  the `false -> true` transition invokes `GpuViews::on_ready`, coalescing multiple wakes per frame into one host
  notification. Every native GPU backend gates `on_ready` on an atomic `ticking` flag (`SeqCst`) so running display
  clocks do not hop to the main thread per frame, and performs a Dekker trailing re-check (clear `ticking`, then drain
  `take_view_events()` and re-check `wants_frame()` / `due_out_of_sight()`) before stopping:
  - **macOS**: `ready` delivers events and calls `start` on the main queue, retrying on `try_borrow_mut()` contention.
    On an idle surface the first change and changes at least one display frame after the last pass run on the main
    queue (`Drive::Soon`). Earlier changes share the next display frame (`Drive::Link`), as do animations, retries
    when the frame pool is full and changes while the link runs. A running link stays up while the render thread
    takes the requested frame, so a burst can use the same draw callback throughout.
  - **iOS**: `DispatchQueue::main().exec_async` → `Mounter::gpu_ready` (delivers events, calls `reveal`); re-schedules on
    `try_borrow_mut()` contention.
  - **Linux**: `glib::idle_add_full` at `DRAIN_PRIORITY`, before the frame clock paints (strictly asynchronous, avoiding
    `MainContext::invoke` main-thread reentrancy) → `ready(&surface)`; `ticking_active` mirrors
    `ticking: Option<NshView>`.
  - **Android**: `NshView.gpuReady` when `!ticking`; `tick()` clears `ticking` then re-checks both `take_view_events()` and
    `wants_frame() || due_out_of_sight()`.
  - **Windows**: existing `surface.gpu_waker()` → `WM_NSH_SHADER_READY` → `ready(&surface)` (delivers events and calls
    `start`).
- **Lifetime and invalidation**: `make_waker` holds `Weak<Shared>` and `Weak<Mutex<Option<Wake>>>` plus a per-renderer
  generation (`waker_gen`), bumped on `Set`, `Remove`, and `Drop for GpuViews`. Detached wakers retain no GPU frame
  pools and become no-ops; `render()` clears any stale `external_dirty` if a wake raced with `Set(id, None)`.
- **`on_gpu_done` polling policy**: while `pending_gpu_done > 0` on a live device (`!device.lost`), the render thread
  uses `recv_timeout` with bounded exponential backoff (`2 -> 4 -> 8 -> 16 -> 32 ms`, resetting to `2 ms` whenever a
  command arrives or a callback completes). There is no arbitrary time cutoff: polling continues at 32 ms until every
  pending callback fires or `wgpu::Device::set_device_lost_callback` fires, then returns to blocking `rx.recv()`.
- **Rejected alternatives**:
  - Keeping `animating() == true` for 24/30 fps media views wastes 60/120 Hz display-link renders and battery while idle.
  - Calling `frame.queue().on_submitted_work_done(...)` directly inside `GpuRenderer::render` binds to the *previous*
    submission because `nsh-engine` submits the current frame's encoder after `render()` returns.
  - A fixed 2 s poll cutoff risks leaking externally imported `IOSurface` / `DMA-BUF` handles under heavy GPU load.
  - Exposing `GpuWaker::new` / `Default` / `GpuContext::with_waker` publicly would let apps construct orphan wakers not
    connected to the engine; they stay `#[doc(hidden)]` for runtime/test use only.

## Platforms

| Platform | Shows frames | Status |
|---|---|---|
| Linux (GTK) | read back into a `GdkMemoryTexture` drawn under the children, clipped to the rounded box; tick callback on the root (`crates/nsh-platform-linux/src/gpu.rs`) | done |
| macOS, iOS (and Mac Catalyst) | each frame's IOSurface set as the contents of a sublayer under the children, shaped as a shader's fill (rounded, continuous corners), no copy; a frame without a surface is read back as a CGImage. On macOS, isolated changes at least a display frame apart run on the main queue. Bursts, animations and retries with a full frame pool use the surface's display link, as do changes while it runs (`crates/nsh-platform-macos/src/gpu_view.rs`). iOS ticks on a `CADisplayLink` up to 120 Hz (`crates/nsh-platform-ios/src/gpu.rs`) | done |
| Android | presented by the render thread straight into the window (`ANativeWindow`) of a `TextureView` under the children (`Box.setGpuView`), clipped to the box's shape, never read back; ticks on the `NshView`'s `Choreographer` frames, which park while its window does not show (`crates/nsh-platform-android/src/gpu.rs`) | done |
| Windows | each frame rendered on a texture shared with the window's Direct3D 11 device (Direct3D 12 on the same adapter) and drawn as a Direct2D bitmap under the children, clipped to the rounded box as a shader's fill, no copy; the fence is signalled after `EndDraw`; a texture that cannot be opened (another adapter, no shared fences) sends the view back to frames read back into a bitmap. Ticks on the surface's frame ticker; the render thread wakes the window for events (`crates/nsh-platform-windows/src/gpu_view.rs`) | done |
| Web | a WebGPU `<canvas>` first among the view's children (`nsh.js`, `op_gpu`), inheriting its corners, composited by the browser with no copy; the renderer runs on the page's main thread (no render thread on `wasm32`), the device requested once asynchronously, frames on `requestAnimationFrame`, sized by a `ResizeObserver` (`devicePixelContentBoxSize`) times zoom and paused out of sight by an `IntersectionObserver` (`crates/nsh-gpu/src/web.rs`, `crates/nsh-platform-web/src/gpu.rs`). The renderer receives animated numbers through `set_animated_number` and colors through `set_animated_color`. Only apps whose crate makes GPU renderers link it (`nsh_core::gpu::web`); browsers without WebGPU load a runtime that draws with WebGL 2 ([below](#the-web-without-webgpu)) | done |
| GPUI | readback / a canvas of its own | not yet: draws nothing |

### The web without WebGPU

An app's Rust code calls wgpu from the main module, so one that held both of wgpu's web backends would make every
visitor download both. `nsh package --target web` instead builds the runtime of an app that makes GPU renderers a second
time, with `nsh-gpu`'s feature `webgl` (`WebKind::WebGl`, `web::publish_webgl`), and the page's script loads that one in
a browser with no WebGPU, or whose WebGPU gives no adapter (`web/start.js`). The first holds nothing of the second; the
build of such an app takes longer, and only that of such an app. An app that pins an nsh whose `nsh-gpu` has no `webgl`
gets the usual runtime alone (`Nsh::has_webgl`). The development host has WebGPU only.

The page keeps the adapter's last answer in `localStorage` (`nsh-webgpu`, `yes` or `none`: the browser's, so one for all
the apps of an origin) and loads that runtime at once. It asks WebGPU again once the app started, for the next visit:
asked earlier, a browser that was just started would wake its GPU process while the app starts. After a change, one
visit draws with WebGL 2 where WebGPU is back, or reports `onError` where it is gone. Without a last answer (the first
visit, a browser that keeps nothing) the page waits for one, as the choice must not depend on which comes first: the
head's script (`web/prefetch.js`) asks, and the usual runtime compiles meanwhile (`compile` in `web/start.js`), which
the player takes (`createPlayer`'s `wasm`). The page waits a second at most, then starts the app with its usual runtime,
and keeps `yes` until an answer comes. The head's script requests the runtime by `navigator.gpu` and the last answer;
the page's script ends that download when the other runtime is the one to load, with the head's `runtimeEnd`.

The second runtime is a member of its own in the app's workspace (`web-webgl`, `rust-web-webgl`;
`RustApp::web_members`), with the library and features of the first and `nsh-gpu` with `webgl`. Cargo writes a package's
library to one file whatever its features: as a feature of the first member, each build would replace the other's file,
and `nsh package` would build both again every time (`BuiltOnce`). `naga` keeps its default features, which are none,
because `wgpu-core` names them: the two runtimes then share one build of `naga`, and of the nsh crates on it.

`crates/nsh-gpu/src/web.rs` is the same for both; `web/webgpu.rs` and `web/webgl.rs` are what differs. A WebGL context
draws into one canvas and a page has few of them, so the views share one, on a canvas out of the document, and each
frame is copied to its view's canvas with `drawImage`, as shaders are. WebGL 2 has no compute passes or storage buffers:
a renderer whose `prepare` or first frame wgpu refuses there stops, and its view reports `onError` ("The GPU renderer
cannot draw with WebGL 2"). The shared canvas is no larger than WebGL 2's largest texture (`max_texture_dimension_2d`):
a view with a longer side shows none of its frames, rather than a part of one, and reports `onError` once ("The GPU view
is larger than WebGL 2 can draw"); it draws again at a size that fits. The browser does not call back when WebGL is
done, so frames go on, drawing nothing, until `on_gpu_done` and buffer mappings were answered. A browser with neither
shows the view's own style and children, logs once and sends `onError`.

A view out of sight (unmapped, or outside a clipping ancestor or the window) renders nothing until it comes into sight.

On Android a view renders only while it has a window (`GpuViews::show_on_window`): Android destroys a `TextureView`'s
`SurfaceTexture` when the app goes to the background or the view leaves its window, and makes a new one when it shows
again. Java lets go of the old window (`onSurfaceTextureDestroyed`, before the texture is released) and passes the new
one (`onSurfaceTextureAvailable`); the render thread drops the wgpu surface made on the old window before its reference
to that window, makes one on the new window and renders a frame into it at once, without waiting for a change. A window
that refuses its configuration (abandoned while a frame was on its way) is let go of rather than asked for a texture,
which wgpu does not survive on a surface never configured. Frames come only from ticks, so none is rendered while the
window does not show; a renderer's events after the last tick ask Java for one (`NshView.gpuReady`). The `GpuViews` of a
surface are dropped on a thread of their own: the render thread may be waiting for one of the window's buffers, which
HWUI releases, and the UI thread never waits for it.

OpenGL ES is taken only from the entry of `backend_order` that offers it alone (`reaches_windows`): wgpu makes a
window's surface for every backend of its instance, and Vulkan's loader connects to the window even without a device,
which then refuses EGL.

On OpenGL ES (a phone without Vulkan, or whose Vulkan driver is passed over) the UI thread does not poll the device
(`main_thread_polls`): a poll takes the lock of the GL context, which the render thread holds while `eglSwapBuffers`
waits for the GPU and for a free buffer, and HWUI frees one only once the UI thread draws. The render thread polls
instead, until the GPU finished each frame, as it does for `on_gpu_done` callbacks.

## Tests

`crates/nsh-gpu` tests the registration, `crates/nsh-engine/src/gpu.rs` renders offscreen and reads pixels back (skipped
where no GPU answers), `core/tests/` the mount items (`a_gpu_view_…`), `crates/nsh-platform-linux/src/gpu.rs` a frame
shown by GTK, `crates/nsh-engine/src/gpu.rs` also the visibility and lock rules Android relies on
(`a_view_out_of_sight_waits_for_sight`, `the_main_thread_does_not_wait_for_frames_held_by_the_render_thread`) and
renderers that panic (`a_panicking_renderer_stops_alone`),
`crates/nsh-platform-macos/tests/native/gpu_view.rs` a frame shown as a layer's IOSurface (`NSH_GPU_VIEW_CHECK_ONLY=1 cargo test -p nsh-platform-macos --test native -- --ignored`), `crates/nsh-platform-windows/src/gpu_view.rs` a frame drawn by Direct2D in an offscreen snapshot, clipped to its rounded box, and its event (`cargo test -p nsh-platform-windows --lib gpu_view`, on Windows; skipped where no GPU answers). The compat case `tests/compat/cases/core/core-gpu-view.tsx` covers the export.
