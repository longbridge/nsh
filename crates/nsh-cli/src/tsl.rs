//! `--vm tsl` where the app's JavaScript runs in another engine, the
//! browser's (`--target web`): ts-lite checks the app's TypeScript and makes
//! what only its language has TypeScript, before the bundler takes it.

use std::sync::OnceLock;

use nsh_bundler::Checker;

static CHECKER: OnceLock<Checker> = OnceLock::new();

/// What the builds of this command check the app with ([`check_builds`]).
pub(crate) fn checker() -> Option<Checker> {
    CHECKER.get().cloned()
}

/// Has the builds of this command check the app with ts-lite.
#[cfg(feature = "tsl")]
pub(crate) fn check_builds() -> anyhow::Result<()> {
    use nsh_bundler::{Checked, CheckedSource};

    let canonical = |path: std::path::PathBuf| dunce::canonicalize(&path).unwrap_or(path);
    let _ = CHECKER.set(Checker::new(move |entry| {
        let checked = nsh_tsl::check::check(entry, &crate::ui_sets()).map_err(|e| e.to_string())?;
        Ok(Checked {
            files: checked.files.into_iter().map(canonical).collect(),
            sources: checked
                .sources
                .into_iter()
                .map(|s| {
                    let source = CheckedSource {
                        code: s.code,
                        map: s.map,
                    };
                    (canonical(s.path), source)
                })
                .collect(),
            modules: [(
                nsh_tsl::check::RUNTIME_SPECIFIER.to_owned(),
                nsh_tsl::check::RUNTIME.to_owned(),
            )]
            .into(),
        })
    }));
    Ok(())
}

/// Has the builds of this command check the app with ts-lite.
#[cfg(not(feature = "tsl"))]
pub(crate) fn check_builds() -> anyhow::Result<()> {
    anyhow::bail!(
        "this nsh is built without ts-lite: build it from a checkout with \
         `cargo build -p nsh-cli --features tsl`"
    )
}

/// Whether this command's test files, and the apps they open headless, run
/// on ts-lite ([`run_tests`]).
static TESTS: OnceLock<()> = OnceLock::new();

/// Has the test files of this command run on ts-lite, and the apps they open
/// on no platform's host.
#[cfg(feature = "tsl")]
pub(crate) fn run_tests() -> anyhow::Result<()> {
    let _ = TESTS.set(());
    Ok(())
}

/// Has the test files of this command run on ts-lite.
#[cfg(not(feature = "tsl"))]
pub(crate) fn run_tests() -> anyhow::Result<()> {
    check_builds()
}

/// Whether this command's test files run on ts-lite ([`run_tests`]).
pub(crate) fn runs_tests() -> bool {
    TESTS.get().is_some()
}

/// The app of `entry`, what `kind` says, to run on ts-lite in this process.
#[cfg(feature = "tsl")]
pub(crate) fn test_bundle(
    entry: &std::path::Path,
    kind: nsh_testing::Entry,
    app_dir: &std::path::Path,
    coverage: Option<&std::path::Path>,
) -> Result<nsh_engine::Bundle, String> {
    nsh_testing::ts_lite::bundle(entry, kind, crate::own_sets(), app_dir, coverage)
}

/// The app of `entry` on ts-lite: this nsh has none.
#[cfg(not(feature = "tsl"))]
pub(crate) fn test_bundle(
    _: &std::path::Path,
    _: nsh_testing::Entry,
    _: &std::path::Path,
    _: Option<&std::path::Path>,
) -> Result<nsh_engine::Bundle, String> {
    Err("built without ts-lite".into())
}

/// Whether this command's hosts and runners run the app as ts-lite compiled
/// it ([`package_apps`]).
static PACKAGE_APPS: OnceLock<()> = OnceLock::new();

/// Has this command compile apps with ts-lite, and the runners it packages
/// them with and the hosts it runs them in (from the dev server) built with
/// it.
#[cfg(feature = "tsl")]
pub(crate) fn package_apps() -> anyhow::Result<()> {
    let _ = PACKAGE_APPS.set(());
    Ok(())
}

