//! Standard modules share NSH's VM, event loop and native permission boundary.
//!
//! Portable LLRT modules run in the same QuickJS VM on every platform.
//! Browser I/O uses host Web APIs; pure standard modules stay upstream-owned.
#[cfg(feature = "crypto")]
use rquickjs::module::{Declarations, Exports, ModuleDef};
use rquickjs::{Ctx, Error, Module, Result, Value, object::Accessor, qjs};

use crate::web::{js, web};

mod bounds;
mod console;
pub(crate) mod declarations;
mod encoding;
mod os;
#[cfg(any(target_arch = "wasm32", test))]
mod path;
pub(crate) mod process;
pub(crate) mod scheduler;
mod url;
pub(crate) mod websocket;
#[cfg(feature = "zlib")]
mod zlib;

#[cfg(target_arch = "wasm32")]
mod random;

pub(crate) const NAMES: &[&str] = nsh_core::js::STANDARD_MODULES;

/// Only canonical reference specifiers are accepted; aliases stay denied.
pub(crate) fn normalize(name: &str) -> Option<&str> {
    NAMES.iter().copied().find(|candidate| *candidate == name)
}

pub(crate) fn load<'js>(cx: &Ctx<'js>, name: &str) -> Result<Module<'js>> {
    // LLRT's crypto module expects the classes its global defines.
    // Compiling to bytecode declares modules in a context without NSH's
    // state, and runs none.
    #[cfg(feature = "crypto")]
    if name == "crypto" && !crate::state::state(cx.as_raw().as_ptr()).is_null() {
        init_crypto(cx)?;
    }
    macro_rules! declare {
        ($ty:ty) => {
            Module::declare_def::<$ty, _>(cx.clone(), name)
        };
    }
    match name {
        "buffer" => declare!(quickjs_jit_stdlib::buffer::BufferModule),
        #[cfg(feature = "crypto")]
        "crypto" => declare!(CryptoModule),
        #[cfg(not(target_arch = "wasm32"))]
        "path" => declare!(quickjs_jit_stdlib::path::PathModule),
        #[cfg(target_arch = "wasm32")]
        "path" => declare!(path::PathModule),
        "url" => declare!(url::UrlModule),
        #[cfg(feature = "zlib")]
        "zlib" => declare!(zlib::ZlibModule),
        "console" => declare!(console::ConsoleModule),
        _ => Err(Error::new_loading(name)),
    }
}

/// Installs one group of [`LAZY`] globals.
type Init = fn(&Ctx<'_>) -> Result<()>;

/// The standard globals made on first use: an app that never touches
/// `process` or `crypto` pays nothing for them when its VM starts. Each
/// name is an accessor until then; reading
/// or assigning any name of a group installs the whole group, which
/// replaces the accessors with plain data properties. An app that froze or
/// sealed `globalThis` keeps the accessors, which give the values installed.
#[cfg(feature = "crypto")]
const LAZY: &[(&[&str], Init)] = &[
    (&["process"], init_process),
    (nsh_core::js::CRYPTO_GLOBALS, init_crypto),
];
/// [`LAZY`] of a runtime without `crypto` (feature `crypto`).
#[cfg(not(feature = "crypto"))]
const LAZY: &[(&[&str], Init)] = &[(&["process"], init_process)];

/// Installs `Buffer` and the lazy standard globals. `Buffer`
/// is made now (about 30 µs): LLRT defines its methods by assignment, and
/// over `%TypedArray%.prototype` members assignments throw once hardening
/// has frozen that prototype, so it must exist before
/// [`crate::sandbox::harden`].
pub(crate) fn install<'js>(cx: &Ctx<'js>) -> Result<()> {
    init_buffer(cx)?;
    let globals = cx.globals();
    for &(names, init) in LAZY {
        for &name in names {
            globals.prop(
                name,
                Accessor::new(
                    move |cx: Ctx<'js>| -> Result<Value<'js>> {
                        init(&cx)?;
                        // Not what the global object now has: that may
                        // still be this accessor.
                        Ok(installed(&cx, name).unwrap_or_else(|| Value::new_undefined(cx)))
                    },
                    move |cx: Ctx<'js>, value: Value<'js>| -> Result<()> {
                        init(&cx)?;
                        if installed(&cx, name).is_none() {
                            // The installation's own assignment.
                            keep(&cx, name, &value);
                            return Ok(());
                        }
                        let raw = cx.as_raw().as_ptr();
                        let value = js::V::dup(raw, value.as_raw());
                        js::assign_global(raw, name, value, true)
                            .map_err(|js::Throw| Error::Exception)
                    },
                )
                .configurable()
                .enumerable(),
            )?;
            let raw = cx.as_raw().as_ptr();
            let accessor = accessor(cx, name)?.expect("just defined");
            web(raw).standard_accessors.push((name, accessor));
        }
    }
    Ok(())
}

