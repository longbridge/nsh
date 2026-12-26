//! Sizes LLRT allocates in Rust memory from a number JS passes:
//! `Buffer.alloc`, `Buffer.allocUnsafe`, `Buffer.allocUnsafeSlow` and
//! `crypto.randomBytes`. Rust's allocator aborts the process when an
//! allocation fails, so `Buffer.alloc(2 ** 45)` would end the host app and
//! every VM in it; behind [`Guarded`], a size past the VM's heap limit (or
//! 1 GiB without one) is a `RangeError` (`code` `ERR_OUT_OF_RANGE`)
//! instead. `allocUnsafe` and `allocUnsafeSlow` zero their memory as
//! `alloc` does: uninitialized Rust memory may hold the host's data.
//!
//! A few of LLRT's functions also panic on arguments Node refuses or
//! accepts, which ends the process too: an empty range of
//! `crypto.randomInt` (`randomInt(items.length)` of an empty list), an
//! empty fill of `Buffer.alloc`, a range of `crypto.randomFill` that
//! wraps. [`Guarded`] and [`Checked`] look at those first.
use rquickjs::{
    Class, Ctx, Exception, Function, JsLifetime, Object, Result, Value,
    class::{ClassKind, JsCell, JsClass, Readable, Trace, Tracer},
    function::{Constructor, Params},
};
#[cfg(feature = "crypto")]
use rquickjs::{
    Module,
    function::Rest,
    module::{Declarations, Exports, ModuleDef},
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
    /// `Buffer.from`, for a second argument that is a fill.
    bytes: Option<Function<'js>>,
}
// SAFETY: the only lifetime-bearing field is the traced function handle.
unsafe impl<'js> JsLifetime<'js> for Guarded<'js> {
    type Changed<'to> = Guarded<'to>;
}
impl<'js> Trace<'js> for Guarded<'js> {
    fn trace<'a>(&self, tracer: Tracer<'a, 'js>) {
        self.inner.trace(tracer);
        self.bytes.trace(tracer);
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
        let rest: Vec<Value<'js>> = (1..params.len()).filter_map(|i| params.arg(i)).collect();
        if let Some(bytes) = &this.bytes
            && let Some(fill) = rest.first()
            && (fill.is_string() || fill.is_object())
        {
            // A fill of no bytes is no fill: LLRT divides by its length.
            let encoding = rest.get(1).filter(|v| fill.is_string() && v.is_string());
            let bytes: Value = match encoding {
                Some(encoding) => bytes.call((fill.clone(), encoding.clone()))?,
                None if fill.is_string() => bytes.call((fill.clone(),))?,
                None => fill.clone(),
            };
            if let Some(bytes) = bytes.as_object()
                && bytes.get::<_, Option<f64>>("byteLength")? == Some(0.0)
            {
                return this.inner.call((size,));
            }
        }
        match rest.as_slice() {
            [] => this.inner.call((size,)),
            [a] => this.inner.call((size, a.clone())),
            [a, b, ..] => this.inner.call((size, a.clone(), b.clone())),
        }
    }
}

/// What [`Checked`] looks at before one of LLRT's functions runs.
#[cfg(feature = "crypto")]
#[derive(Clone, Copy)]
enum Check {
    /// `crypto.randomInt`: a range with a number in it.
    RandomInt,
    /// `crypto.randomFill` and `randomFillSync`: an offset and a size
    /// whose sum does not wrap.
    RandomFill,
}

#[cfg(feature = "crypto")]
impl Check {
    fn run<'js>(self, cx: &Ctx<'js>, args: &[Value<'js>]) -> Result<()> {
        match self {
            Check::RandomInt => {
                let number = |i: usize| args.get(i).and_then(Value::as_number);
                // Compared as LLRT reads them.
                let range = match (number(0), number(1)) {
                    (Some(max), None) if args.len() == 1 => Some((0, max as i64)),
                    (Some(min), Some(max)) => Some((min as i64, max as i64)),
                    _ => None,
                };
                if let Some((min, max)) = range
                    && min >= max
                {
                    return Err(out_of_range(
                        cx,
                        &format!(
                            "crypto.randomInt: \"max\" must be greater than \"min\" ({min}), \
                             received {max}"
                        ),
                    ));
                }
            }
            Check::RandomFill => {
                for number in args.iter().skip(1).filter_map(Value::as_number) {
                    if !(0.0..=f64::from(i32::MAX)).contains(&number) {
                        return Err(out_of_range(
                            cx,
                            &format!("crypto.randomFill: {number} is out of range"),
                        ));
                    }
                }
            }
        }
        Ok(())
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

/// One of LLRT's functions behind a [`Check`] of its arguments. A class
/// for the garbage collector, as [`Guarded`].
#[cfg(feature = "crypto")]
struct Checked<'js> {
    inner: Function<'js>,
    check: Check,
}
#[cfg(feature = "crypto")]
// SAFETY: the only lifetime-bearing field is the traced function handle.
unsafe impl<'js> JsLifetime<'js> for Checked<'js> {
    type Changed<'to> = Checked<'to>;
}
#[cfg(feature = "crypto")]
impl<'js> Trace<'js> for Checked<'js> {
    fn trace<'a>(&self, tracer: Tracer<'a, 'js>) {
        self.inner.trace(tracer);
    }
}
#[cfg(feature = "crypto")]
impl<'js> JsClass<'js> for Checked<'js> {
    const NAME: &'static str = "NshCheckedFunction";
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
        let args: Vec<Value<'js>> = (0..params.len()).filter_map(|i| params.arg(i)).collect();
        this.check.run(&cx, &args)?;
        this.inner.call((Rest(args),))
    }
}

