//! The files a verified package's assets are extracted to. They stay on disk
//! between launches, where other code may change them, so a directory is
//! used again only while it holds exactly what its package does: the same
//! files with the same bytes, no others and no links out of it.

use std::{
    collections::HashMap,
    fs,
    io::{self, Read as _},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};

use nsh_package::VerifiedPackage;

use crate::COMPLETE;

/// Whether `dir` is marked [`COMPLETE`] and its directory `at` (a path, by
/// segment) holds the assets of `package` and nothing else.
pub(crate) fn intact(dir: &Path, at: &[&str], package: &VerifiedPackage) -> bool {
    let is = |path: &Path, kind: fn(&fs::FileType) -> bool| {
        fs::symlink_metadata(path).is_ok_and(|meta| kind(&meta.file_type()))
    };
    if !is(dir, fs::FileType::is_dir) || !is(&dir.join(COMPLETE), fs::FileType::is_file) {
        return false;
    }
    let mut root = dir.to_owned();
    for segment in at {
        root.push(segment);
        if !is(&root, fs::FileType::is_dir) {
            return false;
        }
    }
    let assets = by_path(package);
    let mut found = Vec::with_capacity(assets.len());
    let only_these = files(&root, |path, file| {
        let Some(data) = assets.get(path) else {
            return false;
        };
        found.push((file.to_owned(), *data));
        true
    });
    only_these && found.len() == assets.len() && all_hold(&found)
}

/// Whether each file holds its data. An app starts only once this is known,
/// and most of the time goes into waiting for the disk, so several files are
/// read at once.
fn all_hold(files: &[(PathBuf, &[u8])]) -> bool {
    /// Less than this is read faster than threads start.
    const ALONE: usize = 256 * 1024;
    const THREADS: usize = 4;

    let next = AtomicUsize::new(0);
    let same = AtomicBool::new(true);
    let work = || {
        while same.load(Ordering::Relaxed)
            && let Some((file, data)) = files.get(next.fetch_add(1, Ordering::Relaxed))
        {
            if !holds(file, data).unwrap_or(false) {
                same.store(false, Ordering::Relaxed);
            }
        }
    };
    let total: usize = files.iter().map(|(_, data)| data.len()).sum();
    std::thread::scope(|scope| {
        if total > ALONE {
            for _ in 1..THREADS.min(files.len()) {
                // Without a thread the others read its files.
                let _ = std::thread::Builder::new().spawn_scoped(scope, work);
            }
        }
        work();
    });
    same.into_inner()
}

/// Writes the assets of `package` to `dir/assets` and marks `dir`
/// [`COMPLETE`]. Each file is written aside and renamed into place: links
/// are replaced, never written through, and a process reading a file sees
/// one of its versions whole. What a failure leaves is not marked.
pub(crate) fn write(dir: &Path, package: &VerifiedPackage) -> Result<(), String> {
    let done = dir.join(COMPLETE);
    // All written before, and changed since: nobody is still writing it.
    let assets = dir.join("assets");
    if fs::symlink_metadata(&done).is_ok_and(|meta| !meta.is_dir()) {
        remove(&done)?;
        if fs::symlink_metadata(&assets).is_ok() {
            remove(&assets)?;
        }
    }
    unlink(&assets)?;
    fs::create_dir_all(&assets).map_err(|e| failed(&assets, &e))?;
    // Without a mark another process may be writing here: until all is
    // written, only links go, which nothing may be written through.
    prune(&assets, |_| true)?;
    // Paths were checked (relative, no `..`) when the package was read.
    for (path, data) in &package.assets {
        replace(dir, &assets.join(path), data)?;
    }
    let expected = by_path(package);
    prune(&assets, |path| expected.contains_key(path))?;
    replace(dir, &done, b"")
}

/// Removes a link in the place of directory `dir`, which NSH makes itself.
pub(crate) fn unlink(dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_symlink() => remove(dir),
        _ => Ok(()),
    }
}

