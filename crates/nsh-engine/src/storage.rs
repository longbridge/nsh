//! The app's storage in a file (`nsh/storage` on the native platforms):
//! its entries as one JSON object in `storage.json`, and the changes since
//! it was last written in `storage.log` beside it, one line each, both
//! written on a thread of its own. A change is appended to the log; the
//! file is rewritten (to a temporary file, then renamed over it) only once
//! the log has grown past it, and when the storage is dropped, so one
//! change never costs a rewrite of every entry, and a crash leaves the old
//! file or the new one, with the log's whole changes. What the app removes
//! is still in them then: the file is also rewritten soon after a removal,
//! once the change is kept and answered ([`Journal::due`]), in steps
//! with other changes between them ([`Rewrite`]). One instance per
//! file in the process ([`FileStorage::open`]), which keeps the entries in
//! memory: an app reloaded before its writes reached the disk reads them
//! all the same.

use std::{
    collections::BTreeMap,
    io::{Error, Seek, Write},
    ops::Bound,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex, OnceLock, Weak},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use nsh_core::storage::{StorageBackend, StorageChange};
use tokio::sync::oneshot;

/// An app's storage kept in `storage.json` of a directory: the app's data
/// directory ([`crate::EngineConfig::data_dir`]), or one the embedding app
/// chooses.
pub struct FileStorage {
    path: PathBuf,
    /// The entries as changed so far, once read.
    entries: Mutex<Option<Loaded>>,
    /// Why the file could not be read, if so: changes stay in memory, never
    /// replacing what it holds.
    in_memory: OnceLock<Error>,
    writer: Mutex<Option<(Sender<Message>, JoinHandle<()>)>>,
}

/// What the writer thread is asked, in order.
enum Message {
    Change(StorageChange),
    /// To be told once the changes before it are on disk
    /// ([`StorageBackend::flush`]).
    Flush(oneshot::Sender<std::io::Result<()>>),
}

/// The storages open in this process, by path ([`FileStorage::open`]),
/// each until it is dropped and its writes are done.
static OPEN: Mutex<Vec<(PathBuf, Weak<FileStorage>)>> = Mutex::new(Vec::new());
/// Notified when a storage leaves [`OPEN`].
static CLOSED: std::sync::Condvar = std::sync::Condvar::new();

impl FileStorage {
    /// The storage in `dir/storage.json`: the one already open in this
    /// process, or a new one (the directory is made on the first write).
    pub fn open(dir: impl Into<PathBuf>) -> Arc<Self> {
        // By path, so that finding one upgrades no other: a reference taken
        // even briefly would move the other's last drop, which waits for
        // its writes, to this thread, after its owner thought it done.
        let path = dir.into().join("storage.json");
        let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        // One being dropped stays listed until its writer is done: a new
        // one waits for it, rather than reading files it is still writing
        // (and have its log removed under it).
        while let Some((_, storage)) = open.iter().find(|(p, _)| *p == path) {
            if let Some(storage) = storage.upgrade() {
                return storage;
            }
            open = CLOSED.wait(open).unwrap_or_else(|e| e.into_inner());
        }
        let storage = Arc::new(Self {
            path,
            entries: Mutex::new(None),
            in_memory: OnceLock::new(),
            writer: Mutex::new(None),
        });
        open.push((storage.path.clone(), Arc::downgrade(&storage)));
        storage
    }

    /// The file it keeps the entries in.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// The system's directory for apps' data, where each app keeps its own
/// under its id unless it names one (what the platforms give as
/// [`crate::EngineConfig::support_dir`]): Application Support on Apple platforms, `%APPDATA%` on
/// Windows, `$XDG_DATA_HOME` (`~/.local/share`) elsewhere. `None` on
/// Android, whose files directory only the platform knows, and without a
/// home directory.
#[doc(hidden)]
pub fn support_dir() -> Option<PathBuf> {
    support_dir_in(std::env::consts::OS, |name| {
        std::env::var_os(name).map(PathBuf::from)
    })
}

/// [`support_dir`] on `os` (`std::env::consts::OS`) with the environment
/// `env`.
fn support_dir_in(os: &str, env: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    let env = |name| env(name).filter(|v| !v.as_os_str().is_empty());
    match os {
        "android" => None,
        "macos" | "ios" => env("HOME").map(|home| home.join("Library/Application Support")),
        "windows" => env("APPDATA"),
        _ => env("XDG_DATA_HOME").or_else(|| env("HOME").map(|home| home.join(".local/share"))),
    }
}

/// The system's directory for what apps keep between runs that is not the
/// user's data, such as their logs: `$XDG_STATE_HOME` (`~/.local/state`) on
/// Linux, [`support_dir`] on the systems without one of its own and in a
/// Flatpak older than 1.13, which sets no `$XDG_STATE_HOME` and drops what
/// is written to the default. `None` without a home directory.
pub(crate) fn state_dir() -> Option<PathBuf> {
    state_dir_in(std::env::consts::OS, |name| {
        std::env::var_os(name).map(PathBuf::from)
    })
}

/// [`state_dir`] on `os` (`std::env::consts::OS`) with the environment
/// `env`.
fn state_dir_in(os: &str, env: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    if os != "linux" {
        return support_dir_in(os, env);
    }
    // The XDG specification has relative paths ignored, as empty ones are.
    if let Some(dir) = env("XDG_STATE_HOME").filter(|dir| dir.is_absolute()) {
        return Some(dir);
    }
    if env("FLATPAK_ID").is_some() {
        return support_dir_in(os, env);
    }
    env("HOME")
        .filter(|home| !home.as_os_str().is_empty())
        .map(|home| home.join(".local/state"))
}

/// The data directory `nsh.json` `"dataDir"` names (`template`), which the
/// desktop runners give the engine ([`crate::EngineConfig::data_dir`]): an
/// absolute path, or `${homeDir}` followed by one under this user's home
/// directory (`$HOME`; `%USERPROFILE%` on Windows). `None` for anything
/// else (a relative path, `..`, another `${...}`) and for `${homeDir}`
/// without a home: the app then keeps its data where it would without
/// `"dataDir"`, rather than somewhere relative to where it started.
pub fn resolve_data_dir(template: &str) -> Option<PathBuf> {
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = std::env::var_os(home)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    resolve_data_dir_in(template, home.as_deref())
}

/// [`resolve_data_dir`] with the home directory `home`.
fn resolve_data_dir_in(template: &str, home: Option<&Path>) -> Option<PathBuf> {
    const HOME: &str = "${homeDir}";
    let path = match template.strip_prefix(HOME) {
        Some("") => home?.to_path_buf(),
        Some(rest) => {
            let rest = Path::new(rest.strip_prefix(['/', '\\'])?);
            // Names only: a rooted rest (`//x`, `C:/x`, `\\srv\share`)
            // would make `join` replace the home directory.
            if !rest.components().all(|c| {
                matches!(
                    c,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                )
            }) {
                return None;
            }
            home?.join(rest)
        }
        None => PathBuf::from(template),
    };
    let rest = template.strip_prefix(HOME).unwrap_or(template);
    if rest.contains("${") || !path.is_absolute() {
        return None;
    }
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    Some(path)
}

/// The system's directory for caches: Caches on Apple platforms,
/// `%LOCALAPPDATA%` on Windows, `$XDG_CACHE_HOME` (`~/.cache`) elsewhere.
/// `None` on Android, whose cache directory only the platform knows, and
/// without a home directory: what [`crate::CacheLocation::System`] is
/// unless the platform resolves it itself.
pub(crate) fn cache_dir() -> Option<PathBuf> {
    cache_dir_in(std::env::consts::OS, |name| {
        std::env::var_os(name).map(PathBuf::from)
    })
}

/// [`cache_dir`] on `os` (`std::env::consts::OS`) with the environment `env`.
fn cache_dir_in(os: &str, env: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    let env = |name| env(name).filter(|v| !v.as_os_str().is_empty());
    match os {
        "android" => None,
        "macos" | "ios" => env("HOME").map(|home| home.join("Library/Caches")),
        "windows" => env("LOCALAPPDATA"),
        _ => env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|home| home.join(".cache"))),
    }
}

