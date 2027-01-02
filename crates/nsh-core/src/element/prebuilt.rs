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
    ffi::{c_int, c_void},
    future::Future,
    marker::PhantomData,
    mem::MaybeUninit,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    pin::Pin,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock},
    task::{Context, Poll, RawWaker, RawWakerVTable, Wake, Waker},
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

/// What a poll or a task's `give` answers, and a call that gives no value:
/// [`VALUE`] with one of the host's (a poll: with none, as the task keeps it
/// until `give`), [`ERROR`]
/// with a buffer, [`TASK`] with a task, [`PENDING`] with none of them.
#[repr(C)]
pub struct Answer {
    kind: u32,
    value: JsRaw,
    buffer: Buffer,
    task: Task,
}

/// A task of a library's, which the app keeps and moves as it likes: what is
/// in it is the library's, until `give` or `drop_task` takes it back.
#[repr(C)]
pub struct Task(
    [MaybeUninit<usize>; 4],
    // It stays on the thread that made it.
    PhantomData<*mut ()>,
);

impl Task {
    const NONE: Task = Task([MaybeUninit::uninit(); 4], PhantomData);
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
        task: Task::NONE,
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

/// The app's waker, lent to the library for a poll. What `clone` gives in
/// place of `data` is the library's until the one `drop`: `wake` may run with
/// it on any thread and any number of times.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Waking {
    data: *const c_void,
    clone: extern "C" fn(*const c_void) -> *const c_void,
    wake: extern "C" fn(*const c_void),
    drop: extern "C" fn(*const c_void),
}

