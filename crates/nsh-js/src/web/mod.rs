//! The web platform APIs of TS apps, natively: events and abort signals,
//! URLs, text encoding, blobs and form data, streams, and `fetch` with its
//! `Headers`, `Request` and `Response`; and ECMAScript's `Intl`, which
//! QuickJS lacks (`format/`). They are JS globals only: Rust code uses
//! crates of its choice.
//!
//! Every object of these classes is one QuickJS class (functions made in
//! Rust, [`js::closure`], another, callable one) whose opaque is the Rust
//! data of its interface ([`Object`]) in a `RefCell`: code borrows it
//! briefly and never across a call into JS, so a re-entrant call throws
//! instead of aliasing. Constructors honor `new.target`, so the classes can
//! be subclassed (`class Channel extends EventTarget`). The classes are
//! made when an app first reads one of the globals. The objects of Rust's
//! `#[class]` classes (`classes.rs`) are of the same QuickJS class.

pub(crate) mod js;

pub(crate) mod blob;
mod encoding;
mod event;
mod fetch;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod file_bytes;
mod format;
mod iterator;
mod streams;
mod url;
mod websocket;

use std::{
    any::Any,
    cell::{RefCell, RefMut},
    ffi::{CStr, c_int, c_void},
    ptr,
};

use js::{Args, Closure, Ctx, Native, R, Raw, Throw, Trace, UNDEFINED, V};
use rquickjs::qjs;
pub(crate) use streams::readable::chunk_puller;

/// The Rust data of an object of a web class.
pub(crate) trait Object: Trace + Any {
    /// The `EventTarget` part (for `EventTarget`'s methods on subclasses).
    fn target(&mut self) -> Option<&mut event::Target> {
        None
    }

    /// The `Blob` part (`File`s).
    fn blob(&mut self) -> Option<&mut blob::Blob> {
        None
    }

    /// The body (`Request`, `Response`).
    fn body(&mut self) -> Option<&mut fetch::Body> {
        None
    }
}

/// The classes, in registration order (parents first).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub(crate) enum Class {
    EventTarget,
    Event,
    CustomEvent,
    AbortSignal,
    AbortController,
    Iterator,
    UrlSearchParams,
    Url,
    TextEncoder,
    TextDecoder,
    Blob,
    File,
    FormData,
    ByteLengthQueuingStrategy,
    CountQueuingStrategy,
    ReadableStream,
    ReadableStreamDefaultReader,
    ReadableStreamBYOBReader,
    ReadableStreamDefaultController,
    ReadableByteStreamController,
    ReadableStreamBYOBRequest,
    ReadableStreamAsyncIterator,
    Internal,
    WritableStream,
    WritableStreamDefaultWriter,
    WritableStreamDefaultController,
    TransformStream,
    TransformStreamDefaultController,
    TextEncoderStream,
    TextDecoderStream,
    Headers,
    Request,
    Response,
    WebSocket,
    NumberFormat,
    DateTimeFormat,
    ListFormat,
    RelativeTimeFormat,
    Collator,
}

const CLASS_COUNT: usize = Class::Collator as usize + 1;

/// A method key: a name or a well-known symbol.
pub(crate) enum Key {
    Name(&'static CStr),
    Iterator,
    AsyncIterator,
}

/// A class: its constructor, prototype members and static members.
pub(crate) struct Spec {
    pub(crate) class: Class,
    pub(crate) name: &'static CStr,
    pub(crate) parent: Option<Class>,
    /// `None`: an illegal constructor (objects are made internally).
    pub(crate) constructor: Option<(Native, c_int)>,
    pub(crate) methods: &'static [(Key, Native, c_int)],
    /// Accessors: getter and optional setter.
    pub(crate) accessors: &'static [(&'static CStr, Native, Option<Native>)],
    pub(crate) statics: &'static [(&'static CStr, Native, c_int)],
    /// Constants on the constructor and the prototype.
    pub(crate) constants: &'static [(&'static CStr, f64)],
    /// Defined on the global object.
    pub(crate) global: bool,
    /// Its TypeScript declaration (`globals.d.ts`).
    pub(crate) ts: ClassTs,
}

/// The TypeScript declaration of a global class: `declare class
/// <name><head> { <members> }`, with its constants (`readonly NONE:
/// number`) added from the spec. A test checks that the members are the
/// spec's.
pub(crate) struct ClassTs {
    /// Documentation (plain text).
    pub(crate) doc: &'static str,
    /// What follows the name: type parameters and heritage (`<R = any>`,
    /// ` extends EventTarget`).
    pub(crate) head: &'static str,
    /// The members' declarations, one per line as in a class body.
    pub(crate) members: &'static str,
}

impl ClassTs {
    /// Not declared: a class apps never name (`Iterator`'s prototype, the
    /// streams' internals).
    pub(crate) const NONE: ClassTs = ClassTs {
        doc: "",
        head: "",
        members: "",
    };

    /// This declaration, or [`ClassTs::NONE`] in builds without
    /// declarations (`nsh_core::element::DECLARATIONS`): the text is then not in
    /// the binary.
    pub(crate) const fn declared(self) -> ClassTs {
        if nsh_core::element::DECLARATIONS {
            self
        } else {
            ClassTs::NONE
        }
    }
}

