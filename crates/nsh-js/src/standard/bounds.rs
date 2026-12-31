//! Sizes LLRT allocates in Rust memory from a number JS passes:
//! `Buffer.alloc`, `Buffer.allocUnsafe`, `Buffer.allocUnsafeSlow` and
//! `crypto.randomBytes`. Rust's allocator aborts the process when an
//! allocation fails, so `Buffer.alloc(2 ** 45)` would end the host app and
//! every VM in it; behind [`Guarded`], a size past the VM's heap limit (or
//! 1 GiB without one) is a `RangeError` (`code` `ERR_OUT_OF_RANGE`)
//! instead. `allocUnsafe` and `allocUnsafeSlow` zero their memory as
//! `alloc` does: uninitialized Rust memory may hold the host's data.
//!
//! LLRT's `crypto.randomInt` also panics on an empty range
//! (`randomInt(items.length)` of an empty list), which ends the process
//! too; [`random_int`] takes its place. [`copy`] takes the place of
//! `buffer.copy`, whose bytes may not overlap, and an HMAC with MD5, which
//! LLRT does not have, throws before LLRT panics on it.
//! [`random_fill_sync`], [`random_fill`] and [`random_values`] fill the range
//! the engine has for their target.
use std::ptr::NonNull;

#[cfg(feature = "crypto")]
use quickjs_jit_stdlib::context::CtxExtension as _;
use quickjs_jit_stdlib::utils::bytes::ObjectBytes;
use rquickjs::{
    ArrayBuffer, Class, Ctx, Exception, FromJs, Function, JsLifetime, Object, Result, Value,
    class::{ClassKind, JsCell, JsClass, Readable, Trace, Tracer},
    function::{Constructor, Func, Params, Rest, This},
    qjs,
};
#[cfg(feature = "crypto")]
use rquickjs::{
    Null,
    atom::PredefinedAtom,
    function::Opt,
    module::{Declarations, Exports, ModuleDef},
    object::Property,
};

/// The largest allocation without a heap limit.
const MAX_ALLOCATION: usize = 1 << 30;

/// The VM's largest allocation: its heap limit, or [`MAX_ALLOCATION`].
fn ceiling(cx: &Ctx<'_>) -> usize {
    match crate::dom::shared(cx.as_raw().as_ptr()).limits.memory_bytes {
        0 => MAX_ALLOCATION,
        heap => heap.min(MAX_ALLOCATION),
    }
}

/// One of LLRT's functions whose first argument is a size, behind the
/// VM's ceiling. A callable class rather than a closure, so the garbage
/// collector sees the function it holds.
struct Guarded<'js> {
    inner: Function<'js>,
    /// Its JS name, for the error.
    name: &'static str,
    /// Only the size goes on (`allocUnsafe` as `alloc`, zeroed).
    size_only: bool,
}

/// `crypto.createHmac` behind a check of its algorithm. A class for the same
/// reason as [`Guarded`].
#[cfg(feature = "crypto")]
struct GuardedHmac<'js>(Function<'js>);
#[cfg(feature = "crypto")]
// SAFETY: the only lifetime-bearing field is the traced function handle.
unsafe impl<'js> JsLifetime<'js> for GuardedHmac<'js> {
    type Changed<'to> = GuardedHmac<'to>;
}
#[cfg(feature = "crypto")]
impl<'js> Trace<'js> for GuardedHmac<'js> {
    fn trace<'a>(&self, tracer: Tracer<'a, 'js>) {
        self.0.trace(tracer);
    }
}
#[cfg(feature = "crypto")]
impl<'js> JsClass<'js> for GuardedHmac<'js> {
    const NAME: &'static str = "NshHmac";
    const KIND: ClassKind = ClassKind::Callable;
    type Mutable = Readable;
    fn prototype(cx: &Ctx<'js>) -> Result<Option<Object<'js>>> {
        Ok(Some(Function::prototype(cx.clone())))
    }
    fn constructor(_: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
    fn call<'a>(this: &JsCell<'js, Self>, params: Params<'a, 'js>) -> Result<Value<'js>> {
        let cx = params.ctx();
        if let Some(name) = params.arg(0).and_then(Value::into_string) {
            let name = name.to_string()?;
            if name.eq_ignore_ascii_case("md5") || name.eq_ignore_ascii_case("md-5") {
                let message = format!("'{name}' not available for HMAC");
                return Err(Exception::throw_message(cx, &message));
            }
        }
        let inner = &this.borrow().0;
        match (params.arg(0), params.arg(1)) {
            (Some(name), Some(key)) => inner.call((name, key)),
            // LLRT's to refuse.
            (Some(name), None) => inner.call((name,)),
            (None, _) => inner.call(()),
        }
    }
}
// SAFETY: the only lifetime-bearing field is the traced function handle.
unsafe impl<'js> JsLifetime<'js> for Guarded<'js> {
    type Changed<'to> = Guarded<'to>;
}
impl<'js> Trace<'js> for Guarded<'js> {
    fn trace<'a>(&self, tracer: Tracer<'a, 'js>) {
        self.inner.trace(tracer);
    }
}
impl<'js> JsClass<'js> for Guarded<'js> {
    const NAME: &'static str = "NshSizedAllocation";
    const KIND: ClassKind = ClassKind::Callable;
    type Mutable = Readable;
    fn prototype(cx: &Ctx<'js>) -> Result<Option<Object<'js>>> {
        Ok(Some(Function::prototype(cx.clone())))
    }
    fn constructor(_: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
    fn call<'a>(this: &JsCell<'js, Self>, params: Params<'a, 'js>) -> Result<Value<'js>> {
        let cx = params.ctx().clone();
        let this = this.borrow();
        let size = params
            .arg(0)
            .unwrap_or_else(|| Value::new_undefined(cx.clone()));
        let limit = ceiling(&cx);
        // Other values are LLRT's to refuse.
        if let Some(n) = size.as_number()
            && n > limit as f64
        {
            let message = format!(
                "{}: the size {n} is over the VM's {limit}-byte limit",
                this.name
            );
            return Err(out_of_range(&cx, &message));
        }
        if this.size_only {
            return this.inner.call((size,));
        }
        match (params.arg(1), params.arg(2)) {
            (None, _) => this.inner.call((size,)),
            (Some(a), None) => this.inner.call((size, a)),
            (Some(a), Some(b)) => this.inner.call((size, a, b)),
        }
    }
}