/// What a call asks the app while it runs, of what has no step of its own:
/// about a value of its host ([`Steps::ask`]), or about the app ([`App::ask`]).
/// The numbers stay. One the app does not know is an error, which the call
/// throws: a library that can do without the answer looks at [`App`]'s version
/// first.
#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u32)]
enum Question {
    /// Given to the [`Taking`] `with` points at, which copies it where it
    /// belongs: the app lends what it has.
    Bytes,
    /// The bytes of any buffer, as [`Question::Bytes`].
    Buffer,
    Date,
    /// The length of an array.
    Len,
    /// The names of the fields: an encoded array.
    Keys,
    /// As `JSON.stringify` sees it: put in the [`Building`] `with` points at.
    Json,
    /// The text errors show for it.
    Describe,
    /// Its place in [`CLASSES`], or nothing; of a view also the name.
    Class,
    /// Whether it is the value `with`.
    Same,
    /// What it yields, owned: the values, as they are in memory.
    Iterate,
    /// What its method named by the text returns, owned, called with the
    /// values `with` points at: a value.
    Invoke,
    /// Each makes a value, owned. Of the bits in `with`.
    NewDate,
    /// Of the text.
    NewBytes,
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

const QUESTIONS: [Question; 18] = [
    Question::Bytes,
    Question::Buffer,
    Question::Date,
    Question::Len,
    Question::Keys,
    Question::Json,
    Question::Describe,
    Question::Class,
    Question::Same,
    Question::Iterate,
    Question::Invoke,
    Question::NewDate,
    Question::NewBytes,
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

impl Taking {
    #[inline]
    fn new() -> Taking {
        extern "C" fn take(taking: *mut Taking, ptr: *const u8, len: usize) {
            // SAFETY: of the library, which waits for the answer, and bytes
            // the app lends.
            unsafe { (*taking).taken = std::slice::from_raw_parts(ptr, len).to_owned() };
        }
        Taking {
            take,
            taken: Vec::new(),
        }
    }
}

/// How [`Steps::kind`] says a kind: one a library does not know is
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

/// A value as it crosses: what its second word has in the low 32 bits says
/// what it is, as QuickJS says it, whose values cross as they are
/// ([`Lend::TAGGED`]). Those that refer to nothing are all in the first word,
/// so a library reads and makes them without the app; of the others the app's
/// host knows what the first is.
pub mod tag {
    /// A 32-bit integer, in the low 32 bits.
    pub const INT: u32 = 0;
    /// A boolean: 0 or 1, in the low 32 bits.
    pub const BOOL: u32 = 1;
    /// `null`.
    pub const NULL: u32 = 2;
    /// `undefined`.
    pub const UNDEFINED: u32 = 3;
    /// No value: the step failed.
    pub const FAILED: u32 = 6;
    /// The bits of a number.
    pub const FLOAT: u32 = 8;
    /// A string; one may also be an [`OTHER`].
    pub const STRING: u32 = -7_i32 as u32;
    /// What refers to something, in an engine that does not say to what.
    pub const OTHER: u32 = -1_i32 as u32;
}

const FAILED: JsRaw = tagged(0, tag::FAILED);
const UNDEFINED: JsRaw = tagged(0, tag::UNDEFINED);
/// Where a question or an answer has no value.
const NO_VALUE: JsRaw = JsRaw([0; 2]);

#[inline(always)]
const fn tagged(word: u64, tag: u32) -> JsRaw {
    JsRaw([word, tag as u64])
}

#[inline(always)]
fn tag_of(v: JsRaw) -> u32 {
    v.0[1] as u32
}

/// Whether `v` refers to nothing, so that there is nothing to free.
#[inline(always)]
fn is_plain(v: JsRaw) -> bool {
    matches!(
        tag_of(v),
        tag::INT | tag::BOOL | tag::NULL | tag::UNDEFINED | tag::FLOAT
    )
}

/// The value of `host`, which has its values otherwise, as it crosses.
fn crossing<H: JsHost + ?Sized>(host: &H, v: JsRaw) -> JsRaw {
    if let Some(number) = host.number(v) {
        return tagged(number.to_bits(), tag::FLOAT);
    }
    match host.kind(v) {
        JsKind::Undefined => UNDEFINED,
        JsKind::Null => tagged(0, tag::NULL),
        JsKind::Bool => tagged(u64::from(host.bool(v) == Some(true)), tag::BOOL),
        JsKind::String => tagged(v.0[0], tag::STRING),
        _ => tagged(v.0[0], tag::OTHER),
    }
}

/// [`crossing`] of an owned value, which the library then owns.
fn given<H: JsHost + ?Sized>(host: &H, v: JsRaw) -> JsRaw {
    let crossed = crossing(host, v);
    if is_plain(crossed) {
        host.free(v);
    }
    crossed
}

/// The value of `host` that crossed as `v`: one that refers to nothing is
/// made, and the caller's.
fn arrived<H: JsHost + ?Sized>(host: &H, v: JsRaw) -> JsRaw {
    match tag_of(v) {
        tag::INT => host.new_number(f64::from(v.0[0] as i32)),
        tag::FLOAT => host.new_number(f64::from_bits(v.0[0])),
        tag::BOOL => host.new_bool(v.0[0] as u32 != 0),
        tag::NULL => host.null(),
        tag::UNDEFINED => host.undefined(),
        _ => JsRaw([v.0[0], 0]),
    }
}

/// `f` with the value of `host` that crossed as `v`, lent.
#[inline(always)]
fn lent<H: JsHost + ?Sized, const TAGGED: bool, R>(
    host: &H,
    v: JsRaw,
    f: impl FnOnce(JsRaw) -> R,
) -> R {
    if TAGGED {
        return f(v);
    }
    let arrived = arrived(host, v);
    let result = f(arrived);
    if is_plain(v) {
        host.free(arrived);
    }
    result
}

/// What the app writes for a [`Question`] it answers with [`VALUE`]: what the
/// question says (a boolean is a number, a text or a path the bytes), and the
/// rest as it was. For [`ERROR`] the buffer is its text, for [`NOTHING`] there
/// is none of it. It never grows: the library has the room for it, of an
/// earlier release's size. What is new to tell comes with a new question.
#[repr(C)]
pub struct Told {
    value: JsRaw,
    number: f64,
    buffer: Buffer,
}

/// The value is none of what was asked for.
const NOTHING: u32 = 4;

impl Told {
    const EMPTY: Told = Told {
        value: NO_VALUE,
        number: 0.0,
        buffer: Buffer::EMPTY,
    };
}

/// A string the app lends until the library takes its next step; with no
/// address, what its length says: [`NO_TEXT`], [`TAKEN`] or [`NOT_READ`].
#[repr(C)]
pub struct Text {
    ptr: *const u8,
    len: usize,
}

impl Text {
    #[inline(always)]
    const fn none(why: usize) -> Text {
        Text {
            ptr: std::ptr::null(),
            len: why,
        }
    }
}

/// It is no string.
const NO_TEXT: usize = 0;
/// The [`Taking`] got it: the engine has it otherwise than as UTF-8.
const TAKEN: usize = 1;
/// The step failed.
const NOT_READ: usize = 2;

/// What the app gives the entry of a library, for as long as the process
/// runs. Its first two fields stay as they are in every version, and a later
/// one only adds to the end, so a library finds what it was made with.
#[repr(C)]
pub struct App {
    /// The latest version this nsh knows.
    abi: u32,
    /// The size of the table, in bytes.
    size: u32,
    /// Answers [`Question`] `question` about the app in `told`, and says how.
    ask: extern "C" fn(question: u32, told: *mut Told) -> u32,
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

/// What a call, or a task's `give`, reads and makes its values with: the
/// app's host, and a function of it for each step a large argument or result
/// takes for every value it has. They are compiled for the engine the host
/// is of ([`Steps::of`]), and those at [`Direct`] are the engine's own where
/// it has them: a library takes a step with the call that code built from
/// source takes it with. One that gives a value returns it, or [`tag::FAILED`],
/// of which [`Steps::why`] says more.
#[repr(C)]
pub struct Values {
    /// The first argument of the functions at [`Steps::direct`].
    engine: *mut c_void,
    /// The first argument of the others.
    host: *const c_void,
    steps: &'static Steps,
}

/// The steps an engine may have functions of its own for. They never unwind.
/// It stays as it is: another step goes to the end of [`Steps`].
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Direct {
    /// Item `at` of an array, owned.
    pub index: unsafe extern "C" fn(engine: *mut c_void, array: JsRaw, at: u32) -> JsRaw,
    /// Lets an owned value go.
    pub free: unsafe extern "C" fn(engine: *mut c_void, value: JsRaw),
    /// Makes a string of UTF-8.
    pub new_string: unsafe extern "C" fn(engine: *mut c_void, text: *const u8, len: usize) -> JsRaw,
    /// Makes an object.
    pub new_object: unsafe extern "C" fn(engine: *mut c_void) -> JsRaw,
    /// Makes an array of the `len` values at `items`, which it takes, also
    /// when it fails.
    pub new_array:
        unsafe extern "C" fn(engine: *mut c_void, len: c_int, items: *const JsRaw) -> JsRaw,
}

/// The functions of [`Values`]. A later version only adds to the end.
#[repr(C)]
struct Steps {
    /// The size of the table, in bytes.
    size: usize,
    direct: Direct,
    /// The field named by the text, owned.
    field: extern "C" fn(*const c_void, object: JsRaw, text: *const u8, len: usize) -> JsRaw,
    /// Sets the object's field named by the text to `value`, which it takes.
    /// 0: it failed.
    set_field: extern "C" fn(
        host: *const c_void,
        object: JsRaw,
        text: *const u8,
        len: usize,
        value: JsRaw,
    ) -> u32,
    /// The place in [`KINDS`] of a value that refers to something.
    kind: extern "C" fn(*const c_void, value: JsRaw) -> u32,
    /// A string, lent or given to `taking`.
    string: extern "C" fn(*const c_void, value: JsRaw, taking: *mut Taking) -> Text,
    /// Answers as [`App::ask`] with the error the last step that failed
    /// failed with.
    why: extern "C" fn(*const c_void, told: *mut Told) -> u32,
    /// Answers [`Question`] `question` about `value`. `with`, `text` and `len`
    /// are the question's.
    ask: extern "C" fn(
        host: *const c_void,
        question: u32,
        value: JsRaw,
        with: JsRaw,
        text: *const u8,
        len: usize,
        told: *mut Told,
    ) -> u32,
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
    /// The function in place `index` of the description, for `call`.
    function: extern "C" fn(index: u32) -> *const c_void,
    /// Calls a function, which reads the `given` values at `args` (borrowed)
    /// and makes its result with `values` until it returns. It returns the
    /// result, or [`tag::FAILED`] and writes `answer`: what it throws, or its
    /// task. `log` is the most detailed level the app logs (0: none).
    call: extern "C" fn(
        function: *const c_void,
        values: *const Values,
        args: *const JsRaw,
        given: usize,
        log: u32,
        answer: *mut Answer,
    ) -> JsRaw,
    /// Polls a task; one that answered is dropped all the same. `waking` is
    /// lent until this returns.
    poll: extern "C" fn(task: *mut Task, waking: *const Waking, log: u32) -> Answer,
    /// Makes the value of a task whose poll answered with one, with `values`,
    /// when JS receives it, and drops the task.
    give: extern "C" fn(task: Task, values: *const Values, log: u32) -> Answer,
    /// Drops a task, finished or not.
    drop_task: extern "C" fn(task: Task),
    /// Frees a buffer of an answer or the description.
    free: extern "C" fn(buffer: Buffer),
}

/// The C function a library exports.
pub type Entry = unsafe extern "C" fn(app: *const App) -> *const Library;

// --- Data ------------------------------------------------------------------------

/// JSON that crosses at once: the description, an error. Encoded as a tag
/// byte, then: a number as 8 bytes, a string as its length (4 bytes) and
/// itself, an array as its length and its items, an object as its length and
/// its keys, each before its value. All little-endian.
#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn len(&mut self, len: usize) {
        // Nothing JS holds is longer: its strings and arrays end before.
        let len = u32::try_from(len).expect("a value of less than 4 GB");
        self.0.extend_from_slice(&len.to_le_bytes());
    }

    fn key(&mut self, text: &str) {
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
                self.key(s);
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
                    self.key(key);
                    self.json(value);
                }
            }
        }
    }
}

/// A number of JSON as a [`JsonValue`] has it: whole ones as integers, `null`
/// for those JSON has not.
fn json_number(n: f64) -> JsonValue {
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        return JsonValue::from(n as i64);
    }
    serde_json::Number::from_f64(n).map_or(JsonValue::Null, JsonValue::Number)
}

/// What the app puts in a [`Building`]. The numbers stay.
mod part {
    pub(super) const NULL: u32 = 0;
    /// Of the word.
    pub(super) const BOOL: u32 = 1;
    /// Of the bits in the word.
    pub(super) const NUMBER: u32 = 2;
    /// The text at the address in the word.
    pub(super) const STRING: u32 = 3;
    /// Items follow, as many as the length says, then [`END`].
    pub(super) const ARRAY: u32 = 4;
    /// Fields follow, each a [`KEY`] and its value, then [`END`].
    pub(super) const OBJECT: u32 = 5;
    /// As [`STRING`].
    pub(super) const KEY: u32 = 6;
    pub(super) const END: u32 = 7;
}

/// The function of a [`Building`]: one [`part`], with its word and length.
type Put = extern "C" fn(building: *mut Building, part: u32, word: u64, len: usize);

