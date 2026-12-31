//! The files a verified package's assets are extracted to. They stay on disk
//! between launches, where other code may change them, so a directory is used
//! again only while it holds exactly what its package does: the same files with
//! the same bytes, no others and no links out of it. An app does not wait for
//! that to be known: it starts, [`check`] compares them on a thread, and a
//! directory that was changed is extracted again by the next start. Until then
//! `process` runs nothing in it ([`nsh_core::extracted`]). What the disk says
//! of files found the same is kept in the mark ([`COMPLETE`]): while it says
//! the same they are not read again.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read as _, Write as _},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use nsh_core::extracted;
use nsh_package::VerifiedPackage;
use sha2::{Digest as _, Sha256};

use crate::{COMPLETE, UNPACKED};

/// The assets of a verified package.
pub(crate) struct Package {
    /// Its identity.
    sha256: String,
    /// Each one's path and bytes.
    pub(crate) assets: Vec<(String, Vec<u8>)>,
}

impl Package {
    /// Takes them out of `package`, which has none after.
    pub(crate) fn take(package: &mut VerifiedPackage) -> Self {
        Self {
            sha256: package.sha256.clone(),
            assets: std::mem::take(&mut package.assets),
        }
    }
}

/// Whether all of a package's assets were written to `dir`: it is a directory
/// marked [`COMPLETE`]. They may have been changed since.
pub(crate) fn complete(dir: &Path) -> bool {
    let kind = |path: &Path| fs::symlink_metadata(path).map(|meta| meta.file_type());
    kind(dir).is_ok_and(|kind| kind.is_dir())
        && kind(&dir.join(COMPLETE)).is_ok_and(|kind| kind.is_file())
}

/// Compares the files in the directory `at` (a path, by segment) of
/// [`complete`] `dir` with the assets of `package`, on a thread. When they are
/// not the same the mark goes, so that the next start extracts them again.
/// `served` is the directory their `asset:/` URLs are looked up in.
pub(crate) fn check(dir: &Path, at: &[&str], served: &Path, package: Package) {
    let comparison = extracted::compare(served);
    let dir = dir.to_owned();
    let at: Vec<_> = at.iter().map(|segment| (*segment).to_owned()).collect();
    let within = dir.join(at.join("/"));
    let within = within.strip_prefix(served).map(Path::to_owned);
    let compare = move || {
        let done = dir.join(COMPLETE);
        let mark = marked(&done);
        let same = (mark.as_deref()).and_then(|mark| compared(&dir, &at, &package, mark));
        // Not held while they are read: a start deletes other packages under
        // it, and would wait.
        let _unpacked = UNPACKED.lock().unwrap_or_else(|e| e.into_inner());
        // Another start may have extracted them again meanwhile.
        let ours = marked(&done) == mark;
        if let Some(same) = same {
            if ours {
                note(&dir, &done, &mark.unwrap_or_default(), &same);
            }
            return comparison.same();
        }
        log::warn!(
            "package assets: {} was changed since it was extracted: the next start extracts it again",
            dir.display()
        );
        if ours && let Err(err) = remove(&done) {
            log::warn!("package assets: {err}");
        }
        let Ok(within) = within else { return };
        let within = within.to_string_lossy().replace('\\', "/");
        let paths = package.assets.into_iter();
        comparison.changed(paths.map(|(path, _)| format!("{within}/{path}")));
    };
    // Without a thread `comparison` is dropped, which counts as a change.
    if let Err(err) = std::thread::Builder::new()
        .name("nsh-assets".into())
        .spawn(compare)
    {
        log::warn!("package assets: they are not checked: {err}");
    }
}

/// Whether `dir` is marked [`COMPLETE`] and its directory `at` (a path, by
/// segment) holds the assets of `package` and nothing else.
fn intact(dir: &Path, at: &[impl AsRef<str>], package: &Package) -> bool {
    let done = dir.join(COMPLETE);
    let Some(mark) = marked(&done) else {
        return false;
    };
    let same = compared(dir, at, package, &mark);
    if let Some(same) = &same {
        note(dir, &done, &mark, same);
    }
    same.is_some()
}

