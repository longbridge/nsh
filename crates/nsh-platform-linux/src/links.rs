//! URL schemes that open the app (nsh.json `schemes`, `UrlScheme` of `nsh`).
//!
//! The desktop finds the app that opens `myapp://` through a `.desktop`
//! file with `MimeType=x-scheme-handler/myapp`, named after the app's id in
//! `$XDG_DATA_HOME/applications` or `$XDG_DATA_DIRS/applications`. The runner
//! makes sure that entry opens the app's links and files, without taking over
//! or shadowing an entry someone else wrote:
//!
//! - a system entry in `$XDG_DATA_DIRS/applications` whose `Exec` starts this
//!   executable:
//!   - when it already opens all required types with a URL field code: no user
//!     entry is written, and any stale NSH-generated user entry is removed so
//!     it stops shadowing the system one;
//!   - when it lacks types or a URL field code: the missing types and URL
//!     field code are merged onto a copy of the system entry (keeping its
//!     `Icon`, `Categories`, localized keys, comments and actions) marked with
//!     `X-NSH-Generated=true` in `$XDG_DATA_HOME/applications`, so once the
//!     system entry catches up it is removed again;
//! - none there: it writes its own in `$XDG_DATA_HOME/applications`, marked as
//!   NSH's (using `<app id>.png` beside the executable or, when an XDG icon
//!   directory holds one, the theme icon `<app id>`), and rewrites whenever it
//!   differs (the executable may move, and a package unpacked anywhere still
//!   opens its links); an app in an AppImage is started through the AppImage,
//!   and its icon, whose file goes with the mount as the app quits, is copied
//!   to the user's icon theme ([`keep_icon`]);
//! - one an installer or the user wrote in `$XDG_DATA_HOME/applications`
//!   whose `Exec` starts this executable (by path, or by name on the `PATH`):
//!   the types it lacks are added to its `MimeType`, and a URL field code to
//!   its `Exec` when it has none, every other line kept as it is;
//! - one a development run of the app left behind (`nsh run`, ended before
//!   it could remove it): it is NSH's, and goes ([`remove_leftover`]);
//! - one (in `$XDG_DATA_HOME` or `$XDG_DATA_DIRS`) that starts another
//!   executable (another copy of the app): it is left alone (and any stale
//!   NSH-generated user entry shadowing a system entry whose program exists
//!   and already opens all required types is removed without changing default
//!   handlers; otherwise NSH's own entry is kept and updated). The copies
//!   share the application id, so whichever runs gets the other's links
//!   through GApplication.
//!
//! An entry changes as a whole (a temporary file renamed into place). A
//! scheme becomes the app's by default (`xdg-mime default`) only when no
//! application handles it yet, and what another one opens stays its own
//! ([`keep_default`]). The app runs once ([`crate::run_app`]): the
//! desktop starts the executable with the URL, which GApplication hands to
//! the running instance's `open`.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Mutex,
};

use gtk4::{gio, glib, prelude::*};

use crate::desktop_file::{
    boolean, escape, exec_arg, program, read, unescape, value, write_atomically,
};

/// Arguments the desktop starts the executable with before the URL.
static EXEC_ARGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The key that marks an entry NSH wrote, which it may rewrite.
const GENERATED: &str = "X-NSH-Generated";

/// The key that marks the entry `nsh run` writes for the app it runs in
/// place (crates/nsh-cli/src/run.rs), hidden from launchers.
const DEVELOPMENT: &str = "X-NSH-Development";

/// Sets the arguments the desktop entry starts the executable with before
/// the URL: a development host names the app it runs (`--app-id …`),
/// which a release runner reads from its package.
pub fn set_exec_args(args: Vec<String>) {
    *EXEC_ARGS.lock().unwrap_or_else(|e| e.into_inner()) = args;
}

/// Whether `app_id` can safely name a desktop entry file and `xdg-mime`
/// argument (non-empty, not starting with `.` or `-`, and free of path
/// separators and control characters).
fn valid_app_id(app_id: &str) -> bool {
    !app_id.is_empty()
        && !app_id.starts_with(['.', '-'])
        && !app_id.contains(|c: char| matches!(c, '/' | '\\') || c.is_control())
}

/// Removes the hidden entry of an earlier `nsh run` of the app that was
/// killed: it comes before the one its package installed, and so hides the
/// app from launchers.
pub(crate) fn remove_leftover(app_id: &str) {
    if !valid_app_id(app_id) {
        return;
    }
    let Ok(exe) = nsh_core::restart::program_path() else {
        return;
    };
    let path = glib::user_data_dir()
        .join("applications")
        .join(format!("{app_id}.desktop"));
    let Ok(Some(text)) = read(&path) else {
        return;
    };
    let this = exe.canonicalize().unwrap_or(exe);
    let starts_this =
        |program: &str| resolve(program).is_some_and(|p| p.canonicalize().is_ok_and(|p| p == this));
    if !leftover(&text, starts_this) {
        return;
    }
    // A run holds the lock from before it writes the entry until it removed
    // it (`run_lock` of crates/nsh-cli/src/run.rs).
    let lock = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join(format!("nsh-run-{app_id}.lock"));
    let lock = std::fs::OpenOptions::new().append(true).open(lock).ok();
    // Kept until the entry is gone: a run that starts meanwhile waits for it.
    if lock.as_ref().is_some_and(|file| file.try_lock().is_err()) {
        return;
    }
    if let Err(e) = std::fs::remove_file(&path) {
        log::warn!("nsh: cannot remove {}: {e}", path.display());
    }
}

/// Whether the entry `text` is a development run's, and not of the run that
/// started this executable (`starts_this` of its program).
fn leftover(text: &str, starts_this: impl Fn(&str) -> bool) -> bool {
    value(text, DEVELOPMENT).is_some_and(|v| v == "true") && !starts_entry(text, starts_this)
}

/// The XDG data directories and `PATH` environment used to inspect desktop
/// entries and icons.
struct DesktopEnv<'a> {
    user_data_dir: &'a Path,
    system_dirs: &'a [PathBuf],
    path: Option<&'a OsStr>,
    /// The executable in the mount of the AppImage the app runs from.
    mounted: Option<&'a Path>,
}

/// Makes the app's desktop entry open `schemes` and the files of
/// `mime_types` (nsh.json `fileTypes`), as the module says, and makes the
/// app the default for the schemes no application handles yet (for files
/// it is one of the apps in Open With: the user picks the default).
pub(crate) fn register(app_id: &str, name: &str, schemes: &[String], mime_types: &[String]) {
    if !valid_app_id(app_id) {
        return;
    }
    let Ok(exe) = nsh_core::restart::program_path() else {
        return;
    };
    let user_data_dir = glib::user_data_dir();
    let system_dirs = glib::system_data_dirs();
    let path_env = std::env::var_os("PATH");
    let args = EXEC_ARGS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let types = Types::new(schemes, mime_types);
    // `nsh run` started it: with arguments (a TSX app's host), or naming the
    // app's directory (a Rust app's runner).
    let development = !args.is_empty() || std::env::var_os("NSH_APP_DIR").is_some();
    // As the app starts, the program differs from the executable only in an
    // AppImage.
    let mounted = std::env::current_exe()
        .ok()
        .filter(|running| *running != exe);
    let env = DesktopEnv {
        user_data_dir: &user_data_dir,
        system_dirs: &system_dirs,
        path: path_env.as_deref(),
        mounted: mounted.as_deref(),
    };
    let Some(plan) = plan_in(app_id, name, &types, &exe, &args, development, &env) else {
        return;
    };
    let dir = user_data_dir.join("applications");
    let file = format!("{app_id}.desktop");
    let path = dir.join(&file);
    match plan {
        Plan::Foreign => {
            log::info!(
                "nsh: desktop entry {file} starts another copy of the app; leaving it as it is"
            );
        }
        Plan::Current => {
            set_unhandled_defaults(&file, &types.schemes);
        }
        Plan::Remove { set_defaults } => {
            match std::fs::remove_file(&path) {
                // No cache lists it.
                Ok(()) if !dir.join("mimeinfo.cache").exists() => {}
                Ok(()) => update_mime_cache(&dir),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    log::warn!("nsh: cannot remove {}: {e}", path.display());
                    return;
                }
            }
            if set_defaults {
                set_unhandled_defaults(&file, &types.schemes);
            } else {
                log::info!(
                    "nsh: removed stale {} shadowing another copy of the app",
                    path.display()
                );
            }
        }
        Plan::Write(text) => {
            // Asked before the entry changes: once it lists a scheme, GIO
            // answers with this app for it.
            let unhandled: Vec<&str> = types
                .schemes
                .iter()
                .map(String::as_str)
                .filter(|kind| !handled(kind))
                .collect();
            // The user's directory comes before the system's: where no default
            // is set, the app would open what another one opens now, just
            // because it started. So that one is set as the default first, for
            // the types a system entry brings into this copy, too.
            let kinds = value(&text, "MimeType").unwrap_or_default();
            for kind in kinds.split(';').map(str::trim_ascii) {
                if !kind.is_empty() {
                    keep_default(kind, &file);
                }
            }
            if let Err(e) = write_atomically(&dir, &path, &text) {
                log::warn!("nsh: cannot register the app's URL schemes: {e}");
                return;
            }
            update_mime_cache(&dir);
            for kind in unhandled {
                set_default(&file, kind);
            }
        }
    }
}

/// Computes the [`Plan`] for `app_id` against the user and system XDG data
/// directories on disk. Returns `None` if `app_id` is invalid or the user
/// entry cannot be read.
fn plan_in(
    app_id: &str,
    name: &str,
    types: &Types,
    exe: &Path,
    args: &[String],
    development: bool,
    env: &DesktopEnv<'_>,
) -> Option<Plan> {
    if !valid_app_id(app_id) {
        return None;
    }
    let file = format!("{app_id}.desktop");
    let path = env.user_data_dir.join("applications").join(&file);
    let current = match read(&path) {
        Ok(current) => current,
        Err(e) => {
            log::warn!("nsh: cannot read {}: {e}", path.display());
            return None;
        }
    };
    let system = system_entry(env.user_data_dir, env.system_dirs, &file);
    let this = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let classify = |program: &str| match resolve_in(program, env.path) {
        Some(p) if p.canonicalize().is_ok_and(|c| c == this) => Program::This,
        Some(p) if p.is_file() => Program::Other,
        _ => Program::Missing,
    };
    if development && installed(current.as_deref(), app_id, |p| classify(p) == Program::This) {
        return Some(Plan::Foreign);
    }
    let own = OwnEntry {
        build: |icon: Option<&str>| entry(app_id, name, exe, args, types, icon),
        adjacent_icon: || adjacent_icon(exe, app_id),
        has_theme_icon: || {
            env.mounted
                .is_some_and(|exe| keep_icon(exe, app_id, env.user_data_dir))
                || has_theme_icon(app_id, env.user_data_dir, env.system_dirs)
        },
        development,
    };
    Some(plan(
        current.as_deref(),
        system.as_deref(),
        app_id,
        types,
        classify,
        own,
    ))
}

/// Writes `dir/mimeinfo.cache` anew. The desktop finds the entries by it:
/// without one, GIO offers the app neither in Settings nor in Open With.
fn update_mime_cache(dir: &Path) {
    let updated = std::process::Command::new("update-desktop-database")
        .arg(dir)
        .status();
    if !updated.is_ok_and(|s| s.success()) {
        log::warn!("nsh: cannot update {}'s MIME cache", dir.display());
    }
}

/// Makes `file` the default handler for each scheme in `schemes` that no
/// application handles yet.
fn set_unhandled_defaults(file: &str, schemes: &[String]) {
    for kind in schemes.iter().map(String::as_str).filter(|k| !handled(k)) {
        set_default(file, kind);
    }
}

