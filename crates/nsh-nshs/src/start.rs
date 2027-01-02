//! Compiling and starting apps.

use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc, sync::Arc};

use nsh_core::{Op, Prop, platform::Environment};
use nshs::Vm;

use crate::{
    App, Error, OnError, Package, Shared, bridge, calls,
    environment::layout_direction,
    errors, extensions, hot, i18n, limits,
    manifest::Manifest,
    package::{SOURCES_MAGIC, add_native_code, app_info_json},
    resolve, sources, ui_sets, vm,
};

/// What an app starts with ([`App::start_options`]).
#[derive(Default)]
pub struct Options<'a> {
    /// The UI sets served (`nsh/base`): their modules are made from the
    /// registries.
    pub ui_sets: &'a [nsh_core::element::Registry],
    /// What the platform reports.
    pub env: Environment,
    /// The displays (`displays()`).
    pub displays: Vec<nsh_core::desktop::Display>,
    /// The embedding app's channel (`host.call`, `host.post`,
    /// `host.params`; see [`App::host_event`]).
    pub host: Option<Rc<dyn nsh_core::host_channel::HostBridge>>,
    /// What the module functions get of the system (files, the network,
    /// the app's capabilities), but for the VM's own state, which the app
    /// adds.
    pub system: nsh_core::element::System,
    /// What the app may do (`capabilities`).
    pub access: Arc<nsh_core::access::Access>,
    /// The queue of the calls Rust makes of the app's functions.
    pub posts: nsh_core::element::Posts,
    /// Wakes the engine (from any thread).
    pub wake: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Told what the app throws and does not catch, its stack included
    /// (logged without it).
    pub on_error: Option<OnError>,
    /// The tokens the core has at the start (the default theme's, the
    /// embedding app's over them); the app's own theme's when `None`.
    pub tokens: Option<Arc<nsh_core::element::Tokens>>,
    /// How the app's theme file is read, and the embedding app's tokens.
    pub theme: Option<nsh_core::element::ThemeTokens>,
    /// The app's limits (default: [`nsh_core::js::Limits::standalone`]).
    pub limits: Option<nsh_core::js::Limits>,
    /// Set when the engine stops: what the app runs ends.
    pub stop: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// The root surface is inside a page of the embedding app's: the app's
    /// content goes in it, not in a window of its own.
    pub inline_root: bool,
    /// [`App::set_lazy_rows`], from the start.
    pub lazy_rows: bool,
    /// Where the compiled app is kept, and taken from while nothing it was
    /// compiled from changed (`None`: compiled at each start).
    pub code_cache: Option<PathBuf>,
    /// Counts what runs of the modules in this directory
    /// ([`App::coverage`]); only for an app compiled as it starts.
    pub coverage: Option<PathBuf>,
    /// What `appInfo()` reports; `None`: the app's `nsh.json`'s.
    pub app_info: Option<nsh_core::platform::AppInfo>,
    /// The extension packages of this run (`nsh/extensions`).
    pub extensions: extensions::Extensions,
}

impl App {
    /// Compiles and runs the app whose entry module is `path` (its source
    /// `source`; the modules it imports are read from disk), which mounts
    /// its UI.
    pub fn start(path: &str, source: &str) -> Result<App, Error> {
        Self::start_with(path, source, &[], &Environment::default())
    }

    /// [`App::start`] serving UI sets `ui_sets` (`nsh/base`), whose
    /// modules are made from the registries, on a platform reporting `env`.
    pub fn start_with(
        path: &str,
        source: &str,
        ui_sets: &[nsh_core::element::Registry],
        env: &Environment,
    ) -> Result<App, Error> {
        let options = Options {
            ui_sets,
            env: *env,
            ..Options::default()
        };
        Self::start_options(path, source, options)
    }

    /// Compiles the app whose entry module is `path` into `cache`, where
    /// [`Options::code_cache`] finds it, without running it: `Err` with
    /// what does not compile.
    pub fn compile(
        path: &str,
        source: &str,
        ui_sets: &[nsh_core::element::Registry],
        cache: &std::path::Path,
        coverage: Option<&std::path::Path>,
    ) -> Result<(), Error> {
        let options = Options {
            ui_sets,
            ..Options::default()
        };
        let path = &*resolve::unprefixed(path);
        let manifest = Manifest::covered(path, coverage);
        if manifest.extensions {
            let cache = Some(cache.to_owned());
            let builder = hot::Builder::released(path, ui_sets, cache)
                .with_entry(source)
                .with_coverage(coverage);
            return builder.built().map(drop);
        }
        let (mut vm, _) = Self::vm(options, &manifest, None, true)?;
        vm.compile_cached(path, source, cache, &manifest.cache_options())
            .map(drop)
            .map_err(|e| Error(e.to_string()))
    }

