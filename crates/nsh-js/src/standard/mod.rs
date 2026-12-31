//! Standard modules share NSH's VM, event loop and native permission boundary.
//!
//! Portable LLRT modules run in the same QuickJS VM on every platform.
//! Browser I/O uses host Web APIs; pure standard modules stay upstream-owned.
#[cfg(feature = "crypto")]
use rquickjs::module::{Declarations, Exports, ModuleDef};
use rquickjs::{Ctx, Error, Module, Result, qjs};

use crate::web::{self, js, web};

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

pub(crate) const NAMES: &[&str] = nsh_core::js::STANDARD_MODULES;

/// Only canonical reference specifiers are accepted; aliases stay denied.
pub(crate) fn normalize(name: &str) -> Option<&str> {
    NAMES.iter().copied().find(|candidate| *candidate == name)
}

/// What the names of the modules NSH wraps start with ([`wrapped`]).
const WRAPPED: &str = "nsh:wrapped/";

/// Whether resolved name `name` is a module NSH wraps. Apps import the
/// wrapper: the module inside has none of its limits, and stays in the
/// context's module list once the wrapper has loaded it.
pub(crate) fn is_wrapped(name: &str) -> bool {
    name.starts_with(WRAPPED)
}

/// Evaluates the module `D` under `name`, which the resolver refuses
/// ([`is_wrapped`]): its default export.
#[cfg(any(feature = "zlib", feature = "crypto", target_arch = "wasm32", test))]
fn wrapped<'js, D: rquickjs::module::ModuleDef>(
    cx: &Ctx<'js>,
    name: &str,
) -> Result<rquickjs::Object<'js>> {
    debug_assert!(is_wrapped(name));
    let (module, done) = Module::declare_def::<D, _>(cx.clone(), name)?.eval()?;
    done.finish::<()>()?;
    module.namespace()?.get("default")
}

pub(crate) fn load<'js>(cx: &Ctx<'js>, name: &str) -> Result<Module<'js>> {
    // LLRT's crypto module expects the classes its global defines.
    // Compiling to bytecode declares modules in a context without NSH's
    // state, and runs none.
    #[cfg(all(feature = "crypto", not(feature = "link-gates")))]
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
        #[cfg(all(feature = "crypto", not(feature = "link-gates")))]
        "crypto" => declare!(CryptoModule),
        #[cfg(all(feature = "crypto", feature = "link-gates"))]
        "crypto" => gates::load_crypto(cx.clone(), name),
        #[cfg(not(target_arch = "wasm32"))]
        "path" => declare!(quickjs_jit_stdlib::path::PathModule),
        #[cfg(target_arch = "wasm32")]
        "path" => declare!(path::PathModule),
        "url" => declare!(url::UrlModule),
        #[cfg(all(feature = "zlib", not(feature = "link-gates")))]
        "zlib" => declare!(zlib::ZlibModule),
        #[cfg(all(feature = "zlib", feature = "link-gates"))]
        "zlib" => gates::load_zlib(cx.clone(), name),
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
#[cfg(all(feature = "crypto", not(feature = "link-gates")))]
const LAZY: &[(&[&str], Init)] = &[
    (&["process"], init_process),
    (nsh_core::js::CRYPTO_GLOBALS, init_crypto),
];
/// [`LAZY`] of a link-gated runtime: dispatches `crypto` through [`gates`]
/// so unlinking `nsh_std_crypto` drops all Web Crypto code.
#[cfg(all(feature = "crypto", feature = "link-gates"))]
const LAZY: &[(&[&str], Init)] = &[
    (&["process"], init_process),
    (nsh_core::js::CRYPTO_GLOBALS, gates::init_crypto),
];
/// [`LAZY`] of a runtime without `crypto` (feature `crypto`).
#[cfg(not(feature = "crypto"))]
const LAZY: &[(&[&str], Init)] = &[(&["process"], init_process)];

/// The index of `process` in [`lazy_names`].
const PROCESS: usize = 0;

/// How many names [`LAZY`] has.
pub(crate) const LAZY_COUNT: usize = {
    let (mut count, mut group) = (0, 0);
    while group < LAZY.len() {
        count += LAZY[group].0.len();
        group += 1;
    }
    count
};

