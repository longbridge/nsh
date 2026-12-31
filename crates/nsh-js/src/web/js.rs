//! The toolkit the web APIs are written with: owned values, errors as
//! `Result`, natives, closures, promises and byte access over QuickJS's C
//! API.
//!
//! Rules: a [`V`] owns one reference and frees it when dropped (through the
//! runtime, so values held by objects are freed by their finalizers); a
//! native returns `R<V>`, `Err(Throw)` meaning a JS exception is pending.

use std::{
    ffi::{CStr, CString, c_int, c_void},
    mem::MaybeUninit,
    ptr::{self, NonNull},
};

use rquickjs::qjs;

pub(crate) type Ctx = *mut qjs::JSContext;
pub(crate) type Raw = qjs::JSValue;
pub(crate) type Native = unsafe extern "C" fn(Ctx, Raw, c_int, *mut Raw) -> Raw;

pub(crate) const UNDEFINED: Raw = qjs::JS_UNDEFINED;
pub(crate) const NULL: Raw = qjs::JS_NULL;

/// A JS exception is pending.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Throw;

/// The result of web API code: `Err` means the exception is pending.
pub(crate) type R<T> = Result<T, Throw>;

/// An owned JS value (one reference), freed when dropped.
pub(crate) struct V {
    rt: *mut qjs::JSRuntime,
    raw: Raw,
}

impl Drop for V {
    fn drop(&mut self) {
        // SAFETY: one owned reference; values without one need no runtime.
        unsafe { qjs::JS_FreeValueRT(self.rt, self.raw) };
    }
}

impl V {
    /// Takes ownership of `raw` (a value the caller owns).
    pub(crate) fn own(cx: Ctx, raw: Raw) -> V {
        // SAFETY: a live context.
        V {
            rt: unsafe { qjs::JS_GetRuntime(cx) },
            raw,
        }
    }

    /// A new reference to `raw` (borrowed).
    pub(crate) fn dup(cx: Ctx, raw: Raw) -> V {
        // SAFETY: a live value.
        V::own(cx, unsafe { qjs::JS_DupValue(cx, raw) })
    }

    /// `raw` (owned), or the pending exception as `Err`.
    pub(crate) fn checked(cx: Ctx, raw: Raw) -> R<V> {
        // SAFETY: an inline tag check.
        if unsafe { qjs::JS_IsException(raw) } {
            Err(Throw)
        } else {
            Ok(V::own(cx, raw))
        }
    }

    pub(crate) const fn undefined() -> V {
        V {
            rt: ptr::null_mut(),
            raw: UNDEFINED,
        }
    }

    pub(crate) const fn null() -> V {
        V {
            rt: ptr::null_mut(),
            raw: NULL,
        }
    }

    pub(crate) fn bool(b: bool) -> V {
        V {
            rt: ptr::null_mut(),
            raw: if b { qjs::JS_TRUE } else { qjs::JS_FALSE },
        }
    }

    pub(crate) fn num(n: f64) -> V {
        V {
            rt: ptr::null_mut(),
            raw: qjs::JS_NewFloat64(n),
        }
    }

    /// The borrowed value.
    #[inline]
    pub(crate) fn raw(&self) -> Raw {
        self.raw
    }

    /// The owned reference, for the caller to hand on.
    pub(crate) fn take(self) -> Raw {
        let raw = self.raw;
        std::mem::forget(self);
        raw
    }

    /// Another reference.
    pub(crate) fn clone_ref(&self) -> V {
        // SAFETY: a live value; the new reference shares the runtime.
        V {
            rt: self.rt,
            raw: unsafe { qjs::JS_DupValueRT(self.rt_or_any(), self.raw) },
        }
    }

    fn rt_or_any(&self) -> *mut qjs::JSRuntime {
        self.rt
    }

    /// Moves the value out, leaving `undefined`.
    pub(crate) fn take_out(&mut self) -> V {
        std::mem::take(self)
    }

    pub(crate) fn is_undefined(&self) -> bool {
        is_undefined(self.raw)
    }

    pub(crate) fn is_nullish(&self) -> bool {
        is_nullish(self.raw)
    }
}

impl Default for V {
    fn default() -> V {
        V::undefined()
    }
}

impl std::fmt::Debug for V {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // SAFETY: reading the tag.
        write!(f, "V(tag {})", unsafe { qjs::JS_VALUE_GET_TAG(self.raw) })
    }
}

/// What values an object owns, for the cycle collector (every owned [`V`]
/// must be reported exactly once; one forgotten only keeps cycles alive).
pub(crate) trait Trace {
    fn trace(&self, mark: &mut dyn FnMut(Raw));
}

impl Trace for V {
    fn trace(&self, mark: &mut dyn FnMut(Raw)) {
        mark(self.raw);
    }
}

/// Plain Rust data holds no values.
macro_rules! no_values {
    ($($ty:ty),*) => {$(
        impl Trace for $ty {
            fn trace(&self, _: &mut dyn FnMut(Raw)) {}
        }
    )*};
}

no_values!(String, bool, u8, u16, u32, u64, usize, i32, i64, f64);

impl<T: Trace> Trace for Option<T> {
    fn trace(&self, mark: &mut dyn FnMut(Raw)) {
        if let Some(t) = self {
            t.trace(mark);
        }
    }
}

impl<T: Trace> Trace for Vec<T> {
    fn trace(&self, mark: &mut dyn FnMut(Raw)) {
        for t in self {
            t.trace(mark);
        }
    }
}

impl<T: Trace> Trace for std::collections::VecDeque<T> {
    fn trace(&self, mark: &mut dyn FnMut(Raw)) {
        for t in self {
            t.trace(mark);
        }
    }
}

impl<A: Trace, B: Trace> Trace for (A, B) {
    fn trace(&self, mark: &mut dyn FnMut(Raw)) {
        self.0.trace(mark);
        self.1.trace(mark);
    }
}

impl<A: Trace, B: Trace, C: Trace> Trace for (A, B, C) {
    fn trace(&self, mark: &mut dyn FnMut(Raw)) {
        self.0.trace(mark);
        self.1.trace(mark);
        self.2.trace(mark);
    }
}

/// Implements [`Trace`] for a struct by its fields holding values.
macro_rules! trace {
    ($ty:ty { $($field:ident),* $(,)? }) => {
        impl $crate::web::js::Trace for $ty {
            #[allow(unused_variables)]
            fn trace(&self, mark: &mut dyn FnMut($crate::web::js::Raw)) {
                $($crate::web::js::Trace::trace(&self.$field, mark);)*
            }
        }
    };
}
pub(crate) use trace;

// --- Values ---------------------------------------------------------------

#[inline]
pub(crate) fn is_undefined(v: Raw) -> bool {
    // SAFETY: an inline tag check.
    unsafe { qjs::JS_IsUndefined(v) }
}

#[inline]
pub(crate) fn is_nullish(v: Raw) -> bool {
    // SAFETY: inline tag checks.
    unsafe { qjs::JS_IsUndefined(v) || qjs::JS_IsNull(v) }
}

#[inline]
pub(crate) fn is_object(v: Raw) -> bool {
    // SAFETY: an inline tag check.
    unsafe { qjs::JS_IsObject(v) }
}

pub(crate) fn is_function(cx: Ctx, v: Raw) -> bool {
    // SAFETY: a live value.
    unsafe { qjs::JS_IsFunction(cx, v) }
}

pub(crate) fn same(a: Raw, b: Raw) -> bool {
    // SAFETY: SameValue of live values (no side effects).
    unsafe { qjs::JS_IsSameValue(ptr::null_mut(), a, b) }
}