#[cfg(test)]
use crate::app_dir_name;

/// Why [`read`] found no entries.
#[derive(Debug)]
enum ReadError {
    /// The file could not be read: it may still hold the app's data, so it
    /// is left alone.
    Io(PathBuf, Error),
    /// The file was read but is no storage (not a JSON object of strings).
    Parse(String),
}

/// The log of the changes since `path` (`storage.json`) was last written:
/// `storage.log` beside it.
fn log_path(path: &Path) -> PathBuf {
    path.with_extension("log")
}

/// The entries as read, and how much of them is on disk.
#[derive(Debug, Default)]
struct Loaded {
    entries: BTreeMap<String, String>,
    /// The bytes of `storage.json`.
    file_len: u64,
    /// The bytes of the log's whole changes: what a crash left of a change
    /// being appended follows them, and is cut off before the next one.
    log_len: u64,
    /// Whether the files still hold a value the log removes.
    stale: bool,
}

/// `error` once more, for each one waiting to be told: an I/O error cannot
/// be cloned. The system's number is kept, which names it best.
fn again(error: &Error) -> Error {
    match error.raw_os_error() {
        Some(number) => Error::from_raw_os_error(number),
        None => Error::new(error.kind(), error.to_string()),
    }
}

/// The entries in `path` with the changes logged since applied, none when
/// there is no file. Each file is read once, so whether it is set aside
/// depends on that one read alone.
fn read(path: &Path) -> Result<Loaded, ReadError> {
    let mut loaded = match std::fs::read(path) {
        Ok(bytes) => Loaded {
            entries: serde_json::from_slice(&bytes)
                .map_err(|e| ReadError::Parse(format!("{}: {e}", path.display())))?,
            file_len: bytes.len() as u64,
            ..Loaded::default()
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Loaded::default(),
        Err(e) => return Err(ReadError::Io(path.to_owned(), e)),
    };
    let log = log_path(path);
    match std::fs::read(&log) {
        Ok(bytes) => (loaded.log_len, loaded.stale) = replay(&mut loaded.entries, &bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(ReadError::Io(log, e)),
    }
    Ok(loaded)
}

/// [`read`], setting a file that is no storage aside (`storage.json.corrupt`,
/// its log `storage.log.corrupt`) rather than letting the next write replace
/// what it held. The error comes with why the file may not be written, if
/// so: it is still there, unread.
fn read_or_set_aside(path: &Path) -> Result<Loaded, (String, Option<Error>)> {
    match read(path) {
        Ok(loaded) => Ok(loaded),
        // Only a file that reads but does not parse is set aside: one that
        // cannot be read now, even for a moment, may hold the app's data.
        Err(ReadError::Io(file, e)) => Err((
            format!("{}: {e}; it is kept in memory", file.display()),
            Some(e),
        )),
        Err(ReadError::Parse(e)) => {
            let aside = path.with_extension("json.corrupt");
            // The log's changes were made to the entries set aside: they go
            // with them, or the app would start from a part of them.
            let log = log_path(path);
            // The log first: one left without its file would replay over
            // none.
            let set_aside = match std::fs::rename(&log, log.with_extension("log.corrupt")) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => std::fs::rename(path, &aside),
            };
            Err(match set_aside {
                Ok(()) => (
                    format!("{e}; it was set aside as {}", aside.display()),
                    None,
                ),
                Err(rename) => (
                    format!("{e}; it could not be set aside ({rename}), so it is kept in memory"),
                    Some(rename),
                ),
            })
        }
    }
}

/// What is written to replace `path` or its log, beside them.
fn temporary(path: &Path) -> PathBuf {
    path.with_extension("json.tmp")
}

/// Writes `entries` to `path` (to a temporary file, then renamed over it),
/// returning its bytes.
fn write(path: &Path, entries: &BTreeMap<String, String>) -> std::io::Result<u64> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = temporary(path);
    let bytes = serde_json::to_vec(entries)?;
    let mut file = std::fs::File::create(&temporary)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    std::fs::rename(&temporary, path)?;
    sync_dir(path)?;
    Ok(bytes.len() as u64)
}

