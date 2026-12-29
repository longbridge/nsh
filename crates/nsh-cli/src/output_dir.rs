//! Where `nsh package` writes, and the one way it removes what an earlier
//! package left there.
//!
//! The default directory and the names below any output directory come from
//! the project, which may be somebody else's checkout: a symbolic link among
//! them could name a directory outside the project. The directory given with
//! `--out` is the user's own choice, a link or not.

use std::{
    fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context as _, bail};

/// Where packages are written without `--out`, in the project.
const DEFAULT: &str = ".nsh/out";

/// The output directory: `chosen` (`--out`) as it is, else [`DEFAULT`] in
/// `project`, no part of which may be a symbolic link.
pub(crate) fn of(chosen: Option<PathBuf>, project: &Path) -> anyhow::Result<PathBuf> {
    if let Some(out) = chosen {
        return Ok(out);
    }
    ensure_no_symlinks(project, Path::new(DEFAULT)).with_context(|| {
        format!("{DEFAULT} must be a directory of the project; use --out to package elsewhere")
    })?;
    Ok(project.join(DEFAULT))
}

/// Removes the directory `path`, somewhere below the output directory `out`,
/// if it is there. Refuses to when a symbolic link leads to it from `out`,
/// or it is one itself.
pub(crate) fn remove(out: &Path, path: &Path) -> anyhow::Result<()> {
    let below = path
        .strip_prefix(out)
        .ok()
        .filter(|rel| {
            rel.components().next().is_some()
                && rel.components().all(|c| matches!(c, Component::Normal(_)))
        })
        .with_context(|| {
            format!(
                "{} is not below the output directory {}",
                path.display(),
                out.display()
            )
        })?;
    ensure_no_symlinks(out, below)?;
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e).with_context(|| {
            let hint = if cfg!(windows) {
                " (is the app still running?)"
            } else {
                ""
            };
            format!("remove {}{hint}", path.display())
        }),
        _ => Ok(()),
    }
}

/// Fails when `base` joined with the leading components of `rel` is a
/// symbolic link at any level; `base` itself may be one. Components that do
/// not exist yet are fine.
pub(crate) fn ensure_no_symlinks(base: &Path, rel: &Path) -> anyhow::Result<()> {
    let mut cur = base.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => {
                bail!(
                    "{} is a symbolic link: nsh does not write or remove files through it",
                    cur.display()
                );
            }
            Ok(_) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => break,
            Err(err) => return Err(err).with_context(|| format!("read {}", cur.display())),
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    /// A project and a directory outside it, `outside/App/keep`.
    struct Dirs {
        root: PathBuf,
        project: PathBuf,
        outside: PathBuf,
    }

    impl Dirs {
        fn new() -> Self {
            let root = crate::temp::dir("output-dir").unwrap();
            let (project, outside) = (root.join("project"), root.join("outside"));
            fs::create_dir_all(&project).unwrap();
            fs::create_dir_all(outside.join("App")).unwrap();
            fs::write(outside.join("App/keep"), "").unwrap();
            Self {
                root,
                project,
                outside,
            }
        }

        fn kept(&self) -> bool {
            self.outside.join("App/keep").is_file()
        }
    }

    impl Drop for Dirs {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn the_default_is_inside_the_project() {
        let dirs = Dirs::new();
        let out = of(None, &dirs.project).unwrap();
        assert_eq!(out, dirs.project.join(".nsh/out"));

        symlink(&dirs.outside, dirs.project.join(".nsh")).unwrap();
        let error = format!("{:#}", of(None, &dirs.project).unwrap_err());
        assert!(
            error.contains("--out") && error.contains("symbolic link"),
            "{error}"
        );
        fs::remove_file(dirs.project.join(".nsh")).unwrap();

        fs::create_dir(dirs.project.join(".nsh")).unwrap();
        symlink(&dirs.outside, dirs.project.join(".nsh/out")).unwrap();
        assert!(of(None, &dirs.project).is_err());
        // Chosen by the user, the same link is fine.
        assert_eq!(of(Some(out.clone()), &dirs.project).unwrap(), out);
    }

    #[test]
    fn a_chosen_directory_may_be_a_link() {
        let dirs = Dirs::new();
        let out = dirs.project.join("dist");
        symlink(&dirs.outside, &out).unwrap();
        remove(&out, &out.join("App")).unwrap();
        assert!(!dirs.kept());
        // Gone already.
        remove(&out, &out.join("App")).unwrap();
    }

    #[test]
    fn nothing_is_removed_through_a_link_below_the_directory() {
        let dirs = Dirs::new();
        let out = dirs.project.join("dist");
        fs::create_dir(&out).unwrap();
        symlink(&dirs.outside, out.join("work")).unwrap();
        assert!(remove(&out, &out.join("work/App")).is_err());
        symlink(dirs.outside.join("App"), out.join("App")).unwrap();
        assert!(remove(&out, &out.join("App")).is_err());
        assert!(out.join("App").is_symlink());
        assert!(dirs.kept());
    }

    #[test]
    fn only_what_is_below_the_directory_is_removed() {
        let dirs = Dirs::new();
        let out = dirs.project.join("dist");
        fs::create_dir(&out).unwrap();
        for path in [
            out.clone(),
            dirs.outside.join("App"),
            out.join("../../outside/App"),
        ] {
            assert!(remove(&out, &path).is_err(), "{}", path.display());
        }
        assert!(out.is_dir() && dirs.kept());
    }

    /// [`remove`] relies on it for a link made after its check.
    #[test]
    fn std_removes_a_link_and_not_what_it_names() {
        let dirs = Dirs::new();
        let link = dirs.project.join("App");
        symlink(dirs.outside.join("App"), &link).unwrap();
        fs::remove_dir_all(&link).unwrap();
        assert!(!link.is_symlink() && dirs.kept());
    }
}