/// Has this command package apps compiled by ts-lite.
#[cfg(not(feature = "tsl"))]
pub(crate) fn package_apps() -> anyhow::Result<()> {
    check_builds()
}

/// Whether this command's hosts and runners are ts-lite's
/// ([`package_apps`]).
pub(crate) fn packages_apps() -> bool {
    PACKAGE_APPS.get().is_some()
}

/// The version of the compiled apps this command's dev server offers, which
/// the hosts running them name too.
pub(crate) fn code_version() -> &'static str {
    #[cfg(feature = "tsl")]
    if packages_apps() {
        return nsh_tsl::PACKAGE_VERSION;
    }
    nsh_js::BYTECODE_VERSION
}

/// The app of entry `entry` compiled by ts-lite, as the release `release`
/// (`None`: a development build): what its runner reads in place of
/// QuickJS's bytecode.
#[cfg(feature = "tsl")]
pub(crate) fn package(
    entry: &std::path::Path,
    release: Option<nsh_bundler::AppInfo>,
) -> anyhow::Result<Vec<u8>> {
    // With crates of its own: by a program that links them.
    if let Some(app) = crate::rust_app::current() {
        let info = release.map(|release| app_info(release).to_json().to_string());
        return app.ts_lite_package(&dunce::canonicalize(entry)?, info.as_deref());
    }
    let (path, source) = entry_module(entry)?;
    let package = nsh_tsl::App::package(&path, &source, crate::own_sets(), None)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let package = match release {
        Some(release) => package.with_app_info(&app_info(release)),
        None => package,
    };
    Ok(package.to_bytes())
}

/// The entry module `entry`, as ts-lite names it, and its text.
#[cfg(feature = "tsl")]
fn entry_module(entry: &std::path::Path) -> anyhow::Result<(String, String)> {
    use anyhow::Context as _;

    let entry = dunce::canonicalize(entry)?;
    let source =
        std::fs::read_to_string(&entry).with_context(|| format!("read {}", entry.display()))?;
    Ok((entry.to_string_lossy().replace('\\', "/"), source))
}

#[cfg(feature = "tsl")]
fn app_info(release: nsh_bundler::AppInfo) -> nsh_core::platform::AppInfo {
    let mut info = nsh_core::platform::AppInfo::default();
    info.id = release.id;
    info.name = release.name;
    info.version = release.version;
    info.build = release.build;
    info
}

/// [`package`] of the release `release` for its update over the air, and its
/// sources, for a runtime of another version.
#[cfg(feature = "tsl")]
pub(crate) fn publish(
    entry: &std::path::Path,
    release: nsh_bundler::AppInfo,
) -> anyhow::Result<(Vec<u8>, String)> {
    let info = app_info(release);
    if let Some(app) = crate::rust_app::current() {
        return app.ts_lite_publish(&dunce::canonicalize(entry)?, &info.to_json().to_string());
    }
    let (path, source) = entry_module(entry)?;
    let (package, sources) = nsh_tsl::App::publish(&path, &source, crate::own_sets(), Some(&info))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((package.to_bytes(), sources))
}

/// [`publish`]: this nsh cannot.
#[cfg(not(feature = "tsl"))]
pub(crate) fn publish(
    _: &std::path::Path,
    _: nsh_bundler::AppInfo,
) -> anyhow::Result<(Vec<u8>, String)> {
    anyhow::bail!("built without ts-lite")
}