fn specs() -> impl Iterator<Item = &'static Spec> {
    [
        event::SPECS,
        iterator::SPECS,
        url::SPECS,
        encoding::SPECS,
        blob::SPECS,
        fetch::SPECS,
        websocket::SPECS,
        format::SPECS,
    ]
    .into_iter()
    .flatten()
    .chain(streams::specs())
}

/// A global function (not a class) and its declaration.
pub(crate) struct Function {
    pub(crate) name: &'static CStr,
    pub(crate) native: Native,
    pub(crate) length: c_int,
    /// Documentation (plain text).
    pub(crate) doc: &'static str,
    /// What follows the name in its declaration.
    pub(crate) signature: &'static str,
}

/// Registers the language data the app ships (`nsh:rt`'s `i18n`: nsh.json
/// `locales`), by language (`"de"`): what `Intl` formats those languages
/// with. English is built in.
pub(crate) fn add_languages(
    cx: *mut qjs::JSContext,
    languages: serde_json::Map<String, serde_json::Value>,
) {
    format::add_languages(cx, languages);
}

/// Registers the named time zones the app ships (`nsh:rt`'s `i18n`:
/// nsh.json `timeZones`): what `Intl.DateTimeFormat`'s `timeZone` takes
/// besides the device's zone, UTC and offsets.
pub(crate) fn add_zones(cx: *mut qjs::JSContext, zones: Vec<serde_json::Value>) {
    format::add_zones(cx, zones);
}

/// Global functions (not classes).
pub(crate) fn functions() -> impl Iterator<Item = &'static Function> {
    fetch::FUNCTIONS.iter()
}

/// The global classes, as declared.
pub(crate) fn declared_specs() -> impl Iterator<Item = &'static Spec> {
    specs().filter(|s| s.global)
}

/// The classes apps never name.
#[cfg(test)]
pub(crate) fn internal_specs() -> impl Iterator<Item = &'static Spec> {
    specs().filter(|s| !s.global)
}

/// The TypeScript types the classes use (`BodyInit`, `EventInit`, ...).
pub(crate) const TYPES: &[&str] = &[
    encoding::TYPES,
    event::TYPES,
    blob::TYPES,
    streams::TYPES,
    streams::readable::TYPES,
    streams::writable::TYPES,
    streams::transform::TYPES,
    fetch::TYPES,
    websocket::TYPES,
];

/// The per-context state: the classes and the prototypes.
#[derive(Default)]
pub(crate) struct Web {
    object_class: qjs::JSClassID,
    closure_class: qjs::JSClassID,
    built: bool,
    /// By [`Class`]: prototype and constructor.
    protos: Vec<V>,
    ctors: Vec<V>,
    /// The functions of the globals' lazy accessors ([`define_lazy`]).
    lazy_class: qjs::JSClassID,
    /// The globals that are not classes, in [`global_names`]' order, once a
    /// global was read.
    functions: Vec<V>,
    /// The lazy standard globals' values (`crate::standard`), once their
    /// group is installed.
    pub(crate) standard_globals: [V; crate::standard::LAZY_COUNT],
    /// The intrinsic `Promise.prototype.then`.
    then: V,
    /// The intrinsic `%IteratorPrototype%`.
    iterator_proto: V,
    /// The intrinsic getters `js::view` reads a DataView with.
    data_view: Vec<V>,
    /// The intrinsic `WeakRef` constructor.
    weak_ref: V,
    /// The intrinsic `WeakRef.prototype.deref`.
    weak_ref_deref: V,
    pub(crate) blob_urls: blob::BlobUrls,
    /// Functions that are one per context (the strategies' `size`).
    cached: Vec<V>,
    /// The requests in flight.
    pub(crate) fetches: rustc_hash::FxHashMap<crate::net::RequestId, fetch::Inflight>,
    pub(crate) next_fetch: crate::net::RequestId,
    /// The class of large files' bytes ([`file_bytes`]) and its prototype,
    /// once there was one.
    #[cfg(not(target_arch = "wasm32"))]
    file_class: qjs::JSClassID,
    #[cfg(not(target_arch = "wasm32"))]
    file_proto: V,
    /// What relative request URLs resolve against ([`crate::HostOptions`]
    /// `base_url`).
    pub(crate) base_url: Option<::url::Url>,
    /// The intrinsic `Date`, under a manual clock (`crate::clock`).
    pub(crate) date: V,
    /// When `performance.now()` is 0 under a manual clock.
    pub(crate) clock_origin: Option<nsh_core::time::Instant>,
    /// The language data `Intl` formats with: English and the app's.
    pub(crate) languages: format::Languages,
    /// The named time zones `Intl` formats in: the app's.
    pub(crate) zones: format::Zones,
}

impl Web {
    /// Frees the values held (the state is unregistered).
    pub(crate) fn free_all(&mut self) {
        self.protos.clear();
        self.ctors.clear();
        self.functions.clear();
        self.standard_globals = Default::default();
        self.then = V::undefined();
        self.iterator_proto = V::undefined();
        self.data_view.clear();
        self.weak_ref = V::undefined();
        self.weak_ref_deref = V::undefined();
        self.blob_urls = Default::default();
        self.cached.clear();
        self.fetches.clear();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.file_proto = V::undefined();
        }
        self.date = V::undefined();
    }
}

