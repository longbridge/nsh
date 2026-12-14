//! GPU views on the web: what the core mounts goes to the runtime `nsh-gpu`
//! installs (`nsh_core::gpu::web`) when the app makes GPU renderers; the
//! page puts a `<canvas>` first among the view's children (`nsh.js`,
//! `op_gpu`) and reports its size and visibility here. Without a runtime
//! (an app with no GPU renderers) a GPU view shows its own style and
//! children, as before, and the module links none of wgpu.

use std::{cell::Cell, sync::Arc};

use nsh_core::{EventKind, EventPayload, JsonValue, NodeId, gpu::GpuSource};

thread_local! {
    /// Whether the runtime has the event sink.
    static SINK_SET: Cell<bool> = const { Cell::new(false) };
    /// Whether a view without a runtime was already reported.
    static WARNED: Cell<bool> = const { Cell::new(false) };
}

/// View `id`'s renderer (`MountItem::GpuView`); whether the page should give
/// it a canvas (a runtime runs it).
pub(crate) fn set(id: NodeId, source: Option<&GpuSource>) -> bool {
    let Some(runtime) = nsh_core::gpu::web::runtime() else {
        if source.is_some() && !WARNED.with(|w| w.replace(true)) {
            log::warn!(
                "GPU view {id}: this app makes no GPU renderer on the web; it draws nothing of its own"
            );
        }
        return false;
    };
    if !SINK_SET.with(|s| s.replace(true)) {
        runtime.set_event_sink(Box::new(|id, name: Arc<str>, data: JsonValue| {
            super::send(|app| {
                app.control.dispatch_event(
                    id,
                    EventKind::NativeEvent,
                    EventPayload::Native { name, data },
                );
            });
        }));
    }
    runtime.set(id, source.cloned());
    source.is_some()
}

/// Props of view `id`, when it is a GPU view the runtime runs.
pub(crate) fn set_props(id: NodeId, props: &[(Arc<str>, Option<JsonValue>)]) {
    if let Some(runtime) = nsh_core::gpu::web::runtime() {
        runtime.set_props(id, props);
    }
}

/// The canvas of GPU view `id` is `width` × `height` device pixels at
/// `scale` pixels per point (its `ResizeObserver`).
#[unsafe(no_mangle)]
pub(crate) extern "C" fn nsh_gpu_size(id: u32, width: u32, height: u32, scale: f32) {
    if let Some(runtime) = nsh_core::gpu::web::runtime() {
        runtime.set_size(id, width, height, scale);
    }
}

/// GPU view `id` came into sight or went out of it (its
/// `IntersectionObserver`): its frames wait while it is out.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn nsh_gpu_visible(id: u32, visible: u32) {
    if let Some(runtime) = nsh_core::gpu::web::runtime() {
        runtime.set_hidden(id, visible == 0);
    }
}