    /// Compiles the app whose entry module is `path` to run with
    /// `ui_sets`, whole: with what its directory has that it needs
    /// ([`App::start_package`]). `cache`: as [`Options::code_cache`].
    pub fn package(
        path: &str,
        source: &str,
        ui_sets: &[nsh_core::element::Registry],
        cache: Option<&std::path::Path>,
    ) -> Result<Package, Error> {
        let path = &*resolve::unprefixed(path);
        let manifest = Manifest::read(path);
        if manifest.extensions {
            let cache = cache.map(std::path::Path::to_path_buf);
            let builder = hot::Builder::released(path, ui_sets, cache).with_entry(source);
            return builder.built().map(|(package, _)| package);
        }
        let options = Options {
            ui_sets,
            ..Options::default()
        };
        let (mut vm, _) = Self::vm(options, &manifest, None, true)?;
        let module = match cache {
            Some(dir) => vm
                .compile_cached(path, source, dir, &manifest.cache_options())
                .map(|(module, _)| module),
            None => vm.compile(path, source),
        }
        .and_then(|mut module| {
            add_native_code(&vm, &mut module);
            module.to_bytes()
        })
        .map_err(|e| Error(e.to_string()))?;
        Ok(Package {
            path: path.to_owned(),
            manifest,
            without: Vec::new(),
            module: module.into(),
            state: None,
        })
    }

    /// Compiles the app whose entry module is `path` for its update over the
    /// air (`nsh publish`), as the release `info`: its package, and its
    /// sources ([`Package::from_sources`]), which an app with another version
    /// of nshs compiles.
    pub fn publish(
        path: &str,
        source: &str,
        ui_sets: &[nsh_core::element::Registry],
        info: Option<&nsh_core::platform::AppInfo>,
    ) -> Result<(Package, String), Error> {
        let builder = hot::Builder::released(path, ui_sets, None).with_entry(source);
        let (mut package, builder) = builder.built()?;
        if let Some(info) = info {
            package = package.with_app_info(info);
        }
        let sources = serde_json::to_string(&(&package.path, &package.manifest))
            .ok()
            .zip(String::from_utf8(builder.sources()).ok())
            .map(|(head, state)| format!("{SOURCES_MAGIC}{head}\n{state}"))
            .ok_or_else(|| Error("the app's sources cannot be written".into()))?;
        Ok((package, sources))
    }

    /// Runs an app compiled before ([`App::package`]), whose files are not
    /// needed any more. The package must be one this program trusts, as
    /// code is.
    pub fn start_package(package: &Package, options: Options<'_>) -> Result<App, Error> {
        let cache = options.code_cache.clone();
        let info = package.manifest.app_info.clone();
        let builder = hot::Builder::of(package, options.ui_sets, cache);
        if package.module.is_empty()
            && let Some(builder) = builder
        {
            let (mut package, builder) = builder.again()?;
            package.manifest.app_info = info;
            return Self::start_built(&package, Some(builder), options);
        }
        Self::start_built(package, builder, options)
    }

    /// [`App::start_package`] of a package `builder` made, which extensions
    /// can be added to.
    fn start_built(
        package: &Package,
        builder: Option<hot::Builder>,
        mut options: Options<'_>,
    ) -> Result<App, Error> {
        let tokens = options.tokens.take();
        let extensions = std::mem::take(&mut options.extensions);
        let (mut vm, shared) = Self::vm(options, &package.manifest, None, false)?;
        Self::ready(&shared, &package.manifest, tokens);
        {
            let mut s = shared.borrow_mut();
            s.extensions = extensions::Running::new(extensions, builder);
            // (Early: the app soon activates them.)
            let wake = s.wake.clone();
            s.extensions.begin(wake);
        }
        shared.borrow().budget.begin_load();
        vm.load_bytes_without(package.module.clone(), &package.without)
            .map_err(|e| Error(e.to_string()))?;
        App::new(vm, shared).started()
    }

    /// The app, whose modules ran, once what they queued did.
    fn started(mut self) -> Result<App, Error> {
        match self.first_jobs() {
            Ok(()) => Ok(self),
            Err(e) => Err(Error(e.to_string())),
        }
    }

