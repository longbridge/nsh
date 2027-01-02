use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::Context as _;
use nsh_bundler::{AppInfo, BundleError, BundleOptions};

use crate::ui;

/// A failed build, formatted for terminals and for device error screens.
#[derive(Debug)]
pub(crate) struct BuildError {
    pub(crate) colored: String,
    pub(crate) plain: String,
}

impl BuildError {
    /// A build that failed before bundling (a manifest it cannot read).
    pub(crate) fn other(err: anyhow::Error) -> Self {
        let message = format!("{err:#}");
        Self {
            colored: message.clone(),
            plain: message,
        }
    }
}

impl From<BundleError> for BuildError {
    fn from(err: BundleError) -> Self {
        Self {
            colored: err.colored,
            plain: err.plain,
        }
    }
}

impl From<nsh_js::JsError> for BuildError {
    fn from(err: nsh_js::JsError) -> Self {
        Self {
            colored: err.message.clone(),
            plain: err.message,
        }
    }
}

/// A compiled app, in memory.
pub(crate) struct Built {
    /// The bundle as JS source.
    pub(crate) code: String,
    /// The bundle as QuickJS bytecode.
    pub(crate) bytecode: Vec<u8>,
    /// Source map of `code`.
    pub(crate) source_map: Option<String>,
    /// Shared and lazy chunks for a split build ([`compile_split`]).
    pub(crate) chunks: Vec<BuiltChunk>,
    /// Static chunks required by the entry, including transitive imports.
    pub(crate) entry_imports: Vec<String>,
    /// The files the app ships: those it imports and those its UI sets'
    /// crates ship ([`crate_assets`]).
    pub(crate) assets: Vec<Asset>,
    /// The directory its imported assets are named from
    /// (`nsh_bundler::Bundle::asset_root`), where the dev server finds the
    /// media files a literal `asset:/` URL names; `None` for a Rust app.
    pub(crate) asset_root: Option<PathBuf>,
    /// Files of the last build, including shared sources outside the app.
    pub(crate) watch_files: Vec<PathBuf>,
    /// What the app declares it may reach (`nsh.json` `capabilities`).
    pub(crate) capabilities: Option<nsh_core::access::Capabilities>,
    /// Checked URL claims, including fileTypes-derived claims, from the bundler.
    pub(crate) url_schemes: Vec<String>,
    /// The UI sets it imports, by specifier ([`imported_sets`]).
    pub(crate) ui_sets: Vec<String>,
    /// What its code uses of the native modules, by export
    /// (`nsh_bundler::Bundle::native_use`); `None` when unknown (a Rust
    /// app's, a development build's).
    pub(crate) native_use: Option<nsh_bundler::NativeUse>,
    /// What the entry chunk's own code uses of them
    /// (`nsh_bundler::Bundle::entry_native_use`); `None` when unknown, and
    /// then the chunks' are not used either: everything is the entry's.
    pub(crate) entry_native_use: Option<nsh_bundler::NativeUse>,
    /// How long bundling and compiling took (a development build's: bundling, [`compile_hot`]).
    pub(crate) elapsed: Duration,
    /// A Rust app (`nsh.json` `"root"`, [`rust_root`]): no bundle, its
    /// runners mount its root.
    pub(crate) rust_root: bool,
}

/// What a Rust app (`nsh.json` `"root"`) ships besides its runner: the
/// files its crates register (no bundle: the runner mounts the root).
pub(crate) fn rust_root() -> Built {
    Built {
        code: String::new(),
        bytecode: Vec::new(),
        source_map: None,
        chunks: Vec::new(),
        entry_imports: Vec::new(),
        assets: sort_assets(crate_assets()),
        asset_root: None,
        watch_files: Vec::new(),
        capabilities: None,
        url_schemes: Vec::new(),
        ui_sets: Vec::new(),
        native_use: None,
        entry_native_use: None,
        elapsed: Duration::ZERO,
        rust_root: true,
    }
}

/// A chunk of a split build: app code `import()` loads on demand.
pub(crate) struct BuiltChunk {
    /// Its id (`Screen.js`): the name the app's code imports it by, stable
    /// while the app's modules keep their names. Packagers map it to the
    /// chunk's file or URL.
    pub(crate) id: String,
    /// The chunk as JS source (an ES module).
    pub(crate) code: String,
    /// The chunk as QuickJS bytecode.
    pub(crate) bytecode: Vec<u8>,
    /// Source map of `code`.
    pub(crate) source_map: Option<String>,
    /// What its own code uses of the native modules
    /// (`nsh_bundler::Bundle::chunk_native_use`); `None` when unknown.
    pub(crate) native_use: Option<nsh_bundler::NativeUse>,
}

/// A file an app ships.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Asset {
    /// Its path among the app's assets (`asset:/<path>`), `/`-separated.
    pub(crate) path: String,
    /// The file.
    pub(crate) source: PathBuf,
    /// The targets it is for; none: every target
    /// (`Registry::assets_for`).
    pub(crate) targets: Vec<nsh_core::platform::Os>,
}

/// The files the UI sets' crates ship (`Registry::assets`), published
/// under `@<package>/`.
pub(crate) fn crate_assets() -> impl Iterator<Item = Asset> {
    let assets: Vec<Asset> = crate::ui_sets()
        .iter()
        .flat_map(|set| &set.assets)
        .map(|file| Asset {
            path: file.path.clone(),
            source: PathBuf::from(&file.source),
            targets: file.targets.clone(),
        })
        .collect();
    assets.into_iter()
}

/// The files the UI sets' crates ship for `target`
/// (`Registry::assets`, `Registry::assets_for`).
pub(crate) fn crate_assets_for(target: nsh_core::platform::Os) -> Vec<Asset> {
    rust_root().assets_for(Some(target)).cloned().collect()
}

