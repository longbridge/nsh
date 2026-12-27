//! Bounded reads from a live QuickJS host. Construct each view before measuring.

use std::alloc::{GlobalAlloc, Layout, System};

use super::*;

#[derive(Clone, Copy, Debug, Default)]
struct Counts {
    rust: usize,
    vm: usize,
    largest: usize,
    copied: usize,
    legacy: usize,
    calls: usize,
}

fn argument_host(cx: Ctx) -> CallHost<'static> {
    CallHost::for_call(cx, UNDEFINED, UNDEFINED, args(0, std::ptr::null_mut()))
}

#[cfg(test)]
thread_local! {
    static GETTERS: Cell<usize> = const { Cell::new(0) };
    static ACTIVE: Cell<Option<Counts>> = const { Cell::new(None) };
}

fn observe(f: impl FnOnce(&mut Counts)) {
    let _ = ACTIVE.try_with(|cell| {
        if let Some(mut n) = cell.get() {
            f(&mut n);
            cell.set(Some(n));
        }
    });
}

pub(crate) fn vm(size: usize) {
    observe(|n| {
        n.vm += 1;
        n.largest = n.largest.max(size);
    });
}

pub(super) fn legacy_call() {
    observe(|n| n.calls += 1);
}

pub(super) fn copied(size: usize) {
    observe(|n| n.copied += size);
}

struct Probe;
#[global_allocator]
static ALLOC: Probe = Probe;

// SAFETY: all layouts and pointers pass through unchanged. The counter uses
// constant-initialized, destructor-free TLS and performs no allocation.
unsafe impl GlobalAlloc for Probe {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        observe(|n| {
            n.rust += 1;
            n.largest = n.largest.max(layout.size());
        });
        // SAFETY: forwarded from the caller.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        // SAFETY: allocated above with System and this layout.
        unsafe { System.dealloc(p, layout) }
    }
}

// Measure the stock owned result before the caller has any length to check.
fn stock(input: JsIn<'_>) -> Option<Vec<u8>> {
    let bytes = std::hint::black_box(input.as_bytes())?;
    observe(|n| n.legacy += bytes.len());
    Some(bytes)
}

#[test]
fn stock_copy_before_bound() {
    let host = crate::Host::new().unwrap();
    host.with_raw(|cx| {
        let h = argument_host(cx);
        for n in [4096, 4097, 1_048_576] {
            let view = js::uint8_array(cx, &vec![7; n]).unwrap();
            let input = JsIn::new(&h, to_raw(view.raw()));
            ACTIVE.set(Some(Counts::default()));
            let bytes = stock(input).unwrap();
            let counts = ACTIVE.take().unwrap();

            assert_eq!(counts.legacy, n);
            assert_eq!(counts.calls, 1);
            assert!(counts.rust >= 1 && counts.largest >= n);
            assert_eq!(bytes.len() <= 4096, n == 4096);
            assert!(bytes.iter().all(|&b| b == 7));
        }
    });
}

fn probe(expression: &str, cap: usize, want: Result<usize, &'static str>, exact: bool) {
    let host = crate::Host::new().unwrap();
    let source = format!(
        r#"
        globalThis.hits = 0;
        function trap() {{ hits++; throw 1 }}
        globalThis.input = {expression};
        globalThis.DataView = new Proxy(function(){{}}, {{get:trap}});
        Object.defineProperty(ArrayBuffer.prototype, "resizable", {{get:trap}});
    "#
    );
    host.eval_script("bounded.js", &source).unwrap();
    host.with_raw(|cx| {
        let global = js::global(cx);
        let v = js::get(cx, global.raw(), "input").unwrap();
        let h = argument_host(cx);
        let input = JsIn::new(&h, to_raw(v.raw()));
        let mut dst = [0xcc; 4098];
        ACTIVE.set(Some(Counts::default()));
        let got = input.copy_uint8_into(&mut dst[1..=cap]);
        let counts = ACTIVE.take().unwrap();

        assert_eq!(got, want);
        assert_eq!(counts.calls, 0);
        if exact {
            assert_eq!(
                (counts.rust, counts.vm, counts.largest, counts.legacy),
                (0, 0, 0, 0),
                "{counts:?}"
            );
        }
        let len = want.unwrap_or_default();
        assert_eq!(counts.copied, len);
        assert_eq!(dst[0], 0xcc);
        assert!(dst[len + 1..].iter().all(|&b| b == 0xcc));
        assert!(dst[1..len + 1].iter().all(|&b| b == 7));
        let hits = js::get(cx, global.raw(), "hits").unwrap();
        assert_eq!(js::to_number(cx, hits.raw()).unwrap(), 0.0);
    });
    assert!(!host.has_exception());
}

