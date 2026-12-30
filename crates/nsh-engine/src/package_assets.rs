//! The files a verified package's assets are extracted to. They stay on disk
//! between launches, where other code may change them, so a directory is
//! used again only while it holds exactly what its package does: the same
//! files with the same bytes, no others and no links out of it. What the disk
//! says of files found so is kept in the mark ([`COMPLETE`]): while it says
//! the same they are not read again.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read as _},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};

use nsh_package::VerifiedPackage;
use sha2::{Digest as _, Sha256};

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
    // Before the files are read: a change meanwhile is one the mark has not.
    let Some(stamp) = stamp(&root, package) else {
        return false;
    };
    let done = dir.join(COMPLETE);
    if marked(&done).is_some_and(|mark| mark == stamp) {
        return true;
    }
    let intact = placed(&root, package).is_some_and(|files| all_hold(&files));
    if intact && let Err(err) = replace(dir, &done, stamp.as_bytes()) {
        // They are read again next time.
        log::warn!("package assets: {err}");
    }
    intact
}

/// What the mark at `done` says, if it is no longer than a [`stamp`].
fn marked(done: &Path) -> Option<String> {
    let mut mark = String::new();
    let file = fs::File::open(done).ok()?;
    file.take(256).read_to_string(&mut mark).ok()?;
    Some(mark)
}

/// What the disk says of `package`'s files under `root` and of the directories
/// they are in: another once a file is written or replaced, or anything is
/// added to a directory or removed. Only for a `root` with no directory more,
/// which nothing would be said of. `None` when one is missing or a link.
pub(crate) fn stamp(root: &Path, package: &VerifiedPackage) -> Option<String> {
    /// Fewer are asked about faster than threads start.
    const PER_THREAD: usize = 128;
    const THREADS: usize = 4;

    let mut dirs = HashSet::from([""]);
    for (path, _) in &package.assets {
        let mut path = path.as_str();
        while let Some((dir, _)) = path.rsplit_once('/')
            && dirs.insert(dir)
        {
            path = dir;
        }
    }
    let mut dirs: Vec<_> = dirs.into_iter().collect();
    dirs.sort_unstable();
    // Apple's say it of a whole directory at once, which is worth opening one
    // with many files.
    #[cfg(target_vendor = "apple")]
    if package.assets.len() / dirs.len() >= 64
        && let Some(said) = listing::of(root)
    {
        return Some(sealed(package, &said));
    }
    let files = package.assets.iter().map(|(path, _)| path.as_str());
    let count = dirs.len();
    let paths: Vec<_> = dirs.into_iter().chain(files).collect();
    // In the order of the package, which its hash is of: names add nothing.
    let facts = |from: usize, paths: &[&str]| -> Option<Vec<u8>> {
        let mut said = Vec::with_capacity(paths.len() * 48);
        for (at, path) in paths.iter().enumerate() {
            let meta = fs::symlink_metadata(root.join(path)).ok()?;
            if from + at < count {
                meta.is_dir().then_some(())?;
            } else {
                meta.is_file().then_some(())?;
            }
            for fact in facts(&meta) {
                said.extend(fact.to_le_bytes());
            }
        }
        Some(said)
    };
    let part = paths.len().div_ceil(THREADS).max(PER_THREAD);
    let said = std::thread::scope(|scope| {
        let facts = &facts;
        let mut parts = paths.chunks(part).enumerate();
        let first = parts.next();
        let others: Vec<_> = parts
            .map(|(at, paths)| {
                let work = move || facts(at * part, paths);
                (work, std::thread::Builder::new().spawn_scoped(scope, work))
            })
            .collect();
        let mut said = first.map_or(Some(Vec::new()), |(_, paths)| facts(0, paths))?;
        for (work, thread) in others {
            said.extend(match thread {
                Ok(thread) => thread.join().ok()??,
                Err(_) => work()?,
            });
        }
        Some(said)
    })?;
    Some(sealed(package, &said))
}