fn sort_assets(assets: impl IntoIterator<Item = Asset>) -> Vec<Asset> {
    let mut assets: Vec<Asset> = assets.into_iter().collect();
    assets.sort_by(|a, b| a.path.cmp(&b.path));
    assets.dedup_by(|a, b| a.path == b.path && a.targets == b.targets);
    assets
}

/// The native modules of `natives` that are UI sets (`nsh/base`, an
/// app's own): what a host must serve besides nsh's own modules, which
/// every host has.
fn imported_sets(natives: &[String]) -> Vec<String> {
    natives
        .iter()
        .filter(|spec| crate::ui_sets().iter().any(|set| set.specifier == **spec))
        .cloned()
        .collect()
}

/// The app's assets: `imported` (relative to the app's directory `root`,
/// the bundle's `asset_root`, or an nshm's) and the UI sets'
/// ([`crate_assets`]).
fn assets(root: &Path, imported: &[PathBuf]) -> Result<Vec<Asset>, BuildError> {
    let imported: Vec<Asset> = nsh_bundler::internal::asset_sources(root, imported)
        .into_iter()
        .map(|(path, source)| Asset {
            path,
            source,
            targets: Vec::new(),
        })
        .collect();
    let crates: Vec<Asset> = crate_assets().collect();
    check_names(&imported, &crates)?;
    Ok(sort_assets(imported.into_iter().chain(crates)))
}

/// Refuses a build in which the TSX of an nshm and its crate ship two files
/// under one name (`@<package>/…`): one would show in place of the other.
fn check_names(imported: &[Asset], crates: &[Asset]) -> Result<(), BuildError> {
    for a in imported.iter().filter(|a| a.path.starts_with('@')) {
        let Some(b) = crates.iter().find(|b| b.path == a.path) else {
            continue;
        };
        let real = |asset: &Asset| {
            dunce::canonicalize(&asset.source).unwrap_or_else(|_| asset.source.clone())
        };
        if real(a) != real(b) {
            return Err(BuildError::other(anyhow::anyhow!(
                "two files ship as `asset:/{}`: {} and {}; rename one",
                a.path,
                a.source.display(),
                b.source.display()
            )));
        }
    }
    Ok(())
}

impl Built {
    /// The files the package for `target` ships: the app's own, and the
    /// crates' of every target or of `target` ([`Registry::assets_for`]).
    /// No `target`: all of them.
    ///
    /// [`Registry::assets_for`]: nsh_core::element::Registry::assets_for
    pub(crate) fn assets_for(
        &self,
        target: Option<nsh_core::platform::Os>,
    ) -> impl Iterator<Item = &Asset> {
        let mut seen = std::collections::HashSet::new();
        self.assets.iter().filter(move |asset| {
            (asset.targets.is_empty()
                || target.is_none_or(|target| asset.targets.contains(&target)))
                && seen.insert(asset.path.as_str())
        })
    }

    /// `capabilities.json` (written next to the bundle), when the app
    /// declares capabilities.
    pub(crate) fn capabilities_json(&self) -> Option<String> {
        self.capabilities.as_ref().map(|c| c.to_json().to_string())
    }

    /// `(3.2 KB js<, 9.8 KB bytecode><, 2 chunks><more>, 21ms)`, dimmed.
    pub(crate) fn summary(&self, more: &str) -> String {
        summary(
            self.code.len(),
            self.bytecode.len(),
            self.chunks.len(),
            more,
            self.elapsed,
        )
    }
}

/// [`Built::summary`] of a build of `code` bytes of JS, `bytecode` bytes of
/// bytecode (0: none) and `chunks` chunks that took `elapsed`.
pub(crate) fn summary(
    code: usize,
    bytecode: usize,
    chunks: usize,
    more: &str,
    elapsed: Duration,
) -> String {
    let bytecode = if bytecode == 0 {
        String::new()
    } else {
        format!(", {} bytecode", ui::bytes(bytecode))
    };
    let chunks = match chunks {
        0 => String::new(),
        1 => ", 1 chunk".to_owned(),
        n => format!(", {n} chunks"),
    };
    ui::dim(format!(
        "({} js{bytecode}{chunks}{more}, {})",
        ui::bytes(code),
        ui::duration(elapsed)
    ))
}

impl BuildError {
    /// The error for a command that ends with it.
    pub(crate) fn into_error(self, entry: &Path) -> anyhow::Error {
        ui::failure(format!("building {} failed", ui::path(entry)), self.colored)
    }
}

/// Bundles `entry` and compiles it to bytecode: one bundle, holding what
/// `import()` loads too (native packages).
pub(crate) fn compile(entry: &Path, release: bool) -> Result<Built, BuildError> {
    compile_with_id(entry, release, None)
}

/// [`compile`] with a platform's ID for `appInfo()`.
pub(crate) fn compile_with_id(
    entry: &Path,
    release: bool,
    id: Option<&str>,
) -> Result<Built, BuildError> {
    let mut info = AppInfo::default();
    if let Some(id) = id {
        info.id = Some(id.to_owned());
    }
    compile_with(entry, release, false, false, release.into(), info)
}

/// [`compile`] in release mode for a package of `config`'s app (`split`:
/// as [`compile_split`] does, for web apps), giving it `config`'s version
/// and build number (`--version`, `--build`). Web packages execute JS source
/// natively in the browser and skip unused QuickJS bytecode compilation;
/// native packages and `nsh build --split` keep it. A native package's
/// has its line tables: the errors the app logs have positions, which the
/// source map `nsh package` writes next to it maps (`nsh symbolicate`).
pub(crate) fn compile_package(
    entry: &Path,
    split: bool,
    config: &crate::package::AppConfig,
) -> Result<Built, BuildError> {
    compile_with(
        entry,
        true,
        split,
        split,
        nsh_js::Strip::Source,
        app_info(entry, config),
    )
}

