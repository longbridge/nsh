//! Calls between Rust and TypeScript: the UI sets' and the runtime's
//! module functions, classes and components (`runtime/components.ts`), the
//! core's answers and events, and the TypeScript functions Rust calls. The
//! values cross in place ([`crate::bridge`]).

use std::{
    cell::RefCell,
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
};

use nsh_core::{
    NodeId, Op,
    element::{
        ClassDef, FunctionCall, FunctionKind, JsEvent, JsHost as _, JsRaw, MemberCall, MemberKind,
        Registry, RustCall, RustOp, Thrown,
    },
    host_channel::{HostBridge, ModuleFake},
};
use nshs::{
    AnyValue, GcRef as _, HostCx, HostError, HostModule, HostRef, Root, TsFunc, TsValue as _,
};

use crate::{
    App, Shared,
    bridge::{Bridge, HeldValue, ValueHost},
    ui_sets::PropFailure,
};

/// The function the runtime gives the answers of calls to: the call's
/// number, whether it succeeded, and the value or the error.
type ReplyListener = TsFunc<(f64, bool, AnyValue), ()>;

/// The function the runtime gives events with their data as a value to:
/// `(node, handler name, value)`.
type EventListener = TsFunc<(f64, String, AnyValue), ()>;

/// Whether a component listens to an event: `(node, name)`.
type EventAsker = TsFunc<(f64, String), bool>;

/// The function the runtime gives what a component's render function
/// renders to: `(node, prop, slot, value, function, how)`, the slot being
/// the prop and the key as the core names them, the function one the
/// component holds itself (`undefined`: the prop's), `how` the sum of
/// [`SPREAD`], [`INLINE`] and [`ONCE`].
type RenderListener = TsFunc<(f64, String, String, AnyValue, AnyValue, f64), ()>;

/// The value is the function's arguments.
const SPREAD: u32 = 1;
/// Into a span, not a view.
const INLINE: u32 = 2;
/// The function is called once, with props reading the latest value.
const ONCE: u32 = 4;

/// The function the runtime gives the slots whose content goes to: `(node,
/// slot)`.
type UnrenderListener = TsFunc<(f64, String), ()>;

/// The function the runtime gives whether a component places its lazy
/// children to: `(node, placed)`.
type ChildrenListener = TsFunc<(f64, bool), ()>;

/// See [`Shared::calls`].
#[derive(Default)]
pub(crate) struct Calls {
    replies: Option<Root<ReplyListener>>,
    events: Option<(Root<EventAsker>, Root<EventListener>)>,
    render: Option<Root<RenderListener>>,
    unrender: Option<Root<UnrenderListener>>,
    rows: Option<Root<TsFunc<(Vec<f64>,), ()>>>,
    children: Option<Root<ChildrenListener>>,
}

/// What a call run in it gives, or the call the core runs.
enum Called {
    Value(JsRaw),
    Run(RustCall),
}

/// Runs `make` as a call with `args` on `this`: its value, or for a call
/// the core runs its number (0 when nothing waits for its answer).
fn run(
    shared: &Rc<RefCell<Shared>>,
    cx: &mut HostCx<'_>,
    args: AnyValue,
    this: AnyValue,
    wait: bool,
    make: impl FnOnce(&ValueHost) -> Result<Called, Thrown>,
) -> Result<AnyValue, HostError> {
    let bridge = shared.borrow().bridge.clone();
    // (A panic of the function's is an error of the call.)
    let make = |host: &ValueHost| {
        catch_unwind(AssertUnwindSafe(|| make(host)))
            .unwrap_or_else(|panic| Err(Thrown::Error(panic_message(&*panic))))
    };
    let run = bridge.host_call(cx, args, this, |host| match make(host) {
        Ok(Called::Value(v)) => Ok(Ok(AnyValue::from_raw(v.0[0]))),
        Ok(Called::Run(run)) => Ok(Err(run)),
        Err(thrown) => Err(host.failed(&thrown)),
    })?;
    let run = match run {
        Ok(value) => return Ok(value),
        Err(run) => run,
    };
    let call = {
        let mut s = shared.borrow_mut();
        let call = if wait { s.next_call() } else { 0 };
        s.ops.push(Op::Rust(RustOp { call, run }));
        call
    };
    Ok(AnyValue::number(cx, f64::from(call)))
}

