//! Rust and TypeScript values meeting: [`ValueHost`], the [`JsHost`] of
//! nshs, reads and makes the runtime's own values in place for every
//! call into Rust (module functions, classes, components' props) and out
//! of it ([`nsh_core::element::Callback`]s, events, answers); [`Bridge`]
//! holds what outlives a call: the instances TypeScript objects stand for
//! and the functions Rust keeps.
//!
//! The host works on the thread's current [`HostCx`]
//! ([`HostCx::as_current`]): a `JsHost` is reached through traits that
//! know nothing of the VM. What only TypeScript can make (a `Uint8Array`,
//! a function, a class's object) comes from the runtime's makers
//! (`runtime/components.ts`, `setMakers`).

use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

use nsh_core::{
    ImageData, JsonValue, NodeId, Op, StylePatch,
    animation::AnimationOp,
    element::{
        CallbackHandle, ClassInstance, Exception, JsCall, JsClass, JsHost, JsIn, JsKind,
        JsPrimitive, JsRaw, Locals, Posts, PropError, RowField, RustCall, RustOp, SharedString,
        System, TaskStart, Thrown,
    },
};
use nshs::{AnyValue, GcRef as _, HostCx, HostError, Root, RootOf, TsValue as _, ValueView};

use crate::{
    Shared,
    value::{Js, MAX_ITEMS, reading, too_many},
};

/// Deepest nesting of a value read as JSON.
const JSON_DEPTH: usize = 64;

/// See the module's documentation. One per app.
#[derive(Default)]
pub(crate) struct Bridge {
    shared: Weak<RefCell<Shared>>,
    /// The runtime's object making values ([`Bridge::make`]).
    makers: RefCell<Option<Root<AnyValue>>>,
    /// What module functions get as their `System`.
    system: RefCell<System>,
    /// Calls of TypeScript functions waiting for the next turn.
    pub(crate) posts: Posts,
    /// The values the hosts in use hold: kept alive while a call runs
    /// TypeScript code ([`Bridge::call`]), which may collect garbage.
    made: RefCell<Vec<AnyValue>>,
    /// The first of `made`, kept alive: those made when a call of TypeScript
    /// last began.
    roots: RefCell<Vec<Root<AnyValue>>>,
    instances: RefCell<Instances>,
    last_id: Cell<u64>,
    /// Calls waiting for the promise their function returned, by id.
    waiting: RefCell<HashMap<u64, JsCall>>,
    /// The functions given to TypeScript objects about to be made, by id.
    functions: RefCell<HashMap<u64, Rc<dyn Fn()>>>,
    /// The bytes [`JsHost::new_bytes`] makes an array of.
    pub(crate) bytes: RefCell<Vec<u8>>,
    /// What animated values keep, by id until their objects are made.
    keeps: RefCell<HashMap<u64, Rc<dyn Any>>>,
    /// Values whose objects were collected: dropped out of the collector
    /// ([`Bridge::sweep`]), as dropping may let go of functions.
    dropped: Rc<RefCell<Vec<Dropped>>>,
}

