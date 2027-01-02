//! Libraries built from a Rust nshm on its author's machine, which an app
//! links or loads without Rust.
//!
//! The library holds the nshm and its own copy of `nsh-core`, whatever
//! release that is, so nothing of Rust crosses between it and the app: each
//! gives the other a table of C functions ([`Library`], [`App`]). A call
//! reads its arguments and makes its result in the app's JS engine, by asking
//! the app ([`LibraryHost`]): each conversion does what it does in an app
//! built from source, and nothing is copied between the two that is not
//! copied there. A later release of nsh reads the libraries of the earlier
//! ones: a change to the tables or the encoding takes a new [`ABI`], and the
//! old ones stay readable.
//!
//! What works is a function that takes and returns data. The library's
//! `nsh-core` has no running app, so components, classes, signals, callbacks
//! and a [`super::ModuleCx`] cannot cross: [`source_only`] names them, and
//! `nsh` refuses to make the library. A function that asks for the app in
//! its body (a dialog, the clipboard) fails when it is called, saying why;
//! the app's directories and its log reach it through [`App`], and `async`
//! functions run in a tokio runtime of the library's own.
//!
//! For nsh's tools and generated code; all of it may change.

use std::{
    backtrace::{Backtrace, BacktraceStatus},
    cell::Cell,
    ffi::c_void,
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    pin::Pin,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock},
    task::{Context, Poll, Wake, Waker},
    time::Duration,
};

use super::{
    CallbackHandle, ClassInstance, Constant, ConstantValue, EngineContext, ErrorClass, ErrorFields,
    FunctionCall, FunctionKind, FunctionSpec, JsClass, JsHost, JsKind, JsOwned, JsRaw,
    ModuleFuture, ModuleSpec, PropError, Registry, SetCrate, TaskStart, Thrown, ToJs,
    panic_message,
};
use serde_json::json;

use crate::{JsonValue, NodeId, app_dirs::AppDirs, time::Instant};

/// The version of the table and the encoding this nsh-core makes, and the
/// latest it reads.
pub const ABI: u32 = 1;

/// The first version this nsh-core still reads.
pub const OLDEST: u32 = 1;

/// Encoded data nested deeper than this is not read: more than a host gives
/// as JSON.
const MAX_DEPTH: usize = 256;

// --- The table ------------------------------------------------------------------

/// Bytes one side allocated, which its `free` takes back.
#[repr(C)]
pub struct Buffer {
    ptr: *mut u8,
    len: usize,
    capacity: usize,
}

impl Buffer {
    const EMPTY: Buffer = Buffer {
        ptr: std::ptr::null_mut(),
        len: 0,
        capacity: 0,
    };

    fn of(bytes: Vec<u8>) -> Buffer {
        let mut bytes = std::mem::ManuallyDrop::new(bytes);
        Buffer {
            ptr: bytes.as_mut_ptr(),
            len: bytes.len(),
            capacity: bytes.capacity(),
        }
    }

    /// # Safety
    ///
    /// Nobody freed it.
    unsafe fn as_slice(&self) -> &[u8] {
        if self.ptr.is_null() {
            return &[];
        }
        // SAFETY: the parts of a vector, which the caller says is still one.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

/// What a call, a poll or a task's `give` answers: [`VALUE`] with one of the
/// host's (a poll: with none, as the task keeps it until `give`), [`ERROR`]
/// with a buffer, [`TASK`] with a task, [`PENDING`] with none of them.
#[repr(C)]
pub struct Answer {
    kind: u32,
    value: JsRaw,
    buffer: Buffer,
    task: *mut c_void,
}

/// The call's value.
const VALUE: u32 = 0;
/// What it throws.
const ERROR: u32 = 1;
/// A task to poll: its arguments were converted.
const TASK: u32 = 2;
/// The task waits: it wakes the [`Waking`] it was polled with.
const PENDING: u32 = 3;

impl Answer {
    const PENDING: Answer = Answer {
        kind: PENDING,
        value: JsRaw([0; 2]),
        buffer: Buffer::EMPTY,
        task: std::ptr::null_mut(),
    };

    fn value(value: JsRaw) -> Answer {
        Answer {
            kind: VALUE,
            value,
            ..Answer::PENDING
        }
    }

    fn thrown(thrown: &Thrown) -> Answer {
        Answer {
            kind: ERROR,
            buffer: Buffer::of(encode(&json_of_thrown(thrown))),
            ..Answer::PENDING
        }
    }
}

/// The app's waker, handed to the library with each poll: `wake` may run on
/// any thread and any number of times until the one `drop`.
#[repr(C)]
pub struct Waking {
    data: *const c_void,
    wake: extern "C" fn(*const c_void),
    drop: extern "C" fn(*const c_void),
}

/// What a call asks the app while it runs ([`App::ask`]): about a value of
/// its host, or about the app. The numbers stay. One the app does not know is
/// an error, which the call throws: a library that can do without the answer
/// looks at [`App`]'s version first.
#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u32)]
enum Question {
    /// Argument `len` of the call, borrowed: a value.
    Arg,
    /// The value's place in [`KINDS`].
    Kind,
    Bool,
    Number,
    /// Given to the [`Taking`] `with` points at, as the next two: the library
    /// copies it where it belongs, and the app may lend what it has.
    String,
    Bytes,
    /// The bytes of any buffer.
    Buffer,
    Date,
    /// The length of an array.
    Len,
    /// Item `len` of an array, owned: a value.
    Index,
    /// The field named by the text, owned: a value.
    Field,
    /// The names of the fields: an encoded array.
    Keys,
    /// As `JSON.stringify` sees it: encoded.
    Json,
    /// The text errors show for it.
    Describe,
    /// Its place in [`CLASSES`], or nothing; of a view also the name.
    Class,
    /// Whether it is the value `with`.
    Same,
    /// What it yields, owned: a [`list`] of values.
    Iterate,
    /// What its method named by the text returns, owned, called with the
    /// values `with` points at: a value.
    Invoke,
    /// Lets an owned value go.
    Free,
    /// Each makes a value, owned.
    Undefined,
    Null,
    /// Of `len`.
    NewBool,
    /// Of the bits in `with`, as the next.
    NewNumber,
    NewDate,
    /// Of the text.
    NewString,
    NewBytes,
    /// Of the values `with` points at, which it takes.
    NewArray,
    NewObject,
    /// Sets the value's field named by the text to `with`, which it takes.
    SetField,
    /// The app's directories as [`AppDirs`] has them, and its log file:
    /// paths, or nothing. Of the calling thread's engine, and no value's.
    DataDir,
    CacheDir,
    LogFile,
    /// The nanoseconds a manual clock of the calling thread's engine moved (a
    /// test's), as the integer `value` starts with, and its milliseconds since
    /// the Unix epoch; nothing on the system's.
    ClockElapsed,
    ClockUnix,
}

const QUESTIONS: [Question; 34] = [
    Question::Arg,
    Question::Kind,
    Question::Bool,
    Question::Number,
    Question::String,
    Question::Bytes,
    Question::Buffer,
    Question::Date,
    Question::Len,
    Question::Index,
    Question::Field,
    Question::Keys,
    Question::Json,
    Question::Describe,
    Question::Class,
    Question::Same,
    Question::Iterate,
    Question::Invoke,
    Question::Free,
    Question::Undefined,
    Question::Null,
    Question::NewBool,
    Question::NewNumber,
    Question::NewDate,
    Question::NewString,
    Question::NewBytes,
    Question::NewArray,
    Question::NewObject,
    Question::SetField,
    Question::DataDir,
    Question::CacheDir,
    Question::LogFile,
    Question::ClockElapsed,
    Question::ClockUnix,
];

/// Takes the bytes of a string (UTF-8) or a buffer, which the app lends for
/// this call of `take`.
#[repr(C)]
struct Taking {
    take: extern "C" fn(taking: *mut Taking, ptr: *const u8, len: usize),
    taken: Vec<u8>,
}

/// How [`Question::Kind`] says a kind: one a library does not know is
/// [`JsKind::Other`] to it.
const KINDS: [JsKind; 9] = [
    JsKind::Undefined,
    JsKind::Null,
    JsKind::Bool,
    JsKind::Number,
    JsKind::String,
    JsKind::Array,
    JsKind::Function,
    JsKind::Object,
    JsKind::Other,
];

/// Places in [`KINDS`].
const BOOL: u32 = 2;
const NUMBER: u32 = 3;
const STRING: u32 = 4;

/// Whether this app's host holds a value of no reference (a number, `null`)
/// that it gave, and so wants it back: the browser's does.
const HOLDS_ALL: bool = cfg!(target_arch = "wasm32");

fn place_of(kind: JsKind) -> u32 {
    let other = KINDS.len() - 1;
    KINDS.iter().position(|k| *k == kind).unwrap_or(other) as u32
}

/// How [`Question::Class`] says a class, as [`KINDS`]: one a library does not
/// know is an object to it.
const CLASSES: [JsClass; 9] = [
    JsClass::Object,
    JsClass::Array,
    JsClass::Function,
    JsClass::Date,
    JsClass::RegExp,
    JsClass::Map,
    JsClass::Set,
    JsClass::Error,
    JsClass::ArrayBuffer,
];

/// How [`Question::Class`] says a view, whose name the buffer has.
const VIEW: u32 = u32::MAX;

/// Where a question or an answer has no value.
const NO_VALUE: JsRaw = JsRaw([0; 2]);

/// A value with what the app says of it, which spares the questions about it.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Known {
    value: JsRaw,
    /// What a number is, and a boolean.
    number: f64,
    /// Its place in [`KINDS`].
    what: u32,
    /// 1 when there is nothing to free, so that letting it go takes no
    /// question.
    light: u32,
}

impl Known {
    const NOTHING: Known = Known {
        value: NO_VALUE,
        number: 0.0,
        what: 0,
        light: 0,
    };

