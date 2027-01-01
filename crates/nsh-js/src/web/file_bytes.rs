//! What `readFile` gives for a large file: an object to use like a
//! `Uint8Array` whose bytes stay in the file.
//!
//! QuickJS reads a typed array straight from memory, so this is no typed
//! array but an object of a class of its own, whose index reads and writes
//! come here. Its prototype inherits `Uint8Array.prototype` (`instanceof`
//! holds, `ArrayBuffer.isView` does not) and has the methods that work a part
//! at a time; those that need all bytes at once throw and name `slice`.
//!
//! An index read keeps one part of the file in memory ([`PART`]). What a
//! script writes is kept in memory, by pages, for the object and what is cut
//! from it; the file is never written to. [`pieces`] gives the bytes of one,
//! as they are at that moment, to whoever sends or writes them.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    ffi::{CStr, c_int},
    io,
    ops::Range,
    ptr,
    rc::Rc,
    sync::Arc,
};

use nsh_core::{
    ImageData,
    element::{Held, Quotas, codes},
    pieces::{PART, Pieces, SourceFile, error_code},
};
use rquickjs::qjs;

use super::{
    js::{self, Ctx, R, Raw, Throw, V, native},
    web,
};

/// What is kept of a write: the bytes around it. A part is several of them.
const PAGE: usize = 64 * 1024;
/// The most bytes a VM keeps of what was written to large files' bytes.
const MAX_WRITTEN: usize = 64 * 1024 * 1024;
/// The [`Quotas`] kind of [`MAX_WRITTEN`].
const WRITTEN: &str = "fs.written";

/// The most bytes the iterator goes over. `new Uint8Array(bytes)`, `from` and
/// `[...bytes]` take it, and QuickJS collects 16 bytes for each byte: a part
/// of some MiB would end a VM with a heap limit, past every `catch`.
const MAX_ITERATED: usize = 4 * 1024 * 1024;

/// The methods that work on anything with a length and indices.
const SHARED: &[&str] = &[
    "at",
    "entries",
    "every",
    "fill",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "forEach",
    "includes",
    "indexOf",
    "join",
    "keys",
    "lastIndexOf",
    "reduce",
    "reduceRight",
    "some",
    "toLocaleString",
    "toString",
    "values",
];

/// A file's bytes, shared by the objects over parts of it.
struct Whole {
    file: Arc<SourceFile>,
    state: RefCell<State>,
    quotas: Quotas,
}

#[derive(Default)]
struct State {
    /// The part of the file in memory, by its number, with what was written.
    part: Option<usize>,
    bytes: Vec<u8>,
    /// The pages written to, by number.
    written: BTreeMap<usize, (Arc<[u8]>, Held)>,
}

/// The bytes `start..start + len` of a file.
struct FileBytes {
    whole: Rc<Whole>,
    start: usize,
    len: usize,
}

/// Why a write was refused.
enum Refused {
    Read(io::Error),
    Quota,
}

impl Whole {
    fn len(&self) -> usize {
        self.file.len() as usize
    }

    /// Byte `at`, within the length.
    fn get(&self, at: usize) -> io::Result<u8> {
        let state = &mut *self.state.borrow_mut();
        if state.part != Some(at / PART) {
            self.load(state, at / PART)?;
        }
        Ok(state.bytes[at % PART])
    }

    #[cold]
    fn load(&self, state: &mut State, part: usize) -> io::Result<()> {
        let start = part * PART;
        let len = PART.min(self.len() - start);
        // Nothing until the read is through: it may fail half way.
        state.part = None;
        state.bytes.resize(len, 0);
        self.file.read_at(start as u64, &mut state.bytes)?;
        let first = start / PAGE;
        for (page, (bytes, _)) in state.written.range(first..first + PART / PAGE) {
            let at = page * PAGE - start;
            state.bytes[at..at + bytes.len()].copy_from_slice(bytes);
        }
        state.part = Some(part);
        Ok(())
    }