/// The library's tree of JSON that the app walks, part by part: nothing holds
/// it twice.
#[repr(C)]
struct Building {
    put: Put,
    /// The arrays and objects that are not at their end.
    open: Vec<Open>,
    done: Option<JsonValue>,
}

enum Open {
    Array(Vec<JsonValue>),
    Object(serde_json::Map<String, JsonValue>, String),
}

impl Building {
    fn new() -> Building {
        Building {
            put,
            open: Vec::new(),
            done: None,
        }
    }

    #[inline(always)]
    fn value(&mut self, value: JsonValue) {
        match self.open.last_mut() {
            Some(Open::Array(items)) => items.push(value),
            Some(Open::Object(fields, key)) => {
                fields.insert(std::mem::take(key), value);
            }
            None => self.done = Some(value),
        }
    }
}

extern "C" fn put(building: *mut Building, part: u32, word: u64, len: usize) {
    // SAFETY: of the library, which waits for the answer.
    let building = unsafe { &mut *building };
    // SAFETY: asked of a part that is a `str` the app lends.
    let text = || unsafe {
        let bytes = std::slice::from_raw_parts(word as *const u8, len);
        std::str::from_utf8_unchecked(bytes).to_owned()
    };
    let value = match part {
        part::NULL => JsonValue::Null,
        part::BOOL => JsonValue::Bool(word != 0),
        part::NUMBER => json_number(f64::from_bits(word)),
        part::STRING => JsonValue::String(text()),
        part::ARRAY => return building.open.push(Open::Array(Vec::with_capacity(len))),
        part::OBJECT => {
            let fields = serde_json::Map::new();
            return building.open.push(Open::Object(fields, String::new()));
        }
        part::KEY => {
            if let Some(Open::Object(_, key)) = building.open.last_mut() {
                *key = text();
            }
            return;
        }
        _ => match building.open.pop() {
            Some(Open::Array(items)) => JsonValue::Array(items),
            Some(Open::Object(fields, _)) => JsonValue::Object(fields),
            None => return,
        },
    };
    building.value(value);
}

/// Where the app puts JSON for a library.
pub struct JsonOut {
    building: *mut Building,
    put: Put,
}

impl JsonOut {
    #[inline(always)]
    fn put(&mut self, part: u32, word: u64, len: usize) {
        (self.put)(self.building, part, word, len);
    }

    /// `null`.
    #[inline]
    pub fn null(&mut self) {
        self.put(part::NULL, 0, 0);
    }

    /// A boolean.
    #[inline]
    pub fn bool(&mut self, b: bool) {
        self.put(part::BOOL, u64::from(b), 0);
    }

    /// A number: `null` when it is not finite, as in JSON.
    #[inline]
    pub fn number(&mut self, n: f64) {
        self.put(part::NUMBER, n.to_bits(), 0);
    }

    /// A string.
    #[inline]
    pub fn string(&mut self, text: &str) {
        self.put(part::STRING, text.as_ptr() as u64, text.len());
    }

    /// An array, whose `len` items follow, then [`JsonOut::end`].
    #[inline]
    pub fn array(&mut self, len: usize) {
        self.put(part::ARRAY, 0, len);
    }

    /// An object, whose fields follow, each a [`JsonOut::key`] and its value,
    /// then [`JsonOut::end`].
    #[inline]
    pub fn object(&mut self) {
        self.put(part::OBJECT, 0, 0);
    }

    /// The name of a field.
    #[inline]
    pub fn key(&mut self, text: &str) {
        self.put(part::KEY, text.as_ptr() as u64, text.len());
    }

    /// Ends the last array or object that has not ended.
    #[inline]
    pub fn end(&mut self) {
        self.put(part::END, 0, 0);
    }

    fn json(&mut self, json: &JsonValue) {
        match json {
            JsonValue::Null => self.null(),
            JsonValue::Bool(b) => self.bool(*b),
            JsonValue::Number(n) => self.number(n.as_f64().unwrap_or(f64::NAN)),
            JsonValue::String(s) => self.string(s),
            JsonValue::Array(items) => {
                self.array(items.len());
                items.iter().for_each(|item| self.json(item));
                self.end();
            }
            JsonValue::Object(fields) => {
                self.object();
                for (key, value) in fields {
                    self.key(key);
                    self.json(value);
                }
                self.end();
            }
        }
    }
}

/// What an engine has for the calls of a library, so that a step costs there
/// what it costs in code built from source. One that has none of it gives the
/// copies [`JsHost`] makes.
pub trait Lend: JsHost {
    /// Whether its values are as they cross ([`tag`]). Those of one whose are
    /// not are all in the first word, and 0 in the second.
    const TAGGED: bool = false;
    /// Its own functions for these steps, of one that is [`Lend::TAGGED`].
    const DIRECT: Option<Direct> = None;

    /// What [`Lend::DIRECT`] get first.
    fn engine(&self) -> *mut c_void {
        std::ptr::null_mut()
    }

    /// The error of a [`Lend::DIRECT`] that failed.
    fn thrown(&self) -> PropError {
        malformed()
    }

