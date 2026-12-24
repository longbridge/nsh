//! The VM of a TypeScript app run by ts-lite (`nsh-tsl`, feature `tsl`), in
//! place of QuickJS's ([`crate::script`]). An experiment: the app renders
//! and gets its events, `fetch` goes through the engine's network and its
//! timers run in the engine's loop; chunks, hot updates and the rest are
//! not there yet
//! (docs/nsh-integration.md in the ts-lite repository).

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
};

use nsh_core::{EventKind, EventPayload, NodeId, Op, TextEngine, time::Instant};

use crate::{
    AppError, AppErrorKind, Bundle, BundleCode, Chunk, Environment, HotUpdate, Limits, MountSink,
    script::NetworkQueue,
};

/// A ts-lite app's VM.
pub(crate) struct Script {
    app: RefCell<nsh_tsl::App>,
}

impl Script {
    #[allow(clippy::too_many_arguments, reason = "as QuickJS's")]
    pub(crate) fn start<M: TextEngine + 'static>(
        bundle: &Bundle,
        _: Limits,
        ui_sets: &[nsh_core::element::Registry],
        _: nsh_core::element::Posts,
        env: &Environment,
        _: &[nsh_core::desktop::Display],
        _: Arc<nsh_core::element::Tokens>,
        _: nsh_core::element::ThemeTokens,
        text_engine: Rc<M>,
        _: Arc<AtomicBool>,
        sink: Rc<dyn MountSink>,
        system: crate::script::SystemConfig,
    ) -> Option<(Script, u128)> {
        let BundleCode::TsLite { path, source } = &bundle.code else {
            let message = "this build of nsh runs TypeScript apps on ts-lite only (feature `tsl`)";
            log::error!("{message}");
            sink.report(&AppError::new(AppErrorKind::Load, message));
            return None;
        };
        let start = std::time::Instant::now();
        match nsh_tsl::App::start_with_host(path, source, ui_sets, env, Some(system.host)) {
            Ok(mut app) => {
                // Canvas `measureText` measures on this thread.
                let line_engine = text_engine.clone();
                app.set_text_measurers(
                    Box::new(move |font, text| {
                        nsh_core::canvas::measure_line(&*text_engine, font, text)
                    }),
                    Box::new(move |font, text| {
                        nsh_core::canvas::line_extent(&*line_engine, font, text)
                    }),
                );
                Some((
                    Script {
                        app: RefCell::new(app),
                    },
                    start.elapsed().as_micros(),
                ))
            }
            Err(e) => {
                log::error!(target: "js", "failed to start the app: {e}");
                sink.report(&AppError::new(AppErrorKind::Load, &e.0));
                None
            }
        }
    }

    pub(crate) fn report(
        &self,
        sink: &dyn MountSink,
        kind: AppErrorKind,
        what: &str,
        message: &str,
    ) {
        log::error!(target: "js", "{what}: {message}");
        sink.report(&AppError::new(kind, message));
    }

    pub(crate) fn hot_update(&self, _: HotUpdate, _: &dyn MountSink) {}

    pub(crate) fn chunk(&self, _: Result<Chunk, (String, String)>) {}

    pub(crate) fn take_chunk_requests(&self, _: &mut Vec<String>) {}

    pub(crate) fn dispatch_event(&self, id: NodeId, kind: EventKind, payload: &EventPayload) {
        self.app.borrow_mut().dispatch_event(id, kind, payload);
    }

    pub(crate) fn deliver(&self, event: nsh_core::element::JsEvent) {
        self.app.borrow_mut().deliver(event);
    }

    pub(crate) fn bind_list(&self, _: NodeId, _: &[(u32, u32)]) {}

    pub(crate) fn list_item_key(&self, _: NodeId, _: u32) -> nsh_core::selection::ListItemKey {
        nsh_core::selection::ListItemKey::NotMine
    }

    pub(crate) fn set_lazy_rows(&self, _: bool) {}

    pub(crate) fn host_event(&self, name: &str, data: nsh_core::JsonValue) {
        self.app.borrow_mut().host_event(name, data);
    }

    pub(crate) fn host_reply(&self, id: u64, result: Result<nsh_core::JsonValue, String>) {
        self.app.borrow_mut().host_reply(id, result);
    }

    pub(crate) fn animations_finished(&self, finished: &[nsh_core::animation::Finished]) {
        self.app.borrow_mut().animations_finished(finished);
    }

    pub(crate) fn take_ops(&self, out: &mut Vec<Op>, _: &mut Vec<std::ops::Range<usize>>) {
        self.app.borrow_mut().take_ops(out);
    }

    pub(crate) fn run_posted(&self) {
        self.app.borrow_mut().run_posted();
    }

    pub(crate) fn has_posted(&self) -> bool {
        self.app.borrow().has_posted()
    }

    pub(crate) fn has_quit_listeners(&self) -> bool {
        self.app.borrow().has_quit_listeners()
    }

    /// The app quits: the runtime's quit listeners run.
    pub(crate) fn quit(&self) {
        self.app.borrow_mut().quit();
    }

    pub(crate) fn quit_pending(&self) -> bool {
        self.app.borrow().quit_pending()
    }

    pub(crate) fn has_pending_ops(&self) -> bool {
        self.app.borrow().has_pending_ops()
    }

    pub(crate) fn next_timer(&self) -> Option<Instant> {
        self.app.borrow_mut().next_timer()
    }

    pub(crate) fn run_timers(&self, now: Instant) {
        self.app.borrow_mut().run_timers(now);
    }

    pub(crate) fn run_system(&self) {}

    pub(crate) fn wants_frame(&self) -> bool {
        self.app.borrow_mut().wants_frame()
    }

    pub(crate) fn run_frame(&self, at: Instant) {
        let ago = nsh_core::time::now().saturating_duration_since(at);
        self.app.borrow_mut().run_frame(ago);
    }

    pub(crate) fn set_environment(&self, env: &Environment) {
        self.app.borrow_mut().set_environment(env);
    }

    pub(crate) fn set_displays(&self, _: &[nsh_core::desktop::Display]) {}

    pub(crate) fn set_fps_enabled(&self, enabled: bool) {
        self.app.borrow_mut().set_perf_monitor(enabled);
    }

    pub(crate) fn set_perf_stats(&self, stats: Option<&nsh_core::platform::PerfStats>) {
        self.app.borrow_mut().set_perf_stats(stats);
    }

    pub(crate) fn set_input_modality(&self, modality: nsh_core::platform::InputModality) {
        self.app.borrow_mut().set_input_modality(modality);
    }

    pub(crate) fn set_appearance(&self, appearance: nsh_core::platform::Appearance) {
        self.app.borrow_mut().set_appearance(appearance);
    }

    pub(crate) fn set_tokens(&self, tokens: Arc<nsh_core::element::Tokens>) {
        self.app.borrow_mut().set_tokens(tokens);
    }

    pub(crate) fn set_theme_tokens(&self, _: nsh_core::element::ThemeTokens) {}

    pub(crate) fn take_fonts(&self, out: &mut Vec<String>) {
        self.app.borrow_mut().take_fonts(out);
    }

    pub(crate) fn take_network(&self, out: &mut NetworkQueue) {
        self.app.borrow_mut().take_network(&mut out.ops);
    }

    pub(crate) fn fetch_event(&self, id: u32, event: crate::FetchEvent) {
        self.app.borrow_mut().fetch_event(id, event);
    }

    pub(crate) fn fetch_refused(&self, id: u32, message: &str, url: &str) {
        self.app.borrow_mut().fetch_refused(id, message, url);
    }

    pub(crate) fn collect_garbage(&self) {
        self.app.borrow_mut().collect_garbage();
    }

    pub(crate) fn take_auto_gcs(&self) -> (u32, std::time::Duration) {
        (0, std::time::Duration::ZERO)
    }

    pub(crate) fn heap_usage(&self) -> (u64, u64) {
        (0, 0)
    }

    pub(crate) fn heap_bytes(&self) -> u64 {
        0
    }

    pub(crate) fn fatal(&self) -> Option<String> {
        None
    }

    pub(crate) fn stop(&self, _: String) {}
}