/// Makes the entries of `path`'s directory (a file renamed or made there)
/// last a power loss before what follows: the log is removed only after
/// the file written from it is there. Windows has no such step, and some
/// file systems (network, FUSE) refuse it: there it is up to them.
fn sync_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        use std::io::ErrorKind::{InvalidInput, Unsupported};
        match std::fs::File::open(dir)?.sync_all() {
            Err(e) if !matches!(e.kind(), InvalidInput | Unsupported) => return Err(e),
            _ => {}
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Applies `change` to `entries`, returning whether it removed a value.
fn apply(entries: &mut BTreeMap<String, String>, change: StorageChange) -> bool {
    match change {
        StorageChange::Set(key, value) => {
            entries.insert(key, value);
            false
        }
        StorageChange::Remove(key) => entries.remove(&key).is_some(),
        StorageChange::Clear => !std::mem::take(entries).is_empty(),
    }
}

/// Appends `change` to `out` as a line of the log: a JSON array,
/// `["set", key, value]`, `["remove", key]` or `["clear"]` (JSON strings
/// hold no raw line breaks).
fn encode(change: &StorageChange, out: &mut Vec<u8>) {
    let written = match change {
        StorageChange::Set(key, value) => serde_json::to_writer(&mut *out, &("set", key, value)),
        StorageChange::Remove(key) => serde_json::to_writer(&mut *out, &("remove", key)),
        StorageChange::Clear => serde_json::to_writer(&mut *out, &("clear",)),
    };
    written.expect("strings serialize");
    out.push(b'\n');
}

/// The change a line of the log holds, without its line break.
fn decode(line: &[u8]) -> Option<StorageChange> {
    let fields: Vec<String> = serde_json::from_slice(line).ok()?;
    let mut fields = fields.into_iter();
    let change = match (fields.next()?.as_str(), fields.next(), fields.next()) {
        ("set", Some(key), Some(value)) => StorageChange::Set(key, value),
        ("remove", Some(key), None) => StorageChange::Remove(key),
        ("clear", None, None) => StorageChange::Clear,
        _ => return None,
    };
    fields.next().is_none().then_some(change)
}

/// Applies the changes `log` holds to `entries`, up to the first line that
/// is not a whole change (one a crash cut short), returning the bytes of
/// those applied and whether they removed a value.
fn replay(entries: &mut BTreeMap<String, String>, log: &[u8]) -> (u64, bool) {
    let mut applied = 0;
    let mut removed = false;
    while let Some(end) = log[applied..].iter().position(|&b| b == b'\n') {
        let Some(change) = decode(&log[applied..applied + end]) else {
            break;
        };
        removed |= apply(entries, change);
        applied += end + 1;
    }
    (applied as u64, removed)
}

/// Changes logged before the file is rewritten however small it is.
const LOG_MIN: u64 = 64 * 1024;

/// How long after a removal the file is rewritten without the value: keys
/// removed one by one cost one rewrite.
const REMOVED_AFTER: Duration = Duration::from_secs(1);

/// The least time between two such rewrites of a file past [`LOG_MIN`]: an
/// app that keeps removing keys beside large values does not rewrite those
/// all the time.
const REMOVED_EVERY: Duration = Duration::from_secs(60);

/// About how much of the file such a rewrite writes at a time ([`Rewrite`]).
const REWRITE_STEP: usize = if cfg!(test) { 4 } else { 256 } * 1024;

/// How many times as long as a step took nothing follows it (at most
/// [`REMOVED_AFTER`]): changes in a row wait for few of the steps, however
/// slow the disk is.
const REWRITE_PAUSE: u32 = 9;

/// The entries on disk, which the writer thread keeps: `storage.json`
/// holds them as of its last write, and its log the changes since, one
/// line each. A change is appended to the log; the file is rewritten (and
/// the log removed) only once the log would grow past it, and past
/// [`LOG_MIN`]. So a change costs about twice its own bytes, however much
/// the other entries hold, where rewriting the file for each cost all of
/// them. A crash between writing the file and removing the log leaves both:
/// replaying the log gives each key it names the value logged last, so only
/// changes not answered yet ([`StorageBackend::flush`]) may be lost.
struct Journal {
    path: PathBuf,
    entries: BTreeMap<String, String>,
    file_len: u64,
    log_len: u64,
    /// The log, once opened to append to.
    log: Option<std::fs::File>,
    /// A write failed: the disk may hold less than the entries, or a part
    /// of a change after the log's, so the file is rewritten next.
    behind: bool,
    /// When to rewrite the file because it or the log holds a value since
    /// removed: after [`REMOVED_AFTER`], a large one [`REMOVED_EVERY`] apart.
    due: Option<Instant>,
    /// When the file was last rewritten for `due`.
    rewritten: Option<Instant>,
    /// That rewrite, while it is under way.
    rewrite: Option<Rewrite>,
}

/// A rewrite of the file in steps, with the changes made between them
/// appended to the log as ever. The file gets each entry as it is when its
/// turn comes, so with `since` applied it holds the entries, and so it does
/// with the whole log, which a crash before the last step leaves.
struct Rewrite {
    file: std::fs::File,
    len: u64,
    /// Goes into the file before the next entry.
    pending: Vec<u8>,
    /// The key of the last entry written, or begun.
    last: Option<String>,
    /// The bytes written of that entry's value, when that is not all.
    within: Option<usize>,
    /// The changes since it began, as lines of the log.
    since: Vec<u8>,
    stage: Stage,
    /// When to take the next step ([`REWRITE_PAUSE`]).
    next: Instant,
}

enum Stage {
    /// Writing the entries to the temporary file.
    Entries,
    /// Renaming that over the file.
    Rename,
    /// Leaving only `since` in the log.
    Log,
}

impl Rewrite {
    fn new(path: &Path, now: Instant) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Ok(Self {
            file: std::fs::File::create(temporary(path))?,
            len: 0,
            pending: vec![b'{'],
            last: None,
            within: None,
            since: Vec::new(),
            stage: Stage::Entries,
            next: now,
        })
    }

    /// Before `change` is applied: a value that is written in part ends
    /// there when it changes. `since` has the new one.
    fn meet(&mut self, change: &StorageChange) {
        let same = match change {
            StorageChange::Set(key, _) | StorageChange::Remove(key) => {
                self.last.as_ref() == Some(key)
            }
            StorageChange::Clear => true,
        };
        if same && self.within.take().is_some() {
            self.pending.push(b'"');
        }
    }

    /// The next [`REWRITE_STEP`] of the file, and whether it is the last.
    fn part(&mut self, entries: &BTreeMap<String, String>) -> (Vec<u8>, bool) {
        let mut out = std::mem::take(&mut self.pending);
        if let (Some(at), Some(key)) = (self.within.take(), &self.last) {
            self.within = push_value(&mut out, &entries[key], at);
        }
        let after = match &self.last {
            Some(key) => Bound::Excluded(key.as_str()),
            None => Bound::Unbounded,
        };
        let mut first = self.last.is_none();
        let mut last = None;
        let mut rest = entries.range::<str, _>((after, Bound::Unbounded));
        let done = loop {
            if self.within.is_some() || out.len() >= REWRITE_STEP {
                break false;
            }
            let Some((key, value)) = rest.next() else {
                break true;
            };
            if !std::mem::take(&mut first) {
                out.push(b',');
            }
            serde_json::to_writer(&mut out, key).expect("strings serialize");
            out.extend(b":\"");
            self.within = push_value(&mut out, value, 0);
            last = Some(key);
        };
        if let Some(key) = last {
            self.last = Some(key.clone());
        }
        if done {
            out.push(b'}');
        }
        (out, done)
    }
}

/// Appends `value` from `at` on to `out` as the rest of a JSON string, as
/// far as `out` has room in [`REWRITE_STEP`], returning where it stopped
/// when that is before the end.
fn push_value(out: &mut Vec<u8>, value: &str, at: usize) -> Option<usize> {
    let mut end = value.len().min(at + REWRITE_STEP.saturating_sub(out.len()));
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    let from = out.len();
    serde_json::to_writer(&mut *out, &value[at..end]).expect("strings serialize");
    // Without the quotes around the part.
    out.copy_within(from + 1.., from);
    out.truncate(out.len() - 2);
    if end < value.len() {
        return Some(end);
    }
    out.push(b'"');
    None
}

impl Journal {
    fn new(path: PathBuf, loaded: &Loaded) -> Self {
        Self {
            path,
            entries: loaded.entries.clone(),
            file_len: loaded.file_len,
            log_len: loaded.log_len,
            log: None,
            behind: false,
            due: loaded.stale.then(|| Instant::now() + REMOVED_AFTER),
            rewritten: None,
            rewrite: None,
        }
    }

    /// When [`Self::rewrite_due`] has something to do.
    fn next_step(&self) -> Option<Instant> {
        self.rewrite
            .as_ref()
            .map(|rewrite| rewrite.next)
            .or(self.due)
    }

    /// Takes the next step of rewriting the file, when it is time at `now`.
    fn rewrite_due(&mut self, now: Instant) -> std::io::Result<()> {
        if self.next_step().is_none_or(|next| now < next) {
            return Ok(());
        }
        if self.rewrite.is_none() {
            self.rewritten = Some(now);
            self.due = None;
        }
        let began = Instant::now();
        let stepped = self.step(now);
        if stepped.is_err() {
            // The log still holds every change, so they go on being
            // appended, even where the disk has no room for the whole file.
            self.abandon_rewrite(now);
            let log = std::fs::metadata(log_path(&self.path));
            self.behind |= !log.is_ok_and(|log| log.len() >= self.log_len);
        } else if let Some(rewrite) = &mut self.rewrite {
            let took = began.elapsed();
            rewrite.next = now + took + (took * REWRITE_PAUSE).min(REMOVED_AFTER);
        }
        stepped
    }

    /// Leaves the file as it is, to try again later.
    fn abandon_rewrite(&mut self, now: Instant) {
        self.due = Some(now + REMOVED_EVERY);
        if self.rewrite.take().is_some() {
            // What was written of it takes room the log may need.
            let _ = std::fs::remove_file(temporary(&self.path));
        }
    }

    fn step(&mut self, now: Instant) -> std::io::Result<()> {
        if self.behind {
            // The log does not hold every change.
            return self.compact();
        }
        let rewrite = match &mut self.rewrite {
            Some(rewrite) => rewrite,
            None => self.rewrite.insert(Rewrite::new(&self.path, now)?),
        };
        match rewrite.stage {
            Stage::Entries => {
                let (bytes, done) = rewrite.part(&self.entries);
                rewrite.file.write_all(&bytes)?;
                // Each step waits for its own bytes, not the last for all.
                rewrite.file.sync_data()?;
                rewrite.len += bytes.len() as u64;
                if done {
                    rewrite.stage = Stage::Rename;
                }
                Ok(())
            }
            Stage::Rename => {
                std::fs::rename(temporary(&self.path), &self.path)?;
                rewrite.stage = Stage::Log;
                sync_dir(&self.path)
            }
            Stage::Log => {
                // Closed: Windows replaces no open file.
                self.log = None;
                let log = log_path(&self.path);
                if rewrite.since.is_empty() {
                    match std::fs::remove_file(&log) {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                        _ => {}
                    }
                } else {
                    let temporary = temporary(&self.path);
                    let mut file = std::fs::File::create(&temporary)?;
                    file.write_all(&rewrite.since)?;
                    file.sync_all()?;
                    std::fs::rename(&temporary, &log)?;
                }
                self.file_len = rewrite.len;
                self.log_len = rewrite.since.len() as u64;
                self.rewrite = None;
                // A power loss may bring back the log just replaced, without
                // the changes appended from now on.
                let synced = sync_dir(&self.path);
                self.behind = synced.is_err();
                synced
            }
        }
    }