#[test]
fn exact_slice() {
    probe("new Uint8Array(0)", 0, Ok(0), true);
    for n in [4096, 4095, 1024, 1, 0] {
        let expr = format!(
            r#"(() => {{
            const b = new Uint8Array(1048576).fill(99);
            const v = b.subarray(b.length - {n}).fill(7);
            for (const k of ["byteLength","buffer","byteOffset"])
                Object.defineProperty(v,k,{{get:trap}});
            return v;
        }})()"#
        );
        probe(&expr, 4096, Ok(n), true);
    }
}

#[test]
fn oversized_no_copy() {
    probe("new Uint8Array(1048576)", 4096, Err("limit"), true);
}

#[test]
fn small_offset_view() {
    probe(
        "new Uint8Array(1048576).subarray(333,336).fill(7)",
        3,
        Ok(3),
        true,
    );
}

#[test]
fn over_limit_no_copy() {
    for (n, cap) in [(4097, 4096), (1025, 1024), (1, 0)] {
        probe(&format!("new Uint8Array({n})"), cap, Err("limit"), true);
    }
}

#[test]
fn intrinsic_only() {
    for expr in [
        "new Uint8ClampedArray(1)",
        "new Uint16Array(1)",
        "new ArrayBuffer(2)",
        "new DataView(new ArrayBuffer(1))",
        "[7]",
        "({get byteLength(){trap()}})",
        "new Proxy(new Uint8Array(1),{get:trap,getPrototypeOf:trap})",
        "new Uint8Array(new SharedArrayBuffer(2))",
        "new Uint8Array(new ArrayBuffer(2,{maxByteLength:8}))",
        "new Uint8Array(new ArrayBuffer(4,{maxByteLength:8}),1,2)",
        "(()=>{let v=new Uint8Array(new ArrayBuffer(2,{maxByteLength:8}));v.buffer.resize(4);return v})()",
        "(()=>{let b=new ArrayBuffer(4,{maxByteLength:8});let v=new Uint8Array(b,2,2);b.resize(1);return v})()",
        "(()=>{let v=new Uint8Array(2);v.buffer.transfer();return v})()",
    ] {
        probe(expr, 2, Err("invalid"), false);
    }
}

#[test]
fn missing_intrinsic() {
    let host = crate::Host::new().unwrap();
    host.with_raw(|cx| {
        let value = js::uint8_array(cx, &[7]).unwrap();
        let h = argument_host(cx);
        let input = JsIn::new(&h, to_raw(value.raw()));
        let mut dst = [0xcc];
        assert_eq!(input.copy_uint8_into(&mut dst), Ok(1));
        web::web(cx).resizable = V::undefined();
        dst.fill(0xcc);
        ACTIVE.set(Some(Counts::default()));
        let result = input.copy_uint8_into(&mut dst);
        let counts = ACTIVE.take().unwrap();
        assert_eq!(result, Err("unsupported"));
        assert_eq!(
            (counts.rust, counts.vm, counts.copied, counts.calls),
            (0, 0, 0, 0)
        );
        assert_eq!(dst, [0xcc]);
    });
}