/// The code of extension `id` with entry module `entry`, for apps on ts-lite
/// (its sources, once they compile), the version a package names it with, and
/// the files it was compiled from.
#[cfg(feature = "tsl")]
pub(crate) fn extension(
    entry: &std::path::Path,
    id: &str,
) -> anyhow::Result<(Vec<u8>, &'static str, Vec<std::path::PathBuf>)> {
    use nsh_tsl::extensions::{EXTENSION_VERSION, ExtensionCode};

    let entry = dunce::canonicalize(entry)?;
    let (code, files) = if let Some(app) = crate::rust_app::current() {
        app.ts_lite_extension(&entry, id)?
    } else {
        let (code, files) = ExtensionCode::compile(&entry.to_string_lossy(), id, crate::own_sets())
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        (code.to_bytes(), files)
    };
    Ok((code, EXTENSION_VERSION, files))
}

/// The code of an extension for apps on ts-lite: this nsh has none.
#[cfg(not(feature = "tsl"))]
pub(crate) fn extension(
    _: &std::path::Path,
    _: &str,
) -> anyhow::Result<(Vec<u8>, &'static str, Vec<std::path::PathBuf>)> {
    anyhow::bail!("built without ts-lite")
}

/// The versions of the code a package may carry for ts-lite: an app's, an
/// extension's.
pub(crate) fn code_versions() -> &'static [&'static str] {
    #[cfg(feature = "tsl")]
    return &[
        nsh_tsl::PACKAGE_VERSION,
        nsh_tsl::extensions::EXTENSION_VERSION,
    ];
    #[cfg(not(feature = "tsl"))]
    &[]
}

/// The app of entry `entry` compiled by ts-lite: this nsh has none.
#[cfg(not(feature = "tsl"))]
pub(crate) fn package(
    _: &std::path::Path,
    _: Option<nsh_bundler::AppInfo>,
) -> anyhow::Result<Vec<u8>> {
    anyhow::bail!("built without ts-lite")
}

/// A development build of an app compiled by ts-lite ([`DevApp`]).
pub(crate) struct DevBuild {
    /// What a host starts the app with ([`package`]).
    pub(crate) code: Vec<u8>,
    /// What a host running the build before goes on with (a hot update's
    /// code); `None`: it starts the app again.
    pub(crate) update: Option<String>,
}

/// Compiles an app again and again, for the hosts of a dev server.
#[derive(Default)]
pub(crate) struct DevApp {
    /// The build before's code, for a build with nothing new.
    #[cfg(feature = "tsl")]
    code: Vec<u8>,
    #[cfg(feature = "tsl")]
    builder: Option<nsh_tsl::hot::Builder>,
}

#[cfg(feature = "tsl")]
impl DevApp {
    /// Compiles the app of entry `entry` as its files are now; `restart`: for
    /// hosts that start it again whatever changed.
    pub(crate) fn build(
        &mut self,
        entry: &std::path::Path,
        restart: bool,
    ) -> anyhow::Result<DevBuild> {
        use nsh_tsl::hot::{Build, Builder};

        let entry = dunce::canonicalize(entry)?;
        // With crates of its own: by a program that links them.
        let built = if let Some(app) = crate::rust_app::current() {
            app.ts_lite_dev_build(&entry, restart || self.code.is_empty())?
        } else {
            let cache = nsh_bundler::app_dir::app_dir_of(&entry).join(".nsh/tsl");
            let builder = self.builder.get_or_insert_with(|| {
                Builder::new(&entry.to_string_lossy(), crate::own_sets(), Some(cache))
            });
            if restart {
                builder.restart();
            }
            match builder.build().map_err(|e| anyhow::anyhow!("{e}"))? {
                Build::Unchanged => None,
                Build::Update(package) => Some((true, package.to_sent())),
                Build::Start(package) => Some((false, package.to_sent())),
            }
        };
        let (update, code) = match built {
            None => (Some(String::new()), self.code.clone()),
            Some((update, code)) => (update.then(|| nsh_tsl::update_code(&code)), code),
        };
        self.code.clone_from(&code);
        Ok(DevBuild { code, update })
    }
}

#[cfg(not(feature = "tsl"))]
impl DevApp {
    pub(crate) fn build(&mut self, _: &std::path::Path, _: bool) -> anyhow::Result<DevBuild> {
        anyhow::bail!("built without ts-lite")
    }
}