    /// Of the many values a large argument has most are numbers, which the
    /// first question to the host tells.
    #[inline]
    fn of(host: &dyn JsHost, value: JsRaw) -> Known {
        if let Some(number) = host.number(value) {
            return Known {
                value,
                number,
                what: NUMBER,
                light: u32::from(!HOLDS_ALL),
            };
        }
        let kind = host.kind(value);
        let what = place_of(kind);
        let number = match kind {
            JsKind::Bool => f64::from(host.bool(value).unwrap_or_default()),
            _ => 0.0,
        };
        Known {
            value,
            number,
            what,
            light: u32::from(what < STRING && !HOLDS_ALL),
        }
    }
}

/// What the app writes for a [`Question`] it answers with [`VALUE`]: what the
/// question says (a boolean is a number, a text or a path the bytes), and the
/// rest as it was. For [`ERROR`] the buffer is its text, for [`NOTHING`] there
/// is none of it. It never grows: the library has the room for it, of an
/// earlier release's size. What is new to tell comes with a new question.
#[repr(C)]
pub struct Told {
    /// All of it for a value that was read; else the part the question says.
    known: Known,
    buffer: Buffer,
}

/// The value is none of what was asked for.
const NOTHING: u32 = 4;

impl Told {
    const EMPTY: Told = Told {
        known: Known::NOTHING,
        buffer: Buffer::EMPTY,
    };
}

/// What the app gives the entry of a library, for as long as the process
/// runs. Its first two fields stay as they are in every version, and a later
/// one only adds to the end, so a library finds what it was made with.
#[repr(C)]
pub struct App {
    /// The latest version this nsh knows.
    abi: u32,
    /// The size of the table, in bytes.
    size: u32,
    /// Answers [`Question`] `question` in `told`, and says how: about `value`
    /// of `host`, the one of the call that asks (null for a question about the
    /// app). `with`, `text` and `len` are the question's.
    ask: extern "C" fn(
        host: *const c_void,
        question: u32,
        value: JsRaw,
        with: JsRaw,
        text: *const u8,
        len: usize,
        told: *mut Told,
    ) -> u32,
    /// Frees the buffer of an answer.
    free: extern "C" fn(buffer: Buffer),
    /// Logs a line at `level` (1 an error, 5 a trace), from any thread. At 0
    /// it is a panic, which no filter drops: for the app's log file, as the
    /// library has printed it.
    log: extern "C" fn(
        level: u32,
        target: *const u8,
        target_len: usize,
        text: *const u8,
        len: usize,
    ),
}

/// What the entry of a library returns, for as long as the process runs.
///
/// The first two fields stay as they are in every version; what follows
/// them is `abi`'s.
#[repr(C)]
pub struct Library {
    /// The version of the rest of the table and of the encoding.
    abi: u32,
    /// The size of the table, in bytes.
    size: u32,
    /// The nshm: its module's specifier, crate and functions, encoded.
    describe: extern "C" fn() -> Buffer,
    /// Calls function `function` (its place in the description), which asks
    /// `host` for its arguments and its result until it returns. `args` are
    /// the first `given` arguments, borrowed: it asks for the others. `log` is
    /// the most detailed level the app logs (0: none).
    call: extern "C" fn(
        function: u32,
        host: *const c_void,
        args: *const Known,
        given: usize,
        log: u32,
    ) -> Answer,
    /// Polls a task; one that answered is dropped all the same.
    poll: extern "C" fn(task: *mut c_void, waking: Waking, log: u32) -> Answer,
    /// Makes the value of a task whose poll answered with one, in `host`:
    /// once, when JS receives it.
    give: extern "C" fn(task: *mut c_void, host: *const c_void, log: u32) -> Answer,
    /// Drops a task, finished or not.
    drop_task: extern "C" fn(task: *mut c_void),
    /// Frees a buffer of an answer or the description.
    free: extern "C" fn(buffer: Buffer),
}

/// The C function a library exports.
pub type Entry = unsafe extern "C" fn(app: *const App) -> *const Library;

// --- Data ------------------------------------------------------------------------

/// JSON as it crosses between the two: what an argument is as JSON, the
/// description, an error. Encoded as a tag byte, then: a number as 8 bytes, a
/// string as its length (4 bytes) and itself, an array as its length and its
/// items, an object as its length and its keys, each before its value. All
/// little-endian.
#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn len(&mut self, len: usize) {
        // Nothing JS holds is longer: its strings and arrays end before.
        let len = u32::try_from(len).expect("a value of less than 4 GB");
        self.0.extend_from_slice(&len.to_le_bytes());
    }

    fn text(&mut self, text: &str) {
        self.len(text.len());
        self.0.extend_from_slice(text.as_bytes());
    }

    fn json(&mut self, json: &JsonValue) {
        match json {
            JsonValue::Null => self.0.push(0),
            JsonValue::Bool(b) => self.0.push(1 + u8::from(*b)),
            JsonValue::Number(n) => {
                self.0.push(3);
                let n = n.as_f64().unwrap_or(f64::NAN);
                self.0.extend_from_slice(&n.to_le_bytes());
            }
            JsonValue::String(s) => {
                self.0.push(4);
                self.text(s);
            }
            JsonValue::Array(items) => {
                self.0.push(5);
                self.len(items.len());
                for item in items {
                    self.json(item);
                }
            }
            JsonValue::Object(fields) => {
                self.0.push(6);
                self.len(fields.len());
                for (key, value) in fields {
                    self.text(key);
                    self.json(value);
                }
            }
        }
    }
}

fn encode(json: &JsonValue) -> Vec<u8> {
    let mut out = Writer::default();
    out.json(json);
    out.0
}

/// Reads what a [`Writer`] wrote, refusing anything else: the bytes come
/// from another build.
struct Reader<'a>(&'a [u8]);

fn malformed() -> PropError {
    PropError("a prebuilt library answered with bytes this nsh does not read".to_owned())
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], PropError> {
        let (taken, rest) = self.0.split_at_checked(len).ok_or_else(malformed)?;
        self.0 = rest;
        Ok(taken)
    }

    fn len(&mut self) -> Result<usize, PropError> {
        let bytes = self.take(4)?.try_into().map_err(|_| malformed())?;
        Ok(u32::from_le_bytes(bytes) as usize)
    }

    fn text(&mut self) -> Result<String, PropError> {
        let len = self.len()?;
        let text = std::str::from_utf8(self.take(len)?).map_err(|_| malformed())?;
        Ok(text.to_owned())
    }

    /// How many items follow: each takes a byte at least, so a length past
    /// the bytes left allocates nothing.
    fn count(&mut self) -> Result<usize, PropError> {
        let len = self.len()?;
        if len > self.0.len() {
            return Err(malformed());
        }
        Ok(len)
    }

    fn json(&mut self, depth: usize) -> Result<JsonValue, PropError> {
        if depth > MAX_DEPTH {
            return Err(malformed());
        }
        Ok(match self.take(1)?[0] {
            0 => JsonValue::Null,
            1 => JsonValue::Bool(false),
            2 => JsonValue::Bool(true),
            3 => {
                let bytes = self.take(8)?.try_into().map_err(|_| malformed())?;
                // As the app's host reads one.
                match f64::from_le_bytes(bytes) {
                    n if n.fract() == 0.0 && n.abs() < 9.0e15 => JsonValue::from(n as i64),
                    n => serde_json::Number::from_f64(n).map_or(JsonValue::Null, JsonValue::Number),
                }
            }
            4 => JsonValue::String(self.text()?),
            5 => {
                let len = self.count()?;
                let items = (0..len).map(|_| self.json(depth + 1));
                JsonValue::Array(items.collect::<Result<_, _>>()?)
            }
            6 => {
                let len = self.count()?;
                // One by one: collecting them sorts them first.
                let mut fields = serde_json::Map::new();
                for _ in 0..len {
                    fields.insert(self.text()?, self.json(depth + 1)?);
                }
                JsonValue::Object(fields)
            }
            _ => return Err(malformed()),
        })
    }
}