/// Throws a `RangeError` with Node's code.
fn out_of_range(cx: &Ctx<'_>, message: &str) -> rquickjs::Error {
    let _ = Exception::throw_range(cx, message);
    let error = cx.catch();
    if let Some(error) = error.as_object()
        && let Err(e) = error.set("code", "ERR_OUT_OF_RANGE")
    {
        return e;
    }
    cx.throw(error)
}

/// `crypto.randomInt([min, ]max)`: an integer from `min` (0 without one) up
/// to, not including, `max`. In place of LLRT's rather than in front of it:
/// a second call costs as much as the number.
#[cfg(feature = "crypto")]
fn random_int(cx: Ctx<'_>, first: i64, second: Opt<i64>) -> Result<i64> {
    let (min, max) = second.0.map_or((0, first), |max| (first, max));
    if min >= max {
        return Err(out_of_range(
            &cx,
            &format!(
                "crypto.randomInt: \"max\" must be greater than \"min\" ({min}), received {max}"
            ),
        ));
    }
    let span = max.wrapping_sub(min) as u64;
    loop {
        let bytes = quickjs_jit_stdlib::crypto::random_byte_array(8);
        let random = u64::from_ne_bytes(bytes.try_into().expect("8 bytes"));
        // The high half of the product is the number. Draws whose low half
        // is under 2^64 % span are drawn again, so each number is as likely.
        let product = u128::from(random) * u128::from(span);
        let low = product as u64;
        if low >= span || low >= span.wrapping_neg() % span {
            return Ok(min.wrapping_add((product >> 64) as i64));
        }
    }
}

/// Bytes in a buffer, until JS runs and changes it.
pub(super) struct View<'js> {
    buffer: ArrayBuffer<'js>,
    offset: usize,
    length: usize,
    /// The number of elements of a typed array; 0 for other views.
    elements: usize,
}

impl<'js> View<'js> {
    /// Of a typed array, an `ArrayBuffer`, or an object with one as its
    /// `buffer` (a `DataView`).
    #[cfg(feature = "crypto")]
    fn new(object: &Object<'js>) -> Result<Option<Self>> {
        if typed_array(object).is_some() {
            return range(object).map(Some);
        }
        Ok(match ObjectBytes::from_array_buffer(object)? {
            Some(ObjectBytes::DataView(buffer, offset, length)) => Some(Self {
                buffer,
                offset,
                length,
                elements: 0,
            }),
            _ => None,
        })
    }

    /// Of a `Uint8Array`; `None` for other values.
    pub(super) fn of_bytes(value: &Value<'js>) -> Option<Result<Self>> {
        let object = value.as_object()?;
        (typed_array(object)? == qjs::JSTypedArrayEnum_JS_TYPED_ARRAY_UINT8).then(|| range(object))
    }

    /// The bytes, checked to be in the buffer.
    pub(super) fn bytes(&self) -> Result<NonNull<[u8]>> {
        let all = self.buffer.as_raw();
        let length = all.map_or(0, |all| all.len());
        match all {
            _ if self.length > length || self.offset > length - self.length => Err(out_of_range(
                self.buffer.ctx(),
                "The view is out of its buffer's range",
            )),
            Some(all) => {
                // SAFETY: inside the buffer, as checked.
                let start = unsafe { all.cast::<u8>().add(self.offset) };
                Ok(NonNull::slice_from_raw_parts(start, self.length))
            }
            None => Ok(NonNull::slice_from_raw_parts(NonNull::dangling(), 0)),
        }
    }
}