pub(crate) fn web<'a>(cx: Ctx) -> &'a mut Web {
    // SAFETY: a projection of the state's field; callers hold it briefly
    // and never across JS.
    unsafe { &mut (*crate::state::state(cx)).web }
}

/// What an object's opaque points to.
struct Slot(RefCell<Box<dyn Object>>);

nsh_core::pooled_thread_local! {
    /// The finalizers running on this thread: in a collection, or freeing
    /// an object whose last reference went (any release of a JS value may
    /// run one). No JS may run and no op be made until they return.
    static FINALIZING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Raised while a finalizer of this thread drops Rust values (a Rust
/// class's value, a closure's captures): their drops are the app's code,
/// and what they do with JS waits ([`finalizing`]).
pub(crate) struct Finalizing(());

impl Finalizing {
    pub(crate) fn enter() -> Self {
        FINALIZING.with(|f| f.set(f.get() + 1));
        Finalizing(())
    }
}

impl Drop for Finalizing {
    fn drop(&mut self) {
        FINALIZING.with(|f| f.set(f.get() - 1));
    }
}

/// Whether a finalizer of this thread is dropping Rust values: a callback
/// must not run JS now (QuickJS is collecting garbage), and a post must
/// not make an op.
pub(crate) fn finalizing() -> bool {
    FINALIZING.with(|f| f.get() > 0)
}

unsafe extern "C" fn finalize(_rt: *mut qjs::JSRuntime, obj: Raw) {
    let _finalizing = Finalizing::enter();
    // SAFETY: the opaque of these classes is a boxed slot; its values free
    // themselves through the runtime.
    let slot = unsafe {
        let p = qjs::JS_GetAnyOpaque(obj, &mut 0);
        (!p.is_null()).then(|| Box::from_raw(p as *mut Slot))
    };
    // A Rust class's value drops here: a panic in the app's drop must not
    // unwind into the collector.
    if let Some(slot) = slot
        && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(slot))).is_err()
    {
        log::error!(target: "js", "a value of a Rust class panicked while it was dropped");
    }
}

unsafe extern "C" fn mark(rt: *mut qjs::JSRuntime, obj: Raw, mark: qjs::JS_MarkFunc) {
    // SAFETY: as in the finalizer. A slot borrowed while the collector runs
    // (code allocating mid-borrow) is skipped for the whole run: unmarked
    // values only stay alive.
    unsafe {
        let p = qjs::JS_GetAnyOpaque(obj, &mut 0) as *const Slot;
        if let Some(slot) = p.as_ref()
            && let Ok(data) = slot.0.try_borrow()
        {
            // A Rust class's tracing is the app's code: a panic must not
            // unwind into the collector (what it did not mark stays alive).
            let traced = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                data.trace(&mut |v| qjs::JS_MarkValue(rt, v, mark));
            }));
            if traced.is_err() {
                log::error!(target: "js", "a value of a Rust class panicked while it was traced");
            }
        }
    }
}

unsafe extern "C" fn finalize_closure(_rt: *mut qjs::JSRuntime, obj: Raw) {
    let _finalizing = Finalizing::enter();
    // SAFETY: the opaque of closures is a boxed closure.
    let closure = unsafe {
        let p = qjs::JS_GetAnyOpaque(obj, &mut 0);
        (!p.is_null()).then(|| Box::from_raw(p as *mut Closure))
    };
    // Its captures may hold the app's values (a call's reply): a panic in
    // their drop must not unwind into the collector.
    if let Some(closure) = closure
        && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(closure))).is_err()
    {
        log::error!(target: "js", "a Rust value a JS function held panicked while it was dropped");
    }
}

unsafe extern "C" fn mark_closure(rt: *mut qjs::JSRuntime, obj: Raw, mark: qjs::JS_MarkFunc) {
    // SAFETY: as in the finalizer.
    unsafe {
        let p = qjs::JS_GetAnyOpaque(obj, &mut 0) as *const Closure;
        if let Some(c) = p.as_ref() {
            c.trace(&mut |v| qjs::JS_MarkValue(rt, v, mark));
        }
    }
}

unsafe extern "C" fn call_closure(
    cx: Ctx,
    func: Raw,
    _this: Raw,
    argc: c_int,
    argv: *mut Raw,
    _flags: c_int,
) -> Raw {
    // SAFETY: the opaque of closures; the closure object is alive for the
    // call (the caller holds it), and the code only reads it.
    unsafe {
        let p = qjs::JS_GetAnyOpaque(func, &mut 0) as *const Closure;
        let Some(c) = p.as_ref() else {
            return qjs::JS_UNDEFINED;
        };
        // Rust code (a callback's reply converts the app's values): a panic
        // throws instead of unwinding into QuickJS.
        let args = Args::new(argc, argv);
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (c.f)(cx, &c.captures, args)
        })) {
            Ok(Ok(v)) => v.take(),
            Ok(Err(Throw)) => qjs::JS_EXCEPTION,
            Err(_) => {
                let e = qjs::JS_NewError(cx);
                if let Ok(m) = js::string(cx, "a Rust function panicked") {
                    qjs::JS_SetPropertyStr(cx, e, c"message".as_ptr(), m.take());
                }
                qjs::JS_Throw(cx, e)
            }
        }
    }
}