#[test]
fn fixed_view_is_a_snapshot() {
    let host = crate::Host::new().unwrap();
    host.eval_script(
        "offset.js",
        "globalThis.input = new Uint8Array([99, 4, 5, 6, 98]).subarray(1, 4)",
    )
    .unwrap();
    let mut dst = [0xcc; 5];
    host.with_raw(|cx| {
        let v = js::get(cx, js::global(cx).raw(), "input").unwrap();
        let h = argument_host(cx);
        let input = JsIn::new(&h, to_raw(v.raw()));
        assert_eq!(input.copy_uint8_into(&mut dst[1..4]), Ok(3));
    });
    host.eval_script("mutate.js", "input.fill(0)").unwrap();
    assert_eq!(dst, [0xcc, 4, 5, 6, 0xcc]);
}

#[test]
fn pending_vm_exception_prevents_copy() {
    let host = crate::Host::new().unwrap();
    host.with_raw(|cx| {
        let h = argument_host(cx);
        let view = js::uint8_array(cx, &[7]).unwrap();
        let input = JsIn::new(&h, to_raw(view.raw()));
        let mut out = [0xcc];
        let _ = js::throw(cx, V::bool(true));
        assert!(!h.has_pending());
        let result = input.copy_uint8_into(&mut out);
        let prior = js::take_exception(cx);
        assert_eq!(h.bool(to_raw(prior.raw())), Some(true));
        assert_eq!(result, Err("unsupported"));
        assert_eq!(out, [0xcc]);
        assert_eq!(input.copy_uint8_into(&mut out), Ok(1));
        assert_eq!(out, [7]);
    });
}

// Inject an uncatchable failure at the exact captured native getter.
// No timers, over-budget loops or memory pressure.
unsafe extern "C" fn interrupted(cx: Ctx, _: Raw, _: c_int, _: *mut Raw) -> Raw {
    GETTERS.set(GETTERS.get() + 1);
    // SAFETY: invoked by the VM in its own live context. JS_Throw consumes
    // the owned error. No Rust panic crosses the native function boundary.
    unsafe {
        let error = qjs::JS_NewError(cx);
        if qjs::JS_IsException(error) {
            return error;
        }
        qjs::JS_SetUncatchableError(cx, error);
        qjs::JS_Throw(cx, error)
    }
}

#[test]
fn outside_calls_deny_before_the_getter() {
    let host = crate::Host::new().unwrap();
    host.with_raw(|cx| {
        let h = host_outside_calls(cx);
        let view = js::uint8_array(cx, &[7]).unwrap();
        let getter = js::function(cx, c"interrupt", interrupted, 0).unwrap();
        let original = std::mem::replace(&mut web::web(cx).resizable, getter);
        let mut out = [0xcc];
        let raw = to_raw(view.raw());
        // Both component property decoders and callback replies use this host.
        assert_eq!(
            JsIn::new(&h, raw).copy_uint8_into(&mut out),
            Err("unsupported")
        );
        assert_eq!(out, [0xcc]);
        assert!(h.interrupted.borrow().is_none());
        assert!(classes(cx).uncatchable.borrow().is_none());
        web::web(cx).resizable = original;
        assert_eq!(
            JsIn::new(&argument_host(cx), raw).copy_uint8_into(&mut out),
            Ok(1)
        );
        assert_eq!(out, [7]);
    });
    assert!(!host.has_pending_ops());
    assert!(!host.has_exception());
}

