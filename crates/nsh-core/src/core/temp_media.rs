//! Temporary files holding media bytes for players that open only a path.
//!
//! `<root>/<session>/<n>.<ext>`, beside `<root>/<session>.lock`: a core
//! holds that lock while its session lives, so a session whose lock can be
//! taken belonged to a process that died, and is swept. The lock file is
//! beside the directory so that it is locked before the directory exists
//! and outlives a removal that fails.

use std::{
    fs::{self, File, OpenOptions},
    hash::{BuildHasher, RandomState},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

const LOCK: &str = "lock";

/// Where the sessions of the app's cores are: in its cache directory, else
/// in a folder of its own in the system's temporary directory.
pub(super) fn root() -> PathBuf {
    if let Some(cache) = crate::cache_dir() {
        return cache.join("media");
    }
    // `/tmp` is shared: each user has a folder of their own.
    #[cfg(unix)]
    // SAFETY: `geteuid` has no preconditions.
    let name = format!("nsh-media-{}", unsafe { libc::geteuid() });
    #[cfg(not(unix))]
    let name = "nsh-media";
    std::env::temp_dir().join(name)
}

/// Removes, on a thread of its own, what dead processes left in [`root`].
pub(super) fn sweep_at_start() {
    let root = root();
    if root.symlink_metadata().is_err() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("nsh-media-sweep".into())
        .spawn(move || sweep(&root));
    if let Err(err) = spawned {
        log::warn!("media: cannot sweep the temporary files: {err}");
    }
}

/// The name of a session's directory.
fn session_name(hash: u64) -> String {
    format!("{hash:016x}")
}

/// Whether `lock` is named as a session's lock. [`root`] is in the app's
/// cache directory, where the app may keep folders and locks of its own.
fn is_session_lock(lock: &Path) -> bool {
    lock.extension().is_some_and(|e| e == LOCK)
        && lock
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| u64::from_str_radix(s, 16).is_ok_and(|hash| session_name(hash) == s))
}

/// Removes the sessions of `root` that no live core holds.
pub(super) fn sweep(root: &Path) {
    if !is_own_dir(root) {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let lock = entry.path();
        if !is_session_lock(&lock) || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let Ok(file) = OpenOptions::new().read(true).write(true).open(&lock) else {
            continue;
        };
        if matches!(try_lock(&file), Lock::Taken) {
            remove_session(&lock.with_extension(""), &lock);
        }
    }
}

fn remove_session(dir: &Path, lock: &Path) {
    match fs::remove_dir_all(dir) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => {
            log::debug!("media: a session stays for the next start: {err}");
        }
        _ => {
            let _ = fs::remove_file(lock);
        }
    }
}

/// Whether `path` is a directory, not a link to one, and this user's.
fn is_own_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // SAFETY: `geteuid` has no preconditions.
            meta.is_dir() && meta.uid() == unsafe { libc::geteuid() }
        }
        #[cfg(not(unix))]
        meta.is_dir()
    })
}

/// Makes directory `path` for this user alone.
fn create_private_dir(path: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), expect(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

enum Lock {
    Taken,
    Held,
    /// Files cannot be locked here: nothing is swept.
    Unsupported,
}

/// `File::try_lock` is unsupported on Android, though its kernel has
/// `flock` (#6222).
#[cfg(unix)]
fn try_lock(file: &File) -> Lock {
    use std::os::fd::AsRawFd;
    // SAFETY: `file` owns a valid descriptor for the whole call.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        Lock::Taken
    } else if io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock {
        Lock::Held
    } else {
        Lock::Unsupported
    }
}

#[cfg(not(unix))]
fn try_lock(file: &File) -> Lock {
    match file.try_lock() {
        Ok(()) => Lock::Taken,
        Err(fs::TryLockError::WouldBlock) => Lock::Held,
        Err(fs::TryLockError::Error(_)) => Lock::Unsupported,
    }
}

/// One core's temporary files. Its directory is made at the first write and
/// removed with the last of the core and its files.
pub(super) struct Session {
    root: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    dir: Option<Dir>,
    files: u64,
    /// Files that could not be removed yet: Windows keeps one a player has
    /// open.
    undeleted: Vec<PathBuf>,
}