    /// `host` as one of these, if it is one.
    ///
    /// # Safety
    ///
    /// The caller does not read the arguments of its call: how long they live
    /// is not known here.
    unsafe fn of<'a>(_host: &'a (dyn JsHost + 'a)) -> Option<&'a Self>
    where
        Self: Sized,
    {
        None
    }

    /// The arguments of the call, of one that is [`Lend::TAGGED`].
    fn args(&self) -> &[JsRaw] {
        &[]
    }

    /// Hands `take` what [`JsHost::string`] gives, or gives where it has it as
    /// UTF-8 until the next step. `None`: it is no string.
    fn lend_string(&self, v: JsRaw, take: &mut dyn FnMut(&[u8])) -> Option<Option<&[u8]>> {
        let text = self.string(v)?;
        take(text.as_bytes());
        Some(None)
    }

    /// Hands `take` what [`JsHost::bytes`] gives. False: it is none of it.
    fn lend_bytes(&self, v: JsRaw, take: &mut dyn FnMut(&[u8])) -> bool {
        self.bytes(v).map(|bytes| take(&bytes)).is_some()
    }

    /// [`JsHost::field`], of a library: it asks for the few names of its
    /// types over and over, from the same places.
    fn named_field(&self, v: JsRaw, name: &str) -> Result<JsRaw, PropError> {
        self.field(v, name)
    }

    /// [`JsHost::set_field`], as [`Lend::named_field`].
    fn set_named_field(&self, obj: JsRaw, name: &str, value: JsRaw) -> Result<(), PropError> {
        self.set_field(obj, name, value)
    }

    /// Puts what [`JsHost::to_json`] gives in `out`, without making the tree
    /// here too.
    fn put_json(&self, v: JsRaw, out: &mut JsonOut) -> Result<(), PropError> {
        out.json(&self.to_json(v)?);
        Ok(())
    }
}

impl Lend for dyn JsHost + '_ {}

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
                json_number(f64::from_le_bytes(bytes))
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
struct Called {
    before: bool,
    /// [`CALLED`] of this thread, which the guard stays on.
    called: *const Cell<bool>,
}

impl Called {
    #[inline]
    fn enter() -> Called {
        CALLED.with(|called| Called {
            before: called.replace(true),
            called,
        })
    }
}

impl Drop for Called {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: the thread's, which has nothing to drop and so is there
        // until the thread ends.
        unsafe { (*self.called).set(self.before) };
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
    /// What `ask` answers in the place it gets.
    #[inline]
    fn to(app: &'static App, ask: impl FnOnce(*mut Told) -> u32) -> Reply {
        let mut reply = Reply {
            app,
            how: NOTHING,
            told: Told::EMPTY,
        };
        reply.how = ask(&raw mut reply.told);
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
    Reply::to(app, |told| (app.ask)(question as u32, told)).some()
}

fn path_of_app(question: Question) -> Option<PathBuf> {
    Some(path_of(of_this_app(question)?.bytes()))
}

/// How far the manual clock of the engine that calls moved ([`crate::time`]);
/// `None` on the system's, and in what is no call of a library.
pub(crate) fn clock_elapsed() -> Option<Duration> {
    let called = CALLED.with(Cell::get);
    let reply = called.then(|| of_this_app(Question::ClockElapsed))??;
    Some(Duration::from_nanos(reply.told.value.0[0]))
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
    Some(reply.told.number)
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
        function,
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

/// What is in a [`Task`]: started by its first poll.
enum Running {
    Start(TaskStart),
    Future(ModuleFuture),
    /// What it gives, until the app takes it.
    Ready(Box<dyn ToJs>),
    Done,
}

const _: () = assert!(
    size_of::<Running>() <= size_of::<Task>() && align_of::<Running>() <= align_of::<Task>()
);

impl Running {
    fn into_task(self) -> Task {
        let mut task = Task::NONE;
        // SAFETY: there is room for one.
        unsafe { std::ptr::from_mut(&mut task).cast::<Running>().write(self) };
        task
    }

    /// # Safety
    ///
    /// [`Running::into_task`] of this library gave `task`, and the app lets it
    /// go.
    unsafe fn of(task: Task) -> Running {
        // SAFETY: the caller's word.
        unsafe { std::ptr::from_ref(&task).cast::<Running>().read() }
    }
}

extern "C" fn function(index: u32) -> *const c_void {
    let served = SERVED.get();
    let function = served.and_then(|served| served.functions.get(index as usize));
    function.map_or(std::ptr::null(), |f| std::ptr::from_ref(f).cast())
}

extern "C" fn call(
    function: *const c_void,
    values: *const Values,
    args: *const JsRaw,
    given: usize,
    log: u32,
    answer: *mut Answer,
) -> JsRaw {
    /// Apart: a call that gives a value has none of it.
    #[cold]
    #[inline(never)]
    fn instead(answer: *mut Answer, what: Result<Running, Thrown>) -> JsRaw {
        let what = match what {
            Ok(task) => Answer {
                kind: TASK,
                task: task.into_task(),
                ..Answer::PENDING
            },
            Err(thrown) => Answer::thrown(&thrown),
        };
        // SAFETY: the app's room for one.
        unsafe { answer.write(what) };
        FAILED
    }
    set_log_level(log);
    let _called = Called::enter();
    let called = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: what `function` gave, and the app's, which live until this
        // returns.
        let (function, values, args) = unsafe {
            (
                &*function.cast::<FunctionCall>(),
                &*values,
                std::slice::from_raw_parts(args, given),
            )
        };
        let host = LibraryHost { values, args };
        match function {
            FunctionCall::Sync(f) => match f(&host) {
                Ok(value) => value,
                Err(thrown) => instead(answer, Err(thrown)),
            },
            FunctionCall::Async(start) | FunctionCall::Start(start) => {
                instead(answer, start(&host).map(Running::Start))
            }
            FunctionCall::Op(_) | FunctionCall::Library(_) => instead(
                answer,
                Err("this function cannot run in a prebuilt nshm".into()),
            ),
        }
    }));
    called.unwrap_or_else(|payload| instead(answer, Err(panic_message(payload).into())))
}

/// A clone of the app's waker, as one of this library's.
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

/// The waker the app lends, as it is: most polls end without a clone of it.
///
/// # Safety
///
/// `waking` lives as long as the waker.
unsafe fn lent_waker(waking: *const Waking) -> Waker {
    static LENT: RawWakerVTable = RawWakerVTable::new(
        |waking| {
            // SAFETY: what this function got.
            let waking = unsafe { *waking.cast::<Waking>() };
            let data = (waking.clone)(waking.data);
            RawWaker::from(Arc::new(AppWaker(Waking { data, ..waking })))
        },
        wake_lent,
        wake_lent,
        |_| {},
    );
    unsafe fn wake_lent(waking: *const ()) {
        // SAFETY: what this function got.
        let waking = unsafe { &*waking.cast::<Waking>() };
        (waking.wake)(waking.data);
    }
    // SAFETY: a clone is an owned waker of its own, and dropping what is lent
    // does nothing.
    unsafe { Waker::new(waking.cast(), &LENT) }
}

extern "C" fn poll(task: *mut Task, waking: *const Waking, log: u32) -> Answer {
    set_log_level(log);
    let _called = Called::enter();
    // SAFETY: the app's, until this returns.
    let waker = unsafe { lent_waker(waking) };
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

extern "C" fn give(task: Task, values: *const Values, log: u32) -> Answer {
    set_log_level(log);
    let _called = Called::enter();
    // SAFETY: a task `call` made, which the app lets go.
    let task = unsafe { Running::of(task) };
    let given = catch_unwind(AssertUnwindSafe(|| {
        let Running::Ready(value) = task else {
            return Err("the task has no value".into());
        };
        // SAFETY: the app's, which live until this returns.
        let (values, args) = (unsafe { &*values }, &[][..]);
        let host = LibraryHost { values, args };
        Ok(Answer::value(value.to_js_value(&host)?.into_raw()))
    }));
    given
        .unwrap_or_else(|payload| Err(panic_message(payload).into()))
        .unwrap_or_else(|thrown: Thrown| Answer::thrown(&thrown))
}

extern "C" fn drop_task(task: Task) {
    // SAFETY: a task `call` made, dropped once.
    let task = unsafe { Running::of(task) };
    let _called = Called::enter();
    // The drop of what the author's code holds may panic.
    let _ = catch_unwind(AssertUnwindSafe(|| drop(task)));
}

/// The JS host the library's functions convert with: the app's of the call,
/// asked. Its values are the app's, and go to it as they are.
struct LibraryHost<'a> {
    values: &'a Values,
    /// The arguments of the call.
    args: &'a [JsRaw],
}

fn cannot(what: &str) -> PropError {
    PropError(format!("{what} cannot cross from a prebuilt nshm"))
}

/// `values` as a question points at them.
fn pointer_to(values: &[JsRaw]) -> JsRaw {
    JsRaw([values.as_ptr() as u64, values.len() as u64])
}

fn app() -> &'static App {
    APP.get().expect("the app gives its table before it calls")
}