/// [`compile`], with what `import()` loads split into chunks
/// ([`Built::chunks`]) loaded on demand (web apps).
pub(crate) fn compile_split(entry: &Path, release: bool) -> Result<Built, BuildError> {
    compile_with(
        entry,
        release,
        true,
        false,
        release.into(),
        AppInfo::default(),
    )
}

/// [`compile`] in release mode (minified), with the bytecode stripped as
/// `strip` says (signed packages keep their line tables by default), giving
/// the app `config`'s version and build number.
pub(crate) fn compile_release(
    entry: &Path,
    strip: nsh_js::Strip,
    config: &crate::package::AppConfig,
) -> Result<Built, BuildError> {
    compile_with(entry, true, false, false, strip, app_info(entry, config))
}

/// What the app of `entry` uses of the native modules
/// (`nsh_bundler::Bundle::native_use`), from a release bundle that is not
/// compiled to bytecode: `nsh check` reads it.
pub(crate) fn native_use(entry: &Path) -> Result<nsh_bundler::NativeUse, BuildError> {
    let bundle = nsh_bundler::bundle(&BundleOptions {
        entry: entry.to_path_buf(),
        minify: false,
        development: false,
        split: false,
        ui_sets: crate::ui_sets().to_vec(),
        app: AppInfo::default(),
        asset_root_from: None,
        validate_output: false,
        translations_apart: false,
        extension: None,
        checker: crate::nshs::checker(),
    })?;
    Ok(bundle.native_use)
}

/// The identity a package of `config`'s app carries (after `--id`,
/// `--name`, `--version` and `--build`, with the defaults the package
/// writers use: [`crate::package::name_and_id`], `1.0.0`, build `1`), so
/// `appInfo()` reports what the package says it is.
pub(crate) fn app_info(entry: &Path, config: &crate::package::AppConfig) -> AppInfo {
    let (name, id) = crate::package::name_and_id(entry, config);
    let mut info = AppInfo::default();
    info.id = Some(id);
    info.name = Some(name);
    info.version = Some(config.version.clone().unwrap_or_else(|| "1.0.0".to_owned()));
    info.build = Some(u64::from(config.build.unwrap_or(1)));
    info
}

fn compile_with(
    entry: &Path,
    release: bool,
    split: bool,
    skip_bytecode: bool,
    strip: nsh_js::Strip,
    app: AppInfo,
) -> Result<Built, BuildError> {
    let start = Instant::now();
    let translations_apart =
        skip_bytecode && crate::web::translations_apart(entry).map_err(BuildError::other)?;
    let options = BundleOptions {
        entry: entry.to_path_buf(),
        minify: release,
        development: !release,
        split,
        ui_sets: crate::ui_sets().to_vec(),
        app,
        asset_root_from: None,
        validate_output: skip_bytecode,
        translations_apart,
        extension: None,
        checker: crate::nshs::checker(),
    };
    // (An app on nshs ships nshs's code: this build tells what that uses.)
    let mut bundle = if crate::nshs::packages_apps() {
        nsh_bundler::bundle_for_nshs(&options)?
    } else {
        nsh_bundler::bundle(&options)?
    };
    let mut chunk_native_use = std::mem::take(&mut bundle.chunk_native_use);
    // Web packages execute JS source natively in the browser and never ship QuickJS bytecode.
    let (bytecode, chunks) = if skip_bytecode {
        let chunks = bundle
            .chunks
            .into_iter()
            .map(|c| BuiltChunk {
                native_use: chunk_native_use.remove(&c.id),
                id: c.id,
                code: c.code,
                bytecode: Vec::new(),
                source_map: c.source_map,
            })
            .collect();
        (Vec::new(), chunks)
    } else {
        let sources: Vec<(&str, &str)> =
            std::iter::once((nsh_js::BUNDLE_NAME, bundle.code.as_str()))
                .chain(
                    bundle
                        .chunks
                        .iter()
                        .map(|c| (c.id.as_str(), c.code.as_str())),
                )
                .collect();
        let mut compiled =
            nsh_js::compile_chunk_bytecode(&bundle.code, &sources, strip, &crate::ui_sets())?
                .into_iter();
        let bytecode = compiled.next().expect("entry bytecode");
        let chunks = bundle
            .chunks
            .into_iter()
            .zip(compiled)
            .map(|(c, bytecode)| BuiltChunk {
                native_use: chunk_native_use.remove(&c.id),
                id: c.id,
                code: c.code,
                bytecode,
                source_map: c.source_map,
            })
            .collect();
        (bytecode, chunks)
    };
    let shipped = assets(&bundle.asset_root, &bundle.assets)?;
    Ok(Built {
        code: bundle.code,
        bytecode,
        source_map: bundle.source_map,
        chunks,
        entry_imports: bundle.entry_imports,
        assets: shipped,
        asset_root: Some(bundle.asset_root),
        watch_files: bundle.watch_files,
        capabilities: bundle.capabilities,
        url_schemes: bundle.links.schemes().to_vec(),
        ui_sets: imported_sets(&bundle.natives),
        native_use: Some(bundle.native_use),
        entry_native_use: Some(bundle.entry_native_use),
        elapsed: start.elapsed(),
        rust_root: false,
    })
}

/// Bundles `entry` for development with hot module replacement: the whole
/// app as one script plus the modules, to compute later updates. Its
/// `bytecode` is empty: the dev server sends the update first and compiles
/// the script with [`hot_bytecode`] after (`nsh_dev::DevServer::publish_hot`).
#[cfg(test)]
pub(crate) fn compile_hot(entry: &Path) -> Result<(Built, nsh_bundler::HotBundle), BuildError> {
    let start = Instant::now();
    let hot = nsh_bundler::bundle_hot(entry, &crate::ui_sets())?;
    let (code, source_map) = hot.script();
    let built = hot_built(&hot, code, source_map, start.elapsed())?;
    Ok((built, hot))
}