fn decode(bytes: &[u8]) -> Result<JsonValue, PropError> {
    let mut reader = Reader(bytes);
    let json = reader.json(0)?;
    reader.0.is_empty().then_some(json).ok_or_else(malformed)
}

/// What a call throws, as it crosses.
fn json_of_thrown(thrown: &Thrown) -> JsonValue {
    let (class, fields): (_, &[_]) = match thrown {
        Thrown::Type(_) => (ErrorClass::Type, &[]),
        Thrown::Range(_) => (ErrorClass::Range, &[]),
        Thrown::Error(_) => (ErrorClass::Error, &[]),
        Thrown::Fields(error) => (error.class, &error.fields),
    };
    let class = match class {
        ErrorClass::Type => "TypeError",
        ErrorClass::Range => "RangeError",
        ErrorClass::Error => "Error",
    };
    let fields = fields.iter();
    let fields = fields.map(|(key, value)| ((*key).to_owned(), value.clone()));
    json!({
        "class": class,
        "message": thrown.message(),
        "fields": JsonValue::Object(fields.collect()),
    })
}

fn thrown_of(json: &JsonValue) -> Thrown {
    let message = str_of(json, "message").to_owned();
    let class = match str_of(json, "class") {
        "TypeError" => ErrorClass::Type,
        "RangeError" => ErrorClass::Range,
        _ => ErrorClass::Error,
    };
    match &json["fields"] {
        JsonValue::Object(fields) if !fields.is_empty() => Thrown::Fields(Box::new(ErrorFields {
            class,
            message,
            fields: fields
                .iter()
                .map(|(key, value)| (name(key), value.clone()))
                .collect(),
        })),
        _ => match class {
            ErrorClass::Type => Thrown::Type(message),
            ErrorClass::Range => Thrown::Range(message),
            ErrorClass::Error => Thrown::Error(message),
        },
    }
}

fn str_of<'a>(json: &'a JsonValue, key: &str) -> &'a str {
    json[key].as_str().unwrap_or_default()
}

/// `text` for as long as the process runs, kept once: the names a library
/// uses, which specs and errors hold as constants.
fn name(text: &str) -> &'static str {
    static NAMES: Mutex<std::collections::BTreeSet<&'static str>> =
        Mutex::new(std::collections::BTreeSet::new());
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(name) = names.get(text) {
        return name;
    }
    let name: &'static str = Box::leak(text.into());
    names.insert(name);
    name
}

// --- In the library ---------------------------------------------------------------

crate::pooled_thread_local! {
    /// Whether the app is calling this copy of `nsh-core`, a library's, on
    /// this thread: where code built from source would find the app.
    static CALLED: Cell<bool> = const { Cell::new(false) };
}

/// Says [`CALLED`] until it drops.
struct Called(bool);

impl Called {
    fn enter() -> Called {
        Called(CALLED.with(|called| called.replace(true)))
    }
}

impl Drop for Called {
    fn drop(&mut self) {
        CALLED.with(|called| called.set(self.0));
    }
}

const NO_APP: &str = "this function asks the running app for something (a dialog, the clipboard, \
                      a signal, a timer), which a prebuilt nshm cannot: the app has to build the \
                      nshm from source";

/// Panics in a call of a library, where the answer "no app" would be read as
/// "nothing limits this" ([`super::access`]): the call throws. On a thread
/// the library started there is no app from source either.
pub(crate) fn refuse_without_app() {
    // A value dropped while the call unwinds: it throws already, and a second
    // panic would end the process.
    if CALLED.with(Cell::get) && !std::thread::panicking() {
        panic!("{NO_APP}");
    }
}

/// `found`, what the running app has, as it is; where that is nothing for
/// lack of an app, as [`refuse_without_app`].
pub(crate) fn of_app<T>(found: Option<T>) -> Option<T> {
    if found.is_none() {
        refuse_without_app();
    }
    found
}

/// The app's table, in a library.
static APP: OnceLock<&App> = OnceLock::new();

/// An answer of the app, whose buffer goes back with it.
struct Reply {
    app: &'static App,
    /// How it answered.
    how: u32,
    told: Told,
}

impl Reply {
    #[inline]
    fn to(
        app: &'static App,
        host: *const c_void,
        question: Question,
        value: JsRaw,
        with: JsRaw,
        text: &[u8],
        len: usize,
    ) -> Reply {
        let mut reply = Reply {
            app,
            how: NOTHING,
            told: Told::EMPTY,
        };
        let (text, told) = (text.as_ptr(), &raw mut reply.told);
        reply.how = (app.ask)(host, question as u32, value, with, text, len, told);
        reply
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the app's buffer, which lives until `free`.
        unsafe { self.told.buffer.as_slice() }
    }

    fn text(&self) -> String {
        match std::str::from_utf8(self.bytes()) {
            Ok(text) => text.to_owned(),
            Err(_) => String::from_utf8_lossy(self.bytes()).into_owned(),
        }
    }

    /// Itself, or the error it is.
    fn checked(self) -> Result<Reply, PropError> {
        match self.how {
            ERROR => Err(PropError(self.text())),
            _ => Ok(self),
        }
    }

    /// Itself, unless it is nothing. An error that the caller cannot pass on
    /// is no "nothing": the call throws it.
    fn some(self) -> Option<Reply> {
        match self.how {
            VALUE => Some(self),
            NOTHING => None,
            _ => panic!("{}", self.text()),
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        let buffer = std::mem::replace(&mut self.told.buffer, Buffer::EMPTY);
        if !buffer.ptr.is_null() {
            (self.app.free)(buffer);
        }
    }
}

/// What the app answers to `question` about itself; nothing where this is no
/// library.
fn of_this_app(question: Question) -> Option<Reply> {
    let app = APP.get()?;
    Reply::to(app, std::ptr::null(), question, NO_VALUE, NO_VALUE, &[], 0).some()
}

fn path_of_app(question: Question) -> Option<PathBuf> {
    Some(path_of(of_this_app(question)?.bytes()))
}

/// How far the manual clock of the engine that calls moved ([`crate::time`]);
/// `None` on the system's, and in what is no call of a library.
pub(crate) fn clock_elapsed() -> Option<Duration> {
    let called = CALLED.with(Cell::get);
    let reply = called.then(|| of_this_app(Question::ClockElapsed))??;
    Some(Duration::from_nanos(reply.told.known.value.0[0]))
}

/// [`crate::time::now`] without a clock of this thread's own. A manual one's
/// instants count from one of the library's: they compare with each other.
#[inline(never)]
pub(crate) fn now() -> Instant {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    match clock_elapsed() {
        Some(elapsed) => *ORIGIN.get_or_init(Instant::now) + elapsed,
        None => Instant::now(),
    }
}

/// [`crate::time::unix_ms`] on a manual clock, as [`clock_elapsed`].
pub(crate) fn unix_ms() -> Option<f64> {
    let called = CALLED.with(Cell::get);
    let reply = called.then(|| of_this_app(Question::ClockUnix))??;
    Some(reply.told.known.number)
}

#[cfg(unix)]
fn path_of(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt as _;
    std::ffi::OsStr::from_bytes(bytes).into()
}

#[cfg(unix)]
fn bytes_of(path: PathBuf) -> Vec<u8> {
    use std::os::unix::ffi::OsStringExt as _;
    path.into_os_string().into_vec()
}

#[cfg(not(unix))]
fn path_of(bytes: &[u8]) -> PathBuf {
    String::from_utf8_lossy(bytes).into_owned().into()
}

#[cfg(not(unix))]
fn bytes_of(path: PathBuf) -> Vec<u8> {
    path.to_string_lossy().into_owned().into_bytes()
}

/// The app's log file ([`super::log_file`]), for a library.
pub(crate) fn log_file() -> Option<PathBuf> {
    path_of_app(Question::LogFile)
}

/// In the context a call of a library has: only part of the app's.
struct PartOfApp;

/// The engine's context in a call of a library: what crosses of the app's.
pub(crate) fn context() -> Option<EngineContext> {
    CALLED.with(Cell::get).then(|| {
        let dirs = AppDirs {
            data_dir: path_of_app(Question::DataDir),
            cache_dir: path_of_app(Question::CacheDir),
        };
        EngineContext::default().with(dirs).with(PartOfApp)
    })
}

/// A `T` the thread's `current` context has not: in a call of a library,
/// what crosses of the app's, and a refusal for the rest, as in the work a
/// call gives to `blocking`.
#[cold]
pub(crate) fn missing_context<T: Send + Sync + 'static>(
    current: Option<EngineContext>,
) -> Option<Arc<T>> {
    let called = context();
    let partial = current.is_some_and(|context| context.get::<PartOfApp>().is_some());
    let found = called.as_ref().and_then(EngineContext::get::<T>);
    if found.is_none() && (called.is_some() || partial) && !std::thread::panicking() {
        panic!("{NO_APP}");
    }
    found
}

