//! `fs/promises`: capability-checked files. A call checks its path against
//! `capabilities.fs` (an `ERR_ACCESS_DENIED` rejection there) and its limits
//! (a `RangeError`, or `ERR_NSH_QUOTA_EXCEEDED` for the runtime's quotas)
//! by the path's text and the VM's resolved roots, without disk work; the
//! work then runs off the engine thread, confined to the granted root by a
//! cap-std `Dir`, so a symlink inside a root cannot lead a later operation
//! outside it. Browser hosts provide app-private virtual files through
//! `FileSystem`; the same Rust grant checks confine those requests to the
//! app’s data directory and intersect the manifest and host roots. Results
//! settle as core tasks.

use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
use crate::access::{fs_roots, in_root, resolved};
use crate::{
    access::{inside, lexical},
    element::{
        Callback, ClassDef, Exception, Held, Instance, JsError, JsHost, JsIn, JsKind, JsObject,
        JsOwned, JsValue, Later, PropError, Quotas, Ret, System, TsTypes, class, codes, module,
    },
};

/// The largest file `readFile` reads into memory: the largest one it returns
/// as text, and in a browser.
const MAX_READ: usize = 64 * 1024 * 1024;
/// The largest file `readFile` returns as bytes, past [`MAX_READ`] still in
/// the file: what a `Uint8Array` can be long, and an index QuickJS keeps
/// without a string.
#[cfg(not(target_arch = "wasm32"))]
const MAX_FILE: usize = i32::MAX as usize;
/// The files a VM's large arrays, and what was made of them, keep open.
#[cfg(not(target_arch = "wasm32"))]
const MAX_OPEN: usize = 64;
/// The most data one `writeFile` writes from memory: what `readFile` returns
/// as text too, so an app can read back every file it writes.
const MAX_WRITE: usize = MAX_READ;
/// Operations one VM may have outstanding.
const MAX_PENDING: usize = 1024;
/// File data one VM may hold in flight: data handed to `writeFile` until it
/// is written, and data read (contents and directory names) until JS takes
/// it.
const MAX_IN_FLIGHT: usize = 64 * 1024 * 1024;
/// The chunks of streams one VM may hold until they are written. Apart from
/// [`MAX_IN_FLIGHT`], so that a large read beside it does not fail a download
/// half way.
const MAX_STREAMED: usize = MAX_WRITE;
/// The [`Quotas`] kind of outstanding operations.
const PENDING: &str = "fs.pending";
/// The [`Quotas`] kind of bytes in flight.
const IN_FLIGHT: &str = "fs.bytes";
/// The [`Quotas`] kind of streams' chunks being written.
const STREAMED: &str = "fs.streamed";
/// The [`Quotas`] kind of streams' chunks a [`VirtualGrant`] gathers, at most
/// [`MAX_WRITE`] in one VM. Held as long as the download runs, so apart from
/// [`MAX_IN_FLIGHT`], which each of its reads takes whole.
#[cfg(any(target_arch = "wasm32", test))]
const GATHERED: &str = "fs.gathered";
/// What a read holds of the budget at a time past the size the file had
/// when it was opened.
#[cfg(not(target_arch = "wasm32"))]
const GROWTH: usize = 1024 * 1024;
/// The most entries and name bytes one `readdir` lists.
const MAX_ENTRIES: usize = 10_000;
const MAX_NAME_BYTES: usize = 1024 * 1024;
/// The name bytes a `readdir` holds of the budget ahead of listing them.
#[cfg(not(target_arch = "wasm32"))]
const NAME_BATCH: usize = 64 * 1024;

/// Promise-based files under the roots `capabilities.fs` grants. Every
/// failure rejects. I/O failures carry Node's `code` (`ENOENT`, `EEXIST`,
/// ...), `syscall` and `path`; a path no grant covers rejects with `code`
/// `ERR_ACCESS_DENIED` (`permission` `"fs"`, `resource` the path), a
/// platform without files with `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`, a
/// used-up quota with `ERR_NSH_QUOTA_EXCEEDED`.
#[module]
pub(crate) struct Fs;

#[module(flat, default)]
impl Fs {
    /// Reads at most 64 MiB as text. Omitted encoding returns Uint8Array, of
    /// at most 2 GiB (64 MiB in a browser): past 64 MiB the bytes stay in the
    /// file and are read as they are used, for which the file must not change,
    /// and `slice` gives the ones to have in memory. A runtime holds at most 64 MiB of file data in flight. Like every function
    /// here, it fails with an `Error & { code?: string; syscall?: string;
    /// path?: string }` (`error.code === "ENOENT"`).
    #[overload(fn(path: String) -> Vec<u8>)]
    #[overload(fn(path: String, encoding: Encoding) -> String)]
    pub(crate) fn read_file(
        path: String,
        encoding: Option<Encoding>,
        sys: System,
    ) -> Result<Later<Holding<FileData>>, JsError> {
        let grant = grant(&sys, &path, false)?;
        let pending = pending(&sys)?;
        let text = encoding.is_some();
        Ok(Later::new(async move {
            let _pending = pending;
            grant.read(&sys, text).await
        }))
    }

    /// Writes a string as UTF-8, bytes, or the chunks of an async iterable
    /// (a `fetch` response's `body`) as they come, replacing an existing
    /// regular file. A string, a buffer and each chunk are at most 64 MiB;
    /// the chunks together have no limit, but in a browser 64 MiB. A part of
    /// a larger file that `readFile` returned, whole or as a chunk, is copied
    /// from that file and has no limit. What a failed iterable gave before it
    /// failed stays in the file, as in Node; in a browser the file is left
    /// empty.
    pub(crate) fn write_file(
        path: String,
        data: WriteData,
        sys: System,
    ) -> Result<Later<()>, JsError> {
        let grant = grant(&sys, &path, true)?;
        let bytes = match data {
            WriteData::Chunks(chunks) => {
                let pending = pending(&sys)?;
                return Ok(Later::new(async move {
                    let _pending = pending;
                    let written = grant.write_chunks(&chunks, &sys.quotas).await;
                    if written.is_err() {
                        chunks.stop();
                    }
                    written
                }));
            }
            #[cfg(not(target_arch = "wasm32"))]
            WriteData::Whole(FileData::Pieces(pieces)) => {
                let pending = pending(&sys)?;
                return Ok(Later::new(async move {
                    let _pending = pending;
                    grant.write_pieces(pieces).await
                }));
            }
            WriteData::Whole(data) => data.into_bytes(grant.name())?,
        };
        let pending = pending(&sys)?;
        let held = sys
            .quotas
            .reserve(IN_FLIGHT, bytes.len(), MAX_IN_FLIGHT)
            .ok_or_else(in_flight_exceeded)?;
        Ok(Later::new(async move {
            let _held = (pending, held);
            grant.write(bytes).await
        }))
    }

    /// Lists a directory's names, sorted, or its entries with
    /// `{ withFileTypes: true }`; at most 10 000 entries.
    #[overload(fn(path: String, options: WithFileTypes) -> Vec<Instance<Dirent>>)]
    #[overload(fn(path: String, options: Option<ReaddirOptions>) -> Vec<String>)]
    pub(crate) fn readdir(
        path: String,
        options: Option<ReaddirOptions>,
        sys: System,
    ) -> Result<Later<Holding<Entries>>, JsError> {
        let types = options.and_then(|o| o.with_file_types).unwrap_or(false);
        let grant = grant(&sys, &path, false)?;
        let pending = pending(&sys)?;
        Ok(Later::new(async move {
            let _pending = pending;
            grant.entries(&sys.quotas, types).await
        }))
    }

    /// Whether the entry exists; a symlink exists even when its target is
    /// missing.
    pub(crate) fn exists(path: String, sys: System) -> Result<Later<bool>, JsError> {
        let grant = grant(&sys, &path, false)?;
        start(&sys, grant.exists())
    }

    /// Removes a file or a symlink itself, never its target.
    pub(crate) fn unlink(path: String, sys: System) -> Result<Later<()>, JsError> {
        let grant = grant(&sys, &path, true)?;
        start(&sys, grant.unlink())
    }

    /// Removes one empty directory.
    pub(crate) fn rmdir(path: String, sys: System) -> Result<Later<()>, JsError> {
        let grant = grant(&sys, &path, true)?;
        start(&sys, grant.rmdir())
    }

    /// Creates a directory (and its missing parents with
    /// `{ recursive: true }`).
    pub(crate) fn mkdir(
        path: String,
        options: Option<MakeDirectoryOptions>,
        sys: System,
    ) -> Result<Later<()>, JsError> {
        let recursive = options.as_ref().and_then(|o| o.recursive).unwrap_or(false);
        let mode = options.and_then(|o| o.mode);
        let grant = grant(&sys, &path, true)?;
        start(&sys, grant.mkdir(recursive, mode))
    }

    /// The entry's metadata, following a symlink.
    pub(crate) fn stat(path: String, sys: System) -> Result<Later<Stats>, JsError> {
        let grant = grant(&sys, &path, false)?;
        start(&sys, grant.stat(false))
    }

    /// The entry's metadata; a symlink's own.
    pub(crate) fn lstat(path: String, sys: System) -> Result<Later<Stats>, JsError> {
        let grant = grant(&sys, &path, false)?;
        start(&sys, grant.stat(true))
    }

    /// Moves an entry (a symlink itself, not its target).
    pub(crate) fn rename(from: String, to: String, sys: System) -> Result<Later<()>, JsError> {
        let source = grant(&sys, &from, true)?;
        let target = grant(&sys, &to, true)?;
        start(&sys, source.rename(target))
    }

    /// A symlink's target, as it is written.
    pub(crate) fn readlink(path: String, sys: System) -> Result<Later<String>, JsError> {
        let grant = grant(&sys, &path, false)?;
        start(&sys, grant.readlink())
    }
}

/// One outstanding operation of the VM's at most [`MAX_PENDING`].
fn pending(sys: &System) -> Result<Held, JsError> {
    sys.quotas.take(PENDING, MAX_PENDING).ok_or_else(|| {
        JsError::Error(format!(
            "fs exceeded the per-runtime outstanding host task limit of {MAX_PENDING}"
        ))
        .with_code(codes::QUOTA_EXCEEDED)
    })
}

/// `work` as an outstanding operation.
fn start<T: Ret + 'static>(
    sys: &System,
    work: impl Future<Output = Result<T, JsError>> + 'static,
) -> Result<Later<T>, JsError> {
    let pending = pending(sys)?;
    Ok(Later::new(async move {
        let _pending = pending;
        work.await
    }))
}

/// `readFile`'s encoding: UTF-8 text, as `"utf8"` or `{ encoding: "utf8" }`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Encoding;

impl JsValue for Encoding {
    fn ts_type(_types: &mut TsTypes) -> String {
        r#""utf8" | { encoding: "utf8" }"#.into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        let name = match value.kind() {
            JsKind::String => value.as_string(),
            JsKind::Object => {
                if let Some(key) = value.keys()?.into_iter().find(|k| k != "encoding") {
                    return Err(PropError(format!("unknown field `{key}`")));
                }
                value.field("encoding")?.get().as_string()
            }
            _ => None,
        };
        match name {
            Some(name) if matches!(name.to_ascii_lowercase().as_str(), "utf8" | "utf-8") => {
                Ok(Encoding)
            }
            _ => Err(value.expected(r#""utf8" (only UTF-8 text decoding is supported)"#)),
        }
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        Ok(JsOwned::new(host, host.new_string("utf8")?))
    }
}

/// A file's contents: UTF-8 text or bytes.
pub(crate) enum FileData {
    Text(String),
    Bytes(Vec<u8>),
    /// Parts of a large file that `readFile` returned, to write.
    #[cfg(not(target_arch = "wasm32"))]
    Pieces(crate::pieces::Pieces),
    /// A large file, read as JS uses its bytes.
    #[cfg(not(target_arch = "wasm32"))]
    Large(LargeFile),
    /// Bytes past what one `writeFile` writes, left uncopied: their length.
    TooLong(usize),
}

impl FileData {
    /// The bytes to write to `name`, at most [`MAX_WRITE`].
    fn into_bytes(self, name: &str) -> Result<Vec<u8>, JsError> {
        let len = match self {
            FileData::Text(text) if text.len() <= MAX_WRITE => return Ok(text.into_bytes()),
            FileData::Bytes(bytes) if bytes.len() <= MAX_WRITE => return Ok(bytes),
            FileData::Text(text) => text.len(),
            FileData::Bytes(bytes) => bytes.len(),
            #[cfg(not(target_arch = "wasm32"))]
            FileData::Pieces(pieces) => pieces.len() as usize,
            // Only `readFile` makes one.
            #[cfg(not(target_arch = "wasm32"))]
            FileData::Large(file) => file.file.len() as usize,
            FileData::TooLong(len) => len,
        };
        Err(too_long(name, len))
    }
}

/// A write of `len` bytes to `name` at once, past [`MAX_WRITE`].
fn too_long(name: &str, len: usize) -> JsError {
    JsError::Range(format!(
        "`{name}` write is {len} bytes, over the {MAX_WRITE}-byte fs.writeFile limit"
    ))
    .with_code("ERR_OUT_OF_RANGE")
}

/// A write past the VM's [`MAX_IN_FLIGHT`].
fn in_flight_exceeded() -> JsError {
    JsError::Error(format!(
        "fs exceeded the per-runtime limit of {MAX_IN_FLIGHT} bytes of file data in flight"
    ))
    .with_code(codes::QUOTA_EXCEEDED)
}

/// A chunk for `name` past what streams may hold in the VM.
fn streamed_exceeded(name: &str) -> JsError {
    JsError::Error(format!(
        "cannot write `{name}`: the runtime already holds {MAX_STREAMED} bytes of streamed file data"
    ))
    .with_code(codes::QUOTA_EXCEEDED)
}

/// What `writeFile` writes: all of it, or an async iterable's chunks.
pub(crate) enum WriteData {
    Whole(FileData),
    Chunks(Chunks),
}

impl JsValue for WriteData {
    fn ts_type(_types: &mut TsTypes) -> String {
        "string | Uint8Array | AsyncIterable<string | Uint8Array>".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        // Bytes are bytes even with a `Symbol.asyncIterator` of their own, as
        // in Node: it is only looked up on what is neither text nor bytes.
        let not_whole = match FileData::from_js(value) {
            Ok(data) => return Ok(WriteData::Whole(data)),
            Err(e) => e,
        };
        if value.kind() == JsKind::Object
            && let Some(pull) = value.host().chunk_puller(value.raw())?
        {
            let pull = JsOwned::new(value.host(), pull);
            if let Some(handle) = value.host().callback(pull.get().raw()) {
                return Ok(WriteData::Chunks(Chunks(Callback::from_handle(handle))));
            }
        }
        Err(not_whole)
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        match self {
            WriteData::Whole(data) => data.to_js(host),
            WriteData::Chunks(_) => Err(PropError("an iterable is only taken from JS".into())),
        }
    }
}

/// An async iterable's chunks: [`JsHost::chunk_puller`]'s function. The
/// iteration starts with the first chunk asked for, once the file is open,
/// so a path that does not open leaves the iterable unused.
#[derive(Debug)]
pub(crate) struct Chunks(Callback<bool, Step>);

/// A chunk to write.
enum Chunk {
    Bytes(Vec<u8>),
    /// Parts of large files, which are not in memory.
    #[cfg(not(target_arch = "wasm32"))]
    Pieces(crate::pieces::Pieces),
}

/// One result of the iterator.
enum Step {
    Done,
    Chunk(FileData),
    /// Not what an iterator gives, or no chunk to write.
    Wrong(PropError),
}

impl crate::element::CallbackRet for Step {
    fn ts_type(_types: &mut TsTypes) -> String {
        "IteratorResult<string | Uint8Array>".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        if value.kind() != JsKind::Object {
            return Ok(Step::Wrong(value.expected("an iterator result")));
        }
        let done = value.field("done")?;
        let over = match done.get().kind() {
            JsKind::Undefined | JsKind::Null => false,
            JsKind::Bool => done.get().as_bool() == Some(true),
            JsKind::Number => done.get().as_number().is_some_and(|n| n != 0.0),
            _ => true,
        };
        if over {
            return Ok(Step::Done);
        }
        Ok(<FileData as JsValue>::from_js(value.field("value")?.get())
            .map_or_else(Step::Wrong, Step::Chunk))
    }
}

impl Chunks {
    /// The next chunk to write to `name` (`None`: that was all), and what
    /// it holds of the budget; or what the iterable failed with.
    async fn next(
        &self,
        name: &str,
        quotas: &Quotas,
    ) -> Result<Option<(Chunk, Option<Held>)>, JsError> {
        let bytes = match self.0.call_async_traced(false).await {
            Ok(Step::Done) => return Ok(None),
            #[cfg(not(target_arch = "wasm32"))]
            Ok(Step::Chunk(FileData::Pieces(pieces))) => {
                return Ok(Some((Chunk::Pieces(pieces), None)));
            }
            Ok(Step::Chunk(data)) => data.into_bytes(name)?,
            Ok(Step::Wrong(e)) => return Err(JsError::Type(format!("writeFile chunk: {}", e.0))),
            Err(e) => return Err(rethrown(e)),
        };
        let held = quotas
            .reserve(STREAMED, bytes.len(), MAX_STREAMED)
            .ok_or_else(|| streamed_exceeded(name))?;
        Ok(Some((Chunk::Bytes(bytes), Some(held))))
    }

    /// Ends an iteration nobody goes on with, as leaving a `for await` does:
    /// a response's body stops downloading. Nothing once it ended by itself
    /// or before it began.
    fn stop(&self) {
        self.0.post(true);
    }
}

/// What an iterable threw, as `writeFile` rejects with it: its message, its
/// `name` (`"AbortError"`) and its `code`.
fn rethrown(e: Exception) -> JsError {
    let field = |key: &str| Some(e.thrown.as_ref()?.get(key)?.as_str()?.to_owned());
    let (name, code) = (field("name"), field("code"));
    let error = match name.as_deref() {
        Some("TypeError") => JsError::Type(e.message),
        Some("RangeError") => JsError::Range(e.message),
        Some("Error") | None => JsError::Error(e.message),
        Some(name) => JsError::Error(e.message).with("name", name),
    };
    match code {
        Some(code) => error.with_code(&code),
        None => error,
    }
}

/// A large file `readFile` returns.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct LargeFile {
    file: std::sync::Arc<crate::pieces::SourceFile>,
    quotas: Quotas,
}

/// Whether the app's JS engine has bytes that are read as they are used. nshs
/// has not.
#[cfg(not(target_arch = "wasm32"))]
fn reads_as_used() -> bool {
    use crate::runtime::runtime_info::{JsEngine, RuntimeInfo};
    crate::element::engine_context::<RuntimeInfo>()
        .is_none_or(|info| info.engine != Some(JsEngine::Nshs))
}

/// A VM's files open for [`LargeFile`]s: as many clones of it, each dropped
/// with its file, on whichever thread that is.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct OpenFiles(std::sync::Arc<()>);

#[cfg(not(target_arch = "wasm32"))]
impl crate::element::Local for OpenFiles {}

impl JsValue for FileData {
    fn ts_type(_types: &mut TsTypes) -> String {
        "string | Uint8Array".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        if let Some(text) = value.as_string() {
            return Ok(FileData::Text(text));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(pieces) = value.as_pieces() {
            return Ok(FileData::Pieces(pieces));
        }
        // Measured before the copy: a buffer far past the limit is refused
        // without one.
        if value.kind() == JsKind::Object
            && let Some(len) = value.field("byteLength")?.get().as_number()
            && len > MAX_WRITE as f64
        {
            return Ok(FileData::TooLong(len as usize));
        }
        value
            .as_bytes()
            .map(FileData::Bytes)
            .ok_or_else(|| value.expected("a string or Uint8Array"))
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        match self {
            FileData::Text(text) => text.to_js(host),
            FileData::Bytes(bytes) => bytes.to_js(host),
            #[cfg(not(target_arch = "wasm32"))]
            FileData::Large(LargeFile { file, quotas }) => Ok(JsOwned::new(
                host,
                host.new_file_bytes(file.clone(), quotas)?,
            )),
            #[cfg(not(target_arch = "wasm32"))]
            FileData::Pieces(_) => Err(PropError("parts of a file are only written".into())),
            FileData::TooLong(_) => Err(PropError("file data past the write limit".into())),
        }
    }
}

/// `mkdir`'s options.
#[derive(Debug, Clone, JsObject)]
#[prop(exact)]
pub(crate) struct MakeDirectoryOptions {
    /// Creates the missing parents too.
    recursive: Option<bool>,
    /// Permission bits for the new directories (e.g. `0o700`), before the
    /// process umask, as in Node. Unix only; ignored on Windows and the Web.
    mode: Option<u32>,
}

/// `readdir`'s options.
#[derive(Debug, Clone, JsObject)]
#[prop(exact)]
pub(crate) struct ReaddirOptions {
    /// Lists `Dirent`s instead of names.
    with_file_types: Option<bool>,
}

/// `readdir`'s options asking for `Dirent`s: the type of an overload.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WithFileTypes;

impl JsValue for WithFileTypes {
    fn ts_type(_types: &mut TsTypes) -> String {
        "{ withFileTypes: true }".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        match ReaddirOptions::from_js(value)?.with_file_types {
            Some(true) => Ok(WithFileTypes),
            _ => Err(value.expected("{ withFileTypes: true }")),
        }
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        ReaddirOptions {
            with_file_types: Some(true),
        }
        .to_js(host)
    }
}

/// A result holding part of the VM's in-flight budget until JS takes it.
pub(crate) struct Holding<T> {
    value: T,
    _held: Vec<Held>,
}

impl<T: Ret> Ret for Holding<T> {
    fn ts_type(types: &mut TsTypes) -> String {
        T::ts_type(types)
    }