/// The kind of a typed array.
fn typed_array(object: &Object<'_>) -> Option<qjs::JSTypedArrayEnum> {
    // SAFETY: a live value, only looked at.
    unsafe { qjs::JS_GetTypedArrayType(object.as_raw()) }
        .try_into()
        .ok()
}

/// The range of a typed array in its buffer now. Throws for a detached or out
/// of bounds one, and runs no JS.
fn range<'js>(array: &Object<'js>) -> Result<View<'js>> {
    let cx = array.ctx();
    let raw = cx.as_raw().as_ptr();
    let (mut offset, mut length, mut width) = (0, 0, 0);
    // SAFETY: a live context and object; the result is owned.
    let buffer = unsafe {
        let buffer =
            qjs::JS_GetTypedArrayBuffer(raw, array.as_raw(), &mut offset, &mut length, &mut width);
        Value::from_raw(cx.clone(), buffer)
    };
    if buffer.is_exception() {
        return Err(rquickjs::Error::Exception);
    }
    let buffer = ArrayBuffer::from_js(cx, buffer)?;
    let (offset, mut length, width) = (offset as usize, length as usize, width as usize);
    // That is the length the array was made with. One made without a length
    // of its own follows a resizable buffer: it ends past a buffer that has
    // shrunk, or has an element after its last where the buffer has grown.
    let all = buffer.as_raw().map_or(0, |bytes| bytes.len());
    let end = offset + length;
    let follows = end > all
        || end + width <= all && {
            // SAFETY: as above. An index of a typed array has no getter and
            // is not looked up in its prototypes.
            let next = unsafe {
                let next = qjs::JS_GetPropertyUint32(raw, array.as_raw(), (length / width) as u32);
                Value::from_raw(cx.clone(), next)
            };
            !next.is_undefined()
        };
    if follows {
        length = (all - offset) / width * width;
    }
    Ok(View {
        buffer,
        offset,
        length,
        elements: length / width,
    })
}

/// A number of [`copy`] that is no integer from 0, `None` for `undefined`: as
/// if omitted. Not inlined: few calls have one.
#[cold]
#[inline(never)]
fn other_number<'js>(cx: &Ctx<'js>, value: Value<'js>) -> Result<Option<usize>> {
    if value.is_undefined() {
        return Ok(None);
    }
    usize::from_js(cx, value).map(Some)
}

/// `buffer.copy(target[, targetStart[, sourceStart[, sourceEnd]]])`. In
/// place of LLRT's, which may not copy within one buffer.
fn copy<'js>(
    this: This<Object<'js>>,
    cx: Ctx<'js>,
    target: Value<'js>,
    numbers: Rest<Value<'js>>,
) -> Result<usize> {
    let array = target.as_object().filter(|o| typed_array(o).is_some());
    let mut to = None;
    if array.is_none() {
        // Throws for what has no bytes; text and arrays are not written to.
        if let ObjectBytes::DataView(buffer, offset, length) = ObjectBytes::from(&cx, &target)? {
            to = Some(View {
                buffer,
                offset,
                length,
                elements: 0,
            });
        }
    }
    let mut given = [None; 3];
    for (i, number) in numbers.0.into_iter().enumerate() {
        let number = match number.as_int() {
            Some(n) if n >= 0 => n as usize,
            _ => match other_number(&cx, number)? {
                Some(n) => n,
                None => continue,
            },
        };
        if let Some(slot) = given.get_mut(i) {
            *slot = Some(number);
        }
    }
    let [target_start, start, end] = given;
    let (target_start, start) = (target_start.unwrap_or(0), start.unwrap_or(0));
    // No JS runs from here on, but for a source that is no typed array.
    let object;
    let (source, elements) = if typed_array(&this.0).is_some() {
        let view = range(&this.0)?;
        (view.bytes()?, view.elements)
    } else {
        let elements = this.0.len();
        object = ObjectBytes::from(&cx, &this.0)?;
        (NonNull::from(object.as_bytes(&cx)?), elements)
    };
    if start > source.len() {
        let message = "The value of \"sourceStart\" is out of range";
        return Err(Exception::throw_range(&cx, message));
    }
    let end = end.unwrap_or(elements).min(source.len());
    if start >= end {
        return Ok(0);
    }
    let to = array.map(range).transpose()?.or(to);
    let Some(to) = to else {
        return Ok(0);
    };
    let target = to.bytes()?;
    let Some(room) = target.len().checked_sub(target_start) else {
        return Ok(0);
    };
    let count = (end - start).min(room);
    // SAFETY: `count` bytes are in both ranges, which `std::ptr::copy` lets
    // overlap.
    unsafe {
        let source = source.cast::<u8>().add(start);
        let target = target.cast::<u8>().add(target_start);
        std::ptr::copy(source.as_ptr(), target.as_ptr(), count);
    }
    Ok(count)
}

