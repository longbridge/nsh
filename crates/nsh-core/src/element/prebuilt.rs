//! Libraries built from a Rust nshm on its author's machine, which an app
//! links or loads without Rust.
//!
//! The library holds the nshm and its own copy of `nsh-core`, whatever
//! release that is, so nothing of Rust crosses between it and the app: one C
//! function returns a [`Library`], a table of C functions, and values cross
//! as bytes in the encoding below ([`Node`]). A later release of nsh reads
//! the libraries of the earlier ones: a change to the table or the encoding
//! takes a new [`ABI`], and the old ones stay readable.
//!
//! What works is a function that takes and returns data. The library's
//! `nsh-core` has no running app, so components, classes, signals, callbacks
//! and a [`super::ModuleCx`] cannot cross: [`source_only`] names them, and
//! `nsh` refuses to make the library. A function that asks for the app in
//! its body (a dialog, the clipboard) fails when it is called, saying why.
//!
//! For nsh's tools and generated code; all of it may change.

use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    rc::Rc,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};

use super::{
    CallbackHandle, ClassInstance, Constant, ConstantValue, ErrorClass, ErrorFields, FunctionCall,
    FunctionKind, FunctionSpec, JsClass, JsHost, JsKind, JsOwned, JsRaw, ModuleFuture, ModuleSpec,
    PropError, Registry, SetCrate, TaskStart, Thrown, ToJs, panic_message,
};
use crate::{JsonValue, NodeId};

/// The version of the table and the encoding this nsh-core makes, and the
/// latest it reads.
pub const ABI: u32 = 1;

/// The first version this nsh-core still reads.
pub const OLDEST: u32 = 1;

/// Values nested deeper than this do not cross (an object holding itself).
const MAX_DEPTH: usize = 256;

// --- The table ------------------------------------------------------------------

/// Bytes the library allocated, which its [`Library::free`] takes back.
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
}

