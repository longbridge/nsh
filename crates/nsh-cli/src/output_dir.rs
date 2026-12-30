//! Where `nsh package`, `nsh build` and `nsh publish` write, and the one way
//! they write there and remove what an earlier run left.
//!
//! The default directory and the names below any output directory come from
//! the project, which may be somebody else's checkout: a symbolic link among
//! them could name a directory outside the project. The directory given with
//! `--out` is the user's own choice, a link or not.
//!
//! A file goes through [`write`], [`write_with`], [`write_plist`] or
//! [`copy`], one another program writes through [`check`] first. The files
//! of a directory [`remove`] has just emptied the way for need neither:
//! nothing in it is older than this run.

use std::{
    fs,
    io::{ErrorKind, Write as _},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

use anyhow::{Context as _, bail};

/// Where builds and packages are written without `--out`, in the project.
const DEFAULT: &str = ".nsh/out";

/// The output directory: `chosen` (`--out`) as it is, else [`DEFAULT`] in
/// `project`, no part of which may be a symbolic link.
pub(crate) fn of(chosen: Option<PathBuf>, project: &Path) -> anyhow::Result<PathBuf> {
    if let Some(out) = chosen {
        return Ok(out);
    }
    ensure_no_symlinks(project, Path::new(DEFAULT)).with_context(|| {
        format!("{DEFAULT} must be a directory of the project; use --out to write elsewhere")
    })?;
    Ok(project.join(DEFAULT))
}

/// `path` relative to the output directory `out`, somewhere below it.
fn below<'a>(out: &Path, path: &'a Path) -> anyhow::Result<&'a Path> {
    path.strip_prefix(out)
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
        })
}

/// Fails when `path`, somewhere below the output directory `out`, is a
/// symbolic link or one leads to it from `out`: for a file or directory
/// another program is about to write.
pub(crate) fn check(out: &Path, path: &Path) -> anyhow::Result<()> {
    ensure_no_symlinks(out, below(out, path)?)
}

/// Removes the directory `path`, somewhere below the output directory `out`,
/// if it is there. Refuses to when a symbolic link leads to it from `out`,
/// or it is one itself.
pub(crate) fn remove(out: &Path, path: &Path) -> anyhow::Result<()> {
    check(out, path)?;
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

/// [`remove`] for a file.
pub(crate) fn remove_file(out: &Path, path: &Path) -> anyhow::Result<()> {
    check(out, path)?;
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            Err(e).with_context(|| format!("remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Writes `bytes` as the file `path`, somewhere below the output directory
/// `out`, making the directories it is in. Refuses to when a symbolic link
/// leads to it from `out`, or it is one itself.
pub(crate) fn write(out: &Path, path: &Path, bytes: impl AsRef<[u8]>) -> anyhow::Result<()> {
    write_with(out, path, |file| Ok(file.write_all(bytes.as_ref())?))
}

/// [`write`] of what `contents` writes to the file it is given.
pub(crate) fn write_with(
    out: &Path,
    path: &Path,
    contents: impl FnOnce(&mut fs::File) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    replace(out, path, |partial| {
        let mut file = fs::File::create_new(partial)?;
        // A file written over keeps its permissions.
        if let Ok(old) = fs::symlink_metadata(path)
            && old.is_file()
        {
            fs::set_permissions(partial, old.permissions())?;
        }
        contents(&mut file)
    })
}

/// [`write`] of `value` as an XML property list.
pub(crate) fn write_plist(out: &Path, path: &Path, value: &plist::Value) -> anyhow::Result<()> {
    let mut xml = Vec::new();
    value.to_writer_xml(&mut xml)?;
    write(out, path, xml)
}

/// Copies the file `from`, with its permissions, to `path` as [`write`]
/// writes one.
pub(crate) fn copy(from: &Path, out: &Path, path: &Path) -> anyhow::Result<()> {
    replace(out, path, |partial| {
        fs::copy(from, partial)?;
        Ok(())
    })
}

/// Puts the file `make` creates in the place of `path`: under a name of its
/// own beside `path`, then renamed over it. A link that takes `path`'s place
/// after the check is replaced, not followed.
fn replace(
    out: &Path,
    path: &Path,
    make: impl FnOnce(&Path) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    check(out, path)?;
    let dir = path.parent().unwrap_or(Path::new(""));
    fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    let partial = partial(dir);
    let made = make(&partial).and_then(|()| Ok(fs::rename(&partial, path)?));
    if made.is_err() {
        let _ = fs::remove_file(&partial);
    }
    made.with_context(|| format!("write {}", path.display()))
}

/// A name in `dir` nothing has yet, of this process and call. It does not
/// hold the final name, which may be as long as a file system takes.
fn partial(dir: &Path) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!(
            ".nsh-{}-{n}{}",
            std::process::id(),
            crate::rust_app::PARTIAL
        );
        let path = dir.join(name);
        if fs::symlink_metadata(&path).is_err() {
            return path;
        }
    }
}

/// Fails when a symbolic link in the directory `dir` leads out of it: for one
/// whose links have their use and which another program writes to. One that
/// names something missing in it is fine; one that names something missing
/// outside it is not, since a program may write there through it.
pub(crate) fn ensure_links_stay_inside(dir: &Path) -> anyhow::Result<()> {
    let root = dunce::canonicalize(dir).with_context(|| format!("read {}", dir.display()))?;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).with_context(|| format!("read {}", dir.display()))? {
            let entry = entry?;
            let (path, kind) = (entry.path(), entry.file_type()?);
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_symlink() {
                let target = match dunce::canonicalize(&path) {
                    Ok(target) => target,
                    Err(_) => missing_target(&dir, &path)
                        .with_context(|| format!("read {}", path.display()))?,
                };
                if !target.starts_with(&root) {
                    bail!(
                        "{} is a symbolic link to {}, outside {}",
                        path.display(),
                        target.display(),
                        root.display()
                    );
                }
            }
        }
    }
    Ok(())
}