/// The assets of `package` by path. Of two of one path the last counts, as
/// it is written over the other.
fn by_path(package: &VerifiedPackage) -> HashMap<&str, &[u8]> {
    package
        .assets
        .iter()
        .map(|(path, data)| (path.as_str(), data.as_slice()))
        .collect()
}

/// Whether `check` accepts every file under `dir` (given its path relative
/// to it, with `/`). Links, and whatever else is neither a file nor a
/// directory, are not accepted, nor is what cannot be read.
fn files(dir: &Path, mut check: impl FnMut(&str, &Path) -> bool) -> bool {
    let mut pending = vec![(dir.to_owned(), String::new())];
    while let Some((dir, prefix)) = pending.pop() {
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        for entry in entries {
            let Ok(entry) = entry else { return false };
            let (Ok(kind), Ok(name)) = (entry.file_type(), entry.file_name().into_string()) else {
                return false;
            };
            let path = prefix.clone() + &name;
            if kind.is_dir() {
                pending.push((entry.path(), path + "/"));
            } else if !kind.is_file() || !check(&path, &entry.path()) {
                return false;
            }
        }
    }
    true
}

/// Whether `file` holds `data`.
fn holds(file: &Path, data: &[u8]) -> io::Result<bool> {
    let mut file = fs::File::open(file)?;
    if file.metadata()?.len() != data.len() as u64 {
        return Ok(false);
    }
    let mut buffer = vec![0; data.len().min(256 * 1024)];
    for chunk in data.chunks(buffer.len().max(1)) {
        let read = &mut buffer[..chunk.len()];
        file.read_exact(read)?;
        if read != chunk {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Removes from `dir` the links, and the files (by their path relative to
/// it) not to `keep`.
fn prune(dir: &Path, keep: impl Fn(&str) -> bool) -> Result<(), String> {
    let mut pending = vec![(dir.to_owned(), String::new())];
    while let Some((dir, prefix)) = pending.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| failed(&dir, &e))? {
            let entry = entry.map_err(|e| failed(&dir, &e))?;
            let at = entry.path();
            let kind = entry.file_type().map_err(|e| failed(&at, &e))?;
            let name = entry.file_name();
            let path = format!("{prefix}{}", name.to_string_lossy());
            if kind.is_dir() {
                pending.push((at, path + "/"));
            } else if !kind.is_file() || !keep(&path) {
                remove(&at)?;
            }
        }
    }
    Ok(())
}

/// Writes `data` to a file of this call's own in `dir`, then renames it to
/// `path`.
fn replace(dir: &Path, path: &Path, data: &[u8]) -> Result<(), String> {
    static PARTS: AtomicU64 = AtomicU64::new(0);
    let nonce = PARTS.fetch_add(1, Ordering::Relaxed);
    let part = dir.join(format!(".part-{}-{nonce}", std::process::id()));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| failed(parent, &e))?;
    }
    if fs::symlink_metadata(&part).is_ok() {
        remove(&part)?;
    }
    fs::write(&part, data)
        .and_then(|()| fs::rename(&part, path))
        .map_err(|e| {
            let _ = fs::remove_file(&part);
            failed(path, &e)
        })
}

/// Deletes what is at `path`: a link itself, not what it leads to.
fn remove(path: &Path) -> Result<(), String> {
    let kind = fs::symlink_metadata(path)
        .map_err(|e| failed(path, &e))?
        .file_type();
    let removed = if kind.is_dir() {
        fs::remove_dir_all(path)
    } else {
        // A link to a directory is removed as one on Windows.
        fs::remove_file(path).or_else(|e| fs::remove_dir(path).map_err(|_| e))
    };
    removed.map_err(|e| failed(path, &e))
}

fn failed(path: &Path, err: &io::Error) -> String {
    format!("{}: {err}", path.display())
}