/// The value lazy global `name` was installed with, if it was.
fn installed<'js>(cx: &Ctx<'js>, name: &str) -> Option<Value<'js>> {
    let globals = &web(cx.as_raw().as_ptr()).standard_globals;
    let (_, value) = globals.iter().find(|(n, _)| *n == name)?;
    // SAFETY: a new reference to a value of this context.
    Some(unsafe { Value::from_raw(cx.clone(), value.clone_ref().take()) })
}

/// Keeps what lazy global `name` was installed with, for its accessor.
fn keep<'js>(cx: &Ctx<'js>, name: &'static str, value: &Value<'js>) {
    let raw = cx.as_raw().as_ptr();
    let value = js::V::dup(raw, value.as_raw());
    web(raw).standard_globals.push((name, value));
}

/// Global `name`'s own property when it is an accessor.
fn accessor(cx: &Ctx<'_>, name: &str) -> Result<Option<js::Accessor>> {
    let raw = cx.as_raw().as_ptr();
    js::own_accessor(raw, js::global(raw).raw(), name).map_err(|js::Throw| Error::Exception)
}

/// Whether global `name` is still the accessor [`install`] defined.
fn is_lazy(cx: &Ctx<'_>, name: &str) -> Result<bool> {
    let Some(now) = accessor(cx, name)? else {
        return Ok(false);
    };
    let accessors = &web(cx.as_raw().as_ptr()).standard_accessors;
    Ok(accessors.iter().any(|(n, a)| *n == name && a.same(&now)))
}

/// Installs the group of `name` with `install`, unless it was already. The
/// accessors are removed first, so the installation's own assignments define
/// plain properties. Where they could not (the app froze, sealed or
/// otherwise closed `globalThis`), the accessors stay to be assigned, and the
/// values replace those that can go. What the app made of a name (its own
/// property, or none) makes room for the installation, then is put back. One
/// that is not configurable cannot: the installation's assignment throws.
fn install_lazy(
    cx: &Ctx<'_>,
    name: &str,
    install: impl FnOnce(&Ctx<'_>) -> Result<()>,
) -> Result<()> {
    let index = LAZY
        .iter()
        .position(|(names, _)| names.contains(&name))
        .expect("a lazy global");
    let raw = cx.as_raw().as_ptr();
    let groups = &crate::dom::shared(raw).lazy_globals;
    let bit = 1 << index;
    if groups.get() & bit != 0 {
        return Ok(());
    }
    groups.set(groups.get() | bit);
    let names = LAZY[index].0;
    let global = js::global(raw);
    // SAFETY: a live object, no proxy.
    let extensible = unsafe { qjs::JS_IsExtensible(raw, global.raw()) } > 0;
    let mut apps = Vec::new();
    let make = || {
        for &name in names {
            let lazy = is_lazy(cx, name)?;
            if !lazy {
                apps.push(own_property(cx, name)?);
            }
            if extensible {
                js::delete(raw, global.raw(), name)
            } else if !lazy {
                // It could not be put back once deleted.
                js::define(raw, global.raw(), name, js::V::undefined(), true)
            } else {
                Ok(())
            }
            .map_err(|js::Throw| Error::Exception)?;
        }
        install(cx)?;
        for &name in names {
            if let Some(value) = installed(cx, name) {
                let value = js::V::dup(raw, value.as_raw());
                js::define(raw, global.raw(), name, value, true)
                    .map_err(|js::Throw| Error::Exception)?;
            } else {
                keep(cx, name, &cx.globals().get(name)?);
            }
        }
        Ok(())
    };
    let made = make();
    // Each of them, also after an error.
    apps.into_iter()
        .map(OwnProperty::restore)
        .fold(made, Result::and)
}

/// The `crypto` module. LLRT's exports the global `crypto`, which may be the
/// app's: it is NSH's while the module evaluates.
#[cfg(feature = "crypto")]
struct CryptoModule;

#[cfg(feature = "crypto")]
impl ModuleDef for CryptoModule {
    fn declare(declare: &Declarations) -> Result<()> {
        bounds::CryptoModule::declare(declare)
    }

    fn evaluate<'js>(cx: &Ctx<'js>, exports: &Exports<'js>) -> Result<()> {
        with_installed(cx, "crypto", || bounds::CryptoModule::evaluate(cx, exports))
    }
}

