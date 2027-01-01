use rquickjs::{Ctx, Function, Object, Result, Type, Value, function::Rest, prelude::Coerced};

/// Installs `console`, routed to the `log` facade with target `js`.
pub(crate) fn install(cx: &Ctx<'_>) -> Result<()> {
    let console = Object::new(cx.clone())?;
    for (name, level) in [
        ("log", log::Level::Info),
        ("info", log::Level::Info),
        ("debug", log::Level::Debug),
        ("warn", log::Level::Warn),
        ("error", log::Level::Error),
    ] {
        let f = Function::new(cx.clone(), move |args: Rest<Value<'_>>| {
            if !log::log_enabled!(target: "js", level) {
                return Ok(());
            }
            let mut line = String::new();
            for (i, arg) in args.0.iter().enumerate() {
                if i > 0 {
                    line.push(' ');
                }
                format_value(arg, &mut line)?;
            }
            log::log!(target: "js", level, "{line}");
            Ok::<_, rquickjs::Error>(())
        })?;
        console.set(name, f)?;
    }
    cx.globals().set("console", console)
}

/// Formats like a browser console: strings verbatim, errors with their
/// stack, functions by name, objects and arrays as JSON. What the value's own
/// getters and `toString` throw is dropped; an error only when the VM stops
/// the script (`Limits::call_budget`).
pub(crate) fn format_value(value: &Value<'_>, out: &mut String) -> Result<()> {
    let cx = value.ctx();
    match value.type_of() {
        Type::String => {
            if let Some(Ok(s)) = value.as_string().map(|s| s.to_string()) {
                out.push_str(&s);
            }
        }
        Type::Exception => {
            if let Some(e) = value.as_exception() {
                out.push_str(&e.to_string());
                // It reads the error's properties, and drops what they throw.
                if cx.has_exception() {
                    caught(cx, Err::<(), _>(rquickjs::Error::Exception))?;
                }
            }
        }
        Type::Function | Type::Constructor => {
            let name = match value.as_object() {
                Some(function) => caught(cx, function.get::<_, String>("name"))?,
                None => None,
            }
            .filter(|n| !n.is_empty());
            out.push_str(&format!(
                "[Function {}]",
                name.as_deref().unwrap_or("(anonymous)")
            ));
        }
        #[cfg(not(target_arch = "wasm32"))]
        Type::Object if let Some(len) = file_length(value) => {
            out.push_str(&format!("[Uint8Array of {len} bytes in a file]"));
        }
        Type::Object | Type::Array => {
            // Cycles or exotic values make JSON fail: fall back to toString.
            match caught(cx, cx.json_stringify(value.clone()))?.flatten() {
                Some(json) => out.push_str(&json.to_string().unwrap_or_default()),
                None => push_coerced(value, out)?,
            }
        }
        _ => push_coerced(value, out)?,
    }
    Ok(())
}

/// How many bytes `value` stands for when they are a large file's.
#[cfg(not(target_arch = "wasm32"))]
fn file_length(value: &Value<'_>) -> Option<u64> {
    let cx = value.ctx().as_raw().as_ptr();
    // A context without a host has no such bytes.
    if crate::state::state(cx).is_null() {
        return None;
    }
    crate::web::file_bytes::pieces(cx, value.as_raw()).map(|pieces| pieces.len())
}

fn push_coerced(value: &Value<'_>, out: &mut String) -> Result<()> {
    if let Some(Coerced(s)) = caught(value.ctx(), value.get::<Coerced<String>>())? {
        out.push_str(&s);
    }
    Ok(())
}

/// What `result` holds, its exception dropped. One left pending would be
/// thrown by what runs next and looks for one, such as an `import()`.
fn caught<T>(cx: &Ctx<'_>, result: Result<T>) -> Result<Option<T>> {
    if let Err(rquickjs::Error::Exception) = result {
        let exception = cx.catch();
        if exception.is_uncatchable_error() {
            return Err(cx.throw(exception));
        }
    }
    Ok(result.ok())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering::Relaxed;

    use rquickjs::{Context, Runtime};

    use super::*;

    fn fmt(src: &str) -> String {
        let rt = Runtime::new().unwrap();
        let cx = Context::full(&rt).unwrap();
        cx.with(|cx| {
            let value: Value = cx.eval(src).unwrap();
            let mut out = String::new();
            format_value(&value, &mut out).unwrap();
            assert!(!cx.has_exception(), "{src} left an exception");
            out
        })
    }

    /// The VM stopping a script is not one of the errors that are dropped.
    #[test]
    fn a_stopped_script_stays_stopped() {
        let rt = Runtime::new().unwrap();
        // Atomic: the handler is `Send` with `quickjs-jit`'s `parallel` feature.
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        rt.set_interrupt_handler(Some(Box::new(move || stopped.load(Relaxed))));
        let cx = Context::full(&rt).unwrap();
        cx.with(|cx| {
            for src in [
                "({ toJSON() { for (;;); } })",
                "Object.defineProperty(new Error(), 'message', { get() { for (;;); } })",
                "Object.defineProperty(() => 1, 'name', { get() { for (;;); } })",
            ] {
                let value: Value = cx.eval(src).unwrap();
                stop.store(true, Relaxed);
                assert!(format_value(&value, &mut String::new()).is_err(), "{src}");
                stop.store(false, Relaxed);
                assert!(cx.catch().is_uncatchable_error(), "{src}");
            }
        });
    }

    #[test]
    fn formats_like_a_console() {
        assert_eq!(fmt("'text'"), "text");
        assert_eq!(fmt("42"), "42");
        assert_eq!(
            fmt("({ a: 1, b: [true, null] })"),
            r#"{"a":1,"b":[true,null]}"#
        );
        assert_eq!(fmt("(function named() {})"), "[Function named]");
        assert!(fmt("new Error('bad')").starts_with("Error: bad"));
        // Cycles cannot be JSON: fall back to toString instead of failing.
        assert_eq!(
            fmt("(() => { const o = {}; o.o = o; return o; })()"),
            "[object Object]"
        );
        // What a value throws while it is read is dropped.
        let throws = "() { throw Error('no') }";
        assert_eq!(
            fmt(&format!("({{ toJSON{throws}, toString{throws} }})")),
            ""
        );
        assert_eq!(fmt("Symbol('s')"), "");
        assert_eq!(
            fmt("Object.assign(new Error('bad'), { message: Symbol(), stack: '' })"),
            "Error:\n"
        );
        assert_eq!(
            fmt(&format!(
                "Object.defineProperty(() => 1, 'name', {{ get{throws} }})"
            )),
            "[Function (anonymous)]"
        );
    }
}