    fn into_js<'a>(self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        // The budget is held until the value is JS's.
        let Holding { value, _held } = self;
        value.into_js(host)
    }

    fn classes(out: &mut Vec<&'static ClassDef>) {
        T::classes(out);
    }
}

/// What `readdir` lists.
pub(crate) enum Entries {
    Names(Vec<String>),
    Typed(Vec<Instance<Dirent>>),
}

impl Ret for Entries {
    fn ts_type(types: &mut TsTypes) -> String {
        format!(
            "{} | {}",
            <Vec<String> as Ret>::ts_type(types),
            <Vec<Instance<Dirent>> as Ret>::ts_type(types)
        )
    }

    fn into_js<'a>(self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        match self {
            Entries::Names(names) => names.into_js(host),
            Entries::Typed(entries) => entries.into_js(host),
        }
    }

    fn classes(out: &mut Vec<&'static ClassDef>) {
        <Vec<Instance<Dirent>> as Ret>::classes(out);
    }
}

/// An entry of a directory `readdir` lists with `{ withFileTypes: true }`.
#[class(interface)]
pub(crate) struct Dirent {
    name: String,
    directory: bool,
}

#[class]
impl Dirent {
    /// The entry's name.
    #[getter]
    pub(crate) fn name(&self) -> String {
        self.name.clone()
    }

    /// Whether it is a directory.
    pub(crate) fn is_directory(&self) -> bool {
        self.directory
    }
}

/// What `stat` and `lstat` tell of an entry.
#[class(interface)]
#[derive(Debug, Clone)]
pub(crate) struct Stats {
    size: f64,
    mode: u32,
    mtime_ms: f64,
    atime_ms: f64,
    birthtime_ms: f64,
    file: bool,
    directory: bool,
    symlink: bool,
}

/// Milliseconds since the Unix epoch (negative before it) as a time; the
/// epoch for no number.
fn time(millis: f64) -> std::time::SystemTime {
    let at = |seconds: f64| {
        let since = std::time::Duration::try_from_secs_f64(seconds).ok()?;
        if millis < 0.0 {
            std::time::UNIX_EPOCH.checked_sub(since)
        } else {
            std::time::UNIX_EPOCH.checked_add(since)
        }
    };
    let seconds = millis.abs() / 1000.0;
    // A file may have the last time the system tells (archives carry any),
    // which `f64` rounds past it: the one just before. Both are out of a
    // `Date`'s range.
    at(seconds)
        .or_else(|| at(seconds * (1.0 - 4.0 * f64::EPSILON)))
        .unwrap_or(std::time::UNIX_EPOCH)
}

#[class]
impl Stats {
    /// Its size in bytes.
    #[getter]
    pub(crate) fn size(&self) -> f64 {
        self.size
    }

    /// Its type and permission bits.
    #[getter]
    pub(crate) fn mode(&self) -> u32 {
        self.mode
    }

    /// When it was last modified, in milliseconds since the Unix epoch.
    #[getter]
    pub(crate) fn mtime_ms(&self) -> f64 {
        self.mtime_ms
    }

    /// When it was last accessed, in milliseconds since the Unix epoch.
    #[getter]
    pub(crate) fn atime_ms(&self) -> f64 {
        self.atime_ms
    }

    /// When it was created, in milliseconds since the Unix epoch.
    #[getter]
    pub(crate) fn birthtime_ms(&self) -> f64 {
        self.birthtime_ms
    }

    /// When it was last modified.
    #[getter]
    pub(crate) fn mtime(&self) -> std::time::SystemTime {
        time(self.mtime_ms)
    }

    /// When it was last accessed.
    #[getter]
    pub(crate) fn atime(&self) -> std::time::SystemTime {
        time(self.atime_ms)
    }

    /// When it was created.
    #[getter]
    pub(crate) fn birthtime(&self) -> std::time::SystemTime {
        time(self.birthtime_ms)
    }

    /// Whether it is a regular file.
    pub(crate) fn is_file(&self) -> bool {
        self.file
    }

    /// Whether it is a directory.
    pub(crate) fn is_directory(&self) -> bool {
        self.directory
    }

    /// Whether it is a symlink (only `lstat` tells).
    pub(crate) fn is_symbolic_link(&self) -> bool {
        self.symlink
    }
}

/// A checked path: the granted roots it is in (canonical, in the order
/// of the grants) and the path within each. The work opens the first that
/// exists, off the engine thread.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Grant {
    within: Vec<(PathBuf, PathBuf)>,
    /// A write creates its root when it does not exist yet.
    write: bool,
    name: String,
    /// The path as the call gave it (an error's `path`).
    path: String,
    /// The [`UPDATES`] a write is kept out of; none for a read.
    updates: Option<std::sync::Arc<Updates>>,
}

/// The directory in the app's data directory that NSH keeps installed updates
/// and their record in. Apps may read it and never write it, whatever
/// `capabilities.fs.write` grants: NSH runs what it finds there.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const UPDATES: &str = "updates";

/// Whether `path`, absolute, is the [`UPDATES`] of the data directory `data`,
/// or in it, or, when `moved`, above it. Told by what the disk has there, not
/// by the text; a link as the last component is itself.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn is_kept(data: &Path, path: &Path, moved: bool) -> bool {
    let change = if moved { Change::Moved } else { Change::Made };
    Updates::of(data).hold(&unlinked(path), change)
}

/// `path` with its links resolved but the last component, when that is one.
#[cfg(not(target_arch = "wasm32"))]
fn unlinked(path: &Path) -> PathBuf {
    let link = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink());
    let real = match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if link => resolved(parent).map(|p| p.join(name)),
        _ => resolved(path),
    };
    // Nothing can be written through what the disk does not resolve: its text
    // is enough.
    real.unwrap_or_else(|_| lexical(path))
}

/// The places of a data directory's [`UPDATES`]: itself, and when a link is on
/// the way to it or in its place, every such link and where they lead, there
/// already or not.
#[cfg(not(target_arch = "wasm32"))]
struct Updates(Vec<Place>);

/// What an operation does to the entry at its path.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, PartialEq)]
enum Change {
    /// Makes or writes it.
    Made,
    /// Removes it: a link or a mounted volume, or a directory with nothing in it.
    Removed,
    /// Moves it with all that is below, or puts another in its place.
    Moved,
}

/// A place of [`Updates`].
#[cfg(not(target_arch = "wasm32"))]
struct Place {
    /// Its components, as they are and [`folded`].
    parts: Vec<(std::ffi::OsString, String)>,
    /// Not what is below it: only the entry must stay.
    alone: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Place {
    fn new(path: &Path, alone: bool) -> Self {
        let parts = from_root(path).components();
        let parts = parts.map(|part| (part.as_os_str().to_owned(), folded(part)));
        Self {
            parts: parts.collect(),
            alone,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Updates {
    fn of(data: &Path) -> Self {
        if !data.is_absolute() {
            return Self(Vec::new());
        }
        let updates = resolved(data)
            .unwrap_or_else(|_| lexical(data))
            .join(UPDATES);
        let (links, end) = links_on(&data.join(UPDATES));
        let target = match crate::access::canonicalize(&updates) {
            Ok(target) => Some(target),
            // What a link leads to may be made while the app runs.
            Err(_) if !links.is_empty() => match (end.parent(), end.file_name()) {
                (Some(parent), Some(name)) => {
                    Some(resolved(parent).map_or_else(|_| end.clone(), |p| p.join(name)))
                }
                _ => None,
            },
            Err(_) => None,
        };
        let target = target.filter(|target| *target != updates);
        let places = [updates].into_iter().chain(target);
        let places = places.map(|path| Place::new(&path, false));
        Self(places.chain(links).collect())
    }

    /// Those of the app of `sys`, found once while it runs, as its [`Roots`]
    /// are: it cannot make a link, nor move one or anything else to where
    /// they are or above.
    fn kept(sys: &System) -> Option<std::sync::Arc<Self>> {
        let data = sys.data_dir.as_ref()?;
        let known = sys.locals.get::<KnownUpdates>();
        let mut known = known.0.borrow_mut();
        Some(known.get_or_insert_with(|| Self::of(data).into()).clone())
    }

    /// Whether `real`, with its links resolved, is there or below, or, when
    /// moved, above.
    fn hold(&self, real: &Path, change: Change) -> bool {
        let real = from_root(real);
        #[cfg(windows)]
        if self.hold_mounted(real, change) {
            return true;
        }
        self.0.iter().any(|kept| {
            let mut parts = real.components();
            for (name, fold) in &kept.parts {
                match parts.next() {
                    Some(part) if part.as_os_str() == name || folded(part) == *fold => {}
                    Some(_) => return false,
                    None => return change == Change::Moved,
                }
            }
            !kept.alone || (change != Change::Made && parts.next().is_none())
        })
    }

    /// [`Self::hold`] for a path on a share that leads to the drive they are
    /// on: a WSL distribution shows `C:` as its directory `/mnt/c`, or where
    /// its `wsl.conf` says, and such a path does not resolve to the drive's.
    /// So it is told by the text: a directory `c`, at any depth, and the rest
    /// of the path in it. A short name, which has a `~`, may be any name there.
    #[cfg(windows)]
    fn hold_mounted(&self, real: &Path, change: Change) -> bool {
        use std::path::{Component, Prefix};
        let mut parts = real.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return false;
        };
        if !matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)) {
            return false;
        }
        let names: Vec<String> = parts
            .filter(|part| matches!(part, Component::Normal(_)))
            .map(folded)
            .collect();
        self.0.iter().any(|kept| {
            // The drive (`C:`, `\\?\C:`), its root, and the names in it.
            let alone = kept.alone;
            let [(_, drive), _, kept @ ..] = kept.parts.as_slice() else {
                return false;
            };
            let Some(drive) = drive.strip_suffix(':').and_then(|d| d.chars().last()) else {
                return false;
            };
            names.iter().enumerate().any(|(at, name)| {
                let below = &names[at + 1..];
                // Linux does not move the directory a drive is mounted at.
                let reaches = match below.len().cmp(&kept.len()) {
                    std::cmp::Ordering::Less => change == Change::Moved && !below.is_empty(),
                    std::cmp::Ordering::Equal => !alone || change != Change::Made,
                    std::cmp::Ordering::Greater => !alone,
                };
                name.chars().eq([drive])
                    && reaches
                    && below
                        .iter()
                        .zip(kept)
                        .all(|(name, (_, fold))| name == fold || name.contains('~'))
            })
        })
    }
}

/// `path`, absolute, by the name it has from `/`. macOS has every file below
/// `/.nofollow` too, and the user's files under the path of their volume;
/// resolving a path leaves both.
#[cfg(not(target_arch = "wasm32"))]
fn from_root(path: &Path) -> &Path {
    // The letter after the first `/` tells that most paths are plain.
    #[cfg(target_vendor = "apple")]
    if !matches!(
        path.as_os_str().as_encoded_bytes(),
        [_, b'.' | b'S' | b's', ..]
    ) {
        return path;
    }
    #[cfg(target_vendor = "apple")]
    let path = ["/.nofollow", "/System/Volumes/Data"]
        .iter()
        .fold(path, |path, root| {
            use std::os::unix::ffi::OsStrExt;

            let bytes = path.as_os_str().as_bytes();
            match bytes.split_at_checked(root.len()) {
                Some((start, rest)) if start.eq_ignore_ascii_case(root.as_bytes()) => match rest {
                    [] => Path::new("/"),
                    [b'/', ..] => Path::new(std::ffi::OsStr::from_bytes(rest)),
                    _ => path,
                },
                _ => path,
            }
        });
    path
}

/// The links that are followed from the root to `path`, which is absolute, each
/// in the resolved directory it is in, and where they lead to in the end. One
/// that has the name of where it leads is there alone: with what is below, it
/// would be all there is. `/home` of macOS is one by [`from_root`], and so is a
/// folder of Windows that a volume without a drive letter is mounted in.
#[cfg(not(target_arch = "wasm32"))]
fn links_on(path: &Path) -> (Vec<Place>, PathBuf) {
    use std::path::Component;
    let reversed = |path: &Path| -> Vec<PathBuf> {
        let parts = path.components().rev();
        parts.map(|part| part.as_os_str().into()).collect()
    };
    let mut links = Vec::new();
    let mut hops = 0;
    let mut current = PathBuf::new();
    let mut rest = reversed(path);
    while let Some(part) = rest.pop() {
        match part.components().next() {
            None | Some(Component::CurDir) => {}
            Some(Component::ParentDir) => {
                current.pop();
            }
            // From its start again when it is a root.
            Some(Component::Prefix(_) | Component::RootDir) => current.push(part),
            Some(Component::Normal(_)) => {
                let next = current.join(&part);
                match std::fs::read_link(&next) {
                    Ok(target) if hops < MAX_LINK_HOPS => {
                        hops += 1;
                        rest.extend(reversed(&target));
                        let folder = resolved(&current).unwrap_or_else(|_| current.clone());
                        let leads = folder.join(target);
                        let link = folder.join(part);
                        // By the text, the disk is not asked: the walk goes on
                        // there, and has any link it finds by the same name.
                        let plain = from_root(&leads);
                        let own = plain.as_os_str() != leads.as_os_str() && plain == link;
                        #[cfg(windows)]
                        let own = own || is_mounted_at(&leads, &link);
                        links.push(Place::new(&link, own));
                    }
                    _ => current = next,
                }
            }
        }
    }
    (links, current)
}

/// Whether `leads`, where `link` leads, is on a volume that has no name but the
/// folder `link` it is mounted in: its link names it by an id (`\\?\Volume{…}\`),
/// and what is on it resolves to a path below the folder.
#[cfg(windows)]
fn is_mounted_at(leads: &Path, link: &Path) -> bool {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = leads.components().next() else {
        return false;
    };
    matches!(prefix.kind(), Prefix::Verbatim(_))
        && crate::access::canonicalize(leads).is_ok_and(|at| {
            let mut at = at.components().map(folded);
            link.components()
                .map(folded)
                .all(|part| at.next() == Some(part))
        })
}

/// [`Updates::kept`] of one VM.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct KnownUpdates(std::cell::RefCell<Option<std::sync::Arc<Updates>>>);

#[cfg(not(target_arch = "wasm32"))]
impl crate::element::Local for KnownUpdates {}

/// `part` of a path as disks that ignore case compare names, and as Windows
/// reads them.
#[cfg(not(target_arch = "wasm32"))]
fn folded(part: std::path::Component<'_>) -> String {
    let name = part.as_os_str().to_string_lossy().to_uppercase();
    #[cfg(windows)]
    if matches!(part, std::path::Component::Normal(_)) {
        let name = name.split(':').next().unwrap_or_default();
        return name.trim_end_matches(['.', ' ']).to_owned();
    }
    #[cfg(windows)]
    if matches!(part, std::path::Component::Prefix(_)) {
        return plain_prefix(name);
    }
    name
}

/// The prefix `name` (upper case) of a Windows path without its `\\?\`, which
/// a resolved path keeps when it may not go without: when it is long, say.
#[cfg(any(windows, test))]
fn plain_prefix(name: String) -> String {
    match name.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => name.strip_prefix(r"\\?\").unwrap_or(&name).to_owned(),
    }
}

/// Whether a disk may have an entry under `name` that [`Updates::hold`] does not
/// see is the same: one with characters that a disk ignores or writes in another
/// way, or a short name that Windows made, which has a `~`. What else Windows
/// reads as the same name is [`folded`].
#[cfg(not(target_arch = "wasm32"))]
fn has_other_names(name: &std::ffi::OsStr) -> bool {
    let name = name.as_encoded_bytes();
    !name.is_ascii() || name.contains(&b'~')
}

/// The error of a write into [`UPDATES`], until [`Grant::error`] names it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
struct Kept;

#[cfg(not(target_arch = "wasm32"))]
impl std::fmt::Display for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "`{UPDATES}` in the data directory holds installed updates, which are not the app's to change"
        )
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl std::error::Error for Kept {}

/// One VM's granted roots, resolved: the canonical form of each root path
/// (the anchors and the manifest's root expanded), made the first time a
/// call names it. A root's place does not move while the VM runs; what is
/// in it is never cached.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Roots(std::cell::RefCell<rustc_hash::FxHashMap<PathBuf, Option<PathBuf>>>);

#[cfg(not(target_arch = "wasm32"))]
impl crate::element::Local for Roots {}

#[cfg(not(target_arch = "wasm32"))]
impl Roots {
    /// Root `raw` of the manifest or the host grant: its expanded form and
    /// its canonical one (`None`: it names no root).
    fn get(&self, sys: &System, raw: &str) -> Option<(PathBuf, PathBuf)> {
        let data = sys.data_dir.clone().unwrap_or_default();
        let expanded = sys.paths.resolve_root(raw, &data).ok()?;
        let expanded = lexical(&expanded);
        let canonical = self
            .0
            .borrow_mut()
            .entry(expanded.clone())
            .or_insert_with(|| resolved(&expanded).ok())
            .clone()?;
        Some((expanded, canonical))
    }
}

/// The local files the user handed the app in its run: pasted into an
/// input or dropped on a view whose handler got them (`onPaste`'s and
/// `onFileDrop`'s `uris`). Each is readable at its exact path, as the user
/// chose it, whatever `capabilities.fs.read` declares: the path as the
/// event named it and its resolved form, and what that names (a file's
/// contents, a folder's own listing), never what is beside or below it.
/// Never written; forgotten when the VM goes.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct UserFiles(std::cell::RefCell<Vec<(PathBuf, PathBuf)>>);

#[cfg(not(target_arch = "wasm32"))]
impl crate::element::Local for UserFiles {}

/// The most files [`UserFiles`] keeps: the oldest go first.
#[cfg(not(target_arch = "wasm32"))]
const MAX_USER_FILES: usize = 4096;

/// The engine's shared [`crate::access::MediaFiles`] bound to this VM's
/// [`crate::element::Locals`], so run-scoped user file, folder and save
/// grants also cover local media sources and are cleared when the VM exits
/// or reloads.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct BoundMediaFiles(std::cell::RefCell<Option<std::sync::Arc<crate::access::MediaFiles>>>);