/// A new string.
pub(crate) fn string(cx: Ctx, s: &str) -> R<V> {
    // SAFETY: a new string from valid UTF-8.
    V::checked(cx, unsafe {
        qjs::JS_NewStringLen(cx, s.as_ptr().cast(), s.len() as _)
    })
}

/// `ToString(v)` as a USVString (throws for symbols): lone surrogates,
/// which QuickJS hands out as 3-byte WTF-8 sequences, become one U+FFFD
/// each.
pub(crate) fn to_string(cx: Ctx, v: Raw) -> R<String> {
    // SAFETY: a live value; the C string is freed below.
    unsafe {
        let mut len = 0usize;
        let p = qjs::JS_ToCStringLen(cx, &mut len, v);
        if p.is_null() {
            return Err(Throw);
        }
        let bytes = std::slice::from_raw_parts(p.cast::<u8>(), len);
        let s = match std::str::from_utf8(bytes) {
            Ok(s) => s.to_owned(),
            Err(_) => from_wtf8(bytes),
        };
        qjs::JS_FreeCString(cx, p);
        Ok(s)
    }
}

/// `f` with `ToString(v)` as [`to_string`] reads it, borrowed when it is
/// valid UTF-8 (copied only to replace lone surrogates); `None` when that
/// throws.
pub(crate) fn with_usv_str<T>(cx: Ctx, v: Raw, f: impl FnOnce(&str) -> T) -> Option<T> {
    // SAFETY: a live value; the C string is freed after `f`.
    unsafe {
        let mut len = 0usize;
        let p = qjs::JS_ToCStringLen(cx, &mut len, v);
        if p.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(p.cast::<u8>(), len);
        let r = match std::str::from_utf8(bytes) {
            Ok(s) => f(s),
            Err(_) => f(&from_wtf8(bytes)),
        };
        qjs::JS_FreeCString(cx, p);
        Some(r)
    }
}

/// `ToString(v)` as WTF-8: UTF-8 with lone surrogates as 3-byte
/// sequences (for code that pairs surrogates across strings).
pub(crate) fn to_wtf8(cx: Ctx, v: Raw) -> R<Vec<u8>> {
    // SAFETY: a live value; the C string is freed below.
    unsafe {
        let mut len = 0usize;
        let p = qjs::JS_ToCStringLen(cx, &mut len, v);
        if p.is_null() {
            return Err(Throw);
        }
        let bytes = std::slice::from_raw_parts(p.cast::<u8>(), len).to_vec();
        qjs::JS_FreeCString(cx, p);
        Ok(bytes)
    }
}

/// WTF-8 (UTF-8 with encoded surrogates) as UTF-8, a U+FFFD for each
/// surrogate.
pub(crate) fn from_wtf8(bytes: &[u8]) -> String {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0xED
            && i + 2 < bytes.len()
            && (0xA0..=0xBF).contains(&bytes[i + 1])
            && (0x80..=0xBF).contains(&bytes[i + 2])
        {
            out.extend_from_slice("\u{FFFD}".as_bytes());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `ToString(v)` unless `v` is undefined (then `None`).
pub(crate) fn opt_string(cx: Ctx, v: Raw) -> R<Option<String>> {
    if is_undefined(v) {
        Ok(None)
    } else {
        to_string(cx, v).map(Some)
    }
}

/// `ToNumber(v)`.
#[inline]
pub(crate) fn to_number(cx: Ctx, v: Raw) -> R<f64> {
    // SAFETY: inline tag checks; a number is read without a call.
    unsafe {
        let tag = qjs::JS_VALUE_GET_TAG(v);
        if tag == qjs::JS_TAG_INT {
            return Ok(qjs::JS_VALUE_GET_INT(v) as f64);
        }
        if qjs::JS_TAG_IS_FLOAT64(tag) {
            return Ok(qjs::JS_VALUE_GET_FLOAT64(v));
        }
    }
    let mut n = 0f64;
    // SAFETY: converting a live value.
    if unsafe { qjs::JS_ToFloat64(cx, &mut n, v) } < 0 {
        return Err(Throw);
    }
    Ok(n)
}

/// `ToBoolean(v)`.
pub(crate) fn to_bool(cx: Ctx, v: Raw) -> bool {
    // SAFETY: converting a live value (never throws).
    unsafe { qjs::JS_ToBool(cx, v) == 1 }
}

/// WebIDL `[EnforceRange] unsigned long long`: a `TypeError` outside
/// 0..=2^53-1. A size past `usize` is `usize::MAX`, which no buffer has.
pub(crate) fn to_index(cx: Ctx, v: Raw) -> R<usize> {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    let n = to_number(cx, v)?.trunc();
    if (0.0..=MAX_SAFE_INTEGER).contains(&n) {
        // Saturating, as float casts are.
        Ok(n as usize)
    } else {
        Err(type_error(cx, "the number is out of range"))
    }
}

pub(crate) fn new_object(cx: Ctx) -> R<V> {
    // SAFETY: a new object.
    V::checked(cx, unsafe { qjs::JS_NewObject(cx) })
}

pub(crate) fn new_array(cx: Ctx, items: Vec<V>) -> R<V> {
    let mut raws: Vec<Raw> = items.into_iter().map(V::take).collect();
    // SAFETY: the array takes the items.
    V::checked(cx, unsafe {
        qjs::JS_NewArrayFrom(cx, raws.len() as c_int, raws.as_mut_ptr())
    })
}

/// As many items go through [`Items`] (8 KiB). More would hold a long array
/// twice.
const ITEMS: usize = 512;

/// A buffer for [`Items::new`]: 1 KiB, as a value without lists has it on the
/// stack too. Longer arrays get one from the heap.
pub(crate) const ITEM_BUFFER: [MaybeUninit<Raw>; 64] = [const { MaybeUninit::uninit() }; 64];

/// The items of the arrays being made, owned until their array takes them. One
/// buffer for nested arrays too, which would hold one per level.
pub(crate) struct Items<'a> {
    cx: Ctx,
    /// The first `len` are owned values.
    values: &'a mut [MaybeUninit<Raw>],
    len: usize,
    /// Whether a long array's items can be assigned, once known.
    assign: Option<bool>,
}

impl Drop for Items<'_> {
    fn drop(&mut self) {
        for value in &self.values[..self.len] {
            // SAFETY: owned values of a live context.
            unsafe { qjs::JS_FreeValue(self.cx, value.assume_init()) };
        }
    }
}