    /// Keeps `changes`, made to the entries as kept so far. When it
    /// succeeds, every change since the storage was opened is on disk.
    fn commit(&mut self, changes: impl IntoIterator<Item = StorageChange>) -> std::io::Result<()> {
        let mut lines = Vec::new();
        let mut removed = false;
        for change in changes {
            encode(&change, &mut lines);
            if let Some(rewrite) = &mut self.rewrite {
                rewrite.meet(&change);
            }
            removed |= apply(&mut self.entries, change);
        }
        if removed {
            let soon = Instant::now() + REMOVED_AFTER;
            let large = !self.entries.is_empty() && self.file_len > LOG_MIN;
            let due = match self.rewritten.filter(|_| large) {
                Some(last) => soon.max(last + REMOVED_EVERY),
                None => soon,
            };
            self.due = Some(self.due.map_or(due, |earlier| earlier.min(due)));
        }
        // Without a change, what failed before is tried again: a flush
        // asks whether it is on disk now.
        if lines.is_empty() && !self.behind {
            return Ok(());
        }
        if self.behind || self.log_len + lines.len() as u64 > self.file_len.max(LOG_MIN) {
            return self.compact();
        }
        let mut appended = self.append(&lines);
        if appended.is_err() && self.rewrite.is_some() {
            // It may have taken the last room on the disk.
            self.abandon_rewrite(Instant::now());
            self.log = None;
            appended = self.append(&lines);
        }
        if appended.is_err() {
            self.log = None;
            self.behind = true;
        } else if let Some(rewrite) = &mut self.rewrite {
            rewrite.since.extend(&lines);
        }
        appended
    }

    fn append(&mut self, lines: &[u8]) -> std::io::Result<()> {
        let log = match &mut self.log {
            Some(log) => log,
            None => {
                if let Some(dir) = self.path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .open(log_path(&self.path))?;
                // Cuts off what a crash left of a change.
                log.set_len(self.log_len)?;
                log.seek(std::io::SeekFrom::Start(self.log_len))?;
                // The log just made is kept with the changes in it.
                sync_dir(&self.path)?;
                self.log.insert(log)
            }
        };
        log.write_all(lines)?;
        log.sync_data()?;
        self.log_len += lines.len() as u64;
        Ok(())
    }

    /// Rewrites the file with the entries at once, and removes the log.
    fn compact(&mut self) -> std::io::Result<()> {
        self.log = None;
        // In place of one in steps, which has the same temporary file.
        self.rewrite = None;
        match write(&self.path, &self.entries) {
            Ok(len) => self.file_len = len,
            Err(e) => {
                // What was written of it takes room the log may need.
                let _ = std::fs::remove_file(temporary(&self.path));
                self.behind = true;
                return Err(e);
            }
        }
        // The changes written now are not in the log, which would replay
        // what a key held before them: they are kept only once it is gone,
        // for good (a power loss may bring back a file just removed).
        let removed = match std::fs::remove_file(log_path(&self.path)) {
            Ok(()) => sync_dir(&self.path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        self.behind = removed.is_err();
        if removed.is_ok() {
            self.log_len = 0;
            self.due = None;
        }
        removed
    }
}

/// Keeps the changes as they come, starting from `journal`'s entries, the
/// entries [`FileStorage`] had before the first of them, once per burst,
/// and answers the flushes in it with how that went; rewrites the file when
/// that is [`Journal::due`], after the answers, and when
/// the storage is dropped, leaving it alone on disk. It never reads the
/// file itself: a read failing here would turn into an empty storage
/// written over the app's entries.
fn run_writer(mut journal: Journal, messages: Receiver<Message>) {
    let failed = |e: &Error, path: &Path| {
        log::error!(target: "js", "the app's storage could not be written to {}: {e}", path.display());
    };
    loop {
        if let Err(e) = journal.rewrite_due(Instant::now()) {
            failed(&e, &journal.path);
        }
        let first = match journal.next_step() {
            Some(next) => match messages.recv_deadline(next) {
                Err(RecvTimeoutError::Timeout) => continue,
                message => message.ok(),
            },
            None => messages.recv().ok(),
        };
        let Some(first) = first else {
            break;
        };
        let mut flushes = Vec::new();
        let burst = std::iter::once(first)
            .chain(messages.try_iter())
            .filter_map(|message| match message {
                Message::Change(change) => Some(change),
                Message::Flush(answer) => {
                    flushes.push(answer);
                    None
                }
            });
        let kept = journal.commit(burst);
        if let Err(e) = &kept {
            failed(e, &journal.path);
        }
        for answer in flushes {
            // Nobody may wait for it any more: its app was closed.
            let _ = answer.send(kept.as_ref().map(|_| ()).map_err(again));
        }
    }
    if (journal.log_len > 0 || journal.behind)
        && let Err(e) = journal.compact()
    {
        failed(&e, &journal.path);
    }
}

impl FileStorage {
    /// The entries in `slot` (`self.entries`), read from the file the first
    /// time: empty when it could not be, with the error, and kept in memory
    /// from then on when the file may not be written.
    fn established<'a>(&self, slot: &'a mut Option<Loaded>) -> (&'a mut Loaded, Option<String>) {
        let mut error = None;
        if slot.is_none() {
            *slot = Some(match read_or_set_aside(&self.path) {
                Ok(read) => read,
                Err((e, unwritable)) => {
                    if let Some(why) = unwritable {
                        let _ = self.in_memory.set(why);
                    }
                    error = Some(e);
                    Loaded::default()
                }
            });
        }
        (slot.get_or_insert_with(Loaded::default), error)
    }
}

impl StorageBackend for FileStorage {
    fn load(&self) -> Result<BTreeMap<String, String>, String> {
        let mut slot = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        match self.established(&mut slot) {
            (_, Some(e)) => Err(e),
            (loaded, None) => Ok(loaded.entries.clone()),
        }
    }

    /// Hands `change` to the writer thread: the file is written after this
    /// returns, so an error writing it is logged and given to the next
    /// [`flush`](Self::flush), and the change stays in memory, written with
    /// the next.
    fn write(&self, change: StorageChange) -> Result<(), String> {
        // Held until the change is sent, so the writer gets the changes in
        // the order they were applied here.
        let mut slot = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        // A write before any load reads the file as a load would; what went
        // wrong is the load's to report, and the write goes on from there.
        let (loaded, _) = self.established(&mut slot);
        if self.in_memory.get().is_some() {
            apply(&mut loaded.entries, change);
            return Ok(());
        }
        let mut writer = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let (changes, _) = writer.get_or_insert_with(|| {
            // The entries as established before this change, which the
            // writer applies itself.
            let journal = Journal::new(self.path.clone(), loaded);
            let (tx, rx) = crossbeam_channel::unbounded();
            let thread = std::thread::Builder::new()
                .name("nsh-storage".into())
                .spawn(move || run_writer(journal, rx))
                .expect("the storage thread starts");
            (tx, thread)
        });
        apply(&mut loaded.entries, change.clone());
        // The writer only stops when this is dropped.
        let _ = changes.send(Message::Change(change));
        Ok(())
    }