/// The runtime of a library's own, made by its first `async` call: tokio's
/// timers, IO and `spawn` find it there as they find the app's from source.
#[cfg(not(target_arch = "wasm32"))]
fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            // As many as the app's tasks have.
            .worker_threads(2)
            .thread_name("nshm-tasks")
            .enable_all()
            .build()
            .expect("the runtime of the nshm's async functions starts")
    })
}

/// The `log` facade of a library: its lines are the app's. Which levels go
/// there is the app's, told with each call.
struct AppLog;

impl log::Log for AppLog {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        if let Some(app) = APP.get() {
            let (target, text) = (record.target(), record.args().to_string());
            let level = record.level() as u32;
            (app.log)(
                level,
                target.as_ptr(),
                target.len(),
                text.as_ptr(),
                text.len(),
            );
        }
    }

    fn flush(&self) {}
}

/// Whether `app` is the one of this copy of `nsh-core`, as in its own tests:
/// then the library's `log` is the app's.
fn is_this(app: &'static App) -> bool {
    std::ptr::eq(app, &THIS_APP)
}

fn set_log_level(level: u32) {
    if log::max_level() as u32 == level || APP.get().is_none_or(|app| is_this(app)) {
        return;
    }
    let level = log::LevelFilter::iter().nth(level as usize);
    log::set_max_level(level.unwrap_or(log::LevelFilter::Trace));
}

/// Has a library's `log` and its panics reach the app's log, as the library
/// has a copy of `log` and of the standard library to itself.
fn pass_on_logs() {
    if log::set_logger(&AppLog).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let Some(app) = APP.get() else { return };
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("<unnamed>");
        let mut text = format!("thread '{name}' {info}");
        let backtrace = Backtrace::capture();
        if backtrace.status() == BacktraceStatus::Captured {
            text.push_str(&format!("\nstack backtrace:\n{backtrace}"));
        }
        (app.log)(0, text.as_ptr(), 0, text.as_ptr(), text.len());
    }));
}

struct Served {
    functions: Vec<FunctionCall>,
    description: Vec<u8>,
}

static SERVED: OnceLock<Served> = OnceLock::new();

/// The table of the nshm whose set `make` makes: what the entry of its
/// library returns to the app whose table is `app`.
///
/// # Safety
///
/// `app` is what [`registry`] calls an entry with.
pub unsafe fn library(app: *const App, make: fn() -> Registry) -> *const Library {
    static LIBRARY: Library = Library {
        abi: ABI,
        size: size_of::<Library>() as u32,
        describe,
        call,
        poll,
        give,
        drop_task,
        free,
    };
    // SAFETY: a table starts with its size in every version.
    if (unsafe { (*app).size } as usize) < size_of::<App>() {
        // An earlier nsh: it refuses the version of this table.
        return &LIBRARY;
    }
    // SAFETY: a table with all this library knows of, kept while the process
    // runs.
    let app: &'static App = unsafe { &*app };
    if APP.set(app).is_ok() && !is_this(app) {
        pass_on_logs();
    }
    let served = catch_unwind(|| {
        let _called = Called::enter();
        SERVED.get_or_init(|| serve(&make()));
    });
    if served.is_err() {
        // The panic is on standard error; the app says which library.
        return std::ptr::null();
    }
    &LIBRARY
}

fn serve(set: &Registry) -> Served {
    let mut functions = Vec::new();
    let modules = set.module_specs();
    let modules = modules
        .iter()
        .map(|module| describe_module(module, &mut functions));
    let modules: Vec<_> = modules.collect();
    let (krate, version) = set
        .defining_crate()
        .map_or(("", ""), |c| (c.name, c.version));
    let description = json!({
        "specifier": set.specifier().unwrap_or_default(),
        "crate": krate,
        "version": version,
        "nsh": super::description::VERSION,
        "modules": modules,
    });
    Served {
        functions,
        description: encode(&description),
    }
}

fn describe_module(module: &ModuleSpec, functions: &mut Vec<FunctionCall>) -> JsonValue {
    let described = module.functions.iter().map(|f| {
        functions.push(f.call);
        json!({
            "name": f.name,
            "params": f.params.len(),
            "async": f.kind == FunctionKind::Async,
            "returns": f.returns.is_some(),
            "getter": f.getter,
            "setter": f.setter,
        })
    });
    let described: Vec<_> = described.collect();
    let constants = module.constants.iter().map(|c| match c.value {
        ConstantValue::Undefined => json!({ "name": c.name }),
        ConstantValue::String(s) => json!({ "name": c.name, "value": s }),
        ConstantValue::Bool(b) => json!({ "name": c.name, "value": b }),
        // Its bits: JSON has no `NaN` and no `Infinity`.
        ConstantValue::Number(n) => json!({ "name": c.name, "bits": n.to_bits().to_string() }),
    });
    let constants: Vec<_> = constants.collect();
    json!({
        "name": module.name,
        "flat": module.flat,
        "default": module.default,
        "functions": described,
        "constants": constants,
    })
}

extern "C" fn describe() -> Buffer {
    Buffer::of(
        SERVED
            .get()
            .map(|s| s.description.clone())
            .unwrap_or_default(),
    )
}

extern "C" fn free(buffer: Buffer) {
    if !buffer.ptr.is_null() {
        // SAFETY: the parts of a vector `Buffer::of` took apart in this
        // library, handed back once.
        drop(unsafe { Vec::from_raw_parts(buffer.ptr, buffer.len, buffer.capacity) });
    }
}

/// A task the app holds: started by its first poll.
enum Running {
    Start(TaskStart),
    Future(ModuleFuture),
    /// What it gives, until the app takes it.
    Ready(Box<dyn ToJs>),
    Done,
}

extern "C" fn call(
    function: u32,
    host: *const c_void,
    args: *const Known,
    given: usize,
    log: u32,
) -> Answer {
    set_log_level(log);
    let _called = Called::enter();
    let called = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the app's, which live until this returns.
        let args = unsafe { std::slice::from_raw_parts(args, given) };
        let host = LibraryHost {
            args,
            ..LibraryHost::of(host)
        };
        let function = SERVED
            .get()
            .and_then(|s| s.functions.get(function as usize))
            .ok_or("the prebuilt nshm has no such function")?;
        match function {
            FunctionCall::Sync(f) => Ok(Answer::value(f(&host)?)),
            FunctionCall::Async(start) | FunctionCall::Start(start) => {
                let task = Box::new(Running::Start(start(&host)?));
                Ok(Answer {
                    kind: TASK,
                    task: Box::into_raw(task).cast(),
                    ..Answer::PENDING
                })
            }
            FunctionCall::Op(_) | FunctionCall::Library(_) => {
                Err("this function cannot run in a prebuilt nshm".into())
            }
        }
    }));
    called
        .unwrap_or_else(|payload| Err(panic_message(payload).into()))
        .unwrap_or_else(|thrown| Answer::thrown(&thrown))
}

/// The app's waker as one of this library's.
struct AppWaker(Waking);

// SAFETY: `Waking` says its functions run on any thread.
unsafe impl Send for AppWaker {}
// SAFETY: as above.
unsafe impl Sync for AppWaker {}

impl Wake for AppWaker {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        (self.0.wake)(self.0.data);
    }
}

impl Drop for AppWaker {
    fn drop(&mut self) {
        (self.0.drop)(self.0.data);
    }
}