/// A stand-in `nsh test` gives an export, and the type of what the export
/// gives at once where that type takes no promise: a function cannot stand
/// in for it.
pub(crate) type StandIn = (ModuleFake, Option<String>);

/// `ts`, the type of what an export gives (`None`: nothing), where a
/// promise is no value of it.
fn no_promise(ts: Option<&String>) -> Option<String> {
    ts.filter(|ts| {
        !ts.split(" | ")
            .any(|t| matches!(t, "any" | "unknown" | "void"))
    })
    .cloned()
}

/// The stand-ins `host` gives functions of `sets`' modules and static
/// members of their classes ([`Shared::fakes`]).
pub(crate) fn fakes(
    host: &dyn HostBridge,
    sets: &[&Registry],
) -> HashMap<(String, String), StandIn> {
    let mut out = HashMap::new();
    for set in sets.iter().flat_map(|r| r.sets()) {
        let specifier = set.specifier().unwrap_or_default();
        let fakes = host.module_fakes(specifier);
        // (What its functions give is in the specs of a described set only.)
        let answered = fakes.iter().any(|(_, f)| matches!(f, ModuleFake::Call(_)));
        let described = answered.then(|| set.described());
        let set = described.as_ref().unwrap_or(set);
        for (path, fake) in fakes {
            let function = |module: &nsh_core::element::ModuleSpec, name: &str| {
                module.functions.iter().any(|f| f.name == name)
            };
            let gives = |module: &nsh_core::element::ModuleSpec, name: &str| {
                let mut all = module.functions.iter().filter(|f| f.name == name);
                all.find_map(|f| match f.kind {
                    FunctionKind::Sync if f.overloads.is_empty() => no_promise(f.returns.as_ref()),
                    _ => None,
                })
            };
            let modules = set.module_specs();
            let of = match path.split_once('.') {
                // (A flat module's functions are exports of their own.)
                None => (modules.iter())
                    .find(|m| m.flat && function(m, &path))
                    .map(|m| ((m.name.to_owned(), path.clone()), gives(m, &path))),
                Some((export, name)) => (modules.iter())
                    .find(|m| m.name == export && function(m, name))
                    .map(|m| (m.name.to_owned(), gives(m, name)))
                    .or_else(|| {
                        let is = |kind: MemberKind, member: &str| {
                            kind == MemberKind::Static && member == name
                        };
                        let of = |c: &&ClassDef| {
                            c.name == export && c.members.iter().any(|m| is(m.kind, m.name))
                        };
                        let classes = set.class_specs();
                        let class = classes.iter().find(|c| of(&c.def))?;
                        let gives = (class.members.iter())
                            .find(|m| is(m.kind, m.name) && !m.is_async && m.overloads.is_empty())
                            .and_then(|m| no_promise(m.returns.as_ref()));
                        Some((crate::ui_sets::class_key(set, class.name), gives))
                    })
                    .map(|(of, gives)| ((of, name.to_owned()), gives)),
            };
            match of {
                Some((of, gives)) => {
                    out.insert(of, (fake, gives));
                }
                None => log::warn!(
                    target: "js",
                    "nsh/test: `{specifier}` has no function `{path}` for open's `modules` to fake"
                ),
            }
        }
    }
    out
}

/// Answers a call of `name` with its stand-in, as [`run`] does; a value a
/// promise is of comes in an array. Without `wait`, what the test's
/// function answers comes as its promise: the export gives its value at
/// once, or nothing.
fn stand_in(
    shared: &Rc<RefCell<Shared>>,
    cx: &mut HostCx<'_>,
    name: &str,
    (fake, gives): &StandIn,
    args: AnyValue,
    wait: bool,
) -> Result<AnyValue, HostError> {
    let test = match fake {
        ModuleFake::Value(value) => {
            let value = crate::bridge::json_value(cx, value);
            return Ok(match wait {
                true => AnyValue::array(cx, &[value]),
                false => value,
            });
        }
        ModuleFake::Call(test) => test,
        _ => return Ok(AnyValue::UNDEFINED),
    };
    if let Some(ts) = gives {
        return Err(HostError::type_error(format!(
            "`{name}` gives a `{ts}` at once, which a promise is not: open's `modules` takes a \
             value for it, not a function"
        )));
    }
    let (host, bridge, call) = {
        let mut s = shared.borrow_mut();
        (s.host.clone(), s.bridge.clone(), s.next_call())
    };
    let data = bridge
        .host_call(cx, args, AnyValue::UNDEFINED, |host| {
            host.to_json(JsRaw([args.raw(), 0]))
        })
        .map_err(|e| HostError::type_error(e.0))?;
    if let Some(host) = host {
        host.call_module_fake(u64::from(call), test, data)
            .map_err(HostError::type_error)?;
    }
    let call = AnyValue::number(cx, f64::from(call));
    if wait {
        return Ok(call);
    }
    cx.as_current(|| bridge.answer_of(call))
        .map_err(|e| HostError::type_error(e.0))
}