    /// Asks the writer thread, after the changes sent so far. What failed
    /// before is written again first, so an error is about the disk now.
    fn flush(&self) -> Pin<Box<dyn Future<Output = std::io::Result<()>> + Send>> {
        if let Some(why) = self.in_memory.get() {
            return Box::pin(std::future::ready(Err(again(why))));
        }
        let writer = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let Some((messages, _)) = &*writer else {
            // Nothing was changed yet.
            return Box::pin(std::future::ready(Ok(())));
        };
        let (answer, kept) = oneshot::channel();
        // Sent now, not when first polled. Were the writer gone, `kept`
        // would fail: it only stops when this is dropped, or on a panic.
        let _ = messages.send(Message::Flush(answer));
        Box::pin(async move {
            kept.await
                .unwrap_or_else(|_| Err(Error::other("the storage's writer stopped")))
        })
    }
}

impl Drop for FileStorage {
    /// Waits for the last changes to be written, and the file rewritten
    /// with them.
    fn drop(&mut self) {
        let writer = self
            .writer
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some((changes, thread)) = writer {
            drop(changes);
            let _ = thread.join();
        }
        // No other is open at this path: `open` waits while this is listed.
        let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        open.retain(|(p, s)| *p != self.path || s.strong_count() > 0);
        drop(open);
        CLOSED.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty directory of its own under the test's temporary directory.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nsh-file-storage-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn keeps_entries_across_instances() {
        let dir = scratch("instances");
        let storage = FileStorage::open(&dir);
        assert!(storage.load().unwrap().is_empty());
        storage
            .write(StorageChange::Set("a".into(), "1".into()))
            .unwrap();
        storage
            .write(StorageChange::Set("b".into(), "2".into()))
            .unwrap();
        // A reload while the first is open shares its entries, written or not.
        let reloaded = FileStorage::open(&dir);
        assert!(Arc::ptr_eq(&storage, &reloaded));
        storage.write(StorageChange::Remove("a".into())).unwrap();
        assert_eq!(reloaded.load().unwrap().len(), 1);
        drop((storage, reloaded));
        let again = FileStorage::open(&dir);
        assert_eq!(
            again.load().unwrap(),
            BTreeMap::from([("b".to_owned(), "2".to_owned())])
        );
        again.write(StorageChange::Clear).unwrap();
        drop(again);
        assert!(FileStorage::open(&dir).load().unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_apps_data_dir_is_absolute_or_under_the_home_directory() {
        let home = std::env::temp_dir().join("home");
        let resolve = |template| resolve_data_dir_in(template, Some(&home));
        assert_eq!(resolve("${homeDir}/.myapp"), Some(home.join(".myapp")));
        assert_eq!(
            resolve("${homeDir}/.myapp/ui"),
            Some(home.join(".myapp/ui"))
        );
        assert_eq!(resolve("${homeDir}"), Some(home.clone()));
        let absolute = std::env::temp_dir().join("myapp");
        assert_eq!(
            resolve_data_dir_in(absolute.to_str().unwrap(), None),
            Some(absolute.clone())
        );
        // Refused: relative, other placeholders, `..`, a home that is not there.
        assert_eq!(resolve(".myapp"), None);
        assert_eq!(resolve("${homeDir}.myapp"), None);
        assert_eq!(resolve("${appId}/data"), None);
        assert_eq!(resolve("${homeDir}/${appId}"), None);
        assert_eq!(resolve("${homeDir}/../elsewhere"), None);
        // Refused: a rooted rest, which `join` takes for a replacement of
        // the home directory (not for a name under it).
        assert_eq!(resolve("${homeDir}//elsewhere"), None);
        #[cfg(windows)]
        {
            assert_eq!(resolve(r"${homeDir}/\\elsewhere"), None);
            assert_eq!(resolve("${homeDir}/C:/elsewhere"), None);
            assert_eq!(resolve(r"${homeDir}\\srv\share\x"), None);
            assert_eq!(resolve(r"${homeDir}/\\srv\share\x"), None);
        }
        assert_eq!(resolve_data_dir_in("${homeDir}/.myapp", None), None);
    }

    #[test]
    fn data_directories_follow_each_platform() {
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                vars.iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| PathBuf::from(v))
            }
        };
        let home = env(&[
            ("HOME", "/home/a"),
            ("APPDATA", r"C:\Users\a\AppData\Roaming"),
        ]);
        assert_eq!(
            support_dir_in("linux", home),
            Some(PathBuf::from("/home/a/.local/share"))
        );
        assert_eq!(
            support_dir_in(
                "linux",
                env(&[("XDG_DATA_HOME", "/data"), ("HOME", "/home/a")])
            ),
            Some(PathBuf::from("/data"))
        );
        // An empty variable counts as unset.
        assert_eq!(
            support_dir_in("linux", env(&[("XDG_DATA_HOME", ""), ("HOME", "/home/a")])),
            Some(PathBuf::from("/home/a/.local/share"))
        );
        let support = Some(PathBuf::from("/home/a/Library/Application Support"));
        assert_eq!(support_dir_in("macos", home), support);
        assert_eq!(support_dir_in("ios", home), support);
        assert_eq!(
            support_dir_in("windows", home),
            Some(PathBuf::from(r"C:\Users\a\AppData\Roaming"))
        );
        // Android's files directory is the platform's to give.
        assert_eq!(support_dir_in("android", home), None);
        assert_eq!(support_dir_in("linux", env(&[])), None);
    }

    // Unix only: `/state` is no absolute path on Windows.
    #[cfg(unix)]
    #[test]
    fn state_directories_are_their_own_on_linux_only() {
        let vars = |state: Option<&'static str>, home: Option<&'static str>| {
            move |name: &str| {
                match name {
                    "XDG_STATE_HOME" => state,
                    "XDG_DATA_HOME" => Some("/data"),
                    "HOME" => home,
                    "APPDATA" => Some("/appdata"),
                    _ => None,
                }
                .map(PathBuf::from)
            }
        };
        let home = Some("/home/a");
        let default = Some(PathBuf::from("/home/a/.local/state"));
        assert_eq!(
            state_dir_in("linux", vars(Some("/state"), home)),
            Some(PathBuf::from("/state"))
        );
        assert_eq!(state_dir_in("linux", vars(None, home)), default);
        // Empty and relative values count as unset.
        assert_eq!(state_dir_in("linux", vars(Some(""), home)), default);
        assert_eq!(state_dir_in("linux", vars(Some("state"), home)), default);
        assert_eq!(state_dir_in("linux", vars(None, None)), None);
        assert_eq!(state_dir_in("linux", vars(None, Some(""))), None);
        // A Flatpak names its own, or (before 1.13) keeps only its data.
        let flatpak = |state| {
            move |name: &str| match name {
                "FLATPAK_ID" => Some(PathBuf::from("com.example.notes")),
                _ => vars(state, home)(name),
            }
        };
        assert_eq!(
            state_dir_in("linux", flatpak(Some("/state"))),
            Some(PathBuf::from("/state"))
        );
        assert_eq!(
            state_dir_in("linux", flatpak(None)),
            Some(PathBuf::from("/data"))
        );
        // The others keep what they had, whatever the variable says.
        for os in ["macos", "ios", "windows", "android"] {
            assert_eq!(
                state_dir_in(os, vars(Some("/state"), home)),
                support_dir_in(os, vars(None, home)),
                "{os}"
            );
        }
    }