    /// Sets byte `at`, within the length.
    fn set(&self, at: usize, value: u8) -> Result<(), Refused> {
        let state = &mut *self.state.borrow_mut();
        if state.part != Some(at / PART) {
            self.load(state, at / PART).map_err(Refused::Read)?;
        }
        let page = at / PAGE;
        if !state.written.contains_key(&page) {
            let start = page * PAGE % PART;
            let bytes = &state.bytes[start..state.bytes.len().min(start + PAGE)];
            let held = self
                .quotas
                .reserve(WRITTEN, bytes.len(), MAX_WRITTEN)
                .ok_or(Refused::Quota)?;
            state.written.insert(page, (bytes.into(), held));
        }
        if let Some((bytes, _)) = state.written.get_mut(&page) {
            if Arc::get_mut(bytes).is_none() {
                // A body, a blob or a write has it as it was.
                *bytes = Arc::from(&bytes[..]);
            }
            if let Some(bytes) = Arc::get_mut(bytes) {
                bytes[at % PAGE] = value;
            }
        }
        state.bytes[at % PART] = value;
        Ok(())
    }

    /// The bytes `range` as they are now.
    fn pieces(&self, range: Range<usize>) -> Pieces {
        let file = |range: Range<usize>| {
            Pieces::file(self.file.clone(), range.start as u64..range.end as u64)
        };
        let state = self.state.borrow();
        if state.written.is_empty() || range.is_empty() {
            return file(range);
        }
        let (mut at, mut parts) = (range.start, Vec::new());
        for (page, (bytes, _)) in state.written.range(range.start / PAGE..) {
            let start = page * PAGE;
            if start >= range.end {
                break;
            }
            let from = start.max(range.start);
            let to = (start + bytes.len()).min(range.end);
            parts.push(file(at..from));
            parts.push(
                Pieces::memory(ImageData::new(bytes.clone()))
                    .slice((from - start) as u64..(to - start) as u64),
            );
            at = to;
        }
        parts.push(file(at..range.end));
        Pieces::joined(parts)
    }
}

/// The [`FileBytes`] `v` is.
fn of<'a>(cx: Ctx, v: Raw) -> Option<&'a FileBytes> {
    let class = web(cx).file_class;
    if class == 0 {
        return None;
    }
    // SAFETY: the opaque of the class, null for other values; the object
    // outlives the borrow (callers hold `v`) and is only read.
    unsafe { js::opaque(v, class).cast::<FileBytes>().as_ref() }
}

fn this<'a>(cx: Ctx, v: Raw) -> R<&'a FileBytes> {
    of(cx, v).ok_or_else(|| js::type_error(cx, "Illegal invocation: not a file's Uint8Array"))
}

/// The bytes of `v` as they are now, unread, when it is a large file's.
pub(crate) fn pieces(cx: Ctx, v: Raw) -> Option<Pieces> {
    let bytes = of(cx, v)?;
    Some(bytes.whole.pieces(bytes.start..bytes.start + bytes.len))
}

/// The error of a read that failed.
pub(crate) fn read_error(cx: Ctx, error: &io::Error) -> R<V> {
    let message = format!("cannot read {error}");
    coded(cx, &message, error_code(error))
}

/// An `Error` of `message` with a `code`.
pub(crate) fn coded(cx: Ctx, message: &str, code: &str) -> R<V> {
    // SAFETY: a new object of a live context.
    let e = V::checked(cx, unsafe { qjs::JS_NewError(cx) })?;
    js::define(cx, e.raw(), "message", js::string(cx, message)?, false)?;
    js::define(cx, e.raw(), "code", js::string(cx, code)?, true)?;
    Ok(e)
}

fn throw_read(cx: Ctx, error: &io::Error) -> Throw {
    match read_error(cx, error) {
        Ok(e) => js::throw(cx, e),
        Err(Throw) => Throw,
    }
}

/// The index an atom is, if it is one.
fn index(atom: qjs::JSAtom) -> Option<usize> {
    /// QuickJS keeps an index up to `i32::MAX` in the atom itself, with this
    /// bit, and no file read this way is longer.
    const INDEX: qjs::JSAtom = 1 << 31;
    (atom & INDEX != 0).then_some((atom & !INDEX) as usize)
}