extern "C" fn poll(task: *mut c_void, waking: Waking, log: u32) -> Answer {
    set_log_level(log);
    let _called = Called::enter();
    let waker = Waker::from(Arc::new(AppWaker(waking)));
    // SAFETY: a task `call` made, which the app polls from one thread until
    // it drops it.
    let task = unsafe { &mut *task.cast::<Running>() };
    let polled = catch_unwind(AssertUnwindSafe(|| {
        #[cfg(not(target_arch = "wasm32"))]
        let _runtime = runtime().enter();
        if let Running::Start(_) = task
            && let Running::Start(start) = std::mem::replace(task, Running::Done)
        {
            *task = Running::Future(start());
        }
        let Running::Future(future) = task else {
            return Answer::thrown(&"the task ended already".into());
        };
        let Poll::Ready(result) = future.as_mut().poll(&mut Context::from_waker(&waker)) else {
            return Answer::PENDING;
        };
        *task = Running::Done;
        match result {
            Ok(value) => {
                *task = Running::Ready(value);
                Answer::value(JsRaw([0; 2]))
            }
            Err(thrown) => Answer::thrown(&thrown),
        }
    }));
    polled.unwrap_or_else(|payload| Answer::thrown(&panic_message(payload).into()))
}

extern "C" fn give(task: *mut c_void, host: *const c_void, log: u32) -> Answer {
    set_log_level(log);
    let _called = Called::enter();
    // SAFETY: as in `poll`.
    let task = unsafe { &mut *task.cast::<Running>() };
    let given = catch_unwind(AssertUnwindSafe(|| {
        let Running::Ready(value) = std::mem::replace(task, Running::Done) else {
            return Err("the task has no value".into());
        };
        let host = LibraryHost::of(host);
        Ok(Answer::value(value.to_js_value(&host)?.into_raw()))
    }));
    given
        .unwrap_or_else(|payload| Err(panic_message(payload).into()))
        .unwrap_or_else(|thrown: Thrown| Answer::thrown(&thrown))
}

extern "C" fn drop_task(task: *mut c_void) {
    // SAFETY: a task `call` made, dropped once.
    let task = unsafe { Box::from_raw(task.cast::<Running>()) };
    let _called = Called::enter();
    // The drop of what the author's code holds may panic.
    let _ = catch_unwind(AssertUnwindSafe(|| drop(task)));
}

/// The JS host the library's functions convert with: the app's of the call,
/// asked. Its values are the app's, and go to it as they are.
struct LibraryHost<'a> {
    app: &'static App,
    host: *const c_void,
    /// The first arguments of the call.
    args: &'a [Known],
    /// The value read last, which a conversion looks at next: it is asked
    /// for once.
    last: Cell<Option<Known>>,
}

fn cannot(what: &str) -> PropError {
    PropError(format!("{what} cannot cross from a prebuilt nshm"))
}

/// `values` as a question points at them.
fn pointer_to(values: &[JsRaw]) -> JsRaw {
    JsRaw([values.as_ptr() as u64, values.len() as u64])
}

impl LibraryHost<'_> {
    fn of(host: *const c_void) -> Self {
        LibraryHost {
            app: APP.get().expect("the app gives its table before it calls"),
            host,
            args: &[],
            last: Cell::new(None),
        }
    }

    /// Asks for what each value of a large one takes, whose answer has no
    /// buffer: it is not moved about.
    #[inline]
    fn value(
        &self,
        question: Question,
        v: JsRaw,
        with: JsRaw,
        text: &[u8],
        len: usize,
    ) -> Result<Told, PropError> {
        let mut told = Told::EMPTY;
        let (text, out) = (text.as_ptr(), &raw mut told);
        let how = (self.app.ask)(self.host, question as u32, v, with, text, len, out);
        if how == VALUE {
            return Ok(told);
        }
        Err(self.refused(how, told))
    }

    #[cold]
    fn refused(&self, how: u32, told: Told) -> PropError {
        let reply = Reply {
            app: self.app,
            how,
            told,
        };
        reply.checked().err().unwrap_or_else(malformed)
    }

    fn about(&self, question: Question, v: JsRaw) -> Reply {
        self.ask(question, v, NO_VALUE, &[], 0)
    }

    fn ask(&self, question: Question, v: JsRaw, with: JsRaw, text: &[u8], len: usize) -> Reply {
        Reply::to(self.app, self.host, question, v, with, text, len)
    }

    fn known(&self, v: JsRaw) -> Option<Known> {
        self.last.get().filter(|known| known.value.0 == v.0)
    }

    /// The value a question reads, kept as the last.
    #[inline]
    fn read(&self, question: Question, v: JsRaw, key: &str, at: usize) -> Result<JsRaw, PropError> {
        let told = self.value(question, v, NO_VALUE, key.as_bytes(), at)?;
        self.last.set(Some(told.known));
        Ok(told.known.value)
    }

    /// The bytes of `v`, copied from the app's at once.
    fn taken(&self, question: Question, v: JsRaw) -> Option<Vec<u8>> {
        extern "C" fn take(taking: *mut Taking, ptr: *const u8, len: usize) {
            // SAFETY: `taken`'s, which waits for the answer, and bytes the
            // app lends.
            unsafe { (*taking).taken = std::slice::from_raw_parts(ptr, len).to_owned() };
        }
        let mut taking = Taking {
            take,
            taken: Vec::new(),
        };
        let with = JsRaw([(&raw mut taking) as u64, 0]);
        self.ask(question, v, with, &[], 0).some()?;
        Some(taking.taken)
    }

    /// Has the app make a value, or change one.
    fn make(
        &self,
        question: Question,
        v: JsRaw,
        with: JsRaw,
        text: &[u8],
        len: usize,
    ) -> Result<JsRaw, PropError> {
        // What is taken may go, and a new one be where it was.
        self.last.set(None);
        Ok(self.value(question, v, with, text, len)?.known.value)
    }

    /// [`LibraryHost::make`] of what cannot fail.
    fn made(&self, question: Question, with: JsRaw, len: usize) -> JsRaw {
        self.make(question, NO_VALUE, with, &[], len)
            .unwrap_or_else(|e| panic!("{}", e.0))
    }
}