/// Makes `file` the default handler for `kind` through `xdg-mime`.
fn set_default(file: &str, kind: &str) {
    // xdg-utils' `xdg-mime` writes the default where this desktop reads
    // it (`mimeapps.list`).
    let made = std::process::Command::new("xdg-mime")
        .args(["default", file, kind])
        .status();
    if !made.is_ok_and(|s| s.success()) {
        log::warn!("nsh: cannot make {file} open {kind} (xdg-mime)");
    }
}

/// The first desktop entry named `file` in the XDG system data directories
/// (`system_dirs`), skipping `user_data_dir` when it also appears there.
/// Following the Desktop Entry specification, the first file found shadows
/// any later directory's, and a `Hidden=true` entry hides the app as if it
/// were deleted.
fn system_entry(user_data_dir: &Path, system_dirs: &[PathBuf], file: &str) -> Option<String> {
    let user_apps = user_data_dir.join("applications");
    let user_apps_canon = user_apps.canonicalize().ok();
    for data_dir in system_dirs {
        if !data_dir.is_absolute() {
            continue;
        }
        let apps = data_dir.join("applications");
        if apps == user_apps
            || user_apps_canon
                .as_ref()
                .is_some_and(|u| apps.canonicalize().is_ok_and(|s| s == *u))
        {
            continue;
        }
        let path = apps.join(file);
        match read(&path) {
            Ok(Some(text)) => {
                return (boolean(&text, "Hidden") != Some(true)).then_some(text);
            }
            Ok(None) => continue,
            Err(e) => log::warn!("nsh: cannot read {}: {e}", path.display()),
        }
    }
    None
}

/// `<app_id>.png` beside `exe` when a portable package placed it there.
fn adjacent_icon(exe: &Path, app_id: &str) -> Option<String> {
    if !valid_app_id(app_id) {
        return None;
    }
    exe.parent()
        .map(|dir| dir.join(format!("{app_id}.png")))
        .filter(|icon| icon.is_file())
        .map(|icon| icon.to_string_lossy().into_owned())
}

/// Copies the icon beside `exe`, in an AppImage's mount, to the user's icon
/// theme, where the entry finds it by name once the mount is gone. Whether it
/// is there. Only as the entry is written: a new version at the AppImage's
/// path keeps the icon of the one before.
fn keep_icon(exe: &Path, app_id: &str, user_data_dir: &Path) -> bool {
    let Some(icon) = adjacent_icon(exe, app_id) else {
        return false;
    };
    let dir = user_data_dir.join("icons/hicolor/256x256/apps");
    let kept = std::fs::read(icon)
        .and_then(|png| write_atomically(&dir, &dir.join(format!("{app_id}.png")), png));
    if let Err(e) = &kept {
        log::warn!("nsh: cannot keep the app's icon in {}: {e}", dir.display());
    }
    kept.is_ok()
}

/// Whether an absolute XDG data directory in `user_data_dir` or `system_dirs`
/// contains an icon named `app_id`.
fn has_theme_icon(app_id: &str, user_data_dir: &Path, system_dirs: &[PathBuf]) -> bool {
    if !valid_app_id(app_id) {
        return false;
    }
    std::iter::once(user_data_dir)
        .chain(system_dirs.iter().map(PathBuf::as_path))
        .filter(|dir| dir.is_absolute())
        .any(|data_dir| has_xdg_icon(data_dir, app_id))
}

/// Whether `data_dir` (an XDG data directory, such as `$XDG_DATA_HOME` or
/// `/usr/share`) contains an icon named `app_id` in the `hicolor` fallback
/// theme, `icons/`, or `pixmaps/`.
fn has_xdg_icon(data_dir: &Path, app_id: &str) -> bool {
    const EXTS: &[&str] = &["png", "svg", "xpm"];
    let exists_in = |dir: &Path| {
        EXTS.iter()
            .any(|ext| dir.join(format!("{app_id}.{ext}")).is_file())
    };
    let hicolor = data_dir.join("icons/hicolor");
    // Fast path for the two most common install locations (`nsh package` writes
    // `256x256/apps/<app_id>.png`), avoiding `read_dir` on `hicolor` when hit.
    if hicolor.join(format!("256x256/apps/{app_id}.png")).is_file()
        || hicolor
            .join(format!("scalable/apps/{app_id}.svg"))
            .is_file()
    {
        return true;
    }
    if let Ok(entries) = std::fs::read_dir(&hicolor) {
        for entry in entries.flatten() {
            if entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() || kind.is_symlink())
                && exists_in(&entry.path().join("apps"))
            {
                return true;
            }
        }
    }
    exists_in(&data_dir.join("icons")) || exists_in(&data_dir.join("pixmaps"))
}

/// Whether an application handles `kind` already: GIO's default, which
/// falls back to any application listing it, else `xdg-mime`'s, which
/// asks the desktop's own (KDE's, say).
fn handled(kind: &str) -> bool {
    gio::AppInfo::default_for_type(kind, false).is_some() || default_app(kind).is_some()
}

/// Sets the application that opens `kind` now as its default, when it is not
/// the one of the entry `file` and one lists that type itself: what opens the
/// type it derives from (a zip archive, for the app's own documents) makes way
/// for the app. What the user chose stays as it is, unless every application in
/// that list is gone: the app would take the type.
fn keep_default(kind: &str, file: &str) {
    let other = |app: &gio::AppInfo| app.id().is_some_and(|id| id != file);
    if !gio::AppInfo::recommended_for_type(kind).iter().any(other) {
        return;
    }
    if let Some(app) = default_app(kind) {
        if app != file && !chosen(kind, &[&app, file]) {
            set_default(&app, kind);
        }
        return;
    }
    // Without xdg-utils, GIO is there to ask and to set it.
    if let Some(app) = gio::AppInfo::default_for_type(kind, false)
        && let Some(id) = app.id()
        && id != file
        && !chosen(kind, &[&id, file])
        && let Err(e) = app.set_as_default_for_type(kind)
    {
        log::warn!("nsh: cannot keep {kind} with its application: {e}");
    }
}

/// Whether the user's `mimeapps.list` names one of `apps` as a default for
/// `kind`. Setting one replaces that list, with the applications that open
/// `kind` once the first is gone.
fn chosen(kind: &str, apps: &[&str]) -> bool {
    let path = glib::user_config_dir().join("mimeapps.list");
    let list = glib::KeyFile::new();
    list.load_from_file(path, glib::KeyFileFlags::NONE).is_ok()
        && list
            .string_list("Default Applications", kind)
            .is_ok_and(|ids| ids.iter().any(|id| apps.contains(&id.as_str())))
}

/// The entry of the desktop's default application for `kind` (`xdg-mime`).
fn default_app(kind: &str) -> Option<String> {
    let out = std::process::Command::new("xdg-mime")
        .args(["query", "default", kind])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let app = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !app.is_empty()).then_some(app)
}

/// The file `program`, the first argument of an `Exec`, starts: a path, or
/// a name looked up on the `PATH` as the desktop does.
fn resolve(program: &str) -> Option<PathBuf> {
    resolve_in(program, std::env::var_os("PATH").as_deref())
}

/// [`resolve`] looking up unqualified names in `path` (`PATH`).
fn resolve_in(program: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }
    let candidate = Path::new(program);
    if candidate.is_absolute() {
        return Some(candidate.to_owned());
    }
    if program.contains('/') {
        return None;
    }
    std::env::split_paths(path?)
        .map(|dir| dir.join(program))
        .find(|path| path.is_file())
}

/// The MIME types of the app's entry: its schemes' (`x-scheme-handler/…`)
/// and its files'.
struct Types {
    schemes: Vec<String>,
    all: Vec<String>,
    /// The field code `Exec` hands URLs with: `%U` (several) when it opens
    /// files, else `%u`.
    url_code: &'static str,
}

impl Types {
    fn new(schemes: &[String], mime_types: &[String]) -> Self {
        let schemes: Vec<String> = schemes
            .iter()
            .map(|s| format!("x-scheme-handler/{s}"))
            .collect();
        let mut all: Vec<String> = Vec::new();
        for kind in schemes.iter().chain(mime_types) {
            if !all.iter().any(|k| k.eq_ignore_ascii_case(kind)) {
                all.push(kind.clone());
            }
        }
        Self {
            schemes,
            all,
            url_code: if mime_types.is_empty() { "%u" } else { "%U" },
        }
    }
}

/// What the app's desktop entry needs.
#[derive(Debug, PartialEq)]
enum Plan {
    /// It opens the app's links and files as it is.
    Current,
    /// This text opens them.
    Write(String),
    /// Remove the NSH-generated user entry so it stops shadowing a system
    /// entry. `set_defaults` is true only when that system entry starts this
    /// executable and already opens all required types.
    Remove { set_defaults: bool },
    /// It starts another executable: left alone.
    Foreign,
}

/// How a desktop entry's program relates to this running executable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Program {
    /// Resolves to this running executable.
    This,
    /// Resolves to another existing file on disk.
    Other,
    /// Does not resolve to an existing file (gone, relative, or malformed).
    Missing,
}

/// Builders and lazy icon probes for NSH's own generated user entry.
struct OwnEntry<B, A, I> {
    build: B,
    adjacent_icon: A,
    has_theme_icon: I,
    development: bool,
}

/// Whether the desktop entry `text`'s `Exec` starts this executable
/// (`starts_this` of its program).
fn starts_entry(text: &str, starts_this: impl Fn(&str) -> bool) -> bool {
    value(text, "Exec")
        .and_then(|exec| program(&exec))
        .is_some_and(|program| starts_this(&program))
}

/// Whether `current` is the entry NSH wrote for an installed copy of the app,
/// which a development run leaves alone: rewritten, it would hide the
/// installed app from launchers, or start the development build, long after
/// the run.
fn installed(current: Option<&str>, app_id: &str, starts_this: impl Fn(&str) -> bool) -> bool {
    current.is_some_and(|text| {
        written_by_nsh(text, app_id)
            && value(text, "NoDisplay").is_none_or(|v| v != "true")
            && !starts_entry(text, starts_this)
    })
}