    #[test]
    fn cache_directories_follow_each_platform() {
        let vars = |vars: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                vars.iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| PathBuf::from(v))
            }
        };
        let home = vars(&[
            ("HOME", "/home/a"),
            ("LOCALAPPDATA", r"C:\Users\a\AppData\Local"),
        ]);
        assert_eq!(
            cache_dir_in("linux", home),
            Some(PathBuf::from("/home/a/.cache"))
        );
        assert_eq!(
            cache_dir_in(
                "linux",
                vars(&[("XDG_CACHE_HOME", "/c"), ("HOME", "/home/a")])
            ),
            Some(PathBuf::from("/c"))
        );
        assert_eq!(
            cache_dir_in("macos", home),
            Some(PathBuf::from("/home/a/Library/Caches"))
        );
        assert_eq!(
            cache_dir_in("windows", home),
            Some(PathBuf::from(r"C:\Users\a\AppData\Local"))
        );
        assert_eq!(cache_dir_in("android", home), None);
    }

    #[test]
    fn apps_get_directories_of_their_own() {
        assert_eq!(app_dir_name(Some("com.example.app")), "com.example.app");
        assert_eq!(app_dir_name(Some("..app")), "..app");
        assert_eq!(app_dir_name(None), "default");
        // An id that is no directory name cannot reach another directory.
        for id in [
            "", ".", "..", "../etc", "a/b", r"a\b", "a\0b", "C:", "C:x", "a:stream",
        ] {
            assert_eq!(app_dir_name(Some(id)), "default", "{id:?}");
        }
    }

    #[test]
    fn a_damaged_file_is_set_aside_not_replaced() {
        let dir = scratch("damaged");
        let file = dir.join("storage.json");
        std::fs::write(&file, b"{ not json").unwrap();
        // Its log goes with it: its changes were made to what it held.
        std::fs::write(dir.join("storage.log"), "[\"set\",\"b\",\"2\"]\n").unwrap();
        let storage = FileStorage::open(&dir);
        let error = storage.load().unwrap_err();
        assert!(!dir.join("storage.log").exists());
        assert!(dir.join("storage.log.corrupt").exists());
        assert!(error.contains("set aside"), "{error}");
        let aside = dir.join("storage.json.corrupt");
        assert_eq!(std::fs::read(&aside).unwrap(), b"{ not json");
        // The app goes on with new entries, and the old file is still there.
        storage
            .write(StorageChange::Set("a".into(), "1".into()))
            .unwrap();
        drop(storage);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), r#"{"a":"1"}"#);
        assert_eq!(std::fs::read(&aside).unwrap(), b"{ not json");
        // Values that are not strings are no storage either.
        let typed = scratch("typed");
        std::fs::write(typed.join("storage.json"), br#"{"n": 1}"#).unwrap();
        assert!(FileStorage::open(&typed).load().is_err());
        assert!(typed.join("storage.json.corrupt").exists());
    }

    #[test]
    fn reading_tells_a_damaged_file_from_one_that_cannot_be_read() {
        let dir = scratch("read-errors");
        let file = dir.join("storage.json");
        assert!(read(&file).unwrap().entries.is_empty());
        std::fs::write(&file, b"{ not json").unwrap();
        assert!(matches!(read(&file), Err(ReadError::Parse(_))));
        std::fs::remove_file(&file).unwrap();
        // A directory where the file should be reads as an I/O error.
        std::fs::create_dir(&file).unwrap();
        assert!(matches!(read(&file), Err(ReadError::Io(..))));
        // Which is never set aside: it may hold the app's data.
        let (error, unwritable) = read_or_set_aside(&file).unwrap_err();
        assert!(unwritable.is_some());
        assert!(error.contains("kept in memory"), "{error}");
        assert!(file.is_dir());
        assert!(!dir.join("storage.json.corrupt").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_writer_starts_from_the_loaded_entries() {
        let dir = scratch("writer-start");
        let file = dir.join("storage.json");
        std::fs::write(&file, br#"{"a":"1","b":"2"}"#).unwrap();
        let storage = FileStorage::open(&dir);
        assert_eq!(storage.load().unwrap().len(), 2);
        // The file changes under the storage after it was loaded: the writer
        // goes on from what was loaded, never from an empty storage.
        std::fs::write(&file, b"{ not json").unwrap();
        storage
            .write(StorageChange::Set("c".into(), "3".into()))
            .unwrap();
        storage
            .write(StorageChange::Set("a".into(), "first".into()))
            .unwrap();
        storage
            .write(StorageChange::Set("a".into(), "last".into()))
            .unwrap();
        storage.write(StorageChange::Remove("b".into())).unwrap();
        drop(storage);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            r#"{"a":"last","c":"3"}"#
        );
        assert!(!dir.join("storage.json.corrupt").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_write_before_a_load_keeps_the_files_entries() {
        let dir = scratch("write-first");
        let file = dir.join("storage.json");
        std::fs::write(&file, br#"{"a":"1"}"#).unwrap();
        let storage = FileStorage::open(&dir);
        storage
            .write(StorageChange::Set("b".into(), "2".into()))
            .unwrap();
        assert_eq!(storage.load().unwrap().len(), 2);
        drop(storage);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            r#"{"a":"1","b":"2"}"#
        );
        // A damaged file found by a write is set aside as a load sets it.
        std::fs::write(&file, b"{ not json").unwrap();
        let storage = FileStorage::open(&dir);
        storage
            .write(StorageChange::Set("c".into(), "3".into()))
            .unwrap();
        drop(storage);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), r#"{"c":"3"}"#);
        assert_eq!(
            std::fs::read(dir.join("storage.json.corrupt")).unwrap(),
            b"{ not json"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn an_unreadable_file_is_never_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("unreadable");
        let file = dir.join("storage.json");
        std::fs::write(&file, br#"{"kept":"yes"}"#).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o200)).unwrap();
        if std::fs::read(&file).is_ok() {
            // Root reads it anyway: nothing to check.
            return;
        }
        let storage = FileStorage::open(&dir);
        assert!(storage.load().is_err());
        storage
            .write(StorageChange::Set("a".into(), "1".into()))
            .unwrap();
        drop(storage);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), r#"{"kept":"yes"}"#);
    }

    #[test]
    fn a_failed_write_leaves_the_entries_in_memory() {
        // A file where the directory should be: nothing can be written.
        let dir = scratch("unwritable");
        let blocked = dir.join("file");
        std::fs::write(&blocked, b"").unwrap();
        let storage = FileStorage::open(blocked.join("app"));
        // Windows reads the path under a file as an absent file rather than
        // an error; either way nothing can be written there.
        #[cfg(not(windows))]
        assert!(storage.load().unwrap_err().contains("kept in memory"));
        #[cfg(windows)]
        let _ = storage.load();
        #[cfg(not(windows))]
        storage
            .write(StorageChange::Set("a".into(), "1".into()))
            .unwrap();
        #[cfg(windows)]
        let _ = storage.write(StorageChange::Set("a".into(), "1".into()));
        assert_eq!(
            storage.load().unwrap().get("a").map(String::as_str),
            Some("1")
        );
        drop(storage);
        assert!(!blocked.join("app").exists());
    }

    #[test]
    fn a_change_is_appended_not_rewritten_with_every_entry() {
        let dir = scratch("journal");
        let file = dir.join("storage.json");
        let log = dir.join("storage.log");
        let big = "x".repeat(1024 * 1024);
        let mut journal = Journal::new(file.clone(), &Loaded::default());
        // The first change is larger than the file and the log's minimum:
        // the file is written with it.
        journal
            .commit([StorageChange::Set("draft".into(), big.clone())])
            .unwrap();
        let written = std::fs::read(&file).unwrap();
        assert!(written.len() > big.len());
        assert!(!log.exists());
        // Small changes beside it only append their own line.
        for width in 0..100 {
            journal
                .commit([StorageChange::Set("width".into(), width.to_string())])
                .unwrap();
        }
        journal
            .commit([StorageChange::Remove("gone".into())])
            .unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), written);
        let logged = std::fs::metadata(&log).unwrap().len();
        assert!(logged < 4096, "{logged}");
        assert_eq!(journal.log_len, logged);
        // Read back, the file with the log replayed over it.
        let loaded = read(&file).unwrap();
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.entries["width"], "99");
        assert_eq!(loaded.log_len, logged);
        // Once the log would grow past the file, the file is rewritten.
        journal
            .commit([StorageChange::Set("draft".into(), big.clone() + "!")])
            .unwrap();
        assert!(!log.exists());
        assert_eq!(journal.log_len, 0);
        let loaded = read(&file).unwrap();
        assert_eq!(loaded.entries["draft"].len(), big.len() + 1);
        assert_eq!(loaded.entries["width"], "99");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_change_cut_short_by_a_crash_is_dropped_and_cut_off() {
        let dir = scratch("torn");
        let file = dir.join("storage.json");
        let log = dir.join("storage.log");
        std::fs::write(&file, br#"{"a":"1"}"#).unwrap();
        let whole = "[\"set\",\"b\",\"2\"]\n[\"clear\"]\n[\"set\",\"c\",\"3\"]\n";
        std::fs::write(&log, format!("{whole}[\"set\",\"d\",\"4")).unwrap();
        let loaded = read(&file).unwrap();
        assert_eq!(
            loaded.entries,
            BTreeMap::from([("c".to_owned(), "3".to_owned())])
        );
        assert_eq!(loaded.log_len, whole.len() as u64);
        // The next change goes after the whole ones, not after the part.
        let mut journal = Journal::new(file.clone(), &loaded);
        journal
            .commit([StorageChange::Set("e".into(), "5\n6".into())])
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            format!("{whole}[\"set\",\"e\",\"5\\n6\"]\n")
        );
        assert_eq!(read(&file).unwrap().entries.len(), 2);
        // A line that is no change (or holds more) ends the replay as well.
        for bad in [
            r#"["set","x"]"#,
            r#"["clear","x"]"#,
            r#"["move","x"]"#,
            "{}",
        ] {
            std::fs::write(&log, format!("{bad}\n[\"set\",\"y\",\"1\"]\n")).unwrap();
            let loaded = read(&file).unwrap();
            assert_eq!(loaded.log_len, 0, "{bad}");
            assert_eq!(loaded.entries.len(), 1, "{bad}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_log_left_beside_the_file_it_made_replays_to_the_same_entries() {
        // A crash after the file was rewritten, before its log was removed.
        let dir = scratch("left-log");
        let file = dir.join("storage.json");
        let log = "[\"set\",\"a\",\"1\"]\n[\"set\",\"b\",\"2\"]\n[\"remove\",\"a\"]\n\
                   [\"set\",\"a\",\"3\"]\n[\"clear\"]\n[\"set\",\"c\",\"4\"]\n";
        let mut entries = BTreeMap::from([("z".to_owned(), "0".to_owned())]);
        replay(&mut entries, log.as_bytes());
        std::fs::write(&file, serde_json::to_vec(&entries).unwrap()).unwrap();
        std::fs::write(dir.join("storage.log"), log).unwrap();
        assert_eq!(read(&file).unwrap().entries, entries);
        // Without a clear, the entries it never touched stay too.
        let log = "[\"set\",\"a\",\"1\"]\n[\"remove\",\"b\"]\n[\"set\",\"a\",\"2\"]\n";
        let mut entries = BTreeMap::from([
            ("b".to_owned(), "0".to_owned()),
            ("z".to_owned(), "0".to_owned()),
        ]);
        replay(&mut entries, log.as_bytes());
        std::fs::write(&file, serde_json::to_vec(&entries).unwrap()).unwrap();
        std::fs::write(dir.join("storage.log"), log).unwrap();
        assert_eq!(read(&file).unwrap().entries, entries);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What the files of the storage in `dir` hold.
    fn on_disk(dir: &Path) -> String {
        let read = |name| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        read("storage.json") + &read("storage.log")
    }

    fn set(key: &str, value: &str) -> StorageChange {
        StorageChange::Set(key.into(), value.into())
    }

    /// Waits until the files in `dir` no longer hold `value`.
    fn leaves_the_disk(dir: &Path, value: &str) {
        let until = Instant::now() + REMOVED_AFTER * 90;
        while on_disk(dir).contains(value) {
            assert!(Instant::now() < until, "still there: {}", on_disk(dir));
            std::thread::sleep(REMOVED_AFTER / 20);
        }
    }

    #[test]
    fn a_removed_value_leaves_the_disk_while_the_app_runs() {
        let dir = scratch("removed");
        let storage = FileStorage::open(&dir);
        storage.write(set("kept", "here")).unwrap();
        storage.write(set("token", "first")).unwrap();
        flushed(&storage).unwrap();
        assert!(on_disk(&dir).contains("first"));
        storage
            .write(StorageChange::Remove("token".into()))
            .unwrap();
        leaves_the_disk(&dir, "first");
        storage.write(StorageChange::Clear).unwrap();
        leaves_the_disk(&dir, "here");
        drop(storage);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An app killed right after a removal: the next run takes the value off
    /// the disk, once it changes something.
    #[test]
    fn a_value_removed_before_a_crash_leaves_the_disk_in_the_next_run() {
        let dir = scratch("removed-crash");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("storage.json"), r#"{"kept":"1","token":"first"}"#).unwrap();
        std::fs::write(dir.join("storage.log"), "[\"remove\",\"token\"]\n").unwrap();
        let storage = FileStorage::open(&dir);
        assert_eq!(storage.load().unwrap().len(), 1);
        storage.write(set("kept", "2")).unwrap();
        leaves_the_disk(&dir, "first");
        drop(storage);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Rewrites the file, which is due at `now`.
    fn rewrite(kept: &mut Journal, now: Instant) {
        kept.rewrite_due(now).unwrap();
        while let Some(rewrite) = &kept.rewrite {
            let next = rewrite.next;
            kept.rewrite_due(next).unwrap();
        }
    }

    /// Whenever the app ends during a rewrite, and whatever changes meanwhile,
    /// the files hold the entries.
    #[test]
    fn changes_during_a_rewrite_are_kept() {
        let dir = scratch("removed-meanwhile");
        let file = dir.join("storage.json");
        // A value of several steps, with characters of more than a byte and
        // ones JSON escapes.
        let large = "\u{1f600}\n\"é".repeat(REWRITE_STEP / 3);
        let during: [&dyn Fn(&str) -> StorageChange; 5] = [
            &|_| set("b", "changed"),
            &|_| StorageChange::Remove("b".into()),
            &|_| StorageChange::Clear,
            &|step| set(step, "new"),
            &|step| set("d", &step.repeat(REWRITE_STEP / 2)),
        ];
        for (number, change) in during.into_iter().enumerate() {
            for at in 0.. {
                let _ = std::fs::remove_dir_all(&dir);
                let mut kept = Journal::new(file.clone(), &Loaded::default());
                for (key, value) in [("a", "1"), ("b", &*large), ("c", ""), ("d", "4")] {
                    kept.commit([set(key, value)]).unwrap();
                }
                kept.commit([set("token", "gone"), StorageChange::Remove("token".into())])
                    .unwrap();
                let due = kept.due.unwrap();
                let mut steps = 0;
                loop {
                    if steps == at {
                        kept.commit([change(&format!("b{at}"))]).unwrap();
                        assert_eq!(read(&file).unwrap().entries, kept.entries);
                    }
                    let next = kept.rewrite.as_ref().map_or(due, |rewrite| rewrite.next);
                    kept.rewrite_due(next).unwrap();
                    steps += 1;
                    let read = read(&file).unwrap();
                    assert!(read.entries == kept.entries, "{number}, {at}, {steps}");
                    assert_eq!(read.log_len, kept.log_len);
                    if kept.rewrite.is_none() {
                        break;
                    }
                }
                assert!(!on_disk(&dir).contains("gone"));
                assert!(!temporary(&file).exists());
                // Changes go on being appended.
                kept.commit([set("e", "after")]).unwrap();
                assert!(read(&file).unwrap().entries == kept.entries);
                if at > steps {
                    assert!(steps >= 5, "{steps}");
                    break;
                }
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A change that cannot be appended during a rewrite is once that has
    /// given its room back.
    #[test]
    fn a_change_that_fails_during_a_rewrite_ends_it() {
        let dir = scratch("removed-full");
        let file = dir.join("storage.json");
        let mut kept = Journal::new(file.clone(), &Loaded::default());
        kept.commit([
            set("a", "1"),
            set("b", "2"),
            StorageChange::Remove("a".into()),
        ])
        .unwrap();
        kept.rewrite_due(kept.due.unwrap()).unwrap();
        assert!(kept.rewrite.is_some() && temporary(&file).exists());
        // Appending to a log open to read fails, as on a full disk.
        kept.log = Some(std::fs::File::open(log_path(&file)).unwrap());
        kept.commit([set("b", "3")]).unwrap();
        assert!(kept.rewrite.is_none() && !temporary(&file).exists());
        assert!(!kept.behind && !file.exists());
        assert_eq!(read(&file).unwrap().entries, kept.entries);
        let due = kept.due.unwrap();
        rewrite(&mut kept, due);
        assert_eq!(on_disk(&dir), r#"{"b":"3"}"#);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn removals_share_a_rewrite() {
        let dir = scratch("removed-often");
        let file = dir.join("storage.json");
        let mut kept = Journal::new(file.clone(), &read(&file).unwrap());
        // A change that removes nothing rewrites nothing.
        kept.commit([set("a", "1"), StorageChange::Remove("b".into())])
            .unwrap();
        assert!(kept.due.is_none());
        kept.commit([set("b", "2"), StorageChange::Remove("a".into())])
            .unwrap();
        let first = kept.due.unwrap();
        // A later one does not put it off.
        kept.commit([set("a", "3"), StorageChange::Remove("a".into())])
            .unwrap();
        assert_eq!(kept.due, Some(first));
        kept.rewrite_due(first - REMOVED_AFTER / 2).unwrap();
        assert!(kept.rewrite.is_none() && !file.exists());
        rewrite(&mut kept, first);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), r#"{"b":"2"}"#);
        assert!(kept.due.is_none() && !log_path(&file).exists());
        // Beside large values the next waits longer, unless nothing is left.
        kept.commit([set("large", &"x".repeat(LOG_MIN as usize))])
            .unwrap();
        kept.commit([set("a", "4"), StorageChange::Remove("a".into())])
            .unwrap();
        assert_eq!(kept.due, Some(first + REMOVED_EVERY));
        kept.commit([StorageChange::Clear]).unwrap();
        let last = kept.due.unwrap();
        assert!(last < first + REMOVED_EVERY);
        rewrite(&mut kept, last);
        assert_eq!(on_disk(&dir), "{}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The file cannot be rewritten, but the log can be appended to: changes
    /// are kept as before, and the rewrite is tried again.
    #[test]
    fn a_rewrite_that_fails_after_a_removal_leaves_the_log_in_use() {
        let dir = scratch("removed-failed");
        let file = dir.join("storage.json");
        let mut kept = Journal::new(file.clone(), &read(&file).unwrap());
        kept.commit([set("a", "1"), StorageChange::Remove("a".into())])
            .unwrap();
        // A directory where the temporary file goes.
        let blocked = dir.join("storage.json.tmp");
        std::fs::create_dir(&blocked).unwrap();
        let due = kept.due.unwrap();
        kept.rewrite_due(due).unwrap_err();
        assert_eq!(kept.due, Some(due + REMOVED_EVERY));
        kept.commit([set("b", "2")]).unwrap();
        assert_eq!(read(&file).unwrap().entries, kept.entries);
        std::fs::remove_dir(&blocked).unwrap();
        rewrite(&mut kept, due + REMOVED_EVERY);
        assert!(kept.due.is_none());
        assert_eq!(on_disk(&dir), r#"{"b":"2"}"#);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_write_is_caught_up_by_rewriting_the_file() {
        let dir = scratch("behind");
        let file = dir.join("storage.json");
        let mut journal = Journal::new(file.clone(), &Loaded::default());
        journal
            .commit([StorageChange::Set("a".into(), "1".into())])
            .unwrap();
        assert!(dir.join("storage.log").exists());
        // The log cannot be opened: a directory where it should be.
        journal.log = None;
        std::fs::remove_file(dir.join("storage.log")).unwrap();
        std::fs::create_dir(dir.join("storage.log")).unwrap();
        assert!(
            journal
                .commit([StorageChange::Set("b".into(), "2".into())])
                .is_err()
        );
        assert!(journal.behind);
        std::fs::remove_dir(dir.join("storage.log")).unwrap();
        // The next change rewrites the file with every change so far.
        journal
            .commit([StorageChange::Set("c".into(), "3".into())])
            .unwrap();
        assert!(!journal.behind);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            r#"{"a":"1","b":"2","c":"3"}"#
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn one_opened_while_another_is_dropped_waits_for_its_writes() {
        let dir = scratch("reopen");
        for round in 0..20 {
            let first = FileStorage::open(&dir);
            for i in 0..50 {
                first
                    .write(StorageChange::Set(format!("a{i}"), round.to_string()))
                    .unwrap();
            }
            let dropping = std::thread::spawn(move || drop(first));
            let second = FileStorage::open(&dir);
            second
                .write(StorageChange::Set(format!("b{round}"), "1".into()))
                .unwrap();
            dropping.join().unwrap();
            drop(second);
        }
        let entries = FileStorage::open(&dir).load().unwrap();
        assert_eq!(entries.len(), 70);
        assert!(
            entries
                .iter()
                .filter(|(k, _)| k.starts_with('a'))
                .all(|(_, v)| v == "19")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn small_changes_reach_the_file_when_the_storage_is_dropped() {
        let dir = scratch("dropped");
        let storage = FileStorage::open(&dir);
        storage
            .write(StorageChange::Set("big".into(), "x".repeat(200 * 1024)))
            .unwrap();
        for i in 0..50 {
            storage
                .write(StorageChange::Set("i".into(), i.to_string()))
                .unwrap();
        }
        drop(storage);
        assert!(!dir.join("storage.log").exists());
        let entries: BTreeMap<String, String> =
            serde_json::from_slice(&std::fs::read(dir.join("storage.json")).unwrap()).unwrap();
        assert_eq!(entries["i"], "49");
        assert_eq!(entries["big"].len(), 200 * 1024);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What [`StorageBackend::flush`] tells.
    fn flushed(storage: &FileStorage) -> std::io::Result<()> {
        let kept = storage.flush();
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(30), kept).await
            })
            .expect("answered")
    }

    #[test]
    fn a_flush_answers_once_the_changes_before_it_are_on_disk() {
        let dir = scratch("flush");
        let storage = FileStorage::open(&dir);
        // Nothing changed: nothing to write, nor a file made.
        flushed(&storage).unwrap();
        storage.load().unwrap();
        flushed(&storage).unwrap();
        assert!(!dir.join("storage.log").exists());
        for i in 0..20 {
            storage
                .write(StorageChange::Set("i".into(), i.to_string()))
                .unwrap();
            flushed(&storage).unwrap();
            // As the next launch would read it, were the app killed now.
            let entries = read(&dir.join("storage.json")).unwrap().entries;
            assert_eq!(entries["i"], i.to_string());
        }
        drop(storage);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_flush_tells_what_failed_until_it_is_written() {
        let dir = scratch("flush-failed");
        // No log can be made, nor the file: directories where they go.
        std::fs::create_dir(dir.join("storage.log")).unwrap();
        std::fs::create_dir(dir.join("storage.json.tmp")).unwrap();
        let mut journal = Journal::new(dir.join("storage.json"), &Loaded::default());
        assert!(
            journal
                .commit([StorageChange::Set("a".into(), "1".into())])
                .is_err()
        );
        // Without another change, it is tried again and still fails.
        assert!(journal.commit([]).is_err());
        // The file is written, but the next launch would still read what is
        // in the log's place: not kept yet.
        std::fs::remove_dir(dir.join("storage.json.tmp")).unwrap();
        assert!(journal.commit([]).is_err());
        std::fs::remove_dir(dir.join("storage.log")).unwrap();
        journal.commit([]).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("storage.json")).unwrap(),
            r#"{"a":"1"}"#
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_flush_tells_when_changes_only_stay_in_memory() {
        let dir = scratch("flush-in-memory");
        // A directory where the file should be cannot be read, so it is
        // never replaced.
        std::fs::create_dir(dir.join("storage.json")).unwrap();
        let storage = FileStorage::open(&dir);
        assert!(storage.load().is_err());
        storage
            .write(StorageChange::Set("a".into(), "1".into()))
            .unwrap();
        // The system's own error, which apps get the code of.
        let error = flushed(&storage).unwrap_err();
        assert!(error.raw_os_error().is_some(), "{error}");
        drop(storage);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