/// Registers the two classes (once per context).
fn register(cx: Ctx) {
    let w = web(cx);
    if w.object_class != 0 {
        return;
    }
    // SAFETY: registering classes on the context's runtime.
    unsafe {
        let rt = qjs::JS_GetRuntime(cx);
        let class = |name: &'static CStr, finalizer, gc_mark, call| {
            let mut id: qjs::JSClassID = 0;
            qjs::JS_NewClassID(rt, &mut id);
            let def = qjs::JSClassDef {
                class_name: name.as_ptr(),
                finalizer: Some(finalizer),
                gc_mark: Some(gc_mark),
                call,
                exotic: ptr::null_mut(),
            };
            qjs::JS_NewClass(rt, id, &def);
            id
        };
        w.object_class = class(c"WebObject", finalize, mark, None);
        w.closure_class = class(
            c"WebFunction",
            finalize_closure,
            mark_closure,
            Some(call_closure),
        );
    }
}

/// A function object running `closure`.
pub(crate) fn new_closure(cx: Ctx, closure: Closure) -> R<V> {
    register(cx);
    let class = web(cx).closure_class;
    // SAFETY: a function prototype for the callable object; it owns the
    // closure.
    unsafe {
        let proto = qjs::JS_GetFunctionProto(cx);
        let obj = V::checked(cx, qjs::JS_NewObjectProtoClass(cx, proto, class))?;
        qjs::JS_FreeValue(cx, proto);
        qjs::JS_SetOpaque(obj.raw(), Box::into_raw(Box::new(closure)) as *mut c_void);
        Ok(obj)
    }
}

/// A new `AbortSignal` (owned): a resource's load gets one, aborted when the
/// load no longer counts.
pub(crate) fn new_abort_signal(cx: Ctx) -> R<Raw> {
    event::new_signal(cx).map(V::take)
}

/// Aborts `signal` with an `AbortError` (nothing when it is aborted).
pub(crate) fn abort_signal(cx: Ctx, signal: Raw) -> R<()> {
    event::abort(cx, signal, UNDEFINED)
}

/// The intrinsic `Promise.prototype.then`.
pub(crate) fn intrinsic_then(cx: Ctx) -> R<V> {
    Ok(web(cx).then.clone_ref())
}

/// A `WeakRef` to `target`, made with the intrinsic `WeakRef` constructor
/// saved before app code ran.
pub(crate) fn weak_ref(cx: Ctx, target: Raw) -> R<V> {
    let ctor = web(cx).weak_ref.clone_ref();
    js::construct(cx, ctor.raw(), &[target])
}

/// Dereferences `weak` with the intrinsic `WeakRef.prototype.deref` saved
/// before app code ran.
pub(crate) fn weak_deref(cx: Ctx, weak: Raw) -> R<V> {
    let deref = web(cx).weak_ref_deref.clone_ref();
    js::call(cx, deref.raw(), weak, &[])
}

/// The function cached at `index` (made on first use).
pub(crate) fn cached_function(cx: Ctx, index: usize, name: &CStr, f: Native) -> R<V> {
    if let Some(v) = web(cx).cached.get(index).filter(|v| !v.is_undefined()) {
        return Ok(v.clone_ref());
    }
    let func = js::function(cx, name, f, 1)?;
    let w = web(cx);
    if w.cached.len() <= index {
        w.cached.resize_with(index + 1, V::undefined);
    }
    w.cached[index] = func.clone_ref();
    Ok(func)
}

/// The prototype of `class`.
pub(crate) fn proto(cx: Ctx, class: Class) -> R<V> {
    build(cx)?;
    Ok(web(cx).protos[class as usize].clone_ref())
}

/// The constructor of `class`.
pub(crate) fn constructor(cx: Ctx, class: Class) -> R<V> {
    build(cx)?;
    Ok(web(cx).ctors[class as usize].clone_ref())
}

/// A new object of `class` holding `data`: with `new_target`'s prototype
/// when constructed (`undefined`: made internally).
pub(crate) fn instance(cx: Ctx, new_target: Raw, class: Class, data: impl Object) -> R<V> {
    let proto = if js::is_object(new_target) {
        let p = js::get(cx, new_target, "prototype")?;
        if js::is_object(p.raw()) {
            p
        } else {
            proto(cx, class)?
        }
    } else {
        proto(cx, class)?
    };
    instance_of_proto(cx, proto.raw(), data)
}

/// A new object holding `data` with prototype `proto` (the classes of
/// Rust's `#[class]`, `classes.rs`, whose prototypes are made at run time).
pub(crate) fn instance_of_proto(cx: Ctx, proto: Raw, data: impl Object) -> R<V> {
    register(cx);
    let id = web(cx).object_class;
    // SAFETY: an object of the web class owning its slot.
    unsafe {
        let obj = V::checked(cx, qjs::JS_NewObjectProtoClass(cx, proto, id))?;
        let slot: Box<Slot> = Box::new(Slot(RefCell::new(Box::new(data))));
        qjs::JS_SetOpaque(obj.raw(), Box::into_raw(slot) as *mut c_void);
        Ok(obj)
    }
}