/// What a call or a poll answers: [`VALUE`] and [`ERROR`] with a buffer,
/// [`TASK`] with a task, [`PENDING`] with neither.
#[repr(C)]
pub struct Answer {
    kind: u32,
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
        buffer: Buffer::EMPTY,
        task: std::ptr::null_mut(),
    };

    fn of(result: Result<Rc<Node>, Thrown>) -> Answer {
        let (kind, node) = match result {
            Ok(node) => (VALUE, node),
            Err(thrown) => (ERROR, thrown_node(&thrown)),
        };
        Answer {
            kind,
            buffer: Buffer::of(encode(&node)),
            task: std::ptr::null_mut(),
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
    /// Calls function `function` (its place in the description) with its
    /// arguments, an encoded array.
    call: extern "C" fn(function: u32, args: *const u8, len: usize) -> Answer,
    /// Polls a task; one that answered is dropped all the same.
    poll: extern "C" fn(task: *mut c_void, waking: Waking) -> Answer,
    /// Drops a task, finished or not.
    drop_task: extern "C" fn(task: *mut c_void),
    /// Frees a buffer of an answer or the description.
    free: extern "C" fn(buffer: Buffer),
}

/// The C function a library exports.
pub type Entry = unsafe extern "C" fn() -> *const Library;

// --- Values ---------------------------------------------------------------------

/// A value as it crosses: what JS data is, apart from its VM.
///
/// Encoded as a tag byte, then: a number or a date as 8 bytes, a string or
/// bytes as their length (4 bytes) and themselves, an array as its length
/// and its items, an object as its length and its keys, each before its
/// value. All little-endian.
#[derive(Clone, Debug, PartialEq)]
enum Node {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    /// A `Uint8Array`.
    Bytes(Vec<u8>),
    /// A `Date`, in milliseconds since the Unix epoch.
    Date(f64),
    Array(Vec<Rc<Node>>),
    Object(Vec<(String, Rc<Node>)>),
    /// A value that is no data (a function, an instance of a class), by the
    /// text errors show for it.
    Opaque(JsKind, String),
}

const OPAQUE: [JsKind; 3] = [JsKind::Function, JsKind::Object, JsKind::Other];

impl Node {
    fn text(text: &str) -> Rc<Node> {
        Rc::new(Node::String(text.to_owned()))
    }

    fn field(&self, key: &str) -> Option<&Rc<Node>> {
        match self {
            Node::Object(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn str(&self, key: &str) -> Option<&str> {
        match &**self.field(key)? {
            Node::String(text) => Some(text),
            _ => None,
        }
    }

    fn flag(&self, key: &str) -> bool {
        self.field(key)
            .is_some_and(|node| **node == Node::Bool(true))
    }

    fn items(&self, key: &str) -> &[Rc<Node>] {
        match self.field(key).map(|node| &**node) {
            Some(Node::Array(items)) => items,
            _ => &[],
        }
    }

    fn to_json(&self) -> JsonValue {
        match self {
            Node::Undefined | Node::Null | Node::Opaque(JsKind::Function | JsKind::Other, _) => {
                JsonValue::Null
            }
            Node::Bool(b) => JsonValue::Bool(*b),
            // As the app's host reads one.
            Node::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => JsonValue::from(*n as i64),
            Node::Number(n) => {
                serde_json::Number::from_f64(*n).map_or(JsonValue::Null, JsonValue::Number)
            }
            Node::String(s) => JsonValue::String(s.clone()),
            Node::Bytes(bytes) => JsonValue::Object(
                bytes
                    .iter()
                    .enumerate()
                    .map(|(i, b)| (i.to_string(), JsonValue::from(*b)))
                    .collect(),
            ),
            Node::Date(_) | Node::Opaque(..) => JsonValue::Object(Default::default()),
            Node::Array(items) => {
                JsonValue::Array(items.iter().map(|item| item.to_json()).collect())
            }
            Node::Object(fields) => JsonValue::Object(
                fields
                    .iter()
                    .filter(|(_, value)| {
                        !matches!(
                            **value,
                            Node::Undefined | Node::Opaque(JsKind::Function | JsKind::Other, _)
                        )
                    })
                    .map(|(key, value)| (key.clone(), value.to_json()))
                    .collect(),
            ),
        }
    }
}

fn node_of_json(json: &JsonValue) -> Rc<Node> {
    Rc::new(match json {
        JsonValue::Null => Node::Null,
        JsonValue::Bool(b) => Node::Bool(*b),
        JsonValue::Number(n) => Node::Number(n.as_f64().unwrap_or(f64::NAN)),
        JsonValue::String(s) => Node::String(s.clone()),
        JsonValue::Array(items) => Node::Array(items.iter().map(node_of_json).collect()),
        JsonValue::Object(fields) => Node::Object(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), node_of_json(value)))
                .collect(),
        ),
    })
}

fn object<const N: usize>(fields: [(&str, Rc<Node>); N]) -> Rc<Node> {
    Rc::new(Node::Object(
        fields.map(|(key, value)| (key.to_owned(), value)).into(),
    ))
}

/// The bytes of a value.
#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn len(&mut self, len: usize) {
        // Nothing JS holds is longer: its strings and arrays end before.
        let len = u32::try_from(len).expect("a value of less than 4 GB");
        self.0.extend_from_slice(&len.to_le_bytes());
    }

    fn bytes(&mut self, tag: u8, bytes: &[u8]) {
        self.0.push(tag);
        self.len(bytes.len());
        self.0.extend_from_slice(bytes);
    }

    fn number(&mut self, tag: u8, n: f64) {
        self.0.push(tag);
        self.0.extend_from_slice(&n.to_le_bytes());
    }

    fn list(&mut self, tag: u8, len: usize) {
        self.0.push(tag);
        self.len(len);
    }

    fn key(&mut self, key: &str) {
        self.len(key.len());
        self.0.extend_from_slice(key.as_bytes());
    }

    fn opaque(&mut self, kind: JsKind, text: &str) {
        let at = OPAQUE.iter().position(|k| *k == kind).unwrap_or(1);
        self.bytes(10 + at as u8, text.as_bytes());
    }

    fn node(&mut self, node: &Node) {
        match node {
            Node::Undefined => self.0.push(0),
            Node::Null => self.0.push(1),
            Node::Bool(false) => self.0.push(2),
            Node::Bool(true) => self.0.push(3),
            Node::Number(n) => self.number(4, *n),
            Node::String(s) => self.bytes(5, s.as_bytes()),
            Node::Bytes(bytes) => self.bytes(6, bytes),
            Node::Date(millis) => self.number(7, *millis),
            Node::Array(items) => {
                self.list(8, items.len());
                for item in items {
                    self.node(item);
                }
            }
            Node::Object(fields) => {
                self.list(9, fields.len());
                for (key, value) in fields {
                    self.key(key);
                    self.node(value);
                }
            }
            Node::Opaque(kind, text) => self.opaque(*kind, text),
        }
    }

    /// Value `v` of `host`, read as the library's conversions may.
    fn value(&mut self, host: &dyn JsHost, v: JsRaw, depth: usize) -> Result<(), PropError> {
        if depth > MAX_DEPTH {
            return Err(PropError(format!(
                "nested more than {MAX_DEPTH} levels deep"
            )));
        }
        match host.kind(v) {
            JsKind::Undefined => self.0.push(0),
            JsKind::Null => self.0.push(1),
            JsKind::Bool => self.0.push(2 + u8::from(host.bool(v) == Some(true))),
            JsKind::Number => self.number(4, host.number(v).unwrap_or(f64::NAN)),
            JsKind::String => self.bytes(5, host.string(v).unwrap_or_default().as_bytes()),
            JsKind::Array => {
                let len = host.len(v)?.unwrap_or(0);
                self.list(8, len);
                for i in 0..len {
                    let item = JsOwned::new(host, host.index(v, i)?);
                    self.value(host, item.get().raw(), depth + 1)?;
                }
            }
            JsKind::Object => {
                if let Some(bytes) = host.bytes(v) {
                    self.bytes(6, &bytes);
                    return Ok(());
                }
                if let Some(millis) = host.date(v) {
                    self.number(7, millis);
                    return Ok(());
                }
                let shown = host.describe(v);
                if host.class(v) != Some(JsClass::Object) || shown != PLAIN {
                    self.opaque(JsKind::Object, &shown);
                    return Ok(());
                }
                let keys = host.keys(v)?;
                self.list(9, keys.len());
                for key in keys {
                    let field = JsOwned::new(host, host.field(v, &key)?);
                    self.key(&key);
                    self.value(host, field.get().raw(), depth + 1)?;
                }
            }
            kind @ (JsKind::Function | JsKind::Other) => self.opaque(kind, &host.describe(v)),
        }
        Ok(())
    }
}