/// The hash of what is `said` of `package`'s files.
fn sealed(package: &VerifiedPackage, said: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(package.sha256.as_bytes());
    hash.update(said);
    let hash = hash.finalize();
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What the disk says of a whole directory, in one call for many entries.
#[cfg(target_vendor = "apple")]
mod listing {
    use std::{
        ffi::OsStr,
        fs::File,
        os::{
            fd::AsRawFd as _,
            unix::{ffi::OsStrExt as _, fs::OpenOptionsExt as _},
        },
        path::Path,
    };

    /// An entry is its length, the attributes it has, then each as asked for:
    /// where its name is, its type, the times it was written and changed, its
    /// number, and for a file its length.
    const NAME: usize = 24;
    const TYPE: usize = NAME + 8;
    const FACTS: usize = TYPE + 4;
    const END: usize = FACTS + 16 + 16 + 8;
    const COMMON: u32 = libc::ATTR_CMN_NAME
        | libc::ATTR_CMN_OBJTYPE
        | libc::ATTR_CMN_MODTIME
        | libc::ATTR_CMN_CHGTIME
        | libc::ATTR_CMN_FILEID;
    /// `VREG` and `VDIR` of `sys/vnode.h`.
    const FILE: u32 = 1;
    const DIRECTORY: u32 = 2;

    /// The name and facts of everything under `root`, in an order of its own.
    /// `None` when there is a link or the disk cannot say.
    pub(super) fn of(root: &Path) -> Option<Vec<u8>> {
        let mut said = Vec::new();
        let mut buffer = vec![0u64; 16 * 1024];
        let mut pending = vec![root.to_owned()];
        while let Some(dir) = pending.pop() {
            let mut entries = read(&dir, &mut buffer)?;
            entries.sort_unstable();
            said.extend((entries.len() as u64).to_le_bytes());
            for (name, kind, facts) in entries {
                said.extend((name.len() as u64).to_le_bytes());
                said.extend(&name);
                said.push(kind as u8);
                match kind {
                    FILE => said.extend(facts),
                    DIRECTORY => pending.push(dir.join(OsStr::from_bytes(&name))),
                    _ => return None,
                }
            }
        }
        Some(said)
    }

    /// The name, type and facts of an entry.
    type Entry = (Vec<u8>, u32, Vec<u8>);

    /// Each entry of `dir`.
    fn read(dir: &Path, buffer: &mut [u64]) -> Option<Vec<Entry>> {
        let dir = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(dir)
            .ok()?;
        let mut asked = libc::attrlist {
            bitmapcount: libc::ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: libc::ATTR_CMN_RETURNED_ATTRS | COMMON,
            volattr: 0,
            dirattr: 0,
            fileattr: libc::ATTR_FILE_DATALENGTH,
            forkattr: 0,
        };
        let mut entries = Vec::new();
        loop {
            // SAFETY: `buffer` is as long as said and aligned for its fields,
            // and `asked` outlives the call.
            let count = unsafe {
                libc::getattrlistbulk(
                    dir.as_raw_fd(),
                    (&raw mut asked).cast(),
                    buffer.as_mut_ptr().cast(),
                    size_of_val(buffer),
                    0,
                )
            };
            if count == 0 {
                return Some(entries);
            }
            // SAFETY: any bytes of a `u64` slice are bytes.
            let mut rest: &[u8] =
                unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast(), size_of_val(buffer)) };
            for _ in 0..usize::try_from(count).ok()? {
                let (entry, next) = rest.split_at_checked(number(rest, 0)? as usize)?;
                entries.push(parse(entry)?);
                rest = next;
            }
        }
    }

    fn parse(entry: &[u8]) -> Option<Entry> {
        // An error is said in the place of what is missing.
        if number(entry, 4)? & COMMON != COMMON {
            return None;
        }
        let kind = number(entry, TYPE)?;
        let file = kind == FILE;
        if file && number(entry, 16)? & libc::ATTR_FILE_DATALENGTH == 0 {
            return None;
        }
        let at = NAME.checked_add(number(entry, NAME)? as usize)?;
        let name = entry.get(at..)?.get(..number(entry, NAME + 4)? as usize)?;
        let name = name.strip_suffix(&[0]).unwrap_or(name);
        let facts = entry.get(FACTS..if file { END + 8 } else { END })?;
        Some((name.to_vec(), kind, facts.to_vec()))
    }

    fn number(bytes: &[u8], at: usize) -> Option<u32> {
        let bytes = bytes.get(at..)?.first_chunk()?;
        Some(u32::from_ne_bytes(*bytes))
    }
}