/// The offset or length `value` of `Buffer.from`, kept where LLRT's sum of
/// the two cannot wrap: past every buffer all the same.
pub(super) fn capped<'js>(cx: &Ctx<'js>, value: Value<'js>) -> Value<'js> {
    match value.as_number() {
        // What no `usize` holds is LLRT's to refuse.
        Some(n) if n > f64::from(i32::MAX) && n <= usize::MAX as f64 => {
            Value::new_int(cx.clone(), i32::MAX)
        }
        _ => value,
    }
}

/// Fills `size` bytes from `offset` of `target` (all from there without one)
/// with random bytes. An object without a buffer is left as it is.
#[cfg(feature = "crypto")]
fn fill_random<'js>(
    target: &Object<'js>,
    offset: Option<usize>,
    size: Option<usize>,
) -> Result<()> {
    let Some(view) = View::new(target)? else {
        return Ok(());
    };
    let bytes = view.bytes()?;
    let offset = offset.unwrap_or(0);
    let rest = bytes.len().checked_sub(offset);
    let Some(size) = rest.and_then(|rest| match size {
        Some(size) => (size <= rest).then_some(size),
        None => Some(rest),
    }) else {
        let message = "The value of \"offset\" or \"size\" is out of range";
        return Err(out_of_range(target.ctx(), message));
    };
    let mut at = offset;
    while at < offset + size {
        let random =
            quickjs_jit_stdlib::crypto::random_byte_array((offset + size - at).min(1 << 16));
        // SAFETY: inside the bytes of a live buffer, as checked; no JS runs
        // until they are filled.
        unsafe {
            let to = bytes.cast::<u8>().add(at);
            std::ptr::copy_nonoverlapping(random.as_ptr(), to.as_ptr(), random.len());
        }
        at += random.len();
    }
    Ok(())
}

/// `crypto.randomFillSync(target[, offset[, size]])`.
#[cfg(feature = "crypto")]
fn random_fill_sync<'js>(
    target: Object<'js>,
    offset: Opt<usize>,
    size: Opt<usize>,
) -> Result<Object<'js>> {
    fill_random(&target, offset.0, size.0)?;
    Ok(target)
}

/// `crypto.randomFill(target[, offset, size], callback)`, where one number
/// alone is the size, as LLRT has it. The callback gets the error of a range
/// that cannot be filled.
#[cfg(feature = "crypto")]
fn random_fill<'js>(cx: Ctx<'js>, target: Object<'js>, args: Rest<Value<'js>>) -> Result<()> {
    let mut args = args.0.into_iter().rev();
    let Some(callback) = args.next().and_then(Value::into_function) else {
        return Err(Exception::throw_message(&cx, "Callback required"));
    };
    let mut number = || Some(args.next()?.as_int()? as usize);
    let (size, offset) = (number(), number());
    cx.clone().spawn_exit(async move {
        match fill_random(&target, offset, size) {
            Ok(()) => callback.call::<_, ()>((Null, target)),
            Err(_) => callback.call((cx.catch(),)),
        }
    })?;
    Ok(())
}

/// `crypto.getRandomValues(array)`.
#[cfg(feature = "crypto")]
fn random_values<'js>(cx: Ctx<'js>, target: Object<'js>) -> Result<Object<'js>> {
    let refused = |message, name| {
        // The exception is pending in the context now.
        crate::web::js::throw_dom(cx.as_raw().as_ptr(), message, name);
        rquickjs::Error::Exception
    };
    let kind = typed_array(&target);
    let floats = [
        qjs::JSTypedArrayEnum_JS_TYPED_ARRAY_FLOAT16,
        qjs::JSTypedArrayEnum_JS_TYPED_ARRAY_FLOAT32,
        qjs::JSTypedArrayEnum_JS_TYPED_ARRAY_FLOAT64,
    ];
    let view = View::new(&target)?;
    if view.is_some() && kind.is_none_or(|kind| floats.contains(&kind)) {
        let message = "getRandomValues requires an integer TypedArray";
        return Err(refused(message, "TypeMismatchError"));
    }
    if view.is_some_and(|view| view.length > 0x10000) {
        let message = "The requested length exceeds 65,536 bytes";
        return Err(refused(message, "QuotaExceededError"));
    }
    fill_random(&target, None, None)?;
    Ok(target)
}

/// `inner` behind the ceiling, as a function value.
fn guarded<'js>(
    cx: &Ctx<'js>,
    inner: Function<'js>,
    name: &'static str,
    size_only: bool,
) -> Result<Value<'js>> {
    Ok(Class::instance(
        cx.clone(),
        Guarded {
            inner,
            name,
            size_only,
        },
    )?
    .into_value())
}