impl<'a> Items<'a> {
    pub(crate) fn new(cx: Ctx, buffer: &'a mut [MaybeUninit<Raw>]) -> Items<'a> {
        Items {
            cx,
            values: buffer,
            len: 0,
            assign: None,
        }
    }

    /// An array of `make` for each of `items`, every one a property of its own
    /// whatever the prototypes have. `make` runs no app code.
    #[inline]
    pub(crate) fn array_of<T>(
        &mut self,
        items: &[T],
        make: impl Fn(&mut Items, &T) -> R<V>,
    ) -> R<V> {
        if items.len() > ITEMS {
            self.array_one_by_one(items, make)
        } else if items.len() > self.values.len() - self.len {
            self.array_with_more_room(items, make)
        } else {
            self.array_at_once(items, make)
        }
    }

    /// [`Items::array_of`] through the buffer, which has the room.
    #[inline(never)]
    fn array_at_once<T>(&mut self, items: &[T], make: impl Fn(&mut Items, &T) -> R<V>) -> R<V> {
        let start = self.len;
        for item in items {
            let value = make(self, item)?.take();
            self.values[self.len].write(value);
            self.len += 1;
        }
        // The array's, no more the buffer's.
        self.len = start;
        let values = self.values[start..].as_ptr().cast::<Raw>();
        // SAFETY: the array takes the values from `start` on, also when it
        // cannot be made.
        V::checked(self.cx, unsafe {
            qjs::JS_NewArrayFrom(self.cx, items.len() as c_int, values)
        })
    }

    /// [`Items::array_of`] through another buffer: the outer arrays' items
    /// fill this one.
    #[inline(never)]
    fn array_with_more_room<T>(
        &mut self,
        items: &[T],
        make: impl Fn(&mut Items, &T) -> R<V>,
    ) -> R<V> {
        // Little more than these need, for the lists in them: many levels may
        // each hold one.
        let mut buffer = Vec::with_capacity(items.len().max(64));
        let mut more = Items::new(self.cx, buffer.spare_capacity_mut());
        more.array_at_once(items, make)
    }

    /// [`Items::array_of`] without the buffer.
    #[inline(never)]
    fn array_one_by_one<T>(&mut self, items: &[T], make: impl Fn(&mut Items, &T) -> R<V>) -> R<V> {
        let cx = self.cx;
        let array = new_array(cx, Vec::new())?;
        // Assigned where no prototype has the index, an item becomes the
        // array's own too, and faster. The prototypes stay as they are:
        // `make` runs no app code.
        let assign = match self.assign {
            Some(assign) => assign,
            None => !inherits_an_index(cx, array.raw())?,
        };
        self.assign = Some(assign);
        for (i, item) in items.iter().enumerate() {
            let value = make(self, item)?.take();
            // SAFETY: a live array, which takes the value.
            let r = unsafe {
                if assign {
                    qjs::JS_SetPropertyUint32(cx, array.raw(), i as u32, value)
                } else {
                    let flags = qjs::JS_PROP_C_W_E as c_int;
                    qjs::JS_DefinePropertyValueUint32(cx, array.raw(), i as u32, value, flags)
                }
            };
            if r < 0 {
                return Err(Throw);
            }
        }
        Ok(array)
    }
}

/// Whether an item assigned to `array` may meet a prototype's: one has an
/// index of its own, or is no plain object or array (a proxy, a string).
fn inherits_an_index(cx: Ctx, array: Raw) -> R<bool> {
    let plain = new_object(cx)?;
    let mut object = V::dup(cx, array);
    // SAFETY: live objects; the names are owned until freed.
    unsafe {
        loop {
            object = V::checked(cx, qjs::JS_GetPrototype(cx, object.raw()))?;
            if !is_object(object.raw()) {
                return Ok(false);
            }
            if !qjs::JS_IsArray(object.raw())
                && qjs::JS_GetClassID(object.raw()) != qjs::JS_GetClassID(plain.raw())
            {
                return Ok(true);
            }
            let (mut names, mut len) = (ptr::null_mut(), 0);
            let flags = qjs::JS_GPN_STRING_MASK as c_int;
            if qjs::JS_GetOwnPropertyNames(cx, &mut names, &mut len, object.raw(), flags) < 0 {
                return Err(Throw);
            }
            // QuickJS makes the atom of an index from the number, with this
            // bit, and lists those first.
            let index = len > 0 && (*names).atom & (1 << 31) != 0;
            qjs::JS_FreePropertyEnum(cx, names, len);
            if index {
                return Ok(true);
            }
        }
    }
}

pub(crate) fn global(cx: Ctx) -> V {
    // SAFETY: a new reference to the global object.
    V::own(cx, unsafe { qjs::JS_GetGlobalObject(cx) })
}

fn cstr(key: &str) -> CString {
    CString::new(key).unwrap_or_default()
}

/// The atom of `key` (owned): from the key's bytes, not a C string, so
/// no allocation, and a key with a NUL in it keeps all of its name.
fn new_atom(cx: Ctx, key: &str) -> R<qjs::JSAtom> {
    // SAFETY: QuickJS copies the bytes.
    let atom = unsafe { qjs::JS_NewAtomLen(cx, key.as_ptr().cast(), key.len() as _) };
    if atom == qjs::JS_ATOM_NULL {
        Err(Throw)
    } else {
        Ok(atom)
    }
}

/// `obj[key]`.
pub(crate) fn get(cx: Ctx, obj: Raw, key: &str) -> R<V> {
    // Decoding a long list of objects reads their fields this way.
    let atom = new_atom(cx, key)?;
    // SAFETY: a live object (getters may run JS); the atom is ours to free.
    unsafe {
        let value = qjs::JS_GetProperty(cx, obj, atom);
        qjs::JS_FreeAtom(cx, atom);
        V::checked(cx, value)
    }
}

/// `obj[atom]`.
pub(crate) fn get_atom(cx: Ctx, obj: Raw, atom: qjs::JSAtom) -> R<V> {
    // SAFETY: a live object (getters may run JS).
    V::checked(cx, unsafe { qjs::JS_GetProperty(cx, obj, atom) })
}

/// Defines data property `key` (writable, configurable; `enumerable`).
pub(crate) fn define(cx: Ctx, obj: Raw, key: &str, value: V, enumerable: bool) -> R<()> {
    try_define(cx, obj, key, value, enumerable).map(|_| ())
}

/// [`define`], and whether `obj` took the property: a frozen or a sealed one
/// refuses, with no exception.
fn try_define(cx: Ctx, obj: Raw, key: &str, value: V, enumerable: bool) -> R<bool> {
    let mut flags = qjs::JS_PROP_WRITABLE | qjs::JS_PROP_CONFIGURABLE;
    if enumerable {
        flags |= qjs::JS_PROP_ENUMERABLE;
    }
    // `value` is dropped (freed) when the atom cannot be made.
    let atom = new_atom(cx, key)?;
    // SAFETY: the property takes the value; the atom is ours to free.
    let r = unsafe {
        let r = qjs::JS_DefinePropertyValue(cx, obj, atom, value.take(), flags as c_int);
        qjs::JS_FreeAtom(cx, atom);
        r
    };
    if r < 0 { Err(Throw) } else { Ok(r > 0) }
}

/// An app's assignment to lazy global `name`: a property in place of the
/// accessor. Throws when the accessor cannot go, rather than lose the value
/// (on a sealed `globalThis` too, where a plain property could be assigned).
pub(crate) fn assign_global(cx: Ctx, name: &str, value: V, enumerable: bool) -> R<()> {
    if try_define(cx, global(cx).raw(), name, value, enumerable)? {
        return Ok(());
    }
    Err(type_error(
        cx,
        &format!("cannot assign to {name}: globalThis is frozen or sealed"),
    ))
}

/// `{ value, done }`.
pub(crate) fn iter_result(cx: Ctx, value: V, done: bool) -> R<V> {
    let o = new_object(cx)?;
    define(cx, o.raw(), "value", value, true)?;
    define(cx, o.raw(), "done", V::bool(done), true)?;
    Ok(o)
}

/// `f.call(this, ...args)`.
pub(crate) fn call(cx: Ctx, f: Raw, this: Raw, args: &[Raw]) -> R<V> {
    let mut args = args.to_vec();
    // SAFETY: borrowed arguments; the result is owned.
    V::checked(cx, unsafe {
        qjs::JS_Call(cx, f, this, args.len() as c_int, args.as_mut_ptr())
    })
}

/// `obj[name](...args)`.
pub(crate) fn invoke(cx: Ctx, obj: Raw, name: &str, args: &[Raw]) -> R<V> {
    let f = get(cx, obj, name)?;
    call(cx, f.raw(), obj, args)
}

/// `new f(...args)`.
pub(crate) fn construct(cx: Ctx, f: Raw, args: &[Raw]) -> R<V> {
    let mut args = args.to_vec();
    // SAFETY: borrowed arguments; the result is owned.
    V::checked(cx, unsafe {
        qjs::JS_CallConstructor(cx, f, args.len() as c_int, args.as_mut_ptr())
    })
}

/// `GetMethod(obj, name)`: the function, `None` when undefined or null;
/// throws when it is something else.
pub(crate) fn get_method(cx: Ctx, obj: Raw, name: &str) -> R<Option<V>> {
    let f = get(cx, obj, name)?;
    if f.is_nullish() {
        return Ok(None);
    }
    if !is_function(cx, f.raw()) {
        return Err(type_error(cx, &format!("{name} is not a function")));
    }
    Ok(Some(f))
}

// --- Errors ---------------------------------------------------------------

pub(crate) fn type_error(cx: Ctx, message: &str) -> Throw {
    let m = cstr(message);
    // SAFETY: throws on a live context; `%s` keeps the message literal.
    unsafe { qjs::JS_ThrowTypeError(cx, c"%s".as_ptr(), m.as_ptr()) };
    Throw
}

pub(crate) fn range_error(cx: Ctx, message: &str) -> Throw {
    let m = cstr(message);
    // SAFETY: as above.
    unsafe { qjs::JS_ThrowRangeError(cx, c"%s".as_ptr(), m.as_ptr()) };
    Throw
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn syntax_error(cx: Ctx, message: &str) -> Throw {
    let m = cstr(message);
    // SAFETY: as above.
    unsafe { qjs::JS_ThrowSyntaxError(cx, c"%s".as_ptr(), m.as_ptr()) };
    Throw
}

/// Throws `value`.
pub(crate) fn throw(cx: Ctx, value: V) -> Throw {
    // SAFETY: the exception takes the value.
    unsafe { qjs::JS_Throw(cx, value.take()) };
    Throw
}

/// The pending exception, cleared.
pub(crate) fn take_exception(cx: Ctx) -> V {
    // SAFETY: an owned value (the exception, or uninitialized when none).
    V::own(cx, unsafe { qjs::JS_GetException(cx) })
}

/// A new `DOMException(message, name)`.
pub(crate) fn dom_exception(cx: Ctx, message: &str, name: &str) -> R<V> {
    let g = global(cx);
    let class = get(cx, g.raw(), "DOMException")?;
    let (m, n) = (string(cx, message)?, string(cx, name)?);
    construct(cx, class.raw(), &[m.raw(), n.raw()])
}

/// Throws `DOMException(message, name)`.
pub(crate) fn throw_dom(cx: Ctx, message: &str, name: &str) -> Throw {
    match dom_exception(cx, message, name) {
        Ok(e) => throw(cx, e),
        Err(t) => t,
    }
}

unsafe extern "C" fn rethrow(cx: Ctx, argc: c_int, argv: *mut Raw) -> Raw {
    // SAFETY: the job's one argument, dup'd for the throw.
    unsafe {
        let e = Args::new(argc, argv).get(0);
        qjs::JS_Throw(cx, qjs::JS_DupValue(cx, e))
    }
}

/// Reports `error` as uncaught without interrupting the caller (the
/// specs' "report an exception": a listener that threw, ...).
pub(crate) fn report(cx: Ctx, error: V) {
    let mut args = [error.raw()];
    // SAFETY: the job keeps its own reference to the argument.
    unsafe { qjs::JS_EnqueueJob(cx, Some(rethrow), 1, args.as_mut_ptr()) };
}

/// Reports the pending exception.
pub(crate) fn report_exception(cx: Ctx) {
    report(cx, take_exception(cx));
}

/// A `TypeError(message)` value (not thrown).
pub(crate) fn type_error_value(cx: Ctx, message: &str) -> V {
    let _ = type_error(cx, message);
    take_exception(cx)
}

// --- Natives --------------------------------------------------------------

/// The arguments of a native call.
#[derive(Clone, Copy)]
pub(crate) struct Args<'a>(&'a [Raw]);

impl<'a> Args<'a> {
    /// # Safety
    ///
    /// `argv` holds `argc` live values for the call.
    pub(crate) unsafe fn new(argc: c_int, argv: *mut Raw) -> Args<'a> {
        if argc <= 0 || argv.is_null() {
            Args(&[])
        } else {
            // SAFETY: per the contract.
            Args(unsafe { std::slice::from_raw_parts(argv, argc as usize) })
        }
    }