fn slot<'a>(cx: Ctx, v: Raw) -> Option<&'a Slot> {
    let id = web(cx).object_class;
    if id == 0 {
        return None;
    }
    // SAFETY: the opaque of the web class (null for other values); the
    // object outlives the borrow (callers hold `v`).
    unsafe { (js::opaque(v, id) as *const Slot).as_ref() }
}

/// The data of `v` as a `T`, borrowed (`TypeError` for other values, and
/// for a re-entrant use).
pub(crate) fn data<'a, T: Object>(cx: Ctx, v: Raw, what: &str) -> R<RefMut<'a, T>> {
    let illegal = |cx| js::type_error(cx, &format!("Illegal invocation: not a {what}"));
    let slot = slot(cx, v).ok_or_else(|| illegal(cx))?;
    let b = slot
        .0
        .try_borrow_mut()
        .map_err(|_| js::type_error(cx, &format!("{what} used re-entrantly")))?;
    RefMut::filter_map(b, |d| (d.as_mut() as &mut dyn Any).downcast_mut::<T>())
        .map_err(|_| illegal(cx))
}

/// `f` of the data of `v` as a `T`, without throwing (`None`: another
/// value, or one in use).
pub(crate) fn peek<T: Object, R>(cx: Ctx, v: Raw, f: impl FnOnce(&T) -> R) -> Option<R> {
    let slot = slot(cx, v)?;
    let data = slot.0.try_borrow().ok()?;
    (data.as_ref() as &dyn Any).downcast_ref::<T>().map(f)
}

/// The class of `v` when it is a web object whose content none of its
/// properties hold, as [`JsHost::describe`] names it.
///
/// [`JsHost::describe`]: nsh_core::element::JsHost::describe
pub(crate) fn content_class(cx: Ctx, v: Raw) -> Option<&'static str> {
    if is::<url::UrlData>(cx, v) {
        Some("URL")
    } else if is::<url::Params>(cx, v) {
        Some("URLSearchParams")
    } else if is::<fetch::Headers>(cx, v) {
        Some("Headers")
    } else if is::<blob::FormData>(cx, v) {
        Some("FormData")
    } else {
        None
    }
}

/// Whether `v` holds a `T`.
pub(crate) fn is<T: Object>(cx: Ctx, v: Raw) -> bool {
    slot(cx, v).is_some_and(|s| {
        s.0.try_borrow()
            .is_ok_and(|d| (d.as_ref() as &dyn Any).is::<T>())
    })
}

/// The data of `v` through a role (`EventTarget` of subclasses).
pub(crate) fn role<'a, T>(
    cx: Ctx,
    v: Raw,
    what: &str,
    f: impl FnOnce(&mut dyn Object) -> Option<&mut T>,
) -> R<RefMut<'a, T>> {
    let illegal = |cx| js::type_error(cx, &format!("Illegal invocation: not a {what}"));
    let slot = slot(cx, v).ok_or_else(|| illegal(cx))?;
    let b = slot
        .0
        .try_borrow_mut()
        .map_err(|_| js::type_error(cx, &format!("{what} used re-entrantly")))?;
    RefMut::filter_map(b, |d| f(d.as_mut())).map_err(|_| illegal(cx))
}

native!(
    /// The constructor of a class made only internally.
    fn illegal_constructor(cx, this, args) {
        Err(js::type_error(cx, "Illegal constructor"))
    }
);
use js::native;

/// Makes the classes and functions (once per context).
fn build(cx: Ctx) -> R<()> {
    register(cx);
    if web(cx).built {
        return Ok(());
    }
    let mut protos: Vec<Option<V>> = (0..CLASS_COUNT).map(|_| None).collect();
    let mut ctors: Vec<Option<V>> = (0..CLASS_COUNT).map(|_| None).collect();
    for spec in specs() {
        let (proto, ctor) = make_class(cx, spec, &protos, &ctors)?;
        protos[spec.class as usize] = Some(proto);
        ctors[spec.class as usize] = Some(ctor);
    }
    // The iterators inherit `%IteratorPrototype%`'s helpers.
    let iterator_proto = web(cx).iterator_proto.clone_ref();
    if let Some(p) = &protos[Class::Iterator as usize]
        && js::is_object(iterator_proto.raw())
    {
        // SAFETY: live objects.
        unsafe {
            if qjs::JS_SetPrototype(cx, p.raw(), iterator_proto.raw()) < 0 {
                return Err(Throw);
            }
        }
    }
    let w = web(cx);
    w.protos = protos.into_iter().map(Option::unwrap_or_default).collect();
    w.ctors = ctors.into_iter().map(Option::unwrap_or_default).collect();
    w.built = true;
    Ok(())
}