    /// Runs what the app's modules queued; `Err` with what one that waited
    /// (a top-level `await`) ended with.
    pub(crate) fn first_jobs(&mut self) -> Result<(), nshs::Error> {
        while let Err(e) = self.vm.run_jobs() {
            if e.is_interrupt() || errors::of_module(&e) {
                return Err(e);
            }
            errors::failed(&self.shared, false, &e.to_string());
        }
        self.run_microtasks();
        Ok(())
    }

    /// Goes on with `package`, the app compiled again ([`hot`]) while this
    /// one runs: its new modules run, and take over what the versions before
    /// had. `false`: the app must be started again with it, which this one
    /// goes on until then. `Err` with what a module threw: the app keeps
    /// what ran.
    pub fn replace(&mut self, package: &Package) -> Result<bool, Error> {
        let extended = match self.with_extensions(package) {
            Ok(extended) => extended,
            Err(e) => {
                log::warn!("the app starts again: {e}");
                return Ok(false);
            }
        };
        let package = extended.as_ref().unwrap_or(package);
        let budget = self.shared.borrow().budget.clone();
        budget.begin_load();
        // The input being typed in keeps the focus (the core's
        // `hot_focus.rs`).
        self.shared.borrow_mut().ops.push(Op::HotUpdate);
        let replaced = (self.vm).replace_bytes(package.module.clone(), &package.without);
        match replaced.and_then(|()| self.first_jobs()) {
            Ok(()) => Ok(true),
            Err(nshs::Error::State(why) | nshs::Error::Binary(why)) => {
                log::warn!("the app starts again: {why}");
                Ok(false)
            }
            Err(e) => {
                let end = self.shared.borrow_mut().hot_failed.take();
                if let Some(end) = end {
                    let result = end.call(&mut self.vm, ());
                    self.shared.borrow_mut().hot_failed = Some(end);
                    self.settle(result);
                }
                Err(Error(e.to_string()))
            }
        }
    }

    /// [`App::start`] with `options`.
    pub fn start_options(path: &str, source: &str, mut options: Options<'_>) -> Result<App, Error> {
        let coverage = options.coverage.take();
        let path = &*resolve::unprefixed(path);
        let manifest = Manifest::covered(path, coverage.as_deref());
        if manifest.extensions || options.extensions.any() {
            let cache = options.code_cache.clone();
            let builder = hot::Builder::released(path, options.ui_sets, cache)
                .with_entry(source)
                .with_coverage(coverage.as_deref());
            let (package, builder) = builder.built()?;
            return Self::start_built(&package, Some(builder), options);
        }
        let tokens = options.tokens.take();
        let code_cache = (options.code_cache.take()).map(|dir| (dir, manifest.cache_options()));
        let extensions = std::mem::take(&mut options.extensions);
        let (vm, shared) = Self::vm(options, &manifest, None, true)?;
        Self::ready(&shared, &manifest, tokens);
        shared.borrow_mut().extensions = extensions::Running::new(extensions, None);
        Self::run(path, source, vm, shared, code_cache)
    }

    /// The VM of an app with `options`: with the host functions, and if it
    /// `compiles`, the runtime's modules and the UI sets'.
    pub(crate) fn vm(
        options: Options<'_>,
        manifest: &Manifest,
        hot: Option<&hot::Sources>,
        compiles: bool,
    ) -> Result<(Vm, Rc<RefCell<Shared>>), Error> {
        // The UI sets and the runtime's modules written in Rust that
        // `nsh-nshs` serves from their registries (`fs/promises`, ...).
        let mut sets: Vec<&nsh_core::element::Registry> = options.ui_sets.iter().collect();
        sets.extend(nsh_core::runtime::registries().iter().filter(|r| {
            r.specifier()
                .is_some_and(|s| sources::RUNTIME_MODULES.contains(&s))
        }));
        let ui_sets = &sets[..];
        let mut functions = HashMap::new();
        let mut classes = HashMap::new();
        for set in ui_sets.iter().flat_map(|r| r.sets()) {
            for m in set.module_specs() {
                for f in &m.functions {
                    functions
                        .entry(m.name.to_owned())
                        .or_insert_with(HashMap::new)
                        .insert((f.name.to_owned(), f.setter), f.call);
                }
            }
            for c in set.class_specs() {
                classes.insert(ui_sets::class_key(set, c.name), c.def);
            }
        }
        let fakes = (options.host.as_ref())
            .map(|host| calls::fakes(&**host, ui_sets))
            .unwrap_or_default();
        let limits = (options.limits).unwrap_or_else(nsh_core::js::Limits::standalone);
        let shared = Rc::new(RefCell::new(Shared {
            specs: Rc::new(ui_sets::Specs::new(ui_sets)),
            env: options.env,
            host: options.host,
            access: options.access,
            wake: options.wake,
            on_error: options.on_error,
            theme: options.theme.unwrap_or_default(),
            built_theme: None,
            max_canvas_ops: limits.max_canvas_ops,
            lazy_rows: options.lazy_rows,
            budget: Rc::new(limits::Budget::new(limits, options.stop)),
            brought: Vec::new(),
            functions,
            fakes,
            classes,
            ..Shared::default()
        }));
        shared.borrow_mut().bridge = bridge::Bridge::new(&shared, options.system, options.posts);
        {
            let mut s = shared.borrow_mut();
            s.app_info = (options.app_info.as_ref()).map_or(String::new(), app_info_json);
            s.desktop.displays = options.displays;
            s.desktop.inline_root = options.inline_root;
        }
        let mut vm = vm::new(&shared, manifest)?;
        if compiles {
            sources::add(&mut vm, manifest, hot, |known| {
                ui_sets::modules(ui_sets, known)
            })?;
        }
        Ok((vm, shared))
    }

