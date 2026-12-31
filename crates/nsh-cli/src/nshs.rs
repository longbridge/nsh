//! `--nshs` where the app's JavaScript runs in another engine, the
//! browser's (`--target web`): nshs checks the app's TypeScript and makes
//! what only its language has TypeScript, before the bundler takes it.

use std::sync::OnceLock;

use nsh_bundler::Checker;

static CHECKER: OnceLock<Checker> = OnceLock::new();

/// What the builds of this command check the app with ([`check_builds`]).
pub(crate) fn checker() -> Option<Checker> {
    CHECKER.get().cloned()
}

/// Has the builds of this command check the app with nshs.
pub(crate) fn check_builds() {
    use nsh_bundler::{Checked, CheckedSource};

    let canonical = |path: std::path::PathBuf| dunce::canonicalize(&path).unwrap_or(path);
    let _ = CHECKER.set(Checker::new(move |entry| {
        let checked =
            nsh_nshs::check::check(entry, &crate::ui_sets()).map_err(|e| e.to_string())?;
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
                nsh_nshs::check::RUNTIME_SPECIFIER.to_owned(),
                nsh_nshs::check::RUNTIME.to_owned(),
            )]
            .into(),
        })
    }));
}

/// Whether this command's test files, and the apps they open headless, run
/// on nshs ([`run_tests`]).
static TESTS: OnceLock<()> = OnceLock::new();

/// Has the test files of this command run on nshs, and the apps they open
/// on no platform's host.
pub(crate) fn run_tests() {
    let _ = TESTS.set(());
}

/// Whether this command's test files run on nshs ([`run_tests`]).
pub(crate) fn runs_tests() -> bool {
    TESTS.get().is_some()
}

/// The app of `entry`, what `kind` says, to run on nshs in this process.
pub(crate) fn test_bundle(
    entry: &std::path::Path,
    kind: nsh_testing::Entry,
    app_dir: &std::path::Path,
    coverage: Option<&std::path::Path>,
) -> Result<nsh_engine::Bundle, String> {
    nsh_testing::nshs::bundle(entry, kind, crate::own_sets(), app_dir, coverage)
}

/// Whether this command's hosts and runners run the app as nshs compiled
/// it ([`package_apps`]). (The hosts have both VMs, a runner its app's.)
static PACKAGE_APPS: OnceLock<()> = OnceLock::new();

/// Has this command compile apps with nshs, and build the runners it packages
/// them with with it.
pub(crate) fn package_apps() {
    let _ = PACKAGE_APPS.set(());
}

/// Whether this command's apps run on nshs ([`package_apps`]).
pub(crate) fn packages_apps() -> bool {
    PACKAGE_APPS.get().is_some()
}

/// Says before the work starts that `--nshs` is on, and what it does for
/// this command: runs the app, or only checks it ([`check_builds`]).
pub(crate) fn announce() {
    let does = if CHECKER.get().is_some() {
        "nshs only checks the app's types"
    } else {
        "the app runs on nshs, not QuickJS"
    };
    crate::ui::note(format!(
        "{} {does}",
        crate::ui::yellow("nshs mode (experimental):")
    ));
}

/// What the line of a build says after the app's path: that nshs compiled
/// it, or checked it. Empty without `--nshs`.
pub(crate) fn built_note() -> &'static str {
    if packages_apps() {
        " with nshs"
    } else if CHECKER.get().is_some() {
        " checked by nshs"
    } else {
        ""
    }
}

/// The version of the compiled apps this command's dev server offers, which
/// the hosts running them name too.
pub(crate) fn code_version() -> &'static str {
    if packages_apps() {
        return nsh_nshs::PACKAGE_VERSION;
    }
    nsh_js::BYTECODE_VERSION
}

/// The JS engine a host runs this command's app on, with its version, from
/// the versions of the compiled apps it says it runs (`nshs 0.0.1`,
/// `QuickJS 0.18.0`). `None`: a host without that engine, or one that names
/// none (the web's, which has the browser's).
pub(crate) fn engine_of(compiled_versions: &[String]) -> Option<String> {
    let (prefix, name) = if packages_apps() {
        ("nshs-", "nshs")
    } else {
        ("quickjs-ng-", "QuickJS")
    };
    named_engine(compiled_versions, prefix, name)
}

fn named_engine(compiled_versions: &[String], prefix: &str, name: &str) -> Option<String> {
    let version = compiled_versions
        .iter()
        .find_map(|version| version.strip_prefix(prefix))?;
    Some(match version.split_once('+') {
        Some((version, _)) => format!("{name} {version}"),
        // A host from before nshs's own version was in it.
        None => name.to_owned(),
    })
}