    /// Argument `i` (undefined when missing).
    #[inline]
    pub(crate) fn get(&self, i: usize) -> Raw {
        self.0.get(i).copied().unwrap_or(UNDEFINED)
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

/// Defines native `$name` from a body returning `R<V>`.
macro_rules! native {
    ($(#[$m:meta])* fn $name:ident($cx:ident, $this:ident, $args:ident) $body:block) => {
        $(#[$m])*
        pub(crate) unsafe extern "C" fn $name(
            cx: $crate::web::js::Ctx,
            this: $crate::web::js::Raw,
            argc: std::ffi::c_int,
            argv: *mut $crate::web::js::Raw,
        ) -> $crate::web::js::Raw {
            #[allow(unused_variables)]
            fn body(
                $cx: $crate::web::js::Ctx,
                $this: $crate::web::js::Raw,
                $args: $crate::web::js::Args<'_>,
            ) -> $crate::web::js::R<$crate::web::js::V> $body
            // SAFETY: QuickJS passes `argc` live arguments.
            let args = unsafe { $crate::web::js::Args::new(argc, argv) };
            match body(cx, this, args) {
                Ok(v) => v.take(),
                Err(_) => rquickjs::qjs::JS_EXCEPTION,
            }
        }
    };
}
pub(crate) use native;

/// A plain function `name`.
pub(crate) fn function(cx: Ctx, name: &CStr, f: Native, length: c_int) -> R<V> {
    // SAFETY: a plain C function.
    V::checked(cx, unsafe {
        qjs::JS_NewCFunction2(
            cx,
            Some(f),
            name.as_ptr(),
            length,
            qjs::JSCFunctionEnum_JS_CFUNC_generic,
            0,
        )
    })
}

// --- Closures -------------------------------------------------------------

/// A closure's code: its captured values and the call's arguments.
pub(crate) type ClosureFn = Box<dyn Fn(Ctx, &[V], Args<'_>) -> R<V>>;

/// The data of a closure object.
pub(crate) struct Closure {
    pub(crate) f: ClosureFn,
    /// JS values it uses (marked; Rust state goes in `f`'s captures).
    pub(crate) captures: Vec<V>,
}

trace!(Closure { captures });

/// A function running `f` with `captures`.
pub(crate) fn closure(
    cx: Ctx,
    captures: Vec<V>,
    f: impl Fn(Ctx, &[V], Args<'_>) -> R<V> + 'static,
) -> R<V> {
    super::new_closure(
        cx,
        Closure {
            f: Box::new(f),
            captures,
        },
    )
}

// --- Promises -------------------------------------------------------------

/// A new promise and its resolving functions.
pub(crate) struct Deferred {
    pub(crate) promise: V,
    pub(crate) resolve: V,
    pub(crate) reject: V,
}

trace!(Deferred {
    promise,
    resolve,
    reject
});

impl Deferred {
    pub(crate) fn new(cx: Ctx) -> R<Deferred> {
        let mut funcs = [UNDEFINED; 2];
        // SAFETY: a new promise; the functions are owned.
        let promise = V::checked(cx, unsafe {
            qjs::JS_NewPromiseCapability(cx, funcs.as_mut_ptr())
        })?;
        Ok(Deferred {
            promise,
            resolve: V::own(cx, funcs[0]),
            reject: V::own(cx, funcs[1]),
        })
    }

    /// Resolves with `value` (later calls do nothing).
    pub(crate) fn resolve(&self, cx: Ctx, value: Raw) {
        let _ = call(cx, self.resolve.raw(), UNDEFINED, &[value]);
    }

    /// Rejects with `reason`.
    pub(crate) fn reject(&self, cx: Ctx, reason: Raw) {
        let _ = call(cx, self.reject.raw(), UNDEFINED, &[reason]);
    }
}

/// `Promise.resolve(value)` (a new promise, also for promises).
pub(crate) fn resolved(cx: Ctx, value: Raw) -> R<V> {
    let d = Deferred::new(cx)?;
    d.resolve(cx, value);
    Ok(d.promise)
}

/// A promise rejected with `reason`.
pub(crate) fn rejected(cx: Ctx, reason: Raw) -> R<V> {
    let d = Deferred::new(cx)?;
    d.reject(cx, reason);
    Ok(d.promise)
}

/// A promise rejected with the pending exception.
pub(crate) fn rejected_with_exception(cx: Ctx) -> R<V> {
    let e = take_exception(cx);
    rejected(cx, e.raw())
}

/// `r`, what a native returning a promise made, as a promise: an exception
/// (a wrong argument, an op past the limit) rejects it instead, as every
/// call returning a promise does; an uncatchable one (an interrupt) stays
/// thrown.
pub(crate) fn rejecting(cx: Ctx, r: Raw) -> Raw {
    // SAFETY: a check of a live value.
    if !unsafe { qjs::JS_IsException(r) } {
        return r;
    }
    let e = take_exception(cx);
    // SAFETY: a check of a live value.
    if unsafe { qjs::JS_IsUncatchableError(e.raw()) } {
        let _ = throw(cx, e);
        return qjs::JS_EXCEPTION;
    }
    match rejected(cx, e.raw()) {
        Ok(p) => p.take(),
        Err(Throw) => qjs::JS_EXCEPTION,
    }
}

/// The result of `f` as a promise: its value, or rejected with what it
/// threw.
pub(crate) fn promise_of(cx: Ctx, f: impl FnOnce() -> R<V>) -> R<V> {
    match f() {
        Ok(v) => resolved(cx, v.raw()),
        Err(Throw) => rejected_with_exception(cx),
    }
}

/// Marks `promise` handled (no unhandled-rejection report).
pub(crate) fn mark_handled(cx: Ctx, promise: Raw) {
    // SAFETY: a live promise (no-op for other values).
    unsafe { qjs::JS_PromiseMarkAsHandled(cx, promise) };
}

/// `promise.then(on_ok, on_err)`, through the intrinsic `then` (as the
/// specs' "react to" does, unaffected by an overridden `then`).
pub(crate) fn then(cx: Ctx, promise: Raw, on_ok: Raw, on_err: Raw) -> R<V> {
    let p = if unsafe { qjs::JS_IsPromise(promise) } {
        V::dup(cx, promise)
    } else {
        resolved(cx, promise)?
    };
    let then = super::intrinsic_then(cx)?;
    call(cx, then.raw(), p.raw(), &[on_ok, on_err])
}

/// Reacts to `promise` with Rust code (its result discarded and handled).
pub(crate) fn upon(
    cx: Ctx,
    promise: Raw,
    captures: Vec<V>,
    on_ok: impl Fn(Ctx, &[V], Raw) -> R<()> + 'static,
    on_err: impl Fn(Ctx, &[V], Raw) -> R<()> + 'static,
) -> R<()> {
    let ok = closure(
        cx,
        captures.iter().map(V::clone_ref).collect(),
        move |cx, c, args| {
            on_ok(cx, c, args.get(0))?;
            Ok(V::undefined())
        },
    )?;
    let err = closure(cx, captures, move |cx, c, args| {
        on_err(cx, c, args.get(0))?;
        Ok(V::undefined())
    })?;
    let p = then(cx, promise, ok.raw(), err.raw())?;
    mark_handled(cx, p.raw());
    Ok(())
}

// --- Iteration ------------------------------------------------------------

/// Calls `f` with each value `iterable` yields (sync iteration protocol).
pub(crate) fn for_each(cx: Ctx, iterable: Raw, mut f: impl FnMut(V) -> R<()>) -> R<()> {
    let method = get_atom(cx, iterable, qjs::JS_ATOM_Symbol_iterator as _)?;
    if !is_function(cx, method.raw()) {
        return Err(type_error(cx, "value is not iterable"));
    }
    let iterator = call(cx, method.raw(), iterable, &[])?;
    if !is_object(iterator.raw()) {
        return Err(type_error(cx, "iterator is not an object"));
    }
    let next = get(cx, iterator.raw(), "next")?;
    loop {
        let r = call(cx, next.raw(), iterator.raw(), &[])?;
        if !is_object(r.raw()) {
            return Err(type_error(cx, "iterator result is not an object"));
        }
        let done = get(cx, r.raw(), "done")?;
        if to_bool(cx, done.raw()) {
            return Ok(());
        }
        let value = get(cx, r.raw(), "value")?;
        if let Err(t) = f(value) {
            // Close the iterator, keeping the first error.
            let e = take_exception(cx);
            if let Ok(Some(ret)) = get_method(cx, iterator.raw(), "return") {
                let _ = call(cx, ret.raw(), iterator.raw(), &[]);
            }
            let _ = take_exception(cx);
            let _ = throw(cx, e);
            return Err(t);
        }
    }
}

/// Whether `v` has a callable `Symbol.iterator`.
pub(crate) fn is_iterable(cx: Ctx, v: Raw) -> R<bool> {
    if !is_object(v) {
        return Ok(false);
    }
    let m = get_atom(cx, v, qjs::JS_ATOM_Symbol_iterator as _)?;
    Ok(is_function(cx, m.raw()))
}

/// The own enumerable string keys of `obj`, with their values (a WebIDL
/// record).
pub(crate) fn record(cx: Ctx, obj: Raw) -> R<Vec<(String, V)>> {
    let mut tab: *mut qjs::JSPropertyEnum = ptr::null_mut();
    let mut len: u32 = 0;
    let flags = qjs::JS_GPN_STRING_MASK | qjs::JS_GPN_ENUM_ONLY;
    // SAFETY: enumerating a live object; the table is freed below.
    if unsafe { qjs::JS_GetOwnPropertyNames(cx, &mut tab, &mut len, obj, flags as c_int) } < 0 {
        return Err(Throw);
    }
    let mut out = Vec::with_capacity(len as usize);
    let mut result = Ok(());
    for i in 0..len as usize {
        // SAFETY: `len` entries.
        let atom = unsafe { (*tab.add(i)).atom };
        let key = V::own(cx, unsafe { qjs::JS_AtomToString(cx, atom) });
        let value = get_atom(cx, obj, atom);
        match (to_string(cx, key.raw()), value) {
            (Ok(k), Ok(v)) => out.push((k, v)),
            _ => {
                result = Err(Throw);
                break;
            }
        }
    }
    // SAFETY: the table from above.
    unsafe { qjs::JS_FreePropertyEnum(cx, tab, len) };
    result.map(|()| out)
}

// --- Bytes ----------------------------------------------------------------

/// Where the bytes of an ArrayBuffer or a view are, and how many: never
/// null, and none for a detached buffer. Valid until JS runs.
fn raw_bytes(cx: Ctx, v: Raw) -> Option<(NonNull<u8>, usize)> {
    let whole = |buffer: Raw| {
        let mut len: qjs::size_t = 0;
        // SAFETY: reads a live value.
        let p = unsafe { qjs::JS_GetArrayBuffer(cx, &mut len, buffer) };
        match NonNull::new(p) {
            Some(p) => (p, len as usize),
            None => {
                let _ = take_exception(cx);
                (NonNull::dangling(), 0)
            }
        }
    };
    // SAFETY: an inline check of a live value.
    if unsafe { qjs::JS_IsArrayBuffer(v) } {
        return Some(whole(v));
    }
    let view = view(cx, v)?;
    let (p, len) = whole(view.buffer.raw());
    let end = view.offset.saturating_add(view.length).min(len);
    let start = view.offset.min(end);
    // SAFETY: `start` is within the buffer's `len` bytes.
    Some((unsafe { p.add(start) }, end - start))
}

/// The bytes of an ArrayBuffer or a view (borrowed until JS runs).
///
/// # Safety
///
/// The slice is valid until the buffer is detached, resized or freed: use
/// it before running any JS.
pub(crate) unsafe fn bytes_of<'a>(cx: Ctx, v: Raw) -> Option<&'a [u8]> {
    let (p, len) = raw_bytes(cx, v)?;
    // SAFETY: `len` live bytes at `p`; per the contract for how long.
    Some(unsafe { std::slice::from_raw_parts(p.as_ptr(), len) })
}

/// The bytes of an ArrayBuffer or a view, writable.
///
/// # Safety
///
/// As [`bytes_of`], and no other slice of the same bytes is in use.
pub(crate) unsafe fn bytes_mut<'a>(cx: Ctx, v: Raw) -> Option<&'a mut [u8]> {
    let (p, len) = raw_bytes(cx, v)?;
    // SAFETY: `len` live bytes at `p`, a pointer QuickJS gives for writing;
    // per the contract for how long and that nothing else borrows them.
    Some(unsafe { std::slice::from_raw_parts_mut(p.as_ptr(), len) })
}

/// Copies the bytes of a BufferSource (`None`: not one).
pub(crate) fn buffer_source(cx: Ctx, v: Raw) -> Option<Vec<u8>> {
    // SAFETY: copied before any JS runs.
    unsafe { bytes_of(cx, v) }.map(<[u8]>::to_vec)
}

/// An ArrayBufferView's buffer, byte offset and length; its element size
/// and typed array kind (`None` for a DataView).
pub(crate) struct View {
    pub(crate) buffer: V,
    pub(crate) offset: usize,
    pub(crate) length: usize,
    pub(crate) element: usize,
    pub(crate) kind: Option<c_int>,
}

/// `v` as an ArrayBufferView.
pub(crate) fn view(cx: Ctx, v: Raw) -> Option<View> {
    if !is_object(v) {
        return None;
    }
    // SAFETY: inline checks and reads of a live value.
    unsafe {
        let kind = qjs::JS_GetTypedArrayType(v);
        if kind >= 0 {
            let (mut offset, mut length, mut element): (qjs::size_t, qjs::size_t, qjs::size_t) =
                (0, 0, 0);
            let buffer = qjs::JS_GetTypedArrayBuffer(cx, v, &mut offset, &mut length, &mut element);
            if qjs::JS_IsException(buffer) {
                let _ = take_exception(cx);
                return None;
            }
            return Some(View {
                buffer: V::own(cx, buffer),
                offset: offset as usize,
                length: length as usize,
                element: element as usize,
                kind: Some(kind),
            });
        }
    }
    // SAFETY: an inline check of a live value.
    if !unsafe { qjs::JS_IsDataView(v) } {
        return None;
    }
    // By the engine's own getters: QuickJS has no C API for a DataView's
    // fields, and the app may define properties of these names.
    let read = |getter: usize| {
        let getter = super::web(cx).data_view.get(getter)?.clone_ref();
        match call(cx, getter.raw(), v, &[]) {
            Ok(value) => Some(value),
            Err(Throw) => {
                // The buffer is detached, or shrank below the view.
                let _ = take_exception(cx);
                None
            }
        }
    };
    let buffer = read(0)?;
    let (offset, length) = (read(1)?, read(2)?);
    Some(View {
        buffer,
        offset: to_number(cx, offset.raw()).ok()? as usize,
        length: to_number(cx, length.raw()).ok()? as usize,
        element: 1,
        kind: None,
    })
}

/// The getters [`view`] reads a DataView with (`buffer`, `byteOffset`,
/// `byteLength`), taken before the app can replace them.
pub(crate) fn data_view_getters(cx: Ctx) -> R<Vec<V>> {
    let g = global(cx);
    let data_view = get(cx, g.raw(), "DataView")?;
    let proto = get(cx, data_view.raw(), "prototype")?;
    ["buffer", "byteOffset", "byteLength"]
        .into_iter()
        .map(|name| {
            let atom = new_atom(cx, name)?;
            // SAFETY: reads an own property's descriptor, whose values are
            // owned when it is found.
            unsafe {
                let mut desc = std::mem::zeroed::<qjs::JSPropertyDescriptor>();
                let found = qjs::JS_GetOwnProperty(cx, &mut desc, proto.raw(), atom);
                qjs::JS_FreeAtom(cx, atom);
                if found < 0 {
                    return Err(Throw);
                }
                if found == 0 {
                    return Err(type_error(cx, "DataView.prototype lacks a getter"));
                }
                qjs::JS_FreeValue(cx, desc.value);
                qjs::JS_FreeValue(cx, desc.setter);
                Ok(V::own(cx, desc.getter))
            }
        })
        .collect()
}

/// A new ArrayBuffer holding `bytes`.
pub(crate) fn array_buffer(cx: Ctx, bytes: &[u8]) -> R<V> {
    // SAFETY: a copy into a new buffer.
    V::checked(cx, unsafe {
        qjs::JS_NewArrayBufferCopy(cx, bytes.as_ptr(), bytes.len() as _)
    })
}

/// A new ArrayBuffer of `len` zeros, allocated in the JS heap: a `len` it
/// has no room for throws.
pub(crate) fn zeroed_buffer(cx: Ctx, len: usize) -> R<V> {
    let len = V::num(len as f64);
    let mut args = [len.raw()];
    // SAFETY: a new typed array of a length, and its buffer.
    unsafe {
        let array = V::checked(
            cx,
            qjs::JS_NewTypedArray(
                cx,
                1,
                args.as_mut_ptr(),
                qjs::JSTypedArrayEnum_JS_TYPED_ARRAY_UINT8,
            ),
        )?;
        let none = ptr::null_mut();
        V::checked(
            cx,
            qjs::JS_GetTypedArrayBuffer(cx, array.raw(), none, none, none),
        )
    }
}

/// A new Uint8Array holding `bytes`.
pub(crate) fn uint8_array(cx: Ctx, bytes: &[u8]) -> R<V> {
    // SAFETY: a copy into a new array.
    V::checked(cx, unsafe {
        qjs::JS_NewUint8ArrayCopy(cx, bytes.as_ptr(), bytes.len() as _)
    })
}

/// A new Uint8Array of a large file's `copy`, whose memory it uses.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn file_array(cx: Ctx, copy: FileBytes) -> R<V> {
    /// What the buffer's bytes are in.
    enum Bytes {
        Copy(FileBytes),
        /// The engine's own memory, once `transfer` made the buffer longer
        /// than the file: of the app's memory limit, as any buffer.
        Memory(*mut c_void),
    }

    /// Frees the buffer (`size` 0), or gives it `size` bytes, the first of
    /// them those there were.
    unsafe extern "C" fn resize(
        rt: *mut qjs::JSRuntime,
        bytes: *mut c_void,
        _: *mut c_void,
        size: qjs::size_t,
    ) -> *mut c_void {
        let bytes = bytes.cast::<Bytes>();
        if size == 0 {
            // SAFETY: the box `file_array` gave the buffer, once.
            if let Bytes::Memory(at) = *unsafe { Box::from_raw(bytes) } {
                // SAFETY: memory from below, which the buffer is done with.
                unsafe { qjs::js_free_rt(rt, at) };
            }
            return ptr::null_mut();
        }
        // SAFETY: the buffer still has its box, and only the buffer.
        let bytes = unsafe { &mut *bytes };
        let at = match bytes {
            Bytes::Copy(copy) if size as usize <= copy.0.len() => {
                return copy.0.as_ptr().cast();
            }
            Bytes::Copy(copy) => {
                // SAFETY: a live runtime; the new memory is longer than the
                // copy, whose bytes nothing else uses meanwhile.
                unsafe {
                    let at = qjs::js_malloc_rt(rt, size);
                    if !at.is_null() {
                        ptr::copy_nonoverlapping(copy.0.as_ptr(), at.cast(), copy.0.len());
                    }
                    at
                }
            }
            // SAFETY: memory from here; it stays when there is no more.
            Bytes::Memory(at) => unsafe { qjs::js_realloc_rt(rt, *at, size) },
        };
        if !at.is_null() {
            *bytes = Bytes::Memory(at);
        }
        at
    }

    let (at, len) = (copy.0.as_ptr(), copy.0.len());
    let bytes = Box::into_raw(Box::new(Bytes::Copy(copy)));
    // SAFETY: `len` bytes that are there until `resize` frees them.
    let buffer = V::checked(cx, unsafe {
        qjs::JS_NewArrayBuffer(cx, at, len as _, 0, Some(resize), bytes.cast(), false)
    })
    .inspect_err(|_| {
        // SAFETY: a buffer that was not made took nothing.
        drop(unsafe { Box::from_raw(bytes) });
    })?;
    let kind = qjs::JSTypedArrayEnum_JS_TYPED_ARRAY_UINT8 as c_int;
    new_view(cx, Some(kind), buffer.raw(), 0, len)
}

/// The bytes of an ArrayBuffer or a view as they are now, when it is one of
/// the large files `files` ([`file_array`]'s): not read here, but by whoever
/// uses them, so this thread does not wait for the disk (where the system can:
/// `FileCopy::part`). With the file, for what it takes of the quota. `None`:
/// copy them.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn file_part(
    cx: Ctx,
    files: &[std::rc::Weak<(nsh_core::runtime::FileCopy, nsh_core::element::Held)>],
    v: Raw,
) -> Option<(nsh_core::ImageData, FileBytes)> {
    /// Copying less than this costs less than mapping it.
    const LEAST: usize = 64 * 1024;
    let (at, len) = raw_bytes(cx, v)?;
    if len < LEAST {
        return None;
    }
    files
        .iter()
        .filter_map(std::rc::Weak::upgrade)
        .find_map(|file| {
            let start = (at.as_ptr() as usize).checked_sub(file.0.as_ptr() as usize)?;
            let part = file.0.part(start..start.checked_add(len)?)?;
            Some((part, file))
        })
}

/// A large file's bytes and what they take of the app's quota.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type FileBytes = std::rc::Rc<(nsh_core::runtime::FileCopy, nsh_core::element::Held)>;

/// A new typed array of `kind` over `buffer[offset..]` with `length`
/// elements (`kind` `None`: a DataView of `length` bytes).
pub(crate) fn new_view(
    cx: Ctx,
    kind: Option<c_int>,
    buffer: Raw,
    offset: usize,
    length: usize,
) -> R<V> {
    let (o, l) = (V::num(offset as f64), V::num(length as f64));
    match kind {
        Some(kind) => {
            let mut args = [buffer, o.raw(), l.raw()];
            // SAFETY: borrowed arguments; a new view.
            V::checked(cx, unsafe {
                qjs::JS_NewTypedArray(cx, 3, args.as_mut_ptr(), kind as qjs::JSTypedArrayEnum)
            })
        }
        None => {
            let g = global(cx);
            let data_view = get(cx, g.raw(), "DataView")?;
            construct(cx, data_view.raw(), &[buffer, o.raw(), l.raw()])
        }
    }
}

/// Moves `buffer`'s bytes to a new ArrayBuffer and detaches it (the
/// specs' TransferArrayBuffer).
pub(crate) fn transfer(cx: Ctx, buffer: Raw) -> R<V> {
    // SAFETY: copied before detaching; nothing else runs in between.
    let bytes = unsafe { bytes_of(cx, buffer) }
        .ok_or_else(|| type_error(cx, "not an ArrayBuffer"))?
        .to_vec();
    if is_detached(cx, buffer) {
        return Err(type_error(cx, "the ArrayBuffer is detached"));
    }
    // SAFETY: a live ArrayBuffer.
    unsafe { qjs::JS_DetachArrayBuffer(cx, buffer) };
    array_buffer(cx, &bytes)
}

/// Whether ArrayBuffer `buffer` is detached: as the engine has it, not by
/// its `detached`, which the app may define.
pub(crate) fn is_detached(cx: Ctx, buffer: Raw) -> bool {
    let mut len: qjs::size_t = 0;
    // SAFETY: reads a live value.
    let p = unsafe { qjs::JS_GetArrayBuffer(cx, &mut len, buffer) };
    // Null for a detached buffer, with an exception.
    p.is_null() && is_object(take_exception(cx).raw())
}

/// Raw pointer to an object's opaque data, of either web class.
pub(crate) fn opaque(v: Raw, class: qjs::JSClassID) -> *mut c_void {
    // SAFETY: reading the opaque of a live value (null for other classes).
    unsafe { qjs::JS_GetOpaque(v, class) }
}

#[cfg(test)]
mod tests {
    use rquickjs::{Context, Runtime};

    use super::*;

    /// A large file's array is a plain one, and the file's copy goes with
    /// the last buffer over it, whichever way that ends.
    #[test]
    fn a_file_array_lets_go_of_the_copy() {
        use std::rc::{Rc, Weak};

        let path = std::env::temp_dir().join(format!("nsh-file-array-{}", std::process::id()));
        std::fs::write(&path, b"0123456789").unwrap();
        let rt = Runtime::new().unwrap();
        let context = Context::full(&rt).unwrap();
        context.with(|ctx| {
            let cx = ctx.as_raw().as_ptr();
            // `run` gets the array as `a`; what it leaves in `kept` stays.
            let with = |run: &str| -> (String, Weak<_>) {
                let file = std::fs::File::open(&path).unwrap();
                let copy = nsh_core::runtime::FileCopy::of(&file, &std::env::temp_dir(), 100);
                let quota = nsh_core::element::Quotas::default().take("test", 1);
                let copy = Rc::new((copy.unwrap().unwrap(), quota.unwrap()));
                let held = Rc::downgrade(&copy);
                let array = file_array(cx, copy).ok().unwrap();
                define(cx, global(cx).raw(), "a", array, true).ok().unwrap();
                let shown = ctx
                    .eval(format!("var kept; var shown = String((() => {{ {run} }})()); a = null; shown"))
                    .unwrap();
                (shown, held)
            };
            let (shown, held) = with(
                "a[0] = 65; const b = a.subarray(0, 3); return [a.constructor === Uint8Array, a.length, b, a.slice(8)]",
            );
            assert_eq!(shown, "true,10,65,49,50,56,57");
            assert!(held.upgrade().is_none());
            // A part keeps all of it.
            let (_, held) = with("kept = a.subarray(1, 2)");
            assert!(held.upgrade().is_some());
            ctx.eval::<(), _>("kept = null").unwrap();
            assert!(held.upgrade().is_none());
            // Moved to another buffer, whole, shorter and as nothing.
            for (transfer, length) in [("transfer()", 10), ("transfer(4)", 4), ("transfer(0)", 0)] {
                let (shown, held) = with(&format!(
                    "kept = a.buffer.{transfer}; return [a.length, kept.byteLength, new Uint8Array(kept)[3]]"
                ));
                let third = if length == 0 { "" } else { "51" };
                assert_eq!(shown, format!("0,{length},{third}"));
                assert_eq!(held.upgrade().is_some(), length != 0);
                ctx.eval::<(), _>("kept = null").unwrap();
                assert!(held.upgrade().is_none());
            }
            // Longer than the file: in memory, and longer still.
            let (shown, held) = with(
                "kept = a.buffer.transfer(12); const b = new Uint8Array(kept); const first = [b[9], b[11]]; kept = kept.transfer(14); const c = new Uint8Array(kept); return [first, c.length, c[0], c[9], c[13]]",
            );
            assert_eq!(shown, "57,0,14,48,57,0");
            assert!(held.upgrade().is_none());
            ctx.eval::<(), _>("kept = null").unwrap();
        });
        std::fs::remove_file(&path).unwrap();
    }

    /// A body of a large file's array has its bytes, and keeps the file's
    /// place in the quota.
    #[test]
    fn a_part_of_a_file_array_keeps_the_file() {
        use std::rc::Rc;

        let path = std::env::temp_dir().join(format!("nsh-file-part-{}", std::process::id()));
        let content: Vec<u8> = (0..200_000u32).map(|n| (n / 3) as u8).collect();
        std::fs::write(&path, &content).unwrap();
        let host = crate::Host::new().unwrap();
        host.with_raw(|cx| {
            // SAFETY: the host's live context.
            let ctx = unsafe { rquickjs::Ctx::from_raw(NonNull::new(cx).unwrap()) };
            let file = std::fs::File::open(&path).unwrap();
            let copy = nsh_core::runtime::FileCopy::of(&file, &std::env::temp_dir(), 1 << 20);
            let quota = nsh_core::element::Quotas::default().take("test", 1);
            let copy = Rc::new((copy.unwrap().unwrap(), quota.unwrap()));
            let files = [Rc::downgrade(&copy)];
            let array = file_array(cx, copy).ok().unwrap();
            define(cx, global(cx).raw(), "a", array, true).ok().unwrap();
            let part = |of: &str| {
                let v: rquickjs::Value<'_> = ctx.eval(of).unwrap();
                file_part(cx, &files, v.as_raw())
            };
            for (of, range) in [
                ("a", 0..200_000),
                ("a.buffer", 0..200_000),
                ("a.subarray(70001)", 70_001..200_000),
                ("new DataView(a.buffer, 9, 100000)", 9..100_009),
            ] {
                let (bytes, _) = part(of).unwrap();
                assert!(bytes.bytes() == &content[range], "{of}");
            }
            for of in [
                "a.subarray(0, 100)",
                "a.slice()",
                "new Uint8Array(100000)",
                "'text'",
                "({})",
            ] {
                assert!(part(of).is_none(), "{of}");
            }
            let kept = part("a").unwrap();
            ctx.eval::<(), _>("a[5] = 200; a = null").unwrap();
            assert_eq!(files[0].strong_count(), 1);
            assert!(kept.0.bytes() == content);
            drop(kept);
            assert_eq!(files[0].strong_count(), 0);
        });
        std::fs::remove_file(&path).unwrap();
    }

    /// `define` names a property by all of its key: a NUL in a key (data
    /// from outside, such as a native component's event fields) is part
    /// of the name, a key of digits is an index and UTF-8 stays itself.
    #[test]
    fn define_keeps_the_whole_key() {
        let rt = Runtime::new().unwrap();
        let context = Context::full(&rt).unwrap();
        context.with(|ctx| {
            let cx = ctx.as_raw().as_ptr();
            let o = new_object(cx).unwrap();
            for (key, n, enumerable) in [
                ("a\0b", 1.0, true),
                ("plain", 2.0, false),
                ("", 3.0, true),
                ("0", 4.0, true),
                ("é", 5.0, true),
            ] {
                assert!(
                    define(cx, o.raw(), key, V::num(n), enumerable).is_ok(),
                    "{key:?}"
                );
            }
            assert!(define(cx, global(cx).raw(), "o", o, true).is_ok());
            let ok: bool = ctx
                .eval(
                    r#"
                    const d = k => Object.getOwnPropertyDescriptor(o, k);
                    JSON.stringify(Reflect.ownKeys(o))
                        === JSON.stringify(["0", "a\u0000b", "plain", "", "é"])
                        && o["a\u0000b"] === 1 && o.plain === 2 && o[""] === 3
                        && o[0] === 4 && o["é"] === 5
                        && d("a\u0000b").enumerable && d("a\u0000b").writable
                        && d("a\u0000b").configurable
                        && !d("plain").enumerable && d("plain").writable
                        && d("plain").configurable
                    "#,
                )
                .unwrap();
            assert!(ok);
        });
    }

    /// Release microbenchmark for `define` against the C string it made
    /// per key before (`cargo test --release -p nsh-js --lib bench_define
    /// -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn bench_define() {
        use std::time::{Duration, Instant};

        const OBJECTS: usize = 100_000;
        let keys = ["value", "done", "type", "unit", "written"];
        let rt = Runtime::new().unwrap();
        let context = Context::full(&rt).unwrap();
        context.with(|ctx| {
            let cx = ctx.as_raw().as_ptr();
            let flags = (qjs::JS_PROP_WRITABLE
                | qjs::JS_PROP_CONFIGURABLE
                | qjs::JS_PROP_ENUMERABLE) as c_int;
            let (mut old, mut new) = (Duration::MAX, Duration::MAX);
            for _ in 0..5 {
                let t = Instant::now();
                for i in 0..OBJECTS {
                    let o = new_object(cx).unwrap();
                    for key in keys {
                        let k = CString::new(key).unwrap_or_default();
                        let value = V::num(i as f64).take();
                        // SAFETY: the property takes the value.
                        let r = unsafe {
                            qjs::JS_DefinePropertyValueStr(cx, o.raw(), k.as_ptr(), value, flags)
                        };
                        assert!(r >= 0);
                    }
                    std::hint::black_box(&o);
                }
                old = old.min(t.elapsed());
                let t = Instant::now();
                for i in 0..OBJECTS {
                    let o = new_object(cx).unwrap();
                    for key in keys {
                        assert!(define(cx, o.raw(), key, V::num(i as f64), true).is_ok());
                    }
                    std::hint::black_box(&o);
                }
                new = new.min(t.elapsed());
            }
            let per_key = |d: Duration| d.as_nanos() as f64 / (OBJECTS * keys.len()) as f64;
            println!(
                "define {} keys: C string {:.1}ns/key, atom {:.1}ns/key",
                OBJECTS * keys.len(),
                per_key(old),
                per_key(new)
            );
        });
    }
}