impl JsHost for LibraryHost<'_> {
    fn kind(&self, v: JsRaw) -> JsKind {
        let what = match self.known(v) {
            Some(known) => known.what,
            None => match self.about(Question::Kind, v).some() {
                Some(reply) => reply.told.known.number as u32,
                None => return JsKind::Other,
            },
        };
        KINDS.get(what as usize).copied().unwrap_or(JsKind::Other)
    }

    fn bool(&self, v: JsRaw) -> Option<bool> {
        if let Some(known) = self.known(v) {
            return (known.what == BOOL).then_some(known.number != 0.0);
        }
        let reply = self.about(Question::Bool, v).some()?;
        Some(reply.told.known.number != 0.0)
    }

    fn number(&self, v: JsRaw) -> Option<f64> {
        if let Some(known) = self.known(v) {
            return (known.what == NUMBER).then_some(known.number);
        }
        Some(self.about(Question::Number, v).some()?.told.known.number)
    }

    fn string(&self, v: JsRaw) -> Option<String> {
        if self.known(v).is_some_and(|known| known.what != STRING) {
            return None;
        }
        let taken = self.taken(Question::String, v)?;
        // SAFETY: the app lent a `str`.
        Some(unsafe { String::from_utf8_unchecked(taken) })
    }

    fn bytes(&self, v: JsRaw) -> Option<Vec<u8>> {
        self.taken(Question::Bytes, v)
    }

    fn buffer(&self, v: JsRaw) -> Option<Vec<u8>> {
        self.taken(Question::Buffer, v)
    }

    fn date(&self, v: JsRaw) -> Option<f64> {
        Some(self.about(Question::Date, v).some()?.told.known.number)
    }

    fn class(&self, v: JsRaw) -> Option<JsClass> {
        let reply = self.about(Question::Class, v).some()?;
        Some(match reply.told.known.number as u32 {
            VIEW => JsClass::View(name(&reply.text())),
            place => CLASSES
                .get(place as usize)
                .copied()
                .unwrap_or(JsClass::Object),
        })
    }

    fn same_value(&self, a: JsRaw, b: JsRaw) -> bool {
        let reply = self.ask(Question::Same, a, b, &[], 0).some();
        reply.is_some_and(|reply| reply.told.known.number != 0.0)
    }

    fn len(&self, v: JsRaw) -> Result<Option<usize>, PropError> {
        let reply = self.about(Question::Len, v).checked()?;
        Ok(reply.some().map(|reply| reply.told.known.number as usize))
    }

    fn index(&self, v: JsRaw, i: usize) -> Result<JsRaw, PropError> {
        self.read(Question::Index, v, "", i)
    }

    fn field(&self, v: JsRaw, key: &str) -> Result<JsRaw, PropError> {
        self.read(Question::Field, v, key, key.len())
    }

    fn keys(&self, v: JsRaw) -> Result<Vec<String>, PropError> {
        let reply = self.about(Question::Keys, v).checked()?;
        let mut reader = Reader(reply.bytes());
        (0..reader.count()?).map(|_| reader.text()).collect()
    }

    fn iterate(&self, v: JsRaw) -> Result<Option<Vec<JsRaw>>, PropError> {
        let Some(reply) = self.about(Question::Iterate, v).checked()?.some() else {
            return Ok(None);
        };
        let (values, _) = reply.bytes().as_chunks::<16>();
        let word = |bytes: &[u8]| u64::from_ne_bytes(bytes.try_into().expect("8 bytes"));
        let values = values.iter().map(|v| JsRaw([word(&v[..8]), word(&v[8..])]));
        Ok(Some(values.collect()))
    }

    fn invoke(&self, v: JsRaw, name: &str, args: &[JsRaw]) -> Result<JsRaw, PropError> {
        let (args, text) = (pointer_to(args), name.as_bytes());
        self.make(Question::Invoke, v, args, text, name.len())
    }

    fn to_json(&self, v: JsRaw) -> Result<JsonValue, PropError> {
        decode(self.about(Question::Json, v).checked()?.bytes())
    }

    /// As the app's host shows it.
    fn describe(&self, v: JsRaw) -> String {
        let reply = self.about(Question::Describe, v).some();
        reply.map(|reply| reply.text()).unwrap_or_default()
    }

    fn style(&self, _v: JsRaw) -> Result<crate::StylePatch, PropError> {
        Err(cannot("a style"))
    }

    fn node(&self, _v: JsRaw) -> Option<NodeId> {
        None
    }

    fn node_value(&self, _id: NodeId) -> JsRaw {
        self.null()
    }

    fn instance(&self, _v: JsRaw) -> Option<Rc<dyn ClassInstance>> {
        None
    }

    fn callback(&self, _v: JsRaw) -> Option<Rc<dyn CallbackHandle>> {
        None
    }

    /// "No host keeps it" would be read as "there is no value".
    fn retain(&self, _v: JsRaw) -> Option<Rc<dyn CallbackHandle>> {
        panic!("{NO_APP}");
    }

    fn free(&self, v: JsRaw) {
        if let Some(known) = self.known(v) {
            self.last.set(None);
            if known.light != 0 {
                return;
            }
        }
        let _ = self.value(Question::Free, v, NO_VALUE, &[], 0);
    }

    fn undefined(&self) -> JsRaw {
        self.made(Question::Undefined, NO_VALUE, 0)
    }

    fn null(&self) -> JsRaw {
        self.made(Question::Null, NO_VALUE, 0)
    }

    fn new_bool(&self, b: bool) -> JsRaw {
        self.made(Question::NewBool, NO_VALUE, usize::from(b))
    }

    fn new_number(&self, n: f64) -> JsRaw {
        self.made(Question::NewNumber, JsRaw([n.to_bits(), 0]), 0)
    }

    fn new_date(&self, millis: f64) -> Result<JsRaw, PropError> {
        let bits = JsRaw([millis.to_bits(), 0]);
        self.make(Question::NewDate, NO_VALUE, bits, &[], 0)
    }

    fn new_string(&self, s: &str) -> Result<JsRaw, PropError> {
        let text = s.as_bytes();
        self.make(Question::NewString, NO_VALUE, NO_VALUE, text, text.len())
    }

    fn new_bytes(&self, bytes: &[u8]) -> Result<JsRaw, PropError> {
        self.make(Question::NewBytes, NO_VALUE, NO_VALUE, bytes, bytes.len())
    }

    fn new_array(&self, items: Vec<JsRaw>) -> Result<JsRaw, PropError> {
        self.make(Question::NewArray, NO_VALUE, pointer_to(&items), &[], 0)
    }

    fn new_object(&self) -> Result<JsRaw, PropError> {
        self.make(Question::NewObject, NO_VALUE, NO_VALUE, &[], 0)
    }

    fn set_field(&self, obj: JsRaw, key: &str, value: JsRaw) -> Result<(), PropError> {
        self.make(Question::SetField, obj, value, key.as_bytes(), key.len())?;
        Ok(())
    }

    /// Made value by value: there is no second copy of it.
    fn json(&self, v: &JsonValue) -> Result<JsRaw, PropError> {
        Ok(match v {
            JsonValue::Null => self.null(),
            JsonValue::Bool(b) => self.new_bool(*b),
            JsonValue::Number(n) => self.new_number(n.as_f64().unwrap_or(f64::NAN)),
            JsonValue::String(s) => self.new_string(s)?,
            JsonValue::Array(items) => {
                let items = items
                    .iter()
                    .map(|item| Ok(JsOwned::new(self, self.json(item)?)))
                    .collect::<Result<Vec<_>, PropError>>()?;
                self.new_array(items.into_iter().map(JsOwned::into_raw).collect())?
            }
            JsonValue::Object(fields) => {
                let object = JsOwned::new(self, self.new_object()?);
                for (key, value) in fields {
                    self.set_field(object.get().raw(), key, self.json(value)?)?;
                }
                object.into_raw()
            }
        })
    }

    fn wrap(&self, _instance: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
        Err(cannot("an instance of a class"))
    }

    fn arg(&self, i: usize) -> JsRaw {
        if let Some(arg) = self.args.get(i) {
            self.last.set(Some(*arg));
            return arg.value;
        }
        self.read(Question::Arg, NO_VALUE, "", i)
            .unwrap_or_else(|e| panic!("{}", e.0))
    }

    fn this(&self) -> JsRaw {
        self.undefined()
    }

    // A parameter `sys: System` or `cx: CallCx`, which no signature shows:
    // what a host without an app answers would grant everything, or drop the
    // work without a word.
    fn system(&self) -> super::System {
        panic!("{NO_APP}");
    }

    /// An image of the app's `URL.createObjectURL`: with none, a parameter
    /// that takes one would get its URL as the address of a file.
    fn image_blob(&self, _url: &str) -> Option<(Arc<str>, crate::ImageData)> {
        panic!("{NO_APP}");
    }

    fn start_task(&self, _task: TaskStart) {
        panic!("{NO_APP}");
    }

    fn on_cleanup(&self, _f: Box<dyn FnOnce()>) -> Box<dyn FnOnce()> {
        panic!("{NO_APP}");
    }

    fn construct(&self, _instance: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
        Err(cannot("an instance of a class"))
    }
}

// --- In the app --------------------------------------------------------------------

/// The table libraries get.
static THIS_APP: App = App {
    abi: ABI,
    size: size_of::<App>() as u32,
    ask,
    free,
    log: log_line,
};

extern "C" fn ask(
    host: *const c_void,
    question: u32,
    value: JsRaw,
    with: JsRaw,
    text: *const u8,
    len: usize,
    told: *mut Told,
) -> u32 {
    // SAFETY: the library's, for this answer.
    let told = unsafe { &mut *told };
    let answered = catch_unwind(AssertUnwindSafe(|| {
        let question = QUESTIONS.get(question as usize).copied();
        let question = question.ok_or_else(|| {
            PropError("a prebuilt nshm asks what this nsh does not know".to_owned())
        })?;
        if let Question::DataDir
        | Question::CacheDir
        | Question::LogFile
        | Question::ClockElapsed
        | Question::ClockUnix = question
        {
            return Ok(about_app(question, told));
        }
        // SAFETY: the host `call_library` passed, in whose call the library
        // asks.
        let host = unsafe { *host.cast::<&dyn JsHost>() };
        // SAFETY: asked of a question with a text, which lives until this
        // returns.
        let text = || unsafe { std::slice::from_raw_parts(text, len) };
        let key = || std::str::from_utf8(text()).map_err(|_| malformed());
        // What each value of a large argument or result takes, apart from the
        // rest and its larger frame.
        match question {
            Question::Index => told.known = Known::of(host, host.index(value, len)?),
            Question::Field => told.known = Known::of(host, host.field(value, key()?)?),
            Question::Free => host.free(value),
            Question::NewNumber => told.known.value = host.new_number(f64::from_bits(with.0[0])),
            Question::NewObject => told.known.value = host.new_object()?,
            Question::SetField => host.set_field(value, key()?, with)?,
            _ => return about_value(host, question, value, with, text, len, told),
        }
        Ok(Some(()))
    }));
    let error = match answered {
        Ok(Ok(Some(()))) => return VALUE,
        Ok(Ok(None)) => return NOTHING,
        Ok(Err(refused)) => refused.0,
        Err(payload) => panic_message(payload),
    };
    told.buffer = Buffer::of(error.into_bytes());
    ERROR
}