unsafe extern "C" fn get_own_property(
    cx: Ctx,
    out: *mut qjs::JSPropertyDescriptor,
    obj: Raw,
    atom: qjs::JSAtom,
) -> c_int {
    let (Some(at), Some(bytes)) = (index(atom), of(cx, obj)) else {
        return 0;
    };
    if at >= bytes.len {
        return 0;
    }
    // SAFETY: null (only whether there is one is asked), or a descriptor to
    // fill.
    let Some(out) = (unsafe { out.as_mut() }) else {
        return 1;
    };
    match bytes.whole.get(bytes.start + at) {
        Ok(byte) => {
            out.flags = (qjs::JS_PROP_CONFIGURABLE
                | qjs::JS_PROP_WRITABLE
                | qjs::JS_PROP_ENUMERABLE) as c_int;
            out.value = qjs::JS_MKVAL(qjs::JS_TAG_INT, i32::from(byte));
            out.getter = js::UNDEFINED;
            out.setter = js::UNDEFINED;
            1
        }
        Err(e) => {
            let Throw = throw_read(cx, &e);
            -1
        }
    }
}

/// Throws: a list of all indices is no use of bytes that are not in memory,
/// and a copy made without them (`{...bytes}`) would be wrong unnoticed.
unsafe extern "C" fn get_own_property_names(
    cx: Ctx,
    _: *mut *mut qjs::JSPropertyEnum,
    _: *mut u32,
    _: Raw,
) -> c_int {
    let Throw = whole_only_error(cx, "a list of all keys");
    -1
}

unsafe extern "C" fn define_own_property(
    cx: Ctx,
    obj: Raw,
    atom: qjs::JSAtom,
    value: Raw,
    getter: Raw,
    setter: Raw,
    flags: c_int,
) -> c_int {
    let Some(at) = index(atom) else {
        let flags = flags | qjs::JS_PROP_NO_EXOTIC as c_int;
        // SAFETY: the arguments as they came, for a property of its own.
        return unsafe { qjs::JS_DefineProperty(cx, obj, atom, value, getter, setter, flags) };
    };
    if flags & (qjs::JS_PROP_HAS_GET | qjs::JS_PROP_HAS_SET) as c_int != 0 {
        js::type_error(cx, "a byte cannot be an accessor");
        return -1;
    }
    if flags & qjs::JS_PROP_HAS_VALUE as c_int == 0 {
        return 1;
    }
    let result = js::to_number(cx, value).and_then(|value| {
        let bytes = this(cx, obj)?;
        // As in a typed array, a write past the end goes nowhere.
        if at < bytes.len {
            set(cx, bytes, at, super::blob::to_long_long(value) as u8)?;
        }
        Ok(())
    });
    if result.is_ok() { 1 } else { -1 }
}

unsafe extern "C" fn delete_property(cx: Ctx, obj: Raw, atom: qjs::JSAtom) -> c_int {
    let inside = index(atom)
        .zip(of(cx, obj))
        .is_some_and(|(at, bytes)| at < bytes.len);
    c_int::from(!inside)
}

fn set(cx: Ctx, bytes: &FileBytes, at: usize, value: u8) -> R<()> {
    bytes
        .whole
        .set(bytes.start + at, value)
        .map_err(|refused| match refused {
            Refused::Read(e) => throw_read(cx, &e),
            Refused::Quota => {
                let message = format!(
                    "over {MAX_WRITTEN} bytes written to large files' bytes; write to a `slice()`"
                );
                match coded(cx, &message, codes::QUOTA_EXCEEDED) {
                    Ok(e) => js::throw(cx, e),
                    Err(Throw) => Throw,
                }
            }
        })
}

unsafe extern "C" fn finalize(_: *mut qjs::JSRuntime, obj: Raw) {
    let _finalizing = super::Finalizing::enter();
    // SAFETY: the opaque of the class is a box, or null when it was not set.
    unsafe {
        let bytes = qjs::JS_GetAnyOpaque(obj, &mut 0).cast::<FileBytes>();
        if !bytes.is_null() {
            drop(Box::from_raw(bytes));
        }
    }
}

