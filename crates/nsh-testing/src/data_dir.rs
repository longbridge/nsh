//! The data directory of an app a headless run opens.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

/// A directory of one app's own in the machine's temporary directory, empty
/// at the start (`EngineConfig::data_dir`), as `nsh test --target` gives
/// its hosts. It is there before the app runs, as where a packaged desktop
/// app writes its log, and not in the app's project: a program the app runs
/// has it as its working directory, where `git` would find the project's
/// repository.
///
/// Removed with what the app wrote there when it drops: its owner stops the
/// app first. A write the app left running on the tasks' threads may still
/// make the directory again.
pub(crate) struct DataDir(PathBuf);

impl DataDir {
    /// Makes one, readable by this user only.
    pub(crate) fn new() -> io::Result<DataDir> {
        // `TMPDIR` may be relative, and an app's grants need an absolute path.
        Self::new_in(&std::path::absolute(std::env::temp_dir())?)
    }

    fn new_in(base: &Path) -> io::Result<DataDir> {
        // No two of a run have one name, also when the first is gone. A name
        // that is taken is an earlier run's, or another user's: it is left
        // alone, and the next one tried.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let mut tries = 0;
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = base.join(format!("nsh-headless-{}-{n}", std::process::id()));
            match create(&dir) {
                Ok(()) => return Ok(DataDir(dir)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < 1000 => tries += 1,
                // `TMPDIR` may name one that is not there yet.
                Err(e) if e.kind() == io::ErrorKind::NotFound && !base.exists() => {
                    fs::create_dir_all(base)?;
                }
                Err(e) => {
                    let message = format!("cannot make {}: {e}", dir.display());
                    return Err(io::Error::new(e.kind(), message));
                }
            }
        }
    }

    /// Where it is.
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for DataDir {
    fn drop(&mut self) {
        // Most apps leave it empty: one call then, not a walk.
        if fs::remove_dir(&self.0).is_err() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

/// Makes `dir`, for this user only. Fails when something has its name, a
/// link to a directory elsewhere too.
fn create(dir: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), expect(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_app_has_a_directory_of_its_own_until_it_drops() {
        let first = DataDir::new().unwrap();
        let second = DataDir::new().unwrap();
        assert_ne!(first.path(), second.path());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(first.path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{mode:o}");
        }
        fs::create_dir(first.path().join("notes")).unwrap();
        fs::write(first.path().join("notes/a.txt"), "a").unwrap();
        let (written, empty) = (first.path().to_owned(), second.path().to_owned());
        drop(first);
        assert!(!written.exists());
        assert!(empty.is_dir());
        drop(second);
        assert!(!empty.exists());
    }

    #[test]
    fn a_temporary_directory_that_is_not_there_yet_is_made() {
        let outer = DataDir::new().unwrap();
        let base = outer.path().join("tmp/of/this/run");
        let inner = DataDir::new_in(&base).unwrap();
        assert_eq!(inner.path().parent(), Some(&*base));
        assert!(inner.path().is_dir());
    }
}
