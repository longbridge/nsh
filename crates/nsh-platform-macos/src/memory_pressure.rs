//! The process's answer to macOS memory pressure.
//!
//! The pressure source is process-wide, as the memory it reclaims is: the
//! decoded-image budget is shared by every surface, and the text raster pool
//! is static. Its events run on a background global queue, never on the main
//! thread, and everything they call is synchronized for concurrent use.

use std::sync::OnceLock;

use dispatch2::{
    _dispatch_source_type_memorypressure, DispatchObject, DispatchQoS, DispatchQueue,
    DispatchRetained, DispatchSource, GlobalQueueIdentifier,
    dispatch_source_memorypressure_flags_t,
};

/// The memory-pressure source, kept active for the process.
static SOURCE: OnceLock<DispatchRetained<DispatchSource>> = OnceLock::new();

/// The text raster pool's answer, registered when text rastering first uses
/// the pool. The pool is empty before then, so an earlier pressure event has
/// no text surfaces to reclaim.
static RECLAIM_TEXT: OnceLock<fn(bool)> = OnceLock::new();

/// Installs the memory-pressure source once, however many surfaces are made.
pub(crate) fn install() {
    SOURCE.get_or_init(make_source);
}

/// Registers the text raster pool's memory-pressure answer. Registration is
/// idempotent; the process-wide pool registers the same function once.
pub(crate) fn register_text_reclaim(reclaim: fn(bool)) {
    let _ = RECLAIM_TEXT.set(reclaim);
}

/// The source of memory-pressure warnings and critical events on a
/// background queue. It is inactive until activated here.
fn make_source() -> DispatchRetained<DispatchSource> {
    let queue = DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
        DispatchQoS::Utility,
    ));
    let mask = (dispatch_source_memorypressure_flags_t::DISPATCH_MEMORYPRESSURE_WARN.0
        | dispatch_source_memorypressure_flags_t::DISPATCH_MEMORYPRESSURE_CRITICAL.0)
        as usize;
    // SAFETY: the memory-pressure source type needs no handle; the mask is
    // made of its event flags, and `queue` outlives the call as a system
    // global queue. The source type static is libdispatch's.
    let source = unsafe {
        DispatchSource::new(
            (&raw const _dispatch_source_type_memorypressure).cast_mut(),
            0,
            mask,
            Some(&queue),
        )
    };
    // SAFETY: the context is the source itself, without ownership; it is
    // valid because `SOURCE` keeps the source for the rest of the process.
    unsafe {
        source.set_context(DispatchRetained::as_ptr(&source).as_ptr().cast());
    }
    source.set_event_handler_f(pressure_event);
    source.activate();
    source
}

/// A memory-pressure event of the source in its context.
extern "C" fn pressure_event(context: *mut std::ffi::c_void) {
    let source = context.cast::<DispatchSource>();
    let critical = if source.is_null() {
        false
    } else {
        // SAFETY: `make_source` sets the context to the source itself and
        // `SOURCE` keeps it alive for the process. `data` is read inside the
        // source's event handler, as dispatch requires.
        let data = unsafe { &*source }.data();
        (data & dispatch_source_memorypressure_flags_t::DISPATCH_MEMORYPRESSURE_CRITICAL.0 as usize)
            != 0
    };
    if std::panic::catch_unwind(|| respond(critical)).is_err() {
        log::error!("memory pressure response panicked");
    }
}

/// The whole memory-pressure response: decoded images nothing leases, then
/// free text surfaces.
fn respond(critical: bool) {
    respond_with(
        critical,
        || nsh_core::image::budget().clear(),
        |critical| {
            if let Some(reclaim) = RECLAIM_TEXT.get() {
                reclaim(critical);
            }
        },
    );
}

/// `respond` with its steps supplied, so a test can see the whole chain.
fn respond_with(critical: bool, clear_images: impl FnOnce(), reclaim_text: impl FnOnce(bool)) {
    clear_images();
    reclaim_text(critical);
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[test]
    fn installing_the_pressure_source_is_idempotent() {
        install();
        let first = SOURCE
            .get()
            .map(|s| DispatchRetained::as_ptr(s).as_ptr() as usize);
        install();
        install();
        let again = SOURCE
            .get()
            .map(|s| DispatchRetained::as_ptr(s).as_ptr() as usize);
        assert!(first.is_some());
        assert_eq!(first, again);
    }

    #[test]
    fn the_response_runs_images_then_text_in_order() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let log = |calls: &Arc<Mutex<Vec<&'static str>>>, call| {
            calls.lock().unwrap().push(call);
        };
        respond_with(
            false,
            || log(&calls, "images"),
            |critical| {
                assert!(!critical);
                log(&calls, "text");
            },
        );
        respond_with(
            true,
            || log(&calls, "images"),
            |critical| {
                assert!(critical);
                log(&calls, "text");
            },
        );
        assert_eq!(*calls.lock().unwrap(), ["images", "text", "images", "text"]);
    }

    #[test]
    fn the_memory_pressure_response_completes() {
        // An empty batch still registers the raster pool's answer, as the
        // first real batch would. Then the real chain is safe to run while
        // unrelated tests use the image budget or raster pool: leased images
        // stay, in-use surfaces stay, and every lock is independent of the
        // main thread.
        crate::text::prerender(
            &nsh_core::MountBatch::default(),
            1.0,
            &mut crate::text::RasterState::default(),
        );
        assert!(RECLAIM_TEXT.get().is_some());
        respond(false);
        respond(true);
    }
}