impl LibraryHost<'_> {
    /// What a step gave.
    #[inline(always)]
    fn gave(&self, value: JsRaw) -> Result<JsRaw, PropError> {
        if tag_of(value) == tag::FAILED {
            return Err(self.refused());
        }
        Ok(value)
    }

    /// Why the app did not do the last step.
    #[cold]
    #[inline(never)]
    fn refused(&self) -> PropError {
        let Values { host, steps, .. } = *self.values;
        PropError(Reply::to(app(), |told| (steps.why)(host, told)).text())
    }

    fn about(&self, question: Question, v: JsRaw) -> Reply {
        self.ask(question, v, NO_VALUE, &[])
    }

    fn ask(&self, question: Question, v: JsRaw, with: JsRaw, text: &[u8]) -> Reply {
        Reply::to(app(), |told| {
            let Values { host, steps, .. } = *self.values;
            let (question, len) = (question as u32, text.len());
            (steps.ask)(host, question, v, with, text.as_ptr(), len, told)
        })
    }

    fn taken_of(&self, question: Question, v: JsRaw) -> Option<Vec<u8>> {
        let mut taking = Taking::new();
        let with = JsRaw([&raw mut taking as u64, 0]);
        self.ask(question, v, with, &[]).some()?;
        Some(taking.taken)
    }

    #[inline]
    fn array_of(&self, items: &[JsRaw]) -> Result<JsRaw, PropError> {
        let len = c_int::try_from(items.len()).map_err(|_| malformed())?;
        let Values { engine, steps, .. } = *self.values;
        // SAFETY: the engine's function, with what it gets first.
        self.gave(unsafe { (steps.direct.new_array)(engine, len, items.as_ptr()) })
    }

    /// `v`, with the items of its arrays in `items` until they are made.
    fn json_of(&self, v: &JsonValue, items: &mut Items<'_>) -> Result<JsRaw, PropError> {
        Ok(match v {
            JsonValue::Null => self.null(),
            JsonValue::Bool(b) => self.new_bool(*b),
            JsonValue::Number(n) => self.new_number(n.as_f64().unwrap_or(0.0)),
            JsonValue::String(s) => self.new_string(s)?,
            JsonValue::Array(array) => {
                let start = items.values.len();
                items.values.reserve_exact(array.len());
                for item in array {
                    let item = self.json_of(item, items)?;
                    items.values.push(item);
                }
                let made = self.array_of(&items.values[start..]);
                // The array's now.
                items.values.truncate(start);
                made?
            }
            JsonValue::Object(fields) => {
                let object = JsOwned::new(self, self.new_object()?);
                for (key, value) in fields {
                    let value = self.json_of(value, items)?;
                    self.set_field(object.get().raw(), key, value)?;
                }
                object.into_raw()
            }
        })
    }

    /// Has the app make a value.
    fn make(&self, question: Question, with: JsRaw, text: &[u8]) -> Result<JsRaw, PropError> {
        let reply = self.ask(question, NO_VALUE, with, text);
        Ok(reply.checked()?.told.value)
    }
}

/// Values a library owns, freed unless they are taken out.
struct Items<'a> {
    host: &'a LibraryHost<'a>,
    values: Vec<JsRaw>,
}

impl Drop for Items<'_> {
    fn drop(&mut self) {
        for value in &self.values {
            self.host.free(*value);
        }
    }
}

impl JsHost for LibraryHost<'_> {
    #[inline]
    fn kind(&self, v: JsRaw) -> JsKind {
        match tag_of(v) {
            tag::INT | tag::FLOAT => JsKind::Number,
            tag::UNDEFINED => JsKind::Undefined,
            tag::NULL => JsKind::Null,
            tag::BOOL => JsKind::Bool,
            tag::STRING => JsKind::String,
            _ => {
                let Values { host, steps, .. } = *self.values;
                let kind = KINDS.get((steps.kind)(host, v) as usize);
                kind.copied().unwrap_or(JsKind::Other)
            }
        }
    }

    #[inline]
    fn bool(&self, v: JsRaw) -> Option<bool> {
        (tag_of(v) == tag::BOOL).then_some(v.0[0] as u32 != 0)
    }

    #[inline]
    fn number(&self, v: JsRaw) -> Option<f64> {
        match tag_of(v) {
            tag::FLOAT => Some(f64::from_bits(v.0[0])),
            tag::INT => Some(f64::from(v.0[0] as i32)),
            _ => None,
        }
    }

    fn string(&self, v: JsRaw) -> Option<String> {
        if is_plain(v) {
            return None;
        }
        let Values { host, steps, .. } = *self.values;
        let mut taking = Taking::new();
        let Text { ptr, len } = (steps.string)(host, v, &raw mut taking);
        let bytes = match len {
            // SAFETY: lent until the next step.
            len if !ptr.is_null() => unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec(),
            NO_TEXT => return None,
            TAKEN => taking.taken,
            _ => panic!("{}", self.refused().0),
        };
        // SAFETY: the app lends a `str`.
        Some(unsafe { String::from_utf8_unchecked(bytes) })
    }

    fn bytes(&self, v: JsRaw) -> Option<Vec<u8>> {
        self.taken_of(Question::Bytes, v)
    }

    fn buffer(&self, v: JsRaw) -> Option<Vec<u8>> {
        self.taken_of(Question::Buffer, v)
    }

    fn date(&self, v: JsRaw) -> Option<f64> {
        Some(self.about(Question::Date, v).some()?.told.number)
    }

    fn class(&self, v: JsRaw) -> Option<JsClass> {
        let reply = self.about(Question::Class, v).some()?;
        Some(match reply.told.number as u32 {
            VIEW => JsClass::View(name(&reply.text())),
            place => CLASSES
                .get(place as usize)
                .copied()
                .unwrap_or(JsClass::Object),
        })
    }

    fn same_value(&self, a: JsRaw, b: JsRaw) -> bool {
        let reply = self.ask(Question::Same, a, b, &[]).some();
        reply.is_some_and(|reply| reply.told.number != 0.0)
    }

    fn len(&self, v: JsRaw) -> Result<Option<usize>, PropError> {
        let reply = self.about(Question::Len, v).checked()?;
        Ok(reply.some().map(|reply| reply.told.number as usize))
    }

    #[inline]
    fn index(&self, v: JsRaw, i: usize) -> Result<JsRaw, PropError> {
        let Values { engine, steps, .. } = *self.values;
        // SAFETY: the engine's function, with what it gets first.
        self.gave(unsafe { (steps.direct.index)(engine, v, i as u32) })
    }

    #[inline]
    fn field(&self, v: JsRaw, key: &str) -> Result<JsRaw, PropError> {
        let Values { host, steps, .. } = *self.values;
        self.gave((steps.field)(host, v, key.as_ptr(), key.len()))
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
        let reply = self.ask(Question::Invoke, v, pointer_to(args), name.as_bytes());
        Ok(reply.checked()?.told.value)
    }

    fn to_json(&self, v: JsRaw) -> Result<JsonValue, PropError> {
        let mut building = Building::new();
        let with = JsRaw([&raw mut building as u64, 0]);
        self.ask(Question::Json, v, with, &[]).checked()?;
        building.done.ok_or_else(malformed)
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

    #[inline]
    fn free(&self, v: JsRaw) {
        if !is_plain(v) {
            let Values { engine, steps, .. } = *self.values;
            // SAFETY: the engine's function, with what it gets first.
            unsafe { (steps.direct.free)(engine, v) };
        }
    }

    fn undefined(&self) -> JsRaw {
        UNDEFINED
    }

    fn null(&self) -> JsRaw {
        tagged(0, tag::NULL)
    }

    fn new_bool(&self, b: bool) -> JsRaw {
        tagged(u64::from(b), tag::BOOL)
    }

    /// A whole one as an integer, which JS indexes an array with faster, as
    /// from source.
    #[inline]
    fn new_number(&self, n: f64) -> JsRaw {
        let whole = n as i32;
        if f64::from(whole).to_bits() == n.to_bits() {
            return tagged(u64::from(whole as u32), tag::INT);
        }
        tagged(n.to_bits(), tag::FLOAT)
    }

    fn new_date(&self, millis: f64) -> Result<JsRaw, PropError> {
        self.make(Question::NewDate, JsRaw([millis.to_bits(), 0]), &[])
    }

    #[inline]
    fn new_string(&self, s: &str) -> Result<JsRaw, PropError> {
        let Values { engine, steps, .. } = *self.values;
        // SAFETY: the engine's function, with what it gets first.
        self.gave(unsafe { (steps.direct.new_string)(engine, s.as_ptr(), s.len()) })
    }

    fn new_bytes(&self, bytes: &[u8]) -> Result<JsRaw, PropError> {
        self.make(Question::NewBytes, NO_VALUE, bytes)
    }

    fn new_array(&self, items: Vec<JsRaw>) -> Result<JsRaw, PropError> {
        self.array_of(&items)
    }

    #[inline]
    fn new_object(&self) -> Result<JsRaw, PropError> {
        let Values { engine, steps, .. } = *self.values;
        // SAFETY: the engine's function, with what it gets first.
        self.gave(unsafe { (steps.direct.new_object)(engine) })
    }

    #[inline]
    fn set_field(&self, obj: JsRaw, key: &str, value: JsRaw) -> Result<(), PropError> {
        let Values { host, steps, .. } = *self.values;
        match (steps.set_field)(host, obj, key.as_ptr(), key.len(), value) {
            0 => Err(self.refused()),
            _ => Ok(()),
        }
    }

    /// Made value by value: there is no second copy of it.
    fn json(&self, v: &JsonValue) -> Result<JsRaw, PropError> {
        let values = Vec::new();
        self.json_of(v, &mut Items { host: self, values })
    }

    fn wrap(&self, _instance: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
        Err(cannot("an instance of a class"))
    }

    #[inline]
    fn arg(&self, i: usize) -> JsRaw {
        self.args.get(i).copied().unwrap_or(UNDEFINED)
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

/// Answers in `told` with what `answer` does: [`VALUE`], [`NOTHING`] where it
/// finds nothing, or [`ERROR`], also of a panic, which must not unwind into
/// the library.
#[inline(always)]
fn answer(told: *mut Told, answer: impl FnOnce(&mut Told) -> Result<Option<()>, PropError>) -> u32 {
    // SAFETY: the library's, for this answer.
    let told = unsafe { &mut *told };
    match catch_unwind(AssertUnwindSafe(|| answer(told))) {
        Ok(Ok(Some(()))) => VALUE,
        Ok(Ok(None)) => NOTHING,
        Ok(Err(refused)) => refuse(told, refused.0),
        Err(payload) => refuse(told, panic_message(payload)),
    }
}

#[cold]
fn refuse(told: &mut Told, error: String) -> u32 {
    told.buffer = Buffer::of(error.into_bytes());
    ERROR
}

fn question_of(question: u32) -> Result<Question, PropError> {
    let question = QUESTIONS.get(question as usize).copied();
    question.ok_or_else(|| PropError("a prebuilt nshm asks what this nsh does not know".to_owned()))
}

extern "C" fn ask(question: u32, told: *mut Told) -> u32 {
    answer(told, |told| Ok(about_app(question_of(question)?, told)))
}

/// The text at `ptr`, which lives until the answer.
///
/// # Safety
///
/// `len` bytes of the library's are there.
#[inline(always)]
unsafe fn text_at<'a>(ptr: *const u8, len: usize) -> Result<&'a str, PropError> {
    // SAFETY: the caller's word.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes).map_err(|_| malformed())
}

/// A host while a library's call reads and makes its values.
struct Lending<'a, H: ?Sized> {
    host: &'a H,
    /// What the last step that failed failed with, until the library asks
    /// ([`Steps::why`]); nothing of one of the engine's own, whose error the
    /// host has.
    error: Cell<Option<String>>,
}

impl<H: Lend + ?Sized> Lending<'_, H> {
    /// Takes a step; `failed` is what it gives when it fails, also by a panic,
    /// which must not unwind into the library.
    #[inline(always)]
    fn step<R>(&self, failed: R, step: impl FnOnce(&H) -> Result<R, PropError>) -> R {
        let error = match catch_unwind(AssertUnwindSafe(|| step(self.host))) {
            Ok(Ok(done)) => return done,
            Ok(Err(error)) => error.0,
            Err(payload) => panic_message(payload),
        };
        self.error.set(Some(error));
        failed
    }

    /// For a library, while this lends. `TAGGED`: the values of the host are
    /// as they cross.
    #[inline(always)]
    fn values<const TAGGED: bool>(&self) -> Values {
        let host = std::ptr::from_ref(self).cast::<c_void>();
        Values {
            engine: match H::DIRECT {
                Some(_) => self.host.engine(),
                None => host.cast_mut(),
            },
            host,
            steps: const { &Steps::of::<H, TAGGED>() },
        }
    }
}