/// Runs `f` while lazy global `name` is what it was installed with, then puts
/// back what the app made of it. (The app's stays where `globalThis` is
/// frozen or sealed.)
#[cfg(feature = "crypto")]
fn with_installed<T>(cx: &Ctx<'_>, name: &'static str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let raw = cx.as_raw().as_ptr();
    let property = own_property(cx, name)?;
    if let Some(value) = installed(cx, name) {
        let value = js::V::dup(raw, value.as_raw());
        js::define(raw, js::global(raw).raw(), name, value, true)
            .map_err(|js::Throw| Error::Exception)?;
    }
    let result = f();
    property.restore()?;
    result
}

/// `Buffer` and the LLRT state every standard module returning buffers
/// needs. LLRT's initialization also defines its own `Blob`, `File`, `URL`
/// and `URLSearchParams`; NSH's WHATWG globals stay the objects they were.
fn init_buffer(cx: &Ctx<'_>) -> Result<()> {
    // The globals LLRT's initialization defines over NSH's. Their own
    // properties are kept as they are, not read: NSH's web globals are
    // accessors that make every web class on first read (~60 µs).
    let saved: Vec<_> = ["Blob", "File", "URL", "URLSearchParams"]
        .into_iter()
        .map(|name| own_property(cx, name))
        .collect::<Result<_>>()?;
    quickjs_jit_stdlib::buffer::init(cx)?;
    encoding::install(cx)?;
    bounds::guard_buffer(cx)?;
    // LLRT URL helper classes are registered once; public constructors remain NSH's.
    #[cfg(not(target_arch = "wasm32"))]
    quickjs_jit_stdlib::url::init(cx)?;
    for property in saved {
        property.restore()?;
    }
    Ok(())
}

/// A global's own property as it was: its descriptor (or none).
struct OwnProperty<'a, 'js> {
    cx: &'a Ctx<'js>,
    atom: qjs::JSAtom,
    descriptor: Option<qjs::JSPropertyDescriptor>,
}

impl Drop for OwnProperty<'_, '_> {
    fn drop(&mut self) {
        let raw = self.cx.as_raw().as_ptr();
        // SAFETY: `self.cx` is live; `self` owns the atom and any descriptor values.
        unsafe {
            if let Some(d) = self.descriptor.take() {
                qjs::JS_FreeValue(raw, d.value);
                qjs::JS_FreeValue(raw, d.getter);
                qjs::JS_FreeValue(raw, d.setter);
            }
            qjs::JS_FreeAtom(raw, self.atom);
        }
    }
}

/// Global `name`'s own property, without calling its getter.
fn own_property<'a, 'js>(cx: &'a Ctx<'js>, name: &'static str) -> Result<OwnProperty<'a, 'js>> {
    let raw = cx.as_raw().as_ptr();
    let name = std::ffi::CString::new(name).expect("no NUL in a global's name");
    // SAFETY: a live context; the global and the descriptor's values are
    // owned here (freed by `Drop`).
    unsafe {
        let global = qjs::JS_GetGlobalObject(raw);
        let atom = qjs::JS_NewAtom(raw, name.as_ptr());
        if atom == qjs::JS_ATOM_NULL {
            qjs::JS_FreeValue(raw, global);
            return Err(Error::Exception);
        }
        let mut descriptor = std::mem::zeroed::<qjs::JSPropertyDescriptor>();
        let found = qjs::JS_GetOwnProperty(raw, &mut descriptor, global, atom);
        qjs::JS_FreeValue(raw, global);
        if found < 0 {
            qjs::JS_FreeAtom(raw, atom);
            return Err(Error::Exception);
        }
        Ok(OwnProperty {
            cx,
            atom,
            descriptor: (found == 1).then_some(descriptor),
        })
    }
}