struct Exotic(qjs::JSClassExoticMethods);

// SAFETY: functions, never written to.
unsafe impl Sync for Exotic {}

static EXOTIC: Exotic = Exotic(qjs::JSClassExoticMethods {
    get_own_property: Some(get_own_property),
    get_own_property_names: Some(get_own_property_names),
    delete_property: Some(delete_property),
    define_own_property: Some(define_own_property),
    has_property: None,
    get_property: None,
    set_property: None,
});

/// The class and its prototype, made for the first large file.
fn proto(cx: Ctx) -> R<V> {
    if !web(cx).file_proto.is_undefined() {
        return Ok(web(cx).file_proto.clone_ref());
    }
    if web(cx).file_class == 0 {
        let mut class = 0;
        let def = qjs::JSClassDef {
            class_name: c"FileBytes".as_ptr(),
            finalizer: Some(finalize),
            gc_mark: None,
            call: None,
            exotic: ptr::from_ref(&EXOTIC.0).cast_mut(),
        };
        // SAFETY: registers a class on the context's runtime, whose methods
        // are static and which only reads them.
        let r = unsafe {
            let rt = qjs::JS_GetRuntime(cx);
            qjs::JS_NewClassID(rt, &mut class);
            qjs::JS_NewClass(rt, class, &def)
        };
        if r < 0 {
            return Err(Throw);
        }
        web(cx).file_class = class;
    }
    let global = js::global(cx);
    let prototype = |name: &str| {
        let class = js::get(cx, global.raw(), name)?;
        js::get(cx, class.raw(), "prototype")
    };
    let (array, typed) = (prototype("Array")?, prototype("Uint8Array")?);
    // SAFETY: a new object with a live prototype.
    let proto = V::checked(cx, unsafe { qjs::JS_NewObjectProto(cx, typed.raw()) })?;
    for name in SHARED {
        js::define(
            cx,
            proto.raw(),
            name,
            js::get(cx, array.raw(), name)?,
            false,
        )?;
    }
    let methods: [(&str, &CStr, js::Native, c_int); 3] = [
        ("set", c"set", set_all, 1),
        ("slice", c"slice", slice, 2),
        ("subarray", c"subarray", subarray, 2),
    ];
    for (name, c_name, f, length) in methods {
        js::define(
            cx,
            proto.raw(),
            name,
            js::function(cx, c_name, f, length)?,
            false,
        )?;
    }
    let symbol = js::get(cx, global.raw(), "Symbol")?;
    for (name, value) in [
        (
            "iterator",
            js::function(cx, c"[Symbol.iterator]", iterator, 0)?,
        ),
        ("toStringTag", js::string(cx, "Uint8Array")?),
        // What takes bytes and does not know these would take the text of
        // the numbers instead, as a hash does, and be wrong unnoticed.
        (
            "toPrimitive",
            whole_only(cx, "a conversion to a string or number")?,
        ),
    ] {
        let key = js::get(cx, symbol.raw(), name)?;
        define_keyed(cx, proto.raw(), key.raw(), value)?;
    }
    for name in [
        "copyWithin",
        "filter",
        "map",
        "reverse",
        "setFromBase64",
        "setFromHex",
        "sort",
        "toBase64",
        "toHex",
        "toReversed",
        "toSorted",
        "with",
    ] {
        js::define(cx, proto.raw(), name, whole_only(cx, name)?, false)?;
    }
    let atom = js::new_atom(cx, "buffer")?;
    let flags = (qjs::JS_PROP_CONFIGURABLE | qjs::JS_PROP_HAS_CONFIGURABLE) as c_int;
    let getter = whole_only(cx, "buffer")?;
    // SAFETY: the property takes the getter; the atom is ours to free.
    let r = unsafe {
        let r = qjs::JS_DefinePropertyGetSet(
            cx,
            proto.raw(),
            atom,
            getter.take(),
            js::UNDEFINED,
            flags,
        );
        qjs::JS_FreeAtom(cx, atom);
        r
    };
    if r < 0 {
        return Err(Throw);
    }
    web(cx).file_proto = proto.clone_ref();
    Ok(proto)
}