/// What to mark `dir` with, which `mark` marks now, for its directory `at` to
/// hold the assets of `package`: `None` when it does not hold them.
fn compared(dir: &Path, at: &[impl AsRef<str>], package: &Package, mark: &[u8]) -> Option<String> {
    // Each directory NSH makes is one, `root` by its [`stamp`].
    let mut root = dir.to_owned();
    for segment in at {
        if !fs::symlink_metadata(&root).is_ok_and(|meta| meta.is_dir()) {
            return None;
        }
        root.push(segment.as_ref());
    }
    // Before the files are read: a change meanwhile is one the mark has not.
    let stamp = stamp(&root, package)?;
    (mark == stamp.says.as_bytes() || placed(&root, package).is_some_and(|files| all_hold(&files)))
        .then(|| stamp.mark())
}

/// Marks `dir` with `says`, unless its `mark` says so already.
fn note(dir: &Path, done: &Path, mark: &[u8], says: &str) {
    if mark != says.as_bytes()
        && let Err(err) = replace(dir, done, says.as_bytes())
    {
        // They are read again next time.
        log::warn!("package assets: {err}");
    }
}

/// What the mark at `done` says, unless it is a link or a directory.
fn marked(done: &Path) -> Option<Vec<u8>> {
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    if !fs::symlink_metadata(done).is_ok_and(|meta| meta.is_file()) {
        return None;
    }
    // Longer than a [`stamp`]: one that is cut is none.
    let mut mark = vec![0; 65];
    let read = options.open(done).ok()?.read(&mut mark).ok()?;
    mark.truncate(read);
    Some(mark)
}

/// How long after a change a disk may give another the same time: it takes the
/// time from a clock that goes on in steps, of up to 10 ms on Linux and 16 on
/// Windows, and later when the machine is busy. Apple's has none. Disks that
/// tell whole seconds only are [`is_recent`]'s.
const STEP: Duration = if cfg!(target_vendor = "apple") {
    Duration::ZERO
} else {
    Duration::from_millis(50)
};

/// Whether a change soon after `now` may be told by the same time as one at
/// `changed`. Not for a time further ahead, which the clock had before it was
/// set back: a change now gets another, and files would be read again at each
/// use until the clock is there.
fn is_recent(changed: Duration, now: Duration, step: Duration) -> bool {
    // A disk that keeps no more than seconds, or two of them.
    let whole = changed.subsec_nanos() == 0;
    changed.abs_diff(now) < if whole { Duration::from_secs(3) } else { step }
}

/// [`is_recent`] for a file of this disk that was just asked about, by the time
/// when the asking `started`.
fn was_recent(changed: Duration, started: Duration) -> bool {
    is_recent(changed, started, STEP)
        // Changed meanwhile, unless the clock was set back.
        || (changed > started && is_recent(changed, now(), STEP))
}

fn now() -> Duration {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
}

/// See [`stamp`].
struct Stamp {
    /// The hash of all that is said.
    says: String,
    /// Whether something was changed less than a [`STEP`] ago: a change after
    /// this one may leave the same stamp.
    recent: bool,
}

impl Stamp {
    /// What to mark the files with: nothing when they are to be read again
    /// before the stamp can stand for them.
    fn mark(self) -> String {
        if self.recent {
            String::new()
        } else {
            self.says
        }
    }
}

