//! Test files and the apps they open on ts-lite (`nsh test --vm tsl`).

use std::{
    collections::HashMap,
    fs::File,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, PoisonError},
};

use nsh_core::element::Registry;
use nsh_engine::Bundle;

use crate::run::Entry;

/// The app of entry module `entry`, what `kind` says, compiled against
/// `ui_sets`, which its engine serves (a test file: and against
/// [`crate::test_sets`]). What was compiled is kept in the directory of the
/// app, `app_dir`, for the engines that run it: in this process, and in the
/// others of the run. The modules in `coverage` count what of them runs
/// (`Bundle::with_coverage_sink`).
pub fn bundle(
    entry: &Path,
    kind: Entry,
    ui_sets: &[Registry],
    app_dir: &Path,
    coverage: Option<&Path>,
) -> Result<Bundle, String> {
    let cache = app_dir.join(".nsh/test/tsl");
    let path = dunce::canonicalize(entry).map_err(|e| format!("{}: {e}", entry.display()))?;
    let mut source =
        std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if kind == Entry::TestFile {
        // (Its engine reads the app's clock: `set_performance_now`.)
        source = source.replace(crate::run::PERFORMANCE, "");
    }
    let path = path.to_string_lossy().replace('\\', "/");
    let bundle = Bundle::ts_lite(path, source)
        .with_coverage_of(coverage)
        .with_code_cache(cache.clone());
    let compiled = once(entry, &cache, || match kind {
        Entry::App => bundle.compile(ui_sets),
        Entry::TestFile => {
            let mut sets = ui_sets.to_vec();
            sets.extend(crate::test_sets());
            bundle.compile(&sets)
        }
    });
    compiled.map(|()| bundle)
}

/// Runs `compile`, which keeps what it compiles of `entry` in `cache`, the
/// first time this process asks for it, while no other process does: test
/// files run side by side, and those opening the same app wait for the one
/// that compiles it.
fn once(
    entry: &Path,
    cache: &Path,
    compile: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    type Compiled = Arc<Mutex<Option<Result<(), String>>>>;
    static COMPILED: LazyLock<Mutex<HashMap<PathBuf, Compiled>>> = LazyLock::new(Mutex::default);

    let mut all = COMPILED.lock().unwrap_or_else(PoisonError::into_inner);
    let this = all.entry(entry.to_owned()).or_default().clone();
    drop(all);
    let mut compiled = this.lock().unwrap_or_else(PoisonError::into_inner);
    compiled
        .get_or_insert_with(|| {
            // (Without the lock, if it cannot be had, it only compiles what
            // another process does too.)
            let lock = std::fs::create_dir_all(cache)
                .and_then(|()| File::create(cache.join(".lock")))
                .and_then(|file| file.lock().map(|()| file));
            let compiled = compile();
            drop(lock);
            compiled
        })
        .clone()
}