fn define_keyed(cx: Ctx, obj: Raw, key: Raw, value: V) -> R<()> {
    // SAFETY: the property takes the value; the atom is ours to free.
    let r = unsafe {
        let atom = qjs::JS_ValueToAtom(cx, key);
        let flags = (qjs::JS_PROP_WRITABLE | qjs::JS_PROP_CONFIGURABLE) as c_int;
        let r = qjs::JS_DefinePropertyValue(cx, obj, atom, value.take(), flags);
        qjs::JS_FreeAtom(cx, atom);
        r
    };
    if r < 0 { Err(Throw) } else { Ok(()) }
}

/// A function that throws: `name` works on bytes in memory only.
fn whole_only(cx: Ctx, name: &'static str) -> R<V> {
    js::closure(cx, Vec::new(), move |cx, _, _| {
        Err(whole_only_error(cx, name))
    })
}

fn whole_only_error(cx: Ctx, name: &str) -> Throw {
    js::type_error(
        cx,
        &format!(
            "{name} needs bytes in memory, and those of a file past 64 MiB are not: use it on a `slice()`"
        ),
    )
}

fn new(cx: Ctx, bytes: FileBytes) -> R<V> {
    let proto = proto(cx)?;
    let class = web(cx).file_class;
    let (start, len) = (bytes.start as f64, bytes.len as f64);
    // SAFETY: an object of the class, which owns the box.
    let obj = unsafe {
        let obj = V::checked(cx, qjs::JS_NewObjectProtoClass(cx, proto.raw(), class))?;
        qjs::JS_SetOpaque(obj.raw(), Box::into_raw(Box::new(bytes)).cast());
        obj
    };
    // Its own: a loop reads the length each time round.
    for (name, value) in [("length", len), ("byteLength", len), ("byteOffset", start)] {
        let atom = js::new_atom(cx, name)?;
        // SAFETY: a number; the atom is ours to free.
        let r = unsafe {
            let r = qjs::JS_DefinePropertyValue(cx, obj.raw(), atom, V::num(value).take(), 0);
            qjs::JS_FreeAtom(cx, atom);
            r
        };
        if r < 0 {
            return Err(Throw);
        }
    }
    Ok(obj)
}

/// The bytes of `file`; what is written to them is of `quotas`.
pub(crate) fn file_bytes(cx: Ctx, file: Arc<SourceFile>, quotas: &Quotas) -> R<V> {
    let len = file.len() as usize;
    let whole = Rc::new(Whole {
        file,
        state: RefCell::default(),
        quotas: quotas.clone(),
    });
    new(
        cx,
        FileBytes {
            whole,
            start: 0,
            len,
        },
    )
}

/// The part of `len` bytes that `(start, end)` are, as `slice` has them.
fn part(cx: Ctx, len: usize, args: &js::Args<'_>) -> R<Range<usize>> {
    let position = |v: Raw, default: usize| -> R<usize> {
        if js::is_undefined(v) {
            return Ok(default);
        }
        let at = js::to_number(cx, v)?;
        let at = if at.is_nan() { 0.0 } else { at.trunc() };
        let at = if at < 0.0 { at + len as f64 } else { at };
        Ok(at.clamp(0.0, len as f64) as usize)
    };
    let start = position(args.get(0), 0)?;
    Ok(start..position(args.get(1), len)?.max(start))
}

native!(
    /// `values()`, for a part the callers of it may hold in memory.
    fn iterator(cx, this_, args) {
        if this(cx, this_)?.len > MAX_ITERATED {
            return Err(whole_only_error(
                cx,
                "iterating over more than 4 MiB (`for of`, `[...bytes]`, `new Uint8Array(bytes)`)",
            ));
        }
        let values = js::get(cx, this_, "values")?;
        js::call(cx, values.raw(), this_, &[])
    }
);