/// What a write to a file changes, and what tells it from another in its
/// place. The time of its last change of any kind cannot be set back.
#[cfg(unix)]
fn facts(meta: &fs::Metadata) -> [u64; 6] {
    use std::os::unix::fs::MetadataExt as _;
    [
        meta.len(),
        meta.ino(),
        meta.mtime() as u64,
        meta.mtime_nsec() as u64,
        meta.ctime() as u64,
        meta.ctime_nsec() as u64,
    ]
}

/// What a write to a file changes, and what tells it from another in its
/// place.
#[cfg(not(unix))]
fn facts(meta: &fs::Metadata) -> [u64; 3] {
    let time = |time: io::Result<std::time::SystemTime>| {
        time.ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |time| time.as_nanos() as u64)
    };
    [meta.len(), time(meta.modified()), time(meta.created())]
}

/// The files under `root` with the data `package` has for each, or `None`
/// unless they are its assets, with none missing, more, or a link.
fn placed<'a>(root: &Path, package: &'a VerifiedPackage) -> Option<Vec<(PathBuf, &'a [u8])>> {
    let listed = files(root)?;
    let names = names(package);
    if listed.len() == names.len() && listed.iter().all(|path| names.contains(path.as_str())) {
        return Some(
            package
                .assets
                .iter()
                .map(|(path, data)| (root.join(path), data.as_slice()))
                .collect(),
        );
    }
    // The disk may give a file another name than the package: one that
    // ignores case has `Img/a` and `img/b` in one directory. Which file a
    // path leads to is the disk's to say.
    let mut found = HashMap::with_capacity(listed.len());
    for path in &listed {
        if found.insert(id(&root.join(path)).ok()?, None).is_some() {
            return None;
        }
    }
    for (path, data) in &package.assets {
        let path = root.join(path);
        // Of two for one file the last counts, as it was written last.
        let place = found.get_mut(&id(&path).ok()?)?;
        *place = Some((path, data.as_slice()));
    }
    found.into_values().collect()
}