/// Puts the global `Buffer`'s allocations behind the ceiling and replaces
/// its `copy` (the `buffer` module exports the same constructor).
pub(crate) fn guard_buffer(cx: &Ctx<'_>) -> Result<()> {
    let buffer: Object = cx.globals().get("Buffer")?;
    let alloc: Function = buffer.get("alloc")?;
    buffer.set("alloc", guarded(cx, alloc.clone(), "Buffer.alloc", false)?)?;
    for name in ["allocUnsafe", "allocUnsafeSlow"] {
        let what = if name == "allocUnsafe" {
            "Buffer.allocUnsafe"
        } else {
            "Buffer.allocUnsafeSlow"
        };
        buffer.set(name, guarded(cx, alloc.clone(), what, true)?)?;
    }
    let prototype: Object = buffer.get("prototype")?;
    prototype.set("copy", Func::from(copy))
}

/// Replaces what ends the process in the global `crypto` object.
#[cfg(feature = "crypto")]
pub(crate) fn guard_crypto(cx: &Ctx<'_>) -> Result<()> {
    let crypto: Object = cx.globals().get("crypto")?;
    guard_random(cx, &crypto)
}

#[cfg(feature = "crypto")]
fn guard_random<'js>(cx: &Ctx<'js>, object: &Object<'js>) -> Result<()> {
    let random: Function = object.get("randomBytes")?;
    object.set(
        "randomBytes",
        guarded(cx, random, "crypto.randomBytes", false)?,
    )?;
    object.set("randomInt", Func::from(random_int))?;
    object.set("getRandomValues", Func::from(random_values))?;
    object.set("randomFill", Func::from(random_fill))?;
    object.set("randomFillSync", Func::from(random_fill_sync))?;
    let hmac = GuardedHmac(object.get("createHmac")?);
    let hmac = Class::instance(cx.clone(), hmac)?;
    hmac.prop(PredefinedAtom::Length, Property::from(2).configurable())?;
    object.set("createHmac", hmac)
}

/// The `crypto` module: LLRT's, evaluated as an inner module, its
/// `randomBytes` behind the ceiling and its `randomInt` [`random_int`].
#[cfg(feature = "crypto")]
pub(crate) struct CryptoModule;

#[cfg(feature = "crypto")]
impl ModuleDef for CryptoModule {
    fn declare(declare: &Declarations) -> Result<()> {
        quickjs_jit_stdlib::crypto::CryptoModule::declare(declare)
    }

    fn evaluate<'js>(cx: &Ctx<'js>, exports: &Exports<'js>) -> Result<()> {
        let default =
            super::wrapped::<quickjs_jit_stdlib::crypto::CryptoModule>(cx, "nsh:wrapped/crypto")?;
        guard_random(cx, &default)?;
        for key in default.keys::<String>() {
            let key = key?;
            exports.export(key.as_str(), default.get::<_, Value>(key.as_str())?)?;
        }
        exports.export("default", default)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{Host, HostOptions, Limits};

    #[test]
    fn sizes_past_the_heap_limit_throw_instead_of_aborting() {
        let host = Host::with_options(HostOptions {
            limits: Limits {
                memory_bytes: 16 << 20,
                ..Limits::default()
            },
            ..HostOptions::default()
        })
        .unwrap();
        host.eval_source(
            r#"
            import { Buffer as B } from 'buffer';
            import crypto, { randomBytes } from 'crypto';
            const refused = (f) => { try { f(); return 'made'; } catch (e) { return `${e instanceof RangeError}:${e.code}`; } };
            globalThis.result = [
              refused(() => Buffer.alloc(2 ** 45)),
              refused(() => B.allocUnsafe(2 ** 45)),
              refused(() => Buffer.allocUnsafeSlow(17 << 20)),
              refused(() => randomBytes(2 ** 45)),
              refused(() => crypto.randomBytes(2 ** 45)),
              refused(() => globalThis.crypto.randomBytes(2 ** 45)),
              B === Buffer,
              Buffer.alloc(3, 1).join(),
              Buffer.alloc(2, 'ab', 'utf8').toString(),
              [...Buffer.allocUnsafe(4)].every((b) => b === 0),
              randomBytes(8).length,
            ].join('|');
            "#,
        )
        .unwrap();
        assert!(
            host.eval_script(
                "result",
                "if (result !== 'true:ERR_OUT_OF_RANGE|true:ERR_OUT_OF_RANGE|true:ERR_OUT_OF_RANGE|true:ERR_OUT_OF_RANGE|true:ERR_OUT_OF_RANGE|true:ERR_OUT_OF_RANGE|true|1,1,1|ab|true|8') throw Error(result); true"
            )
            .unwrap()
        );
    }