native!(
    fn subarray(cx, this_, args) {
        let bytes = this(cx, this_)?;
        let part = part(cx, bytes.len, &args)?;
        new(cx, FileBytes {
            whole: bytes.whole.clone(),
            start: bytes.start + part.start,
            len: part.len(),
        })
    }
);

native!(
    /// A `Uint8Array` of its own of a part, in memory: read now.
    fn slice(cx, this_, args) {
        let bytes = this(cx, this_)?;
        let part = part(cx, bytes.len, &args)?;
        in_memory(cx, &bytes.whole.pieces(bytes.start + part.start..bytes.start + part.end))
    }
);

/// `pieces` read into a new `Uint8Array`, on this thread.
fn in_memory(cx: Ctx, pieces: &Pieces) -> R<V> {
    let len = pieces.len() as usize;
    let buffer = js::zeroed_buffer(cx, len)?;
    // SAFETY: a buffer nothing else has, and no JS runs meanwhile.
    let mut rest = unsafe { js::bytes_mut(cx, buffer.raw()) }.unwrap_or_default();
    let mut at = 0;
    while !rest.is_empty() {
        let n = pieces.read_at(at, rest).map_err(|e| throw_read(cx, &e))?;
        if n == 0 {
            break;
        }
        at += n as u64;
        rest = &mut rest[n..];
    }
    let kind = qjs::JSTypedArrayEnum_JS_TYPED_ARRAY_UINT8 as c_int;
    js::new_view(cx, Some(kind), buffer.raw(), 0, len)
}

/// The bytes `v` stands for when it is a large file's, read on this thread.
pub(crate) fn read(cx: Ctx, v: Raw) -> R<Option<Vec<u8>>> {
    pieces(cx, v)
        .map(|pieces| read_pieces(cx, &pieces))
        .transpose()
}

/// All of `pieces`, read on this thread.
pub(crate) fn read_pieces(cx: Ctx, pieces: &Pieces) -> R<Vec<u8>> {
    use io::Read;
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(pieces.len() as usize).is_err() {
        return Err(js::range_error(cx, "no memory for so many bytes"));
    }
    pieces
        .reader()
        .read_to_end(&mut bytes)
        .map_err(|e| throw_read(cx, &e))?;
    Ok(bytes)
}

native!(
    /// `set(source, offset)`: the numbers of an array or a typed array.
    fn set_all(cx, this_, args) {
        let bytes = this(cx, this_)?;
        let (source, offset) = (args.get(0), args.get(1));
        let offset = if js::is_undefined(offset) { 0.0 } else { js::to_number(cx, offset)?.trunc() };
        let offset = if offset.is_nan() { 0.0 } else { offset };
        let too_long = |len: usize| offset < 0.0 || offset + len as f64 > bytes.len as f64;
        let too_long_error = || js::range_error(cx, "the bytes do not fit at the offset");
        let of_bytes = js::view(cx, source)
            .is_some_and(|v| v.kind == Some(qjs::JSTypedArrayEnum_JS_TYPED_ARRAY_UINT8 as c_int));
        if of_bytes || of(cx, source).is_some() {
            let source = js::buffer_source(cx, source)?.unwrap_or_default();
            if too_long(source.len()) {
                return Err(too_long_error());
            }
            for (at, byte) in source.into_iter().enumerate() {
                set(cx, bytes, offset as usize + at, byte)?;
            }
            return Ok(V::undefined());
        }
        let length = js::get(cx, source, "length")?;
        let length = js::to_number(cx, length.raw())?.max(0.0) as usize;
        if too_long(length) {
            return Err(too_long_error());
        }
        for at in 0..length {
            // SAFETY: a live object and an index.
            let value = V::checked(cx, unsafe { qjs::JS_GetPropertyInt64(cx, source, at as i64) })?;
            let value = js::to_number(cx, value.raw())?;
            set(cx, bytes, offset as usize + at, super::blob::to_long_long(value) as u8)?;
        }
        Ok(V::undefined())
    }
);
