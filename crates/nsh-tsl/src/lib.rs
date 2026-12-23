//! nsh's JS runtime on ts-lite (experiment): an app's TypeScript compiled
//! by ts-lite, with nsh's JSX compiled by [`nsh_jsx::NshJsx`], against a
//! runtime written in TypeScript (`runtime/`: the reactive graph, the
//! renderer `nsh:rt`, `nsh`, `nsh/desktop`). The renderer tells the core
//! what to build through the host module `native:nsh`, whose functions
//! queue [`Op`]s; [`App::take_ops`] hands them to the engine, and
//! [`App::dispatch_event`] gives the core's events to the handlers.
//!
//! Prop and style values cross as JSON (`JSON.stringify` in the runtime,
//! decoded here with the core's decoders through [`HostInput`]).

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use nsh_core::{
    EventKind, EventPayload, NodeId, Op, Prop, Style, StylePatch, StyleValue, Tag,
    js::host::{HostCx, HostInput, HostList, HostProps},
};
use ts_lite::{HostModule, Project, Root, Transforms, TsFunc, Vm};

mod json_host;
mod payload;
mod ui_sets;

const REACTIVE: &str = include_str!("../runtime/reactive.ts");
const RT: &str = include_str!("../runtime/rt.ts");
const NSH: &str = include_str!("../runtime/nsh.ts");
const DESKTOP: &str = include_str!("../runtime/desktop.ts");
const COMPONENTS: &str = include_str!("../runtime/components.ts");
const TYPES: &str = include_str!("../runtime/types.ts");

/// The function the runtime gives events to: `(id, handler name, payload
/// as JSON)`.
type Dispatcher = TsFunc<(f64, String, String), ()>;

/// What the host functions share with the [`App`].
#[derive(Default)]
struct Shared {
    ops: Vec<Op>,
    /// The tags of the elements made, for decoding their props.
    tags: HashMap<NodeId, Tag>,
    dispatcher: Option<Root<Dispatcher>>,
    warned: std::collections::HashSet<String>,
    /// The UI sets' components.
    specs: ui_sets::Specs,
}

impl Shared {
    fn warn(&mut self, message: String) {
        if self.warned.len() < 256 && self.warned.insert(message.clone()) {
            log::warn!(target: "js", "{message}");
        }
    }
}

/// A running app.
pub struct App {
    vm: Vm,
    shared: Rc<RefCell<Shared>>,
}

/// Why an app did not start: its diagnostics or the error it threw.
#[derive(Debug)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl App {
    /// Compiles and runs the app whose entry module is `path` (its source
    /// `source`; the modules it imports are read from disk), which mounts
    /// its UI.
    pub fn start(path: &str, source: &str) -> Result<App, Error> {
        Self::start_with(path, source, &[])
    }

    /// [`App::start`] serving UI sets `ui_sets` (`nsh/base`): their
    /// modules are made from the registries.
    pub fn start_with(
        path: &str,
        source: &str,
        ui_sets: &[nsh_core::element::Registry],
    ) -> Result<App, Error> {
        let shared = Rc::new(RefCell::new(Shared {
            specs: ui_sets::Specs::new(ui_sets),
            ..Shared::default()
        }));
        let mut vm = Vm::new();
        vm.set_project(Project {
            transforms: Transforms(vec![Arc::new(nsh_jsx::NshJsx::default())]),
            ..Default::default()
        });
        vm.set_console(|error, line| {
            if error {
                log::error!(target: "js", "{line}");
            } else {
                log::info!(target: "js", "{line}");
            }
        });
        vm.register_module(native_module(&shared))
            .map_err(|e| Error(e.to_string()))?;
        for (name, source) in [
            ("nsh:types", TYPES),
            ("nsh-reactive", REACTIVE),
            ("nsh:rt", RT),
            ("nsh", NSH),
            ("nsh/desktop", DESKTOP),
            ("nsh:components", COMPONENTS),
        ] {
            vm.register_ts_module(name, source)
                .map_err(|e| Error(e.to_string()))?;
        }
        for (name, source) in ui_sets::modules(ui_sets) {
            vm.register_ts_module(&name, &source)
                .map_err(|e| Error(format!("{name}: {e}")))?;
        }
        vm.load(path, source).map_err(|e| Error(e.to_string()))?;
        Ok(App { vm, shared })
    }

    /// Moves the ops queued since the last call to `out`.
    pub fn take_ops(&mut self, out: &mut Vec<Op>) {
        out.append(&mut self.shared.borrow_mut().ops);
    }

    /// Whether ops are waiting.
    pub fn has_pending_ops(&self) -> bool {
        !self.shared.borrow().ops.is_empty()
    }

    /// Gives event `kind` on node `id` to its handler.
    pub fn dispatch_event(&mut self, id: NodeId, kind: EventKind, payload: &EventPayload) {
        let Some(dispatcher) = self.shared.borrow_mut().dispatcher.take() else {
            return;
        };
        let payload = payload_json(kind, payload);
        log::debug!("event {} on {id}: {payload}", kind.handler_name());
        let result = dispatcher.call(
            &mut self.vm,
            (f64::from(id), kind.handler_name().to_owned(), payload),
        );
        self.shared.borrow_mut().dispatcher = Some(dispatcher);
        if let Err(e) = result {
            log::error!(target: "js", "uncaught in `{}`: {e}", kind.handler_name());
        }
        if let Err(e) = self.vm.run_microtasks() {
            log::error!(target: "js", "uncaught: {e}");
        }
    }

    /// Collects garbage now.
    pub fn collect_garbage(&mut self) {
        self.vm.collect_gc();
    }
}