/// Assembles [`Built`] metadata around a [`nsh_bundler::HotBundle`] and its
/// already-joined script (allowing callers to skip `HotBundle::script()` when
/// an incremental rebuild produced [`nsh_bundler::HotPatch::Unchanged`]).
pub(crate) fn hot_built(
    hot: &nsh_bundler::HotBundle,
    code: String,
    source_map: Option<String>,
    elapsed: Duration,
) -> Result<Built, BuildError> {
    Ok(Built {
        code,
        bytecode: Vec::new(),
        source_map,
        chunks: Vec::new(),
        entry_imports: Vec::new(),
        assets: assets(&hot.asset_root, &hot.assets)?,
        asset_root: Some(hot.asset_root.clone()),
        watch_files: hot.watch_files.clone(),
        capabilities: hot.capabilities.clone(),
        url_schemes: hot.links.schemes().to_vec(),
        ui_sets: imported_sets(hot.natives()),
        native_use: None,
        entry_native_use: None,
        elapsed,
        rust_root: false,
    })
}

/// The QuickJS bytecode of a development script ([`compile_hot`]'s `code`):
/// its functions' source text left out, their lines kept for stack traces.
pub(crate) fn hot_bytecode(code: &str) -> Result<Vec<u8>, BuildError> {
    Ok(nsh_js::compile_bytecode_with(
        code,
        nsh_js::Strip::Source,
        &crate::ui_sets(),
    )?)
}