    #[test]
    fn random_int_of_an_empty_range_throws() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { randomInt } from 'crypto';
            const tried = (f) => { try { return String(f()); } catch (e) { return `${e.name}:${e.code}`; } };
            const range = 'RangeError:ERR_OUT_OF_RANGE';
            const cases = [
              [() => randomInt([].length), range],
              [() => randomInt(5, 5), range],
              [() => randomInt(0.5), range],
              [() => randomInt(NaN), range],
              [() => crypto.randomInt(3, 1), range],
              [() => randomInt(1), '0'],
              [() => randomInt(-3, -2), '-3'],
              [() => randomInt(2 ** 48) !== randomInt(-(2 ** 48), 0), 'true'],
            ];
            // Every number of a range comes up, and no other.
            const seen = new Set();
            for (let i = 0; i < 2000; i++) seen.add(randomInt(-2, 3));
            cases.push([() => [...seen].sort((a, b) => a - b).join(), '-2,-1,0,1,2']);
            globalThis.wrong = cases
              .map(([f, expected]) => [String(f), tried(f), expected])
              .filter(([, got, expected]) => got !== expected).join(' | ');
            "#,
        )
        .unwrap();
        assert!(
            host.eval_script("wrong", "if (wrong) throw Error(wrong); true")
                .unwrap()
        );
    }

    /// The cases that do not evaluate to what stands next to them.
    fn wrong(setup: &str, cases: &str) -> String {
        let host = Host::new().unwrap();
        let source = format!(
            "const tried = (f) => {{ try {{ return String(f()); }} catch (e) {{ return `${{e.name}}:${{e.code}}`; }} }};
            {setup}
            const wrong = [{cases}].map(([f, expected]) => [String(f), tried(f), expected])
              .filter(([, got, expected]) => got !== expected).join(' | ');
            if (wrong) throw Error(wrong);
            true"
        );
        match host.eval_script("cases", &source) {
            Ok(_) => String::new(),
            Err(error) => error.to_string(),
        }
    }

    /// Offsets and lengths outside the bytes there are, and bytes copied
    /// over themselves.
    #[test]
    fn ranges_stay_in_the_bytes_of_the_buffer() {
        let wrong = wrong(
            r"
            const text = Buffer.from('hello world');
            const letters = () => Buffer.from('abcdef');
            const three = new Uint8Array([1, 2, 3]).buffer;
            const detached = (view) => { view.buffer.transfer(); return view; };
            ",
            r"
              [() => text.toString('utf8', 5, 2), ''],
              [() => text.toString('hex', 20, 2), ''],
              [() => text.toString('utf8', 6, 99), 'world'],
              [() => text.toString('utf8', 2, 2), ''],
              [() => text.toString('utf8', -3, 5), 'hello'],
              [() => Buffer.prototype.toString.call(detached(new Uint8Array(8))), ''],
              [() => Buffer.prototype.toString.call(detached(new Uint8Array(8)), 7), 'TypeError:undefined'],
              [() => Buffer.from(three, 1, 2 ** 32 - 1).join(), '2,3'],
              [() => Buffer.from(three, 1, 1).join(), '2'],
              [() => Buffer.from([1, 2], Infinity), 'TypeError:undefined'],
              [() => { const b = letters(); return [b.copy(b, 2, 0, 4), b]; }, '4,ababcd'],
              [() => { const b = letters(); return [b.copy(b, 0, 2), b]; }, '4,cdefef'],
              [() => { const b = letters(); return [b.copy(b), b]; }, '6,abcdef'],
              [() => { const b = letters(); return [letters().copy(b, 5), b]; }, '1,abcdea'],
              [() => letters().copy(letters(), 7), '0'],
              [() => letters().copy(letters(), 0, 4, 2), '0'],
              [() => letters().copy(letters(), 0, 7), 'RangeError:undefined'],
              [() => { const b = letters(); return [b.copy(b, undefined, 2, undefined), b]; }, '4,cdefef'],
              [() => { const b = letters(); return [b.copy(b, 2, undefined, 4), b]; }, '4,ababcd'],
              [() => Buffer.prototype.copy.length, '1'],
            ",
        );
        assert_eq!(wrong, "");
    }

    #[cfg(feature = "crypto")]
    #[test]
    fn an_hmac_with_md5_throws() {
        let wrong = wrong(
            "",
            "
              [() => crypto.createHmac('md5', 'k'), 'Error:undefined'],
              [() => crypto.createHmac('sha1', 'k').update('a').digest('hex').length, '40'],
              [() => crypto.createHmac.length, '2'],
            ",
        );
        assert_eq!(wrong, "");
    }

    /// The one number past every length that a 64-bit `usize` still takes.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn a_length_past_64_bits_ends_with_the_buffer() {
        let wrong = wrong(
            "",
            "[() => Buffer.from(new Uint8Array([1, 2, 3]).buffer, 1, 2 ** 64).join(), '2,3']",
        );
        assert_eq!(wrong, "");
    }

    /// An array without a length of its own has the bytes its buffer has
    /// now; one with a length keeps to it.
    #[test]
    fn arrays_that_follow_a_resized_buffer_copy_what_they_have() {
        let wrong = wrong(
            r"
            // An array on 16 bytes 'a', resized to `size` with 'b' added.
            const resized = (size, Type, ...range) => {
              const buffer = new ArrayBuffer(16, { maxByteLength: 64 });
              new Uint8Array(buffer).fill(97);
              const view = new Type(buffer, ...range);
              buffer.resize(size);
              if (size > 16) new Uint8Array(buffer, 16).fill(98);
              return view;
            };
            const copy = Buffer.prototype.copy, text = Buffer.prototype.toString;
            const source = Buffer.alloc(64, 'z');
            // What a copy into the view leaves in its whole buffer.
            const filled = (...view) => {
              const target = resized(...view);
              return [source.copy(target), text.call(new Uint8Array(target.buffer))];
            };
            const taken = (...view) => {
              const target = Buffer.alloc(64, '.');
              const count = copy.call(resized(...view), target);
              return [count, target.toString('utf8', 0, count + 1)];
            };
            // A lookup past the end must not find these.
            Uint8Array.prototype[4] = Object.prototype[4] = 1;
            const [a, b, z] = [(n) => 'a'.repeat(n), (n) => 'b'.repeat(n), (n) => 'z'.repeat(n)];
            ",
            r"
              [() => filled(32, Uint8Array), `32,${z(32)}`],
              [() => filled(8, Uint8Array), `8,${z(8)}`],
              [() => filled(16, Uint8Array), `16,${z(16)}`],
              [() => filled(32, Uint8Array, 4), `28,${a(4)}${z(28)}`],
              [() => filled(8, Uint8Array, 4), `4,${a(4)}${z(4)}`],
              [() => filled(32, Uint8Array, 4, 4), `4,${a(4)}${z(4)}${a(8)}${b(16)}`],
              [() => filled(8, Uint8Array, 4, 4), `4,${a(4)}${z(4)}`],
              [() => filled(33, Uint16Array), `32,${z(32)}b`],
              [() => filled(9, Uint16Array), `8,${z(8)}a`],
              [() => filled(17, Uint16Array), `16,${z(16)}b`],
              [() => filled(33, Uint16Array, 4), `28,${a(4)}${z(28)}b`],
              [() => taken(32, Uint8Array), `32,${a(16)}${b(16)}.`],
              [() => taken(8, Uint8Array), `8,${a(8)}.`],
              [() => taken(32, Uint8Array, 4), `28,${a(12)}${b(16)}.`],
              [() => taken(32, Uint8Array, 4, 4), `4,${a(4)}.`],
              [() => text.call(resized(32, Uint8Array)), a(16) + b(16)],
              [() => text.call(resized(32, Uint8Array), 'latin1', 15, 17), 'ab'],
              [() => text.call(resized(8, Uint8Array)), a(8)],
              [() => text.call(resized(8, Uint8Array), 'latin1'), a(8)],
              [() => text.call(resized(2, Uint8Array, 4)), ''],
            ",
        );
        assert_eq!(wrong, "");
    }

    /// Random bytes fill the range the target has in its buffer now, and
    /// nothing else.
    #[cfg(feature = "crypto")]
    #[test]
    fn random_bytes_stay_in_the_range_of_the_target() {
        let host = Host::new().unwrap();
        host.eval_source(
            r"
            import { randomFillSync, randomFill, getRandomValues } from 'crypto';
            const range = 'RangeError:ERR_OUT_OF_RANGE', refused = 'RangeError:ERR_OUT_OF_RANGE';
            const tried = (f) => { try { return String(f()); } catch (e) { return `${e.name}:${e.code}`; } };
            const wrong = globalThis.wrong = [];
            const is = (what, got, expected) => { if (got !== expected) wrong.push(`${what}: ${got}, not ${expected}`); };
            const detached = (view) => { view.buffer.transfer(); return view; };
            const view = (byteOffset, byteLength) => ({ buffer: new ArrayBuffer(16), byteOffset, byteLength });
            // Whether each 32 bytes are filled: all 0 by chance once in 2 ** 256.
            const written = (buffer) => {
              const bytes = new Uint8Array(buffer), parts = [];
              for (let i = 0; i < bytes.length; i += 32) parts.push(bytes.subarray(i, i + 32).some(Boolean) ? 1 : 0);
              return parts.join('');
            };
            const functions = {
              randomFillSync: (target, then) => then(randomFillSync(target)),
              getRandomValues: (target, then) => then(getRandomValues(target)),
              global: (target, then) => then(crypto.getRandomValues(target)),
              randomFill: (target, then) => randomFill(target, (e, filled) => then(e ? String(e) : filled)),
            };
            globalThis.calls = 0;
            let expectedCalls = 0;
            // Each digit is 32 bytes of the buffer, 128 when the array is made.
            const arrays = [
              // It follows the buffer: larger, smaller, the same.
              [256, [], '11111111'], [64, [], '11'], [128, [], '1111'],
              [256, [32], '01111111'], [64, [32], '01'], [128, [32], '0111'], [32, [32], '0'],
              // It has a length of its own, in bytes.
              [256, [32, 64], '01100000'], [96, [32, 64], '011'],
            ];
            for (const Type of [Uint8Array, Uint16Array, BigInt64Array, Buffer]) {
              for (const [size, [offset, length], expected] of arrays) {
                for (const [name, fill] of Object.entries(functions)) {
                  const buffer = new ArrayBuffer(128, { maxByteLength: 512 });
                  const target = Type === Buffer ? Buffer.from(buffer, offset ?? 0, length ?? 128 - (offset ?? 0))
                    : new Type(buffer, offset, length && length / Type.BYTES_PER_ELEMENT);
                  // `Buffer.from` gives the array a length.
                  if (Type === Buffer && length === undefined && size !== 128) continue;
                  buffer.resize(size);
                  expectedCalls++;
                  fill(target, (filled) => {
                    calls++;
                    is(`${name} ${Type.name} ${size} ${offset} ${length}`, written(buffer), expected);
                    is(`${name} result`, filled === target, true);
                  });
                }
              }
            }
            // A `length` and a `byteOffset` of the app's own.
            for (const own of [{ length: { value: 65 } }, { length: { value: 65 }, byteOffset: { value: 32 } }]) {
              for (const [name, fill] of Object.entries(functions)) {
                const all = new Uint8Array(128);
                const target = Object.defineProperties(all.subarray(0, 64), own);
                expectedCalls++;
                fill(target, () => { calls++; is(`${name} ${Object.keys(own)}`, written(all), '1100'); });
              }
            }
            for (const [f, expected] of [
              [() => randomFillSync(view(0, 17)), range],
              [() => randomFillSync(view(16, 1)), range],
              [() => randomFill(view(0, 17), (e) => { globalThis.outside = e; }), 'undefined'],
              [() => randomFillSync(view(4, 12)).byteLength, '12'],
              [() => { const d = new DataView(new ArrayBuffer(96), 32); randomFillSync(d); return written(d.buffer); }, '011'],
              [() => { const b = new ArrayBuffer(64); return randomFillSync(b) === b && written(b); }, '11'],
              [() => { const u = new Uint16Array(64); randomFillSync(u.subarray(16), 32, 32); return written(u.buffer); }, '0010'],
              [() => { const u = new Uint8Array(new SharedArrayBuffer(64)); randomFillSync(u); return written(u.buffer); }, '11'],
              [() => randomFillSync(new Uint8Array(8), 9), refused],
              [() => randomFillSync(new Uint8Array(8), 4, 5), refused],
              [() => randomFillSync(new Uint8Array(new ArrayBuffer(8), 0, 4), 2, 3), refused],
              [() => randomFillSync(new Uint8Array(8), 8, 0).length, '8'],
              [() => randomFillSync(new Uint8Array(8), 'a'), 'TypeError:undefined'],
              [() => randomFillSync(detached(new Uint8Array(8))), 'TypeError:undefined'],
              [() => getRandomValues(detached(new Uint16Array(8))), 'TypeError:undefined'],
              [() => randomFill(detached(new Uint8Array(8)), (e) => { globalThis.gone = e; }), 'undefined'],
              [() => typeof randomFillSync({}), 'object'],
              [() => getRandomValues(new Uint8Array(65536)).length, '65536'],
              [() => getRandomValues(new Uint8Array(65537)), 'QuotaExceededError:22'],
              [() => getRandomValues(new Float32Array(4)), 'TypeMismatchError:17'],
              [() => written(randomFillSync(new Uint8Array(65536 * 2 + 32)).buffer), '1'.repeat(4097)],
            ]) is(f, tried(f), expected);
            randomFill(new Uint8Array(8), 9, 1, (e) => { globalThis.refusal = e; });
            globalThis.expectedCalls = expectedCalls;
            ",
        )
        .unwrap();
        host.run_jobs();
        host.eval_script(
            "wrong",
            "if (wrong.length || calls !== expectedCalls || !(refusal instanceof RangeError) || !(gone instanceof TypeError) || !(outside instanceof RangeError)) \
             throw Error(`${wrong.join(' | ')} calls ${calls} of ${expectedCalls}, ${refusal}, ${gone}, ${outside}`); true",
        )
        .unwrap();
    }
}