    /// Gives the app what it brings: its theme (`token()` reads it at once,
    /// the core once this op reaches it), its languages.
    fn ready(
        shared: &Rc<RefCell<Shared>>,
        manifest: &Manifest,
        tokens: Option<Arc<nsh_core::element::Tokens>>,
    ) {
        {
            let mut s = shared.borrow_mut();
            // The app's theme's, the embedding app's over them; without
            // one, the core's.
            s.tokens = Some(match &manifest.theme {
                Some(json) => Arc::new((s.theme.of(json)).unwrap_or_else(|| manifest.tokens())),
                None => tokens.unwrap_or_else(|| Arc::new(manifest.tokens())),
            });
            if s.app_info.is_empty() {
                s.app_info = manifest.app_info.clone();
            }
            s.appearance = manifest.appearance();
            if s.appearance != nsh_core::platform::Appearance::System {
                let appearance = s.appearance;
                s.ops.push(Op::SetProp {
                    id: nsh_core::ROOT_ID,
                    prop: Prop::Appearance(appearance),
                });
            }
            let rtl = s.env.rtl;
            s.ops.push(layout_direction(rtl));
            if let Some(setting) = manifest.status_bar() {
                s.ops.push(Op::Command {
                    id: nsh_core::ROOT_ID,
                    command: nsh_core::Command::SetStatusBar(setting),
                });
            }
            if let Some(json) = &manifest.tailwind {
                s.ops.push(Op::SetProp {
                    id: nsh_core::ROOT_ID,
                    prop: Prop::TailwindTheme(json.as_str().into()),
                });
            }
            if let Some(theme) = &manifest.theme {
                s.built_theme = Some(theme.clone());
                s.ops.push(Op::SetProp {
                    id: nsh_core::ROOT_ID,
                    prop: nsh_core::Prop::UiTheme(theme.clone().into()),
                });
            }
        }
        if let Some(json) = &manifest.i18n {
            i18n::setup(shared, json);
        }
    }

    /// Compiles and runs app `path` in `vm`.
    fn run(
        path: &str,
        source: &str,
        mut vm: Vm,
        shared: Rc<RefCell<Shared>>,
        code_cache: Option<(PathBuf, String)>,
    ) -> Result<App, Error> {
        let started = std::time::Instant::now();
        // Compiled once for each version of the app.
        let (module, cached) = match &code_cache {
            Some((dir, options)) => vm.compile_cached(path, source, dir, options),
            None => vm.compile(path, source).map(|module| (module, false)),
        }
        .map_err(|e| Error(e.to_string()))?;
        let compiled = started.elapsed();
        vm.forget_sources();
        // (The budget is the app's code's, not the compiler's.)
        shared.borrow().budget.begin_load();
        vm.load_compiled(&module)
            .map_err(|e| Error(e.to_string()))?;
        let t = vm.load_timings();
        log::info!(
            "{path} started in {:.1?}: {} {compiled:.1?}, native code {:.1?}, top level {:.1?}",
            started.elapsed(),
            if cached { "from the cache" } else { "compile" },
            t.jit,
            t.init
        );
        App::new(vm, shared).started()
    }
}