#[cfg(not(target_arch = "wasm32"))]
impl BoundMediaFiles {
    fn clear(&self) {
        if let Some(files) = self.0.borrow_mut().take() {
            files.clear_user_grants();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for BoundMediaFiles {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl crate::element::Local for BoundMediaFiles {
    fn close(&self) {
        self.clear();
    }
}

/// Binds `files` to a VM's [`crate::element::Locals`], clearing any prior
/// user grants immediately and again when the VM's locals close or drop.
#[doc(hidden)]
pub fn bind_media_files(
    locals: &crate::element::Locals,
    files: std::sync::Arc<crate::access::MediaFiles>,
) {
    #[cfg(target_arch = "wasm32")]
    let _ = (locals, files);
    #[cfg(not(target_arch = "wasm32"))]
    {
        files.clear_user_grants();
        let bound = locals.get::<BoundMediaFiles>();
        if let Some(previous) = bound.0.borrow_mut().replace(files) {
            previous.clear_user_grants();
        }
    }
}

/// Returns the [`crate::access::MediaFiles`] bound to `sys.locals`, or
/// creates and binds a fallback seeded with any existing run-scoped user
/// grants in `sys.locals` (for standalone `System` tests without an engine).
pub(crate) fn media_files(sys: &System) -> std::sync::Arc<crate::access::MediaFiles> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = sys;
        std::sync::Arc::default()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let bound = sys.locals.get::<BoundMediaFiles>();
        if let Some(files) = bound.0.borrow().as_ref() {
            return files.clone();
        }
        if let Some(files) = sys.media_files.clone() {
            return files;
        }
        let available = crate::access::native_files(sys.os);
        let files = std::sync::Arc::new(crate::access::MediaFiles::new(
            &sys.access,
            sys.data_dir.as_deref(),
            &sys.paths,
            available,
        ));
        for (given, real) in sys.locals.get::<UserFiles>().0.borrow().iter() {
            files.grant_user_file(given.clone(), real.clone());
        }
        for (given, real) in sys.locals.get::<UserFolders>().0.borrow().iter() {
            files.grant_user_folder(given.clone(), real.clone());
        }
        for (given, real) in sys.locals.get::<UserSaveFiles>().0.borrow().iter() {
            if let (Some(parent), Some(name)) = (real.parent(), real.file_name()) {
                files.grant_save_file(given.clone(), parent.to_path_buf(), PathBuf::from(name));
            }
        }
        *bound.0.borrow_mut() = Some(files.clone());
        files
    }
}

/// Lets the app read the local files `uris` name (`file:` URLs) at their
/// exact paths for the rest of the VM's run: the user pasted or dropped
/// them, as a file chosen in a picker. `nsh-js` calls it as it hands a
/// paste or a drop to the app's handler, never for a drag that only
/// entered. Other URLs, and files that do not exist, are skipped.
#[doc(hidden)]
pub fn grant_user_files(locals: &crate::element::Locals, uris: &[String]) {
    #[cfg(target_arch = "wasm32")]
    let _ = (locals, uris);
    #[cfg(not(target_arch = "wasm32"))]
    {
        if uris.is_empty() {
            return;
        }
        let media = locals.get::<BoundMediaFiles>().0.borrow().clone();
        let files = locals.get::<UserFiles>();
        let mut files = files.0.borrow_mut();
        for uri in uris {
            let Some(path) = crate::access::file_url_path(uri) else {
                continue;
            };
            let path = lexical(&path);
            let Ok(real) = crate::access::canonicalize(&path) else {
                continue;
            };
            if real.parent().is_none() || real.file_name().is_none() {
                continue;
            }
            files.retain(|(given, _)| *given != path);
            files.push((path.clone(), real.clone()));
            if let Some(media) = &media {
                media.grant_user_file(path, real);
            }
        }
        let over = files.len().saturating_sub(MAX_USER_FILES);
        files.drain(..over);
    }
}

/// The local folders the user picked with `FileDialog.openFolder` or
/// `FileDialog.openFolders`: each is readable with everything below it for
/// the rest of the VM's run, whatever `capabilities.fs.read` declares, as a
/// folder the user opens in a sandboxed app is (macOS's security-scoped
/// folders). The folder as picked and its resolved form. Never written;
/// forgotten when the VM goes.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct UserFolders(std::cell::RefCell<Vec<(PathBuf, PathBuf)>>);

#[cfg(not(target_arch = "wasm32"))]
impl crate::element::Local for UserFolders {}

/// The local file paths the user chose in `FileDialog.saveFile`: each is
/// writable and readable at its exact path for the rest of the VM's run,
/// whatever `capabilities.fs.write` or `capabilities.fs.read` declares, as
/// a destination chosen in a sandboxed save panel (`NSSavePanel`). The path
/// as chosen and its parent-resolved form (the file itself may not exist
/// yet). Sibling entries stay out of reach; forgotten when the VM goes.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct UserSaveFiles(std::cell::RefCell<Vec<(PathBuf, PathBuf)>>);

#[cfg(not(target_arch = "wasm32"))]
impl crate::element::Local for UserSaveFiles {}

/// Lets the app read what the user picked in the open dialog
/// (`FileDialog.openFile`, `openFiles`, `openFolder`, `openFolders`) for
/// the rest of the VM's run: files at their exact paths, as a pasted or
/// dropped file; a folder with everything below it. Paths that do not exist
/// are skipped.
pub(crate) fn grant_picked_paths(locals: &crate::element::Locals, paths: &[PathBuf]) {
    #[cfg(target_arch = "wasm32")]
    let _ = (locals, paths);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let media = locals.get::<BoundMediaFiles>().0.borrow().clone();
        let mut files = Vec::new();
        let folders = locals.get::<UserFolders>();
        let mut folders = folders.0.borrow_mut();
        for path in paths {
            let given = lexical(path);
            let Ok(real) = crate::access::canonicalize(&given) else {
                continue;
            };
            if real.is_dir() {
                if real.parent().is_none() {
                    // A whole volume is no folder the user means to hand over.
                    continue;
                }
                folders.retain(|(g, _)| *g != given);
                folders.push((given.clone(), real.clone()));
                if let Some(media) = &media {
                    media.grant_user_folder(given, real);
                }
            } else {
                files.push(crate::platform::clipboard::file_url(
                    &given.display().to_string(),
                ));
            }
        }
        let over = folders.len().saturating_sub(MAX_USER_FILES);
        folders.drain(..over);
        drop(folders);
        grant_user_files(locals, &files);
    }
}

/// Lets the app write and read the exact file path the user chose in
/// `FileDialog.saveFile` for the rest of the VM's run. The file itself does
/// not need to exist yet; its parent directory must exist so symlinked
/// ancestors are resolved once.
pub(crate) fn grant_save_path(locals: &crate::element::Locals, path: &Path) {
    #[cfg(target_arch = "wasm32")]
    let _ = (locals, path);
    #[cfg(not(target_arch = "wasm32"))]
    {
        if !path.is_absolute() {
            return;
        }
        let given = lexical(path);
        let (Some(parent), Some(name)) = (given.parent(), given.file_name()) else {
            return;
        };
        let Ok(real_parent) = crate::access::canonicalize(parent) else {
            return;
        };
        if !real_parent.is_dir() {
            return;
        }
        let file_name = PathBuf::from(name);
        let real = real_parent.join(&file_name);
        let files = locals.get::<UserSaveFiles>();
        let mut files = files.0.borrow_mut();
        files.retain(|(g, _)| *g != given);
        files.push((given.clone(), real));
        let over = files.len().saturating_sub(MAX_USER_FILES);
        files.drain(..over);
        if let Some(media) = locals.get::<BoundMediaFiles>().0.borrow().as_ref() {
            media.grant_save_file(given, real_parent, file_name);
        }
    }
}

/// The save destination `requested` names, by its path as chosen or its
/// parent-resolved one: its parent folder (resolved) and its file name.
#[cfg(not(target_arch = "wasm32"))]
fn user_save_file(sys: &System, requested: &Path) -> Option<(PathBuf, PathBuf)> {
    if !requested.is_absolute() {
        return None;
    }
    let requested = lexical(requested);
    let files = sys.locals.get::<UserSaveFiles>();
    let files = files.0.borrow();
    let (_, real) = files
        .iter()
        .rev()
        .find(|(given, real)| *given == requested || *real == requested)?;
    Some((
        real.parent()?.to_path_buf(),
        PathBuf::from(real.file_name()?),
    ))
}

/// The folder the user picked that holds `requested` (by the path as
/// picked or its resolved one): the folder, resolved, and the path in it.
#[cfg(not(target_arch = "wasm32"))]
fn user_folder(sys: &System, requested: &Path) -> Option<(PathBuf, PathBuf)> {
    if !requested.is_absolute() {
        return None;
    }
    let requested = lexical(requested);
    let folders = sys.locals.get::<UserFolders>();
    let folders = folders.0.borrow();
    folders.iter().rev().find_map(|(given, real)| {
        let rest = requested
            .strip_prefix(given)
            .or_else(|_| requested.strip_prefix(real))
            .ok()?;
        Some((real.clone(), rest.to_path_buf()))
    })
}

/// The user's file `requested` names, by its path as it was granted or its
/// resolved one: its folder (resolved) and its name in it.
#[cfg(not(target_arch = "wasm32"))]
fn user_file(sys: &System, requested: &Path) -> Option<(PathBuf, PathBuf)> {
    if !requested.is_absolute() {
        return None;
    }
    let requested = lexical(requested);
    let files = sys.locals.get::<UserFiles>();
    let files = files.0.borrow();
    let (_, real) = files
        .iter()
        .rev()
        .find(|(given, real)| *given == requested || *real == requested)?;
    Some((
        real.parent()?.to_path_buf(),
        PathBuf::from(real.file_name()?),
    ))
}

/// A capability-checked path in the host's private virtual filesystem.
#[cfg(any(target_arch = "wasm32", test))]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) struct VirtualGrant {
    filesystem: std::sync::Arc<dyn crate::filesystem::FileSystem>,
    relative: String,
    path: String,
}

#[cfg(target_arch = "wasm32")]
type Grant = VirtualGrant;

/// Checks `path` against the `capabilities.fs` roots of a read or a write,
/// by its text (`.` and `..` resolved as written) and the roots' resolved
/// forms. Operations on links (`lstat`, `readlink`, `exists`, `unlink`,
/// `rename`, `rmdir`) then act on the last component itself.
pub(crate) fn grant(sys: &System, path: &str, write: bool) -> Result<Grant, JsError> {
    grant_with(sys, path, write, true)
}

/// [`grant`]; `wsl`: also a path in a WSL distribution that `"/"` grants,
/// for work off the engine thread only (opening one may start it), and in
/// the grant's own root and path only: the path as the call wrote it can
/// name a host ([`crate::access::wsl_path`]).
pub(super) fn grant_with(
    sys: &System,
    path: &str,
    write: bool,
    wsl: bool,
) -> Result<Grant, JsError> {
    #[cfg(target_arch = "wasm32")]
    let _ = wsl;
    let access = &sys.access;
    let roots = if write {
        &access.declared.fs.write
    } else {
        &access.declared.fs.read
    };
    let available = crate::access::native_files(sys.os);
    let available = available || (cfg!(target_arch = "wasm32") && sys.filesystem.is_some());
    if !roots.is_empty() && !available {
        return Err(
            JsError::Error("native filesystem unavailable on this platform".into())
                .with_code(codes::UNAVAILABLE),
        );
    }
    // A destination the user chose in `FileDialog.saveFile`: writable and
    // readable at its exact path, still bounded by the host's grant when
    // the host narrows the app's.
    #[cfg(not(target_arch = "wasm32"))]
    if available {
        let data = sys.data_dir.clone().unwrap_or_default();
        if let Ok(requested) = requested_path(sys, path, &data)
            && let Some((folder, name)) = user_save_file(sys, &requested)
        {
            let real = folder.join(&name);
            let hosted = access.granted.as_ref().is_none_or(|host| {
                let roots_of = sys.locals.get::<Roots>();
                let grants = if write { &host.fs.write } else { &host.fs.read };
                fs_roots(grants).any(|r| {
                    roots_of
                        .get(sys, &r)
                        .is_some_and(|root| in_root(&real, &root).is_some())
                })
            });
            if hosted {
                return Ok(Grant {
                    within: vec![(folder, name.clone())],
                    write,
                    name: name.display().to_string(),
                    path: path.to_owned(),
                    updates: write.then(|| Updates::kept(sys)).flatten(),
                });
            }
        }
    }
    // A file the user pasted or dropped: read at its exact path, still
    // within the host's grant when the host narrows the app's.
    #[cfg(not(target_arch = "wasm32"))]
    if !write && available {
        let data = sys.data_dir.clone().unwrap_or_default();
        if let Ok(requested) = requested_path(sys, path, &data)
            && let Some((folder, name)) = user_file(sys, &requested)
        {
            let real = folder.join(&name);
            let hosted = access.granted.as_ref().is_none_or(|host| {
                let roots_of = sys.locals.get::<Roots>();
                fs_roots(&host.fs.read).any(|r| {
                    roots_of
                        .get(sys, &r)
                        .is_some_and(|root| in_root(&real, &root).is_some())
                })
            });
            if hosted {
                return Ok(Grant {
                    within: vec![(folder, name.clone())],
                    write,
                    name: name.display().to_string(),
                    path: path.to_owned(),
                    updates: write.then(|| Updates::kept(sys)).flatten(),
                });
            }
        }
        // Below a folder the user picked: read from it as from a root.
        if let Ok(requested) = requested_path(sys, path, &data)
            && let Some((folder, relative)) = user_folder(sys, &requested)
        {
            let real = folder.join(&relative);
            // The host's grant narrows the folder: the path must be in one
            // of its roots too, and is read from the narrower of the two,
            // so a link below cannot lead out of the host's grant.
            let hosted = match access.granted.as_ref() {
                None => Some((folder, relative)),
                Some(host) => {
                    let roots_of = sys.locals.get::<Roots>();
                    fs_roots(&host.fs.read).find_map(|r| {
                        let root = roots_of.get(sys, &r)?;
                        let rest = in_root(&real, &root)?;
                        Some(if inside(&root.1, &folder).is_some() {
                            (root.1.clone(), rest)
                        } else {
                            (folder.clone(), relative.clone())
                        })
                    })
                }
            };
            if let Some((folder, relative)) = hosted {
                let (name, relative) = if relative.as_os_str().is_empty() {
                    (".".to_owned(), PathBuf::from("."))
                } else {
                    (relative.display().to_string(), relative)
                };
                return Ok(Grant {
                    within: vec![(folder, relative)],
                    write,
                    name,
                    path: path.to_owned(),
                    updates: write.then(|| Updates::kept(sys)).flatten(),
                });
            }
        }
    }
    // By the path's text and the VM's resolved roots: no disk work on the
    // engine thread. A symlink inside a root cannot lead outside it: the
    // work runs in the opened root (cap-std).
    #[cfg(not(target_arch = "wasm32"))]
    {
        let roots_of = sys.locals.get::<Roots>();
        let data = sys.data_dir.clone().unwrap_or_default();
        let requested = requested_path(sys, path, &data)?;
        let host: Option<Vec<(PathBuf, PathBuf)>> = access.granted.as_ref().map(|host| {
            let grants = if write { &host.fs.write } else { &host.fs.read };
            fs_roots(grants)
                .filter_map(|r| roots_of.get(sys, &r))
                .collect()
        });
        let mut within = Vec::new();
        for raw in fs_roots(roots) {
            let Some(root) = roots_of.get(sys, &raw) else {
                continue;
            };
            let candidate = if requested.is_absolute() {
                lexical(&requested)
            } else {
                lexical(&root.1.join(&requested))
            };
            let Some(mut relative) = in_root(&candidate, &root) else {
                continue;
            };
            let mut base = root.1.clone();
            if let Some(host) = &host {
                // The host's grant narrows the root: the path must be in
                // one of its roots too; work from the narrower.
                let Some(granted) = host.iter().find_map(|h| {
                    let rest = in_root(&candidate, h)?;
                    Some((h, rest))
                }) else {
                    continue;
                };
                if inside(&granted.0.1, &root.1).is_some() {
                    base = granted.0.1.clone();
                    relative = granted.1;
                }
            }
            within.push((base, relative));
        }
        // A path in a WSL distribution, which `"/"` grants without naming it.
        let whole = |roots: &[String]| roots.iter().any(|root| root == "/");
        let hosted = access
            .granted
            .as_ref()
            .is_none_or(|host| whole(if write { &host.fs.write } else { &host.fs.read }));
        if wsl
            && within.is_empty()
            && whole(roots)
            && hosted
            && let Some((root, path)) = crate::access::wsl_path(&requested)
            && let Some(relative) = inside(&path, &root)
        {
            within.push((root, relative));
        }
        if let Some((_, first)) = within.first() {
            let name = if first.as_os_str().is_empty() {
                ".".to_owned()
            } else {
                first.display().to_string()
            };
            let within = within
                .into_iter()
                .map(|(root, rest)| {
                    let rest = if rest.as_os_str().is_empty() {
                        PathBuf::from(".")
                    } else {
                        rest
                    };
                    (root, rest)
                })
                .collect();
            return Ok(Grant {
                within,
                write,
                name,
                path: path.to_owned(),
                updates: write.then(|| Updates::kept(sys)).flatten(),
            });
        }
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(filesystem) = &sys.filesystem
        && let Some(relative) = virtual_relative(sys, path, write)?
    {
        return Ok(Grant {
            filesystem: filesystem.clone(),
            relative,
            path: path.into(),
        });
    }
    let what = if write { "write" } else { "read" };
    Err(JsError::access_denied(
        format!("filesystem {what} of `{path}` is not granted by capabilities.fs.{what}"),
        "fs",
        path,
    ))
}

/// [`System::readable_file`]: the real path of the file at `path`, granted
/// to read as `fs/promises` reads it, resolved through its links and still
/// inside the root that grants it, and a file that exists: a folder is
/// `EISDIR`, a FIFO or device `EINVAL`, as `confined::open_file` has them.
/// It reads the disk on the calling thread, so it takes no path in a WSL
/// distribution.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn readable_file(sys: &System, path: &str) -> Result<PathBuf, JsError> {
    let grant = grant_with(sys, path, false, false)?;
    let mut escaped = false;
    // What is there instead of a file, when something is.
    let mut other = std::io::ErrorKind::NotFound;
    for (root, relative) in &grant.within {
        let (Ok(real), Ok(real_root)) = (
            crate::access::canonicalize(&root.join(relative)),
            crate::access::canonicalize(root),
        ) else {
            continue;
        };
        if inside(&real, &real_root).is_none() {
            escaped = true;
            continue;
        }
        match std::fs::metadata(&real) {
            Ok(meta) if meta.is_file() => return Ok(real),
            Ok(meta) if meta.is_dir() => other = std::io::ErrorKind::IsADirectory,
            Ok(_) => other = std::io::ErrorKind::InvalidInput,
            Err(_) => {}
        }
    }
    if escaped {
        return Err(JsError::access_denied(
            format!("`{path}` leads out of the roots capabilities.fs.read grants"),
            "fs",
            path,
        ));
    }
    Err(JsError::from(std::io::Error::from(other)).with("path", path))
}

/// A page's files are the browser's, never a native path the system takes
/// (`ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`).
#[cfg(target_arch = "wasm32")]
pub(crate) fn readable_file(_sys: &System, path: &str) -> Result<PathBuf, JsError> {
    Err(JsError::Error(format!(
        "this platform has no native files to hand over (`{path}`)"
    ))
    .with_code(codes::UNAVAILABLE))
}

/// The path a call names, its placeholder (`${dataDir}`, ...) resolved. A
/// `..` the placeholder's own resolution refuses is kept as written, so a
/// path climbing out of every root is refused as any path outside them is
/// (`ERR_ACCESS_DENIED`), and one staying inside a root is that path.
fn requested_path(sys: &System, path: &str, data: &Path) -> Result<PathBuf, JsError> {
    if !path.starts_with("${") {
        return Ok(PathBuf::from(path));
    }
    sys.paths.resolve_root(path, data).or_else(|error| {
        let (head, tail) = path.split_at(path.find('}').map_or(path.len(), |end| end + 1));
        let climbs = tail.split('/').any(|part| part == "..");
        match sys.paths.resolve_root(head, data) {
            Ok(anchor) if climbs && tail.starts_with('/') && !tail.contains(['\0', '*']) => {
                // Component by component: `/` separates nothing in a
                // verbatim Windows anchor.
                Ok(anchor.join(
                    tail.split('/')
                        .filter(|part| !part.is_empty())
                        .collect::<PathBuf>(),
                ))
            }
            _ => Err(JsError::Type(error)),
        }
    })
}

/// Intersects manifest and host grants inside the app's private data root.
#[cfg(any(target_arch = "wasm32", test))]
#[cfg_attr(all(test, windows), allow(dead_code))]
fn virtual_relative(sys: &System, path: &str, write: bool) -> Result<Option<String>, JsError> {
    let Some(data) = &sys.data_dir else {
        return Ok(None);
    };
    let data = lexical(data);
    let access = &sys.access;
    let roots = if write {
        &access.declared.fs.write
    } else {
        &access.declared.fs.read
    };
    let expand = |raw: &str| sys.paths.resolve_root(raw, &data).ok().map(|p| lexical(&p));
    let requested = requested_path(sys, path, &data)?;
    if path.contains('\0') {
        return Err(JsError::Type("filesystem path contains NUL".into())
            .with_code("EINVAL")
            .with("path", path));
    }
    for root in roots.iter().filter_map(|r| expand(r)) {
        let candidate = lexical(&if crate::access::absolute(&requested) {
            requested.clone()
        } else {
            root.join(&requested)
        });
        if inside(&candidate, &root).is_none() {
            continue;
        }
        if let Some(host) = &access.granted {
            let grants = if write { &host.fs.write } else { &host.fs.read };
            if !grants
                .iter()
                .filter_map(|r| expand(r))
                .any(|r| inside(&candidate, &r).is_some())
            {
                continue;
            }
        }
        // OPFS is app-private even when a manifest names other roots.
        let Some(relative) = inside(&candidate, &data) else {
            continue;
        };
        return Ok(Some(relative.to_string_lossy().into_owned()));
    }
    Ok(None)
}

/// "cannot read `name`: the runtime already holds ... in flight".
fn exceeded(name: &str) -> JsError {
    JsError::Error(format!(
        "cannot read `{name}`: the runtime already holds {MAX_IN_FLIGHT} bytes of file data in flight"
    ))
    .with_code(codes::QUOTA_EXCEEDED)
}

/// Runs `work` off the engine thread (on the tasks' runtime's blocking
/// threads, else a thread of its own).
#[cfg(not(target_arch = "wasm32"))]
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, JsError> + Send + 'static,
) -> Result<T, JsError> {
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        return runtime
            .spawn_blocking(work)
            .await
            .map_err(|e| JsError::Error(e.to_string()))?;
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("nsh-files".into())
        .spawn(move || {
            let _ = tx.send(work());
        })
        .map_err(|e| JsError::Error(e.to_string()))?;
    rx.await.map_err(|e| JsError::Error(e.to_string()))?
}

/// `relative` in canonical `root` with the symlinks on the way resolved
/// (the last component too when `follow`), when they lead to a place still
/// in `root`; else `relative` as it is. With it, the absolute path that was
/// resolved; `None` when that is to be asked of the disk again.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn through_links(
    root: &Path,
    relative: &Path,
    follow: bool,
) -> std::io::Result<(PathBuf, Option<PathBuf>)> {
    through_links_at(root, relative, follow, true, 0)
}

/// [`through_links`], leaving a dangling last link for the operation to
/// meet as the link itself.
#[cfg(not(target_arch = "wasm32"))]
fn through_links_without_dangling(
    root: &Path,
    relative: &Path,
    follow: bool,
) -> std::io::Result<(PathBuf, Option<PathBuf>)> {
    through_links_at(root, relative, follow, false, 0)
}

/// The most links one path is followed through, as the kernel bounds a
/// chain of them (`ELOOP`).
#[cfg(not(target_arch = "wasm32"))]
const MAX_LINK_HOPS: usize = 40;

