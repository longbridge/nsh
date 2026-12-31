//! Directories in the machine's temporary directory, which other users of
//! the machine may write to.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

/// The directories asked for so far: no two of a run have one name, also
/// when the first is gone.
static NEXT: AtomicUsize = AtomicUsize::new(0);

/// Makes a directory `nsh-<name>-…` in the temporary directory for this
/// call alone, readable by this user only; whoever asked removes it. One
/// that is already there is an earlier run's, or another user's: it is left
/// alone, and the next name tried.
pub(crate) fn dir(name: &str) -> io::Result<PathBuf> {
    let base = std::env::temp_dir();
    // `TMPDIR` may name one that is not there yet.
    fs::create_dir_all(&base)?;
    let mut tries = 0;
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("nsh-{name}-{}-{n}", std::process::id()));
        match create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < 1000 => tries += 1,
            Err(e) => {
                return Err(io::Error::new(
                    e.kind(),
                    format!("cannot make {}: {e}", dir.display()),
                ));
            }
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
    fn each_call_makes_a_directory_of_its_own() {
        let first = dir("temp-own").unwrap();
        let second = dir("temp-own").unwrap();
        assert_ne!(first, second);
        assert!(first.is_dir() && second.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&first).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{mode:o}");
        }
        fs::remove_dir_all(&first).unwrap();
        fs::remove_dir_all(&second).unwrap();
    }

    /// A link someone left under the name is not taken for the directory.
    #[cfg(unix)]
    #[test]
    fn a_link_under_the_name_is_not_followed() {
        let base = dir("temp-link").unwrap();
        fs::create_dir(base.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink("elsewhere", base.join("link")).unwrap();
        let error = create(&base.join("link")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        fs::remove_dir_all(&base).unwrap();
    }
}
