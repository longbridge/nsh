//! The VM the tests' apps run on: QuickJS, as built by the bundler, or
//! ts-lite with `NSH_TEST_VM=tsl` (feature `tsl`), which compiles the same
//! entry module: `NSH_TEST_VM=tsl cargo test -p nsh-engine --features tsl
//! --test engine`.

use nsh_bundler::{BundleError, BundleOptions};
use nsh_engine::Bundle;

#[cfg(feature = "tsl")]
thread_local! {
    /// The last app this thread bundled (tests delete its files).
    static LAST: std::cell::RefCell<Option<App>> = const { std::cell::RefCell::new(None) };
}

#[cfg(feature = "tsl")]
#[derive(Clone)]
struct App {
    /// Its entry module.
    entry: std::path::PathBuf,
    source: String,
    /// Its bundle's code.
    code: String,
    /// What the build was told of the app.
    info: nsh_core::platform::AppInfo,
}

/// Whether the tests' apps run on ts-lite.
pub(crate) fn ts_lite() -> bool {
    cfg!(feature = "tsl") && std::env::var_os("NSH_TEST_VM").is_some_and(|vm| vm == "tsl")
}

/// Skips a test of what only QuickJS's bundles have (chunks, bytecode, a
/// `Proxy`): `true` on ts-lite, whose apps are one compiled module.
pub(crate) fn quickjs_only() -> bool {
    let skip = ts_lite();
    if skip {
        eprintln!("skipped: about QuickJS's bundles");
    }
    skip
}

/// [`nsh_bundler::bundle`], for [`bytecode`] and [`source`].
pub(crate) fn bundle(options: &BundleOptions) -> Result<nsh_bundler::Bundle, BundleError> {
    let bundle = nsh_bundler::bundle(options)?;
    #[cfg(feature = "tsl")]
    LAST.set(Some(App {
        entry: kept(&options.entry),
        source: std::fs::read_to_string(&options.entry).unwrap(),
        code: bundle.code.clone(),
        info: {
            let mut info = nsh_core::platform::AppInfo::default();
            info.id = options.app.id.clone();
            info.name = options.app.name.clone();
            info.version = options.app.version.clone();
            info.build = options.app.build;
            info.development = options.development;
            info
        },
    }));
    Ok(bundle)
}

/// `entry` in a copy of its directory: tests delete theirs once the app is
/// bundled, and ts-lite reads the modules it imports and `nsh.json` when it
/// starts. The copy is named by what it holds, so that the same app has its
/// compiled code from the run before.
#[cfg(feature = "tsl")]
fn kept(entry: &std::path::Path) -> std::path::PathBuf {
    use std::hash::{Hash, Hasher};
    let dir = entry.parent().unwrap();
    let temporary = |root: std::path::PathBuf| dir.starts_with(root);
    if !temporary(std::env::temp_dir()) && !temporary(crate::temporary_root()) {
        return entry.to_owned();
    }
    let mut files = Vec::new();
    let mut dirs = vec![dir.to_owned()];
    while let Some(next) = dirs.pop() {
        for item in std::fs::read_dir(&next).unwrap().flatten() {
            let path = item.path();
            match item.file_type() {
                Ok(kind) if kind.is_dir() => dirs.push(path),
                Ok(kind) if kind.is_file() => files.push(path),
                _ => {}
            }
        }
    }
    files.sort();
    // (A directory of large files, or of the runtime's, is no app's alone.)
    let len = |path: &std::path::PathBuf| path.metadata().map_or(0, |m| m.len());
    if files.len() > 200 || files.iter().map(len).sum::<u64>() > 8 << 20 {
        return entry.to_owned();
    }
    let read: Vec<_> = files
        .iter()
        .map(|f| (f.strip_prefix(dir).unwrap(), std::fs::read(f).unwrap()))
        .collect();
    let mut hasher = std::hash::DefaultHasher::new();
    read.hash(&mut hasher);
    let copy = std::env::temp_dir()
        .join("nsh-engine-tests-tsl/apps")
        .join(format!("{:016x}", hasher.finish()));
    if !copy.is_dir() {
        // (Another test's process may write the same one.)
        let making = copy.with_extension(std::process::id().to_string());
        for (name, bytes) in &read {
            let to = making.join(name);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(to, bytes).unwrap();
        }
        if std::fs::rename(&making, &copy).is_err() {
            let _ = std::fs::remove_dir_all(&making);
        }
    }
    copy.join(entry.strip_prefix(dir).unwrap())
}

#[cfg(feature = "tsl")]
fn of_app(app: App) -> Bundle {
    // (What does not compile is logged only.)
    let _ = env_logger::builder().try_init();
    // (Compiled ahead, as the bundler builds for QuickJS.)
    let cache = std::env::temp_dir().join("nsh-engine-tests-tsl");
    let bundle = Bundle::ts_lite(app.entry.to_string_lossy().replace('\\', "/"), app.source)
        .with_code_cache(cache)
        .with_app_info(app.info);
    // (An app that does not compile fails when it starts.)
    let sets = [nsh_base::registry(), crate::test_ui::registry()];
    for sets in [&sets[..], &sets[..1], &[]] {
        let _ = bundle.compile(sets);
    }
    bundle
}

/// [`Bundle::bytecode`] of the app bundled last.
///
/// # Safety
///
/// As [`Bundle::bytecode`].
pub(crate) unsafe fn bytecode(bytes: Vec<u8>) -> Bundle {
    #[cfg(feature = "tsl")]
    if ts_lite()
        && let Some(app) = LAST.with_borrow(Clone::clone)
    {
        return of_app(app);
    }
    // SAFETY: the caller's promise.
    unsafe { Bundle::bytecode(bytes) }
}

/// [`Bundle::source`]: the app bundled last, when `code` is its bundle.
pub(crate) fn source(code: String) -> Bundle {
    #[cfg(feature = "tsl")]
    if ts_lite() {
        // (What does not compile is logged only.)
        let _ = env_logger::builder().try_init();
        let last = LAST.with_borrow(Clone::clone);
        return match last {
            Some(app) if app.code == code => of_app(app),
            _ => Bundle::ts_lite("app.tsx".to_owned(), code),
        };
    }
    Bundle::source(code)
}

/// [`source`], of `entry` bundled into `code` by another function of the
/// bundler than [`bundle`].
pub(crate) fn script(entry: &std::path::Path, code: String) -> Bundle {
    #[cfg(feature = "tsl")]
    if ts_lite() {
        return of_app(App {
            entry: kept(entry),
            source: std::fs::read_to_string(entry).unwrap(),
            code,
            info: Default::default(),
        });
    }
    #[cfg(not(feature = "tsl"))]
    let _ = entry;
    Bundle::source(code)
}

/// Waits until the app just started sent a batch (at most 5 s): compiling
/// it may take longer than a test waits for what an app does.
pub(crate) fn started<T>(rx: &crossbeam_channel::Receiver<T>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while rx.is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}