/// Whether each file holds its data. An app starts only once this is known,
/// and most of the time goes into waiting for the disk, so several files are
/// read at once.
fn all_hold(files: &[(PathBuf, &[u8])]) -> bool {
    /// Less than this is read faster than threads start.
    const ALONE: usize = 256 * 1024;
    /// Many small files are mostly waited for: more at once do not need more
    /// cores.
    const THREADS: std::ops::RangeInclusive<usize> = 4..=16;
    const FILES_PER_THREAD: usize = 64;

    let next = AtomicUsize::new(0);
    let same = AtomicBool::new(true);
    let work = || {
        let mut buffer = Vec::new();
        while same.load(Ordering::Relaxed)
            && let Some((file, data)) = files.get(next.fetch_add(1, Ordering::Relaxed))
        {
            if !holds(file, data, &mut buffer).unwrap_or(false) {
                same.store(false, Ordering::Relaxed);
            }
        }
    };
    let threads = (files.len() / FILES_PER_THREAD).clamp(*THREADS.start(), *THREADS.end());
    let total: usize = files.iter().map(|(_, data)| data.len()).sum();
    std::thread::scope(|scope| {
        if total > ALONE {
            for _ in 1..threads.min(files.len()) {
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
        // Another process may have found the same change, and written them
        // again and begun to use them by now.
        if intact(dir, &["assets"], package) {
            return Ok(());
        }
        remove(&done)?;
        if fs::symlink_metadata(&assets).is_ok() {
            remove(&assets)?;
        }
    }
    unlink(&assets)?;
    fs::create_dir_all(&assets).map_err(|e| failed(&assets, &e))?;
    // Without a mark another process may be writing here: until all is
    // written, only links go, which nothing may be written through.
    prune(&assets, |_, _| true)?;
    // Paths were checked (relative, no `..`) when the package was read.
    for (path, data) in &package.assets {
        replace(dir, &assets.join(path), data)?;
    }
    let names = names(package);
    let mut written = HashSet::with_capacity(package.assets.len());
    for (path, _) in &package.assets {
        let path = assets.join(path);
        written.insert(id(&path).map_err(|e| failed(&path, &e))?);
    }
    // By name first: another process may just have replaced the file.
    prune(&assets, |path, at| {
        names.contains(path) || id(at).is_ok_and(|id| written.contains(&id))
    })?;
    // Without one the files are read at the next use.
    let stamp = files(&assets)
        .and_then(|_| stamp(&assets, package))
        .unwrap_or_default();
    replace(dir, &done, stamp.as_bytes())
}

/// Removes a link in the place of directory `dir`, which NSH makes itself.
pub(crate) fn unlink(dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_symlink() => remove(dir),
        _ => Ok(()),
    }
}

/// The paths of `package`'s assets.
fn names(package: &VerifiedPackage) -> HashSet<&str> {
    package
        .assets
        .iter()
        .map(|(path, _)| path.as_str())
        .collect()
}

/// What tells the file at `path` from every other, by whatever name it was
/// found.
#[cfg(unix)]
fn id(path: &Path) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    fs::symlink_metadata(path).map(|meta| (meta.dev(), meta.ino()))
}

/// What tells the file at `path` from every other, by whatever name it was
/// found: here the name the disk has for it.
#[cfg(not(unix))]
fn id(path: &Path) -> io::Result<PathBuf> {
    fs::canonicalize(path)
}

/// The files under `dir`, by their path relative to it (with `/`). `None`
/// when there is a link or whatever else is neither a file nor a directory,
/// something that cannot be read, or an empty directory: no package has one.
fn files(dir: &Path) -> Option<Vec<String>> {
    let mut files = Vec::new();
    let mut pending = vec![(dir.to_owned(), String::new())];
    while let Some((dir, prefix)) = pending.pop() {
        let mut empty = !prefix.is_empty();
        for entry in fs::read_dir(dir).ok()? {
            let entry = entry.ok()?;
            empty = false;
            let kind = entry.file_type().ok()?;
            let path = prefix.clone() + entry.file_name().to_str()?;
            if kind.is_dir() {
                pending.push((entry.path(), path + "/"));
            } else if kind.is_file() {
                files.push(path);
            } else {
                return None;
            }
        }
        if empty {
            return None;
        }
    }
    Some(files)
}

/// Whether `file` holds `data`, read into `buffer`.
fn holds(file: &Path, data: &[u8], buffer: &mut Vec<u8>) -> io::Result<bool> {
    const CHUNK: usize = 256 * 1024;
    let mut file = fs::File::open(file)?;
    if file.metadata()?.len() != data.len() as u64 {
        return Ok(false);
    }
    if buffer.len() < data.len().min(CHUNK) {
        buffer.resize(data.len().min(CHUNK), 0);
    }
    for chunk in data.chunks(CHUNK) {
        let read = &mut buffer[..chunk.len()];
        file.read_exact(read)?;
        if read != chunk {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Removes from `dir` the links, and the files (by their path relative to
/// it, and in full) not to `keep`.
fn prune(dir: &Path, keep: impl Fn(&str, &Path) -> bool) -> Result<(), String> {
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
            } else if !kind.is_file() || !keep(&path, &at) {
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