impl OwnProperty<'_, '_> {
    /// Puts the property back as it was (deleting it when there was none).
    fn restore(self) -> Result<()> {
        let raw = self.cx.as_raw().as_ptr();
        // SAFETY: a live context; `Drop` frees the descriptor's values and the
        // atom after `JS_DefineProperty` took its own references.
        unsafe {
            let global = qjs::JS_GetGlobalObject(raw);
            let result = match self.descriptor {
                Some(d) => {
                    let has = (qjs::JS_PROP_HAS_CONFIGURABLE | qjs::JS_PROP_HAS_ENUMERABLE) as i32;
                    let kind = if d.flags & qjs::JS_PROP_GETSET as i32 != 0 {
                        (qjs::JS_PROP_HAS_GET | qjs::JS_PROP_HAS_SET) as i32
                    } else {
                        (qjs::JS_PROP_HAS_VALUE | qjs::JS_PROP_HAS_WRITABLE) as i32
                    };
                    let flags = d.flags
                        & (qjs::JS_PROP_CONFIGURABLE
                            | qjs::JS_PROP_ENUMERABLE
                            | qjs::JS_PROP_WRITABLE) as i32;
                    qjs::JS_DefineProperty(
                        raw,
                        global,
                        self.atom,
                        d.value,
                        d.getter,
                        d.setter,
                        flags | has | kind,
                    )
                }
                None => qjs::JS_DeleteProperty(raw, global, self.atom, 0),
            };
            qjs::JS_FreeValue(raw, global);
            if result < 0 {
                Err(Error::Exception)
            } else {
                Ok(())
            }
        }
    }
}

/// The global `process` (`standard/process.rs`).
fn init_process(cx: &Ctx<'_>) -> Result<()> {
    install_lazy(cx, "process", process::install)
}

/// `crypto` and its classes.
#[cfg(feature = "crypto")]
fn init_crypto(cx: &Ctx<'_>) -> Result<()> {
    install_lazy(cx, "crypto", |cx| {
        quickjs_jit_stdlib::crypto::init(cx)?;
        bounds::guard_crypto(cx)
    })
}

#[cfg(test)]
mod tests {
    use crate::{Host, HostOptions};

    fn hardened() -> Host {
        Host::with_options(HostOptions {
            harden: true,
            ..HostOptions::default()
        })
        .unwrap()
    }

    #[test]
    fn standard_globals_are_made_on_first_use() {
        let host = hardened();
        assert!(
            host.eval_script(
                "lazy",
                r#"const lazy = name => typeof Object.getOwnPropertyDescriptor(globalThis, name).get === 'function';
                const names = ['process', 'crypto', 'Crypto', 'SubtleCrypto', 'CryptoKey'];
                const web = [URL, Blob, File, TextEncoder, EventTarget, ReadableStream, AbortController];
                const before = names.every(lazy) && !('__nshWebSocketConnect' in globalThis);
                const buffer = Buffer.from('hi').toString('base64') === 'aGk=';
                const proc = typeof process.nextTick === 'function' && !lazy('process') && lazy('crypto');
                const crypto = globalThis.crypto.randomBytes(4).length === 4
                    && CryptoKey === globalThis.CryptoKey && !lazy('CryptoKey');
                const socket = typeof WebSocket === 'function' && WebSocket.OPEN === 1
                    && Object.getPrototypeOf(WebSocket.prototype) === EventTarget.prototype;
                const same = [URL, Blob, File, TextEncoder, EventTarget, ReadableStream, AbortController]
                    .every((value, i) => value === web[i]);
                before && buffer && proc && crypto && socket && same
                    && !Object.getOwnPropertyNames(globalThis).some(n => n.startsWith('__nsh') && n !== '__nsh_import')"#
            )
            .unwrap()
        );
    }