/// Installs `Buffer` and the lazy standard globals. `Buffer`
/// is made now (about 30 µs): LLRT defines its methods by assignment, and
/// over `%TypedArray%.prototype` members assignments throw once hardening
/// has frozen that prototype, so it must exist before
/// [`crate::sandbox::harden`].
pub(crate) fn install<'js>(cx: &Ctx<'js>) -> Result<()> {
    init_buffer(cx)?;
    #[cfg(all(feature = "crypto", feature = "link-gates"))]
    let names = lazy_names()
        .take(if gates::has_crypto() { LAZY_COUNT } else { 1 })
        .map(|(name, _)| name.as_bytes());
    #[cfg(not(all(feature = "crypto", feature = "link-gates")))]
    let names = lazy_names().map(|(name, _)| name.as_bytes());
    web::define_lazy(cx.as_raw().as_ptr(), web::STANDARD, names, true)
        .map_err(|js::Throw| Error::Exception)
}

/// The names of [`LAZY`], each with its group's installation.
fn lazy_names() -> impl Iterator<Item = (&'static str, Init)> {
    LAZY.iter()
        .flat_map(|&(names, init)| names.iter().map(move |&name| (name, init)))
}

/// The accessor of the lazy global at `index` of [`lazy_names`], read or
/// `assigned`: installs its group, then gives the value installed, not what
/// the global object now has, which may still be this accessor.
pub(crate) fn lazy(raw: js::Ctx, index: usize, assigned: Option<js::V>) -> js::R<js::V> {
    // SAFETY: a live context.
    let cx = unsafe { Ctx::from_raw(std::ptr::NonNull::new_unchecked(raw)) };
    let Some((name, init)) = lazy_names().nth(index) else {
        return Ok(js::V::undefined());
    };
    init(&cx).map_err(|e| match e {
        Error::Exception => js::Throw,
        e => js::type_error(raw, &e.to_string()),
    })?;
    let installed = &mut web(raw).standard_globals[index];
    match assigned {
        None => return Ok(installed.clone_ref()),
        // The installation's own assignment.
        Some(value) if installed.is_undefined() => *installed = value,
        Some(value) => js::assign_global(raw, name, value, true)?,
    }
    Ok(js::V::undefined())
}