/// What the disk says of `package`'s files under `root` and of the directories
/// they are in: another once a file is written or replaced, or anything is
/// added to a directory or removed. Only for a `root` with no directory more,
/// which nothing would be said of. `None` when one is missing or a link.
fn stamp(root: &Path, package: &Package) -> Option<Stamp> {
    let mut dirs = vec![""];
    let mut last = "";
    for (path, _) in &package.assets {
        let mut path = path.as_str();
        // Files of one directory mostly follow each other.
        if let Some((dir, _)) = path.rsplit_once('/')
            && dir != std::mem::replace(&mut last, dir)
        {
            while let Some((dir, _)) = path.rsplit_once('/') {
                dirs.push(dir);
                path = dir;
            }
        }
    }
    dirs.sort_unstable();
    dirs.dedup();
    let started = now();
    let files = package.assets.iter().map(|(path, _)| path.as_str());
    let count = dirs.len();
    let paths = dirs.into_iter().chain(files);
    // In the order of the package, which its hash is of: names add nothing.
    let mut disk = Disk::of(root);
    let mut said = Vec::with_capacity((count + package.assets.len()) * 48);
    let mut recent = false;
    for (at, path) in paths.enumerate() {
        let meta = disk.ask(path)?;
        let kind = if at < count { meta.dir } else { meta.file };
        if !kind {
            return None;
        }
        recent |= was_recent(meta.changed, started);
        for fact in meta.facts {
            said.extend(fact.to_le_bytes());
        }
    }
    Some(Stamp {
        says: sealed(package, &said),
        recent,
    })
}

/// The hash of what is `said` of `package`'s files.
fn sealed(package: &Package, said: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(package.sha256.as_bytes());
    hash.update(said);
    let digit = |half: u8| char::from(b"0123456789abcdef"[usize::from(half)]);
    hash.finalize()
        .iter()
        .flat_map(|byte| [digit(byte >> 4), digit(byte & 15)])
        .collect()
}

/// What a write to a file changes, and what tells it from another in its
/// place. Where the disk says it, the time of its last change of any kind is
/// among them: it cannot be set back.
struct Said {
    dir: bool,
    file: bool,
    #[cfg(unix)]
    facts: [u64; 6],
    #[cfg(not(unix))]
    facts: [u64; 3],
    /// The time of the last change, as the disk tells it.
    changed: Duration,
}

/// Asks the disk about what is under a directory, never following a link in
/// the last place. One name is used for all.
#[cfg(unix)]
struct Disk {
    name: Vec<u8>,
    root: usize,
}

#[cfg(unix)]
impl Disk {
    fn of(root: &Path) -> Disk {
        use std::os::unix::ffi::OsStrExt as _;
        let mut name = Vec::with_capacity(512);
        name.extend(root.as_os_str().as_bytes());
        let root = name.len();
        Disk { name, root }
    }

    fn ask(&mut self, path: &str) -> Option<Said> {
        use std::{
            ffi::OsStr,
            os::unix::{ffi::OsStrExt as _, fs::MetadataExt as _},
        };
        self.name.truncate(self.root);
        if !path.is_empty() {
            self.name.push(b'/');
            self.name.extend(path.as_bytes());
        }
        let meta = fs::symlink_metadata(OsStr::from_bytes(&self.name)).ok()?;
        Some(Said {
            dir: meta.is_dir(),
            file: meta.is_file(),
            facts: [
                meta.len(),
                meta.ino(),
                meta.mtime() as u64,
                meta.mtime_nsec() as u64,
                meta.ctime() as u64,
                meta.ctime_nsec() as u64,
            ],
            changed: Duration::new(
                meta.ctime().try_into().unwrap_or_default(),
                meta.ctime_nsec().try_into().unwrap_or_default(),
            ),
        })
    }
}

/// Asks the disk about what is under a directory, never following a link in
/// the last place.
#[cfg(not(unix))]
struct Disk(PathBuf);

#[cfg(not(unix))]
impl Disk {
    fn of(root: &Path) -> Disk {
        Disk(root.to_owned())
    }

    fn ask(&mut self, path: &str) -> Option<Said> {
        // Joined with nothing it would end in `/`, which follows a link.
        let meta = if path.is_empty() {
            fs::symlink_metadata(&self.0)
        } else {
            fs::symlink_metadata(self.0.join(path))
        };
        let meta = meta.ok()?;
        let time = |time: io::Result<std::time::SystemTime>| {
            time.ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .unwrap_or_default()
        };
        let (written, created) = (time(meta.modified()), time(meta.created()));
        Some(Said {
            dir: meta.is_dir(),
            file: meta.is_file(),
            facts: [
                meta.len(),
                written.as_nanos() as u64,
                created.as_nanos() as u64,
            ],
            changed: written,
        })
    }
}