/// How the app's host shows a plain object.
const PLAIN: &str = "an object";

fn encode(node: &Node) -> Vec<u8> {
    let mut out = Writer::default();
    out.node(node);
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

    fn tag(&mut self) -> Result<u8, PropError> {
        Ok(self.take(1)?[0])
    }

    fn len(&mut self) -> Result<usize, PropError> {
        let bytes = self.take(4)?.try_into().map_err(|_| malformed())?;
        Ok(u32::from_le_bytes(bytes) as usize)
    }

    fn number(&mut self) -> Result<f64, PropError> {
        let bytes = self.take(8)?.try_into().map_err(|_| malformed())?;
        Ok(f64::from_le_bytes(bytes))
    }

    fn bytes(&mut self) -> Result<&'a [u8], PropError> {
        let len = self.len()?;
        self.take(len)
    }

    fn str(&mut self) -> Result<&'a str, PropError> {
        std::str::from_utf8(self.bytes()?).map_err(|_| malformed())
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

    fn node(&mut self, depth: usize) -> Result<Rc<Node>, PropError> {
        if depth > MAX_DEPTH {
            return Err(malformed());
        }
        Ok(Rc::new(match self.tag()? {
            0 => Node::Undefined,
            1 => Node::Null,
            2 => Node::Bool(false),
            3 => Node::Bool(true),
            4 => Node::Number(self.number()?),
            5 => Node::String(self.str()?.to_owned()),
            6 => Node::Bytes(self.bytes()?.to_owned()),
            7 => Node::Date(self.number()?),
            8 => {
                let len = self.count()?;
                let items = (0..len).map(|_| self.node(depth + 1));
                Node::Array(items.collect::<Result<_, _>>()?)
            }
            9 => {
                let len = self.count()?;
                let fields = (0..len).map(|_| Ok((self.str()?.to_owned(), self.node(depth + 1)?)));
                Node::Object(fields.collect::<Result<_, PropError>>()?)
            }
            tag @ 10..=12 => Node::Opaque(OPAQUE[tag as usize - 10], self.str()?.to_owned()),
            _ => return Err(malformed()),
        }))
    }

    /// The value as one of `host`'s, made as it is read.
    fn value<'h>(&mut self, host: &'h dyn JsHost, depth: usize) -> Result<JsOwned<'h>, PropError> {
        if depth > MAX_DEPTH {
            return Err(malformed());
        }
        let raw = match self.tag()? {
            0 => host.undefined(),
            1 => host.null(),
            2 => host.new_bool(false),
            3 => host.new_bool(true),
            4 => host.new_number(self.number()?),
            5 => host.new_string(self.str()?)?,
            6 => host.new_bytes(self.bytes()?)?,
            7 => host.new_date(self.number()?)?,
            8 => {
                let len = self.count()?;
                let items = (0..len)
                    .map(|_| self.value(host, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?;
                host.new_array(items.into_iter().map(JsOwned::into_raw).collect())?
            }
            9 => {
                let len = self.count()?;
                let object = JsOwned::new(host, host.new_object()?);
                for _ in 0..len {
                    let key = self.str()?;
                    let value = self.value(host, depth + 1)?;
                    host.set_field(object.get().raw(), key, value.into_raw())?;
                }
                return Ok(object);
            }
            _ => return Err(malformed()),
        };
        Ok(JsOwned::new(host, raw))
    }
}