/// A value a collected object held.
pub(crate) enum Dropped {
    Instance(u64),
    Value(#[allow(dead_code, reason = "held to be dropped")] Rc<dyn Any>),
    Function(#[allow(dead_code, reason = "held to be dropped")] Rc<dyn Fn()>),
    /// An object of a node of the animation graph.
    Node(nsh_core::animation::NodeId),
    /// A composite animation, by its key.
    Composite(u32),
}

/// The class instances TypeScript objects stand for.
#[derive(Default)]
struct Instances {
    by_id: HashMap<u64, (Rc<dyn ClassInstance>, usize)>,
    /// By address: one object each.
    ids: HashMap<*const (), u64>,
}

/// What a TypeScript object holds of Rust: given back when the object is
/// collected.
pub(crate) struct HeldValue {
    value: Option<Dropped>,
    dropped: Rc<RefCell<Vec<Dropped>>>,
}

impl HeldValue {
    /// The function it holds.
    pub(crate) fn function(&self) -> Option<Rc<dyn Fn()>> {
        match &self.value {
            Some(Dropped::Function(f)) => Some(f.clone()),
            _ => None,
        }
    }
}

impl Drop for HeldValue {
    fn drop(&mut self) {
        if let Some(value) = self.value.take() {
            self.dropped.borrow_mut().push(value);
        }
    }
}

/// Runs `f` with the current context.
///
/// # Panics
///
/// Outside a call from or into TypeScript: a [`ValueHost`] exists only in
/// one.
fn cx<R>(f: impl FnOnce(&mut HostCx<'_>) -> R) -> R {
    HostCx::current(f).expect("a value host outside a call")
}

fn value(raw: JsRaw) -> AnyValue {
    AnyValue::from_raw(raw.0[0])
}

impl Bridge {
    pub(crate) fn new(shared: &Rc<RefCell<Shared>>, system: System, posts: Posts) -> Rc<Self> {
        Rc::new(Self {
            shared: Rc::downgrade(shared),
            system: RefCell::new(system.with_locals(Locals::default())),
            posts,
            ..Self::default()
        })
    }

    /// The key of class `def` ([`crate::ui_sets::class_key`]).
    fn class_key(&self, def: &'static nsh_core::element::ClassDef) -> String {
        let shared = self.shared.upgrade();
        let found = shared.and_then(|s| {
            let s = s.borrow();
            let mut classes = s.classes.iter();
            let found = classes.find(|(_, d)| (d.type_id)() == (def.type_id)());
            found.map(|(key, _)| key.clone())
        });
        found.unwrap_or_else(|| def.name.to_owned())
    }

    /// The app goes: what waits for its functions is told so.
    pub(crate) fn close(&self) {
        self.system.borrow().locals.close_all();
        self.posts.close();
        self.waiting.borrow_mut().clear();
    }

    /// What `import.meta.url` of the app's module `path` is: below the app's
    /// directory, else the page's URL, else `asset:/`.
    pub(crate) fn module_url(&self, path: &str) -> String {
        let system = self.system.borrow();
        let page = system.base_url.as_deref();
        nsh_core::module_url::of(path, system.paths.plugin_dir.as_deref(), page)
    }

    pub(crate) fn set_asset_base(&self, base: Option<nsh_core::image::AssetBase>) {
        let system = self.system.borrow().clone();
        *self.system.borrow_mut() = system.with_asset_base(base);
    }

    /// Reports what the app threw and did not catch.
    pub(crate) fn uncaught(&self, message: &str) {
        if let Some(shared) = self.shared.upgrade() {
            crate::errors::uncaught(&shared, message);
        }
    }

    /// Whether the VM may open one more WebSocket (the `websocket` module's
    /// and the global's share the limit), else the error saying so.
    pub(crate) fn web_socket_room(&self, cx: &mut HostCx<'_>) -> Result<(), HostError> {
        use nsh_core::{
            element::{IntoThrown, codes},
            runtime::{MAX_WEBSOCKETS, WEBSOCKETS},
        };
        let quotas = self.system.borrow().quotas.clone();
        if quotas.take(WEBSOCKETS, MAX_WEBSOCKETS).is_some() {
            return Ok(());
        }
        let error = nsh_core::element::JsError::Error(format!(
            "At most {MAX_WEBSOCKETS} concurrent WebSockets are allowed per VM"
        ))
        .with_code(codes::QUOTA_EXCEEDED);
        Err(cx.as_current(|| self.error(&error.into_thrown())))
    }

    /// Lets the app read the files at `uris`, which the user gave it.
    pub(crate) fn grant_files(&self, uris: &[String]) {
        if !uris.is_empty() {
            nsh_core::runtime::grant_user_files(&self.system.borrow().locals, uris);
        }
    }

    pub(crate) fn next_id(&self) -> u64 {
        self.last_id.set(self.last_id.get() + 1);
        self.last_id.get()
    }

    pub(crate) fn set_makers(&self, cx: &mut HostCx<'_>, makers: &AnyValue) {
        *self.makers.borrow_mut() = Some(Root::new(cx, makers));
    }

    /// Runs `f` with a host for a call with `args` (an array) on `this`.
    pub(crate) fn host_call<R>(
        self: &Rc<Self>,
        cx: &mut HostCx<'_>,
        args: AnyValue,
        this: AnyValue,
        f: impl FnOnce(&ValueHost) -> R,
    ) -> R {
        cx.as_current(|| {
            let mut host = ValueHost::new(self);
            host.args = args;
            host.this = this;
            f(&host)
        })
    }

    /// Function `f` of a prop of view `view` (its object), kept for Rust to
    /// call while the view lives: a function that reaches the view goes with
    /// it (as nsh-js's `new_view_callback`).
    pub(crate) fn view_callback(
        self: &Rc<Self>,
        cx: &mut HostCx<'_>,
        view: &AnyValue,
        f: &AnyValue,
    ) -> Rc<dyn CallbackHandle> {
        Rc::new(Kept {
            keep: Keep::of(cx, view, f),
            bridge: Rc::downgrade(self),
        })
    }

    /// [`Bridge::host`] for a prop of view `view`: the functions in it live
    /// as long as the view ([`Bridge::view_callback`]).
    pub(crate) fn host_of_view<R>(
        self: &Rc<Self>,
        cx: &mut HostCx<'_>,
        view: AnyValue,
        f: impl FnOnce(&ValueHost) -> R,
    ) -> R {
        cx.as_current(|| {
            let mut host = ValueHost::new(self);
            host.view = Some(view);
            f(&host)
        })
    }

    /// Runs `f` with a host, outside a call of TypeScript.
    pub(crate) fn host<R>(
        self: &Rc<Self>,
        cx: &mut HostCx<'_>,
        f: impl FnOnce(&ValueHost) -> R,
    ) -> R {
        self.host_call(cx, AnyValue::UNDEFINED, AnyValue::UNDEFINED, f)
    }

    /// Keeps `v` alive while the host in use lives.
    fn hold(&self, v: AnyValue) -> JsRaw {
        if !v.is(&AnyValue::UNDEFINED) && !v.is(&AnyValue::NULL) {
            self.made.borrow_mut().push(v);
        }
        JsRaw([v.raw(), 0])
    }

    /// An object has `v` now, which keeps it alive: no need to hold it, when
    /// it was just made, as the fields of a struct are.
    fn taken(&self, v: AnyValue) {
        let mut made = self.made.borrow_mut();
        if made.last().is_some_and(|last| last.is(&v)) && made.len() > self.roots.borrow().len() {
            made.pop();
        }
    }

    /// Runs `f`, which runs TypeScript code, with the values the hosts in
    /// use hold kept alive.
    fn running<R>(&self, f: impl FnOnce(&mut HostCx<'_>) -> R) -> R {
        cx(|cx| {
            {
                // (Those of an earlier call are rooted already.)
                let made = self.made.borrow();
                let mut roots = self.roots.borrow_mut();
                let rooted = roots.len();
                roots.extend(made[rooted..].iter().map(|v| Root::new(cx, v)));
            }
            f(cx)
        })
    }

    /// `f(...args)`: the result, or what it threw.
    fn call(&self, f: AnyValue, args: &[AnyValue]) -> Result<AnyValue, AnyValue> {
        self.running(|cx| f.call(cx, args))
    }

    /// Runs `call`, a call of a listener with values of the hosts in use.
    pub(crate) fn call_listener<R>(&self, call: impl FnOnce(&mut HostCx<'_>) -> R) -> R {
        self.running(call)
    }

    /// What the runtime's maker `name` gives for `args`.
    fn make(&self, name: &str, args: &[AnyValue]) -> Result<AnyValue, PropError> {
        self.call(self.maker(name)?, args)
            .map_err(|e| PropError(cx(|cx| message_of(cx, e))))
    }

    /// The runtime's maker `name`.
    fn maker(&self, name: &str) -> Result<AnyValue, PropError> {
        let makers = self.makers.borrow().as_ref().map(Root::get);
        let Some(makers) = makers else {
            return Err(PropError(format!("`{name}` before the runtime started")));
        };
        Ok(cx(|cx| makers.field(cx, name)).unwrap_or(AnyValue::UNDEFINED))
    }

    /// The promise of the answer to call `call` (its number).
    pub(crate) fn answer_of(&self, call: AnyValue) -> Result<AnyValue, PropError> {
        self.make("answer", &[call])
    }

    // ----- instances -----

    /// The id of `instance` (a new one the first time).
    fn instance_id(&self, instance: Rc<dyn ClassInstance>) -> u64 {
        let key = Rc::as_ptr(&instance).cast::<()>();
        if let Some(id) = self.instances.borrow().ids.get(&key) {
            return *id;
        }
        let id = self.next_id();
        let mut table = self.instances.borrow_mut();
        table.ids.insert(key, id);
        table.by_id.insert(id, (instance, 0));
        id
    }

    fn instance(&self, id: u64) -> Option<Rc<dyn ClassInstance>> {
        let table = self.instances.borrow();
        table.by_id.get(&id).map(|(i, _)| i.clone())
    }

    /// What an object that only follows an instance holds: nothing
    /// (`follow` of `runtime/components.ts`).
    pub(crate) fn hold_nothing(&self) -> HeldValue {
        self.held(None)
    }

    /// What an object standing for instance `id` holds: the instance goes
    /// with the last of them.
    pub(crate) fn hold_instance(&self, id: u64) -> HeldValue {
        if let Some((_, objects)) = self.instances.borrow_mut().by_id.get_mut(&id) {
            *objects += 1;
        }
        self.held(Some(Dropped::Instance(id)))
    }

    fn held(&self, value: Option<Dropped>) -> HeldValue {
        HeldValue {
            value,
            dropped: self.dropped.clone(),
        }
    }

    /// What the function made for `id` holds.
    pub(crate) fn hold_function(&self, id: u64) -> HeldValue {
        let f = self.functions.borrow_mut().remove(&id);
        self.held(f.map(Dropped::Function))
    }

    /// What the animated value made for `id` keeps.
    pub(crate) fn hold_kept(&self, id: u64) -> HeldValue {
        let keep = self.keeps.borrow_mut().remove(&id);
        self.held(keep.map(Dropped::Value))
    }

    /// What an object of node `id` of the animation graph holds.
    pub(crate) fn hold_node(&self, id: nsh_core::animation::NodeId) -> HeldValue {
        if let Some(shared) = self.shared.upgrade() {
            shared.borrow_mut().animations.hold(id);
        }
        self.held(Some(Dropped::Node(id)))
    }

    /// What composite animation `key` holds.
    pub(crate) fn hold_composite(&self, key: u32) -> HeldValue {
        self.held(Some(Dropped::Composite(key)))
    }

    /// Takes instance `id` from its objects (`dispose()`).
    pub(crate) fn forget_instance(&self, id: u64) -> Option<Rc<dyn ClassInstance>> {
        let mut table = self.instances.borrow_mut();
        let (instance, _) = table.by_id.remove(&id)?;
        table.ids.remove(&Rc::as_ptr(&instance).cast::<()>());
        Some(instance)
    }

    /// Drops what collected objects held.
    pub(crate) fn sweep(&self) {
        loop {
            let dropped = std::mem::take(&mut *self.dropped.borrow_mut());
            if dropped.is_empty() {
                return;
            }
            for value in dropped {
                let id = match value {
                    Dropped::Instance(id) => id,
                    Dropped::Node(id) => {
                        let shared = self.shared.upgrade();
                        let op = shared.and_then(|s| s.borrow_mut().animations.released(id));
                        if let Some(op) = op {
                            self.push_op(Op::Animation(op));
                        }
                        continue;
                    }
                    Dropped::Composite(key) => {
                        let op = AnimationOp::ReleaseComposite { key };
                        self.push_op(Op::Animation(op));
                        continue;
                    }
                    Dropped::Value(_) | Dropped::Function(_) => continue,
                };
                let last = match self.instances.borrow_mut().by_id.get_mut(&id) {
                    Some((_, objects)) => {
                        *objects -= 1;
                        *objects == 0
                    }
                    None => false,
                };
                if last {
                    drop(self.forget_instance(id));
                }
            }
        }
    }

    // ----- ops -----

    /// Queues `op` after the ones TypeScript sent before.
    fn push_op(&self, op: Op) {
        if let Some(shared) = self.shared.upgrade() {
            shared.borrow_mut().ops.push(op);
        }
    }

    // ----- calls of TypeScript functions -----

    /// Runs `call` of a function of this app: its reply gets the result (a
    /// promise's, when it settles) or what it threw; without a reply, what
    /// it throws is reported.
    pub(crate) fn run_call(self: &Rc<Self>, mut call: JsCall) {
        let callback = call.callback().clone();
        let function = (callback.as_ref() as &dyn Any)
            .downcast_ref::<Kept>()
            .filter(|kept| kept.of(self))
            .and_then(|kept| kept.keep.get());
        let Some(function) = function else {
            call.reply(Err("the function is gone or belongs to another VM"
                .to_owned()
                .into()));
            return;
        };
        let host = ValueHost::new(self);
        let args = match call.args(&host) {
            Ok(args) => args
                .into_iter()
                .map(|a| value(a.into_raw()))
                .collect::<Vec<_>>(),
            Err(e) => {
                call.reply(Err(e.0.into()));
                return;
            }
        };
        // A value in place of a function (`Callback::settling`) answers
        // itself, a promise what it settles to.
        let is_function = cx(|cx| function.read(cx).is_function());
        let called = if call.settles() && !is_function {
            Ok(function)
        } else {
            self.call(function, &args)
        };
        match called {
            Ok(_) if !call.wants_reply() => {}
            Ok(result) => {
                host.bridge.hold(result);
                if call.settles() && is_promise(result) {
                    let id = self.next_id();
                    self.waiting.borrow_mut().insert(id, call);
                    let id = cx(|cx| AnyValue::number(cx, id as f64));
                    if let Err(e) = self.make("settle", &[result, id]) {
                        log::error!(target: "js", "{}", e.0);
                    }
                    return;
                }
                call.reply(Ok(JsIn::new(&host, JsRaw([result.raw(), 0]))));
            }
            Err(thrown) if call.wants_reply() => {
                self.hold(thrown);
                let traced = call.traced();
                call.reply(Err(host.exception(thrown, traced)));
            }
            Err(thrown) => {
                self.uncaught(&cx(|cx| text_of(cx, thrown)));
            }
        }
    }

    /// The promise call `id` waits for settled.
    pub(crate) fn settled(self: &Rc<Self>, id: u64, ok: bool, result: AnyValue) {
        let Some(call) = self.waiting.borrow_mut().remove(&id) else {
            return;
        };
        let host = ValueHost::new(self);
        let raw = self.hold(result);
        if ok {
            call.reply(Ok(JsIn::new(&host, raw)));
        } else {
            let traced = call.traced();
            call.reply(Err(host.exception(result, traced)));
        }
    }

    /// The error a host function returns for `thrown`: an `Error` of its
    /// class, with its properties.
    pub(crate) fn error(&self, thrown: &Thrown) -> HostError {
        let error = self.error_value(thrown);
        cx(|cx| HostError::thrown(cx, &error))
    }

    /// The error object of `thrown`.
    pub(crate) fn error_value(&self, thrown: &Thrown) -> AnyValue {
        use nsh_core::element::ErrorClass;
        let (class, message, fields) = match thrown {
            Thrown::Type(m) => ("TypeError", m.as_str(), &[][..]),
            Thrown::Range(m) => ("RangeError", m.as_str(), &[][..]),
            Thrown::Error(m) => ("Error", m.as_str(), &[][..]),
            Thrown::Fields(f) => (
                match f.class {
                    ErrorClass::Type => "TypeError",
                    ErrorClass::Range => "RangeError",
                    ErrorClass::Error => "Error",
                },
                f.message.as_str(),
                &f.fields[..],
            ),
        };
        let args = cx(|cx| {
            let fields = json_object(cx, fields.iter().map(|(k, v)| (*k, v)));
            [
                AnyValue::string(cx, class),
                AnyValue::string(cx, message),
                fields,
            ]
        });
        self.make("error", &args)
            .unwrap_or_else(|_| cx(|cx| AnyValue::string(cx, message)))
    }

    /// The error `e` was where the test's function threw it: its class,
    /// message and properties. (What was no `Error` becomes one.)
    pub(crate) fn thrown_error(&self, e: &nsh_core::element::Exception) -> AnyValue {
        let fields = e.thrown.as_ref().and_then(JsonValue::as_object);
        let name = fields
            .and_then(|f| f.get("name"))
            .and_then(JsonValue::as_str);
        let class = name
            .filter(|name| matches!(*name, "TypeError" | "RangeError"))
            .unwrap_or("Error");
        let own = |key: &str| key != "message" && !(key == "name" && name == Some(class));
        let args = cx(|cx| {
            let fields = fields.into_iter().flatten();
            let fields = fields.filter(|(k, _)| own(k)).map(|(k, v)| (k.as_str(), v));
            [
                AnyValue::string(cx, class),
                AnyValue::string(cx, &e.message),
                json_object(cx, fields),
            ]
        });
        self.make("error", &args)
            .unwrap_or_else(|_| cx(|cx| AnyValue::string(cx, &e.message)))
    }
}

/// `v` as a primitive.
fn primitive(v: &nshs::ValueRef<'_>) -> JsPrimitive {
    match v.view() {
        ValueView::Bool(b) => JsPrimitive::Bool(b),
        ValueView::Number(n) => JsPrimitive::Number(n),
        ValueView::Str(s) => JsPrimitive::String(s.into_owned()),
        ValueView::Object => v.date().map_or(JsPrimitive::Other, JsPrimitive::Date),
        _ => JsPrimitive::Other,
    }
}

/// Whether `v` is a promise.
fn is_promise(v: AnyValue) -> bool {
    cx(|cx| v.read(cx).class_name() == Some("Promise"))
}

/// The message of thrown value `e`.
fn message_of(cx: &mut HostCx<'_>, e: AnyValue) -> String {
    let message = e.field(cx, "message").unwrap_or(e);
    match message.read(cx).view() {
        ValueView::Str(s) => s.into_owned(),
        _ => "an exception".to_owned(),
    }
}

/// Thrown value `e` as uncaught errors are shown: an error's class, message
/// and stack, of what is no error its text.
pub(crate) fn text_of(cx: &mut HostCx<'_>, e: AnyValue) -> String {
    match e.read(cx).view() {
        ValueView::Undefined => return "undefined".to_owned(),
        ValueView::Null => return "null".to_owned(),
        ValueView::Bool(b) => return b.to_string(),
        ValueView::Number(n) => return n.to_string(),
        ValueView::Str(s) => return s.into_owned(),
        ValueView::Object | ValueView::Array | ValueView::Other => {}
    }
    let mut text = |name| {
        let v = e.field(cx, name)?;
        match v.read(cx).view() {
            ValueView::Str(s) if !s.is_empty() => Some(s.into_owned()),
            _ => None,
        }
    };
    let (name, message) = (text("name"), text("message"));
    let stack = text("stack").map_or_else(String::new, |s| format!("\n{s}"));
    if name.is_none() && message.is_none() && stack.is_empty() {
        return "[object Object]".to_owned();
    }
    format!(
        "{}: {}{stack}",
        name.as_deref().unwrap_or("Error"),
        message.as_deref().unwrap_or("")
    )
}

/// JSON as a value.
pub(crate) fn json_value(cx: &mut HostCx<'_>, v: &JsonValue) -> AnyValue {
    match v {
        JsonValue::Null => AnyValue::NULL,
        JsonValue::Bool(b) => AnyValue::bool(cx, *b),
        JsonValue::Number(n) => AnyValue::number(cx, n.as_f64().unwrap_or(f64::NAN)),
        JsonValue::String(s) => AnyValue::string(cx, s),
        JsonValue::Array(items) => {
            let items: Vec<AnyValue> = items.iter().map(|v| json_value(cx, v)).collect();
            AnyValue::array(cx, &items)
        }
        JsonValue::Object(fields) => json_object(cx, fields.iter().map(|(k, v)| (k.as_str(), v))),
    }
}

fn json_object<'a>(
    cx: &mut HostCx<'_>,
    fields: impl Iterator<Item = (&'a str, &'a JsonValue)>,
) -> AnyValue {
    let fields: Vec<(&str, AnyValue)> = fields.map(|(k, v)| (k, json_value(cx, v))).collect();
    AnyValue::object(cx, &fields)
}

/// A TypeScript value Rust keeps: a function it calls, or any value it
/// hands back later.
struct Kept {
    keep: Keep,
    bridge: Weak<Bridge>,
}

/// How long Rust keeps a value.
enum Keep {
    Always(Root<AnyValue>),
    /// While its view lives.
    OfView(RootOf<AnyValue>),
}

impl Keep {
    /// `v` while `view` lives.
    fn of(cx: &mut HostCx<'_>, view: &AnyValue, v: &AnyValue) -> Self {
        RootOf::new(cx, view, v).map_or_else(|_| Self::Always(Root::new(cx, v)), Self::OfView)
    }

    fn get(&self) -> Option<AnyValue> {
        match self {
            Self::Always(root) => Some(root.get()),
            Self::OfView(root) => root.get(),
        }
    }
}

impl Kept {
    /// Whether it is a value of `bridge`'s app.
    fn of(&self, bridge: &Rc<Bridge>) -> bool {
        self.bridge.as_ptr() == Rc::as_ptr(bridge)
    }
}

impl CallbackHandle for Kept {
    fn value(&self, host: &dyn JsHost) -> Option<JsRaw> {
        if !host.owns_retained(self) {
            return None;
        }
        Some(JsRaw([self.keep.get()?.raw(), 0]))
    }

    fn call_now(&self, call: JsCall) {
        // (Without the app the call is dropped: its reply says so.)
        if let Some(bridge) = self.bridge.upgrade() {
            assert!(
                HostCx::current(|_| ()).is_some(),
                "`Callback::call` runs the function inside a synchronous call from JS; \
                 elsewhere (in a task) use `post` or `call_async`"
            );
            bridge.run_call(call);
        }
    }

    fn post(&self, call: JsCall) {
        let Some(bridge) = self.bridge.upgrade() else {
            return;
        };
        // Posted inside a call from TypeScript: its place in the queue
        // waits for an op after the ones sent before, so it runs after
        // what they post.
        if HostCx::current(|_| ()).is_some() {
            let place = bridge.posts.park(call);
            bridge.push_op(Op::Rust(RustOp {
                call: 0,
                run: RustCall::Post(place),
            }));
        } else {
            bridge.posts.post(call);
        }
    }
}

/// See the module's documentation. Its values ([`JsRaw`]) are raw values
/// of the VM, alive while the host is.
pub(crate) struct ValueHost {
    bridge: Rc<Bridge>,
    /// The call's arguments (an array).
    args: AnyValue,
    this: AnyValue,
    /// The view whose prop it reads ([`Bridge::host_of_view`]).
    view: Option<AnyValue>,
    /// The length of [`Bridge::made`] before the host's.
    mark: usize,
    /// What reading a value threw (a getter): the call rethrows it.
    pending: RefCell<Option<Root<AnyValue>>>,
}

impl Drop for ValueHost {
    fn drop(&mut self) {
        self.bridge.roots.borrow_mut().truncate(self.mark);
        self.bridge.made.borrow_mut().truncate(self.mark);
    }
}

impl ValueHost {
    pub(crate) fn new(bridge: &Rc<Bridge>) -> Self {
        Self {
            bridge: bridge.clone(),
            args: AnyValue::UNDEFINED,
            this: AnyValue::UNDEFINED,
            view: None,
            mark: bridge.made.borrow().len(),
            pending: RefCell::default(),
        }
    }

    /// The error of a failed call: what its values threw, or `thrown`.
    pub(crate) fn failed(&self, thrown: &Thrown) -> HostError {
        match self.pending.borrow_mut().take() {
            Some(error) => cx(|cx| HostError::thrown(cx, &error.get())),
            None => self.bridge.error(thrown),
        }
    }

    /// Runs `f` with the context, what it makes kept alive while the host
    /// lives.
    pub(crate) fn with_cx(&self, f: impl FnOnce(&mut HostCx<'_>) -> AnyValue) -> AnyValue {
        value(self.hold_new(f))
    }

    /// Notes what a getter threw.
    fn threw(&self, e: AnyValue) -> PropError {
        cx(|cx| {
            let message = message_of(cx, e);
            self.pending.borrow_mut().get_or_insert(Root::new(cx, &e));
            PropError(message)
        })
    }

    fn get(&self, v: AnyValue, key: &str) -> Result<AnyValue, PropError> {
        // (Reading a data property runs nothing.)
        if let Some(found) = cx(|cx| v.field(cx, key)) {
            return Ok(found);
        }
        // (An app that calls no `then` of its own is compiled without the
        // method as a value: what looks for one is told of it.)
        if key == "then" && is_promise(v) {
            return self.bridge.make("then", &[v]);
        }
        self.bridge
            .running(|cx| v.get(cx, key))
            .map_err(|e| self.threw(e))
    }

    /// `e`, thrown: its message and stack and, for a traced call, itself as
    /// JSON.
    fn exception(&self, e: AnyValue, traced: bool) -> Exception {
        let text = |name: &str| {
            let v = cx(|cx| e.field(cx, name))?;
            self.string(JsRaw([v.raw(), 0]))
        };
        let mut exception = Exception::from(cx(|cx| message_of(cx, e)));
        exception.stack = text("stack").filter(|s| !s.is_empty());
        if traced {
            let mut json = self.json_of(e, 0).ok();
            if let Some(JsonValue::Object(fields)) = &mut json {
                fields.remove("stack");
                for key in ["name", "message"] {
                    if let Some(text) = text(key) {
                        fields.entry(key).or_insert(JsonValue::String(text));
                    }
                }
            }
            exception.thrown = json;
        }
        exception
    }

    /// `v` as JSON, as `JSON.stringify` sees it (functions left out of
    /// objects, `null` in arrays).
    fn json_of(&self, v: AnyValue, depth: usize) -> Result<JsonValue, PropError> {
        if depth > JSON_DEPTH {
            return Err(PropError(format!(
                "a value is nested deeper than {JSON_DEPTH}"
            )));
        }
        let raw = JsRaw([v.raw(), 0]);
        Ok(match self.kind(raw) {
            JsKind::Bool => self.bool(raw).into(),
            JsKind::Number => match self.number(raw).unwrap_or(f64::NAN) {
                n if n.fract() == 0.0 && n.abs() < 9e15 => (n as i64).into(),
                n => n.into(),
            },
            JsKind::String => self.string(raw).into(),
            JsKind::Array => {
                let len = cx(|cx| v.read(cx).len());
                if len > MAX_ITEMS {
                    return Err(PropError(too_many(len)));
                }
                let mut out = Vec::with_capacity(len);
                for i in 0..len {
                    out.push(self.json_of(cx(|cx| v.item(cx, i)), depth + 1)?);
                }
                JsonValue::Array(out)
            }
            JsKind::Object => {
                let mut out = serde_json::Map::new();
                for key in self.keys(raw)? {
                    let item = self.get(v, &key)?;
                    let kind = self.kind(JsRaw([item.raw(), 0]));
                    if !matches!(kind, JsKind::Undefined | JsKind::Function | JsKind::Other) {
                        out.insert(key, self.json_of(item, depth + 1)?);
                    }
                }
                JsonValue::Object(out)
            }
            _ => JsonValue::Null,
        })
    }

    /// Whether `v` is an instance of class `name` of the runtime.
    fn is_a(&self, v: JsRaw, name: &str) -> bool {
        cx(|cx| value(v).read(cx).class_name() == Some(name))
    }

    /// Data property `key` of `v` as a number.
    fn number_field(&self, v: JsRaw, key: &str) -> Option<f64> {
        let field = cx(|cx| value(v).field(cx, key))?;
        self.number(JsRaw([field.raw(), 0]))
    }

    fn made(&self, name: &str, args: &[AnyValue]) -> Result<JsRaw, PropError> {
        let made = self.bridge.make(name, args)?;
        Ok(self.bridge.hold(made))
    }

    fn hold_new(&self, make: impl FnOnce(&mut HostCx<'_>) -> AnyValue) -> JsRaw {
        self.bridge.hold(cx(make))
    }
}

/// The global class of typed arrays and views `name` is.
fn view_name(name: &str) -> Option<&'static str> {
    const VIEWS: [&str; 12] = [
        "Uint8Array",
        "Uint8ClampedArray",
        "Int8Array",
        "Uint16Array",
        "Int16Array",
        "Uint32Array",
        "Int32Array",
        "Float32Array",
        "Float64Array",
        "BigInt64Array",
        "BigUint64Array",
        "DataView",
    ];
    VIEWS.into_iter().find(|v| *v == name)
}

impl JsHost for ValueHost {
    fn kind(&self, v: JsRaw) -> JsKind {
        cx(|cx| {
            let v = value(v);
            let v = v.read(cx);
            match v.view() {
                ValueView::Undefined => JsKind::Undefined,
                ValueView::Null => JsKind::Null,
                ValueView::Bool(_) => JsKind::Bool,
                ValueView::Number(_) => JsKind::Number,
                ValueView::Str(_) => JsKind::String,
                ValueView::Array => JsKind::Array,
                ValueView::Object => JsKind::Object,
                ValueView::Other if v.is_function() => JsKind::Function,
                ValueView::Other => JsKind::Other,
            }
        })
    }

    fn bool(&self, v: JsRaw) -> Option<bool> {
        cx(|cx| match value(v).read(cx).view() {
            ValueView::Bool(b) => Some(b),
            _ => None,
        })
    }

    fn number(&self, v: JsRaw) -> Option<f64> {
        cx(|cx| match value(v).read(cx).view() {
            ValueView::Number(n) => Some(n),
            _ => None,
        })
    }

    fn string(&self, v: JsRaw) -> Option<String> {
        cx(|cx| match value(v).read(cx).view() {
            ValueView::Str(s) => Some(s.into_owned()),
            _ => None,
        })
    }

    fn bytes(&self, v: JsRaw) -> Option<Vec<u8>> {
        // (A `Buffer` is one.)
        let bytes = cx(|cx| value(v).read(cx).is_instance("Uint8Array"));
        bytes.then(|| self.buffer(v))?
    }

    fn buffer(&self, v: JsRaw) -> Option<Vec<u8>> {
        cx(|cx| value(v).read(cx).bytes().map(<[u8]>::to_vec))
    }

    fn len(&self, v: JsRaw) -> Result<Option<usize>, PropError> {
        Ok(cx(|cx| {
            let v = value(v);
            let v = v.read(cx);
            (v.view() == ValueView::Array).then(|| v.len())
        }))
    }

    fn index(&self, v: JsRaw, i: usize) -> Result<JsRaw, PropError> {
        Ok(self.hold_new(|cx| value(v).item(cx, i)))
    }

    fn field(&self, v: JsRaw, key: &str) -> Result<JsRaw, PropError> {
        let v = value(v);
        if v.is(&AnyValue::UNDEFINED) || v.is(&AnyValue::NULL) {
            return Ok(self.undefined());
        }
        self.get(v, key).map(|v| self.bridge.hold(v))
    }

    fn keys(&self, v: JsRaw) -> Result<Vec<String>, PropError> {
        Ok(cx(|cx| value(v).keys(cx)))
    }

    fn primitives(&self, v: JsRaw) -> Result<Option<Vec<JsPrimitive>>, PropError> {
        Ok(cx(|cx| {
            let v = value(v);
            let v = v.read(cx);
            (v.view() == ValueView::Array).then(|| {
                (0..v.len())
                    .map(|i| {
                        v.item(i)
                            .map_or(JsPrimitive::Other, |item| primitive(&item))
                    })
                    .collect()
            })
        }))
    }

    fn primitive_entries(&self, v: JsRaw) -> Result<Vec<(String, JsPrimitive)>, PropError> {
        // In place, unless getters are to run.
        let read = cx(|cx| {
            let row = value(v);
            let row = row.read(cx);
            (row.view() == ValueView::Object && !row.has_accessors()).then(|| {
                let mut entries = Vec::new();
                row.each_field(|name, field| entries.push((name.to_owned(), primitive(&field))));
                entries
            })
        });
        if let Some(entries) = read {
            return Ok(entries);
        }
        let mut entries = Vec::new();
        for key in self.keys(v)? {
            let field = self.field(v, &key)?;
            let field = cx(|cx| primitive(&value(field).read(cx)));
            entries.push((key, field));
        }
        Ok(entries)
    }

    fn row_fields(
        &self,
        v: JsRaw,
        len: usize,
        keys: &mut Vec<SharedString>,
        visit: &mut dyn FnMut(usize, usize, RowField<'_>),
    ) -> Result<(), PropError> {
        let key_of = |keys: &mut Vec<SharedString>, name: &str| {
            keys.iter().position(|k| **k == *name).unwrap_or_else(|| {
                keys.push(SharedString::from(name.to_owned()));
                keys.len() - 1
            })
        };
        // The keys of the fields of the row before: most rows have the same.
        let mut shape: Vec<usize> = Vec::new();
        for i in 0..len {
            // In place, unless getters are to run.
            let whole = cx(|cx| {
                let Some(row) = value(v).read(cx).item(i) else {
                    return true;
                };
                if row.view() != ValueView::Object {
                    return true;
                }
                if row.has_accessors() {
                    return false;
                }
                let mut at = 0;
                row.each_field(|name, field| {
                    let key = match shape.get(at) {
                        Some(&key) if *keys[key] == *name => key,
                        _ => {
                            let key = key_of(keys, name);
                            shape.truncate(at);
                            shape.push(key);
                            key
                        }
                    };
                    at += 1;
                    match field.view() {
                        ValueView::Number(n) => visit(i, key, RowField::Number(n)),
                        ValueView::Str(text) => visit(i, key, RowField::String(&text)),
                        _ => {}
                    }
                });
                true
            });
            if whole {
                continue;
            }
            let row = self.index(v, i)?;
            for name in self.keys(row)? {
                let field = self.field(row, &name)?;
                let key = key_of(keys, &name);
                if let Some(n) = self.number(field) {
                    visit(i, key, RowField::Number(n));
                } else if self.kind(field) == JsKind::String
                    && let Some(text) = self.string(field)
                {
                    visit(i, key, RowField::String(&text));
                }
            }
        }
        Ok(())
    }

    fn date(&self, v: JsRaw) -> Option<f64> {
        cx(|cx| value(v).read(cx).date())
    }

    fn class(&self, v: JsRaw) -> Option<JsClass> {
        match self.kind(v) {
            JsKind::Array => return Some(JsClass::Array),
            JsKind::Function => return Some(JsClass::Function),
            JsKind::Object => {}
            _ => return None,
        }
        Some(cx(|cx| {
            let v = value(v);
            let v = v.read(cx);
            match v.class_name().unwrap_or_default() {
                "Date" => JsClass::Date,
                "RegExp" => JsClass::RegExp,
                "Map" => JsClass::Map,
                "Set" => JsClass::Set,
                "ArrayBuffer" => JsClass::ArrayBuffer,
                _ if v.is_error() => JsClass::Error,
                name => view_name(name).map_or(JsClass::Object, JsClass::View),
            }
        }))
    }

    fn same_value(&self, a: JsRaw, b: JsRaw) -> bool {
        if let (Some(a), Some(b)) = (self.number(a), self.number(b)) {
            return a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan();
        }
        match (self.string(a), self.string(b)) {
            (Some(a), Some(b)) => a == b,
            _ => match (self.bool(a), self.bool(b)) {
                (Some(a), Some(b)) => a == b,
                _ => value(a).is(&value(b)),
            },
        }
    }

    fn iterate(&self, v: JsRaw) -> Result<Option<Vec<JsRaw>>, PropError> {
        let items = self.made("iterate", &[value(v)])?;
        let Some(len) = self.len(items)? else {
            return Ok(None);
        };
        (0..len)
            .map(|i| self.index(items, i))
            .collect::<Result<_, _>>()
            .map(Some)
    }

    fn invoke(&self, v: JsRaw, name: &str, args: &[JsRaw]) -> Result<JsRaw, PropError> {
        let args: Vec<AnyValue> = args.iter().map(|&a| value(a)).collect();
        let (name, args) = cx(|cx| (AnyValue::string(cx, name), AnyValue::array(cx, &args)));
        self.made("invoke", &[value(v), name, args])
    }

    fn chunk_puller(&self, v: JsRaw) -> Result<Option<JsRaw>, PropError> {
        // (What a getter of the app's throws is what the call throws.)
        let pull = (self.bridge)
            .call(self.bridge.maker("chunks")?, &[value(v)])
            .map_err(|e| self.threw(e))?;
        let pull = self.bridge.hold(pull);
        Ok((self.kind(pull) == JsKind::Function).then_some(pull))
    }

    fn to_json(&self, v: JsRaw) -> Result<JsonValue, PropError> {
        self.json_of(value(v), 0)
    }

    fn describe(&self, v: JsRaw) -> String {
        match self.kind(v) {
            JsKind::Undefined => "undefined".to_owned(),
            JsKind::Null => "null".to_owned(),
            JsKind::Bool => format!("{}", self.bool(v).unwrap_or(false)),
            JsKind::Number => match self.number(v).unwrap_or(f64::NAN) {
                n if n == f64::INFINITY => "Infinity".to_owned(),
                n if n == f64::NEG_INFINITY => "-Infinity".to_owned(),
                n => format!("{n}"),
            },
            JsKind::String => {
                let mut s = self.string(v).unwrap_or_default();
                if s.chars().count() > 40 {
                    s = s.chars().take(40).collect::<String>() + "…";
                }
                format!("{s:?}")
            }
            JsKind::Array => "an array".to_owned(),
            JsKind::Function => "a function".to_owned(),
            JsKind::Object => match self.instance(v) {
                Some(i) => format!("a {}", i.def().name),
                None => "an object".to_owned(),
            },
            JsKind::Other => "a symbol or bigint".to_owned(),
        }
    }

    fn style(&self, v: JsRaw) -> Result<StylePatch, PropError> {
        // The same decoding as a host element's `style` (transform lists,
        // shadow layers, animated values).
        let mut warnings = Vec::new();
        let (_, patch) = cx(|cx| {
            let v = Js(value(v).read(cx));
            reading(|| crate::style::decode(&v, &mut |m| warnings.push(m)))
        })
        .map_err(|e| PropError(e.to_string()))?;
        for m in warnings {
            log::warn!(target: "js", "{m}");
        }
        Ok(patch)
    }

    fn node(&self, v: JsRaw) -> Option<NodeId> {
        if !self.is_a(v, "ViewNode") {
            return None;
        }
        // (To give it back by its id: `node_value`. The id of an element the
        // app kept may be known only then: `restored` of `runtime/dom.ts`.)
        let _ = self.bridge.make("crossed", &[value(v)]);
        Some(self.number_field(v, "id")? as NodeId)
    }

    fn node_value(&self, id: NodeId) -> JsRaw {
        let id = cx(|cx| AnyValue::number(cx, f64::from(id)));
        self.made("node", &[id]).unwrap_or_else(|_| self.null())
    }

    fn animated_value(&self, v: JsRaw) -> Option<nsh_core::animation::NodeId> {
        if !self.is_a(v, "AnimatedValue") {
            return None;
        }
        self.number_field(v, "__av").map(|id| id as _)
    }

    fn wrap_animated_value(
        &self,
        id: nsh_core::animation::NodeId,
        keep: Rc<dyn Any>,
    ) -> Result<JsRaw, PropError> {
        let kept = self.bridge.next_id();
        self.bridge.keeps.borrow_mut().insert(kept, keep);
        let args = cx(|cx| {
            [
                AnyValue::number(cx, id as f64),
                AnyValue::number(cx, kept as f64),
            ]
        });
        self.made("animated", &args)
    }

    fn instance(&self, v: JsRaw) -> Option<Rc<dyn ClassInstance>> {
        // (The private field of `ui_sets`' `class_ts`.)
        let id = self.number_field(v, "#instance")?;
        self.bridge.instance(id as u64)
    }

    fn callback(&self, v: JsRaw) -> Option<Rc<dyn CallbackHandle>> {
        let function = cx(|cx| value(v).read(cx).is_function());
        function.then(|| self.retain(v))?
    }

    fn retain(&self, v: JsRaw) -> Option<Rc<dyn CallbackHandle>> {
        // (A promise kept is handled: Rust looks at how it settles.)
        if is_promise(value(v)) {
            let _ = self.bridge.make("handled", &[value(v)]);
        }
        Some(Rc::new(Kept {
            keep: cx(|cx| match &self.view {
                Some(view) => Keep::of(cx, view, &value(v)),
                None => Keep::Always(Root::new(cx, &value(v))),
            }),
            bridge: Rc::downgrade(&self.bridge),
        }))
    }

    fn owns_retained(&self, handle: &dyn CallbackHandle) -> bool {
        (handle as &dyn Any)
            .downcast_ref::<Kept>()
            .is_some_and(|kept| kept.of(&self.bridge))
    }

    fn free(&self, _: JsRaw) {}

    fn undefined(&self) -> JsRaw {
        JsRaw([AnyValue::UNDEFINED.raw(), 0])
    }

    fn null(&self) -> JsRaw {
        JsRaw([AnyValue::NULL.raw(), 0])
    }

    fn new_bool(&self, b: bool) -> JsRaw {
        self.hold_new(|cx| AnyValue::bool(cx, b))
    }

    fn new_number(&self, n: f64) -> JsRaw {
        self.hold_new(|cx| AnyValue::number(cx, n))
    }

    fn new_string(&self, s: &str) -> Result<JsRaw, PropError> {
        Ok(self.hold_new(|cx| AnyValue::string(cx, s)))
    }

    fn new_bytes(&self, bytes: &[u8]) -> Result<JsRaw, PropError> {
        *self.bridge.bytes.borrow_mut() = bytes.to_vec();
        self.made("bytes", &[])
    }

    fn new_date(&self, millis: f64) -> Result<JsRaw, PropError> {
        let millis = cx(|cx| AnyValue::number(cx, millis));
        self.made("date", &[millis])
    }

    fn new_array(&self, items: Vec<JsRaw>) -> Result<JsRaw, PropError> {
        let items: Vec<AnyValue> = items.into_iter().map(value).collect();
        Ok(self.hold_new(|cx| AnyValue::array(cx, &items)))
    }

    fn new_object(&self) -> Result<JsRaw, PropError> {
        Ok(self.hold_new(|cx| AnyValue::object(cx, &[])))
    }

    fn set_field(&self, obj: JsRaw, key: &str, v: JsRaw) -> Result<(), PropError> {
        cx(|cx| value(obj).set(cx, key, value(v))).map_err(|e| self.threw(e))?;
        self.bridge.taken(value(v));
        Ok(())
    }

    fn json(&self, v: &JsonValue) -> Result<JsRaw, PropError> {
        Ok(self.hold_new(|cx| json_value(cx, v)))
    }

    fn new_file(
        &self,
        data: &ImageData,
        mime: &str,
        name: &str,
        last_modified: Option<std::time::SystemTime>,
    ) -> Result<JsRaw, PropError> {
        let since = last_modified
            .unwrap_or_else(std::time::SystemTime::now)
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_millis() as f64);
        self.blob(data, mime, Some((name, since)))
    }

    fn new_blob(&self, data: &ImageData, mime: &str) -> Result<JsRaw, PropError> {
        self.blob(data, mime, None)
    }

    fn new_function(&self, f: Box<dyn Fn()>) -> Result<JsRaw, PropError> {
        let id = self.bridge.next_id();
        self.bridge.functions.borrow_mut().insert(id, Rc::from(f));
        let id = cx(|cx| AnyValue::number(cx, id as f64));
        self.made("function", &[id])
    }

    fn new_signal(&self, v: JsRaw) -> Result<(JsRaw, JsRaw), PropError> {
        let pair = self.made("signal", &[value(v)])?;
        Ok((self.index(pair, 0)?, self.index(pair, 1)?))
    }

    fn wrap(&self, instance: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
        let class = self.bridge.class_key(instance.def());
        let id = self.bridge.instance_id(instance);
        let args = cx(|cx| {
            [
                AnyValue::string(cx, &class),
                AnyValue::number(cx, id as f64),
            ]
        });
        self.made("instance", &args)
    }

    fn arg(&self, i: usize) -> JsRaw {
        self.hold_new(|cx| self.args.item(cx, i))
    }

    fn this(&self) -> JsRaw {
        JsRaw([self.this.raw(), 0])
    }

    /// The new instance's id: the constructor running makes its object
    /// (`runtime/components.ts`, `classNew`).
    fn construct(&self, instance: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
        let id = self.bridge.instance_id(instance);
        Ok(self.new_number(id as f64))
    }

    fn system(&self) -> System {
        self.bridge.system.borrow().clone()
    }

    fn start_task(&self, task: TaskStart) {
        self.bridge.push_op(Op::Rust(RustOp {
            call: 0,
            run: RustCall::Task(task),
        }));
    }

    fn image_blob(&self, url: &str) -> Option<(std::sync::Arc<str>, ImageData)> {
        let shared = self.bridge.shared.upgrade()?;
        let mut shared = shared.borrow_mut();
        shared.web.image_blob(url)
    }

    fn on_cleanup(&self, f: Box<dyn FnOnce()>) -> Box<dyn FnOnce()> {
        let slot = Rc::new(RefCell::new(Some(f)));
        let run = slot.clone();
        let cleanup = self.new_function(Box::new(move || {
            let f = run.borrow_mut().take();
            if let Some(f) = f {
                f();
            }
        }));
        let registered = cleanup.and_then(|f| self.bridge.make("cleanup", &[value(f)]));
        if let Err(e) = registered {
            log::error!(target: "js", "{}", e.0);
        }
        Box::new(move || drop(slot.borrow_mut().take()))
    }
}

impl ValueHost {
    fn blob(
        &self,
        data: &ImageData,
        mime: &str,
        file: Option<(&str, f64)>,
    ) -> Result<JsRaw, PropError> {
        let Some(shared) = self.bridge.shared.upgrade() else {
            return Err(PropError("the app is gone".into()));
        };
        let id = self.bridge.next_id();
        shared.borrow_mut().web.blobs.insert(id, data.clone());
        let args = cx(|cx| {
            let (name, modified) = match file {
                Some((name, modified)) => (AnyValue::string(cx, name), modified),
                None => (AnyValue::NULL, 0.0),
            };
            [
                AnyValue::number(cx, id as f64),
                AnyValue::string(cx, mime),
                AnyValue::number(cx, data.len() as f64),
                name,
                AnyValue::number(cx, modified),
            ]
        });
        self.made("blob", &args)
    }
}