impl Steps {
    const fn of<H: Lend + ?Sized, const TAGGED: bool>() -> Steps {
        /// What [`Lending::values`] gave.
        ///
        /// # Safety
        ///
        /// `host` is of an `H`, in whose call the library takes a step.
        #[inline(always)]
        unsafe fn lending<'a, H: Lend + ?Sized>(host: *const c_void) -> &'a Lending<'a, H> {
            // SAFETY: the caller's word.
            unsafe { &*host.cast() }
        }

        /// An owned value of the host, as it crosses.
        #[inline(always)]
        fn give<H: Lend + ?Sized, const TAGGED: bool>(host: &H, v: JsRaw) -> JsRaw {
            if TAGGED { v } else { given(host, v) }
        }

        unsafe extern "C" fn index<H: Lend + ?Sized, const TAGGED: bool>(
            host: *mut c_void,
            array: JsRaw,
            at: u32,
        ) -> JsRaw {
            // SAFETY: this table's host.
            unsafe { lending::<H>(host) }.step(FAILED, |host| {
                let item =
                    lent::<H, TAGGED, _>(host, array, |array| host.index(array, at as usize));
                Ok(give::<H, TAGGED>(host, item?))
            })
        }
        unsafe extern "C" fn free<H: Lend + ?Sized, const TAGGED: bool>(
            host: *mut c_void,
            value: JsRaw,
        ) {
            // SAFETY: this table's host.
            unsafe { lending::<H>(host) }.step((), |host| {
                host.free(if TAGGED { value } else { arrived(host, value) });
                Ok(())
            });
        }
        unsafe extern "C" fn new_string<H: Lend + ?Sized, const TAGGED: bool>(
            host: *mut c_void,
            text: *const u8,
            len: usize,
        ) -> JsRaw {
            // SAFETY: this table's host.
            unsafe { lending::<H>(host) }.step(FAILED, |host| {
                // SAFETY: the library's string.
                let made = host.new_string(unsafe { text_at(text, len) }?)?;
                Ok(give::<H, TAGGED>(host, made))
            })
        }
        unsafe extern "C" fn new_object<H: Lend + ?Sized, const TAGGED: bool>(
            host: *mut c_void,
        ) -> JsRaw {
            // SAFETY: this table's host.
            unsafe { lending::<H>(host) }.step(FAILED, |host| {
                Ok(give::<H, TAGGED>(host, host.new_object()?))
            })
        }
        unsafe extern "C" fn new_array<H: Lend + ?Sized, const TAGGED: bool>(
            host: *mut c_void,
            len: c_int,
            items: *const JsRaw,
        ) -> JsRaw {
            // SAFETY: this table's host.
            unsafe { lending::<H>(host) }.step(FAILED, |host| {
                // SAFETY: the library's values.
                let items = unsafe { std::slice::from_raw_parts(items, len as usize) };
                let items = items.iter();
                let items = items.map(|v| if TAGGED { *v } else { arrived(host, *v) });
                Ok(give::<H, TAGGED>(host, host.new_array(items.collect())?))
            })
        }
        extern "C" fn field<H: Lend + ?Sized, const TAGGED: bool>(
            host: *const c_void,
            object: JsRaw,
            text: *const u8,
            len: usize,
        ) -> JsRaw {
            // SAFETY: this table's host.
            unsafe { lending::<H>(host) }.step(FAILED, |host| {
                // SAFETY: the field's name.
                let key = unsafe { text_at(text, len) }?;
                let value =
                    lent::<H, TAGGED, _>(host, object, |object| host.named_field(object, key));
                Ok(give::<H, TAGGED>(host, value?))
            })
        }
        extern "C" fn set_field<H: Lend + ?Sized, const TAGGED: bool>(
            host: *const c_void,
            object: JsRaw,
            text: *const u8,
            len: usize,
            value: JsRaw,
        ) -> u32 {
            // SAFETY: this table's host.
            unsafe { lending::<H>(host) }.step(0, |host| {
                // SAFETY: the field's name.
                let key = unsafe { text_at(text, len) }?;
                let value = if TAGGED { value } else { arrived(host, value) };
                lent::<H, TAGGED, _>(host, object, |object| {
                    host.set_named_field(object, key, value)
                })?;
                Ok(1)
            })
        }
        extern "C" fn kind<H: Lend + ?Sized, const TAGGED: bool>(
            host: *const c_void,
            value: JsRaw,
        ) -> u32 {
            // SAFETY: this table's host.
            unsafe { lending::<H>(host) }.step(KINDS.len() as u32, |host| {
                Ok(lent::<H, TAGGED, _>(host, value, |v| {
                    place_of(host.kind(v))
                }))
            })
        }
        extern "C" fn string<H: Lend + ?Sized, const TAGGED: bool>(
            host: *const c_void,
            value: JsRaw,
            taking: *mut Taking,
        ) -> Text {
            // SAFETY: this table's host.
            unsafe { lending::<H>(host) }.step(Text::none(NOT_READ), |host| {
                // Not a value of none, which would go with its text.
                let value = if TAGGED {
                    value
                } else {
                    JsRaw([value.0[0], 0])
                };
                Ok(
                    match host.lend_string(value, &mut |lent| give_to(taking, lent)) {
                        Some(Some(text)) => Text {
                            ptr: text.as_ptr(),
                            len: text.len(),
                        },
                        Some(None) => Text::none(TAKEN),
                        None => Text::none(NO_TEXT),
                    },
                )
            })
        }
        extern "C" fn why<H: Lend + ?Sized>(host: *const c_void, told: *mut Told) -> u32 {
            answer(told, |_| {
                // SAFETY: this table's host.
                let lending = unsafe { lending::<H>(host) };
                let error = lending.error.take().map(PropError);
                Err(error.unwrap_or_else(|| lending.host.thrown()))
            })
        }
        extern "C" fn ask<H: Lend + ?Sized, const TAGGED: bool>(
            host: *const c_void,
            question: u32,
            value: JsRaw,
            with: JsRaw,
            text: *const u8,
            len: usize,
            told: *mut Told,
        ) -> u32 {
            answer(told, |told| {
                // SAFETY: this table's host.
                let host = unsafe { lending::<H>(host) }.host;
                let question = question_of(question)?;
                // SAFETY: bytes of the library's, which live until this
                // returns.
                let text = unsafe { std::slice::from_raw_parts(text, len) };
                lent::<H, TAGGED, _>(host, value, |value| {
                    about_value::<H, TAGGED>(host, question, value, with, text, told)
                })
            })
        }
        Steps {
            size: size_of::<Steps>(),
            direct: match H::DIRECT {
                Some(direct) => direct,
                None => Direct {
                    index: index::<H, TAGGED>,
                    free: free::<H, TAGGED>,
                    new_string: new_string::<H, TAGGED>,
                    new_object: new_object::<H, TAGGED>,
                    new_array: new_array::<H, TAGGED>,
                },
            },
            field: field::<H, TAGGED>,
            set_field: set_field::<H, TAGGED>,
            kind: kind::<H, TAGGED>,
            string: string::<H, TAGGED>,
            why: why::<H>,
            ask: ask::<H, TAGGED>,
        }
    }
}