/// The answer to a question about the app.
fn about_app(question: Question, told: &mut Told) -> Option<()> {
    let dirs = super::engine_context::entered::<AppDirs>;
    let clock = crate::time::entered_manual;
    let path = match question {
        Question::DataDir => dirs()?.data_dir.clone()?,
        Question::CacheDir => dirs()?.cache_dir.clone()?,
        Question::LogFile => crate::log_file::path()?.into(),
        Question::ClockElapsed => {
            told.known.value.0[0] = clock()?.0.as_nanos() as u64;
            return Some(());
        }
        Question::ClockUnix => {
            told.known.number = clock()?.1;
            return Some(());
        }
        _ => return None,
    };
    told.buffer = Buffer::of(bytes_of(path));
    Some(())
}

/// The answer to one about a value of `host`, or to make one, of those `ask`
/// does not answer itself. `len` is the question's number where it has no
/// text.
fn about_value<'a>(
    host: &dyn JsHost,
    question: Question,
    v: JsRaw,
    with: JsRaw,
    text: impl Fn() -> &'a [u8],
    len: usize,
    told: &mut Told,
) -> Result<Option<()>, PropError> {
    let str = || std::str::from_utf8(text()).map_err(|_| malformed());
    // SAFETY: asked of a question whose `with` points at values, which live
    // until this returns.
    let values =
        || unsafe { std::slice::from_raw_parts(with.0[0] as *const JsRaw, with.0[1] as usize) };
    let give = |bytes: &[u8]| {
        let taking = with.0[0] as *mut Taking;
        // SAFETY: asked of a question whose `with` points at one.
        unsafe { ((*taking).take)(taking, bytes.as_ptr(), bytes.len()) };
    };
    // Sets one part of the answer; a question that finds nothing leaves.
    macro_rules! tell {
        ($part:ident: $what:expr) => {
            match $what {
                Some(what) => told.known.$part = what,
                None => return Ok(None),
            }
        };
    }
    match question {
        Question::Arg => told.known = Known::of(host, host.arg(len)),
        Question::Kind => told.known.number = f64::from(place_of(host.kind(v))),
        Question::Bool => tell!(number: host.bool(v).map(f64::from)),
        Question::Number => tell!(number: host.number(v)),
        Question::String => return Ok(host.string(v).map(|s| give(s.as_bytes()))),
        Question::Bytes => return Ok(host.bytes(v).map(|b| give(&b))),
        Question::Buffer => return Ok(host.buffer(v).map(|b| give(&b))),
        Question::Date => tell!(number: host.date(v)),
        Question::Len => tell!(number: host.len(v)?.map(|len| len as f64)),
        Question::Keys => {
            let keys = host.keys(v)?;
            let mut out = Writer::default();
            out.len(keys.len());
            for key in keys {
                out.text(&key);
            }
            told.buffer = Buffer::of(out.0);
        }
        Question::Json => told.buffer = Buffer::of(encode(&host.to_json(v)?)),
        Question::Describe => told.buffer = Buffer::of(host.describe(v).into_bytes()),
        Question::Class => {
            let Some(class) = host.class(v) else {
                return Ok(None);
            };
            told.known.number = f64::from(match class {
                JsClass::View(name) => {
                    told.buffer = Buffer::of(name.into());
                    VIEW
                }
                // One that is not in the list yet says nothing a library
                // would know.
                _ => CLASSES.iter().position(|c| *c == class).unwrap_or(0) as u32,
            });
        }
        Question::Same => told.known.number = f64::from(host.same_value(v, with)),
        Question::Iterate => {
            let Some(values) = host.iterate(v)? else {
                return Ok(None);
            };
            let words = values.iter().flat_map(|value| value.0);
            told.buffer = Buffer::of(words.flat_map(u64::to_ne_bytes).collect());
        }
        Question::Invoke => told.known.value = host.invoke(v, str()?, values())?,
        Question::Undefined => told.known.value = host.undefined(),
        Question::Null => told.known.value = host.null(),
        Question::NewBool => told.known.value = host.new_bool(len != 0),
        Question::NewDate => told.known.value = host.new_date(f64::from_bits(with.0[0]))?,
        Question::NewString => told.known.value = host.new_string(str()?)?,
        Question::NewBytes => told.known.value = host.new_bytes(text())?,
        Question::NewArray => told.known.value = host.new_array(values().to_vec())?,
        // `ask` and `about_app` answer the others.
        _ => return Ok(None),
    }
    Ok(Some(()))
}

extern "C" fn log_line(
    level: u32,
    target: *const u8,
    target_len: usize,
    text: *const u8,
    len: usize,
) {
    // SAFETY: two texts of the library's, which live until this returns.
    let (target, text) = unsafe {
        (
            std::slice::from_raw_parts(target, target_len),
            std::slice::from_raw_parts(text, len),
        )
    };
    let (target, text) = (
        String::from_utf8_lossy(target),
        String::from_utf8_lossy(text),
    );
    // A logger that panics must not unwind into the library.
    let _ = catch_unwind(|| {
        if level == 0 {
            return crate::log_file::write_panic(&text);
        }
        let level = log::Level::iter().nth(level as usize - 1);
        log::log!(target: &target, level.unwrap_or(log::Level::Trace), "{text}");
    });
}

/// A function of a library, for the glue to call as it calls one of the
/// app's own ([`FunctionCall::Library`]).
pub struct LibraryFunction {
    library: &'static Library,
    /// Its place in the description.
    index: u32,
    /// How many parameters it has.
    params: usize,
    /// It gives a promise.
    is_async: bool,
    /// [`call_library`], by a pointer: a runner linked without a library has
    /// no [`registry`], so the linker drops what a call takes too.
    call: fn(&LibraryFunction, &dyn JsHost) -> Result<LibraryAnswer, Thrown>,
}

// SAFETY: a table of functions that a library never changes; its functions
// run on any thread (a task stays on the thread that made it).
unsafe impl Send for LibraryFunction {}
// SAFETY: as above.
unsafe impl Sync for LibraryFunction {}

/// What [`LibraryFunction::call`] gives.
pub enum LibraryAnswer {
    /// The value of a synchronous function, owned.
    Value(JsRaw),
    /// The start of an `async` one's task.
    Task(TaskStart),
}

impl LibraryFunction {
    /// Whether JS gets a promise.
    pub fn is_async(&self) -> bool {
        self.is_async
    }

    /// Calls it with the arguments of `host`'s call.
    pub fn call(&self, host: &dyn JsHost) -> Result<LibraryAnswer, Thrown> {
        (self.call)(self, host)
    }
}

fn call_library(f: &LibraryFunction, host: &dyn JsHost) -> Result<LibraryAnswer, Thrown> {
    let host_of_call = std::ptr::from_ref(&host).cast();
    // Most functions have a few; the library asks for the rest.
    let mut args = [Known::NOTHING; 4];
    let given = f.params.min(args.len());
    for (i, arg) in args[..given].iter_mut().enumerate() {
        *arg = Known::of(host, host.arg(i));
    }
    let log = log::max_level() as u32;
    let answer = (f.library.call)(f.index, host_of_call, args.as_ptr(), given, log);
    if answer.kind == TASK {
        let task = LibraryTask {
            library: f.library,
            task: answer.task,
        };
        return Ok(LibraryAnswer::Task(Box::new(move || Box::pin(task))));
    }
    Ok(LibraryAnswer::Value(value_of(f.library, answer)?))
}

/// The value of an answer, or what it throws.
fn value_of(library: &'static Library, answer: Answer) -> Result<JsRaw, Thrown> {
    match answer.kind {
        VALUE => Ok(answer.value),
        ERROR => {
            let buffer = answer.buffer;
            let bytes = Bytes { library, buffer };
            Err(thrown_of(&decode(bytes.as_slice())?))
        }
        _ => Err(malformed().into()),
    }
}

/// The library's bytes, given back when dropped.
struct Bytes {
    library: &'static Library,
    buffer: Buffer,
}

impl Bytes {
    fn as_slice(&self) -> &[u8] {
        // SAFETY: the library's buffer, which lives until `free`.
        unsafe { self.buffer.as_slice() }
    }
}

impl Drop for Bytes {
    fn drop(&mut self) {
        let buffer = std::mem::replace(&mut self.buffer, Buffer::EMPTY);
        (self.library.free)(buffer);
    }
}

/// A library's task, polled by the app's executor.
struct LibraryTask {
    library: &'static Library,
    /// Null once what it gives took it over.
    task: *mut c_void,
}

/// What a task gives: made when JS receives it, as from source.
struct Given(LibraryTask);

impl ToJs for Given {
    fn to_js_value<'a>(self: Box<Self>, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        let LibraryTask { library, task } = self.0;
        let host_of_call = std::ptr::from_ref(&host).cast();
        let answer = (library.give)(task, host_of_call, log::max_level() as u32);
        let value = value_of(library, answer).map_err(|e| PropError(e.message().to_owned()))?;
        Ok(JsOwned::new(host, value))
    }
}