fn interrupted_conversion(queue: Option<bool>, prior: bool) {
    let host = crate::Host::new().unwrap();
    assert!(!host.has_pending_ops());
    let (exception, fatal) = host.with_raw(|cx| {
        let h = argument_host(cx);
        let view = js::uint8_array(cx, &[7]).unwrap();
        let input = JsIn::new(&h, to_raw(view.raw()));
        let mut out = [0xcc];
        let getter = js::function(cx, c"interrupt", interrupted, 0).unwrap();
        web::web(cx).resizable = getter;
        if prior {
            let _ = js::call(cx, web::web(cx).resizable.raw(), UNDEFINED, &[]);
            classes(cx)
                .uncatchable
                .replace(Some(js::take_exception(cx)));
        }
        let mut observed = None;
        // An argument decoder can handle a conversion error locally.
        let raw = if let Some(promise) = queue {
            h.send(promise, |_| {
                observed = Some(input.copy_uint8_into(&mut out));
                Ok(RustCall::Op(Box::new(|_| Ok(Box::new(())))))
            })
        } else {
            observed = Some(input.copy_uint8_into(&mut out));
            h.finish(Ok(to_raw(UNDEFINED)))
        };
        let error = js::take_exception(cx);
        assert_eq!(
            observed,
            Some(Err(if prior { "unsupported" } else { "invalid" }))
        );
        assert!(classes(cx).uncatchable.borrow().is_none());
        assert!(h.interrupted.borrow().is_none());
        assert_eq!(out, [0xcc]);
        // SAFETY: check the return tag and the owned pending value.
        unsafe {
            (
                qjs::JS_IsException(raw),
                qjs::JS_IsUncatchableError(error.raw()),
            )
        }
    });
    assert!(!host.has_pending_ops(), "queued after interruption");
    assert!(exception && fatal, "discarded native interruption");
}

#[test]
fn interruption_survives_handled_conversion() {
    interrupted_conversion(None, false);
    interrupted_conversion(None, true);
}

#[test]
fn interruption_prevents_enqueue() {
    for promise in [false, true] {
        interrupted_conversion(Some(promise), false);
        interrupted_conversion(Some(promise), true);
    }
}

#[test]
fn ordinary_bounded_read_can_enqueue() {
    for promise in [false, true] {
        let host = crate::Host::new().unwrap();
        assert!(!host.has_pending_ops());
        host.with_raw(|cx| {
            let h = argument_host(cx);
            let view = js::uint8_array(cx, &[7]).unwrap();
            let input = JsIn::new(&h, to_raw(view.raw()));
            let mut out = [0xcc];
            let raw = h.send(promise, |_| {
                input
                    .copy_uint8_into(&mut out)
                    .map_err(|_| Thrown::Error("invalid".into()))?;
                Ok(RustCall::Op(Box::new(|_| Ok(Box::new(())))))
            });
            let result = V::own(cx, raw);
            // SAFETY: tag check on the live returned value.
            assert_eq!(unsafe { qjs::JS_IsPromise(result.raw()) }, promise);
            assert_eq!(result.is_undefined(), !promise);
            assert_eq!(out, [7]);
        });
        let ops = host.take_ops().ops;
        assert!(matches!(&ops[..], [nsh_core::Op::Rust(op)] if (op.call != 0) == promise));
        assert!(!host.has_exception());
    }
}

#[test]
fn counters_connected() {
    let host = crate::Host::new().unwrap();
    host.with_raw(|cx| {
        ACTIVE.set(Some(Counts::default()));
        let rust = std::hint::black_box(vec![0u8; 4097]);
        let vm = js::array_buffer(cx, &rust).unwrap();
        let n = ACTIVE.take().unwrap();
        assert!(n.vm > 0 && n.rust > 0 && n.largest >= 4097);
        drop(vm);
    });
}

// Exercise the property and callback dispatchers with a decoder that would
// accept a fallback on malformed data, but refuses an unsupported host.
#[cfg(test)]
mod routes {
    use std::{
        cell::{Cell, RefCell},
        future::Future,
        pin::Pin,
        task::{Context, Poll, Waker},
    };

    use nsh_core::{
        element::{Answer, JsHost, JsIn, JsOwned, Prop, PropError, Registry, TsTypes},
        prelude::*,
    };