struct Dir {
    path: PathBuf,
    _lock: File,
}

impl Session {
    pub(super) fn new(root: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            root,
            state: Mutex::default(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Writes `bytes` to a new file of extension `extension`.
    pub(super) fn write(self: &Arc<Self>, extension: &str, bytes: &[u8]) -> io::Result<TempFile> {
        let path = {
            let mut state = self.state();
            // The system may clear a cache directory while the app runs.
            if state.dir.as_ref().is_none_or(|d| !d.path.is_dir()) {
                state.dir = Some(self.create_dir()?);
            }
            state.files += 1;
            let dir = &state.dir.as_ref().expect("made above").path;
            dir.join(format!("{}.{extension}", state.files))
        };
        // Written with the state unlocked: the engine thread removes files
        // meanwhile.
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&path)?;
        let temp = TempFile {
            path,
            session: self.clone(),
        };
        file.write_all(bytes)?;
        Ok(temp)
    }

    fn create_dir(&self) -> io::Result<Dir> {
        if let Some(parent) = self.root.parent() {
            fs::create_dir_all(parent)?;
        }
        match create_private_dir(&self.root) {
            Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err),
            _ => {}
        }
        if !is_own_dir(&self.root) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the temporary media folder is not this user's directory",
            ));
        }
        let random = RandomState::new();
        for attempt in 0..8u32 {
            let name = session_name(random.hash_one((std::process::id(), attempt)));
            let path = self.root.join(name);
            let lock_path = path.with_extension(LOCK);
            let lock = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)?;
            // A sweep may take the new lock first, and remove the file.
            if matches!(try_lock(&lock), Lock::Held) || !lock_path.exists() {
                continue;
            }
            create_private_dir(&path)?;
            return Ok(Dir { path, _lock: lock });
        }
        Err(io::Error::other("cannot lock a temporary media session"))
    }

    fn remove(&self, path: &Path) {
        let mut state = self.state();
        let mut paths = std::mem::take(&mut state.undeleted);
        paths.push(path.to_owned());
        paths
            .retain(|p| fs::remove_file(p).is_err_and(|err| err.kind() != io::ErrorKind::NotFound));
        state.undeleted = paths;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap_or_else(|e| e.into_inner());
        if let Some(dir) = &state.dir {
            remove_session(&dir.path, &dir.path.with_extension(LOCK));
        }
    }
}

/// A temporary file, removed when dropped.
pub(super) struct TempFile {
    path: PathBuf,
    session: Arc<Session>,
}

impl TempFile {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        self.session.remove(&self.path);
    }
}

/// The extension of a file of media type `mime` holding `bytes`: players
/// may go by it. Only from this table, never from the page's text.
pub(super) fn extension(mime: &str, bytes: &[u8]) -> &'static str {
    let mime = mime.split(';').next().unwrap_or_default().trim();
    let mime = mime.to_ascii_lowercase();
    match mime.as_str() {
        "video/mp4" => "mp4",
        "video/x-m4v" => "m4v",
        "video/quicktime" => "mov",
        "video/webm" | "audio/webm" => "webm",
        "video/x-matroska" => "mkv",
        "video/x-msvideo" | "video/avi" => "avi",
        "video/ogg" | "application/ogg" => "ogv",
        "video/mp2t" => "ts",
        "video/3gpp" => "3gp",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/aac" => "aac",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/ogg" => "ogg",
        "audio/flac" => "flac",
        _ if mime.starts_with("video/") => "mp4",
        _ => sniff(bytes),
    }
}

fn sniff(bytes: &[u8]) -> &'static str {
    match bytes {
        [_, _, _, _, b'f', b't', b'y', b'p', b'q', b't', ..] => "mov",
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => "mp4",
        [0x1a, 0x45, 0xdf, 0xa3, ..] => "webm",
        [b'O', b'g', b'g', b'S', ..] => "ogv",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'A',
            b'V',
            b'I',
            b' ',
            ..,
        ] => "avi",
        [b'I', b'D', b'3', ..] => "mp3",
        _ => "bin",
    }
}