/// [`through_links`] after `hops` dangling links.
#[cfg(not(target_arch = "wasm32"))]
fn through_links_at(
    root: &Path,
    relative: &Path,
    follow: bool,
    follow_dangling: bool,
    hops: usize,
) -> std::io::Result<(PathBuf, Option<PathBuf>)> {
    if follow
        && follow_dangling
        && hops < MAX_LINK_HOPS
        && let Some(target) = dangling_target(root, relative)
    {
        // A write creates what the link points at: the link is followed
        // although canonicalizing cannot (it has no target yet).
        return through_links_at(root, &target?, true, follow_dangling, hops + 1);
    }
    let (dirs, last) = match relative.file_name() {
        Some(name) if !follow => (relative.parent().unwrap_or(Path::new("")), Some(name)),
        _ => (relative, None),
    };
    let Ok(mut real) = resolved(&root.join(dirs)) else {
        return Ok((relative.to_path_buf(), None));
    };
    let Some(mut rest) = inside(&real, root) else {
        return Ok((relative.to_path_buf(), None));
    };
    if let Some(last) = last {
        rest.push(last);
        real.push(last);
    }
    if rest.as_os_str().is_empty() {
        rest.push(".");
    }
    let real = (!last.is_some_and(has_other_names)).then_some(real);
    Ok((rest, real))
}

/// Where `relative` in `root` leads when its last component is a symlink
/// whose target does not exist yet, as a path in `root`; `None` when it is
/// no such link or its target cannot be resolved inside `root`.
#[cfg(not(target_arch = "wasm32"))]
fn dangling_target(root: &Path, relative: &Path) -> Option<std::io::Result<PathBuf>> {
    let name = relative.file_name()?;
    let parent = resolved(&root.join(relative.parent().unwrap_or(Path::new("")))).ok()?;
    let parent = root.join(inside(&parent, root)?);
    let link = parent.join(name);
    if !std::fs::symlink_metadata(&link).ok()?.is_symlink() || std::fs::metadata(&link).is_ok() {
        return None;
    }
    resolve_link_target(root, &parent, &std::fs::read_link(&link).ok()?)
}

/// Where `target` of a dangling link in `parent` leads, resolving every
/// link in it before the `..` that follows as the filesystem does. Every
/// step must stay in `root`: a target that climbs or links out and back in
/// is not rewritten for cap-std. Only the last component may be missing;
/// a path that cannot resolve that far is left to the operation to fail.
/// Links are bounded as the kernel bounds them.
#[cfg(not(target_arch = "wasm32"))]
fn resolve_link_target(
    root: &Path,
    parent: &Path,
    target: &Path,
) -> Option<std::io::Result<PathBuf>> {
    resolve_link_target_at(root, parent, target, 1)
}

/// Whether `target`'s text requires its end to be a directory: it ends in
/// a separator, or in `/.` once trailing separators are gone. Rust's path
/// components drop both forms, so they are checked in the raw text. A dot
/// inside a name (`foo.`) is not one.
#[cfg(not(target_arch = "wasm32"))]
fn target_needs_directory(target: &Path) -> bool {
    let bytes = target.as_os_str().as_encoded_bytes();
    let separator = |byte: u8| byte == b'/' || (cfg!(windows) && byte == b'\\');
    let mut end = bytes.len();
    while end > 0 && separator(bytes[end - 1]) {
        end -= 1;
    }
    if end < bytes.len() {
        return true;
    }
    let trimmed = &bytes[..end];
    if trimmed.is_empty() {
        return !bytes.is_empty();
    }
    trimmed == b"."
        || (trimmed.len() > 1
            && trimmed[trimmed.len() - 1] == b'.'
            && separator(trimmed[trimmed.len() - 2]))
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_link_target_at(
    root: &Path,
    parent: &Path,
    target: &Path,
    hops: usize,
) -> Option<std::io::Result<PathBuf>> {
    if target_needs_directory(target) {
        return Some(Err(std::io::Error::from(std::io::ErrorKind::NotADirectory)));
    }
    if target.is_absolute() {
        let rest = inside(target, root)?;
        return resolve_link_parts(root, root.to_path_buf(), &rest, hops);
    }
    if target.has_root() {
        return None;
    }
    resolve_link_parts(root, parent.to_path_buf(), target, hops)
}

/// Resolves `target` from canonical `current` in `root`. Meeting a link
/// splices its target into the remaining path text, as the filesystem does,
/// so a `..` after it climbs the target's resolved location rather than
/// the link's name.
#[cfg(not(target_arch = "wasm32"))]
fn resolve_link_parts(
    root: &Path,
    mut current: PathBuf,
    target: &Path,
    mut hops: usize,
) -> Option<std::io::Result<PathBuf>> {
    use std::path::Component;

    let mut parts = target.components().peekable();
    while let Some(part) = parts.next() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if current == root {
                    if current.parent().is_none() {
                        continue;
                    }
                    return None;
                }
                if !current.pop() {
                    return None;
                }
            }
            Component::Normal(name) => {
                let candidate = current.join(name);
                let meta = match std::fs::symlink_metadata(&candidate) {
                    Ok(meta) => meta,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        if parts.peek().is_some() {
                            return None;
                        }
                        current.push(name);
                        return inside(&current, root).map(Ok);
                    }
                    Err(_) => return None,
                };
                if meta.is_symlink() {
                    if hops == MAX_LINK_HOPS {
                        return None;
                    }
                    hops += 1;
                    let mut redirected = std::fs::read_link(&candidate).ok()?;
                    for rest in parts {
                        redirected.push(rest.as_os_str());
                    }
                    return resolve_link_target_at(root, &current, &redirected, hops);
                }
                if !meta.is_dir() && parts.peek().is_some() {
                    return None;
                }
                current.push(name);
            }
            _ => return None,
        }
    }
    None
}

/// The entries of a directory being listed.
#[cfg(not(target_arch = "wasm32"))]
enum Listing {
    Dir(cap_std::fs::ReadDir),
    /// On a share ([`confined::share`]).
    #[cfg(windows)]
    Share(std::fs::ReadDir),
}

#[cfg(not(target_arch = "wasm32"))]
impl Iterator for Listing {
    /// An entry's name, and whether it is a directory.
    type Item = std::io::Result<(std::ffi::OsString, bool)>;