fn make_class(cx: Ctx, spec: &Spec, protos: &[Option<V>], ctors: &[Option<V>]) -> R<(V, V)> {
    let parent = spec.parent.map(|p| p as usize);
    let proto = js::new_object(cx)?;
    if let Some(p) = parent.and_then(|p| protos[p].as_ref()) {
        // SAFETY: live objects.
        unsafe { qjs::JS_SetPrototype(cx, proto.raw(), p.raw()) };
    }
    let (f, length) = spec.constructor.unwrap_or((illegal_constructor, 0));
    // ECMA-402 lets these three be called without `new`.
    let kind = match spec.class {
        Class::NumberFormat | Class::DateTimeFormat | Class::Collator => {
            qjs::JSCFunctionEnum_JS_CFUNC_constructor_or_func
        }
        _ => qjs::JSCFunctionEnum_JS_CFUNC_constructor,
    };
    // SAFETY: a constructor C function: `this` is `new.target`, `undefined`
    // when called without `new`.
    let ctor = V::checked(cx, unsafe {
        qjs::JS_NewCFunction2(cx, Some(f), spec.name.as_ptr(), length, kind, 0)
    })?;
    // SAFETY: links `prototype` / `constructor` both ways.
    unsafe { qjs::JS_SetConstructor(cx, ctor.raw(), proto.raw()) };
    if let Some(c) = parent.and_then(|p| ctors[p].as_ref()) {
        // SAFETY: static members are inherited too.
        unsafe { qjs::JS_SetPrototype(cx, ctor.raw(), c.raw()) };
    }
    for (key, f, length) in spec.methods {
        let (name, atom) = match key {
            Key::Name(n) => (*n, None),
            Key::Iterator => (c"[Symbol.iterator]", Some(qjs::JS_ATOM_Symbol_iterator)),
            Key::AsyncIterator => (
                c"[Symbol.asyncIterator]",
                Some(qjs::JS_ATOM_Symbol_asyncIterator),
            ),
        };
        let func = js::function(cx, name, *f, *length)?;
        let flags = (qjs::JS_PROP_WRITABLE | qjs::JS_PROP_CONFIGURABLE) as c_int;
        // SAFETY: the property takes the function.
        unsafe {
            match atom {
                Some(atom) => {
                    qjs::JS_DefinePropertyValue(cx, proto.raw(), atom as _, func.take(), flags);
                }
                None => {
                    qjs::JS_DefinePropertyValueStr(
                        cx,
                        proto.raw(),
                        name.as_ptr(),
                        func.take(),
                        flags,
                    );
                }
            }
        }
    }
    for (name, getter, setter) in spec.accessors {
        let get = js::function(cx, name, *getter, 0)?;
        let set = match setter {
            Some(s) => js::function(cx, name, *s, 1)?,
            None => V::undefined(),
        };
        // SAFETY: the property takes the functions.
        unsafe {
            let atom = qjs::JS_NewAtom(cx, name.as_ptr());
            qjs::JS_DefinePropertyGetSet(
                cx,
                proto.raw(),
                atom,
                get.take(),
                set.take(),
                (qjs::JS_PROP_CONFIGURABLE | qjs::JS_PROP_ENUMERABLE) as c_int,
            );
            qjs::JS_FreeAtom(cx, atom);
        }
    }
    for (name, f, length) in spec.statics {
        let func = js::function(cx, name, *f, *length)?;
        // SAFETY: the property takes the function.
        unsafe {
            qjs::JS_DefinePropertyValueStr(
                cx,
                ctor.raw(),
                name.as_ptr(),
                func.take(),
                (qjs::JS_PROP_WRITABLE | qjs::JS_PROP_CONFIGURABLE) as c_int,
            );
        }
    }
    for (name, value) in spec.constants {
        for target in [ctor.raw(), proto.raw()] {
            // SAFETY: a read-only, enumerable number.
            unsafe {
                qjs::JS_DefinePropertyValueStr(
                    cx,
                    target,
                    name.as_ptr(),
                    qjs::JS_NewFloat64(*value),
                    qjs::JS_PROP_ENUMERABLE as c_int,
                );
            }
        }
    }
    // `Object.prototype.toString` gives `[object Name]`, as in browsers
    // (libraries test kinds this way).
    let tag = js::string(cx, &spec.name.to_string_lossy())?;
    // SAFETY: the property takes the string.
    unsafe {
        qjs::JS_DefinePropertyValue(
            cx,
            proto.raw(),
            qjs::JS_ATOM_Symbol_toStringTag as _,
            tag.take(),
            qjs::JS_PROP_CONFIGURABLE as c_int,
        );
    }
    Ok((proto, ctor))
}

/// `Intl`: a namespace, not a class.
const INTL: &CStr = c"Intl";

/// The globals TypeScript's ECMAScript library declares (`globals.d.ts`
/// does not).
#[cfg(test)]
pub(crate) const ECMASCRIPT_GLOBALS: &[&str] = &["Intl"];

fn global_names() -> impl Iterator<Item = &'static CStr> {
    specs()
        .filter(|s| s.global)
        .map(|s| s.name)
        .chain(functions().map(|f| f.name))
        .chain([INTL])
}

/// Makes the globals' values and replaces the lazy accessors still in place
/// with them, once. A property the app defined in place of one is the app's,
/// an accessor too. An app that froze or sealed `globalThis` keeps the lazy
/// accessors, which go on giving these same values.
fn materialize(cx: Ctx) -> R<()> {
    if !web(cx).functions.is_empty() {
        return Ok(());
    }
    build(cx)?;
    let g = js::global(cx);
    let mut names = global_names().enumerate();
    // Each value takes its accessor's place before the next is made.
    for spec in declared_specs() {
        let (index, name) = names.next().expect("a name for each class");
        let ctor = web(cx).ctors[spec.class as usize].clone_ref();
        replace_lazy(cx, g.raw(), index, name, ctor)?;
    }
    let mut made = Vec::with_capacity(functions().count() + 1);
    for (index, name) in names {
        let value = match functions().nth(made.len()) {
            Some(f) => js::function(cx, f.name, f.native, f.length)?,
            None => format::namespace(cx)?,
        };
        made.push(value.clone_ref());
        replace_lazy(cx, g.raw(), index, name, value)?;
    }
    web(cx).functions = made;
    Ok(())
}