/// What the user desktop entry `current` (`None`: there is none) needs,
/// given the highest-priority system entry `system` (`None`: there is none):
///
/// - an entry in `$XDG_DATA_HOME` that NSH did not write takes precedence
///   over system entries and is never removed: if its `Exec` starts this
///   executable, missing `types` and a URL field code are merged into it;
///   otherwise it is left alone ([`Plan::Foreign`]);
/// - otherwise (no user entry, or one NSH wrote), if an active system entry
///   exists:
///   - one whose `Exec` starts another executable (or is missing):
///     - with no user entry: left alone ([`Plan::Foreign`]);
///     - with an NSH-generated user entry, when the system entry's program
///       exists (`Exec` and any non-empty `TryExec`) and it already opens all
///       `types` with a URL field code: [`Plan::Remove`] (`set_defaults: false`)
///       so the working system entry takes over;
///     - otherwise (system entry lacks types / URL field code or its program
///       is gone): fall through to keep and update NSH's own user entry;
///   - one whose `Exec` starts this executable and whose `TryExec` (when
///     non-empty) exists:
///     - already opens all `types` with a URL field code: needs no user entry
///       ([`Plan::Current`], or [`Plan::Remove`] with `set_defaults: true` to
///       clear a stale NSH-generated user entry that would shadow it);
///     - lacks types or a URL field code: merged with the missing types and
///       marked `X-NSH-Generated=true` in `$XDG_DATA_HOME` so system metadata
///       (`Icon`, `Categories`, localized keys, actions) is preserved and the
///       override is removed once the system entry catches up;
/// - otherwise, NSH's own entry is written (or kept when unchanged, without
///   walking XDG icon directories when `current` is already up to date).
fn plan(
    current: Option<&str>,
    system: Option<&str>,
    app_id: &str,
    types: &Types,
    classify: impl Fn(&str) -> Program,
    own: OwnEntry<
        impl Fn(Option<&str>) -> String,
        impl FnOnce() -> Option<String>,
        impl FnOnce() -> bool,
    >,
) -> Plan {
    if let Some(current) = current
        && !written_by_nsh(current, app_id)
    {
        if !starts_entry(current, |program| classify(program) == Program::This) {
            return Plan::Foreign;
        }
        return match merge(current, types) {
            Some(text) => Plan::Write(text),
            None => Plan::Current,
        };
    }
    if let Some(system) = system.filter(|text| boolean(text, "Hidden") != Some(true)) {
        let exec = value(system, "Exec")
            .and_then(|exec| program(&exec))
            .map(|program| classify(&program));
        let try_exec_ok = || {
            value(system, "TryExec")
                .filter(|program| !program.is_empty())
                .is_none_or(|program| classify(&program) != Program::Missing)
        };
        match exec {
            Some(Program::This) => {
                if try_exec_ok() {
                    return match merge(system, types) {
                        None => {
                            if current.is_some() {
                                Plan::Remove { set_defaults: true }
                            } else {
                                Plan::Current
                            }
                        }
                        Some(merged) => {
                            let desired = mark_generated(&merged);
                            match current {
                                Some(current) if current == desired => Plan::Current,
                                _ => Plan::Write(desired),
                            }
                        }
                    };
                }
            }
            Some(Program::Other) => {
                if current.is_none() {
                    return Plan::Foreign;
                }
                if merge(system, types).is_none() && try_exec_ok() {
                    return Plan::Remove {
                        set_defaults: false,
                    };
                }
            }
            Some(Program::Missing) | None => {
                if current.is_none() {
                    return Plan::Foreign;
                }
            }
        }
    }
    if !own.development
        && let Some(icon) = (own.adjacent_icon)()
    {
        let desired = (own.build)(Some(&icon));
        return match current {
            Some(current) if current == desired => Plan::Current,
            _ => Plan::Write(desired),
        };
    }
    let without_icon = (own.build)(None);
    if let Some(current) = current {
        if current == without_icon {
            return Plan::Current;
        }
        if !own.development && current == (own.build)(Some(app_id)) {
            return Plan::Current;
        }
    }
    let desired = if !own.development && (own.has_theme_icon)() {
        (own.build)(Some(app_id))
    } else {
        without_icon
    };
    Plan::Write(desired)
}

/// Adds or updates `X-NSH-Generated=true` inside the `[Desktop Entry]` group
/// so NSH recognizes a user override derived from a system entry as its own.
fn mark_generated(text: &str) -> String {
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();
    let (mut last_key, mut generated) = (None, None);
    let mut in_entry = false;
    for (i, line) in lines.iter().enumerate() {
        let line = line.trim_ascii();
        if let Some(group) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_entry = group == "Desktop Entry";
            if in_entry {
                last_key = Some(i);
            }
        } else if in_entry
            && !line.starts_with('#')
            && let Some((key, _)) = line.split_once('=')
        {
            last_key = Some(i);
            if key.trim_ascii_end() == GENERATED {
                generated = Some(i);
            }
        }
    }
    match generated {
        Some(i) => lines[i] = with_value(&lines[i], "true"),
        None => {
            if let Some(i) = last_key {
                if !lines[i].ends_with('\n') {
                    lines[i].push('\n');
                }
                lines.insert(i + 1, format!("{GENERATED}=true\n"));
            }
        }
    }
    lines.concat()
}

/// Whether NSH wrote the entry `text`: it has NSH's mark, or it is what NSH
/// wrote before it marked them (hidden, `StartupWMClass` the app's id, and
/// only the keys it wrote).
fn written_by_nsh(text: &str, app_id: &str) -> bool {
    if value(text, GENERATED).is_some_and(|v| v == "true") {
        return true;
    }
    const KEYS: &[&str] = &[
        "Type",
        "Name",
        "Exec",
        "StartupWMClass",
        "Terminal",
        "NoDisplay",
        "MimeType",
    ];
    let mut groups = 0;
    for line in text.lines() {
        let line = line.trim_ascii();
        if line.is_empty() {
            continue;
        }
        if line == "[Desktop Entry]" {
            groups += 1;
        } else if !line
            .split_once('=')
            .is_some_and(|(key, _)| KEYS.contains(&key.trim_ascii_end()))
        {
            return false;
        }
    }
    groups == 1
        && value(text, "NoDisplay").is_some_and(|v| v == "true")
        && value(text, "StartupWMClass").is_some_and(|v| v == app_id)
}

/// The entry `text` with the `types` its `MimeType` lacks added, and a URL
/// field code in its `Exec` when it has none; `None` when it has both. Only
/// those lines of the `[Desktop Entry]` group change (the last of a key
/// given twice, which is the one readers take): comments, other keys
/// (localized ones too) and groups stay as they are.
fn merge(text: &str, types: &Types) -> Option<String> {
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();
    let (mut last_key, mut mime, mut exec) = (None, None, None);
    let mut in_entry = false;
    for (i, line) in lines.iter().enumerate() {
        let line = line.trim_ascii();
        if let Some(group) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_entry = group == "Desktop Entry";
            if in_entry {
                last_key = Some(i);
            }
        } else if in_entry
            && !line.starts_with('#')
            && let Some((key, _)) = line.split_once('=')
        {
            last_key = Some(i);
            match key.trim_ascii_end() {
                "MimeType" => mime = Some(i),
                "Exec" => exec = Some(i),
                _ => {}
            }
        }
    }
    let mut changed = false;
    if let Some(i) = exec
        && let Some(with_code) = with_url_code(&unescape(raw_value(&lines[i])), types.url_code)
    {
        lines[i] = with_value(&lines[i], &escape(&with_code));
        changed = true;
    }
    let listed = mime
        .map(|i| raw_value(&lines[i]).to_owned())
        .unwrap_or_default();
    let missing: String = types
        .all
        .iter()
        .filter(|kind| {
            !listed
                .split(';')
                .any(|listed| listed.trim_ascii().eq_ignore_ascii_case(kind))
        })
        .map(|kind| format!("{kind};"))
        .collect();
    if !missing.is_empty() {
        let separator = if listed.is_empty() || listed.ends_with(';') {
            ""
        } else {
            ";"
        };
        let value = format!("{listed}{separator}{missing}");
        match mime {
            Some(i) => lines[i] = with_value(&lines[i], &value),
            None => {
                let i = last_key?;
                if !lines[i].ends_with('\n') {
                    lines[i].push('\n');
                }
                lines.insert(i + 1, format!("MimeType={value}\n"));
            }
        }
        changed = true;
    }
    changed.then(|| lines.concat())
}

/// The value of a `key=value` line as written (its escapes kept), without
/// the white space readers trim.
fn raw_value(line: &str) -> &str {
    line.split_once('=')
        .map_or("", |(_, value)| value.trim_ascii())
}

/// The `key=value` line `line` with the value `value` (as written), its
/// key and line break kept.
fn with_value(line: &str, value: &str) -> String {
    let key = line.split_once('=').map_or(line, |(key, _)| key);
    let end = &line[line.trim_end_matches(['\r', '\n']).len()..];
    format!("{key}={value}{end}")
}

/// `exec` (an `Exec` value, its string escapes undone) handing URLs with
/// `url_code`, or `None` when it hands them already (`%u`, `%U`): its file
/// field code (`%f`, `%F`) turned into the URL one of the same count (GIO
/// hands a file as a `file:` URL), or `url_code` added after it.
fn with_url_code(exec: &str, url_code: &str) -> Option<String> {
    let mut file_code = None;
    // Field codes are arguments of their own, outside quotes.
    let (mut quoted, mut escaped) = (false, false);
    let mut token: Option<(usize, bool)> = None;
    for (i, c) in exec.char_indices().chain([(exec.len(), ' ')]) {
        if quoted {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                quoted = false;
            }
            continue;
        }
        match c {
            ' ' | '\t' => {
                if let Some((start, true)) = token.take() {
                    match &exec[start..i] {
                        "%u" | "%U" => return None,
                        "%f" | "%F" if file_code.is_none() => file_code = Some(start),
                        _ => {}
                    }
                }
            }
            '"' => {
                quoted = true;
                token = Some((token.map_or(i, |(start, _)| start), false));
            }
            _ => {
                token.get_or_insert((i, true));
            }
        }
    }
    let mut exec = exec.to_owned();
    match file_code {
        Some(at) => {
            let code = if &exec[at + 1..at + 2] == "F" {
                "U"
            } else {
                "u"
            };
            exec.replace_range(at + 1..at + 2, code);
        }
        None => {
            exec.push(' ');
            exec.push_str(url_code);
        }
    }
    Some(exec)
}

/// NSH's own desktop entry: `Exec` quoted as the specification asks
/// (`args` after the executable, then the URL field code), `TryExec` the
/// executable (the desktop hides the entry once it is gone), the package's
/// icon when it has one, and NSH's mark. A development host's (`args`
/// naming the app it runs) is hidden: it opens a project's links, it is not
/// an app to launch.
fn entry(
    app_id: &str,
    name: &str,
    exe: &Path,
    args: &[String],
    types: &Types,
    icon: Option<&str>,
) -> String {
    let exe = exe.to_string_lossy();
    let name: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let exec: Vec<String> = std::iter::once(exe.as_ref())
        .chain(args.iter().map(String::as_str))
        .map(exec_arg)
        .collect();
    let mut text = format!(
        "[Desktop Entry]\nType=Application\nName={}\nExec={} {}\nTryExec={}\n",
        escape(&name),
        exec.join(" "),
        types.url_code,
        escape(&exe),
    );
    if let Some(icon) = icon {
        text.push_str(&format!("Icon={}\n", escape(icon)));
    }
    text.push_str(&format!(
        "StartupWMClass={}\nTerminal=false\n",
        escape(app_id)
    ));
    if !args.is_empty() {
        // Its run's to remove, as the one `nsh run` writes.
        text.push_str(&format!("NoDisplay=true\n{DEVELOPMENT}=true\n"));
    }
    let types: String = types.all.iter().map(|kind| format!("{kind};")).collect();
    text.push_str(&format!("MimeType={types}\n{GENERATED}=true\n"));
    text
}

/// GApplication's arguments: the program, and the URLs of `schemes` and
/// the files of `file_types` among the process's arguments (what the
/// desktop started it with), which GApplication hands to `open`.
pub(crate) fn launch_args(
    schemes: &[String],
    file_types: &[nsh_core::file_type::FileType],
) -> Vec<String> {
    // `args_os`: `args` panics on a file name that is not UTF-8.
    launch_args_from(std::env::args_os(), schemes, file_types)
}

/// [`launch_args`] of the process arguments `args`. A file whose name is not
/// UTF-8 cannot be an argument of GApplication, which takes strings: its
/// `file:` URL, which is ASCII, stands for it.
fn launch_args_from(
    args: impl IntoIterator<Item = std::ffi::OsString>,
    schemes: &[String],
    file_types: &[nsh_core::file_type::FileType],
) -> Vec<String> {
    let mut args = args.into_iter();
    let program = args
        .next()
        .map(|program| program.to_string_lossy().into_owned())
        .unwrap_or_default();
    std::iter::once(program)
        .chain(args.filter_map(|arg| {
            match arg.into_string() {
                Ok(arg) => (is_link(&arg, schemes) || file_url(&arg, None, file_types).is_some())
                    .then_some(arg),
                Err(arg) => {
                    let path = Path::new(&arg);
                    let file = gio::File::for_path(path);
                    nsh_core::file_type::opens_path(file_types, path)
                        .then(|| file.uri().to_string())
                }
            }
        }))
        .collect()
}

