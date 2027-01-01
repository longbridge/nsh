//! Directories an earlier start of the app extracted a package's files to. The
//! app starts while they are still compared with the package's (`nsh-engine`'s
//! `package_assets.rs`); none of them runs as a program before that is known:
//! `process` asks [`changed`].

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
};

/// The directories being compared and those found changed. One that holds what
/// its package does is not here, as is one that is no package's.
static DIRECTORIES: Mutex<Vec<Arc<Directory>>> = Mutex::new(Vec::new());

struct Directory {
    path: PathBuf,
    found: Mutex<Found>,
    known: Condvar,
}

#[derive(Default)]
enum Found {
    #[default]
    Unknown,
    Same,
    Changed(Arc<Changed>),
}

/// A directory that does not hold what its package does.
#[derive(Debug)]
pub struct Changed {
    /// The package's paths in it, as [`key`] writes them; `None` when nothing
    /// is known of it.
    paths: Option<HashSet<String>>,
}

impl Changed {
    /// Whether the package may have the file `path` (relative, with `/`).
    pub fn may_have(&self, path: &str) -> bool {
        self.paths
            .as_ref()
            .is_none_or(|paths| paths.contains(&key(path)))
    }
}

/// `path` for comparing: a disk may ignore case, and all ignore `.` and `//`.
fn key(path: &str) -> String {
    let parts: Vec<_> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    parts.join("/").to_lowercase()
}

/// A comparison under way. Dropped without a result, its directory counts as
/// changed.
#[must_use]
pub struct Comparison(Arc<Directory>);

/// The files in `dir` are being compared from now on. `dir` is one that
/// `asset:/` URLs are looked up in.
pub fn compare(dir: &Path) -> Comparison {
    let directory = Arc::new(Directory {
        path: dir.to_owned(),
        found: Mutex::default(),
        known: Condvar::new(),
    });
    let mut directories = lock(&DIRECTORIES);
    directories.retain(|other| other.path != dir);
    directories.push(directory.clone());
    Comparison(directory)
}

impl Comparison {
    /// The directory holds what its package does.
    pub fn same(self) {
        lock(&DIRECTORIES).retain(|other| !Arc::ptr_eq(other, &self.0));
        self.found(Found::Same);
    }

    /// It does not. `paths` are those the package has in it (with `/`).
    pub fn changed(self, paths: impl IntoIterator<Item = String>) {
        let paths = paths.into_iter().map(|path| key(&path)).collect();
        self.found(Found::Changed(Arc::new(Changed { paths: Some(paths) })));
    }

    fn found(&self, found: Found) {
        *lock(&self.0.found) = found;
        self.0.known.notify_all();
    }
}

impl Drop for Comparison {
    fn drop(&mut self) {
        let unknown = matches!(*lock(&self.0.found), Found::Unknown);
        if unknown {
            self.found(Found::Changed(Arc::new(Changed { paths: None })));
        }
    }
}

/// The files in `dir` were just written: nothing found before is of them.
pub fn written(dir: &Path) {
    lock(&DIRECTORIES).retain(|other| other.path != dir);
}

/// What was found of `dir`, unless it holds what its package does or is no
/// package's. Waits while it is being compared.
pub fn changed(dir: &Path) -> Option<Arc<Changed>> {
    let directories = lock(&DIRECTORIES).clone();
    // By another path too, as a host may have resolved its links.
    let resolved = std::cell::LazyCell::new(|| crate::access::canonicalize(dir).ok());
    directories
        .iter()
        .filter(|other| {
            other.path == dir
                || resolved.is_some() && crate::access::canonicalize(&other.path).ok() == *resolved
        })
        .find_map(|other| other.wait())
}

/// Whether a directory is being compared.
pub fn comparing() -> bool {
    lock(&DIRECTORIES)
        .iter()
        .any(|directory| matches!(*lock(&directory.found), Found::Unknown))
}

/// Waits until no directory is being compared.
pub fn wait() {
    let directories = lock(&DIRECTORIES).clone();
    for directory in directories {
        directory.wait();
    }
}

impl Directory {
    fn wait(&self) -> Option<Arc<Changed>> {
        let found = self
            .known
            .wait_while(lock(&self.found), |found| matches!(found, Found::Unknown))
            .unwrap_or_else(PoisonError::into_inner);
        match &*found {
            Found::Changed(changed) => Some(changed.clone()),
            _ => None,
        }
    }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl std::fmt::Debug for Comparison {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Comparison({})", self.0.path.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(name: &str) -> PathBuf {
        let name = format!("nsh-extracted-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_result_is_waited_for() {
        let dir = directory("waited");
        assert!(changed(&dir).is_none(), "no package's");
        for same in [true, false] {
            let comparison = compare(&dir);
            assert!(comparing());
            let found = std::thread::scope(|scope| {
                let found = scope.spawn(|| changed(&dir).is_some());
                std::thread::sleep(std::time::Duration::from_millis(20));
                assert!(!found.is_finished());
                match same {
                    true => comparison.same(),
                    false => comparison.changed(["a".to_owned()]),
                }
                found.join().unwrap()
            });
            assert_eq!(found, !same);
        }
        // Until they are written again.
        assert!(changed(&dir).is_some());
        written(&dir);
        assert!(changed(&dir).is_none());
        std::fs::remove_dir(&dir).unwrap();
    }

    /// One that panicked, or a thread that did not start.
    #[test]
    fn a_comparison_without_a_result_is_a_change() {
        let dir = directory("dropped");
        drop(compare(&dir));
        assert!(changed(&dir).unwrap().may_have("anything"));
        // Compared again: the result before counts no more, nor does a late one.
        let late = compare(&dir);
        compare(&dir).same();
        assert!(changed(&dir).is_none());
        drop(late);
        assert!(changed(&dir).is_none());
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn a_path_is_the_packages_however_it_is_written() {
        let dir = directory("paths");
        compare(&dir).changed(["/Bin/tool.sh".to_owned()]);
        let found = changed(&dir).unwrap();
        for path in ["Bin/tool.sh", "bin/TOOL.sh", "./Bin//tool.sh"] {
            assert!(found.may_have(path), "{path}");
        }
        assert!(!found.may_have("Bin") && !found.may_have("tool.sh"));
        #[cfg(unix)]
        {
            let link = dir.with_extension("link");
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(&dir, &link).unwrap();
            assert!(changed(&link).is_some(), "by another path");
            std::fs::remove_file(&link).unwrap();
        }
        written(&dir);
        std::fs::remove_dir(&dir).unwrap();
    }
}
