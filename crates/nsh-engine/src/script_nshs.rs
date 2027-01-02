//! The VM of a TypeScript app run by nshs (`nsh-nshs`, feature `nshs`), in
//! place of QuickJS's ([`crate::script`]). What differs for the engine: the
//! app is one program, so there are no chunks to load, and a hot update is
//! the app compiled again, which the running one goes on in
//! (`nsh_nshs::hot`).

use std::{
    cell::{Cell, RefCell, RefMut},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use nsh_core::{EventKind, EventPayload, NodeId, Op, TextEngine, time::Instant};

use crate::{
    AppError, AppErrorKind, Bundle, BundleCode, Chunk, Environment, HotUpdate, Limits, MountSink,
    extension_run::ExtensionRun, script::NetworkQueue,
};

/// An nshs app's VM.
pub(crate) struct Script {
    app: RefCell<nsh_nshs::App>,
    reporter: Rc<Reporter>,
    /// The app asked to exit (`process.exit`): done through the platform's
    /// command.
    exit_requested: Rc<Cell<bool>>,
    /// The extensions it runs.
    extensions: Rc<ExtensionRun>,
    /// The collector's pauses already told ([`Script::take_auto_gcs`]), and
    /// their time.
    pauses: Cell<(u64, std::time::Duration)>,
    /// Receives what of the app ran as it stops
    /// ([`crate::Bundle::with_coverage_sink`]).
    #[cfg(feature = "js-core")]
    coverage: Option<crate::CoverageSink>,
}

#[cfg(feature = "js-core")]
impl Drop for Script {
    fn drop(&mut self) {
        let Some(sink) = self.coverage.take() else {
            return;
        };
        let module = |m: nsh_nshs::Covered| nsh_js::CoveredModule::new(m.path, m.points, m.hits);
        let covered = self.app.borrow().coverage();
        sink.send(covered.map(|modules| modules.into_iter().map(module).collect()));
    }
}

/// Where the app's errors go.
struct Reporter {
    sink: Rc<dyn MountSink>,
    /// The engine is shutting down: what that interrupts is no error.
    stop: Arc<AtomicBool>,
    /// Told of fatal errors ([`Bundle::trial`]).
    trial: Option<Arc<dyn crate::Trial>>,
    package: Option<Arc<crate::PackageInfo>>,
    extensions: Rc<ExtensionRun>,
}

impl Reporter {
    fn report(&self, kind: AppErrorKind, what: &str, message: &str) {
        if self.stop.load(Ordering::Relaxed) {
            return;
        }
        log::error!(target: "js", "{what}: {message}");
        let error = AppError::new(kind, message)
            .with_package(self.package.clone())
            .with_extension(crate::error::extension_in_stack(message));
        if error.is_fatal() {
            // An extension's error fails its trial only: the app's code did
            // not fail.
            let trial = match &error.extension {
                Some(id) => self.extensions.trial(id),
                None => self.trial.clone(),
            };
            if let Some(trial) = trial {
                trial.failed(&error);
            }
        } else if kind == AppErrorKind::Uncaught {
            self.extensions.uncaught(&error);
        }
        self.sink.report(&error);
    }
}

impl Script {
    /// The app, for a call into it; `None` once it was stopped.
    fn call(&self) -> Option<RefMut<'_, nsh_nshs::App>> {
        let app = self.app.borrow_mut();
        app.begin_call().then_some(app)
    }

    #[allow(clippy::too_many_arguments, reason = "as QuickJS's")]
    pub(crate) fn start<M: TextEngine + 'static>(
        bundle: &Bundle,
        limits: Limits,
        ui_sets: &[nsh_core::element::Registry],
        posts: nsh_core::element::Posts,
        env: &Environment,
        displays: &[nsh_core::desktop::Display],
        tokens: Arc<nsh_core::element::Tokens>,
        theme: nsh_core::element::ThemeTokens,
        text_engine: Rc<M>,
        stop: Arc<AtomicBool>,
        sink: Rc<dyn MountSink>,
        system: crate::script::SystemConfig,
    ) -> Option<(Script, u128)> {
        let extensions = ExtensionRun::new(
            bundle,
            system.extensions,
            #[cfg(not(target_arch = "wasm32"))]
            system.extension_assets,
            #[cfg(not(target_arch = "wasm32"))]
            system.extension_assets_changed,
            sink.clone(),
            stop.clone(),
        );
        let reporter = Rc::new(Reporter {
            sink: sink.clone(),
            stop: stop.clone(),
            trial: bundle.trial.clone(),
            package: bundle.package.clone(),
            extensions: extensions.clone(),
        });
        if let Some(requirements) = &bundle.requirements
            && let Err(unmet) = crate::host_profile(ui_sets).check(requirements)
        {
            let name = bundle.package.as_ref().map_or_else(String::new, |p| {
                format!("package {} build {}: ", p.id, p.build)
            });
            reporter.report(
                AppErrorKind::Load,
                "failed to start the app",
                &format!("{name}{unmet}"),
            );
            return None;
        }
        let (cache, own_info, coverage) = match &bundle.code {
            BundleCode::Nshs {
                cache,
                app_info,
                coverage,
                ..
            } => (cache.clone(), app_info.clone(), coverage.clone()),
            BundleCode::NshsPackage(_) => (None, None, None),
            _ => {
                let message =
                    "this build of nsh runs TypeScript apps on nshs only (feature `nshs`)";
                reporter.report(AppErrorKind::Load, "failed to start the app", message);
                return None;
            }
        };
        // A verified package's header is the release the device checked and
        // enforces: `appInfo()` reports it, not what the app was built with.
        let app_info = match &bundle.package {
            Some(package) => {
                let mut info = nsh_core::platform::AppInfo::default();
                info.id = Some(package.id.clone());
                info.name = Some(package.name.clone());
                info.version = Some(package.version.clone());
                info.build = Some(package.build);
                Some(info)
            }
            None => own_info,
        };
        let start = std::time::Instant::now();
        let exit_requested = Rc::new(Cell::new(false));
        let request = exit_requested.clone();
        let errors = reporter.clone();
        let failed = extensions.clone();
        let run = nsh_nshs::extensions::Extensions {
            list: extensions.list(),
            code: (bundle.extensions.iter())
                .map(|e| (e.id.clone(), sources(&e.code)))
                .collect(),
            on_failed: Some(Rc::new(move |id, text| {
                failed.failed(id, || text.to_owned());
            })),
            #[cfg(not(target_arch = "wasm32"))]
            on_request: system.extension_runtime,
            #[cfg(target_arch = "wasm32")]
            on_request: None,
            installs: (bundle.updater_config.as_deref())
                .and_then(|config| nsh_updater::Config::parse(config).ok())
                .is_some_and(|config| config.extensions.is_some()),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let media_files = Some(system.media_files);
        #[cfg(target_arch = "wasm32")]
        let media_files = None;
        let options = nsh_nshs::Options {
            extensions: run,
            ui_sets,
            env: *env,
            displays: displays.to_vec(),
            host: Some(system.host),
            system: nsh_core::element::System::new(
                Arc::new(system.access.clone()),
                system.data_dir,
                system.paths,
                nsh_core::element::Quotas::default(),
            )
            .with_asset_base(system.asset_base)
            .with_exit(Some(Rc::new(move |_code| request.set(true))))
            .with_websocket(system.websocket)
            .with_refuse_connections(system.refuse_connections)
            .with_filesystem(system.filesystem)
            .with_updater(system.updater)
            .with_app_url(system.app_url)
            .with_media_session(system.media_session)
            .with_media_files(media_files)
            .with_base_url(bundle.base_url.clone())
            .with_os(env.os)
            .with_clipboard_images(env.clipboard_images),
            access: Arc::new(system.access),
            posts,
            wake: Some(system.wake),
            on_error: Some(Rc::new(move |message| {
                errors.report(AppErrorKind::Uncaught, "uncaught exception", message);
            })),
            tokens: Some(tokens),
            theme: Some(theme),
            limits: Some(limits),
            stop: Some(stop),
            inline_root: nsh_core::element::inline_root(),
            lazy_rows: system.lazy_rows,
            app_info,
            code_cache: cache.or_else(|| nsh_core::cache_dir().map(|dir| dir.join("nshs"))),
            coverage,
        };
        let started = match &bundle.code {
            BundleCode::Nshs { path, source, .. } => {
                nsh_nshs::App::start_options(path, source, options)
            }
            BundleCode::NshsPackage(package) => nsh_nshs::App::start_package(package, options),
            _ => unreachable!("refused above"),
        };
        match started {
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
                        reporter,
                        extensions,
                        exit_requested,
                        pauses: Cell::default(),
                        #[cfg(feature = "js-core")]
                        coverage: bundle.coverage.clone(),
                    },
                    start.elapsed().as_micros(),
                ))
            }
            Err(e) => {
                reporter.report(AppErrorKind::Load, "failed to start the app", &e.0);
                None
            }
        }
    }

    pub(crate) fn report(&self, _: &dyn MountSink, kind: AppErrorKind, what: &str, message: &str) {
        self.reporter.report(kind, what, message);
    }

    /// Goes on with the next build of the app (`nsh_nshs::hot`), whose
    /// package `update` has; empty: nothing the app has changed.
    pub(crate) fn hot_update(&self, update: HotUpdate, sink: &dyn MountSink) {
        if update.code.is_empty() {
            return;
        }
        let Some(package) = nsh_nshs::update_package(&update.code) else {
            return sink.hot_update_failed();
        };
        let start = std::time::Instant::now();
        let Some(mut app) = self.call() else { return };
        let replaced = app.replace(&package);
        drop(app);
        match replaced {
            Ok(true) => log::info!("hot update applied in {}µs", start.elapsed().as_micros()),
            Ok(false) => sink.hot_update_failed(),
            // The app keeps the modules that ran; the next update can fix
            // the rest.
            Err(err) => {
                (self.reporter).report(AppErrorKind::HotUpdate, "hot update failed", &err.0)
            }
        }
    }

    pub(crate) fn chunk(&self, _: Result<Chunk, (String, String)>) {}

    pub(crate) fn take_chunk_requests(&self, _: &mut Vec<String>) {}

    pub(crate) fn dispatch_event(&self, id: NodeId, kind: EventKind, payload: &EventPayload) {
        if let Some(mut app) = self.call() {
            app.dispatch_event(id, kind, payload);
        }
    }

    pub(crate) fn deliver(&self, event: nsh_core::element::JsEvent) {
        if let Some(mut app) = self.call() {
            app.deliver(event);
        }
    }

    pub(crate) fn bind_list(&self, list: NodeId, binds: &[(u32, u32)]) {
        if let Some(mut app) = self.call() {
            app.bind_list(list, binds);
        }
    }

    pub(crate) fn list_item_key(
        &self,
        list: NodeId,
        index: u32,
    ) -> nsh_core::selection::ListItemKey {
        self.app.borrow_mut().list_item_key(list, index)
    }

    pub(crate) fn list_item_type(&self, list: NodeId, index: u32) -> u32 {
        self.call()
            .map_or(0, |mut app| app.list_item_type(list, index))
    }

    pub(crate) fn set_lazy_rows(&self, lazy: bool) {
        self.app.borrow_mut().set_lazy_rows(lazy);
    }

    pub(crate) fn host_event(&self, name: &str, data: nsh_core::JsonValue) {
        if let Some(mut app) = self.call() {
            app.host_event(name, data);
        }
    }

    /// (Of a stand-in's calls: the app's own are the core's, which gets
    /// their answers.)
    pub(crate) fn host_reply(&self, id: u64, result: Result<nsh_core::JsonValue, String>) {
        if let Some(mut app) = self.call() {
            app.answer_fake(id, result.map_err(Into::into));
        }
    }

    pub(crate) fn throw_module_fake(&self, id: u64, e: &nsh_core::element::Exception) {
        if let Some(mut app) = self.call() {
            app.answer_fake(id, Err(e.clone()));
        }
    }

    pub(crate) fn animations_finished(&self, finished: &[nsh_core::animation::Finished]) {
        if let Some(mut app) = self.call() {
            app.animations_finished(finished);
        }
    }

    pub(crate) fn take_ops(&self, out: &mut Vec<Op>, runs: &mut Vec<std::ops::Range<usize>>) {
        self.app.borrow_mut().take_ops_in_runs(out, runs);
        if self.exit_requested.replace(false) {
            out.push(Op::Command {
                id: nsh_core::ROOT_ID,
                command: nsh_core::Command::ExitApp,
            });
        }
    }

    pub(crate) fn run_posted(&self) {
        if let Some(mut app) = self.call() {
            app.run_posted();
        }
    }

    pub(crate) fn has_posted(&self) -> bool {
        self.app.borrow().has_posted()
    }

    pub(crate) fn has_pending_ops(&self) -> bool {
        self.exit_requested.get() || self.app.borrow().has_pending_ops()
    }

    pub(crate) fn next_timer(&self) -> Option<Instant> {
        self.app.borrow_mut().next_timer()
    }

    pub(crate) fn run_timers(&self, now: Instant) {
        if let Some(mut app) = self.call() {
            app.run_timers(now);
        }
    }

    pub(crate) fn run_system(&self) {
        if let Some(mut app) = self.call() {
            app.run_system();
        }
    }

    pub(crate) fn wants_frame(&self) -> bool {
        self.app.borrow_mut().wants_frame()
    }

    pub(crate) fn run_frame(&self, at: Instant) {
        let ago = nsh_core::time::now().saturating_duration_since(at);
        if let Some(mut app) = self.call() {
            app.run_frame(ago);
        }
    }

    pub(crate) fn set_environment(&self, env: &Environment) {
        if let Some(mut app) = self.call() {
            app.set_environment(env);
        }
    }

    pub(crate) fn set_displays(&self, displays: &[nsh_core::desktop::Display]) {
        if let Some(mut app) = self.call() {
            app.set_displays(displays);
        }
    }

    pub(crate) fn set_fps_enabled(&self, enabled: bool) {
        if let Some(mut app) = self.call() {
            app.set_perf_monitor(enabled);
        }
    }

    pub(crate) fn set_perf_stats(&self, stats: Option<&nsh_core::platform::PerfStats>) {
        if let Some(mut app) = self.call() {
            app.set_perf_stats(stats);
        }
    }

    pub(crate) fn set_input_modality(&self, modality: nsh_core::platform::InputModality) {
        if let Some(mut app) = self.call() {
            app.set_input_modality(modality);
        }
    }

    pub(crate) fn set_appearance(&self, appearance: nsh_core::platform::Appearance) {
        if let Some(mut app) = self.call() {
            app.set_appearance(appearance);
        }
    }

    pub(crate) fn set_tokens(&self, tokens: Arc<nsh_core::element::Tokens>) {
        if let Some(mut app) = self.call() {
            app.set_tokens(tokens);
        }
    }

    pub(crate) fn set_theme_tokens(&self, theme: nsh_core::element::ThemeTokens) {
        self.app.borrow_mut().set_theme_tokens(theme);
    }

    pub(crate) fn take_fonts(&self, out: &mut Vec<String>) {
        self.app.borrow_mut().take_fonts(out);
    }

    pub(crate) fn take_network(&self, out: &mut NetworkQueue) {
        self.app.borrow_mut().take_network(&mut out.ops);
    }

    pub(crate) fn fetch_event(&self, id: u32, event: crate::FetchEvent) {
        if let Some(mut app) = self.call() {
            app.fetch_event(id, event);
        }
    }

    pub(crate) fn fetch_refused(&self, id: u32, message: &str, url: &str) {
        if let Some(mut app) = self.call() {
            app.fetch_refused(id, message, url);
        }
    }

    pub(crate) fn collect_garbage(&self) {
        self.app.borrow_mut().collect_garbage();
    }

    /// Does some of what the script would have to stop for soon; `false`:
    /// there is nothing.
    pub(crate) fn work_while_idle(&self) -> bool {
        self.app.borrow_mut().work_while_idle()
    }

    /// Whether a collection freed nodes the core still has.
    pub(crate) fn has_released(&self) -> bool {
        self.app.borrow().has_released()
    }

    pub(crate) fn trim_memory(&self) {
        self.app.borrow_mut().trim_memory();
    }

    /// The times the collector held the app up since the last call, and
    /// the longest (at most).
    pub(crate) fn take_auto_gcs(&self) -> (u32, std::time::Duration) {
        let (count, total, longest) = self.app.borrow().gc_pauses();
        let (told, told_total) = self.pauses.replace((count, total));
        let new = count.saturating_sub(told);
        (new as u32, total.saturating_sub(told_total).min(longest))
    }

    /// Whether what nothing uses any more stays until a collection.
    pub(crate) fn keeps_garbage(&self) -> bool {
        true
    }

    pub(crate) fn heap_usage(&self) -> (u64, u64) {
        self.app.borrow().heap_usage()
    }

    pub(crate) fn heap_bytes(&self) -> u64 {
        self.app.borrow().heap_bytes()
    }

    pub(crate) fn fatal(&self) -> Option<String> {
        self.app.borrow().fatal()
    }

    /// Whether stopping the engine cut the app's code off.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn cut_off(&self) -> bool {
        self.app.borrow().cut_off()
    }

    pub(crate) fn stop(&self, reason: String) {
        self.app.borrow_mut().stop(reason);
    }
}