/// What the handler of event `kind` gets for `payload`, as JSON the
/// runtime parses ([`payload::event_json`]: nsh-js's values, a press's
/// default event included); empty for `undefined`.
fn payload_json(kind: EventKind, payload: &EventPayload) -> String {
    payload::event_json(kind, payload)
        .map(|v| v.to_string())
        .unwrap_or_default()
}

/// `native:nsh`: what the runtime (`runtime/rt.ts`) tells the core.
fn native_module(shared: &Rc<RefCell<Shared>>) -> HostModule {
    let module = HostModule::new("native:nsh");
    let s = shared.clone();
    let module = module.func("create", move |id: f64, tag: String| {
        let id = id as NodeId;
        let tag = Tag::from_name(&tag).unwrap_or(Tag::View);
        let mut s = s.borrow_mut();
        s.tags.insert(id, tag);
        s.ops.push(Op::Create { id, tag });
    });
    let s = shared.clone();
    let module = module.func("createText", move |id: f64, text: String| {
        s.borrow_mut().ops.push(Op::CreateText {
            id: id as NodeId,
            text,
        });
    });
    let s = shared.clone();
    let module = module.func("setText", move |id: f64, text: String| {
        s.borrow_mut().ops.push(Op::SetText {
            id: id as NodeId,
            text,
        });
    });
    let s = shared.clone();
    let module = module.func("insertNode", move |parent: f64, child: f64, before: f64| {
        s.borrow_mut().ops.push(Op::Insert {
            parent: parent as NodeId,
            child: child as NodeId,
            before: (before != 0.0).then_some(before as NodeId),
        });
    });
    let s = shared.clone();
    let module = module.func("removeNode", move |parent: f64, child: f64| {
        s.borrow_mut().ops.push(Op::Remove {
            parent: parent as NodeId,
            child: child as NodeId,
        });
    });
    let s = shared.clone();
    let module = module.func("listen", move |id: f64, name: String, on: bool| {
        let mut s = s.borrow_mut();
        match EventKind::from_handler(&name) {
            Some(event) => s.ops.push(Op::Listen {
                id: id as NodeId,
                event,
                enabled: on,
            }),
            None => s.warn(format!("unsupported event `{name}`")),
        }
    });
    let s = shared.clone();
    let module = module.func("setProp", move |id: f64, name: String, json: String| {
        let id = id as NodeId;
        let value = if json.is_empty() {
            serde_json::Value::Null
        } else {
            match serde_json::from_str(&json) {
                Ok(v) => v,
                Err(e) => {
                    s.borrow_mut().warn(format!("prop `{name}`: {e}"));
                    return;
                }
            }
        };
        let mut s = s.borrow_mut();
        let tag = s.tags.get(&id).copied();
        decode_prop(&mut s, id, tag, &name, Json(value));
    });
    let s = shared.clone();
    let module = module.func("componentSpec", move |name: String| {
        s.borrow().specs.describe(&name)
    });
    let s = shared.clone();
    let module = module.func(
        "setRustProp",
        move |id: f64, name: String, key: String, json: String| {
            let mut s = s.borrow_mut();
            match s.specs.set_rust_prop(id as NodeId, &name, &key, &json) {
                Ok(Some(op)) => s.ops.push(op),
                Ok(None) => {}
                Err(e) => s.warn(e),
            }
        },
    );
    let s = shared.clone();
    let module = module.func("setListened", move |id: f64, on: bool| {
        s.borrow_mut().ops.push(Op::SetListened {
            host: id as NodeId,
            listened: on,
        });
    });
    let s = shared.clone();
    module.func(
        "setDispatcher",
        move |cx: &mut ts_lite::HostCx, f: Dispatcher| {
            s.borrow_mut().dispatcher = Some(Root::new(cx, &f));
        },
    )
}