extern "C" fn wake(waker: *const c_void) {
    // SAFETY: the waker `LibraryTask::poll` boxed, which lives until the
    // library drops it.
    unsafe { &*waker.cast::<Waker>() }.wake_by_ref();
}

extern "C" fn drop_waker(waker: *const c_void) {
    // SAFETY: as above; the library drops it once.
    drop(unsafe { Box::from_raw(waker.cast_mut().cast::<Waker>()) });
}

impl Future for LibraryTask {
    type Output = super::JsResult;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        assert!(!self.task.is_null(), "the task ended already");
        let waking = Waking {
            data: Box::into_raw(Box::new(cx.waker().clone()))
                .cast_const()
                .cast(),
            wake,
            drop: drop_waker,
        };
        let answer = (self.library.poll)(self.task, waking, log::max_level() as u32);
        if answer.kind == PENDING {
            return Poll::Pending;
        }
        let library = self.library;
        Poll::Ready(value_of(library, answer).map(|_| {
            let task = std::mem::replace(&mut self.task, std::ptr::null_mut());
            Box::new(Given(LibraryTask { library, task })) as Box<dyn ToJs>
        }))
    }
}

impl Drop for LibraryTask {
    fn drop(&mut self) {
        if !self.task.is_null() {
            (self.library.drop_task)(self.task);
        }
    }
}

/// The set of the library whose entry is `entry`, as if the app linked its
/// crate; an error says why this nsh cannot use it.
///
/// # Safety
///
/// `entry` is the entry of a library `nsh` made, loaded for as long as the
/// process runs.
pub unsafe fn registry(entry: Entry) -> Result<Registry, String> {
    // SAFETY: the caller's word.
    let table = unsafe { entry(&THIS_APP) };
    if table.is_null() {
        return Err("it did not start: its `#[native_module]` function panicked".to_owned());
    }
    // SAFETY: a table starts with these two in every version.
    let (abi, size) = unsafe { ((*table).abi, (*table).size) };
    if !(OLDEST..=ABI).contains(&abi) || (size as usize) < size_of::<Library>() {
        return Err(format!(
            "it was made by another version of nsh (calling convention {abi}, this nsh knows \
             {OLDEST} to {ABI})"
        ));
    }
    // SAFETY: a whole table of a version this nsh knows, which a library
    // keeps for as long as it is loaded.
    let library: &'static Library = unsafe { &*table };
    let bytes = Bytes {
        library,
        buffer: (library.describe)(),
    };
    let described = decode(bytes.as_slice()).map_err(|malformed| malformed.0)?;
    let mut set = Registry::ui_set(name(str_of(&described, "specifier")));
    set.defined_by(SetCrate::new(
        name(str_of(&described, "crate")),
        name(str_of(&described, "version")),
    ));
    let mut index = 0;
    for module in items_of(&described, "modules") {
        set.library_module(module_of(library, module, &mut index));
    }
    Ok(set)
}

fn items_of<'a>(json: &'a JsonValue, key: &str) -> &'a [JsonValue] {
    json[key].as_array().map_or(&[], Vec::as_slice)
}

fn module_of(library: &'static Library, module: &JsonValue, index: &mut u32) -> ModuleSpec {
    let mut spec = ModuleSpec {
        name: name(str_of(module, "name")),
        flat: module["flat"] == true,
        default: module["default"] == true,
        ..ModuleSpec::default()
    };
    for f in items_of(module, "functions") {
        let params = f["params"].as_u64().unwrap_or_default() as usize;
        let is_async = f["async"] == true;
        spec.functions.push(FunctionSpec {
            name: name(str_of(f, "name")),
            doc: "",
            // The toolchain declares them from the nshm's description.
            params: vec![("", String::new(), false); params],
            returns: (f["returns"] == true).then(String::new),
            kind: if is_async {
                FunctionKind::Async
            } else {
                FunctionKind::Sync
            },
            call: FunctionCall::Library(Box::leak(Box::new(LibraryFunction {
                library,
                index: *index,
                params,
                is_async,
                call: call_library,
            }))),
            getter: f["getter"] == true,
            setter: f["setter"] == true,
            overloads: Vec::new(),
        });
        *index += 1;
    }
    for c in items_of(module, "constants") {
        let bits = c["bits"].as_str().and_then(|bits| bits.parse().ok());
        let value = match (&c["value"], bits) {
            (JsonValue::String(s), _) => ConstantValue::String(name(s)),
            (JsonValue::Bool(b), _) => ConstantValue::Bool(*b),
            (_, Some(bits)) => ConstantValue::Number(f64::from_bits(bits)),
            _ => ConstantValue::Undefined,
        };
        let constant = name(str_of(c, "name"));
        spec.constants.push(Constant::new(constant, "", value));
    }
    spec
}

// --- What needs the source ------------------------------------------------------------

/// What of `set` cannot be in a prebuilt library, each named with why
/// (`"component `Gauge`"`); none: a library can be made. It reads the
/// TypeScript types of the functions, so it runs where nsh-core has
/// `declarations`.
pub fn source_only(set: &Registry) -> Vec<String> {
    let set = &set.described();
    let mut found: Vec<String> = Vec::new();
    for spec in set.specs() {
        found.push(format!("component `{}`", spec.export));
    }
    for spec in set.class_specs() {
        found.push(format!("class `{}`", spec.name));
    }
    for module in set.module_specs() {
        for f in &module.functions {
            let at = if module.flat {
                f.name.to_owned()
            } else {
                format!("{}.{}", module.name, f.name)
            };
            if f.kind == FunctionKind::Op {
                found.push(format!("`{at}`: it takes a `ModuleCx`"));
                continue;
            }
            let overloads = f.overloads.iter();
            let types = f
                .params
                .iter()
                .chain(overloads.clone().flat_map(|(params, _)| params))
                .map(|(_, ts, _)| ts)
                .chain(&f.returns)
                .chain(overloads.filter_map(|(_, returns)| returns.as_ref()));
            for ts in types {
                if let Some(other) = no_data(ts, &module) {
                    found.push(format!("`{at}`: {other} is no plain data"));
                    break;
                }
            }
        }
    }
    for what in set.beyond_modules() {
        found.push(what.to_owned());
    }
    found
}

/// What `ts` names that is no data: a function type, or a type neither
/// TypeScript's own nor one of the data types `module` declares.
fn no_data(ts: &str, module: &ModuleSpec) -> Option<String> {
    const DATA: &[&str] = &[
        "string",
        "number",
        "boolean",
        "undefined",
        "null",
        "void",
        "unknown",
        "true",
        "false",
        "Uint8Array",
        "Date",
        "Record",
        "Array",
        "ReadonlyArray",
        "Partial",
        "readonly",
        "interface",
        "type",
        "export",
        "extends",
    ];
    let mut seen: Vec<String> = Vec::new();
    let mut texts = vec![ts.to_owned()];
    while let Some(text) = texts.pop() {
        if text.contains("=>") {
            return Some("a function".to_owned());
        }
        for word in type_names(&text) {
            if DATA.contains(&word.as_str()) || seen.contains(&word) {
                continue;
            }
            match module.types.declaration(&word) {
                Some(declaration) => texts.push(declaration.to_owned()),
                None => return Some(format!("`{word}`")),
            }
            seen.push(word);
        }
    }
    None
}

/// The names in TypeScript `text` that are not in a comment or a string, and
/// not a property's.
fn type_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.split_once("*/").map_or("", |(_, after)| after);
        } else if let Some(comment) = rest.strip_prefix("//") {
            rest = comment.split_once('\n').map_or("", |(_, after)| after);
        } else if matches!(c, '"' | '\'' | '`') {
            let mut escaped = false;
            let end = rest[1..].find(|d| {
                let ends = d == c && !escaped;
                escaped = d == '\\' && !escaped;
                ends
            });
            rest = end.map_or("", |end| &rest[end + 2..]);
        } else if c.is_alphabetic() || c == '_' || c == '$' {
            let end = rest
                .find(|d: char| !(d.is_alphanumeric() || d == '_' || d == '$'))
                .unwrap_or(rest.len());
            let (word, after) = rest.split_at(end);
            rest = after;
            let next = after.trim_start();
            let next = next.strip_prefix('?').unwrap_or(next).trim_start();
            if !next.starts_with(':') {
                names.push(word.to_owned());
            }
        } else if c.is_ascii_digit() {
            let end = rest.find(|d: char| !(d.is_alphanumeric() || d == '.'));
            rest = &rest[end.unwrap_or(rest.len())..];
        } else {
            rest = &rest[c.len_utf8()..];
        }
    }
    names
}

#[cfg(test)]
#[path = "prebuilt_tests.rs"]
mod tests;