/// The message of a panic's payload.
pub(crate) fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    let text = payload
        .downcast_ref::<&'static str>()
        .map(|s| (*s).to_owned());
    text.or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic".to_owned())
}

/// `module` with the functions of calls.
pub(crate) fn natives(module: HostModule, shared: &Rc<RefCell<Shared>>) -> HostModule {
    let s = shared.clone();
    // What an object holds of Rust: `kind` says what `id` is of.
    let module = module.class(nshs::HostClass::<HeldValue>::new("HeldValue").constructor(
        move |kind: String, id: f64| {
            let bridge = s.borrow().bridge.clone();
            match kind.as_str() {
                "instance" => bridge.hold_instance(id as u64),
                "function" => bridge.hold_function(id as u64),
                "kept" => bridge.hold_kept(id as u64),
                "node" => bridge.hold_node(id as _),
                "composite" => bridge.hold_composite(id as u32),
                _ => bridge.hold_nothing(),
            }
        },
    ));
    // Calls the Rust function `held` holds.
    let module = module.func("callHeld", |cx: &mut HostCx, held: HostRef<HeldValue>| {
        let function = held.function();
        cx.as_current(|| function.map(|f| f()));
    });
    let s = shared.clone();
    let module = module.func("setMakers", move |cx: &mut HostCx, makers: AnyValue| {
        s.borrow().bridge.set_makers(cx, &makers);
    });
    let s = shared.clone();
    let module = module.func("takeBytes", move || {
        std::mem::take(&mut *s.borrow().bridge.bytes.borrow_mut())
    });
    let s = shared.clone();
    // What the app threw where nothing catches it (a listener).
    let module = module.func("uncaught", move |cx: &mut HostCx, error: AnyValue| {
        let bridge = s.borrow().bridge.clone();
        bridge.uncaught(&crate::bridge::text_of(cx, error));
    });
    let s = shared.clone();
    // The promise a function called by Rust returned settled.
    let module = module.func(
        "settled",
        move |cx: &mut HostCx, id: f64, ok: bool, value: AnyValue| {
            let bridge = s.borrow().bridge.clone();
            cx.as_current(|| bridge.settled(id as u64, ok, value));
        },
    );
    let s = shared.clone();
    let module = module.func(
        "setReplyListener",
        move |cx: &mut HostCx, f: ReplyListener| {
            s.borrow_mut().calls.replies = Some(Root::new(cx, &f));
        },
    );
    let s = shared.clone();
    let module = module.func(
        "setEventListener",
        move |cx: &mut HostCx, listens: EventAsker, f: EventListener| {
            s.borrow_mut().calls.events = Some((Root::new(cx, &listens), Root::new(cx, &f)));
        },
    );
    let s = shared.clone();
    let module = module.func(
        "setRowsListener",
        move |cx: &mut HostCx, f: TsFunc<(Vec<f64>,), ()>| {
            s.borrow_mut().calls.rows = Some(Root::new(cx, &f));
        },
    );
    let s = shared.clone();
    let module = module.func(
        "setRenderListeners",
        move |cx: &mut HostCx,
              render: RenderListener,
              unrender: UnrenderListener,
              children: ChildrenListener| {
            let calls = &mut s.borrow_mut().calls;
            calls.render = Some(Root::new(cx, &render));
            calls.unrender = Some(Root::new(cx, &unrender));
            calls.children = Some(Root::new(cx, &children));
        },
    );
    let s = shared.clone();
    // Function `name` of module `module`: its value when it runs in the
    // call, else the number its answer comes by (0 unless `wait`).
    let module = module.func(
        "moduleCall",
        move |cx: &mut HostCx, module: String, name: String, args: AnyValue, wait: bool| {
            if !s.borrow().fakes.is_empty() {
                let key = (module.clone(), name.clone());
                let fake = s.borrow().fakes.get(&key).cloned();
                if let Some(fake) = fake {
                    return stand_in(&s, cx, &name, &fake, args, wait);
                }
            }
            let call = s
                .borrow()
                .functions
                .get(&module)
                .and_then(|m| {
                    // (`set playbackState`: a setter beside the getter.)
                    let setter = name.strip_prefix("set ");
                    m.get(&(setter.unwrap_or(&name).to_owned(), setter.is_some()))
                })
                .copied();
            run(&s, cx, args, AnyValue::UNDEFINED, wait, |host| {
                let call = call.ok_or_else(|| {
                    Thrown::Type(format!("{module}.{name} is not a function of the UI sets"))
                })?;
                Ok(match call {
                    FunctionCall::Sync(f) => Called::Value(f(host)?),
                    FunctionCall::Op(make) => Called::Run(RustCall::Op(make(host)?)),
                    FunctionCall::Async(start) | FunctionCall::Start(start) => {
                        Called::Run(RustCall::Task(start(host)?))
                    }
                })
            })
        },
    );
    let s = shared.clone();
    // A class's member: `kind` is `new` (its value the instance's id),
    // `method`, `get`, `set` or `static`; answered as `moduleCall` is.
    let module = module.func(
        "classCall",
        move |cx: &mut HostCx,
              class: String,
              name: String,
              kind: String,
              this: AnyValue,
              args: AnyValue,
              wait: bool| {
            let kind = match kind.as_str() {
                "new" => MemberKind::Constructor,
                "get" => MemberKind::Getter,
                "set" => MemberKind::Setter,
                "static" => MemberKind::Static,
                _ => MemberKind::Method,
            };
            let def = s.borrow().classes.get(&class).copied();
            let member = def.and_then(|d| {
                d.members
                    .iter()
                    .find(|m| m.kind == kind && (kind == MemberKind::Constructor || m.name == name))
            });
            if kind == MemberKind::Static && !s.borrow().fakes.is_empty() {
                let key = (class.clone(), name.clone());
                let fake = s.borrow().fakes.get(&key).cloned();
                if let Some(fake) = fake {
                    return stand_in(&s, cx, &name, &fake, args, wait);
                }
            }
            run(&s, cx, args, this, wait, |host| {
                let member = member.ok_or_else(|| {
                    let class = class.rsplit(':').next().unwrap_or_default();
                    Thrown::Type(format!(
                        "{class}.{name} is not a member of the UI sets' classes"
                    ))
                })?;
                Ok(match member.call {
                    MemberCall::Sync(f) => Called::Value(f(host)?),
                    MemberCall::Async(start) | MemberCall::Start(start) => {
                        Called::Run(RustCall::Task(start(host)?))
                    }
                })
            })
        },
    );
    let s = shared.clone();
    // Method `method` of the ref of component `name` on node `id`: the
    // number its answer comes by.
    let module = module.func(
        "componentCall",
        move |cx: &mut HostCx,
              name: String,
              method: String,
              id: f64,
              args: AnyValue,
              wait: bool| {
            let specs = s.borrow().specs.clone();
            run(&s, cx, args, AnyValue::UNDEFINED, wait, |host| {
                specs
                    .method_call(id as NodeId, &name, &method, host)
                    .map(Called::Run)
            })
        },
    );
    let s = shared.clone();
    let module = module.func("componentSpec", move |name: String| {
        s.borrow().specs.describe(&name)
    });
    let s = shared.clone();
    // Prop `key` of component `name` on `id` is `value` (`undefined`: its
    // default); `view` is its object.
    let module = module.func(
        "setRustProp",
        move |cx: &mut HostCx,
              id: f64,
              name: String,
              key: String,
              value: AnyValue,
              view: AnyValue|
              -> Result<(), HostError> {
            let (specs, bridge) = {
                let s = s.borrow();
                (s.specs.clone(), s.bridge.clone())
            };
            let op = bridge.host_of_view(cx, view, |host| {
                specs.set_rust_prop(id as NodeId, &name, &key, value, host)
            });
            match op {
                Ok(op) => s.borrow_mut().ops.extend(op),
                Err(PropFailure::Refused(e)) => s.borrow_mut().warn(e),
                Err(PropFailure::Panicked(e)) => {
                    return Err(cx.as_current(|| bridge.error(&Thrown::Error(e))));
                }
            }
            Ok(())
        },
    );
    let s = shared.clone();
    let module = module.func("setListened", move |id: f64, events: f64| {
        s.borrow_mut().ops.push(Op::SetListened {
            host: id as NodeId,
            events: events as u16,
        });
    });
    let s = shared.clone();
    // Disposes instance `id`.
    module.func("classDispose", move |id: f64| -> Result<(), HostError> {
        let bridge = s.borrow().bridge.clone();
        match bridge.forget_instance(id as u64).map(|i| i.dispose()) {
            Some(Err(e)) => Err(HostError::type_error(e)),
            _ => Ok(()),
        }
    })
}