/// Bundles `entry` into `out/bundle.js`, `out/bundle.js.map` and
/// `out/bundle.nshc`; `split`: with each chunk next to them
/// (`Screen.js`, `Screen.js.map`, `Screen.nshc`).
/// A Rust app (`nsh.json` `"root"`, its crates built before this command
/// line ran) writes only `app.json` and its crates' assets: its runners
/// mount the root.
pub(crate) fn build(entry: &Path, out: &Path, release: bool, split: bool) -> anyhow::Result<()> {
    let compile = if split { compile_split } else { compile };
    let built = if crate::rust_app::is_root(entry) {
        rust_root()
    } else {
        compile(entry, release).map_err(|e| e.into_error(entry))?
    };
    fs::create_dir_all(out).with_context(|| format!("create {}", out.display()))?;
    let map = built.source_map.as_deref().unwrap_or_default();
    let mut files = vec![
        ("bundle.js".to_owned(), built.code.as_bytes()),
        ("bundle.js.map".to_owned(), map.as_bytes()),
        ("bundle.nshc".to_owned(), &built.bytecode[..]),
    ];
    if built.rust_root {
        // No bundle; one left from a TSX entry would not be this app.
        for (name, _) in files.drain(..) {
            crate::output_dir::remove_file(out, &out.join(name))?;
        }
    }
    for chunk in &built.chunks {
        let stem = chunk.id.strip_suffix(".js").unwrap_or(&chunk.id);
        let map = chunk.source_map.as_deref().unwrap_or_default();
        files.push((chunk.id.clone(), chunk.code.as_bytes()));
        files.push((format!("{}.map", chunk.id), map.as_bytes()));
        files.push((format!("{stem}.nshc"), &chunk.bytecode[..]));
    }
    for (name, bytes) in files {
        crate::output_dir::write(out, &out.join(name), bytes)?;
    }
    // The app's id, which names where it keeps its data, and the links and
    // file types it claims (`Bundle::read`): those of the `nsh.json` the
    // bundle is built with, whose id `appInfo()` reports, also for another
    // module of the app's built as the entry. The main window and lifecycle
    // options are the entry's own, as the bundle reads them
    // (`nsh_bundler::Bundle::main_window`).
    let app = out.join("app.json");
    let canonical = dunce::canonicalize(entry)?;
    let dir = crate::package::bundle_config_dir(&canonical);
    let config = crate::package::read_config_in(&dir)?;
    let (_, id) = crate::package::name_and_id_in(&dir, &config);
    let own_dir = nsh_bundler::app_dir::config_dir_of(&canonical);
    let own = match own_dir == dir {
        true => None,
        false => Some(crate::package::read_config_in(&own_dir)?),
    };
    let own = own.as_ref().unwrap_or(&config);
    let links = config.app_links();
    crate::output_dir::write(
        out,
        &app,
        crate::package::app_json(
            {
                let mut info = serde_json::json!({ "id": id });
                config.add_file_types_to_app_json(&mut info);
                config.add_data_dir_to_app_json(&mut info);
                if let Some(application) = &own.application {
                    info["application"] = application.clone();
                }
                info
            },
            &links,
            own.window.as_ref(),
        ),
    )?;
    let declared = out.join("capabilities.json");
    match built.capabilities_json() {
        Some(json) => crate::output_dir::write(out, &declared, json)?,
        None => crate::output_dir::remove_file(out, &declared)?,
    }
    // Assets keep their paths: `asset:/img/a.png` -> `out/assets/img/a.png`.
    for asset in &built.assets {
        let dest = out.join("assets").join(&asset.path);
        crate::output_dir::copy(&asset.source, out, &dest)
            .with_context(|| format!("copy {}", asset.path))?;
    }
    let assets = match built.assets.len() {
        0 => String::new(),
        1 => ", 1 asset".to_owned(),
        n => format!(", {n} assets"),
    };
    if built.rust_root {
        ui::done(format!(
            "built the Rust app {} into {} {}",
            ui::path(entry),
            ui::path(out),
            ui::dim(format!("(no bundle: its runners mount the root{assets})"))
        ));
    } else {
        ui::done(format!(
            "built {}{} into {} {}",
            ui::path(entry),
            crate::nshs::built_note(),
            ui::path(out),
            built.summary(&assets)
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    /// A file an nshm's TSX imports and one its crate ships (`assets!()`, for
    /// every target or some) never stand in for each other.
    #[test]
    fn an_nshms_tsx_and_crate_ship_one_file_a_name() {
        let asset = |path: &str, source: &str, targets: &[nsh_core::platform::Os]| super::Asset {
            path: path.into(),
            source: source.into(),
            targets: targets.to_vec(),
        };
        let tsx = [asset("@acme-ui/logo.png", "/ui/logo.png", &[])];
        for targets in [&[][..], &[nsh_core::platform::Os::Web]] {
            let crates = [asset("@acme-ui/logo.png", "/ui/assets/logo.png", targets)];
            let error = super::check_names(&tsx, &crates).unwrap_err().plain;
            assert!(error.contains("`asset:/@acme-ui/logo.png`"), "{error}");
        }
        let others = [
            asset("@acme-ui/logo.png", "/ui/logo.png", &[]),
            asset("@acme-ui/mark.png", "/ui/assets/mark.png", &[]),
        ];
        assert!(super::check_names(&tsx, &others).is_ok());
    }

    /// Separates development bundling, hot-script assembly and QuickJS compilation
    /// (which the hot update no longer waits for).
    /// Run with `cargo test -p nsh-cli bench_dev_startup -- --ignored --nocapture`.
    #[test]
    #[ignore = "startup measurement on the counter and gallery"]
    fn bench_dev_startup() {
        use std::time::Instant;

        let sets = crate::ui_sets();
        for app in ["counter", "gallery"] {
            let entry = PathBuf::from(format!("../../examples/{app}/App.tsx"));
            for run in 0..3 {
                let start = Instant::now();
                let hot = nsh_bundler::bundle_hot(&entry, &sets).unwrap();
                let bundled = start.elapsed();
                let start = Instant::now();
                let (code, _) = hot.script();
                let assembled = start.elapsed();
                let start = Instant::now();
                let bytecode = super::hot_bytecode(&code).unwrap();
                let compiled = start.elapsed();
                assert!(!bytecode.is_empty());
                // A rebuild of the same script keeps its bytecode
                // (`DevServer::publish_hot`): the comparison it costs instead.
                let again = code.clone();
                let start = Instant::now();
                assert!(std::hint::black_box(again.as_bytes()) == code.as_bytes());
                let compared = start.elapsed();
                // What keeping the functions' source text would cost.
                let unstripped = nsh_js::compile_bytecode_with(&code, false, &sets).unwrap();
                eprintln!(
                    "{app} run {run}: bundle {bundled:?}, script {assembled:?}, bytecode {compiled:?} (the update goes out after {:?}, was {:?}; the same script again: {compared:?}); {} source bytes, {} bytecode bytes ({} with function source)",
                    bundled + assembled,
                    bundled + assembled + compiled,
                    code.len(),
                    bytecode.len(),
                    unstripped.len()
                );
            }
        }
    }

    #[test]
    fn hosts_must_serve_the_ui_sets_an_app_imports() {
        let natives = ["nsh", "nsh/mobile", "nsh/base"].map(String::from);
        assert_eq!(super::imported_sets(&natives), ["nsh/base"]);
    }

    #[test]
    fn imported_assets_keep_their_paths_under_the_app() {
        let assets = super::assets(
            Path::new("/app"),
            &[PathBuf::from("img/a.png"), PathBuf::from("b.ttf")],
        )
        .unwrap();
        let paths: Vec<_> = assets
            .iter()
            .map(|a| (a.path.as_str(), a.source.clone()))
            .collect();
        assert_eq!(
            paths,
            [
                ("b.ttf", PathBuf::from("/app/b.ttf")),
                ("img/a.png", PathBuf::from("/app/img/a.png")),
            ]
        );
    }

    #[test]
    fn a_package_ships_the_files_of_its_target() {
        use nsh_core::platform::Os;
        let file = |path: &str, targets: &[Os]| crate::build::Asset {
            path: path.to_owned(),
            source: PathBuf::from(path),
            targets: targets.to_vec(),
        };
        let built = crate::build::Built {
            assets: vec![
                file("all.png", &[]),
                file("web.json", &[Os::Web]),
                file("phones.json", &[Os::Ios, Os::Android]),
            ],
            ..crate::build::rust_root()
        };
        let paths = |target| {
            built
                .assets_for(target)
                .map(|a| a.path.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(paths(Some(Os::Web)), ["all.png", "web.json"]);
        assert_eq!(paths(Some(Os::MacOs)), ["all.png"]);
        assert_eq!(paths(Some(Os::Ios)), ["all.png", "phones.json"]);
    }

    #[test]
    fn a_targeted_build_passes_the_platform_id_to_app_info() {
        let dir = std::env::temp_dir().join(format!("nsh-cli-build-app-id-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let entry = dir.join("App.tsx");
        std::fs::write(
            &entry,
            "import { appInfo } from 'nsh'; console.log(appInfo().id);",
        )
        .unwrap();
        std::fs::write(dir.join("nsh.json"), r#"{ "id": "com.acme.notes-app.2x" }"#).unwrap();
        let config = crate::package::read_config(&entry).unwrap();
        let id = config.id.as_deref().unwrap();
        let android_id = crate::android::derive_application_id(id).unwrap();
        let plain = super::compile(&entry, true).unwrap();
        assert!(plain.code.contains(id), "{}", plain.code);
        let built = super::compile_with_id(&entry, true, Some(&android_id)).unwrap();
        assert!(
            built.code.contains("com.acme.notes_app.a2x"),
            "{}",
            built.code
        );
        assert!(!built.code.contains(id), "{}", built.code);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// An entry below its app (`tests/SubApp.tsx`, which a test opens)
    /// ships the files it imports from anywhere in the app, named from the
    /// app's directory as the app's own entry names them (#1483).
    #[test]
    fn an_entry_below_its_app_ships_assets_named_from_the_app() {
        let dir = std::env::temp_dir().join(format!("nsh-cli-sub-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        std::fs::write(dir.join("nsh.json"), "{}").unwrap();
        std::fs::write(dir.join("App.tsx"), "export {};\n").unwrap();
        // A PNG's header: all the bundler reads of it.
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(4u32.to_be_bytes());
        png.extend(4u32.to_be_bytes());
        png.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        std::fs::write(dir.join("assets/dot.png"), &png).unwrap();
        std::fs::write(
            dir.join("tests/SubApp.tsx"),
            "import { Image, mount } from \"nsh\";\nimport dot from \"../assets/dot.png\";\nmount(() => <Image src={dot} />);\n",
        )
        .unwrap();
        let root = dunce::canonicalize(&dir).unwrap();
        let check = |built: &super::Built| {
            assert!(
                built.code.contains("\"asset:/assets/dot.png\""),
                "{}",
                built.code
            );
            let asset = built
                .assets
                .iter()
                .find(|a| a.path == "assets/dot.png")
                .expect("the image ships");
            assert_eq!(asset.source, root.join("assets/dot.png"));
            assert!(asset.source.is_file());
            assert_eq!(built.asset_root.as_deref(), Some(root.as_path()));
        };
        let entry = dir.join("tests/SubApp.tsx");
        check(&super::compile(&entry, false).unwrap());
        check(&super::compile_hot(&entry).unwrap().0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A packaged app logs `bundle.js:LINE:COL`, not `<null>:0:1`, and
    /// there is a map to turn that into the app's sources
    /// (`published_bytecode_keeps_positions_for_the_source_map` in
    /// nsh-engine runs such bytecode).
    #[test]
    fn a_native_package_keeps_line_tables_and_has_a_source_map() {
        let dir = std::env::temp_dir().join(format!("nsh-cli-package-map-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let entry = dir.join("App.tsx");
        std::fs::write(
            &entry,
            r#"import { Text, mount } from "nsh";
function fail() {
  throw new Error("boom");
}
setTimeout(fail, 100);
mount(() => <Text>errors</Text>);
"#,
        )
        .unwrap();
        let config = crate::package::AppConfig::default();
        let built = super::compile_package(&entry, false, &config).unwrap();
        let compiled =
            |strip| nsh_js::compile_bytecode_with(&built.code, strip, &crate::ui_sets()).unwrap();
        assert!(built.bytecode == compiled(nsh_js::Strip::Source));
        assert!(built.bytecode.len() > compiled(nsh_js::Strip::All).len());

        // `fail`'s throw, as a stack names it: 1-based in the bundle.
        let throws = built.code.find("Error(").expect("the throw");
        let before = &built.code[..throws];
        let line = before.matches('\n').count() + 1;
        let column = throws - before.rfind('\n').map_or(0, |at| at + 1) + 1;
        let mapped = nsh_engine::symbolicate(
            built.source_map.as_deref().expect("a source map"),
            &format!("at a (bundle.js:{line}:{column})"),
        );
        assert!(mapped.contains("App.tsx:3:"), "{mapped}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn web_package_skips_unused_quickjs_bytecode_while_native_and_split_keep_it() {
        let dir = std::env::temp_dir().join(format!("nsh-cli-web-bytecode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("lazy.ts"),
            "export const answer = 42;
",
        )
        .unwrap();
        let entry = dir.join("App.tsx");
        std::fs::write(
            &entry,
            r#"import { Text, mount } from "nsh";
const load = () => import("./lazy");
mount(() => <Text>{String(typeof load)}</Text>);
"#,
        )
        .unwrap();
        let config = crate::package::AppConfig::default();

        let web = super::compile_package(&entry, true, &config).unwrap();
        assert!(!web.code.is_empty());
        assert!(web.bytecode.is_empty());
        assert!(!web.chunks.is_empty());
        assert!(
            web.chunks
                .iter()
                .all(|c| !c.code.is_empty() && c.bytecode.is_empty())
        );
        assert!(!web.summary("").contains("bytecode"));

        let native = super::compile_package(&entry, false, &config).unwrap();
        assert!(!native.bytecode.is_empty());
        assert!(native.summary("").contains("bytecode"));

        let split = super::compile_split(&entry, false).unwrap();
        assert!(!split.bytecode.is_empty());
        assert!(!split.chunks.is_empty());
        assert!(split.chunks.iter().all(|c| !c.bytecode.is_empty()));
        assert!(split.summary("").contains("bytecode"));

        // Skipping QuickJS bytecode must still reject invalid regex syntax in
        // both entry modules and lazy JS chunks, while leaving default
        // bundler runs (native builds) governed by QuickJS as before.
        std::fs::write(
            &entry,
            "export const check = (x: string) => /[z-a]/.test(x);
",
        )
        .unwrap();
        assert!(
            nsh_bundler::bundle(&nsh_bundler::BundleOptions {
                entry: entry.clone(),
                minify: true,
                ..Default::default()
            })
            .is_ok(),
            "default bundler path (validate_output = false) must not gate native builds on oxc regex parsing"
        );
        let entry_err = super::compile_package(&entry, true, &config)
            .err()
            .expect("invalid entry regex must fail web package");
        assert!(
            entry_err.plain.to_lowercase().contains("range")
                || entry_err
                    .plain
                    .to_lowercase()
                    .contains("regular expression"),
            "{}",
            entry_err.plain
        );

        std::fs::write(
            dir.join("bad_lazy.js"),
            "export const check = (x) => /[z-a]/.test(x);
",
        )
        .unwrap();
        std::fs::write(
            &entry,
            r#"import { Text, mount } from "nsh";
const load = () => import("./bad_lazy.js");
mount(() => <Text>{String(typeof load)}</Text>);
"#,
        )
        .unwrap();
        let chunk_err = super::compile_package(&entry, true, &config)
            .err()
            .expect("invalid lazy chunk regex must fail web package");
        assert!(
            chunk_err.plain.to_lowercase().contains("range")
                || chunk_err
                    .plain
                    .to_lowercase()
                    .contains("regular expression"),
            "{}",
            chunk_err.plain
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn target_specific_registrations_for_the_same_path_do_not_shadow_each_other() {
        use nsh_core::platform::Os;
        let asset = |path: &str, src: &str, targets: &[Os]| super::Asset {
            path: path.to_owned(),
            source: PathBuf::from(src),
            targets: targets.to_vec(),
        };
        let built = super::Built {
            assets: super::sort_assets([
                asset("@pkg/data.bin", "web.bin", &[Os::Web]),
                asset("@pkg/data.bin", "apple.bin", &[Os::Ios, Os::MacOs]),
                asset("@pkg/data.bin", "apple-dup.bin", &[Os::Ios]),
                asset("@pkg/shared.txt", "shared.txt", &[]),
            ]),
            ..super::rust_root()
        };
        let pick = |os| {
            built
                .assets_for(Some(os))
                .map(|a| (a.path.as_str(), a.source.to_str().unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            pick(Os::Web),
            [
                ("@pkg/data.bin", "web.bin"),
                ("@pkg/shared.txt", "shared.txt")
            ]
        );
        assert_eq!(
            pick(Os::Ios),
            [
                ("@pkg/data.bin", "apple.bin"),
                ("@pkg/shared.txt", "shared.txt")
            ]
        );
        assert_eq!(
            pick(Os::MacOs),
            [
                ("@pkg/data.bin", "apple.bin"),
                ("@pkg/shared.txt", "shared.txt")
            ]
        );
        assert_eq!(pick(Os::Linux), [("@pkg/shared.txt", "shared.txt")]);
    }

    const MODULE: &str = "import { mount, Text } from \"nsh\";\nmount(() => <Text>Hello</Text>);\n";

    /// A project in a directory of its own, removed when dropped.
    struct Project(PathBuf);

    impl Project {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let root =
                std::env::temp_dir().join(format!("nsh-build-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            for (path, text) in files {
                let path = root.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            Self(dunce::canonicalize(&root).unwrap())
        }

        /// `nsh build <entry>`: its `app.json`, and the id the bundle's setup
        /// gives `appInfo()` (`None` for a Rust app, which has no bundle),
        /// checked to be the one `app.json` gives when there is one. A host
        /// reads the output (`nsh_engine::Bundle::read`) with the links the
        /// bundle was built with, and the main window and lifecycle options
        /// of the entry's own `nsh.json`.
        fn build(&self, entry: &str) -> anyhow::Result<(serde_json::Value, Option<String>)> {
            let out = self.0.join(".nsh/out").join(entry.replace('/', "-"));
            super::build(&self.0.join(entry), &out, false, false)?;
            let app = std::fs::read_to_string(out.join("app.json"))?;
            let app: serde_json::Value = serde_json::from_str(&app)?;
            let Ok(code) = std::fs::read_to_string(out.join("bundle.js")) else {
                return Ok((app, None));
            };
            let at = code.find(r#""{\"id\":"#).expect(&code);
            let info: String = serde_json::Deserializer::from_str(&code[at..])
                .into_iter()
                .next()
                .unwrap()?;
            let info: serde_json::Value = serde_json::from_str(&info)?;
            let setup = info["id"].as_str().map(str::to_owned);
            if let Some(setup) = &setup {
                assert_eq!(
                    app["id"].as_str(),
                    Some(setup.as_str()),
                    "{entry}: app.json and bundle.js"
                );
            }
            // A host reads the same of the output.
            let bundle = nsh_engine::Bundle::read(&out.join("bundle.js"))?;
            assert_eq!(bundle.app_id.as_deref(), app["id"].as_str(), "{entry}");
            let entry = self.0.join(entry);
            let links = nsh_bundler::app_links(&nsh_bundler::app_dir::app_dir_of(&entry))?;
            assert_eq!(bundle.links, links, "{}", entry.display());
            let own = nsh_bundler::app_dir::config_dir_of(&entry);
            let window = nsh_bundler::main_window(&own)?;
            assert_eq!(
                bundle.main_window.is_some(),
                window.is_some(),
                "{}",
                entry.display()
            );
            let application = nsh_bundler::application(&own)?;
            assert_eq!(
                bundle.application.is_some(),
                application.is_some(),
                "{}",
                entry.display()
            );
            Ok((app, setup))
        }

        /// The id `nsh build <entry>` gives the app in `app.json` (which
        /// [`Self::build`] checks the bundle's setup gives too).
        fn id(&self, entry: &str) -> String {
            let (app, _) = self.build(entry).unwrap();
            app["id"].as_str().unwrap().to_owned()
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Another module of an app's built as the entry is the app the bundle
    /// is built with: `app.json` gives the id, links, file types and data
    /// directory of the `nsh.json` whose id `appInfo()` reports, and keeps
    /// the main window and lifecycle options the entry's own, as the bundle
    /// does.
    #[test]
    fn app_json_describes_the_app_its_bundle_is_built_with() {
        let config = r#"{
            "name": "probe", "id": "org.sample.reader", "entry": "src/app.tsx",
            "schemes": ["reader"], "links": [{ "host": "example.com", "paths": ["/r/*"] }],
            "fileTypes": [{ "name": "Notes", "extensions": ["note"] }],
            "dataDir": "${homeDir}/.reader", "logDir": "${homeDir}/.reader-logs",
            "window": { "title": "Reader" }, "application": { "quitMode": "explicit" }
        }"#;
        let project = Project::new(
            "module",
            &[
                ("nsh.json", config),
                ("src/app.tsx", MODULE),
                ("src/other.tsx", MODULE),
            ],
        );
        for entry in ["src/app.tsx", "src/other.tsx"] {
            let (app, setup) = project.build(entry).unwrap();
            assert_eq!(setup.as_deref(), Some("org.sample.reader"), "{entry}");
            assert_eq!(app["id"], "org.sample.reader", "{entry}");
            assert_eq!(app["schemes"], serde_json::json!(["reader"]), "{entry}");
            assert_eq!(app["links"][0]["host"], "example.com", "{entry}");
            assert_eq!(app["fileTypes"][0]["name"], "Notes", "{entry}");
            assert_eq!(app["dataDir"], "${homeDir}/.reader", "{entry}");
            assert_eq!(app["logDir"], "${homeDir}/.reader-logs", "{entry}");
            let named = entry == "src/app.tsx";
            assert_eq!(app.get("window").is_some(), named, "{entry}");
            assert_eq!(app.get("application").is_some(), named, "{entry}");
        }
    }

    /// The id `app.json` and the bundle's setup give an app built from each
    /// entry, wherever its `nsh.json` is.
    #[test]
    fn app_json_and_the_bundle_give_one_id() {
        // An `nsh.json` that names no entry, above a module with no
        // `App.tsx` beside it: the bundle is built with it.
        let project = Project::new(
            "no-entry",
            &[
                (
                    "nsh.json",
                    r#"{ "id": "org.sample.plain", "schemes": ["plain"] }"#,
                ),
                ("App.tsx", MODULE),
                ("src/other.tsx", MODULE),
            ],
        );
        assert_eq!(project.id("App.tsx"), "org.sample.plain");
        assert_eq!(project.id("src/other.tsx"), "org.sample.plain");
        // A module below the named entry's directory (one a test opens).
        let project = Project::new(
            "below",
            &[
                (
                    "nsh.json",
                    r#"{ "id": "org.sample.app", "entry": "app/App.tsx" }"#,
                ),
                ("app/App.tsx", MODULE),
                ("app/tests/MenuApp.tsx", MODULE),
            ],
        );
        assert_eq!(project.id("app/App.tsx"), "org.sample.app");
        assert_eq!(project.id("app/tests/MenuApp.tsx"), "org.sample.app");
        // An `nsh.json` without an id: both entries make up the same one from
        // its name (the bundle's setup gives none).
        let project = Project::new(
            "no-id",
            &[
                ("nsh.json", r#"{ "name": "Probe", "entry": "src/app.tsx" }"#),
                ("src/app.tsx", MODULE),
                ("src/other.tsx", MODULE),
            ],
        );
        assert_eq!(project.id("src/app.tsx"), "com.example.probe");
        assert_eq!(project.id("src/other.tsx"), "com.example.probe");
        // Nor a name: both make it up from the name of its directory.
        let project = Project::new(
            "bare",
            &[
                ("nsh.json", r#"{ "entry": "src/app.tsx" }"#),
                ("src/app.tsx", MODULE),
                ("src/other.tsx", MODULE),
            ],
        );
        let dir = project.0.file_name().unwrap().to_str().unwrap();
        let id = format!("com.example.{}", dir.replace('-', ""));
        assert_eq!(project.id("src/app.tsx"), id);
        assert_eq!(project.id("src/other.tsx"), id);
        // An `nsh.json` beside the entry is its app's, not the one above.
        let project = Project::new(
            "own",
            &[
                (
                    "nsh.json",
                    r#"{ "id": "org.sample.root", "entry": "src/app.tsx" }"#,
                ),
                ("src/nsh.json", r#"{ "id": "org.sample.own" }"#),
                ("src/app.tsx", MODULE),
                ("src/other.tsx", MODULE),
            ],
        );
        assert_eq!(project.id("src/other.tsx"), "org.sample.own");
        // No `nsh.json`: the entry's directory names the app.
        let project = Project::new("none", &[("App.tsx", MODULE), ("src/other.tsx", MODULE)]);
        assert_eq!(project.id("src/other.tsx"), "com.example.src");
        // A Rust app's entry is its `nsh.json`.
        let project = Project::new(
            "rust",
            &[(
                "nsh.json",
                r#"{ "id": "org.sample.rust", "root": "app::root", "rust": "app" }"#,
            )],
        );
        assert_eq!(project.id("nsh.json"), "org.sample.rust");
    }

    /// An `nsh.json` that does not parse, or cannot be read, fails the build
    /// of another module of the app's as it fails the app's.
    #[test]
    fn a_broken_nsh_json_fails_the_build() {
        for (name, config) in [("syntax", Some("{ \"entry\": ")), ("unreadable", None)] {
            let project =
                Project::new(name, &[("src/main.tsx", MODULE), ("src/other.tsx", MODULE)]);
            match config {
                Some(text) => std::fs::write(project.0.join("nsh.json"), text).unwrap(),
                // A directory in its place.
                None => std::fs::create_dir(project.0.join("nsh.json")).unwrap(),
            }
            for entry in ["src/main.tsx", "src/other.tsx"] {
                let error = crate::ui::with_details(&project.build(entry).unwrap_err());
                assert!(error.contains("nsh.json"), "{name} {entry}: {error}");
            }
        }
    }
}