fn decode(bytes: &[u8]) -> Result<Rc<Node>, PropError> {
    let mut reader = Reader(bytes);
    let node = reader.node(0)?;
    reader.0.is_empty().then_some(node).ok_or_else(malformed)
}

/// What a call throws, as a value.
fn thrown_node(thrown: &Thrown) -> Rc<Node> {
    let (class, fields): (_, &[_]) = match thrown {
        Thrown::Type(_) => ("TypeError", &[]),
        Thrown::Range(_) => ("RangeError", &[]),
        Thrown::Error(_) => ("Error", &[]),
        Thrown::Fields(error) => (
            match error.class {
                ErrorClass::Type => "TypeError",
                ErrorClass::Range => "RangeError",
                ErrorClass::Error => "Error",
            },
            &error.fields,
        ),
    };
    object([
        ("class", Node::text(class)),
        ("message", Node::text(thrown.message())),
        (
            "fields",
            Rc::new(Node::Object(
                fields
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), node_of_json(value)))
                    .collect(),
            )),
        ),
    ])
}

fn thrown_of(node: &Node) -> Thrown {
    let message = node.str("message").unwrap_or_default().to_owned();
    let class = match node.str("class") {
        Some("TypeError") => ErrorClass::Type,
        Some("RangeError") => ErrorClass::Range,
        _ => ErrorClass::Error,
    };
    match node.field("fields").map(|fields| &**fields) {
        Some(Node::Object(fields)) if !fields.is_empty() => Thrown::Fields(Box::new(ErrorFields {
            class,
            message,
            fields: fields
                .iter()
                .map(|(key, value)| (name(key), value.to_json()))
                .collect(),
        })),
        _ => match class {
            ErrorClass::Type => Thrown::Type(message),
            ErrorClass::Range => Thrown::Range(message),
            ErrorClass::Error => Thrown::Error(message),
        },
    }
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

/// This `nsh-core` is a library's own copy, with no app around it.
#[cfg(not(test))]
static IN_LIBRARY: AtomicBool = AtomicBool::new(false);

// The tests of this crate play both sides in one process: a library is the
// thread that calls it, and the other tests are none.
#[cfg(test)]
thread_local! {
    static IN_LIBRARY: AtomicBool = const { AtomicBool::new(false) };
}

fn in_library<R>(f: impl FnOnce(&AtomicBool) -> R) -> R {
    #[cfg(not(test))]
    return f(&IN_LIBRARY);
    #[cfg(test)]
    IN_LIBRARY.with(f)
}

/// Why Rust code finds no app where it asks for one, when this is a
/// library's copy of `nsh-core`.
pub(crate) fn no_app() -> Option<&'static str> {
    in_library(|there| there.load(Ordering::Relaxed)).then_some(
        "this function asks the running app for something (a dialog, the clipboard, a signal, a \
         timer), which a prebuilt nshm cannot: the app has to build the nshm from source",
    )
}