/// The value of the global at `index` of [`global_names`]: undefined before
/// [`materialize`].
fn global_value(cx: Ctx, index: usize) -> V {
    let w = web(cx);
    let value = match declared_specs().nth(index) {
        Some(spec) => w.ctors.get(spec.class as usize),
        None => w.functions.get(index - declared_specs().count()),
    };
    value.map_or_else(V::undefined, V::clone_ref)
}

/// Replaces global `name`, at `index` of [`global_names`], with `value` if it
/// still is the lazy accessor.
fn replace_lazy(cx: Ctx, global: Raw, index: usize, name: &CStr, value: V) -> R<()> {
    // SAFETY: the descriptor's values are owned when the property is found;
    // the atom is ours to free, and the property takes its value.
    unsafe {
        let atom = qjs::JS_NewAtom(cx, name.as_ptr());
        if atom == qjs::JS_ATOM_NULL {
            return Err(Throw);
        }
        let mut desc = std::mem::zeroed::<qjs::JSPropertyDescriptor>();
        let mut r = qjs::JS_GetOwnProperty(cx, &mut desc, global, atom);
        if r > 0 {
            let lazy = is_lazy(cx, &desc, index);
            qjs::JS_FreeValue(cx, desc.value);
            qjs::JS_FreeValue(cx, desc.getter);
            qjs::JS_FreeValue(cx, desc.setter);
            if lazy {
                let flags = (qjs::JS_PROP_WRITABLE | qjs::JS_PROP_CONFIGURABLE) as c_int;
                r = qjs::JS_DefinePropertyValue(cx, global, atom, value.take(), flags);
            }
        }
        qjs::JS_FreeAtom(cx, atom);
        if r < 0 { Err(Throw) } else { Ok(()) }
    }
}

/// The index of the first lazy standard global (`crate::standard`), after
/// every one of [`global_names`].
pub(crate) const STANDARD: usize = 1 << 10;

/// What a lazy accessor's function holds: its global's index (in
/// [`global_names`], or from [`STANDARD`]), and whether it is the setter. No
/// pointer to anything, and never null.
fn lazy_opaque(index: usize, setter: bool) -> *mut c_void {
    ptr::without_provenance_mut(((index + 1) << 1) | setter as usize)
}

/// Whether own property `desc` still is the lazy accessor of the global at
/// `index`. Only NSH makes functions of the class, one of each per context.
pub(crate) fn is_lazy(cx: Ctx, desc: &qjs::JSPropertyDescriptor, index: usize) -> bool {
    let class = web(cx).lazy_class;
    // SAFETY: reads the opaques of the descriptor's live values.
    let holds = |f, setter| unsafe { qjs::JS_GetOpaque(f, class) } == lazy_opaque(index, setter);
    desc.flags & qjs::JS_PROP_GETSET as c_int != 0
        && holds(desc.getter, false)
        && holds(desc.setter, true)
}

/// A lazy accessor's function: the getter makes everything, then returns the
/// global's value, not what the global object now has, which may still be
/// this accessor. The setter is an app assigning the global before reading
/// it: its value wins.
unsafe extern "C" fn call_lazy(
    cx: Ctx,
    func: Raw,
    _this: Raw,
    argc: c_int,
    argv: *mut Raw,
    _flags: c_int,
) -> Raw {
    // SAFETY: reads the opaque of a live object.
    let opaque = unsafe { qjs::JS_GetOpaque(func, web(cx).lazy_class) }.addr();
    let index = (opaque >> 1).wrapping_sub(1);
    // SAFETY: QuickJS passes `argc` live arguments.
    let assigned = (opaque & 1 != 0).then(|| V::dup(cx, unsafe { Args::new(argc, argv) }.get(0)));
    let result = match assigned {
        _ if index >= STANDARD => crate::standard::lazy(cx, index - STANDARD, assigned),
        None => materialize(cx).map(|()| global_value(cx, index)),
        Some(value) => {
            let name = global_names().nth(index).unwrap_or_default();
            js::assign_global(cx, &name.to_string_lossy(), value, false).map(|()| V::undefined())
        }
    };
    match result {
        Ok(value) => value.take(),
        Err(Throw) => qjs::JS_EXCEPTION,
    }
}

/// Delivers an event of request `id` (from the network stack).
pub(crate) fn fetch_event(
    cx: Ctx,
    id: crate::net::RequestId,
    event: crate::net::FetchEvent,
) -> R<()> {
    // Events of requests made before the classes were (none) need nothing.
    if !web(cx).built {
        return Ok(());
    }
    fetch::event(cx, id, event)
}

/// Fails request `id`, which the app's capabilities do not grant
/// (`fetch` rejects with a `TypeError` whose `code` is
/// `ERR_ACCESS_DENIED`).
pub(crate) fn fetch_refused(cx: Ctx, id: crate::net::RequestId, message: &str, url: &str) -> R<()> {
    if !web(cx).built {
        return Ok(());
    }
    fetch::refused(cx, id, message, url)
}