    fn next(&mut self) -> Option<Self::Item> {
        Some(match self {
            Self::Dir(entries) => entries.next()?.map(|entry| {
                let directory = entry.file_type().is_ok_and(|t| t.is_dir());
                (entry.file_name(), directory)
            }),
            #[cfg(windows)]
            Self::Share(entries) => entries.next()?.map(|entry| {
                let directory = entry.file_type().is_ok_and(|t| t.is_dir());
                (entry.file_name(), directory)
            }),
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Grant {
    fn name(&self) -> &str {
        &self.name
    }

    /// Whether a root may be on a share, by its text ([`confined::share`]).
    #[cfg(windows)]
    fn on_share(&self) -> bool {
        self.within
            .iter()
            .any(|(root, _)| root.as_os_str().as_encoded_bytes().starts_with(br"\\"))
    }

    /// The first of its roots that exists, opened, and the path in it. A
    /// write creates its first root when none exists (the app's own
    /// directory, `${dataDir}`); for a read, every entry of a root that
    /// does not exist is missing.
    ///
    /// Symlinks on the way are resolved first (the last component too when
    /// `follow`): cap-std refuses any link to an absolute path, even one
    /// whose target is still in the root (`~/link -> /home/me/elsewhere`).
    /// A target outside the root keeps the path as written, so cap-std
    /// still refuses it.
    fn open(&self, follow: bool) -> std::io::Result<(cap_std::fs::Dir, PathBuf)> {
        self.open_resolving(follow, true, Change::Made)
    }

    /// [`open`], leaving a dangling last link for operations such as
    /// `mkdir` that must meet the link itself rather than create its target.
    fn open_without_dangling(&self, follow: bool) -> std::io::Result<(cap_std::fs::Dir, PathBuf)> {
        self.open_resolving(follow, false, Change::Made)
    }

    fn open_resolving(
        &self,
        follow: bool,
        follow_dangling: bool,
        change: Change,
    ) -> std::io::Result<(cap_std::fs::Dir, PathBuf)> {
        let mut failed = None;
        for (root, relative) in &self.within {
            match confined::open_root(root) {
                Ok(dir) => {
                    let (relative, real) = if follow_dangling {
                        through_links(root, relative, follow)
                    } else {
                        through_links_without_dangling(root, relative, follow)
                    }?;
                    self.refuse_kept(real, &root.join(&relative), change)?;
                    return Ok(confined::enter(dir, relative));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    failed.get_or_insert(e);
                }
            }
        }
        if let Some(e) = failed {
            return Err(e);
        }
        let Some((root, relative)) = self.within.first().filter(|_| self.write) else {
            return Err(std::io::ErrorKind::NotFound.into());
        };
        self.refuse_kept(None, &root.join(relative), change)?;
        std::fs::create_dir_all(root)?;
        Ok((confined::open_root(root)?, relative.clone()))
    }

    /// Refuses a write to `path`, `real` when that is known, in [`Updates`].
    fn refuse_kept(
        &self,
        real: Option<PathBuf>,
        path: &Path,
        change: Change,
    ) -> std::io::Result<()> {
        match &self.updates {
            Some(updates) if updates.hold(&real.unwrap_or_else(|| unlinked(path)), change) => {
                Err(std::io::Error::other(Kept))
            }
            _ => Ok(()),
        }
    }

    /// [`Grant::open`] for an entry to move, or to put one in place of: not a
    /// directory that holds what the app is kept from either.
    fn open_moved(&self) -> std::io::Result<(cap_std::fs::Dir, PathBuf)> {
        self.open_resolving(false, true, Change::Moved)
    }

    /// [`Grant::open`] for an entry to remove, itself when it is a link.
    fn open_removed(&self) -> std::io::Result<(cap_std::fs::Dir, PathBuf)> {
        self.open_resolving(false, true, Change::Removed)
    }

    /// I/O error `error` of `syscall` as Node's: the message names the
    /// entry, `code`, `syscall` and `path` tell it apart.
    fn error(&self, verb: &str, syscall: &'static str, error: std::io::Error) -> JsError {
        if error.get_ref().is_some_and(|inner| inner.is::<Kept>()) {
            return JsError::access_denied(
                format!("cannot {verb} `{}`: {error}", self.path),
                "fs",
                self.path.as_str(),
            );
        }
        let code = crate::element::io_code(&error);
        let thrown = JsError::Error(format!("cannot {verb} `{}`: {error}", self.name));
        match code {
            Some(code) => thrown.with_code(code),
            None => thrown,
        }
        .with("syscall", syscall)
        .with("path", self.path.as_str())
    }

    async fn read(self, sys: &System, text: bool) -> Result<Holding<FileData>, JsError> {
        let quotas = &sys.quotas;
        let name = self.name.clone();
        let too_big = move |len: usize, limit: usize| {
            JsError::Error(format!(
                "`{name}` is {len} bytes, over the {limit}-byte limit for fs.readFile; read it in pieces or keep it out of the script"
            ))
            .with_code("ERR_FS_FILE_TOO_LARGE")
        };
        let (grant, file, size) = blocking(move || {
            let file = self
                .open(true)
                .and_then(|(dir, relative)| confined::open_file(&dir, &relative, false))
                .map_err(|e| self.error("read", "open", e))?;
            let size = file
                .metadata()
                .map_err(|e| self.error("read", "fstat", e))?
                .len();
            Ok((self, file, size))
        })
        .await?;
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        if size > MAX_READ {
            let limit = if text || !reads_as_used() {
                MAX_READ
            } else {
                MAX_FILE
            };
            if size > limit {
                return Err(too_big(size, limit));
            }
            let place = sys.locals.get::<OpenFiles>().0.clone();
            // Besides this one and the VM's own.
            if std::sync::Arc::strong_count(&place) - 2 >= MAX_OPEN {
                return Err(JsError::Error(format!(
                    "cannot read `{}`: {MAX_OPEN} files past {MAX_READ} bytes are in use at once",
                    grant.name
                ))
                .with_code(codes::QUOTA_EXCEEDED));
            }
            let file = blocking(move || {
                crate::pieces::SourceFile::new(file.into_std(), grant.name.clone(), place)
                    .map_err(|e| grant.error("read", "fstat", e))
            })
            .await?;
            // It may have grown since it was opened.
            let len = usize::try_from(file.len()).unwrap_or(usize::MAX);
            if len > MAX_FILE {
                return Err(too_big(len, MAX_FILE));
            }
            return Ok(Holding {
                value: FileData::Large(LargeFile {
                    file: std::sync::Arc::new(file),
                    quotas: quotas.clone(),
                }),
                _held: Vec::new(),
            });
        }
        let mut held = vec![
            quotas
                .reserve(IN_FLIGHT, size, MAX_IN_FLIGHT)
                .ok_or_else(|| exceeded(&grant.name))?,
        ];
        let mut reserved = size;
        // The file may grow while it is read (or say 0, as `/proc` does):
        // what is read never goes past what is held by more than the byte
        // that tells growth from the end, and more is held a chunk at a time.
        let grant = std::sync::Arc::new(grant);
        let mut bytes = Vec::with_capacity(size);
        let mut file = file;
        loop {
            let want = reserved - bytes.len() + 1;
            let reader = grant.clone();
            let (back, read, more) = blocking(move || {
                use std::io::Read;
                let mut bytes = bytes;
                let before = bytes.len();
                file.by_ref()
                    .take(want as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|e| reader.error("read", "read", e))?;
                let more = bytes.len() - before == want;
                Ok((file, bytes, more))
            })
            .await?;
            (file, bytes) = (back, read);
            if !more {
                break;
            }
            if bytes.len() > MAX_READ {
                return Err(too_big(bytes.len(), MAX_READ));
            }
            let chunk = GROWTH.min(MAX_READ + 1 - reserved);
            held.push(
                quotas
                    .reserve(IN_FLIGHT, chunk, MAX_IN_FLIGHT)
                    .ok_or_else(|| exceeded(&grant.name))?,
            );
            reserved += chunk;
        }
        if bytes.len() > MAX_READ {
            return Err(too_big(bytes.len(), MAX_READ));
        }
        let len = bytes.len();
        let value = if text {
            let decoder = grant.clone();
            // Valid UTF-8 keeps its length, and so what it holds of the
            // budget.
            let text = blocking(move || {
                String::from_utf8(bytes).map_err(|e| {
                    JsError::Error(format!("cannot decode `{}` as UTF-8: {e}", decoder.name))
                        .with_code("EILSEQ")
                        .with("path", decoder.path.as_str())
                })
            })
            .await?;
            FileData::Text(text)
        } else {
            FileData::Bytes(bytes)
        };
        drop(held);
        // At most what was held a moment ago: it fits.
        let held: Vec<Held> = quotas
            .reserve(IN_FLIGHT, len, MAX_IN_FLIGHT)
            .into_iter()
            .collect();
        Ok(Holding { value, _held: held })
    }

    async fn write(self, bytes: Vec<u8>) -> Result<(), JsError> {
        blocking(move || {
            use std::io::Write;
            let mut file = self
                .open(true)
                .and_then(|(dir, relative)| confined::open_file(&dir, &relative, true))
                .map_err(|e| self.error("write", "open", e))?;
            file.set_len(0)
                .map_err(|e| self.error("write", "ftruncate", e))?;
            file.write_all(&bytes)
                .map_err(|e| self.error("write", "write", e))
        })
        .await
    }

    /// Writes `chunks` one after another: the next is asked for once the one
    /// before is written, so a fast sender waits for the disk.
    async fn write_chunks(self, chunks: &Chunks, quotas: &Quotas) -> Result<(), JsError> {
        let (grant, mut file) = blocking(move || {
            let file = self
                .open(true)
                .and_then(|(dir, relative)| confined::open_file(&dir, &relative, true))
                .map_err(|e| self.error("write", "open", e))?
                .into_std();
            file.set_len(0)
                .map_err(|e| self.error("write", "ftruncate", e))?;
            Ok((std::sync::Arc::new(self), file))
        })
        .await?;
        while let Some((chunk, _held)) = chunks.next(&grant.name, quotas).await? {
            let writer = grant.clone();
            file = blocking(move || {
                use std::io::Write;
                match chunk {
                    Chunk::Bytes(bytes) => file
                        .write_all(&bytes)
                        .map_err(|e| writer.error("write", "write", e))?,
                    Chunk::Pieces(pieces) => writer.copy(&pieces, &mut file, |_| Ok(()))?,
                }
                Ok(file)
            })
            .await?;
        }
        Ok(())
    }

    /// Writes parts of large files, a part at a time.
    async fn write_pieces(self, pieces: crate::pieces::Pieces) -> Result<(), JsError> {
        blocking(move || {
            let file = self
                .open(true)
                .and_then(|(dir, relative)| confined::open_file(&dir, &relative, true))
                .map_err(|e| self.error("write", "open", e))?;
            let mut file = file.into_std();
            // Emptying it would lose the bytes there are to write.
            if pieces
                .are_in(&file)
                .map_err(|e| self.error("write", "fstat", e))?
            {
                return Err(JsError::Error(format!(
                    "cannot write `{}`: the bytes to write are parts of this very file",
                    self.name
                ))
                .with_code("EBUSY")
                .with("syscall", "open")
                .with("path", self.path.as_str()));
            }
            self.copy(&pieces, &mut file, |file| {
                file.set_len(0)
                    .map_err(|e| self.error("write", "ftruncate", e))
            })
        })
        .await
    }

    /// Copies `pieces` to where `file` is, a part at a time. `first` runs once
    /// the first part is read: a source that changed leaves the file as it is.
    fn copy(
        &self,
        pieces: &crate::pieces::Pieces,
        file: &mut std::fs::File,
        first: impl FnOnce(&std::fs::File) -> Result<(), JsError>,
    ) -> Result<(), JsError> {
        use std::io::{Read, Write};
        let mut reader = pieces.reader();
        let mut part = vec![0; crate::pieces::PART.min(pieces.len() as usize)];
        let mut next = |part: &mut [u8]| {
            reader.read(part).map_err(|e| {
                JsError::Error(format!("cannot write `{}`: {e}", self.name))
                    .with_code(crate::pieces::error_code(&e))
                    .with("syscall", "read")
                    .with("path", self.path.as_str())
            })
        };
        let mut read = next(&mut part)?;
        first(file)?;
        while read > 0 {
            file.write_all(&part[..read])
                .map_err(|e| self.error("write", "write", e))?;
            read = next(&mut part)?;
        }
        Ok(())
    }

    async fn mkdir(self, recursive: bool, mode: Option<u32>) -> Result<(), JsError> {
        blocking(move || {
            self.open_without_dangling(true)
                .and_then(|(dir, relative)| {
                    let mut builder = cap_std::fs::DirBuilder::new();
                    builder.recursive(recursive);
                    #[cfg(unix)]
                    if let Some(mode) = mode {
                        use cap_std::fs::DirBuilderExt as _;
                        builder.mode(mode & 0o7777);
                    }
                    #[cfg(not(unix))]
                    let _ = mode;
                    #[cfg(windows)]
                    if self.on_share() {
                        return confined::share::create_dir(&dir, &relative, recursive);
                    }
                    dir.create_dir_with(relative, &builder)
                })
                .map_err(|e| self.error("create", "mkdir", e))
        })
        .await
    }

    /// Whether the entry exists; a symlink exists even when its target does
    /// not.
    async fn exists(self) -> Result<bool, JsError> {
        blocking(move || {
            Ok(self
                .open(false)
                .is_ok_and(|(dir, relative)| dir.symlink_metadata(&relative).is_ok()))
        })
        .await
    }

    async fn stat(self, link: bool) -> Result<Stats, JsError> {
        blocking(move || {
            self.open(!link)
                .and_then(|(dir, relative)| {
                    if link {
                        dir.symlink_metadata(relative)
                    } else {
                        dir.metadata(relative)
                    }
                })
                .map(confined::stats)
                .map_err(|e| self.error("stat", if link { "lstat" } else { "stat" }, e))
        })
        .await
    }

    async fn readlink(self) -> Result<String, JsError> {
        blocking(move || {
            self.open(false)
                .and_then(|(dir, relative)| dir.read_link_contents(&relative))
                .map(|p| p.to_string_lossy().into_owned())
                .map_err(|e| self.error("read link", "readlink", e))
        })
        .await
    }

    async fn unlink(self) -> Result<(), JsError> {
        blocking(move || {
            self.open_removed()
                .and_then(|(dir, relative)| {
                    #[cfg(windows)]
                    if self.on_share() {
                        return std::fs::remove_file(confined::share::entry(&dir, &relative)?);
                    }
                    dir.remove_file(&relative)
                })
                .map_err(|e| self.error("remove", "unlink", e))
        })
        .await
    }

    async fn rmdir(self) -> Result<(), JsError> {
        blocking(move || {
            self.open_removed()
                .and_then(|(dir, relative)| {
                    #[cfg(windows)]
                    if self.on_share() {
                        return std::fs::remove_dir(confined::share::entry(&dir, &relative)?);
                    }
                    dir.remove_dir(&relative)
                })
                .map_err(|e| self.error("remove", "rmdir", e))
        })
        .await
    }

    async fn rename(self, to: Self) -> Result<(), JsError> {
        blocking(move || {
            self.open_moved()
                .and_then(|(dir, relative)| {
                    let (target, to_relative) = to.open_moved()?;
                    #[cfg(windows)]
                    if self.on_share() || to.on_share() {
                        return std::fs::rename(
                            confined::share::entry(&dir, &relative)?,
                            confined::share::entry(&target, &to_relative)?,
                        );
                    }
                    dir.rename(relative, &target, to_relative)
                })
                .map_err(|e| self.error("rename", "rename", e))
        })
        .await
    }

    async fn entries(self, quotas: &Quotas, types: bool) -> Result<Holding<Entries>, JsError> {
        let name = self.name.clone();
        let (grant, mut listing) = blocking(move || {
            let listing = self
                .open(true)
                .and_then(|(dir, relative)| {
                    #[cfg(windows)]
                    if self.on_share() {
                        return confined::share::read_dir(&dir, &relative).map(Listing::Share);
                    }
                    dir.read_dir(&relative).map(Listing::Dir)
                })
                .map_err(|e| self.error("list", "scandir", e))?;
            Ok((self, listing))
        })
        .await?;
        let grant = std::sync::Arc::new(grant);
        let mut entries = Vec::new();
        let mut name_bytes = 0;
        // The names are held a batch ahead of reading them.
        let mut held = Vec::new();
        let mut holding = 0;
        loop {
            held.push(
                quotas
                    .reserve(IN_FLIGHT, NAME_BATCH, MAX_IN_FLIGHT)
                    .ok_or_else(|| exceeded(&name))?,
            );
            holding += NAME_BATCH;
            let lister = grant.clone();
            let done;
            (listing, entries, name_bytes, done) = blocking(move || {
                let mut entries = entries;
                let mut name_bytes = name_bytes;
                while name_bytes < holding {
                    let Some(entry) = listing.next() else {
                        entries.sort_by(|a: &(String, bool), b| a.0.cmp(&b.0));
                        return Ok((listing, entries, name_bytes, true));
                    };
                    let (name, directory) = entry.map_err(|e| lister.error("list", "scandir", e))?;
                    let name = name.to_string_lossy().into_owned();
                    name_bytes += name.len();
                    if entries.len() == MAX_ENTRIES || name_bytes > MAX_NAME_BYTES {
                        return Err(JsError::Range(format!(
                            "cannot list `{}`: directory exceeded the {MAX_ENTRIES}-entry or {MAX_NAME_BYTES}-name-byte fs.readdir limit",
                            lister.name
                        ))
                        .with_code("ERR_OUT_OF_RANGE")
                        .with("path", lister.path.as_str()));
                    }
                    entries.push((name, directory));
                }
                Ok((listing, entries, name_bytes, false))
            })
            .await?;
            if done {
                break;
            }
        }
        drop(held);
        // At most what was held a moment ago: it fits.
        let held = quotas.reserve(IN_FLIGHT, name_bytes, MAX_IN_FLIGHT);
        let value = if types {
            Entries::Typed(
                entries
                    .into_iter()
                    .map(|(name, directory)| Instance::new(Dirent { name, directory }))
                    .collect(),
            )
        } else {
            Entries::Names(entries.into_iter().map(|(name, _)| name).collect())
        };
        Ok(Holding {
            value,
            _held: held.into_iter().collect(),
        })
    }
}

#[cfg(any(target_arch = "wasm32", test))]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
impl VirtualGrant {
    fn name(&self) -> &str {
        &self.relative
    }

    async fn run(
        &self,
        operation: crate::filesystem::FileOperation,
        syscall: &'static str,
    ) -> Result<crate::filesystem::FileResponse, JsError> {
        self.filesystem
            .execute(crate::filesystem::FileRequest {
                path: self.relative.clone(),
                operation,
            })
            .await
            .map_err(|e| e.with("syscall", syscall).with("path", self.path.as_str()))
    }

    fn invalid(&self) -> JsError {
        JsError::Error("invalid host filesystem response".into())
            .with_code("EIO")
            .with("path", self.path.as_str())
    }

    async fn read(self, sys: &System, text: bool) -> Result<Holding<FileData>, JsError> {
        let quotas = &sys.quotas;
        use crate::filesystem::{FileOperation as O, FileResponse as R};
        // Reserve before the host allocates file bytes, including concurrent reads.
        let held = quotas
            .reserve(IN_FLIGHT, MAX_READ, MAX_IN_FLIGHT)
            .ok_or_else(|| exceeded(self.name()))?;
        let R::Bytes(bytes) = self
            .run(
                O::Read {
                    max_bytes: MAX_READ,
                },
                "read",
            )
            .await?
        else {
            return Err(self.invalid());
        };
        if bytes.len() > MAX_READ {
            return Err(JsError::Error("file exceeds fs.readFile limit".into())
                .with_code("ERR_FS_FILE_TOO_LARGE"));
        }
        let len = bytes.len();
        let value = if text {
            FileData::Text(String::from_utf8(bytes).map_err(|e| {
                JsError::Error(e.to_string())
                    .with_code("EILSEQ")
                    .with("path", self.path.as_str())
            })?)
        } else {
            FileData::Bytes(bytes)
        };
        drop(held);
        let held = quotas
            .reserve(IN_FLIGHT, len, MAX_IN_FLIGHT)
            .ok_or_else(|| exceeded(self.name()))?;
        Ok(Holding {
            value,
            _held: vec![held],
        })
    }

    async fn unit(
        self,
        operation: crate::filesystem::FileOperation,
        syscall: &'static str,
    ) -> Result<(), JsError> {
        match self.run(operation, syscall).await? {
            crate::filesystem::FileResponse::Unit => Ok(()),
            _ => Err(self.invalid()),
        }
    }
    async fn write(self, bytes: Vec<u8>) -> Result<(), JsError> {
        self.unit(crate::filesystem::FileOperation::Write(bytes), "write")
            .await
    }
    /// The host replaces a file in one piece: the chunks are gathered, at most
    /// [`MAX_WRITE`] bytes of them. The file is emptied first, as natively: a
    /// path that does not open leaves the iterable unused.
    async fn write_chunks(self, chunks: &Chunks, quotas: &Quotas) -> Result<(), JsError> {
        let mut all = Vec::new();
        let mut held = Vec::new();
        self.run(crate::filesystem::FileOperation::Write(Vec::new()), "write")
            .await?;
        while let Some((Chunk::Bytes(bytes), _)) = chunks.next(self.name(), quotas).await? {
            if all.len() + bytes.len() > MAX_WRITE {
                return Err(too_long(self.name(), all.len() + bytes.len()));
            }
            held.push(
                quotas
                    .reserve(GATHERED, bytes.len(), MAX_WRITE)
                    .ok_or_else(|| streamed_exceeded(self.name()))?,
            );
            all.extend_from_slice(&bytes);
        }
        self.write(all).await
    }
    /// The host filesystem has no permission bits to set: `mode` is ignored.
    async fn mkdir(self, recursive: bool, _mode: Option<u32>) -> Result<(), JsError> {
        self.unit(
            crate::filesystem::FileOperation::Mkdir { recursive },
            "mkdir",
        )
        .await
    }
    async fn unlink(self) -> Result<(), JsError> {
        self.unit(crate::filesystem::FileOperation::Unlink, "unlink")
            .await
    }
    async fn rmdir(self) -> Result<(), JsError> {
        self.unit(crate::filesystem::FileOperation::Rmdir, "rmdir")
            .await
    }
    async fn rename(self, to: Self) -> Result<(), JsError> {
        self.unit(
            crate::filesystem::FileOperation::Rename { to: to.relative },
            "rename",
        )
        .await
    }
    async fn exists(self) -> Result<bool, JsError> {
        match self
            .run(crate::filesystem::FileOperation::Exists, "access")
            .await?
        {
            crate::filesystem::FileResponse::Exists(value) => Ok(value),
            _ => Err(self.invalid()),
        }
    }
    async fn readlink(self) -> Result<String, JsError> {
        match self
            .run(crate::filesystem::FileOperation::Readlink, "readlink")
            .await?
        {
            crate::filesystem::FileResponse::Link(value) => Ok(value),
            _ => Err(self.invalid()),
        }
    }
    async fn stat(self, link: bool) -> Result<Stats, JsError> {
        match self
            .run(
                crate::filesystem::FileOperation::Stat { link },
                if link { "lstat" } else { "stat" },
            )
            .await?
        {
            crate::filesystem::FileResponse::Metadata(m) => Ok(Stats {
                size: m.size as f64,
                mode: m.mode,
                mtime_ms: m.mtime_ms,
                atime_ms: m.atime_ms,
                birthtime_ms: m.birthtime_ms,
                file: m.file,
                directory: m.directory,
                symlink: m.symlink,
            }),
            _ => Err(self.invalid()),
        }
    }
    async fn entries(self, quotas: &Quotas, types: bool) -> Result<Holding<Entries>, JsError> {
        use crate::filesystem::{FileOperation as O, FileResponse as R};
        let held = quotas
            .reserve(IN_FLIGHT, MAX_NAME_BYTES, MAX_IN_FLIGHT)
            .ok_or_else(|| exceeded(self.name()))?;
        let R::Entries(mut entries) = self
            .run(
                O::Entries {
                    max_entries: MAX_ENTRIES,
                    max_name_bytes: MAX_NAME_BYTES,
                },
                "scandir",
            )
            .await?
        else {
            return Err(self.invalid());
        };
        let bytes = entries
            .iter()
            .try_fold(0usize, |n, e| n.checked_add(e.name.len()))
            .unwrap_or(usize::MAX);
        if entries.len() > MAX_ENTRIES || bytes > MAX_NAME_BYTES {
            return Err(JsError::Range("directory exceeds fs.readdir limits".into())
                .with_code("ERR_OUT_OF_RANGE"));
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let value = if types {
            Entries::Typed(
                entries
                    .into_iter()
                    .map(|e| {
                        Instance::new(Dirent {
                            name: e.name,
                            directory: e.directory,
                        })
                    })
                    .collect(),
            )
        } else {
            Entries::Names(entries.into_iter().map(|e| e.name).collect())
        };
        drop(held);
        let held = quotas
            .reserve(IN_FLIGHT, bytes, MAX_IN_FLIGHT)
            .ok_or_else(|| exceeded(self.name()))?;
        Ok(Holding {
            value,
            _held: vec![held],
        })
    }
}

/// Opening granted roots and the files in them.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod confined {
    use std::{
        io,
        path::{Path, PathBuf},
    };

    use cap_std::fs::{Dir, File, Metadata, OpenOptions};

    /// How a folder is opened to look names up in: for search only where the
    /// OS has such a mode (`O_PATH` on Linux and Android, `O_SEARCH` on
    /// Apple's), else for reading.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const SEARCH: libc::c_int = libc::O_PATH;
    #[cfg(target_vendor = "apple")]
    const SEARCH: libc::c_int = libc::O_SEARCH;
    #[cfg(all(
        unix,
        not(any(target_os = "linux", target_os = "android", target_vendor = "apple"))
    ))]
    const SEARCH: libc::c_int = libc::O_RDONLY;

    /// Opens a canonical root to look names up in. On Unix every component is
    /// opened with `O_NOFOLLOW` from `/`, so a symlink swapped in after the
    /// grant check cannot redirect the root, and for search only: the
    /// platform may let an app open files under a folder it may not list
    /// (`/` and most of what is above the app's own folders on a phone, the
    /// folder of a screenshot's floating thumbnail on macOS). Listing the
    /// root opens it for reading then.
    #[cfg(unix)]
    pub(crate) fn open_root(path: &Path) -> io::Result<Dir> {
        use std::{os::fd::AsRawFd, path::Component};

        let mut parts = path.components();
        if parts.next() != Some(Component::RootDir) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut current = open_dir_at(libc::AT_FDCWD, c"/")?;
        for part in parts {
            let Component::Normal(name) = part else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            current = open_dir_at(current.as_raw_fd(), &c_name(name)?)?;
        }
        Ok(Dir::from_std_file(current))
    }

    /// The folder below `dir` that holds `path`'s last component, opened as
    /// the root is, and the rest of `path` in it: without an `O_PATH`, cap-std
    /// opens the folders it goes through for reading. It takes over at one
    /// that does not open (a missing folder, a link).
    #[cfg(target_vendor = "apple")]
    pub(crate) fn enter(mut dir: Dir, path: PathBuf) -> (Dir, PathBuf) {
        use std::{os::fd::AsRawFd, path::Component};

        let mut rest = path.as_path();
        let mut parts = path.components();
        while let Some(Component::Normal(name)) = parts.next()
            && !parts.as_path().as_os_str().is_empty()
            && let Ok(next) = c_name(name).and_then(|name| open_dir_at(dir.as_raw_fd(), &name))
        {
            dir = Dir::from_std_file(next);
            rest = parts.as_path();
        }
        let rest = rest.to_path_buf();
        (dir, rest)
    }

    #[cfg(not(target_vendor = "apple"))]
    pub(crate) fn enter(dir: Dir, path: PathBuf) -> (Dir, PathBuf) {
        (dir, path)
    }

    #[cfg(unix)]
    fn c_name(name: &std::ffi::OsStr) -> io::Result<std::ffi::CString> {
        use std::os::unix::ffi::OsStrExt;

        std::ffi::CString::new(name.as_bytes()).map_err(|_| io::ErrorKind::InvalidInput.into())
    }

    /// Opens folder `name` in `parent` to look names up in.
    #[cfg(unix)]
    fn open_dir_at(parent: std::os::fd::RawFd, name: &std::ffi::CStr) -> io::Result<std::fs::File> {
        use std::os::fd::FromRawFd;

        let open = |access| {
            // SAFETY: parent is AT_FDCWD for / or a live directory descriptor.
            // name is NUL-terminated. Each opened directory stays pinned for the next step.
            unsafe {
                libc::openat(
                    parent,
                    name.as_ptr(),
                    access | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            }
        };
        let mut fd = open(SEARCH);
        if fd < 0 && SEARCH != libc::O_RDONLY {
            // Some older kernels do not support the search-only mode.
            fd = open(libc::O_RDONLY);
        }
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat returned an owned descriptor.
        Ok(unsafe { std::fs::File::from_raw_fd(fd) })
    }

    /// Opens a canonical root. cap-std confines every later operation to
    /// it; the root is the path the grant check resolved, opened through
    /// the ambient filesystem once.
    #[cfg(not(unix))]
    pub(crate) fn open_root(path: &Path) -> io::Result<Dir> {
        Dir::open_ambient_dir(path, cap_std::ambient_authority())
    }

    /// What cap-std cannot do in a directory on a share (`\\server\share`,
    /// a WSL distribution). It lists, creates, renames and removes by path:
    /// the open directory's own (`\\?\UNC\server\share\…`) without its first
    /// four characters, which leaves a path relative to the working directory.
    /// Here the path stays whole. As there, each folder on the way is opened
    /// in the root first, so a link cannot lead out of it.
    #[cfg(windows)]
    pub(super) mod share {
        use std::{
            ffi::OsString,
            io,
            os::windows::{ffi::OsStringExt, io::AsRawHandle},
            path::{Path, PathBuf},
        };

        use cap_std::fs::Dir;
        use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;

        /// The verbatim path of the open directory `dir`.
        fn path_of(dir: &Dir) -> io::Result<OsString> {
            let mut path = vec![0u16; 512];
            loop {
                // SAFETY: an open handle, and `path` holds its length.
                let len = unsafe {
                    GetFinalPathNameByHandleW(
                        dir.as_raw_handle(),
                        path.as_mut_ptr(),
                        path.len() as u32,
                        0,
                    )
                } as usize;
                if len == 0 {
                    return Err(io::Error::last_os_error());
                }
                if len < path.len() {
                    return Ok(OsString::from_wide(&path[..len]));
                }
                path.resize(len + 1, 0);
            }
        }

        /// The path of an entry; a link stays itself.
        pub(crate) struct Entry {
            path: PathBuf,
            /// Its folder, open so that nothing replaces it meanwhile.
            _folder: Option<Dir>,
        }

        impl AsRef<Path> for Entry {
            fn as_ref(&self) -> &Path {
                &self.path
            }
        }

        /// Entry `relative` of `dir`, which stays open while it is used.
        pub(crate) fn entry(dir: &Dir, relative: &Path) -> io::Result<Entry> {
            let Some(name) = relative.file_name() else {
                let path = path_of(&dir.open_dir(relative)?)?.into();
                return Ok(Entry {
                    path,
                    _folder: None,
                });
            };
            let folder = match relative.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => Some(dir.open_dir(parent)?),
                _ => None,
            };
            let mut path = path_of(folder.as_ref().unwrap_or(dir))?;
            // Not joined: a name such as `C:` would replace the path.
            if !path.as_encoded_bytes().ends_with(br"\") {
                path.push(r"\");
            }
            path.push(name);
            Ok(Entry {
                path: path.into(),
                _folder: folder,
            })
        }

        pub(crate) fn read_dir(dir: &Dir, relative: &Path) -> io::Result<std::fs::ReadDir> {
            let folder = dir.open_dir(relative)?;
            std::fs::read_dir(path_of(&folder)?)
        }

        pub(crate) fn create_dir(dir: &Dir, relative: &Path, recursive: bool) -> io::Result<()> {
            if !recursive {
                return std::fs::create_dir(entry(dir, relative)?);
            }
            let mut made = PathBuf::new();
            for part in relative.components() {
                made.push(part);
                match std::fs::create_dir(entry(dir, &made)?) {
                    Err(e) if dir.open_dir(&made).is_err() => return Err(e),
                    _ => {}
                }
            }
            Ok(())
        }
    }

    /// Opens a regular file to read or to write (created when missing). On
    /// Unix it is opened non-blocking, so a FIFO or device cannot stall the
    /// worker; anything but a regular file is refused before a byte moves.
    pub(crate) fn open_file(dir: &Dir, path: &Path, write: bool) -> io::Result<File> {
        let mut options = OpenOptions::new();
        if write {
            options.write(true).create(true);
        } else {
            options.read(true);
        }
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK).mode(0o644);
        }
        let file = dir.open_with(path, &options)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            // Node's codes: a directory is EISDIR, a FIFO or device EINVAL.
            let kind = if meta.is_dir() {
                io::ErrorKind::IsADirectory
            } else {
                io::ErrorKind::InvalidInput
            };
            return Err(io::Error::new(kind, "not a regular file"));
        }
        Ok(file)
    }

    /// Opens a single granted regular file `name` inside its parent directory
    /// `dir` (`root`) without following a leaf symlink, even when that symlink
    /// targets a sibling file inside `root` (`root` itself is not a granted
    /// folder).
    pub(crate) fn open_exact_file(
        dir: &Dir,
        root: &Path,
        name: &Path,
    ) -> io::Result<std::fs::File> {
        let mut parts = name.components();
        let Some(std::path::Component::Normal(leaf)) = parts.next() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        if parts.next().is_some() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        #[cfg(unix)]
        {
            let _ = root;
            use std::os::fd::{AsRawFd, FromRawFd};

            let c_leaf = c_name(leaf)?;
            // SAFETY: `dir` is a live directory descriptor and `c_leaf` is NUL-terminated.
            let fd = unsafe {
                libc::openat(
                    dir.as_raw_fd(),
                    c_leaf.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `openat` returned an owned file descriptor.
            let file = unsafe { std::fs::File::from_raw_fd(fd) };
            let meta = file.metadata()?;
            if !meta.is_file() {
                let kind = if meta.is_dir() {
                    io::ErrorKind::IsADirectory
                } else {
                    io::ErrorKind::InvalidInput
                };
                return Err(io::Error::new(kind, "not a regular file"));
            }
            Ok(file)
        }
        #[cfg(windows)]
        {
            let _ = leaf;
            use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};

            use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;

            if dir.symlink_metadata(name)?.is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "not granted",
                ));
            }
            let file = open_file(dir, name, false)?.into_std();
            let mut buf = vec![0u16; 512];
            let final_path = loop {
                // SAFETY: `file` is an open handle and `buf` holds `buf.len()` u16s.
                let len = unsafe {
                    GetFinalPathNameByHandleW(
                        file.as_raw_handle(),
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                        0,
                    )
                } as usize;
                if len == 0 {
                    return Err(io::Error::last_os_error());
                }
                if len < buf.len() {
                    break PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
                }
                buf.resize(len + 1, 0);
            };
            if !crate::access::same_path(&final_path, &root.join(name)) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "not granted",
                ));
            }
            Ok(file)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (root, leaf);
            Ok(open_file(dir, name, false)?.into_std())
        }
    }

    pub(super) fn stats(meta: Metadata) -> super::Stats {
        let millis = |time: io::Result<cap_std::time::SystemTime>| {
            // A time before the epoch is negative; one the file system does
            // not keep is 0.
            time.ok().map_or(0.0, |t| {
                match t.into_std().duration_since(std::time::UNIX_EPOCH) {
                    Ok(after) => after.as_secs_f64() * 1000.0,
                    Err(before) => -before.duration().as_secs_f64() * 1000.0,
                }
            })
        };
        #[cfg(unix)]
        let mode = {
            use cap_std::fs::MetadataExt;
            meta.mode()
        };
        // Node's modes on Windows: the type bits (a link's own, from
        // `lstat`), and write bits unless read-only.
        #[cfg(not(unix))]
        let mode = if meta.is_symlink() {
            0o120000
        } else if meta.is_dir() {
            0o040000
        } else {
            0o100000
        } | if meta.permissions().readonly() {
            0o444
        } else {
            0o666
        };
        super::Stats {
            size: meta.len() as f64,
            mode,
            atime_ms: millis(meta.accessed()),
            birthtime_ms: millis(meta.created()),
            mtime_ms: millis(meta.modified()),
            file: meta.is_file(),
            directory: meta.is_dir(),
            symlink: meta.is_symlink(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    /// cap-std alone lists, creates, renames and removes nothing on a share.
    #[cfg(windows)]
    #[test]
    fn a_directory_on_a_share_is_changed_in_its_root() {
        use std::path::{Path, PathBuf};

        use super::confined::{open_root, share};

        let temp = std::env::temp_dir().join(format!("nsh-share-{}", std::process::id()));
        std::fs::create_dir_all(&temp).unwrap();
        let local = std::fs::canonicalize(&temp).unwrap();
        // This machine's own administrative share of the drive.
        let text = local.to_str().unwrap().trim_start_matches(r"\\?\");
        let root = PathBuf::from(format!(r"\\localhost\{}$\{}", &text[..1], &text[3..]));
        let Ok(dir) = open_root(&root) else {
            eprintln!("skipped: {} cannot be opened", root.display());
            return;
        };
        share::create_dir(&dir, Path::new(r"a\b"), true).unwrap();
        share::create_dir(&dir, Path::new(r"a\b"), true).unwrap();
        assert!(share::create_dir(&dir, Path::new(r"a\b"), false).is_err());
        assert!(local.join(r"a\b").is_dir());
        std::fs::write(local.join(r"a\f"), "x").unwrap();
        let entry = |path: &str| share::entry(&dir, Path::new(path));
        std::fs::rename(entry(r"a\f").unwrap(), entry(r"a\b\g").unwrap()).unwrap();
        let names = |path: &str| -> Vec<_> {
            share::read_dir(&dir, Path::new(path))
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect()
        };
        assert_eq!(names("."), ["a"]);
        assert_eq!(names(r"a\b"), ["g"]);
        std::fs::remove_file(entry(r"a\b\g").unwrap()).unwrap();
        std::fs::remove_dir(entry(r"a\b").unwrap()).unwrap();
        assert!(!local.join(r"a\b").exists());
        // Out of the root, and a name that is a path of its own.
        assert!(entry(r"..\x\f").is_err());
        let odd = entry(r"a\C:").unwrap();
        assert!(odd.as_ref().starts_with(entry("a").unwrap()));
        drop(odd);
        drop(dir);
        std::fs::remove_dir_all(&temp).unwrap();
    }

    #[test]
    fn extreme_times_are_told_without_a_panic() {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        let millis = |time: SystemTime| match time.duration_since(UNIX_EPOCH) {
            Ok(after) => after.as_secs_f64() * 1000.0,
            Err(before) => -before.duration().as_secs_f64() * 1000.0,
        };
        for ordinary in [0.0, 1_700_000_000_000.0, -86_400_000.0] {
            assert_eq!(millis(super::time(ordinary)), ordinary);
        }
        // The last second `st_mtime` holds, and the first.
        #[cfg(unix)]
        for sign in [1.0, -1.0] {
            let told = millis(super::time(sign * i64::MAX as f64 * 1000.0));
            assert!(told * sign > 9.2e21, "{told}");
        }
        for none in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300] {
            assert_eq!(super::time(none), UNIX_EPOCH);
        }
        assert_eq!(
            super::time(1500.0),
            UNIX_EPOCH + Duration::from_millis(1500)
        );
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn writable_system(root: &std::path::Path) -> crate::element::System {
        use std::sync::Arc;

        use crate::{
            access::{Access, Capabilities, TrustedPaths},
            element::{Quotas, System},
        };
        let mut declared = Capabilities::default();
        declared.fs.write = vec![root.to_str().unwrap().into()];
        declared.fs.read = declared.fs.write.clone();
        System::new(
            Arc::new(Access {
                declared,
                granted: None,
            }),
            None,
            TrustedPaths::default(),
            Quotas::default(),
        )
    }

    #[cfg(unix)]
    async fn write_file(
        sys: &crate::element::System,
        path: &std::path::Path,
        bytes: &[u8],
    ) -> Result<(), crate::element::JsError> {
        super::grant(sys, path.to_str().unwrap(), true)?
            .write(bytes.to_vec())
            .await
    }

    #[cfg(unix)]
    async fn make_dir(
        sys: &crate::element::System,
        path: &std::path::Path,
        recursive: bool,
    ) -> Result<(), crate::element::JsError> {
        super::grant(sys, path.to_str().unwrap(), true)?
            .mkdir(recursive, None)
            .await
    }

    /// By the names a disk may take for it, there or not yet; a directory above
    /// it only when that is moved.
    #[test]
    fn the_directory_of_updates_is_known_by_its_other_names() {
        let temp = std::env::temp_dir().join(format!("nsh-kept-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data = temp.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let kept = |name: &str, moved| super::is_kept(&data, &data.join(name), moved);
        for there in [false, true] {
            if there {
                std::fs::create_dir(data.join("updates")).unwrap();
            }
            for name in ["updates", "updates/a", "Updates/a", "UPDATES"] {
                assert!(kept(name, false), "{name}");
            }
            #[cfg(windows)]
            for name in [
                "updates.",
                "updates ",
                "Updates. ./a",
                "updates:stream",
                "updates::$INDEX_ALLOCATION",
            ] {
                assert!(kept(name, false), "{name}");
            }
            for name in ["updates-2", "my/updates", "a"] {
                assert!(!kept(name, false) && !kept(name, true), "{name}");
            }
            assert!(!super::is_kept(&data, &data, false));
            assert!(super::is_kept(&data, &data, true));
            assert!(super::is_kept(&data, &temp, true));
        }
        // Before there is a data directory, one put in its place holds it.
        std::fs::remove_dir_all(&data).unwrap();
        assert!(super::is_kept(&data, &data, true));
        assert!(!super::is_kept(&data, &temp.join("other"), true));
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// A link goes up from where the link before it leads, not from where its
    /// text says: `s/../data` is not the `data` beside `s`.
    #[cfg(unix)]
    #[test]
    fn a_link_through_another_and_up_is_kept() {
        let temp = std::env::temp_dir().join(format!("nsh-kept-up-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(temp.join("a")).unwrap();
        std::fs::create_dir_all(temp.join("real/sub")).unwrap();
        let temp = std::fs::canonicalize(&temp).unwrap();
        let data = temp.join("a/data");
        std::os::unix::fs::symlink(temp.join("real/sub"), temp.join("a/s")).unwrap();
        std::os::unix::fs::symlink("s/../data", &data).unwrap();
        // Before there is a directory it leads to, too.
        for there in [false, true] {
            if there {
                std::fs::create_dir_all(temp.join("real/data/updates")).unwrap();
                std::fs::write(data.join("updates/a.txt"), "a").unwrap();
            }
            for link in ["a/data", "a/s"] {
                for moved in [false, true] {
                    assert!(super::is_kept(&data, &temp.join(link), moved), "{link}");
                }
            }
            assert!(super::is_kept(&data, &temp.join("real/data"), true));
            assert!(super::is_kept(
                &data,
                &temp.join("real/data/updates/new"),
                false
            ));
            assert!(!super::is_kept(&data, &temp.join("a/mine"), true));
            assert!(!super::is_kept(&data, &temp.join("real/data/mine"), true));
        }
        // One that leads nowhere but to itself.
        let odd = temp.join("a/loop");
        std::os::unix::fs::symlink("loop", &odd).unwrap();
        assert!(super::is_kept(&odd, &odd, false));

        let mut sys = writable_system(&temp);
        sys.data_dir = Some(data.clone());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let grant = |path: &str| super::grant(&sys, temp.join(path).to_str().unwrap(), true);
        for link in ["a/data", "a/s"] {
            let rename = grant(link).unwrap().rename(grant("a/gone").unwrap());
            let error = runtime.block_on(rename).unwrap_err();
            assert_eq!(error.code(), Some("ERR_ACCESS_DENIED"), "{link}: {error:?}");
            let error = runtime.block_on(grant(link).unwrap().unlink()).unwrap_err();
            assert_eq!(error.code(), Some("ERR_ACCESS_DENIED"), "{link}: {error:?}");
        }
        runtime
            .block_on(write_file(&sys, &data.join("mine"), b"b"))
            .unwrap();
        assert_eq!(std::fs::read(data.join("updates/a.txt")).unwrap(), b"a");
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// The prefix of a path that Windows has only with `\\?\`.
    #[test]
    fn a_long_prefix_is_the_plain_one() {
        for (long, plain) in [
            (r"\\?\C:", "C:"),
            ("C:", "C:"),
            (r"\\?\UNC\SERVER\SHARE", r"\\SERVER\SHARE"),
            (r"\\SERVER\SHARE", r"\\SERVER\SHARE"),
        ] {
            assert_eq!(super::plain_prefix(long.into()), plain);
        }
    }

    /// macOS has the user's files under the path of their volume, and every file
    /// below `/.nofollow`, too.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_directory_of_updates_is_known_under_other_roots() {
        let temp = std::env::temp_dir().join(format!("nsh-kept-roots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(temp.join("data/updates")).unwrap();
        let data = std::fs::canonicalize(temp.join("data")).unwrap();
        std::fs::write(data.join("updates/a.txt"), "a").unwrap();
        let mut sys = writable_system(std::path::Path::new("/"));
        sys.data_dir = Some(data.clone());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        for root in [
            "/System/Volumes/Data",
            "/system/volumes/DATA",
            "/.nofollow",
            "/.nofollow/System/Volumes/Data",
        ] {
            let again = std::path::Path::new(root).join(data.strip_prefix("/").unwrap());
            if !again.exists() {
                // Of a disk that tells case apart, or an older macOS.
                assert_ne!(root, "/System/Volumes/Data");
                continue;
            }
            let kept = |path: &std::path::Path, moved| super::is_kept(&data, path, moved);
            assert!(kept(&again.join("updates/new"), false), "{root}");
            assert!(kept(&again, true) && !kept(&again, false), "{root}");
            assert!(!kept(&again.join("mine"), true), "{root}");
            // A data directory named that way is the same.
            assert!(super::is_kept(&again, &data.join("updates"), false));

            let write = |name: &str| runtime.block_on(write_file(&sys, &again.join(name), b"b"));
            let error = write("updates/a.txt").unwrap_err();
            assert_eq!(error.code(), Some("ERR_ACCESS_DENIED"), "{error:?}");
            if !root.starts_with("/.nofollow") {
                write("mine").unwrap();
            }
        }
        assert_eq!(std::fs::read(data.join("updates/a.txt")).unwrap(), b"a");
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// `/home` of macOS is a link to the directory of that name on the volume of
    /// the user's files. A data directory below it is the app's to write.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_link_to_its_own_name_on_the_volume_keeps_nothing_else() {
        let volume = std::path::Path::new("/System/Volumes/Data/home");
        if std::fs::read_link("/home").ok().as_deref() != Some(volume) {
            return;
        }
        for home in [std::path::Path::new("/home"), volume] {
            let data = home.join("nsh-nobody/data");
            for again in [std::path::Path::new("/home"), volume] {
                let again = again.join("nsh-nobody/data");
                let kept = |name: &str, moved| super::is_kept(&data, &again.join(name), moved);
                assert!(!kept("mine", false) && !kept("mine", true), "{data:?}");
                assert!(kept("updates/new", false) && kept("", true), "{data:?}");
            }
        }
        // The link itself is kept when the data directory is named through it.
        let updates = super::Updates::of(std::path::Path::new("/home/nsh-nobody/data"));
        for home in [std::path::Path::new("/home"), volume] {
            assert!(updates.hold(home, super::Change::Removed), "{home:?}");
        }
    }

    /// One that leads only to itself by such a name is kept, as others are.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_link_to_itself_by_another_root_is_kept() {
        let temp = std::env::temp_dir().join(format!("nsh-kept-self-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let temp = std::fs::canonicalize(&temp).unwrap();
        for (name, root) in [("a", "/System/Volumes/Data"), ("b", "/.nofollow")] {
            let link = temp.join(name);
            std::os::unix::fs::symlink(format!("{root}{}", link.display()), &link).unwrap();
            assert!(super::is_kept(&link, &link, false), "{root}");
        }
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// Windows keeps the `\\?\` of a path too long to go without.
    #[cfg(windows)]
    #[test]
    fn the_directory_of_updates_is_known_by_a_long_path() {
        let temp = std::env::temp_dir().join(format!("nsh-kept-long-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data = temp.join("data");
        let long = |name: &str| {
            let path = data.join(name).join("a".repeat(150)).join("b".repeat(150));
            std::fs::create_dir_all(&path).unwrap();
            path
        };
        assert!(super::is_kept(&data, &long("updates"), false));
        assert!(!super::is_kept(&data, &long("mine"), true));
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// What a link of the data directory leads to is known before it is there.
    #[cfg(unix)]
    #[test]
    fn where_a_link_leads_is_kept_when_it_is_made_later() {
        let temp = std::env::temp_dir().join(format!("nsh-kept-later-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let temp = std::fs::canonicalize(&temp).unwrap();
        std::os::unix::fs::symlink("real/data", temp.join("data")).unwrap();
        let mut sys = writable_system(&temp);
        sys.data_dir = Some(temp.join("data"));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let write = |name: &str| runtime.block_on(write_file(&sys, &temp.join(name), b"a"));
        // The first write finds the places, for all of the run.
        write("first").unwrap();
        std::fs::create_dir_all(temp.join("real/data/updates")).unwrap();
        for name in ["real/data/updates/a.txt", "data/updates/a.txt"] {
            let error = write(name).unwrap_err();
            assert_eq!(error.code(), Some("ERR_ACCESS_DENIED"), "{name}: {error:?}");
        }
        for name in ["real/data/mine", "data/mine", "real/mine"] {
            write(name).unwrap();
        }
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// Runs `script` in PowerShell, `$at` being `at`: whether it succeeded.
    #[cfg(windows)]
    fn powershell(script: &str, at: &std::path::Path) -> bool {
        let script = format!(
            "$ErrorActionPreference='Stop'; $at='{}'; {script}",
            at.display()
        );
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .status()
            .is_ok_and(|status| status.success())
    }

    /// A volume that has no drive letter, mounted in a folder: a data directory on
    /// it is the app's to write, but for its updates, and the folder stays.
    /// Making one takes an administrator; without, this is skipped.
    #[cfg(windows)]
    #[test]
    fn a_data_directory_on_a_volume_mounted_in_a_folder_is_writable() {
        /// Detaches the volume however the test ends.
        struct Disk(std::path::PathBuf);
        impl Drop for Disk {
            fn drop(&mut self) {
                powershell(
                    r"Dismount-DiskImage -ImagePath $at\disk.vhdx | Out-Null",
                    &self.0,
                );
                let _ = std::fs::remove_dir(self.0.join("Vol"));
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let temp = std::env::temp_dir().join(format!("nsh-kept-volume-{}", std::process::id()));
        std::fs::create_dir_all(temp.join("Vol")).unwrap();
        let disk = Disk(crate::access::canonicalize(&temp).unwrap());
        let temp = disk.0.as_path();
        let made = powershell(
            r#"
            "create vdisk file=`"$at\disk.vhdx`" maximum=64 type=expandable
            select vdisk file=`"$at\disk.vhdx`"
            attach vdisk
            create partition primary
            format fs=ntfs quick
            assign mount=`"$at\Vol`"" | Set-Content -Encoding ascii $at\disk.txt
            diskpart /s $at\disk.txt | Out-Host
            exit $LASTEXITCODE"#,
            temp,
        );
        if !made {
            eprintln!("skipped: no volume could be mounted");
            return;
        }
        let volume = std::fs::read_link(temp.join("Vol")).unwrap();
        assert!(volume.to_str().unwrap().starts_with(r"\\?\Volume{"));

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        // The name of the folder as the disk has it, and as it may be written.
        for folder in ["Vol", "vol"] {
            let data = temp.join(folder).join("data");
            // Before there is a data directory, too.
            for there in [false, true] {
                if there {
                    std::fs::create_dir_all(data.join("updates")).unwrap();
                }
                let kept = |path: &std::path::Path, moved| super::is_kept(&data, path, moved);
                for moved in [false, true] {
                    assert!(!kept(&data.join("mine"), moved), "{folder} {there}");
                    assert!(!kept(&temp.join(r"Vol\other"), moved), "{folder} {there}");
                    assert!(kept(&data.join(r"updates\a"), moved), "{folder} {there}");
                    assert!(
                        kept(&volume.join(r"data\updates\a"), moved),
                        "{folder} {there}"
                    );
                }
                for above in [data.as_path(), &temp.join("Vol"), temp] {
                    assert!(kept(above, true) && !kept(above, false), "{folder} {there}");
                }
            }

            let mut sys = writable_system(temp);
            sys.data_dir = Some(data.clone());
            let of =
                |path: &std::path::Path| super::grant(&sys, path.to_str().unwrap(), true).unwrap();
            let write = |path: &std::path::Path| runtime.block_on(of(path).write(b"b".to_vec()));
            let refused = |result: Result<(), super::JsError>| {
                let error = result.unwrap_err();
                assert_eq!(
                    error.code(),
                    Some("ERR_ACCESS_DENIED"),
                    "{folder}: {error:?}"
                );
            };
            refused(write(&data.join(r"updates\a.txt")));
            refused(runtime.block_on(of(&temp.join(folder)).rmdir()));
            refused(runtime.block_on(of(&temp.join(folder)).rename(of(&temp.join("gone")))));
            // As the roots of an app are: the data directory itself, which may be
            // the folder too.
            for data in [&data, &temp.join(folder)] {
                let mut sys = writable_system(data);
                sys.data_dir = Some(data.clone());
                let of = |path: &std::path::Path| {
                    super::grant(&sys, path.to_str().unwrap(), true).unwrap()
                };
                runtime.block_on(of(data).mkdir(true, None)).unwrap();
                let mine = of(&data.join("mine")).write(b"b".to_vec());
                runtime.block_on(mine).unwrap();
                let updates = of(&data.join(r"updates\a.txt")).write(b"b".to_vec());
                refused(runtime.block_on(updates));
            }
            assert_eq!(std::fs::read(data.join("mine")).unwrap(), b"b");

            // A junction on the volume is a link as any other.
            let link = temp.join(r"Vol\link");
            assert!(powershell(
                r"New-Item -ItemType Junction -Path $at\link -Target $at\data | Out-Null",
                &temp.join("Vol"),
            ));
            for moved in [false, true] {
                assert!(super::is_kept(&link, &link, moved));
                assert!(super::is_kept(&link, &data.join("updates"), moved));
                assert!(!super::is_kept(&link, &data.join("mine"), moved));
            }
            std::fs::remove_dir(&link).unwrap();
            std::fs::remove_dir_all(&data).unwrap();
        }
    }

    /// A WSL distribution shows the drive too, under a path of its own.
    #[cfg(windows)]
    #[test]
    fn the_directory_of_updates_is_known_through_a_wsl_mount() {
        use std::path::Path;

        use super::Change;

        let updates = super::Updates::of(Path::new(r"C:\nsh-no-such\My App"));
        let kept = |path: &str, moved| {
            let change = if moved { Change::Moved } else { Change::Made };
            updates.hold(Path::new(path), change)
        };
        for path in [
            r"\\wsl$\Ubuntu\mnt\c\nsh-no-such\My App\updates",
            r"\\wsl$\Ubuntu\mnt\c\nsh-no-such\My App\updates\a\b",
            r"\\?\UNC\wsl$\Ubuntu\mnt\C\NSH-NO-SUCH\my app\Updates.\a",
            r"\\wsl$\Ubuntu\c\nsh-no-such\My App\updates",
            r"\\wsl$\Ubuntu\c\c\nsh-no-such\My App\updates",
            r"\\wsl$\Ubuntu\mnt\c\NSH-NO~1\MYAPP~1\UPDATE~1\a",
        ] {
            assert!(kept(path, false) && kept(path, true), "{path}");
        }
        for path in [
            r"\\wsl$\Ubuntu\mnt\c\nsh-no-such",
            r"\\wsl$\Ubuntu\mnt\c\nsh-no-such\My App",
        ] {
            assert!(!kept(path, false) && kept(path, true), "{path}");
        }
        for path in [
            r"\\wsl$\Ubuntu",
            r"\\wsl$\Ubuntu\home\me\c",
            r"\\wsl$\Ubuntu\home\me\updates",
            r"\\wsl$\Ubuntu\mnt\c\nsh-no-such\My App\updates-2",
            r"\\wsl$\Ubuntu\mnt\d\nsh-no-such\My App\updates",
            r"D:\c\nsh-no-such\My App\updates",
        ] {
            assert!(!kept(path, false) && !kept(path, true), "{path}");
        }
    }

    /// By each name the disk takes for it, writing, deleting and moving are
    /// refused; everything beside it stays the app's.
    #[cfg(any(unix, windows))]
    #[test]
    fn an_app_cannot_change_its_updates_by_another_name() {
        let temp = std::env::temp_dir().join(format!("nsh-kept-other-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(temp.join("data/updates")).unwrap();
        let root = crate::access::canonicalize(&temp).unwrap();
        let data = root.join("data");
        for file in ["data/updates/a.txt", "data/mine", "data/gone"] {
            std::fs::write(root.join(file), "a").unwrap();
        }
        std::fs::create_dir(root.join("dir")).unwrap();
        let mut sys = writable_system(&root);
        sys.data_dir = Some(data.clone());
        let of = |name: &str| super::grant(&sys, root.join(name).to_str().unwrap(), true).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let refused = |what: &str, result: Result<(), super::JsError>| {
            let error = result.expect_err(what);
            assert_eq!(error.code(), Some("ERR_ACCESS_DENIED"), "{what}: {error:?}");
        };

        let file = "data/updates/a.txt";
        refused(file, runtime.block_on(of(file).write(b"b".to_vec())));
        refused(file, runtime.block_on(of(file).unlink()));
        refused("rmdir", runtime.block_on(of("data/updates").rmdir()));
        let mut names = vec!["data/updates", "data"];
        // A disk that ignores case has the same directory there.
        if data.join("UPDATES").exists() {
            names.extend(["data/UPDATES", "DATA"]);
        }
        if cfg!(windows) {
            names.extend([
                "data/updates.",
                "data/updates ",
                "data/updates::$INDEX_ALLOCATION",
                "DATA.",
            ]);
        }
        for name in names {
            refused(name, runtime.block_on(of(name).rename(of("other"))));
            refused(name, runtime.block_on(of("dir").rename(of(name))));
        }
        assert_eq!(std::fs::read(data.join("updates/a.txt")).unwrap(), b"a");

        runtime
            .block_on(of("data/mine").write(b"b".to_vec()))
            .unwrap();
        runtime
            .block_on(of("data/mine").rename(of("data/updates-2")))
            .unwrap();
        runtime.block_on(of("data/gone").unlink()).unwrap();
        assert_eq!(std::fs::read(data.join("updates-2")).unwrap(), b"b");
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// Whatever name leads there, and by moving a directory above it neither;
    /// everything beside it stays the app's.
    #[cfg(unix)]
    #[test]
    fn an_app_cannot_write_its_updates() {
        let temp = std::env::temp_dir().join(format!("nsh-kept-updates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let root = std::fs::canonicalize(&temp).unwrap();
        let data = root.join("data");
        let updates = data.join("updates");
        std::fs::create_dir_all(updates.join("assets")).unwrap();
        std::fs::create_dir_all(data.join("mine")).unwrap();
        std::fs::write(updates.join("assets/a.txt"), "a").unwrap();
        std::fs::write(data.join("mine/file"), "").unwrap();
        std::os::unix::fs::symlink(&updates, data.join("link")).unwrap();
        std::os::unix::fs::symlink(updates.join("new"), data.join("dangling")).unwrap();
        let mut sys = writable_system(&root);
        sys.data_dir = Some(data.clone());

        let path = |name: &str| data.join(name).to_str().unwrap().to_owned();
        let of = |name: &str, write| super::grant(&sys, &path(name), write).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let run = |work: std::pin::Pin<Box<dyn Future<Output = Result<(), super::JsError>>>>| {
            runtime.block_on(work)
        };
        let refused = |result: Result<(), super::JsError>| {
            let error = result.unwrap_err();
            assert_eq!(error.code(), Some("ERR_ACCESS_DENIED"), "{error:?}");
        };
        let mut names = vec!["updates/assets/a.txt", "link/assets/a.txt", "dangling"];
        // A disk that ignores case has the same file there.
        if data.join("UPDATES").exists() {
            names.push("UPDATES/assets/a.txt");
        }
        for name in names {
            refused(run(Box::pin(of(name, true).write(b"b".to_vec()))));
            if name != "dangling" {
                refused(run(Box::pin(of(name, true).unlink())));
            }
        }
        refused(run(Box::pin(of("updates/more", true).mkdir(true, None))));
        refused(run(Box::pin(of("updates", true).rmdir())));
        refused(run(Box::pin(
            of("mine/file", true).rename(of("updates/file", true)),
        )));
        refused(run(Box::pin(
            of("updates/assets", true).rename(of("mine/assets", true)),
        )));
        for (from, to) in [("", "../other"), ("mine", "")] {
            refused(run(Box::pin(of(from, true).rename(of(to, true)))));
        }
        assert_eq!(std::fs::read(updates.join("assets/a.txt")).unwrap(), b"a");
        assert!(!updates.join("new").exists());

        run(Box::pin(of("mine/file", true).write(b"b".to_vec()))).unwrap();
        run(Box::pin(of("mine", true).rename(of("updates-2", true)))).unwrap();
        run(Box::pin(of("link", true).unlink())).unwrap();
        run(Box::pin(async {
            of("updates/assets/a.txt", false)
                .stat(false)
                .await
                .map(drop)
        }))
        .unwrap();

        // A name the disk may spell in another way is asked of it again.
        for (name, other) in [("a.txt", false), ("UPDATE~1", true), ("updat\u{e9}s", true)] {
            assert_eq!(super::has_other_names(name.as_ref()), other, "{name}");
            let (_, real) = super::through_links(&data, name.as_ref(), false).unwrap();
            assert_eq!(real.is_none(), other, "{name}");
        }

        // As the directory's `cwd`, a program would write there.
        let access = |name: &str| {
            sys.access
                .authorize_file_with_paths(&data.join(name), &data, &sys.paths, true)
        };
        assert!(matches!(
            access("updates/assets"),
            Err(crate::access::FileRefusal::NotGranted(_))
        ));
        assert!(access("updates-2").is_ok());

        // Wherever a link in its place, or in the data directory's, leads: only
        // others make one, which is seen at the next launch.
        let relaunch = || sys.locals.get::<super::KnownUpdates>().0.take();
        let elsewhere = root.join("elsewhere");
        std::fs::rename(&updates, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &updates).unwrap();
        relaunch();
        refused(run(Box::pin(
            of("updates/assets/a.txt", true).write(b"b".to_vec()),
        )));
        refused(run(Box::pin(
            of("../elsewhere/assets/a.txt", true).write(b"b".to_vec()),
        )));
        std::fs::remove_file(&updates).unwrap();
        std::fs::rename(&elsewhere, &updates).unwrap();
        let moved = root.join("moved");
        std::fs::rename(&data, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &data).unwrap();
        relaunch();
        for name in ["updates/assets/a.txt", "../moved/updates/assets/a.txt"] {
            refused(run(Box::pin(of(name, true).write(b"b".to_vec()))));
        }
        std::fs::remove_file(&data).unwrap();
        std::fs::rename(&moved, &data).unwrap();
        relaunch();
        assert_eq!(std::fs::read(updates.join("assets/a.txt")).unwrap(), b"a");

        // The app itself cannot put a link there while it runs: it makes none,
        // and one it finds goes neither to its place nor above.
        std::fs::create_dir_all(elsewhere.join("data/updates")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, data.join("found")).unwrap();
        for to in ["updates", "Updates", "", "../data"] {
            refused(run(Box::pin(of("found", true).rename(of(to, true)))));
        }

        // A link on the way there is as much a part of it.
        std::fs::rename(&updates, root.join("last")).unwrap();
        std::fs::create_dir(root.join("way")).unwrap();
        for (link, to) in [
            (updates.clone(), "../step"),
            (root.join("step"), "way/on/last"),
            (root.join("way/on"), ".."),
        ] {
            std::os::unix::fs::symlink(to, link).unwrap();
        }
        assert!(updates.join("assets/a.txt").exists());
        relaunch();
        for name in ["../step", "../way/on"] {
            refused(run(Box::pin(of(name, true).unlink())));
            refused(run(Box::pin(of(name, true).rename(of("mine-2", true)))));
            refused(run(Box::pin(of("found", true).rename(of(name, true)))));
        }
        refused(run(Box::pin(
            of("../way", true).rename(of("../way-2", true)),
        )));
        refused(run(Box::pin(
            of("../last/assets/a.txt", true).write(b"b".to_vec()),
        )));
        std::fs::remove_file(&updates).unwrap();
        std::fs::rename(root.join("last"), &updates).unwrap();
        relaunch();

        // Before there is a data directory, neither a directory nor a link to
        // one takes its place.
        let away = root.join("away");
        std::fs::rename(&data, &away).unwrap();
        std::fs::create_dir_all(root.join("plain/updates")).unwrap();
        std::os::unix::fs::symlink(root.join("plain"), root.join("linked")).unwrap();
        for launched in [false, true] {
            if launched {
                relaunch();
            }
            for from in ["../plain", "../linked"] {
                refused(run(Box::pin(of(from, true).rename(of("", true)))));
                assert!(std::fs::symlink_metadata(&data).is_err(), "{from}");
            }
        }
        std::fs::rename(&away, &data).unwrap();
        relaunch();

        // Nor make the directory where there is none yet.
        std::fs::remove_dir_all(&updates).unwrap();
        for name in ["updates", "Updates"] {
            refused(run(Box::pin(of(name, true).mkdir(false, None))));
            refused(run(Box::pin(of("updates-2", true).rename(of(name, true)))));
        }
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// A dangling link's target is resolved as the filesystem resolves it:
    /// links in its path before `..`, never by collapsing the text first,
    /// and never through a link that leaves the granted root. Absolute
    /// targets inside the root, relative `..` targets and chains still
    /// create their target.
    #[cfg(unix)]
    #[test]
    fn writes_through_dangling_links_resolve_their_targets() {
        use std::os::unix::fs::symlink;

        let base = std::env::temp_dir().join(format!("nsh-fs-dangling-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let root = crate::access::canonicalize(&root).unwrap();
        let outside = crate::access::canonicalize(&outside).unwrap();
        std::fs::write(root.join("out.txt"), "wrong").unwrap();
        symlink(root.join("a/b"), root.join("dir_link")).unwrap();
        symlink("dir_link/../out.txt", root.join("link")).unwrap();
        symlink(
            root.join("dir_link/../out-absolute.txt"),
            root.join("absolute-link"),
        )
        .unwrap();
        symlink(&outside, root.join("away")).unwrap();
        symlink("away/../inside.txt", root.join("escape")).unwrap();
        symlink(&root, outside.join("back")).unwrap();
        symlink("away/back/reentered.txt", root.join("reenter")).unwrap();
        symlink(root.join("real/absolute.txt"), root.join("absolute")).unwrap();
        symlink("sub/../target.txt", root.join("relative")).unwrap();
        symlink("missing-chain.txt", root.join("chain-end")).unwrap();
        symlink("chain-end", root.join("chain-start")).unwrap();
        symlink(
            "missing_dir/../file.txt",
            root.join("missing-parent-dotdot"),
        )
        .unwrap();
        symlink("missing_dir/file.txt", root.join("missing-parent-file")).unwrap();
        symlink("a/./missing.txt", root.join("curdir-target")).unwrap();
        symlink("sub/link2", root.join("link1")).unwrap();
        symlink("../nested-missing.txt", root.join("sub/link2")).unwrap();
        symlink("cycle-b", root.join("cycle-a")).unwrap();
        symlink("cycle-a", root.join("cycle-b")).unwrap();
        let sys = writable_system(&root);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            write_file(&sys, &root.join("link"), b"right")
                .await
                .unwrap();
            write_file(&sys, &root.join("absolute-link"), b"absolute-parent")
                .await
                .unwrap();
            assert!(
                write_file(&sys, &root.join("escape"), b"escape")
                    .await
                    .is_err()
            );
            assert!(
                write_file(&sys, &root.join("reenter"), b"reenter")
                    .await
                    .is_err()
            );
            write_file(&sys, &root.join("absolute"), b"absolute")
                .await
                .unwrap();
            write_file(&sys, &root.join("relative"), b"relative")
                .await
                .unwrap();
            write_file(&sys, &root.join("chain-start"), b"chain")
                .await
                .unwrap();
            assert!(
                write_file(&sys, &root.join("missing-parent-dotdot"), b"no")
                    .await
                    .is_err()
            );
            assert!(
                write_file(&sys, &root.join("missing-parent-file"), b"no")
                    .await
                    .is_err()
            );
            write_file(&sys, &root.join("curdir-target"), b"curdir")
                .await
                .unwrap();
            write_file(&sys, &root.join("link1"), b"nested")
                .await
                .unwrap();
            assert!(
                write_file(&sys, &root.join("cycle-a"), b"cycle")
                    .await
                    .is_err()
            );
        });
        assert_eq!(
            std::fs::read_to_string(root.join("a/out.txt")).unwrap(),
            "right"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("out.txt")).unwrap(),
            "wrong"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("a/out-absolute.txt")).unwrap(),
            "absolute-parent"
        );
        assert!(!root.join("out-absolute.txt").exists());
        assert!(!root.join("inside.txt").exists());
        assert!(!base.join("inside.txt").exists());
        assert!(!root.join("reentered.txt").exists());
        assert_eq!(
            std::fs::read_to_string(root.join("real/absolute.txt")).unwrap(),
            "absolute"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("target.txt")).unwrap(),
            "relative"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("missing-chain.txt")).unwrap(),
            "chain"
        );
        assert!(!root.join("missing_dir").exists());
        assert!(!root.join("file.txt").exists());
        assert_eq!(
            std::fs::read_to_string(root.join("a/missing.txt")).unwrap(),
            "curdir"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("nested-missing.txt")).unwrap(),
            "nested"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A target whose text requires a directory at the end (a trailing
    /// separator or `/.`) is never rewritten as though that requirement
    /// were not there: a file is not overwritten and a missing directory
    /// is not created as a regular file. A literal final dot in a name is
    /// still just a name.
    #[cfg(unix)]
    #[test]
    fn writes_through_dangling_links_reject_targets_requiring_directories() {
        use std::os::unix::fs::symlink;

        let base = std::env::temp_dir().join(format!("nsh-fs-dir-targets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("root");
        std::fs::create_dir_all(&root).unwrap();
        let root = crate::access::canonicalize(&root).unwrap();
        std::fs::write(root.join("existing_file"), "keep").unwrap();
        symlink("existing_file", root.join("file_link")).unwrap();
        for (target, name) in [
            ("existing_file/", "file-slash"),
            ("existing_file/.", "file-dot"),
            ("file_link/.", "file-link-dot"),
            ("missing_dir/", "missing-slash"),
            ("missing_dir/.", "missing-dot"),
        ] {
            symlink(target, root.join(name)).unwrap();
        }
        symlink("note.", root.join("literal-dot")).unwrap();
        let sys = writable_system(&root);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            for name in [
                "file-slash",
                "file-dot",
                "file-link-dot",
                "missing-slash",
                "missing-dot",
            ] {
                assert!(
                    write_file(&sys, &root.join(name), b"bad").await.is_err(),
                    "{name}"
                );
            }
            write_file(&sys, &root.join("literal-dot"), b"dot")
                .await
                .unwrap();
        });
        assert_eq!(
            std::fs::read_to_string(root.join("existing_file")).unwrap(),
            "keep"
        );
        assert!(!root.join("missing_dir").exists());
        assert_eq!(std::fs::read_to_string(root.join("note.")).unwrap(), "dot");
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// `mkdir` acts on a dangling symlink itself: both plain and recursive
    /// creation fail with `EEXIST` instead of creating the directory the
    /// link points at. Links to existing directories still work as parent
    /// directories and as recursive no-ops.
    #[cfg(unix)]
    #[test]
    fn mkdir_never_creates_the_target_of_a_dangling_link() {
        use std::os::unix::fs::symlink;

        let base = std::env::temp_dir().join(format!("nsh-fs-mkdir-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("root");
        std::fs::create_dir_all(root.join("real")).unwrap();
        let root = crate::access::canonicalize(&root).unwrap();
        std::fs::write(root.join("file"), "file").unwrap();
        symlink("missing-plain", root.join("dangling-plain")).unwrap();
        symlink("missing-recursive", root.join("dangling-recursive")).unwrap();
        symlink("real", root.join("dir-link")).unwrap();
        symlink(root.join("real"), root.join("absolute-dir-link")).unwrap();
        symlink("file", root.join("file-link")).unwrap();
        let sys = writable_system(&root);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let plain = make_dir(&sys, &root.join("dangling-plain"), false)
                .await
                .unwrap_err();
            assert_eq!(plain.code(), Some("EEXIST"));
            let recursive = make_dir(&sys, &root.join("dangling-recursive"), true)
                .await
                .unwrap_err();
            assert_eq!(recursive.code(), Some("EEXIST"));
            assert!(
                make_dir(&sys, &root.join("dangling-recursive/child"), true)
                    .await
                    .is_err()
            );
            make_dir(&sys, &root.join("dir-link/new-child"), false)
                .await
                .unwrap();
            make_dir(&sys, &root.join("dir-link"), true).await.unwrap();
            make_dir(&sys, &root.join("dir-link/a/b"), true)
                .await
                .unwrap();
            make_dir(&sys, &root.join("absolute-dir-link"), true)
                .await
                .unwrap();
            let existing = make_dir(&sys, &root.join("dir-link"), false)
                .await
                .unwrap_err();
            assert_eq!(existing.code(), Some("EEXIST"));
            let file = make_dir(&sys, &root.join("file-link"), true)
                .await
                .unwrap_err();
            assert_eq!(file.code(), Some("EEXIST"));
        });
        assert!(!root.join("missing-plain").exists());
        assert!(!root.join("missing-recursive").exists());
        assert!(!root.join("missing-recursive/child").exists());
        assert!(root.join("real/new-child").is_dir());
        assert!(root.join("real/a/b").is_dir());
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A pasted or dropped file is readable at its exact path, by the path
    /// as the event named it or its resolved form; nothing beside it, no
    /// write, and only within the host's grant when the host narrows.
    #[cfg(unix)]
    #[test]
    fn pasted_files_are_readable_at_their_exact_paths() {
        use std::{os::unix::fs::symlink, sync::Arc};

        use crate::{
            access::{Access, Capabilities, TrustedPaths},
            element::{Quotas, System},
        };
        let base = std::env::temp_dir().join(format!("nsh-fs-pasted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let data = base.join("data");
        let desk = base.join("desk");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(desk.join("folder/inner")).unwrap();
        std::fs::write(desk.join("a b.txt"), "pasted").unwrap();
        std::fs::write(desk.join("secret.txt"), "beside").unwrap();
        symlink(&desk, base.join("link")).unwrap();
        let mut declared = Capabilities::default();
        declared.fs.read = vec!["${dataDir}".into()];
        declared.fs.write = vec!["${dataDir}".into()];
        let sys = |granted: Option<Capabilities>| {
            System::new(
                Arc::new(Access {
                    declared: declared.clone(),
                    granted,
                }),
                Some(data.clone()),
                TrustedPaths::default(),
                Quotas::default(),
            )
        };
        let app = sys(None);
        let file = base.join("link/a b.txt");
        let file = file.to_str().unwrap();
        let real = crate::access::canonicalize(&desk.join("a b.txt")).unwrap();
        let real = real.to_str().unwrap();
        let denied = |r: Result<super::Grant, crate::element::JsError>| match r {
            Err(e) => assert_eq!(e.code(), Some(crate::element::codes::ACCESS_DENIED)),
            Ok(_) => panic!("granted"),
        };
        denied(super::grant(&app, file, false));
        let url = |path: &str| crate::platform::clipboard::file_url(path);
        super::grant_user_files(
            &app.locals,
            &[
                url(file),
                url(desk.join("folder").to_str().unwrap()),
                url(desk.join("missing.txt").to_str().unwrap()),
                "https://example.com/a.txt".into(),
            ],
        );
        for path in [file, real] {
            let grant = super::grant(&app, path, false).unwrap();
            let (dir, relative) = grant.open(true).unwrap();
            assert_eq!(dir.read_to_string(&relative).unwrap(), "pasted");
        }
        // A folder's own listing, nothing in it, nothing beside the file.
        assert!(super::grant(&app, desk.join("folder").to_str().unwrap(), false).is_ok());
        denied(super::grant(
            &app,
            desk.join("folder/inner").to_str().unwrap(),
            false,
        ));
        denied(super::grant(
            &app,
            desk.join("secret.txt").to_str().unwrap(),
            false,
        ));
        denied(super::grant(
            &app,
            desk.join("missing.txt").to_str().unwrap(),
            false,
        ));
        denied(super::grant(&app, &format!("{file}/../secret.txt"), false));
        denied(super::grant(&app, file, true));
        // Another VM's user files are its own.
        denied(super::grant(&sys(None), file, false));
        // A host that narrows the app's files narrows these too.
        let mut host = Capabilities::default();
        host.fs.read = vec!["${dataDir}".into()];
        let narrowed = sys(Some(host.clone()));
        super::grant_user_files(&narrowed.locals, &[url(file)]);
        denied(super::grant(&narrowed, file, false));
        host.fs.read.push(desk.to_str().unwrap().into());
        let wider = sys(Some(host));
        super::grant_user_files(&wider.locals, &[url(file)]);
        assert!(super::grant(&wider, file, false).is_ok());
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A file in a folder the app may search but not list (mode `--x` here;
    /// `/` and most of what is above the app's own folders on a phone; on
    /// macOS, the folder of a screenshot's floating thumbnail, whose
    /// `com.apple.macl` lets no app list it) is read when the user pasted or
    /// dropped it, in a declared root that is that folder, and in one above
    /// it. The folder is still not listed.
    #[cfg(unix)]
    #[test]
    fn a_file_in_an_unlistable_folder_is_read() {
        use std::{io::ErrorKind, os::unix::fs::PermissionsExt, path::Path, sync::Arc};

        use crate::{
            access::{Access, Capabilities, TrustedPaths},
            element::{Quotas, System},
        };
        // Permissions do not hold back root.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let base = std::env::temp_dir().join(format!("nsh-fs-unlistable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let data = base.join("data");
        let shot = base.join("shot");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&shot).unwrap();
        let file = shot.join("Screenshot.png");
        std::fs::write(&file, "picture").unwrap();
        std::fs::set_permissions(&shot, std::fs::Permissions::from_mode(0o111)).unwrap();
        let app = |root: &Path| {
            let mut declared = Capabilities::default();
            declared.fs.read = vec![root.to_str().unwrap().into()];
            System::new(
                Arc::new(Access {
                    declared,
                    granted: None,
                }),
                Some(data.clone()),
                TrustedPaths::default(),
                Quotas::default(),
            )
        };
        let open = |app: &System, path: &Path| {
            let grant = super::grant(app, path.to_str().unwrap(), false).unwrap();
            grant.open(true).unwrap()
        };
        let pasted = app(&data);
        let url = crate::platform::clipboard::file_url(file.to_str().unwrap());
        super::grant_user_files(&pasted.locals, &[url]);
        for app in [pasted, app(&shot), app(&base)] {
            let (dir, relative) = open(&app, &file);
            assert_eq!(dir.metadata(&relative).unwrap().len(), 7);
            assert_eq!(dir.read_to_string(&relative).unwrap(), "picture");
        }
        for root in [&shot, &base] {
            let (dir, relative) = open(&app(root), &shot);
            let listed = dir.read_dir(relative).map(drop);
            assert_eq!(listed.unwrap_err().kind(), ErrorKind::PermissionDenied);
        }
        std::fs::set_permissions(&shot, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_path_is_inside_a_root_by_its_components() {
        use std::path::{Path, PathBuf};
        let root = Path::new(if cfg!(windows) {
            "C:\\data\\app"
        } else {
            "/data/app"
        });
        let file = root.join("notes").join("a.txt");
        assert_eq!(
            super::inside(&file, root),
            Some(PathBuf::from("notes").join("a.txt"))
        );
        assert_eq!(super::inside(root, root), Some(PathBuf::new()));
        let sibling = root.with_file_name("application");
        assert_eq!(super::inside(&sibling, root), None);
        #[cfg(windows)]
        assert!(super::inside(Path::new("c:\\DATA\\App\\x"), root).is_some());
    }

    /// A link to an absolute path still in the root is followed (cap-std
    /// alone refuses it); one leading out of the root is still refused.
    #[cfg(unix)]
    #[test]
    fn absolute_links_within_the_root_are_followed() {
        use std::{io::Read, os::unix::fs::symlink, path::Path};
        let base = std::env::temp_dir().join(format!("nsh-fs-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("real/a.txt"), "in").unwrap();
        std::fs::write(outside.join("a.txt"), "out").unwrap();
        let root = crate::access::canonicalize(&root).unwrap();
        let outside = crate::access::canonicalize(&outside).unwrap();
        symlink(root.join("real"), root.join("dir")).unwrap();
        symlink(root.join("real/a.txt"), root.join("file")).unwrap();
        symlink(&outside, root.join("away")).unwrap();
        let dir = super::confined::open_root(&root).unwrap();
        let read = |path: &str, follow: bool| {
            let relative = super::through_links(&root, Path::new(path), follow)
                .unwrap()
                .0;
            let mut text = String::new();
            super::confined::open_file(&dir, &relative, false)?.read_to_string(&mut text)?;
            std::io::Result::Ok(text)
        };
        // cap-std alone refuses both.
        assert!(super::confined::open_file(&dir, Path::new("dir/a.txt"), false).is_err());
        assert_eq!(read("dir/a.txt", true).unwrap(), "in");
        assert_eq!(read("file", true).unwrap(), "in");
        assert!(read("away/a.txt", true).is_err());
        // An operation on the link itself keeps its last component.
        assert_eq!(
            super::through_links(&root, Path::new("dir/file"), false)
                .unwrap()
                .0,
            Path::new("real/file")
        );
        assert_eq!(
            super::through_links(&root, Path::new("file"), false)
                .unwrap()
                .0,
            Path::new("file")
        );
        // A path that does not exist yet (a write) resolves its ancestors.
        assert_eq!(
            super::through_links(&root, Path::new("dir/new.txt"), true)
                .unwrap()
                .0,
            Path::new("real/new.txt")
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// `System::readable_file`, a module's check of a file the app hands
    /// it: a file in a granted root by its path or its placeholder, a
    /// pasted one at its exact path; refused outside the roots, through a
    /// link out of its root, `EISDIR` for a folder, and `ENOENT` for a
    /// missing one.
    #[cfg(unix)]
    #[test]
    fn modules_read_the_files_fs_promises_reads() {
        use std::{os::unix::fs::symlink, sync::Arc};

        use crate::{
            access::{Access, Capabilities, TrustedPaths},
            element::{JsError, Quotas, System, codes},
        };
        let base = std::env::temp_dir().join(format!("nsh-fs-readable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let data = base.join("data");
        let outside = base.join("outside");
        std::fs::create_dir_all(data.join("docs")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(data.join("docs/report.pdf"), "report").unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        std::fs::write(outside.join("pasted.txt"), "pasted").unwrap();
        symlink(outside.join("secret.txt"), data.join("away.txt")).unwrap();
        let data = crate::access::canonicalize(&data).unwrap();
        let outside = crate::access::canonicalize(&outside).unwrap();
        let mut declared = Capabilities::default();
        declared.fs.read = vec!["${dataDir}".into()];
        let sys = System::new(
            Arc::new(Access {
                declared,
                granted: None,
            }),
            Some(data.clone()),
            TrustedPaths::default(),
            Quotas::default(),
        );
        let report = data.join("docs/report.pdf");
        assert_eq!(sys.readable_file(report.to_str().unwrap()).unwrap(), report);
        assert_eq!(
            sys.readable_file("${dataDir}/docs/report.pdf").unwrap(),
            report
        );
        let code =
            |r: Result<std::path::PathBuf, JsError>| r.unwrap_err().code().map(str::to_owned);
        let secret = outside.join("secret.txt");
        assert_eq!(
            code(sys.readable_file(secret.to_str().unwrap())).as_deref(),
            Some(codes::ACCESS_DENIED)
        );
        assert_eq!(
            code(sys.readable_file("${dataDir}/away.txt")).as_deref(),
            Some(codes::ACCESS_DENIED)
        );
        assert_eq!(
            code(sys.readable_file("${dataDir}/missing.pdf")).as_deref(),
            Some("ENOENT")
        );
        assert_eq!(
            code(sys.readable_file("${dataDir}/docs")).as_deref(),
            Some("EISDIR")
        );
        let pasted = outside.join("pasted.txt");
        let pasted = pasted.to_str().unwrap();
        assert!(sys.readable_file(pasted).is_err());
        super::grant_user_files(&sys.locals, &[crate::platform::clipboard::file_url(pasted)]);
        assert_eq!(sys.readable_file(pasted).unwrap().to_str(), Some(pasted));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn virtual_reads_hold_budget_and_preserve_host_error_fields() {
        use std::{future::Future, pin::Pin, sync::Arc};

        use crate::{
            element::{JsError, System},
            filesystem::*,
        };
        struct Fake;
        impl FileSystem for Fake {
            fn execute(
                &self,
                request: FileRequest,
            ) -> Pin<Box<dyn Future<Output = Result<FileResponse, JsError>>>> {
                Box::pin(async move {
                    assert_eq!(request.path, "note.txt");
                    match request.operation {
                        FileOperation::Read { max_bytes } => {
                            assert_eq!(max_bytes, super::MAX_READ);
                            Ok(FileResponse::Bytes(b"hello".to_vec()))
                        }
                        _ => Err(JsError::Error("missing".into()).with_code("ENOENT")),
                    }
                })
            }
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let make = || super::VirtualGrant {
                filesystem: Arc::new(Fake),
                relative: "note.txt".into(),
                path: "${dataDir}/note.txt".into(),
            };
            let sys = System::default();
            let quotas = &sys.quotas;
            let value = make().read(&sys, true).await.unwrap();
            assert!(matches!(&value.value, super::FileData::Text(text) if text == "hello"));
            assert_eq!(quotas.held(super::IN_FLIGHT), 5);
            drop(value);
            assert_eq!(quotas.held(super::IN_FLIGHT), 0);
            let held = quotas
                .reserve(super::IN_FLIGHT, 1, super::MAX_IN_FLIGHT)
                .unwrap();
            assert!(make().read(&sys, false).await.is_err());
            drop(held);
            let error = make().stat(false).await.unwrap_err();
            assert_eq!(error.code(), Some("ENOENT"));
            let JsError::Fields(error) = error else {
                panic!("structured error")
            };
            assert_eq!(
                error.field("path").and_then(|v| v.as_str()),
                Some("${dataDir}/note.txt")
            );
            assert_eq!(
                error.field("syscall").and_then(|v| v.as_str()),
                Some("stat")
            );
        });
    }

    /// The web gathers a stream's chunks for as long as the download runs:
    /// reads, which take the whole budget of file data each, go on beside it.
    #[test]
    fn a_gathered_stream_leaves_the_budget_to_reads() {
        use std::{cell::Cell, future::Future, pin::Pin, rc::Rc, sync::Arc};

        use serde_json::json;

        use crate::{
            element::{
                Callback, CallbackHandle, JsCall, JsError, JsIn, Quotas, json_host::JsonHost,
            },
            filesystem::*,
        };
        #[derive(Default)]
        struct Fake(std::sync::Mutex<Vec<Vec<u8>>>);
        impl FileSystem for Fake {
            fn execute(
                &self,
                request: FileRequest,
            ) -> Pin<Box<dyn Future<Output = Result<FileResponse, JsError>>>> {
                let response = match request.operation {
                    FileOperation::Write(bytes) => {
                        self.0.lock().unwrap().push(bytes);
                        FileResponse::Unit
                    }
                    _ => FileResponse::Bytes(b"hello".to_vec()),
                };
                Box::pin(async move { Ok(response) })
            }
        }
        /// Two chunks, then the end; what is held when each is asked for.
        struct Source {
            quotas: Rc<Quotas>,
            asked: Cell<usize>,
        }
        impl CallbackHandle for Source {
            fn call_now(&self, _: JsCall) {
                unreachable!("chunks are asked for from a task");
            }
            fn post(&self, call: JsCall) {
                let asked = self.asked.replace(self.asked.get() + 1);
                assert_eq!(self.quotas.held(super::GATHERED), 2 * asked);
                drop(
                    self.quotas
                        .reserve(super::IN_FLIGHT, super::MAX_READ, super::MAX_IN_FLIGHT)
                        .expect("a read beside the stream"),
                );
                let host = JsonHost::default();
                let raw = host.value(match asked {
                    0 => json!({ "done": false, "value": "ab" }),
                    1 => json!({ "done": false, "value": "cd" }),
                    _ => json!({ "done": true }),
                });
                call.reply(Ok(JsIn::new(&host, raw)));
            }
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let files = Arc::new(Fake::default());
            let quotas = Rc::new(Quotas::default());
            let make = || super::VirtualGrant {
                filesystem: files.clone(),
                relative: "note.txt".into(),
                path: "${dataDir}/note.txt".into(),
            };
            let chunks = || {
                super::Chunks(Callback::from_handle(Rc::new(Source {
                    quotas: quotas.clone(),
                    asked: Cell::new(0),
                })))
            };
            make().write_chunks(&chunks(), &quotas).await.unwrap();
            assert_eq!(*files.0.lock().unwrap(), [b"".to_vec(), b"abcd".to_vec()]);
            assert_eq!(quotas.held(super::GATHERED), 0);
        });
    }

    // It models the web's rooted data directory (`/app-data/...`), absolute on
    // wasm32 but not on Windows, where `virtual_relative` never runs.
    #[test]
    #[cfg(not(windows))]
    fn virtual_paths_intersect_grants_and_remain_app_private() {
        use std::{path::PathBuf, sync::Arc};

        use crate::{
            access::{Access, Capabilities},
            element::System,
        };
        let mut declared = Capabilities::all();
        declared.fs.read = vec!["${dataDir}".into()];
        declared.fs.write = vec!["${dataDir}/notes".into()];
        let mut sys = System::new(
            Arc::new(Access {
                declared,
                granted: None,
            }),
            Some(PathBuf::from("/app-data/gallery")),
            Default::default(),
            Default::default(),
        );
        let check = |sys: &System, path, write| super::virtual_relative(sys, path, write).unwrap();
        assert_eq!(
            check(&sys, "notes/a.txt", false).as_deref(),
            Some("notes/a.txt")
        );
        assert_eq!(check(&sys, "a.txt", true).as_deref(), Some("notes/a.txt"));
        assert_eq!(
            check(&sys, "/app-data/gallery/notes/a.txt", true).as_deref(),
            Some("notes/a.txt")
        );
        assert_eq!(
            check(&sys, "${dataDir}/notes/a.txt", true).as_deref(),
            Some("notes/a.txt")
        );
        assert_eq!(check(&sys, "../other/a.txt", false), None);
        assert_eq!(check(&sys, "/app-data/gallery-other/a.txt", false), None);
        assert_eq!(check(&sys, "${dataDir}/outside/a.txt", true), None);
        // `..` after a placeholder resolves as in any path: outside every
        // root it is refused as such (`ERR_ACCESS_DENIED`), inside one it
        // is that path.
        assert_eq!(check(&sys, "${dataDir}/notes/../../secret", true), None);
        assert_eq!(
            check(&sys, "${dataDir}/notes/../notes/a.txt", true).as_deref(),
            Some("notes/a.txt")
        );
        assert!(super::virtual_relative(&sys, "${dataDir}x/a.txt", false).is_err());
        assert_eq!(
            super::virtual_relative(&sys, "bad\0name", false)
                .unwrap_err()
                .code(),
            Some("EINVAL")
        );
        let mut host = Capabilities::all();
        host.fs.read = vec!["${dataDir}/notes/allowed".into()];
        Arc::make_mut(&mut sys.access).granted = Some(host);
        assert_eq!(check(&sys, "notes/blocked.txt", false), None);
        assert_eq!(
            check(&sys, "notes/allowed/a.txt", false).as_deref(),
            Some("notes/allowed/a.txt")
        );
        Arc::make_mut(&mut sys.access).declared.fs.read = vec!["/".into()];
        assert_eq!(check(&sys, "/outside", false), None);
        Arc::make_mut(&mut sys.access).declared.fs.read.clear();
        assert_eq!(check(&sys, "notes/allowed/a.txt", false), None);
    }

    use crate::element::{Registry, declarations};

    /// On nshs a file past 64 MiB stays an error, with the same `code`.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn nshs_has_no_bytes_that_are_read_as_they_are_used() {
        use crate::{
            element::EngineContext,
            runtime::{JsEngine, RuntimeInfo},
        };
        let on = |engine| {
            let info = RuntimeInfo::js(engine, None);
            let _entered = EngineContext::default().with(info).enter();
            super::reads_as_used()
        };
        assert!(on(JsEngine::QuickJs));
        assert!(!on(JsEngine::Nshs));
    }

    #[test]
    fn the_declarations_keep_node_s_overloads_and_shapes() {
        let mut registry = Registry::runtime("fs/promises");
        registry.module::<super::Fs>();
        let d = declarations(&registry, &[]);
        for line in [
            "export declare function readFile(path: string): Promise<Uint8Array>;",
            r#"export declare function readFile(path: string, encoding: "utf8" | { encoding: "utf8" }): Promise<string>;"#,
            "export declare function writeFile(path: string, data: string | Uint8Array | AsyncIterable<string | Uint8Array>): Promise<void>;",
            "export declare function readdir(path: string, options: { withFileTypes: true }): Promise<Dirent[]>;",
            "export declare function readdir(path: string, options?: ReaddirOptions | null): Promise<(string)[]>;",
            "export declare function mkdir(path: string, options?: MakeDirectoryOptions | null): Promise<void>;",
            "export declare function rename(from: string, to: string): Promise<void>;",
            "export declare function exists(path: string): Promise<boolean>;",
            "export declare function lstat(path: string): Promise<Stats>;",
            "export interface Stats {",
            "  readonly mtime: Date;",
            "  readonly mtimeMs: number;",
            "  isSymbolicLink(): boolean;",
            "export interface Dirent {",
            "  readonly name: string;",
            "export default defaultExport;",
        ] {
            assert!(d.contains(line), "{line}\n{d}");
        }
        assert!(!d.contains("declare class"), "{d}");
    }

    /// Run-scoped user drops, picked paths/folders and save destinations
    /// mirror into bound `MediaFiles` (and standalone `System` fallback
    /// `Image.getSize` / `prefetch` checks), respect host narrowing, and
    /// clear when `Locals` drops or closes.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn user_grants_allow_media_and_clear_on_locals_drop() {
        use std::{path::Path, sync::Arc};

        use crate::{
            access::{Access, Capabilities, MediaFiles, TrustedPaths},
            element::{Quotas, System, codes},
        };

        let base = std::env::temp_dir().join(format!("nsh-fs-user-media-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("picked/sub")).unwrap();
        std::fs::create_dir_all(base.join("save")).unwrap();
        let base = crate::access::canonicalize(&base).unwrap();
        let dropped = base.join("dropped.png");
        let secret = base.join("secret.png");
        let picked = base.join("picked");
        let picked_a = picked.join("a.png");
        let picked_sub = picked.join("sub/b.png");
        let save_out = base.join("save/out.png");
        std::fs::write(&dropped, b"dropped").unwrap();
        std::fs::write(&secret, b"secret").unwrap();
        std::fs::write(&picked_a, b"picked-a").unwrap();
        std::fs::write(&picked_sub, b"picked-b").unwrap();

        let declared = Capabilities::from_json(&serde_json::json!({
            "network": { "hosts": ["api.example.com"] }
        }))
        .unwrap();
        let access = Arc::new(Access {
            declared: declared.clone(),
            granted: None,
        });
        let url_of = |p: &Path| crate::platform::clipboard::file_url(p.to_str().unwrap());
        let denied = |res: Result<(), crate::element::JsError>| {
            assert_eq!(res.unwrap_err().code(), Some(codes::ACCESS_DENIED));
        };

        // 1. Bound `Arc<MediaFiles>` (engine path): mirrors grants and clears on Locals drop.
        let media = Arc::new(MediaFiles::new(
            &access,
            None,
            &TrustedPaths::default(),
            true,
        ));
        {
            let sys = System::new(
                access.clone(),
                None,
                TrustedPaths::default(),
                Quotas::default(),
            );
            super::bind_media_files(&sys.locals, media.clone());
            denied(crate::runtime::image::granted(&sys, &url_of(&dropped)));
            assert_eq!(
                access.media_url(&url_of(&dropped), None, Some(&media)),
                None
            );

            super::grant_user_files(&sys.locals, &[url_of(&dropped)]);
            assert!(crate::runtime::image::granted(&sys, &url_of(&dropped)).is_ok());
            assert!(
                access
                    .media_url(&url_of(&dropped), None, Some(&media))
                    .is_some()
            );
            denied(crate::runtime::image::granted(&sys, &url_of(&secret)));

            super::grant_picked_paths(&sys.locals, std::slice::from_ref(&picked));
            assert!(crate::runtime::image::granted(&sys, &url_of(&picked_a)).is_ok());
            assert!(
                access
                    .media_url(&url_of(&picked_a), None, Some(&media))
                    .is_some()
            );

            super::grant_save_path(&sys.locals, &save_out);
            assert!(crate::runtime::image::granted(&sys, &url_of(&save_out)).is_ok());
            assert!(
                access
                    .media_url(&url_of(&save_out), None, Some(&media))
                    .is_some()
            );
        }
        // Dropping `sys` (and its `Locals`) clears user grants from the shared `MediaFiles`.
        for p in [&dropped, &picked_a, &save_out] {
            assert_eq!(access.media_url(&url_of(p), None, Some(&media)), None);
        }

        // Explicit `close_all()` (VM teardown) also clears immediately.
        let sys = System::new(
            access.clone(),
            None,
            TrustedPaths::default(),
            Quotas::default(),
        );
        super::bind_media_files(&sys.locals, media.clone());
        super::grant_user_files(&sys.locals, &[url_of(&dropped)]);
        assert!(
            access
                .media_url(&url_of(&dropped), None, Some(&media))
                .is_some()
        );
        sys.locals.close_all();
        assert_eq!(
            access.media_url(&url_of(&dropped), None, Some(&media)),
            None
        );

        // 2. Standalone `System` without `bind_media_files`: works whether
        //    grants happen before or after the first `image::granted` check.
        let pre = System::new(
            access.clone(),
            None,
            TrustedPaths::default(),
            Quotas::default(),
        );
        super::grant_user_files(&pre.locals, &[url_of(&dropped)]);
        super::grant_picked_paths(&pre.locals, std::slice::from_ref(&picked));
        super::grant_save_path(&pre.locals, &save_out);
        for p in [&dropped, &picked_a, &save_out] {
            assert!(crate::runtime::image::granted(&pre, &url_of(p)).is_ok());
        }
        denied(crate::runtime::image::granted(&pre, &url_of(&secret)));

        let post = System::new(
            access.clone(),
            None,
            TrustedPaths::default(),
            Quotas::default(),
        );
        denied(crate::runtime::image::granted(&post, &url_of(&dropped)));
        super::grant_user_files(&post.locals, &[url_of(&dropped)]);
        assert!(crate::runtime::image::granted(&post, &url_of(&dropped)).is_ok());

        // 3. Host grant narrowing applies to `Image.getSize` / `prefetch`.
        let narrowed = Arc::new(Access {
            declared,
            granted: Some(
                Capabilities::from_json(&serde_json::json!({
                    "fs": { "read": [picked.join("sub").to_str().unwrap()] }
                }))
                .unwrap(),
            ),
        });
        let narrowed_sys = System::new(narrowed, None, TrustedPaths::default(), Quotas::default());
        super::grant_user_files(&narrowed_sys.locals, &[url_of(&dropped)]);
        super::grant_picked_paths(&narrowed_sys.locals, std::slice::from_ref(&picked));
        denied(crate::runtime::image::granted(
            &narrowed_sys,
            &url_of(&dropped),
        ));
        denied(crate::runtime::image::granted(
            &narrowed_sys,
            &url_of(&picked_a),
        ));
        assert!(crate::runtime::image::granted(&narrowed_sys, &url_of(&picked_sub)).is_ok());

        let _ = std::fs::remove_dir_all(&base);
    }
}