/// The `file://` URL of `arg` (a path, relative to `cwd` or the process's
/// directory, or a `file:` URL) when it names an existing file of one of
/// `file_types`, or a folder when one of them is folders (`inode/directory`).
pub(crate) fn file_url(
    arg: &str,
    cwd: Option<&std::path::Path>,
    file_types: &[nsh_core::file_type::FileType],
) -> Option<String> {
    if file_types.is_empty() || arg.starts_with('-') {
        return None;
    }
    let file = match cwd {
        Some(cwd) => gio::File::for_commandline_arg_and_cwd(arg, cwd),
        None => gio::File::for_commandline_arg(arg),
    };
    let path = file.path()?;
    nsh_core::file_type::opens_path(file_types, &path).then(|| file.uri().to_string())
}

/// Whether `arg` is a URL of one of `schemes`.
pub(crate) fn is_link(arg: &str, schemes: &[String]) -> bool {
    arg.split_once(':')
        .is_some_and(|(scheme, _)| schemes.iter().any(|s| s.eq_ignore_ascii_case(scheme)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_args_keep_a_file_whose_name_is_not_utf8_as_its_url() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};

        let dir = std::env::temp_dir().join(format!("nsh-links-args-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A Latin-1 name: byte 0xE9 is not UTF-8.
        let mut name = dir.as_os_str().to_owned().into_vec();
        name.extend_from_slice(b"/caf\xe9.txt");
        let path = OsString::from_vec(name);
        std::fs::write(&path, b"x").unwrap();
        let file_types = nsh_core::file_type::file_types_from_json(
            &r#"[{ "name": "Text", "extensions": ["txt"] }]"#
                .parse::<nsh_core::JsonValue>()
                .unwrap(),
        );
        let schemes = vec!["myapp".to_owned()];
        let args = launch_args_from(
            [
                OsString::from("/opt/b/b"),
                OsString::from("myapp://open/1"),
                OsString::from("--trace"),
                path,
            ],
            &schemes,
            &file_types,
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(args.len(), 3, "{args:?}");
        assert_eq!(&args[..2], ["/opt/b/b", "myapp://open/1"]);
        assert!(args[2].starts_with("file://") && args[2].ends_with("/caf%E9.txt"));
    }

    #[test]
    fn folders_open_when_the_app_declares_inode_directory() {
        let dir = std::env::temp_dir().join(format!("nsh-links-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("project")).unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        let parse = |json: &str| {
            nsh_core::file_type::file_types_from_json(&json.parse::<nsh_core::JsonValue>().unwrap())
        };
        let text = parse(r#"[{ "name": "Text", "extensions": ["txt"] }]"#);
        let folders = parse(
            r#"[{ "name": "Text", "extensions": ["txt"] },
                { "name": "Folder", "contentTypes": ["public.folder"], "mimeTypes": ["inode/directory"] }]"#,
        );
        // Undeclared: a folder is dropped, a file of the types still passes.
        assert_eq!(file_url("project", Some(&dir), &text), None);
        assert!(file_url("notes.txt", Some(&dir), &text).is_some());
        // Declared: the folder comes as its `file://` URL.
        let url = file_url("project", Some(&dir), &folders).unwrap();
        assert!(
            url.starts_with("file:///") && url.ends_with("/project"),
            "{url}"
        );
        let program = std::ffi::OsString::from("/opt/b/b");
        let folder = dir.join("project").into_os_string();
        assert_eq!(
            launch_args_from([program.clone(), folder.clone()], &[], &text),
            ["/opt/b/b"]
        );
        assert_eq!(
            launch_args_from([program, folder.clone()], &[], &folders),
            ["/opt/b/b".to_owned(), folder.into_string().unwrap()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_leftover_is_the_entry_of_another_executables_run() {
        let run = "[Desktop Entry]\nType=Application\nName=com.a.b\nExec=/x/nsh-linux-host\n\
                   StartupWMClass=com.a.b\nTerminal=false\nNoDisplay=true\n\
                   X-NSH-Development=true\n";
        let starts = |exe: &'static str| move |program: &str| program == exe;
        // The installed app finds it; the run itself needs it.
        assert!(leftover(run, starts("/usr/lib/com.a.b/B")));
        assert!(!leftover(run, starts("/x/nsh-linux-host")));
        // An installer's, the user's and NSH's own stay.
        let other = run.replace("X-NSH-Development=true\n", "");
        assert!(!leftover(&other, starts("/usr/lib/com.a.b/B")));
        let own = run.replace(DEVELOPMENT, GENERATED);
        assert!(!leftover(&own, starts("/usr/lib/com.a.b/B")));
    }

    /// A run of an app with links does not hide its installed copy (#7724).
    #[test]
    fn a_development_run_leaves_the_installed_copys_entry() {
        let types = types(&["b"], &[]);
        let installed_at = |exe: &str, args: &[String]| {
            let text = entry("com.a.b", "B", Path::new(exe), args, &types, None);
            installed(Some(&text), "com.a.b", |program| {
                program == "/x/nsh-linux-host"
            })
        };
        assert!(installed_at("/usr/lib/com.a.b/B", &[]));
        // Its own, and the hidden one of an earlier host, are rewritten.
        assert!(!installed_at("/x/nsh-linux-host", &[]));
        let host_args = ["--app-id".to_owned(), "com.a.b".to_owned()];
        assert!(!installed_at("/old/nsh-linux-host", &host_args));
        assert!(!installed(None, "com.a.b", |_| false));
        // The hidden one is a leftover to the installed app.
        let host = Path::new("/x/nsh-linux-host");
        let hidden = entry("com.a.b", "B", host, &host_args, &types, None);
        assert!(leftover(&hidden, |program| program == "/usr/lib/com.a.b/B"));
    }

    #[test]
    fn links_are_urls_of_the_schemes() {
        let schemes = vec!["myapp".to_owned()];
        assert!(is_link("myapp://open/1", &schemes));
        assert!(is_link("MyApp:x", &schemes));
        assert!(!is_link("--trace", &schemes));
        assert!(!is_link("https://x", &schemes));
    }

    fn types(schemes: &[&str], mime_types: &[&str]) -> Types {
        let own = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        Types::new(&own(schemes), &own(mime_types))
    }

    /// `plan` for the app `com.a.b`, whose executable is `/opt/b/b` (also
    /// found as `b` on the `PATH`), with no system entry.
    fn plan_for(current: Option<&str>, types: &Types) -> Plan {
        plan_with_system(current, None, types)
    }

    fn classify_test_program(program: &str) -> Program {
        match program {
            "/opt/b/b" | "b" => Program::This,
            "/usr/lib/com.a.b/B" | "/usr/bin/b" | "/elsewhere/b" | "c" => Program::Other,
            _ => Program::Missing,
        }
    }

    /// `plan` for `com.a.b` with both user (`current`) and system entries.
    fn plan_with_system(current: Option<&str>, system: Option<&str>, types: &Types) -> Plan {
        plan(
            current,
            system,
            "com.a.b",
            types,
            classify_test_program,
            OwnEntry {
                build: |icon: Option<&str>| {
                    entry("com.a.b", "B", Path::new("/opt/b/b"), &[], types, icon)
                },
                adjacent_icon: || None,
                has_theme_icon: || false,
                development: false,
            },
        )
    }

    #[test]
    fn entries_quote_the_executable_and_list_the_types() {
        let exe = Path::new("/opt/my \"b\"/b");
        let args = ["--app-id".to_owned(), "a%b".to_owned()];
        let e = entry("com.a.b", "B", exe, &args, &types(&["b", "bb"], &[]), None);
        assert!(
            e.contains("Exec=\"/opt/my \\\\\"b\\\\\"/b\" --app-id \"a%%b\" %u\n"),
            "{e}"
        );
        assert_eq!(
            value(&e, "Exec").and_then(|exec| program(&exec)).as_deref(),
            exe.to_str()
        );
        assert!(e.contains("TryExec=/opt/my \"b\"/b\n"));
        assert!(e.contains("MimeType=x-scheme-handler/b;x-scheme-handler/bb;\n"));
        // A development host's entry is hidden, and has no icon.
        assert!(e.contains("NoDisplay=true\n"));
        assert!(!e.contains("Icon="));
        assert!(e.ends_with("X-NSH-Generated=true\n"));
        // A package's shows, with its icon (file path or theme name).
        let types = types(&["b"], &["video/mp4", "Video/MP4"]);
        let e = entry(
            "com.a.b",
            "B\nC",
            Path::new("/opt/b/b"),
            &[],
            &types,
            Some("/opt/b/com.a.b.png"),
        );
        assert_eq!(
            e,
            "[Desktop Entry]\nType=Application\nName=B C\nExec=/opt/b/b %U\n\
             TryExec=/opt/b/b\nIcon=/opt/b/com.a.b.png\nStartupWMClass=com.a.b\n\
             Terminal=false\nMimeType=x-scheme-handler/b;video/mp4;\nX-NSH-Generated=true\n"
        );
        let themed = entry(
            "com.a.b",
            "B",
            Path::new("/opt/b/b"),
            &[],
            &types,
            Some("com.a.b"),
        );
        assert!(themed.contains("\nIcon=com.a.b\n"), "{themed}");
        // A plain path stays unquoted: xdg-open's generic launcher runs the
        // first word as written, so a quoted one names no program (#6609).
        let e = entry("a", "A", Path::new("/home/me/app/app"), &[], &types, None);
        assert!(e.contains("\nExec=/home/me/app/app %U\n"), "{e}");
    }

    /// GIO reads the directories of a process once, so the test runs itself
    /// again in its own, with tools that write down how they are called.
    #[test]
    fn another_app_keeps_the_types_it_opens() {
        const CHILD: &str = "NSH_LINKS_TEST";
        // What the user chose: another application with a spare one, and this
        // app, before it was removed.
        const CHOSEN: &str = "\ntext/x-chosen=other.desktop;spare.desktop;\n\
             text/x-reinstalled=com.example.app.desktop;\n";
        if std::env::var_os(CHILD).is_some() {
            let schemes = ["mine", "shared"].map(String::from);
            let mime_types = [
                "text/x-mine",
                "text/x-shared",
                "text/x-chosen",
                "text/x-reinstalled",
            ]
            .map(String::from);
            register("com.example.app", "App", &schemes, &mime_types);
            return;
        }
        // Registers the app beside another one, with `tools` on the `PATH`
        // and, when `packaged`, a system entry that lacks most of its types.
        // Gives what the tools wrote down, and the defaults GIO set.
        let run = |tools: &[(&str, &str)], packaged: bool| {
            let dir = std::env::temp_dir().join(format!(
                "nsh-links-other-{}-{}",
                std::process::id(),
                tools.len()
            ));
            let (bin, apps) = (dir.join("bin"), dir.join("system/applications"));
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::create_dir_all(&apps).unwrap();
            std::fs::create_dir_all(dir.join("config")).unwrap();
            std::fs::write(
                dir.join("config/mimeapps.list"),
                format!("[Default Applications]{CHOSEN}"),
            )
            .unwrap();
            std::fs::write(
                apps.join("other.desktop"),
                "[Desktop Entry]\nType=Application\nName=Other\nExec=/bin/sh %U\n",
            )
            .unwrap();
            std::fs::write(
                apps.join("mimeinfo.cache"),
                "[MIME Cache]\nx-scheme-handler/shared=other.desktop;\ntext/x-shared=other.desktop;\n\
                 text/x-chosen=other.desktop;\ntext/x-reinstalled=other.desktop;\n\
                 text/x-packaged=other.desktop;com.example.app.desktop;\n",
            )
            .unwrap();
            if packaged {
                let exe = nsh_core::restart::program_path().unwrap();
                std::fs::write(
                    apps.join("com.example.app.desktop"),
                    format!(
                        "[Desktop Entry]\nType=Application\nName=App\nExec={} %U\n\
                         MimeType=text/x-packaged;\n",
                        exec_arg(&exe.to_string_lossy())
                    ),
                )
                .unwrap();
            }
            for (tool, script) in tools {
                let path = bin.join(tool);
                // A shell writes it: were it open for writing here, a process
                // another test starts meanwhile would inherit it, and it would
                // not start ("Text file busy").
                let written = std::process::Command::new("/bin/sh")
                    .args(["-ec", r#"printf '%s' "$2" > "$1"; chmod 755 "$1""#, "sh"])
                    .arg(&path)
                    .arg(format!("#!/bin/sh\n{script}\n"))
                    .status()
                    .unwrap();
                assert!(written.success());
            }
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "links::tests::another_app_keeps_the_types_it_opens",
                ])
                .env(CHILD, "1")
                .env("LOG", dir.join("log"))
                .env("PATH", &bin)
                .env("XDG_CONFIG_HOME", dir.join("config"))
                .env("XDG_DATA_HOME", dir.join("data"))
                .env("XDG_DATA_DIRS", dir.join("system"))
                .env_remove("XDG_CURRENT_DESKTOP")
                .status();
            let written = ["log", "config/mimeapps.list"]
                .map(|file| std::fs::read_to_string(dir.join(file)).unwrap_or_default());
            let _ = std::fs::remove_dir_all(&dir);
            assert!(status.unwrap().success());
            written
        };
        let cache = ("update-desktop-database", "echo cache >> $LOG");
        let xdg_mime = (
            "xdg-mime",
            "case $1$3 in query*mine) ;; query*) echo other.desktop;; default*) echo $* >> $LOG;; esac",
        );
        let [log, _] = run(&[cache, xdg_mime], false);
        assert_eq!(
            log.lines().collect::<Vec<_>>(),
            [
                "default other.desktop x-scheme-handler/shared",
                "default other.desktop text/x-shared",
                "cache",
                "default com.example.app.desktop x-scheme-handler/mine",
            ]
        );
        // xdg-utils is not installed.
        let [log, defaults] = run(&[cache], true);
        assert_eq!(log, "cache\n");
        for kind in [
            "x-scheme-handler/shared",
            "text/x-shared",
            "text/x-packaged",
        ] {
            assert!(
                defaults.contains(&format!("\n{kind}=other.desktop")),
                "{defaults}"
            );
        }
        assert!(defaults.contains(CHOSEN), "{defaults}");
    }

    #[test]
    fn a_missing_entry_is_written() {
        let types = types(&["b"], &[]);
        let Plan::Write(text) = plan_for(None, &types) else {
            panic!("no entry written");
        };
        assert!(written_by_nsh(&text, "com.a.b"));
        assert!(text.contains("MimeType=x-scheme-handler/b;\n"));
        // Written, it is current.
        assert_eq!(plan_for(Some(&text), &types), Plan::Current);
    }

    #[test]
    fn nsh_rewrites_its_own_entries() {
        let types = types(&["b"], &[]);
        let ours = entry("com.a.b", "B", Path::new("/opt/b/b"), &[], &types, None);
        // Its own, for an executable that moved since.
        let moved = entry("com.a.b", "B", Path::new("/old/b"), &[], &types, None);
        assert_eq!(plan_for(Some(&moved), &types), Plan::Write(ours.clone()));
        // What NSH wrote before it marked its entries.
        let unmarked = "[Desktop Entry]\nType=Application\nName=B\nExec=\"/old/b\" %u\n\
                        StartupWMClass=com.a.b\nTerminal=false\nNoDisplay=true\n\
                        MimeType=x-scheme-handler/b;\n";
        assert!(written_by_nsh(unmarked, "com.a.b"));
        assert_eq!(plan_for(Some(unmarked), &types), Plan::Write(ours));
        // Hidden, but with a key of its own, or another app's class: not NSH's.
        let icon = unmarked.replace("Terminal", "Icon=b\nTerminal");
        assert!(!written_by_nsh(&icon, "com.a.b"));
        assert!(!written_by_nsh(unmarked, "com.a.c"));
        assert!(!written_by_nsh(
            &unmarked.replace("NoDisplay=true\n", ""),
            "com.a.b"
        ));
    }

    /// An entry an installer wrote: visible, with an icon, categories,
    /// localized keys, comments and an action.
    const INSTALLED: &str = "# Installed by the app's installer\n\
        [Desktop Entry]\n\
        Type=Application\n\
        Name=B\n\
        Name[zh_CN]=乙\n\
        Comment[de]=Ein B\n\
        Exec=b %u\n\
        Icon=com.a.b\n\
        Categories=Utility;\n\
        MimeType=x-scheme-handler/b;\n\
        StartupWMClass=com.a.b\n\
        # Keep in sync with the action below\n\
        Actions=new;\n\
        \n\
        [Desktop Action new]\n\
        Name=New\n\
        Exec=b --new\n";

    #[test]
    fn an_installed_entry_that_opens_the_types_is_left_as_it_is() {
        assert_eq!(
            plan_for(Some(INSTALLED), &types(&["b"], &[])),
            Plan::Current
        );
        // Schemes and types compare without case.
        assert_eq!(
            plan_for(Some(INSTALLED), &types(&["B"], &[])),
            Plan::Current
        );
        let absolute = INSTALLED.replace("Exec=b %u", "Exec=\"/opt/b/b\" %u");
        assert_eq!(
            plan_for(Some(&absolute), &types(&["b"], &[])),
            Plan::Current
        );
    }

    #[test]
    fn missing_types_are_added_to_an_installed_entry() {
        let plan = plan_for(Some(INSTALLED), &types(&["b", "bb"], &["video/mp4"]));
        let expected = INSTALLED.replace(
            "MimeType=x-scheme-handler/b;\n",
            "MimeType=x-scheme-handler/b;x-scheme-handler/bb;video/mp4;\n",
        );
        assert_eq!(plan, Plan::Write(expected));
        // Without a `MimeType`, one is added after the group's last key,
        // and a URL field code to an `Exec` without one: only the last
        // `Exec`, which readers take, and not the action's.
        let bare = INSTALLED
            .replace("MimeType=x-scheme-handler/b;\n", "")
            .replace("Exec=b %u\n", "Exec=old\nExec=b --x\n");
        let expected = INSTALLED
            .replace("MimeType=x-scheme-handler/b;\n", "")
            .replace("Exec=b %u\n", "Exec=old\nExec=b --x %u\n")
            .replace(
                "Actions=new;\n",
                "Actions=new;\nMimeType=x-scheme-handler/b;\n",
            );
        assert_eq!(
            plan_for(Some(&bare), &types(&["b"], &[])),
            Plan::Write(expected)
        );
        // A list without its last `;`, and Windows line breaks, are kept.
        let crlf = "[Desktop Entry]\r\nExec=b\r\nMimeType=text/plain\r\nName=B";
        assert_eq!(
            plan_for(Some(crlf), &types(&["b"], &[])),
            Plan::Write(
                "[Desktop Entry]\r\nExec=b %u\r\nMimeType=text/plain;x-scheme-handler/b;\r\nName=B"
                    .to_owned()
            )
        );
        let unterminated = "[Desktop Entry]\nExec=b %u";
        assert_eq!(
            plan_for(Some(unterminated), &types(&["b"], &[])),
            Plan::Write("[Desktop Entry]\nExec=b %u\nMimeType=x-scheme-handler/b;\n".to_owned())
        );
    }

    #[test]
    fn an_entry_of_another_executable_is_left_alone() {
        let types = types(&["b", "bb"], &[]);
        for exec in [
            "Exec=/elsewhere/b %u",
            "Exec=c",
            "Exec=./b",
            "Exec=\"/opt/b/b\"-x",
        ] {
            let text = INSTALLED.replace("Exec=b %u", exec);
            assert_eq!(plan_for(Some(&text), &types), Plan::Foreign, "{exec}");
        }
        // Without an `Exec` it starts nothing of this executable's.
        let text = INSTALLED.replace("Exec=b %u\n", "");
        assert_eq!(plan_for(Some(&text), &types), Plan::Foreign);
    }

    #[test]
    fn exec_hands_urls_with_a_url_field_code() {
        assert_eq!(with_url_code("b %u", "%u"), None);
        assert_eq!(with_url_code("b --x %U", "%u"), None);
        assert_eq!(with_url_code("b", "%u").as_deref(), Some("b %u"));
        assert_eq!(with_url_code("b --x", "%U").as_deref(), Some("b --x %U"));
        // A file field code becomes the URL one of the same count.
        assert_eq!(with_url_code("b %f", "%U").as_deref(), Some("b %u"));
        assert_eq!(with_url_code("b %F --x", "%u").as_deref(), Some("b %U --x"));
        // Only arguments of their own, outside quotes, are field codes.
        assert_eq!(
            with_url_code("\"/a %u\" \"%U\" x%u %%u", "%u").as_deref(),
            Some("\"/a %u\" \"%U\" x%u %%u %u")
        );
        assert_eq!(
            with_url_code("\"/a \\\" %u\" %F", "%u").as_deref(),
            Some("\"/a \\\" %u\" %U")
        );
    }

    #[test]
    fn programs_resolve_as_the_desktop_starts_them() {
        assert_eq!(resolve("/opt/b/b"), Some(PathBuf::from("/opt/b/b")));
        assert_eq!(resolve("./b"), None);
        assert_eq!(resolve(""), None);
        assert_eq!(resolve("nsh-no-such-program-on-the-path"), None);
        // Even if PATH contains a regular file, an empty program name must not
        // match `file.join("") == file`.
        let file = std::env::temp_dir().join(format!("nsh-links-pathfile-{}", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(resolve_in("", Some(file.as_os_str())), None);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_system_entry_that_opens_the_types_needs_no_user_entry() {
        let one = types(&["b"], &[]);
        // Complete system entry and no user entry: nothing is written, and
        // generating NSH's own entry or probing icons is skipped.
        let planned = plan(
            None,
            Some(INSTALLED),
            "com.a.b",
            &one,
            classify_test_program,
            OwnEntry {
                build: |_: Option<&str>| {
                    panic!("ours should not be built when a system entry is current")
                },
                adjacent_icon: || panic!("adjacent_icon should not run"),
                has_theme_icon: || panic!("has_theme_icon should not run"),
                development: false,
            },
        );
        assert_eq!(planned, Plan::Current);
        assert_eq!(
            plan_with_system(None, Some(INSTALLED), &types(&["B"], &[])),
            Plan::Current
        );

        // A stale NSH-generated user entry (marked or legacy unmarked) is
        // removed so it no longer shadows the complete system entry.
        let generated = entry("com.a.b", "B", Path::new("/old/b"), &[], &one, None);
        assert_eq!(
            plan_with_system(Some(&generated), Some(INSTALLED), &one),
            Plan::Remove { set_defaults: true }
        );
        let unmarked = "[Desktop Entry]\nType=Application\nName=B\nExec=\"/old/b\" %u\n\
                        StartupWMClass=com.a.b\nTerminal=false\nNoDisplay=true\n\
                        MimeType=x-scheme-handler/b;\n";
        assert_eq!(
            plan_with_system(Some(unmarked), Some(INSTALLED), &one),
            Plan::Remove { set_defaults: true }
        );

        // A user-authored entry in $XDG_DATA_HOME is never removed even when
        // a complete system entry exists.
        let user_custom = INSTALLED.replace("Name=B\n", "Name=My B\n");
        assert_eq!(
            plan_with_system(Some(&user_custom), Some(INSTALLED), &one),
            Plan::Current
        );
        let user_other = INSTALLED.replace("Exec=b %u", "Exec=/elsewhere/b %u");
        assert_eq!(
            plan_with_system(Some(&user_other), Some(INSTALLED), &one),
            Plan::Foreign
        );

        // A system entry missing a scheme or URL field code is merged into a
        // user override marked X-NSH-Generated=true in [Desktop Entry], keeping
        // all system metadata (Icon, Categories, localized keys, actions) and
        // remaining removable once the system entry catches up.
        let two = types(&["b", "bb"], &[]);
        let expected_two = INSTALLED
            .replace(
                "MimeType=x-scheme-handler/b;\n",
                "MimeType=x-scheme-handler/b;x-scheme-handler/bb;\n",
            )
            .replace("Actions=new;\n", "Actions=new;\nX-NSH-Generated=true\n");
        let Plan::Write(written_two) = plan(
            None,
            Some(INSTALLED),
            "com.a.b",
            &two,
            classify_test_program,
            OwnEntry {
                build: |_: Option<&str>| {
                    panic!("ours should not be built when deriving from a system entry")
                },
                adjacent_icon: || panic!("adjacent_icon should not run"),
                has_theme_icon: || panic!("has_theme_icon should not run"),
                development: false,
            },
        ) else {
            panic!("expected Plan::Write when system entry lacks a scheme");
        };
        assert_eq!(written_two, expected_two);
        assert!(written_by_nsh(&written_two, "com.a.b"));
        // Second launch with the same incomplete system entry is a no-op.
        assert_eq!(
            plan_with_system(Some(&written_two), Some(INSTALLED), &two),
            Plan::Current
        );
        // Once the system entry includes all schemes, the derived override is removed.
        let updated_system = INSTALLED.replace(
            "MimeType=x-scheme-handler/b;\n",
            "MimeType=x-scheme-handler/b;x-scheme-handler/bb;\n",
        );
        assert_eq!(
            plan_with_system(Some(&written_two), Some(&updated_system), &two),
            Plan::Remove { set_defaults: true }
        );

        let no_url_code = INSTALLED.replace("Exec=b %u\n", "Exec=b\n");
        let expected_url =
            INSTALLED.replace("Actions=new;\n", "Actions=new;\nX-NSH-Generated=true\n");
        assert_eq!(
            plan_with_system(None, Some(&no_url_code), &one),
            Plan::Write(expected_url)
        );

        // `mark_generated` updates an existing X-NSH-Generated value and handles
        // entries without a trailing newline.
        assert_eq!(
            mark_generated("[Desktop Entry]\nExec=b %u\nX-NSH-Generated=false\n"),
            "[Desktop Entry]\nExec=b %u\nX-NSH-Generated=true\n"
        );
        assert_eq!(
            mark_generated("[Desktop Entry]\nExec=b %u"),
            "[Desktop Entry]\nExec=b %u\nX-NSH-Generated=true\n"
        );

        // A system entry for another copy of the app:
        // - with no user entry, always Foreign;
        // - with an NSH-generated user entry, remove it only when the system
        //   entry's program exists and it already opens all required types;
        //   otherwise keep and update NSH's own entry as on `main`.
        let ours_one = entry("com.a.b", "B", Path::new("/opt/b/b"), &[], &one, None);
        let ours_two = entry("com.a.b", "B", Path::new("/opt/b/b"), &[], &two, None);
        let other_system = INSTALLED.replace("Exec=b %u", "Exec=/usr/lib/com.a.b/B %u");
        assert_eq!(
            plan_with_system(None, Some(&other_system), &one),
            Plan::Foreign
        );
        assert_eq!(
            plan_with_system(Some(&generated), Some(&other_system), &one),
            Plan::Remove {
                set_defaults: false
            }
        );

        // Older system package missing a new scheme (`bb`), or lacking `%u`:
        // cannot take over, so an existing NSH user entry is kept & updated.
        assert_eq!(
            plan_with_system(None, Some(&other_system), &two),
            Plan::Foreign
        );
        assert_eq!(
            plan_with_system(Some(&generated), Some(&other_system), &two),
            Plan::Write(ours_two.clone())
        );
        assert_eq!(
            plan_with_system(Some(&ours_two), Some(&other_system), &two),
            Plan::Current
        );
        let other_no_url =
            other_system.replace("Exec=/usr/lib/com.a.b/B %u\n", "Exec=/usr/lib/com.a.b/B\n");
        assert_eq!(
            plan_with_system(None, Some(&other_no_url), &one),
            Plan::Foreign
        );
        assert_eq!(
            plan_with_system(Some(&generated), Some(&other_no_url), &one),
            Plan::Write(ours_one.clone())
        );

        // System entry whose program (or TryExec) no longer exists: cannot take
        // over, so an existing NSH user entry is kept & updated.
        let gone_system = INSTALLED.replace("Exec=b %u", "Exec=/gone/b %u");
        assert_eq!(
            plan_with_system(None, Some(&gone_system), &one),
            Plan::Foreign
        );
        assert_eq!(
            plan_with_system(Some(&generated), Some(&gone_system), &one),
            Plan::Write(ours_one.clone())
        );
        assert_eq!(
            plan_with_system(Some(&ours_one), Some(&gone_system), &one),
            Plan::Current
        );
        let gone_try_exec =
            other_system.replace("Type=Application\n", "Type=Application\nTryExec=/gone/b\n");
        assert_eq!(
            plan_with_system(None, Some(&gone_try_exec), &one),
            Plan::Foreign
        );
        assert_eq!(
            plan_with_system(Some(&generated), Some(&gone_try_exec), &one),
            Plan::Write(ours_one.clone())
        );

        // Empty TryExec= is treated as unset (per Desktop Entry spec / GLib).
        let empty_try_exec =
            other_system.replace("Type=Application\n", "Type=Application\nTryExec=\n");
        assert_eq!(
            plan_with_system(Some(&generated), Some(&empty_try_exec), &one),
            Plan::Remove {
                set_defaults: false
            }
        );

        // When a foreign system entry lacks a scheme (`two`), TryExec is not
        // probed at all (pure-memory merge check runs first) and Exec is
        // classified only once.
        let other_with_try_exec = other_system.replace(
            "Type=Application\n",
            "Type=Application\nTryExec=/usr/bin/b\n",
        );
        let exec_calls = std::cell::Cell::new(0usize);
        assert_eq!(
            plan(
                Some(&generated),
                Some(&other_with_try_exec),
                "com.a.b",
                &two,
                |program| {
                    if program == "/usr/bin/b" {
                        panic!("TryExec should not be probed when merge already fails");
                    }
                    exec_calls.set(exec_calls.get() + 1);
                    classify_test_program(program)
                },
                OwnEntry {
                    build: |icon: Option<&str>| {
                        entry("com.a.b", "B", Path::new("/opt/b/b"), &[], &two, icon)
                    },
                    adjacent_icon: || None,
                    has_theme_icon: || false,
                    development: false,
                },
            ),
            Plan::Write(ours_two)
        );
        assert_eq!(exec_calls.get(), 1);

        // A system entry starting this executable whose TryExec is missing is
        // ignored by the desktop, so NSH falls through to its own entry.
        let this_gone_try_exec =
            INSTALLED.replace("Type=Application\n", "Type=Application\nTryExec=/gone/b\n");
        assert_eq!(
            plan_with_system(None, Some(&this_gone_try_exec), &one),
            Plan::Write(ours_one.clone())
        );

        // A Hidden=true system entry (in [Desktop Entry]) is treated as deleted.
        let hidden_system =
            INSTALLED.replace("Type=Application\n", "Type=Application\nHidden=true\n");
        assert_eq!(
            plan_with_system(None, Some(&hidden_system), &one),
            Plan::Write(ours_one)
        );
    }

    #[test]
    fn steady_state_starts_do_not_probe_xdg_icon_directories() {
        let one = types(&["b"], &[]);
        let build =
            |icon: Option<&str>| entry("com.a.b", "B", Path::new("/opt/b/b"), &[], &one, icon);
        let without_icon = build(None);
        let with_theme = build(Some("com.a.b"));
        let with_adjacent = build(Some("/opt/b/com.a.b.png"));

        // Steady-state start with no icon: never probes XDG icon directories.
        assert_eq!(
            plan(
                Some(&without_icon),
                None,
                "com.a.b",
                &one,
                classify_test_program,
                OwnEntry {
                    build,
                    adjacent_icon: || None,
                    has_theme_icon: || panic!("must not walk hicolor on steady-state start"),
                    development: false,
                },
            ),
            Plan::Current
        );

        // Steady-state start with theme Icon=<app_id>: never probes XDG icon directories.
        assert_eq!(
            plan(
                Some(&with_theme),
                None,
                "com.a.b",
                &one,
                classify_test_program,
                OwnEntry {
                    build,
                    adjacent_icon: || None,
                    has_theme_icon: || panic!("must not walk hicolor on steady-state start"),
                    development: false,
                },
            ),
            Plan::Current
        );

        // Adjacent portable PNG found in 1 stat: never probes XDG icon directories,
        // and upgrades a previous theme-icon entry to the adjacent PNG.
        assert_eq!(
            plan(
                Some(&with_adjacent),
                None,
                "com.a.b",
                &one,
                classify_test_program,
                OwnEntry {
                    build,
                    adjacent_icon: || Some("/opt/b/com.a.b.png".to_owned()),
                    has_theme_icon: || panic!("must not walk hicolor when adjacent PNG exists"),
                    development: false,
                },
            ),
            Plan::Current
        );
        assert_eq!(
            plan(
                Some(&with_theme),
                None,
                "com.a.b",
                &one,
                classify_test_program,
                OwnEntry {
                    build,
                    adjacent_icon: || Some("/opt/b/com.a.b.png".to_owned()),
                    has_theme_icon: || panic!("must not walk hicolor when adjacent PNG exists"),
                    development: false,
                },
            ),
            Plan::Write(with_adjacent.clone())
        );

        // When a previously adjacent PNG disappears (stale path in current),
        // the entry must be rewritten and XDG icon lookup runs once.
        assert_eq!(
            plan(
                Some(&with_adjacent),
                None,
                "com.a.b",
                &one,
                classify_test_program,
                OwnEntry {
                    build,
                    adjacent_icon: || None,
                    has_theme_icon: || true,
                    development: false,
                },
            ),
            Plan::Write(with_theme.clone())
        );

        // First launch (missing current) probes XDG icon directories once.
        assert_eq!(
            plan(
                None,
                None,
                "com.a.b",
                &one,
                classify_test_program,
                OwnEntry {
                    build,
                    adjacent_icon: || None,
                    has_theme_icon: || true,
                    development: false,
                },
            ),
            Plan::Write(with_theme)
        );

        // Development runs never probe either adjacent or theme icons.
        assert_eq!(
            plan(
                None,
                None,
                "com.a.b",
                &one,
                classify_test_program,
                OwnEntry {
                    build,
                    adjacent_icon: || panic!("development run must not probe adjacent icon"),
                    has_theme_icon: || panic!("development run must not probe theme icon"),
                    development: true,
                },
            ),
            Plan::Write(without_icon)
        );
    }

    #[test]
    fn invalid_app_ids_are_refused() {
        for good in ["com.example.demo", "a", "org.example.my-app_1"] {
            assert!(valid_app_id(good), "{good:?}");
        }
        let root = std::env::temp_dir().join(format!("nsh-links-id-{}", std::process::id()));
        let env = DesktopEnv {
            user_data_dir: &root,
            system_dirs: &[],
            path: None,
            mounted: None,
        };
        let one = types(&["b"], &[]);
        for bad in [
            "", ".hidden", "-flag", "../evil", "a/b", "a\\b", "a\nb", "a\0b",
        ] {
            assert!(!valid_app_id(bad), "{bad:?}");
            assert_eq!(
                plan_in(bad, "B", &one, Path::new("/opt/b/b"), &[], false, &env),
                None,
                "{bad:?}"
            );
        }
    }

    #[test]
    fn system_entry_follows_xdg_directory_precedence() {
        let root = std::env::temp_dir().join(format!("nsh-links-sysdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let user_data = root.join("home/.local/share");
        let user_alias = root.join("home/share-link");
        let first = root.join("usr/local/share");
        let second = root.join("usr/share");
        std::fs::create_dir_all(user_data.join("applications")).unwrap();
        std::fs::create_dir_all(first.join("applications")).unwrap();
        std::fs::create_dir_all(second.join("applications")).unwrap();
        std::os::unix::fs::symlink(&user_data, &user_alias).unwrap();

        let file = "com.a.b.desktop";
        std::fs::write(user_data.join("applications").join(file), "user").unwrap();
        std::fs::write(second.join("applications").join(file), "second").unwrap();

        // User data dir (both direct path and symlink) and relative dirs are skipped.
        let dirs = vec![
            PathBuf::from("relative/share"),
            user_data.clone(),
            user_alias,
            first.clone(),
            second.clone(),
        ];
        assert_eq!(
            system_entry(&user_data, &dirs, file).as_deref(),
            Some("second")
        );

        // Higher-priority system dir wins over lower-priority dir.
        std::fs::write(first.join("applications").join(file), "first").unwrap();
        assert_eq!(
            system_entry(&user_data, &dirs, file).as_deref(),
            Some("first")
        );

        // A Hidden=true entry in the higher-priority dir hides lower-priority dirs.
        std::fs::write(
            first.join("applications").join(file),
            "[Desktop Entry]\nType=Application\nHidden=true\n",
        )
        .unwrap();
        assert_eq!(system_entry(&user_data, &dirs, file), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn icons_resolve_adjacent_file_then_xdg_theme_name() {
        let root = std::env::temp_dir().join(format!("nsh-links-icon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe_dir = root.join("opt/app");
        let exe = exe_dir.join("Demo");
        let user_data = root.join("home/.local/share");
        let sys_share = root.join("usr/share");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&sys_share).unwrap();
        std::fs::write(&exe, b"").unwrap();

        let sys_dirs = vec![sys_share.clone()];
        // No icon anywhere.
        assert_eq!(adjacent_icon(&exe, "com.a.b"), None);
        assert!(!has_theme_icon("com.a.b", &user_data, &sys_dirs));
        // Invalid app ids are ignored.
        assert_eq!(adjacent_icon(&exe, ""), None);
        assert!(!has_theme_icon("../b", &user_data, &sys_dirs));

        // Relative XDG data dirs are invalid per spec and must be ignored.
        let rel_dirs = vec![PathBuf::from("."), PathBuf::from("relative/share")];
        assert!(!has_theme_icon(
            "com.a.b",
            Path::new("relative/home"),
            &rel_dirs
        ));

        // System hicolor 256x256 PNG fast path.
        let hicolor = sys_share.join("icons/hicolor");
        let hicolor_256 = hicolor.join("256x256/apps");
        std::fs::create_dir_all(&hicolor_256).unwrap();
        std::fs::write(hicolor.join("index.theme"), b"[Icon Theme]\n").unwrap();
        let sys_png = hicolor_256.join("com.a.b.png");
        std::fs::write(&sys_png, b"png").unwrap();
        assert!(has_theme_icon("com.a.b", &user_data, &sys_dirs));

        // Adjacent portable PNG is found directly.
        let adjacent = exe_dir.join("com.a.b.png");
        std::fs::write(&adjacent, b"png").unwrap();
        assert_eq!(adjacent_icon(&exe, "com.a.b").as_deref(), adjacent.to_str());
        std::fs::remove_file(&adjacent).unwrap();
        std::fs::remove_file(&sys_png).unwrap();

        // Scalable SVG fast path in hicolor.
        let scalable = hicolor.join("scalable/apps");
        std::fs::create_dir_all(&scalable).unwrap();
        let svg = scalable.join("com.a.b.svg");
        std::fs::write(&svg, b"<svg/>").unwrap();
        assert!(has_theme_icon("com.a.b", &user_data, &sys_dirs));
        std::fs::remove_file(&svg).unwrap();

        // Other hicolor size directory (read_dir fallback) in user data dir.
        let user_hicolor = user_data.join("icons/hicolor/128x128/apps");
        std::fs::create_dir_all(&user_hicolor).unwrap();
        let user_png = user_hicolor.join("com.a.b.png");
        std::fs::write(&user_png, b"png").unwrap();
        assert!(has_theme_icon("com.a.b", &user_data, &sys_dirs));
        std::fs::remove_file(&user_png).unwrap();

        // Top-level icons/ and pixmaps/ fallbacks.
        let top_icon = sys_share.join("icons/com.a.b.png");
        std::fs::write(&top_icon, b"png").unwrap();
        assert!(has_theme_icon("com.a.b", &user_data, &sys_dirs));
        std::fs::remove_file(&top_icon).unwrap();

        let pixmaps = sys_share.join("pixmaps");
        std::fs::create_dir_all(&pixmaps).unwrap();
        std::fs::write(pixmaps.join("com.a.b.xpm"), b"xpm").unwrap();
        assert!(has_theme_icon("com.a.b", &user_data, &sys_dirs));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_appimages_entry_outlives_its_mount() {
        let root = std::env::temp_dir().join(format!("nsh-links-image-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mount = root.join(".mount_Demo");
        let mounted = mount.join("usr/lib/com.a.b/Demo");
        let image = root.join("Demo.AppImage");
        let user_data = root.join("share");
        std::fs::create_dir_all(mounted.parent().unwrap()).unwrap();
        std::fs::write(&mounted, b"").unwrap();
        std::fs::write(&image, b"").unwrap();
        std::fs::write(mounted.with_file_name("com.a.b.png"), b"png").unwrap();
        let types = types(&["b"], &[]);
        let env = DesktopEnv {
            user_data_dir: &user_data,
            system_dirs: &[],
            path: None,
            mounted: Some(&mounted),
        };
        let plan = || plan_in("com.a.b", "Demo", &types, &image, &[], false, &env);
        let text = entry("com.a.b", "Demo", &image, &[], &types, Some("com.a.b"));
        assert!(!text.contains(".mount_"), "{text}");
        assert_eq!(plan(), Some(Plan::Write(text.clone())));
        let kept = user_data.join("icons/hicolor/256x256/apps/com.a.b.png");
        assert_eq!(std::fs::read(&kept).unwrap(), b"png");

        // Started again, from another mount.
        let apps = user_data.join("applications");
        write_atomically(&apps, &apps.join("com.a.b.desktop"), &text).unwrap();
        assert_eq!(plan(), Some(Plan::Current));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn plan_in_handles_fhs_package_layout_and_development_runs() {
        let root = std::env::temp_dir().join(format!("nsh-links-plan-in-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let lib = root.join("usr/lib/com.example.demo");
        let bin = root.join("usr/bin");
        let sys_share = root.join("usr/share");
        let sys_apps = sys_share.join("applications");
        let sys_icons = sys_share.join("icons/hicolor/256x256/apps");
        let user_data = root.join("home/.local/share");
        let user_apps = user_data.join("applications");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&sys_apps).unwrap();
        std::fs::create_dir_all(&sys_icons).unwrap();
        std::fs::create_dir_all(&user_apps).unwrap();

        let exe = lib.join("Demo");
        std::fs::write(&exe, b"bin").unwrap();
        std::os::unix::fs::symlink("../lib/com.example.demo/Demo", bin.join("Demo")).unwrap();
        std::fs::write(sys_icons.join("com.example.demo.png"), b"png").unwrap();
        std::fs::write(
            sys_apps.join("com.example.demo.desktop"),
            "[Desktop Entry]\nType=Application\nName=Demo\nExec=Demo %u\n\
             Icon=com.example.demo\nStartupWMClass=com.example.demo\n\
             Terminal=false\nCategories=Utility;\nMimeType=x-scheme-handler/demo;\n",
        )
        .unwrap();

        let sys_dirs = vec![sys_share];
        let path_env = std::env::join_paths([&bin]).unwrap();
        let env = DesktopEnv {
            user_data_dir: &user_data,
            system_dirs: &sys_dirs,
            path: Some(path_env.as_os_str()),
            mounted: None,
        };
        let one = types(&["demo"], &[]);

        // Installed FHS package: no user entry needed.
        assert_eq!(
            plan_in("com.example.demo", "Demo", &one, &exe, &[], false, &env),
            Some(Plan::Current)
        );

        // Stale X-NSH-Generated user entry is marked for removal.
        let user_entry = user_apps.join("com.example.demo.desktop");
        std::fs::write(
            &user_entry,
            entry("com.example.demo", "Demo", &exe, &[], &one, None),
        )
        .unwrap();
        assert_eq!(
            plan_in("com.example.demo", "Demo", &one, &exe, &[], false, &env),
            Some(Plan::Remove { set_defaults: true })
        );

        // A moved portable copy (`b-1.1`) running alongside an installed
        // system package removes the stale NSH-generated entry of `b-1.0`
        // without changing default handlers so the system entry shows through.
        let portable_new = root.join("home/b-1.1/Demo");
        std::fs::create_dir_all(portable_new.parent().unwrap()).unwrap();
        std::fs::write(&portable_new, b"portable").unwrap();
        std::fs::write(
            &user_entry,
            entry(
                "com.example.demo",
                "Demo",
                &root.join("home/b-1.0/Demo"),
                &[],
                &one,
                None,
            ),
        )
        .unwrap();
        assert_eq!(
            plan_in(
                "com.example.demo",
                "Demo",
                &one,
                &portable_new,
                &[],
                false,
                &env
            ),
            Some(Plan::Remove {
                set_defaults: false
            })
        );

        // When the system package lacks a new scheme (`demo2`), the portable
        // copy keeps and updates its own NSH user entry so `demo2` works.
        let two = types(&["demo", "demo2"], &[]);
        let Some(Plan::Write(portable_updated)) = plan_in(
            "com.example.demo",
            "Demo",
            &two,
            &portable_new,
            &[],
            false,
            &env,
        ) else {
            panic!("expected Plan::Write when foreign system entry lacks demo2");
        };
        assert!(
            portable_updated.contains("MimeType=x-scheme-handler/demo;x-scheme-handler/demo2;\n"),
            "{portable_updated}"
        );
        assert!(
            portable_updated.contains(&portable_new.to_string_lossy().into_owned()),
            "{portable_updated}"
        );

        // When the system package's binary is gone (dangling symlink), the
        // portable copy keeps and updates its own NSH user entry.
        std::fs::remove_file(&exe).unwrap();
        let Some(Plan::Write(portable_when_sys_gone)) = plan_in(
            "com.example.demo",
            "Demo",
            &one,
            &portable_new,
            &[],
            false,
            &env,
        ) else {
            panic!("expected Plan::Write when foreign system binary is gone");
        };
        assert!(
            portable_when_sys_gone.contains(&portable_new.to_string_lossy().into_owned()),
            "{portable_when_sys_gone}"
        );
        std::fs::remove_file(&user_entry).unwrap();
        // With no user entry, a foreign system entry still stays Foreign.
        assert_eq!(
            plan_in(
                "com.example.demo",
                "Demo",
                &one,
                &portable_new,
                &[],
                false,
                &env
            ),
            Some(Plan::Foreign)
        );
        std::fs::write(&exe, b"bin").unwrap();

        // Missing scheme in system entry: user override preserves system
        // metadata (Icon, Categories) and marks X-NSH-Generated=true.
        let Some(Plan::Write(written)) =
            plan_in("com.example.demo", "Demo", &two, &exe, &[], false, &env)
        else {
            panic!("expected Plan::Write when system entry lacks a scheme");
        };
        assert!(written.contains("Icon=com.example.demo\n"), "{written}");
        assert!(written.contains("Categories=Utility;\n"), "{written}");
        assert!(written.contains("X-NSH-Generated=true\n"), "{written}");
        assert!(
            written.contains("MimeType=x-scheme-handler/demo;x-scheme-handler/demo2;\n"),
            "{written}"
        );

        // Without any system desktop entry, NSH writes its own entry using the
        // XDG theme icon found in hicolor.
        let sys_desktop = sys_apps.join("com.example.demo.desktop");
        let saved_sys = std::fs::read_to_string(&sys_desktop).unwrap();
        std::fs::remove_file(&sys_desktop).unwrap();
        let Some(Plan::Write(standalone)) =
            plan_in("com.example.demo", "Demo", &one, &exe, &[], false, &env)
        else {
            panic!("expected Plan::Write when no system desktop entry exists");
        };
        assert!(
            standalone.contains("Icon=com.example.demo\n"),
            "{standalone}"
        );
        assert!(
            standalone.contains("X-NSH-Generated=true\n"),
            "{standalone}"
        );
        std::fs::write(&sys_desktop, saved_sys).unwrap();

        // A development run without dev_desktop_entry leaves the system entry alone.
        let dev_host = root.join("dev/nsh-linux-host");
        std::fs::create_dir_all(dev_host.parent().unwrap()).unwrap();
        std::fs::write(&dev_host, b"host").unwrap();
        let dev_args = ["--app-id".to_owned(), "com.example.demo".to_owned()];
        assert_eq!(
            plan_in(
                "com.example.demo",
                "Demo",
                &one,
                &dev_host,
                &dev_args,
                true,
                &env
            ),
            Some(Plan::Foreign)
        );

        // `nsh run`'s own X-NSH-Development entry merges schemes while running.
        std::fs::write(
            &user_entry,
            format!(
                "[Desktop Entry]\nType=Application\nName=com.example.demo\n\
                 Exec={}\nStartupWMClass=com.example.demo\nTerminal=false\n\
                 NoDisplay=true\nX-NSH-Development=true\n",
                exec_arg(&dev_host.to_string_lossy())
            ),
        )
        .unwrap();
        let Some(Plan::Write(dev_written)) = plan_in(
            "com.example.demo",
            "Demo",
            &one,
            &dev_host,
            &dev_args,
            true,
            &env,
        ) else {
            panic!("expected Plan::Write for nsh run's development entry");
        };
        assert!(
            dev_written.contains("X-NSH-Development=true\n"),
            "{dev_written}"
        );
        assert!(
            dev_written.contains("MimeType=x-scheme-handler/demo;\n"),
            "{dev_written}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    const REGISTER_REPRO_DONE: &str = "register_fhs_worker: ok";

    /// End-to-end check of `register` in an isolated XDG environment matching
    /// `nsh package --target linux --format deb|rpm` (`/usr/bin/<exe>` linked
    /// to the executable, `/usr/share/applications/<id>.desktop`, and icon in
    /// `/usr/share/icons/hicolor/256x256/apps/<id>.png`).
    #[test]
    fn register_preserves_installed_system_entry_end_to_end() {
        let root = std::env::temp_dir().join(format!("nsh-links-fhs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("usr/bin");
        let sys_share = root.join("usr/share");
        let sys_apps = sys_share.join("applications");
        let sys_icons = sys_share.join("icons/hicolor/256x256/apps");
        let user_data = root.join("home/.local/share");
        let user_config = root.join("home/.config");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&sys_apps).unwrap();
        std::fs::create_dir_all(&sys_icons).unwrap();
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::create_dir_all(&user_config).unwrap();

        let exe = std::env::current_exe().unwrap();
        std::os::unix::fs::symlink(&exe, bin.join("Demo")).unwrap();
        std::os::unix::fs::symlink(&exe, bin.join("Other")).unwrap();
        let sys_desktop = sys_apps.join("com.example.demo.desktop");
        std::fs::write(
            &sys_desktop,
            "[Desktop Entry]\nType=Application\nName=Demo\nExec=Demo %u\n\
             Icon=com.example.demo\nStartupWMClass=com.example.demo\n\
             Terminal=false\nCategories=Utility;\nMimeType=x-scheme-handler/demo;\n",
        )
        .unwrap();
        std::fs::write(sys_icons.join("com.example.demo.png"), b"png").unwrap();

        let mut path_entries = vec![bin];
        if let Some(existing) = std::env::var_os("PATH") {
            path_entries.extend(std::env::split_paths(&existing));
        }
        let path_env = std::env::join_paths(path_entries).unwrap();

        let output = std::process::Command::new(&exe)
            .args([
                "--exact",
                "links::tests::register_preserves_installed_system_entry_worker",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env_remove("NSH_APP_DIR")
            .env_remove("XDG_CURRENT_DESKTOP")
            .env_remove("DESKTOP_SESSION")
            .env_remove("KDE_FULL_SESSION")
            .env_remove("GNOME_DESKTOP_SESSION_ID")
            .env("HOME", root.join("home"))
            .env("XDG_DATA_HOME", &user_data)
            .env("XDG_DATA_DIRS", &sys_share)
            .env("XDG_CONFIG_HOME", &user_config)
            .env("PATH", &path_env)
            .env("NSH_TEST_LINKS_ROOT", &root)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.status.success() && log.contains(REGISTER_REPRO_DONE),
            "register_fhs_worker failed: {}\n{log}",
            output.status
        );
    }

    #[test]
    #[ignore = "worker for register_preserves_installed_system_entry_end_to_end"]
    fn register_preserves_installed_system_entry_worker() {
        let root = PathBuf::from(std::env::var_os("NSH_TEST_LINKS_ROOT").unwrap());
        let user_entry = root.join("home/.local/share/applications/com.example.demo.desktop");
        let sys_entry = root.join("usr/share/applications/com.example.demo.desktop");
        let mimeapps = root.join("home/.config/mimeapps.list");
        let find_demo = || {
            gio::AppInfo::all()
                .into_iter()
                .find(|info| info.id().as_deref() == Some("com.example.demo.desktop"))
        };

        // 1. Fresh system install with another app already handling the scheme:
        // must not shadow the system entry and must not steal the default.
        let other_app = root.join("usr/share/applications/com.example.other.desktop");
        std::fs::write(
            &other_app,
            "[Desktop Entry]\nType=Application\nName=Other\nExec=Other %u\n\
             MimeType=x-scheme-handler/demo;\n",
        )
        .unwrap();
        let existing_defaults =
            "[Default Applications]\nx-scheme-handler/demo=com.example.other.desktop\n";
        std::fs::write(&mimeapps, existing_defaults).unwrap();
        register("com.example.demo", "Demo", &["demo".to_owned()], &[]);
        assert!(
            !user_entry.exists(),
            "user entry shadowed installed system entry:\n{}",
            std::fs::read_to_string(&user_entry).unwrap_or_default()
        );
        assert_eq!(
            std::fs::read_to_string(&mimeapps).unwrap(),
            existing_defaults
        );
        let info = find_demo().unwrap();
        assert_eq!(
            info.icon().and_then(|icon| icon.to_string()).as_deref(),
            Some("com.example.demo")
        );

        // 2. Stale X-NSH-Generated user entry from an older version is removed.
        std::fs::create_dir_all(user_entry.parent().unwrap()).unwrap();
        std::fs::write(
            &user_entry,
            "[Desktop Entry]\nType=Application\nName=Demo\nExec=/old/Demo %u\n\
             TryExec=/old/Demo\nStartupWMClass=com.example.demo\nTerminal=false\n\
             MimeType=x-scheme-handler/demo;\nX-NSH-Generated=true\n",
        )
        .unwrap();
        register("com.example.demo", "Demo", &["demo".to_owned()], &[]);
        assert!(
            !user_entry.exists(),
            "stale X-NSH-Generated user entry was not removed"
        );
        let info = find_demo().unwrap();
        assert_eq!(
            info.icon().and_then(|icon| icon.to_string()).as_deref(),
            Some("com.example.demo")
        );

        // 3. System entry missing a scheme: user override preserves system
        // metadata (Icon, Categories) and marks X-NSH-Generated=true, then
        // removes itself once all schemes are covered by the system entry.
        register(
            "com.example.demo",
            "Demo",
            &["demo".to_owned(), "demo2".to_owned()],
            &[],
        );
        let written = std::fs::read_to_string(&user_entry).unwrap();
        assert!(written.contains("Icon=com.example.demo\n"), "{written}");
        assert!(written.contains("Categories=Utility;\n"), "{written}");
        assert!(written.contains("X-NSH-Generated=true\n"), "{written}");
        assert!(
            written.contains("MimeType=x-scheme-handler/demo;x-scheme-handler/demo2;\n"),
            "{written}"
        );
        register("com.example.demo", "Demo", &["demo".to_owned()], &[]);
        assert!(
            !user_entry.exists(),
            "derived X-NSH-Generated override was not removed once system entry matched"
        );

        // 4. Without a system desktop entry, NSH writes its own entry and
        // resolves Icon=com.example.demo from the XDG hicolor icon directory.
        let saved_sys = std::fs::read_to_string(&sys_entry).unwrap();
        std::fs::remove_file(&sys_entry).unwrap();
        register("com.example.demo", "Demo", &["demo".to_owned()], &[]);
        let standalone = std::fs::read_to_string(&user_entry).unwrap();
        assert!(
            standalone.contains("Icon=com.example.demo\n"),
            "{standalone}"
        );
        assert!(
            standalone.contains("X-NSH-Generated=true\n"),
            "{standalone}"
        );
        std::fs::write(&sys_entry, saved_sys).unwrap();

        // 5. A user-authored entry (not written by NSH) is kept when the
        // system entry already covers all schemes.
        let custom = "[Desktop Entry]\nType=Application\nName=Custom Demo\nExec=Demo %u\n\
                      Icon=custom-demo\nStartupWMClass=com.example.demo\nTerminal=false\n\
                      MimeType=x-scheme-handler/demo;\n";
        std::fs::write(&user_entry, custom).unwrap();
        register("com.example.demo", "Demo", &["demo".to_owned()], &[]);
        assert_eq!(std::fs::read_to_string(&user_entry).unwrap(), custom);

        // 6a. A stale NSH-generated user entry beside a foreign system entry
        // whose program exists and already opens all declared schemes is
        // removed without changing mimeapps.list.
        let foreign_bin = root.join("usr/bin/ForeignDemo");
        std::fs::write(&foreign_bin, b"#!/bin/sh\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&foreign_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(
            &sys_entry,
            "[Desktop Entry]\nType=Application\nName=Demo\nExec=ForeignDemo %u\n\
             Icon=com.example.demo\nStartupWMClass=com.example.demo\n\
             Terminal=false\nCategories=Utility;\nMimeType=x-scheme-handler/demo;\n",
        )
        .unwrap();
        let stale_user = "[Desktop Entry]\nType=Application\nName=Demo\nExec=/gone/Demo %u\n\
                          TryExec=/gone/Demo\nStartupWMClass=com.example.demo\nTerminal=false\n\
                          MimeType=x-scheme-handler/demo;\nX-NSH-Generated=true\n";
        std::fs::write(&user_entry, stale_user).unwrap();
        let before_mimeapps = std::fs::read_to_string(&mimeapps).unwrap();
        register("com.example.demo", "Demo", &["demo".to_owned()], &[]);
        assert!(
            !user_entry.exists(),
            "stale NSH-generated user entry beside complete foreign system entry was not removed"
        );
        assert_eq!(std::fs::read_to_string(&mimeapps).unwrap(), before_mimeapps);

        // 6b. When the foreign system entry lacks a declared scheme (`demo3`),
        // an existing NSH-generated user entry is kept and updated instead of
        // being removed so `demo3` still opens in this copy.
        std::fs::write(&user_entry, stale_user).unwrap();
        register(
            "com.example.demo",
            "Demo",
            &["demo".to_owned(), "demo3".to_owned()],
            &[],
        );
        let updated = std::fs::read_to_string(&user_entry).unwrap();
        assert!(!updated.contains("/gone/Demo"), "{updated}");
        assert!(
            updated.contains("MimeType=x-scheme-handler/demo;x-scheme-handler/demo3;\n"),
            "{updated}"
        );
        assert!(updated.contains("X-NSH-Generated=true\n"), "{updated}");

        println!("{REGISTER_REPRO_DONE}");
    }
}