/// The app of entry `entry` compiled by nshs, as the release `release`
/// (`None`: a development build): what its runner reads in place of
/// QuickJS's bytecode.
pub(crate) fn package(
    entry: &std::path::Path,
    release: Option<nsh_bundler::AppInfo>,
) -> anyhow::Result<Vec<u8>> {
    // With crates of its own: by a program that links them.
    if let Some(app) = crate::rust_app::current() {
        let info = release.map(|release| app_info(release).to_json().to_string());
        return app.nshs_package(&dunce::canonicalize(entry)?, info.as_deref());
    }
    let (path, source) = entry_module(entry)?;
    let package = nsh_nshs::App::package(&path, &source, crate::own_sets(), None)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let package = match release {
        Some(release) => package.with_app_info(&app_info(release)),
        None => package,
    };
    Ok(package.to_bytes())
}

/// The entry module `entry`, as nshs names it, and its text.
fn entry_module(entry: &std::path::Path) -> anyhow::Result<(String, String)> {
    use anyhow::Context as _;

    let entry = dunce::canonicalize(entry)?;
    let source =
        std::fs::read_to_string(&entry).with_context(|| format!("read {}", entry.display()))?;
    Ok((entry.to_string_lossy().replace('\\', "/"), source))
}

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
pub(crate) fn publish(
    entry: &std::path::Path,
    release: nsh_bundler::AppInfo,
) -> anyhow::Result<(Vec<u8>, String)> {
    let info = app_info(release);
    if let Some(app) = crate::rust_app::current() {
        return app.nshs_publish(&dunce::canonicalize(entry)?, &info.to_json().to_string());
    }
    let (path, source) = entry_module(entry)?;
    let (package, sources) = nsh_nshs::App::publish(&path, &source, crate::own_sets(), Some(&info))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((package.to_bytes(), sources))
}

/// The code of extension `id` with entry module `entry`, for apps on nshs
/// (its sources, once they compile), the version a package names it with, and
/// the files it was compiled from.
pub(crate) fn extension(
    entry: &std::path::Path,
    id: &str,
) -> anyhow::Result<(Vec<u8>, &'static str, Vec<std::path::PathBuf>)> {
    use nsh_nshs::extensions::{EXTENSION_VERSION, ExtensionCode};

    let entry = dunce::canonicalize(entry)?;
    let (code, files) = if let Some(app) = crate::rust_app::current() {
        app.nshs_extension(&entry, id)?
    } else {
        let (code, files) = ExtensionCode::compile(&entry.to_string_lossy(), id, crate::own_sets())
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        (code.to_bytes(), files)
    };
    Ok((code, EXTENSION_VERSION, files))
}

/// The versions of the code a package may carry for nshs: an app's, an
/// extension's.
pub(crate) fn code_versions() -> &'static [&'static str] {
    &[
        nsh_nshs::PACKAGE_VERSION,
        nsh_nshs::extensions::EXTENSION_VERSION,
    ]
}

/// A development build of an app compiled by nshs ([`DevApp`]).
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
    code: Vec<u8>,
    builder: Option<nsh_nshs::hot::Builder>,
}

impl DevApp {
    /// Compiles the app of entry `entry` as its files are now; `restart`: for
    /// hosts that start it again whatever changed.
    pub(crate) fn build(
        &mut self,
        entry: &std::path::Path,
        restart: bool,
    ) -> anyhow::Result<DevBuild> {
        use nsh_nshs::hot::{Build, Builder};

        let entry = dunce::canonicalize(entry)?;
        // With crates of its own: by a program that links them.
        let built = if let Some(app) = crate::rust_app::current() {
            app.nshs_dev_build(&entry, restart || self.code.is_empty())?
        } else {
            let cache = nsh_bundler::app_dir::app_dir_of(&entry).join(".nsh/nshs");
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
            Some((update, code)) => (update.then(|| nsh_nshs::update_code(&code)), code),
        };
        self.code.clone_from(&code);
        Ok(DevBuild { code, update })
    }
}

#[cfg(test)]
mod tests {
    use super::named_engine;

    #[test]
    fn a_host_names_its_engines() {
        let host = [
            nsh_js::BYTECODE_VERSION.to_owned(),
            nsh_nshs::PACKAGE_VERSION.to_owned(),
        ];
        assert_eq!(
            named_engine(&host, "quickjs-ng-", "QuickJS"),
            Some(format!("QuickJS {}", nsh_js::quickjs_version()))
        );
        assert_eq!(
            named_engine(&host, "nshs-", "nshs"),
            Some(format!("nshs {}", nsh_nshs::NSHS_VERSION))
        );
        assert_eq!(
            named_engine(&["nshs-0.11.1-04".to_owned()], "nshs-", "nshs").as_deref(),
            Some("nshs")
        );
        assert_eq!(named_engine(&[], "quickjs-ng-", "QuickJS"), None);
    }
}