/// Where `link` in the directory `dir` leads when nothing is there: the links
/// on the way are followed as far as they exist, so `..` leaves the directory
/// one of them names.
fn missing_target(dir: &Path, link: &Path) -> std::io::Result<PathBuf> {
    let mut path = dunce::canonicalize(dir)?;
    for part in fs::read_link(link)?.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                path.pop();
            }
            part => {
                path.push(part);
                if let Ok(real) = dunce::canonicalize(&path) {
                    path = real;
                }
            }
        }
    }
    Ok(path)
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

    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// The names in `dir`.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// Every way to write the file `path` below `out` fails for a link,
    /// which stays.
    fn refused(dirs: &Dirs, out: &Path, path: &Path) {
        let source = dirs.root.join("source");
        fs::write(&source, "new").unwrap();
        for (what, result) in [
            ("write", write(out, path, "new")),
            ("copy", copy(&source, out, path)),
            (
                "write_plist",
                write_plist(out, path, &plist::Value::Boolean(true)),
            ),
            ("remove_file", remove_file(out, path)),
            ("check", check(out, path)),
        ] {
            let error = format!("{:#}", result.unwrap_err());
            assert!(error.contains("is a symbolic link"), "{what}: {error}");
        }
    }

    #[test]
    fn no_file_is_written_through_a_link() {
        let dirs = Dirs::new();
        let out = dirs.project.join("dist");
        fs::create_dir(&out).unwrap();
        // To a file, to a directory's file and to nothing.
        let keep = dirs.outside.join("App/keep");
        symlink(&keep, out.join("App.zip")).unwrap();
        refused(&dirs, &out, &out.join("App.zip"));
        symlink(&dirs.outside, out.join("assets")).unwrap();
        refused(&dirs, &out, &out.join("assets/App/keep"));
        refused(&dirs, &out, &out.join("assets/new/file"));
        symlink(dirs.outside.join("missing"), out.join("App.map")).unwrap();
        refused(&dirs, &out, &out.join("App.map"));

        assert_eq!(fs::read(&keep).unwrap(), b"");
        assert_eq!(names(&dirs.outside), ["App"]);
        assert_eq!(names(&dirs.outside.join("App")), ["keep"]);
        assert_eq!(names(&out), ["App.map", "App.zip", "assets"]);
        assert!(names(&out).iter().all(|n| out.join(n).is_symlink()));
    }

    #[test]
    fn files_are_written_in_a_chosen_link() {
        let dirs = Dirs::new();
        let out = dirs.project.join("dist");
        symlink(&dirs.outside, &out).unwrap();
        write(&out, &out.join("assets/img/a.txt"), "a").unwrap();
        assert_eq!(
            fs::read(dirs.outside.join("assets/img/a.txt")).unwrap(),
            b"a"
        );
        for path in [out.clone(), out.join("../a"), dirs.outside.join("a")] {
            assert!(write(&out, &path, "a").is_err(), "{}", path.display());
        }
    }

    #[test]
    fn a_file_is_written_over_with_its_permissions() {
        let dirs = Dirs::new();
        let out = &dirs.project;
        let (file, source) = (out.join("tool"), dirs.root.join("source"));
        write(out, &file, "one").unwrap();
        fs::write(&source, "copied").unwrap();
        // As a file `fs::write` creates.
        assert_eq!(mode(&file), mode(&source));

        set_mode(&file, 0o750);
        write(out, &file, "two").unwrap();
        assert_eq!(
            (fs::read(&file).unwrap(), mode(&file)),
            (b"two".to_vec(), 0o750)
        );

        // A copy has those of its source.
        set_mode(&source, 0o755);
        copy(&source, out, &file).unwrap();
        assert_eq!(
            (fs::read(&file).unwrap(), mode(&file)),
            (b"copied".to_vec(), 0o755)
        );
        copy(&source, out, &out.join("bin/new")).unwrap();
        assert_eq!(mode(&out.join("bin/new")), 0o755);
        assert_eq!(names(out), ["bin", "tool"]);
    }

    #[test]
    fn a_file_that_fails_leaves_the_former_one() {
        let dirs = Dirs::new();
        let out = &dirs.project;
        let file = out.join("App.zip");
        write(out, &file, "one").unwrap();
        write_with(out, &file, |file| {
            file.write_all(b"half")?;
            bail!("no more")
        })
        .unwrap_err();
        copy(&dirs.root.join("missing"), out, &file).unwrap_err();
        assert_eq!(fs::read(&file).unwrap(), b"one");
        assert_eq!(names(out), ["App.zip"]);
    }

    /// [`replace`] relies on it for a link made after its check.
    #[test]
    fn std_renames_over_a_link_and_not_what_it_names() {
        let dirs = Dirs::new();
        let (link, new) = (dirs.project.join("App.zip"), dirs.project.join("new"));
        symlink(dirs.outside.join("App/keep"), &link).unwrap();
        fs::write(&new, "new").unwrap();
        fs::rename(&new, &link).unwrap();
        assert!(!link.is_symlink());
        assert_eq!(fs::read(dirs.outside.join("App/keep")).unwrap(), b"");
    }

    #[test]
    fn links_of_a_copied_directory_stay_in_it() {
        let dirs = Dirs::new();
        let kit = dirs.project.join("Kit.framework");
        fs::create_dir_all(kit.join("Versions/A")).unwrap();
        fs::write(kit.join("Versions/A/Kit"), "").unwrap();
        symlink("A", kit.join("Versions/Current")).unwrap();
        symlink("Versions/Current/Kit", kit.join("Kit")).unwrap();
        symlink("nowhere", kit.join("Missing")).unwrap();
        ensure_links_stay_inside(&kit).unwrap();
        symlink("../../../../outside/App/keep", kit.join("Versions/A/Out")).unwrap();
        assert!(ensure_links_stay_inside(&kit).is_err());
    }

    /// A program that writes to such a link makes the file it names.
    #[test]
    fn links_to_something_missing_outside_are_refused() {
        let dirs = Dirs::new();
        let kit = dirs.project.join("Kit.framework");
        fs::create_dir_all(kit.join("Versions/A")).unwrap();
        symlink("..", kit.join("Versions/Up")).unwrap();
        let link = kit.join("Versions/A/Link");
        let absolute = |path: PathBuf| path.to_str().unwrap().to_owned();
        for (target, inside) in [
            ("new", true),
            ("../../new/../other", true),
            ("../Up/new", true),
            (&*absolute(kit.join("new")), true),
            (&*absolute(dirs.outside.join("new")), false),
            ("../../../new", false),
            ("../../new/../../other", false),
            // By its text alone this one stays in the directory.
            ("../Up/../new", false),
        ] {
            symlink(target, &link).unwrap();
            assert!(!link.exists());
            let checked = ensure_links_stay_inside(&kit);
            assert_eq!(checked.is_ok(), inside, "{target}: {checked:?}");
            fs::remove_file(&link).unwrap();
        }
        assert!(!dirs.outside.join("new").exists());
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
