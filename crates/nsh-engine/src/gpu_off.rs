//! GPU views' runtime without wgpu (feature `shader` off): the same API, no
//! render thread and no GPU, so GPU views draw nothing of their own. The
//! backends' code stays the same either way.

use std::sync::{Arc, Mutex, PoisonError};

use nsh_core::{
    EventKind, EventPayload, JsonValue, NodeId,
    animation::AnimatedPropValue,
    geometry::{Points, Size},
    gpu::GpuSource,
};

#[cfg(windows)]
use crate::shader_frame::SharedTexture;
use crate::shader_frame::{Frame, PixelFormat};

/// Apple: shows a view's frames from the render thread; never called here.
#[cfg(target_vendor = "apple")]
pub type Presenter = Box<dyn Fn(Option<&objc2_io_surface::IOSurfaceRef>) + Send>;

/// The GPU views of a surface, in a build without wgpu: they draw nothing.
pub struct GpuViews {
    warned: bool,
    views: rustc_hash::FxHashMap<NodeId, bool>,
    wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl GpuViews {
    /// No views; this build renders none.
    pub fn new(format: PixelFormat) -> Self {
        let _ = format;
        Self {
            warned: false,
            views: Default::default(),
            wake: Default::default(),
        }
    }

    /// Called on mount: no frame will wake the host.
    pub fn on_ready(&self, f: impl Fn() + Send + Sync + 'static) {
        *self.wake.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(f));
    }

    /// Says once that this build draws no GPU views.
    pub fn set(&mut self, id: NodeId, source: Option<GpuSource>) {
        if source.is_none() {
            self.remove(id);
            return;
        }
        self.views.insert(id, true);
        let wake = self
            .wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(wake) = wake {
            wake();
        }
        if !std::mem::replace(&mut self.warned, true) {
            log::warn!(
                "GPU view {id}: this build has no GPU renderer (feature `shader`); GPU views draw nothing"
            );
        }
    }

    /// Ignored.
    pub fn set_props(&mut self, id: NodeId, props: &[(Arc<str>, Option<JsonValue>)]) {
        let _ = (id, props);
    }

    /// Ignored.
    pub fn set_animated(&mut self, id: NodeId, name: &str, value: AnimatedPropValue) {
        let _ = (id, name, value);
    }

    /// Whether the view is mounted.
    pub fn has(&self, id: NodeId) -> bool {
        self.views.contains_key(&id)
    }

    /// Ignored.
    pub fn set_hidden(&mut self, id: NodeId, hidden: bool) {
        let _ = (id, hidden);
    }

    /// Ignored.
    pub fn set_size(&mut self, id: NodeId, size: Size<Points>, scale: f32) {
        let _ = (id, size, scale);
    }

    /// Ignored.
    #[cfg(any(target_vendor = "apple", windows))]
    pub fn show_on_surfaces(&mut self, id: NodeId, on: bool) {
        let _ = (id, on);
    }

    /// Lets go of the window at once.
    ///
    /// # Safety
    ///
    /// None needed: the window is not used.
    #[cfg(target_os = "android")]
    pub unsafe fn show_on_window(
        &mut self,
        id: NodeId,
        window: Option<(
            std::ptr::NonNull<std::ffi::c_void>,
            Box<dyn std::any::Any + Send>,
        )>,
    ) {
        let _ = (id, window);
    }

    /// Discards any pending error.
    pub fn remove(&mut self, id: NodeId) {
        self.views.remove(&id);
    }

    /// Never: nothing renders.
    pub fn wants_frame(&self) -> bool {
        false
    }

    /// Never: nothing renders.
    #[cfg(target_os = "macos")]
    #[doc(hidden)]
    pub fn has_unscheduled_change(&self) -> bool {
        false
    }

    /// Never: nothing renders.
    #[cfg(target_os = "macos")]
    #[doc(hidden)]
    pub fn needs_clock(&self) -> bool {
        false
    }

    /// Never: nothing renders.
    pub fn due_out_of_sight(&self) -> bool {
        false
    }

    /// Nothing to do.
    pub fn tick(&mut self, f: impl FnMut(NodeId)) {
        drop(f);
    }

    /// None.
    pub fn take_events(&mut self) -> Vec<(NodeId, Arc<str>, JsonValue)> {
        Vec::new()
    }

    /// One failure per mounted renderer, including those mounted later.
    #[doc(hidden)]
    pub fn take_view_events(&mut self) -> Vec<(NodeId, EventKind, EventPayload)> {
        let mut events = Vec::new();
        for (&id, pending) in &mut self.views {
            if std::mem::take(pending) {
                events.push((
                    id,
                    EventKind::Error,
                    EventPayload::Error {
                        message: "This build has no GPU renderer".into(),
                    },
                ));
            }
        }
        events
    }

    /// None.
    pub fn with_frame<T>(&self, id: NodeId, f: impl FnOnce(&Frame) -> T) -> Option<T> {
        let _ = (id, f);
        None
    }

    /// None.
    #[cfg(windows)]
    pub fn surface(&self, id: NodeId) -> Option<SharedTexture> {
        let _ = id;
        None
    }

    /// Nothing: no render thread runs.
    #[cfg(target_vendor = "apple")]
    pub fn present_on_render_thread(&mut self, id: NodeId, presenter: Option<Presenter>) {
        let _ = (id, presenter);
    }

    /// None.
    #[cfg(target_vendor = "apple")]
    pub fn with_surface<T>(
        &self,
        id: NodeId,
        f: impl FnOnce(&objc2_io_surface::IOSurfaceRef) -> T,
    ) -> Option<T> {
        let _ = (id, f);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_without_gpu_wakes_the_host_on_mount() {
        let mut views = GpuViews::new(PixelFormat::Rgba);
        let (tx, rx) = std::sync::mpsc::channel();
        views.on_ready(move || tx.send(()).unwrap());
        views.set(1, Some(GpuSource::new(1_u8)));
        assert!(rx.try_recv().is_ok(), "no frame will wake the host");
        assert!(matches!(
            views.take_view_events().as_slice(),
            [(1, EventKind::Error, _)]
        ));
        assert!(views.take_view_events().is_empty());
        views.set(2, Some(GpuSource::new(2_u8)));
        views.remove(2);
        assert!(views.take_view_events().is_empty());
    }
}