/// Installs group `group` of [`LAZY`] with `install`, unless it was already.
/// Plain properties replace the accessors first, which the installation
/// assigns without a call; where they cannot (the app froze or sealed
/// `globalThis`), the accessors stay to be assigned. What the app made of a
/// name (its own property, or none) makes room for the installation, then is
/// put back. One that is not configurable cannot: the installation's
/// assignment throws, at every use.
fn install_lazy(
    cx: &Ctx<'_>,
    group: usize,
    install: impl FnOnce(&Ctx<'_>) -> Result<()>,
) -> Result<()> {
    let raw = cx.as_raw().as_ptr();
    let groups = &crate::dom::shared(raw).lazy_globals;
    let bit = 1 << group;
    if groups.get() & bit != 0 {
        return Ok(());
    }
    groups.set(groups.get() | bit);
    let names = LAZY[group].0;
    let first: usize = LAZY[..group].iter().map(|(names, _)| names.len()).sum();
    let global = js::global(raw);
    let mut were = [const { None }; LAZY_COUNT];
    let make = || {
        for ((&name, was), index) in names.iter().zip(&mut were).zip(first..) {
            let property = own_property(cx, name)?;
            let now = property.descriptor.as_ref();
            let lazy = now.is_some_and(|now| web::is_lazy(raw, now, web::STANDARD + index));
            let (property, _) = was.insert((property, lazy));
            if lazy {
                // A plain property the installation assigns without a call.
                // `process` is not assigned, so its accessor waits for the
                // value.
                // SAFETY: a live object and atom.
                if index != PROCESS
                    && unsafe { define_plain(raw, global.raw(), property.atom, js::V::undefined()) }
                        < 0
                {
                    return Err(Error::Exception);
                }
                continue;
            }
            // SAFETY: a live object, no proxy, and a live atom.
            let r = unsafe {
                if qjs::JS_IsExtensible(raw, global.raw()) > 0 {
                    qjs::JS_DeleteProperty(raw, global.raw(), property.atom, 0)
                } else {
                    // It could not be put back once deleted.
                    define_plain(raw, global.raw(), property.atom, js::V::undefined())
                }
            };
            if r < 0 {
                return Err(Error::Exception);
            }
        }
        install(cx)?;
        for ((property, lazy), index) in were.iter().flatten().zip(first..) {
            let installed = &mut web(raw).standard_globals[index];
            if *lazy && !installed.is_undefined() {
                let value = installed.clone_ref();
                // SAFETY: a live object and atom.
                if unsafe { define_plain(raw, global.raw(), property.atom, value) } < 0 {
                    return Err(Error::Exception);
                }
            } else if installed.is_undefined() {
                let value = js::get_atom(raw, global.raw(), property.atom)
                    .map_err(|js::Throw| Error::Exception)?;
                web(raw).standard_globals[index] = value;
            }
        }
        Ok(())
    };
    let made = make();
    let failed = made.is_err();
    if failed {
        // The next use tries again, and reports the error too.
        groups.set(groups.get() & !bit);
        web(raw).standard_globals[first..first + names.len()].fill_with(js::V::undefined);
    }
    // What the app made of them; after an error, the accessors too.
    were.iter()
        .flatten()
        .filter(|(_, lazy)| failed || !lazy)
        .map(|(property, _)| property.restore())
        .fold(made, Result::and)
}

/// Defines `atom` of `object` as an installed global: a data property the app
/// can change. Negative when it throws; one that is closed refuses silently.
///
/// # Safety
/// A live object and atom.
unsafe fn define_plain(
    cx: js::Ctx,
    object: qjs::JSValue,
    atom: qjs::JSAtom,
    value: js::V,
) -> std::ffi::c_int {
    let flags = qjs::JS_PROP_WRITABLE | qjs::JS_PROP_CONFIGURABLE | qjs::JS_PROP_ENUMERABLE;
    // SAFETY: the caller's; the property takes the value.
    unsafe { qjs::JS_DefinePropertyValue(cx, object, atom, value.take(), flags as _) }
}

/// The `crypto` module. LLRT's exports the global `crypto`, which may be the
/// app's: it is NSH's while the module evaluates. (The app's stays where
/// `globalThis` is frozen or sealed.)
#[cfg(feature = "crypto")]
struct CryptoModule;

#[cfg(feature = "crypto")]
impl ModuleDef for CryptoModule {
    fn declare(declare: &Declarations) -> Result<()> {
        bounds::CryptoModule::declare(declare)
    }

    fn evaluate<'js>(cx: &Ctx<'js>, exports: &Exports<'js>) -> Result<()> {
        let raw = cx.as_raw().as_ptr();
        let apps = own_property(cx, "crypto")?;
        let index = lazy_names().position(|(name, _)| name == "crypto");
        let value = web(raw).standard_globals[index.expect("a lazy global")].clone_ref();
        // SAFETY: compares live values of a live context.
        let own = apps
            .descriptor
            .as_ref()
            .is_some_and(|now| unsafe { qjs::JS_IsStrictEqual(raw, now.value, value.raw()) });
        if own || value.is_undefined() {
            // Nothing of the app's to make room in.
            return bounds::CryptoModule::evaluate(cx, exports);
        }
        js::define(raw, js::global(raw).raw(), "crypto", value, true)
            .map_err(|js::Throw| Error::Exception)?;
        let evaluated = bounds::CryptoModule::evaluate(cx, exports);
        apps.restore()?;
        evaluated
    }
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
    // SAFETY: a live context; the global and the descriptor's values are
    // owned here (freed by `Drop`).
    unsafe {
        let global = qjs::JS_GetGlobalObject(raw);
        let atom = qjs::JS_NewAtomLen(raw, name.as_ptr().cast(), name.len() as _);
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
    fn restore(&self) -> Result<()> {
        let raw = self.cx.as_raw().as_ptr();
        // SAFETY: a live context; `Drop` frees the descriptor's values and the
        // atom after `JS_DefineProperty` took its own references.
        unsafe {
            let global = qjs::JS_GetGlobalObject(raw);
            let result = match &self.descriptor {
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
    install_lazy(cx, 0, process::install)
}

/// `crypto` and its classes.
#[cfg(feature = "crypto")]
fn init_crypto(cx: &Ctx<'_>) -> Result<()> {
    install_lazy(cx, 1, |cx| {
        quickjs_jit_stdlib::crypto::init(cx)?;
        bounds::guard_crypto(cx)
    })
}

/// Link-time registration hooks for Link Kit release runners (`link-gates`).
///
/// Each optional standard module (`zlib`, `crypto`) is registered at startup
/// through an external linker-aliased gate (`nsh_std_zlib`, `nsh_std_crypto`).
/// When `runner_link` redirects an unused gate to `nsh_std_none`, fat LTO plus
/// linker dead-stripping drops the module's entire crate cone without
/// recompiling from source.
#[cfg(feature = "link-gates")]
pub mod gates {
    use std::sync::OnceLock;

    use rquickjs::{Ctx, Error, Module, Result, qjs};

    /// Function that declares a standard JS module in `cx`.
    pub type LoadFn = for<'js> fn(Ctx<'js>, &str) -> Result<Module<'js>>;
    /// Function that installs a standard global group in `cx`.
    pub type InitFn = fn(&Ctx<'_>) -> Result<()>;

    /// The optional standard modules enabled by this runner's Link Kit gates.
    #[derive(Default)]
    pub struct StdModules {
        /// Loader for `zlib` (`nsh_std_zlib`).
        pub zlib: Option<LoadFn>,
        /// Loader for `crypto` (`nsh_std_crypto`).
        pub crypto_load: Option<LoadFn>,
        /// Lazy global installer for `crypto` (`nsh_std_crypto`).
        pub crypto_init: Option<InitFn>,
    }

    static MODULES: OnceLock<StdModules> = OnceLock::new();

    /// Installs the linked standard modules before any JS host starts.
    pub fn install(modules: StdModules) {
        let _ = MODULES.set(modules);
    }

    /// Registers `zlib` in `modules` (called from `nsh_have_std_zlib`).
    #[cfg(feature = "zlib")]
    pub fn enable_zlib(modules: &mut StdModules) {
        // `black_box` prevents LTO from devirtualizing the call site in
        // `load_zlib` when `nsh_have_std_zlib` is kept in the base build.
        modules.zlib = Some(std::hint::black_box(load_zlib_real as LoadFn));
    }

    /// Registers `crypto` in `modules` (called from `nsh_have_std_crypto`).
    #[cfg(feature = "crypto")]
    pub fn enable_crypto(modules: &mut StdModules) {
        modules.crypto_load = Some(std::hint::black_box(load_crypto_real as LoadFn));
        modules.crypto_init = Some(std::hint::black_box(super::init_crypto as InitFn));
    }

    nsh_core::__if_websocket!({
        /// Enables the native global `WebSocket` transport (called from
        /// `nsh_have_feature_websocket`).
        pub fn enable_websocket() {
            super::websocket::enable_native();
        }
    } else {});

    type LibraryCall = unsafe extern "C" fn(
        *mut qjs::JSContext,
        qjs::JSValue,
        std::ffi::c_int,
        *mut qjs::JSValue,
        std::ffi::c_int,
        *mut std::ffi::c_void,
    ) -> qjs::JSValue;

    static LIBRARY_CALL: OnceLock<LibraryCall> = OnceLock::new();

    /// Enables the functions of prebuilt nshm (called from
    /// `nsh_have_feature_prebuilt`).
    pub fn enable_prebuilt() {
        let call: LibraryCall = crate::components::call_library;
        let _ = LIBRARY_CALL.set(std::hint::black_box(call));
    }

    /// What JS calls such a function by.
    pub(crate) fn library_call() -> qjs::JSCClosure {
        let call = LIBRARY_CALL.get().copied();
        debug_assert!(call.is_some(), "the gate that makes a prebuilt nshm's set");
        call
    }

    #[cfg(feature = "zlib")]
    fn load_zlib_real<'js>(cx: Ctx<'js>, name: &str) -> Result<Module<'js>> {
        Module::declare_def::<super::zlib::ZlibModule, _>(cx, name)
    }

    #[cfg(feature = "crypto")]
    fn load_crypto_real<'js>(cx: Ctx<'js>, name: &str) -> Result<Module<'js>> {
        if !crate::state::state(cx.as_raw().as_ptr()).is_null() {
            super::init_crypto(&cx)?;
        }
        Module::declare_def::<super::CryptoModule, _>(cx, name)
    }

    #[cfg(feature = "zlib")]
    pub(super) fn load_zlib<'js>(cx: Ctx<'js>, name: &str) -> Result<Module<'js>> {
        match MODULES.get().and_then(|m| m.zlib) {
            Some(f) => f(cx, name),
            None => Err(Error::new_loading(name)),
        }
    }

    #[cfg(feature = "crypto")]
    pub(super) fn load_crypto<'js>(cx: Ctx<'js>, name: &str) -> Result<Module<'js>> {
        match MODULES.get().and_then(|m| m.crypto_load) {
            Some(f) => f(cx, name),
            None => Err(Error::new_loading(name)),
        }
    }

    #[cfg(feature = "crypto")]
    pub(super) fn init_crypto(cx: &Ctx<'_>) -> Result<()> {
        match MODULES.get().and_then(|m| m.crypto_init) {
            Some(f) => f(cx),
            None => Ok(()),
        }
    }

    #[cfg(feature = "crypto")]
    pub(super) fn has_crypto() -> bool {
        MODULES.get().is_some_and(|m| m.crypto_init.is_some())
    }

    pub(crate) fn linked_parts() -> Vec<&'static str> {
        let mut out = Vec::new();
        if let Some(m) = MODULES.get() {
            if m.zlib.is_some() {
                out.push("zlib");
            }
            if m.crypto_load.is_some() {
                out.push("crypto");
            }
        }
        out
    }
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

    /// The modules NSH wraps have no limits of their own: apps cannot import
    /// them, under any spelling, once the wrapper has loaded them.
    #[cfg(all(feature = "zlib", feature = "crypto"))]
    #[test]
    fn wrapped_modules_are_out_of_reach() {
        for options in [HostOptions::default, || HostOptions {
            harden: true,
            ..HostOptions::default()
        }] {
            let host = Host::with_options(options()).unwrap();
            host.eval_source(
                r#"
                import 'zlib';
                import 'crypto';
                globalThis.reached = [];
                globalThis.refused = 0;
                for (const name of ['nsh:wrapped/zlib', 'nsh:wrapped/crypto']) {
                  for (const spelling of [name, './' + name, '././' + name, name + '\0x']) {
                    import(spelling).then(() => reached.push(spelling), () => refused++);
                  }
                }
                "#,
            )
            .unwrap();
            host.run_jobs();
            assert!(
                host.eval_script(
                    "reached",
                    "if (reached.length || refused !== 8) throw Error(`${refused}: ${reached}`); true"
                )
                .unwrap()
            );
        }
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

    /// The app's getter over NSH's, with no setter, in a frozen `globalThis`.
    #[test]
    fn a_frozen_getter_over_process_gives_it() {
        for harden in [false, true] {
            let host = Host::with_options(HostOptions {
                harden,
                ..HostOptions::default()
            })
            .unwrap();
            host.eval_source(
                r#"
                const { get } = Object.getOwnPropertyDescriptor(globalThis, 'process');
                Object.defineProperty(globalThis, 'process', { get: () => get.call(globalThis), set: undefined });
                Object.freeze(globalThis);
                if (typeof process.nextTick !== 'function' || process !== process) throw Error('process');
                "#,
            )
            .unwrap();
        }
    }

    /// What the app closed for good refuses the installation: every use says
    /// so, where a later one gave undefined.
    #[test]
    fn a_refused_installation_throws_at_every_use() {
        for harden in [false, true] {
            for (setup, uses) in [
                (
                    "Object.defineProperty(globalThis, 'Crypto', { value: 'mine' });
                     Object.freeze(globalThis);",
                    ["CryptoKey", "crypto"],
                ),
                (
                    "Object.defineProperty(globalThis, 'Crypto', { value: 'mine', configurable: false });",
                    ["CryptoKey", "crypto"],
                ),
                (
                    "delete globalThis.Crypto;
                     Object.preventExtensions(globalThis);",
                    ["crypto.randomUUID()", "SubtleCrypto"],
                ),
            ] {
                let host = Host::with_options(HostOptions {
                    harden,
                    ..HostOptions::default()
                })
                .unwrap();
                host.eval_source(setup).unwrap();
                for expression in [uses[0], uses[1], uses[0]] {
                    host.eval_source(&format!(
                        "let error; try {{ {expression} }} catch (e) {{ error = e; }}
                         if (!(error instanceof TypeError)) throw Error(String(error));"
                    ))
                    .unwrap_or_else(|e| panic!("harden: {harden}, {setup} {expression}: {e:?}"));
                }
                // The rest of the VM is as before.
                host.eval_source(
                    "if (new URL('https://nsh.dev').host !== 'nsh.dev') throw Error();",
                )
                .unwrap();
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