/// Puts `object`'s function `name` behind `check`.
#[cfg(feature = "crypto")]
fn check<'js>(cx: &Ctx<'js>, object: &Object<'js>, name: &str, check: Check) -> Result<()> {
    let inner: Function = object.get(name)?;
    object.set(name, Class::instance(cx.clone(), Checked { inner, check })?)
}

/// `inner` behind the ceiling, as a function value.
fn guarded<'js>(
    cx: &Ctx<'js>,
    inner: Function<'js>,
    name: &'static str,
    size_only: bool,
    bytes: Option<Function<'js>>,
) -> Result<Value<'js>> {
    Ok(Class::instance(
        cx.clone(),
        Guarded {
            inner,
            name,
            size_only,
            bytes,
        },
    )?
    .into_value())
}

/// Puts the global `Buffer`'s allocations behind the ceiling (the `buffer`
/// module exports the same constructor).
pub(crate) fn guard_buffer(cx: &Ctx<'_>) -> Result<()> {
    let buffer: Object = cx.globals().get("Buffer")?;
    let alloc: Function = buffer.get("alloc")?;
    let bytes: Function = buffer.get("from")?;
    buffer.set(
        "alloc",
        guarded(cx, alloc.clone(), "Buffer.alloc", false, Some(bytes))?,
    )?;
    for name in ["allocUnsafe", "allocUnsafeSlow"] {
        let what = if name == "allocUnsafe" {
            "Buffer.allocUnsafe"
        } else {
            "Buffer.allocUnsafeSlow"
        };
        buffer.set(name, guarded(cx, alloc.clone(), what, true, None)?)?;
    }
    Ok(())
}

/// Puts the global `crypto` object's functions behind their checks.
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
        guarded(cx, random, "crypto.randomBytes", false, None)?,
    )?;
    check(cx, object, "randomInt", Check::RandomInt)?;
    check(cx, object, "randomFill", Check::RandomFill)?;
    check(cx, object, "randomFillSync", Check::RandomFill)
}

/// The `crypto` module: LLRT's, evaluated as an inner module, its
/// functions behind their checks.
#[cfg(feature = "crypto")]
pub(crate) struct CryptoModule;

#[cfg(feature = "crypto")]
impl ModuleDef for CryptoModule {
    fn declare(declare: &Declarations) -> Result<()> {
        quickjs_jit_stdlib::crypto::CryptoModule::declare(declare)
    }

    fn evaluate<'js>(cx: &Ctx<'js>, exports: &Exports<'js>) -> Result<()> {
        let (inner, done) = Module::declare_def::<quickjs_jit_stdlib::crypto::CryptoModule, _>(
            cx.clone(),
            "nsh:crypto-llrt",
        )?
        .eval()?;
        done.finish::<()>()?;
        let default: Object = inner.namespace()?.get("default")?;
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

    /// Each of these ended the process, or would have where a `usize` is
    /// 32 bits.
    #[test]
    fn arguments_llrt_panics_on_throw_or_work() {
        let host = Host::new().unwrap();
        host.eval_source(
            r#"
            import { randomInt, randomFillSync } from 'crypto';
            const tried = (f) => { try { return String(f()); } catch (e) { return `${e.name}:${e.code}`; } };
            const range = 'RangeError:ERR_OUT_OF_RANGE';
            const cases = [
              [() => Buffer.alloc(2, '').join(), '0,0'],
              [() => Buffer.alloc(2, '', 'base64').join(), '0,0'],
              [() => Buffer.alloc(2, new Uint8Array(0)).join(), '0,0'],
              [() => Buffer.alloc(2, 'ff', 'hex').join(), '255,255'],
              [() => Buffer.alloc(3, new Uint8Array([1, 2])).join(), '1,2,1'],
              [() => Buffer.alloc(2, 7).join(), '7,7'],
              [() => randomInt([].length), range],
              [() => randomInt(5, 5), range],
              [() => randomInt(0.5), range],
              [() => randomInt(NaN), range],
              [() => crypto.randomInt(3, 1), range],
              [() => randomInt(1), '0'],
              [() => randomInt(-3, -2), '-3'],
              [() => randomFillSync(new Uint8Array(8), 8, -1), range],
              [() => randomFillSync(new Uint8Array(8), 8, 0xffffffff), range],
              [() => crypto.randomFill(new Uint8Array(8), 8, -1, () => {}), range],
              [() => randomFillSync(new Uint8Array(8), 2, 4).length, '8'],
            ];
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
}
