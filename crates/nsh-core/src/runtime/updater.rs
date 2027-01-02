//! `nsh/updater`: the app updates itself (`docs/dev/updater.md`). The rules
//! are `nsh-updater`'s; this module is its JS face over the platform's HTTP
//! stack ([`UpdaterHost`]). The source comes from the package, never from
//! the caller, so what the app's code can do is ask, not point it elsewhere;
//! the one exception is opted into in `nsh.json`: packages from a feed the
//! code names (`"packages": { "source": "runtime" }`), still signed with the
//! package's keys.
//!
//! Needs no capability: the developer named the source in `nsh.json`, and a
//! module running inside another app has no installation to replace.
//!
//! Packages (`checkForPackage`, `downloadPackage`, `restartToPackage`,
//! `runningPackage`): a newer build of the app's code, signed and verified
//! against the roots in `nsh.json`, which the app's launcher runs at its
//! next start (`nsh_engine::updates`), or at once after `restartToPackage`.
//! They update the code on every platform with a launcher that runs them,
//! iOS and Android included.

#[cfg(all(not(target_arch = "wasm32"), feature = "updater"))]
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

use crate::element::{Callback, JsError, JsObject, Later, System, codes, module};

/// Takes a piece of a body: its byte offset in the resource, the bytes, and
/// the resource's total size if known; an error stops it.
pub type UpdaterSink<'a> = &'a mut dyn FnMut(u64, &[u8], Option<u64>) -> Result<(), String>;

/// Downloads an update for the app, in place of the engine's HTTP
/// ([`set_updater_transport`]). Same contract as [`UpdaterHost::get`].
pub type UpdaterTransport = dyn Fn(&str, u64, UpdaterSink<'_>) -> Result<(), String> + Send + Sync;

static TRANSPORT: std::sync::OnceLock<std::sync::Arc<UpdaterTransport>> =
    std::sync::OnceLock::new();

/// Makes `get` download the update check and the archive, instead of the
/// engine's HTTP; for releases behind credentials the app holds (a private
/// GitHub repository, a CDN behind SSO). Call it at startup, before the
/// first check. Only the first call counts.
///
/// The URLs still come from the packaged `nsh-updater.json`, and NSH still
/// checks everything it checks otherwise (signature, version, size,
/// SHA-256). `get` follows [`UpdaterHost::get`]: it gets `url` from byte
/// `from` on (`Range: bytes=<from>-`), follows redirects, and hands each
/// piece to `sink` with its offset; a server that ignores the range sends
/// from offset `0`.
///
/// ```ignore
/// nsh_core::runtime::set_updater_transport(|url, from, sink| my_fetch(url, from, sink));
/// ```
pub fn set_updater_transport(
    get: impl Fn(&str, u64, UpdaterSink<'_>) -> Result<(), String> + Send + Sync + 'static,
) {
    let _ = TRANSPORT.set(std::sync::Arc::new(get));
}

/// The app's [`set_updater_transport`], if it set one.
#[doc(hidden)]
pub fn updater_transport() -> Option<&'static std::sync::Arc<UpdaterTransport>> {
    TRANSPORT.get()
}

/// Result of launching Android's package installer for a downloaded APK.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AndroidInstallOutcome {
    /// The system package installer activity was launched.
    Launched,
    /// `REQUEST_INSTALL_PACKAGES` ("Install unknown apps") is not granted.
    PermissionRequired(String),
}

/// Platform hook installed by `nsh-platform-android` in `JNI_OnLoad` for
/// Android APK self-updates (`docs/dev/updater.md`).
#[doc(hidden)]
pub trait AndroidUpdater: Send + Sync + 'static {
    /// Whether this running Android app can install APK updates itself:
    /// `REQUEST_INSTALL_PACKAGES` is declared, NSH's narrow
    /// `UpdateApkProvider` is registered for `<package>.nsh-updater`, and the
    /// shipped APK's `nsh-updater.json` matches `config`.
    fn can_install(&self, config: &[u8]) -> bool;

    /// App-private cache directory (`<cacheDir>/nsh-updater-apks`) where
    /// digest-verified APKs are staged read-only for `UpdateApkProvider`.
    fn staging_dir(&self) -> Option<std::path::PathBuf>;

    /// Hands a staged `apk` to Android's package installer, prompting for
    /// `REQUEST_INSTALL_PACKAGES` in system settings first if needed.
    fn install_apk(
        &self,
        apk: &std::path::Path,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<AndroidInstallOutcome, String>> + Send>,
    >;
}

static ANDROID_UPDATER: std::sync::OnceLock<std::sync::Arc<dyn AndroidUpdater>> =
    std::sync::OnceLock::new();

/// Installs the Android APK updater hook (called once from `JNI_OnLoad`).
#[doc(hidden)]
pub fn set_android_updater(updater: std::sync::Arc<dyn AndroidUpdater>) {
    let _ = ANDROID_UPDATER.set(updater);
}

#[cfg(all(target_os = "android", feature = "updater"))]
fn android_updater() -> Option<&'static std::sync::Arc<dyn AndroidUpdater>> {
    ANDROID_UPDATER.get()
}

/// What the platform gives the module: the package's update configuration
/// and HTTP. Both block, and are called off the engine thread.
pub trait UpdaterHost: Send + Sync + 'static {
    /// The package's configuration file; `None` when it has none (a
    /// development run, an app without `"updater"` in `nsh.json`).
    fn config(&self) -> Option<Vec<u8>>;

    /// Gets `url` from byte `from` on, following redirects, handing each
    /// piece of the body to `sink` with its offset in the resource, until it
    /// fails or the body ends. With `from > 0` the host asks for the rest
    /// (`Range: bytes=<from>-`); a server that ignores the range sends the
    /// whole resource from offset `0`, and one that cannot satisfy it
    /// (`416`) sends no pieces. Offsets count the raw resource's bytes, so
    /// the host asks for no transparent compression.
    fn get(&self, url: &str, from: u64, sink: UpdaterSink<'_>) -> Result<(), String>;

    /// The signed package this run's code came from; `None` (the default):
    /// the bundle the app shipped with.
    fn running_package(&self) -> Option<PackageVersion> {
        None
    }

    /// Whether the app's launcher runs signed packages, so that a package
    /// [`verify_package`](Self::verify_package) accepts runs at the next
    /// start. `false` (the default): the host runs none.
    fn runs_packages(&self) -> bool {
        false
    }

    /// Verifies the package downloaded to `file` as the app's launcher
    /// will before running it: signed by a release key one of `roots`
    /// certifies, for app `app_id`, its build newer than `newer_than` and
    /// than the builds accepted in the trust state under `updates` (the
    /// app's updates directory), for this runtime. Records nothing. The
    /// default refuses: the host runs no packages.
    fn verify_package(
        &self,
        file: &std::path::Path,
        updates: &std::path::Path,
        app_id: &str,
        roots: &[String],
        newer_than: u64,
    ) -> Result<PackageVersion, String> {
        let _ = (file, updates, app_id, roots, newer_than);
        Err("this host runs no packages".into())
    }

    /// The extension packages installed for the app, as this run's
    /// launcher found them (`docs/dev/extensions.md`); empty (the default):
    /// the host runs none.
    fn installed_extensions(&self) -> Vec<super::ExtensionInfo> {
        Vec::new()
    }

    /// Verifies the extension package downloaded to `file` as the app's
    /// launcher will before running it: signed by a release key one of
    /// `roots` (the app's `extensions.roots`) certifies, extension `id` of
    /// this app, for an API the app offers, its build newer than
    /// `newer_than` and than the builds of `id` accepted in the trust state
    /// under `updates` (the app's updates directory), for this runtime.
    /// Records nothing. The default refuses: the host runs no extensions.
    fn verify_extension(
        &self,
        file: &std::path::Path,
        updates: &std::path::Path,
        id: &str,
        roots: &[String],
        newer_than: u64,
    ) -> Result<PackageVersion, String> {
        let _ = (file, updates, id, roots, newer_than);
        Err("this host runs no extensions".into())
    }

    /// Runs the app's launcher again in this process, in place of the
    /// running app: what `restartToPackage` calls, on the platform's main
    /// thread, where an app cannot start itself again (iOS, Android). It
    /// stops this engine, then runs what a start would. It answers false,
    /// having done nothing, while another engine of this process runs from
    /// the same updates (another view of the app). `None` (the default): a
    /// downloaded package runs from the app's next start.
    #[doc(hidden)]
    fn relaunch(&self) -> Option<std::sync::Arc<dyn Fn() -> bool + Send + Sync>> {
        None
    }

    /// What the app offers the packages it runs (its runtime, the Rust nshm
    /// it links, its runtime parts), the profile its launcher checks a
    /// package against: `checkForPackage` and `checkForExtension` offer only
    /// a feed entry it meets. The default: this runtime, no nshm, no parts.
    #[cfg(all(not(target_arch = "wasm32"), feature = "updater"))]
    fn host_profile(&self) -> nsh_updater::HostProfile {
        nsh_updater::HostProfile::new(env!("CARGO_PKG_VERSION"))
    }
}

/// A signed package of the app's code: its version and build
/// ([`UpdaterHost::running_package`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageVersion {
    /// Its version string (`nsh.json` `"version"`).
    pub version: String,
    /// Its build number.
    pub build: u64,
}

/// Bytes downloaded, as `downloadUpdate`'s callback gets them.
#[derive(Debug, Clone, Copy, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub(crate) struct UpdateProgress {
    /// Bytes received so far.
    pub(crate) received: f64,
    /// All of them, when known.
    pub(crate) total: Option<f64>,
}

/// Options of `checkForUpdate`.
#[derive(Debug, Clone, Default, JsObject)]
#[non_exhaustive]
pub(crate) struct UpdateCheckOptions {
    /// The manifest to check, for an app built with
    /// `"updater": { "source": "runtime" }`. HTTPS, or plain HTTP with
    /// `"allowHttp": true`. Cannot be used with `channel`.
    pub(crate) url: Option<String>,
    /// The name of a channel in `nsh.json`'s `"updater": { "channels" }`
    /// to check instead of the default source. Only names the package
    /// declares are accepted: the app's code chooses, the package says
    /// where.
    pub(crate) channel: Option<String>,
    /// The language the app shows (a BCP 47 tag such as `zh-TW`): `notes`
    /// is then the manifest's notes in it, or in its language (`zh`),
    /// downloading only that file, else the default notes.
    pub(crate) locale: Option<String>,
}

/// Options of `downloadUpdate`.
#[derive(Debug, Clone, Default, JsObject)]
#[non_exhaustive]
pub(crate) struct DownloadUpdateOptions {
    /// Stops the download, as `fetch`'s `signal` does: the promise rejects
    /// with an `AbortError` (`error.name`, `code` `"ABORT_ERR"`) at once,
    /// even while the server sends nothing or a retry waits, and the
    /// partial file is deleted, so the next `downloadUpdate` starts over.
    /// A signal that already aborted rejects before any request.
    pub(crate) signal: Option<AbortSignal>,
}

/// Options of `checkForPackage`.
#[derive(Debug, Clone, Default, JsObject)]
#[non_exhaustive]
pub(crate) struct PackageCheckOptions {
    /// As `checkForUpdate`'s: the language `notes` is in, when the
    /// manifest has it.
    pub(crate) locale: Option<String>,
    /// The manifest to check, for an app whose `nsh.json` lets its code
    /// name it (`"updater": { "packages": { "source": "runtime" } }`): one
    /// build of the app for several servers. HTTPS, or plain HTTP with
    /// `"allowHttp": true`, which keeps the feed's files and redirects on
    /// its origin. The manifest's signature and the package's are checked
    /// against the keys in `nsh.json` as for any source, and a package not
    /// newer than the running build is never offered. `downloadPackage`
    /// downloads what this check found.
    pub(crate) url: Option<String>,
}

/// A newer version of the app.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub(crate) struct AppUpdate {
    /// Its version.
    pub(crate) version: String,
    /// What changed, as the manifest says it: in the check's `locale` when
    /// the manifest has it.
    pub(crate) notes: Option<String>,
    /// Where the user can get it by hand: the archive or APK, or a store's
    /// page on iOS and Android store builds. For `openUrl` when `canInstall`
    /// is false.
    pub(crate) url: String,
    /// Whether `downloadUpdate` and `installAndRestart` work here (`installOnQuit`
    /// is desktop only): a packaged desktop app installed where the user can
    /// write, or a packaged Android APK declaring `REQUEST_INSTALL_PACKAGES`
    /// when the manifest offers a verified APK (`sha256`). False on iOS,
    /// Android store bundles (`.aab`) / store links, and system packages.
    pub(crate) can_install: bool,
    /// Whether only the installed app is behind: the package this run's code
    /// came from is already this version or a later one, so the update
    /// brings a newer runtime and native shell, not newer app code. Apps that
    /// update by package can offer it as the quieter "update the app" step.
    pub(crate) shell: bool,
}

/// A newer build of the app's code, as a signed package.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub(crate) struct PackageUpdate {
    /// Its version (`nsh.json` `"version"`).
    pub(crate) version: String,
    /// Its build number, newer than the running one.
    pub(crate) build: f64,
    /// What changed, as the manifest says it: in the check's `locale` when
    /// the manifest has it.
    pub(crate) notes: Option<String>,
    /// Its size in bytes, when the manifest says it.
    pub(crate) size: Option<f64>,
}

/// Options of `checkForExtension`.
#[derive(Debug, Clone, Default, JsObject)]
#[non_exhaustive]
pub(crate) struct ExtensionCheckOptions {
    /// As `checkForUpdate`'s: the language `notes` is in, when the
    /// manifest has it.
    pub(crate) locale: Option<String>,
    /// The extension's manifest (its `"package"` is the newer build), for an
    /// app whose `nsh.json` lets its code name it (`"extensions": {
    /// "source": "runtime" }`). HTTPS, or plain HTTP with `"allowHttp":
    /// true`, which keeps the feed's files and redirects on its origin. The
    /// manifest's signature is checked against the app's `publicKey`, and the
    /// package's against `extensions.roots`.
    pub(crate) url: Option<String>,
}

/// A newer build of an extension, as a signed package.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub(crate) struct ExtensionUpdate {
    /// The extension's id.
    pub(crate) id: String,
    /// Its version.
    pub(crate) version: String,
    /// Its build number, newer than the installed one.
    pub(crate) build: f64,
    /// What changed, as the manifest says it: in the check's `locale` when
    /// the manifest has it.
    pub(crate) notes: Option<String>,
    /// Its size in bytes, when the manifest says it.
    pub(crate) size: Option<f64>,
}

/// An extension package installed for the app.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub(crate) struct InstalledExtension {
    /// Its id.
    pub(crate) id: String,
    /// Its version.
    pub(crate) version: String,
    /// Its build number.
    pub(crate) build: f64,
    /// The API of the app it was built for (`"1.2"`).
    pub(crate) api: String,
    /// `"running"`: loaded. `"trial"`: loaded for the first time, rolled
    /// back if it fails before it proves it runs. `"incompatible"`: not
    /// loaded, built for another API of the app. `"failed"`: its activation
    /// threw.
    pub(crate) state: super::ExtensionState,
}

/// The signed package this run's code came from.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub(crate) struct RunningPackage {
    /// Its version (`nsh.json` `"version"`).
    pub(crate) version: String,
    /// Its build number.
    pub(crate) build: f64,
}

/// The installed app the code runs in, and the runtime built into it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub(crate) struct ShellInfo {
    /// The installed app's version as it was packaged (`nsh.json`
    /// `"version"`; on iOS its `CFBundleShortVersionString`).
    pub(crate) version: Option<String>,
    /// The installed app's build number as it was packaged (`nsh.json`
    /// `"build"`; on iOS its `CFBundleVersion`).
    pub(crate) build: Option<f64>,
    /// The version of the NSH runtime built into the installed app.
    pub(crate) nsh_version: String,
    /// Whether the installed app runs signed packages of its code
    /// (`checkForPackage`): its launcher runs them and its `nsh.json` trusts
    /// package roots.
    pub(crate) packages: bool,
}

impl ShellInfo {
    /// From the shipped update configuration (`nsh-updater.json`), if any,
    /// and whether the launcher runs packages.
    fn new(config: Option<&[u8]>, runs_packages: bool) -> ShellInfo {
        // (version, build, trusts package roots); nothing updates on the web
        #[cfg(all(not(target_arch = "wasm32"), feature = "updater"))]
        let shipped = config
            .and_then(|bytes| nsh_updater::Config::parse(bytes).ok())
            .map(|config| {
                let roots = !config.package_roots().is_empty();
                (config.version, config.build.unwrap_or(1), roots)
            });
        #[cfg(any(target_arch = "wasm32", not(feature = "updater")))]
        let shipped: Option<(String, u64, bool)> = config.and(None);
        ShellInfo {
            version: shipped.as_ref().map(|(version, _, _)| version.clone()),
            build: shipped.as_ref().map(|(_, build, _)| *build as f64),
            nsh_version: env!("CARGO_PKG_VERSION").to_owned(),
            packages: runs_packages && shipped.is_some_and(|(_, _, roots)| roots),
        }
    }
}

/// Checking for a newer version of the app and installing it.
#[module]
pub(crate) struct Updater;

#[module(flat)]
impl Updater {
    /// Asks the source in `nsh.json`'s `"updater"` for a newer version:
    /// its `url` or `github`, or with `channel`, the manifest of that name
    /// in its `"channels"`. With `url`, asks that manifest instead, if
    /// the app opts in with `"updater": { "source": "runtime" }`.
    /// Resolves with the update, or `null` when the app is up to date, has
    /// no `"updater"`, or runs where apps do not update (the web or a
    /// development run). Rejects when the source is unreachable, the
    /// manifest has an invalid signature, or the options are unacceptable
    /// (for example, passing both `url` and `channel`). `downloadUpdate`,
    /// `installAndRestart` and `installOnQuit` use what the last check
    /// found, whichever source. One check, download or install runs at a
    /// time: a call made while a check runs waits for it, one made while a
    /// download or an install runs rejects.
    pub(crate) fn check_for_update(
        options: Option<UpdateCheckOptions>,
        sys: System,
    ) -> Later<Option<AppUpdate>> {
        Later::new(native::check(sys, options.unwrap_or_default()))
    }

    /// Downloads the update the last `checkForUpdate` found and checks it
    /// against the manifest, calling `onProgress` as bytes arrive. An
    /// interrupted transfer keeps its partial file keyed to the asset and
    /// resumes on the next call when the host supports HTTP `Range` requests,
    /// starting over when the server ignores the range or the file does not
    /// match. Transient network failures are retried within the call.
    /// `signal` cancels it: the promise rejects with an `AbortError` and the
    /// partial file is deleted. A call made while a cancelled transfer
    /// still winds down (a stalled server, up to its 60-second timeout)
    /// waits for it. Rejects with `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` when
    /// it found none or `canInstall` is false, and when the download fails
    /// or does not match.
    pub(crate) fn download_update(
        #[args(progress)] on_progress: Option<Callback<UpdateProgress>>,
        options: Option<DownloadUpdateOptions>,
        sys: System,
    ) -> Later<()> {
        let on_progress = on_progress.map(|callback| {
            Box::new(move |progress| callback.post(progress)) as Box<dyn Fn(UpdateProgress)>
        });
        let signal = options.and_then(|options| options.signal);
        Later::new(native::download(sys, on_progress, signal))
    }

    /// Replaces the installed app with the downloaded update and restarts
    /// it. On the desktop this swaps the app on disk and restarts it as
    /// `Application.restart()` does (settling only on failure). On Android
    /// this validates the downloaded APK, prompts for "Install unknown apps"
    /// permission in system settings if needed, and launches the system
    /// package installer, resolving once the installer opens. Rejects with
    /// `ERR_NSH_UPDATE_NOT_DOWNLOADED` if the selected update still needs
    /// downloading, `ERR_NSH_UPDATE_PERMISSION_REQUIRED` on Android if the
    /// user did not grant install permission, or
    /// `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` if there is no installable
    /// update. A failed replacement leaves the app as it was.
    pub(crate) fn install_and_restart(sys: System) -> Later<()> {
        Later::new(native::install(sys, None))
    }

    /// Replaces the installed app with the downloaded update when the app
    /// quits, without starting it again: the user's next start opens the
    /// new version. The update is unpacked and checked now, as
    /// `installAndRestart` checks it, and the promise resolves once it
    /// waits; quitting then only moves it into place. Rejects with
    /// `ERR_NSH_UPDATE_NOT_DOWNLOADED` if the selected update still needs
    /// downloading, or `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` if there is no
    /// installable update. A refused update leaves the app as it was.
    /// Calling it again replaces what waits, and `installAndRestart`
    /// installs at once instead. Only a quit of the app installs it: if the
    /// app ends otherwise (a crash, being killed), it is gone, and the next
    /// `checkForUpdate` offers the update again. When moving it into place
    /// fails as the app quits (the app was moved meanwhile, say), the app
    /// stays as it was and quits all the same, the failure logged.
    pub(crate) fn install_on_quit(sys: System) -> Later<()> {
        Later::new(native::install_on_quit(sys, None))
    }

    /// Checks for a newer version as `checkForUpdate` does and asks the
    /// user about it in NSH's built-in prompt, as macOS apps' Sparkle does:
    /// the version, its notes and Skip This Version, Remind Me Later and
    /// Install Update, then the download's progress and Install and
    /// Relaunch or Install on Quit. Where the app cannot install itself
    /// (`canInstall` false: iOS, Android) Install Update opens the update's
    /// `url`. The user's Skip This Version and "Automatically download and
    /// install updates" are kept in the app's data directory: a `quiet`
    /// check (at startup, in the background) shows nothing for a skipped
    /// version, and installs an update as the app quits without asking
    /// once the user chose to; it shows nothing either when the app is up
    /// to date or the check fails. Without `quiet` (a "Check for Updates…"
    /// menu item) the user hears that too, after any check in progress; while
    /// an update downloads or installs, the prompt comes back or an alert
    /// says so. Resolves once the prompt shows, or there is nothing to show;
    /// never rejects.
    pub(crate) fn prompt_for_update(
        options: Option<UpdatePromptOptions>,
        sys: System,
    ) -> Later<()> {
        let options = options.unwrap_or_default();
        Later::new(async move {
            let prompts = sys.locals.get();
            prompt::run(sys, prompts, options).await;
            Ok::<_, JsError>(())
        })
    }

    /// Asks the source in `nsh.json`'s `"updater"` for a newer build of the
    /// app's code: a signed package newer than the running build (the
    /// running package's, else the one the app shipped with) that this
    /// app runs: its runtime, the Rust nshm it links and the runtime parts
    /// it was built with meet what the feed entry says the package needs
    /// (an entry this app cannot run gives `null`, and the reason is
    /// logged). With `url`, asks that manifest instead, when the
    /// app lets its code choose (`updater.source` or
    /// `updater.packages.source` set to `"runtime"`). Resolves with it,
    /// or `null` when there is none, the
    /// app trusts no package roots (`"updater": { "packages": { "roots" } }`)
    /// or runs where apps do not update (the web, a development run).
    /// Rejects as `checkForUpdate` does, and for a `url` the package does
    /// not let the app choose, or without one when the package names no
    /// source of its own.
    pub(crate) fn check_for_package(
        options: Option<PackageCheckOptions>,
        sys: System,
    ) -> Later<Option<PackageUpdate>> {
        let options = options.unwrap_or_default();
        Later::new(native::check_package(sys, options.locale, options.url))
    }

    /// Downloads the package the last `checkForPackage` found, checks it
    /// against the manifest and verifies it as the app's next start will:
    /// signed by a release key a trusted root certifies, for this app, newer
    /// than the running build, for this runtime. It then runs from the
    /// app's next start (`restartToPackage`). Calls `onProgress` as bytes
    /// arrive. An interrupted transfer keeps its partial file keyed to the
    /// package and resumes on the next call when the host supports HTTP
    /// `Range` requests, starting over when the server ignores the range or
    /// the file does not match. Transient network failures are retried
    /// within the call. Rejects with
    /// `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` when the check found none, and
    /// with an error saying why when the download fails or the package is
    /// refused (a refused package leaves nothing behind).
    pub(crate) fn download_package(
        #[args(progress)] on_progress: Option<Callback<UpdateProgress>>,
        sys: System,
    ) -> Later<()> {
        Later::new(native::download_package(sys, on_progress))
    }

    /// Restarts the app into the downloaded package: this run ends as when
    /// the user quits the app, then the package's starts, so the promise
    /// settles only on failure. On desktops the app starts again as
    /// `Application.restart()` does. On iOS and Android, where an app cannot
    /// start itself, the package takes this run's place in the same process
    /// and view: the app's state is gone, what it stored stays, and it
    /// begins at its first screen. While another view of the same process
    /// runs the app too, it rejects there with
    /// `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` and the package runs from the
    /// app's next start. With the updater enabled, rejects with
    /// `ERR_NSH_UPDATE_NOT_DOWNLOADED` if there is no downloaded package.
    pub(crate) fn restart_to_package(sys: System) -> Later<()> {
        Later::new(native::restart_to_package(sys))
    }

    /// The signed package this run's code came from: its version and build;
    /// `null` for the code the app shipped with.
    pub(crate) fn running_package(sys: System) -> Option<RunningPackage> {
        let running = sys.updater.as_ref()?.running_package()?;
        Some(RunningPackage {
            version: running.version,
            build: running.build as f64,
        })
    }

    /// Asks a feed for a newer build of extension `id` (installed or not): a
    /// signed package of it newer than the installed build that this runtime
    /// runs. The feed is `url`, which the app's code may name when its
    /// `nsh.json` lets it (`"extensions": { "source": "runtime" }`).
    /// Resolves with it, or `null` when there is none, the app runs no
    /// extensions (`nsh.json` `"extensions"`) or runs where apps do not
    /// update (the web, a development run). Rejects for an id that is no
    /// extension id, a `url` the app does not let its code name, a manifest
    /// of another extension, and as `checkForPackage` does.
    /// `downloadExtension` downloads what it found.
    pub(crate) fn check_for_extension(
        id: String,
        options: Option<ExtensionCheckOptions>,
        sys: System,
    ) -> Later<Option<ExtensionUpdate>> {
        let options = options.unwrap_or_default();
        Later::new(native::check_extension(
            sys,
            id,
            options.locale,
            options.url,
        ))
    }

    /// Downloads the build `checkForExtension` found (`available`, its
    /// result), checks it against the manifest and verifies it as the app's
    /// next start will: signed by a release key the app's extension roots
    /// certify, for this app and an API it offers, newer than the installed
    /// build, for this runtime. It then runs from the app's next start
    /// (extensions do not unload: the running build stays until then).
    /// Calls `onProgress` as bytes arrive; an interrupted transfer resumes as
    /// `downloadPackage`'s does. Rejects with
    /// `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` when no check found that build,
    /// and with an error saying why when the download fails or the package
    /// is refused (a refused package leaves nothing behind).
    pub(crate) fn download_extension(
        available: ExtensionUpdate,
        #[args(progress)] on_progress: Option<Callback<UpdateProgress>>,
        sys: System,
    ) -> Later<()> {
        Later::new(native::download_extension(sys, available, on_progress))
    }

    /// The extension packages installed for the app, by id, as this run's
    /// launcher found them: those it loaded (`"running"`, `"trial"`,
    /// `"failed"` once activating threw) and those it did not
    /// (`"incompatible"`). Empty for an app that runs no extensions and
    /// where apps do not update (the web, a development run).
    pub(crate) fn installed_extensions(sys: System) -> Vec<InstalledExtension> {
        let Some(host) = sys.updater.as_ref() else {
            return Vec::new();
        };
        let mut installed: Vec<InstalledExtension> = host
            .installed_extensions()
            .into_iter()
            .map(|info| InstalledExtension {
                id: info.id,
                version: info.version,
                build: info.build as f64,
                api: info.api,
                state: info.state,
            })
            .collect();
        installed.sort_by(|a, b| a.id.cmp(&b.id));
        installed
    }

    /// The installed app this code runs in, its shell: the version and build
    /// it was packaged with (on iOS its `CFBundleShortVersionString` and
    /// `CFBundleVersion`), the NSH runtime built into it (`nshVersion`) and
    /// whether it runs signed packages. A package replaces the app's code,
    /// not its shell: `runningPackage()` says which code runs, this what runs
    /// it. `version` and `build` are `null` for an app without `"updater"`
    /// in `nsh.json`, and where apps do not update (the web, a development
    /// run); `packages` is false there.
    pub(crate) fn shell_info(sys: System) -> ShellInfo {
        let host = sys.updater.as_ref();
        ShellInfo::new(
            host.and_then(|host| host.config()).as_deref(),
            host.is_some_and(|host| host.runs_packages()),
        )
    }
}

mod abort;
mod prompt;

use abort::AbortSignal;
pub use prompt::{UpdatePrompt, UpdatePromptOptions, prompt_for_update, set_update_presenter};

/// Why no package can be downloaded.
fn no_package() -> JsError {
    JsError::Error("no package to download: checkForPackage found none".into())
        .with_code(codes::UNAVAILABLE)
}

/// What a download its `signal` stopped rejects with, as Node's `AbortError`.
fn aborted() -> JsError {
    JsError::Error("the download was aborted".into())
        .with("name", "AbortError")
        .with_code("ABORT_ERR")
}

/// Why nothing can be downloaded or installed.
fn unavailable() -> JsError {
    JsError::Error(
        "no update this run can install: check `canInstall` of `checkForUpdate`'s update, or \
         send the user to its `url`"
            .into(),
    )
    .with_code(codes::UNAVAILABLE)
}

#[cfg(all(not(target_arch = "wasm32"), feature = "updater"))]
mod native {
    use std::{collections::BTreeMap, rc::Weak};

    use nsh_updater::{Available, Config};

    use super::*;

    /// What the VM's last check found and its download left, the
    /// operation in progress, and the package the last package check
    /// found.
    #[derive(Default)]
    struct Found(
        RefCell<Option<Rc<Pending>>>,
        Cell<Option<Kind>>,
        RefCell<Option<Arc<PendingPackage>>>,
        /// What the last `checkForExtension` of each extension found.
        RefCell<BTreeMap<String, Arc<PendingExtension>>>,
        /// Tells the calls that wait for a check that it ended.
        tokio::sync::Notify,
    );

    /// A build of an extension `checkForExtension` found.
    struct PendingExtension {
        host: Arc<dyn UpdaterHost>,
        available: nsh_updater::AvailablePackage,
        /// The extension's directory under the app's updates directory.
        dir: PathBuf,
        /// The app's updates directory.
        updates: PathBuf,
        roots: Vec<String>,
        installed_build: u64,
    }

    /// A package the last `checkForPackage` found.
    struct PendingPackage {
        host: Arc<dyn UpdaterHost>,
        available: nsh_updater::AvailablePackage,
        /// The app's updates directory.
        dir: PathBuf,
        app_id: String,
        roots: Vec<String>,
        running_build: u64,
    }