    thread_local! {
        static DENIED: Cell<usize> = const { Cell::new(0) };
        static ANSWERS: RefCell<Vec<Answer<Result<Byte, String>>>> = const { RefCell::new(Vec::new()) };
    }

    #[derive(Clone, Default, PartialEq)]
    struct Byte(u8);

    impl JsValue for Byte {
        fn ts_type(_: &mut TsTypes) -> String {
            "Uint8Array".into()
        }
        fn from_js(input: JsIn<'_>) -> Result<Self, PropError> {
            let mut dst = [0xcc];
            match input.copy_uint8_into(&mut dst) {
                Err("unsupported") if dst == [0xcc] => {
                    DENIED.set(DENIED.get() + 1);
                    Err(PropError("unsupported".into()))
                }
                _ => Ok(Self(dst[0])),
            }
        }
        fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
            Ok(JsOwned::new(host, host.undefined()))
        }
    }

    #[derive(Default)]
    struct DisplayByte;

    #[derive(Clone, PartialEq, Props)]
    struct DisplayByteProps {
        #[prop(default)]
        byte: Prop<Byte>,
    }

    impl Component for DisplayByte {
        type Props = DisplayByteProps;
        type Event = NoEvent;
        fn view(props: DisplayByteProps, _: Scope<NoEvent>) -> impl IntoElement {
            text(move || props.byte.get().0.to_string())
        }
    }

    #[module]
    struct Requests;

    #[module]
    impl Requests {
        pub(crate) fn ask(callback: Callback<(), Byte>) {
            ANSWERS.with(|a| a.borrow_mut().push(callback.call_async(())));
        }
        pub(crate) fn echo(byte: Byte) -> u32 {
            byte.0.into()
        }
    }

    #[test]
    fn properties_and_posted_replies_do_not_enter_the_getter() {
        let mut registry = Registry::ui_set("test/bytes");
        registry.register::<DisplayByte>().module::<Requests>();
        let host = crate::Host::with_options(crate::HostOptions {
            ui_sets: vec![registry],
            ..Default::default()
        })
        .unwrap();
        DENIED.set(0);
        super::GETTERS.set(0);
        let original = host.with_raw(|cx| {
            let getter = super::js::function(cx, c"interrupt", super::interrupted, 0).unwrap();
            std::mem::replace(&mut super::web::web(cx).resizable, getter)
        });
        host.eval_source(
            r#"
            import { mount, signal } from "nsh";
            import { DisplayByte, Requests } from "test/bytes";
            const bytes = signal(new Uint8Array([1]));
            mount(() => DisplayByte({ get byte() { return bytes(); } }));
            bytes.set(new Uint8Array([2]));
            Requests.ask(() => bytes());
            Requests.ask(async () => bytes());
        "#,
        )
        .unwrap();
        host.run_posted_without_core();
        host.run_jobs();
        let mut cx = Context::from_waker(Waker::noop());
        ANSWERS.with(|a| {
            let answers = a.take();
            assert_eq!(answers.len(), 2);
            for mut answer in answers {
                assert!(matches!(Pin::new(&mut answer).poll(&mut cx), Poll::Ready(Err(e)) if e.contains("unsupported")));
            }
        });
        assert_eq!(super::GETTERS.get(), 0);
        assert!(DENIED.get() >= 4, "denied {}", DENIED.get());
        assert!(!host.take_ops().ops.iter().any(|op| matches!(
            op,
            nsh_core::Op::SetProp {
                prop: nsh_core::Prop::RustProp("byte", _),
                ..
            }
        )));
        host.with_raw(|cx| {
            super::web::web(cx).resizable = original;
            assert!(super::classes(cx).uncatchable.borrow().is_none());
        });
        assert!(!host.has_exception());
        host.eval_source(
            r#"
            import { Requests } from "test/bytes";
            if (Requests.echo(new Uint8Array([7])) !== 7) throw Error("stale interrupt");
        "#,
        )
        .unwrap();
    }
}