/// Cancels the requests whose response bodies were collected unread.
pub(crate) fn forget_dropped_fetches(cx: Ctx) {
    fetch::forget_dropped(cx);
}

/// Captures the intrinsics `build` and `js::upon` rely on, before app code runs.
fn capture_intrinsics(cx: Ctx) -> R<(V, V)> {
    let g = js::global(cx);
    let promise = js::get(cx, g.raw(), "Promise")?;
    let promise_proto = js::get(cx, promise.raw(), "prototype")?;
    let then = js::get(cx, promise_proto.raw(), "then")?;
    let array = js::new_array(cx, Vec::new())?;
    let array_iterator = js::invoke(cx, array.raw(), "values", &[])?;
    // SAFETY: live objects; the prototypes are checked for exceptions.
    let iterator_proto = unsafe {
        let array_iterator_proto = V::checked(cx, qjs::JS_GetPrototype(cx, array_iterator.raw()))?;
        V::checked(cx, qjs::JS_GetPrototype(cx, array_iterator_proto.raw()))?
    };
    Ok((then, iterator_proto))
}

/// Defines the globals as accessors that make the classes on first use
/// (an app that uses none pays nothing).
pub(crate) fn install(cx: Ctx) -> rquickjs::Result<()> {
    format::install(cx).map_err(|Throw| rquickjs::Error::Exception)?;
    let data_view = js::data_view_getters(cx).map_err(|Throw| rquickjs::Error::Exception)?;
    let (then, iterator_proto) =
        capture_intrinsics(cx).map_err(|Throw| rquickjs::Error::Exception)?;
    {
        let w = web(cx);
        w.data_view = data_view;
        w.then = then;
        w.iterator_proto = iterator_proto;
    }
    let g = js::global(cx);
    let weak_ref = js::get(cx, g.raw(), "WeakRef").map_err(|Throw| rquickjs::Error::Exception)?;
    let weak_ref_proto =
        js::get(cx, weak_ref.raw(), "prototype").map_err(|Throw| rquickjs::Error::Exception)?;
    let weak_ref_deref =
        js::get(cx, weak_ref_proto.raw(), "deref").map_err(|Throw| rquickjs::Error::Exception)?;
    {
        let w = web(cx);
        w.weak_ref = weak_ref;
        w.weak_ref_deref = weak_ref_deref;
    }
    let names = global_names().map(CStr::to_bytes);
    register_lazy(cx)
        .and_then(|()| define_lazy(cx, 0, names, false))
        .map_err(|Throw| rquickjs::Error::Exception)
}

/// Registers the class of the lazy accessors' functions. Every VM makes them
/// when it starts, and most replace them soon: of a class of their own, each
/// is one object, without the record, `name` and `length` of a C function.
fn register_lazy(cx: Ctx) -> R<()> {
    let class = &mut web(cx).lazy_class;
    let def = qjs::JSClassDef {
        class_name: c"WebGlobal".as_ptr(),
        finalizer: None,
        gc_mark: None,
        call: Some(call_lazy),
        exotic: ptr::null_mut(),
    };
    // SAFETY: registers a class on the context's runtime.
    let r = unsafe {
        let rt = qjs::JS_GetRuntime(cx);
        qjs::JS_NewClassID(rt, class);
        qjs::JS_NewClass(rt, *class, &def)
    };
    if r < 0 { Err(Throw) } else { Ok(()) }
}

/// Defines globals `names`, whose indices start at `first`, as accessors
/// that make their values on first use.
pub(crate) fn define_lazy(
    cx: Ctx,
    first: usize,
    names: impl Iterator<Item = &'static [u8]>,
    enumerable: bool,
) -> R<()> {
    let mut flags = qjs::JS_PROP_CONFIGURABLE;
    if enumerable {
        flags |= qjs::JS_PROP_ENUMERABLE;
    }
    let class = web(cx).lazy_class;
    let global = js::global(cx);
    // SAFETY: a new reference to the intrinsic.
    let proto = V::own(cx, unsafe { qjs::JS_GetFunctionProto(cx) });
    let function = |index, setter| {
        // SAFETY: a new object of the class, whose opaque is no pointer.
        unsafe {
            let f = V::checked(cx, qjs::JS_NewObjectProtoClass(cx, proto.raw(), class))?;
            qjs::JS_SetOpaque(f.raw(), lazy_opaque(index, setter));
            Ok(f)
        }
    };
    for (index, name) in (first..).zip(names) {
        let (getter, setter) = (function(index, false)?, function(index, true)?);
        // SAFETY: QuickJS copies the name; the atom is ours to free, and the
        // property takes the functions.
        let r = unsafe {
            let atom = qjs::JS_NewAtomLen(cx, name.as_ptr().cast(), name.len() as _);
            if atom == qjs::JS_ATOM_NULL {
                return Err(Throw);
            }
            let (getter, setter) = (getter.take(), setter.take());
            let flags = flags as c_int;
            let r = qjs::JS_DefinePropertyGetSet(cx, global.raw(), atom, getter, setter, flags);
            qjs::JS_FreeAtom(cx, atom);
            r
        };
        if r < 0 {
            return Err(Throw);
        }
    }
    Ok(())
}