/// Panics in a library's copy of `nsh-core`, where the answer "no app" would
/// be read as "nothing limits this" ([`super::access`]): the call throws.
pub(crate) fn refuse_without_app() {
    if let Some(why) = no_app() {
        panic!("{why}");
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

struct Served {
    functions: Vec<FunctionCall>,
    description: Vec<u8>,
}

static SERVED: OnceLock<Served> = OnceLock::new();

/// The table of the nshm whose set `make` makes: what the entry of its
/// library returns.
pub fn library(make: fn() -> Registry) -> *const Library {
    static LIBRARY: Library = Library {
        abi: ABI,
        size: size_of::<Library>() as u32,
        describe,
        call,
        poll,
        drop_task,
        free,
    };
    in_library(|there| there.store(true, Ordering::Relaxed));
    let served = catch_unwind(|| {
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
    let modules = Rc::new(Node::Array(modules.collect()));
    let (krate, version) = set
        .defining_crate()
        .map_or(("", ""), |c| (c.name, c.version));
    let description = object([
        ("specifier", Node::text(set.specifier().unwrap_or_default())),
        ("crate", Node::text(krate)),
        ("version", Node::text(version)),
        ("nsh", Node::text(super::description::VERSION)),
        ("modules", modules),
    ]);
    Served {
        functions,
        description: encode(&description),
    }
}

fn describe_module(module: &ModuleSpec, functions: &mut Vec<FunctionCall>) -> Rc<Node> {
    let flag = |b: bool| Rc::new(Node::Bool(b));
    let described = module.functions.iter().map(|f| {
        functions.push(f.call);
        object([
            ("name", Node::text(f.name)),
            ("params", Rc::new(Node::Number(f.params.len() as f64))),
            ("async", flag(f.kind == FunctionKind::Async)),
            ("returns", flag(f.returns.is_some())),
            ("getter", flag(f.getter)),
            ("setter", flag(f.setter)),
        ])
    });
    let described = Rc::new(Node::Array(described.collect()));
    let constants = module.constants.iter().map(|c| {
        let value = Rc::new(match c.value {
            ConstantValue::Undefined => Node::Undefined,
            ConstantValue::String(s) => Node::String(s.to_owned()),
            ConstantValue::Number(n) => Node::Number(n),
            ConstantValue::Bool(b) => Node::Bool(b),
        });
        object([("name", Node::text(c.name)), ("value", value)])
    });
    object([
        ("name", Node::text(module.name)),
        ("flat", flag(module.flat)),
        ("default", flag(module.default)),
        ("functions", described),
        ("constants", Rc::new(Node::Array(constants.collect()))),
    ])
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
    Done,
}

extern "C" fn call(function: u32, args: *const u8, len: usize) -> Answer {
    // SAFETY: the app passes the bytes of the arguments, which live until
    // the call returns.
    let args = unsafe { std::slice::from_raw_parts(args, len) };
    let called = catch_unwind(AssertUnwindSafe(|| {
        let args = match decode(args).map(Rc::unwrap_or_clone) {
            Ok(Node::Array(args)) => args,
            _ => return Err(Thrown::from("the arguments of the call do not read")),
        };
        let host = LibraryHost {
            args,
            ..LibraryHost::default()
        };
        let function = SERVED
            .get()
            .and_then(|s| s.functions.get(function as usize))
            .ok_or("the prebuilt nshm has no such function")?;
        match function {
            FunctionCall::Sync(f) => Ok(Answer::of(Ok(host.node_of(f(&host)?)))),
            FunctionCall::Async(start) | FunctionCall::Start(start) => {
                let task = Box::new(Running::Start(start(&host)?));
                Ok(Answer {
                    kind: TASK,
                    buffer: Buffer::EMPTY,
                    task: Box::into_raw(task).cast(),
                })
            }
            FunctionCall::Op(_) | FunctionCall::Library(_) => {
                Err("this function cannot run in a prebuilt nshm".into())
            }
        }
    }));
    called
        .unwrap_or_else(|payload| Err(panic_message(payload).into()))
        .unwrap_or_else(|thrown| Answer::of(Err(thrown)))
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

extern "C" fn poll(task: *mut c_void, waking: Waking) -> Answer {
    let waker = Waker::from(Arc::new(AppWaker(waking)));
    // SAFETY: a task `call` made, which the app polls from one thread until
    // it drops it.
    let task = unsafe { &mut *task.cast::<Running>() };
    let polled = catch_unwind(AssertUnwindSafe(|| {
        if let Running::Start(_) = task
            && let Running::Start(start) = std::mem::replace(task, Running::Done)
        {
            *task = Running::Future(start());
        }
        let Running::Future(future) = task else {
            return Some(Err("the task ended already".into()));
        };
        let Poll::Ready(result) = future.as_mut().poll(&mut Context::from_waker(&waker)) else {
            return None;
        };
        *task = Running::Done;
        let host = LibraryHost::default();
        Some(result.and_then(|value| Ok(host.node_of(value.to_js_value(&host)?.into_raw()))))
    }));
    match polled {
        Ok(None) => Answer::PENDING,
        Ok(Some(result)) => Answer::of(result),
        Err(payload) => Answer::of(Err(panic_message(payload).into())),
    }
}

extern "C" fn drop_task(task: *mut c_void) {
    // SAFETY: a task `call` made, dropped once.
    let task = unsafe { Box::from_raw(task.cast::<Running>()) };
    // The drop of what the author's code holds may panic.
    let _ = catch_unwind(AssertUnwindSafe(|| drop(task)));
}

/// The JS host the library's functions convert with: its values are
/// [`Node`]s, which live as long as the call.
#[derive(Default)]
struct LibraryHost {
    values: RefCell<Vec<Rc<Node>>>,
    args: Vec<Rc<Node>>,
    /// Where the field after the one last read is: an object is mostly read
    /// in its own order, a map of many keys always.
    next_field: Cell<usize>,
}

fn cannot(what: &str) -> PropError {
    PropError(format!("{what} cannot cross from a prebuilt nshm"))
}

impl LibraryHost {
    fn put(&self, node: Rc<Node>) -> JsRaw {
        let mut values = self.values.borrow_mut();
        values.push(node);
        JsRaw([(values.len() - 1) as u64, 0])
    }

    fn node_of(&self, v: JsRaw) -> Rc<Node> {
        self.values.borrow()[v.0[0] as usize].clone()
    }

    /// The node of a value given away: taken out, so that what is made of
    /// it holds the only reference and changes in place.
    fn taken(&self, v: JsRaw) -> Rc<Node> {
        let gone = Rc::new(Node::Undefined);
        std::mem::replace(&mut self.values.borrow_mut()[v.0[0] as usize], gone)
    }
}

impl JsHost for LibraryHost {
    fn kind(&self, v: JsRaw) -> JsKind {
        match &*self.node_of(v) {
            Node::Undefined => JsKind::Undefined,
            Node::Null => JsKind::Null,
            Node::Bool(_) => JsKind::Bool,
            Node::Number(_) => JsKind::Number,
            Node::String(_) => JsKind::String,
            Node::Array(_) => JsKind::Array,
            Node::Object(_) | Node::Bytes(_) | Node::Date(_) => JsKind::Object,
            Node::Opaque(kind, _) => *kind,
        }
    }

    fn bool(&self, v: JsRaw) -> Option<bool> {
        match *self.node_of(v) {
            Node::Bool(b) => Some(b),
            _ => None,
        }
    }

    fn number(&self, v: JsRaw) -> Option<f64> {
        match *self.node_of(v) {
            Node::Number(n) => Some(n),
            _ => None,
        }
    }

    fn string(&self, v: JsRaw) -> Option<String> {
        match &*self.node_of(v) {
            Node::String(s) => Some(s.clone()),
            _ => None,
        }
    }

    fn bytes(&self, v: JsRaw) -> Option<Vec<u8>> {
        match &*self.node_of(v) {
            Node::Bytes(bytes) => Some(bytes.clone()),
            _ => None,
        }
    }

    fn len(&self, v: JsRaw) -> Result<Option<usize>, PropError> {
        Ok(match &*self.node_of(v) {
            Node::Array(items) => Some(items.len()),
            _ => None,
        })
    }

    fn index(&self, v: JsRaw, i: usize) -> Result<JsRaw, PropError> {
        let item = match &*self.node_of(v) {
            Node::Array(items) => items.get(i).cloned(),
            _ => None,
        };
        Ok(item.map_or_else(|| self.undefined(), |item| self.put(item)))
    }

    fn field(&self, v: JsRaw, key: &str) -> Result<JsRaw, PropError> {
        let node = self.node_of(v);
        let Node::Object(fields) = &*node else {
            return Ok(self.undefined());
        };
        let next = self.next_field.get();
        let at = if fields.get(next).is_some_and(|(k, _)| k == key) {
            Some(next)
        } else {
            // The last, as JS has it: `set_field` may have set one twice.
            fields.iter().rposition(|(k, _)| k == key)
        };
        let Some(at) = at else {
            return Ok(self.undefined());
        };
        self.next_field.set(at + 1);
        Ok(self.put(fields[at].1.clone()))
    }

    fn keys(&self, v: JsRaw) -> Result<Vec<String>, PropError> {
        Ok(match &*self.node_of(v) {
            Node::Object(fields) => fields.iter().map(|(key, _)| key.clone()).collect(),
            _ => Vec::new(),
        })
    }

    fn date(&self, v: JsRaw) -> Option<f64> {
        match *self.node_of(v) {
            Node::Date(millis) => Some(millis),
            _ => None,
        }
    }

    fn to_json(&self, v: JsRaw) -> Result<JsonValue, PropError> {
        Ok(self.node_of(v).to_json())
    }

    /// As the app's host shows it.
    fn describe(&self, v: JsRaw) -> String {
        match &*self.node_of(v) {
            Node::Undefined => "undefined".to_owned(),
            Node::Null => "null".to_owned(),
            Node::Bool(b) => b.to_string(),
            Node::Number(n) if *n == f64::INFINITY => "Infinity".to_owned(),
            Node::Number(n) if *n == f64::NEG_INFINITY => "-Infinity".to_owned(),
            Node::Number(n) => n.to_string(),
            Node::String(s) => match s.char_indices().nth(40) {
                Some((end, _)) => format!("{:?}", format!("{}…", &s[..end])),
                None => format!("{s:?}"),
            },
            Node::Array(_) => "an array".to_owned(),
            Node::Object(_) | Node::Bytes(_) | Node::Date(_) => PLAIN.to_owned(),
            Node::Opaque(_, text) => text.clone(),
        }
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

    fn free(&self, _v: JsRaw) {}

    fn undefined(&self) -> JsRaw {
        self.put(Rc::new(Node::Undefined))
    }

    fn null(&self) -> JsRaw {
        self.put(Rc::new(Node::Null))
    }

    fn new_bool(&self, b: bool) -> JsRaw {
        self.put(Rc::new(Node::Bool(b)))
    }

    fn new_number(&self, n: f64) -> JsRaw {
        self.put(Rc::new(Node::Number(n)))
    }

    fn new_string(&self, s: &str) -> Result<JsRaw, PropError> {
        Ok(self.put(Node::text(s)))
    }

    fn new_bytes(&self, bytes: &[u8]) -> Result<JsRaw, PropError> {
        Ok(self.put(Rc::new(Node::Bytes(bytes.to_owned()))))
    }

    fn new_date(&self, millis: f64) -> Result<JsRaw, PropError> {
        Ok(self.put(Rc::new(Node::Date(millis))))
    }

    fn new_array(&self, items: Vec<JsRaw>) -> Result<JsRaw, PropError> {
        let items = items.into_iter().map(|item| self.taken(item)).collect();
        Ok(self.put(Rc::new(Node::Array(items))))
    }

    fn new_object(&self) -> Result<JsRaw, PropError> {
        Ok(self.put(Rc::new(Node::Object(Vec::new()))))
    }

    fn set_field(&self, obj: JsRaw, key: &str, value: JsRaw) -> Result<(), PropError> {
        let value = self.taken(value);
        let mut values = self.values.borrow_mut();
        if let Node::Object(fields) = Rc::make_mut(&mut values[obj.0[0] as usize]) {
            // One set again is there twice, and the app sets it twice too:
            // looking for it would read a large map over for each key.
            fields.push((key.to_owned(), value));
        }
        Ok(())
    }

    fn json(&self, v: &JsonValue) -> Result<JsRaw, PropError> {
        Ok(self.put(node_of_json(v)))
    }

    fn wrap(&self, _instance: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
        Err(cannot("an instance of a class"))
    }

    fn arg(&self, i: usize) -> JsRaw {
        match self.args.get(i) {
            Some(arg) => self.put(arg.clone()),
            None => self.undefined(),
        }
    }

    fn this(&self) -> JsRaw {
        self.undefined()
    }

    // A parameter `sys: System` or `cx: CallCx`, which no signature shows:
    // what a host without an app answers would grant everything, or drop the
    // work without a word.
    fn system(&self) -> super::System {
        refuse_without_app();
        super::System::default()
    }

    fn start_task(&self, task: TaskStart) {
        refuse_without_app();
        drop(task);
    }

    fn on_cleanup(&self, f: Box<dyn FnOnce()>) -> Box<dyn FnOnce()> {
        refuse_without_app();
        drop(f);
        Box::new(|| {})
    }

    fn construct(&self, _instance: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
        Err(cannot("an instance of a class"))
    }
}

// --- In the app --------------------------------------------------------------------

/// A function of a library, for the glue to call as it calls one of the
/// app's own ([`FunctionCall::Library`]).
pub struct LibraryFunction {
    library: &'static Library,
    /// Its place in the description.
    index: u32,
    /// How many arguments it takes.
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
    let mut args = Writer::default();
    args.list(8, f.params);
    for i in 0..f.params {
        args.value(host, host.arg(i), 0)?;
    }
    let answer = (f.library.call)(f.index, args.0.as_ptr(), args.0.len());
    if answer.kind == TASK {
        let task = LibraryTask {
            library: f.library,
            task: answer.task,
        };
        return Ok(LibraryAnswer::Task(Box::new(move || Box::pin(task))));
    }
    let answered = Bytes::of(f.library, answer)?;
    let mut reader = Reader(answered.as_slice());
    Ok(LibraryAnswer::Value(reader.value(host, 0)?.into_raw()))
}

/// The value of an answer: the library's bytes, given back when dropped.
struct Bytes {
    library: &'static Library,
    buffer: Buffer,
}

impl Bytes {
    fn of(library: &'static Library, answer: Answer) -> Result<Bytes, Thrown> {
        let bytes = Bytes {
            library,
            buffer: answer.buffer,
        };
        match answer.kind {
            VALUE => Ok(bytes),
            ERROR => Err(match decode(bytes.as_slice()) {
                Ok(node) => thrown_of(&node),
                Err(malformed) => PropError::from(malformed).into(),
            }),
            _ => Err(malformed().into()),
        }
    }

    fn as_slice(&self) -> &[u8] {
        if self.buffer.ptr.is_null() {
            return &[];
        }
        // SAFETY: the library's buffer, which lives until `free`.
        unsafe { std::slice::from_raw_parts(self.buffer.ptr, self.buffer.len) }
    }
}

impl Drop for Bytes {
    fn drop(&mut self) {
        let buffer = std::mem::replace(&mut self.buffer, Buffer::EMPTY);
        (self.library.free)(buffer);
    }
}

/// Converted when JS receives it.
impl ToJs for Bytes {
    fn to_js_value<'a>(self: Box<Self>, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        Reader(self.as_slice()).value(host, 0)
    }
}

/// A library's task, polled by the app's executor.
struct LibraryTask {
    library: &'static Library,
    task: *mut c_void,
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

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let waking = Waking {
            data: Box::into_raw(Box::new(cx.waker().clone()))
                .cast_const()
                .cast(),
            wake,
            drop: drop_waker,
        };
        let answer = (self.library.poll)(self.task, waking);
        if answer.kind == PENDING {
            return Poll::Pending;
        }
        Poll::Ready(Bytes::of(self.library, answer).map(|bytes| Box::new(bytes) as Box<dyn ToJs>))
    }
}

impl Drop for LibraryTask {
    fn drop(&mut self) {
        (self.library.drop_task)(self.task);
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
    let table = unsafe { entry() };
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
    let described = decode(bytes.as_slice()).map_err(|malformed| PropError::from(malformed).0)?;
    let mut set = Registry::ui_set(name(described.str("specifier").unwrap_or_default()));
    if let (Some(krate), Some(version)) = (described.str("crate"), described.str("version")) {
        set.defined_by(SetCrate::new(name(krate), name(version)));
    }
    let mut index = 0;
    for module in described.items("modules") {
        set.library_module(module_of(library, module, &mut index));
    }
    Ok(set)
}

fn module_of(library: &'static Library, module: &Node, index: &mut u32) -> ModuleSpec {
    let mut spec = ModuleSpec::default();
    spec.name = name(module.str("name").unwrap_or_default());
    spec.flat = module.flag("flat");
    spec.default = module.flag("default");
    for f in module.items("functions") {
        let params = match f.field("params").map(|n| &**n) {
            Some(Node::Number(n)) => *n as usize,
            _ => 0,
        };
        let is_async = f.flag("async");
        spec.functions.push(FunctionSpec {
            name: name(f.str("name").unwrap_or_default()),
            doc: "",
            // The toolchain declares them from the nshm's description.
            params: vec![("", String::new(), false); params],
            returns: f.flag("returns").then(String::new),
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
            getter: f.flag("getter"),
            setter: f.flag("setter"),
            overloads: Vec::new(),
        });
        *index += 1;
    }
    for c in module.items("constants") {
        let value = match c.field("value").map(|value| &**value) {
            Some(Node::String(s)) => ConstantValue::String(name(s)),
            Some(Node::Number(n)) => ConstantValue::Number(*n),
            Some(Node::Bool(b)) => ConstantValue::Bool(*b),
            _ => ConstantValue::Undefined,
        };
        let constant = name(c.str("name").unwrap_or_default());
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
