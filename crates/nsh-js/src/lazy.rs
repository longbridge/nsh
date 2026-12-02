//! `lazy(load, options)`: a component whose code loads the first time it
//! renders, its JS face on QuickJS (the browser's is `nsh-platform-web`'s
//! `web/browser/lazy.js`, the same code over the browser's signals).
//!
//! The export is a native function that forwards to a JS function over
//! the native `signal`, `computed` and `untracked`, made the first time an
//! app calls `lazy` (apps that never do parse nothing). What it keeps is
//! two signals (the loaded component, the failure) and the running load's
//! promise, which QuickJS follows itself. The component it makes renders a
//! memo of the loaded component called with its props, the `fallback`
//! while the load runs, or a throw of what the load failed with, which
//! reaches the `ErrorBoundary` above as any failing binding does. A render
//! after a failure loads again.

use std::ffi::c_int;

use rquickjs::qjs;

use crate::reactive;

type JsValue = qjs::JSValue;
type JsContext = qjs::JSContext;

const SOURCE: &str = r#"(signal, computed, untracked) => function lazy(load, options) {
  if (typeof load !== "function") throw new TypeError("lazy: the loader is not a function");
  const loaded = signal(undefined), failed = signal(undefined);
  let loading;
  const start = () => loading ??= untracked(() => {
    if (failed()) failed.set(undefined);
    return new Promise((resolve) => resolve(load())).then((module) => {
      const component = typeof module === "function" ? module : module?.default;
      if (typeof component !== "function") throw new TypeError("lazy: the loader gave no component (a function, or a module with a default export)");
      loaded.set([component]);
    }).catch((error) => { loading = undefined; failed.set([error]); });
  });
  const Lazy = (props) => {
    start();
    return computed(() => {
      const component = loaded();
      if (component) return untracked(() => component[0](props));
      const error = failed();
      if (error) throw error[0];
      const fallback = options?.fallback;
      return typeof fallback === "function" ? untracked(fallback) : undefined;
    });
  };
  Lazy.preload = () => start();
  return Lazy;
}"#;

/// The `lazy` export of `nsh` (owned), made when the module is first
/// imported: a function holding the object that keeps the JS function
/// [`call`] makes.
pub(crate) fn export(cx: *mut JsContext) -> JsValue {
    // SAFETY: the function keeps a dup of its data; ours is freed.
    unsafe {
        let mut data = [qjs::JS_NewObject(cx)];
        let f = qjs::JS_NewCFunctionData(cx, Some(call), 2, 0, 1, data.as_mut_ptr());
        qjs::JS_FreeValue(cx, data[0]);
        f
    }
}

/// `lazy(load, options)`: the JS function's result, the function made and
/// kept in the data object by the first call.
unsafe extern "C" fn call(
    cx: *mut JsContext,
    _this: JsValue,
    argc: c_int,
    argv: *mut JsValue,
    _magic: c_int,
    data: *mut JsValue,
) -> JsValue {
    // SAFETY: one data value (`export`); values got are owned and freed,
    // the arguments are borrowed for the call.
    unsafe {
        let holder = *data;
        let mut lazy = qjs::JS_GetPropertyStr(cx, holder, c"lazy".as_ptr());
        if qjs::JS_IsUndefined(lazy) {
            lazy = make(cx);
            if qjs::JS_IsException(lazy) {
                return lazy;
            }
            qjs::JS_SetPropertyStr(cx, holder, c"lazy".as_ptr(), qjs::JS_DupValue(cx, lazy));
        }
        let result = qjs::JS_Call(cx, lazy, qjs::JS_UNDEFINED, argc, argv);
        qjs::JS_FreeValue(cx, lazy);
        result
    }
}

/// [`SOURCE`]'s `lazy` over the native reactive functions (owned); the
/// exception when it does not evaluate.
fn make(cx: *mut JsContext) -> JsValue {
    // SAFETY: a script of `SOURCE.len()` bytes evaluated in a live context;
    // QuickJS copies it and its name.
    let make = unsafe {
        let source = std::ffi::CString::new(SOURCE).unwrap_or_default();
        qjs::JS_Eval(
            cx,
            source.as_ptr(),
            SOURCE.len() as _,
            c"<nsh:lazy>".as_ptr(),
            qjs::JS_EVAL_TYPE_GLOBAL as c_int,
        )
    };
    // SAFETY: an inline tag check.
    if unsafe { qjs::JS_IsException(make) } {
        return make;
    }
    let mut args = [
        reactive::new_function(cx, c"signal", reactive::signal, 2),
        reactive::new_function(cx, c"computed", reactive::computed, 2),
        reactive::new_function(cx, c"untracked", reactive::untrack, 1),
    ];
    // SAFETY: a call with owned arguments, freed after it with the function.
    unsafe {
        let lazy = qjs::JS_Call(cx, make, qjs::JS_UNDEFINED, 3, args.as_mut_ptr());
        qjs::JS_FreeValue(cx, make);
        for arg in args {
            qjs::JS_FreeValue(cx, arg);
        }
        lazy
    }
}