    /// As the web globals: `lazy_globals_work_on_a_closed_global_object`.
    #[test]
    fn standard_globals_work_on_a_closed_global_object() {
        for harden in [false, true] {
            for lock in ["freeze", "seal", "preventExtensions"] {
                let host = Host::with_options(HostOptions {
                    harden,
                    ..HostOptions::default()
                })
                .unwrap();
                host.eval_source(&format!(
                    r#"
                    Object.{lock}(globalThis);
                    const check = (ok, what) => {{ if (!ok) throw Error(what); }};
                    check(typeof process.nextTick === 'function' && process === process, 'process');
                    check(typeof CryptoKey === 'function' && CryptoKey === CryptoKey, 'CryptoKey');
                    check(crypto.randomUUID().length === 36 && crypto === crypto, 'crypto');
                    check(crypto instanceof Crypto && crypto.subtle instanceof SubtleCrypto, 'classes');
                    const module = await import('crypto');
                    check(module.randomBytes(4).length === 4, 'crypto module');
                    let error;
                    try {{ globalThis.crypto = 'mine'; }} catch (e) {{ error = e; }}
                    if (Object.isSealed(globalThis)) {{
                        check(error instanceof TypeError && crypto !== 'mine', 'refused');
                    }} else {{
                        check(!error && crypto === 'mine', 'assigned');
                    }}
                    "#
                ))
                .unwrap_or_else(|e| panic!("harden: {harden}, {lock}: {e:?}"));
            }
        }
    }

    /// As the web globals:
    /// `an_apps_own_property_for_a_lazy_global_survives_the_first_read`.
    #[test]
    fn an_apps_own_property_survives_its_groups_installation() {
        for harden in [false, true] {
            for close in ["", "Object.preventExtensions(globalThis);"] {
                for first in [
                    "CryptoKey",
                    "check((await import('crypto')).webcrypto === nsh(), 'module')",
                ] {
                    let host = Host::with_options(HostOptions {
                        harden,
                        ..HostOptions::default()
                    })
                    .unwrap();
                    host.eval_source(&format!(
                        r#"
                        const check = (ok, what) => {{ if (!ok) throw Error(what); }};
                        const define = (name, property) => Object.defineProperty(globalThis, name, property);
                        const own = (name) => Object.getOwnPropertyDescriptor(globalThis, name);
                        const nsh = own('crypto').get;
                        const crypto = () => 'mine';
                        define('crypto', {{ get: crypto, set: undefined }});
                        define('Crypto', {{ value: 'mine', enumerable: false }});
                        const {{ get }} = own('process');
                        define('process', {{ get: () => get.call(globalThis) }});
                        const wrapper = own('process').get;
                        {close}
                        {first};
                        check(typeof CryptoKey === 'function' && 'value' in own('CryptoKey'), 'CryptoKey');
                        check(own('crypto').get === crypto && own('crypto').set === undefined, 'crypto');
                        check(globalThis.crypto === 'mine', 'crypto value');
                        check(Crypto === 'mine' && !own('Crypto').enumerable, 'Crypto');
                        check(nsh().randomUUID().length === 36, "NSH's crypto");
                        check(typeof process.nextTick === 'function' && process === process, 'process');
                        check(own('process').get === wrapper, 'process accessor');
                        "#
                    ))
                    .unwrap_or_else(|e| panic!("harden: {harden}, {close} {first}: {e:?}"));
                }
            }
        }
    }

    /// The `crypto` module is NSH's also when the app assigned the global.
    #[test]
    fn the_crypto_module_loads_after_the_global_was_assigned() {
        hardened()
            .eval_source(
                r#"
                const nsh = crypto;
                globalThis.crypto = 'mine';
                const module = await import('crypto');
                if (module.webcrypto !== nsh || module.randomBytes(4).length !== 4) throw Error('module');
                if (crypto !== 'mine') throw Error('global');
                "#,
            )
            .unwrap();
    }

    #[test]
    fn a_deleted_standard_global_stays_deleted() {
        hardened()
            .eval_source(
                r#"
                delete globalThis.crypto;
                if (typeof CryptoKey !== 'function') throw Error('CryptoKey');
                if ('crypto' in globalThis) throw Error('back');
                "#,
            )
            .unwrap();
    }

    #[test]
    fn standard_globals_can_be_assigned_and_their_modules_load() {
        let host = hardened();
        host.eval_source(
            r#"
            import { randomUUID } from 'crypto';
            import standardProcess from 'process';
            globalThis.crypto = 'mine';
            if (globalThis.crypto !== 'mine' || typeof CryptoKey !== 'function') throw Error('assigned');
            if (randomUUID().length !== 36) throw Error('crypto module');
            if (standardProcess.platform !== process.platform) throw Error('process module');
            "#,
        )
        .unwrap();
    }
}