/// What an extension of an nshs app is compiled from: its package's
/// sources, or a module's text.
fn sources(code: &BundleCode) -> nsh_nshs::extensions::ExtensionCode {
    use nsh_nshs::extensions::ExtensionCode;

    let (bytes, text) = match code {
        BundleCode::Bytecode(bytes) => (&bytes[..], ""),
        BundleCode::Source(text) => (text.as_bytes(), text.as_str()),
        _ => (&[][..], ""),
    };
    ExtensionCode::from_bytes(bytes).unwrap_or_else(|| ExtensionCode::of_source(text))
}

/// The extensions of a run (`nsh/extensions`).
#[cfg(not(target_arch = "wasm32"))]
impl Script {
    pub(crate) fn install_extension_done(
        &self,
        request_id: u64,
        result: Result<crate::updates::RuntimeExtensionInstall, (String, Option<&'static str>)>,
    ) -> bool {
        let mut assets_changed = false;
        let result = result.map(|install| {
            assets_changed = self.extensions.installing(&install);
            let code = match install.bytecode {
                Some(bytes) => BundleCode::Bytecode(bytes),
                None => BundleCode::Source(install.source),
            };
            (install.info, sources(&code))
        });
        if let Some(mut app) = self.call() {
            app.extension_installed(request_id, result);
        }
        assets_changed
    }

    pub(crate) fn on_extension_activated(
        &self,
        id: &str,
    ) -> Option<Arc<crate::updates::ExtensionTrial>> {
        self.extensions.activated(id)
    }

    pub(crate) fn on_extension_restored(&self, id: &str) {
        self.extensions.restored(id);
    }

    pub(crate) fn cancel_extension_trials(&self, id: &str) {
        self.extensions.cancel(id);
    }

    pub(crate) fn finalize_extension_uninstall(&self, id: &str) -> bool {
        self.extensions.uninstalled(id)
    }

    pub(crate) fn uninstall_extension_done(
        &self,
        request_id: u64,
        id: &str,
        result: Result<(), (String, Option<&'static str>)>,
    ) {
        if let Some(mut app) = self.call() {
            app.extension_uninstalled(request_id, id, result);
        }
    }

    pub(crate) fn mark_extension_state(&self, id: &str, state: nsh_core::runtime::ExtensionState) {
        self.extensions.mark(id, state);
        self.app.borrow_mut().set_extension_state(id, state);
    }

    pub(crate) fn set_system_asset_base(&self, base: Option<nsh_core::image::AssetBase>) {
        self.app.borrow_mut().set_asset_base(base);
    }
}