/// Lends `bytes` to what the library takes them with.
fn give_to(taking: *mut Taking, bytes: &[u8]) {
    // SAFETY: the library's, which waits for the answer.
    unsafe { ((*taking).take)(taking, bytes.as_ptr(), bytes.len()) };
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
            told.value.0[0] = clock()?.0.as_nanos() as u64;
            return Some(());
        }
        Question::ClockUnix => {
            told.number = clock()?.1;
            return Some(());
        }
        _ => return None,
    };
    told.buffer = Buffer::of(bytes_of(path));
    Some(())
}

/// The answer to one about value `v` of `host`, or to make one, of what has
/// no step of its own.
fn about_value<H: Lend + ?Sized, const TAGGED: bool>(
    host: &H,
    question: Question,
    v: JsRaw,
    with: JsRaw,
    text: &[u8],
    told: &mut Told,
) -> Result<Option<()>, PropError> {
    // SAFETY: asked of a question whose `with` points at values, which live
    // until this returns.
    let values =
        || unsafe { std::slice::from_raw_parts(with.0[0] as *const JsRaw, with.0[1] as usize) };
    let arrive = |v: &JsRaw| if TAGGED { *v } else { arrived(host, *v) };
    let give = |v| if TAGGED { v } else { given(host, v) };
    let mut hand = |bytes: &[u8]| give_to(with.0[0] as *mut Taking, bytes);
    match question {
        Question::Bytes => return Ok(host.lend_bytes(v, &mut hand).then_some(())),
        Question::Buffer => return Ok(host.buffer(v).map(|bytes| hand(&bytes))),
        Question::Date => match host.date(v) {
            Some(date) => told.number = date,
            None => return Ok(None),
        },
        Question::Len => match host.len(v)? {
            Some(len) => told.number = len as f64,
            None => return Ok(None),
        },
        Question::Keys => {
            let keys = host.keys(v)?;
            let mut out = Writer::default();
            out.len(keys.len());
            for key in keys {
                out.key(&key);
            }
            told.buffer = Buffer::of(out.0);
        }
        Question::Json => {
            let building = with.0[0] as *mut Building;
            // SAFETY: the library's, which waits for the answer.
            let put = unsafe { (*building).put };
            host.put_json(v, &mut JsonOut { building, put })?;
        }
        Question::Describe => told.buffer = Buffer::of(host.describe(v).into_bytes()),
        Question::Class => {
            let Some(class) = host.class(v) else {
                return Ok(None);
            };
            told.number = f64::from(match class {
                JsClass::View(name) => {
                    told.buffer = Buffer::of(name.into());
                    VIEW
                }
                // One that is not in the list yet says nothing a library
                // would know.
                _ => CLASSES.iter().position(|c| *c == class).unwrap_or(0) as u32,
            });
        }
        Question::Same => {
            let same = lent::<H, TAGGED, _>(host, with, |with| host.same_value(v, with));
            told.number = f64::from(same);
        }
        Question::Iterate => {
            let Some(values) = host.iterate(v)? else {
                return Ok(None);
            };
            let words = values.into_iter().flat_map(|value| give(value).0);
            told.buffer = Buffer::of(words.flat_map(u64::to_ne_bytes).collect());
        }
        Question::Invoke => {
            let name = std::str::from_utf8(text).map_err(|_| malformed())?;
            let args: Vec<_> = values().iter().map(arrive).collect();
            let result = host.invoke(v, name, &args);
            if !TAGGED {
                let made = values().iter().zip(args).filter(|(v, _)| is_plain(**v));
                made.for_each(|(_, made)| host.free(made));
            }
            told.value = give(result?);
        }
        Question::NewDate => told.value = give(host.new_date(f64::from_bits(with.0[0]))?),
        Question::NewBytes => told.value = give(host.new_bytes(text)?),
        // `about_app` answers the others.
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
    /// What the library calls it by.
    function: *const c_void,
    /// How many parameters it has.
    params: usize,
    /// It gives a promise.
    is_async: bool,
    /// [`instead`], by a pointer: a runner linked without a library has no
    /// [`registry`], so the linker drops what a call takes too.
    instead: fn(&'static Library, Answer, Give) -> Result<TaskStart, Thrown>,
}

// SAFETY: a table of functions that a library never changes; its functions
// run on any thread (a task stays on the thread that made it).
unsafe impl Send for LibraryFunction {}
// SAFETY: as above.
unsafe impl Sync for LibraryFunction {}

impl LibraryFunction {
    /// Whether JS gets a promise.
    #[inline]
    pub fn is_async(&self) -> bool {
        self.is_async
    }

    /// Calls one that is not [`Self::is_async`] with the arguments of `host`'s
    /// call: its value, owned.
    #[inline(always)]
    pub fn value<H: Lend>(&self, host: &H) -> Result<JsRaw, Thrown> {
        #[cold]
        #[inline(never)]
        fn thrown(f: &LibraryFunction, answer: Answer, give: Give) -> Thrown {
            match (f.instead)(f.library, answer, give) {
                Ok(_) => "the prebuilt nshm answered with a task where a value was expected".into(),
                Err(thrown) => thrown,
            }
        }
        self.run(host, Ok, |answer| {
            Err(thrown(self, answer, give_to_js::<H>))
        })
    }

    /// Calls one that [`Self::is_async`], as [`Self::value`]: the start of its
    /// task.
    pub fn task<H: Lend>(&self, host: &H) -> Result<TaskStart, Thrown> {
        self.run(
            host,
            |value| {
                host.free(value);
                Err("the prebuilt nshm answered at once where a task was expected".into())
            },
            |answer| (self.instead)(self.library, answer, give_to_js::<H>),
        )
    }

    /// Calls it: `gave` gets its value, or `instead` what it answered.
    #[inline(always)]
    fn run<H: Lend, R>(
        &self,
        host: &H,
        gave: impl FnOnce(JsRaw) -> R,
        instead: impl FnOnce(Answer) -> R,
    ) -> R {
        let lending = Lending {
            host,
            error: Cell::new(None),
        };
        let crossed: Vec<JsRaw>;
        let (values, args) = if H::TAGGED {
            (lending.values::<true>(), host.args())
        } else {
            let args = (0..self.params).map(|i| crossing(host, host.arg(i)));
            crossed = args.collect();
            (lending.values::<false>(), &*crossed)
        };
        let log = log::max_level() as u32;
        let mut answer = MaybeUninit::uninit();
        let value = (self.library.call)(
            self.function,
            &values,
            args.as_ptr(),
            args.len(),
            log,
            answer.as_mut_ptr(),
        );
        if tag_of(value) == tag::FAILED {
            // SAFETY: a call that gives no value writes the answer.
            return instead(unsafe { answer.assume_init() });
        }
        gave(if H::TAGGED {
            value
        } else {
            arrived(host, value)
        })
    }
}

/// What a call gives in place of a value: the start of its task, or what it
/// throws.
fn instead(library: &'static Library, answer: Answer, give: Give) -> Result<TaskStart, Thrown> {
    if answer.kind != TASK {
        return Err(error_of(library, answer.buffer));
    }
    let task = LibraryTask {
        library,
        give,
        task: Some(answer.task),
    };
    Ok(Box::new(move || Box::pin(task)))
}

/// The value of an answer, or what it throws.
#[inline]
fn value_of(library: &'static Library, answer: Answer) -> Result<JsRaw, Thrown> {
    match answer.kind {
        VALUE => Ok(answer.value),
        ERROR => Err(error_of(library, answer.buffer)),
        _ => Err(malformed().into()),
    }
}

#[cold]
fn error_of(library: &'static Library, buffer: Buffer) -> Thrown {
    let bytes = Bytes { library, buffer };
    match decode(bytes.as_slice()) {
        Ok(json) => thrown_of(&json),
        Err(malformed) => malformed.into(),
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

/// Has a library make the value of a task that ended, for the host JS gets it
/// from: [`give_to_js`] of the host that called, whose engine that is.
type Give = fn(&'static Library, Task, &dyn JsHost) -> Result<JsRaw, Thrown>;

fn give_to_js<H: Lend>(
    library: &'static Library,
    task: Task,
    host: &dyn JsHost,
) -> Result<JsRaw, Thrown> {
    fn give<H: Lend + ?Sized, const TAGGED: bool>(
        library: &'static Library,
        task: Task,
        host: &H,
    ) -> Result<JsRaw, Thrown> {
        let error = Cell::new(None);
        let values = Lending { host, error };
        let answer = (library.give)(task, &values.values::<TAGGED>(), log::max_level() as u32);
        let value = value_of(library, answer)?;
        Ok(if TAGGED { value } else { arrived(host, value) })
    }
    // SAFETY: a library gets no arguments with `give`.
    match (unsafe { H::of(host) }, H::TAGGED) {
        (Some(host), true) => give::<H, true>(library, task, host),
        (Some(host), false) => give::<H, false>(library, task, host),
        (None, true) => give::<dyn JsHost, true>(library, task, host),
        (None, false) => give::<dyn JsHost, false>(library, task, host),
    }
}

/// A library's task, polled by the app's executor.
struct LibraryTask {
    library: &'static Library,
    give: Give,
    /// Nothing once what it gives took it over.
    task: Option<Task>,
}

/// What a task gives: made when JS receives it, as from source.
struct Given(LibraryTask);

impl ToJs for Given {
    fn to_js_value<'a>(
        mut self: Box<Self>,
        host: &'a dyn JsHost,
    ) -> Result<JsOwned<'a>, PropError> {
        let task = self.0.task.take().expect("a task gives once");
        let value = (self.0.give)(self.0.library, task, host);
        let value = value.map_err(|e| PropError(e.message().to_owned()))?;
        Ok(JsOwned::new(host, value))
    }
}

extern "C" fn wake(waker: *const c_void) {
    // SAFETY: the waker `LibraryTask::poll` lends, or one `clone_waker` boxed,
    // which lives until the library drops it.
    unsafe { &*waker.cast::<Waker>() }.wake_by_ref();
}

extern "C" fn clone_waker(waker: *const c_void) -> *const c_void {
    // SAFETY: as above.
    let waker = unsafe { &*waker.cast::<Waker>() };
    Box::into_raw(Box::new(waker.clone())).cast_const().cast()
}

extern "C" fn drop_waker(waker: *const c_void) {
    // SAFETY: one `clone_waker` boxed, which the library drops once.
    drop(unsafe { Box::from_raw(waker.cast_mut().cast::<Waker>()) });
}

impl Future for LibraryTask {
    type Output = super::JsResult;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let LibraryTask {
            library,
            give,
            task,
        } = &mut *self;
        let running = task.as_mut().expect("the task ended already");
        let waking = Waking {
            data: std::ptr::from_ref(cx.waker()).cast(),
            clone: clone_waker,
            wake,
            drop: drop_waker,
        };
        let answer = (library.poll)(running, &waking, log::max_level() as u32);
        if answer.kind == PENDING {
            return Poll::Pending;
        }
        let (library, give) = (*library, *give);
        Poll::Ready(value_of(library, answer).map(|_| {
            let task = task.take();
            let task = LibraryTask {
                library,
                give,
                task,
            };
            Box::new(Given(task)) as Box<dyn ToJs>
        }))
    }
}

impl Drop for LibraryTask {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            (self.library.drop_task)(task);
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
                function: (library.function)(*index),
                params,
                is_async,
                instead,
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