/// The files under `root` with the data `package` has for each, or `None`
/// unless they are its assets, with none missing, more, or a link.
fn placed<'a>(root: &Path, package: &'a Package) -> Option<Vec<(PathBuf, &'a [u8])>> {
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

/// Whether each file holds its data. A program of the package waits for it, and
/// most of the time goes into waiting for the disk, so several files are read at
/// once.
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
/// [`COMPLETE`]. They are written aside and renamed into place: links are
/// replaced, never written through, and a process reading a file sees one of
/// its versions whole. What a failure leaves is not marked.
pub(crate) fn write(dir: &Path, package: &Package) -> Result<(), String> {
    const TRIES: usize = 20;
    /// Enough for whatever is in the way for a moment only.
    const LEAST_TRIES: usize = 3;
    /// A large package is not written again and again to a full disk.
    const LONGEST: Duration = Duration::from_secs(2);

    let started = Instant::now();
    let mut tries = 0;
    loop {
        let result = write_once(dir, package);
        // Another process writing the same may have been in the way.
        if result.is_ok() || intact(dir, &["assets"], package) {
            return Ok(());
        }
        tries += 1;
        if tries == TRIES || (tries >= LEAST_TRIES && started.elapsed() >= LONGEST) {
            return result;
        }
        // Windows renames and replaces nothing that another process has open.
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn write_once(dir: &Path, package: &Package) -> Result<(), String> {
    let done = dir.join(COMPLETE);
    let assets = dir.join("assets");
    if fs::symlink_metadata(&done).is_ok() {
        // Another process may have written them by now. Else it is no mark of
        // NSH's, and in the way of one.
        if intact(dir, &["assets"], package) {
            return Ok(());
        }
        remove(&done)?;
    }
    unlink(&assets)?;
    // The mark says nothing of the files yet: the check behind the next start
    // reads them, and marks them once they are no longer new.
    if !write_new(dir, &assets, package) {
        write_each(dir, &assets, package)?;
    } else if fs::File::create_new(&done).is_ok() {
        return Ok(());
    }
    replace(dir, &done, b"")
}

/// Writes the assets of `package` straight to `assets` when nothing is there:
/// much faster than one by one. Each file is made by this call or not written,
/// so that one another process has put there meanwhile is not touched.
/// `false` when there is something already or anything fails.
fn write_new(dir: &Path, assets: &Path, package: &Package) -> bool {
    if fs::create_dir_all(dir).is_err() || fs::create_dir(assets).is_err() {
        return false;
    }
    let mut made = HashSet::from([""]);
    // Paths were checked (relative, no `..`) when the package was read.
    package
        .assets
        .iter()
        .try_for_each(|(path, data)| {
            let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
            if made.insert(parent) {
                fs::create_dir_all(assets.join(parent))?;
            }
            fs::File::create_new(assets.join(path))?.write_all(data)
        })
        .is_ok()
}

/// Writes the assets of `package` to `assets`, where there may be changed ones
/// or another process may be writing: each to a file of its own that is renamed
/// into place.
fn write_each(dir: &Path, assets: &Path, package: &Package) -> Result<(), String> {
    fs::create_dir_all(assets).map_err(|e| failed(assets, &e))?;
    // Without a mark another process may be writing here: until all is
    // written, only links go, which nothing may be written through.
    prune(assets, |_, _| true)?;
    // Paths were checked (relative, no `..`) when the package was read.
    for (path, data) in &package.assets {
        let write = || {
            let at = assets.join(path);
            if let Some(parent) = at.parent() {
                fs::create_dir_all(parent).map_err(|e| failed(parent, &e))?;
            }
            replace(dir, &at, data)
        };
        if write().is_err() {
            make_way(assets, path)?;
            write()?;
        }
    }
    let names = names(package);
    let mut written = HashSet::with_capacity(package.assets.len());
    for (path, _) in &package.assets {
        let path = assets.join(path);
        // On a disk that ignores case another may have made way for it.
        if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
            return Err(format!("{}: it is no file", path.display()));
        }
        written.insert(id(&path).map_err(|e| failed(&path, &e))?);
    }
    // By name first: another process may just have replaced the file.
    let dirs = prune(assets, |path, at| {
        names.contains(path) || id(at).is_ok_and(|id| written.contains(&id))
    })?;
    // No package has an empty one. Those that hold something stay.
    for dir in dirs.iter().rev() {
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

/// Removes what is in the way of the file `path` of `assets`: a directory in its
/// place, or anything else in that of a directory it is in.
fn make_way(assets: &Path, path: &str) -> Result<(), String> {
    let parents = path.match_indices('/').map(|(end, _)| (end, true));
    for (end, dir) in parents.chain([(path.len(), false)]) {
        let at = assets.join(&path[..end]);
        if fs::symlink_metadata(&at).is_ok_and(|meta| meta.is_dir() != dir) {
            remove(&at)?;
        }
    }
    Ok(())
}

/// Removes a link in the place of directory `dir`, which NSH makes itself.
pub(crate) fn unlink(dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_symlink() => remove(dir).map(drop),
        _ => Ok(()),
    }
}

/// The paths of `package`'s assets.
fn names(package: &Package) -> HashSet<&str> {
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
/// it, and in full) not to `keep`. The directories in it, each after the one it
/// is in.
fn prune(dir: &Path, keep: impl Fn(&str, &Path) -> bool) -> Result<Vec<PathBuf>, String> {
    let mut dirs = Vec::new();
    let mut pending = vec![(dir.to_owned(), String::new())];
    while let Some((dir, prefix)) = pending.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| failed(&dir, &e))? {
            let entry = entry.map_err(|e| failed(&dir, &e))?;
            let at = entry.path();
            let kind = entry.file_type().map_err(|e| failed(&at, &e))?;
            let name = entry.file_name();
            let path = format!("{prefix}{}", name.to_string_lossy());
            if kind.is_dir() {
                dirs.push(at.clone());
                pending.push((at, path + "/"));
            } else if !kind.is_file() || !keep(&path, &at) {
                remove(&at)?;
            }
        }
    }
    Ok(dirs)
}

/// Writes `data` to a file of this call's own in `dir`, then renames it to
/// `path`.
fn replace(dir: &Path, path: &Path, data: &[u8]) -> Result<(), String> {
    static PARTS: AtomicU64 = AtomicU64::new(0);
    let nonce = PARTS.fetch_add(1, Ordering::Relaxed);
    let part = dir.join(format!(".part-{}-{nonce}", std::process::id()));
    remove(&part)?;
    fs::write(&part, data)
        .and_then(|()| fs::rename(&part, path))
        .map_err(|e| {
            let _ = fs::remove_file(&part);
            failed(path, &e)
        })
}

/// Deletes what is at `path`: a link itself, not what it leads to. Whether
/// this did it: nothing is there, or another process was first, if not.
fn remove(path: &Path) -> Result<bool, String> {
    let gone = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
    let kind = match fs::symlink_metadata(path) {
        Ok(meta) => meta.file_type(),
        Err(e) if gone(&e) => return Ok(false),
        Err(e) => return Err(failed(path, &e)),
    };
    let removed = if kind.is_dir() {
        fs::remove_dir_all(path)
    } else {
        // A link to a directory is removed as one on Windows.
        fs::remove_file(path).or_else(|e| fs::remove_dir(path).map_err(|_| e))
    };
    match removed {
        Ok(()) => Ok(true),
        Err(e) if gone(&e) => Ok(false),
        Err(e) => Err(failed(path, &e)),
    }
}

fn failed(path: &Path, err: &io::Error) -> String {
    format!("{}: {err}", path.display())
}

#[cfg(test)]
mod tests {
    use nsh_package::{App, Contents, SecretKey, TrustStore, build, certify};

    use super::*;

    fn package() -> Package {
        let root = SecretKey::generate().unwrap();
        let release = SecretKey::generate().unwrap();
        let cert = certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
        let mut trust = TrustStore::new();
        trust.add_root(root.public());
        let app = App {
            id: "com.example.app".into(),
            name: "App".into(),
            version: "1.0.0".into(),
            build: 1,
        };
        let contents = (0..40).fold(Contents::new(app, "0;"), |contents, i| {
            contents.asset(format!("d{}/f{i}", i % 4), vec![i as u8; 100])
        });
        let bytes = build(&contents, &release, &cert).unwrap();
        Package::take(&mut trust.verify(&bytes, "v").unwrap())
    }

    fn directory(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nsh-assets-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// `dir` holds the assets and the mark, and nothing else.
    fn whole(dir: &Path, package: &Package) {
        for (path, data) in &package.assets {
            assert_eq!(&fs::read(dir.join("assets").join(path)).unwrap(), data);
        }
        assert!(intact(dir, &["assets"], package));
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, [COMPLETE, "assets"]);
    }

    /// Whatever a process that ended early left is used or removed.
    #[test]
    fn what_was_left_half_written_is_replaced() {
        let package = package();
        let dir = directory("left");
        for left in [
            &["assets"][..],
            &["assets/d0"],
            // A directory in a file's place, and those no file is in.
            &["assets/d1/f1", "assets/d4/more"],
        ] {
            for left in left {
                let left = dir.join(left);
                fs::create_dir_all(&left).unwrap();
                fs::write(left.join("f0"), b"half").unwrap();
            }
            write(&dir, &package).unwrap();
            whole(&dir, &package);
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn a_change_is_recent_for_a_step_of_the_clock() {
        let at = |ms: u64| Duration::from_millis(1_000_100 + ms);
        let recent = |changed, now| is_recent(changed, now, Duration::from_millis(50));
        assert!(recent(at(0), at(0)) && recent(at(0), at(49)));
        assert!(!recent(at(0), at(50)));
        // The clock was set back: by little, and by much.
        assert!(recent(at(49), at(0)));
        assert!(!recent(at(50), at(0)) && !recent(at(3_600_000), at(0)));
        // Whole seconds, as some disks tell.
        let second = Duration::from_secs(1000);
        assert!(recent(second, second + Duration::from_millis(1900)));
        assert!(!recent(second, second + Duration::from_secs(3)));
    }

    #[test]
    fn a_directory_in_the_place_of_the_mark_is_replaced() {
        let package = package();
        let dir = directory("mark");
        write(&dir, &package).unwrap();
        fs::remove_file(dir.join(COMPLETE)).unwrap();
        fs::create_dir_all(dir.join(COMPLETE).join("in")).unwrap();
        assert!(!intact(&dir, &["assets"], &package));
        write(&dir, &package).unwrap();
        whole(&dir, &package);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// As processes do, which no lock keeps apart: together for the first
    /// time, and together finding a change.
    #[test]
    fn several_write_the_same_at_once() {
        let package = package();
        let dir = directory("at-once");
        let at_once = || {
            let start = std::sync::Barrier::new(4);
            std::thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| {
                        start.wait();
                        if !intact(&dir, &["assets"], &package) {
                            write(&dir, &package).unwrap();
                        }
                    });
                }
            });
            // One that was late may have left its mark out of date.
            if !intact(&dir, &["assets"], &package) {
                write(&dir, &package).unwrap();
            }
            whole(&dir, &package);
        };
        for _ in 0..30 {
            at_once();
            fs::write(dir.join("assets/d1/f1"), b"changed").unwrap();
            at_once();
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// Windows renames no directory with an open file in it.
    #[test]
    fn a_change_beside_an_open_file_is_repaired() {
        let package = package();
        let dir = directory("open");
        write(&dir, &package).unwrap();
        let open = fs::File::open(dir.join("assets/d2/f2")).unwrap();
        fs::write(dir.join("assets/d1/f1"), b"changed").unwrap();
        assert!(!intact(&dir, &["assets"], &package));
        if write(&dir, &package).is_ok() {
            assert!(intact(&dir, &["assets"], &package));
        }
        drop(open);
        if !intact(&dir, &["assets"], &package) {
            write(&dir, &package).unwrap();
        }
        whole(&dir, &package);
        fs::remove_dir_all(&dir).unwrap();
    }
}