impl App {
    /// Calls a listener of the runtime with what `make` makes of the host's
    /// values: what it throws is reported, and the microtasks it queued run.
    pub(crate) fn call_with<C>(&mut self, make: impl FnOnce(&ValueHost) -> C)
    where
        C: FnOnce(&mut HostCx<'_>) -> Result<(), HostError>,
    {
        let result = self.with_host(|bridge, host| {
            let call = make(host);
            bridge.call_listener(call)
        });
        self.finish(result);
    }

    /// Runs `f` with a host for values, outside a call of TypeScript.
    fn with_host<R>(&mut self, f: impl FnOnce(&Rc<Bridge>, &ValueHost) -> R) -> Option<R> {
        let bridge = self.shared.borrow().bridge.clone();
        self.vm
            .enter(|cx| bridge.host(cx, |host| f(&bridge, host)))
            .ok()
    }

    /// A test's answer to call `id` of a stand-in ([`stand_in`]): its
    /// promise settles.
    pub fn answer_fake(
        &mut self,
        id: u64,
        result: Result<nsh_core::JsonValue, nsh_core::element::Exception>,
    ) {
        let listener = self.shared.borrow().calls.replies.as_ref().map(Root::get);
        let Some(listener) = listener else {
            return;
        };
        let result = self.with_host(|bridge, host| {
            let (ok, value) = match result {
                Ok(value) => match host.json(&value) {
                    Ok(value) => (true, AnyValue::from_raw(value.0[0])),
                    Err(e) => (false, bridge.error_value(&Thrown::Type(e.0))),
                },
                Err(e) => (false, bridge.thrown_error(&e)),
            };
            bridge.call_listener(|cx| listener.call(cx, (id as f64, ok, value)))
        });
        self.finish(result);
    }

    /// What the core tells JS: events, and the answers of calls (their
    /// promises settle).
    pub fn deliver(&mut self, event: JsEvent) {
        match event {
            JsEvent::Event(id, kind, payload) => self.dispatch_event(id, kind, &payload),
            JsEvent::Typed { host } => self.dispatch(host, "$typed", String::new()),
            JsEvent::Reply { call, result } => {
                let listener = self.shared.borrow().calls.replies.as_ref().map(Root::get);
                let Some(listener) = listener else {
                    return;
                };
                let result = self.with_host(|bridge, host| {
                    let answer = match result {
                        Ok(value) => value
                            .to_js_value(host)
                            .map(|v| AnyValue::from_raw(v.into_raw().0[0]))
                            .map_err(|e| Thrown::Type(e.0)),
                        Err(thrown) => Err(thrown),
                    };
                    let (ok, value) = match answer {
                        Ok(value) => (true, value),
                        Err(thrown) => (false, bridge.error_value(&thrown)),
                    };
                    bridge.call_listener(|cx| listener.call(cx, (f64::from(call), ok, value)))
                });
                self.finish(result);
            }
            // A Rust component's event: to its `onNativeEvent`.
            JsEvent::Component { host: id, event } => {
                let listener = (self.shared.borrow().calls.events.as_ref())
                    .map(|(listens, f)| (listens.get(), f.get()));
                let Some((listens, listener)) = listener else {
                    return;
                };
                let name = event.name();
                let result = self.with_host(|bridge, host| {
                    // (Its data is made for a listener only: that grants the
                    // files it brings.)
                    let asked = (f64::from(id), name.to_owned());
                    if !bridge.call_listener(|cx| listens.call(cx, asked))? {
                        return Ok(());
                    }
                    let data = event
                        .data_js(host)
                        .map_err(|e| HostError::type_error(e.0))?
                        .into_raw();
                    let data = AnyValue::from_raw(data.0[0]);
                    bridge.call_listener(|cx| {
                        listener.call(cx, (f64::from(id), name.to_owned(), data))
                    })
                });
                self.finish(result);
            }
            // A component places what its render function makes of a value.
            JsEvent::Render {
                host: id,
                prop,
                key,
                value,
                inline,
                func,
                call,
            } => {
                let listener = self.shared.borrow().calls.render.as_ref().map(Root::get);
                let Some(listener) = listener else {
                    return;
                };
                let result = self.with_host(|bridge, host| {
                    let made = value
                        .render_js(host)
                        .map_err(|e| HostError::type_error(e.0))?
                        .into_raw();
                    let made = AnyValue::from_raw(made.0[0]);
                    let held = match &func {
                        Some(f) => match f.value(host) {
                            Some(f) => AnyValue::from_raw(f.0[0]),
                            None => return Ok(()),
                        },
                        None => AnyValue::UNDEFINED,
                    };
                    let (prop, slot) = (prop.to_owned(), [&*prop, "\u{1f}", &*key].concat());
                    let how = [
                        (value.spread(), SPREAD),
                        (inline, INLINE),
                        (func.is_some() && !call, ONCE),
                    ];
                    let how: u32 = how.iter().filter(|(on, _)| *on).map(|(_, bit)| bit).sum();
                    bridge.call_listener(|cx| {
                        listener.call(cx, (f64::from(id), prop, slot, made, held, f64::from(how)))
                    })
                });
                self.finish_render(result);
            }
            JsEvent::Unrender {
                host: id,
                prop,
                key,
            } => {
                let listener = self.shared.borrow().calls.unrender.as_ref().map(Root::get);
                if let Some(listener) = listener {
                    let slot = format!("{prop}\u{1f}{key}");
                    self.call_with(|_| {
                        |cx: &mut HostCx<'_>| listener.call(cx, (f64::from(id), slot))
                    });
                }
            }
            JsEvent::Children { host: id, wanted } => {
                let listener = self.shared.borrow().calls.children.as_ref().map(Root::get);
                if let Some(listener) = listener {
                    self.call_with(|_| {
                        |cx: &mut HostCx<'_>| listener.call(cx, (f64::from(id), wanted))
                    });
                }
            }
            // (The core's own: `Core::component_layout`.)
            JsEvent::LayoutListener { .. } => {}
            JsEvent::Rows(ids) => {
                let listener = self.shared.borrow().calls.rows.as_ref().map(Root::get);
                if let Some(listener) = listener {
                    let ids: Vec<f64> = ids.into_iter().map(f64::from).collect();
                    self.call_with(|_| |cx: &mut HostCx<'_>| listener.call(cx, (ids,)));
                }
            }
        }
    }

    /// Reports what a call of a listener threw, and runs the microtasks it
    /// queued.
    fn finish(&mut self, result: Option<Result<(), HostError>>) {
        if let Some(Err(e)) = result {
            crate::errors::failed(&self.shared, e.is_interrupt(), &e.to_string());
        }
        self.run_microtasks();
    }

    /// [`App::finish`] for a render function. They come by the hundred, one
    /// after the other: the microtasks run now, and what else
    /// [`App::run_microtasks`] looks for once, after the last of them
    /// ([`App::take_ops_in_runs`]).
    fn finish_render(&mut self, result: Option<Result<(), HostError>>) {
        if !matches!(result, Some(Ok(()))) || self.shared.borrow().stopped {
            return self.finish(result);
        }
        match self.vm.run_jobs() {
            Ok(()) => self.rendered = true,
            Err(e) => self.settle(Err(e)),
        }
    }

    /// Runs the calls of TypeScript functions Rust posted, in order: those
    /// queued meanwhile wait for the next turn.
    pub fn run_posted(&mut self) {
        let bridge = self.shared.borrow().bridge.clone();
        bridge.sweep();
        for call in bridge.posts.take_calls() {
            self.with_host(|bridge, _| bridge.run_call(call));
            self.run_microtasks();
        }
    }

    /// Whether calls of TypeScript functions are waiting
    /// ([`App::run_posted`]).
    pub fn has_posted(&self) -> bool {
        self.shared.borrow().bridge.posts.has_calls()
    }
}