/// The op setting prop `name` of element `id` to `value`.
fn decode_prop(s: &mut Shared, id: NodeId, tag: Option<Tag>, name: &str, value: Json) {
    if name == "style" {
        let mut style = Box::<Style>::default();
        let mut patch = StylePatch::default();
        for (key, v) in value.entries() {
            let r = match &v.0 {
                serde_json::Value::Number(n) => patch.set(
                    &mut style,
                    &key,
                    StyleValue::Number(n.as_f64().unwrap_or(0.0) as f32),
                ),
                serde_json::Value::String(t) => patch.set(&mut style, &key, StyleValue::Str(t)),
                serde_json::Value::Null => continue,
                _ => {
                    s.warn(format!(
                        "style `{key}`: structured values are not supported yet"
                    ));
                    continue;
                }
            };
            if let Err(e) = r {
                s.warn(format!("style `{key}`: {e:?}"));
            }
        }
        s.ops.push(Op::SetStyle { id, style, patch });
        return;
    }
    let mut cx = tag.map_or_else(HostCx::default, HostCx::for_element);
    let decoded = <Prop as HostProps>::decode(name, &value, &mut cx);
    for message in cx.warnings {
        s.warn(message);
    }
    match decoded {
        Some(Some(prop)) => s.ops.push(Op::SetProp { id, prop }),
        Some(None) => {}
        None => s.warn(format!("unsupported prop `{name}`")),
    }
}

/// A JSON value as the core's prop decoders read it.
#[derive(Clone)]
struct Json(serde_json::Value);

/// A JSON array, read by index.
struct JsonList(Vec<serde_json::Value>);

impl HostList for JsonList {
    type Item = Json;
    fn len(&self) -> usize {
        self.0.len()
    }
    fn item(&self, index: usize) -> Option<Json> {
        self.0.get(index).cloned().map(Json)
    }
}

impl HostInput for Json {
    type List = JsonList;

    fn is_nullish(&self) -> bool {
        self.0.is_null()
    }
    fn is_object(&self) -> bool {
        self.0.is_object() || self.0.is_array()
    }
    fn as_bool(&self) -> Option<bool> {
        self.0.as_bool()
    }
    fn as_number(&self) -> Option<f64> {
        self.0.as_f64()
    }
    fn as_string(&self) -> Option<String> {
        self.0.as_str().map(str::to_owned)
    }
    fn field(&self, key: &str) -> Option<Json> {
        self.0.as_object()?.get(key).cloned().map(Json)
    }
    fn as_list(&self) -> Option<JsonList> {
        self.0.as_array().map(|a| JsonList(a.clone()))
    }
    fn entries(&self) -> Vec<(String, Json)> {
        match self.0.as_object() {
            Some(o) => o
                .iter()
                .map(|(k, v)| (k.clone(), Json(v.clone())))
                .collect(),
            None => Vec::new(),
        }
    }
    fn truthy(&self) -> bool {
        match &self.0 {
            serde_json::Value::Null => false,
            serde_json::Value::Bool(b) => *b,
            serde_json::Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
            serde_json::Value::String(s) => !s.is_empty(),
            _ => true,
        }
    }
    fn json(&self) -> Option<nsh_core::JsonValue> {
        Some(self.0.clone())
    }
}