    /// What the operation in progress does.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        /// Asks a source what is new.
        Check,
        /// Downloads or installs what a check found.
        Update,
    }

    struct Operation<'a>(&'a Found);

    impl Drop for Operation<'_> {
        fn drop(&mut self) {
            self.0.1.set(None);
            self.0.4.notify_waiters();
        }
    }

    /// Starts an operation, one at a time. It waits for a check to end
    /// first: checks are short, and the app often starts them without the
    /// user (at startup), whose own request must not fail because of one. A
    /// download or an install takes as long as it takes: refused at once.
    async fn begin(found: &Found, kind: Kind) -> Result<Operation<'_>, JsError> {
        loop {
            match found.1.get() {
                None => {
                    found.1.set(Some(kind));
                    return Ok(Operation(found));
                }
                Some(Kind::Check) => found.4.notified().await,
                Some(Kind::Update) => {
                    return Err(JsError::Error(
                        "an update operation is already in progress".into(),
                    ));
                }
            }
        }
    }

    /// Refuses a download whose update a check meanwhile replaced.
    fn changed() -> JsError {
        JsError::Error("a check found that the update changed: check for it again".into())
    }

    /// Whether an update downloads or installs now.
    pub(super) fn updating(sys: &System) -> bool {
        sys.locals.get::<Found>().1.get() == Some(Kind::Update)
    }

    /// Completion barrier for a blocking transfer that is still winding down
    /// after its awaiting future was aborted or dropped.
    struct WindingDown {
        done: std::sync::atomic::AtomicBool,
        ended: AbortSignal,
    }

    impl WindingDown {
        fn new() -> Self {
            Self {
                done: std::sync::atomic::AtomicBool::new(false),
                ended: AbortSignal::default(),
            }
        }

        async fn wait(&self) {
            self.ended.wait().await;
        }
    }

    /// Process-wide winding-down transfers keyed by their normalized updates
    /// directory, so separate [`System`] instances (such as consecutive Rust
    /// [`prompt_for_update`] calls) wait on the same partial files.
    static WINDING_DOWN: std::sync::Mutex<BTreeMap<PathBuf, Vec<Arc<WindingDown>>>> =
        std::sync::Mutex::new(BTreeMap::new());

    fn normalize_dir(dir: &std::path::Path) -> PathBuf {
        dir.components().collect()
    }

    /// Marks a blocking transfer complete, removes it from [`WINDING_DOWN`]
    /// (pruning empty entries), and wakes any waiting callers.
    struct FinishTransfer {
        dir: PathBuf,
        handle: Arc<WindingDown>,
    }

    impl Drop for FinishTransfer {
        fn drop(&mut self) {
            {
                let mut map = WINDING_DOWN.lock().unwrap_or_else(|e| e.into_inner());
                self.handle
                    .done
                    .store(true, std::sync::atomic::Ordering::Release);
                if let Some(list) = map.get_mut(&self.dir) {
                    list.retain(|entry| !Arc::ptr_eq(entry, &self.handle));
                    if list.is_empty() {
                        map.remove(&self.dir);
                    }
                }
            }
            self.handle.ended.abort();
        }
    }

    /// Waits for any winding-down transfer in `dir` to end, aborting early if
    /// `signal` aborts. Never holds [`WINDING_DOWN`] across `.await`.
    async fn wound_down_signal(dir: &std::path::Path, signal: &AbortSignal) -> Result<(), JsError> {
        if signal.aborted() {
            return Err(aborted());
        }
        let key = normalize_dir(dir);
        loop {
            let pending = {
                let map = WINDING_DOWN.lock().unwrap_or_else(|e| e.into_inner());
                map.get(&key).cloned().unwrap_or_default()
            };
            if pending.is_empty() {
                return Ok(());
            }
            for handle in pending {
                tokio::select! {
                    biased;
                    () = handle.wait() => {}
                    () = signal.wait() => return Err(aborted()),
                }
            }
        }
    }

    /// Waits for any winding-down transfer in `dir` to end: until then it may
    /// still write or delete the files an install reads.
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows,
        target_os = "android"
    ))]
    async fn wound_down(dir: &std::path::Path) {
        let key = normalize_dir(dir);
        loop {
            let pending = {
                let map = WINDING_DOWN.lock().unwrap_or_else(|e| e.into_inner());
                map.get(&key).cloned().unwrap_or_default()
            };
            if pending.is_empty() {
                return;
            }
            for handle in pending {
                handle.wait().await;
            }
        }
    }

    /// Resolves the updates directory key matching [`Pending::dir`] for
    /// `prepare_install`, `install`, and `install_on_quit`.
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows,
        target_os = "android"
    ))]
    fn updates_dir(sys: &System, update: Option<&Rc<Pending>>) -> Option<PathBuf> {
        update
            .map(|pending| pending.dir.clone())
            .or_else(|| found(sys).map(|pending| pending.dir.clone()))
            .or_else(|| sys.data_dir.as_ref().map(|dir| dir.join(UPDATES)))
    }

    /// Whether a blocking transfer should stop (either because the caller's
    /// [`AbortSignal`] aborted or because the awaiting future dropped).
    trait StopSignal {
        fn stopped(&self) -> bool;
    }

    impl StopSignal for AbortSignal {
        fn stopped(&self) -> bool {
            self.aborted()
        }
    }

    /// Separates stopping a blocking transfer on future drop (`stop`) from an
    /// explicit caller `AbortSignal` (`signal`), which also deletes partial
    /// files on disk.
    struct TransferStop<'a> {
        stop: &'a AbortSignal,
        signal: &'a AbortSignal,
    }

    impl TransferStop<'_> {
        fn caller_aborted(&self) -> bool {
            self.signal.aborted()
        }
    }

    impl StopSignal for TransferStop<'_> {
        fn stopped(&self) -> bool {
            self.stop.aborted() || self.signal.aborted()
        }
    }

    impl crate::element::Local for Found {}

    /// An app update a check found, and its download.
    pub(super) struct Pending {
        host: Arc<dyn UpdaterHost>,
        available: Available,
        dir: PathBuf,
        archive: RefCell<Option<Archive>>,
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        installation: nsh_updater::install::Installation,
    }

    /// A downloaded archive and what the manifest says of it. Its install
    /// checks it again: the file may wait on disk for long.
    #[derive(Debug, Clone)]
    #[cfg_attr(
        not(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows,
            target_os = "android"
        )),
        allow(dead_code)
    )]
    struct Archive {
        path: PathBuf,
        /// Its SHA-256: the release's, or the one a patch makes. Without one
        /// it does not install.
        sha256: Option<String>,
        /// Its size, when the manifest says it (not for what a patch makes).
        size: Option<u64>,
    }

    /// Runs `work` off the engine thread.
    async fn blocking<T: Send + 'static>(
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, JsError> {
        super::super::fs::blocking(move || work().map_err(JsError::Error)).await
    }

    pub(super) async fn check(
        sys: System,
        options: UpdateCheckOptions,
    ) -> Result<Option<AppUpdate>, JsError> {
        let found = sys.locals.get::<Found>();
        let _operation = begin(&found, Kind::Check).await?;
        // A failed check keeps what the last one found, and its download: a
        // network blip must not lose a verified archive waiting for a restart.
        let Some(host) = sys.updater.clone() else {
            *found.0.borrow_mut() = None;
            return Ok(None);
        };
        let worker = host.clone();
        let checked = blocking(move || {
            let Some(bytes) = worker.config() else {
                return Ok(None);
            };
            let config = Config::parse(&bytes).map_err(|e| e.to_string())?;
            // Only the source changes: the id, version and key are the
            // package's, and the installation is found by its own file.
            let config = match (options.url.as_deref(), options.channel.as_deref()) {
                (Some(_), Some(_)) => return Err("checkForUpdate: pass either url or channel".into()),
                (Some(url), None) => config.app_feed(url).map_err(|e| e.to_string())?,
                (None, Some(name)) => config.channel(name).map_err(|e| e.to_string())?,
                (None, None) if config.has_source() => config,
                (None, None) => return Err(
                    "no update source: set github or url in nsh.json, or pass url to checkForUpdate with updater.source set to \"runtime\""
                        .into(),
                ),
            };
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "macos",
                windows
            ))]
            if let Some(installation) =
                nsh_updater::install::Installation::current(&config.id, &bytes)
            {
                // Windows leftovers also need removal when no newer update exists.
                installation.remove_leftovers();
            }
            let manifest = get_all(&*worker, &config.manifest_url())?;
            let signature = match config.signature_url() {
                Some(url) => Some(get_all(&*worker, &url)?),
                None => None,
            };
            #[cfg(target_os = "android")]
            let (available, direct_apk) = {
                let direct_apk = android_updater().is_some_and(|android| android.can_install(&bytes));
                let available = select_android_update(
                    &config,
                    &manifest,
                    signature.as_deref(),
                    direct_apk,
                    std::env::consts::ARCH,
                )
                .map_err(|e| e.to_string())?;
                (available, direct_apk)
            };
            #[cfg(not(target_os = "android"))]
            let (available, direct_apk) = (
                config
                    .check(&manifest, signature.as_deref(), &nsh_updater::platform())
                    .map_err(|e| e.to_string())?,
                false,
            );
            let running = worker.running_package();
            Ok(available.map(|mut available| {
                let shell = package_covers(running.as_ref(), &available.version);
                if let Some(notes) = localized(&*worker, &available.localized_notes, options.locale)
                {
                    available.notes = Some(notes);
                }
                (bytes, config, available, shell, direct_apk)
            }))
        })
        .await?;
        let Some((bytes, config, available, shell, direct_apk)) = checked else {
            *found.0.borrow_mut() = None;
            #[cfg(target_os = "android")]
            {
                let updates_dir = sys.data_dir.as_ref().map(|dir| dir.join(UPDATES));
                let staging_dir = android_updater().and_then(|android| android.staging_dir());
                if updates_dir.is_some() || staging_dir.is_some() {
                    let in_use = archives_in_use();
                    let _ = blocking(move || {
                        if let Some(dir) = updates_dir {
                            cleanup_stale_downloads(&dir, "", "", &in_use);
                        }
                        if let Some(dir) = staging_dir {
                            nsh_updater::apk::prune_staged_apks(&dir, None);
                        }
                        Ok(())
                    })
                    .await;
                }
            }
            return Ok(None);
        };
        // Desktops and packaged Android APKs install updates (`can_install` below).
        #[cfg_attr(
            not(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "macos",
                windows,
                target_os = "android"
            )),
            allow(unused_mut)
        )]
        let mut update = AppUpdate {
            version: available.version.clone(),
            notes: available.notes.clone(),
            url: available.url.clone(),
            can_install: false,
            shell,
        };
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        {
            let id = config.id.clone();
            let installation = blocking(move || {
                Ok(nsh_updater::install::Installation::current(&id, &bytes)
                    .filter(|installation| installation.can_install()))
            })
            .await?;
            let mut found = found.0.borrow_mut();
            if let (Some(installation), Some(dir), true) = (
                installation,
                sys.data_dir.clone(),
                available.sha256.is_some(),
            ) {
                update.can_install = true;
                // Rechecking the same asset keeps its download. A change
                // of source must also replace the URLs used to fetch it.
                let same = found.as_ref().is_some_and(|pending| {
                    pending.available.version == available.version
                        && pending.available.sha256 == available.sha256
                        && pending.available.url == available.url
                        && pending.available.delta == available.delta
                });
                if !same {
                    *found = Some(Rc::new(Pending {
                        host,
                        available,
                        dir: dir.join("updates"),
                        archive: RefCell::new(None),
                        installation,
                    }));
                }
            } else {
                *found = None;
            }
        }
        #[cfg(target_os = "android")]
        {
            let _ = (&bytes, &config);
            let can_install = direct_apk && available.sha256.is_some();
            let mut found = found.0.borrow_mut();
            if let (true, Some(dir)) = (can_install, sys.data_dir.clone()) {
                update.can_install = true;
                let same = found.as_ref().is_some_and(|pending| {
                    pending.available.version == available.version
                        && pending.available.sha256 == available.sha256
                        && pending.available.url == available.url
                        && pending.available.delta == available.delta
                });
                if !same {
                    *found = Some(Rc::new(Pending {
                        host,
                        available,
                        dir: dir.join("updates"),
                        archive: RefCell::new(None),
                    }));
                }
            } else {
                *found = None;
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = direct_apk;
        #[cfg(not(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows,
            target_os = "android"
        )))]
        let _ = (bytes, config, host, &found);
        Ok(Some(update))
    }

    /// The app's display name and version as it was packaged
    /// (`nsh-updater.json`), when it has them.
    pub(super) async fn shipped(sys: &System) -> (Option<String>, Option<String>) {
        let Some(host) = sys.updater.clone() else {
            return (None, None);
        };
        let shipped = blocking(move || {
            Ok(host
                .config()
                .and_then(|bytes| Config::parse(&bytes).ok())
                .map(|config| (config.name, config.version)))
        })
        .await;
        match shipped {
            Ok(Some((name, version))) => (name, Some(version)),
            _ => (None, None),
        }
    }

    /// The notes in `locale` among `files`, downloaded and checked; `None`
    /// keeps the default notes, also when the file cannot be had: notes in
    /// another language must not fail a check.
    fn localized(
        host: &dyn UpdaterHost,
        files: &BTreeMap<String, nsh_updater::NotesFile>,
        locale: Option<String>,
    ) -> Option<String> {
        let file = nsh_updater::notes_for(files, &locale?)?;
        let opened = get_all(host, &file.url)
            .and_then(|bytes| nsh_updater::open_notes(file, bytes).map_err(|e| e.to_string()));
        match opened {
            Ok(notes) => Some(notes),
            Err(e) => {
                log::warn!("updater: notes: {e}");
                None
            }
        }
    }

    /// A small file, whole. A manifest is a few kilobytes.
    fn get_all(host: &dyn UpdaterHost, url: &str) -> Result<Vec<u8>, String> {
        const MAX: usize = 1 << 20;
        let mut bytes = Vec::new();
        host.get(url, 0, &mut |_, chunk, _| {
            if bytes.len() + chunk.len() > MAX {
                return Err("over 1 MiB".to_owned());
            }
            bytes.extend_from_slice(chunk);
            Ok(())
        })
        .map_err(|e| format!("{url}: {e}"))?;
        Ok(bytes)
    }

    /// The update the last check found, when the app can install it. The next
    /// check replaces it; what holds on to it keeps the same update.
    pub(super) fn found(sys: &System) -> Option<Rc<Pending>> {
        sys.locals.get::<Found>().0.borrow().clone()
    }

    fn pending(sys: &System) -> Result<Rc<Pending>, JsError> {
        found(sys).ok_or_else(unavailable)
    }

    crate::pooled_thread_local! {
        /// The updates downloaded on the engine's thread that a VM's last
        /// check or an open prompt may still install.
        static DOWNLOADED: RefCell<Vec<Weak<Pending>>> = const { RefCell::new(Vec::new()) };
    }

    /// The archives a download of another update must not delete.
    fn archives_in_use() -> Vec<PathBuf> {
        DOWNLOADED.with_borrow_mut(|downloaded| {
            downloaded.retain(|update| update.strong_count() > 0);
            let updates = downloaded.iter().filter_map(Weak::upgrade);
            updates
                .filter_map(|update| Some(update.archive.borrow().as_ref()?.path.clone()))
                .collect()
        })
    }

    /// Safe filename fragment keying a partial or verified download to the
    /// asset's manifest SHA-256: lowercase hex as-is for normal hashes, or
    /// hashed otherwise so an unusual manifest field can never escape `dir`.
    fn part_key(sha256: &str) -> String {
        if !sha256.is_empty() && sha256.len() <= 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            sha256.to_ascii_lowercase()
        } else {
            nsh_updater::sha256(sha256.as_bytes())
        }
    }

    /// Removes stale `download-*` files in `dir` that neither belong to the
    /// asset currently being downloaded nor are `in_use` (leaving OTA package
    /// files untouched).
    fn cleanup_stale_downloads(
        dir: &std::path::Path,
        keep_part: &str,
        keep_dest: &str,
        in_use: &[PathBuf],
    ) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with("download-")
                && name != keep_part
                && name != keep_dest
                && name.strip_suffix(".lock") != Some(keep_part)
                && !in_use.contains(&entry.path())
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// Removes stale OTA `.part` files in `dir` that do not match `keep_part`
    /// (including legacy `next.nshpkg.part`), leaving `next.nshpkg`,
    /// `trying.nshpkg`, `current.nshpkg`, `trust/` and `packages/` untouched.
    fn cleanup_stale_package_parts(dir: &std::path::Path, keep_part: &str) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let legacy = name == format!("{NEXT}.part");
            let other = name.starts_with("next-")
                && (name.ends_with(".nshpkg.part") || name.ends_with(".nshpkg.part.lock"));
            if (legacy || other)
                && name != keep_part
                && name.strip_suffix(".lock") != Some(keep_part)
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// An [`nsh_updater::Download`] that counts what it took, so a kept
    /// `.part` file can be hashed again and resumed from its end.
    #[derive(Debug)]
    struct Download {
        check: nsh_updater::Download,
        received: u64,
    }

    impl Download {
        fn new(sha256: &str, size: Option<u64>) -> Download {
            Download {
                check: nsh_updater::Download::new(sha256, size),
                received: 0,
            }
        }

        /// Seeded with the bytes already in `partial`; fails if they exceed
        /// the manifest's size or cannot be read.
        fn resume(
            sha256: &str,
            size: Option<u64>,
            partial: &mut impl std::io::Read,
        ) -> Result<Download, String> {
            let mut download = Download::new(sha256, size);
            let mut buf = [0u8; 16 * 1024];
            loop {
                match partial.read(&mut buf) {
                    Ok(0) => return Ok(download),
                    Ok(n) => {
                        download.update(&buf[..n]).map_err(|e| e.to_string())?;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e.to_string()),
                }
            }
        }

        fn received(&self) -> u64 {
            self.received
        }

        fn update(&mut self, chunk: &[u8]) -> Result<u64, nsh_updater::Error> {
            self.received = self.check.update(chunk)?;
            Ok(self.received)
        }

        fn finish(self) -> Result<(), nsh_updater::Error> {
            self.check.finish()
        }
    }

    /// Opens an existing `.part` file and seeds a [`Download`] from it, or
    /// creates a fresh empty `.part` file when none exists or the existing one
    /// is unusable (for instance, larger than `size`). Returns the open file
    /// positioned at its end, the seeded [`Download`], and whether non-empty
    /// bytes were loaded from disk.
    fn open_or_create_part(
        part: &std::path::Path,
        sha256: &str,
        size: Option<u64>,
    ) -> Result<(std::fs::File, Download, bool), String> {
        use std::io::Seek as _;

        if let Ok(mut file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(part)
        {
            match Download::resume(sha256, size, &mut file) {
                Ok(check) => {
                    let received = check.received();
                    file.seek(std::io::SeekFrom::Start(received))
                        .map_err(|e| e.to_string())?;
                    file.set_len(received).map_err(|e| e.to_string())?;
                    return Ok((file, check, received > 0));
                }
                Err(_) => {
                    drop(file);
                    let _ = std::fs::remove_file(part);
                }
            }
        }
        let (file, check) = reset_part(part, sha256, size)?;
        Ok((file, check, false))
    }

    /// Removes any existing `part` and creates a fresh empty file beside a
    /// fresh [`Download`].
    fn reset_part(
        part: &std::path::Path,
        sha256: &str,
        size: Option<u64>,
    ) -> Result<(std::fs::File, Download), String> {
        let _ = std::fs::remove_file(part);
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(part)
            .map_err(|e| e.to_string())?;
        Ok((file, Download::new(sha256, size)))
    }

    struct DownloadTarget<'a> {
        host: &'a dyn UpdaterHost,
        url: &'a str,
        part: &'a std::path::Path,
        dest: &'a std::path::Path,
        remove_invalid_dest: bool,
        sha256: &'a str,
        size: Option<u64>,
    }

    enum TransferStep {
        /// Body reached EOF (`Full` or `Partial`); caller syncs, finishes and verifies.
        Finished {
            file: std::fs::File,
            check: Download,
            resumed: bool,
        },
        /// The existing partial file verified against the manifest and was
        /// moved into `dest` (`416` when the manifest omitted `size`).
        Completed,
        /// The existing partial file was discarded; caller restarts once from `0`.
        RestartFresh,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ResponseKind {
        None,
        Full,
        Partial,
        Unsatisfiable,
    }

    /// Streams one transfer pass (possibly multiple ranged slices if the host
    /// caps individual `206` responses) into `file`.
    fn transfer_into_part(
        target: &DownloadTarget<'_>,
        mut file: std::fs::File,
        mut check: Download,
        mut resumed: bool,
        progress: &mut impl FnMut(u64, Option<u64>) -> bool,
        verify: &impl Fn(&std::path::Path) -> Result<(), String>,
    ) -> Result<TransferStep, DownloadError> {
        use std::io::{Seek as _, Write as _};

        // Upper bound on server-capped `206` slices in one call.
        const MAX_RANGE_SLICES: usize = 1024;
        let mut slices = 0usize;

        loop {
            let offset = check.received();
            let mut kind = ResponseKind::None;
            let mut server_total: Option<u64> = None;
            let mut exceeded_size = false;
            // Set when the failure is ours (cancel, disk), not the network's.
            let mut local_failure = false;

            let transfer = target
                .host
                .get(target.url, offset, &mut |at, chunk, total| {
                    if chunk.is_empty() {
                        return Ok(());
                    }
                    if kind == ResponseKind::None {
                        if at == 0 {
                            kind = ResponseKind::Full;
                            if check.received() > 0 {
                                let reset = file
                                    .set_len(0)
                                    .and_then(|()| file.seek(std::io::SeekFrom::Start(0)));
                                if let Err(e) = reset {
                                    local_failure = true;
                                    return Err(e.to_string());
                                }
                                check = Download::new(target.sha256, target.size);
                                resumed = false;
                            }
                        } else if at == offset {
                            kind = ResponseKind::Partial;
                            // Show the kept bytes before the new ones arrive.
                            if !progress(offset, target.size.or(total)) {
                                local_failure = true;
                                return Err("download cancelled".to_owned());
                            }
                        } else {
                            return Err(format!("body starts at byte {at}, not {offset}"));
                        }
                        server_total = total;
                    } else if at != check.received() {
                        return Err(format!(
                            "body piece at byte {at}, expected {}",
                            check.received()
                        ));
                    }
                    let received = match check.update(chunk) {
                        Ok(received) => received,
                        Err(e) => {
                            exceeded_size = true;
                            return Err(e.to_string());
                        }
                    };
                    if let Err(e) = file.write_all(chunk) {
                        local_failure = true;
                        return Err(e.to_string());
                    }
                    if !progress(received, target.size.or(server_total)) {
                        local_failure = true;
                        return Err("download cancelled".to_owned());
                    }
                    Ok(())
                });
            // No body for a resumed request: the server could not satisfy
            // the range (`416`).
            if transfer.is_ok() && kind == ResponseKind::None && offset > 0 {
                kind = ResponseKind::Unsatisfiable;
            }

            if let Err(err) = transfer {
                let _ = file.flush();
                let received = check.received();
                drop(file);
                if exceeded_size {
                    let _ = std::fs::remove_file(target.part);
                    if resumed {
                        return Ok(TransferStep::RestartFresh);
                    }
                    return Err(err.into());
                }
                // Keep partial progress on transport / HTTP errors or cancellation
                // so the next call resumes; drop empty 0-byte placeholders.
                if received == 0 {
                    let _ = std::fs::remove_file(target.part);
                }
                let retryable = !local_failure && is_transient(&err);
                return Err(DownloadError {
                    message: err,
                    retryable,
                });
            }

            match kind {
                ResponseKind::Unsatisfiable => {
                    let received = check.received();
                    let _ = file.sync_all();
                    drop(file);
                    if offset > 0 && target.size.is_none_or(|s| s == received) {
                        // A `416` when the manifest omitted `size` can mean
                        // the partial file already holds the entire asset.
                        if check.finish().is_ok() {
                            if let Err(err) = verify(target.part) {
                                let _ = std::fs::remove_file(target.part);
                                return Err(err.into());
                            }
                            let _ = progress(received, target.size.or(Some(received)));
                            std::fs::rename(target.part, target.dest).map_err(|e| e.to_string())?;
                            return Ok(TransferStep::Completed);
                        }
                    }
                    let _ = std::fs::remove_file(target.part);
                    if resumed {
                        return Ok(TransferStep::RestartFresh);
                    }
                    return Err("HTTP 416".to_owned().into());
                }
                ResponseKind::Partial => {
                    let expected = target.size.or(server_total);
                    if check.received() > offset
                        && expected.is_some_and(|total| check.received() < total)
                        && slices < MAX_RANGE_SLICES
                    {
                        slices += 1;
                        continue;
                    }
                    return Ok(TransferStep::Finished {
                        file,
                        check,
                        resumed,
                    });
                }
                ResponseKind::Full => {
                    return Ok(TransferStep::Finished {
                        file,
                        check,
                        resumed,
                    });
                }
                ResponseKind::None => {
                    let received = check.received();
                    drop(file);
                    if received == 0 {
                        let _ = std::fs::remove_file(target.part);
                    }
                    return Err(DownloadError {
                        message: "empty response".to_owned(),
                        retryable: true,
                    });
                }
            }
        }
    }

    /// Locks `<part>.lock`, held until the returned file drops; fails at
    /// once when another download of the same asset holds it.
    fn lock_part(part: &std::path::Path) -> Result<std::fs::File, String> {
        let mut path = part.as_os_str().to_owned();
        path.push(".lock");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| e.to_string())?;
        try_lock_file(&file)?;
        Ok(file)
    }

    /// Takes an exclusive, non-blocking lock on `file`. Unix calls `flock`
    /// directly: `File::try_lock` returns `Unsupported` on Android (#6222),
    /// though its kernel has `flock`.
    #[cfg(unix)]
    fn try_lock_file(file: &std::fs::File) -> Result<(), String> {
        use std::os::fd::AsRawFd;
        // SAFETY: `file` owns a valid descriptor for the whole call.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::WouldBlock {
            Err("another download of this update is in progress".to_owned())
        } else {
            Err(err.to_string())
        }
    }

    /// Takes an exclusive, non-blocking lock on `file`. A platform without
    /// file locks downloads unguarded rather than failing every update.
    #[cfg(not(unix))]
    fn try_lock_file(file: &std::fs::File) -> Result<(), String> {
        match file.try_lock() {
            Ok(()) => Ok(()),
            Err(std::fs::TryLockError::WouldBlock) => {
                Err("another download of this update is in progress".to_owned())
            }
            Err(std::fs::TryLockError::Error(e)) if e.kind() == std::io::ErrorKind::Unsupported => {
                Ok(())
            }
            Err(std::fs::TryLockError::Error(e)) => Err(e.to_string()),
        }
    }

    /// Downloads `target.url` into `target.part` (resuming an existing partial
    /// file when present), verifies its size, SHA-256 and `verify`, and moves
    /// it atomically to `target.dest`.
    #[cfg(test)]
    fn download_resumable(
        target: &DownloadTarget<'_>,
        progress: impl FnMut(u64, Option<u64>) -> bool,
        verify: impl Fn(&std::path::Path) -> Result<(), String>,
    ) -> Result<(), String> {
        download_once(target, progress, verify).map_err(|e| e.message)
    }

    /// How [`download_with_retry`] backs off between attempts.
    #[derive(Clone, Copy)]
    struct RetryPolicy {
        /// Retries in a row without any new byte before giving up.
        attempts: u32,
        /// First wait; doubles per retry without progress, capped at 16x.
        backoff: std::time::Duration,
    }

    impl RetryPolicy {
        const DEFAULT: Self = Self {
            attempts: 5,
            backoff: std::time::Duration::from_secs(1),
        };
    }

    /// [`download_resumable`] that retries transient network failures
    /// (resets, stalls, truncated bodies, `5xx`, `408`, `429`) from the
    /// bytes already on disk, so a flaky link does not need the app to call
    /// `download` again. The attempt budget resets whenever a pass made
    /// progress; cancellation, verification and `4xx` errors fail at once.
    /// `cancel` also cuts a wait between attempts short.
    fn download_with_retry(
        target: &DownloadTarget<'_>,
        policy: RetryPolicy,
        cancel: &impl StopSignal,
        mut progress: impl FnMut(u64, Option<u64>) -> bool,
        verify: impl Fn(&std::path::Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut failures = 0u32;
        let mut furthest = 0u64;
        loop {
            if cancel.stopped() {
                return Err("download cancelled".to_owned());
            }
            let mut reached = 0u64;
            let result = download_once(
                target,
                |received, total| {
                    reached = reached.max(received);
                    progress(received, total)
                },
                &verify,
            );
            let err = match result {
                Ok(()) => return Ok(()),
                Err(err) if !err.retryable => return Err(err.message),
                Err(err) => err,
            };
            if reached > furthest {
                furthest = reached;
                failures = 0;
            }
            failures += 1;
            if failures > policy.attempts {
                return Err(err.message);
            }
            let wait = policy.backoff * (1u32 << (failures - 1).min(4));
            let until = std::time::Instant::now() + wait;
            loop {
                let left = until.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() || cancel.stopped() {
                    break;
                }
                std::thread::sleep(left.min(std::time::Duration::from_millis(50)));
            }
            // Let a cancellation made during the wait stop the retry.
            if cancel.stopped() || !progress(furthest, target.size) {
                return Err("download cancelled".to_owned());
            }
        }
    }

    /// Whether a transfer error from the host is worth retrying.
    fn is_transient(err: &str) -> bool {
        match err
            .strip_prefix("HTTP ")
            .and_then(|code| code.trim().parse::<u16>().ok())
        {
            Some(status) => status >= 500 || status == 408 || status == 429,
            None => !err.starts_with("redirect to non-HTTPS") && err != "too many redirects",
        }
    }

    struct DownloadError {
        message: String,
        retryable: bool,
    }

    impl From<String> for DownloadError {
        fn from(message: String) -> Self {
            Self {
                message,
                retryable: false,
            }
        }
    }

    fn download_once(
        target: &DownloadTarget<'_>,
        mut progress: impl FnMut(u64, Option<u64>) -> bool,
        verify: impl Fn(&std::path::Path) -> Result<(), String>,
    ) -> Result<(), DownloadError> {
        // One download of an asset at a time, also across processes: the
        // `.part` is shared, so a second one would interleave its bytes.
        let _lock = lock_part(target.part)?;
        // Fast path: the final file is already on disk and matches this asset.
        if let Ok(mut existing) = std::fs::File::open(target.dest) {
            let matched = Download::resume(target.sha256, target.size, &mut existing)
                .ok()
                .and_then(|check| {
                    let received = check.received();
                    check.finish().ok().map(|()| received)
                });
            drop(existing);
            if let Some(received) = matched {
                let _ = std::fs::remove_file(target.part);
                if let Err(err) = verify(target.dest) {
                    let _ = std::fs::remove_file(target.dest);
                    return Err(err.into());
                }
                let _ = progress(received, target.size.or(Some(received)));
                return Ok(());
            } else if target.remove_invalid_dest {
                let _ = std::fs::remove_file(target.dest);
            }
        }

        let (mut file, mut check, mut resumed) =
            open_or_create_part(target.part, target.sha256, target.size)?;

        // Fast path: a previous run wrote all expected bytes before crashing
        // or failing before the final rename.
        if resumed && target.size == Some(check.received()) {
            let received = check.received();
            drop(file);
            if check.finish().is_ok() {
                if let Err(err) = verify(target.part) {
                    let _ = std::fs::remove_file(target.part);
                    return Err(err.into());
                }
                let _ = progress(received, Some(received));
                std::fs::rename(target.part, target.dest).map_err(|e| e.to_string())?;
                return Ok(());
            }
            (file, check) = reset_part(target.part, target.sha256, target.size)?;
            resumed = false;
        }

        loop {
            match transfer_into_part(target, file, check, resumed, &mut progress, &verify)? {
                TransferStep::Completed => return Ok(()),
                TransferStep::RestartFresh => {
                    (file, check) = reset_part(target.part, target.sha256, target.size)?;
                    resumed = false;
                }
                TransferStep::Finished {
                    file: done_file,
                    check: done_check,
                    resumed: used_partial,
                } => {
                    let sync = done_file.sync_all().map_err(|e| e.to_string());
                    drop(done_file);
                    sync?;
                    if let Err(err) = done_check.finish() {
                        let _ = std::fs::remove_file(target.part);
                        if used_partial {
                            // The kept partial bytes or the remote file may have
                            // changed; fall back once to a clean full download.
                            (file, check) = reset_part(target.part, target.sha256, target.size)?;
                            resumed = false;
                            continue;
                        }
                        return Err(err.to_string().into());
                    }
                    if let Err(err) = verify(target.part) {
                        let _ = std::fs::remove_file(target.part);
                        return Err(err.into());
                    }
                    std::fs::rename(target.part, target.dest).map_err(|e| e.to_string())?;
                    return Ok(());
                }
            }
        }
    }

    pub(super) async fn download(
        sys: System,
        on_progress: Option<Box<dyn Fn(UpdateProgress)>>,
        signal: Option<AbortSignal>,
    ) -> Result<(), JsError> {
        let signal = signal.unwrap_or_default();
        if signal.aborted() {
            return Err(aborted());
        }
        let found = sys.locals.get::<Found>();
        let wanted = found.0.borrow().clone();
        let _operation = tokio::select! {
            operation = begin(&found, Kind::Update) => operation?,
            () = signal.wait() => return Err(aborted()),
        };
        // The check it waited for may have found another update than the one
        // the user accepted.
        if let Some(wanted) = wanted
            && !(found.0.borrow().as_ref()).is_some_and(|now| Rc::ptr_eq(now, &wanted))
        {
            return Err(changed());
        }
        transfer(pending(&sys)?, on_progress, signal).await
    }

    /// Downloads `update`, whatever later checks found.
    pub(super) async fn download_held(
        sys: System,
        update: Rc<Pending>,
        on_progress: Option<Box<dyn Fn(UpdateProgress)>>,
    ) -> Result<(), JsError> {
        let found = sys.locals.get::<Found>();
        let _operation = begin(&found, Kind::Update).await?;
        transfer(update, on_progress, AbortSignal::default()).await
    }

    /// The download of `pending`, in an operation its caller began.
    async fn transfer(
        pending: Rc<Pending>,
        on_progress: Option<Box<dyn Fn(UpdateProgress)>>,
        signal: AbortSignal,
    ) -> Result<(), JsError> {
        let dir_key = normalize_dir(&pending.dir);
        // A stopped or aborted download whose transfer is still winding down
        // (a stalled body notices only at the host's timeout) holds the
        // partial file's lock: wait for it before starting again.
        wound_down_signal(&dir_key, &signal).await?;
        if signal.aborted() {
            return Err(aborted());
        }
        let host = pending.host.clone();
        let dir = pending.dir.clone();
        let url = pending.available.url.clone();
        let expected = pending.available.sha256.clone();
        let sha256 = expected.clone().unwrap_or_default();
        let size = pending.available.size;
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        let delta = pending
            .available
            .delta
            .clone()
            .map(|delta| (delta, pending.installation.clone()));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        // Separate stop signal for future drops so partial files stay on disk
        // for resume unless the caller's own `signal` aborted.
        let stop = AbortSignal::default();
        let handle = Arc::new(WindingDown::new());
        let finish = FinishTransfer {
            dir: dir_key.clone(),
            handle: handle.clone(),
        };
        let worker_stop = stop.clone();
        let worker_signal = signal.clone();
        let in_use = archives_in_use();
        let mut work = std::pin::pin!(blocking(move || {
            let _finish = finish;
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let key = part_key(&sha256);
            let part_name = format!("download-{key}.part");
            let dest_name = format!("download-{key}");
            let part = dir.join(&part_name);
            let cancel = TransferStop {
                stop: &worker_stop,
                signal: &worker_signal,
            };
            let progress =
                |received, total| !cancel.stopped() && tx.send((received, total)).is_ok();
            let result = (|| {
                if cancel.stopped() {
                    return Err("download cancelled".to_owned());
                }
                cleanup_stale_downloads(&dir, &part_name, &dest_name, &in_use);
                // The patch from the running version first, the archive when
                // it cannot make the new app.
                #[cfg(any(
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "macos",
                    windows
                ))]
                if let Some((delta, installation)) = &delta {
                    match patched(
                        &*host,
                        installation,
                        &dir,
                        delta,
                        &in_use,
                        &cancel,
                        progress,
                    ) {
                        Ok(path) => {
                            return Ok(Archive {
                                path,
                                sha256: Some(delta.result.clone()),
                                size: None,
                            });
                        }
                        Err(e) if cancel.stopped() => return Err(e),
                        Err(e) => {
                            log::warn!("updater: downloading the whole app, the patch failed: {e}")
                        }
                    }
                }
                let dest = dir.join(&dest_name);
                let target = DownloadTarget {
                    host: &*host,
                    url: &url,
                    part: &part,
                    dest: &dest,
                    remove_invalid_dest: true,
                    sha256: &sha256,
                    size,
                };
                download_with_retry(&target, RetryPolicy::DEFAULT, &cancel, progress, |file| {
                    #[cfg(target_os = "android")]
                    {
                        nsh_updater::apk::validate_apk(file).map_err(|e| e.to_string())
                    }
                    #[cfg(not(target_os = "android"))]
                    {
                        let _ = file;
                        Ok(())
                    }
                })?;
                Ok(Archive {
                    path: dest,
                    sha256: expected,
                    size,
                })
            })();
            if result.is_err() && cancel.caller_aborted() {
                // Cancelled by the app's AbortSignal: start over next time.
                let _ = std::fs::remove_file(&part);
                remove_delta_parts(&dir);
            }
            result
        }));
        // Stops the blocking transfer (without aborting the caller's `signal`)
        // and records `handle` in `WINDING_DOWN` if this future is aborted or
        // dropped before `work` finishes.
        // Declared after `work` and `rx` so `stop.abort()` runs before `rx`
        // drops and `tx.send()` fails on the blocking thread.
        struct InFlight {
            dir: PathBuf,
            stop: AbortSignal,
            handle: Option<Arc<WindingDown>>,
        }

        impl Drop for InFlight {
            fn drop(&mut self) {
                if let Some(handle) = self.handle.take() {
                    self.stop.abort();
                    let mut map = WINDING_DOWN.lock().unwrap_or_else(|e| e.into_inner());
                    if !handle.done.load(std::sync::atomic::Ordering::Acquire) {
                        map.entry(self.dir.clone()).or_default().push(handle);
                    }
                }
            }
        }

        let mut in_flight = InFlight {
            dir: dir_key,
            stop,
            handle: Some(handle),
        };
        let post = |received: u64, total: Option<u64>| {
            if let Some(on_progress) = &on_progress {
                on_progress(UpdateProgress {
                    received: received as f64,
                    total: total.map(|t| t as f64),
                });
            }
        };
        let result = loop {
            tokio::select! {
                // A transfer that ended wins over a signal aborting
                // meanwhile; an abort over progress still queued.
                biased;
                result = &mut work => {
                    in_flight.handle = None;
                    break result;
                }
                () = signal.wait() => {
                    // The transfer stops at its next piece, retry or the
                    // host's stall timeout, and deletes its partial file.
                    return Err(aborted());
                }
                Some((received, total)) = rx.recv() => post(received, total),
            }
        };
        // The transfer may have failed on the cancel before the abort was seen.
        if result.is_err() && signal.aborted() {
            return Err(aborted());
        }
        while let Ok((received, total)) = rx.try_recv() {
            post(received, total);
        }
        let archive = result?;
        let path = archive.path.clone();
        if let Some(previous) = pending.archive.borrow_mut().replace(archive)
            && previous.path != path
        {
            let _ = std::fs::remove_file(previous.path);
        }
        DOWNLOADED.with_borrow_mut(|downloaded| downloaded.push(Rc::downgrade(&pending)));
        Ok(())
    }

    /// Removes the partial patch downloads in `dir`.
    #[cfg_attr(
        not(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        )),
        allow(unused_variables)
    )]
    fn remove_delta_parts(dir: &std::path::Path) {
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if let Some(name) = name.to_str()
                    && name.starts_with("delta-")
                    && name.ends_with(".patch.part")
                {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }

    /// Makes the new app from the patch of the running version
    /// ([`nsh_updater::delta`]): the installed app as the patch's reference,
    /// checked against the manifest, the patch downloaded (resumable) and
    /// applied; the `.tar` it made, checked too.
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    ))]
    fn patched(
        host: &dyn UpdaterHost,
        installation: &nsh_updater::install::Installation,
        dir: &std::path::Path,
        delta: &nsh_updater::Delta,
        in_use: &[PathBuf],
        cancel: &TransferStop<'_>,
        progress: impl FnMut(u64, Option<u64>) -> bool,
    ) -> Result<PathBuf, String> {
        use std::{fs, io::BufWriter};
        let key = part_key(&delta.result);
        // What patches to other versions left.
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if let Some(name) = name.to_str()
                    && name.starts_with("delta-")
                    && !name.starts_with(&format!("delta-{key}"))
                    && !in_use.contains(&entry.path())
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let base_path = dir.join(format!("delta-{key}.base"));
        let result = (|| {
            let file = fs::File::create(&base_path).map_err(|e| e.to_string())?;
            let base = installation
                .delta_base(BufWriter::new(file))
                .map_err(|e| e.to_string())?;
            if base != delta.base.to_ascii_lowercase() {
                return Err(format!(
                    "the installed app is not version {} as released",
                    delta.from
                ));
            }
            let part = dir.join(format!("delta-{key}.patch.part"));
            let patch = dir.join(format!("delta-{key}.patch"));
            let target = DownloadTarget {
                host,
                url: &delta.url,
                part: &part,
                dest: &patch,
                remove_invalid_dest: true,
                sha256: &delta.sha256,
                size: Some(delta.size),
            };
            download_with_retry(&target, RetryPolicy::DEFAULT, cancel, progress, |_| Ok(()))?;
            if cancel.stopped() {
                if cancel.caller_aborted() {
                    let _ = fs::remove_file(&patch);
                }
                return Err("download cancelled".to_owned());
            }
            let base = fs::read(&base_path).map_err(|e| e.to_string())?;
            let out_path = dir.join(format!("delta-{key}.tar"));
            let applied = (|| {
                let out = BufWriter::new(fs::File::create(&out_path)?);
                nsh_updater::delta::apply(&base, fs::File::open(&patch)?, out, &delta.result)
            })();
            let _ = fs::remove_file(&patch);
            if let Err(e) = applied {
                let _ = fs::remove_file(&out_path);
                return Err(e.to_string());
            }
            Ok(out_path)
        })();
        let _ = fs::remove_file(&base_path);
        result
    }

    /// The app's updates directory, as `nsh_engine::updates` has it.
    const UPDATES: &str = "updates";
    /// The downloaded package the app's next start runs.
    const NEXT: &str = "next.nshpkg";
    /// The package on trial, as `nsh_engine::updates` has it.
    const TRYING: &str = "trying.nshpkg";
    /// The package that last proved healthy, as `nsh_engine::updates` has it.
    const CURRENT: &str = "current.nshpkg";

    pub(super) async fn check_package(
        sys: System,
        locale: Option<String>,
        url: Option<String>,
    ) -> Result<Option<PackageUpdate>, JsError> {
        let found = sys.locals.get::<Found>();
        let _operation = begin(&found, Kind::Check).await?;
        let (Some(host), Some(data_dir)) = (sys.updater.clone(), sys.data_dir.clone()) else {
            *found.2.borrow_mut() = None;
            return Ok(None);
        };
        let worker = host.clone();
        let checked = blocking(move || {
            let Some(bytes) = worker.config() else {
                return Ok(None);
            };
            let config = Config::parse(&bytes).map_err(|e| e.to_string())?;
            if config.package_roots().is_empty() {
                return Ok(None);
            }
            // Only the source changes, as for a channel: the id, keys and
            // roots stay the package's.
            let config = match &url {
                Some(url) => config.package_feed(url).map_err(|e| e.to_string())?,
                None if !config.has_source() => {
                    return Err("checkForPackage: pass `url`: the app's nsh.json names no \
                                default update source"
                        .to_owned());
                }
                None => config,
            };
            let running_build = worker
                .running_package()
                .map(|running| running.build)
                .unwrap_or(config.build.unwrap_or(1));
            let manifest = get_all(&*worker, &config.manifest_url())?;
            let signature = match config.signature_url() {
                Some(url) => Some(get_all(&*worker, &url)?),
                None => None,
            };
            let available = config
                .check_package(
                    &manifest,
                    signature.as_deref(),
                    running_build,
                    &worker.host_profile(),
                )
                .map_err(|e| e.to_string())?;
            Ok(available.map(|mut available| {
                if let Some(notes) = localized(&*worker, &available.localized_notes, locale) {
                    available.notes = Some(notes);
                }
                (config, available, running_build)
            }))
        })
        .await?;
        let Some((config, available, running_build)) = checked else {
            *found.2.borrow_mut() = None;
            return Ok(None);
        };
        let update = PackageUpdate {
            version: available.version.clone(),
            build: available.build as f64,
            notes: available.notes.clone(),
            size: available.size.map(|size| size as f64),
        };
        *found.2.borrow_mut() = Some(Arc::new(PendingPackage {
            host,
            available,
            dir: data_dir.join(UPDATES),
            roots: config.package_roots().to_vec(),
            app_id: config.id,
            running_build,
        }));
        Ok(Some(update))
    }

    pub(super) async fn download_package(
        sys: System,
        on_progress: Option<Callback<UpdateProgress>>,
    ) -> Result<(), JsError> {
        let found = sys.locals.get::<Found>();
        let wanted = found.2.borrow().clone();
        let _operation = begin(&found, Kind::Update).await?;
        let pending = found.2.borrow().clone();
        // As in `download`: a check it waited for may have found another.
        if let Some(wanted) = wanted
            && !(pending.as_ref()).is_some_and(|p| p.available.sha256 == wanted.available.sha256)
        {
            return Err(changed());
        }
        let pending = pending.ok_or_else(no_package)?;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut work = std::pin::pin!(blocking(move || {
            let pending = &*pending;
            let dir = &pending.dir;
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            let available = &pending.available;
            let progress = |received, total| tx.send((received, total)).is_ok();
            let verify = |file: &std::path::Path| {
                pending
                    .host
                    .verify_package(
                        file,
                        dir,
                        &pending.app_id,
                        &pending.roots,
                        pending.running_build,
                    )
                    .map(|_| ())
            };
            if from_patch(
                &*pending.host,
                dir,
                available,
                &progress,
                verify,
                nsh_updater::delta::PACKAGE_PATCH_LIMIT,
            )? {
                return Ok(());
            }
            let part_name = format!("next-{}.nshpkg.part", part_key(&available.sha256));
            cleanup_stale_package_parts(dir, &part_name);
            let part = dir.join(&part_name);
            let dest = dir.join(NEXT);
            let target = DownloadTarget {
                host: &*pending.host,
                url: &available.url,
                part: &part,
                dest: &dest,
                remove_invalid_dest: false,
                sha256: &available.sha256,
                size: available.size,
            };
            download_with_retry(
                &target,
                RetryPolicy::DEFAULT,
                &AbortSignal::default(),
                &progress,
                verify,
            )
            .map_err(|e| format!("package refused: {e}"))
        }));
        let post = |received: u64, total: Option<u64>| {
            if let Some(callback) = &on_progress {
                callback.post(UpdateProgress {
                    received: received as f64,
                    total: total.map(|t| t as f64),
                });
            }
        };
        let result = loop {
            tokio::select! {
                result = &mut work => break result,
                Some((received, total)) = rx.recv() => post(received, total),
            }
        };
        while let Ok((received, total)) = rx.try_recv() {
            post(received, total);
        }
        result
    }

    /// What a package's patches are downloaded as in its updates directory:
    /// `patch-<sha256>.nshpatch`. Not `delta-`, which an app's patches use in
    /// the same directory.
    const PATCH_PREFIX: &str = "patch-";

    /// Stages the package `available` offers as `next.nshpkg` in `dir` from
    /// one of its patches ([`nsh_updater::PackageAsset::deltas`]), when a
    /// package in `dir` (the running one, the one that last proved healthy,
    /// or a downloaded one) is the base of one: the patch downloaded
    /// (resumable, its size and hash checked), applied, the result checked
    /// against the new package's identity and then by `verify`, as a whole
    /// download is. Packages over `limit` bytes uncompressed, at either end,
    /// are not patched. `Ok(true)` when it is staged; `Ok(false)` to download
    /// the whole package, with the reason logged when a patch was there to
    /// use; `Err` when the download was cancelled (`progress` returned
    /// false), which downloads nothing more.
    fn from_patch(
        host: &dyn UpdaterHost,
        dir: &std::path::Path,
        available: &nsh_updater::AvailablePackage,
        mut progress: impl FnMut(u64, Option<u64>) -> bool,
        verify: impl Fn(&std::path::Path) -> Result<(), String>,
        limit: u64,
    ) -> Result<bool, String> {
        let Some((delta, base)) = patch_base(dir, &available.deltas, limit) else {
            remove_patches(dir, None);
            return Ok(false);
        };
        let cancelled = std::cell::Cell::new(false);
        let staged = match base {
            PatchBase::Staged => {
                let next = dir.join(NEXT);
                verify(&next).map_err(|e| {
                    // As a whole download's refused file, it goes.
                    let _ = std::fs::remove_file(&next);
                    format!("package refused: {e}")
                })
            }
            PatchBase::Package(path) => stage_patched(
                host,
                dir,
                delta,
                &path,
                |received, total| {
                    let go = progress(received, total);
                    cancelled.set(!go);
                    go
                },
                &verify,
                limit,
            ),
        };
        match staged {
            Ok(()) => Ok(true),
            Err(e) if cancelled.get() => Err(e),
            Err(e) => {
                log::warn!("updates: downloading the whole package, the patch failed: {e}");
                Ok(false)
            }
        }
    }

    /// What a package patch starts from ([`patch_base`]).
    enum PatchBase {
        /// `next.nshpkg` already is what the patch makes.
        Staged,
        /// The package at this path is the patch's base.
        Package(PathBuf),
    }

    /// The patch of `deltas` from a package in `dir`, chosen by the
    /// packages' identities: only the base chosen is decompressed, by
    /// [`stage_patched`].
    fn patch_base<'a>(
        dir: &std::path::Path,
        deltas: &'a [nsh_updater::Delta],
        limit: u64,
    ) -> Option<(&'a nsh_updater::Delta, PatchBase)> {
        if deltas.is_empty() {
            return None;
        }
        // The identity of a package in `dir`. A file over the limit is
        // larger than its raw encoding, which compression never grows.
        let identity = |name: &str| {
            let path = dir.join(name);
            if !std::fs::metadata(&path).is_ok_and(|meta| meta.len() <= limit) {
                return None;
            }
            let bytes = std::fs::read(&path).ok()?;
            nsh_updater::delta::package_identity(&bytes).ok()
        };
        let next = identity(NEXT);
        if let Some(next) = &next
            && let Some(delta) = deltas
                .iter()
                .find(|delta| delta.result.eq_ignore_ascii_case(next))
        {
            return Some((delta, PatchBase::Staged));
        }
        // The running package first: on trial, else the one that proved
        // healthy; then a downloaded one not run yet.
        let installed = [TRYING, CURRENT]
            .into_iter()
            .filter_map(|name| Some((name, identity(name)?)));
        for (name, found) in installed.chain(next.map(|next| (NEXT, next))) {
            if let Some(delta) = deltas
                .iter()
                .find(|delta| delta.base.eq_ignore_ascii_case(&found))
            {
                return Some((delta, PatchBase::Package(dir.join(name))));
            }
        }
        None
    }

    /// [`from_patch`] once the patch and its base are chosen.
    fn stage_patched(
        host: &dyn UpdaterHost,
        dir: &std::path::Path,
        delta: &nsh_updater::Delta,
        base: &std::path::Path,
        progress: impl FnMut(u64, Option<u64>) -> bool,
        verify: &impl Fn(&std::path::Path) -> Result<(), String>,
        limit: u64,
    ) -> Result<(), String> {
        // The base first: a package over the limit uncompressed is refused
        // before it is decompressed, and before any patch downloads.
        let bytes = std::fs::read(base).map_err(|e| e.to_string())?;
        let base = nsh_updater::delta::package_base(bytes, limit).map_err(|e| e.to_string())?;
        if !nsh_updater::sha256(&base).eq_ignore_ascii_case(&delta.base) {
            return Err("the installed package changed".to_owned());
        }
        let key = part_key(&delta.sha256);
        remove_patches(dir, Some(&key));
        let part = dir.join(format!("{PATCH_PREFIX}{key}.nshpatch.part"));
        let patch = dir.join(format!("{PATCH_PREFIX}{key}.nshpatch"));
        let target = DownloadTarget {
            host,
            url: &delta.url,
            part: &part,
            dest: &patch,
            remove_invalid_dest: true,
            sha256: &delta.sha256,
            size: Some(delta.size),
        };
        download_with_retry(
            &target,
            RetryPolicy::DEFAULT,
            &AbortSignal::default(),
            progress,
            |_| Ok(()),
        )?;
        // Named as a whole download's part, which the next download's
        // clean-up removes if this one is cut short.
        let out_name = format!("next-{}.nshpkg.part", part_key(&delta.result));
        cleanup_stale_package_parts(dir, &out_name);
        let out = dir.join(&out_name);
        let _lock = lock_part(&out)?;
        let staged = (|| {
            let file = std::fs::File::create(&out).map_err(|e| e.to_string())?;
            let mut capped = Capped {
                inner: std::io::BufWriter::new(file),
                left: limit,
            };
            let patch_file = std::fs::File::open(&patch).map_err(|e| e.to_string())?;
            nsh_updater::delta::apply(&base, patch_file, &mut capped, &delta.result)
                .map_err(|e| e.to_string())?;
            // Verifying reads the new package whole: not beside the old one.
            drop(base);
            let file = capped
                .inner
                .into_inner()
                .map_err(|e| e.error().to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            drop(file);
            verify(&out).map_err(|e| format!("package refused: {e}"))?;
            std::fs::rename(&out, dir.join(NEXT)).map_err(|e| e.to_string())
        })();
        // The patch is used once, whatever came of it.
        let _ = std::fs::remove_file(&patch);
        if staged.is_err() {
            let _ = std::fs::remove_file(&out);
        }
        staged
    }

    /// Removes the package patches in `dir`, but `keep`'s.
    fn remove_patches(dir: &std::path::Path, keep: Option<&str>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(rest) = name.to_str().and_then(|n| n.strip_prefix(PATCH_PREFIX)) else {
                continue;
            };
            if keep.is_none_or(|keep| !rest.starts_with(&format!("{keep}."))) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// A writer that refuses to write past `left` bytes.
    struct Capped<W> {
        inner: W,
        left: u64,
    }

    impl<W: std::io::Write> std::io::Write for Capped<W> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if buf.len() as u64 > self.left {
                return Err(std::io::Error::other(
                    "the patched package is over the size a patch makes",
                ));
            }
            let n = self.inner.write(buf)?;
            self.left -= n as u64;
            Ok(n)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }

    fn not_downloaded(download: &str) -> JsError {
        JsError::Error(format!("nothing is downloaded: call {download} first"))
            .with_code(codes::UPDATE_NOT_DOWNLOADED)
    }

    pub(super) async fn restart_to_package(sys: System) -> Result<(), JsError> {
        let found = sys.locals.get::<Found>();
        let _operation = begin(&found, Kind::Update).await?;
        let downloaded = sys
            .data_dir
            .as_ref()
            .is_some_and(|dir| dir.join(UPDATES).join(NEXT).exists());
        if !downloaded {
            return Err(not_downloaded("downloadPackage"));
        }
        restart_into_package(&sys).await
    }

    /// Where installed extensions are under the app's updates directory, as
    /// `nsh_engine::updates` has them (`extensions/<id>/`).
    const EXTENSIONS: &str = "extensions";

    /// Refuses what is no extension id: it names a directory.
    fn extension_id(id: &str) -> Result<(), JsError> {
        match crate::js::extension_of_chunk(&crate::js::extension_chunk(id)) == Some(id) {
            true => Ok(()),
            false => Err(JsError::Type(format!("{id:?} is no extension id"))),
        }
    }

    pub(super) async fn check_extension(
        sys: System,
        id: String,
        locale: Option<String>,
        url: Option<String>,
    ) -> Result<Option<ExtensionUpdate>, JsError> {
        extension_id(&id)?;
        let found = sys.locals.get::<Found>();
        let _operation = begin(&found, Kind::Check).await?;
        let (Some(host), Some(data_dir)) = (sys.updater.clone(), sys.data_dir.clone()) else {
            found.3.borrow_mut().remove(&id);
            return Ok(None);
        };
        let worker = host.clone();
        let wanted = id.clone();
        let checked = blocking(move || {
            let Some(bytes) = worker.config() else {
                return Ok(None);
            };
            let config = Config::parse(&bytes).map_err(|e| e.to_string())?;
            if config.extension_roots().is_empty() {
                return Ok(None);
            }
            let config = match &url {
                Some(url) => config.extension_feed(url).map_err(|e| e.to_string())?,
                None => {
                    return Err(
                        "checkForExtension: pass `url`, the extension's manifest (the \
                                app's nsh.json sets `extensions.source` to \"runtime\")"
                            .to_owned(),
                    );
                }
            };
            let installed_build = worker
                .installed_extensions()
                .into_iter()
                .find(|installed| installed.id == wanted)
                .map_or(0, |installed| installed.build);
            let manifest = get_all(&*worker, &config.manifest_url())?;
            let signature = match config.signature_url() {
                Some(url) => Some(get_all(&*worker, &url)?),
                None => None,
            };
            let available = config
                .check_extension(
                    &wanted,
                    &manifest,
                    signature.as_deref(),
                    installed_build,
                    &worker.host_profile(),
                )
                .map_err(|e| e.to_string())?;
            Ok(available.map(|mut available| {
                if let Some(notes) = localized(&*worker, &available.localized_notes, locale) {
                    available.notes = Some(notes);
                }
                (config, available, installed_build)
            }))
        })
        .await?;
        let Some((config, available, installed_build)) = checked else {
            found.3.borrow_mut().remove(&id);
            return Ok(None);
        };
        let update = ExtensionUpdate {
            id: id.clone(),
            version: available.version.clone(),
            build: available.build as f64,
            notes: available.notes.clone(),
            size: available.size.map(|size| size as f64),
        };
        let updates = data_dir.join(UPDATES);
        found.3.borrow_mut().insert(
            id.clone(),
            Arc::new(PendingExtension {
                host,
                available,
                dir: updates.join(EXTENSIONS).join(&id),
                updates,
                roots: config.extension_roots().to_vec(),
                installed_build,
            }),
        );
        Ok(Some(update))
    }

    pub(super) async fn download_extension(
        sys: System,
        wanted: ExtensionUpdate,
        on_progress: Option<Callback<UpdateProgress>>,
    ) -> Result<(), JsError> {
        let found = sys.locals.get::<Found>();
        let _operation = begin(&found, Kind::Update).await?;
        let pending = found
            .3
            .borrow()
            .get(&wanted.id)
            .filter(|pending| pending.available.build as f64 == wanted.build)
            .cloned()
            .ok_or_else(|| {
                JsError::Error(format!(
                    "no extension to download: checkForExtension found no build {} of {:?}",
                    wanted.build, wanted.id
                ))
                .with_code(codes::UNAVAILABLE)
            })?;
        let id = wanted.id;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut work = std::pin::pin!(blocking(move || {
            let pending = &*pending;
            let dir = &pending.dir;
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            let available = &pending.available;
            let progress = |received, total| tx.send((received, total)).is_ok();
            let verify = |file: &std::path::Path| {
                pending
                    .host
                    .verify_extension(
                        file,
                        &pending.updates,
                        &id,
                        &pending.roots,
                        pending.installed_build,
                    )
                    .map(|_| ())
            };
            if from_patch(
                &*pending.host,
                dir,
                available,
                &progress,
                verify,
                nsh_updater::delta::PACKAGE_PATCH_LIMIT,
            )? {
                return Ok(());
            }
            let part_name = format!("next-{}.nshpkg.part", part_key(&available.sha256));
            cleanup_stale_package_parts(dir, &part_name);
            let part = dir.join(&part_name);
            let dest = dir.join(NEXT);
            let target = DownloadTarget {
                host: &*pending.host,
                url: &available.url,
                part: &part,
                dest: &dest,
                remove_invalid_dest: false,
                sha256: &available.sha256,
                size: available.size,
            };
            download_with_retry(
                &target,
                RetryPolicy::DEFAULT,
                &AbortSignal::default(),
                &progress,
                verify,
            )
            .map_err(|e| format!("extension refused: {e}"))
        }));
        let post = |received: u64, total: Option<u64>| {
            if let Some(callback) = &on_progress {
                callback.post(UpdateProgress {
                    received: received as f64,
                    total: total.map(|t| t as f64),
                });
            }
        };
        let result = loop {
            tokio::select! {
                result = &mut work => break result,
                Some((received, total)) = rx.recv() => post(received, total),
            }
        };
        while let Ok((received, total)) = rx.try_recv() {
            post(received, total);
        }
        result
    }

    /// Ends this run and starts the app's launcher, which runs the package:
    /// in this process where the host has a way ([`UpdaterHost::relaunch`]),
    /// else as `Application.restart()`.
    async fn restart_into_package(sys: &System) -> Result<(), JsError> {
        let Some(relaunch) = sys.updater.as_ref().and_then(|host| host.relaunch()) else {
            return restart_app().await;
        };
        // The main thread gets to this after the engine's turn. Another app
        // may have replaced this one by then, which dropped this future.
        let running = Arc::new(());
        let run = Arc::downgrade(&running);
        let relaunched =
            crate::element::run_on_main_thread(move || run.strong_count() == 0 || relaunch())
                .await
                .map_err(|err| JsError::Error(format!("cannot restart into the package: {err}")))?;
        if !relaunched {
            return Err(JsError::Error(
                "another view of this process runs the app: the package runs from its next start"
                    .into(),
            )
            .with_code(codes::UNAVAILABLE));
        }
        // It stopped this engine.
        std::future::pending::<()>().await;
        drop(running);
        Ok(())
    }

    /// As `Application.restart()`, without the `application` capability
    /// that the app's own restarts need.
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    ))]
    async fn restart_app() -> Result<(), JsError> {
        crate::element::desktop::restart_for_updater();
        std::future::pending().await
    }

    #[cfg(not(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    )))]
    async fn restart_app() -> Result<(), JsError> {
        Err(JsError::Error(
            "this app cannot restart itself: the package runs from its next start".into(),
        )
        .with_code(codes::UNAVAILABLE))
    }

    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows,
        target_os = "android"
    ))]
    /// `update`, else what the last check found, and its download.
    fn downloaded_app(
        sys: &System,
        update: Option<Rc<Pending>>,
    ) -> Result<(Rc<Pending>, Archive), JsError> {
        let pending = update.map_or_else(|| pending(sys), Ok)?;
        let archive = pending
            .archive
            .borrow()
            .clone()
            .ok_or_else(|| not_downloaded("downloadUpdate"))?;
        Ok((pending, archive))
    }

    /// Chooses the Android update entry before exposing it to the app:
    /// direct-APK builds check `android-<arch>` with `"android"` fallback,
    /// whereas Play Store / AAB builds (`direct_apk == false`) check only
    /// `"android"` and accept only a store link (`sha256.is_none()`), never a
    /// direct APK.
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    fn select_android_update(
        config: &Config,
        manifest: &[u8],
        signature: Option<&[u8]>,
        direct_apk: bool,
        arch: &str,
    ) -> Result<Option<nsh_updater::Available>, nsh_updater::Error> {
        config.check_android(manifest, signature, direct_apk.then_some(arch))
    }

    /// Re-verifies `archive`'s SHA-256 digest, expected size, and APK/ZIP
    /// structure while staging a read-only copy into `android.staging_dir()`
    /// (`<cacheDir>/nsh-updater-apks/update-<sha256>.apk`).
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    fn prepare_android_apk(
        android: &dyn AndroidUpdater,
        archive: &std::path::Path,
        expected_sha256: &str,
        expected_size: Option<u64>,
    ) -> Result<PathBuf, String> {
        let staging_dir = android
            .staging_dir()
            .ok_or_else(|| "Android cache directory is unavailable".to_owned())?;
        nsh_updater::apk::stage_apk(archive, &staging_dir, expected_sha256, expected_size)
            .map_err(|e| e.to_string())
    }

    /// Stages a digest-verified read-only copy of the downloaded Android APK
    /// and hands it to the platform installer.
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    async fn run_android_install(
        android: &Arc<dyn AndroidUpdater>,
        archive: PathBuf,
        expected_sha256: String,
        expected_size: Option<u64>,
    ) -> Result<(), JsError> {
        let staged = blocking({
            let android = android.clone();
            move || prepare_android_apk(&*android, &archive, &expected_sha256, expected_size)
        })
        .await?;
        match android.install_apk(&staged).await {
            Ok(AndroidInstallOutcome::Launched) => Ok(()),
            Ok(AndroidInstallOutcome::PermissionRequired(message)) => {
                Err(JsError::Error(message).with_code(codes::UPDATE_PERMISSION_REQUIRED))
            }
            Err(message) => Err(JsError::Error(message)),
        }
    }

    /// Unpacks and checks `archive` beside the app, if it still is what the
    /// manifest says.
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    ))]
    fn stage(
        installation: &nsh_updater::install::Installation,
        archive: &Archive,
    ) -> Result<nsh_updater::install::Staged, String> {
        let Some(sha256) = &archive.sha256 else {
            return Err("downloaded update has no SHA-256 digest".into());
        };
        installation
            .stage_verified(&archive.path, sha256, archive.size)
            .map_err(|e| e.to_string())
    }

    /// Whether `err` is a cleanly rolled-back Windows lock held solely by this
    /// process ([`nsh_updater::install::Staged::finish`]).
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    ))]
    fn is_deferred_lock(err: &nsh_updater::Error) -> bool {
        matches!(err, nsh_updater::Error::Io(io_err) if io_err.kind() == std::io::ErrorKind::ResourceBusy)
    }

    /// Retries [`nsh_updater::install::Staged::finish`] briefly at exit when
    /// Windows still reports an open-file lock owned by this process (for
    /// example while a Media Foundation worker thread finishes releasing a
    /// media file right after `IMFMediaEngine::Shutdown`).
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    ))]
    fn finish_staged_at_exit(
        staged: &nsh_updater::install::Staged,
    ) -> Result<PathBuf, nsh_updater::Error> {
        const RETRY_DELAYS_MS: &[u64] = &[10, 25, 50, 100, 150, 200];
        for &delay_ms in RETRY_DELAYS_MS {
            match staged.finish() {
                Ok(program) => return Ok(program),
                Err(err) if is_deferred_lock(&err) => {
                    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                }
                Err(err) => return Err(err),
            }
        }
        staged.finish()
    }

    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    ))]
    fn exit_install_work(
        staged: nsh_updater::install::Staged,
        version: String,
        archive: PathBuf,
    ) -> Box<dyn FnOnce() + Send> {
        Box::new(move || {
            // A restart after the swap starts the app at the path the
            // user knows, as `install` has it.
            crate::restart::remember_program();
            match finish_staged_at_exit(&staged) {
                Ok(program) => {
                    // The update may have renamed the executable or its `.app`.
                    crate::restart::set_program(program);
                    let _ = std::fs::remove_file(&archive);
                    log::info!("installed version {version} as the app quit");
                }
                Err(e) => log::error!("cannot install version {version} as the app quits: {e}"),
            }
        })
    }

    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    ))]
    fn register_exit_install(
        staged: nsh_updater::install::Staged,
        version: String,
        archive: PathBuf,
    ) {
        crate::restart::set_at_exit(Some(exit_install_work(staged, version, archive)));
    }

    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    ))]
    async fn prepare_install(sys: System, update: Option<Rc<Pending>>) -> Result<(), JsError> {
        enum Outcome {
            Installed(PathBuf),
            Deferred(nsh_updater::install::Staged, PathBuf),
        }

        let found = sys.locals.get::<Found>();
        let _operation = begin(&found, Kind::Update).await?;
        if let Some(dir) = updates_dir(&sys, update.as_ref()) {
            wound_down(&dir).await;
        }
        let (pending, archive) = downloaded_app(&sys, update)?;
        let installation = pending.installation.clone();
        let version = pending.available.version.clone();
        let outcome = blocking({
            let version = version.clone();
            move || {
                let staged = stage(&installation, &archive)?;
                let archive = archive.path;
                // The restart starts the app at the path the user knows: once
                // the directory or `.app` is swapped, this process' executable
                // is the old one, moved aside and deleted.
                crate::restart::remember_program();
                match staged.finish() {
                    Ok(program) => {
                        // Installed now instead of as the app quits
                        // (`installOnQuit`): only once it is, so a failed
                        // install keeps the update staged.
                        crate::restart::set_at_exit(None);
                        let _ = std::fs::remove_file(&archive);
                        Ok(Outcome::Installed(program))
                    }
                    Err(err) if is_deferred_lock(&err) => {
                        log::info!(
                            "deferring update to version {version} until the app closes its open files: {err}"
                        );
                        Ok(Outcome::Deferred(staged, archive))
                    }
                    Err(err) => Err(err.to_string()),
                }
            }
        })
        .await?;
        match outcome {
            Outcome::Installed(program) => {
                // The update may have renamed the executable or its `.app`.
                crate::restart::set_program(program);
            }
            Outcome::Deferred(staged, archive) => {
                register_exit_install(staged, version, archive);
            }
        }
        Ok(())
    }

    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    ))]
    pub(super) async fn install(sys: System, update: Option<Rc<Pending>>) -> Result<(), JsError> {
        prepare_install(sys, update).await?;
        // As `Application.restart()`: the app quits as the user's quit does
        // (storage written, windows closed), and the new version starts
        // once this process has exited (`crate::restart`).
        restart_app().await
    }

    #[cfg(target_os = "android")]
    pub(super) async fn install(sys: System, update: Option<Rc<Pending>>) -> Result<(), JsError> {
        let found = sys.locals.get::<Found>();
        let _operation = begin(&found, Kind::Update).await?;
        if let Some(dir) = updates_dir(&sys, update.as_ref()) {
            wound_down(&dir).await;
        }
        let (_, archive) = downloaded_app(&sys, update)?;
        let Some(android) = android_updater() else {
            return Err(unavailable());
        };
        let Some(expected_sha256) = archive.sha256 else {
            return Err(JsError::Error(
                "downloaded Android update has no SHA-256 digest".into(),
            ));
        };
        run_android_install(android, archive.path, expected_sha256, archive.size).await
    }

    #[cfg(not(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows,
        target_os = "android"
    )))]
    pub(super) async fn install(_: System, _: Option<Rc<Pending>>) -> Result<(), JsError> {
        Err(unavailable())
    }

    /// Test-only synchronization hook allowing a test to deterministically
    /// pause inside [`stage_for_quit`]'s blocking unpack thread before staging
    /// completes.
    #[cfg(all(
        test,
        any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        )
    ))]
    #[derive(Default)]
    struct StagePause(
        RefCell<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
    );

    #[cfg(all(
        test,
        any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        )
    ))]
    impl crate::element::Local for StagePause {}

    /// Unpacks and verifies the downloaded update into a staged copy and builds
    /// its exit-time swap closure without touching the process's global exit
    /// hook.
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    ))]
    async fn stage_for_quit(
        sys: System,
        update: Option<Rc<Pending>>,
    ) -> Result<Box<dyn FnOnce() + Send>, JsError> {
        let found = sys.locals.get::<Found>();
        let _operation = begin(&found, Kind::Update).await?;
        if let Some(dir) = updates_dir(&sys, update.as_ref()) {
            wound_down(&dir).await;
        }
        let (pending, archive) = downloaded_app(&sys, update)?;
        let installation = pending.installation.clone();
        #[cfg(test)]
        let pause = sys.locals.get::<StagePause>().0.borrow_mut().take();
        // Keep any previously staged exit hook intact until the caller
        // explicitly arms the returned closure.
        let staged = blocking({
            let archive = archive.clone();
            move || {
                #[cfg(test)]
                if let Some((entered, release)) = pause {
                    let _ = entered.send(());
                    let _ = release.recv();
                }
                stage(&installation, &archive)
            }
        })
        .await?;
        let version = pending.available.version.clone();
        Ok(exit_install_work(staged, version, archive.path))
    }

    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    ))]
    pub(super) async fn install_on_quit(
        sys: System,
        update: Option<Rc<Pending>>,
    ) -> Result<(), JsError> {
        // Switching to install-on-quit cancels any pending prompt relaunch
        // immediately (before staging awaits or can fail) without disturbing
        // any previously armed `installOnQuit` exit hook.
        crate::element::desktop::cancel_updater_relaunch();
        let at_exit = stage_for_quit(sys, update).await?;
        crate::restart::set_at_exit(Some(at_exit));
        Ok(())
    }

    #[cfg(not(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    )))]
    pub(super) async fn install_on_quit(_: System, _: Option<Rc<Pending>>) -> Result<(), JsError> {
        Err(unavailable())
    }

    /// `promptForUpdate()`'s Install and Relaunch action: keeps the direct
    /// [`install`] path when no `quitRequest` listener is active, and
    /// otherwise stages the update without mutating installed files or any
    /// prior `installOnQuit()` hook before asking the app via `quitRequest`.
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    ))]
    pub(super) async fn install_for_prompt(
        sys: System,
        update: Rc<Pending>,
    ) -> Result<(), JsError> {
        if !crate::element::desktop::asks_quit_on_request() {
            return install(sys, Some(update)).await;
        }
        let (pending, archive) = downloaded_app(&sys, Some(update.clone()))?;
        let key = crate::element::desktop::UpdaterRelaunchKey {
            version: pending.available.version.clone(),
            archive_path: archive.path.clone(),
            archive_sha256: archive.sha256.clone(),
        };
        // If this exact update is already staged and waiting on `quitRequest`,
        // ask again with the held copy instead of dropping it and unpacking a
        // second time (which would lose the update if `quit()` arrived mid-stage).
        if crate::element::desktop::reask_updater_prompt_relaunch(&key) {
            return Ok(());
        }
        // Snapshot the cancellation epoch before awaiting `stage_for_quit` and
        // keep any previously held staged copy intact until the new one is ready.
        let epoch = crate::element::desktop::updater_relaunch_epoch();
        let at_exit = stage_for_quit(sys, Some(update)).await?;
        if crate::element::desktop::updater_relaunch_epoch() != epoch {
            // Cancelled or superseded while staging (e.g. Cmd+Q / Ctrl+Q,
            // `quit()`, `cancelQuitRequest()`, Install on Quit, or closing the
            // prompt): drop the newly staged copy cleanly.
            return Ok(());
        }
        // Always route through `Core`'s FIFO action queue (and `commit_items()`
        // settlement) so a same-turn `dispose(); quit();` or buffered JS
        // `Application.quit()` / `cancelQuitRequest()` runs before this
        // relaunch is armed or converted into a direct restart.
        crate::element::desktop::relaunch_for_updater_prompt(epoch, key, at_exit);
        Ok(())
    }

    #[cfg(not(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "macos",
        windows
    )))]
    pub(super) async fn install_for_prompt(
        sys: System,
        update: Rc<Pending>,
    ) -> Result<(), JsError> {
        install(sys, Some(update)).await
    }
    /// Whether the package this run's code came from is already the
    /// release `offered` or a later one. The app's own version is the one it
    /// shipped as, so a run on a package of the latest release still sees the
    /// release as newer: its code is current and only the shell is behind
    /// (`AppUpdate::shell`).
    fn package_covers(running: Option<&PackageVersion>, offered: &str) -> bool {
        running.is_some_and(|running| nsh_updater::version_at_least(&running.version, offered))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_running_package_of_the_release_or_later_covers_it() {
            let running = |version: &str| PackageVersion {
                version: version.into(),
                build: 35,
            };
            assert!(!package_covers(None, "0.2.1"));
            assert!(package_covers(Some(&running("0.2.1")), "0.2.1"));
            assert!(package_covers(Some(&running("0.2.10")), "0.2.9"));
            // A release the package is older than comes as the whole app (a newer runtime).
            assert!(!package_covers(Some(&running("0.2.1")), "0.3.0"));
        }

        #[test]
        fn shell_info_reads_the_shipped_configuration() {
            let config = br#"{"id":"dev.noop.app","version":"0.2.1","github":"o/r","build":35,
                "packages":{"roots":["SJl1kuuXiy0WqZM03S0Q16OIGNX7e+RTI8H5Flk8JLo="]}}"#;
            let info = ShellInfo::new(Some(config), true);
            assert_eq!(info.version.as_deref(), Some("0.2.1"));
            assert_eq!(info.build, Some(35.0));
            assert_eq!(info.nsh_version, env!("CARGO_PKG_VERSION"));
            assert!(info.packages);
            // A launcher that runs no packages, or a configuration that trusts no roots.
            assert!(!ShellInfo::new(Some(config), false).packages);
            let plain = br#"{"id":"dev.noop.app","version":"0.2.1","github":"o/r"}"#;
            let info = ShellInfo::new(Some(plain), true);
            assert_eq!(info.build, Some(1.0));
            assert!(!info.packages);
            // No configuration: a development run, an app without `"updater"`.
            let info = ShellInfo::new(None, true);
            assert_eq!(
                (info.version, info.build, info.packages),
                (None, None, false)
            );
        }

        /// A package of version 1.0.0 whose `"updater"` has a default
        /// source and a `beta` channel, each serving a signed manifest; it
        /// records the URLs asked for.
        struct Channels(std::sync::Mutex<Vec<String>>);

        const SECRET: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";
        const PUBLIC: &str = "iojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w=";
        const STABLE: &str = "https://x.dev/latest.json";
        const BETA: &str = "https://x.dev/beta/latest.json";

        fn served(version: &str) -> Vec<u8> {
            format!(
                r#"{{"id":"dev.noop.app","version":"{version}","platforms":{{"{}":{{"url":"a.tar.gz","sha256":"ab","size":2}}}}}}"#,
                nsh_updater::platform()
            )
            .into_bytes()
        }

        const ZH_TW: &str = "https://x.dev/beta/notes.zh-TW.md";
        const JA: &str = "https://x.dev/beta/notes.ja.md";

        /// The beta manifest: notes, and in zh-TW and ja beside it (ja's
        /// file does not match its hash).
        fn beta() -> Vec<u8> {
            let mut manifest: serde_json::Value =
                serde_json::from_slice(&served("1.1.0-beta.1")).unwrap();
            manifest["notes"] = "Fixes".into();
            manifest["localizedNotes"] = serde_json::json!({
                "zh-TW": { "url": "notes.zh-TW.md", "sha256": nsh_updater::sha256("修復".as_bytes()) },
                "ja": { "url": "notes.ja.md", "sha256": nsh_updater::sha256("修正".as_bytes()) },
            });
            serde_json::to_vec(&manifest).unwrap()
        }

        impl UpdaterHost for Channels {
            fn config(&self) -> Option<Vec<u8>> {
                Some(
                    format!(
                        r#"{{"id":"dev.noop.app","version":"1.0.0","url":"{STABLE}","channels":{{"beta":"{BETA}"}},"publicKey":"{PUBLIC}"}}"#
                    )
                    .into_bytes(),
                )
            }

            fn get(&self, url: &str, _: u64, sink: UpdaterSink<'_>) -> Result<(), String> {
                self.0.lock().unwrap().push(url.to_owned());
                let manifest = match url.strip_suffix(".sig").unwrap_or(url) {
                    STABLE => served("1.0.0"),
                    BETA => beta(),
                    ZH_TW => return sink(0, "修復".as_bytes(), None),
                    JA => return sink(0, b"tampered", None),
                    _ => return Err("not found".into()),
                };
                let body = if url.ends_with(".sig") {
                    nsh_updater::sign(SECRET, &manifest).unwrap().into_bytes()
                } else {
                    manifest
                };
                sink(0, &body, Some(body.len() as u64))
            }
        }

        #[test]
        fn a_check_reads_the_channel_the_package_declares() {
            let host = Arc::new(Channels(Default::default()));
            let sys = System::default().with_updater(Some(host.clone()));
            let checked = |channel: Option<&str>| {
                tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap()
                    .block_on(check(
                        sys.clone(),
                        UpdateCheckOptions {
                            channel: channel.map(str::to_owned),
                            ..Default::default()
                        },
                    ))
            };
            // The default source has nothing newer; the beta channel has.
            assert!(checked(None).unwrap().is_none());
            let update = checked(Some("beta")).unwrap().unwrap();
            assert_eq!(update.version, "1.1.0-beta.1");
            assert_eq!(update.url, "https://x.dev/beta/a.tar.gz");
            assert_eq!(
                *host.0.lock().unwrap(),
                [
                    STABLE.to_owned(),
                    format!("{STABLE}.sig"),
                    BETA.to_owned(),
                    format!("{BETA}.sig"),
                ]
            );
            // A name the package does not declare reaches no host.
            host.0.lock().unwrap().clear();
            assert!(checked(Some("nightly")).is_err());
            assert!(checked(Some("https://evil.dev/latest.json")).is_err());
            assert!(host.0.lock().unwrap().is_empty());
        }

        #[test]
        fn a_check_downloads_only_the_notes_of_its_locale() {
            let host = Arc::new(Channels(Default::default()));
            let sys = System::default().with_updater(Some(host.clone()));
            let notes = |locale: Option<&str>| {
                host.0.lock().unwrap().clear();
                let update = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap()
                    .block_on(check(
                        sys.clone(),
                        UpdateCheckOptions {
                            channel: Some("beta".into()),
                            locale: locale.map(str::to_owned),
                            url: None,
                        },
                    ))
                    .unwrap()
                    .unwrap();
                let fetched = host.0.lock().unwrap().len();
                (update.notes.unwrap(), fetched)
            };
            assert_eq!(notes(None), ("Fixes".to_owned(), 2));
            assert_eq!(notes(Some("zh-TW")), ("修復".to_owned(), 3));
            // No file for it, or one that fails its hash: the default notes.
            assert_eq!(notes(Some("de")), ("Fixes".to_owned(), 2));
            assert_eq!(notes(Some("ja")), ("Fixes".to_owned(), 3));
        }

        /// Nothing waits to install when no check found an update the app
        /// can install, and the rejection says so.
        #[test]
        fn install_on_quit_needs_a_downloaded_update() {
            let sys = System::default().with_updater(Some(Arc::new(Channels(Default::default()))));
            let error = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(install_on_quit(sys, None))
                .unwrap_err();
            assert_eq!(error.code(), Some(codes::UNAVAILABLE));
        }

        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        #[test]
        fn both_install_modes_identify_an_update_that_needs_downloading() {
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let sys = System::default();
            let dir = TempDir::new("not-downloaded");
            let root = dir.path().join("app");
            let installation =
                nsh_updater::install::Installation::directory(&root, &root.join("App")).unwrap();
            // A new check can keep the same version but select another
            // archive. The new selection starts without a download.
            *sys.locals.get::<Found>().0.borrow_mut() = Some(Rc::new(Pending {
                host: Arc::new(Channels(Default::default())),
                available: Available::default(),
                dir: dir.path().join("updates"),
                archive: RefCell::new(None),
                installation,
            }));
            for error in [
                rt.block_on(install(sys.clone(), None)).unwrap_err(),
                rt.block_on(install_on_quit(sys, None)).unwrap_err(),
            ] {
                assert_eq!(error.code(), Some("ERR_NSH_UPDATE_NOT_DOWNLOADED"));
                assert_eq!(
                    error.message(),
                    "nothing is downloaded: call downloadUpdate first"
                );
            }
        }

        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        fn write_stored_zip(dest: &std::path::Path, entries: &[(&str, &[u8], u32)]) {
            fn crc32(bytes: &[u8]) -> u32 {
                let mut crc = !0u32;
                for &b in bytes {
                    crc ^= b as u32;
                    for _ in 0..8 {
                        crc = if crc & 1 != 0 {
                            (crc >> 1) ^ 0xedb8_8320
                        } else {
                            crc >> 1
                        };
                    }
                }
                !crc
            }

            let mut out = Vec::new();
            let mut central = Vec::new();
            for &(name, data, unix_mode) in entries {
                let offset = out.len() as u32;
                let crc = crc32(data);
                let len = data.len() as u32;
                let name_bytes = name.as_bytes();
                out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
                out.extend_from_slice(&20u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&crc.to_le_bytes());
                out.extend_from_slice(&len.to_le_bytes());
                out.extend_from_slice(&len.to_le_bytes());
                out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(name_bytes);
                out.extend_from_slice(data);

                central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
                central.extend_from_slice(&0x0314u16.to_le_bytes());
                central.extend_from_slice(&20u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&crc.to_le_bytes());
                central.extend_from_slice(&len.to_le_bytes());
                central.extend_from_slice(&len.to_le_bytes());
                central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&(unix_mode << 16).to_le_bytes());
                central.extend_from_slice(&offset.to_le_bytes());
                central.extend_from_slice(name_bytes);
            }
            let cd_offset = out.len() as u32;
            let cd_len = central.len() as u32;
            out.extend_from_slice(&central);
            out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            out.extend_from_slice(&cd_len.to_le_bytes());
            out.extend_from_slice(&cd_offset.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            std::fs::write(dest, out).unwrap();
        }

        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        #[test]
        fn failed_install_on_quit_refresh_keeps_earlier_staged_exit_hook() {
            // Run in an isolated child process so mutating process-global
            // `AT_EXIT` / `PROGRAM` cannot race with parallel `restart` tests.
            const SUBPROCESS_ENV: &str = "NSH_TEST_INSTALL_ON_QUIT_SUBPROCESS";
            if std::env::var_os(SUBPROCESS_ENV).is_none() {
                let exe = std::env::current_exe().unwrap();
                let out = std::process::Command::new(exe)
                    .args([
                        "--exact",
                        "runtime::updater::native::tests::failed_install_on_quit_refresh_keeps_earlier_staged_exit_hook",
                        "--nocapture",
                    ])
                    .env(SUBPROCESS_ENV, "1")
                    .output()
                    .unwrap();
                let stdout = String::from_utf8_lossy(&out.stdout);
                assert!(
                    out.status.success() && stdout.contains("1 passed"),
                    "subprocess did not pass test: stdout={stdout} stderr={}",
                    String::from_utf8_lossy(&out.stderr)
                );
                return;
            }

            let dir = TempDir::new("refresh-hook");
            let root = dir.0.join("app");
            let exe_name = if cfg!(windows) { "App.exe" } else { "App" };
            let exe = root.join(exe_name);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(&exe, b"1.0.0").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            }

            let archive_v2 = dir.0.join("v2.zip");
            write_stored_zip(
                &archive_v2,
                &[(&format!("app/{exe_name}"), b"2.0.0", 0o100755)],
            );
            let bad_v3 = dir.0.join("v3-bad.zip");
            std::fs::write(&bad_v3, b"not an archive").unwrap();

            let installation = nsh_updater::install::Installation::directory(&root, &exe).unwrap();
            let make_pending = |version: &str, archive: PathBuf| {
                let mut available = Available::default();
                available.version = version.to_owned();
                Rc::new(Pending {
                    host: Arc::new(Channels(Default::default())),
                    available,
                    dir: dir.0.clone(),
                    archive: RefCell::new(Some(named(archive))),
                    installation: installation.clone(),
                })
            };

            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let sys = System::default();
            let found = sys.locals.get::<Found>();

            *found.0.borrow_mut() = Some(make_pending("2.0.0", archive_v2));
            rt.block_on(install_on_quit(sys.clone(), None)).unwrap();

            *found.0.borrow_mut() = Some(make_pending("3.0.0", bad_v3));
            assert!(rt.block_on(install_on_quit(sys.clone(), None)).is_err());
            // Nor does a failed install now: the update staged for the quit
            // is still the one that installs.
            assert!(rt.block_on(install(sys.clone(), None)).is_err());

            crate::restart::run_at_exit();
            assert_eq!(std::fs::read(&exe).unwrap(), b"2.0.0");
        }

        /// End-to-end on-disk staging, swap timing, and `quitRequest` behavior
        /// of `promptForUpdate()`'s Install and Relaunch (`UpdatePrompt::install_and_restart`)
        /// vs imperative `installAndRestart()` (`native::install`).
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        #[test]
        fn prompt_install_and_restart_quit_request_flows() {
            const CASE_ENV: &str = "NSH_TEST_PROMPT_QUIT_REQUEST_CASE";
            let Some(case) = std::env::var_os(CASE_ENV) else {
                let exe = std::env::current_exe().unwrap();
                for case in [
                    "no_listener_direct",
                    "listener_approve_later",
                    "listener_cmd_q_while_waiting",
                    "listener_unanswered_retry_and_install_on_quit",
                    "listener_second_press_reuses_staged_and_quit_restarts",
                    "listener_quit_during_restage_keeps_held_update",
                    "listener_cmd_q_during_staging_cancels_relaunch",
                    "listener_same_turn_dispose_and_quit_during_staging_does_not_restart",
                    "listener_same_turn_dispose_and_quit_during_restage_keeps_held_update",
                    "listener_prompt_close_cancels_relaunch",
                    "listener_cancel_preserves_prior_install_on_quit",
                    "listener_failed_install_on_quit_still_cancels_relaunch",
                    "imperative_install_bypasses_quit_request",
                ] {
                    let out = std::process::Command::new(&exe)
                        .args([
                            "--exact",
                            "runtime::updater::native::tests::prompt_install_and_restart_quit_request_flows",
                            "--nocapture",
                        ])
                        .env(CASE_ENV, case)
                        .output()
                        .unwrap();
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    assert!(
                        out.status.success() && stdout.contains("1 passed"),
                        "{case}: stdout={stdout} stderr={}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                }
                return;
            };
            let case = case.to_string_lossy();

            use crate::{
                ApproxTextEngine, Command, Core, EventKind, EventPayload, MountBatch, MountItem,
                ROOT_ID, Size,
                desktop::{DesktopCommand, WindowEvent},
                element::{
                    Component, IntoElement, NoEvent, Root, Scope,
                    desktop::{on_quit_request, on_reopen, quit},
                    spawn, view,
                },
                geometry::px,
            };

            let dir = TempDir::new(&format!("prompt-qr-{case}"));
            let root = dir.0.join("app");
            let exe_name = if cfg!(windows) { "App.exe" } else { "App" };
            let exe = root.join(exe_name);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(&exe, b"1.0.0").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            }

            let archive_v2 = dir.0.join("v2.zip");
            write_stored_zip(
                &archive_v2,
                &[(&format!("app/{exe_name}"), b"2.0.0", 0o100755)],
            );
            let archive_v3 = dir.0.join("v3.zip");
            write_stored_zip(
                &archive_v3,
                &[(&format!("app/{exe_name}"), b"3.0.0", 0o100755)],
            );

            let installation = nsh_updater::install::Installation::directory(&root, &exe).unwrap();
            let make_pending = |version: &str, archive: Archive| {
                let mut available = Available::default();
                available.version = version.to_owned();
                Rc::new(Pending {
                    host: Arc::new(Channels(Default::default())),
                    available,
                    dir: dir.0.clone(),
                    archive: RefCell::new(Some(archive)),
                    installation: installation.clone(),
                })
            };
            let pending = make_pending("2.0.0", named(archive_v2.clone()));
            let pending_v3 = make_pending("3.0.0", named(archive_v3.clone()));
            let sys = System::default();
            *sys.locals.get::<Found>().0.borrow_mut() = Some(pending.clone());
            let prompt_v2 = UpdatePrompt::for_test(sys.clone(), "2.0.0".into(), pending);
            let prompt_v3 = UpdatePrompt::for_test(sys.clone(), "3.0.0".into(), pending_v3);
            let prompt = if case == "listener_cancel_preserves_prior_install_on_quit" {
                prompt_v3.clone()
            } else {
                prompt_v2.clone()
            };

            type Trigger = Rc<dyn Fn()>;
            type SignalTrigger = Rc<dyn Fn(tokio::sync::oneshot::Receiver<()>)>;

            #[derive(Default)]
            struct HarnessState {
                listen: bool,
                heard: Rc<Cell<usize>>,
                approve_on_request: Rc<Cell<bool>>,
                done: Rc<RefCell<Option<Result<(), String>>>>,
                done_v3: Rc<RefCell<Option<Result<(), String>>>>,
                pending_action: RefCell<Option<Box<dyn FnOnce()>>>,
                trigger: RefCell<Option<Trigger>>,
                trigger_v3: RefCell<Option<Trigger>>,
                trigger_on_quit: RefCell<Option<Trigger>>,
                trigger_open_prompt: RefCell<Option<Trigger>>,
                trigger_close_prompt: RefCell<Option<Trigger>>,
                trigger_cancel_quit_request: RefCell<Option<Trigger>>,
                trigger_imperative: RefCell<Option<Trigger>>,
                trigger_app_quit: RefCell<Option<Trigger>>,
                trigger_dispose_and_quit_on_signal: RefCell<Option<SignalTrigger>>,
                listener_owner: RefCell<Option<crate::element::Owner>>,
                prompt_window: RefCell<Option<crate::element::desktop::WindowRef>>,
            }

            thread_local! {
                static STATE: RefCell<Option<(HarnessState, UpdatePrompt, UpdatePrompt, System)>> = const { RefCell::new(None) };
            }

            struct Harness;
            impl Component for Harness {
                type Props = ();
                type Event = NoEvent;

                fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
                    on_reopen(|| {
                        let work = STATE.with(|slot| {
                            slot.borrow()
                                .as_ref()
                                .and_then(|(s, _, _, _)| s.pending_action.borrow_mut().take())
                        });
                        if let Some(work) = work {
                            work();
                        }
                    });
                    STATE.with(|slot| {
                        let slot = slot.borrow();
                        let (state, prompt, prompt_v3, sys) = slot.as_ref().unwrap();
                        if state.listen {
                            let heard = state.heard.clone();
                            let approve = state.approve_on_request.clone();
                            let (listener_owner, ()) = crate::element::create_root(move || {
                                on_quit_request(move || {
                                    heard.set(heard.get() + 1);
                                    if approve.get() {
                                        quit();
                                    }
                                });
                            });
                            *state.listener_owner.borrow_mut() = Some(listener_owner);
                        }
                        let owner = crate::element::Owner::current();
                        {
                            let prompt = prompt.clone();
                            let done = state.done.clone();
                            *state.trigger.borrow_mut() = Some(Rc::new(move || {
                                *done.borrow_mut() = None;
                                let done = done.clone();
                                let fut = prompt.install_and_restart();
                                owner.run(|| {
                                    spawn(async move {
                                        *done.borrow_mut() = Some(fut.await);
                                    });
                                });
                            }));
                        }
                        {
                            let prompt_v3 = prompt_v3.clone();
                            let done_v3 = state.done_v3.clone();
                            *state.trigger_v3.borrow_mut() = Some(Rc::new(move || {
                                *done_v3.borrow_mut() = None;
                                let done_v3 = done_v3.clone();
                                let fut = prompt_v3.install_and_restart();
                                owner.run(|| {
                                    spawn(async move {
                                        *done_v3.borrow_mut() = Some(fut.await);
                                    });
                                });
                            }));
                        }
                        {
                            let prompt = prompt.clone();
                            let done = state.done.clone();
                            *state.trigger_on_quit.borrow_mut() = Some(Rc::new(move || {
                                *done.borrow_mut() = None;
                                let done = done.clone();
                                let fut = prompt.install_on_quit();
                                owner.run(|| {
                                    spawn(async move {
                                        *done.borrow_mut() = Some(fut.await);
                                    });
                                });
                            }));
                        }
                        {
                            let prompt = prompt.clone();
                            *state.trigger_open_prompt.borrow_mut() = Some(Rc::new(move || {
                                owner.run(|| {
                                    super::prompt::set_update_presenter(|_| {
                                        let win = crate::element::desktop::open_window(
                                            crate::element::desktop::window()
                                                .id("nsh-updater")
                                                .content(view),
                                        );
                                        STATE.with(|slot| {
                                            if let Some((s, _, _, _)) = slot.borrow().as_ref() {
                                                *s.prompt_window.borrow_mut() = win.clone();
                                            }
                                        });
                                        win.is_some()
                                    });
                                    assert!(super::prompt::present(&prompt));
                                });
                            }));
                        }
                        *state.trigger_close_prompt.borrow_mut() = Some(Rc::new(move || {
                            owner.run(|| {
                                let win = STATE.with(|slot| {
                                    slot.borrow().as_ref().and_then(|(s, _, _, _)| {
                                        s.prompt_window.borrow_mut().take()
                                    })
                                });
                                win.expect("prompt window was opened").close();
                            });
                        }));
                        *state.trigger_cancel_quit_request.borrow_mut() =
                            Some(Rc::new(move || {
                                owner.run(crate::element::desktop::cancel_quit_request);
                            }));
                        {
                            let sys = sys.clone();
                            let done = state.done.clone();
                            *state.trigger_imperative.borrow_mut() = Some(Rc::new(move || {
                                *done.borrow_mut() = None;
                                let done = done.clone();
                                let fut = install(sys.clone(), None);
                                owner.run(|| {
                                    spawn(async move {
                                        *done.borrow_mut() =
                                            Some(fut.await.map_err(|e| e.message().to_owned()));
                                    });
                                });
                            }));
                        }
                        *state.trigger_app_quit.borrow_mut() = Some(Rc::new(move || {
                            owner.run(quit);
                        }));
                        *state.trigger_dispose_and_quit_on_signal.borrow_mut() =
                            Some(Rc::new(move |go: tokio::sync::oneshot::Receiver<()>| {
                                owner.run(|| {
                                    spawn(async move {
                                        let _ = go.await;
                                        let listener_owner = STATE.with(|slot| {
                                            slot.borrow().as_ref().and_then(|(s, _, _, _)| {
                                                s.listener_owner.borrow_mut().take()
                                            })
                                        });
                                        listener_owner.expect("listener registered").dispose();
                                        quit();
                                    });
                                });
                            }));
                    });
                    view()
                }
            }

            let heard = Rc::new(Cell::new(0usize));
            let approve_on_request = Rc::new(Cell::new(false));
            let done = Rc::new(RefCell::new(None));
            let done_v3 = Rc::new(RefCell::new(None));
            let listen = case != "no_listener_direct";
            STATE.with(|slot| {
                *slot.borrow_mut() = Some((
                    HarnessState {
                        listen,
                        heard: heard.clone(),
                        approve_on_request: approve_on_request.clone(),
                        done: done.clone(),
                        done_v3: done_v3.clone(),
                        ..Default::default()
                    },
                    prompt,
                    prompt_v3,
                    sys.clone(),
                ));
            });

            let mut core = Core::new(ApproxTextEngine, Size::new(px(100.0), px(100.0)));
            core.set_environment(crate::element::Environment {
                os: crate::platform::Os::Linux,
                idiom: crate::platform::Idiom::Desktop,
                ..Default::default()
            });
            core.mount_root(&Root::of::<Harness>());
            let _ = core.commit();

            fn root_commands(batch: Option<MountBatch>) -> Vec<DesktopCommand> {
                batch
                    .map(|b| {
                        b.items
                            .into_iter()
                            .filter_map(|item| match item {
                                MountItem::Command {
                                    id: ROOT_ID,
                                    command: Command::Desktop(cmd),
                                } => Some(*cmd),
                                _ => None,
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            }

            fn pump_until(
                core: &mut Core<ApproxTextEngine>,
                mut pred: impl FnMut(&[DesktopCommand]) -> bool,
            ) -> Vec<DesktopCommand> {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                let mut seen = Vec::new();
                while std::time::Instant::now() < deadline {
                    core.run_component_tasks();
                    seen.extend(root_commands(core.commit()));
                    if pred(&seen) {
                        return seen;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                panic!("timed out waiting for condition; commands={seen:?}");
            }

            let call = |core: &mut Core<ApproxTextEngine>,
                        which: fn(&HarnessState) -> Option<Trigger>| {
                STATE.with(|slot| {
                    let slot = slot.borrow();
                    let state = &slot.as_ref().unwrap().0;
                    let f = which(state).unwrap();
                    *state.pending_action.borrow_mut() = Some(Box::new(move || f()));
                });
                core.reopened();
            };

            match case.as_ref() {
                "no_listener_direct" => {
                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds =
                        pump_until(&mut core, |cmds| cmds.contains(&DesktopCommand::Restart));
                    assert!(cmds.contains(&DesktopCommand::Restart), "{cmds:?}");
                    assert_eq!(heard.get(), 0);
                    assert_eq!(
                        std::fs::read(&exe).unwrap(),
                        b"2.0.0",
                        "direct path replaces files before restarting"
                    );
                    assert!(!archive_v2.exists(), "archive removed after direct swap");
                    assert!(
                        done.borrow().is_none(),
                        "direct install_and_restart stays pending while restarting"
                    );
                }
                "listener_approve_later" => {
                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(heard.get(), 1, "quitRequest emitted once");
                    assert!(
                        !cmds.contains(&DesktopCommand::Quit)
                            && !cmds.contains(&DesktopCommand::Restart),
                        "must not quit/restart before app approves: {cmds:?}"
                    );
                    assert_eq!(
                        std::fs::read(&exe).unwrap(),
                        b"1.0.0",
                        "installed files must not be swapped before app approves quitting"
                    );
                    assert!(archive_v2.exists(), "archive kept until exit swap");

                    // App finishes saving and calls `quit()` -> converts to `Restart`.
                    call(&mut core, |s| s.trigger_app_quit.borrow().clone());
                    let cmds = root_commands(core.commit());
                    assert_eq!(cmds, [DesktopCommand::Restart]);
                    // Still untouched until exit hook runs.
                    assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");

                    crate::restart::run_at_exit();
                    assert_eq!(std::fs::read(&exe).unwrap(), b"2.0.0");
                    assert!(!archive_v2.exists(), "archive removed after exit swap");
                }
                "listener_cmd_q_while_waiting" => {
                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(heard.get(), 1);
                    assert!(cmds.is_empty(), "{cmds:?}");
                    assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");

                    // Cmd+Q / OS logout (`WindowEvent::QuitRequest`) arrives while waiting.
                    approve_on_request.set(true);
                    core.component_event(
                        ROOT_ID,
                        EventKind::Window,
                        &EventPayload::Window(Box::new(WindowEvent::QuitRequest)),
                    );
                    let cmds = root_commands(core.commit());
                    assert_eq!(heard.get(), 2);
                    assert_eq!(
                        cmds,
                        [DesktopCommand::Quit],
                        "Cmd+Q while waiting must quit WITHOUT restarting"
                    );

                    // Unapproved prompt relaunch was dropped without arming
                    // AT_EXIT: disk remains untouched on exit.
                    crate::restart::run_at_exit();
                    assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");
                }
                "listener_unanswered_retry_and_install_on_quit" => {
                    // First click: unanswered listener -> app keeps running, disk untouched.
                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(heard.get(), 1);
                    assert!(cmds.is_empty(), "{cmds:?}");
                    assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");

                    // Retry clicking Install and Relaunch -> succeeds again cleanly.
                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(heard.get(), 2);
                    assert!(cmds.is_empty(), "{cmds:?}");
                    assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");

                    // Switch to Install on Quit -> clears pending relaunch.
                    call(&mut core, |s| s.trigger_on_quit.borrow().clone());
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert!(cmds.is_empty(), "{cmds:?}");

                    // Subsequent app `quit()` quits WITHOUT restarting.
                    call(&mut core, |s| s.trigger_app_quit.borrow().clone());
                    let cmds = root_commands(core.commit());
                    assert_eq!(cmds, [DesktopCommand::Quit]);
                    crate::restart::run_at_exit();
                    assert_eq!(std::fs::read(&exe).unwrap(), b"2.0.0");
                }
                "listener_second_press_reuses_staged_and_quit_restarts" => {
                    // First press stages v2.0.0 and emits quitRequest.
                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(heard.get(), 1);
                    assert!(cmds.is_empty(), "{cmds:?}");
                    assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");

                    // Arm a StagePause barrier: a second press for the same
                    // update must reuse the already-staged copy instead of
                    // dropping it and re-unpacking.
                    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
                    let (_release_tx, release_rx) = std::sync::mpsc::channel();
                    *sys.locals.get::<StagePause>().0.borrow_mut() = Some((entered_tx, release_rx));

                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(heard.get(), 2, "second press re-emits quitRequest");
                    assert!(cmds.is_empty(), "{cmds:?}");
                    assert!(
                        entered_rx.try_recv().is_err(),
                        "second press must reuse the staged copy without re-unpacking"
                    );

                    // App finishes saving and calls `quit()` -> still restarts into 2.0.0.
                    call(&mut core, |s| s.trigger_app_quit.borrow().clone());
                    let cmds = root_commands(core.commit());
                    assert_eq!(cmds, [DesktopCommand::Restart]);
                    crate::restart::run_at_exit();
                    assert_eq!(std::fs::read(&exe).unwrap(), b"2.0.0");
                }
                "listener_quit_during_restage_keeps_held_update" => {
                    // First press stages v2.0.0 and holds it on Core.
                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(heard.get(), 1);
                    assert!(cmds.is_empty(), "{cmds:?}");

                    // Start staging a different update (v3.0.0) and pause inside
                    // `stage_for_quit` BEFORE staging ends.
                    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
                    let (release_tx, release_rx) = std::sync::mpsc::channel();
                    *sys.locals.get::<StagePause>().0.borrow_mut() = Some((entered_tx, release_rx));

                    call(&mut core, |s| s.trigger_v3.borrow().clone());
                    let cmds = pump_until(&mut core, |_| entered_rx.try_recv().is_ok());
                    assert!(cmds.is_empty(), "{cmds:?}");
                    assert!(done_v3.borrow().is_none(), "staging is paused in flight");

                    // App finishes saving and calls `quit()` BEFORE staging ends:
                    // the held v2.0.0 copy must still be armed and converted to Restart.
                    call(&mut core, |s| s.trigger_app_quit.borrow().clone());
                    let cmds = root_commands(core.commit());
                    assert_eq!(
                        cmds,
                        [DesktopCommand::Restart],
                        "quit() during in-flight re-stage must still restart with held update"
                    );

                    // Release the superseded in-flight staging: it must NOT ask
                    // again or overwrite the armed v2.0.0 exit hook.
                    release_tx.send(()).unwrap();
                    let cmds = pump_until(&mut core, |_| done_v3.borrow().is_some());
                    assert_eq!(done_v3.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(
                        heard.get(),
                        1,
                        "superseded staging must not re-emit quitRequest"
                    );
                    assert!(cmds.is_empty(), "{cmds:?}");

                    crate::restart::run_at_exit();
                    assert_eq!(
                        std::fs::read(&exe).unwrap(),
                        b"2.0.0",
                        "exit swap must install the approved v2.0.0, not 1.0.0 or superseded 3.0.0"
                    );
                }
                "listener_cmd_q_during_staging_cancels_relaunch" => {
                    // Pause inside `stage_for_quit` BEFORE staging ends.
                    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
                    let (release_tx, release_rx) = std::sync::mpsc::channel();
                    *sys.locals.get::<StagePause>().0.borrow_mut() = Some((entered_tx, release_rx));

                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds = pump_until(&mut core, |_| entered_rx.try_recv().is_ok());
                    assert!(cmds.is_empty(), "{cmds:?}");
                    assert_eq!(
                        heard.get(),
                        0,
                        "quitRequest has not fired before staging ends"
                    );
                    assert!(done.borrow().is_none());

                    // Ctrl+Q / Cmd+Q arrives WHILE `stage_for_quit` is unpacking.
                    core.component_event(
                        ROOT_ID,
                        EventKind::Window,
                        &EventPayload::Window(Box::new(WindowEvent::QuitRequest)),
                    );
                    let cmds = root_commands(core.commit());
                    assert_eq!(heard.get(), 1, "listener heard the external Ctrl+Q / Cmd+Q");
                    assert!(cmds.is_empty(), "{cmds:?}");

                    // Unpacking now finishes: the superseding quit request must
                    // cancel this relaunch so the app is NOT asked a second time.
                    release_tx.send(()).unwrap();
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(
                        heard.get(),
                        1,
                        "cancelled staging must not emit a second quitRequest"
                    );
                    assert!(cmds.is_empty(), "{cmds:?}");

                    // App finishes saving and calls `quit()` -> plain Quit, stays 1.0.0.
                    call(&mut core, |s| s.trigger_app_quit.borrow().clone());
                    let cmds = root_commands(core.commit());
                    assert_eq!(
                        cmds,
                        [DesktopCommand::Quit],
                        "Ctrl+Q / Cmd+Q during staging must quit WITHOUT restarting"
                    );
                    crate::restart::run_at_exit();
                    assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");
                    assert!(archive_v2.exists());
                }
                "listener_same_turn_dispose_and_quit_during_staging_does_not_restart" => {
                    // Spawn the `dispose(); quit();` task FIRST so it gets a
                    // smaller task ID than `install_for_prompt`: `poll_ready()`
                    // sorts woken task IDs ascending and therefore runs
                    // `dispose(); quit();` before resuming `install_for_prompt`
                    // in the same batch, BEFORE `apply_action()` runs `Quit`.
                    let (dispose_tx, dispose_rx) = tokio::sync::oneshot::channel();
                    STATE.with(|slot| {
                        let slot = slot.borrow();
                        let state = &slot.as_ref().unwrap().0;
                        let f = state
                            .trigger_dispose_and_quit_on_signal
                            .borrow()
                            .clone()
                            .unwrap();
                        *state.pending_action.borrow_mut() = Some(Box::new(move || f(dispose_rx)));
                    });
                    core.reopened();
                    core.run_component_tasks();

                    // Pause inside `stage_for_quit` BEFORE staging ends.
                    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
                    let (release_tx, release_rx) = std::sync::mpsc::channel();
                    *sys.locals.get::<StagePause>().0.borrow_mut() = Some((entered_tx, release_rx));

                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds = pump_until(&mut core, |_| entered_rx.try_recv().is_ok());
                    assert!(cmds.is_empty(), "{cmds:?}");
                    assert_eq!(heard.get(), 0);

                    // Wake both tasks before the next `poll_ready()` so they
                    // run in one batch: `dispose(); quit();` clears the
                    // `quitRequest` listener first, then `install_for_prompt`
                    // resumes seeing `!asks_quit_on_request()` before `Quit`
                    // has been applied.
                    let (woken_tx, woken_rx) = std::sync::mpsc::channel();
                    core.set_task_notify(Arc::new(move || {
                        let _ = woken_tx.send(());
                    }));
                    dispose_tx.send(()).unwrap();
                    woken_rx
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .expect("dispose+quit task woke executor");
                    release_tx.send(()).unwrap();
                    woken_rx
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .expect("staging task woke executor");

                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(heard.get(), 0);
                    assert!(
                        cmds.contains(&DesktopCommand::Quit)
                            && !cmds.contains(&DesktopCommand::Restart),
                        "same-turn dispose()+quit() must stay a plain Quit: {cmds:?}"
                    );
                    crate::restart::run_at_exit();
                    assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");
                }
                "listener_same_turn_dispose_and_quit_during_restage_keeps_held_update" => {
                    // First press stages v2.0.0 and holds it on Core.
                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(heard.get(), 1);
                    assert!(cmds.is_empty(), "{cmds:?}");

                    // Spawn the `dispose(); quit();` task BEFORE `trigger_v3`
                    // so its smaller task ID makes `poll_ready()` (ascending
                    // ID order) run `dispose(); quit();` before resuming
                    // v3.0.0's `install_for_prompt` in the same batch.
                    let (dispose_tx, dispose_rx) = tokio::sync::oneshot::channel();
                    STATE.with(|slot| {
                        let slot = slot.borrow();
                        let state = &slot.as_ref().unwrap().0;
                        let f = state
                            .trigger_dispose_and_quit_on_signal
                            .borrow()
                            .clone()
                            .unwrap();
                        *state.pending_action.borrow_mut() = Some(Box::new(move || f(dispose_rx)));
                    });
                    core.reopened();
                    core.run_component_tasks();

                    // Start re-staging v3.0.0 and pause inside `stage_for_quit`.
                    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
                    let (release_tx, release_rx) = std::sync::mpsc::channel();
                    *sys.locals.get::<StagePause>().0.borrow_mut() = Some((entered_tx, release_rx));
                    call(&mut core, |s| s.trigger_v3.borrow().clone());
                    let cmds = pump_until(&mut core, |_| entered_rx.try_recv().is_ok());
                    assert!(cmds.is_empty(), "{cmds:?}");

                    let (woken_tx, woken_rx) = std::sync::mpsc::channel();
                    core.set_task_notify(Arc::new(move || {
                        let _ = woken_tx.send(());
                    }));
                    dispose_tx.send(()).unwrap();
                    woken_rx
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .expect("dispose+quit task woke executor");
                    release_tx.send(()).unwrap();
                    woken_rx
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .expect("v3 staging task woke executor");

                    let cmds = pump_until(&mut core, |_| done_v3.borrow().is_some());
                    assert_eq!(done_v3.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(heard.get(), 1);
                    assert_eq!(
                        cmds.iter()
                            .filter(|c| **c == DesktopCommand::Restart)
                            .count(),
                        1,
                        "same-turn dispose()+quit() approves v2 once without extra Restart: {cmds:?}"
                    );
                    assert!(
                        !cmds.contains(&DesktopCommand::Quit),
                        "approving v2 must convert Quit to Restart: {cmds:?}"
                    );
                    crate::restart::run_at_exit();
                    assert_eq!(
                        std::fs::read(&exe).unwrap(),
                        b"2.0.0",
                        "AT_EXIT must install approved v2.0.0, not unapproved v3.0.0"
                    );
                }
                "listener_prompt_close_cancels_relaunch" => {
                    // Open the prompt's built-in window through `prompt::present`,
                    // which registers the close cancellation inside `nsh-core`.
                    call(&mut core, |s| s.trigger_open_prompt.borrow().clone());
                    let _ = core.commit();

                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(heard.get(), 1);
                    assert!(cmds.is_empty(), "{cmds:?}");
                    assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");

                    // Closing the prompt window cancels the pending relaunch
                    // inside `nsh-core` (no public cancel_relaunch API needed).
                    call(&mut core, |s| s.trigger_close_prompt.borrow().clone());
                    let _ = core.commit();

                    // A later app `quit()` quits cleanly WITHOUT restarting
                    // and WITHOUT installing the cancelled update at exit.
                    call(&mut core, |s| s.trigger_app_quit.borrow().clone());
                    let cmds = root_commands(core.commit());
                    assert_eq!(cmds, [DesktopCommand::Quit]);
                    crate::restart::run_at_exit();
                    assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");
                }
                "listener_cancel_preserves_prior_install_on_quit" => {
                    // Prior `installOnQuit()` staged version 2.0.0 in AT_EXIT.
                    let prior_rt = tokio::runtime::Builder::new_current_thread()
                        .build()
                        .unwrap();
                    let prior_sys = STATE.with(|slot| slot.borrow().as_ref().unwrap().3.clone());
                    prior_rt.block_on(install_on_quit(prior_sys, None)).unwrap();

                    // Prompt offers version 3.0.0 and asks via `quitRequest`.
                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(heard.get(), 1);
                    assert!(cmds.is_empty(), "{cmds:?}");
                    assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");

                    // App cancels via `cancelQuitRequest()`.
                    call(&mut core, |s| {
                        s.trigger_cancel_quit_request.borrow().clone()
                    });
                    let _ = core.commit();

                    // A later quit does not restart, and exit still installs
                    // the preserved prior `installOnQuit()` version 2.0.0.
                    call(&mut core, |s| s.trigger_app_quit.borrow().clone());
                    let cmds = root_commands(core.commit());
                    assert_eq!(cmds, [DesktopCommand::Quit]);
                    crate::restart::run_at_exit();
                    assert_eq!(
                        std::fs::read(&exe).unwrap(),
                        b"2.0.0",
                        "cancelling promptForUpdate must preserve prior installOnQuit hook"
                    );
                }
                "listener_failed_install_on_quit_still_cancels_relaunch" => {
                    // Arm pending relaunch for version 2.0.0.
                    call(&mut core, |s| s.trigger.borrow().clone());
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert_eq!(done.borrow_mut().take(), Some(Ok(())));
                    assert_eq!(heard.get(), 1);
                    assert!(cmds.is_empty(), "{cmds:?}");

                    // Corrupt the archive so switching to Install on Quit fails.
                    std::fs::write(&archive_v2, b"corrupted").unwrap();
                    call(&mut core, |s| s.trigger_on_quit.borrow().clone());
                    let cmds = pump_until(&mut core, |_| done.borrow().is_some());
                    assert!(
                        matches!(done.borrow_mut().take(), Some(Err(_))),
                        "corrupted archive must fail install_on_quit"
                    );
                    assert!(cmds.is_empty(), "{cmds:?}");

                    // Even though install_on_quit failed, the old pending
                    // relaunch was already cleared before staging.
                    call(&mut core, |s| s.trigger_app_quit.borrow().clone());
                    let cmds = root_commands(core.commit());
                    assert_eq!(cmds, [DesktopCommand::Quit]);
                    crate::restart::run_at_exit();
                    assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");
                }
                "imperative_install_bypasses_quit_request" => {
                    // Imperative `installAndRestart()` stays out of scope of #9309:
                    // it still swaps and restarts directly even with a listener.
                    call(&mut core, |s| s.trigger_imperative.borrow().clone());
                    let cmds =
                        pump_until(&mut core, |cmds| cmds.contains(&DesktopCommand::Restart));
                    assert!(cmds.contains(&DesktopCommand::Restart), "{cmds:?}");
                    assert_eq!(
                        heard.get(),
                        0,
                        "imperative installAndRestart must not emit quitRequest"
                    );
                    assert_eq!(std::fs::read(&exe).unwrap(), b"2.0.0");
                }
                other => panic!("unknown case {other}"),
            }
        }

        /// The archive at `path` as a source names it that knows its hash.
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        fn named(path: PathBuf) -> Archive {
            let sha256 = nsh_updater::sha256(&std::fs::read(&path).unwrap());
            Archive {
                path,
                sha256: Some(sha256),
                size: None,
            }
        }

        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        #[test]
        fn an_archive_without_a_hash_does_not_install() {
            let dir = TempDir::new("no-hash");
            let root = dir.0.join("Pal");
            let exe = root.join("Pal.exe");
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(&exe, b"1.0.0").unwrap();
            let path = dir.0.join("v2.zip");
            write_stored_zip(&path, &[("Pal/Pal.exe", b"2.0.0", 0o100755)]);
            let installation = nsh_updater::install::Installation::directory(&root, &exe).unwrap();

            let mut archive = named(path);
            assert!(stage(&installation, &archive).is_ok());
            archive.sha256 = None;
            let err = stage(&installation, &archive).unwrap_err();
            assert!(err.contains("SHA-256"), "{err}");
            assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");
        }

        /// Serves the files of a release by their URLs.
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        struct Release(BTreeMap<&'static str, Vec<u8>>);

        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        impl UpdaterHost for Release {
            fn config(&self) -> Option<Vec<u8>> {
                None
            }

            fn get(&self, url: &str, from: u64, sink: UpdaterSink<'_>) -> Result<(), String> {
                let body = self.0.get(url).ok_or("not found")?;
                sink(from, &body[from as usize..], Some(body.len() as u64))
            }
        }

        /// The archive installed is the one the manifest names, also when the
        /// file changed after its download, and so is what a patch made.
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        #[test]
        fn a_download_changed_since_is_not_installed() {
            const ARCHIVE: &str = "https://x.dev/app.zip";
            const PATCH: &str = "https://x.dev/app.patch";
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();
            let exe_name = if cfg!(windows) { "App.exe" } else { "App" };
            let write_app = |root: &std::path::Path, version: &str| {
                std::fs::create_dir_all(root).unwrap();
                let exe = root.join(exe_name);
                std::fs::write(&exe, version).unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
                }
                exe
            };
            for patched in [false, true] {
                let dir = TempDir::new(if patched { "changed-patch" } else { "changed" });
                let root = dir.path().join("app");
                let exe = write_app(&root, "1.0.0");
                let zip_of = |name: &str, version: &[u8]| {
                    let path = dir.path().join(name);
                    write_stored_zip(&path, &[(&format!("app/{exe_name}"), version, 0o100755)]);
                    std::fs::read(&path).unwrap()
                };
                let archive = zip_of("new.zip", b"2.0.0");
                // As valid and as large as the one released.
                let other = zip_of("other.zip", b"6.6.6");
                assert_eq!(archive.len(), other.len());

                let installation =
                    nsh_updater::install::Installation::directory(&root, &exe).unwrap();
                let updates = dir.path().join("updates");
                let sha256 = nsh_updater::sha256(&archive);
                let mut available = Available::default();
                available.version = "2.0.0".into();
                available.url = ARCHIVE.into();
                available.size = Some(archive.len() as u64);
                let mut downloaded = updates.join(format!("download-{sha256}"));
                available.sha256 = Some(sha256);
                let mut files = BTreeMap::from([(ARCHIVE, archive)]);
                if patched {
                    let new = dir.path().join("build/app");
                    write_app(&new, "2.0.0");
                    let (mut base, mut tar, mut patch) = (Vec::new(), Vec::new(), Vec::new());
                    let mut delta = nsh_updater::Delta::default();
                    delta.from = "1.0.0".into();
                    delta.base = installation.delta_base(&mut base).unwrap();
                    delta.result = nsh_updater::delta::tree(&new, &mut tar).unwrap();
                    nsh_updater::delta::make(&base, &tar, &mut patch).unwrap();
                    delta.url = PATCH.into();
                    delta.sha256 = nsh_updater::sha256(&patch);
                    delta.size = patch.len() as u64;
                    downloaded = updates.join(format!("delta-{}.tar", delta.result));
                    available.delta = Some(delta);
                    files.insert(PATCH, patch);
                }
                let sys = System::default();
                let found = sys.locals.get::<Found>();
                *found.0.borrow_mut() = Some(Rc::new(Pending {
                    host: Arc::new(Release(files)),
                    available,
                    dir: updates,
                    archive: RefCell::new(None),
                    installation: installation.clone(),
                }));
                rt.block_on(download(sys.clone(), None, None)).unwrap();
                let genuine = std::fs::read(&downloaded).unwrap();

                std::fs::write(&downloaded, &other).unwrap();
                for error in [
                    rt.block_on(install_on_quit(sys.clone(), None)).unwrap_err(),
                    rt.block_on(prepare_install(sys.clone(), None)).unwrap_err(),
                ] {
                    assert!(error.message().contains("the manifest says"), "{error:?}");
                }
                assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");

                std::fs::write(&downloaded, genuine).unwrap();
                let archive = found.0.borrow().as_ref().unwrap().archive.borrow().clone();
                stage(&installation, &archive.unwrap())
                    .unwrap()
                    .finish()
                    .unwrap();
                assert_eq!(std::fs::read(&exe).unwrap(), b"2.0.0");
            }
        }

        #[cfg(windows)]
        #[test]
        fn windows_install_defers_locked_file_until_exit_and_updates_restart_program() {
            use std::os::windows::fs::OpenOptionsExt as _;

            const SUBPROCESS_ENV: &str = "NSH_TEST_INSTALL_LOCKED_FILE_SUBPROCESS";
            if std::env::var_os(SUBPROCESS_ENV).is_none() {
                let exe = std::env::current_exe().unwrap();
                let out = std::process::Command::new(exe)
                    .args([
                        "--exact",
                        "runtime::updater::native::tests::windows_install_defers_locked_file_until_exit_and_updates_restart_program",
                        "--nocapture",
                    ])
                    .env(SUBPROCESS_ENV, "1")
                    .output()
                    .unwrap();
                let stdout = String::from_utf8_lossy(&out.stdout);
                assert!(
                    out.status.success() && stdout.contains("1 passed"),
                    "subprocess did not pass test: stdout={stdout} stderr={}",
                    String::from_utf8_lossy(&out.stderr)
                );
                return;
            }

            const FILE_SHARE_READ: u32 = 1;

            let dir = TempDir::new("deferred-locked-file");
            let root = dir.0.join("Pal");
            let old_exe = root.join("Pal.exe");
            let assets = root.join("nsh/assets");
            let video = assets.join("intro.mp4");
            std::fs::create_dir_all(&assets).unwrap();
            std::fs::write(&old_exe, b"1.0.0").unwrap();
            std::fs::write(&video, b"video-v1").unwrap();

            let archive_v2 = dir.0.join("v2.zip");
            write_stored_zip(
                &archive_v2,
                &[
                    ("Endless/Endless.exe", b"2.0.0", 0o100755),
                    ("Endless/nsh/assets/intro.mp4", b"video-v2", 0o100644),
                ],
            );

            let locked = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&video)
                .unwrap();

            let installation =
                nsh_updater::install::Installation::directory(&root, &old_exe).unwrap();
            let mut available = Available::default();
            available.version = "2.0.0".to_owned();

            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let sys = System::default();
            *sys.locals.get::<Found>().0.borrow_mut() = Some(Rc::new(Pending {
                host: Arc::new(Channels(Default::default())),
                available,
                dir: dir.0.clone(),
                archive: RefCell::new(Some(named(archive_v2.clone()))),
                installation,
            }));

            rt.block_on(prepare_install(sys, None)).unwrap();

            // Still running with the media file locked: old files remain untouched.
            assert_eq!(std::fs::read(&old_exe).unwrap(), b"1.0.0");
            assert_eq!(std::fs::read(&video).unwrap(), b"video-v1");
            assert!(archive_v2.is_file());

            // Release the handle slightly after `run_at_exit` begins, as an
            // async Media Foundation worker thread may do after `Shutdown()`.
            let release = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(30));
                drop(locked);
            });
            crate::restart::run_at_exit();
            release.join().unwrap();

            let new_exe = root.join("Endless.exe");
            assert!(!old_exe.exists());
            assert_eq!(std::fs::read(&new_exe).unwrap(), b"2.0.0");
            assert_eq!(std::fs::read(&video).unwrap(), b"video-v2");
            assert_eq!(crate::restart::program_path().unwrap(), new_exe);
            assert!(!archive_v2.exists());
        }

        #[cfg(windows)]
        #[test]
        fn windows_install_rejects_file_held_by_another_process_without_deferring() {
            use std::{
                io::{BufRead as _, BufReader, Read as _, Write as _},
                os::windows::fs::OpenOptionsExt as _,
                process::{Command, Stdio},
            };

            const SUBPROCESS_ENV: &str = "NSH_TEST_INSTALL_EXTERNAL_LOCK_SUBPROCESS";
            const HOLD_ENV: &str = "NSH_TEST_CORE_HOLD_LOCK_PATH";
            const FILE_SHARE_READ: u32 = 1;

            if let Some(path) = std::env::var_os(HOLD_ENV) {
                let _file = std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(FILE_SHARE_READ)
                    .open(path)
                    .unwrap();
                println!("LOCKED");
                std::io::stdout().flush().unwrap();
                let _ = std::io::stdin().read(&mut [0u8; 1]);
                return;
            }
            if std::env::var_os(SUBPROCESS_ENV).is_none() {
                let exe = std::env::current_exe().unwrap();
                let out = Command::new(exe)
                    .args([
                        "--exact",
                        "runtime::updater::native::tests::windows_install_rejects_file_held_by_another_process_without_deferring",
                        "--nocapture",
                    ])
                    .env(SUBPROCESS_ENV, "1")
                    .output()
                    .unwrap();
                let stdout = String::from_utf8_lossy(&out.stdout);
                assert!(
                    out.status.success() && stdout.contains("1 passed"),
                    "subprocess did not pass test: stdout={stdout} stderr={}",
                    String::from_utf8_lossy(&out.stderr)
                );
                return;
            }

            struct ChildGuard(Option<std::process::Child>);
            impl Drop for ChildGuard {
                fn drop(&mut self) {
                    if let Some(mut child) = self.0.take() {
                        drop(child.stdin.take());
                        let _ = child.wait();
                    }
                }
            }

            let dir = TempDir::new("external-locked-file");
            let root = dir.0.join("Pal");
            let exe = root.join("Pal.exe");
            let assets = root.join("nsh/assets");
            let video = assets.join("intro.mp4");
            std::fs::create_dir_all(&assets).unwrap();
            std::fs::write(&exe, b"1.0.0").unwrap();
            std::fs::write(&video, b"video-v1").unwrap();

            let archive_v2 = dir.0.join("v2.zip");
            write_stored_zip(
                &archive_v2,
                &[
                    ("Pal/Pal.exe", b"2.0.0", 0o100755),
                    ("Pal/nsh/assets/intro.mp4", b"video-v1", 0o100644),
                ],
            );
            let archive_v3 = dir.0.join("v3.zip");
            write_stored_zip(
                &archive_v3,
                &[
                    ("Pal/Pal.exe", b"3.0.0", 0o100755),
                    ("Pal/nsh/assets/intro.mp4", b"video-v3", 0o100644),
                ],
            );

            let installation = nsh_updater::install::Installation::directory(&root, &exe).unwrap();
            let make_pending = |version: &str, archive: PathBuf| {
                let mut available = Available::default();
                available.version = version.to_owned();
                Rc::new(Pending {
                    host: Arc::new(Channels(Default::default())),
                    available,
                    dir: dir.0.clone(),
                    archive: RefCell::new(Some(named(archive))),
                    installation: installation.clone(),
                })
            };

            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let sys = System::default();
            let found = sys.locals.get::<Found>();

            *found.0.borrow_mut() = Some(make_pending("2.0.0", archive_v2));
            rt.block_on(install_on_quit(sys.clone(), None)).unwrap();
            let stages_before = std::fs::read_dir(&dir.0)
                .unwrap()
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .contains(".nsh-updater-staged-")
                })
                .count();
            assert_eq!(stages_before, 1);

            let test_exe = std::env::current_exe().unwrap();
            let mut child = Command::new(test_exe)
                .args([
                    "--exact",
                    "runtime::updater::native::tests::windows_install_rejects_file_held_by_another_process_without_deferring",
                    "--nocapture",
                ])
                .env(HOLD_ENV, &video)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let holder_pid = child.id();
            let mut reader = BufReader::new(child.stdout.take().unwrap());
            let mut line = String::new();
            loop {
                line.clear();
                let n = reader.read_line(&mut line).unwrap();
                assert!(n > 0, "lock-holder child exited before signaling LOCKED");
                if line.trim() == "LOCKED" {
                    break;
                }
            }
            let guard = ChildGuard(Some(child));

            *found.0.borrow_mut() = Some(make_pending("3.0.0", archive_v3.clone()));
            let err = rt.block_on(prepare_install(sys, None)).unwrap_err();
            let message = err.message();
            assert!(
                message.contains("intro.mp4")
                    && message.contains("in use by")
                    && message.contains(&holder_pid.to_string()),
                "expected locked file and holder pid {holder_pid} in error, got: {message}"
            );
            assert!(archive_v3.is_file());
            assert_eq!(std::fs::read(&exe).unwrap(), b"1.0.0");
            assert_eq!(std::fs::read(&video).unwrap(), b"video-v1");
            let stages_after = std::fs::read_dir(&dir.0)
                .unwrap()
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .contains(".nsh-updater-staged-")
                })
                .count();
            assert_eq!(stages_after, 1);

            drop(guard);
            crate::restart::run_at_exit();
            assert_eq!(std::fs::read(&exe).unwrap(), b"2.0.0");
            assert_eq!(std::fs::read(&video).unwrap(), b"video-v1");
        }

        /// A [`Channels`] whose first request waits for the test, as a slow
        /// server's does.
        struct Slow {
            channels: Channels,
            answer: std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        }

        impl Slow {
            /// The host, and what lets it answer (sent or dropped).
            fn new() -> (Arc<Slow>, std::sync::mpsc::Sender<()>) {
                let (answer, waits) = std::sync::mpsc::channel();
                let host = Slow {
                    channels: Channels(Default::default()),
                    answer: std::sync::Mutex::new(Some(waits)),
                };
                (Arc::new(host), answer)
            }
        }

        impl UpdaterHost for Slow {
            fn config(&self) -> Option<Vec<u8>> {
                self.channels.config()
            }

            fn get(&self, url: &str, from: u64, sink: UpdaterSink<'_>) -> Result<(), String> {
                let waits = self.answer.lock().unwrap().take();
                if let Some(waits) = waits {
                    let _ = waits.recv();
                }
                self.channels.get(url, from, sink)
            }
        }

        /// What the prompts of a desktop app showed, dismissed at once.
        #[derive(Clone, Default)]
        struct Shown {
            executor: Rc<crate::element::Executor>,
            /// The versions the prompt's window asked about.
            windows: Rc<RefCell<Vec<UpdatePrompt>>>,
            alerts: Rc<RefCell<Vec<String>>>,
            runtime: Rc<crate::element::Runtime>,
        }

        impl Shown {
            /// The app's tasks run until `done`, for at most ten seconds.
            async fn until(&self, done: impl Fn() -> bool) {
                let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
                while !done() {
                    assert!(std::time::Instant::now() < end, "the app waits forever");
                    self.step().await;
                }
            }

            /// Long enough for what waits on nothing to end.
            async fn settle(&self) {
                for _ in 0..20 {
                    self.step().await;
                }
            }

            /// Runs `work` to its end, its alerts dismissed.
            async fn run(&self, work: impl Future<Output = ()> + 'static) {
                let task = tokio::task::spawn_local(work);
                self.until(|| task.is_finished()).await;
                task.await.unwrap();
            }

            async fn step(&self) {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                for action in self.executor.take_actions() {
                    if let crate::element::Action::Dialog(dialog, answer) = action {
                        self.alerts
                            .borrow_mut()
                            .push(dialog.title.unwrap_or_default());
                        answer
                            .borrow_mut()
                            .deliver(crate::element::DialogReply::dismissed());
                    }
                }
            }

            fn alerts(&self) -> Vec<String> {
                self.alerts.borrow().clone()
            }

            fn windows(&self) -> Vec<String> {
                let windows = self.windows.borrow();
                windows.iter().map(|p| p.version.clone()).collect()
            }
        }

        /// Runs `work` as a desktop app's tasks.
        fn in_app<F: Future<Output = ()>>(work: impl FnOnce(Shown) -> F) {
            let shown = Shown::default();
            let runtime = shown.runtime.clone();
            runtime.set_services(shown.executor.clone());
            runtime.set_environment(crate::element::Environment {
                os: crate::platform::Os::Linux,
                idiom: crate::platform::Idiom::Desktop,
                ..Default::default()
            });
            let _entered = runtime.enter();
            let windows = shown.windows.clone();
            set_update_presenter(move |prompt| {
                windows.borrow_mut().push(prompt.clone());
                true
            });
            tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap()
                .block_on(tokio::task::LocalSet::new().run_until(work(shown)));
        }

        /// `promptForUpdate`, as the VM of `sys` calls it.
        async fn prompt_in(sys: System, options: UpdatePromptOptions) {
            let prompts = sys.locals.get();
            prompt::run(sys, prompts, options).await;
        }

        fn asks(channel: Option<&str>) -> UpdatePromptOptions {
            UpdatePromptOptions {
                channel: channel.map(str::to_owned),
                ..Default::default()
            }
        }

        fn checks(channel: Option<&str>) -> UpdateCheckOptions {
            UpdateCheckOptions {
                channel: channel.map(str::to_owned),
                ..Default::default()
            }
        }

        /// "Check for Updates…" while the check at startup waits for a slow
        /// server: the user hears what the source says, not that a check
        /// runs.
        #[test]
        fn a_prompt_waits_for_the_check_in_progress() {
            for (channel, alerts, windows) in [
                (None, &["You're up to date!"][..], &[][..]),
                (Some("beta"), &[], &["1.1.0-beta.1"]),
            ] {
                in_app(async |shown| {
                    let (host, answer) = Slow::new();
                    let sys = System::default().with_updater(Some(host));
                    let startup = tokio::task::spawn_local(check(sys.clone(), checks(channel)));
                    shown.settle().await;
                    let asked = tokio::task::spawn_local(prompt_in(sys, asks(channel)));
                    shown.settle().await;
                    assert_eq!(shown.alerts(), [""; 0]);
                    assert!(!startup.is_finished() && !asked.is_finished());
                    answer.send(()).unwrap();
                    shown.until(|| asked.is_finished()).await;
                    assert!(startup.await.unwrap().is_ok());
                    assert_eq!(shown.alerts(), alerts);
                    assert_eq!(shown.windows(), windows);
                });
            }
        }

        /// Choosing the menu item again and again during one check gives one
        /// answer, and a quiet check leaves the answer to the user's own.
        #[test]
        fn prompts_in_progress_give_one_answer() {
            in_app(async |shown| {
                let (host, answer) = Slow::new();
                let sys = System::default().with_updater(Some(host.clone()));
                let quiet = asks(Some("beta")).quiet(true);
                let startup = tokio::task::spawn_local(prompt_in(sys.clone(), quiet.clone()));
                shown.settle().await;
                let asked = tokio::task::spawn_local(prompt_in(sys.clone(), asks(Some("beta"))));
                shown.settle().await;
                for options in [asks(Some("beta")), quiet] {
                    prompt_in(sys.clone(), options).await;
                }
                assert_eq!(shown.windows(), [""; 0]);
                drop(answer);
                shown
                    .until(|| startup.is_finished() && asked.is_finished())
                    .await;
                assert_eq!(shown.windows(), ["1.1.0-beta.1"]);
                assert_eq!(shown.alerts(), [""; 0]);
                // Two checks, each a manifest and its signature.
                assert_eq!(host.channels.0.lock().unwrap().len(), 4);
                // Nothing is left behind: the next one checks again.
                shown.run(prompt_in(sys, asks(None))).await;
                assert_eq!(shown.alerts(), ["You're up to date!"]);
            });
        }

        /// A Rust app's calls give one answer too.
        #[test]
        fn a_rust_apps_prompts_give_one_answer() {
            in_app(async |shown| {
                let (host, answer) = Slow::new();
                shown.runtime.set_updater(Some(host));
                let ask = || tokio::task::spawn_local(prompt_for_update(asks(None)));
                let asked = [ask(), ask()];
                shown.settle().await;
                drop(answer);
                shown
                    .until(|| asked.iter().all(|asked| asked.is_finished()))
                    .await;
                assert_eq!(shown.alerts(), ["You're up to date!"]);
            });
        }

        /// While an update downloads there is nothing to check: the user
        /// gets the prompt that downloads it back, or hears about a download
        /// that has no window.
        #[test]
        fn a_prompt_says_that_an_update_is_in_progress() {
            in_app(async |shown| {
                let sys =
                    System::default().with_updater(Some(Arc::new(Channels(Default::default()))));
                let found = sys.locals.get::<Found>();
                // The app's own download.
                let download = begin(&found, Kind::Update).await.unwrap();
                prompt_in(sys.clone(), asks(None).quiet(true)).await;
                assert_eq!(shown.alerts(), [""; 0]);
                shown.run(prompt_in(sys, asks(None))).await;
                assert_eq!(shown.alerts(), ["Update in Progress"]);
                assert_eq!(shown.windows(), [""; 0]);
                drop(download);
            });
        }

        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        /// An update `host` serves, found by a check.
        fn pending_from(host: Arc<dyn UpdaterHost>, dir: &TempDir) -> Rc<Pending> {
            let dir = dir.path();
            let root = dir.join("app");
            let mut available = Available::default();
            available.url = "https://x.dev/a.tar.gz".into();
            Rc::new(Pending {
                host,
                available,
                dir: dir.join("updates"),
                archive: RefCell::new(None),
                installation: nsh_updater::install::Installation::directory(
                    &root,
                    &root.join("App"),
                )
                .unwrap(),
            })
        }

        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        #[test]
        fn a_prompt_that_downloads_comes_back() {
            in_app(async |shown| {
                let sys =
                    System::default().with_updater(Some(Arc::new(Channels(Default::default()))));
                prompt_in(sys.clone(), asks(Some("beta"))).await;
                let mut asked = shown.windows.borrow()[0].clone();
                let dir = TempDir::new("prompt-downloads");
                let (host, answer) = Slow::new();
                asked.update = Some(pending_from(host, &dir));
                let download = tokio::task::spawn_local(asked.download(|_, _| {}));
                shown.settle().await;
                prompt_in(sys.clone(), asks(Some("beta"))).await;
                assert_eq!(shown.windows(), ["1.1.0-beta.1"; 2]);
                // Cancelled, it is no longer the one that downloads.
                download.abort();
                drop(answer);
                shown.until(|| download.is_finished()).await;
                let found = sys.locals.get::<Found>();
                let _busy = begin(&found, Kind::Update).await.unwrap();
                shown.run(prompt_in(sys.clone(), asks(Some("beta")))).await;
                assert_eq!(shown.windows().len(), 2);
                assert_eq!(shown.alerts(), ["Update in Progress"]);
            });
        }

        #[test]
        fn operations_are_serial_and_release_on_error_or_cancellation() {
            use futures_util::FutureExt as _;

            let found = Found::default();
            let start = |kind| begin(&found, kind).now_or_never();
            for _ in 0..2 {
                // A download or an install refuses every other operation.
                let operation = start(Kind::Update).unwrap().unwrap();
                assert!(start(Kind::Update).unwrap().is_err());
                assert!(start(Kind::Check).unwrap().is_err());
                drop(operation);
                // A check has them wait.
                let operation = start(Kind::Check).unwrap().unwrap();
                assert!(start(Kind::Check).is_none());
                let mut waits = Box::pin(begin(&found, Kind::Update));
                assert!(waits.as_mut().now_or_never().is_none());
                drop(operation);
                assert!(waits.now_or_never().unwrap().is_ok());
            }
            assert!(start(Kind::Check).unwrap().is_ok());
        }

        /// A download that waited for a check does not get what the check
        /// put in the place of the update the user accepted.
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        #[test]
        fn a_download_refuses_an_update_a_check_replaced() {
            use futures_util::FutureExt as _;

            let dir = TempDir::new("replaced");
            let sys = System::default();
            let found = sys.locals.get::<Found>();
            *found.0.borrow_mut() =
                Some(pending_from(Arc::new(Channels(Default::default())), &dir));
            let check = begin(&found, Kind::Check).now_or_never().unwrap().unwrap();
            let mut waits = Box::pin(download(sys.clone(), None, None));
            assert!(waits.as_mut().now_or_never().is_none());
            *found.0.borrow_mut() =
                Some(pending_from(Arc::new(Channels(Default::default())), &dir));
            drop(check);
            let error = waits.now_or_never().unwrap().unwrap_err();
            assert_eq!(error.message(), changed().message());
        }

        /// The releases of a packaged app, the last one in the manifest.
        #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
        #[derive(Default)]
        struct Releases(std::sync::Mutex<Vec<(&'static str, Vec<u8>)>>);

        #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
        impl Releases {
            const CONFIG: &str = r#"{"id":"dev.noop.app","version":"1.0.0","github":"x/app"}"#;

            /// Publishes `version`, whose executable says which it is.
            fn publish(&self, version: &'static str, dir: &TempDir) {
                let archive = dir.path().join("release.zip");
                write_stored_zip(&archive, &[("app/App", version.as_bytes(), 0o100755)]);
                let bytes = std::fs::read(&archive).unwrap();
                self.0.lock().unwrap().push((version, bytes));
            }
        }

        #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
        impl UpdaterHost for Releases {
            fn config(&self) -> Option<Vec<u8>> {
                Some(Self::CONFIG.into())
            }

            fn get(&self, url: &str, _: u64, sink: UpdaterSink<'_>) -> Result<(), String> {
                let releases = self.0.lock().unwrap().clone();
                let archive = releases.iter().find(|(version, _)| url.ends_with(version));
                let body = match archive {
                    Some((_, archive)) => archive.clone(),
                    None => {
                        let (version, archive) = releases.last().unwrap();
                        let asset = serde_json::json!({
                            "url": version,
                            "sha256": nsh_updater::sha256(archive),
                            "size": archive.len(),
                        });
                        let mut platforms = serde_json::Map::new();
                        platforms.insert(nsh_updater::platform(), asset);
                        let manifest = serde_json::json!({
                            "id": "dev.noop.app", "version": version, "platforms": platforms,
                        });
                        serde_json::to_vec(&manifest).unwrap()
                    }
                };
                sink(0, &body, Some(body.len() as u64))
            }
        }

        /// The prompt's window installs the version it shows, whatever the
        /// app's own checks find and download while it is open.
        #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
        #[test]
        fn a_prompt_installs_the_version_it_shows() {
            // Only an installed app finds an update it can install: this
            // executable runs again as one, once for each stage of the
            // window at which the app checks. In the last one the app then
            // installs what its own check found.
            const STAGE: &str = "NSH_TEST_PROMPT_STAGE";
            let Some(stage) = std::env::var_os(STAGE) else {
                let this = std::env::current_exe().unwrap();
                for (stage, installed) in [
                    ("asks", "1.1.0"),
                    ("ready", "1.1.0"),
                    ("app downloads", "1.1.0"),
                    ("app installs", "1.2.0"),
                ] {
                    // Beside the executable, which is too large to copy.
                    let dir = format!("prompt-installs-{}", std::process::id());
                    let dir = TempDir(this.with_file_name(dir));
                    let root = dir.path().join("app");
                    let assets = root.join("nsh/assets");
                    std::fs::create_dir_all(&assets).unwrap();
                    std::fs::write(root.join("nsh/app.json"), r#"{"id":"dev.noop.app"}"#).unwrap();
                    std::fs::write(assets.join(nsh_updater::CONFIG_ASSET), Releases::CONFIG)
                        .unwrap();
                    let exe = root.join("App");
                    std::fs::hard_link(&this, &exe).unwrap();
                    let out = std::process::Command::new(&exe)
                        .args([
                            "--exact",
                            "runtime::updater::native::tests::a_prompt_installs_the_version_it_shows",
                            "--nocapture",
                        ])
                        .env(STAGE, stage)
                        .output()
                        .unwrap();
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    assert!(
                        out.status.success() && stdout.contains("1 passed"),
                        "{stage}: stdout={stdout} stderr={}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                    // The executable itself, were nothing installed: too
                    // long to print.
                    let now = std::fs::read(&exe).unwrap();
                    assert!(now == installed.as_bytes(), "{stage}: not {installed}");
                }
                return;
            };
            in_app(async |shown| {
                let dir = TempDir::new("prompt-installs-data");
                let releases = Arc::new(Releases::default());
                let mut sys = System::default().with_updater(Some(releases.clone()));
                sys.data_dir = Some(dir.path().to_owned());
                releases.publish("1.1.0", &dir);
                shown.run(prompt_in(sys.clone(), asks(None))).await;
                assert_eq!(shown.alerts(), [""; 0]);
                let window = shown.windows.borrow()[0].clone();
                assert_eq!(window.version, "1.1.0");
                let ready = stage == "ready" || stage == "app downloads";
                if ready {
                    window.download(|_, _| {}).await.unwrap();
                }
                releases.publish("1.2.0", &dir);
                let newer = check(sys.clone(), checks(None)).await.unwrap().unwrap();
                assert_eq!(newer.version, "1.2.0");
                if stage == "app downloads" || stage == "app installs" {
                    download(sys.clone(), None, None).await.unwrap();
                }
                if !ready {
                    window.download(|_, _| {}).await.unwrap();
                }
                if stage == "app installs" {
                    install_on_quit(sys, None).await.unwrap();
                } else {
                    window.install_on_quit().await.unwrap();
                }
            });
            crate::restart::run_at_exit();
        }

        /// Cancelling a download that waits for a check ends it at once.
        #[test]
        fn a_download_that_waits_for_a_check_can_be_cancelled() {
            use futures_util::FutureExt as _;

            let sys = System::default();
            let found = sys.locals.get::<Found>();
            let _check = begin(&found, Kind::Check).now_or_never().unwrap().unwrap();
            let signal = AbortSignal::default();
            let mut waits = Box::pin(download(sys, None, Some(signal.clone())));
            assert!(waits.as_mut().now_or_never().is_none());
            signal.abort();
            let error = waits.now_or_never().unwrap().unwrap_err();
            assert_eq!(error.message(), aborted().message());
        }

        struct TempDir(PathBuf);

        impl TempDir {
            fn new(name: &str) -> Self {
                static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let dir = std::env::temp_dir().join(format!(
                    "nsh-core-updater-{name}-{}-{n}",
                    std::process::id()
                ));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).unwrap();
                Self(dir)
            }

            fn path(&self) -> &std::path::Path {
                &self.0
            }
        }

        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        /// Scripted `UpdaterHost` for testing range resume, fallback, 416,
        /// server-capped slices and OTA package verification.
        struct ScriptedHost {
            payload: Vec<u8>,
            /// Each payload `get` pops one scripted action from the front.
            script: std::sync::Mutex<std::collections::VecDeque<ScriptedResponse>>,
            /// Byte offsets requested in order.
            offsets: std::sync::Mutex<Vec<u64>>,
            /// Optional package manifest + verify result for `download_package`.
            package_config: Option<Vec<u8>>,
            package_manifest: Option<Vec<u8>>,
            verify_error: Option<String>,
            verify_calls: std::sync::atomic::AtomicUsize,
            /// Every URL asked for, in order.
            urls: std::sync::Mutex<Vec<String>>,
            /// The extensions it reports installed.
            installed: Vec<crate::runtime::ExtensionInfo>,
            /// `verify_extension`'s (id, newer than) calls.
            extension_verified: std::sync::Mutex<Vec<(String, u64)>>,
            /// The profile it reports (`host_profile`).
            profile: nsh_updater::HostProfile,
        }

        enum ScriptedResponse {
            /// Send `bytes` from `from` (or `0` when `from == 0`), then fail with `err`.
            DropAfter { bytes: usize, err: &'static str },
            /// Honor `Range` (`206` when `from > 0`, `200` when `from == 0`) for the rest of `payload`.
            Complete,
            /// Honor `Range` (`206`) for at most `max_bytes` from `from` (server-capped slice).
            CappedSlice(usize),
            /// Ignore `Range` and send full `payload` as `200 OK`.
            IgnoreRangeFull,
            /// Reply `416 Range Not Satisfiable`.
            Unsatisfiable,
            /// Fail immediately before sending headers.
            ImmediateErr(&'static str),
        }

        impl ScriptedHost {
            fn new(payload: &[u8], script: impl IntoIterator<Item = ScriptedResponse>) -> Self {
                Self {
                    payload: payload.to_vec(),
                    script: std::sync::Mutex::new(script.into_iter().collect()),
                    offsets: std::sync::Mutex::new(Vec::new()),
                    package_config: None,
                    package_manifest: None,
                    verify_error: None,
                    verify_calls: std::sync::atomic::AtomicUsize::new(0),
                    urls: std::sync::Mutex::new(Vec::new()),
                    installed: Vec::new(),
                    extension_verified: std::sync::Mutex::new(Vec::new()),
                    profile: nsh_updater::HostProfile::new(env!("CARGO_PKG_VERSION")),
                }
            }

            fn offsets(&self) -> Vec<u64> {
                self.offsets.lock().unwrap().clone()
            }
        }

        impl UpdaterHost for ScriptedHost {
            fn config(&self) -> Option<Vec<u8>> {
                self.package_config.clone()
            }

            fn get(&self, url: &str, from: u64, sink: UpdaterSink<'_>) -> Result<(), String> {
                self.urls.lock().unwrap().push(url.to_owned());
                if let Some(manifest) = &self.package_manifest
                    && !url.ends_with(".nshpkg")
                {
                    if url.ends_with(".sig") {
                        let sig = nsh_updater::sign(SECRET, manifest).unwrap();
                        return sink(0, sig.as_bytes(), Some(sig.len() as u64));
                    }
                    return sink(0, manifest, Some(manifest.len() as u64));
                }
                self.offsets.lock().unwrap().push(from);
                let action = self
                    .script
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("scripted response");
                let total = Some(self.payload.len() as u64);
                let start = from as usize;
                match action {
                    ScriptedResponse::DropAfter { bytes, err } => {
                        let end = (start + bytes).min(self.payload.len());
                        if start < end {
                            sink(from, &self.payload[start..end], total)?;
                        }
                        Err(err.to_owned())
                    }
                    ScriptedResponse::Complete => sink(from, &self.payload[start..], total),
                    ScriptedResponse::CappedSlice(max_bytes) => {
                        let end = (start + max_bytes).min(self.payload.len());
                        sink(from, &self.payload[start..end], total)
                    }
                    ScriptedResponse::IgnoreRangeFull => sink(0, &self.payload, total),
                    ScriptedResponse::Unsatisfiable => Ok(()),
                    ScriptedResponse::ImmediateErr(err) => Err(err.to_owned()),
                }
            }

            fn verify_package(
                &self,
                _file: &std::path::Path,
                _updates: &std::path::Path,
                _app_id: &str,
                _roots: &[String],
                _newer_than: u64,
            ) -> Result<PackageVersion, String> {
                self.verify_calls
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if let Some(err) = &self.verify_error {
                    return Err(err.clone());
                }
                Ok(PackageVersion {
                    version: "1.0.1".into(),
                    build: 2,
                })
            }

            fn installed_extensions(&self) -> Vec<crate::runtime::ExtensionInfo> {
                self.installed.clone()
            }

            fn verify_extension(
                &self,
                file: &std::path::Path,
                _updates: &std::path::Path,
                id: &str,
                _roots: &[String],
                newer_than: u64,
            ) -> Result<PackageVersion, String> {
                assert!(file.exists());
                self.extension_verified
                    .lock()
                    .unwrap()
                    .push((id.to_owned(), newer_than));
                if let Some(err) = &self.verify_error {
                    return Err(err.clone());
                }
                Ok(PackageVersion {
                    version: "2.0.1".into(),
                    build: 5,
                })
            }

            fn host_profile(&self) -> nsh_updater::HostProfile {
                self.profile.clone()
            }
        }

        const NO_WAIT: RetryPolicy = RetryPolicy {
            attempts: 2,
            backoff: std::time::Duration::ZERO,
        };

        #[test]
        fn transient_failures_retry_from_the_partial_file() {
            let dir = TempDir::new("retry");
            let payload = b"0123456789abcdef";
            let sha256 = nsh_updater::sha256(payload);
            let part = dir.path().join("retry.part");
            let dest = dir.path().join("retry");
            // Each pass makes progress, so the budget of 2 resets each time.
            let host = ScriptedHost::new(
                payload,
                [
                    ScriptedResponse::DropAfter {
                        bytes: 4,
                        err: "connection reset",
                    },
                    ScriptedResponse::DropAfter {
                        bytes: 4,
                        err: "download stalled",
                    },
                    ScriptedResponse::ImmediateErr("HTTP 503"),
                    ScriptedResponse::DropAfter {
                        bytes: 4,
                        err: "truncated response",
                    },
                    ScriptedResponse::Complete,
                ],
            );
            let target = DownloadTarget {
                host: &host,
                url: "https://x.dev/app.tar.gz",
                part: &part,
                dest: &dest,
                remove_invalid_dest: true,
                sha256: &sha256,
                size: Some(payload.len() as u64),
            };
            download_with_retry(
                &target,
                NO_WAIT,
                &AbortSignal::default(),
                |_, _| true,
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(std::fs::read(&dest).unwrap(), payload);
            assert_eq!(host.offsets(), [0, 4, 8, 8, 12]);
        }

        #[test]
        fn retry_gives_up_without_progress_and_keeps_the_part() {
            let dir = TempDir::new("retry-give-up");
            let payload = b"0123456789abcdef";
            let sha256 = nsh_updater::sha256(payload);
            let part = dir.path().join("retry.part");
            let dest = dir.path().join("retry");
            let host = ScriptedHost::new(
                payload,
                [
                    ScriptedResponse::DropAfter {
                        bytes: 5,
                        err: "connection reset",
                    },
                    ScriptedResponse::ImmediateErr("connection refused"),
                    ScriptedResponse::ImmediateErr("connection refused"),
                ],
            );
            let target = DownloadTarget {
                host: &host,
                url: "https://x.dev/app.tar.gz",
                part: &part,
                dest: &dest,
                remove_invalid_dest: true,
                sha256: &sha256,
                size: Some(payload.len() as u64),
            };
            let err = download_with_retry(
                &target,
                NO_WAIT,
                &AbortSignal::default(),
                |_, _| true,
                |_| Ok(()),
            )
            .unwrap_err();
            assert_eq!(err, "connection refused");
            // One pass with progress, then two retries without any.
            assert_eq!(host.offsets(), [0, 5, 5]);
            assert_eq!(std::fs::read(&part).unwrap(), &payload[..5]);
        }

        #[test]
        fn retry_skips_client_errors_and_cancellation() {
            let dir = TempDir::new("retry-fatal");
            let payload = b"0123456789abcdef";
            let sha256 = nsh_updater::sha256(payload);
            let part = dir.path().join("retry.part");
            let dest = dir.path().join("retry");
            let host = ScriptedHost::new(
                payload,
                [
                    ScriptedResponse::ImmediateErr("HTTP 404"),
                    ScriptedResponse::Complete,
                ],
            );
            let target = DownloadTarget {
                host: &host,
                url: "https://x.dev/app.tar.gz",
                part: &part,
                dest: &dest,
                remove_invalid_dest: true,
                sha256: &sha256,
                size: Some(payload.len() as u64),
            };
            let err = download_with_retry(
                &target,
                NO_WAIT,
                &AbortSignal::default(),
                |_, _| true,
                |_| Ok(()),
            )
            .unwrap_err();
            assert_eq!(err, "HTTP 404");
            let err = download_with_retry(
                &target,
                NO_WAIT,
                &AbortSignal::default(),
                |_, _| false,
                |_| Ok(()),
            )
            .unwrap_err();
            assert_eq!(err, "download cancelled");
            assert_eq!(host.offsets(), [0, 0]);
        }

        #[test]
        fn a_cancel_cuts_the_wait_between_retries_short() {
            let dir = TempDir::new("retry-cancel");
            let payload = b"0123456789abcdef";
            let sha256 = nsh_updater::sha256(payload);
            let part = dir.path().join("retry.part");
            let dest = dir.path().join("retry");
            let host = ScriptedHost::new(
                payload,
                [ScriptedResponse::ImmediateErr("connection reset")],
            );
            let target = DownloadTarget {
                host: &host,
                url: "https://x.dev/app.tar.gz",
                part: &part,
                dest: &dest,
                remove_invalid_dest: true,
                sha256: &sha256,
                size: Some(payload.len() as u64),
            };
            let slow = RetryPolicy {
                attempts: 5,
                backoff: std::time::Duration::from_secs(60),
            };
            let cancel = AbortSignal::default();
            let started = std::time::Instant::now();
            let err = std::thread::scope(|scope| {
                scope.spawn(|| {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    cancel.abort();
                });
                download_with_retry(&target, slow, &cancel, |_, _| true, |_| Ok(())).unwrap_err()
            });
            assert_eq!(err, "download cancelled");
            assert!(started.elapsed() < std::time::Duration::from_secs(30));
            assert_eq!(host.offsets(), [0]);
        }

        /// Sends the first 4 bytes, then stalls until released and fails
        /// as a stalled body does; every later request gets the rest.
        struct StallingHost {
            payload: Vec<u8>,
            stalled: std::sync::atomic::AtomicBool,
            release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
            offsets: std::sync::Mutex<Vec<u64>>,
        }

        impl UpdaterHost for StallingHost {
            fn config(&self) -> Option<Vec<u8>> {
                None
            }

            fn get(&self, _: &str, from: u64, sink: UpdaterSink<'_>) -> Result<(), String> {
                use std::sync::atomic::Ordering;
                self.offsets.lock().unwrap().push(from);
                let total = Some(self.payload.len() as u64);
                if self.stalled.swap(true, Ordering::AcqRel) {
                    return sink(from, &self.payload[from as usize..], total);
                }
                sink(0, &self.payload[..4], total)?;
                let _ = self.release.lock().unwrap().recv();
                Err("download stalled".into())
            }
        }

        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        #[test]
        fn a_signal_stops_a_stalled_download_and_the_next_starts_over() {
            use std::sync::atomic::Ordering;

            let dir = TempDir::new("abort");
            let payload = b"0123456789abcdef";
            let sha256 = nsh_updater::sha256(payload);
            let root = dir.path().join("app");
            let exe = root.join("App");
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(&exe, b"1.0.0").unwrap();
            let (release, released) = std::sync::mpsc::channel();
            let host = Arc::new(StallingHost {
                payload: payload.to_vec(),
                stalled: Default::default(),
                release: std::sync::Mutex::new(released),
                offsets: Default::default(),
            });
            let mut available = Available::default();
            available.version = "2.0.0".into();
            available.url = "https://x.dev/app.tar.gz".into();
            available.sha256 = Some(sha256.clone());
            available.size = Some(payload.len() as u64);
            let updates = dir.path().join("updates");
            let sys = System::default();
            let found = sys.locals.get::<Found>();
            *found.0.borrow_mut() = Some(Rc::new(Pending {
                host: host.clone(),
                available,
                dir: updates.clone(),
                archive: RefCell::new(None),
                installation: nsh_updater::install::Installation::directory(&root, &exe).unwrap(),
            }));
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();

            // An aborted signal sends no request.
            let signal = AbortSignal::default();
            signal.abort();
            let err = rt
                .block_on(download(sys.clone(), None, Some(signal)))
                .unwrap_err();
            assert_eq!(err.code(), Some("ABORT_ERR"));
            assert!(host.offsets.lock().unwrap().is_empty());

            // A stalled body: the abort rejects at once, the transfer
            // still waiting on the server.
            let signal = AbortSignal::default();
            let err = rt
                .block_on(async {
                    let abort = async {
                        while !host.stalled.load(Ordering::Acquire) {
                            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                        }
                        signal.abort();
                        std::future::pending::<()>().await
                    };
                    tokio::select! {
                        result = download(sys.clone(), None, Some(signal.clone())) => result,
                        () = abort => unreachable!(),
                    }
                })
                .unwrap_err();
            assert_eq!(err.code(), Some("ABORT_ERR"));
            assert_eq!(*host.offsets.lock().unwrap(), [0]);

            // The next download waits for the stalled transfer to end
            // (deleting its partial file), then starts from the beginning.
            let server = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(100));
                release.send(()).unwrap();
            });
            rt.block_on(download(sys.clone(), None, None)).unwrap();
            server.join().unwrap();
            assert_eq!(*host.offsets.lock().unwrap(), [0, 0]);
            let dest = updates.join(format!("download-{sha256}"));
            assert_eq!(std::fs::read(&dest).unwrap(), payload);
            assert_eq!(
                found
                    .0
                    .borrow()
                    .as_ref()
                    .unwrap()
                    .archive
                    .borrow()
                    .as_ref()
                    .map(|archive| &*archive.path),
                Some(&*dest)
            );
        }

        /// Sends the first 4 bytes, signals `stalled` once, and blocks until
        /// `release` fires; every subsequent request delivers the requested
        /// slice cleanly. Records `(url, from)` for every request.
        struct BlockingStallHost {
            payload: Vec<u8>,
            stalled: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
            release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
            requests: std::sync::Mutex<Vec<(String, u64)>>,
        }

        impl UpdaterHost for BlockingStallHost {
            fn config(&self) -> Option<Vec<u8>> {
                None
            }

            fn get(&self, url: &str, from: u64, sink: UpdaterSink<'_>) -> Result<(), String> {
                self.requests.lock().unwrap().push((url.to_owned(), from));
                let total = Some(self.payload.len() as u64);
                if let Some(stalled) = self.stalled.lock().unwrap().take() {
                    sink(0, &self.payload[..4], total)?;
                    let _ = stalled.send(());
                    let _ = self.release.lock().unwrap().recv();
                    return Err("download stalled".into());
                }
                sink(from, &self.payload[from as usize..], total)
            }
        }

        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        fn has_winding_down(dir: &std::path::Path) -> bool {
            let key = normalize_dir(dir);
            WINDING_DOWN
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(&key)
        }

        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        #[test]
        fn dropping_a_held_download_stops_waits_across_systems_and_resumes() {
            use std::{
                future::Future,
                task::{Context, Poll, Waker},
            };

            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();

            let dir = TempDir::new("drop-held-resume");
            let payload = b"0123456789abcdef";
            let sha256 = nsh_updater::sha256(payload);
            let root = dir.path().join("app");
            let exe = root.join("App");
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(&exe, b"1.0.0").unwrap();

            let (stalled_tx, stalled_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let host = Arc::new(BlockingStallHost {
                payload: payload.to_vec(),
                stalled: std::sync::Mutex::new(Some(stalled_tx)),
                release: std::sync::Mutex::new(release_rx),
                requests: Default::default(),
            });

            let mut available = Available::default();
            available.version = "2.0.0".into();
            available.url = "https://x.dev/app.tar.gz".into();
            available.sha256 = Some(sha256.clone());
            available.size = Some(payload.len() as u64);

            let updates = dir.path().join("updates");
            let make_prompt_state = || {
                let sys = System {
                    data_dir: Some(dir.path().to_path_buf()),
                    ..System::default()
                };
                let pending = Rc::new(Pending {
                    host: host.clone(),
                    available: available.clone(),
                    dir: updates.clone(),
                    archive: RefCell::new(None),
                    installation: nsh_updater::install::Installation::directory(&root, &exe)
                        .unwrap(),
                });
                (sys, pending)
            };

            let (sys1, pending1) = make_prompt_state();

            // 1. Dropping `download_held` on `sys1` while stalled (window close,
            //    Cancel, or app quit) stops the transfer, keeps `.part` on disk,
            //    and records the winding-down barrier under `updates`.
            rt.block_on(async {
                tokio::select! {
                    _ = download_held(sys1.clone(), pending1.clone(), None) => {
                        panic!("stalled download finished unexpectedly");
                    }
                    _ = stalled_rx => {}
                }
            });
            assert!(!updating(&sys1));
            assert!(
                has_winding_down(&updates),
                "dropping download_held must record a winding-down barrier for the updates dir"
            );
            let part = updates.join(format!("download-{sha256}.part"));
            assert_eq!(std::fs::read(&part).unwrap(), &payload[..4]);

            // 2. A brand-new `System` (as Rust `prompt_for_update` creates on
            //    every call) waits on the same directory barrier instead of
            //    racing on `.part.lock`, and dropping it mid-wait keeps the
            //    barrier intact.
            let (sys2, pending2) = make_prompt_state();
            {
                let mut cx = Context::from_waker(Waker::noop());
                let mut second = std::pin::pin!(download_held(sys2, pending2, None));
                assert!(matches!(second.as_mut().poll(&mut cx), Poll::Pending));
            }
            assert!(
                has_winding_down(&updates),
                "dropping a second download mid-wait must keep the barrier"
            );
            assert_eq!(host.requests.lock().unwrap().len(), 1);

            // 3. Dropping `wound_down` mid-wait likewise keeps the barrier.
            {
                let mut cx = Context::from_waker(Waker::noop());
                let mut waiting = std::pin::pin!(wound_down(&updates));
                assert!(matches!(waiting.as_mut().poll(&mut cx), Poll::Pending));
            }
            assert!(
                has_winding_down(&updates),
                "dropping wound_down mid-wait must keep the barrier"
            );

            // 4. A third brand-new `System` waits until `sys1`'s transfer exits,
            //    then resumes from byte 4 via HTTP Range and completes cleanly.
            let (sys3, pending3) = make_prompt_state();
            rt.block_on(async {
                let mut third = std::pin::pin!(download_held(sys3, pending3, None));
                {
                    let mut cx = Context::from_waker(Waker::noop());
                    assert!(matches!(third.as_mut().poll(&mut cx), Poll::Pending));
                }
                assert_eq!(host.requests.lock().unwrap().len(), 1);
                release_tx.send(()).unwrap();
                third.await.unwrap();
            });

            assert_eq!(
                *host.requests.lock().unwrap(),
                [
                    ("https://x.dev/app.tar.gz".to_owned(), 0),
                    ("https://x.dev/app.tar.gz".to_owned(), 4),
                ]
            );
            assert!(!part.exists());
            assert!(
                !has_winding_down(&updates),
                "winding-down map entry must be removed once the transfer finishes"
            );
            let dest = updates.join(format!("download-{sha256}"));
            assert_eq!(std::fs::read(&dest).unwrap(), payload);
        }

        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        #[test]
        fn dropping_a_held_delta_download_stops_without_full_fallback_and_keeps_part() {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();

            let dir = TempDir::new("drop-held-delta");
            let payload = b"0123456789abcdef";
            let sha256 = nsh_updater::sha256(payload);
            let root = dir.path().join("app");
            let exe = root.join("App");
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(&exe, b"1.0.0").unwrap();

            let installation = nsh_updater::install::Installation::directory(&root, &exe).unwrap();
            let base = installation.delta_base(Vec::new()).unwrap();

            let (stalled_tx, stalled_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let host = Arc::new(BlockingStallHost {
                payload: payload.to_vec(),
                stalled: std::sync::Mutex::new(Some(stalled_tx)),
                release: std::sync::Mutex::new(release_rx),
                requests: Default::default(),
            });

            let mut available = Available::default();
            available.version = "2.0.0".into();
            available.url = "https://x.dev/app.tar.gz".into();
            available.sha256 = Some(sha256.clone());
            available.size = Some(payload.len() as u64);
            let delta: nsh_updater::Delta = serde_json::from_value(serde_json::json!({
                "from": "1.0.0",
                "base": base,
                "url": "https://x.dev/app.patch",
                "sha256": sha256,
                "size": payload.len() as u64,
                "result": sha256,
            }))
            .unwrap();
            available.delta = Some(delta);

            let updates = dir.path().join("updates");
            let sys = System {
                data_dir: Some(dir.path().to_path_buf()),
                ..System::default()
            };
            let pending = Rc::new(Pending {
                host: host.clone(),
                available,
                dir: updates.clone(),
                archive: RefCell::new(None),
                installation,
            });

            rt.block_on(async {
                tokio::select! {
                    _ = download_held(sys.clone(), pending.clone(), None) => {
                        panic!("stalled delta download finished unexpectedly");
                    }
                    _ = stalled_rx => {}
                }
            });
            assert!(has_winding_down(&updates));

            release_tx.send(()).unwrap();
            rt.block_on(wound_down(&updates));

            // Must stop after the delta transfer stops: no fallback request to
            // the full archive URL, keeps `delta-{key}.patch.part` on disk for
            // resume, cleans transient `delta-{key}.base`, and clears the map.
            assert_eq!(
                *host.requests.lock().unwrap(),
                [("https://x.dev/app.patch".to_owned(), 0)]
            );
            let key = part_key(&sha256);
            let delta_part = updates.join(format!("delta-{key}.patch.part"));
            assert_eq!(std::fs::read(&delta_part).unwrap(), &payload[..4]);
            assert!(!updates.join(format!("delta-{key}.base")).exists());
            assert!(!has_winding_down(&updates));
        }

        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "macos",
            windows
        ))]
        #[test]
        fn abort_signal_deletes_partial_file_and_waits_across_systems() {
            use std::{
                future::Future,
                task::{Context, Poll, Waker},
            };

            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();

            let dir = TempDir::new("abort-cross-system");
            let payload = b"0123456789abcdef";
            let sha256 = nsh_updater::sha256(payload);
            let root = dir.path().join("app");
            let exe = root.join("App");
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(&exe, b"1.0.0").unwrap();

            let (stalled_tx, stalled_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let host = Arc::new(BlockingStallHost {
                payload: payload.to_vec(),
                stalled: std::sync::Mutex::new(Some(stalled_tx)),
                release: std::sync::Mutex::new(release_rx),
                requests: Default::default(),
            });

            let mut available = Available::default();
            available.version = "2.0.0".into();
            available.url = "https://x.dev/app.tar.gz".into();
            available.sha256 = Some(sha256.clone());
            available.size = Some(payload.len() as u64);

            let updates = dir.path().join("updates");
            std::fs::create_dir_all(&updates).unwrap();
            let delta_part = updates.join("delta-stale.patch.part");
            std::fs::write(&delta_part, b"stale-patch").unwrap();

            let make_sys = || {
                let sys = System {
                    data_dir: Some(dir.path().to_path_buf()),
                    ..System::default()
                };
                *sys.locals.get::<Found>().0.borrow_mut() = Some(Rc::new(Pending {
                    host: host.clone(),
                    available: available.clone(),
                    dir: updates.clone(),
                    archive: RefCell::new(None),
                    installation: nsh_updater::install::Installation::directory(&root, &exe)
                        .unwrap(),
                }));
                sys
            };

            let sys1 = make_sys();
            let signal = AbortSignal::default();
            let err = rt
                .block_on(async {
                    let abort = async {
                        let _ = stalled_rx.await;
                        signal.abort();
                        std::future::pending::<()>().await
                    };
                    tokio::select! {
                        result = download(sys1, None, Some(signal.clone())) => result,
                        () = abort => unreachable!(),
                    }
                })
                .unwrap_err();
            assert_eq!(err.code(), Some("ABORT_ERR"));
            assert!(has_winding_down(&updates));

            // A second `System` waits until the aborted transfer deletes its
            // partial files and exits, then starts fresh from byte 0.
            let sys2 = make_sys();
            rt.block_on(async {
                let mut next = std::pin::pin!(download(sys2, None, None));
                {
                    let mut cx = Context::from_waker(Waker::noop());
                    assert!(matches!(next.as_mut().poll(&mut cx), Poll::Pending));
                }
                assert_eq!(host.requests.lock().unwrap().len(), 1);
                release_tx.send(()).unwrap();
                next.await.unwrap();
            });

            assert_eq!(
                *host.requests.lock().unwrap(),
                [
                    ("https://x.dev/app.tar.gz".to_owned(), 0),
                    ("https://x.dev/app.tar.gz".to_owned(), 0),
                ]
            );
            let part = updates.join(format!("download-{sha256}.part"));
            assert!(!part.exists());
            assert!(!delta_part.exists());
            assert!(!has_winding_down(&updates));
            let dest = updates.join(format!("download-{sha256}"));
            assert_eq!(std::fs::read(&dest).unwrap(), payload);
        }

        #[test]
        fn interrupted_download_resumes_from_partial_file() {
            let dir = TempDir::new("resume");
            let payload = b"0123456789abcdef";
            let sha256 = nsh_updater::sha256(payload);
            let part = dir.path().join(format!("download-{sha256}.part"));
            let dest = dir.path().join(format!("download-{sha256}"));
            let host = ScriptedHost::new(
                payload,
                [
                    ScriptedResponse::DropAfter {
                        bytes: 6,
                        err: "connection reset",
                    },
                    ScriptedResponse::DropAfter {
                        bytes: 5,
                        err: "timed out",
                    },
                    ScriptedResponse::Complete,
                ],
            );
            let target = DownloadTarget {
                host: &host,
                url: "https://x.dev/app.tar.gz",
                part: &part,
                dest: &dest,
                remove_invalid_dest: true,
                sha256: &sha256,
                size: Some(payload.len() as u64),
            };

            // First interruption keeps the 6 bytes received.
            let err = download_resumable(&target, |_, _| true, |_| Ok(())).unwrap_err();
            assert!(err.contains("connection reset"), "{err}");
            assert_eq!(std::fs::read(&part).unwrap(), &payload[..6]);
            assert!(!dest.exists());

            // Second interruption appends 5 more bytes and keeps 11 bytes.
            let mut progress = Vec::new();
            let err = download_resumable(
                &target,
                |r, t| {
                    progress.push((r, t));
                    true
                },
                |_| Ok(()),
            )
            .unwrap_err();
            assert!(err.contains("timed out"), "{err}");
            assert_eq!(std::fs::read(&part).unwrap(), &payload[..11]);
            assert_eq!(progress, [(6, Some(16)), (11, Some(16))]);

            // Third attempt finishes from byte 11 and atomically moves into `dest`.
            progress.clear();
            download_resumable(
                &target,
                |r, t| {
                    progress.push((r, t));
                    true
                },
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(host.offsets(), [0, 6, 11]);
            assert_eq!(progress, [(11, Some(16)), (16, Some(16))]);
            assert!(!part.exists());
            assert_eq!(std::fs::read(&dest).unwrap(), payload);
        }

        #[test]
        fn downloads_resume_from_existing_bytes() {
            let full = b"hello resumable world";
            let hash = nsh_updater::sha256(full);
            let size = Some(full.len() as u64);

            // Partial prefix + appended tail verifies identically to a single pass.
            let mut cursor = std::io::Cursor::new(&full[..6]);
            let mut resumed = Download::resume(&hash, size, &mut cursor).unwrap();
            assert_eq!(resumed.received(), 6);
            assert_eq!(resumed.update(&full[6..]).unwrap(), full.len() as u64);
            assert_eq!(resumed.received(), full.len() as u64);
            assert!(resumed.finish().is_ok());

            // An empty partial starts at 0.
            let mut empty = std::io::Cursor::new(&b""[..]);
            let mut fresh = Download::resume(&hash, size, &mut empty).unwrap();
            assert_eq!(fresh.received(), 0);
            fresh.update(full).unwrap();
            assert!(fresh.finish().is_ok());

            // A partial already holding all bytes finishes immediately.
            let mut complete = std::io::Cursor::new(&full[..]);
            let done = Download::resume(&hash, size, &mut complete).unwrap();
            assert_eq!(done.received(), full.len() as u64);
            assert!(done.finish().is_ok());

            // A partial larger than the manifest size is refused before any range request.
            let mut oversized = std::io::Cursor::new(b"hello resumable world!");
            assert!(Download::resume(&hash, size, &mut oversized).is_err());

            // A corrupted partial prefix fails verification once the tail arrives.
            let mut corrupt = std::io::Cursor::new(b"Hxllo ");
            let mut bad = Download::resume(&hash, size, &mut corrupt).unwrap();
            bad.update(&full[6..]).unwrap();
            assert!(bad.finish().is_err());
        }

        #[test]
        fn a_second_download_of_the_same_asset_is_refused() {
            let dir = TempDir::new("part-lock");
            let part = dir.path().join("download-abc.part");
            let held = lock_part(&part).unwrap();
            let err = lock_part(&part).unwrap_err();
            assert!(err.contains("in progress"), "{err}");
            drop(held);
            lock_part(&part).unwrap();
        }

        #[test]
        fn resume_falls_back_when_server_ignores_range() {
            let dir = TempDir::new("ignore-range");
            let payload = b"abcdefghijkl";
            let sha256 = nsh_updater::sha256(payload);
            let part = dir.path().join(format!("download-{sha256}.part"));
            let dest = dir.path().join(format!("download-{sha256}"));
            std::fs::write(&part, &payload[..5]).unwrap();

            let host = ScriptedHost::new(payload, [ScriptedResponse::IgnoreRangeFull]);
            let target = DownloadTarget {
                host: &host,
                url: "https://x.dev/app.tar.gz",
                part: &part,
                dest: &dest,
                remove_invalid_dest: true,
                sha256: &sha256,
                size: Some(payload.len() as u64),
            };
            let mut progress = Vec::new();
            download_resumable(
                &target,
                |r, t| {
                    progress.push((r, t));
                    true
                },
                |_| Ok(()),
            )
            .unwrap();

            assert_eq!(host.offsets(), [5]);
            // Progress never jumped to 5 before resetting to 0.
            assert_eq!(progress, [(12, Some(12))]);
            assert!(!part.exists());
            assert_eq!(std::fs::read(&dest).unwrap(), payload);
        }

        #[test]
        fn resume_recovers_from_corrupt_partial_file() {
            let dir = TempDir::new("corrupt-part");
            let payload = b"0123456789";
            let sha256 = nsh_updater::sha256(payload);
            let part = dir.path().join(format!("download-{sha256}.part"));
            let dest = dir.path().join(format!("download-{sha256}"));
            std::fs::write(&part, b"XXXXX").unwrap();

            let host = ScriptedHost::new(
                payload,
                [ScriptedResponse::Complete, ScriptedResponse::Complete],
            );
            let target = DownloadTarget {
                host: &host,
                url: "https://x.dev/app.tar.gz",
                part: &part,
                dest: &dest,
                remove_invalid_dest: true,
                sha256: &sha256,
                size: Some(payload.len() as u64),
            };
            download_resumable(&target, |_, _| true, |_| Ok(())).unwrap();
            // First tried resuming from 5, saw SHA-256 mismatch, deleted part, restarted from 0.
            assert_eq!(host.offsets(), [5, 0]);
            assert!(!part.exists());
            assert_eq!(std::fs::read(&dest).unwrap(), payload);
        }

        #[test]
        fn resume_handles_416_for_complete_and_stale_partials() {
            let dir = TempDir::new("416");
            let payload = b"already-complete";
            let sha256 = nsh_updater::sha256(payload);
            let part = dir.path().join(format!("download-{sha256}.part"));
            let dest = dir.path().join(format!("download-{sha256}"));

            // Manifest omits `size`, partial is already complete: 416 verifies and finishes.
            std::fs::write(&part, payload).unwrap();
            let host = ScriptedHost::new(payload, [ScriptedResponse::Unsatisfiable]);
            let target = DownloadTarget {
                host: &host,
                url: "https://x.dev/app.tar.gz",
                part: &part,
                dest: &dest,
                remove_invalid_dest: true,
                sha256: &sha256,
                size: None,
            };
            download_resumable(&target, |_, _| true, |_| Ok(())).unwrap();
            assert_eq!(host.offsets(), [payload.len() as u64]);
            assert!(!part.exists());
            assert_eq!(std::fs::read(&dest).unwrap(), payload);

            // Corrupt/oversized partial + 416: deletes part and retries once from 0.
            std::fs::remove_file(&dest).unwrap();
            std::fs::write(&part, b"stale-oversized-bytes-on-disk").unwrap();
            let host = ScriptedHost::new(
                payload,
                [ScriptedResponse::Unsatisfiable, ScriptedResponse::Complete],
            );
            let target = DownloadTarget {
                host: &host,
                ..target
            };
            download_resumable(&target, |_, _| true, |_| Ok(())).unwrap();
            assert_eq!(host.offsets(), [29, 0]);
            assert!(!part.exists());
            assert_eq!(std::fs::read(&dest).unwrap(), payload);
        }

        #[test]
        fn resume_reuses_already_complete_part_or_dest_without_network() {
            let dir = TempDir::new("reuse-complete");
            let payload = b"cached-archive";
            let sha256 = nsh_updater::sha256(payload);
            let part = dir.path().join(format!("download-{sha256}.part"));
            let dest = dir.path().join(format!("download-{sha256}"));

            // Complete `.part` with known `size` needs zero HTTP requests.
            std::fs::write(&part, payload).unwrap();
            let host = ScriptedHost::new(payload, []);
            let target = DownloadTarget {
                host: &host,
                url: "https://x.dev/app.tar.gz",
                part: &part,
                dest: &dest,
                remove_invalid_dest: true,
                sha256: &sha256,
                size: Some(payload.len() as u64),
            };
            download_resumable(&target, |_, _| true, |_| Ok(())).unwrap();
            assert!(host.offsets().is_empty());
            assert!(!part.exists());
            assert_eq!(std::fs::read(&dest).unwrap(), payload);

            // Calling again with `dest` already verified also needs zero HTTP requests.
            download_resumable(&target, |_, _| true, |_| Ok(())).unwrap();
            assert!(host.offsets().is_empty());
        }

        #[test]
        fn resume_continues_across_server_capped_206_slices() {
            let dir = TempDir::new("capped-206");
            let payload = b"0123456789abcdef";
            let sha256 = nsh_updater::sha256(payload);
            let part = dir.path().join(format!("download-{sha256}.part"));
            let dest = dir.path().join(format!("download-{sha256}"));
            std::fs::write(&part, &payload[..4]).unwrap();

            let host = ScriptedHost::new(
                payload,
                [
                    ScriptedResponse::CappedSlice(4),
                    ScriptedResponse::CappedSlice(4),
                    ScriptedResponse::CappedSlice(4),
                ],
            );
            let target = DownloadTarget {
                host: &host,
                url: "https://x.dev/app.tar.gz",
                part: &part,
                dest: &dest,
                remove_invalid_dest: true,
                sha256: &sha256,
                size: Some(payload.len() as u64),
            };
            download_resumable(&target, |_, _| true, |_| Ok(())).unwrap();
            assert_eq!(host.offsets(), [4, 8, 12]);
            assert_eq!(std::fs::read(&dest).unwrap(), payload);
        }

        #[test]
        fn stale_partials_are_cleaned_without_touching_other_update_files() {
            let dir = TempDir::new("cleanup");
            std::fs::write(dir.path().join("download-old.part"), b"old").unwrap();
            std::fs::write(dir.path().join("download-old.part.lock"), b"").unwrap();
            std::fs::write(dir.path().join("download-old"), b"old-done").unwrap();
            std::fs::write(dir.path().join("download-keep.part"), b"keep").unwrap();
            std::fs::write(dir.path().join("download-keep.part.lock"), b"").unwrap();
            std::fs::write(dir.path().join("next.nshpkg"), b"pkg").unwrap();
            std::fs::write(dir.path().join("next.nshpkg.part"), b"legacy").unwrap();
            std::fs::write(dir.path().join("next-old.nshpkg.part"), b"old-pkg").unwrap();
            std::fs::write(dir.path().join("next-old.nshpkg.part.lock"), b"").unwrap();
            std::fs::write(dir.path().join("next-keep.nshpkg.part"), b"keep-pkg").unwrap();
            std::fs::write(dir.path().join("next-keep.nshpkg.part.lock"), b"").unwrap();

            cleanup_stale_downloads(dir.path(), "download-keep.part", "download-keep", &[]);
            assert!(!dir.path().join("download-old.part").exists());
            assert!(!dir.path().join("download-old.part.lock").exists());
            assert!(!dir.path().join("download-old").exists());
            assert!(dir.path().join("download-keep.part").exists());
            assert!(dir.path().join("download-keep.part.lock").exists());
            assert!(dir.path().join("next.nshpkg").exists());
            assert!(dir.path().join("next-keep.nshpkg.part").exists());

            cleanup_stale_package_parts(dir.path(), "next-keep.nshpkg.part");
            assert!(!dir.path().join("next.nshpkg.part").exists());
            assert!(!dir.path().join("next-old.nshpkg.part").exists());
            assert!(!dir.path().join("next-old.nshpkg.part.lock").exists());
            assert!(dir.path().join("next-keep.nshpkg.part").exists());
            assert!(dir.path().join("next-keep.nshpkg.part.lock").exists());
            assert!(dir.path().join("next.nshpkg").exists());

            // Unusual hashes never produce path separators or escape `dir`.
            let key = part_key("../../etc/passwd");
            assert!(!key.contains('/') && !key.contains('.'));
            assert_eq!(key.len(), 64);
        }

        #[test]
        fn resume_ignores_empty_chunks_and_rejects_misaligned_offsets() {
            enum Mode {
                EmptyFullThenFail,
                MisalignedSecondChunk,
                EmptyPartialThenFinish,
            }

            struct ChunkHost {
                payload: Vec<u8>,
                modes: std::sync::Mutex<std::collections::VecDeque<Mode>>,
            }

            impl UpdaterHost for ChunkHost {
                fn config(&self) -> Option<Vec<u8>> {
                    None
                }

                fn get(&self, _url: &str, from: u64, sink: UpdaterSink<'_>) -> Result<(), String> {
                    let total = Some(self.payload.len() as u64);
                    let start = from as usize;
                    match self.modes.lock().unwrap().pop_front().unwrap() {
                        Mode::EmptyFullThenFail => {
                            sink(0, b"", total)?;
                            Err("connection reset".into())
                        }
                        Mode::MisalignedSecondChunk => {
                            sink(from, &self.payload[start..start + 2], total)?;
                            sink(from, &self.payload[start + 2..], total)
                        }
                        Mode::EmptyPartialThenFinish => {
                            sink(from, b"", total)?;
                            sink(from, &self.payload[start..], total)
                        }
                    }
                }
            }

            let dir = TempDir::new("chunk-offsets");
            let payload = b"0123456789";
            let sha256 = nsh_updater::sha256(payload);
            let part = dir.path().join(format!("download-{sha256}.part"));
            let dest = dir.path().join(format!("download-{sha256}"));
            std::fs::write(&part, &payload[..4]).unwrap();

            let host = ChunkHost {
                payload: payload.to_vec(),
                modes: std::sync::Mutex::new(
                    [
                        Mode::EmptyFullThenFail,
                        Mode::MisalignedSecondChunk,
                        Mode::EmptyPartialThenFinish,
                    ]
                    .into_iter()
                    .collect(),
                ),
            };
            let target = DownloadTarget {
                host: &host,
                url: "https://x.dev/app.tar.gz",
                part: &part,
                dest: &dest,
                remove_invalid_dest: true,
                sha256: &sha256,
                size: Some(payload.len() as u64),
            };

            let err = download_resumable(&target, |_, _| true, |_| Ok(())).unwrap_err();
            assert!(err.contains("connection reset"), "{err}");
            assert_eq!(std::fs::read(&part).unwrap(), &payload[..4]);

            let err = download_resumable(&target, |_, _| true, |_| Ok(())).unwrap_err();
            assert!(err.contains("expected 6"), "{err}");
            assert_eq!(std::fs::read(&part).unwrap(), &payload[..6]);

            let mut progress = Vec::new();
            download_resumable(
                &target,
                |r, t| {
                    progress.push((r, t));
                    true
                },
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(progress, [(6, Some(10)), (10, Some(10))]);
            assert_eq!(std::fs::read(&dest).unwrap(), payload);
        }

        #[test]
        fn an_app_check_reads_the_feed_the_app_names_when_it_opts_in() {
            let platform = nsh_updater::platform();
            let mut host = ScriptedHost::new(b"", []);
            host.package_config = Some(format!(
                r#"{{"id":"dev.noop.app","version":"1.0.0","publicKey":"{PUBLIC}","source":"runtime","allowHttp":true}}"#
            ).into_bytes());
            host.package_manifest = Some(
                serde_json::to_vec(&serde_json::json!({
                    "id": "dev.noop.app",
                    "version": "1.0.1",
                    "platforms": { (platform): { "url": "app.zip", "sha256": "ab" } },
                }))
                .unwrap(),
            );
            let host = Arc::new(host);
            let sys = System::default().with_updater(Some(host.clone()));
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let feed = "http://10.0.0.2:8080/updates/latest.json";
            let check_feed = |url: Option<&str>, channel: Option<&str>| {
                rt.block_on(check(
                    sys.clone(),
                    UpdateCheckOptions {
                        url: url.map(str::to_owned),
                        channel: channel.map(str::to_owned),
                        ..Default::default()
                    },
                ))
            };
            assert!(check_feed(None, None).is_err());
            assert!(check_feed(Some(feed), Some("beta")).is_err());
            assert!(check_feed(Some("https://user@updates.example/latest.json"), None).is_err());
            assert!(host.urls.lock().unwrap().is_empty());

            let update = check_feed(Some(feed), None).unwrap().unwrap();
            assert_eq!(update.url, "http://10.0.0.2:8080/updates/app.zip");
            let next = "https://updates.example/latest.json";
            let update = check_feed(Some(next), None).unwrap().unwrap();
            assert_eq!(update.url, "https://updates.example/app.zip");
            assert_eq!(
                *host.urls.lock().unwrap(),
                [
                    feed.to_owned(),
                    format!("{feed}.sig"),
                    next.to_owned(),
                    format!("{next}.sig")
                ]
            );
        }

        #[test]
        fn a_package_check_offers_only_what_the_host_runs() {
            let entry = |requires: serde_json::Value| {
                serde_json::to_vec(&serde_json::json!({
                    "id": "dev.noop.app",
                    "version": "1.0.1",
                    "package": {
                        "version": "1.0.1", "build": 2, "url": "app-2.nshpkg",
                        "sha256": "ab", "size": 2, "minRuntime": "0.1.0",
                        "requires": requires,
                    },
                }))
                .unwrap()
            };
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let dir = TempDir::new("package-needs");
            let check = |manifest: Vec<u8>, profile: nsh_updater::HostProfile| {
                let mut host = ScriptedHost::new(b"", []);
                host.package_config = Some(
                    format!(
                        r#"{{"id":"dev.noop.app","version":"1.0.0","build":1,"url":"{STABLE}","publicKey":"{PUBLIC}","packages":{{"roots":["{PUBLIC}"]}}}}"#
                    )
                    .into_bytes(),
                );
                host.package_manifest = Some(manifest);
                host.profile = profile;
                let mut sys = System::default().with_updater(Some(Arc::new(host)));
                sys.data_dir = Some(dir.path().to_path_buf());
                rt.block_on(check_package(sys, None, None)).unwrap()
            };
            let runtime_only = nsh_updater::HostProfile::new(env!("CARGO_PKG_VERSION"));
            let profile = runtime_only
                .clone()
                .link(nsh_updater::LinkedNshm::new("acme-ui", "0.3.2"));
            let fits = entry(serde_json::json!({ "acme-ui": { "version": "0.3.0" } }));
            let newer = entry(serde_json::json!({ "acme-ui": { "version": "0.4.0" } }));
            assert_eq!(check(fits.clone(), profile.clone()).unwrap().build, 2.0);
            assert!(check(newer, profile).is_none());
            // A host that knows only its runtime links no nshm.
            assert!(check(fits, runtime_only.clone()).is_none());
            assert!(check(entry(serde_json::json!({})), runtime_only).is_some());
        }

        #[test]
        fn a_package_check_reads_the_feed_the_app_names_when_it_opts_in() {
            let payload = b"signed-nshpkg-bytes";
            let manifest = serde_json::to_vec(&serde_json::json!({
                "id": "dev.noop.app",
                "version": "1.0.1",
                "package": {
                    "version": "1.0.1", "build": 2, "url": "app-2.nshpkg",
                    "sha256": nsh_updater::sha256(payload), "size": payload.len(),
                    "minRuntime": "0.1.0",
                },
            }))
            .unwrap();
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let dir = TempDir::new("package-feed");
            let host = |config: String| {
                let mut host = ScriptedHost::new(payload, [ScriptedResponse::Complete]);
                host.package_config = Some(config.into_bytes());
                host.package_manifest = Some(manifest.clone());
                let host = Arc::new(host);
                let mut sys = System::default().with_updater(Some(host.clone()));
                sys.data_dir = Some(dir.path().to_path_buf());
                (host, sys)
            };
            let feed = "http://10.0.0.2:8080/updates/latest.json";
            let check_feed = |sys: &System, url: Option<&str>| {
                rt.block_on(check_package(sys.clone(), None, url.map(str::to_owned)))
            };

            // A runtime feed: no source of its own, plain HTTP opted into.
            let (runtime, sys) = host(format!(
                r#"{{"id":"dev.noop.app","version":"1.0.0","build":1,"publicKey":"{PUBLIC}","packages":{{"roots":["{PUBLIC}"],"source":"runtime","allowHttp":true}}}}"#
            ));
            let err = check_feed(&sys, None).unwrap_err();
            assert!(format!("{err:?}").contains("pass `url`"), "{err:?}");
            let err = rt
                .block_on(check(sys.clone(), UpdateCheckOptions::default()))
                .unwrap_err();
            assert!(format!("{err:?}").contains("no update source"), "{err:?}");
            let err = rt
                .block_on(check(
                    sys.clone(),
                    UpdateCheckOptions {
                        url: Some(feed.into()),
                        ..Default::default()
                    },
                ))
                .unwrap_err();
            assert!(format!("{err:?}").contains("updater.source"), "{err:?}");
            assert!(runtime.urls.lock().unwrap().is_empty());
            assert_eq!(check_feed(&sys, Some(feed)).unwrap().unwrap().build, 2.0);
            rt.block_on(download_package(sys.clone(), None)).unwrap();
            assert_eq!(
                *runtime.urls.lock().unwrap(),
                [
                    feed.to_owned(),
                    format!("{feed}.sig"),
                    "http://10.0.0.2:8080/updates/app-2.nshpkg".to_owned(),
                ]
            );
            // Another feed's plain-HTTP origin is refused before any request.
            runtime.urls.lock().unwrap().clear();
            assert!(check_feed(&sys, Some("ftp://10.0.0.2/latest.json")).is_err());
            assert!(runtime.urls.lock().unwrap().is_empty());

            // An app whose nsh.json names the source: its code cannot.
            let (fixed, sys) = host(format!(
                r#"{{"id":"dev.noop.app","version":"1.0.0","build":1,"url":"{STABLE}","publicKey":"{PUBLIC}","packages":{{"roots":["{PUBLIC}"]}}}}"#
            ));
            let err = check_feed(&sys, Some("https://evil.dev/latest.json")).unwrap_err();
            assert!(format!("{err:?}").contains("source"), "{err:?}");
            assert!(fixed.urls.lock().unwrap().is_empty());
        }

        #[test]
        fn an_extension_check_and_download_follow_the_packages_rules() {
            let payload = b"signed-extension-bytes";
            let manifest = |id: &str| {
                serde_json::to_vec(&serde_json::json!({
                    "id": id,
                    "version": "2.0.1",
                    "package": {
                        "version": "2.0.1", "build": 5, "url": "tools-5.nshpkg",
                        "sha256": nsh_updater::sha256(payload), "size": payload.len(),
                        "minRuntime": "0.1.0",
                    },
                }))
                .unwrap()
            };
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let dir = TempDir::new("extension-feed");
            let host = |config: String, id: &str| {
                let mut host = ScriptedHost::new(payload, [ScriptedResponse::Complete]);
                host.package_config = Some(config.into_bytes());
                host.package_manifest = Some(manifest(id));
                host.installed = vec![crate::runtime::ExtensionInfo::new(
                    "com.example.tools",
                    "2.0.0",
                    3,
                    "1.2",
                    crate::runtime::ExtensionState::Running,
                )];
                let host = Arc::new(host);
                let mut sys = System::default().with_updater(Some(host.clone()));
                sys.data_dir = Some(dir.path().to_path_buf());
                (host, sys)
            };
            let feed = "https://x.example/tools/latest.json";
            let check = |sys: &System, id: &str, url: Option<&str>| {
                rt.block_on(check_extension(
                    sys.clone(),
                    id.to_owned(),
                    None,
                    url.map(str::to_owned),
                ))
            };
            let runtime = format!(
                r#"{{"id":"dev.noop.app","version":"1.0.0","publicKey":"{PUBLIC}","extensions":{{"api":"1.4","roots":["{PUBLIC}"],"source":"runtime"}}}}"#
            );
            let (scripted, sys) = host(runtime.clone(), "com.example.tools");
            let installed = Updater::installed_extensions(sys.clone());
            assert_eq!(
                (
                    installed[0].id.as_str(),
                    installed[0].build,
                    installed[0].state
                ),
                (
                    "com.example.tools",
                    3.0,
                    crate::runtime::ExtensionState::Running
                )
            );
            // An id that names another directory, or no feed: refused
            // before any request.
            assert!(check(&sys, "../app", Some(feed)).is_err());
            let err = check(&sys, "com.example.tools", None).unwrap_err();
            assert!(format!("{err:?}").contains("pass `url`"), "{err:?}");
            assert!(scripted.urls.lock().unwrap().is_empty());
            let found = check(&sys, "com.example.tools", Some(feed))
                .unwrap()
                .unwrap();
            assert_eq!((found.id.as_str(), found.build), ("com.example.tools", 5.0));
            // Only the build the check found downloads.
            let mut other = found.clone();
            other.build = 6.0;
            assert!(
                rt.block_on(download_extension(sys.clone(), other, None))
                    .is_err()
            );
            rt.block_on(download_extension(sys.clone(), found, None))
                .unwrap();
            let next = dir
                .path()
                .join(UPDATES)
                .join(EXTENSIONS)
                .join("com.example.tools")
                .join(NEXT);
            assert_eq!(std::fs::read(&next).unwrap(), payload);
            assert_eq!(
                *scripted.extension_verified.lock().unwrap(),
                [("com.example.tools".to_owned(), 3)]
            );
            assert_eq!(
                scripted.urls.lock().unwrap().last().unwrap(),
                "https://x.example/tools/tools-5.nshpkg"
            );
            // The manifest of another extension is refused.
            let (_, sys) = host(runtime, "com.example.other");
            assert!(check(&sys, "com.example.tools", Some(feed)).is_err());
            // An app whose code may not name the feed, and one without
            // extensions.
            let fixed = format!(
                r#"{{"id":"dev.noop.app","version":"1.0.0","publicKey":"{PUBLIC}","url":"{STABLE}","extensions":{{"api":"1.4","roots":["{PUBLIC}"]}}}}"#
            );
            let (_, sys) = host(fixed, "com.example.tools");
            assert!(check(&sys, "com.example.tools", Some(feed)).is_err());
            let (_, sys) = host(
                format!(
                    r#"{{"id":"dev.noop.app","version":"1.0.0","publicKey":"{PUBLIC}","url":"{STABLE}"}}"#
                ),
                "com.example.tools",
            );
            assert!(
                check(&sys, "com.example.tools", Some(feed))
                    .unwrap()
                    .is_none()
            );
        }

        #[test]
        fn download_package_resumes_and_cleans_up_refused_packages() {
            let dir = TempDir::new("package-resume");
            let payload = b"signed-nshpkg-bytes";
            let sha256 = nsh_updater::sha256(payload);
            let config = format!(
                r#"{{"id":"dev.noop.app","version":"1.0.0","build":1,"url":"{STABLE}","publicKey":"{PUBLIC}","packages":{{"roots":["{PUBLIC}"]}}}}"#
            )
            .into_bytes();
            let manifest = serde_json::to_vec(&serde_json::json!({
                "id": "dev.noop.app",
                "version": "1.0.1",
                "platforms": {},
                "package": {
                    "version": "1.0.1",
                    "build": 2,
                    "url": "app-2.nshpkg",
                    "sha256": sha256,
                    "size": payload.len(),
                    "minRuntime": "0.1.0",
                },
            }))
            .unwrap();

            // Pre-existing older `next.nshpkg` must survive an interrupted newer download.
            let updates = dir.path().join(UPDATES);
            std::fs::create_dir_all(&updates).unwrap();
            std::fs::write(updates.join(NEXT), b"older-build").unwrap();

            let mut host = ScriptedHost::new(
                payload,
                [
                    ScriptedResponse::DropAfter {
                        bytes: 7,
                        err: "network lost",
                    },
                    ScriptedResponse::ImmediateErr("HTTP 404"),
                    ScriptedResponse::Complete,
                ],
            );
            host.package_config = Some(config.clone());
            host.package_manifest = Some(manifest.clone());
            let host = Arc::new(host);

            let mut sys = System::default().with_updater(Some(host.clone()));
            sys.data_dir = Some(dir.path().to_path_buf());
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();

            let offered = rt
                .block_on(check_package(sys.clone(), None, None))
                .unwrap()
                .unwrap();
            assert_eq!(offered.build, 2.0);

            // Attempt 1 drops after 7 bytes, retries on its own and stops
            // at a `404`: part stays at 7 bytes, older `next.nshpkg` stays.
            let err = rt
                .block_on(download_package(sys.clone(), None))
                .unwrap_err();
            assert!(format!("{err:?}").contains("HTTP 404"), "{err:?}");
            let part = updates.join(format!("next-{sha256}.nshpkg.part"));
            assert_eq!(std::fs::read(&part).unwrap(), &payload[..7]);
            assert_eq!(std::fs::read(updates.join(NEXT)).unwrap(), b"older-build");

            // Attempt 2 resumes from byte 7, verifies, and atomically replaces `next.nshpkg`.
            rt.block_on(download_package(sys.clone(), None)).unwrap();
            assert_eq!(host.offsets(), [0, 7, 7]);
            assert!(!part.exists());
            assert_eq!(std::fs::read(updates.join(NEXT)).unwrap(), payload);

            // A package refused by `verify_package` removes the part and does not re-download.
            let dir2 = TempDir::new("package-refused");
            let mut bad_host = ScriptedHost::new(payload, [ScriptedResponse::Complete]);
            bad_host.package_config = Some(config);
            bad_host.package_manifest = Some(manifest);
            bad_host.verify_error = Some("not trusted".into());
            let bad_host = Arc::new(bad_host);
            let mut sys2 = System::default().with_updater(Some(bad_host.clone()));
            sys2.data_dir = Some(dir2.path().to_path_buf());
            rt.block_on(check_package(sys2.clone(), None, None))
                .unwrap()
                .unwrap();
            let err = rt.block_on(download_package(sys2, None)).unwrap_err();
            assert!(format!("{err:?}").contains("not trusted"), "{err:?}");
            assert_eq!(bad_host.offsets(), [0]);
            assert_eq!(
                bad_host
                    .verify_calls
                    .load(std::sync::atomic::Ordering::Relaxed),
                1
            );
            assert!(
                !dir2
                    .path()
                    .join(UPDATES)
                    .join(format!("next-{sha256}.nshpkg.part"))
                    .exists()
            );
            assert!(!dir2.path().join(UPDATES).join(NEXT).exists());
        }

        /// Serves a feed of real packages and their patches: `files` by the
        /// end of their URL, each `get` of a patch first taking a scripted
        /// failure if one is left.
        struct PatchHost {
            config: Vec<u8>,
            manifest: Vec<u8>,
            files: Vec<(&'static str, Vec<u8>)>,
            /// Bytes of a patch to send before failing once, transiently.
            drop_patch_after: std::sync::Mutex<Option<usize>>,
            /// Verifications to refuse before accepting.
            refusals: std::sync::atomic::AtomicUsize,
            /// The files verified, as they were.
            verified: std::sync::Mutex<Vec<Vec<u8>>>,
            /// Every URL asked for and from which byte.
            gets: std::sync::Mutex<Vec<(String, u64)>>,
            /// Once set, the patch's request says it started and waits for
            /// a go before it sends anything.
            hold_patch: std::sync::Mutex<Option<HoldPatch>>,
        }

        /// [`PatchHost::hold_patch`]: where to say the patch's request
        /// started, where to wait for the go.
        type HoldPatch = (
            tokio::sync::oneshot::Sender<()>,
            std::sync::mpsc::Receiver<()>,
        );

        impl PatchHost {
            fn asked(&self, end: &str) -> Vec<u64> {
                let gets = self.gets.lock().unwrap();
                gets.iter()
                    .filter(|(url, _)| url.ends_with(end))
                    .map(|(_, from)| *from)
                    .collect()
            }

            fn verify(&self, file: &std::path::Path) -> Result<(), String> {
                self.verified
                    .lock()
                    .unwrap()
                    .push(std::fs::read(file).unwrap());
                let refusals = &self.refusals;
                if refusals.load(std::sync::atomic::Ordering::Relaxed) > 0 {
                    refusals.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                    return Err("not trusted".into());
                }
                Ok(())
            }
        }

        impl UpdaterHost for PatchHost {
            fn config(&self) -> Option<Vec<u8>> {
                Some(self.config.clone())
            }

            fn get(&self, url: &str, from: u64, sink: UpdaterSink<'_>) -> Result<(), String> {
                self.gets.lock().unwrap().push((url.to_owned(), from));
                if url.ends_with(".sig") {
                    let sig = nsh_updater::sign(SECRET, &self.manifest).unwrap();
                    return sink(0, sig.as_bytes(), Some(sig.len() as u64));
                }
                let Some((_, bytes)) = self.files.iter().find(|(end, _)| url.ends_with(end)) else {
                    return sink(0, &self.manifest, Some(self.manifest.len() as u64));
                };
                let total = Some(bytes.len() as u64);
                if url.ends_with(".nshpatch")
                    && let Some((started, go)) = self.hold_patch.lock().unwrap().take()
                {
                    let _ = started.send(());
                    go.recv().unwrap();
                }
                if url.ends_with(".nshpatch")
                    && let Some(after) = self.drop_patch_after.lock().unwrap().take()
                {
                    sink(from, &bytes[from as usize..after], total)?;
                    return Err("connection reset".into());
                }
                sink(from, &bytes[from as usize..], total)
            }

            fn verify_package(
                &self,
                file: &std::path::Path,
                _: &std::path::Path,
                _: &str,
                _: &[String],
                _: u64,
            ) -> Result<PackageVersion, String> {
                self.verify(file)?;
                Ok(PackageVersion {
                    version: "1.0.3".into(),
                    build: 3,
                })
            }

            fn installed_extensions(&self) -> Vec<crate::runtime::ExtensionInfo> {
                vec![crate::runtime::ExtensionInfo::new(
                    "com.example.tools",
                    "1.0.2",
                    2,
                    "1.2",
                    crate::runtime::ExtensionState::Running,
                )]
            }

            fn verify_extension(
                &self,
                file: &std::path::Path,
                _: &std::path::Path,
                _: &str,
                _: &[String],
                _: u64,
            ) -> Result<PackageVersion, String> {
                self.verify(file)?;
                Ok(PackageVersion {
                    version: "1.0.3".into(),
                    build: 3,
                })
            }
        }

        /// A signed package of build `build` whose bundle is `source`,
        /// compressed as `nsh publish` writes it for current runtimes.
        fn signed_package(id: &str, build: u64, source: &str) -> Vec<u8> {
            let root = nsh_package::SecretKey::generate().unwrap();
            // The seed `[1; 32]`: [`with_newer_kind`] signs again with it.
            let release = nsh_package::SecretKey::from_base64(SECRET).unwrap();
            let cert = nsh_package::certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
            let app = nsh_package::App {
                id: id.into(),
                name: "App".into(),
                version: format!("1.0.{build}"),
                build,
            };
            let contents = nsh_package::Contents::new(app, source).min_runtime("0.1.0");
            nsh_package::build_format_2(&contents, &release, &cert).unwrap()
        }

        /// `package` (format 2, from [`signed_package`]) as an `nsh` newer
        /// than this runtime writes it: its last file of a kind this runtime
        /// does not know, which it leaves unused; compressed.
        fn with_newer_kind(package: &[u8]) -> Vec<u8> {
            use ed25519_dalek::Signer as _;
            use sha2::Digest as _;
            let raw = nsh_package::decompress(package).unwrap();
            // Magic, format, flags, then the header's length and the header.
            let len = u32::from_le_bytes(raw[8..12].try_into().unwrap()) as usize;
            let mut header: serde_json::Value = serde_json::from_slice(&raw[12..12 + len]).unwrap();
            let files = header["files"].as_array_mut().unwrap();
            files.last_mut().unwrap()["kind"] = "newerKind".into();
            let header = serde_json::to_vec(&header).unwrap();
            let mut out = raw[..8].to_vec();
            out.extend_from_slice(&(header.len() as u32).to_le_bytes());
            out.extend_from_slice(&header);
            out.extend_from_slice(&raw[12 + len..raw.len() - 64]);
            // Format 2's signature: over its context and the SHA-256 of the
            // raw encoding before the signature.
            let mut message = b"nsh-package-v2\0".to_vec();
            message.extend_from_slice(&sha2::Sha256::digest(&out));
            let key = ed25519_dalek::SigningKey::from_bytes(&[1; 32]);
            out.extend_from_slice(&key.sign(&message).to_bytes());
            nsh_package::compress(&out).unwrap()
        }

        fn bundle(edit: &str) -> String {
            (0..20_000)
                .map(|i| {
                    format!(
                        "export const label{i} = \"item {i}: {}\";\n",
                        i * 7919 % 1013
                    )
                })
                .collect::<String>()
                + edit
        }

        /// Builds 2 (installed) and 3 (offered, compressed) of `id`, the
        /// patch between their raw encodings, and a feed offering build 3
        /// with that patch; `delta` edits the patch's entry.
        struct PatchFeed {
            /// Build 2 as published (compressed).
            installed_file: Vec<u8>,
            /// Build 2 as installed (raw).
            installed: Vec<u8>,
            new: Vec<u8>,
            new_raw: Vec<u8>,
            patch: Vec<u8>,
        }

        impl PatchFeed {
            fn new(id: &str) -> PatchFeed {
                PatchFeed::from_installed(id, signed_package(id, 2, &bundle("")))
            }

            /// [`PatchFeed::new`] with build 2 published as `installed_file`.
            fn from_installed(id: &str, installed_file: Vec<u8>) -> PatchFeed {
                let raw = |package: &Vec<u8>| {
                    nsh_updater::delta::package_base(package.clone(), u64::MAX).unwrap()
                };
                let new = signed_package(id, 3, &bundle("export const added = 1;\n"));
                let installed = raw(&installed_file);
                let new_raw = raw(&new);
                let mut patch = Vec::new();
                nsh_updater::delta::make(&installed, &new_raw, &mut patch).unwrap();
                assert!(patch.len() * 10 < new.len());
                PatchFeed {
                    installed_file,
                    installed,
                    new,
                    new_raw,
                    patch,
                }
            }

            fn manifest(&self, id: &str, delta: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
                let mut entry = serde_json::json!({
                    "from": "1.0.2",
                    "base": nsh_updater::sha256(&self.installed),
                    "url": "app-3.nshpkg.from-2.nshpatch",
                    "sha256": nsh_updater::sha256(&self.patch),
                    "size": self.patch.len(),
                    "result": nsh_updater::sha256(&self.new_raw),
                });
                delta(&mut entry);
                serde_json::to_vec(&serde_json::json!({
                    "id": id,
                    "version": "1.0.3",
                    "package": {
                        "version": "1.0.3", "build": 3, "url": "app-3.nshpkg",
                        "sha256": nsh_updater::sha256(&self.new), "size": self.new.len(),
                        "minRuntime": "0.1.0", "deltas": [entry],
                    },
                }))
                .unwrap()
            }

            fn host(&self, config: String, manifest: Vec<u8>, patch: Vec<u8>) -> Arc<PatchHost> {
                Arc::new(PatchHost {
                    config: config.into_bytes(),
                    manifest,
                    files: vec![(".nshpkg", self.new.clone()), (".nshpatch", patch)],
                    drop_patch_after: Default::default(),
                    refusals: Default::default(),
                    verified: Default::default(),
                    gets: Default::default(),
                    hold_patch: Default::default(),
                })
            }
        }

        #[test]
        fn a_package_downloads_as_a_patch_from_the_installed_one() {
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let feed = PatchFeed::new("dev.noop.app");
            let config = format!(
                r#"{{"id":"dev.noop.app","version":"1.0.0","build":1,"url":"{STABLE}","publicKey":"{PUBLIC}","packages":{{"roots":["{PUBLIC}"]}}}}"#
            );
            // Downloads build 3 with `host`, the updates directory holding
            // `files` (name, bytes); what `next.nshpkg` holds then.
            let run = |host: &Arc<PatchHost>, files: &[(&str, &[u8])]| {
                let dir = TempDir::new("package-patch");
                let updates = dir.path().join(UPDATES);
                std::fs::create_dir_all(&updates).unwrap();
                for (name, bytes) in files {
                    std::fs::write(updates.join(name), bytes).unwrap();
                }
                let mut sys = System::default().with_updater(Some(host.clone()));
                sys.data_dir = Some(dir.path().to_path_buf());
                rt.block_on(check_package(sys.clone(), None, None))
                    .unwrap()
                    .unwrap();
                rt.block_on(download_package(sys.clone(), None)).unwrap();
                let next = std::fs::read(updates.join(NEXT)).unwrap();
                let left: Vec<_> = std::fs::read_dir(&updates)
                    .unwrap()
                    .map(|e| e.unwrap().file_name().into_string().unwrap())
                    // Locks stay, as a whole download's do.
                    .filter(|name| {
                        ![NEXT, TRYING, CURRENT].contains(&name.as_str())
                            && !name.ends_with(".lock")
                    })
                    .collect();
                assert!(left.is_empty(), "{left:?}");
                (next, dir, sys)
            };
            let good = || feed.manifest("dev.noop.app", |_| {});

            // The patch from the installed package makes the new package's
            // raw encoding, verified as a whole download is.
            let host = feed.host(config.clone(), good(), feed.patch.clone());
            let current: &[(&str, &[u8])] = &[(CURRENT, &feed.installed[..])];
            let (next, dir, sys) = run(&host, current);
            assert_eq!(next, feed.new_raw);
            assert!(host.asked(".nshpkg").is_empty());
            assert_eq!(host.asked(".nshpatch"), [0]);
            assert_eq!(
                *host.verified.lock().unwrap(),
                std::slice::from_ref(&feed.new_raw)
            );
            // Downloading again finds it staged, with no request.
            rt.block_on(download_package(sys, None)).unwrap();
            assert_eq!(host.asked(".nshpatch"), [0]);
            assert_eq!(host.verified.lock().unwrap().len(), 2);
            drop(dir);

            // A patch cut short resumes from what arrived.
            let host = feed.host(config.clone(), good(), feed.patch.clone());
            *host.drop_patch_after.lock().unwrap() = Some(feed.patch.len() / 2);
            let (next, ..) = run(&host, current);
            assert_eq!(next, feed.new_raw);
            assert_eq!(host.asked(".nshpatch"), [0, feed.patch.len() as u64 / 2]);
            assert!(host.asked(".nshpkg").is_empty());

            let other_file =
                signed_package("dev.noop.app", 2, &bundle("export const other = 2;\n"));
            let other = nsh_updater::delta::package_base(other_file, u64::MAX).unwrap();
            // The package on trial is the base before the one installed, and
            // a downloaded one not run yet (compressed, as downloaded) is one
            // too: patched, it is replaced.
            for files in [
                &[(TRYING, &feed.installed[..]), (CURRENT, &other[..])][..],
                &[(NEXT, &feed.installed_file[..])][..],
            ] {
                let host = feed.host(config.clone(), good(), feed.patch.clone());
                let (next, ..) = run(&host, files);
                assert_eq!(next, feed.new_raw);
                assert_eq!(host.asked(".nshpatch"), [0]);
                assert!(host.asked(".nshpkg").is_empty());
            }
            // A package a newer `nsh` wrote, with a file kind this runtime
            // does not know, downloaded (compressed) and not run yet: a base
            // as any other.
            let newer = PatchFeed::from_installed(
                "dev.noop.app",
                with_newer_kind(&signed_package("dev.noop.app", 2, &bundle(""))),
            );
            let host = newer.host(
                config.clone(),
                newer.manifest("dev.noop.app", |_| {}),
                newer.patch.clone(),
            );
            let (next, ..) = run(&host, &[(NEXT, &newer.installed_file[..])]);
            assert_eq!(next, newer.new_raw);
            assert_eq!(host.asked(".nshpatch"), [0]);
            assert!(host.asked(".nshpkg").is_empty());

            // Every other case downloads the whole package.
            let whole = |host: Arc<PatchHost>, files: &[(&str, &[u8])]| {
                let (next, ..) = run(&host, files);
                assert_eq!(next, feed.new);
                assert_eq!(host.asked(".nshpkg"), [0]);
                host
            };
            // No package installed, or another one.
            let host = whole(feed.host(config.clone(), good(), feed.patch.clone()), &[]);
            assert!(host.asked(".nshpatch").is_empty());
            let host = whole(
                feed.host(config.clone(), good(), feed.patch.clone()),
                &[(CURRENT, &other[..])],
            );
            assert!(host.asked(".nshpatch").is_empty());
            // A patch other than the manifest's, one that is not a patch,
            // one that makes something else.
            let mut corrupt = feed.patch.clone();
            corrupt[feed.patch.len() / 2] ^= 1;
            whole(feed.host(config.clone(), good(), corrupt), current);
            let garbage = b"not a zstd frame".to_vec();
            let sha = nsh_updater::sha256(&garbage);
            let len = garbage.len();
            whole(
                feed.host(
                    config.clone(),
                    feed.manifest("dev.noop.app", |delta| {
                        delta["sha256"] = sha.into();
                        delta["size"] = len.into();
                    }),
                    garbage,
                ),
                current,
            );
            whole(
                feed.host(
                    config.clone(),
                    feed.manifest("dev.noop.app", |delta| {
                        delta["result"] = nsh_updater::sha256(b"another").into();
                    }),
                    feed.patch.clone(),
                ),
                current,
            );
            // A patched package the app refuses (verified, then the whole
            // package verified again).
            let host = feed.host(config.clone(), good(), feed.patch.clone());
            host.refusals.store(1, std::sync::atomic::Ordering::Relaxed);
            let host = whole(host, current);
            assert_eq!(
                *host.verified.lock().unwrap(),
                [feed.new_raw.clone(), feed.new.clone()]
            );
        }

        /// [`from_patch`] for build 3 of [`PatchFeed`], a directory holding
        /// `files`, within `limit`: what it returned, the host, the directory.
        fn patch_within(
            feed: &PatchFeed,
            files: &[(&str, &[u8])],
            limit: u64,
            progress: impl FnMut(u64, Option<u64>) -> bool,
            verify: impl Fn(&std::path::Path) -> Result<(), String>,
        ) -> (Result<bool, String>, Arc<PatchHost>, TempDir) {
            let dir = TempDir::new("patch-limit");
            for (name, bytes) in files {
                std::fs::write(dir.path().join(name), bytes).unwrap();
            }
            let manifest: serde_json::Value =
                serde_json::from_slice(&feed.manifest("dev.noop.app", |_| {})).unwrap();
            let mut delta: nsh_updater::Delta =
                serde_json::from_value(manifest["package"]["deltas"][0].clone()).unwrap();
            delta.url = format!("https://x.dev/{}", delta.url);
            let mut available = nsh_updater::AvailablePackage::default();
            available.deltas = vec![delta];
            let host = feed.host(String::new(), Vec::new(), feed.patch.clone());
            let staged = from_patch(&*host, dir.path(), &available, progress, verify, limit);
            (staged, host, dir)
        }

        #[test]
        fn a_patch_stays_within_the_limit_and_stops_when_cancelled() {
            let feed = PatchFeed::new("dev.noop.app");
            let current: &[(&str, &[u8])] = &[(CURRENT, &feed.installed[..])];
            let go = |_: u64, _: Option<u64>| true;
            let accept = |_: &std::path::Path| -> Result<(), String> { Ok(()) };
            let (staged, host, dir) = patch_within(&feed, current, u64::MAX, go, accept);
            assert_eq!(staged, Ok(true));
            assert_eq!(std::fs::read(dir.path().join(NEXT)).unwrap(), feed.new_raw);
            assert_eq!(host.asked(".nshpatch"), [0]);

            // A base over the limit is not used, and nothing downloads.
            let limit = feed.installed.len() as u64 - 1;
            let (staged, host, _dir) = patch_within(&feed, current, limit, go, accept);
            assert_eq!(staged, Ok(false));
            assert!(host.asked(".nshpatch").is_empty());
            // Nor a compressed one whose file is within the limit but whose
            // raw encoding is not.
            let limit = feed.installed_file.len() as u64;
            assert!(limit < feed.installed.len() as u64);
            let downloaded: &[(&str, &[u8])] = &[(NEXT, &feed.installed_file[..])];
            let (staged, host, dir) = patch_within(&feed, downloaded, limit, go, accept);
            assert_eq!(staged, Ok(false));
            assert!(host.asked(".nshpatch").is_empty());
            assert_eq!(
                std::fs::read(dir.path().join(NEXT)).unwrap(),
                feed.installed_file
            );
            // A result over the limit is refused as it is written.
            assert!(feed.new_raw.len() > feed.installed.len());
            let limit = feed.installed.len() as u64;
            let (staged, host, dir) = patch_within(&feed, current, limit, go, accept);
            assert_eq!(staged, Ok(false));
            assert_eq!(host.asked(".nshpatch"), [0]);
            assert!(!dir.path().join(NEXT).exists());

            // A cancelled patch download stops: no whole download follows.
            let stop = |_: u64, _: Option<u64>| false;
            let (staged, host, dir) = patch_within(&feed, current, u64::MAX, stop, accept);
            assert!(staged.unwrap_err().contains("cancelled"));
            assert!(host.asked(".nshpkg").is_empty());
            assert!(!dir.path().join(NEXT).exists());

            // A staged `next.nshpkg` the app now refuses is removed.
            let staged_next: &[(&str, &[u8])] = &[(NEXT, &feed.new_raw[..])];
            let refuse = |_: &std::path::Path| -> Result<(), String> { Err("revoked".into()) };
            let (staged, host, dir) = patch_within(&feed, staged_next, u64::MAX, go, refuse);
            assert_eq!(staged, Ok(false));
            assert!(!dir.path().join(NEXT).exists());
            assert!(host.asked(".nshpatch").is_empty());
        }

        /// A download its caller drops while the patch arrives stops there:
        /// the whole package is not downloaded instead.
        #[test]
        fn a_dropped_patch_download_downloads_nothing_more() {
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let feed = PatchFeed::new("dev.noop.app");
            let config = format!(
                r#"{{"id":"dev.noop.app","version":"1.0.0","build":1,"url":"{STABLE}","publicKey":"{PUBLIC}","packages":{{"roots":["{PUBLIC}"]}}}}"#
            );
            let host = feed.host(
                config,
                feed.manifest("dev.noop.app", |_| {}),
                feed.patch.clone(),
            );
            let (started, patch_started) = tokio::sync::oneshot::channel();
            let (go, wait) = std::sync::mpsc::channel();
            *host.hold_patch.lock().unwrap() = Some((started, wait));
            let dir = TempDir::new("patch-dropped");
            let updates = dir.path().join(UPDATES);
            std::fs::create_dir_all(&updates).unwrap();
            std::fs::write(updates.join(CURRENT), &feed.installed).unwrap();
            let mut sys = System::default().with_updater(Some(host.clone()));
            sys.data_dir = Some(dir.path().to_path_buf());
            rt.block_on(check_package(sys.clone(), None, None))
                .unwrap()
                .unwrap();
            // The download is dropped once the patch's request started: its
            // progress has nowhere to go from then on.
            rt.block_on(async {
                tokio::select! {
                    _ = download_package(sys.clone(), None) => panic!("the download finished"),
                    _ = patch_started => {}
                }
            });
            go.send(()).unwrap();
            // Dropping the runtime waits for the blocking work to return.
            drop(rt);
            assert_eq!(host.asked(".nshpatch"), [0]);
            assert!(host.asked(".nshpkg").is_empty());
            assert!(!updates.join(NEXT).exists());
        }

        #[test]
        fn an_extension_downloads_as_a_patch_from_the_installed_one() {
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let id = "com.example.tools";
            let feed = PatchFeed::new(id);
            let config = format!(
                r#"{{"id":"dev.noop.app","version":"1.0.0","publicKey":"{PUBLIC}","extensions":{{"api":"1.4","roots":["{PUBLIC}"],"source":"runtime"}}}}"#
            );
            let manifest = feed.manifest(id, |_| {});
            let host = feed.host(config, manifest, feed.patch.clone());
            let dir = TempDir::new("extension-patch");
            let ext = dir.path().join(UPDATES).join(EXTENSIONS).join(id);
            std::fs::create_dir_all(&ext).unwrap();
            std::fs::write(ext.join(CURRENT), &feed.installed).unwrap();
            let mut sys = System::default().with_updater(Some(host.clone()));
            sys.data_dir = Some(dir.path().to_path_buf());
            let found = rt
                .block_on(check_extension(
                    sys.clone(),
                    id.to_owned(),
                    None,
                    Some("https://x.example/tools/latest.json".to_owned()),
                ))
                .unwrap()
                .unwrap();
            rt.block_on(download_extension(sys, found, None)).unwrap();
            assert_eq!(std::fs::read(ext.join(NEXT)).unwrap(), feed.new_raw);
            assert!(host.asked(".nshpkg").is_empty());
            assert_eq!(host.asked(".nshpatch"), [0]);
        }

        #[test]
        fn android_update_selection_keeps_play_store_builds_off_direct_apks() {
            let mut config = Config::default();
            config.id = "com.example.app".into();
            config.version = "1.0.0".into();
            config.url = Some("https://updates.example.com/latest.json".into());

            // Mixed feed: per-ABI direct APK + Play Store link under `"android"`.
            let mixed = serde_json::json!({
                "id": "com.example.app",
                "version": "1.1.0",
                "platforms": {
                    "android-aarch64": {
                        "url": "https://updates.example.com/App-1.1.0-android-aarch64.apk",
                        "sha256": "a".repeat(64),
                        "size": 1024
                    },
                    "android": {
                        "url": "https://play.google.com/store/apps/details?id=com.example.app"
                    }
                }
            });
            let mixed_bytes = serde_json::to_vec(&mixed).unwrap();

            // Direct-APK build gets the ABI-specific APK.
            let direct = select_android_update(&config, &mixed_bytes, None, true, "aarch64")
                .unwrap()
                .expect("direct APK build selects android-aarch64");
            assert_eq!(
                direct.url,
                "https://updates.example.com/App-1.1.0-android-aarch64.apk"
            );
            assert!(direct.sha256.is_some());

            // Play Store / AAB build (`direct_apk = false`) selects ONLY the Play Store link.
            let store = select_android_update(&config, &mixed_bytes, None, false, "aarch64")
                .unwrap()
                .expect("Play Store build selects android store link");
            assert_eq!(
                store.url,
                "https://play.google.com/store/apps/details?id=com.example.app"
            );
            assert!(store.sha256.is_none());

            // Direct-APK build on an ABI absent from the feed falls back to `"android"` store link.
            let fallback = select_android_update(&config, &mixed_bytes, None, true, "x86_64")
                .unwrap()
                .expect("direct APK build falls back to android store link");
            assert_eq!(
                fallback.url,
                "https://play.google.com/store/apps/details?id=com.example.app"
            );
            assert!(fallback.sha256.is_none());

            // Universal APK under `"android"` (has sha256) is offered to direct-APK builds only.
            let universal = serde_json::json!({
                "id": "com.example.app",
                "version": "1.1.0",
                "platforms": {
                    "android": {
                        "url": "https://updates.example.com/App-1.1.0-android.apk",
                        "sha256": "b".repeat(64),
                        "size": 2048
                    }
                }
            });
            let universal_bytes = serde_json::to_vec(&universal).unwrap();
            assert!(
                select_android_update(&config, &universal_bytes, None, true, "aarch64")
                    .unwrap()
                    .is_some()
            );
            assert!(
                select_android_update(&config, &universal_bytes, None, false, "aarch64")
                    .unwrap()
                    .is_none(),
                "Play Store build must never be offered a direct APK under android"
            );

            // Feed with only a per-ABI direct APK offers nothing to a Play Store build.
            let apk_only = serde_json::json!({
                "id": "com.example.app",
                "version": "1.1.0",
                "platforms": {
                    "android-aarch64": {
                        "url": "https://updates.example.com/App-1.1.0-android-aarch64.apk",
                        "sha256": "c".repeat(64),
                        "size": 1024
                    }
                }
            });
            let apk_only_bytes = serde_json::to_vec(&apk_only).unwrap();
            assert!(
                select_android_update(&config, &apk_only_bytes, None, false, "aarch64")
                    .unwrap()
                    .is_none()
            );
        }

        #[test]
        fn android_apk_install_stages_digest_verified_readonly_copy_and_rejects_tampering() {
            struct FakeAndroidUpdater {
                staging: Option<PathBuf>,
                outcome: Result<AndroidInstallOutcome, String>,
                installed: std::sync::Mutex<Vec<PathBuf>>,
            }

            impl AndroidUpdater for FakeAndroidUpdater {
                fn can_install(&self, _config: &[u8]) -> bool {
                    true
                }

                fn staging_dir(&self) -> Option<PathBuf> {
                    self.staging.clone()
                }

                fn install_apk(
                    &self,
                    apk: &std::path::Path,
                ) -> std::pin::Pin<
                    Box<
                        dyn std::future::Future<Output = Result<AndroidInstallOutcome, String>>
                            + Send,
                    >,
                > {
                    self.installed.lock().unwrap().push(apk.to_path_buf());
                    let outcome = self.outcome.clone();
                    Box::pin(async move { outcome })
                }
            }

            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let dir = TempDir::new("android-install");
            let mut apk_bytes = Vec::new();
            apk_bytes.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            apk_bytes.extend_from_slice(&[0u8; 26]);
            apk_bytes.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
            apk_bytes.extend_from_slice(&[0u8; 18]);
            let apk_sha = nsh_updater::sha256(&apk_bytes);
            let apk_size = apk_bytes.len() as u64;

            let downloaded = dir.path().join("download-raw");
            std::fs::write(&downloaded, &apk_bytes).unwrap();
            let staging = dir.path().join("cache/nsh-updater-apks");
            std::fs::create_dir_all(&staging).unwrap();
            let stale = staging.join(format!("update-{}.apk", "0".repeat(64)));
            std::fs::write(&stale, b"stale").unwrap();
            let keep = staging.join("notes.txt");
            std::fs::write(&keep, b"keep").unwrap();

            // Always stages into `<staging>/update-<sha256>.apk` and prunes stale staged APKs.
            let launched_updater = Arc::new(FakeAndroidUpdater {
                staging: Some(staging.clone()),
                outcome: Ok(AndroidInstallOutcome::Launched),
                installed: std::sync::Mutex::new(Vec::new()),
            });
            let updater: Arc<dyn AndroidUpdater> = launched_updater.clone();
            rt.block_on(run_android_install(
                &updater,
                downloaded.clone(),
                apk_sha.clone(),
                Some(apk_size),
            ))
            .unwrap();
            let expected_staged = staging.join(format!("update-{apk_sha}.apk"));
            assert_eq!(
                launched_updater.installed.lock().unwrap().as_slice(),
                std::slice::from_ref(&expected_staged)
            );
            assert!(expected_staged.exists());
            assert!(
                std::fs::metadata(&expected_staged)
                    .unwrap()
                    .permissions()
                    .readonly()
            );
            assert!(!stale.exists());
            assert!(keep.exists());

            // PermissionRequired maps to `ERR_NSH_UPDATE_PERMISSION_REQUIRED`.
            let denied_updater = Arc::new(FakeAndroidUpdater {
                staging: Some(staging.clone()),
                outcome: Ok(AndroidInstallOutcome::PermissionRequired(
                    "permission denied".into(),
                )),
                installed: std::sync::Mutex::new(Vec::new()),
            });
            let updater: Arc<dyn AndroidUpdater> = denied_updater.clone();
            let err = rt
                .block_on(run_android_install(
                    &updater,
                    downloaded.clone(),
                    apk_sha.clone(),
                    Some(apk_size),
                ))
                .unwrap_err();
            assert_eq!(err.code(), Some(codes::UPDATE_PERMISSION_REQUIRED));

            // Tampered file (digest mismatch) is rejected before invoking the installer.
            let tampered = dir.path().join("download-tampered");
            let mut bad_bytes = apk_bytes.clone();
            bad_bytes[10] ^= 0xff;
            std::fs::write(&tampered, &bad_bytes).unwrap();
            let never_called = Arc::new(FakeAndroidUpdater {
                staging: Some(staging.clone()),
                outcome: Ok(AndroidInstallOutcome::Launched),
                installed: std::sync::Mutex::new(Vec::new()),
            });
            let updater: Arc<dyn AndroidUpdater> = never_called.clone();
            assert!(
                rt.block_on(run_android_install(
                    &updater,
                    tampered,
                    apk_sha.clone(),
                    Some(apk_size),
                ))
                .is_err()
            );
            assert!(never_called.installed.lock().unwrap().is_empty());

            // Corrupt non-ZIP file is rejected even when its SHA-256 matches.
            let corrupt = dir.path().join("download-corrupt");
            std::fs::write(&corrupt, b"not a zip").unwrap();
            let corrupt_sha = nsh_updater::sha256(b"not a zip");
            assert!(
                rt.block_on(run_android_install(&updater, corrupt, corrupt_sha, Some(9),))
                    .is_err()
            );
            assert!(never_called.installed.lock().unwrap().is_empty());

            // Symlinked download source is rejected before invoking the installer.
            #[cfg(unix)]
            {
                let link = dir.path().join("download-link");
                std::os::unix::fs::symlink(&downloaded, &link).unwrap();
                assert!(
                    rt.block_on(run_android_install(&updater, link, apk_sha, Some(apk_size),))
                        .is_err()
                );
                assert!(never_called.installed.lock().unwrap().is_empty());
            }
        }
    }
}

/// Nothing updates on the web (a deploy updates its apps), nor in a build
/// without the `updater` feature.
#[cfg(any(target_arch = "wasm32", not(feature = "updater")))]
mod native {
    use std::rc::Rc;

    use super::*;

    /// Fails when the app ships an update configuration a native runtime
    /// without the feature cannot act on: saying so beats reporting "no
    /// update" forever. Without one (a development run, an app without
    /// `"updater"`) there is nothing to check, as with the feature.
    #[cfg(not(target_arch = "wasm32"))]
    async fn configured(sys: &System) -> Result<(), JsError> {
        let Some(host) = sys.updater.clone() else {
            return Ok(());
        };
        if super::super::fs::blocking(move || Ok(host.config().is_some())).await? {
            return Err(JsError::Error(
                "this runtime was built without the NSH platform crate's feature `updater`".into(),
            )
            .with_code(codes::UNAVAILABLE));
        }
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    async fn configured(_: &System) -> Result<(), JsError> {
        Ok(())
    }

    /// No check finds an update to install.
    pub(super) enum Pending {}

    pub(super) fn found(_: &System) -> Option<Rc<Pending>> {
        None
    }

    pub(super) async fn download_held(
        _: System,
        _: Rc<Pending>,
        _: Option<Box<dyn Fn(UpdateProgress)>>,
    ) -> Result<(), JsError> {
        Err(unavailable())
    }

    pub(super) async fn check(
        sys: System,
        _: UpdateCheckOptions,
    ) -> Result<Option<AppUpdate>, JsError> {
        configured(&sys).await?;
        Ok(None)
    }

    pub(super) async fn shipped(_: &System) -> (Option<String>, Option<String>) {
        (None, None)
    }

    pub(super) fn updating(_: &System) -> bool {
        false
    }

    pub(super) async fn download(
        _: System,
        _: Option<Box<dyn Fn(UpdateProgress)>>,
        signal: Option<AbortSignal>,
    ) -> Result<(), JsError> {
        if signal.is_some_and(|signal| signal.aborted()) {
            return Err(aborted());
        }
        Err(unavailable())
    }

    pub(super) async fn install(_: System, _: Option<Rc<Pending>>) -> Result<(), JsError> {
        Err(unavailable())
    }

    pub(super) async fn install_on_quit(_: System, _: Option<Rc<Pending>>) -> Result<(), JsError> {
        Err(unavailable())
    }

    pub(super) async fn install_for_prompt(_: System, _: Rc<Pending>) -> Result<(), JsError> {
        Err(unavailable())
    }

    pub(super) async fn check_package(
        sys: System,
        _: Option<String>,
        _: Option<String>,
    ) -> Result<Option<PackageUpdate>, JsError> {
        configured(&sys).await?;
        Ok(None)
    }

    pub(super) async fn download_package(
        _: System,
        _: Option<Callback<UpdateProgress>>,
    ) -> Result<(), JsError> {
        Err(no_package())
    }

    pub(super) async fn restart_to_package(_: System) -> Result<(), JsError> {
        Err(no_package())
    }

    pub(super) async fn check_extension(
        sys: System,
        _: String,
        _: Option<String>,
        _: Option<String>,
    ) -> Result<Option<ExtensionUpdate>, JsError> {
        configured(&sys).await?;
        Ok(None)
    }

    pub(super) async fn download_extension(
        _: System,
        _: ExtensionUpdate,
        _: Option<Callback<UpdateProgress>>,
    ) -> Result<(), JsError> {
        Err(
            JsError::Error("no extension to download: checkForExtension found none".into())
                .with_code(codes::UNAVAILABLE),
        )
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    mod tests {
        use std::sync::Arc;

        use super::*;

        struct Host(Option<&'static str>);

        impl UpdaterHost for Host {
            fn config(&self) -> Option<Vec<u8>> {
                self.0.map(|config| config.as_bytes().to_vec())
            }

            fn get(&self, _: &str, _: u64, _: UpdaterSink<'_>) -> Result<(), String> {
                Err("offline".into())
            }
        }

        #[test]
        fn only_a_configured_app_learns_the_feature_is_off() {
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let with = |host: Option<Host>| {
                System::default()
                    .with_updater(host.map(|host| Arc::new(host) as Arc<dyn UpdaterHost>))
            };
            // A development run or an app without `"updater"`: no update.
            for sys in [with(None), with(Some(Host(None)))] {
                assert!(
                    rt.block_on(check(sys.clone(), UpdateCheckOptions::default()))
                        .unwrap()
                        .is_none()
                );
                assert!(
                    rt.block_on(check_package(sys, None, None))
                        .unwrap()
                        .is_none()
                );
            }
            // An app that ships a configuration hears why it cannot update.
            let sys = with(Some(Host(Some("{}"))));
            let err = rt
                .block_on(check(sys.clone(), UpdateCheckOptions::default()))
                .unwrap_err();
            assert_eq!(err.code(), Some(codes::UNAVAILABLE));
            let err = rt.block_on(check_package(sys, None, None)).unwrap_err();
            assert_eq!(err.code(), Some(codes::UNAVAILABLE));
        }
    }
}
